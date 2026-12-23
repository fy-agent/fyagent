//! 响应处理器模块
//!
//! 统一处理流式和非流式 API 响应

use super::{
    content_encoding::{decompress_body_with_limit, get_content_encoding, DecompressError},
    forwarder::ActiveConnectionGuard,
    handler_config::{StreamUsageEventFilter, UsageParserConfig},
    handler_context::{RequestContext, StreamingTimeoutConfig},
    hyper_client::{ProxyResponse, MAX_RESPONSE_BODY_BYTES},
    providers::streaming_gemini::merge_gemini_usage_metadata,
    server::ProxyState,
    sse::{strip_sse_field, SseBuffer},
    usage::parser::{openai_cache_read_tokens, openai_cache_write_tokens, TokenUsage},
    ProxyError,
};
use crate::database::PRICING_SOURCE_REQUEST;
use axum::http::{header::HeaderMap, HeaderName};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::stream::{Stream, StreamExt};
use serde_json::Value;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc, OnceLock,
    },
    time::Duration,
};
use tokio::sync::Mutex;

// ============================================================================
// 响应头处理
// ============================================================================

/// RFC 2616 / RFC 7230 中定义的不应被代理继续转发的响应头。
const HOP_BY_HOP_RESPONSE_HEADERS: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "trailers",
    "transfer-encoding",
    "upgrade",
];

/// 移除响应侧 hop-by-hop 头，以及 `Connection` 中点名的扩展头。
pub(crate) fn strip_hop_by_hop_response_headers(headers: &mut HeaderMap) {
    let connection_listed_headers: Vec<HeaderName> = headers
        .get_all(axum::http::header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .filter_map(|name| HeaderName::from_bytes(name.as_bytes()).ok())
        .collect();

    for name in HOP_BY_HOP_RESPONSE_HEADERS {
        headers.remove(*name);
    }

    for name in connection_listed_headers {
        headers.remove(name);
    }
}

/// 移除在重建响应体后会失真的实体头。
pub(crate) fn strip_entity_headers_for_rebuilt_body(headers: &mut HeaderMap) {
    headers.remove(axum::http::header::CONTENT_ENCODING);
    headers.remove(axum::http::header::CONTENT_LENGTH);
    headers.remove(axum::http::header::TRANSFER_ENCODING);
}

/// 读取响应体并在需要时解压，确保 headers 与返回 body 一致。
///
/// `body_timeout`: 整包超时。当非零时用 `tokio::time::timeout` 包住 `.bytes()` 调用，
/// 防止上游发完响应头后卡住 body 导致请求永远挂住。
/// 传入 `Duration::ZERO` 表示不启用超时（故障转移关闭时）。
pub(crate) async fn read_decoded_body(
    response: ProxyResponse,
    tag: &str,
    body_timeout: Duration,
) -> Result<(HeaderMap, http::StatusCode, Bytes), ProxyError> {
    let mut headers = response.headers().clone();
    let status = response.status();
    let bytes_future = response.bytes_with_limit(MAX_RESPONSE_BODY_BYTES);
    let raw_bytes = if body_timeout.is_zero() {
        bytes_future.await?
    } else {
        tokio::time::timeout(body_timeout, bytes_future)
            .await
            .map_err(|_| {
                ProxyError::Timeout(format!(
                    "响应体读取超时: {}s（上游发完响应头后 body 未到达）",
                    body_timeout.as_secs()
                ))
            })??
    };

    log::debug!(
        "[{tag}] 已接收上游响应体: status={}, bytes={}, header_summary_bytes={}",
        status.as_u16(),
        raw_bytes.len(),
        format_headers(&headers).len()
    );

    let mut body_bytes = raw_bytes.clone();
    let mut decoded = false;

    if let Some(encoding) = get_content_encoding(&headers) {
        log::debug!("[{tag}] 解压非流式响应: encoded body");
        match decompress_body_with_limit(&encoding, &raw_bytes, MAX_RESPONSE_BODY_BYTES) {
            Ok(Some(decompressed)) => {
                // 解码器在预算耗尽处即截停，此处必然 ≤ MAX_RESPONSE_BODY_BYTES
                body_bytes = Bytes::from(decompressed);
                decoded = true;
            }
            // 不支持的编码：原样透传且保留 content-encoding 头，
            // 让下游诊断/客户端知道这仍是压缩字节
            Ok(None) => {}
            Err(DecompressError::TooLarge { .. }) => {
                return Err(ProxyError::ResponseBodyTooLarge(MAX_RESPONSE_BODY_BYTES));
            }
            Err(DecompressError::Io(_)) => {
                log::warn!("[{tag}] 解压失败: invalid data，使用原始数据");
            }
        }
    }

    if decoded {
        strip_entity_headers_for_rebuilt_body(&mut headers);
    }

    Ok((headers, status, body_bytes))
}

// ============================================================================
// 公共接口
// ============================================================================

/// 检测响应是否为 SSE 流式响应
///
/// 上游标了 `text/event-stream` 就是流；客户端要的是流（`request_is_stream`）、
/// 上游 2xx 却完全不带 Content-Type 时也按流处理。chatgpt.com 的 Codex
/// Responses 回包就不带这个头：当成整包读会把实时输出攒到回合结束才一次性
/// 交给客户端，SSE 文本按 JSON 解析失败，用量记成 0（会话日志导入随之去重
/// 不上，同一回合出现两行）。只认“缺头”，不认任意非 JSON：网关忽略
/// `stream: true`、回一个标成 `text/plain` 的 JSON 时，仍按整包解析用量。
#[inline]
pub fn is_sse_response(response: &ProxyResponse, request_is_stream: bool) -> bool {
    response.is_sse()
        || (request_is_stream
            && response.status().is_success()
            && response.content_type().is_none())
}

/// 处理流式响应
pub async fn handle_streaming(
    response: ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    parser_config: &UsageParserConfig,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Response {
    let status = response.status();
    log::debug!(
        "[{}] 已接收上游流式响应: status={}, header_summary_bytes={}",
        ctx.tag,
        status.as_u16(),
        format_headers(response.headers()).len()
    );
    // 检查流式响应是否被压缩（SSE 通常不压缩，如果压缩则 SSE 解析会失败）
    if get_content_encoding(response.headers()).is_some() {
        log::warn!(
            "[{}] 流式响应含 content-encoding，SSE 解析可能失败。上游压缩了 SSE 流。",
            ctx.tag
        );
    }

    let mut response_headers = response.headers().clone();
    strip_hop_by_hop_response_headers(&mut response_headers);

    let mut builder = axum::response::Response::builder().status(status);

    // 复制响应头
    for (key, value) in &response_headers {
        builder = builder.header(key, value);
    }

    // 创建字节流
    let stream = response.bytes_stream();

    // 创建使用量收集器；关闭 usage logging 时不要在流式热路径上解析每个 SSE event。
    let usage_collector = create_usage_collector(ctx, state, status.as_u16(), parser_config).await;

    // 获取流式超时配置
    let timeout_config = ctx.streaming_timeout_config();

    // 创建带日志和超时的透传流
    let logged_stream = create_logged_passthrough_stream(
        stream,
        ctx.tag,
        usage_collector,
        timeout_config,
        connection_guard,
    );

    let body = axum::body::Body::from_stream(logged_stream);
    match builder.body(body) {
        Ok(resp) => resp,
        Err(e) => {
            log::error!("[{}] 构建流式响应失败: {e}", ctx.tag);
            ProxyError::Internal(format!("Failed to build streaming response: {e}")).into_response()
        }
    }
}

/// 处理非流式响应
pub async fn handle_non_streaming(
    response: ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    parser_config: &UsageParserConfig,
    // guard 在函数 scope 内持有，整包响应读取完成后随函数返回一并 drop
    _connection_guard: Option<ActiveConnectionGuard>,
) -> Result<Response, ProxyError> {
    // 整包超时：仅在故障转移开启且配置值非零时生效
    let body_timeout =
        if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0 {
            Duration::from_secs(ctx.app_config.non_streaming_timeout as u64)
        } else {
            Duration::ZERO
        };
    let (mut response_headers, status, body_bytes) =
        read_decoded_body(response, ctx.tag, body_timeout).await?;
    strip_hop_by_hop_response_headers(&mut response_headers);

    log::debug!(
        "[{}] 上游响应体已接收: bytes={} (content omitted)",
        ctx.tag,
        body_bytes.len()
    );

    // 解析并记录使用量。关闭 usage logging 时直接跳过，避免非流式响应整包 JSON parse。
    if usage_logging_enabled(state).await {
        if let Ok(json_value) = serde_json::from_slice::<Value>(&body_bytes) {
            // 解析使用量
            if let Some(usage) = (parser_config.response_parser)(&json_value) {
                // 归因优先级：usage 解析出的模型 → 响应 model 字段 → 映射后的出站
                // 模型（路由接管真值）→ 客户端请求模型。空字符串视为缺失。
                let model = usage
                    .model
                    .clone()
                    .filter(|m| !m.is_empty())
                    .or_else(|| {
                        json_value
                            .get("model")
                            .and_then(|m| m.as_str())
                            .filter(|m| !m.is_empty())
                            .map(str::to_string)
                    })
                    .or_else(|| ctx.outbound_model.clone())
                    .unwrap_or_else(|| ctx.request_model.clone());

                spawn_log_usage(
                    state,
                    ctx,
                    usage,
                    &model,
                    &ctx.request_model,
                    status.as_u16(),
                    false,
                )
                .await;
            } else {
                let model = json_value
                    .get("model")
                    .and_then(|m| m.as_str())
                    .filter(|m| !m.is_empty())
                    .map(str::to_string)
                    .or_else(|| ctx.outbound_model.clone())
                    .unwrap_or_else(|| ctx.request_model.clone());
                spawn_log_usage(
                    state,
                    ctx,
                    TokenUsage::default(),
                    &model,
                    &ctx.request_model,
                    status.as_u16(),
                    false,
                )
                .await;
                log::debug!(
                    "[{}] 未能解析 usage 信息，跳过记录",
                    parser_config.app_type_str
                );
            }
        } else {
            log::debug!(
                "[{}] <<< 响应 (非 JSON): {} bytes",
                ctx.tag,
                body_bytes.len()
            );
            spawn_log_usage(
                state,
                ctx,
                TokenUsage::default(),
                ctx.outbound_model.as_deref().unwrap_or(&ctx.request_model),
                &ctx.request_model,
                status.as_u16(),
                false,
            )
            .await;
        }
    } else {
        log::debug!("[{}] usage logging 已关闭，跳过非流式 usage 解析", ctx.tag);
    }

    // 构建响应
    let mut builder = axum::response::Response::builder().status(status);
    for (key, value) in response_headers.iter() {
        builder = builder.header(key, value);
    }

    let body = axum::body::Body::from(body_bytes);
    builder.body(body).map_err(|e| {
        log::error!("[{}] 构建响应失败: {e}", ctx.tag);
        ProxyError::Internal(format!("Failed to build response: {e}"))
    })
}

/// 通用响应处理入口
///
/// 根据响应类型自动选择流式或非流式处理
pub async fn process_response(
    response: ProxyResponse,
    ctx: &RequestContext,
    state: &ProxyState,
    parser_config: &UsageParserConfig,
    request_is_stream: bool,
    connection_guard: Option<ActiveConnectionGuard>,
) -> Result<Response, ProxyError> {
    if is_sse_response(&response, request_is_stream) {
        Ok(handle_streaming(response, ctx, state, parser_config, connection_guard).await)
    } else {
        handle_non_streaming(response, ctx, state, parser_config, connection_guard).await
    }
}

// ============================================================================
// SSE 使用量收集器
// ============================================================================

type UsageCallbackWithTiming = Arc<dyn Fn(Vec<Value>, Option<u64>) + Send + Sync + 'static>;

const META_FLAG_ID: u8 = 1;
const META_FLAG_MODEL: u8 = 2;

fn non_empty_str_field(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[derive(Default)]
struct StreamMeta {
    id: Option<String>,
    model: Option<String>,
    response_id: Option<String>,
    model_version: Option<String>,
}

impl StreamMeta {
    fn capture(&mut self, obj: &serde_json::Map<String, Value>) -> u8 {
        if self.id.is_none() {
            self.id = non_empty_str_field(obj, "id");
        }
        if self.model.is_none() {
            self.model = non_empty_str_field(obj, "model");
        }
        if self.response_id.is_none() {
            self.response_id = non_empty_str_field(obj, "responseId");
        }
        if self.model_version.is_none() {
            self.model_version = non_empty_str_field(obj, "modelVersion");
        }
        self.flags()
    }

    fn flags(&self) -> u8 {
        let mut flags = 0u8;
        if self.id.is_some() {
            flags |= META_FLAG_ID;
        }
        if self.model.is_some() {
            flags |= META_FLAG_MODEL;
        }
        flags
    }

    fn into_fallback_object(self) -> Option<Value> {
        let mut map = serde_json::Map::new();
        if let Some(id) = self.id {
            map.insert("id".to_string(), Value::String(id));
        }
        if let Some(model) = self.model {
            map.insert("model".to_string(), Value::String(model));
        }
        if let Some(response_id) = self.response_id {
            map.insert("responseId".to_string(), Value::String(response_id));
        }
        if let Some(model_version) = self.model_version {
            map.insert("modelVersion".to_string(), Value::String(model_version));
        }
        (!map.is_empty()).then_some(Value::Object(map))
    }
}

/// 仅投影消费的标量计数，丢弃所有未知扩展键与嵌套正文。
#[derive(Default, Clone, Copy)]
struct ClaudeUsageFields {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
}

impl ClaudeUsageFields {
    fn project(usage: &Value) -> Option<Self> {
        let obj = usage.as_object()?;
        let fields = Self {
            input_tokens: obj.get("input_tokens").and_then(Value::as_u64),
            output_tokens: obj.get("output_tokens").and_then(Value::as_u64),
            cache_read_input_tokens: obj.get("cache_read_input_tokens").and_then(Value::as_u64),
            cache_creation_input_tokens: obj
                .get("cache_creation_input_tokens")
                .and_then(Value::as_u64),
        };
        (fields.input_tokens.is_some()
            || fields.output_tokens.is_some()
            || fields.cache_read_input_tokens.is_some()
            || fields.cache_creation_input_tokens.is_some())
        .then_some(fields)
    }

    fn to_json(self) -> Value {
        let mut map = serde_json::Map::new();
        if let Some(v) = self.input_tokens {
            map.insert("input_tokens".to_string(), Value::from(v));
        }
        if let Some(v) = self.output_tokens {
            map.insert("output_tokens".to_string(), Value::from(v));
        }
        if let Some(v) = self.cache_read_input_tokens {
            map.insert("cache_read_input_tokens".to_string(), Value::from(v));
        }
        if let Some(v) = self.cache_creation_input_tokens {
            map.insert("cache_creation_input_tokens".to_string(), Value::from(v));
        }
        Value::Object(map)
    }
}

#[derive(Default)]
struct ClaudeStartAccum {
    id: Option<String>,
    model: Option<String>,
    usage: Option<ClaudeUsageFields>,
}

#[derive(Default)]
struct ClaudeStreamAccum {
    start: Option<ClaudeStartAccum>,
    delta: Option<ClaudeUsageFields>,
    delta_input_from_delta: bool,
}

impl ClaudeStreamAccum {
    fn ingest_start(&mut self, obj: &serde_json::Map<String, Value>) {
        let msg = obj.get("message").and_then(Value::as_object);
        let id = msg.and_then(|m| non_empty_str_field(m, "id"));
        let model = msg.and_then(|m| non_empty_str_field(m, "model"));
        let usage = msg
            .and_then(|m| m.get("usage"))
            .and_then(ClaudeUsageFields::project);
        self.start = Some(ClaudeStartAccum { id, model, usage });
    }

    fn ingest_delta(&mut self, obj: &serde_json::Map<String, Value>) {
        let Some(incoming) = obj.get("usage").and_then(ClaudeUsageFields::project) else {
            return;
        };
        let target = self.delta.get_or_insert_default();
        if let Some(output) = incoming.output_tokens {
            if output > 0 || target.output_tokens.is_none() {
                target.output_tokens = Some(output);
            }
        }
        if let Some(input) = incoming.input_tokens {
            let start_input = self
                .start
                .as_ref()
                .and_then(|s| s.usage)
                .and_then(|u| u.input_tokens)
                .unwrap_or(0);
            let current_input = target.input_tokens.unwrap_or(start_input);
            let should_use_delta_input = input > 0
                && (current_input == 0
                    || input < current_input
                    || (self.delta_input_from_delta && input <= current_input));
            if should_use_delta_input {
                target.input_tokens = Some(input);
                self.delta_input_from_delta = true;
                if let Some(cr) = incoming.cache_read_input_tokens {
                    target.cache_read_input_tokens = Some(cr);
                }
                if let Some(cc) = incoming.cache_creation_input_tokens {
                    target.cache_creation_input_tokens = Some(cc);
                }
            } else if target.input_tokens.is_none() {
                target.input_tokens = Some(input);
            }
        }
        if let Some(cr) = incoming.cache_read_input_tokens {
            if cr > 0 || target.cache_read_input_tokens.is_none() {
                target.cache_read_input_tokens = Some(cr);
            }
        }
        if let Some(cc) = incoming.cache_creation_input_tokens {
            if cc > 0 || target.cache_creation_input_tokens.is_none() {
                target.cache_creation_input_tokens = Some(cc);
            }
        }
    }

    fn push_events(self, out: &mut Vec<Value>) {
        if let Some(start) = self.start {
            let mut msg_out = serde_json::Map::new();
            if let Some(id) = start.id {
                msg_out.insert("id".to_string(), Value::String(id));
            }
            if let Some(model) = start.model {
                msg_out.insert("model".to_string(), Value::String(model));
            }
            if let Some(usage) = start.usage {
                msg_out.insert("usage".to_string(), usage.to_json());
            }
            let mut ev = serde_json::Map::new();
            ev.insert(
                "type".to_string(),
                Value::String("message_start".to_string()),
            );
            if !msg_out.is_empty() {
                ev.insert("message".to_string(), Value::Object(msg_out));
            }
            out.push(Value::Object(ev));
        }
        if let Some(delta) = self.delta {
            let mut ev = serde_json::Map::new();
            ev.insert(
                "type".to_string(),
                Value::String("message_delta".to_string()),
            );
            ev.insert("usage".to_string(), delta.to_json());
            out.push(Value::Object(ev));
        }
    }
}

/// OpenAI Chat Completions / Codex Responses / Images 的 O(1) 类型化用量累加器。
#[derive(Default, Clone, Copy)]
struct OpenAiUsageFields {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_creation_tokens: Option<u64>,
}

impl OpenAiUsageFields {
    fn fold_from(&mut self, usage_val: &Value) -> bool {
        let Some(obj) = usage_val.as_object() else {
            return false;
        };
        if obj.is_empty() {
            return false;
        }
        let mut matched = false;
        let mut fold = |slot: &mut Option<u64>, incoming: Option<u64>| {
            if let Some(v) = incoming {
                if v > 0 || slot.is_none() {
                    *slot = Some(v);
                }
                matched = true;
            }
        };
        fold(
            &mut self.prompt_tokens,
            obj.get("prompt_tokens").and_then(Value::as_u64),
        );
        fold(
            &mut self.completion_tokens,
            obj.get("completion_tokens").and_then(Value::as_u64),
        );
        fold(
            &mut self.input_tokens,
            obj.get("input_tokens").and_then(Value::as_u64),
        );
        fold(
            &mut self.output_tokens,
            obj.get("output_tokens").and_then(Value::as_u64),
        );
        fold(
            &mut self.cache_read_tokens,
            openai_cache_read_tokens(usage_val).map(u64::from),
        );
        fold(
            &mut self.cache_creation_tokens,
            openai_cache_write_tokens(usage_val).map(u64::from),
        );
        matched
    }

    fn is_empty(&self) -> bool {
        self.prompt_tokens.is_none()
            && self.completion_tokens.is_none()
            && self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.cache_read_tokens.is_none()
            && self.cache_creation_tokens.is_none()
    }

    fn to_json(self) -> Value {
        let mut map = serde_json::Map::new();
        if let Some(v) = self.prompt_tokens {
            map.insert("prompt_tokens".to_string(), Value::from(v));
        }
        if let Some(v) = self.completion_tokens {
            map.insert("completion_tokens".to_string(), Value::from(v));
        }
        if let Some(v) = self.input_tokens {
            map.insert("input_tokens".to_string(), Value::from(v));
        }
        if let Some(v) = self.output_tokens {
            map.insert("output_tokens".to_string(), Value::from(v));
        }
        if let Some(v) = self.cache_read_tokens {
            map.insert("cache_read_input_tokens".to_string(), Value::from(v));
        }
        if let Some(v) = self.cache_creation_tokens {
            map.insert("cache_creation_input_tokens".to_string(), Value::from(v));
        }
        Value::Object(map)
    }
}

#[derive(Default)]
struct OpenAiStreamAccum {
    id: Option<String>,
    model: Option<String>,
    usage: OpenAiUsageFields,
    has_usage: bool,
}

impl OpenAiStreamAccum {
    fn fold(&mut self, obj: &serde_json::Map<String, Value>, usage_val: &Value) {
        if self.usage.fold_from(usage_val) {
            self.has_usage = true;
            if let Some(id) = non_empty_str_field(obj, "id") {
                self.id = Some(id);
            }
            if let Some(model) = non_empty_str_field(obj, "model") {
                self.model = Some(model);
            }
        }
    }

    fn into_event(self, meta: &StreamMeta) -> Option<Value> {
        if !self.has_usage || self.usage.is_empty() {
            return None;
        }
        let mut out = serde_json::Map::new();
        if let Some(id) = self.id.or_else(|| meta.id.clone()) {
            out.insert("id".to_string(), Value::String(id));
        }
        if let Some(model) = self.model.or_else(|| meta.model.clone()) {
            out.insert("model".to_string(), Value::String(model));
        }
        out.insert("usage".to_string(), self.usage.to_json());
        Some(Value::Object(out))
    }
}

#[derive(Default)]
struct ResponsesCompletedAccum {
    id: Option<String>,
    model: Option<String>,
    usage: OpenAiUsageFields,
}

impl ResponsesCompletedAccum {
    fn merge_from(&mut self, obj: &serde_json::Map<String, Value>) {
        if let Some(resp) = obj.get("response").and_then(Value::as_object) {
            if let Some(id) = non_empty_str_field(resp, "id") {
                self.id = Some(id);
            }
            if let Some(model) = non_empty_str_field(resp, "model") {
                self.model = Some(model);
            }
            if let Some(usage_val) = resp.get("usage") {
                self.usage.fold_from(usage_val);
            }
        }
    }

    fn into_event(self) -> Value {
        let mut resp_out = serde_json::Map::new();
        if let Some(id) = self.id {
            resp_out.insert("id".to_string(), Value::String(id));
        }
        if let Some(model) = self.model {
            resp_out.insert("model".to_string(), Value::String(model));
        }
        if !self.usage.is_empty() {
            resp_out.insert("usage".to_string(), self.usage.to_json());
        }
        let mut ev = serde_json::Map::new();
        ev.insert(
            "type".to_string(),
            Value::String("response.completed".to_string()),
        );
        if !resp_out.is_empty() {
            ev.insert("response".to_string(), Value::Object(resp_out));
        }
        Value::Object(ev)
    }
}

/// 按协议分槽的 O(1) 有界无损流式用量聚合器。
///
/// 不再维护定长 FIFO 事件队列（避免超过 16 帧后淘汰早期 prompt/cache 证据），
/// 且所有协议仅投影实际消费的标量计费与归因字段，彻底免疫未知扩展键导致的内存增长。
#[derive(Default)]
struct CollectedUsageEvents {
    meta: StreamMeta,
    gemini_usage: Option<Value>,
    claude: ClaudeStreamAccum,
    responses_completed: Option<ResponsesCompletedAccum>,
    openai: OpenAiStreamAccum,
}

impl CollectedUsageEvents {
    /// 剥离正文内容并按协议无损折叠计费与元数据字段，返回当前已捕获的元数据位掩码。
    fn ingest(&mut self, event: Value) -> u8 {
        let Some(obj) = event.as_object() else {
            return self.meta.flags();
        };
        let meta_flags = self.meta.capture(obj);

        // 1. Gemini: 每块均带 usageMetadata，直接按 5 个类型化字段就地合并并丢弃正文与扩展键
        if let Some(usage_meta) = obj.get("usageMetadata") {
            merge_gemini_usage_metadata(&mut self.gemini_usage, usage_meta);
            return meta_flags;
        }

        // 2. 按协议事件类型紧凑投影并折叠
        if let Some(event_type) = obj.get("type").and_then(Value::as_str) {
            match event_type {
                "message_start" => {
                    self.claude.ingest_start(obj);
                    return meta_flags;
                }
                "message_delta" => {
                    self.claude.ingest_delta(obj);
                    return meta_flags;
                }
                "response.completed" => {
                    self.responses_completed
                        .get_or_insert_default()
                        .merge_from(obj);
                    return meta_flags;
                }
                _ => {}
            }
        }

        // 3. OpenAI Chat Completions / Images 顶层 usage：跳过 usage: null 与空 usage: {}，
        //    按字段折叠到 O(1) 累加器，确保任意长度流均不会丢失早期 prompt/cache 证据。
        if let Some(usage_val) = obj.get("usage") {
            self.openai.fold(obj, usage_val);
        }

        meta_flags
    }

    fn take_events(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        let meta = std::mem::take(&mut self.meta);
        let claude = std::mem::take(&mut self.claude);
        claude.push_events(&mut out);

        if let Some(completed) = self.responses_completed.take() {
            out.push(completed.into_event());
        }

        let openai = std::mem::take(&mut self.openai);
        if let Some(openai_event) = openai.into_event(&meta) {
            out.push(openai_event);
        }

        if let Some(gemini_usage) = self.gemini_usage.take() {
            let mut gemini_event = serde_json::Map::new();
            if let Some(response_id) = meta.response_id.clone() {
                gemini_event.insert("responseId".to_string(), Value::String(response_id));
            }
            if let Some(model_version) = meta.model_version.clone() {
                gemini_event.insert("modelVersion".to_string(), Value::String(model_version));
            }
            gemini_event.insert("usageMetadata".to_string(), gemini_usage);
            out.push(Value::Object(gemini_event));
        }

        if out.is_empty() {
            if let Some(fallback_meta) = meta.into_fallback_object() {
                out.push(fallback_meta);
            }
        }

        out
    }
}

/// SSE 使用量收集器
#[derive(Clone)]
pub struct SseUsageCollector {
    inner: Arc<SseUsageCollectorInner>,
}

struct SseUsageCollectorInner {
    collected: Mutex<CollectedUsageEvents>,
    /// 位掩码：bit 0 = 已捕获 `id`，bit 1 = 已捕获 `model`；两者独立捕获，避免单字段锁死后续元数据。
    meta_flags: AtomicU8,
    first_output_time: OnceLock<std::time::Instant>,
    start_time: std::time::Instant,
    on_complete: UsageCallbackWithTiming,
    should_collect: Option<StreamUsageEventFilter>,
    finished: AtomicBool,
}

impl SseUsageCollector {
    /// 创建使用量收集器；`should_collect` 用来在 hot path 跳过与 usage 无关的事件。
    pub fn new(
        start_time: std::time::Instant,
        should_collect: Option<StreamUsageEventFilter>,
        callback: impl Fn(Vec<Value>, Option<u64>) + Send + Sync + 'static,
    ) -> Self {
        let on_complete: UsageCallbackWithTiming = Arc::new(callback);
        Self {
            inner: Arc::new(SseUsageCollectorInner {
                collected: Mutex::new(CollectedUsageEvents::default()),
                meta_flags: AtomicU8::new(0),
                first_output_time: OnceLock::new(),
                start_time,
                on_complete,
                should_collect,
                finished: AtomicBool::new(false),
            }),
        }
    }

    pub fn should_collect(&self, data: &str) -> bool {
        let passed = self
            .inner
            .should_collect
            .map(|filter| filter(data))
            .unwrap_or(true);
        if !passed {
            return false;
        }
        // 热路径剪枝：OpenAI 兼容流几乎每个内容增量块都带 `"usage": null`。
        // 独立追踪 `id` 与 `model` 捕获状态：仅当本帧不再提供任何尚未捕获的元数据字段时，
        // 才跳过只含 null usage 的分块，避免在每个 delta 上做 JSON 反序列化。
        let is_null_usage_only = !data.contains("\"response.completed\"")
            && !data.contains("\"message_start\"")
            && !data.contains("\"message_delta\"")
            && !data.contains("\"usageMetadata\"")
            && (data.contains("\"usage\":null") || data.contains("\"usage\": null"))
            && !data.contains("\"usage\":{")
            && !data.contains("\"usage\": {");
        if is_null_usage_only {
            let flags = self.inner.meta_flags.load(Ordering::Relaxed);
            let need_id = (flags & META_FLAG_ID) == 0 && data.contains("\"id\"");
            let need_model = (flags & META_FLAG_MODEL) == 0 && data.contains("\"model\"");
            if !need_id && !need_model {
                return false;
            }
        }
        true
    }

    /// 观察一行 SSE data，记下首个输出事件的时间（`first_token_ms`）。
    ///
    /// 必须对每一行 data 调用，不能只看 usage 过滤器收下的事件：过滤器只挑带
    /// usage 的事件，上游的开头事件不带 usage 时，首个被收下的就是结尾的
    /// completed，生成时长被压到几毫秒，TPS 随之虚高。
    pub fn observe_data(&self, event_name: Option<&str>, data: &str) {
        if self.inner.first_output_time.get().is_some() {
            return;
        }
        if sse_data_starts_output(event_name, data) {
            let _ = self.inner.first_output_time.set(std::time::Instant::now());
        }
    }

    /// 推送 SSE 事件（内部自动剥离正文并保持 O(1) 有界内存）
    pub async fn push(&self, event: Value) {
        let mut collected = self.inner.collected.lock().await;
        let flags = collected.ingest(event);
        self.inner.meta_flags.fetch_or(flags, Ordering::Relaxed);
    }

    /// 完成收集并触发回调
    pub async fn finish(&self) {
        if self.inner.finished.swap(true, Ordering::SeqCst) {
            return;
        }

        let events = {
            let mut guard = self.inner.collected.lock().await;
            guard.take_events()
        };

        let first_token_ms = self
            .inner
            .first_output_time
            .get()
            .map(|t| (*t - self.inner.start_time).as_millis() as u64);

        (self.inner.on_complete)(events, first_token_ms);
    }
}

/// 判断一行 SSE data 是否标志着模型开始输出（口径同 Sub2API 的 semantic TTFT）：
/// 跳过只宣告响应开始或保活的元数据事件，其余非空事件都算。Chat Completions /
/// Gemini 的分块没有事件类型，一律算。
fn sse_data_starts_output(event_name: Option<&str>, data: &str) -> bool {
    let data = data.trim();
    if data.is_empty() || data == "[DONE]" {
        return false;
    }
    let event_type = match event_name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => name.to_string(),
        None => serde_json::from_str::<Value>(data)
            .ok()
            .and_then(|value| value.get("type")?.as_str().map(str::to_string))
            .unwrap_or_default(),
    };
    !matches!(
        event_type.as_str(),
        "response.created" | "response.in_progress" | "ping" | "keepalive"
    )
}

struct SseUsageFinishGuard {
    collector: Option<SseUsageCollector>,
}

impl SseUsageFinishGuard {
    fn new(collector: SseUsageCollector) -> Self {
        Self {
            collector: Some(collector),
        }
    }

    fn disarm(&mut self) {
        self.collector = None;
    }
}

impl Drop for SseUsageFinishGuard {
    fn drop(&mut self) {
        if let Some(collector) = self.collector.take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    collector.finish().await;
                });
            } else {
                log::warn!("SSE 用量收尾保护触发时 Tokio runtime 不可用，跳过异步 finish");
            }
        }
    }
}

// ============================================================================
// 内部辅助函数
// ============================================================================

/// 创建使用量收集器
pub(crate) async fn create_usage_collector(
    ctx: &RequestContext,
    state: &ProxyState,
    status_code: u16,
    parser_config: &UsageParserConfig,
) -> Option<SseUsageCollector> {
    if !usage_logging_enabled(state).await {
        return None;
    }

    let state = state.clone();
    let provider_id = ctx.provider.id.clone();
    let request_model = ctx.request_model.clone();
    // 流式事件缺失模型名时的归因兜底：映射后的出站模型（路由接管真值）优先，
    // 其次才是客户端请求别名
    let fallback_model = ctx
        .outbound_model
        .clone()
        .unwrap_or_else(|| ctx.request_model.clone());
    // 用 ctx 的 app_type 而不是 parser_config 的：Claude Desktop 流式透传复用
    // CLAUDE_PARSER_CONFIG（app_type_str="claude"），按 parser_config 记账会把
    // claude-desktop 的行错记到 claude 名下，导致供应商计价覆盖解析不到。
    let app_type_str = ctx.app_type_str;
    let tag = ctx.tag;
    let start_time = ctx.start_time;
    let stream_parser = parser_config.stream_parser;
    let model_extractor = parser_config.model_extractor;
    let session_id = ctx.session_id.clone();

    Some(SseUsageCollector::new(
        start_time,
        parser_config.stream_event_filter,
        move |events, first_token_ms| {
            if let Some(usage) = stream_parser(&events) {
                let model = model_extractor(&events, &fallback_model);
                let latency_ms = start_time.elapsed().as_millis() as u64;

                let state = state.clone();
                let provider_id = provider_id.clone();
                let session_id = session_id.clone();
                let request_model = request_model.clone();
                let outbound_model = fallback_model.clone();

                tokio::spawn(async move {
                    log_usage_internal(
                        &state,
                        &provider_id,
                        app_type_str,
                        &model,
                        &request_model,
                        &outbound_model,
                        usage,
                        latency_ms,
                        first_token_ms,
                        true, // is_streaming
                        status_code,
                        Some(session_id),
                    )
                    .await;
                });
            } else {
                let model = model_extractor(&events, &fallback_model);
                let latency_ms = start_time.elapsed().as_millis() as u64;
                let state = state.clone();
                let provider_id = provider_id.clone();
                let session_id = session_id.clone();
                let request_model = request_model.clone();
                let outbound_model = fallback_model.clone();

                tokio::spawn(async move {
                    log_usage_internal(
                        &state,
                        &provider_id,
                        app_type_str,
                        &model,
                        &request_model,
                        &outbound_model,
                        TokenUsage::default(),
                        latency_ms,
                        first_token_ms,
                        true, // is_streaming
                        status_code,
                        Some(session_id),
                    )
                    .await;
                });
                log::debug!("[{tag}] 流式响应缺少 usage 统计，跳过消费记录");
            }
        },
    ))
}

/// 异步记录使用量
async fn spawn_log_usage(
    state: &ProxyState,
    ctx: &RequestContext,
    usage: TokenUsage,
    model: &str,
    request_model: &str,
    status_code: u16,
    is_streaming: bool,
) {
    // Check enable_logging before spawning the log task (async read, guard dropped before I/O)
    if !usage_logging_enabled(state).await {
        return;
    }

    let state = state.clone();
    let provider_id = ctx.provider.id.clone();
    let app_type_str = ctx.app_type_str.to_string();
    let model = model.to_string();
    let request_model = request_model.to_string();
    // 「按请求计价」模式的锚点：映射后的出站模型，无映射时等于 request_model
    let outbound_model = ctx
        .outbound_model
        .clone()
        .unwrap_or_else(|| ctx.request_model.clone());
    let latency_ms = ctx.latency_ms();
    let session_id = ctx.session_id.clone();

    tokio::spawn(async move {
        log_usage_internal(
            &state,
            &provider_id,
            &app_type_str,
            &model,
            &request_model,
            &outbound_model,
            usage,
            latency_ms,
            None,
            is_streaming,
            status_code,
            Some(session_id),
        )
        .await;
    });
}

/// 异步读取当前代理的 `enable_logging` 权威配置，并在返回前立即释放读锁，
/// 避免配置写锁竞争时 `try_read().unwrap_or(true)` 发生 fail-open 越权写库。
pub(crate) async fn usage_logging_enabled(state: &ProxyState) -> bool {
    state.config.read().await.enable_logging
}

/// 内部使用量记录函数
///
/// `outbound_model` 是「按请求计价」模式的锚点：实际发往上游的模型
/// （路由接管映射后的真值，无映射时等于 request_model）。该模式的语义是
/// 「按代理发出的请求计价、不信任上游回显」，接管场景下发出的请求模型是
/// 映射后的 Y 而非客户端别名 X，按 X 计价会用错定价表行。
#[allow(clippy::too_many_arguments)]
async fn log_usage_internal(
    state: &ProxyState,
    provider_id: &str,
    app_type: &str,
    model: &str,
    request_model: &str,
    outbound_model: &str,
    usage: TokenUsage,
    latency_ms: u64,
    first_token_ms: Option<u64>,
    is_streaming: bool,
    status_code: u16,
    session_id: Option<String>,
) {
    use super::usage::logger::UsageLogger;

    if !usage_logging_enabled(state).await {
        return;
    }

    let dedup_scope = super::usage::parser::dedup_scope_for_app(app_type, provider_id);
    let request_id = usage.dedup_request_id(dedup_scope);

    log::debug!("[{app_type}] 记录请求日志: provider={provider_id}, streaming={is_streaming}, status={status_code}, latency_ms={latency_ms}, first_token_ms={first_token_ms:?}, input={}, output={}, cache_read={}, cache_creation={}", usage.input_tokens, usage.output_tokens, usage.cache_read_tokens, usage.cache_creation_tokens);

    // #7818：使用量写入要拿 Database 的单把 std::sync::Mutex<Connection> 并做
    // 磁盘 IO，同步执行会卡住 tokio worker，移到阻塞线程池执行。计费模式
    // 读取走同一把锁，一并移入。
    let db = state.db.clone();
    let provider_id = provider_id.to_string();
    let app_type = app_type.to_string();
    let model = model.to_string();
    let request_model = request_model.to_string();
    let outbound_model = outbound_model.to_string();
    let write = tokio::task::spawn_blocking(move || {
        let logger = UsageLogger::new(&db);
        // 计费模式读取的 DAO 是伪 async（无真实挂起点、直接取阻塞锁），
        // 在阻塞线程上 block_on 不会停转运行时
        let pricing_model_source = tokio::runtime::Handle::current()
            .block_on(logger.resolve_pricing_model_source(&app_type));
        let pricing_model = if pricing_model_source == PRICING_SOURCE_REQUEST {
            outbound_model
        } else {
            model.clone()
        };
        logger.log_with_calculation(
            request_id,
            provider_id,
            app_type,
            model,
            request_model,
            pricing_model,
            usage,
            latency_ms,
            first_token_ms,
            status_code,
            session_id,
            None, // provider_type
            is_streaming,
        )
    });
    if write
        .await
        .unwrap_or_else(|e| {
            Err(crate::error::AppError::Database(format!(
                "usage 记录任务失败: {e}"
            )))
        })
        .is_err()
    {
        log::warn!("[USG-001] 记录使用量失败: usage write failed");
    }
}

/// 解析单个 SSE 事件块（按规范以 `\n` 拼接多行 `data:`），更新首字时间并向收集器送入 usage 事件。
async fn inspect_sse_event_block(
    tag: &str,
    event_text: &str,
    collector: &Option<SseUsageCollector>,
) {
    if event_text.trim().is_empty() {
        return;
    }
    let event_name = event_text
        .lines()
        .find_map(|line| strip_sse_field(line, "event"));
    let mut data_lines: Vec<&str> = Vec::new();
    for line in event_text.lines() {
        if let Some(data) = strip_sse_field(line, "data") {
            data_lines.push(data);
        }
    }
    if data_lines.is_empty() {
        return;
    }
    let joined;
    let data: &str = if data_lines.len() == 1 {
        data_lines[0]
    } else {
        joined = data_lines.join("\n");
        &joined
    };

    if let Some(c) = collector {
        c.observe_data(event_name, data);
    }
    if data.trim() != "[DONE]" {
        let collected = match collector {
            Some(c) if c.should_collect(data) => match serde_json::from_str::<Value>(data) {
                Ok(json_value) => {
                    c.push(json_value).await;
                    true
                }
                Err(_) => false,
            },
            _ => false,
        };
        log::trace!(
            "[{tag}] <<< SSE data: bytes={}, usage_collected={collected} (content omitted)",
            data.len()
        );
    } else {
        log::debug!("[{tag}] <<< SSE: [DONE]");
    }
}

/// 创建带日志记录和超时控制的透传流
pub fn create_logged_passthrough_stream(
    stream: impl Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
    tag: &'static str,
    usage_collector: Option<SseUsageCollector>,
    timeout_config: StreamingTimeoutConfig,
    connection_guard: Option<ActiveConnectionGuard>,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send {
    async_stream::stream! {
        let _conn_guard = connection_guard;
        let mut buffer = SseBuffer::default();
        let mut collector = usage_collector;
        let mut finish_guard = collector.clone().map(SseUsageFinishGuard::new);
        let inspect_sse_events =
            collector.is_some() || log::log_enabled!(log::Level::Debug);
        let mut is_first_chunk = true;

        // 超时配置
        let first_byte_timeout = if timeout_config.first_byte_timeout > 0 {
            Some(Duration::from_secs(timeout_config.first_byte_timeout))
        } else {
            None
        };
        let idle_timeout = if timeout_config.idle_timeout > 0 {
            Some(Duration::from_secs(timeout_config.idle_timeout))
        } else {
            None
        };

        tokio::pin!(stream);

        'upstream: loop {
            // 选择超时时间：首字节超时或静默期超时
            let timeout_duration = if is_first_chunk {
                first_byte_timeout
            } else {
                idle_timeout
            };

            let chunk_result = match timeout_duration {
                Some(duration) => {
                    match tokio::time::timeout(duration, stream.next()).await {
                        Ok(Some(chunk)) => Some(chunk),
                        Ok(None) => None, // 流结束
                        Err(_) => {
                            // 超时
                            let timeout_type = if is_first_chunk { "首字节" } else { "静默期" };
                            log::error!("[{tag}] 流式响应{}超时 ({}秒)", timeout_type, duration.as_secs());
                            yield Err(std::io::Error::other(format!("流式响应{timeout_type}超时")));
                            break;
                        }
                    }
                }
                None => stream.next().await, // 无超时限制
            };

            match chunk_result {
                Some(Ok(bytes)) => {
                    if is_first_chunk {
                        log::debug!(
                            "[{tag}] 已接收上游流式首包: bytes={}",
                            bytes.len()
                        );
                    }
                    is_first_chunk = false;
                    if inspect_sse_events {
                        // 尝试解析并记录完整的 SSE 事件
                        for block_result in buffer.blocks(&bytes) {
                            let event_text = match block_result {
                                Ok(block) => block,
                                Err(error) => {
                                    yield Err(error);
                                    break 'upstream;
                                }
                            };
                            inspect_sse_event_block(tag, &event_text, &collector).await;
                        }
                    }

                    yield Ok(bytes);
                }
                Some(Err(e)) => {
                    log::error!("[{tag}] 流错误: upstream stream failed");
                    yield Err(std::io::Error::other(e.to_string()));
                    break;
                }
                None => {
                    // 流正常结束：刷新尾部残留帧，防止剥离末尾 \n\n 的代理网关丢失最后一个计费事件。
                    if inspect_sse_events {
                        let tail = buffer.take_tail();
                        if !tail.trim().is_empty() {
                            inspect_sse_event_block(tag, &tail, &collector).await;
                        }
                    }
                    break;
                }
            }
        }

        if let Some(c) = collector.take() {
            c.finish().await;
        }
        if let Some(guard) = &mut finish_guard {
            guard.disarm();
        }
    }
}

fn is_safe_diagnostic_header(name: &str) -> bool {
    matches!(
        name,
        "content-type"
            | "content-encoding"
            | "content-length"
            | "retry-after"
            | "cf-ray"
            | "x-request-id"
            | "request-id"
            | "x-correlation-id"
    ) || name.starts_with("x-ratelimit-")
        || name.starts_with("ratelimit-")
}

fn bounded_header_value(value: &axum::http::HeaderValue) -> Option<String> {
    let value = value.to_str().ok()?;
    let mut bounded = value.chars().take(160).collect::<String>();
    if value.chars().count() > 160 {
        bounded.push('…');
    }
    Some(bounded)
}

fn format_headers(headers: &HeaderMap) -> String {
    let mut entries = headers
        .keys()
        .map(|key| {
            let name = key.as_str();
            if !is_safe_diagnostic_header(name) {
                return name.to_string();
            }

            let values = headers
                .get_all(key)
                .iter()
                .filter_map(bounded_header_value)
                .collect::<Vec<_>>();
            if values.is_empty() {
                name.to_string()
            } else {
                format!("{name}={}", values.join("|"))
            }
        })
        .collect::<Vec<_>>();
    entries.sort();
    format!("[{}]", entries.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::error::AppError;
    use crate::provider::ProviderMeta;
    use rust_decimal::Decimal;
    use std::str::FromStr;
    use std::sync::Arc;

    #[test]
    fn sse_data_starts_output_skips_metadata_events() {
        assert!(!sse_data_starts_output(
            Some("response.created"),
            r#"{"type":"response.created"}"#
        ));
        assert!(!sse_data_starts_output(
            None,
            r#"{"type":"response.in_progress","response":{}}"#
        ));
        assert!(!sse_data_starts_output(Some("ping"), r#"{"type":"ping"}"#));
        assert!(!sse_data_starts_output(None, "[DONE]"));
        assert!(!sse_data_starts_output(None, "  "));

        assert!(sse_data_starts_output(
            Some("response.output_text.delta"),
            r#"{"type":"response.output_text.delta","delta":"hi"}"#
        ));
        assert!(sse_data_starts_output(
            Some("message_start"),
            r#"{"type":"message_start"}"#
        ));
        // Chat Completions / Gemini 分块没有事件类型
        assert!(sse_data_starts_output(
            None,
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#
        ));
    }

    /// 回归：上游 response.created 不带 usage 时，首个被 usage 过滤器收下的是
    /// 结尾的 completed；首 token 时间必须仍落在首个输出事件上。
    #[tokio::test]
    async fn first_token_ms_tracks_first_output_not_first_usage_event() {
        let start = std::time::Instant::now();
        let recorded = Arc::new(std::sync::Mutex::new(None));
        let recorded_in_cb = recorded.clone();
        let collector = SseUsageCollector::new(
            start,
            Some(super::super::handler_config::codex_stream_usage_event_filter),
            move |events, first_token_ms| {
                *recorded_in_cb.lock().unwrap() = Some((
                    events.len(),
                    first_token_ms,
                    start.elapsed().as_millis() as u64,
                ));
            },
        );

        let upstream = async_stream::stream! {
            yield Ok::<_, std::io::Error>(Bytes::from(
                "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{}}\n\n",
            ));
            tokio::time::sleep(Duration::from_millis(60)).await;
            yield Ok(Bytes::from(
                "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n",
            ));
            tokio::time::sleep(Duration::from_millis(60)).await;
            yield Ok(Bytes::from(
                "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}}\n\n",
            ));
        };
        let stream = create_logged_passthrough_stream(
            upstream,
            "test",
            Some(collector),
            StreamingTimeoutConfig {
                first_byte_timeout: 0,
                idle_timeout: 0,
            },
            None,
        );
        futures::pin_mut!(stream);
        while stream.next().await.is_some() {}

        let (collected, first_token_ms, latency_ms) =
            recorded.lock().unwrap().expect("collector finished");
        assert_eq!(collected, 1, "only the completed event carries usage");
        let first_token_ms = first_token_ms.expect("first output recorded");
        assert!(first_token_ms >= 50, "first_token_ms={first_token_ms}");
        assert!(
            latency_ms >= first_token_ms + 50,
            "first_token_ms={first_token_ms}, latency_ms={latency_ms}"
        );
    }

    #[test]
    fn format_headers_keeps_only_allowlisted_diagnostic_values() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer super-secret".parse().unwrap());
        headers.insert("set-cookie", "session=cookie-secret".parse().unwrap());
        headers.insert("retry-after", "30".parse().unwrap());
        headers.insert("x-ratelimit-remaining", "2".parse().unwrap());
        headers.insert("cf-ray", "abc123-SJC".parse().unwrap());

        let formatted = format_headers(&headers);
        assert!(formatted.contains("authorization"), "{formatted}");
        assert!(formatted.contains("set-cookie"), "{formatted}");
        assert!(formatted.contains("retry-after=30"), "{formatted}");
        assert!(formatted.contains("x-ratelimit-remaining=2"), "{formatted}");
        assert!(formatted.contains("cf-ray=abc123-SJC"), "{formatted}");
        assert!(!formatted.contains("super-secret"), "{formatted}");
        assert!(!formatted.contains("cookie-secret"), "{formatted}");
    }

    #[tokio::test]
    async fn read_decoded_body_rejects_compressed_bomb_without_full_expansion() {
        // 128 MiB+1 全零 payload 的 gzip 只有 ~130 KiB：原始读取上限拦不住它，
        // 只有解压侧的有界解码能拒绝。若解码退化为"先完整展开再比较"，
        // 展开后长度 > MAX_RESPONSE_BODY_BYTES 的 payload 会成功返回（测试失败）。
        let payload = vec![0u8; MAX_RESPONSE_BODY_BYTES + 1];
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, &payload).unwrap();
        let compressed = encoder.finish().unwrap();
        assert!(compressed.len() < MAX_RESPONSE_BODY_BYTES);

        let mut headers = HeaderMap::new();
        headers.insert("content-encoding", "gzip".parse().unwrap());
        let response =
            ProxyResponse::buffered(http::StatusCode::OK, headers, Bytes::from(compressed));

        let result = read_decoded_body(response, "test", Duration::ZERO).await;
        assert!(
            matches!(result, Err(ProxyError::ResponseBodyTooLarge(_))),
            "压缩炸弹应被拒绝而不是完整展开: {:?}",
            result.map(|(_, _, body)| body.len())
        );
    }

    fn response_with_content_type(
        status: http::StatusCode,
        content_type: Option<&'static str>,
    ) -> ProxyResponse {
        let mut headers = HeaderMap::new();
        if let Some(content_type) = content_type {
            headers.insert("content-type", content_type.parse().unwrap());
        }
        ProxyResponse::buffered(status, headers, Bytes::new())
    }

    #[test]
    fn stream_request_without_content_type_is_treated_as_sse() {
        // chatgpt.com 的 Codex Responses 回包不带 Content-Type。
        let response = response_with_content_type(http::StatusCode::OK, None);
        assert!(is_sse_response(&response, true));
        assert!(!is_sse_response(&response, false));
    }

    #[test]
    fn declared_content_type_wins_over_stream_flag() {
        let sse = response_with_content_type(
            http::StatusCode::OK,
            Some("text/event-stream;charset=utf-8"),
        );
        assert!(is_sse_response(&sse, false));

        // 网关忽略 stream: true 时回的 JSON（无论标成什么）仍按整包解析用量。
        for content_type in ["application/json", "text/plain"] {
            let response = response_with_content_type(http::StatusCode::OK, Some(content_type));
            assert!(!is_sse_response(&response, true), "{content_type}");
        }
    }

    #[test]
    fn stream_request_error_without_content_type_stays_buffered() {
        let response = response_with_content_type(http::StatusCode::BAD_REQUEST, None);
        assert!(!is_sse_response(&response, true));
    }

    #[test]
    fn test_strip_sse_field_accepts_optional_space() {
        assert_eq!(
            super::strip_sse_field("data: {\"ok\":true}", "data"),
            Some("{\"ok\":true}")
        );
        assert_eq!(
            super::strip_sse_field("data:{\"ok\":true}", "data"),
            Some("{\"ok\":true}")
        );
        assert_eq!(
            super::strip_sse_field("event: message_start", "event"),
            Some("message_start")
        );
        assert_eq!(
            super::strip_sse_field("event:message_start", "event"),
            Some("message_start")
        );
        assert_eq!(super::strip_sse_field("id:1", "data"), None);
    }

    #[test]
    fn test_strip_hop_by_hop_response_headers_removes_standard_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::CONNECTION,
            axum::http::HeaderValue::from_static("keep-alive"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("keep-alive"),
            axum::http::HeaderValue::from_static("timeout=5"),
        );
        headers.insert(
            axum::http::header::TRANSFER_ENCODING,
            axum::http::HeaderValue::from_static("chunked"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("proxy-connection"),
            axum::http::HeaderValue::from_static("keep-alive"),
        );
        headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
        headers.insert(
            axum::http::header::CONTENT_LENGTH,
            axum::http::HeaderValue::from_static("12"),
        );

        strip_hop_by_hop_response_headers(&mut headers);

        assert!(!headers.contains_key(axum::http::header::CONNECTION));
        assert!(!headers.contains_key("keep-alive"));
        assert!(!headers.contains_key(axum::http::header::TRANSFER_ENCODING));
        assert!(!headers.contains_key("proxy-connection"));
        assert_eq!(
            headers.get(axum::http::header::CONTENT_TYPE),
            Some(&axum::http::HeaderValue::from_static("application/json"))
        );
        assert_eq!(
            headers.get(axum::http::header::CONTENT_LENGTH),
            Some(&axum::http::HeaderValue::from_static("12"))
        );
    }

    #[test]
    fn test_strip_hop_by_hop_response_headers_removes_connection_listed_extensions() {
        let mut headers = HeaderMap::new();
        headers.append(
            axum::http::header::CONNECTION,
            axum::http::HeaderValue::from_static("x-trace-hop, x-debug-hop"),
        );
        headers.append(
            axum::http::header::CONNECTION,
            axum::http::HeaderValue::from_static("upgrade"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-trace-hop"),
            axum::http::HeaderValue::from_static("trace"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-debug-hop"),
            axum::http::HeaderValue::from_static("debug"),
        );
        headers.insert(
            axum::http::header::UPGRADE,
            axum::http::HeaderValue::from_static("websocket"),
        );
        headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/event-stream"),
        );

        strip_hop_by_hop_response_headers(&mut headers);

        assert!(!headers.contains_key(axum::http::header::CONNECTION));
        assert!(!headers.contains_key("x-trace-hop"));
        assert!(!headers.contains_key("x-debug-hop"));
        assert!(!headers.contains_key(axum::http::header::UPGRADE));
        assert_eq!(
            headers.get(axum::http::header::CONTENT_TYPE),
            Some(&axum::http::HeaderValue::from_static("text/event-stream"))
        );
    }

    fn build_state(db: Arc<Database>) -> ProxyState {
        ProxyState::for_test(db)
    }

    fn seed_pricing(db: &Database) -> Result<(), AppError> {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["resp-model", "Resp Model", "1.0", "0"],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["req-model", "Req Model", "2.0", "0"],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    fn insert_provider(
        db: &Database,
        id: &str,
        app_type: &str,
        meta: ProviderMeta,
    ) -> Result<(), AppError> {
        let meta_json =
            serde_json::to_string(&meta).map_err(|e| AppError::Database(e.to_string()))?;
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![id, app_type, "Test Provider", "{}", meta_json],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    #[tokio::test]
    async fn test_log_usage_ignores_legacy_multiplier_and_provider_overrides(
    ) -> Result<(), AppError> {
        let db = Arc::new(Database::memory()?);
        let app_type = "claude";

        db.set_pricing_model_source(app_type, "response").await?;
        seed_pricing(&db)?;
        {
            // 旧版写下的全局倍率仍留在列里，新版不再读取
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "UPDATE proxy_config SET default_cost_multiplier = '1.5' WHERE app_type = ?1",
                [app_type],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }

        // 旧版的供应商级覆盖仍在 meta 里（给旧设备往返保留），新版不再读取
        let meta = ProviderMeta {
            cost_multiplier: Some("2".to_string()),
            pricing_model_source: Some("request".to_string()),
            ..ProviderMeta::default()
        };
        insert_provider(&db, "provider-1", app_type, meta)?;

        let state = build_state(db.clone());
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            model: None,
            message_id: None,
            ..Default::default()
        };

        log_usage_internal(
            &state,
            "provider-1",
            app_type,
            "resp-model",
            "req-model",
            "req-model",
            usage,
            10,
            None,
            false,
            200,
            None,
        )
        .await;

        let conn = crate::database::lock_conn!(db.conn);
        let (total_cost, cost_multiplier): (String, String) = conn
            .query_row(
                "SELECT total_cost_usd, cost_multiplier
                 FROM proxy_request_logs WHERE provider_id = ?1",
                ["provider-1"],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        assert_eq!(Decimal::from_str(&cost_multiplier).unwrap(), Decimal::ONE);
        // 按全局的「返回模型」计价：resp-model $1/M，不乘倍率
        assert_eq!(
            Decimal::from_str(&total_cost).unwrap(),
            Decimal::from_str("1").unwrap()
        );
        Ok(())
    }

    #[tokio::test]
    async fn test_request_pricing_mode_anchors_to_outbound_model() -> Result<(), AppError> {
        let db = Arc::new(Database::memory()?);
        let app_type = "claude";

        db.set_pricing_model_source(app_type, "request").await?;
        seed_pricing(&db)?;
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('outbound-model', 'Outbound Model', '4.0', '0')",
                [],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }

        insert_provider(&db, "provider-3", app_type, ProviderMeta::default())?;

        let state = build_state(db.clone());
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            model: None,
            message_id: None,
            ..Default::default()
        };

        // 路由接管场景：客户端请求 req-model（$2/M），代理实际发出 outbound-model
        // （$4/M），上游回显 resp-model。「按请求计价」必须锚定实际发出的模型。
        log_usage_internal(
            &state,
            "provider-3",
            app_type,
            "resp-model",
            "req-model",
            "outbound-model",
            usage,
            10,
            None,
            false,
            200,
            None,
        )
        .await;

        let conn = crate::database::lock_conn!(db.conn);
        let (model, request_model, total_cost): (String, String, String) = conn
            .query_row(
                "SELECT model, request_model, total_cost_usd
                 FROM proxy_request_logs WHERE provider_id = ?1",
                ["provider-3"],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        // model / request_model 列不受计价锚点影响
        assert_eq!(model, "resp-model");
        assert_eq!(request_model, "req-model");
        // 按 outbound-model（$4/M）计价，而不是 req-model（$2/M）或 resp-model（$1/M）
        assert_eq!(
            Decimal::from_str(&total_cost).unwrap(),
            Decimal::from_str("4").unwrap()
        );
        Ok(())
    }

    #[tokio::test]
    async fn test_claude_desktop_inherits_claude_pricing_source() -> Result<(), AppError> {
        use crate::proxy::usage::logger::UsageLogger;

        let db = Arc::new(Database::memory()?);

        // proxy_config 没有 claude-desktop 行；它的计费模式必须继承 claude，
        // 而不是静默落回工厂默认（response）
        db.set_pricing_model_source("claude", "request").await?;

        let logger = UsageLogger::new(&db);
        let source = logger.resolve_pricing_model_source("claude-desktop").await;

        assert_eq!(source, "request");
        Ok(())
    }

    // #7818 回归闸门：使用量写入必须离开异步执行器线程。
    // Database 全局只有单把 std::sync::Mutex<Connection>，先让专用线程占住
    // 这把锁模拟慢盘/竞争。修复前，log_usage_internal 会在当前 tokio worker
    // 上同步等锁，单线程（current_thread）运行时被整个卡死，下方的心跳
    // sleep 只能在锁释放（约 500ms）后才会醒来；修复后写入走阻塞线程池，
    // sleep 照常在 100ms 触发。
    #[tokio::test]
    async fn log_usage_write_does_not_block_the_async_runtime() -> Result<(), AppError> {
        use std::thread;
        use std::time::{Duration, Instant};

        let db = Arc::new(Database::memory()?);
        let app_type = "claude";

        db.set_pricing_model_source(app_type, "response").await?;
        seed_pricing(&db)?;
        insert_provider(&db, "provider-busy", app_type, ProviderMeta::default())?;

        let state = build_state(db.clone());
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            model: None,
            message_id: None,
            ..Default::default()
        };

        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let blocker_db = db.clone();
        let blocker = thread::spawn(move || {
            let _guard = blocker_db.conn.lock().expect("占锁失败");
            locked_tx.send(()).expect("通知占锁失败");
            // 无论被测代码走哪条路径都定时释放，测试不会挂死
            thread::sleep(Duration::from_millis(500));
        });
        locked_rx.recv().expect("接收占锁通知失败");

        let writer = tokio::spawn(async move {
            log_usage_internal(
                &state,
                "provider-busy",
                app_type,
                "resp-model",
                "req-model",
                "req-model",
                usage,
                10,
                None,
                false,
                200,
                None,
            )
            .await;
        });

        let start = Instant::now();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let heartbeat = start.elapsed();
        blocker.join().expect("占锁线程 panic");
        writer.await.expect("使用量写入任务 panic");

        assert!(
            heartbeat < Duration::from_millis(300),
            "使用量写入阻塞了异步执行器 {heartbeat:?}（应移到阻塞线程池执行）"
        );

        // 锁释放后记录最终仍要落库
        let conn = crate::database::lock_conn!(db.conn);
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE provider_id = ?1",
                ["provider-busy"],
                |row| row.get(0),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        assert_eq!(count, 1);
        Ok(())
    }

    #[tokio::test]
    async fn passthrough_stream_flushes_tail_without_trailing_blank_line_and_joins_multiline_data()
    {
        // 复现 5E：流末尾缺少 `\n\n` 时必须在 EOF 调用 take_tail() 冲刷最后一帧，
        // 同时按 SSE 规范用 `\n` 拼接同一事件内的多行 `data:`。
        let collected = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let collected_cb = collected.clone();
        let collector = SseUsageCollector::new(
            std::time::Instant::now(),
            Some(super::super::handler_config::codex_stream_usage_event_filter),
            move |events, _| {
                *collected_cb.lock().unwrap() = events;
            },
        );

        let upstream = async_stream::stream! {
            yield Ok::<_, std::io::Error>(Bytes::from(
                "data: {\"id\":\"chatcmpl-5e\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}],\"usage\":null}\n\n",
            ));
            // 多行 data 且末尾没有 \n\n
            yield Ok(Bytes::from(
                "data: {\"choices\":[],\ndata: \"usage\":{\"prompt_tokens\":100,\"completion_tokens\":50}}",
            ));
        };
        let stream = create_logged_passthrough_stream(
            upstream,
            "test-5e",
            Some(collector),
            StreamingTimeoutConfig {
                first_byte_timeout: 0,
                idle_timeout: 0,
            },
            None,
        );
        futures::pin_mut!(stream);
        while stream.next().await.is_some() {}

        let events = collected.lock().unwrap().clone();
        let usage = TokenUsage::from_openai_stream_events(&events)
            .expect("EOF tail and multiline data must be parsed");
        assert_eq!(usage.input_tokens, 100);
        assert_eq!(usage.output_tokens, 50);
        assert_eq!(usage.message_id.as_deref(), Some("chatcmpl-5e"));
        assert_eq!(usage.model.as_deref(), Some("gpt-4o"));
    }

    #[tokio::test]
    async fn sse_usage_collector_bounds_memory_across_thousands_of_chunks() {
        // 1) OpenAI: 2000 个带 "usage": null 的正文块 + 1 个真实 usage + 1 个空 usage: {}
        let openai_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let openai_cb = openai_events.clone();
        let collector = SseUsageCollector::new(
            std::time::Instant::now(),
            Some(super::super::handler_config::codex_stream_usage_event_filter),
            move |events, _| {
                *openai_cb.lock().unwrap() = events;
            },
        );
        let null_chunk = r#"{"id":"cmpl-1","model":"gpt-4o","choices":[{"delta":{"content":"aaaa"}}],"usage":null}"#;
        assert!(collector.should_collect(null_chunk));
        collector
            .push(serde_json::from_str(null_chunk).unwrap())
            .await;
        // 首包元数据捕获后，后续 "usage": null 分块在预过滤阶段即直接跳过
        for _ in 0..2000 {
            assert!(!collector.should_collect(null_chunk));
        }
        let final_chunk = r#"{"choices":[],"usage":{"prompt_tokens":320,"completion_tokens":80}}"#;
        assert!(collector.should_collect(final_chunk));
        collector
            .push(serde_json::from_str(final_chunk).unwrap())
            .await;
        collector
            .push(serde_json::json!({"choices": [], "usage": {}}))
            .await;
        collector.finish().await;

        let captured = openai_events.lock().unwrap().clone();
        assert_eq!(
            captured.len(),
            1,
            "collector must retain only compact usage events"
        );
        assert!(
            captured[0].get("choices").is_none(),
            "content payload must be stripped"
        );
        let parsed = TokenUsage::from_openai_stream_events(&captured).unwrap();
        assert_eq!((parsed.input_tokens, parsed.output_tokens), (320, 80));
        assert_eq!(parsed.message_id.as_deref(), Some("cmpl-1"));

        // 2) Gemini: 2000 个带大正文和 usageMetadata 的块，合并为单条 O(1) 事件
        let gemini_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let gemini_cb = gemini_events.clone();
        let collector =
            SseUsageCollector::new(std::time::Instant::now(), None, move |events, _| {
                *gemini_cb.lock().unwrap() = events;
            });
        for i in 1..=2000u64 {
            let mut chunk = serde_json::json!({
                "responseId": "gem-stream-1",
                "modelVersion": "gemini-2.5-pro",
                "candidates": [{"content": {"parts": [{"text": "payload"}]}}],
                "usageMetadata": {
                    "promptTokenCount": 500,
                    "candidatesTokenCount": i,
                    "totalTokenCount": 500 + i
                }
            });
            if i == 1 {
                chunk["usageMetadata"]["cachedContentTokenCount"] = serde_json::json!(200);
            }
            collector.push(chunk).await;
        }
        collector.finish().await;

        let captured = gemini_events.lock().unwrap().clone();
        assert_eq!(
            captured.len(),
            1,
            "Gemini chunks must collapse into a single merged event"
        );
        assert!(captured[0].get("candidates").is_none());
        let parsed = TokenUsage::from_gemini_stream_chunks(&captured).unwrap();
        assert_eq!(
            (
                parsed.input_tokens,
                parsed.output_tokens,
                parsed.cache_read_tokens
            ),
            (500, 2000, 200)
        );
    }

    #[tokio::test]
    async fn openai_collector_preserves_early_prompt_and_cache_across_17_and_10000_usage_chunks() {
        for total_chunks in [17u32, 10_000u32] {
            let captured_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
            let cb = captured_events.clone();
            let collector = SseUsageCollector::new(
                std::time::Instant::now(),
                Some(super::super::handler_config::codex_stream_usage_event_filter),
                move |events, _| {
                    *cb.lock().unwrap() = events;
                },
            );

            // 第 1 帧携带唯一的 prompt_tokens + cached_tokens 证据
            let first = serde_json::json!({
                "id": "cmpl-long",
                "model": "gpt-4o",
                "usage": {
                    "prompt_tokens": 120,
                    "completion_tokens": 1,
                    "prompt_tokens_details": { "cached_tokens": 30 },
                    "ext_first": "ignored"
                }
            });
            collector.push(first).await;

            // 后续 (total_chunks - 1) 帧仅携带累计 completion_tokens 与成千上万个不同扩展键
            for i in 2..=total_chunks {
                let delta = serde_json::json!({
                    "usage": {
                        "completion_tokens": i,
                        format!("ext_key_{i}"): "x".repeat(64)
                    }
                });
                collector.push(delta).await;
            }
            collector.finish().await;

            let events = captured_events.lock().unwrap().clone();
            assert_eq!(events.len(), 1);
            let serialized_bytes = serde_json::to_vec(&events).unwrap().len();
            assert!(
                serialized_bytes < 512,
                "retained bytes ({serialized_bytes}) must stay O(1) across {total_chunks} chunks"
            );
            let parsed = TokenUsage::from_openai_stream_events(&events)
                .expect("early prompt and cache evidence must survive arbitrary delta chunks");
            assert_eq!(parsed.input_tokens, 120);
            assert_eq!(parsed.output_tokens, total_chunks);
            assert_eq!(parsed.cache_read_tokens, 30);
            assert!(parsed.cache_read_reported);
            assert_eq!(parsed.message_id.as_deref(), Some("cmpl-long"));
            assert_eq!(parsed.model.as_deref(), Some("gpt-4o"));
        }
    }

    #[tokio::test]
    async fn gemini_collector_bounds_retained_bytes_and_keys_across_10000_extension_frames() {
        let captured_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let cb = captured_events.clone();
        let collector =
            SseUsageCollector::new(std::time::Instant::now(), None, move |events, _| {
                *cb.lock().unwrap() = events;
            });

        for i in 1..=10_000u64 {
            let mut usage_meta = serde_json::json!({
                "promptTokenCount": 500,
                "candidatesTokenCount": i,
                "totalTokenCount": 500 + i
            });
            usage_meta[format!("vendorExtension{i}")] = serde_json::json!("payload-blob-123456");
            if i == 1 {
                usage_meta["cachedContentTokenCount"] = serde_json::json!(200);
            }
            collector
                .push(serde_json::json!({
                    "responseId": "gem-10k",
                    "modelVersion": "gemini-2.5-pro",
                    "usageMetadata": usage_meta
                }))
                .await;
        }
        collector.finish().await;

        let events = captured_events.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        let usage_obj = events[0]["usageMetadata"].as_object().unwrap();
        assert!(
            usage_obj.len() <= 5,
            "retained usageMetadata keys must stay <= 5, got {}",
            usage_obj.len()
        );
        let serialized_bytes = serde_json::to_vec(&events).unwrap().len();
        assert!(
            serialized_bytes < 512,
            "retained Gemini event bytes ({serialized_bytes}) must stay bounded O(1)"
        );
        let parsed = TokenUsage::from_gemini_stream_chunks(&events).unwrap();
        assert_eq!(
            (
                parsed.input_tokens,
                parsed.output_tokens,
                parsed.cache_read_tokens
            ),
            (500, 10_000, 200)
        );
    }

    #[tokio::test]
    async fn should_collect_captures_id_and_model_independently_in_either_order() {
        for id_first in [true, false] {
            let captured_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
            let cb = captured_events.clone();
            let collector = SseUsageCollector::new(
                std::time::Instant::now(),
                Some(super::super::handler_config::codex_stream_usage_event_filter),
                move |events, _| {
                    *cb.lock().unwrap() = events;
                },
            );

            let id_only =
                r#"{"id":"cmpl-split","choices":[{"delta":{"content":"a"}}],"usage":null}"#;
            let model_only =
                r#"{"model":"gpt-4o-mini","choices":[{"delta":{"content":"b"}}],"usage":null}"#;
            let both_null = r#"{"id":"cmpl-split","model":"gpt-4o-mini","choices":[{"delta":{"content":"c"}}],"usage":null}"#;
            let final_usage =
                r#"{"choices":[],"usage":{"prompt_tokens":80,"completion_tokens":20}}"#;

            let (first, second) = if id_first {
                (id_only, model_only)
            } else {
                (model_only, id_only)
            };

            assert!(
                collector.should_collect(first),
                "first partial metadata chunk must pass (id_first={id_first})"
            );
            collector.push(serde_json::from_str(first).unwrap()).await;

            assert!(
                collector.should_collect(second),
                "second complementary metadata chunk must NOT be suppressed (id_first={id_first})"
            );
            collector.push(serde_json::from_str(second).unwrap()).await;

            // 两者都捕获完成后，后续 null-usage 块才被快速过滤
            assert!(!collector.should_collect(both_null));
            assert!(collector.should_collect(final_usage));
            collector
                .push(serde_json::from_str(final_usage).unwrap())
                .await;
            collector.finish().await;

            let events = captured_events.lock().unwrap().clone();
            let parsed = TokenUsage::from_openai_stream_events(&events).unwrap();
            assert_eq!(parsed.message_id.as_deref(), Some("cmpl-split"));
            assert_eq!(parsed.model.as_deref(), Some("gpt-4o-mini"));
            assert_eq!((parsed.input_tokens, parsed.output_tokens), (80, 20));
        }
    }

    #[tokio::test]
    async fn responses_completed_sparse_repeat_preserves_prior_measured_usage() {
        let captured_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let cb = captured_events.clone();
        let collector = SseUsageCollector::new(
            std::time::Instant::now(),
            Some(super::super::handler_config::codex_stream_usage_event_filter),
            move |events, _| {
                *cb.lock().unwrap() = events;
            },
        );

        collector
            .push(serde_json::json!({
                "type": "response.completed",
                "response": {
                    "id": "resp-p23",
                    "model": "gpt-5.4",
                    "usage": {
                        "input_tokens": 120,
                        "output_tokens": 45,
                        "input_tokens_details": { "cached_tokens": 30 }
                    }
                }
            }))
            .await;
        // 重复的空 usage / null usage response.completed 不得擦除先前有效用量
        collector
            .push(serde_json::json!({
                "type": "response.completed",
                "response": {
                    "id": "resp-p23",
                    "usage": {}
                }
            }))
            .await;
        collector
            .push(serde_json::json!({
                "type": "response.completed",
                "response": {
                    "id": "resp-p23",
                    "usage": null
                }
            }))
            .await;
        collector.finish().await;

        let events = captured_events.lock().unwrap().clone();
        let parsed = TokenUsage::from_codex_stream_events_auto(&events)
            .expect("sparse repeated response.completed must not erase measured usage");
        assert_eq!(parsed.input_tokens, 120);
        assert_eq!(parsed.output_tokens, 45);
        assert_eq!(parsed.cache_read_tokens, 30);
        assert!(parsed.cache_read_reported);
        assert_eq!(parsed.message_id.as_deref(), Some("resp-p23"));
        assert_eq!(parsed.model.as_deref(), Some("gpt-5.4"));
    }

    #[tokio::test]
    async fn claude_collector_preserves_positive_output_across_trailing_zero_placeholder_delta() {
        let captured_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let cb = captured_events.clone();
        let collector = SseUsageCollector::new(
            std::time::Instant::now(),
            Some(super::super::handler_config::claude_stream_usage_event_filter),
            move |events, _| {
                *cb.lock().unwrap() = events;
            },
        );

        collector
            .push(serde_json::json!({
                "type": "message_start",
                "message": {
                    "id": "msg-p24",
                    "model": "claude-sonnet-4-5",
                    "usage": { "input_tokens": 1000, "output_tokens": 1 }
                }
            }))
            .await;
        collector
            .push(serde_json::json!({
                "type": "message_delta",
                "usage": { "output_tokens": 200 }
            }))
            .await;
        // 尾块占位 output_tokens: 0 不得覆写已观测到的 200
        collector
            .push(serde_json::json!({
                "type": "message_delta",
                "usage": { "output_tokens": 0 }
            }))
            .await;
        collector.finish().await;

        let events = captured_events.lock().unwrap().clone();
        let parsed = TokenUsage::from_claude_stream_events(&events)
            .expect("native Claude collector must preserve 1000/200");
        assert_eq!(parsed.input_tokens, 1000);
        assert_eq!(parsed.output_tokens, 200);
        assert_eq!(parsed.message_id.as_deref(), Some("msg-p24"));
        assert_eq!(parsed.model.as_deref(), Some("claude-sonnet-4-5"));
    }
}
