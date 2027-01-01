#![cfg(test)]
use super::*;
use sha2::Digest;

#[tokio::test]
async fn refresh_post_must_not_follow_redirects_or_repeat_the_grant() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    let hops = Arc::new(AtomicUsize::new(0));
    let seen = hops.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = axum::Router::new()
        .route(
            "/token",
            axum::routing::post(|| async { axum::response::Redirect::temporary("/elsewhere") }),
        )
        .route(
            "/elsewhere",
            axum::routing::post(move || async move {
                seen.fetch_add(1, Ordering::SeqCst);
                axum::http::StatusCode::BAD_REQUEST
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut endpoints = OpenAiOAuthEndpoints::production();
    endpoints.token_url = format!("http://{address}/token");
    let result = refresh_oauth_grant_at(&endpoints, "synthetic-refresh").await;
    server.abort();
    assert!(result.is_err());
    assert_eq!(hops.load(Ordering::SeqCst), 0);
}

#[tokio::test]
#[serial_test::serial]
async fn refresh_http_distinguishes_invalid_grant_from_transient_failures() {
    for (status, body, terminal) in [
        (400, r#"{"error":"invalid_grant"}"#, true),
        (400, r#"{"error":"refresh_token_reused"}"#, true),
        (400, r#"{"error":{"code":"refresh_token_reused"}}"#, true),
        (403, r#"{"error":"TOS_VIOLATION"}"#, true),
        (400, r#"{"error":"invalid_request"}"#, false),
        (400, "invalid JSON", false),
        (401, "invalid JSON", true),
        (429, r#"{"error":"invalid_grant"}"#, false),
        (503, r#"{"error":"invalid_grant"}"#, false),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = axum::Router::new().route(
            "/token",
            axum::routing::post(move || async move {
                (axum::http::StatusCode::from_u16(status).unwrap(), body)
            }),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let mut endpoints = OpenAiOAuthEndpoints::production();
        endpoints.token_url = format!("http://{address}/token");
        let error = refresh_oauth_grant_at(&endpoints, "synthetic-refresh")
            .await
            .err()
            .expect("synthetic error response");
        assert_eq!(
            matches!(error, OpenAiOAuthError::RefreshTokenInvalid),
            terminal,
            "HTTP {status}"
        );
        assert!(!format!("{error:?}").contains("synthetic-refresh"));
        server.abort();
    }
}

#[test]
fn pkce_challenge_is_s256_of_verifier() {
    let pkce = generate_pkce();
    assert!(pkce.code_verifier.len() >= 43);
    let digest = Sha256::digest(pkce.code_verifier.as_bytes());
    assert_eq!(pkce.code_challenge, URL_SAFE_NO_PAD.encode(digest));
    assert!(!pkce.code_verifier.contains('='));
}

#[test]
fn state_is_32_byte_entropy_encoded() {
    let state = generate_state();
    let decoded = URL_SAFE_NO_PAD.decode(&state).expect("state");
    assert_eq!(decoded.len(), 32);
    assert_ne!(state, generate_state());
}

#[test]
fn authorize_url_uses_first_party_query_and_hides_nothing_required() {
    let endpoints = OpenAiOAuthEndpoints::production();
    let pkce = generate_pkce();
    let url = build_authorize_url(
        &endpoints,
        "http://localhost:1455/auth/callback",
        &pkce,
        "state-value",
    );
    let parsed = Url::parse(&url).unwrap();
    assert_eq!(parsed.host_str(), Some(OPENAI_OFFICIAL_HOST));
    assert_eq!(parsed.path(), "/oauth/authorize");
    let query: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
    assert_eq!(query.get("code_challenge_method").unwrap(), "S256");
    assert_eq!(query.get("originator").unwrap(), OPENAI_ORIGINATOR);
    assert_eq!(query.get("scope").unwrap(), OPENAI_SCOPE);
    assert!(!url.contains("code_verifier"));
    assert!(
        url.matches('&').count() >= 8,
        "authorize URL must carry the full first-party query"
    );
}

#[test]
fn callback_rejects_wrong_method_path_host_state_and_size() {
    let state = "expected-state";
    assert_eq!(
        validate_callback_request(
            "POST",
            CALLBACK_PATH,
            Some("127.0.0.1:1455"),
            1455,
            None,
            "/auth/callback?code=abc&state=expected-state",
            state,
        ),
        CallbackDecision::Invalid
    );
    assert_eq!(
        validate_callback_request(
            "GET",
            "/other",
            Some("127.0.0.1:1455"),
            1455,
            None,
            "/other?code=abc&state=expected-state",
            state,
        ),
        CallbackDecision::Invalid
    );
    assert_eq!(
        validate_callback_request(
            "GET",
            CALLBACK_PATH,
            Some("example.com:1455"),
            1455,
            None,
            "/auth/callback?code=abc&state=expected-state",
            state,
        ),
        CallbackDecision::Invalid
    );
    assert_eq!(
        validate_callback_request(
            "GET",
            CALLBACK_PATH,
            Some("127.0.0.1:1455"),
            1455,
            Some(MAX_CALLBACK_BYTES + 1),
            "/auth/callback?code=abc&state=expected-state",
            state,
        ),
        CallbackDecision::Invalid
    );
    assert_eq!(
        validate_callback_request(
            "GET",
            CALLBACK_PATH,
            Some("127.0.0.1:1455"),
            1455,
            None,
            "/auth/callback?code=abc&state=other-state",
            state,
        ),
        CallbackDecision::Invalid
    );
    assert_eq!(
        validate_callback_request(
            "GET",
            CALLBACK_PATH,
            Some("127.0.0.1:1455"),
            1455,
            None,
            "/auth/callback?error=access_denied&state=expected-state",
            state,
        ),
        CallbackDecision::Denied
    );
    assert_eq!(
        validate_callback_request(
            "GET",
            CALLBACK_PATH,
            Some("localhost:1457"),
            1457,
            None,
            "/auth/callback?code=one-time&state=expected-state",
            state,
        ),
        CallbackDecision::Authorized {
            code: "one-time".to_string()
        }
    );
}

// Browser login checks the registered ports even when its test callback
// binds an ephemeral port. Keep that probe out of the fallback assertion.
#[tokio::test]
#[serial_test::serial(managed_auth_loopback)]
async fn occupying_preferred_port_falls_back_then_reports_busy() {
    let _preferred =
        std::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], LOOPBACK_PREFERRED_PORT)));
    match bind_registered_loopback() {
        Ok(listener) => assert_eq!(listener.port, LOOPBACK_FALLBACK_PORT),
        Err(outcome) => assert_eq!(outcome, LoopbackBindOutcome::BothBusy),
    }
    let _fallback =
        std::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], LOOPBACK_FALLBACK_PORT)));
    if _preferred.is_ok() && _fallback.is_ok() {
        assert_eq!(
            bind_registered_loopback().err(),
            Some(LoopbackBindOutcome::BothBusy)
        );
    }
}

#[test]
fn conflicting_or_missing_subjects_are_rejected() {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
    let conflicting = URL_SAFE_NO_PAD.encode(
            br#"{"chatgpt_account_id":"acct-a","https://api.openai.com/auth":{"chatgpt_account_id":"acct-b"}}"#,
        );
    let missing = URL_SAFE_NO_PAD.encode(br#"{"email":"person@example.com"}"#);
    let valid = URL_SAFE_NO_PAD.encode(
            br#"{"chatgpt_account_id":"acct-1","email":"person@example.com","organizations":[{"id":"ws-1"}]}"#,
        );
    let grant = |payload: &str| OpenAiTokenGrant {
        access_token: format!("{header}.{payload}.sig"),
        refresh_token: Some("refresh".into()),
        id_token: None,
        expires_in: Some(3600),
    };
    assert!(extract_identity(&grant(&conflicting)).is_err());
    assert!(extract_identity(&grant(&missing)).is_err());
    let identity = extract_identity(&grant(&valid)).expect("identity");
    assert_eq!(identity.subject, "acct-1");
    assert_eq!(identity.tenant, "ws-1");
    assert_eq!(identity.login, "person@example.com");
}
