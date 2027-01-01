use super::*;

#[test]
fn grok_pass27_all_static_verification_regressions() -> Result<(), AppError> {
    let root = tempfile::tempdir().unwrap();
    let make_session_file = |tag: &str| -> (PathBuf, PathBuf) {
        let sroot = root.path().join(format!("sessions-{tag}"));
        let sdir = sroot.join("enc").join(format!("sid-{tag}"));
        fs::create_dir_all(&sdir).unwrap();
        let f = sdir.join("updates.jsonl");
        (sroot, f)
    };
    let force_rescan = |db: &Database, f: &Path| -> Result<(), AppError> {
        lock_conn!(db.conn).execute(
            "UPDATE session_log_sync SET last_modified = last_modified - 1 WHERE file_path = ?1",
            [f.to_string_lossy().to_string()],
        )?;
        Ok(())
    };
    let grok_turn_line =
        |ts_iso: &str, pid: Option<&str>, usage_val: serde_json::Value| -> String {
            let mut update = serde_json::Map::new();
            update.insert("sessionUpdate".into(), serde_json::json!("turn_completed"));
            if let Some(p) = pid {
                update.insert("prompt_id".into(), serde_json::json!(p));
            }
            update.insert("usage".into(), usage_val);
            serde_json::json!({
                "timestamp": ts_iso,
                "jsonrpc": "2.0",
                "method": "_x.ai/session/update",
                "params": { "update": update }
            })
            .to_string()
        };
    let top_unk = |cin: u64, cout: u64| -> serde_json::Value {
        serde_json::json!({
            "inputTokens": cin,
            "outputTokens": cout,
            "cachedReadTokens": 0
        })
    };
    let single_model_usage = |m: &str, cin: u64, cout: u64| -> serde_json::Value {
        let mut mu = serde_json::Map::new();
        mu.insert(
            m.to_string(),
            serde_json::json!({
                "inputTokens": cin,
                "outputTokens": cout,
                "cachedReadTokens": 0
            }),
        );
        serde_json::json!({
            "inputTokens": cin,
            "outputTokens": cout,
            "cachedReadTokens": 0,
            "modelUsage": mu
        })
    };
    let two_model_usage =
        |m1: &str, in1: u64, out1: u64, m2: &str, in2: u64, out2: u64| -> serde_json::Value {
            let mut mu = serde_json::Map::new();
            mu.insert(
                m1.to_string(),
                serde_json::json!({
                    "inputTokens": in1,
                    "outputTokens": out1,
                    "cachedReadTokens": 0
                }),
            );
            mu.insert(
                m2.to_string(),
                serde_json::json!({
                    "inputTokens": in2,
                    "outputTokens": out2,
                    "cachedReadTokens": 0
                }),
            );
            serde_json::json!({
                "inputTokens": in1 + in2,
                "outputTokens": out1 + out2,
                "cachedReadTokens": 0,
                "modelUsage": mu
            })
        };

    let ts_iso = "2026-06-01T12:00:00.250Z";
    let ts_epoch = chrono::DateTime::parse_from_rfc3339(ts_iso)
        .unwrap()
        .timestamp();
    let hex64 = "f".repeat(64);
    let unit_sep = char::from(31u8);

    // 1) Pass-27 P1 #1：未定价模型从 `$0`（无 ticks）增量升级至首个部分下界 `$0.03`（含延迟变化与延迟不变两种情形）：
    //    单次全读 `[A, B]` 与两步增量 `[A] -> [A, B]` 必须逐字段一致（`$0.03`, `cost_complete=0`），同时保留 `complete -> partial` 保护！
    {
        let unpriced_m = "grok-unpriced-p27-1";
        let obs_a_zero = grok_turn_line(
            ts_iso,
            Some("p27-1"),
            serde_json::json!({
                "inputTokens": 1000,
                "outputTokens": 100,
                "cachedReadTokens": 0,
                "modelUsage": {
                    unpriced_m: {
                        "inputTokens": 1000,
                        "outputTokens": 100,
                        "cachedReadTokens": 0,
                        "apiDurationMs": 120
                    }
                }
            }),
        );
        for (lat_tag, b_lat) in [("lat-changed", 260u64), ("lat-equal", 120u64)] {
            let obs_b_partial = grok_turn_line(
                ts_iso,
                Some("p27-1"),
                serde_json::json!({
                    "inputTokens": 1000,
                    "outputTokens": 100,
                    "cachedReadTokens": 0,
                    "costIsPartial": true,
                    "modelUsage": {
                        unpriced_m: {
                            "inputTokens": 1000,
                            "outputTokens": 100,
                            "cachedReadTokens": 0,
                            "costUsdTicks": 300_000_000u64,
                            "costIsPartial": true,
                            "apiDurationMs": b_lat
                        }
                    }
                }),
            );
            let (s_one, f_one) = make_session_file(&format!("p27-1-one-{lat_tag}"));
            let db_one = Database::memory()?;
            fs::write(&f_one, format!("{obs_a_zero}\n{obs_b_partial}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db_one, std::slice::from_ref(&s_one))?;
            let row_one: (String, i64, i64, i64, i64, i64) =
                lock_conn!(db_one.conn).query_row(
                    "SELECT total_cost_usd, COALESCE(cost_complete, 0), input_reported, output_reported, cache_read_reported, latency_ms
                     FROM proxy_request_logs WHERE app_type = 'grokbuild'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )?;

            let (s_inc, f_inc) = make_session_file(&format!("p27-1-inc-{lat_tag}"));
            let db_inc = Database::memory()?;
            fs::write(&f_inc, format!("{obs_a_zero}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db_inc, std::slice::from_ref(&s_inc))?.imported,
                1
            );
            force_rescan(&db_inc, &f_inc)?;
            fs::write(&f_inc, format!("{obs_a_zero}\n{obs_b_partial}\n")).unwrap();
            let r_inc2 = sync_grokbuild_usage_from_roots(&db_inc, std::slice::from_ref(&s_inc))?;
            assert_eq!(
                r_inc2.imported, 1,
                "Pass-27 P1 #1 ({lat_tag}): 首个非零部分成本下界在增量扫描中必须更新落库"
            );
            let row_inc: (String, i64, i64, i64, i64, i64) =
                lock_conn!(db_inc.conn).query_row(
                    "SELECT total_cost_usd, COALESCE(cost_complete, 0), input_reported, output_reported, cache_read_reported, latency_ms
                     FROM proxy_request_logs WHERE app_type = 'grokbuild'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )?;
            assert_eq!(row_one, row_inc);
            assert_eq!(
                (
                    Decimal::from_str_exact(&row_inc.0).unwrap(),
                    row_inc.1,
                    row_inc.2,
                    row_inc.3,
                    row_inc.4,
                    row_inc.5
                ),
                (Decimal::new(3, 2), 0, 1, 1, 1, b_lat as i64)
            );
        }
    }

    // 2) Pass-27 P1 #2：`A(1000/100, $0.05 complete, cache=0) -> B(1000/140, omitted) -> C(1000/100, omitted, 310ms)`
    //    计数折返重置在三种扫描日程（`[A,B,C]`、`[A,B]->[A,B,C]`、`[A]->[A,B,C]`）下均必须一致收敛至 `$0 / incomplete / cache=0 / 310ms` 且重扫 `(0, 3, 0)`！
    {
        let unpriced_m2 = "grok-unpriced-p27-2";
        let obs_a = grok_turn_line(
            ts_iso,
            Some("p27-2"),
            serde_json::json!({
                "inputTokens": 1000,
                "outputTokens": 100,
                "cachedReadTokens": 0,
                "modelUsage": {
                    unpriced_m2: {
                        "inputTokens": 1000,
                        "outputTokens": 100,
                        "cachedReadTokens": 0,
                        "costUsdTicks": 500_000_000u64,
                        "apiDurationMs": 120
                    }
                }
            }),
        );
        let obs_b = grok_turn_line(
            ts_iso,
            Some("p27-2"),
            serde_json::json!({
                "inputTokens": 1000,
                "outputTokens": 140,
                "modelUsage": {
                    unpriced_m2: {
                        "inputTokens": 1000,
                        "outputTokens": 140,
                        "apiDurationMs": 200
                    }
                }
            }),
        );
        let obs_c = grok_turn_line(
            ts_iso,
            Some("p27-2"),
            serde_json::json!({
                "inputTokens": 1000,
                "outputTokens": 100,
                "modelUsage": {
                    unpriced_m2: {
                        "inputTokens": 1000,
                        "outputTokens": 100,
                        "apiDurationMs": 310
                    }
                }
            }),
        );
        let full_abc = format!("{obs_a}\n{obs_b}\n{obs_c}\n");
        for (sched_tag, pre_body) in [
            ("from-empty", None),
            ("from-ab", Some(format!("{obs_a}\n{obs_b}\n"))),
            ("from-a-bounce", Some(format!("{obs_a}\n"))),
        ] {
            let (s_b2, f_b2) = make_session_file(&format!("p27-2-{sched_tag}"));
            let db_b2 = Database::memory()?;
            if let Some(pre) = pre_body {
                fs::write(&f_b2, &pre).unwrap();
                let _ = sync_grokbuild_usage_from_roots(&db_b2, std::slice::from_ref(&s_b2))?;
                force_rescan(&db_b2, &f_b2)?;
            }
            fs::write(&f_b2, &full_abc).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db_b2, std::slice::from_ref(&s_b2))?;
            let row_b2: (String, i64, i64, i64, i64) = lock_conn!(db_b2.conn).query_row(
                "SELECT total_cost_usd, COALESCE(cost_complete, 0), cache_read_reported, output_tokens, latency_ms
                 FROM proxy_request_logs WHERE app_type = 'grokbuild'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
            assert_eq!(
                row_b2,
                ("0".to_string(), 0, 0, 100, 310),
                "Pass-27 P1 #2 ({sched_tag}): A->B->A 计数折返严禁残留折返前的旧成本与缓存证据"
            );
            force_rescan(&db_b2, &f_b2)?;
            let r_b2_rep = sync_grokbuild_usage_from_roots(&db_b2, std::slice::from_ref(&s_b2))?;
            assert_eq!(
                (r_b2_rep.imported, r_b2_rep.skipped, r_b2_rep.errors.len()),
                (0, 3, 0),
                "Pass-27 P1 #2 ({sched_tag}): 折返收敛后重扫必须零变更幂等跳过"
            );
        }
    }

    // 3) Pass-27 P1 #3：跨扫描归档 `p-split:unknown` (100/215) 整轮聚合覆盖溯源：
    //    先剪枝 `p-split:unknown` -> 中间先扫一次 `{M: 40/10}` -> 再扫 `[{M: 40/10}, {M: 40/15, N: 60/200}]`，
    //    必须保持 `1 / 215`（`M` 后缀更新为 `40:15:0`、`N` 后缀为 `60:200:0`、原始 `unknown` 桶不变），
    //    同时存活替换对照（未剪枝 `p-live:unknown` -> `{M: 40/10}` -> `{M: 40/15, N: 60/200}`）正常入账 `2 / 215`！
    {
        let unk_line = grok_turn_line(ts_iso, Some("p-split"), top_unk(100, 215));
        let m10_line = grok_turn_line(ts_iso, Some("p-split"), single_model_usage("M", 40, 10));
        let m15_n200_line = grok_turn_line(
            ts_iso,
            Some("p-split"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        let (s_cs, f_cs) = make_session_file("p27-3-cross-scan-arch-unk");
        let db_cs = Database::memory()?;
        let sid_cs = "sid-p27-3-cross-scan-arch-unk";
        fs::write(&f_cs, format!("{unk_line}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_cs, std::slice::from_ref(&s_cs))?.imported,
            1
        );
        assert_eq!(db_cs.rollup_and_prune(30)?, 1);

        // 中间先单独扫描 `{M: 40/10}`
        force_rescan(&db_cs, &f_cs)?;
        fs::write(&f_cs, format!("{m10_line}\n")).unwrap();
        let r_mid = sync_grokbuild_usage_from_roots(&db_cs, std::slice::from_ref(&s_cs))?;
        assert_eq!(
            (r_mid.imported, r_mid.skipped, r_mid.errors.len()),
            (0, 1, 0)
        );

        // 随后扫描完整两行分裂修正 `[{M: 40/10}, {M: 40/15, N: 60/200}]` -> 必须保持 1 / 215！
        force_rescan(&db_cs, &f_cs)?;
        fs::write(&f_cs, format!("{m10_line}\n{m15_n200_line}\n")).unwrap();
        let r_cs2 = sync_grokbuild_usage_from_roots(&db_cs, std::slice::from_ref(&s_cs))?;
        assert_eq!(
            (r_cs2.imported, r_cs2.skipped, r_cs2.errors.len()),
            (0, 3, 0),
            "Pass-27 P1 #3: 跨扫描新披露的同轮分裂模型 N 必须继承归档 unknown 整轮覆盖而非重复入账"
        );
        let sum_cs2 = db_cs.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_cs2.total_requests, sum_cs2.total_output_tokens),
            (1, 215)
        );
        let sem_m_cs: String = lock_conn!(db_cs.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [format!("grok_session:{sid_cs}:p-split:M")],
            |r| r.get(0),
        )?;
        let sem_n_cs: String = lock_conn!(db_cs.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [format!("grok_session:{sid_cs}:p-split:N")],
            |r| r.get(0),
        )?;
        assert!(
            sem_m_cs.ends_with(&format!("{unit_sep}40:15:0"))
                && sem_n_cs.ends_with(&format!("{unit_sep}60:200:0"))
        );
        let unk_bkt_cs: (i64, i64) = lock_conn!(db_cs.conn).query_row(
            "SELECT request_count, output_tokens FROM usage_daily_rollups WHERE app_type = 'grokbuild' AND model = 'unknown'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(unk_bkt_cs, (1, 215));

        force_rescan(&db_cs, &f_cs)?;
        let r_cs3 = sync_grokbuild_usage_from_roots(&db_cs, std::slice::from_ref(&s_cs))?;
        assert_eq!(
            (r_cs3.imported, r_cs3.skipped, r_cs3.errors.len()),
            (0, 3, 0)
        );

        // 存活替换正控：未剪枝 `p-split:unknown` -> `{M: 40/10}` -> `[{M: 40/10}, {M: 40/15, N: 60/200}]` -> 2 / 215！
        let (s_lv, f_lv) = make_session_file("p27-3-live-replace-ctrl");
        let db_lv = Database::memory()?;
        fs::write(&f_lv, format!("{unk_line}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_lv, std::slice::from_ref(&s_lv))?.imported,
            1
        );
        force_rescan(&db_lv, &f_lv)?;
        fs::write(&f_lv, format!("{m10_line}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db_lv, std::slice::from_ref(&s_lv))?;
        force_rescan(&db_lv, &f_lv)?;
        fs::write(&f_lv, format!("{m10_line}\n{m15_n200_line}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db_lv, std::slice::from_ref(&s_lv))?;
        let sum_lv = db_lv.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_lv.total_requests, sum_lv.total_output_tokens),
            (2, 215)
        );
    }

    // 4) Pass-27 P1 #4：`prune_bound:...:unknown:100:215:0` 归档聚合在两行稳定分裂修正 `[{p-b: M 40/10}, {p-b: M 40/15, N 60/200}]`
    //    下必须跨整组关联主条目赋予 `ArchivedUnderUnknownSkip`，保持 `1 / 215`（双模型均仅写账本零明细行）！
    {
        let (s_pb, f_pb) = make_session_file("p27-4-prunebound-unk-split");
        let db_pb = Database::memory()?;
        let sid_pb = "sid-p27-4-prunebound-unk-split";
        lock_conn!(db_pb.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES (
                ?1, '_grok_session', 'grokbuild', 'unknown', 'unknown',
                100, 215, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
            )",
            rusqlite::params![format!("grok_session:{sid_pb}:idx0:unknown"), ts_epoch, sid_pb],
        )?;
        assert_eq!(db_pb.rollup_and_prune(30)?, 1);

        // 重放无 ID top-level 100/215 一次，将其绑定为 `grok_session_prune_bound:<fp>:unknown:100:215:0`
        let idless_unk_215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        fs::write(&f_pb, format!("{idless_unk_215}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_pb, std::slice::from_ref(&s_pb))?.imported,
            0
        );

        // 扫描两行带稳定 prompt 的分裂修正
        let pb_m10 = grok_turn_line(ts_iso, Some("p-b"), single_model_usage("M", 40, 10));
        let pb_m15_n200 = grok_turn_line(
            ts_iso,
            Some("p-b"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        force_rescan(&db_pb, &f_pb)?;
        fs::write(&f_pb, format!("{pb_m10}\n{pb_m15_n200}\n")).unwrap();
        let r_pb = sync_grokbuild_usage_from_roots(&db_pb, std::slice::from_ref(&s_pb))?;
        assert_eq!(
            (r_pb.imported, r_pb.skipped, r_pb.errors.len()),
            (0, 3, 0),
            "Pass-27 P1 #4: prune_bound(:unknown) 匹配第二行总计时必须同时覆盖首行的主条目 M"
        );
        let sum_pb = db_pb.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_pb.total_requests, sum_pb.total_output_tokens),
            (1, 215)
        );
        let live_cnt_pb: i64 = lock_conn!(db_pb.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(live_cnt_pb, 0);

        force_rescan(&db_pb, &f_pb)?;
        let r_pb_rep = sync_grokbuild_usage_from_roots(&db_pb, std::slice::from_ref(&s_pb))?;
        assert_eq!(
            (r_pb_rep.imported, r_pb_rep.skipped, r_pb_rep.errors.len()),
            (0, 3, 0)
        );
    }

    // 5) Pass-27 P1 #5：存活 `S2:unknown` 的淘汰清理必须绑定至被采纳的替换主条目而非 `BTreeMap` 字典序排在前面的被拒观察 `B`！
    {
        let shaped_m5 = format!("fallback:{hex64}:M");
        for (ord_tag, b_first_in_file) in [("b-then-g", true), ("g-then-b", false)] {
            let tag5 = format!("p27-5-live-unk-retire-{ord_tag}");
            let (s5, f5) = make_session_file(&tag5);
            let db5 = Database::memory()?;
            let sid5 = format!("sid-{tag5}");

            // 动态挑选两个非 T0 时间戳，确保 `fp(B) < fp(G)` 以确定性命中 `events_by_fp` BTreeMap 先访问 B 的路径！
            let mut cand_times: Vec<(&str, String)> = [
                "2026-06-01T12:00:05.000Z",
                "2026-06-01T12:00:06.000Z",
                "2026-06-01T12:00:07.000Z",
            ]
            .into_iter()
            .map(|iso| {
                let ep = chrono::DateTime::parse_from_rfc3339(iso)
                    .unwrap()
                    .timestamp();
                let ev = GrokUsageEvent {
                    created_at: ep,
                    raw_timestamp: format!("{ep}.000000000"),
                    prompt_id: "p~p~plain".to_string(),
                    cost_is_partial: false,
                    per_model: vec![],
                };
                (iso, grok_event_fallback_fingerprint(&sid5, &ev))
            })
            .collect();
            cand_times.sort_by(|a, b| a.1.cmp(&b.1));
            let b_iso = cand_times[0].0;
            let g_iso = cand_times[2].0;
            assert!(cand_times[0].1 < cand_times[2].1);

            let probe_t0 = GrokUsageEvent {
                created_at: ts_epoch,
                raw_timestamp: format!("{ts_epoch}.250000000"),
                prompt_id: "p~p~plain".to_string(),
                cost_is_partial: false,
                per_model: vec![(shaped_m5.clone(), GrokCounters::default())],
            };
            let fp_t0 = grok_event_fallback_fingerprint(&sid5, &probe_t0);
            let stored_s1 = format!("grok_session:{sid5}:p~p~plain:{shaped_m5}");
            {
                let conn = lock_conn!(db5.conn);
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', ?2, ?2,
                        100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4
                    )",
                    rusqlite::params![&stored_s1, &shaped_m5, ts_epoch, &sid5],
                )?;
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_session', ?1, ?2, 1),
                            (?3, ?4, 'v2', 1)",
                    rusqlite::params![
                        &stored_s1,
                        format!("grok_session_semantic:{fp_t0}:{shaped_m5}"),
                        GROK_STABLE_KEY_V2_MARKER_SOURCE,
                        &sid5
                    ],
                )?;
            }

            // 在时刻 G 建立真实存活的 `S2:unknown` (10 out) -> 2 / 210
            let s2_g_unk10 = grok_turn_line(g_iso, Some("p~p~plain"), top_unk(100, 10));
            fs::write(&f5, format!("{s2_g_unk10}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?.imported,
                1
            );

            // 扫描 `[S2(B, shaped, 200), S2(G, shaped, 15)]`（及逆序）：B 被拒告警，G 正常入库并淘汰 S2:unknown -> 2 / 215！
            let s2_b_real200 = grok_turn_line(
                b_iso,
                Some("p~p~plain"),
                single_model_usage(&shaped_m5, 100, 200),
            );
            let s2_g_real15 = grok_turn_line(
                g_iso,
                Some("p~p~plain"),
                single_model_usage(&shaped_m5, 100, 15),
            );
            let snap5 = if b_first_in_file {
                format!("{s2_b_real200}\n{s2_g_real15}\n")
            } else {
                format!("{s2_g_real15}\n{s2_b_real200}\n")
            };
            force_rescan(&db5, &f5)?;
            fs::write(&f5, &snap5).unwrap();
            let r5 = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
            assert!(
                r5.imported == 1 && r5.suspected_duplicates >= 1 && !r5.errors.is_empty(),
                "Pass-27 P1 #5 ({ord_tag}): B 必须被拒绝告警且 G 必须成功替换入库"
            );
            let sum5 = db5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum5.total_requests, sum5.total_output_tokens),
                (2, 215),
                "Pass-27 P1 #5 ({ord_tag}): 存活 S2:unknown 占位行必须被彻底清理，汇总精确为 2 / 215"
            );
            let unk_cnt5: i64 = lock_conn!(db5.conn).query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = ?1",
                [format!("grok_session:{sid5}:p~p~p~plain:unknown")],
                |r| r.get(0),
            )?;
            assert_eq!(unk_cnt5, 0);
            let alias_t5: String = lock_conn!(db5.conn).query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("grok_session:{sid5}:p~p~p~plain:unknown")],
                |r| r.get(0),
            )?;
            assert_eq!(
                alias_t5,
                format!("grok_session:{sid5}:p~p~p~plain:{shaped_m5}")
            );
        }
    }

    // 6) Pass-27 P1 #6：首次建档 S2 时混合「带模型」与「省略 modelUsage」的跨时刻竞争候选
    //    （覆盖双序 × 两种省略对象 -> 均保持 `1 / 200` + 告警），且同指纹 `[S2(T1, unknown, 10), S2(T1, shaped, 15)]` 正常升级为 `2 / 215`！
    {
        let shaped_m6 = format!("fallback:{hex64}:M");
        let t1_iso = "2026-06-01T12:00:05.000Z";
        let t2_iso = "2026-06-01T12:00:10.000Z";
        let s1_t0 = grok_turn_line(
            ts_iso,
            Some("p~plain"),
            single_model_usage(&shaped_m6, 100, 200),
        );
        let s2_t1_unk = grok_turn_line(t1_iso, Some("p~p~plain"), top_unk(100, 10));
        let s2_t1_real10 = grok_turn_line(
            t1_iso,
            Some("p~p~plain"),
            single_model_usage(&shaped_m6, 100, 10),
        );
        let s2_t1_real15 = grok_turn_line(
            t1_iso,
            Some("p~p~plain"),
            single_model_usage(&shaped_m6, 100, 15),
        );
        let s2_t2_unk = grok_turn_line(t2_iso, Some("p~p~plain"), top_unk(100, 200));
        let s2_t2_real200 = grok_turn_line(
            t2_iso,
            Some("p~p~plain"),
            single_model_usage(&shaped_m6, 100, 200),
        );
        for (mix_tag, mix_body, expect_ok) in [
            (
                "t1unk-t2real",
                format!("{s1_t0}\n{s2_t1_unk}\n{s2_t2_real200}\n"),
                false,
            ),
            (
                "t2real-t1unk",
                format!("{s1_t0}\n{s2_t2_real200}\n{s2_t1_unk}\n"),
                false,
            ),
            (
                "t1real-t2unk",
                format!("{s1_t0}\n{s2_t1_real10}\n{s2_t2_unk}\n"),
                false,
            ),
            (
                "t2unk-t1real",
                format!("{s1_t0}\n{s2_t2_unk}\n{s2_t1_real10}\n"),
                false,
            ),
            (
                "same-t1-unk-to-real",
                format!("{s1_t0}\n{s2_t1_unk}\n{s2_t1_real15}\n"),
                true,
            ),
        ] {
            let (s6, f6) = make_session_file(&format!("p27-6-{mix_tag}"));
            let db6 = Database::memory()?;
            let sid6 = format!("sid-p27-6-{mix_tag}");
            let probe6 = GrokUsageEvent {
                created_at: ts_epoch,
                raw_timestamp: format!("{ts_epoch}.250000000"),
                prompt_id: "p~plain".to_string(),
                cost_is_partial: false,
                per_model: vec![(shaped_m6.clone(), GrokCounters::default())],
            };
            let fp6 = grok_event_fallback_fingerprint(&sid6, &probe6);
            let stored6 = format!("grok_session:{sid6}:p~p~plain:{shaped_m6}");
            {
                let conn = lock_conn!(db6.conn);
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', ?2, ?2,
                        100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4
                    )",
                    rusqlite::params![&stored6, &shaped_m6, ts_epoch, &sid6],
                )?;
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_session', ?1, ?2, 1),
                            (?3, ?4, 'v2', 1)",
                    rusqlite::params![
                        &stored6,
                        format!("grok_session_semantic:{fp6}:{shaped_m6}"),
                        GROK_STABLE_KEY_V2_MARKER_SOURCE,
                        &sid6
                    ],
                )?;
            }
            fs::write(&f6, &mix_body).unwrap();
            let r6 = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
            let sum6 = db6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            if !expect_ok {
                assert!(
                    r6.suspected_duplicates >= 1 && !r6.errors.is_empty(),
                    "Pass-27 P1 #6 ({mix_tag}): 混合省略模型的跨时刻竞争 S2 候选必须双双拒绝并告警"
                );
                assert_eq!((sum6.total_requests, sum6.total_output_tokens), (1, 200));
            } else {
                assert_eq!(r6.errors.len(), 0);
                assert_eq!((sum6.total_requests, sum6.total_output_tokens), (2, 215));
            }
        }
    }

    // 7) Pass-27 P1 #7：代理接管持久覆盖在代理剪枝后经历 `prompt_id` 丢失（`S2 -> 无 ID`）与补齐（`无 ID -> S2`）双向转换：
    //    严禁在 `grok_session` 制造伪回退所有者，重放均保持 `2 / 250`，追加净新 `S2(T40, 60)` 均正常建档为 `3 / 310`！
    {
        let shaped_m7 = format!("fallback:{hex64}:M");
        let t20_iso = "2026-06-01T12:20:00.000Z";
        let t20_ep = chrono::DateTime::parse_from_rfc3339(t20_iso)
            .unwrap()
            .timestamp();
        let t40_iso = "2026-06-01T12:40:00.000Z";
        let s1_t0 = grok_turn_line(
            ts_iso,
            Some("p~plain"),
            single_model_usage(&shaped_m7, 100, 200),
        );
        let s2_t20_with_id = grok_turn_line(
            t20_iso,
            Some("p~p~plain"),
            single_model_usage(&shaped_m7, 100, 40),
        );
        let t20_idless = grok_turn_line(t20_iso, None, single_model_usage(&shaped_m7, 100, 40));
        let s2_t40 = grok_turn_line(
            t40_iso,
            Some("p~p~plain"),
            single_model_usage(&shaped_m7, 100, 60),
        );
        for (tr_tag, first_t20, post_prune_t20) in [
            ("lose-id", &s2_t20_with_id, &t20_idless),
            ("gain-id", &t20_idless, &s2_t20_with_id),
        ] {
            let (s7, f7) = make_session_file(&format!("p27-7-{tr_tag}"));
            let db7 = Database::memory()?;
            let sid7 = format!("sid-p27-7-{tr_tag}");
            let probe7_0 = GrokUsageEvent {
                created_at: ts_epoch,
                raw_timestamp: format!("{ts_epoch}.250000000"),
                prompt_id: "p~plain".to_string(),
                cost_is_partial: false,
                per_model: vec![(shaped_m7.clone(), GrokCounters::default())],
            };
            let probe7_20 = GrokUsageEvent {
                created_at: t20_ep,
                raw_timestamp: format!("{t20_ep}.000000000"),
                prompt_id: String::new(),
                cost_is_partial: false,
                per_model: vec![(shaped_m7.clone(), GrokCounters::default())],
            };
            let fp7_0 = grok_event_fallback_fingerprint(&sid7, &probe7_0);
            let fp7_20 = grok_event_fallback_fingerprint(&sid7, &probe7_20);
            let stored7_s1 = format!("grok_session:{sid7}:p~p~plain:{shaped_m7}");
            {
                let conn = lock_conn!(db7.conn);
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', ?2, ?2,
                        100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4
                    )",
                    rusqlite::params![&stored7_s1, &shaped_m7, ts_epoch, &sid7],
                )?;
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source
                    ) VALUES (
                        'proxy-p27-7', 'grok-proxy-prov', 'grokbuild', ?1, ?1,
                        50, 50, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'proxy'
                    )",
                    rusqlite::params![&shaped_m7, t20_ep],
                )?;
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_session', ?1, ?2, 1),
                            (?3, ?4, 'v2', 1)",
                    rusqlite::params![
                        &stored7_s1,
                        format!("grok_session_semantic:{fp7_0}:{shaped_m7}"),
                        GROK_STABLE_KEY_V2_MARKER_SOURCE,
                        &sid7
                    ],
                )?;
            }
            fs::write(&f7, format!("{s1_t0}\n{first_t20}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
            // 校验两个命名空间：`grok_takeover_skip` 存在 T20 指纹标记，而 `grok_session` 仅含 S1 绝无 T20 伪行！
            let tk_marker_cnt: i64 = lock_conn!(db7.conn).query_row(
                "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
                rusqlite::params![GROK_TAKEOVER_SKIP_SOURCE, format!("{sid7}\n{fp7_20}")],
                |r| r.get(0),
            )?;
            let sess_dedup_cnt: i64 = lock_conn!(db7.conn).query_row(
                "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = 'grok_session'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!((tk_marker_cnt, sess_dedup_cnt), (1, 1));

            assert_eq!(db7.rollup_and_prune(30)?, 2);
            force_rescan(&db7, &f7)?;
            fs::write(&f7, format!("{s1_t0}\n{post_prune_t20}\n")).unwrap();
            let r7_tr = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
            assert_eq!(
                (r7_tr.imported, r7_tr.skipped, r7_tr.errors.len()),
                (0, 2, 0),
                "Pass-27 P1 #7 ({tr_tag}): 代理剪枝后 T20 增删 prompt_id 仍须命中时间戳级持久接管排除"
            );
            let sum7_tr = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum7_tr.total_requests, sum7_tr.total_output_tokens),
                (2, 250)
            );

            force_rescan(&db7, &f7)?;
            fs::write(&f7, format!("{s1_t0}\n{post_prune_t20}\n{s2_t40}\n")).unwrap();
            let r7_new = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
            assert_eq!(
                (r7_new.imported, r7_new.skipped, r7_new.errors.len()),
                (1, 2, 0),
                "Pass-27 P1 #7 ({tr_tag}): T20 跳过记录不得阻断真实新时刻 S2(T40) 建档"
            );
            let sum7_new = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum7_new.total_requests, sum7_new.total_output_tokens),
                (3, 310)
            );
        }
    }

    // 8) Pass-27 P2 #8：携带干净已冻结正水位历史边界 `(Some(2), Some(+wm))` 的会话迁往兄弟目录后若发生可消解碰撞歧义，
    //    不得将兄弟历史游标改写为负水位 `-wm`！正面对账核销碰撞组后，`record_source_sync` 必须恢复 `complete`！
    {
        let c8_root = root.path().join("p27-8-reloc-reconcile");
        let s8_sess = c8_root.join("sessions");
        let s8_arch = c8_root.join("archived_sessions");
        let sid8 = "sid-p27-8-reloc";
        let f8_sess = s8_sess.join("enc").join(sid8).join("updates.jsonl");
        let f8_arch = s8_arch.join("enc").join(sid8).join("updates.jsonl");
        fs::create_dir_all(f8_sess.parent().unwrap()).unwrap();
        fs::create_dir_all(f8_arch.parent().unwrap()).unwrap();
        let db8 = Database::memory()?;
        let wm8 = ts_epoch - 120;
        lock_conn!(db8.conn).execute(
            "INSERT INTO session_log_sync
                 (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, last_tail_fingerprint)
             VALUES (?1, 100, 2, ?2, 2, ?2)",
            rusqlite::params![f8_sess.to_string_lossy().to_string(), wm8],
        )?;

        // 在迁徙后的 archived_sessions 下扫描水位之后的同秒双轮 `[M=10, M=200]` -> 2 / 210
        let m10 = grok_turn_line(ts_iso, None, single_model_usage("M", 50, 10));
        let m200 = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 200));
        let m201 = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 201));
        fs::write(&f8_arch, format!("{m10}\n{m200}\n")).unwrap();
        let roots8 = vec![s8_sess.clone(), s8_arch.clone()];
        assert_eq!(sync_grokbuild_usage_from_roots(&db8, &roots8)?.imported, 2);

        // 缩减为碰撞歧义 `[M=201]`（无任何旧历史跳过！） -> `scan_failed`，但兄弟路径必须保持正水位 `+wm8`
        force_rescan(&db8, &f8_arch)?;
        fs::write(&f8_arch, format!("{m201}\n")).unwrap();
        let r8_amb = sync_grokbuild_usage_from_roots(&db8, &roots8)?;
        assert!(!r8_amb.errors.is_empty());
        crate::services::session_usage::record_source_sync(&db8, "grokbuild", &Ok(r8_amb))?;
        let st8_amb: String = lock_conn!(db8.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st8_amb, "scan_failed");
        let sib_tfp8: Option<i64> = lock_conn!(db8.conn).query_row(
            "SELECT last_tail_fingerprint FROM session_log_sync WHERE file_path = ?1",
            [f8_sess.to_string_lossy().to_string()],
            |r| r.get(0),
        )?;
        assert_eq!(sib_tfp8, Some(wm8));

        // 完整原组回归对账 `[M=10, M=201]` -> 碰撞核销后必须干净恢复 `complete`！
        force_rescan(&db8, &f8_arch)?;
        fs::write(&f8_arch, format!("{m10}\n{m201}\n")).unwrap();
        let r8_ok = sync_grokbuild_usage_from_roots(&db8, &roots8)?;
        assert_eq!(
            (r8_ok.suspected_duplicates, r8_ok.errors.len()),
            (0, 0),
            "Pass-27 P2 #8: 迁徙会话的可消解碰撞在对账后不得被误污染为永久历史告警"
        );
        crate::services::session_usage::record_source_sync(&db8, "grokbuild", &Ok(r8_ok))?;
        let st8_ok: String = lock_conn!(db8.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st8_ok, "complete");
    }

    Ok(())
}
