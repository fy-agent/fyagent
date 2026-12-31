use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn insert_grok_session_entry_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    semantic_id: &str,
    pre_bound_migrate_from: Option<&str>,
    fp_group_unique: bool,
    legacy_idx_request_id: Option<&str>,
    turn: &GrokCounters,
    cost_is_partial: bool,
    obs_excursions: Option<(usize, &[String])>,
    model: &str,
    session_id: &str,
    created_at: i64,
    has_entry_id: bool,
    legacy_boundary: Option<LegacyPreUpgradeBoundary>,
    claimed_live_fallback_ids: &mut HashSet<String>,
    claimed_dedup_ids: &mut HashSet<String>,
) -> Result<GrokInsertOutcome, AppError> {
    let clamp = |v: u64| v.min(u32::MAX as u64) as u32;
    let clamped_in = clamp(turn.input);
    let clamped_out = clamp(turn.output);
    let clamped_cr = clamp(turn.cached);
    let terminal_tuple = (clamped_in, clamped_out, clamped_cr);
    let (curr_total_excursions, curr_excursions): (usize, &[String]) =
        obs_excursions.unwrap_or((0, &[]));

    let existing_live_owner: Option<(String, String, String)> = conn
        .prepare_cached(
            "SELECT data_source, COALESCE(session_id, ''), model
             FROM proxy_request_logs WHERE request_id = ?1",
        )?
        .query_row([request_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .ok();
    if let Some((ref ex_source, ref ex_sid, ref ex_model)) = existing_live_owner {
        if ex_source != GROK_DATA_SOURCE || ex_sid != session_id || ex_model != model {
            return Err(AppError::Database(format!(
                "Grok 会话主键权属冲突，拒绝覆写无关存活行: {request_id}"
            )));
        }
    }
    if has_entry_id && model != "unknown" {
        let collides_with_generated_dedup: bool = conn
            .prepare_cached(
                "SELECT EXISTS(
                     SELECT 1 FROM session_usage_dedup
                     WHERE data_source = 'grok_session'
                       AND request_id = ?1
                       AND has_entry_id = 0
                 )",
            )
            .and_then(|mut stmt| stmt.query_row([request_id], |r| r.get(0)))
            .map_err(|e| AppError::Database(format!("校验 Grok 去重账本权属失败: {e}")))?;
        if collides_with_generated_dedup {
            return Err(AppError::Database(format!(
                "Grok 稳定主键与生成回退账本权属冲突，拒绝覆写: {request_id}"
            )));
        }
    }
    let mut exists_in_logs = existing_live_owner.is_some();

    let mut migrated_fallback = false;
    let mut migrated_from_key: Option<String> = None;
    // Phase 1C 已跨「新稳定 ID + 无 ID」联合判定无歧义迁移目标；此处仅执行受权迁移并链接旧账本键。
    if !exists_in_logs {
        if let Some(old_fallback_id) = pre_bound_migrate_from.filter(|&id| id != request_id) {
            conn.execute(
                "UPDATE proxy_request_logs SET request_id = ?1
                 WHERE request_id = ?2 AND data_source = 'grok_session'",
                rusqlite::params![request_id, old_fallback_id],
            )
            .map_err(|e| AppError::Database(format!("迁移 Grok 回退主键失败: {e}")))?;
            claimed_live_fallback_ids.insert(old_fallback_id.to_string());
            link_migrated_dedup_alias_on_conn(
                conn,
                GROK_DATA_SOURCE,
                old_fallback_id,
                request_id,
                semantic_id,
                has_entry_id,
            )?;
            exists_in_logs = true;
            migrated_fallback = true;
            migrated_from_key = Some(old_fallback_id.to_string());
        }
    }

    // 桥接旧版遗留存活行 `grok_session:<sid>:idx<N>:<model>`（要求无歧义唯一匹配，且 Phase 0 已排除
    // 全部已归档精确稳定 ID），防止升级后重触未归档文件时在旧行旁重复插入新哈希行。
    if !exists_in_logs && legacy_idx_request_id.is_some() {
        let legacy_prefix = format!("grok_session:{session_id}:idx");
        let legacy_upper = binary_prefix_upper_bound(&legacy_prefix);
        let legacy_candidates: Vec<(String, i64, i64, i64)> = {
            let mut stmt = conn.prepare_cached(
                "SELECT l.request_id, l.input_tokens, l.output_tokens, l.cache_read_tokens
                 FROM proxy_request_logs l
                 WHERE l.data_source = 'grok_session'
                   AND +l.model = ?1
                   AND l.created_at = ?2
                   AND l.request_id >= ?3
                   AND l.request_id < ?4
                   AND NOT EXISTS (
                       SELECT 1 FROM session_usage_dedup d
                       WHERE d.data_source = 'grok_session'
                         AND d.request_id = l.request_id
                         AND d.has_entry_id = 1
                   )",
            )?;
            let mapped: Vec<(String, i64, i64, i64)> = stmt
                .query_map(
                    rusqlite::params![model, created_at, &legacy_prefix, &legacy_upper],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| AppError::Database(format!("查询 Grok 旧版序号候选行失败: {e}")))?;
            mapped
                .into_iter()
                .filter(|(cid, ..)| {
                    is_genuine_grok_legacy_idx_key(cid, session_id, model)
                        && !claimed_live_fallback_ids.contains(cid)
                        && !claimed_dedup_ids.contains(cid)
                })
                .collect()
        };
        let matched_legacy: Option<String> = if legacy_candidates.len() == 1 && fp_group_unique {
            Some(legacy_candidates[0].0.clone())
        } else if !legacy_candidates.is_empty() {
            let exact: Vec<&str> = legacy_candidates
                .iter()
                .filter(|(_, cin, cout, ccr)| {
                    *cin == i64::from(clamped_in)
                        && *cout == i64::from(clamped_out)
                        && *ccr == i64::from(clamped_cr)
                })
                .map(|(cid, ..)| cid.as_str())
                .collect();
            if exact.len() == 1 {
                Some(exact[0].to_string())
            } else {
                None
            }
        } else {
            None
        };
        if let Some(legacy_id) = matched_legacy.filter(|id| id != request_id) {
            conn.execute(
                "UPDATE proxy_request_logs SET request_id = ?1
                 WHERE request_id = ?2 AND data_source = 'grok_session'",
                rusqlite::params![request_id, &legacy_id],
            )
            .map_err(|e| AppError::Database(format!("迁移 Grok 旧版序号主键失败: {e}")))?;
            claimed_live_fallback_ids.insert(legacy_id.clone());
            link_migrated_dedup_alias_on_conn(
                conn,
                GROK_DATA_SOURCE,
                &legacy_id,
                request_id,
                semantic_id,
                has_entry_id,
            )?;
            exists_in_logs = true;
            migrated_fallback = true;
            migrated_from_key = Some(legacy_id);
        }
    }

    if !exists_in_logs
        && is_grok_archived_dedup_model_compatible_on_conn(conn, request_id, model, has_entry_id)?
        && try_claim_exact_archived_dedup_on_conn(
            conn,
            GROK_DATA_SOURCE,
            request_id,
            claimed_dedup_ids,
        )?
    {
        return Ok(GrokInsertOutcome::SkippedExisting);
    }

    // 冻结的升级前时间水位：无存活明细与账本身份但同来源当日存在历史日归档 ->
    // 跳过入库防双算、绝不写伪账本键，并向调用方如实报告未核验的升级前历史区间。
    if !exists_in_logs
        && is_within_legacy_boundary_with_prior_rollup_on_conn(
            conn,
            "grokbuild",
            "_grok_session",
            created_at,
            None,
            legacy_boundary,
        )?
    {
        return Ok(GrokInsertOutcome::UnverifiedLegacySkipped);
    }

    // Pass-28 P1 #1 & Pass-29 P1 #1：将本次终端计数元组 `terminal_tuple` 的折返游程摘要序列 `curr_excursions`
    // 与已提交的折返序列对比：
    // - 当 `prev_terminal == terminal_tuple` 时，若 `curr_excursions` 为已提交 `prev_excursions` 的后缀
    //   （覆盖未变文件、尾部等计数追加、前置重复观测、旧前缀截断 `[100,140]->[140]` 及旧前缀恢复 `[140]->[100,140]`），
    //   不触发测量重置并保留完整的已提交折返历史，确保历史完整计价金额绝不因调价或删价被覆写；
    // - 仅当自落库后真实新发生了离开并再次回到 `terminal_tuple` 的非后缀折返（`!is_suffix`）时才强制重置！
    let stored_run_sig: Option<String> = if exists_in_logs {
        let probe_key = migrated_from_key.as_deref().unwrap_or(request_id);
        conn.prepare_cached(
            "SELECT semantic_id FROM session_usage_dedup
             WHERE data_source = ?1 AND request_id = ?2",
        )?
        .query_row(rusqlite::params![GROK_OBS_RUN_SIG_SOURCE, probe_key], |r| {
            r.get(0)
        })
        .ok()
    } else {
        None
    };
    let (force_measurement_reset, next_committed_sig) = if exists_in_logs {
        match stored_run_sig
            .as_deref()
            .and_then(parse_grok_obs_excursion_sig)
        {
            Some((prev_t, prev_total_exc, prev_excursions)) if prev_t == terminal_tuple => {
                let cmp_len = curr_excursions.len().min(prev_excursions.len());
                let is_suffix = curr_total_excursions <= prev_total_exc
                    && prev_excursions[prev_excursions.len() - cmp_len..]
                        == curr_excursions[curr_excursions.len() - cmp_len..];
                let committed = if is_suffix {
                    encode_grok_obs_excursion_sig(terminal_tuple, prev_total_exc, &prev_excursions)
                } else {
                    encode_grok_obs_excursion_sig(
                        terminal_tuple,
                        curr_total_excursions,
                        curr_excursions,
                    )
                };
                (!is_suffix, committed)
            }
            Some(_) => (
                false,
                encode_grok_obs_excursion_sig(
                    terminal_tuple,
                    curr_total_excursions,
                    curr_excursions,
                ),
            ),
            None => (
                curr_total_excursions > 0,
                encode_grok_obs_excursion_sig(
                    terminal_tuple,
                    curr_total_excursions,
                    curr_excursions,
                ),
            ),
        }
    } else {
        (
            false,
            encode_grok_obs_excursion_sig(terminal_tuple, curr_total_excursions, curr_excursions),
        )
    };

    let usage = TokenUsage {
        input_tokens: clamped_in,
        output_tokens: clamped_out,
        cache_read_tokens: clamped_cr,
        cache_creation_tokens: 0,
        input_reported: turn.input_reported,
        output_reported: turn.output_reported,
        cache_read_reported: turn.cache_read_reported,
        cache_creation_reported: false,
        model: Some(model.to_string()),
        message_id: None,
    };

    let pricing = find_model_pricing(conn, model);
    let multiplier = Decimal::from(1);
    let reported = turn.reported_cost_usd();
    // 插入成功（changed）后才发，避免重扫时重复刷日志
    let mut deferred_warn: Option<String> = None;

    // Grok 完整计价不变量区分两类权威来源：
    // 1. 上游权威自报总额（`reported.is_some() && !cost_is_partial`）：CLI 自报非部分总价，
    //    即使本地暂无模型价目表也视为完整计价；
    // 2. 本地价目表估算：须满足共享 `is_cost_complete` 证据要求（所有计费分量与价差缓存均有据）。
    let authoritative_upstream_cost = reported.is_some() && !cost_is_partial;
    let cost_complete = authoritative_upstream_cost
        || is_cost_complete(
            "grokbuild",
            INPUT_TOKEN_SEMANTICS_TOTAL,
            CostEvidence::from_usage(&usage),
            pricing.as_ref(),
        );
    // total_cost 取值优先级：
    // 1. 有自报且完整 → 以自报为准（上游 ground truth，定价漂移窗口内也准确；
    //    本地定价负责分项与漂移告警，漂移时分项与 total 允许暂不自洽）；
    // 2. 自报不完整（costIsPartial）→ 有本地价用本地全额复算（token 数完整），
    //    并抑制此时无意义的漂移告警；无价则仍用自报下界（好过记 0）；
    // 3. 无自报 → 本地复算；彻底无价才整单记 0。
    let (input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost) = match pricing
    {
        Some(p) => {
            let cost = CostCalculator::calculate_for_app("grokbuild", &usage, &p, multiplier);
            let total = match reported {
                Some(reported) if !cost_is_partial => {
                    // 偏差超 1%（微额下限 1e-6）即本地定价漂移——xAI 调价时
                    // 最早的可观测信号，提醒更新 seed/repair。
                    let tolerance = (reported * Decimal::new(1, 2)).max(Decimal::new(1, 6));
                    if (cost.total_cost - reported).abs() > tolerance {
                        deferred_warn = Some(
                            "本地定价与 CLI 自报成本偏差超阈值，total 已以自报为准，请更新本地定价"
                                .to_string(),
                        );
                    }
                    reported
                }
                _ => cost.total_cost,
            };
            (
                cost.input_cost.to_string(),
                cost.output_cost.to_string(),
                cost.cache_read_cost.to_string(),
                cost.cache_creation_cost.to_string(),
                total.to_string(),
            )
        }
        None => {
            // 未 seed 的新别名：token 照常入账；有自报成本时直接采用（分项
            // 记 0），彻底无价才整单记 0。xAI 内部别名会周期性变动
            // （grok-4.5-build 即先例），两种情况都要留下可排查的痕迹。
            let total = match reported {
                Some(reported) => {
                    if model != "unknown" {
                        let partial_note = if cost_is_partial {
                            "（上游标记为部分费用，实际为下界）"
                        } else {
                            ""
                        };
                        deferred_warn = Some(format!(
                            "模型定价未找到，采用 CLI 自报成本入账{partial_note}"
                        ));
                    }
                    reported.to_string()
                }
                None => {
                    if model != "unknown" {
                        deferred_warn = Some("模型定价未找到且无自报成本，成本记 0".to_string());
                    }
                    "0".to_string()
                }
            };
            (
                "0".to_string(),
                "0".to_string(),
                "0".to_string(),
                "0".to_string(),
                total,
            )
        }
    };

    // UPSERT：重扫幂等；解析口径修正后重扫时更新既有行（token/成本/
    // latency；created_at 保持首插值不动，避免行在沉降窗与 rollup 边界间漂移）。
    // WHERE 的 data_source 守卫是纵深防御：request_id 前缀命名空间已隔离，
    // 万一撞上非本导入器的行也绝不改写它。
    // input_token_semantics 显式写 TOTAL——xAI 口径 inputTokens 含 cache read，
    // 与代理路径的 grokbuild 行（logger）保持同一语义，勿依赖列默认值。
    let measurement_changed = if force_measurement_reset {
        "(1 = 1)"
    } else {
        "(input_tokens != excluded.input_tokens
        OR output_tokens != excluded.output_tokens OR cache_read_tokens != excluded.cache_read_tokens
        OR model != excluded.model)"
    };
    let stored_priced = crate::services::sql_helpers::usage_priced_sql("proxy_request_logs");
    // Keep the originally priced amount on unchanged inputs, even when a later scan
    // sees a different tariff, an upstream lower bound or a missing local price;
    // when unpriced and stored total is still 0, adopt the first positive upstream lower bound (Pass-27 P1 #1).
    let replace_cost = format!(
        "({measurement_changed} OR
        (NOT {stored_priced} AND (excluded.cost_complete OR cost_complete IS NULL
         OR (CAST(total_cost_usd AS REAL) <= 0 AND CAST(excluded.total_cost_usd AS REAL) > 0))))"
    );
    let where_diff = if force_measurement_reset {
        "(input_tokens != excluded.input_tokens
          OR output_tokens != excluded.output_tokens
          OR cache_read_tokens != excluded.cache_read_tokens
          OR model != excluded.model
          OR total_cost_usd != excluded.total_cost_usd
          OR input_cost_usd != excluded.input_cost_usd
          OR output_cost_usd != excluded.output_cost_usd
          OR cache_read_cost_usd != excluded.cache_read_cost_usd
          OR COALESCE(cost_complete, -1) != excluded.cost_complete
          OR cache_read_reported != excluded.cache_read_reported
          OR input_reported != excluded.input_reported
          OR output_reported != excluded.output_reported
          OR latency_ms != excluded.latency_ms)"
            .to_string()
    } else {
        format!(
            "({replace_cost} OR cost_complete IS NULL OR latency_ms != excluded.latency_ms
           OR (excluded.cache_read_reported AND NOT cache_read_reported)
           OR (excluded.input_reported AND NOT input_reported)
           OR (excluded.output_reported AND NOT output_reported))"
        )
    };
    let sql = format!(
        "INSERT INTO proxy_request_logs (
            request_id, provider_id, app_type, model, request_model,
            input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
            input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
            latency_ms, first_token_ms, status_code, error_message, session_id,
            provider_type, is_streaming, cost_multiplier, created_at, data_source,
            input_token_semantics, cache_read_reported, input_reported, output_reported, cost_complete
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29)
        ON CONFLICT(request_id) DO UPDATE SET
            cost_complete = CASE WHEN {replace_cost} THEN excluded.cost_complete ELSE {stored_priced} END,
            cache_read_reported = CASE WHEN {measurement_changed} THEN excluded.cache_read_reported ELSE MAX(cache_read_reported, excluded.cache_read_reported) END,
            input_reported = CASE WHEN {measurement_changed} THEN excluded.input_reported ELSE MAX(input_reported, excluded.input_reported) END,
            output_reported = CASE WHEN {measurement_changed} THEN excluded.output_reported ELSE MAX(output_reported, excluded.output_reported) END,
            model = excluded.model,
            input_tokens = excluded.input_tokens,
            output_tokens = excluded.output_tokens,
            cache_read_tokens = excluded.cache_read_tokens,
            input_cost_usd = CASE WHEN {replace_cost} THEN excluded.input_cost_usd ELSE input_cost_usd END,
            output_cost_usd = CASE WHEN {replace_cost} THEN excluded.output_cost_usd ELSE output_cost_usd END,
            cache_read_cost_usd = CASE WHEN {replace_cost} THEN excluded.cache_read_cost_usd ELSE cache_read_cost_usd END,
            cache_creation_cost_usd = CASE WHEN {replace_cost} THEN excluded.cache_creation_cost_usd ELSE cache_creation_cost_usd END,
            total_cost_usd = CASE WHEN {replace_cost} THEN excluded.total_cost_usd ELSE total_cost_usd END,
            latency_ms = excluded.latency_ms
        WHERE data_source = 'grok_session'
          AND COALESCE(session_id, '') = COALESCE(excluded.session_id, '')
          AND model = excluded.model
          AND {where_diff}"
    );
    let changed = conn
        .prepare_cached(&sql)?
        .execute(rusqlite::params![
            request_id,
            "_grok_session", // provider_id
            "grokbuild",     // app_type
            model,
            model, // request_model = model
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            0i64, // cache_creation_tokens
            input_cost,
            output_cost,
            cache_read_cost,
            cache_creation_cost,
            total_cost,
            turn.api_ms.min(i64::MAX as u64) as i64, // latency_ms（本轮 API 时长）
            Option::<i64>::None,                     // first_token_ms
            200i64,                                  // status_code
            Option::<String>::None,                  // error_message
            session_id,
            Some("grok_session"), // provider_type
            1i64,                 // is_streaming
            "1.0",                // cost_multiplier
            created_at,
            "grok_session", // data_source
            INPUT_TOKEN_SEMANTICS_TOTAL,
            turn.cache_read_reported,
            turn.input_reported,
            turn.output_reported,
            cost_complete,
        ])
        .map_err(|e| AppError::Database(format!("插入 Grok Build 会话日志失败: {e}")))?;

    // changes() > 0 表示新插入或已更新，== 0 表示值完全相同（无实际变更）
    let changed = changed > 0 || migrated_fallback;
    // Pass-24 P2 #6：若该稳定主键此前已在账本中拥有相同 `base_fp` 与相同 `model` 的 `grok_session_semantic:` 身份，
    // 在原地更新/重扫时保留其原始语义指纹（避免同时间戳前置无关行导致主条目语义 rank 发生 `#1` 漂移）。
    let effective_semantic_id: String = if exists_in_logs && has_entry_id && !migrated_fallback {
        let existing_sem: Option<String> = conn
            .prepare_cached(
                "SELECT semantic_id FROM session_usage_dedup
                 WHERE data_source = 'grok_session' AND request_id = ?1",
            )?
            .query_row([request_id], |r| r.get(0))
            .ok();
        match (
            existing_sem.as_deref(),
            extract_grok_semantic_base_fp(semantic_id),
        ) {
            (Some(ex), Some(new_fp))
                if extract_grok_semantic_base_fp(ex) == Some(new_fp)
                    && extract_grok_owner_exact_model(request_id, Some(ex)) == Some(model) =>
            {
                strip_dedup_counter_suffix(ex).to_string()
            }
            _ => semantic_id.to_string(),
        }
    } else {
        semantic_id.to_string()
    };
    record_session_usage_dedup_on_conn(
        conn,
        GROK_DATA_SOURCE,
        request_id,
        &effective_semantic_id,
        has_entry_id,
    )?;
    if let Some(ref old_k) = migrated_from_key {
        if old_k != request_id {
            conn.prepare_cached(
                "DELETE FROM session_usage_dedup WHERE data_source = ?1 AND request_id = ?2",
            )
            .and_then(|mut s| s.execute(rusqlite::params![GROK_OBS_RUN_SIG_SOURCE, old_k]))
            .map_err(|e| AppError::Database(format!("清理已迁移 Grok 观测段签名键失败: {e}")))?;
        }
    }
    if stored_run_sig.as_deref() != Some(next_committed_sig.as_str()) || migrated_from_key.is_some()
    {
        conn.prepare_cached(
            "INSERT OR REPLACE INTO session_usage_dedup
                 (data_source, request_id, semantic_id, has_entry_id)
             VALUES (?1, ?2, ?3, 1)",
        )
        .and_then(|mut s| {
            s.execute(rusqlite::params![
                GROK_OBS_RUN_SIG_SOURCE,
                request_id,
                &next_committed_sig
            ])
        })
        .map_err(|e| AppError::Database(format!("记录 Grok 观测段起点签名失败: {e}")))?;
    }
    if changed {
        if let Some(msg) = deferred_warn {
            log::warn!("[GROK-SYNC] {msg}");
        }
    }
    Ok(if exists_in_logs {
        if changed {
            GrokInsertOutcome::UpdatedExisting
        } else {
            GrokInsertOutcome::SkippedExisting
        }
    } else if changed {
        GrokInsertOutcome::InsertedNew
    } else {
        GrokInsertOutcome::SkippedExisting
    })
}
