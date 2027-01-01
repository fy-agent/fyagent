use super::*;
use crate::database::Database;
use crate::provider::LocalProxyRequestOverrides;
use axum::http::header::{HeaderValue, ACCEPT};
use axum::http::HeaderMap;
use bytes::Bytes;
use http::StatusCode;
use serde_json::json;
use std::collections::HashMap;
use std::time::Duration;

use super::accounting::summarize_text_for_log;
use super::auth::build_codex_oauth_session_headers;
use super::request_body::{
    apply_local_proxy_body_overrides, codex_anthropic_cache_config, prepare_upstream_request_body,
    prepare_xai_native_responses_request, prepend_claude_code_system_prompt,
    should_force_identity_encoding, CLAUDE_CODE_SYSTEM_IDENTITY,
};
use super::response::{
    codex_anthropic_error_envelope_message, inspect_responses_json_document,
    inspect_responses_start_event, responses_error_envelope_message,
};

/// 一次请求结束后留下的记账：代理统计、「正在使用」、熔断器。每条出口路径各断言一次，
/// 锁住成功、失败、不计入熔断三种收尾对路由状态的影响。
mod bookkeeping;
mod codex_stack;
mod endpoints;
mod failures;
mod media;
mod overrides;
mod responses;
mod sessions;

fn test_provider_with_type(provider_type: Option<&str>) -> Provider {
    Provider {
        id: "provider-1".to_string(),
        name: "Provider 1".to_string(),
        settings_config: json!({}),
        website_url: None,
        category: None,
        created_at: None,
        sort_index: None,
        notes: None,
        meta: provider_type.map(|value| crate::provider::ProviderMeta {
            provider_type: Some(value.to_string()),
            ..Default::default()
        }),
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    }
}

fn test_forwarder(
    non_streaming_timeout: Duration,
    streaming_first_byte_timeout: Duration,
) -> RequestForwarder {
    let db = Arc::new(Database::memory().expect("memory db"));

    RequestForwarder {
        workbuddy_subscription: false,
        header_context: None,
        router: Arc::new(ProviderRouter::new(db.clone())),
        status: Arc::new(RwLock::new(ProxyStatus::default())),
        current_providers: Arc::new(RwLock::new(HashMap::new())),
        gemini_shadow: Arc::new(GeminiShadowStore::new()),
        codex_chat_history: Arc::new(CodexChatHistoryStore::default()),
        failover_manager: Arc::new(FailoverSwitchManager::new()),
        app_handle: None,
        current_provider_id_at_start: String::new(),
        session_id: String::new(),
        session_client_provided: false,
        rectifier_config: RectifierConfig::default(),
        optimizer_config: OptimizerConfig::default(),
        copilot_optimizer_config: CopilotOptimizerConfig::default(),
        non_streaming_timeout,
        streaming_first_byte_timeout,
        max_attempts: 1,
        stack_request: false,
    }
}

fn body_with_image(model: &str) -> Value {
    json!({
        "model": model,
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    })
}

/// Codex Stack 请求的转发改写：身份头、模型名、托管 web_search。
/// 在本机一个空闲端口上起假上游 `app`，返回它的地址。
async fn serve_upstream(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind upstream");
    let addr = listener.local_addr().expect("upstream address");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve upstream");
    });
    format!("http://{addr}")
}
