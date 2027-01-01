use super::*;

#[test]
fn grok_pass14_all_static_verification_regressions() -> Result<(), AppError> {
    let day_d: i64 = 1_750_000_000;
    let root = tempfile::tempdir().expect("grok root p14");
    let make_session_file = |tag: &str| -> (PathBuf, PathBuf) {
        let sessions_root = root.path().join(tag).join("sessions");
        let sdir = sessions_root.join("proj").join(format!("sid-{tag}"));
        fs::create_dir_all(&sdir).unwrap();
        (sessions_root, sdir.join("updates.jsonl"))
    };
    let force_rescan = |db: &Database, file: &Path| -> Result<(), AppError> {
        lock_conn!(db.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [file.to_string_lossy().to_string()],
        )?;
        Ok(())
    };

    // 1) P1 #3：旧版 `idx0:M` 剪枝 -> 无 ID 重放绑定 `prune_bound` -> 新稳定 ID 晋升 -> 恢复原始无 ID 文件，保持 1 / 80！
    let (s3, f3) = make_session_file("p14-3");
    let db3 = Database::memory()?;
    lock_conn!(db3.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
        ) VALUES (
            'grok_session:sid-p14-3:idx0:grok-4.5-build', '_grok_session', 'grokbuild', 'grok-4.5-build', 'grok-4.5-build',
            500, 80, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'grok_session', 'sid-p14-3'
        )",
        [day_d],
    )?;
    assert_eq!(db3.rollup_and_prune(30)?, 1);
    let idless3 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 500, 80, 0, 1));
    let stable3 = usage_event_line(
        day_d,
        "prompt-b3",
        &model_counters("grok-4.5-build", 500, 80, 0, 1),
    );
    fs::write(&f3, format!("{idless3}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?.imported,
        0
    );
    force_rescan(&db3, &f3)?;
    fs::write(&f3, format!("{stable3}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?.imported,
        0
    );
    force_rescan(&db3, &f3)?;
    fs::write(&f3, format!("{idless3}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?.imported,
        0
    );
    let sum3 = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!((sum3.total_requests, sum3.total_output_tokens), (1, 80));

    // 2) P1 #5：多成员归档关联所有者组级对账：`[U=10, U=200]` -> `[A:M=10, B:M=200]` -> 剪枝 -> `[ID-less M=10, ID-less M=200]` 保持 2 / 210；
    //    以及单归档所有者 `B:M=200` 与新稳定兄弟 `A:M=10` 同时出现时保持 2 / 210！
    let (s5, f5) = make_session_file("p14-5");
    let db5 = Database::memory()?;
    let u10 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0}}}}}}}}"#
    );
    let u200 = format!(
        r#"{{"timestamp":{day_d},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"","stop_reason":"end_turn","usage":{{"inputTokens":100,"outputTokens":200,"cachedReadTokens":0}}}}}}}}"#
    );
    let a_m10 = usage_event_line(day_d, "A", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    let b_m200 = usage_event_line(
        day_d,
        "B",
        &model_counters("grok-4.5-build", 100, 200, 0, 1),
    );
    let idless_m10 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1));
    let idless_m200 =
        usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 200, 0, 1));
    fs::write(&f5, format!("{u10}\n{u200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?.imported,
        2
    );
    force_rescan(&db5, &f5)?;
    fs::write(&f5, format!("{a_m10}\n{b_m200}\n")).unwrap();
    let _ = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
    assert_eq!(db5.rollup_and_prune(30)?, 2);
    force_rescan(&db5, &f5)?;
    fs::write(&f5, format!("{idless_m10}\n{idless_m200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?.imported,
        0
    );
    let sum5 = db5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!((sum5.total_requests, sum5.total_output_tokens), (2, 210));

    let (s5b, f5b) = make_session_file("p14-5b");
    let db5b = Database::memory()?;
    fs::write(&f5b, format!("{u200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db5b, std::slice::from_ref(&s5b))?.imported,
        1
    );
    force_rescan(&db5b, &f5b)?;
    fs::write(&f5b, format!("{b_m200}\n")).unwrap();
    let _ = sync_grokbuild_usage_from_roots(&db5b, std::slice::from_ref(&s5b))?;
    assert_eq!(db5b.rollup_and_prune(30)?, 1);
    force_rescan(&db5b, &f5b)?;
    fs::write(&f5b, format!("{a_m10}\n{idless_m200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db5b, std::slice::from_ref(&s5b))?.imported,
        1
    );
    let sum5b = db5b.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!((sum5b.total_requests, sum5b.total_output_tokens), (2, 210));

    // 3) P1 #6：单条无 ID `U=(100,200)` 拆分为稳定 `B` 的双模型 `{M:(60,120), N:(40,80)}`，
    //    无论在存活还是剪枝后回滚为无 ID `{M:(60,120), N:(40,80)}`，两个模型均不得重复入库（2 / 200）！
    let two_model_usage = format!(
        "{},{}",
        model_counters("model-m", 60, 120, 0, 1),
        model_counters("model-n", 40, 80, 0, 1)
    );
    let split_stable_b = usage_event_line(day_d, "B-split", &two_model_usage);
    let split_idless = usage_event_line(day_d, "", &two_model_usage);
    let parsed_split = parse_grok_usage_events(&split_stable_b);
    assert_eq!(parsed_split.len(), 1);
    assert_eq!(parsed_split[0].prompt_id, "B-split");
    assert_eq!(parsed_split[0].per_model.len(), 2);
    assert!(parsed_split[0]
        .per_model
        .iter()
        .all(|(_, c)| c.cache_read_reported));
    for prune_between in [false, true] {
        let (s6, f6) = make_session_file(&format!("p14-6-{prune_between}"));
        let db6 = Database::memory()?;
        fs::write(&f6, format!("{u200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?.imported,
            1
        );
        force_rescan(&db6, &f6)?;
        fs::write(&f6, format!("{split_stable_b}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
        if prune_between {
            assert_eq!(db6.rollup_and_prune(30)?, 2);
        }
        force_rescan(&db6, &f6)?;
        fs::write(&f6, format!("{split_idless}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
        let sum6 = db6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum6.total_requests, sum6.total_output_tokens), (2, 200));
    }

    // 4) P1 #7：无 ID `M=200` -> 无 ID `U=200`（被抑制）->（含/不含剪枝）-> `[ID-less M=200, stable A:M=10]`，
    //    被抑制的 `U` 绝不得铸造虚假无主归档槽位吞掉 `A:M=10`，必须为 2 / 210！
    for prune_between in [false, true] {
        let (s7, f7) = make_session_file(&format!("p14-7-{prune_between}"));
        let db7 = Database::memory()?;
        fs::write(&f7, format!("{idless_m200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?.imported,
            1
        );
        force_rescan(&db7, &f7)?;
        fs::write(&f7, format!("{u200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?.imported,
            0
        );
        if prune_between {
            assert_eq!(db7.rollup_and_prune(30)?, 1);
        }
        force_rescan(&db7, &f7)?;
        fs::write(&f7, format!("{idless_m200}\n{a_m10}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?.imported,
            1
        );
        let sum7 = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum7.total_requests, sum7.total_output_tokens), (2, 210));
    }

    // 5) P1 #8：剪枝 1 条旧 `idx0:M=10` 后恢复同秒不同亚秒 `.100Z` 与 `.900Z` 的两条无 ID `M=10`，
    //    剪枝入库组 H -> H 单独重放 -> 恢复两条，H 必须优先使用自身归档而不抢走 L 的旧别名，保持 2 / 20！
    let (s8, f8) = make_session_file("p14-8");
    let db8 = Database::memory()?;
    lock_conn!(db8.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
        ) VALUES (
            'grok_session:sid-p14-8:idx0:grok-4.5-build', '_grok_session', 'grokbuild', 'grok-4.5-build', 'grok-4.5-build',
            100, 10, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'grok_session', 'sid-p14-8'
        )",
        [day_d],
    )?;
    assert_eq!(db8.rollup_and_prune(30)?, 1);
    let ts_100 = day_d * 1000 + 100;
    let ts_900 = day_d * 1000 + 900;
    let ev_100 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1))
        .replacen(
            &format!("\"timestamp\":{day_d}"),
            &format!("\"timestamp\":{ts_100}"),
            1,
        );
    let ev_900 = usage_event_line(day_d, "", &model_counters("grok-4.5-build", 100, 10, 0, 1))
        .replacen(
            &format!("\"timestamp\":{day_d}"),
            &format!("\"timestamp\":{ts_900}"),
            1,
        );
    fs::write(&f8, format!("{ev_100}\n{ev_900}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?.imported,
        1
    );
    let imported_req8: String = lock_conn!(db8.conn).query_row(
        "SELECT request_id FROM proxy_request_logs WHERE data_source = 'grok_session'",
        [],
        |r| r.get(0),
    )?;
    let parsed_100 = &parse_grok_usage_events(&ev_100)[0];
    let parsed_900 = &parse_grok_usage_events(&ev_900)[0];
    let fp_100 = grok_event_fallback_fingerprint("sid-p14-8", parsed_100);
    let fp_900 = grok_event_fallback_fingerprint("sid-p14-8", parsed_900);
    assert_ne!(fp_100, fp_900, "亚秒级不同时间戳必须生成不同回退指纹");
    let h_line = if imported_req8.contains(&fp_100) {
        &ev_100
    } else {
        &ev_900
    };
    assert_eq!(db8.rollup_and_prune(30)?, 1);
    force_rescan(&db8, &f8)?;
    fs::write(&f8, format!("{h_line}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?.imported,
        0
    );
    force_rescan(&db8, &f8)?;
    fs::write(&f8, format!("{ev_100}\n{ev_900}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?.imported,
        0
    );
    let sum8 = db8.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!((sum8.total_requests, sum8.total_output_tokens), (2, 20));

    // 6) P1 #12：字面 `prompt_id == "legacy"` 及 `"turn_legacy"` 经 `U=200 -> <prompt>:M=200 -> prune` 后，
    //    原所有者重放幂等跳过，而新稳定 `A:M=10` 绝不得借已退役 `:unknown` 别名被误跳过（2 / 210）！
    for literal_pid in ["legacy", "turn_legacy"] {
        let (s12, f12) = make_session_file(&format!("p14-12-{literal_pid}"));
        let db12 = Database::memory()?;
        let legacy_m200 = usage_event_line(
            day_d,
            literal_pid,
            &model_counters("grok-4.5-build", 100, 200, 0, 1),
        );
        fs::write(&f12, format!("{u200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?.imported,
            1
        );
        force_rescan(&db12, &f12)?;
        fs::write(&f12, format!("{legacy_m200}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?;
        assert_eq!(db12.rollup_and_prune(30)?, 1);
        force_rescan(&db12, &f12)?;
        fs::write(&f12, format!("{legacy_m200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?.imported,
            0
        );
        force_rescan(&db12, &f12)?;
        fs::write(&f12, format!("{a_m10}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?.imported,
            1
        );
        let sum12 = db12.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum12.total_requests, sum12.total_output_tokens), (2, 210));
    }

    // 7) P1 #13：完整模型名比较而非后缀匹配：`[stable X:Q=5, ID-less vendor:M=200]` 剪枝后恢复
    //    `[stable X:Q=5, ID-less {M=10, vendor:M=200}]`，M 不得窃取 `#1:vendor:M` 归档，必须为 3 / 215！
    let (s13, f13) = make_session_file("p14-13");
    let db13 = Database::memory()?;
    let x_q5 = usage_event_line(day_d, "X", &model_counters("model-Q", 100, 5, 0, 1));
    let idless_vendor_m200 =
        usage_event_line(day_d, "", &model_counters("vendor:M", 100, 200, 0, 1));
    let idless_both_m_and_vendor = usage_event_line(
        day_d,
        "",
        &format!(
            "{},{}",
            model_counters("M", 100, 10, 0, 1),
            model_counters("vendor:M", 100, 200, 0, 1)
        ),
    );
    let parsed_both13 = parse_grok_usage_events(&idless_both_m_and_vendor);
    assert_eq!(parsed_both13.len(), 1);
    assert_eq!(parsed_both13[0].per_model.len(), 2);
    fs::write(&f13, format!("{x_q5}\n{idless_vendor_m200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?.imported,
        2
    );
    assert_eq!(db13.rollup_and_prune(30)?, 2);
    force_rescan(&db13, &f13)?;
    fs::write(&f13, format!("{x_q5}\n{idless_both_m_and_vendor}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?.imported,
        1
    );
    let sum13 = db13.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!((sum13.total_requests, sum13.total_output_tokens), (3, 215));

    // 8) Pass-15 P1 #4：普通归档键占用预留 `[10] -> prune -> [200, 10] -> prune -> [200, 10]`
    let (s15_4, f15_4) = make_session_file("p15-4");
    let db15_4 = Database::memory()?;
    fs::write(&f15_4, format!("{idless_m10}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db15_4, std::slice::from_ref(&s15_4))?.imported,
        1
    );
    assert_eq!(db15_4.rollup_and_prune(30)?, 1);
    force_rescan(&db15_4, &f15_4)?;
    fs::write(&f15_4, format!("{idless_m200}\n{idless_m10}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db15_4, std::slice::from_ref(&s15_4))?.imported,
        1
    );
    assert_eq!(db15_4.rollup_and_prune(30)?, 1);
    let grok_dedup_cnt: i64 = lock_conn!(db15_4.conn).query_row(
        "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = 'grok_session'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        grok_dedup_cnt, 2,
        "Pass-15 P1 #4: 二次剪枝后必须存在 2 个独立账本键"
    );
    force_rescan(&db15_4, &f15_4)?;
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db15_4, std::slice::from_ref(&s15_4))?.imported,
        0
    );
    force_rescan(&db15_4, &f15_4)?;
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db15_4, std::slice::from_ref(&s15_4))?.imported,
        0
    );
    let sum15_4 = db15_4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum15_4.total_requests, sum15_4.total_output_tokens),
        (2, 210)
    );

    // 9) Pass-15 P1 #5：`prune_bound` 必须精确匹配完整模型头（含大小写敏感）：
    //    `idx0:vendor:M=200` 剪枝绑定后，同时间戳扫描 `stable A:vendor=10` 与 `stable B:VENDOR:M=15` 绝不得误命中 `vendor:M`！
    let (s15_5, f15_5) = make_session_file("p15-5");
    let db15_5 = Database::memory()?;
    lock_conn!(db15_5.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
        ) VALUES (
            'grok_session:sid-p15-5:idx0:vendor:M', '_grok_session', 'grokbuild', 'vendor:M', 'vendor:M',
            100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'grok_session', 'sid-p15-5'
        )",
        [day_d],
    )?;
    assert_eq!(db15_5.rollup_and_prune(30)?, 1);
    fs::write(&f15_5, format!("{idless_vendor_m200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db15_5, std::slice::from_ref(&s15_5))?.imported,
        0
    );
    force_rescan(&db15_5, &f15_5)?;
    let a_vendor_10 = usage_event_line(day_d, "A-v", &model_counters("vendor", 100, 10, 0, 1));
    fs::write(&f15_5, format!("{a_vendor_10}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db15_5, std::slice::from_ref(&s15_5))?.imported,
        1
    );
    force_rescan(&db15_5, &f15_5)?;
    let b_upper_15 = usage_event_line(day_d, "B-up", &model_counters("VENDOR:M", 100, 15, 0, 1));
    fs::write(&f15_5, format!("{b_upper_15}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db15_5, std::slice::from_ref(&s15_5))?.imported,
        1
    );
    let sum15_5 = db15_5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum15_5.total_requests, sum15_5.total_output_tokens),
        (3, 225)
    );

    // 10) Pass-15 P1 #6：字面 `prompt_id == "fallback"` 及 `"turn:fallback:child"`（存活与剪枝后回滚无 ID `M=200` 均须保持 1 / 200）！
    for (pid_tag, literal_pid) in [("fb", "fallback"), ("nested", "turn:fallback:child")] {
        for prune_owner in [false, true] {
            let (s15_6, f15_6) = make_session_file(&format!("p15-6-{pid_tag}-{prune_owner}"));
            let db15_6 = Database::memory()?;
            let stable_fb_200 = usage_event_line(
                day_d,
                literal_pid,
                &model_counters("grok-4.5-build", 100, 200, 0, 1),
            );
            fs::write(&f15_6, format!("{u200}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db15_6, std::slice::from_ref(&s15_6))?.imported,
                1
            );
            force_rescan(&db15_6, &f15_6)?;
            fs::write(&f15_6, format!("{stable_fb_200}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db15_6, std::slice::from_ref(&s15_6))?;
            if prune_owner {
                assert_eq!(db15_6.rollup_and_prune(30)?, 1);
            }
            force_rescan(&db15_6, &f15_6)?;
            fs::write(&f15_6, format!("{idless_m200}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db15_6, std::slice::from_ref(&s15_6))?.imported,
                0
            );
            let sum15_6 = db15_6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum15_6.total_requests, sum15_6.total_output_tokens),
                (1, 200)
            );
        }
    }

    Ok(())
}
