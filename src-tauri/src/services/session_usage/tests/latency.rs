#![cfg(test)]
use super::*;

#[test]
fn test_latency_start_is_found_before_the_cursor() -> Result<(), AppError> {
    // 工具结果先落盘、被上一轮同步读走；回复结束时才整条写出，
    // 它的起点行在游标前面
    let db = Database::memory()?;
    let (tmp, file) = temp_session_file();
    let before = [
        chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
        chain_line("attachment", 2, Some(1), "2026-06-07T13:00:00.003Z"),
    ];
    fs::write(&file, before.join("\n") + "\n").unwrap();
    let first = sync_with_cursor(&db, &file)?;
    assert_eq!(first.imported, 0);

    let mut content = fs::read(&file).unwrap();
    content.extend_from_slice(
        format!(
            "{}\n",
            assistant_block("msg_t", 3, 2, 0, "2026-06-07T13:00:09.000Z")
        )
        .as_bytes(),
    );
    fs::write(&file, &content).unwrap();
    bump_mtime(&file);
    let second = sync_with_cursor(&db, &file)?;
    assert_eq!(second.imported, 1);
    assert_eq!(latency_of(&db, "msg_t"), 9_000);

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_latency_is_not_estimated_without_a_reliable_start() -> Result<(), AppError> {
    let db = Database::memory()?;
    let (tmp, file) = temp_session_file();
    let lines = [
        chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
        // 看不到第一块：最先出现的是第 2 块，它的父行是插进来的工具结果
        assistant_block("msg_no_first", 2, 1, 2, "2026-06-07T13:00:09.000Z"),
        // 父行不在文件里
        assistant_block("msg_orphan", 3, 9, 0, "2026-06-07T13:00:20.000Z"),
        // 起点和结束挨得太近，不像一次真实请求
        chain_line("user", 4, None, "2026-06-07T13:01:00.000Z"),
        assistant_block("msg_instant", 5, 4, 0, "2026-06-07T13:01:00.020Z"),
    ];
    fs::write(&file, lines.join("\n") + "\n").unwrap();

    let file_sync = sync_single_file(&db, &file, None)?;
    assert_eq!(file_sync.imported, 3);
    assert_eq!(latency_of(&db, "msg_no_first"), 0);
    assert_eq!(latency_of(&db, "msg_orphan"), 0);
    assert_eq!(latency_of(&db, "msg_instant"), 0);

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_partial_subagent_reply_is_completed_by_its_final_block() -> Result<(), AppError> {
    let first_block = [
        chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
        // 逐块写：第一块落盘时输出 token 还只是开头的几个
        assistant_block_with("msg_s", 2, 1, 0, "2026-06-07T13:00:02.000Z", 5, false),
    ];
    let final_block = [assistant_block_with(
        "msg_s",
        3,
        2,
        1,
        "2026-06-07T13:00:30.000Z",
        4_660,
        true,
    )];

    // 同步恰好落在两块之间
    let db = Database::memory()?;
    let (tmp, file) = temp_session_file();
    append_lines(&file, &first_block);
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
    assert_eq!(
        stored_row(&db, "msg_s").map(|row| (row.0, row.2)),
        Some((5, 0))
    );
    append_lines(&file, &final_block);
    let second = sync_with_cursor(&db, &file)?;
    assert_eq!((second.imported, second.skipped), (1, 0));

    // 对照：整条回复在一轮同步里读到
    let whole_db = Database::memory()?;
    let (whole_tmp, whole_file) = temp_session_file();
    append_lines(&whole_file, &first_block);
    append_lines(&whole_file, &final_block);
    sync_with_cursor(&whole_db, &whole_file)?;

    let completed = stored_row(&db, "msg_s");
    assert_eq!(completed, stored_row(&whole_db, "msg_s"));
    assert_eq!(completed.map(|row| (row.0, row.2)), Some((4_660, 30_000)));

    // 再同步一轮不会重复补
    bump_mtime(&file);
    let third = sync_with_cursor(&db, &file)?;
    assert_eq!((third.imported, third.skipped), (0, 0));

    fs::remove_dir_all(&tmp).ok();
    fs::remove_dir_all(&whole_tmp).ok();
    Ok(())
}

#[test]
fn test_latency_is_extended_when_later_blocks_arrive() -> Result<(), AppError> {
    // 主会话的各块都带最终用量；同步读在一次写入的中途时，先按前几块算了
    // 较短的耗时，后面的块到了要补上
    let db = Database::memory()?;
    let (tmp, file) = temp_session_file();
    append_lines(
        &file,
        &[
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            assistant_block("msg_t", 2, 1, 0, "2026-06-07T13:00:05.000Z"),
        ],
    );
    sync_with_cursor(&db, &file)?;
    assert_eq!(latency_of(&db, "msg_t"), 5_000);

    append_lines(
        &file,
        &[
            chain_line("user", 3, Some(2), "2026-06-07T13:00:06.000Z"),
            assistant_block("msg_t", 4, 3, 1, "2026-06-07T13:00:12.500Z"),
        ],
    );
    let second = sync_with_cursor(&db, &file)?;
    assert_eq!(second.imported, 1);
    assert_eq!(latency_of(&db, "msg_t"), 12_500);

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_completed_reply_matching_a_proxy_log_is_removed() -> Result<(), AppError> {
    let db = Database::memory()?;
    let (tmp, file) = temp_session_file();
    append_lines(
        &file,
        &[
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            assistant_block_with("msg_p", 2, 1, 0, "2026-06-07T13:00:02.000Z", 5, false),
        ],
    );
    // 中间值对不上路由服务记的那一行，先入了库
    sync_with_cursor(&db, &file)?;
    assert!(stored_row(&db, "msg_p").is_some());

    // 请求结束后路由服务记下了同一次请求
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![
                "proxy-id",
                "p1",
                "claude",
                "claude-opus-4-8",
                "claude-opus-4-8",
                10,
                4_660,
                0,
                0,
                "0.10",
                30_000,
                200,
                parse_timestamp_millis("2026-06-07T13:00:30.000Z").unwrap() / 1000,
                "proxy"
            ],
        )?;
    }
    append_lines(
        &file,
        &[assistant_block_with(
            "msg_p",
            3,
            2,
            1,
            "2026-06-07T13:00:30.000Z",
            4_660,
            true,
        )],
    );
    sync_with_cursor(&db, &file)?;

    assert_eq!(stored_row(&db, "msg_p"), None);
    let conn = lock_conn!(db.conn);
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
        row.get(0)
    })?;
    assert_eq!(count, 1);
    drop(conn);

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_collect_jsonl_files_propagates_read_dir_errors() {
    let tmp = std::env::temp_dir().join(format!("fyagent-err-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let not_a_dir = tmp.join("regular-file");
    fs::write(&not_a_dir, "x").unwrap();

    let mut errors = Vec::new();
    let files = collect_jsonl_files(&not_a_dir, &mut errors);
    assert!(files.is_empty());
    assert!(!errors.is_empty());

    fs::remove_dir_all(&tmp).ok();
}

#[test]
fn test_source_sync_stays_complete_when_proxy_rows_or_suspected_duplicates_exist(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, input_tokens, output_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source,
                    input_reported, output_reported
                 ) VALUES ('p-1', 'p', 'claude-desktop', 'claude-sonnet-4-6', 100, 20, '0.1', 10, 200, 1000, 'proxy', 1, 1)",
                [],
            )?;
    }

    let mut aggregate = SessionSyncResult::default();
    merge_sync_step(
        &db,
        &mut aggregate,
        "claude",
        Ok(SessionSyncResult {
            files_scanned: 1,
            skipped: 1,
            ..Default::default()
        }),
    );
    let claude_status: String = lock_conn!(db.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'claude'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(claude_status, "complete");

    merge_sync_step(
        &db,
        &mut aggregate,
        "codex",
        Ok(SessionSyncResult {
            files_scanned: 1,
            suspected_duplicates: 1,
            ..Default::default()
        }),
    );
    let codex_status: String = lock_conn!(db.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'codex'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(codex_status, "complete");
    Ok(())
}

#[test]
fn test_refresh_updates_unreported_output_to_explicit_zero() -> Result<(), AppError> {
    let db = Database::memory()?;
    let (tmp, file) = temp_session_file();
    let initial = r#"{"type":"assistant","uuid":"u1","message":{"id":"msg_zero","model":"claude-opus-4-8","usage":{"input_tokens":100,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},"stop_reason":null},"timestamp":"2026-06-07T13:00:02.000Z","sessionId":"sess-zero"}"#;
    let final_zero = r#"{"type":"assistant","uuid":"u2","parentUuid":"u1","message":{"id":"msg_zero","model":"claude-opus-4-8","usage":{"input_tokens":100,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},"stop_reason":"end_turn"},"timestamp":"2026-06-07T13:00:02.000Z","sessionId":"sess-zero"}"#;

    append_lines(&file, &[initial.to_string()]);
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
    let before: (i64, bool) = lock_conn!(db.conn).query_row(
            "SELECT output_tokens, output_reported FROM proxy_request_logs WHERE request_id = 'session:msg_zero'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(before, (0, false));

    append_lines(&file, &[final_zero.to_string()]);
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
    let after: (i64, bool) = lock_conn!(db.conn).query_row(
            "SELECT output_tokens, output_reported FROM proxy_request_logs WHERE request_id = 'session:msg_zero'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(after, (0, true));

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_partial_claude_chunks_merge_fields_in_batch_and_across_scans() -> Result<(), AppError> {
    let db = Database::memory()?;
    let (tmp, file) = temp_session_file();
    // Same-batch partial chunks: chunk 1 has input=100, output=1; chunk 2 omits input, adds cache_read=40.
    let batch_a = r#"{"type":"assistant","uuid":"b1","message":{"id":"msg_batch","model":"claude-opus-4-8","usage":{"input_tokens":100,"output_tokens":1},"stop_reason":null},"timestamp":"2026-06-07T14:00:01.000Z","sessionId":"sess-merge"}"#;
    let batch_b = r#"{"type":"assistant","uuid":"b2","parentUuid":"b1","message":{"id":"msg_batch","model":"claude-opus-4-8","usage":{"output_tokens":1,"cache_read_input_tokens":40},"stop_reason":null},"timestamp":"2026-06-07T14:00:02.000Z","sessionId":"sess-merge"}"#;
    append_lines(&file, &[batch_a.to_string(), batch_b.to_string()]);
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

    let after_batch: (i64, i64, i64, bool, bool) = lock_conn!(db.conn).query_row(
        "SELECT input_tokens, output_tokens, cache_read_tokens, input_reported, cache_read_reported
             FROM proxy_request_logs WHERE request_id = 'session:msg_batch'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    assert_eq!(after_batch, (100, 1, 40, true, true));

    // Cross-scan partial chunk omits input & cache_read while adding cache_creation=20 and higher output=15.
    let scan_c = r#"{"type":"assistant","uuid":"b3","parentUuid":"b2","message":{"id":"msg_batch","model":"claude-opus-4-8","usage":{"output_tokens":15,"cache_creation_input_tokens":20},"stop_reason":"end_turn"},"timestamp":"2026-06-07T14:00:03.000Z","sessionId":"sess-merge"}"#;
    append_lines(&file, &[scan_c.to_string()]);
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

    let after_scan: (i64, i64, i64, i64, bool, bool, bool, bool) =
            lock_conn!(db.conn).query_row(
                "SELECT input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_reported, output_reported, cache_read_reported, cache_creation_reported
                 FROM proxy_request_logs WHERE request_id = 'session:msg_batch'",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )?;
    assert_eq!(after_scan, (100, 15, 40, 20, true, true, true, true));

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn claude_incremental_refresh_preserves_known_model_and_upgrades_unknown_model(
) -> Result<(), AppError> {
    // 复现 5G-3：后续增量块缺失 model 时保留已存有效模型与成本；反之首块 unknown 时补全真模型
    let db = Database::memory()?;
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (
                    model_id, display_name, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
                 ) VALUES ('claude-fixture-5g3', 'Fixture 5G3', '3.0', '15.0', '0.3', '3.75')",
            [],
        )?;
    }
    let (tmp, file) = temp_session_file();

    // 1) 首块带真实模型，后续增量块缺失 model
    let first = r#"{"type":"assistant","uuid":"u1","message":{"id":"msg_keep_model","model":"claude-fixture-5g3","usage":{"input_tokens":1000,"output_tokens":10},"stop_reason":null},"timestamp":"2026-06-07T15:00:01.000Z","sessionId":"sess-5g3"}"#;
    append_lines(&file, &[first.to_string()]);
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

    let follow_without_model = r#"{"type":"assistant","uuid":"u2","parentUuid":"u1","message":{"id":"msg_keep_model","usage":{"input_tokens":1000,"output_tokens":200},"stop_reason":"end_turn"},"timestamp":"2026-06-07T15:00:02.000Z","sessionId":"sess-5g3"}"#;
    append_lines(&file, &[follow_without_model.to_string()]);
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

    let (model, output, total_cost, complete): (String, i64, f64, bool) = lock_conn!(db.conn)
        .query_row(
            "SELECT model, output_tokens, CAST(total_cost_usd AS REAL), cost_complete
                 FROM proxy_request_logs WHERE request_id = 'session:msg_keep_model'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
    assert_eq!(model, "claude-fixture-5g3");
    assert_eq!(output, 200);
    assert!((total_cost - 0.006).abs() < 1e-9, "total_cost={total_cost}");
    assert!(complete);

    // 2) 首块缺少 model ("unknown")，后续块补全真模型时必须升级 model 列并计价
    let unknown_first = r#"{"type":"assistant","uuid":"u3","message":{"id":"msg_upgrade_model","usage":{"input_tokens":1000,"output_tokens":100},"stop_reason":null},"timestamp":"2026-06-07T15:01:01.000Z","sessionId":"sess-5g3"}"#;
    append_lines(&file, &[unknown_first.to_string()]);
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

    let known_follow = r#"{"type":"assistant","uuid":"u4","parentUuid":"u3","message":{"id":"msg_upgrade_model","model":"claude-fixture-5g3","usage":{"input_tokens":1000,"output_tokens":100},"stop_reason":"end_turn"},"timestamp":"2026-06-07T15:01:02.000Z","sessionId":"sess-5g3"}"#;
    append_lines(&file, &[known_follow.to_string()]);
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

    let (upgraded_model, upgraded_cost, upgraded_complete): (String, f64, bool) =
        lock_conn!(db.conn).query_row(
            "SELECT model, CAST(total_cost_usd AS REAL), cost_complete
                 FROM proxy_request_logs WHERE request_id = 'session:msg_upgrade_model'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
    assert_eq!(upgraded_model, "claude-fixture-5g3");
    assert!(
        (upgraded_cost - 0.0045).abs() < 1e-9,
        "upgraded_cost={upgraded_cost}"
    );
    assert!(upgraded_complete);

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn list_linked_dedup_aliases_uses_secondary_semantic_index_seek() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);

    let grok_sql = format!(
        "EXPLAIN QUERY PLAN
             SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = 'grok_session'
               AND d.semantic_id = 'grok_session:s1:p1:M'
               AND d.has_entry_id = 1
               AND {DEDUP_FORWARDING_ALIAS_SQL}"
    );
    let grok_plan: Vec<String> = {
        let mut stmt = conn.prepare(&grok_sql)?;
        let mapped = stmt
            .query_map([], |r| r.get::<_, String>(3))?
            .collect::<Result<Vec<_>, _>>()?;
        mapped
    };
    assert!(
            grok_plan.iter().any(|detail| {
                detail.contains("idx_session_usage_dedup_semantic")
                    && detail.contains("data_source=?")
                    && detail.contains("semantic_id=?")
            }),
            "Pass-15 P2 #7: Grok 反向别名查找必须命中 (data_source, semantic_id) 索引定位，实际计划: {grok_plan:?}"
        );

    let gemini_sql = format!(
            "EXPLAIN QUERY PLAN
             SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = 'gemini_session'
               AND d.semantic_id IN ('gemini_session:s1:m1', 'gemini_session_forwarded:gemini_session:s1:m1')
               AND d.has_entry_id = 1
               AND {DEDUP_FORWARDING_ALIAS_SQL}"
        );
    let gemini_plan: Vec<String> = {
        let mut stmt = conn.prepare(&gemini_sql)?;
        let mapped = stmt
            .query_map([], |r| r.get::<_, String>(3))?
            .collect::<Result<Vec<_>, _>>()?;
        mapped
    };
    assert!(
            gemini_plan.iter().any(|detail| {
                detail.contains("idx_session_usage_dedup_semantic")
                    && detail.contains("data_source=?")
                    && detail.contains("semantic_id=?")
            }),
            "Pass-15 P2 #7: Gemini 反向别名查找必须命中 (data_source, semantic_id) 索引定位，实际计划: {gemini_plan:?}"
        );

    // Pass-16 P2 #9：直接验证各分组查找与存活/账本前缀范围 SQL 在 SQLite 查询优化器下均走主键或二级 B-tree 范围定位，
    // 绝不回退到 `SCAN session_usage_dedup`、`SCAN proxy_request_logs` 或 `idx_request_logs_model` 全模型分区扫描！
    let explain_all = |sql: &str| -> Result<Vec<String>, AppError> {
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
        let param_count = stmt.parameter_count();
        let dummy_params: Vec<String> = (0..param_count).map(|i| format!("p{i}")).collect();
        let plans = stmt
            .query_map(rusqlite::params_from_iter(dummy_params.iter()), |r| {
                r.get::<_, String>(3)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(plans)
    };

    let bound_plans = explain_all(
        "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?2
               AND d.semantic_id < ?3
               AND d.has_entry_id = 0",
    )?;
    assert!(
            bound_plans.iter().any(|p| {
                p.contains("idx_session_usage_dedup_semantic")
                    && p.contains("data_source=?")
                    && p.contains("semantic_id>?")
                    && p.contains("semantic_id<?")
            }),
            "Pass-16 P2 #9: prune_bound/legacy_alias 范围查询必须走 idx_session_usage_dedup_semantic 范围扫描: {bound_plans:?}"
        );

    let arch_fb_plans = explain_all(
        "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id = ?2
               AND d.has_entry_id = 0
             UNION ALL
             SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?3
               AND d.semantic_id < ?4
               AND d.has_entry_id = 0
             UNION ALL
             SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?5
               AND d.semantic_id < ?6
               AND d.has_entry_id = 0",
    )?;
    let arch_fb_search_lines: Vec<&String> = arch_fb_plans
        .iter()
        .filter(|p| p.contains("SEARCH d"))
        .collect();
    assert_eq!(arch_fb_search_lines.len(), 3, "{arch_fb_plans:?}");
    assert!(
            arch_fb_search_lines.iter().all(|p| {
                p.contains("idx_session_usage_dedup_semantic")
                    && p.contains("data_source=?")
                    && p.contains("semantic_id")
            }),
            "Pass-16 P2 #9: 归档回退组查询每个分支均必须命中 (data_source, semantic_id) 二级索引而非单列 data_source 分区扫描: {arch_fb_plans:?}"
        );

    let linked_pk_plans = explain_all(&format!(
        "SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.has_entry_id = 1
               AND {DEDUP_FORWARDING_ALIAS_SQL}
               AND d.request_id IN (?2, ?3)
             UNION ALL
             SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.has_entry_id = 1
               AND {DEDUP_FORWARDING_ALIAS_SQL}
               AND d.request_id >= ?4
               AND d.request_id < ?5"
    ))?;
    let linked_pk_search_lines: Vec<&String> = linked_pk_plans
        .iter()
        .filter(|p| p.contains("SEARCH d"))
        .collect();
    assert_eq!(linked_pk_search_lines.len(), 2, "{linked_pk_plans:?}");
    assert!(
            linked_pk_search_lines.iter().all(|p| {
                p.contains("sqlite_autoindex_session_usage_dedup_1")
                    && p.contains("data_source=?")
                    && p.contains("request_id")
            }),
            "Pass-16 P2 #9: 碰撞组关联所有者查询每个分支均必须走 (data_source, request_id) 主键双列定位而非单列 data_source 分区扫描: {linked_pk_plans:?}"
        );

    let grok_live_group_plans = explain_all(
        "SELECT request_id, input_tokens, output_tokens, cache_read_tokens
             FROM proxy_request_logs
             WHERE data_source = 'grok_session'
               AND +model = ?1
               AND (request_id = ?2 OR (request_id >= ?3 AND request_id < ?4))",
    )?;
    assert!(
            grok_live_group_plans.iter().all(|p| {
                !p.contains("idx_request_logs_model")
                    && !p.starts_with("SCAN proxy_request_logs")
            }) && grok_live_group_plans
                .iter()
                .any(|p| p.contains("sqlite_autoindex_proxy_request_logs_1")),
            "Pass-16 P2 #9: Grok 存活碰撞组查询必须命中 proxy_request_logs(request_id) 主键定位而非模型分区扫描: {grok_live_group_plans:?}"
        );

    let grok_slot_live_plans = explain_all(
        "SELECT l.request_id, l.model FROM proxy_request_logs l
             WHERE l.data_source = 'grok_session'
               AND ((l.request_id >= ?1 AND l.request_id < ?2)
                    OR (l.request_id >= ?3 AND l.request_id < ?4)
                    OR (l.created_at = ?5 AND l.request_id >= ?6 AND l.request_id < ?7))",
    )?;
    assert!(
            grok_slot_live_plans
                .iter()
                .all(|p| !p.starts_with("SCAN l") && !p.starts_with("SCAN proxy_request_logs"))
                && grok_slot_live_plans
                    .iter()
                    .any(|p| p.contains("sqlite_autoindex_proxy_request_logs_1")),
            "Pass-16 P2 #9: Grok 存活槽位统计必须走 proxy_request_logs(request_id) 主键范围扫描: {grok_slot_live_plans:?}"
        );

    Ok(())
}
