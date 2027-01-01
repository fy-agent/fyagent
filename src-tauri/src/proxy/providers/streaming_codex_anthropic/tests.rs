#![cfg(test)]
use super::*;
use futures::stream;

async fn run(input: &str) -> String {
    let upstream = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(
        input.as_bytes().to_vec(),
    ))]);
    let converted = create_responses_sse_stream_from_anthropic(upstream);
    let chunks: Vec<_> = converted.collect().await;
    chunks
        .into_iter()
        .map(|c| String::from_utf8_lossy(c.unwrap().as_ref()).to_string())
        .collect::<String>()
}

async fn run_with_context(input: &str, context: CodexToolContext) -> String {
    let upstream = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(
        input.as_bytes().to_vec(),
    ))]);
    create_responses_sse_stream_from_anthropic_with_context(upstream, context)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .map(|chunk| String::from_utf8_lossy(chunk.unwrap().as_ref()).to_string())
        .collect()
}

fn render_message_events(body: &Value) -> String {
    responses_sse_events_from_anthropic_message(body, CodexToolContext::default())
        .into_iter()
        .map(|chunk| String::from_utf8_lossy(&chunk).to_string())
        .collect()
}

#[test]
fn test_json_error_envelope_preserves_upstream_error() {
    let merged = render_message_events(&json!({
        "type": "error",
        "error": { "type": "authentication_error", "message": "bad key" }
    }));
    assert!(merged.contains("event: response.failed"));
    assert!(merged.contains("authentication_error"));
    assert!(merged.contains("bad key"));
    assert!(!merged.contains("stream_truncated"));
}

#[test]
fn test_json_non_object_body_returns_failed_event_not_panic() {
    // A gateway that ignores `stream:true` and returns a top-level JSON array
    // would have panicked on `message_start["content"] = …` before the guard.
    let merged = render_message_events(&json!([1, 2, 3]));
    assert!(merged.contains("event: response.failed"));
    assert!(merged.contains("invalid_response"));
}

#[test]
fn test_json_message_becomes_complete_responses_stream() {
    let merged = render_message_events(&json!({
        "id": "msg_json",
        "type": "message",
        "role": "assistant",
        "model": "claude",
        "content": [{ "type": "text", "text": "Hello" }],
        "stop_reason": "end_turn",
        "usage": { "input_tokens": 4, "output_tokens": 2 }
    }));
    assert!(merged.contains("event: response.created"));
    assert!(merged.contains("event: response.output_text.delta"));
    assert!(merged.contains("\"delta\":\"Hello\""));
    assert!(merged.contains("event: response.completed"));
    assert!(merged.contains("\"status\":\"completed\""));
    assert!(!merged.contains("event: response.failed"));
}

#[tokio::test]
async fn test_raw_json_error_body_is_not_reported_as_truncated_sse() {
    let merged = run(concat!(
        "{\n",
        "  \"type\": \"error\",\n\n",
        "  \"error\": {\"type\":\"overloaded_error\",\"message\":\"busy\"}\n",
        "}"
    ))
    .await;
    assert!(merged.contains("event: response.failed"));
    assert!(merged.contains("overloaded_error"));
    assert!(merged.contains("busy"));
    assert!(!merged.contains("stream_truncated"));
}

#[tokio::test]
async fn test_raw_json_message_body_becomes_responses_stream() {
    let merged = run(
            r#"{"id":"msg_json","type":"message","role":"assistant","model":"claude","content":[{"type":"text","text":"Hello"}],"stop_reason":"end_turn","usage":{"input_tokens":4,"output_tokens":2}}"#,
        )
        .await;
    assert!(merged.contains("event: response.output_text.delta"));
    assert!(merged.contains("\"delta\":\"Hello\""));
    assert!(merged.contains("event: response.completed"));
    assert!(!merged.contains("stream_truncated"));
}

#[tokio::test]
async fn test_text_stream() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude\",\"usage\":{\"input_tokens\":12,\"output_tokens\":0}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":3}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("event: response.created"));
    assert!(merged.contains("\"id\":\"resp_msg_1\""));
    assert!(merged.contains("\"model\":\"claude\""));
    assert!(merged.contains("event: response.output_text.delta"));
    assert!(merged.contains("\"delta\":\"Hello\""));
    assert!(merged.contains("event: response.completed"));
    assert!(merged.contains("\"status\":\"completed\""));
    assert!(merged.contains("\"input_tokens\":12"));
    assert!(merged.contains("\"output_tokens\":3"));
}

#[tokio::test]
async fn test_truncated_stream_with_output_reports_incomplete() {
    // Upstream closes after partial text but before message_delta/message_stop.
    // The partial output must be reported as incomplete, not a normal completion.
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_t1\",\"model\":\"claude\",\"usage\":{\"input_tokens\":4}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("\"delta\":\"partial\""));
    assert!(merged.contains("event: response.completed"));
    // The top-level response is incomplete (message output items keep their own
    // "completed" status, but the response status must not be "completed").
    assert!(merged.contains("\"status\":\"incomplete\""));
    assert!(merged.contains("\"reason\":\"max_output_tokens\""));
}

#[tokio::test]
async fn test_truncated_tool_call_is_not_marked_completed() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_tool_truncated\",\"model\":\"claude\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"exec\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"cmd\\\":\"}}\n\n"
        );

    let merged = run(input).await;
    assert!(merged.contains("\"status\":\"incomplete\""));
    assert!(!merged.contains("event: response.function_call_arguments.done"));
    assert!(merged.contains("\"reason\":\"max_output_tokens\""));
}

#[tokio::test]
async fn test_truncated_stream_without_output_reports_failed() {
    // Upstream closes before producing any output or terminal signal: report failed.
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_t2\",\"model\":\"claude\"}}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("event: response.failed"));
    assert!(merged.contains("stream_truncated"));
    assert!(!merged.contains("event: response.completed"));
}

#[tokio::test]
async fn test_stop_reason_without_message_stop_completes() {
    // message_delta carried the stop_reason and final usage, but the stream ended
    // before message_stop; the turn is complete and should finalize normally.
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_t3\",\"model\":\"claude\",\"usage\":{\"input_tokens\":4}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"done\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("event: response.completed"));
    assert!(merged.contains("\"status\":\"completed\""));
    assert!(!merged.contains("event: response.failed"));
}

#[tokio::test]
async fn test_tool_use_stream() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_2\",\"model\":\"claude\",\"usage\":{\"input_tokens\":5}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"get_weather\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"city\\\":\\\"Tokyo\\\"}\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":7}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("\"type\":\"function_call\""));
    assert!(merged.contains("\"call_id\":\"toolu_1\""));
    assert!(merged.contains("\"name\":\"get_weather\""));
    assert!(merged.contains("event: response.function_call_arguments.delta"));
    assert!(merged.contains("event: response.function_call_arguments.done"));
    assert!(merged.contains("\"status\":\"completed\""));
}

#[tokio::test]
async fn test_tool_use_input_only_in_start_event() {
    // Some gateways carry the full tool input on content_block_start and emit no
    // input_json_delta. The arguments must still be populated (previously empty) —
    // matching the non-streaming aggregator's behavior.
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_si\",\"model\":\"claude\",\"usage\":{\"input_tokens\":5}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_i\",\"name\":\"get_weather\",\"input\":{\"city\":\"Tokyo\"}}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":3}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("\"name\":\"get_weather\""));
    assert!(merged.contains("event: response.function_call_arguments.done"));
    // The tool arguments came from the start event, not from any delta.
    assert!(merged.contains("Tokyo"));
    assert!(merged.contains("\"status\":\"completed\""));
}

#[tokio::test]
async fn test_thinking_stream() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_3\",\"model\":\"claude\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"hmm\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("\"type\":\"reasoning\""));
    assert!(merged.contains("event: response.reasoning_summary_text.delta"));
    assert!(merged.contains("\"delta\":\"hmm\""));
    assert!(merged.contains(ANTHROPIC_THINKING_ENCRYPTED_PREFIX));
}

#[tokio::test]
async fn test_thinking_signature_is_preserved() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_sig\",\"model\":\"claude\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"hmm\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig_abc\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
    let merged = run(input).await;
    let encoded_start = merged.find(ANTHROPIC_THINKING_ENCRYPTED_PREFIX).unwrap();
    let encoded = merged[encoded_start..].split('"').next().unwrap();
    let block = decode_anthropic_thinking_block(encoded).unwrap();
    assert_eq!(block["signature"], "sig_abc");
    assert_eq!(block["thinking"], "hmm");
}

#[tokio::test]
async fn test_max_tokens_incomplete() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_4\",\"model\":\"claude\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"max_tokens\"}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("\"status\":\"incomplete\""));
    assert!(merged.contains("\"reason\":\"max_output_tokens\""));
}

#[tokio::test]
async fn test_read_tool_drops_empty_pages() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_5\",\"model\":\"claude\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_r\",\"name\":\"Read\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"file_path\\\":\\\"/tmp/x\\\",\\\"pages\\\":\\\"\\\"}\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("/tmp/x"));
    assert!(!merged.contains("pages"));
}

#[tokio::test]
async fn test_empty_read_input_finishes_as_empty_object() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_read\",\"model\":\"claude\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_r\",\"name\":\"Read\",\"input\":{}}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("\"arguments\":\"{}\""));
}

#[tokio::test]
async fn test_namespace_tool_stream_restores_namespace() {
    let context =
        super::super::transform_codex_chat::build_codex_tool_context_from_request(&json!({
            "tools": [{
                "type": "namespace",
                "name": "mcp_files",
                "tools": [{"type": "function", "name": "read", "parameters": {"type": "object"}}]
            }]
        }));
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_ns\",\"model\":\"claude\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"mcp_files__read\",\"input\":{}}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
    let merged = run_with_context(input, context).await;
    assert!(merged.contains("\"namespace\":\"mcp_files\""));
    assert!(merged.contains("\"name\":\"read\""));
}

#[tokio::test]
async fn test_final_event_without_blank_line_is_processed() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_tail\"}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"tail\"}}"
        );
    let merged = run(input).await;
    assert!(merged.contains("\"delta\":\"tail\""));
    assert!(merged.contains("\"status\":\"incomplete\""));
}

#[tokio::test]
async fn test_error_after_message_stop_does_not_emit_second_terminal_event() {
    let input = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_terminal\"}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n",
        "event: error\n",
        "data: {\"type\":\"error\",\"error\":{\"message\":\"late\"}}\n\n"
    );
    let merged = run(input).await;
    assert_eq!(merged.matches("event: response.completed").count(), 1);
    assert_eq!(merged.matches("event: response.failed").count(), 0);
}

#[tokio::test]
async fn test_error_event_becomes_failed() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_6\",\"model\":\"claude\"}}\n\n",
            "event: error\n",
            "data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"boom\"}}\n\n"
        );
    let merged = run(input).await;
    assert!(merged.contains("event: response.failed"));
    assert!(merged.contains("boom"));
}

fn compaction_context() -> CodexToolContext {
    super::super::transform_codex_chat::build_codex_tool_context_from_request(&json!({
        "input": [{ "type": "compaction_trigger" }]
    }))
}

#[tokio::test]
async fn test_compaction_turn_emits_single_compaction_item() {
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_c\",\"model\":\"claude\",\"usage\":{\"input_tokens\":9}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Summary body\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":3}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
    let merged = run_with_context(input, compaction_context()).await;
    assert_eq!(merged.matches("\"type\":\"compaction\"").count(), 2);
    let item_pos = merged.find("\"type\":\"compaction\"").unwrap();
    let completed_pos = merged.find("event: response.completed").unwrap();
    assert!(item_pos < completed_pos);
    let encoded = super::super::codex_compaction::encode_compaction_summary("Summary body");
    assert!(merged.contains(&encoded[..encoded.len().min(40)]));
}

#[tokio::test]
async fn test_truncated_compaction_turn_reports_incomplete() {
    // 截断、拒答、半路要调工具：都不是写完的摘要，不能交回压缩条目。
    for (stop_reason, expected) in [
        ("max_tokens", "max_output_tokens"),
        ("refusal", "content_filter"),
        ("tool_use", "tool_use"),
    ] {
        let input = format!(
                concat!(
                    "event: message_start\n",
                    "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_c\",\"model\":\"claude\"}}}}\n\n",
                    "event: content_block_start\n",
                    "data: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n",
                    "event: content_block_delta\n",
                    "data: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"half\"}}}}\n\n",
                    "event: message_delta\n",
                    "data: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{}\"}}}}\n\n"
                ),
                stop_reason
            );
        let merged = run_with_context(&input, compaction_context()).await;
        assert!(
            merged.contains("event: response.incomplete"),
            "{stop_reason}"
        );
        assert!(
            merged.contains(&format!("\"reason\":\"{expected}\"")),
            "{stop_reason}"
        );
        assert!(
            !merged.contains("event: response.completed"),
            "{stop_reason}"
        );
        assert!(!merged.contains("\"type\":\"compaction\""), "{stop_reason}");
    }
}

#[tokio::test]
async fn message_delta_zero_usage_does_not_clobber_message_start() {
    // 复现 5G-1：message_delta 中的 0 占位值不得覆写 message_start 中的非零输入/缓存计数
    let input = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_5g1\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":1000,\"cache_read_input_tokens\":500,\"cache_creation_input_tokens\":100,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":0,\"cache_read_input_tokens\":0,\"cache_creation_input_tokens\":0,\"output_tokens\":200}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );

    let merged = run(input).await;
    let completed = merged
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|raw| serde_json::from_str::<Value>(raw).ok())
        .find(|event| event.get("type").and_then(Value::as_str) == Some("response.completed"))
        .expect("response.completed event must be emitted");
    let usage = &completed["response"]["usage"];
    assert_eq!(usage["input_tokens"], 1600);
    assert_eq!(usage["output_tokens"], 200);
    assert_eq!(usage["input_tokens_details"]["cached_tokens"], 500);
}
