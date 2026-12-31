use super::*;

#[derive(Clone)]
pub(super) struct RollupHalveRepair {
    date: String,
    model: String,
    request_model: String,
    pricing_model: String,
    metered: i64,
    succ: i64,
    fresh_in: i64,
    out_tok: i64,
    cr_tok: i64,
    in_rep: i64,
    out_rep: i64,
    cr_rep: i64,
    cc_rep: i64,
    priced: i64,
    denom_rep: i64,
    fresh_rep: i64,
    total_rep: i64,
}

pub(super) enum PrunedDuplicateDisposition {
    MergeLedgerOnly,
    RepairSymmetricDouble(RollupHalveRepair),
    PreserveConflict,
}

/// 核验同一目标规范键下两条已归档稳定账本行 `(id_a, id_b)` 的 `usage_daily_rollups` 聚合证据（Pass-23 P1 #1）：
/// - 若至少一方无 `\x1f` 剪枝计数器后缀（未计入 rollup），或全库该模型下无第三方归档所有者且唯一单桶 rollup 恰好为 `1×`，
///   证明未发生双算，仅合并账本；
/// - 若全库该模型下无第三方归档所有者且唯一单桶 rollup 恰好为严格对称的 `2×`（零成本、零延迟、全部布尔计数列为 `{0, 2}`），
///   具备无歧义单笔贡献证据，原地将该单桶减半还原为 `1×` 并合并账本；
/// - 其余任何无法无损确立归因的情形（含多日 rollup、第三方同模型归档、非零成本/延迟或非对称指标），
///   一律保留双方归档证据并暴露未决记账冲突告警，严禁静默删证伪称零双算。
pub(super) fn classify_pruned_duplicate_pair_on_conn(
    conn: &rusqlite::Connection,
    model: &str,
    id_a: &str,
    id_b: &str,
    counters_a: Option<(u32, u32, u32)>,
    counters_b: Option<(u32, u32, u32)>,
) -> Result<PrunedDuplicateDisposition, AppError> {
    let (Some(ca), Some(cb)) = (counters_a, counters_b) else {
        return Ok(PrunedDuplicateDisposition::MergeLedgerOnly);
    };
    if ca != cb {
        return Ok(PrunedDuplicateDisposition::PreserveConflict);
    }

    struct LegacyCursorProbeRow {
        file_path: String,
        last_mod: i64,
        last_off: i64,
        byte_off: Option<i64>,
        tail_fp: Option<i64>,
    }
    let has_any_legacy_grok_cursor: bool = {
        let mut stmt = conn.prepare_cached(
            "SELECT file_path, last_modified, last_line_offset, last_byte_offset, last_tail_fingerprint
             FROM session_log_sync",
        )?;
        let rows: Vec<LegacyCursorProbeRow> = stmt
            .query_map([], |r| {
                Ok(LegacyCursorProbeRow {
                    file_path: r.get(0)?,
                    last_mod: r.get(1)?,
                    last_off: r.get(2)?,
                    byte_off: r.get(3)?,
                    tail_fp: r.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("扫描 Grok 历史同步游标边界失败: {e}")))?;
        rows.into_iter().any(|row| {
            extract_grok_session_id(Path::new(&row.file_path)).is_some()
                && (row.byte_off.is_some()
                    || row.tail_fp.is_some_and(|w| w > 0)
                    || (row.tail_fp.is_none() && (row.last_mod > 0 || row.last_off > 0)))
        })
    };

    let archived_all: Vec<(String, String, i64)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT d.request_id, d.semantic_id, d.has_entry_id
             FROM session_usage_dedup d
             WHERE d.data_source = 'grok_session'
               AND NOT EXISTS (
                   SELECT 1 FROM proxy_request_logs l
                   WHERE l.data_source = 'grok_session' AND l.request_id = d.request_id
               )",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("核查 Grok 归档重复账本全集失败: {e}")))?;
        rows
    };
    let model_tail = format!(":{model}");
    for (req_id, raw_sem, has_entry) in archived_all {
        if req_id == id_a || req_id == id_b {
            continue;
        }
        let clean = strip_dedup_counter_suffix(&raw_sem);
        if has_entry != 0
            && clean != req_id
            && (clean.starts_with("grok_session:") || clean.starts_with("grok_session_ambiguous:"))
        {
            if req_id.ends_with(":unknown")
                && (model == "unknown" || clean == id_a || clean == id_b)
            {
                return Ok(PrunedDuplicateDisposition::PreserveConflict);
            }
            continue;
        }
        let matches_same_model = match extract_grok_authoritative_dedup_model(&raw_sem) {
            Some(exact_m) => exact_m == model,
            None => req_id.ends_with(&model_tail),
        };
        if matches_same_model {
            return Ok(PrunedDuplicateDisposition::PreserveConflict);
        }
    }

    struct RollupBucketRow {
        date: String,
        request_model: String,
        pricing_model: String,
        req: i64,
        metered: i64,
        succ: i64,
        in_tok: i64,
        out_tok: i64,
        cr_tok: i64,
        cc_tok: i64,
        in_rep: i64,
        out_rep: i64,
        cr_rep: i64,
        cc_rep: i64,
        priced: i64,
        denom_rep: i64,
        fresh_rep: i64,
        total_rep: i64,
        cost_usd: String,
        avg_lat: f64,
    }
    let buckets: Vec<RollupBucketRow> = {
        let mut stmt = conn.prepare_cached(
            "SELECT date,
                    COALESCE(request_model, ''),
                    COALESCE(pricing_model, ''),
                    COALESCE(request_count, 0),
                    COALESCE(metered_request_count, request_count, 0),
                    COALESCE(success_count, 0),
                    COALESCE(input_tokens, 0),
                    COALESCE(output_tokens, 0),
                    COALESCE(cache_read_tokens, 0),
                    COALESCE(cache_creation_tokens, 0),
                    COALESCE(input_reported, 0),
                    COALESCE(output_reported, 0),
                    COALESCE(cache_read_reported, 0),
                    COALESCE(cache_creation_reported, 0),
                    COALESCE(priced_count, 0),
                    COALESCE(denominator_reported, 0),
                    COALESCE(fresh_input_reported, 0),
                    COALESCE(total_reported, 0),
                    COALESCE(total_cost_usd, '0'),
                    COALESCE(CAST(avg_latency_ms AS REAL), 0.0)
             FROM usage_daily_rollups
             WHERE app_type = 'grokbuild' AND provider_id = '_grok_session' AND model = ?1",
        )?;
        let rows = stmt
            .query_map([model], |r| {
                Ok(RollupBucketRow {
                    date: r.get(0)?,
                    request_model: r.get(1)?,
                    pricing_model: r.get(2)?,
                    req: r.get(3)?,
                    metered: r.get(4)?,
                    succ: r.get(5)?,
                    in_tok: r.get(6)?,
                    out_tok: r.get(7)?,
                    cr_tok: r.get(8)?,
                    cc_tok: r.get(9)?,
                    in_rep: r.get(10)?,
                    out_rep: r.get(11)?,
                    cr_rep: r.get(12)?,
                    cc_rep: r.get(13)?,
                    priced: r.get(14)?,
                    denom_rep: r.get(15)?,
                    fresh_rep: r.get(16)?,
                    total_rep: r.get(17)?,
                    cost_usd: r.get(18)?,
                    avg_lat: r.get(19)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("查询 Grok 日归档重复贡献证据失败: {e}")))?;
        rows
    };
    if buckets.len() != 1 {
        return Ok(PrunedDuplicateDisposition::PreserveConflict);
    }
    let b = &buckets[0];
    let fresh_in = ca.0.saturating_sub(ca.2) as i64;
    let out_i = ca.1 as i64;
    let cr_i = ca.2 as i64;
    if b.req == 1 && b.in_tok == fresh_in && b.out_tok == out_i && b.cr_tok == cr_i && b.cc_tok == 0
    {
        return Ok(PrunedDuplicateDisposition::MergeLedgerOnly);
    }
    let all_flags_even = [
        b.metered,
        b.succ,
        b.in_rep,
        b.out_rep,
        b.cr_rep,
        b.cc_rep,
        b.priced,
        b.denom_rep,
        b.fresh_rep,
        b.total_rep,
    ]
    .into_iter()
    .all(|v| v == 0 || v == 2);
    let zero_cost = b.cost_usd.trim().parse::<f64>().is_ok_and(|c| c == 0.0);
    if !has_any_legacy_grok_cursor
        && b.req == 2
        && b.in_tok == 2 * fresh_in
        && b.out_tok == 2 * out_i
        && b.cr_tok == 2 * cr_i
        && b.cc_tok == 0
        && b.avg_lat == 0.0
        && zero_cost
        && all_flags_even
    {
        return Ok(PrunedDuplicateDisposition::RepairSymmetricDouble(
            RollupHalveRepair {
                date: b.date.clone(),
                model: model.to_string(),
                request_model: b.request_model.clone(),
                pricing_model: b.pricing_model.clone(),
                metered: b.metered / 2,
                succ: b.succ / 2,
                fresh_in,
                out_tok: out_i,
                cr_tok: cr_i,
                in_rep: b.in_rep / 2,
                out_rep: b.out_rep / 2,
                cr_rep: b.cr_rep / 2,
                cc_rep: b.cc_rep / 2,
                priced: b.priced / 2,
                denom_rep: b.denom_rep / 2,
                fresh_rep: b.fresh_rep / 2,
                total_rep: b.total_rep / 2,
            },
        ));
    }
    Ok(PrunedDuplicateDisposition::PreserveConflict)
}

pub(super) struct KeyChanges {
    pub(super) rollup_halve_repairs: Vec<RollupHalveRepair>,
    pub(super) duplicate_live_drops: Vec<(String, String)>,
    pub(super) duplicate_dedup_drops: Vec<(String, String)>,
    pub(super) live_renames: Vec<LiveMigCandidate>,
    pub(super) dedup_renames: Vec<DedupMigCandidate>,
    pub(super) dedup_sem_updates: Vec<(String, String)>,
    pub(super) live_sem_backfills: Vec<(String, String, bool)>,
}

pub(super) fn apply_key_changes(
    conn: &rusqlite::Connection,
    session_id: &str,
    changes: KeyChanges,
) -> Result<(), AppError> {
    let KeyChanges {
        rollup_halve_repairs,
        duplicate_live_drops,
        duplicate_dedup_drops,
        live_renames,
        dedup_renames,
        dedup_sem_updates,
        live_sem_backfills,
    } = changes;
    // Global Stage A0：先执行有完备对称证据的单桶双算 rollup 修复，并移除可证重复的冗余存活明细/归档账本行！
    for rep in &rollup_halve_repairs {
        conn.execute(
            "UPDATE usage_daily_rollups
             SET request_count = 1,
                 metered_request_count = ?1,
                 success_count = ?2,
                 input_tokens = ?3,
                 output_tokens = ?4,
                 cache_read_tokens = ?5,
                 input_reported = ?6,
                 output_reported = ?7,
                 cache_read_reported = ?8,
                 cache_creation_reported = ?9,
                 priced_count = ?10,
                 denominator_reported = ?11,
                 fresh_input_reported = ?12,
                 total_reported = ?13,
                 total_cost_usd = '0',
                 avg_latency_ms = 0
             WHERE date = ?14
               AND app_type = 'grokbuild'
               AND provider_id = '_grok_session'
               AND model = ?15
               AND COALESCE(request_model, '') = ?16
               AND COALESCE(pricing_model, '') = ?17
               AND request_count = 2",
            rusqlite::params![
                rep.metered,
                rep.succ,
                rep.fresh_in,
                rep.out_tok,
                rep.cr_tok,
                rep.in_rep,
                rep.out_rep,
                rep.cr_rep,
                rep.cc_rep,
                rep.priced,
                rep.denom_rep,
                rep.fresh_rep,
                rep.total_rep,
                &rep.date,
                &rep.model,
                &rep.request_model,
                &rep.pricing_model,
            ],
        )
        .map_err(|e| AppError::Database(format!("修复对称双算 Grok 日归档汇总失败: {e}")))?;
    }
    for (drop_id, _) in &duplicate_dedup_drops {
        conn.execute(
            "DELETE FROM session_usage_dedup
             WHERE data_source = 'grok_session' AND request_id = ?1",
            [drop_id],
        )
        .map_err(|e| AppError::Database(format!("合并重复 Grok 归档稳定账本键失败: {e}")))?;
    }
    for (drop_id, _) in &duplicate_live_drops {
        conn.execute(
            "DELETE FROM proxy_request_logs
             WHERE data_source = 'grok_session' AND request_id = ?1",
            [drop_id],
        )
        .map_err(|e| AppError::Database(format!("合并重复 Grok 存活稳定明细行失败: {e}")))?;
        conn.execute(
            "DELETE FROM session_usage_dedup
             WHERE data_source = 'grok_session' AND request_id = ?1",
            [drop_id],
        )
        .map_err(|e| AppError::Database(format!("清理重复 Grok 存活账本键失败: {e}")))?;
    }

    // Global Stage A：在写入任何最终规范键之前，统一腾空全部待重命名的归档键与存活键至互不重叠的临时键！
    for (idx, item) in dedup_renames.iter().enumerate() {
        let tmp_id = format!("grok_session_mig_tmp:{session_id}:dedup:{idx}");
        conn.execute(
            "UPDATE session_usage_dedup SET request_id = ?1, semantic_id = ?2
             WHERE data_source = 'grok_session' AND request_id = ?3",
            rusqlite::params![&tmp_id, &item.new_sem, &item.old_req_id],
        )
        .map_err(|e| AppError::Database(format!("暂存 Grok 归档稳定账本键迁移失败: {e}")))?;
        conn.execute(
            "UPDATE session_usage_dedup SET semantic_id = ?1
             WHERE data_source = 'grok_session' AND has_entry_id = 1 AND semantic_id = ?2",
            rusqlite::params![&tmp_id, &item.old_req_id],
        )
        .map_err(|e| AppError::Database(format!("暂存重定向 Grok 归档转发别名失败: {e}")))?;
    }
    for (idx, item) in live_renames.iter().enumerate() {
        let tmp_id = format!("grok_session_mig_tmp:{session_id}:live:{idx}");
        conn.execute(
            "UPDATE proxy_request_logs SET request_id = ?1
             WHERE request_id = ?2 AND data_source = 'grok_session'",
            rusqlite::params![&tmp_id, &item.old_req_id],
        )
        .map_err(|e| AppError::Database(format!("暂存 Grok 存活稳定主键迁移失败: {e}")))?;
        conn.execute(
            "DELETE FROM session_usage_dedup
             WHERE data_source = 'grok_session' AND request_id = ?1",
            [&item.old_req_id],
        )
        .map_err(|e| AppError::Database(format!("清理旧版未转义 Grok 账本键失败: {e}")))?;
        conn.execute(
            "UPDATE session_usage_dedup SET semantic_id = ?1
             WHERE data_source = 'grok_session' AND has_entry_id = 1 AND semantic_id = ?2",
            rusqlite::params![&tmp_id, &item.old_req_id],
        )
        .map_err(|e| AppError::Database(format!("暂存重定向 Grok 转发别名失败: {e}")))?;
    }

    // 原地主键不变行的账本模型元数据补全（不改动 request_id，与已腾空键无冲突）
    for (req_id, new_sem) in dedup_sem_updates {
        conn.execute(
            "UPDATE session_usage_dedup SET semantic_id = ?1
             WHERE data_source = 'grok_session' AND request_id = ?2",
            rusqlite::params![&new_sem, &req_id],
        )
        .map_err(|e| AppError::Database(format!("补全 Grok 历史账本模型元数据失败: {e}")))?;
    }
    for (req_id, new_sem, has_entry_flag) in live_sem_backfills {
        record_session_usage_dedup_on_conn(
            conn,
            GROK_DATA_SOURCE,
            &req_id,
            &new_sem,
            has_entry_flag,
        )?;
    }

    // Global Stage B：所有旧主键均已腾空且目的地 100% 无重叠后，统一安装归档规范键与存活规范键！
    for (idx, item) in dedup_renames.iter().enumerate() {
        let tmp_id = format!("grok_session_mig_tmp:{session_id}:dedup:{idx}");
        conn.execute(
            "UPDATE session_usage_dedup SET request_id = ?1
             WHERE data_source = 'grok_session' AND request_id = ?2",
            rusqlite::params![&item.canonical_id, &tmp_id],
        )
        .map_err(|e| AppError::Database(format!("完成 Grok 归档稳定账本键规范化失败: {e}")))?;
        conn.execute(
            "UPDATE session_usage_dedup SET semantic_id = ?1
             WHERE data_source = 'grok_session' AND has_entry_id = 1 AND semantic_id = ?2",
            rusqlite::params![&item.canonical_id, &tmp_id],
        )
        .map_err(|e| AppError::Database(format!("完成重定向 Grok 归档转发别名失败: {e}")))?;
    }
    for (idx, item) in live_renames.iter().enumerate() {
        let tmp_id = format!("grok_session_mig_tmp:{session_id}:live:{idx}");
        conn.execute(
            "UPDATE proxy_request_logs SET request_id = ?1
             WHERE request_id = ?2 AND data_source = 'grok_session'",
            rusqlite::params![&item.canonical_id, &tmp_id],
        )
        .map_err(|e| AppError::Database(format!("完成 Grok 稳定存活主键规范化失败: {e}")))?;
        conn.execute(
            "UPDATE session_usage_dedup SET semantic_id = ?1
             WHERE data_source = 'grok_session' AND has_entry_id = 1 AND semantic_id = ?2",
            rusqlite::params![&item.canonical_id, &tmp_id],
        )
        .map_err(|e| AppError::Database(format!("完成重定向 Grok 转发别名失败: {e}")))?;
        let new_sem = match &item.old_dedup_sem {
            Some(s) if strip_dedup_counter_suffix(s) != item.old_req_id => s.clone(),
            _ => format!("grok_session_model:{}", item.row_model),
        };
        record_session_usage_dedup_on_conn(
            conn,
            GROK_DATA_SOURCE,
            &item.canonical_id,
            &new_sem,
            item.has_entry_flag,
        )?;
    }

    for (drop_id, target_id) in duplicate_dedup_drops
        .iter()
        .chain(duplicate_live_drops.iter())
    {
        conn.execute(
            "UPDATE session_usage_dedup SET semantic_id = ?1
             WHERE data_source = 'grok_session' AND has_entry_id = 1 AND semantic_id = ?2",
            rusqlite::params![target_id, drop_id],
        )
        .map_err(|e| AppError::Database(format!("合并重复所有者关联转发别名失败: {e}")))?;
    }
    Ok(())
}

pub(super) fn migrate_disputed_keys(
    conn: &rusqlite::Connection,
    session_id: &str,
    sid_prefix: &str,
    was_v2: bool,
    authoritative_id_map: &HashMap<String, String>,
) -> Result<(), AppError> {
    let encode_amb_prompt = |p: &str| -> String {
        if was_v2 && is_valid_v2_p_tilde_encoded_segment(p) {
            p.to_string()
        } else {
            encode_grok_stable_prompt_segment(p)
        }
    };

    let stable_amb_prefix = "stable_id:";
    let stable_amb_upper = binary_prefix_upper_bound(stable_amb_prefix);
    let amb_rows: Vec<(String, String)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT request_id, semantic_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id >= ?2 AND request_id < ?3",
        )?;
        let mapped = stmt
            .query_map(
                rusqlite::params![GROK_AMBIGUITY_SOURCE, stable_amb_prefix, &stable_amb_upper],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("扫描 Grok 待迁移争议稳定身份失败: {e}")))?;
        mapped
    };
    let mut amb_updates: Vec<(String, String, String)> = Vec::new();
    for (req_key, sem_meta) in amb_rows {
        let Some((head_fp, old_sid)) = req_key.split_once('\n') else {
            continue;
        };
        let Some(rest) = old_sid.strip_prefix(sid_prefix) else {
            continue;
        };
        // Pass-19 P2 #2 & Pass-21 P2：
        // - 若存在该主键专属权威模型证据（`authoritative_id_map`），按精确映射迁移；
        // - 若为已写入 v2 标记的会话（`was_v2`），v2 规范争议键在首个 `:` 前的 `p` 已不含未转义 `:`（且若以 `p~` 开头必满足
        //   `is_valid_v2_p_tilde_encoded_segment`），故首个 `:` 无歧义切分 `(p, m)`，保留完整 `m` 尾部并仅迁移 `p`
        //   （含新增保留词 `fallback` 与 `idx<N>`）；
        // - 未版本化且无专属证据的多冒号争议键仍统一隔离至 `grok_session_ambiguous:`。
        let new_sid_opt: Option<String> = if let Some(mapped) = authoritative_id_map.get(old_sid) {
            (mapped != old_sid).then(|| mapped.clone())
        } else {
            match rest.split_once(':') {
                Some((p, m))
                    if !p.is_empty()
                        && !m.is_empty()
                        && (!m.contains(':')
                            || (was_v2
                                && (!p.starts_with("p~")
                                    || is_valid_v2_p_tilde_encoded_segment(p)))) =>
                {
                    let enc = encode_amb_prompt(p);
                    (enc != p).then(|| format!("{sid_prefix}{enc}:{m}"))
                }
                Some(_) => Some(format!("grok_session_ambiguous:{session_id}:{rest}")),
                None => None,
            }
        };
        if let Some(new_sid) = new_sid_opt {
            let new_req_key = format!("{head_fp}\n{new_sid}");
            if new_req_key != req_key {
                amb_updates.push((req_key, new_req_key, sem_meta));
            }
        }
    }
    for (old_key, _, _) in &amb_updates {
        conn.execute(
            "DELETE FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
            rusqlite::params![GROK_AMBIGUITY_SOURCE, old_key],
        )
        .map_err(|e| AppError::Database(format!("删除旧版 Grok 争议稳定身份失败: {e}")))?;
    }
    for (_, new_key, sem_meta) in &amb_updates {
        conn.execute(
            "INSERT OR REPLACE INTO session_usage_dedup
                 (data_source, request_id, semantic_id, has_entry_id)
             VALUES (?1, ?2, ?3, 1)",
            rusqlite::params![GROK_AMBIGUITY_SOURCE, new_key, sem_meta],
        )
        .map_err(|e| AppError::Database(format!("写入迁移后 Grok 争议稳定身份失败: {e}")))?;
    }
    Ok(())
}
