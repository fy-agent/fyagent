use super::*;

#[test]
#[serial]
fn codex_live_config_result_compares_exact_final_bytes_after_successful_mutation() {
    with_test_home(|_, _| {
        let config_path = get_codex_config_path();
        fs::create_dir_all(config_path.parent().expect("Codex config parent"))
            .expect("create Codex config directory");
        fs::write(&config_path, b"# unchanged\nmodel = \"fixture\"\n").expect("seed live config");

        let unchanged = ProviderService::with_live_config_result(AppType::Codex, || {
            Ok::<_, AppError>("unchanged")
        })
        .expect("read unchanged result");
        assert!(!unchanged.live_config_changed);
        assert_eq!(unchanged.value, "unchanged");
        assert_eq!(unchanged.app, AppType::Codex.as_str());

        let expected_final_bytes = b"# unchanged\r\nmodel = \"fixture\"\r\n";
        let changed = ProviderService::with_live_config_result(AppType::Codex, || {
            fs::write(&config_path, expected_final_bytes)
                .map_err(|error| AppError::io(&config_path, error))?;
            Ok::<_, AppError>(())
        })
        .expect("successful live mutation result");
        assert!(changed.live_config_changed, "line-ending bytes changed");

        let identical_final_bytes =
            ProviderService::with_live_config_result(AppType::Codex, || {
                fs::write(&config_path, expected_final_bytes)
                    .map_err(|error| AppError::io(&config_path, error))?;
                Ok::<_, AppError>(())
            })
            .expect("same final bytes result");
        assert!(
            !identical_final_bytes.live_config_changed,
            "a successful mutation with byte-identical final config must not request restart"
        );

        let non_codex =
            ProviderService::with_live_config_result(AppType::Claude, || Ok::<_, AppError>(()))
                .expect("non-Codex mutation result");
        assert!(!non_codex.live_config_changed);
    });
}

#[test]
#[serial]
fn source_targets_disclose_catalog_without_adding_it_to_config_only_quick_setup() {
    with_test_home(|_, _| {
        let mut provider = Provider::with_id(
            "catalog-source".to_string(),
            "Catalog source".to_string(),
            json!({"auth": {"OPENAI_API_KEY": "test-key"}, "config": "model = 'test-model'\n", "modelCatalog": {"models": [{"model": "test-model"}]}}),
            None,
        );
        let targets = ProviderService::source_write_targets(&AppType::Codex, &provider).unwrap();
        assert_eq!(targets.len(), 2);
        assert!(targets[0].path.ends_with("config.toml"));
        assert!(targets[1].path.ends_with("fyagent-model-catalog.json"));
        assert!(targets
            .iter()
            .all(|target| !target.path.ends_with("auth.json")));
        provider.id = QUICK_SETUP_CODEX_PROVIDER_ID.to_string();
        assert_eq!(
            ProviderService::source_write_targets(&AppType::Codex, &provider)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            ProviderService::quick_setup_write_targets(&AppType::Codex)
                .unwrap()
                .len(),
            1
        );
    });
}

#[test]
#[serial]
fn additive_switch_save_failure_restores_exact_live_preimage() {
    for app in [AppType::OpenCode, AppType::OpenClaw, AppType::Hermes] {
        for managed in [None, Some(false)] {
            for existing in [true, false] {
                with_test_home(|state, _| {
                    crate::settings::reload_settings().unwrap();
                    let (path, original) = match app {
                        AppType::OpenCode => (
                            crate::opencode_config::get_opencode_dir().join(if existing { "opencode.jsonc" } else { "opencode.json" }),
                            "// keep formatting\n{\n  \"provider\": {\"target\": {\"options\": {\"apiKey\": \"old\"}}, \"other\": {}},\n  \"theme\": \"keep\"\n}\n",
                        ),
                        AppType::OpenClaw => (
                            crate::openclaw_config::get_openclaw_config_path(),
                            "{\n  \"models\": {\"providers\": {\"target\": {\"apiKey\": \"old\"}, \"other\": {}}},\n  \"custom\": true\n}\n",
                        ),
                        AppType::Hermes => (
                            crate::hermes_config::get_hermes_config_path(),
                            "# keep formatting\nmodel:\n  provider: old-default\n  default: old-model\ncustom_providers:\n  - name: target\n    api_key: old\n  - name: other\n    api_key: keep\ncustom: true\n",
                        ),
                        _ => unreachable!(),
                    };
                    if existing {
                        fs::create_dir_all(path.parent().unwrap()).unwrap();
                        fs::write(&path, original).unwrap();
                    }
                    let mut provider = Provider::with_id(
                        "target".into(),
                        "Target".into(),
                        json!({"api_key": "new", "options": {"apiKey": "new"}, "models": [{"id": "new-model"}]}),
                        None,
                    );
                    if let Some(managed) = managed {
                        ProviderService::set_provider_live_config_managed(&mut provider, managed);
                    }
                    state.db.save_provider(app.as_str(), &provider).unwrap();
                    state
                        .db
                        .conn
                        .lock()
                        .unwrap()
                        .execute_batch(
                            "CREATE TRIGGER reject_live_marker BEFORE UPDATE ON providers
                             BEGIN SELECT RAISE(ABORT, 'forced marker save failure'); END;",
                        )
                        .unwrap();
                    let error = ProviderService::switch(state, app.clone(), "target")
                        .expect_err("marker persistence must fail")
                        .to_string();
                    assert!(error.contains("forced marker save failure"), "{error}");
                    assert!(
                        error.contains("checked compensating restoration completed"),
                        "{error}"
                    );
                    if existing {
                        assert_eq!(fs::read(&path).unwrap(), original.as_bytes(), "{app:?}");
                    } else {
                        assert!(!path.exists(), "new live file must be removed: {app:?}");
                    }
                    let saved = state
                        .db
                        .get_provider_by_id("target", app.as_str())
                        .unwrap()
                        .unwrap();
                    assert_eq!(
                        ProviderService::provider_live_config_managed(&saved),
                        managed
                    );

                    state
                        .db
                        .conn
                        .lock()
                        .unwrap()
                        .execute_batch("DROP TRIGGER reject_live_marker;")
                        .unwrap();
                    ProviderService::switch(state, app.clone(), "target").unwrap();
                    assert_ne!(fs::read(&path).unwrap(), original.as_bytes());
                    let saved = state
                        .db
                        .get_provider_by_id("target", app.as_str())
                        .unwrap()
                        .unwrap();
                    assert_eq!(
                        ProviderService::provider_live_config_managed(&saved),
                        Some(true)
                    );
                    if matches!(app, AppType::Hermes) {
                        let defaults = crate::hermes_config::get_model_config().unwrap().unwrap();
                        assert_eq!(defaults.provider.as_deref(), Some("target"));
                        assert_eq!(defaults.default.as_deref(), Some("new-model"));
                    }
                });
            }
        }
    }
}

#[test]
fn quick_setup_rollback_preserves_edit_after_owned_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, b"original").unwrap();
    let snapshot = QuickSetupFileSnapshot::capture(path.clone()).unwrap();
    let _scope = crate::config::file_mutation_scope();
    crate::config::atomic_write(&path, b"managed").unwrap();
    fs::write(&path, b"external").unwrap();
    let result = snapshot.restore();
    assert_eq!(fs::read(&path).unwrap(), b"external");
    assert!(result.is_err());
}

#[test]
fn additive_live_rollback_refuses_external_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, b"original").unwrap();
    let snapshot = QuickSetupFileSnapshot::capture(path.clone()).unwrap();
    let _scope = crate::config::file_mutation_scope();
    crate::config::atomic_write(&path, b"our write").unwrap();
    fs::write(&path, b"external edit").unwrap();
    assert!(snapshot.restore_owned().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external edit");
}

#[test]
#[serial]
fn additive_writer_rejects_edit_between_snapshot_and_read() {
    with_test_home(|state, _| {
        for app in [AppType::OpenCode, AppType::OpenClaw, AppType::Hermes] {
            let (path, original, external_bytes) = match app {
                AppType::OpenCode => (
                    crate::opencode_config::try_get_opencode_config_path().unwrap(),
                    "{}",
                    "{\"theme\":\"external\"}",
                ),
                AppType::OpenClaw => (
                    crate::openclaw_config::get_openclaw_config_path(),
                    "{}",
                    "{\"custom\":true}",
                ),
                AppType::Hermes => (
                    crate::hermes_config::get_hermes_config_path(),
                    "custom: original\n",
                    "custom: external\n",
                ),
                _ => unreachable!(),
            };
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, original).unwrap();
            let snapshot = QuickSetupFileSnapshot::capture(path.clone()).unwrap();
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let external = {
                let barrier = barrier.clone();
                let path = path.clone();
                std::thread::spawn(move || {
                    fs::write(path, external_bytes).unwrap();
                    barrier.wait();
                })
            };
            barrier.wait();
            let _operation = crate::config::file_mutation_scope();
            let input = snapshot.expected_input_scope().unwrap();
            let provider = Provider::with_id(
                "target".into(),
                "Target".into(),
                json!({"api_key": "new", "options": {"apiKey": "new"}, "models": [{"id": "new-model"}]}),
                None,
            );
            let error = live::write_live_with_common_config_at_path(
                state.db.as_ref(),
                &app,
                &provider,
                matches!(app, AppType::OpenCode).then_some(path.as_path()),
            )
            .expect_err("writer must reject stale preimage")
            .to_string();
            assert!(error.contains("config_external_change"), "{app:?}: {error}");
            drop(input);
            assert_eq!(fs::read(&path).unwrap(), external_bytes.as_bytes());
            assert!(snapshot.restore_owned().is_err());
            external.join().unwrap();
        }
    });
}

#[test]
#[serial]
fn opencode_writer_and_compensation_share_pinned_path() {
    with_test_home(|_, _| {
        for jsonc_exists in [false, true] {
            let dir = crate::opencode_config::get_opencode_dir();
            fs::create_dir_all(&dir).unwrap();
            let json = dir.join("opencode.json");
            let jsonc = dir.join("opencode.jsonc");
            fs::write(&json, b"{\"theme\":\"json\"}").unwrap();
            if jsonc_exists {
                fs::write(&jsonc, b"{\"theme\":\"jsonc\"}").unwrap();
            } else if jsonc.exists() {
                fs::remove_file(&jsonc).unwrap();
            }
            let path = crate::opencode_config::try_get_opencode_config_path().unwrap();
            let snapshot = QuickSetupFileSnapshot::capture(path.clone()).unwrap();
            if jsonc_exists {
                fs::remove_file(&jsonc).unwrap();
            } else {
                fs::write(&jsonc, b"{\"theme\":\"external\"}").unwrap();
            }
            let _operation = crate::config::file_mutation_scope();
            let input = snapshot.expected_input_scope().unwrap();
            let result = crate::opencode_config::set_provider_with_format_at_path(
                &path,
                "target",
                json!({"options": {"apiKey": "new"}}),
                crate::provider::OpenCodeConfigFormat::V1,
            );
            drop(input);
            if jsonc_exists {
                assert!(result.is_err());
                assert!(!jsonc.exists());
                assert!(snapshot.restore_owned().is_err());
            } else {
                result.unwrap();
                snapshot.restore_owned().unwrap();
                assert_eq!(fs::read(&json).unwrap(), snapshot.bytes.unwrap());
                assert_eq!(fs::read(&jsonc).unwrap(), b"{\"theme\":\"external\"}");
            }
        }
    });
}
