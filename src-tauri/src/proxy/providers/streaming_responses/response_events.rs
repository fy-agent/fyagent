use super::*;

#[inline]
pub(super) fn response_object_from_event(data: &Value) -> &Value {
    data.get("response").unwrap_or(data)
}

pub(super) fn anthropic_sse(event_name: &str, payload: &Value) -> Bytes {
    Bytes::from(format!(
        "event: {event_name}\ndata: {}\n\n",
        serde_json::to_string(payload).unwrap_or_default()
    ))
}

pub(super) fn responses_error_details(data: &Value, fallback: &str) -> (String, String) {
    let response = response_object_from_event(data);
    let error = response.get("error").unwrap_or(response);
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| error.as_str())
        .filter(|message| !message.trim().is_empty())
        .unwrap_or(fallback)
        .to_string();
    let error_type = error
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| error.get("code").and_then(Value::as_str))
        .unwrap_or("upstream_error")
        .to_string();
    (message, error_type)
}

pub(super) fn anthropic_error_sse(message: &str, error_type: &str) -> Bytes {
    anthropic_sse(
        "error",
        &json!({
            "type": "error",
            "error": {"type": error_type, "message": message}
        }),
    )
}

pub(super) fn anthropic_ping_sse() -> Bytes {
    anthropic_sse("ping", &json!({"type": "ping"}))
}

pub(super) const UNPROCESSED_REJECTION_MESSAGE: &str =
    "Upstream rejected the request before processing it \
(terminal response.incomplete reported max_output_tokens with zero input/output usage). Real \
output-token truncation reports non-zero usage, so this is a request rejection — commonly caused \
by a tool schema the upstream refuses (e.g. a `pattern` regex with nested quantifiers), not by \
hitting the output-token limit.";

/// A terminal `incomplete` response that reports zero input and output usage
/// never ran on the upstream: genuine max-output-token truncation always
/// reports non-zero usage. The ChatGPT Codex backend produces exactly this
/// terminal (with `incomplete_details.reason = "max_output_tokens"`) when it
/// refuses a request before processing it, e.g. over a tool schema `pattern`
/// regex with nested quantifiers. Mapping such a terminal to
/// `stop_reason: "max_tokens"` makes clients report an output-token limit that
/// was never hit, so callers should surface it as an upstream error instead.
pub(super) fn is_unprocessed_max_output_rejection(
    response_obj: &Value,
    status: Option<&str>,
) -> bool {
    if status != Some("incomplete") {
        return false;
    }
    if !matches!(
        response_obj
            .pointer("/incomplete_details/reason")
            .and_then(Value::as_str),
        Some("max_output_tokens") | Some("max_tokens") | None
    ) {
        return false;
    }
    response_obj
        .pointer("/usage/input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        == 0
        && response_obj
            .pointer("/usage/output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            == 0
}

/// Convert a compatible gateway's non-streaming Responses JSON into a complete
/// Anthropic SSE lifecycle. This is used when the client requested streaming but
/// the upstream ignored `stream:true` and returned `application/json`.
pub(super) fn responses_json_to_anthropic_sse(
    body: Value,
    hosted_web_search_name: Option<&str>,
    max_web_search_uses: Option<u64>,
) -> Vec<Bytes> {
    // Zero-usage incomplete terminals are request rejections, not truncation;
    // decide before `body` is consumed by the conversion below.
    let unprocessed_rejection =
        is_unprocessed_max_output_rejection(&body, body.get("status").and_then(Value::as_str));
    let message = match responses_to_anthropic_with_web_search_options(
        body,
        hosted_web_search_name,
        max_web_search_uses,
    ) {
        Ok(message) => message,
        Err(error) => {
            return vec![anthropic_error_sse(
                &error.to_string(),
                "response_transform_error",
            )]
        }
    };

    let usage = message.get("usage").cloned().unwrap_or_else(|| json!({}));
    let mut start_usage = usage.clone();
    start_usage["output_tokens"] = json!(0);
    let mut events = vec![anthropic_sse(
        "message_start",
        &json!({
            "type": "message_start",
            "message": {
                "id": message.get("id").cloned().unwrap_or_else(|| json!("")),
                "type": "message",
                "role": "assistant",
                "model": message.get("model").cloned().unwrap_or_else(|| json!("")),
                "usage": start_usage
            }
        }),
    )];

    if let Some(content) = message.get("content").and_then(Value::as_array) {
        for (index, block) in content.iter().enumerate() {
            let index = index as u64;
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    events.push(anthropic_sse(
                        "content_block_start",
                        &json!({"type":"content_block_start","index":index,"content_block":{"type":"text","text":""}}),
                    ));
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        if !text.is_empty() {
                            events.push(anthropic_sse(
                                "content_block_delta",
                                &json!({"type":"content_block_delta","index":index,"delta":{"type":"text_delta","text":text}}),
                            ));
                        }
                    }
                    events.push(anthropic_sse(
                        "content_block_stop",
                        &json!({"type":"content_block_stop","index":index}),
                    ));
                }
                Some("tool_use") => {
                    events.push(anthropic_sse(
                        "content_block_start",
                        &json!({
                            "type":"content_block_start",
                            "index":index,
                            "content_block":{
                                "type":"tool_use",
                                "id":block.get("id").cloned().unwrap_or_else(|| json!("")),
                                "name":block.get("name").cloned().unwrap_or_else(|| json!("")),
                                "input":{}
                            }
                        }),
                    ));
                    let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                    events.push(anthropic_sse(
                        "content_block_delta",
                        &json!({
                            "type":"content_block_delta",
                            "index":index,
                            "delta":{"type":"input_json_delta","partial_json":serde_json::to_string(&input).unwrap_or_else(|_| "{}".to_string())}
                        }),
                    ));
                    events.push(anthropic_sse(
                        "content_block_stop",
                        &json!({"type":"content_block_stop","index":index}),
                    ));
                }
                Some("server_tool_use") => {
                    events.push(anthropic_sse(
                        "content_block_start",
                        &json!({
                            "type":"content_block_start",
                            "index":index,
                            "content_block":{
                                "type":"server_tool_use",
                                "id":block.get("id").cloned().unwrap_or_else(|| json!("")),
                                "name":block.get("name").cloned().unwrap_or_else(|| json!("web_search")),
                                "input":{},
                                "caller":{"type":"direct"}
                            }
                        }),
                    ));
                    let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                    events.push(anthropic_sse(
                        "content_block_delta",
                        &json!({
                            "type":"content_block_delta",
                            "index":index,
                            "delta":{
                                "type":"input_json_delta",
                                "partial_json":serde_json::to_string(&input).unwrap_or_else(|_| "{}".to_string())
                            }
                        }),
                    ));
                    events.push(anthropic_sse(
                        "content_block_stop",
                        &json!({"type":"content_block_stop","index":index}),
                    ));
                }
                Some("web_search_tool_result") => {
                    events.push(anthropic_sse(
                        "content_block_start",
                        &json!({
                            "type":"content_block_start",
                            "index":index,
                            "content_block":block
                        }),
                    ));
                    events.push(anthropic_sse(
                        "content_block_stop",
                        &json!({"type":"content_block_stop","index":index}),
                    ));
                }
                Some("thinking") => {
                    events.push(anthropic_sse(
                        "content_block_start",
                        &json!({"type":"content_block_start","index":index,"content_block":{"type":"thinking","thinking":""}}),
                    ));
                    if let Some(thinking) = block.get("thinking").and_then(Value::as_str) {
                        if !thinking.is_empty() {
                            events.push(anthropic_sse(
                                "content_block_delta",
                                &json!({"type":"content_block_delta","index":index,"delta":{"type":"thinking_delta","thinking":thinking}}),
                            ));
                        }
                    }
                    if let Some(signature) = block.get("signature").and_then(Value::as_str) {
                        if !signature.is_empty() {
                            events.push(anthropic_sse(
                                "content_block_delta",
                                &json!({"type":"content_block_delta","index":index,"delta":{"type":"signature_delta","signature":signature}}),
                            ));
                        }
                    }
                    events.push(anthropic_sse(
                        "content_block_stop",
                        &json!({"type":"content_block_stop","index":index}),
                    ));
                }
                Some("redacted_thinking") => {
                    events.push(anthropic_sse(
                        "content_block_start",
                        &json!({"type":"content_block_start","index":index,"content_block":block}),
                    ));
                    events.push(anthropic_sse(
                        "content_block_stop",
                        &json!({"type":"content_block_stop","index":index}),
                    ));
                }
                _ => {}
            }
        }
    }

    if unprocessed_rejection
        && message
            .get("content")
            .and_then(Value::as_array)
            .is_none_or(|content| content.is_empty())
    {
        log::warn!(
            "[Claude/Responses] terminal incomplete with zero usage and no content; \
emitting api_error for the unprocessed upstream rejection instead of max_tokens"
        );
        events.push(anthropic_error_sse(
            UNPROCESSED_REJECTION_MESSAGE,
            "api_error",
        ));
        return events;
    }

    events.push(anthropic_sse(
        "message_delta",
        &json!({
            "type":"message_delta",
            "delta":{
                "stop_reason":message.get("stop_reason").cloned().unwrap_or(Value::Null),
                "stop_sequence":null
            },
            "usage":usage
        }),
    ));
    events.push(anthropic_sse(
        "message_stop",
        &json!({"type":"message_stop"}),
    ));
    events
}

pub(super) fn text_block_events(index: u32, text: &str) -> [Bytes; 3] {
    [
        anthropic_sse(
            "content_block_start",
            &json!({
                "type":"content_block_start",
                "index":index,
                "content_block":{"type":"text","text":""}
            }),
        ),
        anthropic_sse(
            "content_block_delta",
            &json!({
                "type":"content_block_delta",
                "index":index,
                "delta":{"type":"text_delta","text":text}
            }),
        ),
        anthropic_sse(
            "content_block_stop",
            &json!({"type":"content_block_stop","index":index}),
        ),
    ]
}
