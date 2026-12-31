use super::*;

#[test]
fn grok_pass30_all_static_verification_regressions() -> Result<(), AppError> {
    let root = tempfile::tempdir().expect("grok root p30");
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

    // 1) Pass-30 P1 #1：`p(G):U(100/215) -> prune -> p(B):X(10/5) -> [p(B):X(10/5), p(G):{M(40/15), N(60/200)}]`
    //    覆盖保留/不保留旧 `p(G):U`、双哈希序、双行序及二次剪枝复扫，恒为 `2 / 220`！
    {
        for (h_tag, want_b_lt_g) in [("bltg", true), ("bgtg", false)] {
            for retain_u in [false, true] {
                for b_first in [true, false] {
                    let tag1 = format!("p30-1-{h_tag}-u{retain_u}-bf{b_first}");
                    let sid1 = format!("sid-{tag1}");
                    let (ts_g, ts_b) = find_ordered_ts_pair(&sid1, want_b_lt_g);
                    let (s1, f1) = make_session_file(&tag1);
                    let db1 = Database::memory()?;

                    let pg_u = grok_turn_line(&ts_g, Some("p1"), top_unk(100, 215));
                    let pb_x = grok_turn_line(&ts_b, Some("p1"), single_model_usage("X", 10, 5));
                    let pg_mn = grok_turn_line(
                        &ts_g,
                        Some("p1"),
                        two_model_usage("M", 40, 15, "N", 60, 200),
                    );

                    fs::write(&f1, format!("{pg_u}\n")).unwrap();
                    assert_eq!(
                        sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?.imported,
                        1
                    );
                    assert_eq!(db1.rollup_and_prune(30)?, 1);

                    let mid_body = if retain_u {
                        format!("{pg_u}\n{pb_x}\n")
                    } else {
                        format!("{pb_x}\n")
                    };
                    force_rescan(&db1, &f1)?;
                    fs::write(&f1, &mid_body).unwrap();
                    let r1_mid = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
                    assert_eq!((r1_mid.imported, r1_mid.errors.len()), (1, 0));

                    let mut final_lines = Vec::new();
                    if retain_u {
                        final_lines.push(pg_u.as_str());
                    }
                    if b_first {
                        final_lines.push(pb_x.as_str());
                        final_lines.push(pg_mn.as_str());
                    } else {
                        final_lines.push(pg_mn.as_str());
                        final_lines.push(pb_x.as_str());
                    }
                    let final_body = final_lines.join("\n") + "\n";
                    force_rescan(&db1, &f1)?;
                    fs::write(&f1, &final_body).unwrap();
                    let r1_fin = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
                    assert_eq!((r1_fin.imported, r1_fin.errors.len()), (0, 0));
                    let sum1 = db1.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                    assert_eq!((sum1.total_requests, sum1.total_output_tokens), (2, 220));

                    // 二次剪枝并复扫仍恒为 `2 / 220`！
                    assert_eq!(db1.rollup_and_prune(30)?, 1);
                    force_rescan(&db1, &f1)?;
                    let r1_post = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
                    assert_eq!((r1_post.imported, r1_post.errors.len()), (0, 0));
                    let sum1_post =
                        db1.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                    assert_eq!(
                        (sum1_post.total_requests, sum1_post.total_output_tokens),
                        (2, 220)
                    );
                }
            }
        }
    }

    // 2) Pass-30 P1 #2：剪枝边界处的唯一等计数跨时刻占位升级 `p(T0):U(100/10) -> prune -> [p(T0):U(100/10), p(T1):M(100/10)]`（及不保留 U、双哈希序）：
    //    与未剪枝存活契约一致核销为 `1 / 10`，同时保留 `G+B` 并存时 `B` 的独立计费 `2 / 220`！
    {
        for (h_tag, want_t1_lt_t0) in [("t1ltt0", true), ("t1gtt0", false)] {
            for retain_u in [true, false] {
                let tag2 = format!("p30-2-{h_tag}-u{retain_u}");
                let sid2 = format!("sid-{tag2}");
                let (t0, t1) = find_ordered_ts_pair(&sid2, want_t1_lt_t0);
                let (s2, f2) = make_session_file(&tag2);
                let db2 = Database::memory()?;

                let u_t0 = grok_turn_line(&t0, Some("p2"), top_unk(100, 10));
                let m_t1 = grok_turn_line(&t1, Some("p2"), single_model_usage("M", 100, 10));
                fs::write(&f2, format!("{u_t0}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?.imported,
                    1
                );
                assert_eq!(db2.rollup_and_prune(30)?, 1);

                let body2 = if retain_u {
                    format!("{u_t0}\n{m_t1}\n")
                } else {
                    format!("{m_t1}\n")
                };
                force_rescan(&db2, &f2)?;
                fs::write(&f2, &body2).unwrap();
                let r2 = sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?;
                assert_eq!((r2.imported, r2.errors.len()), (0, 0));
                let sum2 = db2.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!((sum2.total_requests, sum2.total_output_tokens), (1, 10));
            }
        }
    }

    // 3) Pass-30 P1 #3：按逻辑轮次 `(encoded_prompt, base_fp)` 隔离归档预算与子模型份额：
    //    `[U(G,100/215), U(B,200/320)] -> prune -> [p(G):M(40/15), p(B):X(80/20)] -> [p(G):{M(40/15), N(60/200)}, p(B):{X(80/20), Y(120/300)}]`
    //    覆盖双哈希序 × 正反行序，校验两条独立解码预算且最终恒为 `2 / 535`！
    {
        for (h_tag, want_b_lt_g) in [("bltg", true), ("bgtg", false)] {
            for rev_mid in [false, true] {
                for rev_fin in [false, true] {
                    let tag3 = format!("p30-3-{h_tag}-m{rev_mid}-f{rev_fin}");
                    let sid3 = format!("sid-{tag3}");
                    let (ts_g, ts_b) = find_ordered_ts_pair(&sid3, want_b_lt_g);
                    let (s3, f3) = make_session_file(&tag3);
                    let db3 = Database::memory()?;

                    let ug = grok_turn_line(&ts_g, None, top_unk(100, 215));
                    let ub = grok_turn_line(&ts_b, None, top_unk(200, 320));
                    let pg_m = grok_turn_line(&ts_g, Some("p3"), single_model_usage("M", 40, 15));
                    let pb_x = grok_turn_line(&ts_b, Some("p3"), single_model_usage("X", 80, 20));
                    let pg_mn = grok_turn_line(
                        &ts_g,
                        Some("p3"),
                        two_model_usage("M", 40, 15, "N", 60, 200),
                    );
                    let pb_xy = grok_turn_line(
                        &ts_b,
                        Some("p3"),
                        two_model_usage("X", 80, 20, "Y", 120, 300),
                    );

                    fs::write(&f3, format!("{ug}\n{ub}\n")).unwrap();
                    assert_eq!(
                        sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?.imported,
                        2
                    );
                    assert_eq!(db3.rollup_and_prune(30)?, 2);

                    let mid3 = if rev_mid {
                        format!("{pb_x}\n{pg_m}\n")
                    } else {
                        format!("{pg_m}\n{pb_x}\n")
                    };
                    force_rescan(&db3, &f3)?;
                    fs::write(&f3, &mid3).unwrap();
                    let r3_mid = sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?;
                    assert_eq!((r3_mid.imported, r3_mid.errors.len()), (0, 0));

                    let fp_g =
                        grok_event_fallback_fingerprint(&sid3, &parse_grok_usage_events(&ug)[0]);
                    let fp_b =
                        grok_event_fallback_fingerprint(&sid3, &parse_grok_usage_events(&ub)[0]);
                    {
                        let conn = lock_conn!(db3.conn);
                        let cov_g = lookup_grok_stable_archived_unk_covered_on_conn(
                            &conn, &sid3, "p3", &fp_g,
                        )?;
                        let cov_b = lookup_grok_stable_archived_unk_covered_on_conn(
                            &conn, &sid3, "p3", &fp_b,
                        )?;
                        assert_eq!(cov_g.and_then(|(_, b)| b), Some((100, 215, 0)));
                        assert_eq!(cov_b.and_then(|(_, b)| b), Some((200, 320, 0)));
                    }

                    let fin3 = if rev_fin {
                        format!("{pb_xy}\n{pg_mn}\n")
                    } else {
                        format!("{pg_mn}\n{pb_xy}\n")
                    };
                    force_rescan(&db3, &f3)?;
                    fs::write(&f3, &fin3).unwrap();
                    let r3_fin = sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?;
                    assert_eq!((r3_fin.imported, r3_fin.errors.len()), (0, 0));
                    let sum3 = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                    assert_eq!((sum3.total_requests, sum3.total_output_tokens), (2, 535));
                }
            }
        }
    }

    // 4) Pass-30 P1 #4：无 ID 子模型扣减反向传播回稳定起源：
    //    `U(100/215) -> prune -> p:M(40/15) -> {M(40/15), N(60/200)} -> p:{M(40/15), X(60/200)}` -> `2 / 415`（省略 N 后再恢复 N 仍为 `2 / 415`）！
    {
        let (s4, f4) = make_session_file("p30-4-idless-debit-back-to-stable");
        let db4 = Database::memory()?;
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let pm15 = grok_turn_line(ts_iso, Some("p4"), single_model_usage("M", 40, 15));
        let idl_mn = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 60, 200));
        let p_mx = grok_turn_line(
            ts_iso,
            Some("p4"),
            two_model_usage("M", 40, 15, "X", 60, 200),
        );
        let p_mnx = grok_turn_line(
            ts_iso,
            Some("p4"),
            serde_json::json!({
                "inputTokens": 160,
                "outputTokens": 415,
                "cachedReadTokens": 0,
                "modelUsage": {
                    "M": { "inputTokens": 40, "outputTokens": 15, "cachedReadTokens": 0 },
                    "N": { "inputTokens": 60, "outputTokens": 200, "cachedReadTokens": 0 },
                    "X": { "inputTokens": 60, "outputTokens": 200, "cachedReadTokens": 0 }
                }
            }),
        );

        fs::write(&f4, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
        assert_eq!(db4.rollup_and_prune(30)?, 1);

        force_rescan(&db4, &f4)?;
        fs::write(&f4, format!("{pm15}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?.imported,
            0
        );

        force_rescan(&db4, &f4)?;
        fs::write(&f4, format!("{idl_mn}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?.imported,
            0
        );

        // N 被省略并披露超剩余预算的 X(60/200) -> 必须计费 X 为 `2 / 415`！
        force_rescan(&db4, &f4)?;
        fs::write(&f4, format!("{p_mx}\n")).unwrap();
        let r4_x = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
        assert_eq!((r4_x.imported, r4_x.errors.len()), (1, 0));
        let sum4 = db4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum4.total_requests, sum4.total_output_tokens), (2, 415));

        // 恢复 N（`p:{M, N, X}`）后 N 通过已归档 `prune_bound` 晋升跳过，总额保持 `2 / 415`！
        force_rescan(&db4, &f4)?;
        fs::write(&f4, format!("{p_mnx}\n")).unwrap();
        let r4_rest = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
        assert_eq!((r4_rest.imported, r4_rest.errors.len()), (0, 0));
        let sum4_rest = db4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum4_rest.total_requests, sum4_rest.total_output_tokens),
            (2, 415)
        );
    }

    // 5) Pass-30 P1 #5：原地修正无 ID `prune_bound` 时同步持久化 `child:` 份额：
    //    `U(100/215) -> prune -> M(100/215) -> {M(40/15), N(30/100)} -> p:{N(30/100), X(30/100)}` -> `1 / 215`！
    {
        let tag5 = "p30-5-idless-bound-child-correction";
        let sid5 = format!("sid-{tag5}");
        let (s5, f5) = make_session_file(tag5);
        let db5 = Database::memory()?;
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let m215 = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 215));
        let mn115 = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 30, 100));
        let p_nx200 = grok_turn_line(
            ts_iso,
            Some("p5"),
            two_model_usage("N", 30, 100, "X", 30, 100),
        );

        fs::write(&f5, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
        assert_eq!(db5.rollup_and_prune(30)?, 1);

        force_rescan(&db5, &f5)?;
        fs::write(&f5, format!("{m215}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?.imported,
            0
        );

        force_rescan(&db5, &f5)?;
        fs::write(&f5, format!("{mn115}\n")).unwrap();
        let r5_corr = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
        assert_eq!((r5_corr.imported, r5_corr.errors.len()), (0, 0));

        // 修正后立即验证 `prune_bound` 与 `child:` 均已更新为 `40:15:0`
        let fp5 = grok_event_fallback_fingerprint(&sid5, &parse_grok_usage_events(&u215)[0]);
        let slot5 = format!("grok_session:{sid5}:fallback:{fp5}");
        {
            let conn = lock_conn!(db5.conn);
            let bound_m: String = conn.query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("{slot5}:M")],
                |r| r.get(0),
            )?;
            assert!(
                bound_m.ends_with(":M:40:15:0"),
                "unexpected bound_m={bound_m}"
            );
            let slot_kids = list_grok_archived_unk_children_on_conn(&conn, &slot5)?;
            assert_eq!(slot_kids.get(&format!("{slot5}:M")), Some(&(40, 15, 0)));
            assert_eq!(slot_kids.get(&format!("{slot5}:N")), Some(&(30, 100, 0)));
        }

        // 仅晋升兄弟 N 并新增 X(30/100)（省略 M） -> 精确填满剩余 30/100，保持 `1 / 215`！
        force_rescan(&db5, &f5)?;
        fs::write(&f5, format!("{p_nx200}\n")).unwrap();
        let r5_prom = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
        assert_eq!((r5_prom.imported, r5_prom.errors.len()), (0, 0));
        let sum5 = db5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum5.total_requests, sum5.total_output_tokens), (1, 215));
    }

    // 6) Pass-30 P1 #6：重放独立计费并归档的兄弟明细绝不篡改为覆盖子模型：
    //    6a) `p:U(100/215) -> prune -> p:{M(100/215), X(10/5)} -> prune -> p:X(10/5) -> p:{M(40/15), N(60/200)}` -> 零告警 `2 / 220`
    //    6b) 金额变体 `p:U(100/215) -> prune -> p:{M(100/215), X(110/220)} -> prune -> p:X(110/220) -> p:{M(40/15), N(60/200)}` -> `2 / 435`
    {
        for (c6_tag, x_in, x_out, exp_out) in [
            ("small-x", 10u64, 5u64, 220u64),
            ("large-x", 110u64, 220u64, 435u64),
        ] {
            let tag6 = format!("p30-6-{c6_tag}");
            let (s6, f6) = make_session_file(&tag6);
            let db6 = Database::memory()?;
            let pu215 = grok_turn_line(ts_iso, Some("p6"), top_unk(100, 215));
            let p_mx = grok_turn_line(
                ts_iso,
                Some("p6"),
                two_model_usage("M", 100, 215, "X", x_in, x_out),
            );
            let px_only = grok_turn_line(ts_iso, Some("p6"), single_model_usage("X", x_in, x_out));
            let p_mn = grok_turn_line(
                ts_iso,
                Some("p6"),
                two_model_usage("M", 40, 15, "N", 60, 200),
            );

            fs::write(&f6, format!("{pu215}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
            assert_eq!(db6.rollup_and_prune(30)?, 1);

            force_rescan(&db6, &f6)?;
            fs::write(&f6, format!("{p_mx}\n")).unwrap();
            let r6_mx = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
            assert_eq!((r6_mx.imported, r6_mx.errors.len()), (1, 0));
            assert_eq!(db6.rollup_and_prune(30)?, 1);

            force_rescan(&db6, &f6)?;
            fs::write(&f6, format!("{px_only}\n")).unwrap();
            let r6_x = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
            assert_eq!((r6_x.imported, r6_x.errors.len()), (0, 0));

            force_rescan(&db6, &f6)?;
            fs::write(&f6, format!("{p_mn}\n")).unwrap();
            let r6_mn = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
            assert_eq!((r6_mn.imported, r6_mn.errors.len()), (0, 0));
            let sum6 = db6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum6.total_requests, sum6.total_output_tokens),
                (2, exp_out)
            );
        }
    }

    // 7) Pass-30 P1 #7：真实模型 `prune_bound` 竞争稳定认领方对称消解：
    //    `U(40/10) -> prune -> M(40/10) -> [p:M(40/10), q:M(40/10)]`（平局期间零晋升零转发） -> `[p:M(40/10), q:M(40/20)]` 两种初始序均恒为 `2 / 30`！
    {
        for p_first in [true, false] {
            let tag7 = format!("p30-7-competing-bound-pf{p_first}");
            let sid7 = format!("sid-{tag7}");
            let (s7, f7) = make_session_file(&tag7);
            let db7 = Database::memory()?;
            let u10 = grok_turn_line(ts_iso, None, top_unk(40, 10));
            let m10 = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 10));
            let pm10 = grok_turn_line(ts_iso, Some("p7"), single_model_usage("M", 40, 10));
            let qm10 = grok_turn_line(ts_iso, Some("q7"), single_model_usage("M", 40, 10));
            let qm20 = grok_turn_line(ts_iso, Some("q7"), single_model_usage("M", 40, 20));

            fs::write(&f7, format!("{u10}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
            assert_eq!(db7.rollup_and_prune(30)?, 1);

            force_rescan(&db7, &f7)?;
            fs::write(&f7, format!("{m10}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?.imported,
                0
            );

            let tie_body = if p_first {
                format!("{pm10}\n{qm10}\n")
            } else {
                format!("{qm10}\n{pm10}\n")
            };
            force_rescan(&db7, &f7)?;
            fs::write(&f7, &tie_body).unwrap();
            let r7_tie = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
            assert_eq!((r7_tie.imported, r7_tie.errors.len()), (0, 1));
            // 断言平局期间无任何赢家落库、原 `prune_bound` 未被转发
            {
                let conn = lock_conn!(db7.conn);
                let winner_rows: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id IN (?1, ?2)",
                    rusqlite::params![
                        format!("grok_session:{sid7}:p7:M"),
                        format!("grok_session:{sid7}:q7:M")
                    ],
                    |r| r.get(0),
                )?;
                assert_eq!(winner_rows, 0);
            }

            force_rescan(&db7, &f7)?;
            fs::write(&f7, format!("{pm10}\n{qm20}\n")).unwrap();
            let r7_res = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
            assert_eq!((r7_res.imported, r7_res.errors.len()), (1, 0));
            let sum7 = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum7.total_requests, sum7.total_output_tokens), (2, 30));
        }
    }

    include!("scenarios/archive_contention.rs");
    Ok(())
}
