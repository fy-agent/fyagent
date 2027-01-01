#![cfg(test)]
use super::*;

#[test]
fn test_codex_stream_events_auto_image_generation_completed() {
    // Images API 流式格式：usage 挂在 image_generation.completed 事件顶层，
    // 字段形态与 Codex 非流式响应一致 (input_tokens / output_tokens)
    let events = vec![
        json!({
            "type": "image_generation.partial_image",
            "b64_json": "cGFydGlhbA==",
            "partial_image_index": 0
        }),
        json!({
            "type": "image_generation.completed",
            "b64_json": "aW1hZ2U=",
            "created_at": 1778832973,
            "usage": {
                "input_tokens": 1474,
                "input_tokens_details": {
                    "image_tokens": 1457,
                    "text_tokens": 17
                },
                "output_tokens": 1372,
                "output_tokens_details": {
                    "image_tokens": 1372,
                    "text_tokens": 0
                },
                "total_tokens": 2846
            }
        }),
    ];

    let usage = TokenUsage::from_codex_stream_events_auto(&events)
        .expect("image_generation.completed usage should be parsed");
    assert_eq!(usage.input_tokens, 1474);
    assert_eq!(usage.output_tokens, 1372);
    assert_eq!(usage.cache_read_tokens, 0);
    assert_eq!(usage.cache_creation_tokens, 0);
    assert_eq!(usage.model, None);
}

#[test]
fn test_gemini_stream_chunks_preserve_cached_tokens_when_later_chunk_omits_it() {
    let chunks = vec![
        json!({
            "responseId": "gem-1",
            "modelVersion": "gemini-2.5-pro",
            "usageMetadata": {
                "promptTokenCount": 1000,
                "cachedContentTokenCount": 600,
                "totalTokenCount": 1050
            }
        }),
        json!({
            "usageMetadata": {
                "promptTokenCount": 1000,
                "totalTokenCount": 1200
            }
        }),
    ];
    let usage = TokenUsage::from_gemini_stream_chunks(&chunks).unwrap();
    assert_eq!(usage.input_tokens, 1000);
    assert_eq!(usage.output_tokens, 200);
    assert_eq!(usage.cache_read_tokens, 600);
    assert!(usage.input_reported);
    assert!(usage.output_reported);
    assert!(usage.cache_read_reported);
}

#[test]
fn test_merge_codex_reported_from_body_accumulates_partial_and_ignores_empty_usage() {
    let mut observed = TokenUsage::default();
    observed.merge_codex_reported_from_body(&json!({
        "usage": {
            "prompt_tokens": 500,
            "prompt_tokens_details": { "cached_tokens": 200 }
        }
    }));
    observed.merge_codex_reported_from_body(&json!({
        "usage": { "completion_tokens": 40 }
    }));
    observed.merge_codex_reported_from_body(&json!({
        "usage": {}
    }));
    assert!(observed.input_reported);
    assert!(observed.output_reported);
    assert!(observed.cache_read_reported);
    assert!(!observed.cache_creation_reported);
}

#[test]
fn from_openai_stream_events_skips_trailing_empty_usage_object() {
    // 复现 5D：有效 usage 之后出现尾部空 `usage: {}` 不得导致整个响应归零
    let events = vec![
        json!({
            "id": "chatcmpl-5d",
            "model": "gpt-4o",
            "choices": [{"delta": {"content": "hello"}}],
            "usage": null
        }),
        json!({
            "id": "chatcmpl-5d",
            "model": "gpt-4o",
            "choices": [],
            "usage": {
                "prompt_tokens": 120,
                "completion_tokens": 45,
                "prompt_tokens_details": { "cached_tokens": 30 }
            }
        }),
        json!({
            "choices": [],
            "usage": {}
        }),
    ];

    let usage = TokenUsage::from_openai_stream_events(&events)
        .expect("trailing empty usage object must not drop earlier valid usage");
    assert_eq!(usage.input_tokens, 120);
    assert_eq!(usage.output_tokens, 45);
    assert_eq!(usage.cache_read_tokens, 30);
    assert!(usage.cache_read_reported);
    assert_eq!(usage.model.as_deref(), Some("gpt-4o"));
    assert_eq!(usage.message_id.as_deref(), Some("chatcmpl-5d"));
}

#[test]
fn gemini_thoughts_only_usage_is_partial_across_observer_response_and_stream() {
    use std::sync::atomic::AtomicU8;
    use std::sync::Arc;

    // 1) 仅有 thoughtsTokenCount（缺 candidatesTokenCount 与 totalTokenCount）：保留 50 token 但 output_reported=false
    let thoughts_only_body = json!({
        "modelVersion": "gemini-2.5-pro",
        "candidates": [{"content": {"parts": [{"text": "visible answer"}]}}],
        "usageMetadata": {
            "promptTokenCount": 1000,
            "cachedContentTokenCount": 0,
            "thoughtsTokenCount": 50
        }
    });
    let resp_partial = TokenUsage::from_gemini_response(&thoughts_only_body).unwrap();
    assert_eq!(resp_partial.input_tokens, 1000);
    assert_eq!(resp_partial.output_tokens, 50);
    assert!(resp_partial.input_reported);
    assert!(
        !resp_partial.output_reported,
        "Pass-14 P1 #2: 仅 thoughtsTokenCount 不得标记完整输出"
    );

    let obs_flags = Arc::new(AtomicU8::new(0));
    let observer = ReportedTokenObserver(Some(obs_flags));
    observer.observe_gemini(&thoughts_only_body["usageMetadata"]);
    let mut observed_u = TokenUsage::default();
    observer.apply(&mut observed_u);
    assert!(observed_u.input_reported);
    assert!(!observed_u.output_reported);

    let stream_partial = TokenUsage::from_gemini_stream_chunks(&[thoughts_only_body]).unwrap();
    assert_eq!(stream_partial.output_tokens, 50);
    assert!(!stream_partial.output_reported);

    // 2) 显式 candidatesTokenCount = 0 正向对照：输出证据完整（output_reported = true）
    let explicit_zero_cand = json!({
        "modelVersion": "gemini-2.5-pro",
        "usageMetadata": {
            "promptTokenCount": 1000,
            "cachedContentTokenCount": 0,
            "candidatesTokenCount": 0,
            "thoughtsTokenCount": 50
        }
    });
    let resp_zero_cand = TokenUsage::from_gemini_response(&explicit_zero_cand).unwrap();
    assert_eq!(resp_zero_cand.output_tokens, 50);
    assert!(resp_zero_cand.output_reported);

    let obs_zero = ReportedTokenObserver(Some(Arc::new(AtomicU8::new(0))));
    obs_zero.observe_gemini(&explicit_zero_cand["usageMetadata"]);
    let mut obs_zero_u = TokenUsage::default();
    obs_zero.apply(&mut obs_zero_u);
    assert!(obs_zero_u.output_reported);

    let stream_zero_cand = TokenUsage::from_gemini_stream_chunks(&[explicit_zero_cand]).unwrap();
    assert_eq!(stream_zero_cand.output_tokens, 50);
    assert!(stream_zero_cand.output_reported);

    // 3) 可用 totalTokenCount - promptTokenCount 正向对照（以及 total=0 占位负向对照）
    let usable_total = json!({
        "usageMetadata": { "promptTokenCount": 1000, "totalTokenCount": 1080 }
    });
    let resp_total = TokenUsage::from_gemini_response(&usable_total).unwrap();
    assert_eq!(resp_total.output_tokens, 80);
    assert!(resp_total.output_reported);

    let placeholder_zero_total = json!({
        "usageMetadata": {
            "promptTokenCount": 1000,
            "thoughtsTokenCount": 50,
            "totalTokenCount": 0
        }
    });
    let resp_placeholder = TokenUsage::from_gemini_response(&placeholder_zero_total).unwrap();
    assert_eq!(resp_placeholder.output_tokens, 50);
    assert!(!resp_placeholder.output_reported);
}
