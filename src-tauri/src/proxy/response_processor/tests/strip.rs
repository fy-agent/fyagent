#![cfg(test)]
use super::*;

#[test]
fn sse_data_starts_output_skips_metadata_events() {
    assert!(!sse_data_starts_output(
        Some("response.created"),
        r#"{"type":"response.created"}"#
    ));
    assert!(!sse_data_starts_output(
        None,
        r#"{"type":"response.in_progress","response":{}}"#
    ));
    assert!(!sse_data_starts_output(Some("ping"), r#"{"type":"ping"}"#));
    assert!(!sse_data_starts_output(None, "[DONE]"));
    assert!(!sse_data_starts_output(None, "  "));

    assert!(sse_data_starts_output(
        Some("response.output_text.delta"),
        r#"{"type":"response.output_text.delta","delta":"hi"}"#
    ));
    assert!(sse_data_starts_output(
        Some("message_start"),
        r#"{"type":"message_start"}"#
    ));
    // Chat Completions / Gemini 分块没有事件类型
    assert!(sse_data_starts_output(
        None,
        r#"{"choices":[{"delta":{"content":"hi"}}]}"#
    ));
}

/// 回归：上游 response.created 不带 usage 时，首个被 usage 过滤器收下的是
/// 结尾的 completed；首 token 时间必须仍落在首个输出事件上。
#[tokio::test]
async fn first_token_ms_tracks_first_output_not_first_usage_event() {
    let start = std::time::Instant::now();
    let recorded = Arc::new(std::sync::Mutex::new(None));
    let recorded_in_cb = recorded.clone();
    let collector = SseUsageCollector::new(
        start,
        Some(super::super::super::handler_config::codex_stream_usage_event_filter),
        move |events, first_token_ms| {
            *recorded_in_cb.lock().unwrap() = Some((
                events.len(),
                first_token_ms,
                start.elapsed().as_millis() as u64,
            ));
        },
    );

    let upstream = async_stream::stream! {
        yield Ok::<_, std::io::Error>(Bytes::from(
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{}}\n\n",
        ));
        tokio::time::sleep(Duration::from_millis(60)).await;
        yield Ok(Bytes::from(
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n",
        ));
        tokio::time::sleep(Duration::from_millis(60)).await;
        yield Ok(Bytes::from(
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}}\n\n",
        ));
    };
    let stream = create_logged_passthrough_stream(
        upstream,
        "test",
        Some(collector),
        StreamingTimeoutConfig {
            first_byte_timeout: 0,
            idle_timeout: 0,
        },
        None,
    );
    futures::pin_mut!(stream);
    while stream.next().await.is_some() {}

    let (collected, first_token_ms, latency_ms) =
        recorded.lock().unwrap().expect("collector finished");
    assert_eq!(collected, 1, "only the completed event carries usage");
    let first_token_ms = first_token_ms.expect("first output recorded");
    assert!(first_token_ms >= 50, "first_token_ms={first_token_ms}");
    assert!(
        latency_ms >= first_token_ms + 50,
        "first_token_ms={first_token_ms}, latency_ms={latency_ms}"
    );
}

#[test]
fn format_headers_keeps_only_allowlisted_diagnostic_values() {
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer super-secret".parse().unwrap());
    headers.insert("set-cookie", "session=cookie-secret".parse().unwrap());
    headers.insert("retry-after", "30".parse().unwrap());
    headers.insert("x-ratelimit-remaining", "2".parse().unwrap());
    headers.insert("cf-ray", "abc123-SJC".parse().unwrap());

    let formatted = format_headers(&headers);
    assert!(formatted.contains("authorization"), "{formatted}");
    assert!(formatted.contains("set-cookie"), "{formatted}");
    assert!(formatted.contains("retry-after=30"), "{formatted}");
    assert!(formatted.contains("x-ratelimit-remaining=2"), "{formatted}");
    assert!(formatted.contains("cf-ray=abc123-SJC"), "{formatted}");
    assert!(!formatted.contains("super-secret"), "{formatted}");
    assert!(!formatted.contains("cookie-secret"), "{formatted}");
}

#[tokio::test]
async fn read_decoded_body_rejects_compressed_bomb_without_full_expansion() {
    // 128 MiB+1 全零 payload 的 gzip 只有 ~130 KiB：原始读取上限拦不住它，
    // 只有解压侧的有界解码能拒绝。若解码退化为"先完整展开再比较"，
    // 展开后长度 > MAX_RESPONSE_BODY_BYTES 的 payload 会成功返回（测试失败）。
    let payload = vec![0u8; MAX_RESPONSE_BODY_BYTES + 1];
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut encoder, &payload).unwrap();
    let compressed = encoder.finish().unwrap();
    assert!(compressed.len() < MAX_RESPONSE_BODY_BYTES);

    let mut headers = HeaderMap::new();
    headers.insert("content-encoding", "gzip".parse().unwrap());
    let response = ProxyResponse::buffered(http::StatusCode::OK, headers, Bytes::from(compressed));

    let result = read_decoded_body(response, "test", Duration::ZERO).await;
    assert!(
        matches!(result, Err(ProxyError::ResponseBodyTooLarge(_))),
        "压缩炸弹应被拒绝而不是完整展开: {:?}",
        result.map(|(_, _, body)| body.len())
    );
}

#[test]
fn stream_request_without_content_type_is_treated_as_sse() {
    // chatgpt.com 的 Codex Responses 回包不带 Content-Type。
    let response = response_with_content_type(http::StatusCode::OK, None);
    assert!(is_sse_response(&response, true));
    assert!(!is_sse_response(&response, false));
}

#[test]
fn declared_content_type_wins_over_stream_flag() {
    let sse = response_with_content_type(
        http::StatusCode::OK,
        Some("text/event-stream;charset=utf-8"),
    );
    assert!(is_sse_response(&sse, false));

    // 网关忽略 stream: true 时回的 JSON（无论标成什么）仍按整包解析用量。
    for content_type in ["application/json", "text/plain"] {
        let response = response_with_content_type(http::StatusCode::OK, Some(content_type));
        assert!(!is_sse_response(&response, true), "{content_type}");
    }
}

#[test]
fn stream_request_error_without_content_type_stays_buffered() {
    let response = response_with_content_type(http::StatusCode::BAD_REQUEST, None);
    assert!(!is_sse_response(&response, true));
}

#[test]
fn test_strip_sse_field_accepts_optional_space() {
    assert_eq!(
        super::strip_sse_field("data: {\"ok\":true}", "data"),
        Some("{\"ok\":true}")
    );
    assert_eq!(
        super::strip_sse_field("data:{\"ok\":true}", "data"),
        Some("{\"ok\":true}")
    );
    assert_eq!(
        super::strip_sse_field("event: message_start", "event"),
        Some("message_start")
    );
    assert_eq!(
        super::strip_sse_field("event:message_start", "event"),
        Some("message_start")
    );
    assert_eq!(super::strip_sse_field("id:1", "data"), None);
}

#[test]
fn test_strip_hop_by_hop_response_headers_removes_standard_headers() {
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::CONNECTION,
        axum::http::HeaderValue::from_static("keep-alive"),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("keep-alive"),
        axum::http::HeaderValue::from_static("timeout=5"),
    );
    headers.insert(
        axum::http::header::TRANSFER_ENCODING,
        axum::http::HeaderValue::from_static("chunked"),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("proxy-connection"),
        axum::http::HeaderValue::from_static("keep-alive"),
    );
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    headers.insert(
        axum::http::header::CONTENT_LENGTH,
        axum::http::HeaderValue::from_static("12"),
    );

    strip_hop_by_hop_response_headers(&mut headers);

    assert!(!headers.contains_key(axum::http::header::CONNECTION));
    assert!(!headers.contains_key("keep-alive"));
    assert!(!headers.contains_key(axum::http::header::TRANSFER_ENCODING));
    assert!(!headers.contains_key("proxy-connection"));
    assert_eq!(
        headers.get(axum::http::header::CONTENT_TYPE),
        Some(&axum::http::HeaderValue::from_static("application/json"))
    );
    assert_eq!(
        headers.get(axum::http::header::CONTENT_LENGTH),
        Some(&axum::http::HeaderValue::from_static("12"))
    );
}

#[test]
fn test_strip_hop_by_hop_response_headers_removes_connection_listed_extensions() {
    let mut headers = HeaderMap::new();
    headers.append(
        axum::http::header::CONNECTION,
        axum::http::HeaderValue::from_static("x-trace-hop, x-debug-hop"),
    );
    headers.append(
        axum::http::header::CONNECTION,
        axum::http::HeaderValue::from_static("upgrade"),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("x-trace-hop"),
        axum::http::HeaderValue::from_static("trace"),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("x-debug-hop"),
        axum::http::HeaderValue::from_static("debug"),
    );
    headers.insert(
        axum::http::header::UPGRADE,
        axum::http::HeaderValue::from_static("websocket"),
    );
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/event-stream"),
    );

    strip_hop_by_hop_response_headers(&mut headers);

    assert!(!headers.contains_key(axum::http::header::CONNECTION));
    assert!(!headers.contains_key("x-trace-hop"));
    assert!(!headers.contains_key("x-debug-hop"));
    assert!(!headers.contains_key(axum::http::header::UPGRADE));
    assert_eq!(
        headers.get(axum::http::header::CONTENT_TYPE),
        Some(&axum::http::HeaderValue::from_static("text/event-stream"))
    );
}

#[tokio::test]
async fn test_log_usage_ignores_legacy_multiplier_and_provider_overrides() -> Result<(), AppError> {
    let db = Arc::new(Database::memory()?);
    let app_type = "claude";

    db.set_pricing_model_source(app_type, "response").await?;
    seed_pricing(&db)?;
    {
        // 旧版写下的全局倍率仍留在列里，新版不再读取
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
            "UPDATE proxy_config SET default_cost_multiplier = '1.5' WHERE app_type = ?1",
            [app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
    }

    // 旧版的供应商级覆盖仍在 meta 里（给旧设备往返保留），新版不再读取
    let meta = ProviderMeta {
        cost_multiplier: Some("2".to_string()),
        pricing_model_source: Some("request".to_string()),
        ..ProviderMeta::default()
    };
    insert_provider(&db, "provider-1", app_type, meta)?;

    let state = build_state(db.clone());
    let usage = TokenUsage {
        input_tokens: 1_000_000,
        output_tokens: 0,
        cache_read_tokens: 0,
        cache_creation_tokens: 0,
        model: None,
        message_id: None,
        ..Default::default()
    };

    log_usage_internal(
        &state,
        "provider-1",
        app_type,
        "resp-model",
        "req-model",
        "req-model",
        usage,
        10,
        None,
        false,
        200,
        None,
    )
    .await;

    let conn = crate::database::lock_conn!(db.conn);
    let (total_cost, cost_multiplier): (String, String) = conn
        .query_row(
            "SELECT total_cost_usd, cost_multiplier
                 FROM proxy_request_logs WHERE provider_id = ?1",
            ["provider-1"],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

    assert_eq!(Decimal::from_str(&cost_multiplier).unwrap(), Decimal::ONE);
    // 按全局的「返回模型」计价：resp-model $1/M，不乘倍率
    assert_eq!(
        Decimal::from_str(&total_cost).unwrap(),
        Decimal::from_str("1").unwrap()
    );
    Ok(())
}

#[tokio::test]
async fn test_request_pricing_mode_anchors_to_outbound_model() -> Result<(), AppError> {
    let db = Arc::new(Database::memory()?);
    let app_type = "claude";

    db.set_pricing_model_source(app_type, "request").await?;
    seed_pricing(&db)?;
    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
                "INSERT OR REPLACE INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('outbound-model', 'Outbound Model', '4.0', '0')",
                [],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
    }

    insert_provider(&db, "provider-3", app_type, ProviderMeta::default())?;

    let state = build_state(db.clone());
    let usage = TokenUsage {
        input_tokens: 1_000_000,
        output_tokens: 0,
        cache_read_tokens: 0,
        cache_creation_tokens: 0,
        model: None,
        message_id: None,
        ..Default::default()
    };

    // 路由接管场景：客户端请求 req-model（$2/M），代理实际发出 outbound-model
    // （$4/M），上游回显 resp-model。「按请求计价」必须锚定实际发出的模型。
    log_usage_internal(
        &state,
        "provider-3",
        app_type,
        "resp-model",
        "req-model",
        "outbound-model",
        usage,
        10,
        None,
        false,
        200,
        None,
    )
    .await;

    let conn = crate::database::lock_conn!(db.conn);
    let (model, request_model, total_cost): (String, String, String) = conn
        .query_row(
            "SELECT model, request_model, total_cost_usd
                 FROM proxy_request_logs WHERE provider_id = ?1",
            ["provider-3"],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

    // model / request_model 列不受计价锚点影响
    assert_eq!(model, "resp-model");
    assert_eq!(request_model, "req-model");
    // 按 outbound-model（$4/M）计价，而不是 req-model（$2/M）或 resp-model（$1/M）
    assert_eq!(
        Decimal::from_str(&total_cost).unwrap(),
        Decimal::from_str("4").unwrap()
    );
    Ok(())
}

#[tokio::test]
async fn test_claude_desktop_inherits_claude_pricing_source() -> Result<(), AppError> {
    use crate::proxy::usage::logger::UsageLogger;

    let db = Arc::new(Database::memory()?);

    // proxy_config 没有 claude-desktop 行；它的计费模式必须继承 claude，
    // 而不是静默落回工厂默认（response）
    db.set_pricing_model_source("claude", "request").await?;

    let logger = UsageLogger::new(&db);
    let source = logger.resolve_pricing_model_source("claude-desktop").await;

    assert_eq!(source, "request");
    Ok(())
}

// #7818 回归闸门：使用量写入必须离开异步执行器线程。
// Database 全局只有单把 std::sync::Mutex<Connection>，先让专用线程占住
// 这把锁模拟慢盘/竞争。修复前，log_usage_internal 会在当前 tokio worker
// 上同步等锁，单线程（current_thread）运行时被整个卡死，下方的心跳
// sleep 只能在锁释放（约 500ms）后才会醒来；修复后写入走阻塞线程池，
// sleep 照常在 100ms 触发。
#[tokio::test]
async fn log_usage_write_does_not_block_the_async_runtime() -> Result<(), AppError> {
    use std::thread;
    use std::time::{Duration, Instant};

    let db = Arc::new(Database::memory()?);
    let app_type = "claude";

    db.set_pricing_model_source(app_type, "response").await?;
    seed_pricing(&db)?;
    insert_provider(&db, "provider-busy", app_type, ProviderMeta::default())?;

    let state = build_state(db.clone());
    let usage = TokenUsage {
        input_tokens: 1_000_000,
        output_tokens: 0,
        cache_read_tokens: 0,
        cache_creation_tokens: 0,
        model: None,
        message_id: None,
        ..Default::default()
    };

    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let blocker_db = db.clone();
    let blocker = thread::spawn(move || {
        let _guard = blocker_db.conn.lock().expect("占锁失败");
        locked_tx.send(()).expect("通知占锁失败");
        // 无论被测代码走哪条路径都定时释放，测试不会挂死
        thread::sleep(Duration::from_millis(500));
    });
    locked_rx.recv().expect("接收占锁通知失败");

    let writer = tokio::spawn(async move {
        log_usage_internal(
            &state,
            "provider-busy",
            app_type,
            "resp-model",
            "req-model",
            "req-model",
            usage,
            10,
            None,
            false,
            200,
            None,
        )
        .await;
    });

    let start = Instant::now();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let heartbeat = start.elapsed();
    blocker.join().expect("占锁线程 panic");
    writer.await.expect("使用量写入任务 panic");

    assert!(
        heartbeat < Duration::from_millis(300),
        "使用量写入阻塞了异步执行器 {heartbeat:?}（应移到阻塞线程池执行）"
    );

    // 锁释放后记录最终仍要落库
    let conn = crate::database::lock_conn!(db.conn);
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE provider_id = ?1",
            ["provider-busy"],
            |row| row.get(0),
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
    assert_eq!(count, 1);
    Ok(())
}

#[tokio::test]
async fn passthrough_stream_flushes_tail_without_trailing_blank_line_and_joins_multiline_data() {
    // 复现 5E：流末尾缺少 `\n\n` 时必须在 EOF 调用 take_tail() 冲刷最后一帧，
    // 同时按 SSE 规范用 `\n` 拼接同一事件内的多行 `data:`。
    let collected = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let collected_cb = collected.clone();
    let collector = SseUsageCollector::new(
        std::time::Instant::now(),
        Some(super::super::super::handler_config::codex_stream_usage_event_filter),
        move |events, _| {
            *collected_cb.lock().unwrap() = events;
        },
    );

    let upstream = async_stream::stream! {
        yield Ok::<_, std::io::Error>(Bytes::from(
            "data: {\"id\":\"chatcmpl-5e\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}],\"usage\":null}\n\n",
        ));
        // 多行 data 且末尾没有 \n\n
        yield Ok(Bytes::from(
            "data: {\"choices\":[],\ndata: \"usage\":{\"prompt_tokens\":100,\"completion_tokens\":50}}",
        ));
    };
    let stream = create_logged_passthrough_stream(
        upstream,
        "test-5e",
        Some(collector),
        StreamingTimeoutConfig {
            first_byte_timeout: 0,
            idle_timeout: 0,
        },
        None,
    );
    futures::pin_mut!(stream);
    while stream.next().await.is_some() {}

    let events = collected.lock().unwrap().clone();
    let usage = TokenUsage::from_openai_stream_events(&events)
        .expect("EOF tail and multiline data must be parsed");
    assert_eq!(usage.input_tokens, 100);
    assert_eq!(usage.output_tokens, 50);
    assert_eq!(usage.message_id.as_deref(), Some("chatcmpl-5e"));
    assert_eq!(usage.model.as_deref(), Some("gpt-4o"));
}

#[tokio::test]
async fn sse_usage_collector_bounds_memory_across_thousands_of_chunks() {
    // 1) OpenAI: 2000 个带 "usage": null 的正文块 + 1 个真实 usage + 1 个空 usage: {}
    let openai_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let openai_cb = openai_events.clone();
    let collector = SseUsageCollector::new(
        std::time::Instant::now(),
        Some(super::super::super::handler_config::codex_stream_usage_event_filter),
        move |events, _| {
            *openai_cb.lock().unwrap() = events;
        },
    );
    let null_chunk =
        r#"{"id":"cmpl-1","model":"gpt-4o","choices":[{"delta":{"content":"aaaa"}}],"usage":null}"#;
    assert!(collector.should_collect(null_chunk));
    collector
        .push(serde_json::from_str(null_chunk).unwrap())
        .await;
    // 首包元数据捕获后，后续 "usage": null 分块在预过滤阶段即直接跳过
    for _ in 0..2000 {
        assert!(!collector.should_collect(null_chunk));
    }
    let final_chunk = r#"{"choices":[],"usage":{"prompt_tokens":320,"completion_tokens":80}}"#;
    assert!(collector.should_collect(final_chunk));
    collector
        .push(serde_json::from_str(final_chunk).unwrap())
        .await;
    collector
        .push(serde_json::json!({"choices": [], "usage": {}}))
        .await;
    collector.finish().await;

    let captured = openai_events.lock().unwrap().clone();
    assert_eq!(
        captured.len(),
        1,
        "collector must retain only compact usage events"
    );
    assert!(
        captured[0].get("choices").is_none(),
        "content payload must be stripped"
    );
    let parsed = TokenUsage::from_openai_stream_events(&captured).unwrap();
    assert_eq!((parsed.input_tokens, parsed.output_tokens), (320, 80));
    assert_eq!(parsed.message_id.as_deref(), Some("cmpl-1"));

    // 2) Gemini: 2000 个带大正文和 usageMetadata 的块，合并为单条 O(1) 事件
    let gemini_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let gemini_cb = gemini_events.clone();
    let collector = SseUsageCollector::new(std::time::Instant::now(), None, move |events, _| {
        *gemini_cb.lock().unwrap() = events;
    });
    for i in 1..=2000u64 {
        let mut chunk = serde_json::json!({
            "responseId": "gem-stream-1",
            "modelVersion": "gemini-2.5-pro",
            "candidates": [{"content": {"parts": [{"text": "payload"}]}}],
            "usageMetadata": {
                "promptTokenCount": 500,
                "candidatesTokenCount": i,
                "totalTokenCount": 500 + i
            }
        });
        if i == 1 {
            chunk["usageMetadata"]["cachedContentTokenCount"] = serde_json::json!(200);
        }
        collector.push(chunk).await;
    }
    collector.finish().await;

    let captured = gemini_events.lock().unwrap().clone();
    assert_eq!(
        captured.len(),
        1,
        "Gemini chunks must collapse into a single merged event"
    );
    assert!(captured[0].get("candidates").is_none());
    let parsed = TokenUsage::from_gemini_stream_chunks(&captured).unwrap();
    assert_eq!(
        (
            parsed.input_tokens,
            parsed.output_tokens,
            parsed.cache_read_tokens
        ),
        (500, 2000, 200)
    );
}

#[tokio::test]
async fn openai_collector_preserves_early_prompt_and_cache_across_17_and_10000_usage_chunks() {
    for total_chunks in [17u32, 10_000u32] {
        let captured_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let cb = captured_events.clone();
        let collector = SseUsageCollector::new(
            std::time::Instant::now(),
            Some(super::super::super::handler_config::codex_stream_usage_event_filter),
            move |events, _| {
                *cb.lock().unwrap() = events;
            },
        );

        // 第 1 帧携带唯一的 prompt_tokens + cached_tokens 证据
        let first = serde_json::json!({
            "id": "cmpl-long",
            "model": "gpt-4o",
            "usage": {
                "prompt_tokens": 120,
                "completion_tokens": 1,
                "prompt_tokens_details": { "cached_tokens": 30 },
                "ext_first": "ignored"
            }
        });
        collector.push(first).await;

        // 后续 (total_chunks - 1) 帧仅携带累计 completion_tokens 与成千上万个不同扩展键
        for i in 2..=total_chunks {
            let delta = serde_json::json!({
                "usage": {
                    "completion_tokens": i,
                    format!("ext_key_{i}"): "x".repeat(64)
                }
            });
            collector.push(delta).await;
        }
        collector.finish().await;

        let events = captured_events.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        let serialized_bytes = serde_json::to_vec(&events).unwrap().len();
        assert!(
            serialized_bytes < 512,
            "retained bytes ({serialized_bytes}) must stay O(1) across {total_chunks} chunks"
        );
        let parsed = TokenUsage::from_openai_stream_events(&events)
            .expect("early prompt and cache evidence must survive arbitrary delta chunks");
        assert_eq!(parsed.input_tokens, 120);
        assert_eq!(parsed.output_tokens, total_chunks);
        assert_eq!(parsed.cache_read_tokens, 30);
        assert!(parsed.cache_read_reported);
        assert_eq!(parsed.message_id.as_deref(), Some("cmpl-long"));
        assert_eq!(parsed.model.as_deref(), Some("gpt-4o"));
    }
}

#[tokio::test]
async fn gemini_collector_bounds_retained_bytes_and_keys_across_10000_extension_frames() {
    let captured_events = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let cb = captured_events.clone();
    let collector = SseUsageCollector::new(std::time::Instant::now(), None, move |events, _| {
        *cb.lock().unwrap() = events;
    });

    for i in 1..=10_000u64 {
        let mut usage_meta = serde_json::json!({
            "promptTokenCount": 500,
            "candidatesTokenCount": i,
            "totalTokenCount": 500 + i
        });
        usage_meta[format!("vendorExtension{i}")] = serde_json::json!("payload-blob-123456");
        if i == 1 {
            usage_meta["cachedContentTokenCount"] = serde_json::json!(200);
        }
        collector
            .push(serde_json::json!({
                "responseId": "gem-10k",
                "modelVersion": "gemini-2.5-pro",
                "usageMetadata": usage_meta
            }))
            .await;
    }
    collector.finish().await;

    let events = captured_events.lock().unwrap().clone();
    assert_eq!(events.len(), 1);
    let usage_obj = events[0]["usageMetadata"].as_object().unwrap();
    assert!(
        usage_obj.len() <= 5,
        "retained usageMetadata keys must stay <= 5, got {}",
        usage_obj.len()
    );
    let serialized_bytes = serde_json::to_vec(&events).unwrap().len();
    assert!(
        serialized_bytes < 512,
        "retained Gemini event bytes ({serialized_bytes}) must stay bounded O(1)"
    );
    let parsed = TokenUsage::from_gemini_stream_chunks(&events).unwrap();
    assert_eq!(
        (
            parsed.input_tokens,
            parsed.output_tokens,
            parsed.cache_read_tokens
        ),
        (500, 10_000, 200)
    );
}
