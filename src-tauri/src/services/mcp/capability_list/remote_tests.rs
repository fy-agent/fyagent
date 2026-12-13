use super::*;
use rustls::{
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    RootCertStore, ServerConfig,
};
use std::sync::Arc;
use tokio_rustls::TlsAcceptor;

// Reuse the project's synthetic CA and leaf. Their SAN is github.com, but all
// DNS, TCP and TLS traffic here stays in memory, including the negative cases.
const NAME: &str = "github.com";
const PUBLIC: &str = "93.184.216.34:443";

fn remote(name: &str) -> McpServer {
    let mut s = fixture();
    s.server["url"] = json!(format!("https://{name}/mcp"));
    s
}

fn test_roots() -> RootCertStore {
    let mut store = RootCertStore::empty();
    store
        .add(
            CertificateDer::from_pem_slice(include_bytes!(
                "../../skill/update/fixtures/ca-cert.pem"
            ))
            .unwrap(),
        )
        .unwrap();
    store
}

fn acceptor() -> TlsAcceptor {
    let leaf = CertificateDer::from_pem_slice(include_bytes!(
        "../../skill/update/fixtures/server-cert.pem"
    ))
    .unwrap();
    let key =
        PrivateKeyDer::from_pem_slice(include_bytes!("../../skill/update/fixtures/server-key.pem"))
            .unwrap();
    let tls =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![leaf], key)
            .unwrap();
    TlsAcceptor::from(Arc::new(tls))
}

async fn exchange_tls(
    name: &str,
    roots: fn() -> RootCertStore,
    packets: Vec<String>,
) -> (ProbeReport, Vec<Value>) {
    let server = remote(name);
    let digest = source_digest(&server);
    let pinned: SocketAddr = PUBLIC.parse().unwrap();
    let (client, peer) = duplex(8192);
    let serve = async {
        let Ok(tls) = acceptor().accept(peer).await else {
            return vec![];
        };
        assert_eq!(tls.get_ref().1.server_name(), Some(name));
        respond(tls, name, packets).await
    };
    let (observation, requests) = tokio::join!(
        probe_via(
            &server,
            Some(&digest),
            |absolute| async move {
                assert_eq!(absolute, format!("{name}."));
                Ok(vec![pinned, "[2606:4700:4700::1111]:443".parse().unwrap()])
            },
            |to| async move {
                assert_eq!(to, pinned);
                Ok((client, to))
            },
            roots
        ),
        serve
    );
    (observation.report, requests)
}

#[tokio::test(start_paused = true)]
async fn one_authenticated_socket_carries_only_the_approved_catalogue() {
    let mut packets = handshake();
    for (id, page) in [
        (
            2,
            json!({"tools":[tool("first")],"nextCursor":"private-continuation"}),
        ),
        (3, json!({"tools":[tool("second")]})),
    ] {
        packets.push(packet(200, "application/json", "", &rpc(id, page)));
    }
    let (report, requests) = exchange_tls(NAME, test_roots, packets).await;
    assert_eq!(report.tool_count, Some(2));
    assert!(report.verified_cost().unwrap() > 0);
    assert_eq!(report.source_digest, source_digest(&remote(NAME)));
    let safe = serde_json::to_string(&report).unwrap();
    assert!(!safe.contains(NAME) && !safe.contains("private-") && !safe.contains(PUBLIC));
    assert_eq!(requests.len(), 4);
    for (request, method) in requests.iter().zip([
        "initialize",
        "notifications/initialized",
        "tools/list",
        "tools/list",
    ]) {
        assert_eq!(request["method"], method);
    }
    assert_eq!(
        requests[3]["params"],
        json!({"cursor":"private-continuation"})
    );
}

#[tokio::test(start_paused = true)]
async fn wrong_server_name_or_untrusted_ca_never_reaches_http() {
    for (report, requests) in [
        exchange_tls("other.github.com", test_roots, handshake()).await,
        exchange_tls(NAME, https::roots, handshake()).await,
    ] {
        unknown(&report, Unavailable);
        assert!(requests.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn no_redirect_downgrade_or_cross_origin_session() {
    for destination in ["https://other.github.com/mcp", "http://127.0.0.1:31456/mcp"] {
        let mut packets = handshake();
        packets.push(packet(
            307,
            "text/plain",
            &format!("Location: {destination}\r\n"),
            "",
        ));
        let (report, requests) = exchange_tls(NAME, test_roots, packets).await;
        unknown(&report, InvalidResponse);
        assert_eq!(requests.len(), 3);
    }
}

#[tokio::test]
async fn malformed_credential_bearing_and_unapproved_sources_never_resolve() {
    async fn never(_: SocketAddr) -> io::Result<tokio::io::DuplexStream> {
        panic!("unexpected connect")
    }
    let mut s = remote(NAME);
    let approved = source_digest(&s);
    unknown(&probe_with(&s, None, never).await, ApprovalRequired);
    s.id = "other".into();
    unknown(
        &probe_with(&s, Some(&approved), never).await,
        ApprovalChanged,
    );
    for name in [
        "private-user:private-password@github.com",
        "@github.com",
        "github.com:8443",
        "localhost",
        "a.localhost",
        "a.local",
        "metadata.google.internal",
        "localhost.",
        "github.com.",
        "a..com",
        "a_.com",
        "-x.org",
        "127.0.0.1",
        "127.1",
        "0x7f.0x1",
        "[::1]",
        "2130706433",
        "github.com?private-token",
        "github.com#fragment",
        "github.com/..",
        "github.com%2F..",
        "github.com\\@127.1",
        "github.com\r\nX-Extra: bad",
    ] {
        let s = remote(name);
        unknown(
            &probe_with(&s, Some(&source_digest(&s)), never).await,
            UnsupportedSource,
        );
    }
    for field in [
        "env",
        "headers",
        "http_headers",
        "command",
        "args",
        "proxy",
        "authorization",
    ] {
        let mut s = remote(NAME);
        s.server[field] = json!({});
        unknown(
            &probe_with(&s, Some(&source_digest(&s)), never).await,
            UnsupportedSource,
        );
    }
    for url in [
        "http://github.com/mcp",
        "https://github.com/mcp/",
        "https://github.com/mcp?",
        "https://github.com/mcp?token=private-value",
        "https://github.com/mcp#",
    ] {
        s.server["url"] = json!(url);
        unknown(
            &probe_with(&s, Some(&source_digest(&s)), never).await,
            UnsupportedSource,
        );
    }
}

async fn forbidden_connect(_: SocketAddr) -> io::Result<(tokio::io::DuplexStream, SocketAddr)> {
    panic!("unexpected connect")
}

#[tokio::test]
async fn no_connection_for_empty_mixed_special_or_unbounded_answers() {
    let s = remote(NAME);
    let approved = source_digest(&s);
    let good: SocketAddr = PUBLIC.parse().unwrap();
    for bad in [
        "127.0.0.1",
        "10.0.0.1",
        "172.16.0.1",
        "192.168.0.1",
        "169.254.169.254",
        "100.100.100.200",
        "168.63.129.16",
        "192.0.0.192",
        "198.18.0.1",
        "203.0.113.1",
        "192.88.99.1",
        "0.0.0.0",
        "240.1.1.1",
        "224.0.0.1",
        "::1",
        "::ffff:127.0.0.1",
        "fd00:ec2::254",
        "fe80::1",
        "64:ff9b::7f00:1",
        "2001::1",
        "2001:db8::1",
        "2002::1",
        "3fff::1",
    ] {
        let denied = SocketAddr::new(bad.parse().unwrap(), 443);
        assert_eq!(https::pin(&[good, denied]), Err(UnsupportedSource), "{bad}");
    }
    for (answers, reason) in [
        (vec![], Unavailable),
        (
            vec![good, "127.0.0.1:443".parse().unwrap()],
            UnsupportedSource,
        ),
        (vec![good, "1.1.1.1:80".parse().unwrap()], UnsupportedSource),
        (vec![good; 65], UnsupportedSource),
    ] {
        let Observation { report, .. } = probe_via(
            &s,
            Some(&approved),
            |_| async { Ok(answers) },
            forbidden_connect,
            test_roots,
        )
        .await;
        unknown(&report, reason);
    }
}

#[tokio::test(start_paused = true)]
async fn late_resolution_cannot_start_a_connection() {
    let s = remote(NAME);
    let Observation { report, .. } = probe_via(
        &s,
        Some(&source_digest(&s)),
        |_| async {
            tokio::time::sleep(DEADLINE).await;
            Ok(vec![PUBLIC.parse().unwrap()])
        },
        forbidden_connect,
        test_roots,
    )
    .await;
    unknown(&report, Timeout);
}

#[tokio::test(start_paused = true)]
async fn peer_drift_aborts_before_tls_and_dns_shares_the_overall_deadline() {
    let s = remote(NAME);
    let approved = source_digest(&s);
    let pinned: SocketAddr = PUBLIC.parse().unwrap();
    for drift in [true, false] {
        let (client, mut peer) = duplex(8192);
        let start = tokio::time::Instant::now();
        let Observation { report, .. } = probe_via(
            &s,
            Some(&approved),
            |_| async {
                tokio::time::sleep(DEADLINE - Duration::from_millis(100)).await;
                Ok(vec![pinned])
            },
            |_| async {
                Ok((
                    client,
                    if drift {
                        "1.1.1.1:443".parse().unwrap()
                    } else {
                        pinned
                    },
                ))
            },
            test_roots,
        )
        .await;
        unknown(&report, if drift { Unavailable } else { Timeout });
        assert!(start.elapsed() <= DEADLINE + Duration::from_millis(1));
        let mut bytes = vec![];
        peer.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(bytes.is_empty(), drift);
        assert!(!String::from_utf8_lossy(&bytes).contains("POST /mcp"));
    }
}
