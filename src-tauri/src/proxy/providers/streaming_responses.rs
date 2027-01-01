//! OpenAI Responses API 流式转换模块
//!
//! 实现 Responses API SSE → Anthropic SSE 格式转换。
//!
//! Responses API 使用命名事件 (named events) 的生命周期模型：
//! response.created → output_item.added → content_part.added →
//! output_text.delta → content_part.done → output_item.done → response.completed
//!
//! 与 Chat Completions 的 delta chunk 模型完全不同，需要独立的状态机处理。

use super::reasoning_bridge::{encode_openai_reasoning_item, reasoning_summary_text};
use super::transform_responses::{
    build_anthropic_usage_from_responses, map_responses_stop_reason,
    merge_web_search_result_metadata, responses_to_anthropic_with_web_search_options,
    sanitize_anthropic_tool_use_input_json, text_with_url_citations, web_search_action_input,
    web_search_max_uses_exceeded_error, web_search_results_from_action,
    web_search_results_from_output_item, web_search_tool_result_error,
};
use crate::proxy::sse::{json_document_candidate, strip_sse_field, SseBuffer};
use crate::proxy::usage::parser::ReportedTokenObserver;
use bytes::Bytes;
use futures::stream::{Stream, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};

mod citation_events;
mod citation_keys;
mod citation_rendering;
mod content_events;
mod output_item_added;
mod output_item_done;
mod response_events;
mod streamed_text;
mod terminal;
mod tool_and_reasoning;
mod web_search;

use response_events::*;
use streamed_text::*;
use tool_and_reasoning::{reasoning_item_key, tool_item_key_from_added, tool_item_key_from_event};
use web_search::*;

#[derive(Clone)]
struct BufferedCitationAnnotation {
    value: Value,
    observed_text_end: usize,
    emitted: bool,
}

#[derive(Clone, Default)]
struct BufferedCitationPart {
    text: String,
    annotations: Vec<BufferedCitationAnnotation>,
    output_keys: Vec<(u64, u64)>,
    item_keys: Vec<(String, u64)>,
    emitted_bytes: usize,
    discarded: bool,
    originated_unkeyed: bool,
    received_delta: bool,
}

type BufferedCitationKeys = (Option<(u64, u64)>, Option<(String, u64)>);

#[derive(Default)]
struct BufferedCitationTextState {
    parts: Vec<BufferedCitationPart>,
    open_part: Option<usize>,
    last_unkeyed_part: Option<usize>,
    emitted_unkeyed_history: String,
    emitted_unkeyed_annotations: Vec<BufferedCitationAnnotation>,
    emitted_output_parts: HashSet<(u64, u64)>,
    emitted_item_parts: HashSet<(String, u64)>,
}

#[derive(Default)]
struct ResponseState {
    hosted_web_search_name: String,
    max_web_search_uses: Option<u64>,
    can_preserve_web_search_citations: bool,
    observer: ReportedTokenObserver,
    streamed_text: StreamedTextState,
    buffered_citation_text: BufferedCitationTextState,
    web_search_count: u64,
    message_id: Option<String>,
    current_model: Option<String>,
    has_sent_message_start: bool,
    has_tool_use: bool,
    next_content_index: u32,
    index_by_key: HashMap<String, u32>,
    open_indices: HashSet<u32>,
    fallback_open_index: Option<u32>,
    current_text_index: Option<u32>,
    preserve_web_search_citations: bool,
    tool_index_by_item_id: HashMap<String, u32>,
    tool_name_by_index: HashMap<u32, String>,
    tool_args_by_index: HashMap<u32, String>,
    tool_had_delta: HashSet<u32>,
    last_tool_index: Option<u32>,
    web_search_index_by_item_id: HashMap<String, u32>,
    web_search_id_by_index: HashMap<u32, String>,
    web_search_result_index_by_id: HashMap<String, u32>,
    web_search_ids_seen: HashSet<String>,
    web_search_ids_completed: HashSet<String>,
    web_search_limit_exceeded_id: Option<String>,
    web_search_id_order: Vec<String>,
    web_search_results_by_id: HashMap<String, Vec<Value>>,
    web_search_errors_by_id: HashMap<String, Value>,
    pending_web_search_results: Vec<Value>,
    seen_web_search_result_urls: HashSet<String>,
    reasoning_index_by_item_id: HashMap<String, u32>,
    reasoning_item_by_index: HashMap<u32, Value>,
    reasoning_text_by_index: HashMap<u32, String>,
    legacy_reasoning_index: Option<u32>,
    has_substantive_output: bool,
    terminated: bool,
}

/// 创建从 Responses API SSE 到 Anthropic SSE 的转换流
///
/// 状态机跟踪: message_id, current_model, has_sent_message_start, item/content index map
/// SSE 解析支持 named events (event: + data: 行)
#[cfg(test)]
pub fn create_anthropic_sse_stream_from_responses<E: std::error::Error + Send + 'static>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    create_anthropic_sse_stream_from_responses_with_web_search_options(stream, None, None)
}

#[cfg(test)]
pub(crate) fn create_anthropic_sse_stream_from_responses_with_web_search_options<
    E: std::error::Error + Send + 'static,
>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
    hosted_web_search_name: Option<String>,
    max_web_search_uses: Option<u64>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    create_anthropic_sse_stream_from_responses_observed(
        stream,
        hosted_web_search_name,
        max_web_search_uses,
        ReportedTokenObserver::default(),
    )
}

pub(crate) fn create_anthropic_sse_stream_from_responses_observed<
    E: std::error::Error + Send + 'static,
>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
    hosted_web_search_name: Option<String>,
    max_web_search_uses: Option<u64>,
    observer: ReportedTokenObserver,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    let can_preserve_web_search_citations = hosted_web_search_name
        .as_deref()
        .is_some_and(|name| !name.is_empty());
    let hosted_web_search_name = hosted_web_search_name
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "web_search".to_string());
    let raw_stream = create_anthropic_sse_stream_from_responses_raw(
        stream,
        hosted_web_search_name.clone(),
        max_web_search_uses,
        can_preserve_web_search_citations,
        observer,
    );
    order_anthropic_web_search_result_stream(raw_stream, hosted_web_search_name)
}

fn create_anthropic_sse_stream_from_responses_raw<E: std::error::Error + Send + 'static>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
    hosted_web_search_name: String,
    max_web_search_uses: Option<u64>,
    can_preserve_web_search_citations: bool,
    observer: ReportedTokenObserver,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    async_stream::stream! {
        let mut buffer = SseBuffer::with_json_fallback();
        let mut state = ResponseState {
            hosted_web_search_name,
            max_web_search_uses,
            can_preserve_web_search_citations,
            observer,
            ..ResponseState::default()
        };

        // Append an EOF sentinel so the same parser handles a final SSE event that
        // omitted its trailing blank line. The boolean distinguishes the sentinel
        // from a legitimate empty upstream chunk.
        let stream = stream
            .map(|result| (result, false))
            .chain(futures::stream::once(async {
                (Ok::<Bytes, E>(Bytes::new()), true)
            }));
        tokio::pin!(stream);

        'stream_loop: while let Some((chunk, is_eof)) = stream.next().await {
            match chunk {
                Ok(bytes) => {
                    let tail = is_eof
                        .then(|| buffer.take_tail())
                        .filter(|tail| !tail.trim().is_empty());
                    if let Some(document) = tail.as_deref().and_then(json_document_candidate) {
                        match serde_json::from_str::<Value>(document) {
                            Ok(body) => {
                                if let Some(usage) = body.get("usage") {
                                    state.observer.observe_openai(usage);
                                }
                                for event in responses_json_to_anthropic_sse(
                                    body,
                                    Some(state.hosted_web_search_name.as_str()),
                                    state.max_web_search_uses,
                                ) {
                                    yield Ok(event);
                                }
                                state.terminated = true;
                            }
                            Err(error) => {
                                yield Ok(anthropic_error_sse(
                                    &format!("Invalid JSON response from Responses upstream: {error}"),
                                    "response_parse_error",
                                ));
                                state.terminated = true;
                            }
                        }
                        continue;
                    }
                    for block_result in buffer.blocks(&bytes).chain(tail.map(Ok)) {
                        let block = match block_result {
                            Ok(block) => block,
                            Err(error) => {
                                yield Err(error);
                                return;
                            }
                        };
                        if block.trim().is_empty() {
                            continue;
                        }

                        // 解析 SSE 块：提取 event: 和 data: 行
                        let mut event_type: Option<String> = None;
                        let mut data_parts: Vec<String> = Vec::new();

                        for line in block.lines() {
                            if let Some(evt) = strip_sse_field(line, "event") {
                                event_type = Some(evt.trim().to_string());
                            } else if let Some(d) = strip_sse_field(line, "data") {
                                data_parts.push(d.to_string());
                            }
                        }

                        if data_parts.is_empty() {
                            continue;
                        }

                        let data_str = data_parts.join("\n");

                        // 解析 JSON 数据
                        let data: Value = match serde_json::from_str(&data_str) {
                            Ok(v) => v,
                            Err(_) => continue,
                        };

                        // Official streams use both a named SSE event and `type` in
                        // the JSON payload. Compatible gateways sometimes omit the
                        // `event:` line, so fall back to the payload type.
                        let event_name = event_type
                            .as_deref()
                            .filter(|name| !name.is_empty())
                            .or_else(|| data.get("type").and_then(Value::as_str))
                            .unwrap_or("");

                        log::debug!("[Claude/Responses] <<< SSE event: {}", match event_name {
                            "error" => "error",
                            "response.completed" => "response.completed",
                            "response.content_part.added" => "response.content_part.added",
                            "response.content_part.done" => "response.content_part.done",
                            "response.created" => "response.created",
                            "response.failed" => "response.failed",
                            "response.function_call_arguments.delta" => "response.function_call_arguments.delta",
                            "response.function_call_arguments.done" => "response.function_call_arguments.done",
                            "response.in_progress" => "response.in_progress",
                            "response.incomplete" => "response.incomplete",
                            "response.output_item.added" => "response.output_item.added",
                            "response.output_item.done" => "response.output_item.done",
                            "response.output_text.annotation.added" => "response.output_text.annotation.added",
                            "response.output_text.delta" => "response.output_text.delta",
                            "response.output_text.done" => "response.output_text.done",
                            "response.reasoning.delta" => "response.reasoning.delta",
                            "response.reasoning.done" => "response.reasoning.done",
                            "response.reasoning_summary_part.added" => "response.reasoning_summary_part.added",
                            "response.reasoning_summary_part.done" => "response.reasoning_summary_part.done",
                            "response.reasoning_summary_text.delta" => "response.reasoning_summary_text.delta",
                            "response.reasoning_summary_text.done" => "response.reasoning_summary_text.done",
                            "response.reasoning_text.delta" => "response.reasoning_text.delta",
                            "response.reasoning_text.done" => "response.reasoning_text.done",
                            "response.refusal.delta" => "response.refusal.delta",
                            "response.refusal.done" => "response.refusal.done",
                            _ => "unknown",
                        });

                        // Ignore every event after a terminal response. In particular,
                        // do not synthesize message_start if a broken gateway emits a
                        // late delta after response.failed/error.
                        if state.terminated {
                            continue;
                        }

                        let delta_requires_message_start = matches!(
                            event_name,
                            "response.output_text.delta"
                                | "response.refusal.delta"
                                | "response.function_call_arguments.delta"
                                | "response.reasoning_summary_text.delta"
                                | "response.reasoning_text.delta"
                                | "response.reasoning.delta"
                        );
                        if delta_requires_message_start {
                            state.has_substantive_output = true;
                        }
                        if delta_requires_message_start && !state.has_sent_message_start {
                            yield Ok(anthropic_sse(
                                "message_start",
                                &json!({
                                    "type":"message_start",
                                    "message":{
                                        "id":state.message_id.clone().unwrap_or_default(),
                                        "type":"message",
                                        "role":"assistant",
                                        "model":state.current_model.clone().unwrap_or_default(),
                                        "usage":{"input_tokens":0,"output_tokens":0}
                                    }
                                }),
                            ));
                            state.has_sent_message_start = true;
                        }

                        match event_name {
                            // ================================================
                            // response.created → message_start
                            // ================================================
                            "response.created" => {
                                let response_obj = response_object_from_event(&data);
                                if let Some(usage) = response_obj.get("usage") {
                                    state.observer.observe_openai(usage);
                                }
                                if let Some(id) = response_obj.get("id").and_then(|i| i.as_str()) {
                                    state.message_id = Some(id.to_string());
                                }
                                if let Some(model) =
                                    response_obj.get("model").and_then(|m| m.as_str())
                                {
                                    state.current_model = Some(model.to_string());
                                }

                                state.has_sent_message_start = true;
                                // Build usage with defensive null handling
                                // Some() wrapper ensures build function always receives valid input
                                // Fallback to empty object {} if usage field missing, ensuring message_start
                                // event always has valid usage structure for VSCode Extension compatibility
                                let start_usage = build_anthropic_usage_from_responses(
                                    Some(response_obj.get("usage").unwrap_or(&json!({}))),
                                );

                                let event = json!({
                                    "type": "message_start",
                                    "message": {
                                        "id": state.message_id.clone().unwrap_or_default(),
                                        "type": "message",
                                        "role": "assistant",
                                        "model": state.current_model.clone().unwrap_or_default(),
                                        "usage": start_usage
                                    }
                                });
                                let sse = format!("event: message_start\ndata: {}\n\n",
                                    serde_json::to_string(&event).unwrap_or_default());
                                log::debug!("[Claude/Responses] >>> Anthropic SSE: message_start");
                                yield Ok(Bytes::from(sse));
                            }

                            "response.output_text.annotation.added"
                                if state.preserve_web_search_citations =>
                            {
                                if let Some(annotation) = data.get("annotation") {
                                    state.buffered_citation_text.record_annotation(&data, annotation);
                                }
                            }
                            "response.output_text.annotation.added" => {}

                            // ================================================
                            // response.content_part.done → content_block_stop
                            // ================================================
                            "response.content_part.done" if state.preserve_web_search_citations => {
                                let accepted = if let Some(part) = data
                                    .get("part")
                                    .filter(|part| {
                                        part.get("type").and_then(Value::as_str)
                                            == Some("output_text")
                                    })
                                {
                                    state.buffered_citation_text.record_part(&data, part, true)
                                } else {
                                    true
                                };
                                if accepted {
                                    state.buffered_citation_text.finish_event_part(&data);
                                }
                            }
                            "response.content_part.done" => {
                                state.streamed_text.finish_part(&data);
                            }

                            "response.content_part.added" => {
                                let events = state.content_part_added(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.output_text.delta" => {
                                let events = state.output_text_delta(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.refusal.delta" => {
                                let events = state.refusal_delta(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.refusal.done" => {
                                let events = state.refusal_done(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.output_text.done" => {
                                let events = state.output_text_done(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.output_item.added" => {
                                let events = state.output_item_added(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.function_call_arguments.delta" => {
                                let events = state.function_call_arguments_delta(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.function_call_arguments.done" => {
                                let events = state.function_call_arguments_done(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.reasoning_summary_text.delta"
                            | "response.reasoning_text.delta"
                            | "response.reasoning.delta" => {
                                let events = state.reasoning_delta(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.reasoning_summary_text.done"
                            | "response.reasoning_text.done" => {
                                let events = state.reasoning_text_done(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.reasoning.done" => {
                                let events = state.reasoning_done(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.completed" | "response.incomplete" => {
                                let events = state.terminal_response(event_name, &data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }
                            "response.output_item.done" => {
                                let events = state.output_item_done(&data);
                                tokio::pin!(events);
                                while let Some(event) = events.next().await {
                                    yield event;
                                }
                            }

                            // ================================================
                            // Semantic failures can be carried inside an HTTP 2xx SSE.
                            // Preserve the upstream details instead of silently ending.
                            // ================================================
                            "response.failed" | "error" => {
                                let (message, error_type) = responses_error_details(
                                    &data,
                                    if event_name == "response.failed" {
                                        "Responses upstream reported response.failed"
                                    } else {
                                        "Responses upstream emitted an error event"
                                    },
                                );
                                yield Ok(anthropic_error_sse(&message, &error_type));
                                state.terminated = true;
                            }

                            "response.reasoning_summary_part.added"
                            | "response.reasoning_summary_part.done"
                            | "response.in_progress" => {}

                            // Any other unknown/future events — silently skip.
                            _ => {}
                        }
                        // Only a search-limit stop interrupts the upstream immediately.
                        if state.terminated && matches!(event_name, "response.output_item.added" | "response.output_item.done") {
                            break 'stream_loop;
                        }
                    }
                }
                Err(e) => {
                    log::error!("Responses stream error: upstream stream failed");
                    let error_event = json!({
                        "type": "error",
                        "error": {
                            "type": "stream_error",
                            "message": format!("Stream error: {e}")
                        }
                    });
                    let sse = format!("event: error\ndata: {}\n\n",
                        serde_json::to_string(&error_event).unwrap_or_default());
                    yield Ok(Bytes::from(sse));
                    state.terminated = true;
                    break;
                }
            }
        }

        if !state.terminated {
            let has_open_tool = state.open_indices.iter().any(|index| {
                state.tool_name_by_index.contains_key(index) || state.tool_args_by_index.contains_key(index)
            });
            // Hosted-search results are intentionally deferred until the
            // response terminal event so final citations can be paired. Any
            // observed search at clean EOF is therefore still structurally
            // unpaired, even if its server_tool_use block was already closed.
            let has_unpaired_server_tool = !state.web_search_id_order.is_empty();
            let has_open_reasoning = state.open_indices.iter().any(|index| {
                state.reasoning_item_by_index.contains_key(index)
                    || state.reasoning_text_by_index.contains_key(index)
                    || state.legacy_reasoning_index == Some(*index)
            });

            if state.has_substantive_output
                && !has_open_tool
                && !has_unpaired_server_tool
                && !has_open_reasoning
            {
                if state.preserve_web_search_citations {
                    let pending_text = state.buffered_citation_text.render_pending_parts();
                    let mut reusable_text_index = None;
                    if !pending_text.is_empty() {
                        if let Some(index) = state.current_text_index.take() {
                            let was_open = state.open_indices.remove(&index);
                            if was_open {
                                yield Ok(anthropic_sse(
                                    "content_block_stop",
                                    &json!({"type":"content_block_stop","index":index}),
                                ));
                            } else {
                                reusable_text_index = Some(index);
                            }
                        }
                    }
                    for text in pending_text {
                        let index = reusable_text_index.take().unwrap_or_else(|| {
                            let index = state.next_content_index;
                            state.next_content_index += 1;
                            index
                        });
                        for event in text_block_events(index, &text) {
                            yield Ok(event);
                        }
                    }
                }
                // Text-only partial output is safe to expose as a max-token style
                // incomplete turn. Close blocks before the terminal events.
                let mut remaining: Vec<u32> = state.open_indices.iter().copied().collect();
                remaining.sort_unstable();
                for index in remaining {
                    yield Ok(anthropic_sse(
                        "content_block_stop",
                        &json!({"type":"content_block_stop","index":index}),
                    ));
                }
                if !state.has_sent_message_start {
                    yield Ok(anthropic_sse(
                        "message_start",
                        &json!({
                            "type":"message_start",
                            "message":{
                                "id":state.message_id.clone().unwrap_or_default(),
                                "type":"message",
                                "role":"assistant",
                                "model":state.current_model.clone().unwrap_or_default(),
                                "usage":{"input_tokens":0,"output_tokens":0}
                            }
                        }),
                    ));
                }
                yield Ok(anthropic_sse(
                    "message_delta",
                    &json!({
                        "type":"message_delta",
                        "delta":{"stop_reason":"max_tokens","stop_sequence":null},
                        "usage":{"input_tokens":0,"output_tokens":0}
                    }),
                ));
                yield Ok(anthropic_sse("message_stop", &json!({"type":"message_stop"})));
            } else {
                // A truncated tool/reasoning block cannot be safely finalized: tool
                // JSON may be partial and thinking may be missing its signature.
                yield Ok(anthropic_error_sse(
                    "Responses upstream stream ended before a terminal event",
                    "stream_truncated",
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests;
