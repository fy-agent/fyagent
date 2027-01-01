#![cfg(test)]
//! Stack 模型的入口：解不出来的带前缀 id 按客户端协议报错，不回落到默认路由；
//! `/v1/models` 按请求方返回各自的形状。
use super::*;
use crate::database::Database;
use std::sync::Arc;

fn proxy_state() -> ProxyState {
    ProxyState::for_test(Arc::new(Database::memory().expect("memory db")))
}

fn post(path: &str, model: &str) -> axum::extract::Request {
    axum::http::Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            json!({ "model": model, "messages": [], "input": [] }).to_string(),
        ))
        .unwrap()
}

async fn json_of(response: axum::response::Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn unresolvable_stacked_ids_are_rejected_in_the_clients_protocol() {
    // 名单为空、没有任何供应商：回落到默认路由的话会报「没有供应商」，而不是 400。
    let state = proxy_state();

    let response = handle_messages(
        State(state.clone()),
        post("/v1/messages", "ccs-claude-kimi--kimi-k3"),
    )
    .await
    .expect("response");
    let (status, body) = json_of(response).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["type"], "error");
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("ccs-claude-kimi--kimi-k3"));

    for response in [
        handle_responses(
            State(state.clone()),
            post("/v1/responses", "ccs-kimi/kimi-k3"),
        )
        .await
        .expect("responses"),
        handle_responses_compact(
            State(state.clone()),
            post("/v1/responses/compact", "ccs-kimi/kimi-k3"),
        )
        .await
        .expect("compact"),
        handle_chat_completions(
            State(state.clone()),
            post("/v1/chat/completions", "ccs-kimi/kimi-k3"),
        )
        .await
        .expect("chat"),
    ] {
        let (status, body) = json_of(response).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["type"], "invalid_request_error");
        assert_eq!(body["error"]["code"], "model_not_found");
    }

    // 普通模型名照旧走代理路由（这里没有供应商，所以是路由那边的错误）。
    let routed = handle_messages(
        State(state.clone()),
        post("/v1/messages", "claude-sonnet-5"),
    )
    .await;
    assert!(routed.is_err());
    let routed = handle_grokbuild_responses(
        State(state),
        post("/grokbuild/v1/responses", "ccs-kimi/kimi-k3"),
    )
    .await;
    assert!(routed.is_err(), "Grok Build model ids are not decoded");
}

#[tokio::test]
async fn stacked_requests_go_to_one_provider_without_failover_timeouts() {
    let state = proxy_state();
    // 应用开了故障转移、配了很短的超时，队列里还有别家。
    let mut config = state.db.get_proxy_config_for_app("claude").await.unwrap();
    config.auto_failover_enabled = true;
    config.max_retries = 3;
    config.non_streaming_timeout = 1;
    config.streaming_first_byte_timeout = 1;
    config.streaming_idle_timeout = 1;
    state.db.update_proxy_config_for_app(config).await.unwrap();
    let kimi = crate::provider::Provider::with_id(
        "kimi".to_string(),
        "Kimi".to_string(),
        json!({ "env": { "ANTHROPIC_MODEL": "kimi-k3" } }),
        None,
    );
    let target = crate::mode::stack::StackTarget {
        provider: kimi,
        upstream_model: "kimi-k3".to_string(),
        original_model: "ccs-claude-kimi--kimi-k3".to_string(),
    };
    let body = json!({ "model": "kimi-k3", "messages": [] });

    let ctx = RequestContext::new(
        &state,
        &body,
        &axum::http::HeaderMap::new(),
        AppType::Claude,
        "Claude",
        "claude",
        Some(target),
    )
    .await
    .expect("context");

    assert!(ctx.is_stack);
    assert_eq!(
        ctx.get_providers()
            .iter()
            .map(|provider| provider.id.as_str())
            .collect::<Vec<_>>(),
        vec!["kimi"]
    );
    assert_eq!(ctx.request_model, "ccs-claude-kimi--kimi-k3");
    assert!(!ctx.app_config.auto_failover_enabled);
    let streaming = ctx.streaming_timeout_config();
    assert_eq!(
        (streaming.first_byte_timeout, streaming.idle_timeout),
        (0, 0)
    );
}

#[test]
fn claude_model_discovery_is_told_apart_from_the_codex_catalog_probe() {
    let uri = |text: &str| text.parse::<axum::http::Uri>().unwrap();
    let mut anthropic = axum::http::HeaderMap::new();
    anthropic.insert("anthropic-version", "2023-06-01".parse().unwrap());
    let none = axum::http::HeaderMap::new();

    assert!(is_claude_model_discovery(
        &uri("/v1/models?limit=1000"),
        &anthropic
    ));
    assert!(is_claude_model_discovery(&uri("/v1/models"), &anthropic));
    assert!(is_claude_model_discovery(
        &uri("/v1/models?limit=1000"),
        &none
    ));
    assert!(!is_claude_model_discovery(
        &uri("/v1/models?client_version=0.158.0"),
        &none
    ));
    assert!(!is_claude_model_discovery(&uri("/v1/models"), &none));
}

#[tokio::test]
async fn claude_model_discovery_lists_nothing_outside_proxy_mode() {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("anthropic-version", "2023-06-01".parse().unwrap());
    let Json(body) = handle_models(
        State(proxy_state()),
        "/v1/models?limit=1000".parse().unwrap(),
        headers,
    )
    .await
    .expect("models");
    assert_eq!(body, json!({ "data": [], "has_more": false }));
}

async fn make_error_log_ctx(state: &ProxyState, id: &str) -> RequestContext {
    let request = json!({ "model": "claude-sonnet-4-5", "messages": [] });
    let provider = crate::provider::Provider::with_id(
        id.to_string(),
        format!("Provider {id}"),
        json!({}),
        None,
    );
    RequestContext::new(
        state,
        &request,
        &Default::default(),
        crate::app_config::AppType::Claude,
        "Claude",
        "claude",
        Some(crate::mode::stack::StackTarget {
            provider,
            original_model: "claude-sonnet-4-5".into(),
            upstream_model: "claude-sonnet-4-5".into(),
        }),
    )
    .await
    .expect("build test RequestContext")
}

#[tokio::test]
async fn log_forward_error_skips_write_when_logging_disabled() {
    let state = proxy_state();
    state.config.write().await.enable_logging = false;

    let ctx = make_error_log_ctx(&state, "p-disabled").await;
    let error = ProxyError::Timeout("upstream timeout".to_string());
    log_forward_error(&state, &ctx, true, &error).await;

    let count: i64 = state
        .db
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0, "enable_logging=false 时失败请求也不得写入日志表");
}

#[tokio::test]
async fn log_forward_error_stays_disabled_under_config_write_lock_contention_and_logs_when_enabled()
{
    // 1) enable_logging=false 且配置写锁正被持有时，不得 fail-open 越权写入
    let disabled_state = proxy_state();
    let ctx_disabled = make_error_log_ctx(&disabled_state, "p-contended").await;
    let write_guard = {
        let mut guard = disabled_state.config.write().await;
        guard.enable_logging = false;
        guard
    };
    let state_task = disabled_state.clone();
    let task = tokio::spawn(async move {
        let error = ProxyError::Timeout("upstream timeout".to_string());
        log_forward_error(&state_task, &ctx_disabled, true, &error).await;
    });
    tokio::task::yield_now().await;
    drop(write_guard);
    task.await.unwrap();

    let disabled_count: i64 = disabled_state
        .db
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        disabled_count, 0,
        "配置写锁竞争期间 enable_logging=false 仍必须 fail-closed 不落库"
    );

    // 2) 正向对照：enable_logging=true 时失败请求正常写入 1 条错误日志
    let enabled_state = proxy_state();
    enabled_state.config.write().await.enable_logging = true;
    let ctx_enabled = make_error_log_ctx(&enabled_state, "p-enabled").await;
    let error = ProxyError::Timeout("upstream timeout".to_string());
    log_forward_error(&enabled_state, &ctx_enabled, true, &error).await;

    let enabled_count: i64 = enabled_state
        .db
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        enabled_count, 1,
        "enable_logging=true 时应写入 1 条失败请求日志"
    );
}
