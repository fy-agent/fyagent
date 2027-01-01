#![cfg(test)]
use super::*;

#[test]
#[serial_test::serial(proxy_log_capture)]
fn gemini_rectification_logs_hide_tool_names_and_preserve_arguments() {
    use super::super::super::providers::transform_gemini::{
        extract_anthropic_tool_schema_hints, rectify_tool_call_parts,
    };

    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    const DETAIL: &str = "Authorization: Bearer fake-key";
    let hints = extract_anthropic_tool_schema_hints(&json!({"tools":[{
        "name":DETAIL,"input_schema":{"type":"object","properties":{"skill":{"type":"string"}},"required":["skill"]}
    }]}));
    let mut parts = vec![json!({"functionCall":{"name":DETAIL,"args":{"name":DETAIL}}})];
    rectify_tool_call_parts(&mut parts, Some(&hints));
    assert_eq!(
        parts,
        vec![json!({"functionCall":{"name":DETAIL,"args":{"skill":DETAIL}}})]
    );
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert_eq!(logs, vec!["[Claude/Gemini] Rectified tool args"]);
    assert!(logs
        .iter()
        .all(|line| !line.contains("Authorization") && !line.contains("fake-key")));
}

#[tokio::test]
#[serial_test::serial(proxy_log_capture)]
async fn copilot_token_exchange_failure_logs_and_usage_hide_secrets() {
    use super::super::super::{
        error_mapper::{get_error_message, get_log_error_message, map_proxy_error_to_status},
        forwarder::log_retryable_failure,
        providers::copilot_auth::CopilotAuthError,
        usage::logger::UsageLogger,
    };
    use axum::response::IntoResponse;

    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    const SECRET: &str = "fake-copilot-key/+=private";
    const SUMMARY: &str = "认证失败: authentication failed";
    // Reproduce the HTTP 500 token-exchange error and the legacy auth wrapper.
    // The exchange endpoint is fixed HTTPS and the legacy path needs AppHandle.
    let exchange_error = CopilotAuthError::CopilotTokenFetchFailed(format!(
        "{}: Authorization: Bearer {SECRET}",
        StatusCode::INTERNAL_SERVER_ERROR
    ));
    let detail = format!("GitHub Copilot 认证失败: {exchange_error}");
    let error = ProxyError::AuthError(detail.clone());
    assert_eq!(get_error_message(&error), format!("认证失败: {detail}"));
    assert_eq!(get_log_error_message(&error), SUMMARY);
    for total_providers in [1, 2] {
        // Exercise the same warning emission used by forward_with_retry.
        log_retryable_failure("claude", "Copilot", 1, total_providers, &error);
    }

    let db = Database::memory().unwrap();
    UsageLogger::new(&db)
        .log_error_with_context(
            "copilot-auth-failure".into(),
            "copilot".into(),
            "claude".into(),
            "test".into(),
            map_proxy_error_to_status(&error),
            get_log_error_message(&error),
            0,
            false,
            None,
            None,
        )
        .unwrap();
    let (status, stored): (u16, String) = db.conn.lock().unwrap().query_row(
            "SELECT status_code, error_message FROM proxy_request_logs WHERE request_id = 'copilot-auth-failure'",
            [], |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
    assert_eq!(status, 401);
    assert_eq!(stored, SUMMARY);
    assert!(!stored.contains(SECRET));

    let response = error.into_response();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let client: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        client,
        json!({"error": {
            "type": "proxy_error", "message": format!("认证失败: {detail}")
        }})
    );
    assert!(String::from_utf8_lossy(&bytes).contains(SECRET));
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert_eq!(logs.iter().filter(|line| line.contains(SUMMARY)).count(), 2);
    assert!(logs
        .iter()
        .any(|line| line == &format!("[claude] [FWD-003] Provider Copilot 请求失败: {SUMMARY}")));
    assert!(logs.iter().any(|line| line
        == &format!("[claude] [FWD-001] Provider Copilot 失败，继续尝试下一个 (1/2): {SUMMARY}")));
    assert!(logs
        .iter()
        .all(|line| !line.contains(SECRET) && !line.contains("Authorization")));
}

#[tokio::test]
async fn lan_listener_accepts_key_config_and_loopback_without_key() {
    let db = Arc::new(Database::memory().unwrap());
    db.regenerate_proxy_access_key().unwrap();
    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_address: "0.0.0.0".into(),
            listen_port: 0,
            ..Default::default()
        },
        db,
        None,
    );
    let info = proxy.start().await.unwrap();
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://127.0.0.1:{}/health", info.port))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    proxy.stop().await.unwrap();
}

#[tokio::test]
#[serial_test::serial(proxy_log_capture)]
async fn lan_auth_strips_access_keys_before_handler_logging() {
    async fn inspect(request: axum::extract::Request) -> StatusCode {
        assert!(!request.headers().contains_key("authorization"));
        assert!(!request.headers().contains_key("x-api-key"));
        log::debug!("LAN handler headers: count={}", request.headers().len());
        StatusCode::OK
    }
    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    let db = Arc::new(Database::memory().unwrap());
    let key = db.regenerate_proxy_access_key().unwrap();
    let state = ProxyState::for_test(db);
    let mut app =
        Router::new()
            .route("/", get(inspect))
            .layer(axum::middleware::from_fn_with_state(
                state,
                authenticate_lan_request,
            ));
    let request = axum::http::Request::builder()
        .uri("/")
        .extension(axum::extract::ConnectInfo(
            "192.168.1.2:1234".parse::<SocketAddr>().unwrap(),
        ))
        .header("authorization", format!("Bearer {key}"))
        .header("x-api-key", &key)
        .body(axum::body::Body::empty())
        .unwrap();
    use tower::Service;
    assert_eq!(app.call(request).await.unwrap().status(), StatusCode::OK);
    let request = axum::http::Request::builder()
        .uri("/")
        .extension(axum::extract::ConnectInfo(
            "192.168.1.2:1234".parse::<SocketAddr>().unwrap(),
        ))
        .header("authorization", format!("Bearer wrong-{key}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.call(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&body).contains(&key));
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert!(!logs.is_empty());
    assert!(logs.iter().all(|line| !line.contains(&key)));
}

#[tokio::test]
async fn loopback_strips_only_matching_lan_credentials() {
    async fn inspect(request: axum::extract::Request) -> axum::Json<Value> {
        axum::Json(json!({
            "authorization": request.headers().get(header::AUTHORIZATION).map(|v| v.to_str().unwrap()),
            "x-api-key": request.headers().get("x-api-key").map(|v| v.to_str().unwrap()),
        }))
    }
    let db = Arc::new(Database::memory().unwrap());
    let key = db.regenerate_proxy_access_key().unwrap();
    let state = ProxyState::for_test(db.clone());
    let access_key = state.access_key.clone();
    let mut app =
        Router::new()
            .route("/", get(inspect))
            .layer(axum::middleware::from_fn_with_state(
                state,
                authenticate_lan_request,
            ));
    use tower::Service;
    for peer in ["127.0.0.1:1234", "[::1]:1234", "[::ffff:127.0.0.1]:1234"] {
        for (authorization, api_key, expected_auth, expected_api_key) in [
            (format!("Bearer {key}"), key.clone(), None, None),
            (
                format!("Bearer {key}"),
                "business-api-key".into(),
                None,
                Some("business-api-key"),
            ),
            (
                "Bearer business-token".into(),
                key.clone(),
                Some("Bearer business-token"),
                None,
            ),
            (
                "Bearer business-token".into(),
                "business-api-key".into(),
                Some("Bearer business-token"),
                Some("business-api-key"),
            ),
        ] {
            let request = axum::http::Request::builder()
                .uri("/")
                .extension(axum::extract::ConnectInfo(
                    peer.parse::<SocketAddr>().unwrap(),
                ))
                .header(header::AUTHORIZATION, authorization)
                .header("x-api-key", api_key)
                .body(axum::body::Body::empty())
                .unwrap();
            let response = app.call(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let headers: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(headers["authorization"], json!(expected_auth));
            assert_eq!(headers["x-api-key"], json!(expected_api_key));
        }
    }
    for (auth, api, expected_auth, expected_api) in [
        (
            format!("Bearer {key}"),
            "business-api-key".to_string(),
            None,
            Some("business-api-key"),
        ),
        (
            "Bearer business-token".to_string(),
            key.clone(),
            Some("Bearer business-token"),
            None,
        ),
    ] {
        let request = axum::http::Request::builder()
            .uri("/")
            .extension(axum::extract::ConnectInfo(
                "192.168.1.2:1234".parse::<SocketAddr>().unwrap(),
            ))
            .header(header::AUTHORIZATION, auth)
            .header("x-api-key", api)
            .body(axum::body::Body::empty())
            .unwrap();
        let response = app.call(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let headers: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(headers["authorization"], json!(expected_auth));
        assert_eq!(headers["x-api-key"], json!(expected_api));
    }
    db.set_setting("proxy_access_key", "").unwrap();
    *access_key.write().await = Ok(None);
    let request = axum::http::Request::builder()
        .uri("/")
        .extension(axum::extract::ConnectInfo(
            "127.0.0.1:1234".parse::<SocketAddr>().unwrap(),
        ))
        .header(header::AUTHORIZATION, "Bearer business-token")
        .header("x-api-key", "business-api-key")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.call(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({
            "authorization": "Bearer business-token", "x-api-key": "business-api-key"
        })
    );
}

#[tokio::test]
#[serial_test::serial(proxy_log_capture)]
async fn responses_sse_failure_does_not_leak_to_health_or_logs() {
    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    let _ = rustls::crypto::ring::default_provider().install_default();
    const SECRET: &str = "fake-sse-key/+=private";
    for (payload, media_retry) in [
        (
            json!({"type": "response.failed", "response": {"status": "failed", "error": {
                "type": SECRET, "message": format!("Authorization: Bearer {SECRET} {}", "x".repeat(4096))
            }}}),
            false,
        ),
        (
            json!({"type": "error", "code": SECRET, "message": SECRET}),
            false,
        ),
        (
            json!({"type": "response.failed", "response": {"status": "cancelled", "error": SECRET}}),
            false,
        ),
        (
            json!({"type": "error", "code": SECRET, "message": SECRET}),
            true,
        ),
    ] {
        let sse = format!(
            "event: {}\ndata: {payload}\n\n",
            payload["type"].as_str().unwrap()
        );
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = attempts.clone();
        let mock = Router::new().route(
            "/v1/responses",
            post(move || {
                let sse = sse.clone();
                let attempt = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    if media_retry && attempt == 0 {
                        return (
                            StatusCode::BAD_REQUEST,
                            [(header::CONTENT_TYPE, "application/json")],
                            json!({"error": {"message": "unsupported image input"}}).to_string(),
                        );
                    }
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        sse,
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let db = Arc::new(Database::memory().unwrap());
        let mut provider = Provider::with_id(
            "sse-safe-error-test".into(),
            "Test".into(),
            json!({
                "env": {"ANTHROPIC_BASE_URL": format!("http://{addr}"), "ANTHROPIC_API_KEY": "upstream-key"}
            }),
            None,
        );
        provider.meta = Some(ProviderMeta {
            api_format: Some("openai_responses".into()),
            ..Default::default()
        });
        db.save_provider("claude", &provider).unwrap();
        db.set_current_provider("claude", &provider.id).unwrap();
        let proxy = ProxyServer::new(ProxyConfig::default(), db.clone(), None);
        let mut app = proxy.build_router(4096);
        let content = if media_retry {
            json!([
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AA=="}},
                {"type": "text", "text": "test"}
            ])
        } else {
            json!("test")
        };
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/messages")
            .extension(axum::extract::ConnectInfo(
                "127.0.0.1:1234".parse::<SocketAddr>().unwrap(),
            ))
            .header(header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(
                json!({"model": "test", "max_tokens": 16, "stream": true,
                    "messages": [{"role": "user", "content": content}]})
                .to_string(),
            ))
            .unwrap();
        use tower::Service;
        let response = app.call(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let health = db
            .get_provider_health(&provider.id, "claude")
            .await
            .unwrap();
        assert_eq!(
            attempts.load(std::sync::atomic::Ordering::SeqCst),
            if media_retry { 2 } else { 1 }
        );
        if media_retry {
            assert_eq!(health.consecutive_failures, 0);
            assert!(health.last_error.is_none());
        } else {
            assert_eq!(health.consecutive_failures, 1);
            let error = health.last_error.unwrap();
            assert_eq!(error, "请求/响应转换错误: transformation failed");
            assert!(!error.contains(SECRET));
            assert!(error.chars().count() <= 256);
        }
        assert!(!proxy
            .state
            .status
            .read()
            .await
            .last_error
            .as_ref()
            .unwrap()
            .contains(SECRET));
        task.abort();
    }
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert!(
        logs.iter()
            .filter(|line| line.contains("transformation failed"))
            .count()
            >= 3
    );
    assert!(logs.iter().any(|line| {
        line.contains(
            "[Media] Unsupported-image retry still failed: 请求/响应转换错误: transformation failed"
        )
    }));
    assert!(logs.iter().all(|line| !line.contains(SECRET)));
}

#[tokio::test]
#[serial_test::serial(proxy_log_capture)]
async fn non_streaming_sse_aggregation_failure_logs_hide_upstream_secrets() {
    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    let _ = rustls::crypto::ring::default_provider().install_default();
    const SECRET: &str = "fake-non-stream-sse-key/+=private";
    // The mislabeled SSE body reaches the stream:false aggregation fallback.
    let mock = Router::new().route(
        "/v1/responses",
        post(|axum::Json(body): axum::Json<Value>| async move {
            assert_eq!(body["stream"], false);
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                format!(
                    "event: response.failed\ndata: {}\n\n",
                    json!({"response": {"error": {"message": SECRET}}})
                ),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let db = Arc::new(Database::memory().unwrap());
    let mut provider = Provider::with_id(
        "non-stream-sse".into(),
        "Test".into(),
        json!({
            "env": {"ANTHROPIC_BASE_URL": format!("http://{addr}"), "ANTHROPIC_API_KEY": "upstream-key"}
        }),
        None,
    );
    provider.meta = Some(ProviderMeta {
        api_format: Some("openai_responses".into()),
        ..Default::default()
    });
    db.save_provider("claude", &provider).unwrap();
    db.set_current_provider("claude", &provider.id).unwrap();
    let proxy = ProxyServer::new(ProxyConfig::default(), db, None);
    let mut app = proxy.build_router(4096);
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/v1/messages")
        .extension(axum::extract::ConnectInfo(
            "127.0.0.1:1234".parse::<SocketAddr>().unwrap(),
        ))
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(
            json!({"model": "test", "max_tokens": 16, "stream": false,
                "messages": [{"role": "user", "content": "test"}]})
            .to_string(),
        ))
        .unwrap();
    use tower::Service;
    let response = app.call(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains(SECRET));
    task.abort();
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert!(logs.iter().any(|line| line.contains(
        "[Claude] SSE 聚合兜底失败: 请求/响应转换错误: transformation failed, body_bytes="
    )));
    assert!(logs.iter().all(|line| !line.contains(SECRET)));
}

#[tokio::test]
#[serial_test::serial(proxy_log_capture)]
async fn non_streaming_sse_terminal_error_logs_hide_upstream_secrets() {
    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    let _ = rustls::crypto::ring::default_provider().install_default();
    const SECRET: &str = "fake-non-stream-terminal-sse-key/+=private";

    for status in ["incomplete", "completed"] {
        // Mislabeled HTTP 200 SSE reaches the non-stream aggregation fallback,
        // then fails in response conversion after retaining the terminal error.
        let mock = Router::new().route(
                "/v1/responses",
                post(move |axum::Json(body): axum::Json<Value>| async move {
                    assert_eq!(body["stream"], false);
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "application/json")],
                        format!(
                            "event: response.{status}\ndata: {}\n\n",
                            json!({"type": format!("response.{status}"), "response": {
                                "id": "resp_test", "status": status, "output": [],
                                "error": {"message": format!("{status}: Authorization: Bearer {SECRET}")}
                            }})
                        ),
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let db = Arc::new(Database::memory().unwrap());
        let mut provider = Provider::with_id(
            "non-stream-terminal-sse".into(),
            "Test".into(),
            json!({
                "env": {"ANTHROPIC_BASE_URL": format!("http://{addr}"), "ANTHROPIC_API_KEY": "upstream-key"}
            }),
            None,
        );
        provider.meta = Some(ProviderMeta {
            api_format: Some("openai_responses".into()),
            ..Default::default()
        });
        db.save_provider("claude", &provider).unwrap();
        db.set_current_provider("claude", &provider.id).unwrap();
        let proxy = ProxyServer::new(ProxyConfig::default(), db, None);
        let mut app = proxy.build_router(4096);
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/messages")
            .extension(axum::extract::ConnectInfo(
                "127.0.0.1:1234".parse::<SocketAddr>().unwrap(),
            ))
            .header(header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(
                json!({"model": "test", "max_tokens": 16, "stream": false,
                    "messages": [{"role": "user", "content": "test"}]})
                .to_string(),
            ))
            .unwrap();
        use tower::Service;
        let response = app.call(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let client: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            client,
            json!({"error": {"type": "proxy_error", "message": format!(
                "格式转换错误: Responses upstream returned an error envelope: {status}: Authorization: Bearer {SECRET}"
            )}})
        );
        task.abort();
    }
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert_eq!(
        logs.iter()
            .filter(|line| line
                .contains("[Claude] 转换响应失败: 请求/响应转换错误: transformation failed"))
            .count(),
        2
    );
    assert!(logs.iter().all(|line| !line.contains(SECRET)));
}
