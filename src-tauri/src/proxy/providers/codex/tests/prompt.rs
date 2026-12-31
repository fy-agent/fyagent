#![cfg(test)]
use super::*;

#[test]
fn grok_build_toml_exposes_upstream_credentials_and_model() {
    let adapter = CodexAdapter::new();
    let provider = create_provider(json!({
        "config": r#"
[models]
default = "grok-4.5"

[model."grok-4.5"]
model = "upstream-grok-model"
base_url = "https://relay.example.com/v1/"
name = "Example Relay"
api_key = "grok-secret"
api_backend = "responses"
context_window = 500000
"#
    }));

    assert_eq!(
        adapter.extract_base_url(&provider).unwrap(),
        "https://relay.example.com/v1"
    );
    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "grok-secret");
    assert_eq!(auth.strategy, AuthStrategy::Bearer);
    assert_eq!(
        codex_provider_upstream_model(&provider).as_deref(),
        Some("upstream-grok-model")
    );
}

#[test]
fn explicit_codex_official_cards_use_chatgpt_backend() {
    let mut provider = create_provider(json!({
        "auth": {
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": { "refresh_token": "legacy-live-only-token" }
        },
        "config": ""
    }));
    provider.id = "unbound-official-account".to_string();
    provider.category = Some("official".to_string());
    assert!(is_codex_official_provider(&provider));

    let mut native = provider.clone();
    native.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
    assert!(is_codex_official_provider(&native));

    provider.id = "managed-official-account".to_string();
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("codex_oauth".to_string()),
        auth_binding: Some(crate::provider::AuthBinding {
            source: crate::provider::AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("acct-managed".to_string()),
        }),
        ..Default::default()
    });
    let adapter = CodexAdapter::new();

    assert!(!is_codex_official_provider(&provider));
    assert_eq!(
        adapter
            .extract_base_url(&provider)
            .expect("official base url"),
        "https://chatgpt.com/backend-api/codex"
    );
    assert_eq!(
        adapter.extract_auth(&provider).unwrap().strategy,
        AuthStrategy::CodexOAuth
    );
    assert_eq!(
        adapter.build_url(
            "https://chatgpt.com/backend-api/codex",
            "/responses/compact"
        ),
        "https://chatgpt.com/backend-api/codex/responses/compact"
    );

    let mut official_api_key = create_provider(json!({
        "auth": { "OPENAI_API_KEY": "sk-official" },
        "config": ""
    }));
    official_api_key.category = Some("official".to_string());
    assert!(!is_codex_official_provider(&official_api_key));

    let mut stored_bearer = create_provider(json!({
        "auth": {},
        "config": "experimental_bearer_token = \"sk-legacy\""
    }));
    stored_bearer.category = Some("official".to_string());
    assert!(!is_codex_official_provider(&stored_bearer));

    let mut unmarked_custom = create_provider(json!({
        "auth": {},
        "config": "model_provider = \"custom\"\n[model_providers.custom]\nbase_url = \"https://example.com/v1\""
    }));
    unmarked_custom.category = Some("official".to_string());
    assert!(!is_codex_official_provider(&unmarked_custom));

    let mut category_less_fixed_custom = unmarked_custom.clone();
    category_less_fixed_custom.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
    category_less_fixed_custom.category = None;
    assert!(!is_codex_official_provider(&category_less_fixed_custom));

    let mut category_less_fixed_api_key = official_api_key.clone();
    category_less_fixed_api_key.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
    category_less_fixed_api_key.category = None;
    assert!(!is_codex_official_provider(&category_less_fixed_api_key));

    let mut explicit_openai = create_provider(json!({
        "auth": { "OPENAI_API_KEY": "sk-official" },
        "config": "model_provider = \"openai\""
    }));
    explicit_openai.category = Some("official".to_string());
    assert!(!is_codex_official_provider(&explicit_openai));

    let mut managed_with_null_config = provider.clone();
    managed_with_null_config.category = None;
    managed_with_null_config.settings_config["config"] = JsonValue::Null;
    assert!(!is_codex_official_provider(&managed_with_null_config));
    assert_eq!(
        adapter
            .extract_auth(&managed_with_null_config)
            .unwrap()
            .strategy,
        AuthStrategy::CodexOAuth
    );

    let mut unified_session = create_provider(json!({
        "auth": {},
        // 旧版「统一会话历史」注入进 live、又被回填进行里的形态。
        "config": "model_provider = \"custom\"\n\n[model_providers.custom]\nname = \"OpenAI\"\nrequires_openai_auth = true\nsupports_websockets = true\nwire_api = \"responses\"\n"
    }));
    unified_session.category = Some("official".to_string());
    assert!(is_codex_official_provider(&unified_session));

    let mut implicit_custom = create_provider(json!({
        "auth": {},
        "config": "model_provider = \"ollama\""
    }));
    implicit_custom.category = Some("official".to_string());
    assert!(!is_codex_official_provider(&implicit_custom));

    let mut grok_official = create_provider(json!({ "config": "" }));
    grok_official.id = crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID.to_string();
    grok_official.category = Some("official".to_string());
    assert!(!is_codex_official_provider(&grok_official));
}

#[test]
fn subscription_codex_routes_never_become_native_auth_passthrough() {
    let adapter = CodexAdapter::new();
    let mut provider = create_provider(json!({ "auth": {}, "config": "" }));
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("codex_oauth".to_string()),
        auth_binding: Some(crate::provider::AuthBinding {
            source: crate::provider::AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("bound-account".to_string()),
        }),
        ..Default::default()
    });

    for id in [
        "fyagent-openai-codex-test",
        crate::database::CODEX_OFFICIAL_PROVIDER_ID,
    ] {
        provider.id = id.to_string();
        for category in [None, Some("third_party"), Some("official")] {
            provider.category = category.map(str::to_string);
            for config in [
                JsonValue::Null,
                json!(""),
                json!("model_provider = \"openai\"\n"),
            ] {
                provider.settings_config["config"] = config;
                assert!(!is_codex_official_provider(&provider));
                let auth = adapter
                    .extract_auth(&provider)
                    .expect("bound subscription auth");
                assert_eq!(auth.strategy, AuthStrategy::CodexOAuth);
                assert_eq!(auth.api_key, "codex_oauth_placeholder");
            }
        }
    }
}

#[test]
fn prompt_cache_routing_auto_enables_known_upstreams_only() {
    let kimi = create_provider(json!({
        "config": r#"
model_provider = "custom"
[model_providers.custom]
base_url = "https://api.kimi.com/coding/v1"
wire_api = "responses"
"#
    }));
    let openai = create_provider(json!({
        "base_url": "https://api.openai.com/v1"
    }));
    let unknown = create_provider(json!({
        "base_url": "https://strict.example.com/v1"
    }));

    assert!(should_send_codex_chat_prompt_cache_key(&kimi));
    assert!(should_send_codex_chat_prompt_cache_key(&openai));
    assert!(!should_send_codex_chat_prompt_cache_key(&unknown));
}

#[test]
fn prompt_cache_routing_user_override_wins_over_auto_detection() {
    let mut kimi = create_provider(json!({
        "base_url": "https://api.kimi.com/coding/v1"
    }));
    kimi.meta = Some(crate::provider::ProviderMeta {
        prompt_cache_routing: Some("disabled".to_string()),
        ..Default::default()
    });
    assert!(!should_send_codex_chat_prompt_cache_key(&kimi));

    let mut unknown = create_provider(json!({
        "base_url": "https://strict.example.com/v1"
    }));
    unknown.meta = Some(crate::provider::ProviderMeta {
        prompt_cache_routing: Some("enabled".to_string()),
        ..Default::default()
    });
    assert!(should_send_codex_chat_prompt_cache_key(&unknown));
}

#[test]
fn prompt_cache_key_prefers_explicit_key_then_real_session() {
    let provider = create_provider(json!({
        "base_url": "https://api.kimi.com/coding/v1"
    }));
    let mut explicit_body = json!({ "model": "kimi-for-coding" });
    assert!(inject_codex_chat_prompt_cache_key(
        &provider,
        &mut explicit_body,
        Some("request-key"),
        Some("session-key"),
    ));
    assert_eq!(explicit_body["prompt_cache_key"], "request-key");

    let mut session_body = json!({ "model": "kimi-for-coding" });
    assert!(inject_codex_chat_prompt_cache_key(
        &provider,
        &mut session_body,
        None,
        Some("session-key"),
    ));
    assert_eq!(session_body["prompt_cache_key"], "session-key");
}

#[test]
fn prompt_cache_key_is_not_injected_without_real_session_or_support() {
    let kimi = create_provider(json!({
        "base_url": "https://api.kimi.com/coding/v1"
    }));
    let mut no_session_body = json!({ "model": "kimi-for-coding" });
    assert!(!inject_codex_chat_prompt_cache_key(
        &kimi,
        &mut no_session_body,
        None,
        None,
    ));
    assert!(no_session_body.get("prompt_cache_key").is_none());

    let unknown = create_provider(json!({
        "base_url": "https://strict.example.com/v1"
    }));
    let mut unsupported_body = json!({ "model": "other" });
    assert!(!inject_codex_chat_prompt_cache_key(
        &unknown,
        &mut unsupported_body,
        Some("request-key"),
        Some("session-key"),
    ));
    assert!(unsupported_body.get("prompt_cache_key").is_none());
}

#[test]
fn test_extract_base_url_direct() {
    let adapter = CodexAdapter::new();
    let provider = create_provider(json!({
        "base_url": "https://api.openai.com/v1"
    }));

    let url = adapter.extract_base_url(&provider).unwrap();
    assert_eq!(url, "https://api.openai.com/v1");
}

#[test]
fn test_extract_auth_from_auth_field() {
    let adapter = CodexAdapter::new();
    let provider = create_provider(json!({
        "auth": {
            "OPENAI_API_KEY": "sk-test-key-12345678"
        }
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "sk-test-key-12345678");
    assert_eq!(auth.strategy, AuthStrategy::Bearer);
}

#[test]
fn test_extract_auth_falls_back_to_config_bearer_when_auth_key_empty() {
    let adapter = CodexAdapter::new();
    let provider = create_provider(json!({
        "auth": {
            "OPENAI_API_KEY": ""
        },
        "config": r#"model_provider = "custom"

[model_providers.custom]
experimental_bearer_token = "sk-config-key"
"#
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "sk-config-key");
    assert_eq!(auth.strategy, AuthStrategy::Bearer);
}

#[test]
fn test_extract_auth_from_env() {
    let adapter = CodexAdapter::new();
    let provider = create_provider(json!({
        "env": {
            "OPENAI_API_KEY": "sk-env-key-12345678"
        }
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.api_key, "sk-env-key-12345678");
}

#[test]
fn test_build_url() {
    let adapter = CodexAdapter::new();
    let url = adapter.build_url("https://api.openai.com/v1", "/responses");
    assert_eq!(url, "https://api.openai.com/v1/responses");
}

// ==================== anthropic upstream detection ====================

#[test]
fn test_uses_anthropic_from_settings_api_format() {
    let provider = create_provider(json!({ "apiFormat": "anthropic" }));
    assert!(codex_provider_uses_anthropic(&provider));

    let provider = create_provider(json!({ "api_format": "anthropic_messages" }));
    assert!(codex_provider_uses_anthropic(&provider));
}

#[test]
fn test_uses_anthropic_from_meta_api_format() {
    let mut provider = create_provider(json!({}));
    provider.meta = Some(crate::provider::ProviderMeta {
        api_format: Some("anthropic".to_string()),
        ..Default::default()
    });
    assert!(codex_provider_uses_anthropic(&provider));
}

#[test]
fn test_uses_anthropic_from_toml_wire_api() {
    let provider = create_provider(json!({
        "config": r#"model_provider = "custom"

[model_providers.custom]
wire_api = "anthropic"
"#
    }));
    assert!(codex_provider_uses_anthropic(&provider));
}

#[test]
fn test_anthropic_false_for_chat_and_responses() {
    let chat = create_provider(json!({ "apiFormat": "openai_chat" }));
    assert!(!codex_provider_uses_anthropic(&chat));
    let responses = create_provider(json!({ "apiFormat": "openai_responses" }));
    assert!(!codex_provider_uses_anthropic(&responses));
}

#[test]
fn test_anthropic_and_chat_are_mutually_exclusive() {
    let anth = create_provider(json!({ "apiFormat": "anthropic" }));
    assert!(codex_provider_uses_anthropic(&anth));
    assert!(!codex_provider_uses_chat_completions(&anth));

    let chat = create_provider(json!({ "apiFormat": "openai_chat" }));
    assert!(codex_provider_uses_chat_completions(&chat));
    assert!(!codex_provider_uses_anthropic(&chat));
}

#[test]
fn test_should_convert_responses_to_anthropic_path_guard() {
    let provider = create_provider(json!({ "apiFormat": "anthropic" }));
    assert!(should_convert_codex_responses_to_anthropic(
        &provider,
        "/responses"
    ));
    assert!(should_convert_codex_responses_to_anthropic(
        &provider,
        "/v1/responses/compact"
    ));
    assert!(should_convert_codex_responses_to_anthropic(
        &provider,
        "/responses?x=1"
    ));
    assert!(!should_convert_codex_responses_to_anthropic(
        &provider,
        "/chat/completions"
    ));
}

#[test]
fn test_resolve_catalog_profile_matches_router() {
    use crate::codex_config::CodexCatalogToolProfile;

    // Anthropic declared only via TOML wire_api (no meta.api_format) must still
    // resolve to the Anthropic catalog profile — this is the routing/catalog
    // divergence that let apply_patch leak through.
    let toml_anthropic = create_provider(json!({
        "config": r#"model_provider = "custom"

[model_providers.custom]
wire_api = "anthropic"
"#
    }));
    assert_eq!(
        resolve_codex_catalog_tool_profile(&toml_anthropic),
        CodexCatalogToolProfile::Anthropic
    );

    // Anthropic via settings apiFormat.
    let settings_anthropic = create_provider(json!({ "apiFormat": "anthropic" }));
    assert_eq!(
        resolve_codex_catalog_tool_profile(&settings_anthropic),
        CodexCatalogToolProfile::Anthropic
    );

    // Native openai_responses (meta) → NativeResponses; chat → ProxyChat.
    let mut native = create_provider(json!({}));
    native.meta = Some(crate::provider::ProviderMeta {
        api_format: Some("openai_responses".to_string()),
        ..Default::default()
    });
    assert_eq!(
        resolve_codex_catalog_tool_profile(&native),
        CodexCatalogToolProfile::NativeResponses
    );

    let chat = create_provider(json!({ "apiFormat": "openai_chat" }));
    assert_eq!(
        resolve_codex_catalog_tool_profile(&chat),
        CodexCatalogToolProfile::ProxyChat
    );

    // Host fallback (#6944): a DB row saved while the Zhipu preset was still
    // `openai_chat` but whose base_url is the vendor's native Responses
    // gateway (`/api/v1`) resolves to NativeResponses without a re-save —
    // whether the URL lives in the TOML or in settings `baseURL`.
    let legacy_chat_toml = |base_url: &str| {
        create_provider(json!({
            "apiFormat": "openai_chat",
            "config": format!(
                "model_provider = \"custom\"\n\n[model_providers.custom]\nname = \"zhipu_glm\"\nbase_url = \"{base_url}\"\nwire_api = \"responses\"\n"
            )
        }))
    };
    for base_url in [
        "https://open.bigmodel.cn/api/v1",
        "https://api.z.ai/api/v1",
        "https://Open.BigModel.cn/api/v1/",
    ] {
        assert_eq!(
            resolve_codex_catalog_tool_profile(&legacy_chat_toml(base_url)),
            CodexCatalogToolProfile::NativeResponses,
            "{base_url}"
        );
    }
    let legacy_chat_settings = create_provider(json!({
        "apiFormat": "openai_chat",
        "baseURL": "https://api.z.ai/api/v1"
    }));
    assert_eq!(
        resolve_codex_catalog_tool_profile(&legacy_chat_settings),
        CodexCatalogToolProfile::NativeResponses
    );

    // The vendor's Chat Completions endpoints are NOT its Responses gateway
    // (Zhipu: `/api/coding/paas/v4` Coding Plan, `/api/paas/v4` pay-as-you-go)
    // — a stale row there keeps ProxyChat so it is never steered onto the
    // endpoint Zhipu documents as unable to use Coding Plan quota.
    for base_url in [
        "https://open.bigmodel.cn/api/coding/paas/v4",
        "https://api.z.ai/api/coding/paas/v4",
        "https://open.bigmodel.cn/api/paas/v4",
        "https://open.bigmodel.cn/api/paas/v4/chat/completions",
    ] {
        assert_eq!(
            resolve_codex_catalog_tool_profile(&legacy_chat_toml(base_url)),
            CodexCatalogToolProfile::ProxyChat,
            "{base_url}"
        );
    }

    // Host matching is on DNS labels: `xyz.ai` must not be captured by the
    // 4-char `z.ai` entry (it would lose apply_patch and web_search).
    for base_url in [
        "https://api.xyz.ai/v1",
        "https://viz.ai/v1",
        "https://z.ai.example.com/v1",
    ] {
        assert_eq!(
            resolve_codex_catalog_tool_profile(&legacy_chat_toml(base_url)),
            CodexCatalogToolProfile::ProxyChat,
            "{base_url}"
        );
    }

    // An explicit `openai_responses` on an unlisted host is untouched by the
    // fallback (it only ever widens toward NativeResponses for listed hosts).
    let explicit_native = create_provider(json!({
        "apiFormat": "openai_responses",
        "baseURL": "https://api.xyz.ai/v1"
    }));
    assert_eq!(
        resolve_codex_catalog_tool_profile(&explicit_native),
        CodexCatalogToolProfile::NativeResponses
    );
}

#[test]
fn native_responses_url_guard_matches_gateway_not_chat_paths() {
    for url in [
        "https://open.bigmodel.cn/api/v1",
        "https://api.z.ai/api/v1",
        "https://api.xiaomimimo.com/v1",
        "https://token-plan-cn.xiaomimimo.com/v1",
        "https://api.minimaxi.com/v1",
        "https://api.minimax.cn/v1",
        "https://api.minimax.io/v1",
        "https://api.longcat.chat/openai/v1",
    ] {
        assert!(is_codex_native_responses_url(url), "{url}");
    }
    for url in [
        "https://open.bigmodel.cn/api/coding/paas/v4",
        "https://api.z.ai/api/coding/paas/v4",
        "https://open.bigmodel.cn/api/paas/v4",
        "https://api.minimaxi.com/v1/chat/completions",
        "https://api.minimax.cn/v1/chat/completions",
        "https://api.minimax.cn.example.com/v1",
        "https://api.xyz.ai/v1",
        "https://api.deepseek.com",
        "",
    ] {
        assert!(!is_codex_native_responses_url(url), "{url}");
    }
}

#[test]
fn new_native_presets_respect_explicit_format_without_reclassifying_chat() {
    use crate::codex_config::CodexCatalogToolProfile;

    for base_url in [
        "https://api.stepfun.com/v1",
        "https://api.stepfun.ai/v1",
        "https://api.stepfun.com/step_plan/v1",
        "https://qianfan.baidubce.com/v2",
        "https://maas-coding-api.cn-huabei-1.xf-yun.com/v1",
        "https://tokenhub.tencentmaas.com/plan/v3",
    ] {
        for (api_format, expected) in [
            ("openai_responses", CodexCatalogToolProfile::NativeResponses),
            ("openai_chat", CodexCatalogToolProfile::ProxyChat),
        ] {
            let provider = create_provider(json!({
                "apiFormat": api_format,
                "baseURL": base_url,
            }));
            assert_eq!(
                resolve_codex_catalog_tool_profile(&provider),
                expected,
                "{api_format} @ {base_url}",
            );
        }
    }
}

#[test]
fn test_apply_codex_upstream_model_preserves_one_m_catalog_model() {
    // Regression for the [1m] path: a request model carrying the [1m] marker must
    // match its catalog entry and be preserved (not overridden by the provider
    // default) so the transform can later strip [1m] and emit the context-1m beta.
    // This only works because the forwarder no longer strips [1m] before this call
    // on the Anthropic path.
    let provider = create_provider(json!({
        "config": r#"model_provider = "custom"
model = "claude-opus-4-1"

[model_providers.custom]
wire_api = "anthropic"
"#,
        "modelCatalog": {
            "models": [
                { "model": "claude-opus-4-1[1m]" }
            ]
        }
    }));
    let mut body = json!({ "model": "claude-opus-4-1[1m]", "input": "hi" });
    let result = apply_codex_upstream_model(&provider, &mut body);
    assert_eq!(result.as_deref(), Some("claude-opus-4-1[1m]"));
    assert_eq!(
        body.get("model").and_then(|v| v.as_str()),
        Some("claude-opus-4-1[1m]")
    );
}

#[test]
fn test_anthropic_auth_defaults_to_bearer() {
    // No meta.apiKeyField (defaults to ANTHROPIC_AUTH_TOKEN) → Authorization: Bearer only
    let adapter = CodexAdapter::new();
    let provider = create_provider(json!({
        "apiFormat": "anthropic",
        "auth": { "OPENAI_API_KEY": "sk-anthropic-key-123" }
    }));

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.strategy, AuthStrategy::Bearer);

    let headers = adapter.get_auth_headers(&auth).unwrap();
    let names: Vec<String> = headers
        .iter()
        .map(|(name, _)| name.as_str().to_string())
        .collect();
    assert_eq!(names, vec!["authorization".to_string()]);
}

#[test]
fn test_anthropic_auth_x_api_key_when_selected() {
    // meta.apiKeyField = ANTHROPIC_API_KEY → x-api-key only
    let adapter = CodexAdapter::new();
    let mut provider = create_provider(json!({
        "apiFormat": "anthropic",
        "auth": { "OPENAI_API_KEY": "sk-anthropic-key-123" }
    }));
    provider.meta = Some(crate::provider::ProviderMeta {
        api_format: Some("anthropic".to_string()),
        api_key_field: Some("ANTHROPIC_API_KEY".to_string()),
        ..Default::default()
    });

    let auth = adapter.extract_auth(&provider).unwrap();
    assert_eq!(auth.strategy, AuthStrategy::Anthropic);

    let headers = adapter.get_auth_headers(&auth).unwrap();
    let names: Vec<String> = headers
        .iter()
        .map(|(name, _)| name.as_str().to_string())
        .collect();
    assert_eq!(names, vec!["x-api-key".to_string()]);
}

#[test]
fn test_build_url_origin_adds_v1() {
    let adapter = CodexAdapter::new();
    let url = adapter.build_url("https://api.openai.com", "/responses");
    assert_eq!(url, "https://api.openai.com/v1/responses");
}

#[test]
fn test_build_url_custom_prefix_no_v1() {
    let adapter = CodexAdapter::new();
    let url = adapter.build_url("https://example.com/openai", "/responses");
    assert_eq!(url, "https://example.com/openai/responses");
}

#[test]
fn test_build_url_dedup_v1() {
    let adapter = CodexAdapter::new();
    // base_url 已包含 /v1，endpoint 也包含 /v1
    let url = adapter.build_url("https://www.packyapi.com/v1", "/v1/responses");
    assert_eq!(url, "https://www.packyapi.com/v1/responses");
}

#[test]
fn test_codex_provider_uses_chat_completions_from_active_wire_api() {
    let provider = create_provider(json!({
        "config": r#"
model_provider = "chat_only"
model = "gpt-5"

[model_providers.chat_only]
name = "Chat Only"
base_url = "https://example.com/v1"
wire_api = "chat"
"#
    }));

    assert!(codex_provider_uses_chat_completions(&provider));
    assert!(should_convert_codex_responses_to_chat(
        &provider,
        "/responses?stream=true"
    ));
    assert!(!should_convert_codex_responses_to_chat(
        &provider,
        "/chat/completions"
    ));
}

#[test]
fn test_codex_provider_uses_chat_completions_from_full_chat_url() {
    let provider = create_provider(json!({
        "base_url": "https://example.com/v1/chat/completions"
    }));

    assert!(codex_provider_uses_chat_completions(&provider));
    assert!(should_convert_codex_responses_to_chat(
        &provider,
        "/v1/responses/compact"
    ));
}

#[test]
fn test_codex_provider_uses_chat_completions_from_meta_api_format_for_compact() {
    let mut provider = create_provider(json!({
        "base_url": "https://example.com/v1"
    }));
    provider.meta = Some(crate::provider::ProviderMeta {
        api_format: Some("openai_chat".to_string()),
        ..Default::default()
    });

    assert!(codex_provider_uses_chat_completions(&provider));
    assert!(should_convert_codex_responses_to_chat(
        &provider,
        "/responses/compact?stream=true"
    ));
}

#[test]
fn test_codex_provider_uses_chat_completions_from_meta_api_format_for_responses() {
    let mut provider = create_provider(json!({
        "base_url": "https://api.deepseek.com/v1"
    }));
    provider.meta = Some(crate::provider::ProviderMeta {
        api_format: Some("openai_chat".to_string()),
        ..Default::default()
    });

    assert!(should_convert_codex_responses_to_chat(
        &provider,
        "/v1/responses"
    ));
}
