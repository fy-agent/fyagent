#![cfg(test)]
use super::*;

#[test]
fn test_request_unpaired_tool_turn_is_dropped_before_thinking_gate() {
    // A resumed/compacted history ending in an unpaired assistant tool_use is
    // removed, leaving the original user prompt as a fresh thinking turn.
    let input = json!({
        "model": "c",
        "max_output_tokens": 40000,
        "reasoning": { "effort": "high" },
        "input": [
            { "role": "user", "content": [{ "type": "input_text", "text": "run it" }] },
            { "type": "function_call", "call_id": "c1", "name": "sh", "arguments": "{}" }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(result["thinking"]["type"], "enabled");
}

#[test]
fn test_request_reasoning_item_dropped() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "type": "reasoning", "id": "rs_1", "encrypted_content": "xxx" },
            { "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
}

#[test]
fn test_request_drops_openai_only_fields() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "store": false,
        "include": ["reasoning.encrypted_content"],
        "service_tier": "priority",
        "parallel_tool_calls": true,
        "input": [{ "role": "user", "content": "hi" }]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert!(result.get("store").is_none());
    assert!(result.get("include").is_none());
    assert!(result.get("service_tier").is_none());
    assert!(result.get("parallel_tool_calls").is_none());
}

// ==================== Response: Anthropic → Responses ====================

#[test]
fn test_response_text_end_turn() {
    let input = json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "claude",
        "content": [{ "type": "text", "text": "Hello!" }],
        "stop_reason": "end_turn",
        "usage": { "input_tokens": 10, "output_tokens": 5 }
    });
    let result = anthropic_response_to_responses(input).unwrap();
    assert_eq!(result["id"], "resp_msg_1");
    assert_eq!(result["status"], "completed");
    assert_eq!(result["output"][0]["type"], "message");
    assert_eq!(result["output"][0]["content"][0]["type"], "output_text");
    assert_eq!(result["output"][0]["content"][0]["text"], "Hello!");
    assert_eq!(result["usage"]["input_tokens"], 10);
    assert_eq!(result["usage"]["output_tokens"], 5);
    assert_eq!(result["usage"]["total_tokens"], 15);
}

#[test]
fn test_response_tool_use() {
    let input = json!({
        "id": "msg_1",
        "content": [{
            "type": "tool_use",
            "id": "call_1",
            "name": "get_weather",
            "input": { "city": "Tokyo" }
        }],
        "stop_reason": "tool_use",
        "usage": { "input_tokens": 10, "output_tokens": 15 }
    });
    let result = anthropic_response_to_responses(input).unwrap();
    assert_eq!(result["status"], "completed");
    assert_eq!(result["output"][0]["type"], "function_call");
    assert_eq!(result["output"][0]["call_id"], "call_1");
    assert_eq!(result["output"][0]["name"], "get_weather");
    assert_eq!(result["output"][0]["arguments"], "{\"city\":\"Tokyo\"}");
}

#[test]
fn test_response_thinking_becomes_reasoning() {
    let input = json!({
        "id": "msg_1",
        "content": [
            { "type": "thinking", "thinking": "Let me think", "signature": "sig" },
            { "type": "text", "text": "answer" }
        ],
        "stop_reason": "end_turn",
        "usage": { "input_tokens": 1, "output_tokens": 2 }
    });
    let result = anthropic_response_to_responses(input).unwrap();
    assert_eq!(result["output"][0]["type"], "reasoning");
    assert_eq!(result["output"][0]["summary"][0]["text"], "Let me think");
    assert_eq!(result["output"][1]["type"], "message");
}

#[test]
fn test_unsigned_thinking_is_not_replayed_as_encrypted_reasoning() {
    let input = json!({
        "id":"msg_unsigned",
        "content":[
            {"type":"thinking","thinking":"unsigned"},
            {"type":"text","text":"answer"}
        ],
        "stop_reason":"end_turn"
    });

    let result = anthropic_response_to_responses(input).unwrap();
    assert_eq!(result["output"].as_array().unwrap().len(), 1);
    assert_eq!(result["output"][0]["type"], "message");
}

#[test]
fn test_response_max_tokens_incomplete() {
    let input = json!({
        "id": "msg_1",
        "content": [{ "type": "text", "text": "partial" }],
        "stop_reason": "max_tokens",
        "usage": { "input_tokens": 1, "output_tokens": 2 }
    });
    let result = anthropic_response_to_responses(input).unwrap();
    assert_eq!(result["status"], "incomplete");
    assert_eq!(result["incomplete_details"]["reason"], "max_output_tokens");
}

#[test]
fn test_response_usage_cache_no_double_count() {
    let input = json!({
        "id": "msg_1",
        "content": [{ "type": "text", "text": "x" }],
        "stop_reason": "end_turn",
        "usage": {
            "input_tokens": 20,
            "output_tokens": 5,
            "output_tokens_details": {"thinking_tokens": 3},
            "cache_read_input_tokens": 60,
            "cache_creation_input_tokens": 20
        }
    });
    let result = anthropic_response_to_responses(input).unwrap();
    // Responses input_tokens is the inclusive total: fresh + read + write.
    assert_eq!(result["usage"]["input_tokens"], 100);
    assert_eq!(result["usage"]["output_tokens"], 5);
    assert_eq!(
        result["usage"]["output_tokens_details"]["reasoning_tokens"],
        3
    );
    // total includes input total + output exactly once.
    assert_eq!(result["usage"]["total_tokens"], 105);
    assert_eq!(result["usage"]["input_tokens_details"]["cached_tokens"], 60);
    assert_eq!(
        result["usage"]["input_tokens_details"]["cache_write_tokens"],
        20
    );
    // Aggregate cache creation is exposed for downstream billing attribution (counted only once).
    assert_eq!(result["usage"]["cache_creation_input_tokens"], 20);
}

#[test]
fn test_response_read_tool_drops_empty_pages() {
    let input = json!({
        "id": "msg_1",
        "content": [{
            "type": "tool_use",
            "id": "call_1",
            "name": "Read",
            "input": { "file_path": "/tmp/x", "pages": "" }
        }],
        "stop_reason": "tool_use"
    });
    let result = anthropic_response_to_responses(input).unwrap();
    let args = result["output"][0]["arguments"].as_str().unwrap();
    assert!(args.contains("/tmp/x"));
    assert!(!args.contains("pages"));
}

#[test]
fn test_response_refusal_is_incomplete_content_filter() {
    let input = json!({
        "id": "msg_1",
        "content": [{ "type": "text", "text": "" }],
        "stop_reason": "refusal",
        "usage": { "input_tokens": 1, "output_tokens": 0 }
    });
    let result = anthropic_response_to_responses(input).unwrap();
    assert_eq!(result["status"], "incomplete");
    assert_eq!(result["incomplete_details"]["reason"], "content_filter");
}

#[test]
fn test_signed_thinking_round_trips_through_responses_tool_loop() {
    let converted = anthropic_response_to_responses(json!({
        "id": "msg_signed",
        "model": "claude-sonnet-5",
        "stop_reason": "tool_use",
        "content": [
            {"type": "thinking", "thinking": "check", "signature": "sig_123"},
            {"type": "tool_use", "id": "call_1", "name": "Read", "input": {"path": "/tmp/a"}}
        ]
    }))
    .unwrap();
    let reasoning = converted["output"][0].clone();
    assert!(reasoning["encrypted_content"]
        .as_str()
        .unwrap()
        .starts_with(ANTHROPIC_THINKING_ENCRYPTED_PREFIX));

    let replay = responses_request_to_anthropic(
        json!({
            "model": "claude-sonnet-5",
            "max_output_tokens": 4096,
            "reasoning": {"effort": "high"},
            "input": [
                reasoning,
                converted["output"][1].clone(),
                {"type": "function_call_output", "call_id": "call_1", "output": "ok"}
            ]
        }),
        4096,
    )
    .unwrap();
    assert_eq!(replay["thinking"]["type"], "adaptive");
    assert_eq!(replay["messages"][1]["content"][0]["type"], "thinking");
    assert_eq!(replay["messages"][1]["content"][0]["signature"], "sig_123");
}

#[test]
fn test_redacted_thinking_is_preserved_without_visible_summary() {
    let response = anthropic_response_to_responses(json!({
        "id": "msg_redacted",
        "content": [{"type": "redacted_thinking", "data": "opaque"}]
    }))
    .unwrap();
    assert_eq!(response["output"][0]["summary"], json!([]));
    assert!(response["output"][0]["encrypted_content"].is_string());
}

#[test]
fn test_namespace_tool_response_restores_namespace() {
    let context = build_codex_tool_context_from_request(&json!({
        "tools": [{
            "type": "namespace",
            "name": "mcp_files",
            "tools": [{"type": "function", "name": "read", "parameters": {"type": "object"}}]
        }]
    }));
    let response = anthropic_response_to_responses_with_context(
            json!({
                "id": "msg_ns",
                "content": [{"type": "tool_use", "id": "call_1", "name": "mcp_files__read", "input": {}}]
            }),
            &context,
        )
        .unwrap();
    assert_eq!(response["output"][0]["type"], "function_call");
    assert_eq!(response["output"][0]["name"], "read");
    assert_eq!(response["output"][0]["namespace"], "mcp_files");
}

#[test]
fn test_success_status_error_envelope_is_not_completed() {
    let error = anthropic_response_to_responses(json!({
        "type": "error",
        "error": {"type": "overloaded_error", "message": "busy"}
    }))
    .unwrap_err();
    assert!(error.to_string().contains("overloaded_error"));
}

#[test]
fn test_context_window_stop_reason_is_incomplete() {
    let response = anthropic_response_to_responses(json!({
        "id": "msg_ctx",
        "stop_reason": "model_context_window_exceeded",
        "content": [{"type": "text", "text": "partial"}]
    }))
    .unwrap();
    assert_eq!(response["status"], "incomplete");
    assert_eq!(
        response["incomplete_details"]["reason"],
        "max_output_tokens"
    );
}

#[test]
fn test_request_parallel_tool_calls_false_disables_parallel_use() {
    let response = responses_request_to_anthropic(
        json!({
            "model": "c",
            "input": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "function", "name": "x", "parameters": {"type": "object"}}],
            "parallel_tool_calls": false
        }),
        4096,
    )
    .unwrap();
    assert_eq!(response["tool_choice"]["type"], "auto");
    assert_eq!(response["tool_choice"]["disable_parallel_tool_use"], true);
}

#[test]
fn test_request_trims_trailing_assistant_whitespace() {
    let response = responses_request_to_anthropic(
        json!({
            "model": "c",
            "input": [
                {"role": "user", "content": "continue"},
                {"role": "assistant", "content": [{"type": "output_text", "text": "prefix   \n"}]}
            ]
        }),
        4096,
    )
    .unwrap();
    assert_eq!(response["messages"][1]["content"][0]["text"], "prefix");
}

#[test]
fn test_structured_tool_output_preserves_text_and_image_blocks() {
    let response = responses_request_to_anthropic(
        json!({
            "model": "c",
            "input": [
                {"type": "function_call", "call_id": "c1", "name": "inspect", "arguments": "{}"},
                {"type": "function_call_output", "call_id": "c1", "output": [
                    {"type": "output_text", "text": "result"},
                    {"type": "input_image", "image_url": "data:image/png;base64,abc"}
                ]}
            ]
        }),
        4096,
    )
    .unwrap();
    let content = &response["messages"][2]["content"][0]["content"];
    assert_eq!(content[0]["type"], "text");
    assert_eq!(content[1]["type"], "image");
}

#[test]
fn test_alternate_mcp_tool_image_is_not_stringified_for_anthropic() {
    let response = responses_request_to_anthropic(
        json!({
            "model": "c",
            "input": [
                {"type": "function_call", "call_id": "c1", "name": "inspect", "arguments": "{}"},
                {"type": "function_call_output", "call_id": "c1", "output": [{
                    "type": "image",
                    "mimeType": "image/webp",
                    "data": "MCP_ANTHROPIC_IMAGE_SENTINEL"
                }]}
            ]
        }),
        4096,
    )
    .unwrap();
    let content = &response["messages"][2]["content"][0]["content"];

    assert_eq!(content[0]["type"], "text");
    assert!(!content[0]["text"]
        .as_str()
        .unwrap()
        .contains("MCP_ANTHROPIC_IMAGE_SENTINEL"));
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["source"]["media_type"], "image/webp");
    assert_eq!(content[1]["source"]["data"], "MCP_ANTHROPIC_IMAGE_SENTINEL");
}

#[test]
fn test_json_string_nested_tool_image_is_not_text_for_anthropic() {
    let residual_base64 = "A".repeat(20_000);
    let encoded_output = json!({
        "content": [
            {"type": "input_text", "text": "caption"},
            {
                "type": "image_url",
                "image_url": {
                    "url": "data:image/png;base64,STRING_IMAGE_SENTINEL"
                }
            },
            {"type": "video", "data": residual_base64}
        ]
    })
    .to_string();
    let response = responses_request_to_anthropic(
        json!({
            "model": "c",
            "input": [
                {"type": "function_call", "call_id": "c1", "name": "inspect", "arguments": "{}"},
                {"type": "function_call_output", "call_id": "c1", "output": encoded_output}
            ]
        }),
        4096,
    )
    .unwrap();
    let content = response["messages"][2]["content"][0]["content"]
        .as_array()
        .unwrap();
    let image = content
        .iter()
        .find(|block| block["type"] == "image")
        .expect("stringified tool image should become an Anthropic image block");

    assert_eq!(image["source"]["data"], "STRING_IMAGE_SENTINEL");
    assert!(content
        .iter()
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .all(|text| !text.contains("STRING_IMAGE_SENTINEL")));
    let serialized = response.to_string();
    assert!(serialized.contains("[fyagent: omitted 20000 bytes]"));
    assert!(!serialized.contains(&"A".repeat(64)));
}

#[test]
fn test_structured_tool_output_restores_error_file_and_unknown_parts() {
    let response = responses_request_to_anthropic(
            json!({
                "model":"c",
                "input":[
                    {"type":"function_call","call_id":"c1","name":"inspect","arguments":"{}"},
                    {"type":"function_call_output","call_id":"c1","output":[
                        {"type":"input_text","text":TOOL_RESULT_ERROR_MARKER},
                        {"type":"input_text","text":"failed"},
                        {"type":"input_file","file_url":"https://example.com/log.pdf","filename":"log.pdf"},
                        {"type":"future_part","payload":{"x":1}}
                    ]}
                ]
            }),
            4096,
        )
        .unwrap();

    let tool_result = &response["messages"][2]["content"][0];
    assert_eq!(tool_result["is_error"], true);
    assert_eq!(
        tool_result["content"][0],
        json!({"type":"text","text":"failed"})
    );
    assert_eq!(tool_result["content"][1]["type"], "document");
    assert_eq!(tool_result["content"][1]["source"]["type"], "url");
    assert_eq!(tool_result["content"][2]["type"], "text");
    assert!(tool_result["content"][2]["text"]
        .as_str()
        .unwrap()
        .contains("future_part"));
}

// ==================== Request normalization: non-empty & first is user ====================

#[test]
fn test_request_empty_messages_errors() {
    // input is entirely reasoning (dropped) → messages is empty → error explicitly rather than leaving it to the upstream 400.
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "instructions": "sys",
        "input": [
            { "type": "reasoning", "id": "rs_1", "encrypted_content": "xxx" }
        ]
    });
    assert!(responses_request_to_anthropic(input, 4096).is_err());
}

#[test]
fn test_request_assistant_first_gets_leading_user() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [
            { "role": "assistant", "content": [{ "type": "output_text", "text": "hi" }] }
        ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let messages = result["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[1]["role"], "assistant");
}

// ==================== tools / tool_choice edge cases ====================

#[test]
fn test_request_tool_without_description_or_params() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [{ "role": "user", "content": "hi" }],
        "tools": [ { "type": "function", "name": "noop" } ]
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    let tool = &result["tools"][0];
    // Do not emit an explicit null description; input_schema falls back to a valid object schema.
    assert!(tool.get("description").is_none());
    assert_eq!(tool["input_schema"]["type"], "object");
}

#[test]
fn test_request_unknown_object_tool_choice_degrades_to_auto() {
    let input = json!({
        "model": "c",
        "max_output_tokens": 100,
        "input": [{ "role": "user", "content": "hi" }],
        "tools": [{ "type": "function", "name": "x", "parameters": {"type": "object"} }],
        "tool_choice": { "type": "allowed_tools", "tools": [] }
    });
    let result = responses_request_to_anthropic(input, 4096).unwrap();
    assert_eq!(result["tool_choice"], json!({ "type": "auto" }));
}

// ==================== SSE aggregation fallback ====================

#[test]
fn test_anthropic_sse_aggregation_text_and_usage() {
    let sse = "event: message_start\n\
data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":10,\"output_tokens\":0}}}\n\n\
event: content_block_start\n\
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
event: content_block_delta\n\
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello\"}}\n\n\
event: content_block_delta\n\
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\" world\"}}\n\n\
event: content_block_stop\n\
data: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
event: message_delta\n\
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":12,\"output_tokens\":7,\"server_tool_use\":{\"web_search_requests\":1}}}\n\n\
event: message_stop\n\
data: {\"type\":\"message_stop\"}\n\n";
    let msg = anthropic_sse_to_message_value(sse).unwrap();
    assert_eq!(msg["content"][0]["type"], "text");
    assert_eq!(msg["content"][0]["text"], "Hello world");
    assert_eq!(msg["stop_reason"], "end_turn");
    assert_eq!(msg["usage"]["input_tokens"], 12);
    assert_eq!(msg["usage"]["output_tokens"], 7);
    assert_eq!(msg["usage"]["server_tool_use"]["web_search_requests"], 1);

    // The aggregated result can be converted directly into Responses.
    let resp = anthropic_response_to_responses(msg).unwrap();
    assert_eq!(resp["status"], "completed");
    assert_eq!(resp["output"][0]["content"][0]["text"], "Hello world");
}

#[test]
fn test_anthropic_sse_aggregation_tool_use_partial_json() {
    let sse = "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"c\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n\
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"get_weather\",\"input\":{}}}\n\n\
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"city\\\":\"}}\n\n\
data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"Tokyo\\\"}\"}}\n\n\
data: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":3}}\n\n";
    let msg = anthropic_sse_to_message_value(sse).unwrap();
    assert_eq!(msg["content"][0]["type"], "tool_use");
    assert_eq!(msg["content"][0]["name"], "get_weather");
    assert_eq!(msg["content"][0]["input"]["city"], "Tokyo");
    assert_eq!(msg["stop_reason"], "tool_use");
}

#[test]
fn test_anthropic_sse_aggregation_tool_use_input_only_in_start() {
    // Parity guard with the live streaming emitter's
    // `test_tool_use_input_only_in_start_event`: a gateway that carries the full tool
    // `input` on content_block_start and emits NO input_json_delta must still resolve
    // the same arguments (the empty-accum fallback keeps the start-carried input).
    let sse = "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"c\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n\
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"get_weather\",\"input\":{\"city\":\"Tokyo\"}}}\n\n\
data: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":3}}\n\n";
    let msg = anthropic_sse_to_message_value(sse).unwrap();
    assert_eq!(msg["content"][0]["type"], "tool_use");
    assert_eq!(msg["content"][0]["name"], "get_weather");
    // Identical to the deltas-only case above — neither path may drop start input.
    assert_eq!(msg["content"][0]["input"]["city"], "Tokyo");
    assert_eq!(msg["stop_reason"], "tool_use");
}

#[test]
fn test_anthropic_sse_aggregation_missing_message_start_errors() {
    let sse = "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n";
    assert!(anthropic_sse_to_message_value(sse).is_err());
}

#[test]
fn test_anthropic_sse_aggregation_error_event_errors() {
    let sse = "data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"overloaded\"}}\n\n";
    assert!(anthropic_sse_to_message_value(sse).is_err());
}

#[test]
fn test_anthropic_sse_aggregation_tolerates_missing_trailing_blank_line() {
    // The last event missing a trailing blank line (truncated stream) should still be processed.
    let sse = "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"c\",\"content\":[],\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n\
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"hi\"}}\n\n\
data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}";
    let msg = anthropic_sse_to_message_value(sse).unwrap();
    assert_eq!(msg["stop_reason"], "end_turn");
    assert_eq!(msg["usage"]["output_tokens"], 2);
}

#[test]
fn test_anthropic_sse_aggregation_truncated_output_is_incomplete() {
    let sse = "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"content\":[]}}\n\n\
data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"partial\"}}\n\n";
    let message = anthropic_sse_to_message_value(sse).unwrap();
    let response = anthropic_response_to_responses(message).unwrap();
    assert_eq!(response["status"], "incomplete");
    assert_eq!(
        response["incomplete_details"]["reason"],
        "max_output_tokens"
    );
}

#[test]
fn test_anthropic_sse_aggregation_truncated_without_output_errors() {
    let sse = "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"content\":[]}}\n\n";
    assert!(anthropic_sse_to_message_value(sse).is_err());
}

#[test]
fn test_anthropic_sse_aggregation_non_object_content_block_does_not_panic() {
    // A malformed upstream can send a non-object `content_block`; the index
    // assignment on the next delta would have panicked before the shape guard.
    let sse = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",\"content\":[]}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":[1]}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"x\"}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
    let msg = anthropic_sse_to_message_value(sse)
        .expect("aggregation must not panic on a non-object content_block");
    assert_eq!(msg["content"][0]["text"], json!("x"));

    // Not panicking is only half of it: the sanitized block must still carry a
    // `type`, because the final conversion matches on it and silently drops
    // anything it does not recognise. Asserting only on the intermediate value
    // would pass while the client receives a `completed` response with empty
    // output and no indication that the text was thrown away.
    let response = anthropic_response_to_responses(msg).expect("final conversion must succeed");
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        json!("x"),
        "text recovered from a malformed block must survive to the Responses output: {response}"
    );
}

#[test]
fn test_anthropic_sse_aggregation_non_object_message_errors_not_panic() {
    // A malformed upstream can send a scalar `message`; the later
    // `message["content"] = …` would have panicked before the shape guard.
    let sse = concat!(
        "data: {\"type\":\"message_start\",\"message\":\"oops\"}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    assert!(anthropic_sse_to_message_value(sse).is_err());
}

#[test]
fn compaction_request_becomes_tool_free_summary_turn() {
    let body = json!({
        "model": "claude-sonnet",
        "input": [
            { "type": "compaction", "encrypted_content": codex_compaction::encode_compaction_summary("prior work") },
            { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "fix bug" }] },
            { "type": "function_call", "call_id": "toolu_1", "name": "shell", "arguments": "{}" },
            { "type": "function_call_output", "call_id": "toolu_1", "output": "ok" },
            { "type": "compaction_trigger" }
        ],
        "tools": [{ "type": "function", "name": "shell", "parameters": { "type": "object" } }],
        "tool_choice": "auto"
    });
    let result = responses_request_to_anthropic(body, 8192).unwrap();
    assert!(result.get("tools").is_none());
    assert!(result.get("tool_choice").is_none());

    let messages = result["messages"].as_array().unwrap();
    let first = serde_json::to_string(&messages[0]).unwrap();
    assert!(first.contains("prior work"));
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "user");
    let last_block = last["content"].as_array().unwrap().last().unwrap();
    assert_eq!(last_block["text"], codex_compaction::COMPACT_PROMPT);
}
