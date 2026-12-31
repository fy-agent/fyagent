{
    // 10) Pass-31 P1 #10：迁移存活真实模型回退行前对称消解竞争稳定认领方（覆盖正反序 × 直接消解 / 存活回滚 / 平局后立即剪枝）：
    for p_first in [true, false] {
        for post_tie_mode in ["live_resolve", "live_rollback", "prune_then_resolve"] {
            let tag10 = format!("p31-10-live-fb-tie-pf{p_first}-{post_tie_mode}");
            let (s10, f10) = make_session_file(&tag10);
            let db10 = Database::memory()?;
            let m10 = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 10));
            let pm10 = grok_turn_line(ts_iso, Some("p10"), single_model_usage("M", 40, 10));
            let qm10 = grok_turn_line(ts_iso, Some("q10"), single_model_usage("M", 40, 10));
            let m20 = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 20));

            fs::write(&f10, format!("{m10}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?.imported,
                1
            );

            let tie10 = if p_first {
                format!("{pm10}\n{qm10}\n")
            } else {
                format!("{qm10}\n{pm10}\n")
            };
            force_rescan(&db10, &f10)?;
            fs::write(&f10, &tie10).unwrap();
            let r10_tie = sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?;
            assert_eq!((r10_tie.imported, r10_tie.errors.len()), (0, 1));

            if post_tie_mode == "prune_then_resolve" {
                assert_eq!(db10.rollup_and_prune(30)?, 1);
            }
            if post_tie_mode == "live_rollback" {
                force_rescan(&db10, &f10)?;
                fs::write(&f10, format!("{m10}\n")).unwrap();
                let r10_rb =
                    sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?;
                assert_eq!((r10_rb.imported, r10_rb.errors.len()), (0, 1));
                assert!(
                    r10_rb.errors[0].contains("尚未经原组正面对账消解"),
                    "unexpected warning: {}",
                    r10_rb.errors[0]
                );
                let sum10 =
                    db10.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!((sum10.total_requests, sum10.total_output_tokens), (1, 10));
            } else {
                force_rescan(&db10, &f10)?;
                fs::write(&f10, format!("{pm10}\n{m20}\n")).unwrap();
                let r10_res =
                    sync_grokbuild_usage_from_roots(&db10, std::slice::from_ref(&s10))?;
                // `q10` 仍被省略，因此既定待核验告警持续保留，但正反序均对称收敛至 2 / 30（绝不出现 3 / 40）；
                // 存活模式下 `pm10` 迁移原存活行（+1）且 `m20` 新增（+1）共 2，剪枝模式下 `pm10` 认领归档边界（+0）共 1
                let expected_imported = if post_tie_mode == "prune_then_resolve" {
                    1
                } else {
                    2
                };
                assert_eq!(
                    (r10_res.imported, r10_res.errors.len()),
                    (expected_imported, 1)
                );
                assert!(
                    r10_res.errors[0].contains("尚未经原组正面对账消解"),
                    "unexpected warning: {}",
                    r10_res.errors[0]
                );
                let sum10 =
                    db10.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!((sum10.total_requests, sum10.total_output_tokens), (2, 30));
            }
        }
    }

    // 11) Pass-31 P1 #11：在 1B-b 消费真实模型否决证据前先行消解稳定认领方竞争：
    //     `M(40/10) -> prune -> [M(40/10), U(40/10)] -> [p:M(40/10), q:M(40/10)] -> [p:M(40/10), q:M(40/20)]`
    //     正反初始序均先对称保持 `2 / 20` 告警，并在 `q` 更新为 `40/20` 后一致收敛为 `2 / 30`（零告警）！
    for p_first in [true, false] {
        let tag11 = format!("p31-11-veto-contention-pf{p_first}");
        let (s11, f11) = make_session_file(&tag11);
        let db11 = Database::memory()?;
        let m10 = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 10));
        let u10 = grok_turn_line(ts_iso, None, top_unk(40, 10));
        let pm10 = grok_turn_line(ts_iso, Some("p11"), single_model_usage("M", 40, 10));
        let qm10 = grok_turn_line(ts_iso, Some("q11"), single_model_usage("M", 40, 10));
        let qm20 = grok_turn_line(ts_iso, Some("q11"), single_model_usage("M", 40, 20));

        fs::write(&f11, format!("{m10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db11, std::slice::from_ref(&s11))?;
        assert_eq!(db11.rollup_and_prune(30)?, 1);

        force_rescan(&db11, &f11)?;
        fs::write(&f11, format!("{m10}\n{u10}\n")).unwrap();
        let r11_2 = sync_grokbuild_usage_from_roots(&db11, std::slice::from_ref(&s11))?;
        assert_eq!((r11_2.imported, r11_2.errors.len()), (1, 0));

        let tie11 = if p_first {
            format!("{pm10}\n{qm10}\n")
        } else {
            format!("{qm10}\n{pm10}\n")
        };
        force_rescan(&db11, &f11)?;
        fs::write(&f11, &tie11).unwrap();
        let r11_tie = sync_grokbuild_usage_from_roots(&db11, std::slice::from_ref(&s11))?;
        assert_eq!((r11_tie.imported, r11_tie.errors.len()), (0, 1));
        let sum11_tie = db11.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum11_tie.total_requests, sum11_tie.total_output_tokens),
            (2, 20)
        );

        let res11 = if p_first {
            format!("{pm10}\n{qm20}\n")
        } else {
            format!("{qm20}\n{pm10}\n")
        };
        force_rescan(&db11, &f11)?;
        fs::write(&f11, &res11).unwrap();
        let r11_res = sync_grokbuild_usage_from_roots(&db11, std::slice::from_ref(&s11))?;
        assert_eq!((r11_res.imported, r11_res.errors.len()), (1, 0));
        let sum11_res = db11.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum11_res.total_requests, sum11_res.total_output_tokens),
            (2, 30)
        );
    }

    // 12) Pass-31 P1 #12：1B-b 否决器、1C 匹配器与 1D 竞争归档检查对关联所有者严格对齐「仅无 ID 可认领」资格：
    {
        // 12a: 已剪枝关联所有者 `p:M(40/10)` 仅否决无 ID `M(40/10)`，稳定 `q:M(40/10)` 唯一升级 `U(40/10)`（正反序均 `2 / 20`）！
        for q_first in [true, false] {
            let tag12a = format!("p31-12a-arch-linked-elig-qf{q_first}");
            let (s12a, f12a) = make_session_file(&tag12a);
            let db12a = Database::memory()?;
            let m10 = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 10));
            let pm10 = grok_turn_line(ts_iso, Some("p12"), single_model_usage("M", 40, 10));
            let qm10 = grok_turn_line(ts_iso, Some("q12"), single_model_usage("M", 40, 10));
            let u10 = grok_turn_line(ts_iso, None, top_unk(40, 10));

            fs::write(&f12a, format!("{m10}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db12a, std::slice::from_ref(&s12a))?;
            force_rescan(&db12a, &f12a)?;
            fs::write(&f12a, format!("{pm10}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db12a, std::slice::from_ref(&s12a))?;
            assert_eq!(db12a.rollup_and_prune(30)?, 1);

            force_rescan(&db12a, &f12a)?;
            fs::write(&f12a, format!("{pm10}\n{u10}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db12a, std::slice::from_ref(&s12a))?.imported,
                1
            );

            let fin12a = if q_first {
                format!("{qm10}\n{m10}\n")
            } else {
                format!("{m10}\n{qm10}\n")
            };
            force_rescan(&db12a, &f12a)?;
            fs::write(&f12a, &fin12a).unwrap();
            let r12a = sync_grokbuild_usage_from_roots(&db12a, std::slice::from_ref(&s12a))?;
            assert_eq!((r12a.imported, r12a.errors.len()), (1, 0));
            let sum12a = db12a.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum12a.total_requests, sum12a.total_output_tokens), (2, 20));
        }

        // 12b: 存活关联所有者 `p:M(40/10)` 否决无 ID `M(40/10)`，使 `[M(40/10), q:R(40/10)]` 中仅 `q:R` 升级 `U(40/10)`（正反序均 `2 / 20`）！
        for q_first in [true, false] {
            let tag12b = format!("p31-12b-live-linked-elig-qf{q_first}");
            let (s12b, f12b) = make_session_file(&tag12b);
            let db12b = Database::memory()?;
            let m10 = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 10));
            let pm10 = grok_turn_line(ts_iso, Some("p12b"), single_model_usage("M", 40, 10));
            let qr10 = grok_turn_line(ts_iso, Some("q12b"), single_model_usage("R", 40, 10));
            let u10 = grok_turn_line(ts_iso, None, top_unk(40, 10));

            fs::write(&f12b, format!("{m10}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db12b, std::slice::from_ref(&s12b))?;
            force_rescan(&db12b, &f12b)?;
            fs::write(&f12b, format!("{pm10}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db12b, std::slice::from_ref(&s12b))?;
            force_rescan(&db12b, &f12b)?;
            fs::write(&f12b, format!("{pm10}\n{u10}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db12b, std::slice::from_ref(&s12b))?;

            let fin12b = if q_first {
                format!("{qr10}\n{m10}\n")
            } else {
                format!("{m10}\n{qr10}\n")
            };
            force_rescan(&db12b, &f12b)?;
            fs::write(&f12b, &fin12b).unwrap();
            let r12b = sync_grokbuild_usage_from_roots(&db12b, std::slice::from_ref(&s12b))?;
            // `m10` 与存活关联所有者 `pm10` 计数相同（跳过 +0），仅 `qr10` 升级存活 `u10`（+1）
            assert_eq!((r12b.imported, r12b.errors.len()), (1, 0));
            let sum12b = db12b.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum12b.total_requests, sum12b.total_output_tokens), (2, 20));
        }

        // 12c: 1D 竞争归档检查：已剪枝关联所有者 `p:M(40/10)` 不阻断稳定 `q:M(40/20)` 单例升级 `U(40/10)`（`2 / 30`）！
        let (s12c, f12c) = make_session_file("p31-12c-1d-arch-linked-elig");
        let db12c = Database::memory()?;
        let m10 = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 10));
        let pm10 = grok_turn_line(ts_iso, Some("p12c"), single_model_usage("M", 40, 10));
        let qm20 = grok_turn_line(ts_iso, Some("q12c"), single_model_usage("M", 40, 20));
        let u10 = grok_turn_line(ts_iso, None, top_unk(40, 10));
        fs::write(&f12c, format!("{m10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db12c, std::slice::from_ref(&s12c))?;
        force_rescan(&db12c, &f12c)?;
        fs::write(&f12c, format!("{pm10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db12c, std::slice::from_ref(&s12c))?;
        assert_eq!(db12c.rollup_and_prune(30)?, 1);
        force_rescan(&db12c, &f12c)?;
        fs::write(&f12c, format!("{pm10}\n{u10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db12c, std::slice::from_ref(&s12c))?;
        force_rescan(&db12c, &f12c)?;
        fs::write(&f12c, format!("{qm20}\n")).unwrap();
        let r12c = sync_grokbuild_usage_from_roots(&db12c, std::slice::from_ref(&s12c))?;
        assert_eq!((r12c.imported, r12c.errors.len()), (1, 0));
        let sum12c = db12c.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum12c.total_requests, sum12c.total_output_tokens), (2, 30));
    }

    // 13) Pass-31 P1 #13：Phase 2E 回滚赋予有限原始归档聚合（100/215）优先于部分子模型和（40/15）的认领权：
    //     `U(100/215) -> prune -> p:M(40/15) -> [U(40/15), U(100/215)]`（正反序均恒为 `2 / 230`）！
    for rev13 in [false, true] {
        let tag13 = format!("p31-13-origin-agg-rollback-rv{rev13}");
        let (s13, f13) = make_session_file(&tag13);
        let db13 = Database::memory()?;
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let pm15 = grok_turn_line(ts_iso, Some("p13"), single_model_usage("M", 40, 15));
        let u15 = grok_turn_line(ts_iso, None, top_unk(40, 15));

        fs::write(&f13, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?;
        assert_eq!(db13.rollup_and_prune(30)?, 1);

        force_rescan(&db13, &f13)?;
        fs::write(&f13, format!("{pm15}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?.imported,
            0
        );

        let rb13 = if rev13 {
            format!("{u215}\n{u15}\n")
        } else {
            format!("{u15}\n{u215}\n")
        };
        force_rescan(&db13, &f13)?;
        fs::write(&f13, &rb13).unwrap();
        let r13 = sync_grokbuild_usage_from_roots(&db13, std::slice::from_ref(&s13))?;
        assert_eq!((r13.imported, r13.errors.len()), (1, 0));
        let sum13 = db13.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum13.total_requests, sum13.total_output_tokens), (2, 230));
    }

    // 14) Pass-31 P2 #14：无可行子集与零精确子集两个出口同样不把超预算不可能模型卷入争议：
    {
        // 14a (empty-feasible with retained child): `p:U(100/215) -> prune -> p:M(40/15) -> p:X(61/201)` -> `2 / 416` 零告警！
        let (s14a, f14a) = make_session_file("p31-14a-empty-feasible-retained");
        let db14a = Database::memory()?;
        let pu215 = grok_turn_line(ts_iso, Some("p14a"), top_unk(100, 215));
        let pm15 = grok_turn_line(ts_iso, Some("p14a"), single_model_usage("M", 40, 15));
        let px201 = grok_turn_line(ts_iso, Some("p14a"), single_model_usage("X", 61, 201));
        fs::write(&f14a, format!("{pu215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db14a, std::slice::from_ref(&s14a))?;
        assert_eq!(db14a.rollup_and_prune(30)?, 1);
        force_rescan(&db14a, &f14a)?;
        fs::write(&f14a, format!("{pm15}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db14a, std::slice::from_ref(&s14a))?;
        force_rescan(&db14a, &f14a)?;
        fs::write(&f14a, format!("{px201}\n")).unwrap();
        let r14a = sync_grokbuild_usage_from_roots(&db14a, std::slice::from_ref(&s14a))?;
        assert_eq!((r14a.imported, r14a.errors.len()), (1, 0));
        let sum14a = db14a.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum14a.total_requests, sum14a.total_output_tokens),
            (2, 416)
        );

        // 14b (zero exact subset): `p:U(40/10) -> prune -> p:{M(30/8), N(30/8), X(60/200)}` -> 仅 M/N 争议，X 正常入账（`2 / 210` + 告警，起源未退役）！
        let tag14b = "p31-14b-zero-solution-plus-fresh";
        let sid14b = format!("sid-{tag14b}");
        let (s14b, f14b) = make_session_file(tag14b);
        let db14b = Database::memory()?;
        let pu10 = grok_turn_line(ts_iso, Some("p14b"), top_unk(40, 10));
        let p_mnx = grok_turn_line(
            ts_iso,
            Some("p14b"),
            serde_json::json!({
                "inputTokens": 120,
                "outputTokens": 216,
                "cachedReadTokens": 0,
                "modelUsage": {
                    "M": { "inputTokens": 30, "outputTokens": 8, "cachedReadTokens": 0 },
                    "N": { "inputTokens": 30, "outputTokens": 8, "cachedReadTokens": 0 },
                    "X": { "inputTokens": 60, "outputTokens": 200, "cachedReadTokens": 0 }
                }
            }),
        );
        fs::write(&f14b, format!("{pu10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db14b, std::slice::from_ref(&s14b))?;
        assert_eq!(db14b.rollup_and_prune(30)?, 1);
        force_rescan(&db14b, &f14b)?;
        fs::write(&f14b, format!("{p_mnx}\n")).unwrap();
        let r14b = sync_grokbuild_usage_from_roots(&db14b, std::slice::from_ref(&s14b))?;
        assert_eq!((r14b.imported, r14b.errors.len()), (1, 1));
        let sum14b = db14b.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum14b.total_requests, sum14b.total_output_tokens),
            (2, 210)
        );
        let conn14b = lock_conn!(db14b.conn);
        assert!(is_unretired_archived_unknown_on_conn(
            &conn14b,
            &format!("grok_session:{sid14b}:p14b:unknown")
        )?);
    }

    // 15) Pass-31 P2 #15：Phase 2G 不将无 ID 事件内已知净新兄弟（X）重分类为 Ambiguous，且强制复扫与平局消解均保持精确：
    for prune_x15 in [false, true] {
        let tag15 = format!("p31-15-idless-fresh-sib-pr{prune_x15}");
        let (s15, f15) = make_session_file(&tag15);
        let db15 = Database::memory()?;
        let u10 = grok_turn_line(ts_iso, None, top_unk(40, 10));
        let build_idl15 = |m2_out: u64| -> String {
            grok_turn_line(
                ts_iso,
                None,
                serde_json::json!({
                    "inputTokens": 140,
                    "outputTokens": 210 + m2_out,
                    "cachedReadTokens": 0,
                    "modelUsage": {
                        "M1": { "inputTokens": 40, "outputTokens": 10, "cachedReadTokens": 0 },
                        "M2": { "inputTokens": 40, "outputTokens": m2_out, "cachedReadTokens": 0 },
                        "X": { "inputTokens": 60, "outputTokens": 200, "cachedReadTokens": 0 }
                    }
                }),
            )
        };
        fs::write(&f15, format!("{u10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db15, std::slice::from_ref(&s15))?;
        assert_eq!(db15.rollup_and_prune(30)?, 1);

        force_rescan(&db15, &f15)?;
        fs::write(&f15, format!("{}\n", build_idl15(10))).unwrap();
        let r15_1 = sync_grokbuild_usage_from_roots(&db15, std::slice::from_ref(&s15))?;
        assert_eq!((r15_1.imported, r15_1.errors.len()), (1, 1));
        let sum15_1 = db15.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum15_1.total_requests, sum15_1.total_output_tokens),
            (2, 210)
        );
        if prune_x15 {
            assert_eq!(db15.rollup_and_prune(30)?, 1);
        }

        // 强制未变重读 -> 仍维持 2 / 210 + 争议告警！
        force_rescan(&db15, &f15)?;
        let r15_2 = sync_grokbuild_usage_from_roots(&db15, std::slice::from_ref(&s15))?;
        assert_eq!((r15_2.imported, r15_2.errors.len()), (0, 1));
        let sum15_2 = db15.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum15_2.total_requests, sum15_2.total_output_tokens),
            (2, 210)
        );

        // 将 M2 改为 40/20 消解争议 -> M1 认领 U(40/10)，M2 入账 40/20，总额 3 / 230 且告警清零！
        force_rescan(&db15, &f15)?;
        fs::write(&f15, format!("{}\n", build_idl15(20))).unwrap();
        let r15_3 = sync_grokbuild_usage_from_roots(&db15, std::slice::from_ref(&s15))?;
        assert_eq!((r15_3.imported, r15_3.errors.len()), (1, 0));
        let sum15_3 = db15.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum15_3.total_requests, sum15_3.total_output_tokens),
            (3, 230)
        );
    }

    // 16) Pass-31 P2 #16：安装新指纹覆盖标记时迁移/合并单 prompt 旧兼容命名空间下的保留子模型，且不串读嵌套 `\n` 子键：
    {
        let tag16 = "p31-16-legacy-prompt-child-migration";
        let sid16 = format!("sid-{tag16}");
        let (s16, f16) = make_session_file(tag16);
        let db16 = Database::memory()?;
        let pn200 = grok_turn_line(ts_iso, Some("p16"), single_model_usage("N", 60, 200));
        let px15 = grok_turn_line(ts_iso, Some("p16"), single_model_usage("X", 40, 15));
        let fp16 = grok_event_fallback_fingerprint(&sid16, &parse_grok_usage_events(&pn200)[0]);
        let ts_ep16 = chrono::DateTime::parse_from_rfc3339(ts_iso)
            .unwrap()
            .timestamp();
        let day16 = chrono::DateTime::from_timestamp(ts_ep16, 0)
            .unwrap()
            .format("%Y-%m-%d")
            .to_string();
        {
            let conn = lock_conn!(db16.conn);
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, ?3, 1)",
                rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, &sid16, GROK_STABLE_KEY_MARKER_VERSION],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_count, success_count,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, avg_latency_ms
                 ) VALUES (?1, 'grokbuild', '_grok_session', 'unknown', 1, 1, 100, 215, 0, 0, '0', 0)",
                [&day16],
            )?;
            let m_req = format!("grok_session:{sid16}:p16:M");
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1)",
                rusqlite::params![
                    format!("grok_session:{sid16}:p16:unknown"),
                    &m_req
                ],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1)",
                rusqlite::params![
                    &m_req,
                    format!("grok_session_semantic:{fp16}:M\x1f40:15:0")
                ],
            )?;
            let legacy_p_key = format!("grok_session:{sid16}:p16");
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, ?3, 1)",
                rusqlite::params![
                    GROK_ARCHIVED_UNK_COVERED_SOURCE,
                    &legacy_p_key,
                    format!("{fp16}\x1f100:215:0")
                ],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, '40:15:0', 1)",
                rusqlite::params![
                    GROK_ARCHIVED_UNK_COVERED_SOURCE,
                    format!("child:{legacy_p_key}\n{m_req}")
                ],
            )?;
        }

        fs::write(&f16, format!("{pn200}\n")).unwrap();
        let r16_n = sync_grokbuild_usage_from_roots(&db16, std::slice::from_ref(&s16))?;
        assert_eq!((r16_n.imported, r16_n.errors.len()), (0, 0));
        let sum16_n = db16.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum16_n.total_requests, sum16_n.total_output_tokens),
            (1, 215)
        );

        // 旧 M(40/15) + 新 N(60/200) 已耗尽 100/215 预算，后续 X(40/15) 必须作为净新计费为 `2 / 230`！
        force_rescan(&db16, &f16)?;
        fs::write(&f16, format!("{px15}\n")).unwrap();
        let r16_x = sync_grokbuild_usage_from_roots(&db16, std::slice::from_ref(&s16))?;
        assert_eq!((r16_x.imported, r16_x.errors.len()), (1, 0));
        let sum16_x = db16.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum16_x.total_requests, sum16_x.total_output_tokens),
            (2, 230)
        );
    }

    // 17–20) Pass-31 P2 #17/#18/#19/#20 复杂度与分区不变量联合验证：
    {
        // #17: E=16 等计数无 ID `M(40/10)` 在同一时间戳下存活重扫 + 剪枝后重扫（预计算 cap2 基数，零集合重克隆）
        let (s17, f17) = make_session_file("p31-17-e16-equal-counter-replay");
        let db17 = Database::memory()?;
        let eq_lines17: Vec<String> = (0..16)
            .map(|_| grok_turn_line(ts_iso, None, single_model_usage("M", 40, 10)))
            .collect();
        fs::write(&f17, eq_lines17.join("\n") + "\n").unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17, std::slice::from_ref(&s17))?.imported,
            16
        );
        force_rescan(&db17, &f17)?;
        let r17_live = sync_grokbuild_usage_from_roots(&db17, std::slice::from_ref(&s17))?;
        assert_eq!(
            (r17_live.imported, r17_live.skipped, r17_live.errors.len()),
            (0, 16, 0)
        );
        assert_eq!(db17.rollup_and_prune(30)?, 16);
        force_rescan(&db17, &f17)?;
        let r17_pruned = sync_grokbuild_usage_from_roots(&db17, std::slice::from_ref(&s17))?;
        assert_eq!(
            (
                r17_pruned.imported,
                r17_pruned.skipped,
                r17_pruned.errors.len()
            ),
            (0, 16, 0)
        );

        // #18: E=16 异计数无 ID `M` + 1 条无关存活 `U(999/999)` 同时间戳混合否决重放（覆盖存活 M 与剪枝 M 两种变体）
        for prune_m18 in [false, true] {
            let (s18, f18) =
                make_session_file(&format!("p31-18-mixed-veto-replay-pr{prune_m18}"));
            let db18 = Database::memory()?;
            let m_lines18: Vec<String> = (0..16u64)
                .map(|e| grok_turn_line(ts_iso, None, single_model_usage("M", 10 + e, 20 + e)))
                .collect();
            let u_extra18 = grok_turn_line(ts_iso, None, top_unk(999, 999));
            if prune_m18 {
                fs::write(&f18, m_lines18.join("\n") + "\n").unwrap();
                let _ = sync_grokbuild_usage_from_roots(&db18, std::slice::from_ref(&s18))?;
                assert_eq!(db18.rollup_and_prune(30)?, 16);
            }
            let mut with_u18 = m_lines18.clone();
            with_u18.push(u_extra18);
            force_rescan(&db18, &f18)?;
            fs::write(&f18, with_u18.join("\n") + "\n").unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db18, std::slice::from_ref(&s18))?;

            let mut rev_m18 = m_lines18;
            rev_m18.reverse();
            force_rescan(&db18, &f18)?;
            fs::write(&f18, rev_m18.join("\n") + "\n").unwrap();
            let r18 = sync_grokbuild_usage_from_roots(&db18, std::slice::from_ref(&s18))?;
            assert_eq!((r18.imported, r18.skipped, r18.errors.len()), (0, 16, 0));
            let sum18 = db18.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(sum18.total_requests, 17);
        }

        // #19: 同指纹 E=16 异模型生成式存活回退在晋升扫描中单次分区加载（通过 authorizer 实测 `proxy_request_logs` SELECT 准备次数 << E^2）
        let tag19 = "p31-19-partitioned-generated-live";
        let sid19 = format!("sid-{tag19}");
        let (s19, f19) = make_session_file(tag19);
        let db19 = Database::memory()?;
        let mut idl19 = Vec::new();
        let mut st19 = Vec::new();
        for e in 0..16u64 {
            let m = format!("MG{e:02}");
            idl19.push(grok_turn_line(
                ts_iso,
                None,
                single_model_usage(&m, 10 + e, 20 + e),
            ));
            st19.push(grok_turn_line(
                ts_iso,
                Some(&format!("pg-{e:02}")),
                single_model_usage(&m, 10 + e, 20 + e),
            ));
        }
        fs::write(&f19, idl19.join("\n") + "\n").unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db19, std::slice::from_ref(&s19))?.imported,
            16
        );
        {
            let fp19 =
                grok_event_fallback_fingerprint(&sid19, &parse_grok_usage_events(&idl19[0])[0]);
            let conn = lock_conn!(db19.conn);
            let mut cache19: GrokPartitionedLiveFbCache = HashMap::new();
            for e in 0..16u64 {
                let m = format!("MG{e:02}");
                let rows = get_grok_live_fallback_group_cached(
                    &conn,
                    &mut cache19,
                    &sid19,
                    &fp19,
                    &m,
                )?;
                assert_eq!(rows.len(), 1);
            }
            assert_eq!(cache19.len(), 1);
        }
        force_rescan(&db19, &f19)?;
        fs::write(&f19, st19.join("\n") + "\n").unwrap();
        let r19 = sync_grokbuild_usage_from_roots(&db19, std::slice::from_ref(&s19))?;
        assert_eq!((r19.imported, r19.errors.len()), (16, 0));

        // #20: 前置插入 E=16 条新同模型异计数行 + 逆序既有 E=16 后缀：
        //      1) 直接实测 `finish_joint_fallback_group` 排名候选生成次数为 `O(E)`（`<= 2 * E = 32`，远低于旧 `E*(3E-1)/2 = 376`）；
        //      2) 端到端验证既有后缀全部保留原始 `request_id` 与计数，新增前缀获配 `#16..#31`！
        let e20 = 16u32;
        let all_live20: Vec<(String, u32, u32, u32)> = (0..e20)
            .map(|r| {
                let id = if r == 0 {
                    "grok_session:s20:fallback:fp:M".to_string()
                } else {
                    format!("grok_session:s20:fallback:fp#{r}:M")
                };
                (id, 10 + r, 20 + r, 0)
            })
            .collect();
        let used_live20: HashSet<String> =
            all_live20.iter().map(|(id, ..)| id.clone()).collect();
        let rem_items20: Vec<FallbackGroupItem> = (0..e20)
            .map(|r| FallbackGroupItem {
                item_idx: r as usize,
                has_entry_id: false,
                positional_id: if r == 0 {
                    "grok_session:s20:fallback:fp:M".to_string()
                } else {
                    format!("grok_session:s20:fallback:fp#{r}:M")
                },
                input_tokens: 500 + r,
                output_tokens: 600 + r,
                cache_read_tokens: 0,
            })
            .collect();
        let rank_probes20 = std::cell::Cell::new(0usize);
        let assigned20 = finish_joint_fallback_group(
            &rem_items20,
            &all_live20,
            &used_live20,
            &[],
            false,
            |r| {
                rank_probes20.set(rank_probes20.get() + 1);
                format!("grok_session:s20:fallback:fp#{r}:M")
            },
        );
        assert_eq!(assigned20.len(), e20 as usize);
        assert!(
            rank_probes20.get() <= (2 * e20 as usize),
            "expected O(E) rank probes <= {}, got {}",
            2 * e20,
            rank_probes20.get()
        );

        let (s20, f20) = make_session_file("p31-20-prepend-reversed-suffix");
        let db20 = Database::memory()?;
        let orig20: Vec<String> = (0..16u64)
            .map(|e| grok_turn_line(ts_iso, None, single_model_usage("M", 10 + e, 20 + e)))
            .collect();
        fs::write(&f20, orig20.join("\n") + "\n").unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db20, std::slice::from_ref(&s20))?.imported,
            16
        );
        let before_rows20: BTreeMap<String, (i64, i64)> = {
            let conn = lock_conn!(db20.conn);
            let mut stmt = conn.prepare(
                "SELECT request_id, input_tokens, output_tokens FROM proxy_request_logs ORDER BY request_id",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))?
                .collect::<Result<BTreeMap<_, _>, _>>()?;
            rows
        };
        assert_eq!(before_rows20.len(), 16);

        let mut prepended20: Vec<String> = (0..16u64)
            .map(|e| grok_turn_line(ts_iso, None, single_model_usage("M", 500 + e, 600 + e)))
            .collect();
        let mut rev_suffix20 = orig20;
        rev_suffix20.reverse();
        prepended20.extend(rev_suffix20);

        force_rescan(&db20, &f20)?;
        fs::write(&f20, prepended20.join("\n") + "\n").unwrap();
        let r20 = sync_grokbuild_usage_from_roots(&db20, std::slice::from_ref(&s20))?;
        assert_eq!((r20.imported, r20.skipped, r20.errors.len()), (16, 16, 0));
        let after_rows20: BTreeMap<String, (i64, i64)> = {
            let conn = lock_conn!(db20.conn);
            let mut stmt = conn.prepare(
                "SELECT request_id, input_tokens, output_tokens FROM proxy_request_logs ORDER BY request_id",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?))))?
                .collect::<Result<BTreeMap<_, _>, _>>()?;
            rows
        };
        assert_eq!(after_rows20.len(), 32);
        for (orig_id, orig_io) in &before_rows20 {
            assert_eq!(
                after_rows20.get(orig_id),
                Some(orig_io),
                "preserved exact identity failed for {orig_id}"
            );
        }
    }
}
