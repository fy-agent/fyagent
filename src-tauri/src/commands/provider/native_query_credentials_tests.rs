#![cfg(test)]
use super::{resolve_coding_plan_credentials, resolve_native_credentials};
use crate::app_config::AppType;
use crate::provider::{Provider, UsageScript};
use serde_json::json;

fn usage_script(
    coding_plan_provider: Option<&str>,
    base_url: Option<&str>,
    api_key: Option<&str>,
) -> UsageScript {
    UsageScript {
        enabled: true,
        language: "javascript".to_string(),
        code: String::new(),
        timeout: Some(10),
        api_key: api_key.map(str::to_string),
        base_url: base_url.map(str::to_string),
        access_token: None,
        user_id: None,
        template_type: Some("token_plan".to_string()),
        auto_query_interval: None,
        coding_plan_provider: coding_plan_provider.map(str::to_string),
        access_key_id: None,
        secret_access_key: None,
        team_organization_id: None,
        team_project_id: None,
    }
}

#[test]
fn delegates_to_provider_for_codex() {
    let provider = Provider::with_id(
        "test".to_string(),
        "Test".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-codex" },
            "config": "model_provider = \"deepseek\"\n\
                       [model_providers.deepseek]\n\
                       base_url = \"https://api.deepseek.com\"\n",
        }),
        None,
    );
    let (base_url, api_key) = resolve_native_credentials(&AppType::Codex, Some(&provider));
    assert_eq!(base_url, "https://api.deepseek.com");
    assert_eq!(api_key, "sk-codex");
}

#[test]
fn missing_provider_yields_empty() {
    let (base_url, api_key) = resolve_native_credentials(&AppType::Codex, None);
    assert!(base_url.is_empty());
    assert!(api_key.is_empty());
}

#[test]
fn zenmux_coding_plan_uses_script_credentials_first() {
    let provider = Provider::with_id(
        "test".to_string(),
        "Test".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://provider.zenmux.example/v1",
                "ANTHROPIC_AUTH_TOKEN": "sk-provider"
            }
        }),
        None,
    );
    let script = usage_script(
        Some("zenmux"),
        Some("https://script.zenmux.example/api/usage/"),
        Some("sk-script"),
    );

    let (base_url, api_key) =
        resolve_coding_plan_credentials(&AppType::Claude, Some(&provider), Some(&script));

    assert_eq!(base_url, "https://script.zenmux.example/api/usage");
    assert_eq!(api_key, "sk-script");
}

#[test]
fn zenmux_coding_plan_falls_back_to_provider_credentials() {
    let provider = Provider::with_id(
        "test".to_string(),
        "Test".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://provider.zenmux.example/v1",
                "ANTHROPIC_AUTH_TOKEN": "sk-provider"
            }
        }),
        None,
    );
    let script = usage_script(Some("zenmux"), Some("https://script.zenmux.example"), None);

    let (base_url, api_key) =
        resolve_coding_plan_credentials(&AppType::Claude, Some(&provider), Some(&script));

    assert_eq!(base_url, "https://provider.zenmux.example/v1");
    assert_eq!(api_key, "sk-provider");
}
