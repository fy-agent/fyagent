use super::*;

#[test]
fn test_get_usage_summary() -> Result<(), AppError> {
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
            params!["req1", "p1", "claude", "claude-3", 100, 50, "0.01", 100, 200, 1000],
        )?;
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params!["req2", "p1", "claude", "claude-3", 200, 100, "0.02", 150, 200, 2000],
        )?;
    }

    let summary = db.get_usage_summary(None, None, None, None, None)?;
    assert_eq!(summary.total_requests, 2);
    assert_eq!(summary.success_rate, 100.0);

    Ok(())
}

#[test]
fn test_get_session_usage_summary_counts_only_session_log_rows() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        // (request_id, app_type, session_id, data_source, input, output, cache_read, cost)
        let rows = [
            (
                "s1",
                "claude",
                "sess-a",
                "session_log",
                10,
                200,
                5000,
                "0.10",
            ),
            (
                "s2",
                "claude-desktop",
                "sess-a",
                "session_log",
                20,
                300,
                7000,
                "0.20",
            ),
            // 代理行即便会话 ID 相同也不数，避免与会话日志重复
            ("p1", "claude", "sess-a", "proxy", 10, 200, 5000, "0.10"),
            ("s3", "claude", "sess-b", "session_log", 1, 1, 1, "9.00"),
            ("s4", "codex", "sess-a", "codex_session", 1, 1, 0, "9.00"),
        ];
        for (id, app, session, source, input, output, cache_read, cost) in rows {
            conn.execute(
                "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, cache_read_tokens, total_cost_usd,
                        latency_ms, status_code, created_at, session_id, data_source
                    ) VALUES (?, 'p1', ?, 'claude-x', ?, ?, ?, ?, 0, 200, 1000, ?, ?)",
                params![id, app, input, output, cache_read, cost, session, source],
            )?;
        }
    }

    let summary = db.get_session_usage_summary("claude", "sess-a")?;
    assert_eq!(summary.total_requests, 2);
    assert_eq!(summary.real_total_tokens, 10 + 200 + 5000 + 20 + 300 + 7000);
    assert_eq!(summary.total_cost, "0.300000");

    let empty = db.get_session_usage_summary("claude", "missing")?;
    assert_eq!(empty.total_requests, 0);

    Ok(())
}

#[test]
fn test_get_session_usage_summary_includes_proxy_takeover_and_codex_prefix() -> Result<(), AppError>
{
    let db = Database::memory()?;
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, cache_read_tokens, total_cost_usd,
                    latency_ms, status_code, created_at, session_id, data_source
                ) VALUES
                    ('p-claude', 'p1', 'claude', 'claude-sonnet-4-6', 100, 40, 200, '0.15', 0, 200, 1000, 'sess-proxy', 'proxy'),
                    ('p-codex', 'p1', 'codex', 'gpt-5.4', 500, 50, 200, '0.25', 0, 200, 1000, 'codex_thread-abc', 'proxy')",
                [],
            )?;
    }

    let claude = db.get_session_usage_summary("claude", "sess-proxy")?;
    assert_eq!(claude.total_requests, 1);
    assert_eq!(claude.real_total_tokens, 340);
    assert_eq!(claude.total_cost, "0.150000");

    let codex = db.get_session_usage_summary("codex", "thread-abc")?;
    assert_eq!(codex.total_requests, 1);
    assert_eq!(codex.total_input_tokens, 300);
    assert_eq!(codex.total_output_tokens, 50);
    assert_eq!(codex.total_cache_read_tokens, 200);
    assert_eq!(codex.real_total_tokens, 550);
    Ok(())
}

#[test]
fn test_get_usage_summary_excludes_partial_rollup_boundary_days() -> Result<(), AppError> {
    let db = Database::memory()?;
    let start = local_ts(2024, 1, 1, 12, 0, 0);
    let end = local_ts(2024, 1, 3, 12, 0, 0);

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "2024-01-01",
                "claude",
                "p1",
                "claude-3",
                10,
                10,
                1000,
                500,
                0,
                0,
                "1.00",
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
                "2024-01-02",
                "claude",
                "p1",
                "claude-3",
                20,
                19,
                2000,
                1000,
                0,
                0,
                "2.00",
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
                "2024-01-03",
                "claude",
                "p1",
                "claude-3",
                30,
                29,
                3000,
                1500,
                0,
                0,
                "3.00",
                140
            ],
        )?;
    }

    let summary = db.get_usage_summary(Some(start), Some(end), Some("claude"), None, None)?;
    assert_eq!(summary.total_requests, 20);
    assert_eq!(summary.total_input_tokens, 2000);
    assert_eq!(summary.total_output_tokens, 1000);

    Ok(())
}

#[test]
fn test_provider_and_model_filters_cover_detail_and_rollup() -> Result<(), AppError> {
    let db = Database::memory()?;
    let detail_ts = local_ts(2026, 6, 10, 12, 0, 0);

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config) VALUES
                 ('prov-a', 'claude', 'Packy', '{}'),
                 ('prov-b', 'claude', 'DeepSeek', '{}')",
            [],
        )?;

        insert_usage_log(
            &conn,
            "a-1",
            "claude",
            "prov-a",
            "claude-sonnet-4-6",
            "proxy",
            detail_ts,
            100,
            10,
            0,
            0,
            200,
            "1.0",
        )?;
        insert_usage_log(
            &conn,
            "b-1",
            "claude",
            "prov-b",
            "deepseek-v3",
            "proxy",
            detail_ts,
            200,
            20,
            0,
            0,
            200,
            "2.0",
        )?;
        // 会话占位行：providers 表无此 id，展示名走 CASE 映射。
        insert_usage_log(
            &conn,
            "s-1",
            "claude",
            "_session",
            "claude-sonnet-4-6",
            "session_log",
            detail_ts,
            999,
            99,
            0,
            0,
            200,
            "0.5",
        )?;
        // 计价模型与请求模型不同的行：模型筛选必须按有效计价模型命中。
        insert_usage_log(
            &conn,
            "a-2",
            "claude",
            "prov-a",
            "alias-model",
            "proxy",
            detail_ts,
            50,
            5,
            0,
            0,
            200,
            "0.3",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs SET pricing_model = 'real-model' WHERE request_id = 'a-2'",
            [],
        )?;

        // rollup 历史日行：无范围过滤时全部计入。
        conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES
                ('2026-06-08', 'claude', 'prov-a', 'claude-sonnet-4-6', 5, 5, 500, 50, 0, 0, '5.0', 100),
                ('2026-06-08', 'claude', 'prov-b', 'deepseek-v3', 7, 7, 700, 70, 0, 0, '7.0', 100)",
                [],
            )?;
    }

    // ① 汇总按 Provider 展示名过滤：明细 + rollup 都命中。
    let packy = db.get_usage_summary(None, None, None, Some("Packy"), None)?;
    assert_eq!(packy.total_requests, 7, "a-1 + a-2 + rollup 5");

    // ② 汇总按模型过滤（有效计价模型口径）。
    let deepseek = db.get_usage_summary(None, None, None, None, Some("deepseek-v3"))?;
    assert_eq!(deepseek.total_requests, 8, "b-1 + rollup 7");

    // ③ pricing_model 优先于 model：alias-model 查不到，real-model 查得到。
    let by_alias = db.get_usage_summary(None, None, None, None, Some("alias-model"))?;
    assert_eq!(by_alias.total_requests, 0);
    let by_real = db.get_usage_summary(None, None, None, None, Some("real-model"))?;
    assert_eq!(by_real.total_requests, 1);

    // ④ 会话占位行可按可读名选中。
    let session = db.get_usage_summary(None, None, None, Some("Claude (Session)"), None)?;
    assert_eq!(session.total_requests, 1);

    // ⑤ Provider 统计 + 模型过滤：只剩 DeepSeek 一行。
    let provider_stats = db.get_provider_stats(None, None, None, None, Some("deepseek-v3"))?;
    assert_eq!(provider_stats.len(), 1);
    assert_eq!(provider_stats[0].provider_name, "DeepSeek");
    assert_eq!(provider_stats[0].request_count, 8);

    // ⑥ 模型统计 + Provider 过滤：只剩 Packy 名下的模型。
    let model_stats = db.get_model_stats(None, None, None, Some("Packy"), None)?;
    let models: Vec<&str> = model_stats.iter().map(|m| m.model.as_str()).collect();
    assert!(models.contains(&"claude-sonnet-4-6"));
    assert!(models.contains(&"real-model"));
    assert!(!models.contains(&"deepseek-v3"));

    // ⑦ 分应用汇总（Hero 卡片数据源）同样受过滤影响。
    let by_app = db.get_usage_summary_by_app(None, None, Some("Packy"), None)?;
    assert_eq!(by_app.len(), 1);
    assert_eq!(by_app[0].app_type, "claude");
    assert_eq!(by_app[0].summary.total_requests, 7);

    // ⑧ 趋势（>24h 走天分桶 + rollup 分支）。
    let t_start = local_ts(2026, 6, 8, 0, 0, 0);
    let t_end = local_ts(2026, 6, 10, 23, 59, 0);
    let trends = db.get_daily_trends(Some(t_start), Some(t_end), None, Some("Packy"), None)?;
    let total_req: u64 = trends.iter().map(|d| d.request_count).sum();
    assert_eq!(total_req, 7, "明细 2 + rollup 5");

    // ⑨ 趋势 ≤24h 走小时分桶分支（?1/?2/?3 编号参数与追加过滤混用的路径），
    //    同时验证 Provider + 模型组合过滤。
    let h_start = local_ts(2026, 6, 10, 0, 0, 0);
    let h_end = local_ts(2026, 6, 10, 20, 0, 0);
    let hourly = db.get_daily_trends(
        Some(h_start),
        Some(h_end),
        None,
        Some("Packy"),
        Some("claude-sonnet-4-6"),
    )?;
    let hourly_req: u64 = hourly.iter().map(|d| d.request_count).sum();
    assert_eq!(hourly_req, 1, "仅 a-1 命中（a-2 计价模型不同）");

    // ⑩ 请求日志列表与下拉同口径：精确名 + 有效计价模型。
    let logs = db.get_request_logs(
        &LogFilters {
            provider_name: Some("Packy".to_string()),
            model: Some("real-model".to_string()),
            ..Default::default()
        },
        0,
        10,
    )?;
    assert_eq!(logs.total, 1);
    assert_eq!(logs.data[0].request_id, "a-2");

    Ok(())
}

#[test]
fn test_get_usage_summary_includes_end_day_rollup_for_minute_precision_end_time(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let start = local_ts(2024, 1, 1, 0, 0, 0);
    let end = local_ts(2024, 1, 2, 23, 59, 0);

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                "2024-01-01",
                "claude",
                "p1",
                "claude-3",
                10,
                10,
                1000,
                500,
                0,
                0,
                "1.00",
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
                "2024-01-02",
                "claude",
                "p1",
                "claude-3",
                20,
                19,
                2000,
                1000,
                0,
                0,
                "2.00",
                120
            ],
        )?;
    }

    let summary = db.get_usage_summary(Some(start), Some(end), Some("claude"), None, None)?;
    assert_eq!(summary.total_requests, 30);
    assert_eq!(summary.total_input_tokens, 3000);
    assert_eq!(summary.total_output_tokens, 1500);

    Ok(())
}
