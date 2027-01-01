#![cfg(test)]
use super::*;

#[test]
fn test_parse_message_data_full() {
    let json: serde_json::Value = serde_json::json!({
        "role": "assistant",
        "cost": 0.0023113,
        "tokens": {
            "total": 56554,
            "input": 3272,
            "output": 383,
            "reasoning": 419,
            "cache": {
                "write": 0,
                "read": 52480
            }
        },
        "modelID": "deepseek-v4-pro",
        "providerID": "deepseek",
        "time": {
            "created": 1779755333700i64,
            "completed": 1779755350639i64
        }
    });
    let data = parse_message_data(&json).unwrap();
    assert_eq!(data.input_tokens, 3272);
    assert_eq!(data.output_tokens, 383);
    assert_eq!(data.reasoning_tokens, 419);
    assert_eq!(data.cache_read_tokens, 52480);
    assert_eq!(data.cache_write_tokens, 0);
    assert!((data.cost - 0.0023113).abs() < 1e-10);
    assert_eq!(data.model_id, "deepseek-v4-pro");
    assert_eq!(data.timestamp_ms, 1779755333700);
}

#[test]
fn test_parse_message_data_missing_cache() {
    let json: serde_json::Value = serde_json::json!({
        "role": "assistant",
        "cost": 0.0,
        "tokens": {
            "input": 1000,
            "output": 200
        },
        "modelID": "mimo-v2.5-pro",
        "time": { "created": 1779755333700i64 }
    });
    let data = parse_message_data(&json).unwrap();
    assert_eq!(data.input_tokens, 1000);
    assert_eq!(data.output_tokens, 200);
    assert_eq!(data.reasoning_tokens, 0);
    assert_eq!(data.cache_read_tokens, 0);
    assert_eq!(data.cache_write_tokens, 0);
}

#[test]
fn test_parse_message_data_skips_zero_tokens() {
    let json: serde_json::Value = serde_json::json!({
        "role": "assistant",
        "tokens": {
            "input": 0,
            "output": 0,
            "reasoning": 0,
            "cache": { "read": 0, "write": 0 }
        },
        "modelID": "test"
    });
    assert!(parse_message_data(&json).is_none());
}

#[test]
fn test_parse_message_data_ignores_role() {
    // parse_message_data does not filter by role; that's the caller's job
    let json: serde_json::Value = serde_json::json!({
        "role": "user",
        "tokens": { "input": 100, "output": 0 }
    });
    let data = parse_message_data(&json).unwrap();
    assert_eq!(data.input_tokens, 100);
}

#[test]
fn test_query_assistant_messages_skips_incomplete() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT);",
    )
    .unwrap();

    let done = serde_json::json!({
        "role": "assistant",
        "tokens": { "input": 1000, "output": 200 },
        "modelID": "m",
        "time": { "created": 1, "completed": 2 }
    })
    .to_string();
    let in_progress = serde_json::json!({
        "role": "assistant",
        "tokens": { "input": 500, "output": 0 },
        "modelID": "m",
        "time": { "created": 3 }
    })
    .to_string();

    conn.execute(
        "INSERT INTO message VALUES ('done', 's1', 1, ?1), ('wip', 's1', 2, ?2)",
        rusqlite::params![done, in_progress],
    )
    .unwrap();

    let result = query_assistant_messages(&conn, OpenCodeSchema::V1, "s1").unwrap();
    // 只返回已完成（带 time.completed）的消息，半截的被跳过
    assert_eq!(result.messages.len(), 1);
    assert_eq!(result.messages[0].0, "done");
    assert!(result.has_incomplete_usage);
}

#[test]
fn test_query_sessions_uses_message_update_watermark() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE session (id TEXT, time_updated INTEGER);
             CREATE TABLE message (
                 id TEXT,
                 session_id TEXT,
                 time_created INTEGER,
                 time_updated INTEGER,
                 data TEXT
             );
             INSERT INTO session VALUES ('s1', 100);
             INSERT INTO message VALUES ('m1', 's1', 90, 200, '{}');",
    )
    .unwrap();

    let sessions = query_sessions(&conn, OpenCodeSchema::V1).unwrap();
    assert_eq!(sessions, vec![("s1".to_string(), 200)]);
}

#[test]
fn test_detect_schema_prefers_v2_when_present() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE session (id TEXT); CREATE TABLE message (id TEXT);")
        .unwrap();
    assert_eq!(detect_schema(&conn).unwrap(), OpenCodeSchema::V1);

    conn.execute_batch(
        "CREATE TABLE session_v2 (id TEXT); CREATE TABLE session_message (id TEXT);",
    )
    .unwrap();
    assert_eq!(detect_schema(&conn).unwrap(), OpenCodeSchema::V2);
}

#[test]
fn test_parse_message_data_v2_model_object() {
    // V2 的 assistant 消息没有 role 字段，model 是对象
    let json: serde_json::Value = serde_json::json!({
        "agent": "build",
        "cost": 0.00143667,
        "tokens": {
            "input": 1373,
            "output": 96,
            "reasoning": 0,
            "cache": { "read": 391040, "write": 0 }
        },
        "model": { "id": "deepseek-v4.1-flash", "providerID": "opencode-go", "variant": "max" },
        "time": {
            "created": 1789945285532i64,
            "streamed": 1789945288379i64,
            "completed": 1789945288526i64
        }
    });
    let data = parse_message_data(&json).unwrap();
    assert_eq!(data.model_id, "deepseek-v4.1-flash");
    assert_eq!(data.input_tokens, 1373);
    assert_eq!(data.cache_read_tokens, 391040);
    assert_eq!(data.timestamp_ms, 1789945285532);
}

#[test]
fn test_parse_message_data_v2_model_string() {
    // 兼容 model 为纯字符串的形态
    let json: serde_json::Value = serde_json::json!({
        "tokens": { "input": 10, "output": 1 },
        "model": "some-model"
    });
    let data = parse_message_data(&json).unwrap();
    assert_eq!(data.model_id, "some-model");
}

#[test]
fn test_query_sessions_v2_uses_message_update_watermark() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE session_v2 (id TEXT, time_updated INTEGER);
             CREATE TABLE session_message (
                 id TEXT,
                 session_id TEXT,
                 type TEXT,
                 time_created INTEGER,
                 time_updated INTEGER,
                 data TEXT
             );
             INSERT INTO session_v2 VALUES ('s1', 100);
             INSERT INTO session_message VALUES ('m1', 's1', 'assistant', 90, 200, '{}');",
    )
    .unwrap();

    let sessions = query_sessions(&conn, OpenCodeSchema::V2).unwrap();
    assert_eq!(sessions, vec![("s1".to_string(), 200)]);
}

#[test]
fn test_query_assistant_messages_v2_filters_by_type() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE session_message (
                 id TEXT,
                 session_id TEXT,
                 type TEXT,
                 time_created INTEGER,
                 data TEXT
             );",
    )
    .unwrap();

    let done = serde_json::json!({
        "tokens": { "input": 1000, "output": 200 },
        "model": { "id": "m" },
        "time": { "created": 1, "completed": 2 }
    })
    .to_string();
    let in_progress = serde_json::json!({
        "tokens": { "input": 500, "output": 0 },
        "model": { "id": "m" },
        "time": { "created": 3 }
    })
    .to_string();
    let user = serde_json::json!({
        "tokens": { "input": 1, "output": 0 }
    })
    .to_string();

    conn.execute(
        "INSERT INTO session_message VALUES ('done', 's1', 'assistant', 1, ?1),
                                                ('wip', 's1', 'assistant', 2, ?2),
                                                ('u1', 's1', 'user', 3, ?3)",
        rusqlite::params![done, in_progress, user],
    )
    .unwrap();

    let result = query_assistant_messages(&conn, OpenCodeSchema::V2, "s1").unwrap();
    // 只返回已完成（带 time.completed）的 assistant 消息；user 行被 type 过滤
    assert_eq!(result.messages.len(), 1);
    assert_eq!(result.messages[0].0, "done");
    assert!(result.has_incomplete_usage);
}

#[test]
fn test_query_assistant_messages_v2_includes_completed_compaction() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE session_message (
                 id TEXT,
                 session_id TEXT,
                 type TEXT,
                 time_created INTEGER,
                 data TEXT
             );",
    )
    .unwrap();

    // V2 compaction：终态由 status 表示，没有 time.completed
    let compaction_done = serde_json::json!({
        "status": "completed",
        "tokens": { "input": 741, "output": 2604 },
        "cost": 0.004736382,
        "model": { "id": "deepseek-v4.1-flash" },
        "time": { "created": 10 }
    })
    .to_string();
    let compaction_wip = serde_json::json!({
        "status": "pending",
        "tokens": { "input": 100, "output": 0 },
        "model": { "id": "deepseek-v4.1-flash" },
        "time": { "created": 11 }
    })
    .to_string();
    // 失败的压缩请求同样产生了计费用量，也要导入
    let compaction_failed = serde_json::json!({
        "status": "failed",
        "tokens": { "input": 300, "output": 0 },
        "cost": 0.001,
        "model": { "id": "deepseek-v4.1-flash" },
        "time": { "created": 12 }
    })
    .to_string();
    let assistant = serde_json::json!({
        "tokens": { "input": 1000, "output": 200 },
        "model": { "id": "m" },
        "time": { "created": 13, "completed": 14 }
    })
    .to_string();

    conn.execute(
        "INSERT INTO session_message VALUES ('c1', 's1', 'compaction', 1, ?1),
                                                ('c2', 's1', 'compaction', 2, ?2),
                                                ('c3', 's1', 'compaction', 3, ?3),
                                                ('a1', 's1', 'assistant', 4, ?4)",
        rusqlite::params![
            compaction_done,
            compaction_wip,
            compaction_failed,
            assistant
        ],
    )
    .unwrap();

    let result = query_assistant_messages(&conn, OpenCodeSchema::V2, "s1").unwrap();
    // compaction(completed/failed) 与 assistant 都要采到；pending 的压缩被跳过
    let ids: Vec<&str> = result.messages.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, vec!["c1", "c3", "a1"]);
    assert_eq!(result.messages[0].1.input_tokens, 741);
    assert_eq!(result.messages[0].1.model_id, "deepseek-v4.1-flash");
    assert_eq!(result.messages[1].1.input_tokens, 300);
    assert!(result.has_incomplete_usage);
}

#[test]
fn rollup_and_prune_retouch_does_not_double_count_opencode_session() -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempfile::tempdir().expect("tempdir");
    let oc_path = temp.path().join("opencode.db");
    let old_ts_ms = (chrono::Utc::now() - chrono::Duration::days(40)).timestamp() * 1000;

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
        let msg = serde_json::json!({
            "tokens": { "input": 1000, "output": 200 },
            "model": { "id": "claude-sonnet-4-5" },
            "time": { "created": old_ts_ms, "completed": old_ts_ms + 1000 }
        })
        .to_string();
        oc_conn
            .execute(
                "INSERT INTO session_v2 VALUES ('oc-s1', ?1)",
                [old_ts_ms + 1000],
            )
            .unwrap();
        oc_conn
            .execute(
                "INSERT INTO session_message VALUES ('oc-m1', 'oc-s1', 'assistant', ?1, ?2, ?3)",
                rusqlite::params![old_ts_ms, old_ts_ms + 1000, msg],
            )
            .unwrap();
    }

    let r1 = sync_opencode_usage_from(&db, &oc_path)?;
    assert_eq!(r1.imported, 1);
    let s1 = db.get_usage_summary(None, None, Some("opencode"), None, None)?;
    assert_eq!(
        (
            s1.total_requests,
            s1.total_input_tokens,
            s1.total_output_tokens
        ),
        (1, 1000, 200)
    );

    assert_eq!(db.rollup_and_prune(30)?, 1);

    // 模拟归档后会话 time_updated 增大且文件 mtime 更新（清除游标以确保重新扫描）
    {
        let oc_conn = rusqlite::Connection::open(&oc_path).expect("reopen opencode db");
        oc_conn
            .execute(
                "UPDATE session_v2 SET time_updated = ?1 WHERE id = 'oc-s1'",
                [old_ts_ms + 50_000],
            )
            .unwrap();
    }
    lock_conn!(db.conn).execute("DELETE FROM session_log_sync", [])?;

    let r2 = sync_opencode_usage_from(&db, &oc_path)?;
    assert_eq!(r2.imported, 0, "已归档 OpenCode 消息不得再次导入");
    assert_eq!(r2.skipped, 1);

    let s2 = db.get_usage_summary(None, None, Some("opencode"), None, None)?;
    assert_eq!(
        (
            s2.total_requests,
            s2.total_input_tokens,
            s2.total_output_tokens
        ),
        (1, 1000, 200)
    );

    assert_eq!(db.rollup_and_prune(30)?, 0);
    let s3 = db.get_usage_summary(None, None, Some("opencode"), None, None)?;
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
fn opencode_null_time_completed_is_deferred_and_live_partial_row_can_be_enriched(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    lock_conn!(db.conn).execute(
        "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million
             ) VALUES ('oc-p13-model', 'OC P13', '3.0', '15.0')",
        [],
    )?;
    let temp = tempfile::tempdir().expect("tempdir");
    let oc_path = temp.path().join("opencode.db");
    let base_ms = 1_700_000_000_000i64;

    // 1) 首次扫描：time.completed = null，input=100, output=0 -> 必须延后，不得入库冻结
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
        let partial = serde_json::json!({
            "tokens": { "input": 100, "output": 0 },
            "model": { "id": "oc-p13-model" },
            "time": { "created": base_ms, "completed": null }
        })
        .to_string();
        oc_conn
            .execute("INSERT INTO session_v2 VALUES ('oc-p13-s', ?1)", [base_ms])
            .unwrap();
        oc_conn
                .execute(
                    "INSERT INTO session_message VALUES ('oc-p13-m', 'oc-p13-s', 'assistant', ?1, ?1, ?2)",
                    rusqlite::params![base_ms, partial],
                )
                .unwrap();
    }

    let r1 = sync_opencode_usage_from(&db, &oc_path)?;
    assert_eq!(r1.imported, 0, "time.completed: null 不得提前提交冻结");
    assert_eq!(r1.deferred_files, 1);

    // 2) 消息完成：time.completed = 1700000100，input=100, output=200，会话时间戳推进
    {
        let oc_conn = rusqlite::Connection::open(&oc_path).expect("reopen opencode db");
        let completed = serde_json::json!({
            "tokens": { "input": 100, "output": 200 },
            "model": { "id": "oc-p13-model" },
            "time": { "created": base_ms, "completed": 1_700_000_100i64 }
        })
        .to_string();
        oc_conn
            .execute(
                "UPDATE session_v2 SET time_updated = ?1 WHERE id = 'oc-p13-s'",
                [base_ms + 10_000],
            )
            .unwrap();
        oc_conn
            .execute(
                "UPDATE session_message SET time_updated = ?1, data = ?2 WHERE id = 'oc-p13-m'",
                rusqlite::params![base_ms + 10_000, completed],
            )
            .unwrap();
    }
    // 确保测试内 mtime 变化（部分文件系统秒级精度）
    lock_conn!(db.conn).execute(
        "DELETE FROM session_log_sync WHERE file_path = ?1",
        [oc_path.to_string_lossy().to_string()],
    )?;

    let r2 = sync_opencode_usage_from(&db, &oc_path)?;
    assert_eq!(r2.imported, 1);
    assert_eq!(r2.deferred_files, 0);

    let (count, inp, out, total_cost, complete): (i64, i64, i64, f64, bool) = lock_conn!(db.conn)
        .query_row(
        "SELECT COUNT(*), SUM(input_tokens), SUM(output_tokens),
                        SUM(CAST(total_cost_usd AS REAL)), MIN(cost_complete)
                 FROM proxy_request_logs WHERE request_id = 'opencode_session:oc-p13-s:oc-p13-m'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    assert_eq!((count, inp, out), (1, 100, 200));
    // 100 * 3 / 1M + 200 * 15 / 1M = 0.0003 + 0.003 = 0.0033
    assert!((total_cost - 0.0033).abs() < 1e-9);
    assert!(complete);

    // 3) 兼容旧版已经错误提交并落账本的存活半截行：新扫描仍可就地补全，归档后则绝不重插
    let partial_msg = OpenCodeMessageData {
        input_reported: true,
        output_reported: true,
        cache_read_reported: false,
        cache_creation_reported: false,
        input_tokens: 100,
        output_tokens: 0,
        reasoning_tokens: 0,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cost: 0.0,
        model_id: "oc-p13-model".to_string(),
        timestamp_ms: base_ms,
        completed_ms: base_ms + 1000,
    };
    assert!(insert_opencode_message(
        &db,
        "opencode_session:oc-live-repair:m1",
        &partial_msg,
        "oc-live-repair"
    )?);
    let final_msg = OpenCodeMessageData {
        output_tokens: 200,
        ..partial_msg
    };
    assert!(insert_opencode_message(
        &db,
        "opencode_session:oc-live-repair:m1",
        &final_msg,
        "oc-live-repair"
    )?);
    let repaired_out: i64 = lock_conn!(db.conn).query_row(
        "SELECT output_tokens FROM proxy_request_logs
             WHERE request_id = 'opencode_session:oc-live-repair:m1'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(repaired_out, 200);
    Ok(())
}
