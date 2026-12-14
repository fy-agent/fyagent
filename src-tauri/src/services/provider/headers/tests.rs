use super::*;
use serde_json::{json, Value};
const ENDPOINT: &str = "https://gateway.example.invalid/v1";
fn draft(rules: Value) -> HeaderDraft {
    serde_json::from_value(
        json!({"target":"codex","providerId":"provider-a","expectedVersion":0,"rules":rules}),
    )
    .unwrap()
}
fn literal(id: &str, name: &str, value: &str) -> Value {
    json!({"id":id,"name":name,"source":{"kind":"literal","value":value},"userMarkedSensitive":false})
}
fn fail(rules: Value) -> HeaderError {
    draft(rules)
        .resolve(ENDPOINT, None, true, |_, _, _| {
            Err(HeaderCode::CredentialMissing.into())
        })
        .err()
        .unwrap()
}
#[test]
fn closed_names_row_errors_and_untrusted_sensitivity() {
    for reserved in [
        "Host",
        "Content-Length",
        "Transfer-Encoding",
        "Connection",
        "Te",
        "Trailer",
        "Upgrade",
        "Cookie",
        "Proxy-Authorization",
        "X-Forwarded-Host",
    ] {
        let err = fail(json!([literal("stable", reserved, "fixture")]));
        assert_eq!(err.code, HeaderCode::ReservedHeader);
        assert_eq!(err.row_id.as_deref(), Some("stable"));
    }
    for auth in ["Authorization", "x-api-key", "X-GOOG-API-KEY"] {
        assert_eq!(
            fail(json!([literal("stable", auth, "fixture")])).code,
            HeaderCode::AuthenticationConflict
        );
    }
    for control in ["\r", "\n", "\t", "\u{7f}", "\u{0085}", "\u{0}"] {
        assert_eq!(
            fail(json!([literal(
                "stable",
                "X-Team-Id",
                &format!("team{control}id")
            )]))
            .code,
            HeaderCode::InvalidValue
        );
    }
    assert_eq!(
        fail(json!([
            literal("a", "X-team-id", "a"),
            literal("b", "x-Team-ID", "b")
        ]))
        .code,
        HeaderCode::DuplicateName
    );
    assert_eq!(
        fail(json!([
            literal("a", "X-team-id", "a"),
            literal("a", "X-Other", "b")
        ]))
        .code,
        HeaderCode::DuplicateId
    );
    let e = fail(json!([literal("a", " Bad Header ", "secret-canary")]));
    assert_eq!(
        serde_json::to_value(e).unwrap(),
        json!({"code":"invalid_name","rowId":"a"})
    );
    for name in [
        "x-custom",
        "x-token",
        "cf-access-client-secret",
        "x-openai-actor-authorization",
        "x-auth",
        "x-key",
    ] {
        let set = draft(json!([literal("a", name, "opaque")]))
            .resolve(ENDPOINT, None, true, |_, _, _| unreachable!())
            .unwrap();
        assert!(set.rows[0].sensitive);
    }
    assert!(!public_literal("x-team-id", "Bearer-secret"));
    assert!(public_literal("x-team-id", "team-a"));
}
#[test]
fn resolve_three_sources_without_leaking_references_and_stop_on_target_change() {
    let mut draft = draft(json!([
        literal("team","X-Team-Id","team-a"),
        {"id":"credential","name":"X-Gateway-Auth","source":{"kind":"credential","refId":"hc_fixture"}},
        {"id":"environment","name":"X-Signature","source":{"kind":"env","variable":"FIXTURE_HEADER"}},
    ]));
    let mut credential = |row: &str, key: &str, id: &str| {
        assert_eq!(
            (row, key, id),
            ("credential", "x-gateway-auth", "hc_fixture")
        );
        Ok(Zeroizing::new("sensitive-fixture".to_string()))
    };
    let env = |variable: &str| {
        assert_eq!(variable, "FIXTURE_HEADER");
        Some(Zeroizing::new("env-fixture".to_string()))
    };
    let set = draft
        .resolve_using(ENDPOINT, None, true, &mut credential, env)
        .unwrap();
    let mut map = HeaderMap::new();
    set.attach("https://gateway.example.invalid:443/v1/models", &mut map)
        .unwrap();
    assert_eq!(map["x-team-id"], "team-a");
    assert_eq!(map["x-gateway-auth"], "sensitive-fixture");
    assert_eq!(map["x-signature"], "env-fixture");
    assert!(!format!("{map:?}").contains("fixture"));
    assert_eq!(
        set.attach("http://gateway.example.invalid", &mut HeaderMap::new())
            .unwrap_err()
            .code,
        HeaderCode::DowngradeBlocked
    );
    assert_eq!(
        set.attach("https://gateway.example.invalid:444", &mut HeaderMap::new())
            .unwrap_err()
            .code,
        HeaderCode::CrossOrigin
    );
    assert_eq!(
        draft
            .resolve_using(ENDPOINT, None, true, &mut credential, |_| None)
            .err()
            .unwrap()
            .code,
        HeaderCode::EnvironmentMissing
    );
    assert_eq!(
        draft
            .resolve(ENDPOINT, None, true, |_, _, _| Err(
                HeaderCode::CredentialMissing.into()
            ))
            .err()
            .unwrap()
            .code,
        HeaderCode::CredentialMissing
    );
    let previous = Some("https://old.invalid");
    for id in ["credential", "environment"] {
        let err = draft
            .resolve(ENDPOINT, previous, true, |_, _, _| unreachable!())
            .err()
            .unwrap();
        assert_eq!(err.code, HeaderCode::OriginConfirmationRequired);
        assert_eq!(err.row_id.as_deref(), Some(id));
        draft.authorized_for_origin.push(Authorization {
            id: id.into(),
            origin: origin(ENDPOINT).unwrap(),
        });
    }
    assert!(draft
        .resolve_using(ENDPOINT, previous, true, &mut credential, env)
        .is_ok());
    draft.target = "not-supported".into();
    assert_eq!(
        draft
            .resolve(ENDPOINT, None, true, |_, _, _| unreachable!())
            .err()
            .unwrap()
            .code,
        HeaderCode::UnsupportedClient
    );
}

#[test]
fn public_inline_shape_is_a_narrow_allowlist() {
    assert!(public_provider_headers(
        &json!({"x-team-id":"team-a","x-openai-actor-authorization":"local-image-extension"})
    ));
    for value in [
        json!({"Authorization":"fixture"}),
        json!({"x-gateway-secret":"fixture"}),
        json!({"x-team-id":"sk-like"}),
        json!({"X-team-id":"team-a","x-team-id":"other"}),
        json!({"X-Test":{"refId":"hc_unregistered"}}),
    ] {
        assert!(!public_provider_headers(&value));
    }
}

/// Both application clients must use the same resolved draft. The only
/// network peers are synthetic HTTP listeners on the local loopback device.
#[tokio::test]
async fn three_sources_reach_discovery_and_explicit_probe_without_writes() {
    use crate::{
        database::dao::provider_headers::{Admission, Ledger, Row},
        services::{
            model_fetch::fetch_models_resolved,
            provider_api::ApiProtocol,
            saved_model_probe::probe_codex_draft,
            secret::{MemorySecretBackend, SecretService},
        },
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let url = format!("{origin}/v1");
    let endpoint = tokio::spawn(async move {
        for (line, body) in [
            ("GET /v1/models ", r#"{"data":[{"id":"model-fixture"}]}"#),
            ("POST /v1/responses ", r#"{"output_text":"ok"}"#),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut buf = [0u8; 1024];
            let mut size = None;
            loop {
                assert!(bytes.len() < 8192);
                let n = stream.read(&mut buf).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                if size.is_none() {
                    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let raw = std::str::from_utf8(&bytes[..end]).unwrap();
                    assert!(raw.starts_with(line));
                    let headers = raw.to_ascii_lowercase();
                    for expected in [
                        "x-team-id: team-a",
                        "x-gateway-auth: bound-fixture",
                        "x-signature: environment-fixture",
                        "authorization: bearer synthetic-api",
                    ] {
                        assert_eq!(headers.lines().filter(|l| *l == expected).count(), 1);
                    }
                    assert!(!headers.contains("hc_") && !headers.contains("fixture_header"));
                    let body_size = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .map_or(0, |n| n.parse::<usize>().unwrap());
                    size = Some(end + 4 + body_size);
                }
                if size.is_some_and(|total| bytes.len() >= total) {
                    break;
                }
            }
            let response=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("headers.sqlite3");
    std::fs::File::create(&path).unwrap();
    let mut ledger = Ledger::open(&path, true).unwrap();
    let memory = MemorySecretBackend::new();
    let native: material::Native = SecretService::new(Box::new(memory.clone()));
    let credentials = material::Credentials {
        native: &native,
        vault: None,
    };
    let a = Admission {
        operation: "op-a",
        preview: "preview-a",
        provider: "provider-a",
        owner: "issuer-a",
        origin: &origin,
        stamp: "public",
        expected: 0,
    };
    ledger.admit(&a).unwrap();
    let saved = ResolvedRow {
        id: "gateway".into(),
        name: HeaderName::from_static("x-gateway-auth"),
        original_name: "X-Gateway-Auth".into(),
        sensitive: true,
        variable: None,
        value: Zeroizing::new("bound-fixture".into()),
    };
    let reference = credentials
        .create(&ledger, &a, &saved, HeaderStoreKind::Native)
        .unwrap();
    let rows = [Row {
        id: saved.id.clone(),
        name: saved.original_name.clone(),
        source: "credential".into(),
        argument: reference.clone(),
        sensitive: true,
    }];
    ledger.publishing(&a, &rows).unwrap();
    ledger.verified(&a, "proof").unwrap();
    ledger.finish(&a, "definition", "proof").unwrap();
    drop(ledger);

    let before = std::fs::read(&path).unwrap();
    let reads_before = memory.operation_count();
    let ledger = Ledger::open(&path, false).unwrap();
    let set = ledger.get(a.provider).unwrap().unwrap();
    let mut input = draft(json!([
        literal("team","X-Team-Id","team-a"),
        {"id":"gateway","name":"X-Gateway-Auth","source":{"kind":"credential","refId":reference}},
        {"id":"environment","name":"X-Signature","source":{"kind":"env","variable":"FIXTURE_HEADER"}}
    ]));
    input.expected_version = set.version;
    let resolved = input
        .resolve_using(
            &url,
            Some(&set.origin),
            true,
            &mut |id, name, reference| {
                credentials.resolve(&ledger, a.provider, &set, id, name, reference)
            },
            |variable| {
                (variable == "FIXTURE_HEADER").then(|| Zeroizing::new("environment-fixture".into()))
            },
        )
        .unwrap();
    let models = fetch_models_resolved(&url, "synthetic-api", false, None, None, None, &resolved)
        .await
        .unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "model-fixture");
    let probe = probe_codex_draft(
        &url,
        "synthetic-api".into(),
        models[0].id.clone(),
        ApiProtocol::Responses,
        &resolved,
    )
    .await
    .unwrap();
    assert!(probe.ok);
    endpoint.await.unwrap();
    assert_eq!(memory.operation_count(), reads_before + 1);
    assert!(std::fs::read(&path).unwrap() == before);
    assert!(!serde_json::to_string(&probe).unwrap().contains("fixture"));
}
