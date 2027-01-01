#![cfg(test)]
use super::*;

#[test]
fn responses_request_to_chat_passes_explicit_none_through_for_openrouter() {
    // OpenRouter 原生 reasoning 对象支持显式关闭：effort=none 应忠实转发为
    // {"reasoning":{"effort":"none"}}，而非被吞掉——否则默认开思考的模型无法关闭，
    // 带来行为与成本偏差。
    let config = CodexChatReasoningConfig {
        supports_thinking: Some(false),
        supports_effort: Some(true),
        thinking_param: Some("none".to_string()),
        effort_param: Some("reasoning.effort".to_string()),
        effort_value_mode: Some("openrouter".to_string()),
        output_format: Some("auto".to_string()),
        effort_levels: None,
    };

    let input = json!({
        "model": "openai/gpt-5",
        "input": "hello",
        "reasoning": {"effort": "none"}
    });
    let result = responses_to_chat_completions_with_reasoning(input, Some(&config)).unwrap();

    assert_eq!(result["reasoning"]["effort"], "none");
    // none 不是 OpenAI 顶层 reasoning_effort 的合法枚举，不写顶层别名；也不写 thinking。
    assert!(result.get("reasoning_effort").is_none());
    assert!(result.get("thinking").is_none());
}

#[test]
fn responses_request_to_chat_drops_explicit_none_for_top_level_effort_provider() {
    // 对照：顶层 reasoning_effort 平台（DeepSeek/OpenAI 风格）的 effort 枚举不含 none，
    // 显式 none 不应透传成 reasoning_effort:"none"（会被上游拒），仅走 thinking 关闭路径。
    // 锁定「none 透传仅限 reasoning.effort 形态」的边界，防止回归。
    let config = CodexChatReasoningConfig {
        supports_thinking: Some(true),
        supports_effort: Some(true),
        thinking_param: Some("thinking".to_string()),
        effort_param: Some("reasoning_effort".to_string()),
        effort_value_mode: Some("deepseek".to_string()),
        output_format: Some("reasoning_content".to_string()),
        effort_levels: None,
    };

    let input = json!({
        "model": "deepseek-v4-pro",
        "input": "hello",
        "reasoning": {"effort": "none"}
    });
    let result = responses_to_chat_completions_with_reasoning(input, Some(&config)).unwrap();

    // thinking 关闭信号照发；但不写 reasoning_effort，也不写原生 reasoning 对象。
    assert_eq!(result["thinking"]["type"], "disabled");
    assert!(result.get("reasoning_effort").is_none());
    assert!(result.get("reasoning").is_none());
}

#[test]
fn responses_request_to_chat_clamps_zen_effort_to_model_declared_levels() {
    // OpenCode Zen 平台形态 + 逐模型档位钳制（表数据镜像 models.dev：glm-5.2
    // 仅声明 high|max）。锁定：统一并集映射会把 Codex 默认的 medium 发给只声明
    // high|max 的 glm-5.2（恰好是预设默认模型），严格校验的网关会报错；
    // 低档一律上钳到最近合法档，超出最高档（含 Codex 扩展档 ultra）取最高合法档。
    let config = CodexChatReasoningConfig {
        supports_thinking: Some(true),
        supports_effort: Some(true),
        thinking_param: Some("none".to_string()),
        effort_param: Some("reasoning_effort".to_string()),
        effort_value_mode: Some("zen".to_string()),
        output_format: Some("reasoning_content".to_string()),
        effort_levels: Some(vec!["high".to_string(), "max".to_string()]),
    };

    for (input_effort, expected) in [
        ("minimal", "high"),
        ("low", "high"),
        ("medium", "high"),
        ("high", "high"),
        ("xhigh", "max"),
        ("max", "max"),
        ("ultra", "max"),
    ] {
        let input = json!({
            "model": "glm-5.2",
            "input": "hello",
            "reasoning": {"effort": input_effort}
        });
        let result = responses_to_chat_completions_with_reasoning(input, Some(&config)).unwrap();
        assert_eq!(
            result["reasoning_effort"], expected,
            "effort={input_effort}"
        );
        // 写成顶层 reasoning_effort；不发任何 thinking 字段
        // （网关只认平台归一参数，不认厂商 thinking 形状）。
        assert!(result.get("thinking").is_none());
    }
}

#[test]
fn responses_request_to_chat_zen_preserves_low_when_model_declares_it() {
    // deepseek-v4-flash 声明 low|high|max：low 合法原样透传，medium 上钳 high，
    // xhigh 上钳 max——回归锁：旧 deepseek 厂商分支把非 max 一律归 high，
    // 逐模型钳制不得比那更差，也不得发出声明外的值。
    let config = CodexChatReasoningConfig {
        supports_thinking: Some(true),
        supports_effort: Some(true),
        thinking_param: Some("none".to_string()),
        effort_param: Some("reasoning_effort".to_string()),
        effort_value_mode: Some("zen".to_string()),
        output_format: Some("reasoning_content".to_string()),
        effort_levels: Some(vec![
            "low".to_string(),
            "high".to_string(),
            "max".to_string(),
        ]),
    };

    for (input_effort, expected) in [
        ("minimal", "low"),
        ("low", "low"),
        ("medium", "high"),
        ("xhigh", "max"),
    ] {
        let input = json!({
            "model": "deepseek-v4-flash",
            "input": "hello",
            "reasoning": {"effort": input_effort}
        });
        let result = responses_to_chat_completions_with_reasoning(input, Some(&config)).unwrap();
        assert_eq!(
            result["reasoning_effort"], expected,
            "effort={input_effort}"
        );
    }
}

#[test]
fn responses_request_to_chat_zen_single_level_model_clamps_everything_to_max() {
    // kimi-k3 仅声明 max（全模型交集不存在，统一映射覆盖不了它——必须逐模型）：
    // 任何请求档都钳到 max。
    let config = CodexChatReasoningConfig {
        supports_thinking: Some(true),
        supports_effort: Some(true),
        thinking_param: Some("none".to_string()),
        effort_param: Some("reasoning_effort".to_string()),
        effort_value_mode: Some("zen".to_string()),
        output_format: Some("reasoning_content".to_string()),
        effort_levels: Some(vec!["max".to_string()]),
    };

    for input_effort in ["minimal", "medium", "high", "max"] {
        let input = json!({
            "model": "kimi-k3",
            "input": "hello",
            "reasoning": {"effort": input_effort}
        });
        let result = responses_to_chat_completions_with_reasoning(input, Some(&config)).unwrap();
        assert_eq!(result["reasoning_effort"], "max", "effort={input_effort}");
    }
}

#[test]
fn responses_request_to_chat_omits_zen_effort_without_model_levels() {
    // 模型未在目录声明 effort（toggle/budget 型如 glm-5.1、qwen 系，或目录未收录）
    // → 完全不发 reasoning_effort，避免给严格校验的网关送无法核实的值。
    let config = CodexChatReasoningConfig {
        supports_thinking: Some(true),
        supports_effort: Some(true),
        thinking_param: Some("none".to_string()),
        effort_param: Some("reasoning_effort".to_string()),
        effort_value_mode: Some("zen".to_string()),
        output_format: Some("reasoning_content".to_string()),
        effort_levels: None,
    };

    let input = json!({
        "model": "glm-5.1",
        "input": "hello",
        "reasoning": {"effort": "medium"}
    });
    let result = responses_to_chat_completions_with_reasoning(input, Some(&config)).unwrap();

    assert!(result.get("reasoning_effort").is_none());
    assert!(result.get("thinking").is_none());
}

#[test]
fn responses_request_to_chat_maps_thinking_only_provider_without_effort() {
    let input = json!({
        "model": "kimi-k2.6",
        "input": "hello",
        "reasoning": {"effort": "high"}
    });
    let config = CodexChatReasoningConfig {
        supports_thinking: Some(true),
        supports_effort: Some(false),
        thinking_param: Some("thinking".to_string()),
        effort_param: Some("none".to_string()),
        effort_value_mode: None,
        output_format: Some("reasoning_content".to_string()),
        effort_levels: None,
    };

    let result = responses_to_chat_completions_with_reasoning(input, Some(&config)).unwrap();

    assert_eq!(result["thinking"]["type"], "enabled");
    assert!(result.get("reasoning_effort").is_none());
}

#[test]
fn responses_request_to_chat_maps_enable_thinking_provider() {
    let input = json!({
        "model": "qwen3-max",
        "input": "hello",
        "reasoning": {"effort": "medium"}
    });
    let config = CodexChatReasoningConfig {
        supports_thinking: Some(true),
        supports_effort: Some(false),
        thinking_param: Some("enable_thinking".to_string()),
        effort_param: Some("none".to_string()),
        effort_value_mode: None,
        output_format: Some("reasoning_content".to_string()),
        effort_levels: None,
    };

    let result = responses_to_chat_completions_with_reasoning(input, Some(&config)).unwrap();

    assert_eq!(result["enable_thinking"], true);
    assert!(result.get("reasoning_effort").is_none());
}

#[test]
fn chat_response_to_responses_extracts_reasoning_details() {
    let input = json!({
        "id": "chatcmpl_minimax",
        "object": "chat.completion",
        "created": 123,
        "model": "MiniMax-M2.7",
        "choices": [{
            "message": {
                "role": "assistant",
                "reasoning_details": [
                    {"type": "reasoning_text", "text": "Need to inspect the code."}
                ],
                "content": "Done"
            },
            "finish_reason": "stop"
        }]
    });

    let result = chat_completion_to_response(input).unwrap();

    assert_eq!(result["output"][0]["type"], "reasoning");
    assert_eq!(
        result["output"][0]["summary"][0]["text"],
        "Need to inspect the code."
    );
    assert_eq!(result["output"][1]["content"][0]["text"], "Done");
}

#[test]
fn responses_request_to_chat_normalizes_codex_internal_roles() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "message",
                "role": "developer",
                "content": [
                    {"type": "input_text", "text": "Follow project instructions."}
                ]
            },
            {
                "type": "message",
                "role": "latest_reminder",
                "content": "Keep the reply brief."
            },
            {
                "type": "message",
                "role": "unknown_codex_role",
                "content": "Fallback content."
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[0]["content"], "Follow project instructions.");
    assert_eq!(messages[1]["role"], "user");
    assert_eq!(messages[1]["content"], "Keep the reply brief.");
    assert_eq!(messages[2]["role"], "user");
    assert_eq!(messages[2]["content"], "Fallback content.");
}

#[test]
fn responses_request_to_chat_merges_mid_stream_system_into_head() {
    let input = json!({
        "model": "MiniMax-M2.7",
        "instructions": "You are Codex.",
        "input": [
            {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "Permissions block"}]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "AGENTS.md"}]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "你好"}]},
            {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "Collaboration Mode: Default"}]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "你好"}]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "你好"}]}
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    for (idx, msg) in messages.iter().enumerate() {
        let role = msg.get("role").and_then(|v| v.as_str()).unwrap();
        if idx == 0 {
            assert_eq!(role, "system", "first message must be system");
        } else {
            assert_ne!(
                role, "system",
                "no system role allowed past index 0 (got at {idx})"
            );
        }
    }

    let head_content = messages[0]["content"].as_str().unwrap();
    assert!(head_content.contains("You are Codex."));
    assert!(head_content.contains("Permissions block"));
    assert!(head_content.contains("Collaboration Mode: Default"));
}

#[test]
fn additional_tools_carrier_is_lifted_not_converted_to_a_message() {
    // Shape from #7451: Codex 0.154+ ships extra tools in an
    // `additional_tools` input carrier (role `developer`, no `content`).
    let input = json!({
        "model": "agnes-3.0-flash",
        "input": [
            {
                "type": "additional_tools",
                "id": "at_a8d5b9f5",
                "role": "developer",
                "tools": [
                    {
                        "type": "namespace",
                        "name": "functions",
                        "description": "",
                        "tools": [
                            {
                                "type": "function",
                                "name": "exec_command",
                                "description": "Run a shell command.",
                                "strict": false,
                                "parameters": {"type": "object", "properties": {"cmd": {"type": "string"}}, "required": ["cmd"]}
                            }
                        ]
                    },
                    {
                        "type": "function",
                        "name": "wait",
                        "description": "Waits on a yielded exec cell.",
                        "strict": false,
                        "parameters": {"type": "object", "properties": {"cell_id": {"type": "string"}}, "required": ["cell_id"]}
                    }
                ]
            },
            {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "You are Codex, a coding agent."}]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "你好"}]}
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    // The carrier is not a message: every emitted message must carry
    // real content, and the developer instruction must remain the only
    // system head.
    for (idx, message) in messages.iter().enumerate() {
        assert!(
            !matches!(message.get("content"), None | Some(Value::Null)),
            "messages[{idx}] lost its content: {message}"
        );
    }
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[0]["content"], "You are Codex, a coding agent.");
    assert_eq!(messages[1]["role"], "user");
    assert_eq!(messages[1]["content"], "你好");

    // The carried tools survive as flattened chat tools.
    let tool_names: Vec<&str> = result["tools"]
        .as_array()
        .expect("carried tools must be lifted into top-level tools")
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect();
    assert!(
        tool_names.contains(&"functions__exec_command"),
        "{tool_names:?}"
    );
    assert!(tool_names.contains(&"wait"), "{tool_names:?}");
}

#[test]
fn additional_tools_carrier_tools_dedup_against_top_level_tools() {
    let input = json!({
        "model": "m",
        "tools": [
            {"type": "function", "name": "wait", "description": "Top-level wait.", "parameters": {"type": "object", "properties": {}}}
        ],
        "input": [
            {
                "type": "additional_tools",
                "role": "developer",
                "tools": [
                    {"type": "function", "name": "wait", "description": "Carried wait.", "parameters": {"type": "object", "properties": {}}}
                ]
            },
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();

    let tools = result["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1, "duplicate carried tool must be dropped");
    assert_eq!(tools[0]["function"]["name"], "wait");
    assert_eq!(tools[0]["function"]["description"], "Top-level wait.");
}

#[test]
fn plain_developer_messages_convert_without_additional_tools_carrier() {
    // No carrier present: developer messages keep mapping to system and
    // no tools array is fabricated.
    let input = json!({
        "model": "m",
        "input": [
            {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "Instructions."}]},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[0]["content"], "Instructions.");
    assert_eq!(messages[1]["role"], "user");
    assert!(result.get("tools").is_none());
}

#[test]
fn collapse_system_messages_preserves_non_system_order() {
    let input = vec![
        json!({"role": "system", "content": "S1"}),
        json!({"role": "user", "content": "U1"}),
        json!({"role": "assistant", "content": "A1"}),
        json!({"role": "system", "content": "S2"}),
        json!({"role": "user", "content": "U2"}),
    ];
    let out = collapse_system_messages_to_head(input);

    assert_eq!(out.len(), 4);
    assert_eq!(out[0]["role"], "system");
    assert_eq!(out[0]["content"], "S1\n\nS2");
    assert_eq!(out[1]["content"], "U1");
    assert_eq!(out[2]["content"], "A1");
    assert_eq!(out[3]["content"], "U2");
}

#[test]
fn responses_request_to_chat_passes_reasoning_content_back_to_assistant_message() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "reasoning",
                "summary": [
                    {"type": "summary_text", "text": "Need to inspect the repo."}
                ]
            },
            {
                "type": "message",
                "role": "assistant",
                "content": [
                    {"type": "output_text", "text": "I will check the files."}
                ]
            },
            {
                "type": "message",
                "role": "user",
                "content": "Continue"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["content"], "I will check the files.");
    assert_eq!(
        messages[0]["reasoning_content"],
        "Need to inspect the repo."
    );
    assert_eq!(messages[1]["role"], "user");
    assert!(messages[1].get("reasoning_content").is_none());
}

#[test]
fn responses_request_to_chat_attaches_trailing_reasoning_to_previous_assistant() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "message",
                "role": "assistant",
                "content": "I checked the files."
            },
            {
                "type": "reasoning",
                "summary": [
                    {"type": "summary_text", "text": "The answer came from README."}
                ]
            },
            {
                "type": "message",
                "role": "user",
                "content": "Continue"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["content"], "I checked the files.");
    assert_eq!(
        messages[0]["reasoning_content"],
        "The answer came from README."
    );
    assert_eq!(messages[1]["role"], "user");
    assert!(messages[1].get("reasoning_content").is_none());
}

#[test]
fn responses_request_to_chat_keeps_embedded_assistant_reasoning() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "message",
                "role": "assistant",
                "reasoning_content": "I need to preserve thinking history.",
                "content": "Done."
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["content"], "Done.");
    assert_eq!(
        messages[0]["reasoning_content"],
        "I need to preserve thinking history."
    );
}

#[test]
fn responses_request_to_chat_preserves_trailing_reasoning_after_embedded_reasoning() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "message",
                "role": "assistant",
                "reasoning_content": "Embedded thought.",
                "content": "Done."
            },
            {
                "type": "reasoning",
                "summary": [
                    {"type": "summary_text", "text": "Trailing thought."}
                ]
            },
            {
                "type": "message",
                "role": "user",
                "content": "Continue"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["content"], "Done.");
    assert_eq!(
        messages[0]["reasoning_content"],
        "Embedded thought.\n\nTrailing thought."
    );
    assert_eq!(messages[1]["role"], "user");
    assert!(messages[1].get("reasoning_content").is_none());
}

#[test]
fn responses_request_to_chat_attaches_reasoning_to_tool_call_message() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "reasoning",
                "summary": "Need to read a file."
            },
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "read_file",
                "arguments": "{\"path\":\"README.md\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": "Readme content"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["reasoning_content"], "Need to read a file.");
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(messages[1]["role"], "tool");
}

#[test]
fn responses_request_to_chat_recovers_reasoning_from_function_call_item() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "read_file",
                "arguments": "{\"path\":\"README.md\"}",
                "reasoning_content": "Need to read a file."
            },
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": "Readme content"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(messages[0]["reasoning_content"], "Need to read a file.");
    assert_eq!(messages[1]["role"], "tool");
}

#[test]
fn responses_request_to_chat_injects_placeholder_reasoning_for_bare_tool_call() {
    // 历史恢复 miss 时，带 tool_calls 的 assistant 消息没有任何可用 reasoning，
    // 必须补占位，否则 kimi/Moonshot thinking 模型会拒绝整个请求。
    let input = json!({
        "model": "kimi-k2-thinking",
        "input": [
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "read_file",
                "arguments": "{\"path\":\"README.md\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": "Readme content"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(messages[0]["reasoning_content"], "tool call");
    assert_eq!(messages[1]["role"], "tool");
}

#[test]
fn responses_request_to_chat_attaches_trailing_reasoning_to_tool_call_message() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "read_file",
                "arguments": "{\"path\":\"README.md\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": "Readme content"
            },
            {
                "type": "reasoning",
                "summary": "Need to read a file."
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(messages[0]["reasoning_content"], "Need to read a file.");
    assert_eq!(messages[1]["role"], "tool");
}
