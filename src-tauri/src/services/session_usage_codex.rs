//! Codex 会话日志使用追踪
//!
//! 从 ~/.codex/sessions/ 下的 JSONL 会话文件中提取精确 token 使用数据，
//! 替代原有的 state_5.sqlite 估算方案。
//!
//! ## 数据流
//! ```text
//! ~/.codex/sessions/YYYY/MM/DD/*.jsonl → 增量解析 → delta 计算 → 费用计算 → proxy_request_logs 表
//! ```
//!
//! ## 解析的事件类型
//! - `session_meta` → 提取唯一 thread_id（子代理的 session_id 指向父线程）
//! - `turn_context` → 提取当前 model
//! - `event_msg` (type=token_count) → 提取累计 token 用量，计算 delta

use crate::codex_config::get_codex_config_dir;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::calculator::{CostCalculator, ModelPricing};
use crate::proxy::usage::parser::TokenUsage;
use crate::services::session_usage::{
    estimated_latency_ms, metadata_modified_nanos, parse_timestamp_millis, update_sync_state,
    update_sync_state_on_conn, SessionSyncResult,
};
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_LEGACY;
use crate::services::usage_stats::{
    find_model_pricing, has_suspected_codex_session_duplicate, is_cost_complete,
    should_skip_session_insert, CostEvidence, DedupKey,
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader};
#[cfg(target_os = "macos")]
use std::os::unix::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::SystemTime;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FileIdInfo, GetFileInformationByHandleEx, FILE_ID_INFO,
};

const CODEX_THREAD_REQUEST_ID_PREFIX: &str = "codex_session:thread-v1";

/// 累计 token 用量（跟踪 total_token_usage 字段）
#[derive(Debug, Clone, Default)]
struct CumulativeTokens {
    input_reported: bool,
    output_reported: bool,
    cache_read_reported: bool,
    input: u64,
    cached_input: u64,
    output: u64,
}

/// 单次 API 调用的 token 增量
#[derive(Debug)]
struct DeltaTokens {
    input_reported: bool,
    output_reported: bool,
    cache_read_reported: bool,
    input: u32,
    cached_input: u32,
    output: u32,
}

impl DeltaTokens {
    fn is_zero(&self) -> bool {
        self.input == 0 && self.cached_input == 0 && self.output == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TokenCountersSignature {
    input: Option<u64>,
    cached_input: Option<u64>,
    output: Option<u64>,
    reasoning_output: Option<u64>,
    total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TokenUsageSignature {
    total: Option<TokenCountersSignature>,
    last: Option<TokenCountersSignature>,
}

#[derive(Debug)]
struct TimestampedTokenSignature {
    timestamp: DateTime<Utc>,
    signature: TokenUsageSignature,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParentFileStamp {
    modified_nanos: i64,
    size: u64,
    #[cfg(target_os = "macos")]
    device: u64,
    #[cfg(target_os = "macos")]
    inode: u64,
    #[cfg(windows)]
    volume_serial: u64,
    #[cfg(windows)]
    file_id: [u8; 16],
}

impl ParentFileStamp {
    fn from_file(file: &fs::File) -> Option<Self> {
        let metadata = file.metadata().ok()?;
        #[cfg(windows)]
        let (volume_serial, file_id) = windows_file_identity(file)?;
        Some(Self {
            modified_nanos: metadata_modified_nanos(&metadata),
            size: metadata.len(),
            #[cfg(target_os = "macos")]
            device: metadata.dev(),
            #[cfg(target_os = "macos")]
            inode: metadata.ino(),
            #[cfg(windows)]
            volume_serial,
            #[cfg(windows)]
            file_id,
        })
    }
}

#[cfg(windows)]
fn windows_file_identity(file: &fs::File) -> Option<(u64, [u8; 16])> {
    let mut information = FILE_ID_INFO::default();
    // SAFETY: `file` owns a live handle for this call, and `information` is a
    // valid writable FILE_ID_INFO buffer of the size passed to Windows.
    let succeeded = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            std::ptr::addr_of_mut!(information).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    } != 0;
    succeeded.then_some((
        information.VolumeSerialNumber,
        information.FileId.Identifier,
    ))
}

#[derive(Debug)]
struct ParentTokenTimeline {
    events: Vec<TimestampedTokenSignature>,
    max_timestamp: Option<DateTime<Utc>>,
    has_token_without_timestamp: bool,
}

impl ParentTokenTimeline {
    fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>().saturating_add(
            self.events
                .capacity()
                .saturating_mul(std::mem::size_of::<TimestampedTokenSignature>()),
        )
    }

    fn signatures_before(
        &self,
        cutoff: DateTime<Utc>,
    ) -> Result<Vec<TokenUsageSignature>, ParentLookupError> {
        if self.has_token_without_timestamp {
            return Err(ParentLookupError::MalformedTimeline);
        }
        if self
            .max_timestamp
            .is_none_or(|timestamp| timestamp < cutoff)
        {
            return Err(ParentLookupError::TimelineNotCaughtUp);
        }
        Ok(self
            .events
            .iter()
            .filter(|event| event.timestamp <= cutoff)
            .map(|event| event.signature.clone())
            .collect())
    }
}

#[derive(Debug)]
struct CachedParentTimeline {
    stamp: ParentFileStamp,
    timeline: Arc<ParentTokenTimeline>,
    last_used: u64,
}

#[derive(Debug)]
struct CachedReplayPrefix {
    modified: i64,
    size: u64,
    prefix: usize,
    last_used: u64,
}

#[derive(Debug)]
struct ParsedTokenEvent {
    line_offset: i64,
    signature: TokenUsageSignature,
    delta: DeltaTokens,
    event_index: Option<u32>,
    model: String,
    timestamp: Option<String>,
    /// 按事件时间戳估出来的请求耗时（含首字等待）；估不出来为 None。
    latency_ms: Option<i64>,
}

/// 只看每行开头这么多字节来判断行的种类：时间戳、类型、角色都在行头，
/// 后面的正文（工具输出可能上百 KB）不用解析。
const LINE_HEAD_BYTES: usize = 512;

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// 从行头里取 `"key":"value"` 的值。只用于时间戳、类型名、角色这类不含转义的短值。
fn head_str<'a>(head: &'a [u8], key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\":\"");
    let start = find_bytes(head, needle.as_bytes())? + needle.len();
    let len = head[start..].iter().position(|b| *b == b'"')?;
    std::str::from_utf8(&head[start..start + len]).ok()
}

#[derive(Debug, PartialEq, Eq)]
enum TimingLine {
    /// 下一次请求只会在它之后发出：用户消息、`turn_context`
    Boundary,
    /// 工具结果，同样是下一次请求的起点
    ToolOutput,
    /// 模型输出的一项（思考、回复、工具调用），写在这一项生成完的时刻
    ModelOutput,
    /// `token_usage_record`：响应结束时写的用量记录（新版 Codex 才有）
    UsageRecord,
    /// 一轮开始（`task_started`）或被中断（`turn_aborted`）：没等到 `token_count`
    /// 的那次请求到此作废
    TurnReset,
}

fn classify_timing_line(line: &str) -> Option<(i64, TimingLine)> {
    let bytes = line.as_bytes();
    let head = &bytes[..bytes.len().min(LINE_HEAD_BYTES)];
    let (envelope, payload) = match find_bytes(head, b"\"payload\":{") {
        Some(at) => head.split_at(at),
        None => (head, &[][..]),
    };
    let kind = match head_str(envelope, "type")? {
        "turn_context" => TimingLine::Boundary,
        "token_usage_record" => TimingLine::UsageRecord,
        "response_item" => match head_str(payload, "type")? {
            "message" => match head_str(payload, "role")? {
                "assistant" => TimingLine::ModelOutput,
                _ => TimingLine::Boundary,
            },
            "reasoning" => TimingLine::ModelOutput,
            item if item.ends_with("_output") => TimingLine::ToolOutput,
            item if item.ends_with("_call") => TimingLine::ModelOutput,
            _ => return None,
        },
        "event_msg" => match head_str(payload, "type")? {
            "task_started" | "turn_aborted" => TimingLine::TurnReset,
            _ => return None,
        },
        _ => return None,
    };
    let timestamp_ms = head_str(envelope, "timestamp").and_then(parse_timestamp_millis)?;
    Some((timestamp_ms, kind))
}

/// 按事件顺序估每次请求的耗时。Codex 日志没有请求级计时，而且各版本的
/// 事件顺序不一样：
///
/// - 结束时刻：新版在响应结束时写 `token_usage_record`，直接用它。旧版只有
///   `token_count`，有的版本在响应结束时写，有的要等工具跑完才写；后一种
///   表现为「最后一个输出项之后先出现工具结果，`token_count` 紧跟着工具结果
///   写出」，这时改用最后一个输出项的时刻（略早于真正结束，速度会略偏高）。
/// - 开始时刻：看到这次请求第一个输出项时，在它之前最近的一个起点行
///   （上一次的 `token_count`、工具结果、用户消息、`turn_context`）。不直接取
///   结束前最近的起点行，是因为工具结果可能在响应还没结束时就写进来了。
///
/// 2025 年的旧布局把上一次响应的输出项补写在它的 `token_count` 之后（时间戳
/// 和那个 `token_count` 一样）。这些输出项不属于下一次请求，直接忽略；否则
/// 下一次请求的起点会被钉在上一次响应结束的时刻，用户隔很久才发下一条消息时
/// 算出来的耗时就长得离谱。
///
/// 请求被中断或出错时等不到 `token_count`，它留下的起点要在下一轮开始时清掉，
/// 否则会被下一次请求沿用。只在 `task_started` / `turn_aborted` 上清，不在用户
/// 消息上清：Codex 会在响应中途插入 developer 消息，在那里清会把起点挪晚。
#[derive(Debug, Default)]
struct RequestTimer {
    last_boundary_ms: Option<i64>,
    last_token_count_ms: Option<i64>,
    request_start_ms: Option<i64>,
    last_model_output_ms: Option<i64>,
    /// 最后一个输出项之后出现的工具结果里最晚的一个；之后再有输出项就清空。
    tool_output_after_model_output_ms: Option<i64>,
    usage_record: Option<(i64, CumulativeTokens)>,
}

/// 两行的时间戳相差不超过这个毫秒数，就算是同一批写出的（实测相差 0–1 毫秒，
/// 而一次真实的请求不可能这么快）。
const SAME_FLUSH_SLACK_MS: i64 = 100;

impl RequestTimer {
    fn observe_line(&mut self, line: &str) {
        let Some((timestamp_ms, kind)) = classify_timing_line(line) else {
            return;
        };
        match kind {
            TimingLine::Boundary => {
                self.last_boundary_ms = self.last_boundary_ms.max(Some(timestamp_ms));
            }
            TimingLine::ToolOutput => {
                self.last_boundary_ms = self.last_boundary_ms.max(Some(timestamp_ms));
                if self.last_model_output_ms.is_some() {
                    self.tool_output_after_model_output_ms = Some(timestamp_ms);
                }
            }
            TimingLine::ModelOutput => {
                let trails_token_count = self.request_start_ms.is_none()
                    && self
                        .last_token_count_ms
                        .is_some_and(|at| timestamp_ms - at <= SAME_FLUSH_SLACK_MS);
                if trails_token_count {
                    return;
                }
                if self.request_start_ms.is_none() {
                    self.request_start_ms = self.last_boundary_ms;
                }
                self.last_model_output_ms = Some(timestamp_ms);
                self.tool_output_after_model_output_ms = None;
            }
            TimingLine::UsageRecord => {
                // 行头只够判断种类，用量要解析整行；这类行很短
                let usage = serde_json::from_str::<serde_json::Value>(line)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("payload")
                            .and_then(|payload| payload.get("usage"))
                            .and_then(parse_cumulative_tokens)
                    });
                self.usage_record = usage.map(|usage| (timestamp_ms, usage));
            }
            TimingLine::TurnReset => {
                *self = RequestTimer {
                    last_boundary_ms: self.last_boundary_ms.max(Some(timestamp_ms)),
                    last_token_count_ms: self.last_token_count_ms,
                    ..RequestTimer::default()
                };
            }
        }
    }

    /// 遇到一次有用量的 `token_count`：结算这次请求的耗时，并把它记成下一次
    /// 请求的起点。`last` 是这次请求自己的用量，用来确认 `token_usage_record`
    /// 说的是同一次请求。
    fn finish_request(
        &mut self,
        token_count_ms: Option<i64>,
        last: Option<&CumulativeTokens>,
    ) -> Option<i64> {
        let start_ms = self.request_start_ms.or(self.last_boundary_ms);
        let record_end_ms = self
            .usage_record
            .take()
            .filter(|(_, usage)| {
                last.is_none_or(|last| {
                    usage.input == last.input
                        && usage.cached_input == last.cached_input
                        && usage.output == last.output
                })
            })
            .map(|(timestamp_ms, _)| timestamp_ms);
        let token_count_waited_for_tools =
            match (self.tool_output_after_model_output_ms, token_count_ms) {
                (Some(tool_output_ms), Some(token_count_ms)) => {
                    token_count_ms - tool_output_ms <= SAME_FLUSH_SLACK_MS
                }
                (Some(_), None) => true,
                (None, _) => false,
            };
        let end_ms = record_end_ms.or(if token_count_waited_for_tools {
            self.last_model_output_ms
        } else {
            token_count_ms
        });

        *self = RequestTimer {
            last_boundary_ms: self.last_boundary_ms.max(token_count_ms),
            last_token_count_ms: token_count_ms,
            ..RequestTimer::default()
        };
        estimated_latency_ms(start_ms?, end_ms?)
    }
}

#[derive(Debug)]
enum ParentResolution {
    None,
    Parent(String),
    MalformedTimeline,
    InvariantViolation,
}

#[derive(Debug)]
struct ParsedCodexFile {
    root_thread_id: Option<String>,
    /// root `session_meta` 的线程 ID（稳定逻辑线程）：单段文件名与文件名
    /// UUID 一致，revert/resume 的双段文件名对应前置 UUID。
    meta_thread_id: Option<String>,
    root_meta_seen: bool,
    root_timestamp: Option<DateTime<Utc>>,
    parent: ParentResolution,
    token_events: Vec<ParsedTokenEvent>,
    line_offset: i64,
    /// Bytes actually read, including an incomplete final record. Persisted in
    /// `last_byte_offset` only to detect file changes, never used as a seek
    /// position: parsing restarts at the beginning and `line_offset` tracks
    /// consumed records so an incomplete tail can be retried after an append.
    observed_bytes: i64,
    has_billable_tokens: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
enum PendingReason {
    MissingParent,
    ParentTimelineNotCaughtUp,
    StableForkGap,
    MalformedTimeline,
    InvariantViolation,
    IoFailure,
    DatabaseFailure,
}

impl PendingReason {
    fn as_label(self) -> &'static str {
        match self {
            Self::MissingParent => "missing_parent",
            Self::ParentTimelineNotCaughtUp => "catching_up",
            Self::StableForkGap => "stable_gap",
            Self::MalformedTimeline => "malformed_timeline",
            Self::InvariantViolation => "invariant_violation",
            Self::IoFailure => "io_failure",
            Self::DatabaseFailure => "database_failure",
        }
    }

    fn is_expected_deferred(self) -> bool {
        matches!(
            self,
            Self::MissingParent | Self::ParentTimelineNotCaughtUp | Self::StableForkGap
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParentLookupError {
    MissingParent,
    TimelineNotCaughtUp,
    MalformedTimeline,
    InvariantViolation,
    IoFailure,
}

impl ParentLookupError {
    fn pending_reason(self) -> PendingReason {
        match self {
            Self::MissingParent => PendingReason::MissingParent,
            Self::TimelineNotCaughtUp => PendingReason::ParentTimelineNotCaughtUp,
            Self::MalformedTimeline => PendingReason::MalformedTimeline,
            Self::InvariantViolation => PendingReason::InvariantViolation,
            Self::IoFailure => PendingReason::IoFailure,
        }
    }
}

impl std::fmt::Display for ParentLookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.pending_reason().as_label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileWatermark {
    modified_nanos: i64,
    size: u64,
}

impl FileWatermark {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self {
            modified_nanos: metadata_modified_nanos(metadata),
            size: metadata.len(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PerFileDiagnostic {
    Silent,
    Warn,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ExpectedDeferredCounts {
    missing_parent: u32,
    catching_up: u32,
    stable_gap: u32,
}

impl ExpectedDeferredCounts {
    fn observe(&mut self, reason: PendingReason) {
        match reason {
            PendingReason::MissingParent => {
                self.missing_parent = self.missing_parent.saturating_add(1);
            }
            PendingReason::ParentTimelineNotCaughtUp => {
                self.catching_up = self.catching_up.saturating_add(1);
            }
            PendingReason::StableForkGap => {
                self.stable_gap = self.stable_gap.saturating_add(1);
            }
            _ => {}
        }
    }

    fn total(self) -> u32 {
        self.missing_parent
            .saturating_add(self.catching_up)
            .saturating_add(self.stable_gap)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingEntry {
    child: FileWatermark,
    parent: Option<FileWatermark>,
    reason: PendingReason,
    parent_id: Option<String>,
    consecutive_unchanged: u32,
    last_used: u64,
}

const MAX_CACHED_PARENT_TIMELINES: usize = 256;
/// 单份缓存父时间线最多保留的 token 事件数；超出后改为按 cutoff 流式过滤而不进入全局缓存。
const MAX_PARENT_TIMELINE_EVENTS: usize = 8_192;
/// 全部已缓存父时间线的总内存字节预算（8 MiB），防止少数超大父文件突破内存上限。
const MAX_CACHED_PARENT_TIMELINE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CACHED_REPLAY_PREFIXES: usize = 1024;
const MAX_PENDING_ENTRIES: usize = 1024;
const MAX_EMITTED_FINGERPRINTS: usize = 2048;

#[derive(Debug, Default)]
struct CodexReplayCaches {
    parent_timelines: HashMap<PathBuf, CachedParentTimeline>,
    cached_parent_timeline_bytes: usize,
    replay_prefixes: HashMap<PathBuf, CachedReplayPrefix>,
    pending: HashMap<PathBuf, PendingEntry>,
    emitted_fingerprints: HashSet<String>,
    emitted_fingerprint_order: VecDeque<String>,
    access_seq: u64,
    #[cfg(test)]
    recorded_logs: Vec<RecordedSyncLog>,
    #[cfg(test)]
    parent_signature_lookups: u32,
}

impl CodexReplayCaches {
    fn next_seq(&mut self) -> u64 {
        self.access_seq = self.access_seq.wrapping_add(1);
        self.access_seq
    }

    fn insert_parent_timeline(
        &mut self,
        path: PathBuf,
        stamp: ParentFileStamp,
        timeline: Arc<ParentTokenTimeline>,
    ) {
        let entry_bytes = timeline.estimated_bytes();
        if timeline.events.len() > MAX_PARENT_TIMELINE_EVENTS
            || entry_bytes > MAX_CACHED_PARENT_TIMELINE_BYTES
        {
            return;
        }
        if let Some(prev) = self.parent_timelines.remove(&path) {
            self.cached_parent_timeline_bytes = self
                .cached_parent_timeline_bytes
                .saturating_sub(prev.timeline.estimated_bytes());
        }
        while !self.parent_timelines.is_empty()
            && (self.parent_timelines.len() >= MAX_CACHED_PARENT_TIMELINES
                || self
                    .cached_parent_timeline_bytes
                    .saturating_add(entry_bytes)
                    > MAX_CACHED_PARENT_TIMELINE_BYTES)
        {
            if let Some(oldest_key) = self
                .parent_timelines
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
            {
                if let Some(removed) = self.parent_timelines.remove(&oldest_key) {
                    self.cached_parent_timeline_bytes = self
                        .cached_parent_timeline_bytes
                        .saturating_sub(removed.timeline.estimated_bytes());
                }
            } else {
                break;
            }
        }
        let last_used = self.next_seq();
        self.cached_parent_timeline_bytes = self
            .cached_parent_timeline_bytes
            .saturating_add(entry_bytes);
        self.parent_timelines.insert(
            path,
            CachedParentTimeline {
                stamp,
                timeline,
                last_used,
            },
        );
    }

    fn insert_replay_prefix(&mut self, path: PathBuf, modified: i64, size: u64, prefix: usize) {
        if !self.replay_prefixes.contains_key(&path)
            && self.replay_prefixes.len() >= MAX_CACHED_REPLAY_PREFIXES
        {
            if let Some(oldest_key) = self
                .replay_prefixes
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
            {
                self.replay_prefixes.remove(&oldest_key);
            }
        }
        let last_used = self.next_seq();
        self.replay_prefixes.insert(
            path,
            CachedReplayPrefix {
                modified,
                size,
                prefix,
                last_used,
            },
        );
    }

    fn insert_pending(&mut self, path: PathBuf, mut entry: PendingEntry) {
        if !self.pending.contains_key(&path) && self.pending.len() >= MAX_PENDING_ENTRIES {
            if let Some(oldest_key) = self
                .pending
                .iter()
                .min_by_key(|(_, item)| item.last_used)
                .map(|(k, _)| k.clone())
            {
                self.pending.remove(&oldest_key);
            }
        }
        entry.last_used = self.next_seq();
        self.pending.insert(path, entry);
    }

    fn record_emitted_fingerprint(&mut self, fingerprint: String) {
        if self.emitted_fingerprints.contains(&fingerprint) {
            return;
        }
        while self.emitted_fingerprints.len() >= MAX_EMITTED_FINGERPRINTS {
            if let Some(oldest) = self.emitted_fingerprint_order.pop_front() {
                self.emitted_fingerprints.remove(&oldest);
            } else {
                self.emitted_fingerprints.clear();
                break;
            }
        }
        self.emitted_fingerprints.insert(fingerprint.clone());
        self.emitted_fingerprint_order.push_back(fingerprint);
    }
}

static CODEX_REPLAY_CACHES: OnceLock<Mutex<CodexReplayCaches>> = OnceLock::new();

fn replay_caches() -> &'static Mutex<CodexReplayCaches> {
    CODEX_REPLAY_CACHES.get_or_init(|| Mutex::new(CodexReplayCaches::default()))
}

pub(crate) fn clear_codex_replay_caches() {
    // 清空即丢弃持锁 panic 时可能写了一半的内容，所以顺带解除中毒。
    let mut caches = replay_caches()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *caches = CodexReplayCaches::default();
    replay_caches().clear_poison();
}

fn decide_per_file_diagnostic(
    reason: PendingReason,
    fingerprint_already_emitted: bool,
) -> PerFileDiagnostic {
    if reason.is_expected_deferred() || fingerprint_already_emitted {
        PerFileDiagnostic::Silent
    } else if matches!(reason, PendingReason::DatabaseFailure) {
        PerFileDiagnostic::Error
    } else {
        PerFileDiagnostic::Warn
    }
}

fn expected_deferred_debug_line(counts: ExpectedDeferredCounts) -> Option<String> {
    if counts.total() == 0 {
        return None;
    }
    Some(format!(
        "[CODEX-SYNC] deferred missing_parent={} catching_up={} stable_gap={} total={}",
        counts.missing_parent,
        counts.catching_up,
        counts.stable_gap,
        counts.total()
    ))
}

fn should_emit_sync_info(imported: u32) -> bool {
    imported > 0
}

fn diagnostic_fingerprint(
    identity: &Path,
    reason: PendingReason,
    child: FileWatermark,
    parent: Option<FileWatermark>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(identity.to_string_lossy().as_bytes());
    hasher.update([reason as u8]);
    hasher.update(child.modified_nanos.to_le_bytes());
    hasher.update(child.size.to_le_bytes());
    if let Some(parent) = parent {
        hasher.update([1u8]);
        hasher.update(parent.modified_nanos.to_le_bytes());
        hasher.update(parent.size.to_le_bytes());
    } else {
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    )
}

fn parent_files_watermark(parent_id: &str, rollout_index: &RolloutIndex) -> Option<FileWatermark> {
    let candidates = rollout_index.get(parent_id)?;
    let mut modified_nanos = i64::MIN;
    let mut size = 0u64;
    let mut saw_any = false;
    for path in candidates {
        let metadata = fs::metadata(path).ok()?;
        saw_any = true;
        modified_nanos = modified_nanos.max(metadata_modified_nanos(&metadata));
        size = size.saturating_add(metadata.len());
    }
    saw_any.then_some(FileWatermark {
        modified_nanos,
        size,
    })
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum RecordedSyncLog {
    PerFileWarn {
        reason: PendingReason,
        fingerprint: String,
    },
    PerFileError {
        reason: PendingReason,
        fingerprint: String,
    },
    AggregateDebug {
        missing_parent: u32,
        catching_up: u32,
        stable_gap: u32,
        total: u32,
    },
    SyncInfo {
        imported: u32,
    },
}

#[cfg(test)]
fn push_recorded_log(entry: RecordedSyncLog) {
    if let Ok(mut caches) = replay_caches().lock() {
        caches.recorded_logs.push(entry);
    }
}

#[cfg(test)]
fn recorded_sync_logs() -> Vec<RecordedSyncLog> {
    replay_caches()
        .lock()
        .map(|caches| caches.recorded_logs.clone())
        .unwrap_or_default()
}

#[cfg(test)]
fn take_recorded_sync_logs() -> Vec<RecordedSyncLog> {
    replay_caches()
        .lock()
        .map(|mut caches| std::mem::take(&mut caches.recorded_logs))
        .unwrap_or_default()
}

#[cfg(test)]
fn parent_signature_lookup_count() -> u32 {
    replay_caches()
        .lock()
        .map(|caches| caches.parent_signature_lookups)
        .unwrap_or(0)
}

#[cfg(test)]
fn pending_reason_for(path: &Path) -> Option<PendingReason> {
    replay_caches()
        .lock()
        .ok()
        .and_then(|caches| caches.pending.get(path).map(|entry| entry.reason))
}

fn is_rollout_filename(file_name: &str) -> bool {
    if !file_name.starts_with("rollout-") || !file_name.ends_with(".jsonl") {
        return false;
    }
    let stem = file_name.trim_end_matches(".jsonl");
    stem.get(stem.len().saturating_sub(36)..)
        .is_some_and(|candidate| uuid::Uuid::parse_str(candidate).is_ok())
}

fn is_codex_cursor_path(file_path: &str, codex_dir: &Path) -> bool {
    let path = Path::new(file_path);
    let file_name = file_path.rsplit(['/', '\\']).next().unwrap_or_default();
    if !is_rollout_filename(file_name) {
        return false;
    }

    if path.starts_with(codex_dir.join("sessions"))
        || path.starts_with(codex_dir.join("archived_sessions"))
    {
        return true;
    }

    // 兼容用户改过 CODEX_HOME 后遗留、且源文件已不存在的 cursor。只接受
    // 明确目录段 + Codex rollout UUID 文件名，避免宽 codex_dir 误删其他 importer。
    file_path
        .replace('\\', "/")
        .split('/')
        .any(|segment| matches!(segment, "sessions" | "archived_sessions"))
}

fn sqlite_table_exists(conn: &rusqlite::Connection, table: &str) -> Result<bool, AppError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
    .map_err(|error| AppError::Database(format!("查询表 {table} 失败: {error}")))
}

fn sqlite_column_exists(
    conn: &rusqlite::Connection,
    table: &str,
    column: &str,
) -> Result<bool, AppError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        rusqlite::params![table, column],
        |row| row.get(0),
    )
    .map_err(|error| AppError::Database(format!("查询列 {table}.{column} 失败: {error}")))
}

pub(crate) fn reset_codex_usage_on_conn(
    conn: &rusqlite::Connection,
    codex_dir: &Path,
) -> Result<(), AppError> {
    if sqlite_table_exists(conn, "proxy_request_logs")?
        && sqlite_column_exists(conn, "proxy_request_logs", "data_source")?
    {
        conn.execute(
            "DELETE FROM proxy_request_logs WHERE data_source = 'codex_session'",
            [],
        )
        .map_err(|error| AppError::Database(format!("清理 Codex 会话明细失败: {error}")))?;
    }
    if sqlite_table_exists(conn, "usage_daily_rollups")?
        && sqlite_column_exists(conn, "usage_daily_rollups", "provider_id")?
    {
        conn.execute(
            "DELETE FROM usage_daily_rollups WHERE provider_id = '_codex_session'",
            [],
        )
        .map_err(|error| AppError::Database(format!("清理 Codex 用量汇总失败: {error}")))?;
    }
    if sqlite_table_exists(conn, "session_log_sync")?
        && sqlite_column_exists(conn, "session_log_sync", "file_path")?
    {
        let paths = {
            let mut statement = conn
                .prepare("SELECT file_path FROM session_log_sync")
                .map_err(|error| {
                    AppError::Database(format!("读取会话同步 cursor 失败: {error}"))
                })?;
            let paths = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|error| AppError::Database(format!("查询会话同步 cursor 失败: {error}")))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| {
                    AppError::Database(format!("解析会话同步 cursor 失败: {error}"))
                })?;
            paths
        };
        for file_path in paths
            .into_iter()
            .filter(|path| is_codex_cursor_path(path, codex_dir))
        {
            conn.execute(
                "DELETE FROM session_log_sync WHERE file_path = ?1",
                [file_path],
            )
            .map_err(|error| AppError::Database(format!("清理 Codex 同步 cursor 失败: {error}")))?;
        }
    }
    Ok(())
}

impl Database {
    pub(crate) fn reset_codex_usage(&self) -> Result<(), AppError> {
        let codex_dir = get_codex_config_dir();
        let conn = lock_conn!(self.conn);
        conn.execute("SAVEPOINT reset_codex_usage", [])
            .map_err(|error| AppError::Database(format!("开启 Codex 重建事务失败: {error}")))?;
        let result = reset_codex_usage_on_conn(&conn, &codex_dir);
        match result {
            Ok(()) => {
                conn.execute("RELEASE reset_codex_usage", [])
                    .map_err(|error| {
                        AppError::Database(format!("提交 Codex 重建事务失败: {error}"))
                    })?;
                drop(conn);
                clear_codex_replay_caches();
                Ok(())
            }
            Err(error) => {
                conn.execute("ROLLBACK TO reset_codex_usage", []).ok();
                conn.execute("RELEASE reset_codex_usage", []).ok();
                Err(error)
            }
        }
    }
}

fn non_empty_string(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn thread_id_from_filename(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let candidate = stem.get(stem.len().checked_sub(36)?..)?;
    uuid::Uuid::parse_str(candidate)
        .ok()
        .map(|value| value.hyphenated().to_string())
}

/// 双段文件名（`rollout-…-<threadId>_<rolloutId>.jsonl`）里下划线前的线程
/// 本体 UUID；单段文件名返回 `None`。
///
/// `thread/revert` 为同一线程新建替换 rollout 时产生这种文件名（见
/// openai/codex#38127）：末段是新生成的 rollout ID，其后的 resume 继续
/// 向该文件追加。root meta 的 `id` 始终是原线程 ID，一致性校验需同时
/// 接受两个 UUID。
fn leading_thread_id_from_filename(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let len = stem.len();
    // 布局尾部：…<uuidA>_<uuidB>。uuidB 占 36 字符，其前是 '_'（共 37）
    if !stem.get(len.checked_sub(37)?..)?.starts_with('_') {
        return None;
    }
    let candidate = stem.get(len.checked_sub(73)?..len.checked_sub(37)?)?;
    uuid::Uuid::parse_str(candidate)
        .ok()
        .map(|value| value.hyphenated().to_string())
}

fn explicit_parent_from_meta(payload: &serde_json::Value) -> ParentResolution {
    let forked_from = non_empty_string(payload.get("forked_from_id"));
    let spawned_from = payload
        .get("source")
        .and_then(|source| source.get("subagent"))
        .and_then(|subagent| subagent.get("thread_spawn"))
        .and_then(|spawn| non_empty_string(spawn.get("parent_thread_id")));

    match (forked_from, spawned_from) {
        (None, None) => ParentResolution::None,
        (Some(parent), None) | (None, Some(parent)) => ParentResolution::Parent(parent),
        (Some(forked), Some(spawned)) if forked == spawned => ParentResolution::Parent(forked),
        (Some(_forked), Some(_spawned)) => ParentResolution::InvariantViolation,
    }
}

fn parse_timestamp(value: Option<&serde_json::Value>) -> Option<DateTime<Utc>> {
    value
        .and_then(serde_json::Value::as_str)
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc))
}

fn parse_signature_counters(value: Option<&serde_json::Value>) -> Option<TokenCountersSignature> {
    let value = value?.as_object()?;
    Some(TokenCountersSignature {
        input: value
            .get("input_tokens")
            .and_then(serde_json::Value::as_u64),
        cached_input: value
            .get("cached_input_tokens")
            .or_else(|| value.get("cache_read_input_tokens"))
            .and_then(serde_json::Value::as_u64),
        output: value
            .get("output_tokens")
            .and_then(serde_json::Value::as_u64),
        reasoning_output: value
            .get("reasoning_output_tokens")
            .and_then(serde_json::Value::as_u64),
        total: value
            .get("total_tokens")
            .and_then(serde_json::Value::as_u64),
    })
}

fn parse_token_signature(info: &serde_json::Value) -> Option<TokenUsageSignature> {
    let total = parse_signature_counters(info.get("total_token_usage"));
    let last = parse_signature_counters(info.get("last_token_usage"));
    (total.is_some() || last.is_some()).then_some(TokenUsageSignature { total, last })
}

fn token_snapshot_source(payload: &serde_json::Value) -> Option<String> {
    payload
        .get("rate_limits")
        .and_then(|rate_limits| rate_limits.get("limit_id"))
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// 单个同步 pass 的共享状态。
///
/// - `cursors`：pass 开始时一次性预载的 `session_log_sync` 快照，替代逐文件
///   SELECT（尤其是 archived 继承的 `substr` 后缀匹配无法走索引，逐文件跑等于
///   每 pass 全表扫 N 次）。快照语义：同 pass 内其他文件刚写入的游标对后续
///   archived 继承不可见——影响仅是多一轮由 request_id 去重兜底的重扫，
///   不丢数据、不双算。
/// - `pricing`：模型定价 pass 级缓存。定价表在 pass 进行中被修改时本 pass
///   仍用旧价，下一个同步 pass 生效。
struct CodexSyncPass {
    cursors: HashMap<String, (i64, i64)>,
    byte_offsets: HashMap<String, Option<i64>>,
    pricing: HashMap<String, Option<ModelPricing>>,
}

impl CodexSyncPass {
    fn load(db: &Database) -> Result<Self, AppError> {
        let conn = lock_conn!(db.conn);
        let mut stmt = conn
            .prepare("SELECT file_path, last_modified, last_line_offset FROM session_log_sync")
            .map_err(|e| AppError::Database(format!("预载同步游标失败: {e}")))?;
        let cursors = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    (row.get::<_, i64>(1)?, row.get::<_, i64>(2)?),
                ))
            })
            .and_then(|rows| rows.collect::<Result<HashMap<_, _>, _>>())
            .map_err(|e| AppError::Database(format!("预载同步游标失败: {e}")))?;
        let mut stmt = conn.prepare("SELECT file_path, last_byte_offset FROM session_log_sync")?;
        let byte_offsets = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
            })?
            .collect::<Result<HashMap<_, _>, _>>()?;
        Ok(Self {
            cursors,
            byte_offsets,
            pricing: HashMap::new(),
        })
    }
}

fn get_codex_sync_state(
    db: &Database,
    file_path: &Path,
    cursors: &HashMap<String, (i64, i64)>,
) -> Result<(i64, i64), AppError> {
    let file_path_str = file_path.to_string_lossy().to_string();
    let state = cursors.get(&file_path_str).copied().unwrap_or((0, 0));
    if state != (0, 0)
        || file_path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            != Some("archived_sessions")
    {
        return Ok(state);
    }

    let Some(file_name) = file_path.file_name().and_then(|name| name.to_str()) else {
        return Ok(state);
    };
    let slash_suffix = format!("/{file_name}");
    let backslash_suffix = format!("\\{file_name}");
    // 与原 SQL 等价：ORDER BY last_line_offset DESC, last_modified DESC LIMIT 1
    // → 在快照上按 (offset, modified) 取最大。
    let inherited = cursors
        .iter()
        .filter(|(path, _)| {
            path.as_str() != file_path_str
                && (path.ends_with(&slash_suffix) || path.ends_with(&backslash_suffix))
        })
        .map(|(_, &(modified, offset))| (offset, modified))
        .max();

    match inherited {
        Some((offset, modified)) => {
            update_sync_state(db, &file_path_str, modified, offset)?;
            Ok((modified, offset))
        }
        None => Ok(state),
    }
}

/// 归一化 Codex 模型名
///
/// 处理规则（按顺序）：
/// 1. 转小写：`GLM-4.6` → `glm-4.6`
/// 2. 剥离 provider 前缀：`openai/gpt-5.4` → `gpt-5.4`
/// 3. 剥离 ISO 日期后缀：`gpt-5.4-2026-03-05` → `gpt-5.4`
/// 4. 剥离紧凑日期后缀：`gpt-5.4-20260305` → `gpt-5.4`
fn normalize_codex_model(raw: &str) -> String {
    // Step 1: 小写
    let mut name = raw.to_lowercase();

    // Step 2: 剥离 "provider/" 前缀（如 openai/, azure/）
    if let Some(pos) = name.rfind('/') {
        name = name[pos + 1..].to_string();
    }

    // Step 3: 剥离 ISO 日期后缀 -YYYY-MM-DD（正好 11 字符）
    if name.len() > 11 && name.is_char_boundary(name.len() - 11) {
        let suffix = &name[name.len() - 11..];
        if suffix.is_ascii()
            && suffix.as_bytes()[0] == b'-'
            && suffix[1..5].chars().all(|c| c.is_ascii_digit())
            && suffix.as_bytes()[5] == b'-'
            && suffix[6..8].chars().all(|c| c.is_ascii_digit())
            && suffix.as_bytes()[8] == b'-'
            && suffix[9..11].chars().all(|c| c.is_ascii_digit())
        {
            name.truncate(name.len() - 11);
        }
    }

    // Step 4: 剥离紧凑日期后缀 -YYYYMMDD（正好 9 字符）
    if name.len() > 9 {
        let parts: Vec<&str> = name.rsplitn(2, '-').collect();
        if parts.len() == 2 {
            if let Some(suffix) = parts.first() {
                if suffix.len() == 8 && suffix.chars().all(|c| c.is_ascii_digit()) {
                    name = parts[1].to_string();
                }
            }
        }
    }

    name
}

/// 计算两次累计值之间的 delta
fn compute_delta(prev: &Option<CumulativeTokens>, current: &CumulativeTokens) -> DeltaTokens {
    match prev {
        None => DeltaTokens {
            input_reported: current.input_reported,
            output_reported: current.output_reported,
            cache_read_reported: current.cache_read_reported,
            input: current.input as u32,
            cached_input: current.cached_input as u32,
            output: current.output as u32,
        },
        Some(p) => DeltaTokens {
            input_reported: current.input_reported && p.input_reported,
            output_reported: current.output_reported && p.output_reported,
            cache_read_reported: current.cache_read_reported && p.cache_read_reported,
            input: current.input.saturating_sub(p.input) as u32,
            cached_input: current.cached_input.saturating_sub(p.cached_input) as u32,
            output: current.output.saturating_sub(p.output) as u32,
        },
    }
}

fn update_high_water(high_water: &mut CumulativeTokens, current: &CumulativeTokens) {
    high_water.input_reported |= current.input_reported;
    high_water.output_reported |= current.output_reported;
    high_water.cache_read_reported |= current.cache_read_reported;
    high_water.input = high_water.input.max(current.input);
    high_water.cached_input = high_water.cached_input.max(current.cached_input);
    high_water.output = high_water.output.max(current.output);
}

/// 从 JSON Value 中提取累计 token 用量
fn parse_cumulative_tokens(total_usage: &serde_json::Value) -> Option<CumulativeTokens> {
    let fields = total_usage.as_object()?;
    if ![
        "input_tokens",
        "cached_input_tokens",
        "cache_read_input_tokens",
        "output_tokens",
        "reasoning_output_tokens",
        "total_tokens",
    ]
    .iter()
    .any(|field| fields.contains_key(*field))
    {
        return None;
    }
    Some(CumulativeTokens {
        input_reported: total_usage
            .get("input_tokens")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        output_reported: total_usage
            .get("output_tokens")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        cache_read_reported: total_usage
            .get("cached_input_tokens")
            .or_else(|| total_usage.get("cache_read_input_tokens"))
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        input: total_usage
            .get("input_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0),
        cached_input: total_usage
            .get("cached_input_tokens")
            .or_else(|| total_usage.get("cache_read_input_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0),
        output: total_usage
            .get("output_tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0),
    })
}

type RolloutIndex = HashMap<String, Vec<PathBuf>>;

#[derive(Debug, Default)]
struct CodexFileSyncResult {
    imported: u32,
    skipped: u32,
    suspected_duplicates: u32,
    deferred: bool,
    deferred_reason: Option<PendingReason>,
}

fn deferred_result(reason: PendingReason) -> CodexFileSyncResult {
    CodexFileSyncResult {
        deferred: true,
        deferred_reason: Some(reason),
        ..CodexFileSyncResult::default()
    }
}

fn emit_codex_sync_logs(result: &SessionSyncResult, expected: ExpectedDeferredCounts) {
    emit_codex_sync_logs_with(result, expected, log::log_enabled!(log::Level::Debug));
}

fn emit_codex_sync_logs_with(
    result: &SessionSyncResult,
    expected: ExpectedDeferredCounts,
    debug_enabled: bool,
) {
    if debug_enabled {
        if let Some(line) = expected_deferred_debug_line(expected) {
            log::debug!("{line}");
            #[cfg(test)]
            push_recorded_log(RecordedSyncLog::AggregateDebug {
                missing_parent: expected.missing_parent,
                catching_up: expected.catching_up,
                stable_gap: expected.stable_gap,
                total: expected.total(),
            });
        }
    }
    if should_emit_sync_info(result.imported) {
        log::info!(
            "[CODEX-SYNC] 同步完成: 导入 {} 条, 跳过 {} 条, 扫描 {} 个文件",
            result.imported,
            result.skipped,
            result.files_scanned
        );
        #[cfg(test)]
        push_recorded_log(RecordedSyncLog::SyncInfo {
            imported: result.imported,
        });
    }
}

fn classify_sync_failure(error: &AppError) -> PendingReason {
    if matches!(error, AppError::Database(_)) {
        PendingReason::DatabaseFailure
    } else {
        PendingReason::IoFailure
    }
}

/// 同步 Codex 使用数据（从 JSONL 会话日志）
pub fn sync_codex_usage(db: &Database) -> Result<SessionSyncResult, AppError> {
    let codex_dir = get_codex_config_dir();
    let files = collect_codex_session_files(&codex_dir);
    let rollout_index = build_rollout_index(&files);
    let mut pass = CodexSyncPass::load(db)?;

    let mut result = SessionSyncResult {
        imported: 0,
        skipped: 0,
        files_scanned: files.len() as u32,
        suspected_duplicates: 0,
        deferred_files: 0,
        errors: vec![],
    };
    let mut expected = ExpectedDeferredCounts::default();

    for file_path in &files {
        match sync_single_codex_file(db, file_path, &rollout_index, &mut pass) {
            Ok(file_result) => {
                result.imported = result.imported.saturating_add(file_result.imported);
                result.skipped = result.skipped.saturating_add(file_result.skipped);
                result.suspected_duplicates = result
                    .suspected_duplicates
                    .saturating_add(file_result.suspected_duplicates);
                if file_result.deferred {
                    result.deferred_files = result.deferred_files.saturating_add(1);
                }
                if let Some(reason) = file_result.deferred_reason {
                    expected.observe(reason);
                }
            }
            Err(e) => {
                let metadata = fs::metadata(file_path).ok();
                let child = metadata
                    .as_ref()
                    .map(FileWatermark::from_metadata)
                    .unwrap_or(FileWatermark {
                        modified_nanos: 0,
                        size: 0,
                    });
                let reason = classify_sync_failure(&e);
                emit_abnormal_diagnostic(file_path, reason, child, None);
                result.errors.push(reason.as_label().to_string());
            }
        }
    }

    emit_codex_sync_logs(&result, expected);

    Ok(result)
}

/// 收集所有 Codex 会话 JSONL 文件
fn collect_codex_session_files(codex_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();

    // 1. 扫描 sessions/YYYY/MM/DD/*.jsonl（日期分区目录）
    let sessions_dir = codex_dir.join("sessions");
    if sessions_dir.is_dir() {
        collect_jsonl_recursive(&sessions_dir, &mut files, 0, 3);
    }

    // 2. 扫描 archived_sessions/*.jsonl（扁平归档目录）
    let archived_dir = codex_dir.join("archived_sessions");
    if archived_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&archived_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                    files.push(path);
                }
            }
        }
    }

    files.sort();
    files
}

fn build_rollout_index(files: &[PathBuf]) -> RolloutIndex {
    let mut index = RolloutIndex::new();
    for path in files {
        if let Some(thread_id) = thread_id_from_filename(path) {
            index.entry(thread_id).or_default().push(path.clone());
        }
    }
    for paths in index.values_mut() {
        paths.sort();
    }
    index
}

/// 递归扫描目录下的 .jsonl 文件（限制最大深度）
fn collect_jsonl_recursive(dir: &Path, files: &mut Vec<PathBuf>, depth: u32, max_depth: u32) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && depth < max_depth {
            collect_jsonl_recursive(&path, files, depth + 1, max_depth);
        } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            files.push(path);
        }
    }
}

fn parse_codex_file(
    file_path: &Path,
    root_thread_id: Option<String>,
) -> Result<ParsedCodexFile, AppError> {
    let file =
        fs::File::open(file_path).map_err(|e| AppError::Config(format!("无法打开文件: {e}")))?;
    let mut reader = BufReader::new(file);
    let mut root_meta_seen = false;
    let mut root_timestamp = None;
    let mut meta_thread_id = None;
    let mut parent = ParentResolution::None;
    let mut current_model = "unknown".to_string();
    // `total_token_usage` is session-cumulative, including across model and
    // rate-limit bucket changes. Divergent snapshots are handled by preferring
    // exact `last_token_usage`, not by splitting the cumulative baseline.
    let mut total_high_water = None;
    // Rate-limit refreshes can re-emit unchanged token info under another
    // `limit_id`. Same-source repeats are identified by that source's latest
    // full snapshot; cross-source repeats must match the immediately preceding
    // token event. Do not compare against other sources' older snapshots:
    // those stale signatures can legitimately recur after a counter reset.
    let mut last_signature_by_source: HashMap<Option<String>, TokenUsageSignature> = HashMap::new();
    let mut previous_token_signature = None;
    let mut event_index = 0u32;
    let mut token_events = Vec::new();
    let mut line_offset = 0i64;
    let mut observed_bytes = 0i64;
    let mut has_billable_tokens = false;
    let mut timer = RequestTimer::default();

    loop {
        let mut bytes = Vec::new();
        let read = reader
            .read_until(b'\n', &mut bytes)
            .map_err(|e| AppError::Config(format!("无法读取 Codex 日志: {e}")))?;
        // Count the incomplete suffix too, so an unchanged crashed/closed
        // rollout is skipped rather than fully reparsed on every sync pass.
        observed_bytes += read as i64;
        // A live writer may have only written part of the final JSON record.
        // Leave its line cursor unconsumed for the next file change, but retain
        // support for a complete final JSON record without a newline.
        if read == 0
            || (bytes.last() != Some(&b'\n')
                && serde_json::from_slice::<serde_json::Value>(&bytes).is_err())
        {
            break;
        }
        line_offset += 1;
        let line = match String::from_utf8(bytes) {
            Ok(line) => line,
            Err(_) => continue,
        };
        if line.trim().is_empty() {
            continue;
        }

        timer.observe_line(&line);

        let is_event_msg = line.contains("\"event_msg\"");
        let is_turn_context = line.contains("\"turn_context\"");
        let is_session_meta = line.contains("\"session_meta\"");
        if !is_event_msg && !is_turn_context && !is_session_meta {
            continue;
        }
        if is_event_msg && !line.contains("\"token_count\"") {
            continue;
        }

        let value: serde_json::Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let Some(event_type) = value.get("type").and_then(serde_json::Value::as_str) else {
            continue;
        };

        match event_type {
            "session_meta" if !root_meta_seen => {
                root_meta_seen = true;
                root_timestamp = parse_timestamp(value.get("timestamp"));
                let payload = value.get("payload").unwrap_or(&serde_json::Value::Null);
                parent = explicit_parent_from_meta(payload);

                meta_thread_id = non_empty_string(
                    payload
                        .get("id")
                        .or_else(|| payload.get("thread_id"))
                        .or_else(|| payload.get("threadId")),
                )
                .map(|id| {
                    uuid::Uuid::parse_str(&id)
                        .map(|value| value.hyphenated().to_string())
                        .unwrap_or(id)
                });
                if let (Some(filename_id), Some(meta_id)) =
                    (&root_thread_id, meta_thread_id.as_ref())
                {
                    let leading_id = leading_thread_id_from_filename(file_path);
                    let matches =
                        filename_id == meta_id || leading_id.as_deref() == Some(meta_id.as_str());
                    if !matches {
                        parent = ParentResolution::InvariantViolation;
                    }
                }

                if let ParentResolution::Parent(parent_id) = &mut parent {
                    match uuid::Uuid::parse_str(parent_id) {
                        Ok(value) => *parent_id = value.hyphenated().to_string(),
                        Err(_) => {
                            parent = ParentResolution::MalformedTimeline;
                        }
                    }
                }
                if matches!((&root_thread_id, &parent), (Some(root), ParentResolution::Parent(parent_id)) if root == parent_id)
                {
                    parent = ParentResolution::InvariantViolation;
                }
            }
            "turn_context" => {
                if let Some(payload) = value.get("payload") {
                    if let Some(model) = payload
                        .get("model")
                        .or_else(|| payload.get("info").and_then(|info| info.get("model")))
                        .and_then(serde_json::Value::as_str)
                    {
                        current_model = normalize_codex_model(model);
                    }
                }
            }
            "event_msg" => {
                let Some(payload) = value.get("payload") else {
                    continue;
                };
                if payload.get("type").and_then(serde_json::Value::as_str) != Some("token_count") {
                    continue;
                }
                let Some(info) = payload.get("info").filter(|info| !info.is_null()) else {
                    continue;
                };
                let Some(signature) = parse_token_signature(info) else {
                    continue;
                };

                if let Some(model) = info
                    .get("model")
                    .or_else(|| info.get("model_name"))
                    .or_else(|| payload.get("model"))
                    .and_then(serde_json::Value::as_str)
                {
                    current_model = normalize_codex_model(model);
                }

                let snapshot_source = token_snapshot_source(payload);
                let total = info
                    .get("total_token_usage")
                    .and_then(parse_cumulative_tokens);
                let last = info
                    .get("last_token_usage")
                    .and_then(parse_cumulative_tokens);
                if total.is_none() && last.is_none() {
                    continue;
                }
                let has_total_snapshot = total.is_some();
                let duplicate_snapshot = has_total_snapshot
                    && (last_signature_by_source.get(&snapshot_source) == Some(&signature)
                        || previous_token_signature.as_ref() == Some(&signature));
                if has_total_snapshot {
                    last_signature_by_source.insert(snapshot_source, signature.clone());
                }
                previous_token_signature = Some(signature.clone());

                let request_usage = last.clone();
                let delta = if duplicate_snapshot {
                    DeltaTokens {
                        input_reported: false,
                        output_reported: false,
                        cache_read_reported: false,
                        input: 0,
                        cached_input: 0,
                        output: 0,
                    }
                } else if let Some(last) = last {
                    // Codex provides the exact per-request usage. Prefer it to
                    // subtracting cumulative snapshots, which may come from
                    // multiple independently advancing rate-limit lanes.
                    DeltaTokens {
                        input_reported: last.input_reported,
                        output_reported: last.output_reported,
                        cache_read_reported: last.cache_read_reported,
                        input: last.input as u32,
                        cached_input: last.cached_input as u32,
                        output: last.output as u32,
                    }
                } else if let Some(total) = total.as_ref() {
                    compute_delta(&total_high_water, total)
                } else {
                    continue;
                };
                if let Some(total) = total {
                    if let Some(high_water) = total_high_water.as_mut() {
                        update_high_water(high_water, &total);
                    } else {
                        total_high_water = Some(total);
                    }
                }
                let delta = DeltaTokens {
                    cached_input: delta.cached_input.min(delta.input),
                    ..delta
                };
                let nonzero_index = if delta.is_zero() {
                    None
                } else {
                    has_billable_tokens = true;
                    event_index = event_index.saturating_add(1);
                    Some(event_index)
                };

                let timestamp = value
                    .get("timestamp")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                // 重复快照（限额刷新时重发的）不是一次请求，不参与计时
                let latency_ms = nonzero_index.and_then(|_| {
                    timer.finish_request(
                        timestamp.as_deref().and_then(parse_timestamp_millis),
                        request_usage.as_ref(),
                    )
                });

                token_events.push(ParsedTokenEvent {
                    line_offset,
                    signature,
                    delta,
                    event_index: nonzero_index,
                    model: current_model.clone(),
                    timestamp,
                    latency_ms,
                });
            }
            _ => {}
        }
    }

    Ok(ParsedCodexFile {
        root_thread_id,
        meta_thread_id,
        root_meta_seen,
        root_timestamp,
        parent,
        token_events,
        line_offset,
        observed_bytes,
        has_billable_tokens,
    })
}

fn parent_signatures_before(
    parent_path: &Path,
    cutoff: DateTime<Utc>,
) -> Result<Vec<TokenUsageSignature>, ParentLookupError> {
    let file = fs::File::open(parent_path).map_err(|_| ParentLookupError::IoFailure)?;
    let stamp = ParentFileStamp::from_file(&file);
    let cached_timeline = stamp.and_then(|stamp| {
        replay_caches().lock().ok().and_then(|mut caches| {
            let seq = caches.next_seq();
            caches
                .parent_timelines
                .get_mut(parent_path)
                .filter(|entry| entry.stamp == stamp)
                .map(|entry| {
                    entry.last_used = seq;
                    Arc::clone(&entry.timeline)
                })
        })
    });
    if let Some(timeline) = cached_timeline {
        return timeline.signatures_before(cutoff);
    }

    let mut events = Vec::new();
    let mut cacheable = true;
    let mut max_timestamp: Option<DateTime<Utc>> = None;
    let mut has_token_without_timestamp = false;

    // 必须扫描完整父文件，不能在首个未来时间戳处 break：rollout 写入顺序
    // 不承诺时间戳严格单调。正常规模父文件缓存完整时间线；一旦超过单文件
    // 事件预算（MAX_PARENT_TIMELINE_EVENTS），退化为按 cutoff 在线过滤且不入缓存，
    // 防止超大父文件把完整时间线常驻内存。
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let timestamp = parse_timestamp(value.get("timestamp"));
        if let Some(timestamp) = timestamp {
            max_timestamp = Some(max_timestamp.map_or(timestamp, |current| current.max(timestamp)));
        }
        if value.get("type").and_then(serde_json::Value::as_str) != Some("event_msg")
            || value
                .get("payload")
                .and_then(|payload| payload.get("type"))
                .and_then(serde_json::Value::as_str)
                != Some("token_count")
        {
            continue;
        }
        let Some(info) = value
            .get("payload")
            .and_then(|payload| payload.get("info"))
            .filter(|info| !info.is_null())
        else {
            continue;
        };
        let Some(signature) = parse_token_signature(info) else {
            continue;
        };
        let Some(timestamp) = timestamp else {
            has_token_without_timestamp = true;
            continue;
        };
        if cacheable && events.len() >= MAX_PARENT_TIMELINE_EVENTS {
            cacheable = false;
            events.retain(|event: &TimestampedTokenSignature| event.timestamp <= cutoff);
        }
        if cacheable || timestamp <= cutoff {
            if !cacheable && events.len() >= MAX_PARENT_TIMELINE_EVENTS {
                // 单父文件 cutoff 内事件数已超工作集硬上限：返回显式未决错误，
                // 绝不无界分配内存，也不静默截断重放证据导致错误去重。
                return Err(ParentLookupError::InvariantViolation);
            }
            events.push(TimestampedTokenSignature {
                timestamp,
                signature,
            });
        }
    }

    if !cacheable {
        if has_token_without_timestamp {
            return Err(ParentLookupError::MalformedTimeline);
        }
        if max_timestamp.is_none_or(|timestamp| timestamp < cutoff) {
            return Err(ParentLookupError::TimelineNotCaughtUp);
        }
        return Ok(events.into_iter().map(|event| event.signature).collect());
    }

    events.shrink_to_fit();
    let timeline = Arc::new(ParentTokenTimeline {
        events,
        max_timestamp,
        has_token_without_timestamp,
    });
    let result = timeline.signatures_before(cutoff);
    if let (Some(stamp), Ok(mut caches)) = (stamp, replay_caches().lock()) {
        caches.insert_parent_timeline(parent_path.to_path_buf(), stamp, Arc::clone(&timeline));
    }
    result
}

fn resolve_parent_signatures(
    parent_id: &str,
    cutoff: DateTime<Utc>,
    rollout_index: &RolloutIndex,
) -> Result<Vec<TokenUsageSignature>, ParentLookupError> {
    #[cfg(test)]
    if let Ok(mut caches) = replay_caches().lock() {
        caches.parent_signature_lookups = caches.parent_signature_lookups.saturating_add(1);
    }
    let Some(candidates) = rollout_index.get(parent_id) else {
        return Err(ParentLookupError::MissingParent);
    };

    let mut first: Option<Vec<TokenUsageSignature>> = None;
    for candidate in candidates {
        let snapshot = parent_signatures_before(candidate, cutoff)?;
        match &first {
            None => first = Some(snapshot),
            Some(expected) if *expected == snapshot => {}
            Some(_) => return Err(ParentLookupError::InvariantViolation),
        }
    }
    first.ok_or(ParentLookupError::MissingParent)
}

fn matching_replay_prefix(child: &[ParsedTokenEvent], parent: &[TokenUsageSignature]) -> usize {
    let mut parent_offset = 0usize;
    let mut matched = 0usize;
    for event in child {
        let Some(relative_match) = parent[parent_offset..]
            .iter()
            .position(|signature| signature == &event.signature)
        else {
            break;
        };
        parent_offset += relative_match + 1;
        matched += 1;
    }
    matched
}

fn emit_abnormal_diagnostic(
    file_path: &Path,
    reason: PendingReason,
    child: FileWatermark,
    parent: Option<FileWatermark>,
) {
    let fingerprint = diagnostic_fingerprint(file_path, reason, child, parent);
    let already_emitted = replay_caches()
        .lock()
        .ok()
        .is_some_and(|caches| caches.emitted_fingerprints.contains(&fingerprint));
    match decide_per_file_diagnostic(reason, already_emitted) {
        PerFileDiagnostic::Silent => {}
        PerFileDiagnostic::Warn => {
            log::warn!(
                "[CODEX-SYNC] deferred reason={} fingerprint={fingerprint}",
                reason.as_label()
            );
            if let Ok(mut caches) = replay_caches().lock() {
                caches.record_emitted_fingerprint(fingerprint.clone());
            }
            #[cfg(test)]
            push_recorded_log(RecordedSyncLog::PerFileWarn {
                reason,
                fingerprint,
            });
        }
        PerFileDiagnostic::Error => {
            log::error!(
                "[CODEX-SYNC] deferred reason={} fingerprint={fingerprint}",
                reason.as_label()
            );
            if let Ok(mut caches) = replay_caches().lock() {
                caches.record_emitted_fingerprint(fingerprint.clone());
            }
            #[cfg(test)]
            push_recorded_log(RecordedSyncLog::PerFileError {
                reason,
                fingerprint,
            });
        }
    }
}

fn mark_deferred(
    file_path: &Path,
    child: FileWatermark,
    reason: PendingReason,
    parent_id: Option<String>,
    parent: Option<FileWatermark>,
) -> CodexFileSyncResult {
    let entry = PendingEntry {
        child,
        parent,
        reason,
        parent_id,
        consecutive_unchanged: 1,
        last_used: 0,
    };
    if let Ok(mut caches) = replay_caches().lock() {
        caches.insert_pending(file_path.to_path_buf(), entry);
    }
    emit_abnormal_diagnostic(file_path, reason, child, parent);
    deferred_result(reason)
}

enum PendingRetry {
    Hold(PendingReason),
    Reevaluate,
}

fn evaluate_pending_retry(
    pending: &PendingEntry,
    child: FileWatermark,
    rollout_index: &RolloutIndex,
) -> PendingRetry {
    if pending.child != child {
        return PendingRetry::Reevaluate;
    }

    match pending.reason {
        PendingReason::MissingParent => {
            let parent_found = pending
                .parent_id
                .as_deref()
                .is_some_and(|parent_id| rollout_index.contains_key(parent_id));
            if parent_found {
                PendingRetry::Reevaluate
            } else {
                PendingRetry::Hold(PendingReason::MissingParent)
            }
        }
        PendingReason::ParentTimelineNotCaughtUp => {
            let current_parent = pending
                .parent_id
                .as_deref()
                .and_then(|parent_id| parent_files_watermark(parent_id, rollout_index));
            if pending.parent == current_parent {
                PendingRetry::Hold(PendingReason::StableForkGap)
            } else {
                PendingRetry::Reevaluate
            }
        }
        PendingReason::StableForkGap => {
            let current_parent = pending
                .parent_id
                .as_deref()
                .and_then(|parent_id| parent_files_watermark(parent_id, rollout_index));
            if pending.parent == current_parent {
                PendingRetry::Hold(PendingReason::StableForkGap)
            } else {
                PendingRetry::Reevaluate
            }
        }
        PendingReason::MalformedTimeline | PendingReason::InvariantViolation => {
            if let Some(parent_id) = pending.parent_id.as_deref() {
                let current_parent = parent_files_watermark(parent_id, rollout_index);
                if pending.parent != current_parent {
                    return PendingRetry::Reevaluate;
                }
            }
            PendingRetry::Hold(pending.reason)
        }
        PendingReason::IoFailure | PendingReason::DatabaseFailure => PendingRetry::Reevaluate,
    }
}

/// 单文件批量插入的事务粒度。批内 UI 查询会被连接互斥锁挡住约几毫秒，
/// 批间释放锁让读侧插队——兼顾吞吐（避免逐行 autocommit 的每行 fsync）
/// 与大文件重导期间面板的响应性。
const CODEX_INSERT_BATCH_SIZE: usize = 1000;

fn update_codex_sync_state_on_conn(
    conn: &rusqlite::Connection,
    file_path: &str,
    modified: i64,
    parsed: &ParsedCodexFile,
) -> Result<(), AppError> {
    update_sync_state_on_conn(conn, file_path, modified, parsed.line_offset)?;
    conn.execute(
        "UPDATE session_log_sync SET last_byte_offset = ?1 WHERE file_path = ?2",
        rusqlite::params![parsed.observed_bytes, file_path],
    )?;
    Ok(())
}

fn update_codex_sync_state(
    db: &Database,
    file_path: &str,
    modified: i64,
    parsed: &ParsedCodexFile,
) -> Result<(), AppError> {
    let conn = lock_conn!(db.conn);
    let tx = conn.unchecked_transaction()?;
    update_codex_sync_state_on_conn(&tx, file_path, modified, parsed)?;
    tx.commit()?;
    Ok(())
}

/// 同步单个 Codex JSONL 文件。
fn sync_single_codex_file(
    db: &Database,
    file_path: &Path,
    rollout_index: &RolloutIndex,
    pass: &mut CodexSyncPass,
) -> Result<CodexFileSyncResult, AppError> {
    let file_path_str = file_path.to_string_lossy().to_string();

    // 获取文件元数据
    let metadata = fs::metadata(file_path)
        .map_err(|e| AppError::Config(format!("无法读取文件元数据: {e}")))?;
    let child = FileWatermark::from_metadata(&metadata);
    let file_modified = child.modified_nanos;
    let file_size = child.size;

    // 检查同步状态
    let (last_modified, last_offset) = get_codex_sync_state(db, file_path, &pass.cursors)?;

    // Windows may keep mtime unchanged while Codex holds its write handle open.
    // Legacy cursors have no byte offset: rescan once to catch up and persist it.
    let last_byte_offset = pass.byte_offsets.get(&file_path_str).copied().flatten();
    if file_modified == last_modified && last_byte_offset == i64::try_from(file_size).ok() {
        return Ok(CodexFileSyncResult::default());
    }

    if let Ok(mut caches) = replay_caches().lock() {
        if let Some(pending) = caches.pending.get(file_path).cloned() {
            match evaluate_pending_retry(&pending, child, rollout_index) {
                PendingRetry::Hold(reason) => {
                    if let Some(entry) = caches.pending.get_mut(file_path) {
                        entry.reason = reason;
                        entry.consecutive_unchanged = entry.consecutive_unchanged.saturating_add(1);
                    }
                    return Ok(deferred_result(reason));
                }
                PendingRetry::Reevaluate => {
                    caches.pending.remove(file_path);
                }
            }
        }
    }

    let parsed = parse_codex_file(file_path, thread_id_from_filename(file_path))?;
    if !parsed.has_billable_tokens {
        update_codex_sync_state(db, &file_path_str, file_modified, &parsed)?;
        return Ok(CodexFileSyncResult::default());
    }
    let Some(root_thread_id) = parsed.root_thread_id.as_deref() else {
        return Ok(mark_deferred(
            file_path,
            child,
            PendingReason::MalformedTimeline,
            None,
            None,
        ));
    };
    if !parsed.root_meta_seen {
        return Ok(mark_deferred(
            file_path,
            child,
            PendingReason::MalformedTimeline,
            None,
            None,
        ));
    }

    let replay_prefix = match &parsed.parent {
        ParentResolution::None => 0,
        ParentResolution::MalformedTimeline => {
            return Ok(mark_deferred(
                file_path,
                child,
                PendingReason::MalformedTimeline,
                None,
                None,
            ));
        }
        ParentResolution::InvariantViolation => {
            return Ok(mark_deferred(
                file_path,
                child,
                PendingReason::InvariantViolation,
                None,
                None,
            ));
        }
        ParentResolution::Parent(parent_id) => {
            let Some(cutoff) = parsed.root_timestamp else {
                return Ok(mark_deferred(
                    file_path,
                    child,
                    PendingReason::MalformedTimeline,
                    Some(parent_id.clone()),
                    parent_files_watermark(parent_id, rollout_index),
                ));
            };
            // 先把查询结果拷出来再释放锁：Rust 2021 下 `if let .. else` 的临时值活到
            // else 分支结束，锁中毒时 Err 里仍攥着 guard，else 里再加锁会自锁。
            // None = 锁已中毒（不走缓存），Some(None) = 未命中。
            let cached_prefix = replay_caches().lock().ok().map(|mut caches| {
                let seq = caches.next_seq();
                caches
                    .replay_prefixes
                    .get_mut(file_path)
                    .filter(|cached| cached.modified == file_modified && cached.size == file_size)
                    .map(|cached| {
                        cached.last_used = seq;
                        cached.prefix
                    })
            });
            match cached_prefix {
                Some(Some(prefix)) => prefix,
                Some(None) => {
                    let parent_signatures =
                        match resolve_parent_signatures(parent_id, cutoff, rollout_index) {
                            Ok(signatures) => signatures,
                            Err(error) => {
                                return Ok(mark_deferred(
                                    file_path,
                                    child,
                                    error.pending_reason(),
                                    Some(parent_id.clone()),
                                    parent_files_watermark(parent_id, rollout_index),
                                ));
                            }
                        };
                    let prefix = matching_replay_prefix(&parsed.token_events, &parent_signatures);
                    if let Ok(mut caches) = replay_caches().lock() {
                        caches.insert_replay_prefix(
                            file_path.to_path_buf(),
                            file_modified,
                            file_size,
                            prefix,
                        );
                    }
                    prefix
                }
                None => match resolve_parent_signatures(parent_id, cutoff, rollout_index) {
                    Ok(parent_signatures) => {
                        matching_replay_prefix(&parsed.token_events, &parent_signatures)
                    }
                    Err(error) => {
                        return Ok(mark_deferred(
                            file_path,
                            child,
                            error.pending_reason(),
                            Some(parent_id.clone()),
                            parent_files_watermark(parent_id, rollout_index),
                        ));
                    }
                },
            }
        }
    };

    if let Ok(mut caches) = replay_caches().lock() {
        caches.pending.remove(file_path);
    }

    let mut result = CodexFileSyncResult::default();
    let mut to_insert: Vec<(&ParsedTokenEvent, u32)> = Vec::new();
    for (token_offset, event) in parsed.token_events.iter().enumerate() {
        let Some(event_index) = event.event_index else {
            continue;
        };
        if token_offset < replay_prefix {
            if event.line_offset > last_offset {
                result.skipped = result.skipped.saturating_add(1);
            }
            continue;
        }
        if event.line_offset <= last_offset {
            continue;
        }
        to_insert.push((event, event_index));
    }

    // 分批事务写库：逐行 autocommit（journal_mode=delete 下每行一整套
    // journal 建立/fsync/删除）是全量重导的最大耗时项。批内单条插入失败
    // 沿用旧行为跳过该条继续；某批 commit 失败则该批整体回滚且游标不推进，
    // 下一 pass 重扫时由 request_id 主键 + 指纹去重兜底，不会双算。
    //
    // session_id 记 root meta 的线程 ID：双段文件名（thread/revert 的替换
    // rollout）下是前置 UUID，与会话管理器侧的会话身份同口径；尾部 rollout
    // ID 只承担 request_id 去重键（event_index 按物理文件计数，不能改用
    // 前置 ID）。
    let session_thread_id = parsed.meta_thread_id.as_deref().unwrap_or(root_thread_id);
    let batch_count = to_insert.len().div_ceil(CODEX_INSERT_BATCH_SIZE);
    for (batch_index, batch) in to_insert.chunks(CODEX_INSERT_BATCH_SIZE).enumerate() {
        let is_last_batch = batch_index + 1 == batch_count;
        let conn = lock_conn!(db.conn);
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| AppError::Database(format!("开启 Codex 会话写入事务失败: {e}")))?;

        let mut batch_imported = 0u32;
        let mut batch_skipped = 0u32;
        let mut batch_suspected = 0u32;
        for (event, event_index) in batch {
            let request_id =
                format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{root_thread_id}:{event_index}");
            match insert_codex_session_entry_on_conn(
                &tx,
                &request_id,
                &event.delta,
                &event.model,
                Some(session_thread_id),
                event.timestamp.as_deref(),
                event.latency_ms,
                &mut batch_suspected,
                &mut pass.pricing,
            ) {
                Ok(true) => batch_imported += 1,
                Ok(false) => batch_skipped += 1,
                Err(_) => {
                    log::warn!("[CODEX-SYNC] insert_failure");
                    batch_skipped += 1;
                }
            }
        }
        if is_last_batch {
            // 游标推进与最后一批数据同事务提交：中途崩溃时两者一起回滚，
            // 不会出现"游标已推进但数据缺失"的丢数据窗口。
            update_codex_sync_state_on_conn(&tx, &file_path_str, file_modified, &parsed)?;
        }
        tx.commit()
            .map_err(|e| AppError::Database(format!("提交 Codex 会话写入事务失败: {e}")))?;

        result.imported = result.imported.saturating_add(batch_imported);
        result.skipped = result.skipped.saturating_add(batch_skipped);
        result.suspected_duplicates = result.suspected_duplicates.saturating_add(batch_suspected);
    }

    if to_insert.is_empty() {
        update_codex_sync_state(db, &file_path_str, file_modified, &parsed)?;
    }
    Ok(result)
}

/// 插入单条 Codex 会话记录到 proxy_request_logs（自取锁的便捷包装，测试专用；
/// 生产路径走 [`insert_codex_session_entry_on_conn`] 以复用批量事务与定价缓存）
#[cfg(test)]
fn insert_codex_session_entry(
    db: &Database,
    request_id: &str,
    delta: &DeltaTokens,
    model: &str,
    session_id: Option<&str>,
    timestamp: Option<&str>,
    suspected_duplicates: &mut u32,
) -> Result<bool, AppError> {
    let conn = lock_conn!(db.conn);
    insert_codex_session_entry_on_conn(
        &conn,
        request_id,
        delta,
        model,
        session_id,
        timestamp,
        None,
        suspected_duplicates,
        &mut HashMap::new(),
    )
}

/// 插入单条 Codex 会话记录到 proxy_request_logs。
///
/// 调用方负责持锁/事务；`pricing_cache` 按原始 model 字符串键控（
/// `find_codex_pricing` 是纯函数式查找，同串必同结果），全量重导时把
/// 每事件一次的定价 SELECT 降为每模型一次。`latency_ms` 是按事件时间戳估出来的
/// 请求耗时（见 [`RequestTimer`]），估不出来传 None。
#[allow(clippy::too_many_arguments)]
fn insert_codex_session_entry_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    delta: &DeltaTokens,
    model: &str,
    session_id: Option<&str>,
    timestamp: Option<&str>,
    latency_ms: Option<i64>,
    suspected_duplicates: &mut u32,
    pricing_cache: &mut HashMap<String, Option<ModelPricing>>,
) -> Result<bool, AppError> {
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

    let dedup_key = DedupKey {
        app_type: "codex",
        model,
        input_tokens: delta.input,
        output_tokens: delta.output,
        cache_read_tokens: delta.cached_input,
        cache_creation_tokens: 0,
        created_at,
    };
    if should_skip_session_insert(conn, request_id, &dedup_key)? {
        return Ok(false);
    }
    if has_suspected_codex_session_duplicate(conn, request_id, &dedup_key)? {
        *suspected_duplicates = suspected_duplicates.saturating_add(1);
        log::warn!("[CODEX-SYNC] suspected_duplicate");
    }

    // 计算费用
    let usage = TokenUsage {
        input_tokens: delta.input,
        output_tokens: delta.output,
        cache_read_tokens: delta.cached_input,
        cache_creation_tokens: 0,
        model: Some(model.to_string()),
        message_id: None,
        ..Default::default()
    };

    let pricing = pricing_cache
        .entry(model.to_string())
        .or_insert_with(|| find_codex_pricing(conn, model));
    let multiplier = Decimal::from(1);
    let (input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost) = match pricing
    {
        Some(p) => {
            let cost = CostCalculator::calculate_for_app("codex", &usage, p, multiplier);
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

    let cost_complete = is_cost_complete(
        "codex",
        INPUT_TOKEN_SEMANTICS_LEGACY,
        CostEvidence {
            input_tokens: delta.input,
            cache_read_tokens: delta.cached_input,
            cache_creation_tokens: 0,
            input_reported: delta.input_reported,
            output_reported: delta.output_reported,
            cache_read_reported: delta.cache_read_reported,
            cache_creation_reported: false,
        },
        pricing.as_ref(),
    );

    let inserted_rows = conn
        .prepare_cached(
            "INSERT OR IGNORE INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, error_message, session_id,
            provider_type, is_streaming, cost_multiplier, created_at, data_source, cache_read_reported, input_reported, output_reported, cost_complete
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)",
        )
        .and_then(|mut stmt| stmt.execute(rusqlite::params![
                request_id,
                "_codex_session",    // provider_id
                "codex",             // app_type
                model,
                model,               // request_model = model
                delta.input,
                delta.output,
                delta.cached_input,
                0i64,                // cache_creation_tokens: Codex 日志无此数据
                input_cost,
                output_cost,
                cache_read_cost,
                cache_creation_cost,
                total_cost,
                latency_ms.unwrap_or(0), // latency_ms: 按时间戳估算，0 = 没有计时
                Option::<i64>::None, // first_token_ms: 会话日志无此数据
                200i64,              // status_code
                Option::<String>::None, // error_message
                session_id.map(|s| s.to_string()),
                Some("codex_session"), // provider_type
                1i64,                // is_streaming
                "1.0",               // cost_multiplier
                created_at,
                "codex_session",     // data_source
                delta.cache_read_reported,
                delta.input_reported,
                delta.output_reported,
                cost_complete,
            ]))
        .map_err(|e| AppError::Database(format!("插入 Codex 会话日志失败: {e}")))?;

    Ok(inserted_rows > 0)
}

/// 查找 Codex 模型定价（带归一化）
fn find_codex_pricing(conn: &rusqlite::Connection, model_id: &str) -> Option<ModelPricing> {
    find_model_pricing(conn, &normalize_codex_model(model_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::session_usage::get_sync_state;
    use tempfile::tempdir;

    const PARENT_ID: &str = "00000000-0000-4000-8000-000000000001";
    const CHILD_A_ID: &str = "00000000-0000-4000-8000-000000000002";
    const CHILD_B_ID: &str = "00000000-0000-4000-8000-000000000003";

    struct TestHomeGuard(Option<std::ffi::OsString>);

    impl TestHomeGuard {
        fn set(path: &Path) -> Self {
            let previous = std::env::var_os("FYAGENT_TEST_HOME");
            std::env::set_var("FYAGENT_TEST_HOME", path);
            Self(previous)
        }
    }

    impl Drop for TestHomeGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
        }
    }

    fn write_jsonl(path: &Path, values: &[serde_json::Value]) {
        let contents = values
            .iter()
            .map(serde_json::Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        fs::write(path, contents).unwrap();
    }

    fn rollout_path(dir: &Path, thread_id: &str) -> PathBuf {
        dir.join(format!("rollout-2026-07-10T03-00-00-{thread_id}.jsonl"))
    }

    fn session_meta_at(
        thread_id: &str,
        forked_from_id: Option<&str>,
        spawned_from_id: Option<&str>,
        timestamp: &str,
    ) -> serde_json::Value {
        let source = spawned_from_id.map_or_else(
            || serde_json::Value::String("cli".to_string()),
            |parent| {
                serde_json::json!({
                    "subagent": {
                        "thread_spawn": { "parent_thread_id": parent }
                    }
                })
            },
        );
        serde_json::json!({
            "timestamp": timestamp,
            "type": "session_meta",
            "payload": {
                "id": thread_id,
                "forked_from_id": forked_from_id,
                "source": source
            }
        })
    }

    fn session_meta(thread_id: &str) -> serde_json::Value {
        session_meta_at(thread_id, None, None, "2026-07-10T03:00:00Z")
    }

    fn turn_context_for_model_at(model: &str, timestamp: &str) -> serde_json::Value {
        serde_json::json!({
            "timestamp": timestamp,
            "type": "turn_context",
            "payload": { "model": model }
        })
    }

    fn turn_context_at(timestamp: &str) -> serde_json::Value {
        turn_context_for_model_at("gpt-5.6-sol", timestamp)
    }

    fn turn_context() -> serde_json::Value {
        turn_context_at("2026-07-10T03:00:01Z")
    }

    fn token_count_at(input: u64, cached: u64, output: u64, timestamp: &str) -> serde_json::Value {
        serde_json::json!({
            "timestamp": timestamp,
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": { "total_token_usage": {
                    "input_tokens": input,
                    "cached_input_tokens": cached,
                    "output_tokens": output,
                    "reasoning_output_tokens": 0,
                    "total_tokens": input + output
                }}
            }
        })
    }

    fn token_count(input: u64, cached: u64, output: u64) -> serde_json::Value {
        token_count_at(input, cached, output, "2026-07-10T03:00:02Z")
    }

    fn token_count_without_timestamp(input: u64, cached: u64, output: u64) -> serde_json::Value {
        let mut value = token_count(input, cached, output);
        value
            .as_object_mut()
            .expect("token_count must be an object")
            .remove("timestamp");
        value
    }

    #[allow(clippy::too_many_arguments)]
    fn token_count_with_last_at(
        total_input: u64,
        total_cached: u64,
        total_output: u64,
        last_input: u64,
        last_cached: u64,
        last_output: u64,
        limit_id: &str,
        timestamp: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "timestamp": timestamp,
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "total_token_usage": {
                        "input_tokens": total_input,
                        "cached_input_tokens": total_cached,
                        "output_tokens": total_output,
                        "reasoning_output_tokens": 0,
                        "total_tokens": total_input + total_output
                    },
                    "last_token_usage": {
                        "input_tokens": last_input,
                        "cached_input_tokens": last_cached,
                        "output_tokens": last_output,
                        "reasoning_output_tokens": 0,
                        "total_tokens": last_input + last_output
                    }
                },
                "rate_limits": { "limit_id": limit_id }
            }
        })
    }

    fn sync_test_file(
        db: &Database,
        file: &Path,
        all_files: &[&Path],
    ) -> Result<CodexFileSyncResult, AppError> {
        let files = all_files
            .iter()
            .map(|path| path.to_path_buf())
            .collect::<Vec<_>>();
        let mut pass = CodexSyncPass::load(db)?;
        sync_single_codex_file(db, file, &build_rollout_index(&files), &mut pass)
    }

    fn assert_unchanged_codex_file_is_skipped(db: &Database, file: &Path) -> Result<(), AppError> {
        let changes_before: i64 = {
            let conn = lock_conn!(db.conn);
            conn.query_row("SELECT total_changes()", [], |row| row.get(0))?
        };
        // Reload the persisted cursor each time: returning zero imports alone
        // does not prove that the file was skipped rather than fully reparsed.
        for _ in 0..3 {
            assert_eq!(sync_test_file(db, file, &[file])?.imported, 0);
        }
        let conn = lock_conn!(db.conn);
        let changes_after: i64 = conn.query_row("SELECT total_changes()", [], |row| row.get(0))?;
        assert_eq!(
            changes_after, changes_before,
            "unchanged file rewrote its cursor"
        );
        Ok(())
    }

    #[test]
    fn test_unchanged_incomplete_tail_is_skipped_after_cursor_reload() -> Result<(), AppError> {
        use std::io::Write;
        for has_usage in [false, true] {
            for tail in ["{\"type\":\"event_msg\"", "  "] {
                let db = Database::memory()?;
                let dir = tempdir().unwrap();
                let file = rollout_path(dir.path(), PARENT_ID);
                let mut records = vec![session_meta(PARENT_ID), turn_context()];
                if has_usage {
                    records.push(token_count(100, 50, 10));
                }
                write_jsonl(&file, &records);
                {
                    let mut writer = fs::OpenOptions::new().append(true).open(&file).unwrap();
                    writer.write_all(tail.as_bytes()).unwrap();
                }
                assert_eq!(
                    sync_test_file(&db, &file, &[&file])?.imported,
                    u32::from(has_usage)
                );
                assert_eq!(
                    get_sync_state(&db, &file.to_string_lossy())?.1,
                    records.len() as i64
                );
                assert_unchanged_codex_file_is_skipped(&db, &file)?;
            }
        }
        Ok(())
    }

    #[test]
    fn test_append_with_unchanged_mtime_survives_reload_without_duplicates() -> Result<(), AppError>
    {
        use std::io::Write;
        let db = Database::memory()?;
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count(100, 50, 10),
            ],
        );
        let modified = fs::metadata(&file).unwrap().modified().unwrap();
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
        let mut writer = fs::OpenOptions::new().append(true).open(&file).unwrap();
        writeln!(writer, "{}", token_count(250, 100, 30)).unwrap();
        writer
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
        // Each call reloads its cursor from the DB, as after an application restart.
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 0);
        let conn = lock_conn!(db.conn);
        let totals: (i64, i64, i64) = conn.query_row(
            "SELECT count(*), sum(input_tokens), sum(output_tokens) FROM proxy_request_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(totals, (2, 250, 30));
        Ok(())
    }

    #[test]
    fn test_legacy_cursor_catches_up_with_unchanged_mtime() -> Result<(), AppError> {
        let db = Database::memory()?;
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count(100, 50, 10),
                token_count(250, 100, 30),
            ],
        );
        let modified = metadata_modified_nanos(&fs::metadata(&file).unwrap());
        update_sync_state(&db, &file.to_string_lossy(), modified, 3)?;
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 0);
        let conn = lock_conn!(db.conn);
        let bytes: i64 =
            conn.query_row("SELECT last_byte_offset FROM session_log_sync", [], |r| {
                r.get(0)
            })?;
        assert_eq!(bytes as u64, fs::metadata(&file).unwrap().len());
        Ok(())
    }

    #[test]
    fn test_complete_final_record_without_newline_is_imported_once() -> Result<(), AppError> {
        use std::io::Write;
        let db = Database::memory()?;
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(&file, &[session_meta(PARENT_ID), turn_context()]);
        let mut writer = fs::OpenOptions::new().append(true).open(&file).unwrap();
        write!(writer, "{}", token_count(100, 50, 10)).unwrap();
        let modified = fs::metadata(&file).unwrap().modified().unwrap();
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 0);
        writeln!(writer).unwrap();
        writeln!(writer, "{}", token_count(250, 100, 30)).unwrap();
        writer
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 0);
        let conn = lock_conn!(db.conn);
        let totals: (i64, i64, i64) = conn.query_row(
            "SELECT count(*), sum(input_tokens), sum(output_tokens) FROM proxy_request_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(totals, (2, 250, 30));
        Ok(())
    }

    #[test]
    fn test_partial_live_record_is_retried_after_append() -> Result<(), AppError> {
        use std::io::Write;
        let db = Database::memory()?;
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count(100, 50, 10),
            ],
        );
        let modified = fs::metadata(&file).unwrap().modified().unwrap();
        let next = format!("{}\n", token_count(250, 100, 30));
        let split = next.len() / 2;
        let mut writer = fs::OpenOptions::new().append(true).open(&file).unwrap();
        writer.write_all(&next.as_bytes()[..split]).unwrap();
        writer
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
        assert_eq!(get_sync_state(&db, &file.to_string_lossy())?.1, 3);
        assert_unchanged_codex_file_is_skipped(&db, &file)?;
        writer.write_all(&next.as_bytes()[split..]).unwrap();
        writer
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);
        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 0);
        assert_eq!(get_sync_state(&db, &file.to_string_lossy())?.1, 4);
        Ok(())
    }

    /// revert 产生的替换 rollout 是 `<threadId>_<rolloutId>` 双段文件名，
    /// root meta 的 id 是原线程 ID（第一个 UUID）、forked_from_id 为空。
    /// 旧校验只认末尾 UUID，会把这类文件永久 deferred，其后 resume 追加
    /// 的用量全部丢失。
    #[test]
    fn test_resumed_rollout_meta_id_matching_leading_uuid_is_not_deferred() -> Result<(), AppError>
    {
        let dir = tempdir().unwrap();
        let file = dir.path().join(format!(
            "rollout-2026-08-26T17-18-13-{PARENT_ID}_{CHILD_A_ID}.jsonl"
        ));
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count_at(100, 50, 20, "2026-08-26T09:18:20Z"),
            ],
        );

        let parsed = parse_codex_file(&file, thread_id_from_filename(&file))?;

        // 恢复会话没有显式 parent，不应因 ID 不一致被拒
        assert!(
            matches!(parsed.parent, ParentResolution::None),
            "恢复会话不应被 deferred，实际: {:?}",
            parsed.parent
        );
        assert_eq!(parsed.root_thread_id.as_deref(), Some(CHILD_A_ID));
        assert!(parsed.has_billable_tokens);
        Ok(())
    }

    /// 完整同步链路下双段 rollout 的两个 UUID 分工：request_id 用尾部
    /// rollout ID（event_index 按物理文件计数，去重键不能换），库里
    /// session_id 记前置线程 ID，与会话管理器侧的会话身份同口径。
    #[test]
    fn test_resumed_rollout_session_id_uses_leading_thread_id() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let file = temp.path().join(format!(
            "rollout-2026-08-26T17-18-13-{PARENT_ID}_{CHILD_A_ID}.jsonl"
        ));
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count(100, 50, 10),
            ],
        );

        assert_eq!(sync_test_file(&db, &file, &[&file])?.imported, 1);

        let conn = lock_conn!(db.conn);
        let (request_id, session_id) = conn
            .prepare(
                "SELECT request_id, session_id FROM proxy_request_logs
                 WHERE data_source = 'codex_session'",
            )?
            .query_row([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
        assert_eq!(
            request_id,
            format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{CHILD_A_ID}:1")
        );
        assert_eq!(session_id, PARENT_ID);
        Ok(())
    }

    /// 单段文件名的不一致仍要拒收。
    #[test]
    fn test_single_uuid_filename_meta_mismatch_still_deferred() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        // meta 里写的是另一个线程的 ID —— 这不是 revert 双段文件名能解释的形态
        write_jsonl(
            &file,
            &[
                session_meta(CHILD_B_ID),
                turn_context(),
                token_count_at(1, 1, 1, "2026-07-10T03:00:02Z"),
            ],
        );

        let parsed = parse_codex_file(&file, thread_id_from_filename(&file))?;
        assert!(matches!(
            parsed.parent,
            ParentResolution::InvariantViolation
        ));
        Ok(())
    }

    #[test]
    fn test_delta_first_event() {
        let prev = None;
        let current = CumulativeTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 17934,
            cached_input: 9600,
            output: 454,
        };
        let delta = compute_delta(&prev, &current);
        assert_eq!(delta.input, 17934);
        assert_eq!(delta.cached_input, 9600);
        assert_eq!(delta.output, 454);
        assert!(!delta.is_zero());
    }

    #[test]
    fn test_delta_subsequent_event() {
        let prev = Some(CumulativeTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 17934,
            cached_input: 9600,
            output: 454,
        });
        let current = CumulativeTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 36722,
            cached_input: 27904,
            output: 804,
        };
        let delta = compute_delta(&prev, &current);
        assert_eq!(delta.input, 36722 - 17934);
        assert_eq!(delta.cached_input, 27904 - 9600);
        assert_eq!(delta.output, 804 - 454);
    }

    #[test]
    fn test_delta_zero_at_task_boundary() {
        let prev = Some(CumulativeTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 58346,
            cached_input: 46976,
            output: 1045,
        });
        // task 边界：相同的累计值
        let current = CumulativeTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 58346,
            cached_input: 46976,
            output: 1045,
        };
        let delta = compute_delta(&prev, &current);
        assert!(delta.is_zero());
    }

    #[test]
    fn test_delta_saturating_sub() {
        // 异常情况：当前值小于前值（不应发生，但需防护）
        let prev = Some(CumulativeTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 100,
            cached_input: 50,
            output: 30,
        });
        let current = CumulativeTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 80,
            cached_input: 40,
            output: 20,
        };
        let delta = compute_delta(&prev, &current);
        assert_eq!(delta.input, 0);
        assert_eq!(delta.cached_input, 0);
        assert_eq!(delta.output, 0);
        assert!(delta.is_zero());
    }

    #[test]
    fn test_interleaved_counter_lanes_use_exact_last_usage() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        let bengal_event = token_count_with_last_at(
            87_709_262,
            83_563_008,
            240_919,
            151_258,
            147_200,
            87,
            "codex_bengalfox",
            "2026-07-10T03:00:03Z",
        );
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count_with_last_at(
                    76_780_408,
                    73_010_432,
                    243_036,
                    175_074,
                    169_728,
                    6_827,
                    "codex",
                    "2026-07-10T03:00:02Z",
                ),
                bengal_event.clone(),
                token_count_with_last_at(
                    76_962_538,
                    73_180_160,
                    243_258,
                    182_130,
                    169_728,
                    222,
                    "codex",
                    "2026-07-10T03:00:04Z",
                ),
                // Repeated snapshots are notifications, not additional API usage.
                bengal_event,
            ],
        );

        let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
        let deltas = parsed
            .token_events
            .iter()
            .filter(|event| !event.delta.is_zero())
            .map(|event| {
                (
                    event.delta.input,
                    event.delta.cached_input,
                    event.delta.output,
                )
            })
            .collect::<Vec<_>>();

        assert_eq!(
            deltas,
            vec![
                (175_074, 169_728, 6_827),
                (151_258, 147_200, 87),
                (182_130, 169_728, 222),
            ]
        );
        assert!(parsed.token_events[3].delta.is_zero());
        Ok(())
    }

    #[test]
    fn test_cross_limit_snapshot_replay_is_not_double_counted() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:02Z"),
                token_count_with_last_at(
                    1_000,
                    0,
                    10,
                    100,
                    0,
                    10,
                    "codex_bengalfox",
                    "2026-07-10T03:00:03Z",
                ),
            ],
        );

        let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
        let deltas = parsed
            .token_events
            .iter()
            .filter(|event| !event.delta.is_zero())
            .map(|event| event.delta.input)
            .collect::<Vec<_>>();

        assert_eq!(deltas, vec![100]);
        Ok(())
    }

    #[test]
    fn test_adjacent_replay_burst_across_multiple_sources_is_deduped() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:02Z"),
                token_count_with_last_at(
                    1_000,
                    0,
                    10,
                    100,
                    0,
                    10,
                    "codex_bengalfox",
                    "2026-07-10T03:00:03Z",
                ),
                token_count_with_last_at(
                    1_000,
                    0,
                    10,
                    100,
                    0,
                    10,
                    "codex_spark",
                    "2026-07-10T03:00:04Z",
                ),
            ],
        );

        let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
        let deltas = parsed
            .token_events
            .iter()
            .filter(|event| !event.delta.is_zero())
            .map(|event| event.delta.input)
            .collect::<Vec<_>>();

        assert_eq!(deltas, vec![100]);
        Ok(())
    }

    #[test]
    fn test_cross_source_replay_remains_adjacent_across_non_token_events() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:02Z"),
                turn_context_for_model_at("gpt-5.6-sol", "2026-07-10T03:00:03Z"),
                token_count_with_last_at(
                    1_000,
                    0,
                    10,
                    100,
                    0,
                    10,
                    "codex_bengalfox",
                    "2026-07-10T03:00:04Z",
                ),
            ],
        );

        let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
        let deltas = parsed
            .token_events
            .iter()
            .filter(|event| !event.delta.is_zero())
            .map(|event| event.delta.input)
            .collect::<Vec<_>>();

        assert_eq!(deltas, vec![100]);
        Ok(())
    }

    #[test]
    fn test_same_source_repeat_is_deduped_after_another_source_advances() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:02Z"),
                token_count_with_last_at(
                    2_000,
                    0,
                    20,
                    100,
                    0,
                    10,
                    "codex_bengalfox",
                    "2026-07-10T03:00:03Z",
                ),
                // `codex` has not advanced since its X snapshot, so this is a
                // same-source replay even though another source was interleaved.
                token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:04Z"),
            ],
        );

        let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
        let deltas = parsed
            .token_events
            .iter()
            .filter(|event| !event.delta.is_zero())
            .map(|event| event.delta.input)
            .collect::<Vec<_>>();

        assert_eq!(deltas, vec![100, 100]);
        Ok(())
    }

    #[test]
    fn test_stale_cross_source_signature_does_not_swallow_reset() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                // `codex` emits snapshot X.
                token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:02Z"),
                // X is replayed under another rate-limit source.
                token_count_with_last_at(
                    1_000,
                    0,
                    10,
                    100,
                    0,
                    10,
                    "codex_bengalfox",
                    "2026-07-10T03:00:03Z",
                ),
                // The original source advances to Y.
                token_count_with_last_at(2_000, 0, 20, 100, 0, 10, "codex", "2026-07-10T03:00:04Z"),
                // A genuine reset later reproduces X. The stale copy retained
                // by `codex_bengalfox` must not classify this as a replay.
                token_count_with_last_at(1_000, 0, 10, 100, 0, 10, "codex", "2026-07-10T03:00:05Z"),
            ],
        );

        let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
        let deltas = parsed
            .token_events
            .iter()
            .filter(|event| !event.delta.is_zero())
            .map(|event| event.delta.input)
            .collect::<Vec<_>>();

        assert_eq!(deltas, vec![100, 100, 100]);
        Ok(())
    }

    #[test]
    fn test_full_snapshot_dedupe_allows_counter_reset() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        let first =
            token_count_with_last_at(100, 50, 10, 100, 50, 10, "codex", "2026-07-10T03:00:02Z");
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                first.clone(),
                first,
                token_count_with_last_at(
                    200,
                    100,
                    20,
                    100,
                    50,
                    10,
                    "codex",
                    "2026-07-10T03:00:04Z",
                ),
                // A restarted counter may legitimately return to an older
                // total after another full snapshot has advanced the source.
                token_count_with_last_at(100, 50, 10, 50, 25, 5, "codex", "2026-07-10T03:00:05Z"),
            ],
        );

        let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
        let deltas = parsed
            .token_events
            .iter()
            .filter(|event| !event.delta.is_zero())
            .map(|event| event.delta.input)
            .collect::<Vec<_>>();

        assert_eq!(deltas, vec![100, 100, 50]);
        Ok(())
    }

    #[test]
    fn test_empty_last_usage_falls_back_to_total() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                serde_json::json!({
                    "timestamp": "2026-07-10T03:00:02Z",
                    "type": "event_msg",
                    "payload": {
                        "type": "token_count",
                        "info": {
                            "total_token_usage": {
                                "input_tokens": 100,
                                "cached_input_tokens": 0,
                                "output_tokens": 10,
                                "reasoning_output_tokens": 0,
                                "total_tokens": 110
                            },
                            "last_token_usage": {}
                        }
                    }
                }),
            ],
        );

        let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
        let deltas = parsed
            .token_events
            .iter()
            .filter(|event| !event.delta.is_zero())
            .map(|event| event.delta.input)
            .collect::<Vec<_>>();

        assert_eq!(deltas, vec![100]);
        Ok(())
    }

    #[test]
    fn test_empty_total_does_not_enable_snapshot_deduplication() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        let event = |limit_id: &str, timestamp: &str| {
            serde_json::json!({
                "timestamp": timestamp,
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {},
                        "last_token_usage": {
                            "input_tokens": 100,
                            "cached_input_tokens": 0,
                            "output_tokens": 10,
                            "reasoning_output_tokens": 0,
                            "total_tokens": 110
                        }
                    },
                    "rate_limits": { "limit_id": limit_id }
                }
            })
        };
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                event("codex", "2026-07-10T03:00:02Z"),
                // Without a usable cumulative total, identical per-request
                // usage is not enough evidence that this is a replay.
                event("codex_bengalfox", "2026-07-10T03:00:03Z"),
            ],
        );

        let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
        let deltas = parsed
            .token_events
            .iter()
            .filter(|event| !event.delta.is_zero())
            .map(|event| event.delta.input)
            .collect::<Vec<_>>();

        assert_eq!(deltas, vec![100, 100]);
        Ok(())
    }

    #[test]
    fn test_total_fallback_uses_session_baseline_across_model_switch() -> Result<(), AppError> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        write_jsonl(
            &file,
            &[
                session_meta(PARENT_ID),
                turn_context_for_model_at("model-a", "2026-07-10T03:00:01Z"),
                token_count_at(100, 50, 10, "2026-07-10T03:00:02Z"),
                turn_context_for_model_at("model-b", "2026-07-10T03:00:03Z"),
                token_count_at(150, 75, 15, "2026-07-10T03:00:04Z"),
            ],
        );

        let parsed = parse_codex_file(&file, Some(PARENT_ID.to_string()))?;
        let deltas = parsed
            .token_events
            .iter()
            .filter(|event| !event.delta.is_zero())
            .map(|event| event.delta.input)
            .collect::<Vec<_>>();

        assert_eq!(deltas, vec![100, 50]);
        Ok(())
    }

    #[test]
    fn test_parse_cumulative_tokens_valid() {
        let json: serde_json::Value = serde_json::json!({
            "input_tokens": 17934,
            "cached_input_tokens": 9600,
            "output_tokens": 454,
            "reasoning_output_tokens": 233,
            "total_tokens": 18388
        });
        let tokens = parse_cumulative_tokens(&json).unwrap();
        assert_eq!(tokens.input, 17934);
        assert_eq!(tokens.cached_input, 9600);
        assert_eq!(tokens.output, 454);
    }

    #[test]
    fn test_parse_cumulative_tokens_null() {
        let json = serde_json::Value::Null;
        assert!(parse_cumulative_tokens(&json).is_none());
    }

    #[test]
    fn test_parse_cumulative_tokens_rejects_empty_object_but_accepts_explicit_zero() {
        assert!(parse_cumulative_tokens(&serde_json::json!({})).is_none());

        let tokens = parse_cumulative_tokens(&serde_json::json!({ "input_tokens": 0 }))
            .expect("an explicit zero is valid usage");
        assert_eq!(tokens.input, 0);
        assert_eq!(tokens.cached_input, 0);
        assert_eq!(tokens.output, 0);
    }

    #[test]
    fn test_parse_cumulative_tokens_alt_field_names() {
        // 某些版本可能使用 cache_read_input_tokens 而非 cached_input_tokens
        let json: serde_json::Value = serde_json::json!({
            "input_tokens": 1000,
            "cache_read_input_tokens": 500,
            "output_tokens": 200
        });
        let tokens = parse_cumulative_tokens(&json).unwrap();
        assert_eq!(tokens.cached_input, 500);
    }

    #[test]
    fn test_collect_codex_session_files_nonexistent() {
        let temp = tempdir().expect("create isolated session root");
        let files = collect_codex_session_files(&temp.path().join("missing"));
        assert!(files.is_empty());
    }

    #[test]
    #[serial_test::serial]
    fn test_thread_spawn_parent_strips_replay_and_keeps_live_usage() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        let child = rollout_path(temp.path(), CHILD_A_ID);
        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(1_000, 900, 100, "2026-07-10T03:00:01Z"),
                turn_context_at("2026-07-10T03:00:10Z"),
            ],
        );
        write_jsonl(
            &child,
            &[
                session_meta_at(CHILD_A_ID, None, Some(PARENT_ID), "2026-07-10T03:00:05Z"),
                turn_context(),
                token_count_at(1_000, 900, 100, "2026-07-10T03:00:06Z"),
                token_count_at(1_300, 1_050, 150, "2026-07-10T03:00:07Z"),
            ],
        );

        let result = sync_test_file(&db, &child, &[&parent, &child])?;
        assert_eq!(
            (result.imported, result.skipped, result.deferred),
            (1, 1, false)
        );

        let conn = lock_conn!(db.conn);
        let usage: (i64, i64, i64) = conn.query_row(
            "SELECT input_tokens, cache_read_tokens, output_tokens
             FROM proxy_request_logs WHERE request_id = ?1",
            [format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{CHILD_A_ID}:2")],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(usage, (300, 150, 50));
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_poisoned_replay_cache_does_not_deadlock_parented_sync() -> Result<(), AppError> {
        clear_codex_replay_caches();
        // 模拟持锁断言失败把缓存锁弄中毒。
        let _ = std::thread::spawn(|| {
            let _guard = replay_caches().lock().unwrap();
            panic!("poison the replay cache");
        })
        .join();
        assert!(replay_caches().is_poisoned());

        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        let child = rollout_path(temp.path(), CHILD_A_ID);
        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(1_000, 900, 100, "2026-07-10T03:00:01Z"),
                turn_context_at("2026-07-10T03:00:10Z"),
            ],
        );
        write_jsonl(
            &child,
            &[
                session_meta_at(CHILD_A_ID, None, Some(PARENT_ID), "2026-07-10T03:00:05Z"),
                turn_context(),
                token_count_at(1_000, 900, 100, "2026-07-10T03:00:06Z"),
                token_count_at(1_300, 1_050, 150, "2026-07-10T03:00:07Z"),
            ],
        );

        // 放到子线程里跑：一旦回归成自锁，测试按超时失败而不是挂住整个测试进程。
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = sync_test_file(&db, &child, &[&parent, &child])
                .map(|result| (result.imported, result.skipped, result.deferred));
            let _ = tx.send(result);
            drop(temp);
        });
        let result = rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("parented sync deadlocked on a poisoned replay cache")?;
        assert_eq!(result, (1, 1, false));

        clear_codex_replay_caches();
        assert!(!replay_caches().is_poisoned());
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_filtered_parent_events_use_subsequence_prefix_alignment() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        let child = rollout_path(temp.path(), CHILD_A_ID);
        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
                token_count_at(200, 100, 20, "2026-07-10T03:00:02Z"),
                token_count_at(300, 150, 30, "2026-07-10T03:00:03Z"),
                turn_context_at("2026-07-10T03:00:10Z"),
            ],
        );
        write_jsonl(
            &child,
            &[
                session_meta_at(CHILD_A_ID, Some(PARENT_ID), None, "2026-07-10T03:00:05Z"),
                token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
                token_count_at(300, 150, 30, "2026-07-10T03:00:07Z"),
                token_count_at(450, 220, 45, "2026-07-10T03:00:08Z"),
            ],
        );

        let result = sync_test_file(&db, &child, &[&parent, &child])?;
        assert_eq!((result.imported, result.skipped), (1, 2));
        Ok(())
    }

    /// 文件系统给不出稳定文件标识时，父时间线按设计不进缓存，
    /// 这类环境只校验结果、不校验缓存复用。
    fn parent_cache_supported(path: &Path) -> bool {
        let supported = ParentFileStamp::from_file(&fs::File::open(path).unwrap()).is_some();
        if !supported {
            eprintln!(
                "no file identity for {}; skipping parent cache assertions",
                path.display()
            );
        }
        supported
    }

    #[test]
    #[serial_test::serial]
    fn test_parent_rollout_is_cached_once_across_fork_cutoffs() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
                token_count_at(200, 100, 20, "2026-07-10T03:00:10Z"),
                turn_context_at("2026-07-10T03:00:20Z"),
            ],
        );

        let early = "2026-07-10T03:00:05Z".parse::<DateTime<Utc>>().unwrap();
        let late = "2026-07-10T03:00:15Z".parse::<DateTime<Utc>>().unwrap();
        assert_eq!(parent_signatures_before(&parent, early).unwrap().len(), 1);
        let first_timeline = parent_cache_supported(&parent).then(|| {
            Arc::clone(&replay_caches().lock().unwrap().parent_timelines[&parent].timeline)
        });
        assert_eq!(parent_signatures_before(&parent, late).unwrap().len(), 2);

        let caches = replay_caches().lock().unwrap();
        match first_timeline {
            Some(first_timeline) => {
                assert_eq!(caches.parent_timelines.len(), 1);
                assert!(Arc::ptr_eq(
                    &first_timeline,
                    &caches.parent_timelines[&parent].timeline
                ));
            }
            None => assert!(caches.parent_timelines.is_empty()),
        }
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_parent_rollout_cache_invalidates_after_append() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        let cutoff = "2026-07-10T03:00:15Z".parse::<DateTime<Utc>>().unwrap();
        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
                turn_context_at("2026-07-10T03:00:20Z"),
            ],
        );
        assert_eq!(parent_signatures_before(&parent, cutoff).unwrap().len(), 1);

        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
                token_count_at(200, 100, 20, "2026-07-10T03:00:10Z"),
                turn_context_at("2026-07-10T03:00:20Z"),
            ],
        );
        assert_eq!(parent_signatures_before(&parent, cutoff).unwrap().len(), 2);

        let expected_entries = usize::from(parent_cache_supported(&parent));
        assert_eq!(
            replay_caches().lock().unwrap().parent_timelines.len(),
            expected_entries
        );
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_parent_rollout_content_error_cache_preserves_open_errors() {
        clear_codex_replay_caches();
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        let cutoff = "2026-07-10T03:00:05Z".parse::<DateTime<Utc>>().unwrap();
        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_without_timestamp(100, 50, 10),
                turn_context_at("2026-07-10T03:00:20Z"),
            ],
        );

        let first_error = parent_signatures_before(&parent, cutoff).unwrap_err();
        assert_eq!(first_error, ParentLookupError::MalformedTimeline);
        let cached_timeline =
            || Arc::clone(&replay_caches().lock().unwrap().parent_timelines[&parent].timeline);
        let first_timeline = parent_cache_supported(&parent).then(cached_timeline);

        let second_error = parent_signatures_before(&parent, cutoff).unwrap_err();
        assert_eq!(second_error, first_error);
        if let Some(first_timeline) = first_timeline {
            assert!(Arc::ptr_eq(&first_timeline, &cached_timeline()));
        }

        fs::remove_file(&parent).unwrap();
        let open_error = parent_signatures_before(&parent, cutoff).unwrap_err();
        assert_eq!(open_error, ParentLookupError::IoFailure);
    }

    #[test]
    #[serial_test::serial]
    fn test_parent_rollout_nanosecond_cutoffs_are_exact() {
        clear_codex_replay_caches();
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:00.000000500Z"),
                turn_context_at("2026-07-10T03:00:00.000000900Z"),
            ],
        );

        let before = "2026-07-10T03:00:00.000000300Z"
            .parse::<DateTime<Utc>>()
            .unwrap();
        let after = "2026-07-10T03:00:00.000000700Z"
            .parse::<DateTime<Utc>>()
            .unwrap();
        assert!(parent_signatures_before(&parent, before)
            .unwrap()
            .is_empty());
        assert_eq!(parent_signatures_before(&parent, after).unwrap().len(), 1);
        let expected_entries = usize::from(parent_cache_supported(&parent));
        assert_eq!(
            replay_caches().lock().unwrap().parent_timelines.len(),
            expected_entries
        );
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn test_parent_file_stamp_distinguishes_same_size_same_mtime_files() {
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        let replacement = temp.path().join("replacement.jsonl");
        let values = [session_meta(PARENT_ID), token_count(100, 50, 10)];
        write_jsonl(&parent, &values);
        write_jsonl(&replacement, &values);
        if !parent_cache_supported(&parent) {
            return;
        }
        let original_file = fs::File::open(&parent).unwrap();
        let original_metadata = original_file.metadata().unwrap();
        let replacement_file = fs::OpenOptions::new()
            .write(true)
            .open(&replacement)
            .unwrap();
        replacement_file
            .set_times(fs::FileTimes::new().set_modified(original_metadata.modified().unwrap()))
            .unwrap();
        let original_stamp = ParentFileStamp::from_file(&original_file).unwrap();
        let replacement_stamp = ParentFileStamp::from_file(&replacement_file).unwrap();
        assert_eq!(
            (original_stamp.size, original_stamp.modified_nanos),
            (replacement_stamp.size, replacement_stamp.modified_nanos)
        );
        assert_ne!(original_stamp, replacement_stamp);
    }

    #[test]
    #[serial_test::serial]
    fn test_empty_fork_imports_no_parent_usage() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        let child = rollout_path(temp.path(), CHILD_A_ID);
        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
                token_count_at(200, 100, 20, "2026-07-10T03:00:02Z"),
                turn_context_at("2026-07-10T03:00:10Z"),
            ],
        );
        write_jsonl(
            &child,
            &[
                session_meta_at(CHILD_A_ID, Some(PARENT_ID), None, "2026-07-10T03:00:05Z"),
                token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
                token_count_at(200, 100, 20, "2026-07-10T03:00:07Z"),
                serde_json::json!({
                    "timestamp": "2026-07-10T03:00:08Z",
                    "type": "event_msg",
                    "payload": { "type": "thread_settings_applied" }
                }),
            ],
        );

        let result = sync_test_file(&db, &child, &[&parent, &child])?;
        assert_eq!(
            (result.imported, result.skipped, result.deferred),
            (0, 2, false)
        );
        let conn = lock_conn!(db.conn);
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'codex_session'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 0);
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_conflicting_explicit_parents_are_deferred() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let child = rollout_path(temp.path(), CHILD_A_ID);
        write_jsonl(
            &child,
            &[
                session_meta_at(
                    CHILD_A_ID,
                    Some(PARENT_ID),
                    Some(CHILD_B_ID),
                    "2026-07-10T03:00:05Z",
                ),
                token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
            ],
        );

        let result = sync_test_file(&db, &child, &[&child])?;
        assert!(result.deferred);
        assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_parent_future_signature_cannot_extend_replay_prefix() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        let child = rollout_path(temp.path(), CHILD_A_ID);
        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
                token_count_at(200, 100, 20, "2026-07-10T03:00:06Z"),
            ],
        );
        write_jsonl(
            &child,
            &[
                session_meta_at(CHILD_A_ID, Some(PARENT_ID), None, "2026-07-10T03:00:05Z"),
                token_count_at(200, 100, 20, "2026-07-10T03:00:07Z"),
            ],
        );

        let result = sync_test_file(&db, &child, &[&parent, &child])?;
        assert_eq!(
            (result.imported, result.skipped, result.deferred),
            (1, 0, false)
        );
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_missing_parent_is_deferred_and_recovered_without_child_change() -> Result<(), AppError>
    {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let parent = rollout_path(temp.path(), PARENT_ID);
        let child = rollout_path(temp.path(), CHILD_A_ID);
        write_jsonl(
            &child,
            &[
                session_meta_at(CHILD_A_ID, None, Some(PARENT_ID), "2026-07-10T03:00:05Z"),
                token_count_at(900, 400, 90, "2026-07-10T03:00:06Z"),
            ],
        );

        let deferred = sync_test_file(&db, &child, &[&child])?;
        assert!(deferred.deferred);
        assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));

        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
                turn_context_at("2026-07-10T03:00:10Z"),
            ],
        );
        let recovered = sync_test_file(&db, &child, &[&parent, &child])?;
        assert_eq!((recovered.imported, recovered.deferred), (1, false));
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_billable_file_without_meta_is_deferred_without_cursor() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let child = rollout_path(temp.path(), CHILD_A_ID);
        write_jsonl(&child, &[turn_context(), token_count(100, 50, 10)]);

        let result = sync_test_file(&db, &child, &[&child])?;
        assert!(result.deferred);
        assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));

        std::thread::sleep(std::time::Duration::from_millis(2));
        write_jsonl(
            &child,
            &[
                turn_context(),
                token_count(100, 50, 10),
                session_meta_at(CHILD_A_ID, None, None, "2026-07-10T03:00:03Z"),
            ],
        );
        let recovered = sync_test_file(&db, &child, &[&child])?;
        assert_eq!((recovered.imported, recovered.deferred), (1, false));
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_non_billable_file_without_meta_advances_cursor() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let child = rollout_path(temp.path(), CHILD_A_ID);
        write_jsonl(
            &child,
            &[
                turn_context(),
                token_count_at(0, 0, 0, "2026-07-10T03:00:02Z"),
            ],
        );

        let result = sync_test_file(&db, &child, &[&child])?;
        assert!(!result.deferred);
        assert_eq!(get_sync_state(&db, &child.to_string_lossy())?.1, 2);
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_subagents_use_filename_thread_ids() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let child_a = rollout_path(temp.path(), CHILD_A_ID);
        let child_b = rollout_path(temp.path(), CHILD_B_ID);
        write_jsonl(
            &child_a,
            &[
                session_meta(CHILD_A_ID),
                turn_context(),
                token_count(100, 50, 10),
            ],
        );
        write_jsonl(
            &child_b,
            &[
                session_meta(CHILD_B_ID),
                turn_context(),
                token_count(200, 100, 20),
            ],
        );

        assert_eq!(
            sync_test_file(&db, &child_a, &[&child_a, &child_b])?.imported,
            1
        );
        assert_eq!(
            sync_test_file(&db, &child_b, &[&child_a, &child_b])?.imported,
            1
        );

        let conn = lock_conn!(db.conn);
        let request_ids = conn
            .prepare(
                "SELECT request_id FROM proxy_request_logs
                 WHERE data_source = 'codex_session' ORDER BY request_id",
            )?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(
            request_ids,
            vec![
                format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{CHILD_A_ID}:1"),
                format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{CHILD_B_ID}:1")
            ]
        );
        Ok(())
    }

    #[test]
    fn test_archived_log_inherits_cursor_and_only_imports_appended_usage() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let sessions = temp.path().join("sessions");
        let archived = temp.path().join("archived_sessions");
        fs::create_dir_all(&sessions).unwrap();
        fs::create_dir_all(&archived).unwrap();
        let source = rollout_path(&sessions, PARENT_ID);
        let archived_file = rollout_path(&archived, PARENT_ID);
        write_jsonl(
            &archived_file,
            &[
                session_meta(PARENT_ID),
                turn_context(),
                token_count(100, 50, 10),
                token_count(200, 100, 20),
            ],
        );

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens,
                    total_cost_usd, latency_ms, status_code, session_id,
                    created_at, data_source
                ) VALUES ('codex_session:parent:2', '_codex_session', 'codex',
                          'gpt-5.6-sol', 'gpt-5.6-sol', 999, 99, 0, '0', 0,
                          200, 'parent', 1, 'codex_session')",
                [],
            )?;
        }
        let source_path = source.to_string_lossy().to_string();
        update_sync_state(&db, &source_path, 1, 3)?;

        assert_eq!(
            sync_test_file(&db, &archived_file, &[&archived_file])?.imported,
            1
        );
        assert_eq!(
            sync_test_file(&db, &archived_file, &[&archived_file])?.imported,
            0
        );

        let conn = lock_conn!(db.conn);
        let old_row_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs
             WHERE request_id = 'codex_session:parent:2'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(old_row_count, 1);
        let usage: (i64, i64, i64) = conn.query_row(
            "SELECT input_tokens, cache_read_tokens, output_tokens
             FROM proxy_request_logs
             WHERE request_id = ?1",
            [format!("{CODEX_THREAD_REQUEST_ID_PREFIX}:{PARENT_ID}:2")],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(usage, (100, 50, 10));
        drop(conn);
        assert_eq!(get_sync_state(&db, &archived_file.to_string_lossy())?.1, 4);

        Ok(())
    }

    #[test]
    fn test_insert_codex_session_skips_matching_proxy_log() -> Result<(), AppError> {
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
                    "codex-proxy",
                    "openai",
                    "codex",
                    "gpt-5.4",
                    "gpt-5.4",
                    10,
                    2,
                    1,
                    7,
                    "0.01",
                    100,
                    200,
                    1000,
                    "proxy"
                ],
            )?;
        }

        let delta = DeltaTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 10,
            cached_input: 1,
            output: 2,
        };
        let mut suspected_duplicates = 0;
        let inserted = insert_codex_session_entry(
            &db,
            "codex-session-dup",
            &delta,
            "gpt-5.4",
            Some("session-1"),
            Some("1970-01-01T00:16:45Z"),
            &mut suspected_duplicates,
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
    fn test_codex_session_duplicate_is_observed_but_still_inserted() -> Result<(), AppError> {
        let db = Database::memory()?;
        let delta = DeltaTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 10,
            cached_input: 1,
            output: 2,
        };
        let mut suspected_duplicates = 0;
        assert!(insert_codex_session_entry(
            &db,
            "codex-session-a",
            &delta,
            "gpt-5.4",
            Some("session-a"),
            Some("1970-01-01T00:16:40Z"),
            &mut suspected_duplicates,
        )?);
        assert!(insert_codex_session_entry(
            &db,
            "codex-session-b",
            &delta,
            "gpt-5.4",
            Some("session-b"),
            Some("1970-01-01T00:16:45Z"),
            &mut suspected_duplicates,
        )?);
        assert_eq!(suspected_duplicates, 1);

        let conn = lock_conn!(db.conn);
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'codex_session'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 2);
        Ok(())
    }

    #[test]
    fn reset_codex_usage_only_removes_codex_rows_and_structural_cursors() -> Result<(), AppError> {
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let wide_dir = temp.path();
        let current_codex = rollout_path(&wide_dir.join("sessions"), CHILD_A_ID);
        let legacy_codex =
            format!("C:\\old-codex\\archived_sessions\\rollout-old-{CHILD_B_ID}.jsonl");
        let gemini_cursor = wide_dir.join("gemini/sessions/session-123.json");
        let claude_cursor = wide_dir.join(format!("projects/rollout-{PARENT_ID}.jsonl"));

        {
            let conn = lock_conn!(db.conn);
            conn.execute_batch(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, input_tokens,
                    output_tokens, cache_read_tokens, latency_ms, status_code,
                    created_at, data_source
                 ) VALUES
                    ('codex-row', '_codex_session', 'codex', 'gpt', 1, 1, 0, 0, 200, 1, 'codex_session'),
                    ('gemini-row', '_gemini_session', 'gemini', 'gemini', 1, 1, 0, 0, 200, 1, 'gemini_session');
                 INSERT INTO usage_daily_rollups (date, app_type, provider_id, model)
                 VALUES
                    ('2026-07-10', 'codex', '_codex_session', 'gpt'),
                    ('2026-07-10', 'gemini', '_gemini_session', 'gemini');",
            )?;
            for path in [
                current_codex.to_string_lossy().to_string(),
                legacy_codex,
                gemini_cursor.to_string_lossy().to_string(),
                claude_cursor.to_string_lossy().to_string(),
            ] {
                conn.execute(
                    "INSERT INTO session_log_sync
                     (file_path, last_modified, last_line_offset, last_synced_at)
                     VALUES (?1, 1, 1, 1)",
                    [path],
                )?;
            }

            reset_codex_usage_on_conn(&conn, wide_dir)?;
            let codex_rows: i64 = conn.query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'codex_session'",
                [],
                |row| row.get(0),
            )?;
            let gemini_rows: i64 = conn.query_row(
                "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'gemini_session'",
                [],
                |row| row.get(0),
            )?;
            let codex_rollups: i64 = conn.query_row(
                "SELECT COUNT(*) FROM usage_daily_rollups WHERE provider_id = '_codex_session'",
                [],
                |row| row.get(0),
            )?;
            let remaining_cursors: i64 =
                conn.query_row("SELECT COUNT(*) FROM session_log_sync", [], |row| {
                    row.get(0)
                })?;
            assert_eq!((codex_rows, gemini_rows, codex_rollups), (0, 1, 0));
            assert_eq!(remaining_cursors, 2);
        }
        Ok(())
    }

    fn parent_behind_files(dir: &Path) -> (PathBuf, PathBuf) {
        let parent = rollout_path(dir, PARENT_ID);
        let child = rollout_path(dir, CHILD_A_ID);
        write_jsonl(
            &parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
            ],
        );
        write_jsonl(
            &child,
            &[
                session_meta_at(CHILD_A_ID, Some(PARENT_ID), None, "2026-07-10T03:00:05Z"),
                token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
                token_count_at(250, 80, 30, "2026-07-10T03:00:07Z"),
            ],
        );
        (parent, child)
    }

    fn catch_up_parent(parent: &Path) {
        write_jsonl(
            parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
                turn_context_at("2026-07-10T03:00:10Z"),
            ],
        );
    }

    fn grow_parent_still_behind(parent: &Path) {
        write_jsonl(
            parent,
            &[
                session_meta(PARENT_ID),
                token_count_at(100, 50, 10, "2026-07-10T03:00:01Z"),
                token_count_at(150, 60, 15, "2026-07-10T03:00:02Z"),
            ],
        );
    }

    fn usage_count(db: &Database) -> Result<i64, AppError> {
        let conn = lock_conn!(db.conn);
        conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE data_source = 'codex_session'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| AppError::Database(e.to_string()))
    }

    fn per_file_warn_count(logs: &[RecordedSyncLog]) -> usize {
        logs.iter()
            .filter(|log| matches!(log, RecordedSyncLog::PerFileWarn { .. }))
            .count()
    }

    fn sync_info_count(logs: &[RecordedSyncLog]) -> usize {
        logs.iter()
            .filter(|log| matches!(log, RecordedSyncLog::SyncInfo { .. }))
            .count()
    }

    fn aggregate_debug_count(logs: &[RecordedSyncLog]) -> usize {
        logs.iter()
            .filter(|log| matches!(log, RecordedSyncLog::AggregateDebug { .. }))
            .count()
    }

    fn logs_contain_sensitive_text(logs: &[RecordedSyncLog]) -> bool {
        let rendered = format!("{logs:?}");
        rendered.contains("rollout-")
            || rendered.contains(PARENT_ID)
            || rendered.contains(CHILD_A_ID)
            || rendered.contains("/Users/")
            || rendered.contains("C:\\")
            || rendered.contains(".jsonl")
    }

    #[test]
    fn test_expected_deferred_emission_policy_is_silent() {
        for reason in [
            PendingReason::MissingParent,
            PendingReason::ParentTimelineNotCaughtUp,
            PendingReason::StableForkGap,
        ] {
            assert_eq!(
                decide_per_file_diagnostic(reason, false),
                PerFileDiagnostic::Silent
            );
            assert_eq!(
                decide_per_file_diagnostic(reason, true),
                PerFileDiagnostic::Silent
            );
        }
        assert_eq!(
            decide_per_file_diagnostic(PendingReason::InvariantViolation, false),
            PerFileDiagnostic::Warn
        );
        assert_eq!(
            decide_per_file_diagnostic(PendingReason::InvariantViolation, true),
            PerFileDiagnostic::Silent
        );
        assert_eq!(
            decide_per_file_diagnostic(PendingReason::MalformedTimeline, false),
            PerFileDiagnostic::Warn
        );
        assert_eq!(
            decide_per_file_diagnostic(PendingReason::DatabaseFailure, false),
            PerFileDiagnostic::Error
        );
        assert!(!should_emit_sync_info(0));
        assert!(should_emit_sync_info(1));
        assert!(expected_deferred_debug_line(ExpectedDeferredCounts::default()).is_none());
        let line = expected_deferred_debug_line(ExpectedDeferredCounts {
            missing_parent: 1,
            catching_up: 2,
            stable_gap: 3,
        })
        .expect("debug aggregate");
        assert_eq!(
            line,
            "[CODEX-SYNC] deferred missing_parent=1 catching_up=2 stable_gap=3 total=6"
        );
        assert!(!line.contains("rollout-"));
        assert!(!line.contains('/'));
    }

    #[test]
    #[serial_test::serial]
    fn test_debug_aggregate_emits_at_most_one_line_per_pass() {
        clear_codex_replay_caches();
        let result = SessionSyncResult {
            imported: 0,
            skipped: 0,
            files_scanned: 4,
            suspected_duplicates: 0,
            deferred_files: 6,
            errors: vec![],
        };
        let counts = ExpectedDeferredCounts {
            missing_parent: 1,
            catching_up: 2,
            stable_gap: 3,
        };
        for _ in 0..120 {
            emit_codex_sync_logs_with(&result, counts, true);
        }
        let logs = recorded_sync_logs();
        assert_eq!(aggregate_debug_count(&logs), 120);
        assert_eq!(per_file_warn_count(&logs), 0);
        assert_eq!(sync_info_count(&logs), 0);
        assert!(!logs_contain_sensitive_text(&logs));
    }

    #[test]
    #[serial_test::serial]
    fn test_unchanged_fork_gap_stays_silent_across_120_passes() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let sessions = temp.path().join(".codex/sessions/2026/07/10");
        fs::create_dir_all(&sessions).unwrap();
        let (parent, child) = parent_behind_files(&sessions);
        let _home = TestHomeGuard::set(temp.path());
        let _ = sync_test_file(&db, &parent, &[&parent, &child])?;
        let _ = take_recorded_sync_logs();

        for _ in 0..120 {
            let result = sync_codex_usage(&db)?;
            assert_eq!(result.imported, 0);
            assert!(result.deferred_files >= 1);
        }

        let logs = recorded_sync_logs();
        assert_eq!(per_file_warn_count(&logs), 0);
        assert_eq!(sync_info_count(&logs), 0);
        assert_eq!(parent_signature_lookup_count(), 1);
        assert_eq!(
            pending_reason_for(&child),
            Some(PendingReason::StableForkGap)
        );
        assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));
        assert_eq!(usage_count(&db)?, 1);
        let conn = lock_conn!(db.conn);
        let child_rows: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id LIKE ?1",
            [format!("%{CHILD_A_ID}%")],
            |row| row.get(0),
        )?;
        drop(conn);
        assert_eq!(child_rows, 0);
        assert!(!logs_contain_sensitive_text(&logs));
        assert!(parent.exists());
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_parent_catch_up_recovers_child_usage_exactly_once() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let incremental = Database::memory()?;
        let rebuild = Database::memory()?;
        let temp = tempdir().unwrap();
        let (parent, child) = parent_behind_files(temp.path());

        let deferred = sync_test_file(&incremental, &child, &[&parent, &child])?;
        assert!(deferred.deferred);
        assert_eq!(deferred.imported, 0);
        assert_eq!(
            get_sync_state(&incremental, &child.to_string_lossy())?,
            (0, 0)
        );

        catch_up_parent(&parent);
        let recovered = sync_test_file(&incremental, &child, &[&parent, &child])?;
        assert_eq!((recovered.imported, recovered.deferred), (1, false));
        let second = sync_test_file(&incremental, &child, &[&parent, &child])?;
        assert_eq!((second.imported, second.deferred), (0, false));
        assert_eq!(usage_count(&incremental)?, 1);

        clear_codex_replay_caches();
        let rebuilt = sync_test_file(&rebuild, &child, &[&parent, &child])?;
        assert_eq!((rebuilt.imported, rebuilt.deferred), (1, false));
        assert_eq!(usage_count(&rebuild)?, usage_count(&incremental)?);
        assert_eq!(per_file_warn_count(&recorded_sync_logs()), 0);
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_stable_gap_skips_reparse_until_fingerprint_changes() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let (parent, child) = parent_behind_files(temp.path());

        let first = sync_test_file(&db, &child, &[&parent, &child])?;
        assert!(first.deferred);
        assert_eq!(parent_signature_lookup_count(), 1);
        let held = sync_test_file(&db, &child, &[&parent, &child])?;
        assert!(held.deferred);
        assert_eq!(
            pending_reason_for(&child),
            Some(PendingReason::StableForkGap)
        );
        assert_eq!(parent_signature_lookup_count(), 1);

        grow_parent_still_behind(&parent);
        let reevaluated = sync_test_file(&db, &child, &[&parent, &child])?;
        assert!(reevaluated.deferred);
        assert_eq!(
            pending_reason_for(&child),
            Some(PendingReason::ParentTimelineNotCaughtUp)
        );
        assert_eq!(parent_signature_lookup_count(), 2);
        assert_eq!(per_file_warn_count(&recorded_sync_logs()), 0);
        assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_true_corruption_warns_once_until_evidence_changes() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let child = rollout_path(temp.path(), CHILD_A_ID);
        write_jsonl(
            &child,
            &[
                session_meta_at(
                    CHILD_A_ID,
                    Some(PARENT_ID),
                    Some(CHILD_B_ID),
                    "2026-07-10T03:00:05Z",
                ),
                token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
            ],
        );

        for _ in 0..8 {
            let result = sync_test_file(&db, &child, &[&child])?;
            assert!(result.deferred);
        }
        assert_eq!(per_file_warn_count(&recorded_sync_logs()), 1);
        assert_eq!(
            pending_reason_for(&child),
            Some(PendingReason::InvariantViolation)
        );

        std::thread::sleep(std::time::Duration::from_millis(2));
        write_jsonl(
            &child,
            &[
                session_meta_at(
                    CHILD_A_ID,
                    Some(PARENT_ID),
                    Some(CHILD_B_ID),
                    "2026-07-10T03:00:05Z",
                ),
                token_count_at(100, 50, 10, "2026-07-10T03:00:06Z"),
                token_count_at(180, 70, 20, "2026-07-10T03:00:07Z"),
            ],
        );
        let changed = sync_test_file(&db, &child, &[&child])?;
        assert!(changed.deferred);
        assert_eq!(per_file_warn_count(&recorded_sync_logs()), 2);
        assert_eq!(get_sync_state(&db, &child.to_string_lossy())?, (0, 0));
        let logs = recorded_sync_logs();
        assert!(!logs_contain_sensitive_text(&logs));
        for log in &logs {
            if let RecordedSyncLog::PerFileWarn {
                fingerprint,
                reason,
            } = log
            {
                assert_eq!(fingerprint.len(), 8);
                assert!(fingerprint.chars().all(|ch| ch.is_ascii_hexdigit()));
                assert_eq!(*reason, PendingReason::InvariantViolation);
            }
        }
        Ok(())
    }

    #[test]
    #[serial_test::serial]
    fn test_restart_first_pass_does_not_restore_expected_warn_storm() -> Result<(), AppError> {
        clear_codex_replay_caches();
        let db = Database::memory()?;
        let temp = tempdir().unwrap();
        let (parent, child) = parent_behind_files(temp.path());

        let first = sync_test_file(&db, &child, &[&parent, &child])?;
        assert!(first.deferred);
        assert_eq!(per_file_warn_count(&recorded_sync_logs()), 0);

        clear_codex_replay_caches();
        let restarted = sync_test_file(&db, &child, &[&parent, &child])?;
        assert!(restarted.deferred);
        assert_eq!(per_file_warn_count(&recorded_sync_logs()), 0);
        assert_eq!(sync_info_count(&recorded_sync_logs()), 0);
        Ok(())
    }

    // ── 模型名归一化测试 ──

    #[test]
    fn test_normalize_codex_model_lowercase() {
        assert_eq!(normalize_codex_model("GLM-4.6"), "glm-4.6");
        assert_eq!(normalize_codex_model("DeepSeek-Chat"), "deepseek-chat");
        assert_eq!(normalize_codex_model("GPT-5.4"), "gpt-5.4");
    }

    #[test]
    fn test_normalize_codex_model_strip_prefix() {
        assert_eq!(normalize_codex_model("openai/gpt-5.4"), "gpt-5.4");
        assert_eq!(
            normalize_codex_model("azure/gpt-5.2-codex"),
            "gpt-5.2-codex"
        );
        assert_eq!(normalize_codex_model("OPENAI/GPT-5.4"), "gpt-5.4");
    }

    #[test]
    fn test_normalize_codex_model_strip_iso_date() {
        assert_eq!(normalize_codex_model("gpt-5.4-2026-03-05"), "gpt-5.4");
        assert_eq!(
            normalize_codex_model("gpt-5.4-pro-2026-03-05"),
            "gpt-5.4-pro"
        );
    }

    #[test]
    fn test_normalize_codex_model_strip_compact_date() {
        assert_eq!(normalize_codex_model("gpt-5.4-20260305"), "gpt-5.4");
        assert_eq!(
            normalize_codex_model("claude-opus-4-6-20260206"),
            "claude-opus-4-6"
        );
    }

    #[test]
    fn test_normalize_codex_model_no_change() {
        assert_eq!(normalize_codex_model("gpt-5.4"), "gpt-5.4");
        assert_eq!(normalize_codex_model("gpt-5.2-codex"), "gpt-5.2-codex");
        assert_eq!(normalize_codex_model("o3"), "o3");
        assert_eq!(normalize_codex_model("deepseek-chat"), "deepseek-chat");
    }

    #[test]
    fn test_normalize_codex_model_combined() {
        // prefix + uppercase + ISO date
        assert_eq!(
            normalize_codex_model("openai/GPT-5.4-2026-03-05"),
            "gpt-5.4"
        );
        // prefix + compact date
        assert_eq!(normalize_codex_model("openai/gpt-5.4-20260305"), "gpt-5.4");
    }

    #[test]
    fn test_cached_clamped_to_input() {
        // cached > input 的异常场景应被 min() 钳制
        let prev = Some(CumulativeTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 100,
            cached_input: 0,
            output: 50,
        });
        let current = CumulativeTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 110,       // delta = 10
            cached_input: 80, // delta = 80（异常：大于 input delta）
            output: 60,
        };
        let delta = compute_delta(&prev, &current);
        // 钳制前：cached_input = 80, input = 10
        assert_eq!(delta.cached_input, 80);
        assert_eq!(delta.input, 10);
        // 实际钳制在调用侧：delta.cached_input.min(delta.input)
        let clamped = delta.cached_input.min(delta.input);
        assert_eq!(clamped, 10);
    }

    /// 真实语料回放验收 harness（仅手动运行，勿在 CI 跑）。
    ///
    /// 把真实 `~/.codex/sessions` 语料在内存库上做一次全量重导，输出计时与
    /// 结果快照。用于性能改动的行为等价验证：改动前后各跑一次，两侧
    /// `CODEX_REPLAY_OUT` 文件必须逐字节相同。
    ///
    /// ```bash
    /// CODEX_REPLAY_OUT=/tmp/replay.tsv \
    ///   cargo test --release replay_real_codex_corpus -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore]
    #[serial_test::serial]
    fn replay_real_codex_corpus() -> Result<(), AppError> {
        let Some(real_home) = dirs::home_dir() else {
            eprintln!("[REPLAY] no home dir, skipping");
            return Ok(());
        };
        let real_sessions = real_home.join(".codex").join("sessions");
        if !real_sessions.is_dir() {
            eprintln!("[REPLAY] {} not found, skipping", real_sessions.display());
            return Ok(());
        }

        // 临时 HOME 里只放一个指向真实语料的只读 symlink，避免测试
        // 触碰真实 ~/.fyagent / ~/.codex 下的任何其他内容。
        let temp = tempfile::tempdir().expect("create temp home");
        fs::create_dir_all(temp.path().join(".codex")).expect("mkdir .codex");
        #[cfg(target_os = "macos")]
        std::os::unix::fs::symlink(&real_sessions, temp.path().join(".codex").join("sessions"))
            .expect("symlink sessions");
        let _test_home_guard = TestHomeGuard::set(temp.path());

        clear_codex_replay_caches();
        // CODEX_REPLAY_DISK=1 时用临时 HOME 下的磁盘库：逐行 autocommit 的
        // 主要成本是磁盘 journal fsync，内存库测不出真实写库开销。
        let db = if std::env::var("CODEX_REPLAY_DISK").is_ok() {
            Database::init()?
        } else {
            Database::memory()?
        };
        let start = std::time::Instant::now();
        let result = sync_codex_usage(&db)?;
        let full_elapsed = start.elapsed();
        eprintln!(
            "[REPLAY] full reimport: imported={} skipped={} suspected_dup={} deferred={} files={} errors={} elapsed={:.2?}",
            result.imported,
            result.skipped,
            result.suspected_duplicates,
            result.deferred_files,
            result.files_scanned,
            result.errors.len(),
            full_elapsed
        );

        let start = std::time::Instant::now();
        let steady = sync_codex_usage(&db)?;
        eprintln!(
            "[REPLAY] steady pass: imported={} deferred={} elapsed={:.2?}",
            steady.imported,
            steady.deferred_files,
            start.elapsed()
        );

        if let Ok(out_path) = std::env::var("CODEX_REPLAY_OUT") {
            use std::io::Write;
            let conn = lock_conn!(db.conn);
            let mut stmt = conn
                .prepare(
                    "SELECT request_id, model, request_model, input_tokens, output_tokens,
                            cache_read_tokens, cache_creation_tokens,
                            input_cost_usd, output_cost_usd, cache_read_cost_usd,
                            cache_creation_cost_usd, total_cost_usd,
                            session_id, provider_id, provider_type, status_code,
                            is_streaming, cost_multiplier, created_at, data_source
                     FROM proxy_request_logs
                     WHERE data_source = 'codex_session'
                     ORDER BY request_id",
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| {
                    let mut fields = Vec::with_capacity(20);
                    for idx in 0..20 {
                        fields.push(match row.get_ref(idx)? {
                            rusqlite::types::ValueRef::Null => "NULL".to_string(),
                            rusqlite::types::ValueRef::Integer(v) => v.to_string(),
                            rusqlite::types::ValueRef::Real(v) => v.to_string(),
                            rusqlite::types::ValueRef::Text(v) => {
                                String::from_utf8_lossy(v).into_owned()
                            }
                            rusqlite::types::ValueRef::Blob(v) => format!("blob:{}", v.len()),
                        });
                    }
                    Ok(fields.join("\t"))
                })
                .map_err(|e| AppError::Database(e.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| AppError::Database(e.to_string()))?;
            let mut out = fs::File::create(&out_path).expect("create replay out file");
            for line in &rows {
                writeln!(out, "{line}").expect("write replay row");
            }
            eprintln!("[REPLAY] wrote {} rows to {out_path}", rows.len());
        }

        Ok(())
    }

    /// 按 Codex 实际写出的键顺序（timestamp、type、payload）拼一行；`json!` 会把键
    /// 按字母排序，行头判断种类靠的是真实顺序
    fn raw_line(timestamp: &str, kind: &str, payload: &str) -> String {
        format!(r#"{{"timestamp":"{timestamp}","type":"{kind}","payload":{payload}}}"#)
    }

    fn raw_item(timestamp: &str, payload: &str) -> String {
        raw_line(timestamp, "response_item", payload)
    }

    fn raw_usage(input: u64, output: u64) -> String {
        format!(
            r#"{{"input_tokens":{input},"cached_input_tokens":0,"output_tokens":{output},"reasoning_output_tokens":0,"total_tokens":{}}}"#,
            input + output
        )
    }

    /// `total` 是累计用量，`last` 是这一次请求的用量
    fn raw_token_count(timestamp: &str, total: (u64, u64), last: (u64, u64)) -> String {
        raw_line(
            timestamp,
            "event_msg",
            &format!(
                r#"{{"type":"token_count","info":{{"total_token_usage":{},"last_token_usage":{}}},"rate_limits":{{"limit_id":"codex"}}}}"#,
                raw_usage(total.0, total.1),
                raw_usage(last.0, last.1)
            ),
        )
    }

    fn parsed_latencies(lines: &[String]) -> Vec<Option<i64>> {
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        fs::write(&file, lines.join("\n") + "\n").unwrap();
        parse_codex_file(&file, Some(PARENT_ID.to_string()))
            .unwrap()
            .token_events
            .iter()
            .filter(|event| event.event_index.is_some())
            .map(|event| event.latency_ms)
            .collect()
    }

    const USER_MESSAGE: &str = r#"{"type":"message","role":"user","content":[]}"#;
    const ASSISTANT_MESSAGE: &str = r#"{"type":"message","role":"assistant","content":[]}"#;
    const REASONING: &str = r#"{"type":"reasoning","summary":[]}"#;
    const TOOL_CALL: &str = r#"{"type":"custom_tool_call","call_id":"c1","name":"shell"}"#;
    const TOOL_OUTPUT: &str = r#"{"type":"custom_tool_call_output","call_id":"c1","output":"ok"}"#;

    #[test]
    fn test_latency_ends_at_usage_record_not_at_delayed_token_count() -> Result<(), AppError> {
        let lines = vec![
            raw_line(
                "2026-10-02T03:00:00.000Z",
                "turn_context",
                r#"{"model":"gpt-5"}"#,
            ),
            raw_item("2026-10-02T03:00:01.000Z", USER_MESSAGE),
            raw_item("2026-10-02T03:00:05.000Z", REASONING),
            raw_item("2026-10-02T03:00:09.000Z", TOOL_CALL),
            // 响应在这里结束；token_count 要等工具跑完才写
            raw_line(
                "2026-10-02T03:00:09.500Z",
                "token_usage_record",
                &format!(r#"{{"turn_id":"t1","usage":{}}}"#, raw_usage(100, 600)),
            ),
            raw_item("2026-10-02T03:00:20.000Z", TOOL_OUTPUT),
            raw_token_count("2026-10-02T03:00:20.001Z", (100, 600), (100, 600)),
            // 第二次请求：用量记录对不上这次请求，不采信，退回 token_count 的时刻
            raw_item("2026-10-02T03:00:25.000Z", REASONING),
            raw_item("2026-10-02T03:00:30.000Z", ASSISTANT_MESSAGE),
            raw_line(
                "2026-10-02T03:00:30.200Z",
                "token_usage_record",
                &format!(r#"{{"turn_id":"other","usage":{}}}"#, raw_usage(1, 999)),
            ),
            raw_token_count("2026-10-02T03:00:30.300Z", (300, 1300), (200, 700)),
        ];

        assert_eq!(parsed_latencies(&lines), vec![Some(8_500), Some(10_299)]);

        // 估出来的耗时要落进库里
        let dir = tempdir().unwrap();
        let file = rollout_path(dir.path(), PARENT_ID);
        let mut contents = session_meta(PARENT_ID).to_string();
        contents.push('\n');
        contents.push_str(&(lines.join("\n") + "\n"));
        fs::write(&file, contents).unwrap();
        let db = Database::memory()?;
        sync_test_file(&db, &file, &[&file])?;
        let conn = lock_conn!(db.conn);
        let mut stmt = conn
            .prepare("SELECT latency_ms FROM proxy_request_logs ORDER BY request_id")
            .unwrap();
        let stored: Vec<i64> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(stored, vec![8_500, 10_299]);
        Ok(())
    }

    #[test]
    fn test_latency_without_usage_record_stops_before_tool_execution() {
        let lines = vec![
            raw_item("2026-08-03T03:00:01.000Z", USER_MESSAGE),
            raw_item("2026-08-03T03:00:06.000Z", TOOL_CALL),
            // 工具跑了 10 秒，token_count 紧跟着工具结果写出
            raw_item("2026-08-03T03:00:16.000Z", TOOL_OUTPUT),
            raw_token_count("2026-08-03T03:00:16.001Z", (100, 600), (100, 600)),
            // 限额刷新时重发的快照不是一次请求，不能把下一次请求的起点往后挪
            raw_token_count("2026-08-03T03:00:17.000Z", (100, 600), (100, 600)),
            raw_item("2026-08-03T03:00:20.000Z", REASONING),
            raw_item("2026-08-03T03:00:22.000Z", ASSISTANT_MESSAGE),
            raw_token_count("2026-08-03T03:00:22.100Z", (300, 1300), (200, 700)),
        ];

        assert_eq!(parsed_latencies(&lines), vec![Some(5_000), Some(6_099)]);
    }

    #[test]
    fn test_latency_ignores_items_written_after_their_token_count() {
        // 2025 年的布局：输出项和工具结果补写在它们那次响应的 token_count 之后
        let lines = vec![
            raw_item("2025-10-30T08:00:01.000Z", USER_MESSAGE),
            raw_token_count("2025-10-30T08:00:08.000Z", (100, 600), (100, 600)),
            raw_item("2025-10-30T08:00:08.000Z", REASONING),
            raw_item("2025-10-30T08:00:08.001Z", TOOL_CALL),
            raw_item("2025-10-30T08:00:08.001Z", TOOL_OUTPUT),
            raw_line(
                "2025-10-30T08:00:08.002Z",
                "turn_context",
                r#"{"model":"gpt-5"}"#,
            ),
            // 用户隔了一分多钟才发下一条消息，这段空闲不算进请求耗时
            raw_item("2025-10-30T08:01:40.000Z", USER_MESSAGE),
            raw_token_count("2025-10-30T08:01:50.000Z", (300, 1300), (200, 700)),
        ];

        assert_eq!(parsed_latencies(&lines), vec![Some(7_000), Some(10_000)]);
    }

    #[test]
    fn test_timing_line_is_classified_from_the_line_head() {
        let long_output = format!(
            r#"{{"type":"function_call_output","call_id":"c1","output":"{}"}}"#,
            "x".repeat(4 * LINE_HEAD_BYTES)
        );
        assert_eq!(
            classify_timing_line(&raw_item("2026-10-02T03:00:00.250Z", &long_output)),
            Some((1_790_910_000_250, TimingLine::ToolOutput))
        );
        // 正文里出现的字样不影响判断：种类只看信封上的 type
        let quoted =
            r#"{"type":"message","role":"user","content":"\"type\":\"token_usage_record\""}"#;
        assert_eq!(
            classify_timing_line(&raw_item("2026-10-02T03:00:00.250Z", quoted)).map(|line| line.1),
            Some(TimingLine::Boundary)
        );
        assert_eq!(
            classify_timing_line(&raw_line(
                "2026-10-02T03:00:00.250Z",
                "event_msg",
                r#"{"type":"task_started"}"#
            ))
            .map(|line| line.1),
            Some(TimingLine::TurnReset)
        );
        assert_eq!(
            classify_timing_line(&raw_line(
                "2026-10-02T03:00:00.250Z",
                "event_msg",
                r#"{"type":"item_completed"}"#
            )),
            None
        );
    }

    #[test]
    fn test_latency_does_not_inherit_the_start_of_an_aborted_request() {
        const DEVELOPER_MESSAGE: &str = r#"{"type":"message","role":"developer","content":[]}"#;
        let lines = vec![
            raw_item("2026-10-02T03:00:01.000Z", USER_MESSAGE),
            // 这次请求出了一段思考就被用户中断，等不到 token_count
            raw_item("2026-10-02T03:00:10.000Z", REASONING),
            raw_line(
                "2026-10-02T03:00:20.000Z",
                "event_msg",
                r#"{"type":"turn_aborted","reason":"interrupted"}"#,
            ),
            raw_line(
                "2026-10-02T03:02:00.000Z",
                "event_msg",
                r#"{"type":"task_started"}"#,
            ),
            raw_item("2026-10-02T03:02:00.010Z", USER_MESSAGE),
            raw_item("2026-10-02T03:02:20.000Z", REASONING),
            raw_item("2026-10-02T03:02:30.000Z", ASSISTANT_MESSAGE),
            raw_token_count("2026-10-02T03:02:30.100Z", (100, 600), (100, 600)),
            // 响应中途插进来的 developer 消息不是新一轮，起点不动
            raw_item("2026-10-02T03:02:35.000Z", REASONING),
            raw_item("2026-10-02T03:02:36.000Z", DEVELOPER_MESSAGE),
            raw_item("2026-10-02T03:02:40.000Z", ASSISTANT_MESSAGE),
            raw_token_count("2026-10-02T03:02:40.200Z", (300, 1300), (200, 700)),
        ];

        assert_eq!(parsed_latencies(&lines), vec![Some(30_090), Some(10_100)]);
    }

    #[test]
    fn test_update_high_water_preserves_reported_flags_on_out_of_order_snapshots() {
        let mut high_water = CumulativeTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 500,
            cached_input: 200,
            output: 100,
        };
        let partial_earlier = CumulativeTokens {
            input_reported: true,
            output_reported: false,
            cache_read_reported: false,
            input: 400,
            cached_input: 0,
            output: 0,
        };
        update_high_water(&mut high_water, &partial_earlier);
        assert!(high_water.input_reported);
        assert!(high_water.output_reported);
        assert!(high_water.cache_read_reported);
        assert_eq!(high_water.input, 500);
        assert_eq!(high_water.cached_input, 200);
        assert_eq!(high_water.output, 100);
    }

    #[test]
    fn test_codex_cost_complete_requires_cache_read_when_cache_price_differs(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
             ) VALUES
                ('codex-tiered', 'codex-tiered', '2.0', '8.0', '0.5', '0'),
                ('codex-flat', 'codex-flat', '2.0', '8.0', '2.0', '0')",
            [],
        )?;
        let mut cache = HashMap::new();
        let mut suspected = 0;
        let unreported_cache = DeltaTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: false,
            input: 1000,
            cached_input: 0,
            output: 100,
        };
        let reported_cache = DeltaTokens {
            input_reported: true,
            output_reported: true,
            cache_read_reported: true,
            input: 1000,
            cached_input: 0,
            output: 100,
        };

        assert!(insert_codex_session_entry_on_conn(
            &conn,
            "codex:tiered-unreported",
            &unreported_cache,
            "codex-tiered",
            Some("s1"),
            Some("2026-10-02T03:00:00Z"),
            None,
            &mut suspected,
            &mut cache,
        )?);
        assert!(insert_codex_session_entry_on_conn(
            &conn,
            "codex:tiered-reported",
            &reported_cache,
            "codex-tiered",
            Some("s1"),
            Some("2026-10-02T03:00:01Z"),
            None,
            &mut suspected,
            &mut cache,
        )?);
        assert!(insert_codex_session_entry_on_conn(
            &conn,
            "codex:flat-unreported",
            &unreported_cache,
            "codex-flat",
            Some("s1"),
            Some("2026-10-02T03:00:02Z"),
            None,
            &mut suspected,
            &mut cache,
        )?);

        let complete = |id: &str| -> bool {
            conn.query_row(
                "SELECT cost_complete FROM proxy_request_logs WHERE request_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert!(!complete("codex:tiered-unreported"));
        assert!(complete("codex:tiered-reported"));
        assert!(complete("codex:flat-unreported"));
        Ok(())
    }

    fn test_parent_file_stamp(modified_nanos: i64, size: u64) -> ParentFileStamp {
        ParentFileStamp {
            modified_nanos,
            size,
            #[cfg(target_os = "macos")]
            device: 1,
            #[cfg(target_os = "macos")]
            inode: 1,
            #[cfg(windows)]
            volume_serial: 1,
            #[cfg(windows)]
            file_id: [0; 16],
        }
    }

    fn test_timeline_with_events(count: usize) -> Arc<ParentTokenTimeline> {
        let mut events = Vec::with_capacity(count);
        for i in 0..count {
            events.push(TimestampedTokenSignature {
                timestamp: DateTime::from_timestamp(1_700_000_000 + i as i64, 0).unwrap(),
                signature: TokenUsageSignature {
                    total: Some(TokenCountersSignature {
                        input: Some(i as u64),
                        cached_input: Some(0),
                        output: Some(1),
                        reasoning_output: None,
                        total: Some(i as u64 + 1),
                    }),
                    last: None,
                },
            });
        }
        events.shrink_to_fit();
        Arc::new(ParentTokenTimeline {
            events,
            max_timestamp: DateTime::from_timestamp(1_700_000_000 + count as i64, 0),
            has_token_without_timestamp: false,
        })
    }

    #[test]
    fn codex_replay_caches_enforce_bounded_capacity() {
        let mut caches = CodexReplayCaches::default();
        let timeline = test_timeline_with_events(0);
        let stamp = test_parent_file_stamp(1, 1);
        for i in 0..(MAX_CACHED_PARENT_TIMELINES + 32) {
            caches.insert_parent_timeline(
                PathBuf::from(format!("parent-{i}.jsonl")),
                stamp,
                Arc::clone(&timeline),
            );
        }
        assert_eq!(caches.parent_timelines.len(), MAX_CACHED_PARENT_TIMELINES);

        // 带非空事件的时间线必须受总字节预算约束，超预算时自动淘汰最旧条目
        let mut weighted_caches = CodexReplayCaches::default();
        for i in 0..40 {
            weighted_caches.insert_parent_timeline(
                PathBuf::from(format!("heavy-parent-{i}.jsonl")),
                stamp,
                test_timeline_with_events(4_000),
            );
            assert!(
                weighted_caches.cached_parent_timeline_bytes <= MAX_CACHED_PARENT_TIMELINE_BYTES,
                "cached bytes {} exceeded budget {}",
                weighted_caches.cached_parent_timeline_bytes,
                MAX_CACHED_PARENT_TIMELINE_BYTES
            );
        }
        assert!(weighted_caches.parent_timelines.len() < 40);

        // 超过单文件事件上限的时间线直接拒绝入缓存，且不破坏既有缓存
        let before_len = weighted_caches.parent_timelines.len();
        weighted_caches.insert_parent_timeline(
            PathBuf::from("oversized-parent.jsonl"),
            stamp,
            test_timeline_with_events(MAX_PARENT_TIMELINE_EVENTS + 1),
        );
        assert_eq!(weighted_caches.parent_timelines.len(), before_len);
        assert!(!weighted_caches
            .parent_timelines
            .contains_key(&PathBuf::from("oversized-parent.jsonl")));

        for i in 0..(MAX_CACHED_REPLAY_PREFIXES + 32) {
            caches.insert_replay_prefix(PathBuf::from(format!("child-{i}.jsonl")), 1, 1, 0);
        }
        assert_eq!(caches.replay_prefixes.len(), MAX_CACHED_REPLAY_PREFIXES);

        let wm = FileWatermark {
            modified_nanos: 1,
            size: 1,
        };
        for i in 0..(MAX_PENDING_ENTRIES + 32) {
            caches.insert_pending(
                PathBuf::from(format!("pending-{i}.jsonl")),
                PendingEntry {
                    child: wm,
                    parent: None,
                    reason: PendingReason::MissingParent,
                    parent_id: None,
                    consecutive_unchanged: 1,
                    last_used: 0,
                },
            );
        }
        assert_eq!(caches.pending.len(), MAX_PENDING_ENTRIES);

        for i in 0..(MAX_EMITTED_FINGERPRINTS + 32) {
            caches.record_emitted_fingerprint(format!("fp-{i}"));
        }
        assert_eq!(caches.emitted_fingerprints.len(), MAX_EMITTED_FINGERPRINTS);
        assert_eq!(
            caches.emitted_fingerprint_order.len(),
            MAX_EMITTED_FINGERPRINTS
        );
    }

    #[test]
    fn parent_signatures_before_rejects_oversized_cutoff_working_set_explicitly() {
        use std::io::Write;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("huge-parent.jsonl");
        let mut file = fs::File::create(&path).expect("create huge parent");
        let cutoff = DateTime::from_timestamp(1_700_050_000, 0).unwrap();
        let ts = "2023-11-14T22:13:20Z"; // 1_700_000_000 <= cutoff
        for i in 0..=(MAX_PARENT_TIMELINE_EVENTS + 4) {
            writeln!(
                file,
                r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{i},"cached_input_tokens":0,"output_tokens":1,"total_tokens":{}}}}}}}}}"#,
                i + 1
            )
            .unwrap();
        }
        drop(file);

        let err = parent_signatures_before(&path, cutoff).expect_err(
            "oversized parent working set must fail explicitly rather than grow unboundedly",
        );
        assert_eq!(err, ParentLookupError::InvariantViolation);
    }
}
