use super::*;

/// 从关联所有者的回退别名列表提取去重后的历史轮次槽位集合（Pass-19 P1 #2 & Pass-20 P1 #3）：
/// - 若存在 `> 1` 个不同的 `:unknown` 占位槽位，原样合并返回（`len > 1`，绝不折叠真实多轮历史）；
/// - 若存在真实模型别名槽位（且至多 1 个已退役 `:unknown` 前身占位槽位），以真实模型别名槽位集合为准
///   （单个真实槽位返回 1，多个不同真实槽位仍原样返回 `> 1`），防止历史 `U -> #1:N -> p:N` 单轮链条被双计为 2 个槽位；
/// - 否则（仅由 `:unknown` 直接晋升而无真实模型回退键别名）返回 `:unknown` 槽位集合。
pub(super) fn extract_distinct_linked_turn_slots(
    session_id: &str,
    base_fp: &str,
    alias_ids: &[String],
) -> HashSet<String> {
    let mut real_slots: HashSet<String> = HashSet::new();
    let mut unk_slots: HashSet<String> = HashSet::new();
    for aid in alias_ids {
        if let Some((slot, model_part)) = extract_grok_fallback_turn_slot(session_id, aid, base_fp)
        {
            if model_part == "unknown" {
                unk_slots.insert(slot);
            } else {
                real_slots.insert(slot);
            }
        }
    }
    if unk_slots.len() > 1 {
        real_slots.extend(unk_slots);
        real_slots
    } else if !real_slots.is_empty() {
        real_slots
    } else {
        unk_slots
    }
}

pub(super) fn record_linked_alias_turn_for_wid(
    wid: usize,
    session_id: &str,
    base_fp: &str,
    alias_ids: &[String],
    matched_idless_turn_by_wid: &mut HashMap<usize, String>,
    non_unique_turn_wids: &mut HashSet<usize>,
) {
    let slots = extract_distinct_linked_turn_slots(session_id, base_fp, alias_ids);
    if slots.len() == 1 {
        if let Some(only_slot) = slots.into_iter().next() {
            matched_idless_turn_by_wid.insert(wid, only_slot);
        }
    } else if slots.len() > 1 {
        non_unique_turn_wids.insert(wid);
    }
}

pub(super) type GrokPartitionedArchivedFbCache =
    HashMap<String, HashMap<String, Vec<ArchivedFallbackDedupRow>>>;

/// 按单指纹 `base_fp` 一次性加载并按精确 `model` 分桶全部 `has_entry_id = 0` 普通归档回退账本行（Pass-20 P1 #2 & Pass-29 P2 #18）：
/// - 单次扫描 `grok_session_semantic:<base_fp>[:#]*` 与历史自指 `grok_session:<sid>:fallback:<base_fp>[:#]*`，
///   彻底消除 E 个模型重复解码整组 `E-1` 分阶行产生的 `2E(E-1)` 二次方开销！
fn load_partitioned_grok_archived_fallback_for_fp_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    base_fp: &str,
) -> Result<HashMap<String, Vec<ArchivedFallbackDedupRow>>, AppError> {
    let rank0_sem_prefix = format!("grok_session_semantic:{base_fp}:");
    let rank0_sem_upper = binary_prefix_upper_bound(&rank0_sem_prefix);
    let ranked_sem_prefix = format!("grok_session_semantic:{base_fp}#");
    let ranked_sem_upper = binary_prefix_upper_bound(&ranked_sem_prefix);
    let sem_rows: Vec<(String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.has_entry_id = 0
               AND d.semantic_id >= ?2
               AND d.semantic_id < ?3
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
                      OR l.request_id = d.semantic_id
               )
             UNION ALL
             SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.has_entry_id = 0
               AND d.semantic_id >= ?4
               AND d.semantic_id < ?5
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
                      OR l.request_id = d.semantic_id
               )",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![
                    GROK_DATA_SOURCE,
                    &rank0_sem_prefix,
                    &rank0_sem_upper,
                    &ranked_sem_prefix,
                    &ranked_sem_upper
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("分区查询 Grok 归档回退账本组失败: {e}")))?;
        mapped
    };

    let mut by_model: HashMap<String, Vec<ArchivedFallbackDedupRow>> = HashMap::new();
    let mut seen_by_model: HashMap<String, HashSet<String>> = HashMap::new();
    for (req_id, raw_sem) in sem_rows {
        let clean_sem = strip_dedup_counter_suffix(&raw_sem);
        let Some(after_head) = clean_sem.strip_prefix("grok_session_semantic:") else {
            continue;
        };
        let Some((fp_and_rank, model_part)) = after_head.split_once(':') else {
            continue;
        };
        if model_part.is_empty() {
            continue;
        }
        let valid_fp = if fp_and_rank == base_fp {
            true
        } else if let Some(rank_digits) = fp_and_rank.strip_prefix(&format!("{base_fp}#")) {
            !rank_digits.is_empty() && rank_digits.bytes().all(|b| b.is_ascii_digit())
        } else {
            false
        };
        if !valid_fp {
            continue;
        }
        let model_key = model_part.to_string();
        if seen_by_model
            .entry(model_key.clone())
            .or_default()
            .insert(req_id.clone())
        {
            let counters = parse_dedup_counters(&raw_sem);
            by_model
                .entry(model_key)
                .or_default()
                .push((req_id, clean_sem.to_string(), counters));
        }
    }

    let rank0_req_prefix = format!("grok_session:{session_id}:fallback:{base_fp}:");
    let rank0_req_upper = binary_prefix_upper_bound(&rank0_req_prefix);
    let ranked_req_prefix = format!("grok_session:{session_id}:fallback:{base_fp}#");
    let ranked_req_upper = binary_prefix_upper_bound(&ranked_req_prefix);
    let self_rows: Vec<(String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = 'grok_session'
               AND d.request_id >= ?1
               AND d.request_id < ?2
               AND d.has_entry_id = 0
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
               )
             UNION ALL
             SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
             WHERE d.data_source = 'grok_session'
               AND d.request_id >= ?3
               AND d.request_id < ?4
               AND d.has_entry_id = 0
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
               )",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![
                    &rank0_req_prefix,
                    &rank0_req_upper,
                    &ranked_req_prefix,
                    &ranked_req_upper
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询 Grok 自指归档回退账本组失败: {e}")))?;
        mapped
    };
    for (req_id, raw_sem) in self_rows {
        let clean_sem = strip_dedup_counter_suffix(&raw_sem);
        if clean_sem != req_id {
            continue;
        }
        let Some((_, model_part)) = extract_grok_fallback_turn_slot(session_id, &req_id, base_fp)
        else {
            continue;
        };
        if seen_by_model
            .entry(model_part.clone())
            .or_default()
            .insert(req_id.clone())
        {
            let norm_sem =
                grok_semantic_id_from_fallback_req_id(&req_id, session_id, base_fp, &model_part);
            let counters = parse_dedup_counters(&raw_sem);
            by_model
                .entry(model_part)
                .or_default()
                .push((req_id, norm_sem, counters));
        }
    }
    for rows in by_model.values_mut() {
        rows.sort_by(|a, b| a.0.cmp(&b.0));
    }
    Ok(by_model)
}

pub(super) fn get_unclaimed_grok_archived_fallback_cached(
    conn: &rusqlite::Connection,
    cache: &mut GrokPartitionedArchivedFbCache,
    session_id: &str,
    base_fp: &str,
    model: &str,
    claimed_dedup_ids: &HashSet<String>,
) -> Result<Vec<ArchivedFallbackDedupRow>, AppError> {
    if !cache.contains_key(base_fp) {
        let loaded =
            load_partitioned_grok_archived_fallback_for_fp_on_conn(conn, session_id, base_fp)?;
        cache.insert(base_fp.to_string(), loaded);
    }
    Ok(cache
        .get(base_fp)
        .and_then(|by_m| by_m.get(model))
        .map(|rows| {
            rows.iter()
                .filter(|(id, ..)| !claimed_dedup_ids.contains(id))
                .cloned()
                .collect()
        })
        .unwrap_or_default())
}

type GrokLiveGroupRow = (String, u32, u32, u32);
pub(super) type GrokPartitionedLiveFbCache =
    HashMap<String, HashMap<String, Vec<GrokLiveGroupRow>>>;
type GrokLiveLinkedTuple = (String, u32, u32, u32);
pub(super) type GrokPartitionedLinkedLiveCache =
    HashMap<String, HashMap<String, Vec<GrokLiveLinkedTuple>>>;
pub(super) type GrokPartitionedArchivedLinkedCache =
    HashMap<String, HashMap<String, Vec<ArchivedLinkedOwner>>>;

/// 按单指纹 `base_fp` 一次性加载并按精确模型名分桶全部系统生成存活回退明细行（Pass-31 P2 #19）：
/// - 单次扫描 `grok_session:{sid}:fallback:{base_fp}[:#]*` 的主键区间并在 Rust 内按 `extract_grok_fallback_turn_slot` 解析完整模型名分桶，
///   彻底消除 E 个模型在晋升/重放扫描中重复扫描 `E-1` 条分阶存活回退行产生的 `E(E-1)` SQLite 候选访问！
fn load_partitioned_grok_live_fallback_for_fp_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    base_fp: &str,
) -> Result<HashMap<String, Vec<GrokLiveGroupRow>>, AppError> {
    let rank0_prefix = format!("grok_session:{session_id}:fallback:{base_fp}:");
    let rank0_upper = binary_prefix_upper_bound(&rank0_prefix);
    let ranked_prefix = format!("grok_session:{session_id}:fallback:{base_fp}#");
    let ranked_upper = binary_prefix_upper_bound(&ranked_prefix);
    let rows: Vec<(String, String, u32, u32, u32)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT request_id, model, input_tokens, output_tokens, cache_read_tokens
             FROM proxy_request_logs
             WHERE data_source = 'grok_session'
               AND ((request_id >= ?1 AND request_id < ?2)
                    OR (request_id >= ?3 AND request_id < ?4))
             ORDER BY request_id",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![&rank0_prefix, &rank0_upper, &ranked_prefix, &ranked_upper],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?.max(0) as u32,
                        r.get::<_, i64>(3)?.max(0) as u32,
                        r.get::<_, i64>(4)?.max(0) as u32,
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("分区查询 Grok 碰撞组存活行失败: {e}")))?;
        mapped
    };
    let mut by_model: HashMap<String, Vec<GrokLiveGroupRow>> = HashMap::new();
    for (req_id, row_model, cin, cout, ccr) in rows {
        let Some((_, parsed_model)) = extract_grok_fallback_turn_slot(session_id, &req_id, base_fp)
        else {
            continue;
        };
        if parsed_model == row_model {
            by_model
                .entry(row_model)
                .or_default()
                .push((req_id, cin, cout, ccr));
        }
    }
    for list in by_model.values_mut() {
        list.sort_by(|a, b| a.0.cmp(&b.0));
    }
    Ok(by_model)
}

pub(super) fn get_grok_live_fallback_group_cached(
    conn: &rusqlite::Connection,
    cache: &mut GrokPartitionedLiveFbCache,
    session_id: &str,
    base_fp: &str,
    model: &str,
) -> Result<Vec<GrokLiveGroupRow>, AppError> {
    if !cache.contains_key(base_fp) {
        let loaded = load_partitioned_grok_live_fallback_for_fp_on_conn(conn, session_id, base_fp)?;
        cache.insert(base_fp.to_string(), loaded);
    }
    Ok(cache
        .get(base_fp)
        .and_then(|by_m| by_m.get(model))
        .cloned()
        .unwrap_or_default())
}

/// 按单指纹 `base_fp` 一次性加载并按精确目标模型分桶全部关联存活稳定所有者（Pass-30 P2 #14）：
/// - 单次扫描 `grok_session:{sid}:fallback:{base_fp}[:#]*` 的转发别名并一次性把全部已退役别名写入 `retired_occupied_ids`，
///   彻底消除 E 个模型重复物化与排序 `E-1` 条分阶转发别名产生的 `E(E-1)` 二次方开销！
fn load_partitioned_grok_linked_live_for_fp_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    base_fp: &str,
    retired_occupied_ids: &mut HashSet<String>,
) -> Result<HashMap<String, Vec<GrokLiveLinkedTuple>>, AppError> {
    let rank0_prefix = format!("grok_session:{session_id}:fallback:{base_fp}:");
    let rank0_upper = binary_prefix_upper_bound(&rank0_prefix);
    let ranked_prefix = format!("grok_session:{session_id}:fallback:{base_fp}#");
    let ranked_upper = binary_prefix_upper_bound(&ranked_prefix);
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
           AND d.request_id >= ?2
           AND d.request_id < ?3
         UNION ALL
         {branch_sql}
           AND d.request_id >= ?4
           AND d.request_id < ?5"
    );
    type LiveRow = (String, String, String, u32, u32, u32, Option<i64>);
    let mut rows: Vec<LiveRow> = {
        let mut stmt = conn.prepare_cached(&sql)?;
        let mapped = stmt
            .query_map(
                rusqlite::params![
                    GROK_DATA_SOURCE,
                    &rank0_prefix,
                    &rank0_upper,
                    &ranked_prefix,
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
            .map_err(|e| AppError::Database(format!("分区查询 Grok 关联存活所有者失败: {e}")))?;
        mapped
    };
    rows.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));

    let mut by_model: HashMap<String, Vec<GrokLiveLinkedTuple>> = HashMap::new();
    let mut seen_by_model: HashMap<String, HashSet<String>> = HashMap::new();
    for (alias_id, owner_id, owner_model, cin, cout, ccr, owner_has_entry_raw) in rows {
        let Some((_, alias_model)) =
            extract_grok_fallback_turn_slot(session_id, &alias_id, base_fp)
        else {
            continue;
        };
        retired_occupied_ids.insert(alias_id);
        if owner_id.starts_with("grok_session_ambiguous:") {
            continue;
        }
        let owner_has_entry = owner_has_entry_raw.map(|v| v != 0);
        if is_generated_fallback_request_id(GROK_DATA_SOURCE, &owner_id, owner_has_entry) {
            continue;
        }
        let alias_compatible =
            alias_model == owner_model || (owner_model != "unknown" && alias_model == "unknown");
        if !alias_compatible {
            continue;
        }
        if seen_by_model
            .entry(owner_model.clone())
            .or_default()
            .insert(owner_id.clone())
        {
            by_model
                .entry(owner_model)
                .or_default()
                .push((owner_id, cin, cout, ccr));
        }
    }
    Ok(by_model)
}

pub(super) fn get_unclaimed_grok_linked_live_owners_cached(
    conn: &rusqlite::Connection,
    cache: &mut GrokPartitionedLinkedLiveCache,
    retired_occupied_ids: &mut HashSet<String>,
    session_id: &str,
    base_fp: &str,
    model: &str,
    claimed_ids: &HashSet<String>,
) -> Result<Vec<GrokLiveLinkedTuple>, AppError> {
    if !cache.contains_key(base_fp) {
        let loaded = load_partitioned_grok_linked_live_for_fp_on_conn(
            conn,
            session_id,
            base_fp,
            retired_occupied_ids,
        )?;
        cache.insert(base_fp.to_string(), loaded);
    }
    Ok(cache
        .get(base_fp)
        .and_then(|by_m| by_m.get(model))
        .map(|rows| {
            rows.iter()
                .filter(|(oid, ..)| !claimed_ids.contains(oid))
                .cloned()
                .collect()
        })
        .unwrap_or_default())
}

/// 按单指纹 `base_fp` 一次性加载并按精确目标模型分桶全部已归档关联稳定所有者（Pass-30 P2 #14）。
fn load_partitioned_grok_archived_linked_for_fp_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    base_fp: &str,
    retired_occupied_ids: &mut HashSet<String>,
) -> Result<HashMap<String, Vec<ArchivedLinkedOwner>>, AppError> {
    let rank0_prefix = format!("grok_session:{session_id}:fallback:{base_fp}:");
    let rank0_upper = binary_prefix_upper_bound(&rank0_prefix);
    let ranked_prefix = format!("grok_session:{session_id}:fallback:{base_fp}#");
    let ranked_upper = binary_prefix_upper_bound(&ranked_prefix);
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
           AND d.request_id >= ?2
           AND d.request_id < ?3
           {not_live_sql}
         UNION ALL
         {branch_sql}
           AND d.request_id >= ?4
           AND d.request_id < ?5
           {not_live_sql}"
    );
    type RawArchRow = (String, String, Option<String>, Option<i64>);
    let mut rows: Vec<RawArchRow> = {
        let mut stmt = conn.prepare_cached(&sql)?;
        let mapped = stmt
            .query_map(
                rusqlite::params![
                    GROK_DATA_SOURCE,
                    &rank0_prefix,
                    &rank0_upper,
                    &ranked_prefix,
                    &ranked_upper
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("分区查询 Grok 已归档关联所有者失败: {e}")))?;
        mapped
    };
    rows.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));

    let mut order_by_model: HashMap<String, Vec<String>> = HashMap::new();
    let mut owners_by_model_and_id: HashMap<String, HashMap<String, ArchivedLinkedOwner>> =
        HashMap::new();
    for (alias_id, owner_id, owner_sem, owner_has_entry_raw) in rows {
        let Some((_, alias_model)) =
            extract_grok_fallback_turn_slot(session_id, &alias_id, base_fp)
        else {
            continue;
        };
        retired_occupied_ids.insert(alias_id.clone());
        if owner_id.starts_with("grok_session_ambiguous:") {
            continue;
        }
        let owner_has_entry = owner_has_entry_raw.map(|v| v != 0);
        if is_generated_fallback_request_id(GROK_DATA_SOURCE, &owner_id, owner_has_entry)
            || is_dedup_forwarding_alias_row(
                GROK_DATA_SOURCE,
                &owner_id,
                owner_sem.as_deref(),
                owner_has_entry,
            )
        {
            continue;
        }
        let Some(owner_model) = extract_grok_owner_exact_model(&owner_id, owner_sem.as_deref())
        else {
            continue;
        };
        let alias_compatible =
            alias_model == owner_model || (owner_model != "unknown" && alias_model == "unknown");
        if !alias_compatible {
            continue;
        }
        let counters = owner_sem.as_deref().and_then(parse_dedup_counters);
        let model_key = owner_model.to_string();
        let model_map = owners_by_model_and_id.entry(model_key.clone()).or_default();
        let entry = model_map.entry(owner_id.clone()).or_insert_with(|| {
            order_by_model
                .entry(model_key)
                .or_default()
                .push(owner_id.clone());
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

    let mut out: HashMap<String, Vec<ArchivedLinkedOwner>> = HashMap::new();
    for (m, order) in order_by_model {
        if let Some(mut map) = owners_by_model_and_id.remove(&m) {
            let list = order
                .into_iter()
                .filter_map(|oid| map.remove(&oid))
                .collect();
            out.insert(m, list);
        }
    }
    Ok(out)
}

pub(super) fn get_unclaimed_grok_archived_linked_owners_cached(
    conn: &rusqlite::Connection,
    cache: &mut GrokPartitionedArchivedLinkedCache,
    retired_occupied_ids: &mut HashSet<String>,
    session_id: &str,
    base_fp: &str,
    model: &str,
    claimed_dedup_ids: &HashSet<String>,
) -> Result<Vec<ArchivedLinkedOwner>, AppError> {
    if !cache.contains_key(base_fp) {
        let loaded = load_partitioned_grok_archived_linked_for_fp_on_conn(
            conn,
            session_id,
            base_fp,
            retired_occupied_ids,
        )?;
        cache.insert(base_fp.to_string(), loaded);
    }
    let mut out = Vec::new();
    if let Some(rows) = cache.get(base_fp).and_then(|by_m| by_m.get(model)) {
        for owner in rows {
            if claimed_dedup_ids.contains(&owner.owner_id) {
                continue;
            }
            let unclaimed_aliases: Vec<String> = owner
                .aliases
                .iter()
                .filter(|a| !claimed_dedup_ids.contains(a.as_str()))
                .cloned()
                .collect();
            if !unclaimed_aliases.is_empty() {
                out.push(ArchivedLinkedOwner {
                    owner_id: owner.owner_id.clone(),
                    aliases: unclaimed_aliases,
                    counters: owner.counters,
                });
            }
        }
    }
    Ok(out)
}
