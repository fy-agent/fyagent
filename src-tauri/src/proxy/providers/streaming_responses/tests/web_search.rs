use super::*;

#[tokio::test]
async fn test_streaming_hosted_web_search_emits_anthropic_server_tool_blocks() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_search\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_123\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_123\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust official documentation\",\"sources\":[{\"type\":\"url\",\"url\":\"https://doc.rust-lang.org/\"}]}}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"output_index\":1,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":1,\"content_index\":0,\"delta\":\"Rust docs are online.\"}\n\n",
        "event: response.output_text.annotation.added\n",
        "data: {\"type\":\"response.output_text.annotation.added\",\"output_index\":1,\"content_index\":0,\"annotation_index\":0,\"annotation\":{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":9,\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}}\n\n",
        "event: response.output_text.done\n",
        "data: {\"type\":\"response.output_text.done\",\"output_index\":1,\"content_index\":0,\"text\":\"Rust docs are online.\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"id\":\"msg_123\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Rust docs are online.\",\"annotations\":[{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":9,\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}]}]}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_search\",\"status\":\"completed\",\"usage\":{\"input_tokens\":10,\"output_tokens\":12}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_name(input, "web_search_next").await;
    let events = sse_data_values(&merged);
    let content_block_types: Vec<&str> = events
        .iter()
        .filter_map(|event| event.get("content_block"))
        .filter_map(|block| block.get("type").and_then(Value::as_str))
        .collect();
    assert_eq!(
        content_block_types,
        vec!["server_tool_use", "web_search_tool_result", "text"]
    );
    assert_eq!(merged.matches("\"type\":\"server_tool_use\"").count(), 1);
    assert_eq!(
        merged
            .matches("\"type\":\"web_search_tool_result\"")
            .count(),
        1
    );
    assert!(merged.contains("\"id\":\"ws_123\""));
    assert!(merged.contains("\"name\":\"web_search_next\""));
    assert!(
        merged.contains("\"partial_json\":\"{\\\"query\\\":\\\"Rust official documentation\\\"}\"")
    );
    assert!(merged.contains("https://doc.rust-lang.org/"));
    assert!(merged.contains("\"title\":\"Rust Documentation\""));
    let text_deltas: Vec<&str> = events
        .iter()
        .filter(|event| event.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta"))
        .filter_map(|event| event.pointer("/delta/text").and_then(Value::as_str))
        .collect();
    assert_eq!(
        text_deltas,
        vec!["[Rust docs](https://doc.rust-lang.org/) are online."]
    );
    assert!(merged.contains("\"stop_reason\":\"end_turn\""));
    assert!(!merged.contains("\"stop_reason\":\"tool_use\""));
    assert!(merged.contains("\"web_search_requests\":1"));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_buffered_hosted_web_search_text_emits_keepalive_ping() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_keepalive\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_keepalive\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_keepalive\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\"}}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"output_index\":1,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"output_index\":1,\"content_index\":0,\"delta\":\"Still synthesizing the answer.\"}\n\n"
    );

    let merged = convert_raw_stream_text_with_web_search(input).await;

    assert_eq!(merged.matches("event: ping").count(), 1);
    assert!(!merged.contains("\"type\":\"text_delta\""));
}

#[tokio::test]
async fn test_terminal_search_recovery_reuses_reserved_text_index() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_recovery\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_recovery\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_recovery\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\",\"sources\":[{\"type\":\"url\",\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}]}}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"item_id\":\"msg_recovery\",\"output_index\":1,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_recovery\",\"output_index\":1,\"content_index\":0,\"delta\":\"Rust docs are online.\"}\n\n",
        "event: response.output_text.annotation.added\n",
        "data: {\"type\":\"response.output_text.annotation.added\",\"item_id\":\"msg_recovery\",\"output_index\":1,\"content_index\":0,\"annotation_index\":0,\"annotation\":{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":9,\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}}\n\n",
        "event: response.output_text.done\n",
        "data: {\"type\":\"response.output_text.done\",\"item_id\":\"msg_recovery\",\"output_index\":1,\"content_index\":0,\"text\":\"Rust docs are online.\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_recovery\",\"model\":\"gpt-5.6\",\"status\":\"completed\",\"output\":[{\"id\":\"ws_recovery\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\",\"sources\":[{\"type\":\"url\",\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}]}},{\"id\":\"msg_recovery\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Rust docs are online.\",\"annotations\":[{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":9,\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}]}]}],\"usage\":{\"input_tokens\":8,\"output_tokens\":5}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_name(input, "web_search").await;
    let events = sse_data_values(&merged);
    let started_indices: Vec<u64> = events
        .iter()
        .filter(|event| event.get("type").and_then(Value::as_str) == Some("content_block_start"))
        .filter_map(|event| event.get("index").and_then(Value::as_u64))
        .collect();
    let text_deltas: Vec<&str> = events
        .iter()
        .filter(|event| event.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta"))
        .filter_map(|event| event.pointer("/delta/text").and_then(Value::as_str))
        .collect();

    assert_eq!(started_indices, vec![0, 1, 2]);
    assert_eq!(
        text_deltas,
        vec!["[Rust docs](https://doc.rust-lang.org/) are online."]
    );
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_terminal_search_reconciles_unkeyed_buffered_text() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_unkeyed\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_unkeyed\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_unkeyed\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\"}}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Rust docs are online.\"}\n\n",
        "event: response.output_text.annotation.added\n",
        "data: {\"type\":\"response.output_text.annotation.added\",\"annotation\":{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":9,\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_unkeyed\",\"model\":\"gpt-5.6\",\"status\":\"completed\",\"output\":[{\"id\":\"ws_unkeyed\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\"}},{\"id\":\"msg_unkeyed\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Rust docs are online.\",\"annotations\":[]}]}],\"usage\":{\"input_tokens\":8,\"output_tokens\":5}}}\n\n"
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

    assert_eq!(
        text_deltas,
        vec!["[Rust docs](https://doc.rust-lang.org/) are online."]
    );
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_terminal_search_partitions_unkeyed_citations_across_text_parts() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_unkeyed_parts\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_unkeyed_parts\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_unkeyed_parts\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust and Cargo docs\"}}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Rust docs.\"}\n\n",
        "event: response.output_text.annotation.added\n",
        "data: {\"type\":\"response.output_text.annotation.added\",\"annotation\":{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":4,\"url\":\"https://www.rust-lang.org/\",\"title\":\"Rust\"}}\n\n",
        "event: response.output_text.done\n",
        "data: {\"type\":\"response.output_text.done\",\"text\":\"Rust docs.\",\"annotations\":[{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":4,\"url\":\"https://www.rust-lang.org/\",\"title\":\"Rust\"}]}\n\n",
        "event: response.content_part.done\n",
        "data: {\"type\":\"response.content_part.done\",\"part\":{\"type\":\"output_text\",\"text\":\"Rust docs.\",\"annotations\":[{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":4,\"url\":\"https://www.rust-lang.org/\",\"title\":\"Rust\"}]}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Cargo docs.\"}\n\n",
        "event: response.content_part.done\n",
        "data: {\"type\":\"response.content_part.done\",\"part\":{\"type\":\"output_text\",\"text\":\"Rust docs.\",\"annotations\":[{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":4,\"url\":\"https://www.rust-lang.org/\",\"title\":\"Rust\"}]}}\n\n",
        "event: response.output_text.annotation.added\n",
        "data: {\"type\":\"response.output_text.annotation.added\",\"annotation\":{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":5,\"url\":\"https://doc.rust-lang.org/cargo/\",\"title\":\"Cargo\"}}\n\n",
        "event: response.output_text.done\n",
        "data: {\"type\":\"response.output_text.done\",\"text\":\"Cargo docs.\",\"annotations\":[{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":5,\"url\":\"https://doc.rust-lang.org/cargo/\",\"title\":\"Cargo\"}]}\n\n",
        "event: response.content_part.done\n",
        "data: {\"type\":\"response.content_part.done\",\"part\":{\"type\":\"output_text\",\"text\":\"Cargo docs.\",\"annotations\":[{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":5,\"url\":\"https://doc.rust-lang.org/cargo/\",\"title\":\"Cargo\"}]}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_unkeyed_parts\",\"model\":\"gpt-5.6\",\"status\":\"completed\",\"output\":[{\"id\":\"ws_unkeyed_parts\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust and Cargo docs\"}},{\"id\":\"msg_unkeyed_parts\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Rust docs.\",\"annotations\":[]},{\"type\":\"output_text\",\"text\":\"Cargo docs.\",\"annotations\":[]}]}],\"usage\":{\"input_tokens\":8,\"output_tokens\":5}}}\n\n"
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

    assert_eq!(
        text_deltas,
        vec![
            "[Rust](https://www.rust-lang.org/) docs.",
            "[Cargo](https://doc.rust-lang.org/cargo/) docs."
        ]
    );
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_text_streamed_before_search_is_not_replayed_after_buffering_starts() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_transition\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"item_id\":\"msg_before\",\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_before\",\"output_index\":0,\"content_index\":0,\"delta\":\"Before search.\"}\n\n",
        "event: response.output_text.done\n",
        "data: {\"type\":\"response.output_text.done\",\"item_id\":\"msg_before\",\"output_index\":0,\"content_index\":0,\"text\":\"Before search.\"}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"ws_transition\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"id\":\"ws_transition\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\",\"sources\":[{\"type\":\"url\",\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}]}}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"item_id\":\"msg_after\",\"output_index\":2,\"content_index\":0,\"part\":{\"type\":\"output_text\",\"text\":\"\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_after\",\"output_index\":2,\"content_index\":0,\"delta\":\"Rust docs are online.\"}\n\n",
        "event: response.output_text.annotation.added\n",
        "data: {\"type\":\"response.output_text.annotation.added\",\"item_id\":\"msg_after\",\"output_index\":2,\"content_index\":0,\"annotation_index\":0,\"annotation\":{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":9,\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}}\n\n",
        "event: response.output_text.done\n",
        "data: {\"type\":\"response.output_text.done\",\"item_id\":\"msg_after\",\"output_index\":2,\"content_index\":0,\"text\":\"Rust docs are online.\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":2,\"item\":{\"id\":\"msg_after\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Rust docs are online.\",\"annotations\":[{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":9,\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}]}]}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_transition\",\"model\":\"gpt-5.6\",\"status\":\"completed\",\"output\":[{\"id\":\"msg_before\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Before search.\",\"annotations\":[]}]},{\"id\":\"ws_transition\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"Rust docs\",\"sources\":[{\"type\":\"url\",\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}]}},{\"id\":\"msg_after\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Rust docs are online.\",\"annotations\":[{\"type\":\"url_citation\",\"start_index\":0,\"end_index\":9,\"url\":\"https://doc.rust-lang.org/\",\"title\":\"Rust Documentation\"}]}]}],\"usage\":{\"input_tokens\":8,\"output_tokens\":8}}}\n\n"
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

    assert_eq!(
        text_deltas,
        vec![
            "Before search.",
            "[Rust docs](https://doc.rust-lang.org/) are online."
        ]
    );
}

#[tokio::test]
async fn test_streaming_hosted_web_search_preserves_failed_result() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_failed_search\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_failed\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_failed\",\"type\":\"web_search_call\",\"status\":\"failed\",\"action\":{\"type\":\"search\",\"query\":\"latest docs\"},\"error\":{\"code\":\"invalid_search_query\"}}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_failed_search\",\"status\":\"completed\",\"usage\":{\"input_tokens\":4,\"output_tokens\":1}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_name(input, "web_search_future").await;
    let events = sse_data_values(&merged);
    let result = events
        .iter()
        .filter_map(|event| event.get("content_block"))
        .find(|block| block.get("type").and_then(Value::as_str) == Some("web_search_tool_result"))
        .unwrap();

    assert_eq!(result["tool_use_id"], "ws_failed");
    assert_eq!(
        result["content"],
        json!({
            "type": "web_search_tool_result_error",
            "error_code": "invalid_tool_input"
        })
    );
    assert!(merged.contains("\"web_search_requests\":1"));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_streaming_incomplete_hosted_web_search_emits_error_result() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_unfinished_search\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_unfinished\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.incomplete\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_unfinished_search\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"usage\":{\"input_tokens\":4,\"output_tokens\":1}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_name(input, "web_search_future").await;
    let events = sse_data_values(&merged);
    let result = events
        .iter()
        .filter_map(|event| event.get("content_block"))
        .find(|block| block.get("type").and_then(Value::as_str) == Some("web_search_tool_result"))
        .unwrap();

    assert_eq!(result["tool_use_id"], "ws_unfinished");
    assert_eq!(
        result["content"],
        json!({
            "type": "web_search_tool_result_error",
            "error_code": "unavailable"
        })
    );
    assert!(merged.contains("\"stop_reason\":\"max_tokens\""));
    assert!(merged.contains("event: message_stop"));
}

#[tokio::test]
async fn test_streaming_hosted_web_search_enforces_max_uses() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_search_limit\",\"model\":\"gpt-5.6\"}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"ws_allowed\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"ws_allowed\",\"type\":\"web_search_call\",\"status\":\"completed\",\"action\":{\"type\":\"search\",\"query\":\"allowed query\",\"sources\":[{\"type\":\"url\",\"url\":\"https://example.com/allowed\",\"title\":\"Allowed\"}]}}}\n\n",
        "event: response.output_item.added\n",
        "data: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"ws_over_limit\",\"type\":\"web_search_call\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"must not leak\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_search_limit\",\"status\":\"completed\",\"usage\":{\"input_tokens\":4,\"output_tokens\":3}}}\n\n"
    );

    let merged = convert_stream_text_with_web_search_limit(input, "web_search_future", 1).await;
    let events = sse_data_values(&merged);
    let result_blocks: Vec<&Value> = events
        .iter()
        .filter_map(|event| event.get("content_block"))
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("web_search_tool_result"))
        .collect();

    assert_eq!(merged.matches("\"type\":\"server_tool_use\"").count(), 2);
    assert_eq!(result_blocks.len(), 2);
    assert_eq!(result_blocks[0]["tool_use_id"], "ws_allowed");
    assert_eq!(result_blocks[0]["content"][0]["title"], "Allowed");
    assert_eq!(result_blocks[1]["tool_use_id"], "ws_over_limit");
    assert_eq!(
        result_blocks[1]["content"],
        json!({
            "type": "web_search_tool_result_error",
            "error_code": "max_uses_exceeded"
        })
    );
    assert!(!merged.contains("must not leak"));
    assert!(merged.contains("\"web_search_requests\":1"));
    assert!(merged.contains("event: message_stop"));
}
