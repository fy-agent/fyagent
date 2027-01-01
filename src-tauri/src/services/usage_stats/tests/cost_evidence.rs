use super::*;

#[test]
fn backfill_preserves_cost_incomplete_when_cache_read_unreported() -> Result<(), AppError> {
    let db = Database::memory()?;
    let now = chrono::Utc::now().timestamp();
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO model_pricing (
                    model_id, display_name, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
                 ) VALUES ('tier-backfill-model', 'Tier Backfill', '2.00', '8.00', '0.20', '0')",
            [],
        )?;
        for (req_id, app_type, data_source, cache_read_reported) in [
            ("codex-unrep", "codex", "codex_session", 0),
            ("gemini-unrep", "gemini", "gemini_session", 0),
            ("grok-unrep", "grokbuild", "grok_session", 0),
            ("codex-rep", "codex", "codex_session", 1),
        ] {
            conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                        latency_ms, status_code, created_at, data_source,
                        input_reported, output_reported, cache_read_reported, cost_complete
                     ) VALUES (?1, '_p', ?2, 'tier-backfill-model', 'tier-backfill-model',
                               1000, 100, 0, 0, '0', '0', '0', '0', '0',
                               0, 200, ?3, ?4, 1, 1, ?5, 0)",
                    params![req_id, app_type, now, data_source, cache_read_reported],
                )?;
        }
    }

    let conn = lock_conn!(db.conn);
    let updated = Database::backfill_missing_usage_costs_on_conn(&conn, None)?;
    assert_eq!(
        updated, 1,
        "仅 cache_read_reported=1 的行允许回填置位 cost_complete=1"
    );

    let read_row = |id: &str| -> (bool, bool, String) {
        conn.query_row(
            "SELECT cost_complete, cache_read_reported, total_cost_usd
                 FROM proxy_request_logs WHERE request_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    for id in ["codex-unrep", "gemini-unrep", "grok-unrep"] {
        let (complete, reported, _) = read_row(id);
        assert!(!complete, "{id} 不得被回填伪标为 cost_complete=1");
        assert!(!reported);
    }
    let (complete, reported, total) = read_row("codex-rep");
    assert!(complete);
    assert!(reported);
    assert_eq!(total, "0.002800");
    Ok(())
}

#[test]
fn backfill_requires_input_and_output_evidence_with_explicit_zero_controls() -> Result<(), AppError>
{
    let db = Database::memory()?;
    let now = chrono::Utc::now().timestamp();
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO model_pricing (
                    model_id, display_name, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
                 ) VALUES
                    ('p14-priced', 'P14 Priced', '2.00', '8.00', '0.20', '0'),
                    ('p14-free', 'P14 Free', '0', '0', '0', '0')",
            [],
        )?;
        let rows = [
            // (id, app, model, semantics, in, out, cr, in_rep, out_rep, cr_rep)
            (
                "gemini-missing-out",
                "gemini",
                "p14-priced",
                INPUT_TOKEN_SEMANTICS_LEGACY,
                1000,
                0,
                0,
                1,
                0,
                1,
            ),
            (
                "gemini-thoughts-only-missing-out",
                "gemini",
                "p14-priced",
                INPUT_TOKEN_SEMANTICS_LEGACY,
                1000,
                50,
                0,
                1,
                0,
                1,
            ),
            (
                "gemini-explicit-zero-out",
                "gemini",
                "p14-priced",
                INPUT_TOKEN_SEMANTICS_LEGACY,
                1000,
                0,
                0,
                1,
                1,
                1,
            ),
            (
                "gemini-missing-in",
                "gemini",
                "p14-priced",
                INPUT_TOKEN_SEMANTICS_LEGACY,
                0,
                200,
                0,
                0,
                1,
                1,
            ),
            (
                "gemini-explicit-zero-in",
                "gemini",
                "p14-priced",
                INPUT_TOKEN_SEMANTICS_LEGACY,
                0,
                200,
                0,
                1,
                1,
                0,
            ),
            (
                "claude-missing-out",
                "claude",
                "p14-priced",
                INPUT_TOKEN_SEMANTICS_FRESH,
                1000,
                0,
                0,
                1,
                0,
                0,
            ),
            (
                "claude-missing-in",
                "claude",
                "p14-priced",
                INPUT_TOKEN_SEMANTICS_FRESH,
                0,
                200,
                0,
                0,
                1,
                0,
            ),
            (
                "claude-explicit-zero-out",
                "claude",
                "p14-priced",
                INPUT_TOKEN_SEMANTICS_FRESH,
                1000,
                0,
                0,
                1,
                1,
                0,
            ),
            (
                "free-model-explicit-zero-rates",
                "gemini",
                "p14-free",
                INPUT_TOKEN_SEMANTICS_LEGACY,
                1000,
                0,
                0,
                1,
                0,
                0,
            ),
            (
                "unpriced-model-with-cache",
                "claude",
                "p14-missing-pricing",
                INPUT_TOKEN_SEMANTICS_FRESH,
                1000,
                200,
                50,
                1,
                1,
                1,
            ),
        ];
        for (id, app, model, sem, inp, out, cr, ir, or_, crr) in rows {
            conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_token_semantics, input_reported, output_reported, cache_read_reported,
                        total_cost_usd, cost_complete, latency_ms, status_code, created_at
                     ) VALUES (?1, 'p1', ?2, ?3, ?3, ?4, ?5, ?6, 0, ?7, ?8, ?9, ?10, '0', 0, 10, 200, ?11)",
                    params![id, app, model, inp, out, cr, sem, ir, or_, crr, now],
                )?;
        }
    }

    let conn = lock_conn!(db.conn);
    let updated = Database::backfill_missing_usage_costs_on_conn(&conn, None)?;
    assert_eq!(updated, 4);

    let complete_of = |id: &str| -> (bool, String) {
        conn.query_row(
            "SELECT cost_complete, total_cost_usd FROM proxy_request_logs WHERE request_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    for blocked in [
        "gemini-missing-out",
        "gemini-thoughts-only-missing-out",
        "gemini-missing-in",
        "claude-missing-out",
        "claude-missing-in",
        "unpriced-model-with-cache",
    ] {
        let (complete, _) = complete_of(blocked);
        assert!(
            !complete,
            "{blocked} 缺失计费分量证据或定价，不得标为完整计价"
        );
    }
    assert_eq!(
        complete_of("gemini-explicit-zero-out"),
        (true, "0.002000".to_string())
    );
    assert_eq!(
        complete_of("gemini-explicit-zero-in"),
        (true, "0.001600".to_string())
    );
    assert_eq!(
        complete_of("claude-explicit-zero-out"),
        (true, "0.002000".to_string())
    );
    assert_eq!(
        complete_of("free-model-explicit-zero-rates"),
        (true, "0.000000".to_string())
    );
    Ok(())
}

#[test]
fn legacy_null_cost_complete_positive_estimate_is_demoted_before_rollup() -> Result<(), AppError> {
    let db = Database::memory()?;
    let old_ts = chrono::Utc::now().timestamp() - 40 * 86400;
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO model_pricing (
                    model_id, display_name, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million
                 ) VALUES ('legacy-null-gem', 'Legacy Null Gem', '2.00', '8.00', '0.20')",
            [],
        )?;
        // 历史行：cost_complete IS NULL、有正数估算 total_cost_usd，但缺 cache_read_reported
        conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported,
                    total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source
                 ) VALUES ('legacy-null-est', '_gemini_session', 'gemini', 'legacy-null-gem', 'legacy-null-gem',
                           1000, 10, 0, 0, 1, 1, 0, '0.002080', NULL, 0, 200, ?1, 'gemini_session')",
                [old_ts],
            )?;
    }

    assert_eq!(db.rollup_and_prune(30)?, 1);

    let (request_count, priced_count): (i64, i64) = lock_conn!(db.conn).query_row(
        "SELECT request_count, priced_count FROM usage_daily_rollups
             WHERE model = 'legacy-null-gem'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (request_count, priced_count),
        (1, 0),
        "缺缓存证据的历史 NULL 估算行归档前必须降级为不完整，priced_count 应为 0"
    );

    // 无定价行对照：即使模型不在 model_pricing 中，历史 NULL 估算行缺缓存证据也必须
    // 降级为 cost_complete=0 并以 priced_count=0 归档。
    lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source
             ) VALUES ('legacy-null-unpriced', '_gemini_session', 'gemini', 'unpriced-legacy-gem', 'unpriced-legacy-gem',
                       1000, 10, 0, 0, 1, 1, 0, '0.002080', NULL, 0, 200, ?1, 'gemini_session')",
            [old_ts],
        )?;
    assert_eq!(db.rollup_and_prune(30)?, 1);
    let (unpriced_req, unpriced_priced): (i64, i64) = lock_conn!(db.conn).query_row(
        "SELECT request_count, priced_count FROM usage_daily_rollups
             WHERE model = 'unpriced-legacy-gem'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
        (unpriced_req, unpriced_priced),
        (1, 0),
        "无本地定价行的缺缓存历史 NULL 估算行也必须归档为 priced_count=0"
    );

    // 无定价 + 仅 thoughts 填充 output_tokens=50（output_reported=0, cache_read_reported=1）：
    // 即使缓存已上报且 output_tokens > 0，缺少 output_reported 仍须在无定价时降级为 0 且归档为 priced_count=0。
    lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source
             ) VALUES ('legacy-null-thoughts-only', '_gemini_session', 'gemini', 'unpriced-thoughts-gem', 'unpriced-thoughts-gem',
                       1000, 50, 0, 0, 1, 0, 1, '0.002080', NULL, 0, 200, ?1, 'gemini_session')",
            [old_ts],
        )?;
    assert_eq!(db.rollup_and_prune(30)?, 1);
    let (thoughts_req, thoughts_priced): (i64, i64) = lock_conn!(db.conn).query_row(
        "SELECT request_count, priced_count FROM usage_daily_rollups
             WHERE model = 'unpriced-thoughts-gem'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert_eq!(
            (thoughts_req, thoughts_priced),
            (1, 0),
            "无定价且仅含 thoughts（output_reported=0, output_tokens=50）的历史 NULL 估算行必须归档为 priced_count=0"
        );
    Ok(())
}

#[test]
fn v27_legacy_cost_complete_null_preserved_and_backfilled_with_tariff_while_v28_thoughts_only_demoted(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (
                    model_id, display_name, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
                 ) VALUES ('gemini-2.5-pro', 'Gemini 2.5 Pro', '1.25', '10.0', '0.31', '0')",
            [],
        )?;
        // 1) v27 迁移已计价行：cost_complete IS NULL, input=1000, output=50, cache_read=100,
        //    cache_read_reported=1, input_reported=0, output_reported=0（本地存在价目表时打开详情或归档前 backfill 不得降级！）
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, cost_multiplier, created_at,
                    input_reported, output_reported, cache_read_reported, cost_complete
                 ) VALUES (
                    'v27-priced-with-tariff', 'p1', 'gemini', 'gemini-2.5-pro',
                    1000, 50, 100, 0,
                    '0.001656', 10, 200, '1.0', 1700000100,
                    0, 0, 1, NULL
                 )",
            [],
        )?;
        // 2) v27 迁移零价待回填行：同等完整正数证据但 total_cost_usd='0' -> 必须正常回填并置 cost_complete=1！
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, cost_multiplier, created_at,
                    input_reported, output_reported, cache_read_reported, cost_complete
                 ) VALUES (
                    'v27-zero-with-tariff', 'p1', 'gemini', 'gemini-2.5-pro',
                    1000, 50, 100, 0,
                    '0', 10, 200, '1.0', 1700000101,
                    0, 0, 1, NULL
                 )",
            [],
        )?;
        // 3) 无本地价目表的 v27 已计价行对照
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, cost_multiplier, created_at,
                    input_reported, output_reported, cache_read_reported, cost_complete
                 ) VALUES (
                    'v27-priced-no-tariff', 'p1', 'gemini', 'custom-unpriced-v27-model',
                    1000, 50, 100, 0,
                    '0.002000', 10, 200, '1.0', 1700000102,
                    0, 0, 1, NULL
                 )",
            [],
        )?;
        // 4) v28 负向对照：input_reported=1, output_reported=0（纯思考 token 不完整行）必须降级为 cost_complete=0！
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, cost_multiplier, created_at,
                    input_reported, output_reported, cache_read_reported, cost_complete
                 ) VALUES (
                    'v28-thoughts-only-control', 'p1', 'gemini', 'gemini-2.5-pro',
                    1000, 50, 100, 0,
                    '0.001656', 10, 200, '1.0', 1700000103,
                    1, 0, 1, NULL
                 )",
            [],
        )?;
    }

    let d1 = db.get_request_detail("v27-priced-with-tariff")?.unwrap();
    assert!(
        d1.cost_complete,
        "Pass-14 P1 #1: v27 已计价行在本地有价目表时不得丢失覆盖"
    );

    let d2 = db.get_request_detail("v27-zero-with-tariff")?.unwrap();
    assert!(
        d2.cost_complete,
        "Pass-14 P1 #1: v27 零价正数证据行应正常回填为完整计价"
    );
    assert!(d2.total_cost_usd.parse::<f64>().unwrap() > 0.0);

    let d3 = db.get_request_detail("v27-priced-no-tariff")?.unwrap();
    assert!(d3.cost_complete, "无本地价目表时 v27 已计价行继续保留覆盖");

    let d4 = db.get_request_detail("v28-thoughts-only-control")?.unwrap();
    assert!(
        !d4.cost_complete,
        "v28 (1,0) 纯思考负向对照必须降级为未完成计价"
    );

    let summary = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
    assert_eq!(summary.total_requests, 4);
    let priced_sql = crate::services::sql_helpers::usage_priced_sql("l");
    let priced_cnt: i64 = lock_conn!(db.conn).query_row(
            &format!(
                "SELECT COUNT(*) FROM proxy_request_logs l WHERE l.app_type = 'gemini' AND {priced_sql}"
            ),
            [],
            |r| r.get(0),
        )?;
    assert_eq!(priced_cnt, 3);
    assert_eq!(db.rollup_and_prune(30)?, 4);
    let rollup_priced_cnt: i64 = lock_conn!(db.conn).query_row(
        "SELECT COALESCE(SUM(priced_count), 0) FROM usage_daily_rollups WHERE app_type = 'gemini'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(rollup_priced_cnt, 3);
    Ok(())
}
