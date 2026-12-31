#![cfg(test)]
use super::{
    ClaudeModelConfig, CodexModelConfig, GeminiModelConfig, LocalProxyRequestOverrides,
    OpenCodeProviderConfig, Provider, ProviderManager, ProviderMeta, ProviderMutationResult,
    UniversalProvider,
};
use serde_json::json;
use std::collections::HashMap;

#[test]
fn proxy_injected_oauth_excludes_codex_oauth() {
    let mut provider = Provider::with_id("p".to_string(), "P".to_string(), json!({}), None);
    assert!(!provider.uses_proxy_injected_oauth());

    for (provider_type, expected) in [
        ("xai_oauth", true),
        ("github_copilot", true),
        // the official ChatGPT login IS this card's credential — its
        // auth.json fallback shape must never be neutralized
        ("codex_oauth", false),
    ] {
        provider.meta = Some(ProviderMeta {
            provider_type: Some(provider_type.to_string()),
            ..ProviderMeta::default()
        });
        assert_eq!(
            provider.uses_proxy_injected_oauth(),
            expected,
            "{provider_type}"
        );
    }
}

#[test]
fn provider_meta_serializes_pricing_model_source() {
    let meta = ProviderMeta {
        pricing_model_source: Some("response".to_string()),
        ..ProviderMeta::default()
    };

    let value = serde_json::to_value(&meta).expect("serialize ProviderMeta");

    assert_eq!(
        value
            .get("pricingModelSource")
            .and_then(|item| item.as_str()),
        Some("response")
    );
    assert!(value.get("pricing_model_source").is_none());
}

#[test]
fn provider_meta_omits_pricing_model_source_when_none() {
    let meta = ProviderMeta::default();
    let value = serde_json::to_value(&meta).expect("serialize ProviderMeta");

    assert!(value.get("pricingModelSource").is_none());
}

#[test]
fn provider_meta_normalizes_false_image_extension_marker_to_missing() {
    let parsed: ProviderMeta = serde_json::from_value(json!({
        "imageExtensionConfigured": false,
    }))
    .expect("deserialize legacy marker");
    assert_eq!(parsed.image_extension_configured, None);

    let serialized_false = serde_json::to_value(ProviderMeta {
        image_extension_configured: Some(false),
        ..ProviderMeta::default()
    })
    .expect("serialize unfinished marker");
    assert!(serialized_false.get("imageExtensionConfigured").is_none());

    let serialized_true = serde_json::to_value(ProviderMeta {
        image_extension_configured: Some(true),
        ..ProviderMeta::default()
    })
    .expect("serialize completed marker");
    assert_eq!(
        serialized_true
            .get("imageExtensionConfigured")
            .and_then(|value| value.as_bool()),
        Some(true)
    );
}

#[test]
fn provider_meta_roundtrips_codex_native_capability_provider_marker() {
    let serialized = serde_json::to_value(ProviderMeta {
        codex_native_capabilities_generated_provider: Some(true),
        ..ProviderMeta::default()
    })
    .expect("serialize generated-provider marker");
    assert_eq!(
        serialized
            .get("codexNativeCapabilitiesGeneratedProvider")
            .and_then(|value| value.as_bool()),
        Some(true)
    );

    let parsed: ProviderMeta =
        serde_json::from_value(serialized).expect("deserialize generated-provider marker");
    assert_eq!(
        parsed.codex_native_capabilities_generated_provider,
        Some(true)
    );
}

#[test]
fn provider_mutation_result_serializes_optional_warning_codes_compatibly() {
    let without_warning = serde_json::to_value(ProviderMutationResult {
        snapshot_id: None,
        value: true,
        live_config_changed: false,
        app: "codex".to_owned(),
        warning_codes: Vec::new(),
    })
    .expect("serialize mutation result");
    assert!(without_warning.get("warningCodes").is_none());

    let with_warning = serde_json::to_value(ProviderMutationResult {
        snapshot_id: None,
        value: true,
        live_config_changed: false,
        app: "codex".to_owned(),
        warning_codes: vec!["CODEX_WEBSOCKET_NON_GPT_MODEL".to_owned()],
    })
    .expect("serialize warning result");
    assert_eq!(
        with_warning["warningCodes"][0].as_str(),
        Some("CODEX_WEBSOCKET_NON_GPT_MODEL")
    );
    assert_eq!(with_warning["liveConfigChanged"].as_bool(), Some(false));
}

#[test]
fn provider_meta_roundtrips_max_output_tokens() {
    let meta = ProviderMeta {
        max_output_tokens: Some(64000),
        ..ProviderMeta::default()
    };

    let value = serde_json::to_value(&meta).expect("serialize ProviderMeta");
    assert_eq!(
        value.get("maxOutputTokens").and_then(|v| v.as_u64()),
        Some(64000)
    );
    assert!(value.get("max_output_tokens").is_none());

    let parsed: ProviderMeta = serde_json::from_value(value).expect("deserialize ProviderMeta");
    assert_eq!(parsed.max_output_tokens, Some(64000));
}

#[test]
fn provider_meta_omits_max_output_tokens_when_none() {
    let value = serde_json::to_value(ProviderMeta::default()).expect("serialize ProviderMeta");
    assert!(value.get("maxOutputTokens").is_none());
}

#[test]
fn provider_meta_roundtrips_local_proxy_request_overrides() {
    let meta = ProviderMeta {
        local_proxy_request_overrides: Some(LocalProxyRequestOverrides {
            headers: HashMap::from([("X-Test".to_string(), "yes".to_string())]),
            body: Some(json!({ "temperature": 0.2 })),
        }),
        ..ProviderMeta::default()
    };

    let value = serde_json::to_value(&meta).expect("serialize ProviderMeta");
    assert_eq!(
        value["localProxyRequestOverrides"]["headers"]["X-Test"],
        "yes"
    );
    assert_eq!(
        value["localProxyRequestOverrides"]["body"]["temperature"],
        0.2
    );

    let decoded: ProviderMeta = serde_json::from_value(value).expect("deserialize ProviderMeta");
    let overrides = decoded.local_proxy_request_overrides.unwrap();
    assert_eq!(overrides.headers.get("X-Test"), Some(&"yes".to_string()));
    assert_eq!(overrides.body.unwrap()["temperature"], 0.2);
}

#[test]
fn provider_with_id_populates_defaults() {
    let settings_config = json!({
        "env": { "API_KEY": "test" }
    });
    let provider = Provider::with_id(
        "provider-1".to_string(),
        "Provider".to_string(),
        settings_config.clone(),
        Some("https://example.com".to_string()),
    );

    assert_eq!(provider.id, "provider-1");
    assert_eq!(provider.name, "Provider");
    assert_eq!(provider.settings_config, settings_config);
    assert_eq!(provider.website_url.as_deref(), Some("https://example.com"));
    assert!(provider.category.is_none());
    assert!(provider.created_at.is_none());
    assert!(provider.sort_index.is_none());
    assert!(provider.notes.is_none());
    assert!(provider.meta.is_none());
    assert!(provider.icon.is_none());
    assert!(provider.icon_color.is_none());
    assert!(!provider.in_failover_queue);
}

#[test]
fn provider_managed_account_auth_detection_uses_type_or_known_endpoint() {
    let mut copilot = Provider::with_id(
        "copilot".to_string(),
        "Copilot".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com"
            }
        }),
        None,
    );
    assert!(copilot.is_github_copilot());
    assert!(copilot.uses_managed_account_auth());

    let mut codex = Provider::with_id(
        "codex".to_string(),
        "Codex".to_string(),
        json!({ "env": {} }),
        None,
    );
    codex.meta = Some(ProviderMeta {
        provider_type: Some("codex_oauth".to_string()),
        ..Default::default()
    });
    assert!(codex.is_codex_oauth());
    assert!(codex.uses_managed_account_auth());

    let codex_endpoint = Provider::with_id(
        "codex-endpoint".to_string(),
        "Codex Endpoint".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex"
            }
        }),
        None,
    );
    assert!(codex_endpoint.uses_managed_account_auth());

    copilot.meta = Some(ProviderMeta {
        provider_type: Some("github_copilot".to_string()),
        ..Default::default()
    });
    assert!(copilot.is_github_copilot());
}

#[test]
fn provider_manager_get_all_providers_returns_map() {
    let mut manager = ProviderManager::default();
    let provider = Provider::with_id(
        "provider-1".to_string(),
        "Provider".to_string(),
        json!({ "env": {} }),
        None,
    );
    manager.providers.insert("provider-1".to_string(), provider);

    assert_eq!(manager.get_all_providers().len(), 1);
    assert!(manager.get_all_providers().contains_key("provider-1"));
}

#[test]
fn universal_provider_to_claude_provider_uses_models() {
    let mut universal = UniversalProvider::new(
        "u1".to_string(),
        "Universal".to_string(),
        "newapi".to_string(),
        "https://api.example.com".to_string(),
        "api-key".to_string(),
    );
    universal.apps.claude = true;
    universal.models.claude = Some(ClaudeModelConfig {
        model: Some("claude-main".to_string()),
        haiku_model: Some("claude-haiku".to_string()),
        sonnet_model: Some("claude-sonnet".to_string()),
        opus_model: Some("claude-opus".to_string()),
    });

    let provider = universal.to_claude_provider().expect("claude provider");

    assert_eq!(provider.id, "universal-claude-u1");
    assert_eq!(provider.name, "Universal");
    assert_eq!(provider.category.as_deref(), Some("aggregator"));
    assert_eq!(
        provider
            .settings_config
            .pointer("/env/ANTHROPIC_MODEL")
            .and_then(|item| item.as_str()),
        Some("claude-main")
    );
    assert_eq!(
        provider
            .settings_config
            .pointer("/env/ANTHROPIC_DEFAULT_HAIKU_MODEL")
            .and_then(|item| item.as_str()),
        Some("claude-haiku")
    );
    assert_eq!(
        provider
            .settings_config
            .pointer("/env/ANTHROPIC_DEFAULT_SONNET_MODEL")
            .and_then(|item| item.as_str()),
        Some("claude-sonnet")
    );
    assert_eq!(
        provider
            .settings_config
            .pointer("/env/ANTHROPIC_DEFAULT_OPUS_MODEL")
            .and_then(|item| item.as_str()),
        Some("claude-opus")
    );
}

#[test]
fn universal_provider_to_claude_provider_disabled_returns_none() {
    let universal = UniversalProvider::new(
        "u1".to_string(),
        "Universal".to_string(),
        "newapi".to_string(),
        "https://api.example.com".to_string(),
        "api-key".to_string(),
    );

    assert!(universal.to_claude_provider().is_none());
}

#[test]
fn universal_provider_to_codex_provider_appends_v1() {
    let mut universal = UniversalProvider::new(
        "u1".to_string(),
        "Universal".to_string(),
        "newapi".to_string(),
        "https://api.example.com".to_string(),
        "api-key".to_string(),
    );
    universal.apps.codex = true;
    universal.models.codex = Some(CodexModelConfig {
        model: Some("gpt-4o-mini".to_string()),
        reasoning_effort: Some("low".to_string()),
    });

    let provider = universal.to_codex_provider().expect("codex provider");
    let config = provider
        .settings_config
        .get("config")
        .and_then(|item| item.as_str())
        .expect("config toml");

    assert!(config.contains("base_url = \"https://api.example.com/v1\""));
    assert!(!config.contains("disable_response_storage"));
    assert_eq!(
        provider
            .settings_config
            .pointer("/auth/OPENAI_API_KEY")
            .and_then(|item| item.as_str()),
        Some("api-key")
    );
}

#[test]
fn universal_provider_to_codex_provider_keeps_v1_suffix() {
    let mut universal = UniversalProvider::new(
        "u1".to_string(),
        "Universal".to_string(),
        "newapi".to_string(),
        "https://api.example.com/v1".to_string(),
        "api-key".to_string(),
    );
    universal.apps.codex = true;

    let provider = universal.to_codex_provider().expect("codex provider");
    let config = provider
        .settings_config
        .get("config")
        .and_then(|item| item.as_str())
        .expect("config toml");

    assert!(config.contains("base_url = \"https://api.example.com/v1\""));
}

#[test]
fn universal_provider_to_codex_provider_disabled_returns_none() {
    let universal = UniversalProvider::new(
        "u1".to_string(),
        "Universal".to_string(),
        "newapi".to_string(),
        "https://api.example.com".to_string(),
        "api-key".to_string(),
    );

    assert!(universal.to_codex_provider().is_none());
}

#[test]
fn universal_provider_to_gemini_provider_defaults_model() {
    let mut universal = UniversalProvider::new(
        "u1".to_string(),
        "Universal".to_string(),
        "newapi".to_string(),
        "https://api.example.com".to_string(),
        "api-key".to_string(),
    );
    universal.apps.gemini = true;

    let provider = universal.to_gemini_provider().expect("gemini provider");

    assert_eq!(
        provider
            .settings_config
            .pointer("/env/GEMINI_MODEL")
            .and_then(|item| item.as_str()),
        Some("gemini-2.5-pro")
    );
}

#[test]
fn universal_provider_to_gemini_provider_uses_model() {
    let mut universal = UniversalProvider::new(
        "u1".to_string(),
        "Universal".to_string(),
        "newapi".to_string(),
        "https://api.example.com".to_string(),
        "api-key".to_string(),
    );
    universal.apps.gemini = true;
    universal.models.gemini = Some(GeminiModelConfig {
        model: Some("gemini-custom".to_string()),
    });

    let provider = universal.to_gemini_provider().expect("gemini provider");

    assert_eq!(
        provider
            .settings_config
            .pointer("/env/GEMINI_MODEL")
            .and_then(|item| item.as_str()),
        Some("gemini-custom")
    );
}

#[test]
fn opencode_provider_config_defaults() {
    let config = OpenCodeProviderConfig::default();
    assert_eq!(config.npm.as_deref(), Some("@ai-sdk/openai-compatible"));
    assert!(config.name.is_none());
    assert!(config.models.is_empty());
    assert!(config.options.base_url.is_none());
    assert!(config.options.api_key.is_none());
    assert!(config.options.headers.is_none());
    assert!(config.options.extra.is_empty());
}

#[test]
fn universal_codex_provider_origin_base_url_adds_v1() {
    let mut p = UniversalProvider::new(
        "id".to_string(),
        "Test".to_string(),
        "custom".to_string(),
        "https://api.openai.com".to_string(),
        "sk-test".to_string(),
    );
    p.apps.codex = true;

    let provider = p.to_codex_provider().expect("should build codex provider");
    let toml = provider
        .settings_config
        .get("config")
        .and_then(|v| v.as_str())
        .expect("config should be a toml string");

    assert!(toml.contains("base_url = \"https://api.openai.com/v1\""));
}

#[test]
fn universal_codex_provider_custom_prefix_does_not_force_v1() {
    let mut p = UniversalProvider::new(
        "id".to_string(),
        "Test".to_string(),
        "custom".to_string(),
        "https://example.com/openai".to_string(),
        "sk-test".to_string(),
    );
    p.apps.codex = true;

    let provider = p.to_codex_provider().expect("should build codex provider");
    let toml = provider
        .settings_config
        .get("config")
        .and_then(|v| v.as_str())
        .expect("config should be a toml string");

    assert!(toml.contains("base_url = \"https://example.com/openai\""));
    assert!(!toml.contains("https://example.com/openai/v1"));
}

// ── resolve_usage_credentials (per-app credential extraction) ──

use crate::app_config::AppType;

fn provider_with(settings_config: serde_json::Value) -> Provider {
    Provider::with_id("p".to_string(), "P".to_string(), settings_config, None)
}

#[test]
fn resolve_credentials_claude_env() {
    let p = provider_with(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic",
            "ANTHROPIC_AUTH_TOKEN": "sk-claude",
        }
    }));
    assert_eq!(
        p.resolve_usage_credentials(&AppType::Claude),
        (
            "https://api.deepseek.com/anthropic".to_string(),
            "sk-claude".to_string()
        )
    );
}

#[test]
fn resolve_credentials_claude_openrouter_fallback() {
    // OpenRouter-on-Claude keeps its key in OPENROUTER_API_KEY; the superset
    // fallback must still find it (regression guard for the per-app refactor).
    let p = provider_with(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://openrouter.ai/api/v1",
            "OPENROUTER_API_KEY": "sk-or",
        }
    }));
    let (base_url, api_key) = p.resolve_usage_credentials(&AppType::Claude);
    assert_eq!(base_url, "https://openrouter.ai/api/v1");
    assert_eq!(api_key, "sk-or");
}

#[test]
fn resolve_credentials_codex_auth_and_toml() {
    let p = provider_with(json!({
        "auth": { "OPENAI_API_KEY": "sk-codex" },
        "config": "model_provider = \"deepseek\"\n\
                   [model_providers.deepseek]\n\
                   base_url = \"https://api.deepseek.com\"\n",
    }));
    assert_eq!(
        p.resolve_usage_credentials(&AppType::Codex),
        (
            "https://api.deepseek.com".to_string(),
            "sk-codex".to_string()
        )
    );
}

#[test]
fn resolve_credentials_gemini_env_with_google_fallback() {
    let p = provider_with(json!({
        "env": {
            "GOOGLE_GEMINI_BASE_URL": "https://generativelanguage.googleapis.com",
            "GOOGLE_API_KEY": "g-legacy",
        }
    }));
    let (base_url, api_key) = p.resolve_usage_credentials(&AppType::Gemini);
    assert_eq!(base_url, "https://generativelanguage.googleapis.com");
    assert_eq!(api_key, "g-legacy");
}

#[test]
fn resolve_credentials_claude_skips_empty_primary_key() {
    // Presets seed ANTHROPIC_AUTH_TOKEN as a present-but-empty placeholder.
    // The fallback chain must skip empty values (matching the frontend's
    // `a || b` semantics), not just absent keys.
    let p = provider_with(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://openrouter.ai/api/v1",
            "ANTHROPIC_AUTH_TOKEN": "",
            "ANTHROPIC_API_KEY": "",
            "OPENROUTER_API_KEY": "sk-or",
        }
    }));
    let (_, api_key) = p.resolve_usage_credentials(&AppType::Claude);
    assert_eq!(api_key, "sk-or");
}

#[test]
fn resolve_credentials_gemini_skips_empty_primary_key() {
    let p = provider_with(json!({
        "env": {
            "GOOGLE_GEMINI_BASE_URL": "https://generativelanguage.googleapis.com",
            "GEMINI_API_KEY": "",
            "GOOGLE_API_KEY": "g-real",
        }
    }));
    let (_, api_key) = p.resolve_usage_credentials(&AppType::Gemini);
    assert_eq!(api_key, "g-real");
}

#[test]
fn resolve_credentials_hermes_snake_case() {
    let p = provider_with(json!({
        "base_url": "https://api.deepseek.com",
        "api_key": "sk-hermes",
    }));
    assert_eq!(
        p.resolve_usage_credentials(&AppType::Hermes),
        (
            "https://api.deepseek.com".to_string(),
            "sk-hermes".to_string()
        )
    );
}

#[test]
fn resolve_credentials_openclaw_camel_case() {
    let p = provider_with(json!({
        "baseUrl": "https://api.deepseek.com",
        "apiKey": "sk-openclaw",
    }));
    assert_eq!(
        p.resolve_usage_credentials(&AppType::OpenClaw),
        (
            "https://api.deepseek.com".to_string(),
            "sk-openclaw".to_string()
        )
    );
}

#[test]
fn resolve_credentials_opencode_options() {
    // OpenCode (OMO) nests creds under options.{baseURL,apiKey}; useOpencodeFormState
    // writes config.options.apiKey, so the stored provider keeps them there.
    let p = provider_with(json!({
        "npm": "@ai-sdk/openai-compatible",
        "options": {
            "baseURL": "https://api.deepseek.com/v1",
            "apiKey": "sk-opencode",
            "setCacheKey": true,
        }
    }));
    assert_eq!(
        p.resolve_usage_credentials(&AppType::OpenCode),
        (
            "https://api.deepseek.com/v1".to_string(),
            "sk-opencode".to_string()
        )
    );
}

#[test]
fn resolve_credentials_claude_desktop_uses_env() {
    // ClaudeDesktop persists the Anthropic env shape (ClaudeDesktopProviderForm
    // reads env.ANTHROPIC_BASE_URL / ANTHROPIC_AUTH_TOKEN), so it resolves via
    // the default env branch — it is NOT unsupported.
    let p = provider_with(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic",
            "ANTHROPIC_AUTH_TOKEN": "sk-desktop",
        }
    }));
    assert_eq!(
        p.resolve_usage_credentials(&AppType::ClaudeDesktop),
        (
            "https://api.deepseek.com/anthropic".to_string(),
            "sk-desktop".to_string()
        )
    );
}

#[test]
fn resolve_credentials_trims_trailing_slash_on_base_url() {
    let p = provider_with(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic/",
            "ANTHROPIC_AUTH_TOKEN": "sk-claude",
        }
    }));
    let (base_url, _) = p.resolve_usage_credentials(&AppType::Claude);
    assert_eq!(base_url, "https://api.deepseek.com/anthropic");
}

#[test]
fn resolve_credentials_missing_fields_yield_empty() {
    let p = provider_with(json!({}));
    assert_eq!(
        p.resolve_usage_credentials(&AppType::Claude),
        (String::new(), String::new())
    );
}
