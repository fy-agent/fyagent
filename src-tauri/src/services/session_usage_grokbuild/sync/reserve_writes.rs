use super::*;

impl Resolution {
    pub(super) fn reserve_writes(
        &mut self,
        scan: &Scan<'_>,
        prior_has_group_ambiguity: bool,
    ) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        let file_path_str = scan.file_path_str;
        let events = scan.events;
        // 在全部阶段（含 Phase 2G 与统一覆盖预算分配）的 `work_plans` 全部确定后统计悬空未认领槽位数：
        let extract_grok_structured_turn_slot = |req_id: &str,
                                                 base_fp: &str,
                                                 known_model: Option<&str>|
         -> String {
            if let Some((slot, _)) = extract_grok_fallback_turn_slot(session_id, req_id, base_fp) {
                return slot;
            }
            let idx_head = format!("grok_session:{session_id}:idx");
            if let Some(after_idx) = req_id.strip_prefix(&idx_head) {
                if let Some((digits, _)) = after_idx.split_once(':') {
                    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                        return format!("{idx_head}{digits}");
                    }
                }
            }
            if let Some(m) = known_model {
                if let Some(stripped) = req_id.strip_suffix(&format!(":{m}")) {
                    return stripped.to_string();
                }
            }
            req_id
                .rsplit_once(':')
                .map(|(prefix, _)| prefix.to_string())
                .unwrap_or_else(|| req_id.to_string())
        };
        let ambiguity_meta_for_probe = format!("{session_id}\n{file_path_str}");
        let session_meta_prefix =
            (!session_id.is_empty() && session_id != "unknown").then(|| format!("{session_id}\n"));
        let active_ambiguity_fps = if prior_has_group_ambiguity {
            list_active_ambiguity_groups_for_target_on_conn(
                tx,
                GROK_AMBIGUITY_SOURCE,
                &ambiguity_meta_for_probe,
                session_meta_prefix.as_deref(),
            )?
        } else {
            HashSet::new()
        };
        for (base_fp, ev_indices) in &scan.events_by_fp {
            let fp_has_current_ambig = ev_indices.iter().any(|ev_idx| {
                scan.work_ids_by_event.get(ev_idx).is_some_and(|wids| {
                    wids.iter().any(|wid| {
                        matches!(self.work_plans.get(wid), Some(GrokWorkPlan::Ambiguous))
                    })
                })
            });
            if !fp_has_current_ambig && !active_ambiguity_fps.contains(base_fp) {
                continue;
            }
            let Some(&first_ev) = ev_indices.first() else {
                continue;
            };
            let created_at = events[first_ev].created_at;
            let rank0_turn_prefix = format!("grok_session:{session_id}:fallback:{base_fp}:");
            let rank0_turn_upper = binary_prefix_upper_bound(&rank0_turn_prefix);
            let ranked_turn_prefix = format!("grok_session:{session_id}:fallback:{base_fp}#");
            let ranked_turn_upper = binary_prefix_upper_bound(&ranked_turn_prefix);
            let idx_prefix = format!("grok_session:{session_id}:idx");
            let idx_upper = binary_prefix_upper_bound(&idx_prefix);
            let mut unclaimed_turn_keys: HashSet<String> = HashSet::new();

            let live_fp_rows: Vec<(String, String)> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT l.request_id, l.model FROM proxy_request_logs l
                 WHERE l.data_source = 'grok_session'
                   AND ((l.request_id >= ?1 AND l.request_id < ?2)
                        OR (l.request_id >= ?3 AND l.request_id < ?4)
                        OR (l.created_at = ?5
                            AND l.request_id >= ?6
                            AND l.request_id < ?7
                            AND NOT EXISTS (
                                SELECT 1 FROM session_usage_dedup d
                                WHERE d.data_source = 'grok_session'
                                  AND d.request_id = l.request_id
                                  AND d.has_entry_id = 1
                            )))",
                )?;
                let mapped = stmt
                    .query_map(
                        rusqlite::params![
                            &rank0_turn_prefix,
                            &rank0_turn_upper,
                            &ranked_turn_prefix,
                            &ranked_turn_upper,
                            created_at,
                            &idx_prefix,
                            &idx_upper
                        ],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        AppError::Database(format!("统计 Grok 未认领存活槽位失败: {e}"))
                    })?;
                mapped
            };
            for (req_id, row_model) in live_fp_rows {
                let is_fb = extract_grok_fallback_turn_slot(session_id, &req_id, base_fp).is_some();
                if !is_fb && !is_genuine_grok_legacy_idx_key(&req_id, session_id, &row_model) {
                    continue;
                }
                if !self.claimed_live_fallback_ids.contains(&req_id)
                    && !self.claimed_unknown_for_upgrade.contains(&req_id)
                    && !self.claimed_dedup_ids.contains(&req_id)
                {
                    unclaimed_turn_keys.insert(extract_grok_structured_turn_slot(
                        &req_id,
                        base_fp,
                        Some(&row_model),
                    ));
                }
            }

            type LinkedSlotRow = (String, String, Option<i64>, Option<String>, Option<String>);
            let linked_owners_for_fp: Vec<LinkedSlotRow> = {
                let branch =
                    "SELECT d.request_id, d.semantic_id, o.has_entry_id, o.semantic_id, l.model
                 FROM session_usage_dedup d
                 LEFT JOIN session_usage_dedup o
                   ON o.data_source = d.data_source
                  AND o.request_id = d.semantic_id
                 LEFT JOIN proxy_request_logs l
                   ON l.data_source = 'grok_session'
                  AND l.request_id = d.semantic_id
                 WHERE d.data_source = ?1
                   AND d.has_entry_id = 1
                   AND d.semantic_id != d.request_id
                   AND d.semantic_id GLOB 'grok_session:*'";
                let sql = format!(
                    "{branch} AND d.request_id >= ?2 AND d.request_id < ?3
                 UNION ALL
                 {branch} AND d.request_id >= ?4 AND d.request_id < ?5"
                );
                let mut stmt = tx.prepare_cached(&sql)?;
                let mapped = stmt
                    .query_map(
                        rusqlite::params![
                            GROK_DATA_SOURCE,
                            &rank0_turn_prefix,
                            &rank0_turn_upper,
                            &ranked_turn_prefix,
                            &ranked_turn_upper
                        ],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        AppError::Database(format!("统计 Grok 关联所有者槽位失败: {e}"))
                    })?;
                mapped
            };
            for (alias_id, oid, owner_has_entry_raw, owner_sem, live_model) in linked_owners_for_fp
            {
                if extract_grok_fallback_turn_slot(session_id, &alias_id, base_fp).is_none() {
                    continue;
                }
                let owner_has_entry = owner_has_entry_raw.map(|v| v != 0);
                if !is_generated_fallback_request_id(GROK_DATA_SOURCE, &oid, owner_has_entry)
                    && !self.claimed_dedup_ids.contains(&oid)
                {
                    let exact_model = live_model
                        .as_deref()
                        .or_else(|| extract_grok_owner_exact_model(&oid, owner_sem.as_deref()));
                    unclaimed_turn_keys.insert(extract_grok_structured_turn_slot(
                        &oid,
                        base_fp,
                        exact_model,
                    ));
                }
            }

            let arch_fp_rows: Vec<(String, String)> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
                 WHERE d.data_source = ?1
                   AND d.has_entry_id = 0
                   AND d.request_id >= ?2
                   AND d.request_id < ?3
                   AND NOT EXISTS (
                       SELECT 1 FROM proxy_request_logs l
                       WHERE l.request_id = d.request_id
                          OR l.request_id = d.semantic_id
                   )
                 UNION ALL
                 SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
                 WHERE d.data_source = ?1
                   AND d.has_entry_id = 0
                   AND d.request_id >= ?4
                   AND d.request_id < ?5
                   AND NOT EXISTS (
                       SELECT 1 FROM proxy_request_logs l
                       WHERE l.request_id = d.request_id
                          OR l.request_id = d.semantic_id
                   )",
                )?;
                let mapped = stmt
                    .query_map(
                        rusqlite::params![
                            GROK_DATA_SOURCE,
                            &rank0_turn_prefix,
                            &rank0_turn_upper,
                            &ranked_turn_prefix,
                            &ranked_turn_upper
                        ],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        AppError::Database(format!("统计 Grok 未认领归档槽位失败: {e}"))
                    })?;
                mapped
            };
            for (req_id, sem_id) in arch_fp_rows {
                if !self.claimed_dedup_ids.contains(&req_id)
                    && extract_grok_fallback_turn_slot(session_id, &req_id, base_fp).is_some()
                {
                    let exact_model = extract_grok_owner_exact_model(&req_id, Some(&sem_id));
                    unclaimed_turn_keys.insert(extract_grok_structured_turn_slot(
                        &req_id,
                        base_fp,
                        exact_model,
                    ));
                }
            }
            let bound_slot_prefix = format!("grok_session_prune_bound:{base_fp}:");
            let bound_slot_upper = binary_prefix_upper_bound(&bound_slot_prefix);
            let bound_fp_rows: Vec<(String, String)> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
                 WHERE d.data_source = ?1
                   AND d.has_entry_id = 0
                   AND d.semantic_id >= ?2
                   AND d.semantic_id < ?3
                   AND NOT EXISTS (
                       SELECT 1 FROM proxy_request_logs l
                       WHERE l.request_id = d.request_id
                          OR l.request_id = d.semantic_id
                   )",
                )?;
                let mapped = stmt
                    .query_map(
                        rusqlite::params![GROK_DATA_SOURCE, &bound_slot_prefix, &bound_slot_upper],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| {
                        AppError::Database(format!("统计 Grok 未认领绑定槽位失败: {e}"))
                    })?;
                mapped
            };
            for (req_id, sem_id) in bound_fp_rows {
                if !self.claimed_dedup_ids.contains(&req_id) {
                    let exact_model = extract_grok_owner_exact_model(&req_id, Some(&sem_id));
                    unclaimed_turn_keys.insert(extract_grok_structured_turn_slot(
                        &req_id,
                        base_fp,
                        exact_model,
                    ));
                }
            }

            self.unclaimed_slots_by_fp
                .insert(base_fp.clone(), unclaimed_turn_keys.len());
        }

        self.reserved_pending_ids.clear();
        for it in &scan.work_items {
            if let Some(ref sid) = it.stable_req_id {
                self.reserved_pending_ids.insert(sid.clone());
            }
        }
        // Pass-16 P1 #2：在进入 Phase 3 写库与任何拆分/旧桥接反向别名分配前，完整锁定全部待写最终主键，
        // 绝不允许任何转发别名（`has_entry_id = 1`）抢占本轮其它待插入明细行的回退主键！
        for (wid, plan) in &self.work_plans {
            match plan {
                GrokWorkPlan::ExactLiveStable => {
                    if let Some(ref sid) = scan.work_items[*wid].stable_req_id {
                        self.reserved_pending_ids.insert(sid.clone());
                    }
                }
                GrokWorkPlan::BindLiveFallback(live_id) => {
                    self.reserved_pending_ids.insert(live_id.clone());
                    if let Some(ref sid) = scan.work_items[*wid].stable_req_id {
                        self.reserved_pending_ids.insert(sid.clone());
                    }
                }
                GrokWorkPlan::BindLiveLinkedOwner(owner_id) => {
                    self.reserved_pending_ids.insert(owner_id.clone());
                }
                GrokWorkPlan::BindLiveLegacyIdx(legacy_id) => {
                    self.reserved_pending_ids.insert(legacy_id.clone());
                    let (target_req_id, _) = scan.compute_fresh_pair(*wid, &self.unbound_fresh_ids);
                    self.reserved_pending_ids.insert(target_req_id);
                }
                GrokWorkPlan::ArchivedUnderUnknownSkip { request_id, .. }
                | GrokWorkPlan::ProceedFresh { request_id, .. } => {
                    self.reserved_pending_ids.insert(request_id.clone());
                }
                _ => {}
            }
        }

        // Pass-29 P1 #4 & P1 #5：在写入任何兄弟模型（如 `Z -> p:{A, Z}` 中字典序排在 `Z` 之前的 `A`）之前，
        // 统一从全部已接受工作项计划中预提取并落库 `(encoded_prompt, base_fp)` 的回退槽位血统（同时涵盖 `model == "unknown"` 晋升与关联历史别名）！
        for (wid, plan) in &self.work_plans {
            let it = &scan.work_items[*wid];
            if !it.has_entry_id {
                continue;
            }
            let Some(ref enc_p) = scan.encoded_prompt_by_event[it.ev_idx] else {
                continue;
            };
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
                GrokWorkPlan::ArchivedFallbackSkip {
                    promote_from: Some(old_id),
                } => {
                    let _ = record_grok_turn_fallback_lineage_on_conn(
                        tx,
                        session_id,
                        &it.base_fp,
                        enc_p,
                        old_id,
                    )?;
                }
                GrokWorkPlan::ArchivedUnderUnknownSkip {
                    retire_unk_id: Some(old_unk_id),
                    source_fp,
                    ..
                } => {
                    let lineage_fp = source_fp.as_deref().unwrap_or(it.base_fp.as_str());
                    let _ = record_grok_turn_fallback_lineage_on_conn(
                        tx, session_id, lineage_fp, enc_p, old_unk_id,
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
            if let Some(&gid) = self.upgrade_group_of_wid.get(wid) {
                if let Some(unk_id) = self.upgrading_live_unk_by_group.get(&gid) {
                    let _ = record_grok_turn_fallback_lineage_on_conn(
                        tx,
                        session_id,
                        &it.base_fp,
                        enc_p,
                        unk_id,
                    )?;
                }
            }
        }
        Ok(())
    }
}
