#![cfg(test)]
use super::*;

#[test]
fn upgrade_with_prior_rollup_and_cursor_skips_pruned_opencode_and_imports_new(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempfile::tempdir().expect("tempdir");
    let oc_path = temp.path().join("opencode.db");
    let old_ts = (chrono::Utc::now() - chrono::Duration::days(40)).timestamp();
    let old_ms = old_ts * 1000;
    let new_ms = (chrono::Utc::now().timestamp() - 60) * 1000;

    {
        let oc_conn = rusqlite::Connection::open(&oc_path).expect("create opencode db");
        oc_conn
            .execute_batch(
                "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_updated INTEGER);
                     CREATE TABLE session_message (
                         id TEXT PRIMARY KEY,
                         session_id TEXT,
                         type TEXT,
                         time_created INTEGER,
                         time_updated INTEGER,
                         data TEXT
                     );",
            )
            .unwrap();
        let old_msg = serde_json::json!({
            "tokens": { "input": 1000, "output": 200 },
            "model": { "id": "claude-sonnet-4-5" },
            "time": { "created": old_ms, "completed": old_ms + 1000 }
        })
        .to_string();
        let late_completed_msg = serde_json::json!({
            "tokens": { "input": 300, "output": 40 },
            "model": { "id": "claude-sonnet-4-5" },
            "time": { "created": old_ms, "completed": old_ms + 5000 }
        })
        .to_string();
        let new_msg = serde_json::json!({
            "tokens": { "input": 500, "output": 100 },
            "model": { "id": "claude-sonnet-4-5" },
            "time": { "created": new_ms, "completed": new_ms + 1000 }
        })
        .to_string();
        oc_conn
            .execute(
                "INSERT INTO session_v2 VALUES ('oc-upg-s', ?1)",
                [new_ms + 1000],
            )
            .unwrap();
        oc_conn
            .execute(
                "INSERT INTO session_message VALUES
                        ('oc-upg-old', 'oc-upg-s', 'assistant', ?1, ?2, ?3),
                        ('oc-upg-late', 'oc-upg-s', 'assistant', ?4, ?5, ?6),
                        ('oc-upg-new', 'oc-upg-s', 'assistant', ?7, ?8, ?9)",
                rusqlite::params![
                    old_ms,
                    old_ms + 1000,
                    old_msg,
                    old_ms,
                    old_ms + 5000,
                    late_completed_msg,
                    new_ms,
                    new_ms + 1000,
                    new_msg
                ],
            )
            .unwrap();
    }

    // 构造升级前状态：只有历史日归档 + 旧版会话游标，无明细、无 session_usage_dedup
    {
        let conn = lock_conn!(db.conn);
        let old_date: String =
            conn.query_row("SELECT date(?1, 'unixepoch', 'localtime')", [old_ts], |r| {
                r.get(0)
            })?;
        conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_model, pricing_model,
                    request_count, metered_request_count, success_count,
                    input_tokens, output_tokens, input_reported, output_reported,
                    priced_count, denominator_reported, fresh_input_reported,
                    total_reported, input_token_semantics, total_cost_usd
                 ) VALUES (?1, 'opencode', '_opencode_session', 'claude-sonnet-4-5', 'claude-sonnet-4-5', 'claude-sonnet-4-5',
                           1, 1, 1, 1000, 200, 1, 1, 1, 1, 1, 1, 2, '0.006')",
                [&old_date],
            )?;
        let sync_key = format!("{}:oc-upg-s", oc_path.to_string_lossy());
        conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, ?2, 0, ?3)",
                rusqlite::params![sync_key, old_ms + 1000, old_ts + 3600],
            )?;
    }

    let r = sync_opencode_usage_from(&db, &oc_path)?;
    assert_eq!(
        r.imported, 2,
        "晚于旧水位完成的历史消息与新追加消息都应被导入"
    );
    assert_eq!(r.skipped, 1, "旧归档消息不得双算");
    assert_eq!(r.suspected_duplicates, 1);
    assert!(!r.errors.is_empty());

    // Pass 5 P1 #1：不触碰 opencode.db 直接执行第二次无变更快速路径扫描，
    // 仍须持续暴露未核验历史，来源状态不得标为 complete！
    let r_unchanged = sync_opencode_usage_from(&db, &oc_path)?;
    assert!(
        !r_unchanged.errors.is_empty() && r_unchanged.suspected_duplicates > 0,
        "OpenCode 未变更快速路径必须继续暴露未核验升级前历史"
    );
    crate::services::session_usage::record_source_sync(&db, "opencode", &Ok(r_unchanged))?;
    let oc_status: String = lock_conn!(db.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'opencode'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        oc_status, "scan_failed",
        "OpenCode 存在未核验升级前历史时，二次无变更扫描后来源状态不得翻转为 complete"
    );

    let old_ledger_count: i64 = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*) FROM session_usage_dedup
             WHERE request_id = 'opencode_session:oc-upg-s:oc-upg-old'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        old_ledger_count, 0,
        "通过升级前冻结边界跳过的旧消息不得写入永久正向账本键"
    );

    // 混合遗留 + 账本剪枝（Finding #2）：先剪枝 40 天前的 oc-upg-late 进 session_usage_dedup，
    // 再推进会话更新时间重扫并执行第二次 prune -> 冻结的毫秒水位仍持续保护 oc-upg-old，绝不双算！
    assert_eq!(db.rollup_and_prune(30)?, 1);
    {
        let oc_conn = rusqlite::Connection::open(&oc_path).expect("reopen opencode db");
        oc_conn
            .execute(
                "UPDATE session_v2 SET time_updated = ?1 WHERE id = 'oc-upg-s'",
                [new_ms + 20_000],
            )
            .unwrap();
    }
    lock_conn!(db.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [oc_path.to_string_lossy().to_string()],
    )?;
    let r2 = sync_opencode_usage_from(&db, &oc_path)?;
    assert_eq!(r2.imported, 0, "新消息剪枝后重扫仍不得重放旧归档消息");
    assert!(
        !r2.errors.is_empty() && r2.suspected_duplicates > 0,
        "会话变更重扫后仍须持续保留未核验升级前历史告警"
    );
    assert_eq!(db.rollup_and_prune(30)?, 0);

    let s = db.get_usage_summary(None, None, Some("opencode"), None, None)?;
    assert_eq!(
        (
            s.total_requests,
            s.total_input_tokens,
            s.total_output_tokens
        ),
        (3, 1800, 340)
    );

    // Pass 7 Finding #12：从未核验会话所在 opencode.db 中删除该会话并插入一个全新的已完成会话，
    // 触发变更扫描路径 -> 新会话正常导入，但已移除的未核验会话仍须持续暴露告警，来源状态不得洗白为 complete！
    {
        let oc_conn = rusqlite::Connection::open(&oc_path).expect("reopen opencode db");
        oc_conn
            .execute(
                "DELETE FROM session_message WHERE session_id = 'oc-upg-s'",
                [],
            )
            .unwrap();
        oc_conn
            .execute("DELETE FROM session_v2 WHERE id = 'oc-upg-s'", [])
            .unwrap();
        let other_msg = serde_json::json!({
            "tokens": { "input": 120, "output": 30 },
            "model": { "id": "claude-sonnet-4-5" },
            "time": { "created": new_ms + 30_000, "completed": new_ms + 31_000 }
        })
        .to_string();
        oc_conn
            .execute(
                "INSERT INTO session_v2 VALUES ('oc-other-s', ?1)",
                [new_ms + 31_000],
            )
            .unwrap();
        oc_conn
                .execute(
                    "INSERT INTO session_message VALUES ('oc-other-m', 'oc-other-s', 'assistant', ?1, ?2, ?3)",
                    rusqlite::params![new_ms + 30_000, new_ms + 31_000, other_msg],
                )
                .unwrap();
    }
    lock_conn!(db.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [oc_path.to_string_lossy().to_string()],
    )?;
    let r_deleted_sess = sync_opencode_usage_from(&db, &oc_path)?;
    assert_eq!(r_deleted_sess.imported, 1, "新会话消息应正常导入");
    assert!(
        !r_deleted_sess.errors.is_empty() && r_deleted_sess.suspected_duplicates > 0,
        "已从源库移除的未核验会话在变更扫描中仍须持续暴露告警"
    );
    crate::services::session_usage::record_source_sync(&db, "opencode", &Ok(r_deleted_sess))?;
    let oc_status_after_delete: String = lock_conn!(db.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'opencode'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        oc_status_after_delete, "scan_failed",
        "移除未核验会话并触发变更扫描后，来源状态不得翻转为 complete"
    );
    Ok(())
}

#[test]
fn opencode_deferred_incomplete_message_still_persists_unresolved_legacy_watermark(
) -> Result<(), AppError> {
    // Pass 7 Finding #3：升级前会话包含未核验旧消息 + 进行中消息（time.completed = null）：
    // 首次扫描虽然暂缓推进 time_updated，但必须立即持久化负水位；
    // 随后删除旧消息并完成进行中消息再次扫描时，新完成消息被导入且未核验告警依然保留。
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().expect("tempdir");
    let oc_path = tmp.path().join("opencode-deferred-legacy.db");

    let now_secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let old_ts = now_secs - 40 * 86_400;
    let old_ms = old_ts * 1000;
    let new_ms = (now_secs - 60) * 1000;

    {
        let oc_conn = rusqlite::Connection::open(&oc_path).expect("open opencode db");
        oc_conn
            .execute_batch(
                "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_updated INTEGER);
                     CREATE TABLE session_message (
                         id TEXT PRIMARY KEY,
                         session_id TEXT,
                         type TEXT,
                         time_created INTEGER,
                         time_updated INTEGER,
                         data TEXT
                     );",
            )
            .unwrap();
        let old_msg = serde_json::json!({
            "tokens": { "input": 1000, "output": 200 },
            "model": { "id": "claude-sonnet-4-5" },
            "time": { "created": old_ms, "completed": old_ms + 1000 }
        })
        .to_string();
        let pending_msg = serde_json::json!({
            "tokens": { "input": 400, "output": 0 },
            "model": { "id": "claude-sonnet-4-5" },
            "time": { "created": new_ms, "completed": serde_json::Value::Null }
        })
        .to_string();
        oc_conn
            .execute(
                "INSERT INTO session_v2 VALUES ('oc-def-s', ?1)",
                [new_ms + 1000],
            )
            .unwrap();
        oc_conn
            .execute(
                "INSERT INTO session_message VALUES
                        ('oc-def-old', 'oc-def-s', 'assistant', ?1, ?2, ?3),
                        ('oc-def-pending', 'oc-def-s', 'assistant', ?4, ?5, ?6)",
                rusqlite::params![
                    old_ms,
                    old_ms + 1000,
                    old_msg,
                    new_ms,
                    new_ms + 1000,
                    pending_msg
                ],
            )
            .unwrap();
    }

    {
        let conn = lock_conn!(db.conn);
        let old_date: String =
            conn.query_row("SELECT date(?1, 'unixepoch', 'localtime')", [old_ts], |r| {
                r.get(0)
            })?;
        conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_model, pricing_model,
                    request_count, metered_request_count, success_count,
                    input_tokens, output_tokens, input_reported, output_reported,
                    priced_count, denominator_reported, fresh_input_reported,
                    total_reported, input_token_semantics, total_cost_usd
                 ) VALUES (?1, 'opencode', '_opencode_session', 'claude-sonnet-4-5', 'claude-sonnet-4-5', 'claude-sonnet-4-5',
                           1, 1, 1, 1000, 200, 1, 1, 1, 1, 1, 1, 2, '0.006')",
                [&old_date],
            )?;
        let sync_key = format!("{}:oc-def-s", oc_path.to_string_lossy());
        conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, ?2, 0, ?3)",
                rusqlite::params![sync_key, old_ms + 1000, old_ts + 3600],
            )?;
    }

    let r1 = sync_opencode_usage_from(&db, &oc_path)?;
    assert_eq!(r1.deferred_files, 1, "存在未完成消息时应暂缓推进游标");
    assert_eq!(r1.suspected_duplicates, 1);
    assert!(!r1.errors.is_empty());

    // 随后删除已归档旧消息，并将进行中消息标记完成
    {
        let oc_conn = rusqlite::Connection::open(&oc_path).expect("reopen opencode db");
        oc_conn
            .execute("DELETE FROM session_message WHERE id = 'oc-def-old'", [])
            .unwrap();
        let completed_msg = serde_json::json!({
            "tokens": { "input": 400, "output": 80 },
            "model": { "id": "claude-sonnet-4-5" },
            "time": { "created": new_ms, "completed": new_ms + 2000 }
        })
        .to_string();
        oc_conn
                .execute(
                    "UPDATE session_message SET time_updated = ?1, data = ?2 WHERE id = 'oc-def-pending'",
                    rusqlite::params![new_ms + 2000, completed_msg],
                )
                .unwrap();
        oc_conn
            .execute(
                "UPDATE session_v2 SET time_updated = ?1 WHERE id = 'oc-def-s'",
                [new_ms + 2000],
            )
            .unwrap();
    }

    let r2 = sync_opencode_usage_from(&db, &oc_path)?;
    assert_eq!(r2.imported, 1, "完成的消息应正常导入");
    assert_eq!(r2.deferred_files, 0);
    assert!(
        !r2.errors.is_empty() && r2.suspected_duplicates > 0,
        "暂缓期间已持久化的未核验负水位在旧消息删除后仍须持续暴露"
    );
    crate::services::session_usage::record_source_sync(&db, "opencode", &Ok(r2))?;
    let status: String = lock_conn!(db.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'opencode'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(status, "scan_failed");
    Ok(())
}

#[test]
fn opencode_evidence_only_enrichment_preserves_authoritative_unpriced_cost() -> Result<(), AppError>
{
    let db = Database::memory()?;
    let msg_initial = serde_json::json!({
        "role": "assistant",
        "modelID": "custom-unpriced-opencode-model-x",
        "cost": 0.25,
        "tokens": { "input": 100, "output": 10 },
        "time": { "created": 1_750_000_000_000i64, "completed": 1_750_000_002_000i64 }
    });
    let parsed1 = parse_message_data(&msg_initial).expect("valid initial message");
    assert!(insert_opencode_message(
        &db,
        "opencode_session:oc-p10-cost:m1",
        &parsed1,
        "oc-p10-cost",
    )?);

    // 同一消息重扫：模型与数值计数 100/10 完全未变，新增显式 `cache.read: 0` 标记但省略 `cost`
    let msg_enriched = serde_json::json!({
        "role": "assistant",
        "modelID": "custom-unpriced-opencode-model-x",
        "tokens": { "input": 100, "output": 10, "cache": { "read": 0 } },
        "time": { "created": 1_750_000_000_000i64, "completed": 1_750_000_002_000i64 }
    });
    let parsed2 = parse_message_data(&msg_enriched).expect("valid enriched message");
    let _ = insert_opencode_message(
        &db,
        "opencode_session:oc-p10-cost:m1",
        &parsed2,
        "oc-p10-cost",
    )?;

    let (stored_cost, complete, cr_rep): (String, bool, bool) = lock_conn!(db.conn).query_row(
        "SELECT total_cost_usd, cost_complete, cache_read_reported
             FROM proxy_request_logs WHERE request_id = 'opencode_session:oc-p10-cost:m1'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert!(cr_rep, "cache_read_reported 应补全为 true");
    assert_eq!(
        stored_cost, "0.25",
        "P2 #10: 不得因补充零值存在性标记冲掉既有权威价格 0.25"
    );
    assert!(
        complete,
        "P2 #10: 不得把既有 complete 价格降级为 incomplete"
    );
    Ok(())
}

#[test]
fn opencode_evidence_only_enrichment_preserves_authoritative_cost_when_priced_and_upgrades_incomplete(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    lock_conn!(db.conn).execute(
        "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES ('oc-p11-priced-model', 'OC P11 Priced', '3', '15', '0.3', '3.75')",
        [],
    )?;

    // 1) 初始具有权威上游自报价格 0.25（缺缓存标记，但上游已报 complete=true）；
    //    随后重扫省略 cost 并补全显式零值 cache.read/write（本地 3/15 价目表估值为 0.00045）-> 必须保留 0.25！
    let msg_upstream = serde_json::json!({
        "role": "assistant",
        "modelID": "oc-p11-priced-model",
        "cost": 0.25,
        "tokens": { "input": 100, "output": 10 },
        "time": { "created": 1_750_000_000_000i64, "completed": 1_750_000_002_000i64 }
    });
    let p_up_1 = parse_message_data(&msg_upstream).expect("valid upstream message");
    assert!(insert_opencode_message(
        &db,
        "opencode_session:oc-p11-cost:m-auth",
        &p_up_1,
        "oc-p11-cost",
    )?);

    let msg_enriched = serde_json::json!({
        "role": "assistant",
        "modelID": "oc-p11-priced-model",
        "tokens": { "input": 100, "output": 10, "cache": { "read": 0, "write": 0 } },
        "time": { "created": 1_750_000_000_000i64, "completed": 1_750_000_002_000i64 }
    });
    let p_up_2 = parse_message_data(&msg_enriched).expect("valid enriched message");
    let _ = insert_opencode_message(
        &db,
        "opencode_session:oc-p11-cost:m-auth",
        &p_up_2,
        "oc-p11-cost",
    )?;

    let (auth_cost, auth_complete, cr_rep, cw_rep): (String, bool, bool, bool) =
        lock_conn!(db.conn).query_row(
            "SELECT total_cost_usd, cost_complete, cache_read_reported, cache_creation_reported
                 FROM proxy_request_logs WHERE request_id = 'opencode_session:oc-p11-cost:m-auth'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
    assert!(cr_rep && cw_rep, "缓存上报标记应正常补全");
    assert_eq!(
        auth_cost.parse::<Decimal>().unwrap(),
        Decimal::new(25, 2),
        "Pass-11 P2 #7: 本地价目表存在时亦不得用 0.00045 覆盖既有权威上游价格 0.25"
    );
    assert!(auth_complete);

    // 2) 对照：既有未完成计价行（cost_complete = 0）在重扫补全显式零值缓存证据后必须正常升级为 complete！
    lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source,
                input_token_semantics, input_reported, output_reported, cache_read_reported, cache_creation_reported, cost_complete
            ) VALUES (
                'opencode_session:oc-p11-cost:m-inc', '_opencode_session', 'opencode',
                'oc-p11-priced-model', 'oc-p11-priced-model',
                100, 10, 0, 0,
                '0.0003', '0.00015', '0', '0', '0.00045',
                0, 200, 0, '1.0', 1750000010, 'opencode_session',
                'fresh', 1, 1, 0, 0, 0
            )",
            [],
        )?;
    let before_complete: bool = lock_conn!(db.conn).query_row(
        "SELECT cost_complete FROM proxy_request_logs
             WHERE request_id = 'opencode_session:oc-p11-cost:m-inc'",
        [],
        |r| r.get(0),
    )?;
    assert!(!before_complete);

    let _ = insert_opencode_message(
        &db,
        "opencode_session:oc-p11-cost:m-inc",
        &p_up_2,
        "oc-p11-cost",
    )?;
    let (inc_cost, inc_complete): (String, bool) = lock_conn!(db.conn).query_row(
        "SELECT total_cost_usd, cost_complete FROM proxy_request_logs
             WHERE request_id = 'opencode_session:oc-p11-cost:m-inc'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert!(
        inc_complete,
        "原本未完成计价的行在补全缓存证据后应升级为 complete"
    );
    assert_eq!(inc_cost.parse::<Decimal>().unwrap(), Decimal::new(45, 5));

    // 3) Pass-14 P2 #14：v28 历史 `cost_complete IS NULL` 且零分量明细的上游权威总额 0.25，
    //    在有本地价目表和无本地价目表两种情形下补全显式零值缓存后均须保留 0.25 与完整计价覆盖！
    for (req_id, model_name) in [
        (
            "opencode_session:oc-p11-cost:m-v28-tariff",
            "oc-p11-priced-model",
        ),
        (
            "opencode_session:oc-p11-cost:m-v28-notariff",
            "oc-p14-unpriced-model",
        ),
    ] {
        lock_conn!(db.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source,
                    input_token_semantics, input_reported, output_reported, cache_read_reported, cache_creation_reported, cost_complete
                ) VALUES (
                    ?1, '_opencode_session', 'opencode', ?2, ?2,
                    100, 10, 0, 0,
                    '0', '0', '0', '0', '0.25',
                    0, 200, 0, '1.0', 1750000020, 'opencode_session',
                    'fresh', 1, 1, 0, 0, NULL
                )",
                rusqlite::params![req_id, model_name],
            )?;
        let mut msg_v28 = parse_message_data(&serde_json::json!({
            "role": "assistant",
            "modelID": model_name,
            "tokens": { "input": 100, "output": 10, "cache": { "read": 0, "write": 0 } },
            "time": { "created": 1_750_000_020_000i64, "completed": 1_750_000_022_000i64 }
        }))
        .unwrap();
        msg_v28.cost = 0.0;
        let _ = insert_opencode_message(&db, req_id, &msg_v28, "oc-p11-cost")?;
        let (v28_cost, v28_complete): (String, bool) = lock_conn!(db.conn).query_row(
            "SELECT total_cost_usd, cost_complete FROM proxy_request_logs WHERE request_id = ?1",
            [req_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(v28_cost.parse::<Decimal>().unwrap(), Decimal::new(25, 2));
        assert!(
            v28_complete,
            "Pass-14 P2 #14: v28 NULL 上游权威总额 {req_id} 不得被本地价目表覆盖或剥夺完整度"
        );
    }

    // 4) Pass-16 P2 #7：较小回退快照（100/5 + cache 显式 0 + cost=0.10）绝不得覆盖较大保留测量（100/10）的 0.25 权威总价；
    //    且即使既有行仅持有本地估价（或旧错价）且所有 cache 标记已置 1，重放原始完整快照（100/10 + cost=0.25）亦必须恢复为 0.25！
    let p16_id = "opencode_session:oc-p11-cost:m-p16-regress";
    let msg_full = parse_message_data(&serde_json::json!({
        "role": "assistant",
        "modelID": "oc-p11-model",
        "cost": 0.25,
        "tokens": { "input": 100, "output": 10 },
        "time": { "created": 1_750_000_030_000i64, "completed": 1_750_000_032_000i64 }
    }))
    .unwrap();
    let msg_regressed_cheaper = parse_message_data(&serde_json::json!({
        "role": "assistant",
        "modelID": "oc-p11-model",
        "cost": 0.10,
        "tokens": { "input": 100, "output": 5, "cache": { "read": 0, "write": 0 } },
        "time": { "created": 1_750_000_030_000i64, "completed": 1_750_000_032_000i64 }
    }))
    .unwrap();
    assert!(insert_opencode_message(
        &db,
        p16_id,
        &msg_full,
        "oc-p11-cost"
    )?);
    let _ = insert_opencode_message(&db, p16_id, &msg_regressed_cheaper, "oc-p11-cost")?;
    let (after_regress_out, after_regress_cost, after_regress_complete): (i64, String, bool) =
            lock_conn!(db.conn).query_row(
                "SELECT output_tokens, total_cost_usd, cost_complete FROM proxy_request_logs WHERE request_id = ?1",
                [p16_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
    assert_eq!(after_regress_out, 10);
    assert_eq!(
        after_regress_cost.parse::<Decimal>().unwrap(),
        Decimal::new(25, 2),
        "Pass-16 P2 #7: 100/5 回退快照的 0.10 不得覆盖 100/10 保留测量的 0.25 权威总价"
    );
    assert!(after_regress_complete);

    // 模拟历史已污染或本地估算状态（100/10 + cr_rep=1, cw_rep=1 + total=0.10, cost_complete=1），重放原始无 cache 字段 100/10 + 0.25 必须恢复 0.25
    lock_conn!(db.conn).execute(
            "UPDATE proxy_request_logs SET total_cost_usd = '0.10', cost_complete = 1 WHERE request_id = ?1",
            [p16_id],
        )?;
    assert!(insert_opencode_message(
        &db,
        p16_id,
        &msg_full,
        "oc-p11-cost"
    )?);
    let recovered_cost: String = lock_conn!(db.conn).query_row(
        "SELECT total_cost_usd FROM proxy_request_logs WHERE request_id = ?1",
        [p16_id],
        |r| r.get(0),
    )?;
    assert_eq!(
        recovered_cost.parse::<Decimal>().unwrap(),
        Decimal::new(25, 2),
        "Pass-16 P2 #7: 重放覆盖保留测量的完整快照必须将总价修复回 0.25"
    );

    Ok(())
}
