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
mod tests;
