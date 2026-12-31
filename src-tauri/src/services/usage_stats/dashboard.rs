//! Read-only dashboard projections. Detail and retained daily rows share the legacy
//! normalization and cross-source deduplication rules.
use super::{
    data_source_expr, effective_model_sql, effective_usage_log_filter,
    effective_usage_log_filter_for_range, folded_app_type_sql, fresh_input_sql,
    normalized_session_id_sql, UsageSummary,
};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::services::sql_helpers::{
    rollup_fresh_input_reported_sql, rollup_priced_count_sql, unmetered_error_sql,
    usage_fresh_input_reported_sql, usage_priced_sql, usage_rate_denominator_reported_sql,
    usage_total_reported_sql,
};
use chrono::{Days, Local, NaiveDate, TimeZone, Utc};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

const LOCAL_SOURCES: &[(&str, &str)] = &[
    ("claude", "session_log"),
    ("codex", "codex_session"),
    ("gemini", "gemini_session"),
    ("opencode", "opencode_session"),
    ("grokbuild", "grok_session"),
];
const UNSUPPORTED: &[&str] = &["workbuddy", "qoderwork", "trae-work", "omp"];
fn usage_app_id(app: &str) -> &str {
    match app {
        "claude-code" | "claude-desktop" => "claude",
        other => other,
    }
}
const STALE_AFTER_MS: i64 = 15 * 60 * 1000;

#[derive(Clone, Debug, Serialize)]
pub struct Reason {
    code: &'static str,
    message: &'static str,
}
const fn reason(code: &'static str, message: &'static str) -> Reason {
    Reason { code, message }
}
const NO_SOURCE: Reason = reason("no_log_source", "此客户端尚无可读取的本地用量来源");
const NO_SCAN: Reason = reason("no_successful_sync", "尚未成功读取此客户端的本地用量日志");
const STALE: Reason = reason("stale_reading", "距上次成功同步已超过 15 分钟");
const NO_TOKENS: Reason = reason("token_field_absent", "用量记录未完整提供所需的 Token 计数");
const NO_CACHE: Reason = reason("cache_field_absent", "用量记录未完整提供此缓存字段");
const NO_INPUT: Reason = reason("no_cacheable_input", "尚无输入 Token 可用于计算命中率");
const NO_PRICE: Reason = reason("pricing_unavailable", "缺少可核实的完整计价记录");
const NO_SESSION: Reason = reason("session_usage_unavailable", "未找到此会话的本地用量明细");

#[derive(Debug, Serialize)]
pub struct Metric<T> {
    value: Option<T>,
    reason: Option<Reason>,
}
impl<T> Metric<T> {
    fn from_result(result: Result<T, Reason>) -> Self {
        match result {
            Ok(value) => Self {
                value: Some(value),
                reason: None,
            },
            Err(reason) => Self {
                value: None,
                reason: Some(reason),
            },
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageMetrics {
    total_tokens: Metric<u64>,
    input_tokens: Metric<u64>,
    output_tokens: Metric<u64>,
    cache_creation_tokens: Metric<u64>,
    cache_read_tokens: Metric<u64>,
    cache_hit_rate: Metric<f64>,
    estimated_cost_usd: Metric<f64>,
    requests: Metric<u64>,
    source_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSource {
    source_id: String,
    app_type: String,
    availability: &'static str,
    reason: Option<Reason>,
    last_sync_completed_at: Option<i64>,
    last_recorded_at: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct UsageDashboard {
    summary: UsageMetrics,
    trends: Vec<Trend>,
    sources: Vec<UsageSource>,
}
#[derive(Debug, Serialize)]
struct Trend {
    date: NaiveDate,
    metrics: UsageMetrics,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayBreakdown {
    date: NaiveDate,
    summary: UsageMetrics,
    by_app: Vec<AppUsage>,
    by_model: Vec<ModelUsage>,
    top_sessions: Vec<SessionUsage>,
    session_coverage_reason: Option<Reason>,
    sources: Vec<UsageSource>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AppUsage {
    app_type: String,
    metrics: UsageMetrics,
}
#[derive(Debug, Serialize)]
struct ModelUsage {
    model: String,
    metrics: UsageMetrics,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionUsage {
    app_type: String,
    session_id: String,
    metrics: UsageMetrics,
}
#[derive(Debug, Serialize)]
pub struct SessionUsageDetail {
    #[serde(flatten)]
    legacy: UsageSummary,
    metrics: UsageMetrics,
    sources: Vec<UsageSource>,
}

#[derive(Default)]
struct Counters {
    requests: u64,
    metered_requests: u64,
    fresh: u64,
    output: u64,
    creation: u64,
    read: u64,
    input_reported: u64,
    output_reported: u64,
    creation_reported: u64,
    read_reported: u64,
    denominator_reported: u64,
    fresh_input_reported: u64,
    total_reported: u64,
    priced: u64,
    usd: f64,
    source_ids: BTreeSet<String>,
}
impl Counters {
    fn total(&self) -> u64 {
        self.fresh + self.output + self.creation + self.read
    }
    fn add(&mut self, row: &Counters) {
        self.requests += row.requests;
        self.metered_requests += row.metered_requests;
        self.fresh += row.fresh;
        self.output += row.output;
        self.creation += row.creation;
        self.read += row.read;
        self.input_reported += row.input_reported;
        self.output_reported += row.output_reported;
        self.creation_reported += row.creation_reported;
        self.read_reported += row.read_reported;
        self.denominator_reported += row.denominator_reported;
        self.fresh_input_reported += row.fresh_input_reported;
        self.total_reported += row.total_reported;
        self.priced += row.priced;
        self.usd += row.usd;
        self.source_ids.extend(row.source_ids.iter().cloned());
    }
    fn metrics(self, sources: &[UsageSource], missing_session: bool) -> UsageMetrics {
        let readable = sources
            .iter()
            .any(|s| s.availability == "available" && s.last_sync_completed_at.is_some());
        let source_unavailable_reason = sources.iter().find_map(|s| {
            s.reason
                .as_ref()
                .filter(|r| matches!(r.code, "no_log_source" | "source_unreadable"))
                .cloned()
        });
        let empty_reason = if self.requests > 0 {
            None
        } else if missing_session {
            if !readable {
                source_unavailable_reason.or(Some(NO_SESSION))
            } else {
                Some(NO_SESSION)
            }
        } else if readable {
            None
        } else {
            sources
                .iter()
                .find_map(|s| s.reason.clone())
                .or(Some(NO_SCAN))
        };
        let counter = |value| Metric::from_result(empty_reason.clone().map_or(Ok(value), Err));
        let token = |reported, value| {
            if let Some(reason) = &empty_reason {
                Metric::from_result(Err(reason.clone()))
            } else if self.requests == 0
                || (self.metered_requests > 0 && reported == self.metered_requests)
            {
                Metric::from_result(Ok(value))
            } else {
                Metric::from_result(Err(NO_TOKENS))
            }
        };
        let covered = |reported, value| {
            Metric::from_result(if let Some(reason) = &empty_reason {
                Err(reason.clone())
            } else if self.requests == 0
                || (self.metered_requests > 0 && reported == self.metered_requests)
            {
                Ok(value)
            } else {
                Err(NO_CACHE)
            })
        };
        let denominator = self.fresh + self.creation + self.read;
        let rate = if let Some(reason) = &empty_reason {
            Err(reason.clone())
        } else if self.requests == 0 {
            Err(NO_INPUT)
        } else if self.metered_requests == 0 || self.input_reported != self.metered_requests {
            Err(NO_TOKENS)
        } else if self.read_reported != self.metered_requests {
            Err(NO_CACHE)
        } else if self.read != 0 && self.denominator_reported != self.metered_requests {
            // Fresh-input protocols account for cache creation separately.
            Err(NO_CACHE)
        } else if denominator == 0 {
            Err(NO_INPUT)
        } else {
            Ok(self.read as f64 / denominator as f64)
        };
        let cost = if let Some(reason) = &empty_reason {
            Err(reason.clone())
        } else if self.requests == 0 {
            Ok(0.0)
        } else if self.metered_requests > 0
            && self.priced == self.metered_requests
            && self.input_reported == self.metered_requests
            && self.output_reported == self.metered_requests
        {
            Ok(self.usd)
        } else {
            Err(NO_PRICE)
        };
        let source_ids = if self.source_ids.is_empty() {
            sources
                .iter()
                .filter(|s| {
                    !readable
                        || missing_session
                        || (s.availability == "available" && s.last_sync_completed_at.is_some())
                })
                .map(|s| s.source_id.clone())
                .collect()
        } else {
            self.source_ids.iter().cloned().collect()
        };
        UsageMetrics {
            total_tokens: token(self.total_reported, self.total()),
            input_tokens: token(self.fresh_input_reported, self.fresh),
            output_tokens: token(self.output_reported, self.output),
            cache_creation_tokens: covered(self.creation_reported, self.creation),
            cache_read_tokens: covered(self.read_reported, self.read),
            cache_hit_rate: Metric::from_result(rate),
            estimated_cost_usd: Metric::from_result(cost),
            requests: counter(self.requests),
            source_ids,
        }
    }
}

struct Bucket {
    day: NaiveDate,
    app: String,
    model: String,
    source: String,
    session: Option<String>,
    last_event_ms: Option<i64>,
    counters: Counters,
}

fn local_day_start(day: NaiveDate) -> Result<i64, AppError> {
    // Midnight can be skipped or repeated on a DST transition. Select the
    // first representable minute instead of adding fixed 24-hour intervals.
    for minute in 0..1440 {
        let wall = day.and_hms_opt(minute / 60, minute % 60, 0).unwrap();
        if let Some(time) = Local.from_local_datetime(&wall).earliest() {
            return Ok(time.timestamp());
        }
    }
    Err(AppError::Message("所选本地日期没有有效时间".into()))
}

fn escape_like_pattern(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len() + 2);
    escaped.push('%');
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped.push('%');
    escaped
}

// The same input columns feed all grouping levels, so day/app/model/session
// totals use exactly the same filters and normalized token units.
fn detail_columns(session: &str) -> String {
    let source = data_source_expr("l");
    let err = unmetered_error_sql("l");
    let app = folded_app_type_sql("l.app_type");
    let model = effective_model_sql("l");
    let fresh = fresh_input_sql("l");
    let priced = usage_priced_sql("l");
    let denom = usage_rate_denominator_reported_sql("l");
    let fresh_known = usage_fresh_input_reported_sql("l");
    let total_known = usage_total_reported_sql("l");
    format!(
        "date(l.created_at, 'unixepoch', 'localtime') AS day, {app} AS app,
        {model} AS model_key, {source} AS source, {session} AS session_key,
        l.created_at AS event_time, 1 AS requests,
        CASE WHEN {err} THEN 0 ELSE 1 END AS metered,
        {fresh} AS fresh,
        l.output_tokens AS output, l.cache_creation_tokens AS creation, l.cache_read_tokens AS read,
        (NOT {err} AND (l.cache_creation_reported OR l.cache_creation_tokens > 0)) AS creation_known,
        (NOT {err} AND (l.cache_read_reported OR l.cache_read_tokens > 0)) AS read_known,
        (NOT {err} AND {priced}) AS priced,
        CAST(l.total_cost_usd AS REAL) AS usd,
        (NOT {err} AND (l.input_reported OR l.input_tokens > 0)) AS input_known,
        (NOT {err} AND (l.output_reported OR l.output_tokens > 0)) AS output_known,
        (NOT {err} AND {denom}) AS denominator_known,
        (NOT {err} AND {fresh_known}) AS fresh_known,
        (NOT {err} AND {total_known}) AS total_known"
    )
}

fn group_buckets(cte: &str) -> String {
    format!(
        "WITH raw AS ({cte})
        SELECT day, app, model_key, source, session_key, MAX(event_time)*1000,
          SUM(requests), SUM(metered), SUM(fresh), SUM(output), SUM(creation), SUM(read),
          SUM(creation_known), SUM(read_known), SUM(priced), SUM(usd), SUM(input_known), SUM(output_known), SUM(denominator_known), SUM(fresh_known), SUM(total_known)
        FROM raw GROUP BY day, app, model_key, source, session_key"
    )
}

fn read_buckets(
    conn: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
) -> Result<Vec<Bucket>, AppError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(args, |row| {
        let app: String = row.get(1)?;
        let source: String = row.get(3)?;
        let day: String = row.get(0)?;
        let day = day.parse().map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })?;
        Ok(Bucket {
            day,
            model: row.get(2)?,
            session: row.get(4)?,
            last_event_ms: row.get(5)?,
            counters: Counters {
                requests: row.get(6)?,
                metered_requests: row.get(7)?,
                fresh: row.get(8)?,
                output: row.get(9)?,
                creation: row.get(10)?,
                read: row.get(11)?,
                creation_reported: row.get(12)?,
                read_reported: row.get(13)?,
                priced: row.get(14)?,
                usd: row.get(15)?,
                input_reported: row.get(16)?,
                output_reported: row.get(17)?,
                denominator_reported: row.get(18)?,
                fresh_input_reported: row.get(19)?,
                total_reported: row.get(20)?,
                source_ids: [format!("{app}:{source}")].into_iter().collect(),
            },
            app,
            source,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn range_buckets(
    conn: &Connection,
    start: NaiveDate,
    end: NaiveDate,
    app: Option<&str>,
    model: Option<&str>,
    sessions: bool,
) -> Result<Vec<Bucket>, AppError> {
    let lo = local_day_start(start)?;
    let hi = local_day_start(
        end.succ_opt()
            .ok_or_else(|| AppError::Message("本地日期超出范围".into()))?,
    )?;
    let dedup = effective_usage_log_filter_for_range(conn, "l", Some(lo), Some(hi - 1))?;
    let model_pattern = model
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| escape_like_pattern(&m.to_lowercase()));
    // Native session rows always carry a navigable session ID. Proxy rows carry
    // client-provided session IDs for Claude, prefixed `codex_`/`grokbuild_`
    // session IDs for Responses clients, or IDs matching an existing native
    // session; synthetic per-request proxy UUIDs stay excluded from rankings.
    let session = if sessions {
        "CASE \
            WHEN COALESCE(l.data_source, 'proxy') <> 'proxy' THEN NULLIF(l.session_id, '') \
            WHEN l.session_id LIKE 'fygen\\_%' ESCAPE '\\' THEN NULL \
            WHEN l.app_type = 'codex' AND l.session_id LIKE 'codex\\_%' ESCAPE '\\' THEN NULLIF(substr(l.session_id, 7), '') \
            WHEN l.app_type = 'grokbuild' AND l.session_id LIKE 'grokbuild\\_%' ESCAPE '\\' THEN NULLIF(substr(l.session_id, 11), '') \
            WHEN l.app_type IN ('claude', 'claude-desktop') THEN NULLIF(l.session_id, '') \
            WHEN NULLIF(l.session_id, '') IS NOT NULL AND EXISTS ( \
                SELECT 1 FROM proxy_request_logs s \
                WHERE s.app_type = l.app_type \
                  AND COALESCE(s.data_source, 'proxy') <> 'proxy' \
                  AND s.session_id = l.session_id \
            ) THEN l.session_id \
        END"
    } else {
        "NULL"
    };
    let detail_cols = detail_columns(session);
    let l_app = folded_app_type_sql("l.app_type");
    let l_model = effective_model_sql("l");
    let r_app = folded_app_type_sql("r.app_type");
    let r_model = effective_model_sql("r");
    let r_fresh = fresh_input_sql("r");
    let r_priced = rollup_priced_count_sql("r");
    let r_denom = usage_rate_denominator_reported_sql("r");
    let r_fresh_rep = rollup_fresh_input_reported_sql("r");
    let r_total_rep = usage_total_reported_sql("r");
    let raw = format!(
        "SELECT {detail_cols} FROM proxy_request_logs l
          WHERE l.created_at >= ?1 AND l.created_at < ?2 AND {dedup}
            AND (?5 IS NULL OR {l_app} = ?5)
            AND (?6 IS NULL OR LOWER({l_model}) LIKE ?6 ESCAPE '\\')
        UNION ALL
        SELECT r.date, {r_app}, {r_model}, 'daily_rollup', NULL, NULL, r.request_count, COALESCE(r.metered_request_count, r.request_count), {r_fresh},
          r.output_tokens, r.cache_creation_tokens, r.cache_read_tokens,
          MAX(r.cache_creation_reported, r.cache_creation_tokens > 0),
          MAX(r.cache_read_reported, r.cache_read_tokens > 0),
          {r_priced}, CAST(r.total_cost_usd AS REAL),
          MAX(r.input_reported, r.input_tokens > 0), MAX(r.output_reported, r.output_tokens > 0),
          COALESCE(r.denominator_reported, r.request_count = 1 AND {r_denom}),
          {r_fresh_rep},
          COALESCE(r.total_reported, r.request_count = 1 AND {r_total_rep})
        FROM usage_daily_rollups r WHERE r.date BETWEEN ?3 AND ?4 AND r.request_count > 0
            AND (?5 IS NULL OR {r_app} = ?5)
            AND (?6 IS NULL OR LOWER({r_model}) LIKE ?6 ESCAPE '\\')"
    );
    read_buckets(
        conn,
        &group_buckets(&raw),
        params![
            lo,
            hi,
            start.to_string(),
            end.to_string(),
            app,
            model_pattern
        ],
    )
}

fn sources(
    conn: &Connection,
    rows: &[Bucket],
    app: Option<&str>,
    now_ms: i64,
) -> Result<Vec<UsageSource>, AppError> {
    let mut sources = BTreeMap::new();
    let mut query = conn.prepare(
        "SELECT app_type, readable, last_success_at_ms, scan_status FROM usage_source_sync",
    )?;
    let evidence = query
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (
                    r.get::<_, bool>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, String>(3)?,
                ),
            ))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    for &(key, source) in LOCAL_SOURCES {
        if app.is_some_and(|filter| filter != key) {
            continue;
        }
        let (readable, last_sync, status) = evidence
            .get(key)
            .map(|(readable, last_sync, status)| (*readable, *last_sync, status.as_str()))
            .unwrap_or((false, None, "unobserved"));
        let (availability, reason) = match (status, readable, last_sync) {
            ("complete", true, Some(ts)) if now_ms.saturating_sub(ts) > STALE_AFTER_MS => {
                ("stale", Some(STALE))
            }
            ("complete", true, Some(_)) => ("available", None),
            ("no_source", _, _) => (
                "unavailable",
                Some(reason("no_log_source", "未找到此客户端的本地用量日志")),
            ),
            ("unmetered", _, _) => (
                "unavailable",
                Some(reason("meter_not_reported", "日志中尚无可识别的用量记录")),
            ),
            ("scan_failed", _, _) => (
                "unavailable",
                Some(reason(
                    "source_unreadable",
                    "最近一次同步未能完整读取此来源",
                )),
            ),
            ("deferred", _, _) => (
                "unavailable",
                Some(reason("scan_deferred", "部分用量日志尚待同步完成")),
            ),
            _ => ("unavailable", Some(NO_SCAN)),
        };
        let source_id = format!("{key}:{source}");
        sources.insert(
            source_id.clone(),
            UsageSource {
                source_id,
                app_type: key.into(),
                availability,
                reason,
                last_sync_completed_at: last_sync,
                last_recorded_at: None,
            },
        );
    }
    for key in app.map(|a| vec![a]).unwrap_or_else(|| UNSUPPORTED.to_vec()) {
        if LOCAL_SOURCES.iter().any(|&(k, _)| k == key) {
            continue;
        }
        let source_id = format!("{key}:local");
        sources.insert(
            source_id.clone(),
            UsageSource {
                source_id,
                app_type: key.into(),
                availability: "unavailable",
                reason: Some(NO_SOURCE),
                last_sync_completed_at: None,
                last_recorded_at: None,
            },
        );
    }
    for row in rows {
        let id = format!("{}:{}", row.app, row.source);
        let s = sources.entry(id.clone()).or_insert_with(|| UsageSource {
            source_id: id,
            app_type: row.app.clone(),
            availability: "available",
            reason: None,
            last_sync_completed_at: None,
            last_recorded_at: None,
        });
        s.last_recorded_at = s.last_recorded_at.max(row.last_event_ms);
    }
    Ok(sources.into_values().collect())
}

impl Database {
    pub fn usage_dashboard(
        &self,
        days: u32,
        app: Option<&str>,
        model: Option<&str>,
    ) -> Result<UsageDashboard, AppError> {
        if !matches!(days, 1 | 7 | 30) {
            return Err(AppError::Message(
                "用量范围须为 1、7 或 30 个本地自然日".into(),
            ));
        }
        let app = app.map(usage_app_id);
        let now = Local::now();
        let end = now.date_naive();
        let start = end - Days::new(u64::from(days) - 1);
        let conn = lock_conn!(self.conn);
        let rows = range_buckets(&conn, start, end, app, model, false)?;
        let sources = sources(&conn, &rows, app, now.timestamp_millis())?;
        let mut all = Counters::default();
        let mut daily = BTreeMap::<_, Counters>::new();
        for row in rows {
            all.add(&row.counters);
            daily.entry(row.day).or_default().add(&row.counters);
        }
        let trends = start
            .iter_days()
            .take(days as usize)
            .map(|date| Trend {
                date,
                metrics: daily
                    .remove(&date)
                    .unwrap_or_default()
                    .metrics(&sources, false),
            })
            .collect();
        Ok(UsageDashboard {
            summary: all.metrics(&sources, false),
            trends,
            sources,
        })
    }

    pub fn usage_day_breakdown(
        &self,
        date: &str,
        app: Option<&str>,
        model: Option<&str>,
    ) -> Result<DayBreakdown, AppError> {
        let app = app.map(usage_app_id);
        let day: NaiveDate = date
            .parse()
            .map_err(|_| AppError::Message("日期格式应为 YYYY-MM-DD".into()))?;
        if day > Local::now().date_naive() {
            return Err(AppError::Message("所选日期晚于今天".into()));
        }
        if day.to_string() != date {
            return Err(AppError::Message("日期格式应为 YYYY-MM-DD".into()));
        }
        let conn = lock_conn!(self.conn);
        let rows = range_buckets(&conn, day, day, app, model, true)?;
        let sources = sources(&conn, &rows, app, Utc::now().timestamp_millis())?;
        let mut all = Counters::default();
        let mut apps = BTreeMap::<_, Counters>::new();
        let mut models = BTreeMap::<_, Counters>::new();
        let mut sessions = BTreeMap::<_, Counters>::new();
        let mut missing_session_ids = false;
        for row in rows {
            all.add(&row.counters);
            apps.entry(row.app.clone()).or_default().add(&row.counters);
            models.entry(row.model).or_default().add(&row.counters);
            if let Some(id) = row.session {
                sessions
                    .entry((row.app, id))
                    .or_default()
                    .add(&row.counters);
            } else if row.counters.metered_requests > 0 {
                missing_session_ids = true;
            }
        }
        sessions.retain(|_, c| c.metered_requests > 0);
        let by_app = ranked(apps)
            .into_iter()
            .map(|(app_type, c)| AppUsage {
                app_type,
                metrics: c.metrics(&sources, false),
            })
            .collect();
        let by_model = ranked(models)
            .into_iter()
            .map(|(model, c)| ModelUsage {
                model,
                metrics: c.metrics(&sources, false),
            })
            .collect();
        let partial_totals = sessions
            .values()
            .any(|c| c.metered_requests == 0 || c.total_reported != c.metered_requests);
        let session_coverage_reason = match (partial_totals, missing_session_ids) {
            (true, true) => Some(reason(
                "session_ranking_incomplete",
                "部分记录缺少会话 ID，部分会话缺少完整 Token 计数。已知总量优先排列",
            )),
            (true, false) => Some(reason(
                "session_ranking_incomplete",
                "部分会话缺少完整 Token 计数，已知总量优先排列",
            )),
            (false, true) => Some(reason(
                "session_id_unavailable",
                "部分记录来自按日归档或缺少客户端会话 ID，仅计入当日、客户端和模型用量",
            )),
            (false, false) => None,
        };
        let top_sessions = ranked(sessions)
            .into_iter()
            .take(10)
            .map(|((app_type, session_id), c)| SessionUsage {
                app_type,
                session_id,
                metrics: c.metrics(&sources, false),
            })
            .collect();
        Ok(DayBreakdown {
            date: day,
            summary: all.metrics(&sources, false),
            by_app,
            by_model,
            top_sessions,
            session_coverage_reason,
            sources,
        })
    }

    pub fn session_usage_detail(
        &self,
        app: &str,
        session_id: &str,
    ) -> Result<SessionUsageDetail, AppError> {
        let conn = lock_conn!(self.conn);
        let app = usage_app_id(app);
        let legacy = Self::session_summary_from_conn(&conn, app, session_id)?;
        let detail_cols = detail_columns("NULL");
        let session_expr = normalized_session_id_sql("l");
        let app_expr = folded_app_type_sql("l.app_type");
        let dedup = effective_usage_log_filter("l");
        let raw = format!(
            "SELECT {detail_cols} FROM proxy_request_logs l
             WHERE NULLIF({session_expr}, '') = ?1 AND {app_expr} = ?2 AND {dedup}"
        );
        let rows = read_buckets(&conn, &group_buckets(&raw), params![session_id, app])?;
        let sources = sources(&conn, &rows, Some(app), Utc::now().timestamp_millis())?;
        let mut counters = Counters::default();
        for row in rows {
            counters.add(&row.counters);
        }
        Ok(SessionUsageDetail {
            legacy,
            metrics: counters.metrics(&sources, true),
            sources,
        })
    }
}

fn ranked<K: Ord>(groups: BTreeMap<K, Counters>) -> Vec<(K, Counters)> {
    let mut groups: Vec<_> = groups.into_iter().collect();
    // Stable sort preserves the key order for equal totals.
    groups.sort_by_key(|(_, counts)| {
        if counts.metered_requests > 0 && counts.total_reported == counts.metered_requests {
            (false, std::cmp::Reverse(counts.total()))
        } else {
            (true, std::cmp::Reverse(0))
        }
    });
    groups
}

#[cfg(test)]
mod tests;
