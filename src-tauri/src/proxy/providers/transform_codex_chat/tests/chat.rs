#![cfg(test)]
use super::*;

#[test]
fn compat_stream_preserves_reasoning_segment_whitespace_after_dedup() {
    let pending = "first paragraph\n\n    keep_indent  \n\nlast paragraph";
    for (existing, expected) in [
        (
            "context",
            "context\n\nfirst paragraph\n\n    keep_indent  \n\nlast paragraph",
        ),
        ("first paragraph", pending),
        (
            "first paragraph\n\nlast paragraph",
            "first paragraph\n\nlast paragraph\n\n    keep_indent  ",
        ),
    ] {
        let mut call = test_function_call("call_read");
        call["reasoning_content"] = json!(pending);
        let result = convert_test_input(vec![
            json!({
                "role": "assistant",
                "content": "Reading the file now.",
                "reasoning_content": existing
            }),
            call,
        ]);

        assert_eq!(message_roles(&result), vec!["assistant"]);
        assert_eq!(
            result["messages"][0]["reasoning_content"], expected,
            "existing reasoning: {existing:?}"
        );
    }
}

#[test]
fn compat_stream_coalesced_calls_keep_reasoning_placeholder() {
    let result = convert_test_input(vec![
        json!({"role": "assistant", "content": "Reading the file now."}),
        test_function_call("call_read"),
    ]);

    assert_eq!(message_roles(&result), vec!["assistant"]);
    assert_eq!(result["messages"][0]["content"], "Reading the file now.");
    assert_eq!(result["messages"][0]["tool_calls"][0]["id"], "call_read");
    assert_eq!(result["messages"][0]["reasoning_content"], "tool call");
}

#[test]
fn compat_stream_coalescing_preserves_user_tool_media_and_batch_boundaries() {
    let commentary = json!({"role": "assistant", "content": "Next step."});
    let user_boundary = convert_test_input(vec![
        commentary.clone(),
        json!({"role": "user", "content": "Use the other file."}),
        test_function_call("call_next"),
    ]);
    assert_eq!(
        message_roles(&user_boundary),
        vec!["assistant", "user", "assistant"]
    );
    assert!(user_boundary["messages"][0].get("tool_calls").is_none());
    assert_eq!(
        user_boundary["messages"][2]["tool_calls"][0]["id"],
        "call_next"
    );

    for media in [false, true] {
        let output = if media {
            json!([{"type": "input_image", "image_url": "https://example.com/tool.png"}])
        } else {
            json!("first result")
        };
        let result = convert_test_input(vec![
            commentary.clone(),
            test_function_call("call_first"),
            test_function_output("call_first", output),
            test_function_call("call_next"),
        ]);
        let expected_roles = if media {
            vec!["assistant", "tool", "user", "assistant"]
        } else {
            vec!["assistant", "tool", "assistant"]
        };
        assert_eq!(message_roles(&result), expected_roles);
        let messages = result_messages(&result);
        assert_eq!(messages[0]["tool_calls"].as_array().unwrap().len(), 1);
        assert_eq!(messages[0]["tool_calls"][0]["id"], "call_first");
        assert_eq!(messages.last().unwrap()["tool_calls"][0]["id"], "call_next");
        if media {
            assert_eq!(
                messages[2]["content"][1]["image_url"]["url"],
                "https://example.com/tool.png"
            );
        }
    }

    let separate_batches = convert_test_input(vec![
        commentary,
        test_function_call("call_first"),
        json!({"type": "future_metadata", "value": 1}),
        test_function_call("call_next"),
        test_function_output("call_first", json!("first result")),
        test_function_output("call_next", json!("next result")),
    ]);
    assert_eq!(
        message_roles(&separate_batches),
        vec!["assistant", "assistant", "tool", "tool"]
    );
    for (index, id) in [(0, "call_first"), (1, "call_next")] {
        assert_eq!(
            separate_batches["messages"][index]["tool_calls"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            separate_batches["messages"][index]["tool_calls"][0]["id"],
            id
        );
    }
}

#[test]
fn responses_request_to_chat_clamps_only_residual_base64ish_strings() {
    let data_url = large_test_image_data_url();
    let long_text = format!("{}end", "ordinary OCR text with spaces. ".repeat(3_500));
    let residual_base64 = "A".repeat(20_000);
    let encoded_output = json!([
        {"type": "input_image", "image_url": data_url.clone()},
        {"type": "text", "text": long_text.clone()},
        {"type": "video", "data": residual_base64}
    ])
    .to_string();
    let result = convert_test_input(vec![
        test_function_call("call_clamp"),
        test_function_output("call_clamp", json!(encoded_output)),
    ]);
    let tool_content_text = result["messages"][1]["content"].as_str().unwrap();
    let tool_content: Value = serde_json::from_str(tool_content_text).unwrap();

    assert_eq!(tool_content[1]["text"], long_text);
    assert!(tool_content[2]["data"]
        .as_str()
        .unwrap()
        .starts_with("[fyagent: omitted 20000 bytes]"));
    assert!(!tool_content_text.contains(&data_url));
    assert!(!tool_content_text.contains("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"));
}

#[test]
fn responses_request_to_chat_media_conversion_is_deterministic() {
    let input = json!({
        "model": "kimi-k3",
        "input": [
            test_function_call("call_repeat"),
            test_function_output(
                "call_repeat",
                json!({
                    "content": [{
                        "type": "input_image",
                        "image_url": large_test_image_data_url()
                    }]
                })
            )
        ]
    });

    let first = responses_to_chat_completions(input.clone()).unwrap();
    let second = responses_to_chat_completions(input).unwrap();

    assert_eq!(first, second);
}

#[test]
fn chat_usage_to_responses_includes_required_input_token_details() {
    let usage = json!({
        "prompt_tokens": 13,
        "completion_tokens": 245,
        "total_tokens": 258,
        "prompt_tokens_details": { "cached_tokens": 0 }
    });

    let converted = chat_usage_to_responses_usage(Some(&usage));
    assert_eq!(
        converted["input_tokens_details"],
        json!({ "cached_tokens": 0 })
    );

    let fallback = chat_usage_to_responses_usage(None);
    assert_eq!(
        fallback["input_tokens_details"],
        json!({ "cached_tokens": 0 })
    );
}

#[test]
fn chat_usage_to_responses_resolves_cache_read_precedence() {
    let direct_cache_usage = json!({
        "prompt_tokens": 100,
        "completion_tokens": 5,
        "prompt_tokens_details": { "cached_tokens": 0 },
        "cache_read_input_tokens": 40
    });
    let converted = chat_usage_to_responses_usage(Some(&direct_cache_usage));
    assert_eq!(converted["input_tokens_details"]["cached_tokens"], 40);
    assert_eq!(converted["cache_read_input_tokens"], 40);

    let direct_zero = json!({
        "prompt_tokens_details": { "cached_tokens": 12 },
        "cache_read_input_tokens": 0
    });
    let converted = chat_usage_to_responses_usage(Some(&direct_zero));
    assert_eq!(converted["input_tokens_details"]["cached_tokens"], 0);
    assert_eq!(converted["cache_read_input_tokens"], 0);

    let invalid_direct = json!({
        "prompt_tokens_details": { "cached_tokens": 12 },
        "cache_read_input_tokens": "invalid"
    });
    let converted = chat_usage_to_responses_usage(Some(&invalid_direct));
    assert_eq!(converted["input_tokens_details"]["cached_tokens"], 12);
    assert!(converted.get("cache_read_input_tokens").is_none());

    let invalid_prompt_details = json!({
        "prompt_tokens_details": { "cached_tokens": "invalid" },
        "input_tokens_details": { "cached_tokens": 7 }
    });
    let converted = chat_usage_to_responses_usage(Some(&invalid_prompt_details));
    assert_eq!(converted["input_tokens_details"]["cached_tokens"], 7);
}

#[test]
fn chat_response_to_responses_maps_text_tool_calls_and_usage() {
    let input = json!({
        "id": "chatcmpl_1",
        "object": "chat.completion",
        "created": 123,
        "model": "gpt-5.4",
        "choices": [{
            "message": {
                "role": "assistant",
                "reasoning_content": "I should check the weather before answering.",
                "content": "Let me check.",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {
                        "name": "get_weather",
                        "arguments": "{\"city\":\"Tokyo\"}"
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {
            "prompt_tokens": 10,
            "completion_tokens": 5,
            "total_tokens": 15,
            "prompt_tokens_details": {"cached_tokens": 3, "cache_write_tokens": 2}
        }
    });

    let result = chat_completion_to_response(input).unwrap();

    assert_eq!(result["id"], "resp_chatcmpl_1");
    assert_eq!(result["status"], "completed");
    assert_eq!(result["output"][0]["type"], "reasoning");
    assert_eq!(
        result["output"][0]["summary"][0]["text"],
        "I should check the weather before answering."
    );
    assert_eq!(result["output"][1]["type"], "message");
    assert_eq!(result["output"][1]["content"][0]["text"], "Let me check.");
    assert_eq!(result["output"][2]["type"], "function_call");
    assert_eq!(result["output"][2]["call_id"], "call_1");
    assert_eq!(
        result["output"][2]["reasoning_content"],
        "I should check the weather before answering."
    );
    assert_eq!(result["usage"]["input_tokens"], 10);
    assert_eq!(result["usage"]["output_tokens"], 5);
    assert_eq!(result["usage"]["input_tokens_details"]["cached_tokens"], 3);
    assert_eq!(
        result["usage"]["input_tokens_details"]["cache_write_tokens"],
        2
    );
}

#[test]
fn chat_response_to_responses_restores_loaded_namespace_tool_call() {
    let request = json!({
        "model": "gpt-5.4",
        "tools": [{"type": "tool_search"}],
        "input": [{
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
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "query": {"type": "string"},
                            "label_ids": {"type": "array", "items": {"type": "string"}},
                            "max_results": {"type": "integer"}
                        }
                    }
                }]
            }]
        }]
    });
    let context = build_codex_tool_context_from_request(&request);
    let chat = json!({
        "id": "chatcmpl_gmail",
        "object": "chat.completion",
        "created": 123,
        "model": "gpt-5.4",
        "choices": [{
            "message": {
                "role": "assistant",
                "tool_calls": [{
                    "id": "call_gmail",
                    "type": "function",
                    "function": {
                        "name": "mcp__codex_apps__gmail___search_emails",
                        "arguments": "{\"query\":\"-in:spam -in:trash\",\"label_ids\":[\"UNREAD\"],\"max_results\":5}"
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    let result = chat_completion_to_response_with_context(chat, &context).unwrap();

    assert_eq!(result["output"][0]["type"], "function_call");
    assert_eq!(result["output"][0]["call_id"], "call_gmail");
    assert_eq!(result["output"][0]["namespace"], "mcp__codex_apps__gmail");
    assert_eq!(result["output"][0]["name"], "_search_emails");
    assert_eq!(
        result["output"][0]["arguments"],
        r#"{"label_ids":["UNREAD"],"max_results":5,"query":"-in:spam -in:trash"}"#
    );
}

#[test]
fn chat_response_to_responses_restores_tool_search_call() {
    let request = json!({
        "model": "gpt-5.4",
        "tools": [{"type": "tool_search"}],
        "input": "Find tools."
    });
    let context = build_codex_tool_context_from_request(&request);
    let chat = json!({
        "id": "chatcmpl_tool_search",
        "object": "chat.completion",
        "created": 123,
        "model": "gpt-5.4",
        "choices": [{
            "message": {
                "role": "assistant",
                "tool_calls": [{
                    "id": "call_tool_search_1",
                    "type": "function",
                    "function": {
                        "name": "tool_search",
                        "arguments": "{\"query\":\"Gmail search emails\",\"limit\":10}"
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    let result = chat_completion_to_response_with_context(chat, &context).unwrap();

    assert_eq!(result["output"][0]["type"], "tool_search_call");
    assert_eq!(result["output"][0]["call_id"], "call_tool_search_1");
    assert_eq!(result["output"][0]["execution"], "client");
    assert_eq!(
        result["output"][0]["arguments"]["query"],
        "Gmail search emails"
    );
    assert_eq!(result["output"][0]["arguments"]["limit"], 10);
}

#[test]
fn chat_response_to_responses_restores_custom_tool_call() {
    let request = json!({
        "model": "gpt-5.4",
        "tools": [{"type": "custom", "name": "apply_patch"}],
        "input": "Patch it."
    });
    let context = build_codex_tool_context_from_request(&request);
    let chat = json!({
        "id": "chatcmpl_custom",
        "object": "chat.completion",
        "created": 123,
        "model": "gpt-5.4",
        "choices": [{
            "message": {
                "role": "assistant",
                "tool_calls": [{
                    "id": "call_patch",
                    "type": "function",
                    "function": {
                        "name": "apply_patch",
                        "arguments": "{\"input\":\"*** Begin Patch\\n*** End Patch\"}"
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    let result = chat_completion_to_response_with_context(chat, &context).unwrap();

    assert_eq!(result["output"][0]["type"], "custom_tool_call");
    assert_eq!(result["output"][0]["id"], "ctc_call_patch");
    assert_eq!(result["output"][0]["call_id"], "call_patch");
    assert_eq!(result["output"][0]["name"], "apply_patch");
    assert_eq!(
        result["output"][0]["input"],
        "*** Begin Patch\n*** End Patch"
    );
}

/// #4341（非流式路径）：丢弃后一个工具调用都不剩时，必须如实报错，
/// 而不是返回一个 Codex 会当成正常完成的空壳回合。
#[test]
fn chat_response_with_only_unnamed_tool_call_is_an_error() {
    let chat = json!({
        "id": "chatcmpl_drop",
        "object": "chat.completion",
        "created": 123,
        "model": "kimi-k3",
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "让我继续处理这个文件",
                "tool_calls": [{
                    "id": "call_bad",
                    "type": "function",
                    "function": {"arguments": "{}"}
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    let err =
        chat_completion_to_response_with_context(chat, &CodexToolContext::default()).unwrap_err();
    assert!(matches!(err, ProxyError::TransformError(_)));
    assert!(err.to_string().contains("without a function name"));
}

/// 只要还剩下一个合法工具调用，Codex 本来就会继续，行为保持不变。
#[test]
fn chat_response_keeps_valid_tool_call_beside_unnamed_one() {
    let chat = json!({
        "id": "chatcmpl_mixed",
        "object": "chat.completion",
        "created": 123,
        "model": "kimi-k3",
        "choices": [{
            "message": {
                "role": "assistant",
                "tool_calls": [
                    {"id": "call_bad", "type": "function", "function": {"arguments": "{}"}},
                    {
                        "id": "call_good",
                        "type": "function",
                        "function": {"name": "exec_command", "arguments": "{\"cmd\":\"ls\"}"}
                    }
                ]
            },
            "finish_reason": "tool_calls"
        }]
    });

    let result =
        chat_completion_to_response_with_context(chat, &CodexToolContext::default()).unwrap();
    let output = result["output"].as_array().unwrap();

    assert_eq!(output.len(), 1);
    assert_eq!(output[0]["name"], "exec_command");
    assert_eq!(output[0]["call_id"], "call_good");
    assert_eq!(result["status"], "completed");
}

/// legacy `function_call` 形态同样受判据保护。
#[test]
fn chat_response_with_unnamed_legacy_function_call_is_an_error() {
    let chat = json!({
        "id": "chatcmpl_legacy",
        "object": "chat.completion",
        "created": 123,
        "model": "kimi-k3",
        "choices": [{
            "message": {
                "role": "assistant",
                "function_call": {"id": "call_legacy", "arguments": "{}"}
            },
            "finish_reason": "function_call"
        }]
    });

    let err =
        chat_completion_to_response_with_context(chat, &CodexToolContext::default()).unwrap_err();
    assert!(matches!(err, ProxyError::TransformError(_)));
}

/// `finish_reason=length` 是截断，不是"上游发了畸形数据"——归因必须保持
/// incomplete，不能报成 tool_call_dropped。
#[test]
fn chat_response_truncated_stays_incomplete_instead_of_error() {
    let chat = json!({
        "id": "chatcmpl_trunc",
        "object": "chat.completion",
        "created": 123,
        "model": "kimi-k3",
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "我来看看",
                "tool_calls": [{
                    "id": "call_cut",
                    "type": "function",
                    "function": {"arguments": "{\"pa"}
                }]
            },
            "finish_reason": "length"
        }]
    });

    let result =
        chat_completion_to_response_with_context(chat, &CodexToolContext::default()).unwrap();
    assert_eq!(result["status"], "incomplete");
    assert_eq!(result["incomplete_details"]["reason"], "max_output_tokens");
}

/// 纯空白函数名必须与空名同等对待，否则会伪装成"本回合还有工具调用"。
#[test]
fn chat_response_whitespace_only_tool_name_is_an_error() {
    let chat = json!({
        "id": "chatcmpl_ws",
        "object": "chat.completion",
        "created": 123,
        "model": "kimi-k3",
        "choices": [{
            "message": {
                "role": "assistant",
                "tool_calls": [{
                    "id": "call_ws",
                    "type": "function",
                    "function": {"name": "   ", "arguments": "{}"}
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    let err =
        chat_completion_to_response_with_context(chat, &CodexToolContext::default()).unwrap_err();
    assert!(matches!(err, ProxyError::TransformError(_)));
}

/// 纯文本回合（从未出现工具调用）不受判据影响。
#[test]
fn chat_response_text_only_still_completes() {
    let chat = json!({
        "id": "chatcmpl_text",
        "object": "chat.completion",
        "created": 123,
        "model": "kimi-k3",
        "choices": [{
            "message": {"role": "assistant", "content": "完成了"},
            "finish_reason": "stop"
        }]
    });

    let result =
        chat_completion_to_response_with_context(chat, &CodexToolContext::default()).unwrap();
    assert_eq!(result["status"], "completed");
}

#[test]
fn chat_response_to_responses_canonicalizes_json_string_tool_arguments() {
    let input = json!({
        "id": "chatcmpl_args",
        "object": "chat.completion",
        "created": 123,
        "model": "gpt-5.4",
        "choices": [{
            "message": {
                "role": "assistant",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {
                        "name": "lookup",
                        "arguments": "{ \"b\": 2, \"a\": 1 }"
                    }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });

    let result = chat_completion_to_response(input).unwrap();

    assert_eq!(result["output"][0]["type"], "function_call");
    assert_eq!(result["output"][0]["arguments"], r#"{"a":1,"b":2}"#);
}

#[test]
fn chat_response_to_responses_splits_inline_think_content() {
    let input = json!({
        "id": "chatcmpl_think",
        "object": "chat.completion",
        "created": 123,
        "model": "MiniMax-M2.7",
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "<think>\nI should answer with pong.\n</think>\n\npong"
            },
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 10,
            "completion_tokens": 20,
            "total_tokens": 30,
            "completion_tokens_details": {"reasoning_tokens": 18}
        }
    });

    let result = chat_completion_to_response(input).unwrap();

    assert_eq!(result["output"][0]["type"], "reasoning");
    assert_eq!(
        result["output"][0]["summary"][0]["text"],
        "I should answer with pong."
    );
    assert_eq!(result["output"][1]["type"], "message");
    assert_eq!(result["output"][1]["content"][0]["text"], "pong");
    assert_eq!(
        result["usage"]["output_tokens_details"]["reasoning_tokens"],
        18
    );
}

#[test]
fn chat_response_length_maps_to_incomplete_response() {
    let input = json!({
        "id": "chatcmpl_2",
        "model": "gpt-5.4",
        "choices": [{
            "message": {"role": "assistant", "content": "partial"},
            "finish_reason": "length"
        }]
    });

    let result = chat_completion_to_response(input).unwrap();

    assert_eq!(result["status"], "incomplete");
    assert_eq!(result["incomplete_details"]["reason"], "max_output_tokens");
}

#[test]
fn chat_error_to_response_error_normalizes_standard_openai_shape() {
    let input = json!({
        "error": {
            "message": "Invalid API key",
            "type": "invalid_request_error",
            "code": "invalid_api_key",
            "param": "api_key"
        }
    });

    let result = chat_error_to_response_error(Some(&input));

    assert_eq!(result["error"]["message"], "Invalid API key");
    assert_eq!(result["error"]["type"], "invalid_request_error");
    assert_eq!(result["error"]["code"], "invalid_api_key");
    assert_eq!(result["error"]["param"], "api_key");
}

#[test]
fn chat_error_to_response_error_normalizes_minimax_base_resp() {
    // MiniMax 把错误塞在 base_resp 里，code 是数字而不是字符串
    let input = json!({
        "base_resp": {
            "status_code": 2013,
            "status_msg": "invalid params, chat content has invalid message role: system"
        }
    });

    let result = chat_error_to_response_error(Some(&input));

    assert_eq!(
        result["error"]["message"],
        "invalid params, chat content has invalid message role: system"
    );
    assert_eq!(result["error"]["code"], 2013);
    // type 没有显式给出，应该回落到 upstream_error
    assert_eq!(result["error"]["type"], "upstream_error");
}

#[test]
fn chat_error_to_response_error_handles_plain_text_body() {
    let input = json!("Upstream timeout");

    let result = chat_error_to_response_error(Some(&input));

    assert_eq!(result["error"]["message"], "Upstream timeout");
    assert_eq!(result["error"]["type"], "upstream_error");
    assert!(result["error"]["code"].is_null());
    assert!(result["error"]["param"].is_null());
}

#[test]
fn chat_error_to_response_error_handles_missing_body() {
    let result = chat_error_to_response_error(None);

    assert_eq!(
        result["error"]["message"],
        "Upstream returned an empty error response"
    );
    assert_eq!(result["error"]["type"], "upstream_error");
}

#[test]
fn chat_error_to_response_error_falls_back_to_detail_field() {
    // 部分中转把错误塞在顶层 detail 字段（OpenAI 兼容层常见）
    let input = json!({
        "detail": "rate limit exceeded"
    });

    let result = chat_error_to_response_error(Some(&input));

    assert_eq!(result["error"]["message"], "rate limit exceeded");
    assert_eq!(result["error"]["type"], "upstream_error");
}

// Regression tests for tool_choice without tools guard
// https://github.com/farion1231/cc-switch/issues/3557

#[test]
fn responses_request_to_chat_drops_tool_choice_when_no_tools() {
    // When tools is absent from the request, tool_choice must be dropped
    // to avoid 503/400 from strict OpenAI-compatible upstreams.
    let input = json!({
        "model": "qwen3-7-max",
        "tool_choice": "auto",
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert!(
        result.get("tool_choice").is_none(),
        "tool_choice should be dropped when tools is absent"
    );
    assert!(result.get("tools").is_none(), "tools should be absent");
    assert_eq!(result["model"], "qwen3-7-max");
}
