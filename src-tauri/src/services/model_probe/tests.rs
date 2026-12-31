#![cfg(test)]
use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::Duration as StdDuration,
};

use crate::provider::Provider;
use crate::proxy::providers::{ClaudeAdapter, ProviderAdapter};
use reqwest::{redirect::Policy, Client};

fn loopback_client() -> Client {
    Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .build()
        .expect("loopback client")
}

fn http_response(status: &str, body: &str) -> Vec<u8> {
    format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
}

fn read_http_request(stream: &mut impl Read) -> String {
    let mut data = Vec::new();
    let mut chunk = [0_u8; 2048];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                data.extend_from_slice(&chunk[..n]);
                if let Some((header_end, body_len)) = http_body_target(&data) {
                    if data.len() >= header_end + body_len {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&data).into_owned()
}

fn http_body_target(data: &[u8]) -> Option<(usize, usize)> {
    let header_end = data.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
    let headers = std::str::from_utf8(&data[..header_end]).ok()?;
    let body_len = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    Some((header_end, body_len))
}

async fn read_fixture_request(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let mut data = Vec::new();
    let mut chunk = [0_u8; 2048];
    loop {
        let size = stream.read(&mut chunk).await.expect("fixture request");
        assert!(size > 0, "fixture request ended early");
        data.extend_from_slice(&chunk[..size]);
        if let Some((header_end, body_len)) = http_body_target(&data) {
            if data.len() >= header_end + body_len {
                return data;
            }
        }
        assert!(data.len() <= 65536, "fixture request must be bounded");
    }
}

fn spawn_server(responses: Vec<Vec<u8>>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    thread::spawn(move || {
        listener.set_nonblocking(false).expect("blocking listener");
        for response in responses {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(StdDuration::from_secs(3)));
                captured
                    .lock()
                    .expect("requests")
                    .push(read_http_request(&mut stream));
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            }
        }
    });
    (format!("http://127.0.0.1:{port}"), requests)
}

fn spec_user_content(spec: &ProbeRequestSpec) -> &str {
    spec.body
        .pointer("/messages/0/content")
        .or_else(|| spec.body.pointer("/input/0/content"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

#[test]
fn explicit_chat_probe_uses_chat_endpoint_and_body() {
    let (spec, model) = build_probe_spec_for_protocol(
        ModelProbeApp::Codex,
        "https://example.test/v1",
        "fixture-key",
        "model-a",
        false,
        Some(ApiProtocol::Chat),
    )
    .unwrap();
    assert_eq!(spec.url, "https://example.test/v1/chat/completions");
    assert_eq!(model, "model-a");
    assert!(spec.body.get("messages").is_some());
    assert!(spec.body.get("input").is_none());
    assert!(build_probe_spec_for_protocol(
        ModelProbeApp::Codex,
        "https://example.test/v1",
        "fixture-key",
        "model-a",
        true,
        Some(ApiProtocol::Chat)
    )
    .is_err());
    assert!(build_probe_spec_for_protocol(
        ModelProbeApp::Claude,
        "https://example.test",
        "fixture-key",
        "model-a",
        false,
        Some(ApiProtocol::Chat)
    )
    .is_err());
}

#[test]
fn restricted_plan_cannot_build_a_generic_probe() {
    assert!(build_probe_spec_for_protocol(
        ModelProbeApp::Codex,
        "https://coding.dashscope.aliyuncs.com/v1",
        "sk-sp-fixture",
        "model-a",
        false,
        Some(ApiProtocol::Chat)
    )
    .is_err());
    assert!(build_probe_spec_for_protocol(
        ModelProbeApp::Codex,
        "https://ark.cn-beijing.volces.com/api/coding/v3",
        "fixture-key",
        "model-a",
        false,
        None
    )
    .is_err());
}

fn spec_for(app: ModelProbeApp, base_url: &str, model_id: &str) -> ProbeRequestSpec {
    build_probe_spec_for_protocol(app, base_url, "sk-test", model_id, false, None)
        .expect("spec")
        .0
}

#[test]
fn each_app_projects_one_determined_url() {
    assert_eq!(
        spec_for(ModelProbeApp::Claude, "https://gateway.example", "m").url,
        "https://gateway.example/v1/messages"
    );
    assert_eq!(
        spec_for(
            ModelProbeApp::Claude,
            "https://gateway.example/anthropic",
            "m"
        )
        .url,
        "https://gateway.example/anthropic/v1/messages"
    );
    assert_eq!(
        spec_for(ModelProbeApp::Claude, "https://gateway.example/v1", "m").url,
        "https://gateway.example/v1/v1/messages"
    );
    assert_eq!(
        spec_for(ModelProbeApp::Codex, "https://gateway.example", "m").url,
        "https://gateway.example/responses"
    );
    assert_eq!(
        spec_for(ModelProbeApp::Codex, "https://gateway.example/v1", "m").url,
        "https://gateway.example/v1/responses"
    );
    assert_eq!(
        spec_for(ModelProbeApp::GrokBuild, "https://gateway.example/v1", "m").url,
        "https://gateway.example/v1/responses"
    );
    assert_eq!(
        spec_for(ModelProbeApp::OpenCode, "https://gateway.example", "m").url,
        "https://gateway.example/chat/completions"
    );
    assert_eq!(
        spec_for(
            ModelProbeApp::OpenCode,
            "https://gateway.example/v1/chat/completions",
            "m"
        )
        .url,
        "https://gateway.example/v1/chat/completions"
    );
    assert_eq!(
        spec_for(ModelProbeApp::WorkBuddy, "https://gateway.example", "m").url,
        "https://gateway.example/v1/chat/completions"
    );
    assert_eq!(
        spec_for(
            ModelProbeApp::WorkBuddy,
            "https://gateway.example/openai",
            "m"
        )
        .url,
        "https://gateway.example/openai/v1/chat/completions"
    );
}

#[test]
fn claude_probe_matches_quick_setup_auth_token_contract() {
    let base = "https://gateway.example/anthropic";
    let token = "sk-ant-test";
    let model = "claude-test";
    let provider = Provider::with_id(
        "fyagent-v2-quick-setup-claude".to_string(),
        "Claude".to_string(),
        json!({
            "env": {
                "ANTHROPIC_BASE_URL": base,
                "ANTHROPIC_AUTH_TOKEN": token,
                "ANTHROPIC_MODEL": model,
            }
        }),
        None,
    );
    let adapter = ClaudeAdapter::new();
    let auth = adapter.extract_auth(&provider).expect("auth");
    let headers = adapter.get_auth_headers(&auth).expect("headers");
    assert_eq!(headers[0].0.as_str(), "authorization");
    assert_eq!(
        headers[0].1.to_str().expect("header value"),
        format!("Bearer {token}")
    );

    let spec =
        build_probe_spec_for_protocol(ModelProbeApp::Claude, base, token, model, false, None)
            .expect("spec")
            .0;
    assert_eq!(
        spec_header(&spec, "authorization"),
        Some("Bearer sk-ant-test")
    );
    assert!(spec_header(&spec, "x-api-key").is_none());
    assert_eq!(spec.url, format!("{base}/v1/messages"));
    assert_eq!(spec.body["max_tokens"], json!(1));
}

#[test]
fn chat_probe_omits_max_tokens_even_for_o_series() {
    let workbuddy = spec_for(ModelProbeApp::WorkBuddy, "https://gateway.example/v1", "o3");
    let opencode = spec_for(
        ModelProbeApp::OpenCode,
        "https://gateway.example/v1",
        "o4-mini",
    );
    assert!(workbuddy.body.get("max_tokens").is_none());
    assert!(opencode.body.get("max_tokens").is_none());
    assert_eq!(workbuddy.body["stream"], json!(true));
    assert_eq!(opencode.body["stream"], json!(true));
    for spec in [&workbuddy, &opencode] {
        assert_eq!(spec_header(spec, "accept"), Some("application/json"));
        assert_eq!(
            spec_header(spec, "user-agent"),
            Some(concat!("FyAgent/", env!("CARGO_PKG_VERSION")))
        );
    }
    assert!(spec_header(&workbuddy, "originator").is_none());
}

#[test]
fn all_apps_pad_probe_input_to_at_least_1k_tokens() {
    let apps = [
        ModelProbeApp::Claude,
        ModelProbeApp::Codex,
        ModelProbeApp::GrokBuild,
        ModelProbeApp::WorkBuddy,
        ModelProbeApp::OpenCode,
    ];
    let expected = probe_user_content();
    assert!(estimate_input_tokens(expected) >= MIN_PROBE_INPUT_TOKENS);
    for app in apps {
        let spec = spec_for(app, "https://gateway.example/v1", "m");
        assert_eq!(spec_user_content(&spec), expected);
        assert_ne!(spec_user_content(&spec), "ping");
    }
}

#[test]
fn default_protocol_matches_product_wire_body() {
    for (app, field) in [
        (ModelProbeApp::Claude, "messages"),
        (ModelProbeApp::Codex, "input"),
        (ModelProbeApp::GrokBuild, "input"),
        (ModelProbeApp::WorkBuddy, "messages"),
        (ModelProbeApp::OpenCode, "messages"),
    ] {
        let spec = spec_for(app, "https://gateway.example", "model-a");
        assert!(spec.body.get(field).is_some());
    }
}

#[test]
fn classifies_model_not_found_from_body() {
    assert_eq!(
        detect_error_category(404, r#"{"error":{"code":"model_not_found"}}"#),
        Some("modelNotFound")
    );
    assert_eq!(detect_error_category(500, "model_not_found"), None);
}

#[test]
fn redacts_api_key_from_error_message() {
    let result = build_result(
        Err(AppError::HttpStatus {
            status: 401,
            body: "invalid key sk-secret-value".to_string(),
        }),
        12,
        "gpt-test",
        "sk-secret-value",
    );
    assert!(!result.success);
    assert!(!result.message.contains("sk-secret-value"));
    assert!(result.message.contains("HTTP 401"));
    assert!(result.message.contains("***"));
}

#[test]
fn redacts_key_before_diagnostic_truncation() {
    let secret = "sk-secret-crossing-diagnostic-boundary";
    let body = format!("{}{}", "x".repeat(ERROR_BODY_MAX_CHARS - 20), secret);
    let result = build_result(Err(http_status_error(401, body)), 1, "gpt-test", secret);
    assert!(!result.message.contains("sk-s"));
    assert!(result.message.chars().count() <= ERROR_BODY_MAX_CHARS + 1);
    let result = build_result(
        Err(http_status_error(401, format!("invalid {secret}"))),
        1,
        "gpt-test",
        secret,
    );
    assert!(result.message.contains("***"));
}

#[tokio::test]
async fn openai_chat_probe_succeeds_on_first_chunk() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n";
    let (base, requests) = spawn_server(vec![http_response("200 OK", body)]);
    let result = probe_with_client(
        &loopback_client(),
        ModelProbeApp::WorkBuddy,
        &format!("{base}/v1"),
        "sk-test",
        "gpt-test",
        false,
    )
    .await
    .expect("probe");
    assert!(result.success);
    assert_eq!(result.model_used, "gpt-test");
    assert_eq!(result.http_status, Some(200));
    let captured = requests.lock().expect("requests").join("\n");
    let captured_lower = captured.to_ascii_lowercase();
    assert!(captured.contains("POST /v1/chat/completions"));
    assert!(captured.contains("Bearer sk-test"));
    assert!(captured.contains("\"stream\":true") || captured.contains("\"stream\": true"));
    assert!(captured_lower.contains("accept: application/json"));
    assert!(!captured_lower.contains("text/event-stream"));
    assert!(!captured.contains("max_tokens"));
    let content_types: Vec<&str> = captured
        .lines()
        .filter(|line| line.to_ascii_lowercase().starts_with("content-type:"))
        .collect();
    assert_eq!(
        content_types,
        ["content-type: application/json"],
        "wire Content-Type must be a single bare application/json, got:\n{captured}"
    );
}

#[tokio::test]
async fn failed_probe_returns_upstream_error_body() {
    let (base, _) = spawn_server(vec![http_response(
        "401 Unauthorized",
        r#"{"error":{"message":"invalid api key"}}"#,
    )]);
    let result = probe_with_client(
        &loopback_client(),
        ModelProbeApp::Claude,
        &base,
        "sk-test",
        "claude-test",
        false,
    )
    .await
    .expect("probe result");
    assert!(!result.success);
    assert_eq!(result.http_status, Some(401));
    assert!(result.message.contains("invalid api key"));
    assert!(result.message.contains("HTTP 401"));
}

#[tokio::test]
async fn rejects_empty_model_before_network() {
    let error = probe_with_client(
        &loopback_client(),
        ModelProbeApp::Codex,
        "https://gateway.example/v1",
        "sk-test",
        "  ",
        false,
    )
    .await
    .expect_err("empty model");
    assert!(error.to_string().contains("模型 ID 为空"));
}

#[tokio::test]
async fn codex_responses_probe_omits_output_limit_and_bounds_actor_header() {
    let body = "event: response.created\ndata: {\"type\":\"response.created\"}\n\n";
    let (base, requests) = spawn_server(vec![http_response("200 OK", body)]);
    let result = probe_with_client(
        &loopback_client(),
        ModelProbeApp::Codex,
        &format!("{base}/v1"),
        "sk-test",
        "gpt-test",
        true,
    )
    .await
    .expect("probe");
    assert!(result.success);
    let captured = requests.lock().expect("requests").join("\n");
    assert!(captured.contains("POST /v1/responses"));
    assert!(!captured.contains("max_output_tokens"));
    assert!(captured.contains(crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER));
    assert!(captured.contains(crate::codex_config::CODEX_IMAGE_EXTENSION_VALUE));
}

#[tokio::test]
async fn claude_probe_sends_bearer_to_claude_code_path() {
    let body = "event: message_start\ndata: {\"type\":\"message_start\"}\n\n";
    let (base, requests) = spawn_server(vec![http_response("200 OK", body)]);
    let result = probe_with_client(
        &loopback_client(),
        ModelProbeApp::Claude,
        &format!("{base}/anthropic"),
        "sk-ant-test",
        "claude-test",
        false,
    )
    .await
    .expect("probe");
    assert!(result.success);
    let captured = requests.lock().expect("requests").join("\n");
    assert!(captured.contains("POST /anthropic/v1/messages"));
    assert!(!captured.contains("POST /anthropic/messages "));
    assert!(captured.contains("Bearer sk-ant-test"));
    assert!(!captured.to_ascii_lowercase().contains("x-api-key"));
    assert!(captured.contains("\"max_tokens\":1") || captured.contains("\"max_tokens\": 1"));
}

#[tokio::test]
async fn http_400_returns_body_without_url_fallback() {
    let (base, requests) = spawn_server(vec![http_response(
        "400 Bad Request",
        r#"{"error":{"message":"invalid_request_error: schema"}}"#,
    )]);
    let result = probe_with_client(
        &loopback_client(),
        ModelProbeApp::Claude,
        &format!("{base}/anthropic"),
        "sk-ant-test",
        "claude-test",
        false,
    )
    .await
    .expect("probe result");
    assert!(!result.success);
    assert_eq!(result.http_status, Some(400));
    assert!(result.message.contains("invalid_request_error: schema"));
    assert_eq!(requests.lock().expect("requests").len(), 1);
    let captured = requests.lock().expect("requests").join("\n");
    assert!(captured.contains("POST /anthropic/v1/messages"));
}

#[tokio::test]
async fn grok_build_probe_uses_responses() {
    let body = "event: response.created\ndata: {\"type\":\"response.created\"}\n\n";
    let (base, requests) = spawn_server(vec![http_response("200 OK", body)]);
    let result = probe_with_client(
        &loopback_client(),
        ModelProbeApp::GrokBuild,
        &format!("{base}/v1"),
        "sk-test",
        "grok-test",
        false,
    )
    .await
    .expect("probe");
    assert!(result.success);
    let captured = requests.lock().expect("requests").join("\n");
    assert!(captured.contains("POST /v1/responses"));
    assert!(!captured.contains("chat/completions"));
    assert!(!captured.contains("max_output_tokens"));
}

#[tokio::test]
async fn opencode_chat_probe_streams_without_event_stream_accept() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\n";
    let (base, requests) = spawn_server(vec![http_response("200 OK", body)]);
    let result = probe_with_client(
        &loopback_client(),
        ModelProbeApp::OpenCode,
        &format!("{base}/v1"),
        "sk-test",
        "o3",
        false,
    )
    .await
    .expect("probe");
    assert!(result.success);
    let captured = requests.lock().expect("requests").join("\n");
    let captured_lower = captured.to_ascii_lowercase();
    assert!(captured.contains("POST /v1/chat/completions"));
    assert!(captured.contains("\"stream\":true") || captured.contains("\"stream\": true"));
    assert!(captured_lower.contains("accept: application/json"));
    assert!(!captured_lower.contains("text/event-stream"));
    assert!(!captured.contains("max_tokens"));
    let content_types: Vec<&str> = captured
        .lines()
        .filter(|line| line.to_ascii_lowercase().starts_with("content-type:"))
        .collect();
    assert_eq!(
        content_types,
        ["content-type: application/json"],
        "wire Content-Type must be a single bare application/json, got:\n{captured}"
    );
}
// These loopback fixtures are protocol evidence only, not upstream compatibility or billing evidence.
#[tokio::test]
async fn short_input_protocol_fixtures_accept_and_reject_without_fallback() {
    for protocol in [
        ProbeProtocol::AnthropicMessages,
        ProbeProtocol::OpenAiChat,
        ProbeProtocol::OpenAiResponses,
    ] {
        for accepted in [true, false] {
            let response = if accepted {
                http_response("200 OK", "data: {}\n\n")
            } else {
                http_response("400 Bad Request", "short input rejected")
            };
            let (base, requests) = spawn_server(vec![response]);
            let app = match protocol {
                ProbeProtocol::AnthropicMessages => ModelProbeApp::Claude,
                ProbeProtocol::OpenAiChat => ModelProbeApp::OpenCode,
                ProbeProtocol::OpenAiResponses => ModelProbeApp::Codex,
            };
            let model = if app == ModelProbeApp::Claude {
                "claude-test"
            } else {
                "o3"
            };
            let (mut spec, _) =
                build_probe_spec_for_protocol(app, &base, "fixture-key", model, false, None)
                    .expect("spec");
            spec.body = request_body_with_content(protocol, model, None, "Reply with one letter.");
            let result = send_stream_request(&loopback_client(), &spec).await;
            assert_eq!(result.is_ok(), accepted);
            let captured = requests.lock().expect("requests");
            assert_eq!(captured.len(), 1);
            assert!(captured[0].contains("Reply with one letter."));
            assert!(!captured[0].contains("Numbered lines"));
            if protocol == ProbeProtocol::AnthropicMessages {
                assert_eq!(spec.body["max_tokens"], 1);
            } else {
                assert!(spec.body.get("max_tokens").is_none());
                assert!(spec.body.get("max_output_tokens").is_none());
            }
        }
    }
}

#[tokio::test]
async fn http_error_timeout_text_is_not_a_retry_trigger() {
    let (base, requests) = spawn_server(vec![http_response(
        "400 Bad Request",
        "timeout abort timed out",
    )]);
    let result = probe_with_client(
        &loopback_client(),
        ModelProbeApp::OpenCode,
        &base,
        "fixture-key",
        "o3",
        false,
    )
    .await
    .expect("result");
    assert_eq!(result.request_count, 1);
    assert_eq!(result.retry_count, 0);
    assert_eq!(requests.lock().expect("requests").len(), 1);
}

#[test]
fn request_ids_require_canonical_rfc4122_v4() {
    assert!(validate_request_id("00000000-0000-4000-8000-000000000000").is_ok());
    for id in [
        "00000000-0000-4000-0000-000000000000",
        "00000000-0000-4000-c000-000000000000",
        "00000000-0000-4000-e000-000000000000",
        "00000000-0000-1000-8000-000000000000",
        "AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA",
        "00000000000040008000000000000000",
    ] {
        assert!(validate_request_id(id).is_err(), "must reject {id}");
    }
}

#[test]
fn cancellation_before_dispatch_is_zero_and_terminal_is_irreversible() {
    let id = uuid::Uuid::new_v4().to_string();
    let (entry, _) = register_probe(&id).expect("register");
    assert_eq!(
        cancel_probe(&id).expect("cancel").phase,
        ProbePhase::Cancelling
    );
    let result = finish_probe(
        &entry,
        Ok(build_result(Ok((200, "test".into())), 1, "test", "")),
        "test",
    )
    .expect("finish");
    assert_eq!(result.terminal, ProbeTerminal::Cancelled);
    assert!(!result.success);
    assert_eq!(result.request_count, 0);
    assert_eq!(
        cancel_probe(&id).expect("again").phase,
        ProbePhase::Cancelled
    );
}

#[test]
fn completed_probe_cannot_be_cancelled_and_ids_cannot_be_reused() {
    let id = uuid::Uuid::new_v4().to_string();
    let (entry, _) = register_probe(&id).expect("register");
    entry.lock().expect("entry").snapshot.request_count = 1;
    finish_probe(
        &entry,
        Ok(build_result(Ok((200, "test".into())), 1, "test", "")),
        "test",
    )
    .expect("finish");
    assert_eq!(
        cancel_probe(&id).expect("late cancel").phase,
        ProbePhase::Completed
    );
    assert!(register_probe(&id).is_err());
    assert!(probe_status("../../arbitrary").is_err());
}

#[tokio::test]
async fn cancel_in_flight_drops_transport_and_suppresses_retry() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let id = uuid::Uuid::new_v4().to_string();
    let probe_id = id.clone();
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let (mut stream, _) = listener.accept().await.expect("accept");
        let request = read_fixture_request(&mut stream).await;
        assert!(!request.is_empty());
        seen_tx.send(()).expect("seen");
        // Server has no response yet; transport cancellation must release the probe promptly.
        let mut byte = [0_u8; 1];
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), stream.read(&mut byte))
                .await
                .expect("socket release deadline")
                .expect("socket EOF"),
            0
        );
    });
    let task = tokio::spawn(async move {
        probe_registered_with_client(
            &loopback_client(),
            &probe_id,
            ModelProbeApp::OpenCode,
            &base,
            "fixture-key",
            "o3",
            false,
            None,
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(2), seen_rx)
        .await
        .expect("dispatch deadline")
        .expect("dispatched");
    assert_eq!(
        cancel_probe(&id).expect("cancel").phase,
        ProbePhase::Cancelling
    );
    let result = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("cancel deadline")
        .expect("join")
        .expect("result");
    assert_eq!(result.terminal, ProbeTerminal::Cancelled);
    assert_eq!(result.request_count, 1);
    assert_eq!(result.retry_count, 0);
    assert_eq!(
        probe_status(&id).expect("terminal").phase,
        ProbePhase::Cancelled
    );
    server.await.expect("server");
}

#[tokio::test]
async fn timeout_retries_once_with_exact_dispatch_counts() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let server = tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let (mut first, _) = listener.accept().await.expect("first");
        assert!(!read_fixture_request(&mut first).await.is_empty());
        // Keep first transport open without a response until the real request timer fires.
        let (mut second, _) = listener.accept().await.expect("second");
        assert!(!read_fixture_request(&mut second).await.is_empty());
        second
            .write_all(&http_response("200 OK", "data: {}\n\n"))
            .await
            .expect("response");
        2_u32
    });
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        probe_with_lifecycle(
            &loopback_client(),
            ModelProbeApp::OpenCode,
            &base,
            "fixture-key",
            "o3",
            false,
            None,
            None,
            Duration::from_millis(500),
        ),
    )
    .await
    .expect("deadline")
    .expect("result");
    assert!(result.success);
    assert_eq!(result.request_count, 2);
    assert_eq!(result.retry_count, 1);
    assert_eq!(server.await.expect("server"), 2);
}

#[tokio::test]
async fn rejects_key_bearing_model_before_network() {
    let error = probe_with_client(
        &loopback_client(),
        ModelProbeApp::Codex,
        "https://gateway.example/v1",
        "fixture-secret",
        "model-fixture-secret",
        false,
    )
    .await
    .expect_err("reject secret model");
    assert!(!error.to_string().contains("fixture-secret"));
}
