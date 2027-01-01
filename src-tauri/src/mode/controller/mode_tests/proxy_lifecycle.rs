#![cfg(test)]
use super::super::lifecycle::enter_locked;
use super::*;

#[tokio::test]
#[serial]
async fn entering_and_leaving_proxy_mode_only_touches_key_and_exclusive_fields() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(
        AppType::Claude,
        &[claude("a", "https://a.example", json!({}))],
        "a",
    )
    .await;

    enter(&state, &AppType::Claude, false).await.expect("enter");
    let proxy_url = state.proxy_service.build_proxy_urls().await.unwrap().0;
    let live = settings();
    assert_eq!(live["env"]["ANTHROPIC_BASE_URL"], proxy_url.as_str());
    assert_eq!(live["env"]["ANTHROPIC_AUTH_TOKEN"], PROXY_TOKEN_PLACEHOLDER);
    assert_eq!(
        live["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"],
        "claude-sonnet-5"
    );
    assert!(live["env"].get("ANTHROPIC_MODEL").is_none());
    assert_eq!(live["env"]["DISABLE_TELEMETRY"], "1");
    assert_eq!(live["hooks"], json!({ "Stop": [] }));
    let entered = mode(&AppType::Claude);
    assert_eq!(entered.mode, Some(Mode::Proxy));
    assert!(entered.attached);
    assert_eq!(entered.proxy_route.as_deref(), Some("a"));
    assert!(entered.contract.is_some());
    assert!(
        state.db.get_proxy_flags_sync("claude").0,
        "enabled mirrors the mode"
    );

    exit(&state, &AppType::Claude).await.expect("exit");
    assert_back_to_user_settings();
    // 第一次写入可能挪动关键字段的位置，之后的往返字节稳定。
    let settled = fs::read(settings_path()).unwrap();
    enter(&state, &AppType::Claude, false)
        .await
        .expect("enter again");
    exit(&state, &AppType::Claude).await.expect("exit again");
    assert_eq!(fs::read(settings_path()).unwrap(), settled);
    let left = mode(&AppType::Claude);
    assert_eq!(left.mode, Some(Mode::Direct));
    assert_eq!(left.proxy_route.as_deref(), Some("a"), "the route is kept");
    assert!(!state.db.get_proxy_flags_sync("claude").0);
    assert!(!state.proxy_service.is_running().await);
}

#[tokio::test]
#[serial]
async fn a_route_switch_with_the_same_contract_leaves_the_client_file_alone() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(
        AppType::Claude,
        &[
            claude("a", "https://a.example", json!({})),
            claude("b", "https://b.example", json!({})),
        ],
        "a",
    )
    .await;
    enter(&state, &AppType::Claude, false).await.expect("enter");
    let before = fs::read(settings_path()).unwrap();
    let mtime = fs::metadata(settings_path()).unwrap().modified().unwrap();

    // 契约相同时客户端文件不读也不写：连读权限都拿掉，换路由照样成功。
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(settings_path(), fs::Permissions::from_mode(0o000)).unwrap();
    }
    ProviderService::switch(&state, AppType::Claude, "b").expect("switch route");
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(settings_path(), fs::Permissions::from_mode(0o600)).unwrap();
    }

    assert_eq!(fs::read(settings_path()).unwrap(), before);
    assert_eq!(
        fs::metadata(settings_path()).unwrap().modified().unwrap(),
        mtime
    );
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("b"));
    assert_eq!(direct(&state, &AppType::Claude).as_deref(), Some("a"));

    exit(&state, &AppType::Claude).await.expect("exit");
    assert_eq!(settings()["env"]["ANTHROPIC_BASE_URL"], "https://a.example");
}

#[tokio::test]
#[serial]
async fn the_route_providers_exclusive_fields_follow_the_contract() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(
        AppType::Claude,
        &[
            claude("a", "https://a.example", json!({})),
            claude(
                "deepseek",
                "https://deepseek.example",
                json!({ "CLAUDE_CODE_DISABLE_ARTIFACT": "1" }),
            ),
        ],
        "a",
    )
    .await;
    enter(&state, &AppType::Claude, false).await.expect("enter");
    ProviderService::switch(&state, AppType::Claude, "deepseek").expect("switch route");
    assert_eq!(settings()["env"]["CLAUDE_CODE_DISABLE_ARTIFACT"], "1");
    assert_eq!(
        mode(&AppType::Claude).contract.unwrap().exclusive["CLAUDE_CODE_DISABLE_ARTIFACT"],
        "1"
    );

    exit(&state, &AppType::Claude).await.expect("exit");
    assert!(
        settings()["env"]
            .get("CLAUDE_CODE_DISABLE_ARTIFACT")
            .is_none(),
        "the direct provider does not need it, so leaving proxy mode removes it"
    );
    assert_back_to_user_settings();
}

#[tokio::test]
#[serial]
async fn the_proxy_route_is_independent_of_the_direct_pointer() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(
        AppType::Claude,
        &[
            claude("a", "https://a.example", json!({})),
            claude("b", "https://b.example", json!({})),
        ],
        "a",
    )
    .await;
    enter(&state, &AppType::Claude, false).await.expect("enter");
    ProviderService::switch(&state, AppType::Claude, "b").expect("route to b");
    exit(&state, &AppType::Claude).await.expect("exit");
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("a"));

    enter(&state, &AppType::Claude, false)
        .await
        .expect("enter again");
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("b"));

    // 退出 CC Switch 再启动：分离时写回直连，启动时按保存的路由接上。
    detach_all(&state).await;
    assert!(!mode(&AppType::Claude).attached);
    assert_eq!(settings()["env"]["ANTHROPIC_BASE_URL"], "https://a.example");
    startup(&state).await;
    let restarted = mode(&AppType::Claude);
    assert!(restarted.attached);
    assert_eq!(restarted.proxy_route.as_deref(), Some("b"));
    assert_eq!(
        settings()["env"]["ANTHROPIC_AUTH_TOKEN"],
        PROXY_TOKEN_PLACEHOLDER
    );
    exit(&state, &AppType::Claude).await.expect("exit");
}

/// 保存当前供应商要等进入代理写完契约，之后按代理模式处理，不能拿进入前读到的直连
/// 模式把关键字段写回 live。
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn saving_the_current_provider_waits_for_entering_proxy_mode() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state: &'static AppState = Box::leak(Box::new(
        state_with(
            AppType::Claude,
            &[claude("a", "https://a.example", json!({}))],
            "a",
        )
        .await,
    ));

    let guard = lock_settled(state, &AppType::Claude).await.unwrap();
    let updater = std::thread::spawn(move || {
        ProviderService::update(
            state,
            AppType::Claude,
            None,
            claude("a", "https://a2.example", json!({})),
        )
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!updater.is_finished(), "the save waits for the switch lock");
    assert_eq!(settings()["env"]["ANTHROPIC_BASE_URL"], "https://a.example");

    enter_locked(state, &AppType::Claude, op::ENTER, Some(false), None)
        .await
        .expect("enter");
    drop(guard);
    tokio::task::spawn_blocking(move || updater.join())
        .await
        .unwrap()
        .unwrap()
        .expect("save");

    let proxy_url = state.proxy_service.build_proxy_urls().await.unwrap().0;
    let live = settings();
    assert_eq!(live["env"]["ANTHROPIC_BASE_URL"], proxy_url.as_str());
    assert_eq!(live["env"]["ANTHROPIC_AUTH_TOKEN"], PROXY_TOKEN_PLACEHOLDER);

    exit(state, &AppType::Claude).await.expect("exit");
    assert_eq!(
        settings()["env"]["ANTHROPIC_BASE_URL"],
        "https://a2.example",
        "the saved row is what leaving proxy mode writes back"
    );

    // 同步当前供应商（导入、云同步、统一供应商）同样等进入代理写完。
    let guard = lock_settled(state, &AppType::Claude).await.unwrap();
    let syncer = std::thread::spawn(move || {
        ProviderService::sync_current_provider_for_app(state, AppType::Claude)
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!syncer.is_finished(), "the sync waits for the switch lock");
    enter_locked(state, &AppType::Claude, op::ENTER, Some(false), None)
        .await
        .expect("enter");
    drop(guard);
    tokio::task::spawn_blocking(move || syncer.join())
        .await
        .unwrap()
        .unwrap()
        .expect("sync");
    assert_eq!(
        settings()["env"]["ANTHROPIC_AUTH_TOKEN"],
        PROXY_TOKEN_PLACEHOLDER
    );
    exit(state, &AppType::Claude).await.expect("exit");
}

/// 上一次的操作补不完（这里是落定状态失败）时，保存编辑器直接拒绝、行不动。否则按补完
/// 之前的指针判断「b 不是当前供应商」只存了行，等那次操作补完 b 成了当前供应商，live
/// 里却是它的旧 Key。
#[tokio::test]
#[serial]
async fn nothing_is_saved_while_the_previous_write_cannot_be_finished() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(
        AppType::Claude,
        &[
            claude("a", "https://a.example", json!({})),
            claude("b", "https://b.example", json!({})),
        ],
        "a",
    )
    .await;
    failpoint::crash_at(Some("published:0"));
    let interrupted = ProviderService::switch(&state, AppType::Claude, "b");
    failpoint::crash_at(None);
    assert!(interrupted.is_err());

    let mut row = state.db.get_provider_by_id("b", "claude").unwrap().unwrap();
    let base = ProviderService::editor_view(&state, AppType::Claude, &row.settings_config, None)
        .expect("view")
        .settings;
    let mut edited = base.clone();
    edited["env"]["ANTHROPIC_AUTH_TOKEN"] = json!("sk-b-new");
    row.settings_config = edited;
    failpoint::crash_at(Some("recover:target"));
    let refused = ProviderService::update_from_editor(
        &state,
        AppType::Claude,
        None,
        row,
        Some(crate::services::provider::EditorSave {
            base,
            draft: None,
            on_conflict: Default::default(),
        }),
    );
    failpoint::crash_at(None);
    let error = refused.expect_err("refused while unsettled");
    assert!(error.to_string().contains("补不完"), "{error}");
    let b_token = |state: &AppState| {
        state
            .db
            .get_provider_by_id("b", "claude")
            .unwrap()
            .unwrap()
            .settings_config["env"]["ANTHROPIC_AUTH_TOKEN"]
            .clone()
    };
    assert_eq!(b_token(&state), "sk-b", "the row is untouched");

    crate::mode::operation::recover_on_startup(&state.db);
    assert_eq!(direct(&state, &AppType::Claude).as_deref(), Some("b"));
    assert_eq!(settings()["env"]["ANTHROPIC_AUTH_TOKEN"], b_token(&state));
}

#[tokio::test]
#[serial]
async fn failover_moves_the_route_without_writing_client_files() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(
        AppType::Claude,
        &[
            claude("a", "https://a.example", json!({})),
            claude(
                "b",
                "https://b.example",
                json!({ "CLAUDE_CODE_DISABLE_ARTIFACT": "1" }),
            ),
        ],
        "a",
    )
    .await;
    enter(&state, &AppType::Claude, false).await.expect("enter");
    let before = fs::read(settings_path()).unwrap();

    assert!(record_failover_route(&state, &AppType::Claude, "b")
        .await
        .expect("record failover"));
    assert_eq!(fs::read(settings_path()).unwrap(), before);
    assert_eq!(in_use(&state, &AppType::Claude).as_deref(), Some("b"));
    assert_eq!(direct(&state, &AppType::Claude).as_deref(), Some("a"));
    exit(&state, &AppType::Claude).await.expect("exit");
}

#[tokio::test]
#[serial]
async fn a_crash_at_any_step_is_finished_or_discarded_on_startup() {
    for (point, expect_proxy) in [("pending", false), ("published:0", true), ("target", true)] {
        let _home = Home::new();
        seed_settings(USER_SETTINGS);
        let state = state_with(
            AppType::Claude,
            &[claude("a", "https://a.example", json!({}))],
            "a",
        )
        .await;
        failpoint::crash_at(Some(point));
        let result = enter(&state, &AppType::Claude, false).await;
        failpoint::crash_at(None);
        assert!(result.is_err(), "{point}");

        crate::mode::operation::recover_on_startup(&state.db);
        let recovered = mode(&AppType::Claude);
        let live = settings();
        let live_is_proxy = live["env"]["ANTHROPIC_AUTH_TOKEN"] == PROXY_TOKEN_PLACEHOLDER;
        assert_eq!(recovered.is_proxy(), expect_proxy, "{point}");
        assert_eq!(recovered.attached, expect_proxy, "{point}");
        assert_eq!(live_is_proxy, expect_proxy, "{point}: file and state agree");
        assert_eq!(
            state.db.get_proxy_flags_sync("claude").0,
            expect_proxy,
            "{point}"
        );
        assert!(state::pending(&DeviceStore::for_device(), "claude")
            .unwrap()
            .is_none());
        if !expect_proxy {
            assert_eq!(fs::read_to_string(settings_path()).unwrap(), USER_SETTINGS);
        }
        if state.proxy_service.is_running().await {
            state.proxy_service.stop().await.unwrap();
        }
    }
}

#[tokio::test]
#[serial]
async fn a_crash_while_leaving_proxy_mode_is_finished_on_startup() {
    let _home = Home::new();
    seed_settings(USER_SETTINGS);
    let state = state_with(
        AppType::Claude,
        &[claude("a", "https://a.example", json!({}))],
        "a",
    )
    .await;
    enter(&state, &AppType::Claude, false).await.expect("enter");
    failpoint::crash_at(Some("published:0"));
    let result = exit(&state, &AppType::Claude).await;
    failpoint::crash_at(None);
    assert!(result.is_err());

    crate::mode::operation::recover_on_startup(&state.db);
    assert_eq!(mode(&AppType::Claude).mode, Some(Mode::Direct));
    assert_back_to_user_settings();
    if state.proxy_service.is_running().await {
        state.proxy_service.stop().await.unwrap();
    }
}

#[tokio::test]
#[serial]
async fn startup_moves_legacy_takeover_state_over_to_the_modes() {
    for enabled in [true, false] {
        let home = Home::new();
        seed_settings(
            r#"{"env":{"ANTHROPIC_BASE_URL":"http://127.0.0.1:15721","ANTHROPIC_AUTH_TOKEN":"PROXY_MANAGED"},"hooks":{}}"#,
        );
        let state = state_with(
            AppType::Claude,
            &[claude("a", "https://a.example", json!({}))],
            "a",
        )
        .await;
        state
            .db
            .save_live_backup(
                "claude",
                r#"{"env":{"ANTHROPIC_BASE_URL":"https://stale.example"}}"#,
            )
            .await
            .unwrap();
        state
            .db
            .set_proxy_flags_sync("claude", enabled, false)
            .unwrap();

        startup(&state).await;

        assert!(
            state.db.get_live_backup("claude").await.unwrap().is_none(),
            "the old version would replay a leftover backup row after a downgrade"
        );
        let drained = home.dir.path().join(".fyagent/backups/proxy-live-backup");
        assert_eq!(
            fs::read_dir(&drained)
                .unwrap()
                .filter(|entry| !entry
                    .as_ref()
                    .unwrap()
                    .path()
                    .to_string_lossy()
                    .ends_with(".fyagent.undo.json"))
                .count(),
            1,
            "kept aside as a file"
        );
        let migrated = mode(&AppType::Claude);
        let live = settings();
        assert_eq!(live["hooks"], json!({}));
        if enabled {
            assert!(migrated.is_proxy() && migrated.attached);
            let proxy_url = state.proxy_service.build_proxy_urls().await.unwrap().0;
            assert_eq!(live["env"]["ANTHROPIC_BASE_URL"], proxy_url.as_str());
            exit(&state, &AppType::Claude).await.unwrap();
        } else {
            assert_eq!(migrated.mode, Some(Mode::Direct));
            assert_eq!(live["env"]["ANTHROPIC_BASE_URL"], "https://a.example");
            assert_eq!(live["env"]["ANTHROPIC_AUTH_TOKEN"], "sk-a");
            assert!(!state.proxy_service.is_running().await);
        }
    }
}
