use super::*;

#[test]
fn grok_pass9_all_eight_static_verification_regressions() -> Result<(), AppError> {
    let temp = tempdir().expect("tempdir");
    let day_d = fixed_past_local_noon();

    // 1) P1 #1：无 ID B=200 -> 单独补出稳定 ID `p-b` -> 再恢复 `[A=10 无 ID, B=200 稳定 p-b]` ->
    //    存活稳定 B 关联的旧回退 base 键必须被保留，A 分配新 `#1` 得 2 行 210（绝非吞掉 A 成 200）！
    let db1 = Database::memory()?;
    let p1 = write_session_file(
        temp.path(),
        "sess-p9-1",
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
        "sess-p9-1",
        &[usage_event_line(
            day_d,
            "p-b",
            &model_counters("grok-4.5-build", 100, 200, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db1, &p1, &Default::default())?.imported,
        1
    );
    write_session_file(
        temp.path(),
        "sess-p9-1",
        &[
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1)),
            usage_event_line(
                day_d,
                "p-b",
                &model_counters("grok-4.5-build", 100, 200, 0, 1),
            ),
        ],
    );
    let r1 = sync_single_grok_file(&db1, &p1, &Default::default())?;
    assert_eq!((r1.imported, r1.skipped), (1, 1));
    let (c1, s1): (i64, i64) = lock_conn!(db1.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-p9-1'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (c1, s1),
        (2, 210),
        "P1 #1: 存活稳定 B 的旧回退别名不得吞掉新无 ID A"
    );

    // 2) P1 #2：剪枝稳定 B=200 后，同文件重放两条相同 `prompt_id` 的稳定记录 -> 全部幂等跳过（总计 200 而非 400）！
    let db2 = Database::memory()?;
    let b_stable = usage_event_line(
        day_d,
        "p-dup",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );
    let p2 = write_session_file(temp.path(), "sess-p9-2", std::slice::from_ref(&b_stable));
    assert_eq!(
        sync_single_grok_file(&db2, &p2, &Default::default())?.imported,
        1
    );
    assert_eq!(db2.rollup_and_prune(30)?, 1);
    write_session_file(temp.path(), "sess-p9-2", &[b_stable.clone(), b_stable]);
    let r2 = sync_single_grok_file(&db2, &p2, &Default::default())?;
    assert_eq!((r2.imported, r2.skipped), (0, 2));
    let sum2 = db2.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum2.total_requests, sum2.total_output_tokens),
        (1, 200),
        "P1 #2: 重复出现的已归档稳定 ID 必须全部幂等跳过"
    );

    // 3) P1 #3：存活旧版 `idx0` 迁移到无 ID 回退键后，同时间戳新增带稳定 ID 的兄弟 ->
    //    已迁移旧 `idx0` 键必须作为链接别名，不得冒充独立归档行吞掉新稳定兄弟（2 行 210）！
    let db3 = Database::memory()?;
    lock_conn!(db3.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_reported, output_reported, cache_read_reported,
            total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
         ) VALUES ('grok_session:sess-p9-3:idx0:grok-4.5-build', '_grok_session', 'grokbuild',
                   'grok-4.5-build', 'grok-4.5-build', 100, 200, 0, 0, 1, 1, 1, '0.0014', 1, 50, 200,
                   ?1, 'grok_session', 'sess-p9-3')",
        [day_d],
    )?;
    let p3 = write_session_file(
        temp.path(),
        "sess-p9-3",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 100, 200, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db3, &p3, &Default::default())?.imported,
        1
    );
    write_session_file(
        temp.path(),
        "sess-p9-3",
        &[
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1)),
            usage_event_line(
                day_d,
                "p-new-sib",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            ),
        ],
    );
    let r3 = sync_single_grok_file(&db3, &p3, &Default::default())?;
    assert_eq!((r3.imported, r3.skipped), (1, 1));
    let (c3, s3): (i64, i64) = lock_conn!(db3.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-p9-3'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (c3, s3),
        (2, 210),
        "P1 #3: 已迁移旧 idx0 不得伪装成归档容量吞掉新稳定兄弟"
    );

    // 4) P1 #4：剪枝旧版 `idx0` 500/80 -> 重放 `[无 ID 500/80, 无 ID 500/30]` -> 截断为 `[无 ID 500/80]` ->
    //    精确 `prune_bound` 500/80 必须优先于单例存活修正，保留存活 500/30 得总计 110（绝非覆写为 160）！
    let db4 = Database::memory()?;
    lock_conn!(db4.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_reported, output_reported, cache_read_reported,
            total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
         ) VALUES ('grok_session:sess-p9-4:idx0:grok-4.5-build', '_grok_session', 'grokbuild',
                   'grok-4.5-build', 'grok-4.5-build', 500, 80, 0, 0, 1, 1, 1, '0.00148', 1, 50, 200,
                   ?1, 'grok_session', 'sess-p9-4')",
        [day_d],
    )?;
    assert_eq!(db4.rollup_and_prune(30)?, 1);
    let p4 = write_session_file(
        temp.path(),
        "sess-p9-4",
        &[
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 500, 80, 0, 1)),
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 500, 30, 0, 1)),
        ],
    );
    let r4_first = sync_single_grok_file(&db4, &p4, &Default::default())?;
    assert_eq!((r4_first.imported, r4_first.skipped), (1, 1));
    write_session_file(
        temp.path(),
        "sess-p9-4",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 500, 80, 0, 1),
        )],
    );
    let r4_trunc = sync_single_grok_file(&db4, &p4, &Default::default())?;
    assert_eq!((r4_trunc.imported, r4_trunc.skipped), (0, 1));
    let sum4 = db4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum4.total_requests, sum4.total_output_tokens),
        (2, 110),
        "P1 #4: 截断重放 500/80 必须绑定精确归档而非覆盖存活 500/30"
    );

    // 5) P1 #5：先导入 `[B=M:10 无 ID, A=unknown:10 稳定 prompt p]`，再导入 `[B=M:10 无 ID, A=M:10 稳定 prompt p]` ->
    //    B 的单条存活 M:10 不得否决稳定 prompt p 的 `p:unknown -> p:M` 升级，最终严格为 2 行 20（绝非 3 行 30）！
    let db5 = Database::memory()?;
    let a_unk_p = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"p-upg","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let p5 = write_session_file(
        temp.path(),
        "sess-p9-5",
        &[
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1)),
            a_unk_p,
        ],
    );
    assert_eq!(
        sync_single_grok_file(&db5, &p5, &Default::default())?.imported,
        2
    );
    write_session_file(
        temp.path(),
        "sess-p9-5",
        &[
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1)),
            usage_event_line(
                day_d,
                "p-upg",
                &model_counters("grok-4.5-build", 100, 10, 0, 1),
            ),
        ],
    );
    let _ = sync_single_grok_file(&db5, &p5, &Default::default())?;
    let (c5, s5, unk5): (i64, i64, i64) = lock_conn!(db5.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens), SUM(CASE WHEN model = 'unknown' THEN 1 ELSE 0 END)
         FROM proxy_request_logs WHERE session_id = 'sess-p9-5'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(
        (c5, s5, unk5),
        (2, 20, 0),
        "P1 #5: 精确 prompt p:unknown 必须升级淘汰，不得留下 3 行 30"
    );

    // 6) P1 #6：先单独导入无 ID `B=M:200` -> 再恢复 `[A=unknown:10 无 ID, B=M:200 无 ID]` ->
    //    B 占用既有真实模型 base 行后，绝不得借该已认领行静默丢弃新前置 `A=unknown:10`（2 行 210 而非 200）！
    let db6 = Database::memory()?;
    let p6 = write_session_file(
        temp.path(),
        "sess-p9-6",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 100, 200, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db6, &p6, &Default::default())?.imported,
        1
    );
    let a_unk_idless = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    write_session_file(
        temp.path(),
        "sess-p9-6",
        &[
            a_unk_idless,
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1)),
        ],
    );
    let r6 = sync_single_grok_file(&db6, &p6, &Default::default())?;
    assert_eq!((r6.imported, r6.skipped), (1, 1));
    let (c6, s6): (i64, i64) = lock_conn!(db6.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-p9-6'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (c6, s6),
        (2, 210),
        "P1 #6: 兄弟 B 已认领的位置型真实模型键不得压制新 unknown A"
    );

    // 7) P1 #7：导入两条无 ID unknown 双胞胎 `[unknown:10, unknown:10]` -> **先剪枝** -> 再同时解析为 `[M:10, M:10]` ->
    //    组级归档 unknown 核对必须 1 对 1 吸收两条（0 新插入，总额 20 而非 40），且之后新增第 3 条 `M:50` 仍正常入账（70）！
    let db7 = Database::memory()?;
    let twin_u = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let p7 = write_session_file(temp.path(), "sess-p9-7", &[twin_u.clone(), twin_u]);
    assert_eq!(
        sync_single_grok_file(&db7, &p7, &Default::default())?.imported,
        2
    );
    assert_eq!(db7.rollup_and_prune(30)?, 2);
    let twin_m = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    write_session_file(temp.path(), "sess-p9-7", &[twin_m.clone(), twin_m.clone()]);
    let r7 = sync_single_grok_file(&db7, &p7, &Default::default())?;
    assert_eq!((r7.imported, r7.skipped), (0, 2));
    let sum7 = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum7.total_requests, sum7.total_output_tokens),
        (2, 20),
        "P1 #7: 已归档双胞胎 unknown 同时解析为 M 不得双插变成 40"
    );
    // 继续新增第 3 条 M:50 -> 退役的旧 unknown 账本键不得再吞掉第 3 条，总额应升为 3 条 70！
    write_session_file(
        temp.path(),
        "sess-p9-7",
        &[
            twin_m.clone(),
            twin_m,
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 50, 0, 1)),
        ],
    );
    let r7_third = sync_single_grok_file(&db7, &p7, &Default::default())?;
    assert_eq!((r7_third.imported, r7_third.skipped), (1, 2));
    let sum7_after = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum7_after.total_requests, sum7_after.total_output_tokens),
        (3, 70)
    );

    // 8) P2 #8：纯账本时代文件 X（无升级前边界）触发碰撞歧义后被删除，健康文件 Y 导入 ->
    //    `sync_grokbuild_usage_from_roots` 必须持续暴露 X 的 `-1` 碰撞歧义告警，来源保持 `scan_failed`！
    let db8 = Database::memory()?;
    let grok_root = tempfile::tempdir().expect("grok root p9");
    let sessions_dir = grok_root.path().join("sessions");
    let file_x = sessions_dir
        .join("enc")
        .join("sess-p9-8-x")
        .join("updates.jsonl");
    let file_y = sessions_dir
        .join("enc")
        .join("sess-p9-8-y")
        .join("updates.jsonl");
    fs::create_dir_all(file_x.parent().unwrap()).unwrap();
    fs::create_dir_all(file_y.parent().unwrap()).unwrap();
    let u10 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let u200 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":200,"cachedReadTokens":0}}}}}}}}"#
    );
    fs::write(&file_x, format!("{u10}\n{u200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&sessions_dir))?.imported,
        2
    );
    lock_conn!(db8.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file_x.to_string_lossy().to_string()],
    )?;
    fs::write(
        &file_x,
        format!(
            "{}\n",
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 201, 0, 1))
        ),
    )
    .unwrap();
    let r8_amb = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&sessions_dir))?;
    assert!(r8_amb.suspected_duplicates >= 1 && !r8_amb.errors.is_empty());

    fs::remove_file(&file_x).unwrap();
    fs::write(
        &file_y,
        format!(
            "{}\n",
            usage_event_line(
                day_d + 86_400,
                "p-y-ok",
                &model_counters("grok-4.5-build", 50, 5, 0, 1)
            )
        ),
    )
    .unwrap();
    let r8_after_del = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&sessions_dir))?;
    assert_eq!(r8_after_del.imported, 1);
    assert!(
        r8_after_del.suspected_duplicates >= 1 && !r8_after_del.errors.is_empty(),
        "P2 #8: 纯账本时代歧义文件消失后仍须持续上报，不得洗白为 complete"
    );
    crate::services::session_usage::record_source_sync(&db8, "grokbuild", &Ok(r8_after_del))?;
    let status8: String = lock_conn!(db8.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(status8, "scan_failed");
    Ok(())
}

#[test]
fn grok_pass10_all_static_verification_regressions() -> Result<(), AppError> {
    let temp = tempdir().expect("tempdir");
    let day_d = fixed_past_local_noon();

    // 1) P1 #2a & #2b：
    //    (a) 无 ID B=200 -> 晋升至存活稳定 `p-b` -> 回滚仅含无 ID B=200（稳定 ID 消失）-> 1 行 200（绝非 2 行 400）！
    //    (b) `[A=unknown:10 无 ID, B=M:200 无 ID]` -> `[A=M:10 无 ID, B=M:200 无 ID]` -> 逆向重放 `[A=unknown:10, B=M:200]` -> 2 行 210（绝非 3 行 220）！
    let db2a = Database::memory()?;
    let p2a = write_session_file(
        temp.path(),
        "sess-p10-2a",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 100, 200, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db2a, &p2a, &Default::default())?.imported,
        1
    );
    write_session_file(
        temp.path(),
        "sess-p10-2a",
        &[usage_event_line(
            day_d,
            "p-b",
            &model_counters("grok-4.5-build", 100, 200, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db2a, &p2a, &Default::default())?.imported,
        1
    );
    write_session_file(
        temp.path(),
        "sess-p10-2a",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 100, 200, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db2a, &p2a, &Default::default())?.imported,
        0
    );
    let (c2a, s2a): (i64, i64) = lock_conn!(db2a.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-p10-2a'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!((c2a, s2a), (1, 200));

    let db2b = Database::memory()?;
    let u10 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let m200 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1));
    let m10 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    let p2b = write_session_file(temp.path(), "sess-p10-2b", &[u10.clone(), m200.clone()]);
    assert_eq!(
        sync_single_grok_file(&db2b, &p2b, &Default::default())?.imported,
        2
    );
    write_session_file(temp.path(), "sess-p10-2b", &[m10, m200.clone()]);
    let _ = sync_single_grok_file(&db2b, &p2b, &Default::default())?;
    write_session_file(temp.path(), "sess-p10-2b", &[u10.clone(), m200]);
    assert_eq!(
        sync_single_grok_file(&db2b, &p2b, &Default::default())?.imported,
        0
    );
    let (c2b, s2b): (i64, i64) = lock_conn!(db2b.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-p10-2b'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!((c2b, s2b), (2, 210));

    // 2) P1 #4：稳定 `p:unknown`=10 剪枝后，单独导入同时间戳无关无 ID `B=M:200`（存活），再恢复仅含 `p:M`=10 ->
    //    精确已归档 `p:unknown` 必须在单例存活修正之前认领，绝不劫持覆写存活 `B=M:200`（总计保持 210 而非 20）！
    let db4 = Database::memory()?;
    let p_unk_10 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"p-arch-own","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let p4 = write_session_file(temp.path(), "sess-p10-4", &[p_unk_10]);
    assert_eq!(
        sync_single_grok_file(&db4, &p4, &Default::default())?.imported,
        1
    );
    assert_eq!(db4.rollup_and_prune(30)?, 1);
    write_session_file(
        temp.path(),
        "sess-p10-4",
        &[usage_event_line(
            day_d,
            "",
            &model_counters("grok-4.5-build", 100, 200, 0, 1),
        )],
    );
    assert_eq!(
        sync_single_grok_file(&db4, &p4, &Default::default())?.imported,
        1
    );
    write_session_file(
        temp.path(),
        "sess-p10-4",
        &[usage_event_line(
            day_d,
            "p-arch-own",
            &model_counters("grok-4.5-build", 100, 10, 0, 1),
        )],
    );
    let r4 = sync_single_grok_file(&db4, &p4, &Default::default())?;
    assert_eq!((r4.imported, r4.skipped), (0, 1));
    let sum4 = db4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum4.total_requests, sum4.total_output_tokens),
        (2, 210),
        "P1 #4: 已归档 p:unknown 恢复为 p:M 时不得覆盖无关存活无 ID B=200"
    );

    // 3) P1 #5：空库首扫同一 `prompt_id` 先出现 `unknown 100/10` 后出现 `M 100/10` -> 仅落库 1 行 10（绝非 2 行 20）！
    let db5 = Database::memory()?;
    let p_first_unk = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"p-same-snap","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let p_second_m = usage_event_line(
        day_d,
        "p-same-snap",
        &model_counters("grok-4.5-build", 100, 10, 0, 1),
    );
    let p5 = write_session_file(temp.path(), "sess-p10-5", &[p_first_unk, p_second_m]);
    let r5 = sync_single_grok_file(&db5, &p5, &Default::default())?;
    assert_eq!((r5.imported, r5.skipped), (1, 1));
    let (c5, s5): (i64, i64) = lock_conn!(db5.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-p10-5'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!((c5, s5), (1, 10));

    // 4) P1 #6 & #7：两条等计数旧版存活 `idx0:M`, `idx1:M` (100/10)：
    //    (#6) 存活态重放两条无 ID `100/10` -> 1 对 1 迁移得 2 行 20（绝非 4 行 40）；
    //    (#7) 剪枝两条 `idx` 得 `:rank0`/`:rank1` -> 先单条重放重绑 `:rank0` 为 `prune_bound` -> 再恢复两条 -> `:rank1` 仍可达，保持 2 行 20（绝非 3 行 30）！
    let db6 = Database::memory()?;
    for idx_n in [0, 1] {
        lock_conn!(db6.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
             ) VALUES (?1, '_grok_session', 'grokbuild', 'grok-4.5-build', 'grok-4.5-build',
                       100, 10, 0, 0, 1, 1, 1, '0.00026', 1, 50, 200, ?2, 'grok_session', 'sess-p10-6')",
            rusqlite::params![format!("grok_session:sess-p10-6:idx{idx_n}:grok-4.5-build"), day_d],
        )?;
    }
    let idless_10 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    let p6 = write_session_file(
        temp.path(),
        "sess-p10-6",
        &[idless_10.clone(), idless_10.clone()],
    );
    let _ = sync_single_grok_file(&db6, &p6, &Default::default())?;
    let (c6, s6): (i64, i64) = lock_conn!(db6.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'sess-p10-6'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (c6, s6),
        (2, 20),
        "P1 #6: 等计数存活 idx0/idx1 必须 1 对 1 迁移"
    );

    let db7 = Database::memory()?;
    for idx_n in [0, 1] {
        lock_conn!(db7.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
             ) VALUES (?1, '_grok_session', 'grokbuild', 'grok-4.5-build', 'grok-4.5-build',
                       100, 10, 0, 0, 1, 1, 1, '0.00026', 1, 50, 200, ?2, 'grok_session', 'sess-p10-7')",
            rusqlite::params![format!("grok_session:sess-p10-7:idx{idx_n}:grok-4.5-build"), day_d],
        )?;
    }
    assert_eq!(db7.rollup_and_prune(30)?, 2);
    let p7 = write_session_file(temp.path(), "sess-p10-7", std::slice::from_ref(&idless_10));
    assert_eq!(
        sync_single_grok_file(&db7, &p7, &Default::default())?.imported,
        0
    );
    write_session_file(temp.path(), "sess-p10-7", &[idless_10.clone(), idless_10]);
    assert_eq!(
        sync_single_grok_file(&db7, &p7, &Default::default())?.imported,
        0
    );
    let sum7 = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum7.total_requests, sum7.total_output_tokens),
        (2, 20),
        "P1 #7: rank0 重绑为 prune_bound 后 rank1 必须保持可达"
    );

    // 5) P2 #8（干净正向冻结边界下触发碰撞歧义后删文件）+ P2 #9（原地替换为无关新轮次不清除未对账碰撞组）：
    let db89 = Database::memory()?;
    let grok_root = tempfile::tempdir().expect("grok root p10");
    let sessions_dir = grok_root.path().join("sessions");
    let file_x = sessions_dir
        .join("enc")
        .join("sess-p10-89-x")
        .join("updates.jsonl");
    let file_y = sessions_dir
        .join("enc")
        .join("sess-p10-89-y")
        .join("updates.jsonl");
    fs::create_dir_all(file_x.parent().unwrap()).unwrap();
    fs::create_dir_all(file_y.parent().unwrap()).unwrap();
    let u200 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":200,"cachedReadTokens":0}}}}}}}}"#
    );
    fs::write(&file_x, format!("{u10}\n{u200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db89, std::slice::from_ref(&sessions_dir))?.imported,
        2
    );
    // 预设干净正向冻结升级前边界（last_byte_offset=1, last_tail_fingerprint > 0）
    lock_conn!(db89.conn).execute(
        "UPDATE session_log_sync
         SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
         WHERE file_path = ?2",
        rusqlite::params![day_d - 86_400, file_x.to_string_lossy().to_string()],
    )?;
    fs::write(
        &file_x,
        format!(
            "{}\n",
            usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 201, 0, 1))
        ),
    )
    .unwrap();
    let r_amb = sync_grokbuild_usage_from_roots(&db89, std::slice::from_ref(&sessions_dir))?;
    assert!(r_amb.suspected_duplicates >= 1 && !r_amb.errors.is_empty());

    // P2 #9：原地替换为仅含晚一天无关新轮次（原争议碰撞组整个缺席）-> 必须继续暴露待核验歧义！
    lock_conn!(db89.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file_x.to_string_lossy().to_string()],
    )?;
    fs::write(
        &file_x,
        format!(
            "{}\n",
            usage_event_line(
                day_d + 86_400,
                "p-later-ok",
                &model_counters("grok-4.5-build", 40, 20, 0, 1)
            )
        ),
    )
    .unwrap();
    let r_rep = sync_grokbuild_usage_from_roots(&db89, std::slice::from_ref(&sessions_dir))?;
    assert_eq!(r_rep.imported, 1);
    assert!(
        r_rep.suspected_duplicates >= 1 && !r_rep.errors.is_empty(),
        "P2 #9: 原争议碰撞组缺席时不得自动清除待核验告警"
    );

    // P2 #8：删除拥有正向升级前边界的 file_x，导入健康 file_y -> 仍保持 scan_failed！
    fs::remove_file(&file_x).unwrap();
    fs::write(
        &file_y,
        format!(
            "{}\n",
            usage_event_line(
                day_d + 86_400,
                "p-y-ok",
                &model_counters("grok-4.5-build", 50, 5, 0, 1)
            )
        ),
    )
    .unwrap();
    let r_del = sync_grokbuild_usage_from_roots(&db89, std::slice::from_ref(&sessions_dir))?;
    assert_eq!(r_del.imported, 1);
    assert!(
        r_del.suspected_duplicates >= 1 && !r_del.errors.is_empty(),
        "P2 #8: 正向冻结边界文件删除后仍须保留未消解碰撞歧义告警"
    );
    crate::services::session_usage::record_source_sync(&db89, "grokbuild", &Ok(r_del))?;
    let st89: String = lock_conn!(db89.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(st89, "scan_failed");
    Ok(())
}
