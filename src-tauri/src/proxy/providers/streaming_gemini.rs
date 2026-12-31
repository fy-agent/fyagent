//! Gemini Native streaming conversion module.
//!
//! Converts Gemini `streamGenerateContent?alt=sse` chunks into Anthropic-style
//! SSE events for Claude-compatible clients.

use super::gemini_shadow::{GeminiShadowStore, GeminiToolCallMeta};
use super::transform_gemini::{
    build_anthropic_usage, is_synthesized_tool_call_id, rectify_tool_call_parts,
    synthesize_tool_call_id, AnthropicToolSchemaHints,
};
use crate::proxy::sse::{strip_sse_field, SseBuffer};
use crate::proxy::usage::parser::ReportedTokenObserver;
use bytes::Bytes;
use futures::stream::{Stream, StreamExt};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

fn map_finish_reason(reason: Option<&str>, has_tool_use: bool, blocked: bool) -> &'static str {
    if blocked {
        return "refusal";
    }

    match reason {
        Some("MAX_TOKENS") => "max_tokens",
        Some("SAFETY")
        | Some("RECITATION")
        | Some("SPII")
        | Some("BLOCKLIST")
        | Some("PROHIBITED_CONTENT") => "refusal",
        _ if has_tool_use => "tool_use",
        _ => "end_turn",
    }
}

fn extract_visible_text(parts: &[Value]) -> String {
    parts
        .iter()
        .filter(|part| part.get("thought").and_then(|value| value.as_bool()) != Some(true))
        .filter_map(|part| part.get("text").and_then(|value| value.as_str()))
        .collect::<String>()
}

fn extract_tool_calls(
    parts: &[Value],
    tool_schema_hints: Option<&AnthropicToolSchemaHints>,
) -> Vec<GeminiToolCallMeta> {
    let mut rectified_parts = parts.to_vec();
    rectify_tool_call_parts(&mut rectified_parts, tool_schema_hints);

    rectified_parts
        .iter()
        .filter_map(|part| {
            let function_call = part.get("functionCall")?;
            // Treat an explicit empty-string id as equivalent to a missing
            // one. Some Gemini relays serialize absent ids as `"id": ""`;
            // without this filter the `Some("")` value would flow into
            // `merge_tool_call_snapshots`, match itself across chunks, and
            // collapse parallel no-id calls into a single snapshot with an
            // empty-string tool_use id.
            let id = function_call
                .get("id")
                .and_then(|value| value.as_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            Some(GeminiToolCallMeta::new(
                id,
                function_call
                    .get("name")
                    .and_then(|value| value.as_str())
                    .unwrap_or(""),
                function_call
                    .get("args")
                    .cloned()
                    .unwrap_or_else(|| json!({})),
                part.get("thoughtSignature")
                    .or_else(|| part.get("thought_signature"))
                    .and_then(|value| value.as_str()),
            ))
        })
        .collect()
}

fn extract_text_thought_signature(parts: &[Value]) -> Option<String> {
    parts
        .iter()
        .filter(|part| part.get("text").is_some() && part.get("functionCall").is_none())
        .filter_map(|part| {
            part.get("thoughtSignature")
                .or_else(|| part.get("thought_signature"))
                .and_then(|value| value.as_str())
        })
        .next_back()
        .map(ToString::to_string)
}

fn merge_tool_call_snapshots(
    tool_call_snapshots: &mut Vec<GeminiToolCallMeta>,
    incoming: Vec<GeminiToolCallMeta>,
) {
    // Gemini's `streamGenerateContent?alt=sse` delivers each chunk as the
    // cumulative snapshot of `content.parts`. For the same tool call across
    // chunks we therefore need to map an incoming entry back to whichever
    // snapshot entry it describes:
    //
    // 1. If both sides carry a genuine Gemini id, match by id.
    // 2. Otherwise match by position in the cumulative `parts` array — this
    //    is how parallel no-id calls stay distinguishable.
    //
    // A previous implementation fell back to matching by `name`, which silently
    // merged two parallel calls to the same function into one entry (losing
    // the first call's args). That fallback is removed here.
    for (position, mut tool_call) in incoming.into_iter().enumerate() {
        // Treat an empty-string id as "missing" throughout this function.
        // `extract_tool_calls` already filters `""` at the source, but upstream
        // callers that build `GeminiToolCallMeta` by hand (tests, future code)
        // could still send `Some("")` — collapsing it here keeps the invariant
        // local to this merge step.
        if tool_call.id.as_deref() == Some("") {
            tool_call.id = None;
        }

        let existing_index = match tool_call.id.as_deref() {
            Some(incoming_id) => tool_call_snapshots
                .iter()
                .position(|existing| existing.id.as_deref() == Some(incoming_id))
                .or_else(|| {
                    // Fallback for the "synth -> real id upgrade" case:
                    // Gemini's cumulative stream may deliver the first chunk
                    // of a tool call without an id (we synthesize one) and
                    // then upgrade it to a genuine id on a later chunk. A
                    // pure id-match would miss the existing synthesized
                    // snapshot and push a second entry, yielding duplicate
                    // `tool_use` content blocks at stream end. If the
                    // same-position slot currently holds a synthesized id,
                    // merge into it — `or(preserved_id)` below will keep
                    // the real id, dropping the synthesized one.
                    tool_call_snapshots
                        .get(position)
                        .filter(|existing| {
                            matches!(
                                existing.id.as_deref(),
                                Some(id) if is_synthesized_tool_call_id(id)
                            )
                        })
                        .map(|_| position)
                }),
            None => tool_call_snapshots
                .get(position)
                .filter(|existing| match existing.id.as_deref() {
                    // Only merge into a positional match when the prior
                    // snapshot was itself id-less (or we synthesized one).
                    // A snapshot with a genuine Gemini id at this index is
                    // treated as a different call — the incoming entry gets
                    // its own synthesized id below.
                    Some(id) => is_synthesized_tool_call_id(id),
                    None => true,
                })
                .map(|_| position),
        };

        if let Some(index) = existing_index {
            // Preserve any synthesized id assigned on a previous chunk so the
            // Anthropic-visible id stays stable across the whole stream.
            // When incoming carries a real Gemini id and the slot holds a
            // synthesized one, `Some(real).or(Some(synth)) == Some(real)`
            // so the upgrade wins naturally.
            let preserved_id = tool_call_snapshots[index].id.clone();
            tool_call.id = tool_call.id.or(preserved_id);

            // Preserve `thought_signature` across chunks. Gemini's cumulative
            // stream may include `thoughtSignature` on one chunk and omit it
            // on a subsequent cumulative snapshot of the same part, even
            // though the signature still belongs to the call. A blind
            // overwrite would drop it, so the shadow turn we record (and
            // later replay) would be missing `thoughtSignature` and the
            // upstream would reject the follow-up for invalid signature.
            if tool_call.thought_signature.is_none() {
                tool_call
                    .thought_signature
                    .clone_from(&tool_call_snapshots[index].thought_signature);
            }
        }
        if tool_call.id.is_none() {
            tool_call.id = Some(synthesize_tool_call_id());
        }

        match existing_index {
            Some(index) => tool_call_snapshots[index] = tool_call,
            None => tool_call_snapshots.push(tool_call),
        }
    }
}

fn build_shadow_assistant_parts(
    text: Option<&str>,
    text_thought_signature: Option<&str>,
    tool_calls: &[GeminiToolCallMeta],
) -> Vec<Value> {
    let mut parts = Vec::new();

    if text.filter(|text| !text.is_empty()).is_some() || text_thought_signature.is_some() {
        let mut part = json!({
            "text": text.unwrap_or("")
        });
        if let Some(signature) = text_thought_signature {
            part["thoughtSignature"] = json!(signature);
        }
        parts.push(part);
    }

    for tool_call in tool_calls {
        let mut part = json!({
            "functionCall": {
                "id": tool_call.id.clone().unwrap_or_default(),
                "name": tool_call.name,
                "args": tool_call.args
            }
        });

        if let Some(signature) = &tool_call.thought_signature {
            part["thoughtSignature"] = json!(signature);
        }

        parts.push(part);
    }

    parts
}

fn encode_sse(event_name: &str, payload: &Value) -> Bytes {
    Bytes::from(format!(
        "event: {event_name}\ndata: {}\n\n",
        serde_json::to_string(payload).unwrap_or_default()
    ))
}

/// 按字段合并 Gemini 流式 `usageMetadata`（仅投影已消费的 5 个单调数值字段，保持 O(1) 内存）：
/// - 即使尾块 `candidates` 为空或缺失，也会持续更新；
/// - 后续块省略或回退为更小值时，保留先前已上报的非零 `cachedContentTokenCount` 等字段；
/// - 丢弃任意扩展键，防止长流携带成千上万个不同扩展键造成状态无界膨胀；
/// - 无论尾块省略 `totalTokenCount`、传占位 `0` 还是重复陈旧值，只要
///   `prompt + candidates + thoughts` 更大，均同步推进 `totalTokenCount`。
pub(crate) fn merge_gemini_usage_metadata(target: &mut Option<Value>, incoming: &Value) {
    let Some(incoming_obj) = incoming.as_object() else {
        return;
    };
    if incoming_obj.is_empty() {
        return;
    }

    const KNOWN_COUNTERS: [&str; 5] = [
        "promptTokenCount",
        "candidatesTokenCount",
        "thoughtsTokenCount",
        "cachedContentTokenCount",
        "totalTokenCount",
    ];

    let mut matched_any = false;
    for key in KNOWN_COUNTERS {
        if incoming_obj.get(key).and_then(Value::as_u64).is_some() {
            matched_any = true;
            break;
        }
    }
    if !matched_any {
        return;
    }

    let merged = target
        .get_or_insert_with(|| Value::Object(serde_json::Map::new()))
        .as_object_mut();
    let Some(merged) = merged else {
        return;
    };

    for key in KNOWN_COUNTERS {
        let Some(new_val) = incoming_obj.get(key).and_then(Value::as_u64) else {
            continue;
        };
        let existing = merged.get(key).and_then(Value::as_u64);
        if existing.is_none_or(|prev| new_val >= prev) {
            merged.insert(key.to_string(), json!(new_val));
        }
    }

    let prompt = merged
        .get("promptTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let candidates = merged
        .get("candidatesTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let thoughts = merged
        .get("thoughtsTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let derived_total = prompt.saturating_add(candidates).saturating_add(thoughts);
    if let Some(existing_total) = merged.get("totalTokenCount").and_then(Value::as_u64) {
        if derived_total > existing_total {
            merged.insert("totalTokenCount".to_string(), json!(derived_total));
        }
    }
}

#[derive(Default)]
struct GeminiAnthropicStreamState {
    message_id: Option<String>,
    current_model: Option<String>,
    has_sent_message_start: bool,
    accumulated_text: String,
    text_block_index: Option<u32>,
    next_content_index: u32,
    open_indices: HashSet<u32>,
    tool_call_snapshots: Vec<GeminiToolCallMeta>,
    text_thought_signature: Option<String>,
    latest_usage: Option<Value>,
    latest_finish_reason: Option<String>,
    blocked_text: Option<String>,
    done: bool,
}

impl GeminiAnthropicStreamState {
    fn process_sse_block(
        &mut self,
        block: &str,
        tool_schema_hints: Option<&AnthropicToolSchemaHints>,
        observer: &ReportedTokenObserver,
    ) -> Vec<Bytes> {
        let mut emitted = Vec::new();
        if self.done || block.trim().is_empty() {
            return emitted;
        }

        let mut data_lines: Vec<String> = Vec::new();
        for line in block.lines() {
            if let Some(data) = strip_sse_field(line, "data") {
                data_lines.push(data.to_string());
            }
        }
        if data_lines.is_empty() {
            return emitted;
        }

        let data = data_lines.join("\n");
        if data.trim() == "[DONE]" {
            self.done = true;
            return emitted;
        }

        let Ok(chunk_json) = serde_json::from_str::<Value>(&data) else {
            return emitted;
        };

        if let Some(usage) = chunk_json.get("usageMetadata") {
            merge_gemini_usage_metadata(&mut self.latest_usage, usage);
            if let Some(merged_usage) = self.latest_usage.as_ref() {
                observer.observe_gemini(merged_usage);
            }
        }
        if self.message_id.is_none() {
            self.message_id = chunk_json
                .get("responseId")
                .and_then(|value| value.as_str())
                .map(ToString::to_string);
        }
        if self.current_model.is_none() {
            self.current_model = chunk_json
                .get("modelVersion")
                .and_then(|value| value.as_str())
                .map(ToString::to_string);
        }

        if !self.has_sent_message_start {
            let event = json!({
                "type": "message_start",
                "message": {
                    "id": self.message_id.clone().unwrap_or_default(),
                    "type": "message",
                    "role": "assistant",
                    "model": self.current_model.clone().unwrap_or_default(),
                    "usage": build_anthropic_usage(self.latest_usage.as_ref())
                }
            });
            emitted.push(encode_sse("message_start", &event));
            self.has_sent_message_start = true;
        }

        if let Some(reason) = chunk_json
            .get("promptFeedback")
            .and_then(|value| value.get("blockReason"))
            .and_then(|value| value.as_str())
        {
            self.blocked_text = Some(format!(
                "Request blocked by Gemini safety filters: {reason}"
            ));
        }

        if let Some(candidate) = chunk_json
            .get("candidates")
            .and_then(|value| value.as_array())
            .and_then(|value| value.first())
        {
            if let Some(reason) = candidate
                .get("finishReason")
                .and_then(|value| value.as_str())
            {
                self.latest_finish_reason = Some(reason.to_string());
            }
            if let Some(parts) = candidate
                .get("content")
                .and_then(|value| value.get("parts"))
                .and_then(|value| value.as_array())
            {
                let mut rectified_parts = parts.clone();
                rectify_tool_call_parts(&mut rectified_parts, tool_schema_hints);
                if let Some(signature) = extract_text_thought_signature(parts) {
                    self.text_thought_signature = Some(signature);
                }
                merge_tool_call_snapshots(
                    &mut self.tool_call_snapshots,
                    extract_tool_calls(&rectified_parts, tool_schema_hints),
                );
                let visible_text = extract_visible_text(&rectified_parts);
                if !visible_text.is_empty() {
                    let is_cumulative = visible_text.starts_with(&self.accumulated_text);
                    let delta = if is_cumulative {
                        visible_text[self.accumulated_text.len()..].to_string()
                    } else {
                        visible_text.clone()
                    };

                    if !delta.is_empty() {
                        let index = *self.text_block_index.get_or_insert_with(|| {
                            let assigned = self.next_content_index;
                            self.next_content_index += 1;
                            assigned
                        });

                        if !self.open_indices.contains(&index) {
                            let start_event = json!({
                                "type": "content_block_start",
                                "index": index,
                                "content_block": {
                                    "type": "text",
                                    "text": ""
                                }
                            });
                            emitted.push(encode_sse("content_block_start", &start_event));
                            self.open_indices.insert(index);
                        }

                        let delta_event = json!({
                            "type": "content_block_delta",
                            "index": index,
                            "delta": {
                                "type": "text_delta",
                                "text": delta
                            }
                        });
                        emitted.push(encode_sse("content_block_delta", &delta_event));
                        if is_cumulative {
                            self.accumulated_text = visible_text;
                        } else {
                            self.accumulated_text.push_str(&delta);
                        }
                    }
                }
            }
        }

        emitted
    }
}

#[cfg(test)]
pub fn create_anthropic_sse_stream_from_gemini<E: std::error::Error + Send + 'static>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
    shadow_store: Option<Arc<GeminiShadowStore>>,
    provider_id: Option<String>,
    session_id: Option<String>,
    tool_schema_hints: Option<AnthropicToolSchemaHints>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    create_anthropic_sse_stream_from_gemini_observed(
        stream,
        shadow_store,
        provider_id,
        session_id,
        tool_schema_hints,
        ReportedTokenObserver::default(),
    )
}

pub(crate) fn create_anthropic_sse_stream_from_gemini_observed<
    E: std::error::Error + Send + 'static,
>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
    shadow_store: Option<Arc<GeminiShadowStore>>,
    provider_id: Option<String>,
    session_id: Option<String>,
    tool_schema_hints: Option<AnthropicToolSchemaHints>,
    observer: ReportedTokenObserver,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    async_stream::stream! {
        let mut buffer = SseBuffer::default();
        let mut state = GeminiAnthropicStreamState::default();
        tokio::pin!(stream);

        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => {
                    for block_result in buffer.blocks(&bytes) {
                        let block = match block_result {
                            Ok(block) => block,
                            Err(error) => {
                                yield Err(error);
                                return;
                            }
                        };
                        for event in state.process_sse_block(
                            &block,
                            tool_schema_hints.as_ref(),
                            &observer,
                        ) {
                            yield Ok(event);
                        }
                        if state.done {
                            break;
                        }
                    }
                }
                Err(error) => {
                    yield Err(std::io::Error::other(error.to_string()));
                    return;
                }
            }
        }

        // 流 EOF 前通过与常规分块完全相同的处理器刷新尾部残留事件，确保
        // 剥离末尾空行的代理网关不会丢失最终文本增量、工具调用或 usageMetadata。
        let tail = buffer.take_tail();
        if !tail.trim().is_empty() && !state.done {
            for event in state.process_sse_block(&tail, tool_schema_hints.as_ref(), &observer) {
                yield Ok(event);
            }
        }

        if !state.has_sent_message_start {
            let event = json!({
                "type": "message_start",
                "message": {
                    "id": state.message_id.clone().unwrap_or_default(),
                    "type": "message",
                    "role": "assistant",
                    "model": state.current_model.clone().unwrap_or_default(),
                    "usage": build_anthropic_usage(state.latest_usage.as_ref())
                }
            });
            yield Ok(encode_sse("message_start", &event));
        }

        if state.accumulated_text.is_empty() {
            if let Some(blocked_text) = state.blocked_text.clone() {
                let index = *state.text_block_index.get_or_insert_with(|| {
                    let assigned = state.next_content_index;
                    state.next_content_index += 1;
                    assigned
                });

                if !state.open_indices.contains(&index) {
                    let start_event = json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": {
                            "type": "text",
                            "text": ""
                        }
                    });
                    yield Ok(encode_sse("content_block_start", &start_event));
                    state.open_indices.insert(index);
                }

                let delta_event = json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": {
                        "type": "text_delta",
                        "text": blocked_text
                    }
                });
                yield Ok(encode_sse("content_block_delta", &delta_event));
            }
        }

        if let Some(index) = state.text_block_index {
            if state.open_indices.remove(&index) {
                let stop_event = json!({
                    "type": "content_block_stop",
                    "index": index
                });
                yield Ok(encode_sse("content_block_stop", &stop_event));
            }
        }

        if let (Some(store), Some(provider_id), Some(session_id)) = (
            shadow_store.as_ref(),
            provider_id.as_deref(),
            session_id.as_deref(),
        ) {
            let tool_calls = state.tool_call_snapshots.clone();
            let shadow_text = if state.accumulated_text.is_empty() {
                state.blocked_text.as_deref()
            } else {
                Some(state.accumulated_text.as_str())
            };
            let shadow_parts = build_shadow_assistant_parts(
                shadow_text,
                state.text_thought_signature.as_deref(),
                &tool_calls,
            );
            if !shadow_parts.is_empty() {
                store.record_assistant_turn(
                    provider_id,
                    session_id,
                    json!({ "parts": shadow_parts }),
                    tool_calls.clone(),
                );
            }
        }

        // ------------------------------------------------------------------
        // Known trade-off: tool-call ordering vs. interleaved text.
        //
        // We emit all `tool_use` blocks *after* the final text
        // `content_block_stop` above. If Gemini returns parts interleaved
        // like `[text_a, functionCall_1, text_b, functionCall_2]`, the
        // Anthropic-facing stream reorders them into `[text(a+b),
        // tool_use_1, tool_use_2]`, whereas `gemini_to_anthropic_with_shadow_and_hints`
        // (non-streaming) preserves the original part order.
        //
        // This is intentional given the current design:
        //   1. Gemini `streamGenerateContent?alt=sse` delivers each chunk as
        //      a *cumulative* snapshot of `content.parts`. Emitting a
        //      `tool_use` content block on first observation would require
        //      closing the still-accumulating text block, then re-opening a
        //      new text block when more text arrives — producing many
        //      fragmented content blocks per message.
        //   2. Anthropic clients we target (claude-code and similar) consume
        //      a message's tool calls by scanning for `tool_use` blocks and
        //      do not depend on strict text ↔ tool interleaving for
        //      correctness of tool execution or result routing.
        //
        // If a future client requires strict part-order fidelity in the
        // streaming path, the fix is to track each part's original index,
        // segment the accumulated text into multiple content blocks at
        // tool-call boundaries, and flush in original order.
        // ------------------------------------------------------------------
        let tool_calls = state.tool_call_snapshots;
        for tool_call in &tool_calls {
            let index = state.next_content_index;
            state.next_content_index += 1;

            let start_event = json!({
                "type": "content_block_start",
                "index": index,
                "content_block": {
                    "type": "tool_use",
                    "id": tool_call.id.clone().unwrap_or_default(),
                    "name": tool_call.name
                }
            });
            yield Ok(encode_sse("content_block_start", &start_event));

            let delta_event = json!({
                "type": "content_block_delta",
                "index": index,
                "delta": {
                    "type": "input_json_delta",
                    "partial_json": serde_json::to_string(&tool_call.args).unwrap_or_else(|_| "{}".to_string())
                }
            });
            yield Ok(encode_sse("content_block_delta", &delta_event));

            let stop_event = json!({
                "type": "content_block_stop",
                "index": index
            });
            yield Ok(encode_sse("content_block_stop", &stop_event));
        }

        let stop_reason = map_finish_reason(
            state.latest_finish_reason.as_deref(),
            !tool_calls.is_empty(),
            state.blocked_text.is_some(),
        );
        let usage = build_anthropic_usage(state.latest_usage.as_ref());
        let message_delta = json!({
            "type": "message_delta",
            "delta": {
                "stop_reason": stop_reason,
                "stop_sequence": Value::Null
            },
            "usage": usage
        });
        yield Ok(encode_sse("message_delta", &message_delta));

        let message_stop = json!({ "type": "message_stop" });
        yield Ok(encode_sse("message_stop", &message_stop));
    }
}

#[cfg(test)]
mod tests;
