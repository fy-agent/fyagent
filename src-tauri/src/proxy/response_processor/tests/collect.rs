#![cfg(test)]
use super::*;

#[tokio::test]
async fn should_collect_captures_id_and_model_independently_in_either_order() {
    for id_first in [true, false] {
        let captured_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let cb = captured_events.clone();
        let collector = SseUsageCollector::new(
            std::time::Instant::now(),
            Some(super::super::super::handler_config::codex_stream_usage_event_filter),
            move |events, _| {
                *cb.lock().unwrap() = events;
            },
        );

        let id_only = r#"{"id":"cmpl-split","choices":[{"delta":{"content":"a"}}],"usage":null}"#;
        let model_only =
            r#"{"model":"gpt-4o-mini","choices":[{"delta":{"content":"b"}}],"usage":null}"#;
        let both_null = r#"{"id":"cmpl-split","model":"gpt-4o-mini","choices":[{"delta":{"content":"c"}}],"usage":null}"#;
        let final_usage = r#"{"choices":[],"usage":{"prompt_tokens":80,"completion_tokens":20}}"#;

        let (first, second) = if id_first {
            (id_only, model_only)
        } else {
            (model_only, id_only)
        };

        assert!(
            collector.should_collect(first),
            "first partial metadata chunk must pass (id_first={id_first})"
        );
        collector.push(serde_json::from_str(first).unwrap()).await;

        assert!(
            collector.should_collect(second),
            "second complementary metadata chunk must NOT be suppressed (id_first={id_first})"
        );
        collector.push(serde_json::from_str(second).unwrap()).await;

        // 两者都捕获完成后，后续 null-usage 块才被快速过滤
        assert!(!collector.should_collect(both_null));
        assert!(collector.should_collect(final_usage));
        collector
            .push(serde_json::from_str(final_usage).unwrap())
            .await;
        collector.finish().await;

        let events = captured_events.lock().unwrap().clone();
        let parsed = TokenUsage::from_openai_stream_events(&events).unwrap();
        assert_eq!(parsed.message_id.as_deref(), Some("cmpl-split"));
        assert_eq!(parsed.model.as_deref(), Some("gpt-4o-mini"));
        assert_eq!((parsed.input_tokens, parsed.output_tokens), (80, 20));
    }
}

#[tokio::test]
async fn responses_completed_sparse_repeat_preserves_prior_measured_usage() {
    let captured_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let cb = captured_events.clone();
    let collector = SseUsageCollector::new(
        std::time::Instant::now(),
        Some(super::super::super::handler_config::codex_stream_usage_event_filter),
        move |events, _| {
            *cb.lock().unwrap() = events;
        },
    );

    collector
        .push(serde_json::json!({
            "type": "response.completed",
            "response": {
                "id": "resp-p23",
                "model": "gpt-5.4",
                "usage": {
                    "input_tokens": 120,
                    "output_tokens": 45,
                    "input_tokens_details": { "cached_tokens": 30 }
                }
            }
        }))
        .await;
    // 重复的空 usage / null usage response.completed 不得擦除先前有效用量
    collector
        .push(serde_json::json!({
            "type": "response.completed",
            "response": {
                "id": "resp-p23",
                "usage": {}
            }
        }))
        .await;
    collector
        .push(serde_json::json!({
            "type": "response.completed",
            "response": {
                "id": "resp-p23",
                "usage": null
            }
        }))
        .await;
    collector.finish().await;

    let events = captured_events.lock().unwrap().clone();
    let parsed = TokenUsage::from_codex_stream_events_auto(&events)
        .expect("sparse repeated response.completed must not erase measured usage");
    assert_eq!(parsed.input_tokens, 120);
    assert_eq!(parsed.output_tokens, 45);
    assert_eq!(parsed.cache_read_tokens, 30);
    assert!(parsed.cache_read_reported);
    assert_eq!(parsed.message_id.as_deref(), Some("resp-p23"));
    assert_eq!(parsed.model.as_deref(), Some("gpt-5.4"));
}

#[tokio::test]
async fn claude_collector_preserves_positive_output_across_trailing_zero_placeholder_delta() {
    let captured_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let cb = captured_events.clone();
    let collector = SseUsageCollector::new(
        std::time::Instant::now(),
        Some(super::super::super::handler_config::claude_stream_usage_event_filter),
        move |events, _| {
            *cb.lock().unwrap() = events;
        },
    );

    collector
        .push(serde_json::json!({
            "type": "message_start",
            "message": {
                "id": "msg-p24",
                "model": "claude-sonnet-4-5",
                "usage": { "input_tokens": 1000, "output_tokens": 1 }
            }
        }))
        .await;
    collector
        .push(serde_json::json!({
            "type": "message_delta",
            "usage": { "output_tokens": 200 }
        }))
        .await;
    // 尾块占位 output_tokens: 0 不得覆写已观测到的 200
    collector
        .push(serde_json::json!({
            "type": "message_delta",
            "usage": { "output_tokens": 0 }
        }))
        .await;
    collector.finish().await;

    let events = captured_events.lock().unwrap().clone();
    let parsed = TokenUsage::from_claude_stream_events(&events)
        .expect("native Claude collector must preserve 1000/200");
    assert_eq!(parsed.input_tokens, 1000);
    assert_eq!(parsed.output_tokens, 200);
    assert_eq!(parsed.message_id.as_deref(), Some("msg-p24"));
    assert_eq!(parsed.model.as_deref(), Some("claude-sonnet-4-5"));
}
