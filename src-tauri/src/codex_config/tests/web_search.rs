use super::*;

#[test]
fn model_catalog_json_field_writes_relative_filename() {
    let input = r#"model_provider = "any"

[model_providers.any]
name = "any"
"#;
    let catalog_path = Path::new("/tmp/fyagent-model-catalog.json");

    let result = set_codex_model_catalog_json_field(input, Some(catalog_path)).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();
    assert_eq!(
        parsed
            .get("model_catalog_json")
            .and_then(|value| value.as_str()),
        Some(FYAGENT_CODEX_MODEL_CATALOG_FILENAME)
    );
    assert!(
        parsed
            .get("model_providers")
            .and_then(|value| value.get("any"))
            .and_then(|value| value.get("model_catalog_json"))
            .is_none(),
        "model_catalog_json should stay top-level"
    );
}

#[test]
fn native_web_search_field_disables_at_top_level() {
    // Native `/responses` gateways reject the web_search tool, so the
    // NativeResponses profile must write the top-level disable line even
    // when sections are present (it must NOT land inside a section).
    let input = r#"model_provider = "custom"

[model_providers.custom]
name = "xiaomi_mimo"
"#;
    let result = set_codex_native_web_search_field(input, true).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();
    assert_eq!(
        parsed.get("web_search").and_then(|value| value.as_str()),
        Some("disabled")
    );
    assert!(
        parsed
            .get("model_providers")
            .and_then(|value| value.get("custom"))
            .and_then(|value| value.get("web_search"))
            .is_none(),
        "web_search should stay top-level"
    );
}

#[test]
fn native_web_search_field_removes_own_sentinel_when_not_disabled() {
    // Switching away from a native provider must re-enable web search by
    // removing fyagent's own "disabled" sentinel.
    let input = r#"model = "gpt-5.5"
web_search = "disabled"
"#;
    let result = set_codex_native_web_search_field(input, false).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();
    assert!(
        parsed.get("web_search").is_none(),
        "fyagent's disabled sentinel should be removed when not native"
    );
}

#[test]
fn native_web_search_field_preserves_user_value() {
    // A user's own web_search value must never be clobbered by cleanup,
    // only fyagent's "disabled" sentinel is owned/removable.
    let input = r#"web_search = "enabled"
"#;
    let result = set_codex_native_web_search_field(input, false).unwrap();
    let parsed: toml::Value = toml::from_str(&result).unwrap();
    assert_eq!(
        parsed.get("web_search").and_then(|value| value.as_str()),
        Some("enabled"),
        "a user-set web_search value must be preserved"
    );
}

#[test]
fn anthropic_profile_disables_web_search_without_catalog() {
    // Regression: even when no model catalog is generated (empty/absent
    // modelCatalog), an Anthropic provider must still disable web_search — the
    // Responses→Anthropic transform drops the hosted tool, so leaving it on
    // exposes a dead tool. The None-catalog branch previously always left it on.
    let config = "model = \"claude-sonnet-4-6\"\n";
    let settings = serde_json::json!({});

    let anthropic = prepare_codex_config_text_with_model_catalog(
        &settings,
        config,
        CodexCatalogToolProfile::Anthropic,
    )
    .unwrap();
    let parsed: toml::Value = toml::from_str(&anthropic).unwrap();
    assert_eq!(
        parsed.get("web_search").and_then(|v| v.as_str()),
        Some("disabled"),
        "Anthropic profile must disable web_search even with no catalog"
    );

    // ProxyChat on the same no-catalog path must NOT add a disable line.
    let proxy = prepare_codex_config_text_with_model_catalog(
        &settings,
        config,
        CodexCatalogToolProfile::ProxyChat,
    )
    .unwrap();
    let parsed: toml::Value = toml::from_str(&proxy).unwrap();
    assert!(
        parsed.get("web_search").is_none(),
        "ProxyChat profile must not disable web_search on the no-catalog path"
    );
}

#[test]
fn web_search_blacklist_disables_only_known_reject_gateways() {
    let cfg = |model: &str, base_url: &str| {
        format!(
                "model_provider = \"custom\"\nmodel = \"{model}\"\n\n[model_providers.custom]\nname = \"x\"\nbase_url = \"{base_url}\"\nwire_api = \"responses\"\n"
            )
    };

    // Blacklisted by host (first-party reject gateways) → disable.
    for (model, host) in [
        ("mimo-v2.5-pro", "https://api.xiaomimimo.com/v1"),
        ("mimo-v2.5", "https://token-plan-cn.xiaomimimo.com/v1"),
        ("LongCat-2.0", "https://api.longcat.chat/openai/v1"),
        ("MiniMax-M3", "https://api.minimax.io/v1"),
        ("MiniMax-M3", "https://api.minimaxi.com/v1"),
        // Use an alias to exercise host detection independently of the
        // MiniMax model-prefix fallback.
        ("custom-model", "https://api.minimax.cn/v1"),
        ("step-4-flash", "https://api.stepfun.com/v1"),
        ("step-4-flash", "https://api.stepfun.ai/v1"),
        ("deepseek-v4-pro", "https://qianfan.baidubce.com/v2"),
        (
            "astron-code-latest",
            "https://maas-coding-api.cn-huabei-1.xf-yun.com/v1",
        ),
        ("glm-5.3", "https://open.bigmodel.cn/api/v1"),
        ("glm-5.3", "https://api.z.ai/api/v1"),
    ] {
        assert!(
            codex_native_gateway_rejects_web_search(&cfg(model, host)),
            "{host} should be blacklisted"
        );
    }

    // Blacklisted by MODEL brand even on an aggregator host (SiliconFlow
    // fronting a reject vendor's model) → disable.
    for (model, host) in [
        ("MiniMax-M3", "https://api.siliconflow.cn/v1"),
        ("MiniMaxAI/MiniMax-M3", "https://api.siliconflow.cn/v1"),
        ("mimo-v2.5-pro", "https://some-aggregator.example/v1"),
        ("zai-org/glm-5.3", "https://some-aggregator.example/v1"),
        (
            "qwen/qwen3-coder-plus",
            "https://some-aggregator.example/v1",
        ),
    ] {
        assert!(
            codex_native_gateway_rejects_web_search(&cfg(model, host)),
            "{model} @ {host} should be blacklisted by model brand"
        );
    }

    // Qwen3-Coder is blacklisted by model, not by DashScope host. This keeps
    // general Qwen models that support built-in web_search on the same host
    // enabled while protecting the native qwen3-coder-plus preset.
    assert!(codex_native_gateway_rejects_web_search(&cfg(
        "qwen3-coder-plus",
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
    )));
    assert!(!codex_native_gateway_rejects_web_search(&cfg(
        "qwen3.7-plus",
        "https://dashscope.aliyuncs.com/compatible-mode/v1",
    )));

    // NOT blacklisted → keep Codex default (relays/GPT, DouBao, general Qwen,
    // and any unknown provider incl. an aggregator serving a non-reject model).
    for (model, host) in [
        ("gpt-5.5", "https://www.packyapi.com/v1"),
        ("gpt-5-codex", "https://aihubmix.com/v1"),
        (
            "doubao-seed-2-1-pro-260628",
            "https://ark.cn-beijing.volces.com/api/v3",
        ),
        ("Pro/moonshotai/Kimi-K2.6", "https://api.siliconflow.cn/v1"),
        // Host-label matching: `z.ai` / `bigmodel.cn` must not swallow
        // unrelated domains that merely contain them as a substring.
        ("gpt-5.5", "https://api.xyz.ai/v1"),
        ("gpt-5.5", "https://viz.ai/v1"),
        ("gpt-5.5", "https://notbigmodel.cn/v1"),
        ("gpt-5.5", "https://z.ai.example.com/v1"),
        ("gpt-5.5", "https://api.stepfun.com.example.com/v1"),
    ] {
        assert!(
            !codex_native_gateway_rejects_web_search(&cfg(model, host)),
            "{model} @ {host} should NOT be blacklisted"
        );
    }
}

#[test]
fn url_host_matcher_uses_label_boundaries() {
    let hosts = &["z.ai", "bigmodel.cn"];
    for url in [
        "https://api.z.ai/api/v1",
        "https://open.bigmodel.cn/api/v1",
        "https://Open.BigModel.cn/api/coding/paas/v4",
        "https://user:pw@api.z.ai:8443/api/v1?x=1#f",
        "z.ai",
        "api.z.ai.",
    ] {
        assert!(codex_url_host_matches_any(url, hosts), "{url}");
    }
    for url in [
        "https://api.xyz.ai/v1",
        "https://viz.ai/v1",
        "https://z.ai.example.com/v1",
        "https://notbigmodel.cn/v1",
        "https://example.com/z.ai/v1",
        "https://example.com/?next=https://api.z.ai",
        "",
    ] {
        assert!(!codex_url_host_matches_any(url, hosts), "{url}");
    }
    assert_eq!(codex_url_host("https://[::1]:8080/v1"), "::1");
    assert_eq!(codex_url_host("HTTP://Example.COM:80"), "example.com");
}
