use super::*;

#[test]
fn grok_pass7_boundary_prune_and_unknown_invariants() -> Result<(), AppError> {
    let temp = tempdir().expect("tempdir");
    let day_d = fixed_past_local_noon();
    let day_d_minus_1 = day_d - 86_400;
    let day_d_plus_1 = day_d + 86_400;
    let day_d_plus_2 = day_d + 2 * 86_400;
    let now_secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    // 1) Finding #1（延迟重扫不清除旧边界）+ Finding #2（E(D-1) 排在 A(D) 前导致 A 移至 ordinal 2 仍受保护）
    let db1 = Database::memory()?;
    let old_date: String = lock_conn!(db1.conn).query_row(
        "SELECT date(?1, 'unixepoch', 'localtime')",
        [day_d],
        |r| r.get(0),
    )?;
    let turn_a = usage_event_line(
        day_d,
        "p7-a",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let turn_e_dminus1 = usage_event_line(
        day_d_minus_1,
        "p7-e-dm1",
        &model_counters("grok-4.5-build", 300, 30, 0, 1),
    );
    let turn_p_unsettled = usage_event_line(
        now_secs - 5,
        "p7-pending",
        &model_counters("grok-4.5-build", 50, 5, 0, 1),
    );
    let path1 = write_session_file(
        temp.path(),
        "sess-p7-defer",
        &[turn_e_dminus1.clone(), turn_p_unsettled],
    );
    {
        let conn = lock_conn!(db1.conn);
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                date, app_type, provider_id, model, request_model, pricing_model,
                request_count, metered_request_count, success_count,
                input_tokens, output_tokens, input_reported, output_reported,
                cache_read_reported, priced_count, denominator_reported,
                fresh_input_reported, total_reported, input_token_semantics, total_cost_usd
             ) VALUES (?1, 'grokbuild', '_grok_session', 'grok-4.5-build', 'grok-4.5-build', 'grok-4.5-build',
                       1, 1, 1, 100, 10, 1, 1, 1, 1, 1, 1, 1, 2, '0.00026')",
            [&old_date],
        )?;
        conn.execute(
            "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
             VALUES (?1, 1, 1, ?2)",
            rusqlite::params![path1.to_string_lossy().to_string(), day_d_plus_2],
        )?;
    }
    // 首扫 [E(D-1), P(unsettled)] -> E 入库且延迟，边界已冻结
    let c1 = crate::services::session_usage::load_sync_cursors(&db1)?;
    let r1 = sync_single_grok_file(&db1, &path1, &c1)?;
    assert_eq!((r1.imported, r1.deferred_files), (1, 1));
    // 回滚去掉 P 重试 [E] -> E 命中已有行，但不得清除旧边界！
    write_session_file(
        temp.path(),
        "sess-p7-defer",
        std::slice::from_ref(&turn_e_dminus1),
    );
    let c2 = crate::services::session_usage::load_sync_cursors(&db1)?;
    assert_eq!(sync_single_grok_file(&db1, &path1, &c2)?.imported, 0);
    assert_eq!(db1.rollup_and_prune(30)?, 1);
    // 恢复按时间排序的 [E(D-1), A(D)]（A 被挤到 ordinal=2！）-> A 仍受水位保护绝不双算！
    write_session_file(temp.path(), "sess-p7-defer", &[turn_e_dminus1, turn_a]);
    lock_conn!(db1.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [path1.to_string_lossy().to_string()],
    )?;
    let c3 = crate::services::session_usage::load_sync_cursors(&db1)?;
    let r3 = sync_single_grok_file(&db1, &path1, &c3)?;
    assert_eq!(r3.imported, 0, "位移到 ordinal 2 的旧归档 A 仍不得双算");
    assert_eq!(r3.suspected_duplicates, 1);
    assert_eq!(db1.rollup_and_prune(30)?, 0);
    let s1 = db1.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s1.total_requests,
            s1.total_input_tokens,
            s1.total_output_tokens
        ),
        (2, 400, 40)
    );

    // 2) Finding #3：带未沉降事件 P 首次观察到未核验 B,C 时必须立即持久化负水位；
    //    随后截断仅留已沉降 P 重扫，仍须持续暴露未核验状态！
    let db3 = Database::memory()?;
    let turn_b = usage_event_line(
        day_d,
        "p7-b",
        &model_counters("grok-4.5-build", 200, 20, 0, 1),
    );
    let turn_p_live = usage_event_line(
        now_secs - 5,
        "p7-p-new",
        &model_counters("grok-4.5-build", 50, 5, 0, 1),
    );
    let path3 = write_session_file(temp.path(), "sess-p7-def-unres", &[turn_b, turn_p_live]);
    {
        let conn = lock_conn!(db3.conn);
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                date, app_type, provider_id, model, request_model, pricing_model,
                request_count, metered_request_count, success_count,
                input_tokens, output_tokens, input_reported, output_reported,
                cache_read_reported, priced_count, denominator_reported,
                fresh_input_reported, total_reported, input_token_semantics, total_cost_usd
             ) VALUES (?1, 'grokbuild', '_grok_session', 'grok-4.5-build', 'grok-4.5-build', 'grok-4.5-build',
                       1, 1, 1, 200, 20, 1, 1, 1, 1, 1, 1, 1, 2, '0.00052')",
            [&old_date],
        )?;
        conn.execute(
            "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
             VALUES (?1, 1, 1, ?2)",
            rusqlite::params![path3.to_string_lossy().to_string(), day_d_plus_1],
        )?;
    }
    let cd1 = crate::services::session_usage::load_sync_cursors(&db3)?;
    let rd1 = sync_single_grok_file(&db3, &path3, &cd1)?;
    assert_eq!((rd1.deferred_files, rd1.suspected_duplicates), (1, 1));
    let turn_p_settled = usage_event_line(
        day_d_plus_2,
        "p7-p-new",
        &model_counters("grok-4.5-build", 50, 5, 0, 1),
    );
    write_session_file(temp.path(), "sess-p7-def-unres", &[turn_p_settled]);
    let cd2 = crate::services::session_usage::load_sync_cursors(&db3)?;
    let rd2 = sync_single_grok_file(&db3, &path3, &cd2)?;
    assert_eq!(rd2.imported, 1);
    assert!(
        !rd2.errors.is_empty() && rd2.suspected_duplicates > 0,
        "延迟扫描持久化负水位后，截断仅留已沉降 P 仍须保持未核验告警"
    );

    // 3) Finding #4 + #5：同数值(500/80) 稳定 ID 兄弟不得窃取本轮仍存在的无 ID 剪枝绑定，
    //    且次轮无 ID 轮次补出 prompt_id 并修正 output 80 -> 81 时仍 1 对 1 命中旧绑定不双算！
    let db4 = Database::memory()?;
    lock_conn!(db4.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_reported, output_reported, cache_read_reported,
            total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
         ) VALUES ('grok_session:sess-p7-bind:idx0:grok-4.5-build', '_grok_session', 'grokbuild',
                   'grok-4.5-build', 'grok-4.5-build', 500, 80, 0, 0, 1, 1, 1, '0.00148', 1, 50, 200,
                   ?1, 'grok_session', 'sess-p7-bind')",
        [day_d],
    )?;
    assert_eq!(db4.rollup_and_prune(30)?, 1);

    let old_idless = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 500, 80, 0, 1));
    let same_count_stable = usage_event_line(
        day_d,
        "p7-same-500-80",
        &model_counters("grok-4.5-build", 500, 80, 0, 1),
    );
    let path4 = write_session_file(
        temp.path(),
        "sess-p7-bind",
        &[old_idless, same_count_stable.clone()],
    );
    let rb1 = sync_single_grok_file(&db4, &path4, &Default::default())?;
    assert_eq!(
        (rb1.imported, rb1.skipped),
        (1, 1),
        "同数值稳定 ID 兄弟不得窃取无 ID 轮次本轮刚绑定的 prune_bound 行"
    );
    // 次轮给旧轮次补出 prompt_id 且修正 output 80 -> 81 -> 仍 1 对 1 晋升跳过，总计仍为 2 条！
    let old_late_corrected = usage_event_line(
        day_d,
        "p7-old-late-81",
        &model_counters("grok-4.5-build", 500, 81, 0, 1),
    );
    write_session_file(
        temp.path(),
        "sess-p7-bind",
        &[old_late_corrected, same_count_stable],
    );
    let rb2 = sync_single_grok_file(&db4, &path4, &Default::default())?;
    assert_eq!(
        (rb2.imported, rb2.skipped),
        (0, 2),
        "补出 prompt_id 且同时修正 output 80->81 必须 1 对 1 命中未认领绑定行，绝不双算成 3 条"
    );

    // 4) Finding #9：空 modelUsage {"M": {}} 不得提前删掉 100/10 unknown 占位行；
    //    待后续 M 报出 100/10 时再完成替代（总计 1 行 100/10）！
    let db9 = Database::memory()?;
    let top_unk = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"p7-m-empty","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let path9 = write_session_file(temp.path(), "sess-p7-empty-mu", &[top_unk]);
    assert_eq!(
        sync_single_grok_file(&db9, &path9, &Default::default())?.imported,
        1
    );
    let empty_mu = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"p7-m-empty","stop_reason":"end_turn","usage":{{"modelUsage":{{"grok-4.5-build":{{}}}}}}}}}}}}"#
    );
    write_session_file(temp.path(), "sess-p7-empty-mu", &[empty_mu]);
    let _ = sync_single_grok_file(&db9, &path9, &Default::default())?;
    let mid_cnt: i64 = lock_conn!(db9.conn).query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE session_id = 'sess-p7-empty-mu'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(mid_cnt, 1, "空 modelUsage 不得提前删除 unknown 占位行");
    let full_mu = usage_event_line(
        day_d,
        "p7-m-empty",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    write_session_file(temp.path(), "sess-p7-empty-mu", &[full_mu]);
    assert_eq!(
        sync_single_grok_file(&db9, &path9, &Default::default())?.imported,
        1
    );
    let final_row: (String, i64) = lock_conn!(db9.conn).query_row(
        "SELECT model, output_tokens FROM proxy_request_logs WHERE session_id = 'sess-p7-empty-mu'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(final_row, ("grok-4.5-build".to_string(), 10));

    // 5) Finding #10：同秒两条等计数(100/10) unknown 轮次 -> A 保持 unknown，B 升级为真实模型 ->
    //    B 必须排除 A 保留的 rank 0 unknown，仅淘汰 rank 1 unknown，最终 2 行 20 output（绝非 3 行 30）！
    let db10 = Database::memory()?;
    let eq_unk = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let path10 = write_session_file(
        temp.path(),
        "sess-p7-eq-unk",
        &[eq_unk.clone(), eq_unk.clone()],
    );
    assert_eq!(
        sync_single_grok_file(&db10, &path10, &Default::default())?.imported,
        2
    );
    let b_real = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    write_session_file(temp.path(), "sess-p7-eq-unk", &[eq_unk, b_real]);
    let _ = sync_single_grok_file(&db10, &path10, &Default::default())?;
    let eq_rows: Vec<(String, i64)> = {
        let conn = lock_conn!(db10.conn);
        let mut stmt = conn.prepare(
            "SELECT model, output_tokens FROM proxy_request_logs
             WHERE session_id = 'sess-p7-eq-unk' ORDER BY model",
        )?;
        let mapped = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        mapped
    };
    assert_eq!(
        eq_rows,
        vec![
            ("grok-4.5-build".to_string(), 10),
            ("unknown".to_string(), 10),
        ],
        "等计数 unknown 碰撞中 A 保留 rank 0 时，B 必须仅淘汰未保留的 rank 1，不得残留成 3 行"
    );
    Ok(())
}

#[test]
fn grok_pass8_joint_resolution_unknown_twins_prune_bound_and_relocation_invariants(
) -> Result<(), AppError> {
    use chrono::TimeZone;
    let temp = tempfile::tempdir().expect("tempdir");
    let day_d = chrono::Local
        .with_ymd_and_hms(2025, 6, 15, 12, 0, 0)
        .single()
        .unwrap()
        .timestamp();
    let now_secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;

    // 1) P1 #1 & #2（混合与双稳定 ID 联合消解）：B=200 无 ID -> [A=10 无 ID, B=200 稳定] -> B 迁移旧行，A 独立入库得 210
    let db1 = Database::memory()?;
    let p1 = write_session_file(
        temp.path(),
        "sess-p8-rev",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 100, 200, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db1, &p1, &Default::default())?.imported,
        1
    );
    write_session_file(
        temp.path(),
        "sess-p8-rev",
        &[
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1)),
            usage_event_line(
                day_d,
                "p-b",
                &model_counters("grok-4.5-build", 100, 200, 0, 1),
            ),
        ],
    );
    assert_eq!(
        sync_single_grok_file(&db1, &p1, &Default::default())?.imported,
        2
    );
    let (c1, s1): (i64, i64) = lock_conn!(db1.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-p8-rev'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (c1, s1),
        (2, 210),
        "P1 #1: B=200 稳定须优先迁移旧行，得 210"
    );

    // 2) P1 #3（已归档稳定 A 绝不迁移存活兄弟 B=200）：
    let db3 = Database::memory()?;
    let p3 = write_session_file(
        temp.path(),
        "sess-p8-arch-a",
        &[usage_event_line(
            day_d,
            "p-a",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db3, &p3, &Default::default())?.imported,
        1
    );
    assert_eq!(db3.rollup_and_prune(30)?, 1);
    write_session_file(
        temp.path(),
        "sess-p8-arch-a",
        &[
            usage_event_line(
                day_d,
                "p-a",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            ),
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1)),
        ],
    );
    assert_eq!(
        sync_single_grok_file(&db3, &p3, &Default::default())?.imported,
        1
    );
    // 截断为仅 [A 稳定] -> Phase 0 立即跳过 A，存活 B=200 完整保留（总计 210 而非 20）！
    write_session_file(
        temp.path(),
        "sess-p8-arch-a",
        &[usage_event_line(
            day_d,
            "p-a",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db3, &p3, &Default::default())?.imported,
        0
    );
    let summary3 = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (summary3.total_requests, summary3.total_output_tokens),
        (2, 210),
        "P1 #3: 已归档稳定 A 不得劫持存活 B=200"
    );

    // 3) P1 #5（旧 idx0 剪枝绑定后无 ID 计数修正 80 -> 81，再晚到 prompt_id -> 始终仅 1 笔归档记录）：
    let db5 = Database::memory()?;
    {
        let conn = lock_conn!(db5.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                total_cost_usd, cost_multiplier, latency_ms, status_code, created_at,
                data_source, session_id, input_reported, output_reported, cache_read_reported, cost_complete
             ) VALUES (
                'grok_session:sess-p8-p5:idx0:grok-4.5-build', '_grok_session', 'grokbuild', 'grok-4.5-build', 'grok-4.5-build',
                500, 80, 0, 0, '0', '0', '0', '0', '0', '1', 0, 200, ?1,
                'grok_session', 'sess-p8-p5', 1, 1, 1, 1
             )",
            [day_d],
        )?;
    }
    assert_eq!(db5.rollup_and_prune(30)?, 1);
    let p5 = write_session_file(
        temp.path(),
        "sess-p8-p5",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 500, 80, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db5, &p5, &Default::default())?.imported,
        0
    );
    // 仍无 ID，计数修正为 81 -> 1 对 1 原地更新 prune_bound 而不双插！
    write_session_file(
        temp.path(),
        "sess-p8-p5",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 500, 81, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db5, &p5, &Default::default())?.imported,
        0
    );
    // 下一轮补出 prompt_id -> 晋升该绑定而不双插！
    write_session_file(
        temp.path(),
        "sess-p8-p5",
        &[usage_event_line(
            day_d,
            "p-late-81",
            &model_counters("grok-4.5-build", 500, 81, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db5, &p5, &Default::default())?.imported,
        0
    );
    let sum5 = db5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        sum5.total_requests, 1,
        "P1 #5: 绑定后无 ID 修正再晚到 ID 始终仅 1 笔"
    );

    // 4) P1 #6（unknown 升级与净新兄弟共享已占用 rank）：
    //    先导入 [B=M:200, A=unknown:10] -> 恢复 [A=M:10, C=M:30, B=M:200] -> 3 行 240（绝非 2 行 230）！
    let db6 = Database::memory()?;
    let a_unk = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let p6 = write_session_file(
        temp.path(),
        "sess-p8-rank",
        &[
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1)),
            a_unk,
        ],
    );
    assert_eq!(
        sync_single_grok_file(&db6, &p6, &Default::default())?.imported,
        2
    );
    write_session_file(
        temp.path(),
        "sess-p8-rank",
        &[
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1)),
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 30, 0, 1)),
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1)),
        ],
    );
    let _ = sync_single_grok_file(&db6, &p6, &Default::default())?;
    let (c6, s6): (i64, i64) = lock_conn!(db6.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-p8-rank'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (c6, s6),
        (3, 240),
        "P1 #6: unknown 升级占用的 #1 须对净新 C 不可见，得 3 行 240"
    );

    // 5) P1 #7（等计数双胞胎 unknown 同时升级为 M -> 2 行 M 共 20 output，0 条残留 unknown）：
    let db7 = Database::memory()?;
    let twin_unk = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let p7 = write_session_file(temp.path(), "sess-p8-twins", &[twin_unk.clone(), twin_unk]);
    assert_eq!(
        sync_single_grok_file(&db7, &p7, &Default::default())?.imported,
        2
    );
    let twin_real = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    write_session_file(
        temp.path(),
        "sess-p8-twins",
        &[twin_real.clone(), twin_real],
    );
    let _ = sync_single_grok_file(&db7, &p7, &Default::default())?;
    let (c7, s7, unk7): (i64, i64, i64) = lock_conn!(db7.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens), SUM(CASE WHEN model = 'unknown' THEN 1 ELSE 0 END)
         FROM proxy_request_logs WHERE session_id = 'sess-p8-twins'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(
        (c7, s7, unk7),
        (2, 20, 0),
        "P1 #7: 双胞胎 unknown 同时升级须逐一配对淘汰得 2 行 20"
    );

    // 6) P1 #8（存活 A=10, B=200 unknown -> 恢复修正后的 [B=201 M] -> 上报 Ambiguous，绝不借存活 A 误判归档！
    //    随后恢复原值 [B=200 M] -> 正确淘汰 B=200 unknown，得 2 行 210）：
    let db8 = Database::memory()?;
    let u10 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let u200 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":200,"cachedReadTokens":0}}}}}}}}"#
    );
    let p8 = write_session_file(temp.path(), "sess-p8-live-unk", &[u10, u200]);
    assert_eq!(
        sync_single_grok_file(&db8, &p8, &Default::default())?.imported,
        2
    );
    write_session_file(
        temp.path(),
        "sess-p8-live-unk",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 100, 201, 0, 1),
        )],
    );
    let r8_amb = sync_single_grok_file(&db8, &p8, &Default::default())?;
    assert_eq!(r8_amb.imported, 0);
    assert!(
        r8_amb.suspected_duplicates >= 1 && !r8_amb.errors.is_empty(),
        "P1 #8: B=201 面对两条存活 unknown 必须上报 Ambiguous，绝不把存活 A 误判为已归档"
    );
    // 随后恢复准确值 B=200 M -> 必须能正常升级淘汰 B=200 unknown（未被污染）
    write_session_file(
        temp.path(),
        "sess-p8-live-unk",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 100, 200, 0, 1),
        )],
    );
    let r8_ok = sync_single_grok_file(&db8, &p8, &Default::default())?;
    assert_eq!(r8_ok.imported, 1);
    let (c8, s8): (i64, i64) = lock_conn!(db8.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-p8-live-unk'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!((c8, s8), (2, 210));

    // 7) P2 #10 & #11（缺失未核验文件游标 + sessions <-> archived_sessions 迁回保留负水位）：
    let db11 = Database::memory()?;
    let grok_root = tempfile::tempdir().expect("grok root");
    let sessions_dir = grok_root.path().join("sessions");
    let archived_dir = grok_root.path().join("archived_sessions");
    let old_path = sessions_dir
        .join("enc")
        .join("sess-p8-move")
        .join("updates.jsonl");
    let new_path = archived_dir
        .join("enc")
        .join("sess-p8-move")
        .join("updates.jsonl");
    fs::create_dir_all(old_path.parent().unwrap()).unwrap();
    fs::create_dir_all(new_path.parent().unwrap()).unwrap();
    {
        let conn = lock_conn!(db11.conn);
        let old_date: String =
            conn.query_row("SELECT date(?1, 'unixepoch', 'localtime')", [day_d], |r| {
                r.get(0)
            })?;
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                date, app_type, provider_id, model, request_model, pricing_model,
                request_count, metered_request_count, success_count,
                input_tokens, output_tokens, input_reported, output_reported,
                priced_count, denominator_reported, fresh_input_reported,
                total_reported, input_token_semantics, total_cost_usd
             ) VALUES (?1, 'grokbuild', '_grok_session', 'grok-4.5-build', 'grok-4.5-build', 'grok-4.5-build',
                       1, 1, 1, 100, 10, 1, 1, 1, 1, 1, 1, 1, '0.001')",
            [&old_date],
        )?;
        // 初始在 sessions/ 路径下有正水位升级前游标
        conn.execute(
            "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
             VALUES (?1, ?2, 1, ?3)",
            rusqlite::params![old_path.to_string_lossy().to_string(), day_d + 60, day_d + 120],
        )?;
    }
    // 迁往 archived_sessions/：遇到未核验旧轮 + 未沉降新轮 P（mtime=0 暂缓落盘负水位）
    fs::write(
        &new_path,
        format!(
            "{}\n{}\n",
            usage_event_line(
                day_d,
                "old-1",
                &model_counters("grok-4.5-build", 100, 10, 0, 1)
            ),
            usage_event_line(
                now_secs,
                "p-new",
                &model_counters("grok-4.5-build", 200, 20, 0, 1),
            )
        ),
    )
    .unwrap();
    let cursors_m1 = crate::services::session_usage::load_sync_cursors(&db11)?;
    let r_m1 = sync_single_grok_file(&db11, &new_path, &cursors_m1)?;
    assert_eq!(r_m1.deferred_files, 1);
    assert!(r_m1.suspected_duplicates >= 1 && !r_m1.errors.is_empty());

    // 迁回旧路径 sessions/，此时仅保留已沉降的新轮 P -> 必须继续保留粘性未核验告警（P2 #11）！
    fs::remove_file(&new_path).unwrap();
    fs::write(
        &old_path,
        format!(
            "{}\n",
            usage_event_line(
                day_d + 86_400,
                "p-new",
                &model_counters("grok-4.5-build", 200, 20, 0, 1),
            )
        ),
    )
    .unwrap();
    let cursors_m2 = crate::services::session_usage::load_sync_cursors(&db11)?;
    let r_m2 = sync_single_grok_file(&db11, &old_path, &cursors_m2)?;
    assert_eq!(r_m2.imported, 1, "已沉降的新轮 P 应正常导入");
    assert!(
        r_m2.suspected_duplicates >= 1 && !r_m2.errors.is_empty(),
        "P2 #11: 迁回旧路径后绝不可因旧正水位游标而丢失暂缓期间持久化的未核验告警"
    );

    // 删除未核验文件 old_path，仅留健康文件 Y -> `sync_grokbuild_usage_from_roots` 仍暴露未核验告警（P2 #10）！
    fs::remove_file(&old_path).unwrap();
    let healthy_y = sessions_dir
        .join("enc")
        .join("sess-p8-ok")
        .join("updates.jsonl");
    fs::create_dir_all(healthy_y.parent().unwrap()).unwrap();
    fs::write(
        &healthy_y,
        format!(
            "{}\n",
            usage_event_line(
                day_d + 86_400,
                "y-1",
                &model_counters("grok-4.5-build", 50, 5, 0, 1),
            )
        ),
    )
    .unwrap();
    let r_roots = sync_grokbuild_usage_from_roots(&db11, &[sessions_dir, archived_dir])?;
    assert_eq!(r_roots.imported, 1, "健康会话 Y 应正常导入");
    assert!(
        r_roots.suspected_duplicates >= 1 && !r_roots.errors.is_empty(),
        "P2 #10: 已移除的未核验 Grok 会话文件必须继续上报，来源状态不得洗白为 complete"
    );
    crate::services::session_usage::record_source_sync(&db11, "grokbuild", &Ok(r_roots))?;
    let grok_status: String = lock_conn!(db11.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(grok_status, "scan_failed");
    Ok(())
}
