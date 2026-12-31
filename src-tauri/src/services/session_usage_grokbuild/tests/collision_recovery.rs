use super::*;

#[test]
fn grok_pass11_all_static_verification_regressions() -> Result<(), AppError> {
    let temp = tempdir().expect("tempdir p11");
    let day_d = fixed_past_local_noon() - 45 * 86_400;

    // 1) P1 #3：无 ID B=200 晋升为稳定 B=200 后，仅呈现不同稳定 ID A=10（及等计数 A2=200）绝不重命名或覆盖 B！
    let db3 = Database::memory()?;
    let idless_b200 =
        usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1));
    let stable_b200 = usage_event_line(
        day_d,
        "b-owner",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );
    let stable_a10 = usage_event_line(
        day_d,
        "a-distinct",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let stable_a200 = usage_event_line(
        day_d,
        "a-equal-200",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );
    let p3 = write_session_file(temp.path(), "sess-p11-3", &[idless_b200]);
    assert_eq!(
        sync_single_grok_file(&db3, &p3, &Default::default())?.imported,
        1
    );
    write_session_file(temp.path(), "sess-p11-3", &[stable_b200]);
    let _ = sync_single_grok_file(&db3, &p3, &Default::default())?;
    write_session_file(temp.path(), "sess-p11-3", &[stable_a10]);
    assert_eq!(
        sync_single_grok_file(&db3, &p3, &Default::default())?.imported,
        1
    );
    let sum3 = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum3.total_requests, sum3.total_output_tokens),
        (2, 210),
        "Pass-11 P1 #3: 不同稳定 ID A=10 不得重命名或覆盖已晋升存活稳定所有者 B=200"
    );
    write_session_file(temp.path(), "sess-p11-3", &[stable_a200]);
    assert_eq!(
        sync_single_grok_file(&db3, &p3, &Default::default())?.imported,
        1
    );
    let sum3_eq = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum3_eq.total_requests, sum3_eq.total_output_tokens),
        (3, 410)
    );

    // 2) P1 #4：双剪枝 unknown=10 解析为 [M:10, M:10] 后，将新第 3 轮置于首位扫描 [M:50, M:10, M:10] 两次 -> 严守 3 / 70！
    let db4 = Database::memory()?;
    let unk10 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let m10 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    let m50 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 50, 0, 1));
    let p4 = write_session_file(temp.path(), "sess-p11-4", &[unk10.clone(), unk10]);
    assert_eq!(
        sync_single_grok_file(&db4, &p4, &Default::default())?.imported,
        2
    );
    assert_eq!(db4.rollup_and_prune(30)?, 2);
    write_session_file(temp.path(), "sess-p11-4", &[m10.clone(), m10.clone()]);
    assert_eq!(
        sync_single_grok_file(&db4, &p4, &Default::default())?.imported,
        0
    );
    write_session_file(
        temp.path(),
        "sess-p11-4",
        &[m50.clone(), m10.clone(), m10.clone()],
    );
    assert_eq!(
        sync_single_grok_file(&db4, &p4, &Default::default())?.imported,
        1
    );
    // 第二次重扫（文件 mtime 推进）绝不得覆写已认领归档键后多插第 4 行！
    write_session_file(temp.path(), "sess-p11-4", &[m50, m10.clone(), m10]);
    assert_eq!(
        sync_single_grok_file(&db4, &p4, &Default::default())?.imported,
        0
    );
    let sum4 = db4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum4.total_requests, sum4.total_output_tokens),
        (3, 70),
        "Pass-11 P1 #4: 新轮次置于首位重扫两次后必须精确保持 3 请求 / 70 输出"
    );

    // 3) P1 #5：以 `idx` 开头的真实稳定 prompt_id（如 `idx-current` 或 `idx0`）绝不得被旧版 `idx` 桥接劫持覆盖！
    let db5 = Database::memory()?;
    let idx_curr_200 = usage_event_line(
        day_d,
        "idx-current",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );
    let idless_10 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    let p5 = write_session_file(
        temp.path(),
        "sess-p11-5",
        std::slice::from_ref(&idx_curr_200),
    );
    assert_eq!(
        sync_single_grok_file(&db5, &p5, &Default::default())?.imported,
        1
    );
    write_session_file(temp.path(), "sess-p11-5", &[idx_curr_200, idless_10]);
    assert_eq!(
        sync_single_grok_file(&db5, &p5, &Default::default())?.imported,
        1
    );
    let sum5 = db5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum5.total_requests, sum5.total_output_tokens),
        (2, 210),
        "Pass-11 P1 #5: 稳定 prompt_id `idx-current` 不得被旧版 idx 桥接重命名或覆写"
    );

    // 4) P2 #6：`[unknown:10, unknown:200] -> [M:201]` 歧义后仅保留幸存兄弟 `[unknown:10]`（配合干净正向冻结边界），
    //    不得清除未消解碰撞歧义告警，直至 `[unknown:10, M:201]` 完整对账全部两个槽位后才恢复 complete！
    let db6 = Database::memory()?;
    let grok_root6 = tempfile::tempdir().expect("grok root p11-6");
    let sessions6 = grok_root6.path().join("sessions");
    let file6 = sessions6
        .join("enc")
        .join("sess-p11-6")
        .join("updates.jsonl");
    fs::create_dir_all(file6.parent().unwrap()).unwrap();
    let u10 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let u200 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":200,"cachedReadTokens":0}}}}}}}}"#
    );
    let m201 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 201, 0, 1));
    fs::write(&file6, format!("{u10}\n{u200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&sessions6))?.imported,
        2
    );
    lock_conn!(db6.conn).execute(
        "UPDATE session_log_sync
         SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
         WHERE file_path = ?2",
        rusqlite::params![day_d - 86_400, file6.to_string_lossy().to_string()],
    )?;
    fs::write(&file6, format!("{m201}\n")).unwrap();
    let r6_amb = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&sessions6))?;
    assert!(r6_amb.suspected_duplicates >= 1 && !r6_amb.errors.is_empty());

    // 仅保留幸存兄弟 `[unknown:10]` -> 不得清除 M:201 争议告警！
    lock_conn!(db6.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file6.to_string_lossy().to_string()],
    )?;
    fs::write(&file6, format!("{u10}\n")).unwrap();
    let r6_sub = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&sessions6))?;
    assert!(
        r6_sub.suspected_duplicates >= 1 && !r6_sub.errors.is_empty(),
        "Pass-11 P2 #6: 仅保留幸存兄弟 [unknown:10] 时绝不得洗白尚未核销的 M:201 争议"
    );
    crate::services::session_usage::record_source_sync(&db6, "grokbuild", &Ok(r6_sub))?;
    let st6_sub: String = lock_conn!(db6.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(st6_sub, "scan_failed");

    // 完整呈现 `[unknown:10, M:201]` 正面对账两个槽位 -> 告警清除并恢复 complete！
    lock_conn!(db6.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file6.to_string_lossy().to_string()],
    )?;
    fs::write(&file6, format!("{u10}\n{m201}\n")).unwrap();
    let r6_ok = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&sessions6))?;
    assert_eq!(r6_ok.suspected_duplicates, 0);
    assert!(r6_ok.errors.is_empty());
    crate::services::session_usage::record_source_sync(&db6, "grokbuild", &Ok(r6_ok))?;
    let st6_ok: String = lock_conn!(db6.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(st6_ok, "complete");
    Ok(())
}

#[test]
fn grok_pass12_all_static_verification_regressions() -> Result<(), AppError> {
    let temp = tempdir().expect("tempdir p12");
    let day_d = fixed_past_local_noon() - 45 * 86_400;

    // 1) P1 #2：无 ID unknown=200 解析为稳定 B:M=200 后，仅呈现不同稳定占位 `A:unknown=10`（及等计数 `A2:unknown=200`）
    //    绝不得被 Phase 2E 或 Phase 3 误判为已升级回退 unknown 而静默丢弃！
    let db2 = Database::memory()?;
    let idless_unk_200 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":200,"cachedReadTokens":0}}}}}}}}"#
    );
    let stable_bm_200 = usage_event_line(
        day_d,
        "b-owner",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );
    let stable_a_unk_10 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"a-distinct","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let stable_a2_unk_200 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"a-equal-200","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":200,"cachedReadTokens":0}}}}}}}}"#
    );
    let p2 = write_session_file(temp.path(), "sess-p12-2", &[idless_unk_200]);
    assert_eq!(
        sync_single_grok_file(&db2, &p2, &Default::default())?.imported,
        1
    );
    write_session_file(temp.path(), "sess-p12-2", &[stable_bm_200]);
    let _ = sync_single_grok_file(&db2, &p2, &Default::default())?;
    write_session_file(temp.path(), "sess-p12-2", &[stable_a_unk_10]);
    assert_eq!(
        sync_single_grok_file(&db2, &p2, &Default::default())?.imported,
        1
    );
    let sum2 = db2.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum2.total_requests, sum2.total_output_tokens),
        (2, 210),
        "Pass-12 P1 #2: 不同稳定 prompt_id `a-distinct:unknown` 绝不得被 Phase 2E 误认作 B:M 的旧回退占位而丢弃"
    );
    write_session_file(temp.path(), "sess-p12-2", &[stable_a2_unk_200]);
    assert_eq!(
        sync_single_grok_file(&db2, &p2, &Default::default())?.imported,
        1
    );
    let sum2_eq = db2.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum2_eq.total_requests, sum2_eq.total_output_tokens),
        (3, 410)
    );

    // 1b) 字面稳定 prompt_id 为 `idx0` 时同样受账本 `has_entry_id=1` 保护，绝不被旧版十进制 `idx<N>` 桥接误吞
    let db_idx0 = Database::memory()?;
    let idx0_200 = usage_event_line(
        day_d,
        "idx0",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );
    let idless_30 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 30, 0, 1));
    let p_idx0 = write_session_file(
        temp.path(),
        "sess-p12-idx0",
        std::slice::from_ref(&idx0_200),
    );
    assert_eq!(
        sync_single_grok_file(&db_idx0, &p_idx0, &Default::default())?.imported,
        1
    );
    write_session_file(temp.path(), "sess-p12-idx0", &[idless_30]);
    assert_eq!(
        sync_single_grok_file(&db_idx0, &p_idx0, &Default::default())?.imported,
        1
    );
    let sum_idx0 = db_idx0.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum_idx0.total_requests, sum_idx0.total_output_tokens),
        (2, 230)
    );

    // 2) P2 #4：`[ID-less M=10, ID-less M=200] -> [stable A:M=201]` 歧义后，扫描 `[ID-less M=10, stable C:M=200]`（C != A）
    //    即使满足数值门槛 (2,2,1)，因争议稳定身份 A 未回归对账，不得清除告警；直至 A 回归对账后才恢复 complete！
    let db4 = Database::memory()?;
    let grok_root4 = tempfile::tempdir().expect("grok root p12-4");
    let sessions4 = grok_root4.path().join("sessions");
    let file4 = sessions4
        .join("enc")
        .join("sess-p12-4")
        .join("updates.jsonl");
    fs::create_dir_all(file4.parent().unwrap()).unwrap();
    let m10 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    let m200 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1));
    let a_m201 = usage_event_line(
        day_d,
        "a-disputed",
        &model_counters("grok-4.5-build", 100, 201, 0, 1),
    );
    let c_m200 = usage_event_line(
        day_d,
        "c-other",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );

    fs::write(&file4, format!("{m10}\n{m200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&sessions4))?.imported,
        2
    );
    lock_conn!(db4.conn).execute(
        "UPDATE session_log_sync
         SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
         WHERE file_path = ?2",
        rusqlite::params![day_d - 86_400, file4.to_string_lossy().to_string()],
    )?;
    fs::write(&file4, format!("{a_m201}\n")).unwrap();
    let r4_amb = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&sessions4))?;
    assert!(r4_amb.suspected_duplicates >= 1 && !r4_amb.errors.is_empty());

    lock_conn!(db4.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file4.to_string_lossy().to_string()],
    )?;
    fs::write(&file4, format!("{m10}\n{c_m200}\n")).unwrap();
    let r4_subst = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&sessions4))?;
    assert!(
        r4_subst.suspected_duplicates >= 1 && !r4_subst.errors.is_empty(),
        "Pass-12 P2 #4: 不同的稳定 prompt C=200 不得冒名核销争议稳定身份 A=201"
    );
    crate::services::session_usage::record_source_sync(&db4, "grokbuild", &Ok(r4_subst))?;
    let st4_subst: String = lock_conn!(db4.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(st4_subst, "scan_failed");

    // 争议身份 `a-disputed` 真正回归对账 -> 告警正式核销并恢复 complete！
    lock_conn!(db4.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file4.to_string_lossy().to_string()],
    )?;
    fs::write(&file4, format!("{m10}\n{c_m200}\n{a_m201}\n")).unwrap();
    let r4_ok = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&sessions4))?;
    assert_eq!(r4_ok.suspected_duplicates, 0);
    assert!(r4_ok.errors.is_empty());
    crate::services::session_usage::record_source_sync(&db4, "grokbuild", &Ok(r4_ok))?;
    let st4_ok: String = lock_conn!(db4.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(st4_ok, "complete");
    Ok(())
}

#[test]
fn grok_pass13_all_static_verification_regressions() -> Result<(), AppError> {
    let temp = tempdir().expect("tempdir p13");
    let day_d = fixed_past_local_noon() - 45 * 86_400;

    // 1) P1 #2 & P1 #3：无 ID unknown=200 解析为稳定 B:M=200 后：
    //    - 未剪枝时重放无 ID M=200 必须识别 rank-0 `fallback:fp:unknown -> B:M` 链接而不重复（保持 1 / 200）；
    //    - 剪枝 B:M 后重放无 ID M=200 仍保持 1 / 200，而扫描不同稳定 `A:M=10` 绝不复用已退役 unknown 别名（精确 2 / 210）！
    let db23 = Database::memory()?;
    let idless_unk_200 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":200,"cachedReadTokens":0}}}}}}}}"#
    );
    let stable_bm_200 = usage_event_line(
        day_d,
        "b-owner",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );
    let idless_m_200 =
        usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1));
    let stable_am_10 = usage_event_line(
        day_d,
        "a-distinct",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let p23 = write_session_file(temp.path(), "sess-p13-23", &[idless_unk_200]);
    assert_eq!(
        sync_single_grok_file(&db23, &p23, &Default::default())?.imported,
        1
    );
    write_session_file(temp.path(), "sess-p13-23", &[stable_bm_200]);
    let _ = sync_single_grok_file(&db23, &p23, &Default::default())?;

    // 未剪枝回退无 ID M=200（P1 #3）
    write_session_file(
        temp.path(),
        "sess-p13-23",
        std::slice::from_ref(&idless_m_200),
    );
    assert_eq!(
        sync_single_grok_file(&db23, &p23, &Default::default())?.imported,
        0
    );
    let sum_live = db23.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum_live.total_requests, sum_live.total_output_tokens),
        (1, 200),
        "Pass-13 P1 #3: rank-0 unknown->B:M 存活链接在重放无 ID M=200 时绝不得双插"
    );

    // 剪枝 B:M 后先重放无 ID M=200，再扫描不同稳定 A:M=10（P1 #2）
    assert_eq!(db23.rollup_and_prune(30)?, 1);
    write_session_file(temp.path(), "sess-p13-23", &[idless_m_200]);
    assert_eq!(
        sync_single_grok_file(&db23, &p23, &Default::default())?.imported,
        0
    );
    write_session_file(temp.path(), "sess-p13-23", &[stable_am_10]);
    assert_eq!(
        sync_single_grok_file(&db23, &p23, &Default::default())?.imported,
        1
    );
    let sum_pruned = db23.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum_pruned.total_requests, sum_pruned.total_output_tokens),
        (2, 210),
        "Pass-13 P1 #2: B:M 剪枝后不同稳定 A:M=10 绝不得复用已退役 unknown 别名而被跳过"
    );

    // 2) P1 #4：含冒号前缀 `turn:child` 与大小写变体 `Turn` 的真实模型记录绝不得误抑制独立稳定占位 `turn:unknown=10`！
    let db4 = Database::memory()?;
    let turn_child_m = usage_event_line(
        day_d,
        "turn:child",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );
    let upper_turn_m = usage_event_line(
        day_d,
        "Turn",
        &model_counters("grok-4.5-build", 100, 50, 0, 1),
    );
    let turn_unk_10 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"turn","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let p4 = write_session_file(temp.path(), "sess-p13-4", &[turn_child_m, upper_turn_m]);
    assert_eq!(
        sync_single_grok_file(&db4, &p4, &Default::default())?.imported,
        2
    );
    write_session_file(temp.path(), "sess-p13-4", &[turn_unk_10]);
    assert_eq!(
        sync_single_grok_file(&db4, &p4, &Default::default())?.imported,
        1
    );
    let sum4 = db4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum4.total_requests, sum4.total_output_tokens),
        (3, 260),
        "Pass-13 P1 #4: `turn:child` 与 `Turn` 绝不得借前缀或大小写不敏感匹配抑制 `turn:unknown`"
    );

    // 3) P2 #7：`[10, 200] -> [A:M=201]` 歧义后扫描 `[10, C:M=200, A:N=5]`（N != M）不得清除 A:M 的争议；
    //    直至 `A:M=201` 本身回归完成对账后才清除！
    let db7 = Database::memory()?;
    let grok_root7 = tempfile::tempdir().expect("grok root p13-7");
    let sessions7 = grok_root7.path().join("sessions");
    let file7 = sessions7
        .join("enc")
        .join("sess-p13-7")
        .join("updates.jsonl");
    fs::create_dir_all(file7.parent().unwrap()).unwrap();
    let m10 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    let m200 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1));
    let a_m201 = usage_event_line(
        day_d,
        "a-disputed",
        &model_counters("grok-4.5-build", 100, 201, 0, 1),
    );
    let c_m200 = usage_event_line(
        day_d,
        "c-other",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );
    let a_n5 = usage_event_line(
        day_d,
        "a-disputed",
        &model_counters("grok-other-model", 100, 5, 0, 1),
    );
    fs::write(&file7, format!("{m10}\n{m200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&sessions7))?.imported,
        2
    );
    lock_conn!(db7.conn).execute(
        "UPDATE session_log_sync
         SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
         WHERE file_path = ?2",
        rusqlite::params![day_d - 86_400, file7.to_string_lossy().to_string()],
    )?;
    fs::write(&file7, format!("{a_m201}\n")).unwrap();
    assert!(
        sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&sessions7))?
            .suspected_duplicates
            >= 1
    );

    lock_conn!(db7.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file7.to_string_lossy().to_string()],
    )?;
    fs::write(&file7, format!("{m10}\n{c_m200}\n{a_n5}\n")).unwrap();
    let r7_diff_model = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&sessions7))?;
    assert!(
        r7_diff_model.suspected_duplicates >= 1 && !r7_diff_model.errors.is_empty(),
        "Pass-13 P2 #7: 同 prompt 不同模型 A:N=5 不得核销尚未对账的争议工作项 A:M=201"
    );

    lock_conn!(db7.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file7.to_string_lossy().to_string()],
    )?;
    fs::write(&file7, format!("{m10}\n{c_m200}\n{a_m201}\n")).unwrap();
    let r7_ok = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&sessions7))?;
    assert_eq!(r7_ok.suspected_duplicates, 0);
    assert!(r7_ok.errors.is_empty());
    Ok(())
}
