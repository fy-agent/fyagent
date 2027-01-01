#![cfg(test)]
use super::*;

#[test]
fn gemini_pass8_joint_resolution_archived_exact_legacy_bridge_and_missing_file(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let ts = "2026-04-01T12:00:00.500Z";
    let ts_secs = chrono::DateTime::parse_from_rfc3339(ts)
        .unwrap()
        .timestamp();

    // 1) P1 #1（反向 Scenario F）：先导入无 ID B=200，再恢复 [A=10 无 ID, B=200 新稳定 ID] ->
    //    B 优先精确匹配迁移旧行，A 分配新 #1 -> 2 行 210（绝非 400）！
    let p1 = root.path().join("session-p8-1.json");
    fs::write(
        &p1,
        serde_json::json!({
            "sessionId": "p8-rev-f",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p1, None, None)?, (1, 0));
    fs::write(
            &p1,
            serde_json::json!({
                "sessionId": "p8-rev-f",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "b-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p1, None, None)?, (2, 0));
    let (c1, s1): (i64, i64) = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p8-rev-f'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (c1, s1),
        (2, 210),
        "P1 #1: B=200 须优先迁移旧行，总计 210 而非 400"
    );

    // 2) P1 #2（双稳定 ID 竞争单回退行）：先导入无 ID B=200，再恢复 [A=10 稳定, B=200 稳定] ->
    //    B 精确赢得旧行，A 独立插入 10 -> 2 行 210（绝非 400）！
    let p2 = root.path().join("session-p8-2.json");
    fs::write(
        &p2,
        serde_json::json!({
            "sessionId": "p8-two-stable",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p2, None, None)?, (1, 0));
    fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p8-two-stable",
                "messages": [
                    { "type": "gemini", "id": "a-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "b-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p2, None, None)?, (2, 0));
    let (c2, s2): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p8-two-stable'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (c2, s2),
        (2, 210),
        "P1 #2: B=200 须优先赢得旧行，A=10 独立入库得 210"
    );

    // 3) P1 #3（已归档稳定 A 在截断为 [A] 时绝不可迁移存活兄弟 B=200）：
    let p3 = root.path().join("session-p8-3.json");
    let old_ts = "2025-06-15T12:00:00.500Z";
    fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p8-arch-a",
                "messages": [{
                    "type": "gemini", "id": "a-arch", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p3, None, None)?, (1, 0));
    assert!(db.rollup_and_prune(30)? >= 1);
    // 扫描 [A 稳定, B=200 无 ID] -> A 精确归档跳过，B 存活入库
    fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p8-arch-a",
                "messages": [
                    { "type": "gemini", "id": "a-arch", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p3, None, None)?, (1, 1));
    // 截断为仅 [A 稳定] -> Phase 0 必须先结束 A，绝不可把存活 B=200 迁移成 A！
    fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p8-arch-a",
                "messages": [{
                    "type": "gemini", "id": "a-arch", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p3, None, None)?, (0, 1));
    let b_live_out: i64 = lock_conn!(db.conn).query_row(
            "SELECT SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p8-arch-a' AND request_id != 'gemini_session:p8-arch-a:a-arch'",
            [],
            |r| r.get(0),
        )?;
    assert_eq!(
        b_live_out, 200,
        "P1 #3: 存活兄弟 B=200 绝不可被已归档稳定 A 劫持迁移"
    );

    // 4) P1 #4（归档后 Scenario F 与直接双认领）：
    // 4a: B=200 无 ID 剪枝后恢复 [A=10 稳定, B=200 无 ID] -> 上报 Ambiguous（绝非双算 400 或吞掉 A）
    let p4 = root.path().join("session-p8-4a.json");
    fs::write(
        &p4,
        serde_json::json!({
            "sessionId": "p8-arch-f",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p4, None, None)?, (1, 0));
    assert!(db.rollup_and_prune(30)? >= 1);
    // 模拟无 `\x1f` 计数器的历史无计数回退归档行
    lock_conn!(db.conn).execute(
        "UPDATE session_usage_dedup SET semantic_id = request_id
             WHERE data_source = 'gemini_session' AND has_entry_id = 0",
        [],
    )?;
    fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p8-arch-f",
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
    let r4a = sync_single_gemini_file_detailed(&db, &p4, None, None)?;
    assert_eq!(r4a.imported, 0);
    assert!(
        r4a.suspected_duplicates >= 1 && !r4a.errors.is_empty(),
        "P1 #4a: 归档无计数回退组竞争须上报 Ambiguous"
    );

    // 4b: [X 稳定, B 无 ID] 剪枝后重放 [B 无 ID, A 稳定, X 稳定] -> X 精确跳过，A/B 竞争 1 条回退归档 -> Ambiguous，绝不 3 条全静默跳过！
    let p4b = root.path().join("session-p8-4b.json");
    fs::write(
            &p4b,
            serde_json::json!({
                "sessionId": "p8-arch-dbl",
                "messages": [
                    { "type": "gemini", "id": "x-id", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 50, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 60, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p4b, None, None)?, (2, 0));
    assert!(db.rollup_and_prune(30)? >= 2);
    lock_conn!(db.conn).execute(
        "UPDATE session_usage_dedup SET semantic_id = request_id
             WHERE data_source = 'gemini_session' AND has_entry_id = 0",
        [],
    )?;
    fs::write(
            &p4b,
            serde_json::json!({
                "sessionId": "p8-arch-dbl",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 60, "cached": 0 } },
                    { "type": "gemini", "id": "a-new-id", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 70, "cached": 0 } },
                    { "type": "gemini", "id": "x-id", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 50, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    let r4b = sync_single_gemini_file_detailed(&db, &p4b, None, None)?;
    assert_eq!(r4b.imported, 0);
    assert!(
        r4b.suspected_duplicates >= 1 && !r4b.errors.is_empty(),
        "P1 #4b: 无 ID B 不得窃取稳定 X 的归档行，3 条竞争 2 条归档绝不可静默全跳过"
    );

    // 5) P1 #9（反向旧版 :unknown 桥接）：种子 legacy unknown=100/200，
    //    扫描 [old=100/200 稳定, new=100/10 无 ID 不同内容] -> old 精确赢得 legacy 行，new 独立入库得 210！
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, cost_multiplier, latency_ms, status_code, created_at,
                    data_source, session_id, input_reported, output_reported, cache_read_reported, cost_complete
                 ) VALUES (
                    'gemini_session:p8-leg-rev:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                    100, 200, 0, 0, '0', '0', '0', '0', '0', '1', 0, 200, ?1,
                    'gemini_session', 'p8-leg-rev', 1, 1, 1, 1
                 )",
                [ts_secs],
            )?;
    }
    let p5 = root.path().join("session-p8-9.json");
    fs::write(
            &p5,
            serde_json::json!({
                "sessionId": "p8-leg-rev",
                "messages": [
                    { "type": "gemini", "id": "old-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "old answer",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "new answer",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p5, None, None)?, (2, 0));
    let (c5, s5): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p8-leg-rev'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (c5, s5),
        (2, 210),
        "P1 #9: 稳定 old=100/200 须优先赢得 legacy unknown 行，得 210 而非 400"
    );

    // 6) P2 #10（缺失未核验文件游标）：持久化负水位文件 X 后删除 X，仅留健康文件 Y ->
    //    `sync_gemini_usage_from` 必须继续暴露未核验告警且来源状态保持 `scan_failed`！
    let gem_root = tempfile::tempdir().expect("gem root");
    let chats_dir = gem_root.path().join("tmp").join("proj").join("chats");
    fs::create_dir_all(&chats_dir).unwrap();
    let missing_x = chats_dir.join("session-2026-01-01T00-00-aaaaaaaa.json");
    let healthy_y = chats_dir.join("session-2026-04-01T12-00-bbbbbbbb.json");
    fs::write(
            &healthy_y,
            serde_json::json!({
                "sessionId": "bbbbbbbb-1111",
                "messages": [{
                    "type": "gemini", "id": "y-1", "model": "gemini-2.5-pro", "timestamp": ts, "content": "ok",
                    "tokens": { "input": 50, "output": 25, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    {
        let conn = lock_conn!(db.conn);
        crate::services::session_usage::update_ledger_sync_state_on_conn(
            &conn,
            &missing_x.to_string_lossy(),
            1000,
            1,
            Some(1),
            -1700000000,
        )?;
    }
    let r_root = sync_gemini_usage_from(&db, gem_root.path())?;
    assert_eq!(r_root.imported, 1, "健康文件 Y 应正常导入");
    assert!(
        r_root.suspected_duplicates >= 1 && !r_root.errors.is_empty(),
        "P2 #10: 已删除的未核验文件 X 必须持续在外部同步结果中上报"
    );
    crate::services::session_usage::record_source_sync(&db, "gemini", &Ok(r_root))?;
    let gem_status: String = lock_conn!(db.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'gemini'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(gem_status, "scan_failed");
    Ok(())
}

#[test]
fn gemini_pass9_live_alias_reservation_repeated_stable_legacy_rename_and_disappearing_ambiguity(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let ts = "2026-04-01T12:00:00.500Z";
    let old_ts = "2025-06-15T12:00:00.500Z";
    let ts_secs = chrono::DateTime::parse_from_rfc3339(ts)
        .unwrap()
        .timestamp();

    // 1) P1 #1：无 ID B=200 -> 单独补出稳定 ID B -> 再恢复 [A=10 无 ID, B=200 稳定] ->
    //    B 的退役 base 别名必须被保留，A 分配新 #1 入库得 2 行 210（绝非吞掉 A 成 200）！
    let p1 = root.path().join("session-p9-1.json");
    fs::write(
        &p1,
        serde_json::json!({
            "sessionId": "p9-live-alias",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p1, None, None)?, (1, 0));
    fs::write(
            &p1,
            serde_json::json!({
                "sessionId": "p9-live-alias",
                "messages": [{
                    "type": "gemini", "id": "b-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p1, None, None)?, (1, 0));
    fs::write(
            &p1,
            serde_json::json!({
                "sessionId": "p9-live-alias",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "b-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p1, None, None)?, (1, 1));
    let (c1, s1): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p9-live-alias'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (c1, s1),
        (2, 210),
        "P1 #1: 存活稳定 B 的旧回退别名不得误吞新无 ID A"
    );

    // 2) P1 #2：稳定 ID B=200 剪枝后，同一快照中重复出现两条相同稳定 ID B -> 两条均幂等跳过（200 而非 400）！
    let p2 = root.path().join("session-p9-2.json");
    fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p9-dup-arch",
                "messages": [{
                    "type": "gemini", "id": "b-arch-dup", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p2, None, None)?, (1, 0));
    assert!(db.rollup_and_prune(30)? >= 1);
    fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p9-dup-arch",
                "messages": [
                    { "type": "gemini", "id": "b-arch-dup", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "id": "b-arch-dup", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p2, None, None)?, (0, 2));
    let dup_live: i64 = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE session_id = 'p9-dup-arch'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(dup_live, 0, "P1 #2: 同快照重复已归档稳定 ID 不得双插");

    // 3) P1 #3：旧版存活 `:unknown` 迁移到无 ID 新回退键后，同内容新增带稳定 ID 兄弟 ->
    //    旧 `:unknown` 别名指向存活新键，不得冒充独立归档行吞掉新稳定兄弟（2 行 210）！
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, cost_multiplier, latency_ms, status_code, created_at,
                    data_source, session_id, input_reported, output_reported, cache_read_reported, cost_complete
                 ) VALUES (
                    'gemini_session:p9-leg-alias:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                    100, 200, 0, 0, '0', '0', '0', '0', '0', '1', 0, 200, ?1,
                    'gemini_session', 'p9-leg-alias', 1, 1, 1, 1
                 )",
                [ts_secs],
            )?;
    }
    let p3 = root.path().join("session-p9-3.json");
    fs::write(
        &p3,
        serde_json::json!({
            "sessionId": "p9-leg-alias",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p3, None, None)?, (1, 0));
    fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p9-leg-alias",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "id": "new-sib", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db, &p3, None, None)?, (1, 1));
    let (c3, s3): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p9-leg-alias'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (c3, s3),
        (2, 210),
        "P1 #3: 已迁移旧 :unknown 别名不得伪装成独立归档行吞掉新稳定兄弟"
    );

    // 4) P2 #8：纯账本时代文件 X 触发碰撞歧义（无升级前边界）后被删除，健康文件 Y 导入 ->
    //    `sync_gemini_usage_from` 必须继续暴露 X 的持久化 -1 碰撞歧义告警，来源状态保持 `scan_failed`！
    let db8 = Database::memory()?;
    let gem_root = tempfile::tempdir().expect("gem root p9");
    let chats_dir = gem_root.path().join("tmp").join("proj").join("chats");
    fs::create_dir_all(&chats_dir).unwrap();
    let file_x = chats_dir.join("session-2025-06-15T12-00-xxxxxxxx.json");
    let file_y = chats_dir.join("session-2026-04-01T12-00-yyyyyyyy.json");
    fs::write(
        &file_x,
        serde_json::json!({
            "sessionId": "xxxxxxxx-1111",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(sync_gemini_usage_from(&db8, gem_root.path())?.imported, 1);
    assert_eq!(db8.rollup_and_prune(30)?, 1);
    lock_conn!(db8.conn).execute(
        "UPDATE session_usage_dedup SET semantic_id = request_id
             WHERE data_source = 'gemini_session' AND has_entry_id = 0",
        [],
    )?;
    lock_conn!(db8.conn).execute(
        "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
        [file_x.to_string_lossy().to_string()],
    )?;
    // 触发 Pass-8 #4a 歧义（无升级前边界）
    fs::write(
            &file_x,
            serde_json::json!({
                "sessionId": "xxxxxxxx-1111",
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
    let r_amb = sync_gemini_usage_from(&db8, gem_root.path())?;
    assert!(r_amb.suspected_duplicates >= 1 && !r_amb.errors.is_empty());
    // 删除歧义文件 X，写入健康文件 Y -> 来源状态仍必须为 scan_failed！
    fs::remove_file(&file_x).unwrap();
    fs::write(
            &file_y,
            serde_json::json!({
                "sessionId": "yyyyyyyy-1111",
                "messages": [{
                    "type": "gemini", "id": "y-ok", "model": "gemini-2.5-pro", "timestamp": ts, "content": "ok",
                    "tokens": { "input": 50, "output": 25, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    let r_after_del = sync_gemini_usage_from(&db8, gem_root.path())?;
    assert_eq!(r_after_del.imported, 1);
    assert!(
        r_after_del.suspected_duplicates >= 1 && !r_after_del.errors.is_empty(),
        "P2 #8: 纯账本时代歧义文件消失后仍须持续上报告警"
    );
    crate::services::session_usage::record_source_sync(&db8, "gemini", &Ok(r_after_del))?;
    let status: String = lock_conn!(db8.conn).query_row(
        "SELECT scan_status FROM usage_source_sync WHERE app_type = 'gemini'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(status, "scan_failed");

    // 5) P1 #2b & #4（同快照重复出现晋升无计数归档回退的新稳定 ID，及旧剪枝 `:unknown` 500/80 优先于单例存活修正 500/30）：
    let db4 = Database::memory()?;
    let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
        .unwrap()
        .timestamp();
    {
        let conn = lock_conn!(db4.conn);
        conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, cost_multiplier, latency_ms, status_code, created_at,
                    data_source, session_id, input_reported, output_reported, cache_read_reported, cost_complete
                 ) VALUES (
                    'gemini_session:p9-prune-4:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                    500, 80, 0, 0, '0', '0', '0', '0', '0', '1', 0, 200, ?1,
                    'gemini_session', 'p9-prune-4', 1, 1, 1, 1
                 )",
                [old_ts_secs],
            )?;
    }
    assert_eq!(db4.rollup_and_prune(30)?, 1);
    let p4 = root.path().join("session-p9-4.json");
    fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p9-prune-4",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 500, "output": 80, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 500, "output": 30, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db4, &p4, None, None)?, (1, 1));
    // 截断为仅剩旧无 ID 500/80 -> 必须命中精确 `prune_bound` 500/80，绝不覆盖存活 500/30（总额保持 110 而非 160）！
    fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p9-prune-4",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 500, "output": 80, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(sync_single_gemini_file(&db4, &p4, None, None)?, (0, 1));
    let sum4 = db4.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (sum4.total_requests, sum4.total_output_tokens),
        (2, 110),
        "P1 #4: 截断重放旧 500/80 必须优先绑定归档 500/80，绝不覆盖存活 500/30"
    );
    Ok(())
}
