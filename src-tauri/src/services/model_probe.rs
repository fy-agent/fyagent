//! Draft-model connectivity probe.
//!
//! Projects the selected app onto the same wire contract the target client
//! will use after Quick Setup (`ProbeRequestSpec`), then sends a streaming
//! request with at most one retry on a transport timeout. This is not URL reachability: the first SSE chunk is
//! success. It never looks up a saved Provider, never guesses a second URL,
//! and never touches the failover circuit breaker.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use std::time::{Duration, Instant};
use tokio::sync::watch;

use futures::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::AppError;
use crate::services::provider_api::{
    ensure_generic_api_allowed, validate_credential_scope, ApiProtocol,
};
use crate::services::stream_check::{HealthStatus, StreamCheckService};

const MIN_PROBE_INPUT_TOKENS: usize = 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RETRIES: u32 = 1;
const DEGRADED_THRESHOLD_MS: u64 = 6000;
const ERROR_BODY_MAX_CHARS: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelProbeApp {
    Claude,
    Codex,
    GrokBuild,
    WorkBuddy,
    OpenCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeProtocol {
    AnthropicMessages,
    OpenAiChat,
    OpenAiResponses,
}

/// App-specific request projection. Transport only sends this object.
#[derive(Debug, Clone, PartialEq)]
struct ProbeRequestSpec {
    url: String,
    headers: Vec<(String, String)>,
    body: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelProbeResult {
    pub status: HealthStatus,
    pub success: bool,
    pub message: String,
    pub response_time_ms: Option<u64>,
    pub http_status: Option<u16>,
    pub model_used: String,
    pub tested_at: i64,
    pub retry_count: u32,
    pub request_count: u32,
    pub request_id: Option<String>,
    pub terminal: ProbeTerminal,
    pub input_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_category: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ProbeTerminal {
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ProbePhase {
    Running,
    Retrying,
    Cancelling,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelProbeSnapshot {
    pub request_id: String,
    pub phase: ProbePhase,
    pub request_count: u32,
    pub retry_count: u32,
}

struct ProbeEntry {
    snapshot: ModelProbeSnapshot,
    cancel: watch::Sender<bool>,
    finished_at: Option<Instant>,
}

// The owner is declared before the transport future, so unwind/abort drops
// transport before publishing its cancelled terminal snapshot.
struct ProbeOwner(Arc<Mutex<ProbeEntry>>);
impl Drop for ProbeOwner {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.0.lock() {
            if guard.finished_at.is_none() {
                guard.snapshot.phase = ProbePhase::Cancelled;
                guard.finished_at = Some(Instant::now());
            }
        }
    }
}

type ProbeRegistry = HashMap<String, Arc<Mutex<ProbeEntry>>>;
fn registry() -> &'static Mutex<ProbeRegistry> {
    static REGISTRY: OnceLock<Mutex<ProbeRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn validate_request_id(request_id: &str) -> Result<(), AppError> {
    let valid = uuid::Uuid::parse_str(request_id)
        .map(|id| {
            id.get_version_num() == 4
                && id.get_variant() == uuid::Variant::RFC4122
                && id.to_string() == request_id
        })
        .unwrap_or(false);
    if !valid {
        return Err(AppError::Message("模型测试请求标识无效".into()));
    }
    Ok(())
}

fn find_probe(request_id: &str) -> Result<Arc<Mutex<ProbeEntry>>, AppError> {
    validate_request_id(request_id)?;
    registry()
        .lock()
        .map_err(|_| AppError::Message("模型测试状态不可用".into()))?
        .get(request_id)
        .cloned()
        .ok_or_else(|| AppError::Message("模型测试请求不存在或已过期".into()))
}

pub fn probe_status(request_id: &str) -> Result<ModelProbeSnapshot, AppError> {
    let entry = find_probe(request_id)?;
    let guard = entry
        .lock()
        .map_err(|_| AppError::Message("模型测试状态不可用".into()))?;
    Ok(guard.snapshot.clone())
}

pub fn cancel_probe(request_id: &str) -> Result<ModelProbeSnapshot, AppError> {
    let entry = find_probe(request_id)?;
    let mut guard = entry
        .lock()
        .map_err(|_| AppError::Message("模型测试状态不可用".into()))?;
    if matches!(
        guard.snapshot.phase,
        ProbePhase::Running | ProbePhase::Retrying | ProbePhase::Cancelling
    ) {
        guard.snapshot.phase = ProbePhase::Cancelling;
        // This acknowledges intent only. The probe owner publishes Cancelled
        // after dropping the transport future (including its response stream).
        guard.cancel.send_replace(true);
    }
    Ok(guard.snapshot.clone())
}

fn register_probe(
    request_id: &str,
) -> Result<(Arc<Mutex<ProbeEntry>>, watch::Receiver<bool>), AppError> {
    validate_request_id(request_id)?;
    let mut entries = registry()
        .lock()
        .map_err(|_| AppError::Message("模型测试状态不可用".into()))?;
    entries.retain(|_, entry| {
        entry
            .lock()
            .map(|guard| {
                guard
                    .finished_at
                    .map(|time| time.elapsed() < Duration::from_secs(300))
                    .unwrap_or(true)
            })
            .unwrap_or(true)
    });
    if entries.contains_key(request_id) || entries.len() >= 128 {
        return Err(AppError::Message(
            "模型测试请求重复或任务过多，请稍后重试".into(),
        ));
    }
    let (cancel, receiver) = watch::channel(false);
    let entry = Arc::new(Mutex::new(ProbeEntry {
        snapshot: ModelProbeSnapshot {
            request_id: request_id.into(),
            phase: ProbePhase::Running,
            request_count: 0,
            retry_count: 0,
        },
        cancel,
        finished_at: None,
    }));
    entries.insert(request_id.into(), Arc::clone(&entry));
    Ok((entry, receiver))
}

fn finish_probe(
    entry: &Arc<Mutex<ProbeEntry>>,
    result: Result<ModelProbeResult, AppError>,
    model_id: &str,
) -> Result<ModelProbeResult, AppError> {
    let mut guard = entry
        .lock()
        .map_err(|_| AppError::Message("模型测试状态不可用".into()))?;
    let cancelled = matches!(
        guard.snapshot.phase,
        ProbePhase::Cancelling | ProbePhase::Cancelled
    );
    guard.snapshot.phase = if cancelled {
        ProbePhase::Cancelled
    } else {
        ProbePhase::Completed
    };
    guard.finished_at = Some(Instant::now());
    let mut result = if cancelled {
        failed_result(
            model_id,
            guard.snapshot.retry_count,
            "已取消模型测试；此前发送的请求仍可能产生用量。",
        )
    } else {
        result?
    };
    result.request_id = Some(guard.snapshot.request_id.clone());
    result.request_count = guard.snapshot.request_count;
    result.retry_count = guard.snapshot.retry_count;
    result.terminal = if cancelled {
        ProbeTerminal::Cancelled
    } else {
        ProbeTerminal::Completed
    };
    Ok(result)
}

pub async fn probe_registered(
    request_id: &str,
    app: ModelProbeApp,
    base_url: &str,
    api_key: &str,
    model_id: &str,
    codex_image_extension: bool,
    protocol: Option<ApiProtocol>,
) -> Result<ModelProbeResult, AppError> {
    let client = crate::proxy::http_client::get();
    probe_registered_with_client(
        &client,
        request_id,
        app,
        base_url,
        api_key,
        model_id,
        codex_image_extension,
        protocol,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn probe_registered_with_client(
    client: &Client,
    request_id: &str,
    app: ModelProbeApp,
    base_url: &str,
    api_key: &str,
    model_id: &str,
    codex_image_extension: bool,
    protocol: Option<ApiProtocol>,
) -> Result<ModelProbeResult, AppError> {
    let (entry, mut cancel) = register_probe(request_id)?;
    let _owner = ProbeOwner(Arc::clone(&entry));
    let result = tokio::select! {
        biased;
        _ = cancel.changed() => Err(AppError::Message("模型测试取消中".into())),
        result = probe_with_lifecycle(client, app, base_url, api_key, model_id, codex_image_extension, protocol, Some(&entry), TIMEOUT) => result,
    };
    let mut result = finish_probe(&entry, result, model_id)?;
    result.model_used = redact(&result.model_used, api_key);
    Ok(result)
}

#[cfg(test)]
pub async fn probe_with_client(
    client: &Client,
    app: ModelProbeApp,
    base_url: &str,
    api_key: &str,
    model_id: &str,
    codex_image_extension: bool,
) -> Result<ModelProbeResult, AppError> {
    probe_with_client_for_protocol(
        client,
        app,
        base_url,
        api_key,
        model_id,
        codex_image_extension,
        None,
    )
    .await
}

#[cfg(test)]
async fn probe_with_client_for_protocol(
    client: &Client,
    app: ModelProbeApp,
    base_url: &str,
    api_key: &str,
    model_id: &str,
    codex_image_extension: bool,
    protocol: Option<ApiProtocol>,
) -> Result<ModelProbeResult, AppError> {
    probe_with_lifecycle(
        client,
        app,
        base_url,
        api_key,
        model_id,
        codex_image_extension,
        protocol,
        None,
        TIMEOUT,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn probe_with_lifecycle(
    client: &Client,
    app: ModelProbeApp,
    base_url: &str,
    api_key: &str,
    model_id: &str,
    codex_image_extension: bool,
    protocol: Option<ApiProtocol>,
    entry: Option<&Arc<Mutex<ProbeEntry>>>,
    timeout: Duration,
) -> Result<ModelProbeResult, AppError> {
    StreamCheckService::validate_probe_url(base_url)?;
    let model_id = model_id.trim();
    if model_id.is_empty() {
        return Err(AppError::Message("模型 ID 为空".to_string()));
    }
    if !api_key.is_empty() && model_id.contains(api_key) {
        return Err(AppError::Message("模型 ID 无效".to_string()));
    }
    if !api_key.is_empty() && base_url.contains(api_key) {
        return Err(AppError::Message("服务地址无效".to_string()));
    }

    // Validate the fixed protocol before counting any dispatch attempt.
    build_probe_spec_for_protocol(
        app,
        base_url.trim(),
        api_key,
        model_id,
        codex_image_extension,
        protocol,
    )?;
    let mut last_result: Option<ModelProbeResult> = None;
    for attempt in 0..=MAX_RETRIES {
        if let Some(entry) = entry {
            let mut guard = entry
                .lock()
                .map_err(|_| AppError::Message("模型测试状态不可用".into()))?;
            if guard.snapshot.phase == ProbePhase::Cancelling {
                return Err(AppError::Message("模型测试取消中".into()));
            }
            guard.snapshot.phase = if attempt == 0 {
                ProbePhase::Running
            } else {
                ProbePhase::Retrying
            };
            guard.snapshot.request_count = attempt + 1;
            guard.snapshot.retry_count = attempt;
        }
        let start = Instant::now();
        let result = probe_once(
            client,
            app,
            base_url.trim(),
            api_key,
            model_id,
            codex_image_extension,
            protocol,
            timeout,
        )
        .await;
        let retryable = matches!(&result, Err(AppError::Message(message)) if message == "请求超时");
        let wrapped = build_result(
            result,
            start.elapsed().as_millis() as u64,
            model_id,
            api_key,
        );
        let wrapped = ModelProbeResult {
            retry_count: attempt,
            request_count: attempt + 1,
            ..wrapped
        };
        if wrapped.success {
            return Ok(wrapped);
        }
        if retryable && attempt < MAX_RETRIES {
            last_result = Some(wrapped);
            continue;
        }
        return Ok(wrapped);
    }
    Ok(last_result.unwrap_or_else(|| failed_result(model_id, 0, "Check failed")))
}

#[allow(clippy::too_many_arguments)]
async fn probe_once(
    client: &Client,
    app: ModelProbeApp,
    base_url: &str,
    api_key: &str,
    model_id: &str,
    codex_image_extension: bool,
    protocol: Option<ApiProtocol>,
    timeout: Duration,
) -> Result<(u16, String), AppError> {
    let (spec, actual_model) = build_probe_spec_for_protocol(
        app,
        base_url,
        api_key,
        model_id,
        codex_image_extension,
        protocol,
    )?;
    let status = send_stream_request_with_timeout(client, &spec, timeout).await?;
    Ok((status, actual_model))
}

fn build_probe_spec_for_protocol(
    app: ModelProbeApp,
    base_url: &str,
    api_key: &str,
    model_id: &str,
    codex_image_extension: bool,
    requested: Option<ApiProtocol>,
) -> Result<(ProbeRequestSpec, String), AppError> {
    let target = match app {
        ModelProbeApp::Claude => "claude",
        ModelProbeApp::Codex => "codex",
        ModelProbeApp::GrokBuild => "grokbuild",
        ModelProbeApp::WorkBuddy => "workbuddy",
        ModelProbeApp::OpenCode => "opencode",
    };
    let selected = ApiProtocol::for_target(target, requested)?;
    ensure_generic_api_allowed(base_url, api_key)?;
    validate_credential_scope(base_url, api_key, selected)?;
    if codex_image_extension && selected != ApiProtocol::Responses {
        return Err(AppError::Message("生图扩展需要 Responses 协议".into()));
    }
    let protocol = match selected {
        ApiProtocol::Anthropic => ProbeProtocol::AnthropicMessages,
        ApiProtocol::Responses => ProbeProtocol::OpenAiResponses,
        ApiProtocol::Chat => ProbeProtocol::OpenAiChat,
    };
    let (actual_model, reasoning_effort) = parse_model_with_effort(model_id);
    let url = if app == ModelProbeApp::Codex && selected == ApiProtocol::Chat {
        openai_compatible_url(base_url, "chat/completions")
    } else {
        probe_url(app, base_url)?
    };
    let body = request_body(protocol, &actual_model, reasoning_effort.as_deref());
    let headers = probe_headers(app, api_key, codex_image_extension);
    Ok((ProbeRequestSpec { url, headers, body }, actual_model))
}

fn probe_url(app: ModelProbeApp, base_url: &str) -> Result<String, AppError> {
    match app {
        ModelProbeApp::Claude => Ok(claude_code_messages_url(base_url)),
        ModelProbeApp::Codex | ModelProbeApp::GrokBuild => {
            Ok(openai_compatible_url(base_url, "responses"))
        }
        ModelProbeApp::OpenCode => Ok(openai_compatible_url(base_url, "chat/completions")),
        ModelProbeApp::WorkBuddy => workbuddy_chat_completions_url(base_url),
    }
}

/// Claude Code / Anthropic SDK join: `{ANTHROPIC_BASE_URL}/v1/messages`.
/// Do not collapse `/v1/v1` and do not retry an alternate path.
fn claude_code_messages_url(base_url: &str) -> String {
    format!("{}/v1/messages", base_url.trim().trim_end_matches('/'))
}

/// Codex CLI / OpenCode openai-compatible join: `{base}/{endpoint}`.
/// `base` is used as-is (typically already includes `/v1`). Terminal
/// `/messages` `/responses` `/chat/completions` `/models` suffixes are
/// stripped so a pasted full endpoint still maps to one determined URL.
fn openai_compatible_url(base_url: &str, endpoint: &str) -> String {
    format!(
        "{}/{}",
        strip_known_endpoints(base_url),
        endpoint.trim_start_matches('/')
    )
}

fn workbuddy_chat_completions_url(base_url: &str) -> Result<String, AppError> {
    let normalized = crate::services::workbuddy::url::normalize_workbuddy_base_url(base_url)
        .map_err(|_| AppError::Message("服务地址无效".to_string()))?;
    let mut url = normalized.base_url;
    let path = match url.path().trim_end_matches('/') {
        "" | "/" => "/chat/completions".to_string(),
        path => format!("{path}/chat/completions"),
    };
    url.set_path(&path);
    Ok(url.to_string())
}

fn strip_known_endpoints(base: &str) -> String {
    let mut base = base.trim().trim_end_matches('/').to_string();
    let lower = base.to_ascii_lowercase();
    for suffix in ["/chat/completions", "/messages", "/responses", "/models"] {
        if lower.ends_with(suffix) {
            base.truncate(base.len() - suffix.len());
            break;
        }
    }
    base.trim_end_matches('/').to_string()
}

fn probe_headers(
    app: ModelProbeApp,
    api_key: &str,
    codex_image_extension: bool,
) -> Vec<(String, String)> {
    let mut headers = match app {
        ModelProbeApp::Claude => claude_headers(api_key),
        ModelProbeApp::Codex | ModelProbeApp::GrokBuild => openai_headers(api_key, true),
        ModelProbeApp::WorkBuddy | ModelProbeApp::OpenCode => openai_headers(api_key, false),
    };
    if app == ModelProbeApp::Codex && codex_image_extension {
        headers.push((
            crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER.to_string(),
            crate::codex_config::CODEX_IMAGE_EXTENSION_VALUE.to_string(),
        ));
    }
    headers
}

fn claude_headers(api_key: &str) -> Vec<(String, String)> {
    let mut headers = vec![
        header("anthropic-version", "2023-06-01"),
        header("content-type", "application/json"),
        header("accept", "text/event-stream"),
        header("accept-encoding", "identity"),
        header("user-agent", "claude-cli/2.1.2 (external, cli)"),
        header("x-app", "cli"),
        header("x-stainless-lang", "js"),
        header("x-stainless-os", os_name()),
        header("x-stainless-arch", arch_name()),
    ];
    // V2 Quick Setup writes ANTHROPIC_AUTH_TOKEN. Claude Code and ClaudeAdapter
    // send that as Authorization: Bearer. Do not send x-api-key here; if Quick
    // Setup later exposes ANTHROPIC_API_KEY, add an explicit auth-mode enum.
    if !api_key.is_empty() {
        headers.push(header("authorization", format!("Bearer {api_key}")));
    }
    headers
}

fn openai_headers(api_key: &str, event_stream_accept: bool) -> Vec<(String, String)> {
    let mut headers = vec![header("content-type", "application/json")];
    if event_stream_accept {
        headers.push(header("accept", "text/event-stream"));
        headers.push(header("accept-encoding", "identity"));
        headers.push(header(
            "user-agent",
            format!("codex_cli_rs/0.80.0 ({}; {})", os_name(), arch_name()),
        ));
        headers.push(header("originator", "codex_cli_rs"));
    } else {
        headers.push(header("accept", "application/json"));
        headers.push(header(
            "user-agent",
            concat!("FyAgent/", env!("CARGO_PKG_VERSION")),
        ));
    }
    if !api_key.is_empty() {
        headers.push(header("authorization", format!("Bearer {api_key}")));
    }
    headers
}

fn header(name: &str, value: impl Into<String>) -> (String, String) {
    (name.to_string(), value.into())
}

#[cfg(test)]
fn spec_header<'a>(spec: &'a ProbeRequestSpec, name: &str) -> Option<&'a str> {
    spec.headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn parse_model_with_effort(model: &str) -> (String, Option<String>) {
    if let Some(pos) = model.find('@').or_else(|| model.find('#')) {
        let actual_model = model[..pos].to_string();
        let effort = model[pos + 1..].to_string();
        if !effort.is_empty() {
            return (actual_model, Some(effort));
        }
    }
    (model.to_string(), None)
}

/// Lower bound for unique Latin text on cl100k-class tokenizers.
fn estimate_input_tokens(text: &str) -> usize {
    text.len().div_ceil(4)
}

/// Shared user content for every app probe. Numbered unique lines keep the
/// tokenizer from collapsing repetition, so short-prompt interceptors that
/// require ~1K input tokens still see a real-looking request.
fn probe_user_content() -> &'static str {
    static CONTENT: OnceLock<String> = OnceLock::new();
    CONTENT.get_or_init(|| {
        let mut text = String::from(
            "Reply with a single letter. Numbered lines below fill the input window so short-prompt filters do not reject this connectivity check.\n",
        );
        let mut index = 1_u32;
        while estimate_input_tokens(&text) < MIN_PROBE_INPUT_TOKENS {
            text.push_str(&format!(
                "{index:04}. Distinct connectivity-check context for model probe input accounting.\n"
            ));
            index += 1;
        }
        text
    })
}

fn request_body(protocol: ProbeProtocol, model: &str, reasoning_effort: Option<&str>) -> Value {
    request_body_with_content(protocol, model, reasoning_effort, probe_user_content())
}

fn request_body_with_content(
    protocol: ProbeProtocol,
    model: &str,
    reasoning_effort: Option<&str>,
    content: &str,
) -> Value {
    match protocol {
        ProbeProtocol::AnthropicMessages => json!({
            "model": model,
            "max_tokens": 1,
            "messages": [{ "role": "user", "content": content }],
            "stream": true
        }),
        ProbeProtocol::OpenAiChat => {
            let mut body = json!({
                "model": model,
                "messages": [{ "role": "user", "content": content }],
                "stream": true
            });
            if let Some(effort) = reasoning_effort {
                if crate::proxy::providers::transform::supports_reasoning_effort(model) {
                    body["reasoning_effort"] = json!(effort);
                }
            }
            body
        }
        ProbeProtocol::OpenAiResponses => {
            let mut body = json!({
                "model": model,
                "input": [{ "role": "user", "content": content }],
                "stream": true
            });
            if let Some(effort) = reasoning_effort {
                body["reasoning"] = json!({ "effort": effort });
            }
            body
        }
    }
}

#[cfg(test)]
async fn send_stream_request(client: &Client, spec: &ProbeRequestSpec) -> Result<u16, AppError> {
    send_stream_request_with_timeout(client, spec, TIMEOUT).await
}

async fn send_stream_request_with_timeout(
    client: &Client,
    spec: &ProbeRequestSpec,
    timeout: Duration,
) -> Result<u16, AppError> {
    let body = serde_json::to_vec(&spec.body)
        .map_err(|error| AppError::Message(format!("序列化探测请求失败: {error}")))?;
    // Use `.body()` rather than `.json()`: reqwest's `.json()` already inserts
    // Content-Type, and `.header()` appends, producing two identical
    // `Content-Type: application/json` lines. Node-style gateways join those
    // into `application/json, application/json` and return 400
    // `Unsupported content type`.
    let mut request = client.post(&spec.url).timeout(timeout).body(body);
    for (name, value) in &spec.headers {
        request = request.header(name.as_str(), value);
    }

    let response = request.send().await.map_err(map_request_error)?;
    let status = response.status().as_u16();
    if !response.status().is_success() {
        let error_text = response.text().await.unwrap_or_default();
        return Err(http_status_error(status, error_text));
    }

    let mut stream = response.bytes_stream();
    let chunk = stream
        .next()
        .await
        .ok_or_else(|| AppError::Message("没有收到模型响应".to_string()))?
        .map_err(|error| {
            if error.is_timeout() {
                map_request_error(error)
            } else {
                AppError::Message(format!("读取流失败: {error}"))
            }
        })?;
    let text = String::from_utf8_lossy(&chunk);
    if first_chunk_is_error(&text) {
        return Err(http_status_error(status, text.into_owned()));
    }
    Ok(status)
}

fn first_chunk_is_error(chunk: &str) -> bool {
    let lower = chunk.to_ascii_lowercase();
    lower.contains("event: error") || lower.contains("\"type\":\"error\"")
}

fn os_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "MacOS"
    } else if cfg!(target_os = "windows") {
        "Windows"
    } else {
        "unknown"
    }
}

fn arch_name() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        "x86" => "x86",
        other => other,
    }
}

fn map_request_error(error: reqwest::Error) -> AppError {
    if error.is_timeout() {
        AppError::Message("请求超时".to_string())
    } else if error.is_connect() {
        AppError::Message(format!("连接失败: {error}"))
    } else {
        AppError::Message(error.to_string())
    }
}

fn http_status_error(status: u16, body: String) -> AppError {
    AppError::HttpStatus {
        status,
        // Keep the internal body intact until credentials are redacted; truncating
        // first could expose a secret prefix at the public diagnostic boundary.
        body,
    }
}

fn truncate_body(body: &str) -> String {
    if body.chars().count() <= ERROR_BODY_MAX_CHARS {
        return body.to_string();
    }
    let truncated: String = body.chars().take(ERROR_BODY_MAX_CHARS).collect();
    format!("{truncated}…")
}

fn redact(text: &str, secret: &str) -> String {
    let secret = secret.trim();
    if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "***")
    }
}

fn detect_error_category(status: u16, body: &str) -> Option<&'static str> {
    if !(400..500).contains(&status) {
        return None;
    }
    let lower = body.to_lowercase();
    let quota_indicators = [
        "coding_plan_hour_quota_exceeded",
        "coding_plan_week_quota_exceeded",
        "coding_plan_month_quota_exceeded",
    ];
    if quota_indicators.iter().any(|marker| lower.contains(marker)) {
        return Some("quotaExceeded");
    }
    if !lower.contains("model") {
        return None;
    }
    let indicators = [
        "model_not_found",
        "model not found",
        "does not exist",
        "invalid_model",
        "invalid model",
        "unknown_model",
        "unknown model",
        "is not a valid model",
        "not_found_error",
    ];
    indicators
        .iter()
        .any(|marker| lower.contains(marker))
        .then_some("modelNotFound")
}

fn build_result(
    result: Result<(u16, String), AppError>,
    response_time_ms: u64,
    model_tested: &str,
    api_key: &str,
) -> ModelProbeResult {
    let tested_at = chrono::Utc::now().timestamp();
    match result {
        Ok((status, model)) => ModelProbeResult {
            status: if response_time_ms >= DEGRADED_THRESHOLD_MS {
                HealthStatus::Degraded
            } else {
                HealthStatus::Operational
            },
            success: true,
            message: if response_time_ms >= DEGRADED_THRESHOLD_MS {
                format!("模型 {model} 已响应，但首包较慢（{response_time_ms} ms）")
            } else {
                format!("模型 {model} 已响应（{response_time_ms} ms）")
            },
            response_time_ms: Some(response_time_ms),
            http_status: Some(status),
            model_used: redact(&model, api_key),
            tested_at,
            retry_count: 0,
            request_count: 1,
            request_id: None,
            terminal: ProbeTerminal::Completed,
            input_mode: "compatibility".into(),
            error_category: None,
        },
        Err(error) => {
            let (http_status, raw_message, error_category) = match &error {
                AppError::HttpStatus { status, body } => (
                    Some(*status),
                    format!("HTTP {status}: {body}"),
                    detect_error_category(*status, body).map(str::to_string),
                ),
                _ => (None, error.to_string(), None),
            };
            ModelProbeResult {
                status: HealthStatus::Failed,
                success: false,
                message: truncate_body(&redact(&raw_message, api_key)),
                response_time_ms: Some(response_time_ms),
                http_status,
                model_used: redact(model_tested, api_key),
                tested_at,
                retry_count: 0,
                request_count: 1,
                request_id: None,
                terminal: ProbeTerminal::Completed,
                input_mode: "compatibility".into(),
                error_category,
            }
        }
    }
}

fn failed_result(model: &str, retry_count: u32, message: &str) -> ModelProbeResult {
    ModelProbeResult {
        status: HealthStatus::Failed,
        success: false,
        message: message.to_string(),
        response_time_ms: None,
        http_status: None,
        model_used: model.to_string(),
        tested_at: chrono::Utc::now().timestamp(),
        retry_count,
        request_count: 0,
        request_id: None,
        terminal: ProbeTerminal::Completed,
        input_mode: "compatibility".into(),
        error_category: None,
    }
}

#[cfg(test)]
mod tests;
