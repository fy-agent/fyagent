use super::*;

#[test]
fn grok_pass28_proxy_window_postprune_takeover_regressions() -> Result<(), AppError> {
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

    let hex64 = "a".repeat(64);
    let shaped_m = format!("fallback:{hex64}:M");
    let t0_iso = "2020-06-01T12:00:00.250Z";
    let t0_epoch = chrono::DateTime::parse_from_rfc3339(t0_iso)
        .unwrap()
        .timestamp();
    let t20_000_iso = "2020-06-01T12:20:00.000Z";
    let t20_250_iso = "2020-06-01T12:20:00.250Z";
    let t20_epoch = chrono::DateTime::parse_from_rfc3339(t20_000_iso)
        .unwrap()
        .timestamp();
    let edge_lo_iso = chrono::DateTime::from_timestamp(t20_epoch - 600, 125_000_000)
        .unwrap()
        .to_rfc3339();
    let edge_hi_iso = chrono::DateTime::from_timestamp(t20_epoch + 600, 875_000_000)
        .unwrap()
        .to_rfc3339();
    let out_lo_iso = chrono::DateTime::from_timestamp(t20_epoch - 601, 0)
        .unwrap()
        .to_rfc3339();
    let out_hi_iso = chrono::DateTime::from_timestamp(t20_epoch + 601, 0)
        .unwrap()
        .to_rfc3339();
    let t40_iso = "2020-06-01T12:40:00.000Z";

    // (a) 剪枝前披露 `q(12:20:00.250Z)` 对照 vs 剪枝后才首次披露同秒异指纹 `q(12:20:00.250Z)`：两者必须严格收敛至同一 2 / 250！
    for (tag, disclose_before_prune) in [
        ("early-disclose-before-prune", true),
        ("late-disclose-after-prune", false),
    ] {
        let (s_root, f_path) = make_session_file(tag);
        let db = Database::memory()?;
        let sid = format!("sid-{tag}");
        let probe_s1 = GrokUsageEvent {
            created_at: t0_epoch,
            raw_timestamp: format!("{t0_epoch}.250000000"),
            prompt_id: "p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_m.clone(), GrokCounters::default())],
        };
        let fp_s1 = grok_event_fallback_fingerprint(&sid, &probe_s1);
        let stored_s1 = format!("grok_session:{sid}:p~p~plain:{shaped_m}");
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES
                (?1, '_grok_session', 'grokbuild', ?2, ?2, 100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4),
                ('proxy-grok-t20', 'p-xai', 'grokbuild', ?2, ?2, 80, 50, 0, 0, '0', '0', '0', '0', '0', 0, 200, 1, '1.0', ?5, 'proxy', ?4)",
                rusqlite::params![&stored_s1, &shaped_m, t0_epoch, &sid, t20_epoch],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1), (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &stored_s1,
                    format!("grok_session_semantic:{fp_s1}:{shaped_m}"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    &sid
                ],
            )?;
        }
        let s1_line = grok_turn_line(
            t0_iso,
            Some("p~plain"),
            single_model_usage(&shaped_m, 100, 200),
        );
        let t20_line = grok_turn_line(
            t20_000_iso,
            Some("p~p~plain"),
            single_model_usage(&shaped_m, 80, 40),
        );
        let q_same_sec =
            grok_turn_line(t20_250_iso, Some("q-late"), single_model_usage("M", 20, 10));
        if disclose_before_prune {
            fs::write(&f_path, format!("{s1_line}\n{t20_line}\n{q_same_sec}\n")).unwrap();
        } else {
            fs::write(&f_path, format!("{s1_line}\n{t20_line}\n")).unwrap();
        }
        let r1 = sync_grokbuild_usage_from_roots(&db, std::slice::from_ref(&s_root))?;
        assert_eq!(r1.errors.len(), 0);
        assert_eq!(db.rollup_and_prune(30)?, 2);

        force_rescan(&db, &f_path)?;
        fs::write(&f_path, format!("{s1_line}\n{t20_line}\n{q_same_sec}\n")).unwrap();
        let r2 = sync_grokbuild_usage_from_roots(&db, std::slice::from_ref(&s_root))?;
        assert_eq!(
            (r2.imported, r2.skipped, r2.errors.len()),
            (0, 3, 0),
            "Pass-28 P1 #9 ({tag}): 剪枝后新披露的同秒异亚秒事件 q 必须被持久代理时间窗覆盖跳过"
        );
        let sum = db.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum.total_requests, sum.total_output_tokens), (2, 250));
    }

    // (b) 启动时先执行 `rollup_and_prune` 删除代理明细，随后首次扫描此前从未读过的会话文件：
    //     校验窗口双侧精确边界 `proxy_ts ± 600`（跳过）、紧邻窗外 `proxy_ts ± 601`（绝不围绕会话观测二次扩张窗口 -> 正常导入！）与独立 `T40` 正控！
    {
        let (s_unseen, f_unseen) = make_session_file("unseen-before-startup-prune");
        let db_u = Database::memory()?;
        lock_conn!(db_u.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES ('proxy-only-t20', 'p-xai', 'grokbuild', 'M', 'M', 80, 50, 0, 0, '0', '0', '0', '0', '0', 0, 200, 1, '1.0', ?1, 'proxy', 'sid-any')",
            [t20_epoch],
        )?;
        assert_eq!(db_u.rollup_and_prune(30)?, 1);

        let e_in_lo = grok_turn_line(
            &edge_lo_iso,
            Some("p-edge-lo"),
            single_model_usage("M", 10, 11),
        );
        let e_in_hi = grok_turn_line(
            &edge_hi_iso,
            Some("p-edge-hi"),
            single_model_usage("M", 10, 13),
        );
        let e_out_lo = grok_turn_line(
            &out_lo_iso,
            Some("p-out-lo"),
            single_model_usage("M", 10, 17),
        );
        let e_out_hi = grok_turn_line(
            &out_hi_iso,
            Some("p-out-hi"),
            single_model_usage("M", 10, 19),
        );
        let e_t40 = grok_turn_line(t40_iso, Some("p-t40"), single_model_usage("M", 10, 23));
        fs::write(
            &f_unseen,
            format!("{e_in_lo}\n{e_in_hi}\n{e_out_lo}\n{e_out_hi}\n{e_t40}\n"),
        )
        .unwrap();

        let r_u = sync_grokbuild_usage_from_roots(&db_u, std::slice::from_ref(&s_unseen))?;
        assert_eq!(
            (r_u.imported, r_u.skipped, r_u.errors.len()),
            (3, 2, 0),
            "Pass-28 P1 #9: ±600s 边界内两笔必须跳过，而 ±601s 窗外两笔与 T40 必须正常入库（绝不二次扩张窗口）"
        );
        let sum_u = db_u.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_u.total_requests, sum_u.total_output_tokens),
            (4, 50 + 17 + 19 + 23)
        );
    }

    Ok(())
}

#[test]
fn grok_pass28_all_static_verification_regressions() -> Result<(), AppError> {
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

    let unit_sep = char::from(31u8);
    let hex64 = "a".repeat(64);
    let ts_iso = "2020-06-01T12:00:00.250Z";
    let ts_epoch = chrono::DateTime::parse_from_rfc3339(ts_iso)
        .unwrap()
        .timestamp();

    // 1) Pass-28 P1 #1：未修改的多观测文件 `[100, 140]`（及 `[100, 140, 100]`、尾部等计数追加 `[100, 140, 140]`）
    //    在本地调价 `$1/M -> $2/M` 与删除本地定价后重读，必须 100% 保留首插历史完整价格；而真实新发生的折返仍正常重置！
    {
        let m_priced = "pass28-tariff-stable-model";
        let (s1, f1) = make_session_file("p28-1-tariff-multiobs");
        let db1 = Database::memory()?;
        lock_conn!(db1.conn).execute(
            "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES (?1, ?1, '1', '1')",
            [m_priced],
        )?;
        let obs100 = grok_turn_line(
            ts_iso,
            Some("p-price"),
            single_model_usage(m_priced, 1000, 100),
        );
        let obs140 = grok_turn_line(
            ts_iso,
            Some("p-price"),
            single_model_usage(m_priced, 1000, 140),
        );
        fs::write(&f1, format!("{obs100}\n{obs140}\n")).unwrap();
        let r1_init = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
        assert_eq!((r1_init.imported, r1_init.skipped), (1, 1));
        let read_price = |db: &Database| -> Result<(String, i64, i64), AppError> {
            Ok(lock_conn!(db.conn).query_row(
                "SELECT total_cost_usd, COALESCE(cost_complete, -1), output_tokens
                 FROM proxy_request_logs WHERE data_source = 'grok_session'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?)
        };
        assert_eq!(read_price(&db1)?, ("0.00114".to_string(), 1, 140));

        // 调价至 $2/M 后重扫未变双行文件 -> 保持 $0.00114, complete 且 0 写入 `(0, 2)`
        lock_conn!(db1.conn).execute(
            "UPDATE model_pricing SET input_cost_per_million = '2', output_cost_per_million = '2' WHERE model_id = ?1",
            [m_priced],
        )?;
        force_rescan(&db1, &f1)?;
        let r1_rate2 = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
        assert_eq!((r1_rate2.imported, r1_rate2.skipped), (0, 2));
        assert_eq!(read_price(&db1)?, ("0.00114".to_string(), 1, 140));

        // 追加等计数心跳尾行 `[100, 140, 140]` -> 最终连续相等计数段起点未变，仍保留 $0.00114！
        force_rescan(&db1, &f1)?;
        fs::write(&f1, format!("{obs100}\n{obs140}\n{obs140}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
        assert_eq!(read_price(&db1)?, ("0.00114".to_string(), 1, 140));

        // 删除本地价目表后再次重读 -> 仍保留 $0.00114, complete（绝不退化为 $0, incomplete）！
        lock_conn!(db1.conn)
            .execute("DELETE FROM model_pricing WHERE model_id = ?1", [m_priced])?;
        force_rescan(&db1, &f1)?;
        let r1_del = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
        assert_eq!((r1_del.imported, r1_del.skipped), (0, 3));
        assert_eq!(read_price(&db1)?, ("0.00114".to_string(), 1, 140));

        // 而此时若发生真实新增折返 `[100, 140, 140, 100]`（无本地价且无 ticks） -> 起点签名跃迁，重置为 `$0, incomplete, 100`！
        force_rescan(&db1, &f1)?;
        fs::write(&f1, format!("{obs100}\n{obs140}\n{obs140}\n{obs100}\n")).unwrap();
        let r1_bounce = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
        assert_eq!(r1_bounce.imported, 1);
        assert_eq!(read_price(&db1)?, ("0".to_string(), 0, 100));
    }

    // 2) Pass-28 P1 #2：两行修正必须以折叠后的最终整轮计数匹配存活占位（含 `[U(40/10), U(100/215)]` 与 `[M(40/10), M(40/15)]` 双顺序），
    //    精确淘汰 `215`/`15` 槽位并完好保留 `10` 的原始 `request_id`！
    for (slot_tag, small_first) in [("10-then-215", true), ("215-then-10", false)] {
        let tag2u = format!("p28-2-live-unk-slots-{slot_tag}");
        let (s2u, f2u) = make_session_file(&tag2u);
        let db2u = Database::memory()?;
        let sid2u = format!("sid-{tag2u}");
        let u10 = grok_turn_line(ts_iso, None, top_unk(40, 10));
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let init_u = if small_first {
            format!("{u10}\n{u215}\n")
        } else {
            format!("{u215}\n{u10}\n")
        };
        fs::write(&f2u, &init_u).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db2u, std::slice::from_ref(&s2u))?.imported,
            2
        );
        let u10_orig_id: String = lock_conn!(db2u.conn).query_row(
            "SELECT request_id FROM proxy_request_logs WHERE model = 'unknown' AND output_tokens = 10",
            [],
            |r| r.get(0),
        )?;

        let p_l1 = grok_turn_line(ts_iso, Some("p-corr"), single_model_usage("M", 40, 10));
        let p_l2 = grok_turn_line(
            ts_iso,
            Some("p-corr"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        force_rescan(&db2u, &f2u)?;
        fs::write(&f2u, format!("{p_l1}\n{p_l2}\n")).unwrap();
        let r2u = sync_grokbuild_usage_from_roots(&db2u, std::slice::from_ref(&s2u))?;
        assert_eq!((r2u.imported, r2u.errors.len()), (2, 0));
        let sum2u = db2u.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum2u.total_requests, sum2u.total_output_tokens),
            (3, 225),
            "Pass-28 P1 #2 ({slot_tag}): 必须精确淘汰 U=215 并保留 U=10 -> 3 / 225"
        );
        let surviving_u_id: String = lock_conn!(db2u.conn).query_row(
            "SELECT request_id FROM proxy_request_logs WHERE model = 'unknown'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            surviving_u_id, u10_orig_id,
            "Pass-28 P1 #2 ({slot_tag}): 幸存的 unknown 槽位必须是原本 U=10 的主键"
        );

        // Phase 1C 对照：两条无 ID 真实模型回退 `[M(40/10), M(40/15)]` -> `[p:M(40/10), p:M(40/15)]` 同样绑定 15 并保留 10 主键！
        let tag2m = format!("p28-2-live-m-slots-{slot_tag}");
        let (s2m, f2m) = make_session_file(&tag2m);
        let db2m = Database::memory()?;
        let m10 = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 10));
        let m15 = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 15));
        let init_m = if small_first {
            format!("{m10}\n{m15}\n")
        } else {
            format!("{m15}\n{m10}\n")
        };
        fs::write(&f2m, &init_m).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db2m, std::slice::from_ref(&s2m))?.imported,
            2
        );
        let m10_orig_id: String = lock_conn!(db2m.conn).query_row(
            "SELECT request_id FROM proxy_request_logs WHERE model = 'M' AND output_tokens = 10",
            [],
            |r| r.get(0),
        )?;
        let pm10 = grok_turn_line(ts_iso, Some("p-m"), single_model_usage("M", 40, 10));
        let pm15 = grok_turn_line(ts_iso, Some("p-m"), single_model_usage("M", 40, 15));
        force_rescan(&db2m, &f2m)?;
        fs::write(&f2m, format!("{pm10}\n{pm15}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db2m, std::slice::from_ref(&s2m))?;
        let sum2m = db2m.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum2m.total_requests, sum2m.total_output_tokens), (2, 25));
        let rem_m10_id: String = lock_conn!(db2m.conn).query_row(
            "SELECT request_id FROM proxy_request_logs WHERE model = 'M' AND output_tokens = 10",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(rem_m10_id, m10_orig_id);
        let _ = sid2u;
    }

    // 3) Pass-28 P1 #3：两条已绑定 `prune_bound:unknown`（`40/10` 与 `100/215`）面对 `[p(2-line 215), q(10)]` 与 `[q(10), p(2-line 215)]`，
    //    单逻辑修正轮次仅消费自身 215 归档槽位，绝不误耗第二个归档槽位！双排列均保持 `2 / 225`、0 存活明细且两条旧键均正确转发！
    for (perm_tag, p_first) in [("p-then-q", true), ("q-then-p", false)] {
        let tag3 = format!("p28-3-two-bounds-{perm_tag}");
        let (s3, f3) = make_session_file(&tag3);
        let db3 = Database::memory()?;
        let sid3 = format!("sid-{tag3}");
        let k_idx0 = format!("grok_session:{sid3}:idx0:unknown");
        let k_idx1 = format!("grok_session:{sid3}:idx1:unknown");
        {
            let conn = lock_conn!(db3.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES
                (?1, '_grok_session', 'grokbuild', 'unknown', 'unknown', 40, 10, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4),
                (?2, '_grok_session', 'grokbuild', 'unknown', 'unknown', 100, 215, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4)",
                rusqlite::params![&k_idx0, &k_idx1, ts_epoch, &sid3],
            )?;
        }
        assert_eq!(db3.rollup_and_prune(30)?, 2);
        let u10 = grok_turn_line(ts_iso, None, top_unk(40, 10));
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        fs::write(&f3, format!("{u10}\n{u215}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?.imported,
            0
        );

        let p1 = grok_turn_line(ts_iso, Some("p"), single_model_usage("M", 40, 10));
        let p2 = grok_turn_line(
            ts_iso,
            Some("p"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        let q1 = grok_turn_line(ts_iso, Some("q"), single_model_usage("R", 40, 10));
        let body3 = if p_first {
            format!("{p1}\n{p2}\n{q1}\n")
        } else {
            format!("{q1}\n{p1}\n{p2}\n")
        };
        force_rescan(&db3, &f3)?;
        fs::write(&f3, &body3).unwrap();
        let r3 = sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?;
        assert_eq!(
            (r3.imported, r3.errors.len()),
            (0, 0),
            "Pass-28 P1 #3 ({perm_tag}): p 与 q 均应命中各自归档聚合而零新增存活明细"
        );
        let sum3 = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum3.total_requests, sum3.total_output_tokens), (2, 225));
        let live_cnt3: i64 = lock_conn!(db3.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'grok_session'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(live_cnt3, 0);
        let (t_idx0, t_idx1): (String, String) = {
            let conn = lock_conn!(db3.conn);
            let a: String = conn.query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [&k_idx0],
                |r| r.get(0),
            )?;
            let b: String = conn.query_row(
                "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [&k_idx1],
                |r| r.get(0),
            )?;
            (a, b)
        };
        assert_eq!(t_idx0, format!("grok_session:{sid3}:q:R"));
        assert!(
            t_idx1 == format!("grok_session:{sid3}:p:M")
                || t_idx1 == format!("grok_session:{sid3}:p:N")
        );
    }

    // 4) Pass-28 P1 #4：跨多行与跨多次扫描将无 ID `U(100/215)` 拆分为 `p:{M 40/15, N 60/200}` 时（存活与剪枝两条路径），
    //    必须为分裂出的每个模型保留反向回退别名，使得随后去除 `prompt_id` 回滚 `{M 40/15, N 60/200}`（及剪枝后重复）零双算！
    {
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let pm10 = grok_turn_line(ts_iso, Some("p-rb"), single_model_usage("M", 40, 10));
        let p_split = grok_turn_line(
            ts_iso,
            Some("p-rb"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );
        let idless_split = grok_turn_line(ts_iso, None, two_model_usage("M", 40, 15, "N", 60, 200));

        // 4a) 存活跨行分裂 -> 回滚无 ID -> 剪枝后再重放无 ID
        let (s4l, f4l) = make_session_file("p28-4a-live-rollback");
        let db4l = Database::memory()?;
        let sid4l = "sid-p28-4a-live-rollback";
        fs::write(&f4l, format!("{u215}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db4l, std::slice::from_ref(&s4l))?.imported,
            1
        );
        force_rescan(&db4l, &f4l)?;
        fs::write(&f4l, format!("{pm10}\n{p_split}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db4l, std::slice::from_ref(&s4l))?;
        let n_links_live: i64 = lock_conn!(db4l.conn).query_row(
            "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = 'grok_session' AND semantic_id = ?1",
            [format!("grok_session:{sid4l}:p-rb:N")],
            |r| r.get(0),
        )?;
        assert!(
            n_links_live >= 1,
            "Pass-28 P1 #4 (4a): 跨行分裂的新模型 N 必须在回滚前即建立反向回退别名"
        );

        force_rescan(&db4l, &f4l)?;
        fs::write(&f4l, format!("{idless_split}\n")).unwrap();
        let r4l_rb = sync_grokbuild_usage_from_roots(&db4l, std::slice::from_ref(&s4l))?;
        assert_eq!((r4l_rb.imported, r4l_rb.errors.len()), (0, 0));
        let sum4l = db4l.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum4l.total_requests, sum4l.total_output_tokens), (2, 215));
        assert_eq!(db4l.rollup_and_prune(30)?, 2);
        force_rescan(&db4l, &f4l)?;
        let r4l_post = sync_grokbuild_usage_from_roots(&db4l, std::slice::from_ref(&s4l))?;
        assert_eq!((r4l_post.imported, r4l_post.errors.len()), (0, 0));
        let sum4l_post = db4l.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum4l_post.total_requests, sum4l_post.total_output_tokens),
            (2, 215)
        );

        // 4b) 已归档跨扫描分裂 (`U` 剪枝 -> `[p:M]` -> `[p:M, p:{M,N}]`) -> 回滚无 ID -> 重复
        let (s4a, f4a) = make_session_file("p28-4b-arch-rollback");
        let db4a = Database::memory()?;
        let sid4a = "sid-p28-4b-arch-rollback";
        fs::write(&f4a, format!("{u215}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db4a, std::slice::from_ref(&s4a))?.imported,
            1
        );
        assert_eq!(db4a.rollup_and_prune(30)?, 1);
        force_rescan(&db4a, &f4a)?;
        fs::write(&f4a, format!("{pm10}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db4a, std::slice::from_ref(&s4a))?.imported,
            0
        );
        force_rescan(&db4a, &f4a)?;
        fs::write(&f4a, format!("{pm10}\n{p_split}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db4a, std::slice::from_ref(&s4a))?.imported,
            0
        );
        let n_links_arch: i64 = lock_conn!(db4a.conn).query_row(
            "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = 'grok_session' AND semantic_id = ?1",
            [format!("grok_session:{sid4a}:p-rb:N")],
            |r| r.get(0),
        )?;
        assert!(
            n_links_arch >= 1,
            "Pass-28 P1 #4 (4b): 跨扫描归档分裂的新模型 N 必须获得反向回退别名"
        );

        force_rescan(&db4a, &f4a)?;
        fs::write(&f4a, format!("{idless_split}\n")).unwrap();
        let r4a_rb = sync_grokbuild_usage_from_roots(&db4a, std::slice::from_ref(&s4a))?;
        assert_eq!((r4a_rb.imported, r4a_rb.errors.len()), (0, 0));
        let sum4a = db4a.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum4a.total_requests, sum4a.total_output_tokens), (1, 215));
    }

    // 5) Pass-28 P1 #5：整轮归档 `:unknown` 覆盖溯源在「无 ID U -> 剪枝 -> 无 ID M -> 稳定 p:M -> p:{M, N}」晋升链上必须完整传递，
    //    与首步即带 prompt 的调度一致保持 `1 / 215`，同时严格区分普通归档 `M` 与存活替换后剪枝的 `M`（后两者新披露 `N` 正常计费 `2 / 215`）！
    {
        let u215 = grok_turn_line(ts_iso, None, top_unk(100, 215));
        let m215_idless = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 215));
        let pm215 = grok_turn_line(ts_iso, Some("p-prom"), single_model_usage("M", 100, 215));
        let p_split = grok_turn_line(
            ts_iso,
            Some("p-prom"),
            two_model_usage("M", 40, 15, "N", 60, 200),
        );

        for (sched_tag, via_idless_m) in [("via-idless-m", true), ("direct-stable-m", false)] {
            let tag5 = format!("p28-5-prom-cov-{sched_tag}");
            let (s5, f5) = make_session_file(&tag5);
            let db5 = Database::memory()?;
            let sid5 = format!("sid-{tag5}");
            fs::write(&f5, format!("{u215}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?.imported,
                1
            );
            assert_eq!(db5.rollup_and_prune(30)?, 1);

            if via_idless_m {
                force_rescan(&db5, &f5)?;
                fs::write(&f5, format!("{m215_idless}\n")).unwrap();
                assert_eq!(
                    sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?.imported,
                    0
                );
            }
            force_rescan(&db5, &f5)?;
            fs::write(&f5, format!("{pm215}\n")).unwrap();
            assert_eq!(
                sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?.imported,
                0
            );
            let cov_marker: Option<String> = lock_conn!(db5.conn)
                .query_row(
                    "SELECT semantic_id FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
                    rusqlite::params![
                        GROK_ARCHIVED_UNK_COVERED_SOURCE,
                        format!("grok_session:{sid5}:p-prom")
                    ],
                    |r| r.get(0),
                )
                .ok();
            assert!(
                cov_marker.is_some(),
                "Pass-28 P1 #5 ({sched_tag}): 晋升后稳定 prompt 必须携带整轮归档覆盖标记"
            );

            force_rescan(&db5, &f5)?;
            fs::write(&f5, format!("{p_split}\n")).unwrap();
            let r5_sp = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
            assert_eq!((r5_sp.imported, r5_sp.errors.len()), (0, 0));
            force_rescan(&db5, &f5)?;
            let r5_rep = sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?;
            assert_eq!((r5_rep.imported, r5_rep.skipped), (0, 2));
            let sum5 = db5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum5.total_requests, sum5.total_output_tokens),
                (1, 215),
                "Pass-28 P1 #5 ({sched_tag}): 重放后必须保持 unknown 桶 1 / 215 且 0 存活明细"
            );
            let unk_bkt5: (i64, i64) = lock_conn!(db5.conn).query_row(
                "SELECT request_count, output_tokens FROM usage_daily_rollups WHERE app_type = 'grokbuild' AND model = 'unknown'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!(unk_bkt5, (1, 215));
        }

        // 正控 A（普通归档无 ID `M(40/15)` 晋升 `p:M` 后再披露 `N(60/200)` -> `N` 正常计费 `2 / 215`）
        let (s5_ord, f5_ord) = make_session_file("p28-5-ord-arch-m-ctrl");
        let db5_ord = Database::memory()?;
        let m15_idless = grok_turn_line(ts_iso, None, single_model_usage("M", 40, 15));
        let pm15 = grok_turn_line(ts_iso, Some("p-prom"), single_model_usage("M", 40, 15));
        fs::write(&f5_ord, format!("{m15_idless}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db5_ord, std::slice::from_ref(&s5_ord))?.imported,
            1
        );
        assert_eq!(db5_ord.rollup_and_prune(30)?, 1);
        force_rescan(&db5_ord, &f5_ord)?;
        fs::write(&f5_ord, format!("{pm15}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db5_ord, std::slice::from_ref(&s5_ord))?;
        force_rescan(&db5_ord, &f5_ord)?;
        fs::write(&f5_ord, format!("{p_split}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db5_ord, std::slice::from_ref(&s5_ord))?.imported,
            1
        );
        let sum5_ord = db5_ord.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum5_ord.total_requests, sum5_ord.total_output_tokens),
            (2, 215)
        );

        // 正控 B（存活无 ID `U(100/215)` 在剪枝前已现场替换为存活 `M(40/15)`，随后剪枝归档、晋升 `p:M`、再披露 `N(60/200)` -> `2 / 215`）
        let (s5_live, f5_live) = make_session_file("p28-5-live-repl-pruned-ctrl");
        let db5_live = Database::memory()?;
        fs::write(&f5_live, format!("{u215}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db5_live, std::slice::from_ref(&s5_live))?.imported,
            1
        );
        force_rescan(&db5_live, &f5_live)?;
        fs::write(&f5_live, format!("{m15_idless}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db5_live, std::slice::from_ref(&s5_live))?.imported,
            1
        );
        assert_eq!(db5_live.rollup_and_prune(30)?, 1);
        force_rescan(&db5_live, &f5_live)?;
        fs::write(&f5_live, format!("{pm15}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db5_live, std::slice::from_ref(&s5_live))?;
        force_rescan(&db5_live, &f5_live)?;
        fs::write(&f5_live, format!("{p_split}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db5_live, std::slice::from_ref(&s5_live))?.imported,
            1
        );
        let sum5_live = db5_live.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum5_live.total_requests, sum5_live.total_output_tokens),
            (2, 215)
        );

        // 正控 C（原归档 `p:unknown(40/10)` 仅含 `40/10` 预算 -> 升级 `p:M(40/10)` 后又新增超预算 `N(60/200)` -> `N` 绝不被误吞，精确计费 `2 / 210`）
        let (s5_exp, f5_exp) = make_session_file("p28-5-budget-expansion-ctrl");
        let db5_exp = Database::memory()?;
        let pu_10 = grok_turn_line(ts_iso, Some("p-prom"), top_unk(40, 10));
        let pm_10 = grok_turn_line(ts_iso, Some("p-prom"), single_model_usage("M", 40, 10));
        let p_exp_210 = grok_turn_line(
            ts_iso,
            Some("p-prom"),
            two_model_usage("M", 40, 10, "N", 60, 200),
        );
        fs::write(&f5_exp, format!("{pu_10}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db5_exp, std::slice::from_ref(&s5_exp))?.imported,
            1
        );
        assert_eq!(db5_exp.rollup_and_prune(30)?, 1);
        force_rescan(&db5_exp, &f5_exp)?;
        fs::write(&f5_exp, format!("{pm_10}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db5_exp, std::slice::from_ref(&s5_exp))?.imported,
            0
        );
        force_rescan(&db5_exp, &f5_exp)?;
        fs::write(&f5_exp, format!("{p_exp_210}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db5_exp, std::slice::from_ref(&s5_exp))?.imported,
            1
        );
        let sum5_exp = db5_exp.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum5_exp.total_requests, sum5_exp.total_output_tokens),
            (2, 210)
        );
    }

    include!("scenarios/prompt_corrections.rs");
    Ok(())
}
