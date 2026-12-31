use super::*;

impl Resolution {
    pub(super) fn live_fallback(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        let events = scan.events;
        // Phase 1C（P1 #1, #2, #6 & Pass-9 P1 #1, #4）：跨「未命中新稳定 ID + 无 ID」全组消解真实模型回退组：
        // 先绑定精确存活行 -> 再预留精确计数归档 `prune_bound`/旧别名 -> 最后仅在无归档竞争时执行单例存活修正。
        for ((base_fp, model), wids) in &scan.groups_by_fp_model {
            if model == "unknown" {
                continue;
            }
            let items: Vec<FallbackGroupItem> = wids
                .iter()
                .copied()
                .filter(|wid| !self.work_plans.contains_key(wid))
                .map(|wid| {
                    let it = &scan.work_items[wid];
                    FallbackGroupItem {
                        item_idx: wid,
                        has_entry_id: it.has_entry_id,
                        positional_id: it.pos_fallback_id.clone(),
                        input_tokens: it.cin,
                        output_tokens: it.cout,
                        cache_read_tokens: it.ccr,
                    }
                })
                .collect();
            if items.is_empty() {
                continue;
            }
            let all_live = get_grok_live_fallback_group_cached(
                tx,
                &mut self.live_fb_cache_by_fp,
                session_id,
                base_fp,
                model,
            )?;
            let linked_owners = get_unclaimed_grok_linked_live_owners_cached(
                tx,
                &mut self.linked_live_cache_by_fp,
                &mut self.retired_occupied_ids,
                session_id,
                base_fp,
                model,
                &self.claimed_dedup_ids,
            )?;
            let mut archived_linked_owners = get_unclaimed_grok_archived_linked_owners_cached(
                tx,
                &mut self.archived_linked_cache_by_fp,
                &mut self.retired_occupied_ids,
                session_id,
                base_fp,
                model,
                &self.claimed_dedup_ids,
            )?;

            // Pass-19 P1 #3 & Pass-31 P2 #17：在消费任何存储池之前，跨全部未认领存储类别（live fallback、live linked、
            // archived linked、`prune_bound`、普通 `has_entry_id = 0` archived fallback 及无计数归档/legacy_alias）
            // 统一按去重后的轮次身份预计算每个 `(in, out, cr)` 元组的封顶候选基数 `min(2, |counterless ∪ exact|)`，
            // 彻底消除 E 条等计数重放每项重建并克隆 E 元素 `HashSet` 的 `O(E²)` 开销！
            let mut live_linked_aliases_cache: HashMap<String, Vec<String>> = HashMap::new();
            for (oid, ..) in &linked_owners {
                let aliases = list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, oid)?;
                live_linked_aliases_cache.insert(oid.clone(), aliases);
            }
            {
                let mut eligible_turns_by_tuple: HashMap<(u32, u32, u32), HashSet<String>> =
                    HashMap::new();
                let mut counterless_eligible_turns: HashSet<String> = HashSet::new();
                for (lid, cin, cout, ccr) in &all_live {
                    if scan.disputed_escape_ids.contains(lid) {
                        continue;
                    }
                    let turn_key = extract_grok_fallback_turn_slot(session_id, lid, base_fp)
                        .map(|(s, _)| s)
                        .unwrap_or_else(|| lid.clone());
                    eligible_turns_by_tuple
                        .entry((*cin, *cout, *ccr))
                        .or_default()
                        .insert(turn_key);
                }
                for (oid, cin, cout, ccr) in &linked_owners {
                    let slots = live_linked_aliases_cache
                        .get(oid)
                        .map(|aids| extract_distinct_linked_turn_slots(session_id, base_fp, aids))
                        .unwrap_or_default();
                    let entry = eligible_turns_by_tuple
                        .entry((*cin, *cout, *ccr))
                        .or_default();
                    if slots.is_empty() {
                        entry.insert(oid.clone());
                    } else {
                        entry.extend(slots);
                    }
                }
                for owner in &archived_linked_owners {
                    let slots =
                        extract_distinct_linked_turn_slots(session_id, base_fp, &owner.aliases);
                    match owner.counters {
                        Some(tuple) => {
                            let entry = eligible_turns_by_tuple.entry(tuple).or_default();
                            if slots.is_empty() {
                                entry.insert(owner.owner_id.clone());
                            } else {
                                entry.extend(slots);
                            }
                        }
                        None => {
                            if slots.is_empty() {
                                counterless_eligible_turns.insert(owner.owner_id.clone());
                            } else {
                                counterless_eligible_turns.extend(slots);
                            }
                        }
                    }
                }
                let pre_bound_prefix = format!("grok_session_prune_bound:{base_fp}:{model}:");
                for (breq, bsem) in list_unclaimed_prune_bound_dedup_on_conn(
                    tx,
                    GROK_DATA_SOURCE,
                    &pre_bound_prefix,
                    &self.claimed_dedup_ids,
                )? {
                    if scan.disputed_escape_ids.contains(&breq) {
                        continue;
                    }
                    let turn_key = extract_grok_fallback_turn_slot(session_id, &breq, base_fp)
                        .map(|(s, _)| s)
                        .unwrap_or(breq);
                    if let Some(tuple) = parse_dedup_counters(&bsem) {
                        eligible_turns_by_tuple
                            .entry(tuple)
                            .or_default()
                            .insert(turn_key);
                    } else {
                        counterless_eligible_turns.insert(turn_key);
                    }
                }
                for (areq, _, acounters) in get_unclaimed_grok_archived_fallback_cached(
                    tx,
                    &mut self.archived_fb_cache_by_fp,
                    session_id,
                    base_fp,
                    model,
                    &self.claimed_dedup_ids,
                )? {
                    if scan.disputed_escape_ids.contains(&areq) {
                        continue;
                    }
                    let turn_key = extract_grok_fallback_turn_slot(session_id, &areq, base_fp)
                        .map(|(s, _)| s)
                        .unwrap_or(areq);
                    match acounters {
                        Some(tuple) => {
                            eligible_turns_by_tuple
                                .entry(tuple)
                                .or_default()
                                .insert(turn_key);
                        }
                        None => {
                            counterless_eligible_turns.insert(turn_key);
                        }
                    }
                }
                let counterless_cap2 = counterless_eligible_turns.len().min(2);
                let only_counterless_turn: Option<&str> = (counterless_cap2 == 1)
                    .then(|| counterless_eligible_turns.iter().next().map(String::as_str))
                    .flatten();
                let mut union_cap2_by_tuple: HashMap<(u32, u32, u32), usize> =
                    HashMap::with_capacity(eligible_turns_by_tuple.len());
                for (&t, exact_set) in &eligible_turns_by_tuple {
                    let cap2 = if counterless_cap2 >= 2 || exact_set.len() >= 2 {
                        2
                    } else if counterless_cap2 == 0 {
                        exact_set.len().min(2)
                    } else if exact_set.is_empty()
                        || only_counterless_turn.is_some_and(|cl| exact_set.contains(cl))
                    {
                        1
                    } else {
                        2
                    };
                    union_cap2_by_tuple.insert(t, cap2);
                }
                for &wid in wids {
                    if scan.work_items[wid].has_entry_id || self.work_plans.contains_key(&wid) {
                        continue;
                    }
                    let tuple = (
                        scan.work_items[wid].cin,
                        scan.work_items[wid].cout,
                        scan.work_items[wid].ccr,
                    );
                    let base_cand = union_cap2_by_tuple
                        .get(&tuple)
                        .copied()
                        .unwrap_or(counterless_cap2);
                    if base_cand > 1
                        || (base_cand == 1
                            && has_unclaimed_legacy_prune_alias_on_conn(
                                tx,
                                GROK_DATA_SOURCE,
                                &scan.work_items[wid].alias_base,
                                &self.consumed_legacy_aliases,
                                &self.claimed_dedup_ids,
                            )?)
                    {
                        self.non_unique_turn_wids.insert(wid);
                    }
                }
            }

            // Pass-31 P1 #10 & P1 #12：
            // 1) 先让仅无 ID 项有资格认领的存活关联所有者（`linked_owners`）完成精确计数配对，并在存在稳定认领方竞争 `all_live` 时
            //    允许超出的无 ID 项先行吸收自身专属的精确计数已归档关联所有者（`archived_linked_owners`），防止无 ID 专属权属误触发稳定竞争；
            // 2) 对剩余候选运行 `match_exact_live_fallback_group_with_contention` 成组消解稳定认领方竞争！
            let mut used_linked_owners: HashSet<String> = HashSet::new();
            let mut linked_by_tuple_1c: HashMap<(u32, u32, u32), VecDeque<String>> = HashMap::new();
            for (oid, cin, cout, ccr) in &linked_owners {
                linked_by_tuple_1c
                    .entry((*cin, *cout, *ccr))
                    .or_default()
                    .push_back(oid.clone());
            }
            for it in &items {
                if it.has_entry_id || self.work_plans.contains_key(&it.item_idx) {
                    continue;
                }
                let tuple = (it.input_tokens, it.output_tokens, it.cache_read_tokens);
                if let Some(owner_id) = linked_by_tuple_1c
                    .get_mut(&tuple)
                    .and_then(VecDeque::pop_front)
                {
                    used_linked_owners.insert(owner_id.clone());
                    self.claimed_dedup_ids.insert(owner_id.clone());
                    let linked_aliases = match live_linked_aliases_cache.remove(&owner_id) {
                        Some(a) => a,
                        None => list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, &owner_id)?,
                    };
                    record_linked_alias_turn_for_wid(
                        it.item_idx,
                        session_id,
                        base_fp,
                        &linked_aliases,
                        &mut self.matched_idless_turn_by_wid,
                        &mut self.non_unique_turn_wids,
                    );
                    for linked_old in linked_aliases {
                        self.claimed_dedup_ids.insert(linked_old.clone());
                        self.retired_occupied_ids.insert(linked_old);
                    }
                    self.event_has_existing_real_model
                        .insert(scan.work_items[it.item_idx].ev_idx);
                    self.work_plans
                        .insert(it.item_idx, GrokWorkPlan::BindLiveLinkedOwner(owner_id));
                }
            }
            if !archived_linked_owners.is_empty() && !all_live.is_empty() {
                let mut live_cnt_by_tuple: HashMap<(u32, u32, u32), usize> = HashMap::new();
                for (_, cin, cout, ccr) in &all_live {
                    *live_cnt_by_tuple.entry((*cin, *cout, *ccr)).or_insert(0) += 1;
                }
                let mut s_cnt_by_tuple: HashMap<(u32, u32, u32), usize> = HashMap::new();
                let mut i_wids_by_tuple: HashMap<(u32, u32, u32), Vec<usize>> = HashMap::new();
                for it in &items {
                    if self.work_plans.contains_key(&it.item_idx) {
                        continue;
                    }
                    let t = (it.input_tokens, it.output_tokens, it.cache_read_tokens);
                    if it.has_entry_id {
                        *s_cnt_by_tuple.entry(t).or_insert(0) += 1;
                    } else {
                        i_wids_by_tuple.entry(t).or_default().push(it.item_idx);
                    }
                }
                let mut arch_linked_by_tuple: HashMap<
                    (u32, u32, u32),
                    VecDeque<ArchivedLinkedOwner>,
                > = HashMap::new();
                let mut counterless_arch_linked: Vec<ArchivedLinkedOwner> = Vec::new();
                for owner in std::mem::take(&mut archived_linked_owners) {
                    if let Some(t) = owner.counters {
                        arch_linked_by_tuple.entry(t).or_default().push_back(owner);
                    } else {
                        counterless_arch_linked.push(owner);
                    }
                }
                let arch_linked_init_counts: HashMap<(u32, u32, u32), usize> = arch_linked_by_tuple
                    .iter()
                    .map(|(&t, q)| (t, q.len()))
                    .collect();
                for (t, &s_cnt) in &s_cnt_by_tuple {
                    if s_cnt == 0 {
                        continue;
                    }
                    let i_wids = match i_wids_by_tuple.get(t) {
                        Some(v) if !v.is_empty() => v,
                        _ => continue,
                    };
                    let live_avail = live_cnt_by_tuple.get(t).copied().unwrap_or(0);
                    if s_cnt + i_wids.len() <= live_avail {
                        continue;
                    }
                    let divert_n = (s_cnt + i_wids.len() - live_avail).min(i_wids.len());
                    for &wid in i_wids.iter().take(divert_n) {
                        let Some(owner) = arch_linked_by_tuple
                            .get_mut(t)
                            .and_then(VecDeque::pop_front)
                        else {
                            break;
                        };
                        record_linked_alias_turn_for_wid(
                            wid,
                            session_id,
                            base_fp,
                            &owner.aliases,
                            &mut self.matched_idless_turn_by_wid,
                            &mut self.non_unique_turn_wids,
                        );
                        claim_archived_linked_owner_on_conn(
                            tx,
                            GROK_DATA_SOURCE,
                            &owner,
                            &mut self.claimed_dedup_ids,
                            &mut self.retired_occupied_ids,
                        )?;
                        if arch_linked_init_counts.get(t).copied().unwrap_or(0) > 1 {
                            self.non_unique_turn_wids.insert(wid);
                        }
                        self.event_has_existing_real_model
                            .insert(scan.work_items[wid].ev_idx);
                        self.work_plans.insert(
                            wid,
                            GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                        );
                    }
                }
                let mut rebuilt = counterless_arch_linked;
                for q in arch_linked_by_tuple.into_values() {
                    rebuilt.extend(q);
                }
                rebuilt.sort_by(|a, b| a.owner_id.cmp(&b.owner_id));
                archived_linked_owners = rebuilt;
            }

            let items_for_exact_live: Vec<FallbackGroupItem> = items
                .iter()
                .filter(|it| !self.work_plans.contains_key(&it.item_idx))
                .cloned()
                .collect();
            let (exact_live, used_live, contested_live_wids) =
                match_exact_live_fallback_group_with_contention(&items_for_exact_live, &all_live);
            for lid in &used_live {
                self.claimed_live_fallback_ids.insert(lid.clone());
            }
            let mut contested_live_tuples: HashSet<(u32, u32, u32)> = HashSet::new();
            for wid in contested_live_wids {
                contested_live_tuples.insert((
                    scan.work_items[wid].cin,
                    scan.work_items[wid].cout,
                    scan.work_items[wid].ccr,
                ));
                self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
            }
            for (wid, live_id) in exact_live {
                for linked_old in list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, &live_id)?
                {
                    self.claimed_dedup_ids.insert(linked_old.clone());
                    self.retired_occupied_ids.insert(linked_old);
                }
                if !scan.work_items[wid].has_entry_id && scan.disputed_escape_ids.contains(&live_id)
                {
                    self.disputed_escape_bound_by_wid
                        .insert(wid, live_id.clone());
                } else {
                    self.event_has_existing_real_model
                        .insert(scan.work_items[wid].ev_idx);
                }
                self.work_plans
                    .insert(wid, GrokWorkPlan::BindLiveFallback(live_id));
            }

            let mut unclaimed_bounds = self.reserve_exact_archive_for_group(
                scan,
                base_fp,
                model,
                wids,
                &mut archived_linked_owners,
            )?;
            if !contested_live_tuples.is_empty() {
                unclaimed_bounds.retain(|(bid, bsem)| {
                    if parse_dedup_counters(bsem)
                        .is_some_and(|t| contested_live_tuples.contains(&t))
                    {
                        self.claimed_dedup_ids.insert(bid.clone());
                        false
                    } else {
                        true
                    }
                });
                for (aid, _, ac) in get_unclaimed_grok_archived_fallback_cached(
                    tx,
                    &mut self.archived_fb_cache_by_fp,
                    session_id,
                    base_fp,
                    model,
                    &self.claimed_dedup_ids,
                )? {
                    if ac.is_some_and(|t| contested_live_tuples.contains(&t)) {
                        self.claimed_dedup_ids.insert(aid);
                    }
                }
            }
            let rem_items: Vec<FallbackGroupItem> = items
                .into_iter()
                .filter(|it| !self.work_plans.contains_key(&it.item_idx))
                .collect();
            if rem_items.is_empty() {
                continue;
            }
            let archived_fb_probe = get_unclaimed_grok_archived_fallback_cached(
                tx,
                &mut self.archived_fb_cache_by_fp,
                session_id,
                base_fp,
                model,
                &self.claimed_dedup_ids,
            )?;
            let mut any_unclaimed_legacy_alias = false;
            for it in &rem_items {
                if !it.has_entry_id
                    && has_unclaimed_legacy_prune_alias_on_conn(
                        tx,
                        GROK_DATA_SOURCE,
                        &scan.work_items[it.item_idx].alias_base,
                        &self.consumed_legacy_aliases,
                        &self.claimed_dedup_ids,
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

            let unmatched_linked: Vec<&(String, u32, u32, u32)> = linked_owners
                .iter()
                .filter(|(oid, ..)| !used_linked_owners.contains(oid))
                .collect();
            let unmatched_live_count = all_live
                .iter()
                .filter(|(id, ..)| !used_live.contains(id))
                .count();
            let items_for_real_pool: Vec<FallbackGroupItem> = if !unmatched_linked.is_empty()
                && rem_items.iter().any(|it| !it.has_entry_id)
            {
                let (rem_stable, rem_idless): (Vec<_>, Vec<_>) =
                    rem_items.into_iter().partition(|it| it.has_entry_id);
                if rem_idless.len() == 1
                    && unmatched_linked.len() == 1
                    && unmatched_live_count == 0
                    && !has_unclaimed_archived
                {
                    let owner_id = unmatched_linked[0].0.clone();
                    self.claimed_dedup_ids.insert(owner_id.clone());
                    let linked_aliases = match live_linked_aliases_cache.remove(&owner_id) {
                        Some(a) => a,
                        None => list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, &owner_id)?,
                    };
                    record_linked_alias_turn_for_wid(
                        rem_idless[0].item_idx,
                        session_id,
                        base_fp,
                        &linked_aliases,
                        &mut self.matched_idless_turn_by_wid,
                        &mut self.non_unique_turn_wids,
                    );
                    for linked_old in linked_aliases {
                        self.claimed_dedup_ids.insert(linked_old.clone());
                        self.retired_occupied_ids.insert(linked_old);
                    }
                    self.event_has_existing_real_model
                        .insert(scan.work_items[rem_idless[0].item_idx].ev_idx);
                    self.work_plans.insert(
                        rem_idless[0].item_idx,
                        GrokWorkPlan::BindLiveLinkedOwner(owner_id),
                    );
                } else {
                    for it in rem_idless {
                        self.work_plans.insert(it.item_idx, GrokWorkPlan::Ambiguous);
                    }
                }
                rem_stable
            } else {
                rem_items
            };

            let mut arch_real_occupied: HashSet<String> = archived_fb_probe
                .iter()
                .map(|(id, ..)| id.clone())
                .collect();
            for (id, _) in &unclaimed_bounds {
                arch_real_occupied.insert(id.clone());
            }
            let empty_set: HashSet<String> = HashSet::new();
            let extra_ref = self
                .extra_occupied_by_group
                .get(&(base_fp.clone(), model.clone()))
                .unwrap_or(&empty_set);
            let group_assigned = finish_joint_fallback_group(
                &items_for_real_pool,
                &all_live,
                &used_live,
                &[
                    &self.retired_occupied_ids,
                    &self.claimed_dedup_ids,
                    extra_ref,
                    &arch_real_occupied,
                    &self.reserved_pending_ids,
                ],
                has_unclaimed_archived,
                |r| format!("grok_session:{session_id}:fallback:{base_fp}#{r}:{model}"),
            );
            for (wid, outcome) in group_assigned {
                match outcome {
                    JointFallbackOutcome::BindLive(live_id) => {
                        self.claimed_live_fallback_ids.insert(live_id.clone());
                        for linked_old in
                            list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, &live_id)?
                        {
                            self.claimed_dedup_ids.insert(linked_old.clone());
                            self.retired_occupied_ids.insert(linked_old);
                        }
                        if !scan.work_items[wid].has_entry_id
                            && scan.disputed_escape_ids.contains(&live_id)
                        {
                            self.disputed_escape_bound_by_wid
                                .insert(wid, live_id.clone());
                        } else {
                            self.event_has_existing_real_model
                                .insert(scan.work_items[wid].ev_idx);
                        }
                        self.work_plans
                            .insert(wid, GrokWorkPlan::BindLiveFallback(live_id));
                    }
                    JointFallbackOutcome::UnboundFresh(fresh_id) => {
                        if !scan.work_items[wid].has_entry_id {
                            self.reserved_pending_ids.insert(fresh_id.clone());
                            self.unbound_fresh_ids.insert(wid, fresh_id);
                        }
                    }
                    JointFallbackOutcome::Ambiguous => {
                        self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                    }
                }
            }
        }

        // Phase 1C-legacy（Pass-10 P1 #6）：跨同 `(created_at, model)` 联合 1 对 1 认领旧版存活 `idx` 行
        // （`grok_session:{sid}:idx<N>:{model}`），支持多条等计数旧 `idx` 行逐一配对迁移，绝不重复双插。
        {
            let legacy_idx_prefix = format!("grok_session:{session_id}:idx");
            let legacy_idx_upper = binary_prefix_upper_bound(&legacy_idx_prefix);
            let mut legacy_cand_groups: HashMap<(i64, String), Vec<usize>> = HashMap::new();
            for (wid, it) in scan.work_items.iter().enumerate() {
                if self.work_plans.contains_key(&wid)
                    || self.upgrading_unknown_by_event.contains(&it.ev_idx)
                {
                    continue;
                }
                legacy_cand_groups
                    .entry((events[it.ev_idx].created_at, it.model.clone()))
                    .or_default()
                    .push(wid);
            }
            for ((created_at, model), cand_wids) in legacy_cand_groups {
                let legacy_rows: Vec<(String, u32, u32, u32)> = {
                    let mut stmt = tx.prepare_cached(
                        "SELECT l.request_id, l.input_tokens, l.output_tokens, l.cache_read_tokens
                     FROM proxy_request_logs l
                     WHERE l.data_source = 'grok_session'
                       AND +l.model = ?1
                       AND l.created_at = ?2
                       AND l.request_id >= ?3
                       AND l.request_id < ?4
                       AND NOT EXISTS (
                           SELECT 1 FROM session_usage_dedup d
                           WHERE d.data_source = 'grok_session'
                             AND d.request_id = l.request_id
                             AND d.has_entry_id = 1
                       )
                     ORDER BY l.request_id",
                    )?;
                    let mapped = stmt
                        .query_map(
                            rusqlite::params![
                                &model,
                                created_at,
                                &legacy_idx_prefix,
                                &legacy_idx_upper
                            ],
                            |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, i64>(1)?.max(0) as u32,
                                    r.get::<_, i64>(2)?.max(0) as u32,
                                    r.get::<_, i64>(3)?.max(0) as u32,
                                ))
                            },
                        )?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| {
                            AppError::Database(format!("联合查询 Grok 旧版 idx 存活行失败: {e}"))
                        })?;
                    mapped
                        .into_iter()
                        .filter(|(id, ..)| {
                            is_genuine_grok_legacy_idx_key(id, session_id, &model)
                                && !self.claimed_live_fallback_ids.contains(id)
                                && !self.claimed_dedup_ids.contains(id)
                        })
                        .collect()
                };
                if legacy_rows.is_empty() {
                    continue;
                }

                let mut used_leg: HashSet<String> = HashSet::new();
                let mut by_counters: HashMap<(u32, u32, u32), Vec<usize>> = HashMap::new();
                for &wid in &cand_wids {
                    let it = &scan.work_items[wid];
                    by_counters
                        .entry((it.cin, it.cout, it.ccr))
                        .or_default()
                        .push(wid);
                }
                for ((cin, cout, ccr), tuple_wids) in by_counters {
                    let matching_leg: Vec<String> = legacy_rows
                        .iter()
                        .filter(|(id, lin, lout, lcr)| {
                            !used_leg.contains(id) && *lin == cin && *lout == cout && *lcr == ccr
                        })
                        .map(|(id, ..)| id.clone())
                        .collect();
                    if matching_leg.is_empty() {
                        continue;
                    }
                    let mixed_id_presence = tuple_wids.len() > matching_leg.len()
                        && tuple_wids.iter().any(|&w| scan.work_items[w].has_entry_id)
                        && tuple_wids.iter().any(|&w| !scan.work_items[w].has_entry_id);
                    if mixed_id_presence {
                        for wid in tuple_wids {
                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                        }
                        for lid in matching_leg {
                            used_leg.insert(lid);
                        }
                    } else {
                        for (&wid, lid) in tuple_wids.iter().zip(matching_leg) {
                            used_leg.insert(lid.clone());
                            self.claimed_live_fallback_ids.insert(lid.clone());
                            if model == "unknown" {
                                self.reserved_unknown_ids.insert(lid.clone());
                            } else {
                                self.event_has_existing_real_model
                                    .insert(scan.work_items[wid].ev_idx);
                            }
                            self.work_plans
                                .insert(wid, GrokWorkPlan::BindLiveLegacyIdx(lid));
                        }
                    }
                }

                let rem_wids: Vec<usize> = cand_wids
                    .into_iter()
                    .filter(|wid| !self.work_plans.contains_key(wid))
                    .collect();
                let rem_leg: Vec<String> = legacy_rows
                    .into_iter()
                    .filter(|(id, ..)| !used_leg.contains(id))
                    .map(|(id, ..)| id)
                    .collect();
                if model != "unknown" && !rem_wids.is_empty() && !rem_leg.is_empty() {
                    if rem_wids.len() == 1 && rem_leg.len() == 1 {
                        let wid = rem_wids[0];
                        let lid = rem_leg[0].clone();
                        self.claimed_live_fallback_ids.insert(lid.clone());
                        self.event_has_existing_real_model
                            .insert(scan.work_items[wid].ev_idx);
                        self.work_plans
                            .insert(wid, GrokWorkPlan::BindLiveLegacyIdx(lid));
                    } else {
                        for wid in rem_wids {
                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
