use super::*;

impl Resolution {
    pub(super) fn rollback_turns(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        let events = scan.events;
        // Phase 2E（Pass-10 P1 #2b, Pass-12 P1 #2, Pass-16 P1 #6 & Pass-29 P2 #19）：
        // 跨当前碰撞组 `base_fp` 的全部分阶（rank 0 与 `#<rank>`）统一搜集**尚未被本轮任何事件认领**的真实模型轮次，
        // 并以 `HashSet` 维护 `live_id_set` / `dedup_id_set` 实现 `O(1)` 去重追加，消除 K 模型聚合回滚的 `K(K-1)/2` 向量扫描！
        #[derive(Debug)]
        struct UnclaimedRealTurn {
            live_ids: Vec<String>,
            live_id_set: HashSet<String>,
            dedup_ids: Vec<String>,
            dedup_id_set: HashSet<String>,
            alias_slots: Vec<String>,
            origin_aggregate_counters: Option<(u32, u32, u32)>,
            complete_counters: Option<(u32, u32, u32)>,
            from_retired_unknown: bool,
        }
        impl UnclaimedRealTurn {
            fn new() -> Self {
                Self {
                    live_ids: Vec::new(),
                    live_id_set: HashSet::new(),
                    dedup_ids: Vec::new(),
                    dedup_id_set: HashSet::new(),
                    alias_slots: Vec::new(),
                    origin_aggregate_counters: None,
                    complete_counters: Some((0, 0, 0)),
                    from_retired_unknown: false,
                }
            }
            fn push_live(&mut self, id: String) {
                if self.live_id_set.insert(id.clone()) {
                    self.live_ids.push(id);
                }
            }
            fn push_dedup(&mut self, id: String) {
                if self.dedup_id_set.insert(id.clone()) {
                    self.dedup_ids.push(id);
                }
            }
            fn push_slot(&mut self, slot: String) {
                if !self.alias_slots.contains(&slot) {
                    self.alias_slots.push(slot);
                }
            }
        }

        let extract_owner_turn_id = |owner_id: &str,
                                     owner_sem: Option<&str>,
                                     live_model: Option<&str>,
                                     base_fp: &str|
         -> String {
            if let Some((slot, _)) = extract_grok_fallback_turn_slot(session_id, owner_id, base_fp)
            {
                return slot;
            }
            if let Some(exact_model) =
                live_model.or_else(|| extract_grok_owner_exact_model(owner_id, owner_sem))
            {
                if let Some(stripped) = owner_id.strip_suffix(&format!(":{exact_model}")) {
                    return stripped.to_string();
                }
            }
            owner_id
                .rsplit_once(':')
                .map(|(p, _)| p.to_string())
                .unwrap_or_else(|| owner_id.to_string())
        };

        for ((base_fp, model), wids) in &scan.groups_by_fp_model {
            if model != "unknown" {
                continue;
            }
            let rem_unk_wids: Vec<usize> = wids
                .iter()
                .copied()
                .filter(|wid| {
                    !self.work_plans.contains_key(wid) && !scan.work_items[*wid].has_entry_id
                })
                .collect();
            if rem_unk_wids.is_empty() {
                continue;
            }
            let rank0_prefix = format!("grok_session:{session_id}:fallback:{base_fp}:");
            let rank0_upper = binary_prefix_upper_bound(&rank0_prefix);
            let ranked_prefix = format!("grok_session:{session_id}:fallback:{base_fp}#");
            let ranked_upper = binary_prefix_upper_bound(&ranked_prefix);

            let mut turn_order: Vec<String> = Vec::new();
            let mut turns_by_id: HashMap<String, UnclaimedRealTurn> = HashMap::new();
            let mut poisoned_turns: HashSet<String> = HashSet::new();
            let mut covered_target_ids: HashSet<String> = HashSet::new();

            // 1) 关联所有者（退役 `:unknown` 或退役 `:<real_model>` 回退别名 -> 存活/已归档真实模型目标）
            type LinkedTurnRow = (
                String,
                String,
                Option<String>,
                Option<String>,
                Option<(u32, u32, u32)>,
            );
            let linked_rows: Vec<LinkedTurnRow> = {
                let branch = "SELECT d.request_id,
                        d.semantic_id,
                        o.semantic_id,
                        l.model,
                        l.input_tokens,
                        l.output_tokens,
                        l.cache_read_tokens
                 FROM session_usage_dedup d
                 LEFT JOIN session_usage_dedup o
                   ON o.data_source = d.data_source
                  AND o.request_id = d.semantic_id
                 LEFT JOIN proxy_request_logs l
                   ON l.data_source = 'grok_session'
                  AND l.request_id = d.semantic_id
                 WHERE d.data_source = ?1
                   AND d.has_entry_id = 1
                   AND d.semantic_id != d.request_id
                   AND d.semantic_id GLOB 'grok_session:*'";
                let sql = format!(
                    "{branch} AND d.request_id >= ?2 AND d.request_id < ?3
                 UNION ALL
                 {branch} AND d.request_id >= ?4 AND d.request_id < ?5"
                );
                let mut stmt = tx.prepare_cached(&sql)?;
                let mut mapped: Vec<LinkedTurnRow> = stmt
                    .query_map(
                        rusqlite::params![
                            GROK_DATA_SOURCE,
                            &rank0_prefix,
                            &rank0_upper,
                            &ranked_prefix,
                            &ranked_upper
                        ],
                        |r| {
                            let live_model: Option<String> = r.get(3)?;
                            let live_counters = if live_model.is_some() {
                                Some((
                                    r.get::<_, i64>(4)?.max(0) as u32,
                                    r.get::<_, i64>(5)?.max(0) as u32,
                                    r.get::<_, i64>(6)?.max(0) as u32,
                                ))
                            } else {
                                None
                            };
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?, live_model, live_counters))
                        },
                    )?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        AppError::Database(format!("查询 Grok 已升级关联真实轮次失败: {e}"))
                    })?;
                mapped.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
                mapped
            };
            let mut seen_target_in_turn: HashSet<(String, String)> = HashSet::new();
            let mut owner_turn_by_fallback_slot: HashMap<String, String> = HashMap::new();
            for (alias_id, target_id, owner_sem, live_model, live_counters) in linked_rows {
                let Some((alias_slot, alias_model)) =
                    extract_grok_fallback_turn_slot(session_id, &alias_id, base_fp)
                else {
                    continue;
                };
                let target_model = live_model
                    .as_deref()
                    .or_else(|| extract_grok_owner_exact_model(&target_id, owner_sem.as_deref()));
                if target_model == Some("unknown")
                    || (live_counters.is_none() && owner_sem.is_none())
                {
                    continue;
                }
                let turn_id = extract_owner_turn_id(
                    &target_id,
                    owner_sem.as_deref(),
                    live_model.as_deref(),
                    base_fp,
                );
                owner_turn_by_fallback_slot
                    .entry(alias_slot.clone())
                    .or_insert_with(|| turn_id.clone());
                covered_target_ids.insert(target_id.clone());
                if self.claimed_live_fallback_ids.contains(&target_id)
                    || self.claimed_unknown_for_upgrade.contains(&target_id)
                    || self.claimed_dedup_ids.contains(&target_id)
                    || self.claimed_dedup_ids.contains(&alias_id)
                {
                    poisoned_turns.insert(turn_id);
                    poisoned_turns.insert(alias_slot);
                    continue;
                }
                let entry = turns_by_id.entry(turn_id.clone()).or_insert_with(|| {
                    turn_order.push(turn_id.clone());
                    UnclaimedRealTurn::new()
                });
                if alias_model == "unknown" {
                    entry.from_retired_unknown = true;
                }
                entry.push_slot(alias_slot);
                entry.push_dedup(alias_id);
                if seen_target_in_turn.insert((turn_id, target_id.clone())) {
                    if live_counters.is_some() {
                        entry.push_live(target_id.clone());
                    }
                    entry.push_dedup(target_id);
                    let row_counters = live_counters
                        .or_else(|| owner_sem.as_deref().and_then(parse_dedup_counters));
                    entry.complete_counters = match (entry.complete_counters, row_counters) {
                        (Some((ain, aout, acr)), Some((cin, cout, ccr))) => Some((
                            ain.saturating_add(cin),
                            aout.saturating_add(cout),
                            acr.saturating_add(ccr),
                        )),
                        _ => None,
                    };
                }
            }

            // 2) 直接以真实模型存活在 `proxy_request_logs` 中的未认领回退轮次（含 `#1..#k` 分阶）
            let live_fb_rows: Vec<(String, String, u32, u32, u32)> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT request_id, model, input_tokens, output_tokens, cache_read_tokens
                 FROM proxy_request_logs
                 WHERE data_source = 'grok_session'
                   AND ((request_id >= ?1 AND request_id < ?2)
                        OR (request_id >= ?3 AND request_id < ?4))
                 ORDER BY request_id",
                )?;
                let mapped = stmt
                    .query_map(
                        rusqlite::params![
                            &rank0_prefix,
                            &rank0_upper,
                            &ranked_prefix,
                            &ranked_upper
                        ],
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
                    .map_err(|e| {
                        AppError::Database(format!("查询 Grok 分阶存活真实轮次失败: {e}"))
                    })?;
                mapped
            };
            for (req_id, row_model, cin, cout, ccr) in live_fb_rows {
                if covered_target_ids.contains(&req_id) {
                    continue;
                }
                let Some((raw_turn_slot, _)) =
                    extract_grok_fallback_turn_slot(session_id, &req_id, base_fp)
                else {
                    continue;
                };
                let turn_slot = owner_turn_by_fallback_slot
                    .get(&raw_turn_slot)
                    .cloned()
                    .unwrap_or_else(|| raw_turn_slot.clone());
                if row_model == "unknown"
                    || self.claimed_live_fallback_ids.contains(&req_id)
                    || self.claimed_unknown_for_upgrade.contains(&req_id)
                    || self.claimed_dedup_ids.contains(&req_id)
                    || poisoned_turns.contains(&raw_turn_slot)
                {
                    poisoned_turns.insert(raw_turn_slot);
                    poisoned_turns.insert(turn_slot);
                    continue;
                }
                let entry = turns_by_id.entry(turn_slot.clone()).or_insert_with(|| {
                    turn_order.push(turn_slot);
                    UnclaimedRealTurn::new()
                });
                entry.push_live(req_id.clone());
                entry.push_dedup(req_id);
                if let Some((ain, aout, acr)) = entry.complete_counters {
                    entry.complete_counters = Some((
                        ain.saturating_add(cin),
                        aout.saturating_add(cout),
                        acr.saturating_add(ccr),
                    ));
                }
            }

            // 3) 直接以真实模型归档在 `session_usage_dedup` (`has_entry_id = 0`) 中的未认领回退轮次（含 `#1..#k` 分阶）
            let arch_fb_rows: Vec<(String, String)> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT d.request_id, d.semantic_id
                 FROM session_usage_dedup d
                 WHERE d.data_source = ?1
                   AND d.has_entry_id = 0
                   AND d.request_id >= ?2
                   AND d.request_id < ?3
                   AND NOT EXISTS (
                       SELECT 1 FROM proxy_request_logs l
                       WHERE l.request_id = d.request_id
                          OR l.request_id = d.semantic_id
                   )
                 UNION ALL
                 SELECT d.request_id, d.semantic_id
                 FROM session_usage_dedup d
                 WHERE d.data_source = ?1
                   AND d.has_entry_id = 0
                   AND d.request_id >= ?4
                   AND d.request_id < ?5
                   AND NOT EXISTS (
                       SELECT 1 FROM proxy_request_logs l
                       WHERE l.request_id = d.request_id
                          OR l.request_id = d.semantic_id
                   )",
                )?;
                let mut mapped: Vec<(String, String)> = stmt
                    .query_map(
                        rusqlite::params![
                            GROK_DATA_SOURCE,
                            &rank0_prefix,
                            &rank0_upper,
                            &ranked_prefix,
                            &ranked_upper
                        ],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        AppError::Database(format!("查询 Grok 分阶归档真实轮次失败: {e}"))
                    })?;
                mapped.sort_by(|a, b| a.0.cmp(&b.0));
                mapped
            };
            for (req_id, sem_id) in arch_fb_rows {
                if covered_target_ids.contains(&req_id) {
                    continue;
                }
                let Some((raw_turn_slot, slot_model)) =
                    extract_grok_fallback_turn_slot(session_id, &req_id, base_fp)
                else {
                    continue;
                };
                let turn_slot = owner_turn_by_fallback_slot
                    .get(&raw_turn_slot)
                    .cloned()
                    .unwrap_or_else(|| raw_turn_slot.clone());
                covered_target_ids.insert(req_id.clone());
                if slot_model == "unknown"
                    || self.claimed_dedup_ids.contains(&req_id)
                    || poisoned_turns.contains(&raw_turn_slot)
                {
                    poisoned_turns.insert(raw_turn_slot);
                    poisoned_turns.insert(turn_slot);
                    continue;
                }
                let entry = turns_by_id.entry(turn_slot.clone()).or_insert_with(|| {
                    turn_order.push(turn_slot);
                    UnclaimedRealTurn::new()
                });
                entry.push_dedup(req_id);
                entry.complete_counters =
                    match (entry.complete_counters, parse_dedup_counters(&sem_id)) {
                        (Some((ain, aout, acr)), Some((cin, cout, ccr))) => Some((
                            ain.saturating_add(cin),
                            aout.saturating_add(cout),
                            acr.saturating_add(ccr),
                        )),
                        _ => None,
                    };
            }

            // 4) Pass-17 P1 #3：物理主键仍为旧版 `grok_session:<sid>:idx<N>:<real_model>`（或其它非 `fallback:<fp>` 键）
            //    但已在 `session_usage_dedup.semantic_id` 中重绑至 `grok_session_prune_bound:<base_fp>:<real_model>:<in>:<out>:<cr>` 的归档真实轮次！
            let bound_fp_prefix = format!("grok_session_prune_bound:{base_fp}:");
            let bound_fp_upper = binary_prefix_upper_bound(&bound_fp_prefix);
            let bound_fp_rows: Vec<(String, String)> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT d.request_id, d.semantic_id
                 FROM session_usage_dedup d
                 WHERE d.data_source = ?1
                   AND d.has_entry_id = 0
                   AND d.semantic_id >= ?2
                   AND d.semantic_id < ?3
                   AND NOT EXISTS (
                       SELECT 1 FROM proxy_request_logs l
                       WHERE l.request_id = d.request_id
                          OR l.request_id = d.semantic_id
                   )
                 ORDER BY d.request_id",
                )?;
                let mapped = stmt
                    .query_map(
                        rusqlite::params![GROK_DATA_SOURCE, &bound_fp_prefix, &bound_fp_upper],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        AppError::Database(format!("查询 Grok prune_bound 归档真实轮次失败: {e}"))
                    })?;
                mapped
            };
            let idx_head_for_bound = format!("grok_session:{session_id}:idx");
            for (req_id, sem_id) in bound_fp_rows {
                if covered_target_ids.contains(&req_id) {
                    continue;
                }
                let Some(after_fp) = sem_id.strip_prefix(&bound_fp_prefix) else {
                    continue;
                };
                let mut rsplit = after_fp.rsplitn(4, ':');
                let (Some(ccr_s), Some(cout_s), Some(cin_s), Some(bound_model)) =
                    (rsplit.next(), rsplit.next(), rsplit.next(), rsplit.next())
                else {
                    continue;
                };
                let (Ok(cin), Ok(cout), Ok(ccr)) = (
                    cin_s.parse::<u32>(),
                    cout_s.parse::<u32>(),
                    ccr_s.parse::<u32>(),
                ) else {
                    continue;
                };
                if bound_model.is_empty() {
                    continue;
                }
                let turn_slot = if let Some((slot, _)) =
                    extract_grok_fallback_turn_slot(session_id, &req_id, base_fp)
                {
                    slot
                } else if let Some(after_idx) = req_id.strip_prefix(&idx_head_for_bound) {
                    if let Some((digits, _)) = after_idx.split_once(':') {
                        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                            format!("{idx_head_for_bound}{digits}")
                        } else {
                            req_id.clone()
                        }
                    } else {
                        req_id.clone()
                    }
                } else if let Some(stripped) = req_id.strip_suffix(&format!(":{bound_model}")) {
                    stripped.to_string()
                } else {
                    req_id.clone()
                };
                covered_target_ids.insert(req_id.clone());
                if bound_model == "unknown" || self.claimed_dedup_ids.contains(&req_id) {
                    poisoned_turns.insert(turn_slot);
                    continue;
                }
                let entry = turns_by_id.entry(turn_slot.clone()).or_insert_with(|| {
                    turn_order.push(turn_slot);
                    UnclaimedRealTurn::new()
                });
                entry.push_dedup(req_id);
                if let Some((ain, aout, acr)) = entry.complete_counters {
                    entry.complete_counters = Some((
                        ain.saturating_add(cin),
                        aout.saturating_add(cout),
                        acr.saturating_add(ccr),
                    ));
                }
            }

            for tid in &turn_order {
                if poisoned_turns.contains(tid) {
                    continue;
                }
                let Some(entry) = turns_by_id.get_mut(tid) else {
                    continue;
                };
                // Pass-31 P1 #13：为已归档 `:unknown` 分裂出的真实轮次读取持久化的原始归档聚合预算（`origin_aggregate_counters`），
                // 在回滚匹配时赋予有限原始归档聚合第一优先认领权，绝不让部分子模型和（如 `M(40/15)`）在 `[U(40/15), U(100/215)]` 中反客为主抢占 `100/215` 归档轮次！
                let mut probe_keys: Vec<String> = entry.alias_slots.clone();
                probe_keys.push(format!("{tid}\n{base_fp}"));
                probe_keys.push(tid.clone());
                for pkey in probe_keys {
                    if let Some(raw_cov) = lookup_grok_archived_unk_covered_raw_on_conn(tx, &pkey)?
                    {
                        let (dfp, dbudget) = decode_grok_archived_unk_covered_value(&raw_cov);
                        if dfp == base_fp.as_str() {
                            entry.from_retired_unknown = true;
                            if dbudget.is_some() {
                                entry.origin_aggregate_counters = dbudget;
                                break;
                            }
                        }
                    }
                }
            }

            let unclaimed_real_turns: Vec<UnclaimedRealTurn> = turn_order
                .into_iter()
                .filter(|tid| !poisoned_turns.contains(tid))
                .filter_map(|tid| turns_by_id.remove(&tid))
                .collect();
            if unclaimed_real_turns.is_empty() {
                continue;
            }

            // Pass-30 P2 #15 & Pass-31 P1 #13：先按有限原始归档聚合 `origin_aggregate_counters` 建立第一优先 O(1) 队列，
            // 再对无独立有限起源预算的剩余轮次按 `complete_counters` 建立第二优先 O(1) 队列，保持严格 1 对 1 占用！
            let mut turns_by_origin: HashMap<(u32, u32, u32), VecDeque<usize>> = HashMap::new();
            for (t_idx, turn) in unclaimed_real_turns.iter().enumerate() {
                if let Some(orig_tuple) = turn.origin_aggregate_counters {
                    turns_by_origin
                        .entry(orig_tuple)
                        .or_default()
                        .push_back(t_idx);
                }
            }
            let mut used_turn_indices: HashSet<usize> = HashSet::new();
            let claim_real_turn =
                |turn: &UnclaimedRealTurn,
                 claimed_live_fb: &mut HashSet<String>,
                 claimed_dedup: &mut HashSet<String>| {
                    for lid in &turn.live_ids {
                        claimed_live_fb.insert(lid.clone());
                    }
                    for did in &turn.dedup_ids {
                        claimed_dedup.insert(did.clone());
                    }
                };

            for &wid in &rem_unk_wids {
                let it = &scan.work_items[wid];
                let tuple = (it.cin, it.cout, it.ccr);
                if let Some(t_idx) = turns_by_origin
                    .get_mut(&tuple)
                    .and_then(VecDeque::pop_front)
                {
                    used_turn_indices.insert(t_idx);
                    claim_real_turn(
                        &unclaimed_real_turns[t_idx],
                        &mut self.claimed_live_fallback_ids,
                        &mut self.claimed_dedup_ids,
                    );
                    self.work_plans.insert(
                        wid,
                        GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                }
            }
            let mut turns_by_counters: HashMap<(u32, u32, u32), VecDeque<usize>> = HashMap::new();
            for (t_idx, turn) in unclaimed_real_turns.iter().enumerate() {
                if used_turn_indices.contains(&t_idx) || turn.origin_aggregate_counters.is_some() {
                    continue;
                }
                if let Some(tuple) = turn.complete_counters {
                    turns_by_counters.entry(tuple).or_default().push_back(t_idx);
                }
            }
            for &wid in &rem_unk_wids {
                if self.work_plans.contains_key(&wid) {
                    continue;
                }
                let it = &scan.work_items[wid];
                let tuple = (it.cin, it.cout, it.ccr);
                if let Some(t_idx) = turns_by_counters
                    .get_mut(&tuple)
                    .and_then(VecDeque::pop_front)
                {
                    used_turn_indices.insert(t_idx);
                    claim_real_turn(
                        &unclaimed_real_turns[t_idx],
                        &mut self.claimed_live_fallback_ids,
                        &mut self.claimed_dedup_ids,
                    );
                    self.work_plans.insert(
                        wid,
                        GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                }
            }
            let left_wids: Vec<usize> = rem_unk_wids
                .into_iter()
                .filter(|wid| !self.work_plans.contains_key(wid))
                .collect();
            let left_turns: Vec<&UnclaimedRealTurn> = unclaimed_real_turns
                .iter()
                .enumerate()
                .filter(|(idx, _)| !used_turn_indices.contains(idx))
                .map(|(_, t)| t)
                .collect();
            if !left_wids.is_empty() && !left_turns.is_empty() {
                let sample_created_at = events[scan.work_items[left_wids[0]].ev_idx].created_at;
                let has_competing_live_unk = scan
                    .load_live_unknown_for_fp(
                        base_fp,
                        sample_created_at,
                        &self.claimed_live_fallback_ids,
                        &self.claimed_dedup_ids,
                    )?
                    .into_iter()
                    .any(|(uid, ..)| {
                        !self.reserved_unknown_ids.contains(&uid)
                            && !self.claimed_unknown_for_upgrade.contains(&uid)
                    });
                let unk_bound_prefix = format!("grok_session_prune_bound:{base_fp}:unknown:");
                let has_competing_arch_unk = !list_unclaimed_prune_bound_dedup_on_conn(
                    tx,
                    GROK_DATA_SOURCE,
                    &unk_bound_prefix,
                    &self.claimed_dedup_ids,
                )?
                .is_empty()
                    || !get_unclaimed_grok_archived_fallback_cached(
                        tx,
                        &mut self.archived_fb_cache_by_fp,
                        session_id,
                        base_fp,
                        "unknown",
                        &self.claimed_dedup_ids,
                    )?
                    .is_empty();
                if !has_competing_live_unk
                    && !has_competing_arch_unk
                    && left_wids.len() == 1
                    && left_turns.len() == 1
                    && (left_turns[0].from_retired_unknown
                        || left_turns[0].complete_counters.is_none())
                {
                    claim_real_turn(
                        left_turns[0],
                        &mut self.claimed_live_fallback_ids,
                        &mut self.claimed_dedup_ids,
                    );
                    self.work_plans.insert(
                        left_wids[0],
                        GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                } else {
                    for wid in left_wids {
                        self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                    }
                }
            }
        }
        Ok(())
    }
}
