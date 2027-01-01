#![cfg(test)]
use super::*;

#[test]
fn test_collect_gemini_session_files_nonexistent() {
    let temp = tempfile::tempdir().expect("create isolated session root");
    let mut errors = vec![];
    let files = collect_gemini_session_files(&temp.path().join("missing"), &mut errors);
    assert!(errors.is_empty());
    assert!(files.is_empty());
}

#[test]
fn partial_project_scan_imports_readable_sessions_and_reports_failed_directory(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().unwrap();
    let chats = root.path().join("tmp").join("working").join("chats");
    fs::create_dir_all(&chats).unwrap();
    fs::write(
        chats.join("session-a.json"),
        r#"{"sessionId":"a","messages":[
            {"type":"gemini","id":"m","tokens":{"input":2,"output":1}}
        ]}"#,
    )
    .unwrap();
    let broken = root.path().join("tmp").join("broken").join("chats");
    fs::create_dir_all(broken.parent().unwrap()).unwrap();
    fs::write(&broken, "cannot enumerate this as a directory").unwrap();
    fs::create_dir_all(root.path().join("tmp").join("no-sessions")).unwrap();
    let result = sync_gemini_usage_from(&db, root.path())?;
    assert_eq!((result.files_scanned, result.imported), (1, 1));
    assert_eq!(result.errors.len(), 1);
    assert!(result.errors[0].contains(broken.to_str().unwrap()));
    Ok(())
}

#[test]
fn rewritten_gemini_message_enriches_usage_and_preserves_price_evidence() -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("session-a.json");
    lock_conn!(db.conn).execute(
            "INSERT INTO model_pricing (model_id,display_name,input_cost_per_million,output_cost_per_million,cache_read_cost_per_million)
             VALUES ('fixture','Fixture','1','2','1')", [],
        )?;
    let scan = |model: &str, tokens: serde_json::Value| {
        let json = serde_json::json!({"sessionId":"a","messages":[
            {"type":"gemini","id":"m","model":model,"tokens":tokens}
        ]});
        fs::write(&path, json.to_string()).unwrap();
        sync_single_gemini_file(&db, &path, None, None)
    };
    let read = || -> Result<(i64, i64, i64, bool, f64, bool), AppError> {
        Ok(lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), input_tokens, output_tokens, cache_read_reported,
                    CAST(total_cost_usd AS REAL), cost_complete FROM proxy_request_logs",
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )?)
    };
    use serde_json::json;
    assert_eq!(scan("fixture", json!({"input":0,"output":0}))?, (1, 0));
    assert_eq!(read()?, (1, 0, 0, false, 0.0, true));
    assert_eq!(
        scan("fixture", json!({"input":100,"output":50,"thoughts":10}))?,
        (1, 0)
    );
    assert_eq!(read()?, (1, 100, 60, false, 0.00022, true));
    lock_conn!(db.conn).execute("DELETE FROM model_pricing WHERE model_id='fixture'", [])?;
    assert_eq!(scan("unknown", json!({"cached":0}))?, (1, 0));
    assert_eq!(read()?, (1, 100, 60, true, 0.00022, true));
    assert_eq!(scan("unknown", json!({"input":100}))?, (0, 1));
    assert_eq!(scan("fixture", json!({"input":150}))?, (1, 0));
    assert_eq!(read()?, (1, 150, 60, true, 0.00022, false));
    Ok(())
}

#[test]
fn repair_already_cursored_legacy_zero_only_updates_surviving_detail_ids() -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().unwrap();
    let chats = root.path().join("tmp").join("p").join("chats");
    fs::create_dir_all(&chats).unwrap();
    let path = chats.join("session-2026-01-01T03-00-abcd1234.json");
    fs::write(
        path,
        r#"{"sessionId":"abcd1234-5678","messages":[
            {"type":"gemini","id":"archived","tokens":{"input":7,"output":2}},
            {"type":"gemini","id":"kept","tokens":{"input":10,"output":5}}
        ]}"#,
    )
    .unwrap();
    assert_eq!(sync_gemini_usage_from(&db, root.path())?.imported, 2);
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "DELETE FROM proxy_request_logs WHERE request_id LIKE '%:archived'",
            [],
        )?;
        conn.execute(
            "UPDATE proxy_request_logs SET input_tokens=0, output_tokens=0, cost_complete=NULL",
            [],
        )?;
    }
    assert_eq!(sync_gemini_usage_from(&db, root.path())?.imported, 1);
    assert_eq!(sync_gemini_usage_from(&db, root.path())?.imported, 0);
    let conn = lock_conn!(db.conn);
    let summary: (i64, i64, i64) = conn.query_row(
        "SELECT COUNT(*), SUM(input_tokens), SUM(output_tokens) FROM proxy_request_logs",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(summary, (1, 10, 5));
    Ok(())
}

#[test]
fn test_insert_gemini_session_skips_matching_proxy_log() -> Result<(), AppError> {
    let db = Database::memory()?;
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            rusqlite::params![
                "gemini-proxy",
                "google",
                "gemini",
                "gemini-2.5-pro",
                "gemini-2.5-pro",
                10,
                7,
                1,
                0,
                "0.01",
                100,
                200,
                1000,
                "proxy"
            ],
        )?;
    }

    let tokens = GeminiTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 10,
        output: 2,
        cached: 1,
        thoughts: 5,
    };
    let inserted = insert_gemini_session_entry(
        &db,
        "gemini-session-dup",
        &tokens,
        "gemini-2.5-pro",
        Some("session-1"),
        Some("1970-01-01T00:16:45Z"),
        MessageWrite::Upsert,
    )?;
    assert!(!inserted);

    let conn = lock_conn!(db.conn);
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
        row.get(0)
    })?;
    assert_eq!(count, 1);

    Ok(())
}

#[test]
fn test_parse_gemini_tokens() {
    let json: serde_json::Value = serde_json::json!({
        "input": 8522,
        "output": 29,
        "cached": 3138,
        "thoughts": 405,
        "tool": 0,
        "total": 8956
    });
    let tokens = parse_gemini_tokens(&json);
    assert_eq!(tokens.input, 8522);
    assert_eq!(tokens.output, 29);
    assert_eq!(tokens.cached, 3138);
    assert_eq!(tokens.thoughts, 405);
    // output + thoughts = 29 + 405 = 434（用于计费）
    assert_eq!(tokens.output + tokens.thoughts, 434);
}

#[test]
fn test_parse_gemini_tokens_missing_fields() {
    // 缺少某些字段时应返回 0
    let json: serde_json::Value = serde_json::json!({
        "input": 100,
        "output": 50
    });
    let tokens = parse_gemini_tokens(&json);
    assert_eq!(tokens.input, 100);
    assert_eq!(tokens.output, 50);
    assert_eq!(tokens.cached, 0);
    assert_eq!(tokens.thoughts, 0);
}

#[test]
fn test_parse_gemini_tokens_all_zero() {
    let json: serde_json::Value = serde_json::json!({
        "input": 0,
        "output": 0,
        "cached": 0,
        "thoughts": 0,
        "tool": 0,
        "total": 0
    });
    let tokens = parse_gemini_tokens(&json);
    assert_eq!(tokens.input, 0);
    assert_eq!(tokens.output, 0);
    // 明确上报的零值与字段缺失分开保留。
    assert!(tokens.input_reported && tokens.output_reported && tokens.cache_read_reported);
    assert!(tokens.input == 0 && tokens.output == 0 && tokens.thoughts == 0 && tokens.cached == 0);
}

#[test]
fn test_parse_gemini_tokens_cache_only_not_skipped() {
    // 纯缓存命中消息（input/output/thoughts=0 但 cached>0）不应被跳过
    let json: serde_json::Value = serde_json::json!({
        "input": 0,
        "output": 0,
        "cached": 5000,
        "thoughts": 0
    });
    let tokens = parse_gemini_tokens(&json);
    assert_eq!(tokens.cached, 5000);
    // 跳过条件：所有四个字段都为 0 才跳过
    let should_skip =
        tokens.input == 0 && tokens.output == 0 && tokens.thoughts == 0 && tokens.cached == 0;
    assert!(!should_skip, "纯缓存命中记录不应被跳过");
}

#[test]
fn rollup_and_prune_retouch_does_not_double_count_gemini_session() -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let chats = root.path().join("tmp").join("p1").join("chats");
    fs::create_dir_all(&chats).unwrap();
    let path = chats.join("session-2026-01-01T00-00-abcd1234.json");
    let old_ts = chrono::Utc::now() - chrono::Duration::days(40);
    let payload = serde_json::json!({
        "sessionId": "abcd1234-rollup",
        "messages": [{
            "type": "gemini",
            "id": "msg-1",
            "model": "gemini-2.5-pro",
            "timestamp": old_ts.to_rfc3339(),
            "tokens": { "input": 1000, "output": 200, "cached": 0, "thoughts": 0 }
        }]
    })
    .to_string();
    fs::write(&path, &payload).unwrap();

    let sync1 = sync_gemini_usage_from(&db, root.path())?;
    assert_eq!(sync1.imported, 1);
    let s1 = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (
            s1.total_requests,
            s1.total_input_tokens,
            s1.total_output_tokens
        ),
        (1, 1000, 200)
    );

    assert_eq!(db.rollup_and_prune(30)?, 1);

    // 模拟 30 天归档后用户恢复/触碰旧会话文件（清除游标或推进 mtime），再次全量扫描
    lock_conn!(db.conn).execute("DELETE FROM session_log_sync", [])?;
    let sync2 = sync_gemini_usage_from(&db, root.path())?;
    assert_eq!(sync2.imported, 0, "已归档消息不得再次导入");
    assert_eq!(sync2.skipped, 1);

    let s2 = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (
            s2.total_requests,
            s2.total_input_tokens,
            s2.total_output_tokens
        ),
        (1, 1000, 200)
    );

    assert_eq!(db.rollup_and_prune(30)?, 0);
    let s3 = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (
            s3.total_requests,
            s3.total_input_tokens,
            s3.total_output_tokens
        ),
        (1, 1000, 200)
    );
    Ok(())
}

#[test]
fn legacy_gemini_row_without_dedup_ledger_is_protected_by_rollup() -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let chats = root.path().join("tmp").join("p2").join("chats");
    fs::create_dir_all(&chats).unwrap();
    let path = chats.join("session-2026-01-01T00-00-legacy12.json");
    let old_ts = chrono::Utc::now() - chrono::Duration::days(40);
    let payload = serde_json::json!({
        "sessionId": "legacy12-sess",
        "messages": [{
            "type": "gemini",
            "id": "m-old",
            "model": "gemini-2.5-pro",
            "timestamp": old_ts.to_rfc3339(),
            "tokens": { "input": 800, "output": 100, "cached": 0 }
        }]
    })
    .to_string();
    fs::write(&path, &payload).unwrap();

    assert_eq!(sync_gemini_usage_from(&db, root.path())?.imported, 1);
    // 模拟旧版本导入后 session_usage_dedup 为空的状态
    lock_conn!(db.conn).execute("DELETE FROM session_usage_dedup", [])?;
    assert_eq!(db.rollup_and_prune(30)?, 1);
    lock_conn!(db.conn).execute("DELETE FROM session_log_sync", [])?;

    let sync2 = sync_gemini_usage_from(&db, root.path())?;
    assert_eq!(sync2.imported, 0);
    let s = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (
            s.total_requests,
            s.total_input_tokens,
            s.total_output_tokens
        ),
        (1, 800, 100)
    );
    Ok(())
}

#[test]
fn oversized_gemini_session_file_is_skipped_without_reading() -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().join("session-huge.json");
    let file = fs::File::create(&path).expect("create sparse file");
    file.set_len(MAX_GEMINI_FILE_BYTES + 1).expect("set_len");
    drop(file);

    let (imported, skipped) = sync_single_gemini_file(&db, &path, None, None)?;
    assert_eq!((imported, skipped), (0, 0));
    Ok(())
}

#[test]
fn gemini_unreported_cache_with_differential_pricing_marks_cost_incomplete() -> Result<(), AppError>
{
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().join("session-tier.json");
    lock_conn!(db.conn).execute(
        "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million
             ) VALUES ('gem-tier', 'Gem Tier', '2.0', '8.0', '0.2')",
        [],
    )?;

    let no_cache = serde_json::json!({
        "sessionId": "tier-s",
        "messages": [{
            "type": "gemini",
            "id": "m1",
            "model": "gem-tier",
            "tokens": { "input": 1000, "output": 100 }
        }]
    });
    fs::write(&path, no_cache.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));
    let complete_before: bool = lock_conn!(db.conn).query_row(
            "SELECT cost_complete FROM proxy_request_logs WHERE request_id = 'gemini_session:tier-s:m1'",
            [],
            |r| r.get(0),
        )?;
    assert!(
        !complete_before,
        "缓存未上报且存在价差时 cost_complete 必须为 0"
    );

    let with_cache = serde_json::json!({
        "sessionId": "tier-s",
        "messages": [{
            "type": "gemini",
            "id": "m1",
            "model": "gem-tier",
            "tokens": { "input": 1000, "output": 100, "cached": 0 }
        }]
    });
    fs::write(&path, with_cache.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));
    let complete_after: bool = lock_conn!(db.conn).query_row(
            "SELECT cost_complete FROM proxy_request_logs WHERE request_id = 'gemini_session:tier-s:m1'",
            [],
            |r| r.get(0),
        )?;
    assert!(complete_after, "缓存字段补齐后 cost_complete 应升级为 1");
    Ok(())
}

#[test]
fn upgrade_with_prior_rollup_and_cursor_does_not_replay_pruned_gemini_but_imports_new(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let chats = root.path().join("tmp").join("upg").join("chats");
    fs::create_dir_all(&chats).unwrap();
    let path = chats.join("session-2026-01-01T00-00-upg12345.json");
    let old_dt = chrono::Utc::now() - chrono::Duration::days(40);
    let new_dt = chrono::Utc::now() - chrono::Duration::minutes(5);
    let old_ts = old_dt.timestamp();

    // 构造升级前状态：只有历史日归档 + 旧版同步游标，无明细、无 session_usage_dedup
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
                    cache_read_reported, priced_count, denominator_reported,
                    fresh_input_reported, total_reported, input_token_semantics, total_cost_usd
                 ) VALUES (?1, 'gemini', '_gemini_session', 'gemini-2.5-pro', 'gemini-2.5-pro', 'gemini-2.5-pro',
                           1, 1, 1, 1000, 200, 1, 1, 1, 1, 1, 1, 1, 2, '0.005')",
                [&old_date],
            )?;
        conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, 1, 1, ?2)",
                rusqlite::params![path.to_string_lossy().to_string(), old_ts + 3600],
            )?;
    }

    // 文件被触碰并追加 1 条新消息（保留老消息）
    let payload = serde_json::json!({
        "sessionId": "upg12345-sess",
        "messages": [
            {
                "type": "gemini",
                "id": "m-old-pruned",
                "model": "gemini-2.5-pro",
                "timestamp": old_dt.to_rfc3339(),
                "tokens": { "input": 1000, "output": 200, "cached": 0 }
            },
            {
                "type": "gemini",
                "id": "m-new-appended",
                "model": "gemini-2.5-pro",
                "timestamp": new_dt.to_rfc3339(),
                "tokens": { "input": 500, "output": 100, "cached": 0 }
            }
        ]
    });
    fs::write(&path, payload.to_string()).unwrap();

    let sync1 = sync_gemini_usage_from(&db, root.path())?;
    assert_eq!(sync1.imported, 1, "仅新追加消息应被导入一次");
    assert_eq!(sync1.skipped, 1, "旧归档消息应被识别并跳过");
    assert_eq!(
        sync1.suspected_duplicates, 1,
        "升级前未核验归档区间须通过 suspected_duplicates 如实暴露"
    );
    assert!(
        !sync1.errors.is_empty(),
        "升级前未核验归档区间须在同步结果中给出明确诊断，不得静默冒充清洁对账"
    );

    // 第二次无变更快速路径扫描（不改动文件也不重置 mtime）：仍须持续暴露未核验状态，
    // 绝不可被 record_source_sync 静默标回 complete！
    let sync1_unchanged = sync_gemini_usage_from(&db, root.path())?;
    assert!(
        !sync1_unchanged.errors.is_empty() && sync1_unchanged.suspected_duplicates > 0,
        "未变更文件的第二次扫描必须继续暴露未核验历史，不得静默返回空成功"
    );
    crate::services::session_usage::record_source_sync(&db, "gemini", &Ok(sync1_unchanged))?;
    let source_status: String = lock_conn!(db.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'gemini'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        source_status, "scan_failed",
        "存在未核验升级前历史时，二次无变更扫描后来源状态不得翻转为 complete"
    );

    let summary = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (
            summary.total_requests,
            summary.total_input_tokens,
            summary.total_output_tokens
        ),
        (2, 1500, 300)
    );

    // 旧消息不得通过聚合推断被永久写入 session_usage_dedup
    let old_ledger_count: i64 = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*) FROM session_usage_dedup WHERE request_id = 'gemini_session:upg12345-sess:m-old-pruned'",
            [],
            |r| r.get(0),
        )?;
    assert_eq!(
        old_ledger_count, 0,
        "仅凭升级前冻结边界跳过的消息不得写入永久正向账本键"
    );

    // 混合遗留 + 账本剪枝回归（Finding #2）：把新消息老化并剪枝进 session_usage_dedup，
    // 随后重触文件再执行第二次 prune -> 冻结边界仍持续保护旧消息，绝不双算！
    lock_conn!(db.conn).execute(
        "UPDATE proxy_request_logs SET created_at = ?1
             WHERE request_id = 'gemini_session:upg12345-sess:m-new-appended'",
        [old_ts + 60],
    )?;
    assert_eq!(db.rollup_and_prune(30)?, 1);

    lock_conn!(db.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [path.to_string_lossy().to_string()],
    )?;
    let sync2 = sync_gemini_usage_from(&db, root.path())?;
    assert_eq!(sync2.imported, 0, "新消息剪枝后重触文件仍不得重放旧消息");
    assert_eq!(sync2.skipped, 2);
    assert_eq!(db.rollup_and_prune(30)?, 0);

    let summary_after = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (
            summary_after.total_requests,
            summary_after.total_input_tokens,
            summary_after.total_output_tokens
        ),
        (2, 1500, 300)
    );
    Ok(())
}

#[test]
fn gemini_idless_messages_stay_distinct_and_handle_later_id_and_model_resolution(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().join("session-idless.json");
    let old_dt = chrono::Utc::now() - chrono::Duration::days(40);
    let t1 = old_dt.to_rfc3339();
    let t2 = (old_dt + chrono::Duration::seconds(10)).to_rfc3339();

    // 1) 同会话两条不同的无 ID 消息都应入库，归档第一条后不得阻塞第二条
    let doc1 = serde_json::json!({
        "sessionId": "idless-s",
        "messages": [{
            "type": "gemini",
            "timestamp": t1,
            "content": "first answer",
            "tokens": { "input": 100, "output": 20, "cached": 0 }
        }]
    });
    fs::write(&path, doc1.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));

    // 存活无 ID 行补齐真实模型时就地更新，不产生重复行
    let doc1_model = serde_json::json!({
        "sessionId": "idless-s",
        "messages": [{
            "type": "gemini",
            "model": "gemini-2.5-pro",
            "timestamp": t1,
            "content": "first answer",
            "tokens": { "input": 100, "output": 20, "cached": 0 }
        }]
    });
    fs::write(&path, doc1_model.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));
    let (cnt, model): (i64, String) = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*), MIN(model) FROM proxy_request_logs",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!((cnt, model.as_str()), (1, "gemini-2.5-pro"));

    // 归档第一条无 ID 消息
    assert_eq!(db.rollup_and_prune(30)?, 1);

    // 2) 第一条已归档消息后来获得稳定 ID + 新增第二条无 ID 消息：
    // 第一条不得重复入库，第二条必须正常导入！
    let doc2 = serde_json::json!({
        "sessionId": "idless-s",
        "messages": [
            {
                "type": "gemini",
                "id": "late-id-1",
                "model": "gemini-2.5-pro",
                "timestamp": t1,
                "content": "first answer",
                "tokens": { "input": 100, "output": 20, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": t2,
                "content": "second answer",
                "tokens": { "input": 300, "output": 40, "cached": 0 }
            }
        ]
    });
    fs::write(&path, doc2.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 1));
    let summary = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (
            summary.total_requests,
            summary.total_input_tokens,
            summary.total_output_tokens
        ),
        (2, 400, 60)
    );
    Ok(())
}

#[test]
fn gemini_token_update_refreshes_estimated_cost_while_keeping_cost_incomplete(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().join("session-p26.json");
    lock_conn!(db.conn).execute(
        "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million
             ) VALUES ('gem-p26', 'Gem P26', '2.0', '8.0', '0.2')",
        [],
    )?;

    let snap1 = serde_json::json!({
        "sessionId": "p26-s",
        "messages": [{
            "type": "gemini",
            "id": "m1",
            "model": "gem-p26",
            "tokens": { "input": 1000, "output": 10 }
        }]
    });
    fs::write(&path, snap1.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));

    let snap2 = serde_json::json!({
        "sessionId": "p26-s",
        "messages": [{
            "type": "gemini",
            "id": "m1",
            "model": "gem-p26",
            "tokens": { "input": 1000, "output": 200 }
        }]
    });
    fs::write(&path, snap2.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));

    let (output, total_cost, complete): (i64, f64, bool) = lock_conn!(db.conn).query_row(
        "SELECT output_tokens, CAST(total_cost_usd AS REAL), cost_complete
             FROM proxy_request_logs WHERE request_id = 'gemini_session:p26-s:m1'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(output, 200);
    assert!(
        (total_cost - 0.0036).abs() < 1e-9,
        "expected refreshed estimate 0.0036, got {total_cost}"
    );
    assert!(!complete, "缺缓存上报时 cost_complete 仍须保持 0");
    Ok(())
}

#[test]
fn bounded_utf8_reader_stops_at_max_plus_one_bytes() -> Result<(), AppError> {
    struct CountingReader {
        remaining: usize,
        total_read: usize,
    }
    impl Read for CountingReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.remaining == 0 {
                return Ok(0);
            }
            let n = buf.len().min(self.remaining);
            for b in &mut buf[..n] {
                *b = b'a';
            }
            self.remaining -= n;
            self.total_read += n;
            Ok(n)
        }
    }

    let mut reader = CountingReader {
        remaining: 100_000,
        total_read: 0,
    };
    let out = read_bounded_utf8_from_reader(&mut reader, 1024)?;
    assert!(out.is_none());
    assert_eq!(
        reader.total_read, 1025,
        "硬上限读取不得超过 max_bytes + 1 字节"
    );
    Ok(())
}
