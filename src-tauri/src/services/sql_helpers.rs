//! SQL fragment helpers shared across usage aggregation queries.
//!
//! Anthropic reports `input_tokens` as fresh (cache reads counted
//! separately); OpenAI Responses API and Google Gemini's
//! `promptTokenCount` both include the cached portion. Any aggregation
//! summing `input_tokens` across providers must route through
//! [`fresh_input_sql`] to recover a consistent semantics.

/// Set of `app_type` values whose stored `input_tokens` already includes
/// `cache_read_tokens`. Aggregations subtract cache reads from these rows
/// to recover the fresh-input semantics used by Claude.
///
/// Why list providers explicitly: new providers default to the
/// Claude-style "input excludes cache" semantics, which is safer if the
/// caller forgets to update this list. The wrong direction (a new OpenAI-
/// style provider not added here) shows up loudly as a too-low cache hit
/// rate, which is easier to catch than the silent over-deduction that
/// would happen with the opposite default.
/// 单一语义集（SSOT）：写入侧（proxy logger/calculator）、回填侧
/// （usage_stats 成本重算）与展示侧（本文件的 SQL 归一）都必须引用这里，
/// 防止同一语义散落多处后新增 app 时漏改（grokbuild 曾在回填侧漏掉）。
/// 前端 `src/types/usage.ts` 的同名常量是跨语言的对应物，改动须同步。
pub(crate) const CACHE_INCLUSIVE_APP_TYPES: &[&str] = &["codex", "gemini", "grokbuild"];

/// `app_type` 的存储 `input_tokens` 是否已包含 cache read/write。
pub(crate) fn is_cache_inclusive_app(app_type: &str) -> bool {
    CACHE_INCLUSIVE_APP_TYPES.contains(&app_type)
}

pub(crate) const INPUT_TOKEN_SEMANTICS_LEGACY: i64 = 0;
pub(crate) const INPUT_TOKEN_SEMANTICS_TOTAL: i64 = 1;
pub(crate) const INPUT_TOKEN_SEMANTICS_FRESH: i64 = 2;

/// Build an SQL expression that returns the cache-normalized `input_tokens`
/// for a single row in `proxy_request_logs` or `usage_daily_rollups`.
///
/// Legacy rows subtract cache reads only. New total-inclusive rows subtract
/// both cache reads and writes. Rollups normalized to fresh input are returned
/// unchanged.
///
/// Pass an empty string to reference the columns directly (no alias),
/// or a table alias such as `"l"` to emit `l.input_tokens` style references.
pub fn fresh_input_sql(alias: &str) -> String {
    let prefix = if alias.is_empty() {
        String::new()
    } else {
        format!("{alias}.")
    };
    let app_type_list = CACHE_INCLUSIVE_APP_TYPES
        .iter()
        .map(|t| format!("'{t}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "CASE \
              WHEN {prefix}input_token_semantics = {INPUT_TOKEN_SEMANTICS_FRESH} THEN {prefix}input_tokens \
              WHEN {prefix}app_type IN ({app_type_list}) \
                   AND {prefix}input_token_semantics = {INPUT_TOKEN_SEMANTICS_TOTAL} \
                   AND {prefix}input_tokens >= ({prefix}cache_read_tokens + {prefix}cache_creation_tokens) \
              THEN ({prefix}input_tokens - {prefix}cache_read_tokens - {prefix}cache_creation_tokens) \
              WHEN {prefix}app_type IN ({app_type_list}) \
                   AND {prefix}input_token_semantics = {INPUT_TOKEN_SEMANTICS_LEGACY} \
                   AND {prefix}input_tokens >= {prefix}cache_read_tokens \
              THEN ({prefix}input_tokens - {prefix}cache_read_tokens) \
              ELSE {prefix}input_tokens END"
    )
}

/// Dashboard evidence predicates are also applied before compaction, while
/// each request still has its original input semantics and field presence.
fn cache_inclusive_app_sql(alias: &str) -> String {
    let apps = CACHE_INCLUSIVE_APP_TYPES
        .iter()
        .map(|app| format!("'{app}'"))
        .collect::<Vec<_>>()
        .join(",");
    format!("{alias}.app_type IN ({apps})")
}

fn inclusive_input_sql(alias: &str) -> String {
    let app = cache_inclusive_app_sql(alias);
    format!("({app} AND {alias}.input_token_semantics <> {INPUT_TOKEN_SEMANTICS_FRESH})")
}

pub(crate) fn usage_rate_denominator_reported_sql(alias: &str) -> String {
    let inclusive = inclusive_input_sql(alias);
    format!(
        "(({alias}.input_reported OR {alias}.input_tokens > 0) AND
            ({inclusive} OR {alias}.cache_creation_reported OR {alias}.cache_creation_tokens > 0))"
    )
}

pub(crate) fn usage_priced_sql(alias: &str) -> String {
    // Legacy Grok session totals can be positive lower bounds without local pricing.
    // Legacy rows with NULL cost_complete must also have complete token evidence:
    // - cache-inclusive rows with input_tokens > 0 require cache_read evidence;
    // - v28+ I/O-evidence-tracked rows (carrying input_reported or output_reported)
    //   require both input_reported and output_reported so thoughts-only Gemini rows
    //   (input_reported = 1, output_reported = 0, output_tokens > 0) are never treated as priced,
    //   while v27 rows (cache_read_reported = 1, input_reported = 0, output_reported = 0)
    //   remain valid when both input_tokens > 0 and output_tokens > 0.
    let inclusive = inclusive_input_sql(alias);
    format!("(COALESCE({alias}.cost_complete,
        CAST({alias}.total_cost_usd AS REAL) > 0
        AND ({alias}.data_source <> 'grok_session' OR
            CAST({alias}.input_cost_usd AS REAL) > 0 OR CAST({alias}.output_cost_usd AS REAL) > 0 OR
            CAST({alias}.cache_read_cost_usd AS REAL) > 0)
        AND (NOT {inclusive} OR {alias}.input_tokens = 0 OR
            ({alias}.cache_read_reported OR {alias}.cache_read_tokens > 0))
        AND ({alias}.input_reported OR {alias}.input_tokens > 0)
        AND ({alias}.output_reported OR {alias}.output_tokens > 0)
        AND (NOT ({alias}.input_reported OR {alias}.output_reported)
             OR ({alias}.input_reported AND {alias}.output_reported))) OR
        trim({alias}.cost_multiplier) = '0' OR
        (trim({alias}.cost_multiplier) GLOB '0.0*' AND trim(substr(trim({alias}.cost_multiplier), 3), '0') = ''))")
}

pub(crate) fn usage_fresh_input_reported_sql(alias: &str) -> String {
    let inclusive = inclusive_input_sql(alias);
    format!(
        "(({alias}.input_reported OR {alias}.input_tokens > 0) AND
        (NOT {inclusive} OR {alias}.input_tokens = 0 OR
            ({alias}.cache_read_reported OR {alias}.cache_read_tokens > 0)))"
    )
}

/// v27 normalized every archive to FRESH, even when the original inclusive
/// input could not be split into cache buckets. Only one-request archives
/// still give us evidence about the individual request.
pub(crate) fn rollup_fresh_input_reported_sql(alias: &str) -> String {
    let detail_known = usage_fresh_input_reported_sql(alias);
    let inclusive_app = cache_inclusive_app_sql(alias);
    format!(
        "COALESCE({alias}.fresh_input_reported, {alias}.request_count = 1 AND {detail_known}
        AND ({alias}.input_token_semantics <> {INPUT_TOKEN_SEMANTICS_FRESH} OR NOT ({inclusive_app})
            OR ({alias}.cache_read_reported OR {alias}.cache_read_tokens > 0)), 0)"
    )
}

pub(crate) fn rollup_priced_count_sql(alias: &str) -> String {
    format!("COALESCE({alias}.priced_count, {alias}.request_count = 1
        AND {alias}.provider_id <> '_grok_session' AND CAST({alias}.total_cost_usd AS REAL) > 0, 0)")
}

pub(crate) fn unmetered_error_sql(alias: &str) -> String {
    format!(
        "({alias}.status_code >= 400 \
         AND {alias}.input_tokens = 0 AND {alias}.output_tokens = 0 \
         AND {alias}.cache_read_tokens = 0 AND {alias}.cache_creation_tokens = 0 \
         AND NOT {alias}.input_reported AND NOT {alias}.output_reported \
         AND NOT {alias}.cache_read_reported AND NOT {alias}.cache_creation_reported)"
    )
}

pub(crate) fn usage_total_reported_sql(alias: &str) -> String {
    let inclusive = inclusive_input_sql(alias);
    format!("(({alias}.input_reported OR {alias}.input_tokens > 0)
        AND ({alias}.output_reported OR {alias}.output_tokens > 0)
        AND ({inclusive} OR (({alias}.cache_read_reported OR {alias}.cache_read_tokens > 0)
                         AND ({alias}.cache_creation_reported OR {alias}.cache_creation_tokens > 0))))")
}

/// 单行的「真实消耗 Tokens」：新增输入 + 输出 + 缓存写入 + 缓存命中。
///
/// 与 `usage_stats::derive_real_total_and_hit_rate`（指标卡 / 趋势图）同口径，
/// 供应商、模型等分组统计的 `total_tokens` 都用它，保证各行之和等于顶部总数。
pub fn real_total_tokens_sql(alias: &str) -> String {
    let prefix = if alias.is_empty() {
        String::new()
    } else {
        format!("{alias}.")
    };
    let fresh_input = fresh_input_sql(alias);
    format!(
        "(({fresh_input}) + {prefix}output_tokens \
          + {prefix}cache_creation_tokens + {prefix}cache_read_tokens)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn setup_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE proxy_request_logs (
                request_id TEXT PRIMARY KEY,
                app_type TEXT NOT NULL,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                output_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                input_token_semantics INTEGER NOT NULL DEFAULT 0
            );",
        )
        .unwrap();
        conn
    }

    #[test]
    fn fresh_input_with_alias_emits_prefixed_columns() {
        let sql = fresh_input_sql("l");
        assert!(sql.contains("l.app_type"));
        assert!(sql.contains("l.input_tokens"));
        assert!(sql.contains("l.cache_read_tokens"));
    }

    #[test]
    fn fresh_input_without_alias_uses_bare_columns() {
        let sql = fresh_input_sql("");
        assert!(!sql.contains("."));
        assert!(sql.contains("'codex'"));
        assert!(sql.contains("'gemini'"));
        assert!(sql.contains("'grokbuild'"));
    }

    #[test]
    fn fresh_input_subtracts_cache_for_cache_inclusive_providers() {
        let conn = setup_conn();
        // Codex row: OpenAI semantics — input_tokens includes the 600 cached.
        conn.execute(
            "INSERT INTO proxy_request_logs (request_id, app_type, input_tokens, cache_read_tokens)
             VALUES ('codex-1', 'codex', 1000, 600)",
            [],
        )
        .unwrap();
        // Gemini row: Google semantics — promptTokenCount includes cachedContentTokenCount.
        conn.execute(
            "INSERT INTO proxy_request_logs (request_id, app_type, input_tokens, cache_read_tokens)
             VALUES ('gemini-1', 'gemini', 800, 300)",
            [],
        )
        .unwrap();
        // Grok Build uses OpenAI Responses semantics too.
        conn.execute(
            "INSERT INTO proxy_request_logs (request_id, app_type, input_tokens, cache_read_tokens)
             VALUES ('grok-1', 'grokbuild', 700, 250)",
            [],
        )
        .unwrap();
        // Claude row: Anthropic semantics — input_tokens already excludes cache.
        conn.execute(
            "INSERT INTO proxy_request_logs (request_id, app_type, input_tokens, cache_read_tokens)
             VALUES ('claude-1', 'claude', 200, 5000)",
            [],
        )
        .unwrap();

        let expr = fresh_input_sql("l");
        let sql = format!("SELECT COALESCE(SUM({expr}), 0) FROM proxy_request_logs l");
        let total: i64 = conn.query_row(&sql, [], |r| r.get(0)).unwrap();
        // Codex: 400; Gemini: 500; Grok Build: 450; Claude: 200 unchanged.
        assert_eq!(total, 400 + 500 + 450 + 200);
    }

    #[test]
    fn fresh_input_handles_codex_with_cache_exceeding_input() {
        // Defensive: if a malformed Codex row somehow has cache > input,
        // we keep the original value rather than producing a negative number.
        let conn = setup_conn();
        conn.execute(
            "INSERT INTO proxy_request_logs (request_id, app_type, input_tokens, cache_read_tokens)
             VALUES ('codex-broken', 'codex', 100, 999)",
            [],
        )
        .unwrap();
        let expr = fresh_input_sql("l");
        let sql = format!("SELECT {expr} FROM proxy_request_logs l");
        let value: i64 = conn.query_row(&sql, [], |r| r.get(0)).unwrap();
        assert_eq!(value, 100);
    }

    #[test]
    fn fresh_input_subtracts_cache_write_for_total_semantics() {
        let conn = setup_conn();
        conn.execute(
            "INSERT INTO proxy_request_logs (
                request_id, app_type, input_tokens, cache_read_tokens,
                cache_creation_tokens, input_token_semantics
             ) VALUES ('codex-total', 'codex', 1000, 300, 200, ?1)",
            [INPUT_TOKEN_SEMANTICS_TOTAL],
        )
        .unwrap();
        let expr = fresh_input_sql("l");
        let sql = format!("SELECT {expr} FROM proxy_request_logs l");
        let value: i64 = conn.query_row(&sql, [], |row| row.get(0)).unwrap();
        assert_eq!(value, 500);
    }

    #[test]
    fn fresh_input_keeps_normalized_rollup_value() {
        let conn = setup_conn();
        conn.execute(
            "INSERT INTO proxy_request_logs (
                request_id, app_type, input_tokens, cache_read_tokens,
                cache_creation_tokens, input_token_semantics
             ) VALUES ('codex-fresh', 'codex', 500, 300, 200, ?1)",
            [INPUT_TOKEN_SEMANTICS_FRESH],
        )
        .unwrap();
        let expr = fresh_input_sql("l");
        let sql = format!("SELECT {expr} FROM proxy_request_logs l");
        let value: i64 = conn.query_row(&sql, [], |row| row.get(0)).unwrap();
        assert_eq!(value, 500);
    }

    #[test]
    fn fresh_input_reported_does_not_require_cache_creation_for_inclusive_protocols() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE proxy_request_logs (
                request_id TEXT PRIMARY KEY,
                app_type TEXT NOT NULL,
                input_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                input_token_semantics INTEGER NOT NULL DEFAULT 0,
                input_reported INTEGER NOT NULL DEFAULT 0,
                cache_read_reported INTEGER NOT NULL DEFAULT 0,
                cache_creation_reported INTEGER NOT NULL DEFAULT 0
            );",
        )
        .unwrap();
        for (id, app, input, cache_read, cache_read_reported) in [
            ("grok-ok", "grokbuild", 1000, 400, 1),
            ("gemini-ok", "gemini", 800, 0, 1),
            ("codex-ok", "codex", 600, 200, 1),
            ("codex-missing-read", "codex", 600, 0, 0),
        ] {
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, app_type, input_tokens, cache_read_tokens,
                    input_token_semantics, input_reported, cache_read_reported, cache_creation_reported
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, 0)",
                rusqlite::params![
                    id,
                    app,
                    input,
                    cache_read,
                    INPUT_TOKEN_SEMANTICS_TOTAL,
                    cache_read_reported
                ],
            )
            .unwrap();
        }
        let expr = usage_fresh_input_reported_sql("l");
        let mut stmt = conn
            .prepare(&format!(
                "SELECT request_id, {expr} FROM proxy_request_logs l ORDER BY request_id"
            ))
            .unwrap();
        let results: Vec<(String, bool)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            results,
            vec![
                ("codex-missing-read".to_string(), false),
                ("codex-ok".to_string(), true),
                ("gemini-ok".to_string(), true),
                ("grok-ok".to_string(), true),
            ]
        );
    }
}
