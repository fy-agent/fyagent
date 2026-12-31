use super::*;

#[test]
fn test_backfill_missing_usage_costs_uses_new_gpt_5_5_pricing() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "codex-gpt-5-5-zero-cost",
            "codex",
            "_codex_session",
            "gpt-5.5",
            "codex_session",
            1000,
            1_000_000,
            1_000_000,
            0,
            0,
            200,
            "0",
        )?;
    }

    assert_eq!(db.backfill_missing_usage_costs()?, 1);

    let conn = lock_conn!(db.conn);
    let (input_cost, output_cost, total_cost): (String, String, String) = conn.query_row(
        "SELECT input_cost_usd, output_cost_usd, total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'codex-gpt-5-5-zero-cost'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(input_cost, "5.000000");
    assert_eq!(output_cost, "30.000000");
    assert_eq!(total_cost, "35.000000");

    Ok(())
}

#[test]
fn test_backfill_new_anthropic_openai_pricing_after_upgrade() -> Result<(), AppError> {
    let db = Database::memory()?;
    let cases = [
        (
            "anthropic/claude-opus-5.5",
            "claude",
            1_000_000,
            ["4.000000", "20.000000", "0.200000", "5.000000", "29.200000"],
        ),
        (
            "OpenAI/GPT-6-SOL@HIGH",
            "codex",
            3_000_000,
            ["2.000000", "10.000000", "0.200000", "2.500000", "14.700000"],
        ),
        (
            "OpenAI/GPT-6.1-SOL@HIGH",
            "codex",
            3_000_000,
            ["2.000000", "10.000000", "0.100000", "2.500000", "14.600000"],
        ),
        (
            "gpt-6-luna",
            "codex",
            3_000_000,
            ["0.100000", "0.500000", "0.010000", "0.125000", "0.735000"],
        ),
        (
            "gpt-5.6-cyber",
            "codex",
            3_000_000,
            [
                "12.500000",
                "75.000000",
                "1.250000",
                "15.625000",
                "104.375000",
            ],
        ),
        // Pro 系列无缓存折扣，缓存列记 0
        (
            "gpt-5.5-pro",
            "codex",
            3_000_000,
            [
                "30.000000",
                "180.000000",
                "0.000000",
                "0.000000",
                "210.000000",
            ],
        ),
        // 剥日期后缀后精确命中 gpt-4o-mini，不会落到更短的 gpt-4o
        (
            "gpt-4o-mini-2024-07-18",
            "codex",
            3_000_000,
            ["0.150000", "0.600000", "0.075000", "0.000000", "0.825000"],
        ),
    ];
    {
        let conn = lock_conn!(db.conn);
        // Simulate an existing database with unpriced usage before the update.
        conn.execute(
            "DELETE FROM model_pricing WHERE model_id IN
                 ('claude-opus-5-5', 'gpt-6-sol', 'gpt-6.1-sol', 'gpt-6-luna', 'gpt-5.6-cyber',
                  'gpt-5.5-pro', 'gpt-4o-mini')",
            [],
        )?;
        for (model, app, input, _) in &cases {
            insert_usage_log(
                &conn, model, app, "p1", model, "proxy", 1000, *input, 1_000_000, 1_000_000,
                1_000_000, 200, "0",
            )?;
        }
        conn.execute(
            "UPDATE proxy_request_logs SET input_token_semantics = ?1",
            [INPUT_TOKEN_SEMANTICS_TOTAL],
        )?;
    }
    assert_eq!(db.backfill_missing_usage_costs()?, 0);
    db.ensure_model_pricing_seeded()?;
    assert_eq!(db.backfill_missing_usage_costs()?, cases.len() as u64);

    let conn = lock_conn!(db.conn);
    for (model, _, _, expected) in cases {
        let costs: [String; 5] = conn.query_row(
            "SELECT input_cost_usd, output_cost_usd, cache_read_cost_usd,
                        cache_creation_cost_usd, total_cost_usd
                 FROM proxy_request_logs WHERE request_id = ?1",
            [model],
            |row| {
                Ok([
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ])
            },
        )?;
        assert_eq!(costs, expected, "{model}");
    }
    Ok(())
}

#[test]
fn test_backfill_distinguishes_legacy_and_total_cache_semantics() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        // v12 mirror row: input = fresh + read; creation was reported separately.
        insert_usage_log(
            &conn,
            "legacy-cache-semantics",
            "codex",
            "p1",
            "gpt-5.5",
            "proxy",
            1000,
            800_000,
            0,
            600_000,
            200_000,
            200,
            "0",
        )?;
        // v13 proxy row: input = fresh + read + creation.
        insert_usage_log(
            &conn,
            "total-cache-semantics",
            "codex",
            "p1",
            "gpt-5.5",
            "proxy",
            1001,
            1_000_000,
            0,
            600_000,
            200_000,
            200,
            "0",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs
                 SET input_token_semantics = ?1
                 WHERE request_id = 'total-cache-semantics'",
            [INPUT_TOKEN_SEMANTICS_TOTAL],
        )?;
    }

    assert_eq!(db.backfill_missing_usage_costs()?, 2);

    let conn = lock_conn!(db.conn);
    let mut stmt = conn.prepare(
        "SELECT request_id, input_cost_usd
             FROM proxy_request_logs
             WHERE request_id IN ('legacy-cache-semantics', 'total-cache-semantics')
             ORDER BY request_id",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        rows,
        vec![
            ("legacy-cache-semantics".to_string(), "1.000000".to_string()),
            ("total-cache-semantics".to_string(), "1.000000".to_string()),
        ]
    );

    Ok(())
}

#[test]
fn test_backfill_deducts_cache_read_for_grokbuild_total_rows() -> Result<(), AppError> {
    // 回归：回填侧的 cache-inclusive 判定曾硬编码 codex|gemini 漏掉
    // grokbuild，导致 TOTAL 行按全量 input 计价、cache_read 双算。
    // 判定收敛到 sql_helpers::is_cache_inclusive_app 后按 450 fresh 计价。
    let db = Database::memory()?;
    {
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "grokbuild-total-backfill",
            "grokbuild",
            "_grok_session",
            "grok-4.5",
            "grok_session",
            1000,
            700,
            100,
            250,
            0,
            200,
            "0",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs
                 SET input_token_semantics = ?1
                 WHERE request_id = 'grokbuild-total-backfill'",
            [INPUT_TOKEN_SEMANTICS_TOTAL],
        )?;
    }

    assert_eq!(db.backfill_missing_usage_costs()?, 1);

    let conn = lock_conn!(db.conn);
    let (input_cost, cache_read_cost, total_cost): (String, String, String) = conn.query_row(
        "SELECT input_cost_usd, cache_read_cost_usd, total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'grokbuild-total-backfill'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    // grok-4.5 定价 2/6/0.30：input = (700-250)×2/1M，cache_read = 250×0.3/1M
    assert_eq!(input_cost, "0.000900");
    assert_eq!(cache_read_cost, "0.000075");
    assert_eq!(total_cost, "0.001575");
    Ok(())
}

#[test]
fn test_backfill_missing_usage_costs_uses_stored_multiplier() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "codex-gpt-5-5-multiplier",
            "codex",
            "_codex_session",
            "gpt-5.5",
            "codex_session",
            1000,
            1_000_000,
            0,
            0,
            0,
            200,
            "0",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs
                 SET cost_multiplier = '1.5'
                 WHERE request_id = 'codex-gpt-5-5-multiplier'",
            [],
        )?;
    }

    assert_eq!(db.backfill_missing_usage_costs()?, 1);

    let conn = lock_conn!(db.conn);
    let (input_cost, total_cost): (String, String) = conn.query_row(
        "SELECT input_cost_usd, total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'codex-gpt-5-5-multiplier'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(input_cost, "5.000000");
    assert_eq!(total_cost, "7.500000");

    Ok(())
}

#[test]
fn test_backfill_missing_usage_costs_falls_back_to_request_model() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (
                    'codex-request-model-fallback', '_codex_session', 'codex', 'unknown', 'gpt-5.5',
                    1000000, 0, 0, 0,
                    1, 1, 1,
                    '0', '0', '0', '0',
                    '0', 100, 200, 1000, 'codex_session'
                )",
            [],
        )?;
    }

    assert_eq!(db.backfill_missing_usage_costs()?, 1);

    let conn = lock_conn!(db.conn);
    let total_cost: String = conn.query_row(
        "SELECT total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'codex-request-model-fallback'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(total_cost, "5.000000");

    Ok(())
}

#[test]
fn test_backfill_skips_request_model_fallback_for_real_unpriced_model() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        // 路由接管场景：model 是上游回显的真实模型（缺定价），request_model
        // 是客户端别名（有定价）。回填不得按别名定价，必须保持 0 成本等待补价。
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (
                    'takeover-unpriced-model', 'provider-1', 'claude',
                    'takeover-real-model-unpriced', 'claude-sonnet-4-6',
                    1000000, 0, 0, 0,
                    1, 1,
                    '0', '0', '0', '0',
                    '0', 100, 200, 1000, 'proxy'
                )",
            [],
        )?;
    }

    // request_model（claude-sonnet-4-6）有定价，但 model 是真实模型名：不得回退
    assert_eq!(db.backfill_missing_usage_costs()?, 0);

    {
        let conn = lock_conn!(db.conn);
        let total_cost: String = conn.query_row(
            "SELECT total_cost_usd
                 FROM proxy_request_logs WHERE request_id = 'takeover-unpriced-model'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(total_cost, "0");

        // 补上真实模型定价后，回填必须按真实模型价格修复（0 成本行未被污染固化）
        conn.execute(
                "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('takeover-real-model-unpriced', 'Takeover Real Model', '0.6', '2.5')",
                [],
            )?;
    }

    assert_eq!(db.backfill_missing_usage_costs()?, 1);

    let conn = lock_conn!(db.conn);
    let total_cost: String = conn.query_row(
        "SELECT total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'takeover-unpriced-model'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(total_cost, "0.600000");

    Ok(())
}

#[test]
fn test_backfill_uses_persisted_pricing_model() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        // request 计价模式 + 接管：写入时锚定出站模型 kimi-k2-novel（当时缺价），
        // 但上游回显了别名 → model/request_model 都是 claude-sonnet-4-6（有定价）。
        // 回填必须按落库的 pricing_model 重算，不得换用 model 列的别名价格。
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model, pricing_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (
                    'persisted-pricing-model', 'provider-1', 'claude',
                    'claude-sonnet-4-6', 'claude-sonnet-4-6', 'kimi-k2-novel',
                    1000000, 0, 0, 0,
                    1, 1,
                    '0', '0', '0', '0',
                    '0', 100, 200, 1000, 'proxy'
                )",
            [],
        )?;
    }

    // pricing_model（kimi-k2-novel）缺价：不得回退到 model 列的别名价格
    assert_eq!(db.backfill_missing_usage_costs()?, 0);

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('kimi-k2-novel', 'Kimi K2 Novel', '0.6', '2.5')",
                [],
            )?;
    }

    // 按 pricing_model 也能定位到该行（model/request_model 都不是 kimi-k2-novel）
    assert_eq!(
        db.backfill_missing_usage_costs_for_model("kimi-k2-novel")?,
        1
    );

    let conn = lock_conn!(db.conn);
    let total_cost: String = conn.query_row(
        "SELECT total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'persisted-pricing-model'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(total_cost, "0.600000");

    Ok(())
}

#[test]
fn test_scoped_backfill_matches_raw_alias_rows() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        // 代理日志按上游原文落库：带路由前缀和 :free 后缀的别名形式。
        // 精准回填的筛选必须归一化后匹配，否则这类行要等全量回填才更新。
        insert_usage_log(
            &conn,
            "openrouter-alias-zero-cost",
            "claude",
            "provider-1",
            "openrouter/moonshot/kimi-k2-novel:free",
            "proxy",
            1000,
            1_000_000,
            0,
            0,
            0,
            200,
            "0",
        )?;
    }

    // 定价缺失时不应回填
    assert_eq!(db.backfill_missing_usage_costs()?, 0);

    {
        let conn = lock_conn!(db.conn);
        conn.execute(
                "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('kimi-k2-novel', 'Kimi K2 Novel', '0.6', '2.5')",
                [],
            )?;
    }

    // 按归一化 ID 精准回填，应命中以原始别名落库的行
    assert_eq!(
        db.backfill_missing_usage_costs_for_model("kimi-k2-novel")?,
        1
    );

    let conn = lock_conn!(db.conn);
    let total_cost: String = conn.query_row(
        "SELECT total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'openrouter-alias-zero-cost'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(total_cost, "0.600000");

    Ok(())
}

#[test]
fn test_backfill_missing_usage_costs_keeps_claude_fresh_input() -> Result<(), AppError> {
    let db = Database::memory()?;

    {
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "claude-cache-fresh-input",
            "claude",
            "_session",
            "claude-haiku-4-5",
            "session_log",
            1000,
            100,
            0,
            200,
            0,
            200,
            "0",
        )?;
    }

    assert_eq!(db.backfill_missing_usage_costs()?, 1);

    let conn = lock_conn!(db.conn);
    let (input_cost, cache_read_cost, total_cost): (String, String, String) = conn.query_row(
        "SELECT input_cost_usd, cache_read_cost_usd, total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'claude-cache-fresh-input'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(input_cost, "0.000100");
    assert_eq!(cache_read_cost, "0.000020");
    assert_eq!(total_cost, "0.000120");

    Ok(())
}
