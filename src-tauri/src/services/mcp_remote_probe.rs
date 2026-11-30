//! Read-only Streamable HTTP initialize probe for a saved MCP server.
use std::time::{Duration, Instant};

use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE, USER_AGENT},
    Client, Response, Url,
};
use serde::Serialize;
use serde_json::{json, Value};
use url::Host;

use crate::store::AppState;

const BODY_LIMIT: usize = 64 * 1024;
const REQUEST_ID: u64 = 1;
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteMcpProbeCategory {
    HandshakeOk,
    AuthRequired,
    ProtocolMismatch,
    Timeout,
    NetworkError,
}

use RemoteMcpProbeCategory::*;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMcpProbeResult {
    pub category: RemoteMcpProbeCategory,
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub http_status: Option<u16>,
    pub message: String,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub protocol_version: Option<String>,
    pub verified_at_ms: i64,
    pub plaintext_http: bool,
}

fn remote_url(spec: &Value) -> Result<Url, String> {
    let raw = spec
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if spec
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("stdio"))
        || spec.get("command").is_some()
        || raw.is_empty()
    {
        return Err("仅支持已保存的远程 HTTP MCP，无法探测 stdio 或本地命令。".into());
    }
    if !raw.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
    }) {
        return Err("远程 MCP URL 仅支持 http:// 或 https://。".into());
    }
    let url = Url::parse(raw).map_err(|_| "远程 MCP URL 无效。")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("远程 MCP URL 不能包含用户名或密码。".into());
    }
    Ok(url)
}

fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name.trim_end_matches('.') == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback())
        }
        None => false,
    }
}

fn plaintext_http(url: &Url) -> bool {
    url.scheme() == "http" && !loopback(url)
}

fn custom_headers(spec: &Value) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for key in ["http_headers", "headers"] {
        for (name, value) in spec[key].as_object().into_iter().flatten() {
            let (Ok(name), Some(mut value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                value.as_str().and_then(|s| HeaderValue::from_str(s).ok()),
            ) else {
                continue;
            };
            // The client owns the payload, routing, framing and protocol negotiation.
            if matches!(
                name.as_str(),
                "content-type"
                    | "accept"
                    | "user-agent"
                    | "content-length"
                    | "transfer-encoding"
                    | "host"
                    | "connection"
                    | "upgrade"
                    | "proxy-authorization"
            ) {
                continue;
            }
            value.set_sensitive(true);
            let _ = headers.try_insert(name, value);
        }
    }
    headers
}

type RpcReply = Result<Value, RemoteMcpProbeCategory>;

fn rpc_reply(bytes: &[u8]) -> Option<RpcReply> {
    let mut reply: Value = serde_json::from_slice(bytes).ok()?;
    if reply["jsonrpc"] != "2.0"
        || reply["id"].as_u64() != Some(REQUEST_ID)
        || reply.get("method").is_some()
    {
        return None;
    }
    if let Some(error) = reply.get("error") {
        let message = error["message"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let auth = matches!(error["code"].as_i64(), Some(401 | 403))
            || [
                "unauthorized",
                "unauthenticated",
                "authentication required",
                "invalid token",
                "invalid_token",
                "forbidden",
                "access token required",
            ]
            .iter()
            .any(|s| message.contains(s));
        return Some(Err(if auth && reply.get("result").is_none() {
            AuthRequired
        } else {
            ProtocolMismatch
        }));
    }
    let result = reply.get_mut("result")?;
    let initialized = result["protocolVersion"].as_str().is_some_and(|version| {
        version.len() == 10
            && chrono::NaiveDate::parse_from_str(version, "%Y-%m-%d")
                .is_ok_and(|date| date.to_string() == version)
    }) && result["capabilities"].is_object()
        && result["serverInfo"]["name"]
            .as_str()
            .is_some_and(|name| !name.trim().is_empty());
    Some(if initialized {
        Ok(result.take())
    } else {
        Err(ProtocolMismatch)
    })
}

/// Reassemble all data fields of one dispatched SSE event.
fn event_reply(bytes: &[u8]) -> Option<RpcReply> {
    let event = std::str::from_utf8(bytes).ok()?;
    let data = event
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|line| line.strip_prefix(' ').unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n");
    rpc_reply(data.as_bytes())
}

fn status_failure(status: u16) -> Option<RemoteMcpProbeCategory> {
    match status {
        200..=299 => None,
        401 | 403 => Some(AuthRequired),
        408 => Some(Timeout),
        429 | 500..=599 => Some(NetworkError),
        _ => Some(ProtocolMismatch),
    }
}

fn network_failure(error: reqwest::Error) -> RemoteMcpProbeCategory {
    if error.is_timeout() {
        Timeout
    } else {
        NetworkError
    }
}

async fn read_reply(mut response: Response) -> RpcReply {
    if let Some(category) = status_failure(response.status().as_u16()) {
        return Err(category);
    }
    let sse = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.split(';').next())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("text/event-stream"));
    let mut body = Vec::new();
    let mut event_start = 0;
    while let Some(chunk) = response.chunk().await.map_err(network_failure)? {
        let start = body.len();
        let remaining = BODY_LIMIT - start;
        body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if sse {
            for end in start..body.len() {
                if body[end] == b'\n'
                    && (body[..=end].ends_with(b"\n\n") || body[..=end].ends_with(b"\n\r\n"))
                {
                    if let Some(reply) = event_reply(&body[event_start..=end]) {
                        return reply;
                    }
                    event_start = end + 1;
                }
            }
        }
        if chunk.len() > remaining {
            return Err(ProtocolMismatch);
        }
    }
    // Some endpoints end a single data line with EOF instead of a blank line.
    if sse {
        event_reply(&body[event_start..])
    } else {
        rpc_reply(&body)
    }
    .unwrap_or(Err(ProtocolMismatch))
}

fn metadata(value: &Value, headers: &HeaderMap, url: &Url) -> Option<String> {
    let value = value.as_str()?.trim();
    // Only expose short identity fields; a server can reflect request credentials even here.
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return None;
    }
    for secret in headers
        .values()
        .filter_map(|v| std::str::from_utf8(v.as_bytes()).ok())
        .map(str::trim)
    {
        if (!secret.is_empty() && value.contains(secret))
            || secret
                .split_once(' ')
                .is_some_and(|(_, token)| !token.is_empty() && value.contains(token.trim()))
        {
            return None;
        }
    }
    if url
        .query_pairs()
        .any(|(_, secret)| !secret.is_empty() && value.contains(secret.as_ref()))
    {
        return None;
    }
    for segment in url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
    {
        let decoded = percent_encoding::percent_decode_str(segment).decode_utf8_lossy();
        if value.contains(segment) || value.contains(decoded.as_ref()) {
            return None;
        }
    }
    Some(value.to_owned())
}

fn initialize_request(client: &Client, url: &Url, headers: HeaderMap) -> reqwest::RequestBuilder {
    let body = json!({
        "jsonrpc": "2.0",
        "id": REQUEST_ID,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "FyAgent", "version": VERSION},
        }
    })
    .to_string()
    .into_bytes();
    client
        .post(url.clone())
        .headers(headers)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header(USER_AGENT, concat!("FyAgent/", env!("CARGO_PKG_VERSION")))
        .body(body)
}

pub async fn probe_remote_mcp_server(
    state: &AppState,
    id: &str,
) -> Result<RemoteMcpProbeResult, String> {
    let server = state
        .db
        .get_mcp_server(id)
        .map_err(|_| "无法读取已保存的 MCP 配置。")?
        .ok_or("未找到已保存的 MCP 服务器。")?;
    let url = remote_url(&server.server)?;
    let mut builder = Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    if loopback(&url) {
        builder = builder.no_proxy();
    }
    let client = builder.build().map_err(|_| "无法初始化 MCP 握手客户端。")?;
    let headers = custom_headers(&server.server);
    let started = Instant::now();
    let response = initialize_request(&client, &url, headers.clone())
        .send()
        .await;
    let (http_status, reply) = match response {
        Ok(response) => (Some(response.status().as_u16()), read_reply(response).await),
        Err(error) => (None, Err(network_failure(error))),
    };
    Ok(probe_result(
        reply,
        http_status,
        started.elapsed(),
        &headers,
        &url,
    ))
}

fn probe_result(
    reply: RpcReply,
    http_status: Option<u16>,
    elapsed: Duration,
    headers: &HeaderMap,
    url: &Url,
) -> RemoteMcpProbeResult {
    let category = reply.as_ref().err().copied().unwrap_or(HandshakeOk);
    let result = reply.unwrap_or(Value::Null);
    RemoteMcpProbeResult {
        category,
        ok: category == HandshakeOk,
        latency_ms: Some(elapsed.as_millis() as u64),
        http_status,
        message: match category {
            HandshakeOk => "MCP initialize 握手成功。",
            AuthRequired => "远程 MCP 要求身份验证，请检查 Token 或自定义请求头。",
            ProtocolMismatch => {
                "未收到匹配的 MCP initialize 响应，请检查接口路径、协议版本或是否需要旧版 SSE。"
            }
            Timeout => "远程 MCP 握手超时。",
            NetworkError => "无法完成远程 MCP 请求，请检查网络、TLS 和服务状态。",
        }
        .into(),
        server_name: metadata(&result["serverInfo"]["name"], headers, url),
        server_version: metadata(&result["serverInfo"]["version"], headers, url),
        protocol_version: metadata(&result["protocolVersion"], headers, url),
        verified_at_ms: chrono::Utc::now().timestamp_millis(),
        plaintext_http: plaintext_http(url),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{stream, StreamExt};
    use reqwest::Body;

    const JSON_REPLY: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"capabilities":{},"serverInfo":{"name":"test-mcp","version":"1.2"},"protocolVersion":"2025-11-25"}}"#;

    fn response(status: u16, content_type: &str, body: impl Into<Body>) -> Response {
        http::Response::builder()
            .status(status)
            .header(CONTENT_TYPE, content_type)
            .body(body.into())
            .unwrap()
            .into()
    }

    #[test]
    fn rejects_local_commands_and_unsafe_urls_without_echoing_input() {
        for spec in [
            json!({"type":"stdio","command":"test", "url":"https://example.com"}),
            json!({"command":"test"}),
            json!({"command":"test","url":"https://example.com"}),
            json!({"type":"http"}),
            json!({"url":"http:example.com"}),
            json!({"url":"file:///example"}),
            json!({"url":"https://secret-value@example.com"}),
            json!({"url":"http://user:secret-value@example.com"}),
        ] {
            assert!(!remote_url(&spec).unwrap_err().contains("secret-value"));
        }
    }

    #[test]
    fn flags_only_cleartext_non_loopback_urls() {
        for (raw, expected) in [
            ("http://example.com/mcp", true),
            ("http://127.0.0.1:8080/mcp", false),
            ("http://127.0.0.2/mcp", false),
            ("http://[::1]/mcp", false),
            ("http://localhost/mcp", false),
            ("https://example.com/mcp", false),
        ] {
            let url = remote_url(&json!({"url":raw})).unwrap();
            assert_eq!(plaintext_http(&url), expected);
        }
    }

    #[tokio::test]
    async fn extracts_identity_from_json_initialize_reply() {
        let url = Url::parse("https://example.com").unwrap();
        let reply = read_reply(response(200, "application/json", JSON_REPLY)).await;
        let result = probe_result(reply, Some(200), Duration::ZERO, &HeaderMap::new(), &url);
        assert!(result.ok);
        assert_eq!(result.category, HandshakeOk);
        assert_eq!(result.server_name.as_deref(), Some("test-mcp"));
        assert_eq!(result.server_version.as_deref(), Some("1.2"));
        assert_eq!(result.protocol_version.as_deref(), Some("2025-11-25"));
    }

    #[tokio::test]
    async fn reads_split_sse_event_without_waiting_for_connection_close() {
        let frames = [
            ": ping\n\n",
            "data: {\"jsonrpc\":\"2.0\",\r\n",
            "data: \"id\":1,\"result\":{\"capabilities\":{\"tools\":{}},\r\n",
            "data: \"protocolVersion\":\"2025-11-25\",\"serverInfo\":{\"name\":\"sse\"}}}\r\n",
            "\r",
            "\n",
        ];
        let body = Body::wrap_stream(
            stream::iter(frames.map(Ok::<_, std::io::Error>)).chain(stream::pending()),
        );
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            read_reply(response(200, "text/event-stream; charset=utf-8", body)),
        )
        .await
        .unwrap();
        assert_eq!(
            result,
            Ok(
                json!({"capabilities":{"tools":{}},"protocolVersion":"2025-11-25","serverInfo":{"name":"sse"}})
            )
        );
    }

    #[test]
    fn initialize_requires_a_dated_protocol_capabilities_object_and_server_name() {
        let complete = json!({"protocolVersion":"2025-11-25","capabilities":{},"serverInfo":{"name":"identity"}});
        for (field, invalid_values) in [
            (
                "protocolVersion",
                vec![
                    Value::Null,
                    json!(7),
                    json!(""),
                    json!("latest"),
                    json!("2025-02-30"),
                    json!("2025-2-03"),
                ],
            ),
            ("capabilities", vec![Value::Null, json!([]), json!(true)]),
            (
                "serverInfo",
                vec![Value::Null, json!("name"), json!({}), json!({"name":" "})],
            ),
        ] {
            let mut missing = complete.clone();
            missing.as_object_mut().unwrap().remove(field);
            let invalid = invalid_values.into_iter().map(|value| {
                let mut result = complete.clone();
                result[field] = value;
                result
            });
            for result in std::iter::once(missing).chain(invalid) {
                let wire = json!({"id":1,"jsonrpc":"2.0","result":result});
                assert_eq!(
                    rpc_reply(&serde_json::to_vec(&wire).unwrap()),
                    Some(Err(ProtocolMismatch)),
                    "{result}"
                );
            }
        }
    }

    #[tokio::test]
    async fn classifies_failed_statuses_and_malformed_replies() {
        for (status, body, expected) in [
            (401, JSON_REPLY, AuthRequired),
            (403, "", AuthRequired),
            (405, "", ProtocolMismatch),
            (502, JSON_REPLY, NetworkError),
            (200, "", ProtocolMismatch),
            (200, "<html>Login</html>", ProtocolMismatch),
            (200, "{}", ProtocolMismatch),
            (
                200,
                r#"{"id":1,"jsonrpc":"2.0","method":"initialize","result":{}}"#,
                ProtocolMismatch,
            ),
            (
                200,
                r#"{"id":1,"jsonrpc":"2.0","error":{"code":-32601,"message":"Method not found"}}"#,
                ProtocolMismatch,
            ),
            (
                200,
                r#"{"id":1,"jsonrpc":"2.0","error":{"code":-32000,"message":"Unauthorized"}}"#,
                AuthRequired,
            ),
            (
                200,
                r#"{"id":2,"jsonrpc":"2.0","result":{}}"#,
                ProtocolMismatch,
            ),
            (
                200,
                r#"{"id":1,"jsonrpc":"1.0","result":{}}"#,
                ProtocolMismatch,
            ),
            (
                200,
                r#"{"id":1,"jsonrpc":"2.0","result":null}"#,
                ProtocolMismatch,
            ),
        ] {
            assert_eq!(
                read_reply(response(status, "application/json", body)).await,
                Err(expected)
            );
        }
    }

    #[tokio::test]
    async fn accepts_exactly_64_kib_json_without_content_length() {
        let body = Body::wrap_stream(stream::iter([
            Ok::<_, std::io::Error>(JSON_REPLY.to_string()),
            Ok(" ".repeat(BODY_LIMIT - JSON_REPLY.len())),
        ]));
        let response = response(200, "application/json", body);
        assert_eq!(response.content_length(), None);
        assert!(read_reply(response).await.is_ok());
    }

    #[test]
    fn builds_initialize_post_with_single_protocol_headers() {
        let client = Client::builder().no_proxy().build().unwrap();
        let url = Url::parse("http://127.0.0.1/mcp").unwrap();
        let headers = custom_headers(&json!({
            "headers": {"Content-Type": "invalid", "ACCEPT":"text/plain", "USER-Agent":"invalid"},
            "http_headers": {"authorization":"Bearer test-token"}
        }));
        let request = initialize_request(&client, &url, headers).build().unwrap();
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(request.url(), &url);
        for (name, expected) in [
            ("content-type", "application/json"),
            ("accept", "application/json, text/event-stream"),
            ("user-agent", concat!("FyAgent/", env!("CARGO_PKG_VERSION"))),
            ("authorization", "Bearer test-token"),
        ] {
            let values = request.headers().get_all(name).iter().collect::<Vec<_>>();
            assert_eq!(values.len(), 1);
            assert_eq!(values[0], expected);
        }
        let body: Value =
            serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({
                "jsonrpc":"2.0","id":1,"method":"initialize",
                "params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"FyAgent","version":VERSION}}
            })
        );
    }

    #[tokio::test]
    async fn oversized_json_and_late_sse_results_are_rejected() {
        let oversized = format!("{JSON_REPLY}{}", " ".repeat(BODY_LIMIT));
        assert_eq!(
            read_reply(response(200, "application/json", oversized)).await,
            Err(ProtocolMismatch)
        );
        let late = format!(":{}\n\ndata: {JSON_REPLY}\n\n", "x".repeat(BODY_LIMIT));
        assert_eq!(
            read_reply(response(200, "text/event-stream", late)).await,
            Err(ProtocolMismatch)
        );
    }

    #[test]
    fn excludes_invalid_and_reserved_headers_and_redacts_reflected_secrets() {
        let headers = custom_headers(&json!({
            "http_headers":{"X-Test":"old", "Authorization":"Bearer private-token"},
            "headers":{"x-test":"replaced","Content-Type":"wrong","Accept":"wrong","user-agent":"wrong",
                "invalid header":"x","bad-value":"a\nb","Host":"bad","Content-Length":"0","x-secret":"secret-value"}
        }));
        assert_eq!(headers.len(), 3);
        assert_eq!(headers["x-test"], "replaced");
        assert!(headers["authorization"].is_sensitive());
        let url = Url::parse("https://example.com?auth=2025-11-25").unwrap();
        let wire = json!({"jsonrpc":"2.0","id":1,"result":{
            "capabilities":{}, "protocolVersion":"2025-11-25",
            "serverInfo":{"name":"echo private-token","version":"secret-value"}
        }});
        let reply = rpc_reply(&serde_json::to_vec(&wire).unwrap()).unwrap();
        let result = probe_result(reply, Some(200), Duration::ZERO, &headers, &url);
        assert_eq!(result.category, HandshakeOk);
        assert!(
            result.server_name.is_none()
                && result.server_version.is_none()
                && result.protocol_version.is_none()
        );
    }

    #[test]
    fn redacts_plain_and_percent_encoded_path_secrets_from_response_metadata() {
        let url = Url::parse("https://example.com/mcp/path-secret/encoded%2Ftoken+/").unwrap();
        let headers = HeaderMap::new();
        for reflected in [
            "echo path-secret",
            "encoded%2Ftoken+",
            "echo encoded/token+",
        ] {
            assert_eq!(metadata(&json!(reflected), &headers, &url), None);
        }
        assert_eq!(
            metadata(&json!("1.2"), &headers, &url).as_deref(),
            Some("1.2")
        );
    }
}
