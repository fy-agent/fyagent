//! Grok Build (Grok CLI) 会话用量追踪
//!
//! 从 `~/.grok/{sessions,archived_sessions}/<enc-cwd>/<session-id>/updates.jsonl`
//! 的 `turn_completed` 事件中提取用量，写入 proxy_request_logs，实现官方
//! OAuth 直连态（无代理数据）下的用量统计。
//!
//! ## 数据流
//! ```text
//! updates.jsonl（逐轮 turn_completed） → 沉降窗/接管守卫 → 费用计算 → proxy_request_logs
//! ```
//!
//! ## 事件口径（2026-07-23 单进程双 prompt 实测 + CLI 二进制逆向双重确证）
//! - `sessionUpdate == "turn_completed"` 事件的 usage 是【该 user prompt 一轮
//!   的独立总量】：轮内跨 inference loop 累加（`modelCalls`/`numTurns` = 本轮
//!   loop 数），下一轮从零起算。【不是】进程或会话累计——进程累计走 CLI 内
//!   另一条独立通道（`GetSessionUsage`，"since start or last resume"），不落
//!   updates.jsonl。🔴 勿改回相邻事件差分：那是把每轮总量误当累计快照，会把
//!   第二轮记成两轮之差造成巨量漏记（曾犯，实测单进程双 prompt 证伪）。
//! - 逐事件按面值入账即为正确的逐轮记录；两轮数值完全相同 = 两笔真实用量，
//!   照常都入账。
//! - `reasoningTokens` ⊂ `outputTokens`（totalTokens = input + output，且
//!   costUsdTicks 反推 output 未加计 reasoning），不参与计费。
//! - `costUsdTicks`（1 tick = 1e-10 USD）是 CLI 自报的本轮精确成本，6 个实测
//!   样本与本地定价 grok-4.5-build 2/6/0.30 分毫不差。**有自报且完整时
//!   total_cost 以自报为准**；本地定价负责分项成本与
//!   漂移告警。`costIsPartial` 标记自报为下界：有本地价回退本地全额复算并
//!   抑制漂移告警，无价才保留下界并标为不完整，待有价时回填。
//! - 防接管态双算不用指纹去重：接管态下 CLI 照写 updates.jsonl，但轮事件是
//!   聚合值（多 loop 求和），与代理逐请求行结构性不相等。改用「沉降窗 +
//!   接管活动时间窗守卫」：只导入足够旧的事件（届时接管态的代理行必已
//!   落库），插入前按事件时刻查询附近是否存在代理直录行（见
//!   `has_recent_grokbuild_proxy_activity`）。

use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::proxy::usage::calculator::CostCalculator;
use crate::proxy::usage::parser::TokenUsage;
use crate::services::session_usage::{
    allocate_free_fallback_alias_on_conn, binary_prefix_upper_bound,
    claim_archived_linked_owner_on_conn, clear_reconciled_disputed_stable_ids_on_conn,
    cursor_has_unresolved_warning, extract_grok_owner_exact_model, finish_joint_fallback_group,
    has_unclaimed_legacy_prune_alias_on_conn, hash_length_prefixed, is_dedup_forwarding_alias_row,
    is_generated_fallback_request_id, is_lower_hex_of_len, is_syntactic_generated_fallback_key,
    is_within_legacy_boundary_with_prior_rollup_on_conn, link_migrated_dedup_alias_on_conn,
    list_active_ambiguity_groups_for_target_on_conn, list_group_ambiguity_targets_on_conn,
    list_linked_dedup_aliases_on_conn, list_unclaimed_prune_bound_dedup_on_conn,
    match_exact_live_fallback_group_with_contention, matches_ranked_dedup_key,
    metadata_modified_nanos, parse_dedup_counters, promote_fallback_dedup_to_stable_on_conn,
    promote_prune_bound_to_stable_on_conn, record_disputed_stable_ids_on_conn,
    record_group_ambiguity_on_conn, record_session_usage_dedup_on_conn, resolve_legacy_boundary,
    split_optional_decimal_rank, strip_dedup_counter_suffix,
    try_claim_exact_archived_dedup_on_conn, try_claim_exact_archived_dedup_with_retired_on_conn,
    try_claim_unretired_archived_unknown_on_conn, try_clear_group_ambiguity_on_conn,
    try_consume_legacy_prune_alias_on_conn, try_consume_legacy_prune_alias_with_id_on_conn,
    update_ledger_sync_state_on_conn, update_prune_bound_semantic_on_conn,
    ArchivedFallbackDedupRow, ArchivedLinkedOwner, FallbackGroupItem, GroupAmbiguitySpec,
    JointFallbackOutcome, LegacyPreUpgradeBoundary, PrimaryStableDisposition, SessionSyncResult,
    SyncCursor, DEDUP_FORWARDING_ALIAS_SQL, DEDUP_FORWARDING_TARGET_SQL,
};
use crate::services::sql_helpers::INPUT_TOKEN_SEMANTICS_TOTAL;
use crate::services::usage_stats::{
    find_model_pricing, has_recent_grokbuild_proxy_activity, is_cost_complete, CostEvidence,
};
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

mod discovery;
mod entry;
mod fallback_cache;
mod identity;
mod measurements;
mod migration;
mod provenance;
mod sync;
mod turn_owners;
mod unknown_budget;

use discovery::*;
use entry::*;
use fallback_cache::*;
use identity::*;
use measurements::*;
use migration::*;
use provenance::*;
use sync::*;
use turn_owners::*;
use unknown_budget::*;

const GROK_DATA_SOURCE: &str = "grok_session";
const GROK_AMBIGUITY_SOURCE: &str = "grok_ambiguity";

const GROK_STABLE_KEY_V2_MARKER_SOURCE: &str = "grok_stable_key_v2";
const GROK_STABLE_KEY_MARKER_VERSION: &str = "v3";
const GROK_V2_DUAL_GUARD_SOURCE: &str = "grok_v2_dual_guard";
const GROK_TAKEOVER_SKIP_SOURCE: &str = "grok_takeover_skip";
const GROK_ARCHIVED_UNK_COVERED_SOURCE: &str = "grok_archived_unk_covered";
const GROK_FALLBACK_LINEAGE_SOURCE: &str = "grok_fallback_lineage";
const GROK_OBS_RUN_SIG_SOURCE: &str = "grok_obs_run_sig";

#[derive(Clone, Copy, PartialEq, Eq)]
enum GrokInsertOutcome {
    InsertedNew,
    UpdatedExisting,
    SkippedExisting,
    UnverifiedLegacySkipped,
}

/// 事件沉降窗：只导入早于「现在 − 窗口」的事件。
///
/// 接管态下 CLI 照写 updates.jsonl，同一请求代理已逐请求记账；代理行与
/// 会话事件几乎同时产生，若导入抢在代理行落库前运行，接管守卫会因查不到
/// 代理行而放行，双算永久留存。让事件先「沉降」再导入后，守卫查询必然
/// 能看到已落库的代理行，竞态从源头消除。代价：官方态用量最多延迟约一个
/// 窗口 + 一次后台同步周期（60s）上屏。
// 导入等待独立于公共代理去重窗口，避免官方直连用量等待十分钟。
const SETTLE_WINDOW_SECONDS: i64 = 60;

/// 单个模型的本轮用量（从 `modelUsage` 或顶层 usage 提取，均为逐轮口径）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct GrokCounters {
    input_reported: bool,
    output_reported: bool,
    cache_read_reported: bool,
    input: u64,
    output: u64,
    cached: u64,
    api_ms: u64,
    model_calls: u64,
    /// CLI 自报本轮成本，1 tick = 1e-10 USD；0 = 上游未提供
    cost_ticks: u64,
    /// 上游标记 cost_ticks 只是部分费用（`costIsPartial`）：此时它是下界
    cost_partial: bool,
}

impl GrokCounters {
    fn is_zero(&self) -> bool {
        self.input == 0 && self.output == 0 && self.cached == 0
    }

    fn reported_cost_usd(&self) -> Option<Decimal> {
        (self.cost_ticks > 0)
            .then(|| Decimal::from(self.cost_ticks) / Decimal::from(10_000_000_000u64))
    }
}

/// 一条 `turn_completed` 用量事件
#[derive(Debug)]
struct GrokUsageEvent {
    created_at: i64,
    /// 保留亚秒精度的规范化时间戳（`{secs}.{nanos:09}`），避免同秒多轮在回退键上碰撞。
    raw_timestamp: String,
    prompt_id: String,
    /// 事件级 `costIsPartial`（顶层 usage 上观测到的位置；对本事件全部模型生效）
    cost_is_partial: bool,
    per_model: Vec<(String, GrokCounters)>,
}

/// 同步 Grok Build 使用数据（从 updates.jsonl 会话日志）
pub fn sync_grokbuild_usage(db: &Database) -> Result<SessionSyncResult, AppError> {
    let roots = crate::session_manager::providers::grokbuild::session_roots();
    sync_grokbuild_usage_from_roots(db, &roots)
}

#[cfg(test)]
mod tests;
