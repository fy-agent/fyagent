use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn record_grok_xtime_provisional_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    enc_prompt: &str,
    source_fp: &str,
    obs_fp: &str,
    orig_unk_sem: &str,
    orig_linked_aliases: &[String],
    provisional_models: &[String],
) -> Result<(), AppError> {
    if source_fp.is_empty() || source_fp == obs_fp {
        return Ok(());
    }
    let key = format!("xtime:{session_id}:{enc_prompt}");
    let payload = serde_json::json!({
        "source_fp": source_fp,
        "obs_fp": obs_fp,
        "orig_unk_sem": orig_unk_sem,
        "orig_aliases": orig_linked_aliases,
        "models": provisional_models,
    })
    .to_string();
    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, 1)",
    )
    .and_then(|mut s| {
        s.execute(rusqlite::params![
            GROK_ARCHIVED_UNK_COVERED_SOURCE,
            &key,
            &payload
        ])
    })
    .map_err(|e| AppError::Database(format!("记录 Grok 跨时刻临时归属溯源失败: {e}")))?;
    Ok(())
}

pub(super) fn maybe_revert_grok_xtime_provisional_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    enc_prompt: &str,
    present_real_fps: &HashSet<String>,
) -> Result<(), AppError> {
    let key = format!("xtime:{session_id}:{enc_prompt}");
    let Some(raw) = lookup_grok_archived_unk_covered_raw_on_conn(conn, &key)? else {
        return Ok(());
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(());
    };
    let Some(source_fp) = val.get("source_fp").and_then(|v| v.as_str()) else {
        return Ok(());
    };
    let Some(obs_fp) = val.get("obs_fp").and_then(|v| v.as_str()) else {
        return Ok(());
    };
    let Some(orig_unk_sem) = val.get("orig_unk_sem").and_then(|v| v.as_str()) else {
        return Ok(());
    };
    if source_fp == obs_fp || !present_real_fps.contains(source_fp) {
        return Ok(());
    }
    let exact_unk_id = format!("grok_session:{session_id}:{enc_prompt}:unknown");
    let models: Vec<String> = val
        .get("models")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let orig_aliases: Vec<String> = val
        .get("orig_aliases")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let orig_alias_set: HashSet<&str> = orig_aliases.iter().map(String::as_str).collect();

    for m in &models {
        let prov_req_id = format!("grok_session:{session_id}:{enc_prompt}:{m}");
        let is_live: bool = conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = ?1)")
            .and_then(|mut s| s.query_row([&prov_req_id], |r| r.get(0)))
            .map_err(|e| AppError::Database(format!("检查 Grok 临时归属存活行失败: {e}")))?;
        for alias in list_linked_dedup_aliases_on_conn(conn, GROK_DATA_SOURCE, &prov_req_id)? {
            if alias == exact_unk_id {
                continue;
            }
            if orig_alias_set.contains(alias.as_str()) {
                conn.execute(
                    "UPDATE session_usage_dedup SET semantic_id = ?1, has_entry_id = 1
                     WHERE data_source = ?2 AND request_id = ?3",
                    rusqlite::params![&exact_unk_id, GROK_DATA_SOURCE, &alias],
                )?;
            } else {
                conn.execute(
                    "DELETE FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
                    rusqlite::params![GROK_DATA_SOURCE, &alias],
                )?;
            }
        }
        if !is_live {
            conn.execute(
                "DELETE FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
                rusqlite::params![GROK_DATA_SOURCE, &prov_req_id],
            )?;
        }
    }
    conn.execute(
        "INSERT OR REPLACE INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, 1)",
        rusqlite::params![GROK_DATA_SOURCE, &exact_unk_id, orig_unk_sem],
    )?;
    let obs_fp_key = grok_stable_covered_fp_key(session_id, enc_prompt, obs_fp);
    let obs_child_prefix = format!("child:{obs_fp_key}\n");
    let obs_child_upper = binary_prefix_upper_bound(&obs_child_prefix);
    conn.execute(
        "DELETE FROM session_usage_dedup
         WHERE data_source = ?1
           AND (request_id = ?2 OR (request_id >= ?3 AND request_id < ?4))",
        rusqlite::params![
            GROK_ARCHIVED_UNK_COVERED_SOURCE,
            &obs_fp_key,
            &obs_child_prefix,
            &obs_child_upper
        ],
    )?;
    let prompt_key = format!("grok_session:{session_id}:{enc_prompt}");
    if lookup_grok_archived_unk_covered_raw_on_conn(conn, &prompt_key)?
        .is_some_and(|r| decode_grok_archived_unk_covered_value(&r).0 == obs_fp)
    {
        let p_child_prefix = format!("child:{prompt_key}\n");
        let p_child_upper = binary_prefix_upper_bound(&p_child_prefix);
        conn.execute(
            "DELETE FROM session_usage_dedup
             WHERE data_source = ?1
               AND (request_id = ?2
                    OR (request_id >= ?3 AND request_id < ?4
                        AND instr(substr(request_id, ?5), char(10)) = 0))",
            rusqlite::params![
                GROK_ARCHIVED_UNK_COVERED_SOURCE,
                &prompt_key,
                &p_child_prefix,
                &p_child_upper,
                (p_child_prefix.len() + 1) as i64
            ],
        )?;
    }
    let obs_lineage_key = format!("grok_session:{session_id}:{enc_prompt}\n{obs_fp}");
    conn.execute(
        "DELETE FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
        rusqlite::params![GROK_FALLBACK_LINEAGE_SOURCE, &obs_lineage_key],
    )?;
    for alias in &orig_aliases {
        if let Some((orig_slot, _)) = extract_grok_fallback_turn_slot(session_id, alias, source_fp)
        {
            let s_child_prefix = format!("child:{orig_slot}\n");
            let s_child_upper = binary_prefix_upper_bound(&s_child_prefix);
            conn.execute(
                "DELETE FROM session_usage_dedup
                 WHERE data_source = ?1
                   AND (request_id = ?2 OR (request_id >= ?3 AND request_id < ?4))",
                rusqlite::params![
                    GROK_ARCHIVED_UNK_COVERED_SOURCE,
                    &orig_slot,
                    &s_child_prefix,
                    &s_child_upper
                ],
            )?;
            let sp_obs_key = format!("slot_prompt:{orig_slot}\n{enc_prompt}\n{obs_fp}");
            conn.execute(
                "DELETE FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
                rusqlite::params![GROK_FALLBACK_LINEAGE_SOURCE, &sp_obs_key],
            )?;
        }
    }
    conn.execute(
        "DELETE FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
        rusqlite::params![GROK_ARCHIVED_UNK_COVERED_SOURCE, &key],
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn transfer_grok_turn_provenance_on_promotion_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    base_fp: &str,
    old_id: &str,
    rev_fb_alias_opt: Option<&str>,
    stable_id: &str,
    promoted_model: &str,
    promoted_counters: (u32, u32, u32),
    transferred_pairs: &mut HashSet<(String, String)>,
) -> Result<(), AppError> {
    let sid_prefix = format!("grok_session:{session_id}:");
    let Some((enc_p, _)) = stable_id
        .strip_prefix(&sid_prefix)
        .and_then(|r| r.split_once(':'))
    else {
        return Ok(());
    };
    if enc_p.is_empty() || enc_p.starts_with("fallback:") {
        return Ok(());
    }
    let slot_opt = extract_grok_fallback_turn_slot(session_id, old_id, base_fp).map(|(s, _)| s);
    let old_cov = lookup_grok_archived_unk_covered_raw_on_conn(conn, old_id)?;
    let slot_cov = match slot_opt.as_deref() {
        Some(slot) => lookup_grok_archived_unk_covered_raw_on_conn(conn, slot)?,
        None => None,
    };
    let merged_cov = match (&old_cov, &slot_cov) {
        (Some(a), Some(b)) => {
            let (afp, ab) = decode_grok_archived_unk_covered_value(a);
            let (_bfp, bb) = decode_grok_archived_unk_covered_value(b);
            Some((afp.to_string(), ab.or(bb)))
        }
        (Some(a), None) | (None, Some(a)) => {
            let (afp, ab) = decode_grok_archived_unk_covered_value(a);
            Some((afp.to_string(), ab))
        }
        (None, None) => None,
    };
    if let Some((cov_fp, cov_budget)) = merged_cov {
        let stable_cov_key = grok_stable_covered_fp_key(session_id, enc_p, &cov_fp);
        let group_pair_key = (
            slot_opt.clone().unwrap_or_else(|| old_id.to_string()),
            stable_cov_key.clone(),
        );
        let first_in_group = transferred_pairs.insert(group_pair_key);
        if first_in_group {
            let _ = record_grok_stable_archived_unk_covered_on_conn(
                conn, session_id, enc_p, &cov_fp, cov_budget, true,
            )?;
        }
        if promoted_model != "unknown" {
            let is_member = old_cov.is_some()
                || match slot_opt.as_deref() {
                    Some(slot) => {
                        has_grok_archived_unk_child_on_conn(conn, slot, old_id)?
                            || cov_budget.is_none()
                    }
                    None => false,
                };
            if is_member {
                if let Ok(existing_sem) = conn
                    .prepare_cached(
                        "SELECT semantic_id FROM session_usage_dedup
                         WHERE data_source = ?1 AND request_id = ?2 AND has_entry_id != 0",
                    )?
                    .query_row(rusqlite::params![GROK_DATA_SOURCE, stable_id], |r| {
                        r.get::<_, String>(0)
                    })
                {
                    let refreshed_sem = format!(
                        "{}\x1f{}:{}:{}",
                        strip_dedup_counter_suffix(&existing_sem),
                        promoted_counters.0,
                        promoted_counters.1,
                        promoted_counters.2
                    );
                    record_session_usage_dedup_on_conn(
                        conn,
                        GROK_DATA_SOURCE,
                        stable_id,
                        &refreshed_sem,
                        true,
                    )?;
                }
                record_grok_archived_unk_child_on_conn(
                    conn,
                    &stable_cov_key,
                    stable_id,
                    promoted_counters,
                    true,
                )?;
                if let Some(ref slot) = slot_opt {
                    record_grok_archived_unk_child_on_conn(
                        conn,
                        slot,
                        old_id,
                        promoted_counters,
                        true,
                    )?;
                }
            }
            if first_in_group {
                if let Some(ref slot) = slot_opt {
                    let slot_children = list_grok_archived_unk_children_on_conn(conn, slot)?;
                    let slot_model_prefix = format!("{slot}:");
                    for (slot_child_id, sc_counters) in slot_children {
                        if slot_child_id == old_id {
                            continue;
                        }
                        if let Some(other_m) = slot_child_id.strip_prefix(&slot_model_prefix) {
                            if !other_m.is_empty() && other_m != "unknown" {
                                let stable_sib_id =
                                    format!("grok_session:{session_id}:{enc_p}:{other_m}");
                                record_grok_archived_unk_child_on_conn(
                                    conn,
                                    &stable_cov_key,
                                    &stable_sib_id,
                                    sc_counters,
                                    false,
                                )?;
                            }
                        }
                    }
                }
            }
        }
    }
    let lineage_src = rev_fb_alias_opt.unwrap_or(old_id);
    let _ =
        record_grok_turn_fallback_lineage_on_conn(conn, session_id, base_fp, enc_p, lineage_src)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn ensure_grok_reverse_fallback_alias_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    base_fp: &str,
    encoded_prompt: &str,
    model: &str,
    request_id: &str,
    enriched_sem: &str,
    force_if_unlinked: bool,
    retired_occupied_ids: &mut HashSet<String>,
    claimed_dedup_ids: &mut HashSet<String>,
    claimed_live_fallback_ids: &HashSet<String>,
    reserved_pending_ids: &HashSet<String>,
) -> Result<(), AppError> {
    if model == "unknown" || encoded_prompt.is_empty() {
        return Ok(());
    }
    let linked_aliases = list_linked_dedup_aliases_on_conn(conn, GROK_DATA_SOURCE, request_id)?;
    let rank0_fb = format!("grok_session:{session_id}:fallback:{base_fp}:{model}");
    let rank0_unk_fb = format!("grok_session:{session_id}:fallback:{base_fp}:unknown");
    let ranked_fb_prefix = format!("grok_session:{session_id}:fallback:{base_fp}#");
    let model_suffix = format!(":{model}");
    let has_canonical_group_alias = linked_aliases.iter().any(|a| {
        a == &rank0_fb
            || a == &rank0_unk_fb
            || matches_ranked_dedup_key(a, &ranked_fb_prefix, &[model_suffix.as_str(), ":unknown"])
    });
    if has_canonical_group_alias {
        return Ok(());
    }
    let lineage_slot = lookup_grok_turn_fallback_lineage_slot_on_conn(
        conn,
        session_id,
        base_fp,
        encoded_prompt,
        model,
    )?;
    let has_legacy_idx_alias = linked_aliases
        .iter()
        .any(|a| is_any_genuine_grok_legacy_idx_key(a, session_id));
    if !force_if_unlinked && !has_legacy_idx_alias && lineage_slot.is_none() {
        return Ok(());
    }
    let existing_owner_sem: Option<String> = conn
        .prepare_cached(
            "SELECT semantic_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2 AND has_entry_id != 0",
        )?
        .query_row(rusqlite::params![GROK_DATA_SOURCE, request_id], |r| {
            r.get(0)
        })
        .ok();
    let preserved_sem = match existing_owner_sem.as_deref() {
        Some(ex) if strip_dedup_counter_suffix(ex).starts_with("grok_session_model:") => {
            if let Some((_, counters_part)) = enriched_sem.split_once('\x1f') {
                format!("{}\x1f{counters_part}", strip_dedup_counter_suffix(ex))
            } else {
                ex.to_string()
            }
        }
        _ => enriched_sem.to_string(),
    };
    let mut chosen_alias: Option<String> = None;
    if let Some(ref slot) = lineage_slot {
        let preferred = format!("{slot}:{model}");
        let in_mem = retired_occupied_ids.contains(&preferred)
            || claimed_dedup_ids.contains(&preferred)
            || claimed_live_fallback_ids.contains(&preferred)
            || reserved_pending_ids.contains(&preferred);
        if !in_mem {
            let taken_in_db: bool = conn
                .prepare_cached(
                    "SELECT EXISTS(
                         SELECT 1 FROM proxy_request_logs WHERE request_id = ?1
                     ) OR EXISTS(
                         SELECT 1 FROM session_usage_dedup
                         WHERE data_source = ?2 AND request_id = ?1
                     )",
                )
                .and_then(|mut s| {
                    s.query_row(rusqlite::params![&preferred, GROK_DATA_SOURCE], |r| {
                        r.get(0)
                    })
                })
                .map_err(|e| AppError::Database(format!("预检 Grok 血统回退别名占用失败: {e}")))?;
            if !taken_in_db {
                chosen_alias = Some(preferred);
            }
        }
    }
    let fb_alias = match chosen_alias {
        Some(a) => a,
        None => allocate_free_fallback_alias_on_conn(
            conn,
            GROK_DATA_SOURCE,
            &rank0_fb,
            |r| format!("grok_session:{session_id}:fallback:{base_fp}#{r}:{model}"),
            &[
                retired_occupied_ids,
                claimed_dedup_ids,
                claimed_live_fallback_ids,
                reserved_pending_ids,
            ],
        )?,
    };
    link_migrated_dedup_alias_on_conn(
        conn,
        GROK_DATA_SOURCE,
        &fb_alias,
        request_id,
        &preserved_sem,
        true,
    )?;
    claimed_dedup_ids.insert(fb_alias.clone());
    retired_occupied_ids.insert(fb_alias);
    Ok(())
}

/// 针对位置型 `fallback:{fp}` 键检查是否存在**尚未被本轮兄弟事件认领**的真实模型行（Pass-9 P1 #6 & Pass-13 P1 #4）。
pub(super) fn has_any_unclaimed_real_model_for_turn_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    turn_key: &str,
    claimed_live_fallback_ids: &HashSet<String>,
    claimed_dedup_ids: &HashSet<String>,
) -> Result<bool, AppError> {
    let prefix = format!("grok_session:{session_id}:{turn_key}:");
    let upper = binary_prefix_upper_bound(&prefix);
    {
        let mut stmt = conn.prepare_cached(
            "SELECT request_id FROM proxy_request_logs
             WHERE data_source = 'grok_session'
               AND request_id >= ?1
               AND request_id < ?2
               AND +model != 'unknown'
               AND request_id = ?1 || model",
        )?;
        let mut rows = stmt
            .query(rusqlite::params![&prefix, &upper])
            .map_err(|e| AppError::Database(format!("查询 Grok 未认领同轮存活模型行失败: {e}")))?;
        while let Some(r) = rows
            .next()
            .map_err(|e| AppError::Database(format!("遍历 Grok 未认领同轮存活模型行失败: {e}")))?
        {
            let id: String = r.get(0)?;
            if !claimed_live_fallback_ids.contains(&id) && !claimed_dedup_ids.contains(&id) {
                return Ok(true);
            }
        }
    }

    let mut stmt = conn.prepare_cached(
        "SELECT d.request_id, d.semantic_id FROM session_usage_dedup d
         WHERE d.data_source = ?1
           AND d.request_id >= ?2
           AND d.request_id < ?3
           AND NOT EXISTS (
               SELECT 1 FROM proxy_request_logs l
               WHERE l.request_id = d.request_id
           )",
    )?;
    let mut rows = stmt
        .query(rusqlite::params![GROK_DATA_SOURCE, &prefix, &upper])
        .map_err(|e| AppError::Database(format!("查询 Grok 未认领同轮归档账本失败: {e}")))?;
    while let Some(r) = rows
        .next()
        .map_err(|e| AppError::Database(format!("遍历 Grok 未认领同轮归档账本失败: {e}")))?
    {
        let req_id: String = r.get(0)?;
        let sem_id: String = r.get(1)?;
        if !claimed_dedup_ids.contains(&req_id)
            && extract_exact_grok_dedup_model(&req_id, &sem_id, &prefix)
                .is_some_and(|m| m != "unknown")
        {
            return Ok(true);
        }
    }
    Ok(false)
}
