use super::*;

impl<'a> Scan<'a> {
    pub(super) fn collect(
        tx: &'a rusqlite::Connection,
        session_id: &'a str,
        file_path_str: &'a str,
        events: &'a [GrokUsageEvent],
        now: i64,
    ) -> Result<Self, AppError> {
        let mut deferred = false;
        let mut pre_seen_fps: HashMap<String, u32> = HashMap::new();
        let mut idless_alias_counts: HashMap<String, u32> = HashMap::new();
        let mut event_aggregates: Vec<(u32, u32, u32)> = Vec::with_capacity(events.len());
        let mut event_base_fps: Vec<String> = Vec::with_capacity(events.len());
        let mut event_hashes: Vec<String> = Vec::with_capacity(events.len());
        let mut event_takeover: Vec<bool> = vec![false; events.len()];
        let mut work_items: Vec<GrokWorkItem> = Vec::new();
        let mut work_id_by_pos: HashMap<(usize, usize), usize> = HashMap::new();
        let mut work_ids_by_event: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut groups_by_fp_model: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
        let mut events_by_fp: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        // Pass-10 P1 #5 & Pass-27 P1 #6/#7/P2 #10：先确定沉降窗边界、时间戳级持久接管状态、预编码 prompt 索引
        // 及**同轮次（相同 `(base_fp, encoded_prompt)`）**已具备真实模型记录的集合；
        // 跨不同时间戳绝不压制 `unknown` 占位观察，且先于压制收集完整候选指纹集 `all_candidate_prompt_fps` 供双解建档守卫校验。
        let mut settled_count = 0usize;
        let mut encoded_prompt_by_event: Vec<Option<String>> = vec![None; events.len()];
        let mut events_by_encoded_prompt: HashMap<String, Vec<usize>> = HashMap::new();
        let mut all_candidate_prompt_fps: HashMap<String, HashSet<String>> = HashMap::new();
        for (idx, event) in events.iter().enumerate() {
            let total_in = clamp(
                event
                    .per_model
                    .iter()
                    .fold(0u64, |acc, (_, t)| acc.saturating_add(t.input)),
            );
            let total_out = clamp(
                event
                    .per_model
                    .iter()
                    .fold(0u64, |acc, (_, t)| acc.saturating_add(t.output)),
            );
            let total_cr = clamp(
                event
                    .per_model
                    .iter()
                    .fold(0u64, |acc, (_, t)| acc.saturating_add(t.cached)),
            );
            event_aggregates.push((total_in, total_out, total_cr));
            let base_fp = grok_event_fallback_fingerprint(session_id, event);
            let dup_rank = {
                let entry = pre_seen_fps.entry(base_fp.clone()).or_insert(0);
                let rank = *entry;
                *entry = entry.saturating_add(1);
                rank
            };
            let event_hash = if dup_rank == 0 {
                base_fp.clone()
            } else {
                format!("{base_fp}#{dup_rank}")
            };
            event_base_fps.push(base_fp);
            event_hashes.push(event_hash);

            if now.saturating_sub(event.created_at) < SETTLE_WINDOW_SECONDS {
                deferred = true;
                break;
            }
            settled_count += 1;

            let durable_tk_fp_key = format!("{session_id}\n{}", event_base_fps[idx]);
            let durable_takeover: bool = tx
                .prepare_cached(
                    "SELECT EXISTS(
                     SELECT 1 FROM session_usage_dedup
                     WHERE data_source = ?1 AND request_id = ?2
                 )",
                )
                .and_then(|mut s| {
                    s.query_row(
                        rusqlite::params![GROK_TAKEOVER_SKIP_SOURCE, &durable_tk_fp_key],
                        |r| r.get(0),
                    )
                })
                .map_err(|e| AppError::Database(format!("查询 Grok 持久接管跳过证据失败: {e}")))?;
            let takeover =
                durable_takeover || has_recent_grokbuild_proxy_activity(tx, event.created_at)?;
            event_takeover[idx] = takeover;
            if takeover || event.prompt_id.is_empty() {
                continue;
            }
            let enc_prompt = encode_grok_stable_prompt_segment(&event.prompt_id);
            encoded_prompt_by_event[idx] = Some(enc_prompt.clone());
            events_by_encoded_prompt
                .entry(enc_prompt.clone())
                .or_default()
                .push(idx);
            let any_billable = event.per_model.iter().any(|(_, turn)| {
                !(turn.is_zero() && !(turn.input_reported && turn.output_reported))
            });
            if any_billable {
                all_candidate_prompt_fps
                    .entry(enc_prompt)
                    .or_default()
                    .insert(event_base_fps[idx].clone());
            }
        }

        for (idx, event) in events.iter().take(settled_count).enumerate() {
            if event_takeover[idx] {
                continue;
            }
            let base_fp = &event_base_fps[idx];
            let event_hash = &event_hashes[idx];
            let has_entry_id = !event.prompt_id.is_empty();
            let enc_prompt_opt = encoded_prompt_by_event[idx].as_deref();
            let mut event_has_billable_work = false;
            for (model_idx, (model, turn)) in event.per_model.iter().enumerate() {
                if turn.is_zero() && !(turn.input_reported && turn.output_reported && has_entry_id)
                {
                    continue;
                }
                event_has_billable_work = true;
                let cin = clamp(turn.input);
                let cout = clamp(turn.output);
                let ccr = clamp(turn.cached);
                let alias_base = format!(
                    "grok_session_legacy:{session_id}:{}:{model}:{cin}:{cout}:{ccr}",
                    event.created_at
                );
                if !has_entry_id {
                    *idless_alias_counts.entry(alias_base.clone()).or_insert(0) += 1;
                }
                let pos_fallback_id =
                    format!("grok_session:{session_id}:fallback:{event_hash}:{model}");
                let pos_semantic_id = format!("grok_session_semantic:{event_hash}:{model}");
                let stable_req_id = enc_prompt_opt
                    .map(|enc_p| format!("grok_session:{session_id}:{enc_p}:{model}"));
                let wid = work_items.len();
                work_items.push(GrokWorkItem {
                    ev_idx: idx,
                    model_idx,
                    base_fp: base_fp.clone(),
                    model: model.clone(),
                    has_entry_id,
                    stable_req_id,
                    pos_fallback_id,
                    pos_semantic_id,
                    alias_base,
                    cin,
                    cout,
                    ccr,
                });
                work_id_by_pos.insert((idx, model_idx), wid);
                work_ids_by_event.entry(idx).or_default().push(wid);
                groups_by_fp_model
                    .entry((base_fp.clone(), model.clone()))
                    .or_default()
                    .push(wid);
            }
            if event_has_billable_work {
                events_by_fp.entry(base_fp.clone()).or_default().push(idx);
            }
        }

        // Pass-31 P2 #15：追踪无 ID 事件在兄弟争议（如 2D-c 非唯一子集）下独立落库的越界安全新鲜主键，
        // 确保后续复扫或争议消解时不会把该越界新鲜键误当作已确立轮次槽位反向压制未退役归档 `U` 或强行捆绑争议兄弟！
        let disputed_escape_ids: HashSet<String> = {
            let de_prefix = format!("disputed_escape:grok_session:{session_id}:");
            let de_upper = binary_prefix_upper_bound(&de_prefix);
            let mut stmt = tx.prepare_cached(
                "SELECT request_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id >= ?2 AND request_id < ?3",
            )?;
            let rows: Vec<String> = stmt
                .query_map(
                    rusqlite::params![GROK_FALLBACK_LINEAGE_SOURCE, &de_prefix, &de_upper],
                    |r| r.get(0),
                )?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| {
                    AppError::Database(format!("读取 Grok 争议事件越界新鲜标记失败: {e}"))
                })?;
            rows.into_iter()
                .filter_map(|k| k.strip_prefix("disputed_escape:").map(str::to_string))
                .collect()
        };
        Ok(Self {
            tx,
            session_id,
            file_path_str,
            events,
            idless_alias_counts,
            event_aggregates,
            event_base_fps,
            event_hashes,
            event_takeover,
            work_items,
            work_id_by_pos,
            work_ids_by_event,
            groups_by_fp_model,
            events_by_fp,
            encoded_prompt_by_event,
            events_by_encoded_prompt,
            all_candidate_prompt_fps,
            settled_count,
            deferred,
            disputed_escape_ids,
        })
    }
}

impl Scan<'_> {
    pub(super) fn load_live_unknown_for_fp(
        &self,
        base_fp: &str,
        created_at: i64,
        claimed_live_fb: &HashSet<String>,
        claimed_dedup: &HashSet<String>,
    ) -> Result<Vec<(String, u32, u32, u32)>, AppError> {
        let session_id = self.session_id;
        let rank0_unknown = format!("grok_session:{session_id}:fallback:{base_fp}:unknown");
        let ranked_alias_prefix = format!("grok_session:{session_id}:fallback:{base_fp}#");
        let ranked_alias_upper = binary_prefix_upper_bound(&ranked_alias_prefix);
        let idx_prefix = format!("grok_session:{session_id}:idx");
        let idx_upper = binary_prefix_upper_bound(&idx_prefix);
        let mut stmt = self.tx.prepare_cached(
            "SELECT l.request_id, l.input_tokens, l.output_tokens, l.cache_read_tokens
                 FROM proxy_request_logs l
                 WHERE l.data_source = 'grok_session'
                   AND +l.model = 'unknown'
                   AND (l.request_id = ?1
                        OR (l.request_id >= ?2 AND l.request_id < ?3)
                        OR (l.created_at = ?4
                            AND l.request_id >= ?5
                            AND l.request_id < ?6
                            AND NOT EXISTS (
                                SELECT 1 FROM session_usage_dedup d
                                WHERE d.data_source = 'grok_session'
                                  AND d.request_id = l.request_id
                                  AND d.has_entry_id = 1
                            )))
                 ORDER BY l.request_id",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![
                    &rank0_unknown,
                    &ranked_alias_prefix,
                    &ranked_alias_upper,
                    created_at,
                    &idx_prefix,
                    &idx_upper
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
            .map_err(|e| AppError::Database(format!("查询 Grok unknown 候选行失败: {e}")))?;
        Ok(mapped
            .into_iter()
            .filter(|(id, ..)| {
                if id == &rank0_unknown
                    || matches_ranked_dedup_key(id, &ranked_alias_prefix, &[":unknown"])
                {
                    true
                } else {
                    is_genuine_grok_legacy_idx_key(id, session_id, "unknown")
                        && !claimed_live_fb.contains(id)
                        && !claimed_dedup.contains(id)
                }
            })
            .collect())
    }
    // Pass-28 P1 #2/#3 & P2 #10：构建每指纹下的「逻辑轮次（GrokLogicalTurn）」视图：
    // 同 `(base_fp, encoded_prompt)` 的多行修正合并为单一逻辑轮次，其总计数由已折叠主条目的最终 `(cin, cout, ccr)` 汇总得出；
    // 无 ID 事件各自保持独立逻辑轮次。同时计算按逻辑轮次计数的 `logical_fp_counts` 供单例回退判定使用。
    pub(super) fn build_logical_turns_for_fp(
        &self,
        ev_indices: &[usize],
        work_plans_ref: &HashMap<usize, GrokWorkPlan>,
    ) -> Vec<GrokLogicalTurn> {
        let mut turns: Vec<GrokLogicalTurn> = Vec::new();
        let mut prompt_pos: HashMap<&str, usize> = HashMap::new();
        for &ev_idx in ev_indices {
            if self.event_takeover[ev_idx] {
                continue;
            }
            if let Some(ref enc_p) = self.encoded_prompt_by_event[ev_idx] {
                if let Some(&pos) = prompt_pos.get(enc_p.as_str()) {
                    turns[pos].member_evs.push(ev_idx);
                } else {
                    let pos = turns.len();
                    prompt_pos.insert(enc_p.as_str(), pos);
                    turns.push(GrokLogicalTurn {
                        encoded_prompt: Some(enc_p.clone()),
                        member_evs: vec![ev_idx],
                        aggregate: (0, 0, 0),
                    });
                }
            } else {
                turns.push(GrokLogicalTurn {
                    encoded_prompt: None,
                    member_evs: vec![ev_idx],
                    aggregate: self.event_aggregates[ev_idx],
                });
            }
        }
        for lt in &mut turns {
            if lt.encoded_prompt.is_some() {
                let mut seen_primaries: HashSet<usize> = HashSet::new();
                let mut sum_in = 0u64;
                let mut sum_out = 0u64;
                let mut sum_cr = 0u64;
                for &ev_idx in &lt.member_evs {
                    let Some(wids) = self.work_ids_by_event.get(&ev_idx) else {
                        continue;
                    };
                    for &wid in wids {
                        let canonical_wid = match work_plans_ref.get(&wid) {
                            Some(
                                GrokWorkPlan::Ambiguous | GrokWorkPlan::SuppressedPlaceholderSkip,
                            ) => continue,
                            Some(&GrokWorkPlan::DuplicateStableOf(pwid)) => pwid,
                            _ => wid,
                        };
                        if matches!(
                            work_plans_ref.get(&canonical_wid),
                            Some(GrokWorkPlan::Ambiguous | GrokWorkPlan::SuppressedPlaceholderSkip)
                        ) {
                            continue;
                        }
                        if seen_primaries.insert(canonical_wid) {
                            let pit = &self.work_items[canonical_wid];
                            sum_in = sum_in.saturating_add(u64::from(pit.cin));
                            sum_out = sum_out.saturating_add(u64::from(pit.cout));
                            sum_cr = sum_cr.saturating_add(u64::from(pit.ccr));
                        }
                    }
                }
                lt.aggregate = (clamp(sum_in), clamp(sum_out), clamp(sum_cr));
            }
        }
        turns
    }
    pub(super) fn compute_fresh_pair(
        &self,
        wid: usize,
        unbound_fresh_ids: &HashMap<usize, String>,
    ) -> (String, String) {
        let item = &self.work_items[wid];
        match &item.stable_req_id {
            Some(stable_id) => (stable_id.clone(), item.pos_semantic_id.clone()),
            None => {
                let fresh = unbound_fresh_ids
                    .get(&wid)
                    .cloned()
                    .unwrap_or_else(|| item.pos_fallback_id.clone());
                let sem = grok_semantic_id_from_fallback_req_id(
                    &fresh,
                    self.session_id,
                    &item.base_fp,
                    &item.model,
                );
                (fresh, sem)
            }
        }
    }
    pub(super) fn turn_unplanned_real_wids(
        &self,
        lt: &GrokLogicalTurn,
        work_plans: &HashMap<usize, GrokWorkPlan>,
    ) -> Vec<usize> {
        let mut out = Vec::new();
        for &pev in &lt.member_evs {
            if let Some(wids) = self.work_ids_by_event.get(&pev) {
                for &wid in wids {
                    if self.work_items[wid].model != "unknown" && !work_plans.contains_key(&wid) {
                        out.push(wid);
                    }
                }
            }
        }
        out
    }
}

impl Resolution {
    pub(super) fn fold_observations(&mut self, scan: &mut Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        let events = scan.events;
        // Pass-28 P1 #1/#2 & Pass-29 P1 #1：在进入 Phase 1/2 槽位匹配前先行完成同稳定主键重复观测的最终计数与证据折叠，
        // 同步提取相对于终端计数元组 `T` 的折返游程摘要序列，并把主条目的 `(cin, cout, ccr, alias_base)` 立即更新为折叠后的最终值！
        let mut fold_pricing_cache: HashMap<
            String,
            Option<crate::proxy::usage::calculator::ModelPricing>,
        > = HashMap::new();
        let mut obs_tuples_by_primary_wid: HashMap<usize, Vec<(u32, u32, u32)>> = HashMap::new();
        for (wid, it) in scan.work_items.iter().enumerate() {
            if matches!(
                self.work_plans.get(&wid),
                Some(GrokWorkPlan::Ambiguous | GrokWorkPlan::SuppressedPlaceholderSkip)
            ) {
                continue;
            }
            if let Some(&GrokWorkPlan::DuplicateStableOf(primary_wid)) = self.work_plans.get(&wid) {
                if matches!(
                    self.work_plans.get(&primary_wid),
                    Some(GrokWorkPlan::Ambiguous | GrokWorkPlan::SuppressedPlaceholderSkip)
                ) {
                    continue;
                }
                let p_it = &scan.work_items[primary_wid];
                let p_ev = &events[p_it.ev_idx];
                let p_turn = p_ev.per_model[p_it.model_idx].1;
                let seq = obs_tuples_by_primary_wid
                    .entry(primary_wid)
                    .or_insert_with(|| vec![(p_it.cin, p_it.cout, p_it.ccr)]);
                seq.push((it.cin, it.cout, it.ccr));
                let current_acc = self
                    .final_measurement_by_primary_wid
                    .get(&primary_wid)
                    .copied()
                    .unwrap_or((p_turn, p_ev.cost_is_partial || p_turn.cost_partial, false));
                let dup_ev = &events[it.ev_idx];
                let dup_turn = dup_ev.per_model[it.model_idx].1;
                let next_obs = (dup_turn, dup_ev.cost_is_partial || dup_turn.cost_partial);
                let pricing_opt = fold_pricing_cache
                    .entry(it.model.clone())
                    .or_insert_with(|| find_model_pricing(tx, &it.model));
                let folded = fold_grok_repeated_measurement(
                    &it.model,
                    pricing_opt.as_ref(),
                    current_acc,
                    next_obs,
                );
                self.final_measurement_by_primary_wid
                    .insert(primary_wid, folded);
            }
        }
        for (&primary_wid, &(folded_turn, _, _)) in &self.final_measurement_by_primary_wid {
            let f_in = clamp(folded_turn.input);
            let f_out = clamp(folded_turn.output);
            let f_cr = clamp(folded_turn.cached);
            let created_at = events[scan.work_items[primary_wid].ev_idx].created_at;
            let it = &mut scan.work_items[primary_wid];
            it.cin = f_in;
            it.cout = f_out;
            it.ccr = f_cr;
            it.alias_base = format!(
                "grok_session_legacy:{session_id}:{created_at}:{}:{f_in}:{f_out}:{f_cr}",
                it.model
            );
        }
        for (primary_wid, seq) in obs_tuples_by_primary_wid {
            let (_, total_exc, tail_exc) = compute_grok_obs_excursions(&seq);
            self.obs_excursions_by_primary_wid
                .insert(primary_wid, (total_exc, tail_exc));
        }

        // Pass-31 P1 #6/#7/#8/#9 & P2 #16：在 Phase 1B 前仅预标记已拥有覆盖起源的 `(encoded_prompt, base_fp)` 事件，
        // 将剩余预算分配统一延后至 Phase 1C + Phase 2A-2C + Phase 2G 之后跨同一权威起源原子对账！
        for (encoded_prompt, peer_evs) in &scan.events_by_encoded_prompt {
            let mut seen_fps: HashSet<&str> = HashSet::new();
            for &pev in peer_evs {
                let fp = scan.event_base_fps[pev].as_str();
                if seen_fps.insert(fp)
                    && lookup_grok_stable_archived_unk_covered_on_conn(
                        tx,
                        session_id,
                        encoded_prompt,
                        fp,
                    )?
                    .is_some()
                {
                    self.covered_arch_fps_by_prompt
                        .entry(encoded_prompt.clone())
                        .or_default()
                        .insert(fp.to_string());
                }
            }
            if let Some(cfps) = self.covered_arch_fps_by_prompt.get(encoded_prompt) {
                for &pev in peer_evs {
                    if cfps.contains(scan.event_base_fps[pev].as_str()) {
                        self.event_has_existing_real_model.insert(pev);
                    }
                }
            }
        }
        for (encoded_prompt, peer_evs) in &scan.events_by_encoded_prompt {
            let mut existing_fps: HashSet<String> = HashSet::new();
            for &pev in peer_evs {
                if self.event_has_existing_real_model.contains(&pev) {
                    existing_fps.insert(scan.event_base_fps[pev].clone());
                }
            }
            if !existing_fps.is_empty() {
                let cov_fps = self.covered_arch_fps_by_prompt.get(encoded_prompt);
                for &pev in peer_evs {
                    let pfp = scan.event_base_fps[pev].as_str();
                    if existing_fps.contains(pfp) && !cov_fps.is_some_and(|s| s.contains(pfp)) {
                        self.event_has_existing_real_model.insert(pev);
                    }
                }
            }
        }

        for (base_fp, ev_indices) in &scan.events_by_fp {
            let lts = scan.build_logical_turns_for_fp(ev_indices, &self.work_plans);
            self.logical_fp_counts
                .insert(base_fp.clone(), lts.len().min(u32::MAX as usize) as u32);
        }
        Ok(())
    }
}
