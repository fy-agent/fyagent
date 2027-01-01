use super::*;

#[test]
#[serial]
fn live_reprojection_and_update_paths_wait_for_the_shared_provider_guard() {
    with_test_home(|state, _| {
        let mut provider = codex_provider_with_usage(
            "official-codex",
            "https://official.example.test/v1",
            "official-key",
            None,
            None,
            None,
        );
        provider.category = Some("official".to_string());
        provider.settings_config["config"] = json!("model = 'gpt-5'\n");
        state.db.save_provider("codex", &provider).unwrap();
        state
            .db
            .set_current_provider("codex", &provider.id)
            .unwrap();
        crate::settings::set_current_provider(&AppType::Codex, Some(&provider.id)).unwrap();

        std::thread::scope(|scope| {
            let guard =
                futures::executor::block_on(state.proxy_service.lock_switch_for_app("codex"));
            let (send, receive) = std::sync::mpsc::channel();
            scope.spawn(move || {
                send.send(reapply_current_codex_official_live(state))
                    .unwrap();
            });
            assert!(receive
                .recv_timeout(std::time::Duration::from_millis(75))
                .is_err());
            drop(guard);
            assert!(receive
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap()
                .unwrap());
        });

        std::thread::scope(|scope| {
            let guard =
                futures::executor::block_on(state.proxy_service.lock_switch_for_app("codex"));
            let (send, receive) = std::sync::mpsc::channel();
            let mut updated = provider.clone();
            updated.name = "Updated official".to_string();
            scope.spawn(move || {
                send.send(ProviderService::update(
                    state,
                    AppType::Codex,
                    None,
                    updated,
                ))
                .unwrap();
            });
            assert!(receive
                .recv_timeout(std::time::Duration::from_millis(75))
                .is_err());
            drop(guard);
            receive
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("guarded current-provider update must not deadlock")
                .unwrap();
        });
    });
}

#[test]
#[serial]
fn startup_import_rechecks_eligibility_after_waiting_for_provider_guard() {
    with_test_home(|state, _| {
        std::thread::scope(|scope| {
            let guard = ProviderService::lock_provider_mutation(state, &AppType::Codex);
            let (send, receive) = std::sync::mpsc::channel();
            scope.spawn(move || {
                send.send(super::import_default_config(state, AppType::Codex))
                    .unwrap();
            });
            assert!(receive
                .recv_timeout(std::time::Duration::from_millis(75))
                .is_err());
            state
                .db
                .ensure_official_seed_by_id(
                    crate::database::CODEX_OFFICIAL_PROVIDER_ID,
                    AppType::Codex,
                )
                .unwrap();
            drop(guard);
            assert!(!receive
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("startup import must finish after guard release")
                .unwrap());
            assert!(state
                .db
                .get_provider_by_id("default", AppType::Codex.as_str())
                .unwrap()
                .is_none());
        });
    });
}

#[test]
#[serial]
fn settings_path_guards_block_quick_setup_until_both_paths_are_frozen() {
    with_test_home(|state, _| {
        let guards =
            futures::executor::block_on(ProviderService::lock_settings_provider_paths(state));
        let provider = codex_provider_with_usage(
            QUICK_SETUP_CODEX_PROVIDER_ID,
            "https://path-lock.example.test/v1",
            "path-lock-test-key",
            None,
            None,
            None,
        );
        std::thread::scope(|scope| {
            let (send, receive) = std::sync::mpsc::channel();
            scope.spawn(move || {
                send.send(ProviderService::apply_quick_setup(
                    state,
                    AppType::Codex,
                    provider,
                ))
                .unwrap();
            });
            assert!(receive
                .recv_timeout(std::time::Duration::from_millis(75))
                .is_err());
            drop(guards);
            receive
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("quick setup must finish after settings releases path guards")
                .unwrap();
        });
    });
}

#[test]
#[serial]
fn concurrent_quick_setups_leave_one_complete_request_in_db_current_and_live() {
    with_test_home(|state, _| {
        let mut first = codex_provider_with_usage(
            QUICK_SETUP_CODEX_PROVIDER_ID,
            "https://first.example.test/v1",
            "first-secret-key",
            None,
            None,
            None,
        );
        first.settings_config["config"] = Value::String(
            "model = \"grok-4.5\"\nmodel_provider = \"custom\"\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"https://first.example.test/v1\"\nwire_api = \"responses\"\nsupports_websockets = true\n"
                .to_string(),
        );
        let mut second = codex_provider_with_usage(
            QUICK_SETUP_CODEX_PROVIDER_ID,
            "https://second.example.test/v1",
            "second-secret-key",
            None,
            None,
            None,
        );
        second.settings_config["config"] = Value::String(
            "model = \"gpt-5.6-sol\"\nmodel_provider = \"custom\"\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"https://second.example.test/v1\"\nwire_api = \"responses\"\nsupports_websockets = true\n"
                .to_string(),
        );

        let (first_result, second_result) = std::thread::scope(|scope| {
            let first =
                scope.spawn(|| ProviderService::apply_quick_setup(state, AppType::Codex, first));
            let second =
                scope.spawn(|| ProviderService::apply_quick_setup(state, AppType::Codex, second));
            (
                first.join().unwrap().unwrap(),
                second.join().unwrap().unwrap(),
            )
        });
        assert_eq!(
            first_result.warning_codes,
            vec![crate::codex_config::CODEX_WEBSOCKET_NON_GPT_MODEL_WARNING],
            "the first response must retain warnings for the first guarded request"
        );
        assert!(
            second_result.warning_codes.is_empty(),
            "the second response must retain warnings for the second guarded request"
        );

        let stored = state
            .db
            .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
            .unwrap()
            .unwrap();
        assert_eq!(
            state.db.get_current_provider("codex").unwrap().as_deref(),
            Some(QUICK_SETUP_CODEX_PROVIDER_ID)
        );
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Codex).as_deref(),
            Some(QUICK_SETUP_CODEX_PROVIDER_ID)
        );
        let stored_config = stored.settings_config["config"].as_str().unwrap();
        let live_config = fs::read_to_string(get_codex_config_path()).unwrap();
        assert!(stored.settings_config["auth"]
            .get("OPENAI_API_KEY")
            .is_none());
        let resolved = ProviderCredentials::resolve(&state.db, "codex", &stored).unwrap();
        let stored_key = resolved.settings_config["auth"]["OPENAI_API_KEY"]
            .as_str()
            .unwrap();
        assert!(
            !get_codex_auth_path().exists(),
            "Quick Setup must not create auth.json for a third-party key"
        );
        for candidate in ["first.example.test", "second.example.test"] {
            assert_eq!(
                stored_config.contains(candidate),
                live_config.contains(candidate),
                "DB and live must describe the same winning request"
            );
        }
        assert!(
            live_config.contains(&format!("experimental_bearer_token = \"{stored_key}\"")),
            "Quick Setup must project the provider key into config.toml"
        );
    });
}

#[test]
#[serial]
fn managed_codex_update_rechecks_current_after_waiting_for_switch_lock() {
    with_test_home(|state, _| {
        crate::settings::reload_settings().expect("reload settings");
        tauri::async_runtime::block_on(async {
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity("acct-managed-a", "managed-token-a", "user-a")
                .await
                .expect("seed managed account A");
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity("acct-managed-b", "managed-token-b", "user-b")
                .await
                .expect("seed managed account B");
        });

        let mut official = Provider::with_id(
            "managed-official-a".to_string(),
            "OpenAI Official".to_string(),
            json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
            None,
        );
        official.category = Some("official".to_string());
        official.meta = Some(ProviderMeta {
            auth_binding: Some(AuthBinding {
                source: AuthBindingSource::ManagedAccount,
                auth_provider: Some("codex_oauth".to_string()),
                account_id: Some("acct-managed-a".to_string()),
            }),
            ..Default::default()
        });
        state
            .db
            .save_provider(AppType::Codex.as_str(), &official)
            .expect("save official A");
        state
            .db
            .set_current_provider(AppType::Codex.as_str(), &official.id)
            .expect("set official current");
        crate::settings::set_current_provider(&AppType::Codex, Some(&official.id))
            .expect("set local official current");

        let mut third_party = Provider::with_id(
            "third-party-current".to_string(),
            "Third Party".to_string(),
            json!({
                "auth": { "OPENAI_API_KEY": "sk-third" },
                "config": r#"model_provider = "third"
[model_providers.third]
name = "Third"
base_url = "https://third.example/v1"
wire_api = "responses"
"#
            }),
            None,
        );
        third_party.category = Some("custom".to_string());
        state
            .db
            .save_provider(AppType::Codex.as_str(), &third_party)
            .expect("save third party");

        let mut updated = official.clone();
        updated
            .meta
            .as_mut()
            .and_then(|meta| meta.auth_binding.as_mut())
            .expect("managed binding")
            .account_id = Some("acct-managed-b".to_string());

        let switch_guard = tauri::async_runtime::block_on(
            state
                .proxy_service
                .lock_switch_for_app(AppType::Codex.as_str()),
        );
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (update_result, live_after_switch) = std::thread::scope(|scope| {
            let updater = scope.spawn(move || {
                started_tx.send(()).expect("signal updater start");
                ProviderService::update(state, AppType::Codex, None, updated)
            });
            started_rx.recv().expect("wait for updater");

            // This emulates a switch that already owns the per-app lock and
            // commits a different current target before the queued update is
            // allowed to inspect current/existing state.
            state
                .db
                .set_current_provider(AppType::Codex.as_str(), &third_party.id)
                .expect("switch DB current to third party");
            crate::settings::set_current_provider(&AppType::Codex, Some(third_party.id.as_str()))
                .expect("switch local current to third party");
            write_live_for_state(state, &AppType::Codex, &third_party)
                .expect("write third-party live");
            let live_after_switch = crate::codex_config::CodexLiveStateSnapshot::capture()
                .expect("capture third-party live");

            drop(switch_guard);
            let result = updater.join().expect("join managed updater");
            (result, live_after_switch)
        });

        update_result.expect("save queued non-current managed row");
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("read DB current")
                .as_deref(),
            Some(third_party.id.as_str())
        );
        assert_eq!(
            crate::codex_config::CodexLiveStateSnapshot::capture()
                .expect("capture live after queued update"),
            live_after_switch,
            "queued provider edit must not rewrite the newly switched current live"
        );
        let saved_official = state
            .db
            .get_provider_by_id(&official.id, AppType::Codex.as_str())
            .expect("read saved official")
            .expect("official exists");
        assert_eq!(
            saved_official
                .meta
                .as_ref()
                .and_then(|meta| meta.managed_account_id_for("codex_oauth")),
            Some("acct-managed-b".to_string())
        );
    });
}
