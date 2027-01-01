#![cfg(test)]
use super::*;

#[test]
fn responses_request_to_chat_attaches_reasoning_forward_to_following_assistant() {
    // 回归：reasoning 必须前向附挂到其后的 assistant 消息，不得回溯拼进
    // 上一条 assistant。此前多轮序列 [r1, m1, r2, m2] 中 r2 会被拼到 m1
    // 尾部、 m2 丢失 reasoning_content，思考型模型（kimi 等）因此中途"断片"。
    let input = json!({
        "model": "kimi-k2-thinking",
        "input": [
            {
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "first thought"}]
            },
            {
                "type": "message",
                "role": "assistant",
                "content": "First answer."
            },
            {
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "second thought"}]
            },
            {
                "type": "message",
                "role": "assistant",
                "content": "Second answer."
            },
            {
                "role": "user",
                "content": "Continue"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["content"], "First answer.");
    assert_eq!(messages[0]["reasoning_content"], "first thought");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "Second answer.");
    assert_eq!(messages[1]["reasoning_content"], "second thought");
    assert_eq!(messages[2]["role"], "user");
    assert!(messages[2].get("reasoning_content").is_none());
}

#[test]
fn responses_request_to_chat_keeps_reasoning_on_final_answer_after_tool_call() {
    // 回归（Kimi 契约）：[reasoning, function_call, output, reasoning, message]
    // 最后一个纯文本 assistant 必须保留自己的 reasoning_content，且该 reasoning
    // 不得被回溯拼进前面的 tool-call 消息（否则上游历史里 tool-call 消息的思考
    // 被污染、最终答复消息反而没有 reasoning_content）。
    let input = json!({
        "model": "kimi-k2-thinking",
        "input": [
            {
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "need to read a file"}]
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
            },
            {
                "type": "reasoning",
                "summary": [{"type": "summary_text", "text": "now I can answer"}]
            },
            {
                "type": "message",
                "role": "assistant",
                "content": "The file says hello."
            },
            {
                "role": "user",
                "content": "Continue"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(messages[0]["reasoning_content"], "need to read a file");
    assert_eq!(messages[1]["role"], "tool");
    assert_eq!(messages[2]["role"], "assistant");
    assert_eq!(messages[2]["content"], "The file says hello.");
    assert_eq!(messages[2]["reasoning_content"], "now I can answer");
    assert_eq!(messages[3]["role"], "user");
    assert!(messages[3].get("reasoning_content").is_none());
}

#[test]
fn responses_request_to_chat_keeps_multiple_tool_calls_adjacent_to_outputs() {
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
                "type": "function_call",
                "call_id": "call_2",
                "name": "list_files",
                "arguments": "{\"path\":\"src\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": "Readme content"
            },
            {
                "type": "function_call_output",
                "call_id": "call_2",
                "output": ["main.rs", "lib.rs"]
            },
            {
                "role": "user",
                "content": "Continue"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(messages.len(), 4);
    assert_eq!(messages[0]["role"], "assistant");
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(messages[0]["tool_calls"][1]["id"], "call_2");
    assert_eq!(messages[1]["role"], "tool");
    assert_eq!(messages[1]["tool_call_id"], "call_1");
    assert_eq!(messages[2]["role"], "tool");
    assert_eq!(messages[2]["tool_call_id"], "call_2");
    assert_eq!(messages[2]["content"], "[\"main.rs\",\"lib.rs\"]");
    assert_eq!(messages[3]["role"], "user");
}

#[test]
fn responses_request_to_chat_canonicalizes_json_string_tool_payloads() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "lookup",
                "arguments": "{ \"b\": 2, \"a\": 1 }"
            },
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": "{ \"z\": true, \"a\": [2, 1] }"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(
        messages[0]["tool_calls"][0]["function"]["arguments"],
        r#"{"a":1,"b":2}"#
    );
    assert_eq!(messages[1]["content"], r#"{"a":[2,1],"z":true}"#);
}

#[test]
fn responses_request_to_chat_preserves_plain_text_tool_output() {
    let input = json!({
        "model": "gpt-5.4",
        "input": [
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "read_file",
                "arguments": "not json"
            },
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": "plain text result"
            }
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(
        messages[0]["tool_calls"][0]["function"]["arguments"],
        "not json"
    );
    assert_eq!(messages[1]["content"], "plain text result");
}

#[test]
fn responses_request_to_chat_moves_tool_image_to_synthetic_user_message() {
    let data_url = large_test_image_data_url();
    let result = convert_test_input(vec![
        test_function_call("call_image"),
        test_function_output(
            "call_image",
            json!([
                {"type": "input_text", "text": "screenshot follows"},
                {"type": "input_image", "image_url": data_url.clone()}
            ]),
        ),
    ]);
    let messages = result_messages(&result);

    assert_eq!(message_roles(&result), vec!["assistant", "tool", "user"]);
    assert!(messages[1]["content"].is_string());
    let tool_content: Value =
        serde_json::from_str(messages[1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(tool_content[0]["text"], "screenshot follows");
    assert_eq!(tool_content[1]["type"], "text");
    assert_eq!(tool_content[1]["text"], TOOL_RESULT_MEDIA_MOVED_MARKER);
    assert!(!messages[1]["content"].as_str().unwrap().contains(&data_url));

    assert_eq!(
        messages[2]["content"][0]["text"],
        "[fyagent: media output of tool call call_image]"
    );
    assert_eq!(messages[2]["content"][1]["type"], "image_url");
    assert_eq!(messages[2]["content"][1]["image_url"]["url"], data_url);
}

#[test]
fn responses_request_to_chat_groups_parallel_media_after_all_tool_outputs() {
    let first_url = large_test_image_data_url();
    let second_payload = "MCP_TOOL_MEDIA_SENTINEL";
    let result = convert_test_input(vec![
        test_function_call("call_1"),
        test_function_call("call_2"),
        test_function_output(
            "call_1",
            json!({"type": "input_image", "image_url": first_url.clone()}),
        ),
        json!({
            "type": "reasoning",
            "summary": [{"type": "summary_text", "text": "keep outputs adjacent"}]
        }),
        test_function_output(
            "call_2",
            json!({
                "type": "image",
                "mimeType": "image/webp",
                "data": second_payload
            }),
        ),
    ]);
    let messages = result_messages(&result);

    assert_eq!(
        message_roles(&result),
        vec!["assistant", "tool", "tool", "user"]
    );
    assert_eq!(messages[0]["reasoning_content"], "keep outputs adjacent");
    assert_ne!(messages[0]["reasoning_content"], "tool call");
    assert_eq!(messages[1]["tool_call_id"], "call_1");
    assert_eq!(messages[2]["tool_call_id"], "call_2");
    assert!(messages[1]["content"].is_string());
    assert!(messages[2]["content"].is_string());
    assert!(!messages[1]["content"]
        .as_str()
        .unwrap()
        .contains(&first_url));
    assert!(!messages[2]["content"]
        .as_str()
        .unwrap()
        .contains(second_payload));
    assert_eq!(messages[3]["content"].as_array().unwrap().len(), 4);
    assert_eq!(
        messages[3]["content"][3]["image_url"]["url"],
        format!("data:image/webp;base64,{second_payload}")
    );
}

#[test]
fn responses_request_to_chat_flushes_media_before_next_tool_call_batch() {
    let result = convert_test_input(vec![
        test_function_call("call_1"),
        test_function_output(
            "call_1",
            json!({
                "type": "input_image",
                "image_url": large_test_image_data_url()
            }),
        ),
        test_function_call("call_2"),
        test_function_output("call_2", json!("second result")),
    ]);
    let messages = result_messages(&result);

    assert_eq!(
        message_roles(&result),
        vec!["assistant", "tool", "user", "assistant", "tool"]
    );
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(messages[3]["tool_calls"][0]["id"], "call_2");
    assert_eq!(messages[4]["tool_call_id"], "call_2");
}

#[test]
fn responses_request_to_chat_flushes_media_before_real_user_messages() {
    let boundaries = [
        json!({"type": "input_text", "text": "continue"}),
        json!({"type": "future_message", "role": "user", "content": "continue"}),
    ];

    for boundary in boundaries {
        let result = convert_test_input(vec![
            test_function_call("call_1"),
            test_function_output(
                "call_1",
                json!({
                    "type": "input_image",
                    "image_url": large_test_image_data_url()
                }),
            ),
            boundary,
        ]);
        let messages = result_messages(&result);

        assert_eq!(
            message_roles(&result),
            vec!["assistant", "tool", "user", "user"]
        );
        assert!(messages[2]["content"].is_array());
        assert_eq!(messages[3]["role"], "user");
    }
}

#[test]
fn responses_request_to_chat_handles_raw_data_url_thresholds() {
    let large = large_test_image_data_url();
    let large_result = convert_test_input(vec![
        test_function_call("call_large"),
        test_function_output("call_large", Value::String(large.clone())),
    ]);
    let large_messages = result_messages(&large_result);

    assert_eq!(
        message_roles(&large_result),
        vec!["assistant", "tool", "user"]
    );
    assert_eq!(large_messages[1]["content"], TOOL_RESULT_MEDIA_MOVED_MARKER);
    assert_eq!(large_messages[2]["content"][1]["image_url"]["url"], large);

    let small = "data:image/png;base64,YWJj";
    let small_result = convert_test_input(vec![
        test_function_call("call_small"),
        test_function_output("call_small", json!(small)),
    ]);
    assert_eq!(message_roles(&small_result), vec!["assistant", "tool"]);
    assert_eq!(small_result["messages"][1]["content"], small);
}

#[test]
fn responses_request_to_chat_maps_supported_structured_image_shapes() {
    let cases = vec![
        (
            json!({
                "type": "input_image",
                "image_url": {"url": "https://example.com/input.png"},
                "detail": "high"
            }),
            "https://example.com/input.png",
            Some("high"),
        ),
        (
            json!({
                "type": "image_url",
                "image_url": "https://example.com/chat-string.png"
            }),
            "https://example.com/chat-string.png",
            None,
        ),
        (
            json!({
                "type": "image_url",
                "image_url": {
                    "url": "https://example.com/chat-object.png",
                    "detail": "low"
                }
            }),
            "https://example.com/chat-object.png",
            Some("low"),
        ),
        (
            json!({"image_url": "data:image/gif;base64,LOOSE_SENTINEL"}),
            "data:image/gif;base64,LOOSE_SENTINEL",
            None,
        ),
        (
            json!({
                "type": "image",
                "source": {
                    "media_type": "image/jpeg",
                    "data": "ANTHROPIC_SENTINEL"
                }
            }),
            "data:image/jpeg;base64,ANTHROPIC_SENTINEL",
            None,
        ),
        (
            json!({
                "type": "image",
                "mimeType": "image/webp",
                "data": "MCP_SENTINEL"
            }),
            "data:image/webp;base64,MCP_SENTINEL",
            None,
        ),
    ];

    for (index, (output, expected_url, expected_detail)) in cases.into_iter().enumerate() {
        let call_id = format!("call_shape_{index}");
        let result = convert_test_input(vec![
            test_function_call(&call_id),
            test_function_output(&call_id, output),
        ]);
        let image = &result["messages"][2]["content"][1];

        assert_eq!(message_roles(&result), vec!["assistant", "tool", "user"]);
        assert_eq!(image["type"], "image_url");
        assert_eq!(image["image_url"]["url"], expected_url);
        match expected_detail {
            Some(detail) => assert_eq!(image["image_url"]["detail"], detail),
            None => assert!(image["image_url"].get("detail").is_none()),
        }
    }
}

#[test]
fn responses_request_to_chat_extracts_media_from_json_string_and_content_wrapper() {
    let output = json!({
        "content": [
            {"type": "input_text", "text": "MCP response"},
            {
                "type": "image",
                "mimeType": "image/png",
                "data": "STRING_MCP_SENTINEL"
            }
        ]
    })
    .to_string();
    let result = convert_test_input(vec![
        test_function_call("call_string"),
        test_function_output("call_string", Value::String(output)),
    ]);
    let messages = result_messages(&result);

    assert_eq!(message_roles(&result), vec!["assistant", "tool", "user"]);
    let tool_content: Value =
        serde_json::from_str(messages[1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(tool_content["content"][0]["text"], "MCP response");
    assert_eq!(
        tool_content["content"][1]["text"],
        TOOL_RESULT_MEDIA_MOVED_MARKER
    );
    assert!(!messages[1]["content"]
        .as_str()
        .unwrap()
        .contains("STRING_MCP_SENTINEL"));
    assert_eq!(
        messages[2]["content"][1]["image_url"]["url"],
        "data:image/png;base64,STRING_MCP_SENTINEL"
    );
}

#[test]
fn responses_request_to_chat_extracts_tool_files_and_audio() {
    let result = convert_test_input(vec![
        test_function_call("call_media"),
        test_function_output(
            "call_media",
            json!({
                "content": [
                    {
                        "type": "input_file",
                        "file_id": "file_123",
                        "filename": "report.pdf"
                    },
                    {
                        "type": "input_audio",
                        "input_audio": {"data": "AUDIO_SENTINEL", "format": "wav"}
                    }
                ]
            }),
        ),
    ]);
    let messages = result_messages(&result);

    assert_eq!(message_roles(&result), vec!["assistant", "tool", "user"]);
    assert_eq!(messages[2]["content"][1]["type"], "file");
    assert_eq!(messages[2]["content"][1]["file"]["file_id"], "file_123");
    assert_eq!(messages[2]["content"][2]["type"], "input_audio");
    assert_eq!(
        messages[2]["content"][2]["input_audio"]["data"],
        "AUDIO_SENTINEL"
    );
}

#[test]
fn responses_request_to_chat_extracts_custom_and_tool_search_output_media() {
    let cases = [
        (
            json!({
                "type": "custom_tool_call",
                "call_id": "call_custom",
                "name": "render",
                "input": "draw"
            }),
            json!({
                "type": "custom_tool_call_output",
                "call_id": "call_custom",
                "status": "completed",
                "output": {
                    "content": [{
                        "type": "input_image",
                        "image_url": "data:image/png;base64,CUSTOM_SENTINEL"
                    }]
                }
            }),
        ),
        (
            json!({
                "type": "tool_search_call",
                "call_id": "call_search",
                "arguments": {"query": "image tool"}
            }),
            json!({
                "type": "tool_search_output",
                "call_id": "call_search",
                "status": "completed",
                "output": {
                    "content": [{
                        "type": "image",
                        "mimeType": "image/png",
                        "data": "SEARCH_SENTINEL"
                    }]
                }
            }),
        ),
    ];

    for (call, output) in cases {
        let expected_type = output["type"].as_str().unwrap().to_string();
        let result = convert_test_input(vec![call, output]);
        let messages = result_messages(&result);
        let tool_content: Value =
            serde_json::from_str(messages[1]["content"].as_str().unwrap()).unwrap();

        assert_eq!(message_roles(&result), vec!["assistant", "tool", "user"]);
        assert_eq!(tool_content["type"], expected_type);
        assert_eq!(tool_content["status"], "completed");
        assert_eq!(
            tool_content["output"]["content"][0]["text"],
            TOOL_RESULT_MEDIA_MOVED_MARKER
        );
    }
}

#[test]
fn responses_request_to_chat_clamps_stringified_custom_output_residual_base64() {
    let encoded_output = json!({
        "content": [
            {
                "type": "input_image",
                "image_url": "data:image/png;base64,CUSTOM_STRING_IMAGE_SENTINEL"
            },
            {
                "type": "video",
                "data": "A".repeat(20_000)
            }
        ]
    })
    .to_string();
    let result = convert_test_input(vec![
        json!({
            "type": "custom_tool_call",
            "call_id": "call_custom_string",
            "name": "render",
            "input": "draw"
        }),
        json!({
            "type": "custom_tool_call_output",
            "call_id": "call_custom_string",
            "status": "completed",
            "output": encoded_output
        }),
    ]);
    let messages = result_messages(&result);
    let tool_item: Value = serde_json::from_str(messages[1]["content"].as_str().unwrap()).unwrap();
    let rewritten = tool_item["output"].as_str().unwrap();

    assert!(rewritten.contains("[fyagent: omitted 20000 bytes]"));
    assert!(!rewritten.contains(&"A".repeat(64)));
    assert!(!rewritten.contains("CUSTOM_STRING_IMAGE_SENTINEL"));
    assert_eq!(messages[2]["content"][1]["type"], "image_url");
}

#[test]
fn responses_request_to_chat_rejects_false_positive_media_shapes() {
    let outputs = [
        json!({"type": "image", "name": "business metadata"}),
        json!({
            "type": "image",
            "mimeType": "text/plain",
            "data": "NOT_AN_IMAGE"
        }),
        json!({
            "image_url": {
                "url": "https://example.com/search-thumbnail.png"
            }
        }),
    ];

    for (index, output) in outputs.into_iter().enumerate() {
        let call_id = format!("call_false_positive_{index}");
        let expected = canonical_json_string(&output);
        let result = convert_test_input(vec![
            test_function_call(&call_id),
            test_function_output(&call_id, output),
        ]);

        assert_eq!(message_roles(&result), vec!["assistant", "tool"]);
        assert_eq!(result["messages"][1]["content"], expected);
    }
}

#[test]
fn responses_request_to_chat_keeps_no_media_tool_output_bytes_stable() {
    let cases = [
        (Some(json!("plain text")), "plain text".to_string()),
        (
            Some(json!("{ \"z\": true, \"a\": [2, 1] }")),
            r#"{"a":[2,1],"z":true}"#.to_string(),
        ),
        (
            Some(json!(["main.rs", "lib.rs"])),
            r#"["main.rs","lib.rs"]"#.to_string(),
        ),
        (
            Some(json!({"z": true, "a": [2, 1]})),
            r#"{"a":[2,1],"z":true}"#.to_string(),
        ),
        (Some(json!([])), "[]".to_string()),
        (None, String::new()),
    ];

    for (index, (output, expected)) in cases.into_iter().enumerate() {
        let call_id = format!("call_stable_{index}");
        let mut item = json!({
            "type": "function_call_output",
            "call_id": call_id
        });
        if let Some(output) = output {
            item["output"] = output;
        }
        let result = convert_test_input(vec![test_function_call(&call_id), item]);

        assert_eq!(message_roles(&result), vec!["assistant", "tool"]);
        assert_eq!(result["messages"][1]["content"], expected);
    }

    for item in [
        json!({
            "type": "custom_tool_call_output",
            "call_id": "call_custom",
            "status": "completed",
            "output": {"text": "unchanged"}
        }),
        json!({
            "type": "tool_search_output",
            "call_id": "call_search",
            "status": "completed",
            "output": []
        }),
    ] {
        let expected = canonical_json_string(&item);
        let result = convert_test_input(vec![item]);
        assert_eq!(result["messages"][0]["content"], expected);
    }
}

#[test]
fn responses_request_to_chat_preserves_legacy_unknown_item_batch_boundary_without_media() {
    let result = convert_test_input(vec![
        test_function_call("call_1"),
        json!({"type": "future_metadata", "value": 1}),
        json!({
            "type": "reasoning",
            "summary": [{"type": "summary_text", "text": "second batch reasoning"}]
        }),
        test_function_call("call_2"),
        test_function_output("call_1", json!("first result")),
        test_function_output("call_2", json!("second result")),
    ]);
    let messages = result_messages(&result);

    assert_eq!(
        message_roles(&result),
        vec!["assistant", "assistant", "tool", "tool"]
    );
    assert_eq!(messages[0]["tool_calls"].as_array().unwrap().len(), 1);
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(messages[0]["reasoning_content"], "tool call");
    assert_eq!(messages[1]["tool_calls"].as_array().unwrap().len(), 1);
    assert_eq!(messages[1]["tool_calls"][0]["id"], "call_2");
    assert_eq!(messages[1]["reasoning_content"], "second batch reasoning");
}

#[test]
fn compat_stream_coalesces_commentary_and_parallel_calls_without_duplicate_reasoning() {
    let mut first_call = test_function_call("call_first");
    first_call["reasoning_content"] = json!("inspect files");
    let mut second_call = test_function_call("call_second");
    second_call["reasoning_content"] = json!("inspect files\n\nthen update configuration");
    let result = convert_test_input(vec![
        json!({
            "type": "message",
            "role": "assistant",
            "channel": "commentary",
            "content": "I will inspect both files.",
            "reasoning_content": "inspect files"
        }),
        first_call,
        second_call,
        test_function_output("call_first", json!("first result")),
        test_function_output("call_second", json!("second result")),
    ]);
    let messages = result_messages(&result);

    assert_eq!(message_roles(&result), vec!["assistant", "tool", "tool"]);
    assert_eq!(messages[0]["content"], "I will inspect both files.");
    assert_eq!(messages[0]["tool_calls"].as_array().unwrap().len(), 2);
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_first");
    assert_eq!(messages[0]["tool_calls"][1]["id"], "call_second");
    assert_eq!(
        messages[0]["reasoning_content"],
        "inspect files\n\nthen update configuration"
    );
    assert_eq!(messages[1]["tool_call_id"], "call_first");
    assert_eq!(messages[2]["tool_call_id"], "call_second");
}
