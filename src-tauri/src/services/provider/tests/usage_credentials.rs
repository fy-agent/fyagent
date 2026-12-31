use super::*;

#[test]
#[serial]
fn add_clears_usage_credentials_that_match_provider_config() {
    with_test_home(|state, _| {
        let provider = codex_provider_with_usage(
            "codex-a",
            "https://api.a.example/v1/",
            "sk-a",
            Some(" sk-a "),
            Some(" https://api.a.example/v1/ "),
            None,
        );

        ProviderService::add(state, AppType::Codex, provider, false).expect("add provider");

        let saved = state
            .db
            .get_provider_by_id("codex-a", AppType::Codex.as_str())
            .expect("query saved provider")
            .expect("saved provider should exist");
        let script = saved
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
            .expect("usage script should remain");

        assert_eq!(script.api_key, None);
        assert_eq!(script.base_url, None);
    });
}

#[test]
#[serial]
fn add_draft_preserves_the_existing_live_config_and_current_provider() {
    with_test_home(|state, _| {
        let original_live = b"# existing user-managed Codex configuration\nmodel = \"fixture\"\n";
        write_test_codex_live_config(original_live);

        let provider = codex_provider_with_usage(
            "deeplink-draft",
            "https://draft.example.test/v1",
            "draft-only-key",
            None,
            None,
            None,
        );

        ProviderService::add_draft(state, AppType::Codex, provider)
            .expect("store deep-link provider as a draft");

        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("read current provider"),
            None,
            "a draft must not become current merely because no provider was selected",
        );
        assert_eq!(
            fs::read(get_codex_config_path()).expect("read preserved live config"),
            original_live,
            "a draft must not write a live configuration",
        );
        assert!(
            state
                .db
                .get_provider_by_id("deeplink-draft", AppType::Codex.as_str())
                .expect("query saved draft")
                .is_some(),
            "the draft must still be available for a later explicit switch",
        );
    });
}

#[test]
#[serial]
fn update_preserves_usage_credentials_that_only_match_previous_config() {
    with_test_home(|state, _| {
        let provider = codex_provider_with_usage(
            "codex-usage-old",
            "https://api.a.example/v1/",
            "sk-a",
            Some("sk-a"),
            Some("https://api.a.example/v1/"),
            None,
        );
        state
            .db
            .save_provider(AppType::Codex.as_str(), &provider)
            .expect("seed provider with explicit usage credentials");

        let mut updated = provider.clone();
        updated.settings_config = codex_settings("https://api.b.example/v1/", "sk-b");

        ProviderService::update(state, AppType::Codex, None, updated)
            .expect("update provider main credentials");

        let saved = state
            .db
            .get_provider_by_id("codex-usage-old", AppType::Codex.as_str())
            .expect("query updated provider")
            .expect("updated provider should exist");
        let serialized = serde_json::to_string(&saved).unwrap();
        for secret in [
            "sk-main", "sk-usage", "sk-plan", "sk-a", "ak-test", "sk-test",
        ] {
            assert!(!serialized.contains(secret));
        }
        let saved = ProviderCredentials::resolve(&state.db, "codex", &saved).unwrap();
        let script = saved
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
            .expect("usage script should remain");

        assert_eq!(script.api_key.as_deref(), Some("sk-a"));
        assert_eq!(
            script.base_url.as_deref(),
            Some("https://api.a.example/v1/")
        );
        assert_eq!(
            saved.resolve_usage_credentials(&AppType::Codex),
            ("https://api.b.example/v1".to_string(), "sk-b".to_string())
        );
    });
}

#[test]
#[serial]
fn copied_provider_uses_edited_credentials_after_add_clears_mirrored_usage_credentials() {
    with_test_home(|state, _| {
        let copied_provider = codex_provider_with_usage(
            "codex-copy",
            "https://api.a.example/v1/",
            "sk-a",
            Some("sk-a"),
            Some("https://api.a.example/v1/"),
            None,
        );

        ProviderService::add(state, AppType::Codex, copied_provider, false)
            .expect("add copied provider");

        let saved_after_add = state
            .db
            .get_provider_by_id("codex-copy", AppType::Codex.as_str())
            .expect("query copied provider")
            .expect("copied provider should exist");
        let script_after_add = saved_after_add
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
            .expect("usage script should remain");
        assert_eq!(script_after_add.api_key, None);
        assert_eq!(script_after_add.base_url, None);

        let mut edited_provider = saved_after_add.clone();
        edited_provider.settings_config = codex_settings("https://api.b.example/v1/", "sk-b");

        ProviderService::update(state, AppType::Codex, None, edited_provider)
            .expect("edit copied provider credentials");

        let saved_after_update = state
            .db
            .get_provider_by_id("codex-copy", AppType::Codex.as_str())
            .expect("query edited provider")
            .expect("edited provider should exist");
        let script_after_update = saved_after_update
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
            .expect("usage script should remain");

        assert_eq!(script_after_update.api_key, None);
        assert_eq!(script_after_update.base_url, None);
        assert_eq!(
            ProviderCredentials::resolve(&state.db, "codex", &saved_after_update)
                .unwrap()
                .resolve_usage_credentials(&AppType::Codex),
            ("https://api.b.example/v1".to_string(), "sk-b".to_string())
        );
    });
}

#[test]
#[serial]
fn update_clears_usage_credentials_that_match_current_config() {
    with_test_home(|state, _| {
        let provider = codex_provider_with_usage(
            "codex-current",
            "https://api.a.example/v1",
            "sk-a",
            Some("sk-usage"),
            Some("https://usage.example/api"),
            None,
        );
        state
            .db
            .save_provider(AppType::Codex.as_str(), &provider)
            .expect("seed provider with distinct usage credentials");

        let mut updated = provider.clone();
        updated.settings_config = codex_settings("https://api.b.example/v1/", "sk-b");
        updated.meta = Some(ProviderMeta {
            usage_script: Some(usage_script_with_credentials(
                Some(" sk-b "),
                Some(" https://api.b.example/v1/ "),
                None,
            )),
            ..Default::default()
        });

        ProviderService::update(state, AppType::Codex, None, updated)
            .expect("update provider with redundant usage credentials");

        let saved = state
            .db
            .get_provider_by_id("codex-current", AppType::Codex.as_str())
            .expect("query updated provider")
            .expect("updated provider should exist");
        let script = saved
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
            .expect("usage script should remain");

        assert_eq!(script.api_key, None);
        assert_eq!(script.base_url, None);
    });
}

#[test]
#[serial]
fn add_preserves_distinct_usage_credentials() {
    with_test_home(|state, _| {
        let provider = codex_provider_with_usage(
            "codex-distinct",
            "https://api.main.example/v1",
            "sk-main",
            Some("sk-usage"),
            Some("https://usage.example/api"),
            None,
        );

        ProviderService::add(state, AppType::Codex, provider, false).expect("add provider");

        let saved = state
            .db
            .get_provider_by_id("codex-distinct", AppType::Codex.as_str())
            .expect("query saved provider")
            .expect("saved provider should exist");
        let serialized = serde_json::to_string(&saved).unwrap();
        for secret in [
            "sk-main", "sk-usage", "sk-plan", "sk-a", "ak-test", "sk-test",
        ] {
            assert!(!serialized.contains(secret));
        }
        let saved = ProviderCredentials::resolve(&state.db, "codex", &saved).unwrap();
        let script = saved
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
            .expect("usage script should remain");

        assert_eq!(script.api_key.as_deref(), Some("sk-usage"));
        assert_eq!(
            script.base_url.as_deref(),
            Some("https://usage.example/api")
        );
    });
}

#[test]
#[serial]
fn add_does_not_clear_token_plan_credentials() {
    with_test_home(|state, _| {
        let provider = codex_provider_with_usage(
            "codex-token-plan",
            "https://api.plan.example/v1",
            "sk-plan",
            Some("sk-plan"),
            Some("https://api.plan.example/v1"),
            Some("token_plan"),
        );

        ProviderService::add(state, AppType::Codex, provider, false).expect("add provider");

        let saved = state
            .db
            .get_provider_by_id("codex-token-plan", AppType::Codex.as_str())
            .expect("query saved provider")
            .expect("saved provider should exist");
        let serialized = serde_json::to_string(&saved).unwrap();
        for secret in [
            "sk-main", "sk-usage", "sk-plan", "sk-a", "ak-test", "sk-test",
        ] {
            assert!(!serialized.contains(secret));
        }
        let saved = ProviderCredentials::resolve(&state.db, "codex", &saved).unwrap();
        let script = saved
            .meta
            .as_ref()
            .and_then(|meta| meta.usage_script.as_ref())
            .expect("usage script should remain");

        assert_eq!(script.api_key.as_deref(), Some("sk-plan"));
        assert_eq!(
            script.base_url.as_deref(),
            Some("https://api.plan.example/v1")
        );
        assert_eq!(script.access_key_id.as_deref(), Some("ak-test"));
        assert_eq!(script.secret_access_key.as_deref(), Some("sk-test"));
    });
}

#[test]
fn validate_provider_settings_rejects_missing_auth() {
    let provider = Provider::with_id(
        "codex".into(),
        "Codex".into(),
        json!({ "config": "base_url = \"https://example.com\"" }),
        None,
    );
    let err = ProviderService::validate_provider_settings(&AppType::Codex, &provider)
        .expect_err("missing auth should be rejected");
    assert!(
        err.to_string().contains("auth"),
        "expected auth error, got {err:?}"
    );
}

#[test]
fn validate_provider_settings_rejects_negative_cost_multiplier() {
    let mut provider = Provider::with_id(
        "claude".into(),
        "Claude".into(),
        json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "token",
                "ANTHROPIC_BASE_URL": "https://claude.example"
            }
        }),
        None,
    );
    provider.meta = Some(ProviderMeta {
        cost_multiplier: Some("-1".to_string()),
        ..ProviderMeta::default()
    });

    let err = ProviderService::validate_provider_settings(&AppType::Claude, &provider)
        .expect_err("negative multiplier should be rejected");
    assert!(matches!(
        err,
        AppError::Localized {
            key: "error.invalidMultiplier",
            ..
        }
    ));
}

#[test]
fn extract_credentials_returns_expected_values() {
    let provider = Provider::with_id(
        "claude".into(),
        "Claude".into(),
        json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "token",
                "ANTHROPIC_BASE_URL": "https://claude.example"
            }
        }),
        None,
    );
    let (api_key, base_url) =
        ProviderService::extract_credentials(&provider, &AppType::Claude).unwrap();
    assert_eq!(api_key, "token");
    assert_eq!(base_url, "https://claude.example");
}

#[test]
fn extract_codex_credentials_uses_active_route_and_ignores_inactive_or_commented_urls() {
    let config = r#"model_provider = "active"
# base_url = "https://commented.example/v1"
[model_providers.inactive]
base_url = "https://inactive.example/v1"
[model_providers.active]
base_url = "https://active.example/v1"
"#;
    let provider = Provider::with_id(
        "codex".into(),
        "Codex".into(),
        json!({"auth": {"OPENAI_API_KEY": "fixture-key"}, "config": config}),
        None,
    );
    let (key, url) = ProviderService::extract_credentials(&provider, &AppType::Codex)
        .expect("active route should be available");
    assert_eq!(key, "fixture-key");
    assert_eq!(url, "https://active.example/v1");

    for config in [
        "model_provider = 'missing'\n[model_providers.inactive]\nbase_url = 'https://inactive.example/v1'",
        "# base_url = 'https://commented.example/v1'",
        "model_provider = 'active'\n[model_providers.active]\nbase_url = ''",
        "model_provider = [invalid toml",
    ] {
        let provider = Provider::with_id(
            "codex".into(),
            "Codex".into(),
            json!({"auth": {"OPENAI_API_KEY": "fixture-key"}, "config": config}),
            None,
        );
        assert!(matches!(
            ProviderService::extract_credentials(&provider, &AppType::Codex),
            Err(AppError::Localized {
                key: "provider.codex.base_url.missing",
                ..
            })
        ));
    }
}
