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
