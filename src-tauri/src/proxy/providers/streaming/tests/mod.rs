#![cfg(test)]
use super::*;

use futures::stream;

use futures::StreamExt;

use serde_json::Value;

use std::collections::HashMap;

use crate::proxy::providers::{
    streaming_codex_anthropic::create_responses_sse_stream_from_anthropic_observed,
    streaming_gemini::create_anthropic_sse_stream_from_gemini_observed,
    streaming_responses::create_anthropic_sse_stream_from_responses_observed,
};

use crate::proxy::usage::parser::TokenUsage;

fn upstream(wire: String) -> impl Stream<Item = Result<Bytes, std::io::Error>> {
    stream::iter([Ok(Bytes::from(wire))])
}

fn event(body: Value) -> String {
    format!("data: {body}\n\n")
}

async fn assert_cache_only_usage(
    converted: impl Stream<Item = Result<Bytes, std::io::Error>>,
    observer: ReportedTokenObserver,
    parse: fn(&[Value]) -> Option<TokenUsage>,
    wire_input_tokens: u32,
    output_reported: bool,
) {
    let mut events = Vec::new();
    for chunk in converted.collect::<Vec<_>>().await {
        let bytes = chunk.unwrap();
        events.extend(
            std::str::from_utf8(&bytes)
                .unwrap()
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .map(|data| serde_json::from_str::<Value>(data).unwrap()),
        );
    }
    let mut usage = parse(&events).expect("cache-only usage must survive conversion");
    observer.apply(&mut usage);
    assert_eq!(usage.cache_read_tokens, 100);
    assert_eq!(usage.input_tokens, wire_input_tokens);
    assert_eq!(usage.output_tokens, 0);
    assert!(usage.input_reported);
    assert_eq!(usage.output_reported, output_reported);
}

async fn collect_anthropic_events(input: &str) -> Vec<Value> {
    let upstream = stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(
        input.as_bytes().to_vec(),
    ))]);
    let converted = create_anthropic_sse_stream(upstream);
    let chunks: Vec<_> = converted.collect().await;
    let merged = chunks
        .into_iter()
        .map(|chunk| String::from_utf8_lossy(chunk.unwrap().as_ref()).to_string())
        .collect::<String>();

    merged
        .split("\n\n")
        .filter_map(|block| {
            let data = block
                .lines()
                .find_map(|line| strip_sse_field(line, "data"))?;
            serde_json::from_str::<Value>(data).ok()
        })
        .collect()
}

fn event_type(event: &Value) -> Option<&str> {
    event.get("type").and_then(|v| v.as_str())
}

fn collect_delta_text(events: &[Value], delta_type: &str, field: &str) -> String {
    events
        .iter()
        .filter(|event| {
            event_type(event) == Some("content_block_delta")
                && event.pointer("/delta/type").and_then(|v| v.as_str()) == Some(delta_type)
        })
        .map(|event| {
            event
                .pointer(field)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

fn compat_stream_input(deltas: Vec<Value>) -> String {
    let mut input = String::new();
    for delta in deltas {
        input.push_str(&format!(
            "data: {}\n\n",
            json!({"id": "compat", "model": "test-model", "choices": [{"delta": delta}]})
        ));
    }
    input.push_str(
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
    );
    input
}

fn content_chunk(id: &str, content: &str) -> String {
    format!(
            "data: {{\"id\":\"{id}\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{{\"delta\":{{\"content\":{}}}}}]}}\n\n",
            serde_json::to_string(content).unwrap()
        )
}

/// 转换流的单个 yield 即一条完整 SSE 事件，解析出 data JSON。
fn parse_event(chunk: &Bytes) -> Value {
    let text = String::from_utf8_lossy(chunk.as_ref());
    let data = text
        .lines()
        .find_map(|line| strip_sse_field(line, "data"))
        .unwrap_or_default();
    serde_json::from_str(data).expect("valid SSE data JSON")
}

async fn collect_events(parts: Vec<String>) -> Vec<Value> {
    let upstream = stream::iter(
        parts
            .into_iter()
            .map(|part| Ok::<_, std::io::Error>(Bytes::from(part))),
    );
    let converted = create_anthropic_sse_stream(upstream);
    let chunks: Vec<_> = converted.collect().await;
    chunks
        .into_iter()
        .map(|chunk| parse_event(&chunk.unwrap()))
        .collect()
}

/// content_block_start / content_block_stop 的先后顺序，形如 "start:0:text"。
fn block_boundaries(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| {
            let index = event.get("index").and_then(|v| v.as_u64())?;
            match event_type(event)? {
                "content_block_start" => Some(format!(
                    "start:{index}:{}",
                    event
                        .pointer("/content_block/type")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                )),
                "content_block_stop" => Some(format!("stop:{index}")),
                _ => None,
            }
        })
        .collect()
}

mod streaming;
mod streaming_cases;
