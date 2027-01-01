use super::*;

mod repairs;
use repairs::*;

struct LiveMigCandidate {
    old_req_id: String,
    rest: String,
    canonical_id: String,
    row_model: String,
    created_at: i64,
    counters: (u32, u32, u32),
    old_dedup_sem: Option<String>,
    has_entry_flag: bool,
}
struct DedupMigCandidate {
    old_req_id: String,
    rest: String,
    canonical_id: String,
    stored_model: Option<String>,
    new_sem: String,
}

/// 在每会话首次进入 v3 编码协议时执行一次性、两阶段无顺序依赖的历史稳定主键与争议键迁移（Pass-17..Pass-23）。
pub(super) fn normalize_unescaped_colon_grok_stable_rows_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    file_path_str: &str,
) -> Result<(), AppError> {
    struct StationaryLiveOwner {
        old_req_id: String,
        row_model: String,
        created_at: i64,
        counters: (u32, u32, u32),
        effective_sem: String,
        needs_backfill: bool,
        has_entry_flag: bool,
    }
    struct StationaryDedupOwner {
        stored_model: String,
        effective_sem: String,
        orig_sem: String,
    }
    #[derive(Clone, Copy)]
    enum DestClaim {
        StationaryLive,
        StationaryDedup,
        RenamedLive(usize),
        RenamedDedup(usize),
    }

    let existing_marker: Option<String> = conn
        .prepare_cached(
            "SELECT semantic_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2",
        )?
        .query_row(
            rusqlite::params![GROK_STABLE_KEY_V2_MARKER_SOURCE, session_id],
            |r| r.get(0),
        )
        .ok();
    if existing_marker.as_deref() == Some(GROK_STABLE_KEY_MARKER_VERSION) {
        return Ok(());
    }
    let was_v2 = existing_marker.as_deref() == Some("v2");

    let sid_prefix = format!("grok_session:{session_id}:");
    let sid_upper = binary_prefix_upper_bound(&sid_prefix);
    let ambig_prefix = format!("grok_session_ambiguous:{session_id}:");
    let ambig_upper = binary_prefix_upper_bound(&ambig_prefix);

    let mut authoritative_id_map: HashMap<String, String> = HashMap::new();
    let mut dual_guards: Vec<(String, String, String)> = Vec::new();

    // Pass-22 P1 #1：结合旧版全键 `:fallback:` 谓词与行级账本溯源证据判定 `was_v2` 下的 `p~` 段：
    // - 若整键根本不命中旧版 `is_syntactic_generated_fallback_key`，旧 v2 绝不可能跳过，合法 `p~` 段必为已编码；
    // - 若整键命中旧版谓词（哪怕 `:fallback:<64-hex>:` 位于 `model` 内）且无 `grok_session_semantic:` / `prune_bound` 证据
    //   （如无账本存活旧行或剪枝回填的 `grok_session_model:`），必为被旧 v2 漏跳过的 pre-v2 字面量，执行重编码；
    // - 若同时命中旧版谓词且携带 `grok_session_semantic:` 证据，保留规范键原位并注册双解守卫以防异解双算或跨轮覆写。
    let mut classify_prompt_for_row =
        |old_req_id: &str, raw_prompt: &str, model: &str, sem_opt: Option<&str>| -> String {
            if !was_v2 || !is_valid_v2_p_tilde_encoded_segment(raw_prompt) {
                return encode_grok_stable_prompt_segment(raw_prompt);
            }
            let old_would_have_skipped =
                is_syntactic_generated_fallback_key(GROK_DATA_SOURCE, old_req_id);
            if !old_would_have_skipped {
                return raw_prompt.to_string();
            }
            let clean_sem = sem_opt.map(strip_dedup_counter_suffix);
            let has_ledger_semantic = clean_sem.is_some_and(|s| {
                s.starts_with("grok_session_semantic:")
                    || s.starts_with("grok_session_prune_bound:")
            });
            if !has_ledger_semantic {
                return encode_grok_stable_prompt_segment(raw_prompt);
            }
            let reencoded = encode_grok_stable_prompt_segment(raw_prompt);
            if reencoded != raw_prompt {
                let fp_stored = sem_opt
                    .and_then(extract_grok_semantic_base_fp)
                    .unwrap_or("")
                    .to_string();
                let dual_id = format!("{sid_prefix}{reencoded}:{model}");
                dual_guards.push((old_req_id.to_string(), fp_stored, dual_id));
            }
            raw_prompt.to_string()
        };

    type RawLiveMigRow = (String, String, i64, i64, i64, i64);
    let live_rows: Vec<RawLiveMigRow> = {
        let mut stmt = conn.prepare_cached(
            "SELECT request_id, model, created_at, input_tokens, output_tokens, cache_read_tokens
             FROM proxy_request_logs
             WHERE data_source = 'grok_session'
               AND request_id >= ?1
               AND request_id < ?2
             ORDER BY request_id",
        )?;
        let mapped = stmt
            .query_map(rusqlite::params![&sid_prefix, &sid_upper], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("扫描 Grok 待规范化存活稳定行失败: {e}")))?;
        mapped
    };
    let dedup_rows: Vec<(String, String, i64)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT d.request_id, d.semantic_id, d.has_entry_id
             FROM session_usage_dedup d
             WHERE d.data_source = 'grok_session'
               AND d.request_id >= ?1
               AND d.request_id < ?2
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.data_source = 'grok_session' AND l.request_id = d.request_id
               )
             ORDER BY d.request_id",
        )?;
        let mapped = stmt
            .query_map(rusqlite::params![&sid_prefix, &sid_upper], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("扫描 Grok 待规范化归档稳定账本失败: {e}")))?;
        mapped
    };

    let mut used_keys: HashSet<String> = {
        let mut s = HashSet::with_capacity(live_rows.len() + dedup_rows.len() + 8);
        for r in &live_rows {
            s.insert(r.0.clone());
        }
        for r in &dedup_rows {
            s.insert(r.0.clone());
        }
        let mut stmt = conn.prepare_cached(
            "SELECT request_id FROM proxy_request_logs
             WHERE data_source = 'grok_session' AND request_id >= ?1 AND request_id < ?2
             UNION
             SELECT request_id FROM session_usage_dedup
             WHERE data_source = 'grok_session' AND request_id >= ?1 AND request_id < ?2",
        )?;
        let existing_amb: Vec<String> = stmt
            .query_map(rusqlite::params![&ambig_prefix, &ambig_upper], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("扫描 Grok 既有隔离主键失败: {e}")))?;
        s.extend(existing_amb);
        s
    };
    fn alloc_unique_ambig_key(
        used_keys: &mut HashSet<String>,
        session_id: &str,
        rest: &str,
    ) -> String {
        let base = format!("grok_session_ambiguous:{session_id}:{rest}");
        if used_keys.insert(base.clone()) {
            return base;
        }
        let mut k = 1u32;
        loop {
            let cand = format!("{base}#conflict{k}");
            if used_keys.insert(cand.clone()) {
                return cand;
            }
            k = k.saturating_add(1);
        }
    }

    let mut stationary_live: HashMap<String, StationaryLiveOwner> = HashMap::new();
    let mut stationary_dedup: HashMap<String, StationaryDedupOwner> = HashMap::new();
    let mut dest_claims: HashMap<String, DestClaim> = HashMap::new();
    let mut pending_live: Vec<LiveMigCandidate> = Vec::new();
    let mut pending_dedup: Vec<DedupMigCandidate> = Vec::new();
    let mut dedup_sem_updates: Vec<(String, String)> = Vec::new();

    for (old_req_id, row_model, created_at, in_raw, out_raw, cr_raw) in live_rows {
        let old_dedup_info: Option<(String, i64)> = conn
            .prepare_cached(
                "SELECT semantic_id, has_entry_id FROM session_usage_dedup
                 WHERE data_source = 'grok_session' AND request_id = ?1",
            )?
            .query_row([&old_req_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .ok();
        let old_dedup_has_entry = old_dedup_info.as_ref().map(|(_, h)| *h);
        let old_dedup_sem = old_dedup_info.map(|(s, _)| s);
        if (old_dedup_has_entry != Some(1)
            && is_grok_generated_fallback_for_session_and_model(
                &old_req_id,
                session_id,
                &row_model,
            ))
            || (old_dedup_has_entry != Some(1)
                && is_genuine_grok_legacy_idx_key(&old_req_id, session_id, &row_model))
        {
            continue;
        }
        let Some(rest) = old_req_id.strip_prefix(&sid_prefix).map(str::to_string) else {
            continue;
        };
        let Some(raw_prompt) = rest.strip_suffix(&format!(":{row_model}")) else {
            continue;
        };
        if raw_prompt.is_empty() {
            continue;
        }
        let encoded_prompt = classify_prompt_for_row(
            &old_req_id,
            raw_prompt,
            &row_model,
            old_dedup_sem.as_deref(),
        );
        let canonical_id = format!("{sid_prefix}{encoded_prompt}:{row_model}");
        authoritative_id_map.insert(old_req_id.clone(), canonical_id.clone());
        let has_entry_flag = match old_dedup_has_entry {
            Some(h) => h != 0,
            None => row_model != "unknown",
        };
        let counters = (
            in_raw.max(0).min(u32::MAX as i64) as u32,
            out_raw.max(0).min(u32::MAX as i64) as u32,
            cr_raw.max(0).min(u32::MAX as i64) as u32,
        );
        if encoded_prompt == raw_prompt {
            let (effective_sem, needs_backfill) = match &old_dedup_sem {
                Some(s) if strip_dedup_counter_suffix(s) != old_req_id => (s.clone(), false),
                _ => (format!("grok_session_model:{row_model}"), true),
            };
            dest_claims.insert(old_req_id.clone(), DestClaim::StationaryLive);
            stationary_live.insert(
                old_req_id.clone(),
                StationaryLiveOwner {
                    old_req_id,
                    row_model,
                    created_at,
                    counters,
                    effective_sem,
                    needs_backfill,
                    has_entry_flag,
                },
            );
            continue;
        }
        pending_live.push(LiveMigCandidate {
            old_req_id,
            rest,
            canonical_id,
            row_model,
            created_at,
            counters,
            old_dedup_sem,
            has_entry_flag,
        });
    }

    let unit_sep = char::from(31u8);
    let fb_head = format!("grok_session:{session_id}:fallback:");
    for (old_req_id, raw_sem, has_entry_raw) in dedup_rows {
        let clean_sem = strip_dedup_counter_suffix(&raw_sem);
        if (has_entry_raw != 0
            && clean_sem != old_req_id
            && (clean_sem.starts_with("grok_session:")
                || clean_sem.starts_with("grok_session_ambiguous:")))
            || clean_sem.starts_with("grok_session_legacy:")
        {
            continue;
        }
        // Pass-20 P1 #2：将历史归档或剪枝回填留下的 `has_entry_id = 0` 会话级生成回退自指键规范化为
        // `grok_session_semantic:<fp>[#<rank>]:<model>`（并完整保留 `\x1f<in>:<out>:<cr>` 计数器后缀）！
        if has_entry_raw == 0 && clean_sem == old_req_id {
            if let Some(after_fb) = old_req_id.strip_prefix(&fb_head) {
                if let Some((fp_and_rank, model_part)) = after_fb.split_once(':') {
                    if !model_part.is_empty()
                        && split_optional_decimal_rank(fp_and_rank)
                            .is_some_and(|fp| is_lower_hex_of_len(fp, 64))
                    {
                        let norm_clean =
                            format!("grok_session_semantic:{fp_and_rank}:{model_part}");
                        let norm_sem = match raw_sem.split_once(unit_sep) {
                            Some((_, tail)) => format!("{norm_clean}{unit_sep}{tail}"),
                            None => norm_clean,
                        };
                        dedup_sem_updates.push((old_req_id, norm_sem));
                        continue;
                    }
                }
            }
        }
        let Some(rest) = old_req_id.strip_prefix(&sid_prefix).map(str::to_string) else {
            continue;
        };
        let resolved_pair: Option<(String, String)> = if clean_sem
            .starts_with("grok_session_semantic:")
            || clean_sem.starts_with("grok_session_prune_bound:")
            || clean_sem.starts_with("grok_session_model:")
        {
            extract_grok_owner_exact_model(&old_req_id, Some(&raw_sem)).and_then(|m| {
                if (has_entry_raw == 0
                    && is_grok_generated_fallback_for_session_and_model(&old_req_id, session_id, m))
                    || (has_entry_raw == 0
                        && is_genuine_grok_legacy_idx_key(&old_req_id, session_id, m))
                {
                    None
                } else {
                    rest.strip_suffix(&format!(":{m}"))
                        .filter(|p| !p.is_empty())
                        .map(|p| (p.to_string(), m.to_string()))
                }
            })
        } else if clean_sem == old_req_id {
            match rest.split_once(':') {
                Some((p, m)) if !p.is_empty() && !m.is_empty() && !m.contains(':') => {
                    if has_entry_raw == 0
                        && is_genuine_grok_legacy_idx_key(&old_req_id, session_id, m)
                    {
                        None
                    } else {
                        Some((p.to_string(), m.to_string()))
                    }
                }
                Some(_) => {
                    let ambig_id = alloc_unique_ambig_key(&mut used_keys, session_id, &rest);
                    let new_sem = match raw_sem.split_once(unit_sep) {
                        Some((_, tail)) => format!("{ambig_id}{unit_sep}{tail}"),
                        None => ambig_id.clone(),
                    };
                    pending_dedup.push(DedupMigCandidate {
                        old_req_id,
                        rest,
                        canonical_id: ambig_id,
                        stored_model: None,
                        new_sem,
                    });
                    continue;
                }
                None => None,
            }
        } else {
            None
        };

        let Some((raw_prompt, stored_model)) = resolved_pair else {
            continue;
        };
        let encoded_prompt =
            classify_prompt_for_row(&old_req_id, &raw_prompt, &stored_model, Some(&raw_sem));
        let canonical_id = format!("{sid_prefix}{encoded_prompt}:{stored_model}");
        authoritative_id_map.insert(old_req_id.clone(), canonical_id.clone());
        let new_sem = if clean_sem == old_req_id {
            match raw_sem.split_once(unit_sep) {
                Some((_, tail)) => format!("grok_session_model:{stored_model}{unit_sep}{tail}"),
                None => format!("grok_session_model:{stored_model}"),
            }
        } else {
            raw_sem.clone()
        };
        if encoded_prompt == raw_prompt {
            dest_claims.insert(old_req_id.clone(), DestClaim::StationaryDedup);
            stationary_dedup.insert(
                old_req_id,
                StationaryDedupOwner {
                    stored_model,
                    effective_sem: new_sem,
                    orig_sem: raw_sem,
                },
            );
            continue;
        }
        pending_dedup.push(DedupMigCandidate {
            old_req_id,
            rest,
            canonical_id,
            stored_model: Some(stored_model),
            new_sem,
        });
    }

    // Pass-22 P1 #2：在暂存重命名之前检查完整目的地占用集（含静止存活/归档所有者及同目标重命名候选）：
    // - 可证重复所有者合并至唯一规范键（保留关联别名且消除双算 / 防止二次计入 rollup）；
    // - 不可证冲突隔离至唯一 `grok_session_ambiguous:` 主键并记录会话级冲突告警，绝不撞唯一约束或阻塞无关新事件。
    let mut live_renames: Vec<LiveMigCandidate> = Vec::new();
    let mut dedup_renames: Vec<DedupMigCandidate> = Vec::new();
    let mut duplicate_live_drops: Vec<(String, String)> = Vec::new();
    let mut duplicate_dedup_drops: Vec<(String, String)> = Vec::new();
    let mut rollup_halve_repairs: Vec<RollupHalveRepair> = Vec::new();
    let mut unresolved_mig_conflicts: Vec<String> = Vec::new();

    for mut cand in pending_live {
        let cand_sem_effective = match &cand.old_dedup_sem {
            Some(s) if strip_dedup_counter_suffix(s) != cand.old_req_id => s.clone(),
            _ => format!("grok_session_model:{}", cand.row_model),
        };
        match dest_claims.get(&cand.canonical_id) {
            None => {
                used_keys.insert(cand.canonical_id.clone());
                let idx = live_renames.len();
                dest_claims.insert(cand.canonical_id.clone(), DestClaim::RenamedLive(idx));
                live_renames.push(cand);
            }
            Some(DestClaim::StationaryLive) => {
                let st = stationary_live
                    .get_mut(&cand.canonical_id)
                    .expect("stationary live owner present");
                if st.row_model == cand.row_model
                    && st.created_at == cand.created_at
                    && st.counters == cand.counters
                {
                    let merged =
                        merge_preferred_grok_dedup_semantic(&st.effective_sem, &cand_sem_effective);
                    if merged != st.effective_sem {
                        st.effective_sem = merged;
                        st.needs_backfill = true;
                    }
                    duplicate_live_drops.push((cand.old_req_id, cand.canonical_id));
                } else {
                    let iso = alloc_unique_ambig_key(&mut used_keys, session_id, &cand.rest);
                    authoritative_id_map.remove(&cand.old_req_id);
                    unresolved_mig_conflicts.push(cand.old_req_id.clone());
                    cand.canonical_id = iso;
                    live_renames.push(cand);
                }
            }
            Some(&DestClaim::RenamedLive(r_idx)) => {
                let same = {
                    let prev = &live_renames[r_idx];
                    prev.row_model == cand.row_model
                        && prev.created_at == cand.created_at
                        && prev.counters == cand.counters
                };
                if same {
                    let prev = &mut live_renames[r_idx];
                    let prev_eff = match &prev.old_dedup_sem {
                        Some(s) if strip_dedup_counter_suffix(s) != prev.old_req_id => s.clone(),
                        _ => format!("grok_session_model:{}", prev.row_model),
                    };
                    prev.old_dedup_sem = Some(merge_preferred_grok_dedup_semantic(
                        &prev_eff,
                        &cand_sem_effective,
                    ));
                    duplicate_live_drops.push((cand.old_req_id, cand.canonical_id));
                } else {
                    let iso = alloc_unique_ambig_key(&mut used_keys, session_id, &cand.rest);
                    authoritative_id_map.remove(&cand.old_req_id);
                    unresolved_mig_conflicts.push(cand.old_req_id.clone());
                    cand.canonical_id = iso;
                    live_renames.push(cand);
                }
            }
            Some(DestClaim::StationaryDedup) => {
                let st = stationary_dedup
                    .get_mut(&cand.canonical_id)
                    .expect("stationary dedup owner present");
                if st.stored_model == cand.row_model
                    && parse_dedup_counters(&st.effective_sem) == Some(cand.counters)
                {
                    st.effective_sem =
                        merge_preferred_grok_dedup_semantic(&st.effective_sem, &cand_sem_effective);
                    duplicate_live_drops.push((cand.old_req_id, cand.canonical_id));
                } else {
                    let iso = alloc_unique_ambig_key(&mut used_keys, session_id, &cand.rest);
                    authoritative_id_map.remove(&cand.old_req_id);
                    unresolved_mig_conflicts.push(cand.old_req_id.clone());
                    cand.canonical_id = iso;
                    live_renames.push(cand);
                }
            }
            Some(&DestClaim::RenamedDedup(d_idx)) => {
                let same = {
                    let prev = &dedup_renames[d_idx];
                    prev.stored_model.as_deref() == Some(cand.row_model.as_str())
                        && parse_dedup_counters(&prev.new_sem) == Some(cand.counters)
                };
                if same {
                    let prev = &mut dedup_renames[d_idx];
                    prev.new_sem =
                        merge_preferred_grok_dedup_semantic(&prev.new_sem, &cand_sem_effective);
                    duplicate_live_drops.push((cand.old_req_id, cand.canonical_id));
                } else {
                    let iso = alloc_unique_ambig_key(&mut used_keys, session_id, &cand.rest);
                    authoritative_id_map.remove(&cand.old_req_id);
                    unresolved_mig_conflicts.push(cand.old_req_id.clone());
                    cand.canonical_id = iso;
                    live_renames.push(cand);
                }
            }
        }
    }

    for mut cand in pending_dedup {
        let Some(ref cand_model) = cand.stored_model else {
            let idx = dedup_renames.len();
            dest_claims.insert(cand.canonical_id.clone(), DestClaim::RenamedDedup(idx));
            dedup_renames.push(cand);
            continue;
        };
        let cand_counters = parse_dedup_counters(&cand.new_sem);
        match dest_claims.get(&cand.canonical_id).copied() {
            None => {
                used_keys.insert(cand.canonical_id.clone());
                let idx = dedup_renames.len();
                dest_claims.insert(cand.canonical_id.clone(), DestClaim::RenamedDedup(idx));
                dedup_renames.push(cand);
            }
            Some(DestClaim::StationaryDedup) => {
                let (st_matches_model, st_counters) = {
                    let st = stationary_dedup
                        .get(&cand.canonical_id)
                        .expect("stationary dedup owner present");
                    (
                        &st.stored_model == cand_model,
                        parse_dedup_counters(&st.effective_sem),
                    )
                };
                let disposition = if !st_matches_model {
                    PrunedDuplicateDisposition::PreserveConflict
                } else {
                    classify_pruned_duplicate_pair_on_conn(
                        conn,
                        cand_model,
                        &cand.old_req_id,
                        &cand.canonical_id,
                        cand_counters,
                        st_counters,
                    )?
                };
                match disposition {
                    PrunedDuplicateDisposition::MergeLedgerOnly => {
                        let st = stationary_dedup
                            .get_mut(&cand.canonical_id)
                            .expect("stationary dedup owner present");
                        st.effective_sem =
                            merge_preferred_grok_dedup_semantic(&st.effective_sem, &cand.new_sem);
                        duplicate_dedup_drops.push((cand.old_req_id, cand.canonical_id));
                    }
                    PrunedDuplicateDisposition::RepairSymmetricDouble(repair) => {
                        let st = stationary_dedup
                            .get_mut(&cand.canonical_id)
                            .expect("stationary dedup owner present");
                        st.effective_sem =
                            merge_preferred_grok_dedup_semantic(&st.effective_sem, &cand.new_sem);
                        rollup_halve_repairs.push(repair);
                        duplicate_dedup_drops.push((cand.old_req_id, cand.canonical_id));
                    }
                    PrunedDuplicateDisposition::PreserveConflict => {
                        let iso = alloc_unique_ambig_key(&mut used_keys, session_id, &cand.rest);
                        authoritative_id_map.remove(&cand.old_req_id);
                        unresolved_mig_conflicts.push(cand.old_req_id.clone());
                        cand.canonical_id = iso;
                        dedup_renames.push(cand);
                    }
                }
            }
            Some(DestClaim::RenamedDedup(d_idx)) => {
                let (prev_matches_model, prev_old_id, prev_counters) = {
                    let prev = &dedup_renames[d_idx];
                    (
                        prev.stored_model.as_deref() == Some(cand_model.as_str()),
                        prev.old_req_id.clone(),
                        parse_dedup_counters(&prev.new_sem),
                    )
                };
                let disposition = if !prev_matches_model {
                    PrunedDuplicateDisposition::PreserveConflict
                } else {
                    classify_pruned_duplicate_pair_on_conn(
                        conn,
                        cand_model,
                        &cand.old_req_id,
                        &prev_old_id,
                        cand_counters,
                        prev_counters,
                    )?
                };
                match disposition {
                    PrunedDuplicateDisposition::MergeLedgerOnly => {
                        let prev = &mut dedup_renames[d_idx];
                        prev.new_sem =
                            merge_preferred_grok_dedup_semantic(&prev.new_sem, &cand.new_sem);
                        duplicate_dedup_drops.push((cand.old_req_id, cand.canonical_id));
                    }
                    PrunedDuplicateDisposition::RepairSymmetricDouble(repair) => {
                        let prev = &mut dedup_renames[d_idx];
                        prev.new_sem =
                            merge_preferred_grok_dedup_semantic(&prev.new_sem, &cand.new_sem);
                        rollup_halve_repairs.push(repair);
                        duplicate_dedup_drops.push((cand.old_req_id, cand.canonical_id));
                    }
                    PrunedDuplicateDisposition::PreserveConflict => {
                        let iso = alloc_unique_ambig_key(&mut used_keys, session_id, &cand.rest);
                        authoritative_id_map.remove(&cand.old_req_id);
                        unresolved_mig_conflicts.push(cand.old_req_id.clone());
                        cand.canonical_id = iso;
                        dedup_renames.push(cand);
                    }
                }
            }
            Some(DestClaim::StationaryLive) => {
                let matches_live = stationary_live.get(&cand.canonical_id).is_some_and(|st| {
                    &st.row_model == cand_model && Some(st.counters) == cand_counters
                });
                if matches_live {
                    // 该请求已在 `usage_daily_rollups` 计入：淘汰静止存活重复副本，由归档身份接管规范键以防双算与二次剪枝！
                    let st = stationary_live
                        .remove(&cand.canonical_id)
                        .expect("stationary live owner removed");
                    cand.new_sem =
                        merge_preferred_grok_dedup_semantic(&cand.new_sem, &st.effective_sem);
                    duplicate_live_drops.push((st.old_req_id, cand.canonical_id.clone()));
                    let idx = dedup_renames.len();
                    dest_claims.insert(cand.canonical_id.clone(), DestClaim::RenamedDedup(idx));
                    dedup_renames.push(cand);
                } else {
                    let iso = alloc_unique_ambig_key(&mut used_keys, session_id, &cand.rest);
                    authoritative_id_map.remove(&cand.old_req_id);
                    unresolved_mig_conflicts.push(cand.old_req_id.clone());
                    cand.new_sem = match cand.new_sem.split_once(unit_sep) {
                        Some((_, tail)) => format!("{iso}{unit_sep}{tail}"),
                        None => iso.clone(),
                    };
                    cand.canonical_id = iso;
                    dedup_renames.push(cand);
                }
            }
            Some(DestClaim::RenamedLive(r_idx)) => {
                let matches_live = &live_renames[r_idx].row_model == cand_model
                    && Some(live_renames[r_idx].counters) == cand_counters;
                if matches_live {
                    // 同样：已归档身份优先接管规范键，淘汰尚未归档的重复存活候选！
                    let prev_live = &live_renames[r_idx];
                    let prev_eff = match &prev_live.old_dedup_sem {
                        Some(s) if strip_dedup_counter_suffix(s) != prev_live.old_req_id => {
                            s.clone()
                        }
                        _ => format!("grok_session_model:{}", prev_live.row_model),
                    };
                    cand.new_sem = merge_preferred_grok_dedup_semantic(&cand.new_sem, &prev_eff);
                    duplicate_live_drops
                        .push((prev_live.old_req_id.clone(), cand.canonical_id.clone()));
                    // 将 `live_renames[r_idx]` 标记为空置跳过（置空 old_req_id）并由 `dedup_renames` 接管目的地
                    live_renames[r_idx].old_req_id.clear();
                    let idx = dedup_renames.len();
                    dest_claims.insert(cand.canonical_id.clone(), DestClaim::RenamedDedup(idx));
                    dedup_renames.push(cand);
                } else {
                    let iso = alloc_unique_ambig_key(&mut used_keys, session_id, &cand.rest);
                    authoritative_id_map.remove(&cand.old_req_id);
                    unresolved_mig_conflicts.push(cand.old_req_id.clone());
                    cand.new_sem = match cand.new_sem.split_once(unit_sep) {
                        Some((_, tail)) => format!("{iso}{unit_sep}{tail}"),
                        None => iso.clone(),
                    };
                    cand.canonical_id = iso;
                    dedup_renames.push(cand);
                }
            }
        }
    }
    live_renames.retain(|c| !c.old_req_id.is_empty());

    for (req_id, st) in &stationary_dedup {
        if st.effective_sem != st.orig_sem {
            dedup_sem_updates.push((req_id.clone(), st.effective_sem.clone()));
        }
    }
    let mut live_sem_backfills: Vec<(String, String, bool)> = Vec::new();
    for (req_id, st) in &stationary_live {
        if st.needs_backfill {
            live_sem_backfills.push((req_id.clone(), st.effective_sem.clone(), st.has_entry_flag));
        }
    }

    apply_key_changes(
        conn,
        session_id,
        KeyChanges {
            rollup_halve_repairs,
            duplicate_live_drops,
            duplicate_dedup_drops,
            live_renames,
            dedup_renames,
            dedup_sem_updates,
            live_sem_backfills,
        },
    )?;

    if !unresolved_mig_conflicts.is_empty() {
        let conflict_meta = format!("{session_id}\n{file_path_str}");
        for conflict_old_id in &unresolved_mig_conflicts {
            let conflict_key = format!("mig_conflict:{session_id}:{conflict_old_id}");
            conn.execute(
                "INSERT OR REPLACE INTO session_usage_dedup
                     (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, ?3, 1)",
                rusqlite::params![GROK_AMBIGUITY_SOURCE, &conflict_key, &conflict_meta],
            )
            .map_err(|e| AppError::Database(format!("记录 Grok 迁移主键冲突告警失败: {e}")))?;
        }
    }

    for (s1_id, fp_stored, s2_id) in &dual_guards {
        if dest_claims.contains_key(s1_id) {
            let meta = format!("{fp_stored}\n{s2_id}");
            conn.execute(
                "INSERT OR REPLACE INTO session_usage_dedup
                     (data_source, request_id, semantic_id, has_entry_id)
                 VALUES (?1, ?2, ?3, 1)",
                rusqlite::params![GROK_V2_DUAL_GUARD_SOURCE, s1_id, &meta],
            )
            .map_err(|e| AppError::Database(format!("记录 Grok v2 双解守卫失败: {e}")))?;
        }
    }

    migrate_disputed_keys(conn, session_id, &sid_prefix, was_v2, &authoritative_id_map)?;

    conn.execute(
        "INSERT OR REPLACE INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, 1)",
        rusqlite::params![
            GROK_STABLE_KEY_V2_MARKER_SOURCE,
            session_id,
            GROK_STABLE_KEY_MARKER_VERSION
        ],
    )
    .map_err(|e| AppError::Database(format!("记录 Grok 稳定键编码迁移完成标记失败: {e}")))?;
    Ok(())
}
