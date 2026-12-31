//! 请求转发器
//!
//! 负责将请求转发到上游Provider，支持故障转移

use super::hyper_client::{ProxyResponse, MAX_RESPONSE_BODY_BYTES};
use super::{
    body_filter::filter_private_params_with_whitelist,
    content_encoding::{decompress_body_with_limit, get_content_encoding},
    error::*,
    failover_switch::FailoverSwitchManager,
    json_canonical::{canonicalize_value, short_value_hash},
    log_codes::fwd as log_fwd,
    opaque_state_rectifier::{
        detect_opaque_state_rejection, rectify_opaque_state, OpaqueStateRejection,
    },
    provider_router::ProviderRouter,
    providers::{
        codex_chat_history::CodexChatHistoryStore, gemini_shadow::GeminiShadowStore, get_adapter,
        AuthInfo, AuthStrategy, ProviderAdapter, ProviderType,
    },
    thinking_budget_rectifier::{rectify_thinking_budget, should_rectify_thinking_budget},
    thinking_rectifier::{
        normalize_thinking_type, rectify_anthropic_request, should_rectify_thinking_signature,
    },
    types::{CopilotOptimizerConfig, OptimizerConfig, ProxyStatus, RectifierConfig},
    ProxyError,
};
use crate::commands::{CodexOAuthState, CopilotAuthState, ManagedAuthState, XaiOAuthState};
use crate::proxy::providers::codex_oauth_auth::CodexOAuthManager;
use crate::proxy::providers::copilot_auth::CopilotAuthManager;
use crate::proxy::providers::xai_oauth_auth::XaiOAuthManager;
use crate::services::change_snapshot::byok;
use crate::services::managed_auth::{AccessMaterial, ManagedAuthCoreError, ManagedAuthProvider};
use crate::{
    app_config::AppType,
    provider::{LocalProxyRequestOverrides, Provider},
};
use bytes::Bytes;
use futures::StreamExt;
use http::Extensions;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::RwLock;

mod accounting;
mod auth;
mod backup;
mod dispatch;
mod endpoints;
mod headers;
mod identity;
mod request_body;
mod response;
mod retry;
mod routing;

#[cfg(test)]
use super::{error_mapper, providers};
use accounting::{
    build_retryable_failure_log, build_terminal_failure_log, extract_error_message,
    refresh_success_rate, summarize_proxy_error,
};
use auth::{
    codex_bearer_access_token, refresh_managed_proxy_token,
    reject_proxy_placeholder_for_managed_account_upstream, validate_codex_official_authorization,
};
use dispatch::map_reqwest_send_error;
use endpoints::*;
use identity::{
    apply_local_proxy_header_overrides, conversation_fingerprint,
    is_codex_client_fingerprint_header, is_opencode_upstream, native_session_header,
    pick_opencode_session, should_preserve_exact_header_case, CLAUDE_CODE_USER_AGENT,
};
use request_body::is_streaming_request;

pub struct ForwardResult {
    pub response: ProxyResponse,
    pub provider: Provider,
    pub claude_api_format: Option<String>,
    /// 实际发往上游的模型名（路由接管/模型映射后的真值）。
    ///
    /// usage 归因不能依赖 ctx.request_model（映射前的客户端别名）：上游响应
    /// 缺失 model 或回显别名时，接管流量会被记成 claude-* 并按其定价计费。
    pub outbound_model: Option<String>,
    /// 活跃连接 RAII guard：随响应一起流转到 response_processor / handle_claude_transform，
    /// 最终被 move 进流式 body future（或非流式响应作用域），覆盖整个响应生命周期。
    pub(crate) connection_guard: Option<ActiveConnectionGuard>,
}

pub struct ForwardError {
    pub error: ProxyError,
    pub provider: Option<Provider>,
}

/// 活跃连接 RAII guard
///
/// 构造时把 `ProxyStatus.active_connections` +1；Drop 时在 tokio runtime 上调度
/// 一个异步任务执行 -1，从而支持把 guard move 进流式 body future（stream 自然结束
/// 时 guard 与 future 一起 drop）。
///
/// 设计动机：之前在 `forward_with_retry` 出口处同步 -1，但流式响应的 body 实际
/// 在 `create_logged_passthrough_stream` 内还会继续 yield 字节流，导致 UI 的
/// `active_connections` 计数过早归零。RAII guard 让"减量"由 Rust 类型系统驱动，
/// 不需要每条出口路径都手动调用。
pub(crate) struct ActiveConnectionGuard {
    status: Arc<RwLock<ProxyStatus>>,
}

impl ActiveConnectionGuard {
    pub(crate) async fn acquire(status: Arc<RwLock<ProxyStatus>>) -> Self {
        {
            let mut s = status.write().await;
            s.active_connections = s.active_connections.saturating_add(1);
        }
        Self { status }
    }
}

impl Drop for ActiveConnectionGuard {
    fn drop(&mut self) {
        // Drop 不能 await：把减量操作调度到 tokio runtime
        let status = self.status.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut s = status.write().await;
                s.active_connections = s.active_connections.saturating_sub(1);
            });
        }
        // 没有 runtime 时静默丢失计数（仅 UI 展示用，可接受最终一致性）
    }
}

pub struct RequestForwarder {
    // WorkBuddy speaks the Codex wire protocol, but has a distinct consent scope.
    workbuddy_subscription: bool,
    header_context: Option<(
        Arc<crate::database::Database>,
        crate::services::provider::headers::HeaderContext,
    )>,
    /// 共享的 ProviderRouter（持有熔断器状态）
    router: Arc<ProviderRouter>,
    status: Arc<RwLock<ProxyStatus>>,
    current_providers: Arc<RwLock<std::collections::HashMap<String, (String, String)>>>,
    gemini_shadow: Arc<GeminiShadowStore>,
    codex_chat_history: Arc<CodexChatHistoryStore>,
    /// 故障转移切换管理器
    failover_manager: Arc<FailoverSwitchManager>,
    /// AppHandle，用于发射事件和更新托盘
    app_handle: Option<tauri::AppHandle>,
    /// 请求开始时的"当前供应商 ID"（用于判断是否需要同步 UI/托盘）
    current_provider_id_at_start: String,
    /// 代理会话 ID（用于 Gemini Native shadow replay）
    session_id: String,
    /// Session ID 是否由客户端提供；生成值不能作为上游缓存身份。
    session_client_provided: bool,
    /// 整流器配置
    rectifier_config: RectifierConfig,
    /// 优化器配置
    optimizer_config: OptimizerConfig,
    /// Copilot 优化器配置
    copilot_optimizer_config: CopilotOptimizerConfig,
    /// 非流式请求超时（秒）
    non_streaming_timeout: std::time::Duration,
    /// 流式请求响应头等待超时（秒）
    streaming_first_byte_timeout: std::time::Duration,
    /// 单个客户端请求最多尝试的 provider 数。
    ///
    /// 由 `AppProxyConfig.max_retries` (UI: "请求失败时的重试次数, 0-10") 派生：
    /// `max_attempts = max_retries + 1`，所以 max_retries=0 表示仅尝试一家、
    /// max_retries=3（默认）表示最多 4 家。loop 同时受 providers.len() 自然限制。
    max_attempts: usize,
    /// Stack 模型的请求（`mode::stack`）：挂在结构体上，整流器重试再次调用 `forward()` 时照样
    /// 生效。见 [`Self::routing_state_enabled`]。
    stack_request: bool,
}

impl RequestForwarder {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        router: Arc<ProviderRouter>,
        non_streaming_timeout: u64,
        status: Arc<RwLock<ProxyStatus>>,
        current_providers: Arc<RwLock<std::collections::HashMap<String, (String, String)>>>,
        gemini_shadow: Arc<GeminiShadowStore>,
        codex_chat_history: Arc<CodexChatHistoryStore>,
        failover_manager: Arc<FailoverSwitchManager>,
        app_handle: Option<tauri::AppHandle>,
        current_provider_id_at_start: String,
        session_id: String,
        session_client_provided: bool,
        streaming_first_byte_timeout: u64,
        _streaming_idle_timeout: u64,
        rectifier_config: RectifierConfig,
        optimizer_config: OptimizerConfig,
        copilot_optimizer_config: CopilotOptimizerConfig,
        max_retries: u32,
    ) -> Self {
        // max_retries 是「失败后重试次数」语义，attempt 上限 = retries + 1。
        // saturating_add 防止 u32::MAX + 1 溢出。
        let max_attempts = (max_retries as usize).saturating_add(1);
        Self {
            workbuddy_subscription: false,
            header_context: None,
            router,
            status,
            current_providers,
            gemini_shadow,
            codex_chat_history,
            failover_manager,
            app_handle,
            current_provider_id_at_start,
            session_id,
            session_client_provided,
            rectifier_config,
            optimizer_config,
            copilot_optimizer_config,
            non_streaming_timeout: std::time::Duration::from_secs(non_streaming_timeout),
            streaming_first_byte_timeout: std::time::Duration::from_secs(
                streaming_first_byte_timeout,
            ),
            max_attempts,
            stack_request: false,
        }
    }

    pub(super) fn for_workbuddy(mut self) -> Self {
        self.workbuddy_subscription = true;
        self
    }

    pub(crate) fn with_header_context(
        mut self,
        db: Arc<crate::database::Database>,
        context: crate::services::provider::headers::HeaderContext,
    ) -> Self {
        self.header_context = Some((db, context));
        self
    }

    /// 标记为 Stack 模型的请求。
    pub fn stack_request(mut self, stack_request: bool) -> Self {
        self.stack_request = stack_request;
        self
    }

    /// 这个请求读写路由状态吗：熔断器（许可、结果、健康度）、「正在使用」、代理统计
    /// （总数、成功率、故障转移次数、最近错误、活跃连接）、故障转移切换。Stack 模型的请求
    /// 和普通路由完全分开，一律不碰；只有用量日志照常按供应商记。以后新增路由状态也先问它。
    fn routing_state_enabled(&self) -> bool {
        !self.stack_request
    }

    /// 请求体里的模型名已经是这家的上游名（Stack 模型的请求）：不按角色映射、不换成行里配置
    /// 的模型。以后新增模型改写也先问它。
    fn keeps_resolved_model(&self) -> bool {
        self.stack_request
    }

    /// 转发请求（带故障转移）
    ///
    /// 这是 thin wrapper：在客户端请求维度记一次 `total_requests` / 调整
    /// `active_connections` / 刷新 `last_request_at`，无论 inner 走哪条出口路径，
    /// 出口处都会把 `active_connections` 回收。Per-attempt 维度（成功/失败/熔断
    /// 等）仍由 inner 内自行更新 `success_requests` / `failed_requests`。
    #[allow(clippy::too_many_arguments)]
    pub async fn forward_with_retry(
        &self,
        app_type: &AppType,
        method: http::Method,
        endpoint: &str,
        body: Value,
        headers: axum::http::HeaderMap,
        extensions: Extensions,
        providers: Vec<Provider>,
    ) -> Result<ForwardResult, ForwardError> {
        if !self.routing_state_enabled() {
            return self
                .forward_with_retry_inner(
                    app_type, method, endpoint, body, headers, extensions, providers,
                )
                .await;
        }
        let guard = ActiveConnectionGuard::acquire(self.status.clone()).await;
        {
            let mut s = self.status.write().await;
            s.total_requests = s.total_requests.saturating_add(1);
            s.last_request_at = Some(chrono::Utc::now().to_rfc3339());
        }
        let result = self
            .forward_with_retry_inner(
                app_type, method, endpoint, body, headers, extensions, providers,
            )
            .await;
        // 把 guard 注入到 Ok 结果，让它随响应一起流转到 response_processor，
        // 在流式 body 的 future 内才真正 drop。
        // Err 路径：guard 在函数 scope 内随返回值落地时自动 drop。
        result.map(|mut fr| {
            fr.connection_guard = Some(guard);
            fr
        })
    }

    // A complete transport is not a completed Responses result. A stream of
    // bytes, a pending job or an unrelated protocol has no terminal evidence.
    pub(crate) async fn checked_text_reply(
        response: ProxyResponse,
        request: &Value,
    ) -> Result<ProxyResponse, ProxyError> {
        let invalid = || ProxyError::ForwardFailed("尚未收到可核对的完整答复".to_owned());
        let status = response.status();
        if status != http::StatusCode::OK || !response.is_json() {
            return Err(invalid());
        }
        let headers = response.headers().clone();
        let bytes = response.bytes_with_limit(MAX_RESPONSE_BODY_BYTES).await?;
        let value = serde_json::from_slice::<Value>(&bytes).map_err(|_| invalid())?;
        let model = request["model"].as_str().ok_or_else(invalid)?;
        let same_model = value["model"].as_str().is_some_and(|returned| {
            returned == model
                || returned
                    .strip_prefix(model)
                    .and_then(|s| s.strip_prefix('-'))
                    .is_some_and(|date| chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok())
        });
        if value["object"] != "response"
            || value["status"] != "completed"
            || !value["error"].is_null()
            || !same_model
            || !value["id"].as_str().is_some_and(|s| !s.is_empty())
            || !value["output"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["type"] == "message"
                        && row["role"] == "assistant"
                        && row["content"].as_array().is_some_and(|content| {
                            content.iter().any(|part| {
                                (part["type"] == "output_text" && part["text"].is_string())
                                    || (part["type"] == "refusal" && part["refusal"].is_string())
                            })
                        })
                })
            })
        {
            return Err(invalid());
        }
        Ok(ProxyResponse::buffered(status, headers, bytes))
    }
}

pub(super) fn log_retryable_failure(
    app_type_str: &str,
    provider_name: &str,
    attempted_providers: usize,
    total_providers: usize,
    error: &ProxyError,
) {
    let (log_code, log_message) =
        build_retryable_failure_log(provider_name, attempted_providers, total_providers, error);
    log::warn!("[{app_type_str}] [{log_code}] {log_message}");
}

/// Route and client identity resolved before consuming the mapped request body.
struct UpstreamRoute {
    base_url: String,
    url: String,
    effective_endpoint: String,
    resolved_claude_api_format: Option<String>,
    needs_transform: bool,
    is_copilot: bool,
    copilot_optimization: Option<(
        super::copilot_optimizer::CopilotClassification,
        Option<String>,
        Option<String>,
    )>,
    opencode_conversation_fingerprint: Option<String>,
    codex_responses_to_chat: bool,
    codex_responses_to_anthropic: bool,
    codex_official_auth_passthrough: bool,
    codex_stack_request: bool,
    codex_impersonate_claude_code: bool,
}

struct UpstreamPayload {
    filtered_body: Value,
    outbound_model: Option<String>,
    codex_anthropic_one_m: bool,
    request_is_streaming: bool,
    force_identity_encoding: bool,
}

struct UpstreamAuth {
    auth_headers: Vec<(http::HeaderName, http::HeaderValue)>,
    codex_oauth_session_headers: Vec<(http::HeaderName, http::HeaderValue)>,
    managed_access: Option<AccessMaterial>,
    log_secrets: Vec<String>,
}

struct WireRequest {
    ordered_headers: http::HeaderMap,
    body_bytes: Vec<u8>,
    managed_access: Option<AccessMaterial>,
    log_secrets: Vec<String>,
}

// Test-only I/O seam: the real listener, router, translators and credential
// resolver run unchanged; only the OS vault and vendor network are synthetic.
// The map is keyed by fixture Provider ID and is absent from production builds.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct XaiIntegrationFixture {
    pub auth: std::sync::Arc<
        crate::services::managed_auth::ManagedAuthService<
            crate::services::secret::MemorySecretBackend,
        >,
    >,
    pub upstream: String,
}

#[cfg(test)]
fn xai_integration_fixtures(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, XaiIntegrationFixture>> {
    static FIXTURES: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, XaiIntegrationFixture>>,
    > = std::sync::OnceLock::new();
    FIXTURES.get_or_init(Default::default)
}

#[cfg(test)]
pub(crate) fn set_xai_integration_fixture(id: &str, fixture: Option<XaiIntegrationFixture>) {
    let mut fixtures = xai_integration_fixtures().lock().expect("fixture lock");
    match fixture {
        Some(value) => {
            fixtures.insert(id.into(), value);
        }
        None => {
            fixtures.remove(id);
        }
    }
}

#[cfg(test)]
fn xai_integration_fixture(id: &str) -> Option<XaiIntegrationFixture> {
    xai_integration_fixtures()
        .lock()
        .expect("fixture lock")
        .get(id)
        .cloned()
}

#[cfg(test)]
mod tests;
