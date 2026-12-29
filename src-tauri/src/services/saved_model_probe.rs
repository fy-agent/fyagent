//! Lightweight saved-model connectivity & latency probe (`#426`).
//!
//! Resolves credentials from saved local configuration on the native side so
//! secrets never cross IPC, enforces existing URL and coding-plan credential
//! guards, sends a minimal 1-token / lightweight request, classifies common
//! failure modes into actionable user-facing categories, and never deletes or
//! mutates saved models (even on HTTP 404).

use std::time::{Duration, Instant};

use crate::services::provider::headers::{self, HeaderContext, HeaderDraft, ResolvedHeaders};
use reqwest::{header, Client};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    app_config::AppType,
    services::{
        opencode_models::resolve_saved_opencode_probe_connection,
        provider::{batch_setup::BatchSetupTargetId, ProviderCredentials},
        provider_api::{ensure_generic_api_allowed, validate_credential_scope, ApiProtocol},
        stream_check::StreamCheckService,
        workbuddy::{current_paths, load_workbuddy_files, url::normalize_workbuddy_base_url},
    },
    store::AppState,
};

const QUICK_PROBE_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_PROBE_BODY_BYTES: usize = 64 * 1024;
const DEFAULT_USER_AGENT: &str = concat!("FyAgent/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedModelProbeCategory {
    Ok,
    InvalidKey,
    RemoteUnauthorized,
    RemoteForbidden,
    QuotaExhausted,
    EndpointOrModelMismatch,
    NetworkUnreachable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedModelVerificationStage {
    ConfiguredOnly,
    EndpointVerified,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SavedModelProbeRequest {
    pub target: BatchSetupTargetId,
    #[serde(default)]
    pub provider_id: Option<String>,
    pub model_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedModelProbeResult {
    pub category: SavedModelProbeCategory,
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub http_status: Option<u16>,
    pub message: String,
    /// Completion time of this attempt (including failures), in Unix milliseconds.
    pub verified_at_ms: Option<i64>,
    pub verification_stage: SavedModelVerificationStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnthropicAuthMode {
    BearerToken,
    ApiKeyHeader,
}

struct ResolvedProbeSpec {
    url: String,
    api_key: Option<String>,
    user_agent: header::HeaderValue,
    protocol: ApiProtocol,
    anthropic_auth: AnthropicAuthMode,
    model_id: String,
}

type ProbeVerdict = (SavedModelProbeCategory, &'static str);

fn classify_http_failure(status: u16) -> ProbeVerdict {
    match status {
        401 => (
            SavedModelProbeCategory::RemoteUnauthorized,
            "服务未接受当前凭据，请检查凭据后重试",
        ),
        403 => (
            SavedModelProbeCategory::RemoteForbidden,
            "服务拒绝访问，请检查账号或模型权限",
        ),
        402 | 429 => (
            SavedModelProbeCategory::QuotaExhausted,
            "额度不足或触发并发限流，请检查账户余额",
        ),
        400 | 404 | 405 | 422 => (
            SavedModelProbeCategory::EndpointOrModelMismatch,
            "模型 ID 不匹配或接口路径不兼容（未改动已保存配置）",
        ),
        _ => (
            SavedModelProbeCategory::NetworkUnreachable,
            "上游服务异常，请稍后重试",
        ),
    }
}

#[cfg(test)]
pub async fn probe_saved_model(
    state: &AppState,
    request: SavedModelProbeRequest,
) -> Result<SavedModelProbeResult, String> {
    probe_saved_model_with_headers(state, request, None, None).await
}

pub(crate) async fn probe_saved_model_with_headers(
    state: &AppState,
    request: SavedModelProbeRequest,
    context: Option<&HeaderContext>,
    draft: Option<&HeaderDraft>,
) -> Result<SavedModelProbeResult, String> {
    let model_id = request.model_id.trim();
    if model_id.is_empty() || model_id.len() > 256 {
        return Err("无效的模型 ID".to_owned());
    }
    let spec = resolve_saved_probe_spec(
        state,
        &request.target,
        request.provider_id.as_deref(),
        model_id,
    )?;
    let resolved = if matches!(request.target, BatchSetupTargetId::Codex) {
        let id = match &request.provider_id {
            Some(id) if !id.trim().is_empty() => id.trim().to_owned(),
            _ => state
                .db
                .get_current_provider("codex")
                .map_err(|_| "storage")?
                .ok_or("stale")?,
        };
        let stored = state
            .db
            .get_provider_by_id(&id, "codex")
            .map_err(|_| "storage")?
            .ok_or("stale")?;
        match (context, draft) {
            (Some(context), Some(draft)) if draft.provider_id == id => Some(
                headers::resolve_draft(state, context, draft, &spec.url, spec.api_key.is_some())
                    .map_err(|e| e.safe_code())?,
            ),
            (Some(context), None) => headers::resolve_saved(&state.db, context, &stored, &spec.url)
                .map_err(|e| e.safe_code())?,
            (None, None) => {
                headers::guard_direct(&stored).map_err(|e| e.safe_code())?;
                None
            }
            _ => return Err("invalid_input".into()),
        }
    } else if draft.is_some() {
        return Err("unsupported_client".into());
    } else {
        None
    };
    execute_lightweight_probe(spec, resolved.as_ref()).await
}

pub(crate) async fn probe_codex_draft(
    base_url: &str,
    api_key: String,
    model_id: String,
    protocol: ApiProtocol,
    resolved: &ResolvedHeaders,
) -> Result<SavedModelProbeResult, String> {
    if model_id.trim().is_empty()
        || model_id.len() > 256
        || matches!(protocol, ApiProtocol::Anthropic)
    {
        return Err("invalid_input".into());
    }
    let spec = build_validated_spec(
        BatchSetupTargetId::Codex,
        base_url,
        Some(api_key),
        protocol,
        AnthropicAuthMode::ApiKeyHeader,
        model_id,
    )?;
    execute_lightweight_probe(spec, Some(resolved)).await
}

fn build_validated_spec(
    target: BatchSetupTargetId,
    base_url: &str,
    api_key: Option<String>,
    protocol: ApiProtocol,
    anthropic_auth: AnthropicAuthMode,
    model_id: String,
) -> Result<ResolvedProbeSpec, String> {
    StreamCheckService::validate_probe_url(base_url).map_err(|e| e.to_string())?;
    let key_str = api_key.as_deref().unwrap_or("");
    ensure_generic_api_allowed(base_url, key_str).map_err(|e| e.to_string())?;
    validate_credential_scope(base_url, key_str, protocol).map_err(|e| e.to_string())?;

    let url = build_target_endpoint_url(target, base_url, protocol)?;
    Ok(ResolvedProbeSpec {
        url,
        api_key,
        user_agent: header::HeaderValue::from_static(DEFAULT_USER_AGENT),
        protocol,
        anthropic_auth,
        model_id,
    })
}

fn resolve_saved_probe_spec(
    state: &AppState,
    target: &BatchSetupTargetId,
    provider_id: Option<&str>,
    requested_model_id: &str,
) -> Result<ResolvedProbeSpec, String> {
    match target {
        BatchSetupTargetId::Workbuddy => {
            let paths = current_paths();
            let (loaded, _) = load_workbuddy_files(&paths)
                .map_err(|_| "无法读取 WorkBuddy 配置文件".to_string())?;
            let entry = loaded
                .document
                .models()
                .iter()
                .find(|item| {
                    item.get("id").and_then(Value::as_str).map(str::trim)
                        == Some(requested_model_id)
                })
                .ok_or_else(|| format!("未在 WorkBuddy 配置中找到模型 '{requested_model_id}'"))?;
            let base_url = entry
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "该模型缺少接口地址".to_string())?;
            let api_key = entry
                .get("apiKey")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            build_validated_spec(
                BatchSetupTargetId::Workbuddy,
                base_url,
                api_key,
                ApiProtocol::Chat,
                AnthropicAuthMode::ApiKeyHeader,
                requested_model_id.to_string(),
            )
        }
        BatchSetupTargetId::Opencode => {
            let pid = provider_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "缺少 OpenCode 供应商标识".to_string())?;
            let (base_url, api_key) = resolve_saved_opencode_probe_connection(pid)?;
            build_validated_spec(
                BatchSetupTargetId::Opencode,
                &base_url,
                (!api_key.is_empty()).then_some(api_key),
                ApiProtocol::Chat,
                AnthropicAuthMode::ApiKeyHeader,
                requested_model_id.to_string(),
            )
        }
        BatchSetupTargetId::Omp => {
            let pid = provider_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "缺少 omp 供应商标识".to_string())?;
            let (base_url, api, api_key) =
                crate::omp_config::resolve_omp_provider_probe_target(pid)
                    .map_err(|e| e.to_string())?;
            let protocol = match api.as_str() {
                "openai-responses" => ApiProtocol::Responses,
                "anthropic-messages" => ApiProtocol::Anthropic,
                _ => ApiProtocol::Chat,
            };
            build_validated_spec(
                BatchSetupTargetId::Omp,
                &base_url,
                api_key,
                protocol,
                AnthropicAuthMode::ApiKeyHeader,
                requested_model_id.to_string(),
            )
        }
        BatchSetupTargetId::Claude | BatchSetupTargetId::Codex | BatchSetupTargetId::Grokbuild => {
            let app_type = match target {
                BatchSetupTargetId::Claude => AppType::Claude,
                BatchSetupTargetId::Codex => AppType::Codex,
                BatchSetupTargetId::Grokbuild => AppType::GrokBuild,
                _ => unreachable!(),
            };
            let target_pid = match provider_id.map(str::trim).filter(|s| !s.is_empty()) {
                Some(id) => id.to_string(),
                None => state
                    .db
                    .get_current_provider(app_type.as_str())
                    .map_err(|_| "无法读取当前选中的供应商".to_string())?
                    .ok_or_else(|| "当前尚未选择激活的供应商".to_string())?,
            };
            let stored = state
                .db
                .get_provider_by_id(&target_pid, app_type.as_str())
                .map_err(|_| "无法读取供应商记录".to_string())?
                .ok_or_else(|| "未找到对应的已保存供应商".to_string())?;
            let resolved = ProviderCredentials::resolve(&state.db, app_type.as_str(), &stored)
                .map_err(|_| "无法解析已保存供应商的密钥凭据".to_string())?;

            extract_provider_probe_spec(*target, &app_type, &resolved, requested_model_id)
        }
    }
}

fn extract_provider_probe_spec(
    target: BatchSetupTargetId,
    app_type: &AppType,
    provider: &crate::provider::Provider,
    requested_model_id: &str,
) -> Result<ResolvedProbeSpec, String> {
    let settings = &provider.settings_config;
    let mut spec = match app_type {
        AppType::Claude => {
            let env = settings
                .get("env")
                .and_then(Value::as_object)
                .ok_or_else(|| "Claude 供应商配置缺少 env 字段".to_string())?;
            let base_url = env
                .get("ANTHROPIC_BASE_URL")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "官方登录账号请直接在客户端内使用".to_string())?;
            let auth_token = env
                .get("ANTHROPIC_AUTH_TOKEN")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let api_key_env = env
                .get("ANTHROPIC_API_KEY")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let (key, anthropic_auth) = if let Some(tok) = auth_token {
                (Some(tok.to_string()), AnthropicAuthMode::BearerToken)
            } else if let Some(k) = api_key_env {
                (Some(k.to_string()), AnthropicAuthMode::ApiKeyHeader)
            } else {
                (None, AnthropicAuthMode::ApiKeyHeader)
            };
            let model_id = if !requested_model_id.trim().is_empty() {
                requested_model_id.trim().to_string()
            } else {
                env.get("ANTHROPIC_MODEL")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "未指定模型 ID".to_string())?
                    .to_string()
            };
            build_validated_spec(
                target,
                base_url,
                key,
                ApiProtocol::Anthropic,
                anthropic_auth,
                model_id,
            )
        }
        AppType::Codex => {
            let config_text = settings
                .get("config")
                .and_then(Value::as_str)
                .ok_or_else(|| "Codex 供应商缺少 config 字段".to_string())?;
            let parsed: toml::Value = config_text
                .parse()
                .map_err(|_| "Codex config.toml 语法无效".to_string())?;
            let selected = parsed
                .get("model_provider")
                .and_then(toml::Value::as_str)
                .ok_or_else(|| "官方登录账号请直接在 Codex 内使用".to_string())?;
            let mp = parsed
                .get("model_providers")
                .and_then(|m| m.get(selected))
                .ok_or_else(|| "未找到对应的 model_providers 节点".to_string())?;
            let base_url = mp
                .get("base_url")
                .and_then(toml::Value::as_str)
                .ok_or_else(|| "Codex 供应商缺少 base_url".to_string())?;
            let protocol = match mp.get("wire_api").and_then(toml::Value::as_str) {
                Some("chat") => ApiProtocol::Chat,
                _ => ApiProtocol::Responses,
            };
            let api_key =
                crate::codex_config::extract_codex_api_key(settings.get("auth"), Some(config_text));
            let model_id = if !requested_model_id.trim().is_empty() {
                requested_model_id.trim().to_string()
            } else {
                parsed
                    .get("model")
                    .and_then(toml::Value::as_str)
                    .ok_or_else(|| "未指定模型 ID".to_string())?
                    .to_string()
            };
            build_validated_spec(
                target,
                base_url,
                api_key,
                protocol,
                AnthropicAuthMode::ApiKeyHeader,
                model_id,
            )
        }
        AppType::GrokBuild => {
            let config_text = settings
                .get("config")
                .and_then(Value::as_str)
                .ok_or_else(|| "Grok Build 供应商缺少 config 字段".to_string())?;
            let parsed: toml::Value = config_text
                .parse()
                .map_err(|_| "Grok Build config.toml 语法无效".to_string())?;
            let default_model = parsed
                .get("models")
                .and_then(|m| m.get("default"))
                .and_then(toml::Value::as_str);
            let effective_model = if !requested_model_id.trim().is_empty() {
                requested_model_id.trim()
            } else {
                default_model.ok_or_else(|| "未指定模型 ID".to_string())?
            };
            let entry = parsed
                .get("model")
                .and_then(|m| {
                    m.get(effective_model)
                        .or_else(|| default_model.and_then(|def| m.get(def)))
                })
                .ok_or_else(|| "未找到对应的 Grok Build 模型配置".to_string())?;
            let base_url = entry
                .get("base_url")
                .and_then(toml::Value::as_str)
                .ok_or_else(|| "缺少 base_url".to_string())?;
            let api_key = entry
                .get("api_key")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            build_validated_spec(
                target,
                base_url,
                api_key,
                ApiProtocol::Responses,
                AnthropicAuthMode::ApiKeyHeader,
                effective_model.to_string(),
            )
        }
        _ => Err("不支持的目标类型".to_string()),
    }?;
    if let Some(user_agent) = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.custom_user_agent_header().ok().flatten())
    {
        spec.user_agent = user_agent;
    }
    Ok(spec)
}

pub(crate) fn build_target_endpoint_url(
    target: BatchSetupTargetId,
    base_url: &str,
    protocol: ApiProtocol,
) -> Result<String, String> {
    if target == BatchSetupTargetId::Workbuddy {
        let normalized =
            normalize_workbuddy_base_url(base_url).map_err(|_| "服务地址无效".to_string())?;
        let mut url = normalized.base_url;
        let path = match url.path().trim_end_matches('/') {
            "" | "/" => "/chat/completions".to_string(),
            p => format!("{p}/chat/completions"),
        };
        url.set_path(&path);
        return Ok(url.to_string());
    }
    Ok(build_endpoint_url(base_url, protocol))
}

pub(crate) fn build_endpoint_url(base_url: &str, protocol: ApiProtocol) -> String {
    match protocol {
        ApiProtocol::Anthropic => {
            format!("{}/v1/messages", base_url.trim().trim_end_matches('/'))
        }
        ApiProtocol::Responses => {
            format!("{}/responses", strip_known_endpoints(base_url))
        }
        ApiProtocol::Chat => {
            format!("{}/chat/completions", strip_known_endpoints(base_url))
        }
    }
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
    base
}

fn is_loopback_url(raw: &str) -> bool {
    reqwest::Url::parse(raw)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .is_some_and(|host| matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]"))
}

fn build_probe_request(
    client: &Client,
    spec: &ResolvedProbeSpec,
) -> Result<reqwest::RequestBuilder, String> {
    let body = match spec.protocol {
        ApiProtocol::Anthropic => json!({
            "model": spec.model_id,
            "max_tokens": 1,
            "messages": [{ "role": "user", "content": "ping" }]
        }),
        ApiProtocol::Responses => json!({
            "model": spec.model_id,
            "input": "ping",
            "max_output_tokens": 16
        }),
        ApiProtocol::Chat => json!({
            "model": spec.model_id,
            "max_tokens": 1,
            "messages": [{ "role": "user", "content": "ping" }]
        }),
    };

    let mut req = client
        .post(&spec.url)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .header(header::USER_AGENT, &spec.user_agent);
    if spec.protocol == ApiProtocol::Anthropic {
        req = req.header("anthropic-version", "2023-06-01");
        if let Some(key) = &spec.api_key {
            req = match spec.anthropic_auth {
                AnthropicAuthMode::BearerToken => {
                    req.header("Authorization", format!("Bearer {key}"))
                }
                AnthropicAuthMode::ApiKeyHeader => req.header("x-api-key", key.as_str()),
            };
        }
    } else if let Some(key) = &spec.api_key {
        req = req.header("Authorization", format!("Bearer {key}"));
    }

    let bytes = serde_json::to_vec(&body).map_err(|_| "无法序列化探测请求".to_string())?;
    Ok(req.body(bytes))
}

fn is_json_content_type(value: &str) -> bool {
    let mime = value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if mime == "application/json" {
        return true;
    }
    let valid_name = |name: &str| {
        name.as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b))
    };
    mime.split_once('/').is_some_and(|(ty, subtype)| {
        valid_name(ty) && subtype.strip_suffix("+json").is_some_and(valid_name)
    })
}

fn nonempty_string(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn failed_status(status: &Value) -> bool {
    nonempty_string(status).is_some_and(|s| {
        ["failed", "failure", "error", "cancelled", "canceled"]
            .iter()
            .any(|v| s.eq_ignore_ascii_case(v))
    })
}

fn any_item(value: &Value, predicate: impl Fn(&Value) -> bool) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().any(predicate))
}

fn text_field(value: &Value, field: &str) -> bool {
    nonempty_string(&value[field]).is_some()
}

fn named_function_call(value: &Value) -> bool {
    text_field(value, "name") && value["arguments"].is_string()
}

fn chat_choice_has_output(choice: &Value) -> bool {
    let message = &choice["message"];
    text_field(choice, "text")
        || text_field(message, "content")
        || text_field(message, "refusal")
        || any_item(&message["content"], |part| match part["type"].as_str() {
            Some("text") => text_field(part, "text"),
            Some("refusal") => text_field(part, "refusal"),
            _ => false,
        })
        || named_function_call(&message["function_call"])
        || any_item(&message["tool_calls"], |tool| match tool["type"].as_str() {
            Some("function") => named_function_call(&tool["function"]),
            Some("custom") => {
                text_field(&tool["custom"], "name") && tool["custom"]["input"].is_string()
            }
            _ => false,
        })
}

fn responses_item_has_output(item: &Value) -> bool {
    match item["type"].as_str() {
        Some("message") => any_item(&item["content"], |part| match part["type"].as_str() {
            Some("output_text") => text_field(part, "text"),
            Some("refusal") => text_field(part, "refusal"),
            _ => false,
        }),
        Some("function_call") => named_function_call(item),
        Some("custom_tool_call") => text_field(item, "name") && item["input"].is_string(),
        Some(
            "web_search_call"
            | "file_search_call"
            | "computer_call"
            | "code_interpreter_call"
            | "image_generation_call"
            | "local_shell_call"
            | "mcp_call",
        ) => text_field(item, "id") && item["status"] == "completed",
        Some("reasoning") => {
            text_field(item, "encrypted_content")
                || any_item(&item["summary"], |part| {
                    part["type"] == "summary_text" && text_field(part, "text")
                })
        }
        _ => false,
    }
}

fn has_protocol_output(protocol: ApiProtocol, body: &Value) -> bool {
    match protocol {
        ApiProtocol::Chat => any_item(&body["choices"], chat_choice_has_output),
        ApiProtocol::Responses => {
            text_field(body, "output_text") || any_item(&body["output"], responses_item_has_output)
        }
        ApiProtocol::Anthropic => {
            any_item(&body["content"], |block| match block["type"].as_str() {
                Some("text") => text_field(block, "text"),
                Some("tool_use" | "server_tool_use") => {
                    text_field(block, "name") && block["input"].is_object()
                }
                Some("thinking") => text_field(block, "thinking"),
                Some("redacted_thinking") => text_field(block, "data"),
                _ => false,
            })
        }
    }
}

fn has_error_value(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Object(obj) => !obj.is_empty(),
        Value::Array(items) => !items.is_empty(),
        _ => true,
    }
}

fn error_code(value: &Value) -> Option<u16> {
    let code = if let Some(s) = nonempty_string(value) {
        s.parse().ok()?
    } else {
        u16::try_from(value.as_u64()?).ok()?
    };
    (400..=599).contains(&code).then_some(code)
}

fn classify_error_envelope(body: &Value) -> ProbeVerdict {
    let error = &body["error"];
    // Prefer the provider's structured reason over the gateway's wrapper code.
    // Only return local messages; error fields may contain credentials or HTML.
    for field in [
        &error["code"],
        &error["type"],
        &body["code"],
        &body["type"],
        error,
        &error["message"],
        &error["msg"],
        &body["message"],
        &body["msg"],
    ] {
        if let Some(code @ (401 | 402 | 403 | 429)) = error_code(field) {
            return classify_http_failure(code);
        }
        let Some(text) = nonempty_string(field) else {
            continue;
        };
        let text = text.to_ascii_lowercase().replace(['_', '-'], " ");
        if [
            "quota",
            "rate limit",
            "too many requests",
            "insufficient balance",
            "billing",
            "额度",
            "余额不足",
            "限流",
        ]
        .iter()
        .any(|hint| text.contains(hint))
        {
            return classify_http_failure(429);
        }
        if ["forbidden", "permission denied", "permission error"]
            .iter()
            .any(|hint| text.contains(hint))
        {
            return classify_http_failure(403);
        }
        if [
            "authentication",
            "unauthorized",
            "invalid api key",
            "incorrect api key",
            "invalid key",
            "bad key",
            "invalid token",
            "鉴权失败",
            "密钥无效",
        ]
        .iter()
        .any(|hint| text.contains(hint))
        {
            return classify_http_failure(401);
        }
    }
    (
        SavedModelProbeCategory::EndpointOrModelMismatch,
        "接口返回模型调用错误",
    )
}

fn validate_probe_response_body(protocol: ApiProtocol, bytes: &[u8]) -> ProbeVerdict {
    let Ok(body) = serde_json::from_slice::<Value>(bytes) else {
        return (
            SavedModelProbeCategory::EndpointOrModelMismatch,
            "响应为空、截断或不是有效 JSON",
        );
    };
    let valid_output = body.is_object() && has_protocol_output(protocol, &body);
    if has_error_value(&body["error"])
        || failed_status(&body["status"])
        || body["success"] == false
        || body["type"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("error"))
        || (!valid_output
            && error_code(&body["code"]).is_some()
            && (nonempty_string(&body["message"]).is_some()
                || nonempty_string(&body["msg"]).is_some()))
    {
        return classify_error_envelope(&body);
    }
    if valid_output {
        (SavedModelProbeCategory::Ok, "连接可用")
    } else {
        (
            SavedModelProbeCategory::EndpointOrModelMismatch,
            "响应结构不符合模型接口协议",
        )
    }
}

async fn classify_response(protocol: ApiProtocol, mut resp: reqwest::Response) -> ProbeVerdict {
    if resp.status().is_redirection() {
        let detail = match headers::redirect_blocker(&resp) {
            Some(headers::HeaderCode::DowngradeBlocked) => {
                "已阻止从 HTTPS 降级到 HTTP，请使用 HTTPS 接口地址（downgrade_blocked）"
            }
            Some(headers::HeaderCode::CrossOrigin) => {
                "已阻止跨源重定向，请核对接口地址（cross_origin）"
            }
            _ => "未跟随重定向，请填写最终接口地址",
        };
        return (SavedModelProbeCategory::EndpointOrModelMismatch, detail);
    }
    if !resp.status().is_success() {
        return classify_http_failure(resp.status().as_u16());
    }
    let mut types = resp.headers().get_all(header::CONTENT_TYPE).iter();
    if !types
        .next()
        .and_then(|v| v.to_str().ok())
        .is_some_and(is_json_content_type)
        || types.next().is_some()
    {
        return (
            SavedModelProbeCategory::EndpointOrModelMismatch,
            "接口返回非 JSON 内容（可能是网关登录页或错误页）",
        );
    }

    let oversized = (
        SavedModelProbeCategory::EndpointOrModelMismatch,
        "响应体超过 64 KiB 上限",
    );
    if resp
        .content_length()
        .is_some_and(|n| n > MAX_PROBE_BODY_BYTES as u64)
    {
        return oversized;
    }
    let mut body = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) if chunk.len() <= MAX_PROBE_BODY_BYTES - body.len() => {
                body.extend_from_slice(&chunk)
            }
            Ok(Some(_)) => return oversized,
            Ok(None) => return validate_probe_response_body(protocol, &body),
            Err(e) if e.is_timeout() => {
                return (SavedModelProbeCategory::NetworkUnreachable, "读取响应超时")
            }
            Err(_) => {
                return (
                    SavedModelProbeCategory::EndpointOrModelMismatch,
                    "响应体不完整或无法解码",
                )
            }
        }
    }
}

fn finish_probe(
    (category, detail): ProbeVerdict,
    http_status: Option<u16>,
    latency_ms: u64,
) -> SavedModelProbeResult {
    let ok = category == SavedModelProbeCategory::Ok;
    let message = match http_status {
        Some(_) if ok => format!("{detail} · {latency_ms}ms"),
        Some(status @ 200..=299) => format!("HTTP {status} 但{detail}"),
        Some(status) => format!("{detail} (HTTP {status})"),
        None => detail.to_string(),
    };
    SavedModelProbeResult {
        category,
        ok,
        latency_ms: Some(latency_ms),
        http_status,
        message,
        verified_at_ms: Some(chrono::Utc::now().timestamp_millis()),
        verification_stage: if ok {
            SavedModelVerificationStage::EndpointVerified
        } else {
            SavedModelVerificationStage::ConfiguredOnly
        },
    }
}

async fn execute_lightweight_probe(
    spec: ResolvedProbeSpec,
    resolved: Option<&ResolvedHeaders>,
) -> Result<SavedModelProbeResult, String> {
    let mut builder = Client::builder()
        .timeout(QUICK_PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none());
    if is_loopback_url(&spec.url) {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|_| "无法初始化网络探测客户端".to_string())?;
    let mut request = build_probe_request(&client, &spec)?
        .build()
        .map_err(|_| "invalid_input")?;
    if let Some(headers) = resolved {
        headers
            .attach(&spec.url, request.headers_mut())
            .map_err(|e| e.safe_code())?;
    }
    let start = Instant::now();
    let (verdict, status) = match client.execute(request).await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            (classify_response(spec.protocol, resp).await, Some(status))
        }
        Err(err) => {
            let detail = if err.is_timeout() {
                "请求超时（超过 12 秒未响应）"
            } else if err.is_connect() {
                "无法建立网络连接，请检查接口地址或代理"
            } else {
                "网络请求失败，请检查地址与 TLS 配置"
            };
            ((SavedModelProbeCategory::NetworkUnreachable, detail), None)
        }
    };
    Ok(finish_probe(
        verdict,
        status,
        start.elapsed().as_millis() as u64,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_outcome(
        verdict: ProbeVerdict,
        expected: SavedModelProbeCategory,
    ) -> SavedModelProbeResult {
        let result = finish_probe(verdict, Some(200), 5);
        assert_eq!(result.category, expected);
        let ok = expected == SavedModelProbeCategory::Ok;
        assert_eq!(result.ok, ok);
        let wire = serde_json::to_value(&result).unwrap();
        assert_eq!(wire["httpStatus"], 200);
        assert_eq!(
            wire["verificationStage"],
            if ok {
                "endpoint_verified"
            } else {
                "configured_only"
            }
        );
        assert!(wire["verifiedAtMs"].as_i64().unwrap() > 0);
        result
    }

    #[test]
    fn accepts_minimum_output_only_for_the_selected_protocol() {
        use ApiProtocol::{Anthropic, Chat, Responses};
        for (protocol, body) in [
            (Chat, json!({"choices":[{"message":{"content":"ok"}}]})),
            (
                Chat,
                json!({"choices":[{"message":{"content":"ok"}}], "error":false, "code":401, "msg":"metadata"}),
            ),
            (
                Responses,
                json!({"output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}], "error":null}),
            ),
            (Responses, json!({"output_text":"ok", "error":{}})),
            (
                Responses,
                json!({"output":[{"type":"function_call","name":"ping","arguments":"{}"}]}),
            ),
            (
                Responses,
                json!({"output":[{"type":"web_search_call","id":"ws_1","status":"completed",
                    "action":{"type":"search","query":"ping"}}]}),
            ),
            (Anthropic, json!({"content":[{"type":"text","text":"ok"}]})),
            (
                Anthropic,
                json!({"content":[{"type":"tool_use","id":"t","name":"ping","input":{}}]}),
            ),
            (
                Chat,
                json!({"choices":[{"message":{"content":null,"tool_calls":[{"type":"function","function":{"name":"ping","arguments":"{}"}}]}}]}),
            ),
        ] {
            assert_outcome(
                validate_probe_response_body(protocol, &serde_json::to_vec(&body).unwrap()),
                SavedModelProbeCategory::Ok,
            );
        }
    }

    #[test]
    fn rejects_empty_malformed_scalar_and_wrong_protocol_bodies() {
        use ApiProtocol::{Anthropic, Chat, Responses};
        for (protocol, bytes) in [
            (Chat, ""),
            (Responses, "{"),
            (Anthropic, "<html>private</html>"),
            (Chat, "[]"),
            (Responses, "null"),
            (Anthropic, r#""private""#),
            (Chat, "{}"),
            (Responses, "{}"),
            (Anthropic, "{}"),
            (Chat, r#"{"choices":[]}"#),
            (Chat, r#"{"choices":[{}]}"#),
            (Chat, r#"{"choices":[{"message":{}}]}"#),
            (
                Chat,
                r#"{"choices":[{"message":{"content":" ","tool_calls":[{}]}}]}"#,
            ),
            (Responses, r#"{"output":[null]}"#),
            (
                Responses,
                r#"{"object":"response","id":"r","status":"completed","output":[{}]}"#,
            ),
            (
                Responses,
                r#"{"output":[{"type":"message","content":[null]}]}"#,
            ),
            (Anthropic, r#"{"type":"message","id":"m","content":[null]}"#),
            (
                Anthropic,
                r#"{"content":[{"type":"text","text":""},{"type":"tool_use"}]}"#,
            ),
            (Chat, r#"{"choices":[null,{}]}"#),
            (Chat, r#"{"output":[{}]}"#),
            (Responses, r#"{"choices":[{}]}"#),
            (Responses, r#"{"object":"response","id":"r"}"#),
            (Responses, r#"{"output_text":" "}"#),
            (
                Responses,
                r#"{"object":"response","id":"","status":"completed","output":[]}"#,
            ),
            (Anthropic, r#"{"output_text":"ok"}"#),
            (Anthropic, r#"{"content":[],"type":"message","id":" "}"#),
        ] {
            let result = assert_outcome(
                validate_probe_response_body(protocol, bytes.as_bytes()),
                SavedModelProbeCategory::EndpointOrModelMismatch,
            );
            assert!(!result.message.contains("private"));
        }
    }

    #[test]
    fn classifies_wrapped_errors_without_exposing_gateway_text() {
        use SavedModelProbeCategory::{
            EndpointOrModelMismatch, QuotaExhausted, RemoteForbidden, RemoteUnauthorized,
        };
        for (body, category) in [
            (
                json!({"error":{"type":"authentication_error","message":"invalid api key sk-private"}}),
                RemoteUnauthorized,
            ),
            (
                json!({"error":{"code":"insufficient_quota"}}),
                QuotaExhausted,
            ),
            (
                json!({"code":403,"error":{"code":"insufficient_quota"}}),
                QuotaExhausted,
            ),
            (
                json!({"success":false,"code":401,"message":"bad key"}),
                RemoteUnauthorized,
            ),
            (json!({"code":"403","msg":"sk-private"}), RemoteForbidden),
            (json!({"code":429,"message":"sk-private"}), QuotaExhausted),
            (
                json!({"code":404,"msg":"<html>sk-private</html>"}),
                EndpointOrModelMismatch,
            ),
            (
                json!({"choices":[{}],"error":"invalid_api_key sk-private"}),
                RemoteUnauthorized,
            ),
            (
                json!({"choices":[{}],"success":false}),
                EndpointOrModelMismatch,
            ),
            (
                json!({"output_text":"ok","status":"failed"}),
                EndpointOrModelMismatch,
            ),
            (
                json!({"type":"error","content":[{}]}),
                EndpointOrModelMismatch,
            ),
        ] {
            for protocol in [
                ApiProtocol::Chat,
                ApiProtocol::Responses,
                ApiProtocol::Anthropic,
            ] {
                let result = assert_outcome(
                    validate_probe_response_body(protocol, &serde_json::to_vec(&body).unwrap()),
                    category,
                );
                assert!(!result.message.contains("sk-private"));
                assert!(!result.message.contains("<html>"));
            }
        }
    }

    #[tokio::test]
    async fn redirect_diagnostics_never_include_the_location_or_echoed_secrets() {
        use reqwest::ResponseBuilderExt;
        for (location, reason) in [
            ("http://api.invalid/next", "downgrade_blocked"),
            ("//other.invalid/next", "cross_origin"),
            ("https://api.invalid:444/next", "cross_origin"),
            ("/next", "未跟随重定向"),
        ] {
            let response = http::Response::builder()
                .url(
                    "https://api.invalid/v1?key=original-secret"
                        .parse()
                        .unwrap(),
                )
                .status(307)
                .header(header::LOCATION, format!("{location}?key=query-secret"))
                .body("echoed-header-secret")
                .unwrap();
            let verdict = classify_response(ApiProtocol::Responses, response.into()).await;
            let result = finish_probe(verdict, Some(307), 1);
            assert!(!result.ok);
            assert!(result.message.contains(reason));
            let wire = serde_json::to_string(&result).unwrap();
            assert!(!wire.contains("secret") && !wire.contains(".invalid"));
        }
    }

    #[tokio::test]
    async fn requires_a_json_media_type_even_with_http_200() {
        for content_type in [
            None,
            Some("text/plain"),
            Some("text/html"),
            Some("fake+json"),
        ] {
            let mut resp = http::Response::builder();
            if let Some(value) = content_type {
                resp = resp.header(header::CONTENT_TYPE, value);
            }
            let body = if content_type == Some("text/html") {
                "<html>private login</html>"
            } else {
                r#"{"choices":[{"message":{"content":"ok"}}]}"#
            };
            let result = assert_outcome(
                classify_response(ApiProtocol::Chat, resp.body(body).unwrap().into()).await,
                SavedModelProbeCategory::EndpointOrModelMismatch,
            );
            assert!(result.message.contains("接口返回非 JSON 内容"));
            assert!(!result.message.contains("private login"));
        }
        for content_type in [
            "Application/JSON; charset=utf-8",
            "application/vnd.gateway+JSON; charset=UTF-8",
        ] {
            let resp = http::Response::builder()
                .header(header::CONTENT_TYPE, content_type)
                .body(r#"{"choices":[{"message":{"content":"ok"}}]}"#)
                .unwrap();
            assert_outcome(
                classify_response(ApiProtocol::Chat, resp.into()).await,
                SavedModelProbeCategory::Ok,
            );
        }
    }

    #[tokio::test]
    async fn bounds_streamed_bodies_even_when_the_first_64_kib_is_valid_json() {
        let mut exact = br#"{"choices":[{"message":{"content":"ok"}}]}"#.to_vec();
        exact.resize(MAX_PROBE_BODY_BYTES, b' ');
        for oversized in [false, true] {
            let mut chunks = vec![Ok::<_, std::io::Error>(exact.clone())];
            if oversized {
                chunks.push(Ok(vec![b' ']));
            }
            let stream = reqwest::Body::wrap_stream(futures::stream::iter(chunks));
            let resp = http::Response::builder()
                .header(header::CONTENT_TYPE, "application/json")
                .body(stream)
                .unwrap();
            let verdict = classify_response(ApiProtocol::Chat, resp.into()).await;
            if oversized {
                assert!(
                    assert_outcome(verdict, SavedModelProbeCategory::EndpointOrModelMismatch)
                        .message
                        .contains("64 KiB")
                );
            } else {
                assert_outcome(verdict, SavedModelProbeCategory::Ok);
            }
        }
    }

    #[test]
    fn request_has_one_json_content_type_user_agent_and_protocol_auth() {
        use AnthropicAuthMode::{ApiKeyHeader, BearerToken};
        let client = Client::builder().no_proxy().build().unwrap();
        for (protocol, mode) in [
            (ApiProtocol::Chat, ApiKeyHeader),
            (ApiProtocol::Responses, ApiKeyHeader),
            (ApiProtocol::Anthropic, ApiKeyHeader),
            (ApiProtocol::Anthropic, BearerToken),
        ] {
            let spec = ResolvedProbeSpec {
                url: "https://example.test".into(),
                api_key: Some("test-key".into()),
                user_agent: header::HeaderValue::from_static(DEFAULT_USER_AGENT),
                protocol,
                anthropic_auth: mode,
                model_id: "test-model".into(),
            };
            let req = build_probe_request(&client, &spec)
                .unwrap()
                .build()
                .unwrap();
            let headers = req.headers();
            assert_eq!(headers.get_all(header::CONTENT_TYPE).iter().count(), 1);
            assert_eq!(headers[header::CONTENT_TYPE], "application/json");
            assert_eq!(headers[header::ACCEPT], "application/json");
            assert_eq!(
                headers[header::USER_AGENT],
                concat!("FyAgent/", env!("CARGO_PKG_VERSION"))
            );
            if protocol == ApiProtocol::Anthropic {
                assert_eq!(headers["anthropic-version"], "2023-06-01");
            }
            if protocol == ApiProtocol::Anthropic && mode == ApiKeyHeader {
                assert_eq!(headers["x-api-key"], "test-key");
            } else {
                assert_eq!(headers[header::AUTHORIZATION], "Bearer test-key");
            }
            let body: Value =
                serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
            assert_eq!(body["model"], "test-model");
        }
    }

    #[test]
    fn saved_provider_user_agent_takes_precedence_over_the_default() {
        let provider = serde_json::from_value(json!({
            "id": "test", "name": "test",
            "settingsConfig": {"env": {"ANTHROPIC_BASE_URL": "https://example.test"}},
            "meta": {"customUserAgent": "CustomGateway/1"}
        }))
        .unwrap();
        let spec = extract_provider_probe_spec(
            BatchSetupTargetId::Claude,
            &AppType::Claude,
            &provider,
            "test",
        )
        .unwrap();
        let client = Client::builder().no_proxy().build().unwrap();
        let req = build_probe_request(&client, &spec)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(req.headers().get_all(header::USER_AGENT).iter().count(), 1);
        assert_eq!(req.headers()[header::USER_AGENT], "CustomGateway/1");
    }

    #[test]
    fn review501_remote_denials_are_distinct_and_preserve_transport_status() {
        let reports = [401, 403].map(|status| {
            let failure = finish_probe(classify_http_failure(status), Some(status), 42);
            let dto = serde_json::to_value(failure).unwrap();
            assert_eq!(dto["httpStatus"], status);
            assert_eq!(dto["verificationStage"], "configured_only");
            assert_eq!(dto["ok"], false);
            dto["category"].clone()
        });
        assert_eq!(
            json!(reports),
            json!(["remote_unauthorized", "remote_forbidden"])
        );
        assert!(serde_json::from_value::<SavedModelProbeCategory>(json!("invalid_key")).is_ok());
    }

    #[test]
    fn classifies_non_success_http_statuses() {
        assert_eq!(
            classify_http_failure(401).0,
            SavedModelProbeCategory::RemoteUnauthorized
        );
        assert_eq!(
            classify_http_failure(403).0,
            SavedModelProbeCategory::RemoteForbidden
        );
        assert_eq!(
            classify_http_failure(402).0,
            SavedModelProbeCategory::QuotaExhausted
        );
        assert_eq!(
            classify_http_failure(429).0,
            SavedModelProbeCategory::QuotaExhausted
        );
        assert_eq!(
            classify_http_failure(404).0,
            SavedModelProbeCategory::EndpointOrModelMismatch
        );
        assert_eq!(
            classify_http_failure(502).0,
            SavedModelProbeCategory::NetworkUnreachable
        );
    }

    #[test]
    fn builds_exact_client_probe_urls_and_enforces_url_safety_guards() {
        assert_eq!(
            build_endpoint_url("https://open.bigmodel.cn/api/paas/v4/", ApiProtocol::Chat),
            "https://open.bigmodel.cn/api/paas/v4/chat/completions"
        );
        assert_eq!(
            build_endpoint_url(
                "https://ark.cn-beijing.volces.com/api/v3",
                ApiProtocol::Responses
            ),
            "https://ark.cn-beijing.volces.com/api/v3/responses"
        );
        // DeepSeek Codex/GrokBuild root responses URL is NOT forced to /v1
        assert_eq!(
            build_endpoint_url("https://api.deepseek.com", ApiProtocol::Responses),
            "https://api.deepseek.com/responses"
        );
        // Claude Code joins /v1/messages directly without collapsing /v1
        assert_eq!(
            build_endpoint_url("https://api.deepseek.com/anthropic", ApiProtocol::Anthropic),
            "https://api.deepseek.com/anthropic/v1/messages"
        );
        assert_eq!(
            build_endpoint_url("https://gateway.example/v1", ApiProtocol::Anthropic),
            "https://gateway.example/v1/v1/messages"
        );
        // Reject query/userinfo URLs and tool-only coding plan endpoints
        assert!(build_validated_spec(
            BatchSetupTargetId::Codex,
            "https://api.example.com/v1?leak=1",
            Some("sk-test".to_string()),
            ApiProtocol::Responses,
            AnthropicAuthMode::ApiKeyHeader,
            "gpt-5".to_string(),
        )
        .is_err());
        assert!(build_validated_spec(
            BatchSetupTargetId::Opencode,
            "https://coding.dashscope.aliyuncs.com/v1",
            Some("sk-sp-123456".to_string()),
            ApiProtocol::Chat,
            AnthropicAuthMode::ApiKeyHeader,
            "qwen3-coder-plus".to_string(),
        )
        .is_err());
    }
}
