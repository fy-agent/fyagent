use super::*;

// 共享单组精确归档预留辅助：在低置信度单例存活计数修正前先消费精确计数的已归档关联所有者、
// `prune_bound` 与受自身归档预算约束的 `legacy_alias`（Pass-9 P1 #4 & Pass-14 P1 #3/#5/#8）。

impl Resolution {
    pub(super) fn reserve_exact_archive_for_group(
        &mut self,
        scan: &Scan<'_>,
        base_fp: &str,
        model: &str,
        wids: &[usize],
        archived_linked_owners: &mut Vec<ArchivedLinkedOwner>,
    ) -> Result<Vec<(String, String)>, AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        // 1) 无 ID 项优先按 O(1) 计数分桶认领精确计数的已归档关联稳定所有者（Pass-14 P1 #3/#5/#8 & Pass-30 P2 #13）
        if !archived_linked_owners.is_empty() {
            let mut exact_owners_by_tuple: HashMap<(u32, u32, u32), VecDeque<ArchivedLinkedOwner>> =
                HashMap::new();
            let mut counterless_owners: Vec<ArchivedLinkedOwner> = Vec::new();
            for owner in std::mem::take(archived_linked_owners) {
                if let Some(tuple) = owner.counters {
                    exact_owners_by_tuple
                        .entry(tuple)
                        .or_default()
                        .push_back(owner);
                } else {
                    counterless_owners.push(owner);
                }
            }
            let owner_init_counts: HashMap<(u32, u32, u32), usize> = exact_owners_by_tuple
                .iter()
                .map(|(&t, q)| (t, q.len()))
                .collect();
            for &wid in wids {
                if self.work_plans.contains_key(&wid) {
                    continue;
                }
                let it = &scan.work_items[wid];
                if it.has_entry_id {
                    continue;
                }
                let target_counters = (it.cin, it.cout, it.ccr);
                if let Some(owner) = exact_owners_by_tuple
                    .get_mut(&target_counters)
                    .and_then(VecDeque::pop_front)
                {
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
                    if owner_init_counts
                        .get(&target_counters)
                        .copied()
                        .unwrap_or(0)
                        > 1
                    {
                        self.non_unique_turn_wids.insert(wid);
                    }
                    if model != "unknown" {
                        self.event_has_existing_real_model.insert(it.ev_idx);
                    }
                    self.work_plans.insert(
                        wid,
                        GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                }
            }
            let mut rebuilt_owners = counterless_owners;
            for q in exact_owners_by_tuple.into_values() {
                rebuilt_owners.extend(q);
            }
            rebuilt_owners.sort_by(|a, b| a.owner_id.cmp(&b.owner_id));
            *archived_linked_owners = rebuilt_owners;
        }

        // 2) 单次加载 `prune_bound` 并按 `(in, out, cr)` 建立 O(1) 队列（Pass-30 P1 #7 & P2 #13）：
        //    无 ID 项先按队列 `pop_front` 1 对 1 认领，剩余队列直接复用于第 4 步稳定认领方竞争消解！
        let bound_prefix_exact = format!("grok_session_prune_bound:{base_fp}:{model}:");
        let raw_bounds_pool = list_unclaimed_prune_bound_dedup_on_conn(
            tx,
            GROK_DATA_SOURCE,
            &bound_prefix_exact,
            &self.claimed_dedup_ids,
        )?;
        let mut bounds_by_tuple: HashMap<(u32, u32, u32), VecDeque<(String, String)>> =
            HashMap::new();
        let mut unparsed_bounds: Vec<(String, String)> = Vec::new();
        for (req_id, sem) in raw_bounds_pool {
            if let Some(tuple) = parse_dedup_counters(&sem) {
                bounds_by_tuple
                    .entry(tuple)
                    .or_default()
                    .push_back((req_id, sem));
            } else {
                unparsed_bounds.push((req_id, sem));
            }
        }
        let bound_init_counts: HashMap<(u32, u32, u32), usize> =
            bounds_by_tuple.iter().map(|(&t, q)| (t, q.len())).collect();
        for &wid in wids {
            if self.work_plans.contains_key(&wid) {
                continue;
            }
            let it = &scan.work_items[wid];
            if it.has_entry_id {
                continue;
            }
            let tuple = (it.cin, it.cout, it.ccr);
            if let Some((claimed_req_id, _)) = bounds_by_tuple
                .get_mut(&tuple)
                .and_then(VecDeque::pop_front)
            {
                self.claimed_dedup_ids.insert(claimed_req_id.clone());
                if scan.disputed_escape_ids.contains(&claimed_req_id) {
                    self.disputed_escape_bound_by_wid
                        .insert(wid, claimed_req_id);
                } else {
                    if let Some((slot, _)) =
                        extract_grok_fallback_turn_slot(session_id, &claimed_req_id, base_fp)
                    {
                        self.matched_idless_turn_by_wid.insert(wid, slot);
                    }
                    if bound_init_counts.get(&tuple).copied().unwrap_or(0) > 1 {
                        self.non_unique_turn_wids.insert(wid);
                    }
                    if model != "unknown" {
                        self.event_has_existing_real_model.insert(it.ev_idx);
                    }
                }
                self.work_plans.insert(
                    wid,
                    GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                );
            }
        }

        // 2b) Pass-16 P1 #1, Pass-29 P2 #18 & Pass-30 P2 #13：按计数元组 O(1) 分桶认领普通 `has_entry_id = 0` 归档回退行！
        let exact_arch_pool = get_unclaimed_grok_archived_fallback_cached(
            tx,
            &mut self.archived_fb_cache_by_fp,
            session_id,
            base_fp,
            model,
            &self.claimed_dedup_ids,
        )?;
        let mut arch_by_tuple: HashMap<(u32, u32, u32), VecDeque<ArchivedFallbackDedupRow>> =
            HashMap::new();
        let mut counterless_arch: Vec<ArchivedFallbackDedupRow> = Vec::new();
        for row in exact_arch_pool {
            if let Some(tuple) = row.2 {
                arch_by_tuple.entry(tuple).or_default().push_back(row);
            } else {
                counterless_arch.push(row);
            }
        }
        if !arch_by_tuple.is_empty() {
            for &already_wid in wids {
                if !scan.work_items[already_wid].has_entry_id
                    && matches!(
                        self.work_plans.get(&already_wid),
                        Some(GrokWorkPlan::BindLiveFallback(_))
                    )
                {
                    let already_tuple = (
                        scan.work_items[already_wid].cin,
                        scan.work_items[already_wid].cout,
                        scan.work_items[already_wid].ccr,
                    );
                    if arch_by_tuple
                        .get(&already_tuple)
                        .is_some_and(|q| !q.is_empty())
                    {
                        self.non_unique_turn_wids.insert(already_wid);
                    }
                }
            }
            let mut by_tuple: BTreeMap<(u32, u32, u32), Vec<usize>> = BTreeMap::new();
            for &wid in wids {
                if self.work_plans.contains_key(&wid) {
                    continue;
                }
                let it = &scan.work_items[wid];
                by_tuple
                    .entry((it.cin, it.cout, it.ccr))
                    .or_default()
                    .push(wid);
            }
            for (tuple, tuple_wids) in by_tuple {
                let avail_n = arch_by_tuple.get(&tuple).map_or(0, VecDeque::len);
                if avail_n == 0 {
                    continue;
                }
                let is_ambig_arch_choice = avail_n > 1;
                let has_competing_stable = tuple_wids.len() > avail_n
                    && tuple_wids.iter().any(|&w| scan.work_items[w].has_entry_id);
                if has_competing_stable {
                    for wid in tuple_wids {
                        self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                    }
                    if let Some(q) = arch_by_tuple.get_mut(&tuple) {
                        while let Some((old_id, _, _)) = q.pop_front() {
                            self.claimed_dedup_ids.insert(old_id);
                        }
                    }
                } else {
                    let take_n = tuple_wids.len().min(avail_n);
                    let Some(q) = arch_by_tuple.get_mut(&tuple) else {
                        continue;
                    };
                    for &wid in tuple_wids.iter().take(take_n) {
                        let Some((old_dedup_id, _, _)) = q.pop_front() else {
                            break;
                        };
                        self.claimed_dedup_ids.insert(old_dedup_id.clone());
                        let is_escape = !scan.work_items[wid].has_entry_id
                            && scan.disputed_escape_ids.contains(&old_dedup_id);
                        if is_escape {
                            self.disputed_escape_bound_by_wid
                                .insert(wid, old_dedup_id.clone());
                        } else {
                            if !scan.work_items[wid].has_entry_id {
                                if let Some((slot, _)) = extract_grok_fallback_turn_slot(
                                    session_id,
                                    &old_dedup_id,
                                    base_fp,
                                ) {
                                    self.matched_idless_turn_by_wid.insert(wid, slot);
                                }
                                if is_ambig_arch_choice {
                                    self.non_unique_turn_wids.insert(wid);
                                }
                            }
                            if model != "unknown" {
                                self.event_has_existing_real_model
                                    .insert(scan.work_items[wid].ev_idx);
                            }
                        }
                        self.work_plans.insert(
                            wid,
                            GrokWorkPlan::ArchivedFallbackSkip {
                                promote_from: scan.work_items[wid]
                                    .has_entry_id
                                    .then_some(old_dedup_id),
                            },
                        );
                    }
                }
            }
        }

        // 3) Pass-14 P1 #8：先扣除本组自身已拥有的剩余归档回退行与关联稳定所有者，仅对超出预算的无 ID 项消费跨指纹同秒 `legacy_alias`！
        let rem_exact_arch_count: usize = arch_by_tuple.values().map(VecDeque::len).sum();
        let pre_arch_fb_len = counterless_arch.len() + rem_exact_arch_count;
        let unplanned_idless = wids
            .iter()
            .filter(|&&wid| {
                !self.work_plans.contains_key(&wid) && !scan.work_items[wid].has_entry_id
            })
            .count();
        let mut rem_legacy_budget =
            unplanned_idless.saturating_sub(pre_arch_fb_len + archived_linked_owners.len());
        if rem_legacy_budget > 0 {
            for &wid in wids {
                if rem_legacy_budget == 0 {
                    break;
                }
                if self.work_plans.contains_key(&wid) {
                    continue;
                }
                let it = &scan.work_items[wid];
                if it.has_entry_id {
                    continue;
                }
                let prune_bound_id = format!(
                    "grok_session_prune_bound:{base_fp}:{model}:{}:{}:{}",
                    it.cin, it.cout, it.ccr
                );
                let idless_alias_count = scan
                    .idless_alias_counts
                    .get(&it.alias_base)
                    .copied()
                    .unwrap_or(0);
                let bind_unique = (idless_alias_count == 1).then_some(prune_bound_id.as_str());
                if try_consume_legacy_prune_alias_on_conn(
                    tx,
                    GROK_DATA_SOURCE,
                    &it.alias_base,
                    bind_unique,
                    &mut self.consumed_legacy_aliases,
                    &mut self.claimed_dedup_ids,
                )? {
                    rem_legacy_budget -= 1;
                    if model != "unknown" {
                        self.event_has_existing_real_model.insert(it.ev_idx);
                    }
                    self.work_plans.insert(
                        wid,
                        GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                }
            }
        }

        // 4) 稳定 ID 成组消解竞争后再精确认领并晋升 `prune_bound`（Pass-14 P1 #3 & Pass-30 P1 #7 / P2 #12 / P2 #13）：
        //    当多个稳定 prompt 争夺同一计数元组下不足的 `prune_bound`（如 `[p:M(40/10), q:M(40/10)]` 争夺单条 `M(40/10)`）时，
        //    对称保持 `Ambiguous` 并预留该 `prune_bound` 而不发生任何偏袒首行的不可逆晋升或转发！
        if !bounds_by_tuple.is_empty() {
            let rank0_fb = format!("grok_session:{session_id}:fallback:{base_fp}:{model}");
            let ranked_fb_prefix = format!("grok_session:{session_id}:fallback:{base_fp}#");
            let model_fb_suffix = format!(":{model}");
            let mut stable_by_tuple: BTreeMap<(u32, u32, u32), Vec<usize>> = BTreeMap::new();
            for &wid in wids {
                if self.work_plans.contains_key(&wid) {
                    continue;
                }
                let it = &scan.work_items[wid];
                if it.stable_req_id.is_some() {
                    stable_by_tuple
                        .entry((it.cin, it.cout, it.ccr))
                        .or_default()
                        .push(wid);
                }
            }
            for (tuple, tuple_stable_wids) in stable_by_tuple {
                let avail_bounds = bounds_by_tuple.get(&tuple).map_or(0, VecDeque::len);
                if avail_bounds == 0 {
                    continue;
                }
                if tuple_stable_wids.len() > avail_bounds || avail_bounds > 1 {
                    if tuple_stable_wids.len() > avail_bounds {
                        if let Some(q) = bounds_by_tuple.get_mut(&tuple) {
                            while let Some((leg_req_id, _)) = q.pop_front() {
                                self.claimed_dedup_ids.insert(leg_req_id);
                            }
                        }
                    }
                    for wid in tuple_stable_wids {
                        self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                    }
                } else if let Some((leg_req_id, matched_sem)) = bounds_by_tuple
                    .get_mut(&tuple)
                    .and_then(VecDeque::pop_front)
                {
                    let wid = tuple_stable_wids[0];
                    let it = &scan.work_items[wid];
                    let Some(ref stable_id) = it.stable_req_id else {
                        continue;
                    };
                    let rev_fb_alias = if leg_req_id == rank0_fb
                        || matches_ranked_dedup_key(
                            &leg_req_id,
                            &ranked_fb_prefix,
                            &[model_fb_suffix.as_str()],
                        ) {
                        leg_req_id.clone()
                    } else {
                        allocate_free_fallback_alias_on_conn(
                            tx,
                            GROK_DATA_SOURCE,
                            &rank0_fb,
                            |r| format!("grok_session:{session_id}:fallback:{base_fp}#{r}:{model}"),
                            &[
                                &self.retired_occupied_ids,
                                &self.claimed_dedup_ids,
                                &self.claimed_live_fallback_ids,
                                &self.reserved_pending_ids,
                            ],
                        )?
                    };
                    promote_prune_bound_to_stable_on_conn(
                        tx,
                        GROK_DATA_SOURCE,
                        &leg_req_id,
                        &matched_sem,
                        stable_id,
                        &it.pos_semantic_id,
                        Some(&rev_fb_alias),
                        (it.cin, it.cout, it.ccr),
                        &mut self.claimed_dedup_ids,
                    )?;
                    transfer_grok_turn_provenance_on_promotion_on_conn(
                        tx,
                        session_id,
                        base_fp,
                        &leg_req_id,
                        Some(&rev_fb_alias),
                        stable_id,
                        model,
                        (it.cin, it.cout, it.ccr),
                        &mut self.transferred_slot_to_stable_pairs,
                    )?;
                    self.retired_occupied_ids.insert(rev_fb_alias);
                    if model != "unknown" {
                        self.event_has_existing_real_model.insert(it.ev_idx);
                    }
                    self.work_plans.insert(
                        wid,
                        GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                }
            }
        }
        let mut rem_unclaimed_bounds = unparsed_bounds;
        for q in bounds_by_tuple.into_values() {
            rem_unclaimed_bounds.extend(q);
        }
        rem_unclaimed_bounds.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(rem_unclaimed_bounds)
    }
}

impl Resolution {
    pub(super) fn reserve_unknown(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        // Phase 1A：先消解所有 `model == "unknown"` 碰撞组（含稳定 ID 与无 ID），
        // 并锁定仍被本轮 continuing unknown 占用的存活行到 `reserved_unknown_ids`。
        for ((base_fp, model), wids) in &scan.groups_by_fp_model {
            if model != "unknown" {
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
            let (exact_live, used_live_1a, contested_1a) =
                match_exact_live_fallback_group_with_contention(&items, &all_live);
            for wid in contested_1a {
                self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
            }
            for lid in &used_live_1a {
                self.reserved_unknown_ids.insert(lid.clone());
                self.claimed_live_fallback_ids.insert(lid.clone());
            }
            for (wid, live_id) in exact_live {
                for linked_old in list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, &live_id)?
                {
                    self.claimed_dedup_ids.insert(linked_old.clone());
                    self.retired_occupied_ids.insert(linked_old);
                }
                self.work_plans
                    .insert(wid, GrokWorkPlan::BindLiveFallback(live_id));
            }
            let mut linked_by_tuple_1a: HashMap<(u32, u32, u32), VecDeque<String>> = HashMap::new();
            for (oid, cin, cout, ccr) in &linked_owners {
                linked_by_tuple_1a
                    .entry((*cin, *cout, *ccr))
                    .or_default()
                    .push_back(oid.clone());
            }
            for it in &items {
                if it.has_entry_id || self.work_plans.contains_key(&it.item_idx) {
                    continue;
                }
                let tuple = (it.input_tokens, it.output_tokens, it.cache_read_tokens);
                if let Some(owner_id) = linked_by_tuple_1a
                    .get_mut(&tuple)
                    .and_then(VecDeque::pop_front)
                {
                    self.reserved_unknown_ids.insert(owner_id.clone());
                    self.claimed_dedup_ids.insert(owner_id.clone());
                    for linked_old in
                        list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, &owner_id)?
                    {
                        self.claimed_dedup_ids.insert(linked_old.clone());
                        self.retired_occupied_ids.insert(linked_old);
                    }
                    self.work_plans
                        .insert(it.item_idx, GrokWorkPlan::BindLiveLinkedOwner(owner_id));
                }
            }

            // Phase 1A 仅绑定具备**精确计数器**匹配的存活/已归档 `unknown` 行以锁定 continuing `reserved_unknown_ids`；
            // 非精确 `unknown` 修正延后至 Phase 2E 跨模型精确真实轮次回滚检查之后（Phase 2F）执行，
            // 严禁在 `[M=200, U=10] -> [U=200]` 中抢先把回滚项 `U=200` 误改写到无关存活占位 `U=10` 上（Pass-17 P1 #4）！
            let _ = self.reserve_exact_archive_for_group(
                scan,
                base_fp,
                model,
                wids,
                &mut archived_linked_owners,
            )?;
        }
        Ok(())
    }
}
