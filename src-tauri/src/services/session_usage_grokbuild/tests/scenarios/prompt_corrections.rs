{
    // 6) Pass-28 P1 #6：普通未受保护 prompt 的跨时刻 `[p:U(T0, 100/10), p:M(T1, 100/15)]` 升级完全独立于行顺序与是否先扫占位行！
    {
        let t1_iso = "2020-06-01T12:00:05.000Z";
        let pu_t0 = grok_turn_line(ts_iso, Some("p-mt"), top_unk(100, 10));
        let pm_t1 = grok_turn_line(t1_iso, Some("p-mt"), single_model_usage("M", 100, 15));
        for (m6_tag, pre_scan_u, u_first) in [
            ("empty-u-then-m", false, true),
            ("empty-m-then-u", false, false),
            ("prescan-u-then-um", true, true),
            ("prescan-u-then-mu", true, false),
        ] {
            let (s6, f6) = make_session_file(&format!("p28-6-{m6_tag}"));
            let db6 = Database::memory()?;
            if pre_scan_u {
                fs::write(&f6, format!("{pu_t0}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?.imported,
                    1
                );
                force_rescan(&db6, &f6)?;
            }
            let full6 = if u_first {
                format!("{pu_t0}\n{pm_t1}\n")
            } else {
                format!("{pm_t1}\n{pu_t0}\n")
            };
            fs::write(&f6, &full6).unwrap();
            let r6 = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
            assert_eq!(
                (r6.imported, r6.errors.len()),
                (1, 0),
                "Pass-28 P1 #6 ({m6_tag}): 跨时刻同 prompt 占位升级必须一致为 1 笔无告警"
            );
            let sum6 = db6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum6.total_requests, sum6.total_output_tokens), (1, 15));
            let unk_rem6: i64 = lock_conn!(db6.conn).query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE model = 'unknown'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(unk_rem6, 0);

            force_rescan(&db6, &f6)?;
            let r6_rep = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
            assert_eq!(
                (r6_rep.imported, r6_rep.skipped, r6_rep.errors.len()),
                (0, 2, 0)
            );
        }
    }

    // 7) Pass-28 P1 #7：受保护 `S2(G):unknown=10` 已在 G 建档后，呈现异时刻 `S2(B):{shaped 60/200, N 40/5}`（含未受保护兄弟 N）及重扫：
    //    N 严禁驱逐 G 的占位或借转发移除守卫（两次均保持 `2 / 210` + 告警），随后呈现真实 `S2(G):{shaped 60/15, N 40/5}` 正常升级 G 所有权！
    {
        let shaped_m7 = format!("fallback:{hex64}:M");
        let b_iso = "2020-06-01T12:00:05.000Z";
        let g_iso = "2020-06-01T12:00:09.000Z";
        let (s7, f7) = make_session_file("p28-7-guarded-sibling-n");
        let db7 = Database::memory()?;
        let sid7 = "sid-p28-7-guarded-sibling-n";
        let probe_t0 = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: "p~p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_m7.clone(), GrokCounters::default())],
        };
        let fp_t0 = grok_event_fallback_fingerprint(sid7, &probe_t0);
        let stored_s1 = format!("grok_session:{sid7}:p~p~plain:{shaped_m7}");
        {
            let conn = lock_conn!(db7.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (?1, '_grok_session', 'grokbuild', ?2, ?2, 100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4)",
                rusqlite::params![&stored_s1, &shaped_m7, ts_epoch, sid7],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1), (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &stored_s1,
                    format!("grok_session_semantic:{fp_t0}:{shaped_m7}"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid7
                ],
            )?;
        }
        let s2_g_unk = grok_turn_line(g_iso, Some("p~p~plain"), top_unk(100, 10));
        fs::write(&f7, format!("{s2_g_unk}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?.imported,
            1
        );

        let s2_b_mixed = grok_turn_line(
            b_iso,
            Some("p~p~plain"),
            two_model_usage(&shaped_m7, 60, 200, "N", 40, 5),
        );
        for rep in 1..=2 {
            force_rescan(&db7, &f7)?;
            fs::write(&f7, format!("{s2_b_mixed}\n")).unwrap();
            let r7_bad = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
            assert!(
                r7_bad.imported == 0 && !r7_bad.errors.is_empty(),
                "Pass-28 P1 #7 (rep={rep}): S2(B):{{shaped, N}} 必须整体被拒告警"
            );
            let sum7_bad = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum7_bad.total_requests, sum7_bad.total_output_tokens),
                (2, 210),
                "Pass-28 P1 #7 (rep={rep}): G 的存活 unknown=10 绝不得被 B 的兄弟 N 驱逐，重复亦绝不得放行 shaped=200"
            );
        }

        // 呈现真实 G 修正 `S2(G):{shaped 60/15, N 40/5}`（并附 B 时刻另一无争议事件核销 B 碰撞组门槛，同时验证 G 所有者永久可发现）
        let s2_g_corr = grok_turn_line(
            g_iso,
            Some("p~p~plain"),
            two_model_usage(&shaped_m7, 60, 15, "N", 40, 5),
        );
        let other_b_clean =
            grok_turn_line(b_iso, Some("other-clean-b"), single_model_usage("R", 10, 7));
        force_rescan(&db7, &f7)?;
        fs::write(&f7, format!("{s2_g_corr}\n{other_b_clean}\n")).unwrap();
        let r7_good = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
        assert_eq!(
            (r7_good.imported, r7_good.errors.len()),
            (3, 0),
            "Pass-28 P1 #7: 真实 G 修正升级 S2 并对账 B 组后告警应干净消解"
        );
        let sum7_good = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum7_good.total_requests, sum7_good.total_output_tokens),
            (4, 200 + 15 + 5 + 7)
        );
        // 转发后再次尝试注入 `S2(B):{shaped 60/200, N 40/5}` -> 因 G 权威所有者仍可发现，依然被拦截！
        force_rescan(&db7, &f7)?;
        fs::write(&f7, format!("{s2_g_corr}\n{s2_b_mixed}\n")).unwrap();
        let r7_after = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
        assert!(r7_after.imported == 0 && !r7_after.errors.is_empty());
    }

    // 8) Pass-28 P1 #8：`grok_archived_unk_covered(p) = fp(G)` 存在时，混入异指纹 `p(B):X(10/5)`（同时覆盖 `fp(B) < fp(G)` 与 `fp(B) > fp(G)` 两种哈希序 × 双行序），
    //    G 的新模型 `N(60/200)` 绝不因哈希字典序进入 `proxy_request_logs`，总计恒为 `2 / 220`！
    {
        for (hash_tag, want_b_smaller) in [("fpB-lt-fpG", true), ("fpB-gt-fpG", false)] {
            for (line_tag, b_line_first) in [("b-first", true), ("g-first", false)] {
                let tag8 = format!("p28-8-{hash_tag}-{line_tag}");
                let (s8, f8) = make_session_file(&tag8);
                let db8 = Database::memory()?;
                let sid8 = format!("sid-{tag8}");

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
                        prompt_id: "p-cov".to_string(),
                        cost_is_partial: false,
                        per_model: vec![],
                    };
                    (iso, grok_event_fallback_fingerprint(&sid8, &ev))
                })
                .collect();
                cand_ts.sort_by(|a, b| a.1.cmp(&b.1));
                let (b_iso, g_iso) = if want_b_smaller {
                    (cand_ts[0].0, cand_ts[2].0)
                } else {
                    (cand_ts[2].0, cand_ts[0].0)
                };

                let g_unk = grok_turn_line(g_iso, Some("p-cov"), top_unk(100, 215));
                fs::write(&f8, format!("{g_unk}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?.imported,
                    1
                );
                assert_eq!(db8.rollup_and_prune(30)?, 1);

                let g_m10 =
                    grok_turn_line(g_iso, Some("p-cov"), single_model_usage("M", 40, 10));
                force_rescan(&db8, &f8)?;
                fs::write(&f8, format!("{g_m10}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?.imported,
                    0
                );

                let g_split = grok_turn_line(
                    g_iso,
                    Some("p-cov"),
                    two_model_usage("M", 40, 15, "N", 60, 200),
                );
                let b_x5 = grok_turn_line(b_iso, Some("p-cov"), single_model_usage("X", 10, 5));
                let body8 = if b_line_first {
                    format!("{b_x5}\n{g_m10}\n{g_split}\n")
                } else {
                    format!("{g_m10}\n{g_split}\n{b_x5}\n")
                };
                force_rescan(&db8, &f8)?;
                fs::write(&f8, &body8).unwrap();
                let r8 = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;
                assert_eq!(
                    (r8.imported, r8.errors.len()),
                    (1, 0),
                    "Pass-28 P1 #8 ({hash_tag}/{line_tag}): 仅 X=5 入库，G 的 N=200 必须命中整轮归档覆盖"
                );
                let sum8 = db8.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!((sum8.total_requests, sum8.total_output_tokens), (2, 220));
                let n_live8: i64 = lock_conn!(db8.conn).query_row(
                    "SELECT COUNT(*) FROM proxy_request_logs WHERE model = 'N'",
                    [],
                    |r| r.get(0),
                )?;
                assert_eq!(n_live8, 0);
            }
        }
    }

    // 10) Pass-28 P2 #10：普通无 ID `U(100/215)` 剪枝归档（`grok_session_semantic:<fp>:unknown\x1f100:215:0`）后，
    //     两行修正 `[p:{M 40/10}, p:{M 40/15, N 60/200}]` 与单行对照一致零告警建立 `p:M` / `p:N` 归档所有者（`1 / 215`），
    //     且若曾因额外竞争引发争议，两行 `p` 仅计为 1 个逻辑轮次，回归单行 `p` 即可正常核销告警！
    {
        for (c10_tag, two_line) in [("two-line", true), ("final-only", false)] {
            let (s10, f10) = make_session_file(&format!("p28-10-{c10_tag}"));
            let db10 = Database::memory()?;
            let sid10 = format!("sid-p28-10-{c10_tag}");
            let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
            fs::write(&f10, format!("{u215}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?.imported,
                1
            );
            assert_eq!(db10.rollup_and_prune(30)?, 1);

            let l1 = grok_turn_line(ts_iso, Some("p-fb"), single_model_usage("M", 40, 10));
            let l2 = grok_turn_line(
                ts_iso,
                Some("p-fb"),
                two_model_usage("M", 40, 15, "N", 60, 200),
            );
            force_rescan(&db10, &f10)?;
            if two_line {
                fs::write(&f10, format!("{l1}\n{l2}\n")).unwrap();
            } else {
                fs::write(&f10, format!("{l2}\n")).unwrap();
            }
            let r10 = sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?;
            assert_eq!(
                (r10.imported, r10.errors.len()),
                (0, 0),
                "Pass-28 P2 #10 ({c10_tag}): 普通归档回退 unknown 必须零告警匹配两行/单行修正分裂"
            );
            let sum10 = db10.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum10.total_requests, sum10.total_output_tokens), (1, 215));
            for (m, exp_suf) in [("M", "40:15:0"), ("N", "60:200:0")] {
                let sem: String = lock_conn!(db10.conn).query_row(
                    "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                    [format!("grok_session:{sid10}:p-fb:{m}")],
                    |r| r.get(0),
                )?;
                assert!(sem.ends_with(&format!("{unit_sep}{exp_suf}")));
            }
        }

        // 10b) 在曾发生真实多槽争议的数据库上，两行 `p` 仅登记为 1 个逻辑轮次；当完整补齐两槽并缩为单行 `p` 时可正常核销，不削弱组门槛！
        let (s10d, f10d) = make_session_file("p28-10b-disputed-reconcile");
        let db10d = Database::memory()?;
        let u_a = grok_turn_line(ts_iso, None, top_unk(100, 111));
        let u_b = grok_turn_line(ts_iso, None, top_unk(100, 222));
        fs::write(&f10d, format!("{u_a}\n{u_b}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db10d, std::slice::from_ref(&s10d))?.imported,
            2
        );
        assert_eq!(db10d.rollup_and_prune(30)?, 2);
        // 先扫描不匹配任何精确计数的两行修正 `p(100/215)` -> 因 1 个逻辑轮次面对 2 个未认领归档槽位而争议告警（门槛为 2 轮，而非 2+1=3！）
        let l1 = grok_turn_line(ts_iso, Some("p-fb"), single_model_usage("M", 40, 10));
        let l2 = grok_turn_line(
            ts_iso,
            Some("p-fb"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        force_rescan(&db10d, &f10d)?;
        fs::write(&f10d, format!("{l1}\n{l2}\n")).unwrap();
        let r10d_amb = sync_grokbuild_usage_from_roots(&db10d, std::slice::from_ref(&s10d))?;
        assert!(!r10d_amb.errors.is_empty());
        // 随后以单行最终 `p(100/222)` + 第二轮 `q(100/111)` 正面对账全部 2 个槽位 -> 零告警核销！
        let p_final_222 = grok_turn_line(
            ts_iso,
            Some("p-fb"),
            two_model_usage("M", 40, 22, "N", 60, 200),
        );
        let q_final_111 =
            grok_turn_line(ts_iso, Some("q-fb"), single_model_usage("R", 100, 111));
        force_rescan(&db10d, &f10d)?;
        fs::write(&f10d, format!("{p_final_222}\n{q_final_111}\n")).unwrap();
        let r10d_ok = sync_grokbuild_usage_from_roots(&db10d, std::slice::from_ref(&s10d))?;
        assert_eq!((r10d_ok.imported, r10d_ok.errors.len()), (0, 0));
    }

    // 11) Pass-28 P2 #11：非活跃兄弟路径携带纯账本碰撞哨兵 `(NULL, -1)` 而活跃路径携带干净正水位 `(2, +wm)` 时，
    //     可消解碰撞绝不得将兄弟游标转为永久负历史边界 `(2, -1)`（对账后恢复 `complete`）；而兄弟确实为 `(2, -wm)` 负历史边界时仍严格保留负水位！
    {
        // 11a) 混合 `(NULL, -1)` 哨兵 + `(2, +wm)` 干净边界 -> 对账后恢复 `complete`
        let c11_root = root.path().join("p28-11a-sentinel-sib");
        let s11_sess = c11_root.join("sessions");
        let s11_arch = c11_root.join("archived_sessions");
        let sid11 = "sid-p28-11a";
        let f11_sess = s11_sess.join("enc").join(sid11).join("updates.jsonl");
        let f11_arch = s11_arch.join("enc").join(sid11).join("updates.jsonl");
        fs::create_dir_all(f11_sess.parent().unwrap()).unwrap();
        fs::create_dir_all(f11_arch.parent().unwrap()).unwrap();
        let db11 = Database::memory()?;
        let wm11 = ts_epoch - 120;
        lock_conn!(db11.conn).execute(
            "INSERT INTO session_log_sync
                 (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, last_tail_fingerprint)
             VALUES (?1, 100, 0, ?3, NULL, -1),
                    (?2, 100, 2, ?3, 2, ?3)",
            rusqlite::params![
                f11_sess.to_string_lossy().to_string(),
                f11_arch.to_string_lossy().to_string(),
                wm11
            ],
        )?;
        let m10 = grok_turn_line(ts_iso, None, single_model_usage("M", 50, 10));
        let m200 = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 200));
        let m201 = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 201));
        let roots11 = vec![s11_sess.clone(), s11_arch.clone()];
        fs::write(&f11_arch, format!("{m10}\n{m200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db11, &roots11)?.imported,
            2
        );
        force_rescan(&db11, &f11_arch)?;
        fs::write(&f11_arch, format!("{m201}\n")).unwrap();
        let r11_amb = sync_grokbuild_usage_from_roots(&db11, &roots11)?;
        assert!(!r11_amb.errors.is_empty());
        let sib_pair11: (Option<i64>, Option<i64>) = lock_conn!(db11.conn).query_row(
            "SELECT last_byte_offset, last_tail_fingerprint FROM session_log_sync WHERE file_path = ?1",
            [f11_sess.to_string_lossy().to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            sib_pair11,
            (Some(2), Some(wm11)),
            "Pass-28 P2 #11 (11a): 兄弟 `(NULL, -1)` 哨兵合并干净正边界后必须变为 `(Some(2), Some(+wm))` 而非 `(Some(2), Some(-1))`"
        );
        force_rescan(&db11, &f11_arch)?;
        fs::write(&f11_arch, format!("{m10}\n{m201}\n")).unwrap();
        let r11_ok = sync_grokbuild_usage_from_roots(&db11, &roots11)?;
        assert_eq!((r11_ok.suspected_duplicates, r11_ok.errors.len()), (0, 0));
        crate::services::session_usage::record_source_sync(&db11, "grokbuild", &Ok(r11_ok))?;
        let st11: String = lock_conn!(db11.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st11, "complete");

        // 11b) 兄弟携带真实负历史边界 `(2, -wm)` 正控 -> 必须继续保留负水位 `-wm` 与历史告警
        let c11b_root = root.path().join("p28-11b-real-neg-sib");
        let s11b_sess = c11b_root.join("sessions");
        let s11b_arch = c11b_root.join("archived_sessions");
        let sid11b = "sid-p28-11b";
        let f11b_sess = s11b_sess.join("enc").join(sid11b).join("updates.jsonl");
        let f11b_arch = s11b_arch.join("enc").join(sid11b).join("updates.jsonl");
        fs::create_dir_all(f11b_sess.parent().unwrap()).unwrap();
        fs::create_dir_all(f11b_arch.parent().unwrap()).unwrap();
        let db11b = Database::memory()?;
        lock_conn!(db11b.conn).execute(
            "INSERT INTO session_log_sync
                 (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, last_tail_fingerprint)
             VALUES (?1, 100, 2, ?3, 2, ?4),
                    (?2, 100, 2, ?3, 2, ?3)",
            rusqlite::params![
                f11b_sess.to_string_lossy().to_string(),
                f11b_arch.to_string_lossy().to_string(),
                wm11,
                -wm11
            ],
        )?;
        let roots11b = vec![s11b_sess.clone(), s11b_arch.clone()];
        fs::write(&f11b_arch, format!("{m10}\n")).unwrap();
        let r11b = sync_grokbuild_usage_from_roots(&db11b, &roots11b)?;
        assert!(!r11b.errors.is_empty());
        let sib_neg11b: Option<i64> = lock_conn!(db11b.conn).query_row(
            "SELECT last_tail_fingerprint FROM session_log_sync WHERE file_path = ?1",
            [f11b_sess.to_string_lossy().to_string()],
            |r| r.get(0),
        )?;
        assert_eq!(sib_neg11b, Some(-wm11));
    }

    // 12–14) Pass-28 P2 #12/#13/#14：多模型无 ID 精确重扫（K=16）、多同时间戳无 ID 轮次单调分阶分配（E=16）与 2D-a 未命中缓存路径回归！
    {
        let (s12, f12) = make_session_file("p28-12-13-14-linear-paths");
        let db12 = Database::memory()?;
        let mut k_mu = serde_json::Map::new();
        for k in 0..16u64 {
            k_mu.insert(
                format!("MK{k:02}"),
                serde_json::json!({
                    "inputTokens": 10 + k,
                    "outputTokens": 20 + k,
                    "cachedReadTokens": 0
                }),
            );
        }
        let k_event = grok_turn_line(
            ts_iso,
            None,
            serde_json::json!({
                "inputTokens": 160,
                "outputTokens": 320,
                "cachedReadTokens": 0,
                "modelUsage": k_mu
            }),
        );
        let mut lines12 = vec![k_event];
        for e in 0..16u64 {
            lines12.push(grok_turn_line(
                ts_iso,
                None,
                single_model_usage(&format!("ME{e:02}"), 5 + e, 10 + e),
            ));
        }
        fs::write(&f12, lines12.join("\n") + "\n").unwrap();
        let r12_1 = sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?;
        assert_eq!((r12_1.imported, r12_1.errors.len()), (32, 0));
        force_rescan(&db12, &f12)?;
        let r12_2 = sync_grokbuild_usage_from_roots(&db12, std::slice::from_ref(&s12))?;
        assert_eq!(
            (r12_2.imported, r12_2.skipped, r12_2.errors.len()),
            (0, 32, 0)
        );
    }
}
