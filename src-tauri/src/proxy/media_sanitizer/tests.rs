#![cfg(test)]
use super::*;
use crate::provider::Provider;
use serde_json::json;

fn provider(settings_config: Value) -> Provider {
    Provider {
        id: "test".to_string(),
        name: "Test".to_string(),
        settings_config,
        website_url: None,
        category: None,
        created_at: None,
        sort_index: None,
        notes: None,
        meta: None,
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    }
}

fn large_tool_data_url() -> String {
    format!(
        "data:image/png;base64,{}",
        "SANITIZER_TOOL_MEDIA_SENTINEL".repeat(400)
    )
}

#[test]
fn keeps_images_when_model_capability_is_unknown() {
    let provider = provider(json!({}));
    let mut body = json!({
        "model": "unknown-model",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "text", "text": "look" },
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(count, 0);
    assert_eq!(body["messages"][0]["content"][1]["type"], "image");
}

#[test]
fn confirmed_text_only_models_replace_images_before_send() {
    let provider = provider(json!({}));
    let mut body = json!({
        "model": "qwen/qwen3-coder-plus",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(count, 1);
    assert_eq!(
        body["messages"][0]["content"][0]["text"],
        UNSUPPORTED_IMAGE_MARKER
    );
}

#[test]
fn confirmed_text_only_models_replace_chat_image_url_before_send() {
    let provider = provider(json!({}));
    let mut body = json!({
        "model": "qwen3-coder-plus",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "text", "text": "look" },
                { "type": "image_url", "image_url": { "url": "data:image/png;base64,abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(count, 1);
    assert_eq!(body["messages"][0]["content"][1]["type"], "text");
    assert_eq!(
        body["messages"][0]["content"][1]["text"],
        UNSUPPORTED_IMAGE_MARKER
    );
}

#[test]
fn confirmed_text_only_models_replace_codex_input_image_before_send() {
    let provider = provider(json!({}));
    let mut body = json!({
        "model": "qwen3-coder-plus",
        "input": [{
            "role": "user",
            "content": [
                { "type": "input_text", "text": "look" },
                { "type": "input_image", "image_url": "data:image/png;base64,abc" }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(count, 1);
    assert_eq!(body["input"][0]["content"][1]["type"], "input_text");
    assert_eq!(
        body["input"][0]["content"][1]["text"],
        UNSUPPORTED_IMAGE_MARKER
    );
}

#[test]
fn longcat_models_are_classified_text_only() {
    // LongCat-2.0 (like the retired Flash Chat) is a text-only model; the
    // preset ships it in mixed case, so the classifier must normalize first.
    assert!(confirmed_text_only_model("LongCat-2.0"));
    assert!(confirmed_text_only_model("longcat/LongCat-2.0"));
    assert!(confirmed_text_only_model("LongCat-Flash-Chat"));
}

#[test]
fn explicit_text_modalities_replace_images_before_send() {
    let provider = provider(json!({
        "models": [
            { "id": "deepseek-v4-pro", "input": ["text"] }
        ]
    }));
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "text", "text": "look" },
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(count, 1);
    assert_eq!(body["messages"][0]["content"][0]["text"], "look");
    assert_eq!(body["messages"][0]["content"][1]["type"], "text");
    assert_eq!(
        body["messages"][0]["content"][1]["text"],
        UNSUPPORTED_IMAGE_MARKER
    );
}

#[test]
fn preserves_images_without_explicit_capability_even_for_unknown_models() {
    let provider = provider(json!({}));
    let mut body = json!({
        "model": "unknown-model",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(count, 0);
    assert_eq!(body["messages"][0]["content"][0]["type"], "image");
}

#[test]
fn explicit_text_modalities_can_override_visual_model_ids() {
    let provider = provider(json!({
        "models": [
            { "id": "gpt-4o", "input": ["text"] }
        ]
    }));
    let mut body = json!({
        "model": "gpt-4o",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(count, 1);
    assert_eq!(
        body["messages"][0]["content"][0]["text"],
        UNSUPPORTED_IMAGE_MARKER
    );
}

#[test]
fn explicit_image_modalities_preserve_model_images() {
    let provider = provider(json!({
        "modelCatalog": {
            "models": [
                { "model": "deepseek-v4-pro", "modalities": { "input": ["text", "image"] } }
            ]
        }
    }));
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(count, 0);
    assert_eq!(body["messages"][0]["content"][0]["type"], "image");
}

#[test]
fn known_mimo_pro_replaces_but_mimo_multimodal_preserves() {
    let provider = provider(json!({}));
    let mut pro_body = json!({
        "model": "xiaomi-mimo-token-plan/mimo-v2.5-pro",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });
    let mut multimodal_body = json!({
        "model": "xiaomi-mimo-token-plan/mimo-v2.5",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let pro_count = replace_images_for_text_only_model(&mut pro_body, &provider, true);
    let multimodal_count =
        replace_images_for_text_only_model(&mut multimodal_body, &provider, true);

    assert_eq!(pro_count, 1);
    assert_eq!(multimodal_count, 0);
    assert_eq!(
        multimodal_body["messages"][0]["content"][0]["type"],
        "image"
    );
}

#[test]
fn multimodal_kimi_model_is_not_on_text_only_list() {
    let provider = provider(json!({}));
    let mut body = json!({
        "model": "kimi/kimi-k2.6",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(count, 0);
    assert_eq!(body["messages"][0]["content"][0]["type"], "image");
}

#[test]
fn confirmed_text_only_variant_replaces_images_before_send() {
    let provider = provider(json!({}));
    let mut body = json!({
        "model": "therouter/qwen/qwen3-coder-480b",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(count, 1);
    assert_eq!(
        body["messages"][0]["content"][0]["text"],
        UNSUPPORTED_IMAGE_MARKER
    );
}

#[test]
fn unconditional_marker_replacement_handles_retry_path() {
    let mut body = json!({
        "model": "xiaomi-mimo-token-plan/mimo-v2.5-pro",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    assert!(contains_image_blocks(&body));
    let count = replace_image_blocks_with_marker(&mut body);

    assert_eq!(count, 1);
    assert_eq!(
        body["messages"][0]["content"][0]["text"],
        UNSUPPORTED_IMAGE_MARKER
    );
}

#[test]
fn replaces_nested_tool_result_image_blocks() {
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "messages": [{
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": "toolu_1",
                "content": [
                    { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
                ]
            }]
        }]
    });

    let count = replace_image_blocks_with_marker(&mut body);

    assert_eq!(count, 1);
    assert_eq!(
        body["messages"][0]["content"][0]["content"][0]["text"],
        UNSUPPORTED_IMAGE_MARKER
    );
}

#[test]
fn replaces_file_backed_tool_result_image_and_preserves_cache_control() {
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "messages": [{
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": "toolu_file",
                "content": [{
                    "type": "image",
                    "source": {
                        "type": "file",
                        "file_id": "file_123"
                    },
                    "cache_control": {"type": "ephemeral"}
                }]
            }]
        }]
    });

    assert!(contains_image_blocks(&body));
    let count = replace_image_blocks_with_marker(&mut body);
    let replacement = &body["messages"][0]["content"][0]["content"][0];

    assert_eq!(count, 1);
    assert_eq!(replacement["type"], "text");
    assert_eq!(replacement["text"], UNSUPPORTED_IMAGE_MARKER);
    assert_eq!(replacement["cache_control"]["type"], "ephemeral");
    assert!(!body.to_string().contains("file_123"));
}

#[test]
fn replaces_stringified_anthropic_tool_result_image_blocks() {
    let content = json!({
        "content": [{
            "type": "image",
            "mimeType": "image/png",
            "data": "ANTHROPIC_STRING_TOOL_SENTINEL"
        }]
    })
    .to_string();
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "messages": [{
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": "toolu_1",
                "content": content
            }]
        }]
    });

    assert!(contains_image_blocks(&body));
    let count = replace_image_blocks_with_marker(&mut body);
    let rewritten = body["messages"][0]["content"][0]["content"]
        .as_str()
        .unwrap();

    assert_eq!(count, 1);
    assert!(rewritten.contains(UNSUPPORTED_IMAGE_MARKER));
    assert!(!rewritten.contains("ANTHROPIC_STRING_TOOL_SENTINEL"));
}

#[test]
fn detects_and_replaces_responses_function_output_images() {
    let data_url = large_tool_data_url();
    let mut body = json!({
        "model": "text-only",
        "input": [{
            "type": "function_call_output",
            "call_id": "call_1",
            "output": {
                "content": [
                    {"type": "input_text", "text": "caption"},
                    {"type": "input_image", "image_url": data_url.clone()},
                    {"type": "image", "mimeType": "image/webp", "data": "MCP_SENTINEL"}
                ]
            }
        }]
    });

    assert!(contains_image_blocks(&body));
    let replaced = replace_image_blocks_with_marker(&mut body);

    assert_eq!(replaced, 2);
    assert_eq!(
        body["input"][0]["output"]["content"][1],
        json!({"type": "input_text", "text": UNSUPPORTED_IMAGE_MARKER})
    );
    assert_eq!(
        body["input"][0]["output"]["content"][2],
        json!({"type": "input_text", "text": UNSUPPORTED_IMAGE_MARKER})
    );
    assert!(!body.to_string().contains(&data_url));
    assert!(!body.to_string().contains("MCP_SENTINEL"));
}

#[test]
fn proactive_text_only_sanitizer_covers_responses_tool_outputs() {
    let provider = provider(json!({
        "models": [{"id": "text-model", "input": ["text"]}]
    }));
    let mut body = json!({
        "model": "text-model",
        "input": [{
            "type": "function_call_output",
            "call_id": "call_1",
            "output": [{
                "type": "input_image",
                "image_url": "data:image/png;base64,PROACTIVE_SENTINEL"
            }]
        }]
    });

    let replaced = replace_images_for_text_only_model(&mut body, &provider, true);

    assert_eq!(replaced, 1);
    assert_eq!(body["input"][0]["output"][0]["type"], "input_text");
    assert!(!body.to_string().contains("PROACTIVE_SENTINEL"));
}

#[test]
fn detects_and_replaces_json_string_tool_output_symmetrically() {
    let data_url = large_tool_data_url();
    let output = json!({
        "content": [{
            "type": "input_image",
            "image_url": data_url.clone()
        }]
    })
    .to_string();
    let mut body = json!({
        "input": [{
            "type": "function_call_output",
            "call_id": "call_string",
            "output": output
        }]
    });

    assert!(contains_image_blocks(&body));
    let replaced = replace_image_blocks_with_marker(&mut body);

    assert_eq!(replaced, 1);
    let rewritten = body["input"][0]["output"].as_str().unwrap();
    assert!(rewritten.contains(UNSUPPORTED_IMAGE_MARKER));
    assert!(!rewritten.contains(&data_url));
    let parsed: Value = serde_json::from_str(rewritten).unwrap();
    assert_eq!(parsed["content"][0]["type"], "input_text");
}

#[test]
fn detects_and_replaces_whole_string_tool_image_data_url() {
    let data_url = large_tool_data_url();
    let mut body = json!({
        "input": [{
            "type": "function_call_output",
            "call_id": "call_raw",
            "output": data_url.clone()
        }]
    });

    assert!(contains_image_blocks(&body));
    let replaced = replace_image_blocks_with_marker(&mut body);

    assert_eq!(replaced, 1);
    assert_eq!(
        body["input"][0]["output"],
        Value::String(UNSUPPORTED_IMAGE_MARKER.to_string())
    );
    assert!(!body.to_string().contains(&data_url));
}

#[test]
fn detects_and_replaces_custom_tool_output_images() {
    let mut body = json!({
        "input": [{
            "type": "custom_tool_call_output",
            "call_id": "call_custom",
            "status": "completed",
            "output": [{
                "type": "image_url",
                "image_url": {"url": "https://example.com/render.png"}
            }]
        }]
    });

    assert!(contains_image_blocks(&body));
    let replaced = replace_image_blocks_with_marker(&mut body);

    assert_eq!(replaced, 1);
    assert_eq!(body["input"][0]["status"], "completed");
    assert_eq!(body["input"][0]["output"][0]["type"], "input_text");
}

#[test]
fn ignores_no_media_and_untyped_remote_tool_outputs() {
    let mut body = json!({
        "input": [
            {
                "type": "function_call_output",
                "call_id": "call_text",
                "output": {"content": [{"type": "text", "text": "ordinary result"}]}
            },
            {
                "type": "tool_search_output",
                "call_id": "call_search",
                "output": {
                    "image_url": {"url": "https://example.com/search-thumbnail.png"}
                }
            }
        ]
    });
    let original = body.clone();

    assert!(!contains_image_blocks(&body));
    assert_eq!(replace_image_blocks_with_marker(&mut body), 0);
    assert_eq!(body, original);
}

#[test]
fn image_retry_scope_intentionally_ignores_tool_files_and_audio() {
    let mut body = json!({
        "input": [{
            "type": "function_call_output",
            "call_id": "call_modalities",
            "output": {
                "content": [
                    {"type": "input_file", "file_id": "file_1"},
                    {
                        "type": "input_audio",
                        "input_audio": {"data": "AUDIO", "format": "wav"}
                    }
                ]
            }
        }]
    });
    let original = body.clone();

    assert!(!contains_image_blocks(&body));
    assert_eq!(replace_image_blocks_with_marker(&mut body), 0);
    assert_eq!(body, original);
}

#[test]
fn replaces_synthetic_user_and_tool_role_chat_image_parts() {
    let mut body = json!({
        "messages": [
            {
                "role": "user",
                "content": [
                    {"type": "text", "text": "tool media"},
                    {
                        "type": "image_url",
                        "image_url": {"url": "data:image/png;base64,USER_SENTINEL"}
                    }
                ]
            },
            {
                "role": "tool",
                "tool_call_id": "call_1",
                "content": [{
                    "type": "image_url",
                    "image_url": {"url": "https://example.com/tool.png"}
                }]
            }
        ]
    });

    assert!(contains_image_blocks(&body));
    let replaced = replace_image_blocks_with_marker(&mut body);

    assert_eq!(replaced, 2);
    assert_eq!(body["messages"][0]["content"][1]["type"], "text");
    assert_eq!(body["messages"][1]["content"][0]["type"], "text");
}

#[test]
fn detects_and_replaces_stringified_chat_tool_image() {
    let content = json!({
        "content": [{
            "type": "image",
            "mimeType": "image/png",
            "data": "STRINGIFIED_CHAT_TOOL_SENTINEL"
        }]
    })
    .to_string();
    let mut body = json!({
        "messages": [{
            "role": "tool",
            "tool_call_id": "call_1",
            "content": content
        }]
    });

    assert!(contains_image_blocks(&body));
    let replaced = replace_image_blocks_with_marker(&mut body);
    let rewritten = body["messages"][0]["content"].as_str().unwrap();

    assert_eq!(replaced, 1);
    assert!(rewritten.contains(UNSUPPORTED_IMAGE_MARKER));
    assert!(!rewritten.contains("STRINGIFIED_CHAT_TOOL_SENTINEL"));
}

#[test]
fn detects_and_replaces_gemini_native_image_parts() {
    let mut body = json!({
        "contents": [{
            "role": "user",
            "parts": [
                {
                    "functionResponse": {
                        "name": "inspect",
                        "response": {"content": "done"}
                    }
                },
                {
                    "inlineData": {
                        "mimeType": "image/png",
                        "data": "GEMINI_INLINE_SENTINEL"
                    }
                }
            ]
        }]
    });

    assert!(contains_image_blocks(&body));
    let replaced = replace_image_blocks_with_marker(&mut body);

    assert_eq!(replaced, 1);
    assert_eq!(
        body["contents"][0]["parts"][1]["text"],
        UNSUPPORTED_IMAGE_MARKER
    );
    assert!(!body.to_string().contains("GEMINI_INLINE_SENTINEL"));
}

#[test]
fn detects_and_removes_nested_gemini_function_response_media() {
    let mut body = json!({
        "contents": [{
            "role": "user",
            "parts": [{
                "functionResponse": {
                    "name": "inspect",
                    "response": {"content": "done"},
                    "parts": [{
                        "inlineData": {
                            "mimeType": "image/webp",
                            "data": "GEMINI_FUNCTION_SENTINEL"
                        }
                    }]
                }
            }]
        }]
    });

    assert!(contains_image_blocks(&body));
    let replaced = replace_image_blocks_with_marker(&mut body);

    assert_eq!(replaced, 1);
    assert!(body["contents"][0]["parts"][0]["functionResponse"]["parts"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        body["contents"][0]["parts"][0]["functionResponse"]["response"]["fyagent_media"],
        UNSUPPORTED_IMAGE_MARKER
    );
    assert!(!body.to_string().contains("GEMINI_FUNCTION_SENTINEL"));
}

#[test]
fn detects_unsupported_image_errors() {
    let error = ProxyError::UpstreamError {
        status: 400,
        body: Some(
            r#"{"error":{"message":"This model does not support image input"}}"#.to_string(),
        ),
    };

    assert!(is_unsupported_image_error(&error));
}

#[test]
fn detects_text_only_errors_without_image_mention() {
    // 火山方舟真实报错（issue #5025）：不含 image/media 等字样，且英文缺
    // 三单 s——旧逻辑的 mentions_image 门与 "only supports text" 提示都拦不住。
    let error = ProxyError::UpstreamError {
        status: 400,
        body: Some(
            r#"{"error":{"message":"Model only support text input Request id: 021783"}}"#
                .to_string(),
        ),
    };

    assert!(is_unsupported_image_error(&error));
}

#[test]
fn glm_52_is_classified_text_only() {
    // issue #5025：火山 Coding Plan 的 GLM 5.2 是纯文本端点，
    // 映射链 glm-5.2[1M] 归一化后尾部为 glm-5.2。
    assert!(confirmed_text_only_model("glm-5.2"));
    assert!(confirmed_text_only_model("GLM-5.2[1M]"));
    assert!(confirmed_text_only_model("zai-org/GLM-5.2"));
    // 未来视觉版（智谱 4v/5v 命名惯例）不能被误判为纯文本。
    assert!(!confirmed_text_only_model("glm-5.2v"));
}

#[test]
fn ignores_non_image_errors() {
    let error = ProxyError::UpstreamError {
        status: 400,
        body: Some(r#"{"error":{"message":"Invalid API key"}}"#.to_string()),
    };

    assert!(!is_unsupported_image_error(&error));
}

#[test]
fn preserves_cache_control_when_replacing_image() {
    // image block 可能承载 prompt cache 断点；替换成标记时必须把
    // cache_control 迁移到新的 text block，否则会断掉缓存命中。
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "messages": [{
            "role": "user",
            "content": [{
                "type": "image",
                "source": { "type": "base64", "media_type": "image/png", "data": "abc" },
                "cache_control": { "type": "ephemeral" }
            }]
        }]
    });

    let count = replace_image_blocks_with_marker(&mut body);

    assert_eq!(count, 1);
    let block = &body["messages"][0]["content"][0];
    assert_eq!(block["type"], "text");
    assert_eq!(block["text"], UNSUPPORTED_IMAGE_MARKER);
    assert_eq!(block["cache_control"]["type"], "ephemeral");
}

#[test]
fn detects_media_and_attachment_error_phrasings() {
    let media_error = ProxyError::UpstreamError {
        status: 400,
        body: Some(r#"{"error":{"message":"This model cannot process media inputs"}}"#.to_string()),
    };
    assert!(is_unsupported_image_error(&media_error));

    let attachment_error = ProxyError::UpstreamError {
        status: 422,
        body: Some(r#"{"message":"attachments are not supported by this model"}"#.to_string()),
    };
    assert!(is_unsupported_image_error(&attachment_error));
}

#[test]
fn detects_chat_content_unknown_variant_image_url_errors() {
    let error = ProxyError::UpstreamError {
            status: 400,
            body: Some(
                r#"{"error":{"message":"Failed to deserialize the JSON body into the target type: messages[11]: unknown variant image_url, expected text"}}"#
                    .to_string(),
            ),
        };

    assert!(is_unsupported_image_error(&error));
}

#[test]
fn heuristic_disabled_keeps_images_for_listed_text_only_models() {
    // allow_heuristic = false：内置列表不再预测性剥图，避免误判多模态模型时静默丢图。
    let provider = provider(json!({}));
    let mut body = json!({
        "model": "deepseek/deepseek-v4-pro",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, false);

    assert_eq!(count, 0);
    assert_eq!(body["messages"][0]["content"][0]["type"], "image");
}

#[test]
fn explicit_text_capability_replaces_even_when_heuristic_disabled() {
    // 显式声明 text-only 是声明驱动、零误判，即使关掉启发式也应生效。
    let provider = provider(json!({
        "models": [
            { "id": "deepseek-v4-pro", "input": ["text"] }
        ]
    }));
    let mut body = json!({
        "model": "deepseek-v4-pro",
        "messages": [{
            "role": "user",
            "content": [
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "abc" } }
            ]
        }]
    });

    let count = replace_images_for_text_only_model(&mut body, &provider, false);

    assert_eq!(count, 1);
    assert_eq!(
        body["messages"][0]["content"][0]["text"],
        UNSUPPORTED_IMAGE_MARKER
    );
}
