use super::*;

impl Resolution {
    pub(super) fn reconcile(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        let file_path_str = scan.file_path_str;
        let events = scan.events;
        // Pass-29 P1 #5：事务内全部迁移与退役均完成后，对所有已接受的稳定真实模型主条目再做一次反向回退别名终态对齐，
        // 确保即便某兄弟模型因旧版 `idx` 延迟桥接才确立血统，字典序在前的同轮新兄弟也在首次扫描内 100% 补齐反向回退别名！
        for (wid, it) in scan.work_items.iter().enumerate() {
            if !it.has_entry_id || it.model == "unknown" {
                continue;
            }
            if matches!(
                self.work_plans.get(&wid),
                Some(
                    GrokWorkPlan::DuplicateStableOf(_)
                        | GrokWorkPlan::SuppressedPlaceholderSkip
                        | GrokWorkPlan::Ambiguous
                )
            ) {
                continue;
            }
            if !matches!(
                self.primary_dispositions.get(&wid),
                Some(PrimaryStableDisposition::LiveReady | PrimaryStableDisposition::Skipped)
            ) {
                continue;
            }
            let Some(ref stable_id) = it.stable_req_id else {
                continue;
            };
            let Some(ref enc_p) = scan.encoded_prompt_by_event[it.ev_idx] else {
                continue;
            };
            let enriched_sem = format!(
                "{}\x1f{}:{}:{}",
                strip_dedup_counter_suffix(&it.pos_semantic_id),
                it.cin,
                it.cout,
                it.ccr
            );
            let eff_alias_fp = match self.work_plans.get(&wid) {
                Some(GrokWorkPlan::ArchivedUnderUnknownSkip {
                    source_fp: Some(ref sfp),
                    ..
                }) => sfp.as_str(),
                _ => it.base_fp.as_str(),
            };
            ensure_grok_reverse_fallback_alias_on_conn(
                tx,
                session_id,
                eff_alias_fp,
                enc_p,
                &it.model,
                stable_id,
                &enriched_sem,
                false,
                &mut self.retired_occupied_ids,
                &mut self.claimed_dedup_ids,
                &self.claimed_live_fallback_ids,
                &self.reserved_pending_ids,
            )?;
        }

        // Pass-10 P2 #8/#9, Pass-11 P2 #6, Pass-12 P2 #4 & Pass-13 P2 #7：
        // 按碰撞组 `base_fp` 与具体计费工作项 `grok_session:{sid}:{prompt_id}:{model}` 独立追踪与正面核销争议：
        // 不同的计费模型 `A:N` 不得冒名核销争议 `A:M`；仅当 `A:M` 本身完成无歧义对账（或原争议为 `A:unknown` 占位且 `A:<真实模型>` 完成升级对账）时才核销。
        let ambiguity_meta = format!("{session_id}\n{file_path_str}");
        if !scan.deferred {
            let mut reconciled_work_identities: HashSet<String> = HashSet::new();
            let mut prompts_with_bad_real: HashSet<String> = HashSet::new();
            let mut prompts_with_good_real: HashSet<String> = HashSet::new();
            for (wid, it) in scan.work_items.iter().enumerate() {
                if matches!(
                    self.work_plans.get(&wid),
                    Some(
                        GrokWorkPlan::DuplicateStableOf(_)
                            | GrokWorkPlan::SuppressedPlaceholderSkip
                    )
                ) {
                    continue;
                }
                let Some(ref stable_id) = it.stable_req_id else {
                    continue;
                };
                let disp = self
                    .primary_dispositions
                    .get(&wid)
                    .copied()
                    .unwrap_or(PrimaryStableDisposition::Skipped);
                let is_bad =
                    matches!(
                        disp,
                        PrimaryStableDisposition::Ambiguous
                            | PrimaryStableDisposition::UnverifiedLegacy
                            | PrimaryStableDisposition::UnmatchedPartial
                    ) || matches!(self.work_plans.get(&wid), Some(GrokWorkPlan::Ambiguous));
                let prompt_id = events[it.ev_idx].prompt_id.as_str();
                if is_bad {
                    if it.model != "unknown" && !prompt_id.is_empty() {
                        prompts_with_bad_real.insert(prompt_id.to_string());
                    }
                } else {
                    reconciled_work_identities.insert(stable_id.clone());
                    if it.model != "unknown" && !prompt_id.is_empty() {
                        prompts_with_good_real.insert(prompt_id.to_string());
                    }
                }
            }
            for pid in prompts_with_good_real.difference(&prompts_with_bad_real) {
                let enc_pid = encode_grok_stable_prompt_segment(pid);
                reconciled_work_identities
                    .insert(format!("grok_session:{session_id}:{enc_pid}:unknown"));
            }
            clear_reconciled_disputed_stable_ids_on_conn(
                tx,
                GROK_AMBIGUITY_SOURCE,
                &reconciled_work_identities,
            )?;
        }
        for (base_fp, ev_indices) in &scan.events_by_fp {
            let mut reconciled_non_ambig = 0usize;
            let mut ambig_events = 0usize;
            let mut primary_real_events = 0usize;
            let mut primary_stable_events = 0usize;
            let mut disputed_work_ids_in_fp: Vec<String> = Vec::new();
            for lt in scan.build_logical_turns_for_fp(ev_indices, &self.work_plans) {
                let mut non_dup_wids: Vec<usize> = Vec::new();
                for &ev_idx in &lt.member_evs {
                    if let Some(wids) = scan.work_ids_by_event.get(&ev_idx) {
                        for &wid in wids {
                            if !matches!(
                                self.work_plans.get(&wid),
                                Some(
                                    GrokWorkPlan::DuplicateStableOf(_)
                                        | GrokWorkPlan::SuppressedPlaceholderSkip
                                )
                            ) {
                                non_dup_wids.push(wid);
                            }
                        }
                    }
                }
                if non_dup_wids.is_empty() {
                    continue;
                }
                if non_dup_wids
                    .iter()
                    .any(|wid| scan.work_items[*wid].model != "unknown")
                {
                    primary_real_events += 1;
                }
                if lt.encoded_prompt.is_some() {
                    primary_stable_events += 1;
                }
                let mut lt_is_ambig = false;
                for &wid in &non_dup_wids {
                    if matches!(self.work_plans.get(&wid), Some(GrokWorkPlan::Ambiguous)) {
                        lt_is_ambig = true;
                        if let Some(ref stable_id) = scan.work_items[wid].stable_req_id {
                            disputed_work_ids_in_fp.push(stable_id.clone());
                        }
                    }
                }
                if lt_is_ambig {
                    ambig_events += 1;
                } else {
                    reconciled_non_ambig += 1;
                }
            }
            let unclaimed_slots = self
                .unclaimed_slots_by_fp
                .get(base_fp)
                .copied()
                .unwrap_or(0);
            if ambig_events > 0 {
                let spec = GroupAmbiguitySpec {
                    required_total: (reconciled_non_ambig + ambig_events.max(unclaimed_slots))
                        .min(u16::MAX as usize) as u16,
                    required_real: primary_real_events.min(u16::MAX as usize) as u16,
                    required_stable: primary_stable_events.min(u16::MAX as usize) as u16,
                };
                record_group_ambiguity_on_conn(
                    tx,
                    GROK_AMBIGUITY_SOURCE,
                    base_fp,
                    &ambiguity_meta,
                    spec,
                )?;
                record_disputed_stable_ids_on_conn(
                    tx,
                    GROK_AMBIGUITY_SOURCE,
                    base_fp,
                    &ambiguity_meta,
                    &disputed_work_ids_in_fp,
                )?;
            } else if !scan.deferred {
                let observed = GroupAmbiguitySpec {
                    required_total: reconciled_non_ambig.min(u16::MAX as usize) as u16,
                    required_real: primary_real_events.min(u16::MAX as usize) as u16,
                    required_stable: primary_stable_events.min(u16::MAX as usize) as u16,
                };
                try_clear_group_ambiguity_on_conn(
                    tx,
                    GROK_AMBIGUITY_SOURCE,
                    base_fp,
                    observed,
                    unclaimed_slots > 0,
                )?;
            }
        }
        Ok(())
    }
}
