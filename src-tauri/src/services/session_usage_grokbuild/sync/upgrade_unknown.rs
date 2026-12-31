use super::*;

impl Resolution {
    fn plan_upgraded_real_wids(
        &mut self,
        scan: &Scan<'_>,
        ev_indices_to_mark: &[usize],
        unk_id: String,
        real_wids: Vec<usize>,
        next_upgrade_rank_by_group: &mut HashMap<(String, String), u32>,
    ) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        self.claimed_unknown_for_upgrade.insert(unk_id.clone());
        for &eidx in ev_indices_to_mark {
            self.upgrading_unknown_by_event.insert(eidx);
        }
        let gid = self.next_upgrade_group_id;
        self.next_upgrade_group_id = gid.saturating_add(1);
        self.upgrading_live_unk_by_group.insert(gid, unk_id);
        for wid in real_wids {
            self.upgrade_group_of_wid.insert(wid, gid);
            let it = &scan.work_items[wid];
            if let Some(ref stable_id) = it.stable_req_id {
                self.reserved_pending_ids.insert(stable_id.clone());
                self.work_plans.insert(
                    wid,
                    GrokWorkPlan::ProceedFresh {
                        request_id: stable_id.clone(),
                        semantic_id: it.pos_semantic_id.clone(),
                    },
                );
            } else {
                let cache_key = (it.base_fp.clone(), it.model.clone());
                if !self.live_id_sets_by_group.contains_key(&cache_key) {
                    let loaded = get_grok_live_fallback_group_cached(
                        tx,
                        &mut self.live_fb_cache_by_fp,
                        session_id,
                        &it.base_fp,
                        &it.model,
                    )?;
                    let id_set: HashSet<String> =
                        loaded.iter().map(|(id, ..)| id.clone()).collect();
                    self.live_id_sets_by_group.insert(cache_key.clone(), id_set);
                }
                let empty_live_ids: HashSet<String> = HashSet::new();
                let live_ids = self
                    .live_id_sets_by_group
                    .get(&cache_key)
                    .unwrap_or(&empty_live_ids);
                if self.loaded_ranked_dedup_fps.insert(it.base_fp.clone()) {
                    let rank0_fb_prefix =
                        format!("grok_session:{session_id}:fallback:{}:", it.base_fp);
                    let rank0_fb_upper = binary_prefix_upper_bound(&rank0_fb_prefix);
                    let ranked_fb_prefix =
                        format!("grok_session:{session_id}:fallback:{}#", it.base_fp);
                    let ranked_fb_upper = binary_prefix_upper_bound(&ranked_fb_prefix);
                    let mut stmt = tx.prepare_cached(
                        "SELECT request_id FROM session_usage_dedup
                             WHERE data_source = ?1 AND request_id >= ?2 AND request_id < ?3
                             UNION ALL
                             SELECT request_id FROM session_usage_dedup
                             WHERE data_source = ?1 AND request_id >= ?4 AND request_id < ?5",
                    )?;
                    let all_fp_dedup_keys: Vec<String> = stmt
                        .query_map(
                            rusqlite::params![
                                GROK_DATA_SOURCE,
                                &rank0_fb_prefix,
                                &rank0_fb_upper,
                                &ranked_fb_prefix,
                                &ranked_fb_upper
                            ],
                            |r| r.get(0),
                        )?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| {
                            AppError::Database(format!("分区查询 Grok 升级指纹已占账本键失败: {e}"))
                        })?;
                    for k in all_fp_dedup_keys {
                        if let Some((_, m)) =
                            extract_grok_fallback_turn_slot(session_id, &k, &it.base_fp)
                        {
                            self.existing_dedup_by_fp_model
                                .entry((it.base_fp.clone(), m))
                                .or_default()
                                .insert(k);
                        }
                    }
                }
                let empty_existing: HashSet<String> = HashSet::new();
                let existing_dedup_ids = self
                    .existing_dedup_by_fp_model
                    .get(&cache_key)
                    .unwrap_or(&empty_existing);
                let extra_occ = self
                    .extra_occupied_by_group
                    .entry(cache_key.clone())
                    .or_default();
                let rank_cursor = next_upgrade_rank_by_group.entry(cache_key).or_insert(1u32);
                let is_taken =
                    |cand: &str, occ: &HashSet<String>, pending: &HashSet<String>| -> bool {
                        live_ids.contains(cand)
                            || self.retired_occupied_ids.contains(cand)
                            || self.claimed_dedup_ids.contains(cand)
                            || existing_dedup_ids.contains(cand)
                            || occ.contains(cand)
                            || pending.contains(cand)
                    };
                let fresh_req_id =
                    if !is_taken(&it.pos_fallback_id, extra_occ, &self.reserved_pending_ids) {
                        it.pos_fallback_id.clone()
                    } else {
                        loop {
                            let rank = *rank_cursor;
                            *rank_cursor = rank.saturating_add(1);
                            let cand = format!(
                                "grok_session:{session_id}:fallback:{}#{rank}:{}",
                                it.base_fp, it.model
                            );
                            if !is_taken(&cand, extra_occ, &self.reserved_pending_ids) {
                                break cand;
                            }
                        }
                    };
                extra_occ.insert(fresh_req_id.clone());
                self.reserved_pending_ids.insert(fresh_req_id.clone());
                self.claimed_live_fallback_ids.insert(fresh_req_id.clone());
                let sem_id = grok_semantic_id_from_fallback_req_id(
                    &fresh_req_id,
                    session_id,
                    &it.base_fp,
                    &it.model,
                );
                self.work_plans.insert(
                    wid,
                    GrokWorkPlan::ProceedFresh {
                        request_id: fresh_req_id,
                        semantic_id: sem_id,
                    },
                );
            }
        }
        Ok(())
    }
}

impl Resolution {
    pub(super) fn upgrade_unknown(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        let events = scan.events;
        // Phase 1B（P1 #6, #7, #8, Pass-9 P1 #5 & Pass-29 P1 #7/#8/#9/#10/#11 & P2 #16）：真实模型事件在进入存活回退消解前：
        // 1) 带 `prompt_id` 的事件最先检查自身精确 `grok_session:{sid}:{prompt_id}:unknown` 占位权属（按权威语义指纹限定候选桶并强制预算准入）；
        // 2) 对剩余事件按 1 对 1 消费既有 `live_real` / `arch_exact` 匹配作为升级否决证据；
        // 3) 以 `O(1)` 计数元组队列匹配未保留存活 `unknown` 占位行，按唯一逻辑轮次组号 `upgrade_group_id` 绑定退役动作，
        //    并在事务内按 `base_fp` 单次分区缓存已占回退账本键。
        let mut next_upgrade_rank_by_group: HashMap<(String, String), u32> = HashMap::new();
        let mut processed_prompts_1ba: HashSet<String> = HashSet::new();
        for (base_fp, ev_indices) in &scan.events_by_fp {
            let Some(&first_ev) = ev_indices.first() else {
                continue;
            };
            let all_live_unknown = scan.load_live_unknown_for_fp(
                base_fp,
                events[first_ev].created_at,
                &self.claimed_live_fallback_ids,
                &self.claimed_dedup_ids,
            )?;

            // 1B-a：利用 O(E) 预建的 `events_by_encoded_prompt` 索引对每个稳定 prompt 仅处理一次（Pass-27 P1 #3/#5, Pass-28 P1 #7/#8 & Pass-29 P1 #7/#8/#9/#10）：
            // - 若 `prompt_id:unknown` 为未退役归档行，严格以其权威语义指纹 `auth_fp` 选择同指纹候选桶并执行预算/唯一子集准入，
            //   绝不让异时间戳同 prompt 兄弟（如 `[p(B):X, p(G):M]`）误占或篡改归档指纹，也绝不无条件吞没超预算新增模型！
            for &ev_idx in ev_indices {
                let Some(ref encoded_prompt) = scan.encoded_prompt_by_event[ev_idx] else {
                    continue;
                };
                let current_ev_has_unplanned_real =
                    scan.work_ids_by_event.get(&ev_idx).is_some_and(|wids| {
                        wids.iter().any(|wid| {
                            scan.work_items[*wid].model != "unknown"
                                && !self.work_plans.contains_key(wid)
                        })
                    });
                if !current_ev_has_unplanned_real || processed_prompts_1ba.contains(encoded_prompt)
                {
                    continue;
                }
                let exact_unk_id = format!("grok_session:{session_id}:{encoded_prompt}:unknown");
                if self.event_has_existing_real_model.contains(&ev_idx)
                    && !is_unretired_archived_unknown_on_conn(tx, &exact_unk_id)?
                {
                    continue;
                }
                processed_prompts_1ba.insert(encoded_prompt.clone());
                let is_guarded_prompt = self.dual_guard_by_s1_prompt.contains_key(encoded_prompt)
                    || self.dual_guard_by_s2_prompt.contains_key(encoded_prompt);
                let guarded_owner_fp = if is_guarded_prompt {
                    resolve_established_prompt_owner_on_conn(tx, session_id, encoded_prompt)?.1
                } else {
                    None
                };
                let mut prompt_peer_evs: Vec<usize> = Vec::new();
                let mut all_prompt_real_wids: Vec<usize> = Vec::new();
                let mut distinct_peer_fps: HashSet<String> = HashSet::new();
                if let Some(peers) = scan.events_by_encoded_prompt.get(encoded_prompt) {
                    for &peer_ev in peers {
                        if let Some(ref req_fp) = guarded_owner_fp {
                            if &scan.event_base_fps[peer_ev] != req_fp {
                                continue;
                            }
                        }
                        let mut peer_unplanned = Vec::new();
                        if let Some(pwids) = scan.work_ids_by_event.get(&peer_ev) {
                            for &wid in pwids {
                                if scan.work_items[wid].model != "unknown"
                                    && !self.work_plans.contains_key(&wid)
                                {
                                    peer_unplanned.push(wid);
                                }
                            }
                        }
                        if !peer_unplanned.is_empty() {
                            distinct_peer_fps.insert(scan.event_base_fps[peer_ev].clone());
                            prompt_peer_evs.push(peer_ev);
                            all_prompt_real_wids.extend(peer_unplanned);
                        }
                    }
                }
                if all_prompt_real_wids.is_empty() {
                    continue;
                }
                let exact_unk_live: bool = tx
                    .prepare_cached(
                        "SELECT EXISTS(SELECT 1 FROM proxy_request_logs
                     WHERE data_source = 'grok_session' AND request_id = ?1)",
                    )
                    .and_then(|mut stmt| stmt.query_row([&exact_unk_id], |r| r.get(0)))
                    .map_err(|e| {
                        AppError::Database(format!("查询 Grok 精确 unknown 占位行失败: {e}"))
                    })?;
                if exact_unk_live
                    && !self.reserved_unknown_ids.contains(&exact_unk_id)
                    && !self.claimed_unknown_for_upgrade.contains(&exact_unk_id)
                {
                    let live_auth_fp = if distinct_peer_fps.len() > 1 {
                        extract_archived_unknown_auth_fp_on_conn(tx, &exact_unk_id)?
                    } else {
                        None
                    };
                    let (chosen_evs, chosen_wids): (Vec<usize>, Vec<usize>) =
                        if let Some(ref lfp) = live_auth_fp {
                            let evs: Vec<usize> = prompt_peer_evs
                                .iter()
                                .copied()
                                .filter(|&pev| &scan.event_base_fps[pev] == lfp)
                                .collect();
                            let wids: Vec<usize> = all_prompt_real_wids
                                .iter()
                                .copied()
                                .filter(|&w| &scan.work_items[w].base_fp == lfp)
                                .collect();
                            (evs, wids)
                        } else {
                            (prompt_peer_evs, all_prompt_real_wids)
                        };
                    if !chosen_wids.is_empty()
                        && !chosen_evs
                            .iter()
                            .any(|ev| self.event_has_existing_real_model.contains(ev))
                    {
                        self.plan_upgraded_real_wids(
                            scan,
                            &chosen_evs,
                            exact_unk_id,
                            chosen_wids,
                            &mut next_upgrade_rank_by_group,
                        )?;
                    }
                } else {
                    let any_real_in_db = if let Some(&cached) =
                        self.prompt_has_real_in_db_cache.get(encoded_prompt)
                    {
                        cached
                    } else {
                        let v =
                            has_any_real_model_for_turn_on_conn(tx, session_id, encoded_prompt)?;
                        self.prompt_has_real_in_db_cache
                            .insert(encoded_prompt.clone(), v);
                        v
                    };
                    let mut probed_target_fp: Option<String> = None;
                    if try_claim_unretired_archived_unknown_on_conn(
                        tx,
                        GROK_DATA_SOURCE,
                        &exact_unk_id,
                        &mut self.claimed_dedup_ids,
                    )? {
                        let arch_auth_fp =
                            extract_archived_unknown_auth_fp_on_conn(tx, &exact_unk_id)?;
                        let arch_budget =
                            extract_archived_unknown_budget_on_conn(tx, &exact_unk_id)?;
                        // Pass-31 P1 #1：仅当该指纹已安装覆盖起源（或双解守卫指纹冲突）时才拒绝认领，
                        // 允许已先行入账无争议超预算兄弟（如 `X01..X20`）的事件在复扫或消解争议时继续认领其尚未退役的 `p:unknown`！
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
                        let fp_conflict = matches!(
                            (&guarded_owner_fp, &arch_auth_fp),
                            (Some(g), Some(a)) if g != a
                        );
                        if already_covered_for_fp || fp_conflict {
                            self.claimed_dedup_ids.remove(&exact_unk_id);
                        } else {
                            let req_fp = guarded_owner_fp.clone().or_else(|| arch_auth_fp.clone());
                            if req_fp.is_none() && distinct_peer_fps.len() > 1 {
                                self.claimed_dedup_ids.remove(&exact_unk_id);
                                for wid in all_prompt_real_wids {
                                    self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                                }
                            } else {
                                let (mut scoped_evs, mut scoped_wids): (Vec<usize>, Vec<usize>) =
                                    if let Some(ref rfp) = req_fp {
                                        let evs: Vec<usize> = prompt_peer_evs
                                            .iter()
                                            .copied()
                                            .filter(|&pev| &scan.event_base_fps[pev] == rfp)
                                            .collect();
                                        let wids: Vec<usize> = all_prompt_real_wids
                                            .iter()
                                            .copied()
                                            .filter(|&w| &scan.work_items[w].base_fp == rfp)
                                            .collect();
                                        (evs, wids)
                                    } else {
                                        (prompt_peer_evs.clone(), all_prompt_real_wids.clone())
                                    };
                                let mut used_cross_time = false;
                                // Pass-30 P1 #2 & Pass-31 P1 #3：跨时刻唯一升级要求数据库尚无真实模型且存在有限相等预算，并记录可逆溯源！
                                if scoped_wids.is_empty()
                                    && guarded_owner_fp.is_none()
                                    && !any_real_in_db
                                    && distinct_peer_fps.len() == 1
                                {
                                    let mut cand_sum = (0u64, 0u64, 0u64);
                                    for &w in &all_prompt_real_wids {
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
                                                == (u64::from(bin), u64::from(bout), u64::from(bcr))
                                        });
                                    if exact_cross_time {
                                        scoped_evs = prompt_peer_evs;
                                        scoped_wids = all_prompt_real_wids;
                                        used_cross_time = true;
                                    }
                                }
                                if scoped_wids.is_empty() {
                                    self.claimed_dedup_ids.remove(&exact_unk_id);
                                } else {
                                    let target_obs_fp =
                                        scan.work_items[scoped_wids[0]].base_fp.clone();
                                    probed_target_fp = Some(target_obs_fp.clone());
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
                                                        &exact_unk_id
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
                                                            &exact_unk_id,
                                                        )?;
                                                    let prov_models: Vec<String> = chosen
                                                        .iter()
                                                        .map(|&w| scan.work_items[w].model.clone())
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
                                            for &pev in &scoped_evs {
                                                self.event_has_existing_real_model.insert(pev);
                                            }
                                            let mut retire_slot = Some(exact_unk_id);
                                            for wid in chosen {
                                                let it = &scan.work_items[wid];
                                                let req_id = it
                                                    .stable_req_id
                                                    .clone()
                                                    .unwrap_or_else(|| it.pos_fallback_id.clone());
                                                self.work_plans.insert(
                                                    wid,
                                                    GrokWorkPlan::ArchivedUnderUnknownSkip {
                                                        retire_unk_id: retire_slot.take(),
                                                        origin_budget: arch_budget,
                                                        source_fp: arch_auth_fp.clone(),
                                                        request_id: req_id,
                                                        semantic_id: it.pos_semantic_id.clone(),
                                                    },
                                                );
                                            }
                                        }
                                        UnknownBudgetAllocation::Indeterminate {
                                            disputed_wids,
                                        } => {
                                            self.claimed_dedup_ids.remove(&exact_unk_id);
                                            for wid in disputed_wids {
                                                self.work_plans
                                                    .insert(wid, GrokWorkPlan::Ambiguous);
                                            }
                                        }
                                        UnknownBudgetAllocation::CoverSubset(_) => {
                                            self.claimed_dedup_ids.remove(&exact_unk_id);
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
                }
            }

            // 1B-b（Pass-31 P1 #11, P1 #12, P2 #18 & P2 #19）：
            // 1) 按资格类别（仅无 ID 可认领的存活/已归档关联所有者 vs 稳定与无 ID 共享的生成式存活回退/`prune_bound`/普通 `archived_fb`）
            //    与计数元组 `(cin, cout, ccr)` 建立 `O(1)` `VecDeque` 否决池，彻底消除混合重放的 `E(E+1)/2` 线性扫描；
            // 2) 在消费任何共享真实模型否决容量之前，先检测稳定认领方对不足共享否决池的竞争（`s_dem > 0 && shared_cap > 0 && shared_dem > shared_cap`），
            //    对称保持 `Ambiguous` 并锁定竞争池，绝不让首行抢占归档否决而次行抢占存活 `U` 升级！
            let mut eligible_live_unk_by_tuple: HashMap<(u32, u32, u32), VecDeque<String>> =
                HashMap::new();
            for (uid, uin, uout, ucr) in &all_live_unknown {
                if !self.reserved_unknown_ids.contains(uid)
                    && !self.claimed_unknown_for_upgrade.contains(uid)
                {
                    eligible_live_unk_by_tuple
                        .entry((*uin, *uout, *ucr))
                        .or_default()
                        .push_back(uid.clone());
                }
            }
            if eligible_live_unk_by_tuple.is_empty() {
                continue;
            }
            let logical_turns_1b = scan.build_logical_turns_for_fp(ev_indices, &self.work_plans);
            type NonVetoed1bTurn = (GrokLogicalTurn, Vec<usize>);
            let mut cand_turns_1b: Vec<NonVetoed1bTurn> = Vec::new();
            let mut candidate_models_1b: HashSet<String> = HashSet::new();
            let mut stable_demand_by_bucket: HashMap<(String, (u32, u32, u32)), usize> =
                HashMap::new();
            let mut idless_demand_by_bucket: HashMap<(String, (u32, u32, u32)), usize> =
                HashMap::new();
            for lt in logical_turns_1b {
                if lt.member_evs.iter().any(|ev| {
                    self.event_has_existing_real_model.contains(ev)
                        || self.upgrading_unknown_by_event.contains(ev)
                }) {
                    continue;
                }
                let mut real_wids: Vec<usize> = Vec::new();
                let mut turn_has_ambig = false;
                for &ev_idx in &lt.member_evs {
                    if let Some(ev_wids) = scan.work_ids_by_event.get(&ev_idx) {
                        for &wid in ev_wids {
                            if matches!(self.work_plans.get(&wid), Some(GrokWorkPlan::Ambiguous)) {
                                turn_has_ambig = true;
                            } else if scan.work_items[wid].model != "unknown"
                                && !self.work_plans.contains_key(&wid)
                            {
                                real_wids.push(wid);
                            }
                        }
                    }
                }
                if turn_has_ambig || real_wids.is_empty() {
                    continue;
                }
                for &wid in &real_wids {
                    let it = &scan.work_items[wid];
                    candidate_models_1b.insert(it.model.clone());
                    let bkey = (it.model.clone(), (it.cin, it.cout, it.ccr));
                    if it.has_entry_id {
                        *stable_demand_by_bucket.entry(bkey).or_insert(0) += 1;
                    } else {
                        *idless_demand_by_bucket.entry(bkey).or_insert(0) += 1;
                    }
                }
                cand_turns_1b.push((lt, real_wids));
            }
            if cand_turns_1b.is_empty() {
                continue;
            }

            type VetoQueueMap = HashMap<(String, (u32, u32, u32)), VecDeque<String>>;
            let mut idless_only_veto_queues: VetoQueueMap = HashMap::new();
            let mut shared_live_veto_queues: VetoQueueMap = HashMap::new();
            let mut shared_arch_veto_queues: VetoQueueMap = HashMap::new();
            for m in &candidate_models_1b {
                let cache_key = (base_fp.clone(), m.clone());
                let live_rows = get_grok_live_fallback_group_cached(
                    tx,
                    &mut self.live_fb_cache_by_fp,
                    session_id,
                    base_fp,
                    m,
                )?;
                self.live_id_sets_by_group
                    .entry(cache_key)
                    .or_insert_with(|| live_rows.iter().map(|(id, ..)| id.clone()).collect());
                for (lid, lin, lout, lcr) in live_rows {
                    if !self.claimed_live_fallback_ids.contains(&lid)
                        && !self.claimed_dedup_ids.contains(&lid)
                    {
                        shared_live_veto_queues
                            .entry((m.clone(), (lin, lout, lcr)))
                            .or_default()
                            .push_back(lid);
                    }
                }
                for (oid, oin, oout, ocr) in get_unclaimed_grok_linked_live_owners_cached(
                    tx,
                    &mut self.linked_live_cache_by_fp,
                    &mut self.retired_occupied_ids,
                    session_id,
                    base_fp,
                    m,
                    &self.claimed_dedup_ids,
                )? {
                    idless_only_veto_queues
                        .entry((m.clone(), (oin, oout, ocr)))
                        .or_default()
                        .push_back(oid);
                }
                for owner in get_unclaimed_grok_archived_linked_owners_cached(
                    tx,
                    &mut self.archived_linked_cache_by_fp,
                    &mut self.retired_occupied_ids,
                    session_id,
                    base_fp,
                    m,
                    &self.claimed_dedup_ids,
                )? {
                    if let Some(tuple) = owner.counters {
                        idless_only_veto_queues
                            .entry((m.clone(), tuple))
                            .or_default()
                            .push_back(owner.owner_id);
                    }
                }
                let bound_prefix = format!("grok_session_prune_bound:{base_fp}:{m}:");
                for (bid, bsem) in list_unclaimed_prune_bound_dedup_on_conn(
                    tx,
                    GROK_DATA_SOURCE,
                    &bound_prefix,
                    &self.claimed_dedup_ids,
                )? {
                    if let Some(tuple) = parse_dedup_counters(&bsem) {
                        shared_arch_veto_queues
                            .entry((m.clone(), tuple))
                            .or_default()
                            .push_back(bid);
                    }
                }
                for (fid, _, fcounters) in get_unclaimed_grok_archived_fallback_cached(
                    tx,
                    &mut self.archived_fb_cache_by_fp,
                    session_id,
                    base_fp,
                    m,
                    &self.claimed_dedup_ids,
                )? {
                    if let Some(tuple) = fcounters {
                        shared_arch_veto_queues
                            .entry((m.clone(), tuple))
                            .or_default()
                            .push_back(fid);
                    }
                }
            }

            let mut contested_veto_buckets: HashSet<(String, (u32, u32, u32))> = HashSet::new();
            for (bkey, &s_dem) in &stable_demand_by_bucket {
                if s_dem == 0 {
                    continue;
                }
                let i_dem = idless_demand_by_bucket.get(bkey).copied().unwrap_or(0);
                let idless_only_cap = idless_only_veto_queues.get(bkey).map_or(0, VecDeque::len);
                let rem_i_dem = i_dem.saturating_sub(idless_only_cap);
                let shared_dem = s_dem + rem_i_dem;
                let live_cap = shared_live_veto_queues.get(bkey).map_or(0, VecDeque::len);
                let arch_cap = shared_arch_veto_queues.get(bkey).map_or(0, VecDeque::len);
                let shared_cap = live_cap + arch_cap;
                if shared_cap > 0 && shared_dem > shared_cap {
                    contested_veto_buckets.insert(bkey.clone());
                    if let Some(q) = shared_live_veto_queues.get_mut(bkey) {
                        while let Some(lid) = q.pop_front() {
                            self.claimed_live_fallback_ids.insert(lid);
                        }
                    }
                    if let Some(q) = shared_arch_veto_queues.get_mut(bkey) {
                        while let Some(aid) = q.pop_front() {
                            self.claimed_dedup_ids.insert(aid);
                        }
                    }
                }
            }

            enum VetoPopKind {
                IdlessOnly((String, (u32, u32, u32)), String),
                SharedLive((String, (u32, u32, u32)), String),
                SharedArch((String, (u32, u32, u32)), String),
            }
            let mut non_vetoed_1b_by_tuple: BTreeMap<(u32, u32, u32), Vec<NonVetoed1bTurn>> =
                BTreeMap::new();
            for (lt, real_wids) in cand_turns_1b {
                let hits_contested = real_wids.iter().any(|&w| {
                    let it = &scan.work_items[w];
                    contested_veto_buckets.contains(&(it.model.clone(), (it.cin, it.cout, it.ccr)))
                });
                if hits_contested {
                    if let Some(q) = eligible_live_unk_by_tuple.get_mut(&lt.aggregate) {
                        while let Some(uid) = q.pop_front() {
                            self.claimed_unknown_for_upgrade.insert(uid);
                        }
                    }
                    for wid in real_wids {
                        self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                    }
                    continue;
                }

                let mut provisional_pops: Vec<VetoPopKind> = Vec::with_capacity(real_wids.len());
                let mut all_wids_have_distinct_existing_real = true;
                for &wid in &real_wids {
                    let it = &scan.work_items[wid];
                    let bkey = (it.model.clone(), (it.cin, it.cout, it.ccr));
                    if !it.has_entry_id {
                        if let Some(oid) = idless_only_veto_queues
                            .get_mut(&bkey)
                            .and_then(VecDeque::pop_front)
                        {
                            provisional_pops.push(VetoPopKind::IdlessOnly(bkey, oid));
                            continue;
                        }
                    }
                    if let Some(lid) = shared_live_veto_queues
                        .get_mut(&bkey)
                        .and_then(VecDeque::pop_front)
                    {
                        provisional_pops.push(VetoPopKind::SharedLive(bkey, lid));
                        continue;
                    }
                    if let Some(aid) = shared_arch_veto_queues
                        .get_mut(&bkey)
                        .and_then(VecDeque::pop_front)
                    {
                        provisional_pops.push(VetoPopKind::SharedArch(bkey, aid));
                        continue;
                    }
                    if !it.has_entry_id
                        && has_unclaimed_legacy_prune_alias_on_conn(
                            tx,
                            GROK_DATA_SOURCE,
                            &it.alias_base,
                            &self.consumed_legacy_aliases,
                            &self.claimed_dedup_ids,
                        )?
                    {
                        continue;
                    }
                    all_wids_have_distinct_existing_real = false;
                    break;
                }
                if all_wids_have_distinct_existing_real {
                    continue;
                }
                for popped in provisional_pops.into_iter().rev() {
                    match popped {
                        VetoPopKind::IdlessOnly(k, id) => {
                            idless_only_veto_queues.entry(k).or_default().push_front(id);
                        }
                        VetoPopKind::SharedLive(k, id) => {
                            shared_live_veto_queues.entry(k).or_default().push_front(id);
                        }
                        VetoPopKind::SharedArch(k, id) => {
                            shared_arch_veto_queues.entry(k).or_default().push_front(id);
                        }
                    }
                }
                non_vetoed_1b_by_tuple
                    .entry(lt.aggregate)
                    .or_default()
                    .push((lt, real_wids));
            }

            // Pass-30 P1 #8：与归档 `1C-arch-unk` 对齐，先按整轮聚合计数成组检查竞争稳定认领方，
            // 当多个逻辑轮次（含稳定 prompt）争夺不足的存活 `unknown`（如 `U(100/215) -> [p:{M, N}, q:R]`）时对称保持 `Ambiguous` 并保留存活 `U`，
            // 绝不把不可逆回退血统与别名偏袒绑定到文件首行，同时完整保留全无 ID 合法双胞胎升级行为！
            for (tuple, cand_group) in non_vetoed_1b_by_tuple {
                let avail_n = eligible_live_unk_by_tuple
                    .get(&tuple)
                    .map_or(0, VecDeque::len);
                if avail_n == 0 {
                    continue;
                }
                let has_competing_stable = cand_group.len() > avail_n
                    && cand_group.iter().any(|(lt, _)| lt.encoded_prompt.is_some());
                if has_competing_stable {
                    if let Some(q) = eligible_live_unk_by_tuple.get_mut(&tuple) {
                        while let Some(uid) = q.pop_front() {
                            self.claimed_unknown_for_upgrade.insert(uid);
                        }
                    }
                    for (_, rwids) in cand_group {
                        for wid in rwids {
                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                        }
                    }
                } else {
                    for (lt, real_wids) in cand_group {
                        let matched_uid = eligible_live_unk_by_tuple
                            .get_mut(&tuple)
                            .and_then(VecDeque::pop_front);
                        let Some(uid) = matched_uid else {
                            break;
                        };
                        self.plan_upgraded_real_wids(
                            scan,
                            &lt.member_evs,
                            uid,
                            real_wids,
                            &mut next_upgrade_rank_by_group,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
}
