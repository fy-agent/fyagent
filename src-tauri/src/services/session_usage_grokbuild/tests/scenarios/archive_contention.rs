{
    // 8) Pass-30 P1 #8：存活 `unknown` 聚合面对竞争稳定认领方时对称保留，绝不把回退别名偏袒首行，且保留全无 ID 合法双胞胎！
    {
        for p_first in [true, false] {
            for prune_after_resolve in [false, true] {
                let tag8 = format!("p30-8-live-tie-pf{p_first}-pr{prune_after_resolve}");
                let (s8, f8) = make_session_file(&tag8);
                let db8 = Database::memory()?;
                let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
                let p_mn = grok_turn_line(
                    ts_iso,
                    Some("p8"),
                    two_model_usage("M", 40, 15, "N", 60, 200),
                );
                let q_r = grok_turn_line(ts_iso, Some("q8"), single_model_usage("R", 100, 215));
                let q_r300 =
                    grok_turn_line(ts_iso, Some("q8"), single_model_usage("R", 100, 300));
                let idl_mn =
                    grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 60, 200));

                fs::write(&f8, format!("{u215}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?.imported,
                    1
                );

                let tie8 = if p_first {
                    format!("{p_mn}\n{q_r}\n")
                } else {
                    format!("{q_r}\n{p_mn}\n")
                };
                force_rescan(&db8, &f8)?;
                fs::write(&f8, &tie8).unwrap();
                let r8_tie = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;
                assert_eq!((r8_tie.imported, r8_tie.errors.len()), (0, 1));

                // 解开平局 `[p:{M, N}, q:R(100/300)]` -> `p` 合法接管存活 `U` 并获得反向别名，`q` 独立计费（`3 / 515`），
                // 随后无论存活或剪枝后回滚至无 ID `{M(40/15), N(60/200)}` 均精确命中 `p` 的反向别名，保持 `3 / 515`！
                force_rescan(&db8, &f8)?;
                fs::write(&f8, format!("{p_mn}\n{q_r300}\n")).unwrap();
                let r8_res = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;
                assert_eq!((r8_res.imported, r8_res.errors.len()), (3, 0));
                if prune_after_resolve {
                    assert_eq!(db8.rollup_and_prune(30)?, 3);
                }
                force_rescan(&db8, &f8)?;
                fs::write(&f8, format!("{idl_mn}\n")).unwrap();
                let r8_rb = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;
                assert_eq!((r8_rb.imported, r8_rb.errors.len()), (0, 0));
                let sum8 = db8.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!((sum8.total_requests, sum8.total_output_tokens), (3, 515));
            }
        }
        // 对照：全无 ID 双胞胎 `U(100/215) -> [{M(40/15), N(60/200)}, R(100/215)]` 正常升级并新增（`3 / 430`）！
        let (s8_idl, f8_idl) = make_session_file("p30-8-idless-twins-control");
        let db8_idl = Database::memory()?;
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let idl_mn = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 60, 200));
        let idl_r = grok_turn_line(ts_iso, None, single_model_usage("R", 100, 215));
        fs::write(&f8_idl, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db8_idl, std::slice::from_ref(&s8_idl))?;
        force_rescan(&db8_idl, &f8_idl)?;
        fs::write(&f8_idl, format!("{idl_mn}\n{idl_r}\n")).unwrap();
        let r8_idl = sync_grokbuild_usage_from_roots(&db8_idl, std::slice::from_ref(&s8_idl))?;
        assert_eq!((r8_idl.imported, r8_idl.errors.len()), (3, 0));
        let sum8_idl = db8_idl.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum8_idl.total_requests, sum8_idl.total_output_tokens),
            (3, 430)
        );
    }

    // 9) Pass-30 P1 #9：仅真正十进制旧版 `idx<digits>` 主键/别名可派生回退血统：
    //    普通稳定 prompt `idx`、`idxTeam`、`idx1a` 及转义稳定 prompt `idx1` 复扫绝不伪造回退别名吞并同秒无 ID `M(60/200)`（保持 `2 / 210`），
    //    而真实遗留 `grok_session:{sid}:idx1:M` 桥接至稳定 prompt 后正常保留回退别名（`1 / 200`）！
    {
        for pid9 in ["idx", "idxTeam", "idx1a", "idx1"] {
            let tag9 = format!("p30-9-nonlegacy-{pid9}");
            let (s9, f9) = make_session_file(&tag9);
            let db9 = Database::memory()?;
            let p_m10 = grok_turn_line(ts_iso, Some(pid9), single_model_usage("M", 40, 10));
            let idl_m200 = grok_turn_line(ts_iso, None, single_model_usage("M", 60, 200));

            fs::write(&f9, format!("{p_m10}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?.imported,
                1
            );
            // 强制第二次稳定重扫
            force_rescan(&db9, &f9)?;
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?.imported,
                0
            );
            // 随后仅展示无 ID `M(60/200)` -> 必须独立入账为 `2 / 210`（绝不覆写已落库稳定行）！
            force_rescan(&db9, &f9)?;
            fs::write(&f9, format!("{idl_m200}\n")).unwrap();
            let r9 = sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?;
            assert_eq!((r9.imported, r9.errors.len()), (1, 0));
            let sum9 = db9.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum9.total_requests, sum9.total_output_tokens), (2, 210));
        }
        // 对照：真实数据库遗留 `grok_session:{sid}:idx1:M` 桥接至稳定 prompt 后支持无 ID 回滚修正（`1 / 200`）！
        let tag9_leg = "p30-9-genuine-legacy-idx1";
        let sid9_leg = format!("sid-{tag9_leg}");
        let (s9_leg, f9_leg) = make_session_file(tag9_leg);
        let db9_leg = Database::memory()?;
        let ts_ep9 = chrono::DateTime::parse_from_rfc3339(ts_iso)
            .unwrap()
            .timestamp();
        lock_conn!(db9_leg.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id,
                input_reported, output_reported, cache_read_reported, cost_complete
            ) VALUES (
                ?1, '_grok_session', 'grokbuild', 'M', 'M',
                40, 10, 0, 0, '0', '0', '0', '0', '0', 0, 200, 1, '1.0', ?2, 'grok_session', ?3,
                1, 1, 1, 0
            )",
            rusqlite::params![format!("grok_session:{sid9_leg}:idx1:M"), ts_ep9, sid9_leg],
        )?;
        let p_m10_leg = grok_turn_line(ts_iso, Some("real-p"), single_model_usage("M", 40, 10));
        let idl_m200_leg = grok_turn_line(ts_iso, None, single_model_usage("M", 60, 200));
        fs::write(&f9_leg, format!("{p_m10_leg}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db9_leg, std::slice::from_ref(&s9_leg))?.imported,
            1
        );
        force_rescan(&db9_leg, &f9_leg)?;
        fs::write(&f9_leg, format!("{idl_m200_leg}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db9_leg, std::slice::from_ref(&s9_leg))?;
        let sum9_leg = db9_leg.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum9_leg.total_requests, sum9_leg.total_output_tokens),
            (1, 200)
        );
    }

    // 10) Pass-30 P1 #10：`grok_obs_run_sig` 保留总折返计数与高水位历史：
    //     覆盖 `63 -> 64`、`64 -> 65`（突破旧 64 上限的新追加折返必须重计价为 `$0.0022`）、未变重扫、前缀截断与恢复（保持 `$0.0011`）！
    {
        let m10 = "pass30-tariff-m65";
        let obs_a = grok_turn_line(ts_iso, Some("p10"), single_model_usage(m10, 1000, 100));
        let obs_b = grok_turn_line(ts_iso, Some("p10"), single_model_usage(m10, 1000, 140));
        let build_excursions = |n: usize| -> String {
            let mut lines = Vec::with_capacity(1 + 2 * n);
            lines.push(obs_a.as_str());
            for _ in 0..n {
                lines.push(obs_b.as_str());
                lines.push(obs_a.as_str());
            }
            lines.join("\n") + "\n"
        };
        let read_cost10 = |db: &Database| -> Result<String, AppError> {
            Ok(lock_conn!(db.conn).query_row(
                "SELECT total_cost_usd FROM proxy_request_logs WHERE data_source = 'grok_session'",
                [],
                |r| r.get(0),
            )?)
        };

        for start_n in [63usize, 64usize] {
            let tag10 = format!("p30-10-exc-{start_n}");
            let (s10, f10) = make_session_file(&tag10);
            let db10 = Database::memory()?;
            lock_conn!(db10.conn).execute(
                "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES (?1, ?1, '1', '1')",
                [m10],
            )?;
            fs::write(&f10, build_excursions(start_n)).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?;
            assert_eq!(read_cost10(&db10)?, "0.0011");

            // 调价至 $2/M：未变重扫、截断至 10 次折返、再恢复回 `start_n` 次折返均保留高水位历史与 $0.0011！
            lock_conn!(db10.conn).execute(
                "UPDATE model_pricing SET input_cost_per_million = '2', output_cost_per_million = '2' WHERE model_id = ?1",
                [m10],
            )?;
            force_rescan(&db10, &f10)?;
            let _ = sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?;
            assert_eq!(read_cost10(&db10)?, "0.0011");

            force_rescan(&db10, &f10)?;
            fs::write(&f10, build_excursions(10)).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?;
            assert_eq!(read_cost10(&db10)?, "0.0011");

            force_rescan(&db10, &f10)?;
            fs::write(&f10, build_excursions(start_n)).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?;
            assert_eq!(read_cost10(&db10)?, "0.0011");

            // 追加第 `start_n + 1`（64 或 65）次相同 `(B, A)` 折返 -> 精确检测新增折返并重置为 $0.0022！
            force_rescan(&db10, &f10)?;
            fs::write(&f10, build_excursions(start_n + 1)).unwrap();
            let r10_app = sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?;
            assert_eq!(r10_app.imported, 1);
            assert_eq!(read_cost10(&db10)?, "0.0022");
        }
    }

    // 11) Pass-30 P2 #11：在 20 模型搜索上限前剔除超预算不可能候选，并将已知净新项与真正可行争议项分离！
    {
        for x_count in [19usize, 20usize] {
            let tag11 = format!("p30-11-unique-with-{x_count}-impossible");
            let (s11, f11) = make_session_file(&tag11);
            let db11 = Database::memory()?;
            let pu10 = grok_turn_line(ts_iso, Some("p11"), top_unk(40, 10));
            fs::write(&f11, format!("{pu10}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db11, std::slice::from_ref(&s11))?;
            assert_eq!(db11.rollup_and_prune(30)?, 1);

            let mut mu11 = serde_json::Map::new();
            mu11.insert(
                "M".into(),
                serde_json::json!({ "inputTokens": 40, "outputTokens": 10, "cachedReadTokens": 0 }),
            );
            for i in 1..=x_count {
                mu11.insert(
                    format!("X{i:02}"),
                    serde_json::json!({ "inputTokens": 60, "outputTokens": 200, "cachedReadTokens": 0 }),
                );
            }
            let split11 = grok_turn_line(
                ts_iso,
                Some("p11"),
                serde_json::json!({
                    "inputTokens": 40 + 60 * (x_count as u64),
                    "outputTokens": 10 + 200 * (x_count as u64),
                    "cachedReadTokens": 0,
                    "modelUsage": mu11
                }),
            );
            force_rescan(&db11, &f11)?;
            fs::write(&f11, format!("{split11}\n")).unwrap();
            let r11 = sync_grokbuild_usage_from_roots(&db11, std::slice::from_ref(&s11))?;
            assert_eq!((r11.imported, r11.errors.len()), (x_count as u32, 0));
            let sum11 = db11.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum11.total_requests, sum11.total_output_tokens),
                (1 + x_count as u64, 10 + 200 * (x_count as u64))
            );
        }

        // 真正非唯一可行子集对照：`M1(40/10)` 与 `M2(40/10)` 平局争议，而 20 个超预算 `X01..X20(60/200)` 作为已知净新项正常入账！
        let (s11_nu, f11_nu) = make_session_file("p30-11-nonunique-plus-fresh");
        let db11_nu = Database::memory()?;
        let pu10 = grok_turn_line(ts_iso, Some("p11nu"), top_unk(40, 10));
        fs::write(&f11_nu, format!("{pu10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db11_nu, std::slice::from_ref(&s11_nu))?;
        assert_eq!(db11_nu.rollup_and_prune(30)?, 1);

        let mut mu_nu = serde_json::Map::new();
        mu_nu.insert(
            "M1".into(),
            serde_json::json!({ "inputTokens": 40, "outputTokens": 10, "cachedReadTokens": 0 }),
        );
        mu_nu.insert(
            "M2".into(),
            serde_json::json!({ "inputTokens": 40, "outputTokens": 10, "cachedReadTokens": 0 }),
        );
        for i in 1..=20usize {
            mu_nu.insert(
                format!("X{i:02}"),
                serde_json::json!({ "inputTokens": 60, "outputTokens": 200, "cachedReadTokens": 0 }),
            );
        }
        let split_nu = grok_turn_line(
            ts_iso,
            Some("p11nu"),
            serde_json::json!({
                "inputTokens": 1280,
                "outputTokens": 4020,
                "cachedReadTokens": 0,
                "modelUsage": mu_nu
            }),
        );
        force_rescan(&db11_nu, &f11_nu)?;
        fs::write(&f11_nu, format!("{split_nu}\n")).unwrap();
        let r11_nu = sync_grokbuild_usage_from_roots(&db11_nu, std::slice::from_ref(&s11_nu))?;
        assert_eq!((r11_nu.imported, r11_nu.errors.len()), (20, 1));
        let sum11_nu = db11_nu.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum11_nu.total_requests, sum11_nu.total_output_tokens),
            (21, 4010)
        );
    }

    // 12–15) Pass-30 P2 #12/#13/#14/#15：
    // - P2 #12：K=16 无 ID 覆盖分裂一次性晋升至稳定 `p`，通过 SQLite `BEFORE INSERT` 触发器实测 `child:` 写入尝试次数为 `O(K)`（`<= 48`，彻底消除 `K^2 = 256`）！
    // - P2 #13：E=16 已剪枝多模型分裂强制等文件重扫（`prune_bound` O(1) 队列消费）与存活重扫！
    // - P2 #14：E=16 同时间戳异模型事件先带唯一稳定 prompt 建档并剪枝产生 E 条反向转发别名，再重放全无 ID 文件（分区缓存 O(E) 对账）！
    // - P2 #15：E=16 同时间戳不同总计数无 ID `U` -> 各自替换为不同稳定 prompt 真实模型（覆盖存活与剪枝后两种状态） -> 正序/逆序恢复全部 E 条 `U` 及等计数双胞胎！
    {
        // P2 #12: K=16 slot -> stable promotion write-count verification
        let (s12, f12) = make_session_file("p30-12-batch-slot-promotion");
        let db12 = Database::memory()?;
        let mut k_mu = serde_json::Map::new();
        let mut tot_in12 = 0u64;
        let mut tot_out12 = 0u64;
        for k in 0..16u64 {
            tot_in12 += 10 + k;
            tot_out12 += 20 + k;
            k_mu.insert(
                format!("MK{k:02}"),
                serde_json::json!({
                    "inputTokens": 10 + k,
                    "outputTokens": 20 + k,
                    "cachedReadTokens": 0
                }),
            );
        }
        let u12 = grok_turn_line(ts_iso, None, top_unk(tot_in12, tot_out12));
        let idl_k12 = grok_turn_line(
            ts_iso,
            None,
            serde_json::json!({
                "inputTokens": tot_in12,
                "outputTokens": tot_out12,
                "cachedReadTokens": 0,
                "modelUsage": k_mu.clone()
            }),
        );
        let st_k12 = grok_turn_line(
            ts_iso,
            Some("p12"),
            serde_json::json!({
                "inputTokens": tot_in12,
                "outputTokens": tot_out12,
                "cachedReadTokens": 0,
                "modelUsage": k_mu
            }),
        );
        fs::write(&f12, format!("{u12}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?;
        assert_eq!(db12.rollup_and_prune(30)?, 1);

        force_rescan(&db12, &f12)?;
        fs::write(&f12, format!("{idl_k12}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?.imported,
            0
        );

        {
            let conn = lock_conn!(db12.conn);
            conn.execute_batch(
                "CREATE TEMP TABLE _p30_child_writes (n INTEGER NOT NULL);
                 INSERT INTO _p30_child_writes VALUES (0);
                 CREATE TEMP TRIGGER _p30_cnt_child_ins
                 BEFORE INSERT ON main.session_usage_dedup
                 WHEN NEW.data_source = 'grok_archived_unk_covered' AND NEW.request_id LIKE 'child:%'
                 BEGIN
                     UPDATE _p30_child_writes SET n = n + 1;
                 END;",
            )?;
        }
        force_rescan(&db12, &f12)?;
        fs::write(&f12, format!("{st_k12}\n")).unwrap();
        let r12_prom = sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?;
        assert_eq!(
            (r12_prom.imported, r12_prom.skipped, r12_prom.errors.len()),
            (0, 16, 0)
        );
        let child_write_attempts: i64 =
            lock_conn!(db12.conn)
                .query_row("SELECT n FROM _p30_child_writes", [], |r| r.get(0))?;
        // K=16 时若未按组批处理会产生 K + K*(K-1) >= 256 次写入尝试；按组单次迁移至多 2*K..3*K (<= 48) 次！
        assert!(
            (16..=48).contains(&child_write_attempts),
            "expected O(K) child write attempts in 16..=48, got {child_write_attempts}"
        );

        // P2 #13: E=16 pruned-split identical forced rescan + ordinary E=16 pruned M rescan
        let (s13, f13) = make_session_file("p30-13-e16-pruned-split-rescan");
        let db13 = Database::memory()?;
        let mut u_lines13 = Vec::new();
        let mut split_lines13 = Vec::new();
        for e in 0..16u64 {
            let (i1, o1, i2, o2) = (10 + e, 20 + e, 30 + e, 40 + e);
            u_lines13.push(grok_turn_line(ts_iso, None, top_unk(i1 + i2, o1 + o2)));
            split_lines13.push(grok_turn_line(
                ts_iso,
                None,
                two_model_usage("M", i1, o1, "N", i2, o2),
            ));
        }
        fs::write(&f13, u_lines13.join("\n") + "\n").unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?;
        assert_eq!(db13.rollup_and_prune(30)?, 16);
        force_rescan(&db13, &f13)?;
        fs::write(&f13, split_lines13.join("\n") + "\n").unwrap();
        let r13_1 = sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?;
        assert_eq!(
            (r13_1.imported, r13_1.skipped, r13_1.errors.len()),
            (0, 32, 0)
        );
        force_rescan(&db13, &f13)?;
        let r13_2 = sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?;
        assert_eq!(
            (r13_2.imported, r13_2.skipped, r13_2.errors.len()),
            (0, 32, 0)
        );

        // P2 #14: E=16 ID-less -> unique stable prompts -> prune -> replay ID-less (partitioned forwarding aliases)
        let (s14, f14) = make_session_file("p30-14-e16-partitioned-forwarding-aliases");
        let db14 = Database::memory()?;
        let mut idl14 = Vec::new();
        let mut st14 = Vec::new();
        for e in 0..16u64 {
            let m = format!("MF{e:02}");
            idl14.push(grok_turn_line(
                ts_iso,
                None,
                single_model_usage(&m, 10 + e, 20 + e),
            ));
            st14.push(grok_turn_line(
                ts_iso,
                Some(&format!("pf-{e:02}")),
                single_model_usage(&m, 10 + e, 20 + e),
            ));
        }
        fs::write(&f14, idl14.join("\n") + "\n").unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db14, std::slice::from_ref(&s14))?.imported,
            16
        );
        force_rescan(&db14, &f14)?;
        fs::write(&f14, st14.join("\n") + "\n").unwrap();
        let r14_st = sync_grokbuild_usage_from_roots(&db14, std::slice::from_ref(&s14))?;
        assert_eq!((r14_st.imported, r14_st.errors.len()), (16, 0));

        // 存活状态下先回滚一次无 ID 文件，再恢复稳定并剪枝后再回滚一次无 ID 文件 -> 全程 16 请求零双算！
        force_rescan(&db14, &f14)?;
        fs::write(&f14, idl14.join("\n") + "\n").unwrap();
        let r14_live_rb = sync_grokbuild_usage_from_roots(&db14, std::slice::from_ref(&s14))?;
        assert_eq!(
            (
                r14_live_rb.imported,
                r14_live_rb.skipped,
                r14_live_rb.errors.len()
            ),
            (0, 16, 0)
        );
        assert_eq!(db14.rollup_and_prune(30)?, 16);
        force_rescan(&db14, &f14)?;
        let r14_arch_rb = sync_grokbuild_usage_from_roots(&db14, std::slice::from_ref(&s14))?;
        assert_eq!(
            (
                r14_arch_rb.imported,
                r14_arch_rb.skipped,
                r14_arch_rb.errors.len()
            ),
            (0, 16, 0)
        );
        let sum14 = db14.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(sum14.total_requests, 16);

        // P2 #15: E=16 distinct ID-less U + equal-counter twin pair -> stable real turns -> live & pruned rollback in normal & reversed order
        for do_prune in [false, true] {
            for rev_rb in [false, true] {
                let tag15 = format!("p30-15-e16-rollback-pr{do_prune}-rv{rev_rb}");
                let (s15, f15) = make_session_file(&tag15);
                let db15 = Database::memory()?;
                let mut u15 = Vec::new();
                let mut st15 = Vec::new();
                let mut expected_out15 = 0u64;
                for e in 0..16u64 {
                    // 让 e=0 与 e=1 成为等计数双胞胎（测试队列双胞胎 1 对 1 消费），其余各自具有唯一总计数
                    let (cin, cout) = if e <= 1 {
                        (50, 100)
                    } else {
                        (50 + e * 10, 100 + e * 10)
                    };
                    expected_out15 += cout;
                    u15.push(grok_turn_line(ts_iso, None, top_unk(cin, cout)));
                    st15.push(grok_turn_line(
                        ts_iso,
                        Some(&format!("pr15-{e:02}")),
                        single_model_usage(&format!("MR{e:02}"), cin, cout),
                    ));
                }
                fs::write(&f15, u15.join("\n") + "\n").unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db15, std::slice::from_ref(&s15))?
                        .imported,
                    16
                );
                force_rescan(&db15, &f15)?;
                fs::write(&f15, st15.join("\n") + "\n").unwrap();
                let r15_st =
                    sync_grokbuild_usage_from_roots(&db15, std::slice::from_ref(&s15))?;
                assert_eq!((r15_st.imported, r15_st.errors.len()), (16, 0));
                if do_prune {
                    assert_eq!(db15.rollup_and_prune(30)?, 16);
                }
                let mut rb_lines = u15.clone();
                if rev_rb {
                    rb_lines.reverse();
                }
                force_rescan(&db15, &f15)?;
                fs::write(&f15, rb_lines.join("\n") + "\n").unwrap();
                let r15_rb =
                    sync_grokbuild_usage_from_roots(&db15, std::slice::from_ref(&s15))?;
                assert_eq!(
                    (r15_rb.imported, r15_rb.skipped, r15_rb.errors.len()),
                    (0, 16, 0)
                );
                let sum15 =
                    db15.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum15.total_requests, sum15.total_output_tokens),
                    (16, expected_out15)
                );
            }
        }
    }
}
