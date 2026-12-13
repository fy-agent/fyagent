use super::*;
use tokio::io::{duplex, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[path = "remote_tests.rs"]
mod remote;

async fn probe_with<F, Fut, S>(server: &McpServer, approved: Option<&str>, dial: F) -> ProbeReport
where
    F: FnOnce(SocketAddr) -> Fut,
    Fut: Future<Output = io::Result<S>>,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    probe_via(
        server,
        approved,
        |_| async { panic!("unexpected DNS lookup") },
        |addr| async move { Ok((dial(addr).await?, addr)) },
        https::roots,
    )
    .await
    .report
}

const BASE: &str = "http://127.0.0.1:31456/mcp";
fn fixture() -> McpServer {
    serde_json::from_value(
        json!({"id":"fixture","name":"fixture","apps":{},"server":{"type":"http","url":BASE}}),
    )
    .unwrap()
}

fn tool(name: &str) -> Value {
    json!({"name":name,"description":"private-schema-marker","inputSchema":{"type":"object","properties":{}}})
}

fn init() -> Value {
    json!({"protocolVersion":VERSION,"capabilities":{"tools":{}},"serverInfo":{"name":"isolated","version":"1"}})
}

fn rpc(id: usize, result: Value) -> String {
    json!({"jsonrpc":"2.0","id":id,"result":result}).to_string()
}

fn packet(status: u16, mime: &str, other: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n{other}\r\n{body}",
        body.len()
    )
}

// Exercise the actual HTTP parser and writer over a bounded in-memory pipe. No socket opens.
async fn exchange(packets: Vec<String>) -> (ProbeReport, Vec<Value>) {
    let server = fixture();
    let digest = source_digest(&server);
    let (local, peer) = duplex(512);
    tokio::join!(
        probe_with(&server, Some(&digest), |_| async { Ok(local) }),
        respond(peer, "127.0.0.1:31456", packets)
    )
}

async fn respond(
    peer: impl AsyncRead + AsyncWrite + Unpin,
    host: &str,
    packets: Vec<String>,
) -> Vec<Value> {
    let mut peer = BufReader::new(peer);
    let mut requests = vec![];
    for packet in packets {
        let mut headers = String::new();
        loop {
            let n = peer.read_line(&mut headers).await.unwrap();
            if n == 0 {
                return requests;
            }
            if headers.ends_with("\r\n\r\n") {
                break;
            }
        }
        let headers = headers.to_ascii_lowercase();
        assert!(headers.starts_with("post /mcp http/1.1\r\n"));
        assert!(headers.contains(&format!("host: {host}\r\n")));
        assert!(!headers.contains("authorization:") && !headers.contains("cookie:"));
        if !requests.is_empty() {
            assert!(headers.contains("mcp-session-id: isolated\r\n"));
            assert!(headers.contains(&format!("mcp-protocol-version: {VERSION}\r\n")));
        }
        let n: usize = headers
            .lines()
            .find_map(|s| s.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        let mut body = vec![0; n];
        peer.read_exact(&mut body).await.unwrap();
        let msg: Value = serde_json::from_slice(&body).unwrap();
        assert!(matches!(
            msg["method"].as_str(),
            Some("initialize" | "notifications/initialized" | "tools/list")
        ));
        requests.push(msg);
        if peer.write_all(packet.as_bytes()).await.is_err() {
            return requests;
        }
    }
    let mut tail = vec![];
    let _ = peer.read_to_end(&mut tail).await;
    assert!(tail.is_empty(), "unexpected extra request");
    requests
}

async fn pages(pages: Vec<Value>) -> (ProbeReport, Vec<Value>) {
    let mut wire = handshake();
    wire.extend(
        pages
            .into_iter()
            .enumerate()
            .map(|(i, page)| packet(200, "application/json", "", &rpc(i + 2, page))),
    );
    exchange(wire).await
}

fn handshake() -> Vec<String> {
    vec![
        packet(
            200,
            "application/json",
            "Mcp-Session-Id: isolated\r\n",
            &rpc(1, init()),
        ),
        packet(202, "application/json", "", ""),
    ]
}

fn unknown(report: &ProbeReport, reason: UnknownReason) {
    assert_eq!(report.unknown_reason, Some(reason));
    assert!(!report.pagination_complete);
    assert!(
        report.tool_count.is_none()
            && report.estimated_tokens.is_none()
            && report.schema_bytes.is_none()
            && report.schema_digest.is_none()
    );
    assert!(!serde_json::to_string(report).unwrap().contains("private-"));
}

#[tokio::test(start_paused = true)]
async fn paginates_through_empty_middle_and_proves_only_read_only_methods() {
    let (report, req) = pages(vec![
        json!({"tools":[tool("b")],"nextCursor":"private-next"}),
        json!({"tools":[],"nextCursor":"end"}),
        json!({"tools":[tool("a")]}),
    ])
    .await;
    assert_eq!(req.len(), 5);
    assert_eq!(req[0]["method"], "initialize");
    assert_eq!(req[0]["params"]["capabilities"], json!({}));
    assert_eq!(
        req[1],
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    );
    for (i, params) in [
        json!({}),
        json!({"cursor":"private-next"}),
        json!({"cursor":"end"}),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            req[i + 2],
            json!({"jsonrpc":"2.0","id":i+2,"method":"tools/list","params":params})
        );
    }
    assert!(report.pagination_complete);
    assert_eq!(report.tool_count, Some(2));
    let bytes = json!([tool("a"), tool("b")]).to_string().len() as u32;
    assert_eq!(report.schema_bytes, Some(bytes));
    assert_eq!(report.estimated_tokens, Some(bytes));
    assert_eq!(report.schema_digest.as_ref().unwrap().len(), 64);
    assert!(!serde_json::to_string(&report).unwrap().contains("private-"));
    let (sorted, _) = pages(vec![json!({"tools":[tool("a"),tool("b")]})]).await;
    assert_eq!(sorted.schema_digest, report.schema_digest);
    let (other, _) = pages(vec![json!({"tools":[tool("a"),tool("c")]})]).await;
    assert_ne!(other.schema_digest, report.schema_digest);
    let (empty, _) = pages(vec![json!({"tools":[]})]).await;
    assert_eq!(
        (empty.tool_count, empty.estimated_tokens),
        (Some(0), Some(0))
    );
}

#[tokio::test(start_paused = true)]
async fn partial_or_repeated_pages_never_become_zero_or_partial_success() {
    let first = json!({"tools":[tool("one")],"nextCursor":"a"});
    for (bad, reason) in [
        (
            json!({"tools":[],"nextCursor":"a"}),
            UnknownReason::RepeatedCursor,
        ),
        (
            json!({"tools":[tool("one")]}),
            UnknownReason::InvalidResponse,
        ),
        (
            json!({"tools":[{"name":"bad"}]}),
            UnknownReason::InvalidResponse,
        ),
        (
            json!({"tools":[],"nextCursor":null}),
            UnknownReason::InvalidResponse,
        ),
        (
            json!({"tools":[],"nextCursor":""}),
            UnknownReason::InvalidResponse,
        ),
        (
            json!({"tools":[],"nextCursor":"X".repeat(CURSOR_LIMIT+1)}),
            UnknownReason::LimitExceeded,
        ),
        (json!({}), UnknownReason::InvalidResponse),
    ] {
        let (report, requests) = pages(vec![first.clone(), bad]).await;
        unknown(&report, reason);
        assert_eq!(requests.len(), 4);
    }
    let (report, _) = pages(
        (0..PAGE_LIMIT)
            .map(|n| json!({"tools":[],"nextCursor":n.to_string()}))
            .collect(),
    )
    .await;
    unknown(&report, UnknownReason::LimitExceeded);
}

#[tokio::test(start_paused = true)]
async fn malicious_responses_and_oversize_fail_closed() {
    for (body, reason) in [
        ("private-body".to_owned(), UnknownReason::InvalidResponse),
        (rpc(8, json!({"tools":[]})), UnknownReason::InvalidResponse),
        (
            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{}],"tools":[]}}"#.to_owned(),
            UnknownReason::InvalidResponse,
        ),
        (
            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[]},"error":{"message":"private-env"}}"#
                .to_owned(),
            UnknownReason::InvalidResponse,
        ),
        ("x".repeat(BODY_LIMIT + 1), UnknownReason::LimitExceeded),
    ] {
        let mut wire = handshake();
        wire.push(packet(200, "application/json", "", &body));
        unknown(&exchange(wire).await.0, reason);
    }
    let (denied, requests) = exchange(vec![packet(
        302,
        "text/plain",
        "Location: http://127.0.0.1:31231/mcp\r\n",
        "",
    )])
    .await;
    unknown(&denied, UnknownReason::InvalidResponse);
    assert_eq!(requests.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn blocked_reader_and_writer_expire_and_close_without_a_delayed_request() {
    let server = fixture();
    let digest = source_digest(&server);
    for n in [1, 4096] {
        let (local, mut remote) = duplex(n);
        let before = tokio::time::Instant::now();
        let report = probe_with(&server, Some(&digest), |_| async { Ok(local) }).await;
        unknown(&report, UnknownReason::Timeout);
        assert!(before.elapsed() <= DEADLINE + std::time::Duration::from_millis(1));
        let mut sent = vec![];
        remote.read_to_end(&mut sent).await.unwrap();
        assert!(!String::from_utf8_lossy(&sent).contains("tools/list"));
    }
}

#[tokio::test]
async fn no_dial_without_binding_or_for_unsupported_inputs() {
    async fn never(_: std::net::SocketAddr) -> std::io::Result<tokio::io::DuplexStream> {
        panic!("dialed")
    }
    let mut s = fixture();
    let digest = source_digest(&s);
    unknown(
        &probe_with(&s, None, never).await,
        UnknownReason::ApprovalRequired,
    );
    s.id = "replaced".into();
    unknown(
        &probe_with(&s, Some(&digest), never).await,
        UnknownReason::ApprovalChanged,
    );
    for spec in [
        json!({"type":"stdio","command":"private-program","env":{"KEY":"private-env"}}),
        json!({"type":"http","url":BASE,"headers":{"Authorization":"private-env"}}),
        json!({"type":"http","url":"http://127.0.0.1:31456/mcp?token=private-secret"}),
        json!({"type":"http","url":"http://localhost:31456/mcp"}),
        json!({"type":"http","url":"https://example.invalid/mcp"}),
        json!({"type":"http","url":"http://127.0.0.1:31456/unrelated"}),
    ] {
        s.server = spec;
        unknown(
            &probe_with(&s, Some(&source_digest(&s)), never).await,
            UnknownReason::UnsupportedSource,
        );
    }
}

#[tokio::test(start_paused = true)]
async fn bounded_sse_and_json_share_one_digest_but_version_or_schema_changes_do_not() {
    let (json_report, _) = pages(vec![json!({"tools":[tool("a")]})]).await;
    let mut wire = handshake();
    let msg = rpc(
        2,
        json!({"tools":[{"inputSchema":{"properties":{},"type":"object"},"description":"private-schema-marker","name":"a"}]}),
    );
    wire.push(packet(
        200,
        "text/event-stream; charset=utf-8",
        "",
        &format!(": keepalive\r\nevent: message\r\ndata: {msg}\r\n\r\n"),
    ));
    assert_eq!(
        exchange(wire.clone()).await.0.schema_digest,
        json_report.schema_digest
    );
    let mut newer = init();
    newer["serverInfo"]["version"] = json!("2");
    wire[0] = packet(
        200,
        "application/json",
        "Mcp-Session-Id: isolated\r\n",
        &rpc(1, newer),
    );
    let changed = exchange(wire.clone()).await.0;
    assert!(changed.pagination_complete);
    assert_ne!(changed.schema_digest, json_report.schema_digest);
    wire[2] = packet(
        200,
        "text/event-stream",
        "",
        &format!("data: {msg}\n\ndata: {msg}\n\n"),
    );
    unknown(
        &exchange(wire.clone()).await.0,
        UnknownReason::InvalidResponse,
    );
    wire[2] = packet(
        200,
        "application/json",
        "Mcp-Session-Id: private-other\r\n",
        &msg,
    );
    unknown(&exchange(wire).await.0, UnknownReason::InvalidResponse);
}

#[tokio::test(start_paused = true)]
async fn tool_count_and_cumulative_bytes_are_bounded_across_small_pages() {
    let fragmented = (0..=TOOL_LIMIT / 128).map(|i| {
        let chunk = (0..128)
            .map(|j| tool(&format!("entry_{i}_{j}")))
            .collect::<Vec<_>>();
        json!({"tools":chunk,"nextCursor":format!("{i}")})
    });
    unknown(
        &pages(fragmented.collect()).await.0,
        UnknownReason::LimitExceeded,
    );
    let large = (0..5).map(|i| {
        let mut item = tool(&format!("entry_{i}"));
        item["description"] = json!("x".repeat(60 * 1024));
        json!({"tools":[item],"nextCursor":format!("{i}")})
    });
    unknown(
        &pages(large.collect()).await.0,
        UnknownReason::LimitExceeded,
    );
}

#[tokio::test(start_paused = true)]
async fn rejects_invalid_handshake_and_ambiguous_schema_members() {
    for init in [
        json!({}),
        json!({"protocolVersion":VERSION,"capabilities":{"tools":{}}}),
        json!({"protocolVersion":VERSION,"serverInfo":{"name":"ok","version":"1"},"capabilities":{}}),
    ] {
        let bad = packet(200, "application/json", "", &rpc(1, init));
        unknown(&exchange(vec![bad]).await.0, UnknownReason::InvalidResponse);
    }
    for bad in [
        json!({"name":"x","inputSchema":{"type":"object","properties":{"a":7}}}),
        json!({"name":"x","inputSchema":{"type":"object","required":["a","a"]}}),
        json!({"name":"x","annotations":false,"inputSchema":{"type":"object"}}),
        json!({"name":"x","inputSchema":{"type":"object"},"description":{}}),
    ] {
        unknown(
            &pages(vec![json!({"tools":[bad]})]).await.0,
            UnknownReason::InvalidResponse,
        );
    }
}

#[tokio::test]
async fn only_canonical_loopback_routes_are_eligible_even_when_explicitly_bound() {
    let mut s = fixture();
    unknown(
        &probe_saved(&s, None).await.report,
        UnknownReason::ApprovalRequired,
    );
    let first = source_digest(&s);
    s.server = json!({"url":BASE,"type":"http"});
    assert_eq!(first, source_digest(&s));
    s.server = json!({"type":"http","url":"http://[::1]:31456/mcp"});
    assert!(endpoint(&s, Some(&source_digest(&s))).is_ok());
    for url in [
        "http://[::1%1]:31456/mcp",
        "http://127.0.0.2:31456/mcp",
        "http://127.0.0.1:443/mcp",
        "http://127.0.0.1:1234/mcp#",
        "http://[::ffff:127.0.0.1]:31456/mcp",
    ] {
        s.server = json!({"type":"http","url":url});
        assert_eq!(
            endpoint(&s, Some(&first)),
            Err(UnknownReason::ApprovalChanged)
        );
        assert_eq!(
            endpoint(&s, Some(&source_digest(&s))),
            Err(UnknownReason::UnsupportedSource)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn one_deadline_includes_connection_and_all_responses() {
    let server = fixture();
    let digest = source_digest(&server);
    let (client, _peer) = duplex(4096);
    let start = tokio::time::Instant::now();
    let result = probe_with(&server, Some(&digest), |_| async {
        tokio::time::sleep(DEADLINE - Duration::from_secs(1)).await;
        Ok(client)
    })
    .await;
    unknown(&result, UnknownReason::Timeout);
    assert!(start.elapsed() <= DEADLINE + Duration::from_millis(1));
    let mut wire = handshake();
    wire.push(packet(
        200,
        "application/json",
        "",
        &rpc(
            2,
            json!({"tools":[tool("private-item")],"nextCursor":"missing"}),
        ),
    ));
    wire.push(String::new()); // Read the next request but never supply a reply.
    let (partial, requests) = exchange(wire).await;
    unknown(&partial, UnknownReason::Timeout);
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[3]["params"]["cursor"], "missing");
}

#[tokio::test(start_paused = true)]
async fn oversized_chunked_stream_without_declared_length_is_never_parsed() {
    let mut wire = handshake();
    let n = BODY_LIMIT / 2 + 1;
    let frame = format!("{n:x}\r\n{}\r\n", "x".repeat(n));
    wire.push(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{frame}{frame}0\r\n\r\n"));
    unknown(&exchange(wire).await.0, UnknownReason::LimitExceeded);
}

#[tokio::test(start_paused = true)]
async fn report_is_bound_to_the_saved_source_and_never_exposes_tool_names() {
    let (r, _) = pages(vec![json!({"tools":[tool("private-sensitive-name")]})]).await;
    let value = serde_json::to_value(&r).unwrap();
    assert!(!value.to_string().contains("private-"));
    assert_eq!(value["sourceDigest"], source_digest(&fixture()));
    assert_eq!(value["toolNamesDigest"].as_str().unwrap().len(), 64);
}

#[tokio::test(start_paused = true)]
async fn exact_name_set_is_stable_across_paging_and_independent_of_schema() {
    let (r, _) = pages(vec![
        json!({"tools":[tool("bc")],"nextCursor":"p2"}),
        json!({"tools":[tool("a")]}),
    ])
    .await;
    let (same, _) = pages(vec![json!({"tools":[tool("a"),tool("bc")]})]).await;
    let mut changed = tool("a");
    changed["annotations"] = json!({"readOnlyHint":true});
    let (new_schema, _) = pages(vec![json!({"tools":[changed,tool("bc")]})]).await;
    let (new_names, _) = pages(vec![json!({"tools":[tool("ab"),tool("c")]})]).await;
    let names =
        |report: &ProbeReport| serde_json::to_value(report).unwrap()["toolNamesDigest"].clone();
    assert_eq!(r.schema_digest, same.schema_digest);
    assert_ne!(r.schema_digest, new_schema.schema_digest);
    assert_eq!(names(&r), names(&same));
    assert_eq!(names(&r), names(&new_schema));
    assert_ne!(names(&r), names(&new_names));
}

#[test]
fn preflight_discloses_structure_without_consent_or_sensitive_transport_fields() {
    let mut server = fixture();
    let digest = source_digest(&server);
    let unapproved = preflight(&server, None);
    assert!(unapproved.supports_catalog);
    assert_eq!(unapproved.source_kind, SourceKind::Http);
    assert_eq!(unapproved.source_digest, digest);
    assert_eq!(unapproved.unknown_reason, Some(ApprovalRequired));
    assert!(!serde_json::to_string(&unapproved)
        .unwrap()
        .contains("127.0.0.1"));
    assert_eq!(preflight(&server, Some(&digest)).unknown_reason, None);
    server.server["url"] = json!("http://127.0.0.1:33333/mcp");
    let changed = preflight(&server, Some(&digest));
    assert_eq!(changed.unknown_reason, Some(ApprovalChanged));
    assert_ne!(changed.source_digest, digest);
    server.name = "private-name".into();
    server.id = "private-id".into();
    for (declared, kind) in [
        (
            json!({"type":"stdio","command":"/private-command","env":{"secret":"private-value"}}),
            SourceKind::Stdio,
        ),
        (
            json!({"command":"/private-command","args":["--private-argument"]}),
            SourceKind::Stdio,
        ),
        (
            json!({"type":"sse","url":"https://private-host/mcp"}),
            SourceKind::Sse,
        ),
        (
            json!({"type":"http","url":"http://user:private-password@127.0.0.1:1234/mcp?private-query=1"}),
            SourceKind::Http,
        ),
        (
            json!({"type":"http","url":BASE,"headers":{"Authorization":"private-credential"}}),
            SourceKind::Http,
        ),
        (
            json!({"type":"private-transport","path":"private-path"}),
            SourceKind::Unknown,
        ),
    ] {
        server.server = declared;
        let view = preflight(&server, Some(&source_digest(&server)));
        assert_eq!(view.source_kind, kind);
        assert!(!view.supports_catalog);
        assert_eq!(view.unknown_reason, Some(UnsupportedSource));
        let safe = serde_json::to_string(&view).unwrap();
        assert!(!safe.contains("private-") && !safe.contains("127.0.0.1"));
    }
}

#[tokio::test(start_paused = true)]
async fn only_an_observed_complete_empty_set_can_cost_zero_after_restore() {
    let (empty, _) = pages(vec![json!({"tools":[]})]).await;
    let value = serde_json::to_value(&empty).unwrap();
    let mut restored: ProbeReport = serde_json::from_value(value).unwrap();
    assert_eq!(restored.verified_cost(), Some(0));
    restored.tool_names_digest = None;
    assert_eq!(restored.verified_cost(), None);
    let (mut one, _) = pages(vec![json!({"tools":[tool("one")]})]).await;
    assert_eq!(one.verified_cost(), one.estimated_tokens.map(u64::from));
    one.tool_count = Some(0);
    one.estimated_tokens = Some(0);
    one.schema_bytes = Some(2);
    assert_eq!(one.verified_cost(), None);
}

#[test]
fn changed_source_remains_visible_even_when_its_new_route_is_unsupported() {
    let mut server = fixture();
    let old = source_digest(&server);
    server.server = json!({"type":"stdio","command":"/private-program"});
    let changed = preflight(&server, Some(&old));
    assert!(!changed.supports_catalog);
    assert_eq!(changed.unknown_reason, Some(ApprovalChanged));
    assert_eq!(
        preflight(&server, None).unknown_reason,
        Some(UnsupportedSource)
    );
}

#[tokio::test(start_paused = true)]
async fn smallest_legal_schema_and_partial_results_do_not_collapse_to_zero() {
    let (r, _) = pages(vec![
        json!({"tools":[{"name":"a","inputSchema":{"type":"object"}}]}),
    ])
    .await;
    assert_eq!(r.verified_cost(), Some(46));
    let (failed, _) = pages(vec![
        json!({"tools":[],"nextCursor":"next"}),
        json!({"tools":[{}]}),
    ])
    .await;
    assert!(failed.tool_names_digest.is_none());
    assert_eq!(failed.verified_cost(), None);
}

#[test]
fn explicitly_bound_https_catalogue_is_structurally_supported_without_network() {
    let mut s = fixture();
    s.server["url"] = json!("https://github.com/mcp");
    let digest = source_digest(&s);
    let preview = preflight(&s, None);
    assert!(preview.supports_catalog);
    assert_eq!(preview.unknown_reason, Some(ApprovalRequired));
    assert_eq!(preflight(&s, Some(&digest)).unknown_reason, None);
    assert!(!serde_json::to_string(&preview)
        .unwrap()
        .contains("github.com"));
    s.server["url"] = json!("https://other.github.com/mcp");
    assert_eq!(
        preflight(&s, Some(&digest)).unknown_reason,
        Some(ApprovalChanged)
    );
}

#[tokio::test(start_paused = true)]
async fn normalized_catalogue_cost_matches_verified_cost_byte_limit() {
    let sample = format!("{}1e4", "1e4,".repeat(10_499));
    let item = |name: &str, pad: usize| {
        let description = "x".repeat(pad);
        format!(
            r#"{{"description":"{description}","inputSchema":{{"properties":{{"n":{{"examples":[{sample}],"type":"number"}}}},"type":"object"}},"name":"{name}"}}"#
        )
    };
    let first = item("private-a", 1);
    let second = item("private-b", 1);
    let mut base = Value::Array(vec![
        serde_json::from_str(&first).unwrap(),
        serde_json::from_str(&second).unwrap(),
        serde_json::from_str(&item("private-c", 1)).unwrap(),
    ]);
    base.sort_all_objects();
    let base_bytes = base.to_string().len();
    assert!(base_bytes < TOTAL_LIMIT);
    let pad = TOTAL_LIMIT - base_bytes;

    for (extra, ok) in [(0, true), (1, false)] {
        let third = item("private-c", 1 + pad + extra);
        let page1 = format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"tools":[{first}],"nextCursor":"private-1"}}}}"#
        );
        let page2 = format!(
            r#"{{"jsonrpc":"2.0","id":3,"result":{{"tools":[{second}],"nextCursor":"private-2"}}}}"#
        );
        let page3 = format!(r#"{{"jsonrpc":"2.0","id":4,"result":{{"tools":[{third}]}}}}"#);
        assert!(
            page1.len() <= BODY_LIMIT && page2.len() <= BODY_LIMIT && page3.len() <= BODY_LIMIT
        );
        assert!(rpc(1, init()).len() + page1.len() + page2.len() + page3.len() <= TOTAL_LIMIT);
        let mut wire = handshake();
        wire.push(packet(200, "application/json", "", &page1));
        wire.push(packet(200, "application/json", "", &page2));
        wire.push(packet(200, "application/json", "", &page3));
        let (report, requests) = exchange(wire).await;
        assert_eq!(requests.len(), 5);
        if ok {
            assert!(report.pagination_complete);
            assert_eq!(report.unknown_reason, None);
            assert_eq!(report.tool_count, Some(3));
            assert_eq!(report.schema_bytes, Some(TOTAL_LIMIT as u32));
            assert_eq!(report.estimated_tokens, Some(TOTAL_LIMIT as u32));
            assert_eq!(report.verified_cost(), Some(TOTAL_LIMIT as u64));
            let mut forged = report;
            forged.schema_bytes = Some((TOTAL_LIMIT + 1) as u32);
            forged.estimated_tokens = Some((TOTAL_LIMIT + 1) as u32);
            assert_eq!(forged.verified_cost(), None);
        } else {
            unknown(&report, UnknownReason::LimitExceeded);
            assert!(report.tool_names_digest.is_none());
            assert_eq!(report.verified_cost(), None);
        }
    }
}
