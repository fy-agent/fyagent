#![cfg(test)]
use super::*;

#[test]
fn map_reasoning_effort_handles_ultra_per_mode() {
    // passthrough 面向枚举未知的通用上游：ultra 与 max/xhigh 一样原值透传，
    // 让声明了该档位的上游能收到用户选择。
    assert_eq!(map_reasoning_effort("ultra", None, None), Some("ultra"));
    // 已知枚举的专用模式钳到自身最高合法档，而不是走 None 被静默丢弃。
    assert_eq!(
        map_reasoning_effort("ultra", Some("deepseek"), None),
        Some("max")
    );
    assert_eq!(
        map_reasoning_effort("ultra", Some("low_high"), None),
        Some("high")
    );
    assert_eq!(
        map_reasoning_effort("ultra", Some("openrouter"), None),
        Some("xhigh")
    );
    // 真正的未知值仍然丢弃，防上游 400。
    assert_eq!(map_reasoning_effort("turbo", None, None), None);
}

#[test]
fn responses_request_with_stream_injects_include_usage() {
    let input = json!({
        "model": "kimi-k2.6",
        "input": [{"role": "user", "content": [{"type": "input_text", "text": "hi"}]}],
        "stream": true
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert_eq!(result["stream"], true);
    assert_eq!(result["stream_options"]["include_usage"], true);
}

#[test]
fn responses_request_without_stream_omits_stream_options() {
    let input = json!({
        "model": "kimi-k2.6",
        "input": [{"role": "user", "content": [{"type": "input_text", "text": "hi"}]}]
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert!(result.get("stream_options").is_none());
}

#[test]
fn responses_request_merges_include_usage_into_existing_stream_options() {
    let input = json!({
        "model": "kimi-k2.6",
        "input": [{"role": "user", "content": [{"type": "input_text", "text": "hi"}]}],
        "stream": true,
        "stream_options": {"continuous_usage_stats": true}
    });

    let result = responses_to_chat_completions(input).unwrap();

    // 既补上 include_usage，又保留客户端原有的 stream_options 字段。
    assert_eq!(result["stream_options"]["include_usage"], true);
    assert_eq!(result["stream_options"]["continuous_usage_stats"], true);
}

#[test]
fn responses_request_maps_input_file_content_parts() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [{
            "role": "user",
            "content": [
                {"type": "input_text", "text": "Summarize this."},
                {
                    "type": "input_file",
                    "file_id": "file_123",
                    "file_url": "https://example.com/spec.pdf",
                    "filename": "spec.pdf"
                },
                {
                    "type": "input_audio",
                    "input_audio": {
                        "data": "UklGRg==",
                        "format": "wav"
                    }
                }
            ]
        }]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let content = result["messages"][0]["content"].as_array().unwrap();

    assert_eq!(content[0]["type"], "text");
    assert_eq!(content[1]["type"], "file");
    assert_eq!(content[1]["file"]["file_id"], "file_123");
    assert!(content[1]["file"].get("file_url").is_none());
    assert_eq!(content[1]["file"]["filename"], "spec.pdf");
    assert_eq!(content[2]["type"], "input_audio");
    assert_eq!(content[2]["input_audio"]["format"], "wav");
}

#[test]
fn responses_request_does_not_emit_chat_file_for_url_only_input_file() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [{
            "role": "user",
            "content": [
                {"type": "input_text", "text": "Summarize this URL file."},
                {
                    "type": "input_file",
                    "file_url": "https://example.com/spec.pdf"
                }
            ]
        }]
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert_eq!(result["messages"][0]["content"], "Summarize this URL file.");
}

#[test]
fn responses_request_maps_top_level_input_file_item() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "input_file",
                "file_id": "file_top",
                "filename": "top.pdf"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let content = result["messages"][0]["content"].as_array().unwrap();

    assert_eq!(result["messages"][0]["role"], "user");
    assert_eq!(content[0]["type"], "file");
    assert_eq!(content[0]["file"]["file_id"], "file_top");
    assert_eq!(content[0]["file"]["filename"], "top.pdf");
}

#[test]
fn top_level_user_content_part_clears_pending_reasoning() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "reasoning",
                "summary": [{"text": "stale reasoning"}]
            },
            {
                "type": "input_text",
                "text": "Please run the tool."
            },
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "lookup",
                "arguments": "{}"
            }
        ],
        "tools": [{
            "type": "function",
            "name": "lookup",
            "parameters": {"type": "object"}
        }]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "Please run the tool.");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["reasoning_content"], "tool call");
}

#[test]
fn responses_request_to_chat_maps_messages_tools_and_limits() {
    let input = json!({
        "model": "gpt-5.4",
        "instructions": "You are concise.",
        "input": [
            {
                "role": "user",
                "content": [
                    {"type": "input_text", "text": "Weather?"},
                    {"type": "input_image", "image_url": "data:image/png;base64,abc"},
                    {"type": "input_text", "text": "Use Celsius."}
                ]
            },
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "get_weather",
                "arguments": "{\"city\":\"Tokyo\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": "Sunny"
            }
        ],
        "tools": [{
            "type": "function",
            "name": "get_weather",
            "description": "Get weather",
            "parameters": {"type": "object"},
            "strict": true
        }],
        "tool_choice": {"type": "function", "name": "get_weather"},
        "max_output_tokens": 100,
        "reasoning": {"effort": "high"},
        "stream": true
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert_eq!(result["model"], "gpt-5.4");
    assert_eq!(result["messages"][0]["role"], "system");
    assert_eq!(result["messages"][1]["role"], "user");
    assert_eq!(result["messages"][1]["content"][0]["type"], "text");
    assert_eq!(result["messages"][1]["content"][1]["type"], "image_url");
    assert_eq!(result["messages"][1]["content"][2]["type"], "text");
    assert_eq!(result["messages"][1]["content"][2]["text"], "Use Celsius.");
    assert_eq!(result["messages"][2]["tool_calls"][0]["id"], "call_1");
    assert_eq!(result["messages"][3]["role"], "tool");
    assert_eq!(result["tools"][0]["function"]["name"], "get_weather");
    assert_eq!(result["tools"][0]["function"]["strict"], true);
    assert_eq!(result["tool_choice"]["function"]["name"], "get_weather");
    assert_eq!(result["max_tokens"], 100);
    assert_eq!(result["reasoning_effort"], "high");
}

#[test]
fn responses_request_to_chat_omits_missing_tool_description() {
    // A missing description must be omitted, not serialized as null —
    // strict OpenAI-compatible upstreams reject the whole request on a
    // null value (400 "expected string, received null").
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {"role": "user", "content": [{"type": "input_text", "text": "hi"}]}
        ],
        "tools": [
            {"type": "function", "name": "no_desc", "parameters": {"type": "object"}},
            {"type": "function", "name": "with_desc", "description": "Has one", "parameters": {"type": "object"}}
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let tools = result["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert!(tools[0]["function"].get("description").is_none());
    assert_eq!(tools[1]["function"]["description"], "Has one");
}

#[test]
fn responses_request_to_chat_defaults_null_tool_parameters() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "name": "codex_app__automation_update",
            "description": "Update an automation.",
            "parameters": null
        }],
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert_eq!(
        result["tools"][0]["function"]["parameters"],
        json!({"type": "object", "properties": {}})
    );
}

#[test]
fn responses_request_to_chat_defaults_nested_null_tool_parameters() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "function": {
                "name": "codex_app__automation_update",
                "description": "Update an automation.",
                "parameters": null
            }
        }],
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert_eq!(
        result["tools"][0]["function"]["parameters"],
        json!({"type": "object", "properties": {}})
    );
}

#[test]
fn responses_request_to_chat_defaults_nested_missing_tool_parameters() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "function": {
                "name": "codex_app__automation_update",
                "description": "Update an automation."
            }
        }],
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert_eq!(
        result["tools"][0]["function"]["parameters"],
        json!({"type": "object", "properties": {}})
    );
}

#[test]
fn responses_request_to_chat_normalizes_explicit_null_tool_parameter_type() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "name": "search",
            "parameters": {
                "type": null,
                "properties": {
                    "query": {"type": "string"}
                },
                "required": ["query"]
            }
        }],
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();
    let parameters = &result["tools"][0]["function"]["parameters"];

    assert_eq!(parameters["type"], "object");
    assert_eq!(parameters["properties"]["query"]["type"], "string");
    assert_eq!(parameters["required"], json!(["query"]));
}

#[test]
fn responses_request_to_chat_normalizes_null_required_and_preserves_closed_schema() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "name": "search",
            "parameters": {
                "type": "object",
                "properties": {"query": {"type": "string"}},
                "required": null,
                "additionalProperties": false
            }
        }],
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();
    let parameters = &result["tools"][0]["function"]["parameters"];

    assert_eq!(parameters["required"], json!([]));
    assert_eq!(parameters["additionalProperties"], json!(false));
    assert_eq!(parameters["properties"]["query"]["type"], json!("string"));
}

#[test]
fn responses_request_to_chat_adds_required_for_closed_nested_schemas() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "name": "inspect",
            "parameters": {
                "type": "object",
                "properties": {
                    "options": {
                        "type": "object",
                        "properties": {"verbose": {"type": "boolean"}},
                        "additionalProperties": false
                    },
                    "entries": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {"id": {"type": "string"}},
                            "required": null,
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["options", "entries"]
            }
        }],
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();
    let parameters = &result["tools"][0]["function"]["parameters"];

    assert_eq!(parameters["properties"]["options"]["required"], json!([]));
    assert_eq!(
        parameters["properties"]["options"]["additionalProperties"],
        json!(false)
    );
    assert_eq!(
        parameters["properties"]["entries"]["items"]["required"],
        json!([])
    );
    assert_eq!(
        parameters["properties"]["entries"]["items"]["additionalProperties"],
        json!(false)
    );
}

#[test]
fn responses_request_to_chat_sanitizes_schema_combinators_and_defs() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "name": "choose",
            "parameters": {
                "type": "object",
                "oneOf": [{
                    "type": "object",
                    "required": null,
                    "additionalProperties": false
                }],
                "$defs": {
                    "payload": {
                        "type": "object",
                        "required": null,
                        "additionalProperties": false
                    }
                }
            }
        }],
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();
    let parameters = &result["tools"][0]["function"]["parameters"];

    assert_eq!(parameters["oneOf"][0]["required"], json!([]));
    assert_eq!(parameters["oneOf"][0]["additionalProperties"], json!(false));
    assert_eq!(parameters["$defs"]["payload"]["required"], json!([]));
    assert_eq!(
        parameters["$defs"]["payload"]["additionalProperties"],
        json!(false)
    );
}

#[test]
fn responses_request_to_chat_preserves_valid_and_unconstrained_schemas() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "name": "lookup",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "default": {"required": null}
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        }, {
            "type": "function",
            "name": "open_lookup",
            "parameters": {
                "type": "object",
                "properties": {"query": {"type": "string"}}
            }
        }],
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();
    assert_eq!(
        result["tools"][0]["function"]["parameters"],
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "default": {"required": null}
                }
            },
            "required": ["query"],
            "additionalProperties": false
        })
    );
    assert_eq!(
        result["tools"][1]["function"]["parameters"],
        json!({
            "type": "object",
            "properties": {"query": {"type": "string"}}
        })
    );
}

#[test]
fn responses_request_to_chat_defaults_top_level_one_of_tool_parameters_to_object() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "name": "lookup",
            "parameters": {
                "oneOf": [
                    {
                        "type": "object",
                        "properties": {"id": {"type": "string"}}
                    },
                    {
                        "type": "object",
                        "properties": {"slug": {"type": "string"}}
                    }
                ]
            }
        }],
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();
    let parameters = &result["tools"][0]["function"]["parameters"];

    assert_eq!(parameters["type"], "object");
    assert_eq!(
        parameters["oneOf"],
        json!([
            {
                "type": "object",
                "properties": {"id": {"type": "string"}}
            },
            {
                "type": "object",
                "properties": {"slug": {"type": "string"}}
            }
        ])
    );
}

#[test]
fn responses_request_to_chat_exposes_tool_search_and_loaded_namespace_tools() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{"type": "tool_search"}],
        "input": [
            {
                "type": "tool_search_call",
                "call_id": "call_tool_search_1",
                "status": "completed",
                "execution": "client",
                "arguments": {"query": "Gmail search emails", "limit": 5}
            },
            {
                "type": "tool_search_output",
                "call_id": "call_tool_search_1",
                "status": "completed",
                "execution": "client",
                "tools": [{
                    "type": "namespace",
                    "name": "mcp__codex_apps__gmail",
                    "description": "Find and reference emails from your inbox.",
                    "tools": [{
                        "type": "function",
                        "name": "_search_emails",
                        "description": "Search Gmail for emails matching a query.",
                        "strict": false,
                        "parameters": {
                            "type": "object",
                            "properties": {
                                "query": {"type": "string"},
                                "max_results": {"type": "integer"}
                            },
                            "required": ["query"]
                        }
                    }]
                }]
            },
            {
                "type": "message",
                "role": "user",
                "content": "Search unread inbox mail."
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let tools = result["tools"].as_array().unwrap();
    let tool_names = tools
        .iter()
        .filter_map(|tool| tool.pointer("/function/name").and_then(|v| v.as_str()))
        .collect::<Vec<_>>();

    assert!(tool_names.contains(&"tool_search"));
    assert!(tool_names.contains(&"mcp__codex_apps__gmail___search_emails"));
    assert_eq!(
        result["messages"][0]["tool_calls"][0]["function"]["name"],
        "tool_search"
    );
    assert_eq!(result["messages"][1]["role"], "tool");
    assert_eq!(result["messages"][1]["tool_call_id"], "call_tool_search_1");
    assert!(result["messages"][1]["content"]
        .as_str()
        .unwrap()
        .contains("mcp__codex_apps__gmail"));
}

#[test]
fn responses_request_to_chat_maps_custom_tool_and_choice() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "custom",
            "name": "apply_patch",
            "description": "Apply a patch to files."
        }],
        "tool_choice": {"type": "custom", "name": "apply_patch"},
        "input": [{
            "type": "custom_tool_call",
            "id": "ctc_1",
            "call_id": "call_patch",
            "name": "apply_patch",
            "input": "*** Begin Patch\n*** End Patch"
        }]
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert_eq!(result["tools"][0]["function"]["name"], "apply_patch");
    assert_eq!(
        result["tools"][0]["function"]["parameters"]["required"][0],
        "input"
    );
    assert_eq!(result["tool_choice"]["function"]["name"], "apply_patch");
    assert_eq!(
        result["messages"][0]["tool_calls"][0]["function"]["arguments"],
        r#"{"input":"*** Begin Patch\n*** End Patch"}"#
    );
}

#[test]
fn responses_request_to_chat_preserves_custom_tool_metadata_in_description() {
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "custom",
            "name": "apply_patch",
            "description": "Use the `apply_patch` tool to edit files. This is a FREEFORM tool, so do not wrap the patch in JSON.",
            "format": {
                "type": "grammar",
                "syntax": "lark",
                "definition": "start: begin_patch hunk+ end_patch"
            }
        }]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let description = result["tools"][0]["function"]["description"]
        .as_str()
        .unwrap();

    assert!(description.starts_with("Original tool definition:"));
    assert!(!description.contains("Original Codex tool definition"));
    assert!(description.contains("\"type\":\"custom\""));
    assert!(description.contains("\"format\":"));
    assert!(description.contains("\"syntax\":\"lark\""));
}

#[test]
fn responses_request_to_chat_uses_provider_reasoning_effort_for_deepseek_model() {
    let input = json!({
        "model": "deepseek-v4-pro",
        "input": "hello",
        "reasoning": {"effort": "xhigh"}
    });
    let config = CodexChatReasoningConfig {
        supports_thinking: Some(true),
        supports_effort: Some(true),
        thinking_param: Some("thinking".to_string()),
        effort_param: Some("reasoning_effort".to_string()),
        effort_value_mode: Some("deepseek".to_string()),
        output_format: Some("reasoning_content".to_string()),
        effort_levels: None,
    };

    let result = responses_to_chat_completions_with_reasoning(input, Some(&config)).unwrap();

    assert_eq!(result["thinking"]["type"], "enabled");
    assert_eq!(result["reasoning_effort"], "max");
}

#[test]
fn chat_usage_to_responses_usage_maps_deepseek_cache_hit_tokens() {
    // DeepSeek Chat 的文档化缓存命中字段也要进 Responses 的
    // input_tokens_details（issue #6073 关联）：当上游只发该字段、不镜像
    // prompt_tokens_details.cached_tokens 时（如部分中转），少了这个兜底，
    // 路由模式下合成的 response.completed 里 cached_tokens 为 0，
    // Codex 侧会话记录与本地日志都拿不到缓存命中。
    let usage = json!({
        "prompt_tokens": 1000,
        "completion_tokens": 100,
        "total_tokens": 1100,
        "prompt_cache_hit_tokens": 600,
        "prompt_cache_miss_tokens": 400
    });

    let result = chat_usage_to_responses_usage(Some(&usage));
    assert_eq!(result["input_tokens"], 1000);
    assert_eq!(result["output_tokens"], 100);
    assert_eq!(result["input_tokens_details"]["cached_tokens"], 600);
    assert_eq!(result["input_tokens_details"]["cache_write_tokens"], 0);
}

#[test]
fn responses_request_to_chat_maps_openrouter_to_native_reasoning_object() {
    // OpenRouter 平台形态：原生 reasoning:{effort} 对象 + "openrouter" 值映射
    // （与 infer_aggregator_platform_config 推断出的配置保持一致）。
    let config = CodexChatReasoningConfig {
        supports_thinking: Some(false),
        supports_effort: Some(true),
        thinking_param: Some("none".to_string()),
        effort_param: Some("reasoning.effort".to_string()),
        effort_value_mode: Some("openrouter".to_string()),
        output_format: Some("auto".to_string()),
        effort_levels: None,
    };

    // max 不在 OpenRouter 枚举内（见 openclaw#77350），必须钳成 xhigh，
    // 且写进原生 reasoning 对象，而非顶层 reasoning_effort 别名。
    let input = json!({
        "model": "deepseek/deepseek-chat-v3.1",
        "input": "hello",
        "reasoning": {"effort": "max"}
    });
    let result = responses_to_chat_completions_with_reasoning(input, Some(&config)).unwrap();

    assert_eq!(result["reasoning"]["effort"], "xhigh");
    assert!(result.get("reasoning_effort").is_none());
    // thinking_param=none：即使 supports_effort 把 supports_thinking 带成 true，
    // 也不写任何 thinking 字段（OpenRouter 不认 thinking:{type}）。
    assert!(result.get("thinking").is_none());

    // 合法档位原样透传。
    let input_high = json!({
        "model": "deepseek/deepseek-chat-v3.1",
        "input": "hello",
        "reasoning": {"effort": "high"}
    });
    let result_high =
        responses_to_chat_completions_with_reasoning(input_high, Some(&config)).unwrap();
    assert_eq!(result_high["reasoning"]["effort"], "high");
    assert!(result_high.get("reasoning_effort").is_none());
}
