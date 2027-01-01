#![cfg(test)]
use super::*;

#[test]
fn gemini_pass10_live_owner_reverse_replay_partial_zero_dup_and_persistent_group_ambiguity(
) -> Result<(), AppError> {
    let root = tempfile::tempdir().expect("tempdir");
    let ts = "2026-04-01T12:00:00.500Z";
    let old_ts = "2025-06-15T12:00:00.500Z";
    let later_ts = "2026-04-02T12:00:00.500Z";

    // 1) P1 #2：无 ID B=200 -> 晋升至存活稳定 B -> 再回滚仅含无 ID B=200（稳定 ID 消失）->
    //    必须顺着退役别名回溯到存活稳定所有者 B，保持 1 行 200（绝非 2 行 400）！
    let db2 = Database::memory()?;
    let p2 = root.path().join("session-p10-2.json");
    fs::write(
        &p2,
        serde_json::json!({
            "sessionId": "p10-live-owner",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(sync_single_gemini_file(&db2, &p2, None, None)?, (1, 0));
    fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p10-live-owner",
                "messages": [{
                    "type": "gemini", "id": "b-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db2, &p2, None, None)?, (1, 0));
    fs::write(
        &p2,
        serde_json::json!({
            "sessionId": "p10-live-owner",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(sync_single_gemini_file(&db2, &p2, None, None)?, (0, 1));
    let (c2, s2): (i64, i64) = lock_conn!(db2.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p10-live-owner'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (c2, s2),
        (1, 200),
        "P1 #2: 稳定所有者消失回滚无 ID 时不得二次插入成 400"
    );

    // 2) P1 #3：同文件内相同稳定 ID 先出现 `partial_zero`（`{"cached":0}`）后出现完整 `100/200` ->
    //    必须导入 1 行 200（绝非被首条 `SkippedUnmatched` 丢弃成 0/0）！
    let db3 = Database::memory()?;
    let p3 = root.path().join("session-p10-3.json");
    fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p10-partial-dup",
                "messages": [
                    { "type": "gemini", "id": "m-same", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "cached": 0 } },
                    { "type": "gemini", "id": "m-same", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db3, &p3, None, None)?, (1, 1));
    let (c3, s3): (i64, i64) = lock_conn!(db3.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p10-partial-dup'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (c3, s3),
        (1, 200),
        "P1 #3: 前置 partial_zero 副本不得丢弃后续完整计费副本"
    );

    // 3) P2 #8（带干净正向升级前冻结边界的文件触发后续碰撞歧义后被删除）+ P2 #9（原碰撞组被截断替换为无关新消息）：
    let db89 = Database::memory()?;
    let gem_root = tempfile::tempdir().expect("gem root p10");
    let chats_dir = gem_root.path().join("tmp").join("proj").join("chats");
    fs::create_dir_all(&chats_dir).unwrap();
    let file_x = chats_dir.join("session-2025-06-15T12-00-p10xxxxx.json");
    let file_y = chats_dir.join("session-2026-04-02T12-00-p10yyyyy.json");
    let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
        .unwrap()
        .timestamp();

    // 先构造拥有干净正向冻结升级前边界（last_byte_offset=1, last_tail_fingerprint=+wm）且已剪枝 1 条无 ID B=200 的状态
    fs::write(
        &file_x,
        serde_json::json!({
            "sessionId": "p10xxxxx-1111",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(sync_gemini_usage_from(&db89, gem_root.path())?.imported, 1);
    assert_eq!(db89.rollup_and_prune(30)?, 1);
    lock_conn!(db89.conn).execute(
        "UPDATE session_usage_dedup SET semantic_id = request_id
             WHERE data_source = 'gemini_session' AND has_entry_id = 0",
        [],
    )?;
    lock_conn!(db89.conn).execute(
        "UPDATE session_log_sync
             SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
             WHERE file_path = ?2",
        rusqlite::params![old_ts_secs - 3600, file_x.to_string_lossy().to_string()],
    )?;
    // 触发 `old_ts` 碰撞组歧义
    fs::write(
            &file_x,
            serde_json::json!({
                "sessionId": "p10xxxxx-1111",
                "messages": [
                    { "type": "gemini", "id": "a-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    let r_amb = sync_gemini_usage_from(&db89, gem_root.path())?;
    assert!(r_amb.suspected_duplicates >= 1 && !r_amb.errors.is_empty());

    // P2 #9：原地将 file_x 替换为仅含无关新消息（原争议碰撞组整个消失，未经正面对账）-> 仍须保留待核验告警！
    lock_conn!(db89.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file_x.to_string_lossy().to_string()],
    )?;
    fs::write(
            &file_x,
            serde_json::json!({
                "sessionId": "p10xxxxx-1111",
                "messages": [{
                    "type": "gemini", "id": "unrelated-later", "model": "gemini-2.5-pro", "timestamp": later_ts, "content": "other",
                    "tokens": { "input": 40, "output": 20, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    let r_replaced = sync_gemini_usage_from(&db89, gem_root.path())?;
    assert_eq!(r_replaced.imported, 1, "无关新消息仍应正常导入");
    assert!(
        r_replaced.suspected_duplicates >= 1 && !r_replaced.errors.is_empty(),
        "P2 #9: 争议碰撞组整组消失并不构成正面对账，必须继续保留待核验告警"
    );

    // P2 #8：删除拥有正向升级前边界的 file_x，导入健康 file_y -> 仍须暴露未消解歧义，保持 scan_failed！
    fs::remove_file(&file_x).unwrap();
    fs::write(
            &file_y,
            serde_json::json!({
                "sessionId": "p10yyyyy-1111",
                "messages": [{
                    "type": "gemini", "id": "y-ok", "model": "gemini-2.5-pro", "timestamp": later_ts, "content": "ok",
                    "tokens": { "input": 50, "output": 25, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    let r_del = sync_gemini_usage_from(&db89, gem_root.path())?;
    assert_eq!(r_del.imported, 1);
    assert!(
        r_del.suspected_duplicates >= 1 && !r_del.errors.is_empty(),
        "P2 #8: 即使具有干净正向冻结边界，删除未消解歧义文件后仍须保持告警"
    );
    crate::services::session_usage::record_source_sync(&db89, "gemini", &Ok(r_del))?;
    let st: String = lock_conn!(db89.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'gemini'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(st, "scan_failed");
    Ok(())
}

#[test]
fn gemini_pass11_static_verification_regressions() -> Result<(), AppError> {
    let old_ts = "2025-06-15T12:00:00Z";

    // 1) P1 #2：新无 ID 回退行必须以 has_entry_id=0 落账，且既有被误标为 1 的纯回退行在保留真实退役别名的同时自动修复
    let db2 = Database::memory()?;
    let root2 = tempfile::tempdir().expect("gem root p11-2");
    let path2 = root2.path().join("session-p11-2.json");
    fs::write(
        &path2,
        serde_json::json!({
            "sessionId": "p11-s2",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db2, &path2, None, None)?.imported,
        1
    );
    let (fb_req, fb_has_id): (String, i64) = lock_conn!(db2.conn).query_row(
            "SELECT request_id, has_entry_id FROM session_usage_dedup WHERE data_source = 'gemini_session'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        fb_has_id, 0,
        "无 ID Gemini 回退账本行必须保持 has_entry_id = 0"
    );

    // 模拟历史误标（纯回退行 has_entry_id=1）及一条真实退役别名（semantic_id != request_id, has_entry_id=1）
    lock_conn!(db2.conn).execute(
        "UPDATE session_usage_dedup SET has_entry_id = 1 WHERE request_id = ?1",
        [&fb_req],
    )?;
    lock_conn!(db2.conn).execute(
            "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES ('gemini_session', 'gemini_session:p11-s2:fallback:retired:0123456789abcdef0123456789abcdef',
                     'gemini_session:p11-s2:true-owner', 1)",
            [],
        )?;
    assert_eq!(db2.rollup_and_prune(30)?, 1);
    // 剪枝后将该单条无 ID B=200 晋升为稳定 ID B=200：自动修复误标后应 1 对 1 认领归档回退行，绝不重复双计！
    fs::write(
            &path2,
            serde_json::json!({
                "sessionId": "p11-s2",
                "messages": [{
                    "type": "gemini", "id": "stable-b", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    let r2 = sync_single_gemini_file_detailed(&db2, &path2, None, None)?;
    assert_eq!(r2.imported, 0, "剪枝后单条回退晋升稳定 ID 不得重复导入");
    let sum2 = db2.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!((sum2.total_requests, sum2.total_output_tokens), (1, 200));
    let retired_preserved: i64 = lock_conn!(db2.conn).query_row(
            "SELECT has_entry_id FROM session_usage_dedup
             WHERE request_id = 'gemini_session:p11-s2:fallback:retired:0123456789abcdef0123456789abcdef'",
            [],
            |r| r.get(0),
        )?;
    assert_eq!(
        retired_preserved, 1,
        "真实退役别名必须保留 has_entry_id = 1"
    );

    // 2) P1 #3：无 ID B=200 晋升为稳定 B=200 后，仅呈现不同稳定 ID A=10（以及等计数 A2=200）绝不得覆盖或重命名稳定 B！
    let db3 = Database::memory()?;
    let path3 = root2.path().join("session-p11-3.json");
    fs::write(
        &path3,
        serde_json::json!({
            "sessionId": "p11-s3",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
        1
    );
    fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p11-s3",
                "messages": [{
                    "type": "gemini", "id": "b-owner", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    let _ = sync_single_gemini_file_detailed(&db3, &path3, None, None)?;
    fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p11-s3",
                "messages": [{
                    "type": "gemini", "id": "a-distinct", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
        1
    );
    let sum3 = db3.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (sum3.total_requests, sum3.total_output_tokens),
        (2, 210),
        "Pass-11 P1 #3: 不同稳定 ID A=10 绝不能重命名或吞并已晋升存活稳定所有者 B=200"
    );
    fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p11-s3",
                "messages": [{
                    "type": "gemini", "id": "a-equal-200", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
        1
    );
    let sum3_eq = db3.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (sum3_eq.total_requests, sum3_eq.total_output_tokens),
        (3, 410)
    );

    // 3) P2 #6：碰撞歧义 `[10, 200] -> [201]` 后若文件仅剩幸存子集 `[10]`，不得清除未消解歧义告警；直至 `[10, 201]` 完整对账后才清除
    let db6 = Database::memory()?;
    let gem_root6 = tempfile::tempdir().expect("gem root p11-6");
    let chats6 = gem_root6.path().join("tmp").join("proj").join("chats");
    fs::create_dir_all(&chats6).unwrap();
    let file6 = chats6.join("session-2025-06-15T12-00-p11sixxx.json");
    let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
        .unwrap()
        .timestamp();
    fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p11sixxx-1111",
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
    assert_eq!(sync_gemini_usage_from(&db6, gem_root6.path())?.imported, 2);
    lock_conn!(db6.conn).execute(
        "UPDATE session_log_sync
             SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
             WHERE file_path = ?2",
        rusqlite::params![old_ts_secs - 3600, file6.to_string_lossy().to_string()],
    )?;
    fs::write(
        &file6,
        serde_json::json!({
            "sessionId": "p11sixxx-1111",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 201, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    let r6_amb = sync_gemini_usage_from(&db6, gem_root6.path())?;
    assert!(r6_amb.suspected_duplicates >= 1 && !r6_amb.errors.is_empty());

    // 仅保留幸存兄弟 `10`：仍存在未认领的 `200` 争议槽位，绝不能清除告警！
    lock_conn!(db6.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file6.to_string_lossy().to_string()],
    )?;
    fs::write(
        &file6,
        serde_json::json!({
            "sessionId": "p11sixxx-1111",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    let r6_sub = sync_gemini_usage_from(&db6, gem_root6.path())?;
    assert!(
        r6_sub.suspected_duplicates >= 1 && !r6_sub.errors.is_empty(),
        "Pass-11 P2 #6: 仅剩幸存子集 [10] 时不得清除碰撞组待核验歧义"
    );

    // 完整呈现 `[10, 201]` 正面对账全部 2 个槽位 -> 告警正式清除！
    lock_conn!(db6.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file6.to_string_lossy().to_string()],
    )?;
    fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p11sixxx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 201, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    let r6_resolved = sync_gemini_usage_from(&db6, gem_root6.path())?;
    assert_eq!(r6_resolved.suspected_duplicates, 0);
    assert!(r6_resolved.errors.is_empty());
    Ok(())
}

#[test]
fn gemini_pass12_static_verification_regressions() -> Result<(), AppError> {
    let old_ts = "2025-06-15T12:00:00Z";
    let root = tempfile::tempdir().expect("gem root p12");

    // 1) P1 #1：单独导入并剪枝稳定 A=10 后，不经二次剪枝连续两次扫描 `[ID-less B=200, stable A=10]`
    //    （同时覆盖旧库中 A 的 semantic_id 曾记录回退 base 键的历史场景）-> 精确保持 2 请求 / 210！
    let db1 = Database::memory()?;
    let path1 = root.path().join("session-p12-1.json");
    fs::write(
            &path1,
            serde_json::json!({
                "sessionId": "p12-s1",
                "messages": [{
                    "type": "gemini", "id": "a-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db1, &path1, None, None)?.imported,
        1
    );
    // 模拟旧版账本行为（稳定 A 行的 semantic_id 等于无前缀 base 回退键）
    lock_conn!(db1.conn).execute(
        "UPDATE session_usage_dedup
             SET semantic_id = replace(semantic_id, 'gemini_session_semantic:', '')
             WHERE request_id = 'gemini_session:p12-s1:a-10'",
        [],
    )?;
    assert_eq!(db1.rollup_and_prune(30)?, 1);

    let replay_doc = serde_json::json!({
            "sessionId": "p12-s1",
            "messages": [
                { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 200, "cached": 0 } },
                { "type": "gemini", "id": "a-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 10, "cached": 0 } }
            ]
        })
        .to_string();
    fs::write(&path1, &replay_doc).unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db1, &path1, None, None)?.imported,
        1
    );
    // 第二次重扫（传入 None 游标强制执行完整重规划）绝不能误认 A 存活于 B 而重插第 3 行！
    fs::write(&path1, &replay_doc).unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db1, &path1, None, None)?.imported,
        0
    );
    let sum1 = db1.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (sum1.total_requests, sum1.total_output_tokens),
        (2, 210),
        "Pass-12 P1 #1: 稳定归档行位置指纹绝不得被当成转发别名导致二次重放复制 A=10"
    );

    // 2) P1 #3：字面 `id == "unknown"` 的当前稳定消息（200）在扫描 `[id="unknown"=200, ID-less=10]` 时绝不得被旧版桥接改名覆盖！
    let db3 = Database::memory()?;
    let path3 = root.path().join("session-p12-3.json");
    fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p12-s3",
                "messages": [{
                    "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
        1
    );
    fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p12-s3",
                "messages": [
                    { "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
        1
    );
    let sum3 = db3.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (sum3.total_requests, sum3.total_output_tokens),
        (2, 210),
        "Pass-12 P1 #3: 字面 id=\"unknown\" 的当前稳定消息绝不能被旧版 :unknown 桥接吞并"
    );
    // 即使后续快照仅含无 ID 消息（字面 id="unknown" 未出现在快照中），账本 has_entry_id=1 仍须阻止旧版桥接改写它
    fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p12-s3",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "other-turn",
                    "tokens": { "input": 100, "output": 30, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
        1
    );
    let sum3_absent = db3.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (sum3_absent.total_requests, sum3_absent.total_output_tokens),
        (3, 240)
    );

    // 3) P2 #4：`[ID-less 10, ID-less 200] -> [stable A=201]` 歧义后，扫描 `[ID-less 10, stable C=200]`（C != A）
    //    即使槽位与稳定计数均满足 (2,2,1)，因争议身份 A 未回归对账，绝不得清除告警；待 A 回归对账后才清除！
    let db4 = Database::memory()?;
    let chats4 = root.path().join("tmp").join("proj").join("chats");
    fs::create_dir_all(&chats4).unwrap();
    let file4 = chats4.join("session-2025-06-15T12-00-p12fourx.json");
    let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
        .unwrap()
        .timestamp();
    fs::write(
            &file4,
            serde_json::json!({
                "sessionId": "p12fourx-1111",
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
    assert_eq!(sync_gemini_usage_from(&db4, root.path())?.imported, 2);
    lock_conn!(db4.conn).execute(
        "UPDATE session_log_sync
             SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
             WHERE file_path = ?2",
        rusqlite::params![old_ts_secs - 3600, file4.to_string_lossy().to_string()],
    )?;
    fs::write(
            &file4,
            serde_json::json!({
                "sessionId": "p12fourx-1111",
                "messages": [{
                    "type": "gemini", "id": "a-disputed", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 201, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    let r4_amb = sync_gemini_usage_from(&db4, root.path())?;
    assert!(r4_amb.suspected_duplicates >= 1 && !r4_amb.errors.is_empty());

    // 用不同的稳定 ID `c-other` 替换 A 凑齐 `(2, 2, 1)` -> 仍不得清除 A 的未核验告警！
    lock_conn!(db4.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file4.to_string_lossy().to_string()],
    )?;
    fs::write(
            &file4,
            serde_json::json!({
                "sessionId": "p12fourx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "c-other", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    let r4_subst = sync_gemini_usage_from(&db4, root.path())?;
    assert!(
        r4_subst.suspected_duplicates >= 1 && !r4_subst.errors.is_empty(),
        "Pass-12 P2 #4: 不同的稳定 ID C=200 不得冒名核销争议稳定身份 A=201"
    );

    // 当争议稳定身份 `a-disputed` 真正回归并完成无歧义对账后，告警正式清除！
    lock_conn!(db4.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file4.to_string_lossy().to_string()],
    )?;
    fs::write(
            &file4,
            serde_json::json!({
                "sessionId": "p12fourx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "c-other", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "id": "a-disputed", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 201, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    let r4_ok = sync_gemini_usage_from(&db4, root.path())?;
    assert_eq!(r4_ok.suspected_duplicates, 0);
    assert!(r4_ok.errors.is_empty());
    Ok(())
}
