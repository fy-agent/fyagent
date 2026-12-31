use super::*;

impl Resolution {
    pub(super) fn stable_owners(&mut self, scan: &Scan<'_>) -> Result<(), AppError> {
        let tx = scan.tx;
        let session_id = scan.session_id;
        let events = scan.events;
        let mut first_wid_by_stable_id: HashMap<String, usize> = HashMap::new();

        // Pass-31 P1 #3：在进入 Phase 0 之前检查各编码 prompt 是否存在跨时刻临时归属记录（`xtime:`）：
        // 若原归档聚合的权威源指纹 `source_fp` 在本次扫描中已现出真实模型候选，则先行回退此前的跨时刻临时归属，
        // 使原 `source_fp` 认领其自身归档聚合、异时刻候选还原为正常可更新的独立存活请求（与双时刻联合披露 100% 同构）！
        {
            let mut real_fps_by_enc_prompt: HashMap<String, HashSet<String>> = HashMap::new();
            for it in &scan.work_items {
                if it.model != "unknown" {
                    if let Some(ref enc_p) = scan.encoded_prompt_by_event[it.ev_idx] {
                        real_fps_by_enc_prompt
                            .entry(enc_p.clone())
                            .or_default()
                            .insert(it.base_fp.clone());
                    }
                }
            }
            for (enc_p, rfps) in &real_fps_by_enc_prompt {
                maybe_revert_grok_xtime_provisional_on_conn(tx, session_id, enc_p, rfps)?;
            }
        }

        // Pass-22 P1 #1, Pass-26 P1 #5 & Pass-29 P2 #20：读取当前会话下不可区分历史双解守卫（同时建立模型级与去重后的 prompt 级索引），
        // 将同一 `(enc_prompt, fp_stored, peer_prompt)` 下的 K 个异形模型折叠为单一判定单元，防止 K 个同轮兄弟模型产生 K² 重复守卫扫描！
        type GrokDualGuardMap = HashMap<String, (String, String)>;

        let (dual_guard_by_s1, dual_guard_by_s2, guard_s1, guard_s2): (
            GrokDualGuardMap,
            GrokDualGuardMap,
            GrokPromptGuardMap,
            GrokPromptGuardMap,
        ) = {
            let dg_prefix = format!("grok_session:{session_id}:");
            let dg_upper = binary_prefix_upper_bound(&dg_prefix);
            let mut stmt = tx.prepare_cached(
                "SELECT request_id, semantic_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id >= ?2 AND request_id < ?3",
            )?;
            let rows: Vec<(String, String)> = stmt
                .query_map(
                    rusqlite::params![GROK_V2_DUAL_GUARD_SOURCE, &dg_prefix, &dg_upper],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| AppError::Database(format!("读取 Grok v2 双解守卫失败: {e}")))?;
            let mut by_s1 = HashMap::new();
            let mut by_s2 = HashMap::new();
            let mut by_s1_p: GrokPromptGuardMap = HashMap::new();
            let mut by_s2_p: GrokPromptGuardMap = HashMap::new();
            let mut seen_s1_p: HashSet<(String, String, String)> = HashSet::new();
            let mut seen_s2_p: HashSet<(String, String)> = HashSet::new();
            for (s1, meta) in rows {
                if let Some((fp_stored, s2)) = meta.split_once('\n') {
                    by_s1.insert(s1.clone(), (fp_stored.to_string(), s2.to_string()));
                    by_s2.insert(s2.to_string(), (fp_stored.to_string(), s1.clone()));
                    if let (Some((enc1, gm1)), Some((enc2, gm2))) = (
                        s1.strip_prefix(&dg_prefix).and_then(|r| r.split_once(':')),
                        s2.strip_prefix(&dg_prefix).and_then(|r| r.split_once(':')),
                    ) {
                        if gm1 == gm2 {
                            if seen_s1_p.insert((
                                enc1.to_string(),
                                fp_stored.to_string(),
                                enc2.to_string(),
                            )) {
                                by_s1_p.entry(enc1.to_string()).or_default().push(
                                    PromptDualGuardEntry {
                                        fp_stored: fp_stored.to_string(),
                                        s2_prompt: enc2.to_string(),
                                    },
                                );
                            }
                            if seen_s2_p.insert((enc2.to_string(), fp_stored.to_string())) {
                                by_s2_p.entry(enc2.to_string()).or_default().push(
                                    PromptDualGuardEntry {
                                        fp_stored: fp_stored.to_string(),
                                        s2_prompt: enc2.to_string(),
                                    },
                                );
                            }
                        }
                    }
                }
            }
            (by_s1, by_s2, by_s1_p, by_s2_p)
        };

        // Pass-24 P2 #9, Pass-26 P1 #5 & Pass-27 P1 #6：在进入 Phase 0 循环前按 O(N) 预计算各稳定主键在本次快照中出现的 `base_fp` 集合，
        // 并复用压制前完整收集的 `all_candidate_prompt_fps` 校验对偶建档唯一性，杜绝跨模型/省略模型混合观察互相遮蔽竞争指纹。
        let mut present_stable_fps: HashMap<&str, HashSet<&str>> = HashMap::new();
        if !dual_guard_by_s1.is_empty() || !dual_guard_by_s2.is_empty() {
            for it in &scan.work_items {
                if let Some(ref sid) = it.stable_req_id {
                    present_stable_fps
                        .entry(sid.as_str())
                        .or_default()
                        .insert(it.base_fp.as_str());
                }
            }
        }

        // Phase 0：精确稳定 ID 存活/已归档身份最先判定（在任何存活回退迁移或旧 idx 桥接之前终止），
        // 同时折叠同快照内重复稳定 ID 并保留其关联旧回退键（Pass-9 P1 #1 & #2, Pass-23 P1 #2, Pass-24 P1 #5, Pass-26 P1 #2/#5, Pass-27 P1 #6, Pass-28 P1 #6/#7, Pass-29 P2 #20）。
        let mut prompt_owner_cache: HashMap<String, (bool, Option<String>, Option<i64>)> =
            HashMap::new();
        let mut s1_prompt_guard_cache: HashMap<(String, String), bool> = HashMap::new();
        let mut s2_prompt_guard_cache: HashMap<(String, String, i64), bool> = HashMap::new();
        for (wid, item) in scan.work_items.iter().enumerate() {
            let Some(ref stable_req_id) = item.stable_req_id else {
                continue;
            };
            let enc_p = scan.encoded_prompt_by_event[item.ev_idx]
                .as_deref()
                .unwrap_or_default();

            // Pass-23 P1 #2, Pass-24 P1 #5, Pass-25 P1 #3/#4, Pass-26 P1 #5, Pass-27 P1 #6, Pass-28 P1 #7 & Pass-29 P2 #20：
            // 跨该受保护 prompt 的全部模型（含 `:unknown`、受保护模型及未受保护兄弟模型 `N`）统一执行 prompt 级所有权指纹守卫，
            // 并按 `(enc_p, base_fp[, created_at])` 缓存 prompt 级判定结果，保留模型级 `by_s1` / `by_s2` 精确检查的同时消除 K 模型重复遍历。
            let mut guard_rejected = false;
            if let Some((fp_stored, s2_id)) = dual_guard_by_s1.get(stable_req_id) {
                let s2_enc = s2_id
                    .strip_prefix(&format!("grok_session:{session_id}:"))
                    .and_then(|r| r.split_once(':'))
                    .map(|(p, _)| p)
                    .unwrap_or_default();
                let (s2_already_established, _, _) =
                    if let Some(cached) = prompt_owner_cache.get(s2_enc) {
                        cached.clone()
                    } else {
                        let res = resolve_established_prompt_owner_on_conn(tx, session_id, s2_enc)?;
                        prompt_owner_cache.insert(s2_enc.to_string(), res.clone());
                        res
                    };
                let s2_any_cand_at_fp =
                    scan.all_candidate_prompt_fps
                        .get(s2_enc)
                        .is_some_and(|fps| {
                            if fp_stored.is_empty() {
                                !fps.is_empty()
                            } else {
                                fps.contains(fp_stored.as_str())
                            }
                        });
                let same_fp_s2_present = !s2_already_established
                    && (s2_any_cand_at_fp
                        || present_stable_fps.get(s2_id.as_str()).is_some_and(|fps| {
                            if fp_stored.is_empty() {
                                !fps.is_empty()
                            } else {
                                fps.contains(fp_stored.as_str())
                            }
                        }));
                if fp_stored.is_empty() || &item.base_fp != fp_stored || same_fp_s2_present {
                    guard_rejected = true;
                }
            }
            if !guard_rejected {
                if let Some(entries) = guard_s1.get(enc_p) {
                    let cache_k = (enc_p.to_string(), item.base_fp.clone());
                    let s1_p_rej = if let Some(&cached_rej) = s1_prompt_guard_cache.get(&cache_k) {
                        cached_rej
                    } else {
                        let mut rej = false;
                        for pg in entries {
                            let (s2_est, _, _) =
                                if let Some(cached) = prompt_owner_cache.get(&pg.s2_prompt) {
                                    cached.clone()
                                } else {
                                    let res = resolve_established_prompt_owner_on_conn(
                                        tx,
                                        session_id,
                                        &pg.s2_prompt,
                                    )?;
                                    prompt_owner_cache.insert(pg.s2_prompt.clone(), res.clone());
                                    res
                                };
                            let same_fp_s2_present = !s2_est
                                && scan
                                    .all_candidate_prompt_fps
                                    .get(&pg.s2_prompt)
                                    .is_some_and(|fps| {
                                        if pg.fp_stored.is_empty() {
                                            !fps.is_empty()
                                        } else {
                                            fps.contains(pg.fp_stored.as_str())
                                        }
                                    });
                            if pg.fp_stored.is_empty()
                                || item.base_fp != pg.fp_stored
                                || same_fp_s2_present
                            {
                                rej = true;
                                break;
                            }
                        }
                        s1_prompt_guard_cache.insert(cache_k, rej);
                        rej
                    };
                    if s1_p_rej {
                        guard_rejected = true;
                    }
                }
            }
            if !guard_rejected {
                if let Some(entries) = guard_s2.get(enc_p) {
                    let ev_ca = events[item.ev_idx].created_at;
                    let cache_k = (enc_p.to_string(), item.base_fp.clone(), ev_ca);
                    let s2_p_rej = if let Some(&cached_rej) = s2_prompt_guard_cache.get(&cache_k) {
                        cached_rej
                    } else {
                        let (s2_any_exists, s2_owner_fp, eff_live_ca) = if let Some(cached) =
                            prompt_owner_cache.get(enc_p)
                        {
                            cached.clone()
                        } else {
                            let res =
                                resolve_established_prompt_owner_on_conn(tx, session_id, enc_p)?;
                            prompt_owner_cache.insert(enc_p.to_string(), res.clone());
                            res
                        };
                        let mut rej = false;
                        for pg in entries {
                            if !s2_any_exists {
                                let unique_non_s1_fp =
                                    scan.all_candidate_prompt_fps.get(enc_p).is_some_and(|fps| {
                                        !pg.fp_stored.is_empty()
                                            && fps.len() == 1
                                            && !fps.contains(pg.fp_stored.as_str())
                                    });
                                if pg.fp_stored.is_empty()
                                    || item.base_fp == pg.fp_stored
                                    || !unique_non_s1_fp
                                {
                                    rej = true;
                                    break;
                                }
                            } else {
                                let collides_s1 = (pg.fp_stored.is_empty()
                                    || item.base_fp == pg.fp_stored)
                                    && s2_owner_fp.as_deref() != Some(pg.fp_stored.as_str());
                                let mismatches_s2 = match s2_owner_fp.as_deref() {
                                    Some(fp_s2) => item.base_fp.as_str() != fp_s2,
                                    None => eff_live_ca.is_some_and(|ca| ca != ev_ca),
                                };
                                if collides_s1 || mismatches_s2 {
                                    rej = true;
                                    break;
                                }
                            }
                        }
                        s2_prompt_guard_cache.insert(cache_k, rej);
                        rej
                    };
                    if s2_p_rej {
                        guard_rejected = true;
                    }
                } else if let Some((fp_stored, _s1_id)) = dual_guard_by_s2.get(stable_req_id) {
                    let (s2_any_exists, s2_owner_fp, eff_live_ca) = if let Some(cached) =
                        prompt_owner_cache.get(enc_p)
                    {
                        cached.clone()
                    } else {
                        let res = resolve_established_prompt_owner_on_conn(tx, session_id, enc_p)?;
                        prompt_owner_cache.insert(enc_p.to_string(), res.clone());
                        res
                    };
                    if !s2_any_exists {
                        let unique_non_s1_candidate_fp =
                            scan.all_candidate_prompt_fps.get(enc_p).is_some_and(|fps| {
                                !fp_stored.is_empty()
                                    && fps.len() == 1
                                    && !fps.contains(fp_stored.as_str())
                            });
                        if fp_stored.is_empty()
                            || &item.base_fp == fp_stored
                            || !unique_non_s1_candidate_fp
                        {
                            guard_rejected = true;
                        }
                    } else {
                        let collides_with_guarded_s1_fp = (fp_stored.is_empty()
                            || &item.base_fp == fp_stored)
                            && s2_owner_fp.as_deref() != Some(fp_stored.as_str());
                        let mismatches_s2_owner_fp = match s2_owner_fp.as_deref() {
                            Some(fp_s2) => item.base_fp.as_str() != fp_s2,
                            None => {
                                eff_live_ca.is_some_and(|ca| ca != events[item.ev_idx].created_at)
                            }
                        };
                        if collides_with_guarded_s1_fp || mismatches_s2_owner_fp {
                            guard_rejected = true;
                        }
                    }
                }
            }
            if guard_rejected {
                self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                continue;
            }

            if let Some(&primary_wid) = first_wid_by_stable_id.get(stable_req_id) {
                self.work_plans
                    .insert(wid, GrokWorkPlan::DuplicateStableOf(primary_wid));
                if item.model != "unknown"
                    && matches!(
                        self.work_plans.get(&primary_wid),
                        Some(GrokWorkPlan::ExactLiveStable | GrokWorkPlan::AlreadyArchivedExact)
                    )
                {
                    self.event_has_existing_real_model.insert(item.ev_idx);
                }
                continue;
            }
            first_wid_by_stable_id.insert(stable_req_id.clone(), wid);

            let live_exists: bool = tx
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM proxy_request_logs
                 WHERE request_id = ?1 AND data_source = 'grok_session' AND +model = ?2)",
                )
                .and_then(|mut stmt| {
                    stmt.query_row(rusqlite::params![stable_req_id, &item.model], |r| r.get(0))
                })
                .map_err(|e| AppError::Database(format!("预检 Grok 稳定存活行失败: {e}")))?;
            if live_exists {
                self.claimed_dedup_ids.insert(stable_req_id.clone());
                for linked_old in
                    list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, stable_req_id)?
                {
                    self.claimed_dedup_ids.insert(linked_old.clone());
                    self.retired_occupied_ids.insert(linked_old);
                }
                self.work_plans.insert(wid, GrokWorkPlan::ExactLiveStable);
                if item.model != "unknown" {
                    self.event_has_existing_real_model.insert(item.ev_idx);
                }
                continue;
            }
            if is_grok_archived_dedup_model_compatible_on_conn(
                tx,
                stable_req_id,
                &item.model,
                true,
            )? && try_claim_exact_archived_dedup_with_retired_on_conn(
                tx,
                GROK_DATA_SOURCE,
                stable_req_id,
                &mut self.claimed_dedup_ids,
                Some(&mut self.retired_occupied_ids),
            )? {
                self.work_plans
                    .insert(wid, GrokWorkPlan::AlreadyArchivedExact);
                if item.model != "unknown" {
                    self.event_has_existing_real_model.insert(item.ev_idx);
                }
                continue;
            }
            let raw_prompt = events[item.ev_idx].prompt_id.as_str();
            if raw_prompt.contains(':') || item.model.contains(':') {
                let ambig_probe_id = format!(
                    "grok_session_ambiguous:{session_id}:{raw_prompt}:{}",
                    item.model
                );
                let has_ambig_self: bool = tx
                    .prepare_cached(
                        "SELECT EXISTS(
                         SELECT 1 FROM session_usage_dedup
                         WHERE data_source = 'grok_session' AND request_id = ?1
                     )",
                    )
                    .and_then(|mut s| s.query_row([&ambig_probe_id], |r| r.get(0)))
                    .map_err(|e| {
                        AppError::Database(format!("检查 Grok 历史多冒号歧义自指键失败: {e}"))
                    })?;
                if has_ambig_self {
                    self.work_plans.insert(wid, GrokWorkPlan::Ambiguous);
                }
            }
        }

        // Pass-28 P1 #6 & P2 #12：在所有写入与占位升级规划前，基于已通过守卫校验的真实模型工作项与数据库已建档所有权（带缓存），
        // 以与行顺序无关的统一 prompt 作用域消解稳定 `prompt_id:unknown` 占位抑制/退役：
        // - 若同一 `encoded_prompt` 存在任何被采纳（非 `Ambiguous`）的真实模型观察或数据库已有真实模型行，
        //   则该 prompt 的所有非歧义 `:unknown` 观察统一标记为 `SuppressedPlaceholderSkip`；
        //   若原 `:unknown` 在 Phase 0 曾命中 `ExactLiveStable`，同步释放其 `claimed_dedup_ids` 占用以便 1B-a 由被采纳真实模型执行删除与转发；
        // - 若该 prompt 尚无任何真实模型且 `:unknown` 为 `ExactLiveStable`，则将其锁定入 `reserved_unknown_ids`。
        let mut prompts_with_accepted_real_in_scan: HashSet<String> = HashSet::new();
        for (wid, it) in scan.work_items.iter().enumerate() {
            if it.model != "unknown"
                && !matches!(self.work_plans.get(&wid), Some(GrokWorkPlan::Ambiguous))
            {
                if let Some(ref enc_p) = scan.encoded_prompt_by_event[it.ev_idx] {
                    prompts_with_accepted_real_in_scan.insert(enc_p.clone());
                }
            }
        }
        for (wid, it) in scan.work_items.iter().enumerate() {
            if it.model != "unknown" || !it.has_entry_id {
                continue;
            }
            if matches!(self.work_plans.get(&wid), Some(GrokWorkPlan::Ambiguous)) {
                continue;
            }
            let Some(ref enc_p) = scan.encoded_prompt_by_event[it.ev_idx] else {
                continue;
            };
            let db_has_real = if let Some(&cached) = self.prompt_has_real_in_db_cache.get(enc_p) {
                cached
            } else {
                let v = has_any_real_model_for_turn_on_conn(tx, session_id, enc_p)?;
                self.prompt_has_real_in_db_cache.insert(enc_p.clone(), v);
                v
            };
            let has_accepted_real =
                db_has_real || prompts_with_accepted_real_in_scan.contains(enc_p);
            if has_accepted_real {
                // Pass-29 P1 #2, Pass-30 P1 #1 & Pass-31 P1 #1：只要该 `prompt_id:unknown` 本身在账本中仍是**尚未退役的非转发归档行**，
                // 即使同事件/同指纹下已有无争议超预算真实兄弟（如 `X01..X20`）先行入账，也必须释放 `sreq` 及其全部关联旧回退别名的预占，
                // 确保 1B-a/2D-a 在后续复扫或平局消解时仍能合法评估并认领该未退役归档聚合！
                let should_release_archived_unk = if matches!(
                    self.work_plans.get(&wid),
                    Some(GrokWorkPlan::AlreadyArchivedExact)
                ) {
                    if let Some(ref sreq) = it.stable_req_id {
                        is_unretired_archived_unknown_on_conn(tx, sreq)?
                    } else {
                        false
                    }
                } else {
                    false
                };
                if matches!(
                    self.work_plans.get(&wid),
                    Some(GrokWorkPlan::ExactLiveStable)
                ) || should_release_archived_unk
                {
                    if let Some(ref sreq) = it.stable_req_id {
                        self.claimed_dedup_ids.remove(sreq);
                        self.reserved_unknown_ids.remove(sreq);
                        for linked_old in
                            list_linked_dedup_aliases_on_conn(tx, GROK_DATA_SOURCE, sreq)?
                        {
                            self.claimed_dedup_ids.remove(&linked_old);
                        }
                    }
                }
                self.work_plans
                    .insert(wid, GrokWorkPlan::SuppressedPlaceholderSkip);
            } else if matches!(
                self.work_plans.get(&wid),
                Some(GrokWorkPlan::ExactLiveStable)
            ) {
                if let Some(ref sreq) = it.stable_req_id {
                    self.reserved_unknown_ids.insert(sreq.clone());
                }
            }
        }

        self.dual_guard_by_s1_prompt = guard_s1;
        self.dual_guard_by_s2_prompt = guard_s2;
        Ok(())
    }
}
