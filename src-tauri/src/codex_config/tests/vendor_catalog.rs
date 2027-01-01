use super::*;

const DEEPSEEK_NATIVE_CONFIG: &str = r#"model = "deepseek-v4-flash"
model_provider = "custom"

[model_providers.custom]
name = "deepseek"
base_url = "https://api.deepseek.com"
wire_api = "responses"
"#;

#[test]
fn deepseek_host_native_catalog_mirrors_official_entries() {
    // DeepSeek publishes an official Codex models.json (freeform
    // apply_patch + GPT-5 harness + low/high/max reasoning levels). For a
    // deepseek.com native provider the generated catalog must mirror it
    // verbatim instead of the stripped neutral template — the harness
    // tells the model to use apply_patch, so stripping the tool while
    // keeping the harness would be self-inconsistent.
    let settings = json!({
        "modelCatalog": {
            "models": [
                { "model": "deepseek-flash", "displayName": "DeepSeek Flash" },
                { "model": "deepseek-v4-pro", "contextWindow": 500_000 }
            ]
        }
    });

    let catalog = codex_model_catalog_from_settings(
        &settings,
        DEEPSEEK_NATIVE_CONFIG,
        CodexCatalogToolProfile::NativeResponses,
    )
    .expect("vendor catalog generation should not error")
    .expect("non-empty modelCatalog must yield a catalog");

    let flash = &catalog["models"][0];
    assert_eq!(
        flash.get("slug").and_then(|v| v.as_str()),
        Some("deepseek-flash")
    );
    assert_eq!(
        flash.get("apply_patch_tool_type").and_then(|v| v.as_str()),
        Some("freeform"),
        "official DeepSeek entries keep the freeform apply_patch grant"
    );
    assert!(
        flash
            .get("base_instructions")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.starts_with("You are Codex, an agent based on GPT-5")),
        "official GPT-5 harness must survive verbatim"
    );
    let efforts: Vec<&str> = flash["supported_reasoning_levels"]
        .as_array()
        .expect("official reasoning levels array")
        .iter()
        .filter_map(|level| level.get("effort").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(efforts, vec!["low", "high", "max"]);
    // DeepSeek has no tool_search support; `true` makes Codex defer MCP
    // tools behind tool search, so none can ever be called (#6647).
    assert_eq!(flash.get("supports_search_tool"), Some(&json!(false)));
    assert_eq!(
        flash.get("web_search_tool_type").and_then(|v| v.as_str()),
        Some("text")
    );
    assert_eq!(
        flash.get("supports_reasoning_summaries"),
        Some(&json!(true))
    );
    // deepseek-flash accepts image input per the vendor's own catalog and
    // vision guide (api-docs.deepseek.com/guides/vision); the legacy
    // deepseek-v4-flash alias routes to it and must not be gated (#7283).
    assert_eq!(
        flash.get("input_modalities"),
        Some(&json!(["text", "image"]))
    );
    assert!(
        flash.get("model_messages").is_some(),
        "official entries are mirrored verbatim, incl. model_messages"
    );
    // No explicit contextWindow on the row: the official 1m window must
    // survive instead of being clobbered by the 128k default.
    assert_eq!(
        flash.get("context_window").and_then(|v| v.as_u64()),
        Some(1_048_576)
    );
    // Explicit user display name still wins over the official one.
    assert_eq!(
        flash.get("display_name").and_then(|v| v.as_str()),
        Some("DeepSeek Flash")
    );

    let pro = &catalog["models"][1];
    assert_eq!(
        pro.get("slug").and_then(|v| v.as_str()),
        Some("deepseek-v4-pro")
    );
    // Explicit user context window override wins…
    assert_eq!(
        pro.get("context_window").and_then(|v| v.as_u64()),
        Some(500_000)
    );
    assert_eq!(
        pro.get("max_context_window").and_then(|v| v.as_u64()),
        Some(500_000)
    );
    // …while the untouched official display name is kept.
    assert_eq!(
        pro.get("display_name").and_then(|v| v.as_str()),
        Some("DeepSeek-V4-Pro")
    );
}

#[test]
fn deepseek_official_catalog_unknown_model_clones_flagship() {
    // A user-added model id the official file doesn't know keeps the
    // gateway's capability profile (clone of the flagship entry) without
    // impersonating it: own slug/name, demoted priority, and the official
    // context window rather than the 128k synthetic default.
    let settings = json!({
        "modelCatalog": { "models": [{ "model": "deepseek-v4-lite" }] }
    });

    let catalog = codex_model_catalog_from_settings(
        &settings,
        DEEPSEEK_NATIVE_CONFIG,
        CodexCatalogToolProfile::NativeResponses,
    )
    .expect("vendor catalog generation should not error")
    .expect("non-empty modelCatalog must yield a catalog");

    let entry = &catalog["models"][0];
    assert_eq!(
        entry.get("slug").and_then(|v| v.as_str()),
        Some("deepseek-v4-lite")
    );
    assert_eq!(
        entry.get("display_name").and_then(|v| v.as_str()),
        Some("deepseek-v4-lite")
    );
    assert!(
        entry
            .get("priority")
            .and_then(|v| v.as_u64())
            .is_some_and(|p| p >= 1000),
        "clones must sort after official entries"
    );
    assert_eq!(
        entry.get("apply_patch_tool_type").and_then(|v| v.as_str()),
        Some("freeform")
    );
    assert_eq!(
        entry.get("context_window").and_then(|v| v.as_u64()),
        Some(1_048_576),
        "absent contextWindow keeps the flagship's official window"
    );
    assert!(entry
        .get("base_instructions")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty()));
}

#[test]
fn deepseek_official_catalog_legacy_flash_alias_stays_image_capable() {
    // The vendor's catalog now ships `deepseek-flash` only; the legacy
    // `deepseek-v4-flash` id the preset defaulted to is still accepted by
    // the API and routes to the same vision-capable Flash model, so it must
    // clone the flagship and resolve image-capable instead of being gated
    // text-only (#7283).
    let settings = json!({
        "modelCatalog": { "models": [{ "model": "deepseek-v4-flash" }] }
    });

    let catalog = codex_model_catalog_from_settings(
        &settings,
        DEEPSEEK_NATIVE_CONFIG,
        CodexCatalogToolProfile::NativeResponses,
    )
    .expect("vendor catalog generation should not error")
    .expect("non-empty modelCatalog must yield a catalog");

    let entry = &catalog["models"][0];
    assert_eq!(
        entry.get("slug").and_then(|v| v.as_str()),
        Some("deepseek-v4-flash")
    );
    assert_eq!(
        entry.get("input_modalities"),
        Some(&json!(["text", "image"])),
        "the legacy alias routes to the vision-capable Flash model and must fail open"
    );
}

#[test]
fn official_vendor_catalog_gated_by_native_profile_and_host() {
    // The official mirror is a capability GRANT, so the gate must be
    // narrow: native `/responses` profile AND the vendor's own host. Chat
    // runs through the proxy converter (gpt-5.5 contract), the Anthropic
    // transform drops custom tools, and aggregators hosting the same
    // model may reject freeform tools — all of them keep their templates.
    assert!(codex_official_vendor_catalog_models(
        DEEPSEEK_NATIVE_CONFIG,
        CodexCatalogToolProfile::NativeResponses
    )
    .is_some_and(|models| !models.is_empty()));

    for profile in [
        CodexCatalogToolProfile::ProxyChat,
        CodexCatalogToolProfile::Anthropic,
    ] {
        assert!(
            codex_official_vendor_catalog_models(DEEPSEEK_NATIVE_CONFIG, profile).is_none(),
            "only the NativeResponses profile may mirror the official catalog"
        );
    }

    let minimax_config = r#"model = "MiniMax-M3"
model_provider = "custom"

[model_providers.custom]
name = "minimax"
base_url = "https://api.minimaxi.com/v1"
wire_api = "responses"
"#;
    assert!(
        codex_official_vendor_catalog_models(
            minimax_config,
            CodexCatalogToolProfile::NativeResponses
        )
        .is_none(),
        "non-DeepSeek native hosts keep the neutral template"
    );

    for trusted_base_url in ["https://deepseek.com/v1", "https://API.DeepSeek.COM./v1"] {
        let config = format!(
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "{trusted_base_url}"
wire_api = "responses"
"#
        );
        assert!(
                codex_official_vendor_catalog_models(
                    &config,
                    CodexCatalogToolProfile::NativeResponses
                )
                .is_some_and(|models| !models.is_empty()),
                "the exact DeepSeek host and its subdomains retain the official catalog: {trusted_base_url}"
            );
    }

    for untrusted_base_url in [
        "http://api.deepseek.com/v1",
        "ftp://api.deepseek.com/v1",
        "https://api.deepseek.com.evil.example/v1",
        "https://notdeepseek.com/v1",
        "https://deepseek.com@evil.example/v1",
        "https://aggregator.example/deepseek.com/v1",
    ] {
        let config = format!(
            r#"model_provider = "custom"

[model_providers.custom]
base_url = "{untrusted_base_url}"
wire_api = "responses"
"#
        );
        assert!(
                codex_official_vendor_catalog_models(
                    &config,
                    CodexCatalogToolProfile::NativeResponses
                )
                .is_none(),
                "untrusted URL must not receive the official DeepSeek capability catalog: {untrusted_base_url}"
            );
    }

    assert!(
        codex_official_vendor_catalog_models("", CodexCatalogToolProfile::NativeResponses)
            .is_none()
    );
}

#[test]
fn vendor_catalog_honors_per_model_reasoning_levels() {
    // The DeepSeek official catalog declares low/high/max; a per-model
    // override must win over the official entry.
    let settings = json!({
        "modelCatalog": {
            "models": [
                {
                    "model": "deepseek-v4-flash",
                    "reasoningLevels": ["none", "low", "medium", "high", "xhigh", "max"],
                    "defaultReasoningLevel": "xhigh"
                }
            ]
        }
    });

    let catalog = codex_model_catalog_from_settings(
        &settings,
        DEEPSEEK_NATIVE_CONFIG,
        CodexCatalogToolProfile::NativeResponses,
    )
    .expect("vendor catalog generation should not error")
    .expect("non-empty modelCatalog must yield a catalog");

    let entry = &catalog["models"][0];
    let efforts: Vec<&str> = entry["supported_reasoning_levels"]
        .as_array()
        .expect("supported_reasoning_levels array")
        .iter()
        .filter_map(|level| level.get("effort").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(
        efforts,
        vec!["none", "low", "medium", "high", "xhigh", "max"]
    );
    assert_eq!(
        entry
            .get("default_reasoning_level")
            .and_then(|v| v.as_str()),
        Some("xhigh")
    );
}

#[test]
fn vendor_catalog_unknown_model_does_not_inherit_flagship_modalities() {
    // A vision variant not in the official DeepSeek catalog must not
    // inherit the flagship entry's text-only modalities; the registry /
    // fail-open logic should resolve it as image-capable instead.
    let settings = json!({
        "modelCatalog": {
            "models": [
                {
                    "model": "deepseek-v4-flash-vision-exp",
                    "displayName": "DeepSeek V4 Flash Vision Exp"
                }
            ]
        }
    });

    let catalog = codex_model_catalog_from_settings(
        &settings,
        DEEPSEEK_NATIVE_CONFIG,
        CodexCatalogToolProfile::NativeResponses,
    )
    .expect("vendor catalog generation should not error")
    .expect("non-empty modelCatalog must yield a catalog");

    let modalities: Vec<&str> = catalog["models"][0]["input_modalities"]
        .as_array()
        .expect("input_modalities array")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(
        modalities,
        vec!["text", "image"],
        "unknown vision model must not inherit the flagship's text-only modalities"
    );
}

#[test]
fn vendor_catalog_unknown_model_explicit_modalities_override() {
    // An explicit user inputModalities declaration must win over the
    // registry/fail-open resolution even for unmatched models.
    let settings = json!({
        "modelCatalog": {
            "models": [
                {
                    "model": "deepseek-v4-flash-vision-exp",
                    "inputModalities": ["text"]
                }
            ]
        }
    });

    let catalog = codex_model_catalog_from_settings(
        &settings,
        DEEPSEEK_NATIVE_CONFIG,
        CodexCatalogToolProfile::NativeResponses,
    )
    .expect("vendor catalog generation should not error")
    .expect("non-empty modelCatalog must yield a catalog");

    let modalities: Vec<&str> = catalog["models"][0]["input_modalities"]
        .as_array()
        .expect("input_modalities array")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(modalities, vec!["text"]);
}

#[test]
fn vendor_catalog_matched_model_keeps_vendor_modalities() {
    // A model that IS in the official catalog must keep the vendor's
    // declared modalities verbatim (deepseek-v4-pro is text-only there).
    let settings = json!({
        "modelCatalog": {
            "models": [
                {
                    "model": "deepseek-v4-pro",
                    "displayName": "DeepSeek V4 Pro"
                }
            ]
        }
    });

    let catalog = codex_model_catalog_from_settings(
        &settings,
        DEEPSEEK_NATIVE_CONFIG,
        CodexCatalogToolProfile::NativeResponses,
    )
    .expect("vendor catalog generation should not error")
    .expect("non-empty modelCatalog must yield a catalog");

    let modalities: Vec<&str> = catalog["models"][0]["input_modalities"]
        .as_array()
        .expect("input_modalities array")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(modalities, vec!["text"]);
}
