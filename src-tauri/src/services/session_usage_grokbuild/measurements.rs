use super::*;

/// 提取某主键本次快照观测序列相对于终端计数元组 `T` 的「离开 `T` 并再次折返至 `T` 的游程摘要序列」（Pass-28 P1 #1 & Pass-29 P1 #1）：
/// - 先对相邻相等元组做游程去重得到 `runs = [r_0, ..., r_{L-1}]`，其中 `T = r_{L-1}`；
/// - 收集 `runs` 中所有等于 `T` 的位置 `i_0 < i_1 < ... < i_b = L - 1`，对每段非 `T` 折返区间 `runs[i_{k-1}+1 .. i_k]` 计算 16 位十六进制 SHA-256 摘要；
/// - 单纯截断旧前缀（如 `[100, 140] -> [140]` 或 `[100, 140, 100] -> [100]`）、恢复旧前缀、前置重复观测（`[100, 100, 140]`）与尾部等计数心跳追加
///   均只产生已提交折返序列的**后缀（suffix）**，绝不误触发重新计价或抹除历史完整价格；
/// - 而自落库后真实新追加的 `A -> B -> A` 折返会在序列尾部新增非后缀摘要，精确触发测量重置！
const GROK_MAX_STORED_EXCURSIONS: usize = 256;

pub(super) fn compute_grok_obs_excursions(
    tuples: &[(u32, u32, u32)],
) -> ((u32, u32, u32), usize, Vec<String>) {
    let mut runs: Vec<(u32, u32, u32)> = Vec::with_capacity(tuples.len());
    for &t in tuples {
        if runs.last().copied() != Some(t) {
            runs.push(t);
        }
    }
    let terminal = runs.last().copied().unwrap_or((0, 0, 0));
    let t_positions: Vec<usize> = runs
        .iter()
        .enumerate()
        .filter_map(|(idx, &r)| (r == terminal).then_some(idx))
        .collect();
    let total_excursions = t_positions.len().saturating_sub(1);
    let start_win = total_excursions.saturating_sub(GROK_MAX_STORED_EXCURSIONS);
    let mut excursions: Vec<String> = Vec::with_capacity(total_excursions - start_win);
    for win in t_positions.windows(2).skip(start_win) {
        let slice = &runs[win[0] + 1..win[1]];
        let mut hasher = Sha256::new();
        hash_length_prefixed(&mut hasher, b"grok-obs-excursion-v2");
        for &(cin, cout, ccr) in slice {
            hasher.update(cin.to_le_bytes());
            hasher.update(cout.to_le_bytes());
            hasher.update(ccr.to_le_bytes());
        }
        let full_hex = format!("{:x}", hasher.finalize());
        excursions.push(full_hex[..16].to_string());
    }
    (terminal, total_excursions, excursions)
}

pub(super) fn encode_grok_obs_excursion_sig(
    terminal: (u32, u32, u32),
    total_excursions: usize,
    excursions: &[String],
) -> String {
    format!(
        "{}:{}:{}|{total_excursions}|{}",
        terminal.0,
        terminal.1,
        terminal.2,
        excursions.join(",")
    )
}

type GrokObsExcursionSig = ((u32, u32, u32), usize, Vec<String>);

pub(super) fn parse_grok_obs_excursion_sig(raw: &str) -> Option<GrokObsExcursionSig> {
    if let Some(legacy_tail) = raw.strip_prefix("0|") {
        let mut sp = legacy_tail.split(':');
        let cin = sp.next()?.parse::<u32>().ok()?;
        let cout = sp.next()?.parse::<u32>().ok()?;
        let ccr = sp.next()?.parse::<u32>().ok()?;
        if sp.next().is_none() {
            return Some(((cin, cout, ccr), 0, Vec::new()));
        }
    }
    let (tuple_part, rest_part) = raw.split_once('|')?;
    let mut sp = tuple_part.split(':');
    let cin = sp.next()?.parse::<u32>().ok()?;
    let cout = sp.next()?.parse::<u32>().ok()?;
    let ccr = sp.next()?.parse::<u32>().ok()?;
    if sp.next().is_some() {
        return None;
    }
    if let Some((count_part, exc_part)) = rest_part.split_once('|') {
        let total_count = count_part.parse::<usize>().ok()?;
        let excursions = if exc_part.is_empty() {
            Vec::new()
        } else {
            exc_part.split(',').map(str::to_string).collect()
        };
        Some(((cin, cout, ccr), total_count, excursions))
    } else {
        let excursions = if rest_part.is_empty() {
            Vec::new()
        } else {
            rest_part.split(',').map(str::to_string).collect()
        };
        let total_count = excursions.len();
        Some(((cin, cout, ccr), total_count, excursions))
    }
}

/// 按与 `insert_grok_session_entry_on_conn` SQL UPSERT 完全同构的证据规则折叠同一稳定主键的重复观测（Pass-26 P1 #1 & Pass-27 P1 #1/#2）：
/// - 当截断后的 `(input, output, cached)` 计数发生真实变化时，以新观测重置计费与上报证据，并置位 `had_counter_change = true`
///   以便在 `A -> B -> A` 计数折返时将该重置穿透至最终 UPSERT，杜绝折返前的旧证据回流；
/// - 当计数未变时，取各 `*_reported` 证据布尔值的并集（`MAX`），保留已完成计价的金额或首个非零部分下界自报 ticks，并更新 `api_ms` 与 `model_calls`。
pub(super) fn fold_grok_repeated_measurement(
    model: &str,
    pricing: Option<&crate::proxy::usage::calculator::ModelPricing>,
    prev: (GrokCounters, bool, bool),
    next: (GrokCounters, bool),
) -> (GrokCounters, bool, bool) {
    let clamp = |v: u64| v.min(u32::MAX as u64) as u32;
    let (p_in, p_out, p_cr) = (
        clamp(prev.0.input),
        clamp(prev.0.output),
        clamp(prev.0.cached),
    );
    let (n_in, n_out, n_cr) = (
        clamp(next.0.input),
        clamp(next.0.output),
        clamp(next.0.cached),
    );
    let prev_partial = prev.1 || prev.0.cost_partial;
    let next_partial = next.1 || next.0.cost_partial;
    if (p_in, p_out, p_cr) != (n_in, n_out, n_cr) {
        let mut out = next.0;
        out.cost_partial = next_partial;
        return (out, next_partial, true);
    }

    let is_obs_complete = |t: &GrokCounters, is_part: bool| -> bool {
        let auth_up = t.cost_ticks > 0 && !is_part;
        if auth_up {
            return true;
        }
        let u = TokenUsage {
            input_tokens: p_in,
            output_tokens: p_out,
            cache_read_tokens: p_cr,
            cache_creation_tokens: 0,
            input_reported: t.input_reported,
            output_reported: t.output_reported,
            cache_read_reported: t.cache_read_reported,
            cache_creation_reported: false,
            model: Some(model.to_string()),
            message_id: None,
        };
        is_cost_complete(
            "grokbuild",
            INPUT_TOKEN_SEMANTICS_TOTAL,
            CostEvidence::from_usage(&u),
            pricing,
        )
    };
    let prev_complete = is_obs_complete(&prev.0, prev_partial);
    let next_complete = is_obs_complete(&next.0, next_partial);
    let use_next_cost = (!prev_complete && next_complete)
        || (!prev_complete && prev.0.cost_ticks == 0 && next.0.cost_ticks > 0);
    let (chosen_ticks, chosen_partial) = if use_next_cost {
        (next.0.cost_ticks, next_partial)
    } else {
        (prev.0.cost_ticks, prev_partial)
    };
    let merged = GrokCounters {
        input_reported: prev.0.input_reported || next.0.input_reported,
        output_reported: prev.0.output_reported || next.0.output_reported,
        cache_read_reported: prev.0.cache_read_reported || next.0.cache_read_reported,
        input: next.0.input,
        output: next.0.output,
        cached: next.0.cached,
        api_ms: next.0.api_ms,
        model_calls: next.0.model_calls,
        cost_ticks: chosen_ticks,
        cost_partial: chosen_partial,
    };
    (merged, chosen_partial, prev.2)
}

/// 从 updates.jsonl 内容解析出全部逐轮用量事件（保持文件顺序）
pub(super) fn parse_grok_usage_events(content: &str) -> Vec<GrokUsageEvent> {
    let mut events = Vec::new();

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if record.get("method").and_then(|v| v.as_str()) != Some("_x.ai/session/update") {
            continue;
        }
        let update = record.get("params").and_then(|p| p.get("update"));
        // 只认 turn_completed（实测全体带 usage 的事件均为此类；判别字段是
        // sessionUpdate，serde internally-tagged）。字段缺失时向后兼容放行，
        // 但显式标为其它类型的事件即使带 usage 也不导入——中途快照若与轮末
        // 事件并存，双导会双算。
        let kind = update
            .and_then(|u| u.get("sessionUpdate"))
            .and_then(|v| v.as_str());
        if kind.is_some() && kind != Some("turn_completed") {
            continue;
        }
        let Some(usage) = update
            .and_then(|u| u.get("usage"))
            .filter(|u| u.is_object())
        else {
            continue;
        };
        // 沉降窗与接管守卫都依赖事件时刻，没有时间戳的事件无法安全导入。
        let Some((created_at, raw_timestamp)) = parse_event_timestamp(record.get("timestamp"))
        else {
            continue;
        };

        let prompt_id = update
            .and_then(|u| u.get("prompt_id"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let mut per_model: Vec<(String, GrokCounters)> = usage
            .get("modelUsage")
            .and_then(|m| m.as_object())
            .map(|map| {
                map.iter()
                    .map(|(model, counters)| (model.clone(), parse_grok_counters(counters)))
                    .collect()
            })
            .unwrap_or_default();
        if per_model.is_empty() {
            // 缺 modelUsage 时退回顶层逐轮值；模型名未知，交由查价层兜底。
            per_model.push(("unknown".to_string(), parse_grok_counters(usage)));
        }
        // modelUsage 是 JSON object，遍历序不保证稳定；排序保证插入顺序
        // 与日志在多次重扫间确定。
        per_model.sort_by(|a, b| a.0.cmp(&b.0));

        events.push(GrokUsageEvent {
            created_at,
            raw_timestamp,
            prompt_id,
            cost_is_partial: usage
                .get("costIsPartial")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            per_model,
        });
    }

    events
}

fn parse_grok_counters(value: &serde_json::Value) -> GrokCounters {
    let get = |key: &str| value.get(key).and_then(|v| v.as_u64()).unwrap_or(0);
    GrokCounters {
        input_reported: value
            .get("inputTokens")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        output_reported: value
            .get("outputTokens")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        cache_read_reported: value
            .get("cachedReadTokens")
            .and_then(serde_json::Value::as_u64)
            .is_some(),
        input: get("inputTokens"),
        output: get("outputTokens"),
        cached: get("cachedReadTokens"),
        api_ms: get("apiDurationMs"),
        model_calls: get("modelCalls"),
        cost_ticks: get("costUsdTicks"),
        cost_partial: value
            .get("costIsPartial")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    }
}

/// updates.jsonl 顶层 `timestamp` 实测为数字 epoch 秒（勿与 summary.json 的
/// RFC3339 字符串混淆）；同时支持毫秒/纳秒整数、浮点秒与 RFC3339 字符串，
/// 并返回 `(epoch_secs, "{secs}.{nanos:09}")` 以保留完整亚秒精度供回退指纹区分同秒轮次。
fn parse_event_timestamp(value: Option<&serde_json::Value>) -> Option<(i64, String)> {
    let value = value?;
    if let Some(n) = value.as_i64() {
        let (secs, nanos) = if n > 100_000_000_000_000 {
            (
                n.div_euclid(1_000_000_000),
                n.rem_euclid(1_000_000_000) as u32,
            )
        } else if n > 100_000_000_000 {
            (
                n.div_euclid(1_000),
                (n.rem_euclid(1_000) * 1_000_000) as u32,
            )
        } else {
            (n, 0u32)
        };
        return Some((secs, format!("{secs}.{nanos:09}")));
    }
    if let Some(f) = value.as_f64().filter(|f| f.is_finite()) {
        let secs_f = if f > 100_000_000_000_000.0 {
            f / 1_000_000_000.0
        } else if f > 100_000_000_000.0 {
            f / 1_000.0
        } else {
            f
        };
        let secs = secs_f.floor() as i64;
        let nanos = ((secs_f - secs as f64) * 1_000_000_000.0)
            .round()
            .clamp(0.0, 999_999_999.0) as u32;
        return Some((secs, format!("{secs}.{nanos:09}")));
    }
    value
        .as_str()
        .and_then(|ts| chrono::DateTime::parse_from_rfc3339(ts).ok())
        .map(|dt| {
            let secs = dt.timestamp();
            let nanos = dt.timestamp_subsec_nanos();
            (secs, format!("{secs}.{nanos:09}"))
        })
}
