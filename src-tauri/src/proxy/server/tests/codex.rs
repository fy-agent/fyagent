#![cfg(test)]
use super::*;

#[tokio::test]
#[serial_test::serial(proxy_log_capture)]
async fn json_2xx_errors_retry_thinking_and_budget_without_leaking_to_logs_or_storage() {
    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    let _ = rustls::crypto::ring::default_provider().install_default();
    const SECRET: &str = "fake-json-retry-key/+=private";
    for budget in [false, true] {
        for retry_succeeds in [false, true] {
            let error_message = if budget {
                "thinking.budget_tokens: Input should be greater than or equal to 1024"
            } else {
                "messages.1.content.0: Invalid `signature` in `thinking` block"
            };
            let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let seen = attempts.clone();
            let mock = Router::new().route("/v1/responses", post(move || {
                    let attempt = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    async move {
                        let body = if retry_succeeds && attempt > 0 {
                            json!({"id": "resp_test", "object": "response", "status": "completed", "model": "test",
                                "output": [{"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "ok"}]}],
                                "usage": {"input_tokens": 1, "output_tokens": 1}})
                        } else {
                            json!({"status": "failed", "error": {"type": SECRET, "code": SECRET,
                                "message": format!("{error_message}; Authorization: Bearer {SECRET}")}})
                        };
                        (StatusCode::OK, axum::Json(body))
                    }
                }));
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .unwrap();
            let addr = listener.local_addr().unwrap();
            let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
            let db = Arc::new(Database::memory().unwrap());
            let mut provider = Provider::with_id(
                "json-retry".into(),
                "Test".into(),
                json!({
                    "env": {"ANTHROPIC_BASE_URL": format!("http://{addr}"), "ANTHROPIC_API_KEY": "upstream-key"}
                }),
                None,
            );
            provider.meta = Some(ProviderMeta {
                api_format: Some("openai_responses".into()),
                ..Default::default()
            });
            db.save_provider("claude", &provider).unwrap();
            db.set_current_provider("claude", &provider.id).unwrap();
            let proxy = ProxyServer::new(ProxyConfig::default(), db.clone(), None);
            let mut app = proxy.build_router(4096);
            let mut body = json!({"model": "test", "max_tokens": 1000, "stream": false, "messages": [
                {"role": "user", "content": "test"},
                {"role": "assistant", "content": [{"type": "thinking", "thinking": "t", "signature": "sig"}, {"type": "text", "text": "a"}]},
                {"role": "user", "content": "again"}
            ]});
            if budget {
                body["thinking"] = json!({"type": "enabled", "budget_tokens": 500});
            }
            let request = axum::http::Request::builder()
                .method("POST")
                .uri("/v1/messages")
                .extension(axum::extract::ConnectInfo(
                    "127.0.0.1:1234".parse::<SocketAddr>().unwrap(),
                ))
                .header(header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap();
            use tower::Service;
            let response = app.call(request).await.unwrap();
            assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
            assert_eq!(
                response.status(),
                if retry_succeeds {
                    StatusCode::OK
                } else {
                    StatusCode::UNPROCESSABLE_ENTITY
                }
            );
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            if !retry_succeeds {
                let client: Value = serde_json::from_slice(&bytes).unwrap();
                let message = client["error"]["message"].as_str().unwrap();
                assert!(message.contains(error_message));
                assert!(message.contains(SECRET));
                {
                    let conn = db.conn.lock().unwrap();
                    let (status, stored): (u16, String) = conn
                        .query_row(
                            "SELECT status_code, error_message FROM proxy_request_logs",
                            [],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .unwrap();
                    assert_eq!(status, 422);
                    assert_eq!(stored, "请求/响应转换错误: transformation failed");
                    assert!(!stored.contains(SECRET));
                }
                assert!(!proxy
                    .state
                    .status
                    .read()
                    .await
                    .last_error
                    .as_ref()
                    .unwrap()
                    .contains(SECRET));
                let health = db
                    .get_provider_health(&provider.id, "claude")
                    .await
                    .unwrap();
                assert_eq!(health.consecutive_failures, 0);
                assert!(health.last_error.is_none());
            }
            task.abort();
        }
    }
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    for code in [
        "[RECT-001]",
        "[RECT-002]",
        "[RECT-003]",
        "[RECT-010]",
        "[RECT-011]",
        "[RECT-012]",
    ] {
        assert!(
            logs.iter().any(|line| line.contains(code)),
            "missing retry evidence: {code}"
        );
    }
    assert!(logs.iter().all(|line| !line.contains(SECRET)));
}

#[tokio::test]
async fn manual_body_routes_reject_fixed_and_chunked_overflow_before_routing() {
    let proxy = ProxyServer::new(
        ProxyConfig::default(),
        Arc::new(Database::memory().unwrap()),
        None,
    );
    let app = proxy.build_router(32);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for path in [
        "/v1/messages",
        "/v1/chat/completions",
        "/v1/responses",
        "/v1/images/generations",
        "/v1/responses/compact",
        "/v1beta/models/test:generateContent",
    ] {
        for chunked in [false, true] {
            let body = if chunked {
                reqwest::Body::wrap_stream(futures::stream::iter([
                    Ok::<_, std::io::Error>(bytes::Bytes::from_static(
                        b"                                ",
                    )),
                    Ok(bytes::Bytes::from_static(b"x")),
                ]))
            } else {
                reqwest::Body::from("x".repeat(33))
            };
            let response = client
                .post(format!("http://{addr}{path}"))
                .body(body)
                .send()
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::PAYLOAD_TOO_LARGE,
                "{path}, chunked={chunked}"
            );
            assert!(response
                .text()
                .await
                .unwrap()
                .contains("请求体超过大小上限"));
        }
    }
    // No providers exist: reaching selection would return 503, not 413.
    assert_eq!(proxy.state.status.read().await.total_requests, 0);
    assert!(proxy.state.current_providers.read().await.is_empty());
    // At and below the boundary, valid JSON reaches normal provider selection.
    for length in [31, 32] {
        let response = client
            .post(format!("http://{addr}/v1/messages"))
            .body(format!("{{}}{}", " ".repeat(length - 2)))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    task.abort();
}

#[tokio::test]
async fn upstream_error_body_is_kept_for_client_but_not_usage_storage() {
    for status in [StatusCode::UNAUTHORIZED, StatusCode::INTERNAL_SERVER_ERROR] {
        let secret_body = json!({"error": {"message": format!(
            "Authorization: Bearer fake-key/+= refreshed-token/+ query=fake-key%2F%2B%3D private-prompt {}",
            "x".repeat(4096)
        )}});
        let response_body = secret_body.clone();
        let mock = Router::new().route(
            "/v1/messages",
            post(move || {
                let body = response_body.clone();
                async move { (status, axum::Json(body)) }
            }),
        );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
        let db = Arc::new(Database::memory().unwrap());
        let provider = Provider::with_id(
            "safe-error-test".into(),
            "Test".into(),
            json!({
                "env": {"ANTHROPIC_BASE_URL": format!("http://{addr}"),
                    "ANTHROPIC_API_KEY": "fake-key/+="}
            }),
            None,
        );
        db.save_provider("claude", &provider).unwrap();
        db.set_current_provider("claude", &provider.id).unwrap();
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_port: 0,
                max_retries: 0,
                non_streaming_timeout: 10,
                ..Default::default()
            },
            db.clone(),
            None,
        );
        let info = proxy.start().await.unwrap();
        let response = reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap()
                .post(format!(
                    "http://127.0.0.1:{}/v1/messages",
                    info.port
                ))
                .json(&json!({"model": "claude-test", "max_tokens": 16, "messages": [{"role": "user", "content": "test"}]}))
                .send()
                .await
                .unwrap();
        assert_eq!(response.status(), status);
        assert_eq!(response.json::<Value>().await.unwrap(), secret_body);
        {
            let conn = db.conn.lock().unwrap();
            let (stored_status, message): (u16, String) = conn
                .query_row(
                    "SELECT status_code, error_message FROM proxy_request_logs",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(stored_status, status.as_u16());
            assert!(message.contains(&status.as_u16().to_string()));
            assert!(message.len() <= 256);
            for secret in [
                "fake-key",
                "refreshed-token",
                "Authorization",
                "private-prompt",
                "%2F%2B%3D",
            ] {
                assert!(!message.contains(secret), "stored error leaked {secret}");
            }
        }
        proxy.stop().await.unwrap();
        task.abort();
    }
}

/// Codex 内置的 openai 先用 WebSocket 连 Responses：握手回 426 它才立刻改走 HTTP。
#[tokio::test]
async fn responses_websocket_handshake_is_answered_with_upgrade_required() {
    let db = Arc::new(Database::memory().expect("memory database"));
    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_port: 0,
            ..ProxyConfig::default()
        },
        db,
        None,
    );
    let proxy_info = proxy.start().await.expect("start test proxy");
    let client = reqwest::Client::new();
    for path in [
        "/responses",
        "/v1/responses",
        "/v1/v1/responses",
        "/codex/v1/responses",
    ] {
        let response = client
            .get(format!("http://127.0.0.1:{}{path}", proxy_info.port))
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .expect("websocket handshake");
        assert_eq!(response.status(), StatusCode::UPGRADE_REQUIRED, "{path}");
    }
    proxy.stop().await.expect("stop test proxy");
}

/// A base URL pasted as a complete endpoint with the full-URL switch left off
/// must derive the sibling standalone endpoint instead of having the
/// standalone path appended to it.
#[tokio::test]
async fn codex_standalone_endpoints_derive_from_pasted_full_base_url() {
    let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
    let capture_handler = {
        let captured = captured.clone();
        move |request: axum::extract::Request| {
            let captured = captured.clone();
            async move {
                let (parts, _body) = request.into_parts();
                captured.lock().await.push(CapturedRequest {
                    path_and_query: parts
                        .uri
                        .path_and_query()
                        .map(|value| value.as_str().to_string())
                        .unwrap_or_else(|| parts.uri.path().to_string()),
                    authorization: parts
                        .headers
                        .get(header::AUTHORIZATION)
                        .and_then(|value| value.to_str().ok())
                        .map(ToString::to_string),
                    body: Value::Null,
                });

                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "application/json")],
                    r#"{"created":1,"data":[{"b64_json":"aW1hZ2U="}],"usage":{"input_tokens":7,"output_tokens":11,"total_tokens":18}}"#,
                )
            }
        }
    };
    let mock_app = Router::new()
        .route("/v1/images/generations", post(capture_handler.clone()))
        .route("/v1/images/edits", post(capture_handler.clone()))
        .route("/Gateway/v1/images/edits", post(capture_handler.clone()))
        .route("/v1/alpha/search", post(capture_handler));
    let mock_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock upstream");
    let mock_addr = mock_listener.local_addr().expect("mock upstream address");
    let mock_handle = tokio::spawn(async move {
        axum::serve(mock_listener, mock_app)
            .await
            .expect("serve mock upstream");
    });

    let db = Arc::new(Database::memory().expect("memory database"));
    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_port: 0,
            non_streaming_timeout: 10,
            ..ProxyConfig::default()
        },
        db.clone(),
        None,
    );
    let proxy_info = proxy.start().await.expect("start test proxy");
    let client = reqwest::Client::new();

    let cases = [
        (
            "pasted-mixed-case-chat-completions",
            format!("http://{mock_addr}/v1/Chat/Completions?api-version=CaseValue"),
            "/v1/images/edits",
            "/v1/images/edits?api-version=CaseValue&client_version=0.145.0",
        ),
        (
            "pasted-mixed-case-images-generations",
            format!(
                "http://{mock_addr}/Gateway/v1/Images/Generations/?api-version=CaseValue#fragment"
            ),
            "/v1/images/edits",
            "/Gateway/v1/images/edits?api-version=CaseValue&client_version=0.145.0",
        ),
        (
            "pasted-mixed-case-images-edits",
            format!("http://{mock_addr}/v1/Images/Edits/"),
            "/v1/images/generations",
            "/v1/images/generations?client_version=0.145.0",
        ),
        (
            "pasted-mixed-case-responses-compact",
            format!("http://{mock_addr}/v1/Responses/Compact/"),
            "/v1/alpha/search",
            "/v1/alpha/search?client_version=0.145.0",
        ),
        (
            "pasted-chat-completions",
            format!("http://{mock_addr}/v1/chat/completions"),
            "/v1/images/generations",
            "/v1/images/generations?client_version=0.145.0",
        ),
        (
            "pasted-chat-completions",
            format!("http://{mock_addr}/v1/chat/completions"),
            "/v1/images/edits",
            "/v1/images/edits?client_version=0.145.0",
        ),
        (
            "pasted-images-generations",
            format!("http://{mock_addr}/v1/images/generations?api-version=test"),
            "/v1/images/edits",
            "/v1/images/edits?api-version=test&client_version=0.145.0",
        ),
        (
            "pasted-responses",
            format!("http://{mock_addr}/v1/responses"),
            "/v1/alpha/search",
            "/v1/alpha/search?client_version=0.145.0",
        ),
    ];

    for (provider_id, base_url, local_path, expected_upstream) in cases {
        let provider = Provider::with_id(
            provider_id.to_string(),
            provider_id.to_string(),
            json!({
                "base_url": base_url,
                "auth": {"OPENAI_API_KEY": "upstream-secret"}
            }),
            None,
        );
        db.save_provider("codex", &provider)
            .expect("save pasted base URL provider");
        db.set_current_provider("codex", &provider.id)
            .expect("select pasted base URL provider");

        let response = client
            .post(format!(
                "http://127.0.0.1:{}{local_path}?client_version=0.145.0",
                proxy_info.port
            ))
            .header(header::AUTHORIZATION, "Bearer client-secret")
            .json(&json!({"model": "gpt-image-1", "prompt": "pasted base URL"}))
            .send()
            .await
            .expect("send images request");

        assert_eq!(
            response.status(),
            StatusCode::OK,
            "{local_path} via {base_url}"
        );
        let request = captured
            .lock()
            .await
            .pop()
            .expect("upstream request captured");
        assert_eq!(
            request.path_and_query, expected_upstream,
            "{local_path} via {base_url}"
        );
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer upstream-secret")
        );
    }

    proxy.stop().await.expect("stop test proxy");
    mock_handle.abort();
}

#[tokio::test]
async fn codex_images_generation_aliases_forward_and_record_usage() {
    let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
    let mock_app = Router::new().route(
            "/v1/images/generations",
            post({
                let captured = captured.clone();
                move |request: axum::extract::Request| {
                    let captured = captured.clone();
                    async move {
                        let (parts, body) = request.into_parts();
                        let body = axum::body::to_bytes(body, 1024 * 1024)
                            .await
                            .expect("read mock request body");
                        captured.lock().await.push(CapturedRequest {
                            path_and_query: parts
                                .uri
                                .path_and_query()
                                .map(|value| value.as_str().to_string())
                                .unwrap_or_else(|| parts.uri.path().to_string()),
                            authorization: parts
                                .headers
                                .get(header::AUTHORIZATION)
                                .and_then(|value| value.to_str().ok())
                                .map(ToString::to_string),
                            body: serde_json::from_slice(&body).expect("parse mock request body"),
                        });

                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "application/json")],
                            r#"{"created":1,"data":[{"b64_json":"aW1hZ2U="}],"usage":{"input_tokens":7,"output_tokens":11,"total_tokens":18}}"#,
                        )
                    }
                }
            }),
        );
    let mock_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock upstream");
    let mock_addr = mock_listener.local_addr().expect("mock upstream address");
    let mock_handle = tokio::spawn(async move {
        axum::serve(mock_listener, mock_app)
            .await
            .expect("serve mock upstream");
    });

    let db = Arc::new(Database::memory().expect("memory database"));
    let provider = Provider::with_id(
        "images-api-upstream".to_string(),
        "Images API Upstream".to_string(),
        json!({
            "base_url": format!("http://{mock_addr}/v1"),
            "auth": {"OPENAI_API_KEY": "upstream-secret"}
        }),
        None,
    );
    db.save_provider("codex", &provider)
        .expect("save test provider");
    db.set_current_provider("codex", &provider.id)
        .expect("select test provider");

    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_port: 0,
            enable_logging: true,
            non_streaming_timeout: 10,
            ..ProxyConfig::default()
        },
        db.clone(),
        None,
    );
    let proxy_info = proxy.start().await.expect("start test proxy");
    let client = reqwest::Client::new();
    let aliases = [
        "/images/generations",
        "/v1/images/generations",
        "/v1/v1/images/generations",
        "/codex/v1/images/generations",
    ];

    for (index, path) in aliases.iter().enumerate() {
        let response = client
            .post(format!(
                "http://127.0.0.1:{}{}?client_version=0.145.0",
                proxy_info.port, path
            ))
            .header(header::AUTHORIZATION, "Bearer client-secret")
            .json(&json!({
                "model": "gpt-image-1",
                "prompt": format!("image generation alias {index}")
            }))
            .send()
            .await
            .expect("send images request");

        assert_eq!(response.status(), StatusCode::OK, "alias {path}");
        assert_eq!(
            response.text().await.expect("read proxy response"),
            r#"{"created":1,"data":[{"b64_json":"aW1hZ2U="}],"usage":{"input_tokens":7,"output_tokens":11,"total_tokens":18}}"#,
            "alias {path}"
        );
    }

    let (log_count, input_tokens, output_tokens): (i64, i64, i64) =
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    let totals = {
                        let conn = crate::database::lock_conn!(db.conn);
                        match conn.query_row(
                            "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0)
                             FROM proxy_request_logs WHERE provider_id = ?1",
                            ["images-api-upstream"],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        ) {
                            Ok(totals) => totals,
                            Err(error) => panic!("query images usage logs: {error}"),
                        }
                    };

                    if totals.0 == aliases.len() as i64 {
                        break Ok::<_, AppError>(totals);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("images usage logs were not recorded")
            .expect("read images usage logs");
    assert_eq!(log_count, aliases.len() as i64);
    assert_eq!(input_tokens, 7 * aliases.len() as i64);
    assert_eq!(output_tokens, 11 * aliases.len() as i64);

    let mut full_url_provider = Provider::with_id(
        "images-api-full-url".to_string(),
        "Images API Full URL".to_string(),
        json!({
            "base_url": format!("http://{mock_addr}/v1/responses?api-version=test"),
            "auth": {"OPENAI_API_KEY": "full-url-secret"}
        }),
        None,
    );
    full_url_provider.meta = Some(ProviderMeta {
        is_full_url: Some(true),
        ..ProviderMeta::default()
    });
    db.save_provider("codex", &full_url_provider)
        .expect("save full URL images provider");
    db.set_current_provider("codex", &full_url_provider.id)
        .expect("select full URL images provider");

    let response = client
        .post(format!(
            "http://127.0.0.1:{}/v1/images/generations?client_version=0.145.0",
            proxy_info.port
        ))
        .header(header::AUTHORIZATION, "Bearer client-secret")
        .json(&json!({
            "model": "gpt-image-1",
            "prompt": "image generation full URL"
        }))
        .send()
        .await
        .expect("send full URL images request");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.text().await.expect("read full URL image response"),
        r#"{"created":1,"data":[{"b64_json":"aW1hZ2U="}],"usage":{"input_tokens":7,"output_tokens":11,"total_tokens":18}}"#
    );

    let captured = captured.lock().await;
    assert_eq!(captured.len(), aliases.len() + 1);
    for (index, request) in captured.iter().take(aliases.len()).enumerate() {
        assert_eq!(
            request.path_and_query,
            "/v1/images/generations?client_version=0.145.0"
        );
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer upstream-secret")
        );
        assert_eq!(request.body["model"], "gpt-image-1");
        assert_eq!(
            request.body["prompt"],
            format!("image generation alias {index}")
        );
    }

    let full_url_request = captured.last().expect("full URL image request captured");
    assert_eq!(
        full_url_request.path_and_query,
        "/v1/images/generations?api-version=test&client_version=0.145.0"
    );
    assert_eq!(
        full_url_request.authorization.as_deref(),
        Some("Bearer full-url-secret")
    );
    assert_eq!(full_url_request.body["model"], "gpt-image-1");
    assert_eq!(full_url_request.body["prompt"], "image generation full URL");

    proxy.stop().await.expect("stop test proxy");
    mock_handle.abort();
}
