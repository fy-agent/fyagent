#![cfg(test)]
use super::*;

// ==================== Request: Responses → Anthropic ====================

#[test]
fn test_request_simple_text() {
    let input = json!({
        "model": "claude-3-5-sonnet",
        "max_output_tokens": 1024,
        "input": [
            { "role": "user", "content": [{ "type": "input_text", "text": "Hello" }] }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(result["model"], "claude-3-5-sonnet");
    assert_eq!(result["max_tokens"], 1024);
    assert_eq!(result["messages"][0]["role"], "user");
    assert_eq!(result["messages"][0]["content"][0]["type"], "text");
    assert_eq!(result["messages"][0]["content"][0]["text"], "Hello");
}

#[test]
fn test_request_missing_max_output_tokens_injects_default() {
    let input = json!({
        "model": "claude",
        "input": [{ "role": "user", "content": "Hi" }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(result["max_tokens"], 4096);
}

#[test]
fn test_request_instructions_to_system() {
    let input = json!({
        "model": "claude",
        "max_output_tokens": 100,
        "instructions": "You are helpful.",
        "input": [{ "role": "user", "content": "hi" }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(result["system"], "You are helpful.");
}

#[test]
fn test_request_system_and_developer_history_are_hoisted() {
    let input = json!({
        "model":"claude",
        "instructions":"base",
        "input":[
            {"role":"system","content":"system history"},
            {"role":"developer","content":[{"type":"input_text","text":"developer history"}]},
            {"role":"user","content":"hi"}
        ]
    });

    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(
        result["system"],
        "base\n\nsystem history\n\ndeveloper history"
    );
    assert_eq!(result["messages"].as_array().unwrap().len(), 1);
    assert_eq!(result["messages"][0]["role"], "user");
}

#[test]
fn test_request_no_instructions_no_system() {
    let input = json!({
        "model": "claude",
        "max_output_tokens": 100,
        "input": [{ "role": "user", "content": "hi" }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert!(result.get("system").is_none());
}

#[test]
fn test_request_tools_and_filtering() {
    let input = json!({
        "model": "claude",
        "max_output_tokens": 100,
        "input": [{ "role": "user", "content": "hi" }],
        "tools": [
            { "type": "function", "name": "get_weather", "description": "d", "parameters": {"type": "object"} },
            { "type": "web_search" },
            { "type": "custom", "name": "apply_patch" }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let tools = result["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0]["name"], "get_weather");
    assert_eq!(tools[0]["input_schema"]["type"], "object");
    assert!(tools[0].get("parameters").is_none());
    assert_eq!(tools[1]["name"], "apply_patch");
}

#[test]
fn test_request_tool_search_output_schema_defaults_root_type_to_object() {
    let input = json!({
        "model": "claude",
        "max_output_tokens": 100,
        "input": [
            { "role": "user", "content": "hi" },
            {
                "type": "tool_search_output",
                "call_id": "tool_demo123",
                "tools": [{
                    "type": "function",
                    "name": "demo_union_tool",
                    "parameters": {
                        "oneOf": [
                            { "type": "object", "properties": { "mode": { "type": "string" } } },
                            { "type": "object", "properties": { "name": { "type": "string" } } }
                        ]
                    }
                }]
            }
        ]
    });

    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let input_schema = &result["tools"][0]["input_schema"];

    assert_eq!(input_schema["type"], "object");
    assert_eq!(
        input_schema["oneOf"][0]["properties"]["mode"]["type"],
        "string"
    );
    assert_eq!(
        input_schema["oneOf"][1]["properties"]["name"]["type"],
        "string"
    );
}

#[test]
fn test_request_tool_choice_mapping() {
    // A function tool must be present, else tool_choice is (correctly) dropped.
    let base = |tc: Value| {
        json!({
            "model": "c", "max_output_tokens": 100,
            "input": [{ "role": "user", "content": "hi" }],
            "tools": [{ "type": "function", "name": "x", "parameters": {"type": "object"} }],
            "tool_choice": tc
        })
    };
    assert_eq!(
        responses_request_to_anthropic(base(json!("required")), 4096).unwrap()["tool_choice"],
        json!({"type": "any"})
    );
    assert_eq!(
        responses_request_to_anthropic(base(json!("auto")), 4096).unwrap()["tool_choice"],
        json!({"type": "auto"})
    );
    assert_eq!(
        responses_request_to_anthropic(base(json!({"type": "function", "name": "x"})), 4096)
            .unwrap()["tool_choice"],
        json!({"type": "tool", "name": "x"})
    );
}

#[test]
fn test_request_function_call_renests_into_assistant_tool_use() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "role": "assistant", "content": [{ "type": "output_text", "text": "Let me check" }] },
            { "type": "function_call", "call_id": "call_1", "name": "get_weather", "arguments": "{\"city\":\"Tokyo\"}" },
            { "type": "function_call_output", "call_id": "call_1", "output": "sunny" }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    // The assistant-first history is normalized: a synthetic user message is
    // prepended, and the complete assistant tool turn remains intact.
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"][0]["type"], "text");
    assert_eq!(messages[1]["content"][1]["type"], "tool_use");
    assert_eq!(messages[1]["content"][1]["id"], "call_1");
    assert_eq!(messages[1]["content"][1]["input"]["city"], "Tokyo");
}

#[test]
fn test_request_function_call_outputs_merge_into_one_user_message() {
    // Consecutive function_call_output items (each paired with a preceding
    // function_call) merge into a single user message of tool_result blocks.
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "type": "function_call", "call_id": "c1", "name": "t", "arguments": "{}" },
            { "type": "function_call", "call_id": "c2", "name": "t", "arguments": "{}" },
            { "type": "function_call_output", "call_id": "c1", "output": "A" },
            { "type": "function_call_output", "call_id": "c2", "output": "B" }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    // Leading assistant history is normalized with a synthetic leading user.
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "user");
    let content = last["content"].as_array().unwrap();
    assert_eq!(content.len(), 2);
    assert_eq!(content[0]["type"], "tool_result");
    assert_eq!(content[0]["tool_use_id"], "c1");
    assert_eq!(content[0]["content"], "A");
    assert_eq!(content[1]["tool_use_id"], "c2");
}

#[test]
fn test_request_unanswered_trailing_tool_use_is_dropped() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "role": "user", "content": "run it" },
            { "type": "function_call", "call_id": "c1", "name": "t", "arguments": "{}" }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"][0]["text"], "run it");
}

#[test]
fn test_request_partial_parallel_tool_turn_is_dropped_as_a_unit() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "role": "user", "content": "run both" },
            { "type": "function_call", "call_id": "c1", "name": "t", "arguments": "{}" },
            { "type": "function_call", "call_id": "c2", "name": "t", "arguments": "{}" },
            { "type": "function_call_output", "call_id": "c1", "output": "one" },
            { "role": "user", "content": [{ "type": "input_text", "text": "continue" }] }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    assert!(messages.iter().all(|message| {
        message["content"].as_array().unwrap().iter().all(|block| {
            !matches!(
                block.get("type").and_then(Value::as_str),
                Some("tool_use" | "tool_result")
            )
        })
    }));
    assert_eq!(messages.last().unwrap()["content"][0]["text"], "continue");
}

#[test]
fn test_request_tool_results_precede_user_text() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "role": "user", "content": "run it" },
            { "type": "function_call", "call_id": "c1", "name": "t", "arguments": "{}" },
            { "role": "user", "content": [{ "type": "input_text", "text": "then explain" }] },
            { "type": "function_call_output", "call_id": "c1", "output": "ok" }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let content = result["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_array()
        .unwrap();
    assert_eq!(content[0]["type"], "tool_result");
    assert_eq!(content[0]["tool_use_id"], "c1");
    assert_eq!(content[1]["type"], "text");
    assert_eq!(content[1]["text"], "then explain");
}

#[test]
fn test_request_orphan_tool_result_dropped() {
    // A function_call_output whose matching function_call was dropped (e.g. by
    // compaction) becomes an orphan tool_result; it must be removed so Anthropic
    // does not 400, while the rest of the turn is preserved.
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "type": "function_call_output", "call_id": "ghost", "output": "X" },
            { "role": "user", "content": [{ "type": "input_text", "text": "hello" }] }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
    let content = messages[0]["content"].as_array().unwrap();
    // Only the text survives; the orphan tool_result is gone.
    assert_eq!(content.len(), 1);
    assert_eq!(content[0]["type"], "text");
    assert_eq!(content[0]["text"], "hello");
}

#[test]
fn test_request_empty_text_blocks_dropped() {
    // An empty/whitespace-only assistant text emitted alongside a tool_use must be
    // filtered out (Anthropic 400s on empty text blocks), keeping the tool_use, and
    // a user turn made up solely of empty text must not leave an empty message.
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "role": "user", "content": [{ "type": "input_text", "text": "hi" }] },
            { "role": "assistant", "content": [{ "type": "output_text", "text": "" }] },
            { "type": "function_call", "call_id": "c1", "name": "t", "arguments": "{}" },
            { "type": "function_call_output", "call_id": "c1", "output": "ok" },
            { "role": "user", "content": [{ "type": "input_text", "text": "   " }] }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    // Empty assistant text is gone; no message carries an empty text block.
    for msg in messages {
        for block in msg["content"].as_array().unwrap() {
            if block["type"] == "text" {
                assert!(!block["text"].as_str().unwrap().trim().is_empty());
            }
        }
        assert!(!msg["content"].as_array().unwrap().is_empty());
    }
    // The whitespace-only trailing user turn collapsed into the tool_result user message.
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"][0]["type"], "tool_result");
}

#[test]
fn test_request_all_orphan_tool_results_error() {
    // If the entire input is orphan tool_results, dropping them empties the
    // message list and conversion errors (nothing valid to send to Anthropic).
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "type": "function_call_output", "call_id": "c1", "output": "A" },
            { "type": "function_call_output", "call_id": "c2", "output": "B" }
        ]
    });
    assert!(responses_request_to_anthropic(input, 4096).is_err());
}

#[test]
fn test_request_paired_tool_result_kept() {
    // A tool_result whose function_call is present survives the orphan guard.
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "type": "function_call", "call_id": "c1", "name": "t", "arguments": "{}" },
            { "type": "function_call_output", "call_id": "c1", "output": "ok" }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"][0]["type"], "tool_result");
    assert_eq!(last["content"][0]["tool_use_id"], "c1");
}

#[test]
fn test_request_empty_arguments_parses_to_empty_object() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "type": "function_call", "call_id": "c1", "name": "t", "arguments": "" },
            { "type": "function_call_output", "call_id": "c1", "output": "ok" }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    // function_call at the head → a synthetic user is prepended, tool_use is in the second assistant message.
    assert_eq!(result["messages"][1]["content"][0]["input"], json!({}));
}

#[test]
fn test_request_invalid_or_non_object_arguments_error() {
    for arguments in ["{broken", "[1,2]"] {
        let input = json!({
            "model":"c",
            "input":[
                {"type":"function_call","call_id":"c1","name":"t","arguments":arguments},
                {"type":"function_call_output","call_id":"c1","output":"ok"}
            ]
        });
        assert!(matches!(
            responses_request_to_anthropic(input, 4096),
            Err(ProxyError::InvalidRequest(_))
        ));
    }
}

#[test]
fn test_request_drops_incomplete_tool_call_and_orphaned_output() {
    let input = json!({
        "model":"c",
        "input":[
            {"role":"user","content":[{"type":"input_text","text":"run it"}]},
            {
                "type":"function_call",
                "call_id":"c1",
                "name":"exec",
                "arguments":"{\"cmd\":",
                "status":"incomplete"
            },
            {"type":"function_call_output","call_id":"c1","output":"never ran"}
        ]
    });

    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let serialized = result["messages"].to_string();
    assert!(!serialized.contains("tool_use"));
    assert!(!serialized.contains("tool_result"));
    assert!(serialized.contains("run it"));
}

#[test]
fn test_request_image_data_url() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [{
            "role": "user",
            "content": [
                { "type": "input_text", "text": "what?" },
                { "type": "input_image", "image_url": "data:image/png;base64,abc123" }
            ]
        }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let content = result["messages"][0]["content"].as_array().unwrap();
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["source"]["type"], "base64");
    assert_eq!(content[1]["source"]["media_type"], "image/png");
    assert_eq!(content[1]["source"]["data"], "abc123");
}

#[test]
fn test_request_top_level_content_items() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "type": "input_text", "text": "what?" },
            { "type": "input_image", "image_url": "data:image/png;base64,abc123" }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
    let content = messages[0]["content"].as_array().unwrap();
    assert_eq!(content[0]["type"], "text");
    assert_eq!(content[0]["text"], "what?");
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["source"]["type"], "base64");
    assert_eq!(content[1]["source"]["data"], "abc123");
}

#[test]
fn test_request_image_http_url() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [{
            "role": "user",
            "content": [{ "type": "input_image", "image_url": "https://x/y.png" }]
        }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let block = &result["messages"][0]["content"][0];
    assert_eq!(block["type"], "image");
    assert_eq!(block["source"]["type"], "url");
    assert_eq!(block["source"]["url"], "https://x/y.png");
}

#[test]
fn test_request_effort_to_thinking_and_drops_temperature() {
    let input = json!({
        "model": "c",
        // Well above 2× the high-effort budget so the output-headroom cap
        // (max_tokens/2) does not clamp it — this test covers effort mapping.
        "max_output_tokens": 40000,
        "temperature": 0.7,
        "top_p": 0.9,
        "reasoning": { "effort": "high" },
        "input": [{ "role": "user", "content": "hi" }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(result["thinking"]["type"], "enabled");
    assert_eq!(result["thinking"]["budget_tokens"], 16384);
    assert!(result.get("temperature").is_none());
    assert!(result.get("top_p").is_none());
}

#[test]
fn test_request_ultra_effort_clamps_to_max_budget() {
    // ultra is a Codex extension level; it must clamp to the max-tier
    // budget instead of silently disabling thinking (deepest pick would
    // otherwise turn thinking OFF).
    let input = json!({
        "model": "c",
        "max_output_tokens": 60000,
        "reasoning": { "effort": "ultra" },
        "input": [{ "role": "user", "content": "hi" }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(result["thinking"]["type"], "enabled");
    assert_eq!(result["thinking"]["budget_tokens"], 24576);
}

#[test]
fn test_adaptive_thinking_respects_model_defaults() {
    let request = |model: &str| {
        json!({
            "model": model,
            "max_output_tokens": 4096,
            "input": [{"role": "user", "content": "hi"}]
        })
    };
    let sonnet = responses_request_to_anthropic(request("claude-sonnet-5"), 4096).unwrap();
    assert_eq!(sonnet["thinking"]["type"], "adaptive");

    let opus = responses_request_to_anthropic(request("claude-opus-4.8"), 4096).unwrap();
    assert!(opus.get("thinking").is_none());
}

#[test]
fn test_request_unknown_effort_keeps_sampling_params() {
    // An unrecognized effort should not enable thinking, nor swallow temperature/top_p.
    let input = json!({
        "model": "c",
        "max_output_tokens": 20000,
        "temperature": 0.7,
        "top_p": 0.9,
        "reasoning": { "effort": "turbo" },
        "input": [{ "role": "user", "content": "hi" }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert!(result.get("thinking").is_none());
    assert_eq!(result["temperature"], 0.7);
    assert_eq!(result["top_p"], 0.9);
}

#[test]
fn test_request_tool_history_disables_thinking() {
    // When tool history is present (function_call_output), do not inject thinking
    // even if effort is set, and fall back to passing temperature/top_p through,
    // to avoid the Anthropic 400 caused by a missing thinking block.
    let input = json!({
        "model": "c",
        "max_output_tokens": 20000,
        "temperature": 0.5,
        "reasoning": { "effort": "high" },
        "input": [
            { "type": "function_call", "call_id": "c1", "name": "t", "arguments": "{}" },
            { "type": "function_call_output", "call_id": "c1", "output": "ok" }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert!(result.get("thinking").is_none());
    assert_eq!(result["temperature"], 0.5);
}

#[test]
fn test_older_signed_turn_does_not_enable_thinking_for_unsigned_tool_call() {
    let encrypted = encode_anthropic_thinking_block(&json!({
        "type": "thinking",
        "thinking": "old reasoning",
        "signature": "sig_old"
    }))
    .unwrap();
    let input = json!({
        "model": "claude-sonnet-5",
        "max_output_tokens": 4096,
        "reasoning": { "effort": "high" },
        "input": [
            { "role": "user", "content": "first question" },
            { "type": "reasoning", "encrypted_content": encrypted },
            { "role": "assistant", "content": [{ "type": "output_text", "text": "first answer" }] },
            { "role": "user", "content": "call the tool" },
            { "type": "function_call", "call_id": "c2", "name": "Read", "arguments": "{}" },
            { "type": "function_call_output", "call_id": "c2", "output": "ok" }
        ]
    });

    let result = responses_request_to_anthropic(input, 4096).unwrap();

    assert_eq!(result["thinking"]["type"], "disabled");
    let messages = result["messages"].as_array().unwrap();
    let paired_assistant = &messages[messages.len() - 2];
    assert_eq!(paired_assistant["role"], "assistant");
    assert_eq!(paired_assistant["content"][0]["type"], "tool_use");
}

#[test]
fn test_former_ccswitch_thinking_envelope_is_not_decoded() {
    let current = encode_anthropic_thinking_block(&json!({
        "type": "thinking",
        "thinking": "old reasoning",
        "signature": "sig_old"
    }))
    .unwrap();
    let former = current.replacen(
        ANTHROPIC_THINKING_ENCRYPTED_PREFIX,
        "ccswitch-anthropic-thinking-v1:",
        1,
    );

    assert!(decode_anthropic_thinking_block(&former).is_none());
}

#[test]
fn test_thinking_requires_all_parallel_tool_results_to_match_paired_turn() {
    let paired = json!([
        {"role": "assistant", "content": [
            {"type": "thinking", "thinking": "reason", "signature": "sig"},
            {"type": "tool_use", "id": "c1", "name": "a", "input": {}},
            {"type": "tool_use", "id": "c2", "name": "b", "input": {}}
        ]},
        {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "c1", "content": "one"},
            {"type": "tool_result", "tool_use_id": "c2", "content": "two"}
        ]}
    ]);
    assert!(trailing_turn_supports_thinking(paired.as_array().unwrap()));

    let mismatched = json!([
        paired[0].clone(),
        {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "c1", "content": "one"},
            {"type": "tool_result", "tool_use_id": "c3", "content": "three"}
        ]}
    ]);
    assert!(!trailing_turn_supports_thinking(
        mismatched.as_array().unwrap()
    ));
}

#[test]
fn test_request_completed_tool_round_reenables_thinking() {
    // A *completed* tool round (assistant answered after the tool_result) followed
    // by a fresh user question: the trailing turn is text-only, so thinking must be
    // re-enabled — unlike a whole-history scan, which would stay off forever.
    let input = json!({
        "model": "c",
        "max_output_tokens": 20000,
        "reasoning": { "effort": "high" },
        "input": [
            { "role": "user", "content": [{ "type": "input_text", "text": "hi" }] },
            { "type": "function_call", "call_id": "c1", "name": "t", "arguments": "{}" },
            { "type": "function_call_output", "call_id": "c1", "output": "ok" },
            { "role": "assistant", "content": [{ "type": "output_text", "text": "done" }] },
            { "role": "user", "content": [{ "type": "input_text", "text": "next question" }] }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    // The last message is a text-only user turn → not mid tool-cycle → thinking on.
    let messages = result["messages"].as_array().unwrap();
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"][0]["type"], "text");
    assert_eq!(result["thinking"]["type"], "enabled");
}

#[test]
fn test_request_custom_tool_survives_with_required_choice() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [{ "role": "user", "content": "hi" }],
        "tools": [
            { "type": "web_search" },
            { "type": "custom", "name": "apply_patch" }
        ],
        "tool_choice": "required"
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(result["tools"].as_array().unwrap().len(), 1);
    assert_eq!(result["tools"][0]["name"], "apply_patch");
    assert_eq!(result["tool_choice"], json!({ "type": "any" }));
}

#[test]
fn test_request_forced_tool_choice_disables_thinking_instead_of_downgrading() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 20000,
        "reasoning": { "effort": "high" },
        "tools": [{ "type": "function", "name": "x", "parameters": {"type": "object"} }],
        "tool_choice": "required",
        "input": [
            { "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(result["thinking"]["type"], "disabled");
    assert_eq!(result["tool_choice"], json!({ "type": "any" }));
}

#[test]
fn test_request_forced_tool_choice_kept_without_thinking() {
    // With no effort (thinking off), a forced tool_choice is kept as-is.
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "tools": [{ "type": "function", "name": "x", "parameters": {"type": "object"} }],
        "tool_choice": "required",
        "input": [{ "role": "user", "content": "hi" }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(result["tool_choice"], json!({ "type": "any" }));
}

#[test]
fn test_request_small_max_tokens_disables_thinking() {
    // The chosen effort budget is clamped below max_tokens; after clamping it is
    // < 1024 → disable thinking, fall back to sampling, and do not raise the
    // caller's max_tokens (to avoid exceeding the model's output ceiling and 400).
    let input = json!({
        "model": "c",
        "max_output_tokens": 1000,
        "temperature": 0.7,
        "reasoning": { "effort": "high" },
        "input": [{ "role": "user", "content": "hi" }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert!(result.get("thinking").is_none());
    assert_eq!(result["max_tokens"], 1000);
    assert_eq!(result["temperature"], 0.7);
}

#[test]
fn test_request_thinking_budget_clamped_below_max_tokens() {
    // The chosen effort budget exceeds half of max_tokens, so it is capped at
    // max_tokens/2 (reserving the other half for the visible answer) while staying
    // >= 1024, so thinking stays enabled.
    let input = json!({
        "model": "c",
        "max_output_tokens": 5000,
        "reasoning": { "effort": "high" }, // budget 16384
        "input": [{ "role": "user", "content": "hi" }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(result["thinking"]["type"], "enabled");
    assert_eq!(result["thinking"]["budget_tokens"], 2500);
    assert_eq!(result["max_tokens"], 5000);
}

#[test]
fn test_request_default_max_tokens_leaves_output_headroom() {
    // Regression: on the no-max_output_tokens fallback path, a large derived thinking
    // budget must not consume nearly all of the default max_tokens. With default 8192
    // and high effort (16384), the budget is capped at 8192/2 = 4096, leaving 4096 for
    // the visible answer (previously it clamped to 8191, leaving ~1 output token).
    let input = json!({
        "model": "c",
        "reasoning": { "effort": "high" },
        "input": [{ "role": "user", "content": "hi" }]
    });
    let result = responses_request_to_anthropic(input, 8192).unwrap();
    assert_eq!(result["thinking"]["type"], "enabled");
    assert_eq!(result["thinking"]["budget_tokens"], 4096);
    assert_eq!(result["max_tokens"], 8192);
    assert!(
        result["max_tokens"].as_u64().unwrap()
            - result["thinking"]["budget_tokens"].as_u64().unwrap()
            >= 4096,
        "at least half of max_tokens must remain for the visible answer"
    );
}
