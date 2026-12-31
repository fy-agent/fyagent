#![cfg(test)]
use super::*;

#[tokio::test]
async fn chat_and_gemini_streams_preserve_cache_only_usage_presence() {
    for reported in [false, true] {
        let mut usage = json!({"prompt_tokens":100,"prompt_tokens_details":{"cached_tokens":100}});
        let mut meta = json!({"promptTokenCount":100,"cachedContentTokenCount":100});
        if reported {
            usage["completion_tokens"] = json!(0);
            meta["totalTokenCount"] = json!(100);
        }
        let wire = event(
            json!({"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}],"usage":usage}),
        ) + "data: [DONE]\n\n";
        let observer = ReportedTokenObserver::new(true);
        let converted = create_anthropic_sse_stream_observed(upstream(wire), observer.clone());
        assert_cache_only_usage(
            converted,
            observer,
            TokenUsage::from_claude_stream_events,
            0,
            reported,
        )
        .await;

        let wire = event(
            json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"text":"ok"}]}}],"usageMetadata":meta}),
        );
        let observer = ReportedTokenObserver::new(true);
        let converted = create_anthropic_sse_stream_from_gemini_observed(
            upstream(wire),
            None,
            None,
            None,
            None,
            observer.clone(),
        );
        assert_cache_only_usage(
            converted,
            observer,
            TokenUsage::from_claude_stream_events,
            0,
            reported,
        )
        .await;
    }
}

#[tokio::test]
async fn responses_and_anthropic_streams_preserve_usage_presence_in_sse_and_json_fallbacks() {
    for reported in [false, true] {
        let mut responses = json!({
            "id":"resp_1","model":"fixture","status":"completed",
            "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}],
            "usage":{"input_tokens":100,"input_tokens_details":{"cached_tokens":100}}
        });
        let mut message = json!({
            "id":"msg_1","type":"message","model":"fixture","role":"assistant",
            "content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn",
            "usage":{"input_tokens":0,"cache_read_input_tokens":100}
        });
        let mut delta =
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{}});
        if reported {
            responses["usage"]["output_tokens"] = json!(0);
            message["usage"]["output_tokens"] = json!(0);
            delta["usage"]["output_tokens"] = json!(0);
        }
        let responses_sse = event(json!({"type":"response.completed","response":responses}));
        for wire in [responses_sse, responses.to_string()] {
            let observer = ReportedTokenObserver::new(true);
            let converted = create_anthropic_sse_stream_from_responses_observed(
                upstream(wire),
                None,
                None,
                observer.clone(),
            );
            assert_cache_only_usage(
                converted,
                observer,
                TokenUsage::from_claude_stream_events,
                0,
                reported,
            )
            .await;
        }
        let mut start = message.clone();
        start["usage"]
            .as_object_mut()
            .unwrap()
            .remove("output_tokens");
        let anthropic_sse = event(json!({"type":"message_start","message":start}))
            + &event(delta)
            + &event(json!({"type":"message_stop"}));
        for wire in [anthropic_sse, message.to_string()] {
            let observer = ReportedTokenObserver::new(true);
            let converted = create_responses_sse_stream_from_anthropic_observed(
                upstream(wire),
                Default::default(),
                observer.clone(),
            );
            // The Responses wire format includes cache reads in input_tokens.
            assert_cache_only_usage(
                converted,
                observer,
                TokenUsage::from_codex_stream_events_auto,
                100,
                reported,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn compat_stream_empty_reasoning_does_not_split_text_blocks() {
    for field in ["reasoning", "reasoning_content"] {
        let mut empty = json!({});
        empty[field] = json!("");
        let mut final_text = empty.clone();
        final_text["content"] = json!("world");
        let events = collect_anthropic_events(&compat_stream_input(vec![
            json!({"content": "Hello "}),
            empty,
            final_text,
        ]))
        .await;
        let starts = events
            .iter()
            .filter(|event| event_type(event) == Some("content_block_start"))
            .map(|event| {
                (
                    event["index"].clone(),
                    event["content_block"]["type"].clone(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(starts, vec![(json!(0), json!("text"))], "{field}");
        assert!(!events
            .iter()
            .any(|event| event["delta"]["type"] == "thinking_delta"));
        let text = events
            .iter()
            .filter(|event| event["delta"]["type"] == "text_delta")
            .map(|event| {
                assert_eq!(event["index"], 0);
                event["delta"]["text"].as_str().unwrap()
            })
            .collect::<String>();
        assert_eq!(text, "Hello world");
        assert_eq!(
            events
                .iter()
                .filter(|event| event_type(event) == Some("content_block_stop"))
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event_type(event) == Some("message_stop"))
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn compat_stream_preserves_real_reasoning_and_whitespace_deltas() {
    for field in ["reasoning", "reasoning_content"] {
        let deltas = [" ", "\n", "inspect files"]
            .into_iter()
            .map(|text| {
                let mut delta = json!({});
                delta[field] = json!(text);
                delta
            })
            .chain(std::iter::once(json!({"content": "Ready."})))
            .collect();
        let events = collect_anthropic_events(&compat_stream_input(deltas)).await;
        let starts = events
            .iter()
            .filter(|event| event_type(event) == Some("content_block_start"))
            .map(|event| {
                (
                    event["index"].clone(),
                    event["content_block"]["type"].clone(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            starts,
            vec![(json!(0), json!("thinking")), (json!(1), json!("text"))],
            "{field}"
        );
        let reasoning = events
            .iter()
            .filter(|event| event["delta"]["type"] == "thinking_delta")
            .map(|event| {
                assert_eq!(event["index"], 0);
                event["delta"]["thinking"].as_str().unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(reasoning, vec![" ", "\n", "inspect files"]);
        assert!(events
            .iter()
            .any(|event| event["delta"]["text"] == "Ready." && event["index"] == 1));
    }
}

#[tokio::test]
async fn test_tool_call_with_mixed_sse_line_endings() {
    let input = concat!(
            "data: {\"id\":\"chatcmpl_mixed\",\"model\":\"test-model\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_0\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"README.md\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        );

    for delimiter in ["\n\r\n", "\r\n\n"] {
        let input = input.replace("\n\n", delimiter);
        for parts in [
            vec![input.clone()],
            input.chars().map(|c| c.to_string()).collect(),
        ] {
            let events = collect_events(parts).await;
            let tool_start = events.iter().find(|event| {
                event_type(event) == Some("content_block_start")
                    && event["content_block"]["type"] == "tool_use"
            });
            let tool_start = tool_start.expect("mixed delimiters must preserve the tool call");
            assert_eq!(tool_start["content_block"]["id"], "call_0");
            assert_eq!(tool_start["content_block"]["name"], "read_file");
            let arguments = collect_delta_text(&events, "input_json_delta", "/delta/partial_json");
            assert_eq!(
                serde_json::from_str::<Value>(&arguments).unwrap(),
                json!({"path": "README.md"})
            );
            assert!(events.iter().any(|event| {
                event_type(event) == Some("message_delta")
                    && event["delta"]["stop_reason"] == "tool_use"
            }));
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event_type(event) == Some("message_stop"))
                    .count(),
                1
            );
        }
    }
}

#[test]
fn test_map_stop_reason_legacy_and_filtered_values() {
    assert_eq!(
        map_stop_reason(Some("function_call")),
        Some("tool_use".to_string())
    );
    assert_eq!(
        map_stop_reason(Some("content_filter")),
        Some("end_turn".to_string())
    );
}

#[tokio::test]
async fn test_streaming_tool_calls_routed_by_index() {
    let input = concat!(
            "data: {\"id\":\"chatcmpl_1\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_0\",\"type\":\"function\",\"function\":{\"name\":\"first_tool\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_1\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"second_tool\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_1\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"function\":{\"arguments\":\"{\\\"b\\\":2}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_1\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"a\\\":1}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_1\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":8,\"completion_tokens\":4}}\n\n",
            "data: [DONE]\n\n"
        );

    let upstream = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(
        input.as_bytes().to_vec(),
    ))]);
    let converted = create_anthropic_sse_stream(upstream);
    let chunks: Vec<_> = converted.collect().await;

    let merged = chunks
        .into_iter()
        .map(|chunk| String::from_utf8_lossy(chunk.unwrap().as_ref()).to_string())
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
        if event.get("type").and_then(|v| v.as_str()) == Some("content_block_start")
            && event
                .pointer("/content_block/type")
                .and_then(|v| v.as_str())
                == Some("tool_use")
        {
            if let (Some(call_id), Some(index)) = (
                event.pointer("/content_block/id").and_then(|v| v.as_str()),
                event.get("index").and_then(|v| v.as_u64()),
            ) {
                tool_index_by_call.insert(call_id.to_string(), index);
            }
        }
    }

    assert_eq!(tool_index_by_call.len(), 2);
    assert_ne!(
        tool_index_by_call.get("call_0"),
        tool_index_by_call.get("call_1")
    );

    let deltas: Vec<(u64, String)> = events
        .iter()
        .filter(|event| {
            event.get("type").and_then(|v| v.as_str()) == Some("content_block_delta")
                && event.pointer("/delta/type").and_then(|v| v.as_str()) == Some("input_json_delta")
        })
        .filter_map(|event| {
            let index = event.get("index").and_then(|v| v.as_u64())?;
            let partial_json = event
                .pointer("/delta/partial_json")
                .and_then(|v| v.as_str())?
                .to_string();
            Some((index, partial_json))
        })
        .collect();

    assert_eq!(deltas.len(), 2);
    let second_idx = deltas
        .iter()
        .find_map(|(index, payload)| (payload == "{\"b\":2}").then_some(*index))
        .unwrap();
    let first_idx = deltas
        .iter()
        .find_map(|(index, payload)| (payload == "{\"a\":1}").then_some(*index))
        .unwrap();

    assert_eq!(second_idx, *tool_index_by_call.get("call_1").unwrap());
    assert_eq!(first_idx, *tool_index_by_call.get("call_0").unwrap());

    assert!(events.iter().any(|event| {
        event.get("type").and_then(|v| v.as_str()) == Some("message_delta")
            && event.pointer("/delta/stop_reason").and_then(|v| v.as_str()) == Some("tool_use")
    }));
}

#[tokio::test]
async fn test_streaming_delays_tool_start_until_id_and_name_ready() {
    let input = concat!(
            "data: {\"id\":\"chatcmpl_2\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"a\\\":\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_2\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_0\",\"type\":\"function\",\"function\":{\"name\":\"first_tool\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_2\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"1}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_2\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":6,\"completion_tokens\":2}}\n\n",
            "data: [DONE]\n\n"
        );

    let upstream = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(
        input.as_bytes().to_vec(),
    ))]);
    let converted = create_anthropic_sse_stream(upstream);
    let chunks: Vec<_> = converted.collect().await;
    let merged = chunks
        .into_iter()
        .map(|chunk| String::from_utf8_lossy(chunk.unwrap().as_ref()).to_string())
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

    let starts: Vec<&Value> = events
        .iter()
        .filter(|event| {
            event.get("type").and_then(|v| v.as_str()) == Some("content_block_start")
                && event
                    .pointer("/content_block/type")
                    .and_then(|v| v.as_str())
                    == Some("tool_use")
        })
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0]
            .pointer("/content_block/id")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        "call_0"
    );
    assert_eq!(
        starts[0]
            .pointer("/content_block/name")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        "first_tool"
    );

    let deltas: Vec<&str> = events
        .iter()
        .filter(|event| {
            event.get("type").and_then(|v| v.as_str()) == Some("content_block_delta")
                && event.pointer("/delta/type").and_then(|v| v.as_str()) == Some("input_json_delta")
        })
        .filter_map(|event| {
            event
                .pointer("/delta/partial_json")
                .and_then(|v| v.as_str())
        })
        .collect();
    assert!(deltas.contains(&"{\"a\":"));
    assert!(deltas.contains(&"1}"));
}

#[tokio::test]
async fn test_streaming_chinese_split_across_chunks_no_replacement_chars() {
    // "你好" split across two TCP chunks inside a streaming text delta.
    // Before the fix, from_utf8_lossy would produce U+FFFD for each half.
    let full = concat!(
            "data: {\"id\":\"chatcmpl_3\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_3\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2}}\n\n",
            "data: [DONE]\n\n"
        );
    let bytes = full.as_bytes();

    // Find "你" in the byte stream and split inside it
    let ni_start = bytes.windows(3).position(|w| w == "你".as_bytes()).unwrap();
    let split_point = ni_start + 1; // split after first byte of "你"

    let chunk1 = Bytes::from(bytes[..split_point].to_vec());
    let chunk2 = Bytes::from(bytes[split_point..].to_vec());

    let upstream = stream::iter(vec![
        Ok::<_, std::io::Error>(chunk1),
        Ok::<_, std::io::Error>(chunk2),
    ]);
    let converted = create_anthropic_sse_stream(upstream);
    let chunks: Vec<_> = converted.collect().await;

    let merged = chunks
        .into_iter()
        .map(|chunk| String::from_utf8_lossy(chunk.unwrap().as_ref()).to_string())
        .collect::<String>();

    // Must contain the original Chinese characters, not replacement chars
    assert!(
        merged.contains("你好"),
        "expected '你好' in output, got replacement chars (U+FFFD)"
    );
    assert!(
        !merged.contains('\u{FFFD}'),
        "output must not contain U+FFFD replacement characters"
    );
}

#[tokio::test]
async fn test_duplicate_finish_reason_emits_only_one_message_delta() {
    // Simulates OpenRouter behavior where two chunks carry finish_reason:
    // first with null usage, second with populated usage.
    let input = concat!(
            "data: {\"id\":\"chatcmpl_dup\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"id\":\"chatcmpl_dup\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}\n\n",
            "data: [DONE]\n\n"
        );

    let upstream = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(
        input.as_bytes().to_vec(),
    ))]);
    let converted = create_anthropic_sse_stream(upstream);
    let chunks: Vec<_> = converted.collect().await;

    let merged = chunks
        .into_iter()
        .map(|chunk| String::from_utf8_lossy(chunk.unwrap().as_ref()).to_string())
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

    let message_deltas: Vec<&Value> = events
        .iter()
        .filter(|e| e.get("type").and_then(|v| v.as_str()) == Some("message_delta"))
        .collect();

    assert_eq!(
        message_deltas.len(),
        1,
        "duplicate finish_reason chunks must produce exactly one message_delta, got {}: {:?}",
        message_deltas.len(),
        message_deltas
    );

    assert_eq!(message_deltas[0]["usage"]["input_tokens"], 10);
    assert_eq!(message_deltas[0]["usage"]["output_tokens"], 5);

    let message_stops = events
        .iter()
        .filter(|e| e.get("type").and_then(|v| v.as_str()) == Some("message_stop"))
        .count();
    assert_eq!(message_stops, 1, "message_stop must only be emitted once");
}

#[tokio::test]
async fn test_usage_only_chunk_after_finish_reason_updates_message_delta_usage() {
    let input = concat!(
            "data: {\"id\":\"chatcmpl_split\",\"model\":\"glm-5.1\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"tool-0924\",\"type\":\"function\",\"function\":{\"name\":\"Bash\",\"arguments\":\"{\\\"command\\\":\\\"pwd\\\"}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_split\",\"model\":\"glm-5.1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":13312,\"completion_tokens\":79,\"prompt_tokens_details\":{\"cached_tokens\":100}}}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;
    let message_deltas: Vec<&Value> = events
        .iter()
        .filter(|event| event_type(event) == Some("message_delta"))
        .collect();
    let message_stops = events
        .iter()
        .filter(|event| event_type(event) == Some("message_stop"))
        .count();

    assert_eq!(message_deltas.len(), 1);
    assert_eq!(message_stops, 1);

    let message_delta = message_deltas[0];
    assert_eq!(
        message_delta
            .pointer("/delta/stop_reason")
            .and_then(|v| v.as_str()),
        Some("tool_use")
    );
    assert_eq!(
        message_delta
            .pointer("/usage/input_tokens")
            .and_then(|v| v.as_u64()),
        Some(13212)
    );
    assert_eq!(
        message_delta
            .pointer("/usage/output_tokens")
            .and_then(|v| v.as_u64()),
        Some(79)
    );
    assert_eq!(
        message_delta
            .pointer("/usage/cache_read_input_tokens")
            .and_then(|v| v.as_u64()),
        Some(100)
    );
}

#[tokio::test]
async fn test_usage_chunk_subtracts_cache_read_and_creation_from_input() {
    // prompt_tokens(1000) 含 cache_read(600) 与 cache_creation(300)；转 Anthropic 后
    // input 应为 fresh，守恒：input(100) + cache_read(600) + cache_creation(300) == prompt(1000)。
    let input = concat!(
            "data: {\"id\":\"chatcmpl_cc\",\"model\":\"glm-5.1\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"tool-1\",\"type\":\"function\",\"function\":{\"name\":\"Bash\",\"arguments\":\"{\\\"command\\\":\\\"pwd\\\"}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_cc\",\"model\":\"glm-5.1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1000,\"completion_tokens\":50,\"prompt_tokens_details\":{\"cached_tokens\":600,\"cache_write_tokens\":300}}}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;
    let message_delta = events
        .iter()
        .find(|event| event_type(event) == Some("message_delta"))
        .expect("should emit message_delta with usage");

    // fresh input = 1000 - 600 - 300 = 100
    assert_eq!(
        message_delta
            .pointer("/usage/input_tokens")
            .and_then(|v| v.as_u64()),
        Some(100)
    );
    assert_eq!(
        message_delta
            .pointer("/usage/cache_read_input_tokens")
            .and_then(|v| v.as_u64()),
        Some(600)
    );
    assert_eq!(
        message_delta
            .pointer("/usage/cache_creation_input_tokens")
            .and_then(|v| v.as_u64()),
        Some(300)
    );
}

#[tokio::test]
async fn test_usage_chunk_clamps_input_to_zero_when_cache_exceeds_prompt() {
    // prompt(100) < cache_read(80)+cache_creation(50)=130：saturating 钳到 0，防下溢。
    // 钉桩：阻止未来把 saturating_sub 误改成普通减法(debug panic / release wrap)。
    let input = concat!(
            "data: {\"id\":\"chatcmpl_uf\",\"model\":\"glm-5.1\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"tool-1\",\"type\":\"function\",\"function\":{\"name\":\"Bash\",\"arguments\":\"{\\\"command\\\":\\\"pwd\\\"}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_uf\",\"model\":\"glm-5.1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":50,\"prompt_tokens_details\":{\"cached_tokens\":80},\"cache_creation_input_tokens\":50}}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;
    let message_delta = events
        .iter()
        .find(|event| event_type(event) == Some("message_delta"))
        .expect("should emit message_delta with usage");

    assert_eq!(
        message_delta
            .pointer("/usage/input_tokens")
            .and_then(|v| v.as_u64()),
        Some(0)
    );
    assert_eq!(
        message_delta
            .pointer("/usage/cache_read_input_tokens")
            .and_then(|v| v.as_u64()),
        Some(80)
    );
    assert_eq!(
        message_delta
            .pointer("/usage/cache_creation_input_tokens")
            .and_then(|v| v.as_u64()),
        Some(50)
    );
}

#[tokio::test]
async fn test_message_delta_includes_zero_usage_when_stream_has_no_usage() {
    let input = concat!(
            "data: {\"id\":\"chatcmpl_no_usage\",\"model\":\"gpt-5.5\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_0\",\"type\":\"function\",\"function\":{\"name\":\"get_time\",\"arguments\":\"{}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_no_usage\",\"model\":\"gpt-5.5\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;
    let message_deltas: Vec<&Value> = events
        .iter()
        .filter(|event| event_type(event) == Some("message_delta"))
        .collect();

    assert_eq!(message_deltas.len(), 1);
    let message_delta = message_deltas[0];
    assert_eq!(
        message_delta
            .pointer("/delta/stop_reason")
            .and_then(|v| v.as_str()),
        Some("tool_use")
    );
    assert_eq!(
        message_delta
            .pointer("/usage/input_tokens")
            .and_then(|v| v.as_u64()),
        Some(0)
    );
    assert_eq!(
        message_delta
            .pointer("/usage/output_tokens")
            .and_then(|v| v.as_u64()),
        Some(0)
    );
}

#[tokio::test]
async fn test_streaming_finalizes_after_finish_when_done_is_missing() {
    let input = concat!(
            "data: {\"id\":\"chatcmpl_no_done\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_no_done\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n"
        );

    let events = collect_anthropic_events(input).await;

    assert!(events.iter().any(|event| {
        event_type(event) == Some("message_delta")
            && event.pointer("/delta/stop_reason").and_then(|v| v.as_str()) == Some("end_turn")
    }));
    assert_eq!(
        events.last().and_then(|event| event_type(event)),
        Some("message_stop")
    );
}

#[tokio::test]
async fn test_stream_end_without_finish_reason_does_not_emit_success_terminal_events() {
    let input = "data: {\"id\":\"chatcmpl_truncated\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n";

    let events = collect_anthropic_events(input).await;

    assert!(!events
        .iter()
        .any(|event| event_type(event) == Some("message_delta")));
    assert!(!events
        .iter()
        .any(|event| event_type(event) == Some("message_stop")));
}

#[tokio::test]
async fn test_stream_error_does_not_emit_success_terminal_events() {
    let upstream = stream::iter(vec![Err::<Bytes, _>(std::io::Error::other(
        "upstream disconnected",
    ))]);
    let converted = create_anthropic_sse_stream(upstream);
    let chunks: Vec<_> = converted.collect().await;

    let merged = chunks
        .into_iter()
        .map(|chunk| String::from_utf8_lossy(chunk.unwrap().as_ref()).to_string())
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

    assert!(events
        .iter()
        .any(|e| e.get("type").and_then(|v| v.as_str()) == Some("error")));
    assert!(!events
        .iter()
        .any(|e| e.get("type").and_then(|v| v.as_str()) == Some("message_delta")));
    assert!(!events
        .iter()
        .any(|e| e.get("type").and_then(|v| v.as_str()) == Some("message_stop")));
}
