use super::*;

// ===== P3: forwarder 层 media 开关回归测试 =====
// 验证 gate 在 forwarder 这一层的"接线"，而非 media_sanitizer 纯函数本身。

fn forwarder_with_rectifier(config: RectifierConfig) -> RequestForwarder {
    let mut fwd = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    fwd.rectifier_config = config;
    fwd
}

fn provider_with_settings(settings_config: Value) -> Provider {
    let mut p = test_provider_with_type(Some("anthropic"));
    p.settings_config = settings_config;
    p
}

fn body_with_codex_input_image(model: &str) -> Value {
    json!({
        "model": model,
        "input": [{
            "role": "user",
            "content": [
                { "type": "input_image", "image_url": "data:image/png;base64,abc" }
            ]
        }]
    })
}

fn body_with_codex_tool_output_image(stringified: bool) -> Value {
    let output = json!({
        "content": [{
            "type": "input_image",
            "image_url": "data:image/png;base64,TOOL_OUTPUT_SENTINEL"
        }]
    });
    json!({
        "model": "any-model",
        "input": [{
            "type": "function_call_output",
            "call_id": "call_1",
            "output": if stringified {
                Value::String(output.to_string())
            } else {
                output
            }
        }]
    })
}

fn body_with_stringified_chat_tool_image() -> Value {
    let content = json!({
        "content": [{
            "type": "image",
            "mimeType": "image/png",
            "data": "CHAT_TOOL_SENTINEL"
        }]
    })
    .to_string();
    json!({
        "model": "any-model",
        "messages": [{
            "role": "tool",
            "tool_call_id": "call_1",
            "content": content
        }]
    })
}

fn body_with_gemini_image() -> Value {
    json!({
        "contents": [{
            "role": "user",
            "parts": [{
                "inlineData": {
                    "mimeType": "image/png",
                    "data": "GEMINI_SENTINEL"
                }
            }]
        }]
    })
}

fn image_unsupported_error() -> ProxyError {
    ProxyError::UpstreamError {
        status: 400,
        body: Some(
            r#"{"error":{"message":"This model does not support image input"}}"#.to_string(),
        ),
    }
}
#[test]
fn prevention_replaces_when_all_switches_on_and_model_in_heuristic_list() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());
    let provider = provider_with_settings(json!({}));
    let mut body = body_with_image("qwen3-coder-plus");

    let replaced = fwd.apply_media_prevention(&mut body, &provider);

    assert_eq!(replaced, 1, "默认全开 + 名单内模型应预替换");
    assert_eq!(body["messages"][0]["content"][0]["type"], "text");
}

#[test]
fn prevention_skipped_when_media_fallback_off() {
    // 关闭 request_media_fallback：即使名单命中也不预替换。
    let fwd = forwarder_with_rectifier(RectifierConfig {
        request_media_fallback: false,
        ..RectifierConfig::default()
    });
    let provider = provider_with_settings(json!({}));
    let mut body = body_with_image("qwen3-coder-plus");

    let replaced = fwd.apply_media_prevention(&mut body, &provider);

    assert_eq!(replaced, 0);
    assert_eq!(body["messages"][0]["content"][0]["type"], "image");
}

#[test]
fn prevention_skipped_when_master_switch_off() {
    let fwd = forwarder_with_rectifier(RectifierConfig {
        enabled: false,
        ..RectifierConfig::default()
    });
    let provider = provider_with_settings(json!({}));
    let mut body = body_with_image("qwen3-coder-plus");

    assert_eq!(fwd.apply_media_prevention(&mut body, &provider), 0);
    assert_eq!(body["messages"][0]["content"][0]["type"], "image");
}

#[test]
fn prevention_heuristic_off_skips_list_but_keeps_explicit_text_only() {
    // 关闭 request_media_heuristic：名单预测失效，但显式声明 text-only 仍预替换。
    let fwd = forwarder_with_rectifier(RectifierConfig {
        request_media_heuristic: false,
        ..RectifierConfig::default()
    });

    // (a) 名单内模型、无显式声明 → 不再预替换
    let bare_provider = provider_with_settings(json!({}));
    let mut list_body = body_with_image("qwen3-coder-plus");
    assert_eq!(
        fwd.apply_media_prevention(&mut list_body, &bare_provider),
        0,
        "heuristic 关闭后名单模型不应被预替换"
    );
    assert_eq!(list_body["messages"][0]["content"][0]["type"], "image");

    // (b) 显式声明 text-only → 仍预替换（声明驱动，不受 heuristic 开关影响）
    let declared_provider = provider_with_settings(json!({
        "models": [ { "id": "some-text-model", "input": ["text"] } ]
    }));
    let mut declared_body = body_with_image("some-text-model");
    assert_eq!(
        fwd.apply_media_prevention(&mut declared_body, &declared_provider),
        1,
        "显式 text-only 即使关闭 heuristic 也应预替换"
    );
    assert_eq!(declared_body["messages"][0]["content"][0]["type"], "text");
}

#[test]
fn reactive_triggers_when_all_switches_on() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());
    let body = body_with_image("any-model");
    assert!(fwd.media_retry_should_trigger("Claude", false, &body, &image_unsupported_error()));
}

#[test]
fn reactive_triggers_for_codex_image_url_deserialize_errors() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());
    let body = body_with_codex_input_image("deepseek-v4-flash");
    let error = ProxyError::UpstreamError {
        status: 400,
        body: Some(
            r#"{"error":{"message":"Failed to deserialize the JSON body into the target type: messages[11]: unknown variant image_url, expected text"}}"#
                .to_string(),
        ),
    };

    assert!(fwd.media_retry_should_trigger("Codex", false, &body, &error));
}

#[test]
fn reactive_triggers_for_structured_and_stringified_codex_tool_images() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());

    for stringified in [false, true] {
        let body = body_with_codex_tool_output_image(stringified);
        assert!(
            fwd.media_retry_should_trigger("Codex", false, &body, &image_unsupported_error()),
            "tool-output image should trigger retry (stringified={stringified})"
        );
    }
}

#[test]
fn reactive_triggers_for_chat_tool_and_gemini_images() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());

    assert!(fwd.media_retry_should_trigger(
        "Claude",
        false,
        &body_with_stringified_chat_tool_image(),
        &image_unsupported_error()
    ));
    assert!(fwd.media_retry_should_trigger(
        "Claude",
        false,
        &body_with_gemini_image(),
        &image_unsupported_error()
    ));
}

#[test]
fn reactive_does_not_treat_context_limit_as_image_rejection() {
    let fwd = forwarder_with_rectifier(RectifierConfig::default());
    let body = body_with_codex_tool_output_image(false);
    let context_error = ProxyError::UpstreamError {
        status: 400,
        body: Some(r#"{"error":{"message":"maximum context length exceeded"}}"#.to_string()),
    };

    assert!(!fwd.media_retry_should_trigger("Codex", false, &body, &context_error));
}

#[test]
fn reactive_skipped_when_media_fallback_off() {
    // 关闭 request_media_fallback：上游报图片错误也不触发兜底重试。
    let fwd = forwarder_with_rectifier(RectifierConfig {
        request_media_fallback: false,
        ..RectifierConfig::default()
    });
    let body = body_with_image("any-model");
    assert!(!fwd.media_retry_should_trigger("Claude", false, &body, &image_unsupported_error()));
}

#[test]
fn reactive_skipped_when_master_switch_off() {
    let fwd = forwarder_with_rectifier(RectifierConfig {
        enabled: false,
        ..RectifierConfig::default()
    });
    let body = body_with_image("any-model");
    assert!(!fwd.media_retry_should_trigger("Claude", false, &body, &image_unsupported_error()));
}

#[test]
fn reactive_unaffected_by_heuristic_switch() {
    // 关闭 request_media_heuristic 不影响反应式兜底——它是上游实测错误后的恢复，不是预测。
    let fwd = forwarder_with_rectifier(RectifierConfig {
        request_media_heuristic: false,
        ..RectifierConfig::default()
    });
    let body = body_with_image("any-model");
    assert!(fwd.media_retry_should_trigger("Claude", false, &body, &image_unsupported_error()));
}
