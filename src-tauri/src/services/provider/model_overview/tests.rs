#![cfg(test)]
use super::*;

#[test]
fn adapts_known_provider_urls_between_openai_and_anthropic() {
    let (claude_url, warn) = adapt_base_url_for_target(
        BatchSetupTargetId::Codex,
        "https://api.deepseek.com/v1",
        BatchSetupTargetId::Claude,
    );
    assert_eq!(claude_url, "https://api.deepseek.com/anthropic");
    assert!(warn.is_none());

    let (openai_url, warn2) = adapt_base_url_for_target(
        BatchSetupTargetId::Claude,
        "https://open.bigmodel.cn/api/anthropic",
        BatchSetupTargetId::Opencode,
    );
    assert_eq!(openai_url, "https://open.bigmodel.cn/api/paas/v4");
    assert!(warn2.is_none());
}

#[test]
fn unknown_gateway_warns_when_cloning_across_anthropic_boundary() {
    let (url, warn) = adapt_base_url_for_target(
        BatchSetupTargetId::Codex,
        "https://gateway.internal.example/v1",
        BatchSetupTargetId::Claude,
    );
    assert_eq!(url, "https://gateway.internal.example/v1");
    assert!(warn.is_some());
}

#[test]
fn overview_snapshot_serialization_never_contains_secret_fields() {
    let snap = TargetModelSnapshot {
        target: BatchSetupTargetId::Codex,
        configured: true,
        provider_id: Some("p1".to_string()),
        provider_name: Some("DeepSeek".to_string()),
        base_url: Some("https://api.deepseek.com/v1".to_string()),
        endpoint_host: Some("api.deepseek.com".to_string()),
        model_id: Some("deepseek-v4-pro".to_string()),
        protocol: Some(ApiProtocol::Responses),
        model_count: 1,
        credential_source: ModelCredentialSource::ApiKey,
        can_probe: true,
        can_clone_source: true,
        can_rotate_key: true,
        status_note: None,
    };
    let serialized = serde_json::to_string(&snap).unwrap();
    let json: serde_json::Value = serde_json::from_str(&serialized).unwrap();
    let obj = json.as_object().expect("snapshot serializes to object");
    assert!(!obj.contains_key("apiKey"));
    assert!(!obj.contains_key("api_key"));
    assert!(!obj.contains_key("secret"));
    assert!(!serialized.contains("sk-"));
    assert_eq!(
        obj.get("credentialSource").and_then(|v| v.as_str()),
        Some("api_key")
    );
    assert_eq!(
        obj.get("endpointHost").and_then(|v| v.as_str()),
        Some("api.deepseek.com")
    );
}

#[test]
fn rotation_rejects_oauth_or_unconfigured_targets() {
    let oauth_details = NativeTargetDetails {
        snapshot: TargetModelSnapshot {
            target: BatchSetupTargetId::Codex,
            configured: true,
            provider_id: Some("codex-official".to_string()),
            provider_name: Some("OpenAI Official".to_string()),
            base_url: None,
            endpoint_host: None,
            model_id: None,
            protocol: None,
            model_count: 1,
            credential_source: ModelCredentialSource::Oauth,
            can_probe: false,
            can_clone_source: false,
            can_rotate_key: false,
            status_note: Some("官方订阅账号".to_string()),
        },
        api_key: None,
        extra_model_ids: Vec::new(),
    };
    let err = build_rotation_spec(&oauth_details).unwrap_err();
    assert!(err.contains("官方订阅账号"));
}

#[test]
fn adapts_volcengine_minimax_cn_siliconflow_and_openrouter_urls() {
    let (volc_openai, warn1) = adapt_base_url_for_target(
        BatchSetupTargetId::Claude,
        "https://ark.cn-beijing.volces.com/api/compatible",
        BatchSetupTargetId::Codex,
    );
    assert_eq!(volc_openai, "https://ark.cn-beijing.volces.com/api/v3");
    assert!(warn1.is_none());

    let (volc_claude, warn2) = adapt_base_url_for_target(
        BatchSetupTargetId::Codex,
        "https://ark.cn-beijing.volces.com/api/v3",
        BatchSetupTargetId::Claude,
    );
    assert_eq!(
        volc_claude,
        "https://ark.cn-beijing.volces.com/api/compatible"
    );
    assert!(warn2.is_none());

    let (minimax_cn, warn3) = adapt_base_url_for_target(
        BatchSetupTargetId::Codex,
        "https://api.minimax.cn/v1",
        BatchSetupTargetId::Claude,
    );
    assert_eq!(minimax_cn, "https://api.minimax.cn/anthropic");
    assert!(warn3.is_none());

    let (sf_claude, warn4) = adapt_base_url_for_target(
        BatchSetupTargetId::Codex,
        "https://api.siliconflow.cn/v1",
        BatchSetupTargetId::Claude,
    );
    assert_eq!(sf_claude, "https://api.siliconflow.cn");
    assert!(warn4.is_none());

    let (or_claude, warn5) = adapt_base_url_for_target(
        BatchSetupTargetId::Codex,
        "https://openrouter.ai/api/v1",
        BatchSetupTargetId::Claude,
    );
    assert_eq!(or_claude, "https://openrouter.ai/api");
    assert!(warn5.is_none());
}

#[test]
#[serial_test::serial]
fn source512_read_only_overview_respects_the_local_pointer() {
    super::super::tests::with_test_home(|state, _| {
        let id = "official-account";
        let mut provider =
            Provider::with_id(id.into(), "account".into(), serde_json::json!({}), None);
        provider.category = Some("official".into());
        state.db.save_provider_record("codex", &provider).unwrap();
        state.db.set_current_provider("codex", id).unwrap();
        assert!(
            inspect_target(state, BatchSetupTargetId::Codex)
                .snapshot
                .configured
        );
        crate::settings::set_current_provider(&AppType::Codex, Some("missing-local-account"))
            .unwrap();
        assert!(
            !inspect_target(state, BatchSetupTargetId::Codex)
                .snapshot
                .configured
        );
        assert_eq!(
            crate::settings::snapshot_current_provider(&AppType::Codex)
                .unwrap()
                .as_deref(),
            Some("missing-local-account")
        );
    });
}
#[test]
fn codex_bearer_token_rotation_preserves_custom_provider_fields() {
    let original = r#"
model_provider = "my_corp_gw"
model = "gpt-5.3-codex"

[model_providers.my_corp_gw]
name = "Corp Gateway"
base_url = "https://gw.corp.example/v1"
wire_api = "responses"
supports_websockets = true
experimental_bearer_token = "sk-old-token-1234"
"#;
    let updated = update_codex_toml_bearer_token(original, "sk-new-token-9999");
    assert!(updated.contains("model_provider = \"my_corp_gw\""));
    assert!(updated.contains("supports_websockets = true"));
    assert!(updated.contains("experimental_bearer_token = \"sk-new-token-9999\""));
    assert!(!updated.contains("sk-old-token-1234"));
}
