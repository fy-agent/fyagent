#![cfg(test)]
use super::*;
use futures::{stream, StreamExt};

async fn collect(chunks: Vec<&str>) -> String {
    collect_with_context(chunks, CodexToolContext::default()).await
}

async fn collect_with_context(chunks: Vec<&str>, tool_context: CodexToolContext) -> String {
    let chunks: Vec<Result<Bytes, std::io::Error>> = chunks
        .into_iter()
        .map(|chunk| Ok(Bytes::copy_from_slice(chunk.as_bytes())))
        .collect();
    let upstream = stream::iter(chunks);
    let converted = create_responses_sse_stream_from_chat_with_context(upstream, tool_context);
    let bytes: Vec<Bytes> = converted.map(|item| item.unwrap()).collect().await;
    String::from_utf8(bytes.concat()).unwrap()
}

fn parse_sse_events(output: &str) -> Vec<Value> {
    output
        .split("\n\n")
        .filter_map(|block| {
            let data = block.lines().find_map(|line| line.strip_prefix("data: "))?;
            serde_json::from_str(data).ok()
        })
        .collect()
}

#[tokio::test]
async fn converts_text_chat_sse_to_responses_sse() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_1\",\"created\":123,\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_1\",\"created\":123,\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":2,\"total_tokens\":6,\"prompt_tokens_details\":{\"cached_tokens\":0},\"cache_read_input_tokens\":2}}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
    let events = parse_sse_events(&output);
    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .unwrap();

    assert!(output.contains("event: response.created"));
    assert!(output.contains("event: response.output_text.delta"));
    assert!(output.contains("\"text\":\"Hello\""));
    assert!(output.contains("event: response.completed"));
    assert!(output.contains("\"input_tokens\":4"));
    assert_eq!(
        completed["response"]["usage"]["input_tokens_details"]["cached_tokens"],
        2
    );
    assert_eq!(completed["response"]["usage"]["cache_read_input_tokens"], 2);
}

#[tokio::test]
async fn converts_reasoning_content_chat_sse_to_responses_reasoning_events() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_reason\",\"created\":123,\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Need context. \"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_reason\",\"created\":123,\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"reasoning\":\"Now answer. \"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_reason\",\"created\":123,\"model\":\"deepseek-reasoner\",\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":6,\"total_tokens\":10,\"completion_tokens_details\":{\"reasoning_tokens\":3}}}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

    assert!(output.contains("event: response.reasoning_summary_part.added"));
    assert!(output.contains("event: response.reasoning_summary_text.delta"));
    assert!(output.contains("event: response.reasoning_summary_text.done"));
    assert!(output.contains("Need context. Now answer. "));
    assert!(output.contains("\"type\":\"reasoning\""));
    assert!(output.contains("\"text\":\"Done\""));
    assert!(output.contains("\"reasoning_tokens\":3"));

    let reasoning_pos = output.find("\"type\":\"reasoning\"").unwrap();
    let message_pos = output.find("\"type\":\"message\"").unwrap();
    assert!(reasoning_pos < message_pos);
}

#[tokio::test]
async fn converts_inline_think_chat_sse_to_reasoning_without_leaking_tags() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_minimax\",\"created\":123,\"model\":\"MiniMax-M2.7\",\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"<think>\\nNeed\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_minimax\",\"created\":123,\"model\":\"MiniMax-M2.7\",\"choices\":[{\"delta\":{\"content\":\" context.</think>\\n\\npong\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"id\":\"chatcmpl_minimax\",\"created\":123,\"model\":\"MiniMax-M2.7\",\"choices\":[],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":6,\"total_tokens\":10,\"completion_tokens_details\":{\"reasoning_tokens\":3}}}\n\n",
        ])
        .await;

    assert!(output.contains("event: response.reasoning_summary_text.delta"));
    assert!(output.contains("Need context."));
    assert!(output.contains("\"text\":\"pong\""));
    assert!(output.contains("\"reasoning_tokens\":3"));
    assert!(!output.contains("<think>"));
    assert!(!output.contains("</think>"));
    assert!(output.contains("event: response.completed"));
}

#[tokio::test]
async fn converts_inline_thinking_tag_variant_to_reasoning() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_ds\",\"created\":123,\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"<thin\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ds\",\"created\":123,\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"king>tool call</thin\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ds\",\"created\":123,\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"king>\\npong\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
    let events = parse_sse_events(&output);
    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .unwrap();
    let items = &completed["response"]["output"];

    assert_eq!(items[0]["type"], "reasoning");
    assert_eq!(items[0]["summary"][0]["text"], "tool call");
    assert_eq!(items[1]["type"], "message");
    assert_eq!(items[1]["content"][0]["text"], "pong");
    assert!(!output.contains("thinking>"));
}

#[test]
fn inline_think_reasoning_is_emitted_before_the_close_tag_arrives() {
    // 外层的静默超时量的是转换后的流：思考期间每个上游增量都必须有输出，
    // 整段缓冲到闭合标签才下发会让长思考被判成上游卡死。
    let chunk = |content: &str| {
        json!({
            "id": "chatcmpl_long_think",
            "model": "MiniMax-M2.7",
            "choices": [{"delta": {"content": content}}]
        })
    };
    let mut state = ChatToResponsesState::default();
    state.handle_chat_chunk(&chunk("<think>"));

    for step in ["step one", " step two", " step three"] {
        let output = String::from_utf8(state.handle_chat_chunk(&chunk(step)).concat()).unwrap();
        let events = parse_sse_events(&output);
        let delta = events
            .last()
            .unwrap_or_else(|| panic!("no output for {step:?}"));
        assert_eq!(delta["type"], "response.reasoning_summary_text.delta");
        assert_eq!(delta["delta"], step);
    }

    // 思考片段都落在同一个 reasoning item 里，正文开始时才收尾，且只收尾一次
    let mut output = state.handle_chat_chunk(&chunk("</think>\n\npong"));
    output.extend(state.finalize());
    let output = String::from_utf8(output.concat()).unwrap();
    let events = parse_sse_events(&output);
    let reasoning_done: Vec<&Value> = events
        .iter()
        .filter(|event| {
            event["type"] == "response.output_item.done" && event["item"]["type"] == "reasoning"
        })
        .collect();

    assert_eq!(reasoning_done.len(), 1);
    assert_eq!(
        reasoning_done[0]["item"]["summary"][0]["text"],
        "step one step two step three"
    );
    assert!(output.contains("\"text\":\"pong\""));
}

#[tokio::test]
async fn converts_tool_call_chat_sse_to_responses_sse() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_2\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_2\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"city\\\":\\\"Tokyo\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

    assert!(output.contains("event: response.function_call_arguments.delta"));
    assert!(output.contains("event: response.function_call_arguments.done"));
    assert!(output.contains("\"type\":\"function_call\""));
    assert!(output.contains("\"call_id\":\"call_1\""));
}

#[tokio::test]
async fn preserves_tool_identity_across_empty_continuation_deltas() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_dashscope\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_dashscope\",\"type\":\"function\",\"function\":{\"name\":\"exec_command\",\"arguments\":\"{\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_dashscope\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"\",\"type\":\"function\",\"function\":{\"name\":\"\",\"arguments\":\"\\\"cmd\\\":\\\"date\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
    let events = parse_sse_events(&output);
    let added = events
        .iter()
        .filter(|event| event["type"] == "response.output_item.added")
        .collect::<Vec<_>>();
    let done = events
        .iter()
        .find(|event| event["type"] == "response.output_item.done")
        .unwrap();
    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .unwrap();

    assert_eq!(added.len(), 1);
    for item in [&done["item"], &completed["response"]["output"][0]] {
        assert_eq!(item["type"], "function_call");
        assert_eq!(item["name"], "exec_command");
        assert_eq!(item["call_id"], "call_dashscope");
        assert_eq!(item["arguments"], r#"{"cmd":"date"}"#);
    }
    assert!(!output.contains(r#""name":"""#));
    assert!(!output.contains(r#""call_id":"""#));
}

#[tokio::test]
async fn preserves_parallel_tool_order_when_earlier_name_arrives_late() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_parallel\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_first\",\"type\":\"function\",\"function\":{\"name\":\"\",\"arguments\":\"{\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_parallel\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_second\",\"type\":\"function\",\"function\":{\"name\":\"second_tool\",\"arguments\":\"{\\\"value\\\":2}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_parallel\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"first_tool\",\"arguments\":\"\\\"value\\\":1}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
    let events = parse_sse_events(&output);
    let added = events
        .iter()
        .filter(|event| event["type"] == "response.output_item.added")
        .collect::<Vec<_>>();
    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .unwrap();
    let items = completed["response"]["output"].as_array().unwrap();

    assert_eq!(added.len(), 2);
    assert_eq!(added[0]["output_index"], 0);
    assert_eq!(added[0]["item"]["name"], "first_tool");
    assert_eq!(added[1]["output_index"], 1);
    assert_eq!(added[1]["item"]["name"], "second_tool");
    assert_eq!(items[0]["name"], "first_tool");
    assert_eq!(items[0]["call_id"], "call_first");
    assert_eq!(items[0]["arguments"], r#"{"value":1}"#);
    assert_eq!(items[1]["name"], "second_tool");
    assert_eq!(items[1]["call_id"], "call_second");
    assert_eq!(items[1]["arguments"], r#"{"value":2}"#);
}

#[tokio::test]
async fn finalization_keeps_valid_call_after_unnamed_earlier_call() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_parallel_missing\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_missing\",\"type\":\"function\",\"function\":{\"arguments\":\"{}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_parallel_missing\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_valid\",\"type\":\"function\",\"function\":{\"name\":\"exec_command\",\"arguments\":\"{\\\"cmd\\\":\\\"date\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
    let events = parse_sse_events(&output);
    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .unwrap();
    let items = completed["response"]["output"].as_array().unwrap();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"], "exec_command");
    assert_eq!(items[0]["call_id"], "call_valid");
    assert_eq!(items[0]["arguments"], r#"{"cmd":"date"}"#);
    assert!(!output.contains("call_missing"));
}

/// #4341：上游只给出畸形工具调用时，丢弃后本回合一个工具调用都不剩，
/// Codex 会把它当成正常完成而静默收尾。此时必须如实报错。
#[tokio::test]
async fn dropped_only_tool_call_emits_failed_without_completed() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_drop\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"content\":\"让我继续处理这个文件\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_drop\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_bad\",\"type\":\"function\",\"function\":{\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

    assert!(output.contains("event: response.failed"));
    assert!(output.contains("upstream_tool_call_dropped"));
    assert!(!output.contains("event: response.completed"));
    // 已经推给客户端的文本增量不受影响，用户仍能看到模型说了什么。
    assert!(output.contains("让我继续处理这个文件"));
}

/// `finish_reason=length`（token 截断）时工具调用往往只到一半就没了 name。
/// 这不是"上游发了畸形数据"，而是截断——归因必须是 incomplete，不能报成
/// tool_call_dropped，否则诊断信息本身就是错的。
#[tokio::test]
async fn truncated_turn_stays_incomplete_instead_of_failed() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_trunc\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"content\":\"我来看看\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_trunc\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_cut\",\"type\":\"function\",\"function\":{\"arguments\":\"{\\\"pa\"}}]},\"finish_reason\":\"length\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

    assert!(output.contains("event: response.completed"));
    assert!(output.contains("\"status\":\"incomplete\""));
    assert!(!output.contains("event: response.failed"));
}

/// 纯空白函数名对应不到任何已发布工具，必须与空名同等对待，
/// 否则它会伪装成"本回合还有工具调用"而绕过判据。
#[tokio::test]
async fn whitespace_only_tool_name_is_dropped() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_ws\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_ws\",\"type\":\"function\",\"function\":{\"name\":\"   \",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

    assert!(output.contains("event: response.failed"));
    assert!(output.contains("upstream_tool_call_dropped"));
    assert!(!output.contains("event: response.completed"));
}

/// 纯文本回合（从未出现过工具调用增量）不受判据影响。
#[tokio::test]
async fn text_only_turn_still_completes() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_text\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"content\":\"完成了\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
    let events = parse_sse_events(&output);

    assert!(output.contains("event: response.completed"));
    assert!(!output.contains("event: response.failed"));
    for event_type in ["response.created", "response.completed"] {
        let event = events
            .iter()
            .find(|event| event["type"] == event_type)
            .unwrap();
        assert_eq!(
            event["response"]["usage"]["input_tokens_details"]["cached_tokens"],
            0
        );
    }
}

/// 上游省略 `index` 时，两个 id 不同的调用不得坍缩成一个。
#[tokio::test]
async fn missing_index_with_distinct_ids_keeps_calls_separate() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_noidx\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.txt\\\"}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_noidx\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_b\",\"type\":\"function\",\"function\":{\"name\":\"exec_command\",\"arguments\":\"{\\\"cmd\\\":\\\"ls\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
    let events = parse_sse_events(&output);
    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .unwrap();
    let items = completed["response"]["output"].as_array().unwrap();

    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["call_id"], "call_a");
    assert_eq!(items[0]["name"], "read_file");
    assert_eq!(items[0]["arguments"], r#"{"path":"a.txt"}"#);
    assert_eq!(items[1]["call_id"], "call_b");
    assert_eq!(items[1]["name"], "exec_command");
    assert_eq!(items[1]["arguments"], r#"{"cmd":"ls"}"#);
}

/// 上游省略 `index` 时，不带 id 的 arguments 续帧必须归入同一个调用，
/// 不能被当成新调用炸成多个 item。
#[tokio::test]
async fn missing_index_argument_fragments_stay_in_one_call() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_frag\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_frag\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"type\":\"function\",\"function\":{\"arguments\":\"\\\"a.txt\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
    let events = parse_sse_events(&output);
    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .unwrap();
    let items = completed["response"]["output"].as_array().unwrap();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["call_id"], "call_a");
    assert_eq!(items[0]["arguments"], r#"{"path":"a.txt"}"#);
}

/// 上游省略 `index` 且重复下发同一个 id（部分网关每帧重复整个头部）时，
/// 不得被判成新调用。
#[tokio::test]
async fn missing_index_repeated_same_id_stays_in_one_call() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_rep\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_rep\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"\\\"a.txt\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
    let events = parse_sse_events(&output);
    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .unwrap();
    let items = completed["response"]["output"].as_array().unwrap();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["call_id"], "call_a");
    assert_eq!(items[0]["arguments"], r#"{"path":"a.txt"}"#);
}

#[tokio::test]
async fn finalization_keeps_non_contiguous_tool_index() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_sparse\",\"model\":\"deepseek-v4-pro\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":2,\"id\":\"call_sparse\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"README.md\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;
    let events = parse_sse_events(&output);
    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .unwrap();
    let items = completed["response"]["output"].as_array().unwrap();

    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"], "read_file");
    assert_eq!(items[0]["call_id"], "call_sparse");
    assert_eq!(items[0]["arguments"], r#"{"path":"README.md"}"#);
}

#[tokio::test]
async fn restores_custom_tool_input_stream_events() {
    let request = json!({
        "model": "gpt-5.4",
        "tools": [{ "type": "custom", "name": "exec" }]
    });
    let context =
        super::super::transform_codex_chat::build_codex_tool_context_from_request(&request);
    let output = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_custom\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_custom\",\"type\":\"function\",\"function\":{\"name\":\"exec\"}}]}}]}\n\n",
                "data: {\"id\":\"chatcmpl_custom\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"input\\\":\"}}]}}]}\n\n",
                "data: {\"id\":\"chatcmpl_custom\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"ls -la\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            context,
        )
        .await;

    assert!(output.contains("event: response.custom_tool_call_input.delta"));
    assert!(output.contains("event: response.custom_tool_call_input.done"));
    assert!(!output.contains("event: response.function_call_arguments.delta"));
    assert!(!output.contains("event: response.function_call_arguments.done"));
    assert!(output.contains("\"id\":\"ctc_call_custom\""));
    assert!(output.contains("\"type\":\"custom_tool_call\""));
    assert!(output.contains("\"name\":\"exec\""));
    assert!(output.contains("\"input\":\"ls -la\""));
}

#[tokio::test]
async fn canonicalizes_streamed_tool_call_arguments_on_done_events() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_args\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"lookup\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_args\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{ \\\"b\\\": 2,\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_args\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\" \\\"a\\\": 1 }\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

    assert!(output.contains(r#""arguments":"{\"a\":1,\"b\":2}""#));
}

#[tokio::test]
async fn preserves_reasoning_content_on_streamed_tool_call_items() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_tool_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Need file.\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_tool_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"read_file\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_tool_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"path\\\":\\\"README.md\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

    assert!(output.contains("event: response.output_item.done"));
    assert!(output.contains("\"type\":\"function_call\""));
    assert!(output.contains("\"reasoning_content\":\"Need file.\""));
}

#[tokio::test]
async fn preserves_late_reasoning_content_on_streamed_tool_call_items() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_tool_late_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"read_file\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_tool_late_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"path\\\":\\\"README.md\\\"}\"}}]}}]}\n\n",
            "data: {\"id\":\"chatcmpl_tool_late_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{\"reasoning_content\":\"Need file.\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_tool_late_reasoning\",\"model\":\"deepseek-v4-flash\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

    assert!(output.contains("event: response.output_item.done"));
    assert!(output.contains("\"type\":\"function_call\""));
    assert!(output.contains("\"reasoning_content\":\"Need file.\""));
}

#[tokio::test]
async fn restores_namespace_on_streamed_tool_call_items() {
    let request = json!({
        "model": "gpt-5.4",
        "input": [{
            "type": "tool_search_output",
            "call_id": "call_tool_search_1",
            "tools": [{
                "type": "namespace",
                "name": "mcp__codex_apps__gmail",
                "tools": [{
                    "type": "function",
                    "name": "_search_emails",
                    "description": "Search Gmail.",
                    "parameters": {"type": "object"}
                }]
            }]
        }]
    });
    let context =
        super::super::transform_codex_chat::build_codex_tool_context_from_request(&request);
    let output = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_gmail\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_gmail\",\"type\":\"function\",\"function\":{\"name\":\"mcp__codex_apps__gmail___search_emails\"}}]}}]}\n\n",
                "data: {\"id\":\"chatcmpl_gmail\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"query\\\":\\\"in:inbox\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            context,
        )
        .await;

    assert!(output.contains("\"type\":\"function_call\""));
    assert!(output.contains("\"namespace\":\"mcp__codex_apps__gmail\""));
    assert!(output.contains("\"name\":\"_search_emails\""));
    assert!(output.contains(r#""arguments":"{\"query\":\"in:inbox\"}""#));
}

#[tokio::test]
async fn restores_tool_search_on_streamed_tool_call_items() {
    let request = json!({
        "model": "gpt-5.4",
        "tools": [{"type": "tool_search"}],
        "input": "Search for Gmail tools."
    });
    let context =
        super::super::transform_codex_chat::build_codex_tool_context_from_request(&request);
    let output = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_tool_search\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_tool_search_1\",\"type\":\"function\",\"function\":{\"name\":\"tool_search\"}}]}}]}\n\n",
                "data: {\"id\":\"chatcmpl_tool_search\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"query\\\":\\\"Gmail search emails\\\",\\\"limit\\\":10}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            context,
        )
        .await;

    assert!(output.contains("\"type\":\"tool_search_call\""));
    assert!(output.contains("\"execution\":\"client\""));
    assert!(output.contains("\"call_id\":\"call_tool_search_1\""));
    assert!(output.contains("\"query\":\"Gmail search emails\""));
}

#[tokio::test]
async fn stream_error_emits_failed_without_completed() {
    let upstream = stream::iter(vec![Err::<Bytes, std::io::Error>(std::io::Error::other(
        "boom",
    ))]);
    let converted = create_responses_sse_stream_from_chat(upstream);
    let bytes: Vec<Bytes> = converted.map(|item| item.unwrap()).collect().await;
    let output = String::from_utf8(bytes.concat()).unwrap();

    assert!(output.contains("event: response.failed"));
    assert!(!output.contains("event: response.completed"));
}

#[tokio::test]
async fn stream_end_with_output_without_finish_reason_emits_incomplete_without_failed() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_truncated\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
        ])
        .await;

    assert!(output.contains("event: response.completed"));
    assert!(output.contains("\"status\":\"incomplete\""));
    assert!(output.contains("\"incomplete_details\":{\"reason\":\"max_output_tokens\"}"));
    assert!(!output.contains("event: response.failed"));
}

#[tokio::test]
async fn stream_end_without_output_or_finish_reason_emits_failed_without_completed() {
    let output = collect(vec![
            "data: {\"id\":\"chatcmpl_truncated\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{}}]}\n\n",
        ])
        .await;

    assert!(output.contains("event: response.failed"));
    assert!(output.contains("stream_truncated"));
    assert!(!output.contains("event: response.completed"));
}

#[tokio::test]
async fn chat_sse_error_event_emits_failed_without_completed() {
    let output = collect(vec![
            "event: error\ndata: {\"error\":{\"message\":\"bad request\",\"type\":\"invalid_request_error\"}}\n\n",
            "data: [DONE]\n\n",
        ])
        .await;

    assert!(output.contains("event: response.failed"));
    assert!(output.contains("bad request"));
    assert!(output.contains("invalid_request_error"));
    assert!(!output.contains("event: response.completed"));
}

#[tokio::test]
async fn chat_sse_data_only_error_emits_failed_without_completed() {
    let output = collect(vec![
        "data: {\"error\":{\"message\":\"quota exceeded\",\"code\":\"rate_limit_exceeded\"}}\n\n",
        "data: [DONE]\n\n",
    ])
    .await;

    assert!(output.contains("event: response.failed"));
    assert!(output.contains("quota exceeded"));
    assert!(output.contains("rate_limit_exceeded"));
    assert!(!output.contains("event: response.completed"));
}

fn compaction_context() -> CodexToolContext {
    super::super::transform_codex_chat::build_codex_tool_context_from_request(&json!({
        "input": [
            { "type": "message", "role": "user", "content": "hi" },
            { "type": "compaction_trigger" }
        ]
    }))
}

#[tokio::test]
async fn compaction_turn_emits_exactly_one_compaction_item_before_completed() {
    let output = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_c\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
                "data: {\"id\":\"chatcmpl_c\",\"model\":\"kimi-k3\",\"choices\":[{\"delta\":{\"content\":\"Progress: done A.\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            compaction_context(),
        )
        .await;
    let events = parse_sse_events(&output);
    let compaction_items: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == "response.output_item.done")
        .map(|event| &event["item"])
        .filter(|item| item["type"] == "compaction")
        .collect();
    assert_eq!(compaction_items.len(), 1);
    assert_eq!(
        super::super::codex_compaction::decode_compaction_summary(
            compaction_items[0]["encrypted_content"].as_str().unwrap()
        )
        .as_deref(),
        Some("Progress: done A.")
    );
    let last = events.last().unwrap();
    assert_eq!(last["type"], "response.completed");
    assert_eq!(last["response"]["status"], "completed");
    assert!(last["response"]["output"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["type"] == "compaction"));
}

#[tokio::test]
async fn truncated_or_empty_compaction_turn_is_reported_as_retryable() {
    let truncated = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_c\",\"choices\":[{\"delta\":{\"content\":\"half\"},\"finish_reason\":\"length\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            compaction_context(),
        )
        .await;
    assert!(truncated.contains("event: response.incomplete"));
    assert!(!truncated.contains("event: response.completed"));
    assert!(!truncated.contains("\"type\":\"compaction\""));

    // 输出了半段摘要后被内容过滤截断：普通回合算完成，压缩回合必须报未完成，
    // 否则 Codex 会拿半截摘要覆盖历史。
    for reason in ["content_filter", "sensitive"] {
        let filtered = collect_with_context(
                vec![
                    &format!("data: {{\"id\":\"chatcmpl_c\",\"choices\":[{{\"delta\":{{\"content\":\"Progress: half\"}},\"finish_reason\":\"{reason}\"}}]}}\n\n"),
                    "data: [DONE]\n\n",
                ],
                compaction_context(),
            )
            .await;
        let events = parse_sse_events(&filtered);
        let last = events.last().unwrap();
        assert_eq!(last["type"], "response.incomplete", "{reason}");
        assert_eq!(
            last["response"]["incomplete_details"]["reason"],
            "content_filter"
        );
        assert!(!filtered.contains("\"type\":\"compaction\""), "{reason}");
        assert!(!filtered.contains("event: response.completed"), "{reason}");
    }

    let empty = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_c\",\"choices\":[{\"delta\":{\"reasoning_content\":\"only thinking\"},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n",
            ],
            compaction_context(),
        )
        .await;
    assert!(empty.contains("event: response.failed"));
    assert!(empty.contains("compaction_summary_empty"));
    assert!(!empty.contains("event: response.completed"));
}

#[tokio::test]
async fn merges_partial_and_empty_usage_chunks_without_dropping_prior_counts() {
    let output = collect_with_context(
            vec![
                "data: {\"id\":\"chatcmpl_u\",\"model\":\"gpt-5.4\",\"choices\":[{\"delta\":{\"content\":\"ok\"}}],\"usage\":{\"prompt_tokens\":100,\"total_tokens\":100,\"prompt_tokens_details\":{\"cached_tokens\":40}}}\n\n",
                "data: {\"id\":\"chatcmpl_u\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"completion_tokens\":25}}\n\n",
                "data: {\"id\":\"chatcmpl_u\",\"choices\":[],\"usage\":{}}\n\n",
                "data: [DONE]\n\n",
            ],
            CodexToolContext::default(),
        )
        .await;
    let events = parse_sse_events(&output);
    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .expect("response.completed");
    let usage = &completed["response"]["usage"];
    assert_eq!(usage["input_tokens"], 100);
    assert_eq!(usage["output_tokens"], 25);
    assert_eq!(usage["total_tokens"], 125);
    assert_eq!(usage["input_tokens_details"]["cached_tokens"], 40);
}
