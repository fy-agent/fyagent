#![cfg(test)]
use super::*;

#[test]
fn test_text_with_url_citations_preserves_unicode_character_ranges() {
    let text = "查看 Rust 文档和 Cargo。";
    let annotations = json!([
        {
            "type": "url_citation",
            "start_index": 3,
            "end_index": 7,
            "url": "https://www.rust-lang.org/",
            "title": "Rust"
        },
        {
            "type": "url_citation",
            "start_index": 12,
            "end_index": 17,
            "url": "https://doc.rust-lang.org/cargo/",
            "title": "Cargo"
        }
    ]);

    assert_eq!(
            text_with_url_citations(text, annotations.as_array().unwrap()),
            "查看 [Rust](https://www.rust-lang.org/) 文档和 [Cargo](https://doc.rust-lang.org/cargo/)。"
        );
}

#[test]
fn test_text_with_url_citations_preserves_non_space_whitespace_in_ranges() {
    let text = "Line one\nLine\ttwo.";
    let annotations = json!([{
        "type": "url_citation",
        "start_index": 0,
        "end_index": text.chars().count(),
        "url": "https://example.com/source",
        "title": "Source"
    }]);

    assert_eq!(
        text_with_url_citations(text, annotations.as_array().unwrap()),
        "Line one\nLine\ttwo.\n\nSources: [Source](https://example.com/source)"
    );
}

#[test]
fn test_text_with_url_citations_accepts_mixed_case_http_scheme() {
    let annotations = json!([{
        "type": "url_citation",
        "start_index": 0,
        "end_index": 6,
        "url": "HTTPS://example.com/source",
        "title": "Source"
    }]);

    assert_eq!(
        text_with_url_citations("Source", annotations.as_array().unwrap()),
        "[Source](HTTPS://example.com/source)"
    );
}

#[test]
fn test_text_with_url_citations_handles_many_unmatched_link_closers() {
    let text = "x](".repeat(4096);
    assert_eq!(text_with_url_citations(&text, &[]), text);

    let annotations = json!([{
        "type": "url_citation",
        "url": "https://example.com/source",
        "title": "Source"
    }]);
    let rendered = text_with_url_citations(&text, annotations.as_array().unwrap());
    assert!(rendered.starts_with(&text));
    assert!(rendered.ends_with("\n\nSources: [Source](https://example.com/source)"));
}

#[test]
fn test_text_with_url_citations_preserves_existing_link_to_same_url() {
    let existing_link = "([OpenAI docs](https://platform.openai.com/docs))";
    let text = format!("See {existing_link} for details.");
    let start_index = "See ".chars().count();
    let end_index = start_index + existing_link.chars().count();
    let annotations = json!([{
        "type": "url_citation",
        "start_index": start_index,
        "end_index": end_index,
        "url": "https://platform.openai.com/docs",
        "title": "OpenAI docs"
    }]);

    assert_eq!(
        text_with_url_citations(&text, annotations.as_array().unwrap()),
        text
    );
}

#[test]
fn test_markdown_link_detection_requires_a_complete_link() {
    let url = "https://example.com/docs";
    assert!(contains_markdown_link_to_url(
        "[Docs](https://example.com/docs)",
        url,
        url
    ));
    assert!(contains_markdown_link_to_url(
        "[Docs](https://example.com/docs \"Documentation\")",
        url,
        url
    ));
    assert!(!contains_markdown_link_to_url(
        "orphan ](https://example.com/docs)",
        url,
        url
    ));
    assert!(!contains_markdown_link_to_url(
        "[Docs](https://example.com/docs",
        url,
        url
    ));
    assert!(!contains_markdown_link_to_url(
        "[Docs](https://example.com/docs trailing",
        url,
        url
    ));
}

#[test]
fn test_markdown_link_detection_handles_autolinks_and_balanced_parentheses() {
    let parenthesized_url = "https://example.com/docs_(latest)";
    let rendered_url = markdown_link_destination(parenthesized_url).unwrap();
    assert!(contains_markdown_link_to_url(
        "[Docs](https://example.com/docs_(latest))",
        parenthesized_url,
        &rendered_url
    ));

    let url = "https://example.com/docs";
    assert!(contains_markdown_link_to_url(
        "<https://example.com/docs>",
        url,
        url
    ));
}

#[test]
fn test_markdown_link_detection_ignores_code_examples() {
    let url = "https://example.com/docs";
    assert!(!contains_markdown_link_to_url(
        "`[Docs](https://example.com/docs)`",
        url,
        url
    ));
    assert!(!contains_markdown_link_to_url(
        "```md\n[Docs](https://example.com/docs)\n```",
        url,
        url
    ));
    assert!(!contains_markdown_link_to_url(
        "`` `<https://example.com/docs>` ``",
        url,
        url
    ));
    assert!(!contains_markdown_link_to_url(
        r"`[Docs](https://example.com/docs)\`",
        url,
        url
    ));
    assert!(contains_markdown_link_to_url(
        "```literal```\n[Docs](https://example.com/docs)",
        url,
        url
    ));
    assert!(!contains_markdown_link_to_url(
        "    [Docs](https://example.com/docs)",
        url,
        url
    ));
    assert!(!contains_markdown_link_to_url(
        "`[` orphan ](https://example.com/docs)",
        url,
        url
    ));
    for nested_fence in [
        "> ```md\n> [Docs](https://example.com/docs)\n> ```",
        "- ```md\n  [Docs](https://example.com/docs)\n  ```",
        "1. ```md\n   [Docs](https://example.com/docs)\n   ```",
        "> - ```md\n>   [Docs](https://example.com/docs)\n>   ```",
    ] {
        assert!(
            !contains_markdown_link_to_url(nested_fence, url, url),
            "link inside nested fence should remain masked: {nested_fence}"
        );
    }
}

#[test]
fn test_markdown_link_detection_ends_fence_with_its_container() {
    let url = "https://example.com/docs";
    for text in [
        "> ```md\n> code\n[Docs](https://example.com/docs)",
        "- ```md\n  code\n[Docs](https://example.com/docs)",
        "> - ```md\n>   code\n[Docs](https://example.com/docs)",
    ] {
        assert!(
            contains_markdown_link_to_url(text, url, url),
            "top-level link after nested fence should remain visible: {text}"
        );
    }
}

#[test]
fn test_markdown_link_detection_distinguishes_images_and_references() {
    let url = "https://example.com/docs";
    assert!(!contains_markdown_link_to_url(
        "![Docs](https://example.com/docs)",
        url,
        url
    ));
    assert!(contains_markdown_link_to_url(
        "[Docs][reference]\n\n[reference]: https://example.com/docs",
        url,
        url
    ));
    assert!(contains_markdown_link_to_url(
        "[reference][]\n\n[reference]: <https://example.com/docs>",
        url,
        url
    ));
}

#[test]
fn test_text_with_url_citations_escapes_untrusted_fallback_title() {
    let annotations = json!([{
        "type": "url_citation",
        "url": "https://example.com/docs",
        "title": "<img src=x onerror=alert(1)>\nDocs"
    }]);

    let rendered = text_with_url_citations("Answer.", annotations.as_array().unwrap());
    assert_eq!(
            rendered,
            "Answer.\n\nSources: [&lt;img src\\=x onerror\\=alert\\(1\\)&gt; Docs](https://example.com/docs)"
        );
}

#[test]
fn test_text_with_url_citations_deduplicates_ranged_urls() {
    let annotations = json!([
        {
            "type": "url_citation",
            "start_index": 0,
            "end_index": 4,
            "url": "https://example.com/docs",
            "title": "Docs"
        },
        {
            "type": "url_citation",
            "start_index": 9,
            "end_index": 14,
            "url": "https://example.com/docs",
            "title": "Duplicate"
        }
    ]);

    assert_eq!(
        text_with_url_citations("Rust and Cargo", annotations.as_array().unwrap()),
        "[Rust](https://example.com/docs) and Cargo"
    );
}

#[test]
fn test_text_with_url_citations_does_not_repeat_existing_body_link() {
    let text = "See [Docs](https://example.com/docs) for details.";
    let annotations = json!([{
        "type": "url_citation",
        "url": "https://example.com/docs",
        "title": "Docs"
    }]);

    assert_eq!(
        text_with_url_citations(text, annotations.as_array().unwrap()),
        text
    );
}

#[test]
fn test_text_with_url_citations_keeps_fallback_after_code_example() {
    let text = "`[Docs](https://example.com/docs)`";
    let annotations = json!([{
        "type": "url_citation",
        "url": "https://example.com/docs",
        "title": "Docs"
    }]);

    assert_eq!(
        text_with_url_citations(text, annotations.as_array().unwrap()),
        "`[Docs](https://example.com/docs)`\n\nSources: [Docs](https://example.com/docs)"
    );
}

#[test]
fn test_text_with_url_citations_keeps_fallback_after_nested_fence() {
    let text = "> ```md\n> [Docs](https://example.com/docs)\n> ```";
    let annotations = json!([{
        "type": "url_citation",
        "url": "https://example.com/docs",
        "title": "Docs"
    }]);

    assert_eq!(
            text_with_url_citations(text, annotations.as_array().unwrap()),
            "> ```md\n> [Docs](https://example.com/docs)\n> ```\n\nSources: [Docs](https://example.com/docs)"
        );
}

#[test]
fn test_text_with_url_citations_does_not_open_fence_after_unclosed_nested_fence() {
    let text = "> ```md\n> code";
    let annotations = json!([{
        "type": "url_citation",
        "url": "https://example.com/docs",
        "title": "Docs"
    }]);

    assert_eq!(
        text_with_url_citations(text, annotations.as_array().unwrap()),
        "> ```md\n> code\n\nSources: [Docs](https://example.com/docs)"
    );
}

#[test]
fn test_text_with_url_citations_closes_truncated_fence_before_fallback() {
    let text = "```text\npartial output";
    let annotations = json!([{
        "type": "url_citation",
        "url": "https://example.com/docs",
        "title": "Docs"
    }]);

    assert_eq!(
        text_with_url_citations(text, annotations.as_array().unwrap()),
        "```text\npartial output\n```\n\nSources: [Docs](https://example.com/docs)"
    );
}

#[test]
fn test_text_with_url_citations_does_not_nest_inside_existing_link() {
    let text = "[Docs](https://example.com/old)";
    let annotations = json!([{
        "type": "url_citation",
        "start_index": 1,
        "end_index": 5,
        "url": "https://example.com/new",
        "title": "New docs"
    }]);

    assert_eq!(
        text_with_url_citations(text, annotations.as_array().unwrap()),
        "[Docs](https://example.com/old)\n\nSources: [New docs](https://example.com/new)"
    );
}

#[test]
fn test_text_with_url_citations_appends_safe_fallback_links() {
    let annotations = json!([
        {
            "type": "url_citation",
            "url": "https://example.com/docs_(latest)",
            "title": "Example [Docs]"
        },
        {
            "type": "url_citation",
            "url": "javascript:alert(1)",
            "title": "Unsafe"
        }
    ]);

    assert_eq!(
        text_with_url_citations("Answer.", annotations.as_array().unwrap()),
        "Answer.\n\nSources: [Example \\[Docs\\]](https://example.com/docs_%28latest%29)"
    );
}

#[test]
fn test_anthropic_to_responses_simple() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["model"], "gpt-4o");
    assert_eq!(result["max_output_tokens"], 1024);
    assert_eq!(result["input"][0]["role"], "user");
    assert_eq!(result["input"][0]["content"][0]["type"], "input_text");
    assert_eq!(result["input"][0]["content"][0]["text"], "Hello");
    // stop_sequences should not appear
    assert!(result.get("stop_sequences").is_none());
}

#[test]
fn test_anthropic_to_responses_with_system_string() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "system": "You are a helpful assistant.",
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["instructions"], "You are a helpful assistant.");
    // system should not appear in input
    assert_eq!(result["input"].as_array().unwrap().len(), 1);
}

#[test]
fn test_anthropic_to_responses_strips_leading_billing_header_from_system_string() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "system": "x-anthropic-billing-header: cc_version=2.1.119.47e; cc_entrypoint=sdk-cli; cch=a7754;\n\nYou are a helpful assistant.",
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["instructions"], "You are a helpful assistant.");
}

#[test]
fn test_anthropic_to_responses_strips_billing_header_with_crlf() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "system": "x-anthropic-billing-header: cc_version=2.1.119.47e; cc_entrypoint=sdk-cli; cch=a7754;\r\n\r\nYou are a helpful assistant.",
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["instructions"], "You are a helpful assistant.");
}

#[test]
fn test_anthropic_to_responses_keeps_non_leading_billing_header_text() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "system": "Keep this literal:\nx-anthropic-billing-header: example",
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(
        result["instructions"],
        "Keep this literal:\nx-anthropic-billing-header: example"
    );
}

#[test]
fn test_anthropic_to_responses_with_system_array() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "system": [
            {"type": "text", "text": "Part 1"},
            {"type": "text", "text": "Part 2"}
        ],
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["instructions"], "Part 1\n\nPart 2");
}

#[test]
fn test_anthropic_to_responses_strips_billing_header_from_system_array_parts() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "system": [
            {"type": "text", "text": "x-anthropic-billing-header: cc_version=2.1.119.47e; cc_entrypoint=sdk-cli; cch=a7754;\n"},
            {"type": "text", "text": "Stable prompt"}
        ],
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["instructions"], "Stable prompt");
}

#[test]
fn test_anthropic_to_responses_preserves_prompt_after_billing_header_in_same_part() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "system": [
            {"type": "text", "text": "x-anthropic-billing-header: cc_version=2.1.119.47e; cc_entrypoint=sdk-cli; cch=a7754;\n\nStable prompt part 1"},
            {"type": "text", "text": "Stable prompt part 2"}
        ],
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(
        result["instructions"],
        "Stable prompt part 1\n\nStable prompt part 2"
    );
}

#[test]
fn test_anthropic_to_responses_with_tools() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Weather?"}],
        "tools": [{
            "name": "get_weather",
            "description": "Get weather info",
            "input_schema": {"type": "object", "properties": {"location": {"type": "string"}}}
        }]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["tools"][0]["type"], "function");
    assert_eq!(result["tools"][0]["name"], "get_weather");
    assert!(result["tools"][0].get("parameters").is_some());
    assert_eq!(result["tools"][0]["parameters"]["type"], json!("object"));
    assert_eq!(
        result["tools"][0]["parameters"]["properties"]["location"]["type"],
        json!("string")
    );
    // input_schema should not appear
    assert!(result["tools"][0].get("input_schema").is_none());
}

#[test]
fn test_anthropic_to_responses_omits_missing_tool_description() {
    let input = json!({
        "model": "gpt-4o",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [
            {"name": "NoDesc", "input_schema": {"type": "object"}},
            {"name": "Described", "description": "Has one",
             "input_schema": {"type": "object"}}
        ]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    let tools = result["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    // 缺 description：省略字段而不是序列化成 null（严格上游会 400）
    assert!(tools[0].get("description").is_none());
    assert!(tools[0].get("parameters").is_some());
    assert_eq!(tools[1]["description"], json!("Has one"));
}

#[test]
fn test_anthropic_hosted_web_search_maps_newer_direct_version_to_codex_tool() {
    let input = json!({
        "model": "gpt-5.6",
        "messages": [{"role": "user", "content": "Search Rust docs"}],
        "tools": [{
            "type": "web_search_20260318",
            "name": "web_search_next",
            "allowed_callers": ["direct"],
            "max_uses": 8,
            "allowed_domains": ["rust-lang.org"],
            "blocked_domains": []
        }],
        "tool_choice": {"type": "tool", "name": "web_search_next"}
    });

    assert_eq!(
        anthropic_web_search_tool_name(&input),
        Some("web_search_next")
    );
    let result = anthropic_to_responses(input, None, true, false).unwrap();
    assert_eq!(
        result["tools"][0],
        json!({
            "type": "web_search",
            "external_web_access": true,
            "filters": {"allowed_domains": ["rust-lang.org"]}
        })
    );
    assert_eq!(result["tool_choice"], "required");
    assert!(result["instructions"]
        .as_str()
        .unwrap()
        .contains("no more than 8 web search calls"));
    assert_eq!(
        result["include"],
        json!([
            "reasoning.encrypted_content",
            "web_search_call.action.sources"
        ])
    );
}

#[test]
fn test_anthropic_hosted_web_search_uses_responses_selector_for_api_key_backend() {
    let input = json!({
        "model": "gpt-5",
        "messages": [{"role": "user", "content": "Search"}],
        "tools": [{"type": "web_search_20250305", "name": "web_search"}],
        "tool_choice": {"type": "tool", "name": "web_search"}
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["tool_choice"], json!({"type": "web_search"}));
    assert_eq!(result["include"], json!(["web_search_call.action.sources"]));
    assert!(result["tools"][0].get("external_web_access").is_none());
}

#[test]
fn test_api_key_hosted_web_search_maps_max_uses_to_max_tool_calls() {
    let input = json!({
        "model": "gpt-5",
        "messages": [{"role": "user", "content": "Search"}],
        "tools": [{
            "type": "web_search_20250305",
            "name": "web_search",
            "max_uses": 3
        }]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();
    assert_eq!(result["max_tool_calls"], 3);
}

#[test]
fn test_codex_forced_hosted_web_search_max_uses_is_enforced_locally() {
    let input = json!({
        "model": "gpt-5.6",
        "messages": [{"role": "user", "content": "Search"}],
        "tools": [{
            "type": "web_search_20250305",
            "name": "web_search",
            "max_uses": 3
        }],
        "tool_choice": {"type": "tool", "name": "web_search"}
    });

    let result = anthropic_to_responses(input, None, true, false).unwrap();
    assert!(result.get("max_tool_calls").is_none());
    assert!(result["instructions"]
        .as_str()
        .unwrap()
        .contains("no more than 3 web search calls"));
}

#[test]
fn test_codex_auto_hosted_web_search_max_uses_fails_closed() {
    let input = json!({
        "model": "gpt-5.6",
        "messages": [{"role": "user", "content": "Search"}],
        "tools": [{
            "type": "web_search_20250305",
            "name": "web_search",
            "max_uses": 3
        }]
    });

    let error = anthropic_to_responses(input, None, true, false).unwrap_err();
    assert!(error.to_string().contains("requires forcing"));
}

#[test]
fn test_codex_forced_hosted_web_search_filters_unrelated_tools() {
    let input = json!({
        "model": "gpt-5.6",
        "messages": [{"role": "user", "content": "Search"}],
        "tools": [
            {
                "type": "web_search_20250305",
                "name": "web_search_legacy"
            },
            {
                "type": "web_search_20260318",
                "name": "web_search_future",
                "allowed_callers": ["direct"]
            },
            {
                "name": "get_weather",
                "description": "A client-side function",
                "input_schema": {"type": "object"}
            }
        ],
        "tool_choice": {"type": "tool", "name": "web_search_future"}
    });

    assert_eq!(
        anthropic_web_search_tool_name(&input),
        Some("web_search_future")
    );
    let result = anthropic_to_responses(input, None, true, false).unwrap();
    assert_eq!(result["tool_choice"], "required");
    assert_eq!(result["tools"].as_array().unwrap().len(), 1);
    assert_eq!(result["tools"][0]["type"], "web_search");
    assert_eq!(result["tools"][0]["external_web_access"], true);
}

#[test]
fn test_anthropic_to_responses_replays_hosted_web_search_context() {
    let input = json!({
        "model": "gpt-5.6",
        "messages": [
            {
                "role": "assistant",
                "content": [
                    {
                        "type": "server_tool_use",
                        "id": "ws_previous",
                        "name": "web_search_next_version",
                        "input": {"queries": ["Rust ownership", "Rust borrowing"]},
                        "caller": {"type": "direct"}
                    },
                    {
                        "type": "web_search_tool_result",
                        "tool_use_id": "ws_previous",
                        "content": [
                            {
                                "type": "web_search_result",
                                "url": "https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html",
                                "title": "Understanding Ownership",
                                "encrypted_content": "",
                                "page_age": null
                            },
                            {
                                "type": "web_search_result",
                                "url": "https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html",
                                "title": "Duplicate",
                                "encrypted_content": "",
                                "page_age": null
                            }
                        ],
                        "caller": {"type": "direct"}
                    },
                    {"type": "text", "text": "Rust ownership is documented here."}
                ]
            },
            {
                "role": "user",
                "content": "What did that source say about borrowing?"
            }
        ],
        "tools": [{
            "type": "web_search_20260318",
            "name": "web_search_next_version",
            "allowed_callers": ["direct"]
        }]
    });

    let result = anthropic_to_responses(input, None, true, false).unwrap();
    let replayed = result["input"].as_array().unwrap();

    assert_eq!(
        replayed[0],
        json!({
            "type": "web_search_call",
            "id": "ws_previous",
            "status": "completed",
            "action": {
                "type": "search",
                "queries": ["Rust ownership", "Rust borrowing"],
                "sources": [{
                    "type": "url",
                    "url": "https://doc.rust-lang.org/book/ch04-00-understanding-ownership.html"
                }]
            }
        })
    );
    assert_eq!(replayed[1]["role"], "assistant");
    assert_eq!(
        replayed[1]["content"][0],
        json!({
            "type": "output_text",
            "text": "Rust ownership is documented here."
        })
    );
    assert_eq!(replayed[2]["role"], "user");
    assert_eq!(
        replayed[2]["content"][0]["text"],
        "What did that source say about borrowing?"
    );
}
