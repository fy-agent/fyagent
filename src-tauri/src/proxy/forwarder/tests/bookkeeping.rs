use super::*;
use std::collections::VecDeque;
use tokio::sync::Mutex;

struct Upstream {
    base_url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

/// 按脚本依次返回响应的假上游，记下收到的请求体。
async fn upstream(script: Vec<(u16, Value)>) -> Upstream {
    let script = Arc::new(Mutex::new(VecDeque::from(script)));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let app = {
        let requests = requests.clone();
        axum::Router::new().fallback(move |body: Bytes| {
            let script = script.clone();
            let requests = requests.clone();
            async move {
                requests
                    .lock()
                    .await
                    .push(serde_json::from_slice(&body).unwrap_or(Value::Null));
                let (status, body) = script
                    .lock()
                    .await
                    .pop_front()
                    .expect("upstream script exhausted");
                (
                    StatusCode::from_u16(status).expect("status"),
                    [(http::header::CONTENT_TYPE, "application/json")],
                    body.to_string(),
                )
            }
        })
    };
    Upstream {
        base_url: serve_upstream(app).await,
        requests,
    }
}

fn provider(id: &str, upstream: &Upstream) -> Provider {
    let mut provider = test_provider_with_type(None);
    provider.id = id.to_string();
    provider.name = format!("Provider {id}");
    provider.settings_config = json!({
        "env": {
            "ANTHROPIC_BASE_URL": upstream.base_url,
            "ANTHROPIC_AUTH_TOKEN": "sk-test",
        }
    });
    provider
}

fn forwarder(max_attempts: usize, provider_at_start: &str) -> RequestForwarder {
    // 真正发请求要用 HTTP 客户端；应用启动时装的 rustls 后端测试里没有（同 lib.rs）。
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut forwarder = test_forwarder(Duration::from_secs(5), Duration::from_secs(5));
    forwarder.max_attempts = max_attempts;
    forwarder.current_provider_id_at_start = provider_at_start.to_string();
    forwarder
}

async fn send(
    forwarder: &RequestForwarder,
    providers: Vec<Provider>,
    body: Value,
) -> Result<ForwardResult, ForwardError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    forwarder
        .forward_with_retry(
            &AppType::Claude,
            http::Method::POST,
            "/v1/messages",
            body,
            headers,
            Extensions::new(),
            providers,
        )
        .await
}

fn ok() -> (u16, Value) {
    (
        200,
        json!({
            "id": "msg_1",
            "type": "message",
            "role": "assistant",
            "model": "claude-sonnet-4-5",
            "content": [{ "type": "text", "text": "ok" }],
            "stop_reason": "end_turn",
            "usage": { "input_tokens": 1, "output_tokens": 1 }
        }),
    )
}

fn error(status: u16, message: &str) -> (u16, Value) {
    (
        status,
        json!({
            "type": "error",
            "error": { "type": "invalid_request_error", "message": message }
        }),
    )
}

const SIGNATURE_ERROR: &str = "messages.1.content.0: Invalid `signature` in `thinking` block";
const BUDGET_ERROR: &str = "thinking.budget_tokens: Input should be greater than or equal to 1024";

fn plain_body() -> Value {
    json!({
        "model": "claude-sonnet-4-5",
        "max_tokens": 1000,
        "messages": [{ "role": "user", "content": "hi" }]
    })
}

fn body_with_thinking_signature() -> Value {
    json!({
        "model": "claude-sonnet-4-5",
        "max_tokens": 1000,
        "messages": [
            { "role": "user", "content": "hi" },
            { "role": "assistant", "content": [
                { "type": "thinking", "thinking": "t", "signature": "sig" },
                { "type": "text", "text": "a" }
            ]},
            { "role": "user", "content": "again" }
        ]
    })
}

fn body_with_thinking(thinking: Value) -> Value {
    let mut body = plain_body();
    body["thinking"] = thinking;
    body
}

#[derive(Debug, PartialEq)]
struct Books {
    total: u64,
    success: u64,
    failed: u64,
    success_rate: f32,
    failover_count: u64,
    last_error: Option<String>,
    /// 最后一次尝试的是哪家（`ProxyStatus.current_provider_id`）。
    attempting: Option<String>,
    /// 「正在使用」（`current_providers`），只在成功时写。
    in_use: Option<String>,
}

async fn books(forwarder: &RequestForwarder) -> Books {
    let status = forwarder.status.read().await;
    Books {
        total: status.total_requests,
        success: status.success_requests,
        failed: status.failed_requests,
        success_rate: status.success_rate,
        failover_count: status.failover_count,
        last_error: status.last_error.clone(),
        attempting: status.current_provider_id.clone(),
        in_use: forwarder
            .current_providers
            .read()
            .await
            .get("claude")
            .map(|(id, _)| id.clone()),
    }
}

/// 熔断器记下的 (总数, 失败数)；从没建过熔断器时为 `None`。成功是异步记的，等它落下。
async fn breaker(forwarder: &RequestForwarder, provider_id: &str) -> Option<(u32, u32)> {
    for _ in 0..200 {
        if let Some(stats) = forwarder
            .router
            .get_circuit_breaker_stats(provider_id, "claude")
            .await
        {
            if stats.total_requests > 0 {
                return Some((stats.total_requests, stats.failed_requests));
            }
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    forwarder
        .router
        .get_circuit_breaker_stats(provider_id, "claude")
        .await
        .map(|stats| (stats.total_requests, stats.failed_requests))
}

fn expect_err(result: Result<ForwardResult, ForwardError>) -> ForwardError {
    match result {
        Ok(_) => panic!("expected the request to fail"),
        Err(err) => err,
    }
}

#[tokio::test]
async fn success_on_the_first_provider() {
    let up = upstream(vec![ok()]).await;
    let fwd = forwarder(1, "p1");

    let result = send(&fwd, vec![provider("p1", &up)], plain_body()).await;

    assert_eq!(result.ok().map(|r| r.provider.id), Some("p1".into()));
    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 1,
            failed: 0,
            success_rate: 100.0,
            failover_count: 0,
            last_error: None,
            attempting: Some("p1".into()),
            in_use: Some("p1".into()),
        }
    );
    assert_eq!(breaker(&fwd, "p1").await, Some((1, 0)));
}

mod backup_tests {
    include!("../../backup_tests.rs");
}

#[tokio::test]
async fn source512_status_or_legacy_queue_never_authorizes_another_payment() {
    for status in [429, 401, 403, 451, 500, 502, 503, 504] {
        let primary = upstream(vec![error(status, "rejected")]).await;
        let alternate = upstream(vec![ok()]).await;
        let fwd = forwarder(2, "p1");
        let result = send(
            &fwd,
            vec![provider("p1", &primary), provider("p2", &alternate)],
            plain_body(),
        )
        .await;
        assert_eq!(primary.requests.lock().await.len(), 1);
        assert_eq!(
            alternate.requests.lock().await.len(),
            0,
            "unexpected second source after HTTP {status}"
        );
        assert!(result.is_err());
        assert_eq!(books(&fwd).await.failover_count, 0);
    }
}

#[tokio::test]
async fn open_primary_does_not_silently_select_a_billable_backup() {
    let primary = upstream(vec![]).await;
    let alternate = upstream(vec![ok()]).await;
    let fwd = forwarder(2, "p1");
    fwd.router
        .db
        .save_provider("claude", &provider("p1", &primary))
        .unwrap();
    for _ in 0..20 {
        fwd.router
            .record_result("p1", "claude", false, false, Some("seed".into()))
            .await
            .unwrap();
    }
    let failure = expect_err(
        send(
            &fwd,
            vec![provider("p1", &primary), provider("p2", &alternate)],
            plain_body(),
        )
        .await,
    );
    assert!(matches!(failure.error, ProxyError::NoAvailableProvider));
    assert!(primary.requests.lock().await.is_empty());
    assert!(alternate.requests.lock().await.is_empty());
    assert_eq!(books(&fwd).await.failover_count, 0);
}

#[tokio::test]
async fn self_target_stops_before_transport_failover_or_breaker_accounting() {
    let fwd = forwarder(2, "p1");
    {
        let mut status = fwd.status.write().await;
        status.running = true;
        status.address = "::".into();
        status.port = 49199;
    }
    let target = Upstream {
        base_url: "http://[::1]:49199".into(),
        requests: Default::default(),
    };
    let err = expect_err(
        send(
            &fwd,
            vec![provider("p1", &target), provider("p2", &target)],
            plain_body(),
        )
        .await,
    );
    assert!(
        matches!(err.error, ProxyError::InvalidRequest(ref message) if message.contains("本地代理监听端口"))
    );
    assert_eq!(err.provider.unwrap().id, "p1");
    let stats = fwd
        .router
        .get_circuit_breaker_stats("p1", "claude")
        .await
        .unwrap();
    assert_eq!((stats.total_requests, stats.failed_requests), (0, 0));
    assert!(fwd
        .router
        .get_circuit_breaker_stats("p2", "claude")
        .await
        .is_none());
}

#[tokio::test]
async fn non_retryable_error_is_neutral_for_the_breaker() {
    let up = upstream(vec![error(400, "bad request")]).await;
    let fwd = forwarder(1, "p1");

    let err = expect_err(send(&fwd, vec![provider("p1", &up)], plain_body()).await);

    assert_eq!(err.provider.map(|p| p.id), Some("p1".into()));
    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 0,
            failed: 1,
            success_rate: 0.0,
            failover_count: 0,
            last_error: Some("上游 HTTP 400: upstream error".into()),
            attempting: Some("p1".into()),
            in_use: None,
        }
    );
    assert_eq!(breaker(&fwd, "p1").await, None);
}

#[tokio::test]
async fn http_failure_counts_only_against_the_attempted_primary() {
    let up1 = upstream(vec![error(500, "boom")]).await;
    let up2 = upstream(vec![error(503, "busy")]).await;
    let fwd = forwarder(2, "p1");

    let err = expect_err(
        send(
            &fwd,
            vec![provider("p1", &up1), provider("p2", &up2)],
            plain_body(),
        )
        .await,
    );

    assert_eq!(err.provider.map(|p| p.id), Some("p1".into()));
    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 0,
            failed: 1,
            success_rate: 0.0,
            failover_count: 0,
            last_error: Some("所有供应商都失败".into()),
            attempting: Some("p1".into()),
            in_use: None,
        }
    );
    assert_eq!(breaker(&fwd, "p1").await, Some((1, 1)));
    assert!(up2.requests.lock().await.is_empty());
    assert!(breaker_untouched(&fwd, "p2").await);
}

#[tokio::test]
async fn open_breakers_reject_every_provider_without_sending() {
    let up1 = upstream(vec![]).await;
    let up2 = upstream(vec![]).await;
    let fwd = forwarder(2, "p1");
    for id in ["p1", "p2"] {
        for _ in 0..20 {
            let _ = fwd
                .router
                .record_result(id, "claude", false, false, Some("seed".into()))
                .await;
        }
    }

    let err = expect_err(
        send(
            &fwd,
            vec![provider("p1", &up1), provider("p2", &up2)],
            plain_body(),
        )
        .await,
    );

    assert!(matches!(err.error, ProxyError::NoAvailableProvider));
    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 0,
            failed: 1,
            success_rate: 0.0,
            failover_count: 0,
            last_error: Some("所有供应商暂时不可用（熔断器限制）".into()),
            attempting: None,
            in_use: None,
        }
    );
    assert!(up1.requests.lock().await.is_empty());
    assert!(up2.requests.lock().await.is_empty());
}

#[tokio::test]
async fn signature_rectifier_retry_success() {
    let up = upstream(vec![error(400, SIGNATURE_ERROR), ok()]).await;
    let fwd = forwarder(1, "p1");

    let result = send(
        &fwd,
        vec![provider("p1", &up)],
        body_with_thinking_signature(),
    )
    .await;

    assert!(result.is_ok());
    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 1,
            failed: 0,
            success_rate: 100.0,
            failover_count: 0,
            last_error: None,
            attempting: Some("p1".into()),
            in_use: Some("p1".into()),
        }
    );
    assert_eq!(breaker(&fwd, "p1").await, Some((1, 0)));
    let requests = up.requests.lock().await;
    assert_eq!(requests.len(), 2);
    assert!(!requests[1].to_string().contains("\"signature\""));
}

#[tokio::test]
async fn signature_rectifier_retry_client_error_is_neutral() {
    let up = upstream(vec![error(400, SIGNATURE_ERROR), error(400, "still bad")]).await;
    let fwd = forwarder(1, "p1");

    let _err = expect_err(
        send(
            &fwd,
            vec![provider("p1", &up)],
            body_with_thinking_signature(),
        )
        .await,
    );

    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 0,
            failed: 1,
            success_rate: 0.0,
            failover_count: 0,
            last_error: Some("上游 HTTP 400: upstream error".into()),
            attempting: Some("p1".into()),
            in_use: None,
        }
    );
    assert_eq!(breaker(&fwd, "p1").await, None);
    assert_eq!(up.requests.lock().await.len(), 2);
}

#[tokio::test]
async fn signature_rectifier_retry_provider_error_counts_against_the_breaker() {
    let up = upstream(vec![error(400, SIGNATURE_ERROR), error(502, "gateway")]).await;
    let fwd = forwarder(1, "p1");

    let err = expect_err(
        send(
            &fwd,
            vec![provider("p1", &up)],
            body_with_thinking_signature(),
        )
        .await,
    );

    assert_eq!(err.provider.map(|p| p.id), Some("p1".into()));
    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 0,
            failed: 1,
            success_rate: 0.0,
            failover_count: 0,
            last_error: Some("所有供应商都失败".into()),
            attempting: Some("p1".into()),
            in_use: None,
        }
    );
    assert_eq!(breaker(&fwd, "p1").await, Some((1, 1)));
    assert_eq!(up.requests.lock().await.len(), 2);
}

#[tokio::test]
async fn signature_error_without_anything_to_rectify_is_neutral() {
    let up = upstream(vec![error(400, SIGNATURE_ERROR)]).await;
    let fwd = forwarder(1, "p1");

    let _err = expect_err(send(&fwd, vec![provider("p1", &up)], plain_body()).await);

    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 0,
            failed: 1,
            success_rate: 0.0,
            failover_count: 0,
            last_error: Some("上游 HTTP 400: upstream error".into()),
            attempting: Some("p1".into()),
            in_use: None,
        }
    );
    assert_eq!(breaker(&fwd, "p1").await, None);
    assert_eq!(up.requests.lock().await.len(), 1);
}

#[tokio::test]
async fn budget_rectifier_retry_success() {
    let up = upstream(vec![error(400, BUDGET_ERROR), ok()]).await;
    let fwd = forwarder(1, "p1");

    let result = send(
        &fwd,
        vec![provider("p1", &up)],
        body_with_thinking(json!({ "type": "enabled", "budget_tokens": 500 })),
    )
    .await;

    assert!(result.is_ok());
    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 1,
            failed: 0,
            success_rate: 100.0,
            failover_count: 0,
            last_error: None,
            attempting: Some("p1".into()),
            in_use: Some("p1".into()),
        }
    );
    assert_eq!(breaker(&fwd, "p1").await, Some((1, 0)));
    let requests = up.requests.lock().await;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1]["thinking"]["budget_tokens"], 32000);
}

#[tokio::test]
async fn budget_error_without_anything_to_rectify_is_neutral() {
    let up = upstream(vec![error(400, BUDGET_ERROR)]).await;
    let fwd = forwarder(1, "p1");

    let _err = expect_err(
        send(
            &fwd,
            vec![provider("p1", &up)],
            body_with_thinking(json!({ "type": "adaptive" })),
        )
        .await,
    );

    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 0,
            failed: 1,
            success_rate: 0.0,
            failover_count: 0,
            last_error: Some("上游 HTTP 400: upstream error".into()),
            attempting: Some("p1".into()),
            in_use: None,
        }
    );
    assert_eq!(breaker(&fwd, "p1").await, None);
    assert_eq!(up.requests.lock().await.len(), 1);
}

#[tokio::test]
async fn media_retry_stays_on_the_selected_primary() {
    let up1 = upstream(vec![ok()]).await;
    let up2 = upstream(vec![error(400, "Model only supports text input"), ok()]).await;
    let fwd = forwarder(2, "p2");

    let result = send(
        &fwd,
        vec![provider("p2", &up2), provider("p1", &up1)],
        body_with_image("claude-sonnet-4-5"),
    )
    .await;

    assert_eq!(result.ok().map(|r| r.provider.id), Some("p2".into()));
    assert_eq!(
        books(&fwd).await,
        Books {
            total: 1,
            success: 1,
            failed: 0,
            success_rate: 100.0,
            failover_count: 0,
            last_error: None,
            attempting: Some("p2".into()),
            in_use: Some("p2".into()),
        }
    );
    assert!(up1.requests.lock().await.is_empty());
    assert!(breaker_untouched(&fwd, "p1").await);
    assert_eq!(breaker(&fwd, "p2").await, Some((1, 0)));
    let requests = up2.requests.lock().await;
    assert_eq!(requests.len(), 2);
    assert!(requests[1]
        .to_string()
        .contains(crate::proxy::media_sanitizer::UNSUPPORTED_IMAGE_MARKER));
}

// ---- Stack 模型：不读也不写任何路由状态 ----

fn untouched() -> Books {
    Books {
        total: 0,
        success: 0,
        failed: 0,
        success_rate: 0.0,
        failover_count: 0,
        last_error: None,
        attempting: None,
        in_use: None,
    }
}

/// 熔断器从没为这家建过记录（成功是异步记的，给它时间落下）。
async fn breaker_untouched(forwarder: &RequestForwarder, provider_id: &str) -> bool {
    tokio::time::sleep(Duration::from_millis(50)).await;
    forwarder
        .router
        .get_circuit_breaker_stats(provider_id, "claude")
        .await
        .is_none()
}

fn stack_forwarder() -> RequestForwarder {
    // 请求开始时的「当前供应商」是别家：普通请求成功后会记一次故障转移并切路由。
    forwarder(4, "route").stack_request(true)
}

#[tokio::test]
async fn stacked_requests_leave_every_routing_state_alone() {
    for script in [
        vec![ok()],
        vec![error(503, "overloaded")],
        vec![error(400, "bad request")],
    ] {
        let status = script[0].0;
        let up = upstream(script).await;
        let fwd = stack_forwarder();

        let result = send(&fwd, vec![provider("kimi", &up)], plain_body()).await;

        assert_eq!(result.is_ok(), status == 200, "{status}");
        if let Ok(result) = &result {
            assert!(result.connection_guard.is_none(), "no active connection");
        }
        assert_eq!(books(&fwd).await, untouched(), "{status}");
        assert_eq!(fwd.status.read().await.active_connections, 0);
        assert!(breaker_untouched(&fwd, "kimi").await, "{status}");
        assert_eq!(up.requests.lock().await.len(), 1, "{status}");
    }
}

#[tokio::test]
async fn stacked_requests_keep_their_model() {
    let up = upstream(vec![ok(), ok()]).await;
    let mut kimi = provider("kimi", &up);
    kimi.settings_config["env"]["ANTHROPIC_MODEL"] = json!("kimi-k2");
    let mut body = plain_body();
    body["model"] = json!("kimi-k3");

    // 对照：普通请求按角色映射成行里配置的模型。
    send(&forwarder(1, "kimi"), vec![kimi.clone()], body.clone())
        .await
        .map_err(|e| e.error)
        .expect("routed");
    send(&stack_forwarder(), vec![kimi], body)
        .await
        .map_err(|e| e.error)
        .expect("stack mode");

    let requests = up.requests.lock().await;
    assert_eq!(requests[0]["model"], "kimi-k2");
    assert_eq!(requests[1]["model"], "kimi-k3");
}

#[tokio::test]
async fn stacked_requests_stay_stacked_through_rectifier_retries() {
    let up = upstream(vec![error(400, SIGNATURE_ERROR), ok()]).await;
    let mut kimi = provider("kimi", &up);
    kimi.settings_config["env"]["ANTHROPIC_MODEL"] = json!("kimi-k2");
    let mut body = body_with_thinking_signature();
    body["model"] = json!("kimi-k3");
    let fwd = stack_forwarder();

    send(&fwd, vec![kimi], body)
        .await
        .map_err(|e| e.error)
        .expect("retried");

    let requests = up.requests.lock().await;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1]["model"], "kimi-k3");
    assert!(!requests[1].to_string().contains("\"signature\""));
    assert_eq!(books(&fwd).await, untouched());
    assert!(breaker_untouched(&fwd, "kimi").await);
}
