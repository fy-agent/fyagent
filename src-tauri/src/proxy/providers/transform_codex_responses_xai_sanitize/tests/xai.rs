#![cfg(test)]
use super::*;

#[test]
fn strips_external_web_access_recursively() {
    let mut body = json!({
        "model": "grok-4.5",
        "external_web_access": true,
        "tools": [
            {"type": "function", "name": "f", "external_web_access": true,
             "parameters": {"type": "object", "q": {"external_web_access": true}}}
        ],
        "metadata": {"external_web_access": false}
    });
    assert!(sanitize_xai_responses_request(&mut body));
    let s = body.to_string();
    assert!(!s.contains("external_web_access"), "left over: {s}");
}

#[test]
fn strips_top_level_unsupported_fields() {
    let mut body = json!({
        "model": "grok-4.5",
        "prompt_cache_retention": "24h",
        "safety_identifier": "abc"
    });
    assert!(sanitize_xai_responses_request(&mut body));
    assert!(body.get("prompt_cache_retention").is_none());
    assert!(body.get("safety_identifier").is_none());
}

#[test]
fn strips_grok_45_only_sampling_fields() {
    let mut body = json!({
        "model": "grok-4.5",
        "presence_penalty": 0.1,
        "frequency_penalty": 0.2,
        "stop": ["x"]
    });
    assert!(sanitize_xai_responses_request(&mut body));
    assert!(body.get("presence_penalty").is_none());
    assert!(body.get("frequency_penalty").is_none());
    assert!(body.get("stop").is_none());
}

#[test]
fn keeps_sampling_fields_for_non_grok_45() {
    let mut body = json!({
        "model": "grok-4-fast",
        "presence_penalty": 0.1,
        "stop": ["x"]
    });
    // No unsupported fields present, so no change and knobs preserved.
    assert!(!sanitize_xai_responses_request(&mut body));
    assert_eq!(body.get("presence_penalty"), Some(&json!(0.1)));
    assert_eq!(body.get("stop"), Some(&json!(["x"])));
}

#[test]
fn matches_grok_45_with_provider_prefix() {
    let mut body = json!({"model": "xai/grok-4.5", "stop": ["x"]});
    assert!(sanitize_xai_responses_request(&mut body));
    assert!(body.get("stop").is_none());
}

#[test]
fn promotes_additional_tools_dedup() {
    let mut body = json!({
        "model": "grok-4.5",
        "tools": [{"type": "function", "name": "kept"}],
        "input": [
            {"type": "message", "role": "user", "content": "hi"},
            {"type": "additional_tools", "tools": [
                {"type": "function", "name": "kept"},
                {"type": "function", "name": "extra"}
            ]}
        ]
    });
    assert!(sanitize_xai_responses_request(&mut body));
    // carrier removed from input
    let input = body.get("input").unwrap().as_array().unwrap();
    assert_eq!(input.len(), 1);
    assert!(input.iter().all(|i| !is_additional_tools_item(i)));
    // extra promoted, kept not duplicated
    let tools = body.get("tools").unwrap().as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|t| t.get("name").and_then(Value::as_str).unwrap())
        .collect();
    assert_eq!(names, vec!["kept", "extra"]);
}

#[test]
fn strips_null_reasoning_content() {
    let mut body = json!({
        "model": "grok-4.5",
        "input": [
            {"type": "reasoning", "content": null, "id": "r1"},
            {"type": "reasoning", "content": [{"text": "keep"}], "id": "r2"}
        ]
    });
    assert!(sanitize_xai_responses_request(&mut body));
    let input = body.get("input").unwrap().as_array().unwrap();
    assert!(input[0].get("content").is_none());
    assert!(input[1].get("content").is_some());
}

#[test]
fn filters_unsupported_tool_types() {
    let mut body = json!({
        "model": "grok-4.5",
        "tools": [
            {"type": "function", "name": "f"},
            {"type": "tool_search"},
            {"type": "custom", "name": "c"},
            {"type": "mcp", "server_label": "s"}
        ]
    });
    assert!(sanitize_xai_responses_request(&mut body));
    let types: Vec<&str> = body
        .get("tools")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.get("type").and_then(Value::as_str).unwrap())
        .collect();
    assert_eq!(types, vec!["function", "mcp"]);
}

#[test]
fn drops_dangling_function_tool_choice() {
    let mut body = json!({
        "model": "grok-4.5",
        "tools": [{"type": "tool_search"}],
        "tool_choice": {"type": "function", "name": "gone"}
    });
    assert!(sanitize_xai_responses_request(&mut body));
    // tool_search filtered → no tools → tool_choice dropped
    assert!(body.get("tools").is_none());
    assert!(body.get("tool_choice").is_none());
}

#[test]
fn keeps_valid_function_tool_choice() {
    let mut body = json!({
        "model": "grok-4.5",
        "tools": [{"type": "function", "name": "run"}],
        "tool_choice": {"type": "function", "name": "run"}
    });
    assert!(!sanitize_xai_responses_request(&mut body));
    assert_eq!(
        body.get("tool_choice").unwrap(),
        &json!({"type": "function", "name": "run"})
    );
}

#[test]
fn keeps_string_tool_choice() {
    let mut body = json!({
        "model": "grok-4.5",
        "tools": [{"type": "function", "name": "run"}],
        "tool_choice": "auto"
    });
    assert!(!sanitize_xai_responses_request(&mut body));
    assert_eq!(body.get("tool_choice").unwrap(), &json!("auto"));
}

#[test]
fn noop_on_clean_request() {
    let mut body = json!({
        "model": "grok-4.5",
        "input": [{"type": "message", "role": "user", "content": "hi"}],
        "tools": [{"type": "function", "name": "f"}]
    });
    assert!(!sanitize_xai_responses_request(&mut body));
}

#[test]
fn idempotent_second_pass() {
    let mut body = json!({
        "model": "grok-4.5",
        "external_web_access": true,
        "prompt_cache_retention": "24h",
        "tools": [{"type": "function", "name": "f"}, {"type": "tool_search"}]
    });
    assert!(sanitize_xai_responses_request(&mut body));
    // second pass finds nothing left to change
    assert!(!sanitize_xai_responses_request(&mut body));
}

#[test]
fn simplifies_flattened_automation_update_one_of_null_root() {
    let mut body = json!({
        "model": "grok-4.6",
        "tools": [{
            "type": "function",
            "name": "mcp__codex_app__automation_update",
            "strict": true,
            "parameters": {
                "oneOf": [
                    {
                        "type": "object",
                        "properties": {"action": {"type": "string"}},
                        "required": ["action"]
                    },
                    {"type": "null"}
                ]
            }
        }]
    });

    assert!(sanitize_xai_responses_request(&mut body));

    let tool = &body["tools"][0];
    assert_eq!(tool["strict"], json!(false));
    assert_eq!(
        tool["parameters"],
        json!({"type": "object", "properties": {}, "additionalProperties": true})
    );
}

#[test]
fn simplifies_null_tool_parameters_without_touching_valid_tools() {
    let mut body = json!({
        "model": "grok-4.6",
        "tools": [
            {
                "type": "function",
                "name": "codex_app__automation_update",
                "parameters": null
            },
            {
                "type": "function",
                "name": "echo_tool",
                "parameters": {
                    "type": "object",
                    "properties": {"message": {"type": "string"}}
                }
            }
        ]
    });

    assert!(sanitize_xai_responses_request(&mut body));

    assert_eq!(
        body["tools"][0]["parameters"],
        json!({"type": "object", "properties": {}, "additionalProperties": true})
    );
    assert_eq!(
        body["tools"][1]["parameters"],
        json!({
            "type": "object",
            "properties": {"message": {"type": "string"}}
        })
    );
}

#[test]
fn union_flatten_intersects_required_across_object_branches() {
    let mut body = json!({
        "model": "grok-4.6",
        "tools": [{
            "type": "function",
            "name": "mcp__custom__multi_shape",
            "parameters": {
                "oneOf": [
                    {
                        "type": "object",
                        "properties": {"a": {"type": "string"}, "shared": {"type": "string"}},
                        "required": ["a", "shared"]
                    },
                    {
                        "type": "object",
                        "properties": {"b": {"type": "string"}, "shared": {"type": "string"}},
                        "required": ["b", "shared"]
                    },
                    {"type": "null"}
                ]
            }
        }]
    });

    assert!(sanitize_xai_responses_request(&mut body));
    let params = &body["tools"][0]["parameters"];
    assert_eq!(params["type"], "object");
    // Properties keep the union of both branches…
    assert!(params["properties"].get("a").is_some());
    assert!(params["properties"].get("b").is_some());
    // …but only a field required by every branch stays required.
    assert_eq!(params["required"], json!(["shared"]));
}

#[test]
fn union_flatten_drops_required_when_a_branch_has_none() {
    let mut body = json!({
        "model": "grok-4.6",
        "tools": [{
            "type": "function",
            "name": "mcp__custom__optional_shape",
            "parameters": {
                "anyOf": [
                    {
                        "type": "object",
                        "properties": {"a": {"type": "string"}},
                        "required": ["a"]
                    },
                    {"type": "object", "properties": {"b": {"type": "string"}}},
                    {"type": "null"}
                ]
            }
        }]
    });

    assert!(sanitize_xai_responses_request(&mut body));
    let params = &body["tools"][0]["parameters"];
    assert_eq!(params["type"], "object");
    assert!(params.get("required").is_none());
}

#[test]
fn automation_update_schema_normalization_is_idempotent() {
    let mut body = json!({
        "model": "grok-4.6",
        "tools": [{
            "type": "function",
            "name": "mcp__codex_app__automation_update",
            "parameters": {
                "oneOf": [
                    {"type": "object", "properties": {"action": {"type": "string"}}},
                    {"type": "null"}
                ]
            }
        }]
    });

    assert!(sanitize_xai_responses_request(&mut body));
    assert!(!sanitize_xai_responses_request(&mut body));
}

#[test]
fn whole_floats_92116_and_120000_become_integers() {
    let rewritten = rewrite_whole_float_arguments_json(
        r#"{"session_id":92116.0,"yield_time_ms":120000.0,"wait":1.5}"#,
    )
    .unwrap()
    .unwrap();
    let value: Value = serde_json::from_str(&rewritten).unwrap();
    assert_eq!(value["session_id"].as_i64(), Some(92116));
    assert_eq!(value["yield_time_ms"].as_u64(), Some(120000));
    assert_eq!(value["wait"].as_f64(), Some(1.5));
    assert!(value["wait"].as_i64().is_none());

    let encoded = serde_json::to_string(&value).unwrap();
    assert!(encoded.contains(r#""session_id":92116"#));
    assert!(encoded.contains(r#""yield_time_ms":120000"#));
    assert!(!encoded.contains("92116.0"));
    assert!(!encoded.contains("120000.0"));
    assert!(encoded.contains("1.5"));
}

#[test]
fn xai_integer_precision_preserves_original_decimal_values() {
    let cases = [
        (r#"{"id":9007199254740993.0}"#, r#"{"id":9007199254740993}"#),
        (
            r#"{"value":1.0000000000000001}"#,
            r#"{"value":1.0000000000000001}"#,
        ),
        (
            r#"{"id":-9223372036854775809.0}"#,
            r#"{"id":-9223372036854775809.0}"#,
        ),
        (
            r#"{"id":18446744073709551615.0,"count":1.0}"#,
            r#"{"id":18446744073709551615,"count":1}"#,
        ),
        (r#"{"id":92116.0}"#, r#"{"id":92116}"#),
        (
            r#"{"value":1.0000000000000001,"count":1.0}"#,
            r#"{"value":1.0000000000000001,"count":1}"#,
        ),
        (
            r#"{"id":-9223372036854775809.0,"count":1.0}"#,
            r#"{"id":-9223372036854775809.0,"count":1}"#,
        ),
        (
            r#"{"id":18446744073709551616.0,"count":1.0}"#,
            r#"{"id":18446744073709551616.0,"count":1}"#,
        ),
    ];
    let actual: Vec<_> = cases
        .iter()
        .map(|(input, _)| {
            rewrite_whole_float_arguments_json(input)
                .unwrap()
                .unwrap_or_else(|| input.to_string())
        })
        .collect();
    let expected: Vec<_> = cases.iter().map(|(_, expected)| *expected).collect();
    assert_eq!(actual, expected);
}

#[test]
fn xai_integer_precision_handles_decimal_exponents_and_limits_exactly() {
    for (token, expected) in [
        ("9007199254740993e0", Some("9007199254740993")),
        ("90071992547409930e-1", Some("9007199254740993")),
        ("184467440737095516150e-1", Some("18446744073709551615")),
        ("-92233720368547758080e-1", Some("-9223372036854775808")),
        ("1.0000000000000001e16", Some("10000000000000001")),
        ("1.0000000000000001e15", None),
        ("0.0001e4", Some("1")),
        ("0.0001e3", None),
        ("0.1000e1", Some("1")),
        ("1e+0", Some("1")),
        ("1e-1", None),
        ("0.0", Some("0")),
        ("-0.0", Some("0")),
        ("-9223372036854775809e0", None),
        ("18446744073709551616e0", None),
        ("1e9223372036854775807", None),
        ("1.0e-9223372036854775808", None),
        ("1e999999999999999999999999", None),
        ("9007199254740993", None),
    ] {
        assert_eq!(exact_decimal_integer(token).as_deref(), expected, "{token}");
    }
}

#[test]
fn xai_integer_precision_preserves_strings_whitespace_and_non_target_tokens() {
    let input = r#" { "count": 1.0, "nested": [1.0000000000000001, 2.0], "text": "说明 \"1.0\" \\ 9007199254740993.0", "id":18446744073709551616 } "#;
    let expected = r#" { "count": 1, "nested": [1.0000000000000001, 2], "text": "说明 \"1.0\" \\ 9007199254740993.0", "id":18446744073709551616 } "#;
    let rewritten = rewrite_whole_float_arguments_json(input).unwrap().unwrap();
    assert_eq!(rewritten, expected);
    assert!(rewrite_whole_float_arguments_json(&rewritten)
        .unwrap()
        .is_none());
}

#[test]
fn xai_integer_precision_preserves_extreme_exponents_in_mixed_arguments() {
    let input =
        r#"{"huge":1e999999999999999999999999,"tiny":1e-999999999999999999999999,"count":1.0}"#;
    assert_eq!(
        rewrite_whole_float_arguments_json(input).unwrap().unwrap(),
        r#"{"huge":1e999999999999999999999999,"tiny":1e-999999999999999999999999,"count":1}"#
    );
}

#[test]
fn xai_integer_precision_passes_invalid_number_tokens_through() {
    for invalid in ["01", "1.", "1e+", "+1", "NaN", "--1"] {
        let arguments = format!("{{\"count\":1.0,\"invalid\":{invalid}}}");
        let mut event = json!({
            "type": "response.function_call_arguments.done",
            "arguments": arguments
        });
        assert!(!normalize_xai_function_call_integer_arguments(&mut event));
        assert_eq!(event["arguments"], arguments);
    }
}

#[test]
fn xai_integer_precision_leaves_parsed_non_string_arguments_unchanged() {
    let mut event = json!({
        "type": "response.function_call_arguments.done",
        "arguments": {"id": 9007199254740993.0, "count": 1.0}
    });
    let original = event.clone();
    assert!(!normalize_xai_function_call_integer_arguments(&mut event));
    assert_eq!(event, original);
}

#[test]
fn xai_integer_precision_sse_done_preserves_non_target_number_tokens() {
    let event = json!({
        "type": "response.function_call_arguments.done",
        "arguments": r#"{"id":9007199254740993.0,"fraction":1.0000000000000001,"outside":-9223372036854775809.0,"count":1.0}"#
    });
    let block = format!("event: response.function_call_arguments.done\ndata: {event}");
    let output = rewrite_xai_native_sse_block(&block, &HashMap::new());
    let output = std::str::from_utf8(&output).unwrap();
    let data = output
        .lines()
        .find_map(|line| strip_sse_field(line, "data"))
        .unwrap();
    let rewritten: Value = serde_json::from_str(data).unwrap();
    assert_eq!(
        rewritten["arguments"],
        r#"{"id":9007199254740993,"fraction":1.0000000000000001,"outside":-9223372036854775809.0,"count":1}"#
    );
}

#[test]
fn function_call_arguments_done_rewrites_whole_floats_recursively() {
    let mut event = json!({
        "type": "response.function_call_arguments.done",
        "item_id": "fc_exec",
        "arguments": r#"{"session_id":92116.0,"yield_time_ms":120000.0,"nested":{"n":92116.0},"arr":[120000.0,1.5]}"#
    });

    assert!(normalize_xai_function_call_integer_arguments(&mut event));
    let arguments: Value = serde_json::from_str(event["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(arguments["session_id"].as_i64(), Some(92116));
    assert_eq!(arguments["yield_time_ms"].as_u64(), Some(120000));
    assert_eq!(arguments["nested"]["n"].as_i64(), Some(92116));
    assert_eq!(arguments["arr"][0].as_u64(), Some(120000));
    assert_eq!(arguments["arr"][1].as_f64(), Some(1.5));
    assert!(arguments["arr"][1].as_i64().is_none());
}

#[test]
fn completed_function_call_item_rewrites_whole_float_arguments() {
    let mut body = json!({
        "output": [{
            "type": "function_call",
            "name": "write_stdin",
            "arguments": r#"{"session_id":92116.0,"yield_time_ms":120000.0}"#
        }]
    });

    assert!(normalize_xai_function_call_integer_arguments(&mut body));
    let arguments: Value =
        serde_json::from_str(body["output"][0]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(arguments["session_id"].as_i64(), Some(92116));
    assert_eq!(arguments["yield_time_ms"].as_u64(), Some(120000));
}

#[test]
fn function_call_argument_deltas_are_not_rewritten() {
    let mut event = json!({
        "type": "response.function_call_arguments.delta",
        "delta": r#"{"session_id":92116.0"#,
        "item": {
            "type": "function_call",
            "arguments": r#"{"session_id":92116.0}"#
        }
    });
    let original = event.clone();
    assert!(!normalize_xai_function_call_integer_arguments(&mut event));
    assert_eq!(event, original);
}

#[test]
fn invalid_function_call_arguments_pass_through() {
    let mut event = json!({
        "type": "response.function_call_arguments.done",
        "arguments": r#"{"session_id":92116.0"#
    });
    assert!(!normalize_xai_function_call_integer_arguments(&mut event));
    assert_eq!(event["arguments"], r#"{"session_id":92116.0"#);
}

#[test]
fn sse_done_event_rewrites_whole_floats_but_delta_bytes_stay_intact() {
    let done = concat!(
        "event: response.function_call_arguments.done\n",
        r#"data: {"type":"response.function_call_arguments.done","arguments":"{\"session_id\":92116.0,\"yield_time_ms\":120000.0}"}"#,
    );
    let rewritten = rewrite_xai_native_sse_block(done, &HashMap::new());
    let rewritten = String::from_utf8(rewritten.to_vec()).unwrap();
    let data = rewritten
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap();
    let event: Value = serde_json::from_str(data).unwrap();
    let arguments: Value = serde_json::from_str(event["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(arguments["session_id"].as_i64(), Some(92116));
    assert_eq!(arguments["yield_time_ms"].as_u64(), Some(120000));
    assert!(!rewritten.contains("92116.0"));
    assert!(!rewritten.contains("120000.0"));

    let delta = concat!(
        "event: response.function_call_arguments.delta\n",
        r#"data: {"type":"response.function_call_arguments.delta","delta":"{\"session_id\":92116.0"}"#,
    );
    let passed = rewrite_xai_native_sse_block(delta, &HashMap::new());
    assert_eq!(
        String::from_utf8(passed.to_vec()).unwrap(),
        format!("{delta}\n\n")
    );
}

#[test]
fn xai_sse_metadata_preserves_non_data_lines_for_integer_rewrites() {
    let original = json!({
        "type": "response.function_call_arguments.done",
        "arguments": "{\"count\":2.0}"
    });
    let rewritten = json!({
        "type": "response.function_call_arguments.done",
        "arguments": "{\"count\":2}"
    });
    for newline in ["\n", "\r\n"] {
        let prefix = [
            "id: cursor-42",
            "retry: 5000",
            ": vendor-comment",
            "event:  response.function_call_arguments.done",
            "x-vendor: retained",
        ]
        .join(newline);
        let block = format!("{prefix}{newline}data: {original}{newline}: after-data");
        let output = rewrite_xai_native_sse_block(&block, &HashMap::new());
        assert_eq!(
            std::str::from_utf8(&output).unwrap(),
            format!("{prefix}{newline}data: {rewritten}{newline}: after-data{newline}{newline}")
        );
    }
}

#[test]
fn xai_sse_metadata_preserves_interleaved_fields_with_multiple_data_lines() {
    let block = concat!(
        "event: response.function_call_arguments.done\r\n",
        "data: {\"type\":\"response.function_call_arguments.done\",\r\n",
        "id: cursor-43\r\n",
        ": between-data\r\n",
        "retry: 4500\r\n",
        r#"data: "arguments":"{\"count\":2.0}"}"#,
        "\r\n",
        "x-vendor: retained"
    );
    let rewritten = json!({
        "type": "response.function_call_arguments.done",
        "arguments": "{\"count\":2}"
    });
    let output = rewrite_xai_native_sse_block(block, &HashMap::new());
    assert_eq!(
            std::str::from_utf8(&output).unwrap(),
            format!(
                "event: response.function_call_arguments.done\r\ndata: {rewritten}\r\nid: cursor-43\r\n: between-data\r\nretry: 4500\r\nx-vendor: retained\r\n\r\n"
            )
        );
}

#[test]
fn xai_sse_metadata_preserves_fields_for_namespace_only_rewrites() {
    let original = json!({"type": "response.output_item.done", "item": {
        "type": "function_call", "name": "mcp__files____read", "arguments": "{}"
    }});
    let rewritten = json!({"type": "response.output_item.done", "item": {
        "type": "function_call", "name": "read", "arguments": "{}", "namespace": "mcp__files__"
    }});
    let map = HashMap::from([(
        "mcp__files____read".into(),
        NamespacedName {
            namespace: "mcp__files__".into(),
            name: "read".into(),
        },
    )]);
    let block = format!("id: namespace-cursor\nretry: 3000\n: namespace-comment\ndata: {original}");
    let output = rewrite_xai_native_sse_block(&block, &map);
    assert_eq!(
        std::str::from_utf8(&output).unwrap(),
        format!("id: namespace-cursor\nretry: 3000\n: namespace-comment\ndata: {rewritten}\n\n")
    );
}

#[test]
fn xai_sse_metadata_preserves_unchanged_frames() {
    for data in [
        r#"{"type":"response.function_call_arguments.delta","delta":"{\"count\":2.0"}"#,
        r#"{"type":"response.function_call_arguments.done","arguments":"{\"count\":2}"}"#,
        "not-json",
        "[DONE]",
    ] {
        let block = format!("id: unchanged-cursor\nretry: 1500\n: untouched-comment\ndata: {data}");
        let output = rewrite_xai_native_sse_block(&block, &HashMap::new());
        assert_eq!(
            std::str::from_utf8(&output).unwrap(),
            format!("{block}\n\n")
        );
    }
}

#[tokio::test]
async fn xai_sse_metadata_preserves_complete_trailing_frames() {
    let original = json!({
        "type": "response.function_call_arguments.done",
        "arguments": "{\"count\":2.0,\"label\":\"说明\"}"
    });
    let rewritten = json!({
        "type": "response.function_call_arguments.done",
        "arguments": "{\"count\":2,\"label\":\"说明\"}"
    });
    for (newline, tail_ending) in [("\n", ""), ("\r\n", "\r\n")] {
        let prefix = format!("id: tail-cursor{newline}: tail-comment{newline}retry: 2500{newline}");
        let wire = format!(": keepalive\n\n{prefix}data: {original}{tail_ending}");
        let chunks: Vec<_> = wire
            .bytes()
            .map(|byte| Ok::<_, std::io::Error>(Bytes::from(vec![byte])))
            .collect();
        let output =
            create_xai_native_responses_sse_stream(futures::stream::iter(chunks), HashMap::new());
        futures::pin_mut!(output);
        assert_eq!(
            output.next().await.unwrap().unwrap(),
            Bytes::from_static(b": keepalive\n\n")
        );
        let tail = output.next().await.unwrap().unwrap();
        assert_eq!(
            std::str::from_utf8(&tail).unwrap(),
            format!("{prefix}data: {rewritten}{newline}{newline}")
        );
        assert!(output.next().await.is_none());
    }
}

#[test]
fn rewrites_agent_message_new_task_with_encrypted_content_part() {
    let mut body = json!({
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "review"}]},
            {
                "type": "agent_message",
                "id": "amsg_child",
                "author": "/root",
                "recipient": "/root/code_review",
                "content": [
                    {"type": "input_text", "text": "Message Type: NEW_TASK\nPayload:\n"},
                    {"type": "encrypted_content", "encrypted_content": "You are a Senior Code Reviewer."}
                ]
            }
        ]
    });

    assert!(!sanitize_xai_responses_request(&mut body));
    assert!(rewrite_xai_agent_message_input_items(&mut body));
    assert_eq!(body["input"][0]["type"], "message");
    let item = &body["input"][1];
    assert_eq!(item["type"], "message");
    assert_eq!(item["role"], "user");
    assert_eq!(item["id"], "amsg_child");
    assert_eq!(item["content"][0]["type"], "input_text");
    assert_eq!(
        item["content"][0]["text"],
        "Message Type: NEW_TASK\nPayload:\n"
    );
    assert_eq!(
        item["content"][1]["text"],
        "You are a Senior Code Reviewer."
    );
    assert!(item.get("author").is_none());
    assert!(!rewrite_xai_agent_message_input_items(&mut body));
}

#[test]
fn rewrites_agent_message_final_answer_without_dropping_neighbors() {
    let mut body = json!({
        "input": [
            {
                "type": "function_call",
                "name": "wait_agent",
                "arguments": "{\"timeout_ms\":180000}"
            },
            {
                "type": "agent_message",
                "id": "amsg_parent",
                "author": "/root/code_review",
                "recipient": "/root",
                "content": [{
                    "type": "input_text",
                    "text": "Message Type: FINAL_ANSWER\nPayload:\nAgent errored: unexpected status 422"
                }]
            }
        ]
    });

    assert!(rewrite_xai_agent_message_input_items(&mut body));
    assert_eq!(body["input"][0]["type"], "function_call");
    assert_eq!(body["input"][0]["name"], "wait_agent");
    assert_eq!(body["input"][1]["type"], "message");
    assert_eq!(body["input"][1]["role"], "user");
    assert!(body["input"][1]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("FINAL_ANSWER"));
}
