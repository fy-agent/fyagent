use super::*;

#[test]
fn test_get_model_stats() -> Result<(), AppError> {
    let db = Database::memory()?;

    // 插入测试数据
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "req1",
                "p1",
                "claude",
                "claude-3-sonnet",
                100,
                50,
                "0.01",
                100,
                200,
                1000
            ],
        )?;
    }

    let stats = db.get_model_stats(None, None, None, None, None)?;
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].model, "claude-3-sonnet");
    assert_eq!(stats[0].request_count, 1);

    Ok(())
}

#[test]
fn test_get_model_stats_success_rate_and_speed_per_model() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        let insert = |id: &str,
                      model: &str,
                      output: i64,
                      latency: i64,
                      first: Option<i64>,
                      status: i64,
                      source: &str| {
            conn.execute(
                "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, first_token_ms, status_code, created_at, data_source
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    id, "p1", "claude", model, 10, output, "0", latency, first, status, 1000,
                    source
                ],
            )
        };
        // fast：精确速度 1000 token / 10000 ms，另有一条失败请求
        insert("fast-ok", "fast", 1_000, 11_000, Some(1_000), 200, "proxy")?;
        insert("fast-err", "fast", 0, 500, None, 500, "proxy")?;
        // slow：只有会话日志，估算速度 400 token / 8000 ms
        insert("slow-a", "slow", 400, 8_000, None, 200, "session_log")?;
    }

    let stats = db.get_model_stats(None, None, None, None, None)?;
    let fast = stats.iter().find(|s| s.model == "fast").expect("fast");
    assert_eq!(fast.request_count, 2);
    assert!((fast.success_rate - 50.0).abs() < f32::EPSILON);
    assert_eq!(fast.speed_output_tokens, 1_000);
    assert_eq!(fast.speed_generation_ms, 10_000);
    assert_eq!(fast.est_speed_output_tokens, 0);

    let slow = stats.iter().find(|s| s.model == "slow").expect("slow");
    assert!((slow.success_rate - 100.0).abs() < f32::EPSILON);
    assert_eq!(slow.speed_output_tokens, 0);
    assert_eq!(slow.est_speed_output_tokens, 400);
    assert_eq!(slow.est_speed_duration_ms, 8_000);

    Ok(())
}

#[test]
fn test_get_provider_stats_with_time_filter() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params!["old", "p1", "claude", "claude-3", 100, 50, "0.01", 100, 200, 1000],
        )?;
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params!["new", "p1", "claude", "claude-3", 200, 75, "0.02", 120, 200, 2000],
        )?;
    }

    let stats = db.get_provider_stats(Some(1500), Some(2500), Some("claude"), None, None)?;
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].provider_id, "p1");
    assert_eq!(stats[0].request_count, 1);
    assert_eq!(stats[0].total_tokens, 275);

    Ok(())
}

#[test]
fn test_get_provider_stats_speed_sums_only_eligible_requests() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        let insert = |id: &str, output: i64, latency: i64, first: Option<i64>| {
            conn.execute(
                "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, first_token_ms, status_code, created_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![id, "p1", "claude", "m", 10, output, "0", latency, first, 200, 1000],
            )
        };
        // 计入：1000 token / (11000 - 1000) ms
        insert("ok-a", 1000, 11_000, Some(1_000))?;
        // 计入：300 token / (4000 - 1000) ms
        insert("ok-b", 300, 4_000, Some(1_000))?;
        // 不计：输出不到 100
        insert("short", 50, 2_000, Some(100))?;
        // 不计：没有首字（会话日志 / 非流式）
        insert("no-ttft", 5_000, 9_000, None)?;
        // 不计：耗时不大于首字
        insert("zero-gen", 500, 1_000, Some(1_000))?;
        // 不计：生成窗口不到 100ms，是传输突发
        insert("burst", 500, 1_050, Some(1_000))?;
    }

    let stats = db.get_provider_stats(None, None, None, None, None)?;
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].request_count, 6);
    assert_eq!(stats[0].speed_output_tokens, 1_300);
    assert_eq!(stats[0].speed_generation_ms, 13_000);
    // 路由服务的行没有首字（非流式）也不算估算速度
    assert_eq!(stats[0].est_speed_output_tokens, 0);
    assert_eq!(stats[0].est_speed_duration_ms, 0);

    Ok(())
}

#[test]
fn test_get_provider_stats_estimated_speed_sums_session_rows() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        let insert = |id: &str, output: i64, latency: i64, source: &str| {
            conn.execute(
                "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at, data_source
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![id, "_session", "claude", "m", 10, output, "0", latency, 200, 1000, source],
            )
        };
        // 计入：2000 token / 20000 ms
        insert("ok-a", 2_000, 20_000, "session_log")?;
        // 计入：500 token / 5000 ms
        insert("ok-b", 200, 5_000, "session_log")?;
        // 不计：输出不到 200
        insert("short", 199, 5_000, "session_log")?;
        // 不计：没估出耗时
        insert("no-timing", 3_000, 0, "session_log")?;
        // 不计：耗时不到 1 秒
        insert("too-fast", 800, 900, "session_log")?;
    }

    let stats = db.get_provider_stats(None, None, None, None, None)?;
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].est_speed_output_tokens, 2_200);
    assert_eq!(stats[0].est_speed_duration_ms, 25_000);
    // 估算的不混进精确口径
    assert_eq!(stats[0].speed_output_tokens, 0);
    assert_eq!(stats[0].speed_generation_ms, 0);

    Ok(())
}

#[test]
fn test_get_provider_stats_labels_opencode_session_provider() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "opencode-session",
            "opencode",
            "_opencode_session",
            "opencode-model",
            "opencode_session",
            1000,
            100,
            50,
            0,
            0,
            200,
            "0.01",
        )?;
    }

    let stats = db.get_provider_stats(None, None, Some("opencode"), None, None)?;
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].provider_id, "_opencode_session");
    assert_eq!(stats[0].provider_name, "OpenCode (Session)");

    Ok(())
}

#[test]
fn test_get_provider_stats_excludes_partial_rollup_boundary_days() -> Result<(), AppError> {
    let db = Database::memory()?;
    let start = local_ts(2024, 2, 1, 12, 0, 0);
    let end = local_ts(2024, 2, 3, 12, 0, 0);

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "2024-02-01",
                "claude",
                "p-rollup",
                "claude-3",
                5,
                5,
                500,
                250,
                0,
                0,
                "0.50",
                100
            ],
        )?;
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "2024-02-02",
                "claude",
                "p-rollup",
                "claude-3",
                8,
                7,
                800,
                400,
                0,
                0,
                "0.80",
                120
            ],
        )?;
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "2024-02-03",
                "claude",
                "p-rollup",
                "claude-3",
                12,
                11,
                1200,
                600,
                0,
                0,
                "1.20",
                140
            ],
        )?;
    }

    let stats = db.get_provider_stats(Some(start), Some(end), Some("claude"), None, None)?;
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].provider_id, "p-rollup");
    assert_eq!(stats[0].request_count, 8);
    assert_eq!(stats[0].total_tokens, 1200);

    Ok(())
}

#[test]
fn test_get_daily_trends_respects_shorter_than_24_hours() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "req-short",
                "p1",
                "claude",
                "claude-3",
                100,
                50,
                "0.01",
                100,
                200,
                10_800
            ],
        )?;
    }

    let stats = db.get_daily_trends(Some(0), Some(15 * 60 * 60), Some("claude"), None, None)?;
    assert_eq!(stats.len(), 15);
    assert_eq!(stats[3].request_count, 1);

    Ok(())
}

#[test]
fn test_get_daily_trends_groups_ranges_longer_than_24_hours_by_local_day() -> Result<(), AppError> {
    let db = Database::memory()?;
    let start = local_ts(2024, 3, 1, 12, 0, 0);
    let end = local_ts(2024, 3, 3, 12, 0, 0);

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "day-1-detail",
                "p1",
                "claude",
                "claude-3",
                100,
                50,
                "0.01",
                100,
                200,
                local_ts(2024, 3, 1, 13, 0, 0)
            ],
        )?;
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "day-3-detail",
                "p1",
                "claude",
                "claude-3",
                200,
                75,
                "0.02",
                110,
                200,
                local_ts(2024, 3, 3, 10, 0, 0)
            ],
        )?;
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "2024-03-02",
                "claude",
                "p1",
                "claude-3",
                4,
                4,
                400,
                200,
                0,
                0,
                "0.40",
                120
            ],
        )?;
    }

    let stats = db.get_daily_trends(Some(start), Some(end), Some("claude"), None, None)?;
    assert_eq!(stats.len(), 3);
    assert_eq!(stats[0].request_count, 1);
    assert_eq!(stats[0].total_tokens, 150);
    assert_eq!(stats[1].request_count, 4);
    assert_eq!(stats[1].total_tokens, 600);
    assert_eq!(stats[2].request_count, 1);
    assert_eq!(stats[2].total_tokens, 275);

    Ok(())
}

#[test]
fn test_provider_and_model_stats_tokens_sum_to_summary_real_total() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        // Claude：input 不含缓存。真实消耗 = 100 + 200 + 1000 + 5000
        insert_usage_log(
            &conn,
            "claude-1",
            "claude",
            "p-claude",
            "claude-x",
            "session_log",
            1000,
            100,
            200,
            5000,
            1000,
            200,
            "0.10",
        )?;
        // Codex：input 已含缓存命中 600。真实消耗 = (1000 - 600) + 50 + 600
        insert_usage_log(
            &conn,
            "codex-1",
            "codex",
            "p-codex",
            "gpt-x",
            "codex_session",
            1000,
            1000,
            50,
            600,
            0,
            200,
            "0.05",
        )?;
        // 日汇总行同样要带上缓存。真实消耗 = (900 - 300) + 40 + 300 + 0
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "2020-01-01",
                "codex",
                "p-codex",
                "gpt-x",
                3,
                3,
                900,
                40,
                300,
                0,
                "0.30",
                100
            ],
        )?;
    }

    let summary = db.get_usage_summary(None, None, None, None, None)?;
    assert_eq!(summary.real_total_tokens, 6300 + 1050 + 940);

    let providers = db.get_provider_stats(None, None, None, None, None)?;
    let tokens_of = |id: &str| {
        providers
            .iter()
            .find(|s| s.provider_id == id)
            .map(|s| s.total_tokens)
    };
    assert_eq!(tokens_of("p-claude"), Some(6300));
    assert_eq!(tokens_of("p-codex"), Some(1050 + 940));
    let provider_sum: u64 = providers.iter().map(|s| s.total_tokens).sum();
    assert_eq!(provider_sum, summary.real_total_tokens);

    let models = db.get_model_stats(None, None, None, None, None)?;
    let model_sum: u64 = models.iter().map(|s| s.total_tokens).sum();
    assert_eq!(model_sum, summary.real_total_tokens);

    Ok(())
}

#[test]
fn test_get_model_stats_excludes_partial_rollup_boundary_days() -> Result<(), AppError> {
    let db = Database::memory()?;
    let start = local_ts(2024, 4, 1, 12, 0, 0);
    let end = local_ts(2024, 4, 3, 12, 0, 0);

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "2024-04-01",
                "claude",
                "p1",
                "claude-3-haiku",
                6,
                6,
                600,
                300,
                0,
                0,
                "0.60",
                100
            ],
        )?;
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "2024-04-02",
                "claude",
                "p1",
                "claude-3-haiku",
                9,
                8,
                900,
                450,
                0,
                0,
                "0.90",
                110
            ],
        )?;
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "2024-04-03",
                "claude",
                "p1",
                "claude-3-haiku",
                12,
                11,
                1200,
                600,
                0,
                0,
                "1.20",
                130
            ],
        )?;
    }

    let stats = db.get_model_stats(Some(start), Some(end), Some("claude"), None, None)?;
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].model, "claude-3-haiku");
    assert_eq!(stats[0].request_count, 9);
    assert_eq!(stats[0].total_tokens, 1350);

    Ok(())
}

#[test]
fn daily_trends_24h_boundary_accumulates_into_bucket_23_instead_of_overwriting(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let end_ts = 1_700_086_400i64;
    let start_ts = end_ts - 24 * 60 * 60;
    {
        let conn = lock_conn!(db.conn);
        for i in 0..5 {
            conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        total_cost_usd, latency_ms, status_code, created_at
                     ) VALUES (?1, 'p1', 'claude', 'claude-sonnet-4-5', 100, 10, 20, 4, '0.01', 10, 200, ?2)",
                    params![format!("b23-{i}"), end_ts - 600 + i],
                )?;
        }
        conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at
                 ) VALUES ('b23-boundary', 'p1', 'claude', 'claude-sonnet-4-5', 10, 5, 30, 6, '0.02', 10, 200, ?1)",
                params![end_ts],
            )?;
    }

    let trends = db.get_daily_trends(Some(start_ts), Some(end_ts), None, None, None)?;
    assert_eq!(trends.len(), 24);
    assert_eq!(trends[23].request_count, 6);
    assert_eq!(trends[23].total_input_tokens, 510);
    assert_eq!(trends[23].total_output_tokens, 55);
    assert_eq!(trends[23].total_cache_read_tokens, 130);
    assert_eq!(trends[23].total_cache_creation_tokens, 26);
    // 趋势图 total_tokens 遵循小时/日聚合统一口径：fresh_input + output（缓存读写单独列示）
    assert_eq!(trends[23].total_tokens, 510 + 55);
    assert_eq!(trends[23].total_cost, "0.070000");
    Ok(())
}
