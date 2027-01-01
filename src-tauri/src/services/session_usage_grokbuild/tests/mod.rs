use super::*;
use crate::services::session_usage::get_sync_state;
use crate::services::usage_stats::SESSION_PROXY_DEDUP_WINDOW_SECONDS;
use chrono::TimeZone;
use std::io::Write;
use tempfile::tempdir;

mod archive_budgets;
mod archive_resolution;
mod boundary_resolution;
mod collision_recovery;
mod coverage_lineage;
mod event_import;
mod guarded_ownership;
mod legacy_pruning;
mod pricing_and_rescans;
mod shared_slots;
mod stable_migration;
mod takeover_and_folding;
mod turn_linkage;

/// 插入单条 Grok 会话记录到 proxy_request_logs
#[cfg(test)]
fn insert_grok_session_entry(
    db: &Database,
    request_id: &str,
    turn: &GrokCounters,
    cost_is_partial: bool,
    model: &str,
    session_id: &str,
    created_at: i64,
) -> Result<bool, AppError> {
    let conn = lock_conn!(db.conn);
    let mut claimed_live_fallback_ids = HashSet::new();
    let mut claimed_dedup_ids = HashSet::new();
    let outcome = insert_grok_session_entry_on_conn(
        &conn,
        request_id,
        request_id,
        None,
        true,
        None,
        turn,
        cost_is_partial,
        None,
        model,
        session_id,
        created_at,
        true,
        None,
        &mut claimed_live_fallback_ids,
        &mut claimed_dedup_ids,
    )?;
    Ok(matches!(
        outcome,
        GrokInsertOutcome::InsertedNew | GrokInsertOutcome::UpdatedExisting
    ))
}

/// 固定过去本地正午时间戳，避免 `ts + 60` 在本地午夜跨自然日导致夹具不稳定。
fn fixed_past_local_noon() -> i64 {
    chrono::Local
        .with_ymd_and_hms(2025, 6, 15, 12, 0, 0)
        .earliest()
        .expect("valid local noon")
        .timestamp()
}

/// 早于沉降窗的固定基准时刻（2023-11-14T22:13:20Z）
const OLD_EPOCH: i64 = 1_700_000_000;

fn epoch_to_rfc3339(epoch: i64) -> String {
    chrono::DateTime::from_timestamp(epoch, 0)
        .expect("valid epoch")
        .to_rfc3339()
}

/// 顶层 timestamp 用真实的数字 epoch 秒格式（RFC3339 兜底见 parses 测试）
fn usage_event_line(epoch: i64, prompt_id: &str, model_usage: &str) -> String {
    format!(
        r#"{{"timestamp":{epoch},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"{prompt_id}","stop_reason":"end_turn","usage":{{"modelUsage":{{{model_usage}}}}}}}}}}}"#
    )
}

/// 带事件级 costIsPartial 标记的变体
fn usage_event_line_partial(epoch: i64, prompt_id: &str, model_usage: &str) -> String {
    format!(
        r#"{{"timestamp":{epoch},"method":"_x.ai/session/update","params":{{"update":{{"sessionUpdate":"turn_completed","prompt_id":"{prompt_id}","stop_reason":"end_turn","usage":{{"costIsPartial":true,"modelUsage":{{{model_usage}}}}}}}}}}}"#
    )
}

fn model_counters(model: &str, input: u64, output: u64, cached: u64, calls: u64) -> String {
    model_counters_with_ticks(model, input, output, cached, calls, 0)
}

fn model_counters_with_ticks(
    model: &str,
    input: u64,
    output: u64,
    cached: u64,
    calls: u64,
    ticks: u64,
) -> String {
    format!(
        r#""{model}":{{"inputTokens":{input},"outputTokens":{output},"cachedReadTokens":{cached},"reasoningTokens":0,"modelCalls":{calls},"apiDurationMs":1000,"costUsdTicks":{ticks}}}"#
    )
}

fn write_session_file(dir: &Path, session_id: &str, lines: &[String]) -> PathBuf {
    let session_dir = dir.join("sessions").join("enc-project").join(session_id);
    std::fs::create_dir_all(&session_dir).expect("create session dir");
    let path = session_dir.join("updates.jsonl");
    let mut file = std::fs::File::create(&path).expect("create updates.jsonl");
    for line in lines {
        writeln!(file, "{line}").expect("write line");
    }
    path
}

/// (request_id, input, output, cache_read, input_token_semantics)
type GrokSessionRow = (String, u32, u32, u32, i64);

fn query_rows(db: &Database) -> Result<Vec<GrokSessionRow>, AppError> {
    let conn = lock_conn!(db.conn);
    let mut stmt = conn
        .prepare(
            "SELECT request_id, input_tokens, output_tokens, cache_read_tokens, input_token_semantics
             FROM proxy_request_logs WHERE data_source = 'grok_session' ORDER BY request_id",
        )
        .expect("prepare");
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .expect("query")
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}

fn query_costs(db: &Database) -> Result<Vec<(String, String)>, AppError> {
    let conn = lock_conn!(db.conn);
    let mut stmt = conn
        .prepare(
            "SELECT request_id, total_cost_usd FROM proxy_request_logs
             WHERE data_source = 'grok_session' ORDER BY created_at, request_id",
        )
        .expect("prepare");
    let rows = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}
