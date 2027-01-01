use super::*;

#[test]
fn grok_legacy_prune_without_ledger_restored_bc_does_not_suppress_or_ledger_unseen_c(
) -> Result<(), AppError> {
    // 复现 Finding #1、#2 与 #6：
    // 1) 共享日归档池（同日/同模型/同 provider 另有其他会话的 D(400/40)，总计 3 条 700/70）
    //    以及同数值改写（C 与旧 A 同为 100/10）下，恢复 B,C 且旧游标 offset=2 时，
    //    绝不写入伪账本键，也绝不静默宣称清洁对账——必须通过 suspected_duplicates + errors
    //    如实暴露未核验的升级前历史区间！
    // 2) 混合遗留 + 账本剪枝（Finding #2）：在升级前旧边界（offset=1）之后追加新轮次 E(300/30)
    //    并先剪枝 E 进 session_usage_dedup，随后重触文件再执行第二次 prune -> 冻结的
    //    last_byte_offset 持续保护旧边界，A 绝不双算，总计严格保持 2 条 (400/40)！
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let old_ts = fixed_past_local_noon();

    let old_date: String = lock_conn!(db.conn).query_row(
        "SELECT date(?1, 'unixepoch', 'localtime')",
        [old_ts],
        |r| r.get(0),
    )?;

    // --- 场景 1：共享日归档池 (A 100/10 + B 200/20 + D 400/40 = 3, 700, 70)，恢复 B(200/20), C(50/5) ---
    let turn_b = usage_event_line(
        old_ts + 60,
        "p-legacy-b",
        &model_counters("grok-4.5-build", 200, 20, 0, 1),
    );
    let turn_c_smaller = usage_event_line(
        old_ts + 120,
        "p-legacy-c-small",
        &model_counters("grok-4.5-build", 50, 5, 0, 1),
    );
    let path_shared = write_session_file(
        temp.path(),
        "sess-legacy-shared",
        &[turn_b.clone(), turn_c_smaller],
    );
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO usage_daily_rollups (
                date, app_type, provider_id, model, request_model, pricing_model,
                request_count, metered_request_count, success_count,
                input_tokens, output_tokens, input_reported, output_reported,
                cache_read_reported, priced_count, denominator_reported,
                fresh_input_reported, total_reported, input_token_semantics, total_cost_usd
             ) VALUES (?1, 'grokbuild', '_grok_session', 'grok-4.5-build', 'grok-4.5-build', 'grok-4.5-build',
                       3, 3, 3, 700, 70, 3, 3, 3, 3, 3, 3, 3, 2, '0.00182')",
            [&old_date],
        )?;
        conn.execute(
            "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
             VALUES (?1, 1, 2, ?2)",
            rusqlite::params![path_shared.to_string_lossy().to_string(), old_ts + 3600],
        )?;
    }
    let cursors1 = crate::services::session_usage::load_sync_cursors(&db)?;
    let r_shared = sync_single_grok_file(&db, &path_shared, &cursors1)?;
    assert_eq!(r_shared.imported, 0);
    assert_eq!(
        r_shared.suspected_duplicates, 2,
        "共享日归档池中缺乏逐条身份的旧区间必须如实标记 suspected_duplicates"
    );
    assert!(
        !r_shared.errors.is_empty(),
        "必须显式返回未核验历史诊断，不得静默报告清洁对账"
    );
    let shared_ledger_count: i64 = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*) FROM session_usage_dedup WHERE request_id LIKE 'grok_session:sess-legacy-shared:%'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        shared_ledger_count, 0,
        "未核验的旧区间轮次绝不可写入伪正向账本键"
    );

    // Pass 5 P1 #1：不触碰文件直接重新加载游标再扫一次（走 mtime 未变快速路径），
    // 仍须持续暴露未核验状态，record_source_sync 不得把来源状态翻转为 complete！
    let cursors_unchanged = crate::services::session_usage::load_sync_cursors(&db)?;
    let mut r_shared_2 = sync_single_grok_file(&db, &path_shared, &cursors_unchanged)?;
    r_shared_2.files_scanned = 1;
    assert!(
        !r_shared_2.errors.is_empty() && r_shared_2.suspected_duplicates > 0,
        "未变更文件的第二次扫描必须持续暴露未核验历史"
    );
    crate::services::session_usage::record_source_sync(&db, "grokbuild", &Ok(r_shared_2))?;
    let grok_status: String = lock_conn!(db.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        grok_status, "scan_failed",
        "存在未核验升级前历史时，二次无变更扫描后来源状态不得标为 complete"
    );

    // Pass 6 P1 #1：把该未核验文件改写为仅含晚于旧水位的单条新轮次 E 后重扫（变更扫描 + 再次无变更扫描），
    // 历史未核验标志必须保持粘性，两次扫描都须继续报错且 scan_status 维持 scan_failed！
    let turn_e_later = usage_event_line(
        old_ts + 7200,
        "p-legacy-e-later",
        &model_counters("grok-4.5-build", 400, 40, 0, 1),
    );
    write_session_file(temp.path(), "sess-legacy-shared", &[turn_e_later]);
    lock_conn!(db.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [path_shared.to_string_lossy().to_string()],
    )?;
    let cursors_trunc = crate::services::session_usage::load_sync_cursors(&db)?;
    let mut r_trunc = sync_single_grok_file(&db, &path_shared, &cursors_trunc)?;
    r_trunc.files_scanned = 1;
    assert_eq!(r_trunc.imported, 1, "晚于旧水位的新轮次 E 仍应正常导入");
    assert!(
        !r_trunc.errors.is_empty() && r_trunc.suspected_duplicates > 0,
        "截断重扫仅含新 E 时不得清除先前持久化的未核验历史告警"
    );
    crate::services::session_usage::record_source_sync(&db, "grokbuild", &Ok(r_trunc))?;
    let cursors_trunc_unchanged = crate::services::session_usage::load_sync_cursors(&db)?;
    let mut r_trunc_2 = sync_single_grok_file(&db, &path_shared, &cursors_trunc_unchanged)?;
    r_trunc_2.files_scanned = 1;
    assert!(
        !r_trunc_2.errors.is_empty() && r_trunc_2.suspected_duplicates > 0,
        "截断重扫后的下一次无变更扫描也必须持续暴露未核验历史"
    );
    crate::services::session_usage::record_source_sync(&db, "grokbuild", &Ok(r_trunc_2))?;
    let grok_status_after_trunc: String = lock_conn!(db.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(grok_status_after_trunc, "scan_failed");

    // --- 场景 2：同数值改写（C 与旧 A 均为 100/10）同样必须显式暴露而非假装核验通过 ---
    let turn_c_equal = usage_event_line(
        old_ts + 120,
        "p-legacy-c-equal",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let path_eq = write_session_file(temp.path(), "sess-legacy-eq", &[turn_b, turn_c_equal]);
    lock_conn!(db.conn).execute(
        "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
         VALUES (?1, 1, 2, ?2)",
        rusqlite::params![path_eq.to_string_lossy().to_string(), old_ts + 3600],
    )?;
    let cursors2 = crate::services::session_usage::load_sync_cursors(&db)?;
    let r_eq = sync_single_grok_file(&db, &path_eq, &cursors2)?;
    assert_eq!(r_eq.suspected_duplicates, 2);
    assert!(!r_eq.errors.is_empty());

    // --- 场景 3：混合遗留 + 账本剪枝 -> 重触 -> 二次剪枝（Finding #2） ---
    let db_mixed = Database::memory()?;
    let turn_old_a = usage_event_line(
        old_ts,
        "p-mix-a",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let turn_new_e = usage_event_line(
        old_ts + 120,
        "p-mix-e",
        &model_counters("grok-4.5-build", 300, 30, 0, 1),
    );
    let path_mix = write_session_file(
        temp.path(),
        "sess-mixed-prune",
        &[turn_old_a.clone(), turn_new_e.clone()],
    );
    {
        let conn = lock_conn!(db_mixed.conn);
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
        // 升级前仅同步了前 1 条 (A，水位位于 A 之后、E 之前)
        conn.execute(
            "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
             VALUES (?1, 1, 1, ?2)",
            rusqlite::params![path_mix.to_string_lossy().to_string(), old_ts + 60],
        )?;
    }

    let cursors_m1 = crate::services::session_usage::load_sync_cursors(&db_mixed)?;
    let rm1 = sync_single_grok_file(&db_mixed, &path_mix, &cursors_m1)?;
    assert_eq!(rm1.imported, 1, "边界后的新轮次 E 必须正常导入一次");
    assert_eq!(rm1.skipped, 1, "旧边界内的 A 必须跳过防双算");
    assert_eq!(rm1.suspected_duplicates, 1);
    assert!(!rm1.errors.is_empty());

    // 剪枝已超过 30 天的 E，使 session_usage_dedup 出现首个已归档账本键
    assert_eq!(db_mixed.rollup_and_prune(30)?, 1);

    // 重触同一文件（A、E 仍在文件内），保留冻结的 last_byte_offset 游标重扫
    write_session_file(temp.path(), "sess-mixed-prune", &[turn_old_a, turn_new_e]);
    lock_conn!(db_mixed.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [path_mix.to_string_lossy().to_string()],
    )?;
    let cursors_m2 = crate::services::session_usage::load_sync_cursors(&db_mixed)?;
    let rm2 = sync_single_grok_file(&db_mixed, &path_mix, &cursors_m2)?;
    assert_eq!(
        rm2.imported, 0,
        "E 归档入账本后重触文件，旧边界内的 A 仍须被冻结边界保护，绝不重放双算"
    );
    assert_eq!(db_mixed.rollup_and_prune(30)?, 0);

    let sm = db_mixed.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            sm.total_requests,
            sm.total_input_tokens,
            sm.total_output_tokens
        ),
        (2, 400, 40),
        "首次剪枝 + 重触 + 二次剪枝后总计必须精确为 A + E"
    );

    // --- 场景 4（Pass 5 P1 #2）：首个升级快照省略了旧前缀 A，仅含晚于旧水位的 E；
    //     剪枝 E 后再恢复 [A, E] 重扫并二次剪枝 -> 原始旧边界必须保留，总计严格为 2 条 (400/40)！---
    let db_omitted = Database::memory()?;
    let turn_a_om = usage_event_line(
        old_ts,
        "p-om-a",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let turn_e_om = usage_event_line(
        old_ts + 7200,
        "p-om-e",
        &model_counters("grok-4.5-build", 300, 30, 0, 1),
    );
    let path_om = write_session_file(
        temp.path(),
        "sess-omitted-prefix",
        std::slice::from_ref(&turn_e_om),
    );
    {
        let conn = lock_conn!(db_omitted.conn);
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
            rusqlite::params![path_om.to_string_lossy().to_string(), old_ts + 3600],
        )?;
    }

    let cursors_om1 = crate::services::session_usage::load_sync_cursors(&db_omitted)?;
    let r_om1 = sync_single_grok_file(&db_omitted, &path_om, &cursors_om1)?;
    assert_eq!(r_om1.imported, 1, "仅含 E 的首轮扫描应导入 E");
    assert_eq!(db_omitted.rollup_and_prune(30)?, 1);

    // 恢复 A、E 并重扫：原始旧边界(offset=1, wm=old_ts+3600) 必须仍在，不得把 A 重放双算
    write_session_file(temp.path(), "sess-omitted-prefix", &[turn_a_om, turn_e_om]);
    lock_conn!(db_omitted.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [path_om.to_string_lossy().to_string()],
    )?;
    let cursors_om2 = crate::services::session_usage::load_sync_cursors(&db_omitted)?;
    let r_om2 = sync_single_grok_file(&db_omitted, &path_om, &cursors_om2)?;
    assert_eq!(r_om2.imported, 0, "恢复旧前缀 A 后仍须受保留的旧边界保护");
    assert_eq!(r_om2.suspected_duplicates, 1);
    assert_eq!(db_omitted.rollup_and_prune(30)?, 0);

    let s_om = db_omitted.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s_om.total_requests,
            s_om.total_input_tokens,
            s_om.total_output_tokens
        ),
        (2, 400, 40),
        "首轮省略旧前缀后剪枝再恢复旧前缀，总计不得变成 3 条 (500/50)"
    );

    // --- 场景 5（Pass 6 P1 #2）：A 在 day D 归档，旧游标 offset=1、水位 D+2；
    //     首轮升级仅出现早于旧水位的回填新轮次 E（day D+1，当日无日归档，因此 E 位于 ordinal=1 且新插入）；
    //     新插入的 E 绝不可算作已证明旧历史覆盖而清除边界！剪枝 E 后恢复 [A, E] -> 总计仍为 2 条 (400/40)！---
    let db_backfill = Database::memory()?;
    let day_d = old_ts;
    let day_d_plus_1 = old_ts + 86_400;
    let day_d_plus_2 = old_ts + 2 * 86_400;
    let turn_a_bf = usage_event_line(
        day_d,
        "p-bf-a",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let turn_e_bf = usage_event_line(
        day_d_plus_1,
        "p-bf-e",
        &model_counters("grok-4.5-build", 300, 30, 0, 1),
    );
    let path_bf = write_session_file(
        temp.path(),
        "sess-bf-ordinal",
        std::slice::from_ref(&turn_e_bf),
    );
    {
        let conn = lock_conn!(db_backfill.conn);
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
            rusqlite::params![path_bf.to_string_lossy().to_string(), day_d_plus_2],
        )?;
    }
    let cursors_bf1 = crate::services::session_usage::load_sync_cursors(&db_backfill)?;
    assert_eq!(
        sync_single_grok_file(&db_backfill, &path_bf, &cursors_bf1)?.imported,
        1
    );
    assert_eq!(db_backfill.rollup_and_prune(30)?, 1);

    write_session_file(temp.path(), "sess-bf-ordinal", &[turn_a_bf, turn_e_bf]);
    lock_conn!(db_backfill.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [path_bf.to_string_lossy().to_string()],
    )?;
    let cursors_bf2 = crate::services::session_usage::load_sync_cursors(&db_backfill)?;
    let r_bf2 = sync_single_grok_file(&db_backfill, &path_bf, &cursors_bf2)?;
    assert_eq!(
        r_bf2.imported, 0,
        "新插入的回填 E 不得清除旧边界，恢复 A 后必须仍跳过 A 防双算"
    );
    assert_eq!(db_backfill.rollup_and_prune(30)?, 0);
    let s_bf = db_backfill.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s_bf.total_requests,
            s_bf.total_input_tokens,
            s_bf.total_output_tokens
        ),
        (2, 400, 40)
    );
    Ok(())
}

#[test]
fn legacy_grok_idx_pruned_before_rescan_does_not_double_count() -> Result<(), AppError> {
    // 复现 Finding #3：升级前遗留的 grok_session:S:idx0:M (500/80/cache=0) 先被剪枝，
    // 随后同秒内并存：
    // 1) 原无 ID 500/80/cache=0 -> 消费 :rank0 跳过一次；
    // 2) 新带 prompt_id 的 500/80/cache=0 -> 有稳定 ID，不得命中旧 idx 别名，必须导入；
    // 3) 新无 ID 但 cachedReadTokens=100 不同的 500/80/cache=100 -> 属性不同，必须导入；
    // 4) 第二条同属性无 ID 500/80/cache=0 -> :rank0 已消费，必须导入！
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");
    let old_ts = fixed_past_local_noon();

    lock_conn!(db.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_reported, output_reported, cache_read_reported,
            total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
         ) VALUES ('grok_session:sess-idx-prune:idx0:grok-4.5-build', '_grok_session', 'grokbuild',
                   'grok-4.5-build', 'grok-4.5-build', 500, 80, 0, 0, 1, 1, 1, '0.00148', 1, 50, 200,
                   ?1, 'grok_session', 'sess-idx-prune')",
        [old_ts],
    )?;

    assert_eq!(db.rollup_and_prune(30)?, 1);

    let old_line = usage_event_line(old_ts, "", &model_counters("grok-4.5-build", 500, 80, 0, 1));
    let new_with_id = usage_event_line(
        old_ts,
        "p-new-same-sec",
        &model_counters("grok-4.5-build", 500, 80, 0, 1),
    );
    let new_diff_cache = usage_event_line(
        old_ts,
        "",
        &model_counters("grok-4.5-build", 500, 80, 100, 1),
    );
    let second_same_idless =
        usage_event_line(old_ts, "", &model_counters("grok-4.5-build", 500, 80, 0, 1));
    let path = write_session_file(
        temp.path(),
        "sess-idx-prune",
        &[old_line, new_with_id, new_diff_cache, second_same_idless],
    );
    let r = sync_single_grok_file(&db, &path, &Default::default())?;
    assert_eq!(
        (r.imported, r.skipped),
        (3, 1),
        "单条已剪枝 idx0 别名最多消费 1 条同属性无 ID 轮次，不得误吞稳定 ID 或不同缓存/第二条同秒兄弟"
    );

    assert_eq!(db.rollup_and_prune(30)?, 3);
    let r2 = sync_single_grok_file(&db, &path, &Default::default())?;
    assert_eq!(r2.imported, 0, "二次重扫后 4 条轮次全部保持幂等");
    assert_eq!(db.rollup_and_prune(30)?, 0);

    let s = db.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s.total_requests,
            s.total_input_tokens,
            s.total_output_tokens,
            s.total_cache_read_tokens
        ),
        (4, 1900, 320, 100)
    );

    // 场景 B（Pass 5 P1 #3）：唯一旧无 ID idx0 行剪枝后先重放一次（原地 1 对 1 绑定），
    // 随后文件仅给这同一轮次补上 prompt_id -> 必须命中原地绑定的 semantic_id 并跳过，总计仍为 500/80！
    let db_late = Database::memory()?;
    lock_conn!(db_late.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_reported, output_reported, cache_read_reported,
            total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
         ) VALUES ('grok_session:sess-idx-late:idx0:grok-4.5-build', '_grok_session', 'grokbuild',
                   'grok-4.5-build', 'grok-4.5-build', 500, 80, 0, 0, 1, 1, 1, '0.00148', 1, 50, 200,
                   ?1, 'grok_session', 'sess-idx-late')",
        [old_ts],
    )?;
    assert_eq!(db_late.rollup_and_prune(30)?, 1);

    let only_old = usage_event_line(old_ts, "", &model_counters("grok-4.5-build", 500, 80, 0, 1));
    let path_late = write_session_file(temp.path(), "sess-idx-late", &[only_old]);
    let rl1 = sync_single_grok_file(&db_late, &path_late, &Default::default())?;
    assert_eq!((rl1.imported, rl1.skipped), (0, 1));

    let old_with_late_id = usage_event_line(
        old_ts,
        "p-late-arrived",
        &model_counters("grok-4.5-build", 500, 80, 0, 1),
    );
    write_session_file(temp.path(), "sess-idx-late", &[old_with_late_id]);
    let rl2 = sync_single_grok_file(&db_late, &path_late, &Default::default())?;
    assert_eq!(
        (rl2.imported, rl2.skipped),
        (0, 1),
        "唯一重放绑定后再给同一轮次补上 prompt_id，不得绕过旧别名而双算"
    );
    let s_late = db_late.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s_late.total_requests,
            s_late.total_input_tokens,
            s_late.total_output_tokens
        ),
        (1, 500, 80)
    );

    // 场景 C（Pass 6 P1 #3）：同一原始时间戳下并存 1 条旧无 ID 剪枝轮次(500/80) 与 1 条无关稳定 ID 兄弟(300/40)；
    // 首轮扫描必须绑定旧无 ID 轮次并导入稳定兄弟，次轮给旧轮次补上 prompt_id 后仍跳过旧轮次（总计 2 条 800/120）！
    let db_sib = Database::memory()?;
    lock_conn!(db_sib.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_reported, output_reported, cache_read_reported,
            total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
         ) VALUES ('grok_session:sess-idx-sib:idx0:grok-4.5-build', '_grok_session', 'grokbuild',
                   'grok-4.5-build', 'grok-4.5-build', 500, 80, 0, 0, 1, 1, 1, '0.00148', 1, 50, 200,
                   ?1, 'grok_session', 'sess-idx-sib')",
        [old_ts],
    )?;
    assert_eq!(db_sib.rollup_and_prune(30)?, 1);

    let old_idless_sib =
        usage_event_line(old_ts, "", &model_counters("grok-4.5-build", 500, 80, 0, 1));
    let stable_sibling = usage_event_line(
        old_ts,
        "p-unrelated-sibling",
        &model_counters("grok-4.5-build", 300, 40, 0, 1),
    );
    let path_sib = write_session_file(
        temp.path(),
        "sess-idx-sib",
        &[old_idless_sib, stable_sibling.clone()],
    );
    let rs1 = sync_single_grok_file(&db_sib, &path_sib, &Default::default())?;
    assert_eq!(
        (rs1.imported, rs1.skipped),
        (1, 1),
        "同秒无关稳定 ID 兄弟应正常导入，且不得阻断旧无 ID 剪枝别名的 1 对 1 绑定"
    );

    let old_now_with_id = usage_event_line(
        old_ts,
        "p-old-got-id",
        &model_counters("grok-4.5-build", 500, 80, 0, 1),
    );
    write_session_file(
        temp.path(),
        "sess-idx-sib",
        &[old_now_with_id, stable_sibling],
    );
    let rs2 = sync_single_grok_file(&db_sib, &path_sib, &Default::default())?;
    assert_eq!(
        (rs2.imported, rs2.skipped),
        (0, 2),
        "旧轮次补出 prompt_id 后必须命中原地绑定并跳过，不得双算"
    );
    let s_sib = db_sib.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            s_sib.total_requests,
            s_sib.total_input_tokens,
            s_sib.total_output_tokens
        ),
        (2, 800, 120)
    );
    Ok(())
}

#[test]
fn grok_subsecond_and_same_second_collision_prefix_truncation_never_hijacks_sibling(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().expect("tempdir");

    // 场景 A：同秒不同毫秒（12:00:00.100Z 与 12:00:00.900Z），保留亚秒精度后绝不进入同一碰撞组
    let subsec_a = format!(
        r#"{{"timestamp":"2026-01-01T12:00:00.100Z","method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"modelUsage":{{{}}}}}}}}}}}"#,
        model_counters("grok-4.5-build", 100, 10, 0, 1)
    );
    let subsec_b = format!(
        r#"{{"timestamp":"2026-01-01T12:00:00.900Z","method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"modelUsage":{{{}}}}}}}}}}}"#,
        model_counters("grok-4.5-build", 200, 200, 0, 1)
    );
    let path_sub = write_session_file(temp.path(), "sess-subsec", &[subsec_a, subsec_b]);
    assert_eq!(
        sync_single_grok_file(&db, &path_sub, &Default::default())?.imported,
        2
    );

    // 前缀截断移除 A，且 B 同时补出 prompt_id -> 仅 B 重键为 p-sub-b，A(10) 完好无损
    let subsec_b_with_id = format!(
        r#"{{"timestamp":"2026-01-01T12:00:00.900Z","method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"p-sub-b","stop_reason":"end_turn","usage":{{"modelUsage":{{{}}}}}}}}}}}"#,
        model_counters("grok-4.5-build", 200, 200, 0, 1)
    );
    write_session_file(temp.path(), "sess-subsec", &[subsec_b_with_id]);
    let _ = sync_single_grok_file(&db, &path_sub, &Default::default())?;

    let sub_rows: Vec<(String, i64)> = {
        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT request_id, output_tokens FROM proxy_request_logs
             WHERE session_id = 'sess-subsec' ORDER BY output_tokens",
        )?;
        let mapped = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        mapped
    };
    assert_eq!(sub_rows.len(), 2, "同秒不同毫秒截断重键后必须仍为 2 行");
    assert_eq!(sub_rows[0].1, 10, "A 的 output=10 不得被 B 劫持覆盖");
    assert_eq!(
        sub_rows[1],
        (
            "grok_session:sess-subsec:p-sub-b:grok-4.5-build".to_string(),
            200
        )
    );

    // 场景 B：完全相同的整数秒时间戳碰撞组（A output=10, B output=200），
    // 截断 A 并给 B 补出 prompt_id -> 精确收窄到 B(#1)，绝不劫持 A(rank 0)！
    let same_ts = OLD_EPOCH + 500;
    let coll_a = usage_event_line(
        same_ts,
        "",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let coll_b = usage_event_line(
        same_ts,
        "",
        &model_counters("grok-4.5-build", 200, 200, 0, 1),
    );
    let path_coll = write_session_file(temp.path(), "sess-same-sec", &[coll_a, coll_b.clone()]);
    assert_eq!(
        sync_single_grok_file(&db, &path_coll, &Default::default())?.imported,
        2
    );

    // 中间态（Finding #4）：截断 A 后仅剩仍无 prompt_id 的 B(200) 先扫一轮，
    // B 必须先在碰撞组中绑定到自身 `#1` 存活行，绝不把 A(10) 覆写成 200（总计须为 210 而非 400）！
    write_session_file(temp.path(), "sess-same-sec", &[coll_b]);
    let _ = sync_single_grok_file(&db, &path_coll, &Default::default())?;
    let (mid_cnt, mid_sum): (i64, i64) = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-same-sec'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (mid_cnt, mid_sum),
        (2, 210),
        "无 prompt_id 中间态扫描截断前缀后不得把 B(200) 覆盖到 A(10) 上"
    );

    let coll_b_with_id = usage_event_line(
        same_ts,
        "p-coll-b",
        &model_counters("grok-4.5-build", 200, 200, 0, 1),
    );
    write_session_file(temp.path(), "sess-same-sec", &[coll_b_with_id]);
    let _ = sync_single_grok_file(&db, &path_coll, &Default::default())?;

    let coll_rows: Vec<(String, i64)> = {
        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT request_id, output_tokens FROM proxy_request_logs
             WHERE session_id = 'sess-same-sec' ORDER BY output_tokens",
        )?;
        let mapped = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        mapped
    };
    assert_eq!(
        coll_rows.len(),
        2,
        "同秒碰撞组截断重键后不得产生第 3 行或丢行"
    );
    assert_eq!(coll_rows[0].1, 10, "A(output=10) 不得被 B 劫持");
    assert_eq!(
        coll_rows[1],
        (
            "grok_session:sess-same-sec:p-coll-b:grok-4.5-build".to_string(),
            200
        )
    );

    // 场景 C（Pass 5 P1 #4）：同秒碰撞组 [A(10), B(200)] 保持原序，仅修正 A 的 output 10 -> 11，
    // B 保持 200 -> 2 趟全组消解先匹配 B(#1)，再把 A(11) 绑定回 rank 0，总计 2 行 211（而非 3 行 221）！
    let corr_a = usage_event_line(
        same_ts,
        "",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let corr_b = usage_event_line(
        same_ts,
        "",
        &model_counters("grok-4.5-build", 200, 200, 0, 1),
    );
    let path_corr = write_session_file(temp.path(), "sess-corr-coll", &[corr_a, corr_b.clone()]);
    assert_eq!(
        sync_single_grok_file(&db, &path_corr, &Default::default())?.imported,
        2
    );
    let corr_a_fixed = usage_event_line(
        same_ts,
        "",
        &model_counters("grok-4.5-build", 100, 11, 0, 1),
    );
    write_session_file(temp.path(), "sess-corr-coll", &[corr_a_fixed, corr_b]);
    let _ = sync_single_grok_file(&db, &path_corr, &Default::default())?;
    let (corr_cnt, corr_sum): (i64, i64) = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-corr-coll'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (corr_cnt, corr_sum),
        (2, 211),
        "同秒碰撞组内单条计数修正（10->11）不得分配第 3 行"
    );

    // 场景 C2（Pass 6 P1 #4）：同秒碰撞组 [A=10, B=200] 缩减为仅剩修改后的 [A=11]，
    // 必须判定为 Ambiguous：保留既有 [10, 200] 两行（总计 210，绝非伪造第 3 行 221）并上报告警！
    let shrink_a = usage_event_line(
        same_ts,
        "",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let shrink_b = usage_event_line(
        same_ts,
        "",
        &model_counters("grok-4.5-build", 200, 200, 0, 1),
    );
    let path_shrink = write_session_file(temp.path(), "sess-shrink-coll", &[shrink_a, shrink_b]);
    assert_eq!(
        sync_single_grok_file(&db, &path_shrink, &Default::default())?.imported,
        2
    );
    let shrink_a_edited = usage_event_line(
        same_ts,
        "",
        &model_counters("grok-4.5-build", 100, 11, 0, 1),
    );
    write_session_file(temp.path(), "sess-shrink-coll", &[shrink_a_edited]);
    let r_shrink = sync_single_grok_file(&db, &path_shrink, &Default::default())?;
    assert_eq!(
        r_shrink.imported, 0,
        "缩减且计数变化的歧义碰撞不得伪造第 3 行"
    );
    assert!(r_shrink.suspected_duplicates >= 1 && !r_shrink.errors.is_empty());
    let (sh_cnt, sh_sum): (i64, i64) = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-shrink-coll'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (sh_cnt, sh_sum),
        (2, 210),
        "歧义缩减时必须完好保留既有 [10, 200] 两行"
    );

    // 场景 D（Pass 5 P1 #5 + Pass 6 P1 #5）：同秒两条无 prompt_id 且缺 modelUsage 的 unknown 行 A(10), B(200)，
    // 截断 A 后仅恢复携带真实模型 grok-4.5-build 的 B(200) -> 必须仅删除 B 对应的 rank 1 unknown 占位，
    // 保留 A(10, unknown)，总计 2 行 210；随后再触碰重扫同一 B-only 真实模型快照一次，
    // 必须先识别 B 已有真实模型行，绝不可把残存的 A(10, unknown) 误删（仍为 2 行 210）！
    let unk_a = format!(
        r#"{{"timestamp":{same_ts},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let unk_b = format!(
        r#"{{"timestamp":{same_ts},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":200,"outputTokens":200,"cachedReadTokens":0}}}}}}}}"#
    );
    let path_unk = write_session_file(temp.path(), "sess-unk-coll", &[unk_a, unk_b]);
    assert_eq!(
        sync_single_grok_file(&db, &path_unk, &Default::default())?.imported,
        2
    );
    let resolved_b_only = usage_event_line(
        same_ts,
        "",
        &model_counters("grok-4.5-build", 200, 200, 0, 1),
    );
    write_session_file(
        temp.path(),
        "sess-unk-coll",
        std::slice::from_ref(&resolved_b_only),
    );
    let _ = sync_single_grok_file(&db, &path_unk, &Default::default())?;

    // Pass 6 P1 #5：再次触碰并重扫同一个 B-only 真实模型快照，A(10, unknown) 仍须完好存活！
    write_session_file(temp.path(), "sess-unk-coll", &[resolved_b_only]);
    let _ = sync_single_grok_file(&db, &path_unk, &Default::default())?;

    let unk_rows: Vec<(String, i64)> = {
        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT model, output_tokens FROM proxy_request_logs
             WHERE session_id = 'sess-unk-coll' ORDER BY output_tokens",
        )?;
        let mapped = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        mapped
    };
    assert_eq!(
        unk_rows,
        vec![
            ("unknown".to_string(), 10),
            ("grok-4.5-build".to_string(), 200),
        ],
        "跨模型消解 unknown 占位行及后续再次重扫都必须完好保留 A(10)"
    );

    // Pass 7 P1 #8：接着仅恢复携带真实模型 grok-4.5-build 的 A(10)（仍无 prompt_id），
    // 必须识别 A(10) 唯一精确匹配存活 unknown 行 A(10)，绝不可覆写 B(200, grok-4.5-build)！
    let resolved_a_only = usage_event_line(
        same_ts,
        "",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    write_session_file(temp.path(), "sess-unk-coll", &[resolved_a_only]);
    let _ = sync_single_grok_file(&db, &path_unk, &Default::default())?;
    let unk_rows_after_a: Vec<(String, i64)> = {
        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT model, output_tokens FROM proxy_request_logs
             WHERE session_id = 'sess-unk-coll' ORDER BY output_tokens",
        )?;
        let mapped = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        mapped
    };
    assert_eq!(
        unk_rows_after_a,
        vec![
            ("grok-4.5-build".to_string(), 10),
            ("grok-4.5-build".to_string(), 200),
        ],
        "仅恢复 A(10, real) 时必须升级 A 的 unknown 行并完好保留 B(200, real)"
    );
    Ok(())
}
