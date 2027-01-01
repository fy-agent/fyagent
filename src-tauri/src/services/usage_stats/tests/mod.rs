use super::pricing::{query_model_pricing_prefix, strip_model_date_suffix};
use super::*;
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_LEGACY;

mod backfill;
mod breakdown;
mod cost_evidence;
mod dedup;
mod filters;
mod pricing;
mod request_detail;
mod summary;

fn local_ts(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> i64 {
    match Local.with_ymd_and_hms(year, month, day, hour, minute, second) {
        chrono::LocalResult::Single(dt) => dt.timestamp(),
        chrono::LocalResult::Ambiguous(earliest, _) => earliest.timestamp(),
        chrono::LocalResult::None => panic!("valid local datetime"),
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_usage_log(
    conn: &Connection,
    request_id: &str,
    app_type: &str,
    provider_id: &str,
    model: &str,
    data_source: &str,
    created_at: i64,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    status_code: i64,
    total_cost_usd: &str,
) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported, cache_creation_reported,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                total_cost_usd, latency_ms, status_code, created_at, data_source
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, 1, 1, 1, '0', '0', '0', '0', ?, 100, ?, ?, ?)",
        params![
            request_id,
            provider_id,
            app_type,
            model,
            model,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_creation_tokens,
            total_cost_usd,
            status_code,
            created_at,
            data_source
        ],
    )?;
    Ok(())
}

fn create_legacy_nullable_logs_table(conn: &Connection) -> Result<(), AppError> {
    conn.execute(
        "CREATE TABLE proxy_request_logs (
                request_id TEXT PRIMARY KEY,
                app_type TEXT NOT NULL,
                model TEXT NOT NULL,
                input_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL,
                cache_read_tokens INTEGER NOT NULL,
                cache_creation_tokens INTEGER NOT NULL,
                status_code INTEGER NOT NULL,
                created_at INTEGER NOT NULL,
                data_source TEXT
            )",
        [],
    )?;
    Ok(())
}
