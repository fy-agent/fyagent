use super::*;

pub(super) fn is_unretired_archived_unknown_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
) -> Result<bool, AppError> {
    let sql = format!(
        "SELECT EXISTS(
             SELECT 1 FROM session_usage_dedup d
             WHERE d.data_source = ?1
               AND d.request_id = ?2
               AND NOT {DEDUP_FORWARDING_ALIAS_SQL}
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.request_id = d.request_id
               )
         )"
    );
    conn.prepare_cached(&sql)
        .and_then(|mut stmt| {
            stmt.query_row(rusqlite::params![GROK_DATA_SOURCE, request_id], |r| {
                r.get(0)
            })
        })
        .map_err(|e| AppError::Database(format!("检查未退役归档 unknown 状态失败: {e}")))
}

pub(super) fn has_any_real_model_for_turn_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    turn_key: &str,
) -> Result<bool, AppError> {
    has_real_model_for_turn_at_fp_on_conn(conn, session_id, turn_key, None)
}

/// 检查指定编码 prompt（或回退轮次键）在数据库中是否已存在真实模型行（Pass-30 P1 #1）：
/// - 当 `filter_fp = None` 时：检查该 `turn_key` 下是否存在任何真实模型；
/// - 当 `filter_fp = Some(target_fp)` 时：仅统计与 `target_fp` 语义指纹兼容（`Some(target_fp)` 或无语义指纹的历史旧行）的非转发真实模型行，
///   确保异时间戳已落库的无关真实模型（如 `p(B):X`）绝不阻止原时间戳归档聚合 `p(G):unknown` 被 `p(G):{M, N}` 合法认领！
pub(super) fn has_real_model_for_turn_at_fp_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    turn_key: &str,
    filter_fp: Option<&str>,
) -> Result<bool, AppError> {
    let prefix = format!("grok_session:{session_id}:{turn_key}:");
    let upper = binary_prefix_upper_bound(&prefix);
    if filter_fp.is_none() {
        let in_logs: bool = conn
            .prepare_cached(
                "SELECT EXISTS(
                     SELECT 1 FROM proxy_request_logs
                     WHERE data_source = 'grok_session'
                       AND request_id >= ?1
                       AND request_id < ?2
                       AND +model != 'unknown'
                       AND request_id = ?1 || model
                 )",
            )
            .and_then(|mut stmt| stmt.query_row(rusqlite::params![&prefix, &upper], |r| r.get(0)))
            .map_err(|e| AppError::Database(format!("查询 Grok 同轮模型行失败: {e}")))?;
        if in_logs {
            return Ok(true);
        }
    } else {
        let mut live_stmt = conn.prepare_cached(
            "SELECT l.request_id, d.semantic_id
             FROM proxy_request_logs l
             LEFT JOIN session_usage_dedup d
               ON d.data_source = 'grok_session' AND d.request_id = l.request_id
             WHERE l.data_source = 'grok_session'
               AND l.request_id >= ?1
               AND l.request_id < ?2
               AND +l.model != 'unknown'
               AND l.request_id = ?1 || l.model",
        )?;
        let mut live_rows = live_stmt
            .query(rusqlite::params![&prefix, &upper])
            .map_err(|e| AppError::Database(format!("查询 Grok 指纹同轮存活模型失败: {e}")))?;
        while let Some(r) = live_rows
            .next()
            .map_err(|e| AppError::Database(format!("遍历 Grok 指纹同轮存活模型失败: {e}")))?
        {
            let sem_opt: Option<String> = r.get(1)?;
            let row_fp = sem_opt
                .as_deref()
                .map(strip_dedup_counter_suffix)
                .and_then(extract_grok_semantic_base_fp);
            if row_fp.is_none() || row_fp == filter_fp {
                return Ok(true);
            }
        }
    }
    let mut stmt = conn.prepare_cached(
        "SELECT request_id, semantic_id, has_entry_id FROM session_usage_dedup
         WHERE data_source = ?1
           AND request_id >= ?2
           AND request_id < ?3",
    )?;
    let mut rows = stmt
        .query(rusqlite::params![GROK_DATA_SOURCE, &prefix, &upper])
        .map_err(|e| AppError::Database(format!("查询 Grok 同轮去重账本失败: {e}")))?;
    while let Some(r) = rows
        .next()
        .map_err(|e| AppError::Database(format!("遍历 Grok 同轮去重账本失败: {e}")))?
    {
        let req_id: String = r.get(0)?;
        let sem_id: String = r.get(1)?;
        let has_entry_raw: i64 = r.get(2)?;
        if is_dedup_forwarding_alias_row(
            GROK_DATA_SOURCE,
            &req_id,
            Some(strip_dedup_counter_suffix(&sem_id)),
            Some(has_entry_raw != 0),
        ) {
            continue;
        }
        if extract_exact_grok_dedup_model(&req_id, &sem_id, &prefix).is_some_and(|m| m != "unknown")
        {
            if let Some(tfp) = filter_fp {
                let row_fp = extract_grok_semantic_base_fp(strip_dedup_counter_suffix(&sem_id));
                if row_fp.is_none() || row_fp == Some(tfp) {
                    return Ok(true);
                }
            } else {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// 跨指定编码 prompt 下全部非转发权威行（含 `:unknown`、受保护模型与任意未受保护兄弟模型）解析已建档所有权状态与指纹（Pass-28 P1 #7）：
/// 即使原 `:unknown` 占位行已被转发至某兄弟模型，其目标所有者账本行仍保有权威 `grok_session_semantic:<fp>:` 指纹，确保守卫永久可发现。
pub(super) fn resolve_established_prompt_owner_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    enc_prompt: &str,
) -> Result<(bool, Option<String>, Option<i64>), AppError> {
    let prefix = format!("grok_session:{session_id}:{enc_prompt}:");
    let upper = binary_prefix_upper_bound(&prefix);
    let live_ca: Option<i64> = conn
        .prepare_cached(
            "SELECT created_at FROM proxy_request_logs
             WHERE data_source = 'grok_session'
               AND request_id >= ?1
               AND request_id < ?2
               AND request_id = ?1 || model
             ORDER BY CASE WHEN +model != 'unknown' THEN 0 ELSE 1 END, request_id
             LIMIT 1",
        )?
        .query_row(rusqlite::params![&prefix, &upper], |r| r.get(0))
        .ok();
    let mut stmt = conn.prepare_cached(
        "SELECT request_id, semantic_id FROM session_usage_dedup
         WHERE data_source = ?1
           AND has_entry_id != 0
           AND request_id >= ?2
           AND request_id < ?3
         ORDER BY request_id",
    )?;
    let mut rows = stmt
        .query(rusqlite::params![GROK_DATA_SOURCE, &prefix, &upper])
        .map_err(|e| AppError::Database(format!("查询 Grok prompt 所有权账本失败: {e}")))?;
    let mut has_owner_dedup = false;
    let mut real_owner_fp: Option<String> = None;
    let mut unk_owner_fp: Option<String> = None;
    while let Some(r) = rows
        .next()
        .map_err(|e| AppError::Database(format!("遍历 Grok prompt 所有权账本失败: {e}")))?
    {
        let req_id: String = r.get(0)?;
        let sem_id: String = r.get(1)?;
        let clean_sem = strip_dedup_counter_suffix(&sem_id);
        let is_forwarding = clean_sem != req_id
            && (clean_sem.starts_with("grok_session:")
                || clean_sem.starts_with("grok_session_ambiguous:"));
        if is_forwarding {
            continue;
        }
        let Some(model) = extract_exact_grok_dedup_model(&req_id, &sem_id, &prefix) else {
            continue;
        };
        has_owner_dedup = true;
        if let Some(fp) = extract_grok_semantic_base_fp(clean_sem) {
            if model != "unknown" {
                if real_owner_fp.is_none() {
                    real_owner_fp = Some(fp.to_string());
                }
            } else if unk_owner_fp.is_none() {
                unk_owner_fp = Some(fp.to_string());
            }
        }
    }
    let owner_fp = real_owner_fp.or(unk_owner_fp);
    Ok((live_ca.is_some() || has_owner_dedup, owner_fp, live_ca))
}

pub(super) fn extract_grok_lineage_slot_for_id_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    base_fp: &str,
    retired_or_alias_id: &str,
) -> Result<Option<String>, AppError> {
    let direct = extract_grok_fallback_turn_slot(session_id, retired_or_alias_id, base_fp)
        .map(|(s, _)| s)
        .or_else(|| {
            is_any_genuine_grok_legacy_idx_key(retired_or_alias_id, session_id)
                .then(|| format!("grok_session:{session_id}:fallback:{base_fp}"))
        });
    if direct.is_some() {
        return Ok(direct);
    }
    for alias in list_linked_dedup_aliases_on_conn(conn, GROK_DATA_SOURCE, retired_or_alias_id)? {
        if let Some((s, _)) = extract_grok_fallback_turn_slot(session_id, &alias, base_fp) {
            return Ok(Some(s));
        }
        if is_any_genuine_grok_legacy_idx_key(&alias, session_id) {
            return Ok(Some(format!(
                "grok_session:{session_id}:fallback:{base_fp}"
            )));
        }
    }
    Ok(None)
}

pub(super) fn record_grok_slot_prompt_link_on_conn(
    conn: &rusqlite::Connection,
    slot: &str,
    encoded_prompt: &str,
    base_fp: &str,
) -> Result<(), AppError> {
    let rev_key = format!("slot_prompt:{slot}\n{encoded_prompt}\n{base_fp}");
    let rev_val = format!("{encoded_prompt}\n{base_fp}");
    conn.prepare_cached(
        "INSERT OR REPLACE INTO session_usage_dedup
             (data_source, request_id, semantic_id, has_entry_id)
         VALUES (?1, ?2, ?3, 1)",
    )
    .and_then(|mut s| {
        s.execute(rusqlite::params![
            GROK_FALLBACK_LINEAGE_SOURCE,
            &rev_key,
            &rev_val
        ])
    })
    .map_err(|e| AppError::Database(format!("记录 Grok 槽位反向稳定映射失败: {e}")))?;
    Ok(())
}

pub(super) fn list_grok_linked_prompts_for_slot_on_conn(
    conn: &rusqlite::Connection,
    slot: &str,
) -> Result<Vec<(String, String)>, AppError> {
    let prefix = format!("slot_prompt:{slot}\n");
    let upper = binary_prefix_upper_bound(&prefix);
    let mut stmt = conn.prepare_cached(
        "SELECT semantic_id FROM session_usage_dedup
         WHERE data_source = ?1 AND request_id >= ?2 AND request_id < ?3",
    )?;
    let rows: Vec<String> = stmt
        .query_map(
            rusqlite::params![GROK_FALLBACK_LINEAGE_SOURCE, &prefix, &upper],
            |r| r.get(0),
        )?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| AppError::Database(format!("读取 Grok 槽位反向稳定映射失败: {e}")))?;
    let mut out = Vec::with_capacity(rows.len());
    for val in rows {
        if let Some((enc_p, fp)) = val.split_once('\n') {
            if !enc_p.is_empty() && !fp.is_empty() {
                out.push((enc_p.to_string(), fp.to_string()));
            }
        }
    }
    Ok(out)
}

pub(super) fn record_grok_turn_fallback_lineage_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    base_fp: &str,
    encoded_prompt: &str,
    retired_or_alias_id: &str,
) -> Result<Option<String>, AppError> {
    let slot_opt =
        extract_grok_lineage_slot_for_id_on_conn(conn, session_id, base_fp, retired_or_alias_id)?;
    if let Some(ref slot) = slot_opt {
        let lineage_fp_key = format!("grok_session:{session_id}:{encoded_prompt}\n{base_fp}");
        let lineage_prompt_key = format!("grok_session:{session_id}:{encoded_prompt}");
        conn.prepare_cached(
            "INSERT OR REPLACE INTO session_usage_dedup
                 (data_source, request_id, semantic_id, has_entry_id)
             VALUES (?1, ?2, ?3, 1)",
        )
        .and_then(|mut s| {
            s.execute(rusqlite::params![
                GROK_FALLBACK_LINEAGE_SOURCE,
                &lineage_fp_key,
                slot
            ])
        })
        .map_err(|e| AppError::Database(format!("记录 Grok 轮次回退血统槽位失败: {e}")))?;
        conn.prepare_cached(
            "INSERT OR IGNORE INTO session_usage_dedup
                 (data_source, request_id, semantic_id, has_entry_id)
             VALUES (?1, ?2, ?3, 1)",
        )
        .and_then(|mut s| {
            s.execute(rusqlite::params![
                GROK_FALLBACK_LINEAGE_SOURCE,
                &lineage_prompt_key,
                slot
            ])
        })
        .map_err(|e| AppError::Database(format!("记录 Grok 兼容回退血统槽位失败: {e}")))?;
        record_grok_slot_prompt_link_on_conn(conn, slot, encoded_prompt, base_fp)?;
    }
    Ok(slot_opt)
}

pub(super) fn lookup_grok_turn_fallback_lineage_slot_on_conn(
    conn: &rusqlite::Connection,
    session_id: &str,
    base_fp: &str,
    encoded_prompt: &str,
    model_probe: &str,
) -> Result<Option<String>, AppError> {
    let lineage_fp_key = format!("grok_session:{session_id}:{encoded_prompt}\n{base_fp}");
    let lineage_prompt_key = format!("grok_session:{session_id}:{encoded_prompt}");
    for lkey in [&lineage_fp_key, &lineage_prompt_key] {
        let found: Option<String> = conn
            .prepare_cached(
                "SELECT semantic_id FROM session_usage_dedup
                 WHERE data_source = ?1 AND request_id = ?2",
            )?
            .query_row(rusqlite::params![GROK_FALLBACK_LINEAGE_SOURCE, lkey], |r| {
                r.get(0)
            })
            .ok()
            .filter(|slot| {
                let probe = format!("{slot}:{model_probe}");
                extract_grok_fallback_turn_slot(session_id, &probe, base_fp).is_some()
            });
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}
