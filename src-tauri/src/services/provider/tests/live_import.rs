use super::*;

#[test]
#[serial]
fn config_reliability_import_provider_documents_preserves_builtin_and_opaque_credentials_round_trip(
) {
    with_test_home(|state, _| {
        let opencode = json!({
            "name": "Builtin", "extension": { "nested": [1, null] },
            "options": { "custom": { "keep": true } },
            "models": { "builtin-model": { "limit": { "vendorLimit": 17 }, "variants": { "fast": {} } } }
        });
        crate::opencode_config::set_provider("builtin", opencode.clone()).unwrap();
        crate::opencode_config::set_provider(
            "neighbor",
            json!({"npm":"vendor-package", "models":{}}),
        )
        .unwrap();
        assert_eq!(import_opencode_providers_from_live(state).unwrap(), 2);
        let saved = state
            .db
            .get_provider_by_id("builtin", "opencode")
            .unwrap()
            .unwrap();
        assert_eq!(saved.settings_config, opencode);
        live::write_live_snapshot(&AppType::OpenCode, &saved).unwrap();
        assert_eq!(
            crate::opencode_config::get_providers().unwrap()["builtin"],
            opencode
        );
        assert!(crate::opencode_config::get_providers()
            .unwrap()
            .contains_key("neighbor"));
        assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);

        for (id, key) in [
            ("literal", Some(json!("FIXTURE-KEY"))),
            (
                "reference",
                Some(json!({"source":"env", "provider":"default", "id":"FIXTURE_ENV"})),
            ),
            (
                "opaque",
                Some(json!({"unknown":{"token":"FIXTURE-NESTED"}})),
            ),
            ("null", Some(Value::Null)),
            ("absent", None),
        ] {
            let mut config = json!({"baseUrl":"https://fixture.invalid/v1", "models":[{"id":"model", "extra":{"keep":true}}], "vendorExtension": [1,2]});
            if let Some(key) = key {
                config["apiKey"] = key;
            }
            crate::openclaw_config::set_provider(id, config.clone()).unwrap();
            assert_eq!(import_openclaw_providers_from_live(state).unwrap(), 1);
            let saved = state
                .db
                .get_provider_by_id(id, "openclaw")
                .unwrap()
                .unwrap();
            assert_eq!(saved.settings_config, config);
            if id != "literal" {
                assert!(
                    ProviderService::extract_credentials(&saved, &AppType::OpenClaw).is_err(),
                    "opaque credentials must not be stringified or resolved"
                );
            }
            live::write_live_snapshot(&AppType::OpenClaw, &saved).unwrap();
            assert_eq!(crate::openclaw_config::get_providers().unwrap()[id], config);
            assert_eq!(import_openclaw_providers_from_live(state).unwrap(), 0);
        }
        assert_eq!(crate::openclaw_config::get_providers().unwrap().len(), 5);
    });
}

#[test]
#[serial]
fn import_opencode_providers_from_live_marks_provider_as_live_managed() {
    with_test_home(|state, _| {
        let provider = opencode_provider("imported-opencode");
        crate::opencode_config::set_provider(&provider.id, provider.settings_config.clone())
            .expect("seed opencode live provider");

        let imported = import_opencode_providers_from_live(state)
            .expect("import opencode providers from live");
        assert_eq!(imported, 1);

        let saved = state
            .db
            .get_provider_by_id(&provider.id, AppType::OpenCode.as_str())
            .expect("query imported opencode provider")
            .expect("imported opencode provider should exist");
        assert_eq!(
            saved
                .meta
                .as_ref()
                .and_then(|meta| meta.live_config_managed),
            Some(true),
            "providers imported from live should be treated as live-managed"
        );
    });
}

#[test]
#[serial]
fn release_integration_opencode_import_and_generic_writer_reject_managed_projection() {
    with_test_home(|state, _| {
        let reserved = "fyagent-openai-opencode-fixture";
        let fragment = json!({"npm":"@ai-sdk/openai","options":{"baseURL":"http://127.0.0.1:15721/opencode/v1","apiKey":"PROXY_MANAGED"},"models":{"fixture":{}}});
        crate::opencode_config::set_provider(reserved, fragment.clone()).unwrap();
        crate::opencode_config::set_provider("legacy-projection", fragment.clone()).unwrap();
        assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);
        assert!(state.db.get_all_providers("opencode").unwrap().is_empty());
        let path = crate::opencode_config::get_opencode_config_path().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let mut provider = Provider::with_id(
            reserved.into(),
            "Subscription".into(),
            fragment.clone(),
            None,
        );
        assert!(live::write_live_snapshot(&AppType::OpenCode, &provider).is_err());
        provider.id = "older-managed-binding".into();
        provider.meta = Some(ProviderMeta {
            provider_type: Some("xai_oauth".into()),
            ..Default::default()
        });
        state.db.save_provider("opencode", &provider).unwrap();
        assert!(live::write_live_snapshot(&AppType::OpenCode, &provider).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    });
}

#[test]
#[serial]
fn import_opencode_providers_from_live_updates_existing_provider_from_live() {
    with_test_home(|state, _| {
        let provider = opencode_provider("existing-opencode");
        state
            .db
            .save_provider(AppType::OpenCode.as_str(), &provider)
            .expect("seed existing opencode provider");

        let mut live_settings = provider.settings_config.clone();
        live_settings.as_object_mut().unwrap().remove("name");
        live_settings["npm"] = Value::String("@ai-sdk/anthropic".to_string());
        live_settings["models"]["gpt-4o"]["name"] = Value::String("Claude Sonnet".to_string());
        crate::opencode_config::set_provider(&provider.id, live_settings)
            .expect("seed edited live opencode provider");

        let updated = import_opencode_providers_from_live(state)
            .expect("import opencode providers from live");
        assert_eq!(updated, 1);

        let saved = state
            .db
            .get_provider_by_id(&provider.id, AppType::OpenCode.as_str())
            .expect("query updated opencode provider")
            .expect("opencode provider should exist");
        assert_eq!(saved.name, provider.name);
        assert_eq!(saved.settings_config["npm"], json!("@ai-sdk/anthropic"));
        assert_eq!(
            saved.settings_config["models"]["gpt-4o"]["name"],
            json!("Claude Sonnet")
        );
    });
}
#[test]
#[serial]
fn import_openclaw_providers_from_live_marks_provider_as_live_managed() {
    with_test_home(|state, _| {
        let mut provider = openclaw_provider("imported-openclaw");
        provider.settings_config["models"] = json!([
            {
                "id": "claude-sonnet-4",
                "name": "Claude Sonnet 4"
            }
        ]);
        crate::openclaw_config::set_provider(&provider.id, provider.settings_config.clone())
            .expect("seed openclaw live provider");

        let imported = import_openclaw_providers_from_live(state)
            .expect("import openclaw providers from live");
        assert_eq!(imported, 1);

        let saved = state
            .db
            .get_provider_by_id(&provider.id, AppType::OpenClaw.as_str())
            .expect("query imported openclaw provider")
            .expect("imported openclaw provider should exist");
        assert_eq!(
            saved
                .meta
                .as_ref()
                .and_then(|meta| meta.live_config_managed),
            Some(true),
            "providers imported from live should be treated as live-managed"
        );
    });
}

#[test]
#[serial]
fn import_openclaw_providers_from_live_updates_existing_provider_from_live() {
    with_test_home(|state, _| {
        let mut provider = openclaw_provider("existing-openclaw");
        provider.settings_config["models"] = json!([
            {
                "id": "claude-sonnet-4",
                "name": "Claude Sonnet 4"
            }
        ]);
        state
            .db
            .save_provider(AppType::OpenClaw.as_str(), &provider)
            .expect("seed existing openclaw provider");

        let mut live_settings = provider.settings_config.clone();
        live_settings["baseUrl"] = Value::String("https://api.example.com/v1".to_string());
        live_settings["models"][0]["name"] = Value::String("Claude Sonnet 4.1".to_string());
        crate::openclaw_config::set_provider(&provider.id, live_settings)
            .expect("seed edited live openclaw provider");

        let updated = import_openclaw_providers_from_live(state)
            .expect("import openclaw providers from live");
        assert_eq!(updated, 1);

        let saved = state
            .db
            .get_provider_by_id(&provider.id, AppType::OpenClaw.as_str())
            .expect("query updated openclaw provider")
            .expect("openclaw provider should exist");
        assert_eq!(saved.name, provider.name);
        assert_eq!(
            saved.settings_config["baseUrl"],
            json!("https://api.example.com/v1")
        );
        assert_eq!(
            saved.settings_config["models"][0]["name"],
            json!("Claude Sonnet 4.1")
        );
    });
}

#[test]
#[serial]
fn import_hermes_providers_from_live_updates_existing_provider_from_live() {
    with_test_home(|state, _| {
        let provider = hermes_provider("existing-hermes");
        state
            .db
            .save_provider(AppType::Hermes.as_str(), &provider)
            .expect("seed existing hermes provider");

        let mut live_settings = provider.settings_config.clone();
        live_settings["base_url"] = Value::String("https://api.hermes.example/v1".to_string());
        live_settings["models"]["gpt-4o"]["name"] = Value::String("GPT-4o Updated".to_string());
        crate::hermes_config::set_provider(&provider.id, live_settings)
            .expect("seed edited live hermes provider");

        let updated =
            import_hermes_providers_from_live(state).expect("import hermes providers from live");
        assert_eq!(updated, 1);

        let saved = state
            .db
            .get_provider_by_id(&provider.id, AppType::Hermes.as_str())
            .expect("query updated hermes provider")
            .expect("hermes provider should exist");
        assert_eq!(saved.name, provider.name);
        assert_eq!(
            saved.settings_config["base_url"],
            json!("https://api.hermes.example/v1")
        );
        // models are denormalized from YAML dict to UI-friendly array by
        // get_providers(), so access by index rather than dict key
        assert_eq!(
            saved.settings_config["models"][0]["name"],
            json!("GPT-4o Updated")
        );
        assert_eq!(saved.settings_config["models"][0]["id"], json!("gpt-4o"));
    });
}

#[test]
#[serial]
fn sync_universal_to_apps_preserves_child_metadata() {
    with_test_home(|state, _home| {
        let mut universal = UniversalProvider::new(
            "metadata".into(),
            "Original".into(),
            "custom".into(),
            "https://old.example".into(),
            "old-key".into(),
        );
        universal.apps.claude = true;
        universal.apps.codex = true;
        universal.apps.gemini = true;
        universal.meta = Some(
            serde_json::from_value(json!({
                "usage_script": {"enabled": false, "language": "javascript", "code": "parent"}
            }))
            .unwrap(),
        );
        state.db.save_universal_provider(&universal).unwrap();
        ProviderService::sync_universal_to_apps(state, &universal.id).unwrap();

        let mut expected = Vec::new();
        for (index, app) in ["claude", "codex", "gemini"].iter().enumerate() {
            let id = format!("universal-{app}-metadata");
            let mut child = state.db.get_provider_by_id(&id, app).unwrap().unwrap();
            assert_eq!(
                serde_json::to_value(&child.meta).unwrap(),
                serde_json::to_value(&universal.meta).unwrap()
            );
            child.meta = Some(
                serde_json::from_value(json!({
                    "usage_script": {"enabled": true, "language": "javascript", "code": app,
                        "autoQueryInterval": 15},
                    "commonConfigEnabled": false,
                    "endpointAutoSelect": true
                }))
                .unwrap(),
            );
            child.created_at = Some(123 + index as i64);
            child.sort_index = Some(10 + index);
            child.settings_config["local_setting"] = json!(app);
            state.db.save_provider(app, &child).unwrap();
            state
                .db
                .add_custom_endpoint(app, &id, "https://extra.example")
                .unwrap();
            expected.push(child);
        }

        universal.name = "Updated".into();
        universal.base_url = "https://new.example".into();
        universal.api_key = "new-key".into();
        universal.notes = Some("shared note".into());
        universal.models = serde_json::from_value(json!({
            "claude": {"model": "claude-new"},
            "codex": {"model": "codex-new", "reasoningEffort": "low"},
            "gemini": {"model": "gemini-new"}
        }))
        .unwrap();
        // Both absent and present parent metadata must not overwrite child settings.
        for parent_meta in [None, universal.meta.clone()] {
            universal.meta = parent_meta;
            state.db.save_universal_provider(&universal).unwrap();
            ProviderService::sync_universal_to_apps(state, &universal.id).unwrap();
            for (app, before) in ["claude", "codex", "gemini"].iter().zip(&expected) {
                let after = state
                    .db
                    .get_provider_by_id(&before.id, app)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    serde_json::to_value(&after.meta).unwrap(),
                    serde_json::to_value(&before.meta).unwrap(),
                    "{app}"
                );
                assert_eq!(after.created_at, before.created_at, "{app}");
                assert_eq!(after.sort_index, before.sort_index, "{app}");
                assert_eq!(after.name, "Updated");
                assert_eq!(after.notes.as_deref(), Some("shared note"));
                assert_eq!(after.settings_config["local_setting"], json!(app));
                let generated = match *app {
                    "claude" => universal.to_claude_provider(),
                    "codex" => universal.to_codex_provider(),
                    _ => universal.to_gemini_provider(),
                }
                .unwrap();
                let mut expected_settings = before.settings_config.clone();
                universal::merge_json(&mut expected_settings, &generated.settings_config);
                let mut expected_provider = after.clone();
                expected_provider.settings_config = expected_settings;
                let expected_provider =
                    ProviderCredentials::comparison(&state.db, &expected_provider, &after)
                        .expect("compare through native credential projection");
                assert_eq!(after.settings_config, expected_provider.settings_config);
                assert_eq!(
                    state.db.get_all_providers(app).unwrap()[&before.id]
                        .meta
                        .as_ref()
                        .unwrap()
                        .custom_endpoints
                        .len(),
                    1
                );
            }
        }
    });
}

#[test]
#[serial]
fn sync_universal_to_apps_reprojects_current_child_to_live() {
    with_test_home(|state, _home| {
        let mut universal = UniversalProvider::new(
            "shared".to_string(),
            "Shared Relay".to_string(),
            "custom".to_string(),
            "https://api.new.example".to_string(),
            "new-key".to_string(),
        );
        universal.apps.claude = true;
        universal.models.claude = Some(ClaudeModelConfig {
            model: Some("claude-sonnet-4".to_string()),
            ..Default::default()
        });
        state
            .db
            .save_universal_provider(&universal)
            .expect("save universal provider");

        let child = universal
            .to_claude_provider()
            .expect("claude child provider");
        state
            .db
            .save_provider("claude", &child)
            .expect("seed child provider");
        state
            .db
            .set_current_provider("claude", &child.id)
            .expect("set current child");
        crate::settings::set_current_provider(&AppType::Claude, Some(&child.id))
            .expect("set local current child");

        let mut old_live = child.settings_config.clone();
        old_live["env"]["ANTHROPIC_BASE_URL"] =
            Value::String("https://api.old.example".to_string());
        write_json_file(&get_claude_settings_path(), &old_live).expect("seed old live");

        ProviderService::sync_universal_to_apps(state, "shared").expect("sync universal provider");

        let live: Value = read_json_file(&get_claude_settings_path()).expect("read live");
        assert_eq!(
            live["env"]["ANTHROPIC_BASE_URL"].as_str(),
            Some("https://api.new.example")
        );
        assert_eq!(
            live["env"]["ANTHROPIC_AUTH_TOKEN"].as_str(),
            Some("new-key")
        );
    });
}
