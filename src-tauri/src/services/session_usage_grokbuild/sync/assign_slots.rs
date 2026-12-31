use super::*;

impl Resolution {
    pub(super) fn assign_slots(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        // Phase 2G（Pass-17 P1 #2, Pass-18 P1 #3, Pass-18 P2 #2 & Pass-31 P1 #6/#7/#8/#9 / P2 #15）：
        // 按**事件轮次（turn）粒度**统一分配所有新鲜无 ID 回退槽位与主键：
        // 1) 严格跳过事件内已判定 `Ambiguous` / `SuppressedPlaceholderSkip` 的条目及曾因兄弟争议独立落库的 `disputed_escape` 越界兄弟（Pass-31 P2 #15），
        //    绝不把 `Ambiguous` 兄弟误当作无槽位已匹配兄弟连累已知净新模型，也绝不把越界临时槽位反向继承给争议兄弟；
        // 2) 在此仅确定 `chosen_slot` 与 `unbound_fresh_ids`，将覆盖起源剩余预算对账统一交由紧随其后的权威起源联合分配器原子执行！
        let fb_session_prefix = format!("grok_session:{session_id}:fallback:");
        let mut in_mem_occupied_by_fp: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for k in self
            .retired_occupied_ids
            .iter()
            .chain(self.claimed_dedup_ids.iter())
        {
            let Some(after_fb) = k.strip_prefix(&fb_session_prefix) else {
                continue;
            };
            let Some((fp_and_rank, model_part)) = after_fb.split_once(':') else {
                continue;
            };
            if model_part.is_empty() {
                continue;
            }
            let fp = match fp_and_rank.split_once('#') {
                Some((base, rank_digits))
                    if !base.is_empty()
                        && !rank_digits.is_empty()
                        && rank_digits.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    base
                }
                None if !fp_and_rank.is_empty() => fp_and_rank,
                _ => continue,
            };
            in_mem_occupied_by_fp
                .entry(fp.to_string())
                .or_default()
                .push((format!("{fb_session_prefix}{fp_and_rank}"), k.clone()));
        }

        struct AssignedIdlessTurn {
            base_fp: String,
            chosen_slot: String,
            fresh_wids: Vec<usize>,
            matched_sibs: Vec<usize>,
        }
        let mut assigned_idless_turns: Vec<AssignedIdlessTurn> = Vec::new();

        for (base_fp, ev_indices) in &scan.events_by_fp {
            let mut fresh_wids_by_event: Vec<(usize, Vec<usize>, Vec<usize>)> = Vec::new();
            for &ev_idx in ev_indices {
                let Some(wids) = scan.work_ids_by_event.get(&ev_idx) else {
                    continue;
                };
                let mut fresh_idless: Vec<usize> = Vec::new();
                let mut matched_idless: Vec<usize> = Vec::new();
                for &wid in wids {
                    if !scan.work_items[wid].has_entry_id {
                        if matches!(
                            self.work_plans.get(&wid),
                            Some(GrokWorkPlan::Ambiguous | GrokWorkPlan::SuppressedPlaceholderSkip)
                        ) || self.disputed_escape_bound_by_wid.contains_key(&wid)
                        {
                            continue;
                        }
                        let is_fresh = !self.work_plans.contains_key(&wid)
                            || matches!(
                                self.work_plans.get(&wid),
                                Some(
                                    GrokWorkPlan::ProceedFresh { .. }
                                        | GrokWorkPlan::ArchivedUnderUnknownSkip { .. }
                                        | GrokWorkPlan::BindLiveLegacyIdx(_)
                                )
                            );
                        if is_fresh {
                            fresh_idless.push(wid);
                        } else {
                            matched_idless.push(wid);
                        }
                    }
                }
                if !fresh_idless.is_empty() {
                    fresh_wids_by_event.push((ev_idx, fresh_idless, matched_idless));
                }
            }
            if fresh_wids_by_event.is_empty() {
                continue;
            }

            let rank0_prefix = format!("grok_session:{session_id}:fallback:{base_fp}:");
            let rank0_upper = binary_prefix_upper_bound(&rank0_prefix);
            let ranked_prefix = format!("grok_session:{session_id}:fallback:{base_fp}#");
            let ranked_upper = binary_prefix_upper_bound(&ranked_prefix);

            let mut db_occupied_keys: HashSet<String> = HashSet::new();
            let mut db_occupied_turn_slots: HashSet<String> = HashSet::new();
            let mut occupied_keys_by_slot: HashMap<String, HashSet<String>> = HashMap::new();
            {
                let mut stmt = tx.prepare_cached(
                    "SELECT request_id FROM proxy_request_logs
                 WHERE data_source = 'grok_session' AND request_id >= ?1 AND request_id < ?2
                 UNION ALL
                 SELECT request_id FROM proxy_request_logs
                 WHERE data_source = 'grok_session' AND request_id >= ?3 AND request_id < ?4",
                )?;
                let live_keys = stmt
                    .query_map(
                        rusqlite::params![
                            &rank0_prefix,
                            &rank0_upper,
                            &ranked_prefix,
                            &ranked_upper
                        ],
                        |r| r.get::<_, String>(0),
                    )?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        AppError::Database(format!("查询 Grok 轮次存活占用槽位失败: {e}"))
                    })?;
                for k in live_keys {
                    if let Some((slot, _)) =
                        extract_grok_fallback_turn_slot(session_id, &k, base_fp)
                    {
                        occupied_keys_by_slot
                            .entry(slot.clone())
                            .or_default()
                            .insert(k.clone());
                        db_occupied_turn_slots.insert(slot);
                        db_occupied_keys.insert(k);
                    }
                }
            }
            {
                let mut stmt = tx.prepare_cached(
                    "SELECT request_id FROM session_usage_dedup
                 WHERE data_source = ?1 AND request_id >= ?2 AND request_id < ?3
                 UNION ALL
                 SELECT request_id FROM session_usage_dedup
                 WHERE data_source = ?1 AND request_id >= ?4 AND request_id < ?5",
                )?;
                let dedup_keys = stmt
                    .query_map(
                        rusqlite::params![
                            GROK_DATA_SOURCE,
                            &rank0_prefix,
                            &rank0_upper,
                            &ranked_prefix,
                            &ranked_upper
                        ],
                        |r| r.get::<_, String>(0),
                    )?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        AppError::Database(format!("查询 Grok 轮次账本占用槽位失败: {e}"))
                    })?;
                for k in dedup_keys {
                    if let Some((slot, _)) =
                        extract_grok_fallback_turn_slot(session_id, &k, base_fp)
                    {
                        occupied_keys_by_slot
                            .entry(slot.clone())
                            .or_default()
                            .insert(k.clone());
                        db_occupied_turn_slots.insert(slot);
                        db_occupied_keys.insert(k);
                    }
                }
            }
            if let Some(mem_entries) = in_mem_occupied_by_fp.get(base_fp) {
                for (slot, full_key) in mem_entries {
                    occupied_keys_by_slot
                        .entry(slot.clone())
                        .or_default()
                        .insert(full_key.clone());
                    db_occupied_turn_slots.insert(slot.clone());
                    db_occupied_keys.insert(full_key.clone());
                }
            }

            let mut bound_slot_of_wid: HashMap<usize, String> = HashMap::new();
            let mut bound_slots_by_ev: HashMap<usize, HashSet<String>> = HashMap::new();
            let mut evs_by_bound_slot: HashMap<String, HashSet<usize>> = HashMap::new();
            for &ev_idx in ev_indices {
                let Some(wids) = scan.work_ids_by_event.get(&ev_idx) else {
                    continue;
                };
                for &wid in wids {
                    if self.disputed_escape_bound_by_wid.contains_key(&wid) {
                        continue;
                    }
                    let slot_opt = match self.work_plans.get(&wid) {
                        Some(GrokWorkPlan::BindLiveFallback(live_id)) => {
                            extract_grok_fallback_turn_slot(session_id, live_id, base_fp)
                                .map(|(s, _)| s)
                        }
                        _ => self.matched_idless_turn_by_wid.get(&wid).cloned(),
                    };
                    if let Some(slot) = slot_opt {
                        bound_slot_of_wid.insert(wid, slot.clone());
                        bound_slots_by_ev
                            .entry(ev_idx)
                            .or_default()
                            .insert(slot.clone());
                        evs_by_bound_slot.entry(slot).or_default().insert(ev_idx);
                    }
                }
            }

            let mut assigned_fresh_turn_slots: HashSet<String> = HashSet::new();
            // Pass-28 P2 #14：在单指纹内维护单调递增的 `next_free_rank` 游标，避免 E 条同时间戳无 ID 轮次产生 E(E-1)/2 排名探测。
            let mut next_free_rank = 1u32;
            for (ev_idx, fresh_wids, matched_sibs) in fresh_wids_by_event {
                if matched_sibs.is_empty() {
                    self.events_without_matched_slot_in_2g.insert(ev_idx);
                }
                let chosen_slot = if !matched_sibs.is_empty() {
                    let all_sibs_unique_and_slotted = matched_sibs.iter().all(|sib_wid| {
                        bound_slot_of_wid.contains_key(sib_wid)
                            && !self.non_unique_turn_wids.contains(sib_wid)
                            && !matches!(
                                self.work_plans.get(sib_wid),
                                Some(GrokWorkPlan::Ambiguous)
                            )
                    });
                    let reusable_own_slot: Option<String> = all_sibs_unique_and_slotted
                        .then(|| bound_slots_by_ev.get(&ev_idx))
                        .flatten()
                        .and_then(|slots| {
                            if slots.len() != 1 {
                                return None;
                            }
                            let slot = slots.iter().next()?;
                            let exclusively_owned =
                                evs_by_bound_slot.get(slot).is_some_and(|owners| {
                                    owners.len() == 1 && owners.contains(&ev_idx)
                                });
                            let all_models_free = fresh_wids.iter().all(|&wid| {
                                let cand = format!("{slot}:{}", scan.work_items[wid].model);
                                !db_occupied_keys.contains(&cand)
                            });
                            (exclusively_owned
                                && !assigned_fresh_turn_slots.contains(slot)
                                && all_models_free)
                                .then(|| slot.clone())
                        });
                    match reusable_own_slot {
                        Some(own_slot) => own_slot,
                        None => {
                            for wid in fresh_wids {
                                self.unbound_fresh_ids.remove(&wid);
                                self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                            }
                            continue;
                        }
                    }
                } else {
                    let retired_own_unk_slot: Option<String> = scan
                        .work_ids_by_event
                        .get(&ev_idx)
                        .and_then(|wids| {
                            wids.iter().find_map(|wid| match self.work_plans.get(wid) {
                                Some(GrokWorkPlan::ArchivedUnderUnknownSkip {
                                    retire_unk_id: Some(unk_id),
                                    ..
                                }) => extract_grok_fallback_turn_slot(session_id, unk_id, base_fp)
                                    .filter(|(_, m)| m == "unknown")
                                    .map(|(slot, _)| (slot, unk_id.clone())),
                                _ => None,
                            })
                        })
                        .and_then(|(unk_slot, unk_id)| {
                            let only_unk_in_slot = occupied_keys_by_slot
                                .get(&unk_slot)
                                .is_none_or(|keys| keys.iter().all(|k| k == &unk_id));
                            let all_models_free = fresh_wids.iter().all(|&wid| {
                                let cand = format!("{unk_slot}:{}", scan.work_items[wid].model);
                                !db_occupied_keys.contains(&cand)
                            });
                            (only_unk_in_slot
                                && all_models_free
                                && !assigned_fresh_turn_slots.contains(&unk_slot))
                            .then_some(unk_slot)
                        });
                    if let Some(own_unk_slot) = retired_own_unk_slot {
                        own_unk_slot
                    } else {
                        let rank0_slot = format!("grok_session:{session_id}:fallback:{base_fp}");
                        if !db_occupied_turn_slots.contains(&rank0_slot)
                            && !assigned_fresh_turn_slots.contains(&rank0_slot)
                        {
                            rank0_slot
                        } else {
                            loop {
                                let r = next_free_rank;
                                next_free_rank = next_free_rank.saturating_add(1);
                                let cand_slot =
                                    format!("grok_session:{session_id}:fallback:{base_fp}#{r}");
                                if !db_occupied_turn_slots.contains(&cand_slot)
                                    && !assigned_fresh_turn_slots.contains(&cand_slot)
                                {
                                    break cand_slot;
                                }
                            }
                        }
                    }
                };
                assigned_fresh_turn_slots.insert(chosen_slot.clone());

                for &wid in &fresh_wids {
                    let it = &scan.work_items[wid];
                    let model = &it.model;
                    let final_req_id = format!("{chosen_slot}:{model}");
                    let final_sem_id = grok_semantic_id_from_fallback_req_id(
                        &final_req_id,
                        session_id,
                        base_fp,
                        model,
                    );
                    occupied_keys_by_slot
                        .entry(chosen_slot.clone())
                        .or_default()
                        .insert(final_req_id.clone());
                    db_occupied_keys.insert(final_req_id.clone());
                    self.unbound_fresh_ids.insert(wid, final_req_id.clone());
                    let bound_sem = format!(
                        "grok_session_prune_bound:{base_fp}:{model}:{}:{}:{}",
                        it.cin, it.cout, it.ccr
                    );
                    match self.work_plans.get_mut(&wid) {
                        Some(GrokWorkPlan::ProceedFresh {
                            request_id,
                            semantic_id,
                        }) => {
                            *request_id = final_req_id;
                            *semantic_id = final_sem_id;
                        }
                        Some(GrokWorkPlan::ArchivedUnderUnknownSkip {
                            request_id,
                            semantic_id,
                            ..
                        }) => {
                            *request_id = final_req_id;
                            if model != "unknown" {
                                *semantic_id = bound_sem;
                            }
                        }
                        _ => {}
                    }
                }
                assigned_idless_turns.push(AssignedIdlessTurn {
                    base_fp: base_fp.clone(),
                    chosen_slot,
                    fresh_wids,
                    matched_sibs,
                });
            }
        }

        // Pass-29 P1 #3 & Pass-31 P1 #6/#7/#8/#9 & P2 #14/#16：
        // 1) 先把本事务内延后至 Phase 3 执行的 `ArchivedFallbackSkip { promote_from: Some(old_id) }` 归档溯源及已接受存活迁移血统先行落库；
        // 2) 在所有精确存活迁移、已计费回退晋升（Phase 1C/2）与无 ID 槽位分配（Phase 2G）全部完成后，
        //    按**唯一权威起源**（共享 `slot` 或稳定 `grok_session:{sid}:{enc_p}\n{fp}`）把同一起源下的未规划稳定候选与未规划无 ID 候选聚合成单一事务账本，
        //    以 `load_canonical_covered_children_by_model_on_conn` 统一读取合并旧单 prompt 子模型与共享 `slot` 权威修正份额，一次性原子分配剩余预算！
        for (wid, plan) in &self.work_plans {
            let it = &scan.work_items[*wid];
            if let GrokWorkPlan::ArchivedFallbackSkip {
                promote_from: Some(ref old_id),
            } = plan
            {
                if let Some(ref stable_id) = it.stable_req_id {
                    transfer_grok_turn_provenance_on_promotion_on_conn(
                        tx,
                        session_id,
                        &it.base_fp,
                        old_id,
                        None,
                        stable_id,
                        &it.model,
                        (it.cin, it.cout, it.ccr),
                        &mut self.transferred_slot_to_stable_pairs,
                    )?;
                }
            }
            if it.has_entry_id {
                if let Some(ref enc_p) = scan.encoded_prompt_by_event[it.ev_idx] {
                    match plan {
                        GrokWorkPlan::BindLiveFallback(live_id) => {
                            let _ = record_grok_turn_fallback_lineage_on_conn(
                                tx,
                                session_id,
                                &it.base_fp,
                                enc_p,
                                live_id,
                            )?;
                        }
                        GrokWorkPlan::BindLiveLegacyIdx(legacy_id) => {
                            let _ = record_grok_turn_fallback_lineage_on_conn(
                                tx,
                                session_id,
                                &it.base_fp,
                                enc_p,
                                legacy_id,
                            )?;
                        }
                        GrokWorkPlan::ExactLiveStable | GrokWorkPlan::AlreadyArchivedExact => {
                            if let Some(ref sid) = it.stable_req_id {
                                let _ = record_grok_turn_fallback_lineage_on_conn(
                                    tx,
                                    session_id,
                                    &it.base_fp,
                                    enc_p,
                                    sid,
                                )?;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        {
            struct CanonicalCoveredOrigin {
                base_fp: String,
                slot_opt: Option<String>,
                enc_prompts: Vec<String>,
                budget: Option<(u32, u32, u32)>,
                stable_evs: Vec<usize>,
                in_scan_matched_wids: Vec<usize>,
                unplanned_wids: Vec<usize>,
            }
            let mut origins_by_key: BTreeMap<String, CanonicalCoveredOrigin> = BTreeMap::new();

            let mut stable_prompt_fp_pairs: Vec<(String, String, Vec<usize>)> = Vec::new();
            for (encoded_prompt, peer_evs) in &scan.events_by_encoded_prompt {
                let mut evs_by_fp_local: BTreeMap<String, Vec<usize>> = BTreeMap::new();
                for &pev in peer_evs {
                    evs_by_fp_local
                        .entry(scan.event_base_fps[pev].clone())
                        .or_default()
                        .push(pev);
                }
                for (tfp, tevs) in evs_by_fp_local {
                    stable_prompt_fp_pairs.push((encoded_prompt.clone(), tfp, tevs));
                }
            }
            stable_prompt_fp_pairs.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));

            for (encoded_prompt, target_fp, target_evs) in stable_prompt_fp_pairs {
                let Some((_cov_key, cov_budget)) = lookup_grok_stable_archived_unk_covered_on_conn(
                    tx,
                    session_id,
                    &encoded_prompt,
                    &target_fp,
                )?
                else {
                    continue;
                };
                let probe_model = target_evs
                    .iter()
                    .find_map(|&ev| {
                        scan.work_ids_by_event.get(&ev).and_then(|ws| {
                            ws.iter()
                                .map(|&w| scan.work_items[w].model.as_str())
                                .find(|&m| m != "unknown")
                        })
                    })
                    .unwrap_or("_probe");
                let slot_opt = lookup_grok_turn_fallback_lineage_slot_on_conn(
                    tx,
                    session_id,
                    &target_fp,
                    &encoded_prompt,
                    probe_model,
                )?;
                let canonical_key = slot_opt.clone().unwrap_or_else(|| {
                    grok_stable_covered_fp_key(session_id, &encoded_prompt, &target_fp)
                });
                let entry =
                    origins_by_key
                        .entry(canonical_key)
                        .or_insert_with(|| CanonicalCoveredOrigin {
                            base_fp: target_fp.clone(),
                            slot_opt: slot_opt.clone(),
                            enc_prompts: Vec::new(),
                            budget: cov_budget,
                            stable_evs: Vec::new(),
                            in_scan_matched_wids: Vec::new(),
                            unplanned_wids: Vec::new(),
                        });
                if entry.slot_opt.is_none() {
                    entry.slot_opt = slot_opt;
                }
                if entry.budget.is_none() {
                    entry.budget = cov_budget;
                }
                if !entry.enc_prompts.contains(&encoded_prompt) {
                    entry.enc_prompts.push(encoded_prompt.clone());
                }
                let mut seen_primary: HashSet<usize> = HashSet::new();
                for &pev in &target_evs {
                    entry.stable_evs.push(pev);
                    self.event_has_existing_real_model.insert(pev);
                    let Some(wids) = scan.work_ids_by_event.get(&pev) else {
                        continue;
                    };
                    for &wid in wids {
                        let cwid = match self.work_plans.get(&wid) {
                            Some(
                                GrokWorkPlan::Ambiguous | GrokWorkPlan::SuppressedPlaceholderSkip,
                            ) => continue,
                            Some(&GrokWorkPlan::DuplicateStableOf(pwid)) => pwid,
                            _ => wid,
                        };
                        if !seen_primary.insert(cwid) || scan.work_items[cwid].model == "unknown" {
                            continue;
                        }
                        if !self.work_plans.contains_key(&cwid) {
                            if !entry.unplanned_wids.contains(&cwid) {
                                entry.unplanned_wids.push(cwid);
                            }
                        } else if matches!(
                            self.work_plans.get(&cwid),
                            Some(
                                GrokWorkPlan::ExactLiveStable
                                    | GrokWorkPlan::AlreadyArchivedExact
                                    | GrokWorkPlan::ArchivedFallbackSkip { .. }
                                    | GrokWorkPlan::BindLiveFallback(_)
                                    | GrokWorkPlan::BindLiveLinkedOwner(_)
                                    | GrokWorkPlan::BindLiveLegacyIdx(_)
                                    | GrokWorkPlan::ArchivedUnderUnknownSkip { .. }
                            )
                        ) && !entry.in_scan_matched_wids.contains(&cwid)
                        {
                            entry.in_scan_matched_wids.push(cwid);
                        }
                    }
                }
            }

            for idless_turn in &assigned_idless_turns {
                let Some(raw_slot_cov) =
                    lookup_grok_archived_unk_covered_raw_on_conn(tx, &idless_turn.chosen_slot)?
                else {
                    continue;
                };
                let (tfp, sbudget) = decode_grok_archived_unk_covered_value(&raw_slot_cov);
                if tfp != idless_turn.base_fp.as_str() {
                    continue;
                }
                let entry = origins_by_key
                    .entry(idless_turn.chosen_slot.clone())
                    .or_insert_with(|| CanonicalCoveredOrigin {
                        base_fp: idless_turn.base_fp.clone(),
                        slot_opt: Some(idless_turn.chosen_slot.clone()),
                        enc_prompts: Vec::new(),
                        budget: sbudget,
                        stable_evs: Vec::new(),
                        in_scan_matched_wids: Vec::new(),
                        unplanned_wids: Vec::new(),
                    });
                if entry.slot_opt.is_none() {
                    entry.slot_opt = Some(idless_turn.chosen_slot.clone());
                }
                if entry.budget.is_none() {
                    entry.budget = sbudget;
                }
                for &mwid in &idless_turn.matched_sibs {
                    if scan.work_items[mwid].model != "unknown"
                        && !entry.in_scan_matched_wids.contains(&mwid)
                    {
                        entry.in_scan_matched_wids.push(mwid);
                    }
                }
                for &fwid in &idless_turn.fresh_wids {
                    if scan.work_items[fwid].model == "unknown" {
                        continue;
                    }
                    if !self.work_plans.contains_key(&fwid) {
                        if !entry.unplanned_wids.contains(&fwid) {
                            entry.unplanned_wids.push(fwid);
                        }
                    } else if matches!(
                        self.work_plans.get(&fwid),
                        Some(GrokWorkPlan::ArchivedUnderUnknownSkip { .. })
                    ) && !entry.in_scan_matched_wids.contains(&fwid)
                    {
                        entry.in_scan_matched_wids.push(fwid);
                    }
                }
            }

            for origin in origins_by_key.values_mut() {
                if origin.unplanned_wids.is_empty() {
                    continue;
                }
                if let Some(ref slot) = origin.slot_opt {
                    if origin.budget.is_none() {
                        if let Some(raw_sc) =
                            lookup_grok_archived_unk_covered_raw_on_conn(tx, slot)?
                        {
                            let (sfp, sb) = decode_grok_archived_unk_covered_value(&raw_sc);
                            if sfp == origin.base_fp.as_str() {
                                origin.budget = sb;
                            }
                        }
                    }
                    for (lp, lfp) in list_grok_linked_prompts_for_slot_on_conn(tx, slot)? {
                        if lfp == origin.base_fp && !origin.enc_prompts.contains(&lp) {
                            origin.enc_prompts.push(lp);
                        }
                    }
                }

                let mut children_by_model = load_canonical_covered_children_by_model_on_conn(
                    tx,
                    session_id,
                    &origin.enc_prompts,
                    origin.slot_opt.as_deref(),
                    &origin.base_fp,
                )?;
                let had_stored_children = !children_by_model.is_empty();
                let mut legacy_children_by_model: HashMap<String, (u32, u32, u32)> = HashMap::new();
                for &mwid in &origin.in_scan_matched_wids {
                    let mit = &scan.work_items[mwid];
                    if mit.model == "unknown" {
                        continue;
                    }
                    if matches!(
                        self.work_plans.get(&mwid),
                        Some(GrokWorkPlan::ArchivedUnderUnknownSkip { .. })
                    ) {
                        children_by_model.insert(mit.model.clone(), (mit.cin, mit.cout, mit.ccr));
                    } else if let Some(existing_c) = children_by_model.get_mut(&mit.model) {
                        *existing_c = (mit.cin, mit.cout, mit.ccr);
                    } else if !had_stored_children {
                        legacy_children_by_model
                            .insert(mit.model.clone(), (mit.cin, mit.cout, mit.ccr));
                    }
                }
                let eff_children = if !children_by_model.is_empty() {
                    &children_by_model
                } else if origin.budget.is_none() {
                    &legacy_children_by_model
                } else {
                    &children_by_model
                };
                let has_retained = !eff_children.is_empty();
                let mut retained_sum = (0u64, 0u64, 0u64);
                for &(cin, cout, ccr) in eff_children.values() {
                    retained_sum.0 = retained_sum.0.saturating_add(u64::from(cin));
                    retained_sum.1 = retained_sum.1.saturating_add(u64::from(cout));
                    retained_sum.2 = retained_sum.2.saturating_add(u64::from(ccr));
                }

                // 若同一起源在同次扫描中同时出现稳定与无 ID 同名未规划模型，先将同名冲突标为 Ambiguous
                let mut model_counts: HashMap<&str, usize> = HashMap::new();
                for &uwid in &origin.unplanned_wids {
                    *model_counts
                        .entry(scan.work_items[uwid].model.as_str())
                        .or_insert(0) += 1;
                }
                let mut clean_unplanned: Vec<usize> =
                    Vec::with_capacity(origin.unplanned_wids.len());
                for &uwid in &origin.unplanned_wids {
                    if model_counts
                        .get(scan.work_items[uwid].model.as_str())
                        .copied()
                        .unwrap_or(0)
                        > 1
                    {
                        if !scan.work_items[uwid].has_entry_id {
                            self.unbound_fresh_ids.remove(&uwid);
                        }
                        self.work_plans.insert(uwid, GrokWorkPlan::Ambiguous);
                    } else {
                        clean_unplanned.push(uwid);
                    }
                }
                if clean_unplanned.is_empty() {
                    continue;
                }

                match allocate_against_unknown_budget(
                    origin.budget,
                    retained_sum,
                    has_retained,
                    &clean_unplanned,
                    false,
                    |w| {
                        (
                            scan.work_items[w].cin,
                            scan.work_items[w].cout,
                            scan.work_items[w].ccr,
                        )
                    },
                ) {
                    UnknownBudgetAllocation::CoverSubset(chosen) => {
                        for wid in chosen {
                            let it = &scan.work_items[wid];
                            let (req_id, default_sem) =
                                scan.compute_fresh_pair(wid, &self.unbound_fresh_ids);
                            let sem_id = if it.has_entry_id {
                                default_sem
                            } else {
                                format!(
                                    "grok_session_prune_bound:{}:{}:{}:{}:{}",
                                    it.base_fp, it.model, it.cin, it.cout, it.ccr
                                )
                            };
                            self.work_plans.insert(
                                wid,
                                GrokWorkPlan::ArchivedUnderUnknownSkip {
                                    retire_unk_id: None,
                                    origin_budget: origin.budget,
                                    source_fp: Some(origin.base_fp.clone()),
                                    request_id: req_id,
                                    semantic_id: sem_id,
                                },
                            );
                        }
                    }
                    UnknownBudgetAllocation::Indeterminate { disputed_wids } => {
                        for wid in disputed_wids {
                            if !scan.work_items[wid].has_entry_id {
                                self.unbound_fresh_ids.remove(&wid);
                            }
                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                        }
                    }
                }
            }
        }

        // 其余仍未分配的稳定 ID 与无 ID 条目作为净新条目进入 Phase 3 执行
        for wid in 0..scan.work_items.len() {
            if self.work_plans.contains_key(&wid) {
                continue;
            }
            let (request_id, semantic_id) = scan.compute_fresh_pair(wid, &self.unbound_fresh_ids);
            self.work_plans.insert(
                wid,
                GrokWorkPlan::ProceedFresh {
                    request_id,
                    semantic_id,
                },
            );
        }

        // Pass-31 P2 #15：维护无已确立轮次槽位但含争议兄弟的无 ID 事件中独立放行的越界新鲜主键标记（`disputed_escape:`），
        // 并在该事件全部兄弟消解无争议后清理该临时标记。
        for (ev_idx, wids) in &scan.work_ids_by_event {
            if scan.encoded_prompt_by_event[*ev_idx].is_some() {
                continue;
            }
            let ev_has_ambig = wids
                .iter()
                .any(|w| matches!(self.work_plans.get(w), Some(GrokWorkPlan::Ambiguous)));
            if ev_has_ambig && self.events_without_matched_slot_in_2g.contains(ev_idx) {
                for &wid in wids {
                    if let Some(GrokWorkPlan::ProceedFresh { ref request_id, .. }) =
                        self.work_plans.get(&wid)
                    {
                        let de_key = format!("disputed_escape:{request_id}");
                        tx.prepare_cached(
                            "INSERT OR REPLACE INTO session_usage_dedup
                             (data_source, request_id, semantic_id, has_entry_id)
                         VALUES (?1, ?2, ?3, 1)",
                        )
                        .and_then(|mut s| {
                            s.execute(rusqlite::params![
                                GROK_FALLBACK_LINEAGE_SOURCE,
                                &de_key,
                                &scan.work_items[wid].base_fp
                            ])
                        })
                        .map_err(|e| {
                            AppError::Database(format!("记录 Grok 争议事件越界新鲜标记失败: {e}"))
                        })?;
                    }
                }
            } else if !ev_has_ambig {
                for &wid in wids {
                    if let Some(bound_id) = self.disputed_escape_bound_by_wid.get(&wid) {
                        let de_key = format!("disputed_escape:{bound_id}");
                        tx.execute(
                            "DELETE FROM session_usage_dedup
                         WHERE data_source = ?1 AND request_id = ?2",
                            rusqlite::params![GROK_FALLBACK_LINEAGE_SOURCE, &de_key],
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
}
