//! Claude Code 会话日志使用追踪
//!
//! 从 ~/.claude/projects/ 下的 JSONL 会话文件中提取 token 使用数据，
//! 实现无代理模式下的使用统计。
//!
//! ## 数据流
//! ```text
//! ~/.claude/projects/*/*.jsonl → 增量解析 → 去重 → 费用计算 → proxy_request_logs 表
//! ```

use crate::config::get_claude_config_dir;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::calculator::{CostCalculator, ModelPricing};
use crate::proxy::usage::parser::TokenUsage;
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_FRESH;
use crate::services::usage_stats::{
    effective_usage_log_filter, find_model_pricing, has_matching_proxy_usage_log, is_cost_complete,
    CostEvidence, DedupKey,
};
use rusqlite::OptionalExtension;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::OnceLock;
use std::time::SystemTime;

/// 同步结果
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSyncResult {
    pub imported: u32,
    pub skipped: u32,
    pub files_scanned: u32,
    pub suspected_duplicates: u32,
    pub deferred_files: u32,
    pub errors: Vec<String>,
}

impl SessionSyncResult {
    pub fn merge(&mut self, other: SessionSyncResult) {
        self.imported = self.imported.saturating_add(other.imported);
        self.skipped = self.skipped.saturating_add(other.skipped);
        self.files_scanned = self.files_scanned.saturating_add(other.files_scanned);
        self.suspected_duplicates = self
            .suspected_duplicates
            .saturating_add(other.suspected_duplicates);
        self.deferred_files = self.deferred_files.saturating_add(other.deferred_files);
        self.errors.extend(other.errors);
    }
}

pub fn session_sync_mutex() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// 最近一次完整扫描（[`sync_all_unlocked`]，后台定时和手动同步都走它）完成的时间，
/// 毫秒时间戳；0 表示本次启动后还没扫过。只在内存里：启动时会立刻扫一轮。
static LAST_SYNC_COMPLETED_AT_MS: AtomicI64 = AtomicI64::new(0);

/// 记下一次扫描完成的时间；只会往后走（并发调用时不会被较早的时间覆盖）。
pub(crate) fn record_sync_completed(at_ms: i64) {
    LAST_SYNC_COMPLETED_AT_MS.fetch_max(at_ms, Ordering::Relaxed);
}

/// 最近一次完整扫描完成的时间（毫秒时间戳）；本次启动后还没扫过时为 `None`。
pub fn last_sync_completed_at() -> Option<i64> {
    let value = LAST_SYNC_COMPLETED_AT_MS.load(Ordering::Relaxed);
    (value > 0).then_some(value)
}

/// session_log_sync 表一行的内存快照。
///
/// 各解析器在一轮扫描开头用 [`load_sync_cursors`] 一次性预取全表，替代
/// 逐文件的单行查询（文件数随历史只增不减，逐文件查询意味着每轮上千次
/// 取锁）。支持的解析器只消费文件位置和尾部指纹；同步时间仍按原 schema 持久化。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SyncCursor {
    pub last_modified: i64,
    pub last_line_offset: i64,
    pub last_synced_at: i64,
    pub last_byte_offset: Option<i64>,
    /// 游标边界前尾部字节的指纹（仅 Claude 路径写入），用于识别文件被
    /// 外部重写；NULL 表示无指纹可校验。
    pub last_tail_fingerprint: Option<i64>,
}

/// 一次性预取 session_log_sync 全表游标。
///
/// 失败必须中止本轮同步，不能回退空表当新库处理：`rollup_and_prune` 会把
/// 30 天前的明细汇总后删除，request_id 去重只查明细表，对已剪条目失明——
/// 空表回退意味着全量重导，被剪的旧条目会在下次 rollup 时再次累加进汇总，
/// 永久放大统计。
pub(crate) fn load_sync_cursors(db: &Database) -> Result<HashMap<String, SyncCursor>, AppError> {
    let conn = lock_conn!(db.conn);
    let mut stmt = conn
        .prepare(
            "SELECT file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset,
                    last_tail_fingerprint
             FROM session_log_sync",
        )
        .map_err(|e| AppError::Database(format!("预取同步游标失败: {e}")))?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            SyncCursor {
                last_modified: row.get(1)?,
                last_line_offset: row.get(2)?,
                last_synced_at: row.get(3)?,
                last_byte_offset: row.get(4)?,
                last_tail_fingerprint: row.get(5)?,
            },
        ))
    });
    rows.and_then(|rows| rows.collect::<Result<HashMap<_, _>, _>>())
        .map_err(|e| AppError::Database(format!("预取同步游标失败: {e}")))
}

pub(crate) fn record_source_sync(
    db: &Database,
    app_type: &str,
    step: &Result<SessionSyncResult, AppError>,
) -> Result<(), AppError> {
    let conn = lock_conn!(db.conn);
    let status = match step {
        Err(_) => "scan_failed",
        Ok(r) if !r.errors.is_empty() => "scan_failed",
        Ok(r) if r.files_scanned == 0 => "no_source",
        Ok(r) if r.deferred_files > 0 => "deferred",
        Ok(r) if r.imported > 0 || r.suspected_duplicates > 0 => "complete",
        Ok(_) => {
            // A file can contain valid conversation text without a single usage
            // object. A previously established meter or existing proxy/session
            // usage rows (which cause session sync to skip duplicates) proves
            // the source is metered rather than unmetered.
            let known: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM usage_source_sync WHERE app_type=?1 AND last_success_at_ms IS NOT NULL)
                 OR EXISTS(SELECT 1 FROM proxy_request_logs
                    WHERE (CASE WHEN app_type = 'claude-desktop' THEN 'claude' ELSE app_type END) = ?1
                    AND COALESCE(data_source, 'proxy') IN
                        ('proxy', 'session_log', 'codex_session', 'gemini_session', 'opencode_session', 'grok_session')
                    AND (input_reported OR output_reported OR input_tokens>0 OR output_tokens>0
                         OR cache_read_tokens>0 OR cache_creation_tokens>0))
                 OR EXISTS(SELECT 1 FROM usage_daily_rollups
                    WHERE (CASE WHEN app_type = 'claude-desktop' THEN 'claude' ELSE app_type END) = ?1
                    AND (input_reported OR output_reported OR input_tokens>0 OR output_tokens>0
                         OR cache_read_tokens>0 OR cache_creation_tokens>0))",
                [app_type], |r| r.get(0),
            )?;
            if known {
                "complete"
            } else {
                "unmetered"
            }
        }
    };
    let readable = status == "complete";
    let success_at = readable.then(|| chrono::Utc::now().timestamp_millis());
    conn.execute(
        "INSERT INTO usage_source_sync (app_type, readable, last_success_at_ms, scan_status) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(app_type) DO UPDATE SET readable = excluded.readable, scan_status = excluded.scan_status,
         last_success_at_ms = COALESCE(excluded.last_success_at_ms, usage_source_sync.last_success_at_ms)",
        rusqlite::params![app_type, readable, success_at, status],
    )?;
    Ok(())
}

fn merge_sync_step(
    db: &Database,
    aggregate: &mut SessionSyncResult,
    name: &str,
    step: Result<SessionSyncResult, AppError>,
) {
    if let Err(error) = record_source_sync(db, name, &step) {
        aggregate
            .errors
            .push(format!("{name} 同步状态写入失败: {error}"));
    }
    match step {
        Ok(result) => aggregate.merge(result),
        Err(error) => aggregate.errors.push(format!("{name} 同步失败: {error}")),
    }
}

/// 调用方必须持有 [`session_sync_mutex`]。此函数是同步内核，供后台任务、
/// 手动同步和 Codex 重建共享，避免 tokio Mutex 重入。
pub fn sync_all_unlocked(db: &Database) -> SessionSyncResult {
    let mut result = SessionSyncResult::default();
    merge_sync_step(db, &mut result, "claude", sync_claude_session_logs(db));
    merge_sync_step(
        db,
        &mut result,
        "codex",
        crate::services::session_usage_codex::sync_codex_usage(db),
    );
    merge_sync_step(
        db,
        &mut result,
        "gemini",
        crate::services::session_usage_gemini::sync_gemini_usage(db),
    );
    merge_sync_step(
        db,
        &mut result,
        "opencode",
        crate::services::session_usage_opencode::sync_opencode_usage(db),
    );
    merge_sync_step(
        db,
        &mut result,
        "grokbuild",
        crate::services::session_usage_grokbuild::sync_grokbuild_usage(db),
    );
    notify_sync_result(&result);
    record_sync_completed(chrono::Utc::now().timestamp_millis());
    result
}

pub(crate) fn notify_sync_result(result: &SessionSyncResult) {
    if result.imported > 0 {
        crate::usage_events::notify_log_recorded();
    }
}

/// 数据来源分布
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSourceSummary {
    pub data_source: String,
    pub request_count: u32,
    pub total_cost_usd: String,
}

/// 从 JSONL 中解析出的 assistant 消息使用数据
#[derive(Debug)]
struct ParsedAssistantUsage {
    input_reported: bool,
    output_reported: bool,
    cache_read_reported: bool,
    cache_creation_reported: bool,
    message_id: String,
    model: String,
    input_tokens: u32,
    output_tokens: u32,
    cache_read_tokens: u32,
    cache_creation_tokens: u32,
    stop_reason: Option<String>,
    timestamp: Option<String>,
    session_id: Option<String>,
}

/// 估算出的请求耗时短于这个毫秒数就不要：真实请求不可能这么快，多半是起点取错了。
const MIN_PLAUSIBLE_LATENCY_MS: i64 = 100;

/// 估算出的请求耗时长于这个毫秒数也不要：中间多半夹了休眠或长时间的重试等待。
const MAX_PLAUSIBLE_LATENCY_MS: i64 = 60 * 60 * 1000;

/// 会话日志没有请求计时，耗时只能拿两个时间戳相减估出来（含首字等待）。
/// 落在合理范围之外的返回 None，入库时写 0，表示没有计时。
///
/// Shared by the Claude and Codex session parsers.
pub(crate) fn estimated_latency_ms(start_ms: i64, end_ms: i64) -> Option<i64> {
    let latency = end_ms.checked_sub(start_ms)?;
    (MIN_PLAUSIBLE_LATENCY_MS..=MAX_PLAUSIBLE_LATENCY_MS)
        .contains(&latency)
        .then_some(latency)
}

pub(crate) fn parse_timestamp_millis(timestamp: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

/// 一行日志在对话链上的位置，只留估算请求耗时用得到的三样。
struct ChainNode {
    parent: Option<uuid::Uuid>,
    timestamp_ms: Option<i64>,
    /// `attachment` 行的时间戳不可靠（有的是回复开始后才补记的），找请求起点时跳过。
    is_attachment: bool,
}

type ChainNodes = HashMap<uuid::Uuid, ChainNode>;

fn parse_line_uuid(value: &serde_json::Value, key: &str) -> Option<uuid::Uuid> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
}

fn record_chain_node(chain: &mut ChainNodes, value: &serde_json::Value) {
    let Some(uuid) = parse_line_uuid(value, "uuid") else {
        return;
    };
    chain.insert(
        uuid,
        ChainNode {
            parent: parse_line_uuid(value, "parentUuid"),
            timestamp_ms: value
                .get("timestamp")
                .and_then(|v| v.as_str())
                .and_then(parse_timestamp_millis),
            is_attachment: value.get("type").and_then(|t| t.as_str()) == Some("attachment"),
        },
    );
}

/// 增量读取时往游标前回看的字节数。回复的第一块常常紧跟在游标后面，而它的
/// 起点行（用户消息、工具结果）在游标前面：工具结果先落盘，回复要等整条
/// 结束才一次写完。起点行比这个窗口还大（比如带图片的工具结果）时，那一条
/// 请求就不估耗时。
const CHAIN_SEED_BYTES: i64 = 256 * 1024;

/// 把游标前一小段里的行记进对话链和回复计时（只取这两样，不导入）。回复的
/// 前几块可能已经被上一轮读走，这一轮要靠它们才知道回复从哪一块开始。返回后
/// 文件位置停在 `offset`。回看读不出来不算错，只是少估几条耗时。
fn read_chain_seed(
    file: &mut fs::File,
    offset: i64,
    chain: &mut ChainNodes,
    timings: &mut HashMap<String, MessageTiming>,
) -> Result<(), AppError> {
    let len = offset.clamp(0, CHAIN_SEED_BYTES);
    if len == 0 {
        return Ok(());
    }
    let mut window = vec![0u8; len as usize];
    let read_ok = file
        .seek(SeekFrom::Start((offset - len) as u64))
        .and_then(|_| file.read_exact(&mut window))
        .is_ok();
    file.seek(SeekFrom::Start(offset as u64))
        .map_err(|e| AppError::Config(format!("无法定位文件偏移: {e}")))?;
    if !read_ok {
        return Ok(());
    }

    let mut lines = window.split(|b| *b == b'\n');
    if offset > len {
        // 窗口不是从文件头开始，第一段多半是半行
        lines.next();
    }
    for line in lines {
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) {
            record_chain_node(chain, &value);
            if let Some(msg_id) = assistant_message_id(&value) {
                record_block_timing(timings, &value, msg_id);
            }
        }
    }
    Ok(())
}

/// assistant 行的 `message.id`；别的行返回 None。
fn assistant_message_id(value: &serde_json::Value) -> Option<&str> {
    if value.get("type").and_then(|t| t.as_str()) != Some("assistant") {
        return None;
    }
    value.get("message")?.get("id")?.as_str()
}

/// 一条回复（同一个 message.id 的所有内容块）的计时线索。
struct MessageTiming {
    /// 文件里最先出现的那一块的父行，请求起点沿它往上找。
    first_parent: Option<uuid::Uuid>,
    /// 最先出现的那一块是不是这条回复的第一块。不是的话（前面的块在回看窗口
    /// 之外）起点会取晚、速度偏高，宁可不估。旧版日志没有 `apiBlockIndex`，按是处理。
    starts_at_first_block: bool,
    /// 各块时间戳（块写完的时刻）里最晚的一个，即回复结束。
    end_ms: Option<i64>,
}

/// 把一个内容块记进它所属回复的计时：最先出现的块定起点，各块里最晚的定结束。
fn record_block_timing(
    timings: &mut HashMap<String, MessageTiming>,
    value: &serde_json::Value,
    msg_id: &str,
) {
    let block_end_ms = value
        .get("timestamp")
        .and_then(|v| v.as_str())
        .and_then(parse_timestamp_millis);
    let timing = timings
        .entry(msg_id.to_string())
        .or_insert_with(|| MessageTiming {
            first_parent: parse_line_uuid(value, "parentUuid"),
            starts_at_first_block: value
                .get("apiBlockIndex")
                .is_none_or(|index| index.as_u64() == Some(0)),
            end_ms: None,
        });
    timing.end_ms = timing.end_ms.max(block_end_ms);
}

/// 沿父链往上最多走这么多行。
const MAX_CHAIN_HOPS: usize = 32;

/// 请求起点：从回复第一块的父行往上，跳过 `attachment`，第一个别的行（用户
/// 消息、工具结果、出错重试的 system 行）的时间戳。
fn resolve_request_start_ms(chain: &ChainNodes, first_parent: Option<uuid::Uuid>) -> Option<i64> {
    let mut cursor = first_parent?;
    for _ in 0..MAX_CHAIN_HOPS {
        let node = chain.get(&cursor)?;
        if !node.is_attachment {
            return node.timestamp_ms;
        }
        cursor = node.parent?;
    }
    None
}

/// 同步 Claude Code 会话日志到使用统计数据库
pub fn sync_claude_session_logs(db: &Database) -> Result<SessionSyncResult, AppError> {
    let projects_dir = get_claude_config_dir().join("projects");
    if !projects_dir.exists() {
        return Ok(SessionSyncResult {
            imported: 0,
            skipped: 0,
            files_scanned: 0,
            suspected_duplicates: 0,
            deferred_files: 0,
            errors: vec![],
        });
    }

    let mut result = SessionSyncResult {
        imported: 0,
        skipped: 0,
        files_scanned: 0,
        suspected_duplicates: 0,
        deferred_files: 0,
        errors: vec![],
    };

    // 收集所有 .jsonl 文件
    let jsonl_files = collect_jsonl_files(&projects_dir, &mut result.errors);
    let cursors = load_sync_cursors(db)?;

    for file_path in &jsonl_files {
        result.files_scanned += 1;

        let cursor = cursors.get(file_path.to_string_lossy().as_ref());
        match sync_single_file(db, file_path, cursor) {
            Ok(file_sync) => {
                result.imported += file_sync.imported;
                result.skipped += file_sync.skipped;
                if file_sync.incomplete_tail || file_sync.read_error.is_some() {
                    result.deferred_files += 1;
                }
                if let Some(err) = file_sync.read_error {
                    let msg = format!(
                        "{}: 读取中断，已入库部分保留、下轮从断点续读: {err}",
                        file_path.display()
                    );
                    log::warn!("[SESSION-SYNC] {msg}");
                    result.errors.push(msg);
                }
                if let Some(reason) = file_sync.pinned_rewrite {
                    // 永久跳过（防已剪明细双算），不会有下轮重试——须让
                    // 手动同步的用户看到，不能显示为无事发生的成功
                    result.errors.push(format!(
                        "{}: 检测到文件被外部{reason}，改写区间已跳过以防重复计数（不会再导入）",
                        file_path.display()
                    ));
                }
            }
            Err(e) => {
                let msg = format!("{}: {e}", file_path.display());
                log::warn!("[SESSION-SYNC] 文件解析失败: {msg}");
                result.errors.push(msg);
            }
        }
    }

    if result.imported > 0 {
        log::info!(
            "[SESSION-SYNC] 同步完成: 导入 {} 条, 跳过 {} 条, 扫描 {} 个文件",
            result.imported,
            result.skipped,
            result.files_scanned
        );
    }

    Ok(result)
}

fn read_dir_entries(dir: &Path, errors: &mut Vec<String>) -> Vec<PathBuf> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            let msg = format!("{}: 读取目录失败: {err}", dir.display());
            log::warn!("[SESSION-SYNC] {msg}");
            errors.push(msg);
            return Vec::new();
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => paths.push(entry.path()),
            Err(err) => {
                let msg = format!("{}: 读取目录项失败: {err}", dir.display());
                log::warn!("[SESSION-SYNC] {msg}");
                errors.push(msg);
            }
        }
    }
    paths
}

/// 收集目录下所有 .jsonl 文件（含子 agent 文件）
///
/// 扫描固定深度，不使用递归，避免死循环：
///   projects_dir/项目目录/*.jsonl                                      (主会话)
///   projects_dir/项目目录/SESSION_ID/subagents/*.jsonl                  (Task/Agent 子 agent)
///   projects_dir/项目目录/SESSION_ID/subagents/workflows/wf_*/*.jsonl   (Workflow 子 agent)
///
/// 最后一层是 Claude Code Workflow 功能产生的子 agent transcript，比普通子
/// agent 多嵌套一层 `workflows/wf_<ID>/`。漏掉这一层会让 Workflow 的 token
/// 用量完全不计入统计；`journal.jsonl` 不含 `type=="assistant"` 行，解析时
/// 会被 `sync_single_file` 天然跳过，因此这里无需按文件名过滤。
fn collect_jsonl_files(projects_dir: &Path, errors: &mut Vec<String>) -> Vec<PathBuf> {
    let mut files = Vec::new();

    for path in read_dir_entries(projects_dir, errors) {
        if !path.is_dir() {
            continue;
        }
        // 每个项目目录下的 .jsonl 文件
        for sub_path in read_dir_entries(&path, errors) {
            if sub_path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                // 主会话 JSONL 文件
                files.push(sub_path);
            } else if sub_path.is_dir() {
                // 扫描子 agent 目录: 项目/SESSION_ID/subagents/*.jsonl
                let subagents_dir = sub_path.join("subagents");
                if subagents_dir.is_dir() {
                    push_jsonl_children(&subagents_dir, &mut files, errors);

                    // 额外下探 Workflow 子 agent:
                    // 项目/SESSION_ID/subagents/workflows/wf_<ID>/*.jsonl
                    let workflows_dir = subagents_dir.join("workflows");
                    if workflows_dir.is_dir() {
                        for wf_path in read_dir_entries(&workflows_dir, errors) {
                            if wf_path.is_dir() {
                                push_jsonl_children(&wf_path, &mut files, errors);
                            }
                        }
                    }
                }
            }
        }
    }

    files
}

/// 将 `dir` 下直接子层的所有 `.jsonl` 文件追加到 `files`（不递归）。
fn push_jsonl_children(dir: &Path, files: &mut Vec<PathBuf>, errors: &mut Vec<String>) {
    for path in read_dir_entries(dir, errors) {
        if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            files.push(path);
        }
    }
}

/// 单文件同步结果
#[derive(Debug, Default)]
struct ClaudeFileSync {
    imported: u32,
    skipped: u32,
    /// 文件尾部有未以 `\n` 终结的残段（写入方可能正在追加）。残段若能
    /// 解析成功仍会导入（request_id 去重防重复），但游标不越过它，
    /// 待下轮补全后重新确认。
    incomplete_tail: bool,
    /// 解析中途 IO 读错误。已提交部分照常入库、游标盖旧 mtime 让下轮
    /// 续读，但必须向上层报告：手动同步没有"下一轮"，静默返回会让用户
    /// 把未读完的文件当成同步成功。
    read_error: Option<String>,
    /// 检测到外部截断/重写、游标已钉至当前 EOF（值为原因描述）。旧区间
    /// 被永久跳过以防已剪明细双算——这不是 deferred（下轮不会重试），
    /// 必须走 errors 上报让用户知道发生了不可恢复的跳过。
    pinned_rewrite: Option<&'static str>,
}

/// 游标边界指纹覆盖的尾部字节数（与 Pi 的 `REVISION_TAIL_BYTES` 同值）。
const TAIL_FINGERPRINT_BYTES: i64 = 4096;

/// 游标边界前尾部字节的指纹。域标签防止与其他用途的哈希混淆。
fn claude_tail_fingerprint(tail: &[u8]) -> i64 {
    let mut hasher = Sha256::new();
    hasher.update(b"claude-session-tail-v1");
    hasher.update(tail);
    let digest = hasher.finalize();
    i64::from(u32::from_be_bytes(
        digest[..4].try_into().unwrap_or_default(),
    ))
}

/// 读取 `end` 之前最多 [`TAIL_FINGERPRINT_BYTES`] 字节；返回后文件位置
/// 恰好停在 `end`，增量路径可直接从这里继续读。
fn read_tail_before(file: &mut fs::File, end: i64) -> Result<Vec<u8>, AppError> {
    let len = end.clamp(0, TAIL_FINGERPRINT_BYTES);
    let mut tail = vec![0u8; len as usize];
    file.seek(SeekFrom::Start((end - len) as u64))
        .map_err(|e| AppError::Config(format!("无法定位文件偏移: {e}")))?;
    if len > 0 {
        file.read_exact(&mut tail)
            .map_err(|e| AppError::Config(format!("无法读取游标边界尾部: {e}")))?;
    }
    Ok(tail)
}

/// 向滚动尾部缓冲追加已提交的行字节，只保留末尾指纹窗口大小。
fn push_committed_tail(tail_buf: &mut Vec<u8>, bytes: &[u8]) {
    tail_buf.extend_from_slice(bytes);
    let max = TAIL_FINGERPRINT_BYTES as usize;
    if tail_buf.len() > max {
        tail_buf.drain(..tail_buf.len() - max);
    }
}

/// 同步单个 JSONL 文件。
///
/// 增量语义：游标是字节偏移（`last_byte_offset`），文件追加时 seek 到
/// 游标只读新增尾部，避免活跃会话文件每轮被整文件重读。游标只推进到
/// 最后一个完整行（以 `\n` 结尾）之后——按行号计数的旧游标会把未写完
/// 的半行也计入，导致该行补全后被跳过、记录永久丢失。
///
/// `last_byte_offset` 为 NULL（升级前的行号游标）时按旧行号跳过前 L 行、
/// 转换为字节位置后继续增量。不能回退全量重读：`rollup_and_prune` 会把
/// 30 天前的明细汇总后删除，request_id 去重只查明细表、对已剪条目失明，
/// 重导会在下次 rollup 时二次累加、永久放大统计。代价是旧行号游标半行
/// bug 吞掉的历史行无法找回（无持久账本时与已剪条目不可区分，双算比
/// 丢行更糟）。
///
/// 同一双算风险决定了对非追加变化（Claude Code 正常路径纯追加，此情形
/// 只来自外部干预）的处理：截断（游标超过文件大小）与重写（游标边界前
/// 尾部指纹失配——同尺寸/更大的替换靠 size 检测不出来）都把游标钉到
/// 当前 EOF、不重放任何旧区间，之后的追加恢复正常增量。
fn sync_single_file(
    db: &Database,
    file_path: &Path,
    cursor: Option<&SyncCursor>,
) -> Result<ClaudeFileSync, AppError> {
    let file_path_str = file_path.to_string_lossy().to_string();

    // 获取文件元数据
    let metadata = fs::metadata(file_path)
        .map_err(|e| AppError::Config(format!("无法读取文件元数据: {e}")))?;
    let file_modified = metadata_modified_nanos(&metadata);
    let file_size = metadata.len() as i64;

    let last_modified = cursor.map_or(0, |c| c.last_modified);
    let last_byte_offset = cursor.and_then(|c| c.last_byte_offset);
    let last_fingerprint = cursor.and_then(|c| c.last_tail_fingerprint);

    // 文件未变化则跳过
    if file_modified <= last_modified {
        return Ok(ClaudeFileSync::default());
    }

    let mut file =
        fs::File::open(file_path).map_err(|e| AppError::Config(format!("无法打开文件: {e}")))?;

    // 非追加变化检测（仅字节游标路径）。检出后游标钉到当前 EOF、旧偏移
    // 一概不重放（见函数文档：重放会把已剪明细双算进汇总）。指纹为 NULL
    // （升级存量行转换后的首轮之前）时无从校验，按纯追加处理——这是旧
    // 行号游标本就存在的暴露面，首轮写入后即有指纹。
    let mut chain = ChainNodes::new();
    let mut timings: HashMap<String, MessageTiming> = HashMap::new();
    let (start_byte, legacy_lines, mut tail_buf) = match last_byte_offset {
        Some(offset) => {
            let truncated = !(0..=file_size).contains(&offset);
            // seed 同时用于指纹校验与滚动尾部缓冲；读取后文件位置恰好
            // 停在 offset，无需再显式 seek
            let seed = if truncated {
                None
            } else {
                Some(read_tail_before(&mut file, offset)?)
            };
            let rewritten = match (&seed, last_fingerprint) {
                (Some(seed), Some(expected)) => claude_tail_fingerprint(seed) != expected,
                _ => false,
            };
            if truncated || rewritten {
                let reason = if truncated { "截断" } else { "重写" };
                log::warn!(
                    "[SESSION-SYNC] 文件被外部{reason}，游标钉至 EOF、不重放旧区间: {}",
                    file_path.display()
                );
                let tail = read_tail_before(&mut file, file_size)?;
                let fingerprint = claude_tail_fingerprint(&tail);
                let conn = lock_conn!(db.conn);
                update_claude_sync_state_on_conn(
                    &conn,
                    &file_path_str,
                    file_modified,
                    file_size,
                    Some(fingerprint),
                )?;
                return Ok(ClaudeFileSync {
                    pinned_rewrite: Some(reason),
                    ..Default::default()
                });
            }
            read_chain_seed(&mut file, offset, &mut chain, &mut timings)?;
            (offset, 0, seed.unwrap_or_default())
        }
        // 旧行号游标：从头按行转换（下方转换段），tail 缓冲从空积累
        None => (
            0,
            cursor.map_or(0, |c| c.last_line_offset.max(0)),
            Vec::new(),
        ),
    };

    let mut reader = BufReader::new(file);

    // 游标只推进到最后一个完整行之后
    let mut committed_offset = start_byte;
    let mut incomplete_tail = false;
    let mut buf: Vec<u8> = Vec::new();

    // 旧行号 → 字节位置转换：只数字节不解析不导入。旧 `lines()` 把无换行
    // 的尾段也计入行号，这里 read_until 的每次返回同样计一行，字节位置与
    // 旧游标精确对齐。文件行数不足 L（截断）时停在 EOF，等价旧游标对
    // 截断文件的"新内容行号偏小被跳过"语义。转换必须完整走完才能写游标：
    // 中途读错误若照常落库，last_line_offset 会被清 0、剩余待跳行数丢失，
    // 下轮会把旧代码已导入过的行当新行重导——所以这里出错直接整文件失败。
    let mut skipped_legacy_lines: i64 = 0;
    while skipped_legacy_lines < legacy_lines {
        buf.clear();
        let read = reader
            .read_until(b'\n', &mut buf)
            .map_err(|e| AppError::Config(format!("转换旧行号游标失败: {e}")))?;
        if read == 0 {
            break;
        }
        push_committed_tail(&mut tail_buf, &buf);
        committed_offset += read as i64;
        skipped_legacy_lines += 1;
    }

    let mut read_error: Option<String> = None;
    let mut messages: HashMap<String, ParsedAssistantUsage> = HashMap::new();
    let mut current_session_id: Option<String> = None;

    loop {
        buf.clear();
        let read = match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                // IO 错误：已提交的部分照常入库；游标写旧 mtime 让下轮
                // mtime 门放行、从 committed_offset 续读（见写入处）。
                // 错误消息带回上层：手动同步没有下一轮，须让用户看到
                read_error = Some(e.to_string());
                break;
            }
        };
        if buf.ends_with(b"\n") {
            push_committed_tail(&mut tail_buf, &buf);
            committed_offset += read as i64;
        } else {
            incomplete_tail = true;
        }

        if buf.iter().all(u8::is_ascii_whitespace) {
            continue;
        }

        let value: serde_json::Value = match serde_json::from_slice(&buf) {
            Ok(v) => v,
            Err(_) => continue,
        };

        // 提取 session ID (从 system 或首条消息)
        if current_session_id.is_none() {
            if let Some(sid) = value.get("sessionId").and_then(|v| v.as_str()) {
                current_session_id = Some(sid.to_string());
            }
        }

        // 每一行都记进对话链，估算请求耗时时沿它找起点
        record_chain_node(&mut chain, &value);

        // 只处理 assistant 类型的消息
        if value.get("type").and_then(|t| t.as_str()) != Some("assistant") {
            continue;
        }

        let message = match value.get("message") {
            Some(m) => m,
            None => continue,
        };

        let msg_id = match message.get("id").and_then(|v| v.as_str()) {
            Some(id) => id.to_string(),
            None => continue,
        };

        record_block_timing(&mut timings, &value, &msg_id);

        let usage = match message.get("usage") {
            Some(u) => u,
            None => continue,
        };

        let parsed = ParsedAssistantUsage {
            input_reported: usage
                .get("input_tokens")
                .and_then(serde_json::Value::as_u64)
                .is_some(),
            output_reported: usage
                .get("output_tokens")
                .and_then(serde_json::Value::as_u64)
                .is_some(),
            cache_read_reported: usage
                .get("cache_read_input_tokens")
                .and_then(serde_json::Value::as_u64)
                .is_some(),
            cache_creation_reported: usage
                .get("cache_creation_input_tokens")
                .and_then(serde_json::Value::as_u64)
                .is_some(),
            message_id: msg_id.clone(),
            model: message
                .get("model")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string(),
            input_tokens: usage
                .get("input_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            output_tokens: usage
                .get("output_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            cache_read_tokens: usage
                .get("cache_read_input_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            cache_creation_tokens: usage
                .get("cache_creation_input_tokens")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32,
            stop_reason: message
                .get("stop_reason")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            timestamp: value
                .get("timestamp")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            session_id: current_session_id.clone(),
        };

        // 按 message.id 逐字段合并：保留完整元数据（优先有 stop_reason）并对各 token 维度取已知最大值
        match messages.get_mut(&msg_id) {
            None => {
                messages.insert(msg_id, parsed);
            }
            Some(existing) => {
                *existing = merge_assistant_usage(existing, &parsed);
            }
        }
    }

    // 写入数据库：单次取锁 + 事务，插入与游标推进原子提交，
    // 避免逐条插入时反复抢占连接锁
    let mut imported: u32 = 0;
    let mut skipped: u32 = 0;

    let conn = lock_conn!(db.conn);
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| AppError::Database(format!("启动会话用量导入事务失败: {e}")))?;

    for msg in messages.values() {
        // 只要产生了真实计费 token 就导入，不再强制要求 stop_reason 或 output>0。
        //
        // Anthropic 在受理请求时即对 input + cache_read + cache_creation 计费
        // （这些在请求开始就确定），output 按实际生成量计。Workflow / 子 agent 的
        // 并行短命请求经常只写了 message_start 快照（output=1、stop_reason=None）
        // 却没有写最终块，但其 cache/input 成本已被真实计费。旧逻辑用 stop_reason
        // 非空 + output>0 双重过滤，会把这类请求整条丢弃，实测系统性低估约 4.1%，
        // 且 92% 集中在 workflow/subagent。这里改为「任一计费维度 > 0 即导入」。
        //
        // 去重选择逻辑（上方按 message.id 取 stop_reason 优先 / output 最大者）保持
        // 不变：它选出的代表行的 input/cache 本就准确；request_id = session:msg_id
        // 主键 + INSERT OR IGNORE 保证一个 message 仍只落库一次，放宽 gate 不会双算。
        let has_billable_tokens = msg.input_tokens > 0
            || msg.output_tokens > 0
            || msg.cache_read_tokens > 0
            || msg.cache_creation_tokens > 0;
        let completed_measurement =
            msg.stop_reason.is_some() && msg.input_reported && msg.output_reported;
        if !has_billable_tokens && !completed_measurement {
            continue;
        }

        let request_id = format!(
            "{}{}",
            crate::proxy::usage::parser::SESSION_REQUEST_ID_PREFIX,
            msg.message_id
        );

        // 耗时估算：只给写完整了的回复算（有 stop_reason），而且要看得到它的第一块
        // （这一批里，或游标前的回看窗口里），否则起点对不上
        let latency_ms = timings
            .get(&msg.message_id)
            .filter(|timing| msg.stop_reason.is_some() && timing.starts_at_first_block)
            .and_then(|timing| {
                let start_ms = resolve_request_start_ms(&chain, timing.first_parent)?;
                estimated_latency_ms(start_ms, timing.end_ms?)
            });

        match upsert_session_log_entry_on_conn(&tx, &request_id, msg, latency_ms) {
            // 补全已有的行也算进 imported：数据变了，界面要跟着刷新
            Ok(SessionRowOutcome::Inserted | SessionRowOutcome::Updated) => imported += 1,
            Ok(SessionRowOutcome::Skipped) => skipped += 1,
            Err(e) => {
                log::warn!("[SESSION-SYNC] 插入失败 ({}): {e}", msg.message_id);
                skipped += 1;
            }
        }
    }

    // 更新同步状态（字节游标）。读错误时盖旧 mtime 而非当前值：盖当前值
    // 会让下轮在 mtime 门被跳过，未读完的完整行要等文件再次变化才有机会。
    // incomplete_tail 无需此处理——半行补全必然伴随 append 抬高 mtime。
    let stamped_modified = if read_error.is_some() {
        last_modified
    } else {
        file_modified
    };
    // tail_buf 始终恰好是 committed_offset 前的末段字节：增量路径以边界
    // seed 起始，之后只在游标推进（完整行）时追加
    let fingerprint = claude_tail_fingerprint(&tail_buf);
    update_claude_sync_state_on_conn(
        &tx,
        &file_path_str,
        stamped_modified,
        committed_offset,
        Some(fingerprint),
    )?;
    tx.commit()
        .map_err(|e| AppError::Database(format!("提交会话用量导入事务失败: {e}")))?;

    Ok(ClaudeFileSync {
        imported,
        skipped,
        incomplete_tail,
        read_error,
        pinned_rewrite: None,
    })
}

/// 写入 Claude 路径的字节游标。`last_line_offset` 固定写 0：字节游标语义
/// 下行号不再维护，置 0 明确表示"行号游标不可用"。
fn update_claude_sync_state_on_conn(
    conn: &rusqlite::Connection,
    file_path: &str,
    last_modified: i64,
    byte_offset: i64,
    tail_fingerprint: Option<i64>,
) -> Result<(), AppError> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_log_sync
             (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset,
              last_tail_fingerprint)
         VALUES (?1, ?2, 0, ?3, ?4, ?5)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            file_path,
            last_modified,
            now,
            byte_offset,
            tail_fingerprint
        ])
    })
    .map_err(|e| AppError::Database(format!("更新同步状态失败: {e}")))?;
    Ok(())
}

/// 获取 session_log_sync 表中某条目的同步进度。
///
/// 生产路径已改为 [`load_sync_cursors`] 批量预取；保留此单行查询给测试
/// 断言游标状态用。
#[cfg(test)]
pub(crate) fn get_sync_state(db: &Database, file_path: &str) -> Result<(i64, i64), AppError> {
    let conn = lock_conn!(db.conn);
    let result = conn.query_row(
        "SELECT last_modified, last_line_offset FROM session_log_sync WHERE file_path = ?1",
        rusqlite::params![file_path],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
    );
    Ok(result.unwrap_or((0, 0)))
}

/// 返回文件 mtime 的纳秒时间戳。
///
/// `session_log_sync.last_modified` 旧数据是秒级时间戳；新写入纳秒值不需要
/// schema 迁移，旧值会自然触发一次增量重扫，并继续依赖行 offset 避免重复导入。
pub(crate) fn metadata_modified_nanos(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// 更新 session_log_sync 表中某条目的同步进度。
///
/// Shared by all session_usage_* parsers.
pub(crate) fn update_sync_state(
    db: &Database,
    file_path: &str,
    last_modified: i64,
    last_offset: i64,
) -> Result<(), AppError> {
    let conn = lock_conn!(db.conn);
    update_sync_state_on_conn(&conn, file_path, last_modified, last_offset)
}

/// [`update_sync_state`] 的免锁版本，供调用方在已持锁的事务内把游标推进
/// 与数据插入绑成原子提交。
pub(crate) fn update_sync_state_on_conn(
    conn: &rusqlite::Connection,
    file_path: &str,
    last_modified: i64,
    last_offset: i64,
) -> Result<(), AppError> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
         VALUES (?1, ?2, ?3, ?4)",
    )
    .and_then(|mut stmt| stmt.execute(rusqlite::params![file_path, last_modified, last_offset, now]))
    .map_err(|e| AppError::Database(format!("更新同步状态失败: {e}")))?;
    Ok(())
}

/// 查询持久会话去重账本，判断精确 `(data_source, request_id)` 是否已存在。
pub(crate) fn is_exact_request_id_deduped_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    request_id: &str,
) -> Result<bool, AppError> {
    conn.prepare_cached(
        "SELECT EXISTS(
             SELECT 1 FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2
         )",
    )
    .and_then(|mut stmt| {
        stmt.query_row(rusqlite::params![data_source, request_id], |row| row.get(0))
    })
    .map_err(|e| AppError::Database(format!("查询会话精确去重账本失败: {e}")))
}

/// 查询持久会话去重账本，判断消息是否已入账或已去重跳过。
///
/// `proxy_request_logs` 在 30 天归档后会删除旧明细，因此必须查此持久账本防止
/// 文件 mtime / 会话更新时间变化后把已归档的历史消息再次导入、永久双算：
/// - 首先按精确 `(data_source, request_id)` 命中；
/// - 回退语义匹配仅匹配**已归档（不再存活于 `proxy_request_logs`）**的账本行，
///   绝不把同一碰撞组里仍在存活的兄弟行误当成当前请求的已归档匹配。
pub(crate) fn is_session_usage_deduped_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    request_id: &str,
    semantic_id: &str,
    has_entry_id: bool,
) -> Result<bool, AppError> {
    if is_exact_request_id_deduped_on_conn(conn, data_source, request_id)? {
        return Ok(true);
    }

    if !has_entry_id {
        conn.prepare_cached(
            "SELECT EXISTS(
                 SELECT 1 FROM session_usage_dedup d
                 WHERE d.data_source = ?1
                   AND d.semantic_id = ?2
                   AND NOT EXISTS (
                       SELECT 1 FROM proxy_request_logs l
                       WHERE l.request_id = d.request_id
                   )
             )",
        )
        .and_then(|mut stmt| {
            stmt.query_row(rusqlite::params![data_source, semantic_id], |row| {
                row.get(0)
            })
        })
        .map_err(|e| AppError::Database(format!("查询会话语义去重账本失败: {e}")))
    } else {
        conn.prepare_cached(
            "SELECT EXISTS(
                 SELECT 1 FROM session_usage_dedup d
                 WHERE d.data_source = ?1
                   AND d.semantic_id = ?2
                   AND d.has_entry_id = 0
                   AND NOT EXISTS (
                       SELECT 1 FROM proxy_request_logs l
                       WHERE l.request_id = d.request_id
                   )
             )",
        )
        .and_then(|mut stmt| {
            stmt.query_row(rusqlite::params![data_source, semantic_id], |row| {
                row.get(0)
            })
        })
        .map_err(|e| AppError::Database(format!("查询会话历史回退去重账本失败: {e}")))
    }
}

/// 解析 `session_usage_dedup.semantic_id` 所指向的真实目标 `request_id` 表达式（兼容 `BindLegacyUnknown`
/// 迁移至回退键时写入的 `gemini_session_forwarded:` 显式转发前缀：Pass-14 P1 #11）。
pub(crate) const DEDUP_FORWARDING_TARGET_SQL: &str = "CASE
    WHEN d.semantic_id GLOB 'gemini_session_forwarded:*' THEN substr(d.semantic_id, 26)
    ELSE d.semantic_id
END";

/// 判定 `session_usage_dedup` 中的记录是否为允许将 `semantic_id` 视作存活迁移转发指针的历史非稳定源键
/// （使用大小写敏感且 `_` 为字面下划线的 `GLOB` 匹配精确起始前缀，避免包含 `legacy` / `semantic` / `prune_bound`
/// 子串的真实 `prompt_id` 被误伤：Pass-12 P1 #1 & Pass-14 P1 #11/#12）。
pub(crate) const DEDUP_FORWARDING_ALIAS_SQL: &str = "(
    (
        d.request_id GLOB 'gemini_session:*:fallback:*'
        OR (
            d.request_id GLOB 'gemini_session:*:unknown'
            AND (
                d.semantic_id GLOB 'gemini_session_forwarded:*'
                OR (
                    d.semantic_id GLOB 'gemini_session:*'
                    AND d.semantic_id NOT GLOB 'gemini_session:*:fallback:*'
                )
            )
        )
        OR d.request_id GLOB 'grok_session:*:fallback:*'
        OR d.request_id GLOB 'grok_session:*:unknown'
        OR d.request_id GLOB 'grok_session:*:idx[0-9]*'
    )
    AND (
        CASE
            WHEN d.semantic_id GLOB 'gemini_session_forwarded:*' THEN substr(d.semantic_id, 26)
            ELSE d.semantic_id
        END
    ) != d.request_id
    AND (
        d.semantic_id GLOB 'gemini_session:*'
        OR d.semantic_id GLOB 'gemini_session_forwarded:*'
        OR d.semantic_id GLOB 'grok_session:*'
        OR d.semantic_id GLOB 'grok_session_ambiguous:*'
    )
)";

/// 剥离剪枝归档时附加在 `semantic_id` 尾部的 `\x1f<in>:<out>:<cr>` 计数器后缀。
pub(crate) fn strip_dedup_counter_suffix(sem_id: &str) -> &str {
    sem_id.split_once('\x1f').map_or(sem_id, |(base, _)| base)
}

/// 从 `semantic_id`（`\x1f<in>:<out>:<cr>` 后缀或 `*_prune_bound:...:<in>:<out>:<cr>`）提取精确计数器。
pub(crate) fn parse_dedup_counters(sem_id: &str) -> Option<(u32, u32, u32)> {
    if let Some((_, tail)) = sem_id.split_once('\x1f') {
        let mut it = tail.split(':');
        let cin = it.next()?.parse::<u32>().ok()?;
        let cout = it.next()?.parse::<u32>().ok()?;
        let ccr = it.next()?.parse::<u32>().ok()?;
        if it.next().is_none() {
            return Some((cin, cout, ccr));
        }
    }
    let rest = sem_id
        .strip_prefix("gemini_session_prune_bound:")
        .or_else(|| sem_id.strip_prefix("grok_session_prune_bound:"))?;
    let mut rsplit = rest.rsplitn(4, ':');
    let ccr = rsplit.next()?.parse::<u32>().ok()?;
    let cout = rsplit.next()?.parse::<u32>().ok()?;
    let cin = rsplit.next()?.parse::<u32>().ok()?;
    let _head = rsplit.next()?;
    Some((cin, cout, ccr))
}

/// 严格校验带 `#<十进制rank>` 的键在 `ranked_prefix` 之后必须是纯十进制数字并紧接某个 `allowed_suffixes` 完整后缀，
/// 杜绝 `<fp>#1:vendor:M` 被后缀 `:M` 误匹配（Pass-14 P1 #13）。
pub(crate) fn matches_ranked_dedup_key(
    key: &str,
    ranked_prefix: &str,
    allowed_suffixes: &[&str],
) -> bool {
    let Some(rest) = key.strip_prefix(ranked_prefix) else {
        return false;
    };
    allowed_suffixes.iter().any(|suffix| {
        rest.strip_suffix(suffix)
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
    })
}

pub(crate) fn is_lower_hex_of_len(s: &str, expected_len: usize) -> bool {
    s.len() == expected_len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn split_optional_decimal_rank(s: &str) -> Option<&str> {
    match s.split_once('#') {
        Some((base, digits)) => {
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                Some(base)
            } else {
                None
            }
        }
        None => Some(s),
    }
}

pub(crate) fn is_dedup_forwarding_alias_row(
    data_source: &str,
    req_id: &str,
    raw_sem: Option<&str>,
    has_entry: Option<bool>,
) -> bool {
    if has_entry != Some(true) {
        return false;
    }
    let Some(sem) = raw_sem else {
        return false;
    };
    let target = sem.strip_prefix("gemini_session_forwarded:").unwrap_or(sem);
    if target == req_id {
        return false;
    }
    match data_source {
        "grok_session" => {
            target.starts_with("grok_session:") || target.starts_with("grok_session_ambiguous:")
        }
        "gemini_session" => target.starts_with("gemini_session:"),
        _ => false,
    }
}

/// 严格按账本身份与生成键精确语法判定 `req_id` 是否为系统自动生成的无 ID 回退主键，
/// 绝不用 `.contains(":fallback:")` 子串误判字面 `prompt_id == "fallback"` 或 `"turn:fallback:child"`（Pass-15 P1 #6）。
pub(crate) fn is_generated_fallback_request_id(
    data_source: &str,
    req_id: &str,
    owner_has_entry_id: Option<bool>,
) -> bool {
    if let Some(has_id) = owner_has_entry_id {
        return !has_id;
    }
    is_syntactic_generated_fallback_key(data_source, req_id)
}

pub(crate) fn is_syntactic_generated_fallback_key(data_source: &str, req_id: &str) -> bool {
    match data_source {
        "grok_session" => {
            let Some(rest) = req_id.strip_prefix("grok_session:") else {
                return false;
            };
            let mut search_from = 0usize;
            while let Some(rel) = rest[search_from..].find(":fallback:") {
                let pos = search_from + rel;
                let sid_part = &rest[..pos];
                let after_fb = &rest[pos + ":fallback:".len()..];
                if !sid_part.is_empty() {
                    if let Some((fp_and_rank, model_part)) = after_fb.split_once(':') {
                        if !model_part.is_empty()
                            && split_optional_decimal_rank(fp_and_rank)
                                .is_some_and(|fp| is_lower_hex_of_len(fp, 64))
                        {
                            return true;
                        }
                    }
                }
                search_from = pos + 1;
            }
            false
        }
        "gemini_session" => {
            let Some(rest) = req_id.strip_prefix("gemini_session:") else {
                return false;
            };
            let mut search_from = 0usize;
            while let Some(rel) = rest[search_from..].find(":fallback:") {
                let pos = search_from + rel;
                let sid_part = &rest[..pos];
                let after_fb = &rest[pos + ":fallback:".len()..];
                if !sid_part.is_empty() {
                    if let Some((ts_part, content_and_rank)) = after_fb.split_once(':') {
                        let valid_ts = ts_part == "nots" || is_lower_hex_of_len(ts_part, 24);
                        if valid_ts
                            && split_optional_decimal_rank(content_and_rank)
                                .is_some_and(|ch| is_lower_hex_of_len(ch, 32))
                        {
                            return true;
                        }
                    }
                }
                search_from = pos + 1;
            }
            false
        }
        _ => false,
    }
}

pub(crate) fn extract_grok_owner_exact_model<'a>(
    owner_id: &'a str,
    owner_sem: Option<&'a str>,
) -> Option<&'a str> {
    if let Some(raw_sem) = owner_sem {
        let clean_sem = strip_dedup_counter_suffix(raw_sem);
        if let Some(model) = clean_sem.strip_prefix("grok_session_model:") {
            return (!model.is_empty()).then_some(model);
        }
        if let Some(rest) = clean_sem.strip_prefix("grok_session_semantic:") {
            let (_, model) = rest.split_once(':')?;
            return Some(model);
        }
        if let Some(rest) = clean_sem.strip_prefix("grok_session_prune_bound:") {
            let (_, after_fp) = rest.split_once(':')?;
            let mut rs = after_fp.rsplitn(4, ':');
            let _ = (rs.next()?, rs.next()?, rs.next()?);
            return rs.next();
        }
    }
    owner_id.rsplit_once(':').map(|(_, m)| m)
}

/// 列出曾由存活迁移/晋升链接到 `target_request_id` 的全部旧回退键。
/// 直接使用二级索引 `idx_session_usage_dedup_semantic (data_source, semantic_id, has_entry_id)` 等值/IN 定位，
/// 消除表达式 `CASE ... substr(...)` 导致的分区全表扫描（Pass-15 P2 #7）。
pub(crate) fn list_linked_dedup_aliases_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    target_request_id: &str,
) -> Result<Vec<String>, AppError> {
    if data_source == "gemini_session" {
        let forwarded_target = format!("gemini_session_forwarded:{target_request_id}");
        let sql = format!(
            "SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id IN (?2, ?3)
               AND d.has_entry_id = 1
               AND {DEDUP_FORWARDING_ALIAS_SQL}"
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let mapped = stmt
            .query_map(
                rusqlite::params![data_source, target_request_id, &forwarded_target],
                |row| row.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询关联旧回退账本键失败: {e}")))?;
        Ok(mapped)
    } else {
        let sql = format!(
            "SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id = ?2
               AND d.has_entry_id = 1
               AND {DEDUP_FORWARDING_ALIAS_SQL}"
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let mapped = stmt
            .query_map(rusqlite::params![data_source, target_request_id], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询关联旧回退账本键失败: {e}")))?;
        Ok(mapped)
    }
}

/// 按 1 对 1 认领语义检查精确 `(data_source, request_id)` 是否已**归档**
/// （存在于 `session_usage_dedup` 且本身及其真实转发目标均不再存活于 `proxy_request_logs`），
/// 并将其本身及关联旧回退键全部记入 `claimed_dedup_ids`（及可选 `retired_occupied_ids`，避免重复二次查询：Pass-15 P2 #7）。
pub(crate) fn try_claim_exact_archived_dedup_with_retired_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    request_id: &str,
    claimed_dedup_ids: &mut HashSet<String>,
    mut retired_occupied_ids: Option<&mut HashSet<String>>,
) -> Result<bool, AppError> {
    if claimed_dedup_ids.contains(request_id) {
        return Ok(false);
    }
    let sql = format!(
        "SELECT EXISTS(
             SELECT 1 FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.request_id = ?2
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
                      OR ({DEDUP_FORWARDING_ALIAS_SQL}
                          AND l.request_id = ({DEDUP_FORWARDING_TARGET_SQL}))
               )
         )"
    );
    let exists: bool = conn
        .prepare_cached(&sql)
        .and_then(|mut stmt| {
            stmt.query_row(rusqlite::params![data_source, request_id], |row| row.get(0))
        })
        .map_err(|e| AppError::Database(format!("查询已归档精确去重账本失败: {e}")))?;
    if !exists {
        return Ok(false);
    }
    claimed_dedup_ids.insert(request_id.to_string());
    // 同步认领曾由存活迁移链接到此稳定 ID 的旧回退账本键
    for old_id in list_linked_dedup_aliases_on_conn(conn, data_source, request_id)? {
        if let Some(ref mut retired) = retired_occupied_ids {
            retired.insert(old_id.clone());
        }
        claimed_dedup_ids.insert(old_id);
    }
    Ok(true)
}

pub(crate) fn try_claim_exact_archived_dedup_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    request_id: &str,
    claimed_dedup_ids: &mut HashSet<String>,
) -> Result<bool, AppError> {
    try_claim_exact_archived_dedup_with_retired_on_conn(
        conn,
        data_source,
        request_id,
        claimed_dedup_ids,
        None,
    )
}

/// 按 1 对 1 认领语义检查精确 `(data_source, request_id)` 是否为**尚未退役升级的已归档占位行**
/// （存在于 `session_usage_dedup`、非指向其它主键的转发别名，且本身不在 `proxy_request_logs` 中：Pass-13 P1 #2）。
pub(crate) fn try_claim_unretired_archived_unknown_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    request_id: &str,
    claimed_dedup_ids: &mut HashSet<String>,
) -> Result<bool, AppError> {
    if claimed_dedup_ids.contains(request_id) {
        return Ok(false);
    }
    let sql = format!(
        "SELECT EXISTS(
             SELECT 1 FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.request_id = ?2
               AND NOT {DEDUP_FORWARDING_ALIAS_SQL}
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
               )
         )"
    );
    let exists: bool = conn
        .prepare_cached(&sql)
        .and_then(|mut stmt| {
            stmt.query_row(rusqlite::params![data_source, request_id], |row| row.get(0))
        })
        .map_err(|e| AppError::Database(format!("查询未退役归档 unknown 账本失败: {e}")))?;
    if !exists {
        return Ok(false);
    }
    claimed_dedup_ids.insert(request_id.to_string());
    Ok(true)
}

#[derive(Debug, Clone)]
pub(crate) struct ArchivedLinkedOwner {
    pub owner_id: String,
    pub aliases: Vec<String>,
    pub counters: Option<(u32, u32, u32)>,
}

/// 加载当前碰撞组下全部尚未被认领且已归档（别名与目标稳定所有者均不在 `proxy_request_logs` 中）的关联稳定所有者，
/// 同时返回该组全部已退役归档别名以便回退键分配避开旧槽位（Pass-14 P1 #3/#4/#5/#6/#8/#13）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn load_unclaimed_archived_linked_owners_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    model_filter: Option<&str>,
    base_fallback_id: &str,
    alt_base_fallback_id: Option<&str>,
    ranked_alias_prefix: &str,
    allowed_alias_suffixes: &[&str],
    claimed_dedup_ids: &HashSet<String>,
) -> Result<(Vec<ArchivedLinkedOwner>, Vec<String>), AppError> {
    let alt = alt_base_fallback_id.unwrap_or(base_fallback_id);
    let ranked_upper = binary_prefix_upper_bound(ranked_alias_prefix);
    let branch_sql = format!(
        "SELECT d.request_id AS alias_id,
                ({DEDUP_FORWARDING_TARGET_SQL}) AS target_id,
                o.semantic_id,
                o.has_entry_id
         FROM session_usage_dedup d
         LEFT JOIN session_usage_dedup o
           ON o.data_source = d.data_source
          AND o.request_id = ({DEDUP_FORWARDING_TARGET_SQL})
         WHERE d.data_source = ?1
           AND d.has_entry_id = 1
           AND {DEDUP_FORWARDING_ALIAS_SQL}"
    );
    let not_live_sql = format!(
        "AND NOT EXISTS (
             SELECT 1 FROM proxy_request_logs l
             WHERE l.request_id = d.request_id
                OR l.request_id = ({DEDUP_FORWARDING_TARGET_SQL})
         )"
    );
    let sql = format!(
        "{branch_sql}
           AND d.request_id IN (?2, ?3)
           {not_live_sql}
         UNION ALL
         {branch_sql}
           AND d.request_id >= ?4
           AND d.request_id < ?5
           {not_live_sql}"
    );
    type RawRow = (String, String, Option<String>, Option<i64>);
    let mut rows: Vec<RawRow> = {
        let mut stmt = conn.prepare_cached(&sql)?;
        let mapped = stmt
            .query_map(
                rusqlite::params![
                    data_source,
                    base_fallback_id,
                    alt,
                    ranked_alias_prefix,
                    &ranked_upper
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询碰撞组已归档关联所有者失败: {e}")))?;
        mapped
    };
    rows.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));

    let mut retired_aliases: Vec<String> = Vec::new();
    let mut owner_order: Vec<String> = Vec::new();
    let mut by_owner: HashMap<String, ArchivedLinkedOwner> = HashMap::new();

    for (alias_id, owner_id, owner_sem, owner_has_entry_raw) in rows {
        let alias_matches = alias_id == base_fallback_id
            || alias_id == alt
            || matches_ranked_dedup_key(&alias_id, ranked_alias_prefix, allowed_alias_suffixes);
        if !alias_matches {
            continue;
        }
        retired_aliases.push(alias_id.clone());
        if owner_id.starts_with("grok_session_ambiguous:") {
            continue;
        }
        let owner_has_entry = owner_has_entry_raw.map(|v| v != 0);
        if is_generated_fallback_request_id(data_source, &owner_id, owner_has_entry)
            || is_dedup_forwarding_alias_row(
                data_source,
                &owner_id,
                owner_sem.as_deref(),
                owner_has_entry,
            )
            || claimed_dedup_ids.contains(&owner_id)
            || claimed_dedup_ids.contains(&alias_id)
        {
            continue;
        }
        if let Some(expected_model) = model_filter {
            if extract_grok_owner_exact_model(&owner_id, owner_sem.as_deref())
                != Some(expected_model)
            {
                continue;
            }
        }
        let counters = owner_sem.as_deref().and_then(parse_dedup_counters);
        let entry = by_owner.entry(owner_id.clone()).or_insert_with(|| {
            owner_order.push(owner_id.clone());
            ArchivedLinkedOwner {
                owner_id,
                aliases: Vec::new(),
                counters,
            }
        });
        if entry.counters.is_none() && counters.is_some() {
            entry.counters = counters;
        }
        entry.aliases.push(alias_id);
    }

    let owners = owner_order
        .into_iter()
        .filter_map(|oid| by_owner.remove(&oid))
        .collect();
    Ok((owners, retired_aliases))
}

pub(crate) fn claim_archived_linked_owner_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    owner: &ArchivedLinkedOwner,
    claimed_dedup_ids: &mut HashSet<String>,
    retired_occupied_ids: &mut HashSet<String>,
) -> Result<(), AppError> {
    claimed_dedup_ids.insert(owner.owner_id.clone());
    for alias in &owner.aliases {
        claimed_dedup_ids.insert(alias.clone());
        retired_occupied_ids.insert(alias.clone());
    }
    for linked_old in list_linked_dedup_aliases_on_conn(conn, data_source, &owner.owner_id)? {
        claimed_dedup_ids.insert(linked_old.clone());
        retired_occupied_ids.insert(linked_old);
    }
    Ok(())
}

/// 在碰撞组回退键空间内分配一个既不与存活明细冲突、也不与既有去重账本或本轮已占集合冲突的空闲回退别名键
/// （供 `prune_bound` 晋升稳定 ID 或 Grok `unknown` 拆分为多模型时建立反向链接别名：Pass-14 P1 #3/#6）。
pub(crate) fn allocate_free_fallback_alias_on_conn<F>(
    conn: &rusqlite::Connection,
    data_source: &str,
    rank0_candidate: &str,
    make_ranked: F,
    occupied_sets: &[&HashSet<String>],
) -> Result<String, AppError>
where
    F: Fn(u32) -> String,
{
    let is_free_in_db = |cand: &str| -> Result<bool, AppError> {
        if occupied_sets.iter().any(|s| s.contains(cand)) {
            return Ok(false);
        }
        let in_logs: bool = conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = ?1)")
            .and_then(|mut stmt| stmt.query_row([cand], |r| r.get(0)))
            .map_err(|e| AppError::Database(format!("检查空闲回退别名存活占用失败: {e}")))?;
        if in_logs {
            return Ok(false);
        }
        let in_dedup: bool = conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2)",
            )
            .and_then(|mut stmt| stmt.query_row(rusqlite::params![data_source, cand], |r| r.get(0)))
            .map_err(|e| AppError::Database(format!("检查空闲回退别名账本占用失败: {e}")))?;
        Ok(!in_dedup)
    };

    if is_free_in_db(rank0_candidate)? {
        return Ok(rank0_candidate.to_string());
    }
    let mut rank = 1u32;
    loop {
        let cand = make_ranked(rank);
        if is_free_in_db(&cand)? {
            return Ok(cand);
        }
        rank = rank.saturating_add(1);
    }
}

/// 标记已被存活重命名/迁移至 `new_request_id` 的旧主键（无论是回退键晋升稳定 ID，还是旧版
/// `:unknown` / `idx0` 迁移至新回退键）：将旧主键（及此前指向该旧主键的全部历史退役别名，路径压缩）
/// 记为指向 `new_request_id` 的链接别名 (`has_entry_id = 1`)，使其绝不被误当成独立归档请求，同时写入新键记录。
pub(crate) fn link_migrated_dedup_alias_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    old_request_id: &str,
    new_request_id: &str,
    new_semantic_id: &str,
    new_has_entry_id: bool,
) -> Result<(), AppError> {
    let stored_target = if data_source == "gemini_session"
        && old_request_id.ends_with(":unknown")
        && is_generated_fallback_request_id(data_source, new_request_id, Some(new_has_entry_id))
    {
        format!("gemini_session_forwarded:{new_request_id}")
    } else {
        new_request_id.to_string()
    };
    let forwarded_old = format!("gemini_session_forwarded:{old_request_id}");
    conn.prepare_cached(
        "UPDATE session_usage_dedup
         SET semantic_id = CASE
             WHEN data_source = 'gemini_session'
                  AND request_id GLOB 'gemini_session:*:unknown'
                  AND ?3 GLOB 'gemini_session:*:fallback:*'
             THEN 'gemini_session_forwarded:' || ?3
             ELSE ?3
         END
         WHERE data_source = ?1
           AND (semantic_id = ?2 OR semantic_id = ?4)
           AND has_entry_id = 1
           AND request_id != ?3
           AND (request_id GLOB 'gemini_session:*:fallback:*'
                OR request_id GLOB 'gemini_session:*:unknown'
                OR request_id GLOB 'grok_session:*:fallback:*'
                OR request_id GLOB 'grok_session:*:unknown'
                OR request_id GLOB 'grok_session:*:idx[0-9]*')",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            data_source,
            old_request_id,
            new_request_id,
            &forwarded_old,
        ])
    })
    .map_err(|e| AppError::Database(format!("路径压缩历史迁移回退账本键失败: {e}")))?;
    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, 1)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            data_source,
            old_request_id,
            &stored_target,
        ])
    })
    .map_err(|e| AppError::Database(format!("更新已迁移回退账本键失败: {e}")))?;
    record_session_usage_dedup_on_conn(
        conn,
        data_source,
        new_request_id,
        new_semantic_id,
        new_has_entry_id,
    )
}

pub(crate) type LiveGroupTuple = (String, u32, u32, u32);
pub(crate) type LinkedLiveOwnersResult = (Vec<LiveGroupTuple>, Vec<String>);

/// 查询当前碰撞组在 `session_usage_dedup` 中已退役并链接到 `proxy_request_logs` 存活稳定目标行的别名
/// （Pass-10 P1 #2, Pass-11 P1 #3 & Pass-14 P1 #13）：
/// 严格校验证书 rank 为十进制数字且别名后缀与目标模型完整匹配。
#[allow(clippy::too_many_arguments)]
pub(crate) fn load_unclaimed_linked_live_owners_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    model_filter: Option<&str>,
    base_fallback_id: &str,
    alt_base_fallback_id: Option<&str>,
    ranked_alias_prefix: &str,
    allowed_alias_suffixes: &[&str],
    claimed_ids: &HashSet<String>,
) -> Result<LinkedLiveOwnersResult, AppError> {
    let alt = alt_base_fallback_id.unwrap_or(base_fallback_id);
    let ranked_upper = binary_prefix_upper_bound(ranked_alias_prefix);
    let branch_sql = format!(
        "SELECT d.request_id AS alias_id,
                l.request_id AS owner_id,
                l.model,
                l.input_tokens,
                l.output_tokens,
                l.cache_read_tokens,
                o.has_entry_id
         FROM session_usage_dedup d
         JOIN proxy_request_logs l
           ON l.request_id = ({DEDUP_FORWARDING_TARGET_SQL})
          AND l.data_source = d.data_source
         LEFT JOIN session_usage_dedup o
           ON o.data_source = d.data_source
          AND o.request_id = l.request_id
         WHERE d.data_source = ?1
           AND d.has_entry_id = 1
           AND {DEDUP_FORWARDING_ALIAS_SQL}"
    );
    let sql = format!(
        "{branch_sql}
           AND d.request_id IN (?2, ?3)
         UNION ALL
         {branch_sql}
           AND d.request_id >= ?4
           AND d.request_id < ?5"
    );
    type LiveLinkedRow = (String, String, String, u32, u32, u32, Option<i64>);
    let mut rows: Vec<LiveLinkedRow> = {
        let mut stmt = conn.prepare_cached(&sql)?;
        let mapped = stmt
            .query_map(
                rusqlite::params![
                    data_source,
                    base_fallback_id,
                    alt,
                    ranked_alias_prefix,
                    &ranked_upper
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?.max(0) as u32,
                        r.get::<_, i64>(4)?.max(0) as u32,
                        r.get::<_, i64>(5)?.max(0) as u32,
                        r.get::<_, Option<i64>>(6)?,
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询碰撞组关联存活所有者失败: {e}")))?;
        mapped
    };
    rows.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
    let mut retired_aliases: Vec<String> = Vec::new();
    let mut seen_owners: HashSet<String> = HashSet::new();
    let mut unclaimed_owners: Vec<LiveGroupTuple> = Vec::new();
    for (alias_id, owner_id, owner_model, cin, cout, ccr, owner_has_entry_raw) in rows {
        let alias_matches = alias_id == base_fallback_id
            || alias_id == alt
            || matches_ranked_dedup_key(&alias_id, ranked_alias_prefix, allowed_alias_suffixes);
        if !alias_matches {
            continue;
        }
        retired_aliases.push(alias_id);
        if owner_id.starts_with("grok_session_ambiguous:") {
            continue;
        }
        let owner_has_entry = owner_has_entry_raw.map(|v| v != 0);
        if is_generated_fallback_request_id(data_source, &owner_id, owner_has_entry)
            || claimed_ids.contains(&owner_id)
        {
            continue;
        }
        if model_filter.is_some_and(|m| m != owner_model) {
            continue;
        }
        if seen_owners.insert(owner_id.clone()) {
            unclaimed_owners.push((owner_id, cin, cout, ccr));
        }
    }
    Ok((unclaimed_owners, retired_aliases))
}

/// 修复历史 Gemini 去重账本行（Pass-11 P1 #2、Pass-12 P1 #1、Pass-13 P1 #5 & Pass-14 P1 #11）：
/// 1) 将 `request_id` 与裸 `semantic_id` 相同且形如 `gemini_session:*:fallback:*` 的纯回退行恢复为 `has_entry_id = 0`；
/// 2) 将所有旧版稳定主键行（含字面 `id = "unknown"`，即使同位置回退 `base` 已被兄弟无 ID 行占用！）
///    中裸露的 `gemini_session:*:fallback:*` 位置元数据统一隔离至 `gemini_session_semantic:` 前缀
///    （真实 `BindLegacyUnknown -> fallback` 迁移使用 `gemini_session_forwarded:` 命名空间，永不混淆）。
pub(crate) fn repair_misflagged_gemini_fallback_dedup_on_conn(
    conn: &rusqlite::Connection,
) -> Result<(), AppError> {
    conn.prepare_cached(
        "UPDATE session_usage_dedup
         SET has_entry_id = 0
         WHERE data_source = 'gemini_session'
           AND has_entry_id = 1
           AND (
               request_id = semantic_id
               OR substr(semantic_id, 1, length(request_id) + 1) = request_id || char(31)
           )
           AND request_id GLOB 'gemini_session:*:fallback:*'",
    )
    .and_then(|mut stmt| stmt.execute([]))
    .map_err(|e| AppError::Database(format!("修复 Gemini 回退账本身份标记失败: {e}")))?;
    conn.prepare_cached(
        "UPDATE session_usage_dedup
         SET semantic_id = 'gemini_session_semantic:' || semantic_id
         WHERE data_source = 'gemini_session'
           AND has_entry_id = 1
           AND request_id != semantic_id
           AND request_id NOT GLOB 'gemini_session:*:fallback:*'
           AND semantic_id GLOB 'gemini_session:*:fallback:*'",
    )
    .and_then(|mut stmt| stmt.execute([]))
    .map_err(|e| AppError::Database(format!("隔离 Gemini 稳定账本位置元数据命名空间失败: {e}")))?;
    Ok(())
}

/// 标记已被晋升至稳定 ID 的普通归档回退账本键：
/// 在将 `old_fallback_id` 覆写为转发指针前，提取其剪枝归档保存的 `\x1f<in>:<out>:<cr>` 计数器
/// （若为早期无计数归档行则回退采用 `fallback_counters`）并继承到 `new_stable_id` 账本行，
/// 确保后续无 ID 快照扩容重放时关联归档所有者依然保有精确计数器（Pass-16 P1 #4）。
pub(crate) fn promote_fallback_dedup_to_stable_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    old_fallback_id: &str,
    new_stable_id: &str,
    new_semantic_id: &str,
    fallback_counters: (u32, u32, u32),
) -> Result<(), AppError> {
    let existing_old_sem: Option<String> = conn
        .prepare_cached(
            "SELECT semantic_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2",
        )?
        .query_row(rusqlite::params![data_source, old_fallback_id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|e| AppError::Database(format!("读取待晋升归档回退计数失败: {e}")))?;
    let (cin, cout, ccr) = existing_old_sem
        .as_deref()
        .and_then(parse_dedup_counters)
        .unwrap_or(fallback_counters);
    let clean_new_sem = strip_dedup_counter_suffix(new_semantic_id);
    let enriched_new_sem = format!("{clean_new_sem}\x1f{cin}:{cout}:{ccr}");
    link_migrated_dedup_alias_on_conn(
        conn,
        data_source,
        old_fallback_id,
        new_stable_id,
        &enriched_new_sem,
        true,
    )
}

/// 按 1 对 1 认领语义查询**尚未被本轮其它事件认领、已归档（本身及链接目标均不在 `proxy_request_logs` 中）且
/// `has_entry_id = 0`** 的 `session_usage_dedup` 语义键匹配。
/// 严格要求 `d.has_entry_id = 0`，绝不允许无 ID 回退查找窃取稳定 ID 行的归档记录。
pub(crate) fn try_claim_archived_dedup_semantic_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    semantic_id: &str,
    claimed_dedup_ids: &mut HashSet<String>,
) -> Result<bool, AppError> {
    let candidates: Vec<String> = {
        let mut stmt = conn.prepare_cached(
            "SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id = ?2
               AND d.has_entry_id = 0
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
                      OR l.request_id = d.semantic_id
               )
             ORDER BY d.request_id",
        )?;
        let mapped = stmt
            .query_map(rusqlite::params![data_source, semantic_id], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询可认领归档账本行失败: {e}")))?;
        mapped
    };
    if let Some(req_id) = candidates
        .into_iter()
        .find(|id| !claimed_dedup_ids.contains(id))
    {
        claimed_dedup_ids.insert(req_id);
        return Ok(true);
    }
    Ok(false)
}

pub(crate) type ArchivedFallbackDedupRow = (String, String, Option<(u32, u32, u32)>);

/// 列出碰撞组下全部尚未被认领且已归档（本身不在 `proxy_request_logs` 中）的
/// `has_entry_id = 0` 回退账本行（剥离 `\x1f` 计数后缀并严格校验十进制 `#<rank>` 与完整后缀匹配：Pass-14 P1 #7/#13）。
pub(crate) fn list_unclaimed_archived_fallback_dedup_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    base_semantic_id: &str,
    ranked_sem_prefix: &str,
    ranked_sem_suffix: &str,
    claimed_dedup_ids: &HashSet<String>,
) -> Result<Vec<ArchivedFallbackDedupRow>, AppError> {
    let base_with_sep_prefix = format!("{base_semantic_id}\x1f");
    let base_with_sep_upper = binary_prefix_upper_bound(&base_with_sep_prefix);
    let ranked_upper = binary_prefix_upper_bound(ranked_sem_prefix);
    let rows: Vec<(String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id = ?2
               AND d.has_entry_id = 0
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
                      OR l.request_id = d.semantic_id
               )
             UNION ALL
             SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?3
               AND d.semantic_id < ?4
               AND d.has_entry_id = 0
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
                      OR l.request_id = d.semantic_id
               )
             UNION ALL
             SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?5
               AND d.semantic_id < ?6
               AND d.has_entry_id = 0
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
                      OR l.request_id = d.semantic_id
               )",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![
                    data_source,
                    base_semantic_id,
                    &base_with_sep_prefix,
                    &base_with_sep_upper,
                    ranked_sem_prefix,
                    &ranked_upper
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询未认领归档回退账本组失败: {e}")))?;
        mapped
    };
    let mut out = Vec::new();
    for (req_id, raw_sem) in rows {
        if claimed_dedup_ids.contains(&req_id) {
            continue;
        }
        let clean_sem = strip_dedup_counter_suffix(&raw_sem);
        let matches_group = clean_sem == base_semantic_id
            || matches_ranked_dedup_key(clean_sem, ranked_sem_prefix, &[ranked_sem_suffix]);
        if !matches_group {
            continue;
        }
        let counters = parse_dedup_counters(&raw_sem);
        out.push((req_id, clean_sem.to_string(), counters));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// 向持久会话去重账本登记 `(data_source, request_id, semantic_id, has_entry_id)`：
/// - 允许无 ID 回退行（`has_entry_id = 0`）就地刷新 `semantic_id`（例如更新为携带计数的 `prune_bound`），
///   同时保证已晋升或已退役别名行（`has_entry_id = 1`）绝不会被后续无 ID 重放降级回 `0`。
pub(crate) fn record_session_usage_dedup_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    request_id: &str,
    semantic_id: &str,
    has_entry_id: bool,
) -> Result<(), AppError> {
    conn.prepare_cached(
        "INSERT INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(data_source, request_id) DO UPDATE SET
             semantic_id = excluded.semantic_id,
             has_entry_id = excluded.has_entry_id
         WHERE session_usage_dedup.has_entry_id = 0 OR excluded.has_entry_id = 1",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            data_source,
            request_id,
            semantic_id,
            i64::from(has_entry_id),
        ])
    })
    .map_err(|e| AppError::Database(format!("写入会话去重账本失败: {e}")))?;
    Ok(())
}

/// 碰撞组待核验歧义的最小正面消解门槛（编码于歧义账本行的 `has_entry_id` 64 位整数中：Pass-11 P2 #6）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct GroupAmbiguitySpec {
    pub required_total: u16,
    pub required_real: u16,
    pub required_stable: u16,
}

impl GroupAmbiguitySpec {
    pub fn encode(self) -> i64 {
        let total = self.required_total.max(1) as i64;
        let real = (self.required_real as i64) << 16;
        let stable = (self.required_stable as i64) << 32;
        total | real | stable
    }

    pub fn decode(raw: i64) -> Self {
        if raw <= 0 {
            return Self {
                required_total: 1,
                required_real: 0,
                required_stable: 0,
            };
        }
        Self {
            required_total: ((raw & 0xFFFF) as u16).max(1),
            required_real: ((raw >> 16) & 0xFFFF) as u16,
            required_stable: ((raw >> 32) & 0xFFFF) as u16,
        }
    }

    pub fn merge_max(self, other: Self) -> Self {
        Self {
            required_total: self.required_total.max(other.required_total).max(1),
            required_real: self.required_real.max(other.required_real),
            required_stable: self.required_stable.max(other.required_stable),
        }
    }

    pub fn is_satisfied_by(self, observed: Self) -> bool {
        observed.required_total >= self.required_total
            && observed.required_real >= self.required_real
            && observed.required_stable >= self.required_stable
    }
}

/// 持久化待核验消解的碰撞组歧义记录（独立于 `legacy_boundary` 正/负水位；
/// 多次触发时按分量取最大值，防止后续截断子集降低消解门槛：Pass-10 P2 #8/#9 & Pass-11 P2 #6）。
pub(crate) fn record_group_ambiguity_on_conn(
    conn: &rusqlite::Connection,
    ambiguity_source: &str,
    group_key: &str,
    target_metadata: &str,
    spec: GroupAmbiguitySpec,
) -> Result<(), AppError> {
    let existing_raw: Option<i64> = conn
        .prepare_cached(
            "SELECT has_entry_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2",
        )?
        .query_row(rusqlite::params![ambiguity_source, group_key], |r| r.get(0))
        .optional()
        .map_err(|e| AppError::Database(format!("查询既有碰撞组歧义门槛失败: {e}")))?;
    let merged = match existing_raw {
        Some(raw) => GroupAmbiguitySpec::decode(raw).merge_max(spec),
        None => spec,
    };
    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, ?4)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            ambiguity_source,
            group_key,
            target_metadata,
            merged.encode(),
        ])
    })
    .map_err(|e| AppError::Database(format!("记录待核验碰撞组歧义失败: {e}")))?;
    Ok(())
}

/// 记录碰撞组内发生歧义的具体稳定身份（Pass-12 P2 #4）：
/// 防止后续扫描仅凭另一个不同的稳定 ID 凑够数值门槛，在原争议稳定身份从未回归对账时提前洗白告警。
pub(crate) fn record_disputed_stable_ids_on_conn(
    conn: &rusqlite::Connection,
    ambiguity_source: &str,
    group_key: &str,
    target_metadata: &str,
    disputed_stable_ids: &[String],
) -> Result<(), AppError> {
    for sid in disputed_stable_ids {
        let key = format!("stable_id:{group_key}\n{sid}");
        conn.prepare_cached(
            "INSERT OR REPLACE INTO session_usage_dedup
                 (data_source, request_id, semantic_id, has_entry_id)
             VALUES (?1, ?2, ?3, 1)",
        )
        .and_then(|mut stmt| {
            stmt.execute(rusqlite::params![ambiguity_source, &key, target_metadata])
        })
        .map_err(|e| AppError::Database(format!("记录碰撞组争议稳定身份失败: {e}")))?;
    }
    Ok(())
}

/// 当某个曾发生争议的具体稳定身份在完整重扫中无歧义完成对账后，核销该具体稳定身份的待核验记录（Pass-12 P2 #4）。
pub(crate) fn clear_reconciled_disputed_stable_ids_on_conn(
    conn: &rusqlite::Connection,
    ambiguity_source: &str,
    reconciled_stable_ids: &HashSet<String>,
) -> Result<(), AppError> {
    if reconciled_stable_ids.is_empty() {
        return Ok(());
    }
    let stable_prefix = "stable_id:";
    let stable_upper = binary_prefix_upper_bound(stable_prefix);
    let rows: Vec<String> = {
        let mut stmt = conn.prepare_cached(
            "SELECT request_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id >= ?2 AND request_id < ?3",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![ambiguity_source, stable_prefix, &stable_upper],
                |r| r.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询待核销争议稳定身份失败: {e}")))?;
        mapped
    };
    for req_key in rows {
        let matched = req_key
            .strip_prefix("stable_id:")
            .and_then(|rest| rest.split_once('\n'))
            .is_some_and(|(_, sid)| reconciled_stable_ids.contains(sid));
        if matched {
            conn.prepare_cached(
                "DELETE FROM session_usage_dedup
                 WHERE data_source = ?1 AND request_id = ?2",
            )
            .and_then(|mut stmt| stmt.execute(rusqlite::params![ambiguity_source, &req_key]))
            .map_err(|e| AppError::Database(format!("清除已核实的重复用量标记失败: {e}")))?;
        }
    }
    Ok(())
}

/// 仅当具体碰撞组 `group_key` 在完整重扫中 0 歧义、组内无悬空未认领历史槽位、无尚未回归对账的争议稳定身份
/// 且正面对账规模满足争议发生时的门槛时，清除该组的待核验歧义记录（Pass-11 P2 #6 & Pass-12 P2 #4）。
pub(crate) fn try_clear_group_ambiguity_on_conn(
    conn: &rusqlite::Connection,
    ambiguity_source: &str,
    group_key: &str,
    observed: GroupAmbiguitySpec,
    has_unclaimed_group_slots: bool,
) -> Result<(), AppError> {
    if has_unclaimed_group_slots {
        return Ok(());
    }
    let existing_raw: Option<i64> = conn
        .prepare_cached(
            "SELECT has_entry_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2",
        )?
        .query_row(rusqlite::params![ambiguity_source, group_key], |r| r.get(0))
        .optional()
        .map_err(|e| AppError::Database(format!("读取碰撞组歧义消解门槛失败: {e}")))?;
    let Some(raw) = existing_raw else {
        return Ok(());
    };
    if !GroupAmbiguitySpec::decode(raw).is_satisfied_by(observed) {
        return Ok(());
    }
    let group_stable_prefix = format!("stable_id:{group_key}\n");
    let group_stable_upper = binary_prefix_upper_bound(&group_stable_prefix);
    let has_unresolved_stable_for_group: bool = conn
        .prepare_cached(
            "SELECT EXISTS(
                 SELECT 1 FROM session_usage_dedup
                 WHERE data_source = ?1 AND request_id >= ?2 AND request_id < ?3
             )",
        )
        .and_then(|mut stmt| {
            stmt.query_row(
                rusqlite::params![ambiguity_source, &group_stable_prefix, &group_stable_upper],
                |r| r.get(0),
            )
        })
        .map_err(|e| AppError::Database(format!("检查碰撞组未消解稳定身份失败: {e}")))?;
    if has_unresolved_stable_for_group {
        return Ok(());
    }
    conn.prepare_cached(
        "DELETE FROM session_usage_dedup
         WHERE data_source = ?1 AND request_id = ?2",
    )
    .and_then(|mut stmt| stmt.execute(rusqlite::params![ambiguity_source, group_key]))
    .map_err(|e| AppError::Database(format!("清理已消解碰撞组歧义失败: {e}")))?;
    Ok(())
}

/// 预加载当前文件或会话下处于活跃待核验状态的碰撞组 `group_key` 集合（走 `idx_session_usage_dedup_semantic` 定位），
/// 使无任何历史歧义与当前歧义的常规重扫完全跳过每组槽位统计查询（Pass-16 P2 #9）。
pub(crate) fn list_active_ambiguity_groups_for_target_on_conn(
    conn: &rusqlite::Connection,
    ambiguity_source: &str,
    exact_target_meta: &str,
    target_meta_prefix: Option<&str>,
) -> Result<HashSet<String>, AppError> {
    let rows: Vec<String> = if let Some(prefix) = target_meta_prefix {
        let upper = binary_prefix_upper_bound(prefix);
        let mut stmt = conn.prepare_cached(
            "SELECT request_id FROM session_usage_dedup
             WHERE data_source = ?1 AND semantic_id = ?2
             UNION
             SELECT request_id FROM session_usage_dedup
             WHERE data_source = ?1 AND semantic_id >= ?3 AND semantic_id < ?4",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![ambiguity_source, exact_target_meta, prefix, &upper],
                |r| r.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询会话活跃碰撞组歧义键失败: {e}")))?;
        mapped
    } else {
        let mut stmt = conn.prepare_cached(
            "SELECT request_id FROM session_usage_dedup
             WHERE data_source = ?1 AND semantic_id = ?2",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![ambiguity_source, exact_target_meta],
                |r| r.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询文件活跃碰撞组歧义键失败: {e}")))?;
        mapped
    };
    let mut out = HashSet::new();
    for key in rows {
        if let Some(rest) = key.strip_prefix("stable_id:") {
            if let Some((gk, _)) = rest.split_once('\n') {
                out.insert(gk.to_string());
            }
        } else {
            out.insert(key);
        }
    }
    Ok(out)
}

/// 列出指定来源下全部尚未正面消解的碰撞组歧义元数据 `semantic_id`。
pub(crate) fn list_group_ambiguity_targets_on_conn(
    conn: &rusqlite::Connection,
    ambiguity_source: &str,
) -> Result<Vec<String>, AppError> {
    let mut stmt = conn.prepare_cached(
        "SELECT DISTINCT semantic_id FROM session_usage_dedup
         WHERE data_source = ?1
         ORDER BY semantic_id",
    )?;
    let rows = stmt
        .query_map([ambiguity_source], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| AppError::Database(format!("查询待核验碰撞组歧义列表失败: {e}")))?;
    Ok(rows)
}

/// 构造 SQLite 默认 `BINARY`（原始 UTF-8 字节序）B-tree 索引前缀范围查询的排他上界：
/// 任意以非空 `prefix` 开头的 UTF-8 字符串 `s` 均严格满足 `s >= prefix && s < binary_prefix_upper_bound(prefix)`，
/// 彻底替代大小写不敏感 `LIKE` 无法命中 `BINARY` 主键与二级索引导致的分区扫描（Pass-16 P1 #5 & P2 #9）。
pub(crate) fn binary_prefix_upper_bound(prefix: &str) -> String {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(last) = chars.pop() {
        let next = if last == '\u{D7FF}' {
            Some('\u{E000}')
        } else if (last as u32) < 0x10FFFF {
            char::from_u32(last as u32 + 1)
        } else {
            None
        };
        if let Some(nc) = next {
            chars.push(nc);
            return chars.into_iter().collect();
        }
    }
    format!("{prefix}\u{10FFFF}")
}

/// 为 Gemini / Grok / OpenCode 持久化账本时代游标与冻结的升级前边界：
/// - `last_byte_offset = legacy_boundary`:
///   - `None`: 纯账本时代会话（或升级前旧区间已全部由明细/账本逐条覆盖），不再保留旧区间边界；
///   - `Some(boundary)`: 升级前存在已归档剪枝且缺少逐条账本键的旧区间（Gemini/Grok 为升级前
///     `last_line_offset` 序号边界，OpenCode 为升级前 `last_modified` 毫秒水位边界）。该边界
///     跨后续新消息入账与归档剪枝永久保持冻结，不会因首次账本时代剪枝而失效。
/// - `last_tail_fingerprint = Some(watermark_secs)`:
///   - `Some(0)` 表示纯账本时代游标；`Some(wm)`（`wm > 0`）保存升级前冻结的时间水位（秒），
///     与升级前遗留游标（`NULL`）清晰区分。
pub(crate) fn update_ledger_sync_state_on_conn(
    conn: &rusqlite::Connection,
    file_path: &str,
    last_modified: i64,
    last_offset: i64,
    legacy_boundary: Option<i64>,
    legacy_watermark: i64,
) -> Result<(), AppError> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_log_sync
             (file_path, last_modified, last_line_offset, last_synced_at, last_byte_offset,
              last_tail_fingerprint)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            file_path,
            last_modified,
            last_offset,
            now,
            legacy_boundary,
            Some(legacy_watermark),
        ])
    })
    .map_err(|e| AppError::Database(format!("更新账本时代同步状态失败: {e}")))?;
    Ok(())
}

/// 冻结的升级前旧区间边界（用于混合「升级前已归档无账本 + 升级后账本时代」会话）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LegacyPreUpgradeBoundary {
    /// Gemini/Grok: 升级前已同步的条数序号边界（`1..=boundary`）；
    /// OpenCode: 升级前已同步的会话毫秒水位（`completed_ms <= boundary`）。
    pub boundary: i64,
    /// 升级前冻结的秒级时间水位（用于 Gemini/Grok 约束 `created_at <= watermark_secs`，
    /// 以及 OpenCode 无 `completed_ms` 时的兜底约束）。
    pub watermark_secs: i64,
    /// 是否为先前升级扫描已经持久化冻结的旧边界（一旦冻结，后续即使无新跳过也保持冻结，
    /// 防止后续账本时代剪枝后再次重触旧文件时把旧区间重放双算）。
    pub already_frozen: bool,
    /// 上一轮扫描是否观察到落入旧边界且缺乏逐条证据的未核验历史条目（通过
    /// `session_log_sync.last_tail_fingerprint < 0` 持久化，确保后续无变更快速路径也能持续暴露未核验状态）。
    pub has_unresolved: bool,
}

impl LegacyPreUpgradeBoundary {
    /// 计算本次提交时应持久化回 `session_log_sync` 的 `(last_byte_offset, last_tail_fingerprint)`。
    ///
    /// - 一旦存在升级前游标（`Some(b)`），永久保留冻结边界 `Some(b.boundary)`，绝不因后续快照
    ///   省略旧前缀或重试命中本轮自写行而清除边界；
    /// - 一旦曾观察到未核验升级前历史（`b.has_unresolved || unverified_legacy_skipped > 0`），
    ///   负水位标志保持粘性（`-wm`），且即使本次扫描因未沉降/未完成而延后推进 `last_modified`，
    ///   也必须立刻持久化冻结边界与负水位。
    pub(crate) fn persisted_fields(
        boundary: Option<Self>,
        unverified_legacy_skipped: u32,
    ) -> (Option<i64>, i64) {
        Self::persisted_fields_with_ambiguity(boundary, unverified_legacy_skipped, false)
    }

    /// 计算持久化回 `session_log_sync` 的 `(last_byte_offset, last_tail_fingerprint)`，同时覆盖：
    /// - 升级前冻结边界（`Some(b)`）：永久保留 `Some(b.boundary)` 与粘性负水位；
    /// - 纯账本时代碰撞歧义（`None` 且 `has_collision_ambiguity == true`）：持久化 `(None, -1)`
    ///   哨兵（不授予任何升级前日归档跳过权限，但确保文件随后消失时仍持续暴露 `scan_failed`，
    ///   直至后续扫描无歧义核验后翻回 `(None, 0)`）。
    pub(crate) fn persisted_fields_with_ambiguity(
        boundary: Option<Self>,
        unverified_legacy_skipped: u32,
        has_collision_ambiguity: bool,
    ) -> (Option<i64>, i64) {
        match boundary {
            Some(b) => {
                let still_unresolved = b.has_unresolved || unverified_legacy_skipped > 0;
                let wm = b.watermark_secs.max(1);
                let encoded = if still_unresolved { -wm } else { wm };
                (Some(b.boundary), encoded)
            }
            None => (None, if has_collision_ambiguity { -1 } else { 0 }),
        }
    }
}

/// 判断游标是否持久化了未解决的升级前未核验历史或碰撞歧义告警（`last_tail_fingerprint < 0`）。
pub(crate) fn cursor_has_unresolved_warning(cursor: Option<&SyncCursor>) -> bool {
    cursor
        .and_then(|c| c.last_tail_fingerprint)
        .is_some_and(|fp| fp < 0)
}

/// 从 `session_log_sync` 游标解析当前会话的升级前旧区间边界：
/// - 全新会话或已标记纯账本时代（`last_tail_fingerprint.is_some() && last_byte_offset.is_none()`）：返回 `None`；
/// - 已冻结混合会话（`last_tail_fingerprint == Some(wm)` 且 `last_byte_offset == Some(b > 0)`）：直接返回已冻结边界
///   （若 `wm < 0` 则同时还原 `has_unresolved = true`）；
/// - 尚未升级的旧版游标（`last_tail_fingerprint.is_none()` 且 `last_modified > 0`）：冻结升级前序号/毫秒水位边界。
pub(crate) fn resolve_legacy_boundary(
    prior_cursor: Option<&SyncCursor>,
    is_watermark_ms: bool,
) -> Option<LegacyPreUpgradeBoundary> {
    let cursor = prior_cursor?;
    if let Some(raw_fp) = cursor.last_tail_fingerprint {
        let has_unresolved = raw_fp < 0;
        let watermark_secs = raw_fp.unsigned_abs().min(i64::MAX as u64) as i64;
        return cursor.last_byte_offset.filter(|&b| b > 0).map(|boundary| {
            LegacyPreUpgradeBoundary {
                boundary,
                watermark_secs,
                already_frozen: true,
                has_unresolved,
            }
        });
    }

    if cursor.last_modified <= 0 {
        return None;
    }

    if is_watermark_ms {
        let watermark_secs = cursor.last_synced_at.max(cursor.last_modified / 1_000);
        Some(LegacyPreUpgradeBoundary {
            boundary: cursor.last_modified,
            watermark_secs,
            already_frozen: false,
            has_unresolved: false,
        })
    } else {
        if cursor.last_line_offset <= 0 {
            return None;
        }
        let prior_mtime_secs = if cursor.last_modified > 100_000_000_000_000 {
            cursor.last_modified / 1_000_000_000
        } else if cursor.last_modified > 100_000_000_000 {
            cursor.last_modified / 1_000
        } else {
            cursor.last_modified
        };
        let watermark_secs = cursor.last_synced_at.max(prior_mtime_secs);
        if watermark_secs <= 0 {
            return None;
        }
        Some(LegacyPreUpgradeBoundary {
            boundary: cursor.last_line_offset,
            watermark_secs,
            already_frozen: false,
            has_unresolved: false,
        })
    }
}

/// 判断缺少逐条请求证据的历史条目是否落入冻结的升级前时间水位且同来源当日存在历史日归档。
///
/// 不依赖易受回填/插行漂移的数组序号：只要该条目无存活明细且无 `session_usage_dedup` 键、
/// 时间戳不晚于升级前冻结水位（Gemini/Grok 比较 `created_at <= watermark_secs`，OpenCode 比较
/// `completed_ms <= boundary`），且同来源当日存在历史日归档，即视为无法核验的升级前历史条目。
pub(crate) fn is_within_legacy_boundary_with_prior_rollup_on_conn(
    conn: &rusqlite::Connection,
    app_type: &str,
    session_provider_id: &str,
    created_at_secs: i64,
    message_completed_ms: Option<i64>,
    legacy_boundary: Option<LegacyPreUpgradeBoundary>,
) -> Result<bool, AppError> {
    let Some(b) = legacy_boundary else {
        return Ok(false);
    };

    if let Some(completed_ms) = message_completed_ms {
        if completed_ms > 0 {
            if completed_ms > b.boundary {
                return Ok(false);
            }
        } else if b.watermark_secs <= 0 || created_at_secs > b.watermark_secs {
            return Ok(false);
        }
    } else if b.watermark_secs <= 0 || created_at_secs > b.watermark_secs {
        return Ok(false);
    }

    let local_date: String = conn
        .prepare_cached("SELECT date(?1, 'unixepoch', 'localtime')")
        .and_then(|mut stmt| stmt.query_row([created_at_secs], |row| row.get(0)))
        .map_err(|e| AppError::Database(format!("计算本地归档日期失败: {e}")))?;

    // 仅匹配精确会话来源 provider_id（绝不跨其它供应商代理日归档）。
    conn.prepare_cached(
        "SELECT EXISTS(
             SELECT 1 FROM usage_daily_rollups
             WHERE date = ?1
               AND app_type = ?2
               AND provider_id = ?3
               AND request_count > 0
         )",
    )
    .and_then(|mut stmt| {
        stmt.query_row(
            rusqlite::params![local_date, app_type, session_provider_id],
            |row| row.get(0),
        )
    })
    .map_err(|e| AppError::Database(format!("查询同来源历史日归档失败: {e}")))
}

/// 按 1 对 1 消费语义查询剪枝前为旧版无 ID 行补种的带序号 legacy alias（`:rank0`, `:rank1`, ...）。
///
/// 仅允许无上游稳定 ID（`!has_entry_id`）的消息调用：
/// - 每次命中均将对应的 `session_usage_dedup.request_id` 记入 `claimed_dedup_ids`，确保单条旧剪枝记录
///   在单次扫描内至多被 1 条事件消费（无论后续是否原地重绑为 `prune_bound`，本轮稳定 ID 兄弟绝不能窃取）；
/// - 当 `bind_unique_semantic_id = Some(new_semantic_id)` 时，将这单条旧别名行的 `semantic_id` 原地重绑
///   （保留 `has_entry_id = 0` 且不新增行）。
fn legacy_prune_alias_matches_exact(sem_id: &str, alias_base: &str) -> bool {
    let Some(rest) = sem_id.strip_prefix(alias_base) else {
        return false;
    };
    let Some(rank_digits) = rest.strip_prefix(":rank") else {
        return false;
    };
    !rank_digits.is_empty() && rank_digits.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn has_unclaimed_legacy_prune_alias_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    alias_base: &str,
    _consumed_aliases: &HashMap<String, u32>,
    claimed_dedup_ids: &HashSet<String>,
) -> Result<bool, AppError> {
    let rank_prefix = format!("{alias_base}:rank");
    let rank_upper = binary_prefix_upper_bound(&rank_prefix);
    let candidates: Vec<(String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?2
               AND d.semantic_id < ?3
               AND d.has_entry_id = 0
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
                      OR l.request_id = d.semantic_id
               )
             ORDER BY d.semantic_id, d.request_id",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![data_source, &rank_prefix, &rank_upper],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询未认领旧版剪枝别名失败: {e}")))?;
        mapped
    };
    Ok(candidates.into_iter().any(|(id, sem)| {
        !claimed_dedup_ids.contains(&id) && legacy_prune_alias_matches_exact(&sem, alias_base)
    }))
}

pub(crate) fn try_consume_legacy_prune_alias_with_id_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    alias_base: &str,
    bind_unique_semantic_id: Option<&str>,
    consumed_aliases: &mut HashMap<String, u32>,
    claimed_dedup_ids: &mut HashSet<String>,
) -> Result<Option<String>, AppError> {
    // 按 BINARY 索引范围查询并按字节精确校验 `alias_base` + 十进制 `:rankN`（Pass-10 P1 #7 & Pass-16 P1 #5）。
    let rank_prefix = format!("{alias_base}:rank");
    let rank_upper = binary_prefix_upper_bound(&rank_prefix);
    let candidates: Vec<(String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?2
               AND d.semantic_id < ?3
               AND d.has_entry_id = 0
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
                      OR l.request_id = d.semantic_id
               )
             ORDER BY d.semantic_id, d.request_id",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![data_source, &rank_prefix, &rank_upper],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询旧版剪枝别名失败: {e}")))?;
        mapped
    };

    let Some((legacy_request_id, matched_ranked_alias)) =
        candidates.into_iter().find(|(id, sem)| {
            !claimed_dedup_ids.contains(id) && legacy_prune_alias_matches_exact(sem, alias_base)
        })
    else {
        return Ok(None);
    };

    if let Some(new_semantic_id) = bind_unique_semantic_id {
        conn.prepare_cached(
            "UPDATE session_usage_dedup
             SET semantic_id = ?1
             WHERE data_source = ?2
               AND request_id = ?3
               AND semantic_id = ?4
               AND has_entry_id = 0",
        )
        .and_then(|mut stmt| {
            stmt.execute(rusqlite::params![
                new_semantic_id,
                data_source,
                &legacy_request_id,
                &matched_ranked_alias
            ])
        })
        .map_err(|e| AppError::Database(format!("原地绑定旧版剪枝别名失败: {e}")))?;
    }

    claimed_dedup_ids.insert(legacy_request_id.clone());
    let next_count = consumed_aliases
        .get(alias_base)
        .copied()
        .unwrap_or(0)
        .saturating_add(1);
    consumed_aliases.insert(alias_base.to_string(), next_count);
    Ok(Some(legacy_request_id))
}

pub(crate) fn try_consume_legacy_prune_alias_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    alias_base: &str,
    bind_unique_semantic_id: Option<&str>,
    consumed_aliases: &mut HashMap<String, u32>,
    claimed_dedup_ids: &mut HashSet<String>,
) -> Result<bool, AppError> {
    Ok(try_consume_legacy_prune_alias_with_id_on_conn(
        conn,
        data_source,
        alias_base,
        bind_unique_semantic_id,
        consumed_aliases,
        claimed_dedup_ids,
    )?
    .is_some())
}

fn prune_bound_matches_exact_head(sem_id: &str, expected_head: &str) -> bool {
    let mut rsplit = sem_id.rsplitn(4, ':');
    let (Some(ccr), Some(cout), Some(cin), Some(head)) =
        (rsplit.next(), rsplit.next(), rsplit.next(), rsplit.next())
    else {
        return false;
    };
    cin.parse::<u32>().is_ok()
        && cout.parse::<u32>().is_ok()
        && ccr.parse::<u32>().is_ok()
        && head == expected_head
}

/// 列出指定前缀下全部尚未被本轮认领的 `has_entry_id = 0` 绑定旧剪枝记录：
/// 从右侧精确剥离 3 个数值计数器字段并按字节精确（大小写敏感）比对剩余指纹/完整模型头，
/// 杜绝 `vendor` 前缀或不同大小写误命中 `vendor:M`（Pass-15 P1 #5）。
pub(crate) fn list_unclaimed_prune_bound_dedup_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    bound_prefix: &str,
    claimed_dedup_ids: &HashSet<String>,
) -> Result<Vec<(String, String)>, AppError> {
    let expected_head = bound_prefix.strip_suffix(':').unwrap_or(bound_prefix);
    let prefix_upper = binary_prefix_upper_bound(bound_prefix);
    let rows: Vec<(String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?2
               AND d.semantic_id < ?3
               AND d.has_entry_id = 0
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
                      OR l.request_id = d.semantic_id
               )
             ORDER BY d.request_id",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![data_source, bound_prefix, &prefix_upper],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询已绑定旧剪枝记录失败: {e}")))?;
        mapped
    };
    Ok(rows
        .into_iter()
        .filter(|(req_id, sem_id)| {
            !claimed_dedup_ids.contains(req_id)
                && prune_bound_matches_exact_head(sem_id, expected_head)
        })
        .collect())
}

/// 原地更新无 ID 修正后的 `prune_bound` 计数器绑定（保持 `has_entry_id = 0` 以便后续晚到稳定 ID 继续晋升）。
pub(crate) fn update_prune_bound_semantic_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    legacy_req_id: &str,
    old_semantic_id: &str,
    new_semantic_id: &str,
    claimed_dedup_ids: &mut HashSet<String>,
) -> Result<(), AppError> {
    conn.prepare_cached(
        "UPDATE session_usage_dedup
         SET semantic_id = ?4
         WHERE data_source = ?1
           AND request_id = ?2
           AND semantic_id = ?3
           AND has_entry_id = 0",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            data_source,
            legacy_req_id,
            old_semantic_id,
            new_semantic_id,
        ])
    })
    .map_err(|e| AppError::Database(format!("更新无 ID 修正后的旧剪枝绑定失败: {e}")))?;
    claimed_dedup_ids.insert(legacy_req_id.to_string());
    Ok(())
}

/// 将单条未认领的 `prune_bound` 绑定记录晋升至新稳定 ID：
/// 1) 将原 `legacy_req_id`（如 `:unknown` 或 `:idx0:M`）转为指向 `new_request_id` 的转发别名（`has_entry_id = 1`）；
/// 2) 若提供了本组的规范回退别名 `reverse_fallback_alias`（与 `legacy_req_id` 不同），同步建立指向 `new_request_id`
///    的反向转发别名（`has_entry_id = 1`，仅供无 ID 回滚项经关联所有者认领，绝不供无关稳定 ID 消费：Pass-14 P1 #3）；
/// 3) 在 `new_request_id` 账本行保留 `\x1f<in>:<out>:<cr>` 计数器证据。
#[allow(clippy::too_many_arguments)]
pub(crate) fn promote_prune_bound_to_stable_on_conn(
    conn: &rusqlite::Connection,
    data_source: &str,
    legacy_req_id: &str,
    matched_sem: &str,
    new_request_id: &str,
    new_semantic_id: &str,
    reverse_fallback_alias: Option<&str>,
    fallback_counters: (u32, u32, u32),
    claimed_dedup_ids: &mut HashSet<String>,
) -> Result<(), AppError> {
    let stored_legacy_target = if data_source == "gemini_session"
        && legacy_req_id.ends_with(":unknown")
        && is_generated_fallback_request_id(data_source, new_request_id, Some(true))
    {
        format!("gemini_session_forwarded:{new_request_id}")
    } else {
        new_request_id.to_string()
    };
    let forwarded_old = format!("gemini_session_forwarded:{legacy_req_id}");
    conn.prepare_cached(
        "UPDATE session_usage_dedup
         SET semantic_id = CASE
             WHEN data_source = 'gemini_session'
                  AND request_id GLOB 'gemini_session:*:unknown'
                  AND ?3 GLOB 'gemini_session:*:fallback:*'
             THEN 'gemini_session_forwarded:' || ?3
             ELSE ?3
         END
         WHERE data_source = ?1
           AND (semantic_id = ?2 OR semantic_id = ?4)
           AND has_entry_id = 1
           AND request_id != ?3
           AND (request_id GLOB 'gemini_session:*:fallback:*'
                OR request_id GLOB 'gemini_session:*:unknown'
                OR request_id GLOB 'grok_session:*:fallback:*'
                OR request_id GLOB 'grok_session:*:unknown'
                OR request_id GLOB 'grok_session:*:idx[0-9]*')",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            data_source,
            legacy_req_id,
            new_request_id,
            &forwarded_old,
        ])
    })
    .map_err(|e| AppError::Database(format!("路径压缩已晋升旧剪枝转发别名失败: {e}")))?;
    conn.prepare_cached(
        "UPDATE session_usage_dedup
         SET semantic_id = ?4,
             has_entry_id = 1
         WHERE data_source = ?1
           AND request_id = ?2
           AND semantic_id = ?3
           AND has_entry_id = 0",
    )
    .and_then(|mut stmt| {
        stmt.execute(rusqlite::params![
            data_source,
            legacy_req_id,
            matched_sem,
            &stored_legacy_target
        ])
    })
    .map_err(|e| AppError::Database(format!("晋升已绑定旧剪枝记录失败: {e}")))?;
    claimed_dedup_ids.insert(legacy_req_id.to_string());

    if let Some(fb_alias) =
        reverse_fallback_alias.filter(|&alias| alias != legacy_req_id && alias != new_request_id)
    {
        conn.prepare_cached(
            "INSERT OR IGNORE INTO session_usage_dedup
                 (data_source, request_id, semantic_id, has_entry_id)
             VALUES (?1, ?2, ?3, 1)",
        )
        .and_then(|mut stmt| stmt.execute(rusqlite::params![data_source, fb_alias, new_request_id]))
        .map_err(|e| AppError::Database(format!("写入晋升反向回退别名失败: {e}")))?;
        claimed_dedup_ids.insert(fb_alias.to_string());
    }

    let (cin, cout, ccr) = parse_dedup_counters(matched_sem).unwrap_or(fallback_counters);
    let clean_new_sem = strip_dedup_counter_suffix(new_semantic_id);
    let enriched_new_sem = format!("{clean_new_sem}\x1f{cin}:{cout}:{ccr}");
    claimed_dedup_ids.insert(new_request_id.to_string());
    record_session_usage_dedup_on_conn(conn, data_source, new_request_id, &enriched_new_sem, true)
}

/// 同快照内重复稳定 ID 的主条目执行处置，供后续重复副本按相同语义幂等折叠（Pass-9 P1 #2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrimaryStableDisposition {
    Skipped,
    UnmatchedPartial,
    Ambiguous,
    UnverifiedLegacy,
    LiveReady,
}

/// 联合碰撞组消解入参（同时包含本组未在 Phase 0 命中的新稳定 ID 条目与无 ID 条目）。
#[derive(Debug, Clone)]
pub(crate) struct FallbackGroupItem {
    pub item_idx: usize,
    pub has_entry_id: bool,
    pub positional_id: String,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_read_tokens: u32,
}

/// 联合碰撞组消解结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JointFallbackOutcome {
    /// 已无歧义绑定到某条既有存活回退行（无 ID 条目原地更新，新稳定 ID 条目迁移该行主键）。
    BindLive(String),
    /// 未绑定既有存活行（且本组既有存活行已全部被 1 对 1 认领）；
    /// 对无 ID 条目携带已避开全部已占键（含 `extra_occupied_ids`）的新鲜回退键。
    UnboundFresh(String),
    /// 碰撞组内同时剩余未匹配入参项与未匹配存活行，保留既有存活行不动并上报不确定性。
    Ambiguous,
}

/// 第 1 趟：跨整组（含新稳定 ID 与无 ID）优先按精确 `(in, out, cr)` 1 对 1 绑定既有存活回退行。
/// 在尝试低置信度单例存活计数修正前先返回精确匹配，以便调用方先预留精确计数归档绑定（Pass-9 P1 #4）。
pub(crate) fn match_exact_live_fallback_group(
    items: &[FallbackGroupItem],
    all_live: &[(String, u32, u32, u32)],
) -> (HashMap<usize, String>, HashSet<String>) {
    let mut exact_bound: HashMap<usize, String> = HashMap::new();
    let mut used_live: HashSet<String> = HashSet::new();
    if items.is_empty() || all_live.is_empty() {
        return (exact_bound, used_live);
    }
    let mut live_by_id: HashMap<&str, (u32, u32, u32)> = HashMap::with_capacity(all_live.len());
    let mut live_by_tuple: HashMap<(u32, u32, u32), std::collections::VecDeque<&str>> =
        HashMap::new();
    for (id, cin, cout, ccr) in all_live {
        let tuple = (*cin, *cout, *ccr);
        live_by_id.insert(id.as_str(), tuple);
        live_by_tuple
            .entry(tuple)
            .or_default()
            .push_back(id.as_str());
    }
    for item in items {
        let tuple = (
            item.input_tokens,
            item.output_tokens,
            item.cache_read_tokens,
        );
        if live_by_id.get(item.positional_id.as_str()) == Some(&tuple)
            && !used_live.contains(item.positional_id.as_str())
        {
            used_live.insert(item.positional_id.clone());
            exact_bound.insert(item.item_idx, item.positional_id.clone());
            continue;
        }
        if let Some(queue) = live_by_tuple.get_mut(&tuple) {
            while let Some(cand_id) = queue.pop_front() {
                if !used_live.contains(cand_id) {
                    let owned = cand_id.to_string();
                    used_live.insert(owned.clone());
                    exact_bound.insert(item.item_idx, owned);
                    break;
                }
            }
        }
    }
    (exact_bound, used_live)
}

pub(crate) type ExactLiveContentionResult = (HashMap<usize, String>, HashSet<String>, Vec<usize>);

/// 与 [`match_exact_live_fallback_group`] 同构的 O(E) 精确存活回退匹配，但先按 `(in, out, cr)` 成组消解稳定认领方竞争（Pass-31 P1 #10）：
/// 当同一计数元组存在多于可用存活行的竞争且至少包含 1 个稳定 `has_entry_id` 认领方（如 `M(40/10) -> [p:M(40/10), q:M(40/10)]`）时，
/// 对称将该元组全部候选记入 `contested_items` 并预留对应存活行入 `used_live`，绝不把唯一历史存活行及别名偏袒给首行；
/// 全无 ID 双胞胎（`has_entry_id == false`）保持原有 1 对 1 绑定 + 新鲜分阶语义。
pub(crate) fn match_exact_live_fallback_group_with_contention(
    items: &[FallbackGroupItem],
    all_live: &[(String, u32, u32, u32)],
) -> ExactLiveContentionResult {
    let mut exact_bound: HashMap<usize, String> = HashMap::new();
    let mut used_live: HashSet<String> = HashSet::new();
    let mut contested_items: Vec<usize> = Vec::new();
    if items.is_empty() || all_live.is_empty() {
        return (exact_bound, used_live, contested_items);
    }
    let mut live_by_id: HashMap<&str, (u32, u32, u32)> = HashMap::with_capacity(all_live.len());
    let mut live_by_tuple: HashMap<(u32, u32, u32), std::collections::VecDeque<&str>> =
        HashMap::new();
    for (id, cin, cout, ccr) in all_live {
        let tuple = (*cin, *cout, *ccr);
        live_by_id.insert(id.as_str(), tuple);
        live_by_tuple
            .entry(tuple)
            .or_default()
            .push_back(id.as_str());
    }
    let mut items_by_tuple: HashMap<(u32, u32, u32), Vec<&FallbackGroupItem>> = HashMap::new();
    for item in items {
        items_by_tuple
            .entry((
                item.input_tokens,
                item.output_tokens,
                item.cache_read_tokens,
            ))
            .or_default()
            .push(item);
    }
    let mut contested_tuples: HashSet<(u32, u32, u32)> = HashSet::new();
    for (&tuple, group_items) in &items_by_tuple {
        let avail_n = live_by_tuple
            .get(&tuple)
            .map_or(0, std::collections::VecDeque::len);
        if avail_n > 0
            && group_items.len() > avail_n
            && group_items.iter().any(|it| it.has_entry_id)
        {
            contested_tuples.insert(tuple);
            if let Some(q) = live_by_tuple.get_mut(&tuple) {
                while let Some(lid) = q.pop_front() {
                    used_live.insert(lid.to_string());
                }
            }
            for it in group_items {
                contested_items.push(it.item_idx);
            }
        }
    }
    for item in items {
        let tuple = (
            item.input_tokens,
            item.output_tokens,
            item.cache_read_tokens,
        );
        if contested_tuples.contains(&tuple) {
            continue;
        }
        if live_by_id.get(item.positional_id.as_str()) == Some(&tuple)
            && !used_live.contains(item.positional_id.as_str())
        {
            used_live.insert(item.positional_id.clone());
            exact_bound.insert(item.item_idx, item.positional_id.clone());
            continue;
        }
        if let Some(queue) = live_by_tuple.get_mut(&tuple) {
            while let Some(cand_id) = queue.pop_front() {
                if !used_live.contains(cand_id) {
                    let owned = cand_id.to_string();
                    used_live.insert(owned.clone());
                    exact_bound.insert(item.item_idx, owned);
                    break;
                }
            }
        }
    }
    (exact_bound, used_live, contested_items)
}

/// 第 2 趟：在精确存活匹配和精确计数归档匹配均已完成之后，消解剩余未匹配项与剩余未认领存活行：
/// - 若 `remaining_items` 为空：全部已精确命中，结束；
/// - 若 `remaining_items.len() == 1 && unmatched_live.len() == 1 && !has_unclaimed_archived_in_group`：
///   全组历史与当前严格 1 对 1（无其它未认领归档兄弟竞争），允许原地修正/迁移；
/// - 若 `unmatched_live` 为空：全部既有存活行已被 1 对 1 认领，剩余入参项按借用切片 `extra_occupied_sets`
///   零克隆检查成员占用并仅维护组内新分配集合（消除 `2 × N × G` 全局集合克隆：Pass-14 P2 #15）；
/// - 其余情况返回 `JointFallbackOutcome::Ambiguous`。
pub(crate) fn finish_joint_fallback_group<F>(
    remaining_items: &[FallbackGroupItem],
    all_live: &[(String, u32, u32, u32)],
    used_live: &HashSet<String>,
    extra_occupied_sets: &[&HashSet<String>],
    has_unclaimed_archived_in_group: bool,
    make_rank_id: F,
) -> HashMap<usize, JointFallbackOutcome>
where
    F: Fn(u32) -> String,
{
    let mut assigned: HashMap<usize, JointFallbackOutcome> =
        HashMap::with_capacity(remaining_items.len());
    if remaining_items.is_empty() {
        return assigned;
    }

    let unmatched_live: Vec<&(String, u32, u32, u32)> = all_live
        .iter()
        .filter(|(id, ..)| !used_live.contains(id))
        .collect();

    if remaining_items.len() == 1 && unmatched_live.len() == 1 && !has_unclaimed_archived_in_group {
        assigned.insert(
            remaining_items[0].item_idx,
            JointFallbackOutcome::BindLive(unmatched_live[0].0.clone()),
        );
        return assigned;
    }

    if unmatched_live.is_empty() {
        let live_id_set: HashSet<&str> = all_live.iter().map(|(id, ..)| id.as_str()).collect();
        let mut local_occupied: HashSet<String> = HashSet::new();
        let is_occupied = |cand: &str, local: &HashSet<String>| -> bool {
            live_id_set.contains(cand)
                || local.contains(cand)
                || extra_occupied_sets.iter().any(|set| set.contains(cand))
        };

        let mut next_rank = 1u32;
        for item in remaining_items {
            if item.has_entry_id {
                assigned.insert(
                    item.item_idx,
                    JointFallbackOutcome::UnboundFresh(item.positional_id.clone()),
                );
            } else if !is_occupied(&item.positional_id, &local_occupied) {
                local_occupied.insert(item.positional_id.clone());
                assigned.insert(
                    item.item_idx,
                    JointFallbackOutcome::UnboundFresh(item.positional_id.clone()),
                );
            } else {
                loop {
                    let rank = next_rank;
                    next_rank = rank.saturating_add(1);
                    let candidate = make_rank_id(rank);
                    if !is_occupied(&candidate, &local_occupied) {
                        local_occupied.insert(candidate.clone());
                        assigned
                            .insert(item.item_idx, JointFallbackOutcome::UnboundFresh(candidate));
                        break;
                    }
                }
            }
        }
    } else {
        for item in remaining_items {
            assigned.insert(item.item_idx, JointFallbackOutcome::Ambiguous);
        }
    }

    assigned
}

pub(crate) fn hash_length_prefixed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

pub(crate) fn hash_canonical_json(hasher: &mut Sha256, value: &serde_json::Value) {
    match value {
        serde_json::Value::Null => hash_length_prefixed(hasher, b"null"),
        serde_json::Value::Bool(v) => {
            hash_length_prefixed(hasher, b"bool");
            hash_length_prefixed(hasher, if *v { b"1" } else { b"0" });
        }
        serde_json::Value::Number(v) => {
            hash_length_prefixed(hasher, b"num");
            hash_length_prefixed(hasher, v.to_string().as_bytes());
        }
        serde_json::Value::String(v) => {
            hash_length_prefixed(hasher, b"str");
            hash_length_prefixed(hasher, v.as_bytes());
        }
        serde_json::Value::Array(items) => {
            hash_length_prefixed(hasher, b"arr");
            hash_length_prefixed(hasher, &(items.len() as u64).to_be_bytes());
            for item in items {
                hash_canonical_json(hasher, item);
            }
        }
        serde_json::Value::Object(map) => {
            hash_length_prefixed(hasher, b"obj");
            hash_length_prefixed(hasher, &(map.len() as u64).to_be_bytes());
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            for key in keys {
                hash_length_prefixed(hasher, key.as_bytes());
                hash_canonical_json(hasher, &map[key]);
            }
        }
    }
}

/// 一条回复写库的结果。
#[derive(Debug, PartialEq, Eq)]
enum SessionRowOutcome {
    Inserted,
    /// 这条回复早先按中间块入过库，这次补全了用量或耗时；或者补全后发现它和
    /// 路由服务记的是同一次请求，把先前那一行删了。
    Updated,
    Skipped,
}

/// 已经在库里的那一行里，判断要不要补全与合并用得到的字段。
struct StoredSessionRow {
    data_source: String,
    model: String,
    input_tokens: i64,
    output_tokens: i64,
    cache_read_tokens: i64,
    cache_creation_tokens: i64,
    latency_ms: i64,
    input_reported: bool,
    output_reported: bool,
    cache_read_reported: bool,
    cache_creation_reported: bool,
}

fn merge_token_field(
    base_tokens: u32,
    base_reported: bool,
    incoming_tokens: u32,
    incoming_reported: bool,
) -> (u32, bool) {
    let reported = base_reported || incoming_reported;
    let tokens = if incoming_reported && (!base_reported || incoming_tokens >= base_tokens) {
        incoming_tokens
    } else {
        base_tokens
    };
    (tokens, reported)
}

fn merge_assistant_usage(
    existing: &ParsedAssistantUsage,
    incoming: &ParsedAssistantUsage,
) -> ParsedAssistantUsage {
    let prefer_incoming_meta = (incoming.stop_reason.is_some() && existing.stop_reason.is_none())
        || (incoming.stop_reason.is_some() == existing.stop_reason.is_some()
            && incoming.output_tokens >= existing.output_tokens);
    let (input_tokens, input_reported) = merge_token_field(
        existing.input_tokens,
        existing.input_reported,
        incoming.input_tokens,
        incoming.input_reported,
    );
    let (output_tokens, output_reported) = merge_token_field(
        existing.output_tokens,
        existing.output_reported,
        incoming.output_tokens,
        incoming.output_reported,
    );
    let (cache_read_tokens, cache_read_reported) = merge_token_field(
        existing.cache_read_tokens,
        existing.cache_read_reported,
        incoming.cache_read_tokens,
        incoming.cache_read_reported,
    );
    let (cache_creation_tokens, cache_creation_reported) = merge_token_field(
        existing.cache_creation_tokens,
        existing.cache_creation_reported,
        incoming.cache_creation_tokens,
        incoming.cache_creation_reported,
    );
    ParsedAssistantUsage {
        message_id: existing.message_id.clone(),
        model: if prefer_incoming_meta && incoming.model != "unknown" {
            incoming.model.clone()
        } else {
            existing.model.clone()
        },
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_creation_tokens,
        input_reported,
        output_reported,
        cache_read_reported,
        cache_creation_reported,
        stop_reason: if prefer_incoming_meta {
            incoming
                .stop_reason
                .clone()
                .or_else(|| existing.stop_reason.clone())
        } else {
            existing
                .stop_reason
                .clone()
                .or_else(|| incoming.stop_reason.clone())
        },
        timestamp: if prefer_incoming_meta {
            incoming
                .timestamp
                .clone()
                .or_else(|| existing.timestamp.clone())
        } else {
            existing
                .timestamp
                .clone()
                .or_else(|| incoming.timestamp.clone())
        },
        session_id: incoming
            .session_id
            .clone()
            .or_else(|| existing.session_id.clone()),
    }
}

fn find_stored_session_row(
    conn: &rusqlite::Connection,
    request_id: &str,
) -> Result<Option<StoredSessionRow>, AppError> {
    conn.prepare_cached(
        "SELECT COALESCE(data_source, 'proxy'), model, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, latency_ms,
                input_reported, output_reported, cache_read_reported, cache_creation_reported
         FROM proxy_request_logs WHERE request_id = ?1",
    )
    .and_then(|mut stmt| {
        stmt.query_row([request_id], |row| {
            Ok(StoredSessionRow {
                data_source: row.get(0)?,
                model: row.get(1)?,
                input_tokens: row.get(2)?,
                output_tokens: row.get(3)?,
                cache_read_tokens: row.get(4)?,
                cache_creation_tokens: row.get(5)?,
                latency_ms: row.get(6)?,
                input_reported: row.get(7)?,
                output_reported: row.get(8)?,
                cache_read_reported: row.get(9)?,
                cache_creation_reported: row.get(10)?,
            })
        })
        .optional()
    })
    .map_err(|e| AppError::Database(format!("查询已入库的会话日志失败: {e}")))
}

/// 一条回复按定价算出来的五项成本：输入、输出、缓存读、缓存写、合计。
fn session_costs(conn: &rusqlite::Connection, msg: &ParsedAssistantUsage) -> ([String; 5], bool) {
    let usage = TokenUsage {
        input_tokens: msg.input_tokens,
        output_tokens: msg.output_tokens,
        cache_read_tokens: msg.cache_read_tokens,
        cache_creation_tokens: msg.cache_creation_tokens,
        model: Some(msg.model.clone()),
        message_id: None,
        ..Default::default()
    };
    match find_model_pricing_for_session(conn, &msg.model) {
        Some(pricing) => {
            let cost = CostCalculator::calculate(&usage, &pricing, Decimal::from(1));
            let complete = is_cost_complete(
                "claude",
                INPUT_TOKEN_SEMANTICS_FRESH,
                CostEvidence {
                    input_tokens: msg.input_tokens,
                    cache_read_tokens: msg.cache_read_tokens,
                    cache_creation_tokens: msg.cache_creation_tokens,
                    input_reported: msg.input_reported,
                    output_reported: msg.output_reported,
                    cache_read_reported: msg.cache_read_reported,
                    cache_creation_reported: msg.cache_creation_reported,
                },
                Some(&pricing),
            );
            (
                [
                    cost.input_cost.to_string(),
                    cost.output_cost.to_string(),
                    cost.cache_read_cost.to_string(),
                    cost.cache_creation_cost.to_string(),
                    cost.total_cost.to_string(),
                ],
                complete,
            )
        }
        None => (std::array::from_fn(|_| "0".to_string()), false),
    }
}

/// 补全一条已经入库的回复。
///
/// 子代理的日志是逐块写的，前面的块只带当时的中间用量（输出 token 只有个位数）。
/// 同步恰好落在一条回复写到一半的时候，就会按中间值入库；最终块到了以后要把
/// 输出 token、成本和耗时补上，否则这条回复的输出永远少记。输入和缓存 token
/// 在第一块里就是准的。
///
/// 只动会话日志导入的明细行。30 天前的明细已经汇总后删除，但一条回复的各块
/// 不会隔这么久才写完，所以不存在「补全一条已汇总的回复」的情况。
fn refresh_session_log_entry_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    msg: &ParsedAssistantUsage,
    latency_ms: Option<i64>,
    stored: &StoredSessionRow,
    dedup_key: &DedupKey,
) -> Result<SessionRowOutcome, AppError> {
    if stored.data_source != "session_log" {
        return Ok(SessionRowOutcome::Skipped);
    }
    let stored_input = u32::try_from(stored.input_tokens.max(0)).unwrap_or(u32::MAX);
    let stored_output = u32::try_from(stored.output_tokens.max(0)).unwrap_or(u32::MAX);
    let stored_cache_read = u32::try_from(stored.cache_read_tokens.max(0)).unwrap_or(u32::MAX);
    let stored_cache_creation =
        u32::try_from(stored.cache_creation_tokens.max(0)).unwrap_or(u32::MAX);
    let (input_tokens, input_reported) = merge_token_field(
        stored_input,
        stored.input_reported,
        msg.input_tokens,
        msg.input_reported,
    );
    let (output_tokens, output_reported) = merge_token_field(
        stored_output,
        stored.output_reported,
        msg.output_tokens,
        msg.output_reported,
    );
    let (cache_read_tokens, cache_read_reported) = merge_token_field(
        stored_cache_read,
        stored.cache_read_reported,
        msg.cache_read_tokens,
        msg.cache_read_reported,
    );
    let (cache_creation_tokens, cache_creation_reported) = merge_token_field(
        stored_cache_creation,
        stored.cache_creation_reported,
        msg.cache_creation_tokens,
        msg.cache_creation_reported,
    );
    let effective_model = if !msg.model.is_empty() && msg.model != "unknown" {
        msg.model.as_str()
    } else if !stored.model.is_empty() && stored.model != "unknown" {
        stored.model.as_str()
    } else {
        msg.model.as_str()
    };
    let model_improved = effective_model != stored.model;
    let usage_improved = i64::from(input_tokens) > stored.input_tokens
        || i64::from(output_tokens) > stored.output_tokens
        || i64::from(cache_read_tokens) > stored.cache_read_tokens
        || i64::from(cache_creation_tokens) > stored.cache_creation_tokens
        || (input_reported && !stored.input_reported)
        || (output_reported && !stored.output_reported)
        || (cache_read_reported && !stored.cache_read_reported)
        || (cache_creation_reported && !stored.cache_creation_reported);
    let latency_ms = latency_ms.map_or(stored.latency_ms, |ms| ms.max(stored.latency_ms));
    if !usage_improved && !model_improved && latency_ms == stored.latency_ms {
        return Ok(SessionRowOutcome::Skipped);
    }

    if !usage_improved && !model_improved {
        conn.execute(
            "UPDATE proxy_request_logs SET latency_ms = ?1 WHERE request_id = ?2",
            rusqlite::params![latency_ms, request_id],
        )
        .map_err(|e| AppError::Database(format!("更新会话日志耗时失败: {e}")))?;
        return Ok(SessionRowOutcome::Updated);
    }

    let merged_dedup_key = DedupKey {
        model: effective_model,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_creation_tokens,
        ..*dedup_key
    };
    // 入库时用量还是中间值，对不上路由服务记的那一行；补全后对上了，说明这次
    // 请求路由服务已经记过，先前入库的这一行是重复的
    if has_matching_proxy_usage_log(conn, &merged_dedup_key)? {
        conn.execute(
            "DELETE FROM proxy_request_logs WHERE request_id = ?1",
            [request_id],
        )
        .map_err(|e| AppError::Database(format!("删除重复的会话日志失败: {e}")))?;
        return Ok(SessionRowOutcome::Updated);
    }

    let merged = ParsedAssistantUsage {
        message_id: msg.message_id.clone(),
        model: effective_model.to_string(),
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_creation_tokens,
        input_reported,
        output_reported,
        cache_read_reported,
        cache_creation_reported,
        stop_reason: msg.stop_reason.clone(),
        timestamp: msg.timestamp.clone(),
        session_id: msg.session_id.clone(),
    };
    let (
        [input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost],
        cost_complete,
    ) = session_costs(conn, &merged);
    conn.execute(
        "UPDATE proxy_request_logs SET
            model = ?17, request_model = ?17,
            input_tokens = ?1, output_tokens = ?2, cache_read_tokens = ?3,
            cache_creation_tokens = ?4, input_cost_usd = ?5, output_cost_usd = ?6,
            cache_read_cost_usd = ?7, cache_creation_cost_usd = ?8, total_cost_usd = ?9,
            latency_ms = ?10, cache_read_reported = ?12, cache_creation_reported = ?13, input_reported = ?14, output_reported = ?15, cost_complete = ?16
         WHERE request_id = ?11",
        rusqlite::params![
            merged.input_tokens,
            merged.output_tokens,
            merged.cache_read_tokens,
            merged.cache_creation_tokens,
            input_cost,
            output_cost,
            cache_read_cost,
            cache_creation_cost,
            total_cost,
            latency_ms,
            request_id,
            merged.cache_read_reported,
            merged.cache_creation_reported,
            merged.input_reported,
            merged.output_reported,
            cost_complete,
            merged.model,
        ],
    )
    .map_err(|e| AppError::Database(format!("补全会话日志失败: {e}")))?;
    Ok(SessionRowOutcome::Updated)
}

/// 把一条回复写进 proxy_request_logs：没入过库就插入，入过库就按需补全
/// （见 [`refresh_session_log_entry_on_conn`]）。
///
/// 调用方持有连接锁（通常在事务内）。`latency_ms` 是按日志时间戳估出来的
/// 请求耗时（含首字等待），估不出来传 None。
fn upsert_session_log_entry_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    msg: &ParsedAssistantUsage,
    latency_ms: Option<i64>,
) -> Result<SessionRowOutcome, AppError> {
    let created_at = msg
        .timestamp
        .as_ref()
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

    let dedup_key = DedupKey {
        app_type: "claude",
        model: &msg.model,
        input_tokens: msg.input_tokens,
        output_tokens: msg.output_tokens,
        cache_read_tokens: msg.cache_read_tokens,
        cache_creation_tokens: msg.cache_creation_tokens,
        created_at,
    };
    if let Some(stored) = find_stored_session_row(conn, request_id)? {
        return refresh_session_log_entry_on_conn(
            conn, request_id, msg, latency_ms, &stored, &dedup_key,
        );
    }
    if has_matching_proxy_usage_log(conn, &dedup_key)? {
        return Ok(SessionRowOutcome::Skipped);
    }

    let (
        [input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost],
        cost_complete,
    ) = session_costs(conn, msg);

    let inserted_rows = conn
        .execute(
            "INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, error_message, session_id,
            provider_type, is_streaming, cost_multiplier, created_at, data_source, cache_read_reported, cache_creation_reported, input_reported, output_reported, cost_complete
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29)",
            rusqlite::params![
                request_id,
                "_session",         // provider_id: 标记为会话来源
                "claude",           // app_type
                msg.model,
                msg.model,          // request_model = model
                msg.input_tokens,
                msg.output_tokens,
                msg.cache_read_tokens,
                msg.cache_creation_tokens,
                input_cost,
                output_cost,
                cache_read_cost,
                cache_creation_cost,
                total_cost,
                latency_ms.unwrap_or(0), // latency_ms: 按时间戳估算，0 = 没有计时
                Option::<i64>::None, // first_token_ms: 会话日志无此数据
                200i64,             // status_code: 会话日志中的请求只要产生计费 token 即视为成功
                Option::<String>::None, // error_message
                msg.session_id,
                Some("session_log"), // provider_type
                1i64,               // is_streaming: Claude Code 通常使用流式
                "1.0",              // cost_multiplier
                created_at,
                "session_log",      // data_source
            msg.cache_read_reported,
            msg.cache_creation_reported,
            msg.input_reported,
            msg.output_reported,
            cost_complete,
            ],
        )
        .map_err(|e| AppError::Database(format!("插入会话日志失败: {e}")))?;

    Ok(if inserted_rows > 0 {
        SessionRowOutcome::Inserted
    } else {
        SessionRowOutcome::Skipped
    })
}

/// 从 model_pricing 表查找模型定价（支持模糊匹配）
fn find_model_pricing_for_session(
    conn: &rusqlite::Connection,
    model_id: &str,
) -> Option<ModelPricing> {
    find_model_pricing(conn, model_id)
}

/// 查询数据来源分布统计
pub fn get_data_source_breakdown(db: &Database) -> Result<Vec<DataSourceSummary>, AppError> {
    let conn = lock_conn!(db.conn);

    let effective_filter = effective_usage_log_filter("l");
    let sql = format!(
        "SELECT COALESCE(l.data_source, 'proxy') as ds, COUNT(*) as cnt,
                COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as cost
         FROM proxy_request_logs l
         WHERE {effective_filter}
         GROUP BY ds
         ORDER BY cnt DESC"
    );

    let mut stmt = conn.prepare(&sql)?;

    let rows = stmt.query_map([], |row| {
        Ok(DataSourceSummary {
            data_source: row.get(0)?,
            request_count: row.get::<_, i64>(1)? as u32,
            total_cost_usd: format!("{:.6}", row.get::<_, f64>(2)?),
        })
    })?;

    let mut summaries = Vec::new();
    for row in rows {
        summaries.push(row.map_err(|e| AppError::Database(e.to_string()))?);
    }

    Ok(summaries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_result_notification_is_coalesced_to_one_call() {
        crate::usage_events::take_test_notify_count();
        notify_sync_result(&SessionSyncResult::default());
        let result = SessionSyncResult {
            imported: 25,
            ..SessionSyncResult::default()
        };
        notify_sync_result(&result);
        assert_eq!(crate::usage_events::take_test_notify_count(), 1);
    }

    #[test]
    fn last_sync_completed_at_only_moves_forward() {
        // 别的测试会跑 sync_all_unlocked 记下「现在」，这里用一小时后的时间避开它们
        let later = chrono::Utc::now().timestamp_millis() + 3_600_000;
        record_sync_completed(later);
        assert_eq!(last_sync_completed_at(), Some(later));

        record_sync_completed(later - 1_000);
        assert_eq!(last_sync_completed_at(), Some(later));
    }

    #[tokio::test]
    async fn session_sync_mutex_serializes_callers() {
        let first = session_sync_mutex().lock().await;
        assert!(session_sync_mutex().try_lock().is_err());
        drop(first);
        assert!(session_sync_mutex().try_lock().is_ok());
    }

    #[test]
    fn test_parse_usage_from_jsonl_line() {
        let line = r#"{"type":"assistant","message":{"id":"msg_test123","model":"claude-opus-4-6","usage":{"input_tokens":3,"output_tokens":150,"cache_read_input_tokens":5000,"cache_creation_input_tokens":10000},"stop_reason":"end_turn"},"timestamp":"2026-04-05T12:00:00Z","sessionId":"session-abc"}"#;

        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(
            value.get("type").and_then(|t| t.as_str()),
            Some("assistant")
        );

        let message = value.get("message").unwrap();
        let usage = message.get("usage").unwrap();

        assert_eq!(usage.get("input_tokens").unwrap().as_u64().unwrap(), 3);
        assert_eq!(usage.get("output_tokens").unwrap().as_u64().unwrap(), 150);
        assert_eq!(
            usage
                .get("cache_read_input_tokens")
                .unwrap()
                .as_u64()
                .unwrap(),
            5000
        );
        assert_eq!(
            usage
                .get("cache_creation_input_tokens")
                .unwrap()
                .as_u64()
                .unwrap(),
            10000
        );
        assert_eq!(
            message.get("stop_reason").unwrap().as_str().unwrap(),
            "end_turn"
        );
    }

    #[test]
    fn test_dedup_by_message_id() {
        // 同一个 message.id 有多条，应该取 stop_reason 有值的那条
        let mut messages: HashMap<String, ParsedAssistantUsage> = HashMap::new();

        // 中间条目（无 stop_reason）
        let intermediate = ParsedAssistantUsage {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            cache_creation_reported: true,
            message_id: "msg_1".to_string(),
            model: "claude-opus-4-6".to_string(),
            input_tokens: 3,
            output_tokens: 26,
            cache_read_tokens: 5000,
            cache_creation_tokens: 10000,
            stop_reason: None,
            timestamp: Some("2026-04-05T12:00:00Z".to_string()),
            session_id: None,
        };
        messages.insert("msg_1".to_string(), intermediate);

        // 最终条目（有 stop_reason）
        let final_entry = ParsedAssistantUsage {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            cache_creation_reported: true,
            message_id: "msg_1".to_string(),
            model: "claude-opus-4-6".to_string(),
            input_tokens: 3,
            output_tokens: 1349,
            cache_read_tokens: 5000,
            cache_creation_tokens: 10000,
            stop_reason: Some("end_turn".to_string()),
            timestamp: Some("2026-04-05T12:00:00Z".to_string()),
            session_id: None,
        };

        // 应该替换
        let should_replace = final_entry.stop_reason.is_some()
            && messages.get("msg_1").unwrap().stop_reason.is_none();
        assert!(should_replace);

        messages.insert("msg_1".to_string(), final_entry);
        assert_eq!(messages.get("msg_1").unwrap().output_tokens, 1349);
    }

    #[test]
    fn test_insert_claude_session_skips_matching_proxy_log() -> Result<(), AppError> {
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
                    "proxy-different-id",
                    "openai-compatible",
                    "claude",
                    "claude-sonnet-4-5",
                    "claude-sonnet-4-5",
                    100,
                    20,
                    10,
                    5,
                    "0.10",
                    100,
                    200,
                    1000,
                    "proxy"
                ],
            )?;
        }

        let msg = ParsedAssistantUsage {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            cache_creation_reported: true,
            message_id: "msg_1".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            input_tokens: 100,
            output_tokens: 20,
            cache_read_tokens: 10,
            cache_creation_tokens: 5,
            stop_reason: Some("end_turn".to_string()),
            timestamp: Some("1970-01-01T00:16:45Z".to_string()),
            session_id: Some("session-1".to_string()),
        };

        let outcome = {
            let conn = lock_conn!(db.conn);
            upsert_session_log_entry_on_conn(&conn, "session:msg_1", &msg, None)?
        };
        assert_eq!(outcome, SessionRowOutcome::Skipped);

        let conn = lock_conn!(db.conn);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 1);

        Ok(())
    }

    #[test]
    fn test_collect_jsonl_files_includes_subagents() {
        let tmp = std::env::temp_dir().join(format!("fyagent-test-{}", uuid::Uuid::new_v4()));
        let project = tmp.join("project");
        let session_dir = project.join("test-session");
        let subagents_dir = session_dir.join("subagents");
        fs::create_dir_all(&subagents_dir).unwrap();

        fs::write(project.join("main.jsonl"), "{}").unwrap();
        fs::write(subagents_dir.join("agent-abc.jsonl"), "{}").unwrap();

        let mut errors = Vec::new();
        let files = collect_jsonl_files(&tmp, &mut errors);
        assert!(errors.is_empty());
        assert_eq!(files.len(), 2);
        let paths: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        assert!(paths.iter().any(|p| p.contains("main.jsonl")));
        assert!(paths.iter().any(|p| p.contains("agent-abc.jsonl")));

        fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn test_collect_jsonl_files_includes_workflow_subagents() {
        // Claude Code Workflow 把子 agent transcript 嵌在
        // 项目/SESSION_ID/subagents/workflows/wf_<ID>/ 下，比普通子 agent 深一层。
        let tmp = std::env::temp_dir().join(format!("fyagent-test-{}", uuid::Uuid::new_v4()));
        let project = tmp.join("project");
        let session_dir = project.join("test-session");
        let subagents_dir = session_dir.join("subagents");
        let wf_dir = subagents_dir.join("workflows").join("wf_test123");
        fs::create_dir_all(&wf_dir).unwrap();

        fs::write(project.join("main.jsonl"), "{}").unwrap();
        fs::write(subagents_dir.join("agent-plain.jsonl"), "{}").unwrap();
        fs::write(wf_dir.join("agent-wf.jsonl"), "{}").unwrap();
        // journal.jsonl 也会被收集，但解析时因无 assistant 行而产出 0 条
        fs::write(wf_dir.join("journal.jsonl"), "{}").unwrap();

        let mut errors = Vec::new();
        let files = collect_jsonl_files(&tmp, &mut errors);
        assert!(errors.is_empty());
        let paths: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();

        // 主会话 + 普通子 agent + Workflow 子 agent(agent-wf + journal) = 4
        assert_eq!(files.len(), 4);
        assert!(paths.iter().any(|p| p.contains("main.jsonl")));
        assert!(paths.iter().any(|p| p.contains("agent-plain.jsonl")));
        assert!(
            paths.iter().any(|p| p.contains("agent-wf.jsonl")),
            "Workflow 子 agent transcript 必须被收集"
        );

        fs::remove_dir_all(&tmp).ok();
    }

    /// 构造一行带计费 token 的 assistant JSONL
    fn assistant_line(msg_id: &str, output_tokens: u32) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"id":"{msg_id}","model":"claude-opus-4-8","usage":{{"input_tokens":10,"output_tokens":{output_tokens},"cache_read_input_tokens":100,"cache_creation_input_tokens":50}},"stop_reason":"end_turn"}},"timestamp":"2026-06-07T13:01:23Z","sessionId":"session-x"}}"#
        )
    }

    fn byte_cursor(db: &Database, path: &Path) -> Option<i64> {
        load_sync_cursors(db)
            .unwrap()
            .get(path.to_string_lossy().as_ref())
            .and_then(|c| c.last_byte_offset)
    }

    fn sync_with_cursor(db: &Database, path: &Path) -> Result<ClaudeFileSync, AppError> {
        let cursors = load_sync_cursors(db)?;
        let cursor = cursors.get(path.to_string_lossy().as_ref()).copied();
        sync_single_file(db, path, cursor.as_ref())
    }

    fn bump_mtime(path: &Path) {
        // 测试内两次写入可能落在文件系统 mtime 精度的同一 tick 里，
        // 显式后移 mtime 确保第二轮扫描不被 mtime 门挡住
        let later = SystemTime::now() + std::time::Duration::from_secs(2);
        let file = fs::OpenOptions::new().append(true).open(path).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(later))
            .unwrap();
    }

    #[test]
    fn source_sync_requires_a_complete_read_and_retains_last_success() -> Result<(), AppError> {
        let db = Database::memory()?;
        let mut aggregate = SessionSyncResult::default();
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("unmetered.jsonl");
        fs::write(&file, concat!("{malformed}\n", r#"{"type":"user"}"#, "\n")).unwrap();
        let file_result = sync_single_file(&db, &file, None)?;
        assert_eq!(file_result.imported, 0);
        let state = || -> Result<(bool, Option<i64>), AppError> {
            let conn = lock_conn!(db.conn);
            Ok(conn.query_row("SELECT readable, last_success_at_ms FROM usage_source_sync WHERE app_type = 'claude'", [], |r| Ok((r.get(0)?, r.get(1)?)))?)
        };
        merge_sync_step(
            &db,
            &mut aggregate,
            "claude",
            Ok(SessionSyncResult::default()),
        );
        assert_eq!(state()?, (false, None));
        merge_sync_step(
            &db,
            &mut aggregate,
            "claude",
            Ok(SessionSyncResult {
                files_scanned: 1,
                ..Default::default()
            }),
        );
        assert_eq!(state()?, (false, None));
        {
            let conn = lock_conn!(db.conn);
            let status: String = conn.query_row(
                "SELECT scan_status FROM usage_source_sync WHERE app_type='claude'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(status, "unmetered");
        }
        merge_sync_step(
            &db,
            &mut aggregate,
            "claude",
            Ok(SessionSyncResult {
                files_scanned: 1,
                imported: 1,
                ..Default::default()
            }),
        );
        // With previously established metering, an unchanged file establishes a successful idle scan.
        merge_sync_step(
            &db,
            &mut aggregate,
            "claude",
            Ok(SessionSyncResult {
                files_scanned: 1,
                ..Default::default()
            }),
        );
        let (readable, last_success) = state()?;
        assert!(readable && last_success.is_some());
        for scan in [
            Ok(SessionSyncResult {
                files_scanned: 1,
                imported: 1,
                errors: vec!["unreadable directory".into()],
                ..Default::default()
            }),
            Ok(SessionSyncResult {
                files_scanned: 1,
                deferred_files: 1,
                ..Default::default()
            }),
            Err(AppError::Config("unreadable".into())),
            Ok(SessionSyncResult::default()),
        ] {
            merge_sync_step(&db, &mut aggregate, "claude", scan);
            assert_eq!(state()?, (false, last_success));
        }
        Ok(())
    }

    #[test]
    fn native_cache_presence_survives_storage_and_daily_rollup() -> Result<(), AppError> {
        let db = Database::memory()?;
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("usage.jsonl");
        let make_line = |id: &str, usage: serde_json::Value| {
            serde_json::json!({"type":"assistant","message":{"id":id,"model":"fixture","usage":usage,"stop_reason":"end_turn"},"timestamp":"2020-01-05T12:00:00Z"}).to_string()
        };
        let unknown = make_line(
            "missing",
            serde_json::json!({"input_tokens":12,"output_tokens":1}),
        );
        let zero = make_line(
            "zero",
            serde_json::json!({"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}),
        );
        fs::write(&file, format!("{unknown}\n{zero}\n")).unwrap();
        assert_eq!(sync_single_file(&db, &file, None)?.imported, 2);
        {
            let conn = lock_conn!(db.conn);
            for (id, expected) in [("session:missing", (0, 0)), ("session:zero", (1, 1))] {
                let flags: (i64, i64) = conn.query_row("SELECT cache_read_reported, cache_creation_reported FROM proxy_request_logs WHERE request_id=?1", [id], |r| Ok((r.get(0)?,r.get(1)?)))?;
                assert_eq!(flags, expected);
            }
        }
        assert_eq!(db.rollup_and_prune(30)?, 2);
        let conn = lock_conn!(db.conn);
        let counts: (i64, i64, i64) = conn.query_row("SELECT request_count, cache_read_reported, cache_creation_reported FROM usage_daily_rollups", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        assert_eq!(counts, (2, 1, 1));
        Ok(())
    }

    #[test]
    fn test_incremental_append_advances_byte_cursor() -> Result<(), AppError> {
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        fs::write(
            &file,
            format!(
                "{}\n{}\n",
                assistant_line("msg_a", 5),
                assistant_line("msg_b", 6)
            ),
        )
        .unwrap();
        let first = sync_with_cursor(&db, &file)?;
        assert_eq!(first.imported, 2);
        assert!(!first.incomplete_tail);
        let size_after_first = fs::metadata(&file).unwrap().len() as i64;
        assert_eq!(byte_cursor(&db, &file), Some(size_after_first));

        // 追加两行后只导入新增，游标推进到新末尾
        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(format!("{}\n", assistant_line("msg_c", 7)).as_bytes());
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!((second.imported, second.skipped), (1, 0));
        let size_after_second = fs::metadata(&file).unwrap().len() as i64;
        assert_eq!(byte_cursor(&db, &file), Some(size_after_second));

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_complete_tail_without_newline_imports_but_holds_cursor() -> Result<(), AppError> {
        // 尾段是完整 JSON 但没有换行符：应当导入（不丢数据），但游标停在
        // 上一个完整行末尾；补全换行后重扫靠 request_id 去重不双算
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        let first_line = format!("{}\n", assistant_line("msg_a", 5));
        fs::write(
            &file,
            format!("{first_line}{}", assistant_line("msg_tail", 6)),
        )
        .unwrap();
        let first = sync_with_cursor(&db, &file)?;
        assert_eq!(first.imported, 2, "无换行的完整尾段也必须导入");
        assert!(first.incomplete_tail);
        assert_eq!(
            byte_cursor(&db, &file),
            Some(first_line.len() as i64),
            "游标不得越过未终结的尾段"
        );

        // 补全换行 + 追加新行：尾段被重扫但去重，只导入新行
        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(format!("\n{}\n", assistant_line("msg_c", 7)).as_bytes());
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!((second.imported, second.skipped), (1, 1));
        assert!(!second.incomplete_tail);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_partial_line_completed_later_is_not_lost() -> Result<(), AppError> {
        // 回归（行号游标的数据丢失 bug）：写入方掉在半行时，旧实现把半行
        // 计入行号游标，补全后该行因 line_offset 已计数被永久跳过。字节
        // 游标只推进到最后一个完整行，补全后必须导入
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        let first_line = format!("{}\n", assistant_line("msg_a", 5));
        let full_second = assistant_line("msg_partial", 6);
        let (head, rest) = full_second.split_at(full_second.len() / 2);
        fs::write(&file, format!("{first_line}{head}")).unwrap();
        let first = sync_with_cursor(&db, &file)?;
        assert_eq!(first.imported, 1, "半行不可解析，只导入完整行");
        assert!(first.incomplete_tail);
        assert_eq!(byte_cursor(&db, &file), Some(first_line.len() as i64));

        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(format!("{rest}\n").as_bytes());
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!(second.imported, 1, "补全后的行必须被导入，不得因游标丢失");

        let conn = lock_conn!(db.conn);
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = 'session:msg_partial')",
            [],
            |row| row.get(0),
        )?;
        assert!(exists);
        drop(conn);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_truncated_file_pins_cursor_at_eof_without_replay() -> Result<(), AppError> {
        // 文件被外部截断（游标超过新大小）：游标钉到当前 EOF、不重放旧
        // 区间。关键场景：明细已被 rollup_and_prune 剪掉（这里导入后删掉
        // 模拟），request_id 去重失明——若回退从头重扫，截断文件里残留的
        // msg_a 会重导并在下次 rollup 二次累加。代价（刻意）：msg_a 也
        // 不再重放，丢行优于双算
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        fs::write(
            &file,
            format!(
                "{}\n{}\n",
                assistant_line("msg_a", 5),
                assistant_line("msg_b", 6)
            ),
        )
        .unwrap();
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 2);

        // 模拟 rollup 剪掉明细
        {
            let conn = lock_conn!(db.conn);
            conn.execute("DELETE FROM proxy_request_logs", [])?;
        }

        fs::write(&file, format!("{}\n", assistant_line("msg_a", 5))).unwrap();
        bump_mtime(&file);
        let rescan = sync_with_cursor(&db, &file)?;
        assert_eq!(
            (rescan.imported, rescan.skipped),
            (0, 0),
            "截断后不重放任何旧区间"
        );
        assert_eq!(
            rescan.pinned_rewrite,
            Some("截断"),
            "永久跳过必须上报，不得静默成功"
        );
        let size = fs::metadata(&file).unwrap().len() as i64;
        assert_eq!(byte_cursor(&db, &file), Some(size), "游标钉在当前 EOF");
        {
            let conn = lock_conn!(db.conn);
            let rows: i64 =
                conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |r| r.get(0))?;
            assert_eq!(rows, 0, "已剪明细不得被重导");
        }

        // 钉住后追加恢复正常增量
        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(format!("{}\n", assistant_line("msg_c", 7)).as_bytes());
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let after = sync_with_cursor(&db, &file)?;
        assert_eq!((after.imported, after.skipped), (1, 0), "追加恢复增量");

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_same_size_rewrite_detected_by_tail_fingerprint() -> Result<(), AppError> {
        // 同尺寸重写靠 size 检测不出来（游标仍在范围内），只有游标边界前
        // 的尾部指纹能发现。检出后同样钉 EOF 不重放：重写内容里可能混着
        // 已剪的旧事件，从旧偏移切入或回头重扫都会双算
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");

        fs::write(&file, format!("{}\n", assistant_line("msg_a", 5))).unwrap();
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
        let original_size = fs::metadata(&file).unwrap().len() as i64;

        // 等长不同内容的重写（msg_x 与 msg_a 同字节数）
        fs::write(&file, format!("{}\n", assistant_line("msg_x", 5))).unwrap();
        bump_mtime(&file);
        assert_eq!(
            fs::metadata(&file).unwrap().len() as i64,
            original_size,
            "前置条件：重写后文件大小不变"
        );
        let rescan = sync_with_cursor(&db, &file)?;
        assert_eq!(
            (rescan.imported, rescan.skipped),
            (0, 0),
            "指纹失配后不重放重写内容"
        );
        assert_eq!(
            rescan.pinned_rewrite,
            Some("重写"),
            "永久跳过必须上报，不得静默成功"
        );
        {
            let conn = lock_conn!(db.conn);
            let msg_x_rows: i64 = conn.query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = ?1",
                rusqlite::params![format!(
                    "{}msg_x",
                    crate::proxy::usage::parser::SESSION_REQUEST_ID_PREFIX
                )],
                |row| row.get(0),
            )?;
            assert_eq!(msg_x_rows, 0, "重写内容不得入库");
        }
        assert_eq!(byte_cursor(&db, &file), Some(original_size));

        // 指纹已按新内容更新：之后的追加恢复正常增量
        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(format!("{}\n", assistant_line("msg_c", 7)).as_bytes());
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let after = sync_with_cursor(&db, &file)?;
        assert_eq!((after.imported, after.skipped), (1, 0), "追加恢复增量");

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_legacy_line_cursor_converts_without_reimport() -> Result<(), AppError> {
        // 升级路径：存量行只有行号游标（last_byte_offset 为 NULL）→ 按行号
        // 跳过前 L 行转换为字节位置，只导入其后的新行。关键场景：msg_a 的
        // 明细行已被 rollup_and_prune 剪掉（这里刻意不预插），request_id
        // 去重对它失明——若退化为全量重读，msg_a 会被重导并在下次 rollup
        // 时二次累加
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");
        let file_path_str = file.to_string_lossy().to_string();

        fs::write(
            &file,
            format!(
                "{}\n{}\n",
                assistant_line("msg_a", 5),
                assistant_line("msg_b", 6)
            ),
        )
        .unwrap();

        // 旧版本游标：行号=1（msg_a 旧代码导入过、明细已剪），无字节游标，mtime 旧值
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, 1, 1, 1)",
                rusqlite::params![file_path_str],
            )?;
        }

        let result = sync_with_cursor(&db, &file)?;
        assert_eq!(
            (result.imported, result.skipped),
            (1, 0),
            "只导入行号游标之后的 msg_b，已剪的 msg_a 不重导"
        );
        let conn = lock_conn!(db.conn);
        let msg_a_rows: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = ?1",
            rusqlite::params![format!(
                "{}msg_a",
                crate::proxy::usage::parser::SESSION_REQUEST_ID_PREFIX
            )],
            |row| row.get(0),
        )?;
        drop(conn);
        assert_eq!(msg_a_rows, 0, "msg_a 不得被重导");
        let size = fs::metadata(&file).unwrap().len() as i64;
        assert_eq!(byte_cursor(&db, &file), Some(size), "转换后写入字节游标");

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_legacy_line_cursor_beyond_eof_imports_nothing() -> Result<(), AppError> {
        // 行号游标超过文件行数（截断/重写后变短）：转换停在 EOF，不导入
        // 任何行——等价旧行号游标对截断文件的"新内容行号偏小被跳过"语义
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");
        let file_path_str = file.to_string_lossy().to_string();

        fs::write(&file, format!("{}\n", assistant_line("msg_a", 5))).unwrap();
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO session_log_sync (file_path, last_modified, last_line_offset, last_synced_at)
                 VALUES (?1, 1, 5, 1)",
                rusqlite::params![file_path_str],
            )?;
        }

        let result = sync_with_cursor(&db, &file)?;
        assert_eq!((result.imported, result.skipped), (0, 0));
        let size = fs::metadata(&file).unwrap().len() as i64;
        assert_eq!(byte_cursor(&db, &file), Some(size), "游标停在 EOF");

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_sync_imports_billable_message_without_stop_reason() -> Result<(), AppError> {
        // 回归：stop_reason 缺失但有真实 cache/input 成本的 message（Workflow /
        // 子 agent 常见的「只有 message_start 快照、没写最终块」形态）必须被计入，
        // 不能因缺 stop_reason 或 output==0 而整条丢弃；全 0 token 的占位行仍应跳过。
        let db = Database::memory()?;
        let tmp = std::env::temp_dir().join(format!("fyagent-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("agent-wf.jsonl");

        // 第一行：无 stop_reason、output=1，但 cache_read/cache_creation 很大 → 应导入
        // 第二行：全部 token 为 0 → 应跳过（无计费意义）
        let billable = r#"{"type":"assistant","message":{"id":"msg_nostop","model":"claude-opus-4-8","usage":{"input_tokens":2,"output_tokens":1,"cache_read_input_tokens":48719,"cache_creation_input_tokens":2061}},"timestamp":"2026-06-07T13:01:23Z","sessionId":"session-wf"}"#;
        let empty = r#"{"type":"assistant","message":{"id":"msg_empty","model":"claude-opus-4-8","usage":{"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}},"timestamp":"2026-06-07T13:01:24Z","sessionId":"session-wf"}"#;
        fs::write(&file, format!("{billable}\n{empty}\n")).unwrap();

        let file_sync = sync_single_file(&db, &file, None)?;
        assert_eq!(
            file_sync.imported, 1,
            "有 cache 成本但无 stop_reason 的 message 必须被导入"
        );

        let conn = lock_conn!(db.conn);
        let cache_read: i64 = conn.query_row(
            "SELECT cache_read_tokens FROM proxy_request_logs WHERE request_id = 'session:msg_nostop'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(cache_read, 48719, "cache_read 必须被完整记录");
        let empty_exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = 'session:msg_empty')",
            [],
            |row| row.get(0),
        )?;
        assert!(!empty_exists, "全 0 token 的 message 应被跳过");
        drop(conn);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    fn chain_uuid(n: u8) -> String {
        format!("00000000-0000-4000-8000-0000000000{n:02x}")
    }

    /// 一行不带用量的日志（用户消息、工具结果、attachment），只有链信息
    fn chain_line(kind: &str, uuid: u8, parent: Option<u8>, timestamp: &str) -> String {
        let parent = parent.map_or("null".to_string(), |p| format!("\"{}\"", chain_uuid(p)));
        format!(
            r#"{{"parentUuid":{parent},"type":"{kind}","uuid":"{}","timestamp":"{timestamp}","sessionId":"session-t"}}"#,
            chain_uuid(uuid)
        )
    }

    /// 一条回复里的一个内容块；同一条回复的各块共用 message.id 和最终用量
    /// （主会话的写法：整条回复结束时一次写完）
    fn assistant_block(
        msg_id: &str,
        uuid: u8,
        parent: u8,
        block_index: u32,
        timestamp: &str,
    ) -> String {
        assistant_block_with(msg_id, uuid, parent, block_index, timestamp, 900, true)
    }

    /// 子代理的写法是逐块写：非末块只带当时的输出 token，也没有 stop_reason
    fn assistant_block_with(
        msg_id: &str,
        uuid: u8,
        parent: u8,
        block_index: u32,
        timestamp: &str,
        output_tokens: u32,
        finished: bool,
    ) -> String {
        let stop_reason = if finished { "\"tool_use\"" } else { "null" };
        format!(
            r#"{{"parentUuid":"{}","type":"assistant","uuid":"{}","apiBlockIndex":{block_index},"message":{{"id":"{msg_id}","model":"claude-opus-4-8","usage":{{"input_tokens":10,"output_tokens":{output_tokens},"cache_read_input_tokens":0,"cache_creation_input_tokens":0}},"stop_reason":{stop_reason}}},"timestamp":"{timestamp}","sessionId":"session-t"}}"#,
            chain_uuid(parent),
            chain_uuid(uuid)
        )
    }

    fn append_lines(file: &Path, lines: &[String]) {
        let mut content = fs::read(file).unwrap_or_default();
        content.extend_from_slice((lines.join("\n") + "\n").as_bytes());
        fs::write(file, &content).unwrap();
        bump_mtime(file);
    }

    /// (输出 token, 合计成本, 耗时)
    fn stored_row(db: &Database, msg_id: &str) -> Option<(i64, String, i64)> {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT output_tokens, total_cost_usd, latency_ms FROM proxy_request_logs
             WHERE request_id = ?1",
            [format!("session:{msg_id}")],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .unwrap()
    }

    fn latency_of(db: &Database, msg_id: &str) -> i64 {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT latency_ms FROM proxy_request_logs WHERE request_id = ?1",
            [format!("session:{msg_id}")],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn temp_session_file() -> (PathBuf, PathBuf) {
        let tmp = std::env::temp_dir().join(format!("cc-switch-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("session.jsonl");
        (tmp, file)
    }

    #[test]
    fn test_latency_spans_from_tool_result_to_last_block() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        let lines = [
            // 起点：工具结果
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            chain_line("attachment", 2, Some(1), "2026-06-07T13:00:00.003Z"),
            // 回复开始后才补记的 attachment，时间戳比第一块还晚，不能当起点
            chain_line("attachment", 3, Some(2), "2026-06-07T13:00:05.001Z"),
            assistant_block("msg_t", 4, 3, 0, "2026-06-07T13:00:05.000Z"),
            assistant_block("msg_t", 5, 4, 1, "2026-06-07T13:00:07.000Z"),
            // 并行工具调用：前一个工具的结果插在同一条回复的两块中间
            chain_line("user", 6, Some(5), "2026-06-07T13:00:08.000Z"),
            assistant_block("msg_t", 7, 6, 2, "2026-06-07T13:00:12.500Z"),
        ];
        fs::write(&file, lines.join("\n") + "\n").unwrap();

        let file_sync = sync_single_file(&db, &file, None)?;
        assert_eq!(file_sync.imported, 1);
        assert_eq!(latency_of(&db, "msg_t"), 12_500);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_latency_start_is_found_before_the_cursor() -> Result<(), AppError> {
        // 工具结果先落盘、被上一轮同步读走；回复结束时才整条写出，
        // 它的起点行在游标前面
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        let before = [
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            chain_line("attachment", 2, Some(1), "2026-06-07T13:00:00.003Z"),
        ];
        fs::write(&file, before.join("\n") + "\n").unwrap();
        let first = sync_with_cursor(&db, &file)?;
        assert_eq!(first.imported, 0);

        let mut content = fs::read(&file).unwrap();
        content.extend_from_slice(
            format!(
                "{}\n",
                assistant_block("msg_t", 3, 2, 0, "2026-06-07T13:00:09.000Z")
            )
            .as_bytes(),
        );
        fs::write(&file, &content).unwrap();
        bump_mtime(&file);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!(second.imported, 1);
        assert_eq!(latency_of(&db, "msg_t"), 9_000);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_latency_is_not_estimated_without_a_reliable_start() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        let lines = [
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            // 看不到第一块：最先出现的是第 2 块，它的父行是插进来的工具结果
            assistant_block("msg_no_first", 2, 1, 2, "2026-06-07T13:00:09.000Z"),
            // 父行不在文件里
            assistant_block("msg_orphan", 3, 9, 0, "2026-06-07T13:00:20.000Z"),
            // 起点和结束挨得太近，不像一次真实请求
            chain_line("user", 4, None, "2026-06-07T13:01:00.000Z"),
            assistant_block("msg_instant", 5, 4, 0, "2026-06-07T13:01:00.020Z"),
        ];
        fs::write(&file, lines.join("\n") + "\n").unwrap();

        let file_sync = sync_single_file(&db, &file, None)?;
        assert_eq!(file_sync.imported, 3);
        assert_eq!(latency_of(&db, "msg_no_first"), 0);
        assert_eq!(latency_of(&db, "msg_orphan"), 0);
        assert_eq!(latency_of(&db, "msg_instant"), 0);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_partial_subagent_reply_is_completed_by_its_final_block() -> Result<(), AppError> {
        let first_block = [
            chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
            // 逐块写：第一块落盘时输出 token 还只是开头的几个
            assistant_block_with("msg_s", 2, 1, 0, "2026-06-07T13:00:02.000Z", 5, false),
        ];
        let final_block = [assistant_block_with(
            "msg_s",
            3,
            2,
            1,
            "2026-06-07T13:00:30.000Z",
            4_660,
            true,
        )];

        // 同步恰好落在两块之间
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        append_lines(&file, &first_block);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
        assert_eq!(
            stored_row(&db, "msg_s").map(|row| (row.0, row.2)),
            Some((5, 0))
        );
        append_lines(&file, &final_block);
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!((second.imported, second.skipped), (1, 0));

        // 对照：整条回复在一轮同步里读到
        let whole_db = Database::memory()?;
        let (whole_tmp, whole_file) = temp_session_file();
        append_lines(&whole_file, &first_block);
        append_lines(&whole_file, &final_block);
        sync_with_cursor(&whole_db, &whole_file)?;

        let completed = stored_row(&db, "msg_s");
        assert_eq!(completed, stored_row(&whole_db, "msg_s"));
        assert_eq!(completed.map(|row| (row.0, row.2)), Some((4_660, 30_000)));

        // 再同步一轮不会重复补
        bump_mtime(&file);
        let third = sync_with_cursor(&db, &file)?;
        assert_eq!((third.imported, third.skipped), (0, 0));

        fs::remove_dir_all(&tmp).ok();
        fs::remove_dir_all(&whole_tmp).ok();
        Ok(())
    }

    #[test]
    fn test_latency_is_extended_when_later_blocks_arrive() -> Result<(), AppError> {
        // 主会话的各块都带最终用量；同步读在一次写入的中途时，先按前几块算了
        // 较短的耗时，后面的块到了要补上
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        append_lines(
            &file,
            &[
                chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
                assistant_block("msg_t", 2, 1, 0, "2026-06-07T13:00:05.000Z"),
            ],
        );
        sync_with_cursor(&db, &file)?;
        assert_eq!(latency_of(&db, "msg_t"), 5_000);

        append_lines(
            &file,
            &[
                chain_line("user", 3, Some(2), "2026-06-07T13:00:06.000Z"),
                assistant_block("msg_t", 4, 3, 1, "2026-06-07T13:00:12.500Z"),
            ],
        );
        let second = sync_with_cursor(&db, &file)?;
        assert_eq!(second.imported, 1);
        assert_eq!(latency_of(&db, "msg_t"), 12_500);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_completed_reply_matching_a_proxy_log_is_removed() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        append_lines(
            &file,
            &[
                chain_line("user", 1, None, "2026-06-07T13:00:00.000Z"),
                assistant_block_with("msg_p", 2, 1, 0, "2026-06-07T13:00:02.000Z", 5, false),
            ],
        );
        // 中间值对不上路由服务记的那一行，先入了库
        sync_with_cursor(&db, &file)?;
        assert!(stored_row(&db, "msg_p").is_some());

        // 请求结束后路由服务记下了同一次请求
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                rusqlite::params![
                    "proxy-id",
                    "p1",
                    "claude",
                    "claude-opus-4-8",
                    "claude-opus-4-8",
                    10,
                    4_660,
                    0,
                    0,
                    "0.10",
                    30_000,
                    200,
                    parse_timestamp_millis("2026-06-07T13:00:30.000Z").unwrap() / 1000,
                    "proxy"
                ],
            )?;
        }
        append_lines(
            &file,
            &[assistant_block_with(
                "msg_p",
                3,
                2,
                1,
                "2026-06-07T13:00:30.000Z",
                4_660,
                true,
            )],
        );
        sync_with_cursor(&db, &file)?;

        assert_eq!(stored_row(&db, "msg_p"), None);
        let conn = lock_conn!(db.conn);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 1);
        drop(conn);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_collect_jsonl_files_propagates_read_dir_errors() {
        let tmp = std::env::temp_dir().join(format!("fyagent-err-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let not_a_dir = tmp.join("regular-file");
        fs::write(&not_a_dir, "x").unwrap();

        let mut errors = Vec::new();
        let files = collect_jsonl_files(&not_a_dir, &mut errors);
        assert!(files.is_empty());
        assert!(!errors.is_empty());

        fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn test_source_sync_stays_complete_when_proxy_rows_or_suspected_duplicates_exist(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, input_tokens, output_tokens,
                    total_cost_usd, latency_ms, status_code, created_at, data_source,
                    input_reported, output_reported
                 ) VALUES ('p-1', 'p', 'claude-desktop', 'claude-sonnet-4-6', 100, 20, '0.1', 10, 200, 1000, 'proxy', 1, 1)",
                [],
            )?;
        }

        let mut aggregate = SessionSyncResult::default();
        merge_sync_step(
            &db,
            &mut aggregate,
            "claude",
            Ok(SessionSyncResult {
                files_scanned: 1,
                skipped: 1,
                ..Default::default()
            }),
        );
        let claude_status: String = lock_conn!(db.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'claude'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(claude_status, "complete");

        merge_sync_step(
            &db,
            &mut aggregate,
            "codex",
            Ok(SessionSyncResult {
                files_scanned: 1,
                suspected_duplicates: 1,
                ..Default::default()
            }),
        );
        let codex_status: String = lock_conn!(db.conn).query_row(
            "SELECT scan_status FROM usage_source_sync WHERE app_type = 'codex'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(codex_status, "complete");
        Ok(())
    }

    #[test]
    fn test_refresh_updates_unreported_output_to_explicit_zero() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        let initial = r#"{"type":"assistant","uuid":"u1","message":{"id":"msg_zero","model":"claude-opus-4-8","usage":{"input_tokens":100,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},"stop_reason":null},"timestamp":"2026-06-07T13:00:02.000Z","sessionId":"sess-zero"}"#;
        let final_zero = r#"{"type":"assistant","uuid":"u2","parentUuid":"u1","message":{"id":"msg_zero","model":"claude-opus-4-8","usage":{"input_tokens":100,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},"stop_reason":"end_turn"},"timestamp":"2026-06-07T13:00:02.000Z","sessionId":"sess-zero"}"#;

        append_lines(&file, &[initial.to_string()]);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
        let before: (i64, bool) = lock_conn!(db.conn).query_row(
            "SELECT output_tokens, output_reported FROM proxy_request_logs WHERE request_id = 'session:msg_zero'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(before, (0, false));

        append_lines(&file, &[final_zero.to_string()]);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);
        let after: (i64, bool) = lock_conn!(db.conn).query_row(
            "SELECT output_tokens, output_reported FROM proxy_request_logs WHERE request_id = 'session:msg_zero'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(after, (0, true));

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn test_partial_claude_chunks_merge_fields_in_batch_and_across_scans() -> Result<(), AppError> {
        let db = Database::memory()?;
        let (tmp, file) = temp_session_file();
        // Same-batch partial chunks: chunk 1 has input=100, output=1; chunk 2 omits input, adds cache_read=40.
        let batch_a = r#"{"type":"assistant","uuid":"b1","message":{"id":"msg_batch","model":"claude-opus-4-8","usage":{"input_tokens":100,"output_tokens":1},"stop_reason":null},"timestamp":"2026-06-07T14:00:01.000Z","sessionId":"sess-merge"}"#;
        let batch_b = r#"{"type":"assistant","uuid":"b2","parentUuid":"b1","message":{"id":"msg_batch","model":"claude-opus-4-8","usage":{"output_tokens":1,"cache_read_input_tokens":40},"stop_reason":null},"timestamp":"2026-06-07T14:00:02.000Z","sessionId":"sess-merge"}"#;
        append_lines(&file, &[batch_a.to_string(), batch_b.to_string()]);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

        let after_batch: (i64, i64, i64, bool, bool) = lock_conn!(db.conn).query_row(
            "SELECT input_tokens, output_tokens, cache_read_tokens, input_reported, cache_read_reported
             FROM proxy_request_logs WHERE request_id = 'session:msg_batch'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        assert_eq!(after_batch, (100, 1, 40, true, true));

        // Cross-scan partial chunk omits input & cache_read while adding cache_creation=20 and higher output=15.
        let scan_c = r#"{"type":"assistant","uuid":"b3","parentUuid":"b2","message":{"id":"msg_batch","model":"claude-opus-4-8","usage":{"output_tokens":15,"cache_creation_input_tokens":20},"stop_reason":"end_turn"},"timestamp":"2026-06-07T14:00:03.000Z","sessionId":"sess-merge"}"#;
        append_lines(&file, &[scan_c.to_string()]);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

        let after_scan: (i64, i64, i64, i64, bool, bool, bool, bool) =
            lock_conn!(db.conn).query_row(
                "SELECT input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_reported, output_reported, cache_read_reported, cache_creation_reported
                 FROM proxy_request_logs WHERE request_id = 'session:msg_batch'",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )?;
        assert_eq!(after_scan, (100, 15, 40, 20, true, true, true, true));

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn claude_incremental_refresh_preserves_known_model_and_upgrades_unknown_model(
    ) -> Result<(), AppError> {
        // 复现 5G-3：后续增量块缺失 model 时保留已存有效模型与成本；反之首块 unknown 时补全真模型
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT OR REPLACE INTO model_pricing (
                    model_id, display_name, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
                 ) VALUES ('claude-fixture-5g3', 'Fixture 5G3', '3.0', '15.0', '0.3', '3.75')",
                [],
            )?;
        }
        let (tmp, file) = temp_session_file();

        // 1) 首块带真实模型，后续增量块缺失 model
        let first = r#"{"type":"assistant","uuid":"u1","message":{"id":"msg_keep_model","model":"claude-fixture-5g3","usage":{"input_tokens":1000,"output_tokens":10},"stop_reason":null},"timestamp":"2026-06-07T15:00:01.000Z","sessionId":"sess-5g3"}"#;
        append_lines(&file, &[first.to_string()]);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

        let follow_without_model = r#"{"type":"assistant","uuid":"u2","parentUuid":"u1","message":{"id":"msg_keep_model","usage":{"input_tokens":1000,"output_tokens":200},"stop_reason":"end_turn"},"timestamp":"2026-06-07T15:00:02.000Z","sessionId":"sess-5g3"}"#;
        append_lines(&file, &[follow_without_model.to_string()]);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

        let (model, output, total_cost, complete): (String, i64, f64, bool) = lock_conn!(db.conn)
            .query_row(
            "SELECT model, output_tokens, CAST(total_cost_usd AS REAL), cost_complete
                 FROM proxy_request_logs WHERE request_id = 'session:msg_keep_model'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        assert_eq!(model, "claude-fixture-5g3");
        assert_eq!(output, 200);
        assert!((total_cost - 0.006).abs() < 1e-9, "total_cost={total_cost}");
        assert!(complete);

        // 2) 首块缺少 model ("unknown")，后续块补全真模型时必须升级 model 列并计价
        let unknown_first = r#"{"type":"assistant","uuid":"u3","message":{"id":"msg_upgrade_model","usage":{"input_tokens":1000,"output_tokens":100},"stop_reason":null},"timestamp":"2026-06-07T15:01:01.000Z","sessionId":"sess-5g3"}"#;
        append_lines(&file, &[unknown_first.to_string()]);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

        let known_follow = r#"{"type":"assistant","uuid":"u4","parentUuid":"u3","message":{"id":"msg_upgrade_model","model":"claude-fixture-5g3","usage":{"input_tokens":1000,"output_tokens":100},"stop_reason":"end_turn"},"timestamp":"2026-06-07T15:01:02.000Z","sessionId":"sess-5g3"}"#;
        append_lines(&file, &[known_follow.to_string()]);
        assert_eq!(sync_with_cursor(&db, &file)?.imported, 1);

        let (upgraded_model, upgraded_cost, upgraded_complete): (String, f64, bool) =
            lock_conn!(db.conn).query_row(
                "SELECT model, CAST(total_cost_usd AS REAL), cost_complete
                 FROM proxy_request_logs WHERE request_id = 'session:msg_upgrade_model'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
        assert_eq!(upgraded_model, "claude-fixture-5g3");
        assert!(
            (upgraded_cost - 0.0045).abs() < 1e-9,
            "upgraded_cost={upgraded_cost}"
        );
        assert!(upgraded_complete);

        fs::remove_dir_all(&tmp).ok();
        Ok(())
    }

    #[test]
    fn list_linked_dedup_aliases_uses_secondary_semantic_index_seek() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);

        let grok_sql = format!(
            "EXPLAIN QUERY PLAN
             SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = 'grok_session'
               AND d.semantic_id = 'grok_session:s1:p1:M'
               AND d.has_entry_id = 1
               AND {DEDUP_FORWARDING_ALIAS_SQL}"
        );
        let grok_plan: Vec<String> = {
            let mut stmt = conn.prepare(&grok_sql)?;
            let mapped = stmt
                .query_map([], |r| r.get::<_, String>(3))?
                .collect::<Result<Vec<_>, _>>()?;
            mapped
        };
        assert!(
            grok_plan.iter().any(|detail| {
                detail.contains("idx_session_usage_dedup_semantic")
                    && detail.contains("data_source=?")
                    && detail.contains("semantic_id=?")
            }),
            "Pass-15 P2 #7: Grok 反向别名查找必须命中 (data_source, semantic_id) 索引定位，实际计划: {grok_plan:?}"
        );

        let gemini_sql = format!(
            "EXPLAIN QUERY PLAN
             SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = 'gemini_session'
               AND d.semantic_id IN ('gemini_session:s1:m1', 'gemini_session_forwarded:gemini_session:s1:m1')
               AND d.has_entry_id = 1
               AND {DEDUP_FORWARDING_ALIAS_SQL}"
        );
        let gemini_plan: Vec<String> = {
            let mut stmt = conn.prepare(&gemini_sql)?;
            let mapped = stmt
                .query_map([], |r| r.get::<_, String>(3))?
                .collect::<Result<Vec<_>, _>>()?;
            mapped
        };
        assert!(
            gemini_plan.iter().any(|detail| {
                detail.contains("idx_session_usage_dedup_semantic")
                    && detail.contains("data_source=?")
                    && detail.contains("semantic_id=?")
            }),
            "Pass-15 P2 #7: Gemini 反向别名查找必须命中 (data_source, semantic_id) 索引定位，实际计划: {gemini_plan:?}"
        );

        // Pass-16 P2 #9：直接验证各分组查找与存活/账本前缀范围 SQL 在 SQLite 查询优化器下均走主键或二级 B-tree 范围定位，
        // 绝不回退到 `SCAN session_usage_dedup`、`SCAN proxy_request_logs` 或 `idx_request_logs_model` 全模型分区扫描！
        let explain_all = |sql: &str| -> Result<Vec<String>, AppError> {
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
            let param_count = stmt.parameter_count();
            let dummy_params: Vec<String> = (0..param_count).map(|i| format!("p{i}")).collect();
            let plans = stmt
                .query_map(rusqlite::params_from_iter(dummy_params.iter()), |r| {
                    r.get::<_, String>(3)
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(plans)
        };

        let bound_plans = explain_all(
            "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?2
               AND d.semantic_id < ?3
               AND d.has_entry_id = 0",
        )?;
        assert!(
            bound_plans.iter().any(|p| {
                p.contains("idx_session_usage_dedup_semantic")
                    && p.contains("data_source=?")
                    && p.contains("semantic_id>?")
                    && p.contains("semantic_id<?")
            }),
            "Pass-16 P2 #9: prune_bound/legacy_alias 范围查询必须走 idx_session_usage_dedup_semantic 范围扫描: {bound_plans:?}"
        );

        let arch_fb_plans = explain_all(
            "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id = ?2
               AND d.has_entry_id = 0
             UNION ALL
             SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?3
               AND d.semantic_id < ?4
               AND d.has_entry_id = 0
             UNION ALL
             SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.semantic_id >= ?5
               AND d.semantic_id < ?6
               AND d.has_entry_id = 0",
        )?;
        let arch_fb_search_lines: Vec<&String> = arch_fb_plans
            .iter()
            .filter(|p| p.contains("SEARCH d"))
            .collect();
        assert_eq!(arch_fb_search_lines.len(), 3, "{arch_fb_plans:?}");
        assert!(
            arch_fb_search_lines.iter().all(|p| {
                p.contains("idx_session_usage_dedup_semantic")
                    && p.contains("data_source=?")
                    && p.contains("semantic_id")
            }),
            "Pass-16 P2 #9: 归档回退组查询每个分支均必须命中 (data_source, semantic_id) 二级索引而非单列 data_source 分区扫描: {arch_fb_plans:?}"
        );

        let linked_pk_plans = explain_all(&format!(
            "SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.has_entry_id = 1
               AND {DEDUP_FORWARDING_ALIAS_SQL}
               AND d.request_id IN (?2, ?3)
             UNION ALL
             SELECT d.request_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.has_entry_id = 1
               AND {DEDUP_FORWARDING_ALIAS_SQL}
               AND d.request_id >= ?4
               AND d.request_id < ?5"
        ))?;
        let linked_pk_search_lines: Vec<&String> = linked_pk_plans
            .iter()
            .filter(|p| p.contains("SEARCH d"))
            .collect();
        assert_eq!(linked_pk_search_lines.len(), 2, "{linked_pk_plans:?}");
        assert!(
            linked_pk_search_lines.iter().all(|p| {
                p.contains("sqlite_autoindex_session_usage_dedup_1")
                    && p.contains("data_source=?")
                    && p.contains("request_id")
            }),
            "Pass-16 P2 #9: 碰撞组关联所有者查询每个分支均必须走 (data_source, request_id) 主键双列定位而非单列 data_source 分区扫描: {linked_pk_plans:?}"
        );

        let grok_live_group_plans = explain_all(
            "SELECT request_id, input_tokens, output_tokens, cache_read_tokens
             FROM proxy_request_logs
             WHERE data_source = 'grok_session'
               AND +model = ?1
               AND (request_id = ?2 OR (request_id >= ?3 AND request_id < ?4))",
        )?;
        assert!(
            grok_live_group_plans.iter().all(|p| {
                !p.contains("idx_request_logs_model")
                    && !p.starts_with("SCAN proxy_request_logs")
            }) && grok_live_group_plans
                .iter()
                .any(|p| p.contains("sqlite_autoindex_proxy_request_logs_1")),
            "Pass-16 P2 #9: Grok 存活碰撞组查询必须命中 proxy_request_logs(request_id) 主键定位而非模型分区扫描: {grok_live_group_plans:?}"
        );

        let grok_slot_live_plans = explain_all(
            "SELECT l.request_id, l.model FROM proxy_request_logs l
             WHERE l.data_source = 'grok_session'
               AND ((l.request_id >= ?1 AND l.request_id < ?2)
                    OR (l.request_id >= ?3 AND l.request_id < ?4)
                    OR (l.created_at = ?5 AND l.request_id >= ?6 AND l.request_id < ?7))",
        )?;
        assert!(
            grok_slot_live_plans
                .iter()
                .all(|p| !p.starts_with("SCAN l") && !p.starts_with("SCAN proxy_request_logs"))
                && grok_slot_live_plans
                    .iter()
                    .any(|p| p.contains("sqlite_autoindex_proxy_request_logs_1")),
            "Pass-16 P2 #9: Grok 存活槽位统计必须走 proxy_request_logs(request_id) 主键范围扫描: {grok_slot_live_plans:?}"
        );

        Ok(())
    }
}
