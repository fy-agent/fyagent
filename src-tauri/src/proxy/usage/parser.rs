//! Response Parser - 从 API 响应中提取 token 使用量
//!
//! 支持多种 API 格式：
//! - Claude API (非流式和流式)
//! - OpenRouter (OpenAI 格式)
//! - Codex API (非流式和流式)
//! - Gemini API (非流式和流式)

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};

/// Converters fill in mandatory wire counters. Remember which counters the
/// upstream actually supplied before those defaults reach the usage logger.
#[derive(Clone, Default)]
pub(crate) struct ReportedTokenObserver(Option<Arc<AtomicU8>>);

impl ReportedTokenObserver {
    pub(crate) fn new(enabled: bool) -> Self {
        Self(enabled.then(|| Arc::new(AtomicU8::default())))
    }

    pub(crate) fn observe(&self, input: bool, output: bool) {
        if let Some(flags) = &self.0 {
            flags.fetch_or(u8::from(input) | (u8::from(output) << 1), Ordering::Relaxed);
        }
    }

    pub(crate) fn observe_openai(&self, usage: &Value) {
        let has = |key: &str| usage.get(key).and_then(Value::as_u64).is_some();
        self.observe(
            has("input_tokens") || has("prompt_tokens"),
            has("output_tokens") || has("completion_tokens"),
        );
    }

    pub(crate) fn observe_gemini(&self, usage: &Value) {
        let prompt = usage.get("promptTokenCount").and_then(Value::as_u64);
        let total = usage.get("totalTokenCount").and_then(Value::as_u64);
        let candidates = usage.get("candidatesTokenCount").and_then(Value::as_u64);
        let thoughts = usage.get("thoughtsTokenCount").and_then(Value::as_u64);
        self.observe(
            prompt.is_some(),
            gemini_output_is_complete(prompt, total, candidates, thoughts),
        );
    }

    pub(crate) fn observe_anthropic(&self, usage: &Value) {
        self.observe(
            usage.get("input_tokens").and_then(Value::as_u64).is_some(),
            usage.get("output_tokens").and_then(Value::as_u64).is_some(),
        );
    }

    pub(crate) fn apply(&self, usage: &mut TokenUsage) {
        let flags = self.0.as_ref().map_or(0, |f| f.load(Ordering::Relaxed));
        usage.input_reported = flags & 1 != 0;
        usage.output_reported = flags & 2 != 0;
    }
}

pub(crate) fn openai_cache_read_tokens(usage: &Value) -> Option<u32> {
    usage
        .get("cache_read_input_tokens")
        .or_else(|| usage.pointer("/input_tokens_details/cached_tokens"))
        .or_else(|| usage.pointer("/prompt_tokens_details/cached_tokens"))
        // DeepSeek Chat 的文档化缓存命中字段，末位兜底：官方端点目前把同值
        // 镜像进未文档化的 prompt_tokens_details.cached_tokens（上面标准字段
        // 已命中），仅当上游只发文档字段、不发镜像时本兜底生效（如部分中转），
        // 并防御未文档化镜像将来消失。prompt_tokens 本身已含命中+未命中
        // （miss 见 prompt_cache_miss_tokens，仅作参考、无需在此扣减），
        // 故命中数直接作 cache_read 即可。
        .or_else(|| usage.get("prompt_cache_hit_tokens"))
        .and_then(Value::as_u64)
        .map(|v| v as u32)
}

pub(crate) fn openai_cache_write_tokens(usage: &Value) -> Option<u32> {
    usage
        .get("cache_creation_input_tokens")
        .or_else(|| usage.pointer("/input_tokens_details/cache_write_tokens"))
        .or_else(|| usage.pointer("/prompt_tokens_details/cache_write_tokens"))
        .and_then(Value::as_u64)
        .map(|v| v as u32)
}

/// 判定 Gemini 输出 token 证据是否完整：
/// 仅上报 `thoughtsTokenCount` 而同时缺失 `candidatesTokenCount` 与可用 `totalTokenCount` 时，
/// 可见候选输出分量未知，保留已测思考 token 数但不得标记 `output_reported = true`（Pass-14 P1 #2）。
pub(crate) fn gemini_output_is_complete(
    prompt_tokens: Option<u64>,
    total_tokens: Option<u64>,
    candidates_tokens: Option<u64>,
    thoughts_tokens: Option<u64>,
) -> bool {
    if candidates_tokens.is_some() {
        return true;
    }
    match (prompt_tokens, total_tokens) {
        (Some(prompt), Some(total)) => total >= prompt.saturating_add(thoughts_tokens.unwrap_or(0)),
        _ => false,
    }
}

/// 统一解析 Gemini 输出 token 数：
/// 在 `totalTokenCount - promptTokenCount` 与 `candidatesTokenCount + thoughtsTokenCount` 之间取较大值，
/// 避免占位 `totalTokenCount: 0`、缺失或未随尾块递增的陈旧 `totalTokenCount` 吞掉最终输出/思考 token。
pub(crate) fn resolve_gemini_output_tokens(
    prompt_tokens: u64,
    total_tokens: Option<u64>,
    candidates_tokens: Option<u64>,
    thoughts_tokens: Option<u64>,
) -> u64 {
    let derived_from_total = total_tokens
        .map(|total| total.saturating_sub(prompt_tokens))
        .unwrap_or(0);
    let derived_from_parts = candidates_tokens
        .unwrap_or(0)
        .saturating_add(thoughts_tokens.unwrap_or(0));
    derived_from_total.max(derived_from_parts)
}

/// Session 日志 request_id 前缀，与 `session_usage.rs` 中的格式保持一致
pub const SESSION_REQUEST_ID_PREFIX: &str = "session:";

/// Claude Code and Claude Desktop share Claude message ids with the session
/// importer, so both use the bare `session:{message_id}` namespace. Other
/// apps retain app/provider scoping to avoid collisions between upstreams.
pub fn dedup_scope_for_app<'a>(
    app_type: &'a str,
    provider_id: &'a str,
) -> Option<(&'a str, &'a str)> {
    (!matches!(app_type, "claude" | "claude-desktop")).then_some((app_type, provider_id))
}

fn response_id(body: &Value, field: &str) -> Option<String> {
    body.get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Token 使用量统计
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u32,
    pub output_tokens: u32,
    #[serde(skip)]
    pub input_reported: bool,
    #[serde(skip)]
    pub output_reported: bool,
    #[serde(skip)]
    pub cache_read_reported: bool,
    #[serde(skip)]
    pub cache_creation_reported: bool,
    pub cache_read_tokens: u32,
    pub cache_creation_tokens: u32,
    /// 从响应中提取的实际模型名称（如果可用）
    pub model: Option<String>,
    /// 从响应中提取的消息 ID（用于跨源去重）
    ///
    /// Claude API: `msg_xxx`，与 session JSONL 中的 `message.id` 一致
    #[serde(skip)]
    pub message_id: Option<String>,
}

impl TokenUsage {
    /// Converters may synthesize mandatory wire counters. Only the original
    /// upstream usage establishes whether its zeroes were explicitly supplied.
    pub(crate) fn copy_reported_fields(&mut self, original: Option<&Self>) {
        self.input_reported = original.is_some_and(|u| u.input_reported);
        self.output_reported = original.is_some_and(|u| u.output_reported);
        self.cache_read_reported = original.is_some_and(|u| u.cache_read_reported);
        self.cache_creation_reported = original.is_some_and(|u| u.cache_creation_reported);
    }

    /// Merge per-field reported presence from a Codex/OpenAI usage object
    /// without clearing flags previously observed on earlier chunks.
    pub(crate) fn merge_codex_reported_from_body(&mut self, body: &Value) {
        let Some(usage) = body.get("usage").filter(|u| u.is_object()) else {
            return;
        };
        let has = |key: &str| usage.get(key).and_then(Value::as_u64).is_some();
        self.input_reported |= has("prompt_tokens") || has("input_tokens");
        self.output_reported |= has("completion_tokens") || has("output_tokens");
        self.cache_read_reported |= openai_cache_read_tokens(usage).is_some();
        self.cache_creation_reported |= openai_cache_write_tokens(usage).is_some();
    }

    /// 生成稳定 request_id。Claude 不加作用域，以便继续与 session JSONL 的
    /// `session:{message_id}` 主键收敛；其他协议加入 app/provider 作用域，避免
    /// 不同上游复用 envelope id 时互相覆盖。
    pub fn dedup_request_id(&self, scope: Option<(&str, &str)>) -> String {
        self.message_id
            .as_ref()
            .map(|message_id| match scope {
                Some((app_type, provider_id)) => {
                    format!("{SESSION_REQUEST_ID_PREFIX}{app_type}:{provider_id}:{message_id}")
                }
                None => format!("{SESSION_REQUEST_ID_PREFIX}{message_id}"),
            })
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
    }

    /// 是否产生了任一计费维度的 token。
    ///
    /// 用于在写入前过滤全 0 的空 usage：当 OpenAI 兼容上游在流式下省略 usage 时，
    /// 转换器会合成一个全 0 的终止事件，若无 message_id 则 `dedup_request_id`
    /// 退化为随机 UUID，导致每笔请求插入一条无意义的空行、虚增请求数。
    pub fn has_billable_tokens(&self) -> bool {
        self.input_tokens > 0
            || self.output_tokens > 0
            || self.cache_read_tokens > 0
            || self.cache_creation_tokens > 0
    }
}

impl TokenUsage {
    /// 从 Claude API 非流式响应解析
    pub fn from_claude_response(body: &Value) -> Option<Self> {
        let usage = body.get("usage")?;
        // 提取响应中的模型名称
        let model = body
            .get("model")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let message_id = response_id(body, "id");

        Some(Self {
            input_tokens: usage.get("input_tokens")?.as_u64()? as u32,
            output_tokens: usage.get("output_tokens")?.as_u64()? as u32,
            input_reported: true,
            output_reported: true,
            cache_read_reported: usage
                .get("cache_read_input_tokens")
                .and_then(Value::as_u64)
                .is_some(),
            cache_creation_reported: usage
                .get("cache_creation_input_tokens")
                .and_then(Value::as_u64)
                .is_some(),
            cache_read_tokens: usage
                .get("cache_read_input_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            cache_creation_tokens: usage
                .get("cache_creation_input_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            model,
            message_id,
        })
    }

    /// 从 Claude API 流式响应解析
    #[allow(dead_code)]
    pub fn from_claude_stream_events(events: &[Value]) -> Option<Self> {
        let mut usage = Self::default();
        let mut model: Option<String> = None;
        let mut message_id: Option<String> = None;
        let mut input_from_delta = false;

        for event in events {
            if let Some(event_type) = event.get("type").and_then(|v| v.as_str()) {
                match event_type {
                    "message_start" => {
                        if let Some(message) = event.get("message") {
                            if model.is_none() {
                                if let Some(m) = message.get("model").and_then(|v| v.as_str()) {
                                    model = Some(m.to_string());
                                }
                            }
                            if message_id.is_none() {
                                if let Some(id) = response_id(message, "id") {
                                    message_id = Some(id);
                                }
                            }
                        }
                        if let Some(msg_usage) = event.get("message").and_then(|m| m.get("usage")) {
                            // 从 message_start 获取 input_tokens（原生 Claude API）
                            if let Some(input) =
                                msg_usage.get("input_tokens").and_then(|v| v.as_u64())
                            {
                                usage.input_reported = true;
                                usage.input_tokens = input as u32;
                            }
                            usage.cache_read_reported = msg_usage
                                .get("cache_read_input_tokens")
                                .and_then(Value::as_u64)
                                .is_some();
                            usage.cache_creation_reported = msg_usage
                                .get("cache_creation_input_tokens")
                                .and_then(Value::as_u64)
                                .is_some();
                            usage.cache_read_tokens = msg_usage
                                .get("cache_read_input_tokens")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0)
                                as u32;
                            usage.cache_creation_tokens = msg_usage
                                .get("cache_creation_input_tokens")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0)
                                as u32;
                        }
                    }
                    "message_delta" => {
                        if let Some(delta_usage) = event.get("usage") {
                            // 从 message_delta 获取 output_tokens（防止尾部占位 0 覆写已测正数）
                            if let Some(output) =
                                delta_usage.get("output_tokens").and_then(|v| v.as_u64())
                            {
                                usage.output_reported = true;
                                let output = output as u32;
                                if output > 0 || usage.output_tokens == 0 {
                                    usage.output_tokens = output;
                                }
                            }

                            let delta_input = delta_usage
                                .get("input_tokens")
                                .and_then(|v| v.as_u64())
                                .map(|v| v as u32);
                            let delta_cache_read = delta_usage
                                .get("cache_read_input_tokens")
                                .and_then(|v| v.as_u64())
                                .map(|v| v as u32);
                            let delta_cache_creation = delta_usage
                                .get("cache_creation_input_tokens")
                                .and_then(|v| v.as_u64())
                                .map(|v| v as u32);

                            usage.input_reported |= delta_input.is_some();
                            usage.cache_read_reported |= delta_cache_read.is_some();
                            usage.cache_creation_reported |= delta_cache_creation.is_some();

                            // 部分 Anthropic-compatible SSE provider 会在 message_start 上报完整上下文，
                            // 但在 message_delta 上报修正后的 fresh input。遇到更小的正数 delta input
                            // 时采用 delta；若同一 usage 块带有缓存计数，也同步采用以避免重复计数。
                            // 若 delta 缺少缓存字段，则保留 start 中已有的缓存值作为 best-effort fallback。
                            if let Some(input) = delta_input {
                                let should_use_delta_input = input > 0
                                    && (usage.input_tokens == 0
                                        || input < usage.input_tokens
                                        || (input_from_delta && input <= usage.input_tokens));

                                if should_use_delta_input {
                                    usage.input_tokens = input;
                                    input_from_delta = true;
                                    if let Some(cache_read) = delta_cache_read {
                                        usage.cache_read_tokens = cache_read;
                                    }
                                    if let Some(cache_creation) = delta_cache_creation {
                                        usage.cache_creation_tokens = cache_creation;
                                    }
                                }
                            }
                            // 从 message_delta 中处理缓存命中(cache_read_input_tokens)
                            if usage.cache_read_tokens == 0 {
                                if let Some(cache_read) = delta_cache_read {
                                    usage.cache_read_tokens = cache_read;
                                }
                            }
                            // 从 message_delta 中处理缓存创建(cache_creation_input_tokens)
                            // 注: 现在 zhipu 没有返回 cache_creation_input_tokens 字段
                            if usage.cache_creation_tokens == 0 {
                                if let Some(cache_creation) = delta_cache_creation {
                                    usage.cache_creation_tokens = cache_creation;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        // 用 has_billable_tokens 而非仅看 input/output：完全缓存命中、无输出的流式请求
        // （input==0 && output==0 但 cache_read>0）是真实的 cache-read 计费，必须保留。
        // Gemini→Anthropic 路径在 input 改为 fresh(promptTokenCount - cachedContentTokenCount)
        // 后尤其会出现这种全缓存场景；旧 gate 会把它当成"无 usage"丢弃。
        if usage.has_billable_tokens() {
            usage.model = model;
            usage.message_id = message_id;
            Some(usage)
        } else {
            None
        }
    }

    /// 从 Codex API 非流式响应解析
    pub fn from_codex_response(body: &Value) -> Option<Self> {
        let usage = body.get("usage");
        if usage.is_none() {
            log::debug!("[Codex] 响应中没有 usage 字段");
            return None;
        }
        let usage = usage?;

        let input_tokens = usage.get("input_tokens").and_then(|v| v.as_u64());
        let output_tokens = usage.get("output_tokens").and_then(|v| v.as_u64());

        if input_tokens.is_none() || output_tokens.is_none() {
            log::debug!("[Codex] usage 字段缺少 input_tokens 或 output_tokens");
            return None;
        }

        // 提取响应中的模型名称
        let model = body
            .get("model")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let cached_tokens = openai_cache_read_tokens(usage);
        let cache_write_tokens = openai_cache_write_tokens(usage);

        Some(Self {
            input_tokens: input_tokens? as u32,
            output_tokens: output_tokens? as u32,
            input_reported: true,
            output_reported: true,
            cache_read_reported: cached_tokens.is_some(),
            cache_creation_reported: cache_write_tokens.is_some(),
            cache_read_tokens: cached_tokens.unwrap_or(0),
            cache_creation_tokens: cache_write_tokens.unwrap_or(0),
            model,
            message_id: response_id(body, "id"),
        })
    }

    /// 智能 Codex 响应解析 - 自动检测 OpenAI 或 Codex 格式
    ///
    /// Codex 支持两种 API 格式：
    /// - `/v1/responses`: 使用 input_tokens/output_tokens
    /// - `/v1/chat/completions`: 使用 prompt_tokens/completion_tokens (OpenAI 格式)
    ///
    /// 注意：记录原始 input_tokens，费用计算时再减去 cached_tokens
    pub fn from_codex_response_auto(body: &Value) -> Option<Self> {
        let usage = body.get("usage")?;

        // 检测格式：OpenAI 使用 prompt_tokens，Codex 使用 input_tokens
        if usage.get("prompt_tokens").is_some() {
            log::debug!("[Codex] 检测到 OpenAI 格式 (prompt_tokens)");
            Self::from_openai_response(body)
        } else if usage.get("input_tokens").is_some() {
            log::debug!("[Codex] 检测到 Codex 格式 (input_tokens)");
            // 使用非调整版本，记录原始 input_tokens
            Self::from_codex_response(body)
        } else {
            log::debug!("[Codex] 无法识别响应格式");
            None
        }
    }

    /// 智能 Codex 流式响应解析 - 自动检测 Codex Responses / Images / OpenAI 格式
    pub fn from_codex_stream_events_auto(events: &[Value]) -> Option<Self> {
        log::debug!("[Codex] 智能解析流式事件，共 {} 个事件", events.len());

        // 先尝试 Codex Responses API 格式 (response.completed 事件)
        for event in events {
            if let Some(event_type) = event.get("type").and_then(|v| v.as_str()) {
                if event_type == "response.completed" {
                    if let Some(response) = event.get("response") {
                        log::debug!("[Codex] 找到 response.completed 事件");
                        return Self::from_codex_response_auto(response);
                    }
                }
            }
        }

        // Images API 流式格式 (image_generation.completed 事件)：usage 直接挂在
        // 事件顶层，字段形态与 Codex 非流式响应一致；倒序取最后一个能按该形态
        // 解析的事件，跳过前面不含 usage 的 partial_image 事件。解析不成立时
        // 继续走下面的 OpenAI 回退，不改变既有路径
        if let Some(usage) = events
            .iter()
            .rev()
            .filter(|event| event.pointer("/usage/input_tokens").is_some())
            .find_map(Self::from_codex_response)
        {
            log::debug!("[Codex] 找到顶层 usage.input_tokens 事件");
            return Some(usage);
        }

        // 回退到 OpenAI Chat Completions 格式 (最后一个 chunk 包含 usage)
        log::debug!("[Codex] 尝试 OpenAI 流式格式");
        Self::from_openai_stream_events(events)
    }

    /// 从 OpenAI Chat Completions API 响应解析 (prompt_tokens, completion_tokens)
    pub fn from_openai_response(body: &Value) -> Option<Self> {
        let usage = body.get("usage")?;

        // OpenAI 使用 prompt_tokens 和 completion_tokens
        let prompt_tokens = usage.get("prompt_tokens").and_then(|v| v.as_u64())?;
        let completion_tokens = usage.get("completion_tokens").and_then(|v| v.as_u64())?;

        // 获取 cached_tokens (可能在 prompt_tokens_details 中)
        let cached_tokens = openai_cache_read_tokens(usage);
        let cache_write_tokens = openai_cache_write_tokens(usage);

        // 提取响应中的模型名称
        let model = body
            .get("model")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        Some(Self {
            input_tokens: prompt_tokens as u32,
            output_tokens: completion_tokens as u32,
            input_reported: true,
            output_reported: true,
            cache_read_reported: cached_tokens.is_some(),
            cache_creation_reported: cache_write_tokens.is_some(),
            cache_read_tokens: cached_tokens.unwrap_or(0),
            cache_creation_tokens: cache_write_tokens.unwrap_or(0),
            model,
            message_id: response_id(body, "id"),
        })
    }

    /// 从 OpenAI Chat Completions API 流式响应解析
    pub fn from_openai_stream_events(events: &[Value]) -> Option<Self> {
        log::debug!("[Codex] 解析 OpenAI 流式事件，共 {} 个事件", events.len());
        let mut prompt_tokens: Option<u32> = None;
        let mut completion_tokens: Option<u32> = None;
        let mut cache_read_tokens: Option<u32> = None;
        let mut cache_creation_tokens: Option<u32> = None;
        let mut model: Option<String> = None;
        let mut message_id: Option<String> = None;

        for event in events {
            if model.is_none() {
                if let Some(m) = event
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|m| !m.is_empty())
                {
                    model = Some(m.to_string());
                }
            }
            if message_id.is_none() {
                message_id = response_id(event, "id");
            }

            let Some(usage_val) = event.get("usage") else {
                continue;
            };
            let Some(usage) = usage_val.as_object() else {
                continue;
            };
            if usage.is_empty() {
                continue;
            }

            let mut matched_usage_field = false;
            if let Some(prompt) = usage.get("prompt_tokens").and_then(Value::as_u64) {
                let prompt = prompt as u32;
                if prompt > 0 || prompt_tokens.is_none() {
                    prompt_tokens = Some(prompt);
                }
                matched_usage_field = true;
            }
            if let Some(completion) = usage.get("completion_tokens").and_then(Value::as_u64) {
                let completion = completion as u32;
                if completion > 0 || completion_tokens.is_none() {
                    completion_tokens = Some(completion);
                }
                matched_usage_field = true;
            }
            if let Some(cached) = openai_cache_read_tokens(usage_val) {
                if cached > 0 || cache_read_tokens.is_none() {
                    cache_read_tokens = Some(cached);
                }
                matched_usage_field = true;
            }
            if let Some(cache_write) = openai_cache_write_tokens(usage_val) {
                if cache_write > 0 || cache_creation_tokens.is_none() {
                    cache_creation_tokens = Some(cache_write);
                }
                matched_usage_field = true;
            }

            if matched_usage_field {
                if let Some(m) = event
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|m| !m.is_empty())
                {
                    model = Some(m.to_string());
                }
                if let Some(id) = response_id(event, "id") {
                    message_id = Some(id);
                }
            }
        }

        let (Some(input_tokens), Some(output_tokens)) = (prompt_tokens, completion_tokens) else {
            log::debug!("[Codex] 未找到完整 usage 信息");
            return None;
        };
        log::debug!("[Codex] 找到非空 usage 字段");

        Some(Self {
            input_tokens,
            output_tokens,
            input_reported: true,
            output_reported: true,
            cache_read_reported: cache_read_tokens.is_some(),
            cache_creation_reported: cache_creation_tokens.is_some(),
            cache_read_tokens: cache_read_tokens.unwrap_or(0),
            cache_creation_tokens: cache_creation_tokens.unwrap_or(0),
            model,
            message_id,
        })
    }

    /// 从 Gemini API 非流式响应解析
    pub fn from_gemini_response(body: &Value) -> Option<Self> {
        let usage = body.get("usageMetadata")?;
        // 提取实际使用的模型名称（modelVersion 字段）
        let model = body
            .get("modelVersion")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let prompt_tokens = usage.get("promptTokenCount")?.as_u64()?;
        let total_tokens = usage.get("totalTokenCount").and_then(Value::as_u64);
        let candidates_tokens = usage.get("candidatesTokenCount").and_then(Value::as_u64);
        let thoughts_tokens = usage.get("thoughtsTokenCount").and_then(Value::as_u64);
        if total_tokens.is_none() && candidates_tokens.is_none() && thoughts_tokens.is_none() {
            return None;
        }

        // 输出 tokens：统一使用 total - prompt 与 candidates + thoughts 的较大值，
        // 兼容占位 totalTokenCount=0 或陈旧 total 的上游。
        let output_tokens = resolve_gemini_output_tokens(
            prompt_tokens,
            total_tokens,
            candidates_tokens,
            thoughts_tokens,
        ) as u32;
        let output_reported = gemini_output_is_complete(
            Some(prompt_tokens),
            total_tokens,
            candidates_tokens,
            thoughts_tokens,
        );

        Some(Self {
            input_tokens: prompt_tokens as u32,
            output_tokens,
            input_reported: true,
            output_reported,
            cache_read_reported: usage
                .get("cachedContentTokenCount")
                .and_then(Value::as_u64)
                .is_some(),
            cache_creation_reported: false,
            cache_read_tokens: usage
                .get("cachedContentTokenCount")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            cache_creation_tokens: 0,
            model,
            message_id: response_id(body, "responseId"),
        })
    }

    /// 从 Gemini API 流式响应解析
    #[allow(dead_code)]
    pub fn from_gemini_stream_chunks(chunks: &[Value]) -> Option<Self> {
        let mut total_input = 0u32;
        let mut total_tokens = 0u32;
        let mut candidates_tokens = 0u32;
        let mut thoughts_tokens = 0u32;
        let mut total_cache_read: Option<u32> = None;
        let mut input_reported = false;
        let mut total_reported = false;
        let mut candidates_reported = false;
        let mut thoughts_reported = false;
        let mut model: Option<String> = None;
        let mut message_id: Option<String> = None;

        for chunk in chunks {
            if let Some(usage) = chunk.get("usageMetadata") {
                // 输入 tokens (通常在所有 chunk 中保持不变；后续 chunk 省略或归零时保留已观测最大值)
                if let Some(prompt) = usage.get("promptTokenCount").and_then(Value::as_u64) {
                    input_reported = true;
                    total_input = total_input.max(prompt as u32);
                }

                // 总 tokens (包含输入 + 输出 + 思考)
                if let Some(total) = usage.get("totalTokenCount").and_then(Value::as_u64) {
                    total_reported = true;
                    total_tokens = total_tokens.max(total as u32);
                }

                if let Some(candidates) = usage.get("candidatesTokenCount").and_then(Value::as_u64)
                {
                    candidates_reported = true;
                    candidates_tokens = candidates_tokens.max(candidates as u32);
                }

                if let Some(thoughts) = usage.get("thoughtsTokenCount").and_then(Value::as_u64) {
                    thoughts_reported = true;
                    thoughts_tokens = thoughts_tokens.max(thoughts as u32);
                }

                // 缓存读取 tokens（后续 chunk 省略或归零时保留已观测最大值）
                if let Some(cached) = usage.get("cachedContentTokenCount").and_then(Value::as_u64) {
                    let cached = cached as u32;
                    total_cache_read =
                        Some(total_cache_read.map_or(cached, |prev| prev.max(cached)));
                }
            }

            // 提取实际使用的模型名称（modelVersion 字段）
            if model.is_none() {
                if let Some(model_version) = chunk.get("modelVersion").and_then(|v| v.as_str()) {
                    model = Some(model_version.to_string());
                }
            }
            if message_id.is_none() {
                message_id = response_id(chunk, "responseId");
            }
        }

        let output_reported = gemini_output_is_complete(
            input_reported.then_some(total_input as u64),
            total_reported.then_some(total_tokens as u64),
            candidates_reported.then_some(candidates_tokens as u64),
            thoughts_reported.then_some(thoughts_tokens as u64),
        );
        let total_output = resolve_gemini_output_tokens(
            total_input as u64,
            total_reported.then_some(total_tokens as u64),
            candidates_reported.then_some(candidates_tokens as u64),
            thoughts_reported.then_some(thoughts_tokens as u64),
        ) as u32;

        if total_input > 0 || total_output > 0 {
            Some(Self {
                input_tokens: total_input,
                output_tokens: total_output,
                input_reported,
                output_reported,
                cache_read_reported: total_cache_read.is_some(),
                cache_creation_reported: false,
                cache_read_tokens: total_cache_read.unwrap_or(0),
                cache_creation_tokens: 0,
                model,
                message_id,
            })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests;
