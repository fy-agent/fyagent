{
    // 18) Pass-19 P1 #2：无 ID `N:(40,10)` 晋升至稳定 `p:N`（分别测试晋升后存活与晋升后剪枝）后，
    //     丢弃 `prompt_id` 回放单条多模型拆分 `{N:(40,10), M:(60,200)}` 必须复用唯一回退轮次挂载 M（2 / 210, 0 告警），
    //     且后续聚合回滚 `[U:(100,210)]` (2/210) 与独立兄弟 `[N:(40,10), U:(60,200)]` (3/410) 全部精确无告警！
    {
        let n_40_10 = grok_turn_line(ts_iso, None, single_model_usage("N", 40, 10));
        let p_n_40_10 = grok_turn_line(ts_iso, Some("p"), single_model_usage("N", 40, 10));
        let split_nm = grok_turn_line(ts_iso, None, two_model_usage("N", 40, 10, "M", 60, 200));
        let u_100_210 = grok_turn_line(ts_iso, None, top_unk(100, 210));
        let u_60_200 = grok_turn_line(ts_iso, None, top_unk(60, 200));

        for prune_promoted in [false, true] {
            for mode in ["agg", "indep"] {
                let tag19_2 = format!("p19-2-{prune_promoted}-{mode}");
                let (s_pr, f_pr) = make_session_file(&tag19_2);
                let db_pr = Database::memory()?;
                fs::write(&f_pr, format!("{n_40_10}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db_pr, std::slice::from_ref(&s_pr))?
                        .imported,
                    1
                );
                force_rescan(&db_pr, &f_pr)?;
                fs::write(&f_pr, format!("{p_n_40_10}\n")).unwrap();
                let r_prom =
                    sync_grokbuild_usage_from_roots(&db_pr, std::slice::from_ref(&s_pr))?;
                assert_eq!(r_prom.errors.len(), 0);
                if prune_promoted {
                    assert_eq!(db_pr.rollup_and_prune(30)?, 1);
                }

                force_rescan(&db_pr, &f_pr)?;
                fs::write(&f_pr, format!("{split_nm}\n")).unwrap();
                let r_split =
                    sync_grokbuild_usage_from_roots(&db_pr, std::slice::from_ref(&s_pr))?;
                assert_eq!(
                    (r_split.imported, r_split.errors.len()),
                    (1, 0),
                    "Pass-19 P1 #2 ({tag19_2}): 晋升所有者背后的唯一回退轮次必须允许挂载新兄弟 M"
                );
                let sum_split =
                    db_pr.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum_split.total_requests, sum_split.total_output_tokens),
                    (2, 210)
                );

                force_rescan(&db_pr, &f_pr)?;
                if mode == "agg" {
                    fs::write(&f_pr, format!("{u_100_210}\n")).unwrap();
                    let r_agg =
                        sync_grokbuild_usage_from_roots(&db_pr, std::slice::from_ref(&s_pr))?;
                    assert_eq!((r_agg.imported, r_agg.errors.len()), (0, 0));
                    let sum_agg =
                        db_pr.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                    assert_eq!(
                        (sum_agg.total_requests, sum_agg.total_output_tokens),
                        (2, 210)
                    );
                } else {
                    fs::write(&f_pr, format!("{n_40_10}\n{u_60_200}\n")).unwrap();
                    let r_ind =
                        sync_grokbuild_usage_from_roots(&db_pr, std::slice::from_ref(&s_pr))?;
                    assert_eq!((r_ind.imported, r_ind.errors.len()), (1, 0));
                    let sum_ind =
                        db_pr.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                    assert_eq!(
                        (sum_ind.total_requests, sum_ind.total_output_tokens),
                        (3, 410)
                    );
                }
            }
        }
    }

    // 19) Pass-19 P1 #3：跨存储类别（live + `prune_bound` 双胞胎、普通归档 + `prune_bound` 双胞胎）的同计数候选轮次唯一性检查，
    //     以及移除其中一个候选后的唯一性正控（正常挂载 M，0 告警）！
    {
        let n_40_10 = grok_turn_line(ts_iso, None, single_model_usage("N", 40, 10));
        let u_40_10 = grok_turn_line(ts_iso, None, top_unk(40, 10));
        let split_nm = grok_turn_line(ts_iso, None, two_model_usage("N", 40, 10, "M", 60, 200));

        for archive_second in [false, true] {
            let tag19_3 = format!("p19-3-cross-twins-{archive_second}");
            let (s_ct, f_ct) = make_session_file(&tag19_3);
            let db_ct = Database::memory()?;
            // 第 1 步：归档顶层 U:(40,10)，随后解析为无 ID N:(40,10) 以生成 `grok_session_prune_bound:<fp>:N:40:10:0`
            fs::write(&f_ct, format!("{u_40_10}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db_ct, std::slice::from_ref(&s_ct))?.imported,
                1
            );
            assert_eq!(db_ct.rollup_and_prune(30)?, 1);
            force_rescan(&db_ct, &f_ct)?;
            fs::write(&f_ct, format!("{n_40_10}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db_ct, std::slice::from_ref(&s_ct))?.imported,
                0
            );

            // 第 2 步：追加第二条同计数无 ID N:(40,10)（生成存活 rank1 N，或再剪枝生成普通归档 rank1 N）
            force_rescan(&db_ct, &f_ct)?;
            fs::write(&f_ct, format!("{n_40_10}\n{n_40_10}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db_ct, std::slice::from_ref(&s_ct))?.imported,
                1
            );
            if archive_second {
                assert_eq!(db_ct.rollup_and_prune(30)?, 1);
            }

            // 第 3 步：重扫单条 `{N:(40,10), M:(60,200)}` -> 跨存储池存在 2 个可选父轮次，必须拒绝导入 M 并上报不确定性告警！
            force_rescan(&db_ct, &f_ct)?;
            fs::write(&f_ct, format!("{split_nm}\n")).unwrap();
            let r_ct = sync_grokbuild_usage_from_roots(&db_ct, std::slice::from_ref(&s_ct))?;
            assert_eq!(
                (r_ct.imported, r_ct.errors.len()),
                (0, 1),
                "Pass-19 P1 #3 ({tag19_3}): 跨存储池双胞胎 N 必须保持不确定性，严禁擅自把 M 挂到任一历史轮次"
            );
            let sum_ct = db_ct.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum_ct.total_requests, sum_ct.total_output_tokens), (2, 20));
        }

        // 正控：移除其中一个候选（仅保留 `prune_bound` 单个候选）后，M 正常挂载且告警为 0！
        let (s_pos, f_pos) = make_session_file("p19-3-pos");
        let db_pos = Database::memory()?;
        fs::write(&f_pos, format!("{u_40_10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db_pos, std::slice::from_ref(&s_pos))?;
        assert_eq!(db_pos.rollup_and_prune(30)?, 1);
        force_rescan(&db_pos, &f_pos)?;
        fs::write(&f_pos, format!("{n_40_10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db_pos, std::slice::from_ref(&s_pos))?;
        force_rescan(&db_pos, &f_pos)?;
        fs::write(&f_pos, format!("{split_nm}\n")).unwrap();
        let r_pos = sync_grokbuild_usage_from_roots(&db_pos, std::slice::from_ref(&s_pos))?;
        assert_eq!((r_pos.imported, r_pos.errors.len()), (1, 0));
        let sum_pos = db_pos.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_pos.total_requests, sum_pos.total_output_tokens),
            (2, 210)
        );
    }

    // 20) Pass-19 P2 #1：含字面量 `:fallback:` 的稳定 `prompt_id` 或 `model` 在首次同步前剪枝（`rollup_and_prune`）必须保留模型证据，
    //     同时兼容真实分阶回退键 `fallback:<64-hex>#2:M` 的 `has_entry_id = 0` 分类！
    {
        let p_afb_m200 = grok_turn_line(
            ts_iso,
            Some("a:fallback:b"),
            single_model_usage("M", 100, 200),
        );
        let p_a_fbm10 = grok_turn_line(
            ts_iso,
            Some("a"),
            single_model_usage("fallback:b:M", 100, 10),
        );

        for (fb_tag, seed_model, replay_line, exp_imp, exp_req, exp_out) in [
            ("prompt-fb-same", "M", &p_afb_m200, 0u32, 1u64, 200u64),
            ("prompt-fb-other", "M", &p_a_fbm10, 1u32, 2u64, 210u64),
            (
                "model-fb-same",
                "fallback:b:M",
                &p_a_fbm10,
                0u32,
                1u64,
                10u64,
            ),
        ] {
            let (s_fb, f_fb) = make_session_file(&format!("p19-4-{fb_tag}"));
            let db_fb = Database::memory()?;
            let sid_fb = format!("sid-p19-4-{fb_tag}");
            let seed_out = if seed_model == "M" { 200i64 } else { 10i64 };
            lock_conn!(db_fb.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (
                    ?1, '_grok_session', 'grokbuild', ?2, ?2,
                    100, ?3, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?4, 'grok_session', ?5
                )",
                rusqlite::params![
                    format!("grok_session:{sid_fb}:a:fallback:b:M"),
                    seed_model,
                    seed_out,
                    ts_epoch,
                    &sid_fb
                ],
            )?;
            assert_eq!(db_fb.rollup_and_prune(30)?, 1);
            fs::write(&f_fb, format!("{replay_line}\n")).unwrap();
            let r_fb = sync_grokbuild_usage_from_roots(&db_fb, std::slice::from_ref(&s_fb))?;
            assert_eq!(
                (r_fb.imported, r_fb.errors.len()),
                (exp_imp, 0),
                "Pass-19 P2 #1 ({fb_tag}): 含字面量 fallback 的稳定主键剪枝后不得丢失模型证据"
            );
            let sum_fb = db_fb.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum_fb.total_requests, sum_fb.total_output_tokens),
                (exp_req, exp_out)
            );
        }

        // 真实分阶回退键对照：`grok_session:<sid>:fallback:<64-hex>#2:M` 无账本剪枝仍必须分类为 `has_entry_id = 0`！
        let db_real_fb = Database::memory()?;
        let real_fb_id = format!("grok_session:sid-real-fb:fallback:{}#2:M", "f".repeat(64));
        lock_conn!(db_real_fb.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES (
                ?1, '_grok_session', 'grokbuild', 'M', 'M',
                100, 50, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', 'sid-real-fb'
            )",
            rusqlite::params![&real_fb_id, ts_epoch],
        )?;
        assert_eq!(db_real_fb.rollup_and_prune(30)?, 1);
        let (sem_val, has_entry_val): (String, i64) = lock_conn!(db_real_fb.conn).query_row(
            "SELECT semantic_id, has_entry_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&real_fb_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(has_entry_val, 0);
        assert!(
            sem_val.starts_with(&format!("grok_session_semantic:{}#2:M", "f".repeat(64))),
            "Pass-20 P1 #2: rollup 创建的生成回退账本必须写入规范分阶 semantic_id，实际为 {sem_val}"
        );
    }

    // 21) Pass-20 P1 #1：迁移期间必须严格按已知 `(session_id, model)` 边界判定生成回退键！
    //     `prompt_id == "a:fallback:<64-hex>"` 及 `"a:fallback:<64-hex>#2"`（存活与先剪枝两条路径）均不得被误跳过，
    //     重扫必须幂等保持 1 / 200，同时真实生成键重扫亦保持 1 / 200！
    {
        let hex64 = "f".repeat(64);
        for (rank_tag, raw_pid) in [
            ("unranked", format!("a:fallback:{hex64}")),
            ("ranked", format!("a:fallback:{hex64}#2")),
        ] {
            for prune_first in [false, true] {
                let tag20_1 = format!("p20-1-{rank_tag}-{prune_first}");
                let (s20_1, f20_1) = make_session_file(&tag20_1);
                let db20_1 = Database::memory()?;
                let sid20_1 = format!("sid-{tag20_1}");
                lock_conn!(db20_1.conn).execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'M', 'M',
                        100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                    )",
                    rusqlite::params![
                        format!("grok_session:{sid20_1}:{raw_pid}:M"),
                        ts_epoch,
                        &sid20_1
                    ],
                )?;
                if prune_first {
                    assert_eq!(db20_1.rollup_and_prune(30)?, 1);
                }
                let replay_line =
                    grok_turn_line(ts_iso, Some(&raw_pid), single_model_usage("M", 100, 200));
                fs::write(&f20_1, format!("{replay_line}\n")).unwrap();
                let r20_1 =
                    sync_grokbuild_usage_from_roots(&db20_1, std::slice::from_ref(&s20_1))?;
                let expected_imp = if prune_first { 0 } else { 1 };
                assert_eq!(
                    (r20_1.imported, r20_1.errors.len()),
                    (expected_imp, 0),
                    "Pass-20 P1 #1 ({tag20_1}): 内嵌 64 位十六进制的稳定 prompt 迁移后重扫严禁双算"
                );
                let sum20_1 =
                    db20_1.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum20_1.total_requests, sum20_1.total_output_tokens),
                    (1, 200),
                    "Pass-20 P1 #1 ({tag20_1}): 总请求/输出必须保持 1 / 200"
                );
            }
        }

        // 真实生成回退键正控（存活与先剪枝）
        for prune_real in [false, true] {
            let tag_real = format!("p20-1-realfb-{prune_real}");
            let (s_rf, f_rf) = make_session_file(&tag_real);
            let db_rf = Database::memory()?;
            let sid_rf = format!("sid-{tag_real}");
            let probe_ev = GrokUsageEvent {
                created_at: ts_epoch,
                raw_timestamp: format!("{ts_epoch}.250000000"),
                prompt_id: String::new(),
                cost_is_partial: false,
                per_model: vec![("M".into(), GrokCounters::default())],
            };
            let fp_rf = grok_event_fallback_fingerprint(&sid_rf, &probe_ev);
            lock_conn!(db_rf.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (
                    ?1, '_grok_session', 'grokbuild', 'M', 'M',
                    100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                )",
                rusqlite::params![
                    format!("grok_session:{sid_rf}:fallback:{fp_rf}:M"),
                    ts_epoch,
                    &sid_rf
                ],
            )?;
            if prune_real {
                assert_eq!(db_rf.rollup_and_prune(30)?, 1);
            }
            let idless_m = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 200));
            fs::write(&f_rf, format!("{idless_m}\n")).unwrap();
            let r_rf = sync_grokbuild_usage_from_roots(&db_rf, std::slice::from_ref(&s_rf))?;
            assert_eq!(
                (r_rf.imported, r_rf.errors.len()),
                (if prune_real { 0 } else { 1 }, 0)
            );
            let sum_rf = db_rf.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum_rf.total_requests, sum_rf.total_output_tokens),
                (1, 200)
            );
        }
    }

    // 22) Pass-20 P1 #2：无账本分阶生成回退行 `fallback:<fp>#1:N` 经剪枝回填（新回填与既有历史自指归档两种形态）后，
    //     单独重放单条无 ID `N:(40,10)` 必须命中归档（1 / 10），与存活 rank-0 N 组成双胞胎重放 `{N:(40,10), M:(60,200)}`
    //     必须识别 2 个候选父轮次并拒绝导入 M（2 / 20 + 1 告警）！
    {
        let unit_sep = char::from(31u8);
        let n_40_10 = grok_turn_line(ts_iso, None, single_model_usage("N", 40, 10));
        let split_nm = grok_turn_line(ts_iso, None, two_model_usage("N", 40, 10, "M", 60, 200));
        for legacy_self_archive in [false, true] {
            // 22a) 单独重放 rank-1 N -> 1 / 10
            let tag_solo = format!("p20-2-solo-{legacy_self_archive}");
            let (s_solo, f_solo) = make_session_file(&tag_solo);
            let db_solo = Database::memory()?;
            let sid_solo = format!("sid-{tag_solo}");
            let probe_ev = GrokUsageEvent {
                created_at: ts_epoch,
                raw_timestamp: format!("{ts_epoch}.250000000"),
                prompt_id: String::new(),
                cost_is_partial: false,
                per_model: vec![("N".into(), GrokCounters::default())],
            };
            let fp_solo = grok_event_fallback_fingerprint(&sid_solo, &probe_ev);
            let rank1_n = format!("grok_session:{sid_solo}:fallback:{fp_solo}#1:N");
            if legacy_self_archive {
                let conn = lock_conn!(db_solo.conn);
                conn.execute(
                    "INSERT INTO usage_daily_rollups (
                        date, app_type, provider_id, model, request_count, success_count,
                        input_tokens, output_tokens, total_cost_usd, avg_latency_ms
                    ) VALUES ('2026-06-01', 'grokbuild', '_grok_session', 'N', 1, 1, 40, 10, '0', 0)",
                    [],
                )?;
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_session', ?1, ?2, 0)",
                    rusqlite::params![&rank1_n, format!("{rank1_n}{unit_sep}40:10:0")],
                )?;
            } else {
                lock_conn!(db_solo.conn).execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'N', 'N',
                        40, 10, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                    )",
                    rusqlite::params![&rank1_n, ts_epoch, &sid_solo],
                )?;
                assert_eq!(db_solo.rollup_and_prune(30)?, 1);
            }
            fs::write(&f_solo, format!("{n_40_10}\n")).unwrap();
            let r_solo =
                sync_grokbuild_usage_from_roots(&db_solo, std::slice::from_ref(&s_solo))?;
            assert_eq!(
                (r_solo.imported, r_solo.errors.len()),
                (0, 0),
                "Pass-20 P1 #2 ({tag_solo}): 已归档分阶 #1 自指回退键单条重放必须命中去重"
            );
            let sum_solo =
                db_solo.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum_solo.total_requests, sum_solo.total_output_tokens),
                (1, 10)
            );

            // 22b) 与存活 rank-0 N 组成双胞胎后重放 `{N:(40,10), M:(60,200)}` -> 2 / 20 + 1 告警
            let tag_twin = format!("p20-2-twin-{legacy_self_archive}");
            let (s_tw, f_tw) = make_session_file(&tag_twin);
            let db_tw = Database::memory()?;
            let sid_tw = format!("sid-{tag_twin}");
            let probe_tw = GrokUsageEvent {
                created_at: ts_epoch,
                raw_timestamp: format!("{ts_epoch}.250000000"),
                prompt_id: String::new(),
                cost_is_partial: false,
                per_model: vec![("N".into(), GrokCounters::default())],
            };
            let fp_tw = grok_event_fallback_fingerprint(&sid_tw, &probe_tw);
            let rank1_tw = format!("grok_session:{sid_tw}:fallback:{fp_tw}#1:N");
            let rank0_tw = format!("grok_session:{sid_tw}:fallback:{fp_tw}:N");
            if legacy_self_archive {
                let conn = lock_conn!(db_tw.conn);
                conn.execute(
                    "INSERT INTO usage_daily_rollups (
                        date, app_type, provider_id, model, request_count, success_count,
                        input_tokens, output_tokens, total_cost_usd, avg_latency_ms
                    ) VALUES ('2026-06-01', 'grokbuild', '_grok_session', 'N', 1, 1, 40, 10, '0', 0)",
                    [],
                )?;
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_session', ?1, ?2, 0)",
                    rusqlite::params![&rank1_tw, format!("{rank1_tw}{unit_sep}40:10:0")],
                )?;
            } else {
                lock_conn!(db_tw.conn).execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'N', 'N',
                        40, 10, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                    )",
                    rusqlite::params![&rank1_tw, ts_epoch, &sid_tw],
                )?;
                assert_eq!(db_tw.rollup_and_prune(30)?, 1);
            }
            {
                let conn = lock_conn!(db_tw.conn);
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'N', 'N',
                        40, 10, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                    )",
                    rusqlite::params![&rank0_tw, ts_epoch, &sid_tw],
                )?;
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_session', ?1, ?2, 0)",
                    rusqlite::params![
                        &rank0_tw,
                        format!("grok_session_semantic:{fp_tw}:N")
                    ],
                )?;
            }
            fs::write(&f_tw, format!("{split_nm}\n")).unwrap();
            let r_tw = sync_grokbuild_usage_from_roots(&db_tw, std::slice::from_ref(&s_tw))?;
            assert_eq!(
                (r_tw.imported, r_tw.errors.len()),
                (1, 1),
                "Pass-20 P1 #2 ({tag_twin}): 仅存活 N 原地刷新而 M 必须因双候选父轮次跳过并告警"
            );
            let sum_tw = db_tw.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum_tw.total_requests, sum_tw.total_output_tokens),
                (2, 20),
                "Pass-20 P1 #2 ({tag_twin}): 总请求/输出必须保持 2 / 20"
            );
        }
    }

    // 23) Pass-20 P1 #3：已归档 `U:(40,10)` 解析为无 ID `N:(40,10)`（`prune_bound`）后再晋升至稳定 `p:N`
    //     （同时覆盖精确计数晋升与非精确单例计数晋升）不得凭空制造第二个回退轮次槽位！
    //     晋升后断言去重轮次槽位数 == 1，并完整验证 `{N,M}` 拆分 (2/210, 0 告警)、聚合 `[U]` 回滚 (2/210, 0 告警)、
    //     独立 `[N,U]` (3/410, 0 告警) 以及真实双历史槽位不折叠负控！
    {
        let unit_sep = char::from(31u8);
        let u_40_10 = grok_turn_line(ts_iso, None, top_unk(40, 10));
        let n_40_10 = grok_turn_line(ts_iso, None, single_model_usage("N", 40, 10));
        for (exact_promo, n_out) in [(true, 10u64), (false, 12u64)] {
            for prune_after_split in [false, true] {
                for follow_mode in ["agg", "indep"] {
                    let tag20_3 =
                        format!("p20-3-{exact_promo}-{prune_after_split}-{follow_mode}");
                    let (s23, f23) = make_session_file(&tag20_3);
                    let db23 = Database::memory()?;
                    let sid23 = format!("sid-{tag20_3}");
                    fs::write(&f23, format!("{u_40_10}\n")).unwrap();
                    assert_eq!(
                        sync_grokbuild_usage_from_roots(&db23, std::slice::from_ref(&s23))?
                            .imported,
                        1
                    );
                    assert_eq!(db23.rollup_and_prune(30)?, 1);

                    force_rescan(&db23, &f23)?;
                    fs::write(&f23, format!("{n_40_10}\n")).unwrap();
                    assert_eq!(
                        sync_grokbuild_usage_from_roots(&db23, std::slice::from_ref(&s23))?
                            .imported,
                        0
                    );

                    let p_n_line =
                        grok_turn_line(ts_iso, Some("p"), single_model_usage("N", 40, n_out));
                    force_rescan(&db23, &f23)?;
                    fs::write(&f23, format!("{p_n_line}\n")).unwrap();
                    let r_promo =
                        sync_grokbuild_usage_from_roots(&db23, std::slice::from_ref(&s23))?;
                    assert_eq!((r_promo.imported, r_promo.errors.len()), (0, 0));

                    // 断言晋升后指向 `grok_session:<sid>:p:N` 的关联回退别名去重轮次槽位数严格为 1！
                    let probe23 = GrokUsageEvent {
                        created_at: ts_epoch,
                        raw_timestamp: format!("{ts_epoch}.250000000"),
                        prompt_id: String::new(),
                        cost_is_partial: false,
                        per_model: vec![("N".into(), GrokCounters::default())],
                    };
                    let fp23 = grok_event_fallback_fingerprint(&sid23, &probe23);
                    {
                        let conn = lock_conn!(db23.conn);
                        let aliases23 = list_linked_dedup_aliases_on_conn(
                            &conn,
                            GROK_DATA_SOURCE,
                            &format!("grok_session:{sid23}:p:N"),
                        )?;
                        let distinct_slots =
                            extract_distinct_linked_turn_slots(&sid23, &fp23, &aliases23);
                        assert_eq!(
                            distinct_slots.len(),
                            1,
                            "Pass-20 P1 #3 ({tag20_3}): 单轮 bound N 晋升后必须仅占 1 个历史轮次槽位，实际 aliases={aliases23:?}"
                        );
                    }

                    // 无 ID 多模型拆分 `{N:(40, n_out), M:(60, 200)}` -> M 挂载成功，总请求 2，0 告警（归档计数保持首归档 10）！
                    let split_line = grok_turn_line(
                        ts_iso,
                        None,
                        two_model_usage("N", 40, n_out, "M", 60, 200),
                    );
                    force_rescan(&db23, &f23)?;
                    fs::write(&f23, format!("{split_line}\n")).unwrap();
                    let r_sp =
                        sync_grokbuild_usage_from_roots(&db23, std::slice::from_ref(&s23))?;
                    assert_eq!(
                        (r_sp.imported, r_sp.errors.len()),
                        (1, 0),
                        "Pass-20 P1 #3 ({tag20_3}): 晋升后无 ID 拆分必须无告警挂载 M"
                    );
                    if prune_after_split {
                        assert_eq!(db23.rollup_and_prune(30)?, 1);
                    }
                    let sum_sp =
                        db23.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                    assert_eq!(
                        (sum_sp.total_requests, sum_sp.total_output_tokens),
                        (2, 210)
                    );

                    force_rescan(&db23, &f23)?;
                    if follow_mode == "agg" {
                        let agg_u = grok_turn_line(ts_iso, None, top_unk(100, 200 + n_out));
                        fs::write(&f23, format!("{agg_u}\n")).unwrap();
                        let r_agg =
                            sync_grokbuild_usage_from_roots(&db23, std::slice::from_ref(&s23))?;
                        assert_eq!((r_agg.imported, r_agg.errors.len()), (0, 0));
                        let sum_agg =
                            db23.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                        assert_eq!(
                            (sum_agg.total_requests, sum_agg.total_output_tokens),
                            (2, 210)
                        );
                    } else {
                        let n_cur =
                            grok_turn_line(ts_iso, None, single_model_usage("N", 40, n_out));
                        let u_200 = grok_turn_line(ts_iso, None, top_unk(60, 200));
                        fs::write(&f23, format!("{n_cur}\n{u_200}\n")).unwrap();
                        let r_ind =
                            sync_grokbuild_usage_from_roots(&db23, std::slice::from_ref(&s23))?;
                        assert_eq!((r_ind.imported, r_ind.errors.len()), (1, 0));
                        let sum_ind =
                            db23.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                        assert_eq!(
                            (sum_ind.total_requests, sum_ind.total_output_tokens),
                            (3, 410)
                        );
                    }
                }
            }
        }

        // 负控：若同一稳定目标下真实关联了 2 个不同真实模型历史槽位（`#0:N` 与 `#1:N`），严禁折叠，必须拒绝挂载 M 并告警！
        let (s_nc, f_nc) = make_session_file("p20-3-noncollapse");
        let db_nc = Database::memory()?;
        let sid_nc = "sid-p20-3-noncollapse";
        let probe_nc = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: String::new(),
            cost_is_partial: false,
            per_model: vec![("N".into(), GrokCounters::default())],
        };
        let fp_nc = grok_event_fallback_fingerprint(sid_nc, &probe_nc);
        {
            let conn = lock_conn!(db_nc.conn);
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_count, success_count,
                    input_tokens, output_tokens, total_cost_usd, avg_latency_ms
                ) VALUES ('2026-06-01', 'grokbuild', '_grok_session', 'N', 1, 1, 40, 10, '0', 0)",
                [],
            )?;
            let owner_nc = format!("grok_session:{sid_nc}:p:N");
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        ('grok_session', ?3, ?1, 1),
                        ('grok_session', ?4, ?1, 1)",
                rusqlite::params![
                    &owner_nc,
                    format!("grok_session_model:N{unit_sep}40:10:0"),
                    format!("grok_session:{sid_nc}:fallback:{fp_nc}:N"),
                    format!("grok_session:{sid_nc}:fallback:{fp_nc}#1:N"),
                ],
            )?;
        }
        let split_nc = grok_turn_line(ts_iso, None, two_model_usage("N", 40, 10, "M", 60, 200));
        fs::write(&f_nc, format!("{split_nc}\n")).unwrap();
        let r_nc = sync_grokbuild_usage_from_roots(&db_nc, std::slice::from_ref(&s_nc))?;
        assert_eq!(
            (r_nc.imported, r_nc.errors.len()),
            (0, 1),
            "Pass-20 P1 #3 (non-collapse): 共享目标上的两个真实不同槽位不得被折叠"
        );
    }

    // 24) Pass-20 P2 #1：稳定 `prompt_id == "fallback"` + `model == "<fp>:M"` 与无 ID 生成键 `fallback:<fp>:M`
    //     完全隔离（双到达顺序、跨剪枝边界、升级前旧键兼容迁移及底层写入跨权属保护）！
    {
        for order in ["idless_first", "stable_first"] {
            for prune_between in [false, true] {
                let tag24 = format!("p20-4-{order}-{prune_between}");
                let (s24, f24) = make_session_file(&tag24);
                let db24 = Database::memory()?;
                let sid24 = format!("sid-{tag24}");
                let probe24 = GrokUsageEvent {
                    created_at: ts_epoch,
                    raw_timestamp: format!("{ts_epoch}.250000000"),
                    prompt_id: String::new(),
                    cost_is_partial: false,
                    per_model: vec![("M".into(), GrokCounters::default())],
                };
                let fp24 = grok_event_fallback_fingerprint(&sid24, &probe24);
                let shaped_model = format!("{fp24}:M");
                let idless_a = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 200));
                let stable_b = grok_turn_line(
                    ts_iso,
                    Some("fallback"),
                    single_model_usage(&shaped_model, 100, 10),
                );
                let (first_line, second_line) = if order == "idless_first" {
                    (&idless_a, &stable_b)
                } else {
                    (&stable_b, &idless_a)
                };
                fs::write(&f24, format!("{first_line}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db24, std::slice::from_ref(&s24))?
                        .imported,
                    1
                );
                if prune_between {
                    assert_eq!(db24.rollup_and_prune(30)?, 1);
                }
                force_rescan(&db24, &f24)?;
                fs::write(&f24, format!("{second_line}\n")).unwrap();
                let r24_second =
                    sync_grokbuild_usage_from_roots(&db24, std::slice::from_ref(&s24))?;
                assert_eq!(
                    (r24_second.imported, r24_second.errors.len()),
                    (1, 0),
                    "Pass-20 P2 #1 ({tag24}): 第二笔不同权属请求必须独立入库，严禁覆写首笔请求"
                );
                let sum24 =
                    db24.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum24.total_requests, sum24.total_output_tokens),
                    (2, 210),
                    "Pass-20 P2 #1 ({tag24}): 总请求/输出必须为 2 / 210"
                );
            }
        }

        // 升级前已存在的旧版未转义稳定键 `grok_session:<sid>:fallback:<fp>:M`（`model == "<fp>:M"`，存活与先剪枝）迁移兼容！
        for prune_legacy_first in [false, true] {
            let tag24_mig = format!("p20-4-mig-{prune_legacy_first}");
            let (s24m, f24m) = make_session_file(&tag24_mig);
            let db24m = Database::memory()?;
            let sid24m = format!("sid-{tag24_mig}");
            let probe24m = GrokUsageEvent {
                created_at: ts_epoch,
                raw_timestamp: format!("{ts_epoch}.250000000"),
                prompt_id: String::new(),
                cost_is_partial: false,
                per_model: vec![("M".into(), GrokCounters::default())],
            };
            let fp24m = grok_event_fallback_fingerprint(&sid24m, &probe24m);
            let shaped_model_m = format!("{fp24m}:M");
            lock_conn!(db24m.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (
                    ?1, '_grok_session', 'grokbuild', ?2, ?2,
                    100, 10, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4
                )",
                rusqlite::params![
                    format!("grok_session:{sid24m}:fallback:{shaped_model_m}"),
                    &shaped_model_m,
                    ts_epoch,
                    &sid24m
                ],
            )?;
            if prune_legacy_first {
                assert_eq!(db24m.rollup_and_prune(30)?, 1);
            }
            let idless_a = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 200));
            let stable_b = grok_turn_line(
                ts_iso,
                Some("fallback"),
                single_model_usage(&shaped_model_m, 100, 10),
            );
            fs::write(&f24m, format!("{idless_a}\n{stable_b}\n")).unwrap();
            let r24m = sync_grokbuild_usage_from_roots(&db24m, std::slice::from_ref(&s24m))?;
            assert_eq!(r24m.errors.len(), 0);
            let sum24m = db24m.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum24m.total_requests, sum24m.total_output_tokens),
                (2, 210),
                "Pass-20 P2 #1 ({tag24_mig}): 旧稳定 fallback 主键迁移至 p~fallback 后必须与无 ID 生成键共存 (2 / 210)"
            );
        }

        // 底层写路径权属守卫直测：直接对已有不同模型存活主键调用写入辅助函数必须拒绝覆写！
        let db_guard = Database::memory()?;
        let turn_a = GrokCounters {
            input: 100,
            output: 200,
            input_reported: true,
            output_reported: true,
            ..Default::default()
        };
        let turn_b = GrokCounters {
            input: 100,
            output: 10,
            input_reported: true,
            output_reported: true,
            ..Default::default()
        };
        assert!(insert_grok_session_entry(
            &db_guard,
            "grok_session:s-guard:collision-key",
            &turn_a,
            false,
            "M",
            "s-guard",
            ts_epoch,
        )?);
        assert!(
            insert_grok_session_entry(
                &db_guard,
                "grok_session:s-guard:collision-key",
                &turn_b,
                false,
                "other:M",
                "s-guard",
                ts_epoch,
            )
            .is_err(),
            "Pass-20 P2 #1: 写路径严禁跨模型权属覆写既有存活行"
        );
    }
}
