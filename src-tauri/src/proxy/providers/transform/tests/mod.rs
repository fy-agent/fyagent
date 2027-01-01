#![cfg(test)]
use super::*;

fn chat_response_with_content(content: Value) -> Value {
    json!({
        "id": "chatcmpl-think",
        "object": "chat.completion",
        "model": "deepseek-v4.1-flash",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": content},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
    })
}

fn run_tool_choice(value: Value) -> Value {
    let input = json!({
        "model": "gpt-4o",
        "messages": [{"role": "user", "content": "Hello"}],
        "tools": [{
            "name": "search",
            "description": "search the web",
            "input_schema": {"type": "object", "properties": {}}
        }],
        "tool_choice": value,
    });
    anthropic_to_openai(input).unwrap()["tool_choice"].clone()
}

mod anthropic;
mod output;
