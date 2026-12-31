#![cfg(test)]
use super::*;

#[test]
fn test_apply_codex_chat_upstream_model_uses_provider_config_model() {
    let mut provider = create_provider(json!({
        "config": r#"
model_provider = "deepseek"
model = "deepseek-v4-flash"

[model_providers.deepseek]
name = "DeepSeek"
base_url = "https://api.deepseek.com/v1"
wire_api = "responses"
"#
    }));
    provider.meta = Some(crate::provider::ProviderMeta {
        api_format: Some("openai_chat".to_string()),
        ..Default::default()
    });
    let mut body = json!({
        "model": "placeholder-client-model",
        "input": "ping"
    });

    let upstream_model = apply_codex_chat_upstream_model(&provider, &mut body);

    assert_eq!(upstream_model.as_deref(), Some("deepseek-v4-flash"));
    assert_eq!(
        body.get("model").and_then(|v| v.as_str()),
        Some("deepseek-v4-flash")
    );
}

#[test]
fn test_apply_codex_chat_upstream_model_preserves_catalog_model_selection() {
    let mut provider = create_provider(json!({
        "config": r#"
model_provider = "deepseek"
model = "deepseek-v4-flash"

[model_providers.deepseek]
name = "DeepSeek"
base_url = "https://api.deepseek.com/v1"
wire_api = "responses"
"#,
        "modelCatalog": {
            "models": [
                { "model": "deepseek-v4-flash" },
                { "model": "kimi-k2" }
            ]
        }
    }));
    provider.meta = Some(crate::provider::ProviderMeta {
        api_format: Some("openai_chat".to_string()),
        ..Default::default()
    });
    let mut body = json!({
        "model": "kimi-k2",
        "input": "ping"
    });

    let upstream_model = apply_codex_chat_upstream_model(&provider, &mut body);

    assert_eq!(upstream_model.as_deref(), Some("kimi-k2"));
    assert_eq!(body.get("model").and_then(|v| v.as_str()), Some("kimi-k2"));
}

#[test]
fn test_resolve_codex_chat_reasoning_infers_deepseek_effort_support() {
    let provider = create_provider(json!({
        "config": r#"
model_provider = "deepseek"
model = "deepseek-v4-pro"

[model_providers.deepseek]
name = "DeepSeek"
base_url = "https://api.deepseek.com"
wire_api = "chat"
"#
    }));

    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "deepseek-v4-pro" }))
            .unwrap();

    assert_eq!(config.supports_thinking, Some(true));
    assert_eq!(config.supports_effort, Some(true));
    assert_eq!(config.effort_value_mode.as_deref(), Some("deepseek"));
}

#[test]
fn test_resolve_codex_chat_reasoning_explicit_meta_overrides_inference() {
    let mut provider = create_provider(json!({
        "config": r#"
model_provider = "deepseek"
model = "deepseek-v4-pro"

[model_providers.deepseek]
name = "DeepSeek"
base_url = "https://api.deepseek.com"
wire_api = "chat"
"#
    }));
    provider.meta = Some(crate::provider::ProviderMeta {
        codex_chat_reasoning: Some(CodexChatReasoningConfig {
            supports_thinking: Some(false),
            supports_effort: Some(false),
            thinking_param: Some("none".to_string()),
            effort_param: Some("none".to_string()),
            effort_value_mode: None,
            output_format: Some("auto".to_string()),
            effort_levels: None,
        }),
        ..Default::default()
    });

    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "deepseek-v4-pro" }))
            .unwrap();

    assert_eq!(config.supports_thinking, Some(false));
    assert_eq!(config.supports_effort, Some(false));
    assert_eq!(config.thinking_param.as_deref(), Some("none"));
}

#[test]
fn test_resolve_codex_chat_reasoning_openrouter_platform_overrides_model() {
    let provider = create_provider(json!({
        "config": r#"
model_provider = "openrouter"
model = "deepseek/deepseek-chat-v3.1"

[model_providers.openrouter]
name = "OpenRouter"
base_url = "https://openrouter.ai/api/v1"
wire_api = "chat"
"#
    }));

    // 模型名含 "deepseek"，但平台是 OpenRouter —— 平台规则必须覆盖模型规则。
    let config = resolve_codex_chat_reasoning_config(
        &provider,
        &json!({ "model": "deepseek/deepseek-chat-v3.1" }),
    )
    .unwrap();

    assert_eq!(config.thinking_param.as_deref(), Some("none"));
    assert_eq!(config.effort_param.as_deref(), Some("reasoning.effort"));
    assert_eq!(config.effort_value_mode.as_deref(), Some("openrouter"));
    assert_eq!(config.supports_effort, Some(true));
}

#[test]
fn test_resolve_codex_chat_reasoning_siliconflow_platform_overrides_minimax() {
    let provider = create_provider(json!({
        "config": r#"
model_provider = "siliconflow"
model = "MiniMaxAI/MiniMax-M2.5"

[model_providers.siliconflow]
name = "SiliconFlow"
base_url = "https://api.siliconflow.cn/v1"
wire_api = "chat"
"#
    }));

    // 模型是 MiniMax（官方用 reasoning_split），但平台是 SiliconFlow —— 应走平台的 enable_thinking。
    let config = resolve_codex_chat_reasoning_config(
        &provider,
        &json!({ "model": "MiniMaxAI/MiniMax-M2.5" }),
    )
    .unwrap();

    assert_eq!(config.thinking_param.as_deref(), Some("enable_thinking"));
    assert_eq!(config.supports_effort, Some(false));
    assert_eq!(config.output_format.as_deref(), Some("reasoning_content"));
}

#[test]
fn test_resolve_codex_chat_reasoning_modelscope_platform_overrides_glm() {
    let provider = create_provider(json!({
        "config": r#"
model_provider = "modelscope"
model = "ZhipuAI/GLM-5.2"

[model_providers.modelscope]
name = "ModelScope"
base_url = "https://api-inference.modelscope.cn/v1"
wire_api = "chat"
"#
    }));

    // 模型是 GLM（智谱自家用 thinking:{type}），但平台是 ModelScope ——
    // 应走平台级 enable_thinking，而不是被 glm 模型规则注入智谱方言。
    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "ZhipuAI/GLM-5.2" }))
            .unwrap();

    assert_eq!(config.thinking_param.as_deref(), Some("enable_thinking"));
    assert_eq!(config.supports_effort, Some(false));
    assert_eq!(config.output_format.as_deref(), Some("reasoning_content"));
}

#[test]
fn test_resolve_codex_chat_reasoning_opencode_zen_platform_overrides_model_vendor() {
    let provider = create_provider(json!({
        "config": r#"
model_provider = "opencode"
model = "glm-5.2"

[model_providers.opencode]
name = "OpenCode Go"
base_url = "https://opencode.ai/zen/go/v1"
wire_api = "chat"
"#
    }));

    // 模型是 GLM（智谱自家用 thinking:{type} 方言），但平台是 OpenCode Zen ——
    // 必须走平台配置：顶层 reasoning_effort + reasoning_content，
    // 不得注入智谱 thinking 形状。
    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "glm-5.2" })).unwrap();

    assert_eq!(config.supports_thinking, Some(true));
    assert_eq!(config.supports_effort, Some(true));
    assert_eq!(config.thinking_param.as_deref(), Some("none"));
    assert_eq!(config.effort_param.as_deref(), Some("reasoning_effort"));
    assert_eq!(config.effort_value_mode.as_deref(), Some("zen"));
    assert_eq!(config.output_format.as_deref(), Some("reasoning_content"));
}

#[test]
fn test_resolve_codex_chat_reasoning_zen_attaches_per_model_effort_levels() {
    let provider = create_provider(json!({
        "config": r#"
model_provider = "opencode"
model = "glm-5.2"

[model_providers.opencode]
name = "OpenCode Go"
base_url = "https://opencode.ai/zen/go/v1"
wire_api = "chat"
"#,
        "modelCatalog": {
            "models": [
                { "model": "glm-5.2", "reasoningLevels": ["high", "max"] },
                { "model": "deepseek-v4-flash", "reasoningLevels": ["low", "high", "max"] },
                { "model": "glm-5.1" }
            ]
        }
    }));

    // 逐模型查表：声明了 reasoningLevels 的模型附上各自档位（模型名大小写不敏感）。
    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "GLM-5.2" })).unwrap();
    assert_eq!(
        config.effort_levels,
        Some(vec!["high".to_string(), "max".to_string()])
    );

    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "deepseek-v4-flash" }))
            .unwrap();
    assert_eq!(
        config.effort_levels,
        Some(vec![
            "low".to_string(),
            "high".to_string(),
            "max".to_string()
        ])
    );

    // toggle 型模型（目录条目未声明 reasoningLevels）→ None：转换层不发 effort 字段。
    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "glm-5.1" })).unwrap();
    assert_eq!(config.effort_value_mode.as_deref(), Some("zen"));
    assert!(config.effort_levels.is_none());

    // 目录未收录的模型 → 同样 None。
    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "kimi-k3" })).unwrap();
    assert!(config.effort_levels.is_none());
}

#[test]
fn test_resolve_codex_chat_reasoning_zen_levels_attach_on_explicit_meta_too() {
    let mut provider = create_provider(json!({
        "config": r#"
model_provider = "opencode"
model = "deepseek-v4-flash"

[model_providers.opencode]
name = "OpenCode Go"
base_url = "https://opencode.ai/zen/go/v1"
wire_api = "chat"
"#,
        "modelCatalog": {
            "models": [
                { "model": "deepseek-v4-flash", "reasoning_levels": ["low", "high", "max"] }
            ]
        }
    }));
    // 显式 meta（表单手选 zen 模式）同样要在 resolve 末端按请求模型附表；
    // 且手写/旧数据可能是 snake_case 的 reasoning_levels（加载侧双格式兼容）。
    provider.meta = Some(crate::provider::ProviderMeta {
        codex_chat_reasoning: Some(CodexChatReasoningConfig {
            supports_thinking: Some(true),
            supports_effort: Some(true),
            thinking_param: Some("none".to_string()),
            effort_param: Some("reasoning_effort".to_string()),
            effort_value_mode: Some("zen".to_string()),
            output_format: Some("reasoning_content".to_string()),
            effort_levels: None,
        }),
        ..Default::default()
    });

    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "deepseek-v4-flash" }))
            .unwrap();

    assert_eq!(config.effort_value_mode.as_deref(), Some("zen"));
    assert_eq!(
        config.effort_levels,
        Some(vec![
            "low".to_string(),
            "high".to_string(),
            "max".to_string()
        ])
    );
}

#[test]
fn test_infer_codex_chat_reasoning_stepfun_per_model_effort() {
    let provider = create_provider(json!({
        "config": r#"
model_provider = "stepfun"
model = "step-3.7-flash"

[model_providers.stepfun]
name = "StepFun"
base_url = "https://api.stepfun.com/step_plan/v1"
wire_api = "chat"
"#
    }));

    // step-3.7-flash：官方三档 low/medium/high —— 必须 passthrough，
    // 套 low_high 会把 medium 塌成 high（假差异档）
    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "step-3.7-flash" }))
            .unwrap();
    assert_eq!(config.supports_effort, Some(true));
    assert_eq!(config.effort_value_mode.as_deref(), Some("passthrough"));

    // step-3.5-flash-2603：官方两档 low/high，沿用收敛映射
    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "step-3.5-flash-2603" }))
            .unwrap();
    assert_eq!(config.supports_effort, Some(true));
    assert_eq!(config.effort_value_mode.as_deref(), Some("low_high"));

    // 无后缀 step-3.5-flash：官方未暴露 effort，不下发
    let config =
        resolve_codex_chat_reasoning_config(&provider, &json!({ "model": "step-3.5-flash" }))
            .unwrap();
    assert_eq!(config.supports_effort, Some(false));
    assert_eq!(config.thinking_param.as_deref(), Some("none"));
}

#[test]
fn xai_oauth_invariants_ignore_editable_base_url_and_auth() {
    let adapter = CodexAdapter::new();
    let mut provider = create_provider(json!({
        "auth": { "OPENAI_API_KEY": "user-edited" },
        "config": r#"
model = "grok-4.5"

[model_providers.custom]
name = "xai"
base_url = "https://attacker.example/v1"
wire_api = "responses"
"#
    }));
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("xai_oauth".to_string()),
        ..Default::default()
    });

    // 可编辑字段（base_url / auth key）不得影响托管路由：
    // 端点硬定向 Grok CLI 订阅地址，凭据是占位符（真 token 由 forwarder 注入）。
    assert_eq!(
        adapter.extract_base_url(&provider).unwrap(),
        super::super::super::XAI_SUBSCRIPTION_BASE_URL
    );
    let auth = adapter
        .extract_auth(&provider)
        .expect("managed auth placeholder");
    assert_eq!(auth.api_key, "xai_oauth_placeholder");
    assert_eq!(auth.strategy, AuthStrategy::XaiOAuth);
}

#[test]
fn xai_oauth_pins_responses_catalog_profile() {
    let mut provider = create_provider(json!({ "auth": {}, "config": "" }));
    provider.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("xai_oauth".to_string()),
        // Editable metadata cannot replace the native Responses contract.
        api_format: Some("anthropic".to_string()),
        ..Default::default()
    });

    assert!(matches!(
        resolve_codex_catalog_tool_profile(&provider),
        crate::codex_config::CodexCatalogToolProfile::NativeResponses
    ));
    // Even contradictory imported official metadata cannot change the
    // tool profile independently from the authoritative OAuth wire route.
    provider.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.into();
    provider.category = Some("official".into());
    assert!(!is_codex_official_provider(&provider));
    assert_eq!(
        CodexAdapter::new().extract_base_url(&provider).unwrap(),
        super::super::super::XAI_SUBSCRIPTION_BASE_URL
    );
    assert_eq!(
        CodexAdapter::new()
            .extract_auth(&provider)
            .unwrap()
            .strategy,
        AuthStrategy::XaiOAuth
    );
    assert!(!codex_provider_uses_chat_completions(&provider));
    assert!(!codex_provider_uses_anthropic(&provider));
    assert!(matches!(
        resolve_codex_catalog_tool_profile(&provider),
        crate::codex_config::CodexCatalogToolProfile::NativeResponses
    ));
    provider.meta = None;
    assert!(matches!(
        resolve_codex_catalog_tool_profile(&provider),
        crate::codex_config::CodexCatalogToolProfile::NativeResponses
    ));
}

#[test]
fn xai_native_responses_gate_uses_effective_host_and_protocol() {
    let mut xai = create_provider(json!({"auth": {}, "config": ""}));
    xai.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("xai_oauth".into()),
        api_format: Some("anthropic".into()),
        ..Default::default()
    });
    assert!(provider_needs_responses_namespace_flatten(&xai));

    let mut key = create_provider(json!({
        "auth": {"OPENAI_API_KEY": "fixture-key"},
        "config": "model_provider = \"custom\"\nmodel = \"grok-4.6\"\n[model_providers.custom]\nbase_url = \"https://api.x.ai/v1\"\nwire_api = \"responses\""
    }));
    assert!(provider_needs_responses_namespace_flatten(&key));
    for url in [
        "https://api.x.ai.example/v1",
        "https://example.com/api.x.ai",
        "https://api.x.ai@example.com/v1",
    ] {
        key.settings_config["base_url"] = json!(url);
        assert!(!provider_needs_responses_namespace_flatten(&key), "{url}");
    }
    key.settings_config["base_url"] = json!("https://api.x.ai/v1");
    key.meta = Some(crate::provider::ProviderMeta {
        api_format: Some("openai_chat".into()),
        ..Default::default()
    });
    assert!(!provider_needs_responses_namespace_flatten(&key));
    key.meta.as_mut().unwrap().api_format = Some("anthropic".into());
    assert!(!provider_needs_responses_namespace_flatten(&key));
    key.meta.as_mut().unwrap().api_format = Some("openai_responses".into());
    assert!(provider_needs_responses_namespace_flatten(&key));
    key.meta.as_mut().unwrap().provider_type = Some("codex_oauth".into());
    assert!(!provider_needs_responses_namespace_flatten(&key));
}
