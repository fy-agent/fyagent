#![cfg(test)]
use super::*;

#[test]
fn test_deepseek_official_strips_both_effort_fields() {
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "thinking": { "type": "disabled" },
        "output_config": { "effort": "max" },
        "reasoning_effort": "high",
        "max_tokens": 100000
    });

    let changed =
        normalize_deepseek_thinking_disabled_strip_effort(&mut body, &deepseek_official_provider());

    assert!(changed);
    assert_eq!(body["thinking"]["type"], "disabled");
    assert!(body.get("output_config").is_none());
    assert!(body.get("reasoning_effort").is_none());
}

#[test]
fn test_deepseek_official_no_effort_no_change() {
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "thinking": { "type": "disabled" },
        "max_tokens": 100000
    });
    let original = body.clone();

    let changed =
        normalize_deepseek_thinking_disabled_strip_effort(&mut body, &deepseek_official_provider());

    assert!(!changed);
    assert_eq!(body, original);
}

#[test]
fn test_deepseek_official_preserves_output_config_other_fields() {
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "thinking": { "type": "disabled" },
        "output_config": { "effort": "max", "temperature": 0.5 },
        "max_tokens": 100000
    });

    let changed =
        normalize_deepseek_thinking_disabled_strip_effort(&mut body, &deepseek_official_provider());

    assert!(changed);
    assert_eq!(body["output_config"]["temperature"], 0.5);
    assert!(body["output_config"].get("effort").is_none());
}

#[test]
fn test_deepseek_official_non_disabled_not_modified() {
    let cases = vec![
        (
            "enabled",
            json!({ "type": "enabled", "budget_tokens": 16000 }),
        ),
        ("adaptive", json!({ "type": "adaptive" })),
    ];

    for (label, thinking_value) in cases {
        let mut body = json!({
            "model": "deepseek-v4-pro",
            "thinking": thinking_value,
            "output_config": { "effort": "max" },
            "max_tokens": 100000
        });
        let original = body.clone();

        let changed = normalize_deepseek_thinking_disabled_strip_effort(
            &mut body,
            &deepseek_official_provider(),
        );

        assert!(!changed, "should not modify thinking.type={label}");
        assert_eq!(body, original);
    }

    // missing thinking field entirely
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "output_config": { "effort": "max" },
        "max_tokens": 100000
    });
    let original = body.clone();
    assert!(!normalize_deepseek_thinking_disabled_strip_effort(
        &mut body,
        &deepseek_official_provider()
    ));
    assert_eq!(body, original);
}

#[test]
fn test_deepseek_official_url_with_trailing_slash() {
    let provider = create_provider(json!({
        "env": {
            "ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic/",
            "ANTHROPIC_API_KEY": "test-key"
        }
    }));
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "thinking": { "type": "disabled" },
        "output_config": { "effort": "max" },
        "max_tokens": 100000
    });

    let changed = normalize_deepseek_thinking_disabled_strip_effort(&mut body, &provider);

    assert!(changed);
    assert!(body.get("output_config").is_none());
}

#[test]
fn test_deepseek_official_detected_via_base_url_fallback() {
    let provider = create_provider(json!({
        "base_url": "https://api.deepseek.com/anthropic",
        "ANTHROPIC_API_KEY": "test-key"
    }));
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "thinking": { "type": "disabled" },
        "reasoning_effort": "high",
        "max_tokens": 100000
    });

    let changed = normalize_deepseek_thinking_disabled_strip_effort(&mut body, &provider);

    assert!(changed);
    assert!(body.get("reasoning_effort").is_none());
}

#[test]
fn test_non_deepseek_endpoint_not_modified() {
    let providers = vec![
        create_provider(json!({
            "env": { "ANTHROPIC_BASE_URL": "https://other-api.com/anthropic", "ANTHROPIC_API_KEY": "test-key" }
        })),
        create_provider(json!({
            "env": { "ANTHROPIC_BASE_URL": "https://api.anthropic.com", "ANTHROPIC_API_KEY": "test-key" }
        })),
    ];

    for provider in providers {
        let mut body = json!({
            "model": "deepseek-v4-pro",
            "thinking": { "type": "disabled" },
            "output_config": { "effort": "max" },
            "max_tokens": 100000
        });
        let original = body.clone();

        let changed = normalize_deepseek_thinking_disabled_strip_effort(&mut body, &provider);

        assert!(
            !changed,
            "should not modify for {}",
            provider.settings_config["env"]["ANTHROPIC_BASE_URL"]
        );
        assert_eq!(body, original);
    }
}

#[test]
fn test_normalize_messages_pipeline_strips_effort_for_deepseek() {
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "thinking": { "type": "disabled" },
        "output_config": { "effort": "max" },
        "max_tokens": 100000,
        "messages": [{ "role": "user", "content": "hello" }]
    });

    let changed = normalize_anthropic_messages_for_provider(
        &mut body,
        &deepseek_official_provider(),
        "anthropic",
    );

    assert!(changed);
    assert_eq!(body["thinking"]["type"], "disabled");
    assert!(body.get("output_config").is_none());
}
