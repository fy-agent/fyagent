#![cfg(test)]
use super::*;

#[test]
fn test_parse_cumulative_tokens_valid() {
    let json: serde_json::Value = serde_json::json!({
        "input_tokens": 17934,
        "cached_input_tokens": 9600,
        "output_tokens": 454,
        "reasoning_output_tokens": 233,
        "total_tokens": 18388
    });
    let tokens = parse_cumulative_tokens(&json).unwrap();
    assert_eq!(tokens.input, 17934);
    assert_eq!(tokens.cached_input, 9600);
    assert_eq!(tokens.output, 454);
}

#[test]
fn test_parse_cumulative_tokens_null() {
    let json = serde_json::Value::Null;
    assert!(parse_cumulative_tokens(&json).is_none());
}

#[test]
fn test_parse_cumulative_tokens_rejects_empty_object_but_accepts_explicit_zero() {
    assert!(parse_cumulative_tokens(&serde_json::json!({})).is_none());

    let tokens = parse_cumulative_tokens(&serde_json::json!({ "input_tokens": 0 }))
        .expect("an explicit zero is valid usage");
    assert_eq!(tokens.input, 0);
    assert_eq!(tokens.cached_input, 0);
    assert_eq!(tokens.output, 0);
}

#[test]
fn test_parse_cumulative_tokens_alt_field_names() {
    // 某些版本可能使用 cache_read_input_tokens 而非 cached_input_tokens
    let json: serde_json::Value = serde_json::json!({
        "input_tokens": 1000,
        "cache_read_input_tokens": 500,
        "output_tokens": 200
    });
    let tokens = parse_cumulative_tokens(&json).unwrap();
    assert_eq!(tokens.cached_input, 500);
}

#[test]
fn test_collect_codex_session_files_nonexistent() {
    let temp = tempdir().expect("create isolated session root");
    let files = collect_codex_session_files(&temp.path().join("missing"));
    assert!(files.is_empty());
}

#[test]
#[serial_test::serial]
fn test_thread_spawn_parent_strips_replay_and_keeps_live_usage() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    let child = rollout_path(temp.path(), CHILD_A_ID);
    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(1_000, 900, 100, "2026-07-10T03:00:01Z"),
            turn_context_at("2026-07-10T03:00:10Z"),
        ],
    );
    write_jsonl(
        &child,
        &[
            session_meta_at(CHILD_A_ID, None, Some(PARENT_ID), "2026-07-10T03:00:05Z"),
            turn_context(),
            token_count_at(1_000, 900, 100, "2026-07-10T03:00:06Z"),
            token_count_at(1_300, 1_050, 150, "2026-07-10T03:00:07Z"),
        ],
    );

    let result = sync_test_file(&db, &child, &[&parent, &child])?;
    assert_eq!(
        (result.imported, result.skipped, result.deferred),
        (1, 1, false)
    );

    let conn = lock_conn!(db.conn);
    let usage: (i64, i64, i64) = conn.query_row(
        "SELECT input_tokens, cache_read_tokens, output_tokens
             FROM proxy_request_logs WHERE request_id = ?1",
        [format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{CHILD_A_ID}:2")],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(usage, (300, 150, 50));
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_poisoned_replay_cache_does_not_deadlock_parented_sync() -> Result<(), AppError> {
    clear_codex_replay_caches();
    // 模拟持锁断言失败把缓存锁弄中毒。
    let _ = std::thread::spawn(|| {
        let _guard = replay_caches().lock().unwrap();
        panic!("poison the replay cache");
    })
    .join();
    assert!(replay_caches().is_poisoned());

    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    let child = rollout_path(temp.path(), CHILD_A_ID);
    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(1_000, 900, 100, "2026-07-10T03:00:01Z"),
            turn_context_at("2026-07-10T03:00:10Z"),
        ],
    );
    write_jsonl(
        &child,
        &[
            session_meta_at(CHILD_A_ID, None, Some(PARENT_ID), "2026-07-10T03:00:05Z"),
            turn_context(),
            token_count_at(1_000, 900, 100, "2026-07-10T03:00:06Z"),
            token_count_at(1_300, 1_050, 150, "2026-07-10T03:00:07Z"),
        ],
    );

    // 放到子线程里跑：一旦回归成自锁，测试按超时失败而不是挂住整个测试进程。
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = sync_test_file(&db, &child, &[&parent, &child])
            .map(|result| (result.imported, result.skipped, result.deferred));
        let _ = tx.send(result);
        drop(temp);
    });
    let result = rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("parented sync deadlocked on a poisoned replay cache")?;
    assert_eq!(result, (1, 1, false));

    clear_codex_replay_caches();
    assert!(!replay_caches().is_poisoned());
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_filtered_parent_events_use_subsequence_prefix_alignment() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    let child = rollout_path(temp.path(), CHILD_A_ID);
    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
            token_count_at(200, 100, 20, "2026-07-10T03:00:02Z"),
            token_count_at(300, 150, 30, "2026-07-10T03:00:03Z"),
            turn_context_at("2026-07-10T03:00:10Z"),
        ],
    );
    write_jsonl(
        &child,
        &[
            session_meta_at(CHILD_A_ID, Some(PARENT_ID), None, "2026-07-10T03:00:05Z"),
            token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
            token_count_at(300, 150, 30, "2026-07-10T03:00:07Z"),
            token_count_at(450, 220, 45, "2026-07-10T03:00:08Z"),
        ],
    );

    let result = sync_test_file(&db, &child, &[&parent, &child])?;
    assert_eq!((result.imported, result.skipped), (1, 2));
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_parent_rollout_is_cached_once_across_fork_cutoffs() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
            token_count_at(200, 100, 20, "2026-07-10T03:00:10Z"),
            turn_context_at("2026-07-10T03:00:20Z"),
        ],
    );

    let early = "2026-07-10T03:00:05Z".parse::<DateTime<Utc>>().unwrap();
    let late = "2026-07-10T03:00:15Z".parse::<DateTime<Utc>>().unwrap();
    assert_eq!(parent_signatures_before(&parent, early).unwrap().len(), 1);
    let first_timeline = parent_cache_supported(&parent)
        .then(|| Arc::clone(&replay_caches().lock().unwrap().parent_timelines[&parent].timeline));
    assert_eq!(parent_signatures_before(&parent, late).unwrap().len(), 2);

    let caches = replay_caches().lock().unwrap();
    match first_timeline {
        Some(first_timeline) => {
            assert_eq!(caches.parent_timelines.len(), 1);
            assert!(Arc::ptr_eq(
                &first_timeline,
                &caches.parent_timelines[&parent].timeline
            ));
        }
        None => assert!(caches.parent_timelines.is_empty()),
    }
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_parent_rollout_cache_invalidates_after_append() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    let cutoff = "2026-07-10T03:00:15Z".parse::<DateTime<Utc>>().unwrap();
    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
            turn_context_at("2026-07-10T03:00:20Z"),
        ],
    );
    assert_eq!(parent_signatures_before(&parent, cutoff).unwrap().len(), 1);

    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
            token_count_at(200, 100, 20, "2026-07-10T03:00:10Z"),
            turn_context_at("2026-07-10T03:00:20Z"),
        ],
    );
    assert_eq!(parent_signatures_before(&parent, cutoff).unwrap().len(), 2);

    let expected_entries = usize::from(parent_cache_supported(&parent));
    assert_eq!(
        replay_caches().lock().unwrap().parent_timelines.len(),
        expected_entries
    );
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_parent_rollout_content_error_cache_preserves_open_errors() {
    clear_codex_replay_caches();
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    let cutoff = "2026-07-10T03:00:05Z".parse::<DateTime<Utc>>().unwrap();
    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_without_timestamp(100, 50, 10),
            turn_context_at("2026-07-10T03:00:20Z"),
        ],
    );

    let first_error = parent_signatures_before(&parent, cutoff).unwrap_err();
    assert_eq!(first_error, ParentLookupError::MalformedTimeline);
    let cached_timeline =
        || Arc::clone(&replay_caches().lock().unwrap().parent_timelines[&parent].timeline);
    let first_timeline = parent_cache_supported(&parent).then(cached_timeline);

    let second_error = parent_signatures_before(&parent, cutoff).unwrap_err();
    assert_eq!(second_error, first_error);
    if let Some(first_timeline) = first_timeline {
        assert!(Arc::ptr_eq(&first_timeline, &cached_timeline()));
    }

    fs::remove_file(&parent).unwrap();
    let open_error = parent_signatures_before(&parent, cutoff).unwrap_err();
    assert_eq!(open_error, ParentLookupError::IoFailure);
}

#[test]
#[serial_test::serial]
fn test_parent_rollout_nanosecond_cutoffs_are_exact() {
    clear_codex_replay_caches();
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:00.000000500Z"),
            turn_context_at("2026-07-10T03:00:00.000000900Z"),
        ],
    );

    let before = "2026-07-10T03:00:00.000000300Z"
        .parse::<DateTime<Utc>>()
        .unwrap();
    let after = "2026-07-10T03:00:00.000000700Z"
        .parse::<DateTime<Utc>>()
        .unwrap();
    assert!(parent_signatures_before(&parent, before)
        .unwrap()
        .is_empty());
    assert_eq!(parent_signatures_before(&parent, after).unwrap().len(), 1);
    let expected_entries = usize::from(parent_cache_supported(&parent));
    assert_eq!(
        replay_caches().lock().unwrap().parent_timelines.len(),
        expected_entries
    );
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
fn test_parent_file_stamp_distinguishes_same_size_same_mtime_files() {
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    let replacement = temp.path().join("replacement.jsonl");
    let values = [session_meta(PARENT_ID), token_count(100, 50, 10)];
    write_jsonl(&parent, &values);
    write_jsonl(&replacement, &values);
    if !parent_cache_supported(&parent) {
        return;
    }
    let original_file = fs::File::open(&parent).unwrap();
    let original_metadata = original_file.metadata().unwrap();
    let replacement_file = fs::OpenOptions::new()
        .write(true)
        .open(&replacement)
        .unwrap();
    replacement_file
        .set_times(fs::FileTimes::new().set_modified(original_metadata.modified().unwrap()))
        .unwrap();
    let original_stamp = ParentFileStamp::from_file(&original_file).unwrap();
    let replacement_stamp = ParentFileStamp::from_file(&replacement_file).unwrap();
    assert_eq!(
        (original_stamp.size, original_stamp.modified_nanos),
        (replacement_stamp.size, replacement_stamp.modified_nanos)
    );
    assert_ne!(original_stamp, replacement_stamp);
}

#[test]
#[serial_test::serial]
fn test_empty_fork_imports_no_parent_usage() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    let child = rollout_path(temp.path(), CHILD_A_ID);
    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
            token_count_at(200, 100, 20, "2026-07-10T03:00:02Z"),
            turn_context_at("2026-07-10T03:00:10Z"),
        ],
    );
    write_jsonl(
        &child,
        &[
            session_meta_at(CHILD_A_ID, Some(PARENT_ID), None, "2026-07-10T03:00:05Z"),
            token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
            token_count_at(200, 100, 20, "2026-07-10T03:00:07Z"),
            serde_json::json!({
                "timestamp": "2026-07-10T03:00:08Z",
                "type": "event_msg",
                "payload": { "type": "thread_settings_applied" }
            }),
        ],
    );

    let result = sync_test_file(&db, &child, &[&parent, &child])?;
    assert_eq!(
        (result.imported, result.skipped, result.deferred),
        (0, 2, false)
    );
    let conn = lock_conn!(db.conn);
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'codex_session'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(count, 0);
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_conflicting_explicit_parents_are_deferred() -> Result<(), AppError> {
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

    let result = sync_test_file(&db, &child, &[&child])?;
    assert!(result.deferred);
    assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_parent_future_signature_cannot_extend_replay_prefix() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    let child = rollout_path(temp.path(), CHILD_A_ID);
    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
            token_count_at(200, 100, 20, "2026-07-10T03:00:06Z"),
        ],
    );
    write_jsonl(
        &child,
        &[
            session_meta_at(CHILD_A_ID, Some(PARENT_ID), None, "2026-07-10T03:00:05Z"),
            token_count_at(200, 100, 20, "2026-07-10T03:00:07Z"),
        ],
    );

    let result = sync_test_file(&db, &child, &[&parent, &child])?;
    assert_eq!(
        (result.imported, result.skipped, result.deferred),
        (1, 0, false)
    );
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_missing_parent_is_deferred_and_recovered_without_child_change() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let parent = rollout_path(temp.path(), PARENT_ID);
    let child = rollout_path(temp.path(), CHILD_A_ID);
    write_jsonl(
        &child,
        &[
            session_meta_at(CHILD_A_ID, None, Some(PARENT_ID), "2026-07-10T03:00:05Z"),
            token_count_at(900, 400, 90, "2026-07-10T03:00:06Z"),
        ],
    );

    let deferred = sync_test_file(&db, &child, &[&child])?;
    assert!(deferred.deferred);
    assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));

    write_jsonl(
        &parent,
        &[
            session_meta(PARENT_ID),
            token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
            turn_context_at("2026-07-10T03:00:10Z"),
        ],
    );
    let recovered = sync_test_file(&db, &child, &[&parent, &child])?;
    assert_eq!((recovered.imported, recovered.deferred), (1, false));
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_billable_file_without_meta_is_deferred_without_cursor() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let child = rollout_path(temp.path(), CHILD_A_ID);
    write_jsonl(&child, &[turn_context(), token_count(100, 50, 10)]);

    let result = sync_test_file(&db, &child, &[&child])?;
    assert!(result.deferred);
    assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));

    std::thread::sleep(std::time::Duration::from_millis(2));
    write_jsonl(
        &child,
        &[
            turn_context(),
            token_count(100, 50, 10),
            session_meta_at(CHILD_A_ID, None, None, "2026-07-10T03:00:03Z"),
        ],
    );
    let recovered = sync_test_file(&db, &child, &[&child])?;
    assert_eq!((recovered.imported, recovered.deferred), (1, false));
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_non_billable_file_without_meta_advances_cursor() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let child = rollout_path(temp.path(), CHILD_A_ID);
    write_jsonl(
        &child,
        &[
            turn_context(),
            token_count_at(0, 0, 0, "2026-07-10T03:00:02Z"),
        ],
    );

    let result = sync_test_file(&db, &child, &[&child])?;
    assert!(!result.deferred);
    assert_eq!(get_sync_state(&db, &child.to_string_lossy())?.1, 2);
    Ok(())
}

#[test]
#[serial_test::serial]
fn test_subagents_use_filename_thread_ids() -> Result<(), AppError> {
    clear_codex_replay_caches();
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let child_a = rollout_path(temp.path(), CHILD_A_ID);
    let child_b = rollout_path(temp.path(), CHILD_B_ID);
    write_jsonl(
        &child_a,
        &[
            session_meta(CHILD_A_ID),
            turn_context(),
            token_count(100, 50, 10),
        ],
    );
    write_jsonl(
        &child_b,
        &[
            session_meta(CHILD_B_ID),
            turn_context(),
            token_count(200, 100, 20),
        ],
    );

    assert_eq!(
        sync_test_file(&db, &child_a, &[&child_a, &child_b])?.imported,
        1
    );
    assert_eq!(
        sync_test_file(&db, &child_b, &[&child_a, &child_b])?.imported,
        1
    );

    let conn = lock_conn!(db.conn);
    let request_ids = conn
        .prepare(
            "SELECT request_id FROM proxy_request_logs
                 WHERE data_source = 'codex_session' ORDER BY request_id",
        )?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        request_ids,
        vec![
            format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{CHILD_A_ID}:1"),
            format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{CHILD_B_ID}:1")
        ]
    );
    Ok(())
}

#[test]
fn test_archived_log_inherits_cursor_and_only_imports_appended_usage() -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let sessions = temp.path().join("sessions");
    let archived = temp.path().join("archived_sessions");
    fs::create_dir_all(&sessions).unwrap();
    fs::create_dir_all(&archived).unwrap();
    let source = rollout_path(&sessions, PARENT_ID);
    let archived_file = rollout_path(&archived, PARENT_ID);
    write_jsonl(
        &archived_file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count(100, 50, 10),
            token_count(200, 100, 20),
        ],
    );

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens,
                    total_cost_usd, latency_ms, status_code, session_id,
                    created_at, data_source
                ) VALUES ('codex_session:parent:2', '_codex_session', 'codex',
                          'gpt-5.6-sol', 'gpt-5.6-sol', 999, 99, 0, '0', 0,
                          200, 'parent', 1, 'codex_session')",
            [],
        )?;
    }
    let source_path = source.to_string_lossy().to_string();
    update_sync_state(&db, &source_path, 1, 3)?;

    assert_eq!(
        sync_test_file(&db, &archived_file, &[&archived_file])?.imported,
        1
    );
    assert_eq!(
        sync_test_file(&db, &archived_file, &[&archived_file])?.imported,
        0
    );

    let conn = lock_conn!(db.conn);
    let old_row_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM proxy_request_logs
             WHERE request_id = 'codex_session:parent:2'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(old_row_count, 1);
    let usage: (i64, i64, i64) = conn.query_row(
        "SELECT input_tokens, cache_read_tokens, output_tokens
             FROM proxy_request_logs
             WHERE request_id = ?1",
        [format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{PARENT_ID}:2")],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(usage, (100, 50, 10));
    drop(conn);
    assert_eq!(get_sync_state(&db, &archived_file.to_string_lossy())?.1, 4);

    Ok(())
}

#[test]
fn test_insert_codex_session_skips_matching_proxy_log() -> Result<(), AppError> {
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
                "codex-proxy",
                "openai",
                "codex",
                "gpt-5.4",
                "gpt-5.4",
                10,
                2,
                1,
                7,
                "0.01",
                100,
                200,
                1000,
                "proxy"
            ],
        )?;
    }

    let delta = DeltaTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 10,
        cached_input: 1,
        output: 2,
    };
    let mut suspected_duplicates = 0;
    let inserted = insert_codex_session_entry(
        &db,
        "codex-session-dup",
        &delta,
        "gpt-5.4",
        Some("session-1"),
        Some("1970-01-01T00:16:45Z"),
        &mut suspected_duplicates,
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
fn test_codex_session_duplicate_is_observed_but_still_inserted() -> Result<(), AppError> {
    let db = Database::memory()?;
    let delta = DeltaTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 10,
        cached_input: 1,
        output: 2,
    };
    let mut suspected_duplicates = 0;
    assert!(insert_codex_session_entry(
        &db,
        "codex-session-a",
        &delta,
        "gpt-5.4",
        Some("session-a"),
        Some("1970-01-01T00:16:40Z"),
        &mut suspected_duplicates,
    )?);
    assert!(insert_codex_session_entry(
        &db,
        "codex-session-b",
        &delta,
        "gpt-5.4",
        Some("session-b"),
        Some("1970-01-01T00:16:45Z"),
        &mut suspected_duplicates,
    )?);
    assert_eq!(suspected_duplicates, 1);

    let conn = lock_conn!(db.conn);
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'codex_session'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(count, 2);
    Ok(())
}
