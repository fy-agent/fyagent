use super::*;

#[test]
fn upstream_diagnostics_never_include_untrusted_error_body() {
    for status in [401, 429, 500] {
        let error = ProxyError::UpstreamError { status, body: Some(
            r#"{"error":{"message":"Authorization: Bearer fake-key/+ refreshed-token fake-key%2F%2B private-prompt"}}"#.repeat(100)
        ) };
        let (_, retry) = build_retryable_failure_log("test", 1, 2, &error);
        let (_, terminal) = build_terminal_failure_log(2, 2, Some(&error)).unwrap();
        for message in [
            retry,
            terminal,
            error.to_string(),
            super::super::error_mapper::get_log_error_message(&error),
        ] {
            assert!(message.contains(&status.to_string()));
            assert!(message.len() <= 256);
            for secret in [
                "Authorization",
                "fake-key",
                "refreshed-token",
                "private-prompt",
                "%2F%2B",
            ] {
                assert!(!message.contains(secret), "diagnostic leaked {secret}");
            }
        }
    }
}

#[tokio::test]
async fn free_text_failures_store_fixed_health_and_status_summaries() {
    let db = Arc::new(Database::memory().unwrap());
    let mut forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    forwarder.router = Arc::new(ProviderRouter::new(db.clone()));
    let provider = test_provider_with_type(None);
    db.save_provider("claude", &provider).unwrap();
    let detail = "500 Internal Server Error: Authorization: Bearer fake-copilot-key/+=private";
    for error in [
        ProxyError::AuthError(format!("GitHub Copilot 认证失败: {detail}")),
        ProxyError::ForwardFailed(format!("Proxy CONNECT rejected: {detail}")),
        ProxyError::ConfigError(detail.into()),
        ProxyError::Timeout(detail.into()),
    ] {
        assert_eq!(
            forwarder.categorize_proxy_error(&error, &provider),
            ErrorCategory::Retryable
        );
        let summary = summarize_proxy_error(&error);
        assert_eq!(
            summary,
            super::super::error_mapper::get_log_error_message(&error)
        );
        forwarder
            .record_provider_failure(
                &provider,
                "claude",
                false,
                &error,
                format!("Provider {} 失败: {summary}", provider.name),
            )
            .await;
        let health = db
            .get_provider_health(&provider.id, "claude")
            .await
            .unwrap();
        assert_eq!(health.last_error.as_deref(), Some(summary.as_str()));
        assert_eq!(
            forwarder.status.read().await.last_error.as_deref(),
            Some(format!("Provider {} 失败: {summary}", provider.name).as_str())
        );
        let (_, terminal) = build_terminal_failure_log(2, 2, Some(&error)).unwrap();
        assert!(terminal.contains(&summary));
        assert!(!terminal.contains("fake-copilot-key"));
        assert!(!summary.contains("Authorization"));
    }
    let error = ProxyError::InvalidRequest(detail.into());
    let failure = forwarder
        .finish_neutral_failure(error, &provider, "claude", false)
        .await;
    assert!(matches!(failure.error, ProxyError::InvalidRequest(message) if message == detail));
    assert_eq!(
        forwarder.status.read().await.last_error.as_deref(),
        Some("无效的请求: invalid request")
    );
    assert_eq!(
        db.get_provider_health(&provider.id, "claude")
            .await
            .unwrap()
            .consecutive_failures,
        4
    );
}

#[tokio::test]
async fn success_error_envelope_logs_never_include_body_secrets() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let secret = "sk-test-2xx-body-secret";
    for anthropic in [true, false] {
        // 类型、code 和 message 都是不可信的上游正文。
        let body = json!({
            "type": "error", "status": "failed",
            "error": {"type": secret, "code": secret, "message": secret}
        });
        let response = ProxyResponse::buffered(
            StatusCode::OK,
            HeaderMap::new(),
            Bytes::from(serde_json::to_vec(&body).unwrap()),
        );
        let result = if anthropic {
            forwarder
                .validate_codex_anthropic_success_response(response)
                .await
        } else {
            forwarder
                .validate_responses_success_response(response)
                .await
        };
        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("HTTP 200 error envelope must fail validation"),
        };
        assert!(matches!(&error, ProxyError::TransformError(_)));
        assert!(!error.to_string().contains(secret));
        let persisted = super::super::error_mapper::get_log_error_message(&error);
        assert_eq!(persisted, "请求/响应转换错误: transformation failed");
        for message in [
            persisted,
            summarize_proxy_error(&error),
            build_retryable_failure_log("test-provider", 1, 1, &error).1,
            build_retryable_failure_log("test-provider", 1, 2, &error).1,
            build_terminal_failure_log(2, 2, Some(&error)).unwrap().1,
        ] {
            assert!(!message.contains(secret), "secret leaked: {message}");
        }
    }
}

#[tokio::test]
async fn success_error_envelopes_preserve_retry_and_client_details() {
    use axum::response::IntoResponse;

    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let message = "thinking.budget_tokens: Input should be greater than or equal to 1024; fake-json-key/+=private";
    for anthropic in [true, false] {
        let body = json!({"type": "error", "status": "failed",
            "error": {"type": "invalid_request_error", "message": message}});
        let response = ProxyResponse::buffered(
            StatusCode::OK,
            HeaderMap::new(),
            Bytes::from(serde_json::to_vec(&body).unwrap()),
        );
        let result = if anthropic {
            forwarder
                .validate_codex_anthropic_success_response(response)
                .await
        } else {
            forwarder
                .validate_responses_success_response(response)
                .await
        };
        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("HTTP 200 error envelope must fail validation"),
        };
        let internal = extract_error_message(&error).unwrap();
        assert!(internal.contains(message));
        assert!(should_rectify_thinking_budget(
            Some(&internal),
            &forwarder.rectifier_config
        ));
        assert!(!error.to_string().contains("fake-json-key"));
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            value["error"]["message"],
            format!("格式转换错误: {internal}")
        );
    }
}

#[test]
fn single_provider_retryable_log_uses_single_provider_code() {
    let error = ProxyError::UpstreamError {
        status: 429,
        body: Some(r#"{"error":{"message":"rate limit exceeded"}}"#.to_string()),
    };

    let (code, message) = build_retryable_failure_log("PackyCode-response", 1, 1, &error);

    assert_eq!(code, log_fwd::SINGLE_PROVIDER_FAILED);
    assert!(message.contains("Provider PackyCode-response 请求失败"));
    assert!(message.contains("上游 HTTP 429"));
    // 日志保留固定 HTTP 分类，用于诊断失败原因。
    assert!(message.contains("rate limit exceeded"));
    assert!(!message.contains("切换下一个"));
}

#[test]
fn multi_provider_retryable_log_keeps_failover_wording() {
    let error = ProxyError::Timeout("upstream timed out after 30s".to_string());

    let (code, message) = build_retryable_failure_log("primary", 1, 3, &error);

    assert_eq!(code, log_fwd::PROVIDER_FAILED_RETRY);
    assert!(message.contains("继续尝试下一个 (1/3)"));
    assert!(message.contains("请求超时"));
}

#[test]
fn single_provider_has_no_terminal_all_failed_log() {
    assert!(build_terminal_failure_log(1, 1, None).is_none());
}

#[test]
fn multi_provider_terminal_log_contains_last_error_summary() {
    let error = ProxyError::ForwardFailed("connection reset by peer".to_string());

    let (code, message) =
        build_terminal_failure_log(2, 2, Some(&error)).expect("expected terminal log");

    assert_eq!(code, log_fwd::ALL_PROVIDERS_FAILED);
    assert!(message.contains("已尝试 2/2 个 Provider，均失败"));
    assert!(message.contains("connection reset by peer"));
}

#[test]
fn summarize_text_for_log_collapses_whitespace_and_truncates() {
    let summary = summarize_text_for_log("line1\n\n line2   line3", 12);

    assert_eq!(summary, "line1 line2...");
}

#[test]
fn upstream_loop_guard_compares_parsed_host_and_effective_port() {
    let listener = "192.168.1.20:80".parse().unwrap();
    for url in [
        "http://localhost/v1",
        "http://LOCALHOST.:80",
        "http://app.localhost",
        "http://127.0.0.2",
        "http://[::1]",
        "http://[::ffff:127.0.0.1]",
        "http://0.0.0.0",
        "http://[::]",
        "http://192.168.1.20/v1",
    ] {
        let error = check_upstream_listener(url, listener).unwrap_err();
        assert_eq!(error.status_code(), StatusCode::BAD_REQUEST, "{url}");
    }
    for url in [
        "http://127.0.0.1:49152",
        "https://localhost/v1",
        "http://localhost.example",
        "http://192.168.1.21",
        "http://example.test/127.0.0.1:80",
    ] {
        check_upstream_listener(url, listener).unwrap();
    }
}

#[test]
fn invalid_client_history_is_not_retryable() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let provider = test_provider_with_type(None);
    assert_eq!(
        forwarder.categorize_proxy_error(
            &ProxyError::InvalidRequest("invalid historical tool arguments".to_string()),
            &provider,
        ),
        ErrorCategory::NonRetryable
    );
}

#[test]
fn official_codex_failures_are_not_retryable() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    let mut provider = test_provider_with_type(None);
    provider.id = "codex-official".to_string();
    provider.category = Some("official".to_string());

    for error in [
        ProxyError::AuthError("restart Codex".to_string()),
        ProxyError::UpstreamError {
            status: 401,
            body: None,
        },
        ProxyError::UpstreamError {
            status: 403,
            body: None,
        },
        ProxyError::UpstreamError {
            status: 429,
            body: None,
        },
        ProxyError::Timeout("timeout".to_string()),
    ] {
        assert_eq!(
            forwarder.categorize_proxy_error(&error, &provider),
            ErrorCategory::NonRetryable
        );
    }
}

#[test]
fn managed_subscription_auth_failures_never_fail_over_to_another_balance() {
    let forwarder = test_forwarder(Duration::ZERO, Duration::ZERO);
    for kind in [Some("xai_oauth"), Some("codex_oauth"), None] {
        let provider = test_provider_with_type(kind);
        for error in [
            ProxyError::AuthError("Synthetic credential failure".into()),
            ProxyError::UpstreamError {
                status: 401,
                body: None,
            },
            ProxyError::UpstreamError {
                status: 403,
                body: None,
            },
        ] {
            assert_eq!(
                forwarder.categorize_proxy_error(&error, &provider),
                if kind.is_some() {
                    ErrorCategory::NonRetryable
                } else {
                    // Ordinary API-key Providers keep their existing policy.
                    ErrorCategory::Retryable
                }
            );
        }
    }
}
