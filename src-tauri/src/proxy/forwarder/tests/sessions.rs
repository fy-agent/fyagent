use super::*;

#[test]
fn opencode_upstream_host_matching() {
    // With or without a port, and subdomains, count as OpenCode; other
    // upstreams must not (they would otherwise gain a stray header).
    for host in ["opencode.ai", "opencode.ai:443", "zen.opencode.ai"] {
        assert!(
            is_opencode_upstream(Some(host)),
            "{host} should be recognised as OpenCode"
        );
    }
    for host in [
        "api.anthropic.com",
        "notopencode.ai",
        "example.com",
        "127.0.0.1:15721",
    ] {
        assert!(
            !is_opencode_upstream(Some(host)),
            "{host} must not be recognised as OpenCode"
        );
    }
    assert!(!is_opencode_upstream(None));
}

#[test]
fn conversation_fingerprint_is_stable_per_conversation() {
    let turn1 = json!({
        "system": "You are an assistant.",
        "messages": [{"role": "user", "content": "first question"}]
    });
    // Later turns of the same conversation append messages; system and the
    // first user message stay put.
    let turn2 = json!({
        "system": "You are an assistant.",
        "messages": [
            {"role": "user", "content": "first question"},
            {"role": "assistant", "content": "answer"},
            {"role": "user", "content": "follow-up"}
        ]
    });
    let other = json!({
        "system": "You are an assistant.",
        "messages": [{"role": "user", "content": "another conversation"}]
    });

    let a = conversation_fingerprint(&turn1).expect("fingerprint");
    let b = conversation_fingerprint(&turn2).expect("fingerprint");
    let c = conversation_fingerprint(&other).expect("fingerprint");
    assert_eq!(a, b, "one conversation must keep a single session id");
    assert_ne!(a, c, "different conversations must not share a session id");
    assert!(
        a.starts_with("ccsw-"),
        "prefix keeps the origin recognisable: {a}"
    );
}

#[test]
fn conversation_fingerprint_requires_conversation_content() {
    assert!(conversation_fingerprint(&json!({"model": "x"})).is_none());
}

#[test]
fn conversation_fingerprint_ignores_cache_control() {
    // Clients move `cache_control` between messages as a conversation grows
    // (Claude Code puts it on the first user message, then on the last one);
    // the session id must not change with it.
    let first = json!({
        "system": "You are an assistant.",
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": "hello", "cache_control": {"type": "ephemeral"}}
            ]
        }]
    });
    let later = json!({
        "system": "You are an assistant.",
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hello"}]},
            {"role": "assistant", "content": "hi"},
            {"role": "user", "content": [
                {"type": "text", "text": "again", "cache_control": {"type": "ephemeral"}}
            ]}
        ]
    });
    assert_eq!(
        conversation_fingerprint(&first),
        conversation_fingerprint(&later),
        "cache_control placement must not change the session id"
    );
}

#[test]
fn opencode_session_precedence() {
    // native client header > client-provided id > fingerprint > generated id
    assert_eq!(
        pick_opencode_session(Some("native"), Some("client"), Some("fp"), "gen").as_deref(),
        Some("native")
    );
    assert_eq!(
        pick_opencode_session(None, Some("client"), Some("fp"), "gen").as_deref(),
        Some("client")
    );
    assert_eq!(
        pick_opencode_session(None, None, Some("fp"), "gen").as_deref(),
        Some("fp")
    );
    assert_eq!(
        pick_opencode_session(None, None, None, "gen").as_deref(),
        Some("gen")
    );
    // Blank candidates are skipped, and nothing is sent when all are blank.
    assert_eq!(
        pick_opencode_session(Some("   "), None, None, "gen").as_deref(),
        Some("gen")
    );
    assert_eq!(pick_opencode_session(None, None, None, "  "), None);
}

#[test]
fn native_session_header_recognises_real_client_headers() {
    // Claude Code and Codex each send one of these; unknown headers do not count.
    for name in [
        "x-claude-code-session-id",
        "session-id",
        "session_id",
        "x-session-id",
    ] {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::HeaderName::from_static(name),
            http::HeaderValue::from_static("abc123"),
        );
        assert_eq!(native_session_header(&headers), Some("abc123"), "{name}");
    }

    let mut blank = http::HeaderMap::new();
    blank.insert(
        http::HeaderName::from_static("session_id"),
        http::HeaderValue::from_static("  "),
    );
    assert_eq!(native_session_header(&blank), None);

    let mut other = http::HeaderMap::new();
    other.insert(
        http::HeaderName::from_static("x-request-id"),
        http::HeaderValue::from_static("ignored"),
    );
    assert_eq!(native_session_header(&other), None);
    assert_eq!(native_session_header(&http::HeaderMap::new()), None);
}

#[test]
fn codex_oauth_session_headers_match_codex_cache_identity() {
    let headers = build_codex_oauth_session_headers("session-123");
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        map.insert(name, value);
    }

    assert_eq!(
        map.get("session_id"),
        Some(&HeaderValue::from_static("session-123"))
    );
    assert_eq!(
        map.get("x-client-request-id"),
        Some(&HeaderValue::from_static("session-123"))
    );
    assert_eq!(
        map.get("x-codex-window-id"),
        Some(&HeaderValue::from_static("session-123:0"))
    );
}

#[test]
fn managed_account_upstream_rejects_proxy_managed_placeholder_header() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_static("Bearer PROXY_MANAGED"),
    );

    let err = reject_proxy_placeholder_for_managed_account_upstream(
        "https://api.githubcopilot.com/chat/completions",
        &headers,
    )
    .expect_err("placeholder should be rejected before upstream");

    assert!(matches!(
        err,
        ProxyError::AuthError(message) if message.contains("PROXY_MANAGED")
    ));

    let xai_err = reject_proxy_placeholder_for_managed_account_upstream(
        "https://api.x.ai/v1/responses",
        &headers,
    )
    .expect_err("xAI placeholder should be rejected before upstream");
    assert!(matches!(
        xai_err,
        ProxyError::AuthError(message) if message.contains("PROXY_MANAGED")
    ));
}

#[test]
fn codex_oauth_upstream_rejects_proxy_managed_placeholder_header() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_static("Bearer PROXY_MANAGED"),
    );

    let err = reject_proxy_placeholder_for_managed_account_upstream(
        "https://chatgpt.com/backend-api/codex/responses",
        &headers,
    )
    .expect_err("placeholder should be rejected before upstream");

    assert!(matches!(
        err,
        ProxyError::AuthError(message) if message.contains("PROXY_MANAGED")
    ));
}

#[test]
fn non_managed_upstream_allows_proxy_managed_placeholder_guard() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        HeaderValue::from_static("Bearer PROXY_MANAGED"),
    );

    reject_proxy_placeholder_for_managed_account_upstream(
        "https://api.example.com/v1/messages",
        &headers,
    )
    .expect("guard is scoped to managed-account upstreams");
}

#[test]
fn exact_header_case_preserved_for_native_claude_only() {
    let provider = test_provider_with_type(None);

    assert!(should_preserve_exact_header_case(
        "Claude",
        &provider,
        Some("anthropic"),
        false
    ));
    assert!(!should_preserve_exact_header_case(
        "Claude",
        &provider,
        Some("openai_responses"),
        false
    ));
    assert!(!should_preserve_exact_header_case(
        "Codex", &provider, None, false
    ));
    assert!(!should_preserve_exact_header_case(
        "Gemini", &provider, None, false
    ));
}

#[test]
fn exact_header_case_skipped_for_codex_oauth_and_copilot() {
    let codex_oauth = test_provider_with_type(Some("codex_oauth"));
    let copilot = test_provider_with_type(Some("github_copilot"));

    assert!(!should_preserve_exact_header_case(
        "Claude",
        &codex_oauth,
        Some("openai_responses"),
        false
    ));
    assert!(!should_preserve_exact_header_case(
        "Claude",
        &copilot,
        Some("openai_chat"),
        true
    ));
}

#[test]
fn official_codex_rejects_stale_proxy_placeholder_with_restart_hint() {
    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::AUTHORIZATION,
        HeaderValue::from_static("Bearer PROXY_MANAGED"),
    );
    let mut provider = test_provider_with_type(None);
    provider.id = "codex-official".to_string();
    provider.category = Some("official".to_string());
    let error = validate_codex_official_authorization(&headers, &provider, None, None)
        .expect_err("stale placeholder must be rejected");
    assert!(matches!(error, ProxyError::AuthError(message) if message.contains("重启 Codex")));
}

#[test]
fn managed_codex_official_rejects_a_different_session_account() {
    let mut provider = test_provider_with_type(Some("codex_oauth"));
    provider.category = Some("official".to_string());
    provider.meta.as_mut().expect("provider meta").auth_binding =
        Some(crate::provider::AuthBinding {
            source: crate::provider::AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("local-account-b".to_string()),
        });

    let mut headers = HeaderMap::new();
    headers.insert(
        http::header::AUTHORIZATION,
        HeaderValue::from_static("Bearer account-a-token"),
    );
    headers.insert(
        "chatgpt-account-id",
        HeaderValue::from_static("workspace-shared"),
    );
    let error = validate_codex_official_authorization(
        &headers,
        &provider,
        Some("workspace-shared"),
        Some(false),
    )
    .expect_err("another user's bearer in the same workspace must be rejected");
    assert!(matches!(error, ProxyError::AuthError(message) if message.contains("重启 Codex")));

    validate_codex_official_authorization(
        &headers,
        &provider,
        Some("workspace-shared"),
        Some(true),
    )
    .expect("the selected account may pass through");
}
