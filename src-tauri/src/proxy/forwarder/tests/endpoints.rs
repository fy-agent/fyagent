use super::*;

#[test]
fn rewrite_claude_transform_endpoint_strips_beta_for_chat_completions() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/v1/messages?beta=true&foo=bar",
        "openai_chat",
        false,
        &json!({ "model": "gpt-5.4" }),
    );

    assert_eq!(endpoint, "/v1/chat/completions?foo=bar");
    assert_eq!(passthrough_query.as_deref(), Some("foo=bar"));
}

#[test]
fn rewrite_claude_transform_endpoint_strips_beta_for_responses() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/claude/v1/messages?beta=true&x-id=1",
        "openai_responses",
        false,
        &json!({ "model": "gpt-5.4" }),
    );

    assert_eq!(endpoint, "/v1/responses?x-id=1");
    assert_eq!(passthrough_query.as_deref(), Some("x-id=1"));
}

#[test]
fn rewrite_codex_responses_endpoint_to_chat_preserves_query() {
    let (endpoint, passthrough_query) =
        rewrite_codex_responses_endpoint_to_chat("/v1/responses?foo=bar");

    assert_eq!(endpoint, "/chat/completions?foo=bar");
    assert_eq!(passthrough_query.as_deref(), Some("foo=bar"));
}

#[test]
fn prepend_claude_code_system_prompt_from_string() {
    let mut body = json!({ "system": "You are a Codex agent." });
    prepend_claude_code_system_prompt(&mut body);
    let system = body["system"].as_array().unwrap();
    assert_eq!(system[0]["text"], CLAUDE_CODE_SYSTEM_IDENTITY);
    assert_eq!(system[1]["text"], "You are a Codex agent.");
}

#[test]
fn prepend_claude_code_system_prompt_when_absent() {
    let mut body = json!({});
    prepend_claude_code_system_prompt(&mut body);
    let system = body["system"].as_array().unwrap();
    assert_eq!(system.len(), 1);
    assert_eq!(system[0]["text"], CLAUDE_CODE_SYSTEM_IDENTITY);
}

#[test]
fn prepend_claude_code_system_prompt_is_idempotent() {
    let mut body = json!({ "system": "orig" });
    prepend_claude_code_system_prompt(&mut body);
    prepend_claude_code_system_prompt(&mut body);
    let system = body["system"].as_array().unwrap();
    assert_eq!(system.len(), 2);
    assert_eq!(system[0]["text"], CLAUDE_CODE_SYSTEM_IDENTITY);
    assert_eq!(system[1]["text"], "orig");
}

#[test]
fn rewrite_codex_responses_endpoint_to_anthropic_preserves_query() {
    let (endpoint, passthrough_query) =
        rewrite_codex_responses_endpoint_to_anthropic("/responses?x=1");
    assert_eq!(endpoint, "/v1/messages?x=1");
    assert_eq!(passthrough_query.as_deref(), Some("x=1"));

    let (endpoint, _) = rewrite_codex_responses_endpoint_to_anthropic("/v1/responses");
    assert_eq!(endpoint, "/v1/messages");
}

#[test]
fn codex_anthropic_full_endpoint_guard_avoids_double_messages() {
    // On the Codex→Anthropic path a base URL already ending in `/v1/messages` (switch
    // off) must be treated as a full endpoint by the real `base_url_is_full_endpoint`.

    // Without the guard, build_url would concatenate the pasted endpoint with the
    // rewritten `/v1/messages` target, producing a broken double suffix.
    use super::super::providers::ProviderAdapter;
    let doubled = super::super::providers::CodexAdapter::new()
        .build_url("https://host.example/v1/messages", "/v1/messages");
    assert_eq!(doubled, "https://host.example/v1/messages/v1/messages");

    // With the guard, the pasted URL is used verbatim (plus preserved query). Includes
    // query/fragment/whitespace suffixes, which must not hide the endpoint (fix: a base
    // like `.../v1/messages?beta=true` previously evaded the suffix check).
    for base in [
        "https://host.example/v1/messages",
        "https://host.example/v1/messages/",
        "https://host.example/api/v1/messages", // prefixed gateway
        "https://host.example/v1/messages?beta=true",
        "https://host.example/v1/messages/?beta=true",
        "https://host.example/v1/messages#frag",
        "  https://host.example/v1/messages  ",
    ] {
        assert!(
            base_url_is_full_endpoint(base, "/v1/messages"),
            "expected full-endpoint match: {base:?}"
        );
    }
    assert_eq!(
        append_query_to_full_url("https://host.example/v1/messages", Some("x=1")),
        "https://host.example/v1/messages?x=1"
    );
    // A base URL that already carries its own query is preserved verbatim (no double
    // `/v1/messages`, query kept).
    assert_eq!(
        append_query_to_full_url("https://host.example/v1/messages?beta=true", None),
        "https://host.example/v1/messages?beta=true"
    );

    // A non-endpoint base (origin/prefix) must NOT match, so build_url still appends.
    assert!(!base_url_is_full_endpoint(
        "https://host.example",
        "/v1/messages"
    ));
    assert!(!base_url_is_full_endpoint(
        "https://host.example/v1",
        "/v1/messages"
    ));
    // The shared helper also backs the Chat path's `/chat/completions` guard.
    assert!(base_url_is_full_endpoint(
        "https://host.example/v1/chat/completions?api-version=2024",
        "/chat/completions"
    ));
}

#[test]
fn codex_client_fingerprint_headers_are_dropped_for_anthropic_upstreams() {
    // Codex/OpenAI fingerprints a native Claude Code client never sends → must drop.
    for header in [
        "originator",
        "session_id",
        "session-id",
        "thread-id",
        "conversation_id",
        "chatgpt-account-id",
        "x-openai-subagent",
        "x-client-request-id",
        "x-codex-window-id",
        "openai-beta",
        "openai-organization",
        "openai-project",
        "version",
        "x-stainless-lang",
        "x-stainless-runtime",
        "x-codex-turn-id",
        // ChatGPT 登录态下的身份头，Stack 请求发往第三方时同样不能带出去。
        "x-oai-attestation",
        "x-openai-fedramp",
        "x-openai-account-routing-override",
        "x-openai-memgen-request",
        "x-openai-internal-codex-responses-lite",
        "x-responsesapi-include-timing-metrics",
    ] {
        assert!(
            is_codex_client_fingerprint_header(header),
            "expected {header} to be dropped while impersonating Claude Code"
        );
    }

    // Headers a real Claude Code client sends (or that the forwarder rebuilds) must
    // NOT be caught by the denylist.
    for header in [
        "anthropic-version",
        "anthropic-beta",
        "user-agent",
        "accept",
        "content-type",
        "x-app",
    ] {
        assert!(
            !is_codex_client_fingerprint_header(header),
            "{header} must be preserved while impersonating Claude Code"
        );
    }
}

#[test]
fn codex_anthropic_cache_is_default_on_but_honors_sub_switch() {
    let default = codex_anthropic_cache_config(&OptimizerConfig::default());
    assert!(default.enabled);
    assert!(default.cache_injection);

    let disabled = codex_anthropic_cache_config(&OptimizerConfig {
        cache_injection: false,
        ..OptimizerConfig::default()
    });
    assert!(disabled.enabled);
    assert!(!disabled.cache_injection);
}

#[test]
fn rewrite_codex_responses_compact_endpoint_to_chat_preserves_query() {
    let (endpoint, passthrough_query) =
        rewrite_codex_responses_endpoint_to_chat("/v1/responses/compact?foo=bar");

    assert_eq!(endpoint, "/chat/completions?foo=bar");
    assert_eq!(passthrough_query.as_deref(), Some("foo=bar"));
}

#[test]
fn rewrite_claude_transform_endpoint_uses_copilot_path() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/v1/messages?beta=true&x-id=1",
        "anthropic",
        true,
        &json!({ "model": "claude-sonnet-4-6" }),
    );

    assert_eq!(endpoint, "/chat/completions?x-id=1");
    assert_eq!(passthrough_query.as_deref(), Some("x-id=1"));
}

#[test]
fn rewrite_claude_transform_endpoint_uses_copilot_responses_path() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/v1/messages?beta=true&x-id=1",
        "openai_responses",
        true,
        &json!({ "model": "gpt-5.4" }),
    );

    assert_eq!(endpoint, "/v1/responses?x-id=1");
    assert_eq!(passthrough_query.as_deref(), Some("x-id=1"));
}

#[test]
fn rewrite_claude_transform_endpoint_maps_gemini_generate_content() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/v1/messages?beta=true&x-id=1",
        "gemini_native",
        false,
        &json!({ "model": "gemini-2.5-pro" }),
    );

    assert_eq!(
        endpoint,
        "/v1beta/models/gemini-2.5-pro:generateContent?x-id=1"
    );
    assert_eq!(passthrough_query.as_deref(), Some("x-id=1"));
}

/// Regression: body.model arriving as the resource-name form
/// `models/gemini-2.5-pro` must not produce a doubled
/// `/v1beta/models/models/...` path.
#[test]
fn rewrite_claude_transform_endpoint_strips_gemini_model_resource_prefix() {
    let (endpoint, _) = rewrite_claude_transform_endpoint(
        "/v1/messages",
        "gemini_native",
        false,
        &json!({ "model": "models/gemini-2.5-pro" }),
    );

    assert_eq!(endpoint, "/v1beta/models/gemini-2.5-pro:generateContent");
}

#[test]
fn rewrite_claude_transform_endpoint_maps_gemini_streaming() {
    let (endpoint, passthrough_query) = rewrite_claude_transform_endpoint(
        "/v1/messages?beta=true",
        "gemini_native",
        false,
        &json!({ "model": "gemini-2.5-flash", "stream": true }),
    );

    assert_eq!(
        endpoint,
        "/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
    );
    assert_eq!(passthrough_query.as_deref(), Some("alt=sse"));
}

#[test]
fn append_query_to_full_url_preserves_existing_query_string() {
    let url = append_query_to_full_url("https://relay.example/api?foo=bar", Some("x-id=1"));

    assert_eq!(url, "https://relay.example/api?foo=bar&x-id=1");
}

#[test]
fn alpha_search_rewrites_known_full_responses_urls() {
    let cases = [
        (
            "https://relay.example/Gateway/%2F/v1/Responses/Compact/?api-version=CaseValue#fragment",
            "https://relay.example/Gateway/%2F/v1/alpha/search?api-version=CaseValue&client_version=0.144.6",
        ),
        (
            "https://relay.example/v1/responses",
            "https://relay.example/v1/alpha/search?client_version=0.144.6",
        ),
        (
            "https://relay.example/backend-api/codex/responses/compact/",
            "https://relay.example/backend-api/codex/alpha/search?client_version=0.144.6",
        ),
        (
            "https://relay.example/custom/%2F/v1/responses?api-version=2026-07",
            "https://relay.example/custom/%2F/v1/alpha/search?api-version=2026-07&client_version=0.144.6",
        ),
    ];

    for (base_url, expected) in cases {
        assert_eq!(
            rewrite_codex_standalone_full_url(
                base_url,
                Some("client_version=0.144.6"),
                CodexStandaloneEndpoint::AlphaSearch,
            )
            .expect("known Responses full URL should be rewritable"),
            expected
        );
    }
}

#[test]
fn images_generations_rewrites_known_full_codex_urls() {
    let cases = [
        (
            "https://relay.example/Gateway/v1/Images/Edits/?api-version=CaseValue#fragment",
            "https://relay.example/Gateway/v1/images/generations?api-version=CaseValue&client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/responses",
            "https://relay.example/v1/images/generations?client_version=0.145.0",
        ),
        (
            "https://relay.example/backend-api/codex/responses/compact/",
            "https://relay.example/backend-api/codex/images/generations?client_version=0.145.0",
        ),
        (
            "https://relay.example/custom/%2F/v1/responses?api-version=2026-07",
            "https://relay.example/custom/%2F/v1/images/generations?api-version=2026-07&client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/chat/completions?api-version=2026-07",
            "https://relay.example/v1/images/generations?api-version=2026-07&client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/images/edits",
            "https://relay.example/v1/images/generations?client_version=0.145.0",
        ),
    ];

    for (base_url, expected) in cases {
        assert_eq!(
            rewrite_codex_standalone_full_url(
                base_url,
                Some("client_version=0.145.0"),
                CodexStandaloneEndpoint::ImagesGenerations,
            )
            .expect("known Codex full URL should be rewritable"),
            expected
        );
    }
}

#[test]
fn images_generations_preserves_existing_full_images_url() {
    let url = rewrite_codex_standalone_full_url(
        "https://relay.example/v1/images/generations?api-version=2026-07",
        Some("client_version=0.145.0"),
        CodexStandaloneEndpoint::ImagesGenerations,
    )
    .expect("full Images URL should be preserved");

    assert_eq!(
        url,
        "https://relay.example/v1/images/generations?api-version=2026-07&client_version=0.145.0"
    );
}

#[test]
fn images_generations_rejects_opaque_full_url_instead_of_misrouting_payload() {
    let error = rewrite_codex_standalone_full_url(
        "https://relay.example/custom/rpc-endpoint",
        Some("client_version=0.145.0"),
        CodexStandaloneEndpoint::ImagesGenerations,
    )
    .expect_err("opaque endpoint must fail closed");

    assert!(matches!(
        error,
        ProxyError::ConfigError(message)
            if message.contains("cannot derive /images/generations")
    ));
}

#[test]
fn codex_standalone_endpoint_recognizes_images_edits() {
    assert!(matches!(
        CodexStandaloneEndpoint::from_effective_endpoint("/images/edits?client_version=0.145.0"),
        Some(CodexStandaloneEndpoint::ImagesEdits)
    ));
    // Codex ImageGen never calls the variations route; keep it unrouted.
    assert!(CodexStandaloneEndpoint::from_effective_endpoint("/images/variations").is_none());
}

#[test]
fn images_edits_rewrites_known_full_codex_urls() {
    let cases = [
        (
            "https://relay.example/Gateway/v1/Chat/Completions/?api-version=CaseValue#fragment",
            "https://relay.example/Gateway/v1/images/edits?api-version=CaseValue&client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/responses",
            "https://relay.example/v1/images/edits?client_version=0.145.0",
        ),
        (
            "https://relay.example/backend-api/codex/responses/compact/",
            "https://relay.example/backend-api/codex/images/edits?client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/chat/completions?api-version=2026-07",
            "https://relay.example/v1/images/edits?api-version=2026-07&client_version=0.145.0",
        ),
        (
            "https://relay.example/v1/images/generations?api-version=2026-07",
            "https://relay.example/v1/images/edits?api-version=2026-07&client_version=0.145.0",
        ),
    ];

    for (base_url, expected) in cases {
        assert_eq!(
            rewrite_codex_standalone_full_url(
                base_url,
                Some("client_version=0.145.0"),
                CodexStandaloneEndpoint::ImagesEdits,
            )
            .expect("known Codex full URL should be rewritable"),
            expected
        );
    }
}

#[test]
fn images_edits_preserves_existing_full_edits_url() {
    let url = rewrite_codex_standalone_full_url(
        "https://relay.example/v1/images/edits?api-version=2026-07",
        Some("client_version=0.145.0"),
        CodexStandaloneEndpoint::ImagesEdits,
    )
    .expect("full Images edits URL should be preserved");

    assert_eq!(
        url,
        "https://relay.example/v1/images/edits?api-version=2026-07&client_version=0.145.0"
    );
}

#[test]
fn images_edits_rejects_opaque_full_url_instead_of_misrouting_payload() {
    let error = rewrite_codex_standalone_full_url(
        "https://relay.example/custom/rpc-endpoint",
        Some("client_version=0.145.0"),
        CodexStandaloneEndpoint::ImagesEdits,
    )
    .expect_err("opaque endpoint must fail closed");

    assert!(matches!(
        error,
        ProxyError::ConfigError(message)
            if message.contains("cannot derive /images/edits")
    ));
}

#[test]
fn alpha_search_rejects_opaque_full_url_instead_of_misrouting_payload() {
    let error = rewrite_codex_standalone_full_url(
        "https://relay.example/custom/rpc-endpoint",
        Some("client_version=0.144.6"),
        CodexStandaloneEndpoint::AlphaSearch,
    )
    .expect_err("opaque endpoint must fail closed");

    assert!(matches!(
        error,
        ProxyError::ConfigError(message)
            if message.contains("cannot derive /alpha/search")
    ));
}

#[test]
fn build_gemini_native_url_uses_origin_when_base_ends_with_v1beta() {
    let url = crate::proxy::gemini_url::build_gemini_native_url(
        "https://generativelanguage.googleapis.com/v1beta",
        "/v1beta/models/gemini-2.5-pro:generateContent",
    );

    assert_eq!(
        url,
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-pro:generateContent"
    );
}

#[test]
fn build_gemini_native_url_uses_origin_when_base_already_contains_models_prefix() {
    let url = crate::proxy::gemini_url::build_gemini_native_url(
        "https://generativelanguage.googleapis.com/v1beta/models",
        "/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
    );

    assert_eq!(
        url,
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
    );
}

#[test]
fn resolve_gemini_native_url_keeps_opaque_full_url_as_is() {
    let url = crate::proxy::gemini_url::resolve_gemini_native_url(
        "https://relay.example/custom/generate-content",
        "/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse",
        true,
    );

    assert_eq!(url, "https://relay.example/custom/generate-content?alt=sse");
}

// ==================== Copilot 动态 endpoint 路由相关测试 ====================

/// 验证 is_copilot 检测逻辑：通过 provider_type 判断
#[test]
fn copilot_detection_via_provider_type() {
    use crate::provider::{Provider, ProviderMeta};

    let provider = Provider {
        id: "test".to_string(),
        name: "Test Copilot".to_string(),
        settings_config: serde_json::json!({}),
        website_url: None,
        category: None,
        created_at: None,
        sort_index: None,
        notes: None,
        meta: Some(ProviderMeta {
            provider_type: Some("github_copilot".to_string()),
            ..Default::default()
        }),
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    };

    let is_copilot = provider
        .meta
        .as_ref()
        .and_then(|m| m.provider_type.as_deref())
        == Some("github_copilot");

    assert!(is_copilot, "应该通过 provider_type 检测为 Copilot");
}

/// 验证 is_copilot 检测逻辑：通过 base_url 判断
#[test]
fn copilot_detection_via_base_url() {
    let base_url = "https://api.githubcopilot.com";
    let is_copilot = base_url.contains("githubcopilot.com");
    assert!(is_copilot, "应该通过 base_url 检测为 Copilot");

    let non_copilot_url = "https://api.anthropic.com";
    let is_not_copilot = non_copilot_url.contains("githubcopilot.com");
    assert!(!is_not_copilot, "非 Copilot URL 不应被检测为 Copilot");
}

/// 验证企业版 endpoint（不包含 githubcopilot.com）场景下 is_copilot 仍然正确
#[test]
fn copilot_detection_for_enterprise_endpoint() {
    use crate::provider::{Provider, ProviderMeta};

    // 企业版场景：provider_type 是 github_copilot，但 base_url 可能是企业内部域名
    let provider = Provider {
        id: "enterprise".to_string(),
        name: "Enterprise Copilot".to_string(),
        settings_config: serde_json::json!({}),
        website_url: None,
        category: None,
        created_at: None,
        sort_index: None,
        notes: None,
        meta: Some(ProviderMeta {
            provider_type: Some("github_copilot".to_string()),
            ..Default::default()
        }),
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    };

    let enterprise_base_url = "https://copilot-api.corp.example.com";

    // is_copilot 应该通过 provider_type 检测成功，即使 base_url 不包含 githubcopilot.com
    let is_copilot = provider
        .meta
        .as_ref()
        .and_then(|m| m.provider_type.as_deref())
        == Some("github_copilot")
        || enterprise_base_url.contains("githubcopilot.com");

    assert!(
        is_copilot,
        "企业版 Copilot 应该通过 provider_type 被正确检测"
    );
}

/// 验证动态 endpoint 替换条件
#[test]
fn dynamic_endpoint_replacement_conditions() {
    // 条件：is_copilot && !is_full_url
    let test_cases = [
        (true, false, true, "Copilot + 非 full_url 应该替换"),
        (true, true, false, "Copilot + full_url 不应替换"),
        (false, false, false, "非 Copilot 不应替换"),
        (false, true, false, "非 Copilot + full_url 不应替换"),
    ];

    for (is_copilot, is_full_url, should_replace, desc) in test_cases {
        let will_replace = is_copilot && !is_full_url;
        assert_eq!(will_replace, should_replace, "{desc}");
    }
}
