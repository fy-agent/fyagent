#![cfg(test)]
use super::*;

use base64::{engine::general_purpose::STANDARD, Engine as _};

fn large_test_image_data_url() -> String {
    let bytes = b"FYAGENT_TOOL_MEDIA_SENTINEL".repeat(400);
    format!("data:image/png;base64,{}", STANDARD.encode(bytes))
}

fn message_roles(result: &Value) -> Vec<&str> {
    result["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message.get("role").and_then(Value::as_str))
        .collect()
}

fn test_function_call(call_id: &str) -> Value {
    json!({
        "type": "function_call",
        "call_id": call_id,
        "name": "view_image",
        "arguments": "{}"
    })
}

fn test_function_output(call_id: &str, output: Value) -> Value {
    json!({
        "type": "function_call_output",
        "call_id": call_id,
        "output": output
    })
}

fn convert_test_input(items: Vec<Value>) -> Value {
    responses_to_chat_completions(json!({
        "model": "kimi-k3",
        "input": items
    }))
    .unwrap()
}

fn result_messages(result: &Value) -> &[Value] {
    result["messages"].as_array().unwrap()
}

mod chat;
mod responses;
mod responses_cases;
mod responses_request;
mod responses_request_cases;
