use super::*;

#[tokio::test]
async fn text_and_refusal_deltas_emit_the_same_complete_text_block() {
    let text_input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_delta\",\"model\":\"gpt-5\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hello\",\"output_index\":0,\"content_index\":0}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":2,\"output_tokens\":1}}}\n\n"
    );
    let refusal_input = text_input.replace("response.output_text.delta", "response.refusal.delta");
    let text_output = convert_stream_text(text_input).await;
    let refusal_output = convert_stream_text(refusal_input).await;

    assert_eq!(text_output, refusal_output);
    assert!(text_output.contains("\"text\":\"hello\""));
    assert_eq!(
        text_output.matches("event: content_block_start\n").count(),
        1
    );
    assert_eq!(
        text_output.matches("event: content_block_delta\n").count(),
        1
    );
    assert_eq!(
        text_output.matches("event: content_block_stop\n").count(),
        1
    );
    assert_eq!(text_output.matches("event: message_stop\n").count(), 1);
}

#[test]
fn test_map_responses_stop_reason_tool_use() {
    assert_eq!(
        map_responses_stop_reason(Some("completed"), true, None),
        Some("tool_use")
    );
    assert_eq!(
        map_responses_stop_reason(Some("completed"), false, None),
        Some("end_turn")
    );
    assert_eq!(
        map_responses_stop_reason(Some("incomplete"), false, Some("max_output_tokens")),
        Some("max_tokens")
    );
    assert_eq!(
        map_responses_stop_reason(Some("incomplete"), false, Some("content_filter")),
        Some("end_turn")
    );
}

#[test]
fn test_response_object_from_event_with_wrapper() {
    let data = json!({
        "type": "response.created",
        "response": {
            "id": "resp_1",
            "model": "gpt-4o"
        }
    });
    let obj = response_object_from_event(&data);
    assert_eq!(obj["id"], "resp_1");
    assert_eq!(obj["model"], "gpt-4o");
}

#[tokio::test]
async fn test_response_failed_event_becomes_anthropic_error() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5\"}}\n\n",
        "event: response.failed\n",
        "data: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"type\":\"server_error\",\"message\":\"backend exploded\"}}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("event: error"));
    assert!(merged.contains("backend exploded"));
    assert!(!merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_late_delta_after_failure_does_not_emit_message_start() {
    let input = concat!(
        "event: response.failed\n",
        "data: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"message\":\"boom\"}}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"too late\"}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("event: error"));
    assert!(!merged.contains("event: message_start"));
    assert!(!merged.contains("too late"));
}

#[tokio::test]
async fn test_completed_event_with_failed_status_is_error() {
    let input = concat!(
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"failed\",\"error\":{\"type\":\"server_error\",\"message\":\"failed wrapper\"},\"output\":[]}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("event: error"));
    assert!(merged.contains("failed wrapper"));
    assert!(!merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_response_incomplete_event_terminates_with_max_tokens() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5\"}}\n\n",
        "event: response.incomplete\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"usage\":{\"input_tokens\":10,\"output_tokens\":3}}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("\"stop_reason\":\"max_tokens\""));
    assert!(merged.contains("event: message_stop"));
    assert!(!merged.contains("event: error"));
}

#[tokio::test]
async fn test_response_incomplete_event_without_status_uses_event_fallback() {
    let input = concat!(
        "event: response.incomplete\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"usage\":{\"output_tokens\":3}}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("\"stop_reason\":\"max_tokens\""));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_response_incomplete_zero_usage_empty_output_is_upstream_error() {
    // Shape returned by the ChatGPT Codex backend when it rejects the
    // request before processing it (e.g. over a tool schema pattern):
    // incomplete/max_output_tokens with zero usage and an empty output.
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5\"}}\n\n",
        "event: response.incomplete\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_1\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"usage\":{\"input_tokens\":0,\"output_tokens\":0},\"output\":[]}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("event: message_start"));
    assert!(merged.contains("event: error"));
    assert!(merged.contains("Upstream rejected the request before processing"));
    assert!(!merged.contains("\"stop_reason\":\"max_tokens\""));
    assert!(!merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_response_incomplete_zero_usage_without_output_array_is_upstream_error() {
    // Same rejection without an `output` array, which skips the
    // empty-output fast path and takes the regular terminal handling.
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5\"}}\n\n",
        "event: response.incomplete\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_1\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"usage\":{\"input_tokens\":0,\"output_tokens\":0}}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("event: error"));
    assert!(merged.contains("Upstream rejected the request before processing"));
    assert!(!merged.contains("\"stop_reason\":\"max_tokens\""));
}

#[tokio::test]
async fn test_response_incomplete_zero_input_nonzero_output_keeps_max_tokens() {
    // Non-zero output usage means tokens were actually generated: keep
    // reporting it as truncation.
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5\"}}\n\n",
        "event: response.incomplete\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_1\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"usage\":{\"input_tokens\":0,\"output_tokens\":7},\"output\":[]}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("\"stop_reason\":\"max_tokens\""));
    assert!(merged.contains("event: message_stop"));
    assert!(!merged.contains("event: error"));
}

#[test]
fn test_responses_json_to_anthropic_sse_zero_usage_incomplete_is_error() {
    // Also covers the compatible-gateway path that feeds a full Responses
    // JSON document straight into the converter.
    let events = responses_json_to_anthropic_sse(
        json!({
            "id": "resp_1",
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"},
            "usage": {"input_tokens": 0, "output_tokens": 0},
            "output": []
        }),
        None,
        None,
    );
    let merged = events
        .iter()
        .map(|event| String::from_utf8_lossy(event).to_string())
        .collect::<String>();
    assert!(merged.contains("event: message_start"));
    assert!(merged.contains("event: error"));
    assert!(merged.contains("Upstream rejected the request before processing"));
    assert!(!merged.contains("\"stop_reason\":\"max_tokens\""));
}

#[tokio::test]
async fn test_terminal_only_completed_without_status_keeps_stop_reason() {
    for (output, stop_reason) in [
        (
            json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]}),
            "end_turn",
        ),
        (
            json!({"type":"function_call","call_id":"call_1","name":"run","arguments":"{}"}),
            "tool_use",
        ),
    ] {
        let input = format!(
            "event: response.completed\ndata: {}\n\n",
            json!({"type":"response.completed","response":{"id":"resp_statusless","model":"gpt-5.6","output":[output]}})
        );
        let merged = convert_stream_text(input).await;
        assert!(merged.contains(&format!("\"stop_reason\":\"{stop_reason}\"")));
        if stop_reason == "tool_use" {
            assert!(merged.contains("\"type\":\"tool_use\""));
        }
        assert!(merged.contains("event: message_stop"));
    }
}

#[tokio::test]
async fn test_terminal_output_does_not_duplicate_done_reasoning() {
    let input = concat!(
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"rs_done\",\"type\":\"reasoning\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"Need a tool.\"}]}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_reasoning\",\"model\":\"gpt-5.6\",\"status\":\"completed\",\"output\":[{\"id\":\"rs_done\",\"type\":\"reasoning\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"Need a tool.\"}]}]}}\n\n"
    );

    let merged = convert_stream_text(input).await;

    assert_eq!(merged.matches("\"type\":\"thinking_delta\"").count(), 1);
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_terminal_output_does_not_duplicate_streamed_text() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_text\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"item_id\":\"msg_text\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_text\",\"output_index\":0,\"content_index\":0,\"delta\":\"Already streamed.\"}\n\n",
        "event: response.output_text.done\n",
        "data: {\"type\":\"response.output_text.done\",\"item_id\":\"msg_text\",\"output_index\":0,\"content_index\":0,\"text\":\"Already streamed.\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"msg_text\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Already streamed.\",\"annotations\":[]}]}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_text\",\"model\":\"gpt-5.6\",\"status\":\"completed\",\"output\":[{\"id\":\"msg_text\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Already streamed.\",\"annotations\":[]}]}]}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    let text_deltas: Vec<String> = sse_data_values(&merged)
        .into_iter()
        .filter(|event| event.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta"))
        .filter_map(|event| {
            event
                .pointer("/delta/text")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .collect();

    assert_eq!(text_deltas, vec!["Already streamed."]);
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_output_item_done_emits_text_when_deltas_are_missing() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_done_text\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"msg_done_text\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Recovered from the completed item.\",\"annotations\":[]}]}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_done_text\",\"model\":\"gpt-5.6\",\"status\":\"completed\"}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    let text_deltas: Vec<String> = sse_data_values(&merged)
        .into_iter()
        .filter(|event| event.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta"))
        .filter_map(|event| {
            event
                .pointer("/delta/text")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .collect();

    assert_eq!(text_deltas, vec!["Recovered from the completed item."]);
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_final_event_without_blank_line_is_processed() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("\"stop_reason\":\"end_turn\""));
    assert_eq!(merged.matches("event: message_stop").count(), 1);
    assert!(!merged.contains("stream_truncated"));
}

#[tokio::test]
async fn test_clean_eof_after_partial_text_is_explicitly_incomplete() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("\"stop_reason\":\"max_tokens\""));
    assert!(merged.contains("event: content_block_stop"));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_hosted_web_search_option_does_not_buffer_without_search() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"partial\"}\n\n"
    );

    let merged = convert_stream_text_with_web_search_name(input, "web_search").await;
    let text_deltas: Vec<String> = sse_data_values(&merged)
        .into_iter()
        .filter(|event| event.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta"))
        .filter_map(|event| {
            event
                .pointer("/delta/text")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .collect();

    assert_eq!(text_deltas, vec!["partial"]);
    assert!(!merged.contains("event: ping"));
    assert!(merged.contains("\"stop_reason\":\"max_tokens\""));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_clean_eof_during_tool_arguments_is_error() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-5\"}}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"exec\",\"delta\":\"{\\\"cmd\\\":\"}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("event: error"));
    assert!(merged.contains("stream_truncated"));
    assert!(!merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_stream_request_with_complete_json_response_is_converted() {
    let input = r#"{
        "id":"resp_json",
        "status":"completed",
        "model":"gpt-5",
        "output":[{"type":"message","content":[{"type":"output_text","text":"hello"}]}],
        "usage":{"input_tokens":4,"output_tokens":1}
    }"#;

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("event: message_start"));
    assert!(merged.contains("\"text\":\"hello\""));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_stream_request_with_failed_json_response_is_error() {
    let input = r#"{
        "id":"resp_json",
        "status":"failed",
        "error":{"type":"server_error","message":"json backend failed"},
        "output":[]
    }"#;

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("event: error"));
    assert!(merged.contains("json backend failed"));
    assert!(!merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_streaming_conversion_with_wrapped_response_events() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-4o\",\"usage\":{\"input_tokens\":12,\"output_tokens\":0}}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"get_weather\"}}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"delta\":\"{\\\"city\\\":\\\"Tokyo\\\"}\"}\n\n",
        "event: response.function_call_arguments.done\n",
        "data: {\"type\":\"response.function_call_arguments.done\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":12,\"output_tokens\":3}}}\n\n"
    );

    let upstream = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(
        input.as_bytes().to_vec(),
    ))]);
    let converted = create_anthropic_sse_stream_from_responses(upstream);
    let chunks: Vec<_> = converted.collect().await;

    let merged = chunks
        .into_iter()
        .map(|c| String::from_utf8_lossy(c.unwrap().as_ref()).to_string())
        .collect::<String>();

    assert!(merged.contains("\"type\":\"message_start\""));
    assert!(merged.contains("\"id\":\"resp_1\""));
    assert!(merged.contains("\"model\":\"gpt-4o\""));
    assert!(merged.contains("\"type\":\"tool_use\""));
    assert!(merged.contains("\"name\":\"get_weather\""));
    assert!(merged.contains("\"type\":\"input_json_delta\""));
    assert!(merged.contains("\"stop_reason\":\"tool_use\""));
    assert!(merged.contains("\"input_tokens\":12"));
    assert!(merged.contains("\"output_tokens\":3"));
    assert!(merged.contains("\"type\":\"message_stop\""));
}
