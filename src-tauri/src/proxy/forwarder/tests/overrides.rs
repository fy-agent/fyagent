use super::*;

#[test]
fn xai_native_responses_request_gate_covers_existing_native_routes() {
    let mut provider = test_provider_with_type(Some("xai_oauth"));
    provider.settings_config = json!({"model": "grok-4.5"});
    let original = json!({
        "model": "gpt-5.6-sol", "stop": ["end"],
        "tools": [{"type": "namespace", "name": "mcp__codex_app", "tools": [{
            "type": "function", "name": "automation_update", "parameters": null
        }]}],
        "input": [{"type": "agent_message", "content": [{"type": "input_text", "text": "task"}]}]
    });
    for app in [AppType::Codex, AppType::GrokBuild, AppType::OpenCode] {
        for endpoint in [
            "/responses",
            "/v1/responses?stream=true",
            "/responses/compact",
        ] {
            let mut body = original.clone();
            prepare_xai_native_responses_request(&app, &provider, endpoint, &mut body).unwrap();
            assert_eq!(body["model"], "grok-4.5");
            assert!(body.get("stop").is_none());
            assert_eq!(body["tools"][0]["type"], "function");
            assert_eq!(body["tools"][0]["parameters"]["type"], "object");
            assert_eq!(body["input"][0]["type"], "message");
        }
    }
    for (app, endpoint) in [
        (AppType::Claude, "/responses"),
        (AppType::Codex, "/chat/completions"),
    ] {
        let mut body = original.clone();
        prepare_xai_native_responses_request(&app, &provider, endpoint, &mut body).unwrap();
        assert_eq!(body, original);
    }
    let mut body = original.clone();
    prepare_xai_native_responses_request(
        &AppType::Codex,
        &test_provider_with_type(None),
        "/responses",
        &mut body,
    )
    .unwrap();
    assert_eq!(body, original);
}

#[test]
fn canonical_json_sorts_object_keys_for_cache_trace_hashes() {
    let left = json!({
        "tools": [
            {
                "parameters": {
                    "properties": {
                        "b": {"type": "string"},
                        "a": {"type": "number"}
                    },
                    "type": "object"
                },
                "name": "lookup"
            }
        ]
    });
    let right = json!({
        "tools": [
            {
                "name": "lookup",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "a": {"type": "number"},
                        "b": {"type": "string"}
                    }
                }
            }
        ]
    });

    assert_eq!(
        crate::proxy::json_canonical::canonical_json_string(&left),
        crate::proxy::json_canonical::canonical_json_string(&right)
    );
    assert_eq!(
        short_value_hash(Some(&left)),
        short_value_hash(Some(&right))
    );
}

#[test]
fn prepare_upstream_request_body_filters_private_fields_and_canonicalizes_order() {
    let body = json!({
        "z": 1,
        "_internal": "drop",
        "tools": [
            {
                "name": "lookup",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "_id": {
                            "_private_note": "drop",
                            "type": "string"
                        },
                        "b": {"type": "number"},
                        "a": {"type": "string"}
                    }
                }
            }
        ],
        "a": 2
    });

    let prepared = prepare_upstream_request_body(body);

    assert!(prepared.get("_internal").is_none());
    assert!(prepared["tools"][0]["parameters"]["properties"]
        .get("_id")
        .is_some());
    assert!(prepared["tools"][0]["parameters"]["properties"]["_id"]
        .get("_private_note")
        .is_none());
    assert_eq!(
        serde_json::to_string(&prepared).unwrap(),
        r#"{"a":2,"tools":[{"name":"lookup","parameters":{"properties":{"_id":{"type":"string"},"a":{"type":"string"},"b":{"type":"number"}},"type":"object"}}],"z":1}"#
    );
}

#[test]
fn local_proxy_body_overrides_deep_merge_final_body_without_stream() {
    let mut body = json!({
        "model": "before",
        "stream": false,
        "metadata": {
            "keep": true,
            "temperature": 1
        },
        "messages": [{ "role": "user", "content": "hello" }]
    });
    let overrides = LocalProxyRequestOverrides {
        headers: HashMap::new(),
        body: Some(json!({
            "model": "after",
            "stream": true,
            "metadata": {
                "temperature": 0.2,
                "top_p": 0.9
            },
            "messages": []
        })),
    };

    assert!(apply_local_proxy_body_overrides(&mut body, &overrides));

    assert_eq!(body["model"], "after");
    assert_eq!(body["stream"], false);
    assert_eq!(body["metadata"]["keep"], true);
    assert_eq!(body["metadata"]["temperature"], 0.2);
    assert_eq!(body["metadata"]["top_p"], 0.9);
    assert_eq!(body["messages"], json!([]));
}

#[test]
fn local_proxy_header_overrides_replace_allowed_headers_only() {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::USER_AGENT,
        http::HeaderValue::from_static("original"),
    );
    headers.insert(
        http::header::AUTHORIZATION,
        http::HeaderValue::from_static("Bearer good"),
    );
    headers.insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );

    let overrides = LocalProxyRequestOverrides {
        headers: HashMap::from([
            ("User-Agent".to_string(), "custom".to_string()),
            ("X-Test".to_string(), "ok".to_string()),
            ("Authorization".to_string(), "Bearer bad".to_string()),
            ("Content-Type".to_string(), "text/plain".to_string()),
            ("X-Bad".to_string(), "bad\nvalue".to_string()),
        ]),
        body: None,
    };

    apply_local_proxy_header_overrides(&mut headers, Some(&overrides), false);

    assert_eq!(
        headers
            .get(http::header::USER_AGENT)
            .and_then(|value| value.to_str().ok()),
        Some("custom")
    );
    assert_eq!(
        headers
            .get(http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer good")
    );
    assert_eq!(
        headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    assert_eq!(
        headers.get("x-test").and_then(|value| value.to_str().ok()),
        Some("ok")
    );
    assert!(headers.get("x-bad").is_none());
}

#[test]
fn local_proxy_header_overrides_are_skipped_for_copilot() {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::USER_AGENT,
        http::HeaderValue::from_static("copilot"),
    );
    let overrides = LocalProxyRequestOverrides {
        headers: HashMap::from([("User-Agent".to_string(), "custom".to_string())]),
        body: None,
    };

    apply_local_proxy_header_overrides(&mut headers, Some(&overrides), true);

    assert_eq!(
        headers
            .get(http::header::USER_AGENT)
            .and_then(|value| value.to_str().ok()),
        Some("copilot")
    );
}
