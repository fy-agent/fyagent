use super::*;

#[test]
#[serial]
fn update_managed_codex_subscription_model_catalog_without_inline_auth() {
    with_test_home(|state, _| {
        crate::settings::reload_settings().expect("reload settings");
        let mut provider = managed_codex_provider("managed-model-catalog", "test-account");
        provider.category = Some("third_party".into());
        let meta = provider.meta.as_mut().expect("managed metadata");
        meta.provider_type = Some("codex_oauth".into());
        meta.image_extension_configured = Some(true);
        provider.settings_config["config"] = json!(format!(
            "model_provider = \"fyagent_chatgpt\"\nmodel = \"gpt-6-sol\"\n\n[model_providers.fyagent_chatgpt]\nname = \"ChatGPT subscription\"\nbase_url = \"{}\"\nwire_api = \"responses\"\nhttp_headers = {{ \"{}\" = \"{}\" }}\n",
            crate::proxy::providers::CHATGPT_CODEX_BASE_URL,
            crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER,
            crate::codex_config::CODEX_IMAGE_EXTENSION_VALUE,
        ));
        assert!(ProviderService::managed_proxy_codex_shape_is_valid(
            &provider
        ));
        state
            .db
            .save_provider("codex", &provider)
            .expect("seed subscription draft");
        assert!(
            crate::settings::get_effective_current_provider(&state.db, &AppType::Codex)
                .expect("current provider")
                .is_none()
        );

        let mut provider = ProviderService::list(state, AppType::Codex)
            .expect("list renderer providers")
            .shift_remove(&provider.id)
            .expect("renderer subscription draft");
        provider.settings_config["modelCatalog"] = json!({
            "models": [{"model": "gpt-6-sol"}]
        });
        ProviderService::update(state, AppType::Codex, None, provider.clone())
            .expect("save managed subscription model catalog");

        let saved = state
            .db
            .get_provider_by_id(&provider.id, "codex")
            .expect("read saved provider")
            .expect("saved subscription draft");
        assert_eq!(saved.settings_config["auth"], json!({}));
        assert_eq!(
            saved.settings_config["modelCatalog"],
            provider.settings_config["modelCatalog"]
        );
        assert_eq!(
            serde_json::to_value(
                saved
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.auth_binding.as_ref())
            )
            .unwrap(),
            serde_json::to_value(
                provider
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.auth_binding.as_ref())
            )
            .unwrap(),
        );
        assert!(ProviderService::managed_proxy_codex_shape_is_valid(&saved));
        assert_eq!(
            crate::codex_config::analyze_codex_provider_features(&saved, false).image_extension,
            crate::codex_config::CodexImageExtensionState::On
        );
    });
}

#[test]
#[serial]
fn add_accepts_multiple_unbound_codex_official_cards() {
    with_test_home(|state, _| {
        crate::settings::reload_settings().expect("reload settings");
        state
            .db
            .init_default_official_providers()
            .expect("seed official providers");
        let fixed_id = crate::database::CODEX_OFFICIAL_PROVIDER_ID;
        state
            .db
            .set_current_provider(AppType::Codex.as_str(), fixed_id)
            .expect("set database current");
        crate::settings::set_current_provider(&AppType::Codex, Some(fixed_id))
            .expect("set local current");

        for id in ["follow-login-a", "follow-login-b"] {
            let mut provider = Provider::with_id(
                id.to_string(),
                id.to_string(),
                json!({ "auth": {}, "config": "" }),
                None,
            );
            provider.category = Some("official".to_string());
            ProviderService::add(state, AppType::Codex, provider, false)
                .expect("add unbound Official card");
        }

        let providers = state
            .db
            .get_all_providers(AppType::Codex.as_str())
            .expect("read providers");
        assert!(providers.contains_key("follow-login-a"));
        assert!(providers.contains_key("follow-login-b"));
    });
}

#[test]
#[serial]
fn update_keeps_official_provider_id_when_binding_and_unbinding() {
    with_test_home(|state, _| {
        crate::settings::reload_settings().expect("reload settings");
        tauri::async_runtime::block_on(async {
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity(
                    "acct-managed",
                    "managed-access-token",
                    "managed-user",
                )
                .await
                .expect("seed managed account");
        });

        let provider_id = crate::database::CODEX_OFFICIAL_PROVIDER_ID;
        let mut unbound = Provider::with_id(
            provider_id.to_string(),
            "OpenAI Official".to_string(),
            json!({ "auth": {}, "config": "" }),
            None,
        );
        unbound.category = Some("official".to_string());
        state
            .db
            .save_provider(AppType::Codex.as_str(), &unbound)
            .expect("save unbound card");
        state
            .db
            .set_current_provider(AppType::Codex.as_str(), provider_id)
            .expect("set database current");
        crate::settings::set_current_provider(&AppType::Codex, Some(provider_id))
            .expect("set local current");

        let mut bound = managed_codex_provider(provider_id, "acct-managed");
        bound.name = unbound.name.clone();
        ProviderService::update(state, AppType::Codex, Some(provider_id), bound)
            .expect("bind managed account");

        let saved_bound = state
            .db
            .get_provider_by_id(provider_id, AppType::Codex.as_str())
            .expect("query bound card")
            .expect("bound card should keep its ID");
        assert_eq!(
            ProviderService::managed_codex_oauth_account_id(&saved_bound).as_deref(),
            Some("acct-managed")
        );
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("read database current")
                .as_deref(),
            Some(provider_id)
        );
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Codex).as_deref(),
            Some(provider_id)
        );

        unbound.settings_config["config"] = Value::String(
            crate::codex_config::inject_codex_unified_session_bucket("")
                .expect("inject live-only unified session route"),
        );
        ProviderService::update(state, AppType::Codex, Some(provider_id), unbound)
            .expect("unbind managed account");

        let saved_unbound = state
            .db
            .get_provider_by_id(provider_id, AppType::Codex.as_str())
            .expect("query unbound card")
            .expect("unbound card should keep its ID");
        assert!(ProviderService::managed_codex_oauth_account_id(&saved_unbound).is_none());
        assert_eq!(saved_unbound.settings_config["config"], json!(""));
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("read database current")
                .as_deref(),
            Some(provider_id)
        );
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Codex).as_deref(),
            Some(provider_id)
        );
    });
}

#[test]
#[serial]
fn add_first_managed_codex_with_missing_account_leaves_no_provider_or_live_state() {
    with_test_home(|state, _| {
        crate::settings::reload_settings().expect("reload settings");
        let provider = managed_codex_provider("managed-missing", "acct-missing");
        let auth_path = crate::codex_config::get_codex_auth_path();
        assert!(!auth_path.exists());
        ProviderService::add(state, AppType::Codex, provider.clone(), false)
            .expect("saving an official source does not connect its historical account binding");
        assert!(state
            .db
            .get_provider_by_id(&provider.id, "codex")
            .unwrap()
            .is_some());
        assert_eq!(
            state.db.get_current_provider("codex").unwrap().as_deref(),
            Some(provider.id.as_str())
        );
        assert!(
            !auth_path.exists(),
            "account connection remains an explicit Managed Auth operation"
        );
    });
}

#[test]
#[serial]
fn add_first_managed_codex_current_failure_rolls_forward_on_recovery() {
    with_test_home(|state, _| {
        crate::settings::reload_settings().expect("reload settings");
        tauri::async_runtime::block_on(async {
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity(
                    "acct-managed",
                    "managed-token",
                    "managed-user",
                )
                .await
                .expect("seed managed Codex OAuth account");
        });

        let provider = managed_codex_provider("managed-first", "acct-managed");
        let live_before = crate::codex_config::CodexLiveStateSnapshot::capture()
            .expect("capture empty Codex live state");
        {
            let conn = state.db.conn.lock().expect("lock database");
            conn.execute_batch(
                "CREATE TRIGGER reject_first_managed_current_update
                     BEFORE UPDATE OF is_current ON providers
                     WHEN NEW.app_type = 'codex'
                       AND NEW.id = 'managed-first'
                       AND NEW.is_current = 1
                     BEGIN
                       SELECT RAISE(ABORT, 'forced first managed Codex current failure');
                     END;",
            )
            .expect("install first-current failure trigger");
        }

        let error = ProviderService::add(state, AppType::Codex, provider.clone(), false)
            .expect_err("DB current failure surfaces");
        assert_eq!(error.to_string(), "provider_save_failed");
        // First activation uses the existing compensating transaction.
        assert!(state
            .db
            .get_provider_by_id(&provider.id, "codex")
            .unwrap()
            .is_none());
        assert!(!crate::mode::operation::has_pending("codex"));
        assert_eq!(
            crate::codex_config::CodexLiveStateSnapshot::capture().unwrap(),
            live_before
        );

        state
            .db
            .conn
            .lock()
            .expect("lock database")
            .execute_batch("DROP TRIGGER reject_first_managed_current_update;")
            .expect("drop trigger");
        ProviderService::add(state, AppType::Codex, provider.clone(), false)
            .expect("retry after removing DB failure");
        assert!(!crate::mode::operation::has_pending(
            AppType::Codex.as_str()
        ));
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("read current after recovery")
                .as_deref(),
            Some(provider.id.as_str())
        );
    });
}

#[test]
#[serial]
fn managed_codex_switch_db_current_failure_rolls_forward_on_recovery() {
    with_test_home(|state, _| {
        crate::settings::reload_settings().expect("reload settings");
        tauri::async_runtime::block_on(async {
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity("acct-managed-a", "managed-token-a", "user-a")
                .await
                .expect("seed first managed Codex OAuth account");
            state
                .codex_oauth_manager
                .add_test_account_with_user_identity("acct-managed-b", "managed-token-b", "user-b")
                .await
                .expect("seed second managed Codex OAuth account");
        });

        let managed_provider = |id: &str, account_id: &str, model: &str| {
            let mut provider = Provider::with_id(
                id.to_string(),
                format!("Managed {id}"),
                json!({
                    "auth": {},
                    "config": format!("model = \"{model}\"\n"),
                    "modelCatalog": {
                        "models": [{ "model": model }]
                    }
                }),
                None,
            );
            provider.category = Some("official".to_string());
            provider.meta = Some(ProviderMeta {
                auth_binding: Some(AuthBinding {
                    source: AuthBindingSource::ManagedAccount,
                    auth_provider: Some("codex_oauth".to_string()),
                    account_id: Some(account_id.to_string()),
                }),
                ..Default::default()
            });
            provider
        };

        let provider_a = managed_provider("managed-a", "acct-managed-a", "gpt-5.4-managed-a");
        let provider_b = managed_provider("managed-b", "acct-managed-b", "gpt-5.4-managed-b");
        state
            .db
            .save_provider(AppType::Codex.as_str(), &provider_a)
            .expect("save first managed provider");
        state
            .db
            .save_provider(AppType::Codex.as_str(), &provider_b)
            .expect("save second managed provider");

        ProviderService::switch(state, AppType::Codex, &provider_a.id)
            .expect("activate first managed provider");
        let auth_before = std::fs::read(crate::codex_config::get_codex_auth_path()).ok();
        assert_eq!(
            auth_before, None,
            "source selection never connects the bound account"
        );
        assert!(
            crate::codex_config::get_codex_config_path().exists(),
            "baseline must include config.toml"
        );
        assert!(
            crate::codex_config::get_codex_model_catalog_path().exists(),
            "baseline must include the generated model catalog"
        );
        let live_before = crate::codex_config::CodexLiveStateSnapshot::capture()
            .expect("capture auth/config/catalog/marker before failed switch");

        {
            let conn = state.db.conn.lock().expect("lock database");
            conn.execute_batch(
                "CREATE TRIGGER reject_managed_b_current_update
                     BEFORE UPDATE OF is_current ON providers
                     WHEN NEW.app_type = 'codex'
                       AND NEW.id = 'managed-b'
                       AND NEW.is_current = 1
                     BEGIN
                       SELECT RAISE(ABORT, 'forced managed Codex current failure');
                     END;",
            )
            .expect("install current-provider failure trigger");
        }

        let error = ProviderService::switch(state, AppType::Codex, &provider_b.id)
            .expect_err("DB current failure should abort managed switch");
        assert!(
            error
                .to_string()
                .contains("forced managed Codex current failure"),
            "switch should surface the DB commit failure, got: {error}"
        );

        // 文件已经发布，只是指针没落定：不回滚，pending 等着补完。
        assert_ne!(
            crate::codex_config::CodexLiveStateSnapshot::capture().expect("capture live"),
            live_before
        );
        assert_eq!(
            std::fs::read(crate::codex_config::get_codex_auth_path()).ok(),
            auth_before,
            "config recovery never rotates account credentials"
        );
        assert!(crate::mode::operation::has_pending(AppType::Codex.as_str()));

        state
            .db
            .conn
            .lock()
            .expect("lock database")
            .execute_batch("DROP TRIGGER reject_managed_b_current_update;")
            .expect("drop trigger");
        crate::mode::operation::recover_on_startup(&state.db);
        assert!(!crate::mode::operation::has_pending(
            AppType::Codex.as_str()
        ));
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Codex).as_deref(),
            Some(provider_b.id.as_str())
        );
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("read DB current after recovery")
                .as_deref(),
            Some(provider_b.id.as_str())
        );
    });
}
