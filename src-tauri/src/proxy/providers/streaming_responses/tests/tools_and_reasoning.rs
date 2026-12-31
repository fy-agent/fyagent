use super::*;

#[tokio::test]
async fn test_streaming_read_tool_drops_empty_pages() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_read\",\"model\":\"gpt-5.5\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"fc_read\",\"type\":\"function_call\",\"call_id\":\"call_read\",\"name\":\"Read\"}}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_read\",\"delta\":\"{\\\"file_path\\\":\\\"/tmp/demo.py\\\",\\\"limit\\\":2000,\\\"offset\\\":0,\\\"pages\\\":\\\"\\\"}\"}\n\n",
        "event: response.function_call_arguments.done\n",
        "data: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_read\",\"arguments\":\"{\\\"file_path\\\":\\\"/tmp/demo.py\\\",\\\"limit\\\":2000,\\\"offset\\\":0,\\\"pages\\\":\\\"\\\"}\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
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

    assert!(merged.contains("\"name\":\"Read\""));
    assert!(merged.contains("\"partial_json\":\"{\\\"file_path\\\":\\\"/tmp/demo.py\\\",\\\"limit\\\":2000,\\\"offset\\\":0}"));
    assert!(!merged.contains("\\\"pages\\\":\\\"\\\""));
}

#[tokio::test]
async fn test_streaming_read_tool_duplicate_start_preserves_buffered_args() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_read\",\"model\":\"gpt-5.5\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"fc_read\",\"type\":\"function_call\",\"call_id\":\"call_read\",\"name\":\"Read\"}}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_read\",\"delta\":\"{\\\"file_path\\\":\\\"/tmp/demo.py\\\",\\\"limit\\\":2000,\\\"offset\\\":0,\\\"pages\\\":\\\"\\\"}\"}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"fc_read\",\"type\":\"function_call\",\"call_id\":\"call_read\",\"name\":\"Read\"}}\n\n",
        "event: response.function_call_arguments.done\n",
        "data: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_read\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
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

    assert_eq!(merged.matches("event: content_block_start").count(), 1);
    assert_eq!(merged.matches("event: content_block_stop").count(), 1);
    assert!(merged.contains("\"partial_json\":\"{\\\"file_path\\\":\\\"/tmp/demo.py\\\",\\\"limit\\\":2000,\\\"offset\\\":0}"));
    assert!(!merged.contains("\\\"pages\\\":\\\"\\\""));
}

#[tokio::test]
async fn test_streaming_conversion_interleaved_tool_deltas_by_item_id() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_2\",\"model\":\"gpt-4o\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"first_tool\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"fc_2\",\"type\":\"function_call\",\"call_id\":\"call_2\",\"name\":\"second_tool\"}}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_2\",\"delta\":\"{\\\"b\\\":2}\"}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"delta\":\"{\\\"a\\\":1}\"}\n\n",
        "event: response.function_call_arguments.done\n",
        "data: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_1\"}\n\n",
        "event: response.function_call_arguments.done\n",
        "data: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_2\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":8,\"output_tokens\":4}}}\n\n"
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

    let events: Vec<Value> = merged
        .split("\n\n")
        .filter_map(|block| {
            let data = block
                .lines()
                .find_map(|line| strip_sse_field(line, "data"))?;
            serde_json::from_str::<Value>(data).ok()
        })
        .collect();

    let mut tool_index_by_call: HashMap<String, u64> = HashMap::new();
    for event in &events {
        if event.get("type").and_then(|v| v.as_str()) == Some("content_block_start") {
            let cb = event.get("content_block");
            if cb.and_then(|v| v.get("type")).and_then(|v| v.as_str()) == Some("tool_use") {
                if let (Some(call_id), Some(index)) = (
                    cb.and_then(|v| v.get("id")).and_then(|v| v.as_str()),
                    event.get("index").and_then(|v| v.as_u64()),
                ) {
                    tool_index_by_call.insert(call_id.to_string(), index);
                }
            }
        }
    }

    let delta_indices: Vec<u64> = events
        .iter()
        .filter(|event| {
            event.get("type").and_then(|v| v.as_str()) == Some("content_block_delta")
                && event.pointer("/delta/type").and_then(|v| v.as_str()) == Some("input_json_delta")
        })
        .filter_map(|event| event.get("index").and_then(|v| v.as_u64()))
        .collect();

    assert_eq!(delta_indices.len(), 2);
    assert_eq!(delta_indices[0], *tool_index_by_call.get("call_2").unwrap());
    assert_eq!(delta_indices[1], *tool_index_by_call.get("call_1").unwrap());
    assert_ne!(
        tool_index_by_call.get("call_1"),
        tool_index_by_call.get("call_2")
    );
}

#[tokio::test]
async fn test_streaming_tool_done_arguments_fallback_without_deltas() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_done\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"fc_done\",\"type\":\"function_call\",\"call_id\":\"call_done\",\"name\":\"lookup\",\"arguments\":\"\"}}\n\n",
        "event: response.function_call_arguments.done\n",
        "data: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_done\",\"output_index\":0,\"item\":{\"id\":\"fc_done\",\"type\":\"function_call\",\"arguments\":\"{\\\"q\\\":\\\"rust\\\"}\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
    );
    let upstream = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(input))]);
    let merged = create_anthropic_sse_stream_from_responses(upstream)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .map(|chunk| String::from_utf8_lossy(chunk.unwrap().as_ref()).to_string())
        .collect::<String>();

    assert!(merged.contains("\"partial_json\":\"{\\\"q\\\":\\\"rust\\\"}\""));
    assert_eq!(merged.matches("event: content_block_stop").count(), 1);
}

#[tokio::test]
async fn test_official_reasoning_events_emit_signature_before_stop() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_reason\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"rs_1\",\"type\":\"reasoning\",\"summary\":[]}}\n\n",
        "event: response.reasoning_summary_part.added\n",
        "data: {\"type\":\"response.reasoning_summary_part.added\",\"item_id\":\"rs_1\",\"output_index\":0,\"summary_index\":0,\"part\":{\"type\":\"summary_text\",\"text\":\"\"}}\n\n",
        "event: response.reasoning_summary_text.delta\n",
        "data: {\"type\":\"response.reasoning_summary_text.delta\",\"item_id\":\"rs_1\",\"output_index\":0,\"summary_index\":0,\"delta\":\"Need a tool.\"}\n\n",
        "event: response.reasoning_summary_text.done\n",
        "data: {\"type\":\"response.reasoning_summary_text.done\",\"item_id\":\"rs_1\",\"output_index\":0,\"summary_index\":0,\"text\":\"Need a tool.\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"rs_1\",\"type\":\"reasoning\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"Need a tool.\"}],\"encrypted_content\":\"opaque\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n"
    );
    let upstream = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(input))]);
    let merged = create_anthropic_sse_stream_from_responses(upstream)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .map(|chunk| String::from_utf8_lossy(chunk.unwrap().as_ref()).to_string())
        .collect::<String>();

    assert!(merged.contains("\"type\":\"thinking_delta\""));
    assert!(merged.contains("\"type\":\"signature_delta\""));
    let signature_position = merged.find("signature_delta").unwrap();
    let stop_position = merged.find("event: content_block_stop").unwrap();
    assert!(signature_position < stop_position);
    assert!(!merged[stop_position..].contains("content_block_delta"));
}

#[tokio::test]
async fn test_streaming_reasoning_delta_emits_thinking_blocks() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_r\",\"model\":\"o3\",\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\n\n",
        "event: response.reasoning.delta\n",
        "data: {\"type\":\"response.reasoning.delta\",\"delta\":\"Let me \"}\n\n",
        "event: response.reasoning.delta\n",
        "data: {\"type\":\"response.reasoning.delta\",\"delta\":\"think...\"}\n\n",
        "event: response.reasoning.done\n",
        "data: {\"type\":\"response.reasoning.done\"}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"part\":{\"type\":\"output_text\",\"text\":\"\"},\"output_index\":0,\"content_index\":0}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"42\",\"output_index\":0,\"content_index\":0}\n\n",
        "event: response.content_part.done\n",
        "data: {\"type\":\"response.content_part.done\",\"output_index\":0,\"content_index\":0}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":10}}}\n\n"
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

    // Should contain thinking block start, thinking delta, and text content
    assert!(
        merged.contains("\"type\":\"thinking\""),
        "should emit thinking content_block_start"
    );
    assert!(
        merged.contains("\"type\":\"thinking_delta\""),
        "should emit thinking_delta"
    );
    assert!(
        merged.contains("\"thinking\":\"Let me \"") && merged.contains("\"thinking\":\"think...\""),
        "should contain both thinking deltas"
    );
    assert!(
        merged.contains("\"type\":\"text_delta\""),
        "should also emit text content"
    );
    assert!(
        merged.contains("\"text\":\"42\""),
        "should contain text delta"
    );
    assert!(merged.contains("\"stop_reason\":\"end_turn\""));

    let events: Vec<Value> = merged
        .split("\n\n")
        .filter_map(|block| {
            block
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .and_then(|data| serde_json::from_str(data).ok())
        })
        .collect();
    let thinking_starts: Vec<&Value> = events
        .iter()
        .filter(|event| {
            event.get("type").and_then(Value::as_str) == Some("content_block_start")
                && event.pointer("/content_block/type").and_then(Value::as_str) == Some("thinking")
        })
        .collect();
    assert_eq!(
        thinking_starts.len(),
        1,
        "keyless deltas must share one block"
    );
    let thinking_index = thinking_starts[0]
        .get("index")
        .and_then(Value::as_u64)
        .unwrap();
    let thinking_delta_indices: Vec<u64> = events
        .iter()
        .filter(|event| {
            event.pointer("/delta/type").and_then(Value::as_str) == Some("thinking_delta")
        })
        .filter_map(|event| event.get("index").and_then(Value::as_u64))
        .collect();
    assert_eq!(thinking_delta_indices, vec![thinking_index, thinking_index]);

    let stop_position = events
        .iter()
        .position(|event| {
            event.get("type").and_then(Value::as_str) == Some("content_block_stop")
                && event.get("index").and_then(Value::as_u64) == Some(thinking_index)
        })
        .expect("legacy reasoning done must close the thinking block");
    let text_start_position = events
        .iter()
        .position(|event| {
            event.get("type").and_then(Value::as_str) == Some("content_block_start")
                && event.pointer("/content_block/type").and_then(Value::as_str) == Some("text")
        })
        .expect("text block must start");
    assert!(stop_position < text_start_position);
}
