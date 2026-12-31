#![cfg(test)]
use super::*;

#[test]
fn leaves_ordinary_messages_unchanged() {
    let mut body = json!({
        "input": [{
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": "hello"}]
        }]
    });
    let original = body.clone();
    assert!(!rewrite_xai_agent_message_input_items(&mut body));
    assert_eq!(body, original);
}

#[test]
fn rewrites_agent_message_at_input_index_matching_xai_422() {
    let mut body = json!({
        "model": "grok-4.6",
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "go"}]},
            {"type": "function_call", "name": "spawn_agent", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": "ok"},
            {"type": "reasoning", "summary": []},
            {
                "type": "agent_message",
                "id": "amsg_child",
                "author": "/root",
                "recipient": "/root/review_uncommitted",
                "content": [
                    {"type": "input_text", "text": "Message Type: NEW_TASK\nPayload:\n"},
                    {"type": "encrypted_content", "encrypted_content": "Review the diff."}
                ]
            }
        ]
    });

    assert!(rewrite_xai_agent_message_input_items(&mut body));
    assert_eq!(body["input"][4]["type"], "message");
    assert_eq!(body["input"][4]["role"], "user");
    assert_eq!(body["input"][4]["content"][1]["text"], "Review the diff.");
    assert!(body["input"][4].get("author").is_none());
    assert_eq!(body["input"][0]["type"], "message");
    assert_eq!(body["input"][1]["type"], "function_call");
}

#[test]
fn rewrites_nested_agent_message_inside_object_wrapper() {
    let mut body = json!({
        "input": {
            "items": [{
                "type": "agent_message",
                "content": [{"type": "input_text", "text": "nested"}]
            }]
        }
    });
    assert!(rewrite_xai_agent_message_input_items(&mut body));
    assert_eq!(body["input"]["items"][0]["type"], "message");
    assert_eq!(body["input"]["items"][0]["role"], "user");
}

#[test]
fn request_compat_rewrites_agent_message_and_unknown_model_together() {
    let mut body = json!({
        "model": "gpt-5.6-sol",
        "input": [{
            "type": "agent_message",
            "content": [{"type": "input_text", "text": "hi"}]
        }]
    });
    let settings = json!({
        "modelCatalog": {"models": [{"slug": "grok-4.6"}, {"slug": "grok-4.5"}]}
    });
    apply_xai_native_responses_request_compat(&mut body, "grok", Some("grok-4.6"), &settings);
    assert_eq!(body["model"], "grok-4.6");
    assert_eq!(body["input"][0]["type"], "message");
    assert_eq!(body["input"][0]["role"], "user");
    assert_eq!(body["input"][0]["content"][0]["text"], "hi");
}

#[test]
fn request_compat_strips_grok_45_fields_after_model_remap() {
    // The subagent SKU only resolves to grok-4.5 after the remap, so the
    // remap must run before the sanitizer's grok-4.5 field stripping.
    let mut body = json!({
        "model": "gpt-5.6-sol",
        "presence_penalty": 0.5,
        "stop": ["\n"],
        "input": []
    });
    let settings = json!({
        "modelCatalog": {"models": [{"slug": "grok-4.5"}]}
    });
    apply_xai_native_responses_request_compat(&mut body, "grok", Some("grok-4.5"), &settings);
    assert_eq!(body["model"], "grok-4.5");
    assert!(body.get("presence_penalty").is_none());
    assert!(body.get("stop").is_none());
}

#[test]
fn remaps_unknown_openai_role_model_to_upstream() {
    let allowed = collect_xai_catalog_model_ids(&json!({
        "modelCatalog": {
            "models": [
                {"slug": "grok-4.6"},
                {"slug": "grok-4.5"}
            ]
        }
    }));
    let mut body = json!({"model": "gpt-5.6-sol", "input": []});
    assert_eq!(
        rewrite_xai_unknown_request_model(&mut body, "grok-4.6", &allowed),
        Some(("gpt-5.6-sol".to_string(), "grok-4.6".to_string()))
    );
    assert_eq!(body["model"], "grok-4.6");
}

#[test]
fn preserves_catalog_slug_instead_of_forcing_upstream() {
    let allowed = collect_xai_catalog_model_ids(&json!({
        "modelCatalog": {
            "models": [
                {"slug": "grok-4.6"},
                {"slug": "grok-4.5"}
            ]
        }
    }));
    let mut body = json!({"model": "grok-4.5"});
    assert_eq!(
        rewrite_xai_unknown_request_model(&mut body, "grok-4.6", &allowed),
        None
    );
    assert_eq!(body["model"], "grok-4.5");
}

#[test]
fn preserves_grok_prefixed_model_missing_from_catalog() {
    let allowed = collect_xai_catalog_model_ids(&json!({
        "modelCatalog": {"models": [{"slug": "grok-4.6"}]}
    }));

    // A real Grok SKU the catalog has not caught up with passes through.
    let mut body = json!({"model": "grok-4.7-fast"});
    assert_eq!(
        rewrite_xai_unknown_request_model(&mut body, "grok-4.6", &allowed),
        None
    );
    assert_eq!(body["model"], "grok-4.7-fast");

    // Provider-prefixed spelling passes too.
    let mut body = json!({"model": "xai/Grok-4.7-Fast"});
    assert_eq!(
        rewrite_xai_unknown_request_model(&mut body, "grok-4.6", &allowed),
        None
    );

    // Alien subagent SKUs are still remapped.
    let mut body = json!({"model": "luna"});
    assert_eq!(
        rewrite_xai_unknown_request_model(&mut body, "grok-4.6", &allowed),
        Some(("luna".to_string(), "grok-4.6".to_string()))
    );

    // Non-ASCII names must not panic on the prefix check (byte 4 splits a
    // CJK code point) and fall through to the remap.
    let mut body = json!({"model": "模型"});
    assert_eq!(
        rewrite_xai_unknown_request_model(&mut body, "grok-4.6", &allowed),
        Some(("模型".to_string(), "grok-4.6".to_string()))
    );
}

#[test]
fn fills_missing_model_with_upstream() {
    let allowed = HashSet::new();
    let mut body = json!({"input": []});
    assert_eq!(
        rewrite_xai_unknown_request_model(&mut body, "grok-4.6", &allowed),
        Some(("".to_string(), "grok-4.6".to_string()))
    );
    assert_eq!(body["model"], "grok-4.6");
}

#[test]
fn leaves_model_unchanged_when_upstream_is_empty() {
    let allowed = HashSet::new();
    let mut body = json!({"model": "gpt-5.6-sol"});
    assert_eq!(
        rewrite_xai_unknown_request_model(&mut body, "  ", &allowed),
        None
    );
    assert_eq!(body["model"], "gpt-5.6-sol");
}

#[test]
fn xai_native_responses_schema_regression() {
    let mut body = json!({
        "model": "grok-4.6",
        "tools": [{
            "type": "function",
            "name": "mcp__codex_app__automation_update",
            "strict": true,
            "parameters": {"oneOf": [
                {"type": "object", "properties": {"name": {"type": "string"}}},
                {"type": "null"}
            ]}
        }]
    });

    assert!(sanitize_xai_responses_request(&mut body));
    assert_eq!(body["tools"][0]["parameters"]["type"], "object");
    assert!(body["tools"][0]["parameters"].get("oneOf").is_none());
    assert_eq!(body["tools"][0]["strict"], false);
}

#[test]
fn nested_function_parameters_are_rewritten_in_place() {
    let mut body = json!({"tools": [{
        "type": "function",
        "function": {"name": "run", "parameters": null}
    }]});
    assert!(sanitize_xai_responses_request(&mut body));
    assert!(body["tools"][0].get("parameters").is_none());
    assert_eq!(body["tools"][0]["function"]["parameters"]["type"], "object");
    assert!(!sanitize_xai_responses_request(&mut body));
}

#[test]
fn model_alias_is_resolved_before_model_specific_fields() {
    let mut body = json!({"model": "gpt-5.6-sol", "stop": ["end"], "presence_penalty": 0.5});
    apply_xai_native_responses_request_compat(&mut body, "fixture", Some("grok-4.5"), &json!({}));
    assert_eq!(body["model"], "grok-4.5");
    assert!(body.get("stop").is_none());
    assert!(body.get("presence_penalty").is_none());
    let once = body.clone();
    apply_xai_native_responses_request_compat(&mut body, "fixture", Some("grok-4.5"), &json!({}));
    assert_eq!(body, once);
}

#[test]
fn whole_float_integer_bounds_do_not_saturate() {
    let input = "[18446744073709551616.0,18446744073709549568.0,-9223372036854775808.0,-9223372036854777856.0,1.25]";
    let rewritten = rewrite_whole_float_arguments_json(input).unwrap().unwrap();
    assert_eq!(rewritten, "[18446744073709551616.0,18446744073709549568,-9223372036854775808,-9223372036854777856.0,1.25]");
    assert!(rewrite_whole_float_arguments_json(&rewritten)
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn native_sse_handles_split_utf8_crlf_and_trailing_done() {
    let delta = concat!(
            "event: response.function_call_arguments.delta\r\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"delta\":\"{\\\"count\\\":2.0\"}\r\n\r\n"
        );
    let item = json!({"type": "response.output_item.done", "item": {
        "type": "function_call", "name": "mcp__files____read", "call_id": "call-1",
        "arguments": "{\"count\":2.0,\"label\":\"说明\"}"
    }});
    let wire =
        format!("{delta}event: response.output_item.done\r\ndata: {item}\r\n\r\ndata: [DONE]");
    let chunks: Vec<_> = wire
        .bytes()
        .map(|byte| Ok::<_, std::io::Error>(Bytes::from(vec![byte])))
        .collect();
    let map = HashMap::from([(
        "mcp__files____read".into(),
        NamespacedName {
            namespace: "mcp__files__".into(),
            name: "read".into(),
        },
    )]);
    let output = create_xai_native_responses_sse_stream(futures::stream::iter(chunks), map);
    futures::pin_mut!(output);
    let mut collected = String::new();
    while let Some(chunk) = output.next().await {
        collected.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
    }
    assert!(collected.contains(r#""delta":"{\"count\":2.0""#));
    assert!(collected.contains("说明"));
    let events: Vec<Value> = collected
        .lines()
        .filter_map(|line| strip_sse_field(line, "data"))
        .filter_map(|data| serde_json::from_str(data).ok())
        .collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["item"]["name"], "read");
    assert_eq!(events[1]["item"]["namespace"], "mcp__files__");
    let arguments: Value =
        serde_json::from_str(events[1]["item"]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(arguments["count"].as_u64(), Some(2));
    assert_eq!(arguments["label"], "说明");
    assert!(collected.ends_with("data: [DONE]\n\n"));
}

#[tokio::test]
async fn native_sse_preserves_malformed_event_and_upstream_failure() {
    let wire = "event: response.output_item.done\ndata: not-json\n\n";
    let chunks = vec![
        Ok(Bytes::from_static(wire.as_bytes())),
        Err(std::io::Error::other("fixture transport failure")),
    ];
    let output =
        create_xai_native_responses_sse_stream(futures::stream::iter(chunks), HashMap::new());
    futures::pin_mut!(output);
    assert_eq!(
        output.next().await.unwrap().unwrap(),
        Bytes::from_static(wire.as_bytes())
    );
    assert_eq!(
        output.next().await.unwrap().unwrap_err().to_string(),
        "fixture transport failure"
    );
    assert!(output.next().await.is_none());
}
