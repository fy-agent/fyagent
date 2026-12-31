use super::*;

impl Resolution {
    pub(super) fn correct_unknown(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        let events = scan.events;
        // Phase 1C-arch-unk（Pass-29 P1 #12, P2 #13 & P2 #17）：
        // 在投机性存活 `:unknown` 计数修正（Phase 1D）之前，先行按逻辑轮次最终折叠整轮计数 `(tin, tout, tcr)`
        // 跨全部候选逻辑轮次成组预留精确匹配的已归档 `:unknown`（`prune_bound(:unknown)`、带精确 `\x1f` 后缀的普通 `archived_fb(:unknown)` 与无 ID 旧版剪枝别名）：
        // - 既确保存在无关不等存活 `U(100/215)` 时，精确匹配的 `p:M(40/10)` 仍能正常认领已归档 `U(40/10)`（P2 #13）；
        // - 又在多个稳定逻辑轮次竞争同一归档聚合（如 `[p:{M, N}, q:R]` 争夺单条已归档 `U(100/215)`）时对称保持 `Ambiguous` 而不偏袒文件首行（P1 #12）；
        // - 同时以 `VecDeque` 元组分桶 `O(1)` `pop_front` 取代 `.position()` + `Vec::remove` 的 `E(E-1)/2` 搬移（P2 #17）！
        for (base_fp, ev_indices) in &scan.events_by_fp {
            let cand_turns: Vec<GrokLogicalTurn> = scan
                .build_logical_turns_for_fp(ev_indices, &self.work_plans)
                .into_iter()
                .filter(|lt| {
                    !lt.member_evs.iter().any(|ev| {
                        self.event_has_existing_real_model.contains(ev)
                            || self.upgrading_unknown_by_event.contains(ev)
                    }) && !lt.member_evs.iter().any(|ev| {
                        scan.work_ids_by_event.get(ev).is_some_and(|wids| {
                            wids.iter().any(|wid| {
                                matches!(self.work_plans.get(wid), Some(GrokWorkPlan::Ambiguous))
                            })
                        })
                    }) && !scan
                        .turn_unplanned_real_wids(lt, &self.work_plans)
                        .is_empty()
                })
                .collect();
            if cand_turns.is_empty() {
                continue;
            }
            let unk_bound_prefix = format!("grok_session_prune_bound:{base_fp}:unknown:");
            let raw_unk_bounds = list_unclaimed_prune_bound_dedup_on_conn(
                tx,
                GROK_DATA_SOURCE,
                &unk_bound_prefix,
                &self.claimed_dedup_ids,
            )?;
            let raw_unk_fb = get_unclaimed_grok_archived_fallback_cached(
                tx,
                &mut self.archived_fb_cache_by_fp,
                session_id,
                base_fp,
                "unknown",
                &self.claimed_dedup_ids,
            )?;
            let mut exact_unk_pool_by_tuple: HashMap<(u32, u32, u32), VecDeque<String>> =
                HashMap::new();
            for (req_id, sem) in raw_unk_bounds {
                if let Some(tuple) = parse_dedup_counters(&sem) {
                    exact_unk_pool_by_tuple
                        .entry(tuple)
                        .or_default()
                        .push_back(req_id);
                }
            }
            for (req_id, _, counters_opt) in raw_unk_fb {
                if let Some(tuple) = counters_opt {
                    exact_unk_pool_by_tuple
                        .entry(tuple)
                        .or_default()
                        .push_back(req_id);
                }
            }

            let mut turns_by_tuple: BTreeMap<(u32, u32, u32), Vec<GrokLogicalTurn>> =
                BTreeMap::new();
            for lt in cand_turns {
                turns_by_tuple.entry(lt.aggregate).or_default().push(lt);
            }
            for (tuple, tuple_turns) in turns_by_tuple {
                let avail_n = exact_unk_pool_by_tuple.get(&tuple).map_or(0, VecDeque::len);
                let mut matched_count = 0usize;
                if avail_n > 0 {
                    let has_competing_stable = tuple_turns.len() > avail_n
                        && tuple_turns.iter().any(|lt| lt.encoded_prompt.is_some());
                    if has_competing_stable {
                        if let Some(q) = exact_unk_pool_by_tuple.get_mut(&tuple) {
                            while let Some(old_unk_id) = q.pop_front() {
                                self.claimed_dedup_ids.insert(old_unk_id);
                            }
                        }
                        for lt in tuple_turns {
                            for wid in scan.turn_unplanned_real_wids(&lt, &self.work_plans) {
                                self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                            }
                        }
                        continue;
                    }
                    let take_n = tuple_turns.len().min(avail_n);
                    let q = exact_unk_pool_by_tuple
                        .get_mut(&tuple)
                        .expect("non-empty exact unknown queue");
                    for lt in tuple_turns.iter().take(take_n) {
                        let target_wids = scan.turn_unplanned_real_wids(lt, &self.work_plans);
                        if target_wids.is_empty() {
                            continue;
                        }
                        let Some(unk_req_id) = q.pop_front() else {
                            break;
                        };
                        self.claimed_dedup_ids.insert(unk_req_id.clone());
                        if lt.encoded_prompt.is_some() {
                            for &pev in &lt.member_evs {
                                self.event_has_existing_real_model.insert(pev);
                            }
                        }
                        let mut retire_slot = Some(unk_req_id);
                        for wid in target_wids {
                            let it = &scan.work_items[wid];
                            let (request_id, default_sem) =
                                scan.compute_fresh_pair(wid, &self.unbound_fresh_ids);
                            let semantic_id = if it.has_entry_id {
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
                                    retire_unk_id: retire_slot.take(),
                                    origin_budget: Some(tuple),
                                    source_fp: Some(base_fp.clone()),
                                    request_id,
                                    semantic_id,
                                },
                            );
                        }
                        matched_count += 1;
                    }
                }
                for lt in tuple_turns.into_iter().skip(matched_count) {
                    if lt.encoded_prompt.is_none() {
                        let target_wids = scan.turn_unplanned_real_wids(&lt, &self.work_plans);
                        if target_wids.is_empty() {
                            continue;
                        }
                        if let Some(&ev_idx) = lt.member_evs.first() {
                            let (tin, tout, tcr) = tuple;
                            let unk_alias_base = format!(
                                "grok_session_legacy:{session_id}:{}:unknown:{tin}:{tout}:{tcr}",
                                events[ev_idx].created_at
                            );
                            if let Some(leg_unk_id) =
                                try_consume_legacy_prune_alias_with_id_on_conn(
                                    tx,
                                    GROK_DATA_SOURCE,
                                    &unk_alias_base,
                                    None,
                                    &mut self.consumed_legacy_aliases,
                                    &mut self.claimed_dedup_ids,
                                )?
                            {
                                let mut retire_slot = Some(leg_unk_id);
                                for wid in target_wids {
                                    let it = &scan.work_items[wid];
                                    let (request_id, _) =
                                        scan.compute_fresh_pair(wid, &self.unbound_fresh_ids);
                                    let semantic_id = format!(
                                        "grok_session_prune_bound:{}:{}:{}:{}:{}",
                                        it.base_fp, it.model, it.cin, it.cout, it.ccr
                                    );
                                    self.work_plans.insert(
                                        wid,
                                        GrokWorkPlan::ArchivedUnderUnknownSkip {
                                            retire_unk_id: retire_slot.take(),
                                            origin_budget: Some(tuple),
                                            source_fp: Some(base_fp.clone()),
                                            request_id,
                                            semantic_id,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        // Phase 1D（P1 #8, Pass-28 P1 #2 & Pass-29 P1 #11）：按逻辑轮次（`GrokLogicalTurn`）核对同 `base_fp` 剩余未绑定真实模型轮次与未保留存活 `unknown` 占位行，
        // 仅在 1 对 1 且无未认领归档 `unknown`/真实模型竞争时允许计数修正升级（以逻辑轮次组号绑定退役动作）；其余一律标为 Ambiguous。
        for (base_fp, ev_indices) in &scan.events_by_fp {
            let Some(&first_ev) = ev_indices.first() else {
                continue;
            };
            let remaining_live_unk: Vec<String> = scan
                .load_live_unknown_for_fp(
                    base_fp,
                    events[first_ev].created_at,
                    &self.claimed_live_fallback_ids,
                    &self.claimed_dedup_ids,
                )?
                .into_iter()
                .filter(|(uid, ..)| {
                    !self.reserved_unknown_ids.contains(uid)
                        && !self.claimed_unknown_for_upgrade.contains(uid)
                })
                .map(|(uid, ..)| uid)
                .collect();
            if remaining_live_unk.is_empty() {
                continue;
            }
            let remaining_real_turns: Vec<GrokLogicalTurn> = scan
                .build_logical_turns_for_fp(ev_indices, &self.work_plans)
                .into_iter()
                .filter(|lt| {
                    !lt.member_evs.iter().any(|ev| {
                        self.event_has_existing_real_model.contains(ev)
                            || self.upgrading_unknown_by_event.contains(ev)
                    }) && lt.member_evs.iter().any(|ev| {
                        scan.work_ids_by_event.get(ev).is_some_and(|wids| {
                            wids.iter().any(|wid| {
                                scan.work_items[*wid].model != "unknown"
                                    && !self.work_plans.contains_key(wid)
                            })
                        })
                    })
                })
                .collect();
            if remaining_real_turns.is_empty() {
                continue;
            }
            let unk_bound_prefix = format!("grok_session_prune_bound:{base_fp}:unknown:");
            let unk_bounds = list_unclaimed_prune_bound_dedup_on_conn(
                tx,
                GROK_DATA_SOURCE,
                &unk_bound_prefix,
                &self.claimed_dedup_ids,
            )?;
            let unk_arch_fb = get_unclaimed_grok_archived_fallback_cached(
                tx,
                &mut self.archived_fb_cache_by_fp,
                session_id,
                base_fp,
                "unknown",
                &self.claimed_dedup_ids,
            )?;
            let mut has_competing_real_archive = false;
            if remaining_real_turns.len() == 1 {
                for &ev_idx in &remaining_real_turns[0].member_evs {
                    if let Some(wids) = scan.work_ids_by_event.get(&ev_idx) {
                        for &wid in wids {
                            let it = &scan.work_items[wid];
                            if it.model == "unknown" || self.work_plans.contains_key(&wid) {
                                continue;
                            }
                            let model = &it.model;
                            let bound_prefix =
                                format!("grok_session_prune_bound:{base_fp}:{model}:");
                            let real_bounds = list_unclaimed_prune_bound_dedup_on_conn(
                                tx,
                                GROK_DATA_SOURCE,
                                &bound_prefix,
                                &self.claimed_dedup_ids,
                            )?;
                            let has_eligible_arch_linked = if !it.has_entry_id {
                                !get_unclaimed_grok_archived_linked_owners_cached(
                                    tx,
                                    &mut self.archived_linked_cache_by_fp,
                                    &mut self.retired_occupied_ids,
                                    session_id,
                                    base_fp,
                                    model,
                                    &self.claimed_dedup_ids,
                                )?
                                .is_empty()
                            } else {
                                false
                            };
                            let real_arch_fb = get_unclaimed_grok_archived_fallback_cached(
                                tx,
                                &mut self.archived_fb_cache_by_fp,
                                session_id,
                                base_fp,
                                model,
                                &self.claimed_dedup_ids,
                            )?;
                            let real_legacy = !it.has_entry_id
                                && has_unclaimed_legacy_prune_alias_on_conn(
                                    tx,
                                    GROK_DATA_SOURCE,
                                    &it.alias_base,
                                    &self.consumed_legacy_aliases,
                                    &self.claimed_dedup_ids,
                                )?;
                            if !real_bounds.is_empty()
                                || has_eligible_arch_linked
                                || !real_arch_fb.is_empty()
                                || real_legacy
                            {
                                has_competing_real_archive = true;
                                break;
                            }
                        }
                    }
                    if has_competing_real_archive {
                        break;
                    }
                }
            }
            if remaining_real_turns.len() == 1
                && remaining_live_unk.len() == 1
                && unk_bounds.is_empty()
                && unk_arch_fb.is_empty()
                && !has_competing_real_archive
            {
                let lt = &remaining_real_turns[0];
                let unk_id = remaining_live_unk[0].clone();
                self.claimed_unknown_for_upgrade.insert(unk_id.clone());
                let gid = self.next_upgrade_group_id;
                self.next_upgrade_group_id = gid.saturating_add(1);
                self.upgrading_live_unk_by_group.insert(gid, unk_id);
                for &ev_idx in &lt.member_evs {
                    self.upgrading_unknown_by_event.insert(ev_idx);
                    if let Some(wids) = scan.work_ids_by_event.get(&ev_idx) {
                        for &wid in wids {
                            if scan.work_items[wid].model != "unknown"
                                && !self.work_plans.contains_key(&wid)
                            {
                                self.upgrade_group_of_wid.insert(wid, gid);
                            }
                        }
                    }
                }
            } else {
                for lt in remaining_real_turns {
                    for ev_idx in lt.member_evs {
                        if let Some(wids) = scan.work_ids_by_event.get(&ev_idx) {
                            for &wid in wids {
                                if scan.work_items[wid].model != "unknown"
                                    && !self.work_plans.contains_key(&wid)
                                {
                                    self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
