// 不可区分双解守卫正控：若携带 `grok_session_semantic:<fp>:` 的 `p~p~plain` 行收到同时间戳异解 `"p~p~plain"` 重放
// 或不同时间戳的新 `"p~plain"` 撞键，均必须拒绝重复插入/静默覆写并保留不确定性告警！
{
    let (s_dg, f_dg) = make_session_file("p22-1-dual-guard");
    let db_dg = Database::memory()?;
    let sid_dg = "sid-p22-1-dual-guard";
    let probe_dg = GrokUsageEvent {
        created_at: ts_epoch,
        raw_timestamp: format!("{ts_epoch}.250000000"),
        prompt_id: "p~p~plain".to_string(),
        cost_is_partial: false,
        per_model: vec![(shaped_fb_model.clone(), GrokCounters::default())],
    };
    let fp_dg = grok_event_fallback_fingerprint(sid_dg, &probe_dg);
    let stored_dg = format!("grok_session:{sid_dg}:p~p~plain:{shaped_fb_model}");
    {
        let conn = lock_conn!(db_dg.conn);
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
            rusqlite::params![&stored_dg, &shaped_fb_model, ts_epoch, sid_dg],
        )?;
        conn.execute(
            "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES ('grok_session', ?1, ?2, 1),
                    (?3, ?4, 'v2', 1)",
            rusqlite::params![
                &stored_dg,
                format!("grok_session_semantic:{fp_dg}:{shaped_fb_model}"),
                GROK_STABLE_KEY_V2_MARKER_SOURCE,
                sid_dg
            ],
        )?;
    }
    let alt_literal = grok_turn_line(
        ts_iso,
        Some("p~p~plain"),
        single_model_usage(&shaped_fb_model, 100, 200),
    );
    fs::write(&f_dg, format!("{alt_literal}\n")).unwrap();
    let r_dg1 = sync_grokbuild_usage_from_roots(&db_dg, std::slice::from_ref(&s_dg))?;
    assert!(
        r_dg1.imported == 0
            && r_dg1.suspected_duplicates >= 1
            && !r_dg1.errors.is_empty(),
        "Pass-22 P1 #1 (dual-guard literal): 不可区分异解重放严禁静默双算"
    );
    let sum_dg1 = db_dg.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum_dg1.total_requests, sum_dg1.total_output_tokens),
        (1, 200)
    );

    // 不同时间戳的新 `"p~plain"` (10 output) 撞上旧主键时同样必须拦截覆写并告警！
    let other_ts_plain = grok_turn_line(
        "2026-06-01T12:00:05.000Z",
        Some("p~plain"),
        single_model_usage(&shaped_fb_model, 100, 10),
    );
    force_rescan(&db_dg, &f_dg)?;
    fs::write(&f_dg, format!("{other_ts_plain}\n")).unwrap();
    let r_dg2 = sync_grokbuild_usage_from_roots(&db_dg, std::slice::from_ref(&s_dg))?;
    assert!(
        r_dg2.imported == 0
            && r_dg2.suspected_duplicates >= 1
            && !r_dg2.errors.is_empty(),
        "Pass-22 P1 #1 (dual-guard cross-turn): 跨轮次新 p~plain 严禁覆写旧字面量行"
    );
    let sum_dg2 = db_dg.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum_dg2.total_requests, sum_dg2.total_output_tokens),
        (1, 200)
    );

    // Pass-23 P1 #2 & Pass-24：同一快照文件内同时包含匹配指纹的 `p~plain` (220，区别于种子 200 以正证放行更新)
    // 与跨时间戳的 `p~plain` (10)（覆盖正序与逆序 + 二次重扫）：被守卫拒绝的跨轮次观察不得借 `DuplicateStableOf`
    // 覆写 220 -> 10，亦不得在逆序时抢占 primary 误拒合法所有者的 200 -> 220 更新！
    let match_ts_plain_200 = grok_turn_line(
        ts_iso,
        Some("p~plain"),
        single_model_usage(&shaped_fb_model, 100, 200),
    );
    let match_ts_plain_220 = grok_turn_line(
        ts_iso,
        Some("p~plain"),
        single_model_usage(&shaped_fb_model, 100, 220),
    );
    for (ord_tag, combined_body) in [
        (
            "matching-then-other",
            format!("{match_ts_plain_220}\n{other_ts_plain}\n"),
        ),
        (
            "other-then-matching",
            format!("{other_ts_plain}\n{match_ts_plain_220}\n"),
        ),
    ] {
        let (s_comb, f_comb) = make_session_file(&format!("p23-2-{ord_tag}"));
        let db_comb = Database::memory()?;
        let sid_comb = format!("sid-p23-2-{ord_tag}");
        let probe_comb = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: "p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_fb_model.clone(), GrokCounters::default())],
        };
        let fp_comb = grok_event_fallback_fingerprint(&sid_comb, &probe_comb);
        let stored_comb =
            format!("grok_session:{sid_comb}:p~p~plain:{shaped_fb_model}");
        let expected_sem_comb =
            format!("grok_session_semantic:{fp_comb}:{shaped_fb_model}");
        {
            let conn = lock_conn!(db_comb.conn);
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
                rusqlite::params![&stored_comb, &shaped_fb_model, ts_epoch, &sid_comb],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &stored_comb,
                    &expected_sem_comb,
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    &sid_comb
                ],
            )?;
        }
        fs::write(&f_comb, &combined_body).unwrap();
        let r_comb1 =
            sync_grokbuild_usage_from_roots(&db_comb, std::slice::from_ref(&s_comb))?;
        assert!(
            r_comb1.imported == 1
                && r_comb1.suspected_duplicates >= 1
                && !r_comb1.errors.is_empty(),
            "Pass-23 P1 #2 ({ord_tag}): 合法所有者 220 必须获准更新，同时跨轮次碰撞观察被拦截告警"
        );
        let sum_comb1 =
            db_comb.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_comb1.total_requests, sum_comb1.total_output_tokens),
            (1, 220),
            "Pass-23 P1 #2 ({ord_tag}): 受保护存活行必须精确更新为 1 / 220（区分于双拒 200 与覆写 10）"
        );
        let sem_after1: String = lock_conn!(db_comb.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&stored_comb],
            |r| r.get(0),
        )?;
        assert_eq!(sem_after1, expected_sem_comb);

        force_rescan(&db_comb, &f_comb)?;
        let r_comb2 =
            sync_grokbuild_usage_from_roots(&db_comb, std::slice::from_ref(&s_comb))?;
        assert!(
            r_comb2.imported == 0
                && r_comb2.skipped == 2
                && r_comb2.suspected_duplicates >= 1
                && !r_comb2.errors.is_empty(),
            "Pass-23 P1 #2 ({ord_tag}): 第二次重扫必须保持 0 导入与持续告警"
        );
        let sum_comb2 =
            db_comb.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_comb2.total_requests, sum_comb2.total_output_tokens),
            (1, 220)
        );
        let sem_after2: String = lock_conn!(db_comb.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&stored_comb],
            |r| r.get(0),
        )?;
        assert_eq!(sem_after2, expected_sem_comb);
    }

    // 同指纹双观察计数修正正控（same-fingerprint correction control）：`[200, 220]` 均在 `ts_iso` -> 1 / 220 且 0 告警，
    // 且原所有者的无 rank 语义主键不被 `#1` 污染（Pass-24 P2 #6）！
    let (s_sfc, f_sfc) = make_session_file("p23-2-same-fp-corr");
    let db_sfc = Database::memory()?;
    let sid_sfc = "sid-p23-2-same-fp-corr";
    let probe_sfc = GrokUsageEvent {
        created_at: ts_epoch,
        raw_timestamp: format!("{ts_epoch}.250000000"),
        prompt_id: "p~plain".to_string(),
        cost_is_partial: false,
        per_model: vec![(shaped_fb_model.clone(), GrokCounters::default())],
    };
    let fp_sfc = grok_event_fallback_fingerprint(sid_sfc, &probe_sfc);
    let stored_sfc = format!("grok_session:{sid_sfc}:p~p~plain:{shaped_fb_model}");
    let expected_sem_sfc = format!("grok_session_semantic:{fp_sfc}:{shaped_fb_model}");
    {
        let conn = lock_conn!(db_sfc.conn);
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
            rusqlite::params![&stored_sfc, &shaped_fb_model, ts_epoch, sid_sfc],
        )?;
        conn.execute(
            "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES ('grok_session', ?1, ?2, 1),
                    (?3, ?4, 'v2', 1)",
            rusqlite::params![
                &stored_sfc,
                &expected_sem_sfc,
                GROK_STABLE_KEY_V2_MARKER_SOURCE,
                sid_sfc
            ],
        )?;
    }
    fs::write(
        &f_sfc,
        format!("{match_ts_plain_200}\n{match_ts_plain_220}\n"),
    )
    .unwrap();
    let r_sfc = sync_grokbuild_usage_from_roots(&db_sfc, std::slice::from_ref(&s_sfc))?;
    assert_eq!(
        (r_sfc.imported, r_sfc.skipped, r_sfc.errors.len()),
        (1, 1, 0),
        "Pass-23 P1 #2 (same-fp-corr): 同指纹双观察首次折叠修正应单次写库且零误报"
    );
    let sum_sfc =
        db_sfc.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
    assert_eq!(
        (sum_sfc.total_requests, sum_sfc.total_output_tokens),
        (1, 220)
    );
    let sem_sfc: String = lock_conn!(db_sfc.conn).query_row(
        "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
        [&stored_sfc],
        |r| r.get(0),
    )?;
    assert_eq!(sem_sfc, expected_sem_sfc);
    force_rescan(&db_sfc, &f_sfc)?;
    let r_sfc2 =
        sync_grokbuild_usage_from_roots(&db_sfc, std::slice::from_ref(&s_sfc))?;
    assert_eq!(
        (r_sfc2.imported, r_sfc2.skipped, r_sfc2.errors.len()),
        (0, 2, 0),
        "Pass-25 P2 #5 (same-fp-corr replay): 同指纹双观察重放必须零重复写库"
    );

    // Pass-24 P1 #5：S2 在 `[S1(T0, 200), S2(T1, 10)]` 合法独立建档后，
    // 若后续无 S1 的快照出现 `[S2(T1, 15), S2(T0, 200)]`（正逆双序），必须比对 S2 自身 T1 所有者指纹：
    // - 放行 T1 的 `10 -> 15` 修正（总计 `2 / 215`），拦截踩在 S1 指纹 T0 上的异解重放并产出告警；
    // - S2 的 `semantic_id` 必须保持 `fp_T1`（绝不可被改写为 `fp_T0` 或膨胀至 `2 / 400`）；
    // - 纯 T1 双观察 `[S2(T1, 10), S2(T1, 15)]` 修正正控正常更新为 `2 / 215` 且 0 告警！
    let t1_iso = "2026-06-01T12:00:05.000Z";
    let t1_epoch = chrono::DateTime::parse_from_rfc3339(t1_iso)
        .unwrap()
        .timestamp();
    let s2_t1_10 = grok_turn_line(
        t1_iso,
        Some("p~p~plain"),
        single_model_usage(&shaped_fb_model, 100, 10),
    );
    let s2_t1_15 = grok_turn_line(
        t1_iso,
        Some("p~p~plain"),
        single_model_usage(&shaped_fb_model, 100, 15),
    );
    let s2_t0_200 = grok_turn_line(
        ts_iso,
        Some("p~p~plain"),
        single_model_usage(&shaped_fb_model, 100, 200),
    );
    for (s2_tag, s2_snapshot, expect_warn) in [
        ("t1-then-t0", format!("{s2_t1_15}\n{s2_t0_200}\n"), true),
        ("t0-then-t1", format!("{s2_t0_200}\n{s2_t1_15}\n"), true),
        ("t1-only-corr", format!("{s2_t1_10}\n{s2_t1_15}\n"), false),
    ] {
        let (s_s2g, f_s2g) = make_session_file(&format!("p24-5-{s2_tag}"));
        let db_s2g = Database::memory()?;
        let sid_s2g = format!("sid-p24-5-{s2_tag}");
        let probe_t0 = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: "p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_fb_model.clone(), GrokCounters::default())],
        };
        let probe_t1 = GrokUsageEvent {
            created_at: t1_epoch,
            raw_timestamp: format!("{t1_epoch}.000000000"),
            prompt_id: "p~p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_fb_model.clone(), GrokCounters::default())],
        };
        let fp_t0 = grok_event_fallback_fingerprint(&sid_s2g, &probe_t0);
        let fp_t1 = grok_event_fallback_fingerprint(&sid_s2g, &probe_t1);
        let stored_s1 = format!("grok_session:{sid_s2g}:p~p~plain:{shaped_fb_model}");
        let stored_s2 = format!("grok_session:{sid_s2g}:p~p~p~plain:{shaped_fb_model}");
        let expected_s2_sem =
            format!("grok_session_semantic:{fp_t1}:{shaped_fb_model}");
        {
            let conn = lock_conn!(db_s2g.conn);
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
                rusqlite::params![&stored_s1, &shaped_fb_model, ts_epoch, &sid_s2g],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &stored_s1,
                    format!("grok_session_semantic:{fp_t0}:{shaped_fb_model}"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    &sid_s2g
                ],
            )?;
        }

        // 第一步：扫描 `[S1(T0, 200), S2(T1, 10)]` 合法建立真实独立的 S2 行 -> 2 / 210
        fs::write(&f_s2g, format!("{match_ts_plain_200}\n{s2_t1_10}\n")).unwrap();
        let r_establish =
            sync_grokbuild_usage_from_roots(&db_s2g, std::slice::from_ref(&s_s2g))?;
        assert_eq!(
            r_establish.errors.len(),
            0,
            "Pass-24 P1 #5 ({s2_tag}): S1 无歧义在场时独立 S2(T1) 建档不得报错"
        );
        let sum_est =
            db_s2g.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_est.total_requests, sum_est.total_output_tokens),
            (2, 210)
        );

        // 第二步：强制扫描目标 S2 快照（不含 S1）
        force_rescan(&db_s2g, &f_s2g)?;
        fs::write(&f_s2g, &s2_snapshot).unwrap();
        let r_s2_1 =
            sync_grokbuild_usage_from_roots(&db_s2g, std::slice::from_ref(&s_s2g))?;
        if expect_warn {
            assert!(
                r_s2_1.imported == 1
                    && r_s2_1.suspected_duplicates >= 1
                    && !r_s2_1.errors.is_empty(),
                "Pass-24 P1 #5 ({s2_tag}): T0 异解重放必须被 S2 所有者校验拦截告警，同时 T1 15 获准更新"
            );
        } else {
            assert_eq!(
                (r_s2_1.imported, r_s2_1.errors.len()),
                (1, 0),
                "Pass-24 P1 #5 ({s2_tag}): 纯 T1 同指纹修正不得误报"
            );
        }
        let sum_s2_1 =
            db_s2g.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_s2_1.total_requests, sum_s2_1.total_output_tokens),
            (2, 215),
            "Pass-24 P1 #5 ({s2_tag}): 汇总必须精确为 2 / 215（绝不可被 T0 200 覆写为 2 / 400）"
        );
        let s2_sem_1: String = lock_conn!(db_s2g.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&stored_s2],
            |r| r.get(0),
        )?;
        assert_eq!(s2_sem_1, expected_s2_sem);

        // 第三步：再次重扫同一快照，确证语义指纹与汇总均不被反复篡改
        force_rescan(&db_s2g, &f_s2g)?;
        let r_s2_2 =
            sync_grokbuild_usage_from_roots(&db_s2g, std::slice::from_ref(&s_s2g))?;
        if expect_warn {
            assert!(
                r_s2_2.imported == 0
                    && r_s2_2.skipped == 2
                    && r_s2_2.suspected_duplicates >= 1
                    && !r_s2_2.errors.is_empty()
            );
        } else {
            assert_eq!(
                (r_s2_2.imported, r_s2_2.skipped, r_s2_2.errors.len()),
                (0, 2, 0),
                "Pass-25 P2 #5 ({s2_tag}): 折叠最终测量后二次重扫必须零写库幂等跳过"
            );
        }
        let sum_s2_2 =
            db_s2g.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_s2_2.total_requests, sum_s2_2.total_output_tokens),
            (2, 215)
        );
        let s2_sem_2: String = lock_conn!(db_s2g.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&stored_s2],
            |r| r.get(0),
        )?;
        assert_eq!(s2_sem_2, expected_s2_sem);
        if !expect_warn {
            force_rescan(&db_s2g, &f_s2g)?;
            fs::write(&f_s2g, format!("{s2_t1_15}\n")).unwrap();
            let r_s2_final =
                sync_grokbuild_usage_from_roots(&db_s2g, std::slice::from_ref(&s_s2g))?;
            assert_eq!(
                (
                    r_s2_final.imported,
                    r_s2_final.skipped,
                    r_s2_final.errors.len()
                ),
                (0, 1, 0)
            );
        }
    }

    // Pass-25 P1 #3：首次建档 S2 的快照若同时包含跨轮次竞争指纹 `[S1(T0, 200), S2(T1, 10), S2(T2, 200)]`
    // （覆盖正逆双序与原样重扫），严禁将第二个竞争观察折叠进首个候选！必须双双拦截并保留 `1 / 200` + 告警；
    // 而同指纹建档修正 `[S1(T0, 200), S2(T1, 10), S2(T1, 15)]` 正常建档为 `2 / 215` 且重扫 `(0, 3, 0)`！
    let t2_iso = "2026-06-01T12:00:10.000Z";
    let s2_t2_200 = grok_turn_line(
        t2_iso,
        Some("p~p~plain"),
        single_model_usage(&shaped_fb_model, 100, 200),
    );
    for (comp_tag, comp_body, expect_comp_ok) in [
        (
            "t1-then-t2",
            format!("{match_ts_plain_200}\n{s2_t1_10}\n{s2_t2_200}\n"),
            false,
        ),
        (
            "t2-then-t1",
            format!("{match_ts_plain_200}\n{s2_t2_200}\n{s2_t1_10}\n"),
            false,
        ),
        (
            "t1-same-fp-establish",
            format!("{match_ts_plain_200}\n{s2_t1_10}\n{s2_t1_15}\n"),
            true,
        ),
    ] {
        let (s_cp, f_cp) = make_session_file(&format!("p25-3-{comp_tag}"));
        let db_cp = Database::memory()?;
        let sid_cp = format!("sid-p25-3-{comp_tag}");
        let probe_cp0 = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: "p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_fb_model.clone(), GrokCounters::default())],
        };
        let fp_cp0 = grok_event_fallback_fingerprint(&sid_cp, &probe_cp0);
        let stored_cp_s1 = format!("grok_session:{sid_cp}:p~p~plain:{shaped_fb_model}");
        let stored_cp_s2 =
            format!("grok_session:{sid_cp}:p~p~p~plain:{shaped_fb_model}");
        {
            let conn = lock_conn!(db_cp.conn);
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
                rusqlite::params![&stored_cp_s1, &shaped_fb_model, ts_epoch, &sid_cp],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        (?3, ?4, 'v2', 1)",
                rusqlite::params![
                    &stored_cp_s1,
                    format!("grok_session_semantic:{fp_cp0}:{shaped_fb_model}"),
                    GROK_STABLE_KEY_V2_MARKER_SOURCE,
                    &sid_cp
                ],
            )?;
        }
        fs::write(&f_cp, &comp_body).unwrap();
        let r_cp1 =
            sync_grokbuild_usage_from_roots(&db_cp, std::slice::from_ref(&s_cp))?;
        let sum_cp1 =
            db_cp.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        if !expect_comp_ok {
            assert!(
                r_cp1.suspected_duplicates >= 1 && !r_cp1.errors.is_empty(),
                "Pass-25 P1 #3 ({comp_tag}): 竞争指纹首次建档 S2 必须拦截告警"
            );
            assert_eq!(
                (sum_cp1.total_requests, sum_cp1.total_output_tokens),
                (1, 200),
                "Pass-25 P1 #3 ({comp_tag}): 竞争 S2 不得入库膨胀"
            );
            let s2_cnt: i64 = lock_conn!(db_cp.conn).query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = ?1",
                [&stored_cp_s2],
                |r| r.get(0),
            )?;
            assert_eq!(s2_cnt, 0);

            force_rescan(&db_cp, &f_cp)?;
            let r_cp2 =
                sync_grokbuild_usage_from_roots(&db_cp, std::slice::from_ref(&s_cp))?;
            assert!(
                r_cp2.imported == 0
                    && r_cp2.skipped == 3
                    && r_cp2.suspected_duplicates >= 1
                    && !r_cp2.errors.is_empty()
            );
            let sum_cp2 =
                db_cp.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
            assert_eq!(
                (sum_cp2.total_requests, sum_cp2.total_output_tokens),
                (1, 200)
            );
        } else {
            assert_eq!(r_cp1.errors.len(), 0);
            assert_eq!(
                (sum_cp1.total_requests, sum_cp1.total_output_tokens),
                (2, 215)
            );
            force_rescan(&db_cp, &f_cp)?;
            let r_cp2 =
                sync_grokbuild_usage_from_roots(&db_cp, std::slice::from_ref(&s_cp))?;
            assert_eq!(
                (r_cp2.imported, r_cp2.skipped, r_cp2.errors.len()),
                (0, 3, 0)
            );
        }
    }

    // Pass-25 P1 #4：当 `S1(T0, 200)` 与 `S2(T1, 10)` 在 `v2 -> v3` 迁移前**均已存在**（覆盖 live 与 pruned）时，
    // 迁移不得丢弃 `S1` 的双解守卫！
    // - 双方各自匹配指纹 `[S1(T0, 220), S2(T1, 15)]` 合法对账（live 更新为 `2 / 235`，pruned 跳过保持 `2 / 210`）且 0 告警；
    // - 错轮重放 `[S1(T1, 10)]` 必须被 `S1` 守卫拦截告警，严禁将 `S1` 覆写为 10 或篡改其 `fp_T0` 语义指纹；
    // - 错轮重放 `[S2(T0, 200)]` 亦必须被 `S2` 守卫拦截告警，严禁将 `S2` 覆写为 200 或篡改其 `fp_T1` 语义指纹！
    for prune_preexisting in [false, true] {
        let tag_pe = format!("p25-4-preexisting-pair-prune-{prune_preexisting}");
        let (s_pe, f_pe) = make_session_file(&tag_pe);
        let db_pe = Database::memory()?;
        let sid_pe = format!("sid-{tag_pe}");
        let probe_pe0 = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: "p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_fb_model.clone(), GrokCounters::default())],
        };
        let probe_pe1 = GrokUsageEvent {
            created_at: t1_epoch,
            raw_timestamp: format!("{t1_epoch}.000000000"),
            prompt_id: "p~p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_fb_model.clone(), GrokCounters::default())],
        };
        let fp_pe0 = grok_event_fallback_fingerprint(&sid_pe, &probe_pe0);
        let fp_pe1 = grok_event_fallback_fingerprint(&sid_pe, &probe_pe1);
        let pe_s1 = format!("grok_session:{sid_pe}:p~p~plain:{shaped_fb_model}");
        let pe_s2 = format!("grok_session:{sid_pe}:p~p~p~plain:{shaped_fb_model}");
        {
            let conn = lock_conn!(db_pe.conn);
            for (k, out_v, ca_v) in
                [(&pe_s1, 200i64, ts_epoch), (&pe_s2, 10i64, t1_epoch)]
            {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                    ) VALUES (
                        ?1, '_grok_session', 'grokbuild', ?2, ?2,
                        100, ?3, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?4, 'grok_session', ?5
                    )",
                    rusqlite::params![k, &shaped_fb_model, out_v, ca_v, &sid_pe],
                )?;
            }
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1),
                        ('grok_session', ?3, ?4, 1)",
                rusqlite::params![
                    &pe_s1,
                    format!("grok_session_semantic:{fp_pe0}:{shaped_fb_model}"),
                    &pe_s2,
                    format!("grok_session_semantic:{fp_pe1}:{shaped_fb_model}")
                ],
            )?;
        }
        if prune_preexisting {
            assert_eq!(db_pe.rollup_and_prune(30)?, 2);
        }
        let exp_s1_sem: String = lock_conn!(db_pe.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&pe_s1],
            |r| r.get(0),
        )?;
        let exp_s2_sem: String = lock_conn!(db_pe.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&pe_s2],
            |r| r.get(0),
        )?;
        lock_conn!(db_pe.conn).execute(
            "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES (?1, ?2, 'v2', 1)",
            rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, &sid_pe],
        )?;

        // 1) 触发 v2 -> v3 迁移并对账双方合法修正 `[S1(T0, 220), S2(T1, 15)]`
        fs::write(&f_pe, format!("{match_ts_plain_220}\n{s2_t1_15}\n")).unwrap();
        let r_pe_ok =
            sync_grokbuild_usage_from_roots(&db_pe, std::slice::from_ref(&s_pe))?;
        assert_eq!(
            r_pe_ok.errors.len(),
            0,
            "Pass-25 P1 #4 ({tag_pe}): 既有双所有者合法修正不得误报冲突"
        );
        let exp_out_after_ok = if prune_preexisting { 210 } else { 235 };
        let sum_pe_ok =
            db_pe.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_pe_ok.total_requests, sum_pe_ok.total_output_tokens),
            (2, exp_out_after_ok)
        );

        // 2) 仅扫描错轮 `[S1(T1, 10)]` -> 必须被 S1 守卫拦截告警，保持 `2 / exp_out_after_ok` 与原 S1 语义指纹！
        force_rescan(&db_pe, &f_pe)?;
        fs::write(&f_pe, format!("{other_ts_plain}\n")).unwrap();
        let r_pe_bad_s1 =
            sync_grokbuild_usage_from_roots(&db_pe, std::slice::from_ref(&s_pe))?;
        assert!(
            r_pe_bad_s1.imported == 0
                && r_pe_bad_s1.suspected_duplicates >= 1
                && !r_pe_bad_s1.errors.is_empty(),
            "Pass-25 P1 #4 ({tag_pe}): 既有对偶下 S1 仍必须受守卫保护拦截错轮 T1 覆写"
        );
        let sum_pe_bad1 =
            db_pe.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_pe_bad1.total_requests, sum_pe_bad1.total_output_tokens),
            (2, exp_out_after_ok)
        );
        let cur_s1_sem: String = lock_conn!(db_pe.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&pe_s1],
            |r| r.get(0),
        )?;
        assert_eq!(cur_s1_sem, exp_s1_sem);

        // 3) 仅扫描错轮 `[S2(T0, 200)]` -> 必须被 S2 守卫拦截告警，保持 `2 / exp_out_after_ok` 与原 S2 语义指纹！
        force_rescan(&db_pe, &f_pe)?;
        fs::write(&f_pe, format!("{s2_t0_200}\n")).unwrap();
        let r_pe_bad_s2 =
            sync_grokbuild_usage_from_roots(&db_pe, std::slice::from_ref(&s_pe))?;
        assert!(
            r_pe_bad_s2.imported == 0
                && r_pe_bad_s2.suspected_duplicates >= 1
                && !r_pe_bad_s2.errors.is_empty(),
            "Pass-25 P1 #4 ({tag_pe}): 既有对偶下 S2 同样必须拦截错轮 T0 覆写"
        );
        let sum_pe_bad2 =
            db_pe.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_pe_bad2.total_requests, sum_pe_bad2.total_output_tokens),
            (2, exp_out_after_ok)
        );
        let cur_s2_sem: String = lock_conn!(db_pe.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&pe_s2],
            |r| r.get(0),
        )?;
        assert_eq!(cur_s2_sem, exp_s2_sem);
    }

    // Pass-24 P2 #8：代理接管跳过（takeover skip）严禁覆写受保护既有所有者（覆盖 live 与 pruned 种子）
    // 的语义指纹或已剪枝计数器后缀 `\x1f100:200:0`！
    let t20_iso = "2026-06-01T12:20:00.000Z";
    let t20_epoch = chrono::DateTime::parse_from_rfc3339(t20_iso)
        .unwrap()
        .timestamp();
    let s1_t20_40 = grok_turn_line(
        t20_iso,
        Some("p~plain"),
        single_model_usage(&shaped_fb_model, 100, 40),
    );
    for prune_s1 in [false, true] {
        let tag_tk = format!("p24-8-takeover-prune-{prune_s1}");
        let (s_tk, f_tk) = make_session_file(&tag_tk);
        let db_tk = Database::memory()?;
        let sid_tk = format!("sid-{tag_tk}");
        let probe_tk = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: "p~plain".to_string(),
            cost_is_partial: false,
            per_model: vec![(shaped_fb_model.clone(), GrokCounters::default())],
        };
        let fp_tk = grok_event_fallback_fingerprint(&sid_tk, &probe_tk);
        let stored_tk = format!("grok_session:{sid_tk}:p~p~plain:{shaped_fb_model}");
        let base_sem_tk = format!("grok_session_semantic:{fp_tk}:{shaped_fb_model}");
        {
            let conn = lock_conn!(db_tk.conn);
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
                rusqlite::params![&stored_tk, &shaped_fb_model, ts_epoch, &sid_tk],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES ('grok_session', ?1, ?2, 1)",
                rusqlite::params![&stored_tk, &base_sem_tk],
            )?;
        }
        if prune_s1 {
            assert_eq!(db_tk.rollup_and_prune(30)?, 1);
        }
        let expected_sem_tk: String = lock_conn!(db_tk.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&stored_tk],
            |r| r.get(0),
        )?;
        if prune_s1 {
            assert!(
                expected_sem_tk
                    .ends_with(&format!("{}\x31\x30\x30:200:0", char::from(31u8))),
                "Pass-24 P2 #8: 剪枝后种子必须携带计数器尾部"
            );
        }
        {
            let conn = lock_conn!(db_tk.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source
                ) VALUES (
                    ?1, 'grok-proxy-prov', 'grokbuild', ?2, ?2,
                    50, 50, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?3, 'proxy'
                )",
                rusqlite::params![
                    format!("proxy-grok-{prune_s1}"),
                    &shaped_fb_model,
                    t20_epoch
                ],
            )?;
            conn.execute(
                "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, 'v2', 1)",
                rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, &sid_tk],
            )?;
        }

        fs::write(&f_tk, format!("{match_ts_plain_200}\n{s1_t20_40}\n")).unwrap();
        let r_tk1 =
            sync_grokbuild_usage_from_roots(&db_tk, std::slice::from_ref(&s_tk))?;
        assert_eq!(
            r_tk1.errors.len(),
            0,
            "Pass-24 P2 #8 ({tag_tk}): 接管时间窗内跳过不得报错"
        );
        let sem_tk_after1: String = lock_conn!(db_tk.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&stored_tk],
            |r| r.get(0),
        )?;
        assert_eq!(
            sem_tk_after1, expected_sem_tk,
            "Pass-24 P2 #8 ({tag_tk}): T0+20min 接管跳过观察严禁篡改受保护所有者的语义指纹或剪枝后缀"
        );
        let sum_tk1 =
            db_tk.get_usage_summary(None, None, Some("grokbuild"), None, None)?;
        assert_eq!(
            (sum_tk1.total_requests, sum_tk1.total_output_tokens),
            (2, 250)
        );

        force_rescan(&db_tk, &f_tk)?;
        let r_tk2 =
            sync_grokbuild_usage_from_roots(&db_tk, std::slice::from_ref(&s_tk))?;
        assert_eq!(
            (r_tk2.imported, r_tk2.skipped, r_tk2.errors.len()),
            (0, 2, 0)
        );
        let sem_tk_after2: String = lock_conn!(db_tk.conn).query_row(
            "SELECT semantic_id FROM session_usage_dedup WHERE data_source = 'grok_session' AND request_id = ?1",
            [&stored_tk],
            |r| r.get(0),
        )?;
        assert_eq!(sem_tk_after2, expected_sem_tk);
    }
}
