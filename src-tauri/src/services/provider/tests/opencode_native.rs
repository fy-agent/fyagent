use super::*;

#[test]
fn native_opencode_common_config_excludes_provider_credentials() {
    let config = json!({
        "settings": {"baseURL": "https://native.example", "apiKey": "test", "timeout": 1000},
        "body": {"metadata": {"keep": true}}
    });
    let common: Value = serde_json::from_str(
        &ProviderService::extract_common_config_snippet_from_settings(AppType::OpenCode, &config)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        common,
        json!({"settings": {"timeout": 1000}, "body": {"metadata": {"keep": true}}})
    );
}

#[test]
#[serial]
fn native_opencode_provider_keeps_source_format_through_database_and_sync() {
    use crate::provider::OpenCodeConfigFormat;
    for native in [
        json!({}),
        json!({"models": {"alias": {"modelID": "upstream", "limit": {"input": 10000}}}}),
        json!({
            "package": "@opencode/ai/providers/anthropic",
            "settings": {"baseURL": "https://native.example", "apiKey": "test"},
            "headers": {"X-Tenant": "example"},
            "body": {"metadata": {"keep": true}},
            "models": {"model": {"capabilities": {"tools": true, "input": ["text"], "output": ["text"]}, "variants": [
                {"id": "low", "settings": {"reasoningEffort": "low"}},
                {"id": "high", "settings": {"reasoningEffort": "high"}}
            ]}}
        }),
    ] {
        with_test_home(|state, _| {
            // Also exercise upgrading an existing DB entry with no source metadata.
            let existing = Provider::with_id(
                "anthropic".into(),
                "Existing name".into(),
                native.clone(),
                None,
            );
            state.db.save_provider("opencode", &existing).unwrap();
            crate::opencode_config::set_provider_with_format(
                "anthropic",
                native.clone(),
                OpenCodeConfigFormat::V2,
            )
            .unwrap();
            assert_eq!(import_opencode_providers_from_live(state).unwrap(), 1);
            assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);
            let mut saved = state
                .db
                .get_provider_by_id("anthropic", "opencode")
                .unwrap()
                .unwrap();
            assert_eq!(saved.name, "Existing name");
            assert_eq!(saved.settings_config, native);
            assert_eq!(
                saved.meta.as_ref().unwrap().opencode_config_format,
                Some(OpenCodeConfigFormat::V2)
            );

            // Source metadata must survive removal and re-enabling even for {}.
            crate::opencode_config::remove_provider("anthropic").unwrap();
            live::write_live_snapshot(&AppType::OpenCode, &saved).unwrap();
            assert_eq!(
                crate::opencode_config::read_opencode_config().unwrap()["providers"]["anthropic"],
                native
            );
            saved.settings_config["name"] = json!("Edited native provider");
            let expected = saved.settings_config.clone();
            ProviderService::update(state, AppType::OpenCode, None, saved).unwrap();
            let config = crate::opencode_config::read_opencode_config().unwrap();
            assert_eq!(config["providers"]["anthropic"], expected);
            assert!(config.get("provider").is_none());

            let mut full = Provider::with_id(
                "anthropic".into(),
                "Full config".into(),
                json!({"providers": {"anthropic": expected}}),
                None,
            );
            live::write_live_snapshot(&AppType::OpenCode, &full).unwrap();
            let before =
                std::fs::read(crate::opencode_config::try_get_opencode_config_path().unwrap())
                    .unwrap();
            full.settings_config = json!({"providers": {"other": {}}});
            assert!(live::write_live_snapshot(&AppType::OpenCode, &full).is_err());
            assert_eq!(
                std::fs::read(crate::opencode_config::try_get_opencode_config_path().unwrap())
                    .unwrap(),
                before
            );
        });
    }
}

#[test]
#[serial]
fn malformed_native_opencode_provider_allows_legacy_import_update_and_sync() {
    use crate::provider::OpenCodeConfigFormat;
    for native in [
        json!({"package": false}),
        json!({"models": {"m": {"variants": {}}}}),
        json!({"settings": {"timeout": "1000"}}),
        json!({"models": {"m": {"limit": {"input": "1000"}}}}),
        json!({"models": {"m": {"capabilities": {"tools": true}}}}),
    ] {
        for existing in [false, true] {
            with_test_home(|state, _| {
                let provider = opencode_provider("shared");
                if existing {
                    state.db.save_provider("opencode", &provider).unwrap();
                }
                let mut expected = json!({
                    "provider": {"shared": provider.settings_config},
                    "providers": {"shared": native},
                    "model": "shared/gpt-4o"
                });
                write_json_file(
                    &crate::opencode_config::try_get_opencode_config_path().unwrap(),
                    &expected,
                )
                .unwrap();
                import_opencode_providers_from_live(state).unwrap();
                let mut saved = state
                    .db
                    .get_provider_by_id("shared", "opencode")
                    .unwrap()
                    .unwrap();
                assert_eq!(saved.settings_config, provider.settings_config, "{native}");
                assert_ne!(
                    saved
                        .meta
                        .as_ref()
                        .and_then(|meta| meta.opencode_config_format),
                    Some(OpenCodeConfigFormat::V2)
                );
                assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);

                saved.settings_config["options"]["apiKey"] = json!("fake-new");
                ProviderService::update(state, AppType::OpenCode, None, saved.clone()).unwrap();
                expected["provider"]["shared"] = saved.settings_config.clone();
                assert_eq!(
                    crate::opencode_config::read_opencode_config().unwrap(),
                    expected
                );
                assert_eq!(
                    state
                        .db
                        .get_provider_by_id("shared", "opencode")
                        .unwrap()
                        .unwrap()
                        .settings_config,
                    saved.settings_config
                );

                saved.settings_config["options"]["apiKey"] = json!("fake-synced");
                state.db.save_provider("opencode", &saved).unwrap();
                ProviderService::sync_current_provider_for_app(state, AppType::OpenCode).unwrap();
                expected["provider"]["shared"] = saved.settings_config;
                assert_eq!(
                    crate::opencode_config::read_opencode_config().unwrap(),
                    expected
                );
                assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);
            });
        }
    }
}

#[test]
#[serial]
fn invalid_native_opencode_edit_is_rejected_before_saving() {
    use crate::provider::OpenCodeConfigFormat;
    with_test_home(|state, _| {
        let native = json!({"settings": {"baseURL": "https://a.example"}});
        crate::opencode_config::set_provider_with_format(
            "native",
            native.clone(),
            OpenCodeConfigFormat::V2,
        )
        .unwrap();
        import_opencode_providers_from_live(state).unwrap();
        let mut edited = state
            .db
            .get_provider_by_id("native", "opencode")
            .unwrap()
            .unwrap();
        // OpenCode requires tools, input and output together.
        edited.settings_config = json!({"settings": {"baseURL": "https://b.example"}, "models": {"m": {"capabilities": {"tools": true}}}});

        let err = ProviderService::update(state, AppType::OpenCode, None, edited.clone())
            .unwrap_err()
            .to_string();
        assert!(err.contains("models.m.capabilities"), "{err}");
        edited.id = "added".into();
        assert!(ProviderService::add(state, AppType::OpenCode, edited, true).is_err());

        let saved = state
            .db
            .get_provider_by_id("native", "opencode")
            .unwrap()
            .unwrap();
        assert_eq!(saved.settings_config, native);
        assert!(state
            .db
            .get_provider_by_id("added", "opencode")
            .unwrap()
            .is_none());
        assert_eq!(
            crate::opencode_config::read_opencode_config().unwrap()["providers"]["native"],
            native
        );
    });
}

#[test]
#[serial]
fn full_opencode_config_writes_legacy_entry_behind_invalid_native() {
    with_test_home(|_, _| {
        let legacy =
            json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "v1"}, "models": {"m": {}}});
        let full = Provider::with_id(
            "shared".into(),
            "Full config".into(),
            json!({"provider": {"shared": legacy}, "providers": {"shared": {"package": false}}}),
            None,
        );
        live::write_live_snapshot(&AppType::OpenCode, &full).unwrap();
        let config = crate::opencode_config::read_opencode_config().unwrap();
        assert_eq!(config["provider"]["shared"], legacy);
        assert!(config.get("providers").is_none());
    });
}

#[test]
#[serial]
fn opencode_provider_roundtrip_preserves_fields_on_import_and_update() {
    with_test_home(|state, _| {
        let mut provider = opencode_provider("roundtrip-opencode");
        provider.settings_config["api"] = json!("https://api.example.com/v1");
        provider.settings_config["env"] = json!(["EXAMPLE_API_KEY"]);
        provider.settings_config["models"]["gpt-4o"]["limit"] = json!({
            "input": 120000,
            "context": 128000,
            "output": 8000
        });
        crate::opencode_config::set_provider(&provider.id, provider.settings_config.clone())
            .expect("seed opencode live provider");

        assert_eq!(import_opencode_providers_from_live(state).unwrap(), 1);
        let mut saved = state
            .db
            .get_provider_by_id(&provider.id, AppType::OpenCode.as_str())
            .unwrap()
            .expect("imported provider");
        assert_eq!(saved.settings_config, provider.settings_config);
        assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);

        saved.settings_config["options"]["apiKey"] = json!("updated-key");
        let expected = saved.settings_config.clone();
        ProviderService::update(state, AppType::OpenCode, None, saved)
            .expect("update imported provider");
        let live = crate::opencode_config::get_providers().unwrap();
        assert_eq!(live[&provider.id], expected);
    });
}

#[test]
#[serial]
fn opencode_provider_roundtrip_preserves_fields_on_live_write() {
    with_test_home(|_, _| {
        let mut provider = opencode_provider("write-opencode");
        provider.settings_config["api"] = json!("https://api.example.com/v1");
        provider.settings_config["env"] = json!(["EXAMPLE_API_KEY"]);
        provider.settings_config["models"]["gpt-4o"]["limit"] = json!({
            "input": 120000,
            "context": 128000,
            "output": 8000
        });
        let expected = provider.settings_config.clone();

        // Exercise the full-config fragment extraction as well as the writer.
        provider.settings_config = json!({
            "$schema": "https://opencode.ai/config.json",
            "provider": { provider.id.clone(): expected.clone() }
        });
        live::write_live_snapshot(&AppType::OpenCode, &provider).expect("write opencode provider");

        let live = crate::opencode_config::get_providers().unwrap();
        assert_eq!(live[&provider.id], expected);
    });
}
