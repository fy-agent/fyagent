#![cfg(test)]
use super::*;

#[test]
fn test_custom_function_named_web_search_remains_a_function() {
    let input = json!({
        "model": "gpt-5",
        "messages": [{"role": "user", "content": "Call my tool"}],
        "tools": [{
            "name": "web_search",
            "description": "A user-defined function",
            "input_schema": {"type": "object"}
        }],
        "tool_choice": {"type": "tool", "name": "web_search"}
    });

    let result = anthropic_to_responses(input, None, true, false).unwrap();
    assert_eq!(result["tools"][0]["type"], "function");
    assert_eq!(result["tools"][0]["name"], "web_search");
    assert_eq!(
        result["tool_choice"],
        json!({"type": "function", "name": "web_search"})
    );
}

#[test]
fn test_hosted_web_search_blocked_domains_fails_closed() {
    let input = json!({
        "model": "gpt-5",
        "messages": [{"role": "user", "content": "Search"}],
        "tools": [{
            "type": "web_search_20250305",
            "name": "web_search",
            "blocked_domains": ["example.com"]
        }]
    });

    let error = anthropic_to_responses(input, None, true, false).unwrap_err();
    assert!(error.to_string().contains("blocked_domains"));
}

#[test]
fn test_dynamic_filtering_web_search_requires_explicit_direct_caller() {
    for tool_type in ["web_search_20260209", "web_search_20260318"] {
        let input = json!({
            "model": "gpt-5.6",
            "messages": [{"role": "user", "content": "Search"}],
            "tools": [{"type": tool_type, "name": "web_search"}]
        });

        let error = anthropic_to_responses(input, None, true, false).unwrap_err();
        assert!(error.to_string().contains("defaults to code execution"));
        assert!(error.to_string().contains("[\"direct\"]"));
    }
}

#[test]
fn test_non_direct_web_search_callers_fail_closed() {
    for allowed_callers in [
        json!(["code_execution_20260120"]),
        json!(["direct", "code_execution_20260120"]),
        json!("direct"),
    ] {
        let input = json!({
            "model": "gpt-5.6",
            "messages": [{"role": "user", "content": "Search"}],
            "tools": [{
                "type": "web_search_20250305",
                "name": "web_search",
                "allowed_callers": allowed_callers
            }]
        });

        let error = anthropic_to_responses(input, None, true, false).unwrap_err();
        assert!(error.to_string().contains("allowed_callers"));
        assert!(error.to_string().contains("exactly"));
    }
}

#[test]
fn test_web_search_response_inclusion_fails_closed() {
    for response_inclusion in ["full", "excluded"] {
        let input = json!({
            "model": "gpt-5.6",
            "messages": [{"role": "user", "content": "Search"}],
            "tools": [{
                "type": "web_search_20260318",
                "name": "web_search",
                "allowed_callers": ["direct"],
                "response_inclusion": response_inclusion
            }]
        });

        let error = anthropic_to_responses(input, None, true, false).unwrap_err();
        assert!(error.to_string().contains("response_inclusion"));
    }
}

#[test]
fn test_unknown_web_search_version_is_recognized_but_fails_closed() {
    let input = json!({
        "model": "gpt-5.6",
        "messages": [{"role": "user", "content": "Search"}],
        "tools": [{
            "type": "web_search_20991231",
            "name": "web_search_future",
            "allowed_callers": ["direct"]
        }]
    });

    assert_eq!(
        anthropic_web_search_tool_name(&input),
        Some("web_search_future")
    );
    let error = anthropic_to_responses(input, None, true, false).unwrap_err();
    assert!(error.to_string().contains("version 'web_search_20991231'"));
    assert!(error.to_string().contains("not supported"));
}

#[test]
fn test_anthropic_to_responses_defaults_missing_tool_schema_type() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Weather?"}],
        "tools": [{
            "name": "get_weather",
            "description": "Get weather info",
            "input_schema": {"properties": {"location": {"type": "string"}}}
        }]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let parameters = &result["tools"][0]["parameters"];
    assert_eq!(parameters["type"], json!("object"));
    assert_eq!(
        parameters["properties"]["location"]["type"],
        json!("string")
    );
}

#[test]
fn test_anthropic_to_responses_defaults_empty_tool_schema() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Do work"}],
        "tools": [{"name": "do_work", "input_schema": {}}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let parameters = &result["tools"][0]["parameters"];
    assert_eq!(parameters, &json!({"type": "object", "properties": {}}));
}

#[test]
fn test_anthropic_to_responses_tool_choice_any_to_required() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Weather?"}],
        "tool_choice": {"type": "any"}
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["tool_choice"], "required");
}

#[test]
fn test_anthropic_to_responses_tool_choice_tool_to_function() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Weather?"}],
        "tool_choice": {"type": "tool", "name": "get_weather"}
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["tool_choice"]["type"], "function");
    assert_eq!(result["tool_choice"]["name"], "get_weather");
}

#[test]
fn test_anthropic_to_responses_tool_use_lifting() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{
            "role": "assistant",
            "content": [
                {"type": "text", "text": "Let me check"},
                {"type": "tool_use", "id": "call_123", "name": "get_weather", "input": {"location": "Tokyo"}}
            ]
        }]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let input_arr = result["input"].as_array().unwrap();

    // Should produce: assistant message (text) + function_call item
    assert_eq!(input_arr.len(), 2);

    // First: assistant message with output_text
    assert_eq!(input_arr[0]["role"], "assistant");
    assert_eq!(input_arr[0]["content"][0]["type"], "output_text");
    assert_eq!(input_arr[0]["content"][0]["text"], "Let me check");

    // Second: function_call item (lifted from message)
    assert_eq!(input_arr[1]["type"], "function_call");
    assert_eq!(input_arr[1]["call_id"], "call_123");
    assert_eq!(input_arr[1]["name"], "get_weather");
}

#[test]
fn test_anthropic_to_responses_tool_result_lifting() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{
            "role": "user",
            "content": [
                {"type": "tool_result", "tool_use_id": "call_123", "content": "Sunny, 25°C"}
            ]
        }]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let input_arr = result["input"].as_array().unwrap();

    // Should produce: function_call_output item (lifted)
    assert_eq!(input_arr.len(), 1);
    assert_eq!(input_arr[0]["type"], "function_call_output");
    assert_eq!(input_arr[0]["call_id"], "call_123");
    assert_eq!(input_arr[0]["output"], "Sunny, 25°C");
}

#[test]
fn test_anthropic_to_responses_tool_result_preserves_blocks_and_error() {
    let input = json!({
        "model":"gpt-5",
        "messages":[{"role":"user","content":[{
            "type":"tool_result",
            "tool_use_id":"call_1",
            "is_error":true,
            "content":[
                {"type":"text","text":"command failed"},
                {"type":"image","source":{"type":"url","url":"https://example.com/error.png"}},
                {"type":"document","title":"trace.pdf","source":{"type":"base64","media_type":"application/pdf","data":"JVBERi0="}}
            ]
        }]}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let output = result["input"][0]["output"].as_array().unwrap();
    assert_eq!(output[0]["text"], TOOL_RESULT_ERROR_MARKER);
    assert_eq!(
        output[1],
        json!({"type":"input_text","text":"command failed"})
    );
    assert_eq!(output[2]["image_url"], "https://example.com/error.png");
    assert_eq!(output[3]["type"], "input_file");
    assert_eq!(output[3]["filename"], "trace.pdf");
}

#[test]
fn test_anthropic_to_responses_converts_mcp_tool_image() {
    let input = json!({
        "model":"gpt-5",
        "messages":[{"role":"user","content":[{
            "type":"tool_result",
            "tool_use_id":"call_1",
            "content":[{
                "type":"image",
                "mimeType":"image/webp",
                "data":"MCP_RESPONSES_IMAGE_SENTINEL"
            }]
        }]}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let output = result["input"][0]["output"].as_array().unwrap();

    assert_eq!(output[0]["type"], "input_text");
    assert!(!output[0]["text"]
        .as_str()
        .unwrap()
        .contains("MCP_RESPONSES_IMAGE_SENTINEL"));
    assert_eq!(output[1]["type"], "input_image");
    assert_eq!(
        output[1]["image_url"],
        "data:image/webp;base64,MCP_RESPONSES_IMAGE_SENTINEL"
    );
}

#[test]
fn test_anthropic_to_responses_converts_json_string_tool_image() {
    let residual_base64 = "A".repeat(20_000);
    let encoded = json!({
        "content":[
            {
                "type":"image_url",
                "image_url":{"url":"data:image/png;base64,STRING_RESPONSES_SENTINEL"}
            },
            {"type":"video","data":residual_base64}
        ]
    })
    .to_string();
    let input = json!({
        "model":"gpt-5",
        "messages":[{"role":"user","content":[{
            "type":"tool_result",
            "tool_use_id":"call_1",
            "content":encoded
        }]}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let output = result["input"][0]["output"].as_array().unwrap();
    let image = output
        .iter()
        .find(|part| part["type"] == "input_image")
        .expect("stringified image must stay a Responses image");

    assert_eq!(
        image["image_url"],
        "data:image/png;base64,STRING_RESPONSES_SENTINEL"
    );
    assert!(output
        .iter()
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .all(|text| !text.contains("STRING_RESPONSES_SENTINEL")));
    let serialized = result.to_string();
    assert!(serialized.contains("[fyagent: omitted 20000 bytes]"));
    assert!(!serialized.contains(&"A".repeat(64)));
}

#[test]
fn test_anthropic_to_responses_thinking_discarded() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{
            "role": "assistant",
            "content": [
                {"type": "thinking", "thinking": "Let me think..."},
                {"type": "text", "text": "The answer is 42"}
            ]
        }]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let input_arr = result["input"].as_array().unwrap();

    // thinking should be discarded, only text remains
    assert_eq!(input_arr.len(), 1);
    assert_eq!(input_arr[0]["content"][0]["type"], "output_text");
    assert_eq!(input_arr[0]["content"][0]["text"], "The answer is 42");
}

#[test]
fn test_anthropic_to_responses_image() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": "What is this?"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "abc123"}}
            ]
        }]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let content = result["input"][0]["content"].as_array().unwrap();

    assert_eq!(content[0]["type"], "input_text");
    assert_eq!(content[1]["type"], "input_image");
    assert_eq!(content[1]["image_url"], "data:image/png;base64,abc123");
}

#[test]
fn test_anthropic_to_responses_url_image_and_document() {
    let input = json!({
        "model":"gpt-5",
        "messages":[{"role":"user","content":[
            {"type":"image","source":{"type":"url","url":"https://example.com/a.png"}},
            {"type":"document","title":"manual.pdf","source":{"type":"url","url":"https://example.com/manual.pdf"}}
        ]}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let content = result["input"][0]["content"].as_array().unwrap();
    assert_eq!(content[0]["type"], "input_image");
    assert_eq!(content[0]["image_url"], "https://example.com/a.png");
    assert_eq!(content[1]["type"], "input_file");
    assert_eq!(content[1]["file_url"], "https://example.com/manual.pdf");
    assert_eq!(content[1]["filename"], "manual.pdf");
}

#[test]
fn test_responses_to_anthropic_simple() {
    let input = json!({
        "id": "resp_123",
        "object": "response",
        "status": "completed",
        "model": "gpt-4o",
        "output": [{
            "type": "message",
            "id": "msg_123",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "Hello!"}]
        }],
        "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}
    });

    let result = responses_to_anthropic(input).unwrap();
    assert_eq!(result["id"], "resp_123");
    assert_eq!(result["type"], "message");
    assert_eq!(result["content"][0]["type"], "text");
    assert_eq!(result["content"][0]["text"], "Hello!");
    assert_eq!(result["stop_reason"], "end_turn");
    assert_eq!(result["usage"]["input_tokens"], 10);
    assert_eq!(result["usage"]["output_tokens"], 5);
}

#[test]
fn test_responses_to_anthropic_preserves_url_citation_positions() {
    let input = json!({
        "id": "resp_citation",
        "status": "completed",
        "model": "gpt-5.6",
        "output": [{
            "type": "message",
            "id": "msg_citation",
            "role": "assistant",
            "content": [{
                "type": "output_text",
                "text": "Rust docs explain ownership.",
                "annotations": [{
                    "type": "url_citation",
                    "start_index": 0,
                    "end_index": 9,
                    "url": "https://doc.rust-lang.org/book/",
                    "title": "The Rust Book"
                }]
            }]
        }]
    });

    let result = responses_to_anthropic(input).unwrap();
    assert_eq!(
        result["content"][0]["text"],
        "[Rust docs](https://doc.rust-lang.org/book/) explain ownership."
    );
}

#[test]
fn test_responses_to_anthropic_hosted_web_search() {
    let input = json!({
        "id": "resp_search",
        "status": "completed",
        "model": "gpt-5.6",
        "output": [
            {
                "type": "web_search_call",
                "id": "ws_123",
                "status": "completed",
                "action": {
                    "type": "search",
                    "query": "Rust official documentation",
                    "sources": [{
                        "type": "url",
                        "url": "https://doc.rust-lang.org/"
                    }]
                }
            },
            {
                "type": "message",
                "id": "msg_123",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": "The Rust documentation is available online.",
                    "annotations": [
                        {
                            "type": "url_citation",
                            "url": "https://doc.rust-lang.org/",
                            "title": "The Rust Programming Language"
                        },
                        {
                            "type": "url_citation",
                            "url": "https://doc.rust-lang.org/",
                            "title": "Duplicate citation"
                        }
                    ]
                }]
            }
        ],
        "usage": {"input_tokens": 10, "output_tokens": 20}
    });

    let result =
        responses_to_anthropic_with_web_search_name(input, Some("web_search_next")).unwrap();
    assert_eq!(result["content"][0]["type"], "server_tool_use");
    assert_eq!(result["content"][0]["id"], "ws_123");
    assert_eq!(result["content"][0]["name"], "web_search_next");
    assert_eq!(
        result["content"][0]["input"]["query"],
        "Rust official documentation"
    );
    assert_eq!(result["content"][1]["type"], "web_search_tool_result");
    assert_eq!(result["content"][1]["tool_use_id"], "ws_123");
    assert_eq!(result["content"][1]["content"].as_array().unwrap().len(), 1);
    assert_eq!(
        result["content"][1]["content"][0]["url"],
        "https://doc.rust-lang.org/"
    );
    assert_eq!(
        result["content"][1]["content"][0]["title"],
        "The Rust Programming Language"
    );
    assert_eq!(result["content"][2]["type"], "text");
    assert_eq!(
            result["content"][2]["text"],
            "The Rust documentation is available online.\n\nSources: [The Rust Programming Language](https://doc.rust-lang.org/)"
        );
    assert_eq!(result["stop_reason"], "end_turn");
    assert_eq!(result["usage"]["server_tool_use"]["web_search_requests"], 1);
}

#[test]
fn test_responses_to_anthropic_preserves_failed_hosted_web_search() {
    let input = json!({
        "id": "resp_failed_search",
        "status": "completed",
        "model": "gpt-5.6",
        "output": [{
            "type": "web_search_call",
            "id": "ws_failed",
            "status": "failed",
            "action": {"type": "search", "query": "latest docs"},
            "error": {
                "code": "rate_limit_exceeded",
                "message": "Too many requests"
            }
        }],
        "usage": {"input_tokens": 4, "output_tokens": 1}
    });

    let result = responses_to_anthropic(input).unwrap();
    assert_eq!(result["content"][0]["type"], "server_tool_use");
    assert_eq!(result["content"][0]["id"], "ws_failed");
    assert_eq!(result["content"][1]["type"], "web_search_tool_result");
    assert_eq!(result["content"][1]["tool_use_id"], "ws_failed");
    assert_eq!(
        result["content"][1]["content"],
        json!({
            "type": "web_search_tool_result_error",
            "error_code": "too_many_requests"
        })
    );
}

#[test]
fn test_responses_to_anthropic_marks_unfinished_hosted_web_search_as_error() {
    let input = json!({
        "id": "resp_unfinished_search",
        "status": "incomplete",
        "incomplete_details": {"reason": "max_output_tokens"},
        "model": "gpt-5.6",
        "output": [{
            "type": "web_search_call",
            "id": "ws_unfinished",
            "status": "searching",
            "action": {"type": "search", "query": "latest docs"}
        }],
        "usage": {"input_tokens": 4, "output_tokens": 1}
    });

    let result = responses_to_anthropic(input).unwrap();
    assert_eq!(result["content"][0]["type"], "server_tool_use");
    assert_eq!(result["content"][1]["type"], "web_search_tool_result");
    assert_eq!(
        result["content"][1]["content"],
        json!({
            "type": "web_search_tool_result_error",
            "error_code": "unavailable"
        })
    );
    assert_eq!(result["stop_reason"], "max_tokens");
}

#[test]
fn test_responses_to_anthropic_enforces_hosted_web_search_max_uses() {
    let input = json!({
        "id": "resp_search_limit",
        "status": "completed",
        "model": "gpt-5.6",
        "output": [
            {
                "type": "web_search_call",
                "id": "ws_allowed",
                "status": "completed",
                "action": {
                    "type": "search",
                    "query": "allowed query",
                    "sources": [{
                        "type": "url",
                        "url": "https://example.com/allowed",
                        "title": "Allowed"
                    }]
                }
            },
            {
                "type": "web_search_call",
                "id": "ws_over_limit",
                "status": "completed",
                "action": {
                    "type": "search",
                    "query": "disallowed query",
                    "sources": [{
                        "type": "url",
                        "url": "https://example.com/disallowed",
                        "title": "Disallowed"
                    }]
                }
            },
            {
                "type": "message",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": "Answer based on the disallowed search."
                }]
            }
        ],
        "usage": {"input_tokens": 4, "output_tokens": 3}
    });

    let result =
        responses_to_anthropic_with_web_search_options(input, Some("web_search"), Some(1)).unwrap();
    let content = result["content"].as_array().unwrap();
    assert_eq!(content.len(), 4);
    assert_eq!(content[0]["id"], "ws_allowed");
    assert_eq!(content[1]["content"][0]["title"], "Allowed");
    assert_eq!(content[2]["id"], "ws_over_limit");
    assert_eq!(
        content[3]["content"],
        json!({
            "type": "web_search_tool_result_error",
            "error_code": "max_uses_exceeded"
        })
    );
    assert_eq!(result["usage"]["server_tool_use"]["web_search_requests"], 1);
}

#[test]
fn test_responses_to_anthropic_pairs_every_hosted_web_search_call() {
    let input = json!({
        "id": "resp_multi_search",
        "status": "completed",
        "model": "gpt-5.6",
        "output": [
            {
                "type": "web_search_call",
                "id": "ws_rust",
                "status": "completed",
                "action": {
                    "type": "search",
                    "query": "Rust language",
                    "sources": [{
                        "type": "url",
                        "url": "https://www.rust-lang.org/",
                        "title": "Rust"
                    }]
                }
            },
            {
                "type": "web_search_call",
                "id": "ws_cargo",
                "status": "completed",
                "action": {
                    "type": "search",
                    "query": "Cargo documentation",
                    "sources": [{
                        "type": "url",
                        "url": "https://doc.rust-lang.org/cargo/",
                        "title": "Cargo"
                    }]
                }
            },
            {
                "type": "message",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": "Rust and Cargo both have official documentation.",
                    "annotations": [
                        {
                            "type": "url_citation",
                            "url": "https://www.rust-lang.org/",
                            "title": "Rust"
                        },
                        {
                            "type": "url_citation",
                            "url": "https://doc.rust-lang.org/cargo/",
                            "title": "Cargo"
                        }
                    ]
                }]
            }
        ],
        "usage": {"input_tokens": 10, "output_tokens": 20}
    });

    let result = responses_to_anthropic(input).unwrap();
    let content = result["content"].as_array().unwrap();
    assert_eq!(content.len(), 5);
    assert_eq!(content[0]["type"], "server_tool_use");
    assert_eq!(content[0]["id"], "ws_rust");
    assert_eq!(content[1]["type"], "web_search_tool_result");
    assert_eq!(content[1]["tool_use_id"], "ws_rust");
    assert_eq!(
        content[1]["content"][0]["url"],
        "https://www.rust-lang.org/"
    );
    assert_eq!(content[2]["type"], "server_tool_use");
    assert_eq!(content[2]["id"], "ws_cargo");
    assert_eq!(content[3]["type"], "web_search_tool_result");
    assert_eq!(content[3]["tool_use_id"], "ws_cargo");
    assert_eq!(
        content[3]["content"][0]["url"],
        "https://doc.rust-lang.org/cargo/"
    );
    assert_eq!(content[4]["type"], "text");
    assert_eq!(result["usage"]["server_tool_use"]["web_search_requests"], 2);
}
