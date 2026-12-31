use super::*;

#[tokio::test]
async fn test_post_search_activity_preserves_mixed_block_order_and_emits_ping() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_mixed_order\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_order\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_order\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\",\"sources\":[{\"type\":\"url\",\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}]}}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"output_index\":1,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":1,\"content_index\":0,\"delta\":\"Search answer before function.\"}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":2,\"item\":{\"id\":\"fc_after_search\",\"type\":\"function_call\",\"call_id\":\"call_after_search\",\"name\":\"lookup\",\"arguments\":\"\"}}\n\n",
        "event: response.function_call_arguments.done\n",
        "data: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_after_search\",\"output_index\":2,\"arguments\":\"{\\\"query\\\":\\\"rust\\\"}\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_mixed_order\",\"status\":\"completed\",\"usage\":{\"input_tokens\":8,\"output_tokens\":5}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_name(input, "web_search_future").await;
    let events = sse_data_values(&merged);
    let starts: Vec<(&str, u64)> = events
        .iter()
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("content_block_start"))
        .filter_map(|event| {
            Some((
                event.pointer("/content_block/type")?.as_str()?,
                event.get("index")?.as_u64()?,
            ))
        })
        .collect();

    assert_eq!(
        starts,
        vec![
            ("server_tool_use", 0),
            ("web_search_tool_result", 1),
            ("text", 2),
            ("tool_use", 3),
        ]
    );
    assert!(events
        .iter()
        .any(|event| event.get("type").and_then(Value::as_str) == Some("ping")));
    assert!(events.iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("message_delta")
            && event.pointer("/delta/stop_reason").and_then(Value::as_str) == Some("tool_use")
    }));
}

#[tokio::test]
async fn test_streaming_web_search_done_with_late_id_reuses_output_index_identity() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_late_id\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_late_id\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\",\"sources\":[{\"type\":\"url\",\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}]}}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_late_id\",\"status\":\"completed\",\"usage\":{\"input_tokens\":4,\"output_tokens\":1}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_limit(input, "web_search_future", 1).await;
    let events = sse_data_values(&merged);
    let result_blocks: Vec<&Value> = events
        .iter()
        .filter_map(|event| event.get("content_block"))
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("web_search_tool_result"))
        .collect();

    assert_eq!(merged.matches("\"type\":\"server_tool_use\"").count(), 1);
    assert_eq!(result_blocks.len(), 1);
    assert_eq!(result_blocks[0]["tool_use_id"], "ws_stream_0");
    assert_eq!(
        result_blocks[0]["content"][0]["url"],
        "https://doc.rust-lang.org/"
    );
    assert!(!merged.contains("max_uses_exceeded"));
    assert!(merged.contains("\"web_search_requests\":1"));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_streaming_web_search_limit_closes_parallel_in_flight_blocks() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_parallel_limit\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_in_flight\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"ws_over_limit\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_limit(input, "web_search_future", 1).await;
    let events = sse_data_values(&merged);
    let mut started_indices: Vec<u64> = events
        .iter()
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("content_block_start"))
        .filter_map(|event| event.get("index").and_then(Value::as_u64))
        .collect();
    let mut stopped_indices: Vec<u64> = events
        .iter()
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("content_block_stop"))
        .filter_map(|event| event.get("index").and_then(Value::as_u64))
        .collect();
    started_indices.sort_unstable();
    stopped_indices.sort_unstable();

    assert_eq!(started_indices, stopped_indices);
    assert_eq!(merged.matches("\"type\":\"server_tool_use\"").count(), 2);
    assert!(merged.contains("\"error_code\":\"unavailable\""));
    assert!(merged.contains("\"error_code\":\"max_uses_exceeded\""));
    assert!(merged.contains("\"web_search_requests\":1"));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_streaming_web_search_limit_does_not_finalize_parallel_function() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_parallel_function_limit\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"fc_open\",\"type\":\"function_call\",\"call_id\":\"call_open\",\"name\":\"lookup\",\"arguments\":\"\"}}\n\n",
        "event: response.function_call_arguments.delta\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_open\",\"output_index\":0,\"delta\":\"{\\\"query\\\":\"}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"ws_allowed\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"id\":\"ws_allowed\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"allowed\"}}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":2,\"item\":{\"id\":\"ws_over_limit\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_limit(input, "web_search_future", 1).await;
    let events = sse_data_values(&merged);
    let function_index = events
        .iter()
        .find(|event| {
            event.pointer("/content_block/type").and_then(Value::as_str) == Some("tool_use")
        })
        .and_then(|event| event.get("index"))
        .and_then(Value::as_u64)
        .unwrap();

    assert!(!events.iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("content_block_stop")
            && event.get("index").and_then(Value::as_u64) == Some(function_index)
    }));
    assert!(events.iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("error")
            && event.pointer("/error/type").and_then(Value::as_str) == Some("stream_truncated")
    }));
    assert!(!merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_streaming_web_search_limit_preserves_completed_function_stop_reason() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_completed_function_limit\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"fc_done\",\"type\":\"function_call\",\"call_id\":\"call_done\",\"name\":\"lookup\",\"arguments\":\"\"}}\n\n",
        "event: response.function_call_arguments.done\n",
        "data: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_done\",\"output_index\":0,\"arguments\":\"{\\\"query\\\":\\\"rust\\\"}\"}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"ws_allowed\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"id\":\"ws_allowed\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"allowed\"}}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":2,\"item\":{\"id\":\"ws_over_limit\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_limit(input, "web_search_future", 1).await;
    let events = sse_data_values(&merged);

    assert!(events.iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("message_delta")
            && event.pointer("/delta/stop_reason").and_then(Value::as_str) == Some("tool_use")
    }));
    assert!(!events.iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("message_delta")
            && event.pointer("/delta/stop_reason").and_then(Value::as_str) == Some("end_turn")
    }));
    assert!(merged.contains("event: message_stop"));
    assert!(!merged.contains("stream_truncated"));
}

#[tokio::test]
async fn test_streaming_done_only_search_limit_does_not_finalize_parallel_reasoning() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_parallel_reasoning_limit\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"rs_open\",\"type\":\"reasoning\",\"summary\":[]}}\n\n",
        "event: response.reasoning_summary_part.added\n",
        "data: {\"type\":\"response.reasoning_summary_part.added\",\"item_id\":\"rs_open\",\"output_index\":0,\"summary_index\":0,\"part\":{\"type\":\"summary_text\",\"text\":\"\"}}\n\n",
        "event: response.reasoning_summary_text.delta\n",
        "data: {\"type\":\"response.reasoning_summary_text.delta\",\"item_id\":\"rs_open\",\"output_index\":0,\"summary_index\":0,\"delta\":\"Still reasoning\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"id\":\"ws_allowed\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"allowed\"}}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":2,\"item\":{\"id\":\"ws_over_limit\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"over limit\"}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_limit(input, "web_search_future", 1).await;
    let events = sse_data_values(&merged);
    let reasoning_index = events
        .iter()
        .find(|event| {
            event.pointer("/content_block/type").and_then(Value::as_str) == Some("thinking")
        })
        .and_then(|event| event.get("index"))
        .and_then(Value::as_u64)
        .unwrap();

    assert!(!events.iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("content_block_stop")
            && event.get("index").and_then(Value::as_u64) == Some(reasoning_index)
    }));
    assert!(events.iter().any(|event| {
        event.get("type").and_then(Value::as_str) == Some("error")
            && event.pointer("/error/type").and_then(Value::as_str) == Some("stream_truncated")
    }));
    assert!(!merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_failed_search_sources_do_not_consume_successful_search_citations() {
    let input = concat!(
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_shared_source\",\"model\":\"gpt-5.6\",\"status\":\"completed\",\"output\":[{\"id\":\"ws_failed\",\"type\":\"web_search_call\",\"status\":\"failed\",\"action\":{\"type\":\"search\",\"query\":\"failed query\",\"sources\":[{\"type\":\"url\",\"url\":\"https://example.com/shared\",\"title\":\"Failed source\"}]},\"error\":{\"code\":\"invalid_search_query\"}},{\"id\":\"ws_success\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"successful query\"}},{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Successful answer.\",\"annotations\":[{\"type\":\"url_citation\",\"url\":\"https://example.com/shared\",\"title\":\"Successful citation\"}]}]}],\"usage\":{\"input_tokens\":8,\"output_tokens\":5}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_name(input, "web_search_future").await;
    let events = sse_data_values(&merged);
    let result_blocks: Vec<&Value> = events
        .iter()
        .filter_map(|event| event.get("content_block"))
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("web_search_tool_result"))
        .collect();

    assert_eq!(result_blocks.len(), 2);
    assert_eq!(result_blocks[0]["tool_use_id"], "ws_failed");
    assert_eq!(
        result_blocks[0]["content"]["type"],
        "web_search_tool_result_error"
    );
    assert_eq!(result_blocks[1]["tool_use_id"], "ws_success");
    assert_eq!(
        result_blocks[1]["content"][0]["url"],
        "https://example.com/shared"
    );
    assert!(merged.contains("\"web_search_requests\":2"));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_terminal_web_search_reuses_stream_synthesized_id() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_no_search_id\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\"}}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_no_search_id\",\"status\":\"completed\",\"output\":[{\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\"}}],\"usage\":{\"input_tokens\":4,\"output_tokens\":1}}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    let events = sse_data_values(&merged);
    let result_blocks: Vec<&Value> = events
        .iter()
        .filter_map(|event| event.get("content_block"))
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("web_search_tool_result"))
        .collect();

    assert_eq!(merged.matches("\"type\":\"server_tool_use\"").count(), 1);
    assert_eq!(result_blocks.len(), 1);
    assert_eq!(result_blocks[0]["tool_use_id"], "ws_stream_0");
    assert!(merged.contains("\"web_search_requests\":1"));
}

#[tokio::test]
async fn test_clean_eof_after_completed_web_search_is_truncated() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_truncated_search\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_truncated\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_truncated\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\"}}}\n\n"
    );

    let merged = convert_stream_text(input).await;
    assert!(merged.contains("event: error"));
    assert!(merged.contains("stream_truncated"));
    assert!(!merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_streaming_hosted_web_search_pairs_every_call_with_its_sources() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_multi_search\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_rust\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_rust\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust language\",\"sources\":[{\"type\":\"url\",\"url\":\"https://www.rust-lang.org/\",\"title\":\"Rust\"}]}}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"ws_cargo\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"id\":\"ws_cargo\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Cargo documentation\",\"sources\":[{\"type\":\"url\",\"url\":\"https://doc.rust-lang.org/cargo/\",\"title\":\"Cargo\"}]}}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"output_index\":2,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":2,\"content_index\":0,\"delta\":\"Rust and Cargo have official documentation.\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":2,\"item\":{\"id\":\"msg_multi\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Rust and Cargo have official documentation.\",\"annotations\":[{\"type\":\"url_citation\",\"url\":\"https://www.rust-lang.org/\",\"title\":\"Rust\"},{\"type\":\"url_citation\",\"url\":\"https://doc.rust-lang.org/cargo/\",\"title\":\"Cargo\"}]}]}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_multi_search\",\"status\":\"completed\",\"usage\":{\"input_tokens\":12,\"output_tokens\":14}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_name(input, "web_search_next").await;
    let events = sse_data_values(&merged);
    let result_blocks: Vec<&Value> = events
        .iter()
        .filter_map(|event| event.get("content_block"))
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("web_search_tool_result"))
        .collect();

    assert_eq!(merged.matches("\"type\":\"server_tool_use\"").count(), 2);
    assert_eq!(result_blocks.len(), 2);
    assert_eq!(result_blocks[0]["tool_use_id"], "ws_rust");
    assert_eq!(
        result_blocks[0]["content"][0]["url"],
        "https://www.rust-lang.org/"
    );
    assert_eq!(result_blocks[1]["tool_use_id"], "ws_cargo");
    assert_eq!(
        result_blocks[1]["content"][0]["url"],
        "https://doc.rust-lang.org/cargo/"
    );
    assert!(merged.contains("\"web_search_requests\":2"));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_streaming_hosted_web_search_pairs_calls_without_sources() {
    let input = concat!(
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_multi_fallback\",\"model\":\"gpt-5.6\",\"status\":\"completed\",\"output\":[{\"id\":\"ws_first\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"first query\"}},{\"id\":\"ws_second\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"second query\"}},{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Combined answer.\",\"annotations\":[{\"type\":\"url_citation\",\"start_index\":9,\"end_index\":15,\"url\":\"https://example.com/result\",\"title\":\"Combined result\"}]}]}],\"usage\":{\"input_tokens\":8,\"output_tokens\":5}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_name(input, "web_search_next").await;
    let events = sse_data_values(&merged);
    let result_blocks: Vec<&Value> = events
        .iter()
        .filter_map(|event| event.get("content_block"))
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("web_search_tool_result"))
        .collect();

    assert_eq!(merged.matches("\"type\":\"server_tool_use\"").count(), 2);
    assert_eq!(result_blocks.len(), 2);
    assert_eq!(result_blocks[0]["tool_use_id"], "ws_first");
    assert_eq!(result_blocks[0]["content"], json!([]));
    assert_eq!(result_blocks[1]["tool_use_id"], "ws_second");
    assert_eq!(
        result_blocks[1]["content"][0]["url"],
        "https://example.com/result"
    );
    let text_deltas: Vec<&str> = events
        .iter()
        .filter(|event| event.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta"))
        .filter_map(|event| event.pointer("/delta/text").and_then(Value::as_str))
        .collect();
    assert_eq!(
        text_deltas,
        vec!["Combined [answer](https://example.com/result)."]
    );
    assert!(merged.contains("\"web_search_requests\":2"));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_terminal_only_web_search_preserves_output_order() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_order\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_order\",\"model\":\"gpt-5.6\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Before\",\"annotations\":[]}]},{\"id\":\"ws_order\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust\"}},{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"After\",\"annotations\":[]}]}],\"usage\":{\"input_tokens\":8,\"output_tokens\":4}}}\n\n"
    );

    let completed_only = &input[input.find("event: response.completed").unwrap()..];
    let incomplete = input
        .replace("response.completed", "response.incomplete")
        .replace("\"status\":\"completed\",\"output\"", "\"output\"");
    for (stream, stop_reason) in [
        (input, "end_turn"),
        (completed_only, "end_turn"),
        (incomplete.as_str(), "max_tokens"),
    ] {
        let merged =
            convert_stream_text_with_web_search_name(stream.to_owned(), "web_search").await;
        let events = sse_data_values(&merged);
        let block_types: Vec<&str> = events
            .iter()
            .filter(|event| {
                event.get("type").and_then(Value::as_str) == Some("content_block_start")
            })
            .filter_map(|event| event.pointer("/content_block/type").and_then(Value::as_str))
            .collect();
        let text_deltas: Vec<&str> = events
            .iter()
            .filter(|event| {
                event.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta")
            })
            .filter_map(|event| event.pointer("/delta/text").and_then(Value::as_str))
            .collect();

        assert_eq!(
            block_types,
            vec!["text", "server_tool_use", "web_search_tool_result", "text"]
        );
        assert_eq!(text_deltas, vec!["Before", "After"]);
        assert_eq!(merged.matches("event: message_start").count(), 1);
        assert!(merged.contains(&format!("\"stop_reason\":\"{stop_reason}\"")));
        assert!(merged.contains("event: message_stop"));
    }
}
