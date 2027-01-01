use super::*;

#[test]
fn test_strip_model_date_suffix_is_utf8_safe() {
    assert_eq!(
        strip_model_date_suffix("模型-2026-05-14").as_deref(),
        Some("模型")
    );
    assert_eq!(strip_model_date_suffix("abc🚀12345678"), None);
}

#[test]
fn test_strip_model_date_suffix_handles_six_digit_yymmdd() {
    // 火山方舟 6 位 YYMMDD 后缀应被剥离（doubao 全系都用这种格式）。
    assert_eq!(
        strip_model_date_suffix("doubao-seed-2-1-pro-260628").as_deref(),
        Some("doubao-seed-2-1-pro")
    );
    assert_eq!(
        strip_model_date_suffix("doubao-seed-1-6-250615").as_deref(),
        Some("doubao-seed-1-6")
    );
    // 8 位 YYYYMMDD 仍照旧剥离。
    assert_eq!(
        strip_model_date_suffix("claude-3-5-sonnet-20241022").as_deref(),
        Some("claude-3-5-sonnet")
    );
    // 月/日非法的 6 位尾巴（版本号等）不剥离，避免误伤。
    assert_eq!(strip_model_date_suffix("foo-bar-123456"), None); // 月=34
    assert_eq!(strip_model_date_suffix("widget-209900"), None); // 月=99
    assert_eq!(strip_model_date_suffix("gizmo-251200"), None); // 日=00
}

#[test]
fn test_pricing_resolves_volcengine_dated_model_to_bare_seed_row() -> Result<(), AppError> {
    // 回归：火山真实用量带 6 位日期后缀（doubao-seed-2-1-pro-260628），
    // 必须能归一化命中定价表里的裸名 seed 行（doubao-seed-2-1-pro），否则成本显示 $0。
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);

    conn.execute(
        "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES ('doubao-seed-2-1-pro', 'Doubao Seed 2.1 Pro', '0.84', '4.2', '0.17', '0')",
        [],
    )?;

    let row = find_model_pricing_row(&conn, "doubao-seed-2-1-pro-260628")?;
    assert!(
        row.is_some(),
        "带日期的火山模型应通过 6 位日期剥离命中裸名定价行"
    );
    let (input, output, ..) = row.unwrap();
    assert_eq!(input, "0.84");
    assert_eq!(output, "4.2");

    Ok(())
}

#[test]
fn test_prefix_pricing_does_not_match_short_base_model_to_variant() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);

    conn.execute("DELETE FROM model_pricing WHERE model_id LIKE 'gpt-5%'", [])?;
    for (model_id, display_name) in [("gpt-5-mini", "GPT-5 Mini"), ("gpt-5-pro", "GPT-5 Pro")] {
        conn.execute(
            "INSERT INTO model_pricing (
                    model_id, display_name, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
                ) VALUES (?1, ?2, '1', '2', '0', '0')",
            params![model_id, display_name],
        )?;
    }

    let result = find_model_pricing_row(&conn, "gpt-5")?;
    assert!(
        result.is_none(),
        "缺少 gpt-5 基础定价时，不应前缀误匹配到 gpt-5-mini/gpt-5-pro"
    );

    Ok(())
}

#[test]
fn test_model_pricing_matching() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);

    // 准备额外定价数据，覆盖前缀/后缀清洗场景
    conn.execute(
        "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES (?, ?, ?, ?, ?, ?)",
        params![
            "claude-haiku-4.5",
            "Claude Haiku 4.5",
            "1.0",
            "2.0",
            "0.0",
            "0.0"
        ],
    )?;

    // 测试精确匹配（seed_model_pricing 已预置 claude-sonnet-4-5-20250929）
    let result = find_model_pricing_row(&conn, "claude-sonnet-4-5-20250929")?;
    assert!(
        result.is_some(),
        "应该能精确匹配 claude-sonnet-4-5-20250929"
    );

    // 清洗：去除前缀和冒号后缀
    let result = find_model_pricing_row(&conn, "anthropic/claude-haiku-4.5")?;
    assert!(
        result.is_some(),
        "带前缀的模型 anthropic/claude-haiku-4.5 应能匹配到 claude-haiku-4.5"
    );
    let result = find_model_pricing_row(&conn, "moonshotai/kimi-k2-0905:exa")?;
    assert!(
        result.is_some(),
        "带前缀+冒号后缀的模型应清洗后匹配到 kimi-k2-0905"
    );

    // 清洗：@ 替换为 -（seed_model_pricing 已预置 gpt-5.2-codex-low）
    let result = find_model_pricing_row(&conn, "gpt-5.2-codex@low")?;
    assert!(
        result.is_some(),
        "带 @ 分隔符的模型 gpt-5.2-codex@low 应能匹配到 gpt-5.2-codex-low"
    );
    let result = find_model_pricing_row(&conn, "OpenAI/GPT-5.5@HIGH")?;
    assert!(
        result.is_some(),
        "大小写混合的 GPT-5.5 模型应能归一化匹配到 gpt-5.5-high"
    );
    let result = find_model_pricing_row(&conn, "OpenAI/GPT-5.5-2026-05-14")?;
    assert!(
        result.is_some(),
        "OpenAI 日期后缀模型应能回退到 gpt-5.5 基础定价"
    );
    let result = find_model_pricing_row(&conn, "google/gemini-3-pro-preview-20260514")?;
    assert!(
        result.is_some(),
        "Gemini 日期后缀模型应能回退到 gemini-3-pro-preview 基础定价"
    );

    // Claude Desktop route 短 ID：应通过前缀匹配到带日期的定价
    let result = find_model_pricing_row(&conn, "claude-haiku-4-5")?;
    assert!(
        result.is_some(),
        "Claude Desktop 短路由 claude-haiku-4-5 应能匹配到 claude-haiku-4-5-20251001"
    );
    let result = find_model_pricing_row(&conn, "anthropic/claude-opus-4.8")?;
    assert!(
        result.is_some(),
        "聚合商点号格式 anthropic/claude-opus-4.8 应能匹配到 claude-opus-4-8"
    );

    // Claude Desktop 旧版/异常包装的非 Anthropic route：claude-gpt-5.5 → gpt-5.5
    let result = find_model_pricing_row(&conn, "claude-gpt-5.5")?;
    assert!(
        result.is_some(),
        "带 claude- 包装的非 Anthropic 模型应能剥离后匹配到真实模型定价"
    );

    // Bedrock/Vertex 常见形态：provider 前缀 + -vN 后缀 + :0 修饰
    let result = find_model_pricing_row(&conn, "global.anthropic.claude-haiku-4-5-20251001-v1:0")?;
    assert!(
        result.is_some(),
        "Bedrock/Vertex 风格 Claude 模型 ID 应能归一化到基础 Claude 模型定价"
    );
    let result = find_model_pricing_row(&conn, "global.anthropic.claude-opus-4-8-v1:0")?;
    assert!(
        result.is_some(),
        "Bedrock 风格 Claude Opus 4.8 模型 ID 应能归一化到基础 Claude 模型定价"
    );
    let result = find_model_pricing_row(&conn, "claude-opus-4-8@20260527")?;
    assert!(
        result.is_some(),
        "Vertex 风格 Claude Opus 4.8 模型 ID 应能归一化到基础 Claude 模型定价"
    );

    // Reasoning effort 后缀：没有专门价格时回退到基础模型
    let result = find_model_pricing_row(&conn, "gpt-5.4@low")?;
    assert!(
        result.is_some(),
        "缺少专门 effort 价格时应回退到 gpt-5.4 基础模型定价"
    );

    // Kimi Code 是订阅/额度模型，不应伪装成公开按 token 计费模型
    let result = find_model_pricing_row(&conn, "kimi-for-coding")?;
    assert!(result.is_none(), "kimi-for-coding 没有固定 token 单价");

    // 测试不存在的模型
    let result = find_model_pricing_row(&conn, "unknown-model-123")?;
    assert!(result.is_none(), "不应该匹配不存在的模型");

    Ok(())
}

#[test]
fn query_model_pricing_prefix_escapes_sql_like_wildcards() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    conn.execute(
            "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES ('gptX5-preview', 'Wrong Match', '99', '99'),
                    ('gpt_5-preview', 'Exact Underscore Match', '1', '2'),
                    ('gpt\\5-preview', 'Exact Backslash Match', '3', '4')",
            [],
        )?;

    let row = query_model_pricing_prefix(&conn, "gpt_5")?.expect("should match literal underscore");
    assert_eq!(row.0, "1");

    let backslash_row =
        query_model_pricing_prefix(&conn, "gpt\\5")?.expect("should match literal backslash");
    assert_eq!(backslash_row.0, "3");

    // `%` 不得作为通配符匹配无关模型
    assert!(query_model_pricing_prefix(&conn, "gpt%5")?.is_none());
    Ok(())
}
