{
    // 11) Pass-17 P1 #5：含冒号稳定 `(prompt_id, model)` 对在 Phase 0 前单射编码与历史模型校验（同快照、双向先后到达与剪枝边界均须为 2 / 210）！
    {
        let p_a_vm10 =
            grok_turn_line(ts_iso, Some("a"), single_model_usage("vendor:M", 100, 10));
        let p_av_m200 =
            grok_turn_line(ts_iso, Some("a:vendor"), single_model_usage("M", 100, 200));
        let p_lit_m400 = grok_turn_line(
            ts_iso,
            Some("p~a%3Avendor"),
            single_model_usage("M", 100, 400),
        );

        // 同快照同时到达（含字面量 `p~a%3Avendor` 碰撞负控）
        let (s17_5a, f17_5a) = make_session_file("p17-5-same");
        let db17_5a = Database::memory()?;
        fs::write(&f17_5a, format!("{p_a_vm10}\n{p_av_m200}\n{p_lit_m400}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_5a, std::slice::from_ref(&s17_5a))?.imported,
            3
        );
        assert_eq!(db17_5a.rollup_and_prune(30)?, 3);
        force_rescan(&db17_5a, &f17_5a)?;
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_5a, std::slice::from_ref(&s17_5a))?.imported,
            0
        );
        let sum17_5a = db17_5a.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum17_5a.total_requests, sum17_5a.total_output_tokens),
            (3, 610)
        );

        // 双向先后到达并跨越剪枝边界
        for (order_tag, first_line, second_line) in [
            ("a-then-av", &p_a_vm10, &p_av_m200),
            ("av-then-a", &p_av_m200, &p_a_vm10),
        ] {
            let (s_ord, f_ord) = make_session_file(&format!("p17-5-{order_tag}"));
            let db_ord = Database::memory()?;
            fs::write(&f_ord, format!("{first_line}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db_ord, std::slice::from_ref(&s_ord))?
                    .imported,
                1
            );
            assert_eq!(db_ord.rollup_and_prune(30)?, 1);
            force_rescan(&db_ord, &f_ord)?;
            fs::write(&f_ord, format!("{second_line}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db_ord, std::slice::from_ref(&s_ord))?
                    .imported,
                1,
                "Pass-17 P1 #5 ({order_tag}): 剪枝后另一含冒号组合不得被误判为已归档"
            );
            let sum_ord =
                db_ord.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum_ord.total_requests, sum_ord.total_output_tokens),
                (2, 210)
            );
        }

        // 升级前历史未转义 `grok_session:sid:a:vendor:M`（model = "M"）兼容规范化：
        // 重扫 `a:vendor` + `M` 幂等跳过，随后扫描 `a` + `vendor:M` 正常入账（2 / 210）！
        let (s_leg, f_leg) = make_session_file("p17-5-leg");
        let db_leg = Database::memory()?;
        lock_conn!(db_leg.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES (
                'grok_session:sid-p17-5-leg:a:vendor:M', '_grok_session', 'grokbuild', 'M', 'M',
                100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'grok_session', 'sid-p17-5-leg'
            )",
            [ts_epoch],
        )?;
        fs::write(&f_leg, format!("{p_a_vm10}\n{p_av_m200}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db_leg, std::slice::from_ref(&s_leg))?;
        let sum_leg = db_leg.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_leg.total_requests, sum_leg.total_output_tokens),
            (2, 210)
        );
    }

    // 12) Pass-18 P1 #1：升级前历史字面量 `p~x`（单独存活、升级前普通自指归档账本行、剪枝后多次重扫）
    //     以及链式冲突对 `grok_session:sid:a:vendor:M` + `grok_session:sid:p~a%3Avendor:M` 同时并存一次性迁移！
    {
        let p_px_m200 = grok_turn_line(ts_iso, Some("p~x"), single_model_usage("M", 100, 200));

        // 12a) 单独存活旧字面量 `grok_session:sid:p~x:M` -> 重扫幂等跳过，剪枝后再重扫两次仍为 1 / 200
        let (s18_1a, f18_1a) = make_session_file("p18-1-live-px");
        let db18_1a = Database::memory()?;
        lock_conn!(db18_1a.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES (
                'grok_session:sid-p18-1-live-px:p~x:M', '_grok_session', 'grokbuild', 'M', 'M',
                100, 200, 0, 0, 1, 1, 1, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'grok_session', 'sid-p18-1-live-px'
            )",
            [ts_epoch],
        )?;
        fs::write(&f18_1a, format!("{p_px_m200}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db18_1a, std::slice::from_ref(&s18_1a))?;
        let sum18_1a_live =
            db18_1a.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (
                sum18_1a_live.total_requests,
                sum18_1a_live.total_output_tokens
            ),
            (1, 200)
        );
        assert_eq!(db18_1a.rollup_and_prune(30)?, 1);
        for _ in 0..2 {
            force_rescan(&db18_1a, &f18_1a)?;
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db18_1a, std::slice::from_ref(&s18_1a))?
                    .imported,
                0
            );
        }
        let sum18_1a = db18_1a.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum18_1a.total_requests, sum18_1a.total_output_tokens),
            (1, 200)
        );

        // 12b) 升级前已剪枝普通稳定自指账本行 `grok_session:sid:p~x:M` -> 重扫两次均幂等跳过（0 新增）
        let (s18_1b, f18_1b) = make_session_file("p18-1-arch-px");
        let db18_1b = Database::memory()?;
        lock_conn!(db18_1b.conn).execute(
            "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES ('grok_session', 'grok_session:sid-p18-1-arch-px:p~x:M', 'grok_session:sid-p18-1-arch-px:p~x:M', 1)",
            [],
        )?;
        fs::write(&f18_1b, format!("{p_px_m200}\n")).unwrap();
        for _ in 0..2 {
            force_rescan(&db18_1b, &f18_1b)?;
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db18_1b, std::slice::from_ref(&s18_1b))?
                    .imported,
                0
            );
        }

        // 12c) 两个冲突旧身份 `a:vendor:M` (out=200) 与 `p~a%3Avendor:M` (out=400) 同时预置（检验两阶段无顺序冲突重命名）
        let (s18_1c, f18_1c) = make_session_file("p18-1-chain");
        let db18_1c = Database::memory()?;
        for (req_id, out_tok) in [
            ("grok_session:sid-p18-1-chain:a:vendor:M", 200i64),
            ("grok_session:sid-p18-1-chain:p~a%3Avendor:M", 400i64),
        ] {
            lock_conn!(db18_1c.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (
                    ?1, '_grok_session', 'grokbuild', 'M', 'M',
                    100, ?2, 0, 0, 1, 1, 1, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', 'sid-p18-1-chain'
                )",
                rusqlite::params![req_id, out_tok, ts_epoch],
            )?;
        }
        let p_a_vm10 =
            grok_turn_line(ts_iso, Some("a"), single_model_usage("vendor:M", 100, 10));
        let p_av_m200 =
            grok_turn_line(ts_iso, Some("a:vendor"), single_model_usage("M", 100, 200));
        let p_lit_m400 = grok_turn_line(
            ts_iso,
            Some("p~a%3Avendor"),
            single_model_usage("M", 100, 400),
        );
        fs::write(&f18_1c, format!("{p_a_vm10}\n{p_av_m200}\n{p_lit_m400}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db18_1c, std::slice::from_ref(&s18_1c))?;
        let sum18_1c_live =
            db18_1c.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (
                sum18_1c_live.total_requests,
                sum18_1c_live.total_output_tokens
            ),
            (3, 610)
        );
        assert_eq!(db18_1c.rollup_and_prune(30)?, 3);
        force_rescan(&db18_1c, &f18_1c)?;
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db18_1c, std::slice::from_ref(&s18_1c))?.imported,
            0
        );
        let sum18_1c = db18_1c.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum18_1c.total_requests, sum18_1c.total_output_tokens),
            (3, 610)
        );
    }

    // 13) Pass-18 P1 #2：首次同步前先行执行 `rollup_and_prune(30)` 保留 `grok_session_model:<model>` 证据，
    //     单独重放 `(a:vendor, M, 200)` 为 1/200、单独重放 `(a, vendor:M, 10)` 为 2/210；
    //     对升级前已丢失模型证据的多冒号历史自指键，两种重放均显式上报不确定性告警！
    {
        let p_a_vm10 =
            grok_turn_line(ts_iso, Some("a"), single_model_usage("vendor:M", 100, 10));
        let p_av_m200 =
            grok_turn_line(ts_iso, Some("a:vendor"), single_model_usage("M", 100, 200));

        for (case_tag, line_only, exp_imp, exp_req, exp_out) in [
            ("av-only", &p_av_m200, 0u32, 1u64, 200u64),
            ("a-vm-only", &p_a_vm10, 1u32, 2u64, 210u64),
        ] {
            let (s_pf, f_pf) = make_session_file(&format!("p18-2-prunefirst-{case_tag}"));
            let db_pf = Database::memory()?;
            let sid_pf = format!("sid-p18-2-prunefirst-{case_tag}");
            lock_conn!(db_pf.conn).execute(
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
                    format!("grok_session:{sid_pf}:a:vendor:M"),
                    ts_epoch,
                    &sid_pf
                ],
            )?;
            assert_eq!(db_pf.rollup_and_prune(30)?, 1);
            fs::write(&f_pf, format!("{line_only}\n")).unwrap();
            let res_pf = sync_grokbuild_usage_from_roots(&db_pf, std::slice::from_ref(&s_pf))?;
            assert_eq!(res_pf.imported, exp_imp, "Pass-18 P1 #2 ({case_tag})");
            assert_eq!(res_pf.errors.len(), 0);
            let sum_pf = db_pf.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum_pf.total_requests, sum_pf.total_output_tokens),
                (exp_req, exp_out)
            );
        }

        // 升级前已剪枝、缺失模型证据的多冒号历史自指键：两种解释均须显式报告不确定性告警，拒绝静默误吞或双算
        for (amb_tag, line_only) in [("amb-av", &p_av_m200), ("amb-avm", &p_a_vm10)] {
            let (s_amb, f_amb) = make_session_file(&format!("p18-2-{amb_tag}"));
            let db_amb = Database::memory()?;
            let self_key = format!("grok_session:sid-p18-2-{amb_tag}:a:vendor:M");
            lock_conn!(db_amb.conn).execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?1, 1)",
                [&self_key],
            )?;
            fs::write(&f_amb, format!("{line_only}\n")).unwrap();
            let res_amb =
                sync_grokbuild_usage_from_roots(&db_amb, std::slice::from_ref(&s_amb))?;
            assert_eq!(res_amb.imported, 0);
            assert_eq!(
                res_amb.errors.len(),
                1,
                "Pass-18 P1 #2 ({amb_tag}): 多冒号无模型自指键必须显式上报不确定性"
            );
        }
    }

    // 14) Pass-18 P1 #3：分两次扫描组装无 ID 多模型轮次（`N:(40,10) -> prune -> {N:(40,10), M:(60,200)}`），
    //     覆盖 M 存活与 M 剪枝两种剪枝位置下的 `[N:(40,10), U:(60,200)]` (3/410) 与聚合回滚 `[U:(100,210)]` (2/210)，
    //     以及非唯一历史轮次归属（双胞胎 `N:(40,10)`）下的不确定性告警！
    {
        let n_40_10 = grok_turn_line(ts_iso, None, single_model_usage("N", 40, 10));
        let split_nm = grok_turn_line(ts_iso, None, two_model_usage("N", 40, 10, "M", 60, 200));
        let u_60_200 = grok_turn_line(ts_iso, None, top_unk(60, 200));
        let u_100_210 = grok_turn_line(ts_iso, None, top_unk(100, 210));

        for prune_m in [false, true] {
            // 14a) 兄弟被认领控制组：`[N:(40,10), U:(60,200)]` -> 3 / 410, 0 告警
            let tag_sib = if prune_m { "pruned-m" } else { "live-m" };
            let (s_sib, f_sib) = make_session_file(&format!("p18-3-sib-{tag_sib}"));
            let db_sib = Database::memory()?;
            fs::write(&f_sib, format!("{n_40_10}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db_sib, std::slice::from_ref(&s_sib))?
                    .imported,
                1
            );
            assert_eq!(db_sib.rollup_and_prune(30)?, 1);

            force_rescan(&db_sib, &f_sib)?;
            fs::write(&f_sib, format!("{split_nm}\n")).unwrap();
            let r_split =
                sync_grokbuild_usage_from_roots(&db_sib, std::slice::from_ref(&s_sib))?;
            assert_eq!((r_split.imported, r_split.errors.len()), (1, 0));
            if prune_m {
                assert_eq!(db_sib.rollup_and_prune(30)?, 1);
            }

            force_rescan(&db_sib, &f_sib)?;
            fs::write(&f_sib, format!("{n_40_10}\n{u_60_200}\n")).unwrap();
            let r_final =
                sync_grokbuild_usage_from_roots(&db_sib, std::slice::from_ref(&s_sib))?;
            assert_eq!(
                (r_final.imported, r_final.errors.len()),
                (1, 0),
                "Pass-18 P1 #3 ({tag_sib}): 独立事件 U:(60,200) 绝不得被同轮次已认领 N 的兄弟 M 抑制"
            );
            let sum_sib =
                db_sib.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum_sib.total_requests, sum_sib.total_output_tokens),
                (3, 410)
            );

            // 14b) 聚合回滚控制组：`[U:(100,210)]` -> 2 / 210, 0 告警
            let (s_agg, f_agg) = make_session_file(&format!("p18-3-agg-{tag_sib}"));
            let db_agg = Database::memory()?;
            fs::write(&f_agg, format!("{n_40_10}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db_agg, std::slice::from_ref(&s_agg))?;
            assert_eq!(db_agg.rollup_and_prune(30)?, 1);
            force_rescan(&db_agg, &f_agg)?;
            fs::write(&f_agg, format!("{split_nm}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db_agg, std::slice::from_ref(&s_agg))?;
            if prune_m {
                assert_eq!(db_agg.rollup_and_prune(30)?, 1);
            }
            force_rescan(&db_agg, &f_agg)?;
            fs::write(&f_agg, format!("{u_100_210}\n")).unwrap();
            let r_agg = sync_grokbuild_usage_from_roots(&db_agg, std::slice::from_ref(&s_agg))?;
            assert_eq!((r_agg.imported, r_agg.errors.len()), (0, 0));
            let sum_agg =
                db_agg.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum_agg.total_requests, sum_agg.total_output_tokens),
                (2, 210)
            );
        }

        // 14c) 非唯一历史轮次归属（双胞胎 `[N:(40,10), N:(40,10)] -> prune -> [{N:(40,10), M:(60,200)}]`）必须上报不确定性告警
        let (s_tie, f_tie) = make_session_file("p18-3-tie");
        let db_tie = Database::memory()?;
        fs::write(&f_tie, format!("{n_40_10}\n{n_40_10}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_tie, std::slice::from_ref(&s_tie))?.imported,
            2
        );
        assert_eq!(db_tie.rollup_and_prune(30)?, 2);
        force_rescan(&db_tie, &f_tie)?;
        fs::write(&f_tie, format!("{split_nm}\n")).unwrap();
        let r_tie = sync_grokbuild_usage_from_roots(&db_tie, std::slice::from_ref(&s_tie))?;
        assert_eq!(
            (r_tie.imported, r_tie.errors.len()),
            (0, 1),
            "Pass-18 P1 #3: 双胞胎归档 N 归属不唯一时必须上报不确定性"
        );
        let sum_tie = db_tie.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_tie.total_requests, sum_tie.total_output_tokens),
            (2, 20)
        );
    }

    // 15) Pass-18 P2 #1 & Pass-19 P2 #2：升级前 `grok_ambiguity` 争议稳定身份迁移：
    //     - 无专属配对证据时（即使同会话存在无关 `M` 行），多冒号争议键必须隔离至 `grok_session_ambiguous:`，任一方向均不得静默误核销；
    //     - 具备专属权威模型证据时（方向 A: `model=M` 对应 `(a:vendor, M)`；方向 B: `model=vendor:M` 对应 `(a, vendor:M)`），
    //       错误对均被拒绝，正确对完整对账后正常核销告警！
    {
        let idless_m50 = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 50));
        let p_a_vm10 =
            grok_turn_line(ts_iso, Some("a"), single_model_usage("vendor:M", 100, 10));
        let p_av_m200 =
            grok_turn_line(ts_iso, Some("a:vendor"), single_model_usage("M", 100, 200));

        // 15a) 无专属配对证据（仅存在无关 `M=50` 行）：两个方向都不得静默误核销隔离后的争议！
        for (no_ev_tag, candidate_line) in [("noev-avm", &p_a_vm10), ("noev-av", &p_av_m200)] {
            let (s_ne, f_ne) = make_session_file(&format!("p19-5-{no_ev_tag}"));
            let db_ne = Database::memory()?;
            let sid_ne = format!("sid-p19-5-{no_ev_tag}");
            let parsed_m50 = parse_grok_usage_events(&idless_m50);
            let fp_ne = grok_event_fallback_fingerprint(&sid_ne, &parsed_m50[0]);
            let meta_ne = format!("{sid_ne}\n{}", f_ne.to_string_lossy());
            {
                let conn = lock_conn!(db_ne.conn);
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'M', 'M',
                        100, 50, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                    )",
                    rusqlite::params![
                        format!("grok_session:{sid_ne}:fallback:{fp_ne}:M"),
                        ts_epoch,
                        &sid_ne
                    ],
                )?;
                let spec_raw = crate::services::session_usage::GroupAmbiguitySpec {
                    required_total: 2,
                    required_real: 2,
                    required_stable: 1,
                }
                .encode();
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_ambiguity', ?1, ?2, ?3)",
                    rusqlite::params![&fp_ne, &meta_ne, spec_raw],
                )?;
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_ambiguity', ?1, ?2, 1)",
                    rusqlite::params![
                        format!("stable_id:{fp_ne}\ngrok_session:{sid_ne}:a:vendor:M"),
                        &meta_ne
                    ],
                )?;
            }
            fs::write(&f_ne, format!("{idless_m50}\n{candidate_line}\n")).unwrap();
            let r_ne = sync_grokbuild_usage_from_roots(&db_ne, std::slice::from_ref(&s_ne))?;
            assert_eq!(
                r_ne.errors.len(),
                1,
                "Pass-19 P2 #2 ({no_ev_tag}): 无专属证据时不得借无关会话模型猜测并核销多冒号争议"
            );
        }

        // 15b) 双向提供专属权威模型证据：错误对被拒绝（告警保留），正确对完整对账后核销告警！
        for (dir_tag, auth_model, wrong_line, right_line) in [
            ("dir-av", "M", &p_a_vm10, &p_av_m200),
            ("dir-avm", "vendor:M", &p_av_m200, &p_a_vm10),
        ] {
            let (s_disp, f_disp) = make_session_file(&format!("p19-5-{dir_tag}"));
            let db_disp = Database::memory()?;
            let sid_disp = format!("sid-p19-5-{dir_tag}");
            let parsed_m50 = parse_grok_usage_events(&idless_m50);
            let fp_disp = grok_event_fallback_fingerprint(&sid_disp, &parsed_m50[0]);
            let meta_disp = format!("{sid_disp}\n{}", f_disp.to_string_lossy());
            {
                let conn = lock_conn!(db_disp.conn);
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'M', 'M',
                        100, 50, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                    )",
                    rusqlite::params![
                        format!("grok_session:{sid_disp}:fallback:{fp_disp}:M"),
                        ts_epoch,
                        &sid_disp
                    ],
                )?;
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_session', ?1, ?2, 1)",
                    rusqlite::params![
                        format!("grok_session:{sid_disp}:a:vendor:M"),
                        format!("grok_session_model:{auth_model}")
                    ],
                )?;
                let spec_raw = crate::services::session_usage::GroupAmbiguitySpec {
                    required_total: 2,
                    required_real: 2,
                    required_stable: 1,
                }
                .encode();
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_ambiguity', ?1, ?2, ?3)",
                    rusqlite::params![&fp_disp, &meta_disp, spec_raw],
                )?;
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_ambiguity', ?1, ?2, 1)",
                    rusqlite::params![
                        format!("stable_id:{fp_disp}\ngrok_session:{sid_disp}:a:vendor:M"),
                        &meta_disp
                    ],
                )?;
            }

            fs::write(&f_disp, format!("{idless_m50}\n{wrong_line}\n")).unwrap();
            let r_wrong =
                sync_grokbuild_usage_from_roots(&db_disp, std::slice::from_ref(&s_disp))?;
            assert_eq!(
                r_wrong.errors.len(),
                1,
                "Pass-19 P2 #2 ({dir_tag}): 错误对不得冒名核销争议"
            );

            force_rescan(&db_disp, &f_disp)?;
            fs::write(
                &f_disp,
                format!("{idless_m50}\n{wrong_line}\n{right_line}\n"),
            )
            .unwrap();
            let r_right =
                sync_grokbuild_usage_from_roots(&db_disp, std::slice::from_ref(&s_disp))?;
            assert_eq!(
                r_right.errors.len(),
                0,
                "Pass-19 P2 #2 ({dir_tag}): 正确对回归后必须清除争议"
            );
        }
    }

    // 16) Pass-18 P2 #2：K 条既有精确稳定会话轮次 + F 条不同时间戳新追加无 ID 轮次的混合快照 `O(K + F)` 分桶对账！
    {
        let (s_kf, f_kf) = make_session_file("p18-5-kf");
        let db_kf = Database::memory()?;
        let mut lines_k = String::new();
        for i in 0..120u32 {
            let t = format!("2026-06-01T10:{:02}:{:02}.100Z", (i / 60) % 60, i % 60);
            lines_k.push_str(&grok_turn_line(
                &t,
                Some(&format!("stable-k-{i}")),
                single_model_usage("M", 100, 10 + i as u64),
            ));
            lines_k.push('\n');
        }
        fs::write(&f_kf, &lines_k).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_kf, std::slice::from_ref(&s_kf))?.imported,
            120
        );
        for j in 0..120u32 {
            let t = format!("2026-06-01T11:{:02}:{:02}.200Z", (j / 60) % 60, j % 60);
            lines_k.push_str(&grok_turn_line(
                &t,
                None,
                single_model_usage("N", 100, 20 + j as u64),
            ));
            lines_k.push('\n');
        }
        force_rescan(&db_kf, &f_kf)?;
        fs::write(&f_kf, &lines_k).unwrap();
        let r_kf = sync_grokbuild_usage_from_roots(&db_kf, std::slice::from_ref(&s_kf))?;
        assert_eq!((r_kf.imported, r_kf.errors.len()), (120, 0));
        let sum_kf = db_kf.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(sum_kf.total_requests, 240);
    }

    // 17) Pass-19 P1 #1：跨存活与已归档两种混合放置的链式迁移（`a:vendor:M` 存活 + `p~a%3Avendor:M` 归档，以及反向放置），
    //     校验保存的 `\x1f` 计数器后缀与转发别名目标完整保留，剪枝再重放严格保持 2 / 600！
    {
        let p_av_m200 =
            grok_turn_line(ts_iso, Some("a:vendor"), single_model_usage("M", 100, 200));
        let p_lit_m400 = grok_turn_line(
            ts_iso,
            Some("p~a%3Avendor"),
            single_model_usage("M", 100, 400),
        );
        let unit_sep = char::from(31u8);

        // 混合放置 A：`a:vendor:M` (200) 存活，`p~a%3Avendor:M` (400, 含计数后缀与转发别名) 已归档
        let (s_mix_a, f_mix_a) = make_session_file("p19-1-mix-a");
        let db_mix_a = Database::memory()?;
        let sid_mix_a = "sid-p19-1-mix-a";
        {
            let conn = lock_conn!(db_mix_a.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported, cost_complete,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (
                    ?1, '_grok_session', 'grokbuild', 'M', 'M',
                    100, 200, 0, 0, 1, 1, 1, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                )",
                rusqlite::params![
                    format!("grok_session:{sid_mix_a}:a:vendor:M"),
                    ts_epoch,
                    sid_mix_a
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_count, success_count,
                    input_tokens, output_tokens, total_cost_usd, avg_latency_ms
                ) VALUES ('2026-06-01', 'grokbuild', '_grok_session', 'M', 1, 1, 100, 400, '0', 0)",
                [],
            )?;
            let old_lit_key = format!("grok_session:{sid_mix_a}:p~a%3Avendor:M");
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1)",
                rusqlite::params![&old_lit_key, format!("{old_lit_key}{unit_sep}100:400:0")],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1)",
                rusqlite::params![
                    format!("grok_session:{sid_mix_a}:fallback:{}:M", "a".repeat(64)),
                    &old_lit_key
                ],
            )?;
        }
        fs::write(&f_mix_a, format!("{p_lit_m400}\n")).unwrap();
        let r_mix_a =
            sync_grokbuild_usage_from_roots(&db_mix_a, std::slice::from_ref(&s_mix_a))?;
        assert_eq!(
            r_mix_a.imported, 0,
            "Pass-19 P1 #1 (mix-a): 存活重命名绝不得覆盖已归档的旧字面量 p~a%3Avendor:M"
        );
        {
            let conn = lock_conn!(db_mix_a.conn);
            let expected_lit_canon = format!("grok_session:{sid_mix_a}:p~p~a%253Avendor:M");
            let lit_sem: String = conn.query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [&expected_lit_canon],
                |r| r.get(0),
            )?;
            assert!(
                lit_sem.ends_with(&format!("{unit_sep}100:400:0")),
                "Pass-19 P1 #1: 迁移后的归档字面量必须保留计数器后缀，实际: {lit_sem}"
            );
            let alias_target: String = conn.query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("grok_session:{sid_mix_a}:fallback:{}:M", "a".repeat(64))],
                |r| r.get(0),
            )?;
            assert_eq!(alias_target, expected_lit_canon);
        }
        assert_eq!(db_mix_a.rollup_and_prune(30)?, 1);
        force_rescan(&db_mix_a, &f_mix_a)?;
        fs::write(&f_mix_a, format!("{p_av_m200}\n{p_lit_m400}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_mix_a, std::slice::from_ref(&s_mix_a))?
                .imported,
            0
        );
        let sum_mix_a =
            db_mix_a.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_mix_a.total_requests, sum_mix_a.total_output_tokens),
            (2, 600)
        );

        // 混合放置 B（反向）：`a:vendor:M` (200) 已归档，`p~a%3Avendor:M` (400) 存活
        let (s_mix_b, f_mix_b) = make_session_file("p19-1-mix-b");
        let db_mix_b = Database::memory()?;
        let sid_mix_b = "sid-p19-1-mix-b";
        {
            let conn = lock_conn!(db_mix_b.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported, cost_complete,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (
                    ?1, '_grok_session', 'grokbuild', 'M', 'M',
                    100, 400, 0, 0, 1, 1, 1, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                )",
                rusqlite::params![
                    format!("grok_session:{sid_mix_b}:p~a%3Avendor:M"),
                    ts_epoch,
                    sid_mix_b
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_count, success_count,
                    input_tokens, output_tokens, total_cost_usd, avg_latency_ms
                ) VALUES ('2026-06-01', 'grokbuild', '_grok_session', 'M', 1, 1, 100, 200, '0', 0)",
                [],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1)",
                rusqlite::params![
                    format!("grok_session:{sid_mix_b}:a:vendor:M"),
                    format!("grok_session_model:M{unit_sep}100:200:0")
                ],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1), ('grok_session', ?3, ?4, 1)",
                rusqlite::params![
                    format!("grok_session:{sid_mix_b}:fallback:alias_arch_b:M"),
                    format!("grok_session:{sid_mix_b}:a:vendor:M"),
                    format!("grok_session:{sid_mix_b}:fallback:alias_live_b:M"),
                    format!("grok_session:{sid_mix_b}:p~a%3Avendor:M"),
                ],
            )?;
        }
        fs::write(&f_mix_b, format!("{p_av_m200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_mix_b, std::slice::from_ref(&s_mix_b))?
                .imported,
            0
        );
        {
            let conn = lock_conn!(db_mix_b.conn);
            let arch_sem_b: String = conn.query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("grok_session:{sid_mix_b}:p~a%3Avendor:M")],
                |r| r.get(0),
            )?;
            assert_eq!(
                arch_sem_b,
                format!("grok_session_model:M{unit_sep}100:200:0")
            );
            let alias_arch_target_b: String = conn.query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("grok_session:{sid_mix_b}:fallback:alias_arch_b:M")],
                |r| r.get(0),
            )?;
            assert_eq!(
                alias_arch_target_b,
                format!("grok_session:{sid_mix_b}:p~a%3Avendor:M")
            );
            let alias_live_target_b: String = conn.query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("grok_session:{sid_mix_b}:fallback:alias_live_b:M")],
                |r| r.get(0),
            )?;
            assert_eq!(
                alias_live_target_b,
                format!("grok_session:{sid_mix_b}:p~p~a%253Avendor:M")
            );
        }
        assert_eq!(db_mix_b.rollup_and_prune(30)?, 1);
        force_rescan(&db_mix_b, &f_mix_b)?;
        fs::write(&f_mix_b, format!("{p_av_m200}\n{p_lit_m400}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_mix_b, std::slice::from_ref(&s_mix_b))?
                .imported,
            0
        );
        let sum_mix_b =
            db_mix_b.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_mix_b.total_requests, sum_mix_b.total_output_tokens),
            (2, 600)
        );
    }
}
