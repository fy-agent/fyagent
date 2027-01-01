use super::*;

#[test]
fn test_effective_usage_dedup_prefers_proxy_for_session_sources() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "codex-proxy",
            "codex",
            "openai",
            "GPT-5.4",
            "proxy",
            10_000,
            100,
            20,
            10,
            7,
            200,
            "0.10",
        )?;
        insert_usage_log(
            &conn,
            "codex-session-dup",
            "codex",
            "_codex_session",
            "gpt-5.4",
            "codex_session",
            10_060,
            100,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
        insert_usage_log(
            &conn,
            "claude-proxy",
            "claude",
            "openai-compatible",
            "claude-sonnet-4-5",
            "proxy",
            25_000,
            300,
            60,
            20,
            5,
            200,
            "0.30",
        )?;
        insert_usage_log(
            &conn,
            "claude-session-dup",
            "claude",
            "_session",
            "claude-sonnet-4-5",
            "session_log",
            25_060,
            300,
            60,
            20,
            5,
            200,
            "0.30",
        )?;
        insert_usage_log(
            &conn,
            "gemini-proxy",
            "gemini",
            "google",
            "gemini-2.5-pro",
            "proxy",
            20_000,
            200,
            40,
            30,
            0,
            200,
            "0.20",
        )?;
        insert_usage_log(
            &conn,
            "gemini-session-dup",
            "gemini",
            "_gemini_session",
            "gemini-2.5-pro",
            "gemini_session",
            20_060,
            200,
            40,
            30,
            0,
            200,
            "0.20",
        )?;
        insert_usage_log(
            &conn,
            "codex-session-only",
            "codex",
            "_codex_session",
            "gpt-5.4",
            "codex_session",
            30_000,
            50,
            5,
            0,
            0,
            200,
            "0.02",
        )?;
    }

    let summary = db.get_usage_summary(None, None, None, None, None)?;
    assert_eq!(summary.total_requests, 4);
    // codex-proxy contributes 100-10=90; gemini-proxy contributes 200-30=170
    // (both cache-inclusive providers). claude-proxy=300, codex-session-only=50.
    // 90 + 170 + 300 + 50 = 610.
    assert_eq!(summary.total_input_tokens, 610);
    assert_eq!(summary.total_output_tokens, 125);
    assert_eq!(summary.total_cache_read_tokens, 60);
    assert_eq!(summary.total_cache_creation_tokens, 12);
    // real_total = fresh_input(610) + output(125) + cache_create(12) + cache_read(60) = 807
    assert_eq!(summary.real_total_tokens, 807);
    // hit_rate = 60 / (610 + 12 + 60) = 60 / 682
    let expected_hit_rate = 60.0_f64 / 682.0_f64;
    assert!((summary.cache_hit_rate - expected_hit_rate).abs() < 1e-9);

    let trends = db.get_daily_trends(Some(0), Some(40_000), None, None, None)?;
    assert_eq!(trends.iter().map(|stat| stat.request_count).sum::<u64>(), 4);

    let provider_stats = db.get_provider_stats(None, None, None, None, None)?;
    assert_eq!(
        provider_stats
            .iter()
            .map(|stat| stat.request_count)
            .sum::<u64>(),
        4
    );
    assert!(provider_stats
        .iter()
        .any(|stat| stat.provider_id == "_codex_session" && stat.request_count == 1));
    assert!(!provider_stats
        .iter()
        .any(|stat| stat.provider_id == "_gemini_session"));
    assert!(!provider_stats
        .iter()
        .any(|stat| stat.provider_id == "_session"));

    let model_stats = db.get_model_stats(None, None, None, None, None)?;
    assert_eq!(
        model_stats
            .iter()
            .map(|stat| stat.request_count)
            .sum::<u64>(),
        4
    );

    let logs = db.get_request_logs(&LogFilters::default(), 0, 10)?;
    let request_ids: Vec<&str> = logs
        .data
        .iter()
        .map(|log| log.request_id.as_str())
        .collect();
    assert_eq!(logs.total, 4);
    assert!(request_ids.contains(&"codex-proxy"));
    assert!(request_ids.contains(&"claude-proxy"));
    assert!(request_ids.contains(&"gemini-proxy"));
    assert!(request_ids.contains(&"codex-session-only"));
    assert!(!request_ids.contains(&"codex-session-dup"));
    assert!(!request_ids.contains(&"claude-session-dup"));
    assert!(!request_ids.contains(&"gemini-session-dup"));

    let breakdown = crate::services::session_usage::get_data_source_breakdown(&db)?;
    let proxy_count = breakdown
        .iter()
        .find(|item| item.data_source == "proxy")
        .map(|item| item.request_count);
    let codex_session_count = breakdown
        .iter()
        .find(|item| item.data_source == "codex_session")
        .map(|item| item.request_count);
    let gemini_session_count = breakdown
        .iter()
        .find(|item| item.data_source == "gemini_session")
        .map(|item| item.request_count);
    let session_log_count = breakdown
        .iter()
        .find(|item| item.data_source == "session_log")
        .map(|item| item.request_count);
    assert_eq!(proxy_count, Some(3));
    assert_eq!(codex_session_count, Some(1));
    assert_eq!(gemini_session_count, None);
    assert_eq!(session_log_count, None);

    Ok(())
}

#[test]
fn test_effective_usage_dedup_keeps_non_matching_session_rows() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "proxy-base",
            "codex",
            "openai",
            "gpt-5.4",
            "proxy",
            10_000,
            100,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
        insert_usage_log(
            &conn,
            "session-outside-window",
            "codex",
            "_codex_session",
            "gpt-5.4",
            "codex_session",
            10_601,
            100,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
        insert_usage_log(
            &conn,
            "session-token-mismatch",
            "codex",
            "_codex_session",
            "gpt-5.4",
            "codex_session",
            10_060,
            101,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
        insert_usage_log(
            &conn,
            "session-app-mismatch",
            "gemini",
            "_gemini_session",
            "gpt-5.4",
            "gemini_session",
            10_060,
            100,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
        insert_usage_log(
            &conn,
            "session-model-mismatch",
            "codex",
            "_codex_session",
            "different-model",
            "codex_session",
            10_060,
            100,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
        insert_usage_log(
            &conn,
            "proxy-error",
            "codex",
            "openai",
            "gpt-5.4",
            "proxy",
            20_000,
            300,
            60,
            0,
            0,
            500,
            "0.00",
        )?;
        insert_usage_log(
            &conn,
            "session-matches-error-proxy",
            "codex",
            "_codex_session",
            "gpt-5.4",
            "codex_session",
            20_060,
            300,
            60,
            0,
            0,
            200,
            "0.30",
        )?;
        insert_usage_log(
            &conn,
            "claude-proxy-cache-creation",
            "claude",
            "anthropic",
            "claude-sonnet-4-5",
            "proxy",
            30_000,
            100,
            20,
            10,
            5,
            200,
            "0.10",
        )?;
        insert_usage_log(
            &conn,
            "claude-session-cache-creation-mismatch",
            "claude",
            "_session",
            "claude-sonnet-4-5",
            "session_log",
            30_060,
            100,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
    }

    let summary = db.get_usage_summary(None, None, None, None, None)?;
    assert_eq!(summary.total_requests, 9);

    let logs = db.get_request_logs(&LogFilters::default(), 0, 10)?;
    let request_ids: Vec<&str> = logs
        .data
        .iter()
        .map(|log| log.request_id.as_str())
        .collect();
    assert_eq!(logs.total, 9);
    assert!(request_ids.contains(&"session-outside-window"));
    assert!(request_ids.contains(&"session-token-mismatch"));
    assert!(request_ids.contains(&"session-app-mismatch"));
    assert!(request_ids.contains(&"session-model-mismatch"));
    assert!(request_ids.contains(&"session-matches-error-proxy"));
    assert!(request_ids.contains(&"claude-session-cache-creation-mismatch"));

    Ok(())
}
