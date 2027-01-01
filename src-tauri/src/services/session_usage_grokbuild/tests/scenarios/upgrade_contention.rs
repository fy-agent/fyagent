{
    // 11) Pass-29 P1 #11：`[U(G,40/10), U(B,100/200)] -> [p(G):M(40/10), p(B):X(100/200)]`（双哈希序 × 双行序）：
    //     按逻辑轮次组号独立执行两条存活占位退役与转发，恒为 `2 / 210` 且无残留存活 `unknown`！
    {
        for (hash_tag, want_b_smaller) in [("fpB-lt-fpG", true), ("fpB-gt-fpG", false)] {
            for (line_tag, b_first) in [("b-first", true), ("g-first", false)] {
                let tag11 = format!("p29-11-turn-retire-{hash_tag}-{line_tag}");
                let (s11, f11) = make_session_file(&tag11);
                let db11 = Database::memory()?;
                let sid11 = format!("sid-{tag11}");
                let mut cand_ts: Vec<(&str, String)> = [
                    "2020-06-01T12:00:01.000Z",
                    "2020-06-01T12:00:02.000Z",
                    "2020-06-01T12:00:03.000Z",
                ]
                .into_iter()
                .map(|iso| {
                    let ep = chrono::DateTime::parse_from_rfc3339(iso)
                        .unwrap()
                        .timestamp();
                    let ev = GrokUsageEvent {
                        created_at: ep,
                        raw_timestamp: format!("{ep}.000000000"),
                        prompt_id: String::new(),
                        cost_is_partial: false,
                        per_model: vec![],
                    };
                    (iso, grok_event_fallback_fingerprint(&sid11, &ev))
                })
                .collect();
                cand_ts.sort_by(|a, b| a.1.cmp(&b.1));
                let (b_iso, g_iso, fp_b, fp_g) = if want_b_smaller {
                    (
                        cand_ts[0].0,
                        cand_ts[2].0,
                        cand_ts[0].1.clone(),
                        cand_ts[2].1.clone(),
                    )
                } else {
                    (
                        cand_ts[2].0,
                        cand_ts[0].0,
                        cand_ts[2].1.clone(),
                        cand_ts[0].1.clone(),
                    )
                };

                let ug = grok_turn_line(g_iso, None, top_unk(40, 10));
                let ub = grok_turn_line(b_iso, None, top_unk(100, 200));
                fs::write(&f11, format!("{ug}\n{ub}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db11, std::slice::from_ref(&s11))?
                        .imported,
                    2
                );

                let pg_m = grok_turn_line(g_iso, Some("p11"), single_model_usage("M", 40, 10));
                let pb_x =
                    grok_turn_line(b_iso, Some("p11"), single_model_usage("X", 100, 200));
                let body11 = if b_first {
                    format!("{pb_x}\n{pg_m}\n")
                } else {
                    format!("{pg_m}\n{pb_x}\n")
                };
                force_rescan(&db11, &f11)?;
                fs::write(&f11, &body11).unwrap();
                let r11 = sync_grokbuild_usage_from_roots(&db11, std::slice::from_ref(&s11))?;
                assert_eq!((r11.imported, r11.errors.len()), (2, 0));
                let live_unk11: i64 = lock_conn!(db11.conn).query_row(
                    "SELECT COUNT(*) FROM proxy_request_logs WHERE model = 'unknown'",
                    [],
                    |r| r.get(0),
                )?;
                assert_eq!(live_unk11, 0);
                let fwd_g: String = lock_conn!(db11.conn).query_row(
                    "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                    [format!("grok_session:{sid11}:fallback:{fp_g}:unknown")],
                    |r| r.get(0),
                )?;
                let fwd_b: String = lock_conn!(db11.conn).query_row(
                    "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                    [format!("grok_session:{sid11}:fallback:{fp_b}:unknown")],
                    |r| r.get(0),
                )?;
                assert_eq!(fwd_g, format!("grok_session:{sid11}:p11:M"));
                assert_eq!(fwd_b, format!("grok_session:{sid11}:p11:X"));
                let sum11 =
                    db11.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!((sum11.total_requests, sum11.total_output_tokens), (2, 210));
            }
        }
    }

    // 12) Pass-29 P1 #12：单条普通归档 `U(100/215)` 面对两个等计数稳定轮次 `[p:{M(40/15), N(60/200)}, q:R(100/215)]`（双行序）：
    //     绝不偏袒首行稳定轮次（双序均保持 `1 / 215` 争议告警），待 `q:R` 修正为 `220` 后双序一致收敛为 `2 / 435` 零告警！
    {
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let p_mn = grok_turn_line(
            ts_iso,
            Some("p12"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        let q_r215 = grok_turn_line(ts_iso, Some("q12"), single_model_usage("R", 100, 215));
        let q_r220 = grok_turn_line(ts_iso, Some("q12"), single_model_usage("R", 100, 220));
        for (ord_tag, p_first) in [("p-first", true), ("q-first", false)] {
            let (s12, f12) = make_session_file(&format!("p29-12-contested-arch-{ord_tag}"));
            let db12 = Database::memory()?;
            fs::write(&f12, format!("{u215}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?;
            assert_eq!(db12.rollup_and_prune(30)?, 1);

            let tie_body = if p_first {
                format!("{p_mn}\n{q_r215}\n")
            } else {
                format!("{q_r215}\n{p_mn}\n")
            };
            force_rescan(&db12, &f12)?;
            fs::write(&f12, &tie_body).unwrap();
            let r12_tie = sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?;
            assert_eq!((r12_tie.imported, r12_tie.errors.len()), (0, 1));
            let sum12_tie =
                db12.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum12_tie.total_requests, sum12_tie.total_output_tokens),
                (1, 215)
            );

            let resolved_body = if p_first {
                format!("{p_mn}\n{q_r220}\n")
            } else {
                format!("{q_r220}\n{p_mn}\n")
            };
            force_rescan(&db12, &f12)?;
            fs::write(&f12, &resolved_body).unwrap();
            let r12_ok = sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?;
            assert_eq!((r12_ok.imported, r12_ok.errors.len()), (1, 0));
            let sum12_ok = db12.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum12_ok.total_requests, sum12_ok.total_output_tokens),
                (2, 435)
            );
        }
    }

    // 13) Pass-29 P2 #13：`U(40/10) -> prune -> [U(40/10), U(100/215)] -> p:M(40/10)`：
    //     精确匹配的已归档 `U(40/10)` 先于 Phase 1D 预留，保留无关存活 `U(100/215)` 并零告警收敛为 `2 / 225`（真实非精确平局 `p:M(50/20)` 仍告警）！
    {
        let u10 = grok_turn_line(ts_iso, None, top_unk(40, 10));
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let pm10 = grok_turn_line(ts_iso, Some("p13"), single_model_usage("M", 40, 10));
        let (s13, f13) = make_session_file("p29-13-exact-arch-before-live-corr");
        let db13 = Database::memory()?;
        fs::write(&f13, format!("{u10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?;
        assert_eq!(db13.rollup_and_prune(30)?, 1);

        force_rescan(&db13, &f13)?;
        fs::write(&f13, format!("{u10}\n{u215}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?.imported,
            1
        );

        force_rescan(&db13, &f13)?;
        fs::write(&f13, format!("{pm10}\n")).unwrap();
        let r13 = sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?;
        assert_eq!((r13.imported, r13.errors.len()), (0, 0));
        let sum13 = db13.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum13.total_requests, sum13.total_output_tokens), (2, 225));

        // 真实非精确平局对照：`p:M(50/20)` 既不等于已归档 `40/10` 也不等于存活 `100/215` -> 保持争议告警！
        let (s13t, f13t) = make_session_file("p29-13-genuine-tie-ctrl");
        let db13t = Database::memory()?;
        fs::write(&f13t, format!("{u10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db13t, std::slice::from_ref(&s13t))?;
        assert_eq!(db13t.rollup_and_prune(30)?, 1);
        force_rescan(&db13t, &f13t)?;
        fs::write(&f13t, format!("{u10}\n{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db13t, std::slice::from_ref(&s13t))?;
        let pm20 = grok_turn_line(ts_iso, Some("p13"), single_model_usage("M", 50, 20));
        force_rescan(&db13t, &f13t)?;
        fs::write(&f13t, format!("{pm20}\n")).unwrap();
        let r13t = sync_grokbuild_usage_from_roots(&db13t, std::slice::from_ref(&s13t))?;
        assert_eq!((r13t.imported, r13t.errors.len()), (0, 1));
    }

    // 14) Pass-29 P2 #14：非活动兄弟 `(NULL, -1)` + 活动正历史边界 `(2, +wm)` 在一次无新碰撞干净扫描后，
    //     必须立即将 `(NULL, -1)` 清零为 `(NULL, 0)`，确保紧随其后的**未变文件快速路径同步**与**迁回兄弟路径**均为 `complete`（真实 `(2, -wm)` 对照继续告警）！
    {
        let wm14 = ts_epoch + 120;
        let c14_root = root.path().join("p29-14-clean-pos-sibling-sentinel");
        let s14_sess = c14_root.join("sessions");
        let s14_arch = c14_root.join("archived_sessions");
        let sid14 = "sid-p29-14";
        let f14_sess = s14_sess.join("enc").join(sid14).join("updates.jsonl");
        let f14_arch = s14_arch.join("enc").join(sid14).join("updates.jsonl");
        fs::create_dir_all(f14_sess.parent().unwrap()).unwrap();
        fs::create_dir_all(f14_arch.parent().unwrap()).unwrap();
        let db14 = Database::memory()?;
        lock_conn!(db14.conn).execute(
            "INSERT INTO session_log_sync
                 (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, last_tail_fingerprint)
             VALUES (?1, 100, 2, ?3, NULL, -1),
                    (?2, 100, 2, ?3, 2, ?3)",
            rusqlite::params![
                f14_sess.to_string_lossy().to_string(),
                f14_arch.to_string_lossy().to_string(),
                wm14
            ],
        )?;
        let roots14 = vec![s14_sess.clone(), s14_arch.clone()];
        let m_clean1 = grok_turn_line(ts_iso, Some("p14a"), single_model_usage("M", 40, 10));
        let m_clean2 = grok_turn_line(ts_iso, Some("p14b"), single_model_usage("N", 60, 20));
        let clean_body = format!("{m_clean1}\n{m_clean2}\n");
        fs::write(&f14_arch, &clean_body).unwrap();

        // 首次干净扫描 -> 0 告警
        let r14_1 = sync_grokbuild_usage_from_roots(&db14, &roots14)?;
        assert_eq!((r14_1.imported, r14_1.errors.len()), (2, 0));

        // 紧接着**不修改文件**直接走未变快速路径重扫 -> 绝不得暴露已过期的 `-1` 哨兵！
        let r14_unchanged = sync_grokbuild_usage_from_roots(&db14, &roots14)?;
        assert_eq!(
            (
                r14_unchanged.suspected_duplicates,
                r14_unchanged.errors.len()
            ),
            (0, 0)
        );
        crate::services::session_usage::record_source_sync(
            &db14,
            "grokbuild",
            &Ok(r14_unchanged),
        )?;
        let st14: String = lock_conn!(db14.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st14, "complete");

        // 将文件迁回原持有 `(NULL, -1)` 的兄弟路径 `f14_sess` -> 依然 0 告警且继承正边界！
        fs::remove_file(&f14_arch).unwrap();
        fs::write(&f14_sess, &clean_body).unwrap();
        let r14_reloc = sync_grokbuild_usage_from_roots(&db14, &roots14)?;
        assert_eq!((r14_reloc.imported, r14_reloc.errors.len()), (0, 0));
    }

    // 15) Pass-29 P2 #15：代理来源谓词在剪枝前后保持 100% 一致（对比 `'proxy'`、历史 `NULL`、显式空串 `''` 与 `'grok_session'`）！
    {
        for (src_tag, raw_src, should_suppress) in [
            ("proxy", Some("proxy"), true),
            ("null", None, true),
            ("blank", Some(""), false),
            ("grok_session", Some("grok_session"), false),
        ] {
            for after_prune in [false, true] {
                let tag15 = format!("p29-15-src-{src_tag}-prune-{after_prune}");
                let (s15, f15) = make_session_file(&tag15);
                let db15 = Database::memory()?;
                if raw_src.is_none() {
                    let conn = lock_conn!(db15.conn);
                    let orig_ddl: String = conn.query_row(
                        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'proxy_request_logs'",
                        [],
                        |r| r.get(0),
                    )?;
                    let nullable_ddl = orig_ddl.replace(
                        "data_source TEXT NOT NULL DEFAULT 'proxy'",
                        "data_source TEXT",
                    );
                    assert_ne!(nullable_ddl, orig_ddl);
                    conn.execute_batch(&format!(
                        "DROP TABLE proxy_request_logs; {nullable_ddl};"
                    ))?;
                }
                lock_conn!(db15.conn).execute(
                    "INSERT INTO proxy_request_logs (
                         request_id, provider_id, app_type, model, request_model,
                         input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                         input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                         latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source
                     ) VALUES (
                         'p29-src-row', 'prov', 'grokbuild', 'M', 'M',
                         10, 5, 0, 0, '0', '0', '0', '0', '0', 0, 200, 1, '1.0', ?1, ?2
                     )",
                    rusqlite::params![ts_epoch, raw_src],
                )?;
                if after_prune {
                    assert_eq!(db15.rollup_and_prune(30)?, 1);
                }
                let sess_line =
                    grok_turn_line(ts_iso, Some("p15-turn"), single_model_usage("M", 40, 20));
                fs::write(&f15, format!("{sess_line}\n")).unwrap();
                let r15 = sync_grokbuild_usage_from_roots(&db15, std::slice::from_ref(&s15))?;
                let exp_imp = if should_suppress { 0 } else { 1 };
                assert_eq!(
                    (r15.imported, r15.errors.len()),
                    (exp_imp, 0),
                    "Pass-29 P2 #15 ({tag15}): 剪枝前后代理来源谓词必须完全一致"
                );
            }
        }
    }

    // 16–20) Pass-29 P2 #16/#17/#18/#19/#20 & 2D-a `Some(encoded_prompt)` 负探测缓存联合验证：
    // - #16: E=16 同时间戳不同计数无 ID `U` 一步升级为 E=16 匹配无 ID `M`；
    // - #17: E=16 同时间戳已剪枝无 ID `U` 重放为 E=16 无 ID 双模型分裂 `{M, N}`（验证元组队列与每槽位 `only_unk_in_slot` 继承）；
    // - #18 & #19: E=16 不同模型无 ID 轮次剪枝后精确重扫 + K=16 稳定模型分裂聚合回滚至无 ID `U`；
    // - #20 & 2D-a: K=12 异形模型双解守卫（S1 与 S2 正控 + 冲突拦截）及多事件稳定 `Some(encoded_prompt)` 负探测缓存！
    {
        // #16: E=16 live U -> E=16 live M
        let (s16, f16) = make_session_file("p29-16-indexed-live-u-upgrades");
        let db16 = Database::memory()?;
        let u_lines16: Vec<String> = (0..16u64)
            .map(|e| grok_turn_line(ts_iso, None, top_unk(100 + e, 200 + e)))
            .collect();
        fs::write(&f16, u_lines16.join("\n") + "\n").unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db16, std::slice::from_ref(&s16))?.imported,
            16
        );
        let m_lines16: Vec<String> = (0..16u64)
            .rev()
            .map(|e| grok_turn_line(ts_iso, None, single_model_usage("M", 100 + e, 200 + e)))
            .collect();
        force_rescan(&db16, &f16)?;
        fs::write(&f16, m_lines16.join("\n") + "\n").unwrap();
        let r16 = sync_grokbuild_usage_from_roots(&db16, std::slice::from_ref(&s16))?;
        assert_eq!((r16.imported, r16.errors.len()), (16, 0));
        let live_u16: i64 = lock_conn!(db16.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE model = 'unknown'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(live_u16, 0);

        // #17: E=16 pruned U -> E=16 ID-less {M, N} splits inheriting exclusive slots
        let (s17, f17) = make_session_file("p29-17-pruned-u-slot-buckets");
        let db17 = Database::memory()?;
        let u_lines17: Vec<String> = (0..16u64)
            .map(|e| grok_turn_line(ts_iso, None, top_unk(100 + 2 * e, 200 + 2 * e)))
            .collect();
        fs::write(&f17, u_lines17.join("\n") + "\n").unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17, std::slice::from_ref(&s17))?.imported,
            16
        );
        assert_eq!(db17.rollup_and_prune(30)?, 16);
        let split_lines17: Vec<String> = (0..16u64)
            .rev()
            .map(|e| {
                grok_turn_line(
                    ts_iso,
                    None,
                    two_model_usage("M", 40 + e, 80 + e, "N", 60 + e, 120 + e),
                )
            })
            .collect();
        force_rescan(&db17, &f17)?;
        fs::write(&f17, split_lines17.join("\n") + "\n").unwrap();
        let r17 = sync_grokbuild_usage_from_roots(&db17, std::slice::from_ref(&s17))?;
        assert_eq!((r17.imported, r17.skipped, r17.errors.len()), (0, 32, 0));

        // #18: E=16 distinct single-model ID-less events -> prune -> exact rescan
        let (s18, f18) = make_session_file("p29-18-partitioned-ranked-archive");
        let db18 = Database::memory()?;
        let lines18: Vec<String> = (0..16u64)
            .map(|e| {
                grok_turn_line(
                    ts_iso,
                    None,
                    single_model_usage(&format!("ME{e:02}"), 10 + e, 20 + e),
                )
            })
            .collect();
        fs::write(&f18, lines18.join("\n") + "\n").unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db18, std::slice::from_ref(&s18))?.imported,
            16
        );
        assert_eq!(db18.rollup_and_prune(30)?, 16);
        force_rescan(&db18, &f18)?;
        let r18 = sync_grokbuild_usage_from_roots(&db18, std::slice::from_ref(&s18))?;
        assert_eq!((r18.imported, r18.skipped, r18.errors.len()), (0, 16, 0));

        // #19: ID-less U -> K=16 stable split -> [live & pruned] -> restore ID-less U aggregate rollback
        for prune_split19 in [false, true] {
            let (s19, f19) =
                make_session_file(&format!("p29-19-k16-agg-rollback-{prune_split19}"));
            let db19 = Database::memory()?;
            let mut sum_i19 = 0u64;
            let mut sum_o19 = 0u64;
            let mut mu19 = serde_json::Map::new();
            for k in 0..16u64 {
                let ik = 10 + k;
                let ok = 20 + k;
                sum_i19 += ik;
                sum_o19 += ok;
                mu19.insert(
                    format!("MK{k:02}"),
                    serde_json::json!({
                        "inputTokens": ik,
                        "outputTokens": ok,
                        "cachedReadTokens": 0
                    }),
                );
            }
            let u_agg19 = grok_turn_line(ts_iso, None, top_unk(sum_i19, sum_o19));
            let p_k19 = grok_turn_line(
                ts_iso,
                Some("p19-k"),
                serde_json::json!({
                    "inputTokens": sum_i19,
                    "outputTokens": sum_o19,
                    "cachedReadTokens": 0,
                    "modelUsage": mu19
                }),
            );
            fs::write(&f19, format!("{u_agg19}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db19, std::slice::from_ref(&s19))?.imported,
                1
            );
            force_rescan(&db19, &f19)?;
            fs::write(&f19, format!("{p_k19}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db19, std::slice::from_ref(&s19))?.imported,
                16
            );
            if prune_split19 {
                assert_eq!(db19.rollup_and_prune(30)?, 16);
            }
            force_rescan(&db19, &f19)?;
            fs::write(&f19, format!("{u_agg19}\n")).unwrap();
            let r19_rb = sync_grokbuild_usage_from_roots(&db19, std::slice::from_ref(&s19))?;
            assert_eq!(
                (r19_rb.imported, r19_rb.skipped, r19_rb.errors.len()),
                (0, 1, 0)
            );
            let sum19 = db19.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum19.total_requests, sum19.total_output_tokens),
                (16, sum_o19)
            );
        }

        // #20 & 2D-a negative probe: K=12 shaped dual-guard models on S1 & S2 + conflicting guard + multi-event stable negative probe
        let hex64 = "a".repeat(64);
        let (s20, f20) = make_session_file("p29-20-dedup-dual-guards");
        let db20 = Database::memory()?;
        let sid20 = "sid-p29-20-dedup-dual-guards";
        let t_s2_iso = "2020-06-01T12:00:05.000Z";
        let mut mu20_s1 = serde_json::Map::new();
        let mut mu20_s2 = serde_json::Map::new();
        for k in 0..12u64 {
            let sm = format!("fallback:{hex64}:M{k:02}");
            mu20_s1.insert(
                sm.clone(),
                serde_json::json!({
                    "inputTokens": 10 + k,
                    "outputTokens": 20 + k,
                    "cachedReadTokens": 0
                }),
            );
            mu20_s2.insert(
                sm,
                serde_json::json!({
                    "inputTokens": 30 + k,
                    "outputTokens": 40 + k,
                    "cachedReadTokens": 0
                }),
            );
        }
        let s1_line20 = grok_turn_line(
            ts_iso,
            Some("p~plain"),
            serde_json::json!({
                "inputTokens": 186,
                "outputTokens": 306,
                "cachedReadTokens": 0,
                "modelUsage": mu20_s1
            }),
        );
        let s2_line20 = grok_turn_line(
            t_s2_iso,
            Some("p~p~plain"),
            serde_json::json!({
                "inputTokens": 426,
                "outputTokens": 546,
                "cachedReadTokens": 0,
                "modelUsage": mu20_s2
            }),
        );
        let fp20_s1 =
            grok_event_fallback_fingerprint(sid20, &parse_grok_usage_events(&s1_line20)[0]);
        {
            let conn = lock_conn!(db20.conn);
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, 'v2', 1)",
                rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, sid20],
            )?;
            for k in 0..12u64 {
                let sm = format!("fallback:{hex64}:M{k:02}");
                let stored_id = format!("grok_session:{sid20}:p~p~plain:{sm}");
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id,
                        input_reported, output_reported, cache_read_reported, cost_complete
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', ?2, ?2,
                        ?3, ?4, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?5, 'grok_session', ?6,
                        1, 1, 1, 0
                    )",
                    rusqlite::params![
                        &stored_id,
                        &sm,
                        (10 + k) as i64,
                        (20 + k) as i64,
                        ts_epoch,
                        sid20
                    ],
                )?;
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_session', ?1, ?2, 1)",
                    rusqlite::params![
                        &stored_id,
                        format!("grok_session_semantic:{fp20_s1}:{sm}")
                    ],
                )?;
            }
        }
        // 同指纹冲突 S2 重放必须被拦截！
        let s2_conflict20 = grok_turn_line(
            ts_iso,
            Some("p~p~plain"),
            single_model_usage(&format!("fallback:{hex64}:M00"), 30, 40),
        );
        fs::write(&f20, format!("{s2_conflict20}\n")).unwrap();
        let r20_conf = sync_grokbuild_usage_from_roots(&db20, std::slice::from_ref(&s20))?;
        assert!(r20_conf.imported == 0 && !r20_conf.errors.is_empty());

        // 合法 S1 (12 模型精确命中) + 异指纹 S2 (12 模型新入库) + 多事件稳定 prompt 负探测 `p-neg` -> 零告警核销！
        let neg1 = grok_turn_line(ts_iso, Some("p-neg"), single_model_usage("M", 10, 5));
        let neg2 = grok_turn_line(t_s2_iso, Some("p-neg"), single_model_usage("N", 15, 8));
        force_rescan(&db20, &f20)?;
        fs::write(&f20, format!("{s1_line20}\n{s2_line20}\n{neg1}\n{neg2}\n")).unwrap();
        let r20_ok = sync_grokbuild_usage_from_roots(&db20, std::slice::from_ref(&s20))?;
        assert_eq!(
            (r20_ok.imported, r20_ok.skipped, r20_ok.errors.len()),
            (14, 12, 0)
        );
        force_rescan(&db20, &f20)?;
        let r20_idem = sync_grokbuild_usage_from_roots(&db20, std::slice::from_ref(&s20))?;
        assert_eq!(
            (r20_idem.imported, r20_idem.skipped, r20_idem.errors.len()),
            (0, 26, 0)
        );
        let live20: i64 = lock_conn!(db20.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(live20, 26);
    }
}
