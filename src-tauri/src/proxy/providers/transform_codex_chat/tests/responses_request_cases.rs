#![cfg(test)]
use super::*;

#[test]
fn responses_request_to_chat_drops_tool_choice_when_tools_empty_array() {
    // When tools is an empty array, tool_choice must be dropped.
    let input = json!({
        "model": "gpt-5.4",
        "tools": [],
        "tool_choice": "auto",
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert!(
        result.get("tool_choice").is_none(),
        "tool_choice should be dropped when tools is empty"
    );
    assert!(
        result.get("tools").is_none(),
        "tools should be absent when input tools was empty"
    );
}

#[test]
fn responses_request_to_chat_drops_parallel_tool_calls_when_no_tools() {
    // parallel_tool_calls must also be dropped when tools is absent,
    // as it is part of EXTRA_CHAT_PASSTHROUGH_FIELDS.
    let input = json!({
        "model": "gpt-5.4",
        "tool_choice": "auto",
        "parallel_tool_calls": true,
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert!(
        result.get("tool_choice").is_none(),
        "tool_choice should be dropped"
    );
    assert!(
        result.get("parallel_tool_calls").is_none(),
        "parallel_tool_calls should be dropped"
    );
    assert!(result.get("tools").is_none(), "tools should be absent");
}

#[test]
fn responses_request_to_chat_drops_tool_choice_when_all_tools_filtered() {
    // When all tools are filtered out (e.g., missing name), tool_choice must be dropped.
    let input = json!({
        "model": "gpt-5.4",
        "tools": [
            {"type": "function"}
        ],
        "tool_choice": "auto",
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert!(
        result.get("tool_choice").is_none(),
        "tool_choice should be dropped when all tools filtered"
    );
    assert!(
        result.get("tools").is_none(),
        "tools should be absent when all filtered"
    );
}

#[test]
fn responses_request_to_chat_keeps_tool_choice_when_tools_present() {
    // When tools is present and non-empty, tool_choice must be preserved.
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "name": "get_weather",
            "description": "Get weather",
            "parameters": {"type": "object"}
        }],
        "tool_choice": "auto",
        "parallel_tool_calls": true,
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert!(
        result.get("tool_choice").is_some(),
        "tool_choice should be kept when tools present"
    );
    assert_eq!(result["tool_choice"], "auto");
    assert!(
        result.get("parallel_tool_calls").is_some(),
        "parallel_tool_calls should be kept"
    );
    assert_eq!(result["parallel_tool_calls"], true);
    assert!(
        result
            .get("tools")
            .is_some_and(|v| v.as_array().is_some_and(|a| !a.is_empty())),
        "tools should be present"
    );
    assert_eq!(result["tools"][0]["function"]["name"], "get_weather");
}

#[test]
fn responses_request_to_chat_keeps_tool_choice_function_when_tools_present() {
    // When tools is present, function-type tool_choice must be preserved and mapped.
    let input = json!({
        "model": "gpt-5.4",
        "tools": [{
            "type": "function",
            "name": "get_weather",
            "description": "Get weather",
            "parameters": {"type": "object"}
        }],
        "tool_choice": {"type": "function", "name": "get_weather"},
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert!(
        result.get("tool_choice").is_some(),
        "tool_choice should be kept"
    );
    assert_eq!(result["tool_choice"]["type"], "function");
    assert_eq!(result["tool_choice"]["function"]["name"], "get_weather");
}

#[test]
fn responses_request_to_chat_no_tool_choice_no_tools_stays_clean() {
    // When neither tool_choice nor tools are present, the output should be clean.
    let input = json!({
        "model": "gpt-5.4",
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert!(
        result.get("tool_choice").is_none(),
        "tool_choice should be absent"
    );
    assert!(result.get("tools").is_none(), "tools should be absent");
    assert!(
        result.get("parallel_tool_calls").is_none(),
        "parallel_tool_calls should be absent"
    );
}

#[test]
fn responses_request_to_chat_tool_choice_none_dropped_when_no_tools() {
    // Even tool_choice: "none" should be dropped when tools is absent,
    // because strict upstreams reject the combination regardless of value.
    let input = json!({
        "model": "gpt-5.4",
        "tool_choice": "none",
        "input": "hi"
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert!(
        result.get("tool_choice").is_none(),
        "tool_choice 'none' should be dropped when no tools"
    );
}

#[test]
fn responses_request_to_chat_tool_search_output_provides_tools_keeps_tool_choice() {
    // When tool_search_output in input provides tools, tool_choice should be kept.
    let input = json!({
        "model": "gpt-5.4",
        "tool_choice": "auto",
        "input": [{
            "type": "tool_search_output",
            "call_id": "call_ts_1",
            "status": "completed",
            "execution": "client",
            "tools": [{
                "type": "function",
                "name": "search_docs",
                "description": "Search documentation.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"}
                    }
                }
            }]
        }]
    });

    let result = responses_to_chat_completions(input).unwrap();

    assert!(
        result.get("tool_choice").is_some(),
        "tool_choice should be kept when tool_search_output provides tools"
    );
    assert_eq!(result["tool_choice"], "auto");
    assert!(
        result
            .get("tools")
            .is_some_and(|v| v.as_array().is_some_and(|a| !a.is_empty())),
        "tools should be present from tool_search_output"
    );
    assert_eq!(result["tools"][0]["function"]["name"], "search_docs");
}

#[test]
fn compaction_request_becomes_tool_free_summary_turn() {
    let own_summary = codex_compaction::encode_compaction_summary("earlier progress");
    let body = json!({
        "model": "kimi-k3",
        "stream": true,
        "input": [
            { "type": "compaction", "id": "cmp_1", "encrypted_content": own_summary },
            { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "fix bug" }] },
            { "type": "function_call", "call_id": "call_1", "name": "shell", "arguments": "{}" },
            { "type": "function_call_output", "call_id": "call_1", "output": "ok" },
            { "type": "compaction_trigger" }
        ],
        "tools": [{ "type": "function", "name": "shell", "parameters": { "type": "object" } }],
        "tool_choice": "auto",
        "parallel_tool_calls": true
    });
    let result = responses_to_chat_completions(body).unwrap();
    assert!(result.get("tools").is_none());
    assert!(result.get("tool_choice").is_none());
    assert!(result.get("parallel_tool_calls").is_none());

    let messages = result["messages"].as_array().unwrap();
    let first = serde_json::to_string(&messages[0]["content"]).unwrap();
    assert!(first.contains("earlier progress"));
    assert!(first.contains("Another language model started to solve this problem"));
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "user");
    assert!(serde_json::to_string(&last["content"])
        .unwrap()
        .contains("CONTEXT CHECKPOINT COMPACTION"));
    // 工具调用历史照常保留（与 Codex 本地压缩请求同形）。
    assert!(messages.iter().any(|message| message["role"] == "tool"));
}

#[test]
fn foreign_compaction_blob_becomes_readable_note_instead_of_vanishing() {
    let body = json!({
        "model": "kimi-k3",
        "input": [
            { "type": "compaction", "encrypted_content": "gAAAAB-openai-blob" },
            { "type": "context_compaction" },
            { "type": "message", "role": "user", "content": "continue" }
        ]
    });
    let result = responses_to_chat_completions(body).unwrap();
    let rendered = serde_json::to_string(&result["messages"]).unwrap();
    assert!(rendered.contains(codex_compaction::OPAQUE_COMPACTION_NOTE));
    assert!(!rendered.contains("gAAAAB-openai-blob"));
}

#[test]
fn responses_request_to_chat_coalesces_adjacent_commentary_with_tool_calls() {
    let mut call = test_function_call("call_1");
    call["reasoning_content"] = json!("need to update the file");

    let result = convert_test_input(vec![
        json!({
            "type": "reasoning",
            "summary": [
                {"type": "summary_text", "text": "need to update the file"}
            ]
        }),
        json!({
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": "Part 1 written. Appending sections 4-5."}
            ]
        }),
        call,
        test_function_output("call_1", json!("Success")),
    ]);
    let messages = result_messages(&result);

    assert_eq!(message_roles(&result), vec!["assistant", "tool"]);
    assert_eq!(
        messages[0]["content"],
        "Part 1 written. Appending sections 4-5."
    );
    let calls = messages[0]["tool_calls"].as_array().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["id"], "call_1");
    assert_eq!(messages[0]["reasoning_content"], "need to update the file");
    assert_eq!(messages[1]["role"], "tool");
    assert_eq!(messages[1]["tool_call_id"], "call_1");
}

#[test]
fn responses_request_to_chat_deduplicates_repeated_call_reasoning_segments() {
    let mut call_1 = test_function_call("call_1");
    call_1["reasoning_content"] = json!("need to update the file");
    let mut call_2 = test_function_call("call_2");
    call_2["reasoning_content"] = json!("second section planning");

    let result = convert_test_input(vec![
        json!({
            "type": "reasoning",
            "summary": [
                {"type": "summary_text", "text": "need to update the file"}
            ]
        }),
        json!({
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": "Part 1 written. Appending sections 4-5."}
            ]
        }),
        call_1,
        call_2,
        test_function_output("call_1", json!("Success 1")),
        test_function_output("call_2", json!("Success 2")),
    ]);
    let messages = result_messages(&result);

    assert_eq!(message_roles(&result), vec!["assistant", "tool", "tool"]);
    assert_eq!(
        messages[0]["reasoning_content"],
        "need to update the file\n\nsecond section planning"
    );
}

#[test]
fn responses_request_to_chat_keeps_user_boundary_before_tool_call_turn() {
    let result = convert_test_input(vec![
        json!({
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": "Done for now."}
            ]
        }),
        json!({
            "type": "message",
            "role": "user",
            "content": "Continue with the next file."
        }),
        test_function_call("call_next"),
        test_function_output("call_next", json!("Next result")),
    ]);
    let messages = result_messages(&result);

    assert_eq!(
        message_roles(&result),
        vec!["assistant", "user", "assistant", "tool"]
    );
    assert!(messages[0].get("tool_calls").is_none());
    assert_eq!(messages[0]["content"], "Done for now.");
    assert_eq!(messages[2]["content"], Value::Null);
    assert_eq!(messages[2]["tool_calls"][0]["id"], "call_next");
}

#[test]
fn responses_request_to_chat_coalesces_when_reasoning_sits_between_commentary_and_call() {
    let mut call = test_function_call("call_1");
    call["reasoning_content"] = json!("need to update the file");

    let result = convert_test_input(vec![
        json!({
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": "Part 1 written. Appending sections 4-5."}
            ]
        }),
        json!({
            "type": "reasoning",
            "summary": [
                {"type": "summary_text", "text": "need to update the file"}
            ]
        }),
        call,
        test_function_output("call_1", json!("Success")),
    ]);
    let messages = result_messages(&result);

    assert_eq!(message_roles(&result), vec!["assistant", "tool"]);
    assert_eq!(
        messages[0]["content"],
        "Part 1 written. Appending sections 4-5."
    );
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_1");
    assert_eq!(messages[0]["reasoning_content"], "need to update the file");
}

#[test]
fn responses_request_to_chat_backfills_reasoning_placeholder_for_coalesced_call() {
    let result = convert_test_input(vec![
        json!({
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": "Running the build now."}
            ]
        }),
        test_function_call("call_build"),
        test_function_output("call_build", json!("Build succeeded")),
    ]);
    let messages = result_messages(&result);

    assert_eq!(message_roles(&result), vec!["assistant", "tool"]);
    assert_eq!(messages[0]["content"], "Running the build now.");
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_build");
    assert_eq!(messages[0]["reasoning_content"], "tool call");
}

#[test]
fn responses_request_to_chat_coalesces_custom_tool_call_with_commentary() {
    let input = json!({
        "model": "kimi-k3",
        "tools": [{
            "type": "custom",
            "name": "apply_patch",
            "description": "Apply a patch to files."
        }],
        "input": [
            json!({
                "type": "message",
                "role": "assistant",
                "content": [
                    {"type": "output_text", "text": "Applying the next patch."}
                ]
            }),
            json!({
                "type": "custom_tool_call",
                "id": "ctc_1",
                "call_id": "call_patch",
                "name": "apply_patch",
                "input": "*** Begin Patch\n*** End Patch"
            }),
            json!({
                "type": "custom_tool_call_output",
                "call_id": "call_patch",
                "output": {"text": "Success"}
            })
        ]
    });

    let result = responses_to_chat_completions(input).unwrap();
    let messages = result["messages"].as_array().unwrap();

    assert_eq!(message_roles(&result), vec!["assistant", "tool"]);
    assert_eq!(messages[0]["content"], "Applying the next patch.");
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_patch");
    assert_eq!(messages[1]["tool_call_id"], "call_patch");
}

#[test]
fn responses_request_to_chat_keeps_media_before_coalesced_commentary_tool_call() {
    let data_url = large_test_image_data_url();
    let result = convert_test_input(vec![
        test_function_call("call_media"),
        test_function_output(
            "call_media",
            json!({
                "content": [{
                    "type": "input_image",
                    "image_url": data_url
                }]
            }),
        ),
        json!({
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": "Viewing the image now."}
            ]
        }),
        test_function_call("call_next"),
        test_function_output("call_next", json!("Next result")),
    ]);
    let messages = result_messages(&result);

    assert_eq!(
        message_roles(&result),
        vec!["assistant", "tool", "user", "assistant", "tool"]
    );
    assert_eq!(messages[0]["tool_calls"][0]["id"], "call_media");
    let media_content = messages[2]["content"].as_array().unwrap();
    assert!(media_content.iter().any(|part| part
        .get("image_url")
        .and_then(|value| value.get("url"))
        .and_then(Value::as_str)
        .is_some_and(|url| url == data_url)));
    assert_eq!(messages[3]["content"], "Viewing the image now.");
    assert_eq!(messages[3]["tool_calls"][0]["id"], "call_next");
    assert_eq!(messages[4]["tool_call_id"], "call_next");
}

#[test]
fn responses_request_to_chat_multi_round_history_has_no_text_only_assistant_turns() {
    let mut items = vec![json!({
        "type": "message",
        "role": "user",
        "content": "Fix the failing build."
    })];
    for index in 1..=3 {
        let call_id = format!("call_round_{index}");
        items.push(json!({
            "type": "reasoning",
            "summary": [
                {"type": "summary_text", "text": format!("round {index} reasoning")}
            ]
        }));
        items.push(json!({
            "type": "message",
            "role": "assistant",
            "content": [
                {"type": "output_text", "text": format!("Step {index}: checking the logs.")}
            ]
        }));
        let mut call = test_function_call(&call_id);
        call["reasoning_content"] = json!(format!("round {index} reasoning"));
        items.push(call);
        items.push(test_function_output(
            &call_id,
            json!(format!("round {index} result")),
        ));
    }
    items.push(json!({
        "type": "message",
        "role": "assistant",
        "content": [
            {"type": "output_text", "text": "Build fixed."}
        ]
    }));

    let result = convert_test_input(items);
    let messages = result_messages(&result);

    assert_eq!(
        message_roles(&result),
        vec![
            "user",
            "assistant",
            "tool",
            "assistant",
            "tool",
            "assistant",
            "tool",
            "assistant"
        ]
    );
    for (index, message) in messages.iter().enumerate() {
        if message["role"] == "assistant" && index + 1 < messages.len() {
            assert!(
                message["tool_calls"]
                    .as_array()
                    .is_some_and(|calls| !calls.is_empty()),
                "assistant at index {index} must carry tool calls"
            );
        }
    }
    assert_eq!(messages[1]["content"], "Step 1: checking the logs.");
    assert_eq!(messages[1]["tool_calls"][0]["id"], "call_round_1");
    assert_eq!(messages[1]["reasoning_content"], "round 1 reasoning");
    assert_eq!(messages[7]["content"], "Build fixed.");
    assert!(messages[7].get("tool_calls").is_none());
}
