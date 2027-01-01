{
    // Pass-24 P1 #4：文件 mtime 未变（`last_modified == file_modified`、无重写、无 `force_rescan`）的静默 v2 会话
    // 在正常扫描时必须先完成 `v2 -> v3` 迁移（可修双算桶 `2 / 400 -> 1 / 200` + `complete`，不可归因桶保留 `2 / 400` + `scan_failed`），
    // 随后第二次未变扫描走 `v3` 快速路径保持完全一致的结果与来源状态！
    for (uch_tag, non_attrib_cost) in [("repairable", false), ("conflict", true)] {
        let tag_uc = format!("p24-4-unchanged-{uch_tag}");
        let (s_uc, f_uc) = make_session_file(&tag_uc);
        let db_uc = Database::memory()?;
        let sid_uc = format!("sid-{tag_uc}");
        let key_a_uc = format!("grok_session:{sid_uc}:{raw_dup_pid}:M");
        let key_b_uc = format!("grok_session:{sid_uc}:{enc_dup_seg}:M");
        let probe_uc = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("M".into(), GrokCounters::default())],
        };
        let fp_uc = grok_event_fallback_fingerprint(&sid_uc, &probe_uc);

        // 先把磁盘会话文件写好并读取其真实 mtime，后续全程不再改写文件或调用 `force_rescan`！
        fs::write(&f_uc, format!("{turn_dup}\n")).unwrap();
        let exact_mtime = metadata_modified_nanos(&fs::metadata(&f_uc).unwrap());
        {
            let conn = lock_conn!(db_uc.conn);
            for (k, cost_s) in [
                (&key_a_uc, if non_attrib_cost { "0.01" } else { "0" }),
                (&key_b_uc, if non_attrib_cost { "0.03" } else { "0" }),
            ] {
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
                    rusqlite::params![k, cost_s, ts_epoch, &sid_uc],
                )?;
            }
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &key_b_uc,
                    format!("grok_session_semantic:{fp_uc}:M"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    &sid_uc
                ],
            )?;
            conn.execute(
                "INSERT INTO session_log_sync
                     (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, last_tail_fingerprint)
                 VALUES (?1, ?2, 1, ?3, NULL, 0)",
                rusqlite::params![
                    f_uc.to_string_lossy().to_string(),
                    exact_mtime,
                    ts_epoch
                ],
            )?;
        }
        assert_eq!(db_uc.rollup_and_prune(30)?, 2);

        // 第一次普通扫描（文件未变，无 `force_rescan`）
        let r_uc1 = sync_grokbuild_usage_from_roots(&db_uc, std::slice::from_ref(&s_uc))?;
        let uc_marker: String = lock_conn!(db_uc.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
            rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, &sid_uc],
            |r| r.get(0),
        )?;
        assert_eq!(uc_marker, GROK_STABLE_KEY_MARKER_VERSION);
        crate::services::session_usage::record_source_sync(
            &db_uc,
            "grokbuild",
            &Ok(r_uc1.clone()),
        )?;
        let st_uc1: String = lock_conn!(db_uc.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        let sum_uc1 = db_uc.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        if !non_attrib_cost {
            assert_eq!(r_uc1.errors.len(), 0);
            assert_eq!(st_uc1, "complete");
            assert_eq!(
                (sum_uc1.total_requests, sum_uc1.total_output_tokens),
                (1, 200),
                "Pass-24 P1 #4 (repairable): 未变文件首次正常扫描必须完成双算修复 2/400 -> 1/200"
            );
        } else {
            assert!(r_uc1.suspected_duplicates >= 1 && !r_uc1.errors.is_empty());
            assert_eq!(st_uc1, "scan_failed");
            assert_eq!(
                (sum_uc1.total_requests, sum_uc1.total_output_tokens),
                (2, 400)
            );
        }

        // 第二次普通扫描（仍无重写、无 `force_rescan`，走已提交 `v3` 的快速返回路径）
        let r_uc2 = sync_grokbuild_usage_from_roots(&db_uc, std::slice::from_ref(&s_uc))?;
        crate::services::session_usage::record_source_sync(
            &db_uc,
            "grokbuild",
            &Ok(r_uc2.clone()),
        )?;
        let st_uc2: String = lock_conn!(db_uc.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        let sum_uc2 = db_uc.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        if !non_attrib_cost {
            assert_eq!(r_uc2.errors.len(), 0);
            assert_eq!(st_uc2, "complete");
            assert_eq!(
                (sum_uc2.total_requests, sum_uc2.total_output_tokens),
                (1, 200)
            );
        } else {
            assert!(r_uc2.suspected_duplicates >= 1 && !r_uc2.errors.is_empty());
            assert_eq!(st_uc2, "scan_failed");
            assert_eq!(
                (sum_uc2.total_requests, sum_uc2.total_output_tokens),
                (2, 400)
            );
        }
    }

    // Pass-24 P2 #7：`classify_pruned_duplicate_pair_on_conn` 必须优先信任权威模型元数据而非 `:M` 文本后缀：
    // - 另一会话存在带 `grok_session_model:vendor:M` 的 `vendor:M` 归档行及独立 `vendor:M` 聚合桶时，不得误阻断 `M` 的 `2×` 修复（`M` 修复为 2/230，全库含 `vendor:M` 50 共 3/280）；
    // - 相反，若另一会话存在真正的第三条 `M` 归档所有者（100/50），则必须阻断减半并进入 `PreserveConflict`（全库 4/480 + `scan_failed`）！
    for (other_tag, other_model, expect_repair) in [
        ("vendor-colon-m", "vendor:M", true),
        ("genuine-third-m", "M", false),
    ] {
        let tag_m7 = format!("p24-7-{other_tag}");
        let (s_m7, f_m7) = make_session_file(&tag_m7);
        let db_m7 = Database::memory()?;
        let sid_m7 = format!("sid-{tag_m7}");
        let key_a_m7 = format!("grok_session:{sid_m7}:{raw_dup_pid}:M");
        let key_b_m7 = format!("grok_session:{sid_m7}:{enc_dup_seg}:M");
        let other_req_id =
            format!("grok_session:sid-other-{other_tag}:p-other:{other_model}");
        let probe_m7 = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("M".into(), GrokCounters::default())],
        };
        let fp_m7 = grok_event_fallback_fingerprint(&sid_m7, &probe_m7);
        {
            let conn = lock_conn!(db_m7.conn);
            for k in [&key_a_m7, &key_b_m7] {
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
                    rusqlite::params![k, ts_epoch, &sid_m7],
                )?;
            }
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (
                    ?1, '_grok_session', 'grokbuild', ?2, ?2,
                    100, 50, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'grok_session', ?4
                )",
                rusqlite::params![
                    &other_req_id,
                    other_model,
                    ts_epoch,
                    format!("sid-other-{other_tag}")
                ],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &key_b_m7,
                    format!("grok_session_semantic:{fp_m7}:M"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    &sid_m7
                ],
            )?;
        }
        assert_eq!(db_m7.rollup_and_prune(30)?, 3);

        fs::write(&f_m7, format!("{turn_dup}\n{turn_fresh}\n")).unwrap();
        let r_m7_1 = sync_grokbuild_usage_from_roots(&db_m7, std::slice::from_ref(&s_m7))?;
        let sum_m7_1 =
            db_m7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        if expect_repair {
            assert_eq!(
                (r_m7_1.imported, r_m7_1.errors.len()),
                (1, 0),
                "Pass-24 P2 #7 ({other_tag}): vendor:M 权威模型元数据不得误阻断 M 的修复"
            );
            assert_eq!(
                (sum_m7_1.total_requests, sum_m7_1.total_output_tokens),
                (3, 280),
                "Pass-24 P2 #7 ({other_tag}): M 修复为 2/230 加上独立 vendor:M 1/50 共 3/280"
            );
            let m_only_reqs: i64 = lock_conn!(db_m7.conn).query_row(
                "SELECT request_count FROM usage_daily_rollups WHERE app_type = 'grokbuild' AND model = 'M'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(m_only_reqs, 1);
        } else {
            assert!(
                r_m7_1.imported == 1
                    && r_m7_1.suspected_duplicates >= 1
                    && !r_m7_1.errors.is_empty(),
                "Pass-24 P2 #7 ({other_tag}): 真正的第三条 M 归档所有者必须阻断减半"
            );
            assert_eq!(
                (sum_m7_1.total_requests, sum_m7_1.total_output_tokens),
                (4, 480)
            );
        }

        force_rescan(&db_m7, &f_m7)?;
        let r_m7_2 = sync_grokbuild_usage_from_roots(&db_m7, std::slice::from_ref(&s_m7))?;
        let sum_m7_2 =
            db_m7.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        if expect_repair {
            assert_eq!(
                (r_m7_2.imported, r_m7_2.skipped, r_m7_2.errors.len()),
                (0, 2, 0)
            );
            assert_eq!(
                (sum_m7_2.total_requests, sum_m7_2.total_output_tokens),
                (3, 280)
            );
        } else {
            assert!(
                r_m7_2.imported == 0
                    && r_m7_2.skipped == 2
                    && r_m7_2.suspected_duplicates >= 1
                    && !r_m7_2.errors.is_empty()
            );
            assert_eq!(
                (sum_m7_2.total_requests, sum_m7_2.total_output_tokens),
                (4, 480)
            );
        }
    }

    // Pass-25 P1 #2 逆向对称对照：`vendor:M` 桶内存在 1 笔当前会话单贡献双账本 `A/B` (100/200)
    // + 1 笔另一会话已归档的无模型元数据自指账本行 `grok_session:sid-other-self:a:vendor:M` (`\x1f100:200:0`)
    // 构成与可修 `2×` 算术完全一致的零成本零延迟桶（2 / 400）。
    // 无权威元数据时严禁凭最后一段 `:M` 猜测排除第三方所有者误减半，必须保守保留 `3 / 430` + `scan_failed`！
    {
        let unit_sep = char::from(31u8);
        let (s_vm, f_vm) = make_session_file("p25-2-selfref-vendor-m");
        let db_vm = Database::memory()?;
        let sid_vm = "sid-p25-2-selfref-vendor-m";
        let key_a_vm = format!("grok_session:{sid_vm}:{raw_dup_pid}:vendor:M");
        let key_b_vm = format!("grok_session:{sid_vm}:{enc_dup_seg}:vendor:M");
        let alias_vm = format!("grok_session:{sid_vm}:idx0:vendor:M");
        let self_ref_other = "grok_session:sid-other-self:a:vendor:M";
        let probe_vm = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("vendor:M".into(), GrokCounters::default())],
        };
        let fp_vm = grok_event_fallback_fingerprint(sid_vm, &probe_vm);
        {
            let conn = lock_conn!(db_vm.conn);
            for (k, owner_sid) in [
                (self_ref_other, "sid-other-self"),
                (key_a_vm.as_str(), sid_vm),
            ] {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', 'vendor:M', 'vendor:M',
                        100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'grok_session', ?3
                    )",
                    rusqlite::params![k, ts_epoch, owner_sid],
                )?;
            }
        }
        assert_eq!(db_vm.rollup_and_prune(30)?, 2);
        {
            let conn = lock_conn!(db_vm.conn);
            // 将第三方归档行还原为无 `grok_session_model:` 元数据的历史自指归档形态
            conn.execute(
                "UPDATE session_usage_dedup SET semantic_id = ?1
                 WHERE data_source = 'grok_session' AND request_id = ?2",
                rusqlite::params![
                    format!("{self_ref_other}{unit_sep}100:200:0"),
                    self_ref_other
                ],
            )?;
            conn.execute(
                "INSERT OR REPLACE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        ('grok_session', ?3, ?4, 1),
                        ('grok_session', ?5, ?1, 1),
                        (?6, ?7, 'v2', 1)",
                rusqlite::params![
                    &key_a_vm,
                    format!("grok_session_model:vendor:M{unit_sep}100:200:0"),
                    &key_b_vm,
                    format!("grok_session_semantic:{fp_vm}:vendor:M{unit_sep}100:200:0"),
                    &alias_vm,
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid_vm
                ],
            )?;
        }
        let turn_dup_vm = grok_turn_line(
            ts_iso,
            Some(&raw_dup_pid),
            single_model_usage("vendor:M", 100, 200),
        );
        let turn_fresh_vm = grok_turn_line(
            "2026-06-01T12:00:10.000Z",
            Some("fresh-independent"),
            single_model_usage("vendor:M", 50, 30),
        );
        fs::write(&f_vm, format!("{turn_dup_vm}\n{turn_fresh_vm}\n")).unwrap();
        let r_vm1 = sync_grokbuild_usage_from_roots(&db_vm, std::slice::from_ref(&s_vm))?;
        assert!(
            r_vm1.imported == 1
                && r_vm1.suspected_duplicates >= 1
                && !r_vm1.errors.is_empty(),
            "Pass-25 P1 #2: 存在无元数据自指 vendor:M 第三方归档时严禁误减半"
        );
        let sum_vm1 = db_vm.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_vm1.total_requests, sum_vm1.total_output_tokens),
            (3, 430)
        );
        crate::services::session_usage::record_source_sync(
            &db_vm,
            "grokbuild",
            &Ok(r_vm1),
        )?;
        let st_vm1: String = lock_conn!(db_vm.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st_vm1, "scan_failed");

        force_rescan(&db_vm, &f_vm)?;
        let r_vm2 = sync_grokbuild_usage_from_roots(&db_vm, std::slice::from_ref(&s_vm))?;
        assert!(
            r_vm2.imported == 0
                && r_vm2.skipped == 2
                && r_vm2.suspected_duplicates >= 1
                && !r_vm2.errors.is_empty()
        );
        let sum_vm2 = db_vm.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_vm2.total_requests, sum_vm2.total_output_tokens),
            (3, 430)
        );
        crate::services::session_usage::record_source_sync(
            &db_vm,
            "grokbuild",
            &Ok(r_vm2),
        )?;
        let st_vm2: String = lock_conn!(db_vm.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st_vm2, "scan_failed");
    }

    // Pass-25 P1 #1：未变冲突文件的早期 v2 静默迁移绝不得用裸 `-1` 抹除升级前旧游标 `(NULL, NULL)` 的历史边界证据：
    // (a) `unchanged -> changed`：同一会话拥有未升级旧游标 `(last_byte_offset=NULL, last_tail_fingerprint=NULL)`
    //     与一笔已聚合无账本同日历史轮次 `H:M` (100/80)；首次未变扫描触发冲突迁移后旧游标保持完好，
    //     随后追加新轮次触发重扫时，`H:M` 仍受旧边界保护不被二次入账（保持 `4 / 510` 并原子冻结 `last_byte_offset IS NOT NULL`）；
    // (b) 双会话扫描序：先扫描携带旧游标 `(NULL, NULL)` 的未变 `N` 模型冲突文件（该旧会话另有一笔已剪枝无账本 `M` 100/200 贡献），
    //     同轮再扫描 `M` 模型双账本会话，旧游标证据仍在，严禁误减半混合 `M` 桶！
    {
        // (a) Unchanged -> changed 保留升级前历史边界
        let (s_ub, f_ub) = make_session_file("p25-1a-unchanged-then-changed");
        let db_ub = Database::memory()?;
        let sid_ub = "sid-p25-1a-unchanged-then-changed";
        let hist_iso = "2026-06-01T11:59:50.000Z";
        let hist_epoch = chrono::DateTime::parse_from_rfc3339(hist_iso)
            .unwrap()
            .timestamp();
        let turn_hist = grok_turn_line(
            hist_iso,
            Some("hist-preledger"),
            single_model_usage("M", 100, 80),
        );
        let key_a_ub = format!("grok_session:{sid_ub}:{raw_dup_pid}:M");
        let key_b_ub = format!("grok_session:{sid_ub}:{enc_dup_seg}:M");
        let probe_ub = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("M".into(), GrokCounters::default())],
        };
        let fp_ub = grok_event_fallback_fingerprint(sid_ub, &probe_ub);

        let set_file_epoch_mtime = |p: &Path, secs: i64| {
            let st = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
            fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(st)
                .unwrap();
        };
        fs::write(&f_ub, format!("{turn_hist}\n{turn_dup}\n")).unwrap();
        set_file_epoch_mtime(&f_ub, ts_epoch + 20);
        let ub_mtime = metadata_modified_nanos(&fs::metadata(&f_ub).unwrap());
        {
            let conn = lock_conn!(db_ub.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (
                    'grok_session:sid-p25-1a-unchanged-then-changed:idx0:M', '_grok_session', 'grokbuild', 'M', 'M',
                    100, 80, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'grok_session', ?2
                )",
                rusqlite::params![hist_epoch, sid_ub],
            )?;
            for (k, cost_s) in [(&key_a_ub, "0.01"), (&key_b_ub, "0.03")] {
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
                    rusqlite::params![k, cost_s, ts_epoch, sid_ub],
                )?;
            }
        }
        assert_eq!(db_ub.rollup_and_prune(30)?, 3);
        {
            let conn = lock_conn!(db_ub.conn);
            // 删除历史轮次的账本行，模拟账本时代之前已剪枝的无账本历史贡献 + 未升级游标 `(NULL, NULL)`（水位严格位于 12:00:30Z）
            conn.execute(
                "DELETE FROM session_usage_dedup
                 WHERE data_source = 'grok_session'
                   AND request_id = 'grok_session:sid-p25-1a-unchanged-then-changed:idx0:M'",
                [],
            )?;
            conn.execute(
                "INSERT OR REPLACE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &key_b_ub,
                    format!("grok_session_semantic:{fp_ub}:M\x1f100:200:0"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid_ub
                ],
            )?;
            conn.execute(
                "INSERT INTO session_log_sync
                     (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, last_tail_fingerprint)
                 VALUES (?1, ?2, 2, ?3, NULL, NULL)",
                rusqlite::params![
                    f_ub.to_string_lossy().to_string(),
                    ub_mtime,
                    ts_epoch + 30
                ],
            )?;
        }

        // 1) 未变文件首次正常扫描 -> 迁移至 v3 并暴露冲突，但 `(NULL, NULL)` 旧游标保持不被抹除！
        let r_ub1 = sync_grokbuild_usage_from_roots(&db_ub, std::slice::from_ref(&s_ub))?;
        assert!(r_ub1.suspected_duplicates >= 1 && !r_ub1.errors.is_empty());
        let cur_after_ub1: (Option<i64>, Option<i64>) = lock_conn!(db_ub.conn).query_row(
            "SELECT last_byte_offset, last_tail_fingerprint FROM session_log_sync WHERE file_path = ?1",
            [f_ub.to_string_lossy().to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            cur_after_ub1,
            (None, None),
            "Pass-25 P1 #1 (1a): 未变迁移不得用裸 -1 破坏未冻结的升级前旧游标"
        );

        // 2) 文件追加位于旧水位 (12:00:30Z) 之后的新轮次 `12:01:00Z` -> 历史无账本 `turn_hist` (80) 被旧边界拦截跳过，
        //    仅导入水位后的新事件 (30)，总计 4 / 510，且原子冻结 `(Some(2), Some(-(ts_epoch + 30)))`！
        let turn_post_wm = grok_turn_line(
            "2026-06-01T12:01:00.000Z",
            Some("post-wm-fresh"),
            single_model_usage("M", 50, 30),
        );
        fs::write(&f_ub, format!("{turn_hist}\n{turn_dup}\n{turn_post_wm}\n")).unwrap();
        set_file_epoch_mtime(&f_ub, ts_epoch + 65);
        let r_ub2 = sync_grokbuild_usage_from_roots(&db_ub, std::slice::from_ref(&s_ub))?;
        assert_eq!(
            r_ub2.imported, 1,
            "Pass-25 P1 #1 / Pass-26 P2 #7 (1a): 水位前历史轮次跳过且水位后新轮次必须正常导入"
        );
        assert!(r_ub2.suspected_duplicates >= 1 && !r_ub2.errors.is_empty());
        let sum_ub2 = db_ub.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_ub2.total_requests, sum_ub2.total_output_tokens),
            (4, 510)
        );
        let hist_detail_cnt: i64 = lock_conn!(db_ub.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = 'grok_session:sid-p25-1a-unchanged-then-changed:hist-preledger:M'",
            [],
            |r| r.get(0),
        )?;
        let post_wm_detail_out: i64 = lock_conn!(db_ub.conn).query_row(
            "SELECT output_tokens FROM proxy_request_logs WHERE request_id = 'grok_session:sid-p25-1a-unchanged-then-changed:post-wm-fresh:M'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!((hist_detail_cnt, post_wm_detail_out), (0, 30));
        let cur_after_ub2: (Option<i64>, Option<i64>) = lock_conn!(db_ub.conn).query_row(
            "SELECT last_byte_offset, last_tail_fingerprint FROM session_log_sync WHERE file_path = ?1",
            [f_ub.to_string_lossy().to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            cur_after_ub2,
            (Some(2), Some(-(ts_epoch + 30))),
            "Pass-26 P2 #7 (1a): 变更全扫后必须精确冻结偏移 2 与完整负水位幅值 -(ts_epoch + 30)"
        );

        // (b) 双会话顺序：先扫带旧游标 `(NULL, NULL)` 的未变 `N` 冲突会话（兼有 `M` 无账本 100/200 贡献），再扫 `M` 双账本会话
        let unit_sep = char::from(31u8);
        let (s_n_first, f_n_first) = make_session_file("p25-1b-aaa-n-conflict");
        let (s_m_second, f_m_second) = make_session_file("p25-1b-zzz-m-pair");
        let db_ord = Database::memory()?;
        let sid_n = "sid-p25-1b-aaa-n-conflict";
        let sid_m = "sid-p25-1b-zzz-m-pair";
        let key_n_a = format!("grok_session:{sid_n}:{raw_dup_pid}:N");
        let key_n_b = format!("grok_session:{sid_n}:{enc_dup_seg}:N");
        let key_n_legacy_m = format!("grok_session:{sid_n}:idx0:M");
        let key_m_a = format!("grok_session:{sid_m}:{raw_dup_pid}:M");
        let key_m_b = format!("grok_session:{sid_m}:{enc_dup_seg}:M");
        let alias_m = format!("grok_session:{sid_m}:idx0:M");
        let probe_n = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("N".into(), GrokCounters::default())],
        };
        let probe_m = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: raw_dup_pid.clone(),
            cost_is_partial: false,
            per_model: vec![("M".into(), GrokCounters::default())],
        };
        let fp_n = grok_event_fallback_fingerprint(sid_n, &probe_n);
        let fp_m = grok_event_fallback_fingerprint(sid_m, &probe_m);

        let turn_dup_n =
            grok_turn_line(ts_iso, Some(&raw_dup_pid), single_model_usage("N", 50, 60));
        fs::write(&f_n_first, format!("{turn_dup_n}\n")).unwrap();
        let n_mtime = metadata_modified_nanos(&fs::metadata(&f_n_first).unwrap());
        fs::write(&f_m_second, format!("{turn_dup}\n{turn_fresh}\n")).unwrap();
        {
            let conn = lock_conn!(db_ord.conn);
            // N 冲突行 (2 × 60 = 120 on N, asymmetric cost)
            for (k, cost_s) in [(&key_n_a, "0.01"), (&key_n_b, "0.03")] {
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
                    rusqlite::params![k, cost_s, ts_epoch, sid_n],
                )?;
            }
            // M 桶由 N 会话的无账本历史贡献 (100/200) + M 会话单笔贡献 (100/200) 共同构成 2 × 200 = 400
            for (k, owner_sid) in
                [(key_n_legacy_m.as_str(), sid_n), (key_m_a.as_str(), sid_m)]
            {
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
                    rusqlite::params![k, ts_epoch, owner_sid],
                )?;
            }
        }
        assert_eq!(db_ord.rollup_and_prune(30)?, 4);
        {
            let conn = lock_conn!(db_ord.conn);
            conn.execute(
                "DELETE FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
                [&key_n_legacy_m],
            )?;
            conn.execute(
                "INSERT INTO session_log_sync
                     (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset, last_tail_fingerprint)
                 VALUES (?1, ?2, 2, ?3, NULL, NULL)",
                rusqlite::params![
                    f_n_first.to_string_lossy().to_string(),
                    n_mtime,
                    ts_epoch + 30
                ],
            )?;
            conn.execute(
                "INSERT OR REPLACE INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1),
                        ('grok_session', ?5, ?6, 1),
                        ('grok_session', ?7, ?8, 1),
                        ('grok_session', ?9, ?5, 1),
                        (?3, ?10, 'v2', 1)",
                rusqlite::params![
                    &key_n_b,
                    format!("grok_session_semantic:{fp_n}:N{unit_sep}50:60:0"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    sid_n,
                    &key_m_a,
                    format!("grok_session_model:M{unit_sep}100:200:0"),
                    &key_m_b,
                    format!("grok_session_semantic:{fp_m}:M{unit_sep}100:200:0"),
                    &alias_m,
                    sid_m
                ],
            )?;
        }

        // 按 `[s_n_first, s_m_second]` 顺序扫描：先处理未变 N 冲突文件，再处理 M 双账本文件 -> M 桶绝不得被减半！
        let roots_ord = vec![s_n_first.clone(), s_m_second.clone()];
        let r_ord1 = sync_grokbuild_usage_from_roots(&db_ord, &roots_ord)?;
        assert!(
            r_ord1.imported == 1
                && r_ord1.suspected_duplicates >= 2
                && !r_ord1.errors.is_empty(),
            "Pass-25 P1 #1 (1b): 先扫未变 N 冲突文件不得抹除旧游标导致后续 M 混合桶被误减半"
        );
        let m_rollup_reqs: (i64, i64) = lock_conn!(db_ord.conn).query_row(
            "SELECT request_count, output_tokens FROM usage_daily_rollups WHERE app_type = 'grokbuild' AND model = 'M'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            m_rollup_reqs,
            (2, 400),
            "Pass-25 P1 #1 (1b): 混合 M 聚合桶必须完整保留 2 / 400"
        );
        let sum_ord1 =
            db_ord.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_ord1.total_requests, sum_ord1.total_output_tokens),
            (5, 550)
        );
    }
}
