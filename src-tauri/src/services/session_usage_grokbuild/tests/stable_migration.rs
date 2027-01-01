use super::*;

#[test]
fn grok_pass16_all_static_verification_regressions() -> Result<(), AppError> {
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

    // 1) Pass-16 P1 #1：`[M=200] -> prune -> [U=10, M=200] -> [M=200]`（无二次剪枝）
    //    必须优先命中已归档的真实模型 M=200，绝不得误吞存活 U=10 占位行并二次插入 M=200！
    //    U=10 明细必须存活，且后续再剪枝也不会多算 200（始终 2 / 210）。
    let (s1, f1) = make_session_file("p16-1");
    let db1 = Database::memory()?;
    let m200 = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 200));
    let u10 = grok_turn_line(ts_iso, None, top_unk(100, 10));
    fs::write(&f1, format!("{m200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?.imported,
        1
    );
    assert_eq!(db1.rollup_and_prune(30)?, 1);

    force_rescan(&db1, &f1)?;
    fs::write(&f1, format!("{u10}\n{m200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?.imported,
        1
    );

    force_rescan(&db1, &f1)?;
    fs::write(&f1, format!("{m200}\n")).unwrap();
    let r1 = sync_grokbuild_usage_from_roots(&db1, std::slice::from_ref(&s1))?;
    assert_eq!(
        r1.imported, 0,
        "Pass-16 P1 #1: M=200 必须匹配既有归档而非升级存活 U=10"
    );
    let live_u_out: i64 = lock_conn!(db1.conn).query_row(
        "SELECT output_tokens FROM proxy_request_logs WHERE data_source = 'grok_session' AND model = 'unknown'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(live_u_out, 10, "Pass-16 P1 #1: U=10 存活明细不得被删除");
    let sum1_before_prune = db1.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            sum1_before_prune.total_requests,
            sum1_before_prune.total_output_tokens
        ),
        (2, 210)
    );
    assert_eq!(db1.rollup_and_prune(30)?, 1);
    let sum1_after_prune = db1.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (
            sum1_after_prune.total_requests,
            sum1_after_prune.total_output_tokens
        ),
        (2, 210)
    );

    // 2) Pass-16 P1 #2：拆分反向别名分配必须预留全部待写新鲜主键！
    //    `[N=30, U=200] -> [stable B:{M=(60,120), N=(40,80)}, N=10, N=30] -> prune -> replay` 必须保持 4 / 240，
    //    且任何存活明细主键绝不得同时充当 `has_entry_id=1` 转发别名源！
    let (s2, f2) = make_session_file("p16-2");
    let db2 = Database::memory()?;
    let n30 = grok_turn_line(ts_iso, None, single_model_usage("N", 100, 30));
    let u200 = grok_turn_line(ts_iso, None, top_unk(100, 200));
    let n10 = grok_turn_line(ts_iso, None, single_model_usage("N", 100, 10));
    let b_split = grok_turn_line(
        ts_iso,
        Some("B"),
        two_model_usage("M", 60, 120, "N", 40, 80),
    );
    fs::write(&f2, format!("{n30}\n{u200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?.imported,
        2
    );

    force_rescan(&db2, &f2)?;
    fs::write(&f2, format!("{b_split}\n{n10}\n{n30}\n")).unwrap();
    let _ = sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?;

    let doubled_forwarding: i64 = lock_conn!(db2.conn).query_row(
        "SELECT COUNT(*) FROM proxy_request_logs l
         JOIN session_usage_dedup d
           ON d.data_source = 'grok_session'
          AND d.request_id = l.request_id
         WHERE l.data_source = 'grok_session'
           AND d.has_entry_id = 1
           AND d.semantic_id != d.request_id
           AND d.semantic_id GLOB 'grok_session:*'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        doubled_forwarding, 0,
        "Pass-16 P1 #2: 任何存活明细键不得与转发别名源重叠"
    );
    assert_eq!(db2.rollup_and_prune(30)?, 4);

    force_rescan(&db2, &f2)?;
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db2, std::slice::from_ref(&s2))?.imported,
        0
    );
    let sum2 = db2.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum2.total_requests, sum2.total_output_tokens),
        (4, 240),
        "Pass-16 P1 #2: 剪枝后重放 [B, N=10, N=30] 必须保持 4 / 240"
    );

    // 3) Pass-16 P1 #3：存活无账本 `grok_session:s:idx0:M` 直接一步桥接至稳定 `B=200`，
    //    随后无论存活或剪枝后回滚无 ID `[M=200]`，均必须命中 `B` 并保持 1 / 200！
    for prune_after_bridge in [false, true] {
        let tag3 = format!("p16-3-{prune_after_bridge}");
        let (s3, f3) = make_session_file(&tag3);
        let db3 = Database::memory()?;
        lock_conn!(db3.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES (?1, '_grok_session', 'grokbuild', 'M', 'M',
                      100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3)",
            rusqlite::params![
                format!("grok_session:sid-{tag3}:idx0:M"),
                ts_epoch,
                format!("sid-{tag3}")
            ],
        )?;
        let stable_b200 = grok_turn_line(ts_iso, Some("B"), single_model_usage("M", 100, 200));
        fs::write(&f3, format!("{stable_b200}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?;
        if prune_after_bridge {
            assert_eq!(db3.rollup_and_prune(30)?, 1);
        }
        force_rescan(&db3, &f3)?;
        fs::write(&f3, format!("{m200}\n")).unwrap();
        let r3 = sync_grokbuild_usage_from_roots(&db3, std::slice::from_ref(&s3))?;
        assert_eq!(
            (r3.imported, r3.suspected_duplicates),
            (0, 0),
            "prune={prune_after_bridge}, r3={r3:?}"
        );
        let sum3 = db3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum3.total_requests, sum3.total_output_tokens),
            (1, 200),
            "Pass-16 P1 #3 (prune={prune_after_bridge}): 直接旧 idx 桥接至稳定 B 后无 ID 回滚必须保持 1 / 200"
        );
    }

    // 4) Pass-16 P1 #4：普通归档晋升稳定 ID 必须保留已保存计数器：
    //    `[M=10] -> prune -> [stable B:M=10] -> [M=200, M=10]`（两条均无 ID）必须零歧义导入新 200，合计 2 / 210！
    let (s4, f4) = make_session_file("p16-4");
    let db4 = Database::memory()?;
    let m10 = grok_turn_line(ts_iso, None, single_model_usage("M", 100, 10));
    let stable_b10 = grok_turn_line(ts_iso, Some("B"), single_model_usage("M", 100, 10));
    fs::write(&f4, format!("{m10}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?.imported,
        1
    );
    assert_eq!(db4.rollup_and_prune(30)?, 1);

    force_rescan(&db4, &f4)?;
    fs::write(&f4, format!("{stable_b10}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?.imported,
        0
    );

    force_rescan(&db4, &f4)?;
    fs::write(&f4, format!("{m200}\n{m10}\n")).unwrap();
    let r4 = sync_grokbuild_usage_from_roots(&db4, std::slice::from_ref(&s4))?;
    assert_eq!(
        (r4.imported, r4.suspected_duplicates),
        (1, 0),
        "Pass-16 P1 #4: 普通归档晋升 B 后无 ID 扩容 [200, 10] 必须零告警导入新 200: {r4:?}"
    );
    let sum4 = db4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!((sum4.total_requests, sum4.total_output_tokens), (2, 210));

    // 5) Pass-16 P1 #5：首次旧版剪枝别名查找亦必须大小写敏感：
    //    剪枝无账本 `idx0:vendor:M=200` 后，首次无 ID 扫描即使用大写 `VENDOR:M=200`，绝不得误消费小写归档（合计 2 / 400）！
    let (s5, f5) = make_session_file("p16-5");
    let db5 = Database::memory()?;
    lock_conn!(db5.conn).execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
        ) VALUES (
            'grok_session:sid-p16-5:idx0:vendor:M', '_grok_session', 'grokbuild', 'vendor:M', 'vendor:M',
            100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'grok_session', 'sid-p16-5'
        )",
        [ts_epoch],
    )?;
    assert_eq!(db5.rollup_and_prune(30)?, 1);
    let upper_vm200 = grok_turn_line(ts_iso, None, single_model_usage("VENDOR:M", 100, 200));
    fs::write(&f5, format!("{upper_vm200}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db5, std::slice::from_ref(&s5))?.imported,
        1
    );
    let sum5 = db5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum5.total_requests, sum5.total_output_tokens),
        (2, 400),
        "Pass-16 P1 #5: 首次大写 VENDOR:M 扫描不得消费小写 vendor:M 旧版剪枝别名"
    );

    // 6) Pass-16 P1 #6：无 ID 占位回滚跨全分阶查找未认领真实模型轮次（含存活与剪枝后），且已认领兄弟不得误抑制新占位行！
    for prune_between in [false, true] {
        let tag6 = format!("p16-6-{prune_between}");
        let (s6, f6) = make_session_file(&tag6);
        let db6 = Database::memory()?;
        let stable_xq5 = grok_turn_line(ts_iso, Some("X"), single_model_usage("Q", 100, 5));
        fs::write(&f6, format!("{stable_xq5}\n{m200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?.imported,
            2
        );
        if prune_between {
            assert_eq!(db6.rollup_and_prune(30)?, 2);
        }
        force_rescan(&db6, &f6)?;
        fs::write(&f6, format!("{u200}\n")).unwrap();
        let r6 = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
        assert_eq!(
            r6.imported, 0,
            "Pass-16 P1 #6 (prune={prune_between}): [U=200] 回滚必须命中 #1 分阶真实模型轮次 M=200"
        );
        let sum6 = db6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum6.total_requests, sum6.total_output_tokens), (2, 205));

        // 若 M=200 同时在快照中已被认领，新增的兄弟 U=200 绝不得被已认领兄弟误抑制（应导入为 3 / 405）！
        force_rescan(&db6, &f6)?;
        fs::write(&f6, format!("{stable_xq5}\n{m200}\n{u200}\n")).unwrap();
        let r6_grow = sync_grokbuild_usage_from_roots(&db6, std::slice::from_ref(&s6))?;
        assert_eq!(r6_grow.imported, 1);
        let sum6_grow = db6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum6_grow.total_requests, sum6_grow.total_output_tokens),
            (3, 405)
        );
    }

    // 7) Pass-16 P2 #8：带冒号模型（如 `{N, vendor:M}`）的多模型轮次槽位统计必须剥离完整 `:<model>` 后缀：
    //    导入两条 `{N, vendor:M}` 事件 -> 截断为单条 `vendor:M=201` 触发歧义 -> 恢复原两条完整事件后歧义告警必须彻底消除！
    let (s8, f8) = make_session_file("p16-8");
    let db8 = Database::memory()?;
    let ev_a = grok_turn_line(
        ts_iso,
        None,
        two_model_usage("N", 50, 5, "vendor:M", 50, 10),
    );
    let ev_b = grok_turn_line(
        ts_iso,
        None,
        two_model_usage("N", 50, 6, "vendor:M", 50, 200),
    );
    let ev_trunc = grok_turn_line(ts_iso, None, single_model_usage("vendor:M", 100, 201));
    fs::write(&f8, format!("{ev_a}\n{ev_b}\n")).unwrap();
    assert_eq!(
        sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?.imported,
        4
    );

    force_rescan(&db8, &f8)?;
    fs::write(&f8, format!("{ev_trunc}\n")).unwrap();
    let r8_ambig = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;
    assert!(
        r8_ambig.suspected_duplicates > 0,
        "截断计数变化应触发待核验歧义"
    );

    force_rescan(&db8, &f8)?;
    fs::write(&f8, format!("{ev_a}\n{ev_b}\n")).unwrap();
    let r8_clear = sync_grokbuild_usage_from_roots(&db8, std::slice::from_ref(&s8))?;
    assert_eq!(
        (r8_clear.suspected_duplicates, r8_clear.errors.len()),
        (0, 0),
        "Pass-16 P2 #8: 恢复原始两条 {{N, vendor:M}} 事件后歧义告警必须清除，实际: {r8_clear:?}"
    );

    // 8) Pass-17 P1 #2：独立单模型事件不得因共用 per-model rank0 而合并或相互污染！
    //    `[M=200] -> [N=10, M=200] -> (存活 & 剪枝) -> [N=10, U=200]` 必须保持 2 / 210；
    //    反向对照：真正同一事件多模型拆分 `[{N=10, M=200}]` 回放 `[U=210]` 保持 2 / 210，回放 `[N=10, U=200]` 则接纳新 U（3 / 410）！
    for prune_after_second in [false, true] {
        let tag17_2 = format!("p17-2-{prune_after_second}");
        let (s17_2, f17_2) = make_session_file(&tag17_2);
        let db17_2 = Database::memory()?;
        let n10_line = grok_turn_line(ts_iso, None, single_model_usage("N", 100, 10));
        fs::write(&f17_2, format!("{m200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_2, std::slice::from_ref(&s17_2))?.imported,
            1
        );
        force_rescan(&db17_2, &f17_2)?;
        fs::write(&f17_2, format!("{n10_line}\n{m200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_2, std::slice::from_ref(&s17_2))?.imported,
            1
        );
        if prune_after_second {
            assert_eq!(db17_2.rollup_and_prune(30)?, 2);
        }
        force_rescan(&db17_2, &f17_2)?;
        fs::write(&f17_2, format!("{n10_line}\n{u200}\n")).unwrap();
        let r17_2 = sync_grokbuild_usage_from_roots(&db17_2, std::slice::from_ref(&s17_2))?;
        assert_eq!(
            r17_2.imported, 0,
            "Pass-17 P1 #2 (prune={prune_after_second}): 独立事件 N=10 被认领不得污染独立事件 M=200"
        );
        let sum17_2 = db17_2.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum17_2.total_requests, sum17_2.total_output_tokens),
            (2, 210)
        );
    }
    {
        let (s17_2c, f17_2c) = make_session_file("p17-2-split-ctrl");
        let db17_2c = Database::memory()?;
        let split_nm = grok_turn_line(ts_iso, None, two_model_usage("N", 40, 10, "M", 60, 200));
        let u210 = grok_turn_line(ts_iso, None, top_unk(100, 210));
        let n10_40 = grok_turn_line(ts_iso, None, single_model_usage("N", 40, 10));
        fs::write(&f17_2c, format!("{split_nm}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_2c, std::slice::from_ref(&s17_2c))?.imported,
            2
        );
        force_rescan(&db17_2c, &f17_2c)?;
        fs::write(&f17_2c, format!("{u210}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_2c, std::slice::from_ref(&s17_2c))?.imported,
            0,
            "真多模型单事件回滚聚合 U=210 必须命中同一轮次"
        );
        force_rescan(&db17_2c, &f17_2c)?;
        fs::write(&f17_2c, format!("{n10_40}\n{u200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_2c, std::slice::from_ref(&s17_2c))?.imported,
            1,
            "真多模型单事件已被 N=10 部分认领时不得抑制另一独立新事件 U=200"
        );
    }

    // 9) Pass-17 P1 #3：物理主键为旧版 `idx0:M` 的 `prune_bound` 真实归档轮次必须在无 ID `[U=200]` 回滚时可见（1 / 200），
    //    而在 `[M=200, U=200]` 中 M 已认领 `idx0:M` 后必须接纳额外新增的 U=200（2 / 400）！
    {
        let (s17_3, f17_3) = make_session_file("p17-3");
        let db17_3 = Database::memory()?;
        lock_conn!(db17_3.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES (
                'grok_session:sid-p17-3:idx0:M', '_grok_session', 'grokbuild', 'M', 'M',
                100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'grok_session', 'sid-p17-3'
            )",
            [ts_epoch],
        )?;
        assert_eq!(db17_3.rollup_and_prune(30)?, 1);
        fs::write(&f17_3, format!("{m200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_3, std::slice::from_ref(&s17_3))?.imported,
            0
        );
        force_rescan(&db17_3, &f17_3)?;
        fs::write(&f17_3, format!("{u200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_3, std::slice::from_ref(&s17_3))?.imported,
            0,
            "Pass-17 P1 #3: [U=200] 回滚必须命中 idx0:M 对应的 prune_bound 真实归档记录"
        );
        let sum17_3 = db17_3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum17_3.total_requests, sum17_3.total_output_tokens),
            (1, 200)
        );

        force_rescan(&db17_3, &f17_3)?;
        fs::write(&f17_3, format!("{m200}\n{u200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_3, std::slice::from_ref(&s17_3))?.imported,
            1,
            "Pass-17 P1 #3: M=200 认领 idx0:M 后，额外的 U=200 必须正常导入"
        );
        let sum17_3b = db17_3.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum17_3b.total_requests, sum17_3b.total_output_tokens),
            (2, 400)
        );
    }

    // 10) Pass-17 P1 #4：`[M=200, U=10] -> [U=200]`（无剪枝）：必须优先匹配精确真实模型回滚 `M=200`，
    //     绝不得把 `U=10` 存活明细覆写为 200！`U=10` 明细必须原样存活，后续剪枝亦保持 2 / 210！
    {
        let (s17_4, f17_4) = make_session_file("p17-4");
        let db17_4 = Database::memory()?;
        fs::write(&f17_4, format!("{m200}\n{u10}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db17_4, std::slice::from_ref(&s17_4))?.imported,
            2
        );
        force_rescan(&db17_4, &f17_4)?;
        fs::write(&f17_4, format!("{u200}\n")).unwrap();
        let r17_4 = sync_grokbuild_usage_from_roots(&db17_4, std::slice::from_ref(&s17_4))?;
        assert_eq!(r17_4.imported, 0);
        let surviving_u_out: i64 = lock_conn!(db17_4.conn).query_row(
            "SELECT output_tokens FROM proxy_request_logs WHERE data_source = 'grok_session' AND model = 'unknown'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            surviving_u_out, 10,
            "Pass-17 P1 #4: U=10 存活占位行绝不得被回滚项 U=200 覆写为 200"
        );
        let sum17_4_live = db17_4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (
                sum17_4_live.total_requests,
                sum17_4_live.total_output_tokens
            ),
            (2, 210)
        );
        assert_eq!(db17_4.rollup_and_prune(30)?, 2);
        let sum17_4_pruned = db17_4.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (
                sum17_4_pruned.total_requests,
                sum17_4_pruned.total_output_tokens
            ),
            (2, 210)
        );
    }

    include!("scenarios/prompt_encoding.rs");

    include!("scenarios/fallback_ownership.rs");

    // 25) Pass-21 P1（及 #22 预置 v3 wrapper-only 隔离对照）：
    //     已有 `v2` 标记的会话中，此前因旧版 `:fallback:` 子串谓词被漏跳过的原始 `p~a:fallback:<64-hex>[#2]`
    //     （存活与先剪枝两种放置）在升级 v3 时必须被识别为未转义原始段并补齐编码，首次与第二次重扫均保持 1 / 200；
    //     同时已在 v2 正确编码的 `p~p~already%3Aencoded` / `p~p~plain` 正控绝不被二次编码！
    {
        let hex64 = "f".repeat(64);
        for (case_tag, stored_seg, raw_pid) in [
            (
                "raw-ptilde-unranked",
                format!("p~a:fallback:{hex64}"),
                format!("p~a:fallback:{hex64}"),
            ),
            (
                "raw-ptilde-ranked",
                format!("p~a:fallback:{hex64}#2"),
                format!("p~a:fallback:{hex64}#2"),
            ),
            (
                "enc-ptilde-colon-ctrl",
                "p~p~already%3Aencoded".to_string(),
                "p~already:encoded".to_string(),
            ),
            (
                "enc-ptilde-plain-ctrl",
                "p~p~plain".to_string(),
                "p~plain".to_string(),
            ),
        ] {
            for prune_first in [false, true] {
                let tag25 = format!("p21-1-{case_tag}-{prune_first}");
                let (s25, f25) = make_session_file(&tag25);
                let db25 = Database::memory()?;
                let sid25 = format!("sid-{tag25}");
                lock_conn!(db25.conn).execute(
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
                        format!("grok_session:{sid25}:{stored_seg}:M"),
                        ts_epoch,
                        &sid25
                    ],
                )?;
                if prune_first {
                    assert_eq!(db25.rollup_and_prune(30)?, 1);
                }
                lock_conn!(db25.conn).execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES (?1, ?2, 'v2', 1)",
                    rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, &sid25],
                )?;

                let replay_line =
                    grok_turn_line(ts_iso, Some(&raw_pid), single_model_usage("M", 100, 200));
                fs::write(&f25, format!("{replay_line}\n")).unwrap();
                let r25_1 = sync_grokbuild_usage_from_roots(&db25, std::slice::from_ref(&s25))?;
                let expected_imp = if prune_first { 0 } else { 1 };
                assert_eq!(
                    (r25_1.imported, r25_1.errors.len()),
                    (expected_imp, 0),
                    "Pass-21 P1 ({tag25}): 预置 v2 标记下首次重扫必须精确命中迁移后规范键"
                );
                let sum25_1 = db25.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum25_1.total_requests, sum25_1.total_output_tokens),
                    (1, 200),
                    "Pass-21 P1 ({tag25}): 首次重扫必须保持 1 / 200"
                );

                // 第二次重扫（此时已升至 v3 标记且存活明细已补齐上报字段）必须走真实去重跳过 (0, 1, 0) 并保持 1 / 200！
                force_rescan(&db25, &f25)?;
                let r25_2 = sync_grokbuild_usage_from_roots(&db25, std::slice::from_ref(&s25))?;
                assert_eq!(
                    (r25_2.imported, r25_2.skipped, r25_2.errors.len()),
                    (0, 1, 0),
                    "Pass-22 P2 ({tag25}): 第二次重扫必须命中真实去重跳过且零错误"
                );
                let sum25_2 = db25.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum25_2.total_requests, sum25_2.total_output_tokens),
                    (1, 200),
                    "Pass-21 P1 ({tag25}): 第二次重扫必须继续保持 1 / 200"
                );
            }
        }

        // Pass-22 P1 #1：当 `:fallback:<64-hex>:` 出现在 `model`（`fallback:H:M`）中且存储段为 `p~p~plain` 时：
        // - 无 `grok_session_semantic:` 证据的被跳过 pre-v2 字面量（live 无账本 & 先剪枝 `grok_session_model:`）
        //   必须被识别为旧字面量重编码为 `p~p~p~plain`，重放 `"p~p~plain"` 首次与二次重扫均保持 1 / 200；
        // - 携带 `grok_session_semantic:<fp>:` 证据的真实 v2 已编码行（live & 先剪枝）保持 `p~p~plain`，
        //   重放 `"p~plain"` 首次与二次重扫均保持 1 / 200；而不可区分异解重放或跨轮撞键必须保留不确定性告警绝不双算或覆写！
        let shaped_fb_model = format!("fallback:{hex64}:M");
        for (prov_tag, is_genuine_v2_encoded, replay_pid) in [
            ("skipped-literal", false, "p~p~plain"),
            ("genuine-v2-encoded", true, "p~plain"),
        ] {
            for prune_first in [false, true] {
                let tag25b = format!("p22-1-{prov_tag}-{prune_first}");
                let (s25b, f25b) = make_session_file(&tag25b);
                let db25b = Database::memory()?;
                let sid25b = format!("sid-{tag25b}");
                let probe25b = GrokUsageEvent {
                    created_at: ts_epoch,
                    raw_timestamp: format!("{ts_epoch}.250000000"),
                    prompt_id: replay_pid.to_string(),
                    cost_is_partial: false,
                    per_model: vec![(shaped_fb_model.clone(), GrokCounters::default())],
                };
                let fp25b = grok_event_fallback_fingerprint(&sid25b, &probe25b);
                let stored_key25b = format!("grok_session:{sid25b}:p~p~plain:{shaped_fb_model}");
                lock_conn!(db25b.conn).execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', ?2, ?2,
                        100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4
                    )",
                    rusqlite::params![&stored_key25b, &shaped_fb_model, ts_epoch, &sid25b],
                )?;
                if is_genuine_v2_encoded {
                    lock_conn!(db25b.conn).execute(
                        "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                         VALUES ('grok_session', ?1, ?2, 1)",
                        rusqlite::params![
                            &stored_key25b,
                            format!("grok_session_semantic:{fp25b}:{shaped_fb_model}")
                        ],
                    )?;
                }
                if prune_first {
                    assert_eq!(db25b.rollup_and_prune(30)?, 1);
                }
                lock_conn!(db25b.conn).execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES (?1, ?2, 'v2', 1)",
                    rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, &sid25b],
                )?;

                let line25b = grok_turn_line(
                    ts_iso,
                    Some(replay_pid),
                    single_model_usage(&shaped_fb_model, 100, 200),
                );
                fs::write(&f25b, format!("{line25b}\n")).unwrap();
                let r25b_1 = sync_grokbuild_usage_from_roots(&db25b, std::slice::from_ref(&s25b))?;
                let exp_imp25b = if prune_first { 0 } else { 1 };
                assert_eq!(
                    (r25b_1.imported, r25b_1.errors.len()),
                    (exp_imp25b, 0),
                    "Pass-22 P1 #1 ({tag25b}): 首次重扫必须精确识别行级证据且无误报"
                );
                let sum25b_1 =
                    db25b.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum25b_1.total_requests, sum25b_1.total_output_tokens),
                    (1, 200)
                );

                force_rescan(&db25b, &f25b)?;
                let r25b_2 = sync_grokbuild_usage_from_roots(&db25b, std::slice::from_ref(&s25b))?;
                assert_eq!(
                    (r25b_2.imported, r25b_2.skipped, r25b_2.errors.len()),
                    (0, 1, 0),
                    "Pass-22 P1 #1 ({tag25b}): 第二次重扫必须真实去重跳过"
                );
                let sum25b_2 =
                    db25b.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (sum25b_2.total_requests, sum25b_2.total_output_tokens),
                    (1, 200)
                );
            }
        }

        include!("scenarios/dual_guard_replay.rs");

        // #22 wrapper-only 隔离对照：预置 `v3` 标记跳过迁移，直接检验 `list_unclaimed_grok_archived_fallback_on_conn`
        // 对自指分阶 `fallback:<fp>#1:N` 单条重放 (1/10) 与双胞胎重放 (2/20 + 1 告警)！
        let unit_sep = char::from(31u8);
        let (s_wo, f_wo) = make_session_file("p21-v3-wrapper-only");
        let db_wo = Database::memory()?;
        let sid_wo = "sid-p21-v3-wrapper-only";
        let probe_wo = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: String::new(),
            cost_is_partial: false,
            per_model: vec![("N".into(), GrokCounters::default())],
        };
        let fp_wo = grok_event_fallback_fingerprint(sid_wo, &probe_wo);
        let rank1_wo = format!("grok_session:{sid_wo}:fallback:{fp_wo}#1:N");
        {
            let conn = lock_conn!(db_wo.conn);
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_count, success_count,
                    input_tokens, output_tokens, total_cost_usd, avg_latency_ms
                ) VALUES ('2026-06-01', 'grokbuild', '_grok_session', 'N', 1, 1, 40, 10, '0', 0)",
                [],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 0),
                        (?3, ?4, ?5, 1)",
                rusqlite::params![
                    &rank1_wo,
                    format!("{rank1_wo}{unit_sep}40:10:0"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid_wo,
                    GROK_STABLE_KEY_MARKER_VERSION
                ],
            )?;
        }
        let n_40_10_wo = grok_turn_line(ts_iso, None, single_model_usage("N", 40, 10));
        fs::write(&f_wo, format!("{n_40_10_wo}\n")).unwrap();
        let r_wo = sync_grokbuild_usage_from_roots(&db_wo, std::slice::from_ref(&s_wo))?;
        assert_eq!((r_wo.imported, r_wo.errors.len()), (0, 0));
        let sum_wo = db_wo.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!((sum_wo.total_requests, sum_wo.total_output_tokens), (1, 10));

        let rank0_wo = format!("grok_session:{sid_wo}:fallback:{fp_wo}:N");
        {
            let conn = lock_conn!(db_wo.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (
                    ?1, '_grok_session', 'grokbuild', 'N', 'N',
                    40, 10, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                )",
                rusqlite::params![&rank0_wo, ts_epoch, sid_wo],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 0)",
                rusqlite::params![&rank0_wo, format!("grok_session_semantic:{fp_wo}:N")],
            )?;
        }
        force_rescan(&db_wo, &f_wo)?;
        let split_wo = grok_turn_line(ts_iso, None, two_model_usage("N", 40, 10, "M", 60, 200));
        fs::write(&f_wo, format!("{split_wo}\n")).unwrap();
        let r_wo_tw = sync_grokbuild_usage_from_roots(&db_wo, std::slice::from_ref(&s_wo))?;
        assert_eq!((r_wo_tw.imported, r_wo_tw.errors.len()), (1, 1));
        let sum_wo_tw = db_wo.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_wo_tw.total_requests, sum_wo_tw.total_output_tokens),
            (2, 20)
        );
    }

    include!("scenarios/disputed_models.rs");

    // 27) Pass-22 P1 #2：迁移目标规范键 `B = Kp~p~a%3Afallback%3AH:M` 已被静止所有者占用时（同时存在旧跳过副本
    //     `A = Kp~a:fallback:H:M` 与 v2 重放副本 `B`），严禁触发唯一约束中止事务或阻塞无关新事件：
    //     - 可证重复（both-live、both-pruned、pruned-A + live-B 交叉）合并消重并保留指向 `A` 的转发别名，
    //       同快照追加独立新事件正常入库且第二次重扫 `(0, 2, 0)`；
    //     - 计数不一致的不可证冲突隔离 `A` 至唯一 `grok_session_ambiguous:` 主键并报告警，保留双方权属且不阻塞新事件！
    {
        let hex64 = "f".repeat(64);
        let raw_dup_pid = format!("p~a:fallback:{hex64}");
        let enc_dup_seg = format!("p~p~a%3Afallback%3A{hex64}");
        let turn_dup = grok_turn_line(
            ts_iso,
            Some(&raw_dup_pid),
            single_model_usage("M", 100, 200),
        );
        let turn_fresh = grok_turn_line(
            "2026-06-01T12:00:10.000Z",
            Some("fresh-independent"),
            single_model_usage("M", 50, 30),
        );

        include!("scenarios/duplicate_rollups.rs");

        include!("scenarios/migration_cursors.rs");

        include!("scenarios/measurement_and_takeover.rs");
    }

    Ok(())
}
