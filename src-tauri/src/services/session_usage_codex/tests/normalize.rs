#![cfg(test)]
use super::*;

#[test]
fn reset_codex_usage_only_removes_codex_rows_and_structural_cursors() -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let wide_dir = temp.path();
    let current_codex = rollout_path(&wide_dir.join("sessions"), CHILD_A_ID);
    let legacy_codex = format!("C:\\old-codex\\archived_sessions\\rollout-old-{CHILD_B_ID}.jsonl");
    let gemini_cursor = wide_dir.join("gemini/sessions/session-123.json");
    let claude_cursor = wide_dir.join(format!("projects/rollout-{PARENT_ID}.jsonl"));

    {
        let conn = lock_conn!(db.conn);
        conn.execute_batch(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, input_tokens,
                    output_tokens, cache_read_tokens, latency_ms, status_code,
                    created_at, data_source
                 ) VALUES
                    ('codex-row', '_codex_session', 'codex', 'gpt', 1, 1, 0, 0, 200, 1, 'codex_session'),
                    ('gemini-row', '_gemini_session', 'gemini', 'gemini', 1, 1, 0, 0, 200, 1, 'gemini_session');
                 INSERT INTO usage_daily_rollups (date, app_type, provider_id, model)
                 VALUES
                    ('2026-07-10', 'codex', '_codex_session', 'gpt'),
                    ('2026-07-10', 'gemini', '_gemini_session', 'gemini');",
            )?;
        for path in [
            current_codex.to_string_lossy().to_string(),
            legacy_codex,
            gemini_cursor.to_string_lossy().to_string(),
            claude_cursor.to_string_lossy().to_string(),
        ] {
            conn.execute(
                "INSERT INTO session_log_sync
                     (file_path, last_modified, last_line_offset, last_synced_at)
                     VALUES (?1, 1, 1, 1)",
                [path],
            )?;
        }

        reset_codex_usage_on_conn(&conn, wide_dir)?;
        let codex_rows: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'codex_session'",
            [],
            |row| row.get(0),
        )?;
        let gemini_rows: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'gemini_session'",
            [],
            |row| row.get(0),
        )?;
        let codex_rollups: i64 = conn.query_row(
            "SELECT COUNT(*) FROM usage_daily_rollups WHERE provider_id = '_codex_session'",
            [],
            |row| row.get(0),
        )?;
        let remaining_cursors: i64 =
            conn.query_row("SELECT COUNT(*) FROM session_log_sync", [], |row| {
                row.get(0)
            })?;
        assert_eq!((codex_rows, gemini_rows, codex_rollups), (0, 1, 0));
        assert_eq!(remaining_cursors, 2);
    }
    Ok(())
}

#[test]
fn test_expected_deferred_emission_policy_is_silent() {
    for reason in [
        PendingReason::MissingParent,
        PendingReason::ParentTimelineNotCaughtUp,
        PendingReason::StableForkGap,
    ] {
        assert_eq!(
            decide_per_file_diagnostic(reason, false),
            PerFileDiagnostic::Silent
        );
        assert_eq!(
            decide_per_file_diagnostic(reason, true),
            PerFileDiagnostic::Silent
        );
    }
    assert_eq!(
        decide_per_file_diagnostic(PendingReason::InvariantViolation, false),
        PerFileDiagnostic::Warn
    );
    assert_eq!(
        decide_per_file_diagnostic(PendingReason::InvariantViolation, true),
        PerFileDiagnostic::Silent
    );
    assert_eq!(
        decide_per_file_diagnostic(PendingReason::MalformedTimeline, false),
        PerFileDiagnostic::Warn
    );
    assert_eq!(
        decide_per_file_diagnostic(PendingReason::DatabaseFailure, false),
        PerFileDiagnostic::Error
    );
    assert!(!should_emit_sync_info(0));
    assert!(should_emit_sync_info(1));
    assert!(expected_deferred_debug_line(ExpectedDeferredCounts::default()).is_none());
    let line = expected_deferred_debug_line(ExpectedDeferredCounts {
        missing_parent: 1,
        catching_up: 2,
        stable_gap: 3,
    })
    .expect("debug aggregate");
    assert_eq!(
        line,
        "[CODEX-SYNC] deferred missing_parent=1 catching_up=2 stable_gap=3 total=6"
    );
    assert!(!line.contains("rollout-"));
    assert!(!line.contains('/'));
}

#[test]
#[serial_test::serial]
fn test_debug_aggregate_emits_at_most_one_line_per_pass() {
    clear_codex_replay_caches();
    let result = SessionSyncResult {
        imported: 0,
        skipped: 0,
        files_scanned: 4,
        suspected_duplicates: 0,
        deferred_files: 6,
        errors: vec![],
    };
    let counts = ExpectedDeferredCounts {
        missing_parent: 1,
        catching_up: 2,
        stable_gap: 3,
    };
    for _ in 0..120 {
        emit_codex_sync_logs_with(&result, counts, true);
    }
    let logs = recorded_sync_logs();
    assert_eq!(aggregate_debug_count(&logs), 120);
    assert_eq!(per_file_warn_count(&logs), 0);
    assert_eq!(sync_info_count(&logs), 0);
    assert!(!logs_contain_sensitive_text(&logs));
}

#[test]
#[serial_test::serial]
fn test_unchanged_fork_gap_stays_silent_across_120_passes() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let sessions = temp.path().join(".codex/sessions/2026/07/10");
    fs::create_dir_all(&sessions).unwrap();
    let (parent, child) = parent_behind_files(&sessions);
    let _home = TestHomeGuard::set(temp.path());
    let _ = sync_test_file(&db, &parent, &[&parent, &child])?;
    let _ = take_recorded_sync_logs();

    for _ in 0..120 {
        let result = sync_codex_usage(&db)?;
        assert_eq!(result.imported, 0);
        assert!(result.deferred_files >= 1);
    }

    let logs = recorded_sync_logs();
    assert_eq!(per_file_warn_count(&logs), 0);
    assert_eq!(sync_info_count(&logs), 0);
    assert_eq!(parent_signature_lookup_count(), 1);
    assert_eq!(
        pending_reason_for(&child),
        Some(PendingReason::StableForkGap)
    );
    assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));
    assert_eq!(usage_count(&db)?, 1);
    let conn = lock_conn!(db.conn);
    let child_rows: i64 = conn.query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id LIKE ?1",
        [format!("%{CHILD_A_ID}%")],
        |row| row.get(0),
    )?;
    drop(conn);
    assert_eq!(child_rows, 0);
    assert!(!logs_contain_sensitive_text(&logs));
    assert!(parent.exists());
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_parent_catch_up_recovers_child_usage_exactly_once() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let incremental = Database::memory()?;
    let rebuild = Database::memory()?;
    let temp = tempdir().unwrap();
    let (parent, child) = parent_behind_files(temp.path());

    let deferred = sync_test_file(&incremental, &child, &[&parent, &child])?;
    assert!(deferred.deferred);
    assert_eq!(deferred.imported, 0);
    assert_eq!(
        get_sync_state(&incremental, &child.to_string_lossy())?,
        (0, 0)
    );

    catch_up_parent(&parent);
    let recovered = sync_test_file(&incremental, &child, &[&parent, &child])?;
    assert_eq!((recovered.imported, recovered.deferred), (1, false));
    let second = sync_test_file(&incremental, &child, &[&parent, &child])?;
    assert_eq!((second.imported, second.deferred), (0, false));
    assert_eq!(usage_count(&incremental)?, 1);

    clear_codex_replay_caches();
    let rebuilt = sync_test_file(&rebuild, &child, &[&parent, &child])?;
    assert_eq!((rebuilt.imported, rebuilt.deferred), (1, false));
    assert_eq!(usage_count(&rebuild)?, usage_count(&incremental)?);
    assert_eq!(per_file_warn_count(&recorded_sync_logs()), 0);
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_stable_gap_skips_reparse_until_fingerprint_changes() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let (parent, child) = parent_behind_files(temp.path());

    let first = sync_test_file(&db, &child, &[&parent, &child])?;
    assert!(first.deferred);
    assert_eq!(parent_signature_lookup_count(), 1);
    let held = sync_test_file(&db, &child, &[&parent, &child])?;
    assert!(held.deferred);
    assert_eq!(
        pending_reason_for(&child),
        Some(PendingReason::StableForkGap)
    );
    assert_eq!(parent_signature_lookup_count(), 1);

    grow_parent_still_behind(&parent);
    let reevaluated = sync_test_file(&db, &child, &[&parent, &child])?;
    assert!(reevaluated.deferred);
    assert_eq!(
        pending_reason_for(&child),
        Some(PendingReason::ParentTimelineNotCaughtUp)
    );
    assert_eq!(parent_signature_lookup_count(), 2);
    assert_eq!(per_file_warn_count(&recorded_sync_logs()), 0);
    assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_true_corruption_warns_once_until_evidence_changes() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let child = rollout_path(temp.path(), CHILD_A_ID);
    write_jsonl(
        &child,
        &[
            session_meta_at(
                CHILD_A_ID,
                Some(PARENT_ID),
                Some(CHILD_B_ID),
                "2026-07-10T03:00:05Z",
            ),
            token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
        ],
    );

    for _ in 0..8 {
        let result = sync_test_file(&db, &child, &[&child])?;
        assert!(result.deferred);
    }
    assert_eq!(per_file_warn_count(&recorded_sync_logs()), 1);
    assert_eq!(
        pending_reason_for(&child),
        Some(PendingReason::InvariantViolation)
    );

    std::thread::sleep(std::time::Duration::from_millis(2));
    write_jsonl(
        &child,
        &[
            session_meta_at(
                CHILD_A_ID,
                Some(PARENT_ID),
                Some(CHILD_B_ID),
                "2026-07-10T03:00:05Z",
            ),
            token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
            token_count_at(180, 70, 20, "2026-07-10T03:00:07Z"),
        ],
    );
    let changed = sync_test_file(&db, &child, &[&child])?;
    assert!(changed.deferred);
    assert_eq!(per_file_warn_count(&recorded_sync_logs()), 2);
    assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));
    let logs = recorded_sync_logs();
    assert!(!logs_contain_sensitive_text(&logs));
    for log in &logs {
        if let RecordedSyncLog::PerFileWarn {
            fingerprint,
            reason,
        } = log
        {
            assert_eq!(fingerprint.len(), 8);
            assert!(fingerprint.chars().all(|ch| ch.is_ascii_hexdigit()));
            assert_eq!(*reason, PendingReason::InvariantViolation);
        }
    }
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_restart_first_pass_does_not_restore_expected_warn_storm() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let (parent, child) = parent_behind_files(temp.path());

    let first = sync_test_file(&db, &child, &[&parent, &child])?;
    assert!(first.deferred);
    assert_eq!(per_file_warn_count(&recorded_sync_logs()), 0);

    clear_codex_replay_caches();
    let restarted = sync_test_file(&db, &child, &[&parent, &child])?;
    assert!(restarted.deferred);
    assert_eq!(per_file_warn_count(&recorded_sync_logs()), 0);
    assert_eq!(sync_info_count(&recorded_sync_logs()), 0);
    Ok(())
}

// ── 模型名归一化测试 ──

#[test]
fn test_normalize_codex_model_lowercase() {
    assert_eq!(normalize_codex_model("GLM-4.6"), "glm-4.6");
    assert_eq!(normalize_codex_model("DeepSeek-Chat"), "deepseek-chat");
    assert_eq!(normalize_codex_model("GPT-5.4"), "gpt-5.4");
}

#[test]
fn test_normalize_codex_model_strip_prefix() {
    assert_eq!(normalize_codex_model("openai/gpt-5.4"), "gpt-5.4");
    assert_eq!(
        normalize_codex_model("azure/gpt-5.2-codex"),
        "gpt-5.2-codex"
    );
    assert_eq!(normalize_codex_model("OPENAI/GPT-5.4"), "gpt-5.4");
}

#[test]
fn test_normalize_codex_model_strip_iso_date() {
    assert_eq!(normalize_codex_model("gpt-5.4-2026-03-05"), "gpt-5.4");
    assert_eq!(
        normalize_codex_model("gpt-5.4-pro-2026-03-05"),
        "gpt-5.4-pro"
    );
}

#[test]
fn test_normalize_codex_model_strip_compact_date() {
    assert_eq!(normalize_codex_model("gpt-5.4-20260305"), "gpt-5.4");
    assert_eq!(
        normalize_codex_model("claude-opus-4-6-20260206"),
        "claude-opus-4-6"
    );
}

#[test]
fn test_normalize_codex_model_no_change() {
    assert_eq!(normalize_codex_model("gpt-5.4"), "gpt-5.4");
    assert_eq!(normalize_codex_model("gpt-5.2-codex"), "gpt-5.2-codex");
    assert_eq!(normalize_codex_model("o3"), "o3");
    assert_eq!(normalize_codex_model("deepseek-chat"), "deepseek-chat");
}

#[test]
fn test_normalize_codex_model_combined() {
    // prefix + uppercase + ISO date
    assert_eq!(
        normalize_codex_model("openai/GPT-5.4-2026-03-05"),
        "gpt-5.4"
    );
    // prefix + compact date
    assert_eq!(normalize_codex_model("openai/gpt-5.4-20260305"), "gpt-5.4");
}

#[test]
fn test_cached_clamped_to_input() {
    // cached > input 的异常场景应被 min() 钳制
    let prev = Some(CumulativeTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 100,
        cached_input: 0,
        output: 50,
    });
    let current = CumulativeTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 110,       // delta = 10
        cached_input: 80, // delta = 80（异常：大于 input delta）
        output: 60,
    };
    let delta = compute_delta(&prev, &current);
    // 钳制前：cached_input = 80, input = 10
    assert_eq!(delta.cached_input, 80);
    assert_eq!(delta.input, 10);
    // 实际钳制在调用侧：delta.cached_input.min(delta.input)
    let clamped = delta.cached_input.min(delta.input);
    assert_eq!(clamped, 10);
}

/// 真实语料回放验收 harness（仅手动运行，勿在 CI 跑）。
///
/// 把真实 `~/.codex/sessions` 语料在内存库上做一次全量重导，输出计时与
/// 结果快照。用于性能改动的行为等价验证：改动前后各跑一次，两侧
/// `CODEX_REPLAY_OUT` 文件必须逐字节相同。
///
/// ```bash
/// CODEX_REPLAY_OUT=/tmp/replay.tsv \
///   cargo test --release replay_real_codex_corpus -- --ignored --nocapture
/// ```
#[test]
#[ignore]
#[serial_test::serial]
fn replay_real_codex_corpus() -> Result<(), AppError> {
    let Some(real_home) = dirs::home_dir() else {
        eprintln!("[REPLAY] no home dir, skipping");
        return Ok(());
    };
    let real_sessions = real_home.join(".codex").join("sessions");
    if !real_sessions.is_dir() {
        eprintln!("[REPLAY] {} not found, skipping", real_sessions.display());
        return Ok(());
    }

    // 临时 HOME 里只放一个指向真实语料的只读 symlink，避免测试
    // 触碰真实 ~/.fyagent / ~/.codex 下的任何其他内容。
    let temp = tempfile::tempdir().expect("create temp home");
    fs::create_dir_all(temp.path().join(".codex")).expect("mkdir .codex");
    #[cfg(target_os = "macos")]
    std::os::unix::fs::symlink(&real_sessions, temp.path().join(".codex").join("sessions"))
        .expect("symlink sessions");
    let _test_home_guard = TestHomeGuard::set(temp.path());

    clear_codex_replay_caches();
    // CODEX_REPLAY_DISK=1 时用临时 HOME 下的磁盘库：逐行 autocommit 的
    // 主要成本是磁盘 journal fsync，内存库测不出真实写库开销。
    let db = if std::env::var("CODEX_REPLAY_DISK").is_ok() {
        Database::init()?
    } else {
        Database::memory()?
    };
    let start = std::time::Instant::now();
    let result = sync_codex_usage(&db)?;
    let full_elapsed = start.elapsed();
    eprintln!(
            "[REPLAY] full reimport: imported={} skipped={} suspected_dup={} deferred={} files={} errors={} elapsed={:.2?}",
            result.imported,
            result.skipped,
            result.suspected_duplicates,
            result.deferred_files,
            result.files_scanned,
            result.errors.len(),
            full_elapsed
        );

    let start = std::time::Instant::now();
    let steady = sync_codex_usage(&db)?;
    eprintln!(
        "[REPLAY] steady pass: imported={} deferred={} elapsed={:.2?}",
        steady.imported,
        steady.deferred_files,
        start.elapsed()
    );

    if let Ok(out_path) = std::env::var("CODEX_REPLAY_OUT") {
        use std::io::Write;
        let conn = lock_conn!(db.conn);
        let mut stmt = conn
            .prepare(
                "SELECT request_id, model, request_model, input_tokens, output_tokens,
                            cache_read_tokens, cache_creation_tokens,
                            input_cost_usd, output_cost_usd, cache_read_cost_usd,
                            cache_creation_cost_usd, total_cost_usd,
                            session_id, provider_id, provider_type, status_code,
                            is_streaming, cost_multiplier, created_at, data_source
                     FROM proxy_request_logs
                     WHERE data_source = 'codex_session'
                     ORDER BY request_id",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                let mut fields = Vec::with_capacity(20);
                for idx in 0..20 {
                    fields.push(match row.get_ref(idx)? {
                        rusqlite::types::ValueRef::Null => "NULL".to_string(),
                        rusqlite::types::ValueRef::Integer(v) => v.to_string(),
                        rusqlite::types::ValueRef::Real(v) => v.to_string(),
                        rusqlite::types::ValueRef::Text(v) => {
                            String::from_utf8_lossy(v).into_owned()
                        }
                        rusqlite::types::ValueRef::Blob(v) => format!("blob:{}", v.len()),
                    });
                }
                Ok(fields.join("\t"))
            })
            .map_err(|e| AppError::Database(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))?;
        let mut out = fs::File::create(&out_path).expect("create replay out file");
        for line in &rows {
            writeln!(out, "{line}").expect("write replay row");
        }
        eprintln!("[REPLAY] wrote {} rows to {out_path}", rows.len());
    }

    Ok(())
}

#[test]
fn test_latency_ends_at_usage_record_not_at_delayed_token_count() -> Result<(), AppError> {
    let lines = vec![
        raw_line(
            "2026-10-02T03:00:00.000Z",
            "turn_context",
            r#"{"model":"gpt-5"}"#,
        ),
        raw_item("2026-10-02T03:00:01.000Z", USER_MESSAGE),
        raw_item("2026-10-02T03:00:05.000Z", REASONING),
        raw_item("2026-10-02T03:00:09.000Z", TOOL_CALL),
        // 响应在这里结束；token_count 要等工具跑完才写
        raw_line(
            "2026-10-02T03:00:09.500Z",
            "token_usage_record",
            &format!(r#"{{"turn_id":"t1","usage":{}}}"#, raw_usage(100, 600)),
        ),
        raw_item("2026-10-02T03:00:20.000Z", TOOL_OUTPUT),
        raw_token_count("2026-10-02T03:00:20.001Z", (100, 600), (100, 600)),
        // 第二次请求：用量记录对不上这次请求，不采信，退回 token_count 的时刻
        raw_item("2026-10-02T03:00:25.000Z", REASONING),
        raw_item("2026-10-02T03:00:30.000Z", ASSISTANT_MESSAGE),
        raw_line(
            "2026-10-02T03:00:30.200Z",
            "token_usage_record",
            &format!(r#"{{"turn_id":"other","usage":{}}}"#, raw_usage(1, 999)),
        ),
        raw_token_count("2026-10-02T03:00:30.300Z", (300, 1300), (200, 700)),
    ];

    assert_eq!(parsed_latencies(&lines), vec![Some(8_500), Some(10_299)]);

    // 估出来的耗时要落进库里
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    let mut contents = session_meta(PARENT_ID).to_string();
    contents.push('\n');
    contents.push_str(&(lines.join("\n") + "\n"));
    fs::write(&file, contents).unwrap();
    let db = Database::memory()?;
    sync_test_file(&db, &file, &[&file])?;
    let conn = lock_conn!(db.conn);
    let mut stmt = conn
        .prepare("SELECT latency_ms FROM proxy_request_logs ORDER BY request_id")
        .unwrap();
    let stored: Vec<i64> = stmt
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    assert_eq!(stored, vec![8_500, 10_299]);
    Ok(())
}

#[test]
fn test_latency_without_usage_record_stops_before_tool_execution() {
    let lines = vec![
        raw_item("2026-08-03T03:00:01.000Z", USER_MESSAGE),
        raw_item("2026-08-03T03:00:06.000Z", TOOL_CALL),
        // 工具跑了 10 秒，token_count 紧跟着工具结果写出
        raw_item("2026-08-03T03:00:16.000Z", TOOL_OUTPUT),
        raw_token_count("2026-08-03T03:00:16.001Z", (100, 600), (100, 600)),
        // 限额刷新时重发的快照不是一次请求，不能把下一次请求的起点往后挪
        raw_token_count("2026-08-03T03:00:17.000Z", (100, 600), (100, 600)),
        raw_item("2026-08-03T03:00:20.000Z", REASONING),
        raw_item("2026-08-03T03:00:22.000Z", ASSISTANT_MESSAGE),
        raw_token_count("2026-08-03T03:00:22.100Z", (300, 1300), (200, 700)),
    ];

    assert_eq!(parsed_latencies(&lines), vec![Some(5_000), Some(6_099)]);
}

#[test]
fn test_latency_ignores_items_written_after_their_token_count() {
    // 2025 年的布局：输出项和工具结果补写在它们那次响应的 token_count 之后
    let lines = vec![
        raw_item("2025-10-30T08:00:01.000Z", USER_MESSAGE),
        raw_token_count("2025-10-30T08:00:08.000Z", (100, 600), (100, 600)),
        raw_item("2025-10-30T08:00:08.000Z", REASONING),
        raw_item("2025-10-30T08:00:08.001Z", TOOL_CALL),
        raw_item("2025-10-30T08:00:08.001Z", TOOL_OUTPUT),
        raw_line(
            "2025-10-30T08:00:08.002Z",
            "turn_context",
            r#"{"model":"gpt-5"}"#,
        ),
        // 用户隔了一分多钟才发下一条消息，这段空闲不算进请求耗时
        raw_item("2025-10-30T08:01:40.000Z", USER_MESSAGE),
        raw_token_count("2025-10-30T08:01:50.000Z", (300, 1300), (200, 700)),
    ];

    assert_eq!(parsed_latencies(&lines), vec![Some(7_000), Some(10_000)]);
}

#[test]
fn test_timing_line_is_classified_from_the_line_head() {
    let long_output = format!(
        r#"{{"type":"function_call_output","call_id":"c1","output":"{}"}}"#,
        "x".repeat(4 * LINE_HEAD_BYTES)
    );
    assert_eq!(
        classify_timing_line(&raw_item("2026-10-02T03:00:00.250Z", &long_output)),
        Some((1_790_910_000_250, TimingLine::ToolOutput))
    );
    // 正文里出现的字样不影响判断：种类只看信封上的 type
    let quoted = r#"{"type":"message","role":"user","content":"\"type\":\"token_usage_record\""}"#;
    assert_eq!(
        classify_timing_line(&raw_item("2026-10-02T03:00:00.250Z", quoted)).map(|line| line.1),
        Some(TimingLine::Boundary)
    );
    assert_eq!(
        classify_timing_line(&raw_line(
            "2026-10-02T03:00:00.250Z",
            "event_msg",
            r#"{"type":"task_started"}"#
        ))
        .map(|line| line.1),
        Some(TimingLine::TurnReset)
    );
    assert_eq!(
        classify_timing_line(&raw_line(
            "2026-10-02T03:00:00.250Z",
            "event_msg",
            r#"{"type":"item_completed"}"#
        )),
        None
    );
}

#[test]
fn test_latency_does_not_inherit_the_start_of_an_aborted_request() {
    const DEVELOPER_MESSAGE: &str = r#"{"type":"message","role":"developer","content":[]}"#;
    let lines = vec![
        raw_item("2026-10-02T03:00:01.000Z", USER_MESSAGE),
        // 这次请求出了一段思考就被用户中断，等不到 token_count
        raw_item("2026-10-02T03:00:10.000Z", REASONING),
        raw_line(
            "2026-10-02T03:00:20.000Z",
            "event_msg",
            r#"{"type":"turn_aborted","reason":"interrupted"}"#,
        ),
        raw_line(
            "2026-10-02T03:02:00.000Z",
            "event_msg",
            r#"{"type":"task_started"}"#,
        ),
        raw_item("2026-10-02T03:02:00.010Z", USER_MESSAGE),
        raw_item("2026-10-02T03:02:20.000Z", REASONING),
        raw_item("2026-10-02T03:02:30.000Z", ASSISTANT_MESSAGE),
        raw_token_count("2026-10-02T03:02:30.100Z", (100, 600), (100, 600)),
        // 响应中途插进来的 developer 消息不是新一轮，起点不动
        raw_item("2026-10-02T03:02:35.000Z", REASONING),
        raw_item("2026-10-02T03:02:36.000Z", DEVELOPER_MESSAGE),
        raw_item("2026-10-02T03:02:40.000Z", ASSISTANT_MESSAGE),
        raw_token_count("2026-10-02T03:02:40.200Z", (300, 1300), (200, 700)),
    ];

    assert_eq!(parsed_latencies(&lines), vec![Some(30_090), Some(10_100)]);
}

#[test]
fn test_update_high_water_preserves_reported_flags_on_out_of_order_snapshots() {
    let mut high_water = CumulativeTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 500,
        cached_input: 200,
        output: 100,
    };
    let partial_earlier = CumulativeTokens {
        input_reported: true,
        output_reported: false,
        cache_read_reported: false,
        input: 400,
        cached_input: 0,
        output: 0,
    };
    update_high_water(&mut high_water, &partial_earlier);
    assert!(high_water.input_reported);
    assert!(high_water.output_reported);
    assert!(high_water.cache_read_reported);
    assert_eq!(high_water.input, 500);
    assert_eq!(high_water.cached_input, 200);
    assert_eq!(high_water.output, 100);
}
