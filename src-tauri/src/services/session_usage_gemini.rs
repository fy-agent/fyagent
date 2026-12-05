//! Gemini CLI 会话日志使用追踪
//!
//! 从 ~/.gemini/tmp/<project_hash>/chats/session-*.json(l) 中提取精确 token 使用数据。
//!
//! ## 数据流
//! ```text
//! ~/.gemini/tmp/*/chats/session-*.json(l) → 全量解析 → 费用计算 → proxy_request_logs 表
//! ```
//!
//! ## 与 Claude/Codex 解析器的差异
//! - 旧版 JSON 是单个对象；新版 JSONL 按记录回放还原成同样的 messages 数组
//!   （见 [`crate::session_manager::providers::gemini::parse_session_document`]）
//! - 无需 delta 计算：tokens 字段是 per-message 独立值
//! - 无需状态恢复：不依赖前一条消息的累计值
//! - 天然去重：每条消息有唯一 id 字段

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::gemini_config::get_gemini_dir;
use crate::proxy::usage::calculator::{CostCalculator, ModelPricing};
use crate::proxy::usage::parser::TokenUsage;
use crate::services::session_usage::{
    metadata_modified_nanos, update_sync_state, SessionSyncResult,
};
use crate::services::usage_stats::{find_model_pricing, has_matching_proxy_usage_log, DedupKey};
use crate::session_manager::providers::gemini::{is_session_file, parse_session_document};
use rusqlite::OptionalExtension;
use rust_decimal::Decimal;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 从 Gemini message 中提取的 token 数据
#[derive(Debug)]
struct GeminiTokens {
    input_reported: bool,
    output_reported: bool,
    cache_read_reported: bool,
    input: u32,
    output: u32,
    cached: u32,
    thoughts: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MessageWrite {
    InsertOnly,
    Upsert,
    UpdateOnly,
}

/// 同步 Gemini 使用数据（从 JSON 会话日志）
pub fn sync_gemini_usage(db: &Database) -> Result<SessionSyncResult, AppError> {
    sync_gemini_usage_from(db, &get_gemini_dir())
}

fn sync_gemini_usage_from(db: &Database, gemini_dir: &Path) -> Result<SessionSyncResult, AppError> {
    let mut result = SessionSyncResult::default();
    let files = collect_gemini_session_files(gemini_dir, &mut result.errors);
    result.files_scanned = files.len() as u32;

    if files.is_empty() {
        return Ok(result);
    }

    let cursors = crate::services::session_usage::load_sync_cursors(db)?;

    let legacy_zeros = legacy_zero_requests_by_file_suffix(db)?;
    for file_path in &files {
        let last_modified = cursors
            .get(file_path.to_string_lossy().as_ref())
            .map_or(0, |c| c.last_modified);
        let repair_ids = file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|stem| stem.rsplit('-').next())
            .and_then(|suffix| legacy_zeros.get(suffix));
        match sync_single_gemini_file(db, file_path, last_modified, repair_ids) {
            Ok((imported, skipped)) => {
                result.imported += imported;
                result.skipped += skipped;
            }
            Err(e) => {
                let msg = format!("Gemini 会话文件解析失败 {}: {e}", file_path.display());
                log::warn!("[GEMINI-SYNC] 会话文件解析失败；详细信息仅返回当前同步结果");
                result.errors.push(msg);
            }
        }
    }

    if result.imported > 0 {
        log::info!(
            "[GEMINI-SYNC] 同步完成: 导入 {} 条, 跳过 {} 条, 扫描 {} 个文件",
            result.imported,
            result.skipped,
            result.files_scanned
        );
    }

    Ok(result)
}

/// Gemini's canonical filenames end in the first eight characters of the session ID.
/// Limit recovery of already-cursored files to surviving legacy detail IDs. Other messages
/// may already have been archived and must never be reinserted during this repair.
fn legacy_zero_requests_by_file_suffix(
    db: &Database,
) -> Result<HashMap<String, HashSet<String>>, AppError> {
    let conn = lock_conn!(db.conn);
    let mut stmt = conn.prepare_cached(
        "SELECT substr(session_id,1,8), request_id FROM proxy_request_logs
         WHERE app_type='gemini' AND data_source='gemini_session' AND session_id IS NOT NULL
           AND cost_complete IS NULL AND input_reported AND output_reported
           AND input_tokens=0 AND output_tokens=0 AND cache_read_tokens=0",
    )?;
    let mut result = HashMap::<String, HashSet<String>>::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        result.entry(row.get(0)?).or_default().insert(row.get(1)?);
    }
    Ok(result)
}

/// 收集所有 Gemini 会话 JSON 文件
fn collect_gemini_session_files(gemini_dir: &Path, errors: &mut Vec<String>) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let tmp_dir = gemini_dir.join("tmp");
    for project in read_optional_directory(&tmp_dir, errors) {
        match fs::metadata(&project) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => continue,
            Err(e) => {
                errors.push(format!(
                    "无法读取 Gemini 项目信息 {}: {e}",
                    project.display()
                ));
                continue;
            }
        }

        for path in read_optional_directory(&project.join("chats"), errors) {
            let is_session = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("session-"))
                && is_session_file(&path);
            if is_session {
                files.push(path);
            }
        }
    }
    files
}

fn read_optional_directory(path: &Path, errors: &mut Vec<String>) -> Vec<PathBuf> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) => {
            // A project need not have chats yet. A dangling link or an unreadable
            // directory, however, leaves coverage unknown even if another project imports.
            if e.kind() != std::io::ErrorKind::NotFound || fs::symlink_metadata(path).is_ok() {
                errors.push(format!("无法读取 Gemini 目录 {}: {e}", path.display()));
            }
            return Vec::new();
        }
    };
    entries
        .filter_map(|entry| match entry {
            Ok(entry) => Some(entry.path()),
            Err(e) => {
                errors.push(format!("无法枚举 Gemini 目录 {}: {e}", path.display()));
                None
            }
        })
        .collect()
}

/// 同步单个 Gemini 会话 JSON 文件，返回 (imported, skipped)。
///
/// `last_modified` 来自调用方批量预取的游标（见 [`crate::services::session_usage::load_sync_cursors`]）。
fn sync_single_gemini_file(
    db: &Database,
    file_path: &Path,
    last_modified: i64,
    repair_ids: Option<&HashSet<String>>,
) -> Result<(u32, u32), AppError> {
    let file_path_str = file_path.to_string_lossy().to_string();

    // 获取文件元数据
    let metadata = fs::metadata(file_path)
        .map_err(|e| AppError::Config(format!("无法读取文件元数据: {e}")))?;
    let file_modified = metadata_modified_nanos(&metadata);

    // 文件未变化则跳过
    let unchanged = file_modified <= last_modified;
    if unchanged && repair_ids.is_none() {
        return Ok((0, 0));
    }

    // 读取并解析整个 JSON 文件
    let content = fs::read_to_string(file_path)
        .map_err(|e| AppError::Config(format!("无法读取文件: {e}")))?;
    let value = parse_session_document(&content)
        .ok_or_else(|| AppError::Config("JSON 解析失败".to_string()))?;

    // 提取顶层 sessionId
    let session_id = value
        .get("sessionId")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    // 遍历 messages 数组
    let messages = match value.get("messages").and_then(|v| v.as_array()) {
        Some(msgs) => msgs,
        None => return Ok((0, 0)),
    };

    let mut imported: u32 = 0;
    let mut skipped: u32 = 0;
    let mut gemini_msg_count: i64 = 0;

    for msg in messages {
        // 只处理 type == "gemini" 的消息
        if msg.get("type").and_then(|t| t.as_str()) != Some("gemini") {
            continue;
        }

        // 提取 tokens 对象
        let tokens_obj = match msg.get("tokens") {
            Some(t) if t.is_object() => t,
            _ => continue,
        };

        let message_id = msg
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|id| !id.is_empty());
        let tokens = parse_gemini_tokens(tokens_obj);
        let all_zero =
            tokens.input == 0 && tokens.output == 0 && tokens.thoughts == 0 && tokens.cached == 0;
        let partial_zero = all_zero && !(tokens.input_reported && tokens.output_reported);
        if all_zero
            && (message_id.is_none()
                || !(tokens.input_reported || tokens.output_reported || tokens.cache_read_reported))
        {
            continue;
        }

        gemini_msg_count += 1;

        // 提取消息 ID 和模型
        let model = msg
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let timestamp = msg.get("timestamp").and_then(|v| v.as_str());

        // 生成唯一 request_id
        let session_id_str = session_id.as_deref().unwrap_or("unknown");
        let request_id = format!(
            "gemini_session:{session_id_str}:{}",
            message_id.unwrap_or("unknown")
        );

        if unchanged && !repair_ids.is_some_and(|ids| ids.contains(&request_id)) {
            continue;
        }
        let write = if unchanged || partial_zero {
            MessageWrite::UpdateOnly
        } else if session_id.is_some() && message_id.is_some() {
            MessageWrite::Upsert
        } else {
            MessageWrite::InsertOnly
        };
        match insert_gemini_session_entry(
            db,
            &request_id,
            &tokens,
            model,
            session_id.as_deref(),
            timestamp,
            write,
        ) {
            Ok(true) => imported += 1,
            Ok(false) => skipped += 1,
            Err(error) => return Err(error),
        }
    }

    // 更新同步状态
    if !unchanged {
        update_sync_state(db, &file_path_str, file_modified, gemini_msg_count)?;
    }

    Ok((imported, skipped))
}

/// 从 tokens JSON 对象中提取 token 数据
fn parse_gemini_tokens(tokens: &serde_json::Value) -> GeminiTokens {
    GeminiTokens {
        input_reported: tokens
            .get("input")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        output_reported: tokens
            .get("output")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        cache_read_reported: tokens
            .get("cached")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        input: tokens.get("input").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        output: tokens.get("output").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        cached: tokens.get("cached").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        thoughts: tokens.get("thoughts").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
    }
}

/// 插入单条 Gemini 会话记录到 proxy_request_logs
fn insert_gemini_session_entry(
    db: &Database,
    request_id: &str,
    tokens: &GeminiTokens,
    model: &str,
    session_id: Option<&str>,
    timestamp: Option<&str>,
    write: MessageWrite,
) -> Result<bool, AppError> {
    let conn = lock_conn!(db.conn);

    let created_at = timestamp
        .and_then(|ts| {
            chrono::DateTime::parse_from_rfc3339(ts)
                .ok()
                .map(|dt| dt.timestamp())
        })
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        });

    // 合并 thoughts 到 output（思考 token 按输出计费）
    let mut usage = TokenUsage {
        input_tokens: tokens.input,
        output_tokens: tokens.output.saturating_add(tokens.thoughts),
        cache_read_tokens: tokens.cached,
        input_reported: tokens.input_reported,
        output_reported: tokens.output_reported,
        cache_read_reported: tokens.cache_read_reported,
        ..Default::default()
    };
    let existing = conn
        .prepare_cached(
            "SELECT input_tokens, output_tokens, cache_read_tokens, input_reported,
                output_reported, cache_read_reported, model, cost_complete FROM proxy_request_logs
         WHERE request_id = ?1 AND data_source = 'gemini_session'",
        )?
        .query_row([request_id], |row| {
            Ok((
                TokenUsage {
                    input_tokens: row.get(0)?,
                    output_tokens: row.get(1)?,
                    cache_read_tokens: row.get(2)?,
                    input_reported: row.get(3)?,
                    output_reported: row.get(4)?,
                    cache_read_reported: row.get(5)?,
                    model: row.get(6)?,
                    ..Default::default()
                },
                row.get::<_, Option<bool>>(7)?,
            ))
        })
        .optional()?;

    let mut model = model;
    if let Some((old, cost_complete)) = &existing {
        if write == MessageWrite::InsertOnly {
            return Ok(false);
        }
        // Keep the strongest measurement for each field across snapshots of one message.
        usage.input_tokens = usage.input_tokens.max(old.input_tokens);
        usage.output_tokens = usage.output_tokens.max(old.output_tokens);
        usage.cache_read_tokens = usage.cache_read_tokens.max(old.cache_read_tokens);
        usage.input_reported |= old.input_reported;
        usage.output_reported |= old.output_reported;
        usage.cache_read_reported |= old.cache_read_reported;
        if model == "unknown" {
            model = old.model.as_deref().unwrap_or(model);
        }
        // Most messages in a rewritten session were already finalized.
        if *cost_complete == Some(true)
            && old.model.as_deref() == Some(model)
            && usage.input_tokens == old.input_tokens
            && usage.output_tokens == old.output_tokens
            && usage.cache_read_tokens == old.cache_read_tokens
            && usage.input_reported == old.input_reported
            && usage.output_reported == old.output_reported
            && usage.cache_read_reported == old.cache_read_reported
        {
            return Ok(false);
        }
    } else {
        if write == MessageWrite::UpdateOnly {
            // A partial zero can enrich a known message. A repaired row may have been archived.
            return Ok(false);
        }
        let dedup_key = DedupKey {
            app_type: "gemini",
            model,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_creation_tokens: 0,
            created_at,
        };
        if has_matching_proxy_usage_log(&conn, &dedup_key)? {
            return Ok(false);
        }
    }

    // 计算费用
    let pricing = find_gemini_pricing(&conn, model);
    let priced = pricing.is_some();
    let multiplier = Decimal::from(1);
    let (input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost) = match pricing
    {
        Some(p) => {
            let cost = CostCalculator::calculate_for_app("gemini", &usage, &p, multiplier);
            (
                cost.input_cost.to_string(),
                cost.output_cost.to_string(),
                cost.cache_read_cost.to_string(),
                cost.cache_creation_cost.to_string(),
                cost.total_cost.to_string(),
            )
        }
        None => (
            "0".to_string(),
            "0".to_string(),
            "0".to_string(),
            "0".to_string(),
            "0".to_string(),
        ),
    };

    // 使用 UPSERT：新记录插入，已存在记录更新 token 和费用（Gemini 全量重读可能携带更新值）
    conn.execute(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, error_message, session_id,
            provider_type, is_streaming, cost_multiplier, created_at, data_source, cache_read_reported, input_reported, output_reported, cost_complete
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)
        ON CONFLICT(request_id) DO UPDATE SET
            cache_read_reported = excluded.cache_read_reported,
            input_reported = excluded.input_reported, output_reported = excluded.output_reported,
            model = excluded.model, request_model = excluded.request_model,
            input_tokens = excluded.input_tokens,
            output_tokens = excluded.output_tokens,
            cache_read_tokens = excluded.cache_read_tokens,
            input_cost_usd = CASE WHEN excluded.cost_complete OR model != excluded.model THEN excluded.input_cost_usd ELSE input_cost_usd END,
            output_cost_usd = CASE WHEN excluded.cost_complete OR model != excluded.model THEN excluded.output_cost_usd ELSE output_cost_usd END,
            cache_read_cost_usd = CASE WHEN excluded.cost_complete OR model != excluded.model THEN excluded.cache_read_cost_usd ELSE cache_read_cost_usd END,
            cache_creation_cost_usd = CASE WHEN excluded.cost_complete OR model != excluded.model THEN excluded.cache_creation_cost_usd ELSE cache_creation_cost_usd END,
            total_cost_usd = CASE WHEN excluded.cost_complete OR model != excluded.model THEN excluded.total_cost_usd ELSE total_cost_usd END,
            cost_complete = CASE WHEN excluded.cost_complete THEN 1
                WHEN model = excluded.model AND input_tokens = excluded.input_tokens
                 AND output_tokens = excluded.output_tokens AND cache_read_tokens = excluded.cache_read_tokens
                THEN COALESCE(cost_complete, CAST(total_cost_usd AS REAL) > 0) ELSE 0 END
        WHERE proxy_request_logs.data_source = 'gemini_session'
          AND (input_tokens != excluded.input_tokens OR output_tokens != excluded.output_tokens
           OR cache_read_tokens != excluded.cache_read_tokens OR cache_read_reported != excluded.cache_read_reported
           OR input_reported != excluded.input_reported OR output_reported != excluded.output_reported
           OR model != excluded.model OR cost_complete IS NULL OR (excluded.cost_complete AND cost_complete IS NOT 1))",
        rusqlite::params![
            request_id,
            "_gemini_session",   // provider_id
            "gemini",            // app_type
            model,
            model,               // request_model = model
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            0i64,                // cache_creation_tokens
            input_cost,
            output_cost,
            cache_read_cost,
            cache_creation_cost,
            total_cost,
            0i64,                // latency_ms
            Option::<i64>::None, // first_token_ms
            200i64,              // status_code
            Option::<String>::None, // error_message
            session_id.map(|s| s.to_string()),
            Some("gemini_session"), // provider_type
            1i64,                // is_streaming
            "1.0",               // cost_multiplier
            created_at,
            "gemini_session",    // data_source
            usage.cache_read_reported,
            usage.input_reported,
            usage.output_reported,
            priced,
        ],
    )
    .map_err(|e| AppError::Database(format!("插入 Gemini 会话日志失败: {e}")))?;

    // changes() > 0 表示新插入或已更新，== 0 表示值完全相同（无实际变更）
    let changed = conn.changes() > 0;
    Ok(changed)
}

/// 查找 Gemini 模型定价
fn find_gemini_pricing(conn: &rusqlite::Connection, model_id: &str) -> Option<ModelPricing> {
    find_model_pricing(conn, model_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_collect_gemini_session_files_nonexistent() {
        let temp = tempfile::tempdir().expect("create isolated session root");
        let mut errors = vec![];
        let files = collect_gemini_session_files(&temp.path().join("missing"), &mut errors);
        assert!(errors.is_empty());
        assert!(files.is_empty());
    }

    #[test]
    fn partial_project_scan_imports_readable_sessions_and_reports_failed_directory(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().unwrap();
        let chats = root.path().join("tmp").join("working").join("chats");
        fs::create_dir_all(&chats).unwrap();
        fs::write(
            chats.join("session-a.json"),
            r#"{"sessionId":"a","messages":[
            {"type":"gemini","id":"m","tokens":{"input":2,"output":1}}
        ]}"#,
        )
        .unwrap();
        let broken = root.path().join("tmp").join("broken").join("chats");
        fs::create_dir_all(broken.parent().unwrap()).unwrap();
        fs::write(&broken, "cannot enumerate this as a directory").unwrap();
        fs::create_dir_all(root.path().join("tmp").join("no-sessions")).unwrap();
        let result = sync_gemini_usage_from(&db, root.path())?;
        assert_eq!((result.files_scanned, result.imported), (1, 1));
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].contains(broken.to_str().unwrap()));
        Ok(())
    }

    #[test]
    fn rewritten_gemini_message_enriches_usage_and_preserves_price_evidence() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("session-a.json");
        lock_conn!(db.conn).execute(
            "INSERT INTO model_pricing (model_id,display_name,input_cost_per_million,output_cost_per_million)
             VALUES ('fixture','Fixture','1','2')", [],
        )?;
        let scan = |model: &str, tokens: serde_json::Value| {
            let json = serde_json::json!({"sessionId":"a","messages":[
                {"type":"gemini","id":"m","model":model,"tokens":tokens}
            ]});
            fs::write(&path, json.to_string()).unwrap();
            sync_single_gemini_file(&db, &path, 0, None)
        };
        let read = || -> Result<(i64, i64, i64, bool, f64, bool), AppError> {
            Ok(lock_conn!(db.conn).query_row(
                "SELECT COUNT(*), input_tokens, output_tokens, cache_read_reported,
                    CAST(total_cost_usd AS REAL), cost_complete FROM proxy_request_logs",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?)
        };
        use serde_json::json;
        assert_eq!(scan("fixture", json!({"input":0,"output":0}))?, (1, 0));
        assert_eq!(read()?, (1, 0, 0, false, 0.0, true));
        assert_eq!(
            scan("fixture", json!({"input":100,"output":50,"thoughts":10}))?,
            (1, 0)
        );
        assert_eq!(read()?, (1, 100, 60, false, 0.00022, true));
        lock_conn!(db.conn).execute("DELETE FROM model_pricing WHERE model_id='fixture'", [])?;
        assert_eq!(scan("unknown", json!({"cached":0}))?, (1, 0));
        assert_eq!(read()?, (1, 100, 60, true, 0.00022, true));
        assert_eq!(scan("unknown", json!({"input":100}))?, (0, 1));
        assert_eq!(scan("fixture", json!({"input":150}))?, (1, 0));
        assert_eq!(read()?, (1, 150, 60, true, 0.00022, false));
        Ok(())
    }

    #[test]
    fn repair_already_cursored_legacy_zero_only_updates_surviving_detail_ids(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().unwrap();
        let chats = root.path().join("tmp/p/chats");
        fs::create_dir_all(&chats).unwrap();
        let path = chats.join("session-2026-01-01T03-00-abcd1234.json");
        fs::write(
            path,
            r#"{"sessionId":"abcd1234-5678","messages":[
            {"type":"gemini","id":"archived","tokens":{"input":7,"output":2}},
            {"type":"gemini","id":"kept","tokens":{"input":10,"output":5}}
        ]}"#,
        )
        .unwrap();
        assert_eq!(sync_gemini_usage_from(&db, root.path())?.imported, 2);
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "DELETE FROM proxy_request_logs WHERE request_id LIKE '%:archived'",
                [],
            )?;
            conn.execute(
                "UPDATE proxy_request_logs SET input_tokens=0, output_tokens=0, cost_complete=NULL",
                [],
            )?;
        }
        assert_eq!(sync_gemini_usage_from(&db, root.path())?.imported, 1);
        assert_eq!(sync_gemini_usage_from(&db, root.path())?.imported, 0);
        let conn = lock_conn!(db.conn);
        let summary: (i64, i64, i64) = conn.query_row(
            "SELECT COUNT(*), SUM(input_tokens), SUM(output_tokens) FROM proxy_request_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(summary, (1, 10, 5));
        Ok(())
    }

    #[test]
    fn test_insert_gemini_session_skips_matching_proxy_log() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params![
                    "gemini-proxy",
                    "google",
                    "gemini",
                    "gemini-2.5-pro",
                    "gemini-2.5-pro",
                    10,
                    7,
                    1,
                    0,
                    "0.01",
                    100,
                    200,
                    1000,
                    "proxy"
                ],
            )?;
        }

        let tokens = GeminiTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 10,
            output: 2,
            cached: 1,
            thoughts: 5,
        };
        let inserted = insert_gemini_session_entry(
            &db,
            "gemini-session-dup",
            &tokens,
            "gemini-2.5-pro",
            Some("session-1"),
            Some("1970-01-01T00:16:45Z"),
            MessageWrite::Upsert,
        )?;
        assert!(!inserted);

        let conn = lock_conn!(db.conn);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 1);

        Ok(())
    }

    #[test]
    fn test_parse_gemini_tokens() {
        let json: serde_json::Value = serde_json::json!({
            "input": 8522,
            "output": 29,
            "cached": 3138,
            "thoughts": 405,
            "tool": 0,
            "total": 8956
        });
        let tokens = parse_gemini_tokens(&json);
        assert_eq!(tokens.input, 8522);
        assert_eq!(tokens.output, 29);
        assert_eq!(tokens.cached, 3138);
        assert_eq!(tokens.thoughts, 405);
        // output + thoughts = 29 + 405 = 434（用于计费）
        assert_eq!(tokens.output + tokens.thoughts, 434);
    }

    #[test]
    fn test_parse_gemini_tokens_missing_fields() {
        // 缺少某些字段时应返回 0
        let json: serde_json::Value = serde_json::json!({
            "input": 100,
            "output": 50
        });
        let tokens = parse_gemini_tokens(&json);
        assert_eq!(tokens.input, 100);
        assert_eq!(tokens.output, 50);
        assert_eq!(tokens.cached, 0);
        assert_eq!(tokens.thoughts, 0);
    }

    #[test]
    fn test_parse_gemini_tokens_all_zero() {
        let json: serde_json::Value = serde_json::json!({
            "input": 0,
            "output": 0,
            "cached": 0,
            "thoughts": 0,
            "tool": 0,
            "total": 0
        });
        let tokens = parse_gemini_tokens(&json);
        assert_eq!(tokens.input, 0);
        assert_eq!(tokens.output, 0);
        // 明确上报的零值与字段缺失分开保留。
        assert!(tokens.input_reported && tokens.output_reported && tokens.cache_read_reported);
        assert!(
            tokens.input == 0 && tokens.output == 0 && tokens.thoughts == 0 && tokens.cached == 0
        );
    }

    #[test]
    fn test_parse_gemini_tokens_cache_only_not_skipped() {
        // 纯缓存命中消息（input/output/thoughts=0 但 cached>0）不应被跳过
        let json: serde_json::Value = serde_json::json!({
            "input": 0,
            "output": 0,
            "cached": 5000,
            "thoughts": 0
        });
        let tokens = parse_gemini_tokens(&json);
        assert_eq!(tokens.cached, 5000);
        // 跳过条件：所有四个字段都为 0 才跳过
        let should_skip =
            tokens.input == 0 && tokens.output == 0 && tokens.thoughts == 0 && tokens.cached == 0;
        assert!(!should_skip, "纯缓存命中记录不应被跳过");
    }
}
