use super::*;

#[tokio::test]
async fn test_streaming_text_parts_are_merged_into_one_text_block() {
    let input = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_merge\",\"model\":\"gpt-5.4\",\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"part\":{\"type\":\"output_text\",\"text\":\"\"},\"output_index\":0,\"content_index\":0}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"你\",\"output_index\":0,\"content_index\":0}\n\n",
        "event: response.content_part.done\n",
        "data: {\"type\":\"response.content_part.done\",\"output_index\":0,\"content_index\":0}\n\n",
        "event: response.content_part.added\n",
        "data: {\"type\":\"response.content_part.added\",\"part\":{\"type\":\"output_text\",\"text\":\"\"},\"output_index\":0,\"content_index\":1}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"好\",\"output_index\":0,\"content_index\":1}\n\n",
        "event: response.content_part.done\n",
        "data: {\"type\":\"response.content_part.done\",\"output_index\":0,\"content_index\":1}\n\n",
        "event: response.output_text.done\n",
        "data: {\"type\":\"response.output_text.done\",\"output_index\":0,\"content_index\":1}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n"
    );

    let upstream = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(
        input.as_bytes().to_vec(),
    ))]);
    let converted = create_anthropic_sse_stream_from_responses(upstream);
    let chunks: Vec<_> = converted.collect().await;
    let events: Vec<Value> = chunks
        .into_iter()
        .flat_map(|chunk| {
            let bytes = chunk.unwrap();
            let text = String::from_utf8_lossy(bytes.as_ref()).to_string();
            text.split("\n\n")
                .filter_map(|block| {
                    block.lines().find_map(|line| {
                        strip_sse_field(line, "data")
                            .and_then(|payload| serde_json::from_str::<Value>(payload).ok())
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect();

    let text_starts = events
        .iter()
        .filter(|event| {
            event.get("type").and_then(|v| v.as_str()) == Some("content_block_start")
                && event
                    .pointer("/content_block/type")
                    .and_then(|v| v.as_str())
                    == Some("text")
        })
        .count();
    let text_stops = events
        .iter()
        .filter(|event| event.get("type").and_then(|v| v.as_str()) == Some("content_block_stop"))
        .count();
    let text_deltas: Vec<String> = events
        .iter()
        .filter(|event| {
            event.get("type").and_then(|v| v.as_str()) == Some("content_block_delta")
                && event.pointer("/delta/type").and_then(|v| v.as_str()) == Some("text_delta")
        })
        .filter_map(|event| {
            event
                .pointer("/delta/text")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
        })
        .collect();

    assert_eq!(text_starts, 1);
    assert_eq!(text_stops, 1);
    assert_eq!(text_deltas, vec!["你".to_string(), "好".to_string()]);
}

#[tokio::test]
async fn test_streaming_responses_chinese_split_across_chunks_no_replacement_chars() {
    // Chinese text delta split across two TCP chunks.
    let full = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_cn\",\"model\":\"gpt-4o\",\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"你好世界\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":4}}}\n\n"
    );
    let bytes = full.as_bytes();

    // Find "你" and split inside it
    let ni_start = bytes.windows(3).position(|w| w == "你".as_bytes()).unwrap();
    let split_point = ni_start + 2; // split after second byte of "你"

    let chunk1 = Bytes::from(bytes[..split_point].to_vec());
    let chunk2 = Bytes::from(bytes[split_point..].to_vec());

    let upstream = stream::iter(vec![
        Ok::<_, std::io::Error>(chunk1),
        Ok::<_, std::io::Error>(chunk2),
    ]);
    let converted = create_anthropic_sse_stream_from_responses(upstream);
    let chunks: Vec<_> = converted.collect().await;
    let merged = chunks
        .into_iter()
        .map(|c| String::from_utf8_lossy(c.unwrap().as_ref()).to_string())
        .collect::<String>();

    assert!(
        merged.contains("你好世界"),
        "expected '你好世界' in output, got replacement chars (U+FFFD)"
    );
    assert!(
        !merged.contains('\u{FFFD}'),
        "output must not contain U+FFFD replacement characters"
    );
}
