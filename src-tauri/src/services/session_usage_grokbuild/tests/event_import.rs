use super::*;

#[test]
fn parses_turn_completed_and_ignores_noise_and_other_kinds() {
    let content = concat!(
        "{\"timestamp\":\"2026-07-20T13:26:10Z\",\"method\":\"session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{}}}}\n",
        "not json at all\n",
        // 显式标为非 turn_completed 却带 usage：防中途快照双算，不得导入
        "{\"timestamp\":\"2026-07-20T13:26:20Z\",\"method\":\"_x.ai/session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"usage_snapshot\",\"prompt_id\":\"px\",\"usage\":{\"inputTokens\":9999,\"outputTokens\":9,\"cachedReadTokens\":0}}}}\n",
        "{\"timestamp\":\"2026-07-20T13:26:24Z\",\"method\":\"_x.ai/session/update\",\"params\":{\"update\":{\"sessionUpdate\":\"turn_completed\",\"prompt_id\":\"p1\",\"usage\":{\"inputTokens\":16632,\"outputTokens\":104,\"cachedReadTokens\":0,\"modelUsage\":{\"grok-4.5-build\":{\"inputTokens\":16632,\"outputTokens\":104,\"cachedReadTokens\":0,\"apiDurationMs\":5342,\"costUsdTicks\":338880000}}}}}}\n",
    );
    let events = parse_grok_usage_events(content);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].prompt_id, "p1");
    assert_eq!(events[0].per_model.len(), 1);
    assert_eq!(events[0].per_model[0].0, "grok-4.5-build");
    assert_eq!(
        events[0].per_model[0].1,
        GrokCounters {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 16632,
            output: 104,
            cached: 0,
            api_ms: 5342,
            model_calls: 0,
            cost_ticks: 338_880_000,
            cost_partial: false,
        }
    );
}

#[test]
fn missing_model_usage_falls_back_to_top_level_counters() {
    // 同时覆盖：sessionUpdate 字段缺失时向后兼容放行
    let line = format!(
        r#"{{"timestamp":"{}","method":"_x.ai/session/update","params":{{"update":{{"prompt_id":"p1","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":5}}}}}}}}"#,
        epoch_to_rfc3339(OLD_EPOCH)
    );
    let events = parse_grok_usage_events(&line);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].per_model[0].0, "unknown");
    assert_eq!(events[0].per_model[0].1.input, 100);
}

#[test]
fn two_turns_import_at_face_value_matching_reported_ticks() -> Result<(), AppError> {
    use std::str::FromStr;
    // 2026-07-23 单进程双 prompt 实测原值：turn_completed 是逐轮独立总量。
    // 若误用相邻差分，第二轮会被记成 53/28/6144 的假增量（曾犯）。
    // 每轮 ticks 同时钉死逐轮口径与 2/6/0.30 定价：
    //   轮1 (17294-11136)×2 + 11136×0.30 + 28×6 = 15824.8 µUSD = 158248000 ticks
    //   轮2 (17347-17280)×2 + 17280×0.30 + 56×6 =  5654.0 µUSD =  56540000 ticks
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let lines = vec![
        usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters_with_ticks("grok-4.5-build", 17294, 28, 11136, 1, 158_248_000),
        ),
        usage_event_line(
            OLD_EPOCH + 60,
            "p2",
            &model_counters_with_ticks("grok-4.5-build", 17347, 56, 17280, 1, 56_540_000),
        ),
    ];
    let path = write_session_file(temp.path(), "sess-two-turns", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 2);
    assert_eq!(result.deferred_files, 0);

    let rows = query_rows(&db)?;
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].1, rows[0].2, rows[0].3), (17294, 28, 11136));
    assert_eq!((rows[1].1, rows[1].2, rows[1].3), (17347, 56, 17280));
    // 语义列显式为 TOTAL，与代理路径一致
    assert!(rows.iter().all(|r| r.4 == INPUT_TOKEN_SEMANTICS_TOTAL));

    // 本地定价复算须与 CLI 自报 ticks 分毫不差（漂移告警在此阈值内静默）
    let costs = query_costs(&db)?;
    let expected1 = Decimal::from(158_248_000u64) / Decimal::from(10_000_000_000u64);
    let expected2 = Decimal::from(56_540_000u64) / Decimal::from(10_000_000_000u64);
    assert_eq!(Decimal::from_str(&costs[0].1).expect("decimal"), expected1);
    assert_eq!(Decimal::from_str(&costs[1].1).expect("decimal"), expected2);
    Ok(())
}

#[test]
fn second_turn_with_smaller_counters_imports_at_face_value() -> Result<(), AppError> {
    // 2026-07-23 跨进程实测原值（进程 A 单轮 27386/74/15360，--resume 的
    // 进程 B 单轮 13793/21/13696）。逐轮口径下"第二轮更小"是常态，
    // 与是否跨进程无关，一律按面值入账。
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let lines = vec![
        usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters("grok-4.5-build", 27386, 74, 15360, 2),
        ),
        usage_event_line(
            OLD_EPOCH + 15,
            "p2",
            &model_counters("grok-4.5-build", 13793, 21, 13696, 1),
        ),
    ];
    let path = write_session_file(temp.path(), "sess-resume", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 2);

    let rows = query_rows(&db)?;
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].1, rows[0].2, rows[0].3), (27386, 74, 15360));
    assert_eq!((rows[1].1, rows[1].2, rows[1].3), (13793, 21, 13696));
    Ok(())
}

#[test]
fn identical_turns_both_import() -> Result<(), AppError> {
    // 回归（逐轮口径）：两轮数值完全相同 = 两笔真实用量，都必须入账。
    // 差分口径会把第二轮当零增量整轮跳过——那正是被证伪的旧行为。
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let lines = vec![
        usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        ),
        usage_event_line(
            OLD_EPOCH + 60,
            "p2",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        ),
    ];
    let path = write_session_file(temp.path(), "sess-identical", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 2, "相同数值的两轮都是真实用量");
    assert_eq!(query_rows(&db)?.len(), 2);
    Ok(())
}

#[test]
fn multi_model_event_produces_row_per_model() -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let both = format!(
        "{},{}",
        model_counters("grok-4.5-build", 100, 10, 0, 1),
        model_counters("grok-4.3", 30, 3, 0, 1)
    );
    let lines = vec![usage_event_line(OLD_EPOCH, "p1", &both)];
    let path = write_session_file(temp.path(), "sess-multi", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 2);
    let rows = query_rows(&db)?;
    assert!(rows[0].0.ends_with(":grok-4.3"));
    assert!(rows[1].0.ends_with(":grok-4.5-build"));
    Ok(())
}

#[test]
fn settle_window_imports_after_one_minute_without_shortening_proxy_dedup() -> Result<(), AppError> {
    assert_eq!(SETTLE_WINDOW_SECONDS, 60, "Grok 导入只等待一分钟");
    assert_eq!(
        SESSION_PROXY_DEDUP_WINDOW_SECONDS, 600,
        "公共去重窗口仍为十分钟"
    );

    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("now")
        .as_secs() as i64;
    // 固定两分钟的年龄，不按待测常量构造，且留出一分钟的执行余量。
    let lines = vec![usage_event_line(
        now - 120,
        "p1",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    )];
    let path = write_session_file(temp.path(), "sess-one-minute", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 1, "超过一分钟的无代理事件应导入");
    assert_eq!(result.deferred_files, 0);
    let rows = query_rows(&db)?;
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].1, rows[0].2, rows[0].3), (100, 10, 0));
    let (last_modified, _) = get_sync_state(&db, &path.to_string_lossy())?;
    assert_ne!(last_modified, 0, "导入完成应记录同步状态");
    Ok(())
}

#[test]
fn settle_window_defers_recent_events_without_recording_sync_state() -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("now")
        .as_secs() as i64;
    let lines = vec![
        usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        ),
        // 未沉降的新事件：本轮延后，且不落同步状态以便下一轮重读
        usage_event_line(now, "p2", &model_counters("grok-4.5-build", 250, 30, 0, 1)),
    ];
    let path = write_session_file(temp.path(), "sess-settle", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.imported, 1);
    assert_eq!(result.deferred_files, 1);
    assert_eq!(query_rows(&db)?.len(), 1);

    let (last_modified, _) = get_sync_state(&db, &path.to_string_lossy())?;
    assert_eq!(last_modified, 0, "延后时不得记录同步状态");

    // 下一轮重读：旧事件 UPSERT 无变化，新事件仍未沉降继续延后
    let rerun = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(rerun.imported, 0);
    assert_eq!(rerun.skipped, 1);
    assert_eq!(rerun.deferred_files, 1);
    assert_eq!(query_rows(&db)?.len(), 1);
    Ok(())
}

#[test]
fn takeover_guard_skips_events_near_proxy_activity() -> Result<(), AppError> {
    let db = Database::memory()?;
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                total_cost_usd, latency_ms, status_code, created_at, data_source
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![
                "grok-proxy-req",
                "some-provider",
                "grokbuild",
                "grok-4.5",
                "grok-4.5",
                999,
                88,
                0,
                0,
                "0.01",
                100,
                200,
                OLD_EPOCH + 30,
                "proxy"
            ],
        )?;
    }
    let temp = tempdir().expect("tempdir");
    let lines = vec![
        // 事件时刻落在代理行 ±窗口内 → 接管态，跳过（代理行权威）
        usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        ),
        // 远离接管窗口的后续事件按面值正常导入
        usage_event_line(
            OLD_EPOCH + SESSION_PROXY_DEDUP_WINDOW_SECONDS + 3600,
            "p2",
            &model_counters("grok-4.5-build", 250, 30, 0, 1),
        ),
    ];
    let path = write_session_file(temp.path(), "sess-guard", &lines);

    let result = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(result.skipped, 1, "守卫跳过计入 skipped（未入账）");
    assert_eq!(result.imported, 1);

    let rows = query_rows(&db)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, 250, "守卫外事件按本轮面值入账");
    Ok(())
}

#[test]
fn rescan_is_idempotent() -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let lines = vec![
        usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        ),
        usage_event_line(
            OLD_EPOCH + 60,
            "p2",
            &model_counters("grok-4.5-build", 250, 30, 50, 1),
        ),
    ];
    let path = write_session_file(temp.path(), "sess-idem", &lines);

    let first = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(first.imported, 2);

    // mtime 未变 → 短路
    let second = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(second.imported + second.skipped, 0);

    // 强制重读（清同步状态）→ UPSERT 全部无变化
    {
        let conn = lock_conn!(db.conn);
        conn.execute("DELETE FROM session_log_sync", [])?;
    }
    let third = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(third.imported, 0);
    assert_eq!(third.skipped, 2);
    assert_eq!(query_rows(&db)?.len(), 2);
    Ok(())
}

#[test]
fn rewind_truncation_does_not_double_count() -> Result<(), AppError> {
    // 回归（对比评审发现）：幂等键若含文件内序号，updates.jsonl 前缀被
    // 改写（rewind 截断）后幸存事件序号前移会生成新 request_id 造成双算。
    // prompt_id 锚定键下：幸存轮命中原行；被移除轮的行保留（rewind 不
    // 退还已消耗 token，留存即正确）。
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let full = vec![
        usage_event_line(
            OLD_EPOCH,
            "p1",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        ),
        usage_event_line(
            OLD_EPOCH + 60,
            "p2",
            &model_counters("grok-4.5-build", 200, 20, 0, 1),
        ),
        usage_event_line(
            OLD_EPOCH + 120,
            "p3",
            &model_counters("grok-4.5-build", 300, 30, 0, 1),
        ),
    ];
    let path = write_session_file(temp.path(), "sess-rewind", &full);
    assert_eq!(
        sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap()
        )?
        .imported,
        3
    );

    // 模拟 rewind 截掉 p2：p3 从 idx2 前移到 idx1
    let truncated = vec![full[0].clone(), full[2].clone()];
    write_session_file(temp.path(), "sess-rewind", &truncated);
    {
        let conn = lock_conn!(db.conn);
        conn.execute("DELETE FROM session_log_sync", [])?;
    }

    let rescan = sync_single_grok_file(
        &db,
        &path,
        &crate::services::session_usage::load_sync_cursors(&db).unwrap(),
    )?;
    assert_eq!(rescan.imported, 0, "幸存轮不得因序号前移重新入账");

    let rows = query_rows(&db)?;
    assert_eq!(rows.len(), 3, "被截掉轮次的行保留（token 已实际消耗）");
    let p3: Vec<_> = rows.iter().filter(|r| r.0.contains(":p3:")).collect();
    assert_eq!(p3.len(), 1);
    assert_eq!(p3[0].1, 300);
    Ok(())
}

#[test]
fn empty_prompt_id_falls_back_to_stable_content_hash_key() -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let lines = vec![usage_event_line(
        OLD_EPOCH,
        "",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    )];
    let path = write_session_file(temp.path(), "sess-noprompt", &lines);

    assert_eq!(
        sync_single_grok_file(
            &db,
            &path,
            &crate::services::session_usage::load_sync_cursors(&db).unwrap()
        )?
        .imported,
        1
    );
    let rows = query_rows(&db)?;
    assert!(
        rows[0].0.contains(":fallback:"),
        "空 prompt_id 应回退位置无关的稳定内容哈希键，实际: {}",
        rows[0].0
    );
    Ok(())
}
