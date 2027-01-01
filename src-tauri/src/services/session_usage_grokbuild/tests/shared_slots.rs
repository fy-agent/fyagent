use super::*;

#[test]
fn grok_pass31_all_static_verification_regressions() -> Result<(), AppError> {
    let root = tempfile::tempdir().expect("grok root p31");
    let make_session_file = |tag: &str| -> (PathBuf, PathBuf) {
        let sessions_root = root.path().join(tag).join("sessions");
        let sdir = sessions_root.join("enc").join(format!("sid-{tag}"));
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
    let grok_turn_line =
        |ts: &str, prompt_id: Option<&str>, usage_val: serde_json::Value| -> String {
            let mut update_obj = serde_json::Map::new();
            update_obj.insert("sessionUpdate".into(), serde_json::json!("turn_completed"));
            if let Some(pid) = prompt_id {
                update_obj.insert("prompt_id".into(), serde_json::json!(pid));
            }
            update_obj.insert("usage".into(), usage_val);
            serde_json::json!({
                "timestamp": ts,
                "method": "_x.ai/session/update",
                "params": { "update": update_obj }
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
        serde_json::json!({
            "inputTokens": cin,
            "outputTokens": cout,
            "cachedReadTokens": 0,
            "modelUsage": {
                m: {
                    "inputTokens": cin,
                    "outputTokens": cout,
                    "cachedReadTokens": 0
                }
            }
        })
    };
    let two_model_usage =
        |m1: &str, i1: u64, o1: u64, m2: &str, i2: u64, o2: u64| -> serde_json::Value {
            serde_json::json!({
                "inputTokens": i1 + i2,
                "outputTokens": o1 + o2,
                "cachedReadTokens": 0,
                "modelUsage": {
                    m1: { "inputTokens": i1, "outputTokens": o1, "cachedReadTokens": 0 },
                    m2: { "inputTokens": i2, "outputTokens": o2, "cachedReadTokens": 0 }
                }
            })
        };
    let find_ordered_ts_pair = |sid: &str, want_b_lt_g: bool| -> (String, String) {
        let g_ts = "2020-06-01T12:00:00.000Z".to_string();
        let g_evs = parse_grok_usage_events(&grok_turn_line(&g_ts, None, top_unk(10, 5)));
        let g_fp = grok_event_fallback_fingerprint(sid, &g_evs[0]);
        for ms in 1..999u32 {
            let cand_ts = format!("2020-06-01T12:00:00.{ms:03}Z");
            let b_evs = parse_grok_usage_events(&grok_turn_line(&cand_ts, None, top_unk(10, 5)));
            let b_fp = grok_event_fallback_fingerprint(sid, &b_evs[0]);
            if (b_fp < g_fp) == want_b_lt_g {
                return (g_ts, cand_ts);
            }
        }
        panic!("unable to find ordered timestamp pair");
    };
    let ts_iso = "2020-06-01T12:00:00.000Z";

    // 1) Pass-31 P1 #1：已入账无争议超预算兄弟（X01..X20）后，尚未退役的 `p:unknown` 在未变复扫（保留 X / 省略 X / 剪枝 X）
    //    与平局消解（`M2 -> 40/20`）中均保持可认领，绝不把争议双解 M1/M2 误作净新双算！
    for x_mode in ["retained", "omitted", "pruned"] {
        let tag1 = format!("p31-1-unretired-u-{x_mode}");
        let (s1, f1) = make_session_file(&tag1);
        let db1 = Database::memory()?;
        let pu10 = grok_turn_line(ts_iso, Some("p1"), top_unk(40, 10));
        fs::write(&f1, format!("{pu10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
        assert_eq!(db1.rollup_and_prune(30)?, 1);

        let build_split1 = |m2_out: u64, with_x: bool| -> String {
            let mut mu = serde_json::Map::new();
            mu.insert(
                "M1".into(),
                serde_json::json!({ "inputTokens": 40, "outputTokens": 10, "cachedReadTokens": 0 }),
            );
            mu.insert(
                "M2".into(),
                serde_json::json!({ "inputTokens": 40, "outputTokens": m2_out, "cachedReadTokens": 0 }),
            );
            let mut tot_i = 80u64;
            let mut tot_o = 10 + m2_out;
            if with_x {
                for i in 1..=20usize {
                    mu.insert(
                        format!("X{i:02}"),
                        serde_json::json!({ "inputTokens": 60, "outputTokens": 200, "cachedReadTokens": 0 }),
                    );
                    tot_i += 60;
                    tot_o += 200;
                }
            }
            grok_turn_line(
                ts_iso,
                Some("p1"),
                serde_json::json!({
                    "inputTokens": tot_i,
                    "outputTokens": tot_o,
                    "cachedReadTokens": 0,
                    "modelUsage": mu
                }),
            )
        };
        force_rescan(&db1, &f1)?;
        fs::write(&f1, format!("{}\n", build_split1(10, true))).unwrap();
        let r1_first = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
        assert_eq!((r1_first.imported, r1_first.errors.len()), (20, 1));
        if x_mode == "pruned" {
            assert_eq!(db1.rollup_and_prune(30)?, 20);
        }
        let keep_x = x_mode != "omitted";
        force_rescan(&db1, &f1)?;
        fs::write(&f1, format!("{}\n", build_split1(10, keep_x))).unwrap();
        let r1_rescan = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
        assert_eq!(
            (r1_rescan.imported, r1_rescan.errors.len()),
            (0, 1),
            "Pass-31 P1 #1 ({x_mode}): unchanged rescan must remain disputed at 21/4010"
        );
        let sum1_mid = db1.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum1_mid.total_requests, sum1_mid.total_output_tokens),
            (21, 4010)
        );

        // M2 改为 40/20 解开平局 -> M1 认领 p:unknown，M2 计费 1 条净新，总额精准为 22 / 4030 且告警清除！
        force_rescan(&db1, &f1)?;
        fs::write(&f1, format!("{}\n", build_split1(20, keep_x))).unwrap();
        let r1_res = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
        assert_eq!(
            (r1_res.imported, r1_res.errors.len()),
            (1, 0),
            "Pass-31 P1 #1 ({x_mode}): resolving M2=40/20 must settle cleanly"
        );
        let sum1_fin = db1.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum1_fin.total_requests, sum1_fin.total_output_tokens),
            (22, 4030)
        );
    }

    // 2) Pass-31 P1 #2：1B-a 对指纹 G 的正面探测不得丢弃同 prompt 异指纹 B 的本地回退归档认领：
    //    覆盖双哈希序 × 正反文件序 × 互换哪条原始聚合携带稳定 prompt！
    for (h_tag, want_b_lt_g) in [("bltg", true), ("bgtg", false)] {
        for prompt_on_g in [true, false] {
            for rev_file in [false, true] {
                let tag2 = format!("p31-2-{h_tag}-pg{prompt_on_g}-rv{rev_file}");
                let sid2 = format!("sid-{tag2}");
                let (ts_g, ts_b) = find_ordered_ts_pair(&sid2, want_b_lt_g);
                let (s2, f2) = make_session_file(&tag2);
                let db2 = Database::memory()?;

                let u_g = grok_turn_line(&ts_g, prompt_on_g.then_some("p2"), top_unk(100, 215));
                let u_b = grok_turn_line(&ts_b, (!prompt_on_g).then_some("p2"), top_unk(200, 320));
                let pg_m = grok_turn_line(&ts_g, Some("p2"), single_model_usage("M", 40, 15));
                let pb_x = grok_turn_line(&ts_b, Some("p2"), single_model_usage("X", 80, 20));
                let pg_mn = grok_turn_line(
                    &ts_g,
                    Some("p2"),
                    two_model_usage("M", 40, 15, "N", 60, 200),
                );
                let pb_xy = grok_turn_line(
                    &ts_b,
                    Some("p2"),
                    two_model_usage("X", 80, 20, "Y", 120, 300),
                );

                fs::write(&f2, format!("{u_g}\n{u_b}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?.imported,
                    2
                );
                assert_eq!(db2.rollup_and_prune(30)?, 2);

                let mid2 = if rev_file {
                    format!("{pb_x}\n{pg_m}\n")
                } else {
                    format!("{pg_m}\n{pb_x}\n")
                };
                force_rescan(&db2, &f2)?;
                fs::write(&f2, &mid2).unwrap();
                let r2_mid = sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?;
                assert_eq!((r2_mid.imported, r2_mid.errors.len()), (0, 0));
                let sum2_mid = db2.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum2_mid.total_requests, sum2_mid.total_output_tokens),
                    (2, 535)
                );

                let fin2 = if rev_file {
                    format!("{pb_xy}\n{pg_mn}\n")
                } else {
                    format!("{pg_mn}\n{pb_xy}\n")
                };
                force_rescan(&db2, &f2)?;
                fs::write(&f2, &fin2).unwrap();
                let r2_fin = sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?;
                assert_eq!((r2_fin.imported, r2_fin.errors.len()), (0, 0));
                let sum2_fin = db2.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum2_fin.total_requests, sum2_fin.total_output_tokens),
                    (2, 535)
                );
            }
        }
    }

    // 3) Pass-31 P1 #3：跨时刻唯一归属在源指纹 G 随后现身时可逆重归属，且还原为存活行的 B(X) 支持后续计数修正（`2 / 430 -> 2 / 515`）！
    for (h_tag, want_b_lt_g) in [("bltg", true), ("bgtg", false)] {
        for b_first in [true, false] {
            let tag3 = format!("p31-3-xtime-revert-{h_tag}-bf{b_first}");
            let sid3 = format!("sid-{tag3}");
            let (ts_g, ts_b) = find_ordered_ts_pair(&sid3, want_b_lt_g);
            let (s3, f3) = make_session_file(&tag3);
            let db3 = Database::memory()?;

            let pg_u = grok_turn_line(&ts_g, Some("p3"), top_unk(100, 215));
            let pb_x215 = grok_turn_line(&ts_b, Some("p3"), single_model_usage("X", 100, 215));
            let pb_x300 = grok_turn_line(&ts_b, Some("p3"), single_model_usage("X", 100, 300));
            let pg_mn = grok_turn_line(
                &ts_g,
                Some("p3"),
                two_model_usage("M", 40, 15, "N", 60, 200),
            );

            fs::write(&f3, format!("{pg_u}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?;
            assert_eq!(db3.rollup_and_prune(30)?, 1);

            // 分阶段先披露 p(B):X(100/215) -> 临时归属为 `1 / 215`
            force_rescan(&db3, &f3)?;
            fs::write(&f3, format!("{pb_x215}\n")).unwrap();
            let r3_prov = sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?;
            assert_eq!((r3_prov.imported, r3_prov.errors.len()), (0, 0));
            let sum3_prov = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum3_prov.total_requests, sum3_prov.total_output_tokens),
                (1, 215)
            );

            // 源指纹 p(G):{M, N} 随后现身 -> 回退 B 的临时归属，G 认领归档聚合，B 作为存活明细入账 -> `2 / 430`！
            let joint_215 = if b_first {
                format!("{pb_x215}\n{pg_mn}\n")
            } else {
                format!("{pg_mn}\n{pb_x215}\n")
            };
            force_rescan(&db3, &f3)?;
            fs::write(&f3, &joint_215).unwrap();
            let r3_rev = sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?;
            assert_eq!((r3_rev.imported, r3_rev.errors.len()), (1, 0));
            let sum3_rev = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum3_rev.total_requests, sum3_rev.total_output_tokens),
                (2, 430)
            );

            // 修正 X 为 100/300 -> 与首次联合披露完全一致更新为 `2 / 515`！
            let joint_300 = if b_first {
                format!("{pb_x300}\n{pg_mn}\n")
            } else {
                format!("{pg_mn}\n{pb_x300}\n")
            };
            force_rescan(&db3, &f3)?;
            fs::write(&f3, &joint_300).unwrap();
            let r3_corr = sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?;
            assert_eq!((r3_corr.imported, r3_corr.errors.len()), (1, 0));
            let sum3_corr = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum3_corr.total_requests, sum3_corr.total_output_tokens),
                (2, 515)
            );
        }
    }

    // 4) Pass-31 P1 #4：跨时刻分裂升级完整携带 T0 原始无 ID 回退槽位并为全部分裂子模型建立 T0 反向别名：
    //    `U(T0,100/215) -> p(T0):U(100/215) -> prune -> p(T1):{M(40/15), N(60/200)} -> {M(40/15), N(60/200)}@T0` -> `1 / 215`！
    for (h_tag, want_t1_lt_t0) in [("t1ltt0", true), ("t1gtt0", false)] {
        let tag4 = format!("p31-4-xtime-slot-{h_tag}");
        let sid4 = format!("sid-{tag4}");
        let (t0, t1) = find_ordered_ts_pair(&sid4, want_t1_lt_t0);
        let (s4, f4) = make_session_file(&tag4);
        let db4 = Database::memory()?;

        let u_t0 = grok_turn_line(&t0, None, top_unk(100, 215));
        let pu_t0 = grok_turn_line(&t0, Some("p4"), top_unk(100, 215));
        let pmn_t1 = grok_turn_line(&t1, Some("p4"), two_model_usage("M", 40, 15, "N", 60, 200));
        let mn_t0 = grok_turn_line(&t0, None, two_model_usage("M", 40, 15, "N", 60, 200));

        fs::write(&f4, format!("{u_t0}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
        force_rescan(&db4, &f4)?;
        fs::write(&f4, format!("{pu_t0}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
        assert_eq!(db4.rollup_and_prune(30)?, 1);

        force_rescan(&db4, &f4)?;
        fs::write(&f4, format!("{pmn_t1}\n")).unwrap();
        let r4_t1 = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
        assert_eq!((r4_t1.imported, r4_t1.errors.len()), (0, 0));

        force_rescan(&db4, &f4)?;
        fs::write(&f4, format!("{mn_t0}\n")).unwrap();
        let r4_t0 = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
        assert_eq!((r4_t0.imported, r4_t0.errors.len()), (0, 0));
        let sum4 = db4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum4.total_requests, sum4.total_output_tokens), (1, 215));
    }

    // 5) Pass-31 P1 #5：无 ID 计数修正命中已纳入覆盖份额的关联稳定所有者时同步持久化所有者后缀与双端 `child:` 份额：
    //    `U(100/215) -> prune -> p:M(100/215) -> {M(40/15), N(30/100)} -> p:X(30/100)` -> `1 / 215`！
    {
        let tag5 = "p31-5-linked-owner-covered-correction";
        let sid5 = format!("sid-{tag5}");
        let (s5, f5) = make_session_file(tag5);
        let db5 = Database::memory()?;
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let pm215 = grok_turn_line(ts_iso, Some("p5"), single_model_usage("M", 100, 215));
        let idl_mn = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 30, 100));
        let px100 = grok_turn_line(ts_iso, Some("p5"), single_model_usage("X", 30, 100));

        fs::write(&f5, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
        assert_eq!(db5.rollup_and_prune(30)?, 1);

        force_rescan(&db5, &f5)?;
        fs::write(&f5, format!("{pm215}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?.imported,
            0
        );

        force_rescan(&db5, &f5)?;
        fs::write(&f5, format!("{idl_mn}\n")).unwrap();
        let r5_idl = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
        assert_eq!((r5_idl.imported, r5_idl.errors.len()), (0, 0));

        // 紧随无 ID 修正后直接检查数据库：所有者后缀与双端 child 份额均已持久化为 40:15:0 + 30:100:0！
        let fp5 = grok_event_fallback_fingerprint(&sid5, &parse_grok_usage_events(&u215)[0]);
        let slot5 = format!("grok_session:{sid5}:fallback:{fp5}");
        let fp_key5 = grok_stable_covered_fp_key(&sid5, "p5", &fp5);
        {
            let conn = lock_conn!(db5.conn);
            let owner_sem: String = conn.query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("grok_session:{sid5}:p5:M")],
                |r| r.get(0),
            )?;
            assert!(
                owner_sem.ends_with("\x1f40:15:0"),
                "expected refreshed owner suffix, got {owner_sem}"
            );
            let slot_kids = list_grok_archived_unk_children_on_conn(&conn, &slot5)?;
            assert_eq!(slot_kids.get(&format!("{slot5}:M")), Some(&(40, 15, 0)));
            assert_eq!(slot_kids.get(&format!("{slot5}:N")), Some(&(30, 100, 0)));
            let st_kids = list_grok_archived_unk_children_on_conn(&conn, &fp_key5)?;
            assert_eq!(
                st_kids.get(&format!("grok_session:{sid5}:p5:M")),
                Some(&(40, 15, 0))
            );
            assert_eq!(
                st_kids.get(&format!("grok_session:{sid5}:p5:N")),
                Some(&(30, 100, 0))
            );
        }

        force_rescan(&db5, &f5)?;
        fs::write(&f5, format!("{px100}\n")).unwrap();
        let r5_x = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
        assert_eq!((r5_x.imported, r5_x.errors.len()), (0, 0));
        let sum5 = db5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum5.total_requests, sum5.total_output_tokens), (1, 215));

        // 对照：普通独立计费归档关联所有者不被无 ID 修正篡改原始计数后缀！
        let tag5_ctrl = "p31-5-indep-owner-untouched";
        let sid5_ctrl = format!("sid-{tag5_ctrl}");
        let (s5c, f5c) = make_session_file(tag5_ctrl);
        let db5c = Database::memory()?;
        let m215_c = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 215));
        let pm215_c = grok_turn_line(ts_iso, Some("p5c"), single_model_usage("M", 100, 215));
        let m15_c = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 15));
        fs::write(&f5c, format!("{m215_c}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db5c, std::slice::from_ref(&s5c))?;
        force_rescan(&db5c, &f5c)?;
        fs::write(&f5c, format!("{pm215_c}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db5c, std::slice::from_ref(&s5c))?;
        assert_eq!(db5c.rollup_and_prune(30)?, 1);
        force_rescan(&db5c, &f5c)?;
        fs::write(&f5c, format!("{m15_c}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db5c, std::slice::from_ref(&s5c))?;
        let indep_sem: String = lock_conn!(db5c.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [format!("grok_session:{sid5_ctrl}:p5c:M")],
            |r| r.get(0),
        )?;
        assert!(
            indep_sem.ends_with("\x1f100:215:0"),
            "ordinary independent owner must keep 100:215:0, got {indep_sem}"
        );
    }

    // 6) Pass-31 P1 #6：已扣减的无 ID 子模型在稳定披露时执行单次权属晋升而非二次预算扣减（同时防止遗留未晋升 bound 吞没双胞胎）：
    {
        // 6a: `U(100/215) -> prune -> p:M(40/15) -> {M(40/15), N(30/100)} -> p:{N(30/100), X(30/100)}` -> `1 / 215` 零争议！
        let (s6a, f6a) = make_session_file("p31-6a-promote-debited-child");
        let db6a = Database::memory()?;
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let pm15 = grok_turn_line(ts_iso, Some("p6"), single_model_usage("M", 40, 15));
        let idl_mn = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 30, 100));
        let p_nx = grok_turn_line(
            ts_iso,
            Some("p6"),
            two_model_usage("N", 30, 100, "X", 30, 100),
        );
        fs::write(&f6a, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db6a, std::slice::from_ref(&s6a))?;
        assert_eq!(db6a.rollup_and_prune(30)?, 1);
        force_rescan(&db6a, &f6a)?;
        fs::write(&f6a, format!("{pm15}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db6a, std::slice::from_ref(&s6a))?;
        force_rescan(&db6a, &f6a)?;
        fs::write(&f6a, format!("{idl_mn}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db6a, std::slice::from_ref(&s6a))?;
        force_rescan(&db6a, &f6a)?;
        fs::write(&f6a, format!("{p_nx}\n")).unwrap();
        let r6a = sync_grokbuild_usage_from_roots(&db6a, std::slice::from_ref(&s6a))?;
        assert_eq!((r6a.imported, r6a.errors.len()), (0, 0));
        let sum6a = db6a.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum6a.total_requests, sum6a.total_output_tokens), (1, 215));

        // 6b: `... -> p:N(30/100) -> [N(30/100), N(30/100)]` -> 追加的独立双胞胎 N 必须计费为 `2 / 315`！
        let (s6b, f6b) = make_session_file("p31-6b-twin-after-promotion");
        let db6b = Database::memory()?;
        let pn100 = grok_turn_line(ts_iso, Some("p6"), single_model_usage("N", 30, 100));
        let n100 = grok_turn_line(ts_iso, None, single_model_usage("N", 30, 100));
        fs::write(&f6b, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db6b, std::slice::from_ref(&s6b))?;
        assert_eq!(db6b.rollup_and_prune(30)?, 1);
        force_rescan(&db6b, &f6b)?;
        fs::write(&f6b, format!("{pm15}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db6b, std::slice::from_ref(&s6b))?;
        force_rescan(&db6b, &f6b)?;
        fs::write(&f6b, format!("{idl_mn}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db6b, std::slice::from_ref(&s6b))?;
        force_rescan(&db6b, &f6b)?;
        fs::write(&f6b, format!("{pn100}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db6b, std::slice::from_ref(&s6b))?;
        force_rescan(&db6b, &f6b)?;
        fs::write(&f6b, format!("{n100}\n{n100}\n")).unwrap();
        let r6b = sync_grokbuild_usage_from_roots(&db6b, std::slice::from_ref(&s6b))?;
        assert_eq!((r6b.imported, r6b.errors.len()), (1, 0));
        let sum6b = db6b.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum6b.total_requests, sum6b.total_output_tokens), (2, 315));
    }

    // 7) Pass-31 P1 #7：先迁移/晋升已独立计费的存活或已剪枝无 ID 明细 X，绝不让首次稳定披露的 X 误占剩余预算并留下孤儿旧明细：
    //    `U(100/215) -> prune -> {M(100/215), X(60/200)} [live & pruned] -> p:M(100/215) -> p:{M(40/15), X(60/200)} -> p:{M(40/15), N(60/200)}` -> `2 / 415`！
    for prune_x in [false, true] {
        let tag7 = format!("p31-7-indep-idless-x-pr{prune_x}");
        let (s7, f7) = make_session_file(&tag7);
        let db7 = Database::memory()?;
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let idl_mx = grok_turn_line(ts_iso, None, two_model_usage("M", 100, 215, "X", 60, 200));
        let pm215 = grok_turn_line(ts_iso, Some("p7"), single_model_usage("M", 100, 215));
        let p_mx_corr = grok_turn_line(
            ts_iso,
            Some("p7"),
            two_model_usage("M", 40, 15, "X", 60, 200),
        );
        let p_mn = grok_turn_line(
            ts_iso,
            Some("p7"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );

        fs::write(&f7, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
        assert_eq!(db7.rollup_and_prune(30)?, 1);

        force_rescan(&db7, &f7)?;
        fs::write(&f7, format!("{idl_mx}\n")).unwrap();
        let r7_1 = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
        assert_eq!((r7_1.imported, r7_1.errors.len()), (1, 0));
        if prune_x {
            assert_eq!(db7.rollup_and_prune(30)?, 1);
        }

        force_rescan(&db7, &f7)?;
        fs::write(&f7, format!("{pm215}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?.imported,
            0
        );

        force_rescan(&db7, &f7)?;
        fs::write(&f7, format!("{p_mx_corr}\n")).unwrap();
        let r7_2 = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
        assert_eq!(r7_2.errors.len(), 0);

        force_rescan(&db7, &f7)?;
        fs::write(&f7, format!("{p_mn}\n")).unwrap();
        let r7_3 = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
        assert_eq!((r7_3.imported, r7_3.errors.len()), (0, 0));
        let sum7 = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum7.total_requests, sum7.total_output_tokens), (2, 415));
    }

    // 8) Pass-31 P1 #8：同次扫描内稳定与无 ID 规划器共享权威起源待定扣减账本（正反文件序对称争议且子模型总和绝不越界）：
    for rev8 in [false, true] {
        let tag8 = format!("p31-8-shared-pending-debit-rv{rev8}");
        let sid8 = format!("sid-{tag8}");
        let (s8, f8) = make_session_file(&tag8);
        let db8 = Database::memory()?;
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let pm15 = grok_turn_line(ts_iso, Some("p8"), single_model_usage("M", 40, 15));
        let pn200 = grok_turn_line(ts_iso, Some("p8"), single_model_usage("N", 60, 200));
        let idl_mx200 = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "X", 60, 200));

        fs::write(&f8, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;
        assert_eq!(db8.rollup_and_prune(30)?, 1);

        force_rescan(&db8, &f8)?;
        fs::write(&f8, format!("{pm15}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;

        let body8 = if rev8 {
            format!("{idl_mx200}\n{pn200}\n")
        } else {
            format!("{pn200}\n{idl_mx200}\n")
        };
        force_rescan(&db8, &f8)?;
        fs::write(&f8, &body8).unwrap();
        let r8 = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;
        assert_eq!(
            (r8.imported, r8.errors.len()),
            (0, 1),
            "Pass-31 P1 #8 (rev={rev8}): competing 60/200 claims must surface dispute"
        );
        let fp8 = grok_event_fallback_fingerprint(&sid8, &parse_grok_usage_events(&u215)[0]);
        let slot8 = format!("grok_session:{sid8}:fallback:{fp8}");
        let conn8 = lock_conn!(db8.conn);
        let kids8 = load_canonical_covered_children_by_model_on_conn(
            &conn8,
            &sid8,
            &["p8".to_string()],
            Some(&slot8),
            &fp8,
        )?;
        let sum_kids8: (u64, u64) = kids8.values().fold((0, 0), |acc, c| {
            (acc.0 + u64::from(c.0), acc.1 + u64::from(c.1))
        });
        assert_eq!(sum_kids8, (40, 15));
    }

    // 9) Pass-31 P1 #9：共享槽位跨 p/q 修正同步与权威起源读取，绝不让 q 上的旧拷贝覆盖已修正的共享槽位（覆盖双晋升序 + p:X 对照）：
    for pq_order in [true, false] {
        let tag9 = format!("p31-9-shared-slot-pq-{pq_order}");
        let (s9, f9) = make_session_file(&tag9);
        let db9 = Database::memory()?;
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let idl_mn = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 30, 100));
        let pm15 = grok_turn_line(ts_iso, Some("p9"), single_model_usage("M", 40, 15));
        let qn100 = grok_turn_line(ts_iso, Some("q9"), single_model_usage("N", 30, 100));
        let pm115 = grok_turn_line(ts_iso, Some("p9"), single_model_usage("M", 70, 115));
        let qx100 = grok_turn_line(ts_iso, Some("q9"), single_model_usage("X", 30, 100));

        fs::write(&f9, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?;
        assert_eq!(db9.rollup_and_prune(30)?, 1);

        force_rescan(&db9, &f9)?;
        fs::write(&f9, format!("{idl_mn}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?;

        let prom9 = if pq_order {
            format!("{pm15}\n{qn100}\n")
        } else {
            format!("{qn100}\n{pm15}\n")
        };
        force_rescan(&db9, &f9)?;
        fs::write(&f9, &prom9).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?.imported,
            0
        );

        force_rescan(&db9, &f9)?;
        fs::write(&f9, format!("{pm115}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?.imported,
            0
        );

        force_rescan(&db9, &f9)?;
        fs::write(&f9, format!("{qx100}\n")).unwrap();
        let r9_qx = sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?;
        assert_eq!((r9_qx.imported, r9_qx.errors.len()), (1, 0));
        let sum9 = db9.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum9.total_requests, sum9.total_output_tokens), (2, 315));
    }

    include!("scenarios/slot_contention.rs");
    Ok(())
}
