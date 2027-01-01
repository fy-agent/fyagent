#![cfg(test)]
use super::suggested_claude_desktop_routes;
use crate::provider::{Provider, ProviderMeta};
use serde_json::json;

fn make_provider(env: serde_json::Value, provider_type: Option<&str>) -> Provider {
    let mut p = Provider::with_id(
        "test-claude".to_string(),
        "Test".to_string(),
        json!({ "env": env }),
        None,
    );
    if let Some(pt) = provider_type {
        p.meta = Some(ProviderMeta {
            provider_type: Some(pt.to_string()),
            ..ProviderMeta::default()
        });
    }
    p
}

#[test]
fn route_strips_1m_suffix_and_sets_supports_1m() {
    let p = make_provider(
        json!({
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-4-5-20250929[1M]",
        }),
        None,
    );
    let routes = suggested_claude_desktop_routes(&p).expect("routes built");
    let r = routes.get("claude-sonnet-5").expect("sonnet route present");
    assert_eq!(r.model, "claude-sonnet-4-5-20250929");
    assert!(
        !r.model.to_ascii_lowercase().contains("[1m]"),
        "model must not contain [1m] suffix"
    );
    assert_eq!(r.label_override, None);
    assert_eq!(r.supports_1m, Some(true));
}

#[test]
fn route_preserves_model_without_suffix() {
    let p = make_provider(
        json!({
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "kimi-k2",
        }),
        None,
    );
    let routes = suggested_claude_desktop_routes(&p).expect("routes built");
    let r = routes.get("claude-sonnet-5").expect("sonnet route present");
    assert_eq!(r.model, "kimi-k2");
    assert_eq!(r.label_override.as_deref(), Some("kimi-k2"));
    // 默认 provider_type 缺省 → supports_1m_default = true
    assert_eq!(r.supports_1m, Some(true));
}

#[test]
fn route_uses_claude_code_model_name_as_label_override() {
    let p = make_provider(
        json!({
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "kimi-k2",
            "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME": "Kimi K2",
        }),
        None,
    );
    let routes = suggested_claude_desktop_routes(&p).expect("routes built");
    let r = routes.get("claude-sonnet-5").expect("sonnet route present");
    assert_eq!(r.model, "kimi-k2");
    assert_eq!(r.label_override.as_deref(), Some("Kimi K2"));
}

#[test]
fn route_1m_suffix_overrides_provider_type_default() {
    // github_copilot 默认 supports_1m_default = false，但 [1M] 后缀应强制 true
    let p = make_provider(
        json!({
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "gpt-5-codex[1M]",
        }),
        Some("github_copilot"),
    );
    let routes = suggested_claude_desktop_routes(&p).expect("routes built");
    let r = routes.get("claude-sonnet-5").expect("sonnet route present");
    assert_eq!(r.model, "gpt-5-codex");
    assert_eq!(r.label_override.as_deref(), Some("gpt-5-codex"));
    assert_eq!(r.supports_1m, Some(true));
}

#[test]
fn route_github_copilot_without_suffix_keeps_false() {
    let p = make_provider(
        json!({
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "gpt-5-codex",
        }),
        Some("github_copilot"),
    );
    let routes = suggested_claude_desktop_routes(&p).expect("routes built");
    let r = routes.get("claude-sonnet-5").expect("sonnet route present");
    assert_eq!(r.model, "gpt-5-codex");
    assert_eq!(r.label_override.as_deref(), Some("gpt-5-codex"));
    assert_eq!(r.supports_1m, Some(false));
}

#[test]
fn same_upstream_across_three_aliases_merges_to_one_route() {
    let p = make_provider(
        json!({
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "MiniMax-M2",
            "ANTHROPIC_DEFAULT_OPUS_MODEL": "MiniMax-M2",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "MiniMax-M2",
        }),
        None,
    );
    let routes = suggested_claude_desktop_routes(&p).expect("routes built");
    assert_eq!(routes.len(), 1, "three aliases → one merged route");
    let r = routes.get("claude-sonnet-5").expect("merged route present");
    assert_eq!(r.model, "MiniMax-M2");
    assert_eq!(r.label_override.as_deref(), Some("MiniMax-M2"));
}

#[test]
fn same_upstream_with_partial_1m_marker_takes_or_aggregation() {
    // sonnet 带 [1M]，opus/haiku 不带 → 合并后 supports_1m == Some(true)
    let p = make_provider(
        json!({
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "MiniMax-M2[1M]",
            "ANTHROPIC_DEFAULT_OPUS_MODEL": "MiniMax-M2",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "MiniMax-M2",
        }),
        None,
    );
    let routes = suggested_claude_desktop_routes(&p).expect("routes built");
    assert_eq!(routes.len(), 1);
    let r = routes.get("claude-sonnet-5").expect("merged route present");
    assert_eq!(r.supports_1m, Some(true));
}

#[test]
fn different_upstream_models_produce_separate_routes() {
    let p = make_provider(
        json!({
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "GLM-4.6",
            "ANTHROPIC_DEFAULT_OPUS_MODEL": "GLM-4-Air",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "GLM-4-Flash",
        }),
        None,
    );
    let routes = suggested_claude_desktop_routes(&p).expect("routes built");
    assert_eq!(routes.len(), 3);
    assert_eq!(routes.get("claude-sonnet-5").unwrap().model, "GLM-4.6");
    assert_eq!(routes.get("claude-opus-5").unwrap().model, "GLM-4-Air");
    assert_eq!(routes.get("claude-haiku-4-5").unwrap().model, "GLM-4-Flash");
    assert_eq!(
        routes
            .get("claude-sonnet-5")
            .unwrap()
            .label_override
            .as_deref(),
        Some("GLM-4.6")
    );
}

#[test]
fn anthropic_model_fallback_only_triggers_when_empty() {
    // 三个 default env_key 都不填，仅 ANTHROPIC_MODEL
    let p = make_provider(
        json!({
            "ANTHROPIC_MODEL": "kimi-k2",
        }),
        None,
    );
    let routes = suggested_claude_desktop_routes(&p).expect("routes built");
    assert_eq!(routes.len(), 1);
    let r = routes
        .get("claude-sonnet-5")
        .expect("fallback route present");
    assert_eq!(r.model, "kimi-k2");
    assert_eq!(r.label_override.as_deref(), Some("kimi-k2"));
}

#[test]
fn existing_claude_prefix_not_duplicated() {
    let p = make_provider(
        json!({
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-4-5-20250929",
        }),
        None,
    );
    let routes = suggested_claude_desktop_routes(&p).expect("routes built");
    assert!(routes.contains_key("claude-sonnet-5"));
    assert!(!routes.contains_key("claude-claude-sonnet-4-5-20250929"));
    assert_eq!(
        routes.get("claude-sonnet-5").expect("route").label_override,
        None
    );
}
