#![cfg(test)]
use super::*;

#[test]
fn test_anthropic_to_openai_simple() {
    let input = json!({
        "model": "claude-3-opus",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["model"], "claude-3-opus");
    assert_eq!(result["max_tokens"], 1024);
    assert_eq!(result["messages"][0]["role"], "user");
    assert_eq!(result["messages"][0]["content"], "Hello");
}

#[test]
fn test_anthropic_to_openai_with_system() {
    let input = json!({
        "model": "claude-3-sonnet",
        "max_tokens": 1024,
        "system": "You are a helpful assistant.",
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["messages"][0]["role"], "system");
    assert_eq!(
        result["messages"][0]["content"],
        "You are a helpful assistant."
    );
    assert_eq!(result["messages"][1]["role"], "user");
}

#[test]
fn test_anthropic_to_openai_strips_leading_billing_header_from_system_string() {
    let input = json!({
        "model": "claude-3-sonnet",
        "max_tokens": 1024,
        "system": "x-anthropic-billing-header: cc_version=2.1.119.47e; cc_entrypoint=sdk-cli; cch=a7754;\n\nYou are a helpful assistant.",
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["messages"][0]["role"], "system");
    assert_eq!(
        result["messages"][0]["content"],
        "You are a helpful assistant."
    );
    assert_eq!(result["messages"][1]["role"], "user");
}

#[test]
fn test_anthropic_to_openai_strips_billing_header_from_system_array_parts() {
    let input = json!({
        "model": "claude-3-sonnet",
        "max_tokens": 1024,
        "system": [
            {"type": "text", "text": "x-anthropic-billing-header: cc_version=2.1.119.47e; cc_entrypoint=sdk-cli; cch=a7754;\n"},
            {"type": "text", "text": "Stable prompt"}
        ],
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["messages"][0]["role"], "system");
    assert_eq!(result["messages"][0]["content"], "Stable prompt");
    assert_eq!(result["messages"][1]["role"], "user");
}

#[test]
fn test_anthropic_to_openai_preserves_prompt_after_billing_header_in_same_part() {
    let input = json!({
        "model": "claude-3-sonnet",
        "max_tokens": 1024,
        "system": [
            {"type": "text", "text": "x-anthropic-billing-header: cc_version=2.1.119.47e; cc_entrypoint=sdk-cli; cch=a7754;\n\nStable prompt part 1"},
            {"type": "text", "text": "Stable prompt part 2"}
        ],
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["messages"][0]["role"], "system");
    assert_eq!(
        result["messages"][0]["content"],
        "Stable prompt part 1\nStable prompt part 2"
    );
    assert_eq!(result["messages"][1]["role"], "user");
}

#[test]
fn test_anthropic_to_openai_keeps_non_leading_billing_header_text() {
    let input = json!({
        "model": "claude-3-sonnet",
        "max_tokens": 1024,
        "system": "Keep this literal:\nx-anthropic-billing-header: example",
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["messages"][0]["role"], "system");
    assert_eq!(
        result["messages"][0]["content"],
        "Keep this literal:\nx-anthropic-billing-header: example"
    );
}

#[test]
fn test_anthropic_to_openai_with_tools() {
    let input = json!({
        "model": "claude-3-opus",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "What's the weather?"}],
        "tools": [{
            "name": "get_weather",
            "description": "Get weather info",
            "input_schema": {"type": "object", "properties": {"location": {"type": "string"}}}
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["tools"][0]["type"], "function");
    assert_eq!(result["tools"][0]["function"]["name"], "get_weather");
    assert_eq!(
        result["tools"][0]["function"]["parameters"]["type"],
        json!("object")
    );
    assert_eq!(
        result["tools"][0]["function"]["parameters"]["properties"]["location"]["type"],
        json!("string")
    );
}

#[test]
fn test_anthropic_to_openai_defaults_missing_tool_schema_type() {
    let input = json!({
        "model": "claude-3-opus",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "What's the weather?"}],
        "tools": [{
            "name": "get_weather",
            "description": "Get weather info",
            "input_schema": {"properties": {"location": {"type": "string"}}}
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    let parameters = &result["tools"][0]["function"]["parameters"];
    assert_eq!(parameters["type"], json!("object"));
    assert_eq!(
        parameters["properties"]["location"]["type"],
        json!("string")
    );
}

#[test]
fn test_anthropic_to_openai_defaults_empty_tool_schema() {
    let input = json!({
        "model": "claude-3-opus",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Do work"}],
        "tools": [{"name": "do_work", "input_schema": {}}]
    });

    let result = anthropic_to_openai(input).unwrap();
    let parameters = &result["tools"][0]["function"]["parameters"];
    assert_eq!(parameters, &json!({"type": "object", "properties": {}}));
}

#[test]
fn test_clean_schema_only_defaults_root_to_object() {
    let schema = json!({
        "properties": {
            "nullable_value": {
                "anyOf": [{"type": "string"}, {"type": "null"}]
            },
            "list": {
                "items": {"type": "string"}
            }
        }
    });

    let result = clean_schema(schema);
    assert_eq!(result["type"], json!("object"));
    assert_eq!(
        result["properties"]["nullable_value"],
        json!({"anyOf": [{"type": "string"}, {"type": "null"}]})
    );
    assert_eq!(
        result["properties"]["list"],
        json!({"items": {"type": "string"}})
    );
}

#[test]
fn test_anthropic_to_openai_strips_cache_control_from_merged_system() {
    let input = json!({
        "model": "claude-3-sonnet",
        "max_tokens": 1024,
        "system": [
            {"type": "text", "text": "You are Claude Code.", "cache_control": {"type": "ephemeral"}},
            {"type": "text", "text": "Be concise.", "cache_control": {"type": "ephemeral"}}
        ],
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["messages"].as_array().unwrap().len(), 2);
    assert_eq!(result["messages"][0]["role"], "system");
    assert_eq!(
        result["messages"][0]["content"],
        "You are Claude Code.\nBe concise."
    );
    assert!(result["messages"][0].get("cache_control").is_none());
    assert_eq!(result["messages"][1]["role"], "user");
}

#[test]
fn test_anthropic_to_openai_strips_cache_control_from_mixed_system() {
    let input = json!({
        "model": "claude-3-sonnet",
        "max_tokens": 1024,
        "system": [
            {"type": "text", "text": "You are Claude Code.", "cache_control": {"type": "ephemeral"}},
            {"type": "text", "text": "Be concise."}
        ],
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["messages"][0]["role"], "system");
    assert_eq!(
        result["messages"][0]["content"],
        "You are Claude Code.\nBe concise."
    );
    assert!(result["messages"][0].get("cache_control").is_none());
}

#[test]
fn test_anthropic_to_openai_preserves_mid_conversation_system_in_place() {
    // Claude Code 会在对话中间注入 system 消息（如 <total_tokens>），
    // 必须保持原位，不合并不上提，否则破坏前缀缓存。
    let input = json!({
        "model": "claude-3-sonnet",
        "max_tokens": 1024,
        "system": "You are Claude Code.",
        "messages": [
            {"role": "user", "content": "Hello"},
            {"role": "assistant", "content": "Hi there!"},
            {"role": "system", "content": "<total_tokens>14963538 tokens left</total_tokens>"},
            {"role": "user", "content": "Continue"}
        ]
    });

    let result = anthropic_to_openai(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    // 顶层 system 在最前面
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[0]["content"], "You are Claude Code.");

    // 中途 system 保持原位（第 3 条，index=3），不被合并或上提
    assert_eq!(messages[3]["role"], "system");
    assert_eq!(
        messages[3]["content"],
        "<total_tokens>14963538 tokens left</total_tokens>"
    );

    // 总共 5 条消息，没有合并
    assert_eq!(messages.len(), 5);
}

#[test]
fn test_anthropic_to_openai_strips_cache_control_from_conflicting_system() {
    let input = json!({
        "model": "claude-3-sonnet",
        "max_tokens": 1024,
        "system": [
            {"type": "text", "text": "You are Claude Code.", "cache_control": {"type": "ephemeral"}},
            {"type": "text", "text": "Be concise.", "cache_control": {"type": "ephemeral", "ttl": "5m"}}
        ],
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["messages"][0]["role"], "system");
    assert_eq!(
        result["messages"][0]["content"],
        "You are Claude Code.\nBe concise."
    );
    assert!(result["messages"][0].get("cache_control").is_none());
}

#[test]
fn test_anthropic_to_openai_tool_use() {
    let input = json!({
        "model": "claude-3-opus",
        "max_tokens": 1024,
        "messages": [{
            "role": "assistant",
            "content": [
                {"type": "text", "text": "Let me check"},
                {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
            ]
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    let msg = &result["messages"][0];
    assert_eq!(msg["role"], "assistant");
    assert!(msg.get("tool_calls").is_some());
    assert_eq!(msg["tool_calls"][0]["id"], "call_123");
    assert!(msg.get("reasoning_content").is_none());
}

#[test]
fn test_anthropic_to_openai_tool_use_preserves_reasoning_content() {
    let input = json!({
        "model": "deepseek-v4-flash",
        "max_tokens": 1024,
        "messages": [{
            "role": "assistant",
            "content": [
                {"type": "thinking", "thinking": "I should call the tool."},
                {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
            ]
        }]
    });

    let result = anthropic_to_openai_with_reasoning_content(input, true).unwrap();
    let msg = &result["messages"][0];
    assert_eq!(msg["role"], "assistant");
    assert_eq!(msg["reasoning_content"], "I should call the tool.");
    assert!(msg.get("tool_calls").is_some());
    assert_eq!(msg["tool_calls"][0]["id"], "call_123");
}

#[test]
fn test_anthropic_to_openai_tool_use_injects_placeholder_reasoning_content_when_missing() {
    let input = json!({
        "model": "deepseek-v4-flash",
        "max_tokens": 1024,
        "messages": [{
            "role": "assistant",
            "content": [
                {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
            ]
        }]
    });

    let result = anthropic_to_openai_with_reasoning_content(input, true).unwrap();
    let msg = &result["messages"][0];
    assert_eq!(msg["role"], "assistant");
    assert_eq!(msg["reasoning_content"], "tool call");
    assert!(msg.get("tool_calls").is_some());
    assert_eq!(msg["tool_calls"][0]["id"], "call_123");
}

#[test]
fn test_anthropic_to_openai_omits_missing_tool_description() {
    let input = json!({
        "model": "claude-opus-5",
        "max_tokens": 50,
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [
            {"name": "Bash", "description": "Run a bash command",
             "input_schema": {"type": "object"}},
            {"name": "NoDesc",
             "input_schema": {"type": "object"}},
            {"type": "web_search_20250305", "name": "web_search", "max_uses": 8}
        ]
    });

    let result = anthropic_to_openai_with_reasoning_content(input, false).unwrap();
    let tools = result["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    // 带 description 的工具原样保留
    assert_eq!(
        tools[0]["function"]["description"],
        json!("Run a bash command")
    );
    // 缺 description 的自定义工具与 hosted 工具：省略字段，而不是序列化成 null
    assert!(tools[1]["function"].get("description").is_none());
    assert!(tools[2]["function"].get("description").is_none());
    assert!(tools[1]["function"].get("parameters").is_some());
}

#[test]
fn test_anthropic_to_openai_tool_use_uses_redacted_thinking_placeholder() {
    let input = json!({
        "model": "mimo-v2.5-pro",
        "max_tokens": 1024,
        "messages": [{
            "role": "assistant",
            "content": [
                {"type": "redacted_thinking", "data": "opaque"},
                {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
            ]
        }]
    });

    let result = anthropic_to_openai_with_reasoning_content(input, true).unwrap();
    let msg = &result["messages"][0];
    assert_eq!(msg["reasoning_content"], "[redacted thinking]");
    assert_eq!(msg["tool_calls"][0]["id"], "call_123");
}

#[test]
fn test_anthropic_to_openai_does_not_emit_reasoning_content_by_default() {
    let input = json!({
        "model": "gpt-5.4",
        "max_tokens": 1024,
        "messages": [{
            "role": "assistant",
            "content": [
                {"type": "thinking", "thinking": "I should call the tool."},
                {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
            ]
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    let msg = &result["messages"][0];
    assert_eq!(msg["role"], "assistant");
    assert!(msg.get("tool_calls").is_some());
    assert!(msg.get("reasoning_content").is_none());
}

#[test]
fn test_anthropic_to_openai_skips_thinking_only_message() {
    let input = json!({
        "model": "claude-3-opus",
        "max_tokens": 1024,
        "messages": [{
            "role": "assistant",
            "content": [
                {"type": "thinking", "thinking": "No visible content yet."}
            ]
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(result["messages"].as_array().unwrap().len(), 0);
}

#[test]
fn test_anthropic_to_openai_tool_result() {
    let input = json!({
        "model": "claude-3-opus",
        "max_tokens": 1024,
        "messages": [{
            "role": "user",
            "content": [
                {"type": "tool_result", "tool_use_id": "call_123", "content": "Sunny, 25°C"}
            ]
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    let msg = &result["messages"][0];
    assert_eq!(msg["role"], "tool");
    assert_eq!(msg["tool_call_id"], "call_123");
    assert_eq!(msg["content"], "Sunny, 25°C");
}

#[test]
fn test_anthropic_to_openai_no_media_tool_results_keep_legacy_representation() {
    let raw_json_string = "{ \"status\": \"ok\", \"count\": 2 }";
    let input = json!({
        "model": "claude-3-opus",
        "messages": [{
            "role": "user",
            "content": [
                {
                    "type": "tool_result",
                    "tool_use_id": "call_string",
                    "content": raw_json_string
                },
                {
                    "type": "tool_result",
                    "tool_use_id": "call_array",
                    "content": [{"type": "text", "text": "plain"}]
                }
            ]
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["content"], raw_json_string);
    assert_eq!(
        messages[1]["content"],
        canonical_json_string(&json!([{"type": "text", "text": "plain"}]))
    );
}

#[test]
fn test_anthropic_to_openai_moves_tool_result_image_to_user_message() {
    let input = json!({
        "model": "claude-3-opus",
        "max_tokens": 1024,
        "messages": [{
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": "call_image",
                "content": [
                    {"type": "text", "text": "caption"},
                    {
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": "image/png",
                            "data": "CLAUDE_CHAT_IMAGE_SENTINEL"
                        },
                        "cache_control": {"type": "ephemeral"},
                        "prompt_cache_breakpoint": true
                    }
                ]
            }]
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "tool");
    assert_eq!(messages[0]["tool_call_id"], "call_image");
    assert!(messages[0]["content"]
        .as_str()
        .unwrap()
        .contains("tool result media moved"));
    assert!(!messages[0]["content"]
        .as_str()
        .unwrap()
        .contains("CLAUDE_CHAT_IMAGE_SENTINEL"));
    assert_eq!(messages[1]["role"], "user");
    assert_eq!(
        messages[1]["content"][0]["text"],
        "[fyagent: media output of tool call call_image]"
    );
    assert_eq!(messages[1]["content"][1]["type"], "image_url");
    assert!(messages[1]["content"][1].get("cache_control").is_none());
    assert!(messages[1]["content"][1]
        .get("prompt_cache_breakpoint")
        .is_none());
    assert_eq!(
        messages[1]["content"][1]["image_url"]["url"],
        "data:image/png;base64,CLAUDE_CHAT_IMAGE_SENTINEL"
    );
}

#[test]
fn test_anthropic_to_openai_batches_parallel_tool_result_media() {
    let input = json!({
        "model": "claude-3-opus",
        "messages": [{
            "role": "user",
            "content": [
                {
                    "type": "tool_result",
                    "tool_use_id": "call_1",
                    "content": [{
                        "type": "image",
                        "source": {"type": "base64", "media_type": "image/png", "data": "ONE"}
                    }]
                },
                {
                    "type": "tool_result",
                    "tool_use_id": "call_2",
                    "content": [{
                        "type": "image",
                        "source": {"type": "base64", "media_type": "image/jpeg", "data": "TWO"}
                    }]
                }
            ]
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["role"], "tool");
    assert_eq!(messages[1]["role"], "tool");
    assert_eq!(messages[2]["role"], "user");
    assert_eq!(messages[2]["content"].as_array().unwrap().len(), 4);
}

#[test]
fn test_anthropic_to_openai_maps_remote_image_source() {
    let input = json!({
        "model": "claude-3-opus",
        "messages": [{
            "role": "user",
            "content": [{
                "type": "image",
                "source": {
                    "type": "url",
                    "url": "https://example.com/image.png"
                },
                "cache_control": {"type": "ephemeral"},
                "prompt_cache_breakpoint": true
            }]
        }]
    });

    let result = anthropic_to_openai(input).unwrap();
    assert_eq!(
        result["messages"][0]["content"][0]["image_url"]["url"],
        "https://example.com/image.png"
    );
    assert!(result["messages"][0]["content"][0]
        .get("cache_control")
        .is_none());
    assert!(result["messages"][0]["content"][0]
        .get("prompt_cache_breakpoint")
        .is_none());
}

#[test]
fn test_openai_to_anthropic_simple() {
    let input = json!({
        "id": "chatcmpl-123",
        "object": "chat.completion",
        "created": 1234567890,
        "model": "gpt-4",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "Hello!"},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
    });

    let result = openai_to_anthropic(input).unwrap();
    assert_eq!(result["id"], "chatcmpl-123");
    assert_eq!(result["type"], "message");
    assert_eq!(result["content"][0]["type"], "text");
    assert_eq!(result["content"][0]["text"], "Hello!");
    assert_eq!(result["stop_reason"], "end_turn");
    assert_eq!(result["usage"]["input_tokens"], 10);
    assert_eq!(result["usage"]["output_tokens"], 5);
}

#[test]
fn test_openai_to_anthropic_splits_leading_inline_think_block() {
    // #7722：上游把思考内联进 content 开头，两种标签都要拆成 thinking 块
    for content in [
        "<thinking>tool call</thinking>\n日志很大。",
        "<think>tool call</think>\n\n日志很大。",
    ] {
        let result = openai_to_anthropic(chat_response_with_content(json!(content))).unwrap();
        assert_eq!(
            result["content"],
            json!([
                {"type": "thinking", "thinking": "tool call"},
                {"type": "text", "text": "日志很大。"}
            ]),
            "content {content:?}"
        );
    }
}

#[test]
fn test_openai_to_anthropic_splits_inline_think_in_first_text_part_only() {
    let result = openai_to_anthropic(chat_response_with_content(json!([
        {"type": "text", "text": "<think>plan</think>answer"},
        {"type": "text", "text": "<think>kept</think>"}
    ])))
    .unwrap();
    assert_eq!(
        result["content"],
        json!([
            {"type": "thinking", "thinking": "plan"},
            {"type": "text", "text": "answer"},
            {"type": "text", "text": "<think>kept</think>"}
        ])
    );
}

#[test]
fn test_openai_to_anthropic_keeps_text_that_is_not_a_leading_think_block() {
    // 未闭合的块、正文中途出现的标签都原样保留
    for content in ["<think>unclosed", "see the <thinking>x</thinking> tag"] {
        let result = openai_to_anthropic(chat_response_with_content(json!(content))).unwrap();
        assert_eq!(
            result["content"],
            json!([{"type": "text", "text": content}]),
            "content {content:?}"
        );
    }
}

#[test]
fn test_openai_to_anthropic_preserves_id_for_usage_dedup() {
    let input = json!({
        "id": "chatcmpl-claude-compatible",
        "object": "chat.completion",
        "model": "claude-sonnet-4-5",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "Hello!"},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
    });

    let result = openai_to_anthropic(input).unwrap();
    let usage = crate::proxy::usage::parser::TokenUsage::from_claude_response(&result)
        .expect("converted Anthropic response should parse usage");

    assert_eq!(
        usage.message_id.as_deref(),
        Some("chatcmpl-claude-compatible")
    );
    assert_eq!(
        usage.dedup_request_id(None),
        "session:chatcmpl-claude-compatible"
    );
}

#[test]
fn test_openai_to_anthropic_with_tool_calls() {
    let input = json!({
        "id": "chatcmpl-123",
        "object": "chat.completion",
        "created": 1234567890,
        "model": "gpt-4",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_123",
                    "type": "function",
                    "function": {"name": "get_weather", "arguments": "{\"location\": \"Tokyo\"}"}
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
    });

    let result = openai_to_anthropic(input).unwrap();
    assert_eq!(result["content"][0]["type"], "tool_use");
    assert_eq!(result["content"][0]["id"], "call_123");
    assert_eq!(result["content"][0]["name"], "get_weather");
    assert_eq!(result["content"][0]["input"]["location"], "Tokyo");
    assert_eq!(result["stop_reason"], "tool_use");
}
