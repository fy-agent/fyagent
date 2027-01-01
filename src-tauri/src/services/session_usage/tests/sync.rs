#![cfg(test)]
use super::*;

#[test]
fn sync_result_notification_is_coalesced_to_one_call() {
    crate::usage_events::take_test_notify_count();
    notify_sync_result(&SessionSyncResult::default());
    let result = SessionSyncResult {
        imported: 25,
        ..SessionSyncResult::default()
    };
    notify_sync_result(&result);
    assert_eq!(crate::usage_events::take_test_notify_count(), 1);
}

#[test]
fn last_sync_completed_at_only_moves_forward() {
    // 别的测试会跑 sync_all_unlocked 记下「现在」，这里用一小时后的时间避开它们
    let later = chrono::Utc::now().timestamp_millis() + 3_600_000;
    record_sync_completed(later);
    assert_eq!(last_sync_completed_at(), Some(later));

    record_sync_completed(later - 1_000);
    assert_eq!(last_sync_completed_at(), Some(later));
}

#[tokio::test]
async fn session_sync_mutex_serializes_callers() {
    let first = session_sync_mutex().lock().await;
    assert!(session_sync_mutex().try_lock().is_err());
    drop(first);
    assert!(session_sync_mutex().try_lock().is_ok());
}

#[test]
fn test_parse_usage_from_jsonl_line() {
    let line = r#"{"type":"assistant","message":{"id":"msg_test123","model":"claude-opus-4-6","usage":{"input_tokens":3,"output_tokens":150,"cache_read_input_tokens":5000,"cache_creation_input_tokens":10000},"stop_reason":"end_turn"},"timestamp":"2026-04-05T12:00:00Z","sessionId":"session-abc"}"#;

    let value: serde_json::Value = serde_json::from_str(line).unwrap();
    assert_eq!(
        value.get("type").and_then(|t| t.as_str()),
        Some("assistant")
    );

    let message = value.get("message").unwrap();
    let usage = message.get("usage").unwrap();

    assert_eq!(usage.get("input_tokens").unwrap().as_u64().unwrap(), 3);
    assert_eq!(usage.get("output_tokens").unwrap().as_u64().unwrap(), 150);
    assert_eq!(
        usage
            .get("cache_read_input_tokens")
            .unwrap()
            .as_u64()
            .unwrap(),
        5000
    );
    assert_eq!(
        usage
            .get("cache_creation_input_tokens")
            .unwrap()
            .as_u64()
            .unwrap(),
        10000
    );
    assert_eq!(
        message.get("stop_reason").unwrap().as_str().unwrap(),
        "end_turn"
    );
}

#[test]
fn test_dedup_by_message_id() {
    // 同一个 message.id 有多条，应该取 stop_reason 有值的那条
    let mut messages: HashMap<String, ParsedAssistantUsage> = HashMap::new();

    // 中间条目（无 stop_reason）
    let intermediate = ParsedAssistantUsage {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        cache_creation_reported: true,
        message_id: "msg_1".to_string(),
        model: "claude-opus-4-6".to_string(),
        input_tokens: 3,
        output_tokens: 26,
        cache_read_tokens: 5000,
        cache_creation_tokens: 10000,
        stop_reason: None,
        timestamp: Some("2026-04-05T12:00:00Z".to_string()),
        session_id: None,
    };
    messages.insert("msg_1".to_string(), intermediate);

    // 最终条目（有 stop_reason）
    let final_entry = ParsedAssistantUsage {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        cache_creation_reported: true,
        message_id: "msg_1".to_string(),
        model: "claude-opus-4-6".to_string(),
        input_tokens: 3,
        output_tokens: 1349,
        cache_read_tokens: 5000,
        cache_creation_tokens: 10000,
        stop_reason: Some("end_turn".to_string()),
        timestamp: Some("2026-04-05T12:00:00Z".to_string()),
        session_id: None,
    };

    // 应该替换
    let should_replace =
        final_entry.stop_reason.is_some() && messages.get("msg_1").unwrap().stop_reason.is_none();
    assert!(should_replace);

    messages.insert("msg_1".to_string(), final_entry);
    assert_eq!(messages.get("msg_1").unwrap().output_tokens, 1349);
}

#[test]
fn test_insert_claude_session_skips_matching_proxy_log() -> Result<(), AppError> {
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
                "proxy-different-id",
                "openai-compatible",
                "claude",
                "claude-sonnet-4-5",
                "claude-sonnet-4-5",
                100,
                20,
                10,
                5,
                "0.10",
                100,
                200,
                1000,
                "proxy"
            ],
        )?;
    }

    let msg = ParsedAssistantUsage {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        cache_creation_reported: true,
        message_id: "msg_1".to_string(),
        model: "claude-sonnet-4-5".to_string(),
        input_tokens: 100,
        output_tokens: 20,
        cache_read_tokens: 10,
        cache_creation_tokens: 5,
        stop_reason: Some("end_turn".to_string()),
        timestamp: Some("1970-01-01T00:16:45Z".to_string()),
        session_id: Some("session-1".to_string()),
    };

    let outcome = {
        let conn = lock_conn!(db.conn);
        upsert_session_log_entry_on_conn(&conn, "session:msg_1", &msg, None)?
    };
    assert_eq!(outcome, SessionRowOutcome::Skipped);

    let conn = lock_conn!(db.conn);
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
        row.get(0)
    })?;
    assert_eq!(count, 1);

    Ok(())
}

#[test]
fn test_collect_jsonl_files_includes_subagents() {
    let tmp = std::env::temp_dir().join(format!("fyagent-test-{}", uuid::Uuid::new_v4()));
    let project = tmp.join("project");
    let session_dir = project.join("test-session");
    let subagents_dir = session_dir.join("subagents");
    fs::create_dir_all(&subagents_dir).unwrap();

    fs::write(project.join("main.jsonl"), "{}").unwrap();
    fs::write(subagents_dir.join("agent-abc.jsonl"), "{}").unwrap();

    let mut errors = Vec::new();
    let files = collect_jsonl_files(&tmp, &mut errors);
    assert!(errors.is_empty());
    assert_eq!(files.len(), 2);
    let paths: Vec<String> = files
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    assert!(paths.iter().any(|p| p.contains("main.jsonl")));
    assert!(paths.iter().any(|p| p.contains("agent-abc.jsonl")));

    fs::remove_dir_all(&tmp).ok();
}

#[test]
fn test_collect_jsonl_files_includes_workflow_subagents() {
    // Claude Code Workflow 把子 agent transcript 嵌在
    // 项目/SESSION_ID/subagents/workflows/wf_<ID>/ 下，比普通子 agent 深一层。
    let tmp = std::env::temp_dir().join(format!("fyagent-test-{}", uuid::Uuid::new_v4()));
    let project = tmp.join("project");
    let session_dir = project.join("test-session");
    let subagents_dir = session_dir.join("subagents");
    let wf_dir = subagents_dir.join("workflows").join("wf_test123");
    fs::create_dir_all(&wf_dir).unwrap();

    fs::write(project.join("main.jsonl"), "{}").unwrap();
    fs::write(subagents_dir.join("agent-plain.jsonl"), "{}").unwrap();
    fs::write(wf_dir.join("agent-wf.jsonl"), "{}").unwrap();
    // journal.jsonl 也会被收集，但解析时因无 assistant 行而产出 0 条
    fs::write(wf_dir.join("journal.jsonl"), "{}").unwrap();

    let mut errors = Vec::new();
    let files = collect_jsonl_files(&tmp, &mut errors);
    assert!(errors.is_empty());
    let paths: Vec<String> = files
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();

    // 主会话 + 普通子 agent + Workflow 子 agent(agent-wf + journal) = 4
    assert_eq!(files.len(), 4);
    assert!(paths.iter().any(|p| p.contains("main.jsonl")));
    assert!(paths.iter().any(|p| p.contains("agent-plain.jsonl")));
    assert!(
        paths.iter().any(|p| p.contains("agent-wf.jsonl")),
        "Workflow 子 agent transcript 必须被收集"
    );

    fs::remove_dir_all(&tmp).ok();
}

#[test]
fn source_sync_requires_a_complete_read_and_retains_last_success() -> Result<(), AppError> {
    let db = Database::memory()?;
    let mut aggregate = SessionSyncResult::default();
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("unmetered.jsonl");
    fs::write(&file, concat!("{malformed}\n", r#"{"type":"user"}"#, "\n")).unwrap();
    let file_result = sync_single_file(&db, &file, None)?;
    assert_eq!(file_result.imported, 0);
    let state = || -> Result<(bool, Option<i64>), AppError> {
        let conn = lock_conn!(db.conn);
        Ok(conn.query_row(
            "SELECT readable, last_success_at_ms FROM usage_source_sync WHERE app_type = 'claude'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    };
    merge_sync_step(
        &db,
        &mut aggregate,
        "claude",
        Ok(SessionSyncResult::default()),
    );
    assert_eq!(state()?, (false, None));
    merge_sync_step(
        &db,
        &mut aggregate,
        "claude",
        Ok(SessionSyncResult {
            files_scanned: 1,
            ..Default::default()
        }),
    );
    assert_eq!(state()?, (false, None));
    {
        let conn = lock_conn!(db.conn);
        let status: String = conn.query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type='claude'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(status, "unmetered");
    }
    merge_sync_step(
        &db,
        &mut aggregate,
        "claude",
        Ok(SessionSyncResult {
            files_scanned: 1,
            imported: 1,
            ..Default::default()
        }),
    );
    // With previously established metering, an unchanged file establishes a successful idle scan.
    merge_sync_step(
        &db,
        &mut aggregate,
        "claude",
        Ok(SessionSyncResult {
            files_scanned: 1,
            ..Default::default()
        }),
    );
    let (readable, last_success) = state()?;
    assert!(readable && last_success.is_some());
    for scan in [
        Ok(SessionSyncResult {
            files_scanned: 1,
            imported: 1,
            errors: vec!["unreadable directory".into()],
            ..Default::default()
        }),
        Ok(SessionSyncResult {
            files_scanned: 1,
            deferred_files: 1,
            ..Default::default()
        }),
        Err(AppError::Config("unreadable".into())),
        Ok(SessionSyncResult::default()),
    ] {
        merge_sync_step(&db, &mut aggregate, "claude", scan);
        assert_eq!(state()?, (false, last_success));
    }
    Ok(())
}

#[test]
fn native_cache_presence_survives_storage_and_daily_rollup() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("usage.jsonl");
    let make_line = |id: &str, usage: serde_json::Value| {
        serde_json::json!({"type":"assistant","message":{"id":id,"model":"fixture","usage":usage,"stop_reason":"end_turn"},"timestamp":"2020-01-05T12:00:00Z"}).to_string()
    };
    let unknown = make_line(
        "missing",
        serde_json::json!({"input_tokens":12,"output_tokens":1}),
    );
    let zero = make_line(
        "zero",
        serde_json::json!({"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}),
    );
    fs::write(&file, format!("{unknown}\n{zero}\n")).unwrap();
    assert_eq!(sync_single_file(&db, &file, None)?.imported, 2);
    {
        let conn = lock_conn!(db.conn);
        for (id, expected) in [("session:missing", (0, 0)), ("session:zero", (1, 1))] {
            let flags: (i64, i64) = conn.query_row("SELECT cache_read_reported, cache_creation_reported FROM proxy_request_logs WHERE request_id=?1", [id], |r| Ok((r.get(0)?,r.get(1)?)))?;
            assert_eq!(flags, expected);
        }
    }
    assert_eq!(db.rollup_and_prune(30)?, 2);
    let conn = lock_conn!(db.conn);
    let counts: (i64, i64, i64) = conn.query_row("SELECT request_count, cache_read_reported, cache_creation_reported FROM usage_daily_rollups", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    assert_eq!(counts, (2, 1, 1));
    Ok(())
}

#[test]
fn test_incremental_append_advances_byte_cursor() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("session.jsonl");

    fs::write(
        &file,
        format!(
            "{}\n{}\n",
            assistant_line("msg_a", 5),
            assistant_line("msg_b", 6)
        ),
    )
    .unwrap();
    let first = sync_with_cursor(&db, &file)?;
    assert_eq!(first.imported, 2);
    assert!(!first.incomplete_tail);
    let size_after_first = fs::metadata(&file).unwrap().len() as i64;
    assert_eq!(byte_cursor(&db, &file), Some(size_after_first));

    // 追加两行后只导入新增，游标推进到新末尾
    let mut content = fs::read(&file).unwrap();
    content.extend_from_slice(format!("{}\n", assistant_line("msg_c", 7)).as_bytes());
    fs::write(&file, &content).unwrap();
    bump_mtime(&file);
    let second = sync_with_cursor(&db, &file)?;
    assert_eq!((second.imported, second.skipped), (1, 0));
    let size_after_second = fs::metadata(&file).unwrap().len() as i64;
    assert_eq!(byte_cursor(&db, &file), Some(size_after_second));

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_complete_tail_without_newline_imports_but_holds_cursor() -> Result<(), AppError> {
    // 尾段是完整 JSON 但没有换行符：应当导入（不丢数据），但游标停在
    // 上一个完整行末尾；补全换行后重扫靠 request_id 去重不双算
    let db = Database::memory()?;
    let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("session.jsonl");

    let first_line = format!("{}\n", assistant_line("msg_a", 5));
    fs::write(
        &file,
        format!("{first_line}{}", assistant_line("msg_tail", 6)),
    )
    .unwrap();
    let first = sync_with_cursor(&db, &file)?;
    assert_eq!(first.imported, 2, "无换行的完整尾段也必须导入");
    assert!(first.incomplete_tail);
    assert_eq!(
        byte_cursor(&db, &file),
        Some(first_line.len() as i64),
        "游标不得越过未终结的尾段"
    );

    // 补全换行 + 追加新行：尾段被重扫但去重，只导入新行
    let mut content = fs::read(&file).unwrap();
    content.extend_from_slice(format!("\n{}\n", assistant_line("msg_c", 7)).as_bytes());
    fs::write(&file, &content).unwrap();
    bump_mtime(&file);
    let second = sync_with_cursor(&db, &file)?;
    assert_eq!((second.imported, second.skipped), (1, 1));
    assert!(!second.incomplete_tail);

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_partial_line_completed_later_is_not_lost() -> Result<(), AppError> {
    // 回归（行号游标的数据丢失 bug）：写入方掉在半行时，旧实现把半行
    // 计入行号游标，补全后该行因 line_offset 已计数被永久跳过。字节
    // 游标只推进到最后一个完整行，补全后必须导入
    let db = Database::memory()?;
    let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("session.jsonl");

    let first_line = format!("{}\n", assistant_line("msg_a", 5));
    let full_second = assistant_line("msg_partial", 6);
    let (head, rest) = full_second.split_at(full_second.len() / 2);
    fs::write(&file, format!("{first_line}{head}")).unwrap();
    let first = sync_with_cursor(&db, &file)?;
    assert_eq!(first.imported, 1, "半行不可解析，只导入完整行");
    assert!(first.incomplete_tail);
    assert_eq!(byte_cursor(&db, &file), Some(first_line.len() as i64));

    let mut content = fs::read(&file).unwrap();
    content.extend_from_slice(format!("{rest}\n").as_bytes());
    fs::write(&file, &content).unwrap();
    bump_mtime(&file);
    let second = sync_with_cursor(&db, &file)?;
    assert_eq!(second.imported, 1, "补全后的行必须被导入，不得因游标丢失");

    let conn = lock_conn!(db.conn);
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = 'session:msg_partial')",
        [],
        |row| row.get(0),
    )?;
    assert!(exists);
    drop(conn);

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_truncated_file_pins_cursor_at_eof_without_replay() -> Result<(), AppError> {
    // 文件被外部截断（游标超过新大小）：游标钉到当前 EOF、不重放旧
    // 区间。关键场景：明细已被 rollup_and_prune 剪掉（这里导入后删掉
    // 模拟），request_id 去重失明——若回退从头重扫，截断文件里残留的
    // msg_a 会重导并在下次 rollup 二次累加。代价（刻意）：msg_a 也
    // 不再重放，丢行优于双算
    let db = Database::memory()?;
    let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("session.jsonl");

    fs::write(
        &file,
        format!(
            "{}\n{}\n",
            assistant_line("msg_a", 5),
            assistant_line("msg_b", 6)
        ),
    )
    .unwrap();
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 2);

    // 模拟 rollup 剪掉明细
    {
        let conn = lock_conn!(db.conn);
        conn.execute("DELETE FROM proxy_request_logs", [])?;
    }

    fs::write(&file, format!("{}\n", assistant_line("msg_a", 5))).unwrap();
    bump_mtime(&file);
    let rescan = sync_with_cursor(&db, &file)?;
    assert_eq!(
        (rescan.imported, rescan.skipped),
        (0, 0),
        "截断后不重放任何旧区间"
    );
    assert_eq!(
        rescan.pinned_rewrite,
        Some("截断"),
        "永久跳过必须上报，不得静默成功"
    );
    let size = fs::metadata(&file).unwrap().len() as i64;
    assert_eq!(byte_cursor(&db, &file), Some(size), "游标钉在当前 EOF");
    {
        let conn = lock_conn!(db.conn);
        let rows: i64 =
            conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r.get(0))?;
        assert_eq!(rows, 0, "已剪明细不得被重导");
    }

    // 钉住后追加恢复正常增量
    let mut content = fs::read(&file).unwrap();
    content.extend_from_slice(format!("{}\n", assistant_line("msg_c", 7)).as_bytes());
    fs::write(&file, &content).unwrap();
    bump_mtime(&file);
    let after = sync_with_cursor(&db, &file)?;
    assert_eq!((after.imported, after.skipped), (1, 0), "追加恢复增量");

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_same_size_rewrite_detected_by_tail_fingerprint() -> Result<(), AppError> {
    // 同尺寸重写靠 size 检测不出来（游标仍在范围内），只有游标边界前
    // 的尾部指纹能发现。检出后同样钉 EOF 不重放：重写内容里可能混着
    // 已剪的旧事件，从旧偏移切入或回头重扫都会双算
    let db = Database::memory()?;
    let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("session.jsonl");

    fs::write(&file, format!("{}\n", assistant_line("msg_a", 5))).unwrap();
    assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
    let original_size = fs::metadata(&file).unwrap().len() as i64;

    // 等长不同内容的重写（msg_x 与 msg_a 同字节数）
    fs::write(&file, format!("{}\n", assistant_line("msg_x", 5))).unwrap();
    bump_mtime(&file);
    assert_eq!(
        fs::metadata(&file).unwrap().len() as i64,
        original_size,
        "前置条件：重写后文件大小不变"
    );
    let rescan = sync_with_cursor(&db, &file)?;
    assert_eq!(
        (rescan.imported, rescan.skipped),
        (0, 0),
        "指纹失配后不重放重写内容"
    );
    assert_eq!(
        rescan.pinned_rewrite,
        Some("重写"),
        "永久跳过必须上报，不得静默成功"
    );
    {
        let conn = lock_conn!(db.conn);
        let msg_x_rows: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = ?1",
            rusqlite::params![format!(
                "{}msg_x",
                crate::proxy::usage::parser::SESSION_REQUEST_ID_PREFIX
            )],
            |row| row.get(0),
        )?;
        assert_eq!(msg_x_rows, 0, "重写内容不得入库");
    }
    assert_eq!(byte_cursor(&db, &file), Some(original_size));

    // 指纹已按新内容更新：之后的追加恢复正常增量
    let mut content = fs::read(&file).unwrap();
    content.extend_from_slice(format!("{}\n", assistant_line("msg_c", 7)).as_bytes());
    fs::write(&file, &content).unwrap();
    bump_mtime(&file);
    let after = sync_with_cursor(&db, &file)?;
    assert_eq!((after.imported, after.skipped), (1, 0), "追加恢复增量");

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_legacy_line_cursor_converts_without_reimport() -> Result<(), AppError> {
    // 升级路径：存量行只有行号游标（last_byte_offset 为 NULL）→ 按行号
    // 跳过前 L 行转换为字节位置，只导入其后的新行。关键场景：msg_a 的
    // 明细行已被 rollup_and_prune 剪掉（这里刻意不预插），request_id
    // 去重对它失明——若退化为全量重读，msg_a 会被重导并在下次 rollup
    // 时二次累加
    let db = Database::memory()?;
    let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("session.jsonl");
    let file_path_str = file.to_string_lossy().to_string();

    fs::write(
        &file,
        format!(
            "{}\n{}\n",
            assistant_line("msg_a", 5),
            assistant_line("msg_b", 6)
        ),
    )
    .unwrap();

    // 旧版本游标：行号=1（msg_a 旧代码导入过、明细已剪），无字节游标，mtime 旧值
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, 1, 1, 1)",
                rusqlite::params![file_path_str],
            )?;
    }

    let result = sync_with_cursor(&db, &file)?;
    assert_eq!(
        (result.imported, result.skipped),
        (1, 0),
        "只导入行号游标之后的 msg_b，已剪的 msg_a 不重导"
    );
    let conn = lock_conn!(db.conn);
    let msg_a_rows: i64 = conn.query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = ?1",
        rusqlite::params![format!(
            "{}msg_a",
            crate::proxy::usage::parser::SESSION_REQUEST_ID_PREFIX
        )],
        |row| row.get(0),
    )?;
    drop(conn);
    assert_eq!(msg_a_rows, 0, "msg_a 不得被重导");
    let size = fs::metadata(&file).unwrap().len() as i64;
    assert_eq!(byte_cursor(&db, &file), Some(size), "转换后写入字节游标");

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_legacy_line_cursor_beyond_eof_imports_nothing() -> Result<(), AppError> {
    // 行号游标超过文件行数（截断/重写后变短）：转换停在 EOF，不导入
    // 任何行——等价旧行号游标对截断文件的"新内容行号偏小被跳过"语义
    let db = Database::memory()?;
    let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("session.jsonl");
    let file_path_str = file.to_string_lossy().to_string();

    fs::write(&file, format!("{}\n", assistant_line("msg_a", 5))).unwrap();
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, 1, 5, 1)",
                rusqlite::params![file_path_str],
            )?;
    }

    let result = sync_with_cursor(&db, &file)?;
    assert_eq!((result.imported, result.skipped), (0, 0));
    let size = fs::metadata(&file).unwrap().len() as i64;
    assert_eq!(byte_cursor(&db, &file), Some(size), "游标停在 EOF");

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_sync_imports_billable_message_without_stop_reason() -> Result<(), AppError> {
    // 回归：stop_reason 缺失但有真实 cache/input 成本的 message（Workflow /
    // 子 agent 常见的「只有 message_start 快照、没写最终块」形态）必须被计入，
    // 不能因缺 stop_reason 或 output==0 而整条丢弃；全 0 token 的占位行仍应跳过。
    let db = Database::memory()?;
    let tmp = std::env::temp_dir().join(format!("fyagent-test-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("agent-wf.jsonl");

    // 第一行：无 stop_reason、output=1，但 cache_read/cache_creation 很大 → 应导入
    // 第二行：全部 token 为 0 → 应跳过（无计费意义）
    let billable = r#"{"type":"assistant","message":{"id":"msg_nostop","model":"claude-opus-4-8","usage":{"input_tokens":2,"output_tokens":1,"cache_read_input_tokens":48719,"cache_creation_input_tokens":2061}},"timestamp":"2026-06-07T13:01:23Z","sessionId":"session-wf"}"#;
    let empty = r#"{"type":"assistant","message":{"id":"msg_empty","model":"claude-opus-4-8","usage":{"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}},"timestamp":"2026-06-07T13:01:24Z","sessionId":"session-wf"}"#;
    fs::write(&file, format!("{billable}\n{empty}\n")).unwrap();

    let file_sync = sync_single_file(&db, &file, None)?;
    assert_eq!(
        file_sync.imported, 1,
        "有 cache 成本但无 stop_reason 的 message 必须被导入"
    );

    let conn = lock_conn!(db.conn);
    let cache_read: i64 = conn.query_row(
        "SELECT cache_read_tokens FROM proxy_request_logs WHERE request_id = 'session:msg_nostop'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(cache_read, 48719, "cache_read 必须被完整记录");
    let empty_exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = 'session:msg_empty')",
        [],
        |row| row.get(0),
    )?;
    assert!(!empty_exists, "全 0 token 的 message 应被跳过");
    drop(conn);

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}

#[test]
fn test_latency_spans_from_tool_result_to_last_block() -> Result<(), AppError> {
    let db = Database::memory()?;
    let (tmp, file) = temp_session_file();
    let lines = [
        // 起点：工具结果
        chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
        chain_line("attachment", 2, Some(1), "2026-06-07T13:00:00.003Z"),
        // 回复开始后才补记的 attachment，时间戳比第一块还晚，不能当起点
        chain_line("attachment", 3, Some(2), "2026-06-07T13:00:05.001Z"),
        assistant_block("msg_t", 4, 3, 0, "2026-06-07T13:00:05.000Z"),
        assistant_block("msg_t", 5, 4, 1, "2026-06-07T13:00:07.000Z"),
        // 并行工具调用：前一个工具的结果插在同一条回复的两块中间
        chain_line("user", 6, Some(5), "2026-06-07T13:00:08.000Z"),
        assistant_block("msg_t", 7, 6, 2, "2026-06-07T13:00:12.500Z"),
    ];
    fs::write(&file, lines.join("\n") + "\n").unwrap();

    let file_sync = sync_single_file(&db, &file, None)?;
    assert_eq!(file_sync.imported, 1);
    assert_eq!(latency_of(&db, "msg_t"), 12_500);

    fs::remove_dir_all(&tmp).ok();
    Ok(())
}
