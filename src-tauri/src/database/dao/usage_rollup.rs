//! Usage rollup DAO
//!
//! Aggregates proxy_request_logs into daily rollups and prunes old detail rows.

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::services::sql_helpers::{
    fresh_input_sql, rollup_fresh_input_reported_sql, rollup_priced_count_sql, unmetered_error_sql,
    usage_fresh_input_reported_sql, usage_priced_sql, usage_rate_denominator_reported_sql,
    usage_total_reported_sql, INPUT_TOKEN_SEMANTICS_FRESH,
};
use crate::services::usage_stats::effective_usage_log_filter;
use chrono::{Duration, Local, TimeZone};

/// Compute the rollup/prune cutoff aligned to a local-day boundary.
///
/// Anything strictly older than the returned timestamp will be aggregated into
/// `usage_daily_rollups` and deleted from `proxy_request_logs`. Aligning to the
/// next local midnight after `(now - retain_days)` guarantees that the youngest
/// rollup row always represents a *complete* local day. Without this alignment
/// the cutoff falls mid-day, leaving the day half-rolled-up and half-pruned —
/// which would silently under-count any range query that touches that day
/// after `compute_rollup_date_bounds` trims partial-coverage rollup days.
fn compute_local_midnight_cutoff(
    now: chrono::DateTime<Local>,
    retain_days: i64,
) -> Result<i64, AppError> {
    let target_day = now
        .checked_sub_signed(Duration::days(retain_days))
        .ok_or_else(|| AppError::Database("rollup cutoff overflow".to_string()))?
        .date_naive();

    // Use the *next* day's midnight so anything before it has fully been bucketed.
    let next_day = target_day
        .succ_opt()
        .ok_or_else(|| AppError::Database("rollup cutoff next-day overflow".to_string()))?;
    let naive_midnight = next_day
        .and_hms_opt(0, 0, 0)
        .ok_or_else(|| AppError::Database("rollup cutoff midnight overflow".to_string()))?;

    let local_dt = match Local.from_local_datetime(&naive_midnight) {
        chrono::LocalResult::Single(dt) => dt,
        chrono::LocalResult::Ambiguous(earliest, _) => earliest,
        chrono::LocalResult::None => {
            // DST gap: fall back to one hour later, which always exists.
            let bumped = naive_midnight + Duration::hours(1);
            match Local.from_local_datetime(&bumped) {
                chrono::LocalResult::Single(dt) => dt,
                chrono::LocalResult::Ambiguous(earliest, _) => earliest,
                chrono::LocalResult::None => {
                    return Err(AppError::Database(
                        "rollup cutoff fell into DST gap".to_string(),
                    ))
                }
            }
        }
    };

    Ok(local_dt.timestamp())
}

impl Database {
    /// Aggregate proxy_request_logs older than `retain_days` into usage_daily_rollups,
    /// then delete the aggregated detail rows.
    /// Returns the number of deleted detail rows.
    pub fn rollup_and_prune(&self, retain_days: i64) -> Result<u64, AppError> {
        let cutoff = compute_local_midnight_cutoff(Local::now(), retain_days)?;
        let conn = lock_conn!(self.conn);

        // Check if there are any rows to process
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE created_at < ?1",
                [cutoff],
                |row| row.get(0),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        if count == 0 {
            return Ok(0);
        }

        // 剪枝是不可逆的：明细一旦汇总删除，0 成本行就永远失去按 pricing_model
        // 补价重算的机会（启动序列里 seed 定价先于 rollup、但启动回填在 rollup
        // 之后；周期任务同理）。所以剪枝前先尽力回填一次。失败仅告警不阻断——
        // 否则一行损坏的定价数据会永久卡死日志清理。
        // 注意必须在 SAVEPOINT 之外调用：回填内部自己开顶层事务。
        if let Err(e) = Self::backfill_missing_usage_costs_on_conn(&conn, None) {
            log::warn!("Pre-prune cost backfill failed, pruning anyway: {e}");
        }

        // Use a savepoint for atomicity
        conn.execute("SAVEPOINT rollup_prune;", [])
            .map_err(|e| AppError::Database(e.to_string()))?;

        let result = Self::do_rollup_and_prune(&conn, cutoff);

        match result {
            Ok(deleted) => {
                conn.execute("RELEASE rollup_prune;", [])
                    .map_err(|e| AppError::Database(e.to_string()))?;
                if deleted > 0 {
                    log::info!(
                        "Rolled up and pruned {deleted} proxy_request_logs (retain={retain_days}d)"
                    );
                    // 归档触发了表结构变化，前端 30 天前的统计可能跟着变，
                    // 通知一次让 UsageDashboard 重拉数据
                    crate::usage_events::notify_log_recorded();
                }
                Ok(deleted)
            }
            Err(e) => {
                conn.execute("ROLLBACK TO rollup_prune;", []).ok();
                conn.execute("RELEASE rollup_prune;", []).ok();
                Err(e)
            }
        }
    }

    fn do_rollup_and_prune(conn: &rusqlite::Connection, cutoff: i64) -> Result<u64, AppError> {
        // Aggregate old logs, merging with any pre-existing rollup rows via LEFT JOIN.
        let effective_filter = effective_usage_log_filter("l");
        let unmetered_err = unmetered_error_sql("l");
        let fresh_detail_input = fresh_input_sql("l");
        let fresh_old_input = fresh_input_sql("old");
        let priced = usage_priced_sql("l");
        let denominator_known = usage_rate_denominator_reported_sql("l");
        let fresh_known = usage_fresh_input_reported_sql("l");
        let total_known = usage_total_reported_sql("l");
        let old_denominator_known = usage_rate_denominator_reported_sql("old");
        let old_fresh_known = rollup_fresh_input_reported_sql("old");
        let old_priced = rollup_priced_count_sql("old");
        let old_total_known = usage_total_reported_sql("old");
        // request_model 维度保留路由接管的「客户端别名 → 真实模型」映射，
        // pricing_model 维度保留写入时的计价基准（request 计价模式下与 model 分叉）；
        // 明细行的这两列可能为 NULL（历史/手工数据），归一为 ''。
        let aggregation_sql = format!(
            "INSERT OR REPLACE INTO usage_daily_rollups
                (date, app_type, provider_id, model, request_model, pricing_model,
                 request_count, metered_request_count, success_count,
                 input_tokens, output_tokens,
                 cache_read_tokens, cache_creation_tokens,
                 input_reported, output_reported, cache_read_reported, cache_creation_reported,
                 priced_count, denominator_reported, fresh_input_reported, total_reported,
                 input_token_semantics, total_cost_usd, avg_latency_ms)
            SELECT
                d, a, p, m, rm, pm,
                COALESCE(old.request_count, 0) + new_req,
                COALESCE(old.metered_request_count, old.request_count, 0) + new_metered,
                COALESCE(old.success_count, 0) + new_succ,
                COALESCE({fresh_old_input}, 0) + new_in,
                COALESCE(old.output_tokens, 0) + new_out,
                COALESCE(old.cache_read_tokens, 0) + new_cr,
                COALESCE(old.cache_creation_tokens, 0) + new_cc,
                COALESCE(MAX(old.input_reported, old.input_tokens > 0), 0) + new_in_reported,
                COALESCE(MAX(old.output_reported, old.output_tokens > 0), 0) + new_out_reported,
                COALESCE(MAX(old.cache_read_reported, old.cache_read_tokens > 0), 0) + new_cr_reported,
                COALESCE(MAX(old.cache_creation_reported, old.cache_creation_tokens > 0), 0) + new_cc_reported,
                {old_priced} + new_priced,
                COALESCE(old.denominator_reported, old.request_count = 1 AND {old_denominator_known}, 0) + new_denominator_known,
                {old_fresh_known} + new_fresh_known,
                COALESCE(old.total_reported, old.request_count = 1 AND {old_total_known}, 0) + new_total_known,
                {INPUT_TOKEN_SEMANTICS_FRESH},
                CAST(COALESCE(CAST(old.total_cost_usd AS REAL), 0) + new_cost AS TEXT),
                CASE WHEN COALESCE(old.request_count, 0) + new_req > 0
                    THEN (COALESCE(old.avg_latency_ms, 0) * COALESCE(old.request_count, 0)
                          + new_lat * new_req)
                         / (COALESCE(old.request_count, 0) + new_req)
                    ELSE 0 END
            FROM (
                SELECT
                    date(l.created_at, 'unixepoch', 'localtime') as d,
                    l.app_type as a, l.provider_id as p, l.model as m,
                    COALESCE(l.request_model, '') as rm,
                    COALESCE(l.pricing_model, '') as pm,
                    COUNT(*) as new_req,
                    SUM(CASE WHEN {unmetered_err} THEN 0 ELSE 1 END) as new_metered,
                    SUM(NOT {unmetered_err} AND {priced}) AS new_priced,
                    SUM(NOT {unmetered_err} AND {denominator_known}) AS new_denominator_known,
                    SUM(NOT {unmetered_err} AND {fresh_known}) AS new_fresh_known,
                    SUM(NOT {unmetered_err} AND {total_known}) AS new_total_known,
                    SUM(NOT {unmetered_err} AND (l.input_reported OR l.input_tokens > 0)) as new_in_reported,
                    SUM(NOT {unmetered_err} AND (l.output_reported OR l.output_tokens > 0)) as new_out_reported,
                    SUM(NOT {unmetered_err} AND (l.cache_read_reported OR l.cache_read_tokens > 0)) as new_cr_reported,
                    SUM(NOT {unmetered_err} AND (l.cache_creation_reported OR l.cache_creation_tokens > 0)) as new_cc_reported,
                    SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END) as new_succ,
                    COALESCE(SUM({fresh_detail_input}), 0) as new_in,
                    COALESCE(SUM(l.output_tokens), 0) as new_out,
                    COALESCE(SUM(l.cache_read_tokens), 0) as new_cr,
                    COALESCE(SUM(l.cache_creation_tokens), 0) as new_cc,
                    COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as new_cost,
                    COALESCE(AVG(l.latency_ms), 0) as new_lat
                FROM proxy_request_logs l
                WHERE l.created_at < ?1 AND {effective_filter}
                GROUP BY d, a, p, m, rm, pm
            ) agg
            LEFT JOIN usage_daily_rollups old
                ON old.date = agg.d AND old.app_type = agg.a
                AND old.provider_id = agg.p AND old.model = agg.m
                AND old.request_model = agg.rm AND old.pricing_model = agg.pm"
        );

        conn.execute(&aggregation_sql, [cutoff])
            .map_err(|e| AppError::Database(format!("Rollup aggregation failed: {e}")))?;

        // 剪枝前为历史上尚未落入 session_usage_dedup 的会话明细补写持久去重键；
        // 对旧版回退主键（gemini_session:<sid>:unknown / grok_session:<sid>:idx<N>:<model>）
        // 写入包含完整属性（session_id、created_at、model、input、output、cache_read）与
        // 逐条序号（:rank0, :rank1, ...）的 legacy semantic_id（has_entry_id = 0），
        // 仅供无 ID 回退消息按 1 对 1 消费匹配，绝不误吞同秒兄弟消息或带稳定 ID 的新消息。
        conn.execute(
            "WITH base_logs AS (
                 SELECT l.data_source,
                        l.request_id,
                        l.session_id,
                        l.created_at,
                        l.model,
                        l.input_tokens,
                        l.output_tokens,
                        l.cache_read_tokens,
                        COALESCE(
                            NULLIF(l.session_id, ''),
                            NULLIF(
                                substr(
                                    l.request_id,
                                    14,
                                    MAX(0, instr(substr(l.request_id, 14), ':') - 1)
                                ),
                                ''
                            ),
                            'unknown'
                        ) AS grok_sid
                 FROM proxy_request_logs l
                 WHERE l.created_at < ?1
                   AND l.data_source IN ('gemini_session', 'grok_session', 'opencode_session')
                   AND NOT EXISTS (
                       SELECT 1 FROM session_usage_dedup d0
                       WHERE d0.data_source = l.data_source
                         AND d0.request_id = l.request_id
                   )
             ),
             pruned AS (
                 SELECT b.data_source,
                        b.request_id,
                        b.model,
                        b.grok_sid,
                        CASE
                            WHEN b.data_source = 'gemini_session'
                                 AND b.request_id LIKE 'gemini_session:%:unknown'
                            THEN 'gemini_session_legacy:'
                                 || COALESCE(
                                     NULLIF(b.session_id, ''),
                                     substr(
                                         b.request_id,
                                         16,
                                         MAX(0, length(b.request_id) - 15 - 8)
                                     )
                                 )
                                 || ':' || b.created_at
                                 || ':' || b.model
                                 || ':' || b.input_tokens
                                 || ':' || b.output_tokens
                                 || ':' || b.cache_read_tokens
                            WHEN b.data_source = 'grok_session'
                                 AND substr(
                                     b.request_id,
                                     1,
                                     length('grok_session:' || b.grok_sid || ':idx')
                                 ) = 'grok_session:' || b.grok_sid || ':idx'
                                 AND substr(
                                     b.request_id,
                                     length(b.request_id) - length(':' || b.model) + 1
                                 ) = ':' || b.model
                                 AND length(b.request_id)
                                     > length('grok_session:' || b.grok_sid || ':idx')
                                       + length(':' || b.model)
                                 AND NOT (
                                     substr(
                                         b.request_id,
                                         length('grok_session:' || b.grok_sid || ':idx') + 1,
                                         length(b.request_id)
                                             - length('grok_session:' || b.grok_sid || ':idx')
                                             - length(':' || b.model)
                                     ) GLOB '*[^0-9]*'
                                 )
                            THEN 'grok_session_legacy:'
                                 || b.grok_sid
                                 || ':' || b.created_at
                                 || ':' || b.model
                                 || ':' || b.input_tokens
                                 || ':' || b.output_tokens
                                 || ':' || b.cache_read_tokens
                            ELSE NULL
                        END AS legacy_alias_base,
                        CASE
                            WHEN b.data_source = 'grok_session'
                                 AND substr(
                                     b.request_id,
                                     1,
                                     length('grok_session:' || b.grok_sid || ':fallback:')
                                 ) = 'grok_session:' || b.grok_sid || ':fallback:'
                                 AND substr(
                                     b.request_id,
                                     length(b.request_id) - length(':' || b.model) + 1
                                 ) = ':' || b.model
                                 AND length(b.request_id)
                                     >= length('grok_session:' || b.grok_sid || ':fallback:')
                                        + 64
                                        + length(':' || b.model)
                                 AND NOT (
                                     substr(
                                         b.request_id,
                                         length('grok_session:' || b.grok_sid || ':fallback:') + 1,
                                         64
                                     ) GLOB '*[^0-9a-f]*'
                                 )
                                 AND (
                                     length(b.request_id)
                                         = length('grok_session:' || b.grok_sid || ':fallback:')
                                           + 64
                                           + length(':' || b.model)
                                     OR (
                                         length(b.request_id)
                                             > length('grok_session:' || b.grok_sid || ':fallback:')
                                               + 65
                                               + length(':' || b.model)
                                         AND substr(
                                             b.request_id,
                                             length('grok_session:' || b.grok_sid || ':fallback:') + 65,
                                             1
                                         ) = '#'
                                         AND NOT (
                                             substr(
                                                 b.request_id,
                                                 length('grok_session:' || b.grok_sid || ':fallback:') + 66,
                                                 length(b.request_id)
                                                     - length('grok_session:' || b.grok_sid || ':fallback:')
                                                     - 65
                                                     - length(':' || b.model)
                                             ) GLOB '*[^0-9]*'
                                         )
                                     )
                                 )
                            THEN 1
                            ELSE 0
                        END AS is_grok_gen_fallback
                 FROM base_logs b
             )
             INSERT OR IGNORE INTO session_usage_dedup
                 (data_source, request_id, semantic_id, has_entry_id)
             SELECT p.data_source,
                    p.request_id,
                    CASE
                        WHEN p.legacy_alias_base IS NOT NULL
                        THEN p.legacy_alias_base
                             || ':rank'
                             || (
                                 (SELECT COUNT(*) FROM session_usage_dedup d
                                  WHERE d.data_source = p.data_source
                                    AND substr(d.semantic_id, 1, length(p.legacy_alias_base) + 5)
                                        = p.legacy_alias_base || ':rank')
                                 + ROW_NUMBER() OVER (
                                     PARTITION BY p.data_source, p.legacy_alias_base
                                     ORDER BY p.request_id
                                 ) - 1
                             )
                        WHEN p.data_source = 'grok_session'
                             AND p.is_grok_gen_fallback != 0
                        THEN 'grok_session_semantic:'
                             || substr(
                                 p.request_id,
                                 length('grok_session:' || p.grok_sid || ':fallback:') + 1
                             )
                        WHEN p.data_source = 'grok_session'
                             AND p.is_grok_gen_fallback = 0
                        THEN 'grok_session_model:' || p.model
                        ELSE p.request_id
                    END,
                    CASE
                        WHEN p.data_source = 'grok_session'
                        THEN CASE
                            WHEN p.is_grok_gen_fallback != 0
                              OR p.model = 'unknown'
                              OR p.legacy_alias_base IS NOT NULL
                            THEN 0
                            ELSE 1
                        END
                        WHEN p.request_id LIKE '%:fallback:%'
                          OR p.request_id LIKE '%:unknown'
                          OR p.legacy_alias_base IS NOT NULL
                        THEN 0
                        ELSE 1
                    END
             FROM pruned p",
            [cutoff],
        )
        .map_err(|e| AppError::Database(format!("Backfilling session_usage_dedup failed: {e}")))?;

        // 在删除即将归档的会话明细前，将既有账本行（排除指向其它主键的转发别名、`*_prune_bound:` 与 `*_legacy:`）
        // 刷新/附加为权威最终 `\x1f<in>:<out>:<cr>` 计数器指纹（Pass-14 P1 #4/#5/#7 & Pass-28 P1 #4），使归档后的稳定所有者与无 ID 回退行
        // 在后续多成员碰撞组或回滚扫描中始终保有剪枝时刻的精确最终 token 计数。
        conn.execute(
            "UPDATE session_usage_dedup
             SET semantic_id = (
                     CASE
                         WHEN instr(session_usage_dedup.semantic_id, char(31)) > 0
                         THEN substr(
                             session_usage_dedup.semantic_id,
                             1,
                             instr(session_usage_dedup.semantic_id, char(31)) - 1
                         )
                         ELSE session_usage_dedup.semantic_id
                     END
                 )
                 || char(31)
                 || (
                     SELECT MAX(0, l.input_tokens)
                            || ':' || MAX(0, l.output_tokens)
                            || ':' || MAX(0, l.cache_read_tokens)
                     FROM proxy_request_logs l
                     WHERE l.data_source = session_usage_dedup.data_source
                       AND l.request_id = session_usage_dedup.request_id
                 )
             WHERE data_source IN ('gemini_session', 'grok_session')
               AND semantic_id NOT GLOB 'gemini_session_prune_bound:*'
               AND semantic_id NOT GLOB 'grok_session_prune_bound:*'
               AND semantic_id NOT GLOB 'gemini_session_legacy:*'
               AND semantic_id NOT GLOB 'grok_session_legacy:*'
               AND semantic_id NOT GLOB 'gemini_session_forwarded:*'
               AND NOT (
                   has_entry_id = 1
                   AND semantic_id != request_id
                   AND (
                       semantic_id GLOB 'gemini_session:*'
                       OR semantic_id GLOB 'grok_session:*'
                       OR semantic_id GLOB 'grok_session_ambiguous:*'
                   )
               )
               AND EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.created_at < ?1
                     AND l.data_source = session_usage_dedup.data_source
                     AND l.request_id = session_usage_dedup.request_id
               )",
            [cutoff],
        )
        .map_err(|e| {
            AppError::Database(format!(
                "Enriching session_usage_dedup counters before prune failed: {e}"
            ))
        })?;

        // Pass-28 P1 #9 & Pass-29 P2 #15：在剪枝删除 grokbuild 代理直录明细前，将其权威整秒时间戳按 20 位零填充定宽十进制键
        // 持久化至 `session_usage_dedup` (`data_source = 'grok_proxy_ts'`)，并与实时窗口查询共享完全相同的 `data_source_expr("l")` 谓词
        // （`COALESCE(l.data_source, 'proxy') = 'proxy'`），确保 `'proxy'`、历史 `NULL`、显式空串 `''` 与 `'grok_session'` 在剪枝前后判定完全一致。
        let proxy_source_sql = crate::services::usage_stats::data_source_expr("l");
        let persist_grok_proxy_ts_sql = format!(
            "INSERT OR IGNORE INTO session_usage_dedup
                 (data_source, request_id, semantic_id, has_entry_id)
             SELECT DISTINCT 'grok_proxy_ts',
                    printf('%020d', MAX(0, l.created_at)),
                    CAST(l.created_at AS TEXT),
                    1
             FROM proxy_request_logs l
             WHERE l.created_at < ?1
               AND {proxy_source_sql} = 'proxy'
               AND l.app_type = 'grokbuild'"
        );
        conn.execute(&persist_grok_proxy_ts_sql, [cutoff])
            .map_err(|e| {
                AppError::Database(format!(
                    "Persisting grokbuild proxy activity timestamps before prune failed: {e}"
                ))
            })?;

        // INSERT uses the effective-log filter to exclude duplicate session rows.
        // DELETE intentionally prunes all old details so those duplicates are discarded.
        let deleted = conn
            .execute(
                "DELETE FROM proxy_request_logs WHERE created_at < ?1",
                [cutoff],
            )
            .map_err(|e| AppError::Database(format!("Pruning old logs failed: {e}")))?;

        Ok(deleted as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::compute_local_midnight_cutoff;
    use crate::database::Database;
    use crate::error::AppError;
    use chrono::{Local, TimeZone};

    fn local_dt(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> chrono::DateTime<Local> {
        match Local.with_ymd_and_hms(year, month, day, hour, minute, second) {
            chrono::LocalResult::Single(dt) => dt,
            chrono::LocalResult::Ambiguous(earliest, _) => earliest,
            chrono::LocalResult::None => panic!("invalid local datetime in test fixture"),
        }
    }

    #[test]
    fn cutoff_is_aligned_to_local_midnight_after_target_day() -> Result<(), AppError> {
        // now = 2026-04-16 14:32:17 local; retain_days = 30
        // target day = 2026-03-17; cutoff should be 2026-03-18 00:00 local.
        let now = local_dt(2026, 4, 16, 14, 32, 17);
        let cutoff_ts = compute_local_midnight_cutoff(now, 30)?;
        let cutoff_dt = Local.timestamp_opt(cutoff_ts, 0).single().unwrap();
        let expected = local_dt(2026, 3, 18, 0, 0, 0);
        assert_eq!(cutoff_dt, expected);
        Ok(())
    }

    #[test]
    fn cutoff_at_local_midnight_now_still_lands_on_midnight() -> Result<(), AppError> {
        // If `now` is itself local midnight, the math should not introduce drift.
        let now = local_dt(2026, 4, 16, 0, 0, 0);
        let cutoff_ts = compute_local_midnight_cutoff(now, 7)?;
        let cutoff_dt = Local.timestamp_opt(cutoff_ts, 0).single().unwrap();
        // (2026-04-16 - 7d) = 2026-04-09; cutoff = 2026-04-10 00:00 local.
        let expected = local_dt(2026, 4, 10, 0, 0, 0);
        assert_eq!(cutoff_dt, expected);
        Ok(())
    }

    #[test]
    fn test_rollup_and_prune() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400; // 40 days ago
        let recent_ts = now - 5 * 86400; // 5 days ago

        {
            let conn = crate::database::lock_conn!(db.conn);
            for i in 0..5 {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at
                    ) VALUES (?1, 'p1', 'claude', 'claude-3', 100, 50, '0.01', 100, 200, ?2)",
                    rusqlite::params![format!("old-{i}"), old_ts + i as i64],
                )?;
            }
            for i in 0..3 {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at
                    ) VALUES (?1, 'p1', 'claude', 'claude-3', 200, 100, '0.02', 150, 200, ?2)",
                    rusqlite::params![format!("recent-{i}"), recent_ts + i as i64],
                )?;
            }
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 5);

        // Verify rollup data
        let conn = crate::database::lock_conn!(db.conn);
        let count: i64 = conn.query_row(
            "SELECT request_count FROM usage_daily_rollups WHERE app_type = 'claude'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 5);

        // Verify recent logs untouched
        let remaining: i64 =
            conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
                row.get(0)
            })?;
        assert_eq!(remaining, 3);
        Ok(())
    }

    #[test]
    fn retention_preserves_joint_coverage_on_incremental_rollups() -> Result<(), AppError> {
        let db = Database::memory()?;
        // Positive cache hits, no cache-write field on a total-inclusive Codex
        // request. The hit-rate denominator and total remain fully measured.
        let old = 1_600_000_000i64;
        for (id, cost, multiplier) in [("paid", "0.5", "1"), ("free", "0", "0.00")] {
            {
                let conn = crate::database::lock_conn!(db.conn);
                conn.execute(
                    "INSERT INTO proxy_request_logs (request_id,provider_id,app_type,model,
                        input_tokens,output_tokens,cache_read_tokens,input_token_semantics,total_cost_usd,
                        cost_multiplier,latency_ms,status_code,created_at)
                     VALUES (?1,'p','codex','fixture',100,10,50,1,?2,?3,1,200,?4)",
                    rusqlite::params![id, cost, multiplier, old],
                )?;
            }
            assert_eq!(db.rollup_and_prune(30)?, 1);
        }
        let conn = crate::database::lock_conn!(db.conn);
        let counts: (i64,i64,i64,i64) = conn.query_row(
            "SELECT request_count, priced_count, denominator_reported, total_reported FROM usage_daily_rollups",
            [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))
        )?;
        assert_eq!(counts, (2, 2, 2, 2));
        Ok(())
    }

    #[test]
    fn test_rollup_uses_effective_usage_logs() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?1, 'openai', 'codex', 'gpt-5.4', 'gpt-5.4', 100, 20, 10, 0, '0.10', 100, 200, ?2, 'proxy')",
                rusqlite::params!["codex-proxy-old", old_ts],
            )?;
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?1, '_codex_session', 'codex', 'gpt-5.4', 'gpt-5.4', 100, 20, 10, 0, '0.10', 0, 200, ?2, 'codex_session')",
                rusqlite::params!["codex-session-old-dup", old_ts + 60],
            )?;
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 2);

        let conn = crate::database::lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT provider_id, request_count, input_tokens, output_tokens, cache_read_tokens
             FROM usage_daily_rollups WHERE app_type = 'codex'",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        assert_eq!(rows.len(), 1);
        let (provider_id, request_count, input_tokens, output_tokens, cache_read_tokens) = &rows[0];
        assert_eq!(provider_id, "openai");
        assert_eq!(*request_count, 1);
        assert_eq!(*input_tokens, 90, "rollup stores normalized fresh input");
        assert_eq!(*output_tokens, 20);
        assert_eq!(*cache_read_tokens, 10);

        let remaining: i64 =
            conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
                row.get(0)
            })?;
        assert_eq!(remaining, 0);

        Ok(())
    }

    #[test]
    fn test_rollup_normalizes_total_cache_semantics_to_fresh() -> Result<(), AppError> {
        let db = Database::memory()?;
        let old_ts = chrono::Utc::now().timestamp() - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_token_semantics, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES ('total-semantics-rollup', 'p1', 'codex', 'gpt-5.5',
                          100, 5, 10, 20, 1, '0.10', 100, 200, ?1)",
                [old_ts],
            )?;
        }

        assert_eq!(db.rollup_and_prune(30)?, 1);

        let conn = crate::database::lock_conn!(db.conn);
        let row: (i64, i64, i64, i64) = conn.query_row(
            "SELECT input_tokens, cache_read_tokens, cache_creation_tokens,
                    input_token_semantics
             FROM usage_daily_rollups WHERE model = 'gpt-5.5'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        assert_eq!(row, (70, 10, 20, 2));

        Ok(())
    }

    #[test]
    fn test_rollup_preserves_request_model_dimension() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            // 路由接管行：model 是真实上游模型，request_model 是客户端别名。
            // 同 model 下两个不同别名必须各自成行，prune 后映射关系仍可审计。
            for (i, request_model) in [
                ("a", "claude-sonnet-4-6"),
                ("b", "claude-sonnet-4-6"),
                ("c", "claude-haiku-4-5"),
            ] {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, request_model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at
                    ) VALUES (?1, 'p1', 'claude', 'kimi-k2', ?2, 100, 50, '0.01', 100, 200, ?3)",
                    rusqlite::params![format!("takeover-{i}"), request_model, old_ts],
                )?;
            }
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 3);

        let conn = crate::database::lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT request_model, request_count FROM usage_daily_rollups
             WHERE model = 'kimi-k2' ORDER BY request_model",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        assert_eq!(
            rows,
            vec![
                ("claude-haiku-4-5".to_string(), 1),
                ("claude-sonnet-4-6".to_string(), 2),
            ]
        );
        Ok(())
    }

    #[test]
    fn test_rollup_preserves_pricing_model_dimension() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            // request 计价模式下 pricing_model 与 model 分叉，必须各自成行
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model, pricing_model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES ('pm-a', 'p1', 'claude', 'kimi-k2', 'claude-sonnet-4-6', 'kimi-k2',
                          100, 50, '0.01', 100, 200, ?1)",
                rusqlite::params![old_ts],
            )?;
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model, pricing_model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES ('pm-b', 'p1', 'claude', 'kimi-k2', 'claude-sonnet-4-6', 'claude-sonnet-4-6',
                          100, 50, '0.30', 100, 200, ?1)",
                rusqlite::params![old_ts],
            )?;
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 2);

        let conn = crate::database::lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT pricing_model, total_cost_usd FROM usage_daily_rollups
             WHERE model = 'kimi-k2' ORDER BY pricing_model",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "claude-sonnet-4-6");
        assert_eq!(rows[1].0, "kimi-k2");
        Ok(())
    }

    #[test]
    fn test_rollup_backfills_costs_before_pruning() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            // >30 天的 0 成本行：pricing_model（gpt-5.5）在 seed 定价表中有价。
            // 剪枝是不可逆的，rollup 必须先回填再汇总，否则按 0 永久入账。
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model, pricing_model,
                    input_tokens, output_tokens, input_reported, output_reported, cache_read_reported,
                    total_cost_usd, latency_ms, status_code, created_at
                ) VALUES ('prune-backfill', 'p1', 'codex', 'gpt-5.5', 'gpt-5.5', 'gpt-5.5',
                          1000000, 0, 1, 1, 1, '0', 100, 200, ?1)",
                rusqlite::params![old_ts],
            )?;
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 1);

        let conn = crate::database::lock_conn!(db.conn);
        let total_cost: f64 = conn.query_row(
            "SELECT CAST(total_cost_usd AS REAL) FROM usage_daily_rollups
             WHERE model = 'gpt-5.5'",
            [],
            |row| row.get(0),
        )?;
        // gpt-5.5 input $5/M × 1M tokens，回填后再汇总
        assert!(
            (total_cost - 5.0).abs() < 1e-6,
            "expected backfilled cost 5.0, got {total_cost}"
        );
        Ok(())
    }

    #[test]
    fn test_rollup_noop_when_no_old_data() -> Result<(), AppError> {
        let db = Database::memory()?;
        assert_eq!(db.rollup_and_prune(30)?, 0);
        Ok(())
    }

    #[test]
    fn test_rollup_merges_with_existing() -> Result<(), AppError> {
        let db = Database::memory()?;
        let now = chrono::Utc::now().timestamp();
        let old_ts = now - 40 * 86400;

        {
            let conn = crate::database::lock_conn!(db.conn);
            let date_str = Local
                .timestamp_opt(old_ts, 0)
                .single()
                .expect("old timestamp should be a valid local datetime")
                .format("%Y-%m-%d")
                .to_string();
            conn.execute(
                "INSERT INTO usage_daily_rollups
                    (date, app_type, provider_id, model, request_count, success_count,
                     input_tokens, output_tokens, total_cost_usd, avg_latency_ms)
                 VALUES (?1, 'claude', 'p1', 'claude-3', 10, 10, 1000, 500, '0.10', 100)",
                [&date_str],
            )?;
            for i in 0..3 {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at
                    ) VALUES (?1, 'p1', 'claude', 'claude-3', 100, 50, '0.01', 200, 200, ?2)",
                    rusqlite::params![format!("merge-{i}"), old_ts + i as i64],
                )?;
            }
        }

        let deleted = db.rollup_and_prune(30)?;
        assert_eq!(deleted, 3);

        let conn = crate::database::lock_conn!(db.conn);
        let (count, input): (i64, i64) = conn.query_row(
            "SELECT request_count, input_tokens FROM usage_daily_rollups
             WHERE app_type = 'claude' AND provider_id = 'p1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(count, 13, "10 existing + 3 new");
        assert_eq!(input, 1300, "1000 existing + 300 new");
        Ok(())
    }

    #[test]
    fn test_rollup_separates_unmetered_429_errors_from_metered_request_count(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let old_ts = chrono::Utc::now().timestamp() - 40 * 86400;
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported, cache_creation_reported,
                    total_cost_usd, cost_complete, latency_ms, status_code, created_at
                 ) VALUES ('ok-old', 'p1', 'claude', 'claude-sonnet-4-6',
                           100, 40, 20, 10, 1, 1, 1, 1, '0.25', 1, 100, 200, ?1)",
                [old_ts],
            )?;
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported, cache_creation_reported,
                    total_cost_usd, cost_complete, latency_ms, status_code, created_at
                 ) VALUES ('err-429-old', 'p1', 'claude', 'claude-sonnet-4-6',
                           0, 0, 0, 0, 0, 0, 0, 0, '0', 0, 50, 429, ?1)",
                [old_ts + 1],
            )?;
        }

        assert_eq!(db.rollup_and_prune(30)?, 2);

        let conn = crate::database::lock_conn!(db.conn);
        let counts: (i64, i64, i64, i64, i64) = conn.query_row(
            "SELECT request_count, metered_request_count, priced_count, input_reported, total_reported
             FROM usage_daily_rollups WHERE app_type = 'claude'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        assert_eq!(counts, (2, 1, 1, 1, 1));
        Ok(())
    }
}
