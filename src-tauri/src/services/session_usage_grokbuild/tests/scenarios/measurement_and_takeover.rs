// Pass-26 P1 #1–#6 全集回归校验：
// - P1 #1：未定价模型同稳定 ID 重复观测折叠（单次全读 vs 增量两步读 vs 尾部 partial 成本 vs 计数变更重置），
//          逐字段读回 `total_cost_usd`、`cost_complete`、`cache_read_reported`、`latency_ms`；
// - P1 #2：已剪枝 `p:unknown` (100/215) 下两步观测 `[{M: 40/10}, {M: 40/15, N: 60/200}]` 与单步对照一致保持 `1 / 215`，
//          且 `p:M` / `p:N` 归档计数器后缀分别为 `40:15:0` 与 `60:200:0`；
// - P1 #3：兄弟路径迁徙（`sessions <-> archived_sessions` 双方向 × `(NULL, NULL)` / `(Some(2), Some(wm))` 双水位形态 × 双根序），
//          严禁裸 `-1` 抹除兄弟旧水位或误减半混合桶，回迁原路径重扫亦不得重导无账本旧轮次；
// - P1 #4：`unknown` 2× 桶中另一会话真实剪枝的 `p:unknown` 在迁移前已升级为 `p:M` 转发别名时，仍须否决 `unknown` 桶减半；
// - P1 #5：受保护 `S1` 在省略 `modelUsage` 的 `S2(T0)` 重放下拦截为 `1 / 200` + 告警（后续恢复模型仍 `1 / 200`），
//          而异 prompt `other(T0, unknown)` 与异时刻 `S2(T1, unknown) -> S2(T1, shaped_M)` 正常放行升级；
// - P1 #6：`[S1(T0, 200), S2(T20, 40)]` 代理接管跳过并经 `rollup_and_prune(30)` 清理代理明细后，
//          重扫仍保持 `2 / 250` 零双算，且净新时刻 `S2(T30, 60)` 正常建档为 `3 / 310`（含 `prune_bound` 既有对偶对照）！
{
    let set_epoch_mtime26 = |p: &Path, secs: i64| {
        let st = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
        fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(st)
            .unwrap();
    };

    // --- Pass-26 P1 #1: Repeated measurement evidence folding ---
    let unpriced_m = "grok-unpriced-p26-1";
    let obs1_complete = grok_turn_line(
        ts_iso,
        Some("p-fold"),
        serde_json::json!({
            "inputTokens": 1000,
            "outputTokens": 100,
            "cachedReadTokens": 0,
            "modelUsage": {
                unpriced_m: {
                    "inputTokens": 1000,
                    "outputTokens": 100,
                    "cachedReadTokens": 0,
                    "costUsdTicks": 500_000_000u64,
                    "apiDurationMs": 120
                }
            }
        }),
    );
    let obs2_omitted = grok_turn_line(
        ts_iso,
        Some("p-fold"),
        serde_json::json!({
            "inputTokens": 1000,
            "outputTokens": 100,
            "modelUsage": {
                unpriced_m: {
                    "inputTokens": 1000,
                    "outputTokens": 100,
                    "apiDurationMs": 250
                }
            }
        }),
    );
    let obs2_partial = grok_turn_line(
        ts_iso,
        Some("p-fold"),
        serde_json::json!({
            "inputTokens": 1000,
            "outputTokens": 100,
            "costIsPartial": true,
            "modelUsage": {
                unpriced_m: {
                    "inputTokens": 1000,
                    "outputTokens": 100,
                    "costUsdTicks": 300_000_000u64,
                    "costIsPartial": true,
                    "apiDurationMs": 260
                }
            }
        }),
    );
    for (fold_tag, second_line, exp_lat) in [
        ("omitted-cost-cache", &obs2_omitted, 250i64),
        ("partial-cost-tail", &obs2_partial, 260i64),
    ] {
        // One-shot ingestion
        let (s_one, f_one) = make_session_file(&format!("p26-1-oneshot-{fold_tag}"));
        let db_one = Database::memory()?;
        fs::write(&f_one, format!("{obs1_complete}\n{second_line}\n")).unwrap();
        let r_one =
            sync_grokbuild_usage_from_roots(&db_one, std::slice::from_ref(&s_one))?;
        assert_eq!(
            (r_one.imported, r_one.skipped, r_one.errors.len()),
            (1, 1, 0)
        );
        let row_one: (String, i64, i64, i64) = lock_conn!(db_one.conn).query_row(
            "SELECT total_cost_usd, COALESCE(cost_complete, 0), cache_read_reported, latency_ms
             FROM proxy_request_logs WHERE app_type = 'grokbuild'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;

        // Incremental ingestion (line 1 first, then [line 1, line 2])
        let (s_inc, f_inc) = make_session_file(&format!("p26-1-incr-{fold_tag}"));
        let db_inc = Database::memory()?;
        fs::write(&f_inc, format!("{obs1_complete}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_inc, std::slice::from_ref(&s_inc))?
                .imported,
            1
        );
        force_rescan(&db_inc, &f_inc)?;
        fs::write(&f_inc, format!("{obs1_complete}\n{second_line}\n")).unwrap();
        let _ = sync_grokbuild_usage_from_roots(&db_inc, std::slice::from_ref(&s_inc))?;
        let row_inc: (String, i64, i64, i64) = lock_conn!(db_inc.conn).query_row(
            "SELECT total_cost_usd, COALESCE(cost_complete, 0), cache_read_reported, latency_ms
             FROM proxy_request_logs WHERE app_type = 'grokbuild'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;

        assert_eq!(
            row_one, row_inc,
            "Pass-26 P1 #1 ({fold_tag}): 单次全读与增量两步读落库结果必须逐字段一致"
        );
        assert_eq!(
            (
                Decimal::from_str_exact(&row_one.0).unwrap(),
                row_one.1,
                row_one.2,
                row_one.3
            ),
            (Decimal::new(5, 2), 1, 1, exp_lat),
            "Pass-26 P1 #1 ({fold_tag}): 未变计数折叠必须保留 $0.05、cost_complete=1、cache_read_reported=1 并更新 latency_ms"
        );
        force_rescan(&db_one, &f_one)?;
        let r_one_rep =
            sync_grokbuild_usage_from_roots(&db_one, std::slice::from_ref(&s_one))?;
        assert_eq!(
            (
                r_one_rep.imported,
                r_one_rep.skipped,
                r_one_rep.errors.len()
            ),
            (0, 2, 0)
        );
    }
    // Counter-change reset control: output changes 100 -> 140 without cache/complete cost -> resets flags & completeness
    let obs2_changed = grok_turn_line(
        ts_iso,
        Some("p-fold"),
        serde_json::json!({
            "inputTokens": 1000,
            "outputTokens": 140,
            "modelUsage": {
                unpriced_m: {
                    "inputTokens": 1000,
                    "outputTokens": 140,
                    "apiDurationMs": 310
                }
            }
        }),
    );
    let (s_chg, f_chg) = make_session_file("p26-1-counter-changed-reset");
    let db_chg = Database::memory()?;
    fs::write(&f_chg, format!("{obs1_complete}\n{obs2_changed}\n")).unwrap();
    let _ = sync_grokbuild_usage_from_roots(&db_chg, std::slice::from_ref(&s_chg))?;
    let row_chg: (String, i64, i64, i64, i64) = lock_conn!(db_chg.conn).query_row(
        "SELECT total_cost_usd, COALESCE(cost_complete, 0), cache_read_reported, output_tokens, latency_ms
         FROM proxy_request_logs WHERE app_type = 'grokbuild'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    assert_eq!(row_chg, ("0".to_string(), 0, 0, 140, 310));

    // --- Pass-26 P1 #2: Corrected model split against archived `p:unknown` ---
    let unit_sep = char::from(31u8);
    let p26_unk_line = grok_turn_line(ts_iso, Some("p-split"), top_unk(100, 215));
    let p26_m10_line =
        grok_turn_line(ts_iso, Some("p-split"), single_model_usage("M", 40, 10));
    let p26_m15_n200_line = grok_turn_line(
        ts_iso,
        Some("p-split"),
        two_model_usage("M", 40, 15, "N", 60, 200),
    );
    for (sp_tag, sp_body, exp_skips) in [
        (
            "two-obs",
            format!("{p26_m10_line}\n{p26_m15_n200_line}\n"),
            3u32,
        ),
        ("final-only", format!("{p26_m15_n200_line}\n"), 2u32),
    ] {
        let (s_sp, f_sp) = make_session_file(&format!("p26-2-{sp_tag}"));
        let db_sp = Database::memory()?;
        let sid_sp = format!("sid-p26-2-{sp_tag}");
        fs::write(&f_sp, format!("{p26_unk_line}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_sp, std::slice::from_ref(&s_sp))?
                .imported,
            1
        );
        assert_eq!(db_sp.rollup_and_prune(30)?, 1);

        force_rescan(&db_sp, &f_sp)?;
        fs::write(&f_sp, &sp_body).unwrap();
        let r_sp1 =
            sync_grokbuild_usage_from_roots(&db_sp, std::slice::from_ref(&s_sp))?;
        assert_eq!(
            (r_sp1.imported, r_sp1.skipped, r_sp1.errors.len()),
            (0, exp_skips, 0),
            "Pass-26 P1 #2 ({sp_tag}): 已归档 p:unknown 展开修正分裂不得额外导入新模型"
        );
        let sum_sp1 =
            db_sp.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_sp1.total_requests, sum_sp1.total_output_tokens),
            (1, 215),
            "Pass-26 P1 #2 ({sp_tag}): 汇总必须保持已归档聚合 1 / 215（绝不可膨胀至 2 / 415）"
        );
        let sem_m_sp: String = lock_conn!(db_sp.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [format!("grok_session:{sid_sp}:p-split:M")],
            |r| r.get(0),
        )?;
        let sem_n_sp: String = lock_conn!(db_sp.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [format!("grok_session:{sid_sp}:p-split:N")],
            |r| r.get(0),
        )?;
        assert!(
            sem_m_sp.ends_with(&format!("{unit_sep}40:15:0"))
                && sem_n_sp.ends_with(&format!("{unit_sep}60:200:0")),
            "Pass-26 P1 #2 ({sp_tag}): 归档账本计数器后缀必须记录折叠后最终值 40:15:0 与 60:200:0"
        );

        force_rescan(&db_sp, &f_sp)?;
        let r_sp2 =
            sync_grokbuild_usage_from_roots(&db_sp, std::slice::from_ref(&s_sp))?;
        assert_eq!(
            (r_sp2.imported, r_sp2.skipped, r_sp2.errors.len()),
            (0, exp_skips, 0)
        );
        let sum_sp2 =
            db_sp.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_sp2.total_requests, sum_sp2.total_output_tokens),
            (1, 215)
        );
    }

    // --- Pass-26 P1 #3: Sibling cursor relocation boundary & propagation ---
    for (dir_tag, move_to_archived) in [("sess-to-arch", true), ("arch-to-sess", false)]
    {
        for (wm_tag, frozen_pos_sibling) in
            [("unfrozen-null", false), ("frozen-pos", true)]
        {
            for (ord_tag, n_before_m) in [("n-first", true), ("m-first", false)] {
                let case_tag = format!("p26-3-{dir_tag}-{wm_tag}-{ord_tag}");
                let croot = root.path().join(&case_tag);
                let n_sess_root = croot.join("n_sessions");
                let n_arch_root = croot.join("n_archived_sessions");
                let m_root = croot.join("m_sessions");
                let sid_n3 = format!("sid-n-{case_tag}");
                let sid_m3 = format!("sid-m-{case_tag}");
                let n_sess_file =
                    n_sess_root.join("enc").join(&sid_n3).join("updates.jsonl");
                let n_arch_file =
                    n_arch_root.join("enc").join(&sid_n3).join("updates.jsonl");
                let m_file = m_root.join("enc").join(&sid_m3).join("updates.jsonl");
                fs::create_dir_all(n_sess_file.parent().unwrap()).unwrap();
                fs::create_dir_all(n_arch_file.parent().unwrap()).unwrap();
                fs::create_dir_all(m_file.parent().unwrap()).unwrap();

                let (old_n_path, active_n_path, active_n_root, old_n_root) =
                    if move_to_archived {
                        (&n_sess_file, &n_arch_file, &n_arch_root, &n_sess_root)
                    } else {
                        (&n_arch_file, &n_sess_file, &n_sess_root, &n_arch_root)
                    };

                let hist_n_iso = "2026-06-01T11:59:40.000Z";
                let hist_n_ep = chrono::DateTime::parse_from_rfc3339(hist_n_iso)
                    .unwrap()
                    .timestamp();
                let turn_hist_n = grok_turn_line(
                    hist_n_iso,
                    Some("hist-n-ledgerless"),
                    single_model_usage("N", 50, 70),
                );
                let turn_dup_n3 = grok_turn_line(
                    ts_iso,
                    Some(&raw_dup_pid),
                    single_model_usage("N", 50, 60),
                );
                // 仅在目标迁徙路径放置变更后的文件（原路径文件已被移走）
                fs::write(active_n_path, format!("{turn_hist_n}\n{turn_dup_n3}\n"))
                    .unwrap();
                set_epoch_mtime26(active_n_path, ts_epoch + 60);
                fs::write(&m_file, format!("{turn_dup}\n{turn_fresh}\n")).unwrap();

                let db_s3 = Database::memory()?;
                let key_n3_a = format!("grok_session:{sid_n3}:{raw_dup_pid}:N");
                let key_n3_b = format!("grok_session:{sid_n3}:{enc_dup_seg}:N");
                let key_n3_hist = format!("grok_session:{sid_n3}:idx0:N");
                let key_n3_leg_m = format!("grok_session:{sid_n3}:idx1:M");
                let key_m3_a = format!("grok_session:{sid_m3}:{raw_dup_pid}:M");
                let key_m3_b = format!("grok_session:{sid_m3}:{enc_dup_seg}:M");
                let probe_n3 = GrokUsageEvent {
                    created_at: ts_epoch,
                    raw_timestamp: format!("{ts_epoch}.250000000"),
                    prompt_id: raw_dup_pid.clone(),
                    cost_is_partial: false,
                    per_model: vec![("N".into(), GrokCounters::default())],
                };
                let probe_m3 = GrokUsageEvent {
                    created_at: ts_epoch,
                    raw_timestamp: format!("{ts_epoch}.250000000"),
                    prompt_id: raw_dup_pid.clone(),
                    cost_is_partial: false,
                    per_model: vec![("M".into(), GrokCounters::default())],
                };
                let fp_n3 = grok_event_fallback_fingerprint(&sid_n3, &probe_n3);
                let fp_m3 = grok_event_fallback_fingerprint(&sid_m3, &probe_m3);
                {
                    let conn = lock_conn!(db_s3.conn);
                    conn.execute(
                        "INSERT INTO proxy_request_logs (
                            request_id, provider_id, app_type, model, request_model,
                            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                            latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                        ) VALUES (
                            ?1, '_grok_session', 'grokbuild', 'N', 'N',
                            50, 70, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                        )",
                        rusqlite::params![&key_n3_hist, hist_n_ep, &sid_n3],
                    )?;
                    for (k, cs) in [(&key_n3_a, "0.01"), (&key_n3_b, "0.03")] {
                        conn.execute(
                            "INSERT INTO proxy_request_logs (
                                request_id, provider_id, app_type, model, request_model,
                                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                            ) VALUES (
                                ?1, '_grok_session', 'grokbuild', 'N', 'N',
                                50, 60, 0, 0, '0', '0', '0', '0', ?2, 0, 200, 0, '1.0', ?3, 'grok_session', ?4
                            )",
                            rusqlite::params![k, cs, ts_epoch, &sid_n3],
                        )?;
                    }
                    for (k, osid) in [(&key_n3_leg_m, &sid_n3), (&key_m3_a, &sid_m3)] {
                        conn.execute(
                            "INSERT INTO proxy_request_logs (
                                request_id, provider_id, app_type, model, request_model,
                                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                            ) VALUES (
                                ?1, '_grok_session', 'grokbuild', 'M', 'M',
                                100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                            )",
                            rusqlite::params![k, ts_epoch, osid],
                        )?;
                    }
                }
                assert_eq!(db_s3.rollup_and_prune(30)?, 5);
                let wm_expected = ts_epoch + 30;
                {
                    let conn = lock_conn!(db_s3.conn);
                    conn.execute(
                        "DELETE FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id IN (?1, ?2)",
                        rusqlite::params![&key_n3_hist, &key_n3_leg_m],
                    )?;
                    let (old_boff, old_tfp) = if frozen_pos_sibling {
                        (Some(2i64), Some(wm_expected))
                    } else {
                        (None, None)
                    };
                    // 原路径携带历史游标；目标路径预先带有一个空快照/纯账本旧游标 `(last_modified=100, offset=0, NULL, Some(0))`
                    conn.execute(
                        "INSERT INTO session_log_sync
                             (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, last_tail_fingerprint)
                         VALUES (?1, ?2, 2, ?3, ?4, ?5),
                                (?6, 100, 0, ?7, NULL, 0)",
                        rusqlite::params![
                            old_n_path.to_string_lossy().to_string(),
                            (ts_epoch + 20) * 1_000_000_000,
                            wm_expected,
                            old_boff,
                            old_tfp,
                            active_n_path.to_string_lossy().to_string(),
                            ts_epoch - 100
                        ],
                    )?;
                    conn.execute(
                        "INSERT OR REPLACE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                         VALUES ('grok_session', ?1, ?2, 1),
                                (?3, ?4, 'v2', 1),
                                ('grok_session', ?5, ?6, 1),
                                ('grok_session', ?7, ?8, 1),
                                (?3, ?9, 'v2', 1)",
                        rusqlite::params![
                            &key_n3_b,
                            format!("grok_session_semantic:{fp_n3}:N{unit_sep}50:60:0"),
                            GROK_STABLE_KEY_V2_MARKER_SOURCE,
                            &sid_n3,
                            &key_m3_a,
                            format!("grok_session_model:M{unit_sep}100:200:0"),
                            &key_m3_b,
                            format!("grok_session_semantic:{fp_m3}:M{unit_sep}100:200:0"),
                            &sid_m3
                        ],
                    )?;
                }

                let scan_roots = if n_before_m {
                    vec![active_n_root.clone(), m_root.clone()]
                } else {
                    vec![m_root.clone(), active_n_root.clone()]
                };
                let r_s3 = sync_grokbuild_usage_from_roots(&db_s3, &scan_roots)?;
                assert_eq!(
                    r_s3.imported, 1,
                    "Pass-26 P1 #3 ({case_tag}): 仅 M 的新事件可导入，迁徙后的 N 历史无账本轮次严禁重导"
                );
                let m_bkt_s3: (i64, i64) = lock_conn!(db_s3.conn).query_row(
                    "SELECT request_count, output_tokens FROM usage_daily_rollups WHERE app_type = 'grokbuild' AND model = 'M'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                assert_eq!(
                    m_bkt_s3,
                    (2, 400),
                    "Pass-26 P1 #3 ({case_tag}): 兄弟游标传播不得抹除历史证据导致 M 混合桶被减半"
                );
                let sib_cur_after: (Option<i64>, Option<i64>) =
                    lock_conn!(db_s3.conn).query_row(
                        "SELECT last_byte_offset, last_tail_fingerprint FROM session_log_sync WHERE file_path = ?1",
                        [old_n_path.to_string_lossy().to_string()],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                assert_eq!(
                    sib_cur_after,
                    (Some(2), Some(-wm_expected)),
                    "Pass-26 P1 #3 ({case_tag}): 兄弟游标必须冻结偏移 2 并保留完整负水位幅值 -wm_expected（严禁退化为 -1）"
                );

                // 将文件移回原历史路径重扫 -> 历史无账本轮次依然受完整水位保护零重导！
                fs::remove_file(active_n_path).unwrap();
                fs::write(old_n_path, format!("{turn_hist_n}\n{turn_dup_n3}\n"))
                    .unwrap();
                set_epoch_mtime26(old_n_path, ts_epoch + 90);
                let r_s3_back = sync_grokbuild_usage_from_roots(
                    &db_s3,
                    std::slice::from_ref(old_n_root),
                )?;
                assert_eq!(
                    r_s3_back.imported, 0,
                    "Pass-26 P1 #3 ({case_tag}): 迁回原历史路径后无账本历史轮次仍不得重导"
                );
            }
        }
    }

    // --- Pass-26 P1 #4: Retired `:unknown` alias veto on `"unknown"` rollup bucket ---
    {
        let (s_u4_other, f_u4_other) = make_session_file("p26-4-other-unk-promoted");
        let (s_u4_ab, f_u4_ab) = make_session_file("p26-4-ab-unk-pair");
        let db_u4 = Database::memory()?;
        let sid_u4_ab = "sid-p26-4-ab-unk-pair";
        let key_u4_a = format!("grok_session:{sid_u4_ab}:{raw_dup_pid}:unknown");
        let key_u4_b = format!("grok_session:{sid_u4_ab}:{enc_dup_seg}:unknown");

        // 1) 另一会话真实导入 `p-other:unknown` (100/200)，连同当前会话 1 笔 `unknown` (100/200) 一起真实剪枝入 `unknown` 桶 -> 2 / 400
        let other_unk_200 = grok_turn_line(ts_iso, Some("p-other"), top_unk(100, 200));
        fs::write(&f_u4_other, format!("{other_unk_200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_u4, std::slice::from_ref(&s_u4_other))?
                .imported,
            1
        );
        lock_conn!(db_u4.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id,
                input_token_semantics, cache_read_reported, input_reported, output_reported, cost_complete
            ) VALUES (
                ?1, '_grok_session', 'grokbuild', 'unknown', 'unknown',
                100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 1, '1.0', ?2, 'grok_session', ?3,
                1, 1, 1, 1, 0
            )",
            rusqlite::params![&key_u4_a, ts_epoch, sid_u4_ab],
        )?;
        assert_eq!(db_u4.rollup_and_prune(30)?, 2);

        // 2) 另一会话先恢复真实模型 `p-other:M`，将其归档 `:unknown` 键升级为转发别名（贡献仍留在 `unknown` rollup 桶！）
        let other_m_200 =
            grok_turn_line(ts_iso, Some("p-other"), single_model_usage("M", 100, 200));
        force_rescan(&db_u4, &f_u4_other)?;
        fs::write(&f_u4_other, format!("{other_m_200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db_u4, std::slice::from_ref(&s_u4_other))?
                .imported,
            0
        );

        // 3) 当前会话拥有单贡献双账本 A/B (unknown, 无 idx0 别名) 并触发 v2 -> v3 迁移：严禁减半 `unknown` 2 / 400 桶！
        let probe_u4 = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("unknown".into(), GrokCounters::default())],
        };
        let fp_u4 = grok_event_fallback_fingerprint(sid_u4_ab, &probe_u4);
        lock_conn!(db_u4.conn).execute(
            "INSERT OR REPLACE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES ('grok_session', ?1, ?2, 1),
                    ('grok_session', ?3, ?4, 1),
                    (?5, ?6, 'v2', 1)",
            rusqlite::params![
                &key_u4_a,
                format!("grok_session_model:unknown{unit_sep}100:200:0"),
                &key_u4_b,
                format!("grok_session_semantic:{fp_u4}:unknown{unit_sep}100:200:0"),
                GROK_STABLE_KEY_V2_MARKER_SOURCE,
                sid_u4_ab
            ],
        )?;
        let ab_unk_dup = grok_turn_line(ts_iso, Some(&raw_dup_pid), top_unk(100, 200));
        fs::write(&f_u4_ab, format!("{ab_unk_dup}\n")).unwrap();
        let r_u4 =
            sync_grokbuild_usage_from_roots(&db_u4, std::slice::from_ref(&s_u4_ab))?;
        assert!(
            r_u4.suspected_duplicates >= 1 && !r_u4.errors.is_empty(),
            "Pass-26 P1 #4: 存在第三方已升级 :unknown 转发源时 unknown 桶必须进入 PreserveConflict"
        );
        let unk_bkt_u4: (i64, i64) = lock_conn!(db_u4.conn).query_row(
            "SELECT request_count, output_tokens FROM usage_daily_rollups WHERE app_type = 'grokbuild' AND model = 'unknown'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            unk_bkt_u4,
            (2, 400),
            "Pass-26 P1 #4: 原始 unknown 聚合桶必须完整保留 2 / 400"
        );
    }

    // --- Pass-26 P1 #5: Dual-owner ambiguity check when replay omits `modelUsage` ---
    {
        let shaped_m5 = format!("fallback:{hex64}:M");
        let (s_g5, f_g5) = make_session_file("p26-5-omitted-model-guard");
        let db_g5 = Database::memory()?;
        let sid_g5 = "sid-p26-5-omitted-model-guard";
        let probe_g5 = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: "p~p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_m5.clone(), GrokCounters::default())],
        };
        let fp_g5 = grok_event_fallback_fingerprint(sid_g5, &probe_g5);
        let stored_g5 = format!("grok_session:{sid_g5}:p~p~plain:{shaped_m5}");
        {
            let conn = lock_conn!(db_g5.conn);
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
                rusqlite::params![&stored_g5, &shaped_m5, ts_epoch, sid_g5],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &stored_g5,
                    format!("grok_session_semantic:{fp_g5}:{shaped_m5}"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid_g5
                ],
            )?;
        }

        // 1) 同指纹 T0 省略 `modelUsage` 的异解 `p~p~plain` 重放 -> 必须被拦截告警，保持 `1 / 200`！
        let alt_unk_t0 = grok_turn_line(ts_iso, Some("p~p~plain"), top_unk(100, 200));
        fs::write(&f_g5, format!("{alt_unk_t0}\n")).unwrap();
        let r_g5_1 =
            sync_grokbuild_usage_from_roots(&db_g5, std::slice::from_ref(&s_g5))?;
        assert!(
            r_g5_1.imported == 0
                && r_g5_1.suspected_duplicates >= 1
                && !r_g5_1.errors.is_empty(),
            "Pass-26 P1 #5: 省略 modelUsage 的异解 T0 重放严禁绕过双解守卫入库"
        );
        let sum_g5_1 =
            db_g5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_g5_1.total_requests, sum_g5_1.total_output_tokens),
            (1, 200)
        );

        // 2) 随后在 T0 恢复 `shaped_m5` 模型 -> 依然拦截告警保持 `1 / 200`，绝无残留 `:unknown` 占位行！
        let alt_real_t0 = grok_turn_line(
            ts_iso,
            Some("p~p~plain"),
            single_model_usage(&shaped_m5, 100, 200),
        );
        force_rescan(&db_g5, &f_g5)?;
        fs::write(&f_g5, format!("{alt_real_t0}\n")).unwrap();
        let r_g5_2 =
            sync_grokbuild_usage_from_roots(&db_g5, std::slice::from_ref(&s_g5))?;
        assert!(
            r_g5_2.imported == 0
                && r_g5_2.suspected_duplicates >= 1
                && !r_g5_2.errors.is_empty()
        );
        let sum_g5_2 =
            db_g5.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_g5_2.total_requests, sum_g5_2.total_output_tokens),
            (1, 200)
        );

        // 3a) 争议持久性验证：在仍携带 T0 未决争议的 `db_g5` 上扫描异 prompt / 异时刻合法项，
        //     两项合法入库（imported=2, 3/225），同时 T0 未决争议告警持续保留（Pass-27 P2 #9）！
        let distinct_prompt_t0 =
            grok_turn_line(ts_iso, Some("other-prompt"), top_unk(50, 15));
        let s2_unk_t1 = grok_turn_line(
            "2026-06-01T12:00:05.000Z",
            Some("p~p~plain"),
            top_unk(100, 10),
        );
        let s2_real_t1 = grok_turn_line(
            "2026-06-01T12:00:05.000Z",
            Some("p~p~plain"),
            single_model_usage(&shaped_m5, 100, 10),
        );
        force_rescan(&db_g5, &f_g5)?;
        fs::write(&f_g5, format!("{distinct_prompt_t0}\n{s2_unk_t1}\n")).unwrap();
        let r_g5_disp =
            sync_grokbuild_usage_from_roots(&db_g5, std::slice::from_ref(&s_g5))?;
        assert!(
            r_g5_disp.imported == 2 && !r_g5_disp.errors.is_empty(),
            "Pass-27 P2 #9: 已登记 T0 争议的会话在导入无关项时必须继续保留未消解争议告警"
        );

        // 3b) 独立干净库零告警正控：同时间戳异 prompt `other-prompt(T0, unknown, 15)` 与异时刻 `p~p~plain(T1, unknown, 10)`
        //     在无前序争议污染时零告警入库 `(2, 0)`，且随后恢复 `shaped_m5` 平滑淘汰 `:unknown` `(1, 0)` -> `3 / 225`！
        let (s_g5c, f_g5c) = make_session_file("p26-5-clean-positive-ctrl");
        let db_g5c = Database::memory()?;
        let sid_g5c = "sid-p26-5-clean-positive-ctrl";
        let probe_g5c = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: "p~p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_m5.clone(), GrokCounters::default())],
        };
        let fp_g5c = grok_event_fallback_fingerprint(sid_g5c, &probe_g5c);
        let stored_g5c = format!("grok_session:{sid_g5c}:p~p~plain:{shaped_m5}");
        {
            let conn = lock_conn!(db_g5c.conn);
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
                rusqlite::params![&stored_g5c, &shaped_m5, ts_epoch, sid_g5c],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &stored_g5c,
                    format!("grok_session_semantic:{fp_g5c}:{shaped_m5}"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid_g5c
                ],
            )?;
        }
        fs::write(&f_g5c, format!("{distinct_prompt_t0}\n{s2_unk_t1}\n")).unwrap();
        let r_g5_3 =
            sync_grokbuild_usage_from_roots(&db_g5c, std::slice::from_ref(&s_g5c))?;
        assert_eq!((r_g5_3.imported, r_g5_3.errors.len()), (2, 0));
        let sum_g5_3 =
            db_g5c.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_g5_3.total_requests, sum_g5_3.total_output_tokens),
            (3, 225)
        );

        force_rescan(&db_g5c, &f_g5c)?;
        fs::write(&f_g5c, format!("{distinct_prompt_t0}\n{s2_real_t1}\n")).unwrap();
        let r_g5_4 =
            sync_grokbuild_usage_from_roots(&db_g5c, std::slice::from_ref(&s_g5c))?;
        assert_eq!((r_g5_4.imported, r_g5_4.errors.len()), (1, 0));
        let sum_g5_4 =
            db_g5c.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_g5_4.total_requests, sum_g5_4.total_output_tokens),
            (3, 225)
        );
        let rem_unk_s2: i64 = lock_conn!(db_g5c.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = ?1",
            [format!("grok_session:{sid_g5c}:p~p~p~plain:unknown")],
            |r| r.get(0),
        )?;
        assert_eq!(rem_unk_s2, 0);
    }

    // --- Pass-26 P1 #6: Durable takeover skip for absent guarded S2 across proxy pruning + prune_bound pair ---
    {
        let shaped_m6 = format!("fallback:{hex64}:M");
        let (s_tk6, f_tk6) = make_session_file("p26-6-takeover-s2-postprune");
        let db_tk6 = Database::memory()?;
        let sid_tk6 = "sid-p26-6-takeover-s2-postprune";
        let t20_iso = "2026-06-01T12:20:00.000Z";
        let t20_ep = chrono::DateTime::parse_from_rfc3339(t20_iso)
            .unwrap()
            .timestamp();
        let t40_iso = "2026-06-01T12:40:00.000Z";
        let probe_tk6_0 = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: "p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_m6.clone(), GrokCounters::default())],
        };
        let fp_tk6_0 = grok_event_fallback_fingerprint(sid_tk6, &probe_tk6_0);
        let stored_tk6_s1 = format!("grok_session:{sid_tk6}:p~p~plain:{shaped_m6}");
        {
            let conn = lock_conn!(db_tk6.conn);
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
                rusqlite::params![&stored_tk6_s1, &shaped_m6, ts_epoch, sid_tk6],
            )?;
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source
                ) VALUES (
                    'proxy-p26-6', 'grok-proxy-prov', 'grokbuild', ?1, ?1,
                    50, 50, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'proxy'
                )",
                rusqlite::params![&shaped_m6, t20_ep],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &stored_tk6_s1,
                    format!(
                        "grok_session_prune_bound:{fp_tk6_0}:{shaped_m6}:100:200:0"
                    ),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid_tk6
                ],
            )?;
        }
        let s1_t0_line = grok_turn_line(
            ts_iso,
            Some("p~plain"),
            single_model_usage(&shaped_m6, 100, 200),
        );
        let s2_t20_line = grok_turn_line(
            t20_iso,
            Some("p~p~plain"),
            single_model_usage(&shaped_m6, 100, 40),
        );
        let s2_t40_line = grok_turn_line(
            t40_iso,
            Some("p~p~plain"),
            single_model_usage(&shaped_m6, 100, 60),
        );

        // 1) 扫描 `[S1(T0, 200), S2(T20, 40)]` -> S2(T20) 被代理接管跳过，汇总 2 / 250
        fs::write(&f_tk6, format!("{s1_t0_line}\n{s2_t20_line}\n")).unwrap();
        let r_tk6_1 =
            sync_grokbuild_usage_from_roots(&db_tk6, std::slice::from_ref(&s_tk6))?;
        assert_eq!(r_tk6_1.errors.len(), 0);
        let sum_tk6_1 =
            db_tk6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_tk6_1.total_requests, sum_tk6_1.total_output_tokens),
            (2, 250)
        );

        // 2) `rollup_and_prune(30)` 同时剪枝 S1 与代理行后，强制重扫同一文件 -> S2(T20) 仍须持久跳过保持 2 / 250！
        assert_eq!(db_tk6.rollup_and_prune(30)?, 2);
        force_rescan(&db_tk6, &f_tk6)?;
        let r_tk6_2 =
            sync_grokbuild_usage_from_roots(&db_tk6, std::slice::from_ref(&s_tk6))?;
        assert_eq!(
            (r_tk6_2.imported, r_tk6_2.skipped, r_tk6_2.errors.len()),
            (0, 2, 0),
            "Pass-26 P1 #6: 代理明细剪枝后重扫被接管覆盖的 S2(T20) 严禁二次入账"
        );
        let sum_tk6_2 =
            db_tk6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_tk6_2.total_requests, sum_tk6_2.total_output_tokens),
            (2, 250)
        );

        // 3) 追加另一时刻无代理覆盖的真实新 `S2(T40, 60)` -> 正常建档为 3 / 310 且 0 告警！
        force_rescan(&db_tk6, &f_tk6)?;
        fs::write(
            &f_tk6,
            format!("{s1_t0_line}\n{s2_t20_line}\n{s2_t40_line}\n"),
        )
        .unwrap();
        let r_tk6_3 =
            sync_grokbuild_usage_from_roots(&db_tk6, std::slice::from_ref(&s_tk6))?;
        assert_eq!(
            (r_tk6_3.imported, r_tk6_3.skipped, r_tk6_3.errors.len()),
            (1, 2, 0),
            "Pass-26 P1 #6: 被接管跳过的 T20 不得伪占 S2 所有权阻断真正的新 S2(T40)"
        );
        let sum_tk6_3 =
            db_tk6.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_tk6_3.total_requests, sum_tk6_3.total_output_tokens),
            (3, 310)
        );
    }
}
