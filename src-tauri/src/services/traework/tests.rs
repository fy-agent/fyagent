#![cfg(test)]
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
};

use futures::future;

use super::*;

const SECRET_SENTINEL: &str = "fyagent-trae-secret-sentinel";

fn model_request(
    api_format: &str,
    url_mode: &str,
    url: String,
    api_key: &str,
    allow_loopback: bool,
    allow_private_network: bool,
) -> TraeModelConfigRequest {
    serde_json::from_value(json!({
        "apiFormat": api_format,
        "urlMode": url_mode,
        "url": url,
        "modelId": "test-model",
        "apiKey": api_key,
        "allowNoApiKey": api_key.is_empty(),
        "allowLoopback": allow_loopback,
        "allowPrivateNetwork": allow_private_network
    }))
    .expect("test request must match the closed wire")
}

#[test]
fn validation_wire_is_exact_and_secret_debug_is_redacted() {
    let request = model_request(
        "openai_chat_completions",
        "complete_url",
        "https://api.example.test/v1/chat/completions".to_owned(),
        SECRET_SENTINEL,
        false,
        false,
    );
    let debug = format!("{request:?}");
    assert!(!debug.contains(SECRET_SENTINEL));
    assert!(debug.contains("<redacted>"));

    let result = validate_traework_model_config(request).expect("valid request");
    assert!(Uuid::parse_str(&result.request_id).is_ok());
    assert_eq!(result.state, TraeEndpointProbeTerminalState::Valid);
    let wire = serde_json::to_value(result).unwrap();
    assert_eq!(
        wire.as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<HashSet<_>>(),
        [
            "requestId",
            "state",
            "reasonCode",
            "durationBucket",
            "statusClass"
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    );
    assert_eq!(wire["state"], "valid");
    assert_eq!(wire["reasonCode"], "TRAE_MODEL_CONFIG_VALID");
    assert_eq!(wire["durationBucket"], "lt_1s");
    assert!(wire["statusClass"].is_null());
    assert!(!wire.to_string().contains(SECRET_SENTINEL));
}

#[test]
fn model_request_rejects_unknown_enums_fields_and_secret_collisions() {
    let mut base = json!({
        "apiFormat": "openai_chat_completions",
        "urlMode": "complete_url",
        "url": "https://api.example.test/v1/chat/completions",
        "modelId": "test-model",
        "apiKey": SECRET_SENTINEL,
        "allowNoApiKey": false,
        "allowLoopback": false,
        "allowPrivateNetwork": false
    });
    base["apiFormat"] = json!("gemini");
    assert!(serde_json::from_value::<TraeModelConfigRequest>(base.clone()).is_err());
    base["apiFormat"] = json!("openai_chat_completions");
    base["unexpected"] = json!(true);
    assert!(serde_json::from_value::<TraeModelConfigRequest>(base).is_err());

    let collision = model_request(
        "openai_chat_completions",
        "complete_url",
        "https://api.example.test/v1/chat/completions".to_owned(),
        SECRET_SENTINEL,
        false,
        false,
    );
    let mut collision = collision;
    collision.model_id = format!("model-{SECRET_SENTINEL}");
    assert_eq!(
        validate_traework_model_config(collision).unwrap_err().code,
        TraeErrorCode::CredentialCollision
    );
}

#[test]
fn model_url_policy_rejects_credentials_query_fragment_controls_and_public_http() {
    for invalid in [
        "https://user@example.test/v1/chat/completions",
        "https://example.test/v1/chat/completions?token=x",
        "https://example.test/v1/chat/completions#secret",
        "file:///tmp/endpoint",
        "https://metadata.google.internal/v1/chat/completions",
    ] {
        let request = model_request(
            "openai_chat_completions",
            "complete_url",
            invalid.to_owned(),
            SECRET_SENTINEL,
            false,
            false,
        );
        assert!(
            validate_traework_model_config(request).is_err(),
            "URL must fail closed: {invalid}"
        );
    }

    let public_http = model_request(
        "openai_chat_completions",
        "complete_url",
        "http://203.0.113.1/v1/chat/completions".to_owned(),
        SECRET_SENTINEL,
        true,
        true,
    );
    assert!(validate_traework_model_config(public_http).is_err());
}

#[test]
fn base_url_appends_only_the_closed_format_endpoint() {
    let openai = validate_model_request(model_request(
        "openai_chat_completions",
        "base_url",
        "https://api.example.test/gateway/v1".to_owned(),
        "",
        false,
        false,
    ))
    .unwrap();
    assert_eq!(openai.endpoint.path(), "/gateway/v1/chat/completions");

    let anthropic = validate_model_request(model_request(
        "anthropic_messages",
        "base_url",
        "https://api.example.test/gateway".to_owned(),
        "",
        false,
        false,
    ))
    .unwrap();
    assert_eq!(anthropic.endpoint.path(), "/gateway/v1/messages");
}

#[test]
fn address_policy_blocks_metadata_and_mixed_classes() {
    assert_eq!(
        classify_ip("127.0.0.1".parse().unwrap()),
        AddressClass::Loopback
    );
    assert_eq!(
        classify_ip("10.0.0.1".parse().unwrap()),
        AddressClass::Private
    );
    assert_eq!(
        classify_ip("169.254.169.254".parse().unwrap()),
        AddressClass::Blocked
    );
    assert_eq!(
        classify_ip("fd00:ec2::254".parse().unwrap()),
        AddressClass::Blocked
    );
    assert_eq!(
        classify_ip("8.8.8.8".parse().unwrap()),
        AddressClass::Public
    );

    let mixed = [
        SocketAddr::new("8.8.8.8".parse().unwrap(), 443),
        SocketAddr::new("10.0.0.1".parse().unwrap(), 443),
    ];
    assert_eq!(
        approve_resolved_addresses(&mixed),
        Err(TraeReasonCode::DnsAddressClassMixed)
    );
    let rebinding = [
        SocketAddr::new("8.8.8.8".parse().unwrap(), 443),
        SocketAddr::new("169.254.169.254".parse().unwrap(), 443),
    ];
    assert_eq!(
        approve_resolved_addresses(&rebinding),
        Err(TraeReasonCode::DnsAddressRejected)
    );
}

#[test]
fn request_ids_are_active_unique_and_terminal_cleanup_is_not_exhaustible() {
    let state = TraeEndpointProbeState::default();
    let request_id = Uuid::new_v4().hyphenated().to_string();
    let registration = state.register(&request_id).unwrap();
    assert_eq!(state.active_len(), 1);
    assert!(state.cancel(&request_id).unwrap().cancelled);
    assert!(registration.cancellation().is_cancelled());
    assert_eq!(
        state.register(&request_id).unwrap_err().code,
        TraeErrorCode::DuplicateRequestId
    );
    drop(registration);
    assert_eq!(state.active_len(), 0);
    assert!(!state.cancel(&request_id).unwrap().cancelled);

    // No completed-request history grows without bound. A request ID is
    // rejected only while its cancellation handle is active.
    drop(state.register(&request_id).unwrap());
    for _ in 0..300 {
        let sequential_id = Uuid::new_v4().hyphenated().to_string();
        drop(state.register(&sequential_id).unwrap());
        assert_eq!(state.active_len(), 0);
    }

    assert_eq!(
        state
            .register(&request_id.to_ascii_uppercase())
            .unwrap_err()
            .code,
        TraeErrorCode::InvalidRequestId
    );
}

struct FixedResolver(Vec<SocketAddr>);

impl TraeDnsResolver for FixedResolver {
    fn resolve<'a>(&'a self, _host: &'a str, _port: u16) -> ResolveFuture<'a> {
        let addresses = self.0.clone();
        Box::pin(async move { Ok(addresses) })
    }
}

struct PendingResolver;

impl TraeDnsResolver for PendingResolver {
    fn resolve<'a>(&'a self, _host: &'a str, _port: u16) -> ResolveFuture<'a> {
        Box::pin(future::pending())
    }
}

fn spawn_http_fixture(response: Vec<u8>) -> (u16, mpsc::Receiver<String>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (request_tx, request_rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = Vec::new();
        let mut buffer = [0u8; 4096];
        let mut expected_length = None;
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if expected_length.is_none() {
                if let Some(headers_end) = find_bytes(&request, b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..headers_end]);
                    let content_length = headers
                        .lines()
                        .find_map(|line| {
                            line.strip_prefix("content-length: ")
                                .or_else(|| line.strip_prefix("Content-Length: "))
                        })
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    expected_length = Some(headers_end + 4 + content_length);
                }
            }
            if expected_length.is_some_and(|length| request.len() >= length) {
                break;
            }
        }
        request_tx
            .send(String::from_utf8_lossy(&request).into_owned())
            .unwrap();
        stream.write_all(&response).unwrap();
        stream.flush().unwrap();
    });
    (port, request_rx, handle)
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[tokio::test]
async fn pinned_probe_preserves_host_and_sends_anthropic_secret_once() {
    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec();
    let (port, request_rx, handle) = spawn_http_fixture(response);
    let request = validate_model_request(model_request(
        "anthropic_messages",
        "complete_url",
        format!("http://pinned.fixture.invalid:{port}/v1/messages"),
        SECRET_SENTINEL,
        true,
        false,
    ))
    .unwrap();
    let request_id = Uuid::new_v4();
    let result = probe_with_dependencies(
        request_id,
        request,
        Arc::new(ProbeCancellation::default()),
        &FixedResolver(vec![SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port)]),
        TraeProbeProxyPolicy::Direct,
        ProbeLimits::default(),
    )
    .await;
    assert_eq!(result.state, TraeEndpointProbeTerminalState::Reachable);
    assert_eq!(result.reason_code, TraeReasonCode::EndpointReachable);
    assert_eq!(result.status_class, Some(TraeHttpStatusClass::Success));
    let request = request_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    handle.join().unwrap();
    let request_lower = request.to_ascii_lowercase();
    assert!(request_lower.contains(&format!("host: pinned.fixture.invalid:{port}")));
    assert_eq!(request_lower.matches("x-api-key:").count(), 1);
    assert_eq!(request.matches(SECRET_SENTINEL).count(), 1);
    let body = request.split("\r\n\r\n").nth(1).unwrap_or_default();
    assert!(!body.contains(SECRET_SENTINEL));
    assert!(!serde_json::to_string(&result)
        .unwrap()
        .contains(SECRET_SENTINEL));
}

#[tokio::test]
async fn proxy_policy_fails_closed_before_dns_and_never_falls_back_direct() {
    let request = validate_model_request(model_request(
        "openai_chat_completions",
        "complete_url",
        "https://never-resolved.invalid/v1/chat/completions".to_owned(),
        "",
        false,
        false,
    ))
    .unwrap();
    let result = probe_with_dependencies(
        Uuid::new_v4(),
        request,
        Arc::new(ProbeCancellation::default()),
        &PendingResolver,
        TraeProbeProxyPolicy::Unsupported,
        ProbeLimits::default(),
    )
    .await;
    assert_eq!(
        result.state,
        TraeEndpointProbeTerminalState::NetworkRejected
    );
    assert_eq!(result.reason_code, TraeReasonCode::ProxyDnsPinUnsupported);
}

#[tokio::test]
async fn proxied_probe_uses_shared_proxy_client_and_skips_dns_pin() {
    let response = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec();
    let (port, request_rx, handle) = spawn_http_fixture(response);
    let request = validate_model_request(model_request(
        "openai_chat_completions",
        "complete_url",
        format!("http://127.0.0.1:{port}/v1/chat/completions"),
        SECRET_SENTINEL,
        true,
        false,
    ))
    .unwrap();
    let result = probe_with_dependencies(
        Uuid::new_v4(),
        request,
        Arc::new(ProbeCancellation::default()),
        &PendingResolver,
        TraeProbeProxyPolicy::Proxied,
        ProbeLimits::default(),
    )
    .await;
    assert_eq!(result.state, TraeEndpointProbeTerminalState::Reachable);
    assert_eq!(result.reason_code, TraeReasonCode::EndpointReachable);
    let request = request_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    handle.join().unwrap();
    assert!(request.to_ascii_lowercase().contains("host: 127.0.0.1"));
    assert_eq!(request.matches(SECRET_SENTINEL).count(), 1);
    assert!(!serde_json::to_string(&result)
        .unwrap()
        .contains(SECRET_SENTINEL));
}

#[tokio::test]
async fn pending_dns_is_independently_cancellable_and_bounded_by_deadline() {
    let request = validate_model_request(model_request(
        "openai_chat_completions",
        "complete_url",
        "https://pending.invalid/v1/chat/completions".to_owned(),
        "",
        false,
        false,
    ))
    .unwrap();
    let cancellation = Arc::new(ProbeCancellation::default());
    let cancellation_for_task = Arc::clone(&cancellation);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(10)).await;
        cancellation_for_task.cancel();
    });
    let cancelled = probe_with_dependencies(
        Uuid::new_v4(),
        request,
        cancellation,
        &PendingResolver,
        TraeProbeProxyPolicy::Direct,
        ProbeLimits {
            total_timeout: Duration::from_secs(1),
            ..ProbeLimits::default()
        },
    )
    .await;
    assert_eq!(cancelled.state, TraeEndpointProbeTerminalState::Cancelled);

    let request = validate_model_request(model_request(
        "openai_chat_completions",
        "complete_url",
        "https://pending.invalid/v1/chat/completions".to_owned(),
        "",
        false,
        false,
    ))
    .unwrap();
    let timed_out = probe_with_dependencies(
        Uuid::new_v4(),
        request,
        Arc::new(ProbeCancellation::default()),
        &PendingResolver,
        TraeProbeProxyPolicy::Direct,
        ProbeLimits {
            total_timeout: Duration::from_millis(20),
            ..ProbeLimits::default()
        },
    )
    .await;
    assert_eq!(timed_out.state, TraeEndpointProbeTerminalState::Timeout);
}

struct FixedExecutableResolver(bool);

impl ExecutableResolver for FixedExecutableResolver {
    fn executable_exists(&self, _command: &str) -> bool {
        self.0
    }
}

#[test]
fn mcp_validation_is_exact_no_execute_and_redacts_secret_values() {
    let config = json!({
        "mcpServers": {
            "stdio-server": {
                "command": "trusted-mcp",
                "args": ["--mode", "safe"],
                "env": {"MCP_TOKEN": SECRET_SENTINEL}
            },
            "http-server": {
                "url": "https://mcp.example.test/rpc",
                "headers": {"Authorization": SECRET_SENTINEL}
            }
        }
    });
    let result = validate_external_mcp_config_with(
        ExternalMcpAgentId::TraeWork,
        config,
        &FixedExecutableResolver(true),
    )
    .unwrap();
    assert!(result.valid);
    assert_eq!(result.findings.len(), 2);
    assert_eq!(result.findings[0].transport, TraeMcpTransport::Stdio);
    assert_eq!(result.findings[0].executable_available, Some(true));
    assert!(result.findings[0].has_secrets);
    assert_eq!(result.findings[1].transport, TraeMcpTransport::Http);
    assert_eq!(result.findings[1].executable_available, None);
    assert!(result.findings[1].has_secrets);

    let wire = serde_json::to_string(&result).unwrap();
    assert!(!wire.contains(SECRET_SENTINEL));
    assert!(wire.contains(REDACTED_TEMPLATE_VALUE));
    assert!(wire.contains("TRAE_MCP_SERVER_VALID"));
}

#[test]
fn stdio_explicit_directory_is_not_reported_as_an_executable() {
    let directory = tempfile::tempdir().unwrap();
    assert!(!SystemExecutableResolver.executable_exists(directory.path().to_str().unwrap()));
}

#[test]
fn mcp_validation_reports_closed_reasons_without_secret_values() {
    let config = json!({
        "mcpServers": {
            "missing": {
                "command": "missing-mcp",
                "args": "not-an-array",
                "env": {"TOKEN": SECRET_SENTINEL},
                "extension": true
            },
            "unsafe-http": {
                "url": "https://127.0.0.1/rpc",
                "headers": {"Authorization": SECRET_SENTINEL}
            }
        }
    });
    let result = validate_external_mcp_config_with(
        ExternalMcpAgentId::QoderWork,
        config,
        &FixedExecutableResolver(false),
    )
    .unwrap();
    assert!(!result.valid);
    assert!(result.findings[0]
        .reason_codes
        .contains(&TraeMcpReasonCode::UnknownField));
    assert!(result.findings[0]
        .reason_codes
        .contains(&TraeMcpReasonCode::InvalidArgs));
    assert!(result.findings[0]
        .reason_codes
        .contains(&TraeMcpReasonCode::CommandNotFound));
    assert_eq!(
        result.findings[1].reason_codes,
        vec![TraeMcpReasonCode::UnsafeAddress]
    );
    assert!(!serde_json::to_string(&result)
        .unwrap()
        .contains(SECRET_SENTINEL));
}

#[test]
fn mcp_validation_rejects_mixed_transport_prototype_controls_and_bounds() {
    let mixed = json!({
        "mcpServers": {
            "mixed": {"command": "mcp", "url": "https://mcp.example.test"}
        }
    });
    assert_eq!(
        validate_external_mcp_config_with(
            ExternalMcpAgentId::TraeWork,
            mixed,
            &FixedExecutableResolver(true)
        )
        .unwrap_err()
        .code,
        TraeErrorCode::McpInvalidTransport
    );

    let prototype = json!({"mcpServers": {"__proto__": {"command": "mcp"}}});
    assert_eq!(
        validate_external_mcp_config_with(
            ExternalMcpAgentId::TraeWork,
            prototype,
            &FixedExecutableResolver(true)
        )
        .unwrap_err()
        .code,
        TraeErrorCode::McpInvalidServer
    );

    let control = json!({
        "mcpServers": {"server": {"command": "mcp\nserver"}}
    });
    let result = validate_external_mcp_config_with(
        ExternalMcpAgentId::TraeWork,
        control,
        &FixedExecutableResolver(true),
    )
    .unwrap();
    assert!(result.findings[0]
        .reason_codes
        .contains(&TraeMcpReasonCode::ControlCharacter));

    let oversized = json!({
        "mcpServers": {"server": {"command": "mcp", "args": ["x".repeat(MAX_MCP_CONFIG_BYTES)]}}
    });
    assert_eq!(
        validate_external_mcp_config_with(
            ExternalMcpAgentId::TraeWork,
            oversized,
            &FixedExecutableResolver(true)
        )
        .unwrap_err()
        .code,
        TraeErrorCode::McpConfigTooLarge
    );
}

#[test]
fn external_mcp_agent_id_and_error_dto_are_closed() {
    assert!(serde_json::from_str::<ExternalMcpAgentId>("\"qoderwork\"").is_ok());
    assert!(serde_json::from_str::<ExternalMcpAgentId>("\"trae-work\"").is_ok());
    assert!(serde_json::from_str::<ExternalMcpAgentId>("\"codex\"").is_err());
    assert_eq!(
        serde_json::to_value(TraeErrorDto::new(TraeErrorCode::InvalidUrl)).unwrap(),
        json!({"code": "TRAE_INVALID_URL"})
    );
}
