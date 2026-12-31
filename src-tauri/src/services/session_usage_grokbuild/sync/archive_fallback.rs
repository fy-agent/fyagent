use super::*;

impl Resolution {
    pub(super) fn archive_fallback(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        // Phase 2（P1 #4, P1 #5 & Pass-14 P1 #3/#5/#7/#13）：按 `(base_fp, model)` 联合核对真实模型剩余非精确 `prune_bound`、
        // 已归档关联稳定所有者（仅面向无 ID 候选）与 `has_entry_id = 0` 归档回退组（非精确 `unknown` 延后至 Phase 2F）。
        for ((base_fp, model), wids) in &scan.groups_by_fp_model {
            if model == "unknown" {
                continue;
            }
            let rank0_fb = format!("grok_session:{session_id}:fallback:{base_fp}:{model}");
            let bound_prefix = format!("grok_session_prune_bound:{base_fp}:{model}:");
            let unclaimed_bounds = list_unclaimed_prune_bound_dedup_on_conn(
                tx,
                GROK_DATA_SOURCE,
                &bound_prefix,
                &self.claimed_dedup_ids,
            )?;
            if !unclaimed_bounds.is_empty() {
                let rem_items: Vec<usize> = wids
                    .iter()
                    .copied()
                    .filter(|wid| {
                        !self.work_plans.contains_key(wid)
                            && !self
                                .upgrading_unknown_by_event
                                .contains(&scan.work_items[*wid].ev_idx)
                    })
                    .collect();
                if !rem_items.is_empty() {
                    if rem_items.len() == 1 && unclaimed_bounds.len() == 1 {
                        let wid = rem_items[0];
                        let it = &scan.work_items[wid];
                        let (leg_req_id, old_sem) = &unclaimed_bounds[0];
                        if let Some(ref stable_id) = it.stable_req_id {
                            let ranked_fb_prefix =
                                format!("grok_session:{session_id}:fallback:{base_fp}#");
                            let model_fb_suffix = format!(":{model}");
                            let rev_fb_alias = if leg_req_id == &rank0_fb
                                || matches_ranked_dedup_key(
                                    leg_req_id,
                                    &ranked_fb_prefix,
                                    &[model_fb_suffix.as_str()],
                                ) {
                                leg_req_id.clone()
                            } else {
                                allocate_free_fallback_alias_on_conn(
                                    tx,
                                    GROK_DATA_SOURCE,
                                    &rank0_fb,
                                    |r| {
                                        format!(
                                        "grok_session:{session_id}:fallback:{base_fp}#{r}:{model}"
                                    )
                                    },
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
                                leg_req_id,
                                old_sem,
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
                                leg_req_id,
                                Some(&rev_fb_alias),
                                stable_id,
                                model,
                                (it.cin, it.cout, it.ccr),
                                &mut self.transferred_slot_to_stable_pairs,
                            )?;
                            self.retired_occupied_ids.insert(rev_fb_alias);
                        } else {
                            let new_bound_sem = format!(
                                "grok_session_prune_bound:{base_fp}:{model}:{}:{}:{}",
                                it.cin, it.cout, it.ccr
                            );
                            update_prune_bound_semantic_on_conn(
                                tx,
                                GROK_DATA_SOURCE,
                                leg_req_id,
                                old_sem,
                                &new_bound_sem,
                                &mut self.claimed_dedup_ids,
                            )?;
                            if let Some((slot, _)) =
                                extract_grok_fallback_turn_slot(session_id, leg_req_id, base_fp)
                            {
                                // Pass-30 P1 #5：原地修正无 ID `prune_bound` 计数时同步刷新其既有的 `child:` 覆盖份额（及已关联稳定映射），
                                // 确保后续其它兄弟模型单独晋升时绝不把修正前的旧计数误拷入稳定预算账本！
                                sync_grok_slot_child_and_linked_prompts_on_conn(
                                    tx,
                                    session_id,
                                    &slot,
                                    base_fp,
                                    model,
                                    (it.cin, it.cout, it.ccr),
                                    true,
                                )?;
                                self.matched_idless_turn_by_wid.insert(wid, slot);
                            }
                        }
                        if model != "unknown" {
                            self.event_has_existing_real_model.insert(it.ev_idx);
                        }
                        self.work_plans.insert(
                            wid,
                            GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                        );
                    } else {
                        for wid in rem_items {
                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                        }
                    }
                }
            }

            // 2b-linked) 仅当本组仍存在未规划无 ID 候选时才查询分区缓存的已归档关联稳定所有者（Pass-14 P1 #5/#13 & Pass-30 P2 #14）
            let rem_idless: Vec<usize> = wids
                .iter()
                .copied()
                .filter(|wid| {
                    !self.work_plans.contains_key(wid)
                        && !scan.work_items[*wid].has_entry_id
                        && !self
                            .upgrading_unknown_by_event
                            .contains(&scan.work_items[*wid].ev_idx)
                })
                .collect();
            if !rem_idless.is_empty() {
                let rem_arch_linked = get_unclaimed_grok_archived_linked_owners_cached(
                    tx,
                    &mut self.archived_linked_cache_by_fp,
                    &mut self.retired_occupied_ids,
                    session_id,
                    base_fp,
                    model,
                    &self.claimed_dedup_ids,
                )?;
                if !rem_arch_linked.is_empty() {
                    let pre_fb = get_unclaimed_grok_archived_fallback_cached(
                        tx,
                        &mut self.archived_fb_cache_by_fp,
                        session_id,
                        base_fp,
                        model,
                        &self.claimed_dedup_ids,
                    )?;
                    let all_counterless = rem_arch_linked.iter().all(|o| o.counters.is_none());
                    if pre_fb.is_empty()
                        && ((rem_idless.len() == 1 && rem_arch_linked.len() == 1)
                            || (all_counterless && rem_idless.len() == rem_arch_linked.len()))
                    {
                        let is_multi_linked = rem_arch_linked.len() > 1;
                        for (&wid, owner) in rem_idless.iter().zip(rem_arch_linked.iter()) {
                            record_linked_alias_turn_for_wid(
                                wid,
                                session_id,
                                base_fp,
                                &owner.aliases,
                                &mut self.matched_idless_turn_by_wid,
                                &mut self.non_unique_turn_wids,
                            );
                            if is_multi_linked {
                                self.non_unique_turn_wids.insert(wid);
                            }
                            claim_archived_linked_owner_on_conn(
                                tx,
                                GROK_DATA_SOURCE,
                                owner,
                                &mut self.claimed_dedup_ids,
                                &mut self.retired_occupied_ids,
                            )?;
                            // Pass-31 P1 #5：当无 ID 单例修正命中已正面纳入归档覆盖份额的关联稳定所有者时，
                            // 立即持久化更新其 `\x1f` 计数后缀以及稳定起源 + 共享槽位 + 所有关联拷贝的子模型份额，
                            // 同时保持普通独立计费归档所有者的原始计数不被篡改！
                            if !is_multi_linked && model != "unknown" {
                                let it = &scan.work_items[wid];
                                let new_c = (it.cin, it.cout, it.ccr);
                                let sid_prefix = format!("grok_session:{session_id}:");
                                let model_suffix = format!(":{model}");
                                let owner_enc_p = owner
                                    .owner_id
                                    .strip_prefix(&sid_prefix)
                                    .and_then(|r| r.strip_suffix(&model_suffix))
                                    .filter(|p| !p.is_empty() && !p.starts_with("fallback:"))
                                    .map(str::to_string);
                                let linked_slots = extract_distinct_linked_turn_slots(
                                    session_id,
                                    base_fp,
                                    &owner.aliases,
                                );
                                let mut is_covered_member = false;
                                if let Some(ref enc_p) = owner_enc_p {
                                    let fp_key =
                                        grok_stable_covered_fp_key(session_id, enc_p, base_fp);
                                    let prompt_key = format!("grok_session:{session_id}:{enc_p}");
                                    if has_grok_archived_unk_child_on_conn(
                                        tx,
                                        &fp_key,
                                        &owner.owner_id,
                                    )? || has_grok_archived_unk_child_on_conn(
                                        tx,
                                        &prompt_key,
                                        &owner.owner_id,
                                    )? {
                                        is_covered_member = true;
                                    }
                                }
                                if !is_covered_member {
                                    for s in &linked_slots {
                                        if has_grok_archived_unk_child_on_conn(
                                            tx,
                                            s,
                                            &format!("{s}:{model}"),
                                        )? {
                                            is_covered_member = true;
                                            break;
                                        }
                                    }
                                }
                                if is_covered_member {
                                    if let Ok(ex_sem) = tx
                                    .prepare_cached(
                                        "SELECT semantic_id FROM session_usage_dedup
                                         WHERE data_source = ?1 AND request_id = ?2 AND has_entry_id != 0",
                                    )?
                                    .query_row(
                                        rusqlite::params![GROK_DATA_SOURCE, &owner.owner_id],
                                        |r| r.get::<_, String>(0),
                                    )
                                {
                                    let refreshed_sem = format!(
                                        "{}\x1f{}:{}:{}",
                                        strip_dedup_counter_suffix(&ex_sem),
                                        new_c.0,
                                        new_c.1,
                                        new_c.2
                                    );
                                    record_session_usage_dedup_on_conn(
                                        tx,
                                        GROK_DATA_SOURCE,
                                        &owner.owner_id,
                                        &refreshed_sem,
                                        true,
                                    )?;
                                }
                                    if let Some(ref enc_p) = owner_enc_p {
                                        let fp_key =
                                            grok_stable_covered_fp_key(session_id, enc_p, base_fp);
                                        let prompt_key =
                                            format!("grok_session:{session_id}:{enc_p}");
                                        for okey in [&fp_key, &prompt_key] {
                                            if has_grok_archived_unk_child_on_conn(
                                                tx,
                                                okey,
                                                &owner.owner_id,
                                            )? {
                                                record_grok_archived_unk_child_on_conn(
                                                    tx,
                                                    okey,
                                                    &owner.owner_id,
                                                    new_c,
                                                    true,
                                                )?;
                                            }
                                        }
                                    }
                                    if linked_slots.len() == 1 {
                                        if let Some(only_slot) = linked_slots.into_iter().next() {
                                            sync_grok_slot_child_and_linked_prompts_on_conn(
                                                tx, session_id, &only_slot, base_fp, model, new_c,
                                                true,
                                            )?;
                                        }
                                    }
                                }
                            }
                            if model != "unknown" {
                                self.event_has_existing_real_model
                                    .insert(scan.work_items[wid].ev_idx);
                            }
                            self.work_plans.insert(
                                wid,
                                GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                            );
                        }
                    } else {
                        for wid in rem_idless {
                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                        }
                    }
                }
            }

            // 2c) 联合核对 `has_entry_id = 0` 归档回退账本组（按计数元组 O(1) 分桶配对：Pass-14 P1 #7/#13 & Pass-30 P2 #13）
            let pre_unbound: Vec<usize> = wids
                .iter()
                .copied()
                .filter(|wid| {
                    !self.work_plans.contains_key(wid)
                        && !self
                            .upgrading_unknown_by_event
                            .contains(&scan.work_items[*wid].ev_idx)
                })
                .collect();
            if pre_unbound.is_empty() {
                continue;
            }
            let raw_archived_fb = get_unclaimed_grok_archived_fallback_cached(
                tx,
                &mut self.archived_fb_cache_by_fp,
                session_id,
                base_fp,
                model,
                &self.claimed_dedup_ids,
            )?;
            let mut arch_fb_by_tuple: HashMap<(u32, u32, u32), VecDeque<ArchivedFallbackDedupRow>> =
                HashMap::new();
            let mut counterless_arch_fb: Vec<ArchivedFallbackDedupRow> = Vec::new();
            for row in raw_archived_fb {
                if let Some(tuple) = row.2 {
                    arch_fb_by_tuple.entry(tuple).or_default().push_back(row);
                } else {
                    counterless_arch_fb.push(row);
                }
            }
            if !arch_fb_by_tuple.is_empty() {
                let mut by_tuple: BTreeMap<(u32, u32, u32), Vec<usize>> = BTreeMap::new();
                for &wid in &pre_unbound {
                    let it = &scan.work_items[wid];
                    by_tuple
                        .entry((it.cin, it.cout, it.ccr))
                        .or_default()
                        .push(wid);
                }
                for (tuple, tuple_wids) in by_tuple {
                    let avail_n = arch_fb_by_tuple.get(&tuple).map_or(0, VecDeque::len);
                    if avail_n == 0 {
                        continue;
                    }
                    let has_competing_stable = tuple_wids.len() > avail_n
                        && tuple_wids.iter().any(|&w| scan.work_items[w].has_entry_id);
                    if has_competing_stable {
                        for wid in tuple_wids {
                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                        }
                        if let Some(q) = arch_fb_by_tuple.get_mut(&tuple) {
                            while let Some((old_id, _, _)) = q.pop_front() {
                                self.claimed_dedup_ids.insert(old_id);
                            }
                        }
                    } else {
                        let is_ambig_arch_choice = avail_n > 1;
                        let take_n = tuple_wids.len().min(avail_n);
                        let Some(q) = arch_fb_by_tuple.get_mut(&tuple) else {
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
            let mut archived_fb = counterless_arch_fb;
            for q in arch_fb_by_tuple.into_values() {
                archived_fb.extend(q);
            }
            archived_fb.sort_by(|a, b| a.0.cmp(&b.0));

            let still_unbound: Vec<usize> = wids
                .iter()
                .copied()
                .filter(|wid| {
                    !self.work_plans.contains_key(wid)
                        && !self
                            .upgrading_unknown_by_event
                            .contains(&scan.work_items[*wid].ev_idx)
                })
                .collect();
            if still_unbound.is_empty() {
                continue;
            }
            if archived_fb.is_empty() {
                if still_unbound.len() == 1 && !scan.work_items[still_unbound[0]].has_entry_id {
                    let wid = still_unbound[0];
                    let fresh_id = self
                        .unbound_fresh_ids
                        .get(&wid)
                        .cloned()
                        .unwrap_or_else(|| scan.work_items[wid].pos_fallback_id.clone());
                    if try_claim_exact_archived_dedup_on_conn(
                        tx,
                        GROK_DATA_SOURCE,
                        &fresh_id,
                        &mut self.claimed_dedup_ids,
                    )? {
                        if let Some((slot, _)) =
                            extract_grok_fallback_turn_slot(session_id, &fresh_id, base_fp)
                        {
                            self.matched_idless_turn_by_wid.insert(wid, slot);
                        }
                        if model != "unknown" {
                            self.event_has_existing_real_model
                                .insert(scan.work_items[wid].ev_idx);
                        }
                        self.work_plans.insert(
                            wid,
                            GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                        );
                    }
                }
            } else if still_unbound.len() == 1 && archived_fb.len() == 1 {
                let wid = still_unbound[0];
                let old_dedup_id = archived_fb[0].0.clone();
                self.claimed_dedup_ids.insert(old_dedup_id.clone());
                if !scan.work_items[wid].has_entry_id {
                    if let Some((slot, _)) =
                        extract_grok_fallback_turn_slot(session_id, &old_dedup_id, base_fp)
                    {
                        self.matched_idless_turn_by_wid.insert(wid, slot);
                    }
                }
                if model != "unknown" {
                    self.event_has_existing_real_model
                        .insert(scan.work_items[wid].ev_idx);
                }
                self.work_plans.insert(
                    wid,
                    GrokWorkPlan::ArchivedFallbackSkip {
                        promote_from: scan.work_items[wid].has_entry_id.then_some(old_dedup_id),
                    },
                );
            } else if still_unbound
                .iter()
                .all(|&wid| !scan.work_items[wid].has_entry_id)
                && still_unbound.len() <= archived_fb.len()
            {
                let is_multi_arch = archived_fb.len() > 1;
                for (&wid, (old_dedup_id, ..)) in still_unbound.iter().zip(archived_fb.iter()) {
                    self.claimed_dedup_ids.insert(old_dedup_id.clone());
                    if let Some((slot, _)) =
                        extract_grok_fallback_turn_slot(session_id, old_dedup_id, base_fp)
                    {
                        self.matched_idless_turn_by_wid.insert(wid, slot);
                    }
                    if is_multi_arch {
                        self.non_unique_turn_wids.insert(wid);
                    }
                    if model != "unknown" {
                        self.event_has_existing_real_model
                            .insert(scan.work_items[wid].ev_idx);
                    }
                    self.work_plans.insert(
                        wid,
                        GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                }
            } else {
                for wid in still_unbound {
                    self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                }
            }
        }
        Ok(())
    }
}
