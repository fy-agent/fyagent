// 26) Pass-21 P2：已有 `v2` 标记且模型含冒号（`vendor:M`）的未决争议稳定身份（覆盖 `a-disputed`、`p~a%3Adisputed`、
//     `fallback`、`idx0`）在升级 v3 时必须保留 `prompt / model` 边界而非隔离进 `grok_session_ambiguous:`！
//     替代者不得冒名清除告警，真正所有者回归对账必须恢复 `complete`，且下一次重扫保持干净！
{
    for (disp_tag, v2_stored_seg, raw_disp_pid) in [
        ("plain", "a-disputed", "a-disputed"),
        ("v2-encoded", "p~a%3Adisputed", "a:disputed"),
        ("reserved-fallback", "fallback", "fallback"),
        ("reserved-idx", "idx0", "idx0"),
    ] {
        let tag26 = format!("p21-2-{disp_tag}");
        let (s26, f26) = make_session_file(&tag26);
        let db26 = Database::memory()?;
        let sid26 = format!("sid-{tag26}");
        let idless_10 =
            grok_turn_line(ts_iso, None, single_model_usage("vendor:M", 100, 10));
        let idless_200 =
            grok_turn_line(ts_iso, None, single_model_usage("vendor:M", 100, 200));
        let subst_c_200 = grok_turn_line(
            ts_iso,
            Some("c-other"),
            single_model_usage("vendor:M", 100, 200),
        );
        let owner_a_201 = grok_turn_line(
            ts_iso,
            Some(raw_disp_pid),
            single_model_usage("vendor:M", 100, 201),
        );

        fs::write(&f26, format!("{idless_10}\n{idless_200}\n")).unwrap();
        assert_eq!(
            sync_grokbuild_usage_from_roots(&db26, std::slice::from_ref(&s26))?.imported,
            2
        );

        // 模拟升级前处于 `v2` 协议时对 `raw_disp_pid`（存储段 `v2_stored_seg`）产生争议并跳过入库的状态
        let probe26 = GrokUsageEvent {
            created_at: ts_epoch,
            raw_timestamp: format!("{ts_epoch}.250000000"),
            prompt_id: String::new(),
            cost_is_partial: false,
            per_model: vec![("vendor:M".into(), GrokCounters::default())],
        };
        let fp26 = grok_event_fallback_fingerprint(&sid26, &probe26);
        let meta26 = format!("{sid26}\n{}", f26.to_string_lossy());
        {
            let conn = lock_conn!(db26.conn);
            conn.execute(
                "INSERT OR REPLACE INTO session_usage_dedup
                     (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, 'v2', 1)",
                rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, &sid26],
            )?;
            record_group_ambiguity_on_conn(
                &conn,
                GROK_AMBIGUITY_SOURCE,
                &fp26,
                &meta26,
                crate::services::session_usage::GroupAmbiguitySpec {
                    required_total: 2,
                    required_real: 2,
                    required_stable: 1,
                },
            )?;
            conn.execute(
                "INSERT OR REPLACE INTO session_usage_dedup
                     (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, ?3, 1)",
                rusqlite::params![
                    GROK_AMBIGUITY_SOURCE,
                    format!(
                        "stable_id:{fp26}\ngrok_session:{sid26}:{v2_stored_seg}:vendor:M"
                    ),
                    &meta26
                ],
            )?;
        }

        // 1) 升级至 v3 后先扫描替代者 `[ID-less 10, c-other:vendor:M 200]` -> 严禁冒名清除争议告警！
        force_rescan(&db26, &f26)?;
        fs::write(&f26, format!("{idless_10}\n{subst_c_200}\n")).unwrap();
        let r26_subst = sync_grokbuild_usage_from_roots(&db26, std::slice::from_ref(&s26))?;
        assert!(
            r26_subst.suspected_duplicates >= 1 && !r26_subst.errors.is_empty(),
            "Pass-21 P2 ({tag26}): 替代身份 c-other 不得清除未决争议身份 {raw_disp_pid}"
        );
        crate::services::session_usage::record_source_sync(
            &db26,
            "grokbuild",
            &Ok(r26_subst),
        )?;
        let st26_subst: String = lock_conn!(db26.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st26_subst, "scan_failed");

        // 2) 真正争议身份回归对账 `[ID-less 10, c-other 200, <disputed> 201]` -> 正式核销告警并恢复 complete！
        force_rescan(&db26, &f26)?;
        fs::write(&f26, format!("{idless_10}\n{subst_c_200}\n{owner_a_201}\n")).unwrap();
        let r26_ok = sync_grokbuild_usage_from_roots(&db26, std::slice::from_ref(&s26))?;
        assert_eq!(
            (r26_ok.suspected_duplicates, r26_ok.errors.len()),
            (0, 0),
            "Pass-21 P2 ({tag26}): 真正所有者回归对账后必须恢复无告警"
        );
        crate::services::session_usage::record_source_sync(
            &db26,
            "grokbuild",
            &Ok(r26_ok),
        )?;
        let st26_ok: String = lock_conn!(db26.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st26_ok, "complete");

        // 3) 下一次重扫继续保持 0 告警与 complete！
        force_rescan(&db26, &f26)?;
        let r26_next = sync_grokbuild_usage_from_roots(&db26, std::slice::from_ref(&s26))?;
        assert_eq!(
            (
                r26_next.imported,
                r26_next.skipped,
                r26_next.suspected_duplicates,
                r26_next.errors.len()
            ),
            (0, 3, 0, 0),
            "Pass-21 P2 ({tag26}): 对账核销后的后续扫描必须保持无告警"
        );
        crate::services::session_usage::record_source_sync(
            &db26,
            "grokbuild",
            &Ok(r26_next),
        )?;
        let st26_next: String = lock_conn!(db26.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'grokbuild'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st26_next, "complete");
    }
}
