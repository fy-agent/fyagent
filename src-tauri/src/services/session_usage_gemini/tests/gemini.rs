#![cfg(test)]
use super::*;

#[test]
fn gemini_bridges_legacy_unknown_live_row_and_handles_simultaneous_id_and_token_growth(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().join("session-bridge.json");
    let ts_dt = chrono::Utc::now() - chrono::Duration::hours(2);
    let ts_str = ts_dt.to_rfc3339();
    let ts_secs = ts_dt.timestamp();

    // 1) 存活的旧版 gemini_session:S:unknown 行：重触文件后应就地迁移而不重复成两行
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported,
                    total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
                 ) VALUES ('gemini_session:bridge-s:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                           100, 10, 0, 0, 1, 1, 1, '0.0005', 1, 0, 200, ?1, 'gemini_session', 'bridge-s')",
                [ts_secs],
            )?;
    }
    let doc_no_id = serde_json::json!({
        "sessionId": "bridge-s",
        "messages": [{
            "type": "gemini",
            "model": "gemini-2.5-pro",
            "timestamp": ts_str,
            "content": "partial",
            "tokens": { "input": 100, "output": 10, "cached": 0 }
        }]
    });
    fs::write(&path, doc_no_id.to_string()).unwrap();
    let _ = sync_single_gemini_file(&db, &path, None, None)?;

    // 2) 同时增加 tokens (100/10 -> 100/200) 且补出稳定 ID：仍应合并为 1 行！
    let doc_with_id_and_growth = serde_json::json!({
        "sessionId": "bridge-s",
        "messages": [{
            "type": "gemini",
            "id": "late-m1",
            "model": "gemini-2.5-pro",
            "timestamp": ts_str,
            "content": "partial -> final",
            "tokens": { "input": 100, "output": 200, "cached": 0 }
        }]
    });
    fs::write(&path, doc_with_id_and_growth.to_string()).unwrap();
    let _ = sync_single_gemini_file(&db, &path, None, None)?;

    let (count, req_id, out_tokens): (i64, String, i64) = lock_conn!(db.conn).query_row(
        "SELECT COUNT(*), MIN(request_id), SUM(output_tokens) FROM proxy_request_logs",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(
        count, 1,
        "旧版 unknown 行与同时变更 ID/token 后必须收敛为 1 行"
    );
    assert_eq!(req_id, "gemini_session:bridge-s:late-m1");
    assert_eq!(out_tokens, 200);

    // 3) Pass 7 P1 #11：同时间戳下并存 1 条旧无 ID 遗留 unknown 行(100/10) 与 1 条全新稳定 ID 兄弟(300/50)，
    //    无关稳定 ID 兄弟绝不得阻断旧无 ID 行桥接 live legacy unknown 行（总计 2 条，而非 3 条）！
    let db_sib = Database::memory()?;
    let path_sib = root.path().join("session-bridge-sib.json");
    lock_conn!(db_sib.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
             ) VALUES ('gemini_session:bridge-sib-s:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                       100, 10, 0, 0, 1, 1, 1, '0.0005', 1, 0, 200, ?1, 'gemini_session', 'bridge-sib-s')",
            [ts_secs],
        )?;
    let doc_with_stable_sib = serde_json::json!({
        "sessionId": "bridge-sib-s",
        "messages": [
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts_str,
                "content": "legacy turn",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            },
            {
                "type": "gemini",
                "id": "m-distinct-stable",
                "model": "gemini-2.5-pro",
                "timestamp": ts_str,
                "content": "distinct stable sibling",
                "tokens": { "input": 300, "output": 50, "cached": 0 }
            }
        ]
    });
    fs::write(&path_sib, doc_with_stable_sib.to_string()).unwrap();
    let _ = sync_single_gemini_file(&db_sib, &path_sib, None, None)?;
    let (sib_cnt, sib_out): (i64, i64) = lock_conn!(db_sib.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'bridge-sib-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (sib_cnt, sib_out),
        (2, 60),
        "同时间戳存在无关稳定 ID 兄弟时仍应桥接旧版 unknown 行，不得残留成 3 行"
    );
    Ok(())
}

#[test]
fn gemini_thoughts_only_missing_output_and_legacy_null_estimate_stay_incomplete(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().join("session-thoughts.json");
    lock_conn!(db.conn).execute(
        "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million
             ) VALUES ('gem-p13', 'Gem P13', '2.0', '8.0', '0.2')",
        [],
    )?;

    // 1) 仅有 thoughts=50、缺少 output 字段：output_reported=false，不得标为完整计价
    let thoughts_only = serde_json::json!({
        "sessionId": "p13-s",
        "messages": [{
            "type": "gemini",
            "id": "m-thoughts",
            "model": "gem-p13",
            "tokens": { "input": 1000, "cached": 0, "thoughts": 50 }
        }]
    });
    fs::write(&path, thoughts_only.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));
    let (out_tok, out_rep, complete): (i64, bool, bool) = lock_conn!(db.conn).query_row(
        "SELECT output_tokens, output_reported, cost_complete FROM proxy_request_logs
             WHERE request_id = 'gemini_session:p13-s:m-thoughts'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    assert_eq!(out_tok, 50);
    assert!(!out_rep);
    assert!(
        !complete,
        "缺 output 字段仅含 thoughts 时 cost_complete 必须为 0"
    );

    // 2) 旧版 NULL cost_complete 且带正数估算、缺缓存证据的同数值重扫：不得升为 1，必须降为 0
    lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
             ) VALUES ('gemini_session:p13-s:m-null', '_gemini_session', 'gemini', 'gem-p13', 'gem-p13',
                       1000, 10, 0, 0, 1, 1, 0, '0.002080', NULL, 0, 200, 1700000000, 'gemini_session', 'p13-s')",
            [],
        )?;
    let rescan_null = serde_json::json!({
        "sessionId": "p13-s",
        "messages": [{
            "type": "gemini",
            "id": "m-null",
            "model": "gem-p13",
            "tokens": { "input": 1000, "output": 10 }
        }]
    });
    fs::write(&path, rescan_null.to_string()).unwrap();
    let _ = sync_single_gemini_file(&db, &path, None, None)?;
    let null_complete: Option<bool> = lock_conn!(db.conn).query_row(
        "SELECT cost_complete FROM proxy_request_logs
             WHERE request_id = 'gemini_session:p13-s:m-null'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        null_complete,
        Some(false),
        "历史 NULL 估算行缺缓存证据重扫后必须落为 0，不得升为 1"
    );
    Ok(())
}

#[test]
fn legacy_gemini_unknown_pruned_before_rescan_does_not_double_count() -> Result<(), AppError> {
    // 复现 P1 #2a：旧版 gemini_session:S:unknown 行先被 rollup_and_prune(30) 剪枝，
    // 之后未改动的无 ID 源文件再被重扫，绝不能在新哈希键下重复入账。
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().join("session-legacy-prune.json");
    let old_dt = chrono::Utc::now() - chrono::Duration::days(40);
    let old_ts = old_dt.timestamp();

    lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
             ) VALUES ('gemini_session:legacy-prune-s:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                       400, 80, 0, 0, 1, 1, 1, '0.002', 1, 0, 200, ?1, 'gemini_session', 'legacy-prune-s')",
            [old_ts],
        )?;

    assert_eq!(db.rollup_and_prune(30)?, 1);

    let doc = serde_json::json!({
        "sessionId": "legacy-prune-s",
        "messages": [
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": old_dt.to_rfc3339(),
                "content": "old answer",
                "tokens": { "input": 400, "output": 80, "cached": 0 }
            },
            {
                "type": "gemini",
                "id": "m-new-stable-same-sec",
                "model": "gemini-2.5-pro",
                "timestamp": old_dt.to_rfc3339(),
                "content": "brand new stable-id answer in same second",
                "tokens": { "input": 300, "output": 50, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": old_dt.to_rfc3339(),
                "content": "second distinct idless answer in same second",
                "tokens": { "input": 200, "output": 30, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": old_dt.to_rfc3339(),
                "content": "second identical-counts idless answer in same second",
                "tokens": { "input": 400, "output": 80, "cached": 0 }
            }
        ]
    });
    fs::write(&path, doc.to_string()).unwrap();
    assert_eq!(
        sync_single_gemini_file(&db, &path, None, None)?,
        (3, 1),
        "仅 1 条已剪枝的旧无 ID 400/80 被消费跳过，同秒的新稳定 ID 与新无 ID 消息都必须导入"
    );
    assert_eq!(db.rollup_and_prune(30)?, 3);

    // 二次重扫（文件再触碰）后 4 条消息全部保持稳定，不再新增任何记录
    assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (0, 4));
    assert_eq!(db.rollup_and_prune(30)?, 0);

    let s = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (
            s.total_requests,
            s.total_input_tokens,
            s.total_output_tokens
        ),
        (4, 1300, 240)
    );

    // 场景 B（Pass 5 P1 #3）：先剪枝唯一 1 条旧无 ID 400/80 行，首轮仅重放该无 ID 消息（原地 1 对 1 绑定），
    // 随后文件仅给这同一条消息补上稳定 ID -> 必须命中原地绑定的 semantic_id 并跳过，总计仍为 400/80！
    let db_late = Database::memory()?;
    let path_late = root.path().join("session-legacy-prune-late-id.json");
    lock_conn!(db_late.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
             ) VALUES ('gemini_session:legacy-late-s:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                       400, 80, 0, 0, 1, 1, 1, '0.002', 1, 0, 200, ?1, 'gemini_session', 'legacy-late-s')",
            [old_ts],
        )?;
    assert_eq!(db_late.rollup_and_prune(30)?, 1);

    let doc_only_old = serde_json::json!({
        "sessionId": "legacy-late-s",
        "messages": [{
            "type": "gemini",
            "model": "gemini-2.5-pro",
            "timestamp": old_dt.to_rfc3339(),
            "content": "old unique answer",
            "tokens": { "input": 400, "output": 80, "cached": 0 }
        }]
    });
    fs::write(&path_late, doc_only_old.to_string()).unwrap();
    assert_eq!(
        sync_single_gemini_file(&db_late, &path_late, None, None)?,
        (0, 1)
    );

    let doc_with_late_id = serde_json::json!({
        "sessionId": "legacy-late-s",
        "messages": [{
            "type": "gemini",
            "id": "m-late-arrived-id",
            "model": "gemini-2.5-pro",
            "timestamp": old_dt.to_rfc3339(),
            "content": "old unique answer",
            "tokens": { "input": 400, "output": 80, "cached": 0 }
        }]
    });
    fs::write(&path_late, doc_with_late_id.to_string()).unwrap();
    assert_eq!(
        sync_single_gemini_file(&db_late, &path_late, None, None)?,
        (0, 1),
        "唯一重放绑定后再给同一消息补上稳定 ID，不得绕过旧别名而双算"
    );
    let s_late = db_late.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (
            s_late.total_requests,
            s_late.total_input_tokens,
            s_late.total_output_tokens
        ),
        (1, 400, 80)
    );
    Ok(())
}

#[test]
fn gemini_same_timestamp_distinct_content_prefix_truncation_does_not_collide_or_hijack(
) -> Result<(), AppError> {
    // 复现 P1 #2b：同时间戳、不同内容的两条无 ID 消息 A(output=10) 与 B(output=200)；
    // 截断 A 后仅保留 B 并给 B 补出稳定 ID 时，B 必须命中自己的行，不得劫持 A 的行。
    let db = Database::memory()?;
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().join("session-collision.json");
    let ts = "2026-01-01T12:00:00Z";

    let doc_ab = serde_json::json!({
        "sessionId": "coll-s",
        "messages": [
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "alpha",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "beta",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }
        ]
    });
    fs::write(&path, doc_ab.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (2, 0));

    // 截断 A，仅保留 B 并赋予 ID "id-b"：应仅迁移 B，A 保持完整 10 output 不被覆盖
    let doc_b = serde_json::json!({
        "sessionId": "coll-s",
        "messages": [{
            "type": "gemini",
            "id": "id-b",
            "model": "gemini-2.5-pro",
            "timestamp": ts,
            "content": "beta",
            "tokens": { "input": 100, "output": 200, "cached": 0 }
        }]
    });
    fs::write(&path, doc_b.to_string()).unwrap();
    let _ = sync_single_gemini_file(&db, &path, None, None)?;

    let (count, sum_out, b_out): (i64, i64, i64) = {
        let conn = lock_conn!(db.conn);
        let total: (i64, i64) = conn.query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let b: i64 = conn.query_row(
                "SELECT output_tokens FROM proxy_request_logs WHERE request_id = 'gemini_session:coll-s:id-b'",
                [],
                |r| r.get(0),
            )?;
        (total.0, total.1, b)
    };
    assert_eq!(count, 2, "A 与 B 各自保留 1 行，不得多算或互相覆盖");
    assert_eq!(sum_out, 210);
    assert_eq!(b_out, 200);

    // 同时间戳且同内容碰撞组（A output=10, B output=200）：截断 A 并给 B 补出 ID，
    // 必须收窄到 B(#1)，绝不劫持 A(rank 0)！
    let path2 = root.path().join("session-same-content-collision.json");
    let doc_same_ab = serde_json::json!({
        "sessionId": "coll-same-s",
        "messages": [
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }
        ]
    });
    fs::write(&path2, doc_same_ab.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path2, None, None)?, (2, 0));

    // 中间态（Finding #4）：截断 A 后仅剩仍无 ID 的 B(200) 先扫描一次，
    // B 必须先在碰撞组中绑定到自身 `#1` 存活行，绝不把 A(10) 覆写成 200（总计须为 210 而非 400）！
    let doc_same_b_idless = serde_json::json!({
        "sessionId": "coll-same-s",
        "messages": [{
            "type": "gemini",
            "model": "gemini-2.5-pro",
            "timestamp": ts,
            "content": "same",
            "tokens": { "input": 100, "output": 200, "cached": 0 }
        }]
    });
    fs::write(&path2, doc_same_b_idless.to_string()).unwrap();
    let _ = sync_single_gemini_file(&db, &path2, None, None)?;
    let (mid_cnt, mid_sum): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'coll-same-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (mid_cnt, mid_sum),
        (2, 210),
        "无 ID 中间态扫描截断前缀后不得把 B(200) 覆盖到 A(10) 上"
    );

    let doc_same_b = serde_json::json!({
        "sessionId": "coll-same-s",
        "messages": [{
            "type": "gemini",
            "id": "id-same-b",
            "model": "gemini-2.5-pro",
            "timestamp": ts,
            "content": "same",
            "tokens": { "input": 100, "output": 200, "cached": 0 }
        }]
    });
    fs::write(&path2, doc_same_b.to_string()).unwrap();
    let _ = sync_single_gemini_file(&db, &path2, None, None)?;

    let same_rows: Vec<(String, i64)> = {
        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT request_id, output_tokens FROM proxy_request_logs
                 WHERE session_id = 'coll-same-s' ORDER BY output_tokens",
        )?;
        let mapped = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        mapped
    };
    assert_eq!(same_rows.len(), 2, "同内容碰撞组截断重键后仍应保留 2 行");
    assert_eq!(same_rows[0].1, 10, "A(output=10) 不得被 B 劫持");
    assert_eq!(
        same_rows[1],
        ("gemini_session:coll-same-s:id-same-b".to_string(), 200)
    );

    // 场景 C（Pass 5 P1 #4）：同时间戳同内容 2 条无 ID 消息保持原序，仅修正 A 的 output 10 -> 11，
    // B 保持 200 -> 全组 2 趟消解先匹配 B(#1)，再把 A(11) 1 对 1 绑定回 rank 0，总计 2 行 211（而非 3 行 221）！
    let path3 = root.path().join("session-same-content-correct.json");
    let doc_corr_init = serde_json::json!({
        "sessionId": "coll-corr-s",
        "messages": [
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }
        ]
    });
    fs::write(&path3, doc_corr_init.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path3, None, None)?, (2, 0));

    let doc_corr_updated = serde_json::json!({
        "sessionId": "coll-corr-s",
        "messages": [
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 11, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }
        ]
    });
    fs::write(&path3, doc_corr_updated.to_string()).unwrap();
    let _ = sync_single_gemini_file(&db, &path3, None, None)?;
    let (corr_cnt, corr_sum): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'coll-corr-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (corr_cnt, corr_sum),
        (2, 211),
        "同内容碰撞组内单条计数修正（10->11）不得分配第 3 行"
    );

    // 场景 D（Pass 6 P1 #4）：同内容碰撞组 [A=10, B=200] 缩减为仅剩改后的 [A=11]（1 个未匹配入参 vs 2 个未匹配存活行），
    // 必须判定为 Ambiguous：保留既有 [10, 200] 两行不动（总计 210，绝非伪造第 3 行变成 221），并上报不确定性！
    let path4 = root.path().join("session-same-content-shrink-ambig.json");
    let doc_shrink_init = serde_json::json!({
        "sessionId": "coll-shrink-s",
        "messages": [
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }
        ]
    });
    fs::write(&path4, doc_shrink_init.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path4, None, None)?, (2, 0));

    let doc_shrink_ambig = serde_json::json!({
        "sessionId": "coll-shrink-s",
        "messages": [{
            "type": "gemini",
            "model": "gemini-2.5-pro",
            "timestamp": ts,
            "content": "same",
            "tokens": { "input": 100, "output": 11, "cached": 0 }
        }]
    });
    fs::write(&path4, doc_shrink_ambig.to_string()).unwrap();
    let r_ambig = sync_single_gemini_file_detailed(&db, &path4, None, None)?;
    assert_eq!(r_ambig.imported, 0, "歧义缩减修正绝不可伪造第 3 行");
    assert!(r_ambig.suspected_duplicates >= 1 && !r_ambig.errors.is_empty());
    let (sh_cnt, sh_sum): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'coll-shrink-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (sh_cnt, sh_sum),
        (2, 210),
        "歧义缩减时必须完好保留既有 [10, 200] 两行"
    );

    // 场景 E（Pass 7 P1 #7）：[B=200] -> [A=10, B=200]（库中 SQL 序为 [base=B(200), #1=A(10)]）
    // -> 两项同时修改为 [A=11, B=201]：绝不可按 request_id 字典序拉链错位覆写为 200+201=401，
    // 必须判定为 Ambiguous 保留既有 [200, 10] 两行（210）并上报不确定性！
    let path5 = root.path().join("session-no-zip.json");
    let doc_z1 = serde_json::json!({
        "sessionId": "coll-nozip-s",
        "messages": [{
            "type": "gemini",
            "model": "gemini-2.5-pro",
            "timestamp": ts,
            "content": "same",
            "tokens": { "input": 100, "output": 200, "cached": 0 }
        }]
    });
    fs::write(&path5, doc_z1.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path5, None, None)?, (1, 0));

    let doc_z2 = serde_json::json!({
        "sessionId": "coll-nozip-s",
        "messages": [
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }
        ]
    });
    fs::write(&path5, doc_z2.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path5, None, None)?, (1, 1));

    let doc_z3 = serde_json::json!({
        "sessionId": "coll-nozip-s",
        "messages": [
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 11, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 201, "cached": 0 }
            }
        ]
    });
    fs::write(&path5, doc_z3.to_string()).unwrap();
    let r_nozip = sync_single_gemini_file_detailed(&db, &path5, None, None)?;
    assert_eq!(r_nozip.imported, 0);
    assert!(r_nozip.suspected_duplicates >= 2 && !r_nozip.errors.is_empty());
    let (nz_cnt, nz_sum): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'coll-nozip-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!(
        (nz_cnt, nz_sum),
        (2, 210),
        "两项同时修改时绝不可按 request_id 字典序拉链覆写成 401"
    );

    // 场景 F（Pass 7 P1 #6）：先导入无 ID B=200，再恢复 [A=10(带稳定 ID), B=200(仍无 ID)]，
    // B 已认领存活 rank 0，A 绝不可命中 B 的 rank 0 账本而被吞掉（必须保留 2 行 210）；
    // 以及 [10, 200] 缩减为带新稳定 ID 的 [11] 时必须上报 Ambiguous，而非静默命中 rank 0 账本！
    let path6 = root.path().join("session-claimed-ledger.json");
    let doc_f1 = serde_json::json!({
        "sessionId": "coll-claim-s",
        "messages": [{
            "type": "gemini",
            "model": "gemini-2.5-pro",
            "timestamp": ts,
            "content": "same",
            "tokens": { "input": 100, "output": 200, "cached": 0 }
        }]
    });
    fs::write(&path6, doc_f1.to_string()).unwrap();
    assert_eq!(sync_single_gemini_file(&db, &path6, None, None)?, (1, 0));

    let doc_f2 = serde_json::json!({
        "sessionId": "coll-claim-s",
        "messages": [
            {
                "type": "gemini",
                "id": "m-new-a-10",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            },
            {
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }
        ]
    });
    fs::write(&path6, doc_f2.to_string()).unwrap();
    assert_eq!(
        sync_single_gemini_file(&db, &path6, None, None)?,
        (1, 1),
        "A(带稳定 ID) 不得复用存活兄弟 B 的 rank 0 账本键而被静默吞掉"
    );
    let (f_cnt, f_sum): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'coll-claim-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
    assert_eq!((f_cnt, f_sum), (2, 210));

    // 缩减 [10, 200] 为带新稳定 ID 的 [11] -> 必须上报 Ambiguous
    let doc_shrink_id = serde_json::json!({
        "sessionId": "coll-shrink-s",
        "messages": [{
            "type": "gemini",
            "id": "m-ambig-11",
            "model": "gemini-2.5-pro",
            "timestamp": ts,
            "content": "same",
            "tokens": { "input": 100, "output": 11, "cached": 0 }
        }]
    });
    fs::write(&path4, doc_shrink_id.to_string()).unwrap();
    let r_shrink_id = sync_single_gemini_file_detailed(&db, &path4, None, None)?;
    assert_eq!(r_shrink_id.imported, 0);
    assert!(
        r_shrink_id.suspected_duplicates >= 1 && !r_shrink_id.errors.is_empty(),
        "缩减碰撞组并补出新稳定 ID 发生计数歧义时，必须暴露 Ambiguous 而不得被 rank 0 账本掩盖"
    );
    Ok(())
}
