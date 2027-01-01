use super::*;

#[test]
fn test_effective_filter_keeps_legacy_null_data_source_proxy_rows() -> Result<(), AppError> {
    let conn = Connection::open_in_memory()?;
    create_legacy_nullable_logs_table(&conn)?;
    conn.execute(
        "INSERT INTO proxy_request_logs (
                request_id, app_type, model, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, status_code, created_at, data_source
            ) VALUES ('legacy-proxy', 'codex', 'gpt-5.5', 10, 2, 1, 0, 200, 1000, NULL)",
        [],
    )?;

    let filter = effective_usage_log_filter("l");
    let sql = format!("SELECT COUNT(*) FROM proxy_request_logs l WHERE {filter}");
    let count: i64 = conn.query_row(&sql, [], |row| row.get(0))?;
    assert_eq!(count, 1);

    Ok(())
}

/// 日志总数缓存：没有写入时复用；插入、删除或结束时间推后有新行时都要重数。
#[test]
fn test_request_log_total_cache_invalidates_on_writes() -> Result<(), AppError> {
    let db = Database::memory()?;
    let insert = |id: &str, created_at: i64| -> Result<(), AppError> {
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            id,
            "claude",
            "anthropic",
            "claude-sonnet-4-5",
            "proxy",
            created_at,
            10,
            2,
            0,
            0,
            200,
            "0.01",
        )
    };
    insert("a", 1_000)?;
    insert("b", 2_000)?;

    let mut filters = LogFilters {
        start_date: Some(0),
        end_date: Some(5_000),
        ..LogFilters::default()
    };
    assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 2);
    // 没有写入：复用缓存，结果不变
    assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 2);

    // 插入后必须重数
    insert("c", 3_000)?;
    assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 3);

    // 删除后也要重数
    {
        let conn = lock_conn!(db.conn);
        conn.execute("DELETE FROM proxy_request_logs WHERE request_id = 'a'", [])?;
    }
    assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 2);

    // 结束时间往后推：新增区间里没有行就复用，有行（之前就存在的未来时间行）就重数
    filters.end_date = Some(6_000);
    assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 2);
    insert("d", 9_000)?;
    filters.end_date = Some(5_000);
    assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 2);
    filters.end_date = Some(10_000);
    assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 3);

    Ok(())
}

/// 范围版去重条件不管选哪种写法，结果都必须和逐行 EXISTS 的原写法一致。
#[test]
fn test_range_filter_matches_original_dedup() -> Result<(), AppError> {
    let conn = Connection::open_in_memory()?;
    create_legacy_nullable_logs_table(&conn)?;
    // request_id, app_type, model, input, output, cache_read, cache_creation,
    // status_code, created_at, data_source
    type LogRow = (
        &'static str,
        &'static str,
        &'static str,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        Option<&'static str>,
    );
    let rows: &[LogRow] = &[
        // 和 proxy-1 重复（应被去掉）
        (
            "p1",
            "claude",
            "opus",
            10,
            2,
            1,
            5,
            200,
            1000,
            Some("proxy"),
        ),
        (
            "s1",
            "claude",
            "opus",
            10,
            2,
            1,
            5,
            200,
            1100,
            Some("session_log"),
        ),
        // claude-desktop 的代理行也能去掉 claude 会话行
        (
            "p2",
            "claude-desktop",
            "sonnet",
            20,
            3,
            0,
            0,
            200,
            5000,
            Some("proxy"),
        ),
        (
            "s2",
            "claude",
            "SONNET",
            20,
            3,
            0,
            0,
            200,
            5300,
            Some("session_log"),
        ),
        // codex 会话没有 cache_creation：0 视作未知
        ("p3", "codex", "gpt", 30, 4, 2, 9, 200, 9000, Some("proxy")),
        (
            "s3",
            "codex",
            "gpt",
            30,
            4,
            2,
            0,
            200,
            9100,
            Some("codex_session"),
        ),
        // 超出 10 分钟窗口：保留
        (
            "s4",
            "claude",
            "opus",
            10,
            2,
            1,
            5,
            200,
            1000 + 601,
            Some("session_log"),
        ),
        // 代理行失败：不参与去重，会话行保留
        (
            "p5",
            "claude",
            "haiku",
            7,
            7,
            7,
            7,
            500,
            20000,
            Some("proxy"),
        ),
        (
            "s5",
            "claude",
            "haiku",
            7,
            7,
            7,
            7,
            200,
            20010,
            Some("session_log"),
        ),
        // 模型名 unknown 也算匹配
        ("p6", "claude", "unknown", 8, 8, 8, 8, 200, 30000, None),
        (
            "s6",
            "claude",
            "opus",
            8,
            8,
            8,
            8,
            200,
            30010,
            Some("session_log"),
        ),
        // 不相关的会话行，让会话行多于代理行
        (
            "s7",
            "claude",
            "opus",
            1,
            1,
            1,
            1,
            200,
            40000,
            Some("session_log"),
        ),
        (
            "s8",
            "claude",
            "opus",
            2,
            2,
            2,
            2,
            200,
            40001,
            Some("session_log"),
        ),
        (
            "s9",
            "claude",
            "opus",
            3,
            3,
            3,
            3,
            200,
            40002,
            Some("session_log"),
        ),
    ];
    for r in rows {
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, app_type, model, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, status_code, created_at, data_source
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![r.0, r.1, r.2, r.3, r.4, r.5, r.6, r.7, r.8, r.9],
        )?;
    }

    let ids = |filter: &str, start: i64, end: i64| -> Result<Vec<String>, AppError> {
        let sql = format!(
            "SELECT request_id FROM proxy_request_logs l
                 WHERE l.created_at BETWEEN ?1 AND ?2 AND {filter}
                 ORDER BY request_id"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![start, end], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    };

    let original = effective_usage_log_filter("l");
    // 全量（代理少于会话 → NOT IN）、只含代理行、只含会话行（直接跳过）
    for (start, end) in [(0, 50000), (900, 1050), (40000, 40002), (1100, 9100)] {
        let ranged = effective_usage_log_filter_for_range(&conn, "l", Some(start), Some(end))?;
        assert_eq!(
            ids(&ranged, start, end)?,
            ids(&original, start, end)?,
            "range {start}..{end}"
        );
    }
    let all = effective_usage_log_filter_for_range(&conn, "l", None, None)?;
    assert!(all.contains("NOT IN"));
    assert_eq!(ids(&all, 0, 50000)?, ids(&original, 0, 50000)?);
    assert_eq!(
        ids(&all, 0, 50000)?,
        vec!["p1", "p2", "p3", "p5", "p6", "s4", "s5", "s7", "s8", "s9"]
    );

    Ok(())
}

#[test]
fn test_matching_proxy_log_treats_legacy_null_data_source_as_proxy() -> Result<(), AppError> {
    let conn = Connection::open_in_memory()?;
    create_legacy_nullable_logs_table(&conn)?;
    conn.execute(
        "INSERT INTO proxy_request_logs (
                request_id, app_type, model, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, status_code, created_at, data_source
            ) VALUES ('legacy-proxy', 'codex', 'gpt-5.5', 10, 2, 1, 0, 200, 1000, NULL)",
        [],
    )?;

    let key = DedupKey {
        app_type: "codex",
        model: "gpt-5.5",
        input_tokens: 10,
        output_tokens: 2,
        cache_read_tokens: 1,
        cache_creation_tokens: 0,
        created_at: 1000,
    };
    assert!(has_matching_proxy_usage_log(&conn, &key)?);

    Ok(())
}

#[test]
fn test_matching_proxy_log_matches_claude_desktop_for_claude_session() -> Result<(), AppError> {
    let conn = Connection::open_in_memory()?;
    create_legacy_nullable_logs_table(&conn)?;
    conn.execute(
            "INSERT INTO proxy_request_logs (
                request_id, app_type, model, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, status_code, created_at, data_source
            ) VALUES ('desktop-proxy', 'claude-desktop', 'claude-sonnet-4-5', 100, 20, 10, 5, 200, 1000, 'proxy')",
            [],
        )?;

    let key = DedupKey {
        app_type: "claude",
        model: "claude-sonnet-4-5",
        input_tokens: 100,
        output_tokens: 20,
        cache_read_tokens: 10,
        cache_creation_tokens: 5,
        created_at: 1060,
    };
    assert!(has_matching_proxy_usage_log(&conn, &key)?);

    let mut outside_window = key;
    outside_window.created_at = 1_601;
    assert!(!has_matching_proxy_usage_log(&conn, &outside_window)?);

    let mut different_model = key;
    different_model.model = "claude-opus-4-5";
    assert!(!has_matching_proxy_usage_log(&conn, &different_model)?);

    let mut different_input = key;
    different_input.input_tokens += 1;
    assert!(!has_matching_proxy_usage_log(&conn, &different_input)?);

    let mut different_cache_creation = key;
    different_cache_creation.cache_creation_tokens += 1;
    assert!(!has_matching_proxy_usage_log(
        &conn,
        &different_cache_creation
    )?);

    Ok(())
}

#[test]
fn test_effective_filter_dedups_claude_session_against_desktop_proxy() -> Result<(), AppError> {
    let conn = Connection::open_in_memory()?;
    create_legacy_nullable_logs_table(&conn)?;
    conn.execute_batch(
            "INSERT INTO proxy_request_logs (
                request_id, app_type, model, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, status_code, created_at, data_source
            ) VALUES
                ('desktop-proxy', 'claude-desktop', 'claude-sonnet-4-5', 100, 20, 10, 5, 200, 1000, 'proxy'),
                ('claude-session', 'claude', 'claude-sonnet-4-5', 100, 20, 10, 5, 200, 1060, 'session_log');",
        )?;

    let filter = effective_usage_log_filter("l");
    let sql = format!("SELECT request_id FROM proxy_request_logs l WHERE {filter}");
    let request_ids = conn
        .prepare(&sql)?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(request_ids, vec!["desktop-proxy"]);

    Ok(())
}

#[test]
fn test_claude_desktop_folds_into_claude_for_display() -> Result<(), AppError> {
    let db = Database::memory()?;
    let ts = local_ts(2026, 6, 10, 12, 0, 0);

    {
        let conn = lock_conn!(db.conn);
        // 一条 Claude Code 行 + 一条 Claude Desktop 网关行，同一时间窗。
        insert_usage_log(
            &conn,
            "cc-1",
            "claude",
            "p-claude",
            "claude-sonnet-4-5",
            "proxy",
            ts,
            100,
            10,
            0,
            0,
            200,
            "0.5",
        )?;
        insert_usage_log(
            &conn,
            "cd-1",
            "claude-desktop",
            "p-desktop",
            "claude-opus-4-8",
            "proxy",
            ts,
            200,
            20,
            0,
            0,
            200,
            "1.5",
        )?;
    }

    // ① 分应用汇总：desktop 折叠进 claude，不再单列 claude-desktop 桶。
    let by_app = db.get_usage_summary_by_app(None, None, None, None)?;
    assert_eq!(by_app.len(), 1, "应只剩一个合并后的 claude 桶");
    assert_eq!(by_app[0].app_type, "claude");
    assert_eq!(by_app[0].summary.total_requests, 2, "两条行都计入 claude");
    assert!(
        !by_app.iter().any(|a| a.app_type == "claude-desktop"),
        "不应再出现 claude-desktop 桶"
    );

    // ② 选中 claude 过滤：汇总应同时覆盖 desktop 行。
    let claude_summary = db.get_usage_summary(None, None, Some("claude"), None, None)?;
    assert_eq!(claude_summary.total_requests, 2);

    // ③ 请求日志按 claude 过滤返回两行，且 desktop 行投影仍是原始 app_type。
    let logs = db.get_request_logs(
        &LogFilters {
            app_type: Some("claude".to_string()),
            ..Default::default()
        },
        0, // 页码从 0 开始
        50,
    )?;
    assert_eq!(logs.total, 2, "claude 过滤含 desktop 行");
    assert!(
        logs.data.iter().any(|r| r.app_type == "claude-desktop"),
        "详情面板需要看到真实入口，行投影不可被折叠"
    );

    // ④ 折叠不外溢：codex 过滤为空。
    let codex_summary = db.get_usage_summary(None, None, Some("codex"), None, None)?;
    assert_eq!(codex_summary.total_requests, 0);

    Ok(())
}
