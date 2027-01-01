#![cfg(test)]
use super::*;

#[test]
fn test_deepseek_reasoning_content_round_trips_for_tool_calls() {
    let upstream_response = json!({
        "id": "chatcmpl-deepseek",
        "object": "chat.completion",
        "created": 1234567890,
        "model": "deepseek-v4-flash",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "reasoning_content": "Need the current date before calling weather.",
                "content": "Let me check the date first.",
                "tool_calls": [{
                    "id": "call_date",
                    "type": "function",
                    "function": {"name": "get_date", "arguments": "{}"}
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
    });

    let anthropic_response = openai_to_anthropic(upstream_response).unwrap();
    assert_eq!(anthropic_response["content"][0]["type"], "thinking");
    assert_eq!(
        anthropic_response["content"][0]["thinking"],
        "Need the current date before calling weather."
    );
    assert_eq!(anthropic_response["content"][1]["type"], "text");
    assert_eq!(anthropic_response["content"][2]["type"], "tool_use");
    assert_eq!(anthropic_response["content"][2]["id"], "call_date");

    let follow_up_request = json!({
        "model": "deepseek-v4-flash",
        "max_tokens": 1024,
        "messages": [{
            "role": "assistant",
            "content": anthropic_response["content"].clone()
        }]
    });
    let replayed = anthropic_to_openai_with_reasoning_content(follow_up_request, true).unwrap();
    let msg = &replayed["messages"][0];

    assert_eq!(
        msg["reasoning_content"],
        "Need the current date before calling weather."
    );
    assert_eq!(msg["tool_calls"][0]["id"], "call_date");
    assert_eq!(msg["tool_calls"][0]["function"]["name"], "get_date");
}

#[test]
fn test_model_passthrough() {
    // 格式转换层只做结构转换，模型映射由上游 proxy::model_mapper 处理
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["model"], "gpt-4o");
}

#[test]
fn test_anthropic_to_openai_does_not_inject_prompt_cache_key() {
    let input = json!({
        "model": "claude-3-opus",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert!(result.get("prompt_cache_key").is_none());
}

#[test]
fn test_anthropic_to_openai_strips_all_cache_control() {
    let input = json!({
        "model": "claude-3-opus",
        "max_tokens": 1024,
        "system": [
            {"type": "text", "text": "System prompt", "cache_control": {"type": "ephemeral"}}
        ],
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": "Hello", "cache_control": {"type": "ephemeral", "ttl": "5m"}}
            ]
        }],
        "tools": [{
            "name": "get_weather",
            "description": "Get weather",
            "input_schema": {"type": "object"},
            "cache_control": {"type": "ephemeral"}
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    // System message: no cache_control
    assert!(result["messages"][0].get("cache_control").is_none());
    // User message: content simplified to string (no cache_control → flat string)
    assert_eq!(result["messages"][1]["content"], "Hello");
    // Tool: no cache_control
    assert!(result["tools"][0].get("cache_control").is_none());
}

/// 精确复现 Issue #3805 报告的 400 错误场景:
/// GLM/Qwen 等严格校验模型拒绝 cache_control 和 content 数组格式
#[test]
fn test_regression_gh3805_no_cache_control_leak_to_openai() {
    let input = json!({
        "model": "glm-5.1",
        "max_tokens": 1024,
        "system": [
            {"type": "text", "text": "You are helpful.", "cache_control": {"type": "ephemeral"}}
        ],
        "messages": [
            {"role": "user", "content": [
                {"type": "text", "text": "Hello", "cache_control": {"type": "ephemeral"}}
            ]}
        ],
        "tools": [{
            "name": "search",
            "description": "Search the web",
            "input_schema": {"type": "object"},
            "cache_control": {"type": "ephemeral"}
        }]
    });

    let result = anthropic_to_openai(input).unwrap();

    // 验证: messages 中不存在 cache_control
    for (i, msg) in result["messages"].as_array().unwrap().iter().enumerate() {
        assert!(
            msg.get("cache_control").is_none(),
            "messages[{i}] must not have cache_control"
        );
    }

    // 验证: content 中没有 cache_control
    for (i, msg) in result["messages"].as_array().unwrap().iter().enumerate() {
        if let Some(content) = msg.get("content") {
            assert!(
                !content.is_array()
                    || content
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|part| part.get("cache_control").is_none()),
                "messages[{i}] content parts must not have cache_control"
            );
        }
    }

    // 验证: system content 为纯字符串格式（不是数组）
    let sys_msg = &result["messages"][0];
    assert_eq!(sys_msg["role"], "system");
    assert!(
        sys_msg["content"].is_string(),
        "system content must be string, got: {}",
        sys_msg["content"]
    );

    // 验证: user content 为纯字符串格式（不是数组）
    let user_msg = &result["messages"][1];
    assert_eq!(user_msg["role"], "user");
    assert!(
        user_msg["content"].is_string(),
        "user content must be string, got: {}",
        user_msg["content"]
    );

    // 验证: tools 中不存在 cache_control
    if let Some(tools) = result["tools"].as_array() {
        for (i, tool) in tools.iter().enumerate() {
            assert!(
                tool.get("cache_control").is_none(),
                "tools[{i}] must not have cache_control"
            );
        }
    }
}

#[test]
fn test_openai_to_anthropic_with_cache_tokens() {
    let input = json!({
        "id": "chatcmpl-123",
        "model": "gpt-4",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "Hello!"},
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 100,
            "completion_tokens": 50,
            "prompt_tokens_details": {
                "cached_tokens": 80
            }
        }
    });

    let result = openai_to_anthropic(input).unwrap();
    // prompt_tokens(100) 含 cached(80)，转换后 input 应为 fresh = 100 - 80 = 20
    assert_eq!(result["usage"]["input_tokens"], 20);
    assert_eq!(result["usage"]["output_tokens"], 50);
    assert_eq!(result["usage"]["cache_read_input_tokens"], 80);
}

#[test]
fn test_openai_to_anthropic_with_direct_cache_fields() {
    let input = json!({
        "id": "chatcmpl-123",
        "model": "gpt-4",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "Hello!"},
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 100,
            "completion_tokens": 50,
            "cache_read_input_tokens": 60,
            "cache_creation_input_tokens": 20
        }
    });

    let result = openai_to_anthropic(input).unwrap();
    // cache_read(60)+cache_creation(20) 均从 prompt(100) 扣除，fresh = 100 - 60 - 20 = 20
    // 守恒：input(20) + cache_read(60) + cache_creation(20) == prompt(100)
    assert_eq!(result["usage"]["input_tokens"], 20);
    assert_eq!(result["usage"]["cache_read_input_tokens"], 60);
    assert_eq!(result["usage"]["cache_creation_input_tokens"], 20);
}

#[test]
fn test_openai_to_anthropic_clamps_input_when_cache_exceeds_prompt() {
    // prompt(100) < cache_read(60)+cache_creation(50)=110：saturating 钳到 0，防下溢。
    // 钉桩：阻止未来把 saturating_sub 误改成普通减法(debug panic / release wrap)。
    let input = json!({
        "id": "chatcmpl-uf",
        "model": "gpt-4",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "x"},
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 100,
            "completion_tokens": 10,
            "cache_read_input_tokens": 60,
            "cache_creation_input_tokens": 50
        }
    });
    let result = openai_to_anthropic(input).unwrap();
    assert_eq!(result["usage"]["input_tokens"], 0);
    assert_eq!(result["usage"]["cache_read_input_tokens"], 60);
    assert_eq!(result["usage"]["cache_creation_input_tokens"], 50);
}

#[test]
fn test_openai_to_anthropic_finish_reason_content_filter_maps_end_turn() {
    let input = json!({
        "id": "chatcmpl-123",
        "model": "gpt-4",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "Blocked"},
            "finish_reason": "content_filter"
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 1}
    });

    let result = openai_to_anthropic(input).unwrap();
    assert_eq!(result["stop_reason"], "end_turn");
}

#[test]
fn test_openai_to_anthropic_with_legacy_function_call() {
    let input = json!({
        "id": "chatcmpl-123",
        "model": "gpt-4",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "function_call": {
                    "name": "get_weather",
                    "arguments": "{\"location\":\"Tokyo\"}"
                }
            },
            "finish_reason": "function_call"
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5}
    });

    let result = openai_to_anthropic(input).unwrap();
    assert_eq!(result["content"][0]["type"], "tool_use");
    assert_eq!(result["content"][0]["name"], "get_weather");
    assert_eq!(result["content"][0]["input"]["location"], "Tokyo");
    assert_eq!(result["stop_reason"], "tool_use");
}

#[test]
fn test_openai_to_anthropic_with_content_parts_and_refusal() {
    let input = json!({
        "id": "chatcmpl-123",
        "model": "gpt-4",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": [
                    {"type": "text", "text": "Hello"},
                    {"type": "refusal", "refusal": "I can't do that"}
                ]
            },
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5}
    });

    let result = openai_to_anthropic(input).unwrap();
    assert_eq!(result["content"][0]["type"], "text");
    assert_eq!(result["content"][0]["text"], "Hello");
    assert_eq!(result["content"][1]["type"], "text");
    assert_eq!(result["content"][1]["text"], "I can't do that");
}

#[test]
fn test_is_openai_o_series() {
    assert!(is_openai_o_series("o1"));
    assert!(is_openai_o_series("o1-preview"));
    assert!(is_openai_o_series("o1-mini"));
    assert!(is_openai_o_series("o3"));
    assert!(is_openai_o_series("o3-mini"));
    assert!(is_openai_o_series("o4-mini"));
    assert!(!is_openai_o_series("gpt-4o"));
    assert!(!is_openai_o_series("openai-gpt"));
    assert!(!is_openai_o_series("o"));
    assert!(!is_openai_o_series(""));
}

#[test]
fn test_supports_reasoning_effort() {
    assert!(supports_reasoning_effort("o1"));
    assert!(supports_reasoning_effort("o3-mini"));
    assert!(supports_reasoning_effort("gpt-5"));
    assert!(supports_reasoning_effort("gpt-5.4"));
    assert!(supports_reasoning_effort("gpt-5-codex"));
    assert!(supports_reasoning_effort("grok-4.5"));
    assert!(supports_reasoning_effort("grok-4.6"));
    assert!(supports_reasoning_effort("grok-4.6-build"));
    assert!(supports_reasoning_effort("grok-build-0.1"));
    // The rule covers the whole grok-4.x (x >= 5) family, so future
    // releases need no whitelist update.
    assert!(supports_reasoning_effort("grok-4.7"));
    assert!(supports_reasoning_effort("grok-4.7-build"));
    assert!(supports_reasoning_effort("grok-4.10"));
    assert!(supports_reasoning_effort("grok-4.10-build"));
    assert!(supports_reasoning_effort("GROK-4.10-BUILD"));
    assert!(!supports_reasoning_effort("grok-4."));
    assert!(!supports_reasoning_effort("grok-4.build"));
    assert!(!supports_reasoning_effort("grok-4.4"));
    assert!(!supports_reasoning_effort("gpt-4o"));
    assert!(!supports_reasoning_effort("claude-sonnet-4-6"));
    assert!(!supports_reasoning_effort("grok-4"));
}

// ── resolve_reasoning_effort unit tests ──

#[test]
fn test_output_config_low_maps_to_reasoning_effort_low() {
    let body = json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "low"}});
    assert_eq!(resolve_reasoning_effort(&body), Some("low"));
}

#[test]
fn test_output_config_medium_maps_to_reasoning_effort_medium() {
    let body = json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "medium"}});
    assert_eq!(resolve_reasoning_effort(&body), Some("medium"));
}

#[test]
fn test_output_config_high_maps_to_reasoning_effort_high() {
    let body = json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "high"}});
    assert_eq!(resolve_reasoning_effort(&body), Some("high"));
}

#[test]
fn test_output_config_max_preserved_for_supported_models() {
    for model in [
        "gpt-5.6",
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
        "gpt-6-astra",
        "gpt-6-sol",
        "gpt-6-luna",
    ] {
        let body = json!({
            "model": model,
            "thinking": {"type": "adaptive"},
            "output_config": {"effort": "max"}
        });
        assert_eq!(
            resolve_reasoning_effort(&body),
            Some("max"),
            "model {model}"
        );
    }
}

#[test]
fn test_output_config_max_falls_back_to_xhigh_for_older_model() {
    let body = json!({
        "model": "gpt-5.4",
        "thinking": {"type": "adaptive"},
        "output_config": {"effort": "max"}
    });
    assert_eq!(resolve_reasoning_effort(&body), Some("xhigh"));
}

#[test]
fn test_output_config_xhigh_maps_verbatim() {
    // Claude Code's `/effort xhigh` sends output_config.effort="xhigh"
    let body = json!({"thinking": {"type": "adaptive"}, "output_config": {"effort": "xhigh"}});
    assert_eq!(resolve_reasoning_effort(&body), Some("xhigh"));
}

#[test]
fn test_output_config_takes_priority_over_thinking() {
    // Even with thinking.adaptive present, explicit effort wins
    let body = json!({
        "output_config": {"effort": "low"},
        "thinking": {"type": "adaptive"}
    });
    assert_eq!(resolve_reasoning_effort(&body), Some("low"));
}

#[test]
fn test_output_config_without_thinking_clamps_to_low() {
    // Claude Code with thinking turned off omits `thinking` but still sends
    // `effort: "high"`; the upstream must not reason at full strength.
    for effort in ["low", "medium", "high", "xhigh", "max"] {
        let body = json!({"model": "gpt-6-sol", "output_config": {"effort": effort}});
        assert_eq!(resolve_reasoning_effort(&body), Some("low"), "{effort}");
    }
}

#[test]
fn test_output_config_with_thinking_disabled_clamps_to_low() {
    // Workflow subagents send `thinking: disabled` alongside an effort.
    let body = json!({
        "model": "gpt-6-sol",
        "thinking": {"type": "disabled"},
        "output_config": {"effort": "max"}
    });
    assert_eq!(resolve_reasoning_effort(&body), Some("low"));
}

#[test]
fn test_pro_models_never_receive_unsupported_low_effort() {
    // gpt-5.x-pro only accepts medium/high/xhigh.
    for model in [
        "gpt-5.2-pro",
        "gpt-5.4-pro",
        "gpt-5.4-pro-2026-03-05",
        "gpt-5.5-pro",
    ] {
        let thinking_off = json!({"model": model, "output_config": {"effort": "high"}});
        assert_eq!(
            resolve_reasoning_effort(&thinking_off),
            Some("medium"),
            "{model}"
        );
        let explicit_low = json!({
            "model": model,
            "thinking": {"type": "adaptive"},
            "output_config": {"effort": "low"}
        });
        assert_eq!(
            resolve_reasoning_effort(&explicit_low),
            Some("medium"),
            "{model}"
        );
        let small_budget = json!({
            "model": model,
            "thinking": {"type": "enabled", "budget_tokens": 1024}
        });
        assert_eq!(
            resolve_reasoning_effort(&small_budget),
            Some("medium"),
            "{model}"
        );
        let explicit_xhigh = json!({
            "model": model,
            "thinking": {"type": "adaptive"},
            "output_config": {"effort": "xhigh"}
        });
        assert_eq!(
            resolve_reasoning_effort(&explicit_xhigh),
            Some("xhigh"),
            "{model}"
        );
    }
}

#[test]
fn test_gpt_5_pro_only_receives_high_effort() {
    for effort in ["low", "medium", "high", "xhigh", "max"] {
        let body = json!({
            "model": "gpt-5-pro",
            "thinking": {"type": "adaptive"},
            "output_config": {"effort": effort}
        });
        assert_eq!(resolve_reasoning_effort(&body), Some("high"), "{effort}");
    }
    let thinking_off = json!({"model": "gpt-5-pro", "output_config": {"effort": "high"}});
    assert_eq!(resolve_reasoning_effort(&thinking_off), Some("high"));
}

#[test]
fn test_o_series_pro_keeps_low_effort() {
    let body = json!({"model": "o3-pro", "output_config": {"effort": "high"}});
    assert_eq!(resolve_reasoning_effort(&body), Some("low"));
}

#[test]
fn test_default_adaptive_client_model_keeps_effort_after_mapping() {
    // Claude Code omits `thinking` for Fable when thinking is "off" (Fable
    // cannot turn it off); after mapping to GPT the effort must survive.
    for client_model in [
        "claude-fable-5-1",
        "claude-sonnet-5",
        "claude-mythos-5",
        "claude-opus-5",
        "claude-opus-5-5",
    ] {
        let mut body = json!({"model": "gpt-6-sol", "output_config": {"effort": "high"}});
        make_default_adaptive_thinking_explicit(&mut body, Some(client_model));
        assert_eq!(body["thinking"]["type"], "adaptive", "{client_model}");
        assert_eq!(
            resolve_reasoning_effort(&body),
            Some("high"),
            "{client_model}"
        );
    }
}

#[test]
fn test_default_adaptive_helper_leaves_other_requests_alone() {
    // Opus 4.8 does not think by default: omission still means off.
    let mut omitted = json!({"model": "gpt-6-sol", "output_config": {"effort": "high"}});
    make_default_adaptive_thinking_explicit(&mut omitted, Some("claude-opus-4-8"));
    assert!(omitted.get("thinking").is_none());
    assert_eq!(resolve_reasoning_effort(&omitted), Some("low"));

    // An explicit `disabled` (Claude Code's Sonnet 5 "off") is kept.
    let mut disabled = json!({
        "model": "gpt-6-sol",
        "thinking": {"type": "disabled"},
        "output_config": {"effort": "high"}
    });
    make_default_adaptive_thinking_explicit(&mut disabled, Some("claude-sonnet-5"));
    assert_eq!(disabled["thinking"]["type"], "disabled");

    let mut unknown_client = json!({"model": "gpt-6-sol"});
    make_default_adaptive_thinking_explicit(&mut unknown_client, None);
    assert!(unknown_client.get("thinking").is_none());

    let mut null_thinking = json!({"model": "gpt-6-sol", "thinking": null});
    make_default_adaptive_thinking_explicit(&mut null_thinking, Some("claude-fable-5-1"));
    assert_eq!(null_thinking["thinking"]["type"], "adaptive");
}

#[test]
fn test_output_config_unknown_value_no_reasoning_effort() {
    let body = json!({"output_config": {"effort": "turbo"}});
    assert_eq!(resolve_reasoning_effort(&body), None);
}

#[test]
fn test_thinking_enabled_small_budget_maps_low() {
    let body = json!({"thinking": {"type": "enabled", "budget_tokens": 1024}});
    assert_eq!(resolve_reasoning_effort(&body), Some("low"));
}

#[test]
fn test_thinking_enabled_medium_budget_maps_medium() {
    let body = json!({"thinking": {"type": "enabled", "budget_tokens": 8000}});
    assert_eq!(resolve_reasoning_effort(&body), Some("medium"));
}

#[test]
fn test_thinking_enabled_large_budget_maps_high() {
    let body = json!({"thinking": {"type": "enabled", "budget_tokens": 32000}});
    assert_eq!(resolve_reasoning_effort(&body), Some("high"));
}

#[test]
fn test_thinking_enabled_without_budget_maps_high() {
    let body = json!({"thinking": {"type": "enabled"}});
    assert_eq!(resolve_reasoning_effort(&body), Some("high"));
}

#[test]
fn test_thinking_adaptive_maps_xhigh() {
    let body = json!({"thinking": {"type": "adaptive"}});
    assert_eq!(resolve_reasoning_effort(&body), Some("xhigh"));
}

#[test]
fn test_thinking_disabled_no_reasoning_effort() {
    let body = json!({"thinking": {"type": "disabled"}});
    assert_eq!(resolve_reasoning_effort(&body), None);
}

#[test]
fn test_no_thinking_field_no_reasoning_effort() {
    let body = json!({"messages": [{"role": "user", "content": "Hello"}]});
    assert_eq!(resolve_reasoning_effort(&body), None);
}

// ── Integration: anthropic_to_openai with resolve_reasoning_effort ──

#[test]
fn test_non_reasoning_model_no_reasoning_effort() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "thinking": {"type": "enabled", "budget_tokens": 2048},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert!(result.get("reasoning_effort").is_none());
}

#[test]
fn test_reasoning_model_with_output_config_effort() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "thinking": {"type": "adaptive"},
        "output_config": {"effort": "medium"},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["reasoning_effort"], "medium");
}

#[test]
fn test_reasoning_model_with_output_config_max() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "thinking": {"type": "adaptive"},
        "output_config": {"effort": "max"},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["reasoning_effort"], "xhigh");
}

#[test]
fn test_reasoning_model_thinking_enabled_small_budget() {
    let input = json!({
        "model": "o3",
        "max_tokens": 1024,
        "thinking": {"type": "enabled", "budget_tokens": 2048},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["reasoning_effort"], "low");
}

#[test]
fn test_reasoning_model_thinking_adaptive() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "thinking": {"type": "adaptive"},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["reasoning_effort"], "xhigh");
}

#[test]
fn test_reasoning_model_no_thinking_no_effort() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert!(result.get("reasoning_effort").is_none());
}

#[test]
fn test_anthropic_to_openai_o_series_max_completion_tokens() {
    for model in &["o1", "o3-mini", "o4-mini"] {
        let input = json!({
            "model": model,
            "max_tokens": 4096,
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_openai(input).unwrap();
        assert!(
            result.get("max_tokens").is_none(),
            "{model} should not have max_tokens"
        );
        assert_eq!(
            result["max_completion_tokens"], 4096,
            "{model} should use max_completion_tokens"
        );
    }
}

#[test]
fn test_anthropic_to_openai_non_o_series_keeps_max_tokens() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["max_tokens"], 1024);
    assert!(result.get("max_completion_tokens").is_none());
}

#[test]
fn tool_choice_string_any_maps_to_required() {
    assert_eq!(run_tool_choice(json!("any")), json!("required"));
}

#[test]
fn tool_choice_string_auto_and_none_pass_through() {
    assert_eq!(run_tool_choice(json!("auto")), json!("auto"));
    assert_eq!(run_tool_choice(json!("none")), json!("none"));
}

#[test]
fn tool_choice_object_any_maps_to_required() {
    assert_eq!(run_tool_choice(json!({"type": "any"})), json!("required"));
}

#[test]
fn tool_choice_object_auto_and_none_collapse_to_string() {
    assert_eq!(run_tool_choice(json!({"type": "auto"})), json!("auto"));
    assert_eq!(run_tool_choice(json!({"type": "none"})), json!("none"));
}

#[test]
fn tool_choice_forced_tool_maps_to_nested_function_selector() {
    // Anthropic {"type":"tool","name":"X"} must become OpenAI Chat
    // {"type":"function","function":{"name":"X"}} — the *nested* form, not
    // the flat Responses-API form.
    assert_eq!(
        run_tool_choice(json!({"type": "tool", "name": "search"})),
        json!({"type": "function", "function": {"name": "search"}}),
    );
}
