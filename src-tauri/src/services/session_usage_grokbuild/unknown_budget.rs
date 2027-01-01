use super::*;

fn encode_grok_archived_unk_covered_value(
    base_fp: &str,
    budget: Option<(u32, u32, u32)>,
) -> String {
    match budget {
        Some((uin, uout, ucr)) => format!("{base_fp}\x1f{uin}:{uout}:{ucr}"),
        None => base_fp.to_string(),
    }
}

pub(super) fn decode_grok_archived_unk_covered_value(raw: &str) -> (&str, Option<(u32, u32, u32)>) {
    (strip_dedup_counter_suffix(raw), parse_dedup_counters(raw))
}

pub(super) enum UnknownBudgetAllocation {
    CoverSubset(Vec<usize>),
    Indeterminate { disputed_wids: Vec<usize> },
}

pub(super) fn allocate_against_unknown_budget(
    budget: Option<(u32, u32, u32)>,
    retained_sum: (u64, u64, u64),
    has_retained_children: bool,
    candidate_wids: &[usize],
    allow_singleton_counter_correction: bool,
    item_counters: impl Fn(usize) -> (u32, u32, u32),
) -> UnknownBudgetAllocation {
    if candidate_wids.is_empty() {
        return UnknownBudgetAllocation::CoverSubset(Vec::new());
    }
    let Some((b_in, b_out, b_cr)) = budget else {
        return UnknownBudgetAllocation::CoverSubset(candidate_wids.to_vec());
    };
    if allow_singleton_counter_correction && !has_retained_children && candidate_wids.len() == 1 {
        return UnknownBudgetAllocation::CoverSubset(candidate_wids.to_vec());
    }
    let (b_in64, b_out64, b_cr64) = (u64::from(b_in), u64::from(b_out), u64::from(b_cr));
    let mut cand_sum = (0u64, 0u64, 0u64);
    let mut zero_wids: Vec<usize> = Vec::new();
    let mut pos_wids: Vec<(usize, (u64, u64, u64))> = Vec::with_capacity(candidate_wids.len());
    for &wid in candidate_wids {
        let (cin, cout, ccr) = item_counters(wid);
        let c64 = (u64::from(cin), u64::from(cout), u64::from(ccr));
        cand_sum.0 = cand_sum.0.saturating_add(c64.0);
        cand_sum.1 = cand_sum.1.saturating_add(c64.1);
        cand_sum.2 = cand_sum.2.saturating_add(c64.2);
        if c64 == (0, 0, 0) {
            zero_wids.push(wid);
        } else {
            pos_wids.push((wid, c64));
        }
    }
    if retained_sum.0.saturating_add(cand_sum.0) <= b_in64
        && retained_sum.1.saturating_add(cand_sum.1) <= b_out64
        && retained_sum.2.saturating_add(cand_sum.2) <= b_cr64
    {
        return UnknownBudgetAllocation::CoverSubset(candidate_wids.to_vec());
    }
    if (retained_sum.0 >= b_in64 && retained_sum.1 >= b_out64 && retained_sum.2 >= b_cr64)
        || retained_sum.0 > b_in64
        || retained_sum.1 > b_out64
        || retained_sum.2 > b_cr64
    {
        return UnknownBudgetAllocation::CoverSubset(zero_wids);
    }
    let rem = (
        b_in64 - retained_sum.0,
        b_out64 - retained_sum.1,
        b_cr64 - retained_sum.2,
    );
    // Pass-30 P2 #11：在应用 20 模型搜索复杂度上限前先剔除单条计数即超过剩余预算 `rem` 的不可能候选（其必为净新模型），
    // 并将已知净新项与真正争夺剩余预算的可行争议项严格分离！
    let feasible_pos_wids: Vec<(usize, (u64, u64, u64))> = pos_wids
        .iter()
        .copied()
        .filter(|&(_, c)| c.0 <= rem.0 && c.1 <= rem.1 && c.2 <= rem.2)
        .collect();
    if feasible_pos_wids.is_empty() {
        if has_retained_children {
            return UnknownBudgetAllocation::CoverSubset(zero_wids);
        }
        return UnknownBudgetAllocation::Indeterminate {
            disputed_wids: pos_wids.iter().map(|&(w, _)| w).collect(),
        };
    }
    if feasible_pos_wids.len() > 20 {
        return UnknownBudgetAllocation::Indeterminate {
            disputed_wids: feasible_pos_wids.iter().map(|&(w, _)| w).collect(),
        };
    }

    fn dfs_exact_subsets(
        idx: usize,
        items: &[(usize, (u64, u64, u64))],
        target: (u64, u64, u64),
        acc: (u64, u64, u64),
        cur: &mut Vec<usize>,
        found: &mut Vec<Vec<usize>>,
    ) {
        if found.len() >= 2 {
            return;
        }
        if acc == target && !cur.is_empty() {
            found.push(cur.clone());
            return;
        }
        if idx >= items.len() || acc.0 > target.0 || acc.1 > target.1 || acc.2 > target.2 {
            return;
        }
        let (wid, c) = items[idx];
        cur.push(wid);
        dfs_exact_subsets(
            idx + 1,
            items,
            target,
            (
                acc.0.saturating_add(c.0),
                acc.1.saturating_add(c.1),
                acc.2.saturating_add(c.2),
            ),
            cur,
            found,
        );
        cur.pop();
        if found.len() < 2 {
            dfs_exact_subsets(idx + 1, items, target, acc, cur, found);
        }
    }

    let mut cur = Vec::new();
    let mut found: Vec<Vec<usize>> = Vec::new();
    dfs_exact_subsets(0, &feasible_pos_wids, rem, (0, 0, 0), &mut cur, &mut found);
    if found.len() == 1 {
        let mut chosen = zero_wids;
        chosen.extend(found.into_iter().next().unwrap_or_default());
        UnknownBudgetAllocation::CoverSubset(chosen)
    } else {
        // Pass-31 P2 #14：即便可行候选子集非唯一（`found.len() >= 2`）或可行候选子集均无法精确凑出剩余预算（`found.is_empty()`），
        // 单条即超过 `rem` 的不可能模型也必为净新模型，绝不卷入争议集合！
        UnknownBudgetAllocation::Indeterminate {
            disputed_wids: feasible_pos_wids.iter().map(|&(w, _)| w).collect(),
        }
    }
}

pub(super) fn extract_archived_unknown_budget_on_conn(
    conn: &rusqlite::Connection,
    old_unk_id: &str,
) -> Result<Option<(u32, u32, u32)>, AppError> {
    let raw_sem: Option<String> = conn
        .prepare_cached(
            "SELECT semantic_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2",
        )?
        .query_row(rusqlite::params![GROK_DATA_SOURCE, old_unk_id], |r| {
            r.get(0)
        })
        .ok();
    let Some(sem) = raw_sem else {
        return Ok(None);
    };
    if let Some(c) = parse_dedup_counters(&sem) {
        return Ok(Some(c));
    }
    if let Some(rest) = sem.strip_prefix("grok_session_legacy:") {
        if let Some((before_rank, rank_digits)) = rest.rsplit_once(":rank") {
            if !rank_digits.is_empty() && rank_digits.bytes().all(|b| b.is_ascii_digit()) {
                let mut rs = before_rank.rsplitn(4, ':');
                if let (Some(cr_s), Some(out_s), Some(in_s), Some(_)) =
                    (rs.next(), rs.next(), rs.next(), rs.next())
                {
                    if let (Ok(cin), Ok(cout), Ok(ccr)) = (
                        in_s.parse::<u32>(),
                        out_s.parse::<u32>(),
                        cr_s.parse::<u32>(),
                    ) {
                        return Ok(Some((cin, cout, ccr)));
                    }
                }
            }
        }
    }
    Ok(None)
}

pub(super) fn extract_archived_unknown_auth_fp_on_conn(
    conn: &rusqlite::Connection,
    old_unk_id: &str,
) -> Result<Option<String>, AppError> {
    let raw_sem: Option<String> = conn
        .prepare_cached(
            "SELECT semantic_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2",
        )?
        .query_row(rusqlite::params![GROK_DATA_SOURCE, old_unk_id], |r| {
            r.get(0)
        })
        .ok();
    Ok(raw_sem
        .as_deref()
        .and_then(extract_grok_semantic_base_fp)
        .map(str::to_string))
}

pub(super) fn record_grok_archived_unk_covered_with_budget_on_conn(
    conn: &rusqlite::Connection,
    covered_key: &str,
    base_fp: &str,
    budget: Option<(u32, u32, u32)>,
    overwrite: bool,
) -> Result<(), AppError> {
    let effective_budget = match budget {
        Some(b) => Some(b),
        None => lookup_grok_archived_unk_covered_raw_on_conn(conn, covered_key)?.and_then(|ex| {
            let (ex_fp, ex_b) = decode_grok_archived_unk_covered_value(&ex);
            (ex_fp == base_fp).then_some(ex_b).flatten()
        }),
    };
    let should_overwrite = overwrite || effective_budget.is_some();
    let encoded_val = encode_grok_archived_unk_covered_value(base_fp, effective_budget);
    let sql = if should_overwrite {
        "INSERT OR REPLACE INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, 1)"
    } else {
        "INSERT OR IGNORE INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, 1)"
    };
    conn.prepare_cached(sql)
        .and_then(|mut s| {
            s.execute(rusqlite::params![
                GROK_ARCHIVED_UNK_COVERED_SOURCE,
                covered_key,
                &encoded_val
            ])
        })
        .map_err(|e| AppError::Database(format!("记录 Grok 归档 unknown 整轮覆盖溯源失败: {e}")))?;
    Ok(())
}

pub(super) fn record_grok_archived_unk_child_on_conn(
    conn: &rusqlite::Connection,
    origin_key: &str,
    child_req_id: &str,
    counters: (u32, u32, u32),
    overwrite: bool,
) -> Result<(), AppError> {
    let key = format!("child:{origin_key}\n{child_req_id}");
    let val = format!("{}:{}:{}", counters.0, counters.1, counters.2);
    let sql = if overwrite {
        "INSERT OR REPLACE INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, 1)"
    } else {
        "INSERT OR IGNORE INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, 1)"
    };
    conn.prepare_cached(sql)
        .and_then(|mut s| {
            s.execute(rusqlite::params![
                GROK_ARCHIVED_UNK_COVERED_SOURCE,
                &key,
                &val
            ])
        })
        .map_err(|e| AppError::Database(format!("记录 Grok 归档覆盖子模型份额失败: {e}")))?;
    Ok(())
}

pub(super) fn list_grok_archived_unk_children_on_conn(
    conn: &rusqlite::Connection,
    origin_key: &str,
) -> Result<HashMap<String, (u32, u32, u32)>, AppError> {
    let prefix = format!("child:{origin_key}\n");
    let upper = binary_prefix_upper_bound(&prefix);
    let mut stmt = conn.prepare_cached(
        "SELECT request_id, semantic_id FROM session_usage_dedup
         WHERE data_source = ?1 AND request_id >= ?2 AND request_id < ?3",
    )?;
    let rows = stmt
        .query_map(
            rusqlite::params![GROK_ARCHIVED_UNK_COVERED_SOURCE, &prefix, &upper],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| AppError::Database(format!("读取 Grok 归档覆盖子模型份额失败: {e}")))?;
    let mut out = HashMap::new();
    for (k, v) in rows {
        let Some(child_id) = k.strip_prefix(&prefix) else {
            continue;
        };
        // Pass-31 P2 #16：`child:grok_session:{sid}:{p}\n` 同时是新键 `child:grok_session:{sid}:{p}\n{fp}\n{req_id}` 的字节前缀，
        // 严格过滤掉仍包含 `\n` 的嵌套指纹子键，确保新旧命名空间绝不串读！
        if child_id.contains('\n') {
            continue;
        }
        let mut sp = v.split(':');
        if let (Some(cin), Some(cout), Some(ccr), None) = (
            sp.next().and_then(|s| s.parse::<u32>().ok()),
            sp.next().and_then(|s| s.parse::<u32>().ok()),
            sp.next().and_then(|s| s.parse::<u32>().ok()),
            sp.next(),
        ) {
            out.insert(child_id.to_string(), (cin, cout, ccr));
        }
    }
    Ok(out)
}

pub(super) fn lookup_grok_archived_unk_covered_raw_on_conn(
    conn: &rusqlite::Connection,
    covered_key: &str,
) -> Result<Option<String>, AppError> {
    Ok(conn
        .prepare_cached(
            "SELECT semantic_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2",
        )?
        .query_row(
            rusqlite::params![GROK_ARCHIVED_UNK_COVERED_SOURCE, covered_key],
            |r| r.get(0),
        )
        .ok())
}

pub(super) fn grok_stable_covered_fp_key(
    session_id: &str,
    enc_prompt: &str,
    base_fp: &str,
) -> String {
    format!("grok_session:{session_id}:{enc_prompt}\n{base_fp}")
}

pub(super) fn record_grok_stable_archived_unk_covered_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    enc_prompt: &str,
    base_fp: &str,
    budget: Option<(u32, u32, u32)>,
    overwrite: bool,
) -> Result<String, AppError> {
    let fp_key = grok_stable_covered_fp_key(session_id, enc_prompt, base_fp);
    let prompt_key = format!("grok_session:{session_id}:{enc_prompt}");
    let compat_budget = match budget {
        Some(b) => Some(b),
        None => lookup_grok_archived_unk_covered_raw_on_conn(conn, &fp_key)?
            .and_then(|ex| {
                let (efp, eb) = decode_grok_archived_unk_covered_value(&ex);
                (efp == base_fp).then_some(eb).flatten()
            })
            .or_else(|| {
                lookup_grok_archived_unk_covered_raw_on_conn(conn, &prompt_key)
                    .ok()
                    .flatten()
                    .and_then(|ex| {
                        let (efp, eb) = decode_grok_archived_unk_covered_value(&ex);
                        (efp == base_fp).then_some(eb).flatten()
                    })
            }),
    };
    record_grok_archived_unk_covered_with_budget_on_conn(
        conn,
        &fp_key,
        base_fp,
        compat_budget,
        overwrite,
    )?;
    let existing_prompt_raw = lookup_grok_archived_unk_covered_raw_on_conn(conn, &prompt_key)?;
    let can_update_prompt_compat = match existing_prompt_raw.as_deref() {
        None => true,
        Some(raw) => decode_grok_archived_unk_covered_value(raw).0 == base_fp,
    };
    if can_update_prompt_compat {
        record_grok_archived_unk_covered_with_budget_on_conn(
            conn,
            &prompt_key,
            base_fp,
            compat_budget,
            overwrite,
        )?;
    }
    Ok(fp_key)
}

type GrokCoveredLookup = (String, Option<(u32, u32, u32)>);

pub(super) fn lookup_grok_stable_archived_unk_covered_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    enc_prompt: &str,
    base_fp: &str,
) -> Result<Option<GrokCoveredLookup>, AppError> {
    let fp_key = grok_stable_covered_fp_key(session_id, enc_prompt, base_fp);
    if let Some(raw) = lookup_grok_archived_unk_covered_raw_on_conn(conn, &fp_key)? {
        let (dfp, dbudget) = decode_grok_archived_unk_covered_value(&raw);
        if dfp == base_fp {
            return Ok(Some((fp_key, dbudget)));
        }
    }
    let prompt_key = format!("grok_session:{session_id}:{enc_prompt}");
    if let Some(raw) = lookup_grok_archived_unk_covered_raw_on_conn(conn, &prompt_key)? {
        let (dfp, dbudget) = decode_grok_archived_unk_covered_value(&raw);
        if dfp == base_fp {
            return Ok(Some((prompt_key, dbudget)));
        }
    }
    Ok(None)
}

pub(super) fn has_grok_archived_unk_child_on_conn(
    conn: &rusqlite::Connection,
    origin_key: &str,
    child_req_id: &str,
) -> Result<bool, AppError> {
    let key = format!("child:{origin_key}\n{child_req_id}");
    conn.prepare_cached(
        "SELECT EXISTS(
             SELECT 1 FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2
         )",
    )
    .and_then(|mut s| {
        s.query_row(
            rusqlite::params![GROK_ARCHIVED_UNK_COVERED_SOURCE, &key],
            |r| r.get(0),
        )
    })
    .map_err(|e| AppError::Database(format!("检查 Grok 归档覆盖子模型成员失败: {e}")))
}

pub(super) fn sync_grok_slot_child_and_linked_prompts_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    slot: &str,
    base_fp: &str,
    model: &str,
    counters: (u32, u32, u32),
    require_existing: bool,
) -> Result<(), AppError> {
    if model.is_empty() || model == "unknown" {
        return Ok(());
    }
    let slot_child = format!("{slot}:{model}");
    if require_existing {
        if has_grok_archived_unk_child_on_conn(conn, slot, &slot_child)? {
            record_grok_archived_unk_child_on_conn(conn, slot, &slot_child, counters, true)?;
        }
    } else {
        record_grok_archived_unk_child_on_conn(conn, slot, &slot_child, counters, true)?;
    }
    for (enc_p, l_fp) in list_grok_linked_prompts_for_slot_on_conn(conn, slot)? {
        let fp_key = grok_stable_covered_fp_key(session_id, &enc_p, &l_fp);
        let prompt_key = format!("grok_session:{session_id}:{enc_p}");
        let stable_child = format!("grok_session:{session_id}:{enc_p}:{model}");
        if require_existing {
            for okey in [&fp_key, &prompt_key] {
                if has_grok_archived_unk_child_on_conn(conn, okey, &stable_child)? {
                    record_grok_archived_unk_child_on_conn(
                        conn,
                        okey,
                        &stable_child,
                        counters,
                        true,
                    )?;
                }
            }
        } else if l_fp == base_fp
            && lookup_grok_stable_archived_unk_covered_on_conn(conn, session_id, &enc_p, &l_fp)?
                .is_some()
        {
            record_grok_archived_unk_child_on_conn(conn, &fp_key, &stable_child, counters, true)?;
            if lookup_grok_archived_unk_covered_raw_on_conn(conn, &prompt_key)?
                .is_some_and(|raw| decode_grok_archived_unk_covered_value(&raw).0 == l_fp)
            {
                record_grok_archived_unk_child_on_conn(
                    conn,
                    &prompt_key,
                    &stable_child,
                    counters,
                    true,
                )?;
            }
        }
    }
    Ok(())
}

/// 跨稳定起源（含单 prompt 旧兼容命名空间 `grok_session:{sid}:{p}` 与新指纹命名空间 `grok_session:{sid}:{p}\n{fp}`）
/// 及共享无 ID 回退槽位 `slot` 统一读取某逻辑起源的权威已占子模型份额（Pass-31 P1 #9 & P2 #16）：
/// - 同时合并旧 `prompt_key` 与新 `fp_key` 下的子模型份额（杜绝安装新指纹标记后遗忘旧单 prompt 子模型）；
/// - 当关联到共享回退槽位 `slot` 时，以 `slot` 上最新持久化的子模型份额作为权威覆盖源（杜绝 `q` 上的旧拷贝覆盖 `p` 在共享 `slot` 上已完成的修正）！
pub(super) fn load_canonical_covered_children_by_model_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    enc_prompts: &[String],
    slot_opt: Option<&str>,
    base_fp: &str,
) -> Result<HashMap<String, (u32, u32, u32)>, AppError> {
    let mut by_model: HashMap<String, (u32, u32, u32)> = HashMap::new();
    for enc_p in enc_prompts {
        let stable_prefix = format!("grok_session:{session_id}:{enc_p}:");
        let prompt_key = format!("grok_session:{session_id}:{enc_p}");
        if lookup_grok_archived_unk_covered_raw_on_conn(conn, &prompt_key)?
            .is_some_and(|raw| decode_grok_archived_unk_covered_value(&raw).0 == base_fp)
        {
            for (cid, cc) in list_grok_archived_unk_children_on_conn(conn, &prompt_key)? {
                if let Some(m) = cid.strip_prefix(&stable_prefix) {
                    if !m.is_empty() && m != "unknown" {
                        by_model.insert(m.to_string(), cc);
                    }
                }
            }
        }
        let fp_key = grok_stable_covered_fp_key(session_id, enc_p, base_fp);
        if lookup_grok_archived_unk_covered_raw_on_conn(conn, &fp_key)?
            .is_some_and(|raw| decode_grok_archived_unk_covered_value(&raw).0 == base_fp)
        {
            for (cid, cc) in list_grok_archived_unk_children_on_conn(conn, &fp_key)? {
                if let Some(m) = cid.strip_prefix(&stable_prefix) {
                    if !m.is_empty() && m != "unknown" {
                        by_model.insert(m.to_string(), cc);
                    }
                }
            }
        }
    }
    if let Some(slot) = slot_opt {
        let slot_prefix = format!("{slot}:");
        for (scid, scc) in list_grok_archived_unk_children_on_conn(conn, slot)? {
            if let Some(sm) = scid.strip_prefix(&slot_prefix) {
                if !sm.is_empty() && sm != "unknown" {
                    by_model.insert(sm.to_string(), scc);
                }
            }
        }
    }
    Ok(by_model)
}
