#![cfg(test)]
use super::*;

#[test]
fn listener_policy_accepts_ip_literals() {
    for address in ["127.0.0.1", "::1", "0.0.0.0", "::", "192.168.1.2"] {
        assert!(validate_listen_address(address).is_ok());
    }
    assert!(validate_listen_address("localhost").is_err());
}

#[tokio::test]
async fn saved_non_loopback_config_without_key_cannot_start_listener() {
    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_address: "0.0.0.0".into(),
            listen_port: 0,
            ..Default::default()
        },
        Arc::new(Database::memory().unwrap()),
        None,
    );
    assert!(proxy
        .start()
        .await
        .unwrap_err()
        .to_string()
        .contains("访问密钥"));
    assert!(!proxy.state.status.read().await.running);
    assert!(proxy.shutdown_tx.read().await.is_none());
}

#[tokio::test]
async fn browser_admission_precedes_cli_and_workbuddy_auth_on_all_listeners() {
    for listener in ["127.0.0.1", "::1", "0.0.0.0", "::", "192.168.1.9"] {
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_address: listener.into(),
                ..Default::default()
            },
            Arc::new(Database::memory().unwrap()),
            None,
        );
        for peer in ["127.0.0.1:1234", "[::1]:1234", "192.168.1.2:1234"] {
            for path in [
                "/health",
                "/v1/responses",
                "/workbuddy/v1/models",
                "/unknown",
            ] {
                for browser in [
                    ("origin", "null"),
                    ("origin", "http://localhost"),
                    ("sec-fetch-site", "Cross-Site"),
                ] {
                    assert_eq!(
                        lan_test_request(&proxy, path, peer, Some(browser)).await,
                        StatusCode::FORBIDDEN,
                        "{listener} {peer} {path}"
                    );
                }
            }
        }
        for safe in [
            None,
            Some(("origin", "")),
            Some(("sec-fetch-site", "same-site")),
        ] {
            assert_eq!(
                lan_test_request(&proxy, "/health", "127.0.0.1:1234", safe).await,
                StatusCode::OK
            );
            assert_eq!(
                lan_test_request(&proxy, "/workbuddy/v1/models", "127.0.0.1:1234", safe).await,
                StatusCode::UNAUTHORIZED
            );
        }
    }
}

#[tokio::test]
async fn workbuddy_accepts_native_credentials_and_rejects_browser_before_route() {
    use tower::Service;
    let db = Arc::new(Database::memory().unwrap());
    let key = db.regenerate_proxy_access_key().unwrap();
    let proxy = ProxyServer::new(ProxyConfig::default(), db, None);
    let mut router = proxy.build_router(1024);
    for (name, value) in [
        ("authorization", format!("Bearer {key}")),
        ("x-api-key", key),
    ] {
        for browser in [false, true] {
            let mut request = http::Request::builder()
                .uri("/workbuddy/v1/models")
                .extension(axum::extract::ConnectInfo(
                    "[::1]:8000".parse::<SocketAddr>().unwrap(),
                ))
                .header("host", "[::1]:15721")
                .header(name, &value);
            if browser {
                request = request.header("origin", "null");
            }
            let response = router
                .call(request.body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            // Authenticated native clients reach WorkBuddy's closed unknown-route handler.
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .unwrap();
            if browser {
                assert_eq!(status, StatusCode::FORBIDDEN);
                assert!(body.is_empty());
            } else {
                assert_eq!(status, StatusCode::NOT_FOUND);
                let payload: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(
                    payload["error"]["code"],
                    crate::services::workbuddy::error::WorkBuddySubscriptionErrorCode::UnknownRoute
                        .as_str()
                );
            }
        }
    }
}

#[tokio::test]
async fn host_admission_uses_bound_interface_and_actual_peer() {
    for (listener, strict) in [
        ("::1", true),
        ("127.0.0.1", true),
        ("127.0.0.2", true),
        ("0.0.0.0", false),
        ("::", false),
        ("192.168.1.9", false),
    ] {
        let proxy = ProxyServer::new(
            ProxyConfig {
                listen_address: listener.into(),
                ..Default::default()
            },
            Arc::new(Database::memory().unwrap()),
            None,
        );
        for (host, expected) in [
            ("LoCALhoST:15721", true),
            ("127.0.0.1", true),
            ("[::1]:80", true),
            ("[0:0:0:0:0:0:0:1]:80", true),
            ("127.0.0.2:8080", listener == "127.0.0.2" || !strict),
            ("[::ffff:127.0.0.2]", listener == "127.0.0.2" || !strict),
            ("127.0.0.3", !strict),
            ("work.LOCALHOST:9000", !strict),
            ("a.b.Local", !strict),
            ("node.internal", !strict),
            ("192.168.1.9:65535", !strict),
            ("[fd00::1]", !strict),
            ("evil.example.com", false),
            ("localhost.evil.example", false),
            ("evil@localhost:80", false),
            ("localhost:wrong", false),
            ("localhost:65536", false),
        ] {
            let status = lan_test_request(
                &proxy,
                "/health",
                "[::ffff:127.0.0.1]:1234",
                Some(("host", host)),
            )
            .await;
            assert_eq!(
                status,
                if expected {
                    StatusCode::OK
                } else {
                    StatusCode::FORBIDDEN
                },
                "{listener} {host}"
            );
        }
        // For a remote peer on a LAN listener, the existing key check decides.
        assert_eq!(
            lan_test_request(
                &proxy,
                "/health",
                "192.168.1.2:1234",
                Some(("host", "gateway.example"))
            )
            .await,
            if strict {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            }
        );
    }
}

#[test]
fn admission_checks_every_header_value() {
    for (name, first, second) in [
        ("origin", "", "null"),
        ("sec-fetch-site", "same-site", "cross-site"),
        ("host", "localhost", "elsewhere.example"),
    ] {
        let mut headers = HeaderMap::new();
        headers.append(name, first.parse().unwrap());
        headers.append(name, second.parse().unwrap());
        assert!(gateway_request_forbidden(
            &headers,
            Some(Ipv4Addr::LOCALHOST.into()),
            true
        ));
    }
}

#[tokio::test]
async fn lan_routes_require_key_and_rotation_revokes_old_key() {
    let db = Arc::new(Database::memory().unwrap());
    let old = db.regenerate_proxy_access_key().unwrap();
    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_address: "0.0.0.0".into(),
            ..Default::default()
        },
        db.clone(),
        None,
    );
    for path in [
        "/health",
        "/status",
        "/v1/messages",
        "/v1/models",
        "/v1/responses",
        "/v1/chat/completions",
        "/v1/responses/compact",
        "/v1/images/generations",
        "/v1/images/edits",
        "/v1/alpha/search",
        "/grokbuild/v1/responses",
        "/opencode/v1/responses",
        "/claude-desktop/v1/models",
        "/v1beta/models",
        "/gemini/v1/models",
    ] {
        for auth in [
            None,
            Some(("x-api-key", "wrong")),
            Some(("authorization", "Bearer wrong")),
        ] {
            assert_eq!(
                lan_test_request(&proxy, path, "192.168.1.2:1234", auth).await,
                StatusCode::UNAUTHORIZED,
                "{path}"
            );
        }
    }
    for (name, value) in [
        ("x-api-key", old.clone()),
        ("authorization", format!("Bearer {old}")),
    ] {
        assert_eq!(
            lan_test_request(&proxy, "/health", "192.168.1.2:1234", Some((name, &value))).await,
            StatusCode::OK
        );
    }
    for peer in ["127.0.0.1:1234", "[::1]:1234", "[::ffff:127.0.0.1]:1234"] {
        assert_eq!(
            lan_test_request(&proxy, "/health", peer, None).await,
            StatusCode::OK
        );
    }
    let new = db.regenerate_proxy_access_key().unwrap();
    proxy.update_access_key(new.clone()).await;
    assert_ne!(new, old);
    assert_eq!(
        lan_test_request(
            &proxy,
            "/health",
            "192.168.1.2:1234",
            Some(("x-api-key", &old))
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        lan_test_request(
            &proxy,
            "/health",
            "192.168.1.2:1234",
            Some(("x-api-key", &new))
        )
        .await,
        StatusCode::OK
    );
    db.set_setting("proxy_access_key", "").unwrap();
    proxy.update_access_key(String::new()).await;
    assert_eq!(
        lan_test_request(&proxy, "/health", "192.168.1.2:1234", None).await,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        lan_test_request(&proxy, "/health", "127.0.0.1:1234", None).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn lan_key_cache_does_not_read_database_per_request() {
    let db = Arc::new(Database::memory().unwrap());
    let key = db.regenerate_proxy_access_key().unwrap();
    let proxy = ProxyServer::new(ProxyConfig::default(), db.clone(), None);
    db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TABLE settings;")
        .unwrap();
    assert_eq!(
        lan_test_request(
            &proxy,
            "/health",
            "192.168.1.2:1234",
            Some(("x-api-key", &key))
        )
        .await,
        StatusCode::OK
    );
    let failed = ProxyServer::new(ProxyConfig::default(), db, None);
    for peer in ["192.168.1.2:1234", "127.0.0.1:1234"] {
        let request = axum::http::Request::builder()
            .uri("/health")
            .extension(axum::extract::ConnectInfo(
                peer.parse::<SocketAddr>().unwrap(),
            ))
            .body(axum::body::Body::empty())
            .unwrap();
        use tower::Service;
        let response = failed.build_router(32).call(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        assert_eq!(body.as_ref(), "局域网代理访问密钥读取失败".as_bytes());
    }
}

#[test]
#[serial_test::serial(proxy_log_capture)]
fn copilot_migration_warning_hides_exchange_and_refresh_details() {
    use super::super::super::providers::copilot_auth::{
        log_copilot_auth_warning, CopilotAuthError,
    };

    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    const SECRET: &str = "fake-copilot-key/+=private";
    let detail = format!("500 Internal Server Error: Authorization: Bearer {SECRET}");
    let exchange_error = CopilotAuthError::CopilotTokenFetchFailed(detail.clone());
    let original = format!("Copilot 令牌获取失败: {detail}");
    assert_eq!(exchange_error.to_string(), original);
    // The legacy migration calls this same warning function before AuthError wrapping.
    log_copilot_auth_warning("迁移时验证 Copilot 订阅失败", &exchange_error);
    assert_eq!(exchange_error.to_string(), original);
    for error in [
        CopilotAuthError::NetworkError(detail.clone()),
        CopilotAuthError::ParseError(detail.clone()),
        CopilotAuthError::IoError(detail),
    ] {
        log_copilot_auth_warning("加载存储失败", &error);
        log_copilot_auth_warning("迁移失败，旧 token 可能已失效", &error);
    }
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert_eq!(logs.len(), 7);
    assert_eq!(
        logs[0],
        "[CopilotAuth] 迁移时验证 Copilot 订阅失败: Copilot token exchange failed"
    );
    for (index, category) in ["network error", "parse error", "IO error"]
        .iter()
        .enumerate()
    {
        assert_eq!(
            logs[1 + index * 2],
            format!("[CopilotAuth] 加载存储失败: {category}")
        );
        assert_eq!(
            logs[2 + index * 2],
            format!("[CopilotAuth] 迁移失败，旧 token 可能已失效: {category}")
        );
    }
    assert!(logs
        .iter()
        .all(|line| !line.contains(SECRET) && !line.contains("Authorization")));
}

#[test]
#[serial_test::serial(proxy_log_capture)]
fn conversion_logs_hide_usage_and_unknown_finish_reason_details() {
    use super::super::super::providers::{
        transform::openai_to_anthropic, transform_responses::build_anthropic_usage_from_responses,
    };

    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    const SECRET: &str = "fake-key";
    // This usage builder is shared by non-streaming and streaming Responses conversion.
    for (input, output) in [(1, 0), (0, 2)] {
        let usage = json!({
            "input_tokens": input,
            "output_tokens": output,
            "Authorization": format!("Bearer {SECRET}")
        });
        assert_eq!(
            build_anthropic_usage_from_responses(Some(&usage)),
            json!({"input_tokens": input, "output_tokens": output})
        );
    }
    let response = json!({
        "id": "response-test", "model": "test-model",
        "choices": [{
            "message": {"content": "unchanged answer"},
            "finish_reason": format!("Authorization: Bearer {SECRET}")
        }],
        "usage": {"prompt_tokens": 3, "completion_tokens": 2}
    });
    assert_eq!(
        openai_to_anthropic(response).unwrap(),
        json!({
            "id": "response-test", "type": "message", "role": "assistant",
            "content": [{"type": "text", "text": "unchanged answer"}],
            "model": "test-model", "stop_reason": "end_turn", "stop_sequence": null,
            "usage": {"input_tokens": 3, "output_tokens": 2}
        })
    );
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert_eq!(
        logs,
        vec![
            "[Responses] Partial usage object: input_tokens=1, output_tokens=0",
            "[Responses] Partial usage object: input_tokens=0, output_tokens=2",
            "[Claude/OpenAI] Unknown finish_reason in non-streaming response: unknown",
        ]
    );
    assert!(logs
        .iter()
        .all(|line| !line.contains(SECRET) && !line.contains("Authorization")));
}

#[tokio::test]
#[serial_test::serial(proxy_log_capture)]
async fn upstream_finish_reason_logs_hide_credentials_and_preserve_output() {
    use super::super::super::providers::{
        streaming::create_anthropic_sse_stream, transform_gemini::gemini_to_anthropic,
    };
    use bytes::Bytes;
    use futures::StreamExt;

    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    const DETAIL: &str = "Authorization: Bearer fake-key";
    let input = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({
            "id":"message-test", "model":DETAIL,
            "choices":[{"delta":{"content":"unchanged answer"}, "finish_reason":DETAIL}],
            "usage":{"prompt_tokens":3,"completion_tokens":2}
        })
    );
    let upstream = futures::stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(input))]);
    let converted = create_anthropic_sse_stream(upstream)
        .collect::<Vec<_>>()
        .await;
    let events: Vec<Value> = converted
        .iter()
        .flat_map(|chunk| {
            String::from_utf8(chunk.as_ref().unwrap().to_vec())
                .unwrap()
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .map(|data| serde_json::from_str(data).unwrap())
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(events
        .iter()
        .any(|event| event.pointer("/message/model") == Some(&json!(DETAIL))));
    assert!(events
        .iter()
        .any(|event| event.pointer("/delta/text") == Some(&json!("unchanged answer"))));
    assert!(events
        .iter()
        .any(
            |event| event.pointer("/delta/stop_reason") == Some(&json!("end_turn"))
                && event["usage"]["output_tokens"] == 2
        ));
    assert_eq!(events.last().unwrap(), &json!({"type":"message_stop"}));
    assert_eq!(gemini_to_anthropic(json!({
                "responseId":"message-test", "modelVersion":DETAIL,
                "candidates":[{"content":{"parts":[{"text":"unchanged answer"}]},"finishReason":DETAIL}],
                "usageMetadata":{"promptTokenCount":3,"totalTokenCount":5}
            })).unwrap(), json!({
                "id":"message-test","type":"message","role":"assistant",
                "content":[{"type":"text","text":"unchanged answer"}], "model":DETAIL,
                "stop_reason":"end_turn","stop_sequence":null,"usage":{"input_tokens":3,"output_tokens":2}
            }));
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert!(logs
        .iter()
        .any(|line| line == "[Claude/OpenRouter] Unknown finish_reason in streaming: unknown"));
    assert!(logs
        .iter()
        .any(|line| line == "[Claude/Gemini] Unknown Gemini finishReason unknown, using end_turn"));
    assert!(logs
        .iter()
        .all(|line| !line.contains("Authorization") && !line.contains("fake-key")));
}

#[test]
#[serial_test::serial(proxy_log_capture)]
fn usage_parser_logs_hide_upstream_json_and_preserve_tokens() {
    use super::super::super::usage::parser::TokenUsage;

    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    const DETAIL: &str = "Authorization: Bearer fake-key";
    assert!(TokenUsage::from_codex_response(&json!({DETAIL:DETAIL})).is_none());
    assert!(TokenUsage::from_codex_response(
        &json!({"usage":{"input_tokens":1,"Authorization":DETAIL}})
    )
    .is_none());
    assert!(
        TokenUsage::from_codex_response_auto(&json!({"usage":{"Authorization":DETAIL}})).is_none()
    );
    let codex = TokenUsage::from_codex_response_auto(&json!({
        "id":DETAIL,"model":DETAIL,"usage":{"input_tokens":3,"output_tokens":2,
        "input_tokens_details":{"cached_tokens":1,"cache_write_tokens":2},"Authorization":DETAIL}
    }))
    .unwrap();
    let events = [json!({"id":DETAIL,"model":DETAIL,"usage":{
        "prompt_tokens":3,"completion_tokens":2,
        "prompt_tokens_details":{"cached_tokens":1,"cache_write_tokens":2},"Authorization":DETAIL
    }})];
    let openai = TokenUsage::from_openai_stream_events(&events).unwrap();
    for usage in [codex, openai] {
        assert_eq!(usage.message_id.as_deref(), Some(DETAIL));
        assert_eq!(
            serde_json::to_value(usage).unwrap(),
            json!({
                "input_tokens":3,"output_tokens":2,"cache_read_tokens":1,
                "cache_creation_tokens":2,"model":DETAIL
            })
        );
    }
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert_eq!(
        logs,
        vec![
            "[Codex] 响应中没有 usage 字段",
            "[Codex] usage 字段缺少 input_tokens 或 output_tokens",
            "[Codex] 无法识别响应格式",
            "[Codex] 检测到 Codex 格式 (input_tokens)",
            "[Codex] 解析 OpenAI 流式事件，共 1 个事件",
            "[Codex] 找到非空 usage 字段",
        ]
    );
    assert!(logs
        .iter()
        .all(|line| !line.contains("Authorization") && !line.contains("fake-key")));
}

#[tokio::test]
#[serial_test::serial(proxy_log_capture)]
async fn responses_event_logs_use_allowlist_and_preserve_stream() {
    use super::super::super::providers::streaming_responses::create_anthropic_sse_stream_from_responses;
    use bytes::Bytes;
    use futures::StreamExt;

    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    const DETAIL: &str = "Authorization: Bearer fake-key";
    let created = format!(
        "data: {}\n\n",
        json!({"type":"response.created","response":{"id":"message-test","model":"test-model"}})
    );
    let tail = format!(
        "data: {}\n\ndata: {}\n\n",
        json!({
            "type":"response.output_text.delta","delta":"unchanged answer","output_index":0,"content_index":0
        }),
        json!({"type":"response.completed","response":{
            "id":"message-test","model":"test-model","status":"completed",
            "output":[{"type":"message","content":[{"type":"output_text","text":"unchanged answer"}]}],
            "usage":{"input_tokens":3,"output_tokens":2}
        }})
    );
    let baseline = format!("{created}{tail}");
    let malicious = format!(
        "{created}event: {DETAIL}\ndata: {{}}\n\ndata: {}\n\n{tail}",
        json!({"type":DETAIL})
    );
    let mut outputs = Vec::new();
    for input in [baseline, malicious] {
        let stream = futures::stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(input))]);
        let chunks = create_anthropic_sse_stream_from_responses(stream)
            .collect::<Vec<_>>()
            .await;
        let output: Vec<u8> = chunks
            .into_iter()
            .flat_map(|chunk| chunk.unwrap().to_vec())
            .collect();
        outputs.push(String::from_utf8(output).unwrap());
    }
    assert_eq!(outputs[0], outputs[1]);
    assert!(outputs[0].contains("unchanged answer"));
    assert!(outputs[0].contains("message_stop"));
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert_eq!(
        logs.iter()
            .filter(|line| line.as_str() == "[Claude/Responses] <<< SSE event: unknown")
            .count(),
        2
    );
    assert!(logs
        .iter()
        .any(|line| line == "[Claude/Responses] <<< SSE event: response.created"));
    assert!(logs
        .iter()
        .all(|line| !line.contains("Authorization") && !line.contains("fake-key")));
}

#[test]
#[serial_test::serial(proxy_log_capture)]
fn incomplete_tool_logs_hide_names_and_preserve_conversion() {
    use super::super::super::providers::transform_responses::responses_to_anthropic;

    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    const DETAIL: &str = "Authorization: Bearer fake-key";
    for arguments in ["[", "[]"] {
        assert_eq!(responses_to_anthropic(json!({
                    "id":"message-test","model":DETAIL,"status":"incomplete",
                    "output":[{"type":"function_call","call_id":DETAIL,"name":DETAIL,"arguments":arguments}],
                    "usage":{"input_tokens":3,"output_tokens":2}
                })).unwrap(), json!({
                    "id":"message-test","type":"message","role":"assistant","model":DETAIL,
                    "content":[{"type":"tool_use","id":DETAIL,"name":DETAIL,"input":{}}],
                    "stop_reason":"max_tokens","stop_sequence":null,"usage":{"input_tokens":3,"output_tokens":2}
                }));
    }
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert_eq!(logs, vec![
                "[Responses] Replacing incomplete function_call arguments with an empty object: invalid JSON",
                "[Responses] Replacing incomplete function_call non-object arguments with an empty object",
            ]);
    assert!(logs
        .iter()
        .all(|line| !line.contains("Authorization") && !line.contains("fake-key")));
}

#[tokio::test]
#[serial_test::serial(proxy_log_capture)]
async fn stream_error_logs_hide_details_and_preserve_client_errors() {
    use super::super::super::providers::{
        streaming::create_anthropic_sse_stream,
        streaming_responses::create_anthropic_sse_stream_from_responses,
    };
    use bytes::Bytes;
    use futures::StreamExt;

    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    const DETAIL: &str = "Authorization: Bearer fake-key";
    for responses in [false, true] {
        let stream = futures::stream::iter(vec![Err::<Bytes, _>(std::io::Error::other(DETAIL))]);
        let chunks = if responses {
            create_anthropic_sse_stream_from_responses(stream)
                .collect::<Vec<_>>()
                .await
        } else {
            create_anthropic_sse_stream(stream)
                .collect::<Vec<_>>()
                .await
        };
        let output: Vec<u8> = chunks
            .into_iter()
            .flat_map(|chunk| chunk.unwrap().to_vec())
            .collect();
        let events: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .map(|data| serde_json::from_str(data).unwrap())
            .collect();
        assert!(events.iter().any(|event| event["type"] == "error"
            && event["error"]["message"] == format!("Stream error: {DETAIL}")));
    }
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert!(logs
        .iter()
        .any(|line| line == "Stream error: upstream stream failed"));
    assert!(logs
        .iter()
        .any(|line| line == "Responses stream error: upstream stream failed"));
    assert!(logs
        .iter()
        .all(|line| !line.contains("Authorization") && !line.contains("fake-key")));
}

#[test]
#[serial_test::serial(proxy_log_capture)]
fn private_key_and_encoding_logs_hide_credentials_and_preserve_results() {
    use super::super::super::{
        body_filter::filter_private_params_with_whitelist,
        content_encoding::decompress_body_with_limit,
    };

    INIT_LOGGER.call_once(|| log::set_logger(&AUTH_TEST_LOGGER).unwrap());
    let previous_level = log::max_level();
    log::set_max_level(log::LevelFilter::Trace);
    *AUTH_TEST_LOGGER.0.lock().unwrap() = Some((std::thread::current().id(), Vec::new()));
    const DETAIL: &str = "Authorization: Bearer fake-key";
    let private_key = format!("_{DETAIL}");
    assert_eq!(
        filter_private_params_with_whitelist(json!({private_key:DETAIL,"answer":"unchanged"}), &[]),
        json!({"answer":"unchanged"})
    );
    assert!(decompress_body_with_limit(DETAIL, b"unchanged body", 1024)
        .unwrap()
        .is_none());
    let (_, logs) = AUTH_TEST_LOGGER.0.lock().unwrap().take().unwrap();
    log::set_max_level(previous_level);
    assert_eq!(
        logs,
        vec![
            "[BodyFilter] 过滤私有参数: count=1",
            "不支持的 content-encoding: unknown，跳过解压",
        ]
    );
    assert!(logs
        .iter()
        .all(|line| !line.contains("Authorization") && !line.contains("fake-key")));
}
