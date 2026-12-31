use super::*;

async fn seed_distinct_app_proxy_settings(db: &Database) -> Vec<Value> {
    let mut expected = Vec::new();
    for (index, app) in ["claude", "codex", "gemini", "grokbuild", "opencode"]
        .into_iter()
        .enumerate()
    {
        let index = index as u32;
        let mut config = db.get_proxy_config_for_app(app).await.unwrap();
        config.enabled = index % 2 == 0;
        config.auto_failover_enabled = index % 2 != 0;
        config.max_retries = index + 2;
        config.streaming_first_byte_timeout = index + 31;
        config.streaming_idle_timeout = index + 71;
        config.non_streaming_timeout = index + 101;
        config.circuit_failure_threshold = index + 3;
        config.circuit_success_threshold = index + 1;
        config.circuit_timeout_seconds = index + 41;
        config.circuit_error_rate_threshold = 0.4 + f64::from(index) / 10.0;
        config.circuit_min_requests = index + 9;
        db.update_proxy_config_for_app(config.clone())
            .await
            .unwrap();
        expected.push(serde_json::to_value(config).unwrap());
    }
    expected
}

async fn assert_app_proxy_settings(db: &Database, expected: &[Value]) {
    for config in expected {
        let app = config["appType"].as_str().unwrap();
        assert_eq!(
            serde_json::to_value(db.get_proxy_config_for_app(app).await.unwrap()).unwrap(),
            *config,
            "independent settings changed for {app}"
        );
    }
}

fn assert_shared_proxy_settings(db: &Database, port: u16, enabled: bool) {
    let conn = db.conn.lock().unwrap();
    let mut statement = conn
        .prepare(
            "SELECT listen_address, listen_port, proxy_enabled, enable_logging FROM proxy_config",
        )
        .unwrap();
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u16>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, bool>(3)?,
            ))
        })
        .unwrap();
    let mut count = 0;
    for row in rows {
        assert_eq!(row.unwrap(), ("127.0.0.1".into(), port, enabled, false));
        count += 1;
    }
    assert_eq!(count, 5);
}

#[tokio::test]
#[serial]
async fn compat_config_ephemeral_port_preserves_per_app_settings() {
    let _home = TempHome::new();
    let db = Arc::new(Database::memory().unwrap());
    seed_distinct_app_proxy_settings(&db).await;
    let mut global = db.get_global_proxy_config().await.unwrap();
    global.listen_port = 0;
    global.enable_logging = false;
    db.update_global_proxy_config(global).await.unwrap();
    let expected = seed_distinct_app_proxy_settings(&db).await;
    let service = ProxyService::new(db.clone());
    let info = service.start().await.unwrap();
    assert_ne!(info.port, 0);
    // Stop before assertions so a failed regression leaves no test listener.
    service.stop().await.unwrap();
    assert_shared_proxy_settings(&db, info.port, false);
    assert_app_proxy_settings(&db, &expected).await;
}

#[tokio::test]
#[serial]
async fn compat_config_shutdown_preserves_per_app_settings() {
    let _home = TempHome::new();
    crate::settings::reload_settings().unwrap();
    let db = Arc::new(Database::memory().unwrap());
    seed_distinct_app_proxy_settings(&db).await;
    let mut global = db.get_global_proxy_config().await.unwrap();
    global.listen_port = 0;
    global.enable_logging = false;
    db.update_global_proxy_config(global).await.unwrap();
    let service = ProxyService::new(db.clone());
    let info = service.start().await.unwrap();
    // Set differing app values after allocation to isolate shutdown from
    // the separate ephemeral-port regression.
    let expected = seed_distinct_app_proxy_settings(&db).await;
    assert_shared_proxy_settings(&db, info.port, true);
    service.stop_with_restore_keep_state().await.unwrap();
    assert!(!service.is_running().await);
    assert_shared_proxy_settings(&db, info.port, false);
    assert_app_proxy_settings(&db, &expected).await;
}

#[tokio::test]
#[serial]
async fn start_with_takeover_ephemeral_port_writes_actual_live_url() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    use_ephemeral_proxy_port(&db).await;
    let service = ProxyService::new(db.clone());

    let provider = Provider::with_id(
        "p1".to_string(),
        "P1".to_string(),
        json!({
            "env": {
                "ANTHROPIC_API_KEY": "provider-key",
                "ANTHROPIC_BASE_URL": "https://api.anthropic.com"
            }
        }),
        None,
    );
    db.save_provider("claude", &provider)
        .expect("save provider");
    db.set_current_provider("claude", "p1")
        .expect("set db current provider");
    crate::settings::set_current_provider(&AppType::Claude, Some("p1"))
        .expect("set local current provider");
    service
        .write_claude_live(&json!({
            "env": {
                "ANTHROPIC_API_KEY": "live-key",
                "ANTHROPIC_BASE_URL": "https://api.anthropic.com"
            }
        }))
        .expect("seed claude live config");

    let info = service
        .start_with_takeover()
        .await
        .expect("start proxy with takeover");
    assert_ne!(info.port, 0, "OS should assign a concrete port");

    let stored_config = db.get_proxy_config().await.expect("read proxy config");
    assert_eq!(
        stored_config.listen_port, info.port,
        "resolved dynamic port should be persisted for DB-only proxy URL paths"
    );

    let live = service.read_claude_live().expect("read taken-over live");
    let base_url = live
        .get("env")
        .and_then(|env| env.get("ANTHROPIC_BASE_URL"))
        .and_then(|value| value.as_str())
        .expect("taken-over base url");
    assert_eq!(base_url, format!("http://127.0.0.1:{}", info.port));
    assert!(
        !base_url.contains(":0"),
        "takeover must never write an unresolved :0 port"
    );

    service
        .stop_with_restore()
        .await
        .expect("stop proxy and restore live config");
}

#[tokio::test]
#[serial]
async fn update_config_reprojection_waits_for_codex_switch_lock_without_rebuilding_live_auth() {
    use tokio::time::{sleep, timeout, Duration};

    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    use_ephemeral_proxy_port(&db).await;
    let state = crate::store::AppState::new(db.clone());
    state
        .codex_oauth_manager
        .add_test_account_with_user_identity("acct-managed", "managed-access", "managed-user")
        .await
        .expect("seed managed account");

    let mut provider = Provider::with_id(
        "managed-official".to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
        None,
    );
    provider.category = Some("official".to_string());
    provider.meta = Some(ProviderMeta {
        auth_binding: Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("acct-managed".to_string()),
        }),
        ..Default::default()
    });
    db.save_provider(AppType::Codex.as_str(), &provider)
        .expect("save managed official provider");
    db.set_current_provider(AppType::Codex.as_str(), &provider.id)
        .expect("set DB current provider");
    crate::settings::set_current_provider(&AppType::Codex, Some(&provider.id))
        .expect("set local current provider");

    let initial_info = state
        .proxy_service
        .start()
        .await
        .expect("start proxy server");
    db.save_live_backup(
        AppType::Codex.as_str(),
        &serde_json::to_string(&provider.settings_config).expect("serialize backup"),
    )
    .await
    .expect("seed takeover backup");
    let mut codex_proxy_config = db
        .get_proxy_config_for_app(AppType::Codex.as_str())
        .await
        .expect("get Codex proxy config");
    codex_proxy_config.enabled = true;
    db.update_proxy_config_for_app(codex_proxy_config)
        .await
        .expect("enable Codex takeover state");
    state
        .proxy_service
        .sync_codex_live_from_provider_while_proxy_active(&provider)
        .await
        .expect("seed managed Codex takeover Live config");
    assert!(!crate::codex_config::get_codex_auth_path().exists());
    assert!(!crate::codex_config::codex_managed_oauth_live_auth_marker_exists());

    let port_reservation =
        std::net::TcpListener::bind(("127.0.0.1", 0)).expect("reserve replacement port");
    let replacement_port = port_reservation
        .local_addr()
        .expect("read replacement port")
        .port();
    assert_ne!(replacement_port, initial_info.port);
    drop(port_reservation);

    let switch_guard = state
        .proxy_service
        .lock_switch_for_app(AppType::Codex.as_str())
        .await;
    let mut new_config = state
        .proxy_service
        .get_config()
        .await
        .expect("get current proxy config");
    new_config.listen_port = replacement_port;
    let service_for_update = state.proxy_service.clone();
    let mut update_task =
        tokio::spawn(async move { service_for_update.update_config(&new_config).await });

    timeout(Duration::from_secs(5), async {
        loop {
            let status = state
                .proxy_service
                .get_status()
                .await
                .expect("get restarted proxy status");
            if status.port == replacement_port {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("proxy should restart on the replacement port");
    sleep(Duration::from_millis(50)).await;
    assert!(
        !update_task.is_finished(),
        "update_config must wait for the Codex switch lock before re-projecting Live auth"
    );

    // Remove the selected manager account under the same switch lock.
    // Reprojection must remain config-only after the lock is released.
    state
        .codex_oauth_manager
        .remove_account("acct-managed")
        .await
        .expect("remove managed account while switch lock is held");
    assert!(!crate::codex_config::get_codex_auth_path().exists());
    assert!(!crate::codex_config::codex_managed_oauth_live_auth_marker_exists());
    drop(switch_guard);

    let _update_result = timeout(Duration::from_secs(5), &mut update_task)
        .await
        .expect("update_config should finish after releasing the Codex switch lock")
        .expect("join update_config task");
    assert!(
        !crate::codex_config::get_codex_auth_path().exists(),
        "post-removal restart reprojection must not recreate auth.json"
    );
    assert!(
        !crate::codex_config::codex_managed_oauth_live_auth_marker_exists(),
        "post-removal restart reprojection must not recreate the ownership marker"
    );

    state.proxy_service.stop().await.expect("stop proxy server");
}

async fn seed_distinct_app_proxy_configs(db: &Database) -> Vec<Value> {
    let mut configs = Vec::new();
    for (app, retries) in [("claude", 6), ("codex", 0), ("gemini", 2), ("grokbuild", 3)] {
        let mut config = db.get_proxy_config_for_app(app).await.unwrap();
        config.enabled = retries % 2 == 0;
        config.auto_failover_enabled = retries % 2 != 0;
        config.max_retries = retries;
        config.streaming_first_byte_timeout = 30 + retries;
        config.streaming_idle_timeout = 90 + retries;
        config.non_streaming_timeout = 300 + retries;
        config.circuit_failure_threshold = 5 + retries;
        configs.push(serde_json::to_value(&config).unwrap());
        db.update_proxy_config_for_app(config).await.unwrap();
    }
    configs
}

async fn assert_app_proxy_configs_unchanged(db: &Database, configs: &[Value]) {
    for expected in configs {
        let app = expected["appType"].as_str().unwrap();
        let actual = db.get_proxy_config_for_app(app).await.unwrap();
        assert_eq!(serde_json::to_value(actual).unwrap(), *expected, "{app}");
    }
}

#[tokio::test]
#[serial]
async fn ephemeral_port_preserves_app_proxy_configs() {
    let _home = TempHome::new();
    let db = Arc::new(Database::memory().unwrap());
    let configs = seed_distinct_app_proxy_configs(&db).await;
    let service = ProxyService::new(db.clone());
    let mut config = db.get_proxy_config().await.unwrap();
    config.listen_port = 0;
    let mut expected_global = db.get_global_proxy_config().await.unwrap();
    expected_global.listen_port = 23456;

    service
        .persist_ephemeral_listen_port_if_needed(&config, 23456)
        .await
        .unwrap();

    assert_app_proxy_configs_unchanged(&db, &configs).await;
    assert_eq!(
        serde_json::to_value(db.get_global_proxy_config().await.unwrap()).unwrap(),
        serde_json::to_value(expected_global).unwrap()
    );

    config.listen_port = 23456;
    service
        .persist_ephemeral_listen_port_if_needed(&config, 34567)
        .await
        .unwrap();
    assert_eq!(
        db.get_global_proxy_config().await.unwrap().listen_port,
        23456
    );
    assert_app_proxy_configs_unchanged(&db, &configs).await;
}

#[tokio::test]
#[serial]
async fn access_key_regeneration_updates_active_server_and_keeps_cache_on_failure() {
    let _home = TempHome::new();
    let db = Arc::new(Database::memory().unwrap());
    let old = db.regenerate_proxy_access_key().unwrap();
    let service = ProxyService::new(db.clone());
    *service.server.write().await =
        Some(ProxyServer::new(ProxyConfig::default(), db.clone(), None));
    let restore_guard = crate::services::database_restore::restore_mutex()
        .lock()
        .await;
    let mut rotation = std::pin::pin!(service.regenerate_proxy_access_key());
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(
            std::future::Future::poll(rotation.as_mut(), cx).is_pending()
        ))
        .await
    );
    assert_eq!(
        db.get_setting("proxy_access_key").unwrap(),
        Some(old.clone())
    );
    assert_eq!(
        service
            .server
            .read()
            .await
            .as_ref()
            .unwrap()
            .cached_access_key_for_test()
            .await,
        Some(old.clone())
    );
    drop(restore_guard);
    let new = rotation.await.unwrap();
    assert_ne!(new, old);
    assert_eq!(
        db.get_setting("proxy_access_key").unwrap(),
        Some(new.clone())
    );
    assert_eq!(
        service
            .server
            .read()
            .await
            .as_ref()
            .unwrap()
            .cached_access_key_for_test()
            .await,
        Some(new.clone())
    );
    db.conn.lock().unwrap().execute_batch("CREATE TRIGGER reject_key BEFORE INSERT ON settings BEGIN SELECT RAISE(ABORT, 'forced key save failure'); END;").unwrap();
    assert!(service.regenerate_proxy_access_key().await.is_err());
    assert_eq!(
        service
            .server
            .read()
            .await
            .as_ref()
            .unwrap()
            .cached_access_key_for_test()
            .await,
        Some(new)
    );
}

#[tokio::test]
#[serial]
async fn binary_restore_keeps_rotated_key_and_strips_it_before_upstream() {
    use axum::{http::StatusCode, routing::get, Router};
    use tower::Service;

    let _home = TempHome::new();
    let db = Arc::new(Database::init().unwrap());
    let old = db.regenerate_proxy_access_key().unwrap();
    let mut config = db.get_global_proxy_config().await.unwrap();
    config.listen_address = "0.0.0.0".into();
    config.listen_port = 0;
    db.update_global_proxy_config(config).await.unwrap();
    let service = ProxyService::new(db.clone());
    let info = service.start().await.unwrap();
    assert_ne!(info.port, 0);
    let backup = db.backup_database_file().unwrap().unwrap();
    let original_backup = std::fs::read(&backup).unwrap();
    let new = service.regenerate_proxy_access_key().await.unwrap();
    assert_ne!(old, new);
    {
        let _restore_guard = crate::services::database_restore::restore_mutex()
            .lock()
            .await;
        db.restore_from_backup(backup.file_name().unwrap().to_str().unwrap())
            .unwrap();
    }

    let displayed = db.get_setting("proxy_access_key").unwrap().unwrap();
    assert_eq!(displayed, new);
    assert_eq!(std::fs::read(&backup).unwrap(), original_backup);
    let server_guard = service.server.read().await;
    let server = server_guard.as_ref().unwrap();
    assert_eq!(
        server.cached_access_key_for_test().await,
        Some(displayed.clone())
    );
    assert!(server.get_status().await.running);

    let upstream = Router::new().route(
        "/",
        get(|headers: axum::http::HeaderMap| async move {
            assert!(!headers.contains_key("authorization"));
            assert!(!headers.contains_key("x-api-key"));
            StatusCode::OK
        }),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let forward = Router::new().route(
        "/",
        get(move |request: axum::extract::Request| {
            let client = client.clone();
            async move {
                assert!(!request.headers().contains_key("authorization"));
                assert!(!request.headers().contains_key("x-api-key"));
                client
                    .get(format!("http://{upstream_addr}/"))
                    .headers(request.headers().clone())
                    .send()
                    .await
                    .unwrap()
                    .status()
            }
        }),
    );
    let mut app = server.authenticate_router_for_test(forward);
    for peer in [
        "192.168.1.2:1234",
        "127.0.0.1:1234",
        "[::1]:1234",
        "[::ffff:127.0.0.1]:1234",
    ] {
        for header in ["authorization", "x-api-key", "both"] {
            let mut request =
                axum::http::Request::builder()
                    .uri("/")
                    .extension(axum::extract::ConnectInfo(
                        peer.parse::<std::net::SocketAddr>().unwrap(),
                    ));
            if header != "x-api-key" {
                request = request.header("authorization", format!("Bearer {displayed}"));
            }
            if header != "authorization" {
                request = request.header("x-api-key", &displayed);
            }
            assert_eq!(
                app.call(request.body(axum::body::Body::empty()).unwrap())
                    .await
                    .unwrap()
                    .status(),
                StatusCode::OK
            );
        }
    }
    for header in ["authorization", "x-api-key"] {
        let value = if header == "authorization" {
            format!("Bearer {old}")
        } else {
            old.clone()
        };
        let request = axum::http::Request::builder()
            .uri("/")
            .extension(axum::extract::ConnectInfo(
                "192.168.1.2:1234".parse::<std::net::SocketAddr>().unwrap(),
            ))
            .header(header, value)
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            app.call(request).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
    }
    upstream_task.abort();
    drop(server_guard);
    service.stop().await.unwrap();
}

#[tokio::test]
#[serial]
async fn config_updates_generate_and_preserve_lan_key() {
    let _home = TempHome::new();
    let db = Arc::new(Database::memory().unwrap());
    let service = ProxyService::new(db.clone());
    assert!(db.get_setting("proxy_access_key").unwrap().is_none());
    let mut global = db.get_global_proxy_config().await.unwrap();
    global.listen_address = "0.0.0.0".into();
    service.update_global_config(&global).await.unwrap();
    let key = db.get_setting("proxy_access_key").unwrap().unwrap();
    assert_eq!(key.len(), 64);
    let mut legacy = db.get_proxy_config().await.unwrap();
    legacy.listen_address = "::".into();
    service.update_config(&legacy).await.unwrap();
    assert_eq!(db.get_setting("proxy_access_key").unwrap().unwrap(), key);
    assert_eq!(db.get_proxy_config().await.unwrap().listen_address, "::");
    assert!(!service.is_running().await);
}

#[tokio::test]
#[serial]
async fn update_global_config_preserves_app_proxy_configs() {
    let _home = TempHome::new();
    let db = Arc::new(Database::memory().unwrap());
    let configs = seed_distinct_app_proxy_configs(&db).await;
    let service = ProxyService::new(db.clone());
    let mut global = db.get_global_proxy_config().await.unwrap();
    global.enable_logging = !global.enable_logging;
    global.listen_port = 23456;

    let restarted = service.update_global_config(&global).await.unwrap();

    assert!(!restarted, "服务没在跑，不该报重启");
    assert_app_proxy_configs_unchanged(&db, &configs).await;
    assert_eq!(
        serde_json::to_value(db.get_global_proxy_config().await.unwrap()).unwrap(),
        serde_json::to_value(global).unwrap()
    );
}

#[tokio::test]
#[serial]
async fn failed_restart_restores_previous_config_and_server() {
    let _home = TempHome::new();
    let db = Arc::new(Database::memory().unwrap());
    let service = ProxyService::new(db.clone());
    let mut global = db.get_global_proxy_config().await.unwrap();
    global.listen_address = "127.0.0.1".to_string();
    global.listen_port = 0;
    db.update_global_proxy_config(global).await.unwrap();
    let running_port = service.start().await.unwrap().port;
    assert_ne!(running_port, 0);

    // 占住另一个端口，让重启时绑定失败
    let blocker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken_port = blocker.local_addr().unwrap().port();
    let mut attempt = db.get_global_proxy_config().await.unwrap();
    attempt.listen_port = taken_port;

    let error = service
        .update_global_config(&attempt)
        .await
        .expect_err("binding a taken port must fail");
    assert!(error.contains("重启代理服务器失败"), "{error}");

    assert_eq!(
        db.get_global_proxy_config().await.unwrap().listen_port,
        running_port,
        "库里应回到原端口"
    );
    let status = service.get_status().await.unwrap();
    assert!(status.running, "服务应按原配置重新拉起");
    assert_eq!(status.port, running_port);

    // 再保存一次不再假成功：服务在跑，配置没变就实时应用
    let again = db.get_global_proxy_config().await.unwrap();
    assert!(!service.update_global_config(&again).await.unwrap());
    assert!(service.is_running().await);
    service.stop().await.unwrap();
    drop(blocker);
}
