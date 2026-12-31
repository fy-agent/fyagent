use super::pricing::{log_pricing_scope_matches, model_pricing_candidates};
use super::request_logs::row_to_request_log_detail;
use super::*;

/// 单条请求的 token 与上报证据，用于判定本地计价是否完整可靠。
#[derive(Debug, Clone, Copy)]
pub(crate) struct CostEvidence {
    pub input_tokens: u32,
    pub cache_read_tokens: u32,
    pub cache_creation_tokens: u32,
    pub input_reported: bool,
    pub output_reported: bool,
    pub cache_read_reported: bool,
    pub cache_creation_reported: bool,
}

impl CostEvidence {
    pub(crate) fn from_usage(usage: &crate::proxy::usage::parser::TokenUsage) -> Self {
        Self {
            input_tokens: usage.input_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_creation_tokens: usage.cache_creation_tokens,
            input_reported: usage.input_reported,
            output_reported: usage.output_reported,
            cache_read_reported: usage.cache_read_reported,
            cache_creation_reported: usage.cache_creation_reported,
        }
    }
}

/// 判定单条请求在给定定价与字段上报证据下的成本是否完整可靠。
///
/// 规则（同时覆盖含缓存输入与纯新增输入语义）：
/// 1. 必须存在有效的本地定价行（显式 0 单价行视为合法免费定价，不等同于缺失定价）；
/// 2. 所有单价 > 0 的基础计费分量（`input` / `output`）必须具备上报证据（显式上报
///    `*_reported == true` 或对应 token 计数 > 0），缺失字段的默认 0 不得充当显式零值；
/// 3. 对于 `input_tokens` 含缓存的协议（`codex` / `gemini` / `grokbuild`）且行语义非 `FRESH` 时，
///    若 `input_tokens > 0`、上游未上报缓存读取量且缓存读取单价与常规输入单价存在价差，
///    则按全价算出的仅是上限估算，`cost_complete` 必须为 `false`。
pub(crate) fn is_cost_complete(
    app_type: &str,
    input_token_semantics: i64,
    evidence: CostEvidence,
    pricing: Option<&ModelPricing>,
) -> bool {
    let Some(pricing) = pricing else {
        return false;
    };
    let cache_read_known = evidence.cache_read_reported || evidence.cache_read_tokens > 0;
    let cache_creation_known =
        evidence.cache_creation_reported || evidence.cache_creation_tokens > 0;

    // 显式要求基础计费分量（input / output）具备上报证据；
    // 不能仅因 output_tokens > 0（例如 Gemini 仅上报 thoughts 未上报 candidates output）
    // 而放行缺失的 output_reported。
    if !evidence.input_reported && pricing.input_cost_per_million > rust_decimal::Decimal::ZERO {
        return false;
    }
    if !evidence.output_reported && pricing.output_cost_per_million > rust_decimal::Decimal::ZERO {
        return false;
    }

    let inclusive = crate::services::sql_helpers::is_cache_inclusive_app(app_type)
        && input_token_semantics != INPUT_TOKEN_SEMANTICS_FRESH;
    if !inclusive {
        return true;
    }
    let accounted_cache_creation =
        if input_token_semantics == INPUT_TOKEN_SEMANTICS_TOTAL && cache_creation_known {
            evidence.cache_creation_tokens
        } else {
            0
        };
    let unattributed_input = evidence
        .input_tokens
        .saturating_sub(accounted_cache_creation);
    cache_read_known
        || unattributed_input == 0
        || pricing.cache_read_cost_per_million == pricing.input_cost_per_million
}

impl Database {
    /// Recalculate incomplete usage costs once pricing becomes available.
    pub(crate) fn backfill_missing_usage_costs(&self) -> Result<u64, AppError> {
        let conn = lock_conn!(self.conn);
        Self::backfill_missing_usage_costs_on_conn(&conn, None)
    }

    /// 仅回填指定 model_id 相关的未完整计价行；用于单条定价更新后的精准回填。
    pub(crate) fn backfill_missing_usage_costs_for_model(
        &self,
        model_id: &str,
    ) -> Result<u64, AppError> {
        let conn = lock_conn!(self.conn);
        Self::backfill_missing_usage_costs_on_conn(&conn, Some(model_id))
    }

    pub(crate) fn backfill_missing_usage_costs_on_conn(
        conn: &Connection,
        only_model_id: Option<&str>,
    ) -> Result<u64, AppError> {
        let priced = crate::services::sql_helpers::usage_priced_sql("l");
        let sql = format!(
            "SELECT request_id, provider_id, NULL AS provider_name, app_type, model, request_model,
                        cost_multiplier,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd,
                        cache_creation_cost_usd, total_cost_usd, is_streaming, latency_ms,
                        first_token_ms, duration_ms, status_code, error_message, created_at,
                        data_source, pricing_model, input_token_semantics, {priced},
                        l.input_reported, l.output_reported, l.cache_read_reported,
                        l.cache_creation_reported, l.cost_complete
             FROM proxy_request_logs l
             WHERE (NOT {priced} OR l.cost_complete IS NULL)
               AND (input_tokens > 0 OR output_tokens > 0
                    OR cache_read_tokens > 0 OR cache_creation_tokens > 0)"
        );

        let mut logs = {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], row_to_request_log_detail)?;
            rows.collect::<Result<Vec<_>, _>>()?
        };

        // 精准回填的行筛选必须与查价层共用 candidates 归一化：SQL 精确匹配会漏掉
        // 以原始别名落库的行（如 openrouter/anthropic/claude-sonnet-4.5:free），
        // 这些行查价时能归一化命中新定价，却在筛选层被挡掉，导致导入定价后
        // 历史成本要等下次全量回填才更新。误纳无害——查不到价的行会被跳过。
        if let Some(model_id) = only_model_id {
            let target = model_pricing_candidates(model_id);
            logs.retain(|log| log_pricing_scope_matches(log, &target));
        }

        if logs.is_empty() {
            return Ok(0);
        }

        let tx = conn
            .unchecked_transaction()
            .map_err(|e| AppError::Database(format!("启动用量成本回填事务失败: {e}")))?;

        let mut updated = 0u64;
        let mut pricing_cache = HashMap::new();
        for log in &mut logs {
            if Self::maybe_backfill_log_costs(&tx, log, &mut pricing_cache)? {
                updated += 1;
            }
        }
        tx.commit()
            .map_err(|e| AppError::Database(format!("提交用量成本回填事务失败: {e}")))?;

        if updated > 0 {
            log::info!("已回填 {updated} 条缺失的用量成本");
        }

        Ok(updated)
    }

    /// 尝试为单条 log 回填成本字段。返回是否实际写入（true=已 UPDATE，false=跳过）。
    pub(super) fn maybe_backfill_log_costs(
        conn: &Connection,
        log: &mut RequestLogDetail,
        pricing_cache: &mut HashMap<String, ModelPricing>,
    ) -> Result<bool, AppError> {
        let has_usage = log.input_tokens > 0
            || log.output_tokens > 0
            || log.cache_read_tokens > 0
            || log.cache_creation_tokens > 0;

        if log.cost_complete_raw == Some(true) || !has_usage {
            return Ok(false);
        }

        let pricing = Self::get_log_model_pricing_cached(conn, pricing_cache, log)?;
        let Some(pricing) = pricing else {
            // 无本地定价行时，对历史 cost_complete IS NULL 且缺少必要计费证据的行
            // （如含缓存输入但缺 cache_read 证据，或已写入 *_reported 标志却缺少 input/output 上报，
            // 含 Gemini 仅由 thoughtsTokenCount 填充的 output_reported=0/output_tokens>0 行）
            // 显式降级为 0，避免保留 NULL 在归档或读路径中被误视为已完整计价；
            // 显式零倍率免费行不受此降级影响。
            if log.cost_complete_raw.is_none() {
                let zero_multiplier = rust_decimal::Decimal::from_str(log.cost_multiplier.trim())
                    .map(|m| m.is_zero())
                    .unwrap_or(false);
                let inclusive = crate::services::sql_helpers::is_cache_inclusive_app(&log.app_type)
                    && log.input_token_semantics != INPUT_TOKEN_SEMANTICS_FRESH;
                let missing_cache_evidence = inclusive
                    && log.input_tokens > 0
                    && !log.cache_read_reported
                    && log.cache_read_tokens == 0;
                let has_io_reported_flags = log.input_reported || log.output_reported;
                let missing_io_evidence = (!log.input_reported && log.input_tokens == 0)
                    || (!log.output_reported && log.output_tokens == 0)
                    || (has_io_reported_flags && (!log.input_reported || !log.output_reported));
                if !zero_multiplier && (missing_cache_evidence || missing_io_evidence) {
                    conn.execute(
                        "UPDATE proxy_request_logs SET cost_complete = 0
                         WHERE request_id = ?1 AND cost_complete IS NULL",
                        [&log.request_id],
                    )
                    .map_err(|e| {
                        AppError::Database(format!("无定价时降级历史不完整计价行失败: {e}"))
                    })?;
                    log.cost_complete = false;
                    log.cost_complete_raw = Some(false);
                }
            }
            return Ok(false);
        };
        let legacy_pre_v28_io =
            log.cost_complete_raw.is_none() && !log.input_reported && !log.output_reported;
        let effective_input_reported =
            log.input_reported || (legacy_pre_v28_io && log.input_tokens > 0);
        let effective_output_reported =
            log.output_reported || (legacy_pre_v28_io && log.output_tokens > 0);
        let complete = is_cost_complete(
            &log.app_type,
            log.input_token_semantics,
            CostEvidence {
                input_tokens: log.input_tokens,
                cache_read_tokens: log.cache_read_tokens,
                cache_creation_tokens: log.cache_creation_tokens,
                input_reported: effective_input_reported,
                output_reported: effective_output_reported,
                cache_read_reported: log.cache_read_reported,
                cache_creation_reported: log.cache_creation_reported,
            },
            Some(&pricing),
        );
        if log.cost_complete {
            // 历史 cost_complete IS NULL 且带有正数估算值的行：若在已知定价下不满足
            // 完整证据要求（如含缓存价差但缺 cache_read_reported 或缺 output_reported），
            // 显式降级为 cost_complete = 0，避免 usage_priced_sql / rollup 将估算值误计为已完整计价。
            if log.cost_complete_raw.is_none() && !complete {
                conn.execute(
                    "UPDATE proxy_request_logs SET cost_complete = 0
                     WHERE request_id = ?1 AND cost_complete IS NULL",
                    [&log.request_id],
                )
                .map_err(|e| AppError::Database(format!("降级历史不完整计价行失败: {e}")))?;
                log.cost_complete = false;
                log.cost_complete_raw = Some(false);
            }
            return Ok(false);
        }
        if !complete {
            if log.cost_complete_raw.is_none() {
                conn.execute(
                    "UPDATE proxy_request_logs SET cost_complete = 0
                     WHERE request_id = ?1 AND cost_complete IS NULL",
                    [&log.request_id],
                )
                .map_err(|e| AppError::Database(format!("标记历史不完整计价行失败: {e}")))?;
                log.cost_complete_raw = Some(false);
            }
            return Ok(false);
        }
        let multiplier =
            rust_decimal::Decimal::from_str(&log.cost_multiplier).unwrap_or_else(|e| {
                log::warn!(
                    "历史用量倍率解析失败 request_id={}: {} - {e}",
                    log.request_id,
                    log.cost_multiplier
                );
                rust_decimal::Decimal::ONE
            });

        let million = rust_decimal::Decimal::from(1_000_000u64);

        // 与 CostCalculator::calculate_for_app 保持一致的计算逻辑：
        // 1. 历史 cache-inclusive 行只包含 cache read；新 total 行还包含 cache write。
        // 2. Claude/Anthropic 的 input_tokens 已经是 fresh input，不能再次扣减
        // 3. 各项成本是基础成本（不含倍率），倍率只作用于最终总价
        let cache_inclusive_app =
            crate::services::sql_helpers::is_cache_inclusive_app(log.app_type.as_str());
        let billable_input_tokens =
            if !cache_inclusive_app || log.input_token_semantics == INPUT_TOKEN_SEMANTICS_FRESH {
                log.input_tokens as u64
            } else if log.input_token_semantics == INPUT_TOKEN_SEMANTICS_TOTAL {
                (log.input_tokens as u64)
                    .saturating_sub(log.cache_read_tokens as u64)
                    .saturating_sub(log.cache_creation_tokens as u64)
            } else {
                // v12 and earlier: input included cache reads but excluded cache writes.
                (log.input_tokens as u64).saturating_sub(log.cache_read_tokens as u64)
            };
        let input_cost = rust_decimal::Decimal::from(billable_input_tokens)
            * pricing.input_cost_per_million
            / million;
        let output_cost = rust_decimal::Decimal::from(log.output_tokens as u64)
            * pricing.output_cost_per_million
            / million;
        let cache_read_cost = rust_decimal::Decimal::from(log.cache_read_tokens as u64)
            * pricing.cache_read_cost_per_million
            / million;
        let cache_creation_cost = rust_decimal::Decimal::from(log.cache_creation_tokens as u64)
            * pricing.cache_creation_cost_per_million
            / million;
        // 总成本 = 基础成本之和 × 倍率
        let base_total = input_cost + output_cost + cache_read_cost + cache_creation_cost;
        let total_cost = base_total * multiplier;

        log.input_cost_usd = format!("{input_cost:.6}");
        log.output_cost_usd = format!("{output_cost:.6}");
        log.cache_read_cost_usd = format!("{cache_read_cost:.6}");
        log.cache_creation_cost_usd = format!("{cache_creation_cost:.6}");
        log.total_cost_usd = format!("{total_cost:.6}");

        conn.execute(
            "UPDATE proxy_request_logs
             SET input_cost_usd = ?1,
                 output_cost_usd = ?2,
                 cache_read_cost_usd = ?3,
                 cache_creation_cost_usd = ?4,
                 total_cost_usd = ?5,
                 cost_complete = 1
             WHERE request_id = ?6",
            params![
                log.input_cost_usd,
                log.output_cost_usd,
                log.cache_read_cost_usd,
                log.cache_creation_cost_usd,
                log.total_cost_usd,
                log.request_id
            ],
        )
        .map_err(|e| AppError::Database(format!("更新请求成本失败: {e}")))?;

        log.cost_complete = true;
        log.cost_complete_raw = Some(true);
        Ok(true)
    }

    fn get_model_pricing_cached(
        conn: &Connection,
        cache: &mut HashMap<String, ModelPricing>,
        model: &str,
    ) -> Result<Option<ModelPricing>, AppError> {
        if let Some(info) = cache.get(model) {
            return Ok(Some(info.clone()));
        }

        let row = find_model_pricing_row(conn, model)?;
        let Some((input, output, cache_read, cache_creation)) = row else {
            return Ok(None);
        };

        let pricing = ModelPricing::from_strings(&input, &output, &cache_read, &cache_creation)
            .map_err(|e| AppError::Database(format!("解析模型定价失败: {e}")))?;

        cache.insert(model.to_string(), pricing.clone());
        Ok(Some(pricing))
    }

    fn get_log_model_pricing_cached(
        conn: &Connection,
        cache: &mut HashMap<String, ModelPricing>,
        log: &RequestLogDetail,
    ) -> Result<Option<ModelPricing>, AppError> {
        // 写入时的计价基准已落库（v11+）：回填只按它重算，找不到就保持 0 成本
        // 等补价。不能换用 model/request_model 猜——路由接管 + request 计价模式下
        // 三者可能各不相同（model=上游回显、request_model=客户端别名、
        // pricing_model=实际出站模型），换基准会按错误价格永久固化。
        // 占位符（"" = 未计价错误行 / "unknown"）视同缺失，走历史行逻辑。
        if let Some(pricing_model) = log
            .pricing_model
            .as_deref()
            .filter(|pm| !is_placeholder_pricing_model(pm))
        {
            return Self::get_model_pricing_cached(conn, cache, pricing_model);
        }

        if let Some(pricing) = Self::get_model_pricing_cached(conn, cache, &log.model)? {
            return Ok(Some(pricing));
        }

        // 仅当 model 列是占位符（解析失败留下的 ""/"unknown" 等）时才回退到
        // request_model 定价。model 是真实模型名但缺定价时必须保持 0 成本等待
        // 补价：路由接管下 request_model 是客户端别名（如 claude-sonnet-4-6），
        // 按别名回填会把真实上游模型的 tokens 按错误价格永久固化（行一旦有成本
        // 就不再进入回填范围）。
        if !is_placeholder_pricing_model(&log.model) {
            return Ok(None);
        }

        let Some(request_model) = log.request_model.as_deref() else {
            return Ok(None);
        };
        if request_model == log.model {
            return Ok(None);
        }

        Self::get_model_pricing_cached(conn, cache, request_model)
    }
}
