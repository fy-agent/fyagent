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
    allocate_free_fallback_alias_on_conn, binary_prefix_upper_bound,
    claim_archived_linked_owner_on_conn, clear_reconciled_disputed_stable_ids_on_conn,
    cursor_has_unresolved_warning, finish_joint_fallback_group,
    has_unclaimed_legacy_prune_alias_on_conn, hash_canonical_json, hash_length_prefixed,
    is_within_legacy_boundary_with_prior_rollup_on_conn, link_migrated_dedup_alias_on_conn,
    list_active_ambiguity_groups_for_target_on_conn, list_group_ambiguity_targets_on_conn,
    list_linked_dedup_aliases_on_conn, list_unclaimed_archived_fallback_dedup_on_conn,
    list_unclaimed_prune_bound_dedup_on_conn, load_unclaimed_archived_linked_owners_on_conn,
    load_unclaimed_linked_live_owners_on_conn, match_exact_live_fallback_group,
    matches_ranked_dedup_key, metadata_modified_nanos, promote_fallback_dedup_to_stable_on_conn,
    promote_prune_bound_to_stable_on_conn, record_disputed_stable_ids_on_conn,
    record_group_ambiguity_on_conn, record_session_usage_dedup_on_conn,
    repair_misflagged_gemini_fallback_dedup_on_conn, resolve_legacy_boundary,
    strip_dedup_counter_suffix, try_claim_archived_dedup_semantic_on_conn,
    try_claim_exact_archived_dedup_on_conn, try_claim_exact_archived_dedup_with_retired_on_conn,
    try_clear_group_ambiguity_on_conn, try_consume_legacy_prune_alias_on_conn,
    update_ledger_sync_state_on_conn, update_prune_bound_semantic_on_conn, FallbackGroupItem,
    GroupAmbiguitySpec, JointFallbackOutcome, LegacyPreUpgradeBoundary, PrimaryStableDisposition,
    SessionSyncResult, SyncCursor,
};
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_LEGACY;
use crate::services::usage_stats::{
    find_model_pricing, has_matching_proxy_usage_log, is_cost_complete, CostEvidence, DedupKey,
};
use crate::session_manager::providers::gemini::{is_session_file, parse_session_document};
use rusqlite::OptionalExtension;
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const GEMINI_DATA_SOURCE: &str = "gemini_session";
const GEMINI_AMBIGUITY_SOURCE: &str = "gemini_ambiguity";
/// 单个 Gemini 会话文件读取上限（50 MiB），防止异常超大文件一次性读盘打爆内存。
const MAX_GEMINI_FILE_BYTES: u64 = 50 * 1024 * 1024;

fn gemini_file_has_outstanding_ambiguity_on_conn(
    conn: &rusqlite::Connection,
    file_path_str: &str,
) -> Result<bool, AppError> {
    conn.prepare_cached(
        "SELECT EXISTS(
             SELECT 1 FROM session_usage_dedup
             WHERE data_source = ?1 AND semantic_id = ?2
         )",
    )
    .and_then(|mut stmt| {
        stmt.query_row(
            rusqlite::params![GEMINI_AMBIGUITY_SOURCE, file_path_str],
            |r| r.get(0),
        )
    })
    .map_err(|e| AppError::Database(format!("查询 Gemini 待核验碰撞组歧义失败: {e}")))
}

/// 从 Gemini message 中提取的 token 数据
#[derive(Debug, Clone, Copy)]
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
    Upsert,
    UpdateOnly,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GeminiInsertOutcome {
    InsertedNew,
    UpdatedExisting,
    SkippedExisting,
    SkippedUnmatched,
    UnverifiedLegacySkipped,
}

/// 同步 Gemini 使用数据（从 JSON 会话日志）
pub fn sync_gemini_usage(db: &Database) -> Result<SessionSyncResult, AppError> {
    sync_gemini_usage_from(db, &get_gemini_dir())
}

fn sync_gemini_usage_from(db: &Database, gemini_dir: &Path) -> Result<SessionSyncResult, AppError> {
    {
        let conn = lock_conn!(db.conn);
        repair_misflagged_gemini_fallback_dedup_on_conn(&conn)?;
    }
    let mut result = SessionSyncResult::default();
    let files = collect_gemini_session_files(gemini_dir, &mut result.errors);
    result.files_scanned = files.len() as u32;

    let cursors = crate::services::session_usage::load_sync_cursors(db)?;
    let mut visited_paths: HashSet<String> = HashSet::with_capacity(files.len());

    if !files.is_empty() {
        let legacy_zeros = legacy_zero_requests_by_file_suffix(db)?;
        for file_path in &files {
            let path_key = file_path.to_string_lossy().to_string();
            visited_paths.insert(path_key.clone());
            let prior_cursor = cursors.get(&path_key);
            let repair_ids = file_path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|stem| stem.rsplit('-').next())
                .and_then(|suffix| legacy_zeros.get(suffix));
            match sync_single_gemini_file_detailed(db, file_path, prior_cursor, repair_ids) {
                Ok(file_result) => {
                    result.imported = result.imported.saturating_add(file_result.imported);
                    result.skipped = result.skipped.saturating_add(file_result.skipped);
                    result.suspected_duplicates = result
                        .suspected_duplicates
                        .saturating_add(file_result.suspected_duplicates);
                    result.errors.extend(file_result.errors);
                }
                Err(e) => {
                    let msg = format!("Gemini 会话文件解析失败 {}: {e}", file_path.display());
                    log::warn!("[GEMINI-SYNC] 会话文件解析失败；详细信息仅返回当前同步结果");
                    result.errors.push(msg);
                }
            }
        }
    }

    // P2 #10 & Pass-10 P2 #8：扫描根目录下先前持久化了未核验负水位或未消解碰撞组歧义（含拥有干净正向
    // `legacy_boundary` 的混合文件）但当前已从磁盘移除的会话文件，绝不将来源状态洗白为 complete。
    let mut missing_unresolved_set: std::collections::BTreeSet<String> = cursors
        .iter()
        .filter_map(|(path_str, cursor)| {
            if visited_paths.contains(path_str) {
                return None;
            }
            if !Path::new(path_str).starts_with(gemini_dir) {
                return None;
            }
            cursor_has_unresolved_warning(Some(cursor)).then(|| path_str.clone())
        })
        .collect();
    let ambiguity_targets = {
        let conn = lock_conn!(db.conn);
        list_group_ambiguity_targets_on_conn(&conn, GEMINI_AMBIGUITY_SOURCE)?
    };
    for path_str in ambiguity_targets {
        if !visited_paths.contains(&path_str) && Path::new(&path_str).starts_with(gemini_dir) {
            missing_unresolved_set.insert(path_str);
        }
    }
    for path_str in missing_unresolved_set {
        result.suspected_duplicates = result.suspected_duplicates.saturating_add(1);
        result.errors.push(format!(
            "{path_str}: 历史会话区间或碰撞组歧义仍未核验（会话文件已移除），旧区间已跳过以防重复计数"
        ));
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

/// 从已打开的读取器按硬上限 `max_bytes + 1` 读取 UTF-8 文本，消除 stat-then-read TOCTOU。
/// 超过上限时返回 `Ok(None)`（最多仅读取 `max_bytes + 1` 字节）。
fn read_bounded_utf8_from_reader<R: Read>(
    reader: R,
    max_bytes: u64,
) -> Result<Option<String>, AppError> {
    let mut raw = Vec::new();
    reader
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| AppError::Config(format!("无法读取文件: {e}")))?;
    if raw.len() as u64 > max_bytes {
        return Ok(None);
    }
    String::from_utf8(raw)
        .map(Some)
        .map_err(|e| AppError::Config(format!("会话文件不是有效 UTF-8: {e}")))
}

/// 为 Gemini 消息构造两段式稳定回退身份：
/// - `ts_hash`：由 `(session_id, 原始完整 timestamp)` 生成（保留亚秒精度，用于唯一候选时内容增长重键）；
/// - `content_hash`：由 `(session_id, 原始完整 timestamp, content/parts/toolCalls)` 生成
///   （不含 `id`、`model` 或可变 `tokens`），保证同时间戳不同内容的消息各自独立，
///   前缀截断时绝不发生序号漂移或互相继承回退键。
struct GeminiFallbackIdentity {
    base_key: String,
    ts_prefix: Option<String>,
}

fn gemini_message_fallback_identity(
    session_id_str: &str,
    msg: &serde_json::Value,
) -> GeminiFallbackIdentity {
    let raw_ts = msg
        .get("timestamp")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let ts_hash = raw_ts.map(|ts| {
        let mut h = Sha256::new();
        hash_length_prefixed(&mut h, b"gemini-ts-anchor-v1");
        hash_length_prefixed(&mut h, session_id_str.as_bytes());
        hash_length_prefixed(&mut h, ts.as_bytes());
        let hex = format!("{:x}", h.finalize());
        hex[..24].to_string()
    });

    let mut ch = Sha256::new();
    hash_length_prefixed(&mut ch, b"gemini-content-v1");
    hash_length_prefixed(&mut ch, session_id_str.as_bytes());
    if let Some(ts) = raw_ts {
        hash_length_prefixed(&mut ch, b"timestamp");
        hash_length_prefixed(&mut ch, ts.as_bytes());
    }
    for key in ["content", "parts", "toolCalls"] {
        if let Some(val) = msg.get(key).filter(|v| !v.is_null()) {
            hash_length_prefixed(&mut ch, key.as_bytes());
            hash_canonical_json(&mut ch, val);
        }
    }
    let content_hex = format!("{:x}", ch.finalize());
    let content_short = &content_hex[..32];

    match ts_hash {
        Some(th) => {
            let ts_prefix = format!("gemini_session:{session_id_str}:fallback:{th}:");
            let base_key = format!("{ts_prefix}{content_short}");
            GeminiFallbackIdentity {
                base_key,
                ts_prefix: Some(ts_prefix),
            }
        }
        None => GeminiFallbackIdentity {
            base_key: format!("gemini_session:{session_id_str}:fallback:nots:{content_short}"),
            ts_prefix: None,
        },
    }
}

fn gemini_semantic_id(base_key: &str, dup_rank: u32) -> String {
    if dup_rank == 0 {
        base_key.to_string()
    } else {
        format!("{base_key}#{dup_rank}")
    }
}

/// 同步单个 Gemini 会话 JSON 文件，返回 (imported, skipped)。
///
/// `prior_cursor` 来自调用方批量预取的游标（见 [`crate::services::session_usage::load_sync_cursors`]）。
#[cfg(test)]
fn sync_single_gemini_file(
    db: &Database,
    file_path: &Path,
    prior_cursor: Option<&SyncCursor>,
    repair_ids: Option<&HashSet<String>>,
) -> Result<(u32, u32), AppError> {
    let r = sync_single_gemini_file_detailed(db, file_path, prior_cursor, repair_ids)?;
    Ok((r.imported, r.skipped))
}

/// 同步单个 Gemini 会话 JSON 文件，返回包含未核验升级前历史告警在内的完整 [`SessionSyncResult`]。
fn sync_single_gemini_file_detailed(
    db: &Database,
    file_path: &Path,
    prior_cursor: Option<&SyncCursor>,
    repair_ids: Option<&HashSet<String>>,
) -> Result<SessionSyncResult, AppError> {
    let file_path_str = file_path.to_string_lossy().to_string();
    let last_modified = prior_cursor.map_or(0, |c| c.last_modified);

    // 单句柄打开后再检查 metadata 与按上限读取，消除检查与读取之间的 TOCTOU 竞态。
    let file =
        fs::File::open(file_path).map_err(|e| AppError::Config(format!("无法打开文件: {e}")))?;
    let metadata = file
        .metadata()
        .map_err(|e| AppError::Config(format!("无法读取文件元数据: {e}")))?;
    let file_modified = metadata_modified_nanos(&metadata);

    let legacy_boundary = resolve_legacy_boundary(prior_cursor, false);
    let prior_has_group_ambiguity = {
        let conn = lock_conn!(db.conn);
        gemini_file_has_outstanding_ambiguity_on_conn(&conn, &file_path_str)?
    };
    let unresolved_fast_result = || -> SessionSyncResult {
        if cursor_has_unresolved_warning(prior_cursor) || prior_has_group_ambiguity {
            SessionSyncResult {
                suspected_duplicates: 1,
                errors: vec![format!(
                    "{}: 历史会话区间或碰撞歧义仍未核验，旧区间已跳过以防重复计数",
                    file_path.display()
                )],
                ..Default::default()
            }
        } else {
            SessionSyncResult::default()
        }
    };

    // 异常大文件直接跳过，避免一次性读取耗尽内存；若存在已持久化的未核验升级前历史，仍须持续暴露。
    if metadata.len() > MAX_GEMINI_FILE_BYTES {
        log::warn!(
            "[GEMINI-SYNC] 会话文件超过 {} 字节安全上限（{} 字节），跳过",
            MAX_GEMINI_FILE_BYTES,
            metadata.len()
        );
        return Ok(unresolved_fast_result());
    }

    // 文件未变化则走快速路径：若上轮已持久化未核验升级前历史，必须持续暴露，绝不静默返回空成功。
    let unchanged = file_modified <= last_modified;
    if unchanged && repair_ids.is_none() {
        return Ok(unresolved_fast_result());
    }

    // 通过同一文件句柄执行带上限的读取（最多读 MAX_GEMINI_FILE_BYTES + 1 字节）
    let Some(content) = read_bounded_utf8_from_reader(file, MAX_GEMINI_FILE_BYTES)? else {
        log::warn!(
            "[GEMINI-SYNC] 会话文件读取超过 {} 字节安全上限，跳过",
            MAX_GEMINI_FILE_BYTES
        );
        return Ok(unresolved_fast_result());
    };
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
        None => return Ok(unresolved_fast_result()),
    };

    let mut result = SessionSyncResult::default();
    let mut unverified_legacy_skipped: u32 = 0;
    let mut ambiguous_collision_skipped: u32 = 0;
    let mut consumed_legacy_aliases: HashMap<String, u32> = HashMap::new();
    let mut claimed_live_fallback_ids: HashSet<String> = HashSet::new();
    let mut claimed_dedup_ids: HashSet<String> = HashSet::new();

    let session_id_str = session_id.as_deref().unwrap_or("unknown");

    // 预解析本文件所有计费消息，以便按统一 4 阶段证据优先级联合消解：
    // - Phase 0：精确稳定 ID 存活/已归档命中优先（在任何存活回退或旧桥接之前终止）；
    // - Phase 1：跨「新稳定 ID + 无 ID」全组联合消解存活回退行；
    // - Phase 1b：跨全部未绑定消息联合桥接旧版 `gemini_session:<sid>:unknown` 行；
    // - Phase 2：联合核对无计数 `has_entry_id = 0` 归档回退组与旧剪枝别名，存在竞争即上报 Ambiguous。
    struct ParsedGeminiEntry<'a> {
        message_id: Option<&'a str>,
        stable_request_id: Option<String>,
        tokens: GeminiTokens,
        merged_output: u32,
        partial_zero: bool,
        model: &'a str,
        timestamp: Option<&'a str>,
        created_at: i64,
        ts_prefix: Option<String>,
        base_key: String,
        positional_semantic_id: String,
        stable_semantic_id: String,
        legacy_alias_base: String,
    }

    enum GeminiEntryPlan {
        ExactLiveStable,
        AlreadyArchivedExact,
        DuplicateStableOf(usize),
        BindLiveFallback(String),
        BindLiveLinkedOwner(String),
        BindLegacyUnknown,
        ArchivedFallbackSkip {
            promote_from: Option<String>,
        },
        ProceedFresh {
            request_id: String,
            semantic_id: String,
        },
        Ambiguous,
    }

    let mut parsed_entries: Vec<ParsedGeminiEntry<'_>> = Vec::new();
    let mut ts_prefix_counts: HashMap<String, u32> = HashMap::new();
    let mut seen_fingerprints: HashMap<String, u32> = HashMap::new();
    let mut idless_alias_counts: HashMap<String, u32> = HashMap::new();
    let mut base_key_groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut gemini_msg_count: i64 = 0;

    for msg in messages {
        if msg.get("type").and_then(|t| t.as_str()) != Some("gemini") {
            continue;
        }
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
        let model = msg
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        let timestamp = msg.get("timestamp").and_then(|v| v.as_str());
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

        let fallback_ident = gemini_message_fallback_identity(session_id_str, msg);
        if let Some(prefix) = &fallback_ident.ts_prefix {
            *ts_prefix_counts.entry(prefix.clone()).or_insert(0) += 1;
        }
        let dup_rank = {
            let entry = seen_fingerprints
                .entry(fallback_ident.base_key.clone())
                .or_insert(0);
            let rank = *entry;
            *entry = entry.saturating_add(1);
            rank
        };
        let positional_semantic_id = gemini_semantic_id(&fallback_ident.base_key, dup_rank);
        let stable_semantic_id = format!("gemini_session_semantic:{positional_semantic_id}");
        let merged_output = tokens.output.saturating_add(tokens.thoughts);
        let legacy_alias_base = format!(
            "gemini_session_legacy:{session_id_str}:{created_at}:{model}:{}:{merged_output}:{}",
            tokens.input, tokens.cached
        );
        let entry_idx = parsed_entries.len();
        if message_id.is_none() {
            *idless_alias_counts
                .entry(legacy_alias_base.clone())
                .or_insert(0) += 1;
        }
        base_key_groups
            .entry(fallback_ident.base_key.clone())
            .or_default()
            .push(entry_idx);

        parsed_entries.push(ParsedGeminiEntry {
            message_id,
            stable_request_id: message_id.map(|id| format!("gemini_session:{session_id_str}:{id}")),
            tokens,
            merged_output,
            partial_zero,
            model,
            timestamp,
            created_at,
            ts_prefix: fallback_ident.ts_prefix,
            base_key: fallback_ident.base_key,
            positional_semantic_id,
            stable_semantic_id,
            legacy_alias_base,
        });
    }

    // Pass-10 P1 #3：同快照内相同稳定 `message_id` 若先出现 `partial_zero`（如 `{"cached":0}`）后出现完整计费消息，
    // 在进入 Phase 0/1/2 前先把后续副本的最强 token 与上报标志合并到首条主记录，防止首条因 `UpdateOnly` 未命中而丢弃完整副本。
    {
        let mut primary_by_stable: HashMap<String, usize> = HashMap::new();
        for idx in 0..parsed_entries.len() {
            let Some(stable_id) = parsed_entries[idx].stable_request_id.clone() else {
                continue;
            };
            if let Some(&p_idx) = primary_by_stable.get(&stable_id) {
                let dup_tokens = parsed_entries[idx].tokens;
                let dup_model = parsed_entries[idx].model;
                let p = &mut parsed_entries[p_idx];
                p.tokens.input = p.tokens.input.max(dup_tokens.input);
                p.tokens.output = p.tokens.output.max(dup_tokens.output);
                p.tokens.thoughts = p.tokens.thoughts.max(dup_tokens.thoughts);
                p.tokens.cached = p.tokens.cached.max(dup_tokens.cached);
                p.tokens.input_reported |= dup_tokens.input_reported;
                p.tokens.output_reported |= dup_tokens.output_reported;
                p.tokens.cache_read_reported |= dup_tokens.cache_read_reported;
                if p.model == "unknown" && dup_model != "unknown" {
                    p.model = dup_model;
                }
                p.merged_output = p.tokens.output.saturating_add(p.tokens.thoughts);
                let all_zero = p.tokens.input == 0
                    && p.tokens.output == 0
                    && p.tokens.thoughts == 0
                    && p.tokens.cached == 0;
                p.partial_zero = all_zero && !(p.tokens.input_reported && p.tokens.output_reported);
                p.legacy_alias_base = format!(
                    "gemini_session_legacy:{session_id_str}:{}:{}:{}:{}:{}",
                    p.created_at, p.model, p.tokens.input, p.merged_output, p.tokens.cached
                );
            } else {
                primary_by_stable.insert(stable_id, idx);
            }
        }
    }

    let conn = lock_conn!(db.conn);
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| AppError::Database(format!("启动 Gemini 用量导入事务失败: {e}")))?;
    repair_misflagged_gemini_fallback_dedup_on_conn(&tx)?;

    let mut entry_plans: HashMap<usize, GeminiEntryPlan> =
        HashMap::with_capacity(parsed_entries.len());
    let mut unbound_fresh_ids: HashMap<usize, String> = HashMap::new();
    let mut retired_occupied_ids: HashSet<String> = HashSet::new();
    let mut reserved_pending_ids: HashSet<String> = parsed_entries
        .iter()
        .filter_map(|e| e.stable_request_id.clone())
        .collect();
    // Phase 0 幂等合并同快照内重复稳定 ID：任何重复稳定 ID 绑定首条 `primary_idx` 的最终决议，
    // 绝不作为第 2 个独立竞争者进入 Phase 1/2，也不会在首条走 ArchivedFallbackSkip / Ambiguous 时误插新行。
    let mut first_idx_by_stable_id: HashMap<String, usize> = HashMap::new();

    // Phase 0：精确稳定 ID 存活/已归档身份最先判定（在任何存活回退迁移或旧桥接之前终止），
    // 并将其历史关联旧回退键一并记入 `claimed_dedup_ids` 与 `retired_occupied_ids`（P1 #1 & #2）。
    for (entry_idx, entry) in parsed_entries.iter().enumerate() {
        let Some(ref stable_req_id) = entry.stable_request_id else {
            continue;
        };
        if let Some(&primary_idx) = first_idx_by_stable_id.get(stable_req_id) {
            entry_plans.insert(entry_idx, GeminiEntryPlan::DuplicateStableOf(primary_idx));
            continue;
        }
        first_idx_by_stable_id.insert(stable_req_id.clone(), entry_idx);

        let live_exists: bool = tx
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM proxy_request_logs
                 WHERE request_id = ?1 AND data_source = 'gemini_session')",
            )
            .and_then(|mut stmt| stmt.query_row([stable_req_id], |r| r.get(0)))
            .map_err(|e| AppError::Database(format!("预检 Gemini 稳定存活行失败: {e}")))?;
        if live_exists {
            claimed_dedup_ids.insert(stable_req_id.clone());
            for linked_old in
                list_linked_dedup_aliases_on_conn(&tx, GEMINI_DATA_SOURCE, stable_req_id)?
            {
                claimed_dedup_ids.insert(linked_old.clone());
                retired_occupied_ids.insert(linked_old);
            }
            entry_plans.insert(entry_idx, GeminiEntryPlan::ExactLiveStable);
            continue;
        }
        if try_claim_exact_archived_dedup_with_retired_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            stable_req_id,
            &mut claimed_dedup_ids,
            Some(&mut retired_occupied_ids),
        )? {
            entry_plans.insert(entry_idx, GeminiEntryPlan::AlreadyArchivedExact);
        }
    }

    // Pass-14 P1 #10：未在 Phase 0 匹配到已证实所有者的 `partial_zero` 更新仅允许走 `UpdateOnly -> SkippedUnmatched`，
    // 绝不得进入 Phase 1 / 1b / 2 抢占无关存活回退槽位或将已归档无 ID 槽位投机晋升至新稳定 ID！
    for (entry_idx, entry) in parsed_entries.iter().enumerate() {
        if entry.partial_zero && !entry_plans.contains_key(&entry_idx) {
            let (request_id, semantic_id) = match &entry.stable_request_id {
                Some(stable_id) => (stable_id.clone(), entry.stable_semantic_id.clone()),
                None => (
                    entry.positional_semantic_id.clone(),
                    entry.positional_semantic_id.clone(),
                ),
            };
            entry_plans.insert(
                entry_idx,
                GeminiEntryPlan::ProceedFresh {
                    request_id,
                    semantic_id,
                },
            );
        }
    }

    // Phase 1：按 `base_key` 跨「未命中新稳定 ID + 无 ID」全组消解：
    // 1) 先绑定精确计数的存活回退行，并保留其历史关联旧键；
    // 2) 在低置信度单例存活计数修正之前，先 1 对 1 预留精确计数的归档关联所有者、`prune_bound` 与旧剪枝别名；
    // 3) 仅在组内不存在未认领归档兄弟竞争时，才允许 1 对 1 单例存活计数修正，否则上报 `Ambiguous`。
    for (base_key, indices) in &base_key_groups {
        let items: Vec<FallbackGroupItem> = indices
            .iter()
            .copied()
            .filter(|idx| !entry_plans.contains_key(idx))
            .map(|idx| {
                let e = &parsed_entries[idx];
                FallbackGroupItem {
                    item_idx: idx,
                    has_entry_id: e.message_id.is_some(),
                    positional_id: e.positional_semantic_id.clone(),
                    input_tokens: e.tokens.input,
                    output_tokens: e.merged_output,
                    cache_read_tokens: e.tokens.cached,
                }
            })
            .collect();
        if items.is_empty() {
            continue;
        }
        let ranked_alias_prefix = format!("{base_key}#");
        let ranked_alias_upper = binary_prefix_upper_bound(&ranked_alias_prefix);
        let all_live: Vec<(String, u32, u32, u32)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT request_id, input_tokens, output_tokens, cache_read_tokens
                 FROM proxy_request_logs
                 WHERE data_source = 'gemini_session'
                   AND (request_id = ?1 OR (request_id >= ?2 AND request_id < ?3))
                 ORDER BY request_id",
            )?;
            let mapped = stmt
                .query_map(
                    rusqlite::params![base_key, &ranked_alias_prefix, &ranked_alias_upper],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| AppError::Database(format!("查询 Gemini 碰撞组存活行失败: {e}")))?;
            mapped
        };
        let (linked_live_owners, retired_aliases) = load_unclaimed_linked_live_owners_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            None,
            base_key,
            None,
            &ranked_alias_prefix,
            &[""],
            &claimed_dedup_ids,
        )?;
        retired_occupied_ids.extend(retired_aliases);

        let (mut archived_linked_owners, archived_retired_aliases) =
            load_unclaimed_archived_linked_owners_on_conn(
                &tx,
                GEMINI_DATA_SOURCE,
                None,
                base_key,
                None,
                &ranked_alias_prefix,
                &[""],
                &claimed_dedup_ids,
            )?;
        retired_occupied_ids.extend(archived_retired_aliases);

        let (exact_live, used_live) = match_exact_live_fallback_group(&items, &all_live);
        for (idx, live_id) in exact_live {
            claimed_live_fallback_ids.insert(live_id.clone());
            for linked_old in list_linked_dedup_aliases_on_conn(&tx, GEMINI_DATA_SOURCE, &live_id)?
            {
                claimed_dedup_ids.insert(linked_old.clone());
                retired_occupied_ids.insert(linked_old);
            }
            entry_plans.insert(idx, GeminiEntryPlan::BindLiveFallback(live_id));
        }

        let mut used_linked_owners: HashSet<String> = HashSet::new();
        for it in &items {
            if it.has_entry_id || entry_plans.contains_key(&it.item_idx) {
                continue;
            }
            if let Some((owner_id, ..)) = linked_live_owners.iter().find(|(oid, cin, cout, ccr)| {
                !used_linked_owners.contains(oid)
                    && *cin == it.input_tokens
                    && *cout == it.output_tokens
                    && *ccr == it.cache_read_tokens
            }) {
                used_linked_owners.insert(owner_id.clone());
                claimed_dedup_ids.insert(owner_id.clone());
                for linked_old in
                    list_linked_dedup_aliases_on_conn(&tx, GEMINI_DATA_SOURCE, owner_id)?
                {
                    claimed_dedup_ids.insert(linked_old.clone());
                    retired_occupied_ids.insert(linked_old);
                }
                entry_plans.insert(
                    it.item_idx,
                    GeminiEntryPlan::BindLiveLinkedOwner(owner_id.clone()),
                );
            }
        }

        // Pass-14 P1 #3/#4/#8：在消费任何跨内容 `legacy_alias` 之前，先为无 ID 条目 1 对 1 认领精确计数的已归档关联所有者！
        for &idx in indices {
            if entry_plans.contains_key(&idx) || parsed_entries[idx].message_id.is_some() {
                continue;
            }
            let e = &parsed_entries[idx];
            let target_counters = (e.tokens.input, e.merged_output, e.tokens.cached);
            if let Some(pos) = archived_linked_owners
                .iter()
                .position(|o| o.counters == Some(target_counters))
            {
                let owner = archived_linked_owners.remove(pos);
                claim_archived_linked_owner_on_conn(
                    &tx,
                    GEMINI_DATA_SOURCE,
                    &owner,
                    &mut claimed_dedup_ids,
                    &mut retired_occupied_ids,
                )?;
                entry_plans.insert(
                    idx,
                    GeminiEntryPlan::ArchivedFallbackSkip { promote_from: None },
                );
            }
        }

        for &idx in indices {
            if entry_plans.contains_key(&idx) {
                continue;
            }
            let e = &parsed_entries[idx];
            if e.message_id.is_some() {
                continue;
            }
            let prune_bound_id = format!(
                "gemini_session_prune_bound:{base_key}:{}:{}:{}",
                e.tokens.input, e.merged_output, e.tokens.cached
            );
            if try_claim_archived_dedup_semantic_on_conn(
                &tx,
                GEMINI_DATA_SOURCE,
                &prune_bound_id,
                &mut claimed_dedup_ids,
            )? {
                entry_plans.insert(
                    idx,
                    GeminiEntryPlan::ArchivedFallbackSkip { promote_from: None },
                );
            }
        }
        let pre_arch_fb = list_unclaimed_archived_fallback_dedup_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            base_key,
            &ranked_alias_prefix,
            "",
            &claimed_dedup_ids,
        )?;
        let unplanned_idless_in_group = indices
            .iter()
            .filter(|&&idx| {
                !entry_plans.contains_key(&idx) && parsed_entries[idx].message_id.is_none()
            })
            .count();
        // Pass-14 P1 #8：组内自身未认领的普通归档回退行与已归档关联稳定所有者均须优先预留，
        // 绝不允许自身已具备归档覆盖的组借走同秒另一内容组的旧 `:unknown` 剪枝别名！
        let mut rem_legacy_budget = unplanned_idless_in_group
            .saturating_sub(pre_arch_fb.len() + archived_linked_owners.len());
        if rem_legacy_budget > 0 {
            for &idx in indices {
                if rem_legacy_budget == 0 {
                    break;
                }
                if entry_plans.contains_key(&idx) {
                    continue;
                }
                let e = &parsed_entries[idx];
                if e.message_id.is_some() {
                    continue;
                }
                let prune_bound_id = format!(
                    "gemini_session_prune_bound:{base_key}:{}:{}:{}",
                    e.tokens.input, e.merged_output, e.tokens.cached
                );
                let idless_alias_count = idless_alias_counts
                    .get(&e.legacy_alias_base)
                    .copied()
                    .unwrap_or(0);
                let bind_unique = (idless_alias_count == 1).then_some(prune_bound_id.as_str());
                if try_consume_legacy_prune_alias_on_conn(
                    &tx,
                    GEMINI_DATA_SOURCE,
                    &e.legacy_alias_base,
                    bind_unique,
                    &mut consumed_legacy_aliases,
                    &mut claimed_dedup_ids,
                )? {
                    rem_legacy_budget -= 1;
                    entry_plans.insert(
                        idx,
                        GeminiEntryPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                }
            }
        }

        let bound_prefix = format!("gemini_session_prune_bound:{base_key}:");
        let mut unclaimed_bounds = list_unclaimed_prune_bound_dedup_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            &bound_prefix,
            &claimed_dedup_ids,
        )?;
        if !unclaimed_bounds.is_empty() {
            for &idx in indices {
                if entry_plans.contains_key(&idx) {
                    continue;
                }
                let e = &parsed_entries[idx];
                let Some(ref stable_id) = e.stable_request_id else {
                    continue;
                };
                let exact_sem = format!(
                    "gemini_session_prune_bound:{base_key}:{}:{}:{}",
                    e.tokens.input, e.merged_output, e.tokens.cached
                );
                let matching_positions: Vec<usize> = unclaimed_bounds
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, sem))| sem == &exact_sem)
                    .map(|(i, _)| i)
                    .collect();
                if matching_positions.len() == 1 {
                    let (leg_req_id, matched_sem) = unclaimed_bounds.remove(matching_positions[0]);
                    let ranked_base_prefix = format!("{base_key}#");
                    let rev_fb_alias = if &leg_req_id == base_key
                        || matches_ranked_dedup_key(&leg_req_id, &ranked_base_prefix, &[""])
                    {
                        leg_req_id.clone()
                    } else {
                        allocate_free_fallback_alias_on_conn(
                            &tx,
                            GEMINI_DATA_SOURCE,
                            base_key,
                            |r| format!("{base_key}#{r}"),
                            &[
                                &retired_occupied_ids,
                                &claimed_dedup_ids,
                                &claimed_live_fallback_ids,
                                &reserved_pending_ids,
                            ],
                        )?
                    };
                    promote_prune_bound_to_stable_on_conn(
                        &tx,
                        GEMINI_DATA_SOURCE,
                        &leg_req_id,
                        &matched_sem,
                        stable_id,
                        &e.stable_semantic_id,
                        Some(&rev_fb_alias),
                        (e.tokens.input, e.merged_output, e.tokens.cached),
                        &mut claimed_dedup_ids,
                    )?;
                    retired_occupied_ids.insert(rev_fb_alias);
                    entry_plans.insert(
                        idx,
                        GeminiEntryPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                } else if matching_positions.len() > 1 {
                    entry_plans.insert(idx, GeminiEntryPlan::Ambiguous);
                }
            }
        }

        let rem_items: Vec<FallbackGroupItem> = items
            .into_iter()
            .filter(|it| !entry_plans.contains_key(&it.item_idx))
            .collect();
        if rem_items.is_empty() {
            continue;
        }
        let archived_fb_probe = list_unclaimed_archived_fallback_dedup_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            base_key,
            &ranked_alias_prefix,
            "",
            &claimed_dedup_ids,
        )?;
        let mut any_unclaimed_legacy_alias = false;
        for it in &rem_items {
            if !it.has_entry_id
                && has_unclaimed_legacy_prune_alias_on_conn(
                    &tx,
                    GEMINI_DATA_SOURCE,
                    &parsed_entries[it.item_idx].legacy_alias_base,
                    &consumed_legacy_aliases,
                    &claimed_dedup_ids,
                )?
            {
                any_unclaimed_legacy_alias = true;
                break;
            }
        }
        let has_unclaimed_archived = !unclaimed_bounds.is_empty()
            || !archived_fb_probe.is_empty()
            || !archived_linked_owners.is_empty()
            || any_unclaimed_legacy_alias;

        let unmatched_linked: Vec<&(String, u32, u32, u32)> = linked_live_owners
            .iter()
            .filter(|(oid, ..)| !used_linked_owners.contains(oid))
            .collect();
        let unmatched_live_count = all_live
            .iter()
            .filter(|(id, ..)| !used_live.contains(id))
            .count();

        let items_for_fallback_pool: Vec<FallbackGroupItem> =
            if !unmatched_linked.is_empty() && rem_items.iter().any(|it| !it.has_entry_id) {
                let (rem_stable, rem_idless): (Vec<_>, Vec<_>) =
                    rem_items.into_iter().partition(|it| it.has_entry_id);
                if rem_idless.len() == 1
                    && unmatched_linked.len() == 1
                    && unmatched_live_count == 0
                    && !has_unclaimed_archived
                {
                    let owner_id = unmatched_linked[0].0.clone();
                    claimed_dedup_ids.insert(owner_id.clone());
                    for linked_old in
                        list_linked_dedup_aliases_on_conn(&tx, GEMINI_DATA_SOURCE, &owner_id)?
                    {
                        claimed_dedup_ids.insert(linked_old.clone());
                        retired_occupied_ids.insert(linked_old);
                    }
                    entry_plans.insert(
                        rem_idless[0].item_idx,
                        GeminiEntryPlan::BindLiveLinkedOwner(owner_id),
                    );
                } else {
                    for it in rem_idless {
                        entry_plans.insert(it.item_idx, GeminiEntryPlan::Ambiguous);
                    }
                }
                rem_stable
            } else {
                rem_items
            };

        let mut arch_occupied_ids: HashSet<String> = archived_fb_probe
            .iter()
            .map(|(id, ..)| id.clone())
            .collect();
        for (id, _) in &unclaimed_bounds {
            arch_occupied_ids.insert(id.clone());
        }
        let group_assigned = finish_joint_fallback_group(
            &items_for_fallback_pool,
            &all_live,
            &used_live,
            &[
                &retired_occupied_ids,
                &claimed_dedup_ids,
                &arch_occupied_ids,
                &reserved_pending_ids,
            ],
            has_unclaimed_archived,
            |r| format!("{base_key}#{r}"),
        );
        for (idx, outcome) in group_assigned {
            match outcome {
                JointFallbackOutcome::BindLive(live_id) => {
                    claimed_live_fallback_ids.insert(live_id.clone());
                    for linked_old in
                        list_linked_dedup_aliases_on_conn(&tx, GEMINI_DATA_SOURCE, &live_id)?
                    {
                        claimed_dedup_ids.insert(linked_old.clone());
                        retired_occupied_ids.insert(linked_old);
                    }
                    entry_plans.insert(idx, GeminiEntryPlan::BindLiveFallback(live_id));
                }
                JointFallbackOutcome::UnboundFresh(fresh_id) => {
                    if parsed_entries[idx].stable_request_id.is_none() {
                        reserved_pending_ids.insert(fresh_id.clone());
                        unbound_fresh_ids.insert(idx, fresh_id);
                    }
                }
                JointFallbackOutcome::Ambiguous => {
                    entry_plans.insert(idx, GeminiEntryPlan::Ambiguous);
                }
            }
        }
    }

    // Phase 1b（P1 #9 & Pass-12 P1 #3）：联合桥接升级前旧版存活行 `gemini_session:<sid>:unknown`——
    // 严格排除已在 Phase 0 认领或已在账本中登记为稳定主键（如字面 `id == "unknown"`，`has_entry_id = 1`）的当前消息。
    let legacy_unknown_id = format!("gemini_session:{session_id_str}:unknown");
    let legacy_unknown_row: Option<(i64, u32, u32, u32)> = if claimed_dedup_ids
        .contains(&legacy_unknown_id)
        || claimed_live_fallback_ids.contains(&legacy_unknown_id)
    {
        None
    } else {
        tx.prepare_cached(
            "SELECT l.created_at, l.input_tokens, l.output_tokens, l.cache_read_tokens
             FROM proxy_request_logs l
             WHERE l.request_id = ?1
               AND l.data_source = 'gemini_session'
               AND NOT EXISTS (
                   SELECT 1 FROM session_usage_dedup d
                   WHERE d.data_source = 'gemini_session'
                     AND d.request_id = l.request_id
                     AND d.has_entry_id = 1
               )",
        )?
        .query_row([&legacy_unknown_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()
        .map_err(|e| AppError::Database(format!("查询 Gemini 旧版回退行失败: {e}")))?
    };
    if let Some((leg_ts, leg_in, leg_out, leg_cr)) = legacy_unknown_row {
        let eligible: Vec<usize> = parsed_entries
            .iter()
            .enumerate()
            .filter(|(idx, e)| {
                !entry_plans.contains_key(idx) && e.created_at == leg_ts && !e.partial_zero
            })
            .map(|(idx, _)| idx)
            .collect();
        if !eligible.is_empty() {
            let exact: Vec<usize> = eligible
                .iter()
                .copied()
                .filter(|&idx| {
                    let e = &parsed_entries[idx];
                    e.tokens.input == leg_in
                        && e.merged_output == leg_out
                        && e.tokens.cached == leg_cr
                })
                .collect();
            if exact.len() == 1 {
                entry_plans.insert(exact[0], GeminiEntryPlan::BindLegacyUnknown);
            } else if exact.len() > 1 {
                let idless_exact: Vec<usize> = exact
                    .iter()
                    .copied()
                    .filter(|&idx| parsed_entries[idx].message_id.is_none())
                    .collect();
                if idless_exact.len() == 1 {
                    entry_plans.insert(idless_exact[0], GeminiEntryPlan::BindLegacyUnknown);
                } else {
                    for idx in exact {
                        entry_plans.insert(idx, GeminiEntryPlan::Ambiguous);
                    }
                }
            } else if eligible.len() == 1 {
                entry_plans.insert(eligible[0], GeminiEntryPlan::BindLegacyUnknown);
            } else {
                for idx in eligible {
                    entry_plans.insert(idx, GeminiEntryPlan::Ambiguous);
                }
            }
        }
    }

    // Phase 2（P1 #4 & Pass-14 P1 #3/#4/#5）：按 `base_key` 联合核对剩余非精确 `prune_bound` 修正、
    // 已归档关联稳定所有者（仅面向无 ID 候选）与 `has_entry_id = 0` 归档回退组。
    for (base_key, indices) in &base_key_groups {
        let ranked_alias_prefix = format!("{base_key}#");
        let bound_prefix = format!("gemini_session_prune_bound:{base_key}:");
        let unclaimed_bounds = list_unclaimed_prune_bound_dedup_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            &bound_prefix,
            &claimed_dedup_ids,
        )?;
        if !unclaimed_bounds.is_empty() {
            let rem_items: Vec<usize> = indices
                .iter()
                .copied()
                .filter(|idx| !entry_plans.contains_key(idx))
                .collect();
            if !rem_items.is_empty() {
                if rem_items.len() == 1 && unclaimed_bounds.len() == 1 {
                    let idx = rem_items[0];
                    let e = &parsed_entries[idx];
                    let (leg_req_id, old_sem) = &unclaimed_bounds[0];
                    if let Some(ref stable_id) = e.stable_request_id {
                        let ranked_base_prefix = format!("{base_key}#");
                        let rev_fb_alias = if leg_req_id == base_key
                            || matches_ranked_dedup_key(leg_req_id, &ranked_base_prefix, &[""])
                        {
                            leg_req_id.clone()
                        } else {
                            allocate_free_fallback_alias_on_conn(
                                &tx,
                                GEMINI_DATA_SOURCE,
                                base_key,
                                |r| format!("{base_key}#{r}"),
                                &[
                                    &retired_occupied_ids,
                                    &claimed_dedup_ids,
                                    &claimed_live_fallback_ids,
                                    &reserved_pending_ids,
                                ],
                            )?
                        };
                        promote_prune_bound_to_stable_on_conn(
                            &tx,
                            GEMINI_DATA_SOURCE,
                            leg_req_id,
                            old_sem,
                            stable_id,
                            &e.stable_semantic_id,
                            Some(&rev_fb_alias),
                            (e.tokens.input, e.merged_output, e.tokens.cached),
                            &mut claimed_dedup_ids,
                        )?;
                        retired_occupied_ids.insert(rev_fb_alias);
                    } else {
                        let new_bound_sem = format!(
                            "gemini_session_prune_bound:{base_key}:{}:{}:{}",
                            e.tokens.input, e.merged_output, e.tokens.cached
                        );
                        update_prune_bound_semantic_on_conn(
                            &tx,
                            GEMINI_DATA_SOURCE,
                            leg_req_id,
                            old_sem,
                            &new_bound_sem,
                            &mut claimed_dedup_ids,
                        )?;
                    }
                    entry_plans.insert(
                        idx,
                        GeminiEntryPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                } else {
                    for idx in rem_items {
                        entry_plans.insert(idx, GeminiEntryPlan::Ambiguous);
                    }
                }
            }
        }

        // 2a-linked) 无 ID 回滚候选与剩余已归档关联稳定所有者全组对账（包括旧别名曾为 `base#1` 的偏移情形：Pass-14 P1 #4/#5）
        let (rem_arch_linked, _) = load_unclaimed_archived_linked_owners_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            None,
            base_key,
            None,
            &ranked_alias_prefix,
            &[""],
            &claimed_dedup_ids,
        )?;
        if !rem_arch_linked.is_empty() {
            let rem_idless: Vec<usize> = indices
                .iter()
                .copied()
                .filter(|idx| {
                    !entry_plans.contains_key(idx) && parsed_entries[*idx].message_id.is_none()
                })
                .collect();
            let pre_fb = list_unclaimed_archived_fallback_dedup_on_conn(
                &tx,
                GEMINI_DATA_SOURCE,
                base_key,
                &ranked_alias_prefix,
                "",
                &claimed_dedup_ids,
            )?;
            if !rem_idless.is_empty() {
                let all_counterless = rem_arch_linked.iter().all(|o| o.counters.is_none());
                if pre_fb.is_empty()
                    && ((rem_idless.len() == 1 && rem_arch_linked.len() == 1)
                        || (all_counterless && rem_idless.len() == rem_arch_linked.len()))
                {
                    for (&idx, owner) in rem_idless.iter().zip(rem_arch_linked.iter()) {
                        claim_archived_linked_owner_on_conn(
                            &tx,
                            GEMINI_DATA_SOURCE,
                            owner,
                            &mut claimed_dedup_ids,
                            &mut retired_occupied_ids,
                        )?;
                        entry_plans.insert(
                            idx,
                            GeminiEntryPlan::ArchivedFallbackSkip { promote_from: None },
                        );
                    }
                } else {
                    for idx in rem_idless {
                        entry_plans.insert(idx, GeminiEntryPlan::Ambiguous);
                    }
                }
            }
        }

        // 2b) 联合核对 `has_entry_id = 0` 归档回退账本组（优先按剪枝保存的 `\x1f<in>:<out>:<cr>` 精确计数配对）
        let pre_unbound: Vec<usize> = indices
            .iter()
            .copied()
            .filter(|idx| !entry_plans.contains_key(idx))
            .collect();
        if pre_unbound.is_empty() {
            continue;
        }
        let mut archived_fb = list_unclaimed_archived_fallback_dedup_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            base_key,
            &ranked_alias_prefix,
            "",
            &claimed_dedup_ids,
        )?;
        if !archived_fb.is_empty() && archived_fb.iter().any(|(_, _, c)| c.is_some()) {
            let mut by_tuple: BTreeMap<(u32, u32, u32), Vec<usize>> = BTreeMap::new();
            for &idx in &pre_unbound {
                let e = &parsed_entries[idx];
                by_tuple
                    .entry((e.tokens.input, e.merged_output, e.tokens.cached))
                    .or_default()
                    .push(idx);
            }
            for (tuple, tuple_indices) in by_tuple {
                let matching_arch: Vec<usize> = archived_fb
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, _, c))| *c == Some(tuple))
                    .map(|(i, _)| i)
                    .collect();
                if matching_arch.is_empty() {
                    continue;
                }
                let has_competing_stable = tuple_indices.len() > matching_arch.len()
                    && tuple_indices
                        .iter()
                        .any(|&i| parsed_entries[i].message_id.is_some());
                if has_competing_stable {
                    for idx in tuple_indices {
                        entry_plans.insert(idx, GeminiEntryPlan::Ambiguous);
                    }
                    for &arch_pos in matching_arch.iter().rev() {
                        let (old_id, _, _) = archived_fb.remove(arch_pos);
                        claimed_dedup_ids.insert(old_id);
                    }
                } else {
                    let take_n = tuple_indices.len().min(matching_arch.len());
                    let mut chosen_arch_ids: Vec<String> = Vec::with_capacity(take_n);
                    for &arch_pos in matching_arch.iter().take(take_n).rev() {
                        let (old_id, _, _) = archived_fb.remove(arch_pos);
                        chosen_arch_ids.push(old_id);
                    }
                    chosen_arch_ids.reverse();
                    for (&idx, old_dedup_id) in
                        tuple_indices.iter().take(take_n).zip(chosen_arch_ids)
                    {
                        claimed_dedup_ids.insert(old_dedup_id.clone());
                        entry_plans.insert(
                            idx,
                            GeminiEntryPlan::ArchivedFallbackSkip {
                                promote_from: parsed_entries[idx].message_id.map(|_| old_dedup_id),
                            },
                        );
                    }
                }
            }
        }

        let still_unbound: Vec<usize> = indices
            .iter()
            .copied()
            .filter(|idx| !entry_plans.contains_key(idx))
            .collect();
        if still_unbound.is_empty() {
            continue;
        }
        if archived_fb.is_empty() {
            if still_unbound.len() == 1 && parsed_entries[still_unbound[0]].message_id.is_none() {
                let idx = still_unbound[0];
                let fresh_id = unbound_fresh_ids
                    .get(&idx)
                    .cloned()
                    .unwrap_or_else(|| parsed_entries[idx].positional_semantic_id.clone());
                if try_claim_exact_archived_dedup_on_conn(
                    &tx,
                    GEMINI_DATA_SOURCE,
                    &fresh_id,
                    &mut claimed_dedup_ids,
                )? {
                    entry_plans.insert(
                        idx,
                        GeminiEntryPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                    continue;
                }
            }
        } else if still_unbound.len() == 1 && archived_fb.len() == 1 {
            let idx = still_unbound[0];
            let old_dedup_id = archived_fb[0].0.clone();
            claimed_dedup_ids.insert(old_dedup_id.clone());
            entry_plans.insert(
                idx,
                GeminiEntryPlan::ArchivedFallbackSkip {
                    promote_from: parsed_entries[idx].message_id.map(|_| old_dedup_id),
                },
            );
            continue;
        } else if still_unbound
            .iter()
            .all(|&idx| parsed_entries[idx].message_id.is_none())
            && still_unbound.len() <= archived_fb.len()
        {
            for (&idx, (old_dedup_id, ..)) in still_unbound.iter().zip(archived_fb.iter()) {
                claimed_dedup_ids.insert(old_dedup_id.clone());
                entry_plans.insert(
                    idx,
                    GeminiEntryPlan::ArchivedFallbackSkip { promote_from: None },
                );
            }
            continue;
        } else {
            for idx in still_unbound {
                entry_plans.insert(idx, GeminiEntryPlan::Ambiguous);
            }
            continue;
        }
    }

    // 在进入 Phase 3 写库前预先统计各需要核验/记录歧义的 `base_key` 仍悬空未被认领的既有存活/归档槽位数，
    // 常规 0 歧义且无历史待核验歧义的碰撞组直接跳过数据库统计（Pass-11 P2 #6 & Pass-16 P2 #9）。
    let active_ambiguity_groups = if prior_has_group_ambiguity {
        list_active_ambiguity_groups_for_target_on_conn(
            &tx,
            GEMINI_AMBIGUITY_SOURCE,
            &file_path_str,
            None,
        )?
    } else {
        HashSet::new()
    };
    let mut unclaimed_slots_by_base_key: HashMap<String, usize> = HashMap::new();
    for (base_key, indices) in &base_key_groups {
        let group_has_current_ambig = indices
            .iter()
            .any(|idx| matches!(entry_plans.get(idx), Some(GeminiEntryPlan::Ambiguous)));
        if !group_has_current_ambig && !active_ambiguity_groups.contains(base_key) {
            continue;
        }
        let ranked_alias_prefix = format!("{base_key}#");
        let ranked_alias_upper = binary_prefix_upper_bound(&ranked_alias_prefix);
        let live_fb_ids: Vec<String> = {
            let mut stmt = tx.prepare_cached(
                "SELECT request_id FROM proxy_request_logs
                 WHERE data_source = 'gemini_session'
                   AND (request_id = ?1 OR (request_id >= ?2 AND request_id < ?3))",
            )?;
            let mapped = stmt
                .query_map(
                    rusqlite::params![base_key, &ranked_alias_prefix, &ranked_alias_upper],
                    |r| r.get(0),
                )?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| {
                    AppError::Database(format!("统计 Gemini 未认领存活回退槽位失败: {e}"))
                })?;
            mapped
        };
        let unclaimed_live_fb = live_fb_ids
            .iter()
            .filter(|id| {
                !claimed_live_fallback_ids.contains(*id) && !claimed_dedup_ids.contains(*id)
            })
            .count();
        let (unclaimed_linked, _) = load_unclaimed_linked_live_owners_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            None,
            base_key,
            None,
            &ranked_alias_prefix,
            &[""],
            &claimed_dedup_ids,
        )?;
        let (unclaimed_arch_linked, _) = load_unclaimed_archived_linked_owners_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            None,
            base_key,
            None,
            &ranked_alias_prefix,
            &[""],
            &claimed_dedup_ids,
        )?;
        let bound_prefix = format!("gemini_session_prune_bound:{base_key}:");
        let unclaimed_bounds = list_unclaimed_prune_bound_dedup_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            &bound_prefix,
            &claimed_dedup_ids,
        )?;
        let unclaimed_arch_fb = list_unclaimed_archived_fallback_dedup_on_conn(
            &tx,
            GEMINI_DATA_SOURCE,
            base_key,
            &ranked_alias_prefix,
            "",
            &claimed_dedup_ids,
        )?;
        let mut legacy_prefixes: HashSet<&str> = HashSet::new();
        for &idx in indices {
            legacy_prefixes.insert(parsed_entries[idx].legacy_alias_base.as_str());
        }
        let mut unclaimed_legacy = 0usize;
        for alias_base in legacy_prefixes {
            if has_unclaimed_legacy_prune_alias_on_conn(
                &tx,
                GEMINI_DATA_SOURCE,
                alias_base,
                &consumed_legacy_aliases,
                &claimed_dedup_ids,
            )? {
                unclaimed_legacy += 1;
            }
        }
        unclaimed_slots_by_base_key.insert(
            base_key.clone(),
            unclaimed_live_fb
                + unclaimed_linked.len()
                + unclaimed_arch_linked.len()
                + unclaimed_bounds.len()
                + unclaimed_arch_fb.len()
                + unclaimed_legacy,
        );
    }

    // 其余仍未分配的条目作为净新条目进入 Phase 3 执行
    for (entry_idx, entry) in parsed_entries.iter().enumerate() {
        if entry_plans.contains_key(&entry_idx) {
            continue;
        }
        let (request_id, semantic_id) = match &entry.stable_request_id {
            Some(stable_id) => (stable_id.clone(), entry.stable_semantic_id.clone()),
            None => {
                let fresh = unbound_fresh_ids
                    .get(&entry_idx)
                    .cloned()
                    .unwrap_or_else(|| entry.positional_semantic_id.clone());
                (fresh.clone(), fresh)
            }
        };
        reserved_pending_ids.insert(request_id.clone());
        entry_plans.insert(
            entry_idx,
            GeminiEntryPlan::ProceedFresh {
                request_id,
                semantic_id,
            },
        );
    }
    for (idx, plan) in &entry_plans {
        match plan {
            GeminiEntryPlan::ExactLiveStable => {
                if let Some(ref sid) = parsed_entries[*idx].stable_request_id {
                    reserved_pending_ids.insert(sid.clone());
                }
            }
            GeminiEntryPlan::BindLiveFallback(live_id) => {
                reserved_pending_ids.insert(live_id.clone());
                if let Some(ref sid) = parsed_entries[*idx].stable_request_id {
                    reserved_pending_ids.insert(sid.clone());
                }
            }
            GeminiEntryPlan::BindLiveLinkedOwner(owner_id) => {
                reserved_pending_ids.insert(owner_id.clone());
            }
            GeminiEntryPlan::BindLegacyUnknown => {
                reserved_pending_ids.insert(legacy_unknown_id.clone());
                if let Some(ref sid) = parsed_entries[*idx].stable_request_id {
                    reserved_pending_ids.insert(sid.clone());
                } else if let Some(fresh) = unbound_fresh_ids.get(idx) {
                    reserved_pending_ids.insert(fresh.clone());
                } else {
                    reserved_pending_ids
                        .insert(parsed_entries[*idx].positional_semantic_id.clone());
                }
            }
            GeminiEntryPlan::ProceedFresh { request_id, .. } => {
                reserved_pending_ids.insert(request_id.clone());
            }
            _ => {}
        }
    }

    // Phase 3：按已确定的无冲突计划执行写库
    let mut primary_dispositions: HashMap<usize, PrimaryStableDisposition> = HashMap::new();
    for (entry_idx, entry) in parsed_entries.iter().enumerate() {
        let Some(plan) = entry_plans.get(&entry_idx) else {
            continue;
        };
        let (request_id, semantic_id, pre_bound_migrate_from) = match plan {
            GeminiEntryPlan::AlreadyArchivedExact => {
                primary_dispositions.insert(entry_idx, PrimaryStableDisposition::Skipped);
                result.skipped += 1;
                continue;
            }
            GeminiEntryPlan::ArchivedFallbackSkip { promote_from } => {
                if let (Some(old_id), Some(stable_id)) = (promote_from, &entry.stable_request_id) {
                    promote_fallback_dedup_to_stable_on_conn(
                        &tx,
                        GEMINI_DATA_SOURCE,
                        old_id,
                        stable_id,
                        &entry.stable_semantic_id,
                        (entry.tokens.input, entry.merged_output, entry.tokens.cached),
                    )?;
                }
                primary_dispositions.insert(entry_idx, PrimaryStableDisposition::Skipped);
                result.skipped += 1;
                continue;
            }
            GeminiEntryPlan::Ambiguous => {
                primary_dispositions.insert(entry_idx, PrimaryStableDisposition::Ambiguous);
                result.skipped += 1;
                ambiguous_collision_skipped += 1;
                continue;
            }
            GeminiEntryPlan::DuplicateStableOf(primary_idx) => {
                match primary_dispositions
                    .get(primary_idx)
                    .copied()
                    .unwrap_or(PrimaryStableDisposition::Skipped)
                {
                    PrimaryStableDisposition::Skipped
                    | PrimaryStableDisposition::UnmatchedPartial => {
                        result.skipped += 1;
                        continue;
                    }
                    PrimaryStableDisposition::Ambiguous => {
                        result.skipped += 1;
                        ambiguous_collision_skipped += 1;
                        continue;
                    }
                    PrimaryStableDisposition::UnverifiedLegacy => {
                        result.skipped += 1;
                        unverified_legacy_skipped += 1;
                        continue;
                    }
                    PrimaryStableDisposition::LiveReady => {
                        // 主记录已在入Phase前合并了全部同稳定ID副本的最强测量并完成落库，重复副本直接幂等跳过。
                        result.skipped += 1;
                        continue;
                    }
                }
            }
            GeminiEntryPlan::ExactLiveStable => (
                entry.stable_request_id.clone().unwrap_or_default(),
                entry.stable_semantic_id.clone(),
                None,
            ),
            GeminiEntryPlan::BindLiveFallback(live_id) => match &entry.stable_request_id {
                Some(stable_id) => (
                    stable_id.clone(),
                    entry.stable_semantic_id.clone(),
                    Some(live_id.as_str()),
                ),
                None => (live_id.clone(), live_id.clone(), None),
            },
            GeminiEntryPlan::BindLiveLinkedOwner(owner_id) => {
                (owner_id.clone(), entry.stable_semantic_id.clone(), None)
            }
            GeminiEntryPlan::BindLegacyUnknown => match &entry.stable_request_id {
                Some(stable_id) => (
                    stable_id.clone(),
                    entry.stable_semantic_id.clone(),
                    Some(legacy_unknown_id.as_str()),
                ),
                None => {
                    let target = unbound_fresh_ids
                        .get(&entry_idx)
                        .cloned()
                        .unwrap_or_else(|| entry.positional_semantic_id.clone());
                    (target.clone(), target, Some(legacy_unknown_id.as_str()))
                }
            },
            GeminiEntryPlan::ProceedFresh {
                request_id,
                semantic_id,
            } => (request_id.clone(), semantic_id.clone(), None),
        };

        let ts_group_unique = entry
            .ts_prefix
            .as_ref()
            .is_some_and(|p| ts_prefix_counts.get(p).copied().unwrap_or(0) == 1);

        if unchanged && !repair_ids.is_some_and(|ids| ids.contains(&request_id)) {
            primary_dispositions.insert(entry_idx, PrimaryStableDisposition::LiveReady);
            continue;
        }
        let write = if unchanged || entry.partial_zero {
            MessageWrite::UpdateOnly
        } else {
            MessageWrite::Upsert
        };

        let effective_has_entry_id =
            entry.message_id.is_some() || matches!(plan, GeminiEntryPlan::BindLiveLinkedOwner(_));

        match insert_gemini_session_entry_on_conn(
            &tx,
            &request_id,
            &semantic_id,
            pre_bound_migrate_from,
            entry.ts_prefix.as_deref(),
            ts_group_unique,
            &entry.tokens,
            entry.model,
            session_id.as_deref(),
            entry.timestamp,
            write,
            effective_has_entry_id,
            legacy_boundary,
            &mut claimed_live_fallback_ids,
            &mut claimed_dedup_ids,
        ) {
            Ok(GeminiInsertOutcome::InsertedNew | GeminiInsertOutcome::UpdatedExisting) => {
                // Pass-16 P1 #3：当旧版存活无账本行（如 `gemini_session:<sid>:unknown`）或内容增长前的旧草稿行直接迁移至稳定 ID 时，
                // 若当前碰撞组尚未拥有指向该稳定目标的规范回退别名，必须同步分配并链接一个避开全部待写键的规范反向别名，
                // 同时在目标账本行写入计数器，确保后续无 ID 回滚（无论存活或剪枝后）都能找到该稳定所有者！
                if entry.message_id.is_some()
                    && (matches!(plan, GeminiEntryPlan::BindLegacyUnknown)
                        || pre_bound_migrate_from.is_none())
                {
                    // Pass-17 P1 #1：必须基于未分阶的碰撞组根键 `entry.base_key` 识别与分配规范反向别名，
                    // 绝不得从已带 `#1` 分阶的位置键 `positional_semantic_id` 派生出 `base#1#1` 嵌套非法键！
                    let base_fb = &entry.base_key;
                    let ranked_fb_prefix = format!("{base_fb}#");
                    let linked_aliases =
                        list_linked_dedup_aliases_on_conn(&tx, GEMINI_DATA_SOURCE, &request_id)?;
                    let has_canonical_group_alias = linked_aliases.iter().any(|a| {
                        a == base_fb || matches_ranked_dedup_key(a, &ranked_fb_prefix, &[""])
                    });
                    if !has_canonical_group_alias
                        && (matches!(plan, GeminiEntryPlan::BindLegacyUnknown)
                            || !linked_aliases.is_empty())
                    {
                        let fb_alias = allocate_free_fallback_alias_on_conn(
                            &tx,
                            GEMINI_DATA_SOURCE,
                            base_fb,
                            |r| format!("{base_fb}#{r}"),
                            &[
                                &retired_occupied_ids,
                                &claimed_dedup_ids,
                                &claimed_live_fallback_ids,
                                &reserved_pending_ids,
                            ],
                        )?;
                        let enriched_sem = format!(
                            "{}\x1f{}:{}:{}",
                            strip_dedup_counter_suffix(&semantic_id),
                            entry.tokens.input,
                            entry.merged_output,
                            entry.tokens.cached
                        );
                        link_migrated_dedup_alias_on_conn(
                            &tx,
                            GEMINI_DATA_SOURCE,
                            &fb_alias,
                            &request_id,
                            &enriched_sem,
                            true,
                        )?;
                        claimed_dedup_ids.insert(fb_alias.clone());
                        retired_occupied_ids.insert(fb_alias);
                    }
                }
                primary_dispositions.insert(entry_idx, PrimaryStableDisposition::LiveReady);
                result.imported += 1;
            }
            Ok(GeminiInsertOutcome::SkippedExisting) => {
                primary_dispositions.insert(entry_idx, PrimaryStableDisposition::LiveReady);
                result.skipped += 1;
            }
            Ok(GeminiInsertOutcome::SkippedUnmatched) => {
                primary_dispositions.insert(entry_idx, PrimaryStableDisposition::UnmatchedPartial);
                result.skipped += 1;
            }
            Ok(GeminiInsertOutcome::UnverifiedLegacySkipped) => {
                primary_dispositions.insert(entry_idx, PrimaryStableDisposition::UnverifiedLegacy);
                result.skipped += 1;
                unverified_legacy_skipped += 1;
            }
            Err(error) => return Err(error),
        }
    }

    // Pass-10 P2 #8/#9 & Pass-11 P2 #6：按碰撞组 `base_key` 独立维护待核验歧义账本：
    // - 产生歧义的 `base_key` 记录其争议门槛（总槽位数、真实模型数、稳定 ID 数）至 `GEMINI_AMBIGUITY_SOURCE`；
    // - 仅当该具体 `base_key` 在完整重扫中 0 歧义、无悬空未认领槽位且正面对账规模达到争议门槛时才正面核销，
    //   绝不因整组消失或仅剩幸存兄弟子集而自动洗白。
    let mut still_has_file_ambiguity = prior_has_group_ambiguity;
    if !unchanged {
        let mut reconciled_stable_ids: HashSet<String> = HashSet::new();
        for (idx, entry) in parsed_entries.iter().enumerate() {
            if matches!(
                entry_plans.get(&idx),
                Some(GeminiEntryPlan::DuplicateStableOf(_))
            ) {
                continue;
            }
            if let Some(ref stable_id) = entry.stable_request_id {
                let disp = primary_dispositions
                    .get(&idx)
                    .copied()
                    .unwrap_or(PrimaryStableDisposition::Skipped);
                if !matches!(
                    disp,
                    PrimaryStableDisposition::Ambiguous
                        | PrimaryStableDisposition::UnverifiedLegacy
                        | PrimaryStableDisposition::UnmatchedPartial
                ) {
                    reconciled_stable_ids.insert(stable_id.clone());
                }
            }
        }
        clear_reconciled_disputed_stable_ids_on_conn(
            &tx,
            GEMINI_AMBIGUITY_SOURCE,
            &reconciled_stable_ids,
        )?;

        for (base_key, indices) in &base_key_groups {
            let mut reconciled_non_ambig = 0usize;
            let mut ambig_entries = 0usize;
            let mut primary_real = 0usize;
            let mut primary_stable = 0usize;
            let mut disputed_stable_in_group: Vec<String> = Vec::new();
            for &idx in indices {
                if matches!(
                    entry_plans.get(&idx),
                    Some(GeminiEntryPlan::DuplicateStableOf(_))
                ) {
                    continue;
                }
                let disp = primary_dispositions
                    .get(&idx)
                    .copied()
                    .unwrap_or(PrimaryStableDisposition::Skipped);
                if matches!(entry_plans.get(&idx), Some(GeminiEntryPlan::Ambiguous)) {
                    ambig_entries += 1;
                    if parsed_entries[idx].model != "unknown" {
                        primary_real += 1;
                    }
                    if parsed_entries[idx].message_id.is_some() {
                        primary_stable += 1;
                    }
                    if let Some(ref stable_id) = parsed_entries[idx].stable_request_id {
                        disputed_stable_in_group.push(stable_id.clone());
                    }
                } else if !matches!(
                    disp,
                    PrimaryStableDisposition::UnmatchedPartial
                        | PrimaryStableDisposition::UnverifiedLegacy
                ) {
                    reconciled_non_ambig += 1;
                    if parsed_entries[idx].model != "unknown" {
                        primary_real += 1;
                    }
                    if parsed_entries[idx].message_id.is_some() {
                        primary_stable += 1;
                    }
                }
            }
            let unclaimed_slots = unclaimed_slots_by_base_key
                .get(base_key)
                .copied()
                .unwrap_or(0);
            if ambig_entries > 0 {
                let spec = GroupAmbiguitySpec {
                    required_total: (reconciled_non_ambig + ambig_entries.max(unclaimed_slots))
                        .min(u16::MAX as usize) as u16,
                    required_real: primary_real.min(u16::MAX as usize) as u16,
                    required_stable: primary_stable.min(u16::MAX as usize) as u16,
                };
                record_group_ambiguity_on_conn(
                    &tx,
                    GEMINI_AMBIGUITY_SOURCE,
                    base_key,
                    &file_path_str,
                    spec,
                )?;
                record_disputed_stable_ids_on_conn(
                    &tx,
                    GEMINI_AMBIGUITY_SOURCE,
                    base_key,
                    &file_path_str,
                    &disputed_stable_in_group,
                )?;
            } else {
                let observed = GroupAmbiguitySpec {
                    required_total: reconciled_non_ambig.min(u16::MAX as usize) as u16,
                    required_real: primary_real.min(u16::MAX as usize) as u16,
                    required_stable: primary_stable.min(u16::MAX as usize) as u16,
                };
                try_clear_group_ambiguity_on_conn(
                    &tx,
                    GEMINI_AMBIGUITY_SOURCE,
                    base_key,
                    observed,
                    unclaimed_slots > 0,
                )?;
            }
        }
        still_has_file_ambiguity =
            gemini_file_has_outstanding_ambiguity_on_conn(&tx, &file_path_str)?;
        let (persisted_boundary, persisted_watermark) =
            LegacyPreUpgradeBoundary::persisted_fields_with_ambiguity(
                legacy_boundary,
                unverified_legacy_skipped,
                ambiguous_collision_skipped > 0 || still_has_file_ambiguity,
            );
        let persisted_modified = if ambiguous_collision_skipped > 0 {
            last_modified
        } else {
            file_modified
        };
        update_ledger_sync_state_on_conn(
            &tx,
            &file_path_str,
            persisted_modified,
            gemini_msg_count,
            persisted_boundary,
            persisted_watermark,
        )?;
    }
    tx.commit()
        .map_err(|e| AppError::Database(format!("提交 Gemini 用量导入事务失败: {e}")))?;

    if unverified_legacy_skipped > 0 {
        result.suspected_duplicates = result
            .suspected_duplicates
            .saturating_add(unverified_legacy_skipped);
        result.errors.push(format!(
            "{}: 升级前已归档的历史会话区间缺少逐条身份记录，已跳过 {} 条未核验历史消息以防重复计数",
            file_path.display(),
            unverified_legacy_skipped
        ));
    } else if legacy_boundary.is_some_and(|b| b.has_unresolved)
        || (unchanged && cursor_has_unresolved_warning(prior_cursor))
    {
        result.suspected_duplicates = result.suspected_duplicates.saturating_add(1);
        result.errors.push(format!(
            "{}: 升级前已归档的历史会话区间仍未核验，旧区间已跳过以防重复计数",
            file_path.display()
        ));
    }
    if ambiguous_collision_skipped > 0 {
        result.suspected_duplicates = result
            .suspected_duplicates
            .saturating_add(ambiguous_collision_skipped);
        result.errors.push(format!(
            "{}: 同内容碰撞组缩减且计数变化，无法确定归属，已保留既有记录并跳过 {} 条歧义消息",
            file_path.display(),
            ambiguous_collision_skipped
        ));
    } else if still_has_file_ambiguity {
        result.suspected_duplicates = result.suspected_duplicates.saturating_add(1);
        result.errors.push(format!(
            "{}: 先前碰撞组歧义尚未经原组正面对账消解，待核验状态持续保留",
            file_path.display()
        ));
    }

    Ok(result)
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
#[cfg(test)]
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
    let mut claimed_live_fallback_ids = HashSet::new();
    let mut claimed_dedup_ids = HashSet::new();
    let outcome = insert_gemini_session_entry_on_conn(
        &conn,
        request_id,
        request_id,
        None,
        None,
        false,
        tokens,
        model,
        session_id,
        timestamp,
        write,
        true,
        None,
        &mut claimed_live_fallback_ids,
        &mut claimed_dedup_ids,
    )?;
    Ok(matches!(
        outcome,
        GeminiInsertOutcome::InsertedNew | GeminiInsertOutcome::UpdatedExisting
    ))
}

#[allow(clippy::too_many_arguments)]
fn insert_gemini_session_entry_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    semantic_id: &str,
    pre_bound_migrate_from: Option<&str>,
    ts_fallback_prefix: Option<&str>,
    ts_group_unique: bool,
    tokens: &GeminiTokens,
    model: &str,
    session_id: Option<&str>,
    timestamp: Option<&str>,
    write: MessageWrite,
    has_entry_id: bool,
    legacy_boundary: Option<LegacyPreUpgradeBoundary>,
    claimed_live_fallback_ids: &mut HashSet<String>,
    claimed_dedup_ids: &mut HashSet<String>,
) -> Result<GeminiInsertOutcome, AppError> {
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
    let load_live_row = |id: &str| -> Result<Option<(TokenUsage, Option<bool>)>, AppError> {
        conn.prepare_cached(
            "SELECT input_tokens, output_tokens, cache_read_tokens, input_reported,
                output_reported, cache_read_reported, model, cost_complete FROM proxy_request_logs
             WHERE request_id = ?1 AND data_source = 'gemini_session'",
        )?
        .query_row([id], |row| {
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
        .optional()
        .map_err(|e| AppError::Database(format!("查询 Gemini 会话日志失败: {e}")))
    };

    let mut existing = load_live_row(request_id)?;
    let mut migrated_fallback = false;
    if existing.is_none() && write != MessageWrite::UpdateOnly {
        if let Some(old_id) = pre_bound_migrate_from.filter(|&id| id != request_id) {
            if let Some(old_row) = load_live_row(old_id)? {
                conn.execute(
                    "UPDATE proxy_request_logs SET request_id = ?1
                     WHERE request_id = ?2 AND data_source = 'gemini_session'",
                    rusqlite::params![request_id, old_id],
                )
                .map_err(|e| AppError::Database(format!("迁移 Gemini 回退主键失败: {e}")))?;
                claimed_live_fallback_ids.insert(old_id.to_string());
                link_migrated_dedup_alias_on_conn(
                    conn,
                    GEMINI_DATA_SOURCE,
                    old_id,
                    request_id,
                    semantic_id,
                    has_entry_id,
                )?;
                existing = Some(old_row);
                migrated_fallback = true;
            }
        }
    }

    // 当流式草稿消息在补出稳定 `message_id` 的同时增长内容与 token 计数导致 `content_hash` 变化时
    // （Pass-13 P1 #1 & Pass-14 P1 #9/#10）：
    // - 严格要求非 `UpdateOnly` 且 `has_entry_id == true`；
    // - 同秒存活行唯一性按完整亚秒 `ts_hash` 锚点区分（若同整数秒另一存活行拥有可证实不同的亚秒 `ts_hash`，
    //   绝不误否决当前 `.100Z` 草稿晋升；仅对同一 `ts_hash`、`nots:` 或无亚秒锚点的旧行保持保守否决）。
    if existing.is_none() && write != MessageWrite::UpdateOnly && has_entry_id && ts_group_unique {
        if let Some(prefix) = ts_fallback_prefix {
            let prefix_upper = binary_prefix_upper_bound(prefix);
            let candidates: Vec<String> = {
                let mut stmt = conn.prepare_cached(
                    "SELECT request_id FROM proxy_request_logs
                     WHERE data_source = 'gemini_session'
                       AND request_id >= ?1
                       AND request_id < ?2
                       AND request_id != ?3",
                )?;
                let collected = stmt
                    .query_map(rusqlite::params![prefix, &prefix_upper, request_id], |r| {
                        r.get::<_, String>(0)
                    })?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        AppError::Database(format!("查询 Gemini 时间戳候选行失败: {e}"))
                    })?;
                collected
                    .into_iter()
                    .filter(|cid| !claimed_live_fallback_ids.contains(cid))
                    .collect()
            };
            if candidates.len() == 1 {
                let old_id = &candidates[0];
                let effective_sid = session_id.unwrap_or("unknown");
                let fb_sid_prefix = format!("gemini_session:{effective_sid}:fallback:");
                let fb_nots_prefix = format!("{fb_sid_prefix}nots:");
                let sem_fb_prefix = format!("gemini_session_semantic:{fb_sid_prefix}");
                let sem_same_prefix = format!("gemini_session_semantic:{prefix}");
                let sem_nots_prefix = format!("{sem_fb_prefix}nots:");
                let bound_fb_prefix = format!("gemini_session_prune_bound:{fb_sid_prefix}");
                let bound_same_prefix = format!("gemini_session_prune_bound:{prefix}");
                let bound_nots_prefix = format!("{bound_fb_prefix}nots:");

                let same_sec_siblings: Vec<(String, Option<String>)> = {
                    let mut stmt = conn.prepare_cached(
                        "SELECT l.request_id, d.semantic_id
                         FROM proxy_request_logs l
                         LEFT JOIN session_usage_dedup d
                           ON d.data_source = 'gemini_session'
                          AND d.request_id = l.request_id
                         WHERE l.data_source = 'gemini_session'
                           AND COALESCE(l.session_id, 'unknown') = ?1
                           AND l.created_at = ?2
                           AND l.request_id != ?3
                           AND l.request_id != ?4",
                    )?;
                    let mapped = stmt
                        .query_map(
                            rusqlite::params![effective_sid, created_at, old_id, request_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| {
                            AppError::Database(format!("校验 Gemini 同秒存活唯一性失败: {e}"))
                        })?;
                    mapped
                };
                let other_live_at_ts = same_sec_siblings.iter().any(|(sib_req, sib_sem)| {
                    if sib_req.starts_with(&fb_sid_prefix) {
                        return sib_req.starts_with(prefix) || sib_req.starts_with(&fb_nots_prefix);
                    }
                    let Some(clean_sem) = sib_sem.as_deref().map(strip_dedup_counter_suffix) else {
                        return true;
                    };
                    if clean_sem.starts_with(&sem_fb_prefix) {
                        return clean_sem.starts_with(&sem_same_prefix)
                            || clean_sem.starts_with(&sem_nots_prefix);
                    }
                    if clean_sem.starts_with(&bound_fb_prefix) {
                        return clean_sem.starts_with(&bound_same_prefix)
                            || clean_sem.starts_with(&bound_nots_prefix);
                    }
                    true
                });
                let sid_dedup_prefix = format!("gemini_session:{effective_sid}:");
                let sid_dedup_upper = binary_prefix_upper_bound(&sid_dedup_prefix);
                let sem_prefix_str = format!("gemini_session_semantic:{prefix}");
                let sem_upper_str = binary_prefix_upper_bound(&sem_prefix_str);
                let bound_prefix_str = format!("gemini_session_prune_bound:{prefix}");
                let bound_upper_str = binary_prefix_upper_bound(&bound_prefix_str);
                let other_dedup_for_ts: bool = conn
                    .prepare_cached(
                        "SELECT EXISTS(
                             SELECT 1 FROM session_usage_dedup d
                             WHERE d.data_source = 'gemini_session'
                               AND d.request_id >= ?4
                               AND d.request_id < ?5
                               AND d.request_id != ?3
                               AND NOT (d.has_entry_id = 1 AND d.semantic_id = ?3)
                             UNION ALL
                             SELECT 1 FROM session_usage_dedup d
                             WHERE d.data_source = 'gemini_session'
                               AND d.semantic_id >= ?6
                               AND d.semantic_id < ?7
                               AND d.request_id >= ?1
                               AND d.request_id < ?2
                               AND d.request_id != ?3
                               AND NOT (d.has_entry_id = 1 AND d.semantic_id = ?3)
                             UNION ALL
                             SELECT 1 FROM session_usage_dedup d
                             WHERE d.data_source = 'gemini_session'
                               AND d.semantic_id >= ?8
                               AND d.semantic_id < ?9
                               AND d.request_id >= ?1
                               AND d.request_id < ?2
                               AND d.request_id != ?3
                               AND NOT (d.has_entry_id = 1 AND d.semantic_id = ?3)
                         )",
                    )
                    .and_then(|mut stmt| {
                        stmt.query_row(
                            rusqlite::params![
                                &sid_dedup_prefix,
                                &sid_dedup_upper,
                                old_id,
                                prefix,
                                &prefix_upper,
                                &sem_prefix_str,
                                &sem_upper_str,
                                &bound_prefix_str,
                                &bound_upper_str
                            ],
                            |r| r.get(0),
                        )
                    })
                    .map_err(|e| {
                        AppError::Database(format!("校验 Gemini 同秒账本唯一性失败: {e}"))
                    })?;
                if !other_live_at_ts && !other_dedup_for_ts {
                    if let Some(old_row) = load_live_row(old_id)? {
                        let (ref old_u, _) = old_row;
                        let model_compatible = old_u.model.as_deref() == Some(model)
                            || old_u.model.as_deref() == Some("unknown")
                            || model == "unknown";
                        let monotonic_growth = usage.input_tokens >= old_u.input_tokens
                            && usage.output_tokens >= old_u.output_tokens
                            && usage.cache_read_tokens >= old_u.cache_read_tokens;
                        if model_compatible && monotonic_growth {
                            conn.execute(
                                "UPDATE proxy_request_logs SET request_id = ?1
                                 WHERE request_id = ?2 AND data_source = 'gemini_session'",
                                rusqlite::params![request_id, old_id],
                            )
                            .map_err(|e| {
                                AppError::Database(format!("迁移 Gemini 时间戳锚定行失败: {e}"))
                            })?;
                            claimed_live_fallback_ids.insert(old_id.clone());
                            link_migrated_dedup_alias_on_conn(
                                conn,
                                GEMINI_DATA_SOURCE,
                                old_id,
                                request_id,
                                semantic_id,
                                has_entry_id,
                            )?;
                            existing = Some(old_row);
                            migrated_fallback = true;
                        }
                    }
                }
            }
        }
    }

    let mut model = model;
    if let Some((old, cost_complete)) = &existing {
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
            record_session_usage_dedup_on_conn(
                conn,
                GEMINI_DATA_SOURCE,
                request_id,
                semantic_id,
                has_entry_id,
            )?;
            return Ok(if migrated_fallback {
                GeminiInsertOutcome::UpdatedExisting
            } else {
                GeminiInsertOutcome::SkippedExisting
            });
        }
    } else {
        if write == MessageWrite::UpdateOnly {
            // A partial zero can enrich a known message. A repaired row may have been archived.
            return Ok(GeminiInsertOutcome::SkippedUnmatched);
        }
        if try_claim_exact_archived_dedup_on_conn(
            conn,
            GEMINI_DATA_SOURCE,
            request_id,
            claimed_dedup_ids,
        )? {
            return Ok(GeminiInsertOutcome::SkippedExisting);
        }
        // 冻结的升级前时间水位：无存活明细与账本身份但同来源当日存在历史日归档 ->
        // 跳过入库防双算、绝不写伪账本键，并向调用方如实报告未核验的升级前历史区间。
        if is_within_legacy_boundary_with_prior_rollup_on_conn(
            conn,
            "gemini",
            "_gemini_session",
            created_at,
            None,
            legacy_boundary,
        )? {
            return Ok(GeminiInsertOutcome::UnverifiedLegacySkipped);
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
        if has_matching_proxy_usage_log(conn, &dedup_key)? {
            record_session_usage_dedup_on_conn(
                conn,
                GEMINI_DATA_SOURCE,
                request_id,
                semantic_id,
                has_entry_id,
            )?;
            return Ok(GeminiInsertOutcome::SkippedExisting);
        }
    }

    // 计算费用
    let pricing = find_gemini_pricing(conn, model);
    let has_pricing = pricing.is_some();
    let cost_complete = is_cost_complete(
        "gemini",
        INPUT_TOKEN_SEMANTICS_LEGACY,
        CostEvidence::from_usage(&usage),
        pricing.as_ref(),
    );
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

    // 使用 UPSERT：新记录插入，已存在记录更新 token 和费用（Gemini 全量重读可能携带更新值）。
    // 当本地定价存在且 token 计数变更时，即使 cost_complete=0（如缺缓存上报），也刷新估算费用，
    // 避免保留旧 token 对应的陈旧金额；定价缺失时则保留既有费用并置 cost_complete=0。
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
            input_cost_usd = CASE WHEN excluded.cost_complete OR model != excluded.model OR (?29 AND (input_tokens != excluded.input_tokens OR output_tokens != excluded.output_tokens OR cache_read_tokens != excluded.cache_read_tokens)) THEN excluded.input_cost_usd ELSE input_cost_usd END,
            output_cost_usd = CASE WHEN excluded.cost_complete OR model != excluded.model OR (?29 AND (input_tokens != excluded.input_tokens OR output_tokens != excluded.output_tokens OR cache_read_tokens != excluded.cache_read_tokens)) THEN excluded.output_cost_usd ELSE output_cost_usd END,
            cache_read_cost_usd = CASE WHEN excluded.cost_complete OR model != excluded.model OR (?29 AND (input_tokens != excluded.input_tokens OR output_tokens != excluded.output_tokens OR cache_read_tokens != excluded.cache_read_tokens)) THEN excluded.cache_read_cost_usd ELSE cache_read_cost_usd END,
            cache_creation_cost_usd = CASE WHEN excluded.cost_complete OR model != excluded.model OR (?29 AND (input_tokens != excluded.input_tokens OR output_tokens != excluded.output_tokens OR cache_read_tokens != excluded.cache_read_tokens)) THEN excluded.cache_creation_cost_usd ELSE cache_creation_cost_usd END,
            total_cost_usd = CASE WHEN excluded.cost_complete OR model != excluded.model OR (?29 AND (input_tokens != excluded.input_tokens OR output_tokens != excluded.output_tokens OR cache_read_tokens != excluded.cache_read_tokens)) THEN excluded.total_cost_usd ELSE total_cost_usd END,
            cost_complete = CASE
                WHEN excluded.cost_complete THEN 1
                WHEN cost_complete = 1
                 AND model = excluded.model
                 AND input_tokens = excluded.input_tokens
                 AND output_tokens = excluded.output_tokens
                 AND cache_read_tokens = excluded.cache_read_tokens
                 AND NOT ?29
                THEN 1
                ELSE 0
            END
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
            cost_complete,
            has_pricing,
        ],
    )
    .map_err(|e| AppError::Database(format!("插入 Gemini 会话日志失败: {e}")))?;

    // changes() > 0 表示新插入或已更新，== 0 表示值完全相同（无实际变更）
    let changed = conn.changes() > 0 || migrated_fallback;
    record_session_usage_dedup_on_conn(
        conn,
        GEMINI_DATA_SOURCE,
        request_id,
        semantic_id,
        has_entry_id,
    )?;
    Ok(if existing.is_some() {
        if changed {
            GeminiInsertOutcome::UpdatedExisting
        } else {
            GeminiInsertOutcome::SkippedExisting
        }
    } else if changed {
        GeminiInsertOutcome::InsertedNew
    } else {
        GeminiInsertOutcome::SkippedUnmatched
    })
}

/// 查找 Gemini 模型定价
fn find_gemini_pricing(conn: &rusqlite::Connection, model_id: &str) -> Option<ModelPricing> {
    find_model_pricing(conn, model_id)
}

#[cfg(test)]
mod tests;
