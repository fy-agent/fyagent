#![cfg(test)]
use super::*;

#[tokio::test]
async fn test_empty_reasoning_alongside_content_does_not_fragment_blocks() {
    // 回归：某些上游输出正文时仍会填充 reasoning_content 字段（值为空字符串）。
    // 修复前 reasoning 分支无空值保护，空字符串会进入分支并与 content 分支轮流
    // 改写 current_non_tool_block_type，使 text/thinking 块被反复关闭重开，正文
    // 被切成多个碎片且夹带空 thinking 块。修复后应只有一个 text 块，且不产生
    // 任何 thinking 块。
    let input = concat!(
            "data: {\"id\":\"chatcmpl_frag\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"某个历史\",\"reasoning_content\":\"\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_frag\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"？\",\"reasoning_content\":\"\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_frag\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2}}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;

    // 锁死块的 index、类型与顺序：整条流只应有一个 text 块，位于 index 0。
    let block_starts: Vec<(Option<u64>, &str)> = events
        .iter()
        .filter(|event| event_type(event) == Some("content_block_start"))
        .map(|event| {
            (
                event.get("index").and_then(|v| v.as_u64()),
                event
                    .pointer("/content_block/type")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        block_starts,
        vec![(Some(0), "text")],
        "empty reasoning_content must not open any thinking block, and all content \
             chunks must append to a single text block"
    );

    // 不应产生任何 thinking_delta（包括空的）
    let thinking: String = collect_delta_text(&events, "thinking_delta", "/delta/thinking");
    assert!(
        thinking.is_empty(),
        "no thinking_delta should be emitted, got: {:?}",
        thinking
    );

    // 所有 text_delta 应落在同一个块上，拼接后是完整句子
    assert_eq!(
        collect_delta_text(&events, "text_delta", "/delta/text"),
        "某个历史？"
    );
}

#[tokio::test]
async fn test_non_empty_reasoning_still_creates_thinking_block() {
    // 保护性测试：确保上面的修复没有误伤——真正带内容的 reasoning 仍应产出
    // thinking 块。断言同时锁死块的 index、类型、顺序与 thinking 内容。
    let input = concat!(
            "data: {\"id\":\"chatcmpl_think\",\"model\":\"glm-5.1\",\"choices\":[{\"delta\":{\"reasoning_content\":\"让我想想\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_think\",\"model\":\"glm-5.1\",\"choices\":[{\"delta\":{\"content\":\"答案是 42\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_think\",\"model\":\"glm-5.1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;

    let block_starts: Vec<(Option<u64>, &str)> = events
        .iter()
        .filter(|event| event_type(event) == Some("content_block_start"))
        .map(|event| {
            (
                event.get("index").and_then(|v| v.as_u64()),
                event
                    .pointer("/content_block/type")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        block_starts,
        vec![(Some(0), "thinking"), (Some(1), "text")],
        "real reasoning must yield exactly one thinking block followed by one text block"
    );

    assert_eq!(
        collect_delta_text(&events, "thinking_delta", "/delta/thinking"),
        "让我想想"
    );
    assert_eq!(
        collect_delta_text(&events, "text_delta", "/delta/text"),
        "答案是 42"
    );
}

#[tokio::test]
async fn test_streaming_inline_thinking_split_across_chunks() {
    // 回归（#7722）：DeepSeek 系 openai_chat 上游把思考内容以 <thinking>...</thinking>
    // 内联进 content，且开闭标签会被 SSE chunk 边界任意切开。修复前整段连同标签
    // 一起当正文（text 块）泄漏；修复后思考进 thinking 块，正文进 text 块。
    let input = concat!(
            "data: {\"id\":\"chatcmpl_ith\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"<thi\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ith\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"nking>tool call</thin\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ith\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"king>\\n日志很大。我先看当前配置。\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ith\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":4}}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;

    assert_eq!(
        collect_delta_text(&events, "thinking_delta", "/delta/thinking"),
        "tool call"
    );
    assert_eq!(
        collect_delta_text(&events, "text_delta", "/delta/text"),
        "日志很大。我先看当前配置。"
    );

    // 块顺序：thinking 块在前、text 块在后，各恰好一个
    let block_types: Vec<&str> = events
        .iter()
        .filter(|event| event_type(event) == Some("content_block_start"))
        .filter_map(|event| {
            event
                .pointer("/content_block/type")
                .and_then(|v| v.as_str())
        })
        .collect();
    assert_eq!(block_types, vec!["thinking", "text"]);
}

#[tokio::test]
async fn test_streaming_inline_think_block_single_chunk() {
    // <think> 变体（MiniMax M3 等）在单个 content 增量内完整出现时同样剥离。
    let input = concat!(
            "data: {\"id\":\"chatcmpl_ith1\",\"model\":\"minimax-m3\",\"choices\":[{\"delta\":{\"content\":\"<think>the ball costs 0.05</think>The ball is $0.05\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ith1\",\"model\":\"minimax-m3\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;

    assert_eq!(
        collect_delta_text(&events, "thinking_delta", "/delta/thinking"),
        "the ball costs 0.05"
    );
    assert_eq!(
        collect_delta_text(&events, "text_delta", "/delta/text"),
        "The ball is $0.05"
    );
}

#[tokio::test]
async fn test_streaming_unclosed_thinking_flushed_as_thinking() {
    // 流结束时 <thinking> 未闭合：缓冲内容按思考内容下发，不再泄漏标签本体。
    let input = concat!(
            "data: {\"id\":\"chatcmpl_ithu\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"<thinking>partial reasoning\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ithu\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;

    assert_eq!(
        collect_delta_text(&events, "thinking_delta", "/delta/thinking"),
        "partial reasoning"
    );
    assert_eq!(collect_delta_text(&events, "text_delta", "/delta/text"), "");
}

#[tokio::test]
async fn test_streaming_prose_containing_thinking_tag_not_stripped() {
    // 流首不是 <thinking> 的正文里出现 "<thinking>" 字样，保持原样不剥离
    //（只识别流首块，与 Codex Chat 路径语义一致）。
    let input = concat!(
            "data: {\"id\":\"chatcmpl_ithp\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"a <thinking> looks like \"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ithp\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"a tag in prose\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ithp\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;

    assert_eq!(
        collect_delta_text(&events, "text_delta", "/delta/text"),
        "a <thinking> looks like a tag in prose"
    );
    assert_eq!(
        collect_delta_text(&events, "thinking_delta", "/delta/thinking"),
        ""
    );
}

#[tokio::test]
async fn test_streaming_mismatched_think_tag_pairs_still_split() {
    // 上游偶尔用不配对的标签收尾（<think> 开、</thinking> 闭）。
    // 只认配对闭合会让整段连正文一起被当推理吞掉；取最早出现的任一闭合标签。
    let input = concat!(
            "data: {\"id\":\"chatcmpl_ithm\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{\"content\":\"<think>checking</thinking>Done\"}}]}\n\n",
            "data: {\"id\":\"chatcmpl_ithm\",\"model\":\"deepseek-v4.1-flash\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );

    let events = collect_anthropic_events(input).await;

    assert_eq!(
        collect_delta_text(&events, "thinking_delta", "/delta/thinking"),
        "checking"
    );
    assert_eq!(
        collect_delta_text(&events, "text_delta", "/delta/text"),
        "Done"
    );
}

#[tokio::test]
async fn review_progress_during_continuous_reasoning() {
    // P1 回归：Reasoning 态必须逐增量下发思考内容。闭合标签迟迟未到时，
    // 上游持续推送的每一条增量都应让转换流立即产生输出；修复前整段缓冲，
    // 外层 failover 对转换后的 next() 计时会误判空闲并中断活跃流。
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let upstream = async_stream::stream! {
        while let Some(item) = rx.recv().await {
            yield item;
        }
    };
    let converted = create_anthropic_sse_stream(upstream);
    tokio::pin!(converted);

    // 流首开标签：确立 Reasoning 态，本身不产生输出。
    tx.send(Ok(Bytes::from(content_chunk("progress", "<think>"))))
        .await
        .unwrap();

    // 上游只发推理增量，闭合标签始终不到（模拟远超空闲阈值的长推理）。
    for i in 0..20u32 {
        let expected = format!("step {i} ");
        tx.send(Ok(Bytes::from(content_chunk("progress", &expected))))
            .await
            .unwrap();

        // 每个增量都必须在宽裕时限内产生 thinking 输出：只验证"有进展"，
        // 不测量时延，避免 Windows 定时器粒度导致的抖动。
        loop {
            let item = tokio::time::timeout(std::time::Duration::from_secs(2), converted.next())
                .await
                .unwrap_or_else(|_| panic!("上游持续推送时转换流在第 {i} 条增量处停摆（假空闲）"))
                .expect("converted stream ended unexpectedly");
            let event = parse_event(&item.unwrap());
            if event_type(&event) == Some("content_block_delta")
                && event.pointer("/delta/type").and_then(|v| v.as_str()) == Some("thinking_delta")
            {
                assert_eq!(
                    event.pointer("/delta/thinking").and_then(|v| v.as_str()),
                    Some(expected.as_str())
                );
                break;
            }
        }
    }

    // 上游此后不再发送（闭合标签仍未来），转换流不得伪造成功终止事件。
    drop(tx);
    let chunks: Vec<_> = converted.collect().await;
    let events: Vec<Value> = chunks
        .into_iter()
        .map(|chunk| parse_event(&chunk.unwrap()))
        .collect();
    assert!(!events
        .iter()
        .any(|event| event_type(event) == Some("message_delta")));
    assert!(!events
        .iter()
        .any(|event| event_type(event) == Some("message_stop")));
}

#[tokio::test]
async fn review_answer_independent_of_content_chunk_partition() {
    // P2 回归：同一逻辑响应无论 SSE 怎么分块，正文输出必须逐字节一致。
    // 修复前闭合标签与正文同增量时 trim_start_matches 会剥掉正文缩进，
    // 闭合标签在增量末尾时却原样保留，答案随分块方式变化。
    let thinking_expect = "reason";
    let answer_expect = "    return 42\n";
    let partitions: Vec<Vec<&str>> = vec![
        vec!["<think>reason</think>    return 42\n"], // 旧实现在此剥掉缩进
        vec!["<think>reason</think>", "    return 42\n"], // 旧实现在此保留缩进
        vec!["<think>", "reason", "</th", "ink>", "    return 42\n"], // 闭合标签跨增量
        vec!["<think>reason</think>    ", "return 42\n"],
    ];

    for parts in partitions {
        let events = collect_events(
            parts
                .iter()
                .map(|content| content_chunk("partition", content))
                .collect(),
        )
        .await;
        assert_eq!(
            collect_delta_text(&events, "thinking_delta", "/delta/thinking"),
            thinking_expect,
            "thinking differs under partition {parts:?}"
        );
        assert_eq!(
            collect_delta_text(&events, "text_delta", "/delta/text"),
            answer_expect,
            "answer whitespace must not depend on chunk partition {parts:?}"
        );
    }
}

#[tokio::test]
async fn review_eof_keeps_received_partial_payload() {
    // P1 回归：未闭合推理在上游截断（无 finish_reason、无 [DONE]）直接 EOF 时，
    // 已收到的内容必须下发。修复前缓冲整段丢弃，客户端只剩 message_start。
    let events = collect_events(vec![content_chunk("eof", "<think>partial reas</th")]).await;

    // 已收到的载荷全部下发（含扣住待定的闭合标签短尾），分类为思考内容。
    assert_eq!(
        collect_delta_text(&events, "thinking_delta", "/delta/thinking"),
        "partial reas</th"
    );
    assert!(events
        .iter()
        .any(|event| event_type(event) == Some("message_start")));
    // 截断流不得伪造成功终止事件。
    assert!(!events
        .iter()
        .any(|event| event_type(event) == Some("message_delta")));
    assert!(!events
        .iter()
        .any(|event| event_type(event) == Some("message_stop")));
}

#[tokio::test]
async fn test_stream_error_keeps_received_partial_payload() {
    // 错误路径同样冲刷残留：先下发已收到的载荷，再以 error 事件收尾，
    // 不伪造成功终止事件。
    let upstream = stream::iter(vec![
        Ok::<_, std::io::Error>(Bytes::from(content_chunk("err", "<think>partial reas</th"))),
        Err(std::io::Error::other("upstream disconnected")),
    ]);
    let converted = create_anthropic_sse_stream(upstream);
    let chunks: Vec<_> = converted.collect().await;
    let events: Vec<Value> = chunks
        .into_iter()
        .map(|chunk| parse_event(&chunk.unwrap()))
        .collect();

    assert_eq!(
        collect_delta_text(&events, "thinking_delta", "/delta/thinking"),
        "partial reas</th"
    );
    assert!(events
        .iter()
        .any(|event| event_type(event) == Some("error")));
    assert!(!events
        .iter()
        .any(|event| event_type(event) == Some("message_delta")));
    assert!(!events
        .iter()
        .any(|event| event_type(event) == Some("message_stop")));
}

#[tokio::test]
async fn test_tool_call_flushes_held_content_before_the_tool_block_opens() {
    // 状态机扣住的内容（纯空白、半截开标签、闭合标签短尾）必须在工具块打开之前
    // 下发并关块。拖到 finish_reason 才冲刷的话，文本块会在工具块未关时开出，
    // 而且排到工具块之后。
    let tool_call = "data: {\"id\":\"tool\",\"model\":\"m\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"Bash\",\"arguments\":\"{}\"}}]}}]}\n\n";
    let finish = "data: {\"id\":\"tool\",\"model\":\"m\",\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n";

    let cases = [
        ("\n\n", "text_delta", "/delta/text", "\n\n", "text"),
        ("<thi", "text_delta", "/delta/text", "<thi", "text"),
        (
            "<thinking>plan</thin",
            "thinking_delta",
            "/delta/thinking",
            "plan</thin",
            "thinking",
        ),
    ];

    for (content, delta_type, field, expected, block_type) in cases {
        let events = collect_events(vec![
            content_chunk("tool", content),
            tool_call.to_string(),
            finish.to_string(),
        ])
        .await;

        assert_eq!(
            collect_delta_text(&events, delta_type, field),
            expected,
            "content {content:?}"
        );
        assert_eq!(
            block_boundaries(&events),
            vec![
                format!("start:0:{block_type}"),
                "stop:0".to_string(),
                "start:1:tool_use".to_string(),
                "stop:1".to_string(),
            ],
            "content {content:?}"
        );
    }
}

#[tokio::test]
async fn test_partial_usage_chunks_merge_without_zeroing_input_or_cache() {
    let first = "data: {\"id\":\"chatcmpl-u1\",\"model\":\"m\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}],\"usage\":{\"prompt_tokens\":1000,\"prompt_tokens_details\":{\"cached_tokens\":400}}}\n\n";
    let finish = "data: {\"id\":\"chatcmpl-u1\",\"model\":\"m\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";
    let output_only = "data: {\"id\":\"chatcmpl-u1\",\"model\":\"m\",\"choices\":[],\"usage\":{\"completion_tokens\":250}}\n\n";
    let trailing_empty = "data: {\"id\":\"chatcmpl-u1\",\"model\":\"m\",\"choices\":[],\"usage\":{}}\n\ndata: [DONE]\n\n";

    let events = collect_events(vec![
        first.to_string(),
        finish.to_string(),
        output_only.to_string(),
        trailing_empty.to_string(),
    ])
    .await;

    let delta = events
        .iter()
        .find(|event| event_type(event) == Some("message_delta"))
        .expect("message_delta should be emitted");
    assert_eq!(delta["usage"]["input_tokens"], 600);
    assert_eq!(delta["usage"]["output_tokens"], 250);
    assert_eq!(delta["usage"]["cache_read_input_tokens"], 400);
}

#[tokio::test]
async fn deepseek_prompt_cache_hit_tokens_propagates_to_anthropic_usage() {
    // 复现 5G-2：DeepSeek 流式 chunk 仅上报 prompt_cache_hit_tokens 时正确提取并扣减 input_tokens
    let chunk = "data: {\"id\":\"chatcmpl-ds-5g2\",\"model\":\"deepseek-chat\",\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1000,\"completion_tokens\":50,\"prompt_cache_hit_tokens\":600,\"prompt_cache_miss_tokens\":400}}\n\ndata: [DONE]\n\n";
    let events = collect_events(vec![chunk.to_string()]).await;
    let delta = events
        .iter()
        .find(|event| event_type(event) == Some("message_delta"))
        .expect("message_delta should be emitted");
    assert_eq!(delta["usage"]["input_tokens"], 400);
    assert_eq!(delta["usage"]["output_tokens"], 50);
    assert_eq!(delta["usage"]["cache_read_input_tokens"], 600);
}
