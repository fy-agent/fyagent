use super::*;

impl Resolution {
    pub(super) fn remaining_unknown(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        let events = scan.events;
        // Phase 2F（Pass-17 P1 #4）：在全部跨模型精确真实轮次回滚（Phase 2E）完成后，
        // 才对仍未分配的 `model == "unknown"` 工作项执行非精确存活 `unknown`（含 `idx<N>:unknown`）与非精确已归档 `unknown` 单例/组级消解。
        for ((base_fp, model), wids) in &scan.groups_by_fp_model {
            if model != "unknown" {
                continue;
            }
            let rem_items: Vec<FallbackGroupItem> = wids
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
            if rem_items.is_empty() {
                continue;
            }
            let rank0_fb = format!("grok_session:{session_id}:fallback:{base_fp}:unknown");
            let all_live_unk: Vec<(String, u32, u32, u32)> = get_grok_live_fallback_group_cached(
                tx,
                &mut self.live_fb_cache_by_fp,
                session_id,
                base_fp,
                "unknown",
            )?
            .into_iter()
            .filter(|(id, ..)| {
                !self.reserved_unknown_ids.contains(id)
                    && !self.claimed_unknown_for_upgrade.contains(id)
                    && !self.claimed_live_fallback_ids.contains(id)
                    && !self.claimed_dedup_ids.contains(id)
            })
            .collect();
            let linked_owners = get_unclaimed_grok_linked_live_owners_cached(
                tx,
                &mut self.linked_live_cache_by_fp,
                &mut self.retired_occupied_ids,
                session_id,
                base_fp,
                "unknown",
                &self.claimed_dedup_ids,
            )?;
            let unmatched_linked: Vec<(String, u32, u32, u32)> = linked_owners
                .into_iter()
                .filter(|(oid, ..)| {
                    !self.reserved_unknown_ids.contains(oid)
                        && !self.claimed_unknown_for_upgrade.contains(oid)
                })
                .collect();

            let bound_prefix = format!("grok_session_prune_bound:{base_fp}:unknown:");
            let unclaimed_bounds = list_unclaimed_prune_bound_dedup_on_conn(
                tx,
                GROK_DATA_SOURCE,
                &bound_prefix,
                &self.claimed_dedup_ids,
            )?;
            let archived_linked_owners = get_unclaimed_grok_archived_linked_owners_cached(
                tx,
                &mut self.archived_linked_cache_by_fp,
                &mut self.retired_occupied_ids,
                session_id,
                base_fp,
                "unknown",
                &self.claimed_dedup_ids,
            )?;
            let archived_fb_probe = get_unclaimed_grok_archived_fallback_cached(
                tx,
                &mut self.archived_fb_cache_by_fp,
                session_id,
                base_fp,
                "unknown",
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

            let items_for_unk_pool: Vec<FallbackGroupItem> =
                if !unmatched_linked.is_empty() && rem_items.iter().any(|it| !it.has_entry_id) {
                    let (rem_stable, rem_idless): (Vec<_>, Vec<_>) =
                        rem_items.into_iter().partition(|it| it.has_entry_id);
                    if rem_idless.len() == 1
                        && unmatched_linked.len() == 1
                        && all_live_unk.is_empty()
                        && !has_unclaimed_archived
                    {
                        let owner_id = unmatched_linked[0].0.clone();
                        self.reserved_unknown_ids.insert(owner_id.clone());
                        self.claimed_dedup_ids.insert(owner_id.clone());
                        for linked_old in
                            list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, &owner_id)?
                        {
                            self.claimed_dedup_ids.insert(linked_old.clone());
                            self.retired_occupied_ids.insert(linked_old);
                        }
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

            let empty_used: HashSet<String> = HashSet::new();
            let mut arch_unk_occupied: HashSet<String> = archived_fb_probe
                .iter()
                .map(|(id, ..)| id.clone())
                .collect();
            for (id, _) in &unclaimed_bounds {
                arch_unk_occupied.insert(id.clone());
            }
            let group_assigned = finish_joint_fallback_group(
                &items_for_unk_pool,
                &all_live_unk,
                &empty_used,
                &[
                    &self.retired_occupied_ids,
                    &self.claimed_dedup_ids,
                    &arch_unk_occupied,
                    &self.reserved_pending_ids,
                ],
                has_unclaimed_archived,
                |r| format!("grok_session:{session_id}:fallback:{base_fp}#{r}:unknown"),
            );
            for (wid, outcome) in group_assigned {
                match outcome {
                    JointFallbackOutcome::BindLive(live_id) => {
                        self.reserved_unknown_ids.insert(live_id.clone());
                        self.claimed_live_fallback_ids.insert(live_id.clone());
                        for linked_old in
                            list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, &live_id)?
                        {
                            self.claimed_dedup_ids.insert(linked_old.clone());
                            self.retired_occupied_ids.insert(linked_old);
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

            // 2F-legacy：非精确存活 `idx<N>:unknown` 单例对账
            let rem_for_leg_idx: Vec<usize> = wids
                .iter()
                .copied()
                .filter(|wid| !self.work_plans.contains_key(wid))
                .collect();
            if !rem_for_leg_idx.is_empty() && !has_unclaimed_archived {
                let created_at = events[scan.work_items[rem_for_leg_idx[0]].ev_idx].created_at;
                let legacy_idx_prefix = format!("grok_session:{session_id}:idx");
                let legacy_idx_upper = binary_prefix_upper_bound(&legacy_idx_prefix);
                let rem_leg_unk: Vec<String> = {
                    let mut stmt = tx.prepare_cached(
                        "SELECT l.request_id FROM proxy_request_logs l
                     WHERE l.data_source = 'grok_session'
                       AND +l.model = 'unknown'
                       AND l.created_at = ?1
                       AND l.request_id >= ?2
                       AND l.request_id < ?3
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
                            rusqlite::params![created_at, &legacy_idx_prefix, &legacy_idx_upper],
                            |r| r.get::<_, String>(0),
                        )?
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| {
                            AppError::Database(format!(
                                "查询 Grok 非精确 idx unknown 存活行失败: {e}"
                            ))
                        })?;
                    mapped
                        .into_iter()
                        .filter(|id| {
                            is_genuine_grok_legacy_idx_key(id, session_id, "unknown")
                                && !self.reserved_unknown_ids.contains(id)
                                && !self.claimed_unknown_for_upgrade.contains(id)
                                && !self.claimed_live_fallback_ids.contains(id)
                                && !self.claimed_dedup_ids.contains(id)
                        })
                        .collect()
                };
                if !rem_leg_unk.is_empty() {
                    if rem_for_leg_idx.len() == 1 && rem_leg_unk.len() == 1 {
                        let wid = rem_for_leg_idx[0];
                        let lid = rem_leg_unk[0].clone();
                        self.reserved_unknown_ids.insert(lid.clone());
                        self.claimed_live_fallback_ids.insert(lid.clone());
                        self.work_plans
                            .insert(wid, GrokWorkPlan::BindLiveLegacyIdx(lid));
                    } else {
                        for wid in rem_for_leg_idx {
                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                        }
                    }
                }
            }

            // 2F-arch：非精确已归档 `unknown`（`prune_bound`、关联归档所有者、普通 `archived_fb`）消解
            let unclaimed_bounds = list_unclaimed_prune_bound_dedup_on_conn(
                tx,
                GROK_DATA_SOURCE,
                &bound_prefix,
                &self.claimed_dedup_ids,
            )?;
            if !unclaimed_bounds.is_empty() {
                let rem_u: Vec<usize> = wids
                    .iter()
                    .copied()
                    .filter(|wid| !self.work_plans.contains_key(wid))
                    .collect();
                if !rem_u.is_empty() {
                    if rem_u.len() == 1 && unclaimed_bounds.len() == 1 {
                        let wid = rem_u[0];
                        let it = &scan.work_items[wid];
                        let (leg_req_id, old_sem) = &unclaimed_bounds[0];
                        if let Some(ref stable_id) = it.stable_req_id {
                            let ranked_fb_prefix =
                                format!("grok_session:{session_id}:fallback:{base_fp}#");
                            let rev_fb_alias = if leg_req_id == &rank0_fb
                                || matches_ranked_dedup_key(
                                    leg_req_id,
                                    &ranked_fb_prefix,
                                    &[":unknown"],
                                ) {
                                leg_req_id.clone()
                            } else {
                                allocate_free_fallback_alias_on_conn(
                                    tx,
                                    GROK_DATA_SOURCE,
                                    &rank0_fb,
                                    |r| {
                                        format!(
                                        "grok_session:{session_id}:fallback:{base_fp}#{r}:unknown"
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
                                "grok_session_prune_bound:{base_fp}:unknown:{}:{}:{}",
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
                        }
                        self.work_plans.insert(
                            wid,
                            GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                        );
                    } else {
                        for wid in rem_u {
                            self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                        }
                    }
                }
            }

            let rem_idless: Vec<usize> = wids
                .iter()
                .copied()
                .filter(|wid| {
                    !self.work_plans.contains_key(wid) && !scan.work_items[*wid].has_entry_id
                })
                .collect();
            if !rem_idless.is_empty() {
                let rem_arch_linked_unk = get_unclaimed_grok_archived_linked_owners_cached(
                    tx,
                    &mut self.archived_linked_cache_by_fp,
                    &mut self.retired_occupied_ids,
                    session_id,
                    base_fp,
                    "unknown",
                    &self.claimed_dedup_ids,
                )?;
                if !rem_arch_linked_unk.is_empty() {
                    let pre_fb = get_unclaimed_grok_archived_fallback_cached(
                        tx,
                        &mut self.archived_fb_cache_by_fp,
                        session_id,
                        base_fp,
                        "unknown",
                        &self.claimed_dedup_ids,
                    )?;
                    let all_counterless = rem_arch_linked_unk.iter().all(|o| o.counters.is_none());
                    if pre_fb.is_empty()
                        && ((rem_idless.len() == 1 && rem_arch_linked_unk.len() == 1)
                            || (all_counterless && rem_idless.len() == rem_arch_linked_unk.len()))
                    {
                        for (&wid, owner) in rem_idless.iter().zip(rem_arch_linked_unk.iter()) {
                            claim_archived_linked_owner_on_conn(
                                tx,
                                GROK_DATA_SOURCE,
                                owner,
                                &mut self.claimed_dedup_ids,
                                &mut self.retired_occupied_ids,
                            )?;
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

            let still_unbound_unk: Vec<usize> = wids
                .iter()
                .copied()
                .filter(|wid| !self.work_plans.contains_key(wid))
                .collect();
            if still_unbound_unk.is_empty() {
                continue;
            }
            let archived_fb_unk = get_unclaimed_grok_archived_fallback_cached(
                tx,
                &mut self.archived_fb_cache_by_fp,
                session_id,
                base_fp,
                "unknown",
                &self.claimed_dedup_ids,
            )?;
            if archived_fb_unk.is_empty() {
                if still_unbound_unk.len() == 1
                    && !scan.work_items[still_unbound_unk[0]].has_entry_id
                {
                    let wid = still_unbound_unk[0];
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
                        self.work_plans.insert(
                            wid,
                            GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                        );
                    }
                }
            } else if still_unbound_unk.len() == 1 && archived_fb_unk.len() == 1 {
                let wid = still_unbound_unk[0];
                let old_dedup_id = archived_fb_unk[0].0.clone();
                self.claimed_dedup_ids.insert(old_dedup_id.clone());
                self.work_plans.insert(
                    wid,
                    GrokWorkPlan::ArchivedFallbackSkip {
                        promote_from: scan.work_items[wid].has_entry_id.then_some(old_dedup_id),
                    },
                );
            } else if still_unbound_unk
                .iter()
                .all(|&wid| !scan.work_items[wid].has_entry_id)
                && still_unbound_unk.len() <= archived_fb_unk.len()
            {
                for (&wid, (old_dedup_id, ..)) in
                    still_unbound_unk.iter().zip(archived_fb_unk.iter())
                {
                    self.claimed_dedup_ids.insert(old_dedup_id.clone());
                    self.work_plans.insert(
                        wid,
                        GrokWorkPlan::ArchivedFallbackSkip { promote_from: None },
                    );
                }
            } else {
                for wid in still_unbound_unk {
                    self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                }
            }
        }
        Ok(())
    }
}
