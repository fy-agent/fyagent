#![cfg(test)]
use super::*;

#[test]
fn test_anthropic_to_responses_codex_oauth_preserves_existing_include() {
    // 客户端预置了 include：union 保留原有项 + 添加 marker，不重复
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}],
        "include": ["something.else", "reasoning.encrypted_content"]
    });

    let result = anthropic_to_responses(input, None, true, true).unwrap();
    let includes = result["include"]
        .as_array()
        .expect("include should be array");

    // 原有项必须保留
    assert!(includes
        .iter()
        .any(|v| v.as_str() == Some("something.else")));
    // marker 必须存在
    assert!(includes
        .iter()
        .any(|v| v.as_str() == Some("reasoning.encrypted_content")));
    // 不重复：marker 只出现一次
    let marker_count = includes
        .iter()
        .filter(|v| v.as_str() == Some("reasoning.encrypted_content"))
        .count();
    assert_eq!(marker_count, 1, "marker 不应被重复添加（idempotent 失败）");
}

#[test]
fn test_anthropic_to_responses_codex_oauth_fast_mode_can_be_disabled() {
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, true, false).unwrap();

    assert_eq!(result["store"], json!(false));
    assert!(result.get("service_tier").is_none());
    assert_eq!(result["include"], json!(["reasoning.encrypted_content"]));
}

#[test]
fn test_anthropic_to_responses_codex_oauth_strips_max_output_tokens() {
    // ChatGPT Plus/Pro 反代不接受 max_output_tokens（OpenAI 官方 codex-rs 的
    // ResponsesApiRequest 结构体里也没有这个字段），必须删除，否则服务端 400：
    // "Unsupported parameter: max_output_tokens"
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, true, true).unwrap();

    assert!(
        result.get("max_output_tokens").is_none(),
        "Codex OAuth 路径必须删除 max_output_tokens"
    );
}

#[test]
fn test_anthropic_to_responses_non_codex_keeps_max_output_tokens() {
    // 回归护栏：非 Codex OAuth 路径必须保留 max_output_tokens
    // —— OpenAI 付费 Responses API / Azure 等仍然依赖这个字段
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();

    assert_eq!(result["max_output_tokens"], json!(1024));
}

#[test]
fn test_anthropic_to_responses_clamps_sub_floor_max_tokens() {
    // Responses API 拒绝 max_output_tokens < 16（"The number must be >= 16"）。
    // Claude Desktop 的模型可用性探测发 max_tokens=1，原样转发会让整个
    // 探测请求 400，客户端因此判定"配置的模型不可用"（#7103）。
    for budget in [1u64, 8, 15] {
        let input = json!({
            "model": "claude-haiku-4-5",
            "max_tokens": budget,
            "messages": [{"role": "user", "content": "ping"}]
        });
        let result = anthropic_to_responses(input, None, false, false).unwrap();
        assert_eq!(result["max_output_tokens"], json!(16));
    }

    // 下限本身与正常预算保持原样
    for budget in [16u64, 1024] {
        let input = json!({
            "model": "claude-haiku-4-5",
            "max_tokens": budget,
            "messages": [{"role": "user", "content": "ping"}]
        });
        let result = anthropic_to_responses(input, None, false, false).unwrap();
        assert_eq!(result["max_output_tokens"], json!(budget));
    }

    // 0 与非整数不抬升：保持既有透传语义，把非法值留给上游裁决
    for raw in [json!(0), json!("16"), json!(12.5)] {
        let input = json!({
            "model": "claude-haiku-4-5",
            "max_tokens": raw,
            "messages": [{"role": "user", "content": "ping"}]
        });
        let result = anthropic_to_responses(input, None, false, false).unwrap();
        assert_eq!(result["max_output_tokens"], raw);
    }
}

// ==================== 第二轮：P0 + P1 字段对齐 ====================

#[test]
fn test_codex_oauth_strips_temperature() {
    // P0: ChatGPT 反代不接受 temperature
    // 依据：OpenAI 官方 codex-rs 的 ResponsesApiRequest 结构体根本没有这个字段
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "temperature": 0.7,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, true, true).unwrap();

    assert!(
        result.get("temperature").is_none(),
        "Codex OAuth 路径必须删除 temperature"
    );
}

#[test]
fn test_codex_oauth_strips_top_p() {
    // P0: ChatGPT 反代不接受 top_p
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "top_p": 0.9,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, true, true).unwrap();

    assert!(
        result.get("top_p").is_none(),
        "Codex OAuth 路径必须删除 top_p"
    );
}

#[test]
fn test_codex_oauth_defaults_required_fields_when_absent() {
    // P1: 极简输入（无 system / 无 tools / 无 stream），断言四个必填字段都被注入默认值
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, true, true).unwrap();

    assert_eq!(
        result["instructions"],
        json!(""),
        "instructions 缺失时应兜底为空字符串"
    );
    assert_eq!(result["tools"], json!([]), "tools 缺失时应兜底为空数组");
    assert_eq!(
        result["parallel_tool_calls"],
        json!(true),
        "parallel_tool_calls 应默认允许并行工具调用"
    );
    assert_eq!(result["stream"], json!(true), "stream 应被强制设为 true");
}

#[test]
fn test_codex_oauth_maps_anthropic_parallel_tool_choice() {
    let enabled = anthropic_to_responses(
        json!({
            "model": "gpt-5.6-sol",
            "tools": [{
                "name": "read_file",
                "input_schema": {"type": "object"}
            }],
            "tool_choice": {
                "type": "auto",
                "disable_parallel_tool_use": false
            },
            "messages": [{"role": "user", "content": "Read both files"}]
        }),
        None,
        true,
        true,
    )
    .unwrap();
    assert_eq!(enabled["parallel_tool_calls"], json!(true));

    let disabled = anthropic_to_responses(
        json!({
            "model": "gpt-5.6-sol",
            "tools": [{
                "name": "read_file",
                "input_schema": {"type": "object"}
            }],
            "tool_choice": {
                "type": "auto",
                "disable_parallel_tool_use": true
            },
            "messages": [{"role": "user", "content": "Read one file"}]
        }),
        None,
        true,
        true,
    )
    .unwrap();
    assert_eq!(disabled["parallel_tool_calls"], json!(false));
}

#[test]
fn test_codex_oauth_preserves_existing_instructions_and_tools() {
    // P1: 客户端送了 system 和 tools，应保留原值，不被默认值覆盖
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "system": "You are a helpful assistant",
        "tools": [{
            "name": "get_weather",
            "description": "Get weather",
            "input_schema": {
                "type": "object",
                "properties": {"city": {"type": "string"}}
            }
        }],
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, true, true).unwrap();

    assert_eq!(
        result["instructions"],
        json!("You are a helpful assistant"),
        "client 已送的 instructions 必须保留"
    );

    let tools = result["tools"].as_array().expect("tools 应为数组");
    assert_eq!(tools.len(), 1, "client 已送的 tools 必须保留");
    assert_eq!(tools[0]["name"], json!("get_weather"));
}

#[test]
fn test_codex_oauth_forces_stream_true_even_when_client_sends_false() {
    // 即使客户端误传 stream:false，也要强制覆盖为 true
    // 依据：fyagent SSE 解析层只支持流式响应
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "stream": false,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, true, true).unwrap();

    assert_eq!(
        result["stream"],
        json!(true),
        "Codex OAuth 路径下 stream 必须强制为 true"
    );
}

#[test]
fn test_non_codex_keeps_temperature_and_top_p() {
    // 回归护栏：非 Codex OAuth 路径必须保留 temperature/top_p
    // —— 防止 P0 删除逻辑误扩散到 OpenRouter / Azure / 付费 OpenAI 路径
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "temperature": 0.7,
        "top_p": 0.9,
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();

    assert_eq!(result["temperature"], json!(0.7));
    assert_eq!(result["top_p"], json!(0.9));
}

#[test]
fn test_non_codex_does_not_inject_default_required_fields() {
    // 回归护栏：非 Codex OAuth 路径不应被 P1 默认值污染
    // —— OpenRouter / Azure / 付费 OpenAI 等保持原有"条件写入"语义
    let input = json!({
        "model": "gpt-5-codex",
        "max_tokens": 1024,
        "tool_choice": {
            "type": "auto",
            "disable_parallel_tool_use": false
        },
        "messages": [{"role": "user", "content": "Hello"}]
    });

    let result = anthropic_to_responses(input, None, false, false).unwrap();

    assert!(
        result.get("parallel_tool_calls").is_none(),
        "非 Codex OAuth 路径不应注入 parallel_tool_calls"
    );
    assert!(
        result.get("stream").is_none(),
        "非 Codex OAuth 路径不应注入 stream"
    );
    // instructions 和 tools 因为客户端没送，所以不应出现
    assert!(
        result.get("instructions").is_none(),
        "非 Codex OAuth 路径下 instructions 在客户端未送时不应被注入"
    );
    assert!(
        result.get("tools").is_none(),
        "非 Codex OAuth 路径下 tools 在客户端未送时不应被注入"
    );
}

// ==================== Usage Field Robustness Tests ====================

#[test]
fn test_build_usage_from_null_parameter() {
    let result = build_anthropic_usage_from_responses(None);
    assert_eq!(result["input_tokens"], json!(0));
    assert_eq!(result["output_tokens"], json!(0));
}

#[test]
fn test_build_usage_from_null_json_value() {
    let result = build_anthropic_usage_from_responses(Some(&json!(null)));
    assert_eq!(result["input_tokens"], json!(0));
    assert_eq!(result["output_tokens"], json!(0));
}

#[test]
fn test_build_usage_from_empty_object() {
    let result = build_anthropic_usage_from_responses(Some(&json!({})));
    assert_eq!(result["input_tokens"], json!(0));
    assert_eq!(result["output_tokens"], json!(0));
}

#[test]
fn test_build_usage_from_partial_input_only() {
    let result = build_anthropic_usage_from_responses(Some(&json!({
        "input_tokens": 100
    })));
    assert_eq!(result["input_tokens"], json!(100));
    assert_eq!(result["output_tokens"], json!(0));
}

#[test]
fn test_build_usage_from_partial_output_only() {
    let result = build_anthropic_usage_from_responses(Some(&json!({
        "output_tokens": 50
    })));
    assert_eq!(result["input_tokens"], json!(0));
    assert_eq!(result["output_tokens"], json!(50));
}

#[test]
fn test_build_usage_with_openai_field_names() {
    let result = build_anthropic_usage_from_responses(Some(&json!({
        "prompt_tokens": 120,
        "completion_tokens": 45
    })));
    assert_eq!(result["input_tokens"], json!(120));
    assert_eq!(result["output_tokens"], json!(45));
}

#[test]
fn test_build_usage_anthropic_names_precedence() {
    let result = build_anthropic_usage_from_responses(Some(&json!({
        "input_tokens": 100,
        "prompt_tokens": 120,
        "output_tokens": 50,
        "completion_tokens": 45
    })));
    assert_eq!(result["input_tokens"], json!(100)); // Anthropic name takes precedence
    assert_eq!(result["output_tokens"], json!(50)); // Anthropic name takes precedence
}

#[test]
fn test_build_usage_cache_tokens_from_nested_details() {
    let result = build_anthropic_usage_from_responses(Some(&json!({
        "input_tokens": 100,
        "output_tokens": 50,
        "input_tokens_details": {
            "cached_tokens": 80
        }
    })));
    // input_tokens(100) 含 nested cached(80)，转换后 input 应为 fresh = 100 - 80 = 20
    assert_eq!(result["input_tokens"], json!(20));
    assert_eq!(result["output_tokens"], json!(50));
    assert_eq!(result["cache_read_input_tokens"], json!(80));
}

#[test]
fn test_build_usage_cache_write_tokens_from_nested_details() {
    let result = build_anthropic_usage_from_responses(Some(&json!({
        "input_tokens": 100,
        "output_tokens": 10,
        "input_tokens_details": {
            "cached_tokens": 30,
            "cache_write_tokens": 20
        }
    })));
    assert_eq!(result["input_tokens"], json!(50));
    assert_eq!(result["cache_read_input_tokens"], json!(30));
    assert_eq!(result["cache_creation_input_tokens"], json!(20));
}

#[test]
fn test_build_usage_cache_tokens_direct_override() {
    let result = build_anthropic_usage_from_responses(Some(&json!({
        "input_tokens": 100,
        "output_tokens": 50,
        "input_tokens_details": {
            "cached_tokens": 80
        },
        "cache_read_input_tokens": 100
    })));
    // 直传 cache_read(100) 优先于 nested(80)；input(100) - 100 = 0（fresh）
    assert_eq!(result["input_tokens"], json!(0));
    assert_eq!(result["cache_read_input_tokens"], json!(100)); // Direct field overrides nested
}

#[test]
fn test_build_usage_clamps_input_when_cache_exceeds_input() {
    // input(100) < cache_read(60)+cache_creation(50)=110：saturating 钳到 0，防下溢。
    // 钉桩：阻止未来把 saturating_sub 误改成普通减法(debug panic / release wrap)。
    let result = build_anthropic_usage_from_responses(Some(&json!({
        "input_tokens": 100,
        "output_tokens": 10,
        "cache_read_input_tokens": 60,
        "cache_creation_input_tokens": 50
    })));
    assert_eq!(result["input_tokens"], json!(0));
    assert_eq!(result["cache_read_input_tokens"], json!(60));
    assert_eq!(result["cache_creation_input_tokens"], json!(50));
}

#[test]
fn test_build_usage_cache_tokens_without_input_output() {
    let result = build_anthropic_usage_from_responses(Some(&json!({
        "cache_read_input_tokens": 60,
        "cache_creation_input_tokens": 20
    })));
    assert_eq!(result["input_tokens"], json!(0));
    assert_eq!(result["output_tokens"], json!(0));
    assert_eq!(result["cache_read_input_tokens"], json!(60));
    assert_eq!(result["cache_creation_input_tokens"], json!(20));
}
