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
            "{}: 仍有相同内容的用量记录无法区分，已保留原记录，请稍后重新核对",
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
            "INSERT INTO model_pricing (model_id,display_name,input_cost_per_million,output_cost_per_million,cache_read_cost_per_million)
             VALUES ('fixture','Fixture','1','2','1')", [],
        )?;
        let scan = |model: &str, tokens: serde_json::Value| {
            let json = serde_json::json!({"sessionId":"a","messages":[
                {"type":"gemini","id":"m","model":model,"tokens":tokens}
            ]});
            fs::write(&path, json.to_string()).unwrap();
            sync_single_gemini_file(&db, &path, None, None)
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
        let chats = root.path().join("tmp").join("p").join("chats");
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

    #[test]
    fn rollup_and_prune_retouch_does_not_double_count_gemini_session() -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let chats = root.path().join("tmp").join("p1").join("chats");
        fs::create_dir_all(&chats).unwrap();
        let path = chats.join("session-2026-01-01T00-00-abcd1234.json");
        let old_ts = chrono::Utc::now() - chrono::Duration::days(40);
        let payload = serde_json::json!({
            "sessionId": "abcd1234-rollup",
            "messages": [{
                "type": "gemini",
                "id": "msg-1",
                "model": "gemini-2.5-pro",
                "timestamp": old_ts.to_rfc3339(),
                "tokens": { "input": 1000, "output": 200, "cached": 0, "thoughts": 0 }
            }]
        })
        .to_string();
        fs::write(&path, &payload).unwrap();

        let sync1 = sync_gemini_usage_from(&db, root.path())?;
        assert_eq!(sync1.imported, 1);
        let s1 = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (
                s1.total_requests,
                s1.total_input_tokens,
                s1.total_output_tokens
            ),
            (1, 1000, 200)
        );

        assert_eq!(db.rollup_and_prune(30)?, 1);

        // 模拟 30 天归档后用户恢复/触碰旧会话文件（清除游标或推进 mtime），再次全量扫描
        lock_conn!(db.conn).execute("DELETE FROM session_log_sync", [])?;
        let sync2 = sync_gemini_usage_from(&db, root.path())?;
        assert_eq!(sync2.imported, 0, "已归档消息不得再次导入");
        assert_eq!(sync2.skipped, 1);

        let s2 = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (
                s2.total_requests,
                s2.total_input_tokens,
                s2.total_output_tokens
            ),
            (1, 1000, 200)
        );

        assert_eq!(db.rollup_and_prune(30)?, 0);
        let s3 = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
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
    fn legacy_gemini_row_without_dedup_ledger_is_protected_by_rollup() -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let chats = root.path().join("tmp").join("p2").join("chats");
        fs::create_dir_all(&chats).unwrap();
        let path = chats.join("session-2026-01-01T00-00-legacy12.json");
        let old_ts = chrono::Utc::now() - chrono::Duration::days(40);
        let payload = serde_json::json!({
            "sessionId": "legacy12-sess",
            "messages": [{
                "type": "gemini",
                "id": "m-old",
                "model": "gemini-2.5-pro",
                "timestamp": old_ts.to_rfc3339(),
                "tokens": { "input": 800, "output": 100, "cached": 0 }
            }]
        })
        .to_string();
        fs::write(&path, &payload).unwrap();

        assert_eq!(sync_gemini_usage_from(&db, root.path())?.imported, 1);
        // 模拟旧版本导入后 session_usage_dedup 为空的状态
        lock_conn!(db.conn).execute("DELETE FROM session_usage_dedup", [])?;
        assert_eq!(db.rollup_and_prune(30)?, 1);
        lock_conn!(db.conn).execute("DELETE FROM session_log_sync", [])?;

        let sync2 = sync_gemini_usage_from(&db, root.path())?;
        assert_eq!(sync2.imported, 0);
        let s = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (
                s.total_requests,
                s.total_input_tokens,
                s.total_output_tokens
            ),
            (1, 800, 100)
        );
        Ok(())
    }

    #[test]
    fn oversized_gemini_session_file_is_skipped_without_reading() -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("session-huge.json");
        let file = fs::File::create(&path).expect("create sparse file");
        file.set_len(MAX_GEMINI_FILE_BYTES + 1).expect("set_len");
        drop(file);

        let (imported, skipped) = sync_single_gemini_file(&db, &path, None, None)?;
        assert_eq!((imported, skipped), (0, 0));
        Ok(())
    }

    #[test]
    fn gemini_unreported_cache_with_differential_pricing_marks_cost_incomplete(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("session-tier.json");
        lock_conn!(db.conn).execute(
            "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million
             ) VALUES ('gem-tier', 'Gem Tier', '2.0', '8.0', '0.2')",
            [],
        )?;

        let no_cache = serde_json::json!({
            "sessionId": "tier-s",
            "messages": [{
                "type": "gemini",
                "id": "m1",
                "model": "gem-tier",
                "tokens": { "input": 1000, "output": 100 }
            }]
        });
        fs::write(&path, no_cache.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));
        let complete_before: bool = lock_conn!(db.conn).query_row(
            "SELECT cost_complete FROM proxy_request_logs WHERE request_id = 'gemini_session:tier-s:m1'",
            [],
            |r| r.get(0),
        )?;
        assert!(
            !complete_before,
            "缓存未上报且存在价差时 cost_complete 必须为 0"
        );

        let with_cache = serde_json::json!({
            "sessionId": "tier-s",
            "messages": [{
                "type": "gemini",
                "id": "m1",
                "model": "gem-tier",
                "tokens": { "input": 1000, "output": 100, "cached": 0 }
            }]
        });
        fs::write(&path, with_cache.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));
        let complete_after: bool = lock_conn!(db.conn).query_row(
            "SELECT cost_complete FROM proxy_request_logs WHERE request_id = 'gemini_session:tier-s:m1'",
            [],
            |r| r.get(0),
        )?;
        assert!(complete_after, "缓存字段补齐后 cost_complete 应升级为 1");
        Ok(())
    }

    #[test]
    fn upgrade_with_prior_rollup_and_cursor_does_not_replay_pruned_gemini_but_imports_new(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let chats = root.path().join("tmp").join("upg").join("chats");
        fs::create_dir_all(&chats).unwrap();
        let path = chats.join("session-2026-01-01T00-00-upg12345.json");
        let old_dt = chrono::Utc::now() - chrono::Duration::days(40);
        let new_dt = chrono::Utc::now() - chrono::Duration::minutes(5);
        let old_ts = old_dt.timestamp();

        // 构造升级前状态：只有历史日归档 + 旧版同步游标，无明细、无 session_usage_dedup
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
                    cache_read_reported, priced_count, denominator_reported,
                    fresh_input_reported, total_reported, input_token_semantics, total_cost_usd
                 ) VALUES (?1, 'gemini', '_gemini_session', 'gemini-2.5-pro', 'gemini-2.5-pro', 'gemini-2.5-pro',
                           1, 1, 1, 1000, 200, 1, 1, 1, 1, 1, 1, 1, 2, '0.005')",
                [&old_date],
            )?;
            conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, 1, 1, ?2)",
                rusqlite::params![path.to_string_lossy().to_string(), old_ts + 3600],
            )?;
        }

        // 文件被触碰并追加 1 条新消息（保留老消息）
        let payload = serde_json::json!({
            "sessionId": "upg12345-sess",
            "messages": [
                {
                    "type": "gemini",
                    "id": "m-old-pruned",
                    "model": "gemini-2.5-pro",
                    "timestamp": old_dt.to_rfc3339(),
                    "tokens": { "input": 1000, "output": 200, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "id": "m-new-appended",
                    "model": "gemini-2.5-pro",
                    "timestamp": new_dt.to_rfc3339(),
                    "tokens": { "input": 500, "output": 100, "cached": 0 }
                }
            ]
        });
        fs::write(&path, payload.to_string()).unwrap();

        let sync1 = sync_gemini_usage_from(&db, root.path())?;
        assert_eq!(sync1.imported, 1, "仅新追加消息应被导入一次");
        assert_eq!(sync1.skipped, 1, "旧归档消息应被识别并跳过");
        assert_eq!(
            sync1.suspected_duplicates, 1,
            "升级前未核验归档区间须通过 suspected_duplicates 如实暴露"
        );
        assert!(
            !sync1.errors.is_empty(),
            "升级前未核验归档区间须在同步结果中给出明确诊断，不得静默冒充清洁对账"
        );

        // 第二次无变更快速路径扫描（不改动文件也不重置 mtime）：仍须持续暴露未核验状态，
        // 绝不可被 record_source_sync 静默标回 complete！
        let sync1_unchanged = sync_gemini_usage_from(&db, root.path())?;
        assert!(
            !sync1_unchanged.errors.is_empty() && sync1_unchanged.suspected_duplicates > 0,
            "未变更文件的第二次扫描必须继续暴露未核验历史，不得静默返回空成功"
        );
        crate::services::session_usage::record_source_sync(&db, "gemini", &Ok(sync1_unchanged))?;
        let source_status: String = lock_conn!(db.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'gemini'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            source_status, "scan_failed",
            "存在未核验升级前历史时，二次无变更扫描后来源状态不得翻转为 complete"
        );

        let summary = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (
                summary.total_requests,
                summary.total_input_tokens,
                summary.total_output_tokens
            ),
            (2, 1500, 300)
        );

        // 旧消息不得通过聚合推断被永久写入 session_usage_dedup
        let old_ledger_count: i64 = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*) FROM session_usage_dedup WHERE request_id = 'gemini_session:upg12345-sess:m-old-pruned'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            old_ledger_count, 0,
            "仅凭升级前冻结边界跳过的消息不得写入永久正向账本键"
        );

        // 混合遗留 + 账本剪枝回归（Finding #2）：把新消息老化并剪枝进 session_usage_dedup，
        // 随后重触文件再执行第二次 prune -> 冻结边界仍持续保护旧消息，绝不双算！
        lock_conn!(db.conn).execute(
            "UPDATE proxy_request_logs SET created_at = ?1
             WHERE request_id = 'gemini_session:upg12345-sess:m-new-appended'",
            [old_ts + 60],
        )?;
        assert_eq!(db.rollup_and_prune(30)?, 1);

        lock_conn!(db.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [path.to_string_lossy().to_string()],
        )?;
        let sync2 = sync_gemini_usage_from(&db, root.path())?;
        assert_eq!(sync2.imported, 0, "新消息剪枝后重触文件仍不得重放旧消息");
        assert_eq!(sync2.skipped, 2);
        assert_eq!(db.rollup_and_prune(30)?, 0);

        let summary_after = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (
                summary_after.total_requests,
                summary_after.total_input_tokens,
                summary_after.total_output_tokens
            ),
            (2, 1500, 300)
        );
        Ok(())
    }

    #[test]
    fn gemini_idless_messages_stay_distinct_and_handle_later_id_and_model_resolution(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("session-idless.json");
        let old_dt = chrono::Utc::now() - chrono::Duration::days(40);
        let t1 = old_dt.to_rfc3339();
        let t2 = (old_dt + chrono::Duration::seconds(10)).to_rfc3339();

        // 1) 同会话两条不同的无 ID 消息都应入库，归档第一条后不得阻塞第二条
        let doc1 = serde_json::json!({
            "sessionId": "idless-s",
            "messages": [{
                "type": "gemini",
                "timestamp": t1,
                "content": "first answer",
                "tokens": { "input": 100, "output": 20, "cached": 0 }
            }]
        });
        fs::write(&path, doc1.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));

        // 存活无 ID 行补齐真实模型时就地更新，不产生重复行
        let doc1_model = serde_json::json!({
            "sessionId": "idless-s",
            "messages": [{
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": t1,
                "content": "first answer",
                "tokens": { "input": 100, "output": 20, "cached": 0 }
            }]
        });
        fs::write(&path, doc1_model.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));
        let (cnt, model): (i64, String) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), MIN(model) FROM proxy_request_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!((cnt, model.as_str()), (1, "gemini-2.5-pro"));

        // 归档第一条无 ID 消息
        assert_eq!(db.rollup_and_prune(30)?, 1);

        // 2) 第一条已归档消息后来获得稳定 ID + 新增第二条无 ID 消息：
        // 第一条不得重复入库，第二条必须正常导入！
        let doc2 = serde_json::json!({
            "sessionId": "idless-s",
            "messages": [
                {
                    "type": "gemini",
                    "id": "late-id-1",
                    "model": "gemini-2.5-pro",
                    "timestamp": t1,
                    "content": "first answer",
                    "tokens": { "input": 100, "output": 20, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": t2,
                    "content": "second answer",
                    "tokens": { "input": 300, "output": 40, "cached": 0 }
                }
            ]
        });
        fs::write(&path, doc2.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 1));
        let summary = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (
                summary.total_requests,
                summary.total_input_tokens,
                summary.total_output_tokens
            ),
            (2, 400, 60)
        );
        Ok(())
    }

    #[test]
    fn gemini_token_update_refreshes_estimated_cost_while_keeping_cost_incomplete(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("session-p26.json");
        lock_conn!(db.conn).execute(
            "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million
             ) VALUES ('gem-p26', 'Gem P26', '2.0', '8.0', '0.2')",
            [],
        )?;

        let snap1 = serde_json::json!({
            "sessionId": "p26-s",
            "messages": [{
                "type": "gemini",
                "id": "m1",
                "model": "gem-p26",
                "tokens": { "input": 1000, "output": 10 }
            }]
        });
        fs::write(&path, snap1.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));

        let snap2 = serde_json::json!({
            "sessionId": "p26-s",
            "messages": [{
                "type": "gemini",
                "id": "m1",
                "model": "gem-p26",
                "tokens": { "input": 1000, "output": 200 }
            }]
        });
        fs::write(&path, snap2.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));

        let (output, total_cost, complete): (i64, f64, bool) = lock_conn!(db.conn).query_row(
            "SELECT output_tokens, CAST(total_cost_usd AS REAL), cost_complete
             FROM proxy_request_logs WHERE request_id = 'gemini_session:p26-s:m1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(output, 200);
        assert!(
            (total_cost - 0.0036).abs() < 1e-9,
            "expected refreshed estimate 0.0036, got {total_cost}"
        );
        assert!(!complete, "缺缓存上报时 cost_complete 仍须保持 0");
        Ok(())
    }

    #[test]
    fn bounded_utf8_reader_stops_at_max_plus_one_bytes() -> Result<(), AppError> {
        struct CountingReader {
            remaining: usize,
            total_read: usize,
        }
        impl Read for CountingReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.remaining == 0 {
                    return Ok(0);
                }
                let n = buf.len().min(self.remaining);
                for b in &mut buf[..n] {
                    *b = b'a';
                }
                self.remaining -= n;
                self.total_read += n;
                Ok(n)
            }
        }

        let mut reader = CountingReader {
            remaining: 100_000,
            total_read: 0,
        };
        let out = read_bounded_utf8_from_reader(&mut reader, 1024)?;
        assert!(out.is_none());
        assert_eq!(
            reader.total_read, 1025,
            "硬上限读取不得超过 max_bytes + 1 字节"
        );
        Ok(())
    }

    #[test]
    fn gemini_bridges_legacy_unknown_live_row_and_handles_simultaneous_id_and_token_growth(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("session-bridge.json");
        let ts_dt = chrono::Utc::now() - chrono::Duration::hours(2);
        let ts_str = ts_dt.to_rfc3339();
        let ts_secs = ts_dt.timestamp();

        // 1) 存活的旧版 gemini_session:S:unknown 行：重触文件后应就地迁移而不重复成两行
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_reported, output_reported, cache_read_reported,
                    total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
                 ) VALUES ('gemini_session:bridge-s:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                           100, 10, 0, 0, 1, 1, 1, '0.0005', 1, 0, 200, ?1, 'gemini_session', 'bridge-s')",
                [ts_secs],
            )?;
        }
        let doc_no_id = serde_json::json!({
            "sessionId": "bridge-s",
            "messages": [{
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts_str,
                "content": "partial",
                "tokens": { "input": 100, "output": 10, "cached": 0 }
            }]
        });
        fs::write(&path, doc_no_id.to_string()).unwrap();
        let _ = sync_single_gemini_file(&db, &path, None, None)?;

        // 2) 同时增加 tokens (100/10 -> 100/200) 且补出稳定 ID：仍应合并为 1 行！
        let doc_with_id_and_growth = serde_json::json!({
            "sessionId": "bridge-s",
            "messages": [{
                "type": "gemini",
                "id": "late-m1",
                "model": "gemini-2.5-pro",
                "timestamp": ts_str,
                "content": "partial -> final",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        });
        fs::write(&path, doc_with_id_and_growth.to_string()).unwrap();
        let _ = sync_single_gemini_file(&db, &path, None, None)?;

        let (count, req_id, out_tokens): (i64, String, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), MIN(request_id), SUM(output_tokens) FROM proxy_request_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(
            count, 1,
            "旧版 unknown 行与同时变更 ID/token 后必须收敛为 1 行"
        );
        assert_eq!(req_id, "gemini_session:bridge-s:late-m1");
        assert_eq!(out_tokens, 200);

        // 3) Pass 7 P1 #11：同时间戳下并存 1 条旧无 ID 遗留 unknown 行(100/10) 与 1 条全新稳定 ID 兄弟(300/50)，
        //    无关稳定 ID 兄弟绝不得阻断旧无 ID 行桥接 live legacy unknown 行（总计 2 条，而非 3 条）！
        let db_sib = Database::memory()?;
        let path_sib = root.path().join("session-bridge-sib.json");
        lock_conn!(db_sib.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
             ) VALUES ('gemini_session:bridge-sib-s:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                       100, 10, 0, 0, 1, 1, 1, '0.0005', 1, 0, 200, ?1, 'gemini_session', 'bridge-sib-s')",
            [ts_secs],
        )?;
        let doc_with_stable_sib = serde_json::json!({
            "sessionId": "bridge-sib-s",
            "messages": [
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts_str,
                    "content": "legacy turn",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "id": "m-distinct-stable",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts_str,
                    "content": "distinct stable sibling",
                    "tokens": { "input": 300, "output": 50, "cached": 0 }
                }
            ]
        });
        fs::write(&path_sib, doc_with_stable_sib.to_string()).unwrap();
        let _ = sync_single_gemini_file(&db_sib, &path_sib, None, None)?;
        let (sib_cnt, sib_out): (i64, i64) = lock_conn!(db_sib.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'bridge-sib-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (sib_cnt, sib_out),
            (2, 60),
            "同时间戳存在无关稳定 ID 兄弟时仍应桥接旧版 unknown 行，不得残留成 3 行"
        );
        Ok(())
    }

    #[test]
    fn gemini_thoughts_only_missing_output_and_legacy_null_estimate_stay_incomplete(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("session-thoughts.json");
        lock_conn!(db.conn).execute(
            "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million
             ) VALUES ('gem-p13', 'Gem P13', '2.0', '8.0', '0.2')",
            [],
        )?;

        // 1) 仅有 thoughts=50、缺少 output 字段：output_reported=false，不得标为完整计价
        let thoughts_only = serde_json::json!({
            "sessionId": "p13-s",
            "messages": [{
                "type": "gemini",
                "id": "m-thoughts",
                "model": "gem-p13",
                "tokens": { "input": 1000, "cached": 0, "thoughts": 50 }
            }]
        });
        fs::write(&path, thoughts_only.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (1, 0));
        let (out_tok, out_rep, complete): (i64, bool, bool) = lock_conn!(db.conn).query_row(
            "SELECT output_tokens, output_reported, cost_complete FROM proxy_request_logs
             WHERE request_id = 'gemini_session:p13-s:m-thoughts'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(out_tok, 50);
        assert!(!out_rep);
        assert!(
            !complete,
            "缺 output 字段仅含 thoughts 时 cost_complete 必须为 0"
        );

        // 2) 旧版 NULL cost_complete 且带正数估算、缺缓存证据的同数值重扫：不得升为 1，必须降为 0
        lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
             ) VALUES ('gemini_session:p13-s:m-null', '_gemini_session', 'gemini', 'gem-p13', 'gem-p13',
                       1000, 10, 0, 0, 1, 1, 0, '0.002080', NULL, 0, 200, 1700000000, 'gemini_session', 'p13-s')",
            [],
        )?;
        let rescan_null = serde_json::json!({
            "sessionId": "p13-s",
            "messages": [{
                "type": "gemini",
                "id": "m-null",
                "model": "gem-p13",
                "tokens": { "input": 1000, "output": 10 }
            }]
        });
        fs::write(&path, rescan_null.to_string()).unwrap();
        let _ = sync_single_gemini_file(&db, &path, None, None)?;
        let null_complete: Option<bool> = lock_conn!(db.conn).query_row(
            "SELECT cost_complete FROM proxy_request_logs
             WHERE request_id = 'gemini_session:p13-s:m-null'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            null_complete,
            Some(false),
            "历史 NULL 估算行缺缓存证据重扫后必须落为 0，不得升为 1"
        );
        Ok(())
    }

    #[test]
    fn legacy_gemini_unknown_pruned_before_rescan_does_not_double_count() -> Result<(), AppError> {
        // 复现 P1 #2a：旧版 gemini_session:S:unknown 行先被 rollup_and_prune(30) 剪枝，
        // 之后未改动的无 ID 源文件再被重扫，绝不能在新哈希键下重复入账。
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("session-legacy-prune.json");
        let old_dt = chrono::Utc::now() - chrono::Duration::days(40);
        let old_ts = old_dt.timestamp();

        lock_conn!(db.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
             ) VALUES ('gemini_session:legacy-prune-s:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                       400, 80, 0, 0, 1, 1, 1, '0.002', 1, 0, 200, ?1, 'gemini_session', 'legacy-prune-s')",
            [old_ts],
        )?;

        assert_eq!(db.rollup_and_prune(30)?, 1);

        let doc = serde_json::json!({
            "sessionId": "legacy-prune-s",
            "messages": [
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": old_dt.to_rfc3339(),
                    "content": "old answer",
                    "tokens": { "input": 400, "output": 80, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "id": "m-new-stable-same-sec",
                    "model": "gemini-2.5-pro",
                    "timestamp": old_dt.to_rfc3339(),
                    "content": "brand new stable-id answer in same second",
                    "tokens": { "input": 300, "output": 50, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": old_dt.to_rfc3339(),
                    "content": "second distinct idless answer in same second",
                    "tokens": { "input": 200, "output": 30, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": old_dt.to_rfc3339(),
                    "content": "second identical-counts idless answer in same second",
                    "tokens": { "input": 400, "output": 80, "cached": 0 }
                }
            ]
        });
        fs::write(&path, doc.to_string()).unwrap();
        assert_eq!(
            sync_single_gemini_file(&db, &path, None, None)?,
            (3, 1),
            "仅 1 条已剪枝的旧无 ID 400/80 被消费跳过，同秒的新稳定 ID 与新无 ID 消息都必须导入"
        );
        assert_eq!(db.rollup_and_prune(30)?, 3);

        // 二次重扫（文件再触碰）后 4 条消息全部保持稳定，不再新增任何记录
        assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (0, 4));
        assert_eq!(db.rollup_and_prune(30)?, 0);

        let s = db.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (
                s.total_requests,
                s.total_input_tokens,
                s.total_output_tokens
            ),
            (4, 1300, 240)
        );

        // 场景 B（Pass 5 P1 #3）：先剪枝唯一 1 条旧无 ID 400/80 行，首轮仅重放该无 ID 消息（原地 1 对 1 绑定），
        // 随后文件仅给这同一条消息补上稳定 ID -> 必须命中原地绑定的 semantic_id 并跳过，总计仍为 400/80！
        let db_late = Database::memory()?;
        let path_late = root.path().join("session-legacy-prune-late-id.json");
        lock_conn!(db_late.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_reported, output_reported, cache_read_reported,
                total_cost_usd, cost_complete, latency_ms, status_code, created_at, data_source, session_id
             ) VALUES ('gemini_session:legacy-late-s:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                       400, 80, 0, 0, 1, 1, 1, '0.002', 1, 0, 200, ?1, 'gemini_session', 'legacy-late-s')",
            [old_ts],
        )?;
        assert_eq!(db_late.rollup_and_prune(30)?, 1);

        let doc_only_old = serde_json::json!({
            "sessionId": "legacy-late-s",
            "messages": [{
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": old_dt.to_rfc3339(),
                "content": "old unique answer",
                "tokens": { "input": 400, "output": 80, "cached": 0 }
            }]
        });
        fs::write(&path_late, doc_only_old.to_string()).unwrap();
        assert_eq!(
            sync_single_gemini_file(&db_late, &path_late, None, None)?,
            (0, 1)
        );

        let doc_with_late_id = serde_json::json!({
            "sessionId": "legacy-late-s",
            "messages": [{
                "type": "gemini",
                "id": "m-late-arrived-id",
                "model": "gemini-2.5-pro",
                "timestamp": old_dt.to_rfc3339(),
                "content": "old unique answer",
                "tokens": { "input": 400, "output": 80, "cached": 0 }
            }]
        });
        fs::write(&path_late, doc_with_late_id.to_string()).unwrap();
        assert_eq!(
            sync_single_gemini_file(&db_late, &path_late, None, None)?,
            (0, 1),
            "唯一重放绑定后再给同一消息补上稳定 ID，不得绕过旧别名而双算"
        );
        let s_late = db_late.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (
                s_late.total_requests,
                s_late.total_input_tokens,
                s_late.total_output_tokens
            ),
            (1, 400, 80)
        );
        Ok(())
    }

    #[test]
    fn gemini_same_timestamp_distinct_content_prefix_truncation_does_not_collide_or_hijack(
    ) -> Result<(), AppError> {
        // 复现 P1 #2b：同时间戳、不同内容的两条无 ID 消息 A(output=10) 与 B(output=200)；
        // 截断 A 后仅保留 B 并给 B 补出稳定 ID 时，B 必须命中自己的行，不得劫持 A 的行。
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join("session-collision.json");
        let ts = "2026-01-01T12:00:00Z";

        let doc_ab = serde_json::json!({
            "sessionId": "coll-s",
            "messages": [
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "alpha",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "beta",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }
            ]
        });
        fs::write(&path, doc_ab.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path, None, None)?, (2, 0));

        // 截断 A，仅保留 B 并赋予 ID "id-b"：应仅迁移 B，A 保持完整 10 output 不被覆盖
        let doc_b = serde_json::json!({
            "sessionId": "coll-s",
            "messages": [{
                "type": "gemini",
                "id": "id-b",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "beta",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        });
        fs::write(&path, doc_b.to_string()).unwrap();
        let _ = sync_single_gemini_file(&db, &path, None, None)?;

        let (count, sum_out, b_out): (i64, i64, i64) = {
            let conn = lock_conn!(db.conn);
            let total: (i64, i64) = conn.query_row(
                "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let b: i64 = conn.query_row(
                "SELECT output_tokens FROM proxy_request_logs WHERE request_id = 'gemini_session:coll-s:id-b'",
                [],
                |r| r.get(0),
            )?;
            (total.0, total.1, b)
        };
        assert_eq!(count, 2, "A 与 B 各自保留 1 行，不得多算或互相覆盖");
        assert_eq!(sum_out, 210);
        assert_eq!(b_out, 200);

        // 同时间戳且同内容碰撞组（A output=10, B output=200）：截断 A 并给 B 补出 ID，
        // 必须收窄到 B(#1)，绝不劫持 A(rank 0)！
        let path2 = root.path().join("session-same-content-collision.json");
        let doc_same_ab = serde_json::json!({
            "sessionId": "coll-same-s",
            "messages": [
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }
            ]
        });
        fs::write(&path2, doc_same_ab.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path2, None, None)?, (2, 0));

        // 中间态（Finding #4）：截断 A 后仅剩仍无 ID 的 B(200) 先扫描一次，
        // B 必须先在碰撞组中绑定到自身 `#1` 存活行，绝不把 A(10) 覆写成 200（总计须为 210 而非 400）！
        let doc_same_b_idless = serde_json::json!({
            "sessionId": "coll-same-s",
            "messages": [{
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        });
        fs::write(&path2, doc_same_b_idless.to_string()).unwrap();
        let _ = sync_single_gemini_file(&db, &path2, None, None)?;
        let (mid_cnt, mid_sum): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'coll-same-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (mid_cnt, mid_sum),
            (2, 210),
            "无 ID 中间态扫描截断前缀后不得把 B(200) 覆盖到 A(10) 上"
        );

        let doc_same_b = serde_json::json!({
            "sessionId": "coll-same-s",
            "messages": [{
                "type": "gemini",
                "id": "id-same-b",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        });
        fs::write(&path2, doc_same_b.to_string()).unwrap();
        let _ = sync_single_gemini_file(&db, &path2, None, None)?;

        let same_rows: Vec<(String, i64)> = {
            let conn = lock_conn!(db.conn);
            let mut stmt = conn.prepare(
                "SELECT request_id, output_tokens FROM proxy_request_logs
                 WHERE session_id = 'coll-same-s' ORDER BY output_tokens",
            )?;
            let mapped = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            mapped
        };
        assert_eq!(same_rows.len(), 2, "同内容碰撞组截断重键后仍应保留 2 行");
        assert_eq!(same_rows[0].1, 10, "A(output=10) 不得被 B 劫持");
        assert_eq!(
            same_rows[1],
            ("gemini_session:coll-same-s:id-same-b".to_string(), 200)
        );

        // 场景 C（Pass 5 P1 #4）：同时间戳同内容 2 条无 ID 消息保持原序，仅修正 A 的 output 10 -> 11，
        // B 保持 200 -> 全组 2 趟消解先匹配 B(#1)，再把 A(11) 1 对 1 绑定回 rank 0，总计 2 行 211（而非 3 行 221）！
        let path3 = root.path().join("session-same-content-correct.json");
        let doc_corr_init = serde_json::json!({
            "sessionId": "coll-corr-s",
            "messages": [
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }
            ]
        });
        fs::write(&path3, doc_corr_init.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path3, None, None)?, (2, 0));

        let doc_corr_updated = serde_json::json!({
            "sessionId": "coll-corr-s",
            "messages": [
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 11, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }
            ]
        });
        fs::write(&path3, doc_corr_updated.to_string()).unwrap();
        let _ = sync_single_gemini_file(&db, &path3, None, None)?;
        let (corr_cnt, corr_sum): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'coll-corr-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (corr_cnt, corr_sum),
            (2, 211),
            "同内容碰撞组内单条计数修正（10->11）不得分配第 3 行"
        );

        // 场景 D（Pass 6 P1 #4）：同内容碰撞组 [A=10, B=200] 缩减为仅剩改后的 [A=11]（1 个未匹配入参 vs 2 个未匹配存活行），
        // 必须判定为 Ambiguous：保留既有 [10, 200] 两行不动（总计 210，绝非伪造第 3 行变成 221），并上报不确定性！
        let path4 = root.path().join("session-same-content-shrink-ambig.json");
        let doc_shrink_init = serde_json::json!({
            "sessionId": "coll-shrink-s",
            "messages": [
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }
            ]
        });
        fs::write(&path4, doc_shrink_init.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path4, None, None)?, (2, 0));

        let doc_shrink_ambig = serde_json::json!({
            "sessionId": "coll-shrink-s",
            "messages": [{
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 11, "cached": 0 }
            }]
        });
        fs::write(&path4, doc_shrink_ambig.to_string()).unwrap();
        let r_ambig = sync_single_gemini_file_detailed(&db, &path4, None, None)?;
        assert_eq!(r_ambig.imported, 0, "歧义缩减修正绝不可伪造第 3 行");
        assert!(r_ambig.suspected_duplicates >= 1 && !r_ambig.errors.is_empty());
        let (sh_cnt, sh_sum): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'coll-shrink-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (sh_cnt, sh_sum),
            (2, 210),
            "歧义缩减时必须完好保留既有 [10, 200] 两行"
        );

        // 场景 E（Pass 7 P1 #7）：[B=200] -> [A=10, B=200]（库中 SQL 序为 [base=B(200), #1=A(10)]）
        // -> 两项同时修改为 [A=11, B=201]：绝不可按 request_id 字典序拉链错位覆写为 200+201=401，
        // 必须判定为 Ambiguous 保留既有 [200, 10] 两行（210）并上报不确定性！
        let path5 = root.path().join("session-no-zip.json");
        let doc_z1 = serde_json::json!({
            "sessionId": "coll-nozip-s",
            "messages": [{
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        });
        fs::write(&path5, doc_z1.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path5, None, None)?, (1, 0));

        let doc_z2 = serde_json::json!({
            "sessionId": "coll-nozip-s",
            "messages": [
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }
            ]
        });
        fs::write(&path5, doc_z2.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path5, None, None)?, (1, 1));

        let doc_z3 = serde_json::json!({
            "sessionId": "coll-nozip-s",
            "messages": [
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 11, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 201, "cached": 0 }
                }
            ]
        });
        fs::write(&path5, doc_z3.to_string()).unwrap();
        let r_nozip = sync_single_gemini_file_detailed(&db, &path5, None, None)?;
        assert_eq!(r_nozip.imported, 0);
        assert!(r_nozip.suspected_duplicates >= 2 && !r_nozip.errors.is_empty());
        let (nz_cnt, nz_sum): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'coll-nozip-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (nz_cnt, nz_sum),
            (2, 210),
            "两项同时修改时绝不可按 request_id 字典序拉链覆写成 401"
        );

        // 场景 F（Pass 7 P1 #6）：先导入无 ID B=200，再恢复 [A=10(带稳定 ID), B=200(仍无 ID)]，
        // B 已认领存活 rank 0，A 绝不可命中 B 的 rank 0 账本而被吞掉（必须保留 2 行 210）；
        // 以及 [10, 200] 缩减为带新稳定 ID 的 [11] 时必须上报 Ambiguous，而非静默命中 rank 0 账本！
        let path6 = root.path().join("session-claimed-ledger.json");
        let doc_f1 = serde_json::json!({
            "sessionId": "coll-claim-s",
            "messages": [{
                "type": "gemini",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 200, "cached": 0 }
            }]
        });
        fs::write(&path6, doc_f1.to_string()).unwrap();
        assert_eq!(sync_single_gemini_file(&db, &path6, None, None)?, (1, 0));

        let doc_f2 = serde_json::json!({
            "sessionId": "coll-claim-s",
            "messages": [
                {
                    "type": "gemini",
                    "id": "m-new-a-10",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                },
                {
                    "type": "gemini",
                    "model": "gemini-2.5-pro",
                    "timestamp": ts,
                    "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }
            ]
        });
        fs::write(&path6, doc_f2.to_string()).unwrap();
        assert_eq!(
            sync_single_gemini_file(&db, &path6, None, None)?,
            (1, 1),
            "A(带稳定 ID) 不得复用存活兄弟 B 的 rank 0 账本键而被静默吞掉"
        );
        let (f_cnt, f_sum): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'coll-claim-s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!((f_cnt, f_sum), (2, 210));

        // 缩减 [10, 200] 为带新稳定 ID 的 [11] -> 必须上报 Ambiguous
        let doc_shrink_id = serde_json::json!({
            "sessionId": "coll-shrink-s",
            "messages": [{
                "type": "gemini",
                "id": "m-ambig-11",
                "model": "gemini-2.5-pro",
                "timestamp": ts,
                "content": "same",
                "tokens": { "input": 100, "output": 11, "cached": 0 }
            }]
        });
        fs::write(&path4, doc_shrink_id.to_string()).unwrap();
        let r_shrink_id = sync_single_gemini_file_detailed(&db, &path4, None, None)?;
        assert_eq!(r_shrink_id.imported, 0);
        assert!(
            r_shrink_id.suspected_duplicates >= 1 && !r_shrink_id.errors.is_empty(),
            "缩减碰撞组并补出新稳定 ID 发生计数歧义时，必须暴露 Ambiguous 而不得被 rank 0 账本掩盖"
        );
        Ok(())
    }

    #[test]
    fn gemini_pass8_joint_resolution_archived_exact_legacy_bridge_and_missing_file(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let ts = "2026-04-01T12:00:00.500Z";
        let ts_secs = chrono::DateTime::parse_from_rfc3339(ts)
            .unwrap()
            .timestamp();

        // 1) P1 #1（反向 Scenario F）：先导入无 ID B=200，再恢复 [A=10 无 ID, B=200 新稳定 ID] ->
        //    B 优先精确匹配迁移旧行，A 分配新 #1 -> 2 行 210（绝非 400）！
        let p1 = root.path().join("session-p8-1.json");
        fs::write(
            &p1,
            serde_json::json!({
                "sessionId": "p8-rev-f",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p1, None, None)?, (1, 0));
        fs::write(
            &p1,
            serde_json::json!({
                "sessionId": "p8-rev-f",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "b-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p1, None, None)?, (2, 0));
        let (c1, s1): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p8-rev-f'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (c1, s1),
            (2, 210),
            "P1 #1: B=200 须优先迁移旧行，总计 210 而非 400"
        );

        // 2) P1 #2（双稳定 ID 竞争单回退行）：先导入无 ID B=200，再恢复 [A=10 稳定, B=200 稳定] ->
        //    B 精确赢得旧行，A 独立插入 10 -> 2 行 210（绝非 400）！
        let p2 = root.path().join("session-p8-2.json");
        fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p8-two-stable",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p2, None, None)?, (1, 0));
        fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p8-two-stable",
                "messages": [
                    { "type": "gemini", "id": "a-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "b-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p2, None, None)?, (2, 0));
        let (c2, s2): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p8-two-stable'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (c2, s2),
            (2, 210),
            "P1 #2: B=200 须优先赢得旧行，A=10 独立入库得 210"
        );

        // 3) P1 #3（已归档稳定 A 在截断为 [A] 时绝不可迁移存活兄弟 B=200）：
        let p3 = root.path().join("session-p8-3.json");
        let old_ts = "2025-06-15T12:00:00.500Z";
        fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p8-arch-a",
                "messages": [{
                    "type": "gemini", "id": "a-arch", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p3, None, None)?, (1, 0));
        assert!(db.rollup_and_prune(30)? >= 1);
        // 扫描 [A 稳定, B=200 无 ID] -> A 精确归档跳过，B 存活入库
        fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p8-arch-a",
                "messages": [
                    { "type": "gemini", "id": "a-arch", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p3, None, None)?, (1, 1));
        // 截断为仅 [A 稳定] -> Phase 0 必须先结束 A，绝不可把存活 B=200 迁移成 A！
        fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p8-arch-a",
                "messages": [{
                    "type": "gemini", "id": "a-arch", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p3, None, None)?, (0, 1));
        let b_live_out: i64 = lock_conn!(db.conn).query_row(
            "SELECT SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p8-arch-a' AND request_id != 'gemini_session:p8-arch-a:a-arch'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            b_live_out, 200,
            "P1 #3: 存活兄弟 B=200 绝不可被已归档稳定 A 劫持迁移"
        );

        // 4) P1 #4（归档后 Scenario F 与直接双认领）：
        // 4a: B=200 无 ID 剪枝后恢复 [A=10 稳定, B=200 无 ID] -> 上报 Ambiguous（绝非双算 400 或吞掉 A）
        let p4 = root.path().join("session-p8-4a.json");
        fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p8-arch-f",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p4, None, None)?, (1, 0));
        assert!(db.rollup_and_prune(30)? >= 1);
        // 模拟无 `\x1f` 计数器的历史无计数回退归档行
        lock_conn!(db.conn).execute(
            "UPDATE session_usage_dedup SET semantic_id = request_id
             WHERE data_source = 'gemini_session' AND has_entry_id = 0",
            [],
        )?;
        fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p8-arch-f",
                "messages": [
                    { "type": "gemini", "id": "a-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let r4a = sync_single_gemini_file_detailed(&db, &p4, None, None)?;
        assert_eq!(r4a.imported, 0);
        assert!(
            r4a.suspected_duplicates >= 1 && !r4a.errors.is_empty(),
            "P1 #4a: 归档无计数回退组竞争须上报 Ambiguous"
        );

        // 4b: [X 稳定, B 无 ID] 剪枝后重放 [B 无 ID, A 稳定, X 稳定] -> X 精确跳过，A/B 竞争 1 条回退归档 -> Ambiguous，绝不 3 条全静默跳过！
        let p4b = root.path().join("session-p8-4b.json");
        fs::write(
            &p4b,
            serde_json::json!({
                "sessionId": "p8-arch-dbl",
                "messages": [
                    { "type": "gemini", "id": "x-id", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 50, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 60, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p4b, None, None)?, (2, 0));
        assert!(db.rollup_and_prune(30)? >= 2);
        lock_conn!(db.conn).execute(
            "UPDATE session_usage_dedup SET semantic_id = request_id
             WHERE data_source = 'gemini_session' AND has_entry_id = 0",
            [],
        )?;
        fs::write(
            &p4b,
            serde_json::json!({
                "sessionId": "p8-arch-dbl",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 60, "cached": 0 } },
                    { "type": "gemini", "id": "a-new-id", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 70, "cached": 0 } },
                    { "type": "gemini", "id": "x-id", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 50, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let r4b = sync_single_gemini_file_detailed(&db, &p4b, None, None)?;
        assert_eq!(r4b.imported, 0);
        assert!(
            r4b.suspected_duplicates >= 1 && !r4b.errors.is_empty(),
            "P1 #4b: 无 ID B 不得窃取稳定 X 的归档行，3 条竞争 2 条归档绝不可静默全跳过"
        );

        // 5) P1 #9（反向旧版 :unknown 桥接）：种子 legacy unknown=100/200，
        //    扫描 [old=100/200 稳定, new=100/10 无 ID 不同内容] -> old 精确赢得 legacy 行，new 独立入库得 210！
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, cost_multiplier, latency_ms, status_code, created_at,
                    data_source, session_id, input_reported, output_reported, cache_read_reported, cost_complete
                 ) VALUES (
                    'gemini_session:p8-leg-rev:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                    100, 200, 0, 0, '0', '0', '0', '0', '0', '1', 0, 200, ?1,
                    'gemini_session', 'p8-leg-rev', 1, 1, 1, 1
                 )",
                [ts_secs],
            )?;
        }
        let p5 = root.path().join("session-p8-9.json");
        fs::write(
            &p5,
            serde_json::json!({
                "sessionId": "p8-leg-rev",
                "messages": [
                    { "type": "gemini", "id": "old-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "old answer",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "new answer",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p5, None, None)?, (2, 0));
        let (c5, s5): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p8-leg-rev'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (c5, s5),
            (2, 210),
            "P1 #9: 稳定 old=100/200 须优先赢得 legacy unknown 行，得 210 而非 400"
        );

        // 6) P2 #10（缺失未核验文件游标）：持久化负水位文件 X 后删除 X，仅留健康文件 Y ->
        //    `sync_gemini_usage_from` 必须继续暴露未核验告警且来源状态保持 `scan_failed`！
        let gem_root = tempfile::tempdir().expect("gem root");
        let chats_dir = gem_root.path().join("tmp").join("proj").join("chats");
        fs::create_dir_all(&chats_dir).unwrap();
        let missing_x = chats_dir.join("session-2026-01-01T00-00-aaaaaaaa.json");
        let healthy_y = chats_dir.join("session-2026-04-01T12-00-bbbbbbbb.json");
        fs::write(
            &healthy_y,
            serde_json::json!({
                "sessionId": "bbbbbbbb-1111",
                "messages": [{
                    "type": "gemini", "id": "y-1", "model": "gemini-2.5-pro", "timestamp": ts, "content": "ok",
                    "tokens": { "input": 50, "output": 25, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        {
            let conn = lock_conn!(db.conn);
            crate::services::session_usage::update_ledger_sync_state_on_conn(
                &conn,
                &missing_x.to_string_lossy(),
                1000,
                1,
                Some(1),
                -1700000000,
            )?;
        }
        let r_root = sync_gemini_usage_from(&db, gem_root.path())?;
        assert_eq!(r_root.imported, 1, "健康文件 Y 应正常导入");
        assert!(
            r_root.suspected_duplicates >= 1 && !r_root.errors.is_empty(),
            "P2 #10: 已删除的未核验文件 X 必须持续在外部同步结果中上报"
        );
        crate::services::session_usage::record_source_sync(&db, "gemini", &Ok(r_root))?;
        let gem_status: String = lock_conn!(db.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'gemini'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(gem_status, "scan_failed");
        Ok(())
    }

    #[test]
    fn gemini_pass9_live_alias_reservation_repeated_stable_legacy_rename_and_disappearing_ambiguity(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let root = tempfile::tempdir().expect("tempdir");
        let ts = "2026-04-01T12:00:00.500Z";
        let old_ts = "2025-06-15T12:00:00.500Z";
        let ts_secs = chrono::DateTime::parse_from_rfc3339(ts)
            .unwrap()
            .timestamp();

        // 1) P1 #1：无 ID B=200 -> 单独补出稳定 ID B -> 再恢复 [A=10 无 ID, B=200 稳定] ->
        //    B 的退役 base 别名必须被保留，A 分配新 #1 入库得 2 行 210（绝非吞掉 A 成 200）！
        let p1 = root.path().join("session-p9-1.json");
        fs::write(
            &p1,
            serde_json::json!({
                "sessionId": "p9-live-alias",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p1, None, None)?, (1, 0));
        fs::write(
            &p1,
            serde_json::json!({
                "sessionId": "p9-live-alias",
                "messages": [{
                    "type": "gemini", "id": "b-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p1, None, None)?, (1, 0));
        fs::write(
            &p1,
            serde_json::json!({
                "sessionId": "p9-live-alias",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "b-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p1, None, None)?, (1, 1));
        let (c1, s1): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p9-live-alias'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (c1, s1),
            (2, 210),
            "P1 #1: 存活稳定 B 的旧回退别名不得误吞新无 ID A"
        );

        // 2) P1 #2：稳定 ID B=200 剪枝后，同一快照中重复出现两条相同稳定 ID B -> 两条均幂等跳过（200 而非 400）！
        let p2 = root.path().join("session-p9-2.json");
        fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p9-dup-arch",
                "messages": [{
                    "type": "gemini", "id": "b-arch-dup", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p2, None, None)?, (1, 0));
        assert!(db.rollup_and_prune(30)? >= 1);
        fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p9-dup-arch",
                "messages": [
                    { "type": "gemini", "id": "b-arch-dup", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "id": "b-arch-dup", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p2, None, None)?, (0, 2));
        let dup_live: i64 = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE session_id = 'p9-dup-arch'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(dup_live, 0, "P1 #2: 同快照重复已归档稳定 ID 不得双插");

        // 3) P1 #3：旧版存活 `:unknown` 迁移到无 ID 新回退键后，同内容新增带稳定 ID 兄弟 ->
        //    旧 `:unknown` 别名指向存活新键，不得冒充独立归档行吞掉新稳定兄弟（2 行 210）！
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, cost_multiplier, latency_ms, status_code, created_at,
                    data_source, session_id, input_reported, output_reported, cache_read_reported, cost_complete
                 ) VALUES (
                    'gemini_session:p9-leg-alias:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                    100, 200, 0, 0, '0', '0', '0', '0', '0', '1', 0, 200, ?1,
                    'gemini_session', 'p9-leg-alias', 1, 1, 1, 1
                 )",
                [ts_secs],
            )?;
        }
        let p3 = root.path().join("session-p9-3.json");
        fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p9-leg-alias",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p3, None, None)?, (1, 0));
        fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p9-leg-alias",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "id": "new-sib", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db, &p3, None, None)?, (1, 1));
        let (c3, s3): (i64, i64) = lock_conn!(db.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p9-leg-alias'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (c3, s3),
            (2, 210),
            "P1 #3: 已迁移旧 :unknown 别名不得伪装成独立归档行吞掉新稳定兄弟"
        );

        // 4) P2 #8：纯账本时代文件 X 触发碰撞歧义（无升级前边界）后被删除，健康文件 Y 导入 ->
        //    `sync_gemini_usage_from` 必须继续暴露 X 的持久化 -1 碰撞歧义告警，来源状态保持 `scan_failed`！
        let db8 = Database::memory()?;
        let gem_root = tempfile::tempdir().expect("gem root p9");
        let chats_dir = gem_root.path().join("tmp").join("proj").join("chats");
        fs::create_dir_all(&chats_dir).unwrap();
        let file_x = chats_dir.join("session-2025-06-15T12-00-xxxxxxxx.json");
        let file_y = chats_dir.join("session-2026-04-01T12-00-yyyyyyyy.json");
        fs::write(
            &file_x,
            serde_json::json!({
                "sessionId": "xxxxxxxx-1111",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_gemini_usage_from(&db8, gem_root.path())?.imported, 1);
        assert_eq!(db8.rollup_and_prune(30)?, 1);
        lock_conn!(db8.conn).execute(
            "UPDATE session_usage_dedup SET semantic_id = request_id
             WHERE data_source = 'gemini_session' AND has_entry_id = 0",
            [],
        )?;
        lock_conn!(db8.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [file_x.to_string_lossy().to_string()],
        )?;
        // 触发 Pass-8 #4a 歧义（无升级前边界）
        fs::write(
            &file_x,
            serde_json::json!({
                "sessionId": "xxxxxxxx-1111",
                "messages": [
                    { "type": "gemini", "id": "a-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let r_amb = sync_gemini_usage_from(&db8, gem_root.path())?;
        assert!(r_amb.suspected_duplicates >= 1 && !r_amb.errors.is_empty());
        // 删除歧义文件 X，写入健康文件 Y -> 来源状态仍必须为 scan_failed！
        fs::remove_file(&file_x).unwrap();
        fs::write(
            &file_y,
            serde_json::json!({
                "sessionId": "yyyyyyyy-1111",
                "messages": [{
                    "type": "gemini", "id": "y-ok", "model": "gemini-2.5-pro", "timestamp": ts, "content": "ok",
                    "tokens": { "input": 50, "output": 25, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        let r_after_del = sync_gemini_usage_from(&db8, gem_root.path())?;
        assert_eq!(r_after_del.imported, 1);
        assert!(
            r_after_del.suspected_duplicates >= 1 && !r_after_del.errors.is_empty(),
            "P2 #8: 纯账本时代歧义文件消失后仍须持续上报告警"
        );
        crate::services::session_usage::record_source_sync(&db8, "gemini", &Ok(r_after_del))?;
        let status: String = lock_conn!(db8.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'gemini'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(status, "scan_failed");

        // 5) P1 #2b & #4（同快照重复出现晋升无计数归档回退的新稳定 ID，及旧剪枝 `:unknown` 500/80 优先于单例存活修正 500/30）：
        let db4 = Database::memory()?;
        let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
            .unwrap()
            .timestamp();
        {
            let conn = lock_conn!(db4.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, cost_multiplier, latency_ms, status_code, created_at,
                    data_source, session_id, input_reported, output_reported, cache_read_reported, cost_complete
                 ) VALUES (
                    'gemini_session:p9-prune-4:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                    500, 80, 0, 0, '0', '0', '0', '0', '0', '1', 0, 200, ?1,
                    'gemini_session', 'p9-prune-4', 1, 1, 1, 1
                 )",
                [old_ts_secs],
            )?;
        }
        assert_eq!(db4.rollup_and_prune(30)?, 1);
        let p4 = root.path().join("session-p9-4.json");
        fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p9-prune-4",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 500, "output": 80, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 500, "output": 30, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db4, &p4, None, None)?, (1, 1));
        // 截断为仅剩旧无 ID 500/80 -> 必须命中精确 `prune_bound` 500/80，绝不覆盖存活 500/30（总额保持 110 而非 160）！
        fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p9-prune-4",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 500, "output": 80, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db4, &p4, None, None)?, (0, 1));
        let sum4 = db4.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (sum4.total_requests, sum4.total_output_tokens),
            (2, 110),
            "P1 #4: 截断重放旧 500/80 必须优先绑定归档 500/80，绝不覆盖存活 500/30"
        );
        Ok(())
    }

    #[test]
    fn gemini_pass10_live_owner_reverse_replay_partial_zero_dup_and_persistent_group_ambiguity(
    ) -> Result<(), AppError> {
        let root = tempfile::tempdir().expect("tempdir");
        let ts = "2026-04-01T12:00:00.500Z";
        let old_ts = "2025-06-15T12:00:00.500Z";
        let later_ts = "2026-04-02T12:00:00.500Z";

        // 1) P1 #2：无 ID B=200 -> 晋升至存活稳定 B -> 再回滚仅含无 ID B=200（稳定 ID 消失）->
        //    必须顺着退役别名回溯到存活稳定所有者 B，保持 1 行 200（绝非 2 行 400）！
        let db2 = Database::memory()?;
        let p2 = root.path().join("session-p10-2.json");
        fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p10-live-owner",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db2, &p2, None, None)?, (1, 0));
        fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p10-live-owner",
                "messages": [{
                    "type": "gemini", "id": "b-stable", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db2, &p2, None, None)?, (1, 0));
        fs::write(
            &p2,
            serde_json::json!({
                "sessionId": "p10-live-owner",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db2, &p2, None, None)?, (0, 1));
        let (c2, s2): (i64, i64) = lock_conn!(db2.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p10-live-owner'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (c2, s2),
            (1, 200),
            "P1 #2: 稳定所有者消失回滚无 ID 时不得二次插入成 400"
        );

        // 2) P1 #3：同文件内相同稳定 ID 先出现 `partial_zero`（`{"cached":0}`）后出现完整 `100/200` ->
        //    必须导入 1 行 200（绝非被首条 `SkippedUnmatched` 丢弃成 0/0）！
        let db3 = Database::memory()?;
        let p3 = root.path().join("session-p10-3.json");
        fs::write(
            &p3,
            serde_json::json!({
                "sessionId": "p10-partial-dup",
                "messages": [
                    { "type": "gemini", "id": "m-same", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "cached": 0 } },
                    { "type": "gemini", "id": "m-same", "model": "gemini-2.5-pro", "timestamp": ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_single_gemini_file(&db3, &p3, None, None)?, (1, 1));
        let (c3, s3): (i64, i64) = lock_conn!(db3.conn).query_row(
            "SELECT COUNT(*), SUM(output_tokens) FROM proxy_request_logs WHERE session_id = 'p10-partial-dup'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            (c3, s3),
            (1, 200),
            "P1 #3: 前置 partial_zero 副本不得丢弃后续完整计费副本"
        );

        // 3) P2 #8（带干净正向升级前冻结边界的文件触发后续碰撞歧义后被删除）+ P2 #9（原碰撞组被截断替换为无关新消息）：
        let db89 = Database::memory()?;
        let gem_root = tempfile::tempdir().expect("gem root p10");
        let chats_dir = gem_root.path().join("tmp").join("proj").join("chats");
        fs::create_dir_all(&chats_dir).unwrap();
        let file_x = chats_dir.join("session-2025-06-15T12-00-p10xxxxx.json");
        let file_y = chats_dir.join("session-2026-04-02T12-00-p10yyyyy.json");
        let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
            .unwrap()
            .timestamp();

        // 先构造拥有干净正向冻结升级前边界（last_byte_offset=1, last_tail_fingerprint=+wm）且已剪枝 1 条无 ID B=200 的状态
        fs::write(
            &file_x,
            serde_json::json!({
                "sessionId": "p10xxxxx-1111",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_gemini_usage_from(&db89, gem_root.path())?.imported, 1);
        assert_eq!(db89.rollup_and_prune(30)?, 1);
        lock_conn!(db89.conn).execute(
            "UPDATE session_usage_dedup SET semantic_id = request_id
             WHERE data_source = 'gemini_session' AND has_entry_id = 0",
            [],
        )?;
        lock_conn!(db89.conn).execute(
            "UPDATE session_log_sync
             SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
             WHERE file_path = ?2",
            rusqlite::params![old_ts_secs - 3600, file_x.to_string_lossy().to_string()],
        )?;
        // 触发 `old_ts` 碰撞组歧义
        fs::write(
            &file_x,
            serde_json::json!({
                "sessionId": "p10xxxxx-1111",
                "messages": [
                    { "type": "gemini", "id": "a-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let r_amb = sync_gemini_usage_from(&db89, gem_root.path())?;
        assert!(r_amb.suspected_duplicates >= 1 && !r_amb.errors.is_empty());

        // P2 #9：原地将 file_x 替换为仅含无关新消息（原争议碰撞组整个消失，未经正面对账）-> 仍须保留待核验告警！
        lock_conn!(db89.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [file_x.to_string_lossy().to_string()],
        )?;
        fs::write(
            &file_x,
            serde_json::json!({
                "sessionId": "p10xxxxx-1111",
                "messages": [{
                    "type": "gemini", "id": "unrelated-later", "model": "gemini-2.5-pro", "timestamp": later_ts, "content": "other",
                    "tokens": { "input": 40, "output": 20, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        let r_replaced = sync_gemini_usage_from(&db89, gem_root.path())?;
        assert_eq!(r_replaced.imported, 1, "无关新消息仍应正常导入");
        assert!(
            r_replaced.suspected_duplicates >= 1 && !r_replaced.errors.is_empty(),
            "P2 #9: 争议碰撞组整组消失并不构成正面对账，必须继续保留待核验告警"
        );

        // P2 #8：删除拥有正向升级前边界的 file_x，导入健康 file_y -> 仍须暴露未消解歧义，保持 scan_failed！
        fs::remove_file(&file_x).unwrap();
        fs::write(
            &file_y,
            serde_json::json!({
                "sessionId": "p10yyyyy-1111",
                "messages": [{
                    "type": "gemini", "id": "y-ok", "model": "gemini-2.5-pro", "timestamp": later_ts, "content": "ok",
                    "tokens": { "input": 50, "output": 25, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        let r_del = sync_gemini_usage_from(&db89, gem_root.path())?;
        assert_eq!(r_del.imported, 1);
        assert!(
            r_del.suspected_duplicates >= 1 && !r_del.errors.is_empty(),
            "P2 #8: 即使具有干净正向冻结边界，删除未消解歧义文件后仍须保持告警"
        );
        crate::services::session_usage::record_source_sync(&db89, "gemini", &Ok(r_del))?;
        let st: String = lock_conn!(db89.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'gemini'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(st, "scan_failed");
        Ok(())
    }

    #[test]
    fn gemini_pass11_static_verification_regressions() -> Result<(), AppError> {
        let old_ts = "2025-06-15T12:00:00Z";

        // 1) P1 #2：新无 ID 回退行必须以 has_entry_id=0 落账，且既有被误标为 1 的纯回退行在保留真实退役别名的同时自动修复
        let db2 = Database::memory()?;
        let root2 = tempfile::tempdir().expect("gem root p11-2");
        let path2 = root2.path().join("session-p11-2.json");
        fs::write(
            &path2,
            serde_json::json!({
                "sessionId": "p11-s2",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db2, &path2, None, None)?.imported,
            1
        );
        let (fb_req, fb_has_id): (String, i64) = lock_conn!(db2.conn).query_row(
            "SELECT request_id, has_entry_id FROM session_usage_dedup WHERE data_source = 'gemini_session'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(
            fb_has_id, 0,
            "无 ID Gemini 回退账本行必须保持 has_entry_id = 0"
        );

        // 模拟历史误标（纯回退行 has_entry_id=1）及一条真实退役别名（semantic_id != request_id, has_entry_id=1）
        lock_conn!(db2.conn).execute(
            "UPDATE session_usage_dedup SET has_entry_id = 1 WHERE request_id = ?1",
            [&fb_req],
        )?;
        lock_conn!(db2.conn).execute(
            "INSERT INTO session_usage_dedup (data_source, request_id, semantic_id, has_entry_id)
             VALUES ('gemini_session', 'gemini_session:p11-s2:fallback:retired:0123456789abcdef0123456789abcdef',
                     'gemini_session:p11-s2:true-owner', 1)",
            [],
        )?;
        assert_eq!(db2.rollup_and_prune(30)?, 1);
        // 剪枝后将该单条无 ID B=200 晋升为稳定 ID B=200：自动修复误标后应 1 对 1 认领归档回退行，绝不重复双计！
        fs::write(
            &path2,
            serde_json::json!({
                "sessionId": "p11-s2",
                "messages": [{
                    "type": "gemini", "id": "stable-b", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        let r2 = sync_single_gemini_file_detailed(&db2, &path2, None, None)?;
        assert_eq!(r2.imported, 0, "剪枝后单条回退晋升稳定 ID 不得重复导入");
        let sum2 = db2.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!((sum2.total_requests, sum2.total_output_tokens), (1, 200));
        let retired_preserved: i64 = lock_conn!(db2.conn).query_row(
            "SELECT has_entry_id FROM session_usage_dedup
             WHERE request_id = 'gemini_session:p11-s2:fallback:retired:0123456789abcdef0123456789abcdef'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            retired_preserved, 1,
            "真实退役别名必须保留 has_entry_id = 1"
        );

        // 2) P1 #3：无 ID B=200 晋升为稳定 B=200 后，仅呈现不同稳定 ID A=10（以及等计数 A2=200）绝不得覆盖或重命名稳定 B！
        let db3 = Database::memory()?;
        let path3 = root2.path().join("session-p11-3.json");
        fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p11-s3",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
            1
        );
        fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p11-s3",
                "messages": [{
                    "type": "gemini", "id": "b-owner", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        let _ = sync_single_gemini_file_detailed(&db3, &path3, None, None)?;
        fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p11-s3",
                "messages": [{
                    "type": "gemini", "id": "a-distinct", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
            1
        );
        let sum3 = db3.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (sum3.total_requests, sum3.total_output_tokens),
            (2, 210),
            "Pass-11 P1 #3: 不同稳定 ID A=10 绝不能重命名或吞并已晋升存活稳定所有者 B=200"
        );
        fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p11-s3",
                "messages": [{
                    "type": "gemini", "id": "a-equal-200", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
            1
        );
        let sum3_eq = db3.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (sum3_eq.total_requests, sum3_eq.total_output_tokens),
            (3, 410)
        );

        // 3) P2 #6：碰撞歧义 `[10, 200] -> [201]` 后若文件仅剩幸存子集 `[10]`，不得清除未消解歧义告警；直至 `[10, 201]` 完整对账后才清除
        let db6 = Database::memory()?;
        let gem_root6 = tempfile::tempdir().expect("gem root p11-6");
        let chats6 = gem_root6.path().join("tmp").join("proj").join("chats");
        fs::create_dir_all(&chats6).unwrap();
        let file6 = chats6.join("session-2025-06-15T12-00-p11sixxx.json");
        let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
            .unwrap()
            .timestamp();
        fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p11sixxx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_gemini_usage_from(&db6, gem_root6.path())?.imported, 2);
        lock_conn!(db6.conn).execute(
            "UPDATE session_log_sync
             SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
             WHERE file_path = ?2",
            rusqlite::params![old_ts_secs - 3600, file6.to_string_lossy().to_string()],
        )?;
        fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p11sixxx-1111",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 201, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        let r6_amb = sync_gemini_usage_from(&db6, gem_root6.path())?;
        assert!(r6_amb.suspected_duplicates >= 1 && !r6_amb.errors.is_empty());

        // 仅保留幸存兄弟 `10`：仍存在未认领的 `200` 争议槽位，绝不能清除告警！
        lock_conn!(db6.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [file6.to_string_lossy().to_string()],
        )?;
        fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p11sixxx-1111",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        let r6_sub = sync_gemini_usage_from(&db6, gem_root6.path())?;
        assert!(
            r6_sub.suspected_duplicates >= 1 && !r6_sub.errors.is_empty(),
            "Pass-11 P2 #6: 仅剩幸存子集 [10] 时不得清除碰撞组待核验歧义"
        );

        // 完整呈现 `[10, 201]` 正面对账全部 2 个槽位 -> 告警正式清除！
        lock_conn!(db6.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [file6.to_string_lossy().to_string()],
        )?;
        fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p11sixxx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 201, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let r6_resolved = sync_gemini_usage_from(&db6, gem_root6.path())?;
        assert_eq!(r6_resolved.suspected_duplicates, 0);
        assert!(r6_resolved.errors.is_empty());
        Ok(())
    }

    #[test]
    fn gemini_pass12_static_verification_regressions() -> Result<(), AppError> {
        let old_ts = "2025-06-15T12:00:00Z";
        let root = tempfile::tempdir().expect("gem root p12");

        // 1) P1 #1：单独导入并剪枝稳定 A=10 后，不经二次剪枝连续两次扫描 `[ID-less B=200, stable A=10]`
        //    （同时覆盖旧库中 A 的 semantic_id 曾记录回退 base 键的历史场景）-> 精确保持 2 请求 / 210！
        let db1 = Database::memory()?;
        let path1 = root.path().join("session-p12-1.json");
        fs::write(
            &path1,
            serde_json::json!({
                "sessionId": "p12-s1",
                "messages": [{
                    "type": "gemini", "id": "a-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db1, &path1, None, None)?.imported,
            1
        );
        // 模拟旧版账本行为（稳定 A 行的 semantic_id 等于无前缀 base 回退键）
        lock_conn!(db1.conn).execute(
            "UPDATE session_usage_dedup
             SET semantic_id = replace(semantic_id, 'gemini_session_semantic:', '')
             WHERE request_id = 'gemini_session:p12-s1:a-10'",
            [],
        )?;
        assert_eq!(db1.rollup_and_prune(30)?, 1);

        let replay_doc = serde_json::json!({
            "sessionId": "p12-s1",
            "messages": [
                { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 200, "cached": 0 } },
                { "type": "gemini", "id": "a-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 10, "cached": 0 } }
            ]
        })
        .to_string();
        fs::write(&path1, &replay_doc).unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db1, &path1, None, None)?.imported,
            1
        );
        // 第二次重扫（传入 None 游标强制执行完整重规划）绝不能误认 A 存活于 B 而重插第 3 行！
        fs::write(&path1, &replay_doc).unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db1, &path1, None, None)?.imported,
            0
        );
        let sum1 = db1.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (sum1.total_requests, sum1.total_output_tokens),
            (2, 210),
            "Pass-12 P1 #1: 稳定归档行位置指纹绝不得被当成转发别名导致二次重放复制 A=10"
        );

        // 2) P1 #3：字面 `id == "unknown"` 的当前稳定消息（200）在扫描 `[id="unknown"=200, ID-less=10]` 时绝不得被旧版桥接改名覆盖！
        let db3 = Database::memory()?;
        let path3 = root.path().join("session-p12-3.json");
        fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p12-s3",
                "messages": [{
                    "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
            1
        );
        fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p12-s3",
                "messages": [
                    { "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
            1
        );
        let sum3 = db3.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (sum3.total_requests, sum3.total_output_tokens),
            (2, 210),
            "Pass-12 P1 #3: 字面 id=\"unknown\" 的当前稳定消息绝不能被旧版 :unknown 桥接吞并"
        );
        // 即使后续快照仅含无 ID 消息（字面 id="unknown" 未出现在快照中），账本 has_entry_id=1 仍须阻止旧版桥接改写它
        fs::write(
            &path3,
            serde_json::json!({
                "sessionId": "p12-s3",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "other-turn",
                    "tokens": { "input": 100, "output": 30, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db3, &path3, None, None)?.imported,
            1
        );
        let sum3_absent = db3.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (sum3_absent.total_requests, sum3_absent.total_output_tokens),
            (3, 240)
        );

        // 3) P2 #4：`[ID-less 10, ID-less 200] -> [stable A=201]` 歧义后，扫描 `[ID-less 10, stable C=200]`（C != A）
        //    即使槽位与稳定计数均满足 (2,2,1)，因争议身份 A 未回归对账，绝不得清除告警；待 A 回归对账后才清除！
        let db4 = Database::memory()?;
        let chats4 = root.path().join("tmp").join("proj").join("chats");
        fs::create_dir_all(&chats4).unwrap();
        let file4 = chats4.join("session-2025-06-15T12-00-p12fourx.json");
        let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
            .unwrap()
            .timestamp();
        fs::write(
            &file4,
            serde_json::json!({
                "sessionId": "p12fourx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_gemini_usage_from(&db4, root.path())?.imported, 2);
        lock_conn!(db4.conn).execute(
            "UPDATE session_log_sync
             SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
             WHERE file_path = ?2",
            rusqlite::params![old_ts_secs - 3600, file4.to_string_lossy().to_string()],
        )?;
        fs::write(
            &file4,
            serde_json::json!({
                "sessionId": "p12fourx-1111",
                "messages": [{
                    "type": "gemini", "id": "a-disputed", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 201, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        let r4_amb = sync_gemini_usage_from(&db4, root.path())?;
        assert!(r4_amb.suspected_duplicates >= 1 && !r4_amb.errors.is_empty());

        // 用不同的稳定 ID `c-other` 替换 A 凑齐 `(2, 2, 1)` -> 仍不得清除 A 的未核验告警！
        lock_conn!(db4.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [file4.to_string_lossy().to_string()],
        )?;
        fs::write(
            &file4,
            serde_json::json!({
                "sessionId": "p12fourx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "c-other", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let r4_subst = sync_gemini_usage_from(&db4, root.path())?;
        assert!(
            r4_subst.suspected_duplicates >= 1 && !r4_subst.errors.is_empty(),
            "Pass-12 P2 #4: 不同的稳定 ID C=200 不得冒名核销争议稳定身份 A=201"
        );

        // 当争议稳定身份 `a-disputed` 真正回归并完成无歧义对账后，告警正式清除！
        lock_conn!(db4.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [file4.to_string_lossy().to_string()],
        )?;
        fs::write(
            &file4,
            serde_json::json!({
                "sessionId": "p12fourx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "c-other", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "id": "a-disputed", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 201, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let r4_ok = sync_gemini_usage_from(&db4, root.path())?;
        assert_eq!(r4_ok.suspected_duplicates, 0);
        assert!(r4_ok.errors.is_empty());
        Ok(())
    }

    #[test]
    fn gemini_pass13_static_verification_regressions() -> Result<(), AppError> {
        let old_ts = "2025-06-15T12:00:00Z";
        let root = tempfile::tempdir().expect("gem root p13");

        // 1) P1 #5：旧版历史账本中字面稳定 `id == "unknown"` 的记录若 `semantic_id` 曾保存原始回退 base 键，
        //    剪枝后连续两次扫描 `[ID-less=200, stable unknown=10]` 必须自动隔离元数据并严格保持 2 请求 / 210！
        let db5 = Database::memory()?;
        let path5 = root.path().join("session-p13-5.json");
        fs::write(
            &path5,
            serde_json::json!({
                "sessionId": "p13-s5",
                "messages": [{
                    "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db5, &path5, None, None)?.imported,
            1
        );
        lock_conn!(db5.conn).execute(
            "UPDATE session_usage_dedup
             SET semantic_id = replace(semantic_id, 'gemini_session_semantic:', '')
             WHERE request_id = 'gemini_session:p13-s5:unknown'",
            [],
        )?;
        assert_eq!(db5.rollup_and_prune(30)?, 1);

        let replay5 = serde_json::json!({
            "sessionId": "p13-s5",
            "messages": [
                { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 200, "cached": 0 } },
                { "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 10, "cached": 0 } }
            ]
        })
        .to_string();
        fs::write(&path5, &replay5).unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db5, &path5, None, None)?.imported,
            1
        );
        assert_eq!(
            sync_single_gemini_file_detailed(&db5, &path5, None, None)?.imported,
            0
        );
        let sum5 = db5.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (sum5.total_requests, sum5.total_output_tokens),
            (2, 210),
            "Pass-13 P1 #5: 历史字面稳定 id=\"unknown\" 行不得在二次重放时被误判为存活回退别名"
        );

        // 2) P2 #6：未匹配到任何存活/归档行的 `partial_zero` 更新（如 `{"input":0}` 触发 `SkippedUnmatched`）
        //    绝不得被计为正面已核销证据去消除争议稳定身份 A 的未核验告警！
        let db6 = Database::memory()?;
        let chats6 = root.path().join("tmp").join("proj").join("chats");
        fs::create_dir_all(&chats6).unwrap();
        let file6 = chats6.join("session-2025-06-15T12-00-p13sixxx.json");
        let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
            .unwrap()
            .timestamp();
        fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p13sixxx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(sync_gemini_usage_from(&db6, root.path())?.imported, 2);
        lock_conn!(db6.conn).execute(
            "UPDATE session_log_sync
             SET last_modified = 1, last_byte_offset = 1, last_tail_fingerprint = ?1
             WHERE file_path = ?2",
            rusqlite::params![old_ts_secs - 3600, file6.to_string_lossy().to_string()],
        )?;
        fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p13sixxx-1111",
                "messages": [{
                    "type": "gemini", "id": "a-disputed", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 201, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert!(sync_gemini_usage_from(&db6, root.path())?.suspected_duplicates >= 1);

        lock_conn!(db6.conn).execute(
            "UPDATE session_log_sync SET last_modified = 1 WHERE file_path = ?1",
            [file6.to_string_lossy().to_string()],
        )?;
        fs::write(
            &file6,
            serde_json::json!({
                "sessionId": "p13sixxx-1111",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "c-other", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "id": "a-disputed", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let r6_partial = sync_gemini_usage_from(&db6, root.path())?;
        assert!(
            r6_partial.suspected_duplicates >= 1 && !r6_partial.errors.is_empty(),
            "Pass-13 P2 #6: 未落库的 partial_zero 更新 (`SkippedUnmatched`) 不得清除争议身份 A 的告警"
        );
        Ok(())
    }

    #[test]
    fn gemini_pass14_static_verification_regressions() -> Result<(), AppError> {
        let old_ts = "2025-06-15T12:00:00Z";
        let old_ts_secs = chrono::DateTime::parse_from_rfc3339(old_ts)
            .unwrap()
            .timestamp();
        let root = tempfile::tempdir().expect("gem root p14");

        // 1) P1 #3：旧版 `:unknown` 剪枝 -> 无 ID 重放绑定 `prune_bound` -> 新稳定 ID 晋升 -> 恢复原始无 ID 文件，
        //    必须保留反向映射保持 1 请求 / 80 输出（同时不同稳定 ID 仍正常计入）！
        let db3 = Database::memory()?;
        lock_conn!(db3.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES (
                'gemini_session:p14-s3:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                400, 80, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'gemini_session', 'p14-s3'
            )",
            [old_ts_secs],
        )?;
        assert_eq!(db3.rollup_and_prune(30)?, 1);
        let p3 = root.path().join("session-p14-3.json");
        let idless_doc3 = serde_json::json!({
            "sessionId": "p14-s3",
            "messages": [{
                "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 400, "output": 80, "cached": 0 }
            }]
        })
        .to_string();
        let stable_doc3 = serde_json::json!({
            "sessionId": "p14-s3",
            "messages": [{
                "type": "gemini", "id": "msg-b3", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                "tokens": { "input": 400, "output": 80, "cached": 0 }
            }]
        })
        .to_string();
        fs::write(&p3, &idless_doc3).unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db3, &p3, None, None)?.imported,
            0
        );
        fs::write(&p3, &stable_doc3).unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db3, &p3, None, None)?.imported,
            0
        );
        fs::write(&p3, &idless_doc3).unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db3, &p3, None, None)?.imported,
            0
        );
        let sum3 = db3.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!((sum3.total_requests, sum3.total_output_tokens), (1, 80));

        // 2) P1 #4：`[stable X=10, ID-less=200]` -> `[stable X=10, stable B=200]` -> 剪枝 -> 仅恢复 `[ID-less=200]`
        //    （原别名为 `base#1`），必须跨整组找到已归档关联所有者 B，保持 2 / 210！
        let db4 = Database::memory()?;
        let p4 = root.path().join("session-p14-4.json");
        fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p14-s4",
                "messages": [
                    { "type": "gemini", "id": "x-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db4, &p4, None, None)?.imported,
            2
        );
        fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p14-s4",
                "messages": [
                    { "type": "gemini", "id": "x-10", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "b-200", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let _ = sync_single_gemini_file_detailed(&db4, &p4, None, None)?;
        assert_eq!(db4.rollup_and_prune(30)?, 2);
        fs::write(
            &p4,
            serde_json::json!({
                "sessionId": "p14-s4",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db4, &p4, None, None)?.imported,
            0
        );
        let sum4 = db4.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!((sum4.total_requests, sum4.total_output_tokens), (2, 210));

        // 3) P1 #8：剪枝 1 条旧 `:unknown=10` 后恢复同秒异内容 `[A, B]`（其一消费未绑定别名，另一 H 入库），
        //    剪枝 H -> H 单独带稳定 ID 晋升其归档 -> H 单独无 ID 重放 -> 恢复 `[A, B]` 无 ID，必须保持 2 / 20！
        let db8 = Database::memory()?;
        lock_conn!(db8.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES (
                'gemini_session:p14-s8:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                100, 10, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'gemini_session', 'p14-s8'
            )",
            [old_ts_secs],
        )?;
        assert_eq!(db8.rollup_and_prune(30)?, 1);
        let p8 = root.path().join("session-p14-8.json");
        let both8 = serde_json::json!({
            "sessionId": "p14-s8",
            "messages": [
                { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "alpha",
                  "tokens": { "input": 100, "output": 10, "cached": 0 } },
                { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "omega",
                  "tokens": { "input": 100, "output": 10, "cached": 0 } }
            ]
        })
        .to_string();
        fs::write(&p8, &both8).unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db8, &p8, None, None)?.imported,
            1
        );
        let imported_req8: String = lock_conn!(db8.conn).query_row(
            "SELECT request_id FROM proxy_request_logs WHERE data_source = 'gemini_session'",
            [],
            |r| r.get(0),
        )?;
        let alpha_base = gemini_message_fallback_identity(
            "p14-s8",
            &serde_json::json!({ "timestamp": old_ts, "content": "alpha" }),
        )
        .base_key;
        let h_content = if imported_req8 == alpha_base {
            "alpha"
        } else {
            "omega"
        };
        assert_eq!(db8.rollup_and_prune(30)?, 1);
        fs::write(
            &p8,
            serde_json::json!({
                "sessionId": "p14-s8",
                "messages": [{
                    "type": "gemini", "id": "h-stable", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": h_content,
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db8, &p8, None, None)?.imported,
            0
        );
        fs::write(
            &p8,
            serde_json::json!({
                "sessionId": "p14-s8",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": h_content,
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db8, &p8, None, None)?.imported,
            0
        );
        fs::write(&p8, &both8).unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db8, &p8, None, None)?.imported,
            0
        );
        let sum8 = db8.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!((sum8.total_requests, sum8.total_output_tokens), (2, 20));

        // 4) P1 #9：同整数秒不同亚秒时刻 `.100Z` 草稿（10 -> 200 + 晚到 ID）与 `.900Z` 无关稳定兄弟 S=30 共存，
        //    不得因整数秒比较误否决草稿重键晋升，保持 2 / 230！
        let db9 = Database::memory()?;
        let p9 = root.path().join("session-p14-9.json");
        fs::write(
            &p9,
            serde_json::json!({
                "sessionId": "p14-s9",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": "2025-06-15T12:00:00.100Z", "content": "draft",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } },
                    { "type": "gemini", "id": "sib-900", "model": "gemini-2.5-pro", "timestamp": "2025-06-15T12:00:00.900Z", "content": "other",
                      "tokens": { "input": 100, "output": 30, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db9, &p9, None, None)?.imported,
            2
        );
        fs::write(
            &p9,
            serde_json::json!({
                "sessionId": "p14-s9",
                "messages": [
                    { "type": "gemini", "id": "draft-final", "model": "gemini-2.5-pro", "timestamp": "2025-06-15T12:00:00.100Z", "content": "draft full final answer",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "id": "sib-900", "model": "gemini-2.5-pro", "timestamp": "2025-06-15T12:00:00.900Z", "content": "other",
                      "tokens": { "input": 100, "output": 30, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let _ = sync_single_gemini_file_detailed(&db9, &p9, None, None)?;
        let sum9 = db9.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!((sum9.total_requests, sum9.total_output_tokens), (2, 230));

        // 5) P1 #10：未匹配的 `partial_zero`（`{"input":0}`）在已剪枝与未剪枝两种情形下均不得投机晋升或劫持无关无 ID B=200！
        for prune_b in [true, false] {
            let db10 = Database::memory()?;
            let p10 = root.path().join(format!("session-p14-10-{prune_b}.json"));
            fs::write(
                &p10,
                serde_json::json!({
                    "sessionId": "p14-s10",
                    "messages": [{
                        "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                        "tokens": { "input": 100, "output": 200, "cached": 0 }
                    }]
                })
                .to_string(),
            )
            .unwrap();
            assert_eq!(
                sync_single_gemini_file_detailed(&db10, &p10, None, None)?.imported,
                1
            );
            if prune_b {
                assert_eq!(db10.rollup_and_prune(30)?, 1);
            }
            fs::write(
                &p10,
                serde_json::json!({
                    "sessionId": "p14-s10",
                    "messages": [{
                        "type": "gemini", "id": "new-a", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                        "tokens": { "input": 0 }
                    }]
                })
                .to_string(),
            )
            .unwrap();
            assert_eq!(
                sync_single_gemini_file_detailed(&db10, &p10, None, None)?.imported,
                0
            );
            fs::write(
                &p10,
                serde_json::json!({
                    "sessionId": "p14-s10",
                    "messages": [
                        { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 200, "cached": 0 } },
                        { "type": "gemini", "id": "new-a", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 10, "cached": 0 } }
                    ]
                })
                .to_string(),
            )
            .unwrap();
            let _ = sync_single_gemini_file_detailed(&db10, &p10, None, None)?;
            let sum10 = db10.get_usage_summary(None, None, Some("gemini"), None, None)?;
            assert_eq!((sum10.total_requests, sum10.total_output_tokens), (2, 210));
        }

        // 6) P1 #11：旧版已在升级前完成首次重放，库内同时存在已归档字面 `unknown=10`（原始 `semantic_id=base`）
        //    与存活无 ID `base=200` 时，重扫 `[ID-less=200, stable unknown=10]` 必须修复并保持 2 / 210！
        let db11 = Database::memory()?;
        let p11 = root.path().join("session-p14-11.json");
        fs::write(
            &p11,
            serde_json::json!({
                "sessionId": "p14-s11",
                "messages": [{
                    "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db11, &p11, None, None)?.imported,
            1
        );
        assert_eq!(db11.rollup_and_prune(30)?, 1);
        let replay11 = serde_json::json!({
            "sessionId": "p14-s11",
            "messages": [
                { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 200, "cached": 0 } },
                { "type": "gemini", "id": "unknown", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 10, "cached": 0 } }
            ]
        })
        .to_string();
        fs::write(&p11, &replay11).unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db11, &p11, None, None)?.imported,
            1
        );
        let base11 = gemini_message_fallback_identity(
            "p14-s11",
            &serde_json::json!({ "timestamp": old_ts, "content": "same" }),
        )
        .base_key;
        lock_conn!(db11.conn).execute(
            "UPDATE session_usage_dedup SET semantic_id = ?1
             WHERE request_id = 'gemini_session:p14-s11:unknown'",
            [&base11],
        )?;
        assert_eq!(
            sync_single_gemini_file_detailed(&db11, &p11, None, None)?.imported,
            0
        );
        let sum11 = db11.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!((sum11.total_requests, sum11.total_output_tokens), (2, 210));

        // 7) Pass-15 P1 #4：普通归档键占用预留：`[10] -> prune -> [200, 10] -> prune -> [200, 10]`
        //    新鲜 200 必须避开已被归档 10 占用的 rank0 分配到 `base#1`，二次剪枝后保留 2 个独立账本键且重放保持 2 / 210！
        let db15_4 = Database::memory()?;
        let p15_4 = root.path().join("session-p15-4.json");
        fs::write(
            &p15_4,
            serde_json::json!({
                "sessionId": "p15-s4",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db15_4, &p15_4, None, None)?.imported,
            1
        );
        assert_eq!(db15_4.rollup_and_prune(30)?, 1);

        let two_doc_15_4 = serde_json::json!({
            "sessionId": "p15-s4",
            "messages": [
                { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 200, "cached": 0 } },
                { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                  "tokens": { "input": 100, "output": 10, "cached": 0 } }
            ]
        })
        .to_string();
        fs::write(&p15_4, &two_doc_15_4).unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db15_4, &p15_4, None, None)?.imported,
            1
        );
        assert_eq!(db15_4.rollup_and_prune(30)?, 1);

        let dedup_key_cnt: i64 = lock_conn!(db15_4.conn).query_row(
            "SELECT COUNT(*) FROM session_usage_dedup WHERE data_source = 'gemini_session'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            dedup_key_cnt, 2,
            "Pass-15 P1 #4: 二次剪枝后必须保有 rank0 与 rank1 两个独立账本键"
        );

        assert_eq!(
            sync_single_gemini_file_detailed(&db15_4, &p15_4, None, None)?.imported,
            0
        );
        assert_eq!(
            sync_single_gemini_file_detailed(&db15_4, &p15_4, None, None)?.imported,
            0
        );
        let sum15_4 = db15_4.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (sum15_4.total_requests, sum15_4.total_output_tokens),
            (2, 210)
        );

        // 8) Pass-16 P1 #3：存活无账本 `gemini_session:s:unknown` 直接一步桥接至稳定 `B=200`（无中间无 ID 快照过渡），
        //    随后无论存活或剪枝后回滚无 ID `[200]`，均须通过规范反向别名命中 `B` 并保持 1 / 200！
        for prune_after_bridge in [false, true] {
            let db16_3 = Database::memory()?;
            let sid16_3 = format!("p16-s3-{prune_after_bridge}");
            let p16_3 = root.path().join(format!("session-{sid16_3}.json"));
            let old_ts_epoch = chrono::DateTime::parse_from_rfc3339(old_ts)
                .unwrap()
                .timestamp();
            lock_conn!(db16_3.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (?1, '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                          100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'gemini_session', ?3)",
                rusqlite::params![
                    format!("gemini_session:{sid16_3}:unknown"),
                    old_ts_epoch,
                    &sid16_3
                ],
            )?;
            fs::write(
                &p16_3,
                serde_json::json!({
                    "sessionId": sid16_3,
                    "messages": [{
                        "id": "B", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                        "tokens": { "input": 100, "output": 200, "cached": 0 }
                    }]
                })
                .to_string(),
            )
            .unwrap();
            let _ = sync_single_gemini_file_detailed(&db16_3, &p16_3, None, None)?;
            if prune_after_bridge {
                assert_eq!(db16_3.rollup_and_prune(30)?, 1);
            }
            fs::write(
                &p16_3,
                serde_json::json!({
                    "sessionId": sid16_3,
                    "messages": [{
                        "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                        "tokens": { "input": 100, "output": 200, "cached": 0 }
                    }]
                })
                .to_string(),
            )
            .unwrap();
            let r16_3 = sync_single_gemini_file_detailed(&db16_3, &p16_3, None, None)?;
            assert_eq!(
                (r16_3.imported, r16_3.suspected_duplicates),
                (0, 0),
                "prune={prune_after_bridge}, r16_3={r16_3:?}"
            );
            let sum16_3 = db16_3.get_usage_summary(None, None, Some("gemini"), None, None)?;
            assert_eq!(
                (sum16_3.total_requests, sum16_3.total_output_tokens),
                (1, 200),
                "Pass-16 P1 #3 (prune={prune_after_bridge}): 直接桥接稳定 B 后回滚无 ID 必须保持 1 / 200"
            );
        }

        // 9) Pass-16 P1 #4：普通归档晋升稳定 ID 必须继承已保存的计数器：
        //    `[10] -> prune -> [stable B=10] -> [200, 10]`（两条均无 ID）必须零告警导入新 200，合计 2 / 210！
        let db16_4 = Database::memory()?;
        let p16_4 = root.path().join("session-p16-4.json");
        fs::write(
            &p16_4,
            serde_json::json!({
                "sessionId": "p16-s4",
                "messages": [{
                    "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db16_4, &p16_4, None, None)?.imported,
            1
        );
        assert_eq!(db16_4.rollup_and_prune(30)?, 1);

        fs::write(
            &p16_4,
            serde_json::json!({
                "sessionId": "p16-s4",
                "messages": [{
                    "id": "B", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 10, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db16_4, &p16_4, None, None)?.imported,
            0
        );

        fs::write(
            &p16_4,
            serde_json::json!({
                "sessionId": "p16-s4",
                "messages": [
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 200, "cached": 0 } },
                    { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                      "tokens": { "input": 100, "output": 10, "cached": 0 } }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let r16_4 = sync_single_gemini_file_detailed(&db16_4, &p16_4, None, None)?;
        assert_eq!(
            (r16_4.imported, r16_4.suspected_duplicates),
            (1, 0),
            "Pass-16 P1 #4: 普通归档晋升 B 后无 ID 扩容 [200, 10] 必须零歧义导入 200: {r16_4:?}"
        );
        let sum16_4 = db16_4.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (sum16_4.total_requests, sum16_4.total_output_tokens),
            (2, 210)
        );

        // 10) Pass-16 P1 #5：首次旧版剪枝别名查找亦必须严格区分模型大小写：
        //     旧版无账本 `gemini-2.5-pro` 剪枝后，首次扫描大写 `GEMINI-2.5-PRO` 绝不得消费小写归档记录（合计 2 / 400）！
        let db16_5 = Database::memory()?;
        let p16_5 = root.path().join("session-p16-5.json");
        let old_ts_epoch_5 = chrono::DateTime::parse_from_rfc3339(old_ts)
            .unwrap()
            .timestamp();
        lock_conn!(db16_5.conn).execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
            ) VALUES ('gemini_session:p16-s5:unknown', '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                      100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?1, 'gemini_session', 'p16-s5')",
            [old_ts_epoch_5],
        )?;
        assert_eq!(db16_5.rollup_and_prune(30)?, 1);
        fs::write(
            &p16_5,
            serde_json::json!({
                "sessionId": "p16-s5",
                "messages": [{
                    "type": "gemini", "model": "GEMINI-2.5-PRO", "timestamp": old_ts, "content": "same",
                    "tokens": { "input": 100, "output": 200, "cached": 0 }
                }]
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            sync_single_gemini_file_detailed(&db16_5, &p16_5, None, None)?.imported,
            1
        );
        let sum16_5 = db16_5.get_usage_summary(None, None, Some("gemini"), None, None)?;
        assert_eq!(
            (sum16_5.total_requests, sum16_5.total_output_tokens),
            (2, 400),
            "Pass-16 P1 #5: 首次大写模型扫描不得消费小写旧版剪枝别名"
        );

        // 11) Pass-17 P1 #1：位于分阶 1（`[stable A=10, stable B=200]`）的旧版存活无账本 `unknown=200` 直接桥接至稳定 `B`：
        //     反向别名必须基于未分阶 `base_key` 分配（严禁生成 `base#1#1` 嵌套 rank），且存活/剪枝后回放 `[stable A=10, ID-less 200]` 均须保持 2 / 210！
        for prune_after_bridge in [false, true] {
            let db17_1 = Database::memory()?;
            let sid17_1 = format!("p17-s1-{prune_after_bridge}");
            let p17_1 = root.path().join(format!("session-{sid17_1}.json"));
            let old_ts_epoch_17 = chrono::DateTime::parse_from_rfc3339(old_ts)
                .unwrap()
                .timestamp();
            lock_conn!(db17_1.conn).execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                    latency_ms, status_code, is_streaming, cost_multiplier, created_at, data_source, session_id
                ) VALUES (?1, '_gemini_session', 'gemini', 'gemini-2.5-pro', 'gemini-2.5-pro',
                          100, 200, 0, 0, '0', '0', '0', '0', '0', 0, 200, 0, '1.0', ?2, 'gemini_session', ?3)",
                rusqlite::params![
                    format!("gemini_session:{sid17_1}:unknown"),
                    old_ts_epoch_17,
                    &sid17_1
                ],
            )?;
            fs::write(
                &p17_1,
                serde_json::json!({
                    "sessionId": sid17_1,
                    "messages": [
                        { "id": "A", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 10, "cached": 0 } },
                        { "id": "B", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 200, "cached": 0 } }
                    ]
                })
                .to_string(),
            )
            .unwrap();
            let _ = sync_single_gemini_file_detailed(&db17_1, &p17_1, None, None)?;

            let bad_nested_rank: i64 = lock_conn!(db17_1.conn).query_row(
                "SELECT COUNT(*) FROM session_usage_dedup
                 WHERE data_source = 'gemini_session' AND request_id GLOB '*#*#*'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(
                bad_nested_rank, 0,
                "Pass-17 P1 #1: 严禁在去重账本中生成 base#1#1 嵌套分阶别名"
            );

            if prune_after_bridge {
                assert_eq!(db17_1.rollup_and_prune(30)?, 2);
            }
            fs::write(
                &p17_1,
                serde_json::json!({
                    "sessionId": sid17_1,
                    "messages": [
                        { "id": "A", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 10, "cached": 0 } },
                        { "type": "gemini", "model": "gemini-2.5-pro", "timestamp": old_ts, "content": "same",
                          "tokens": { "input": 100, "output": 200, "cached": 0 } }
                    ]
                })
                .to_string(),
            )
            .unwrap();
            let r17_1 = sync_single_gemini_file_detailed(&db17_1, &p17_1, None, None)?;
            assert_eq!(
                (r17_1.imported, r17_1.suspected_duplicates),
                (0, 0),
                "prune={prune_after_bridge}, r17_1={r17_1:?}"
            );
            let sum17_1 = db17_1.get_usage_summary(None, None, Some("gemini"), None, None)?;
            assert_eq!(
                (sum17_1.total_requests, sum17_1.total_output_tokens),
                (2, 210),
                "Pass-17 P1 #1 (prune={prune_after_bridge}): 分阶 1 直接桥接稳定 B 后回放 [A=10, ID-less 200] 必须保持 2 / 210"
            );
        }

        Ok(())
    }
}
