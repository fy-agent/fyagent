#![cfg(test)]
use super::{parse_provider_draft_app, provider_public_summary, ProviderQuickSetupRequest};
use crate::app_config::AppType;
use crate::provider::Provider;
use crate::services::provider::ProviderCredentials;

#[test]
fn quick_setup_drafts_allow_claude_codex_and_grokbuild() {
    assert!(matches!(
        parse_provider_draft_app("claude"),
        Ok(AppType::Claude)
    ));
    assert!(matches!(
        parse_provider_draft_app("codex"),
        Ok(AppType::Codex)
    ));
    assert!(matches!(
        parse_provider_draft_app("grokbuild"),
        Ok(AppType::GrokBuild)
    ));
    for unsupported in ["gemini", "opencode", "hermes"] {
        assert!(
            parse_provider_draft_app(unsupported).is_err(),
            "{unsupported} must not enter the bounded quick-setup command"
        );
    }
}

#[test]
fn atomic_quick_setup_command_is_registered_once() {
    let library_source = include_str!("../../lib.rs");
    assert_eq!(
        library_source
            .matches("commands::apply_provider_quick_setup_with_result")
            .count(),
        1
    );
    assert_eq!(
        library_source
            .matches("commands::bind_xai_managed_provider")
            .count(),
        1
    );
}

#[test]
fn public_summary_rejects_id_or_name_containing_any_credential_source() {
    let credential = "TEST-SECRET-PUBLIC-SUMMARY";
    for source in ["settings", "meta", "toml"] {
        let mut provider = Provider::with_id(
            "safe-id".to_string(),
            format!("prefix-{credential}-suffix"),
            if source == "settings" {
                serde_json::json!({ "env": { "ANTHROPIC_AUTH_TOKEN": credential } })
            } else if source == "toml" {
                serde_json::json!({ "config": format!("bearer_token = {credential:?}") })
            } else {
                serde_json::json!({})
            },
            None,
        );
        if source == "meta" {
            provider.meta = Some(
                serde_json::from_value(serde_json::json!({
                    "usage_script": {
                        "enabled": true, "language": "javascript", "code": "",
                        "apiKey": credential
                    }
                }))
                .unwrap(),
            );
        }
        let error = provider_public_summary(&provider).unwrap_err();
        assert!(!error.contains(credential));
    }
}

#[test]
fn config_reliability_public_summary_keeps_opaque_credentials_native_and_rejects_collisions() {
    let mut provider = Provider::with_id(
        "safe".into(),
        "Safe".into(),
        serde_json::json!({"apiKey":{"vendor":{"token":"FIXTURE-SECRET"}}}),
        None,
    );
    let summary = serde_json::to_string(&provider_public_summary(&provider).unwrap()).unwrap();
    assert!(!summary.contains("FIXTURE-SECRET"));
    assert!(!summary.contains("apiKey"));
    provider.name = "prefix-FIXTURE-SECRET".into();
    assert!(provider_public_summary(&provider).is_err());
}

#[test]
fn public_summary_serializes_only_id_and_name() {
    let mut provider = Provider::with_id(
        "safe-id".to_string(),
        "Safe name".to_string(),
        serde_json::json!({}),
        Some("https://example.test/?token=secret".to_string()),
    );
    provider.category = Some("custom".to_string());
    let serialized = serde_json::to_value(provider_public_summary(&provider).unwrap()).unwrap();
    assert_eq!(
        serialized,
        serde_json::json!({ "id": "safe-id", "name": "Safe name" })
    );
}

#[test]
fn public_summary_fails_closed_for_meta_credentials_headers_and_invalid_toml() {
    let credential = "TEST-SECRET-META-SUMMARY";
    for meta in [
        serde_json::json!({
            "usage_script": {
                "enabled": true, "language": "javascript", "code": "",
                "accessToken": credential, "accessKeyId": "another-secret",
                "secretAccessKey": "third-secret"
            }
        }),
        serde_json::json!({
            "localProxyRequestOverrides": {
                "headers": { "Cookie": credential, "Authorization": "other-secret" }
            }
        }),
    ] {
        let mut provider = Provider::with_id(
            "safe-id".to_string(),
            format!("prefix-{credential}-suffix"),
            serde_json::json!({}),
            None,
        );
        provider.meta = Some(serde_json::from_value(meta).unwrap());
        let error = provider_public_summary(&provider).unwrap_err();
        assert!(!error.contains(credential));
    }

    let provider = Provider::with_id(
        "safe-id".to_string(),
        "Safe name".to_string(),
        serde_json::json!({ "config": "invalid = [ toml" }),
        None,
    );
    assert_eq!(
        provider_public_summary(&provider).unwrap_err(),
        "Provider public summary is unavailable"
    );
}

#[test]
fn public_summary_rejects_codex_and_claude_custom_header_credentials() {
    let credential = "TEST-HEADER-CREDENTIAL";
    for settings_config in [
        serde_json::json!({
            "config": format!(
                "[model_providers.custom]\nhttp_headers = {{ Authorization = {:?}, Cookie = {:?} }}\nenv_http_headers = {{ \"X-API-Key\" = {:?} }}",
                format!("Bearer {credential}"),
                format!("session={credential}"),
                credential,
            )
        }),
        serde_json::json!({
            "env": {
                "ANTHROPIC_CUSTOM_HEADERS": format!(
                    "Cookie: session={credential}\nX-API-Key: {credential}"
                )
            }
        }),
    ] {
        let provider = Provider::with_id(
            "safe-id".to_string(),
            format!("prefix-{credential}-suffix"),
            settings_config,
            None,
        );
        let error = provider_public_summary(&provider).unwrap_err();
        assert_eq!(error, "Provider public summary is unavailable");
        assert!(!error.contains(credential));
    }
}

#[test]
fn quick_setup_request_rejects_unknown_fields_and_empty_required_values() {
    assert!(
        serde_json::from_value::<ProviderQuickSetupRequest>(serde_json::json!({
            "name": "Gateway", "baseUrl": "https://example.test/v1",
            "apiKey": "key", "modelId": "model", "category": "official"
        }))
        .is_err()
    );
    let request: ProviderQuickSetupRequest = serde_json::from_value(serde_json::json!({
        "name": " ", "baseUrl": "https://example.test/v1",
        "apiKey": "key", "modelId": "model"
    }))
    .unwrap();
    assert!(request.into_provider(&AppType::Codex).is_err());

    for (name, model_id) in [
        ("prefix-secret-key-suffix", "model-a"),
        ("Gateway", "prefix-secret-key-suffix"),
    ] {
        let request: ProviderQuickSetupRequest = serde_json::from_value(serde_json::json!({
            "name": name,
            "baseUrl": "https://example.test/v1",
            "apiKey": "secret-key",
            "modelId": model_id
        }))
        .unwrap();
        let error = request.into_provider(&AppType::Codex).unwrap_err();
        assert!(!format!("{error:?}").contains("secret-key"));
    }
}

#[test]
fn quick_setup_protocol_is_preserved_in_public_readback_without_credentials() {
    for protocol in ["responses", "chat"] {
        let request: ProviderQuickSetupRequest = serde_json::from_value(serde_json::json!({
            "name": "Gateway", "baseUrl": "https://example.test/v1", "apiKey": "fixture-secret",
            "modelId": "vendor/model-a", "protocol": protocol
        }))
        .unwrap();
        let mut provider = request.into_provider(&AppType::Codex).unwrap();
        if protocol == "chat" {
            crate::codex_config::prepare_codex_provider_features_for_save(&mut provider, true)
                .unwrap();
            assert_eq!(
                provider
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.image_extension_configured),
                Some(true)
            );
        }
        let config: toml::Value = provider.settings_config["config"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(
            config["model_providers"]["custom"]["wire_api"].as_str(),
            Some(protocol)
        );
        let summary = serde_json::to_value(provider_public_summary(&provider).unwrap()).unwrap();
        assert_eq!(
            summary["connection"],
            serde_json::json!({"baseUrl":"https://example.test/v1", "modelId":"vendor/model-a", "protocol":protocol})
        );
        assert!(!summary.to_string().contains("fixture-secret"));
        assert!(!summary.to_string().contains("auth"));
    }
}

#[test]
fn quick_setup_protocol_rejects_wrong_target_unknown_and_responses_features_for_chat() {
    let value = serde_json::json!({"name":"Gateway", "baseUrl":"https://example.test/v1", "apiKey":"fixture-secret", "modelId":"model-a", "protocol":"chat"});
    for app in [AppType::Claude, AppType::GrokBuild] {
        let request: ProviderQuickSetupRequest = serde_json::from_value(value.clone()).unwrap();
        assert!(request.into_provider(&app).is_err());
    }
    let mut invalid = value.clone();
    invalid["protocol"] = "unknown".into();
    assert!(serde_json::from_value::<ProviderQuickSetupRequest>(invalid).is_err());
    for feature in ["imageExtension", "websockets"] {
        let mut invalid = value.clone();
        invalid["codexFeatures"] = serde_json::json!({(feature): true});
        let request: ProviderQuickSetupRequest = serde_json::from_value(invalid).unwrap();
        assert!(request.into_provider(&AppType::Codex).is_err());
    }
}

#[test]
fn public_connection_omits_secret_urls_and_unsupported_protocols() {
    for endpoint in [
        "https://user:pass@example.test/v1",
        "https://example.test/v1?key=fixture-secret",
        "https://example.test/fixture%2Dsecret/v1",
    ] {
        let provider = Provider::with_id(
            "safe".into(),
            "Gateway".into(),
            serde_json::json!({"env": {
                "ANTHROPIC_BASE_URL":endpoint, "ANTHROPIC_AUTH_TOKEN":"fixture-secret", "ANTHROPIC_MODEL":"model-a"
            }}),
            None,
        );
        let summary = serde_json::to_value(provider_public_summary(&provider).unwrap()).unwrap();
        assert!(summary.get("connection").is_none());
    }
    let provider = Provider::with_id(
        "safe".into(),
        "Gateway".into(),
        serde_json::json!({"config":"model_provider='custom'\nmodel='m'\n[model_providers.custom]\nbase_url='https://example.test/v1'\nwire_api='unknown'"}),
        None,
    );
    assert!(provider_public_summary(&provider)
        .unwrap()
        .connection
        .is_none());
}

#[test]
fn quick_setup_request_derives_the_fixed_provider_shape() {
    let request: ProviderQuickSetupRequest = serde_json::from_value(serde_json::json!({
        "name": " Gateway ", "baseUrl": " https://example.test/v1 ",
        "apiKey": " secret-key ", "modelId": " model-a "
    }))
    .unwrap();
    let provider = request.into_provider(&AppType::Codex).unwrap();
    assert_eq!(provider.id, "fyagent-v2-quick-setup-codex");
    assert_eq!(provider.name, "Gateway");
    assert_eq!(provider.category.as_deref(), Some("custom"));
    assert!(provider.meta.is_none());
    assert!(!provider.in_failover_queue);
    assert_eq!(
        provider.settings_config["auth"]["OPENAI_API_KEY"],
        "secret-key"
    );
    let config = provider.settings_config["config"].as_str().unwrap();
    assert!(
        config.contains("requires_openai_auth = true"),
        "未开启生图时 requires_openai_auth 应为 true，实际 config:\n{config}"
    );
    assert!(
        !config.contains("experimental_bearer_token"),
        "未开启生图时不应写入 experimental_bearer_token，实际 config:\n{config}"
    );
}

#[test]
fn kimi_quick_setup_uses_native_responses_and_preserves_saved_providers() {
    for (name, base_url, model_id) in [
        ("Kimi", "https://api.moonshot.cn/v1", "kimi-k3"),
        (
            "Kimi For Coding",
            "https://api.kimi.com/coding/v1",
            "k3-256k",
        ),
    ] {
        let db = crate::database::Database::memory().expect("memory database");
        let mut saved = Provider::with_id(
            "saved-kimi".to_string(),
            name.to_string(),
            serde_json::json!({
                "auth": { "OPENAI_API_KEY": "saved-kimi-key" },
                "config": format!(
                    "# User configuration\nmodel_provider = \"saved\"\nmodel = \"user-model\"\nmodel_reasoning_effort = \"low\"\n\n[model_providers.saved]\nname = \"User Kimi\"\nbase_url = \"{base_url}\"\nwire_api = \"responses\"\nrequires_openai_auth = true\nrequest_max_retries = 3\n"
                ),
                "modelCatalog": { "models": [{
                    "model": "user-model", "contextWindow": 131072,
                    "supportsParallelToolCalls": false
                }] }
            }),
            None,
        );
        saved.meta = Some(
            serde_json::from_value(serde_json::json!({
                "apiFormat": "openai_chat",
                "promptCacheRouting": "disabled",
                "codexChatReasoning": {
                    "supportsThinking": true,
                    "supportsEffort": false,
                    "thinkingParam": "thinking",
                    "effortParam": "none",
                    "outputFormat": "reasoning_content"
                }
            }))
            .expect("legacy Kimi metadata"),
        );
        db.save_provider(AppType::Codex.as_str(), &saved)
            .expect("save existing Kimi provider");
        db.init_default_official_providers()
            .expect("initialize provider seeds");

        let request: ProviderQuickSetupRequest = serde_json::from_value(serde_json::json!({
            "name": name, "baseUrl": base_url,
            "apiKey": "new-kimi-key", "modelId": model_id
        }))
        .expect("Kimi quick-setup request");
        let provider = request.into_provider(&AppType::Codex).unwrap();
        let config = provider.settings_config["config"]
            .as_str()
            .unwrap()
            .parse::<toml_edit::DocumentMut>()
            .expect("valid Codex TOML");
        assert_eq!(config["model"].as_str(), Some(model_id));
        assert_eq!(config["model_provider"].as_str(), Some("custom"));
        let table = &config["model_providers"]["custom"];
        assert_eq!(table["base_url"].as_str(), Some(base_url));
        assert_eq!(table["wire_api"].as_str(), Some("responses"));
        assert_eq!(table["requires_openai_auth"].as_bool(), Some(true));
        assert!(
            provider.meta.is_none(),
            "native setup has no Chat overrides"
        );

        db.save_provider(AppType::Codex.as_str(), &provider)
            .expect("save new Kimi quick setup");
        let reread = db
            .get_provider_by_id(&provider.id, AppType::Codex.as_str())
            .unwrap()
            .expect("new Kimi setup was saved");
        assert_public_codex_secretref(&reread, &["new-kimi-key", "saved-kimi-key"]);
        assert_eq!(
            reread.settings_config["config"],
            provider.settings_config["config"]
        );
        assert_eq!(
            ProviderCredentials::resolve(&db, "codex", &reread)
                .unwrap()
                .settings_config["auth"]["OPENAI_API_KEY"],
            "new-kimi-key"
        );
        let saved_reread = db
            .get_provider_by_id(&saved.id, AppType::Codex.as_str())
            .unwrap()
            .expect("existing Kimi provider is retained");
        assert_public_codex_secretref(&saved_reread, &["new-kimi-key", "saved-kimi-key"]);
        assert_eq!(
            saved_reread.settings_config["config"],
            saved.settings_config["config"]
        );
        assert_eq!(
            saved_reread.settings_config["modelCatalog"],
            saved.settings_config["modelCatalog"]
        );
        assert_eq!(
            ProviderCredentials::resolve(&db, "codex", &saved_reread)
                .unwrap()
                .settings_config["auth"]["OPENAI_API_KEY"],
            "saved-kimi-key"
        );
        assert_eq!(
            serde_json::to_value(saved_reread.meta).unwrap(),
            serde_json::to_value(saved.meta).unwrap(),
            "existing Chat routing and user overrides must remain unchanged"
        );
    }
}

fn assert_public_codex_secretref(stored: &Provider, secrets: &[&str]) {
    let reference = stored.settings_config["credentialRef"]
        .as_str()
        .expect("public Codex row stores SecretRef");
    assert!(
        reference.starts_with("pc_"),
        "public credential id must stay opaque: {reference}"
    );
    assert_eq!(stored.settings_config["auth"], serde_json::json!({}));
    let public = serde_json::to_string(stored).unwrap();
    for secret in secrets {
        assert!(!public.contains(secret), "public readback leaked {secret}");
    }
}

#[test]
fn quick_setup_request_writes_image_extension_and_websocket_features() {
    let request: ProviderQuickSetupRequest = serde_json::from_value(serde_json::json!({
        "name": "Gateway", "baseUrl": "https://example.test/v1",
        "apiKey": "secret-key", "modelId": "model-a",
        "codexFeatures": { "imageExtension": true, "websockets": true }
    }))
    .unwrap();
    let provider = request.into_provider(&AppType::Codex).unwrap();
    let config = provider.settings_config["config"].as_str().unwrap();
    assert!(
        config.contains("requires_openai_auth = false"),
        "开启生图后 requires_openai_auth 应为 false，实际 config:\n{config}"
    );
    assert!(
        config.contains(
            "http_headers = { \"x-openai-actor-authorization\" = \"local-image-extension\" }"
        ),
        "开启生图后应写入生图 header，实际 config:\n{config}"
    );
    assert!(
        config.contains("supports_websockets = true"),
        "开启 WebSocket 后应写入 supports_websockets，实际 config:\n{config}"
    );
    assert!(
        config.contains("experimental_bearer_token = \"secret-key\""),
        "开启生图后应把 API Key 同步到 experimental_bearer_token，实际 config:\n{config}"
    );
    assert_eq!(
        provider.settings_config["auth"]["OPENAI_API_KEY"], "secret-key",
        "开启生图时 auth.json 形状仍应保留 OPENAI_API_KEY"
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
fn quick_setup_request_disabling_image_keeps_requires_openai_auth_true() {
    let request: ProviderQuickSetupRequest = serde_json::from_value(serde_json::json!({
        "name": "Gateway", "baseUrl": "https://example.test/v1",
        "apiKey": "secret-key", "modelId": "model-a",
        "codexFeatures": { "imageExtension": false }
    }))
    .unwrap();
    let provider = request.into_provider(&AppType::Codex).unwrap();
    let config = provider.settings_config["config"].as_str().unwrap();
    assert!(
        config.contains("requires_openai_auth = true"),
        "关闭生图后 requires_openai_auth 应保持 true，实际 config:\n{config}"
    );
    assert!(
        !config.contains("http_headers"),
        "关闭生图后不应写入生图 header，实际 config:\n{config}"
    );
    assert!(
        !config.contains("experimental_bearer_token"),
        "关闭生图后不应写入 experimental_bearer_token，实际 config:\n{config}"
    );
    assert_eq!(
        provider.settings_config["auth"]["OPENAI_API_KEY"], "secret-key",
        "关闭生图时应把 API Key 写到 auth.json"
    );
    // 显式关闭也视为已完成迁移，阻止默认迁移重新开启生图
    assert_eq!(
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.image_extension_configured),
        Some(true)
    );
}
