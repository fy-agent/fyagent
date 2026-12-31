use super::*;

impl Resolution {
    pub(super) fn apply_entries(
        &mut self,
        scan: &Scan<'_>,
        legacy_boundary: Option<LegacyPreUpgradeBoundary>,
    ) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        let file_path_str = scan.file_path_str;
        let events = scan.events;
        // Phase 3：按已确定的无冲突计划逐事件执行写库与延后 unknown 占位清理（重复观测折叠已于 Phase 0 之后统一完成）
        for (idx, event) in events.iter().take(scan.settled_count).enumerate() {
            let takeover_active = scan.event_takeover[idx];
            let has_entry_id = !event.prompt_id.is_empty();
            let base_fp = &scan.event_base_fps[idx];
            let event_hash = &scan.event_hashes[idx];
            let fp_group_unique = self.logical_fp_counts.get(base_fp).copied().unwrap_or(0) <= 1;
            let fallback_turn_key = format!("fallback:{event_hash}");
            let turn_key = if has_entry_id {
                scan.encoded_prompt_by_event[idx]
                    .clone()
                    .unwrap_or_else(|| encode_grok_stable_prompt_segment(&event.prompt_id))
            } else {
                fallback_turn_key.clone()
            };

            if takeover_active {
                // Pass-27 P1 #7：按纯时间戳指纹 `(session_id, base_fp)` 记录持久代理接管覆盖，
                // 独立于可变 `prompt_id` 有无与分阶序号，且绝不向 `grok_session` 写入伪所有权/回退占位行！
                let durable_tk_fp_key = format!("{session_id}\n{base_fp}");
                tx.execute(
                    "INSERT OR IGNORE INTO session_usage_dedup
                     (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, ?3, 1)",
                    rusqlite::params![GROK_TAKEOVER_SKIP_SOURCE, &durable_tk_fp_key, file_path_str],
                )
                .map_err(|e| AppError::Database(format!("记录 Grok 持久接管跳过证据失败: {e}")))?;
            }

            for (model_idx, (model, turn)) in event.per_model.iter().enumerate() {
                if turn.is_zero() && !(turn.input_reported && turn.output_reported && has_entry_id)
                {
                    continue;
                }

                if takeover_active {
                    self.result.skipped += 1;
                    continue;
                }

                let Some(&wid) = scan.work_id_by_pos.get(&(idx, model_idx)) else {
                    continue;
                };
                let Some(plan) = self.work_plans.get(&wid) else {
                    continue;
                };
                if matches!(plan, GrokWorkPlan::SuppressedPlaceholderSkip) {
                    self.primary_dispositions
                        .insert(wid, PrimaryStableDisposition::Skipped);
                    self.result.skipped += 1;
                    continue;
                }
                let (effective_turn, effective_cost_partial, _) = self
                    .final_measurement_by_primary_wid
                    .get(&wid)
                    .copied()
                    .unwrap_or((*turn, event.cost_is_partial || turn.cost_partial, false));
                let (eff_cin, eff_cout, eff_ccr) = (
                    clamp(effective_turn.input),
                    clamp(effective_turn.output),
                    clamp(effective_turn.cached),
                );
                let obs_excursions_opt = self
                    .obs_excursions_by_primary_wid
                    .get(&wid)
                    .map(|(cnt, vec)| (*cnt, vec.as_slice()));

                let (request_id, semantic_id, pre_bound_migrate_from) = match plan {
                    GrokWorkPlan::SuppressedPlaceholderSkip => unreachable!(),
                    GrokWorkPlan::AlreadyArchivedExact => {
                        if has_entry_id && model != "unknown" {
                            // Pass-30 P1 #3 & P1 #6：仅当该模型具有正面已分配覆盖成员身份（`has_grok_archived_unk_child_on_conn`）
                            // 或属于无有界预算无子行的历史遗留标记时，才刷新其归档覆盖子模型份额；
                            // 绝不将已独立计费并归档的兄弟明细（如超预算的 `X`）在重放时篡改为占用覆盖预算的子模型！
                            let cov_entry = lookup_grok_stable_archived_unk_covered_on_conn(
                                tx, session_id, &turn_key, base_fp,
                            )?;
                            if let Some(ref stable_id) = scan.work_items[wid].stable_req_id {
                                let updated_sem = format!(
                                    "{}\x1f{}:{}:{}",
                                    strip_dedup_counter_suffix(
                                        &scan.work_items[wid].pos_semantic_id
                                    ),
                                    eff_cin,
                                    eff_cout,
                                    eff_ccr
                                );
                                if let Some((ref cov_origin_key, cov_budget)) = cov_entry {
                                    let fp_key =
                                        grok_stable_covered_fp_key(session_id, &turn_key, base_fp);
                                    let prompt_key =
                                        format!("grok_session:{session_id}:{turn_key}");
                                    let lineage_slot =
                                        lookup_grok_turn_fallback_lineage_slot_on_conn(
                                            tx, session_id, base_fp, &turn_key, model,
                                        )?;
                                    let positive_member =
                                        if has_grok_archived_unk_child_on_conn(
                                            tx,
                                            cov_origin_key,
                                            stable_id,
                                        )? || has_grok_archived_unk_child_on_conn(
                                            tx, &fp_key, stable_id,
                                        )? || (lookup_grok_archived_unk_covered_raw_on_conn(
                                            tx,
                                            &prompt_key,
                                        )?
                                        .is_some_and(|r| {
                                            decode_grok_archived_unk_covered_value(&r).0
                                                == base_fp.as_str()
                                        }) && has_grok_archived_unk_child_on_conn(
                                            tx,
                                            &prompt_key,
                                            stable_id,
                                        )?) || lineage_slot.as_deref().is_some_and(|s| {
                                            has_grok_archived_unk_child_on_conn(
                                                tx,
                                                s,
                                                &format!("{s}:{model}"),
                                            )
                                            .unwrap_or(false)
                                        }) {
                                            true
                                        } else if cov_budget.is_none() {
                                            list_grok_archived_unk_children_on_conn(
                                                tx,
                                                cov_origin_key,
                                            )?
                                            .is_empty()
                                        } else {
                                            false
                                        };
                                    if positive_member {
                                        record_session_usage_dedup_on_conn(
                                            tx,
                                            GROK_DATA_SOURCE,
                                            stable_id,
                                            &updated_sem,
                                            true,
                                        )?;
                                        record_grok_archived_unk_child_on_conn(
                                            tx,
                                            cov_origin_key,
                                            stable_id,
                                            (eff_cin, eff_cout, eff_ccr),
                                            true,
                                        )?;
                                        for okey in [&fp_key, &prompt_key] {
                                            if has_grok_archived_unk_child_on_conn(
                                                tx, okey, stable_id,
                                            )? {
                                                record_grok_archived_unk_child_on_conn(
                                                    tx,
                                                    okey,
                                                    stable_id,
                                                    (eff_cin, eff_cout, eff_ccr),
                                                    true,
                                                )?;
                                            }
                                        }
                                        if let Some(ref slot) = lineage_slot {
                                            // Pass-31 P1 #9：将稳定已归档模型的正面份额修正同步传播至共享 `slot` 及所有共享同一槽位的其它稳定 prompt（如 `q`）！
                                            sync_grok_slot_child_and_linked_prompts_on_conn(
                                                tx,
                                                session_id,
                                                slot,
                                                base_fp,
                                                model,
                                                (eff_cin, eff_cout, eff_ccr),
                                                true,
                                            )?;
                                        }
                                    }
                                }
                                ensure_grok_reverse_fallback_alias_on_conn(
                                    tx,
                                    session_id,
                                    base_fp,
                                    &turn_key,
                                    model,
                                    stable_id,
                                    &updated_sem,
                                    false,
                                    &mut self.retired_occupied_ids,
                                    &mut self.claimed_dedup_ids,
                                    &self.claimed_live_fallback_ids,
                                    &self.reserved_pending_ids,
                                )?;
                            }
                        }
                        self.primary_dispositions
                            .insert(wid, PrimaryStableDisposition::Skipped);
                        self.result.skipped += 1;
                        continue;
                    }
                    GrokWorkPlan::ArchivedFallbackSkip { promote_from } => {
                        if let (Some(old_id), Some(stable_id)) =
                            (promote_from, &scan.work_items[wid].stable_req_id)
                        {
                            promote_fallback_dedup_to_stable_on_conn(
                                tx,
                                GROK_DATA_SOURCE,
                                old_id,
                                stable_id,
                                &scan.work_items[wid].pos_semantic_id,
                                (eff_cin, eff_cout, eff_ccr),
                            )?;
                            transfer_grok_turn_provenance_on_promotion_on_conn(
                                tx,
                                session_id,
                                base_fp,
                                old_id,
                                None,
                                stable_id,
                                model,
                                (eff_cin, eff_cout, eff_ccr),
                                &mut self.transferred_slot_to_stable_pairs,
                            )?;
                        }
                        self.primary_dispositions
                            .insert(wid, PrimaryStableDisposition::Skipped);
                        self.result.skipped += 1;
                        continue;
                    }
                    GrokWorkPlan::ArchivedUnderUnknownSkip {
                        retire_unk_id,
                        origin_budget,
                        source_fp,
                        request_id,
                        semantic_id,
                    } => {
                        // Pass-28 P1 #4/#5, Pass-29 P1 #4/#6/#9/#10, Pass-30 P1 #3/#4 & Pass-31 P1 #4 / P2 #16：
                        // - 区分归档源指纹 `eff_source_fp` 与当前观测指纹 `base_fp`，在跨时刻唯一升级（`T0 -> T1`）中完整携带 `T0` 原始回退槽位、
                        //   在 `T0` 槽位上持久化预算与全部子模型份额并为全部子模型建立 `T0` 反向回退别名；
                        // - 安装新指纹标记 `fp_key` 时一次性迁移同指纹旧单 prompt 兼容命名空间下的既有保留子模型（Pass-31 P2 #16）！
                        let eff_source_fp = source_fp.as_deref().unwrap_or(base_fp.as_str());
                        let effective_budget = match origin_budget {
                            Some(b) => Some(*b),
                            None => match retire_unk_id {
                                Some(ref old_unk_id) => {
                                    extract_archived_unknown_budget_on_conn(tx, old_unk_id)?
                                }
                                None => None,
                            },
                        };
                        let retired_lineage_slot = match retire_unk_id {
                            Some(ref old_unk_id) => extract_grok_lineage_slot_for_id_on_conn(
                                tx,
                                session_id,
                                eff_source_fp,
                                old_unk_id,
                            )?,
                            None => None,
                        };
                        if has_entry_id {
                            if let Some(ref old_unk_id) = retire_unk_id {
                                let _ = record_grok_turn_fallback_lineage_on_conn(
                                    tx,
                                    session_id,
                                    eff_source_fp,
                                    &turn_key,
                                    old_unk_id,
                                )?;
                            }
                        }
                        if model != "unknown" {
                            let overwrite_cov = retire_unk_id.is_some();
                            if has_entry_id {
                                let legacy_prompt_key =
                                    format!("grok_session:{session_id}:{turn_key}");
                                let legacy_children_to_migrate =
                                    if lookup_grok_archived_unk_covered_raw_on_conn(
                                        tx,
                                        &legacy_prompt_key,
                                    )?
                                    .is_some_and(|raw| {
                                        decode_grok_archived_unk_covered_value(&raw).0
                                            == base_fp.as_str()
                                    }) {
                                        list_grok_archived_unk_children_on_conn(
                                            tx,
                                            &legacy_prompt_key,
                                        )?
                                    } else {
                                        HashMap::new()
                                    };
                                let stable_cov_key =
                                    record_grok_stable_archived_unk_covered_on_conn(
                                        tx,
                                        session_id,
                                        &turn_key,
                                        base_fp,
                                        effective_budget,
                                        overwrite_cov,
                                    )?;
                                for (old_cid, old_cc) in legacy_children_to_migrate {
                                    record_grok_archived_unk_child_on_conn(
                                        tx,
                                        &stable_cov_key,
                                        &old_cid,
                                        old_cc,
                                        false,
                                    )?;
                                }
                                record_grok_archived_unk_child_on_conn(
                                    tx,
                                    &stable_cov_key,
                                    request_id,
                                    (eff_cin, eff_cout, eff_ccr),
                                    true,
                                )?;
                                let mirror_slot = match retired_lineage_slot.clone() {
                                    Some(s) => Some(s),
                                    None => lookup_grok_turn_fallback_lineage_slot_on_conn(
                                        tx,
                                        session_id,
                                        eff_source_fp,
                                        &turn_key,
                                        model,
                                    )?,
                                };
                                if let Some(ref slot) = mirror_slot {
                                    record_grok_slot_prompt_link_on_conn(
                                        tx, slot, &turn_key, base_fp,
                                    )?;
                                    if eff_source_fp != base_fp.as_str() {
                                        record_grok_slot_prompt_link_on_conn(
                                            tx,
                                            slot,
                                            &turn_key,
                                            eff_source_fp,
                                        )?;
                                    }
                                    if retired_lineage_slot.is_some()
                                        || eff_source_fp != base_fp.as_str()
                                        || lookup_grok_archived_unk_covered_raw_on_conn(tx, slot)?
                                            .is_some()
                                    {
                                        record_grok_archived_unk_covered_with_budget_on_conn(
                                            tx,
                                            slot,
                                            eff_source_fp,
                                            effective_budget,
                                            overwrite_cov,
                                        )?;
                                        let slot_child = format!("{slot}:{model}");
                                        record_grok_archived_unk_child_on_conn(
                                            tx,
                                            slot,
                                            &slot_child,
                                            (eff_cin, eff_cout, eff_ccr),
                                            true,
                                        )?;
                                    }
                                }
                            } else {
                                record_grok_archived_unk_covered_with_budget_on_conn(
                                    tx,
                                    request_id,
                                    base_fp,
                                    effective_budget,
                                    overwrite_cov,
                                )?;
                                if let Some((slot, _)) =
                                    extract_grok_fallback_turn_slot(session_id, request_id, base_fp)
                                {
                                    record_grok_archived_unk_covered_with_budget_on_conn(
                                        tx,
                                        &slot,
                                        base_fp,
                                        effective_budget,
                                        overwrite_cov,
                                    )?;
                                    sync_grok_slot_child_and_linked_prompts_on_conn(
                                        tx,
                                        session_id,
                                        &slot,
                                        base_fp,
                                        model,
                                        (eff_cin, eff_cout, eff_ccr),
                                        false,
                                    )?;
                                }
                            }
                        }
                        let enriched_sem = if has_entry_id {
                            format!(
                                "{}\x1f{}:{}:{}",
                                strip_dedup_counter_suffix(semantic_id),
                                eff_cin,
                                eff_cout,
                                eff_ccr
                            )
                        } else {
                            format!(
                            "grok_session_prune_bound:{base_fp}:{model}:{eff_cin}:{eff_cout}:{eff_ccr}"
                        )
                        };
                        if let Some(old_unk_id) = retire_unk_id {
                            let was_legacy_idx =
                                is_genuine_grok_legacy_idx_key(old_unk_id, session_id, "unknown");
                            link_migrated_dedup_alias_on_conn(
                                tx,
                                GROK_DATA_SOURCE,
                                old_unk_id,
                                request_id,
                                &enriched_sem,
                                has_entry_id,
                            )?;
                            if has_entry_id && model != "unknown" {
                                ensure_grok_reverse_fallback_alias_on_conn(
                                    tx,
                                    session_id,
                                    eff_source_fp,
                                    &turn_key,
                                    model,
                                    request_id,
                                    &enriched_sem,
                                    was_legacy_idx,
                                    &mut self.retired_occupied_ids,
                                    &mut self.claimed_dedup_ids,
                                    &self.claimed_live_fallback_ids,
                                    &self.reserved_pending_ids,
                                )?;
                            }
                        } else {
                            record_session_usage_dedup_on_conn(
                                tx,
                                GROK_DATA_SOURCE,
                                request_id,
                                &enriched_sem,
                                has_entry_id,
                            )?;
                            if has_entry_id && model != "unknown" {
                                ensure_grok_reverse_fallback_alias_on_conn(
                                    tx,
                                    session_id,
                                    eff_source_fp,
                                    &turn_key,
                                    model,
                                    request_id,
                                    &enriched_sem,
                                    false,
                                    &mut self.retired_occupied_ids,
                                    &mut self.claimed_dedup_ids,
                                    &self.claimed_live_fallback_ids,
                                    &self.reserved_pending_ids,
                                )?;
                            }
                        }
                        self.primary_dispositions
                            .insert(wid, PrimaryStableDisposition::Skipped);
                        self.result.skipped += 1;
                        continue;
                    }
                    GrokWorkPlan::Ambiguous => {
                        self.primary_dispositions
                            .insert(wid, PrimaryStableDisposition::Ambiguous);
                        self.result.skipped += 1;
                        self.ambiguous_collision_skipped += 1;
                        continue;
                    }
                    GrokWorkPlan::DuplicateStableOf(primary_wid) => {
                        match self
                            .primary_dispositions
                            .get(primary_wid)
                            .copied()
                            .unwrap_or(PrimaryStableDisposition::Skipped)
                        {
                            PrimaryStableDisposition::Skipped
                            | PrimaryStableDisposition::UnmatchedPartial
                            | PrimaryStableDisposition::LiveReady => {
                                self.result.skipped += 1;
                                continue;
                            }
                            PrimaryStableDisposition::Ambiguous => {
                                self.result.skipped += 1;
                                self.ambiguous_collision_skipped += 1;
                                continue;
                            }
                            PrimaryStableDisposition::UnverifiedLegacy => {
                                self.result.skipped += 1;
                                self.unverified_legacy_skipped += 1;
                                continue;
                            }
                        }
                    }
                    GrokWorkPlan::ExactLiveStable => (
                        scan.work_items[wid]
                            .stable_req_id
                            .clone()
                            .unwrap_or_default(),
                        scan.work_items[wid].pos_semantic_id.clone(),
                        None,
                    ),
                    GrokWorkPlan::BindLiveFallback(live_id) => {
                        match &scan.work_items[wid].stable_req_id {
                            Some(stable_id) => (
                                stable_id.clone(),
                                scan.work_items[wid].pos_semantic_id.clone(),
                                Some(live_id.as_str()),
                            ),
                            None => {
                                let sem = grok_semantic_id_from_fallback_req_id(
                                    live_id, session_id, base_fp, model,
                                );
                                (live_id.clone(), sem, None)
                            }
                        }
                    }
                    GrokWorkPlan::BindLiveLinkedOwner(owner_id) => (
                        owner_id.clone(),
                        scan.work_items[wid].pos_semantic_id.clone(),
                        None,
                    ),
                    GrokWorkPlan::BindLiveLegacyIdx(legacy_id) => {
                        let (target_req_id, target_sem_id) =
                            scan.compute_fresh_pair(wid, &self.unbound_fresh_ids);
                        (target_req_id, target_sem_id, Some(legacy_id.as_str()))
                    }
                    GrokWorkPlan::ProceedFresh {
                        request_id,
                        semantic_id,
                    } => (request_id.clone(), semantic_id.clone(), None),
                };

                let should_suppress_unknown = model == "unknown"
                    && has_entry_id
                    && has_real_model_for_turn_at_fp_on_conn(
                        tx,
                        session_id,
                        &turn_key,
                        Some(base_fp.as_str()),
                    )?;
                let effective_has_entry_id =
                    has_entry_id || matches!(plan, GrokWorkPlan::BindLiveLinkedOwner(_));
                if should_suppress_unknown {
                    self.primary_dispositions
                        .insert(wid, PrimaryStableDisposition::Skipped);
                    self.result.skipped += 1;
                    continue;
                }

                let legacy_idx_request_id = format!("grok_session:{session_id}:idx{idx}:{model}");
                match insert_grok_session_entry_on_conn(
                    tx,
                    &request_id,
                    &semantic_id,
                    pre_bound_migrate_from,
                    fp_group_unique,
                    Some(&legacy_idx_request_id),
                    &effective_turn,
                    effective_cost_partial,
                    obs_excursions_opt,
                    model,
                    session_id,
                    event.created_at,
                    effective_has_entry_id,
                    legacy_boundary,
                    &mut self.claimed_live_fallback_ids,
                    &mut self.claimed_dedup_ids,
                ) {
                    Ok(GrokInsertOutcome::InsertedNew | GrokInsertOutcome::UpdatedExisting) => {
                        self.primary_dispositions
                            .insert(wid, PrimaryStableDisposition::LiveReady);
                        self.result.imported += 1;
                        if has_entry_id {
                            if let Some(migrated_src) = pre_bound_migrate_from {
                                let _ = record_grok_turn_fallback_lineage_on_conn(
                                    tx,
                                    session_id,
                                    base_fp,
                                    &turn_key,
                                    migrated_src,
                                )?;
                            }
                        }
                        // 仅在至少 1 条真实模型替代行实际落库后，才按逻辑轮次组号删除对应的 `unknown` 占位行，
                        // 并在路径压缩前提取回退槽位血统以便同轮及后续披露的兄弟模型都能同步建立反向回退别名（Pass-14 P1 #6, Pass-28 P1 #4 & Pass-29 P1 #4/#11）。
                        let enriched_sem = format!(
                            "{}\x1f{}:{}:{}",
                            strip_dedup_counter_suffix(&semantic_id),
                            eff_cin,
                            eff_cout,
                            eff_ccr
                        );
                        if model != "unknown" {
                            let unk_to_retire = self
                                .upgrade_group_of_wid
                                .get(&wid)
                                .and_then(|gid| self.upgrading_live_unk_by_group.remove(gid));
                            if let Some(unk_req_id) = unk_to_retire {
                                if has_entry_id {
                                    let _ = record_grok_turn_fallback_lineage_on_conn(
                                        tx,
                                        session_id,
                                        base_fp,
                                        &turn_key,
                                        &unk_req_id,
                                    )?;
                                }
                                let deleted = tx
                                    .execute(
                                        "DELETE FROM proxy_request_logs
                                     WHERE data_source = 'grok_session' AND request_id = ?1",
                                        [&unk_req_id],
                                    )
                                    .map_err(|e| {
                                        AppError::Database(format!(
                                            "清理已替代 Grok unknown 占位行失败: {e}"
                                        ))
                                    })?;
                                let _ = tx.execute(
                                    "DELETE FROM session_usage_dedup
                                 WHERE data_source = ?1 AND request_id = ?2",
                                    rusqlite::params![GROK_OBS_RUN_SIG_SOURCE, &unk_req_id],
                                );
                                if deleted > 0 {
                                    link_migrated_dedup_alias_on_conn(
                                        tx,
                                        GROK_DATA_SOURCE,
                                        &unk_req_id,
                                        &request_id,
                                        &enriched_sem,
                                        has_entry_id,
                                    )?;
                                }
                            }
                        }
                        if has_entry_id && model != "unknown" {
                            ensure_grok_reverse_fallback_alias_on_conn(
                                tx,
                                session_id,
                                base_fp,
                                &turn_key,
                                model,
                                &request_id,
                                &enriched_sem,
                                matches!(plan, GrokWorkPlan::BindLiveLegacyIdx(_)),
                                &mut self.retired_occupied_ids,
                                &mut self.claimed_dedup_ids,
                                &self.claimed_live_fallback_ids,
                                &self.reserved_pending_ids,
                            )?;
                        }
                    }
                    Ok(GrokInsertOutcome::SkippedExisting) => {
                        self.primary_dispositions
                            .insert(wid, PrimaryStableDisposition::LiveReady);
                        if has_entry_id && model != "unknown" {
                            let enriched_sem = format!(
                                "{}\x1f{}:{}:{}",
                                strip_dedup_counter_suffix(&semantic_id),
                                eff_cin,
                                eff_cout,
                                eff_ccr
                            );
                            ensure_grok_reverse_fallback_alias_on_conn(
                                tx,
                                session_id,
                                base_fp,
                                &turn_key,
                                model,
                                &request_id,
                                &enriched_sem,
                                false,
                                &mut self.retired_occupied_ids,
                                &mut self.claimed_dedup_ids,
                                &self.claimed_live_fallback_ids,
                                &self.reserved_pending_ids,
                            )?;
                        }
                        self.result.skipped += 1;
                    }
                    Ok(GrokInsertOutcome::UnverifiedLegacySkipped) => {
                        self.primary_dispositions
                            .insert(wid, PrimaryStableDisposition::UnverifiedLegacy);
                        self.result.skipped += 1;
                        self.unverified_legacy_skipped += 1;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }
}
