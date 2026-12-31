#![cfg(test)]
use super::*;

#[test]
fn gemini_pass14_static_verification_regressions() -> Result<(), AppError> {
    let old_ts = "2025-06-15T12:00:00Z";
    let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
        .unwrap()
        .timestamp();
    let root = tempfile::tempdir().expect("gem root p14");

    // 1) P1 #3：旧版 `:unknown` 剪枝 -> 无 ID 重放绑定 `prune_bound` -> 新稳定 ID 晋升 -> 恢复原始无 ID 文件，
    //    必须保留反向映射保持 1 请求 / 80 输出（同时不同稳定 ID 仍正常计入）！
    let db3 = Database::memory()?;
    lock_conn!(db3.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES (
                'gemini_session:p14-s3:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                400, 80, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'gemini_session', 'p14-s3'
            )",
            [old_ts_secs],
        )?;
    assert_eq!(db3.rollup_and_prune(30)?, 1);
    let p3 = root.path().join("session-p14-3.json");
    let idless_doc3 = serde_json::json!({
        "sessionId": "p14-s3",
        "messages": [{
            "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
            "tokens": { "input": 400, "output": 80, "cached": 0 }
        }]
    })
    .to_string();
    let stable_doc3 = serde_json::json!({
            "sessionId": "p14-s3",
            "messages": [{
                "type": "gemini", "id": "msg-b3", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 400, "output": 80, "cached": 0 }
            }]
        })
        .to_string();
    fs::write(&p3, &idless_doc3).unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db3, &p3, None, None)?.imported,
        0
    );
    fs::write(&p3, &stable_doc3).unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db3, &p3, None, None)?.imported,
        0
    );
    fs::write(&p3, &idless_doc3).unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db3, &p3, None, None)?.imported,
        0
    );
    let sum3 = db3.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!((sum3.total_requests, sum3.total_output_tokens), (1, 80));

    // 2) P1 #4：`[stable X=10, ID-less=200]` -> `[stable X=10, stable B=200]` -> 剪枝 -> 仅恢复 `[ID-less=200]`
    //    （原别名为 `base#1`），必须跨整组找到已归档关联所有者 B，保持 2 / 210！
    let db4 = Database::memory()?;
    let p4 = root.path().join("session-p14-4.json");
    fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p14-s4",
                "messages": [
                    { "type": "gemini", "id": "x-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db4, &p4, None, None)?.imported,
        2
    );
    fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p14-s4",
                "messages": [
                    { "type": "gemini", "id": "x-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "b-200", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    let _ = sync_single_gemini_file_detailed(&db4, &p4, None, None)?;
    assert_eq!(db4.rollup_and_prune(30)?, 2);
    fs::write(
        &p4,
        serde_json::json!({
            "sessionId": "p14-s4",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db4, &p4, None, None)?.imported,
        0
    );
    let sum4 = db4.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!((sum4.total_requests, sum4.total_output_tokens), (2, 210));

    // 3) P1 #8：剪枝 1 条旧 `:unknown=10` 后恢复同秒异内容 `[A, B]`（其一消费未绑定别名，另一 H 入库），
    //    剪枝 H -> H 单独带稳定 ID 晋升其归档 -> H 单独无 ID 重放 -> 恢复 `[A, B]` 无 ID，必须保持 2 / 20！
    let db8 = Database::memory()?;
    lock_conn!(db8.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES (
                'gemini_session:p14-s8:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                100, 10, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'gemini_session', 'p14-s8'
            )",
            [old_ts_secs],
        )?;
    assert_eq!(db8.rollup_and_prune(30)?, 1);
    let p8 = root.path().join("session-p14-8.json");
    let both8 = serde_json::json!({
        "sessionId": "p14-s8",
        "messages": [
            { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "alpha",
              "tokens": { "input": 100, "output": 10, "cached": 0 } },
            { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "omega",
              "tokens": { "input": 100, "output": 10, "cached": 0 } }
        ]
    })
    .to_string();
    fs::write(&p8, &both8).unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db8, &p8, None, None)?.imported,
        1
    );
    let imported_req8: String = lock_conn!(db8.conn).query_row(
        "SELECT request_id FROM proxy_request_logs WHERE data_source = 'gemini_session'",
        [],
        |r| r.get(0),
    )?;
    let alpha_base = gemini_message_fallback_identity(
        "p14-s8",
        &serde_json::json!({ "timestamp": old_ts, "content": "alpha" }),
    )
    .base_key;
    let h_content = if imported_req8 == alpha_base {
        "alpha"
    } else {
        "omega"
    };
    assert_eq!(db8.rollup_and_prune(30)?, 1);
    fs::write(
            &p8,
            serde_json::json!({
                "sessionId": "p14-s8",
                "messages": [{
                    "type": "gemini", "id": "h-stable", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": h_content,
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db8, &p8, None, None)?.imported,
        0
    );
    fs::write(
            &p8,
            serde_json::json!({
                "sessionId": "p14-s8",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": h_content,
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db8, &p8, None, None)?.imported,
        0
    );
    fs::write(&p8, &both8).unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db8, &p8, None, None)?.imported,
        0
    );
    let sum8 = db8.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!((sum8.total_requests, sum8.total_output_tokens), (2, 20));

    // 4) P1 #9：同整数秒不同亚秒时刻 `.100Z` 草稿（10 -> 200 + 晚到 ID）与 `.900Z` 无关稳定兄弟 S=30 共存，
    //    不得因整数秒比较误否决草稿重键晋升，保持 2 / 230！
    let db9 = Database::memory()?;
    let p9 = root.path().join("session-p14-9.json");
    fs::write(
            &p9,
            serde_json::json!({
                "sessionId": "p14-s9",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": "2025-06-15T12:00:00.100Z", "content": "draft",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "sib-900", "model": "gemini-2.5-pro", "timestamp": "2025-06-15T12:00:00.900Z", "content": "other",
                      "tokens": { "input": 100, "output": 30, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db9, &p9, None, None)?.imported,
        2
    );
    fs::write(
            &p9,
            serde_json::json!({
                "sessionId": "p14-s9",
                "messages": [
                    { "type": "gemini", "id": "draft-final", "model": "gemini-2.5-pro", "timestamp": "2025-06-15T12:00:00.100Z", "content": "draft full final answer",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "id": "sib-900", "model": "gemini-2.5-pro", "timestamp": "2025-06-15T12:00:00.900Z", "content": "other",
                      "tokens": { "input": 100, "output": 30, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    let _ = sync_single_gemini_file_detailed(&db9, &p9, None, None)?;
    let sum9 = db9.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!((sum9.total_requests, sum9.total_output_tokens), (2, 230));

    // 5) P1 #10：未匹配的 `partial_zero`（`{"input":0}`）在已剪枝与未剪枝两种情形下均不得投机晋升或劫持无关无 ID B=200！
    for prune_b in [true, false] {
        let db10 = Database::memory()?;
        let p10 = root.path().join(format!("session-p14-10-{prune_b}.json"));
        fs::write(
                &p10,
                serde_json::json!({
                    "sessionId": "p14-s10",
                    "messages": [{
                        "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                        "tokens": { "input": 100, "output": 200, "cached": 0 }
                    }]
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db10, &p10, None, None)?.imported,
            1
        );
        if prune_b {
            assert_eq!(db10.rollup_and_prune(30)?, 1);
        }
        fs::write(
                &p10,
                serde_json::json!({
                    "sessionId": "p14-s10",
                    "messages": [{
                        "type": "gemini", "id": "new-a", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                        "tokens": { "input": 0 }
                    }]
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db10, &p10, None, None)?.imported,
            0
        );
        fs::write(
                &p10,
                serde_json::json!({
                    "sessionId": "p14-s10",
                    "messages": [
                        { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 200, "cached": 0 } },
                        { "type": "gemini", "id": "new-a", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 10, "cached": 0 } }
                    ]
                })
                .to_string(),
            )
            .unwrap();
        let _ = sync_single_gemini_file_detailed(&db10, &p10, None, None)?;
        let sum10 = db10.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!((sum10.total_requests, sum10.total_output_tokens), (2, 210));
    }

    // 6) P1 #11：旧版已在升级前完成首次重放，库内同时存在已归档字面 `unknown=10`（原始 `semantic_id=base`）
    //    与存活无 ID `base=200` 时，重扫 `[ID-less=200, stable unknown=10]` 必须修复并保持 2 / 210！
    let db11 = Database::memory()?;
    let p11 = root.path().join("session-p14-11.json");
    fs::write(
            &p11,
            serde_json::json!({
                "sessionId": "p14-s11",
                "messages": [{
                    "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db11, &p11, None, None)?.imported,
        1
    );
    assert_eq!(db11.rollup_and_prune(30)?, 1);
    let replay11 = serde_json::json!({
            "sessionId": "p14-s11",
            "messages": [
                { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 200, "cached": 0 } },
                { "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 10, "cached": 0 } }
            ]
        })
        .to_string();
    fs::write(&p11, &replay11).unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db11, &p11, None, None)?.imported,
        1
    );
    let base11 = gemini_message_fallback_identity(
        "p14-s11",
        &serde_json::json!({ "timestamp": old_ts, "content": "same" }),
    )
    .base_key;
    lock_conn!(db11.conn).execute(
        "UPDATE session_usage_dedup SET semantic_id = ?1
             WHERE request_id = 'gemini_session:p14-s11:unknown'",
        [&base11],
    )?;
    assert_eq!(
        sync_single_gemini_file_detailed(&db11, &p11, None, None)?.imported,
        0
    );
    let sum11 = db11.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!((sum11.total_requests, sum11.total_output_tokens), (2, 210));

    // 7) Pass-15 P1 #4：普通归档键占用预留：`[10] -> prune -> [200, 10] -> prune -> [200, 10]`
    //    新鲜 200 必须避开已被归档 10 占用的 rank0 分配到 `base#1`，二次剪枝后保留 2 个独立账本键且重放保持 2 / 210！
    let db15_4 = Database::memory()?;
    let p15_4 = root.path().join("session-p15-4.json");
    fs::write(
        &p15_4,
        serde_json::json!({
            "sessionId": "p15-s4",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db15_4, &p15_4, None, None)?.imported,
        1
    );
    assert_eq!(db15_4.rollup_and_prune(30)?, 1);

    let two_doc_15_4 = serde_json::json!({
        "sessionId": "p15-s4",
        "messages": [
            { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
              "tokens": { "input": 100, "output": 200, "cached": 0 } },
            { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
              "tokens": { "input": 100, "output": 10, "cached": 0 } }
        ]
    })
    .to_string();
    fs::write(&p15_4, &two_doc_15_4).unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db15_4, &p15_4, None, None)?.imported,
        1
    );
    assert_eq!(db15_4.rollup_and_prune(30)?, 1);

    let dedup_key_cnt: i64 = lock_conn!(db15_4.conn).query_row(
        "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = 'gemini_session'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(
        dedup_key_cnt, 2,
        "Pass-15 P1 #4: 二次剪枝后必须保有 rank0 与 rank1 两个独立账本键"
    );

    assert_eq!(
        sync_single_gemini_file_detailed(&db15_4, &p15_4, None, None)?.imported,
        0
    );
    assert_eq!(
        sync_single_gemini_file_detailed(&db15_4, &p15_4, None, None)?.imported,
        0
    );
    let sum15_4 = db15_4.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (sum15_4.total_requests, sum15_4.total_output_tokens),
        (2, 210)
    );

    // 8) Pass-16 P1 #3：存活无账本 `gemini_session:s:unknown` 直接一步桥接至稳定 `B=200`（无中间无 ID 快照过渡），
    //    随后无论存活或剪枝后回滚无 ID `[200]`，均须通过规范反向别名命中 `B` 并保持 1 / 200！
    for prune_after_bridge in [false, true] {
        let db16_3 = Database::memory()?;
        let sid16_3 = format!("p16-s3-{prune_after_bridge}");
        let p16_3 = root.path().join(format!("session-{sid16_3}.json"));
        let old_ts_epoch = chrono::DateTime::parse_from_rfc3339(old_ts)
            .unwrap()
            .timestamp();
        lock_conn!(db16_3.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (?1, '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                          100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'gemini_session', ?3)",
                rusqlite::params![
                    format!("gemini_session:{sid16_3}:unknown"),
                    old_ts_epoch,
                    &sid16_3
                ],
            )?;
        fs::write(
                &p16_3,
                serde_json::json!({
                    "sessionId": sid16_3,
                    "messages": [{
                        "id": "B", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                        "tokens": { "input": 100, "output": 200, "cached": 0 }
                    }]
                })
                .to_string(),
            )
            .unwrap();
        let _ = sync_single_gemini_file_detailed(&db16_3, &p16_3, None, None)?;
        if prune_after_bridge {
            assert_eq!(db16_3.rollup_and_prune(30)?, 1);
        }
        fs::write(
                &p16_3,
                serde_json::json!({
                    "sessionId": sid16_3,
                    "messages": [{
                        "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                        "tokens": { "input": 100, "output": 200, "cached": 0 }
                    }]
                })
                .to_string(),
            )
            .unwrap();
        let r16_3 = sync_single_gemini_file_detailed(&db16_3, &p16_3, None, None)?;
        assert_eq!(
            (r16_3.imported, r16_3.suspected_duplicates),
            (0, 0),
            "prune={prune_after_bridge}, r16_3={r16_3:?}"
        );
        let sum16_3 = db16_3.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
                (sum16_3.total_requests, sum16_3.total_output_tokens),
                (1, 200),
                "Pass-16 P1 #3 (prune={prune_after_bridge}): 直接桥接稳定 B 后回滚无 ID 必须保持 1 / 200"
            );
    }

    // 9) Pass-16 P1 #4：普通归档晋升稳定 ID 必须继承已保存的计数器：
    //    `[10] -> prune -> [stable B=10] -> [200, 10]`（两条均无 ID）必须零告警导入新 200，合计 2 / 210！
    let db16_4 = Database::memory()?;
    let p16_4 = root.path().join("session-p16-4.json");
    fs::write(
        &p16_4,
        serde_json::json!({
            "sessionId": "p16-s4",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db16_4, &p16_4, None, None)?.imported,
        1
    );
    assert_eq!(db16_4.rollup_and_prune(30)?, 1);

    fs::write(
            &p16_4,
            serde_json::json!({
                "sessionId": "p16-s4",
                "messages": [{
                    "id": "B", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db16_4, &p16_4, None, None)?.imported,
        0
    );

    fs::write(
            &p16_4,
            serde_json::json!({
                "sessionId": "p16-s4",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
    let r16_4 = sync_single_gemini_file_detailed(&db16_4, &p16_4, None, None)?;
    assert_eq!(
        (r16_4.imported, r16_4.suspected_duplicates),
        (1, 0),
        "Pass-16 P1 #4: 普通归档晋升 B 后无 ID 扩容 [200, 10] 必须零歧义导入 200: {r16_4:?}"
    );
    let sum16_4 = db16_4.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (sum16_4.total_requests, sum16_4.total_output_tokens),
        (2, 210)
    );

    // 10) Pass-16 P1 #5：首次旧版剪枝别名查找亦必须严格区分模型大小写：
    //     旧版无账本 `gemini-2.5-pro` 剪枝后，首次扫描大写 `GEMINI-2.5-PRO` 绝不得消费小写归档记录（合计 2 / 400）！
    let db16_5 = Database::memory()?;
    let p16_5 = root.path().join("session-p16-5.json");
    let old_ts_epoch_5 = chrono::DateTime::parse_from_rfc3339(old_ts)
        .unwrap()
        .timestamp();
    lock_conn!(db16_5.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES ('gemini_session:p16-s5:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                      100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'gemini_session', 'p16-s5')",
            [old_ts_epoch_5],
        )?;
    assert_eq!(db16_5.rollup_and_prune(30)?, 1);
    fs::write(
        &p16_5,
        serde_json::json!({
            "sessionId": "p16-s5",
            "messages": [{
                "type": "gemini", "model": "GEMINI-2.5-PRO", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        sync_single_gemini_file_detailed(&db16_5, &p16_5, None, None)?.imported,
        1
    );
    let sum16_5 = db16_5.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(
        (sum16_5.total_requests, sum16_5.total_output_tokens),
        (2, 400),
        "Pass-16 P1 #5: 首次大写模型扫描不得消费小写旧版剪枝别名"
    );

    // 11) Pass-17 P1 #1：位于分阶 1（`[stable A=10, stable B=200]`）的旧版存活无账本 `unknown=200` 直接桥接至稳定 `B`：
    //     反向别名必须基于未分阶 `base_key` 分配（严禁生成 `base#1#1` 嵌套 rank），且存活/剪枝后回放 `[stable A=10, ID-less 200]` 均须保持 2 / 210！
    for prune_after_bridge in [false, true] {
        let db17_1 = Database::memory()?;
        let sid17_1 = format!("p17-s1-{prune_after_bridge}");
        let p17_1 = root.path().join(format!("session-{sid17_1}.json"));
        let old_ts_epoch_17 = chrono::DateTime::parse_from_rfc3339(old_ts)
            .unwrap()
            .timestamp();
        lock_conn!(db17_1.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (?1, '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                          100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'gemini_session', ?3)",
                rusqlite::params![
                    format!("gemini_session:{sid17_1}:unknown"),
                    old_ts_epoch_17,
                    &sid17_1
                ],
            )?;
        fs::write(
                &p17_1,
                serde_json::json!({
                    "sessionId": sid17_1,
                    "messages": [
                        { "id": "A", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 10, "cached": 0 } },
                        { "id": "B", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 200, "cached": 0 } }
                    ]
                })
                .to_string(),
            )
            .unwrap();
        let _ = sync_single_gemini_file_detailed(&db17_1, &p17_1, None, None)?;

        let bad_nested_rank: i64 = lock_conn!(db17_1.conn).query_row(
            "SELECT COUNT(*) FROM session_usage_dedup
                 WHERE data_source = 'gemini_session' AND request_id GLOB '*#*#*'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            bad_nested_rank, 0,
            "Pass-17 P1 #1: 严禁在去重账本中生成 base#1#1 嵌套分阶别名"
        );

        if prune_after_bridge {
            assert_eq!(db17_1.rollup_and_prune(30)?, 2);
        }
        fs::write(
                &p17_1,
                serde_json::json!({
                    "sessionId": sid17_1,
                    "messages": [
                        { "id": "A", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 10, "cached": 0 } },
                        { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 200, "cached": 0 } }
                    ]
                })
                .to_string(),
            )
            .unwrap();
        let r17_1 = sync_single_gemini_file_detailed(&db17_1, &p17_1, None, None)?;
        assert_eq!(
            (r17_1.imported, r17_1.suspected_duplicates),
            (0, 0),
            "prune={prune_after_bridge}, r17_1={r17_1:?}"
        );
        let sum17_1 = db17_1.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
                (sum17_1.total_requests, sum17_1.total_output_tokens),
                (2, 210),
                "Pass-17 P1 #1 (prune={prune_after_bridge}): 分阶 1 直接桥接稳定 B 后回放 [A=10, ID-less 200] 必须保持 2 / 210"
            );
    }

    Ok(())
}
