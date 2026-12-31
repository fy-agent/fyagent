use super::*;

mod apply_entries;
mod archive_fallback;
mod archive_unknown;
mod assign_slots;
mod correct_unknown;
mod live_fallback;
mod reconcile;
mod remaining_unknown;
mod reserve_unknown;
mod reserve_writes;
mod rollback_turns;
mod scan;
mod stable_owners;
mod upgrade_unknown;

struct GrokWorkItem {
    ev_idx: usize,
    model_idx: usize,
    base_fp: String,
    model: String,
    has_entry_id: bool,
    stable_req_id: Option<String>,
    pos_fallback_id: String,
    pos_semantic_id: String,
    alias_base: String,
    cin: u32,
    cout: u32,
    ccr: u32,
}

enum GrokWorkPlan {
    ExactLiveStable,
    AlreadyArchivedExact,
    SuppressedPlaceholderSkip,
    DuplicateStableOf(usize),
    BindLiveFallback(String),
    BindLiveLinkedOwner(String),
    BindLiveLegacyIdx(String),
    ArchivedFallbackSkip {
        promote_from: Option<String>,
    },
    ArchivedUnderUnknownSkip {
        retire_unk_id: Option<String>,
        origin_budget: Option<(u32, u32, u32)>,
        source_fp: Option<String>,
        request_id: String,
        semantic_id: String,
    },
    ProceedFresh {
        request_id: String,
        semantic_id: String,
    },
    Ambiguous,
}

struct PromptDualGuardEntry {
    fp_stored: String,
    s2_prompt: String,
}
type GrokPromptGuardMap = HashMap<String, Vec<PromptDualGuardEntry>>;

struct GrokLogicalTurn {
    encoded_prompt: Option<String>,
    member_evs: Vec<usize>,
    aggregate: (u32, u32, u32),
}

#[derive(Default)]
struct Resolution {
    unverified_legacy_skipped: u32,
    ambiguous_collision_skipped: u32,
    consumed_legacy_aliases: HashMap<String, u32>,
    claimed_live_fallback_ids: HashSet<String>,
    claimed_dedup_ids: HashSet<String>,
    reserved_unknown_ids: HashSet<String>,
    work_plans: HashMap<usize, GrokWorkPlan>,
    unbound_fresh_ids: HashMap<usize, String>,
    retired_occupied_ids: HashSet<String>,
    reserved_pending_ids: HashSet<String>,
    extra_occupied_by_group: HashMap<(String, String), HashSet<String>>,
    event_has_existing_real_model: HashSet<usize>,
    upgrading_unknown_by_event: HashSet<usize>,
    next_upgrade_group_id: usize,
    upgrading_live_unk_by_group: HashMap<usize, String>,
    upgrade_group_of_wid: HashMap<usize, usize>,
    claimed_unknown_for_upgrade: HashSet<String>,
    matched_idless_turn_by_wid: HashMap<usize, String>,
    non_unique_turn_wids: HashSet<usize>,
    live_fb_cache_by_fp: GrokPartitionedLiveFbCache,
    archived_fb_cache_by_fp: GrokPartitionedArchivedFbCache,
    linked_live_cache_by_fp: GrokPartitionedLinkedLiveCache,
    archived_linked_cache_by_fp: GrokPartitionedArchivedLinkedCache,
    transferred_slot_to_stable_pairs: HashSet<(String, String)>,
    live_id_sets_by_group: HashMap<(String, String), HashSet<String>>,
    existing_dedup_by_fp_model: HashMap<(String, String), HashSet<String>>,
    loaded_ranked_dedup_fps: HashSet<String>,
    probed_exact_prompts_arch_unk: HashMap<String, Option<String>>,
    disputed_escape_bound_by_wid: HashMap<usize, String>,
    events_without_matched_slot_in_2g: HashSet<usize>,
    prompt_has_real_in_db_cache: HashMap<String, bool>,
    final_measurement_by_primary_wid: HashMap<usize, (GrokCounters, bool, bool)>,
    obs_excursions_by_primary_wid: HashMap<usize, (usize, Vec<String>)>,
    covered_arch_fps_by_prompt: HashMap<String, HashSet<String>>,
    logical_fp_counts: HashMap<String, u32>,
    unclaimed_slots_by_fp: HashMap<String, usize>,
    primary_dispositions: HashMap<usize, PrimaryStableDisposition>,
    result: SessionSyncResult,
    dual_guard_by_s2_prompt: GrokPromptGuardMap,
    dual_guard_by_s1_prompt: GrokPromptGuardMap,
}

fn clamp(v: u64) -> u32 {
    v.min(u32::MAX as u64) as u32
}

struct Scan<'a> {
    tx: &'a rusqlite::Connection,
    session_id: &'a str,
    file_path_str: &'a str,
    events: &'a [GrokUsageEvent],
    idless_alias_counts: HashMap<String, u32>,
    event_aggregates: Vec<(u32, u32, u32)>,
    event_base_fps: Vec<String>,
    event_hashes: Vec<String>,
    event_takeover: Vec<bool>,
    work_items: Vec<GrokWorkItem>,
    work_id_by_pos: HashMap<(usize, usize), usize>,
    work_ids_by_event: HashMap<usize, Vec<usize>>,
    groups_by_fp_model: BTreeMap<(String, String), Vec<usize>>,
    events_by_fp: BTreeMap<String, Vec<usize>>,
    encoded_prompt_by_event: Vec<Option<String>>,
    events_by_encoded_prompt: HashMap<String, Vec<usize>>,
    all_candidate_prompt_fps: HashMap<String, HashSet<String>>,
    settled_count: usize,
    deferred: bool,
    disputed_escape_ids: HashSet<String>,
}

/// 同步单个 updates.jsonl 文件。游标来自调用方批量预取。
pub(super) fn sync_single_grok_file(
    db: &Database,
    file_path: &Path,
    cursors: &std::collections::HashMap<String, SyncCursor>,
) -> Result<SessionSyncResult, AppError> {
    let file_path_str = file_path.to_string_lossy().to_string();

    // 单句柄打开后再检查元数据并按硬上限读取，避免 stat-then-read TOCTOU。
    let file =
        fs::File::open(file_path).map_err(|e| AppError::Config(format!("无法打开文件: {e}")))?;
    let metadata = file
        .metadata()
        .map_err(|e| AppError::Config(format!("无法读取文件元数据: {e}")))?;
    let file_modified = metadata_modified_nanos(&metadata);

    // 会话 ID = 会话目录名（与 summary.json 的 info.id 一致）。提前解析以便超限或未变快速路径
    // 也能找回迁往 archived_sessions 前的游标并持续暴露未核验升级前历史。
    let session_id = file_path
        .parent()
        .and_then(|dir| dir.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();

    let exact_cursor = cursors.get(&file_path_str);
    let last_modified = exact_cursor.map_or(0, |c| c.last_modified);
    let (legacy_boundary, has_persisted_warning, sibling_cursor_paths) =
        resolve_grok_session_boundary(cursors, &file_path_str, &session_id);
    let prior_has_group_ambiguity = {
        let conn = lock_conn!(db.conn);
        let marker: Option<String> = conn
            .prepare_cached(
                "SELECT semantic_id FROM session_usage_dedup
                 WHERE data_source = ?1 AND request_id = ?2",
            )?
            .query_row(
                rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, &session_id],
                |r| r.get(0),
            )
            .ok();
        let needs_key_migration = match marker.as_deref() {
            Some(v) if v == GROK_STABLE_KEY_MARKER_VERSION => false,
            Some(_) => true,
            None => {
                let sid_prefix = format!("grok_session:{session_id}:");
                let sid_upper = binary_prefix_upper_bound(&sid_prefix);
                let has_rows: bool = conn
                    .prepare_cached(
                        "SELECT EXISTS(
                             SELECT 1 FROM proxy_request_logs
                             WHERE data_source = 'grok_session' AND request_id >= ?1 AND request_id < ?2
                         ) OR EXISTS(
                             SELECT 1 FROM session_usage_dedup
                             WHERE data_source = 'grok_session' AND request_id >= ?1 AND request_id < ?2
                         )",
                    )
                    .and_then(|mut s| {
                        s.query_row(rusqlite::params![&sid_prefix, &sid_upper], |r| r.get(0))
                    })
                    .map_err(|e| AppError::Database(format!("检查 Grok 待迁移历史会话记录失败: {e}")))?;
                has_rows
            }
        };
        if needs_key_migration {
            let tx = conn
                .unchecked_transaction()
                .map_err(|e| AppError::Database(format!("启动 Grok 静默键升级事务失败: {e}")))?;
            normalize_unescaped_colon_grok_stable_rows_on_conn(&tx, &session_id, &file_path_str)?;
            tx.commit()
                .map_err(|e| AppError::Database(format!("提交 Grok 静默键升级事务失败: {e}")))?;
        }
        grok_session_has_outstanding_ambiguity_on_conn(&conn, &session_id, &file_path_str)?
    };
    let unresolved_fast_result = || -> SessionSyncResult {
        if has_persisted_warning || prior_has_group_ambiguity {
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

    // 异常大文件直接跳过，避免一次性读取耗尽内存；若已有未核验升级前历史则继续暴露告警。
    if metadata.len() > MAX_GROK_FILE_BYTES {
        log::warn!(
            "Grok session log too large ({} bytes), skipping",
            metadata.len()
        );
        return Ok(unresolved_fast_result());
    }

    if file_modified <= last_modified {
        return Ok(unresolved_fast_result());
    }

    // 文件变更时全量重读：UPSERT 幂等使重读无害，且沉降窗延后的事件本就
    // 依赖下一轮重读补入。单句柄按 MAX_GROK_FILE_BYTES + 1 硬上限读取。
    let mut raw = Vec::new();
    file.take(MAX_GROK_FILE_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|e| AppError::Config(format!("无法读取文件: {e}")))?;
    if raw.len() as u64 > MAX_GROK_FILE_BYTES {
        log::warn!(
            "Grok session log exceeded {} bytes while reading, skipping",
            MAX_GROK_FILE_BYTES
        );
        return Ok(unresolved_fast_result());
    }
    let content = String::from_utf8(raw)
        .map_err(|e| AppError::Config(format!("会话文件不是有效 UTF-8: {e}")))?;
    let events = parse_grok_usage_events(&content);

    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let conn = lock_conn!(db.conn);
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| AppError::Database(format!("启动 Grok Build 用量导入事务失败: {e}")))?;
    normalize_unescaped_colon_grok_stable_rows_on_conn(&tx, &session_id, &file_path_str)?;
    // 预扫描沉降窗内全部计费轮次，按统一 4 阶段证据优先级联合消解（P1 #1–#8）：
    // - Phase 0：精确稳定 ID 存活/已归档命中优先（在任何回退迁移/旧桥接之前终止）；
    // - Phase 1A：`model == "unknown"` 碰撞组先消解，锁定仍存活占用的 `reserved_unknown_ids`；
    // - Phase 1B：未匹配现有真实模型的事件与未保留 `unknown` 占位行按精确总计配对（支持等计数双胞胎逐一配对，
    //   并将新分配的真实模型 rank 记入 `extra_occupied_by_group` 防止与净新兄弟冲突）；
    // - Phase 1C：跨「新稳定 ID + 无 ID」联合消解剩余真实模型存活回退组（共享 `extra_occupied_by_group`）；
    // - Phase 1D：若同 `base_fp` 仍同时存在未绑定真实模型事件与未保留存活 `unknown` 占位行，
    //   仅 1 对 1 时允许计数修正升级，其余一律上报 `Ambiguous`（绝不写入伪 `M` 跳过键）；
    // - Phase 2：联合核对旧剪枝别名、`prune_bound`（含无 ID 与稳定 ID 的 1 对 1 计数修正）与
    //   无计数 `has_entry_id = 0` 归档回退组。
    let mut scan = Scan::collect(&tx, &session_id, &file_path_str, &events, now)?;
    let mut resolution = Resolution {
        work_plans: HashMap::with_capacity(scan.work_items.len()),
        reserved_pending_ids: scan
            .work_items
            .iter()
            .filter_map(|it| it.stable_req_id.clone())
            .collect(),
        ..Default::default()
    };
    resolution.stable_owners(&scan)?;
    resolution.fold_observations(&mut scan)?;
    resolution.reserve_unknown(&scan)?;
    resolution.upgrade_unknown(&scan)?;
    resolution.live_fallback(&scan)?;
    resolution.correct_unknown(&scan)?;
    resolution.archive_fallback(&scan)?;
    resolution.archive_unknown(&scan)?;
    resolution.rollback_turns(&scan)?;
    resolution.remaining_unknown(&scan)?;
    resolution.assign_slots(&scan)?;
    resolution.reserve_writes(&scan, prior_has_group_ambiguity)?;
    resolution.apply_entries(&scan, legacy_boundary)?;
    resolution.reconcile(&scan)?;
    let deferred = scan.deferred;
    let Resolution {
        mut result,
        unverified_legacy_skipped,
        ambiguous_collision_skipped,
        ..
    } = resolution;
    let still_has_session_ambiguity =
        grok_session_has_outstanding_ambiguity_on_conn(&tx, &session_id, &file_path_str)?;

    let (persisted_boundary, persisted_watermark) =
        LegacyPreUpgradeBoundary::persisted_fields_with_ambiguity(
            legacy_boundary,
            unverified_legacy_skipped,
            ambiguous_collision_skipped > 0 || still_has_session_ambiguity,
        );
    if deferred {
        // 不推进文件 mtime 与偏移：下一轮重读把未沉降事件补入；
        // 但若首次观察到升级前边界、未核验历史或碰撞歧义负水位，必须立刻持久化（Findings #1, #3, P2 #11 & Pass-9 P2 #8）。
        result.deferred_files += 1;
        let should_persist_deferred = persisted_watermark < 0
            || still_has_session_ambiguity
            || legacy_boundary.is_some_and(|b| {
                !b.already_frozen || unverified_legacy_skipped > 0 || b.has_unresolved
            });
        if should_persist_deferred {
            let old_offset = exact_cursor.map_or(legacy_boundary.map_or(0, |b| b.boundary), |c| {
                c.last_line_offset
            });
            update_ledger_sync_state_on_conn(
                &tx,
                &file_path_str,
                last_modified,
                old_offset,
                persisted_boundary,
                persisted_watermark,
            )?;
        }
    } else {
        let persisted_modified = if ambiguous_collision_skipped > 0 {
            last_modified
        } else {
            file_modified
        };
        update_ledger_sync_state_on_conn(
            &tx,
            &file_path_str,
            persisted_modified,
            events.len() as i64,
            persisted_boundary,
            persisted_watermark,
        )?;
    }

    // P2 #11, Pass-10 P2 #8/#9, Pass-26 P1 #3 & Pass-27 P2 #8：同步同 `session_id` 在兄弟路径（`sessions/` <-> `archived_sessions/`）上的游标边界；
    // 仅当确实存在未解决的**升级前旧历史**（`sib_unresolved_legacy`）时才对兄弟历史边界写入负水位 `-wm`，
    // 纯账本碰撞歧义由 `GROK_AMBIGUITY_SOURCE` 按 `session_id` 独立追踪并在对账后自动核销，绝不把干净正水位历史边界污染为永久 `-wm`！
    if persisted_watermark < 0 || still_has_session_ambiguity || ambiguous_collision_skipped > 0 {
        for sib_path in &sibling_cursor_paths {
            let sib_own_b = resolve_legacy_boundary(cursors.get(sib_path), false);
            let merged_sib_b = match (legacy_boundary, sib_own_b) {
                (Some(a), Some(b)) => Some((
                    a.boundary.max(b.boundary).max(1),
                    a.watermark_secs.max(b.watermark_secs).max(1),
                    a.has_unresolved || b.has_unresolved || unverified_legacy_skipped > 0,
                )),
                (Some(a), None) | (None, Some(a)) => Some((
                    a.boundary.max(1),
                    a.watermark_secs.max(1),
                    a.has_unresolved || unverified_legacy_skipped > 0,
                )),
                (None, None) => None,
            };
            match merged_sib_b {
                Some((boff, wm, sib_unresolved_legacy)) => {
                    let sib_wm = if sib_unresolved_legacy { -wm } else { wm };
                    // Pass-28 P2 #11：仅当兄弟游标自身已是带非空正 `last_byte_offset` 的真实负历史边界时才保留负号；
                    // 纯账本碰撞哨兵 `(NULL, -1)` 绝不得在与干净正水位边界 `(boff, +wm)` 合并时被误转为永久负历史边界 `(boff, -1)`！
                    tx.execute(
                        "UPDATE session_log_sync
                         SET last_tail_fingerprint = CASE
                                 WHEN last_byte_offset IS NOT NULL AND last_byte_offset > 0 AND last_tail_fingerprint < 0
                                     THEN MIN(last_tail_fingerprint, -ABS(?1))
                                 WHEN ?1 < 0 THEN ?1
                                 ELSE MAX(
                                     CASE
                                         WHEN last_byte_offset IS NOT NULL AND last_byte_offset > 0
                                             THEN COALESCE(last_tail_fingerprint, 0)
                                         ELSE 0
                                     END,
                                     ?1
                                 )
                             END,
                             last_byte_offset = CASE
                                 WHEN last_byte_offset IS NULL THEN ?2
                                 ELSE MAX(last_byte_offset, ?2)
                             END
                         WHERE file_path = ?3",
                        rusqlite::params![sib_wm, boff, sib_path],
                    )
                    .map_err(|e| AppError::Database(format!("同步兄弟路径历史边界失败: {e}")))?;
                }
                None => {
                    tx.execute(
                        "UPDATE session_log_sync
                         SET last_tail_fingerprint = -1
                         WHERE file_path = ?1
                           AND last_byte_offset IS NULL
                           AND (last_tail_fingerprint IS NULL OR last_tail_fingerprint >= 0)",
                        [sib_path],
                    )
                    .map_err(|e| AppError::Database(format!("同步兄弟路径碰撞哨兵失败: {e}")))?;
                }
            }
        }
    } else if !deferred
        && persisted_watermark >= 0
        && !still_has_session_ambiguity
        && ambiguous_collision_skipped == 0
    {
        for sib_path in &sibling_cursor_paths {
            tx.execute(
                "UPDATE session_log_sync
                 SET last_tail_fingerprint = 0
                 WHERE file_path = ?1
                   AND last_byte_offset IS NULL
                   AND last_tail_fingerprint < 0",
                [sib_path],
            )
            .map_err(|e| AppError::Database(format!("清理兄弟路径已消解歧义哨兵失败: {e}")))?;
        }
    }

    tx.commit()
        .map_err(|e| AppError::Database(format!("提交 Grok Build 用量导入事务失败: {e}")))?;

    if unverified_legacy_skipped > 0 {
        result.suspected_duplicates = result
            .suspected_duplicates
            .saturating_add(unverified_legacy_skipped);
        result.errors.push(format!(
            "{}: 升级前已归档的历史会话区间缺少逐条身份记录，已跳过 {} 条未核验历史轮次以防重复计数",
            file_path.display(),
            unverified_legacy_skipped
        ));
    } else if legacy_boundary.is_some_and(|b| b.has_unresolved)
        || (deferred && has_persisted_warning)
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
            "{}: 同时间戳碰撞组缩减且计数变化，无法确定归属，已保留既有记录并跳过 {} 条歧义轮次",
            file_path.display(),
            ambiguous_collision_skipped
        ));
    } else if still_has_session_ambiguity {
        result.suspected_duplicates = result.suspected_duplicates.saturating_add(1);
        result.errors.push(format!(
            "{}: 先前碰撞组歧义尚未经原组正面对账消解，待核验状态持续保留",
            file_path.display()
        ));
    }

    Ok(result)
}
