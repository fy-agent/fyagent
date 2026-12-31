#![cfg(test)]
use super::*;

#[test]
fn test_unchanged_incomplete_tail_is_skipped_after_cursor_reload() -> Result<(), AppError> {
    use std::io::Write;
    for has_usage in [false, true] {
        for tail in ["{\"type\":\"event_msg\"", "  "] {
            let db = Database::memory()?;
            let dir = tempdir().unwrap();
            let file = rollout_path(dir.path(), PARENT_ID);
            let mut records = vec![session_meta(PARENT_ID), turn_context()];
            if has_usage {
                records.push(token_count(100, 50, 10));
            }
            write_jsonl(&file, &records);
            {
                let mut writer = fs::OpenOptions::new().append(true).open(&file).unwrap();
                writer.write_all(tail.as_bytes()).unwrap();
            }
            assert_eq!(
                sync_test_file(&db, &file, &[&file])?.imported,
                u32::from(has_usage)
            );
            assert_eq!(
                get_sync_state(&db, &file.to_string_lossy())?.1,
                records.len() as i64
            );
            assert_unchanged_codex_file_is_skipped(&db, &file)?;
        }
    }
    Ok(())
}

#[test]
fn test_append_with_unchanged_mtime_survives_reload_without_duplicates() -> Result<(), AppError> {
    use std::io::Write;
    let db = Database::memory()?;
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count(100, 50, 10),
        ],
    );
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
    let mut writer = fs::OpenOptions::new().append(true).open(&file).unwrap();
    writeln!(writer, "{}", token_count(250, 100, 30)).unwrap();
    writer
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    // Each call reloads its cursor from the DB, as after an application restart.
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 0);
    let conn = lock_conn!(db.conn);
    let totals: (i64, i64, i64) = conn.query_row(
        "SELECT count(*), sum(input_tokens), sum(output_tokens) FROM proxy_request_logs",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(totals, (2, 250, 30));
    Ok(())
}

#[test]
fn test_legacy_cursor_catches_up_with_unchanged_mtime() -> Result<(), AppError> {
    let db = Database::memory()?;
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count(100, 50, 10),
            token_count(250, 100, 30),
        ],
    );
    let modified = metadata_modified_nanos(&fs::metadata(&file).unwrap());
    update_sync_state(&db, &file.to_string_lossy(), modified, 3)?;
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 0);
    let conn = lock_conn!(db.conn);
    let bytes: i64 = conn.query_row("SELECT last_byte_offset FROM session_log_sync", [], |r| {
        r.get(0)
    })?;
    assert_eq!(bytes as u64, fs::metadata(&file).unwrap().len());
    Ok(())
}

#[test]
fn test_complete_final_record_without_newline_is_imported_once() -> Result<(), AppError> {
    use std::io::Write;
    let db = Database::memory()?;
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(&file, &[session_meta(PARENT_ID), turn_context()]);
    let mut writer = fs::OpenOptions::new().append(true).open(&file).unwrap();
    write!(writer, "{}", token_count(100, 50, 10)).unwrap();
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 0);
    writeln!(writer).unwrap();
    writeln!(writer, "{}", token_count(250, 100, 30)).unwrap();
    writer
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 0);
    let conn = lock_conn!(db.conn);
    let totals: (i64, i64, i64) = conn.query_row(
        "SELECT count(*), sum(input_tokens), sum(output_tokens) FROM proxy_request_logs",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(totals, (2, 250, 30));
    Ok(())
}

#[test]
fn test_partial_live_record_is_retried_after_append() -> Result<(), AppError> {
    use std::io::Write;
    let db = Database::memory()?;
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count(100, 50, 10),
        ],
    );
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    let next = format!("{}\n", token_count(250, 100, 30));
    let split = next.len() / 2;
    let mut writer = fs::OpenOptions::new().append(true).open(&file).unwrap();
    writer.write_all(&next.as_bytes()[..split]).unwrap();
    writer
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
    assert_eq!(get_sync_state(&db, &file.to_string_lossy())?.1, 3);
    assert_unchanged_codex_file_is_skipped(&db, &file)?;
    writer.write_all(&next.as_bytes()[split..]).unwrap();
    writer
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 0);
    assert_eq!(get_sync_state(&db, &file.to_string_lossy())?.1, 4);
    Ok(())
}

/// revert 产生的替换 rollout 是 `<threadId>_<rolloutId>` 双段文件名，
/// root meta 的 id 是原线程 ID（第一个 UUID）、forked_from_id 为空。
/// 旧校验只认末尾 UUID，会把这类文件永久 deferred，其后 resume 追加
/// 的用量全部丢失。
#[test]
fn test_resumed_rollout_meta_id_matching_leading_uuid_is_not_deferred() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = dir.path().join(format!(
        "rollout-2026-08-26T17-18-13-{PARENT_ID}_{CHILD_A_ID}.jsonl"
    ));
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count_at(100, 50, 20, "2026-08-26T09:18:20Z"),
        ],
    );

    let parsed = parse_codex_file(&file, thread_id_from_filename(&file))?;

    // 恢复会话没有显式 parent，不应因 ID 不一致被拒
    assert!(
        matches!(parsed.parent, ParentResolution::None),
        "恢复会话不应被 deferred，实际: {:?}",
        parsed.parent
    );
    assert_eq!(parsed.root_thread_id.as_deref(), Some(CHILD_A_ID));
    assert!(parsed.has_billable_tokens);
    Ok(())
}

/// 完整同步链路下双段 rollout 的两个 UUID 分工：request_id 用尾部
/// rollout ID（event_index 按物理文件计数，去重键不能换），库里
/// session_id 记前置线程 ID，与会话管理器侧的会话身份同口径。
#[test]
fn test_resumed_rollout_session_id_uses_leading_thread_id() -> Result<(), AppError> {
    let db = Database::memory()?;
    let temp = tempdir().unwrap();
    let file = temp.path().join(format!(
        "rollout-2026-08-26T17-18-13-{PARENT_ID}_{CHILD_A_ID}.jsonl"
    ));
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count(100, 50, 10),
        ],
    );

    assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);

    let conn = lock_conn!(db.conn);
    let (request_id, session_id) = conn
        .prepare(
            "SELECT request_id, session_id FROM proxy_request_logs
                 WHERE data_source = 'codex_session'",
        )?
        .query_row([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
    assert_eq!(
        request_id,
        format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{CHILD_A_ID}:1")
    );
    assert_eq!(session_id, PARENT_ID);
    Ok(())
}

/// 单段文件名的不一致仍要拒收。
#[test]
fn test_single_uuid_filename_meta_mismatch_still_deferred() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    // meta 里写的是另一个线程的 ID —— 这不是 revert 双段文件名能解释的形态
    write_jsonl(
        &file,
        &[
            session_meta(CHILD_B_ID),
            turn_context(),
            token_count_at(1, 1, 1, "2026-07-10T03:00:02Z"),
        ],
    );

    let parsed = parse_codex_file(&file, thread_id_from_filename(&file))?;
    assert!(matches!(
        parsed.parent,
        ParentResolution::InvariantViolation
    ));
    Ok(())
}

#[test]
fn test_delta_first_event() {
    let prev = None;
    let current = CumulativeTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 17934,
        cached_input: 9600,
        output: 454,
    };
    let delta = compute_delta(&prev, &current);
    assert_eq!(delta.input, 17934);
    assert_eq!(delta.cached_input, 9600);
    assert_eq!(delta.output, 454);
    assert!(!delta.is_zero());
}

#[test]
fn test_delta_subsequent_event() {
    let prev = Some(CumulativeTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 17934,
        cached_input: 9600,
        output: 454,
    });
    let current = CumulativeTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 36722,
        cached_input: 27904,
        output: 804,
    };
    let delta = compute_delta(&prev, &current);
    assert_eq!(delta.input, 36722 - 17934);
    assert_eq!(delta.cached_input, 27904 - 9600);
    assert_eq!(delta.output, 804 - 454);
}

#[test]
fn test_delta_zero_at_task_boundary() {
    let prev = Some(CumulativeTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 58346,
        cached_input: 46976,
        output: 1045,
    });
    // task 边界：相同的累计值
    let current = CumulativeTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 58346,
        cached_input: 46976,
        output: 1045,
    };
    let delta = compute_delta(&prev, &current);
    assert!(delta.is_zero());
}

#[test]
fn test_delta_saturating_sub() {
    // 异常情况：当前值小于前值（不应发生，但需防护）
    let prev = Some(CumulativeTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 100,
        cached_input: 50,
        output: 30,
    });
    let current = CumulativeTokens {
        input_reported: true,
        output_reported: true,
        cache_read_reported: true,
        input: 80,
        cached_input: 40,
        output: 20,
    };
    let delta = compute_delta(&prev, &current);
    assert_eq!(delta.input, 0);
    assert_eq!(delta.cached_input, 0);
    assert_eq!(delta.output, 0);
    assert!(delta.is_zero());
}

#[test]
fn test_interleaved_counter_lanes_use_exact_last_usage() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    let bengal_event = token_count_with_last_at(
        87_709_262,
        83_563_008,
        240_919,
        151_258,
        147_200,
        87,
        "codex_bengalfox",
        "2026-07-10T03:00:03Z",
    );
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count_with_last_at(
                76_780_408,
                73_010_432,
                243_036,
                175_074,
                169_728,
                6_827,
                "codex",
                "2026-07-10T03:00:02Z",
            ),
            bengal_event.clone(),
            token_count_with_last_at(
                76_962_538,
                73_180_160,
                243_258,
                182_130,
                169_728,
                222,
                "codex",
                "2026-07-10T03:00:04Z",
            ),
            // Repeated snapshots are notifications, not additional API usage.
            bengal_event,
        ],
    );

    let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
    let deltas = parsed
        .token_events
        .iter()
        .filter(|event| !event.delta.is_zero())
        .map(|event| {
            (
                event.delta.input,
                event.delta.cached_input,
                event.delta.output,
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(
        deltas,
        vec![
            (175_074, 169_728, 6_827),
            (151_258, 147_200, 87),
            (182_130, 169_728, 222),
        ]
    );
    assert!(parsed.token_events[3].delta.is_zero());
    Ok(())
}

#[test]
fn test_cross_limit_snapshot_replay_is_not_double_counted() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:02Z"),
            token_count_with_last_at(
                1_000,
                0,
                10,
                100,
                0,
                10,
                "codex_bengalfox",
                "2026-07-10T03:00:03Z",
            ),
        ],
    );

    let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
    let deltas = parsed
        .token_events
        .iter()
        .filter(|event| !event.delta.is_zero())
        .map(|event| event.delta.input)
        .collect::<Vec<_>>();

    assert_eq!(deltas, vec![100]);
    Ok(())
}

#[test]
fn test_adjacent_replay_burst_across_multiple_sources_is_deduped() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:02Z"),
            token_count_with_last_at(
                1_000,
                0,
                10,
                100,
                0,
                10,
                "codex_bengalfox",
                "2026-07-10T03:00:03Z",
            ),
            token_count_with_last_at(
                1_000,
                0,
                10,
                100,
                0,
                10,
                "codex_spark",
                "2026-07-10T03:00:04Z",
            ),
        ],
    );

    let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
    let deltas = parsed
        .token_events
        .iter()
        .filter(|event| !event.delta.is_zero())
        .map(|event| event.delta.input)
        .collect::<Vec<_>>();

    assert_eq!(deltas, vec![100]);
    Ok(())
}

#[test]
fn test_cross_source_replay_remains_adjacent_across_non_token_events() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:02Z"),
            turn_context_for_model_at("gpt-5.6-sol", "2026-07-10T03:00:03Z"),
            token_count_with_last_at(
                1_000,
                0,
                10,
                100,
                0,
                10,
                "codex_bengalfox",
                "2026-07-10T03:00:04Z",
            ),
        ],
    );

    let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
    let deltas = parsed
        .token_events
        .iter()
        .filter(|event| !event.delta.is_zero())
        .map(|event| event.delta.input)
        .collect::<Vec<_>>();

    assert_eq!(deltas, vec![100]);
    Ok(())
}

#[test]
fn test_same_source_repeat_is_deduped_after_another_source_advances() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:02Z"),
            token_count_with_last_at(
                2_000,
                0,
                20,
                100,
                0,
                10,
                "codex_bengalfox",
                "2026-07-10T03:00:03Z",
            ),
            // `codex` has not advanced since its X snapshot, so this is a
            // same-source replay even though another source was interleaved.
            token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:04Z"),
        ],
    );

    let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
    let deltas = parsed
        .token_events
        .iter()
        .filter(|event| !event.delta.is_zero())
        .map(|event| event.delta.input)
        .collect::<Vec<_>>();

    assert_eq!(deltas, vec![100, 100]);
    Ok(())
}

#[test]
fn test_stale_cross_source_signature_does_not_swallow_reset() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            // `codex` emits snapshot X.
            token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:02Z"),
            // X is replayed under another rate-limit source.
            token_count_with_last_at(
                1_000,
                0,
                10,
                100,
                0,
                10,
                "codex_bengalfox",
                "2026-07-10T03:00:03Z",
            ),
            // The original source advances to Y.
            token_count_with_last_at(2_000, 0, 20, 100, 0, 10, "codex", "2026-07-10T03:00:04Z"),
            // A genuine reset later reproduces X. The stale copy retained
            // by `codex_bengalfox` must not classify this as a replay.
            token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:05Z"),
        ],
    );

    let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
    let deltas = parsed
        .token_events
        .iter()
        .filter(|event| !event.delta.is_zero())
        .map(|event| event.delta.input)
        .collect::<Vec<_>>();

    assert_eq!(deltas, vec![100, 100, 100]);
    Ok(())
}

#[test]
fn test_full_snapshot_dedupe_allows_counter_reset() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    let first = token_count_with_last_at(100, 50, 10, 100, 50, 10, "codex", "2026-07-10T03:00:02Z");
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            first.clone(),
            first,
            token_count_with_last_at(200, 100, 20, 100, 50, 10, "codex", "2026-07-10T03:00:04Z"),
            // A restarted counter may legitimately return to an older
            // total after another full snapshot has advanced the source.
            token_count_with_last_at(100, 50, 10, 50, 25, 5, "codex", "2026-07-10T03:00:05Z"),
        ],
    );

    let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
    let deltas = parsed
        .token_events
        .iter()
        .filter(|event| !event.delta.is_zero())
        .map(|event| event.delta.input)
        .collect::<Vec<_>>();

    assert_eq!(deltas, vec![100, 100, 50]);
    Ok(())
}

#[test]
fn test_empty_last_usage_falls_back_to_total() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            serde_json::json!({
                "timestamp": "2026-07-10T03:00:02Z",
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 100,
                            "cached_input_tokens": 0,
                            "output_tokens": 10,
                            "reasoning_output_tokens": 0,
                            "total_tokens": 110
                        },
                        "last_token_usage": {}
                    }
                }
            }),
        ],
    );

    let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
    let deltas = parsed
        .token_events
        .iter()
        .filter(|event| !event.delta.is_zero())
        .map(|event| event.delta.input)
        .collect::<Vec<_>>();

    assert_eq!(deltas, vec![100]);
    Ok(())
}

#[test]
fn test_empty_total_does_not_enable_snapshot_deduplication() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    let event = |limit_id: &str, timestamp: &str| {
        serde_json::json!({
            "timestamp": timestamp,
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {},
                    "last_token_usage": {
                        "input_tokens": 100,
                        "cached_input_tokens": 0,
                        "output_tokens": 10,
                        "reasoning_output_tokens": 0,
                        "total_tokens": 110
                    }
                },
                "rate_limits": { "limit_id": limit_id }
            }
        })
    };
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context(),
            event("codex", "2026-07-10T03:00:02Z"),
            // Without a usable cumulative total, identical per-request
            // usage is not enough evidence that this is a replay.
            event("codex_bengalfox", "2026-07-10T03:00:03Z"),
        ],
    );

    let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
    let deltas = parsed
        .token_events
        .iter()
        .filter(|event| !event.delta.is_zero())
        .map(|event| event.delta.input)
        .collect::<Vec<_>>();

    assert_eq!(deltas, vec![100, 100]);
    Ok(())
}

#[test]
fn test_total_fallback_uses_session_baseline_across_model_switch() -> Result<(), AppError> {
    let dir = tempdir().unwrap();
    let file = rollout_path(dir.path(), PARENT_ID);
    write_jsonl(
        &file,
        &[
            session_meta(PARENT_ID),
            turn_context_for_model_at("model-a", "2026-07-10T03:00:01Z"),
            token_count_at(100, 50, 10, "2026-07-10T03:00:02Z"),
            turn_context_for_model_at("model-b", "2026-07-10T03:00:03Z"),
            token_count_at(150, 75, 15, "2026-07-10T03:00:04Z"),
        ],
    );

    let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
    let deltas = parsed
        .token_events
        .iter()
        .filter(|event| !event.delta.is_zero())
        .map(|event| event.delta.input)
        .collect::<Vec<_>>();

    assert_eq!(deltas, vec![100, 50]);
    Ok(())
}
