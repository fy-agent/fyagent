use super::*;
fn complete_response() -> (u16, Value) {
    (
        200,
        json!({"id":"resp_fixture","object":"response","status":"completed","model":"text-model","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}]}),
    )
}

#[tokio::test]
#[serial_test::serial]
async fn source512_unknown_2xx_cannot_count_as_completed_or_be_replayed() {
    use crate::services::change_snapshot::byok::{self, tests as policy};
    let root = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(root.path());
    for malformed in [
        ok(),
        (204, Value::Null),
        (200, json!("<html>error</html>")),
        (
            200,
            json!({"object":"response","status":"failed","error":{"message":"do not store this"}}),
        ),
        (200, json!({"object":"response","status":"queued"})),
        (200, json!({"object":"response","status":"in_progress"})),
    ] {
        let dead = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}", dead.local_addr().unwrap());
        let alternate = upstream(vec![malformed]).await;
        let db = Arc::new(policy::pair(&url, &alternate.base_url));
        let mut fwd = forwarder(1, "plain-primary");
        fwd.router = Arc::new(ProviderRouter::new(db.clone()));
        policy::change(&db, Some(policy::setup(&db))).unwrap();
        let primary = fwd
            .router
            .select_providers_with_current(
                "codex",
                db.get_provider_by_id("plain-primary", "codex").unwrap(),
            )
            .await
            .unwrap();
        drop(dead);
        let result = fwd
            .forward_with_retry(
                &AppType::Codex,
                http::Method::POST,
                "/v1/responses",
                json!({"model":"text-model","input":"plain text"}),
                HeaderMap::new(),
                Extensions::new(),
                primary,
            )
            .await;
        let error = expect_err(result).error;
        assert!(matches!(error, ProxyError::ResultUnknown(_)));
        assert_eq!(books(&fwd).await.success, 0);
        let view = serde_json::to_value(byok::read(&db).unwrap()).unwrap();
        assert_eq!(view["attempts"][0]["outcome"], "unknown");
        assert!(error
            .to_string()
            .contains(view["attempts"][0]["id"].as_str().unwrap()));
        assert_eq!(alternate.requests.lock().await.len(), 1);
        policy::change(&db, None).unwrap();
    }
}

#[tokio::test]
#[serial_test::serial]
async fn source512_approved_primary_incomplete_body_is_unknown_without_switch() {
    use crate::services::change_snapshot::byok::{self, tests as policy};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let root = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(root.path());
    for headers in [true, false] {
        let socket = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let url = format!("http://{}", socket.local_addr().unwrap());
        let upstream_task = tokio::spawn(async move {
            let (mut stream, _) = socket.accept().await.unwrap();
            let mut bytes = vec![];
            loop {
                let mut buf = [0u8; 2048];
                let size = stream.read(&mut buf).await.unwrap();
                assert!(size > 0);
                bytes.extend_from_slice(&buf[..size]);
                if String::from_utf8_lossy(&bytes).contains("canary-input") {
                    break;
                }
            }
            if headers {
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 120\r\n\r\n{").await.unwrap();
            } else {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        });
        let alternate = upstream(vec![complete_response()]).await;
        let db = Arc::new(policy::pair(&url, &alternate.base_url));
        let mut fwd = forwarder(1, "plain-primary");
        fwd.non_streaming_timeout = if headers {
            Duration::ZERO
        } else {
            Duration::from_millis(100)
        };
        fwd.router = Arc::new(ProviderRouter::new(db.clone()));
        policy::change(&db, Some(policy::setup(&db))).unwrap();
        let primary = fwd
            .router
            .select_providers_with_current(
                "codex",
                db.get_provider_by_id("plain-primary", "codex").unwrap(),
            )
            .await
            .unwrap();
        let result = fwd
            .forward_with_retry(
                &AppType::Codex,
                http::Method::POST,
                "/v1/responses",
                json!({"model":"text-model","input":"canary-input"}),
                HeaderMap::new(),
                Extensions::new(),
                primary,
            )
            .await;
        upstream_task.await.unwrap();
        let error = expect_err(result).error;
        assert!(matches!(error, ProxyError::ResultUnknown(_)));
        assert_eq!(books(&fwd).await.success, 0);
        let view = serde_json::to_value(byok::read(&db).unwrap()).unwrap();
        assert_eq!(view["attempts"][0]["outcome"], "unknown");
        assert!(error
            .to_string()
            .contains(view["attempts"][0]["id"].as_str().unwrap()));
        assert_eq!(view["attempts"][0]["reservedUsdMicros"], 0);
        assert!(!view.to_string().contains("canary-input"));
        assert_eq!(alternate.requests.lock().await.len(), 0);
        policy::change(&db, None).unwrap();
    }
}

#[tokio::test]
#[serial_test::serial]
async fn source512_real_refusal_can_spend_only_one_authorized_attempt() {
    use crate::services::change_snapshot::byok::{self, tests as policy};
    let root = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(root.path());
    let dead = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}", dead.local_addr().unwrap());
    let alternate = upstream(vec![complete_response()]).await;
    let db = Arc::new(policy::pair(&url, &alternate.base_url));
    let mut fwd = forwarder(1, "plain-primary");
    fwd.router = Arc::new(ProviderRouter::new(db.clone()));
    let authorization = policy::setup(&db);
    policy::change(&db, Some(authorization)).unwrap();
    let primary = fwd
        .router
        .select_providers_with_current(
            "codex",
            db.get_provider_by_id("plain-primary", "codex").unwrap(),
        )
        .await
        .unwrap();
    let body = json!({"model":"text-model","input":"plain test text","store":false});
    assert!(byok::ticket(&db, &primary[0], &body).is_some());
    drop(dead);
    let send = || {
        fwd.forward_with_retry(
            &AppType::Codex,
            http::Method::POST,
            "/v1/responses",
            body.clone(),
            HeaderMap::new(),
            Extensions::new(),
            primary.clone(),
        )
    };
    let result = send()
        .await
        .unwrap_or_else(|e| panic!("pre-send failure did not authorize alternate: {}", e.error));
    assert_eq!(result.provider.id, "plain-backup");
    assert_eq!(
        alternate.requests.lock().await.as_slice(),
        std::slice::from_ref(&body)
    );
    assert_eq!(books(&fwd).await.failover_count, 1);
    assert!(send().await.is_err());
    assert_eq!(alternate.requests.lock().await.len(), 1);
    let view = serde_json::to_value(byok::read(&db).unwrap()).unwrap();
    assert_eq!(view["attempts"][0]["outcome"], "received");
    assert_eq!(view["activeId"], "plain-primary");
    assert_eq!(view["usedUsdMicros"], 3);
    assert!(!view.to_string().contains("plain test text"));
    policy::change(&db, None).unwrap();
}

#[tokio::test]
#[serial_test::serial]
async fn source512_native_codex_payment_consent_never_covers_upstream_status() {
    use crate::services::change_snapshot::byok::{self, tests as policy};
    let root = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(root.path());
    for status in [429, 401, 403, 451, 500, 502, 503, 504] {
        let main = upstream(vec![error(status, "declined")]).await;
        let alternate = upstream(vec![complete_response()]).await;
        let db = Arc::new(policy::pair(&main.base_url, &alternate.base_url));
        let mut fwd = forwarder(2, "plain-primary");
        fwd.router = Arc::new(ProviderRouter::new(db.clone()));
        policy::change(&db, Some(policy::setup(&db))).unwrap();
        let primary = fwd
            .router
            .select_providers_with_current(
                "codex",
                db.get_provider_by_id("plain-primary", "codex").unwrap(),
            )
            .await
            .unwrap();
        let body = json!({"model":"text-model","input":"native text"});
        assert!(byok::ticket(&db, &primary[0], &body).is_some());
        let result = fwd
            .forward_with_retry(
                &AppType::Codex,
                http::Method::POST,
                "/v1/responses",
                body,
                HeaderMap::new(),
                Extensions::new(),
                primary,
            )
            .await;
        assert!(result.is_err());
        assert_eq!(main.requests.lock().await.len(), 1);
        assert_eq!(alternate.requests.lock().await.len(), 0);
        assert_eq!(books(&fwd).await.failover_count, 0);
        assert_eq!(
            serde_json::to_value(byok::read(&db).unwrap()).unwrap()["usedUsdMicros"],
            0
        );
        policy::change(&db, None).unwrap();
    }
}
