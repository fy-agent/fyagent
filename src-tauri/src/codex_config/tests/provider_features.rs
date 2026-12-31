use super::*;

fn feature_provider(
    config: &str,
    api_format: Option<&str>,
    image_extension_configured: Option<bool>,
) -> Provider {
    let mut provider = Provider::with_id(
        "fixture".to_owned(),
        "Fixture provider".to_owned(),
        json!({
            "auth": { "OPENAI_API_KEY": "fixture-key" },
            "config": config,
        }),
        None,
    );
    let meta = ProviderMeta {
        api_format: api_format.map(str::to_owned),
        image_extension_configured,
        ..ProviderMeta::default()
    };
    provider.meta = Some(meta);
    provider
}

fn feature_config(extra: &str) -> String {
    format!(
        r#"# keep leading comment
model_provider = "fixture"

[model_providers.fixture]
# keep provider comment
base_url = "https://gateway.example.test/v1"
wire_api = "responses"
unknown_scalar = 42
{extra}"#
    )
}

#[test]
fn feature_patch_preserves_comments_order_unknown_fields_and_unrelated_headers() {
    let config = feature_config(
        r#"http_headers = { "X-Company-ID" = "company", "User-Agent" = "fixture" } # keep header comment
"#,
    );
    let provider = feature_provider(&config, Some("openai_responses"), Some(false));

    let patched = patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: Some(true),
            websockets: Some(true),
        },
        false,
    )
    .expect("native-capability patch");

    assert!(patched.toml_text.contains("# keep leading comment"));
    assert!(patched.toml_text.contains("# keep provider comment"));
    assert!(patched.toml_text.contains("# keep header comment"));
    let base_url_at = patched.toml_text.find("base_url").unwrap();
    let wire_api_at = patched.toml_text.find("wire_api").unwrap();
    let unknown_at = patched.toml_text.find("unknown_scalar").unwrap();
    let headers_at = patched.toml_text.find("http_headers").unwrap();
    assert!(base_url_at < wire_api_at && wire_api_at < unknown_at && unknown_at < headers_at);

    let parsed: toml::Value = toml::from_str(&patched.toml_text).expect("patched TOML");
    let table = &parsed["model_providers"]["fixture"];
    assert_eq!(table["unknown_scalar"].as_integer(), Some(42));
    assert_eq!(
        table["http_headers"]["X-Company-ID"].as_str(),
        Some("company")
    );
    assert_eq!(
        table["http_headers"]["User-Agent"].as_str(),
        Some("fixture")
    );
    assert_eq!(
        table["http_headers"][CODEX_IMAGE_EXTENSION_HEADER].as_str(),
        Some(CODEX_IMAGE_EXTENSION_VALUE)
    );
    assert_eq!(table["supports_websockets"].as_bool(), Some(true));
    assert_eq!(patched.image_extension_configured, Some(true));
}

#[test]
fn image_header_is_case_insensitive_and_off_removes_only_the_controlled_key() {
    let config = feature_config(
        r#"http_headers = { "X-OpenAI-Actor-Authorization" = "local-image-extension", "X-Company-ID" = "company" }
"#,
    );
    let provider = feature_provider(&config, Some("openai_responses"), Some(true));
    assert!(matches!(
        analyze_codex_provider_features(&provider, false).image_extension,
        CodexImageExtensionState::On
    ));

    let on = patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: Some(true),
            websockets: None,
        },
        false,
    )
    .expect("idempotent on patch");
    assert_eq!(
        on.toml_text
            .to_ascii_lowercase()
            .matches(CODEX_IMAGE_EXTENSION_HEADER)
            .count(),
        1,
        "on must not add a second header case variant"
    );

    let off = patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: Some(false),
            websockets: None,
        },
        false,
    )
    .expect("off patch");
    let parsed: toml::Value = toml::from_str(&off.toml_text).expect("patched TOML");
    let headers = parsed["model_providers"]["fixture"]["http_headers"]
        .as_table()
        .expect("headers table");
    assert!(headers
        .keys()
        .all(|key| !key.eq_ignore_ascii_case(CODEX_IMAGE_EXTENSION_HEADER)));
    assert_eq!(headers["X-Company-ID"].as_str(), Some("company"));
    assert_eq!(off.image_extension_configured, Some(true));
}

#[test]
fn conflicting_or_nonstring_headers_are_repaired_only_by_explicit_toggle() {
    let conflicting = feature_config(
        r#"http_headers = { "x-openai-actor-authorization" = "local-image-extension", "X-OpenAI-Actor-Authorization" = "private-conflict-value" }
"#,
    );
    let provider = feature_provider(&conflicting, Some("openai_responses"), None);
    assert!(matches!(
        analyze_codex_provider_features(&provider, false).image_extension,
        CodexImageExtensionState::Conflict { .. }
    ));
    validate_codex_provider_features(&provider)
        .expect("unrelated provider fields may be saved with a header conflict");
    let mut saved_provider = provider.clone();
    prepare_codex_provider_features_for_save(&mut saved_provider, false)
        .expect("unrelated save preserves the conflict");
    assert_eq!(
        saved_provider.settings_config["config"].as_str(),
        Some(conflicting.as_str())
    );

    let repaired = patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: Some(false),
            websockets: None,
        },
        false,
    )
    .expect("explicit off removes every case variant");
    assert!(!repaired.toml_text.contains("private-conflict-value"));
    assert_eq!(
        repaired
            .toml_text
            .to_ascii_lowercase()
            .matches(CODEX_IMAGE_EXTENSION_HEADER)
            .count(),
        0
    );
    let repaired_on = patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: Some(true),
            websockets: None,
        },
        false,
    )
    .expect("explicit on normalizes every case variant");
    assert_eq!(
        repaired_on
            .toml_text
            .to_ascii_lowercase()
            .matches(CODEX_IMAGE_EXTENSION_HEADER)
            .count(),
        1
    );
    let parsed: toml::Value = toml::from_str(&repaired_on.toml_text).expect("normalized TOML");
    assert_eq!(
        parsed["model_providers"]["fixture"]["http_headers"][CODEX_IMAGE_EXTENSION_HEADER].as_str(),
        Some(CODEX_IMAGE_EXTENSION_VALUE)
    );
    assert_eq!(
        provider.settings_config["config"].as_str(),
        Some(conflicting.as_str())
    );
    assert_eq!(
        saved_provider
            .meta
            .as_ref()
            .and_then(|meta| meta.image_extension_configured),
        None,
        "conflict-only saves must leave the migration marker unfinished"
    );

    let invalid = feature_config("http_headers = [\"private-invalid-value\"]\n");
    let provider = feature_provider(&invalid, Some("openai_responses"), Some(true));
    validate_codex_provider_features(&provider)
        .expect("an unrelated save preserves an invalid header field");
    let repaired = patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: Some(true),
            websockets: None,
        },
        false,
    )
    .expect("explicit on replaces an invalid header field");
    assert!(!repaired.toml_text.contains("private-invalid-value"));
    let parsed: toml::Value = toml::from_str(&repaired.toml_text).expect("repaired TOML");
    assert_eq!(
        parsed["model_providers"]["fixture"]["http_headers"][CODEX_IMAGE_EXTENSION_HEADER].as_str(),
        Some(CODEX_IMAGE_EXTENSION_VALUE)
    );
    assert_eq!(
        provider.settings_config["config"].as_str(),
        Some(invalid.as_str())
    );

    let removed = patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: Some(false),
            websockets: None,
        },
        false,
    )
    .expect("explicit off deletes an invalid header field");
    let parsed: toml::Value = toml::from_str(&removed.toml_text).expect("repaired TOML");
    assert!(parsed["model_providers"]["fixture"]
        .get("http_headers")
        .is_none());
}

#[test]
fn legacy_marker_is_read_only_until_the_provider_is_saved() {
    let config = feature_config("# historical record has no owned header\n");
    let mut provider = feature_provider(&config, Some("openai_responses"), None);

    assert!(matches!(
        analyze_codex_provider_features(&provider, false).image_extension,
        CodexImageExtensionState::LegacyPendingOn
    ));
    assert_eq!(
        provider.settings_config["config"].as_str(),
        Some(config.as_str())
    );
    assert_eq!(
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.image_extension_configured),
        None
    );

    prepare_codex_provider_features_for_save(&mut provider, false)
        .expect("the real save applies the deferred default");
    let saved = provider.settings_config["config"].as_str().unwrap();
    let parsed: toml::Value = toml::from_str(saved).expect("saved TOML");
    assert_eq!(
        parsed["model_providers"]["fixture"]["http_headers"][CODEX_IMAGE_EXTENSION_HEADER].as_str(),
        Some(CODEX_IMAGE_EXTENSION_VALUE)
    );
    assert_eq!(
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.image_extension_configured),
        Some(true)
    );
}

#[test]
fn false_marker_is_unfinished_for_a_new_provider_and_is_completed_on_save() {
    let config = feature_config("");
    let mut provider = feature_provider(&config, Some("openai_responses"), Some(false));

    assert!(matches!(
        analyze_codex_provider_features(&provider, true).image_extension,
        CodexImageExtensionState::On
    ));

    prepare_codex_provider_features_for_save(&mut provider, true)
        .expect("new provider save applies the default");
    let saved: toml::Value = toml::from_str(
        provider.settings_config["config"]
            .as_str()
            .expect("saved config"),
    )
    .expect("saved TOML");
    assert_eq!(
        saved["model_providers"]["fixture"]["http_headers"][CODEX_IMAGE_EXTENSION_HEADER].as_str(),
        Some(CODEX_IMAGE_EXTENSION_VALUE)
    );
    assert_eq!(
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.image_extension_configured),
        Some(true)
    );
}

#[test]
fn false_marker_is_unfinished_for_a_historical_provider_and_is_completed_on_save() {
    let config = feature_config("# historical record has no owned header\n");
    let mut provider = feature_provider(&config, Some("openai_responses"), Some(false));

    assert!(matches!(
        analyze_codex_provider_features(&provider, false).image_extension,
        CodexImageExtensionState::LegacyPendingOn
    ));

    prepare_codex_provider_features_for_save(&mut provider, false)
        .expect("historical provider save applies the deferred default");
    let saved: toml::Value = toml::from_str(
        provider.settings_config["config"]
            .as_str()
            .expect("saved config"),
    )
    .expect("saved TOML");
    assert_eq!(
        saved["model_providers"]["fixture"]["http_headers"][CODEX_IMAGE_EXTENSION_HEADER].as_str(),
        Some(CODEX_IMAGE_EXTENSION_VALUE)
    );
    assert_eq!(
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.image_extension_configured),
        Some(true)
    );
}

#[test]
fn new_provider_explicit_image_intent_controls_patch_state_and_first_save() {
    let config = feature_config("");
    let provider = feature_provider(&config, Some("openai_responses"), None);
    assert!(matches!(
        analyze_codex_provider_features(&provider, true).image_extension,
        CodexImageExtensionState::On
    ));

    let enabled = patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: Some(true),
            websockets: None,
        },
        true,
    )
    .expect("new-provider on patch");
    assert!(matches!(
        enabled.state.image_extension,
        CodexImageExtensionState::On
    ));
    assert_eq!(enabled.image_extension_configured, Some(true));

    let disabled = patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: Some(false),
            websockets: None,
        },
        true,
    )
    .expect("new-provider off patch");
    assert!(matches!(
        disabled.state.image_extension,
        CodexImageExtensionState::Off
    ));
    assert_eq!(disabled.image_extension_configured, Some(true));

    let mut first_save = provider.clone();
    set_provider_config_text(&mut first_save, disabled.toml_text)
        .expect("apply form-only draft before save");
    first_save
        .meta
        .get_or_insert_with(ProviderMeta::default)
        .image_extension_configured = disabled.image_extension_configured;
    prepare_codex_provider_features_for_save(&mut first_save, true)
        .expect("explicit off survives first save");

    let saved: toml::Value = toml::from_str(
        first_save.settings_config["config"]
            .as_str()
            .expect("saved config"),
    )
    .expect("saved TOML");
    assert!(saved["model_providers"]["fixture"]
        .get("http_headers")
        .is_none());
    assert_eq!(
        first_save
            .meta
            .as_ref()
            .and_then(|meta| meta.image_extension_configured),
        Some(true)
    );
}

#[test]
fn websocket_is_editable_for_every_api_format_and_repairs_invalid_types() {
    let config = feature_config("supports_websockets = true\n");
    for api_format in ["openai_responses", "openai_chat", "anthropic"] {
        let provider = feature_provider(&config, Some(api_format), Some(false));
        let state = analyze_codex_provider_features(&provider, false);
        assert!(state.websockets.enabled, "format: {api_format}");
        assert!(state.websockets.compatible, "format: {api_format}");
        validate_codex_provider_features(&provider)
            .expect("every upstream format accepts the WebSocket field");

        let enabled = patch_codex_provider_features(
            &provider,
            &CodexProviderFeatureIntent {
                image_extension: None,
                websockets: Some(true),
            },
            false,
        )
        .expect("WebSocket remains enabled for every upstream format");
        let parsed: toml::Value = toml::from_str(&enabled.toml_text).expect("enabled TOML");
        assert_eq!(
            parsed["model_providers"]["fixture"]["supports_websockets"].as_bool(),
            Some(true),
            "format: {api_format}"
        );
    }

    let provider = feature_provider(&config, Some("openai_chat"), Some(false));

    let repaired = patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: None,
            websockets: Some(false),
        },
        false,
    )
    .expect("explicit false must remove the invalid field");
    let parsed: toml::Value = toml::from_str(&repaired.toml_text).expect("repaired TOML");
    assert!(parsed["model_providers"]["fixture"]
        .get("supports_websockets")
        .is_none());
    assert!(!repaired.toml_text.contains("supports_websockets = false"));

    let invalid = feature_config("supports_websockets = \"yes\"\n");
    let invalid_provider = feature_provider(&invalid, Some("anthropic"), Some(true));
    let invalid_state = analyze_codex_provider_features(&invalid_provider, false);
    assert!(invalid_state
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == CODEX_FEATURE_INVALID_WEBSOCKET));
    validate_codex_provider_features(&invalid_provider)
        .expect("invalid field type is non-blocking until its switch is used");
    let repaired = patch_codex_provider_features(
        &invalid_provider,
        &CodexProviderFeatureIntent {
            image_extension: None,
            websockets: Some(true),
        },
        false,
    )
    .expect("explicit on overwrites the invalid type");
    let parsed: toml::Value = toml::from_str(&repaired.toml_text).expect("repaired TOML");
    assert_eq!(
        parsed["model_providers"]["fixture"]["supports_websockets"].as_bool(),
        Some(true)
    );

    let removed = patch_codex_provider_features(
        &invalid_provider,
        &CodexProviderFeatureIntent {
            image_extension: None,
            websockets: Some(false),
        },
        false,
    )
    .expect("explicit off removes the invalid type");
    let parsed: toml::Value = toml::from_str(&removed.toml_text).expect("repaired TOML");
    assert!(parsed["model_providers"]["fixture"]
        .get("supports_websockets")
        .is_none());
}

#[test]
fn invalid_toml_is_visible_but_remains_the_only_capability_write_blocker() {
    let provider = feature_provider("[model_providers.fixture\n", None, None);
    let state = analyze_codex_provider_features(&provider, false);
    assert!(!state.applicable);
    assert!(state
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == CODEX_FEATURE_INVALID_TOML));
    assert!(validate_codex_provider_features(&provider).is_err());
    assert!(patch_codex_provider_features(
        &provider,
        &CodexProviderFeatureIntent {
            image_extension: Some(true),
            websockets: None,
        },
        false,
    )
    .is_err());
    assert_eq!(
        provider.settings_config["config"].as_str(),
        Some("[model_providers.fixture\n")
    );
}

#[test]
fn feature_controls_apply_to_reserved_official_managed_and_third_party_providers() {
    let no_credential = feature_config("");
    let provider = Provider::with_id(
        "fixture".to_owned(),
        "Fixture provider".to_owned(),
        json!({ "auth": { "OPENAI_API_KEY": "" }, "config": no_credential }),
        None,
    );
    assert!(analyze_codex_provider_features(&provider, false).applicable);

    let official_url = feature_config("").replace(
        "https://gateway.example.test/v1",
        "https://api.openai.com/v1",
    );
    let provider = feature_provider(&official_url, Some("openai_responses"), Some(false));
    assert!(analyze_codex_provider_features(&provider, false).applicable);

    let mut provider = feature_provider(&feature_config(""), Some("openai_responses"), Some(false));
    provider.category = Some("official".to_owned());
    let official_state = analyze_codex_provider_features(&provider, false);
    assert!(official_state.applicable);
    assert!(matches!(
        official_state.image_extension,
        CodexImageExtensionState::Off
    ));

    let reserved_config = feature_config(&format!(
            "supports_websockets = true\nhttp_headers = {{ \"{CODEX_IMAGE_EXTENSION_HEADER}\" = \"{CODEX_IMAGE_EXTENSION_VALUE}\" }}\n"
        ))
            .replace("model_provider = \"fixture\"", "model_provider = \"OpenAI\"")
            .replace("[model_providers.fixture]", "[model_providers.OpenAI]");
    let reserved = feature_provider(&reserved_config, Some("openai_responses"), None);
    let reserved_state = analyze_codex_provider_features(&reserved, false);
    assert!(reserved_state.applicable);
    assert!(matches!(
        reserved_state.image_extension,
        CodexImageExtensionState::On
    ));
    assert!(reserved_state.websockets.enabled);

    let mut managed = feature_provider(&feature_config(""), Some("openai_responses"), None);
    managed
        .meta
        .get_or_insert_with(ProviderMeta::default)
        .provider_type = Some("codex_oauth".to_owned());
    assert!(analyze_codex_provider_features(&managed, false).applicable);
}

#[test]
fn official_provider_delays_generation_and_only_removes_an_owned_empty_skeleton() {
    let mut official = feature_provider("", Some("openai_responses"), None);
    official.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_owned();
    official.category = Some("official".to_owned());

    let initial = analyze_codex_provider_features(&official, false);
    assert!(initial.applicable);
    assert!(!initial.provider_table_found);
    assert!(matches!(
        initial.image_extension,
        CodexImageExtensionState::Off
    ));
    assert!(!initial.websockets.enabled);
    assert_eq!(codex_provider_config_text(&official), "");

    let enabled = patch_codex_provider_features(
        &official,
        &CodexProviderFeatureIntent {
            image_extension: Some(true),
            websockets: None,
        },
        false,
    )
    .expect("first explicit capability creates the official skeleton");
    assert_eq!(
        enabled.codex_native_capabilities_generated_provider,
        Some(true)
    );
    let enabled_doc: toml::Value =
        toml::from_str(&enabled.toml_text).expect("generated official TOML");
    assert_eq!(
        enabled_doc["model_provider"].as_str(),
        Some(FYAGENT_CODEX_MODEL_PROVIDER_ID)
    );
    let table = &enabled_doc["model_providers"][FYAGENT_CODEX_MODEL_PROVIDER_ID];
    assert_eq!(table["name"].as_str(), Some("OpenAI"));
    assert_eq!(table["requires_openai_auth"].as_bool(), Some(true));
    assert_eq!(table["wire_api"].as_str(), Some("responses"));
    assert_eq!(
        table["http_headers"][CODEX_IMAGE_EXTENSION_HEADER].as_str(),
        Some(CODEX_IMAGE_EXTENSION_VALUE)
    );
    assert!(table.get("supports_websockets").is_none());

    set_provider_config_text(&mut official, enabled.toml_text).expect("apply form draft");
    official
        .meta
        .get_or_insert_with(ProviderMeta::default)
        .codex_native_capabilities_generated_provider = Some(true);
    let disabled = patch_codex_provider_features(
        &official,
        &CodexProviderFeatureIntent {
            image_extension: Some(false),
            websockets: None,
        },
        false,
    )
    .expect("last disabled capability removes the owned skeleton");
    assert_eq!(
        disabled.codex_native_capabilities_generated_provider,
        Some(false)
    );
    assert!(disabled.toml_text.trim().is_empty());
}

#[test]
fn official_provider_keeps_a_user_extended_generated_table() {
    let config = r#"model_provider = "custom"

[model_providers.custom]
name = "OpenAI"
requires_openai_auth = true
wire_api = "responses"
supports_websockets = true
user_extension = "keep-me"
"#;
    let mut official = feature_provider(config, Some("openai_responses"), None);
    official.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_owned();
    official.category = Some("official".to_owned());
    official
        .meta
        .get_or_insert_with(ProviderMeta::default)
        .codex_native_capabilities_generated_provider = Some(true);

    let disabled = patch_codex_provider_features(
        &official,
        &CodexProviderFeatureIntent {
            image_extension: None,
            websockets: Some(false),
        },
        false,
    )
    .expect("disable WebSocket without deleting user extensions");
    let doc: toml::Value = toml::from_str(&disabled.toml_text).expect("patched TOML");
    assert_eq!(doc["model_provider"].as_str(), Some("custom"));
    let table = &doc["model_providers"]["custom"];
    assert_eq!(table["user_extension"].as_str(), Some("keep-me"));
    assert!(table.get("supports_websockets").is_none());
    assert_eq!(disabled.codex_native_capabilities_generated_provider, None);
}

#[test]
fn official_provider_never_claims_or_removes_a_preexisting_custom_table() {
    let config = r#"[model_providers.custom]
name = "OpenAI"
requires_openai_auth = true
wire_api = "responses"
"#;
    let mut official = feature_provider(config, Some("openai_responses"), None);
    official.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_owned();
    official.category = Some("official".to_owned());

    let enabled = patch_codex_provider_features(
        &official,
        &CodexProviderFeatureIntent {
            image_extension: None,
            websockets: Some(true),
        },
        false,
    )
    .expect("reuse the user's existing custom table");
    assert_eq!(enabled.codex_native_capabilities_generated_provider, None);

    set_provider_config_text(&mut official, enabled.toml_text).expect("apply form draft");
    let disabled = patch_codex_provider_features(
        &official,
        &CodexProviderFeatureIntent {
            image_extension: None,
            websockets: Some(false),
        },
        false,
    )
    .expect("disable WebSocket without claiming the user's table");
    assert_eq!(disabled.codex_native_capabilities_generated_provider, None);
    let doc: toml::Value = toml::from_str(&disabled.toml_text).expect("patched TOML");
    assert_eq!(doc["model_provider"].as_str(), Some("custom"));
    assert_eq!(
        doc["model_providers"]["custom"]["name"].as_str(),
        Some("OpenAI")
    );
    assert!(doc["model_providers"]["custom"]
        .get("supports_websockets")
        .is_none());
}

#[test]
fn websocket_save_warning_classifier_covers_models_catalog_and_proxy_risks() {
    let websocket_config =
        |models: &str| format!("{models}{}", feature_config("supports_websockets = true\n"));

    let gpt = feature_provider(
        &websocket_config("model = \"gpt-5.6-sol\"\nreview_model = \"openai/GPT-5.6-sol\"\n"),
        Some("openai_responses"),
        Some(true),
    );
    assert!(codex_provider_save_warning_codes(&gpt, false).is_empty());

    let non_gpt = feature_provider(
        &websocket_config("model = \"grok-4.5\"\n"),
        Some("openai_chat"),
        Some(true),
    );
    assert_eq!(
        codex_provider_save_warning_codes(&non_gpt, false),
        vec![CODEX_WEBSOCKET_NON_GPT_MODEL_WARNING]
    );

    let empty_basename = feature_provider(
        &websocket_config("model = \"vendor/\"\n"),
        Some("openai_responses"),
        Some(true),
    );
    assert_eq!(
        codex_provider_save_warning_codes(&empty_basename, false),
        vec![CODEX_WEBSOCKET_NON_GPT_MODEL_WARNING],
        "only an empty original model string is ignored"
    );

    let mut mixed_catalog = feature_provider(
        &websocket_config("model = \"vendor/gpt-5.6-sol\"\n"),
        Some("anthropic"),
        Some(true),
    );
    mixed_catalog.settings_config["modelCatalog"] = json!({
        "models": [
            { "model": "openai/GPT-5.6-sol" },
            { "model": "vendor/qwen3" },
            { "model": "" }
        ]
    });
    assert_eq!(
        codex_provider_save_warning_codes(&mixed_catalog, false),
        vec![CODEX_WEBSOCKET_NON_GPT_MODEL_WARNING]
    );

    let no_models = feature_provider(
        &feature_config("supports_websockets = true\n"),
        Some("openai_responses"),
        Some(true),
    );
    assert!(codex_provider_save_warning_codes(&no_models, false).is_empty());
    assert_eq!(
        codex_provider_save_warning_codes(&no_models, true),
        vec![CODEX_WEBSOCKET_PROXY_MAY_BE_UNSUPPORTED_WARNING]
    );
    assert_eq!(
        codex_provider_save_warning_codes(&non_gpt, true),
        vec![
            CODEX_WEBSOCKET_NON_GPT_MODEL_WARNING,
            CODEX_WEBSOCKET_PROXY_MAY_BE_UNSUPPORTED_WARNING,
        ]
    );

    let websocket_off = feature_provider(
        &websocket_config("model = \"grok-4.5\"\n")
            .replace("supports_websockets = true", "# WebSocket disabled"),
        Some("openai_responses"),
        Some(true),
    );
    assert!(codex_provider_save_warning_codes(&websocket_off, true).is_empty());
}
