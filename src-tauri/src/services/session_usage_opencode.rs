//! OpenCode 会话日志使用追踪
//!
//! 从 ~/.local/share/opencode/opencode.db (SQLite) 中提取精确 token 使用数据。
//!
//! ## 数据流
//! ```text
//! ~/.local/share/opencode/opencode.db
//!   → session / session_v2 表获取所有会话（按存储布局选择）
//!   → message / session_message 表获取 assistant 消息
//!   → 解析 data JSON 提取 tokens/cost/model
//!   → proxy_request_logs 表
//! ```
//!
//! OpenCode V2 把会话数据迁移到 `session_v2` / `session_message` 并冻结 V1
//! 表，因此检测到 V2 表时优先读取 V2；未迁移的库继续走 V1 布局。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::opencode_config::get_opencode_db_path;
use crate::proxy::usage::calculator::CostCalculator;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::session_usage::{
    is_session_usage_deduped_on_conn, is_within_legacy_boundary_with_prior_rollup_on_conn,
    metadata_modified_nanos, record_session_usage_dedup_on_conn, resolve_legacy_boundary,
    update_ledger_sync_state_on_conn, update_sync_state, LegacyPreUpgradeBoundary,
    SessionSyncResult,
};
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH;
use crate::services::usage_stats::{
    find_model_pricing, is_cost_complete, should_skip_session_insert, CostEvidence, DedupKey,
};
use rusqlite::OptionalExtension;
use rust_decimal::Decimal;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::SystemTime;

const OPENCODE_DATA_SOURCE: &str = "opencode_session";

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenCodeInsertOutcome {
    Imported,
    Skipped,
    UnverifiedLegacySkipped,
}

/// 从 opencode message.data JSON 中提取的 token 和费用数据
struct OpenCodeMessageData {
    input_reported: bool,
    output_reported: bool,
    cache_read_reported: bool,
    cache_creation_reported: bool,
    input_tokens: u32,
    output_tokens: u32,
    reasoning_tokens: u32,
    cache_read_tokens: u32,
    cache_write_tokens: u32,
    cost: f64,
    model_id: String,
    timestamp_ms: i64,
    completed_ms: i64,
}

struct OpenCodeMessageQueryResult {
    messages: Vec<(String, OpenCodeMessageData)>,
    has_incomplete_usage: bool,
}

/// OpenCode 数据库的存储布局。
///
/// V1 使用 `session` / `message` 表；V2（OpenCode 2.x）把会话数据迁移到
/// `session_v2` / `session_message` 并停止写入 V1 表。迁移后 V1 表仍然存在
/// 但内容冻结，因此检测到 V2 表时必须优先读取 V2。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenCodeSchema {
    V1,
    V2,
}

/// 探测数据库使用的存储布局：`session_v2` 与 `session_message` 同时存在
/// 视为 V2，否则回退 V1。
fn detect_schema(conn: &rusqlite::Connection) -> Result<OpenCodeSchema, AppError> {
    if sqlite_table_exists(conn, "session_v2")? && sqlite_table_exists(conn, "session_message")? {
        Ok(OpenCodeSchema::V2)
    } else {
        Ok(OpenCodeSchema::V1)
    }
}

fn sqlite_table_exists(conn: &rusqlite::Connection, table: &str) -> Result<bool, AppError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
    .map_err(|error| AppError::Database(format!("查询表 {table} 失败: {error}")))
}

/// 同步 OpenCode 使用数据
pub fn sync_opencode_usage(db: &Database) -> Result<SessionSyncResult, AppError> {
    let db_path = get_opencode_db_path();
    sync_opencode_usage_from(db, &db_path)
}

fn sync_opencode_usage_from(db: &Database, db_path: &Path) -> Result<SessionSyncResult, AppError> {
    if !db_path.exists() {
        return Ok(SessionSyncResult {
            imported: 0,
            skipped: 0,
            files_scanned: 0,
            suspected_duplicates: 0,
            deferred_files: 0,
            errors: vec![],
        });
    }

    let db_path_str = db_path.to_string_lossy().to_string();

    // 检查文件修改时间。
    // opencode 的数据库运行在 WAL 模式：新提交先落在 -wal 文件里，
    // 主库文件只有在 checkpoint 时才更新。因此必须同时考虑 -wal 的
    // mtime，否则会在 checkpoint 之前漏掉刚写入的会话。
    let metadata = fs::metadata(db_path)
        .map_err(|e| AppError::Config(format!("无法读取 opencode.db 元数据: {e}")))?;
    let mut file_modified = metadata_modified_nanos(&metadata);

    let wal_path = db_path.with_extension("db-wal");
    if let Ok(wal_meta) = fs::metadata(&wal_path) {
        file_modified = file_modified.max(metadata_modified_nanos(&wal_meta));
    }

    let cursors = crate::services::session_usage::load_sync_cursors(db)?;
    let last_modified = cursors.get(&db_path_str).map_or(0, |c| c.last_modified);

    // 文件未变化时走快速路径：若任意会话仍存在持久化的未核验升级前历史，必须持续向上暴露，
    // 绝不可返回空成功导致来源状态翻转为 complete。
    if file_modified <= last_modified {
        let key_prefix = format!("{db_path_str}:");
        let mut fast_result = SessionSyncResult {
            files_scanned: 1,
            ..Default::default()
        };
        let mut unresolved_sessions: Vec<&str> = cursors
            .iter()
            .filter_map(|(k, c)| {
                let sid = k.strip_prefix(&key_prefix)?;
                resolve_legacy_boundary(Some(c), true)
                    .is_some_and(|b| b.has_unresolved)
                    .then_some(sid)
            })
            .collect();
        unresolved_sessions.sort_unstable();
        for sid in unresolved_sessions {
            fast_result.suspected_duplicates = fast_result.suspected_duplicates.saturating_add(1);
            fast_result.errors.push(format!(
                "OpenCode 会话 {sid}: 升级前已归档区间仍未核验，旧区间已跳过以防重复计数"
            ));
        }
        return Ok(fast_result);
    }

    // 打开 opencode 的 SQLite 数据库（只读）
    let opencode_conn =
        rusqlite::Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| AppError::Database(format!("无法打开 opencode.db: {e}")))?;

    let mut result = SessionSyncResult {
        imported: 0,
        skipped: 0,
        files_scanned: 1,
        suspected_duplicates: 0,
        deferred_files: 0,
        errors: vec![],
    };
    let mut has_sync_errors = false;

    let schema = detect_schema(&opencode_conn)?;

    // 查询所有会话
    let sessions = query_sessions(&opencode_conn, schema)?;

    for (session_id, time_updated) in &sessions {
        // 检查会话是否需要重新同步
        let sync_key = format!("{db_path_str}:{session_id}");
        let prior_cursor = cursors.get(&sync_key);
        let sess_last_modified = prior_cursor.map_or(0, |c| c.last_modified);
        if *time_updated <= sess_last_modified {
            if resolve_legacy_boundary(prior_cursor, true).is_some_and(|b| b.has_unresolved) {
                result.suspected_duplicates = result.suspected_duplicates.saturating_add(1);
                result.errors.push(format!(
                    "OpenCode 会话 {session_id}: 升级前已归档区间仍未核验，旧区间已跳过以防重复计数"
                ));
            }
            continue; // 会话未更新，跳过
        }

        // 先从只读 opencode.db 读出本会话消息，避免持 fyagent.db 锁跨源读盘。
        let query_result = match query_assistant_messages(&opencode_conn, schema, session_id) {
            Ok(query_result) => query_result,
            Err(e) => {
                let msg = format!("OpenCode 会话消息查询失败 {session_id}: {e}");
                log::warn!("[OPENCODE-SYNC] 会话消息查询失败；详细信息仅返回当前同步结果");
                result.errors.push(msg);
                has_sync_errors = true;
                continue;
            }
        };

        let session_has_incomplete_usage = query_result.has_incomplete_usage;
        let mut session_imported: u32 = 0;
        let mut session_skipped: u32 = 0;
        let mut session_unverified_legacy: u32 = 0;
        let mut session_had_error = false;

        // 按会话包裹单事务：明细、session_usage_dedup 账本与冻结升级前边界的会话游标原子提交。
        let legacy_boundary = resolve_legacy_boundary(prior_cursor, true);
        let commit_result: Result<(), AppError> = {
            let conn = lock_conn!(db.conn);
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| AppError::Database(format!("启动 OpenCode 用量导入事务失败: {e}")))?;

            for (message_id, msg_data) in &query_result.messages {
                let request_id = format!("opencode_session:{session_id}:{message_id}");

                match insert_opencode_message_on_conn(
                    &tx,
                    &request_id,
                    msg_data,
                    session_id,
                    legacy_boundary,
                ) {
                    Ok(OpenCodeInsertOutcome::Imported) => session_imported += 1,
                    Ok(OpenCodeInsertOutcome::Skipped) => session_skipped += 1,
                    Ok(OpenCodeInsertOutcome::UnverifiedLegacySkipped) => {
                        session_skipped += 1;
                        session_unverified_legacy += 1;
                    }
                    Err(e) => {
                        let msg = format!("OpenCode 消息插入失败 {request_id}: {e}");
                        log::warn!("[OPENCODE-SYNC] 消息插入失败；详细信息仅返回当前同步结果");
                        result.errors.push(msg);
                        session_skipped += 1;
                        session_had_error = true;
                    }
                }
            }

            if !session_had_error && !session_has_incomplete_usage {
                let (persisted_boundary, persisted_watermark) =
                    LegacyPreUpgradeBoundary::persisted_fields(
                        legacy_boundary,
                        session_unverified_legacy,
                    );
                if let Err(e) = update_ledger_sync_state_on_conn(
                    &tx,
                    &sync_key,
                    *time_updated,
                    0,
                    persisted_boundary,
                    persisted_watermark,
                ) {
                    let msg = format!("OpenCode 会话同步状态更新失败 {session_id}: {e}");
                    log::warn!("[OPENCODE-SYNC] 会话同步状态更新失败；详细信息仅返回当前同步结果");
                    result.errors.push(msg);
                    session_had_error = true;
                }
            } else if !session_had_error
                && session_has_incomplete_usage
                && legacy_boundary
                    .is_some_and(|b| !b.already_frozen || session_unverified_legacy > 0)
            {
                // 会话因存在进行中消息暂缓推进 time_updated，但必须立即持久化冻结的升级前边界
                // 与未核验标记（负水位），避免后续重试前旧消息被删导致未核验状态丢失。
                let (persisted_boundary, persisted_watermark) =
                    LegacyPreUpgradeBoundary::persisted_fields(
                        legacy_boundary,
                        session_unverified_legacy,
                    );
                if let Err(e) = update_ledger_sync_state_on_conn(
                    &tx,
                    &sync_key,
                    sess_last_modified,
                    0,
                    persisted_boundary,
                    persisted_watermark,
                ) {
                    let msg = format!("OpenCode 会话同步状态更新失败 {session_id}: {e}");
                    log::warn!("[OPENCODE-SYNC] 会话同步状态更新失败；详细信息仅返回当前同步结果");
                    result.errors.push(msg);
                    session_had_error = true;
                }
            }

            if session_had_error {
                // 回滚本会话事务，确保 session_usage_dedup 与 proxy_request_logs 不偏斜且下次可重试。
                let _ = tx.rollback();
                Ok(())
            } else {
                tx.commit()
                    .map_err(|e| AppError::Database(format!("提交 OpenCode 用量导入事务失败: {e}")))
            }
        };

        if let Err(e) = commit_result {
            let msg = format!("OpenCode 会话事务提交失败 {session_id}: {e}");
            log::warn!("[OPENCODE-SYNC] 会话事务提交失败；详细信息仅返回当前同步结果");
            result.errors.push(msg);
            has_sync_errors = true;
            continue;
        }

        if session_had_error {
            has_sync_errors = true;
            continue;
        }

        result.imported += session_imported;
        result.skipped += session_skipped;
        if session_unverified_legacy > 0 {
            result.suspected_duplicates = result
                .suspected_duplicates
                .saturating_add(session_unverified_legacy);
            result.errors.push(format!(
                "OpenCode 会话 {session_id}: 升级前已归档区间缺少逐条身份记录，已跳过 {session_unverified_legacy} 条未核验历史消息以防重复计数"
            ));
        } else if legacy_boundary.is_some_and(|b| b.has_unresolved) {
            result.suspected_duplicates = result.suspected_duplicates.saturating_add(1);
            result.errors.push(format!(
                "OpenCode 会话 {session_id}: 升级前已归档区间仍未核验，旧区间已跳过以防重复计数"
            ));
        }

        if session_has_incomplete_usage {
            result.deferred_files = 1;
        }
    }

    // 若先前存在未核验升级前历史的会话已被从 opencode.db 移除，在变更扫描路径中同样必须继续暴露，
    // 防止因新增其他会话触发变更扫描后把来源状态洗白为 complete。
    let seen_sessions: HashSet<&str> = sessions.iter().map(|(sid, _)| sid.as_str()).collect();
    let key_prefix = format!("{db_path_str}:");
    let mut absent_unresolved_sessions: Vec<&str> = cursors
        .iter()
        .filter_map(|(k, c)| {
            let sid = k.strip_prefix(&key_prefix)?;
            if seen_sessions.contains(sid) {
                return None;
            }
            resolve_legacy_boundary(Some(c), true)
                .is_some_and(|b| b.has_unresolved)
                .then_some(sid)
        })
        .collect();
    absent_unresolved_sessions.sort_unstable();
    for sid in absent_unresolved_sessions {
        result.suspected_duplicates = result.suspected_duplicates.saturating_add(1);
        result.errors.push(format!(
            "OpenCode 会话 {sid}: 升级前已归档区间仍未核验（会话已从源库移除），旧区间已跳过以防重复计数"
        ));
    }

    // 仅在本轮完全成功时推进文件级状态；否则保留下次重试入口。
    if !has_sync_errors && result.deferred_files == 0 {
        update_sync_state(db, &db_path_str, file_modified, 0)?;
    }

    if result.imported > 0 {
        log::info!(
            "[OPENCODE-SYNC] 同步完成: 导入 {} 条, 跳过 {} 条, 扫描 {} 个会话",
            result.imported,
            result.skipped,
            sessions.len()
        );
    }

    Ok(result)
}

/// 查询所有会话的 (id, sync_watermark)
fn query_sessions(
    conn: &rusqlite::Connection,
    schema: OpenCodeSchema,
) -> Result<Vec<(String, i64)>, AppError> {
    let sessions_table = match schema {
        OpenCodeSchema::V1 => "session",
        OpenCodeSchema::V2 => "session_v2",
    };
    let messages_table = match schema {
        OpenCodeSchema::V1 => "message",
        OpenCodeSchema::V2 => "session_message",
    };
    let sql = format!(
        "SELECT s.id,
                MAX(s.time_updated, COALESCE(MAX(m.time_updated), s.time_updated)) AS sync_watermark
         FROM {sessions_table} s
         LEFT JOIN {messages_table} m ON m.session_id = s.id
         GROUP BY s.id
         ORDER BY sync_watermark"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| AppError::Database(format!("准备会话查询失败: {e}")))?;

    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(|e| AppError::Database(format!("查询会话失败: {e}")))?;

    let mut sessions = Vec::new();
    for row in rows {
        sessions.push(row.map_err(|e| AppError::Database(format!("读取会话行失败: {e}")))?);
    }

    Ok(sessions)
}

/// 提取 OpenCode 消息的 `time.completed` 正数完成时间戳；
/// 显式 `"completed": null` 或 `0` 代表消息仍在生成中，返回 `None`。
fn parse_completed_timestamp_ms(value: &serde_json::Value) -> Option<i64> {
    value
        .pointer("/time/completed")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok()))
                .or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
        })
        .filter(|&ts| ts > 0)
}

fn has_valid_completed_timestamp(value: &serde_json::Value) -> bool {
    parse_completed_timestamp_ms(value).is_some()
}

/// 查询某会话的已完成计费消息（V1: assistant，V2: assistant + compaction），
/// 并标记是否还有未完成 usage 消息。
fn query_assistant_messages(
    conn: &rusqlite::Connection,
    schema: OpenCodeSchema,
    session_id: &str,
) -> Result<OpenCodeMessageQueryResult, AppError> {
    // V2 的消息类型记录在 `type` 列上，上下文压缩请求的用量写在
    // type='compaction' 行（V1 中压缩摘要是 assistant 消息，无需特判）；
    // V1 需要按 data.role 过滤。
    let sql = match schema {
        OpenCodeSchema::V1 => {
            "SELECT id, data, NULL FROM message WHERE session_id = ?1 ORDER BY time_created"
        }
        OpenCodeSchema::V2 => {
            "SELECT id, data, type FROM session_message \
             WHERE session_id = ?1 AND type IN ('assistant', 'compaction') \
             ORDER BY time_created"
        }
    };
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| AppError::Database(format!("准备消息查询失败: {e}")))?;

    let rows = stmt
        .query_map([session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|e| AppError::Database(format!("查询消息失败: {e}")))?;

    let mut messages = Vec::new();
    let mut has_incomplete_usage = false;
    for row in rows {
        let (message_id, data_json, message_type) =
            row.map_err(|e| AppError::Database(format!("读取消息行失败: {e}")))?;

        // V2 的 assistant 消息没有 role 字段（由 `type` 列标识），
        // V1 消息仍按 data.role 过滤。
        let value: serde_json::Value = match serde_json::from_str(&data_json) {
            Ok(v) => v,
            Err(_) => continue,
        };

        if schema == OpenCodeSchema::V1
            && value.get("role").and_then(|r| r.as_str()) != Some("assistant")
        {
            continue;
        }

        // 必须有 tokens 字段
        if value.get("tokens").is_none() {
            continue;
        }

        // 跳过未完成的消息：进行中只有半截 token，若过早入账会冻结不完整快照。
        // assistant 用有效的正数 time.completed 判终态（显式 null/0 视为未完成）；
        // V2 compaction 用 status 终态（completed/failed），没有 time.completed 字段。
        let is_completed = if message_type.as_deref() == Some("compaction") {
            matches!(
                value.get("status").and_then(|s| s.as_str()),
                Some("completed") | Some("failed")
            )
        } else {
            has_valid_completed_timestamp(&value)
        };
        if !is_completed {
            has_incomplete_usage = true;
            continue;
        }

        if let Some(msg_data) = parse_message_data(&value) {
            messages.push((message_id, msg_data));
        }
    }

    Ok(OpenCodeMessageQueryResult {
        messages,
        has_incomplete_usage,
    })
}

/// 解析 opencode message.data JSON 为结构化数据
fn parse_message_data(value: &serde_json::Value) -> Option<OpenCodeMessageData> {
    let tokens = value.get("tokens")?;

    let input_tokens = tokens.get("input").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let output_tokens = tokens.get("output").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let reasoning_tokens = tokens
        .get("reasoning")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;

    let cache_obj = tokens.get("cache");
    let cache_read_tokens = cache_obj
        .and_then(|c| c.get("read"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let cache_write_tokens = cache_obj
        .and_then(|c| c.get("write"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;

    let input_reported = tokens
        .get("input")
        .and_then(serde_json::Value::as_u64)
        .is_some();
    let output_reported = tokens
        .get("output")
        .and_then(serde_json::Value::as_u64)
        .is_some();
    let completed_measurement = input_reported
        && output_reported
        && (has_valid_completed_timestamp(value)
            || value.get("status").and_then(serde_json::Value::as_str) == Some("completed"));
    // Empty in-progress snapshots do not measure zero.
    if input_tokens == 0
        && output_tokens == 0
        && reasoning_tokens == 0
        && cache_read_tokens == 0
        && cache_write_tokens == 0
        && !completed_measurement
    {
        return None;
    }

    let cost = value.get("cost").and_then(|v| v.as_f64()).unwrap_or(0.0);

    // V1 把模型 ID 放在 `modelID` 字符串里；V2 的 `model` 是
    // `{ id, providerID, variant }` 对象（也兼容纯字符串形态）。
    let model_id = value
        .get("modelID")
        .and_then(|v| v.as_str())
        .or_else(|| match value.get("model") {
            Some(serde_json::Value::String(model)) => Some(model.as_str()),
            Some(model) => model.get("id").and_then(|v| v.as_str()),
            None => None,
        })
        .unwrap_or("unknown")
        .to_string();

    let timestamp_ms = value
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let completed_ms = parse_completed_timestamp_ms(value).unwrap_or(timestamp_ms);

    Some(OpenCodeMessageData {
        input_reported,
        output_reported,
        cache_read_reported: tokens
            .pointer("/cache/read")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        cache_creation_reported: tokens
            .pointer("/cache/write")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        input_tokens,
        output_tokens,
        reasoning_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cost,
        model_id,
        timestamp_ms,
        completed_ms,
    })
}

/// 插入或补全单条 OpenCode 消息记录到 proxy_request_logs
#[cfg(test)]
fn insert_opencode_message(
    db: &Database,
    request_id: &str,
    msg: &OpenCodeMessageData,
    session_id: &str,
) -> Result<bool, AppError> {
    let conn = lock_conn!(db.conn);
    let outcome = insert_opencode_message_on_conn(&conn, request_id, msg, session_id, None)?;
    Ok(outcome == OpenCodeInsertOutcome::Imported)
}

struct StoredOpenCodeRow {
    input_tokens: u32,
    output_tokens: u32,
    cache_read_tokens: u32,
    cache_creation_tokens: u32,
    input_reported: bool,
    output_reported: bool,
    cache_read_reported: bool,
    cache_creation_reported: bool,
    model: String,
    input_cost_usd: String,
    output_cost_usd: String,
    cache_read_cost_usd: String,
    cache_creation_cost_usd: String,
    total_cost_usd: String,
    cost_complete: Option<bool>,
}

fn compute_opencode_costs(
    conn: &rusqlite::Connection,
    model_id: &str,
    reported_cost: f64,
    usage: &TokenUsage,
) -> (String, String, String, String, String, bool) {
    if reported_cost > 0.0 {
        (
            "0".to_string(),
            "0".to_string(),
            "0".to_string(),
            "0".to_string(),
            reported_cost.to_string(),
            true,
        )
    } else {
        match find_model_pricing(conn, model_id) {
            Some(pricing) => {
                let cost = CostCalculator::calculate_for_app(
                    "opencode",
                    usage,
                    &pricing,
                    Decimal::from(1),
                );
                let complete = is_cost_complete(
                    "opencode",
                    INPUT_TOKEN_SEMANTICS_FRESH,
                    CostEvidence::from_usage(usage),
                    Some(&pricing),
                );
                (
                    cost.input_cost.to_string(),
                    cost.output_cost.to_string(),
                    cost.cache_read_cost.to_string(),
                    cost.cache_creation_cost.to_string(),
                    cost.total_cost.to_string(),
                    complete,
                )
            }
            None => (
                "0".to_string(),
                "0".to_string(),
                "0".to_string(),
                "0".to_string(),
                "0".to_string(),
                false,
            ),
        }
    }
}

fn insert_opencode_message_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    msg: &OpenCodeMessageData,
    session_id: &str,
    legacy_boundary: Option<LegacyPreUpgradeBoundary>,
) -> Result<OpenCodeInsertOutcome, AppError> {
    let created_at = if msg.timestamp_ms > 0 {
        msg.timestamp_ms / 1000
    } else {
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    };

    // OpenCode 使用 Anthropic 风格：input 是新鲜输入，cache 单独计
    // output 包含 reasoning tokens（按输出计费）
    let output_with_reasoning = msg.output_tokens.saturating_add(msg.reasoning_tokens);

    // 先检查 proxy_request_logs 中是否存在存活明细行：允许更强证据就地补全存活行
    // （如旧版已提交的半截快照后续补齐 output），同时绝不重插已归档删除的行。
    let existing = conn
        .prepare_cached(
            "SELECT input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported, cache_creation_reported,
                    model, input_cost_usd, output_cost_usd, cache_read_cost_usd,
                    cache_creation_cost_usd, total_cost_usd, cost_complete
             FROM proxy_request_logs
             WHERE request_id = ?1 AND data_source = 'opencode_session'",
        )?
        .query_row([request_id], |row| {
            Ok(StoredOpenCodeRow {
                input_tokens: row.get::<_, i64>(0)?.max(0) as u32,
                output_tokens: row.get::<_, i64>(1)?.max(0) as u32,
                cache_read_tokens: row.get::<_, i64>(2)?.max(0) as u32,
                cache_creation_tokens: row.get::<_, i64>(3)?.max(0) as u32,
                input_reported: row.get(4)?,
                output_reported: row.get(5)?,
                cache_read_reported: row.get(6)?,
                cache_creation_reported: row.get(7)?,
                model: row.get(8)?,
                input_cost_usd: row.get(9)?,
                output_cost_usd: row.get(10)?,
                cache_read_cost_usd: row.get(11)?,
                cache_creation_cost_usd: row.get(12)?,
                total_cost_usd: row.get(13)?,
                cost_complete: row.get(14)?,
            })
        })
        .optional()
        .map_err(|e| AppError::Database(format!("查询 OpenCode 会话日志失败: {e}")))?;

    if let Some(old) = existing {
        let merged_model = if msg.model_id == "unknown" {
            old.model.clone()
        } else {
            msg.model_id.clone()
        };
        let usage = TokenUsage {
            input_tokens: msg.input_tokens.max(old.input_tokens),
            output_tokens: output_with_reasoning.max(old.output_tokens),
            cache_read_tokens: msg.cache_read_tokens.max(old.cache_read_tokens),
            cache_creation_tokens: msg.cache_write_tokens.max(old.cache_creation_tokens),
            input_reported: msg.input_reported || old.input_reported,
            output_reported: msg.output_reported || old.output_reported,
            cache_read_reported: msg.cache_read_reported || old.cache_read_reported,
            cache_creation_reported: msg.cache_creation_reported || old.cache_creation_reported,
            model: Some(merged_model.clone()),
            message_id: None,
        };
        let tokens_or_model_changed = usage.input_tokens != old.input_tokens
            || usage.output_tokens != old.output_tokens
            || usage.cache_read_tokens != old.cache_read_tokens
            || usage.cache_creation_tokens != old.cache_creation_tokens
            || merged_model != old.model;
        let measurements_improved = tokens_or_model_changed
            || usage.input_reported != old.input_reported
            || usage.output_reported != old.output_reported
            || usage.cache_read_reported != old.cache_read_reported
            || usage.cache_creation_reported != old.cache_creation_reported;
        // Pass-16 P2 #7：仅当新快照自身上报的各维度 token 测量与模型完整覆盖合并保留后的 `usage` 时，
        // 其携带的正向自报 `msg.cost` 才真实描述该保留测量；绝不允许较小回退快照（如 100/5 + cost=0.10）
        // 借新增 cache 存在性标记把便宜总价嫁接到较大的保留测量（100/10）上，并支持原始完整快照（100/10 + cost=0.25）后续重放修复。
        let incoming_covers_retained_tokens = msg.input_tokens >= usage.input_tokens
            && output_with_reasoning >= usage.output_tokens
            && msg.cache_read_tokens >= usage.cache_read_tokens
            && msg.cache_write_tokens >= usage.cache_creation_tokens
            && (msg.model_id != "unknown" || old.model == "unknown");
        let effective_msg_cost = if incoming_covers_retained_tokens {
            msg.cost
        } else {
            0.0
        };
        if !measurements_improved && effective_msg_cost <= 0.0 && old.cost_complete == Some(true) {
            record_session_usage_dedup_on_conn(
                conn,
                OPENCODE_DATA_SOURCE,
                request_id,
                request_id,
                true,
            )?;
            return Ok(OpenCodeInsertOutcome::Skipped);
        }

        let (
            mut input_cost,
            mut output_cost,
            mut cache_read_cost,
            mut cache_creation_cost,
            mut total_cost,
            mut cost_complete,
        ) = compute_opencode_costs(conn, &merged_model, effective_msg_cost, &usage);
        // Pass-10 P2 #10, Pass-11 P2 #7, Pass-14 P2 #14 & Pass-16 P2 #7：若模型与数值 token 计数均未变且无覆盖保留测量的正向自报 `cost`，
        // 仅因 `*_reported` 存在性标记补全触发刷新时：
        // - 既有行若已具备完整计价（`old.cost_complete == Some(true)`，或 v28 历史 `cost_complete IS NULL`
        //   且零分量明细的上游权威自报总额如 `0.25`），即使本地存在模型价目表也不得用本地重估价覆盖；
        // - 既有行若尚未显式完整计价，在新复算仍不完整时保留既有正值与既有有效完整性（不剥夺满足 v27/v28
        //   完整 I/O 证据的历史 `NULL` 行覆盖率），同时允许显式未完成（`Some(false)`）的本地估算升级为 `true`。
        let old_has_positive_cost = old
            .total_cost_usd
            .parse::<Decimal>()
            .is_ok_and(|d| d > Decimal::ZERO);
        let is_zero_cost_str = |s: &str| {
            s.trim()
                .parse::<Decimal>()
                .map(|d| d.is_zero())
                .unwrap_or(false)
        };
        let old_is_legacy_upstream_total = old.cost_complete.is_none()
            && old_has_positive_cost
            && is_zero_cost_str(&old.input_cost_usd)
            && is_zero_cost_str(&old.output_cost_usd)
            && is_zero_cost_str(&old.cache_read_cost_usd)
            && is_zero_cost_str(&old.cache_creation_cost_usd);
        let old_legacy_io_complete = (old.input_reported && old.output_reported)
            || (!old.input_reported
                && !old.output_reported
                && old.input_tokens > 0
                && old.output_tokens > 0);
        let old_effectively_complete = old.cost_complete == Some(true)
            || (old.cost_complete.is_none()
                && old_has_positive_cost
                && (old_is_legacy_upstream_total || old_legacy_io_complete));
        if !tokens_or_model_changed
            && effective_msg_cost <= 0.0
            && (old.cost_complete == Some(true)
                || old_is_legacy_upstream_total
                || (!cost_complete && old_has_positive_cost))
        {
            input_cost = old.input_cost_usd.clone();
            output_cost = old.output_cost_usd.clone();
            cache_read_cost = old.cache_read_cost_usd.clone();
            cache_creation_cost = old.cache_creation_cost_usd.clone();
            total_cost = old.total_cost_usd.clone();
            cost_complete = old_effectively_complete;
        }
        let costs_changed = total_cost != old.total_cost_usd
            || input_cost != old.input_cost_usd
            || output_cost != old.output_cost_usd
            || cache_read_cost != old.cache_read_cost_usd
            || cache_creation_cost != old.cache_creation_cost_usd;
        if !measurements_improved && !costs_changed && old.cost_complete == Some(cost_complete) {
            record_session_usage_dedup_on_conn(
                conn,
                OPENCODE_DATA_SOURCE,
                request_id,
                request_id,
                true,
            )?;
            return Ok(OpenCodeInsertOutcome::Skipped);
        }

        let updated_rows = conn
            .execute(
                "UPDATE proxy_request_logs SET
                    model = ?1, request_model = ?1,
                    input_tokens = ?2, output_tokens = ?3,
                    cache_read_tokens = ?4, cache_creation_tokens = ?5,
                    input_cost_usd = ?6, output_cost_usd = ?7,
                    cache_read_cost_usd = ?8, cache_creation_cost_usd = ?9,
                    total_cost_usd = ?10,
                    cache_read_reported = ?11, cache_creation_reported = ?12,
                    input_reported = ?13, output_reported = ?14,
                    cost_complete = ?15
                 WHERE request_id = ?16 AND data_source = 'opencode_session'",
                rusqlite::params![
                    merged_model,
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.cache_read_tokens,
                    usage.cache_creation_tokens,
                    input_cost,
                    output_cost,
                    cache_read_cost,
                    cache_creation_cost,
                    total_cost,
                    usage.cache_read_reported,
                    usage.cache_creation_reported,
                    usage.input_reported,
                    usage.output_reported,
                    cost_complete,
                    request_id,
                ],
            )
            .map_err(|e| AppError::Database(format!("补全 OpenCode 会话日志失败: {e}")))?;

        record_session_usage_dedup_on_conn(
            conn,
            OPENCODE_DATA_SOURCE,
            request_id,
            request_id,
            true,
        )?;
        return Ok(if updated_rows > 0 {
            OpenCodeInsertOutcome::Imported
        } else {
            OpenCodeInsertOutcome::Skipped
        });
    }

    // 持久去重账本命中：说明该消息曾导入或已由代理记账（且原明细已被 30 天归档剪枝）。
    if is_session_usage_deduped_on_conn(conn, OPENCODE_DATA_SOURCE, request_id, request_id, true)? {
        return Ok(OpenCodeInsertOutcome::Skipped);
    }

    // 冻结的升级前旧区间：缺少逐条明细与账本身份但同来源当日存在历史日归档 ->
    // 跳过入库防双算、绝不写伪账本键，并向调用方如实报告未核验的升级前历史区间。
    if is_within_legacy_boundary_with_prior_rollup_on_conn(
        conn,
        "opencode",
        "_opencode_session",
        created_at,
        Some(msg.completed_ms),
        legacy_boundary,
    )? {
        return Ok(OpenCodeInsertOutcome::UnverifiedLegacySkipped);
    }

    let dedup_key = DedupKey {
        app_type: "opencode",
        model: &msg.model_id,
        input_tokens: msg.input_tokens,
        output_tokens: output_with_reasoning,
        cache_read_tokens: msg.cache_read_tokens,
        cache_creation_tokens: msg.cache_write_tokens,
        created_at,
    };
    if should_skip_session_insert(conn, request_id, &dedup_key)? {
        record_session_usage_dedup_on_conn(
            conn,
            OPENCODE_DATA_SOURCE,
            request_id,
            request_id,
            true,
        )?;
        return Ok(OpenCodeInsertOutcome::Skipped);
    }

    let usage = TokenUsage {
        input_tokens: msg.input_tokens,
        output_tokens: output_with_reasoning,
        cache_read_tokens: msg.cache_read_tokens,
        cache_creation_tokens: msg.cache_write_tokens,
        input_reported: msg.input_reported,
        output_reported: msg.output_reported,
        cache_read_reported: msg.cache_read_reported,
        cache_creation_reported: msg.cache_creation_reported,
        model: Some(msg.model_id.clone()),
        message_id: None,
    };
    let (input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost, cost_complete) =
        compute_opencode_costs(conn, &msg.model_id, msg.cost, &usage);

    let inserted_rows = conn.execute(
        "INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, error_message, session_id,
            provider_type, is_streaming, cost_multiplier, created_at, data_source, cache_read_reported, cache_creation_reported, input_reported, output_reported, cost_complete
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29)",
        rusqlite::params![
            request_id,
            "_opencode_session",   // provider_id
            "opencode",            // app_type
            msg.model_id,
            msg.model_id,          // request_model = model
            msg.input_tokens,
            output_with_reasoning,
            msg.cache_read_tokens,
            msg.cache_write_tokens,
            input_cost,
            output_cost,
            cache_read_cost,
            cache_creation_cost,
            total_cost,
            0i64,                  // latency_ms
            Option::<i64>::None,   // first_token_ms
            200i64,                // status_code
            Option::<String>::None,// error_message
            Some(session_id.to_string()),
            Some("opencode_session"), // provider_type
            1i64,                  // is_streaming
            "1.0",                 // cost_multiplier
            created_at,
            "opencode_session",    // data_source
            msg.cache_read_reported,
            msg.cache_creation_reported,
            msg.input_reported,
            msg.output_reported,
            cost_complete,
        ],
    )
    .map_err(|e| AppError::Database(format!("插入 OpenCode 会话日志失败: {e}")))?;

    record_session_usage_dedup_on_conn(conn, OPENCODE_DATA_SOURCE, request_id, request_id, true)?;
    Ok(if inserted_rows > 0 {
        OpenCodeInsertOutcome::Imported
    } else {
        OpenCodeInsertOutcome::Skipped
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_message_data_full() {
        let json: serde_json::Value = serde_json::json!({
            "role": "assistant",
            "cost": 0.0023113,
            "tokens": {
                "total": 56554,
                "input": 3272,
                "output": 383,
                "reasoning": 419,
                "cache": {
                    "write": 0,
                    "read": 52480
                }
            },
            "modelID": "deepseek-v4-pro",
            "providerID": "deepseek",
            "time": {
                "created": 1779755333700i64,
                "completed": 1779755350639i64
            }
        });
        let data = parse_message_data(&json).unwrap();
        assert_eq!(data.input_tokens, 3272);
        assert_eq!(data.output_tokens, 383);
        assert_eq!(data.reasoning_tokens, 419);
        assert_eq!(data.cache_read_tokens, 52480);
        assert_eq!(data.cache_write_tokens, 0);
        assert!((data.cost - 0.0023113).abs() < 1e-10);
        assert_eq!(data.model_id, "deepseek-v4-pro");
        assert_eq!(data.timestamp_ms, 1779755333700);
    }

    #[test]
    fn test_parse_message_data_missing_cache() {
        let json: serde_json::Value = serde_json::json!({
            "role": "assistant",
            "cost": 0.0,
            "tokens": {
                "input": 1000,
                "output": 200
            },
            "modelID": "mimo-v2.5-pro",
            "time": { "created": 1779755333700i64 }
        });
        let data = parse_message_data(&json).unwrap();
        assert_eq!(data.input_tokens, 1000);
        assert_eq!(data.output_tokens, 200);
        assert_eq!(data.reasoning_tokens, 0);
        assert_eq!(data.cache_read_tokens, 0);
        assert_eq!(data.cache_write_tokens, 0);
    }

    #[test]
    fn test_parse_message_data_skips_zero_tokens() {
        let json: serde_json::Value = serde_json::json!({
            "role": "assistant",
            "tokens": {
                "input": 0,
                "output": 0,
                "reasoning": 0,
                "cache": { "read": 0, "write": 0 }
            },
            "modelID": "test"
        });
        assert!(parse_message_data(&json).is_none());
    }

    #[test]
    fn test_parse_message_data_ignores_role() {
        // parse_message_data does not filter by role; that's the caller's job
        let json: serde_json::Value = serde_json::json!({
            "role": "user",
            "tokens": { "input": 100, "output": 0 }
        });
        let data = parse_message_data(&json).unwrap();
        assert_eq!(data.input_tokens, 100);
    }

    #[test]
    fn test_query_assistant_messages_skips_incomplete() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT);",
        )
        .unwrap();

        let done = serde_json::json!({
            "role": "assistant",
            "tokens": { "input": 1000, "output": 200 },
            "modelID": "m",
            "time": { "created": 1, "completed": 2 }
        })
        .to_string();
        let in_progress = serde_json::json!({
            "role": "assistant",
            "tokens": { "input": 500, "output": 0 },
            "modelID": "m",
            "time": { "created": 3 }
        })
        .to_string();

        conn.execute(
            "INSERT INTO message VALUES ('done', 's1', 1, ?1), ('wip', 's1', 2, ?2)",
            rusqlite::params![done, in_progress],
        )
        .unwrap();

        let result = query_assistant_messages(&conn, OpenCodeSchema::V1, "s1").unwrap();
        // 只返回已完成（带 time.completed）的消息，半截的被跳过
        assert_eq!(result.messages.len(), 1);
        assert_eq!(result.messages[0].0, "done");
        assert!(result.has_incomplete_usage);
    }

    #[test]
    fn test_query_sessions_uses_message_update_watermark() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session (id TEXT, time_updated INTEGER);
             CREATE TABLE message (
                 id TEXT,
                 session_id TEXT,
                 time_created INTEGER,
                 time_updated INTEGER,
                 data TEXT
             );
             INSERT INTO session VALUES ('s1', 100);
             INSERT INTO message VALUES ('m1', 's1', 90, 200, '{}');",
        )
        .unwrap();

        let sessions = query_sessions(&conn, OpenCodeSchema::V1).unwrap();
        assert_eq!(sessions, vec![("s1".to_string(), 200)]);
    }

    #[test]
    fn test_detect_schema_prefers_v2_when_present() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE session (id TEXT); CREATE TABLE message (id TEXT);")
            .unwrap();
        assert_eq!(detect_schema(&conn).unwrap(), OpenCodeSchema::V1);

        conn.execute_batch(
            "CREATE TABLE session_v2 (id TEXT); CREATE TABLE session_message (id TEXT);",
        )
        .unwrap();
        assert_eq!(detect_schema(&conn).unwrap(), OpenCodeSchema::V2);
    }

    #[test]
    fn test_parse_message_data_v2_model_object() {
        // V2 的 assistant 消息没有 role 字段，model 是对象
        let json: serde_json::Value = serde_json::json!({
            "agent": "build",
            "cost": 0.00143667,
            "tokens": {
                "input": 1373,
                "output": 96,
                "reasoning": 0,
                "cache": { "read": 391040, "write": 0 }
            },
            "model": { "id": "deepseek-v4.1-flash", "providerID": "opencode-go", "variant": "max" },
            "time": {
                "created": 1789945285532i64,
                "streamed": 1789945288379i64,
                "completed": 1789945288526i64
            }
        });
        let data = parse_message_data(&json).unwrap();
        assert_eq!(data.model_id, "deepseek-v4.1-flash");
        assert_eq!(data.input_tokens, 1373);
        assert_eq!(data.cache_read_tokens, 391040);
        assert_eq!(data.timestamp_ms, 1789945285532);
    }

    #[test]
    fn test_parse_message_data_v2_model_string() {
        // 兼容 model 为纯字符串的形态
        let json: serde_json::Value = serde_json::json!({
            "tokens": { "input": 10, "output": 1 },
            "model": "some-model"
        });
        let data = parse_message_data(&json).unwrap();
        assert_eq!(data.model_id, "some-model");
    }

    #[test]
    fn test_query_sessions_v2_uses_message_update_watermark() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session_v2 (id TEXT, time_updated INTEGER);
             CREATE TABLE session_message (
                 id TEXT,
                 session_id TEXT,
                 type TEXT,
                 time_created INTEGER,
                 time_updated INTEGER,
                 data TEXT
             );
             INSERT INTO session_v2 VALUES ('s1', 100);
             INSERT INTO session_message VALUES ('m1', 's1', 'assistant', 90, 200, '{}');",
        )
        .unwrap();

        let sessions = query_sessions(&conn, OpenCodeSchema::V2).unwrap();
        assert_eq!(sessions, vec![("s1".to_string(), 200)]);
    }

    #[test]
    fn test_query_assistant_messages_v2_filters_by_type() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session_message (
                 id TEXT,
                 session_id TEXT,
                 type TEXT,
                 time_created INTEGER,
                 data TEXT
             );",
        )
        .unwrap();

        let done = serde_json::json!({
            "tokens": { "input": 1000, "output": 200 },
            "model": { "id": "m" },
            "time": { "created": 1, "completed": 2 }
        })
        .to_string();
        let in_progress = serde_json::json!({
            "tokens": { "input": 500, "output": 0 },
            "model": { "id": "m" },
            "time": { "created": 3 }
        })
        .to_string();
        let user = serde_json::json!({
            "tokens": { "input": 1, "output": 0 }
        })
        .to_string();

        conn.execute(
            "INSERT INTO session_message VALUES ('done', 's1', 'assistant', 1, ?1),
                                                ('wip', 's1', 'assistant', 2, ?2),
                                                ('u1', 's1', 'user', 3, ?3)",
            rusqlite::params![done, in_progress, user],
        )
        .unwrap();

        let result = query_assistant_messages(&conn, OpenCodeSchema::V2, "s1").unwrap();
        // 只返回已完成（带 time.completed）的 assistant 消息；user 行被 type 过滤
        assert_eq!(result.messages.len(), 1);
        assert_eq!(result.messages[0].0, "done");
        assert!(result.has_incomplete_usage);
    }

    #[test]
    fn test_query_assistant_messages_v2_includes_completed_compaction() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session_message (
                 id TEXT,
                 session_id TEXT,
                 type TEXT,
                 time_created INTEGER,
                 data TEXT
             );",
        )
        .unwrap();

        // V2 compaction：终态由 status 表示，没有 time.completed
        let compaction_done = serde_json::json!({
            "status": "completed",
            "tokens": { "input": 741, "output": 2604 },
            "cost": 0.004736382,
            "model": { "id": "deepseek-v4.1-flash" },
            "time": { "created": 10 }
        })
        .to_string();
        let compaction_wip = serde_json::json!({
            "status": "pending",
            "tokens": { "input": 100, "output": 0 },
            "model": { "id": "deepseek-v4.1-flash" },
            "time": { "created": 11 }
        })
        .to_string();
        // 失败的压缩请求同样产生了计费用量，也要导入
        let compaction_failed = serde_json::json!({
            "status": "failed",
            "tokens": { "input": 300, "output": 0 },
            "cost": 0.001,
            "model": { "id": "deepseek-v4.1-flash" },
            "time": { "created": 12 }
        })
        .to_string();
        let assistant = serde_json::json!({
            "tokens": { "input": 1000, "output": 200 },
            "model": { "id": "m" },
            "time": { "created": 13, "completed": 14 }
        })
        .to_string();

        conn.execute(
            "INSERT INTO session_message VALUES ('c1', 's1', 'compaction', 1, ?1),
                                                ('c2', 's1', 'compaction', 2, ?2),
                                                ('c3', 's1', 'compaction', 3, ?3),
                                                ('a1', 's1', 'assistant', 4, ?4)",
            rusqlite::params![
                compaction_done,
                compaction_wip,
                compaction_failed,
                assistant
            ],
        )
        .unwrap();

        let result = query_assistant_messages(&conn, OpenCodeSchema::V2, "s1").unwrap();
        // compaction(completed/failed) 与 assistant 都要采到；pending 的压缩被跳过
        let ids: Vec<&str> = result.messages.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["c1", "c3", "a1"]);
        assert_eq!(result.messages[0].1.input_tokens, 741);
        assert_eq!(result.messages[0].1.model_id, "deepseek-v4.1-flash");
        assert_eq!(result.messages[1].1.input_tokens, 300);
        assert!(result.has_incomplete_usage);
    }

    #[test]
    fn rollup_and_prune_retouch_does_not_double_count_opencode_session() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempfile::tempdir().expect("tempdir");
        let oc_path = temp.path().join("opencode.db");
        let old_ts_ms = (chrono::Utc::now() - chrono::Duration::days(40)).timestamp() * 1000;

        {
            let oc_conn = rusqlite::Connection::open(&oc_path).expect("create opencode db");
            oc_conn
                .execute_batch(
                    "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_updated INTEGER);
                     CREATE TABLE session_message (
                         id TEXT PRIMARY KEY,
                         session_id TEXT,
                         type TEXT,
                         time_created INTEGER,
                         time_updated INTEGER,
                         data TEXT
                     );",
                )
                .unwrap();
            let msg = serde_json::json!({
                "tokens": { "input": 1000, "output": 200 },
                "model": { "id": "claude-sonnet-4-5" },
                "time": { "created": old_ts_ms, "completed": old_ts_ms + 1000 }
            })
            .to_string();
            oc_conn
                .execute(
                    "INSERT INTO session_v2 VALUES ('oc-s1', ?1)",
                    [old_ts_ms + 1000],
                )
                .unwrap();
            oc_conn
                .execute(
                    "INSERT INTO session_message VALUES ('oc-m1', 'oc-s1', 'assistant', ?1, ?2, ?3)",
                    rusqlite::params![old_ts_ms, old_ts_ms + 1000, msg],
                )
                .unwrap();
        }

        let r1 = sync_opencode_usage_from(&db, &oc_path)?;
        assert_eq!(r1.imported, 1);
        let s1 = db.get_usage_summary(None, None, Some("opencode"), None, None)?;
        assert_eq!(
            (
                s1.total_requests,
                s1.total_input_tokens,
                s1.total_output_tokens
            ),
            (1, 1000, 200)
        );

        assert_eq!(db.rollup_and_prune(30)?, 1);

        // 模拟归档后会话 time_updated 增大且文件 mtime 更新（清除游标以确保重新扫描）
        {
            let oc_conn = rusqlite::Connection::open(&oc_path).expect("reopen opencode db");
            oc_conn
                .execute(
                    "UPDATE session_v2 SET time_updated = ?1 WHERE id = 'oc-s1'",
                    [old_ts_ms + 50_000],
                )
                .unwrap();
        }
        lock_conn!(db.conn).execute("DELETE FROM session_log_sync", [])?;

        let r2 = sync_opencode_usage_from(&db, &oc_path)?;
        assert_eq!(r2.imported, 0, "已归档 OpenCode 消息不得再次导入");
        assert_eq!(r2.skipped, 1);

        let s2 = db.get_usage_summary(None, None, Some("opencode"), None, None)?;
        assert_eq!(
            (
                s2.total_requests,
                s2.total_input_tokens,
                s2.total_output_tokens
            ),
            (1, 1000, 200)
        );

        assert_eq!(db.rollup_and_prune(30)?, 0);
        let s3 = db.get_usage_summary(None, None, Some("opencode"), None, None)?;
        assert_eq!(
            (
                s3.total_requests,
                s3.total_input_tokens,
                s3.total_output_tokens
            ),
            (1, 1000, 200)
        );
        Ok(())
    }

    #[test]
    fn opencode_null_time_completed_is_deferred_and_live_partial_row_can_be_enriched(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        lock_conn!(db.conn).execute(
            "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million
             ) VALUES ('oc-p13-model', 'OC P13', '3.0', '15.0')",
            [],
        )?;
        let temp = tempfile::tempdir().expect("tempdir");
        let oc_path = temp.path().join("opencode.db");
        let base_ms = 1_700_000_000_000i64;

        // 1) 首次扫描：time.completed = null，input=100, output=0 -> 必须延后，不得入库冻结
        {
            let oc_conn = rusqlite::Connection::open(&oc_path).expect("create opencode db");
            oc_conn
                .execute_batch(
                    "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_updated INTEGER);
                     CREATE TABLE session_message (
                         id TEXT PRIMARY KEY,
                         session_id TEXT,
                         type TEXT,
                         time_created INTEGER,
                         time_updated INTEGER,
                         data TEXT
                     );",
                )
                .unwrap();
            let partial = serde_json::json!({
                "tokens": { "input": 100, "output": 0 },
                "model": { "id": "oc-p13-model" },
                "time": { "created": base_ms, "completed": null }
            })
            .to_string();
            oc_conn
                .execute("INSERT INTO session_v2 VALUES ('oc-p13-s', ?1)", [base_ms])
                .unwrap();
            oc_conn
                .execute(
                    "INSERT INTO session_message VALUES ('oc-p13-m', 'oc-p13-s', 'assistant', ?1, ?1, ?2)",
                    rusqlite::params![base_ms, partial],
                )
                .unwrap();
        }

        let r1 = sync_opencode_usage_from(&db, &oc_path)?;
        assert_eq!(r1.imported, 0, "time.completed: null 不得提前提交冻结");
        assert_eq!(r1.deferred_files, 1);

        // 2) 消息完成：time.completed = 1700000100，input=100, output=200，会话时间戳推进
        {
            let oc_conn = rusqlite::Connection::open(&oc_path).expect("reopen opencode db");
            let completed = serde_json::json!({
                "tokens": { "input": 100, "output": 200 },
                "model": { "id": "oc-p13-model" },
                "time": { "created": base_ms, "completed": 1_700_000_100i64 }
            })
            .to_string();
            oc_conn
                .execute(
                    "UPDATE session_v2 SET time_updated = ?1 WHERE id = 'oc-p13-s'",
                    [base_ms + 10_000],
                )
                .unwrap();
            oc_conn
                .execute(
                    "UPDATE session_message SET time_updated = ?1, data = ?2 WHERE id = 'oc-p13-m'",
                    rusqlite::params![base_ms + 10_000, completed],
                )
                .unwrap();
        }
        // 确保测试内 mtime 变化（部分文件系统秒级精度）
        lock_conn!(db.conn).execute(
            "DELETE FROM session_log_sync WHERE file_path = ?1",
            [oc_path.to_string_lossy().to_string()],
        )?;

        let r2 = sync_opencode_usage_from(&db, &oc_path)?;
        assert_eq!(r2.imported, 1);
        assert_eq!(r2.deferred_files, 0);

        let (count, inp, out, total_cost, complete): (i64, i64, i64, f64, bool) =
            lock_conn!(db.conn).query_row(
                "SELECT COUNT(*), SUM(input_tokens), SUM(output_tokens),
                        SUM(CAST(total_cost_usd AS REAL)), MIN(cost_complete)
                 FROM proxy_request_logs WHERE request_id = 'opencode_session:oc-p13-s:oc-p13-m'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
        assert_eq!((count, inp, out), (1, 100, 200));
        // 100 * 3 / 1M + 200 * 15 / 1M = 0.0003 + 0.003 = 0.0033
        assert!((total_cost - 0.0033).abs() < 1e-9);
        assert!(complete);

        // 3) 兼容旧版已经错误提交并落账本的存活半截行：新扫描仍可就地补全，归档后则绝不重插
        let partial_msg = OpenCodeMessageData {
            input_reported: true,
            output_reported: true,
            cache_read_reported: false,
            cache_creation_reported: false,
            input_tokens: 100,
            output_tokens: 0,
            reasoning_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost: 0.0,
            model_id: "oc-p13-model".to_string(),
            timestamp_ms: base_ms,
            completed_ms: base_ms + 1000,
        };
        assert!(insert_opencode_message(
            &db,
            "opencode_session:oc-live-repair:m1",
            &partial_msg,
            "oc-live-repair"
        )?);
        let final_msg = OpenCodeMessageData {
            output_tokens: 200,
            ..partial_msg
        };
        assert!(insert_opencode_message(
            &db,
            "opencode_session:oc-live-repair:m1",
            &final_msg,
            "oc-live-repair"
        )?);
        let repaired_out: i64 = lock_conn!(db.conn).query_row(
            "SELECT output_tokens FROM proxy_request_logs
             WHERE request_id = 'opencode_session:oc-live-repair:m1'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(repaired_out, 200);
        Ok(())
    }

    #[test]
    fn upgrade_with_prior_rollup_and_cursor_skips_pruned_opencode_and_imports_new(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempfile::tempdir().expect("tempdir");
        let oc_path = temp.path().join("opencode.db");
        let old_ts = (chrono::Utc::now() - chrono::Duration::days(40)).timestamp();
        let old_ms = old_ts * 1000;
        let new_ms = (chrono::Utc::now().timestamp() - 60) * 1000;

        {
            let oc_conn = rusqlite::Connection::open(&oc_path).expect("create opencode db");
            oc_conn
                .execute_batch(
                    "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_updated INTEGER);
                     CREATE TABLE session_message (
                         id TEXT PRIMARY KEY,
                         session_id TEXT,
                         type TEXT,
                         time_created INTEGER,
                         time_updated INTEGER,
                         data TEXT
                     );",
                )
                .unwrap();
            let old_msg = serde_json::json!({
                "tokens": { "input": 1000, "output": 200 },
                "model": { "id": "claude-sonnet-4-5" },
                "time": { "created": old_ms, "completed": old_ms + 1000 }
            })
            .to_string();
            let late_completed_msg = serde_json::json!({
                "tokens": { "input": 300, "output": 40 },
                "model": { "id": "claude-sonnet-4-5" },
                "time": { "created": old_ms, "completed": old_ms + 5000 }
            })
            .to_string();
            let new_msg = serde_json::json!({
                "tokens": { "input": 500, "output": 100 },
                "model": { "id": "claude-sonnet-4-5" },
                "time": { "created": new_ms, "completed": new_ms + 1000 }
            })
            .to_string();
            oc_conn
                .execute(
                    "INSERT INTO session_v2 VALUES ('oc-upg-s', ?1)",
                    [new_ms + 1000],
                )
                .unwrap();
            oc_conn
                .execute(
                    "INSERT INTO session_message VALUES
                        ('oc-upg-old', 'oc-upg-s', 'assistant', ?1, ?2, ?3),
                        ('oc-upg-late', 'oc-upg-s', 'assistant', ?4, ?5, ?6),
                        ('oc-upg-new', 'oc-upg-s', 'assistant', ?7, ?8, ?9)",
                    rusqlite::params![
                        old_ms,
                        old_ms + 1000,
                        old_msg,
                        old_ms,
                        old_ms + 5000,
                        late_completed_msg,
                        new_ms,
                        new_ms + 1000,
                        new_msg
                    ],
                )
                .unwrap();
        }

        // 构造升级前状态：只有历史日归档 + 旧版会话游标，无明细、无 session_usage_dedup
        {
            let conn = lock_conn!(db.conn);
            let old_date: String =
                conn.query_row("SELECT date(?1, 'unixepoch', 'localtime')", [old_ts], |r| {
                    r.get(0)
                })?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_model, pricing_model,
                    request_count, metered_request_count, success_count,
                    input_tokens, output_tokens, input_reported, output_reported,
                    priced_count, denominator_reported, fresh_input_reported,
                    total_reported, input_token_semantics, total_cost_usd
                 ) VALUES (?1, 'opencode', '_opencode_session', 'claude-sonnet-4-5', 'claude-sonnet-4-5', 'claude-sonnet-4-5',
                           1, 1, 1, 1000, 200, 1, 1, 1, 1, 1, 1, 2, '0.006')",
                [&old_date],
            )?;
            let sync_key = format!("{}:oc-upg-s", oc_path.to_string_lossy());
            conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, ?2, 0, ?3)",
                rusqlite::params![sync_key, old_ms + 1000, old_ts + 3600],
            )?;
        }

        let r = sync_opencode_usage_from(&db, &oc_path)?;
        assert_eq!(
            r.imported, 2,
            "晚于旧水位完成的历史消息与新追加消息都应被导入"
        );
        assert_eq!(r.skipped, 1, "旧归档消息不得双算");
        assert_eq!(r.suspected_duplicates, 1);
        assert!(!r.errors.is_empty());

        // Pass 5 P1 #1：不触碰 opencode.db 直接执行第二次无变更快速路径扫描，
        // 仍须持续暴露未核验历史，来源状态不得标为 complete！
        let r_unchanged = sync_opencode_usage_from(&db, &oc_path)?;
        assert!(
            !r_unchanged.errors.is_empty() && r_unchanged.suspected_duplicates > 0,
            "OpenCode 未变更快速路径必须继续暴露未核验升级前历史"
        );
        crate::services::session_usage::record_source_sync(&db, "opencode", &Ok(r_unchanged))?;
        let oc_status: String = lock_conn!(db.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'opencode'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            oc_status, "scan_failed",
            "OpenCode 存在未核验升级前历史时，二次无变更扫描后来源状态不得翻转为 complete"
        );

        let old_ledger_count: i64 = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*) FROM session_usage_dedup
             WHERE request_id = 'opencode_session:oc-upg-s:oc-upg-old'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            old_ledger_count, 0,
            "通过升级前冻结边界跳过的旧消息不得写入永久正向账本键"
        );

        // 混合遗留 + 账本剪枝（Finding #2）：先剪枝 40 天前的 oc-upg-late 进 session_usage_dedup，
        // 再推进会话更新时间重扫并执行第二次 prune -> 冻结的毫秒水位仍持续保护 oc-upg-old，绝不双算！
        assert_eq!(db.rollup_and_prune(30)?, 1);
        {
            let oc_conn = rusqlite::Connection::open(&oc_path).expect("reopen opencode db");
            oc_conn
                .execute(
                    "UPDATE session_v2 SET time_updated = ?1 WHERE id = 'oc-upg-s'",
                    [new_ms + 20_000],
                )
                .unwrap();
        }
        lock_conn!(db.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [oc_path.to_string_lossy().to_string()],
        )?;
        let r2 = sync_opencode_usage_from(&db, &oc_path)?;
        assert_eq!(r2.imported, 0, "新消息剪枝后重扫仍不得重放旧归档消息");
        assert!(
            !r2.errors.is_empty() && r2.suspected_duplicates > 0,
            "会话变更重扫后仍须持续保留未核验升级前历史告警"
        );
        assert_eq!(db.rollup_and_prune(30)?, 0);

        let s = db.get_usage_summary(None, None, Some("opencode"), None, None)?;
        assert_eq!(
            (
                s.total_requests,
                s.total_input_tokens,
                s.total_output_tokens
            ),
            (3, 1800, 340)
        );

        // Pass 7 Finding #12：从未核验会话所在 opencode.db 中删除该会话并插入一个全新的已完成会话，
        // 触发变更扫描路径 -> 新会话正常导入，但已移除的未核验会话仍须持续暴露告警，来源状态不得洗白为 complete！
        {
            let oc_conn = rusqlite::Connection::open(&oc_path).expect("reopen opencode db");
            oc_conn
                .execute(
                    "DELETE FROM session_message WHERE session_id = 'oc-upg-s'",
                    [],
                )
                .unwrap();
            oc_conn
                .execute("DELETE FROM session_v2 WHERE id = 'oc-upg-s'", [])
                .unwrap();
            let other_msg = serde_json::json!({
                "tokens": { "input": 120, "output": 30 },
                "model": { "id": "claude-sonnet-4-5" },
                "time": { "created": new_ms + 30_000, "completed": new_ms + 31_000 }
            })
            .to_string();
            oc_conn
                .execute(
                    "INSERT INTO session_v2 VALUES ('oc-other-s', ?1)",
                    [new_ms + 31_000],
                )
                .unwrap();
            oc_conn
                .execute(
                    "INSERT INTO session_message VALUES ('oc-other-m', 'oc-other-s', 'assistant', ?1, ?2, ?3)",
                    rusqlite::params![new_ms + 30_000, new_ms + 31_000, other_msg],
                )
                .unwrap();
        }
        lock_conn!(db.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [oc_path.to_string_lossy().to_string()],
        )?;
        let r_deleted_sess = sync_opencode_usage_from(&db, &oc_path)?;
        assert_eq!(r_deleted_sess.imported, 1, "新会话消息应正常导入");
        assert!(
            !r_deleted_sess.errors.is_empty() && r_deleted_sess.suspected_duplicates > 0,
            "已从源库移除的未核验会话在变更扫描中仍须持续暴露告警"
        );
        crate::services::session_usage::record_source_sync(&db, "opencode", &Ok(r_deleted_sess))?;
        let oc_status_after_delete: String = lock_conn!(db.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'opencode'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            oc_status_after_delete, "scan_failed",
            "移除未核验会话并触发变更扫描后，来源状态不得翻转为 complete"
        );
        Ok(())
    }

    #[test]
    fn opencode_deferred_incomplete_message_still_persists_unresolved_legacy_watermark(
    ) -> Result<(), AppError> {
        // Pass 7 Finding #3：升级前会话包含未核验旧消息 + 进行中消息（time.completed = null）：
        // 首次扫描虽然暂缓推进 time_updated，但必须立即持久化负水位；
        // 随后删除旧消息并完成进行中消息再次扫描时，新完成消息被导入且未核验告警依然保留。
        let db = Database::memory()?;
        let tmp = tempfile::tempdir().expect("tempdir");
        let oc_path = tmp.path().join("opencode-deferred-legacy.db");

        let now_secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let old_ts = now_secs - 40 * 86_400;
        let old_ms = old_ts * 1000;
        let new_ms = (now_secs - 60) * 1000;

        {
            let oc_conn = rusqlite::Connection::open(&oc_path).expect("open opencode db");
            oc_conn
                .execute_batch(
                    "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, time_updated INTEGER);
                     CREATE TABLE session_message (
                         id TEXT PRIMARY KEY,
                         session_id TEXT,
                         type TEXT,
                         time_created INTEGER,
                         time_updated INTEGER,
                         data TEXT
                     );",
                )
                .unwrap();
            let old_msg = serde_json::json!({
                "tokens": { "input": 1000, "output": 200 },
                "model": { "id": "claude-sonnet-4-5" },
                "time": { "created": old_ms, "completed": old_ms + 1000 }
            })
            .to_string();
            let pending_msg = serde_json::json!({
                "tokens": { "input": 400, "output": 0 },
                "model": { "id": "claude-sonnet-4-5" },
                "time": { "created": new_ms, "completed": serde_json::Value::Null }
            })
            .to_string();
            oc_conn
                .execute(
                    "INSERT INTO session_v2 VALUES ('oc-def-s', ?1)",
                    [new_ms + 1000],
                )
                .unwrap();
            oc_conn
                .execute(
                    "INSERT INTO session_message VALUES
                        ('oc-def-old', 'oc-def-s', 'assistant', ?1, ?2, ?3),
                        ('oc-def-pending', 'oc-def-s', 'assistant', ?4, ?5, ?6)",
                    rusqlite::params![
                        old_ms,
                        old_ms + 1000,
                        old_msg,
                        new_ms,
                        new_ms + 1000,
                        pending_msg
                    ],
                )
                .unwrap();
        }

        {
            let conn = lock_conn!(db.conn);
            let old_date: String =
                conn.query_row("SELECT date(?1, 'unixepoch', 'localtime')", [old_ts], |r| {
                    r.get(0)
                })?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_model, pricing_model,
                    request_count, metered_request_count, success_count,
                    input_tokens, output_tokens, input_reported, output_reported,
                    priced_count, denominator_reported, fresh_input_reported,
                    total_reported, input_token_semantics, total_cost_usd
                 ) VALUES (?1, 'opencode', '_opencode_session', 'claude-sonnet-4-5', 'claude-sonnet-4-5', 'claude-sonnet-4-5',
                           1, 1, 1, 1000, 200, 1, 1, 1, 1, 1, 1, 2, '0.006')",
                [&old_date],
            )?;
            let sync_key = format!("{}:oc-def-s", oc_path.to_string_lossy());
            conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, ?2, 0, ?3)",
                rusqlite::params![sync_key, old_ms + 1000, old_ts + 3600],
            )?;
        }

        let r1 = sync_opencode_usage_from(&db, &oc_path)?;
        assert_eq!(r1.deferred_files, 1, "存在未完成消息时应暂缓推进游标");
        assert_eq!(r1.suspected_duplicates, 1);
        assert!(!r1.errors.is_empty());

        // 随后删除已归档旧消息，并将进行中消息标记完成
        {
            let oc_conn = rusqlite::Connection::open(&oc_path).expect("reopen opencode db");
            oc_conn
                .execute("DELETE FROM session_message WHERE id = 'oc-def-old'", [])
                .unwrap();
            let completed_msg = serde_json::json!({
                "tokens": { "input": 400, "output": 80 },
                "model": { "id": "claude-sonnet-4-5" },
                "time": { "created": new_ms, "completed": new_ms + 2000 }
            })
            .to_string();
            oc_conn
                .execute(
                    "UPDATE session_message SET time_updated = ?1, data = ?2 WHERE id = 'oc-def-pending'",
                    rusqlite::params![new_ms + 2000, completed_msg],
                )
                .unwrap();
            oc_conn
                .execute(
                    "UPDATE session_v2 SET time_updated = ?1 WHERE id = 'oc-def-s'",
                    [new_ms + 2000],
                )
                .unwrap();
        }

        let r2 = sync_opencode_usage_from(&db, &oc_path)?;
        assert_eq!(r2.imported, 1, "完成的消息应正常导入");
        assert_eq!(r2.deferred_files, 0);
        assert!(
            !r2.errors.is_empty() && r2.suspected_duplicates > 0,
            "暂缓期间已持久化的未核验负水位在旧消息删除后仍须持续暴露"
        );
        crate::services::session_usage::record_source_sync(&db, "opencode", &Ok(r2))?;
        let status: String = lock_conn!(db.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'opencode'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(status, "scan_failed");
        Ok(())
    }

    #[test]
    fn opencode_evidence_only_enrichment_preserves_authoritative_unpriced_cost(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let msg_initial = serde_json::json!({
            "role": "assistant",
            "modelID": "custom-unpriced-opencode-model-x",
            "cost": 0.25,
            "tokens": { "input": 100, "output": 10 },
            "time": { "created": 1_750_000_000_000i64, "completed": 1_750_000_002_000i64 }
        });
        let parsed1 = parse_message_data(&msg_initial).expect("valid initial message");
        assert!(insert_opencode_message(
            &db,
            "opencode_session:oc-p10-cost:m1",
            &parsed1,
            "oc-p10-cost",
        )?);

        // 同一消息重扫：模型与数值计数 100/10 完全未变，新增显式 `cache.read: 0` 标记但省略 `cost`
        let msg_enriched = serde_json::json!({
            "role": "assistant",
            "modelID": "custom-unpriced-opencode-model-x",
            "tokens": { "input": 100, "output": 10, "cache": { "read": 0 } },
            "time": { "created": 1_750_000_000_000i64, "completed": 1_750_000_002_000i64 }
        });
        let parsed2 = parse_message_data(&msg_enriched).expect("valid enriched message");
        let _ = insert_opencode_message(
            &db,
            "opencode_session:oc-p10-cost:m1",
            &parsed2,
            "oc-p10-cost",
        )?;

        let (stored_cost, complete, cr_rep): (String, bool, bool) = lock_conn!(db.conn).query_row(
            "SELECT total_cost_usd, cost_complete, cache_read_reported
             FROM proxy_request_logs WHERE request_id = 'opencode_session:oc-p10-cost:m1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert!(cr_rep, "cache_read_reported 应补全为 true");
        assert_eq!(
            stored_cost, "0.25",
            "P2 #10: 不得因补充零值存在性标记冲掉既有权威价格 0.25"
        );
        assert!(
            complete,
            "P2 #10: 不得把既有 complete 价格降级为 incomplete"
        );
        Ok(())
    }

    #[test]
    fn opencode_evidence_only_enrichment_preserves_authoritative_cost_when_priced_and_upgrades_incomplete(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        lock_conn!(db.conn).execute(
            "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES ('oc-p11-priced-model', 'OC P11 Priced', '3', '15', '0.3', '3.75')",
            [],
        )?;

        // 1) 初始具有权威上游自报价格 0.25（缺缓存标记，但上游已报 complete=true）；
        //    随后重扫省略 cost 并补全显式零值 cache.read/write（本地 3/15 价目表估值为 0.00045）-> 必须保留 0.25！
        let msg_upstream = serde_json::json!({
            "role": "assistant",
            "modelID": "oc-p11-priced-model",
            "cost": 0.25,
            "tokens": { "input": 100, "output": 10 },
            "time": { "created": 1_750_000_000_000i64, "completed": 1_750_000_002_000i64 }
        });
        let p_up_1 = parse_message_data(&msg_upstream).expect("valid upstream message");
        assert!(insert_opencode_message(
            &db,
            "opencode_session:oc-p11-cost:m-auth",
            &p_up_1,
            "oc-p11-cost",
        )?);

        let msg_enriched = serde_json::json!({
            "role": "assistant",
            "modelID": "oc-p11-priced-model",
            "tokens": { "input": 100, "output": 10, "cache": { "read": 0, "write": 0 } },
            "time": { "created": 1_750_000_000_000i64, "completed": 1_750_000_002_000i64 }
        });
        let p_up_2 = parse_message_data(&msg_enriched).expect("valid enriched message");
        let _ = insert_opencode_message(
            &db,
            "opencode_session:oc-p11-cost:m-auth",
            &p_up_2,
            "oc-p11-cost",
        )?;

        let (auth_cost, auth_complete, cr_rep, cw_rep): (String, bool, bool, bool) =
            lock_conn!(db.conn).query_row(
                "SELECT total_cost_usd, cost_complete, cache_read_reported, cache_creation_reported
                 FROM proxy_request_logs WHERE request_id = 'opencode_session:oc-p11-cost:m-auth'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        assert!(cr_rep && cw_rep, "缓存上报标记应正常补全");
        assert_eq!(
            auth_cost.parse::<Decimal>().unwrap(),
            Decimal::new(25, 2),
            "Pass-11 P2 #7: 本地价目表存在时亦不得用 0.00045 覆盖既有权威上游价格 0.25"
        );
        assert!(auth_complete);

        // 2) 对照：既有未完成计价行（cost_complete = 0）在重扫补全显式零值缓存证据后必须正常升级为 complete！
        lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source,
                input_token_semantics, input_reported, output_reported, cache_read_reported, cache_creation_reported, cost_complete
            ) VALUES (
                'opencode_session:oc-p11-cost:m-inc', '_opencode_session', 'opencode',
                'oc-p11-priced-model', 'oc-p11-priced-model',
                100, 10, 0, 0,
                '0.0003', '0.00015', '0', '0', '0.00045',
                0, 200, 0, '1.0', 1750000010, 'opencode_session',
                'fresh', 1, 1, 0, 0, 0
            )",
            [],
        )?;
        let before_complete: bool = lock_conn!(db.conn).query_row(
            "SELECT cost_complete FROM proxy_request_logs
             WHERE request_id = 'opencode_session:oc-p11-cost:m-inc'",
            [],
            |r| r.get(0),
        )?;
        assert!(!before_complete);

        let _ = insert_opencode_message(
            &db,
            "opencode_session:oc-p11-cost:m-inc",
            &p_up_2,
            "oc-p11-cost",
        )?;
        let (inc_cost, inc_complete): (String, bool) = lock_conn!(db.conn).query_row(
            "SELECT total_cost_usd, cost_complete FROM proxy_request_logs
             WHERE request_id = 'opencode_session:oc-p11-cost:m-inc'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert!(
            inc_complete,
            "原本未完成计价的行在补全缓存证据后应升级为 complete"
        );
        assert_eq!(inc_cost.parse::<Decimal>().unwrap(), Decimal::new(45, 5));

        // 3) Pass-14 P2 #14：v28 历史 `cost_complete IS NULL` 且零分量明细的上游权威总额 0.25，
        //    在有本地价目表和无本地价目表两种情形下补全显式零值缓存后均须保留 0.25 与完整计价覆盖！
        for (req_id, model_name) in [
            (
                "opencode_session:oc-p11-cost:m-v28-tariff",
                "oc-p11-priced-model",
            ),
            (
                "opencode_session:oc-p11-cost:m-v28-notariff",
                "oc-p14-unpriced-model",
            ),
        ] {
            lock_conn!(db.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source,
                    input_token_semantics, input_reported, output_reported, cache_read_reported, cache_creation_reported, cost_complete
                ) VALUES (
                    ?1, '_opencode_session', 'opencode', ?2, ?2,
                    100, 10, 0, 0,
                    '0', '0', '0', '0', '0.25',
                    0, 200, 0, '1.0', 1750000020, 'opencode_session',
                    'fresh', 1, 1, 0, 0, NULL
                )",
                rusqlite::params![req_id, model_name],
            )?;
            let mut msg_v28 = parse_message_data(&serde_json::json!({
                "role": "assistant",
                "modelID": model_name,
                "tokens": { "input": 100, "output": 10, "cache": { "read": 0, "write": 0 } },
                "time": { "created": 1_750_000_020_000i64, "completed": 1_750_000_022_000i64 }
            }))
            .unwrap();
            msg_v28.cost = 0.0;
            let _ = insert_opencode_message(&db, req_id, &msg_v28, "oc-p11-cost")?;
            let (v28_cost, v28_complete): (String, bool) = lock_conn!(db.conn).query_row(
                "SELECT total_cost_usd, cost_complete FROM proxy_request_logs WHERE request_id = ?1",
                [req_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!(v28_cost.parse::<Decimal>().unwrap(), Decimal::new(25, 2));
            assert!(
                v28_complete,
                "Pass-14 P2 #14: v28 NULL 上游权威总额 {req_id} 不得被本地价目表覆盖或剥夺完整度"
            );
        }

        // 4) Pass-16 P2 #7：较小回退快照（100/5 + cache 显式 0 + cost=0.10）绝不得覆盖较大保留测量（100/10）的 0.25 权威总价；
        //    且即使既有行仅持有本地估价（或旧错价）且所有 cache 标记已置 1，重放原始完整快照（100/10 + cost=0.25）亦必须恢复为 0.25！
        let p16_id = "opencode_session:oc-p11-cost:m-p16-regress";
        let msg_full = parse_message_data(&serde_json::json!({
            "role": "assistant",
            "modelID": "oc-p11-model",
            "cost": 0.25,
            "tokens": { "input": 100, "output": 10 },
            "time": { "created": 1_750_000_030_000i64, "completed": 1_750_000_032_000i64 }
        }))
        .unwrap();
        let msg_regressed_cheaper = parse_message_data(&serde_json::json!({
            "role": "assistant",
            "modelID": "oc-p11-model",
            "cost": 0.10,
            "tokens": { "input": 100, "output": 5, "cache": { "read": 0, "write": 0 } },
            "time": { "created": 1_750_000_030_000i64, "completed": 1_750_000_032_000i64 }
        }))
        .unwrap();
        assert!(insert_opencode_message(
            &db,
            p16_id,
            &msg_full,
            "oc-p11-cost"
        )?);
        let _ = insert_opencode_message(&db, p16_id, &msg_regressed_cheaper, "oc-p11-cost")?;
        let (after_regress_out, after_regress_cost, after_regress_complete): (i64, String, bool) =
            lock_conn!(db.conn).query_row(
                "SELECT output_tokens, total_cost_usd, cost_complete FROM proxy_request_logs WHERE request_id = ?1",
                [p16_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
        assert_eq!(after_regress_out, 10);
        assert_eq!(
            after_regress_cost.parse::<Decimal>().unwrap(),
            Decimal::new(25, 2),
            "Pass-16 P2 #7: 100/5 回退快照的 0.10 不得覆盖 100/10 保留测量的 0.25 权威总价"
        );
        assert!(after_regress_complete);

        // 模拟历史已污染或本地估算状态（100/10 + cr_rep=1, cw_rep=1 + total=0.10, cost_complete=1），重放原始无 cache 字段 100/10 + 0.25 必须恢复 0.25
        lock_conn!(db.conn).execute(
            "UPDATE proxy_request_logs SET total_cost_usd = '0.10', cost_complete = 1 WHERE request_id = ?1",
            [p16_id],
        )?;
        assert!(insert_opencode_message(
            &db,
            p16_id,
            &msg_full,
            "oc-p11-cost"
        )?);
        let recovered_cost: String = lock_conn!(db.conn).query_row(
            "SELECT total_cost_usd FROM proxy_request_logs WHERE request_id = ?1",
            [p16_id],
            |r| r.get(0),
        )?;
        assert_eq!(
            recovered_cost.parse::<Decimal>().unwrap(),
            Decimal::new(25, 2),
            "Pass-16 P2 #7: 重放覆盖保留测量的完整快照必须将总价修复回 0.25"
        );

        Ok(())
    }
}
