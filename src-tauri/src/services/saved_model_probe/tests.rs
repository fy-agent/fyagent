#![cfg(test)]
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
        let body: Value = serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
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
