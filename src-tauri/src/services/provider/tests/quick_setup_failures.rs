use super::*;

#[test]
#[serial]
fn quick_setup_rejects_reserved_id_and_public_field_secret_collisions_without_mutation() {
    with_test_home(|state, _| {
        let original_live = b"model = \"original\"\n";
        write_test_codex_live_config(original_live);
        for (credential, name, model) in [
            (QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "safe-model"),
            (
                "TEST-SECRET-PUBLIC-FIELD",
                "prefix-TEST-SECRET-PUBLIC-FIELD-suffix",
                "safe-model",
            ),
            (
                "TEST-SECRET-PUBLIC-FIELD",
                "Gateway",
                "prefix-TEST-SECRET-PUBLIC-FIELD-suffix",
            ),
        ] {
            let mut provider = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://quick.example.test/v1",
                credential,
                None,
                None,
                None,
            );
            provider.name = name.to_string();
            provider.settings_config["config"] = Value::String(format!(
                "model = {model:?}\nmodel_provider = \"custom\"\n[model_providers.custom]\nname = \"safe\"\nbase_url = \"https://quick.example.test/v1\"\nwire_api = \"responses\"\n"
            ));

            let error = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                .expect_err("public fields containing the API key must be rejected");
            assert!(!error.to_string().contains(credential));
            assert!(state
                .db
                .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                .unwrap()
                .is_none());
            assert_eq!(state.db.get_current_provider("codex").unwrap(), None);
            assert_eq!(fs::read(get_codex_config_path()).unwrap(), original_live);
        }
    });
}

#[test]
#[serial]
fn quick_setup_reports_unknown_when_a_trigger_tampers_with_apply_and_rollback() {
    with_test_home(|state, _| {
        const PREVIOUS_LOCAL_CURRENT: &str = "preexisting-local-codex";

        let previous_local_provider = codex_provider_with_usage(
            PREVIOUS_LOCAL_CURRENT,
            "https://preexisting.example.test/v1",
            "preexisting-test-key",
            None,
            None,
            None,
        );
        state
            .db
            .save_provider("codex", &previous_local_provider)
            .unwrap();
        let _local_current_restore =
            CodexCurrentProviderRestore::replace_with(PREVIOUS_LOCAL_CURRENT);
        let original_live = b"model = \"original\"\n";
        write_test_codex_live_config(original_live);
        let mut original = codex_provider_with_usage(
            QUICK_SETUP_CODEX_PROVIDER_ID,
            "https://original.example.test/v1",
            "original-test-key",
            None,
            None,
            None,
        );
        original.name = "Original quick setup provider".to_string();
        state.db.save_provider("codex", &original).unwrap();
        state
            .db
            .conn
            .lock()
            .expect("lock database")
            .execute_batch(
                "CREATE TRIGGER tamper_quick_setup_provider\n\
                 AFTER UPDATE ON providers\n\
                 WHEN NEW.id = 'fyagent-v2-quick-setup-codex'\n\
                   AND NEW.app_type = 'codex'\n\
                 BEGIN\n\
                   UPDATE providers\n\
                   SET name = 'trigger-tampered-provider'\n\
                   WHERE id = NEW.id AND app_type = NEW.app_type;\n\
                 END;",
            )
            .expect("install provider tampering trigger");
        let provider = codex_provider_with_usage(
            QUICK_SETUP_CODEX_PROVIDER_ID,
            "https://quick.example.test/v1",
            "safe-test-key",
            None,
            None,
            None,
        );
        let mut provider = provider;
        provider.name = "Requested quick setup provider".to_string();

        let error = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
            .expect_err("tampered provider row must never report success");

        assert_eq!(
            error.code,
            QuickSetupApplyFailureCode::RollbackPartialStateUnknown
        );
        assert_eq!(error.to_string(), "provider_rollback_partial_state_unknown");
        let restored = state
            .db
            .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
            .unwrap()
            .expect("previous provider must be restored");
        assert_ne!(restored.name, original.name);
        assert_eq!(state.db.get_current_provider("codex").unwrap(), None);
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Codex).as_deref(),
            Some(PREVIOUS_LOCAL_CURRENT),
            "rollback must restore the local current provider captured before mutation",
        );
        assert_eq!(fs::read(get_codex_config_path()).unwrap(), original_live);
    });
}

#[test]
#[serial]
fn quick_setup_preserves_provider_edited_after_current_write() {
    with_test_home(|state, _| {
        let original_live = b"model = \"original\"\n";
        write_test_codex_live_config(original_live);
        let mut original = codex_provider_with_usage(
            QUICK_SETUP_CODEX_PROVIDER_ID,
            "https://original.example.test/v1",
            "original-test-key",
            None,
            None,
            None,
        );
        original.name = "Original quick setup provider".to_string();
        state.db.save_provider("codex", &original).unwrap();
        state
            .db
            .conn
            .lock()
            .expect("lock database")
            .execute_batch(
                "CREATE TRIGGER tamper_quick_setup_after_current\n\
                 AFTER UPDATE OF is_current ON providers\n\
                 WHEN NEW.id = 'fyagent-v2-quick-setup-codex'\n\
                   AND NEW.app_type = 'codex'\n\
                   AND NEW.is_current = 1\n\
                   AND NEW.name = 'Requested quick setup provider'\n\
                 BEGIN\n\
                   UPDATE providers\n\
                   SET name = 'tampered-after-current'\n\
                   WHERE id = NEW.id AND app_type = NEW.app_type;\n\
                 END;",
            )
            .expect("install current-trigger tampering");
        let mut requested = codex_provider_with_usage(
            QUICK_SETUP_CODEX_PROVIDER_ID,
            "https://quick.example.test/v1",
            "safe-test-key",
            None,
            None,
            None,
        );
        requested.name = "Requested quick setup provider".to_string();

        let error = ProviderService::apply_quick_setup(state, AppType::Codex, requested)
            .expect_err("post-current trigger tampering must not report success");

        assert_eq!(
            error.code,
            QuickSetupApplyFailureCode::RollbackPartialStateUnknown
        );
        let edited = state
            .db
            .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
            .unwrap()
            .unwrap();
        assert_eq!(edited.name, "tampered-after-current");
        assert_eq!(state.db.get_current_provider("codex").unwrap(), None);
        assert_eq!(fs::read(get_codex_config_path()).unwrap(), original_live);
    });
}

#[test]
#[serial]
fn quick_setup_compensation_preserves_external_settings_and_pointer_edits() {
    for change_pointer in [false, true] {
        with_test_home(|state, home| {
            let _restore = AppSettingsRestore::replace_with(Default::default());
            let path = home.join(".fyagent/settings.json");
            fs::write(&path, br#"{"currentProviderCodex":"before","unknown":42}"#).unwrap();
            let settings = path.clone();
            // The current-marker write runs after the device pointer was published.
            state.db.conn.lock().unwrap().update_hook(Some(
                move |action: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
                    if table == "providers" && action == rusqlite::hooks::Action::SQLITE_UPDATE {
                        let mut doc: Value =
                            serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
                        doc["language"] = json!("ja");
                        if change_pointer {
                            doc["currentProviderCodex"] = json!("external");
                        }
                        fs::write(&settings, doc.to_string()).unwrap();
                    }
                },
            ));
            state
                .db
                .conn
                .lock()
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER reject_current AFTER UPDATE OF is_current ON providers
                     WHEN NEW.is_current=1 BEGIN SELECT RAISE(ABORT,'fixture'); END;",
                )
                .unwrap();
            let provider = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://quick.example.test/v1",
                "safe-test-key",
                None,
                None,
                None,
            );
            let error = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                .expect_err("current marker rejected");
            let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            assert_eq!(doc["unknown"], 42);
            assert_eq!(doc["language"], "ja");
            let expected = if change_pointer { "external" } else { "before" };
            assert_eq!(doc["currentProviderCodex"], expected);
            assert_eq!(
                crate::settings::get_current_provider(&AppType::Codex).as_deref(),
                Some(expected)
            );
            assert_eq!(
                error.code,
                if change_pointer {
                    QuickSetupApplyFailureCode::RollbackPartialStateUnknown
                } else {
                    QuickSetupApplyFailureCode::ApplyFailedRolledBack
                }
            );
            assert!(state
                .db
                .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                .unwrap()
                .is_none());
        });
    }
}

#[test]
#[serial]
fn quick_setup_compensation_preserves_changed_database_pointer_and_inserted_row() {
    with_test_home(|state, _| {
        let _restore = AppSettingsRestore::replace_with(Default::default());
        state
            .db
            .save_provider("codex", &managed_codex_provider("other", "account"))
            .unwrap();
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER change_selection AFTER UPDATE OF is_current ON providers
                 WHEN NEW.is_current=1 AND NEW.id='fyagent-v2-quick-setup-codex'
                 BEGIN
                   UPDATE providers SET is_current=0, notes='external' WHERE id=NEW.id;
                   UPDATE providers SET is_current=1 WHERE id='other';
                 END;",
            )
            .unwrap();
        let provider = codex_provider_with_usage(
            QUICK_SETUP_CODEX_PROVIDER_ID,
            "https://quick.example.test/v1",
            "safe-test-key",
            None,
            None,
            None,
        );
        let error = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
            .expect_err("selection changed");
        assert_eq!(
            error.code,
            QuickSetupApplyFailureCode::RollbackPartialStateUnknown
        );
        assert_eq!(
            state.db.get_current_provider("codex").unwrap().as_deref(),
            Some("other")
        );
        let edited = state
            .db
            .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
            .unwrap()
            .unwrap();
        assert_eq!(edited.notes.as_deref(), Some("external"));
        assert_eq!(
            crate::settings::snapshot_current_provider(&AppType::Codex).unwrap(),
            None
        );
    });
}

#[test]
#[serial]
fn quick_setup_post_write_observation_failure_rolls_back_before_logical_commit() {
    with_test_home(|state, _| {
        let original_live = b"model = \"original\"\n";
        let original_auth = br#"{"OPENAI_API_KEY":"original-key"}"#;
        let original_catalog = br#"{"models":[{"id":"original-model"}]}"#;
        write_test_codex_live_config(original_live);
        fs::write(get_codex_auth_path(), original_auth).unwrap();
        fs::write(get_codex_model_catalog_path(), original_catalog).unwrap();
        let original = codex_provider_with_usage(
            QUICK_SETUP_CODEX_PROVIDER_ID,
            "https://old.example.test/v1",
            "old-key",
            None,
            None,
            None,
        );
        state.db.save_provider("codex", &original).unwrap();
        let original = state
            .db
            .get_provider_by_id(&original.id, "codex")
            .unwrap()
            .unwrap();
        let original_backup = crate::proxy::types::LiveBackup {
            app_type: "codex".to_string(),
            original_config: "{\"preimage\":true}".to_string(),
            backed_up_at: "2026-08-13T08:09:10+00:00".to_string(),
        };
        futures::executor::block_on(state.db.restore_live_backup(&original_backup)).unwrap();
        state
            .db
            .set_current_provider("codex", QUICK_SETUP_CODEX_PROVIDER_ID)
            .unwrap();
        crate::settings::set_current_provider(&AppType::Codex, Some(QUICK_SETUP_CODEX_PROVIDER_ID))
            .unwrap();

        let updated = codex_provider_with_usage(
            QUICK_SETUP_CODEX_PROVIDER_ID,
            "https://new.example.test/v1",
            "new-key",
            None,
            None,
            None,
        );
        QUICK_SETUP_POST_WRITE_READ_FAILURE.store(true, std::sync::atomic::Ordering::SeqCst);
        ProviderService::apply_quick_setup(state, AppType::Codex, updated)
            .expect_err("injected post-write observation must fail atomically");

        assert_eq!(
            state
                .db
                .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                .unwrap()
                .unwrap()
                .settings_config,
            original.settings_config
        );
        assert_eq!(
            state.db.get_current_provider("codex").unwrap().as_deref(),
            Some(QUICK_SETUP_CODEX_PROVIDER_ID)
        );
        assert_eq!(fs::read(get_codex_config_path()).unwrap(), original_live);
        assert_eq!(fs::read(get_codex_auth_path()).unwrap(), original_auth);
        assert_eq!(
            fs::read(get_codex_model_catalog_path()).unwrap(),
            original_catalog
        );
        let restored_backup = futures::executor::block_on(state.db.get_live_backup("codex"))
            .unwrap()
            .expect("backup restored");
        assert_eq!(restored_backup.app_type, original_backup.app_type);
        assert_eq!(
            restored_backup.original_config,
            original_backup.original_config
        );
        assert_eq!(restored_backup.backed_up_at, original_backup.backed_up_at);
    });
}

#[test]
#[serial]
fn quick_setup_rejects_query_and_fragment_urls_before_any_mutation() {
    with_test_home(|state, _| {
        let original_live = b"model = \"original\"\n";
        write_test_codex_live_config(original_live);
        for base_url in [
            "https://quick.example.test/v1?api_key=TEST-SECRET-URL",
            "https://quick.example.test/v1#TEST-SECRET-URL",
            "https://quick.example.test/prefix-TEST-SECRET-URL-suffix/v1",
            "https://quick.example.test/prefix-TEST%2DSECRET%2DURL-suffix/v1",
        ] {
            let provider = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                base_url,
                if base_url.contains("prefix-") {
                    "TEST-SECRET-URL"
                } else {
                    "safe-key"
                },
                None,
                None,
                None,
            );
            let error = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                .expect_err("query and fragment material must be rejected");
            assert!(!error.to_string().contains("TEST-SECRET-URL"));
            assert!(state
                .db
                .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                .unwrap()
                .is_none());
            assert_eq!(state.db.get_current_provider("codex").unwrap(), None);
            assert_eq!(fs::read(get_codex_config_path()).unwrap(), original_live);
        }
    });
}

#[test]
#[serial]
fn quick_setup_backup_failure_leaves_primary_unchanged() {
    with_test_home(|state, _| {
        let path = crate::config::get_claude_settings_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = br#"{"env":{"KEEP_ME":"yes"}}"#;
        fs::write(&path, original).unwrap();
        let backup_path = crate::config::rolling_backup_path(&path);
        fs::create_dir_all(&backup_path).unwrap();
        let mut provider = Provider::with_id(
            QUICK_SETUP_CLAUDE_PROVIDER_ID.to_string(),
            "FyAgent Claude".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://new.example.test",
                    "ANTHROPIC_AUTH_TOKEN": "new-key",
                    "ANTHROPIC_MODEL": "new-model"
                }
            }),
            None,
        );
        provider.category = Some("custom".to_string());

        assert!(ProviderService::apply_quick_setup(state, AppType::Claude, provider).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    });
}
