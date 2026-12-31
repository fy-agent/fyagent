//! 流式响应转换模块
//!
//! 实现 OpenAI SSE → Anthropic SSE 格式转换

use super::inline_think::InlineThinkSplitter;
use crate::proxy::sse::{strip_sse_field, SseBuffer};
use crate::proxy::usage::parser::ReportedTokenObserver;
use bytes::Bytes;
use futures::stream::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// OpenAI 流式响应数据结构
#[derive(Debug, Deserialize)]
struct OpenAIStreamChunk {
    #[serde(default)]
    id: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    delta: Delta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    // OpenRouter/Kimi/其它 使用 reasoning，DeepSeek 使用 reasoning_content
    #[serde(default, alias = "reasoning_content")]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<DeltaToolCall>>,
}

#[derive(Debug, Deserialize, Serialize)]
struct DeltaToolCall {
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(rename = "type", default)]
    call_type: Option<String>,
    #[serde(default)]
    function: Option<DeltaFunction>,
}

#[derive(Debug, Deserialize, Serialize)]
struct DeltaFunction {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

/// OpenAI 流式响应的 usage 信息（完整版）
#[derive(Debug, Deserialize)]
struct Usage {
    #[serde(default)]
    prompt_tokens: Option<u32>,
    #[serde(default)]
    completion_tokens: Option<u32>,
    #[serde(default)]
    prompt_tokens_details: Option<PromptTokensDetails>,
    /// Some compatible servers return Anthropic-style cache fields directly
    #[serde(default)]
    cache_read_input_tokens: Option<u32>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u32>,
    /// DeepSeek Chat documented cache-hit field (fallback when standard details absent)
    #[serde(default)]
    prompt_cache_hit_tokens: Option<u32>,
}

/// Nested token details from OpenAI format
#[derive(Debug, Deserialize)]
struct PromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<u32>,
    #[serde(default)]
    cache_write_tokens: Option<u32>,
}

#[derive(Debug, Clone)]
struct ToolBlockState {
    anthropic_index: u32,
    id: String,
    name: String,
    started: bool,
    pending_args: String,
    /// 连续空白字符计数 — 用于检测 Copilot 无限换行 bug
    /// 当 function call 参数中的连续空白字符达到阈值时，强制终止流
    consecutive_whitespace: usize,
    /// 是否已因无限空白 bug 被中止
    aborted: bool,
}

/// 无限空白 bug 的连续空白字符阈值
const INFINITE_WHITESPACE_THRESHOLD: usize = 500;

#[derive(Debug, Default)]
struct AccumulatedUsage {
    prompt_tokens: Option<u32>,
    completion_tokens: Option<u32>,
    cache_read_tokens: Option<u32>,
    cache_creation_tokens: Option<u32>,
}

impl AccumulatedUsage {
    fn merge(&mut self, usage: &Usage) -> bool {
        if let Some(prompt) = usage.prompt_tokens {
            self.prompt_tokens = Some(prompt);
        }
        if let Some(completion) = usage.completion_tokens {
            self.completion_tokens = Some(completion);
        }
        if let Some(cached) = extract_cache_read_tokens(usage) {
            self.cache_read_tokens = Some(cached);
        }
        if let Some(cache_creation) = extract_cache_write_tokens(usage) {
            self.cache_creation_tokens = Some(cache_creation);
        }
        self.prompt_tokens.is_some()
            || self.completion_tokens.is_some()
            || self.cache_read_tokens.is_some()
            || self.cache_creation_tokens.is_some()
    }

    fn to_anthropic_usage_json(&self) -> Value {
        // OpenAI prompt_tokens 含缓存，Anthropic input_tokens 不含，需减去 cache_read 与 cache_creation
        // （三桶互斥，恒等 input + cache_read + cache_creation == prompt_tokens）。
        let input_tokens = self
            .prompt_tokens
            .unwrap_or_default()
            .saturating_sub(self.cache_read_tokens.unwrap_or(0))
            .saturating_sub(self.cache_creation_tokens.unwrap_or(0));
        let mut usage_json = json!({
            "input_tokens": input_tokens,
            "output_tokens": self.completion_tokens.unwrap_or_default()
        });
        if let Some(cached) = self.cache_read_tokens {
            usage_json["cache_read_input_tokens"] = json!(cached);
        }
        if let Some(cache_creation) = self.cache_creation_tokens {
            usage_json["cache_creation_input_tokens"] = json!(cache_creation);
        }
        usage_json
    }
}

fn default_anthropic_usage_json() -> Value {
    json!({
        "input_tokens": 0,
        "output_tokens": 0
    })
}

fn build_message_delta_event(stop_reason: Option<String>, usage_json: Option<Value>) -> Value {
    let usage = usage_json
        .filter(|usage| usage.is_object())
        .unwrap_or_else(default_anthropic_usage_json);

    json!({
        "type": "message_delta",
        "delta": {
            "stop_reason": stop_reason,
            "stop_sequence": null
        },
        "usage": usage
    })
}

fn sse_event_string(event: Value) -> String {
    format!(
        "event: {}\ndata: {}\n\n",
        event.get("type").and_then(|v| v.as_str()).unwrap_or(""),
        serde_json::to_string(&event).unwrap_or_default()
    )
}

/// 生成一个 thinking/text 增量所需的 Anthropic SSE 事件序列
/// （必要时先关闭当前块：content_block_stop? + content_block_start + content_block_delta）。
fn non_tool_block_events(
    block_type: &'static str,
    delta: &str,
    next_content_index: &mut u32,
    current_type: &mut Option<&'static str>,
    current_index: &mut Option<u32>,
) -> Vec<String> {
    let mut events = Vec::new();

    if *current_type != Some(block_type) {
        if let Some(index) = current_index.take() {
            events.push(sse_event_string(json!({
                "type": "content_block_stop",
                "index": index
            })));
        }
        let index = *next_content_index;
        *next_content_index += 1;
        let content_block = if block_type == "thinking" {
            json!({"type": "thinking", "thinking": ""})
        } else {
            json!({"type": "text", "text": ""})
        };
        events.push(sse_event_string(json!({
            "type": "content_block_start",
            "index": index,
            "content_block": content_block
        })));
        *current_type = Some(block_type);
        *current_index = Some(index);
    }

    if let Some(index) = *current_index {
        let delta_payload = if block_type == "thinking" {
            json!({"type": "thinking_delta", "thinking": delta})
        } else {
            json!({"type": "text_delta", "text": delta})
        };
        events.push(sse_event_string(json!({
            "type": "content_block_delta",
            "index": index,
            "delta": delta_payload
        })));
    }

    events
}

/// 创建 Anthropic SSE 流
#[cfg(test)]
pub fn create_anthropic_sse_stream<E: std::error::Error + Send + 'static>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    create_anthropic_sse_stream_observed(stream, ReportedTokenObserver::default())
}

pub(crate) fn create_anthropic_sse_stream_observed<E: std::error::Error + Send + 'static>(
    stream: impl Stream<Item = Result<Bytes, E>> + Send + 'static,
    observer: ReportedTokenObserver,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    async_stream::stream! {
        let mut buffer = SseBuffer::default();
        let mut message_id = None;
        let mut current_model = None;
        let mut next_content_index: u32 = 0;
        let mut has_sent_message_start = false;
        // 某些上游 provider（如 OpenRouter 的 kimi-k2.6）会在 tool_use 后发送多个
        // 带 finish_reason 的 SSE chunk。Anthropic 协议要求每个消息流只能有一个
        // message_delta，重复会导致 Claude Code abort 连接。因此需要：
        // 1) has_emitted_message_delta: 去重，只处理第一个 finish_reason
        // 2) pending_message_delta: 缓存延迟到 [DONE] 发送，确保 usage 完整
        let mut has_emitted_message_delta = false;
        let mut pending_message_delta: Option<(Option<String>, Option<Value>)> = None;
        let mut has_sent_message_stop = false;
        let mut stream_ended_with_error = false;
        let mut accumulated_usage = AccumulatedUsage::default();
        let mut latest_usage: Option<Value> = None;
        let mut current_non_tool_block_type: Option<&'static str> = None;
        let mut current_non_tool_block_index: Option<u32> = None;
        let mut inline_think = InlineThinkSplitter::default();
        let mut tool_blocks_by_index: HashMap<usize, ToolBlockState> = HashMap::new();
        let mut open_tool_block_indices: HashSet<u32> = HashSet::new();

        tokio::pin!(stream);

        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => {
                    for block_result in buffer.blocks(&bytes) {
                        let line = match block_result {
                            Ok(block) => block,
                            Err(error) => {
                                yield Err(error);
                                return;
                            }
                        };
                        if line.trim().is_empty() {
                            continue;
                        }

                        for l in line.lines() {
                            if let Some(data) = strip_sse_field(l, "data") {
                                if data.trim() == "[DONE]" {
                                    log::debug!("[Claude/OpenRouter] <<< OpenAI SSE: [DONE]");

                                    // 流结束边界：冲刷 inline think 残留（幂等，通常已在前面的
                                    // finish_reason 边界冲刷过）。
                                    let (thinking, text) = inline_think.flush();
                                    for (block_type, delta) in
                                        [("thinking", thinking), ("text", text)]
                                    {
                                        if let Some(delta) = &delta {
                                            for sse_data in non_tool_block_events(
                                                block_type,
                                                delta,
                                                &mut next_content_index,
                                                &mut current_non_tool_block_type,
                                                &mut current_non_tool_block_index,
                                            ) {
                                                yield Ok(Bytes::from(sse_data));
                                            }
                                        }
                                    }

                                    // 流正常结束，发出缓存的 message_delta（含完整 usage）。
                                    if let Some((stop_reason, usage_json)) = pending_message_delta.take() {
                                        let event = build_message_delta_event(stop_reason, usage_json);
                                        let sse_data = format!("event: message_delta\ndata: {}\n\n",
                                            serde_json::to_string(&event).unwrap_or_default());
                                        log::debug!("[Claude/OpenRouter] >>> Anthropic SSE: message_delta (from pending)");
                                        yield Ok(Bytes::from(sse_data));
                                    }

                                    let event = json!({"type": "message_stop"});
                                    let sse_data = format!("event: message_stop\ndata: {}\n\n",
                                        serde_json::to_string(&event).unwrap_or_default());
                                    log::debug!("[Claude/OpenRouter] >>> Anthropic SSE: message_stop");
                                    yield Ok(Bytes::from(sse_data));
                                    has_sent_message_stop = true;
                                    continue;
                                }

                                if let Ok(chunk) = serde_json::from_str::<OpenAIStreamChunk>(data) {
                                    log::debug!("[Claude/OpenRouter] <<< SSE chunk received");

                                    if message_id.is_none() && !chunk.id.is_empty() {
                                        message_id = Some(chunk.id.clone());
                                    }
                                    if current_model.is_none() && !chunk.model.is_empty() {
                                        current_model = Some(chunk.model.clone());
                                    }

                                    if let Some(usage) = &chunk.usage {
                                        observer.observe(
                                            usage.prompt_tokens.is_some(),
                                            usage.completion_tokens.is_some(),
                                        );
                                        if accumulated_usage.merge(usage) {
                                            let usage_json =
                                                accumulated_usage.to_anthropic_usage_json();
                                            latest_usage = Some(usage_json.clone());
                                            if let Some((_, pending_usage)) =
                                                pending_message_delta.as_mut()
                                            {
                                                *pending_usage = Some(usage_json);
                                            }
                                        }
                                    }

                                    if let Some(choice) = chunk.choices.first() {
                                        if !has_sent_message_start {
                                            // Build usage with cache tokens if available from first chunk
                                            let mut start_usage = json!({
                                                "input_tokens": 0,
                                                "output_tokens": 0
                                            });
                                            if let Some(usage_json) = &latest_usage {
                                                start_usage = usage_json.clone();
                                                start_usage["output_tokens"] = json!(0);
                                            }

                                            let event = json!({
                                                "type": "message_start",
                                                "message": {
                                                    "id": message_id.clone().unwrap_or_default(),
                                                    "type": "message",
                                                    "role": "assistant",
                                                    "model": current_model.clone().unwrap_or_default(),
                                                    "usage": start_usage
                                                }
                                            });
                                            let sse_data = format!("event: message_start\ndata: {}\n\n",
                                                serde_json::to_string(&event).unwrap_or_default());
                                            yield Ok(Bytes::from(sse_data));
                                            has_sent_message_start = true;
                                        }

                                        // 处理 reasoning（thinking）
                                        // 某些上游始终填充 reasoning_content，输出正文时也带上空字符串。空值会匹配
                                        // Some("") 进入本分支，与下方 content 分支轮流改写 current_non_tool_block_type，
                                        // 导致单个 chunk 内 text/thinking 块被反复关闭重开，正文碎片化。
                                        // 非流式路径 openai_to_anthropic 已对 reasoning_content 做同样的空值过滤，
                                        // 此处与之保持一致（也与下方 content 分支的 !content.is_empty() 对称）。
                                        if let Some(reasoning) = choice
                                            .delta
                                            .reasoning
                                            .as_ref()
                                            .filter(|r| !r.is_empty())
                                        {
                                            for sse_data in non_tool_block_events(
                                                "thinking",
                                                reasoning,
                                                &mut next_content_index,
                                                &mut current_non_tool_block_type,
                                                &mut current_non_tool_block_index,
                                            ) {
                                                yield Ok(Bytes::from(sse_data));
                                            }
                                        }

                                        // 处理文本内容。content 里流首内联的 <think>/<thinking>
                                        // 块（DeepSeek 系、MiniMax M3 等 Chat 兼容上游）先剥离为
                                        // thinking，剩余正文按原逻辑下发。
                                        if let Some(content) = &choice.delta.content {
                                            if !content.is_empty() {
                                                let (thinking, text) = inline_think.push(content);
                                                for (block_type, delta) in
                                                    [("thinking", thinking), ("text", text)]
                                                {
                                                    if let Some(delta) = &delta {
                                                        for sse_data in non_tool_block_events(
                                                            block_type,
                                                            delta,
                                                            &mut next_content_index,
                                                            &mut current_non_tool_block_type,
                                                            &mut current_non_tool_block_index,
                                                        ) {
                                                            yield Ok(Bytes::from(sse_data));
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        // 处理工具调用
                                        if let Some(tool_calls) = &choice.delta.tool_calls {
                                            if !tool_calls.is_empty() {
                                                // 工具调用边界：先冲刷 inline think 残留再关块。
                                                // 拖到 finish_reason 才下发的话，这些内容会在
                                                // 工具块打开之后才开块，顺序颠倒且块交叠。
                                                let (thinking, text) = inline_think.flush();
                                                for (block_type, delta) in
                                                    [("thinking", thinking), ("text", text)]
                                                {
                                                    if let Some(delta) = &delta {
                                                        for sse_data in non_tool_block_events(
                                                            block_type,
                                                            delta,
                                                            &mut next_content_index,
                                                            &mut current_non_tool_block_type,
                                                            &mut current_non_tool_block_index,
                                                        ) {
                                                            yield Ok(Bytes::from(sse_data));
                                                        }
                                                    }
                                                }

                                                if let Some(index) = current_non_tool_block_index.take() {
                                                    let event = json!({
                                                        "type": "content_block_stop",
                                                        "index": index
                                                    });
                                                    let sse_data = format!("event: content_block_stop\ndata: {}\n\n",
                                                        serde_json::to_string(&event).unwrap_or_default());
                                                    yield Ok(Bytes::from(sse_data));
                                                }
                                                current_non_tool_block_type = None;

                                                for tool_call in tool_calls {
                                                    let (
                                                        anthropic_index,
                                                        id,
                                                        name,
                                                        should_start,
                                                        pending_after_start,
                                                        immediate_delta,
                                                    ) = {
                                                        let state = tool_blocks_by_index
                                                            .entry(tool_call.index)
                                                            .or_insert_with(|| {
                                                                let index = next_content_index;
                                                                next_content_index += 1;
                                                                ToolBlockState {
                                                                    anthropic_index: index,
                                                                    id: String::new(),
                                                                    name: String::new(),
                                                                    started: false,
                                                                    pending_args: String::new(),
                                                                    consecutive_whitespace: 0,
                                                                    aborted: false,
                                                                }
                                                            });

                                                        // 如果此 tool call 已被中止（无限空白 bug），跳过后续处理
                                                        if state.aborted {
                                                            continue;
                                                        }

                                                        if let Some(id) = &tool_call.id {
                                                            state.id = id.clone();
                                                        }
                                                        if let Some(function) = &tool_call.function {
                                                            if let Some(name) = &function.name {
                                                                state.name = name.clone();
                                                            }
                                                        }

                                                        let should_start =
                                                            !state.started
                                                                && !state.id.is_empty()
                                                                && !state.name.is_empty();
                                                        if should_start {
                                                            state.started = true;
                                                        }
                                                        let pending_after_start = if should_start
                                                            && !state.pending_args.is_empty()
                                                        {
                                                            Some(std::mem::take(&mut state.pending_args))
                                                        } else {
                                                            None
                                                        };
                                                        let args_delta = tool_call
                                                            .function
                                                            .as_ref()
                                                            .and_then(|f| f.arguments.clone());
                                                        let immediate_delta = if let Some(args) = args_delta {
                                                            // 无限空白 bug 检测：跟踪连续空白字符
                                                            for ch in args.chars() {
                                                                if ch.is_whitespace() {
                                                                    state.consecutive_whitespace += 1;
                                                                } else {
                                                                    state.consecutive_whitespace = 0;
                                                                }
                                                            }
                                                            if state.consecutive_whitespace >= INFINITE_WHITESPACE_THRESHOLD {
                                                                log::warn!("[Copilot] 检测到无限空白 bug，中止此 tool call 流");
                                                                state.aborted = true;
                                                                None
                                                            } else if state.started {
                                                                Some(args)
                                                            } else {
                                                                state.pending_args.push_str(&args);
                                                                None
                                                            }
                                                        } else {
                                                            None
                                                        };
                                                        (
                                                            state.anthropic_index,
                                                            state.id.clone(),
                                                            state.name.clone(),
                                                            should_start,
                                                            pending_after_start,
                                                            immediate_delta,
                                                        )
                                                    };

                                                    if should_start {
                                                        let event = json!({
                                                            "type": "content_block_start",
                                                            "index": anthropic_index,
                                                            "content_block": {
                                                                "type": "tool_use",
                                                                "id": id,
                                                                "name": name
                                                            }
                                                        });
                                                        let sse_data = format!("event: content_block_start\ndata: {}\n\n",
                                                            serde_json::to_string(&event).unwrap_or_default());
                                                        yield Ok(Bytes::from(sse_data));
                                                        open_tool_block_indices.insert(anthropic_index);
                                                    }

                                                    if let Some(args) = pending_after_start {
                                                        let event = json!({
                                                            "type": "content_block_delta",
                                                            "index": anthropic_index,
                                                            "delta": {
                                                                "type": "input_json_delta",
                                                                "partial_json": args
                                                            }
                                                        });
                                                        let sse_data = format!("event: content_block_delta\ndata: {}\n\n",
                                                            serde_json::to_string(&event).unwrap_or_default());
                                                        yield Ok(Bytes::from(sse_data));
                                                    }

                                                    if let Some(args) = immediate_delta {
                                                        let event = json!({
                                                            "type": "content_block_delta",
                                                            "index": anthropic_index,
                                                            "delta": {
                                                                "type": "input_json_delta",
                                                                "partial_json": args
                                                            }
                                                        });
                                                        let sse_data = format!("event: content_block_delta\ndata: {}\n\n",
                                                            serde_json::to_string(&event).unwrap_or_default());
                                                        yield Ok(Bytes::from(sse_data));
                                                    }
                                                }
                                            }
                                        }

                                        // 处理 finish_reason。
                                        // 注意：OpenRouter 某些 provider 会发送多个带 finish_reason 的 chunk
                                        // （第一个 usage 为 null，后续才补全）。此处只做缓存，不立即发送，
                                        // 等到 [DONE] 或流末尾再统一发出，确保 usage 完整且只发一次。
                                        if let Some(finish_reason) = &choice.finish_reason {
                                            let stop_reason = map_stop_reason(Some(finish_reason));
                                            let usage_json = latest_usage.clone();

                                            if has_emitted_message_delta {
                                                // 更新缓存的 message_delta usage（如果有更完整的 usage）
                                                if let (Some((_, ref mut usage)), Some(uj)) = (&mut pending_message_delta, usage_json) {
                                                    *usage = Some(uj);
                                                }
                                                continue;
                                            }
                                            has_emitted_message_delta = true;

                                            // finish_reason 边界：冲刷 inline think 残留
                                            // （未闭合的 think 块按思考内容下发），再统一关块。
                                            let (thinking, text) = inline_think.flush();
                                            for (block_type, delta) in
                                                [("thinking", thinking), ("text", text)]
                                            {
                                                if let Some(delta) = &delta {
                                                    for sse_data in non_tool_block_events(
                                                        block_type,
                                                        delta,
                                                        &mut next_content_index,
                                                        &mut current_non_tool_block_type,
                                                        &mut current_non_tool_block_index,
                                                    ) {
                                                        yield Ok(Bytes::from(sse_data));
                                                    }
                                                }
                                            }

                                            if let Some(index) = current_non_tool_block_index.take() {
                                                let event = json!({
                                                    "type": "content_block_stop",
                                                    "index": index
                                                });
                                                let sse_data = format!("event: content_block_stop\ndata: {}\n\n",
                                                    serde_json::to_string(&event).unwrap_or_default());
                                                yield Ok(Bytes::from(sse_data));
                                            }
                                            current_non_tool_block_type = None;

                                            // Late start for blocks that accumulated args before id/name arrived.
                                            let mut late_tool_starts: Vec<(u32, String, String, String)> =
                                                Vec::new();
                                            for (tool_idx, state) in tool_blocks_by_index.iter_mut() {
                                                if state.started {
                                                    continue;
                                                }
                                                let has_payload = !state.pending_args.is_empty()
                                                    || !state.id.is_empty()
                                                    || !state.name.is_empty();
                                                if !has_payload {
                                                    continue;
                                                }
                                                let fallback_id = if state.id.is_empty() {
                                                    format!("tool_call_{tool_idx}")
                                                } else {
                                                    state.id.clone()
                                                };
                                                let fallback_name = if state.name.is_empty() {
                                                    "unknown_tool".to_string()
                                                } else {
                                                    state.name.clone()
                                                };
                                                state.started = true;
                                                let pending = std::mem::take(&mut state.pending_args);
                                                late_tool_starts.push((
                                                    state.anthropic_index,
                                                    fallback_id,
                                                    fallback_name,
                                                    pending,
                                                ));
                                            }
                                            late_tool_starts.sort_unstable_by_key(|(index, _, _, _)| *index);
                                            for (index, id, name, pending) in late_tool_starts {
                                                let event = json!({
                                                    "type": "content_block_start",
                                                    "index": index,
                                                    "content_block": {
                                                        "type": "tool_use",
                                                        "id": id,
                                                        "name": name
                                                    }
                                                });
                                                let sse_data = format!("event: content_block_start\ndata: {}\n\n",
                                                    serde_json::to_string(&event).unwrap_or_default());
                                                yield Ok(Bytes::from(sse_data));
                                                open_tool_block_indices.insert(index);
                                                if !pending.is_empty() {
                                                    let delta_event = json!({
                                                        "type": "content_block_delta",
                                                        "index": index,
                                                        "delta": {
                                                            "type": "input_json_delta",
                                                            "partial_json": pending
                                                        }
                                                    });
                                                    let delta_sse = format!("event: content_block_delta\ndata: {}\n\n",
                                                        serde_json::to_string(&delta_event).unwrap_or_default());
                                                    yield Ok(Bytes::from(delta_sse));
                                                }
                                            }

                                            if !open_tool_block_indices.is_empty() {
                                                let mut tool_indices: Vec<u32> =
                                                    open_tool_block_indices.iter().copied().collect();
                                                tool_indices.sort_unstable();
                                                for index in tool_indices {
                                                    let event = json!({
                                                        "type": "content_block_stop",
                                                        "index": index
                                                    });
                                                    let sse_data = format!("event: content_block_stop\ndata: {}\n\n",
                                                        serde_json::to_string(&event).unwrap_or_default());
                                                    yield Ok(Bytes::from(sse_data));
                                                }
                                                open_tool_block_indices.clear();
                                            }

                                            // 缓存 message_delta，等到 [DONE] 时发送（以便收集完整的 usage）
                                            pending_message_delta = Some((stop_reason, usage_json));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    log::error!("Stream error: upstream stream failed");
                    stream_ended_with_error = true;
                    // 错误路径同样冲刷 inline think 残留：先下发已收到的载荷，
                    // 再以 error 事件收尾，不伪造成功终止事件。
                    let (thinking, text) = inline_think.flush();
                    for (block_type, delta) in [("thinking", thinking), ("text", text)] {
                        if let Some(delta) = &delta {
                            for sse_data in non_tool_block_events(
                                block_type,
                                delta,
                                &mut next_content_index,
                                &mut current_non_tool_block_type,
                                &mut current_non_tool_block_index,
                            ) {
                                yield Ok(Bytes::from(sse_data));
                            }
                        }
                    }
                    let error_event = json!({
                        "type": "error",
                        "error": {
                            "type": "stream_error",
                            "message": format!("Stream error: {e}")
                        }
                    });
                    let sse_data = format!("event: error\ndata: {}\n\n",
                        serde_json::to_string(&error_event).unwrap_or_default());
                    yield Ok(Bytes::from(sse_data));
                    break;
                }
            }
        }

        // 流自然结束（含上游截断、无 finish_reason/[DONE]）也冲刷 inline think
        // 残留：已收到的内容必须下发，不得整段留在缓冲区丢弃。
        let (thinking, text) = inline_think.flush();
        for (block_type, delta) in [("thinking", thinking), ("text", text)] {
            if let Some(delta) = &delta {
                for sse_data in non_tool_block_events(
                    block_type,
                    delta,
                    &mut next_content_index,
                    &mut current_non_tool_block_type,
                    &mut current_non_tool_block_index,
                ) {
                    yield Ok(Bytes::from(sse_data));
                }
            }
        }

        // 流自然结束但未收到 [DONE] 时，确保发送缓存的 message_delta 和 message_stop。
        // 若上游已显式报错，则只保留 error 事件，避免把失败伪装成成功完成。
        if !stream_ended_with_error {
            let emitted_pending_message_delta = if let Some((stop_reason, usage_json)) =
                pending_message_delta.take()
            {
                let event = build_message_delta_event(stop_reason, usage_json);
                let sse_data = format!("event: message_delta\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default());
                log::debug!("[Claude/OpenRouter] >>> Anthropic SSE: message_delta (at stream end)");
                yield Ok(Bytes::from(sse_data));
                true
            } else {
                false
            };

            if emitted_pending_message_delta && !has_sent_message_stop {
                let event = json!({"type": "message_stop"});
                let sse_data = format!("event: message_stop\ndata: {}\n\n",
                    serde_json::to_string(&event).unwrap_or_default());
                log::debug!("[Claude/OpenRouter] >>> Anthropic SSE: message_stop (at stream end)");
                yield Ok(Bytes::from(sse_data));
            }
        }
    }
}

/// Extract cache_read tokens from Usage, checking direct field, OpenAI details, and DeepSeek fallback
fn extract_cache_read_tokens(usage: &Usage) -> Option<u32> {
    // Direct field takes priority (compatible servers)
    if let Some(v) = usage.cache_read_input_tokens {
        return Some(v);
    }
    // OpenAI standard: prompt_tokens_details.cached_tokens
    if let Some(v) = usage
        .prompt_tokens_details
        .as_ref()
        .and_then(|d| d.cached_tokens)
    {
        return Some(v);
    }
    // DeepSeek Chat documented cache-hit field
    usage.prompt_cache_hit_tokens
}

/// Extract cache-write tokens from direct compatibility fields or OpenAI details.
fn extract_cache_write_tokens(usage: &Usage) -> Option<u32> {
    if let Some(value) = usage.cache_creation_input_tokens {
        return Some(value);
    }
    usage
        .prompt_tokens_details
        .as_ref()
        .and_then(|details| details.cache_write_tokens)
}

/// 映射停止原因
fn map_stop_reason(finish_reason: Option<&str>) -> Option<String> {
    finish_reason.map(|r| {
        match r {
            "tool_calls" | "function_call" => "tool_use",
            "stop" => "end_turn",
            "length" => "max_tokens",
            "content_filter" => "end_turn",
            _ => {
                log::warn!("[Claude/OpenRouter] Unknown finish_reason in streaming: unknown");
                "end_turn"
            }
        }
        .to_string()
    })
}

#[cfg(test)]
mod tests;
