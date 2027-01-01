{
    for mode in [
        "both-live",
        "both-pruned",
        "both-live-then-pruned",
        "pruned-a-live-b",
    ] {
        let tag27 = format!("p22-2-{mode}");
        let (s27, f27) = make_session_file(&tag27);
        let db27 = Database::memory()?;
        let sid27 = format!("sid-{tag27}");
        let key_a = format!("grok_session:{sid27}:{raw_dup_pid}:M");
        let key_b = format!("grok_session:{sid27}:{enc_dup_seg}:M");
        let alias_to_a = format!("grok_session:{sid27}:idx0:M");
        let probe27 = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("M".into(), GrokCounters::default())],
        };
        let fp27 = grok_event_fallback_fingerprint(&sid27, &probe27);

        if mode == "both-live" || mode == "both-live-then-pruned" {
            {
                let conn = lock_conn!(db27.conn);
                for k in [&key_a, &key_b] {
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
                        rusqlite::params![k, ts_epoch, &sid27],
                    )?;
                }
                conn.execute(
                    "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                     VALUES ('grok_session', ?1, ?2, 1),
                            ('grok_session', ?3, ?4, 1),
                            (?5, ?6, 'v2', 1)",
                    rusqlite::params![
                        &key_b,
                        format!("grok_session_semantic:{fp27}:M"),
                        &alias_to_a,
                        &key_a,
                        GROK_STABLE_KEY_V2_MARKER_SOURCE,
                        &sid27
                    ],
                )?;
            }
            if mode == "both-live-then-pruned" {
                assert_eq!(db27.rollup_and_prune(30)?, 2);
                let pre_sum =
                    db27.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
                assert_eq!(
                    (pre_sum.total_requests, pre_sum.total_output_tokens),
                    (2, 400),
                    "Pass-23 P1 #1: 两条存活副本真实剪枝后预扫描汇总确为 2 / 400"
                );
            }
        } else if mode == "both-pruned" {
            let unit_sep = char::from(31u8);
            let conn = lock_conn!(db27.conn);
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_count, success_count,
                    input_tokens, output_tokens, total_cost_usd, avg_latency_ms
                ) VALUES ('2026-06-01', 'grokbuild', '_grok_session', 'M', 1, 1, 100, 200, '0', 0)",
                [],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        ('grok_session', ?3, ?4, 1),
                        ('grok_session', ?5, ?1, 1),
                        (?6, ?7, 'v2', 1)",
                rusqlite::params![
                    &key_a,
                    format!("grok_session_model:M{unit_sep}100:200:0"),
                    &key_b,
                    format!("grok_session_semantic:{fp27}:M{unit_sep}100:200:0"),
                    &alias_to_a,
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    &sid27
                ],
            )?;
        } else {
            // `A` 先剪枝入 rollup，`B` 在旧 v2 重扫后作为存活重复行滞留明细表
            lock_conn!(db27.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (
                    ?1, '_grok_session', 'grokbuild', 'M', 'M',
                    100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                )",
                rusqlite::params![&key_a, ts_epoch, &sid27],
            )?;
            assert_eq!(db27.rollup_and_prune(30)?, 1);
            let conn = lock_conn!(db27.conn);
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
                rusqlite::params![&key_b, ts_epoch, &sid27],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        ('grok_session', ?3, ?4, 1),
                        (?5, ?6, 'v2', 1)",
                rusqlite::params![
                    &key_b,
                    format!("grok_session_semantic:{fp27}:M"),
                    &alias_to_a,
                    &key_a,
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    &sid27
                ],
            )?;
        }

        fs::write(&f27, format!("{turn_dup}\n{turn_fresh}\n")).unwrap();
        let r27_1 = sync_grokbuild_usage_from_roots(&db27, std::slice::from_ref(&s27))?;
        let exp_imp27 = if mode == "both-live" { 2 } else { 1 };
        assert_eq!(
            (r27_1.imported, r27_1.errors.len()),
            (exp_imp27, 0),
            "Pass-22 P1 #2 ({tag27}): 目标规范键已存在时合并消重不得抛唯一约束错误或阻塞新事件"
        );
        let alias_target: String = lock_conn!(db27.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&alias_to_a],
            |r| r.get(0),
        )?;
        assert_eq!(
            alias_target, key_b,
            "Pass-22 P1 #2 ({tag27}): 指向已合并旧副本 A 的转发别名必须重定向至规范键 B"
        );
        let sum27_1 = db27.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum27_1.total_requests, sum27_1.total_output_tokens),
            (2, 230),
            "Pass-22 P1 #2 ({tag27}): 合并后汇总必须精确为 2 / 230（零双算）"
        );

        force_rescan(&db27, &f27)?;
        let r27_2 = sync_grokbuild_usage_from_roots(&db27, std::slice::from_ref(&s27))?;
        assert_eq!(
            (r27_2.imported, r27_2.skipped, r27_2.errors.len()),
            (0, 2, 0),
            "Pass-22 P1 #2 ({tag27}): 第二次重扫必须真实去重跳过全部 2 条请求"
        );
        let sum27_2 = db27.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum27_2.total_requests, sum27_2.total_output_tokens),
            (2, 230),
            "Pass-22 P1 #2 ({tag27}): 第二次重扫后汇总必须继续保持 2 / 230"
        );
    }

    // 不可证冲突对照：`A` (150 output) 与静止 `B` (200 output) 计数不同 -> 隔离 `A` 并告警，同时无关新事件正常导入！
    {
        let (s_cf, f_cf) = make_session_file("p22-2-conflict");
        let db_cf = Database::memory()?;
        let sid_cf = "sid-p22-2-conflict";
        let key_a_cf = format!("grok_session:{sid_cf}:{raw_dup_pid}:M");
        let key_b_cf = format!("grok_session:{sid_cf}:{enc_dup_seg}:M");
        {
            let conn = lock_conn!(db_cf.conn);
            for (k, out_v) in [(&key_a_cf, 150i64), (&key_b_cf, 200i64)] {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'M', 'M',
                        100, ?2, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4
                    )",
                    rusqlite::params![k, out_v, ts_epoch, sid_cf],
                )?;
            }
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, 'v2', 1)",
                rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, sid_cf],
            )?;
        }
        fs::write(&f_cf, format!("{turn_dup}\n{turn_fresh}\n")).unwrap();
        let r_cf = sync_grokbuild_usage_from_roots(&db_cf, std::slice::from_ref(&s_cf))?;
        assert!(
            r_cf.imported >= 1 && r_cf.suspected_duplicates >= 1 && !r_cf.errors.is_empty(),
            "Pass-22 P1 #2 (conflict): 计数不一致的目的地冲突必须隔离并告警，同时不得阻塞无关新事件导入"
        );
        let sum_cf = db_cf.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_cf.total_requests, sum_cf.total_output_tokens),
            (3, 380),
            "Pass-22 P1 #2 (conflict): 双方原有权属 (150 + 200) 与无关新事件 (30) 均不得丢失或覆写"
        );
        crate::services::session_usage::record_source_sync(&db_cf, "grokbuild", &Ok(r_cf))?;
        let st_cf1: String = lock_conn!(db_cf.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st_cf1, "scan_failed");

        force_rescan(&db_cf, &f_cf)?;
        let r_cf2 = sync_grokbuild_usage_from_roots(&db_cf, std::slice::from_ref(&s_cf))?;
        assert!(
            r_cf2.imported == 0
                && r_cf2.skipped == 2
                && r_cf2.suspected_duplicates >= 1
                && !r_cf2.errors.is_empty(),
            "Pass-23 (conflict second scan): 未决目的地冲突在二次重扫中必须持久保留告警"
        );
        let sum_cf2 = db_cf.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_cf2.total_requests, sum_cf2.total_output_tokens),
            (3, 380)
        );
        crate::services::session_usage::record_source_sync(
            &db_cf,
            "grokbuild",
            &Ok(r_cf2),
        )?;
        let st_cf2: String = lock_conn!(db_cf.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st_cf2, "scan_failed");
    }

    // 不可归因双剪枝对照（Pass-23 P1 #1 non-attributable double rollup）：
    // 当 `A` 与 `B` 双双剪枝且携带无法唯一均分归因的非零自报成本（如 `0.01 + 0.03 = 0.04`）或混有同模型其他历史归档时，
    // 严禁盲减 rollup 或静默删证伪称合并成功！必须保留 `A` 的归档账本证据、不阻塞新事件并持续暴露 `scan_failed` 告警！
    {
        let unit_sep = char::from(31u8);
        let (s_na, f_na) = make_session_file("p23-1-nonattrib-pruned");
        let db_na = Database::memory()?;
        let sid_na = "sid-p23-1-nonattrib-pruned";
        let key_a_na = format!("grok_session:{sid_na}:{raw_dup_pid}:M");
        let key_b_na = format!("grok_session:{sid_na}:{enc_dup_seg}:M");
        let probe_na = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("M".into(), GrokCounters::default())],
        };
        let fp_na = grok_event_fallback_fingerprint(sid_na, &probe_na);
        {
            let conn = lock_conn!(db_na.conn);
            for (k, cost_s) in [(&key_a_na, "0.01"), (&key_b_na, "0.03")] {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'M', 'M',
                        100, 200, 0, 0, '0', '0', '0', '0', ?2, 0, 200, 0, '1.0', ?3, 'grok_session', ?4
                    )",
                    rusqlite::params![k, cost_s, ts_epoch, sid_na],
                )?;
            }
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &key_b_na,
                    format!("grok_session_semantic:{fp_na}:M"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid_na
                ],
            )?;
        }
        assert_eq!(db_na.rollup_and_prune(30)?, 2);
        fs::write(&f_na, format!("{turn_dup}\n{turn_fresh}\n")).unwrap();
        let r_na1 = sync_grokbuild_usage_from_roots(&db_na, std::slice::from_ref(&s_na))?;
        assert!(
            r_na1.imported == 1
                && r_na1.suspected_duplicates >= 1
                && !r_na1.errors.is_empty(),
            "Pass-23 P1 #1 (non-attrib): 不可归因双剪枝必须暴露记账冲突告警且允许无关新事件入库"
        );
        let sum_na1 = db_na.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_na1.total_requests, sum_na1.total_output_tokens),
            (3, 430),
            "Pass-23 P1 #1 (non-attrib): 不可归因时保留既有汇总与新事件，绝不盲猜乱减"
        );
        let preserved_ambig_sem: String = lock_conn!(db_na.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup
             WHERE data_source = 'grok_session' AND request_id LIKE ?1",
            [format!("grok_session_ambiguous:{sid_na}:%")],
            |r| r.get(0),
        )?;
        assert!(
            preserved_ambig_sem.ends_with(&format!("{unit_sep}100:200:0")),
            "Pass-23 P1 #1 (non-attrib): 第二所有者的归档计数器后缀必须完整保留在隔离主键下"
        );
        crate::services::session_usage::record_source_sync(
            &db_na,
            "grokbuild",
            &Ok(r_na1),
        )?;
        let st_na1: String = lock_conn!(db_na.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st_na1, "scan_failed");

        force_rescan(&db_na, &f_na)?;
        let r_na2 = sync_grokbuild_usage_from_roots(&db_na, std::slice::from_ref(&s_na))?;
        assert!(
            r_na2.imported == 0
                && r_na2.skipped == 2
                && r_na2.suspected_duplicates >= 1
                && !r_na2.errors.is_empty(),
            "Pass-23 P1 #1 (non-attrib second scan): 二次重扫必须持续报告未决记账冲突"
        );
        let sum_na2 = db_na.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_na2.total_requests, sum_na2.total_output_tokens),
            (3, 430)
        );
        crate::services::session_usage::record_source_sync(
            &db_na,
            "grokbuild",
            &Ok(r_na2),
        )?;
        let st_na2: String = lock_conn!(db_na.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st_na2, "scan_failed");
    }

    // Pass-24 P1 #1：非严格表 `usage_daily_rollups.avg_latency_ms` 在真实剪枝 `(1, 2)` -> `1.5` 与 `(0, 1)` -> `0.5`
    // 下产生 SQLite REAL 分数延迟时，严禁因 `i64` 解码失败中止整个文件同步，亦不得因截断将 `0.5` 误判为零延迟减半！
    // 两种分数样本均须顺利提交 `v3` 标记、保留隔离证据、导入无关新事件（3 / 430）并在两次重扫中持久化 `scan_failed`！
    for (lat_tag, lat_a, lat_b, exp_avg) in
        [("1-2", 1i64, 2i64, 1.5f64), ("0-1", 0i64, 1i64, 0.5f64)]
    {
        let unit_sep = char::from(31u8);
        let tag_fl = format!("p24-1-frac-lat-{lat_tag}");
        let (s_fl, f_fl) = make_session_file(&tag_fl);
        let db_fl = Database::memory()?;
        let sid_fl = format!("sid-{tag_fl}");
        let key_a_fl = format!("grok_session:{sid_fl}:{raw_dup_pid}:M");
        let key_b_fl = format!("grok_session:{sid_fl}:{enc_dup_seg}:M");
        let probe_fl = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("M".into(), GrokCounters::default())],
        };
        let fp_fl = grok_event_fallback_fingerprint(&sid_fl, &probe_fl);
        {
            let conn = lock_conn!(db_fl.conn);
            for (k, lv) in [(&key_a_fl, lat_a), (&key_b_fl, lat_b)] {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'M', 'M',
                        100, 200, 0, 0, '0', '0', '0', '0', '0', ?2, 200, 0, '1.0', ?3, 'grok_session', ?4
                    )",
                    rusqlite::params![k, lv, ts_epoch, &sid_fl],
                )?;
            }
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &key_b_fl,
                    format!("grok_session_semantic:{fp_fl}:M"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    &sid_fl
                ],
            )?;
        }
        assert_eq!(db_fl.rollup_and_prune(30)?, 2);
        let stored_avg: f64 = lock_conn!(db_fl.conn).query_row(
            "SELECT CAST(avg_latency_ms AS REAL) FROM usage_daily_rollups WHERE app_type = 'grokbuild' AND model = 'M'",
            [],
            |r| r.get(0),
        )?;
        assert!(
            (stored_avg - exp_avg).abs() < 1e-9,
            "Pass-24 P1 #1 ({tag_fl}): 真实剪枝后 SQLite 聚合延迟确为分数 {exp_avg}"
        );

        fs::write(&f_fl, format!("{turn_dup}\n{turn_fresh}\n")).unwrap();
        let r_fl1 = sync_grokbuild_usage_from_roots(&db_fl, std::slice::from_ref(&s_fl))?;
        assert!(
            r_fl1.imported == 1
                && r_fl1.suspected_duplicates >= 1
                && !r_fl1.errors.is_empty(),
            "Pass-24 P1 #1 ({tag_fl}): 分数延迟桶不得中止文件迁移或吞没无关新事件"
        );
        let sum_fl1 = db_fl.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_fl1.total_requests, sum_fl1.total_output_tokens),
            (3, 430),
            "Pass-24 P1 #1 ({tag_fl}): 分数延迟桶必须进入 PreserveConflict 保留 3 / 430"
        );
        let fl_ambig_sem: String = lock_conn!(db_fl.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup
             WHERE data_source = 'grok_session' AND request_id LIKE ?1",
            [format!("grok_session_ambiguous:{sid_fl}:%")],
            |r| r.get(0),
        )?;
        assert!(fl_ambig_sem.ends_with(&format!("{unit_sep}100:200:0")));
        let fl_marker: String = lock_conn!(db_fl.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
            rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, &sid_fl],
            |r| r.get(0),
        )?;
        assert_eq!(fl_marker, GROK_STABLE_KEY_MARKER_VERSION);
        crate::services::session_usage::record_source_sync(
            &db_fl,
            "grokbuild",
            &Ok(r_fl1),
        )?;
        let st_fl1: String = lock_conn!(db_fl.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st_fl1, "scan_failed");

        force_rescan(&db_fl, &f_fl)?;
        let r_fl2 = sync_grokbuild_usage_from_roots(&db_fl, std::slice::from_ref(&s_fl))?;
        assert!(
            r_fl2.imported == 0
                && r_fl2.skipped == 2
                && r_fl2.suspected_duplicates >= 1
                && !r_fl2.errors.is_empty()
        );
        let sum_fl2 = db_fl.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_fl2.total_requests, sum_fl2.total_output_tokens),
            (3, 430)
        );
        crate::services::session_usage::record_source_sync(
            &db_fl,
            "grokbuild",
            &Ok(r_fl2),
        )?;
        let st_fl2: String = lock_conn!(db_fl.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st_fl2, "scan_failed");
    }

    // Pass-24 P1 #2：配对无账本旧贡献对照（paired legacy-contributor control）：
    // 与 `both-live-then-pruned` 完全相同的单桶 `2×` 数值（2 requests / 200 in / 400 out / 零成本零延迟），
    // 但其中 1 笔来自当前会话 A/B（仅入账 1 次），另 1 笔来自另一会话在账本时代之前已剪枝的无账本真实请求
    // （保留 `session_log_sync` 旧游标 `last_tail_fingerprint = NULL`）。严禁误当 A+B 双算减半抹除旧会话真实贡献！
    {
        let unit_sep = char::from(31u8);
        let (s_lc, f_lc) = make_session_file("p24-2-legacy-contrib");
        let db_lc = Database::memory()?;
        let sid_lc = "sid-p24-2-legacy-contrib";
        let key_a_lc = format!("grok_session:{sid_lc}:{raw_dup_pid}:M");
        let key_b_lc = format!("grok_session:{sid_lc}:{enc_dup_seg}:M");
        let alias_lc = format!("grok_session:{sid_lc}:idx0:M");
        let legacy_other_key = "grok_session:sid-preledger-other:idx0:M";
        let probe_lc = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("M".into(), GrokCounters::default())],
        };
        let fp_lc = grok_event_fallback_fingerprint(sid_lc, &probe_lc);
        {
            let conn = lock_conn!(db_lc.conn);
            // 用真实剪枝生成与 `both-live-then-pruned` 算术完全一致的 `2×` 桶（1 笔来自另一旧会话 + 1 笔来自当前会话）
            for (k, sid_owner) in [
                (legacy_other_key, "sid-preledger-other"),
                (key_a_lc.as_str(), sid_lc),
            ] {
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
                    rusqlite::params![k, ts_epoch, sid_owner],
                )?;
            }
        }
        assert_eq!(db_lc.rollup_and_prune(30)?, 2);
        {
            let conn = lock_conn!(db_lc.conn);
            // 模拟另一会话在账本出现前已剪枝：无 `session_usage_dedup` 行，仅保留旧时代游标 `last_tail_fingerprint = NULL`
            conn.execute(
                "DELETE FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [legacy_other_key],
            )?;
            let other_legacy_path = root
                .path()
                .join("legacy-archive")
                .join("enc")
                .join("sid-preledger-other")
                .join("updates.jsonl")
                .to_string_lossy()
                .to_string();
            conn.execute(
                "INSERT INTO session_log_sync
                     (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, last_tail_fingerprint)
                 VALUES (?1, 100, 1, ?2, NULL, NULL)",
                rusqlite::params![&other_legacy_path, ts_epoch],
            )?;
            // 当前会话拥有与 `#27 both-pruned` 完全相同的双账本表示（A/B 共对应单笔 100/200）
            conn.execute(
                "INSERT OR REPLACE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        ('grok_session', ?3, ?4, 1),
                        ('grok_session', ?5, ?1, 1),
                        (?6, ?7, 'v2', 1)",
                rusqlite::params![
                    &key_a_lc,
                    format!("grok_session_model:M{unit_sep}100:200:0"),
                    &key_b_lc,
                    format!("grok_session_semantic:{fp_lc}:M{unit_sep}100:200:0"),
                    &alias_lc,
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid_lc
                ],
            )?;
        }

        fs::write(&f_lc, format!("{turn_dup}\n{turn_fresh}\n")).unwrap();
        let r_lc1 = sync_grokbuild_usage_from_roots(&db_lc, std::slice::from_ref(&s_lc))?;
        assert!(
            r_lc1.imported == 1
                && r_lc1.suspected_duplicates >= 1
                && !r_lc1.errors.is_empty(),
            "Pass-24 P1 #2: 存在无账本历史 Grok 游标时严禁盲目减半 2× 桶"
        );
        let sum_lc1 = db_lc.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_lc1.total_requests, sum_lc1.total_output_tokens),
            (3, 430),
            "Pass-24 P1 #2: 另一会话的无账本真实贡献必须完整保留为 3 / 430（绝不可掉到 2 / 230）"
        );
        crate::services::session_usage::record_source_sync(
            &db_lc,
            "grokbuild",
            &Ok(r_lc1),
        )?;
        let st_lc1: String = lock_conn!(db_lc.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st_lc1, "scan_failed");

        force_rescan(&db_lc, &f_lc)?;
        let r_lc2 = sync_grokbuild_usage_from_roots(&db_lc, std::slice::from_ref(&s_lc))?;
        assert!(
            r_lc2.imported == 0
                && r_lc2.skipped == 2
                && r_lc2.suspected_duplicates >= 1
                && !r_lc2.errors.is_empty()
        );
        let sum_lc2 = db_lc.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_lc2.total_requests, sum_lc2.total_output_tokens),
            (3, 430)
        );
        crate::services::session_usage::record_source_sync(
            &db_lc,
            "grokbuild",
            &Ok(r_lc2),
        )?;
        let st_lc2: String = lock_conn!(db_lc.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st_lc2, "scan_failed");
    }

    // Pass-24 P1 #3：被隔离至 `grok_session_ambiguous:` 的争议所有者所关联的已淘汰 `:unknown` 转发别名
    // （`grok_session:<sid>:fallback:<fp>:unknown -> grok_session_ambiguous:...`, `has_entry_id = 1`）
    // 必须继续保持已淘汰转发指针语义！后续 rewind 至同时间戳独立新稳定事件 `C:M` (100/10) 时，
    // 严禁将该旧 `:unknown` 别名当成未淘汰占位吸收 `C:M`，确保 `C:M` 真实入库（4 / 440）且别名目标保持不变！
    {
        let (s_ru, f_ru) = make_session_file("p24-3-retired-unk-quarantine");
        let db_ru = Database::memory()?;
        let sid_ru = "sid-p24-3-retired-unk-quarantine";
        let key_a_ru = format!("grok_session:{sid_ru}:{raw_dup_pid}:M");
        let key_b_ru = format!("grok_session:{sid_ru}:{enc_dup_seg}:M");
        let probe_ru = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("M".into(), GrokCounters::default())],
        };
        let fp_ru = grok_event_fallback_fingerprint(sid_ru, &probe_ru);
        let retired_unk_alias = format!("grok_session:{sid_ru}:fallback:{fp_ru}:unknown");
        {
            let conn = lock_conn!(db_ru.conn);
            for (k, cost_s) in [(&key_a_ru, "0.01"), (&key_b_ru, "0.03")] {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'M', 'M',
                        100, 200, 0, 0, '0', '0', '0', '0', ?2, 0, 200, 0, '1.0', ?3, 'grok_session', ?4
                    )",
                    rusqlite::params![k, cost_s, ts_epoch, sid_ru],
                )?;
            }
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        ('grok_session', ?3, ?4, 1),
                        (?5, ?6, 'v2', 1)",
                rusqlite::params![
                    &key_b_ru,
                    format!("grok_session_semantic:{fp_ru}:M"),
                    &retired_unk_alias,
                    &key_a_ru,
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid_ru
                ],
            )?;
        }
        assert_eq!(db_ru.rollup_and_prune(30)?, 2);

        fs::write(&f_ru, format!("{turn_dup}\n{turn_fresh}\n")).unwrap();
        let r_ru1 = sync_grokbuild_usage_from_roots(&db_ru, std::slice::from_ref(&s_ru))?;
        assert!(
            r_ru1.imported == 1
                && r_ru1.suspected_duplicates >= 1
                && !r_ru1.errors.is_empty()
        );
        let sum_ru1 = db_ru.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_ru1.total_requests, sum_ru1.total_output_tokens),
            (3, 430)
        );
        let alias_target_before: String = lock_conn!(db_ru.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&retired_unk_alias],
            |r| r.get(0),
        )?;
        assert!(
            alias_target_before.starts_with(&format!("grok_session_ambiguous:{sid_ru}:")),
            "Pass-24 P1 #3: 已淘汰 :unknown 转发别名在 A 隔离后应指向 grok_session_ambiguous: 目标"
        );

        // Rewind 至同时间戳独立稳定轮次 `C:M` (100 in / 10 out) -> 必须真实导入为 4 / 440！
        let turn_c_indep = grok_turn_line(
            ts_iso,
            Some("c-independent"),
            single_model_usage("M", 100, 10),
        );
        force_rescan(&db_ru, &f_ru)?;
        fs::write(&f_ru, format!("{turn_c_indep}\n")).unwrap();
        let r_ru2 = sync_grokbuild_usage_from_roots(&db_ru, std::slice::from_ref(&s_ru))?;
        assert_eq!(
            r_ru2.imported, 1,
            "Pass-24 P1 #3: 同时间戳独立新稳定事件 C:M 严禁被隔离所有者的旧 :unknown 别名吞没"
        );
        assert!(
            r_ru2.suspected_duplicates >= 1 && !r_ru2.errors.is_empty(),
            "Pass-24 P1 #3: 未决迁移冲突告警在 rewind 后仍须保留"
        );
        let sum_ru2 = db_ru.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_ru2.total_requests, sum_ru2.total_output_tokens),
            (4, 440)
        );
        let c_detail_toks: (i64, i64) = lock_conn!(db_ru.conn).query_row(
            "SELECT input_tokens, output_tokens FROM proxy_request_logs WHERE request_id = ?1",
            [format!("grok_session:{sid_ru}:c-independent:M")],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(c_detail_toks, (100, 10));
        let alias_target_after: String = lock_conn!(db_ru.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&retired_unk_alias],
            |r| r.get(0),
        )?;
        assert_eq!(
            alias_target_after, alias_target_before,
            "Pass-24 P1 #3: 已淘汰 :unknown 别名目标不得被改写给无关事件 C:M"
        );

        // 再次重放 `C:M` -> 幂等跳过，保持 4 / 440 与原隔离别名目标！
        force_rescan(&db_ru, &f_ru)?;
        let r_ru3 = sync_grokbuild_usage_from_roots(&db_ru, std::slice::from_ref(&s_ru))?;
        assert_eq!((r_ru3.imported, r_ru3.skipped), (0, 1));
        let sum_ru3 = db_ru.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_ru3.total_requests, sum_ru3.total_output_tokens),
            (4, 440)
        );
        let alias_target_replay: String = lock_conn!(db_ru.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&retired_unk_alias],
            |r| r.get(0),
        )?;
        assert_eq!(alias_target_replay, alias_target_before);
    }
}
