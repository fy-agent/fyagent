use super::*;

impl Resolution {
    pub(super) fn archive_unknown(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        // Phase 2D（Pass-9 P1 #7 & Pass-29 P1 #7/#8/#9/#12 & P2 #17）：
        // 跨整组联合核对剩余非精确已归档 `unknown` 历史记录（精确整轮计数部分已于 Phase 1C-arch-unk 成组预留）：
        // - 2D-a 与 1B-a 共享 `probed_exact_prompts_arch_unk` 正负探测缓存，并严格按权威语义指纹与预算准入认领；
        // - 2D-c 对单例/全无 ID 残留 `unknown` 归档同样强制执行 `allocate_against_unknown_budget` 预算/唯一子集准入！
        {
            let assign_turn_archived_unknown_with_budget =
                |lt: &GrokLogicalTurn,
                 unk_dedup_id: String,
                 unk_budget: Option<(u32, u32, u32)>,
                 claimed: &mut HashSet<String>,
                 real_events: &mut HashSet<usize>,
                 plans: &mut HashMap<usize, GrokWorkPlan>|
                 -> bool {
                    let target_wids = scan.turn_unplanned_real_wids(lt, plans);
                    if target_wids.is_empty() {
                        claimed.remove(&unk_dedup_id);
                        return false;
                    }
                    match allocate_against_unknown_budget(
                        unk_budget,
                        (0, 0, 0),
                        false,
                        &target_wids,
                        true,
                        |w| {
                            (
                                scan.work_items[w].cin,
                                scan.work_items[w].cout,
                                scan.work_items[w].ccr,
                            )
                        },
                    ) {
                        UnknownBudgetAllocation::CoverSubset(chosen) if !chosen.is_empty() => {
                            if lt.encoded_prompt.is_some() {
                                for &pev in &lt.member_evs {
                                    real_events.insert(pev);
                                }
                            }
                            let mut retire_slot = Some(unk_dedup_id);
                            for wid in chosen {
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
                                plans.insert(
                                    wid,
                                    GrokWorkPlan::ArchivedUnderUnknownSkip {
                                        retire_unk_id: retire_slot.take(),
                                        origin_budget: unk_budget,
                                        source_fp: Some(scan.work_items[wid].base_fp.clone()),
                                        request_id,
                                        semantic_id,
                                    },
                                );
                            }
                            true
                        }
                        UnknownBudgetAllocation::Indeterminate { disputed_wids } => {
                            claimed.remove(&unk_dedup_id);
                            for wid in disputed_wids {
                                plans.insert(wid, GrokWorkPlan::Ambiguous);
                            }
                            false
                        }
                        UnknownBudgetAllocation::CoverSubset(_) => {
                            claimed.remove(&unk_dedup_id);
                            for wid in target_wids {
                                plans.insert(wid, GrokWorkPlan::Ambiguous);
                            }
                            false
                        }
                    }
                };

            for (base_fp, ev_indices) in &scan.events_by_fp {
                let mut cand_turns: Vec<GrokLogicalTurn> = scan
                    .build_logical_turns_for_fp(ev_indices, &self.work_plans)
                    .into_iter()
                    .filter(|lt| {
                        !lt.member_evs.iter().any(|ev| {
                            self.event_has_existing_real_model.contains(ev)
                                || self.upgrading_unknown_by_event.contains(ev)
                        }) && !scan
                            .turn_unplanned_real_wids(lt, &self.work_plans)
                            .is_empty()
                    })
                    .collect();
                if cand_turns.is_empty() {
                    continue;
                }

                // 2D-a：复用全局 `probed_exact_prompts_arch_unk` 缓存探测精确已归档 `prompt_id:unknown` 账本行，并按权威指纹限定桶与预算
                let mut after_exact_prompt: Vec<GrokLogicalTurn> =
                    Vec::with_capacity(cand_turns.len());
                for lt in cand_turns {
                    if scan
                        .turn_unplanned_real_wids(&lt, &self.work_plans)
                        .is_empty()
                    {
                        continue;
                    }
                    if let Some(ref encoded_prompt) = lt.encoded_prompt {
                        if let Some(probed_fp_opt) =
                            self.probed_exact_prompts_arch_unk.get(encoded_prompt)
                        {
                            // Pass-31 P1 #2：仅当 `1B-a` / `2D-a` 所命中的精确 `p:unknown` 确实归属当前指纹 `base_fp` 时才跳过，
                            // 不同指纹（如 `[p(G):U, U(B)]` 中的 `p(B)`）必须继续转入 `2D-c` 评估本地回退归档聚合！
                            if probed_fp_opt.as_deref() != Some(base_fp.as_str()) {
                                after_exact_prompt.push(lt);
                            }
                            continue;
                        }
                        let is_guarded_prompt =
                            self.dual_guard_by_s1_prompt.contains_key(encoded_prompt)
                                || self.dual_guard_by_s2_prompt.contains_key(encoded_prompt);
                        let guarded_owner_fp = if is_guarded_prompt {
                            resolve_established_prompt_owner_on_conn(
                                tx,
                                session_id,
                                encoded_prompt,
                            )?
                            .1
                        } else {
                            None
                        };
                        let any_real_in_db = if let Some(&cached) =
                            self.prompt_has_real_in_db_cache.get(encoded_prompt)
                        {
                            cached
                        } else {
                            let v = has_any_real_model_for_turn_on_conn(
                                tx,
                                session_id,
                                encoded_prompt,
                            )?;
                            self.prompt_has_real_in_db_cache
                                .insert(encoded_prompt.clone(), v);
                            v
                        };
                        let mut probed_target_fp: Option<String> = None;
                        let mut matched_this_fp = false;
                        if guarded_owner_fp
                            .as_deref()
                            .is_none_or(|ofp| ofp == base_fp.as_str())
                        {
                            let exact_unk =
                                format!("grok_session:{session_id}:{encoded_prompt}:unknown");
                            if try_claim_unretired_archived_unknown_on_conn(
                                tx,
                                GROK_DATA_SOURCE,
                                &exact_unk,
                                &mut self.claimed_dedup_ids,
                            )? {
                                let arch_auth_fp =
                                    extract_archived_unknown_auth_fp_on_conn(tx, &exact_unk)?;
                                let arch_budget =
                                    extract_archived_unknown_budget_on_conn(tx, &exact_unk)?;
                                let already_covered_for_fp = match arch_auth_fp.as_deref() {
                                    Some(afp) => self
                                        .covered_arch_fps_by_prompt
                                        .get(encoded_prompt)
                                        .is_some_and(|s| s.contains(afp)),
                                    None => self
                                        .covered_arch_fps_by_prompt
                                        .get(encoded_prompt)
                                        .is_some_and(|s| !s.is_empty()),
                                };
                                if already_covered_for_fp {
                                    self.claimed_dedup_ids.remove(&exact_unk);
                                } else {
                                    let req_fp =
                                        guarded_owner_fp.clone().or_else(|| arch_auth_fp.clone());
                                    let mut all_peer_evs = Vec::new();
                                    let mut all_peer_wids = Vec::new();
                                    let mut all_distinct_fps = HashSet::new();
                                    let mut scoped_evs = Vec::new();
                                    let mut scoped_wids = Vec::new();
                                    let mut distinct_fps = HashSet::new();
                                    if let Some(peers) =
                                        scan.events_by_encoded_prompt.get(encoded_prompt)
                                    {
                                        for &peer_ev in peers {
                                            let mut peer_unplanned = Vec::new();
                                            if let Some(wids) = scan.work_ids_by_event.get(&peer_ev)
                                            {
                                                for &wid in wids {
                                                    if scan.work_items[wid].model != "unknown"
                                                        && !self.work_plans.contains_key(&wid)
                                                    {
                                                        peer_unplanned.push(wid);
                                                    }
                                                }
                                            }
                                            if !peer_unplanned.is_empty() {
                                                all_distinct_fps
                                                    .insert(scan.event_base_fps[peer_ev].clone());
                                                all_peer_evs.push(peer_ev);
                                                all_peer_wids
                                                    .extend(peer_unplanned.iter().copied());
                                                if req_fp.as_deref().is_none_or(|ofp| {
                                                    scan.event_base_fps[peer_ev] == ofp
                                                }) {
                                                    distinct_fps.insert(
                                                        scan.event_base_fps[peer_ev].clone(),
                                                    );
                                                    scoped_evs.push(peer_ev);
                                                    scoped_wids.extend(peer_unplanned);
                                                }
                                            }
                                        }
                                    }
                                    let mut used_cross_time = false;
                                    if scoped_wids.is_empty()
                                        && guarded_owner_fp.is_none()
                                        && !any_real_in_db
                                        && all_distinct_fps.len() == 1
                                    {
                                        let mut cand_sum = (0u64, 0u64, 0u64);
                                        for &w in &all_peer_wids {
                                            cand_sum.0 = cand_sum
                                                .0
                                                .saturating_add(u64::from(scan.work_items[w].cin));
                                            cand_sum.1 = cand_sum
                                                .1
                                                .saturating_add(u64::from(scan.work_items[w].cout));
                                            cand_sum.2 = cand_sum
                                                .2
                                                .saturating_add(u64::from(scan.work_items[w].ccr));
                                        }
                                        let exact_cross_time =
                                            arch_budget.is_some_and(|(bin, bout, bcr)| {
                                                cand_sum
                                                    == (
                                                        u64::from(bin),
                                                        u64::from(bout),
                                                        u64::from(bcr),
                                                    )
                                            });
                                        if exact_cross_time {
                                            scoped_evs = all_peer_evs;
                                            scoped_wids = all_peer_wids;
                                            used_cross_time = true;
                                        }
                                    }
                                    if req_fp.is_none() && distinct_fps.len() > 1 {
                                        self.claimed_dedup_ids.remove(&exact_unk);
                                        for wid in scoped_wids {
                                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                                        }
                                        matched_this_fp = true;
                                    } else if scoped_wids.is_empty() {
                                        self.claimed_dedup_ids.remove(&exact_unk);
                                    } else {
                                        let target_obs_fp =
                                            scan.work_items[scoped_wids[0]].base_fp.clone();
                                        probed_target_fp = Some(target_obs_fp.clone());
                                        matched_this_fp = target_obs_fp == base_fp.as_str();
                                        match allocate_against_unknown_budget(
                                            arch_budget,
                                            (0, 0, 0),
                                            false,
                                            &scoped_wids,
                                            true,
                                            |w| {
                                                (
                                                    scan.work_items[w].cin,
                                                    scan.work_items[w].cout,
                                                    scan.work_items[w].ccr,
                                                )
                                            },
                                        ) {
                                            UnknownBudgetAllocation::CoverSubset(chosen)
                                                if !chosen.is_empty() =>
                                            {
                                                if used_cross_time {
                                                    let orig_unk_sem: Option<String> = tx
                                                    .prepare_cached(
                                                        "SELECT semantic_id FROM session_usage_dedup
                                                         WHERE data_source = ?1 AND request_id = ?2",
                                                    )?
                                                    .query_row(
                                                        rusqlite::params![
                                                            GROK_DATA_SOURCE,
                                                            &exact_unk
                                                        ],
                                                        |r| r.get(0),
                                                    )
                                                    .ok();
                                                    if let (Some(ref sfp), Some(ref osem)) =
                                                        (&arch_auth_fp, &orig_unk_sem)
                                                    {
                                                        let orig_aliases =
                                                            list_linked_dedup_aliases_on_conn(
                                                                tx,
                                                                GROK_DATA_SOURCE,
                                                                &exact_unk,
                                                            )?;
                                                        let prov_models: Vec<String> = chosen
                                                            .iter()
                                                            .map(|&w| {
                                                                scan.work_items[w].model.clone()
                                                            })
                                                            .collect();
                                                        record_grok_xtime_provisional_on_conn(
                                                            tx,
                                                            session_id,
                                                            encoded_prompt,
                                                            sfp,
                                                            &target_obs_fp,
                                                            osem,
                                                            &orig_aliases,
                                                            &prov_models,
                                                        )?;
                                                    }
                                                }
                                                for &peer_ev in &scoped_evs {
                                                    self.event_has_existing_real_model
                                                        .insert(peer_ev);
                                                }
                                                let mut retire_slot = Some(exact_unk);
                                                for wid in chosen {
                                                    let (request_id, semantic_id) = scan
                                                        .compute_fresh_pair(
                                                            wid,
                                                            &self.unbound_fresh_ids,
                                                        );
                                                    self.work_plans.insert(
                                                        wid,
                                                        GrokWorkPlan::ArchivedUnderUnknownSkip {
                                                            retire_unk_id: retire_slot.take(),
                                                            origin_budget: arch_budget,
                                                            source_fp: arch_auth_fp.clone(),
                                                            request_id,
                                                            semantic_id,
                                                        },
                                                    );
                                                }
                                            }
                                            UnknownBudgetAllocation::Indeterminate {
                                                disputed_wids,
                                            } => {
                                                self.claimed_dedup_ids.remove(&exact_unk);
                                                for wid in disputed_wids {
                                                    self.work_plans
                                                        .insert(wid, GrokWorkPlan::Ambiguous);
                                                }
                                            }
                                            UnknownBudgetAllocation::CoverSubset(_) => {
                                                self.claimed_dedup_ids.remove(&exact_unk);
                                                for wid in scoped_wids {
                                                    self.work_plans
                                                        .insert(wid, GrokWorkPlan::Ambiguous);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        self.probed_exact_prompts_arch_unk
                            .insert(encoded_prompt.clone(), probed_target_fp);
                        if matched_this_fp {
                            continue;
                        }
                    }
                    after_exact_prompt.push(lt);
                }
                cand_turns = after_exact_prompt;
                cand_turns.retain(|lt| {
                    !scan
                        .turn_unplanned_real_wids(lt, &self.work_plans)
                        .is_empty()
                });
                if cand_turns.is_empty() {
                    continue;
                }

                let unk_bound_prefix = format!("grok_session_prune_bound:{base_fp}:unknown:");
                let mut unclaimed_unk_bounds = list_unclaimed_prune_bound_dedup_on_conn(
                    tx,
                    GROK_DATA_SOURCE,
                    &unk_bound_prefix,
                    &self.claimed_dedup_ids,
                )?;
                let archived_unk_fb = get_unclaimed_grok_archived_fallback_cached(
                    tx,
                    &mut self.archived_fb_cache_by_fp,
                    session_id,
                    base_fp,
                    "unknown",
                    &self.claimed_dedup_ids,
                )?;

                // 2D-c：联合核对剩余未认领 `prune_bound(:unknown)` 与 `archived_fb(:unknown)` 组（含预算准入校验）
                let total_rem_unk_arch = unclaimed_unk_bounds.len() + archived_unk_fb.len();
                if total_rem_unk_arch == 0 {
                    if cand_turns.len() == 1
                        && self.logical_fp_counts.get(base_fp).copied().unwrap_or(0) <= 1
                    {
                        let lt = &cand_turns[0];
                        if !lt.member_evs.is_empty() {
                            let fallback_unk_req =
                                format!("grok_session:{session_id}:fallback:{base_fp}:unknown");
                            if !has_any_unclaimed_real_model_for_turn_on_conn(
                                tx,
                                session_id,
                                &format!("fallback:{base_fp}"),
                                &self.claimed_live_fallback_ids,
                                &self.claimed_dedup_ids,
                            )? && try_claim_unretired_archived_unknown_on_conn(
                                tx,
                                GROK_DATA_SOURCE,
                                &fallback_unk_req,
                                &mut self.claimed_dedup_ids,
                            )? {
                                let fb_budget =
                                    extract_archived_unknown_budget_on_conn(tx, &fallback_unk_req)?;
                                assign_turn_archived_unknown_with_budget(
                                    lt,
                                    fallback_unk_req,
                                    fb_budget,
                                    &mut self.claimed_dedup_ids,
                                    &mut self.event_has_existing_real_model,
                                    &mut self.work_plans,
                                );
                            }
                        }
                    }
                } else if cand_turns.len() == 1 && total_rem_unk_arch == 1 {
                    let (old_unk_id, old_budget) =
                        if let Some((id, sem)) = unclaimed_unk_bounds.pop() {
                            let b = parse_dedup_counters(&sem);
                            (id, b)
                        } else {
                            (archived_unk_fb[0].0.clone(), archived_unk_fb[0].2)
                        };
                    self.claimed_dedup_ids.insert(old_unk_id.clone());
                    let resolved_budget = match old_budget {
                        Some(b) => Some(b),
                        None => extract_archived_unknown_budget_on_conn(tx, &old_unk_id)?,
                    };
                    assign_turn_archived_unknown_with_budget(
                        &cand_turns[0],
                        old_unk_id,
                        resolved_budget,
                        &mut self.claimed_dedup_ids,
                        &mut self.event_has_existing_real_model,
                        &mut self.work_plans,
                    );
                } else if unclaimed_unk_bounds.is_empty()
                    && cand_turns.iter().all(|lt| lt.encoded_prompt.is_none())
                    && cand_turns.len() <= archived_unk_fb.len()
                    && archived_unk_fb.iter().all(|(_, _, c)| c.is_none())
                {
                    for (lt, (old_unk_id, _, old_b)) in
                        cand_turns.iter().zip(archived_unk_fb.iter())
                    {
                        self.claimed_dedup_ids.insert(old_unk_id.clone());
                        assign_turn_archived_unknown_with_budget(
                            lt,
                            old_unk_id.clone(),
                            *old_b,
                            &mut self.claimed_dedup_ids,
                            &mut self.event_has_existing_real_model,
                            &mut self.work_plans,
                        );
                    }
                } else {
                    for lt in cand_turns {
                        for wid in scan.turn_unplanned_real_wids(&lt, &self.work_plans) {
                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
