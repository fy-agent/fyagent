use super::*;

#[test]
fn grok_pass29_all_static_verification_regressions() -> Result<(), AppError> {
    let root = tempfile::tempdir().expect("grok root p29");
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
    let three_model_usage = |m1: &str,
                             i1: u64,
                             o1: u64,
                             m2: &str,
                             i2: u64,
                             o2: u64,
                             m3: &str,
                             i3: u64,
                             o3: u64|
     -> serde_json::Value {
        serde_json::json!({
            "inputTokens": i1 + i2 + i3,
            "outputTokens": o1 + o2 + o3,
            "cachedReadTokens": 0,
            "modelUsage": {
                m1: { "inputTokens": i1, "outputTokens": o1, "cachedReadTokens": 0 },
                m2: { "inputTokens": i2, "outputTokens": o2, "cachedReadTokens": 0 },
                m3: { "inputTokens": i3, "outputTokens": o3, "cachedReadTokens": 0 }
            }
        })
    };

    let ts_iso = "2020-06-01T12:00:00.000Z";
    let ts_epoch = chrono::DateTime::parse_from_rfc3339(ts_iso)
        .unwrap()
        .timestamp();
    let unit_sep = char::from(31u8);

    // 1) Pass-29 P1 #1：旧前缀截断 `[100,140]->[140]`、恢复 `[140]->[100,140]`、前置重复 `[100,100,140]` 及未变 `[100,140,100]`
    //    在调价/删价后均 100% 保留历史完整计价；而等终端新追加 `A(100) -> [A(100), B(140), A(100)]` 真实折返则精确重置！
    {
        let m_priced = "pass29-tariff-model";
        let read_price = |db: &Database| -> Result<(String, i64, i64), AppError> {
            Ok(lock_conn!(db.conn).query_row(
                "SELECT total_cost_usd, COALESCE(cost_complete, -1), output_tokens
                 FROM proxy_request_logs WHERE data_source = 'grok_session'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?)
        };
        let obs100 = grok_turn_line(ts_iso, Some("p1"), single_model_usage(m_priced, 1000, 100));
        let obs140 = grok_turn_line(ts_iso, Some("p1"), single_model_usage(m_priced, 1000, 140));

        // 1a) `[100, 140]` @ $1/M -> 调价 $2/M 后仅保留 `[140]`、前置重复 `[100, 100, 140]`、删价后保留 `[140]` 及恢复 `[100, 140]`
        let (s1a, f1a) = make_session_file("p29-1a-prefix-truncate");
        let db1a = Database::memory()?;
        lock_conn!(db1a.conn).execute(
            "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES (?1, ?1, '1', '1')",
            [m_priced],
        )?;
        fs::write(&f1a, format!("{obs100}\n{obs140}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db1a, std::slice::from_ref(&s1a))?;
        assert_eq!(read_price(&db1a)?, ("0.00114".to_string(), 1, 140));

        lock_conn!(db1a.conn).execute(
            "UPDATE model_pricing SET input_cost_per_million = '2', output_cost_per_million = '2' WHERE model_id = ?1",
            [m_priced],
        )?;
        force_rescan(&db1a, &f1a)?;
        fs::write(&f1a, format!("{obs140}\n")).unwrap();
        let r1a_trunc = sync_grokbuild_usage_from_roots(&db1a, std::slice::from_ref(&s1a))?;
        assert_eq!((r1a_trunc.imported, r1a_trunc.skipped), (0, 1));
        assert_eq!(read_price(&db1a)?, ("0.00114".to_string(), 1, 140));

        force_rescan(&db1a, &f1a)?;
        fs::write(&f1a, format!("{obs100}\n{obs100}\n{obs140}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db1a, std::slice::from_ref(&s1a))?;
        assert_eq!(read_price(&db1a)?, ("0.00114".to_string(), 1, 140));

        lock_conn!(db1a.conn)
            .execute("DELETE FROM model_pricing WHERE model_id = ?1", [m_priced])?;
        force_rescan(&db1a, &f1a)?;
        fs::write(&f1a, format!("{obs140}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db1a, std::slice::from_ref(&s1a))?;
        assert_eq!(read_price(&db1a)?, ("0.00114".to_string(), 1, 140));

        force_rescan(&db1a, &f1a)?;
        fs::write(&f1a, format!("{obs100}\n{obs140}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db1a, std::slice::from_ref(&s1a))?;
        assert_eq!(read_price(&db1a)?, ("0.00114".to_string(), 1, 140));

        // 1b) 未变 `[100, 140, 100]` @ $1/M -> 调价 $2/M 后重扫未变、截断至 `[100]`、再恢复 `[100, 140, 100]` 均保持 $0.0011！
        let (s1b, f1b) = make_session_file("p29-1b-unchanged-bounce-tariff");
        let db1b = Database::memory()?;
        lock_conn!(db1b.conn).execute(
            "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES (?1, ?1, '1', '1')",
            [m_priced],
        )?;
        fs::write(&f1b, format!("{obs100}\n{obs140}\n{obs100}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db1b, std::slice::from_ref(&s1b))?;
        assert_eq!(read_price(&db1b)?, ("0.0011".to_string(), 1, 100));

        lock_conn!(db1b.conn).execute(
            "UPDATE model_pricing SET input_cost_per_million = '2', output_cost_per_million = '2' WHERE model_id = ?1",
            [m_priced],
        )?;
        force_rescan(&db1b, &f1b)?;
        let r1b_same = sync_grokbuild_usage_from_roots(&db1b, std::slice::from_ref(&s1b))?;
        assert_eq!((r1b_same.imported, r1b_same.skipped), (0, 3));
        assert_eq!(read_price(&db1b)?, ("0.0011".to_string(), 1, 100));

        force_rescan(&db1b, &f1b)?;
        fs::write(&f1b, format!("{obs100}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db1b, std::slice::from_ref(&s1b))?;
        assert_eq!(read_price(&db1b)?, ("0.0011".to_string(), 1, 100));

        force_rescan(&db1b, &f1b)?;
        fs::write(&f1b, format!("{obs100}\n{obs140}\n{obs100}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db1b, std::slice::from_ref(&s1b))?;
        assert_eq!(read_price(&db1b)?, ("0.0011".to_string(), 1, 100));

        // 1c) 等终端真实新增 `A -> B -> A` 折返：先扫 `[100]` @ $1/M（已落库 100, $0.0011），调价 $2/M 后追加为 `[100, 140, 100]`（终端仍为 100） -> 重置为 $0.0022！
        let (s1c, f1c) = make_session_file("p29-1c-equal-terminal-new-bounce");
        let db1c = Database::memory()?;
        lock_conn!(db1c.conn).execute(
            "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES (?1, ?1, '1', '1')",
            [m_priced],
        )?;
        fs::write(&f1c, format!("{obs100}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db1c, std::slice::from_ref(&s1c))?;
        assert_eq!(read_price(&db1c)?, ("0.0011".to_string(), 1, 100));

        lock_conn!(db1c.conn).execute(
            "UPDATE model_pricing SET input_cost_per_million = '2', output_cost_per_million = '2' WHERE model_id = ?1",
            [m_priced],
        )?;
        force_rescan(&db1c, &f1c)?;
        fs::write(&f1c, format!("{obs100}\n{obs140}\n{obs100}\n")).unwrap();
        let r1c_bounce = sync_grokbuild_usage_from_roots(&db1c, std::slice::from_ref(&s1c))?;
        assert_eq!(r1c_bounce.imported, 1);
        assert_eq!(read_price(&db1c)?, ("0.0022".to_string(), 1, 100));
    }

    // 2) Pass-29 P1 #2：保留已剪枝 `p:U(100/215)` 原行并追加 `p:{M(40/15), N(60/200)}`（双行序 + 二次剪枝） -> 释放被抑制归档占位，恒为 `1 / 215`！
    {
        let pu = grok_turn_line(ts_iso, Some("p2"), top_unk(100, 215));
        let pmn = grok_turn_line(
            ts_iso,
            Some("p2"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        for (ord_tag, u_first) in [("u-then-mn", true), ("mn-then-u", false)] {
            let tag2 = format!("p29-2-supp-arch-unk-{ord_tag}");
            let (s2, f2) = make_session_file(&tag2);
            let db2 = Database::memory()?;
            let sid2 = format!("sid-{tag2}");
            fs::write(&f2, format!("{pu}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?.imported,
                1
            );
            assert_eq!(db2.rollup_and_prune(30)?, 1);

            let body2 = if u_first {
                format!("{pu}\n{pmn}\n")
            } else {
                format!("{pmn}\n{pu}\n")
            };
            force_rescan(&db2, &f2)?;
            fs::write(&f2, &body2).unwrap();
            let r2 = sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?;
            assert_eq!((r2.imported, r2.skipped, r2.errors.len()), (0, 3, 0));
            let live_cnt2: i64 = lock_conn!(db2.conn).query_row(
                "SELECT COUNT(*) FROM proxy_request_logs",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(live_cnt2, 0);
            let fwd_target2: String = lock_conn!(db2.conn).query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("grok_session:{sid2}:p2:unknown")],
                |r| r.get(0),
            )?;
            assert_eq!(fwd_target2, format!("grok_session:{sid2}:p2:M"));
            let sum2 = db2.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum2.total_requests, sum2.total_output_tokens), (1, 215));

            assert_eq!(db2.rollup_and_prune(30)?, 0);
            force_rescan(&db2, &f2)?;
            let r2_rep = sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?;
            assert_eq!(
                (r2_rep.imported, r2_rep.skipped, r2_rep.errors.len()),
                (0, 3, 0)
            );
            let sum2_after = db2.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum2_after.total_requests, sum2_after.total_output_tokens),
                (1, 215)
            );
        }
    }

    // 3) Pass-29 P1 #3：省略单模型稳定中间态 `U(100/215) -> prune -> M(100/215 或 40/15) -> p:{M(40/15), N(60/200)}`，
    //    必须在**首次**稳定分裂扫描即完成溯源转移与同轮兄弟 N 覆盖（1 / 215，0 存活明细，完整预算标记与双模型后缀）！
    {
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let m215 = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 215));
        let m15 = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 15));
        let p_split = grok_turn_line(
            ts_iso,
            Some("p3"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        for (m_tag, mid_line) in [("m215-nonexact", &m215), ("m15-exact", &m15)] {
            let tag3 = format!("p29-3-direct-split-prom-{m_tag}");
            let (s3, f3) = make_session_file(&tag3);
            let db3 = Database::memory()?;
            let sid3 = format!("sid-{tag3}");
            fs::write(&f3, format!("{u215}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?.imported,
                1
            );
            assert_eq!(db3.rollup_and_prune(30)?, 1);

            force_rescan(&db3, &f3)?;
            fs::write(&f3, format!("{mid_line}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?.imported,
                0
            );

            force_rescan(&db3, &f3)?;
            fs::write(&f3, format!("{p_split}\n")).unwrap();
            let r3 = sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?;
            assert_eq!((r3.imported, r3.skipped, r3.errors.len()), (0, 2, 0));
            let live3: i64 = lock_conn!(db3.conn).query_row(
                "SELECT COUNT(*) FROM proxy_request_logs",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(live3, 0);
            let raw_cov3: String = lock_conn!(db3.conn).query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
                rusqlite::params![
                    GROK_ARCHIVED_UNK_COVERED_SOURCE,
                    format!("grok_session:{sid3}:p3")
                ],
                |r| r.get(0),
            )?;
            assert_eq!(
                decode_grok_archived_unk_covered_value(&raw_cov3).1,
                Some((100, 215, 0))
            );
            let sem_m3: String = lock_conn!(db3.conn).query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("grok_session:{sid3}:p3:M")],
                |r| r.get(0),
            )?;
            let sem_n3: String = lock_conn!(db3.conn).query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("grok_session:{sid3}:p3:N")],
                |r| r.get(0),
            )?;
            assert!(sem_m3.ends_with(&format!("{unit_sep}40:15:0")));
            assert!(sem_n3.ends_with(&format!("{unit_sep}60:200:0")));
            let sum3 = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum3.total_requests, sum3.total_output_tokens), (1, 215));
        }
    }

    // 4) Pass-29 P1 #4：`U(100/215) -> p:U(100/215) -> [含/不含剪枝] -> p:{M(40/15), N(60/200)} -> {M(40/15), N(60/200)}`
    //    当 prompt 先于模型到达时必须完整保留回退槽位血统，无 ID 回滚绝不双插 N！
    {
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let pu215 = grok_turn_line(ts_iso, Some("p4"), top_unk(100, 215));
        let p_split = grok_turn_line(
            ts_iso,
            Some("p4"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        let idless_split = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 60, 200));
        for (prune_pu, exp_req) in [(false, 2u64), (true, 1u64)] {
            let tag4 = format!("p29-4-pu-before-model-{prune_pu}");
            let (s4, f4) = make_session_file(&tag4);
            let db4 = Database::memory()?;
            fs::write(&f4, format!("{u215}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?.imported,
                1
            );
            force_rescan(&db4, &f4)?;
            fs::write(&f4, format!("{pu215}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
            if prune_pu {
                assert_eq!(db4.rollup_and_prune(30)?, 1);
            }
            force_rescan(&db4, &f4)?;
            fs::write(&f4, format!("{p_split}\n")).unwrap();
            let r4_sp = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
            assert_eq!(r4_sp.errors.len(), 0);

            force_rescan(&db4, &f4)?;
            fs::write(&f4, format!("{idless_split}\n")).unwrap();
            let r4_rb = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
            assert_eq!((r4_rb.imported, r4_rb.errors.len()), (0, 0));
            let sum4 = db4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum4.total_requests, sum4.total_output_tokens),
                (exp_req, 215)
            );
        }
    }

    // 5) Pass-29 P1 #5：真实回退 `Z(40/15) -> [含/不含剪枝] -> p:{A(60/200), Z(40/15)} -> {A(60/200), Z(40/15)}`：
    //    字典序排在 `Z` 之前的新模型 `A` 必须在首次稳定分裂扫描结束时（回滚前）即拥有反向回退别名，立即无 ID 回滚保持 `2 / 215`！
    {
        let z_only = grok_turn_line(ts_iso, None, single_model_usage("Z", 40, 15));
        let p_az = grok_turn_line(
            ts_iso,
            Some("p5"),
            two_model_usage("A", 60, 200, "Z", 40, 15),
        );
        let idless_az = grok_turn_line(ts_iso, None, two_model_usage("A", 60, 200, "Z", 40, 15));
        for prune_z in [false, true] {
            let tag5 = format!("p29-5-lexical-first-sibling-{prune_z}");
            let (s5, f5) = make_session_file(&tag5);
            let db5 = Database::memory()?;
            let sid5 = format!("sid-{tag5}");
            let fp5 = grok_event_fallback_fingerprint(&sid5, &parse_grok_usage_events(&z_only)[0]);
            fs::write(&f5, format!("{z_only}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?.imported,
                1
            );
            if prune_z {
                assert_eq!(db5.rollup_and_prune(30)?, 1);
            }
            force_rescan(&db5, &f5)?;
            fs::write(&f5, format!("{p_az}\n")).unwrap();
            let r5_sp = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
            assert_eq!(r5_sp.errors.len(), 0);
            // 回滚前直接核验字典序在前的 `A` 已建立反向回退别名！
            let alias_a_target: String = lock_conn!(db5.conn).query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [format!("grok_session:{sid5}:fallback:{fp5}:A")],
                |r| r.get(0),
            )?;
            assert_eq!(alias_a_target, format!("grok_session:{sid5}:p5:A"));

            force_rescan(&db5, &f5)?;
            fs::write(&f5, format!("{idless_az}\n")).unwrap();
            let r5_rb = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
            assert_eq!((r5_rb.imported, r5_rb.errors.len()), (0, 0));
            let sum5 = db5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum5.total_requests, sum5.total_output_tokens), (2, 215));
        }
    }

    // 6) Pass-29 P1 #6：`U(100/215) -> prune -> p:M(40/15) -> {M(40/15), N(60/200)}`（在兄弟 N 首次披露前移除 prompt） -> 保持 `1 / 215`！
    {
        let (s6, f6) = make_session_file("p29-6-direct-stable-then-idless-split");
        let db6 = Database::memory()?;
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let pm15 = grok_turn_line(ts_iso, Some("p6"), single_model_usage("M", 40, 15));
        let idless_mn = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 60, 200));
        fs::write(&f6, format!("{u215}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?.imported,
            1
        );
        assert_eq!(db6.rollup_and_prune(30)?, 1);
        force_rescan(&db6, &f6)?;
        fs::write(&f6, format!("{pm15}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?.imported,
            0
        );
        force_rescan(&db6, &f6)?;
        fs::write(&f6, format!("{idless_mn}\n")).unwrap();
        let r6 = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
        assert_eq!((r6.imported, r6.errors.len()), (0, 0));
        let sum6 = db6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum6.total_requests, sum6.total_output_tokens), (1, 215));
    }

    // 7) Pass-29 P1 #7：首次披露即强制执行归档预算与唯一子集准入（单行分裂、两行追加、无 ID 分裂均精确计入超预算 N 为 `2 / 210`；不可判定子集保留争议告警）！
    {
        let pu10 = grok_turn_line(ts_iso, Some("p7"), top_unk(40, 10));
        let pm10 = grok_turn_line(ts_iso, Some("p7"), single_model_usage("M", 40, 10));
        let p_mn210 = grok_turn_line(
            ts_iso,
            Some("p7"),
            two_model_usage("M", 40, 10, "N", 60, 200),
        );
        for (c7_tag, body7) in [
            ("two-line-append", format!("{pm10}\n{p_mn210}\n")),
            ("single-line-split", format!("{p_mn210}\n")),
        ] {
            let (s7, f7) = make_session_file(&format!("p29-7-{c7_tag}"));
            let db7 = Database::memory()?;
            fs::write(&f7, format!("{pu10}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?.imported,
                1
            );
            assert_eq!(db7.rollup_and_prune(30)?, 1);
            force_rescan(&db7, &f7)?;
            fs::write(&f7, &body7).unwrap();
            let r7 = sync_grokbuild_usage_from_roots(&db7, std::slice::from_ref(&s7))?;
            assert_eq!((r7.imported, r7.errors.len()), (1, 0));
            let sum7 = db7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!((sum7.total_requests, sum7.total_output_tokens), (2, 210));
        }
        // 无 ID 单例回退分支同样强制预算准入：`U(40/10) -> prune -> {M(40/10), N(60/200)}` -> `2 / 210`
        let (s7_idl, f7_idl) = make_session_file("p29-7-idless-first-split");
        let db7_idl = Database::memory()?;
        let u10_idl = grok_turn_line(ts_iso, None, top_unk(40, 10));
        let mn210_idl = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 10, "N", 60, 200));
        fs::write(&f7_idl, format!("{u10_idl}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db7_idl, std::slice::from_ref(&s7_idl))?;
        assert_eq!(db7_idl.rollup_and_prune(30)?, 1);
        force_rescan(&db7_idl, &f7_idl)?;
        fs::write(&f7_idl, format!("{mn210_idl}\n")).unwrap();
        let r7_idl = sync_grokbuild_usage_from_roots(&db7_idl, std::slice::from_ref(&s7_idl))?;
        assert_eq!((r7_idl.imported, r7_idl.errors.len()), (1, 0));
        let sum7_idl = db7_idl.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum7_idl.total_requests, sum7_idl.total_output_tokens),
            (2, 210)
        );

        // 无可证子集对照：`p:U(40/10) -> prune -> p:{M(30/8), N(30/8)}` -> 上报争议且不消费 `p:unknown`（保持 `1 / 10`）！
        let (s7_ind, f7_ind) = make_session_file("p29-7-indeterminate-subset");
        let db7_ind = Database::memory()?;
        fs::write(&f7_ind, format!("{pu10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db7_ind, std::slice::from_ref(&s7_ind))?;
        assert_eq!(db7_ind.rollup_and_prune(30)?, 1);
        let p_ind = grok_turn_line(ts_iso, Some("p7"), two_model_usage("M", 30, 8, "N", 30, 8));
        force_rescan(&db7_ind, &f7_ind)?;
        fs::write(&f7_ind, format!("{p_ind}\n")).unwrap();
        let r7_ind = sync_grokbuild_usage_from_roots(&db7_ind, std::slice::from_ref(&s7_ind))?;
        assert_eq!((r7_ind.imported, r7_ind.errors.len()), (0, 1));
        let sum7_ind = db7_ind.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum7_ind.total_requests, sum7_ind.total_output_tokens),
            (1, 10)
        );
    }

    // 8) Pass-29 P1 #8：无中间 G-only 扫描，首次披露即混入 `[p(B):X(10/5), p(G):M(40/15)]`（双哈希序 × 双行序），
    //    随后展开 `[p(B):X(10/5), p(G):{M(40/15), N(60/200)}]` -> 恒为 `2 / 220`！
    {
        for (hash_tag, want_b_smaller) in [("fpB-lt-fpG", true), ("fpB-gt-fpG", false)] {
            for (line_tag, b_first) in [("b-first", true), ("g-first", false)] {
                let tag8 = format!("p29-8-init-claim-{hash_tag}-{line_tag}");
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
                        prompt_id: "p8".to_string(),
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

                let g_u = grok_turn_line(g_iso, Some("p8"), top_unk(100, 215));
                fs::write(&f8, format!("{g_u}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?.imported,
                    1
                );
                assert_eq!(db8.rollup_and_prune(30)?, 1);

                let b_x = grok_turn_line(b_iso, Some("p8"), single_model_usage("X", 10, 5));
                let g_m = grok_turn_line(g_iso, Some("p8"), single_model_usage("M", 40, 15));
                let first_mix = if b_first {
                    format!("{b_x}\n{g_m}\n")
                } else {
                    format!("{g_m}\n{b_x}\n")
                };
                force_rescan(&db8, &f8)?;
                fs::write(&f8, &first_mix).unwrap();
                let r8_1 = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;
                assert_eq!((r8_1.imported, r8_1.errors.len()), (1, 0));
                let sum8_1 = db8.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum8_1.total_requests, sum8_1.total_output_tokens),
                    (2, 220)
                );

                let g_mn = grok_turn_line(
                    g_iso,
                    Some("p8"),
                    two_model_usage("M", 40, 15, "N", 60, 200),
                );
                let second_mix = if b_first {
                    format!("{b_x}\n{g_mn}\n")
                } else {
                    format!("{g_mn}\n{b_x}\n")
                };
                force_rescan(&db8, &f8)?;
                fs::write(&f8, &second_mix).unwrap();
                let r8_2 = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;
                assert_eq!((r8_2.imported, r8_2.errors.len()), (0, 0));
                let sum8_2 = db8.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum8_2.total_requests, sum8_2.total_output_tokens),
                    (2, 220)
                );
            }
        }
    }

    // 9) Pass-29 P1 #9：`U(100/215) -> prune -> {M(40/15), N(60/200)} -> p:{M(40/15), N(60/200)} -> p:{M(40/15), N(60/200), X(10/5)}`：
    //    两个无 ID 子模型、共享槽位及晋升后稳定 prompt 均保持有界预算 `Some((100, 215, 0))`，新增 X 正常计费 `2 / 220`！
    {
        let (s9, f9) = make_session_file("p29-9-secondary-idless-budget");
        let db9 = Database::memory()?;
        let sid9 = "sid-p29-9-secondary-idless-budget";
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let fp9 = grok_event_fallback_fingerprint(sid9, &parse_grok_usage_events(&u215)[0]);
        let idless_mn = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 60, 200));
        let p_mn = grok_turn_line(
            ts_iso,
            Some("p9"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        let p_mnx = grok_turn_line(
            ts_iso,
            Some("p9"),
            three_model_usage("M", 40, 15, "N", 60, 200, "X", 10, 5),
        );

        fs::write(&f9, format!("{u215}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?;
        assert_eq!(db9.rollup_and_prune(30)?, 1);

        force_rescan(&db9, &f9)?;
        fs::write(&f9, format!("{idless_mn}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?.imported,
            0
        );
        for cov_k in [
            format!("grok_session:{sid9}:fallback:{fp9}:M"),
            format!("grok_session:{sid9}:fallback:{fp9}:N"),
            format!("grok_session:{sid9}:fallback:{fp9}"),
        ] {
            let raw: String = lock_conn!(db9.conn).query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
                rusqlite::params![GROK_ARCHIVED_UNK_COVERED_SOURCE, &cov_k],
                |r| r.get(0),
            )?;
            assert_eq!(
                decode_grok_archived_unk_covered_value(&raw),
                (fp9.as_str(), Some((100, 215, 0))),
                "Pass-29 P1 #9: {cov_k} 必须携带精确有界预算 100:215:0"
            );
        }

        force_rescan(&db9, &f9)?;
        fs::write(&f9, format!("{p_mn}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?.imported,
            0
        );
        let p_raw: String = lock_conn!(db9.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
            rusqlite::params![
                GROK_ARCHIVED_UNK_COVERED_SOURCE,
                format!("grok_session:{sid9}:p9")
            ],
            |r| r.get(0),
        )?;
        assert_eq!(
            decode_grok_archived_unk_covered_value(&p_raw),
            (fp9.as_str(), Some((100, 215, 0)))
        );

        force_rescan(&db9, &f9)?;
        fs::write(&f9, format!("{p_mnx}\n")).unwrap();
        let r9_x = sync_grokbuild_usage_from_roots(&db9, std::slice::from_ref(&s9))?;
        assert_eq!((r9_x.imported, r9_x.errors.len()), (1, 0));
        let sum9 = db9.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum9.total_requests, sum9.total_output_tokens), (2, 220));
    }

    // 10) Pass-29 P1 #10：跨快照对账已覆盖兄弟份额（Reuse 省略 `M` 不重置预算 `2 / 15`；Overcharge 恢复/截断/单批均精确覆盖 `M+N` 并计费 `X` 为 `2 / 220`）！
    {
        // Reuse: `p:U(40/10) -> prune -> p:M(40/10) -> p:N(20/5) -> p:{M(40/10), N(20/5)}` -> `2 / 15`
        let (s10r, f10r) = make_session_file("p29-10-reuse-omitted-m");
        let db10r = Database::memory()?;
        let pu10 = grok_turn_line(ts_iso, Some("p10r"), top_unk(40, 10));
        let pm10 = grok_turn_line(ts_iso, Some("p10r"), single_model_usage("M", 40, 10));
        let pn5 = grok_turn_line(ts_iso, Some("p10r"), single_model_usage("N", 20, 5));
        let p_mn15 = grok_turn_line(
            ts_iso,
            Some("p10r"),
            two_model_usage("M", 40, 10, "N", 20, 5),
        );
        fs::write(&f10r, format!("{pu10}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db10r, std::slice::from_ref(&s10r))?;
        assert_eq!(db10r.rollup_and_prune(30)?, 1);
        force_rescan(&db10r, &f10r)?;
        fs::write(&f10r, format!("{pm10}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db10r, std::slice::from_ref(&s10r))?.imported,
            0
        );
        force_rescan(&db10r, &f10r)?;
        fs::write(&f10r, format!("{pn5}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db10r, std::slice::from_ref(&s10r))?.imported,
            1
        );
        force_rescan(&db10r, &f10r)?;
        fs::write(&f10r, format!("{p_mn15}\n")).unwrap();
        let r10r = sync_grokbuild_usage_from_roots(&db10r, std::slice::from_ref(&s10r))?;
        assert_eq!((r10r.imported, r10r.errors.len()), (0, 0));
        let sum10r = db10r.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum10r.total_requests, sum10r.total_output_tokens), (2, 15));

        // Overcharge (restored, truncated, batched): `2 / 220`
        let pu215 = grok_turn_line(ts_iso, Some("p10o"), top_unk(100, 215));
        let pm15 = grok_turn_line(ts_iso, Some("p10o"), single_model_usage("M", 40, 15));
        let p_mn215 = grok_turn_line(
            ts_iso,
            Some("p10o"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        let pn200 = grok_turn_line(ts_iso, Some("p10o"), single_model_usage("N", 60, 200));
        let px5 = grok_turn_line(ts_iso, Some("p10o"), single_model_usage("X", 10, 5));
        for (o_tag, pre_m, final_body) in [
            ("restored", true, format!("{p_mn215}\n{px5}\n")),
            ("truncated", true, format!("{pn200}\n{px5}\n")),
            ("batched", false, format!("{p_mn215}\n{px5}\n")),
        ] {
            let (s10o, f10o) = make_session_file(&format!("p29-10-overcharge-{o_tag}"));
            let db10o = Database::memory()?;
            fs::write(&f10o, format!("{pu215}\n")).unwrap();
            let _ = sync_grokbuild_usage_from_roots(&db10o, std::slice::from_ref(&s10o))?;
            assert_eq!(db10o.rollup_and_prune(30)?, 1);
            if pre_m {
                force_rescan(&db10o, &f10o)?;
                fs::write(&f10o, format!("{pm15}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db10o, std::slice::from_ref(&s10o))?.imported,
                    0
                );
            }
            force_rescan(&db10o, &f10o)?;
            fs::write(&f10o, &final_body).unwrap();
            let r10o = sync_grokbuild_usage_from_roots(&db10o, std::slice::from_ref(&s10o))?;
            assert_eq!((r10o.imported, r10o.errors.len()), (1, 0));
            let sum10o = db10o.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum10o.total_requests, sum10o.total_output_tokens),
                (2, 220)
            );
        }
    }

    include!("scenarios/upgrade_contention.rs");
    Ok(())
}
