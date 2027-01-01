#![cfg(test)]
use super::*;

#[test]
fn gemini_pass13_static_verification_regressions() -> Result<(), AppError> {
    let old_ts = "2025-06-15T12:00:00Z";
    let root = tempfile::tempdir().expect("gem root p13");

    // 1) P1 #5：旧版历史账本中字面稳定 `id == "unknown"` 的记录若 `semantic_id` 曾保存原始回退 base 键，
    //    剪枝后连续两次扫描 `[ID-less=200, stable unknown=10]` 必须自动隔离元数据并严格保持 2 请求 / 210！
    let db5 = Database::memory()?;
    let path5 = root.path().join("session-p13-5.json");
    fs::write(
            &path5,
            serde_json::json!({
                "sessionId": "p13-s5",
                "messages": [{
                    "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db5, &path5, None, None)?.imported,
        1
    );
    lock_conn!(db5.conn).execute(
        "UPDATE session_usage_dedup
             SET semantic_id = replace(semantic_id, 'gemini_session_semantic:', '')
             WHERE request_id = 'gemini_session:p13-s5:unknown'",
        [],
    )?;
    assert_eq!(db5.rollup_and_prune(30)?, 1);

    let replay5 = serde_json::json!({
            "sessionId": "p13-s5",
            "messages": [
                { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 200, "cached": 0 } },
                { "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 10, "cached": 0 } }
            ]
        })
        .to_string();
    fs::write(&path5, &replay5).unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db5, &path5, None, None)?.imported,
        1
    );
    assert_eq!(
        sync_single_gemini_file_detailed(&db5, &path5, None, None)?.imported,
        0
    );
    let sum5 = db5.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (sum5.total_requests, sum5.total_output_tokens),
        (2, 210),
        "Pass-13 P1 #5: 历史字面稳定 id=\"unknown\" 行不得在二次重放时被误判为存活回退别名"
    );

    // 2) P2 #6：未匹配到任何存活/归档行的 `partial_zero` 更新（如 `{"input":0}` 触发 `SkippedUnmatched`）
    //    绝不得被计为正面已核销证据去消除争议稳定身份 A 的未核验告警！
    let db6 = Database::memory()?;
    let chats6 = root.path().join("tmp").join("proj").join("chats");
    fs::create_dir_all(&chats6).unwrap();
    let file6 = chats6.join("session-2025-06-15T12-00-p13sixxx.json");
    let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
        .unwrap()
        .timestamp();
    fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p13sixxx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_gemini_usage_from(&db6, root.path())?.imported, 2);
    lock_conn!(db6.conn).execute(
        "UPDATE session_log_sync
             SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
             WHERE file_path = ?2",
        rusqlite::params![old_ts_secs - 3600, file6.to_string_lossy().to_string()],
    )?;
    fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p13sixxx-1111",
                "messages": [{
                    "type": "gemini", "id": "a-disputed", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 201, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert!(sync_gemini_usage_from(&db6, root.path())?.suspected_duplicates >= 1);

    lock_conn!(db6.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file6.to_string_lossy().to_string()],
    )?;
    fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p13sixxx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "c-other", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "id": "a-disputed", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    let r6_partial = sync_gemini_usage_from(&db6, root.path())?;
    assert!(
        r6_partial.suspected_duplicates >= 1 && !r6_partial.errors.is_empty(),
        "Pass-13 P2 #6: 未落库的 partial_zero 更新 (`SkippedUnmatched`) 不得清除争议身份 A 的告警"
    );
    Ok(())
}
