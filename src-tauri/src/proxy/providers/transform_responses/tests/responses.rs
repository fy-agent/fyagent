#![cfg(test)]
use super::*;

#[test]
fn test_responses_to_anthropic_pairs_calls_when_sources_are_unavailable() {
    let input = json!({
        "id": "resp_multi_search_without_sources",
        "status": "completed",
        "model": "gpt-5.6",
        "output": [
            {
                "type": "web_search_call",
                "id": "ws_first",
                "status": "completed",
                "action": {"type": "search", "query": "first query"}
            },
            {
                "type": "web_search_call",
                "id": "ws_second",
                "status": "completed",
                "action": {"type": "search", "query": "second query"}
            },
            {
                "type": "message",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": "Combined answer.",
                    "annotations": [{
                        "type": "url_citation",
                        "url": "https://example.com/result",
                        "title": "Combined result"
                    }]
                }]
            }
        ]
    });

    let result = responses_to_anthropic(input).unwrap();
    let content = result["content"].as_array().unwrap();
    assert_eq!(content[1]["type"], "web_search_tool_result");
    assert_eq!(content[1]["tool_use_id"], "ws_first");
    assert_eq!(content[1]["content"], json!([]));
    assert_eq!(content[3]["type"], "web_search_tool_result");
    assert_eq!(content[3]["tool_use_id"], "ws_second");
    assert_eq!(
        content[3]["content"][0]["url"],
        "https://example.com/result"
    );
}

#[test]
fn test_responses_to_anthropic_with_function_call() {
    let input = json!({
        "id": "resp_123",
        "object": "response",
        "status": "completed",
        "model": "gpt-4o",
        "output": [{
            "type": "function_call",
            "id": "fc_123",
            "call_id": "call_123",
            "name": "get_weather",
            "arguments": "{\"location\": \"Tokyo\"}",
            "status": "completed"
        }],
        "usage": {"input_tokens": 10, "output_tokens": 15}
    });

    let result = responses_to_anthropic(input).unwrap();
    assert_eq!(result["content"][0]["type"], "tool_use");
    assert_eq!(result["content"][0]["id"], "call_123");
    assert_eq!(result["content"][0]["name"], "get_weather");
    assert_eq!(result["content"][0]["input"]["location"], "Tokyo");
    assert_eq!(result["stop_reason"], "tool_use");
}

#[test]
fn test_completed_function_call_empty_arguments_normalizes_to_object() {
    let input = json!({
        "id": "resp_empty_args",
        "status": "completed",
        "model": "gpt-5.6",
        "output": [{
            "type": "function_call",
            "call_id": "call_1",
            "name": "ping",
            "arguments": ""
        }],
        "usage": {"input_tokens": 10, "output_tokens": 2}
    });
    let result = responses_to_anthropic(input).unwrap();
    assert_eq!(result["content"][0]["input"], json!({}));
}

#[test]
fn test_incomplete_function_call_invalid_arguments_uses_empty_object() {
    let input = json!({
        "id": "resp_partial_args",
        "status": "incomplete",
        "incomplete_details": {"reason": "max_output_tokens"},
        "model": "gpt-5.6",
        "output": [{
            "type": "function_call",
            "call_id": "call_1",
            "name": "dangerous_tool",
            "arguments": "{\"path\":"
        }],
        "usage": {"input_tokens": 10, "output_tokens": 2}
    });
    let result = responses_to_anthropic(input).unwrap();
    assert_eq!(result["content"][0]["type"], "tool_use");
    assert_eq!(result["content"][0]["input"], json!({}));
    assert_eq!(result["stop_reason"], "max_tokens");
}

#[test]
fn test_completed_function_call_invalid_arguments_is_error() {
    let input = json!({
        "id": "resp_bad_args",
        "status": "completed",
        "model": "gpt-5.6",
        "output": [{
            "type": "function_call",
            "call_id": "call_1",
            "name": "broken_tool",
            "arguments": "{\"path\":"
        }],
        "usage": {"input_tokens": 10, "output_tokens": 2}
    });
    assert!(matches!(
        responses_to_anthropic(input),
        Err(ProxyError::TransformError(_))
    ));
}

#[test]
fn test_responses_to_anthropic_read_drops_empty_pages() {
    let input = json!({
        "id": "resp_read",
        "object": "response",
        "status": "completed",
        "model": "gpt-5.5",
        "output": [{
            "type": "function_call",
            "id": "fc_read",
            "call_id": "call_read",
            "name": "Read",
            "arguments": "{\"file_path\":\"/tmp/demo.py\",\"limit\":2000,\"offset\":0,\"pages\":\"\"}",
            "status": "completed"
        }]
    });

    let result = responses_to_anthropic(input).unwrap();
    let tool_input = &result["content"][0]["input"];

    assert_eq!(result["content"][0]["type"], "tool_use");
    assert_eq!(result["content"][0]["name"], "Read");
    assert_eq!(tool_input["file_path"], "/tmp/demo.py");
    assert_eq!(tool_input["limit"], 2000);
    assert_eq!(tool_input["offset"], 0);
    assert!(tool_input.get("pages").is_none());
}

#[test]
fn test_responses_to_anthropic_preserves_empty_strings_for_other_tools() {
    let input = json!({
        "id": "resp_other",
        "object": "response",
        "status": "completed",
        "model": "gpt-5.5",
        "output": [{
            "type": "function_call",
            "id": "fc_other",
            "call_id": "call_other",
            "name": "search",
            "arguments": "{\"query\":\"\"}",
            "status": "completed"
        }]
    });

    let result = responses_to_anthropic(input).unwrap();

    assert_eq!(result["content"][0]["input"]["query"], "");
}

#[test]
fn test_responses_to_anthropic_with_refusal_block() {
    let input = json!({
        "id": "resp_123",
        "status": "completed",
        "model": "gpt-4o",
        "output": [{
            "type": "message",
            "content": [{"type": "refusal", "refusal": "I can't help with that."}]
        }],
        "usage": {"input_tokens": 10, "output_tokens": 5}
    });

    let result = responses_to_anthropic(input).unwrap();
    assert_eq!(result["content"][0]["type"], "text");
    assert_eq!(result["content"][0]["text"], "I can't help with that.");
    assert_eq!(result["stop_reason"], "end_turn");
}

#[test]
fn test_responses_to_anthropic_with_reasoning() {
    let input = json!({
        "id": "resp_123",
        "object": "response",
        "status": "completed",
        "model": "gpt-4o",
        "output": [
            {
                "type": "reasoning",
                "id": "rs_123",
                "summary": [
                    {"type": "summary_text", "text": "Thinking about the problem..."}
                ]
            },
            {
                "type": "message",
                "id": "msg_123",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "The answer is 42"}]
            }
        ],
        "usage": {"input_tokens": 10, "output_tokens": 20}
    });

    let result = responses_to_anthropic(input).unwrap();
    // Should have thinking + text
    assert_eq!(result["content"][0]["type"], "thinking");
    assert_eq!(
        result["content"][0]["thinking"],
        "Thinking about the problem..."
    );
    assert_eq!(result["content"][1]["type"], "text");
    assert_eq!(result["content"][1]["text"], "The answer is 42");
}

#[test]
fn test_encrypted_reasoning_round_trips_through_anthropic_history() {
    let original = json!({
        "type": "reasoning",
        "id": "rs_123",
        "summary": [{"type": "summary_text", "text": "Need a tool."}],
        "encrypted_content": "opaque-ciphertext"
    });
    let response = json!({
        "id": "resp_123",
        "status": "completed",
        "model": "gpt-5.6",
        "output": [original.clone()],
        "usage": {"input_tokens": 10, "output_tokens": 2}
    });

    let anthropic = responses_to_anthropic(response).unwrap();
    let thinking = anthropic["content"][0].clone();
    assert_eq!(thinking["type"], "thinking");
    assert!(thinking["signature"]
        .as_str()
        .is_some_and(|value| value.starts_with("fyagent-openai-reasoning-v1:")));

    let replay = anthropic_to_responses(
        json!({
            "model": "gpt-5.6",
            "messages": [{"role": "assistant", "content": [
                thinking,
                {"type": "tool_use", "id": "call_1", "name": "lookup", "input": {}}
            ]}]
        }),
        None,
        true,
        false,
    )
    .unwrap();
    assert_eq!(replay["input"][0], original);
    assert_eq!(replay["input"][1]["type"], "function_call");
}

#[test]
fn test_replayed_legacy_envelope_omits_output_only_fields() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

    // A pre-whitelist envelope keeps the backend output item verbatim,
    // including the `status` field the official Codex backend started
    // emitting on 2026-10-03 and rejects as an unknown input parameter.
    let legacy = json!({
        "id": "rs_legacy",
        "type": "reasoning",
        "summary": [{"type": "summary_text", "text": "prior turn"}],
        "encrypted_content": "opaque",
        "status": "completed"
    });
    let signature = format!(
        "fyagent-openai-reasoning-v1:{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&legacy).unwrap())
    );
    let replay = anthropic_to_responses(
        json!({
            "model": "gpt-5.6",
            "messages": [
                {"role": "user", "content": "hi"},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "prior turn", "signature": signature},
                    {"type": "tool_use", "id": "call_9", "name": "lookup", "input": {}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "call_9", "content": "ok"}
                ]}
            ]
        }),
        None,
        true,
        false,
    )
    .unwrap();
    let reasoning_items: Vec<&Value> = replay["input"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("reasoning"))
        .collect();
    assert_eq!(reasoning_items.len(), 1);
    assert_eq!(
        reasoning_items[0],
        &json!({
            "id": "rs_legacy",
            "type": "reasoning",
            "summary": [{"type": "summary_text", "text": "prior turn"}],
            "encrypted_content": "opaque"
        })
    );
}

#[test]
fn test_reasoning_only_assistant_turn_is_not_replayed() {
    let item = json!({
        "type": "reasoning",
        "id": "rs_orphan",
        "summary": [],
        "encrypted_content": "opaque"
    });
    let block = anthropic_block_from_openai_reasoning_item(&item).unwrap();
    let replay = anthropic_to_responses(
        json!({
            "model": "gpt-5.6",
            "messages": [
                {"role": "assistant", "content": [block]},
                {"role": "user", "content": "continue"}
            ]
        }),
        None,
        true,
        false,
    )
    .unwrap();

    assert_eq!(replay["input"].as_array().unwrap().len(), 1);
    assert_eq!(replay["input"][0]["role"], "user");
}

#[test]
fn test_responses_failed_status_is_not_silent_empty_success() {
    let input = json!({
        "id": "resp_failed",
        "status": "failed",
        "error": {"type": "server_error", "message": "backend exploded"},
        "output": [],
        "usage": {"input_tokens": 10, "output_tokens": 0}
    });

    let error = responses_to_anthropic(input).unwrap_err();
    assert!(
        matches!(error, ProxyError::TransformError(message) if message.contains("backend exploded"))
    );
}

#[test]
fn test_responses_error_envelope_preserves_upstream_message() {
    let input = json!({
        "error": {"type": "rate_limit_error", "message": "too many requests"}
    });

    let error = responses_to_anthropic(input).unwrap_err();
    assert!(
        matches!(error, ProxyError::TransformError(message) if message.contains("too many requests"))
    );
}

#[test]
fn test_responses_cancelled_status_is_not_end_turn() {
    let input = json!({
        "id": "resp_cancelled",
        "status": "cancelled",
        "output": []
    });

    let error = responses_to_anthropic(input).unwrap_err();
    assert!(matches!(error, ProxyError::TransformError(message) if message.contains("cancelled")));
}

#[test]
fn test_responses_to_anthropic_incomplete_status() {
    let input = json!({
        "id": "resp_123",
        "status": "incomplete",
        "model": "gpt-4o",
        "output": [{
            "type": "message",
            "content": [{"type": "output_text", "text": "Partial..."}]
        }],
        "usage": {"input_tokens": 10, "output_tokens": 4096}
    });

    let result = responses_to_anthropic(input).unwrap();
    assert_eq!(result["stop_reason"], "max_tokens");
}

#[test]
fn test_responses_to_anthropic_incomplete_non_token_reason() {
    let input = json!({
        "id": "resp_123",
        "status": "incomplete",
        "incomplete_details": {"reason": "content_filter"},
        "model": "gpt-4o",
        "output": [{
            "type": "message",
            "content": [{"type": "output_text", "text": "Blocked"}]
        }],
        "usage": {"input_tokens": 10, "output_tokens": 1}
    });

    let result = responses_to_anthropic(input).unwrap();
    assert_eq!(result["stop_reason"], "end_turn");
}

#[test]
fn test_model_passthrough() {
    let input = json!({
        "model": "o3-mini",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["model"], "o3-mini");
}

#[test]
fn test_anthropic_to_responses_with_cache_key() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, Some("my-provider-id"), false, false).unwrap();
    assert_eq!(result["prompt_cache_key"], "my-provider-id");
}

#[test]
fn test_anthropic_to_responses_strip_cache_control_on_tools() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Weather?"}],
        "tools": [{
            "name": "get_weather",
            "description": "Get weather",
            "input_schema": {"type": "object"},
            "cache_control": {"type": "ephemeral"}
        }]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert!(result["tools"][0].get("cache_control").is_none());
}

#[test]
fn test_anthropic_to_responses_strip_cache_control_on_text() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": "Hello", "cache_control": {"type": "ephemeral"}}
            ]
        }]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert!(result["input"][0]["content"][0]
        .get("cache_control")
        .is_none());
}

#[test]
fn test_responses_to_anthropic_with_cache_tokens() {
    let input = json!({
        "id": "resp_123",
        "status": "completed",
        "model": "gpt-4o",
        "output": [{
            "type": "message",
            "content": [{"type": "output_text", "text": "Hello!"}]
        }],
        "usage": {
            "input_tokens": 100,
            "output_tokens": 50,
            "input_tokens_details": {
                "cached_tokens": 80
            }
        }
    });

    let result = responses_to_anthropic(input).unwrap();
    // input_tokens(100) 含 cached(80)，转换后 input 应为 fresh = 100 - 80 = 20
    assert_eq!(result["usage"]["input_tokens"], 20);
    assert_eq!(result["usage"]["output_tokens"], 50);
    assert_eq!(result["usage"]["cache_read_input_tokens"], 80);
}

#[test]
fn test_responses_to_anthropic_with_direct_cache_fields() {
    let input = json!({
        "id": "resp_123",
        "status": "completed",
        "model": "gpt-4o",
        "output": [{
            "type": "message",
            "content": [{"type": "output_text", "text": "Hello!"}]
        }],
        "usage": {
            "input_tokens": 100,
            "output_tokens": 50,
            "cache_read_input_tokens": 60,
            "cache_creation_input_tokens": 20
        }
    });

    let result = responses_to_anthropic(input).unwrap();
    // cache_read(60)+cache_creation(20) 均从 input(100) 扣除，fresh = 100 - 60 - 20 = 20
    // 守恒：input(20) + cache_read(60) + cache_creation(20) == 上游 input(100)
    assert_eq!(result["usage"]["input_tokens"], 20);
    assert_eq!(result["usage"]["cache_read_input_tokens"], 60);
    assert_eq!(result["usage"]["cache_creation_input_tokens"], 20);
}

#[test]
fn test_anthropic_to_responses_o_series_uses_max_output_tokens() {
    // Responses API always uses max_output_tokens, even for o-series models
    let input = json!({
        "model": "o3-mini",
        "max_tokens": 4096,
        "messages": [{"role": "user", "content": "Hello"}]
    });
    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["max_output_tokens"], 4096);
    assert!(result.get("max_completion_tokens").is_none());
}

#[test]
fn test_responses_output_config_max_sets_reasoning_xhigh() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "thinking": {"type": "adaptive"},
        "output_config": {"effort": "max"},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["reasoning"]["effort"], "xhigh");
}

#[test]
fn test_responses_max_capable_models_preserve_max() {
    for model in [
        "gpt-5.6",
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
        "gpt-6-astra",
        "gpt-6-sol",
        "gpt-6-luna",
    ] {
        let input = json!({
            "model": model,
            "max_tokens": 1024,
            "thinking": {"type": "adaptive"},
            "output_config": {"effort": "max"},
            "messages": [{"role": "user", "content": "Hello"}]
        });

        let result = anthropic_to_responses(input, None, false, false).unwrap();
        assert_eq!(result["reasoning"]["effort"], "max", "model {model}");
    }
}

#[test]
fn test_responses_output_config_xhigh_sets_reasoning_xhigh() {
    // Claude Code's `/effort xhigh` sends output_config.effort="xhigh";
    // previously it fell into the unknown-value branch and was dropped.
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "thinking": {"type": "adaptive"},
        "output_config": {"effort": "xhigh"},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["reasoning"]["effort"], "xhigh");
}

#[test]
fn test_responses_grok_4_6_reasoning_effort_not_dropped() {
    // After model mapping, the Responses gate runs on the mapped name;
    // grok-4.6 / grok-4.6-* were missing from the whitelist (#7314).
    let input = json!({
        "model": "grok-4.6-build",
        "max_tokens": 1024,
        "thinking": {"type": "adaptive"},
        "output_config": {"effort": "xhigh"},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["reasoning"]["effort"], "xhigh");
}

#[test]
fn test_responses_thinking_off_clamps_effort_to_low() {
    // Thinking turned off in Claude Code: no `thinking`, effort still "high".
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "output_config": {"effort": "high"},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["reasoning"]["effort"], "low");
}

#[test]
fn test_responses_output_config_takes_priority_over_thinking() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "output_config": {"effort": "low"},
        "thinking": {"type": "adaptive"},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["reasoning"]["effort"], "low");
}

#[test]
fn test_responses_thinking_enabled_small_budget_sets_reasoning_low() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "thinking": {"type": "enabled", "budget_tokens": 2048},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["reasoning"]["effort"], "low");
}

#[test]
fn test_responses_thinking_enabled_medium_budget_sets_reasoning_medium() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "thinking": {"type": "enabled", "budget_tokens": 8000},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["reasoning"]["effort"], "medium");
}

#[test]
fn test_responses_thinking_enabled_large_budget_sets_reasoning_high() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "thinking": {"type": "enabled", "budget_tokens": 32000},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["reasoning"]["effort"], "high");
}

#[test]
fn test_responses_thinking_adaptive_sets_reasoning_xhigh() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "thinking": {"type": "adaptive"},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["reasoning"]["effort"], "xhigh");
}

#[test]
fn test_responses_non_reasoning_model_no_reasoning() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "thinking": {"type": "enabled", "budget_tokens": 2048},
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert!(result.get("reasoning").is_none());
}

// ==================== Codex OAuth (ChatGPT 反代) 协议约束 ====================

#[test]
fn test_anthropic_to_responses_codex_oauth_sets_store_and_include() {
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, true, true).unwrap();

    // store 必须显式为 false（ChatGPT 后端拒绝 true）
    assert_eq!(result["store"], json!(false));
    assert_eq!(result["service_tier"], json!("priority"));

    // include 必须包含 reasoning.encrypted_content（无服务端状态下保持多轮 reasoning）
    assert_eq!(result["include"], json!(["reasoning.encrypted_content"]));
}

#[test]
fn test_anthropic_to_responses_non_codex_omits_store_and_include() {
    // 回归护栏：is_codex_oauth=false 时，行为必须与今日字节级一致
    // —— 不写 store、不写 include，OpenRouter / Azure / OpenAI 付费 API 路径不受影响
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();

    assert!(result.get("store").is_none());
    assert!(result.get("service_tier").is_none());
    assert!(result.get("include").is_none());
}
