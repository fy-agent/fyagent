use super::*;

#[test]
fn cost_matches_cli_reported_ticks_for_seeded_grok45_build() -> Result<(), AppError> {
    use std::str::FromStr;
    // 真实样本：inputTokens=16632, outputTokens=104, cache=0,
    // costUsdTicks=338880000（1 tick = 1e-10 USD）。seed 的 grok-4.5-build
    // 定价（2/6）应精确复现 CLI 自报成本。fixture 故意不带 ticks，
    // 验证的是本地定价独立复算。
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let lines = vec![usage_event_line(
        OLD_EPOCH,
        "p1",
        &model_counters("grok-4.5-build", 16632, 104, 0, 1),
    )];
    let path = write_session_file(temp.path(), "sess-ticks", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 1);

    let conn = lock_conn!(db.conn);
    let total: String = conn.query_row(
        "SELECT total_cost_usd FROM proxy_request_logs WHERE data_source = 'grok_session'",
        [],
        |row| row.get(0),
    )?;
    let expected = Decimal::from(338_880_000u64) / Decimal::from(10_000_000_000u64);
    assert_eq!(Decimal::from_str(&total).expect("decimal"), expected);
    Ok(())
}

#[test]
fn cost_matches_cli_reported_ticks_with_cache_reads() -> Result<(), AppError> {
    use std::str::FromStr;
    // 2026-07-23 实测带缓存样本：13793/21/13696，costUsdTicks=44288000。
    // 钉死 cache read 实测单价 0.30：billable_input=(13793-13696)×2/1M
    // + 21×6/1M + 13696×0.30/1M = 0.0044288。seed 若改回 0.50 此测试即红。
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let lines = vec![usage_event_line(
        OLD_EPOCH,
        "p1",
        &model_counters("grok-4.5-build", 13793, 21, 13696, 1),
    )];
    let path = write_session_file(temp.path(), "sess-ticks-cache", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 1);

    let conn = lock_conn!(db.conn);
    let total: String = conn.query_row(
        "SELECT total_cost_usd FROM proxy_request_logs WHERE data_source = 'grok_session'",
        [],
        |row| row.get(0),
    )?;
    let expected = Decimal::from(44_288_000u64) / Decimal::from(10_000_000_000u64);
    assert_eq!(Decimal::from_str(&total).expect("decimal"), expected);
    Ok(())
}

#[test]
fn reported_ticks_override_stale_local_pricing() -> Result<(), AppError> {
    use std::str::FromStr;
    // 定价漂移窗口：CLI 自报为本地复算（338880000 ticks）的两倍，模拟
    // xAI 调价而 seed 未更新。total 必须以自报为准（回填不修正正值行，
    // 本地价错就永久错）；分项仍按本地价（暂不自洽，有漂移告警提示）。
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let lines = vec![usage_event_line(
        OLD_EPOCH,
        "p1",
        &model_counters_with_ticks("grok-4.5-build", 16632, 104, 0, 1, 677_760_000),
    )];
    let path = write_session_file(temp.path(), "sess-drift", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 1);

    let conn = lock_conn!(db.conn);
    let (input_cost, total): (String, String) = conn.query_row(
        "SELECT input_cost_usd, total_cost_usd FROM proxy_request_logs
         WHERE data_source = 'grok_session'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let expected_total = Decimal::from(677_760_000u64) / Decimal::from(10_000_000_000u64);
    assert_eq!(
        Decimal::from_str(&total).expect("decimal"),
        expected_total,
        "total 以自报为准"
    );
    assert!(
        Decimal::from_str(&input_cost).expect("decimal") > Decimal::ZERO,
        "分项仍按本地定价"
    );
    Ok(())
}

#[test]
fn partial_reported_cost_prefers_local_pricing_when_priced() -> Result<(), AppError> {
    use std::str::FromStr;
    // costIsPartial=true：自报只是下界，不可作 total。token 数是完整的，
    // 有本地价时用本地全额复算（此处应得 338880000 ticks 等值）。
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let lines = vec![usage_event_line_partial(
        OLD_EPOCH,
        "p1",
        &model_counters_with_ticks("grok-4.5-build", 16632, 104, 0, 1, 1_000),
    )];
    let path = write_session_file(temp.path(), "sess-partial", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 1);

    let conn = lock_conn!(db.conn);
    let total: String = conn.query_row(
        "SELECT total_cost_usd FROM proxy_request_logs WHERE data_source = 'grok_session'",
        [],
        |row| row.get(0),
    )?;
    let expected = Decimal::from(338_880_000u64) / Decimal::from(10_000_000_000u64);
    assert_eq!(Decimal::from_str(&total).expect("decimal"), expected);
    Ok(())
}

#[test]
fn grok_rescan_preserves_complete_cost_until_measurement_changes() -> Result<(), AppError> {
    let db = Database::memory()?;
    let model = "test-grok-historical-price";
    let mut turn = GrokCounters {
        input: 1000,
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        cost_ticks: 500_000_000,
        ..Default::default()
    };
    let save = |turn: &GrokCounters, partial: bool| {
        insert_grok_session_entry(&db, "req", turn, partial, model, "session", OLD_EPOCH)
    };
    let read = || -> Result<(f64, bool, i64), AppError> {
        Ok(lock_conn!(db.conn).query_row("SELECT CAST(total_cost_usd AS REAL), cost_complete, latency_ms FROM proxy_request_logs WHERE request_id='req'",
            [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
    };
    assert!(save(&turn, false)?);
    turn.cost_ticks = 1000;
    turn.api_ms = 1;
    assert!(save(&turn, true)?);
    assert_eq!(read()?, (0.05, true, 1));
    lock_conn!(db.conn).execute(
        "INSERT INTO model_pricing
        (model_id, display_name, input_cost_per_million, output_cost_per_million)
        VALUES (?1, ?1, '1', '1')",
        [model],
    )?;
    assert!(!save(&turn, true)?);
    assert_eq!(read()?, (0.05, true, 1));
    turn.input = 2000;
    assert!(save(&turn, true)?);
    assert_eq!(read()?, (0.002, true, 1));
    lock_conn!(db.conn).execute("DELETE FROM model_pricing WHERE model_id=?1", [model])?;
    assert!(!save(&turn, true)?);
    turn.input = 3000;
    assert!(save(&turn, true)?);
    assert!(!read()?.1);
    turn.cost_ticks = 200_000_000;
    assert!(save(&turn, false)?);
    assert_eq!(read()?, (0.02, true, 1));
    Ok(())
}

#[test]
fn cost_completeness_survives_sync_backfill_and_rollup() -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let yesterday = (chrono::Local::now().date_naive() - chrono::Days::new(1))
        .and_hms_opt(12, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Local)
        .earliest()
        .unwrap()
        .timestamp();
    let free = "test-explicit-free";
    let partial = "test-partial-unpriced";
    let recovered = "test-partial-repriced";
    let price_sql = "INSERT INTO model_pricing
        (model_id, display_name, input_cost_per_million, output_cost_per_million)
        VALUES (?1, ?1, ?2, ?2)";
    lock_conn!(db.conn).execute(price_sql, [free, "0"])?;
    let lines = [
        usage_event_line(yesterday, "p1", &model_counters(free, 1000, 100, 0, 1)),
        usage_event_line_partial(
            yesterday,
            "p2",
            &model_counters_with_ticks(partial, 1000, 100, 0, 1, 1000),
        ),
        usage_event_line_partial(
            yesterday,
            "p3",
            &model_counters_with_ticks(recovered, 1000, 100, 0, 1, 1000),
        ),
    ];
    let path = write_session_file(temp.path(), "cost-evidence", &lines);
    assert_eq!(
        sync_single_grok_file(&db, &path, &Default::default())?.imported,
        3
    );

    let cost = |model| -> Result<serde_json::Value, AppError> {
        let dashboard =
            serde_json::to_value(db.usage_dashboard(7, Some("grokbuild"), Some(model))?).unwrap();
        Ok(dashboard["summary"]["estimatedCostUsd"]["value"].clone())
    };
    assert_eq!(cost(free)?, serde_json::json!(0.0));
    assert!(cost(partial)?.is_null());
    assert!(cost(recovered)?.is_null());
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "UPDATE model_pricing SET input_cost_per_million = '9' WHERE model_id = ?1",
            [free],
        )?;
        conn.execute(price_sql, [recovered, "1"])?;
    }
    db.backfill_missing_usage_costs()?;
    assert_eq!(cost(free)?, serde_json::json!(0.0));
    assert_eq!(cost(recovered)?, serde_json::json!(0.0011));
    assert_eq!(db.rollup_and_prune(0)?, 3);
    assert_eq!(cost(free)?, serde_json::json!(0.0));
    assert!(cost(partial)?.is_null());
    assert_eq!(cost(recovered)?, serde_json::json!(0.0011));
    Ok(())
}

#[test]
fn unpriced_model_falls_back_to_reported_ticks() -> Result<(), AppError> {
    use std::str::FromStr;
    // 未 seed 的新别名：total_cost 采用 CLI 自报 ticks（分项记 0），
    // 不再整单记 0。
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let lines = vec![usage_event_line(
        OLD_EPOCH,
        "p1",
        &model_counters_with_ticks("grok-6-future-alias", 1000, 100, 0, 1, 56_540_000),
    )];
    let path = write_session_file(temp.path(), "sess-unpriced", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 1);

    let conn = lock_conn!(db.conn);
    let (input_cost, total): (String, String) = conn.query_row(
        "SELECT input_cost_usd, total_cost_usd FROM proxy_request_logs
         WHERE data_source = 'grok_session'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(
        Decimal::from_str(&input_cost).expect("decimal"),
        Decimal::ZERO
    );
    let expected = Decimal::from(56_540_000u64) / Decimal::from(10_000_000_000u64);
    assert_eq!(Decimal::from_str(&total).expect("decimal"), expected);
    Ok(())
}

#[test]
fn oversized_updates_jsonl_is_skipped_without_reading_into_memory() {
    let db = Database::memory().expect("memory db");
    let temp = tempdir().expect("tempdir");
    let path = write_session_file(temp.path(), "sess-huge", &[]);

    // 制造一个超过 50 MiB 的文件，但内容为空（不会被解析）。
    let huge = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&path)
        .expect("open");
    huge.set_len(MAX_GROK_FILE_BYTES + 1).expect("set_len");
    drop(huge);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )
    .expect("sync should not fail");
    assert_eq!(result.imported, 0, "oversized file must not be imported");
    assert_eq!(result.skipped, 0);
    assert_eq!(result.deferred_files, 0);
}

#[test]
fn symlink_cycle_does_not_cause_stack_overflow() {
    let temp = tempdir().expect("tempdir");
    let sessions = temp.path().join("sessions");
    let enc = sessions.join("enc-project");
    let sub = enc.join("sub");
    std::fs::create_dir_all(&sub).expect("create dirs");

    // 构造循环：sub/cycle -> enc 父目录
    #[cfg(target_os = "macos")]
    std::os::unix::fs::symlink(&enc, sub.join("cycle")).expect("symlink");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&enc, sub.join("cycle")).expect("symlink");

    // 也放一个真实的目标文件，确认正常遍历仍工作
    std::fs::write(enc.join("updates.jsonl"), b"{}\n").expect("write real file");

    let mut files = Vec::new();
    collect_files_named(&sessions, "updates.jsonl", &mut files, 0);

    assert_eq!(
        files.len(),
        1,
        "only the real updates.jsonl should be collected; symlink cycle must not crash"
    );
}

#[test]
fn rollup_and_prune_retouch_does_not_double_count_grok_session() -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let old_ts = (chrono::Utc::now() - chrono::Duration::days(40)).timestamp();
    let lines = vec![usage_event_line(
        old_ts,
        "prompt-rollup-1",
        &model_counters("grok-4.5-build", 1000, 200, 0, 1),
    )];
    let path = write_session_file(temp.path(), "sess-rollup", &lines);

    let r1 = sync_single_grok_file(&db, &path, &Default::default())?;
    assert_eq!(r1.imported, 1);
    let s1 = db.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s1.total_requests,
            s1.total_input_tokens,
            s1.total_output_tokens
        ),
        (1, 1000, 200)
    );

    assert_eq!(db.rollup_and_prune(30)?, 1);

    // 模拟归档后会话文件被重触（无旧游标或 mtime 变大），再次扫描
    let r2 = sync_single_grok_file(&db, &path, &Default::default())?;
    assert_eq!(r2.imported, 0, "已归档 Grok 回合不得再次导入");
    assert_eq!(r2.skipped, 1);

    let s2 = db.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s2.total_requests,
            s2.total_input_tokens,
            s2.total_output_tokens
        ),
        (1, 1000, 200)
    );

    assert_eq!(db.rollup_and_prune(30)?, 0);
    let s3 = db.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s3.total_requests,
            s3.total_input_tokens,
            s3.total_output_tokens
        ),
        (1, 1000, 200)
    );
    Ok(())
}

#[test]
fn grok_unreported_cache_with_differential_pricing_marks_cost_incomplete() -> Result<(), AppError> {
    let db = Database::memory()?;
    let model = "grok-tier-test";
    lock_conn!(db.conn).execute(
        "INSERT INTO model_pricing (
            model_id, display_name, input_cost_per_million, output_cost_per_million,
            cache_read_cost_per_million
         ) VALUES (?1, ?1, '2.0', '6.0', '0.3')",
        [model],
    )?;
    let turn = GrokCounters {
        input: 1000,
        output: 100,
        input_reported: true,
        output_reported: true,
        cache_read_reported: false,
        cost_ticks: 0,
        ..Default::default()
    };
    assert!(insert_grok_session_entry(
        &db,
        "grok-unreported-cache",
        &turn,
        true,
        model,
        "s-tier",
        OLD_EPOCH
    )?);
    let complete: bool = lock_conn!(db.conn).query_row(
        "SELECT cost_complete FROM proxy_request_logs WHERE request_id = 'grok-unreported-cache'",
        [],
        |r| r.get(0),
    )?;
    assert!(
        !complete,
        "缺少 cachedReadTokens 且无完整自报成本时不得标为完整计价"
    );
    Ok(())
}

#[test]
fn upgrade_with_prior_rollup_and_cursor_skips_pruned_grok_and_imports_new() -> Result<(), AppError>
{
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let old_ts = (chrono::Utc::now() - chrono::Duration::days(40)).timestamp();
    let new_ts = chrono::Utc::now().timestamp() - 120;
    let lines = vec![
        usage_event_line(
            old_ts,
            "prompt-upg-old",
            &model_counters("grok-4.5-build", 1000, 200, 0, 1),
        ),
        usage_event_line(
            new_ts,
            "prompt-upg-new",
            &model_counters("grok-4.5-build", 500, 100, 0, 1),
        ),
    ];
    let path = write_session_file(temp.path(), "sess-upg-grok", &lines);

    // 构造升级前状态：只有历史日归档 + 旧版同步游标（覆盖前 1 条），无明细、无 session_usage_dedup
    {
        let conn = lock_conn!(db.conn);
        let old_date: String =
            conn.query_row("SELECT date(?1, 'unixepoch', 'localtime')", [old_ts], |r| {
                r.get(0)
            })?;
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                date, app_type, provider_id, model, request_model, pricing_model,
                request_count, metered_request_count, success_count,
                input_tokens, output_tokens, input_reported, output_reported,
                cache_read_reported, priced_count, denominator_reported,
                fresh_input_reported, total_reported, input_token_semantics, total_cost_usd
             ) VALUES (?1, 'grokbuild', '_grok_session', 'grok-4.5-build', 'grok-4.5-build', 'grok-4.5-build',
                       1, 1, 1, 1000, 200, 1, 1, 1, 1, 1, 1, 1, 2, '0.0032')",
            [&old_date],
        )?;
        conn.execute(
            "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
             VALUES (?1, 1, 1, ?2)",
            rusqlite::params![path.to_string_lossy().to_string(), old_ts + 3600],
        )?;
    }

    let cursors = crate::services::session_usage::load_sync_cursors(&db)?;
    let r1 = sync_single_grok_file(&db, &path, &cursors)?;
    assert_eq!(r1.imported, 1, "仅新追加轮次应被导入一次");
    assert_eq!(r1.skipped, 1, "旧归档轮次不得双算");

    let s = db.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s.total_requests,
            s.total_input_tokens,
            s.total_output_tokens
        ),
        (2, 1500, 300)
    );
    // 通过聚合日归档预算跳过的旧轮次不得写入 session_usage_dedup 永久正向键
    let old_ledger_count: i64 = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*) FROM session_usage_dedup
         WHERE request_id = 'grok_session:sess-upg-grok:prompt-upg-old:grok-4.5-build'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(old_ledger_count, 0);
    Ok(())
}

#[test]
fn grok_idless_prefix_truncation_and_unknown_to_model_resolution_do_not_duplicate(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let old_ts = (chrono::Utc::now() - chrono::Duration::days(40)).timestamp();

    // 1) 两个无 prompt_id 轮次：归档后截断前缀使原 idx1 移至 idx0，不得重复计账；
    //    原 idx0 位置出现全新轮次时不得被误拦。
    let turn0 = usage_event_line(old_ts, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    let turn1 = usage_event_line(
        old_ts + 60,
        "",
        &model_counters("grok-4.5-build", 200, 20, 0, 1),
    );
    let path = write_session_file(temp.path(), "sess-prefix", &[turn0, turn1.clone()]);
    assert_eq!(
        sync_single_grok_file(&db, &path, &Default::default())?.imported,
        2
    );
    assert_eq!(db.rollup_and_prune(30)?, 2);

    let brand_new_turn = usage_event_line(
        old_ts + 120,
        "",
        &model_counters("grok-4.5-build", 300, 30, 0, 1),
    );
    // 截断 turn0，turn1 变成第 0 位，同时新增 brand_new_turn
    write_session_file(temp.path(), "sess-prefix", &[turn1, brand_new_turn]);
    let r2 = sync_single_grok_file(&db, &path, &Default::default())?;
    assert_eq!(r2.imported, 1, "仅新轮次应导入，前移的已归档轮次不得双算");
    assert_eq!(r2.skipped, 1);

    // 2) 带 prompt_id 的 unknown 回退在存活态升级为真实 modelUsage 拆分：替换占位行不产生双行
    let top_level_unknown = format!(
        r#"{{"timestamp":{},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"p-resolve","stop_reason":"end_turn","usage":{{"inputTokens":1000,"outputTokens":100,"cachedReadTokens":0}}}}}}}}"#,
        chrono::Utc::now().timestamp() - 120
    );
    let path2 = write_session_file(temp.path(), "sess-model-res", &[top_level_unknown]);
    assert_eq!(
        sync_single_grok_file(&db, &path2, &Default::default())?.imported,
        1
    );

    let resolved_model = usage_event_line(
        chrono::Utc::now().timestamp() - 120,
        "p-resolve",
        &model_counters("grok-4.5-build", 1000, 100, 0, 1),
    );
    write_session_file(temp.path(), "sess-model-res", &[resolved_model]);
    assert_eq!(
        sync_single_grok_file(&db, &path2, &Default::default())?.imported,
        1
    );

    let rows: Vec<(String, String)> = {
        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT request_id, model FROM proxy_request_logs WHERE session_id = 'sess-model-res'",
        )?;
        let mapped = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        mapped
    };
    assert_eq!(
        rows.len(),
        1,
        "升级真实模型后应只保留 1 行，不得与 unknown 并存"
    );
    assert_eq!(rows[0].1, "grok-4.5-build");
    Ok(())
}

#[test]
fn grok_rescan_with_omitted_cache_preserves_explicit_cache_evidence_on_unchanged_counters(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let model = "grok-p27-tier";
    lock_conn!(db.conn).execute(
        "INSERT INTO model_pricing (
            model_id, display_name, input_cost_per_million, output_cost_per_million,
            cache_read_cost_per_million
         ) VALUES (?1, ?1, '2.0', '6.0', '0.3')",
        [model],
    )?;

    let explicit_zero = GrokCounters {
        input: 1000,
        output: 100,
        cached: 0,
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        api_ms: 50,
        cost_ticks: 0,
        ..Default::default()
    };
    assert!(insert_grok_session_entry(
        &db,
        "grok-p27-row",
        &explicit_zero,
        false,
        model,
        "s-p27",
        OLD_EPOCH
    )?);

    // 重扫：token 数值完全一致但省略了 cachedReadTokens（同时变化 api_ms 触发 UPDATE）
    let omitted_cache = GrokCounters {
        input: 1000,
        output: 100,
        cached: 0,
        input_reported: true,
        output_reported: true,
        cache_read_reported: false,
        api_ms: 80,
        cost_ticks: 0,
        ..Default::default()
    };
    assert!(insert_grok_session_entry(
        &db,
        "grok-p27-row",
        &omitted_cache,
        false,
        model,
        "s-p27",
        OLD_EPOCH
    )?);

    let (cache_reported, complete): (bool, bool) = lock_conn!(db.conn).query_row(
        "SELECT cache_read_reported, cost_complete FROM proxy_request_logs WHERE request_id = 'grok-p27-row'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert!(
        cache_reported && complete,
        "计数未变重扫时应保留先前显式缓存测量，不得出现 cache_read_reported=0 且 cost_complete=1"
    );

    // 若计数本身发生改变且省略缓存，则必须一致地同时降级 cache_read_reported=0 与 cost_complete=0
    let changed_without_cache = GrokCounters {
        input: 1000,
        output: 200,
        cached: 0,
        input_reported: true,
        output_reported: true,
        cache_read_reported: false,
        api_ms: 90,
        cost_ticks: 0,
        ..Default::default()
    };
    assert!(insert_grok_session_entry(
        &db,
        "grok-p27-row",
        &changed_without_cache,
        false,
        model,
        "s-p27",
        OLD_EPOCH
    )?);
    let (cache_reported_after, complete_after): (bool, bool) = lock_conn!(db.conn).query_row(
        "SELECT cache_read_reported, cost_complete FROM proxy_request_logs WHERE request_id = 'grok-p27-row'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert!(!cache_reported_after && !complete_after);
    Ok(())
}

#[test]
fn grok_restored_prefix_with_retained_cursor_does_not_suppress_unseen_same_day_turn(
) -> Result<(), AppError> {
    // 复现 P1-1 反例：账本时代先导入 A、B 并归档（保留游标 offset=2），
    // 再在同一路径恢复 B、C（同自然日、mtime 更新且加载真实已保存游标）：
    // B 命中账本跳过，C 必须正常导入一次且绝不被旧 offset 误杀！
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let old_ts = fixed_past_local_noon();
    let turn_a = usage_event_line(
        old_ts,
        "p-a",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let turn_b = usage_event_line(
        old_ts + 60,
        "p-b",
        &model_counters("grok-4.5-build", 200, 20, 0, 1),
    );
    let turn_c = usage_event_line(
        old_ts + 120,
        "p-c",
        &model_counters("grok-4.5-build", 300, 30, 0, 1),
    );
    let path = write_session_file(temp.path(), "sess-retained-cur", &[turn_a, turn_b.clone()]);
    assert_eq!(
        sync_single_grok_file(&db, &path, &Default::default())?.imported,
        2
    );
    assert_eq!(db.rollup_and_prune(30)?, 2);

    // 在同一路径写入 B、C，同时调低旧游标 mtime 以模拟文件 mtime 前进（保留 offset=2 与 last_synced_at）
    write_session_file(temp.path(), "sess-retained-cur", &[turn_b, turn_c]);
    lock_conn!(db.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [path.to_string_lossy().to_string()],
    )?;
    let saved_cursors = crate::services::session_usage::load_sync_cursors(&db)?;
    let r2 = sync_single_grok_file(&db, &path, &saved_cursors)?;
    assert_eq!(r2.imported, 1, "同日新恢复的 C 不得被旧游标 offset=2 误杀");
    assert_eq!(r2.skipped, 1, "已归档的 B 应命中账本跳过");

    let s = db.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s.total_requests,
            s.total_input_tokens,
            s.total_output_tokens
        ),
        (3, 600, 60)
    );
    Ok(())
}

#[test]
fn grok_relocated_archived_session_reconciles_prior_cursor_and_imports_new() -> Result<(), AppError>
{
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let old_ts = (chrono::Utc::now() - chrono::Duration::days(40)).timestamp();
    let new_ts = chrono::Utc::now().timestamp() - 120;
    let old_path = temp
        .path()
        .join("sessions")
        .join("enc")
        .join("sess-reloc")
        .join("updates.jsonl");
    let new_dir = temp
        .path()
        .join("archived_sessions")
        .join("enc")
        .join("sess-reloc");
    fs::create_dir_all(&new_dir).unwrap();
    let new_path = new_dir.join("updates.jsonl");
    let lines = [
        usage_event_line(
            old_ts,
            "p-reloc-old",
            &model_counters("grok-4.5-build", 1000, 200, 0, 1),
        ),
        usage_event_line(
            new_ts,
            "p-reloc-new",
            &model_counters("grok-4.5-build", 400, 80, 0, 1),
        ),
    ];
    fs::write(&new_path, lines.join("\n") + "\n").unwrap();

    {
        let conn = lock_conn!(db.conn);
        let old_date: String =
            conn.query_row("SELECT date(?1, 'unixepoch', 'localtime')", [old_ts], |r| {
                r.get(0)
            })?;
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                date, app_type, provider_id, model, request_model, pricing_model,
                request_count, metered_request_count, success_count,
                input_tokens, output_tokens, input_reported, output_reported,
                cache_read_reported, priced_count, denominator_reported,
                fresh_input_reported, total_reported, input_token_semantics, total_cost_usd
             ) VALUES (?1, 'grokbuild', '_grok_session', 'grok-4.5-build', 'grok-4.5-build', 'grok-4.5-build',
                       1, 1, 1, 1000, 200, 1, 1, 1, 1, 1, 1, 1, 2, '0.0032')",
            [&old_date],
        )?;
        // 升级前旧游标挂在 sessions/... 路径下
        conn.execute(
            "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
             VALUES (?1, 1, 1, ?2)",
            rusqlite::params![old_path.to_string_lossy().to_string(), old_ts + 3600],
        )?;
    }

    let cursors = crate::services::session_usage::load_sync_cursors(&db)?;
    let r = sync_single_grok_file(&db, &new_path, &cursors)?;
    assert_eq!(r.imported, 1, "迁入 archived_sessions 后仅新轮次应导入");
    assert_eq!(r.skipped, 1, "旧归档轮次应通过迁移游标识别并跳过");
    Ok(())
}

#[test]
fn grok_bridges_legacy_idx_live_row_and_handles_simultaneous_id_and_counter_changes(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let ts = chrono::Utc::now().timestamp() - 120;

    // 1) 存活的旧版 grok_session:S:idx0:grok-4.5-build 行
    lock_conn!(db.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_reported, output_reported, cache_read_reported,
            total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
         ) VALUES ('grok_session:sess-idx-bridge:idx0:grok-4.5-build', '_grok_session', 'grokbuild',
                   'grok-4.5-build', 'grok-4.5-build', 100, 10, 0, 0, 1, 1, 1, '0.00026', 1, 50, 200,
                   ?1, 'grok_session', 'sess-idx-bridge')",
        [ts],
    )?;

    // 重触同一无 prompt_id 文件且同时变更 output/api_ms/ticks/partial -> 桥接旧行不重复
    let snap1 = usage_event_line_partial(
        ts,
        "",
        &model_counters_with_ticks("grok-4.5-build", 100, 20, 0, 1, 10_000),
    );
    let path = write_session_file(temp.path(), "sess-idx-bridge", &[snap1]);
    let _ = sync_single_grok_file(&db, &path, &Default::default())?;

    // 2) 同时补出 prompt_id 且变更 output/ticks/partial -> 仍收敛为 1 行！
    let snap2 = usage_event_line(
        ts,
        "p-late-grok",
        &model_counters_with_ticks("grok-4.5-build", 100, 200, 0, 2, 1_400_000),
    );
    write_session_file(temp.path(), "sess-idx-bridge", &[snap2]);
    let _ = sync_single_grok_file(&db, &path, &Default::default())?;

    let (count, req_id, out_tokens): (i64, String, i64) = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*), MIN(request_id), SUM(output_tokens) FROM proxy_request_logs
         WHERE session_id = 'sess-idx-bridge'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(count, 1, "旧版 idx0 行与同时变更 ID/计数后必须收敛为 1 行");
    assert_eq!(
        req_id,
        "grok_session:sess-idx-bridge:p-late-grok:grok-4.5-build"
    );
    assert_eq!(out_tokens, 200);
    Ok(())
}
