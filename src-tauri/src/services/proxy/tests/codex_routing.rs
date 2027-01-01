use super::*;

#[test]
fn update_toml_base_url_updates_active_model_provider_base_url() {
    let input = r#"
model_provider = "any"
model = "gpt-5.1-codex"
disable_response_storage = true

[model_providers.any]
name = "any"
base_url = "https://anyrouter.top/v1"
wire_api = "responses"
requires_openai_auth = true
"#;

    let new_url = "http://127.0.0.1:5000/v1";
    let output = crate::codex_config::update_codex_toml_field(input, "base_url", new_url)
        .expect("update base_url");

    let parsed: toml::Value = toml::from_str(&output).expect("updated config should be valid TOML");

    let base_url = parsed
        .get("model_providers")
        .and_then(|v| v.get("any"))
        .and_then(|v| v.get("base_url"))
        .and_then(|v| v.as_str())
        .expect("model_providers.any.base_url should exist");

    assert_eq!(base_url, new_url);
    assert!(
        parsed.get("base_url").is_none(),
        "should not write top-level base_url"
    );

    let wire_api = parsed
        .get("model_providers")
        .and_then(|v| v.get("any"))
        .and_then(|v| v.get("wire_api"))
        .and_then(|v| v.as_str())
        .expect("model_providers.any.wire_api should exist");
    assert_eq!(wire_api, "responses");
}

#[test]
fn codex_takeover_without_provider_selects_a_local_authenticated_route() {
    for input in [
        "",
        "model = \"gpt-5\"\nbase_url = \"https://old.example/v1\"\n",
        "model_providers = { cc-switch = { name = \"Existing\", base_url = \"https://keep.example/v1\" } }\n",
    ] {
        let url = "http://127.0.0.1:15721/v1";
        let projected = ProxyService::apply_codex_proxy_toml_config_for_provider(input, url, None).unwrap();
        let auth = json!({"OPENAI_API_KEY": PROXY_TOKEN_PLACEHOLDER});
        let live = crate::codex_config::prepare_codex_provider_live_config(&auth, &projected).unwrap();
        println!("takeover_fixture={}", serde_json::to_string(&live).unwrap());
        let doc: toml::Value = toml::from_str(&live).unwrap();
        let id = doc["model_provider"].as_str().expect("explicit provider");
        assert_ne!(id, "openai");
        let table = &doc["model_providers"][id];
        assert_eq!(table["base_url"].as_str(), Some(url));
        assert_eq!(table["wire_api"].as_str(), Some("responses"));
        assert_eq!(table["experimental_bearer_token"].as_str(), Some(PROXY_TOKEN_PLACEHOLDER));
        if input.contains("Existing") {
            assert_eq!(doc["model_providers"]["cc-switch"]["base_url"].as_str(), Some("https://keep.example/v1"));
        }
        let repeated = ProxyService::apply_codex_proxy_toml_config_for_provider(&live, url, None).unwrap();
        let repeated = crate::codex_config::prepare_codex_provider_live_config(&auth, &repeated).unwrap();
        assert_eq!(toml::from_str::<toml::Value>(&repeated).unwrap(), doc);
    }
}

#[test]
fn apply_codex_proxy_toml_config_forces_local_responses_wire_api() {
    let input = r#"
model_provider = "chat_only"
model = "gpt-5.1-codex"

[model_providers.chat_only]
name = "Chat Only"
base_url = "https://chat-only.example/v1"
wire_api = "chat"
supports_websockets = true
http_headers = { "x-openai-actor-authorization" = "local-image-extension" }
"#;

    let proxy_url = "http://127.0.0.1:5000/v1";
    let output = ProxyService::apply_codex_proxy_toml_config_for_provider(input, proxy_url, None)
        .expect("apply proxy config");
    let parsed: toml::Value = toml::from_str(&output).expect("updated config should be valid TOML");

    let provider = parsed
        .get("model_providers")
        .and_then(|v| v.get("chat_only"))
        .expect("model_providers.chat_only should exist");

    assert_eq!(
        provider.get("base_url").and_then(|v| v.as_str()),
        Some(proxy_url)
    );
    assert_eq!(
        provider.get("wire_api").and_then(|v| v.as_str()),
        Some("responses")
    );
    assert_eq!(
        provider
            .get("supports_websockets")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        provider
            .get("http_headers")
            .and_then(|v| v.get("x-openai-actor-authorization"))
            .and_then(|v| v.as_str()),
        Some("local-image-extension")
    );
}

#[test]
fn apply_codex_proxy_toml_config_routes_builtin_official_with_native_auth() {
    let mut provider = Provider::with_id(
        "codex-official".to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "" }),
        None,
    );
    provider.category = Some("official".to_string());
    let proxy_url = "http://127.0.0.1:5000/v1";

    let output = ProxyService::apply_codex_proxy_toml_config_for_provider(
        "experimental_bearer_token = \"PROXY_MANAGED\"\n",
        proxy_url,
        Some(&provider),
    )
    .expect("apply official proxy config");
    let parsed: toml::Value = toml::from_str(&output).expect("valid official route");
    let route_id = crate::codex_config::FYAGENT_CODEX_OFFICIAL_PROXY_PROVIDER_ID;
    let route = &parsed["model_providers"][route_id];

    assert_eq!(parsed["model_provider"].as_str(), Some(route_id));
    assert_eq!(route["base_url"].as_str(), Some(proxy_url));
    assert_eq!(route["requires_openai_auth"].as_bool(), Some(true));
    assert!(parsed.get("experimental_bearer_token").is_none());
}

#[test]
fn apply_codex_proxy_toml_config_fails_closed_for_invalid_official_config() {
    let mut provider = Provider::with_id(
        crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "" }),
        None,
    );
    provider.category = Some("official".to_string());

    let result = ProxyService::apply_codex_proxy_toml_config_for_provider(
        "model_providers = 3\n",
        "http://127.0.0.1:5000/v1",
        Some(&provider),
    );
    assert!(result.is_err());
}

#[test]
fn apply_codex_proxy_toml_config_keeps_upstream_model_for_chat_provider() {
    let input = r#"
model_provider = "deepseek"
model = "deepseek-v4-flash"

[model_providers.deepseek]
name = "DeepSeek"
base_url = "https://api.deepseek.com/v1"
wire_api = "responses"
"#;
    let mut provider = Provider::with_id(
        "deepseek".to_string(),
        "DeepSeek".to_string(),
        json!({
            "config": input
        }),
        None,
    );
    provider.meta = Some(ProviderMeta {
        api_format: Some("openai_chat".to_string()),
        ..Default::default()
    });

    let proxy_url = "http://127.0.0.1:5000/v1";
    let output =
        ProxyService::apply_codex_proxy_toml_config_for_provider(input, proxy_url, Some(&provider))
            .expect("apply chat proxy config");
    let parsed: toml::Value = toml::from_str(&output).expect("updated config should be valid TOML");

    assert_eq!(
        parsed.get("model").and_then(|v| v.as_str()),
        Some("deepseek-v4-flash")
    );
    assert_eq!(
        parsed
            .get("model_providers")
            .and_then(|v| v.get("deepseek"))
            .and_then(|v| v.get("base_url"))
            .and_then(|v| v.as_str()),
        Some(proxy_url)
    );
}

#[test]
fn apply_codex_proxy_toml_config_preserves_model_for_responses_provider() {
    let input = r#"
model_provider = "responses"
model = "upstream-responses-model"

[model_providers.responses]
name = "Responses"
base_url = "https://responses.example/v1"
wire_api = "responses"
"#;
    let mut provider = Provider::with_id(
        "responses".to_string(),
        "Responses".to_string(),
        json!({
            "config": input
        }),
        None,
    );
    provider.meta = Some(ProviderMeta {
        api_format: Some("openai_responses".to_string()),
        ..Default::default()
    });

    let output = ProxyService::apply_codex_proxy_toml_config_for_provider(
        input,
        "http://127.0.0.1:5000/v1",
        Some(&provider),
    )
    .expect("apply responses proxy config");
    let parsed: toml::Value = toml::from_str(&output).expect("updated config should be valid TOML");

    assert_eq!(
        parsed.get("model").and_then(|v| v.as_str()),
        Some("upstream-responses-model")
    );
}

#[test]
fn apply_codex_proxy_toml_config_restores_upstream_model_for_responses_provider() {
    let input = r#"
model_provider = "responses"
model = "gpt-5.4"

[model_providers.responses]
name = "Responses"
base_url = "http://127.0.0.1:5000/v1"
wire_api = "responses"
"#;
    let mut provider = Provider::with_id(
        "responses".to_string(),
        "Responses".to_string(),
        json!({
            "config": r#"model_provider = "responses"
model = "upstream-responses-model"

[model_providers.responses]
name = "Responses"
base_url = "https://responses.example/v1"
wire_api = "responses"
"#
        }),
        None,
    );
    provider.meta = Some(ProviderMeta {
        api_format: Some("openai_responses".to_string()),
        ..Default::default()
    });

    let output = ProxyService::apply_codex_proxy_toml_config_for_provider(
        input,
        "http://127.0.0.1:5000/v1",
        Some(&provider),
    )
    .expect("restore responses model");
    let parsed: toml::Value = toml::from_str(&output).expect("updated config should be valid TOML");

    assert_eq!(
        parsed.get("model").and_then(|v| v.as_str()),
        Some("upstream-responses-model")
    );
}

#[test]
fn update_toml_base_url_uses_implicit_openai_override() {
    let input = r#"
model = "gpt-5.1-codex"
"#;

    let new_url = "http://127.0.0.1:5000/v1";
    let output = crate::codex_config::update_codex_toml_field(input, "base_url", new_url)
        .expect("update implicit openai base_url");

    let parsed: toml::Value = toml::from_str(&output).expect("updated config should be valid TOML");

    let base_url = parsed
        .get("openai_base_url")
        .and_then(|v| v.as_str())
        .expect("openai_base_url should exist");

    assert_eq!(base_url, new_url);
}
