use super::*;

/// 为 Grok 单轮事件构造位置无关且不受可变计费字段影响的稳定回退哈希。
///
/// 锚定不可变的 `(session_id, raw_timestamp)`（保留完整亚秒精度，不包含 token、api_ms、
/// model_calls、cost_ticks、costIsPartial 等可能随后续快照修正的字段），确保：
/// - 同秒不同毫秒（如 `12:00:00.100Z` 与 `12:00:00.900Z`）绝不落入同一碰撞组；
/// - 前缀截断/rewind 后同一轮次保持相同身份，不会重复入账或劫持兄弟行；
/// - 同一轮次补全 latency/ticks/partial 或从 `unknown` 拆分为 `modelUsage`、
///   甚至后续补出 `prompt_id` 时仍命中同一语义身份。
pub(super) fn grok_event_fallback_fingerprint(session_id: &str, event: &GrokUsageEvent) -> String {
    let mut hasher = Sha256::new();
    hash_length_prefixed(&mut hasher, b"grok-turn-fallback-v3");
    hash_length_prefixed(&mut hasher, session_id.as_bytes());
    hash_length_prefixed(&mut hasher, event.raw_timestamp.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 判定 `request_id` 是否为升级前旧版序号主键 `grok_session:{session_id}:idx<十进制数字>:{model}`（Pass-11 P1 #5）。
/// 严格排除诸如 `idx-current`、`idx_1` 等以 `idx` 开头的真实稳定 `prompt_id`。
pub(super) fn is_genuine_grok_legacy_idx_key(
    request_id: &str,
    session_id: &str,
    model: &str,
) -> bool {
    let prefix = format!("grok_session:{session_id}:idx");
    let suffix = format!(":{model}");
    let Some(rest) = request_id.strip_prefix(&prefix) else {
        return false;
    };
    let Some(digits) = rest.strip_suffix(&suffix) else {
        return false;
    };
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn is_decimal_idx_segment(segment: &str) -> bool {
    segment
        .strip_prefix("idx")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

pub(super) fn is_any_genuine_grok_legacy_idx_key(request_id: &str, session_id: &str) -> bool {
    let sid_prefix = format!("grok_session:{session_id}:");
    let Some(rest) = request_id.strip_prefix(&sid_prefix) else {
        return false;
    };
    let Some((seg, model)) = rest.split_once(':') else {
        return false;
    };
    !model.is_empty() && is_decimal_idx_segment(seg)
}

/// 严格按已知 `(session_id, model)` 边界判定 `request_id` 是否为当前会话系统自动生成的无 ID 回退主键
/// `grok_session:{session_id}:fallback:<64-lowercase-hex>[#<decimal-rank>]:{model}`（Pass-20 P1 #1）。
/// 绝不扫描任意位置的 `:fallback:` 子串，杜绝 `prompt_id == "a:fallback:<64-hex>"` 被误分类为系统生成回退键！
pub(super) fn is_grok_generated_fallback_for_session_and_model(
    request_id: &str,
    session_id: &str,
    model: &str,
) -> bool {
    let prefix = format!("grok_session:{session_id}:fallback:");
    let suffix = format!(":{model}");
    let Some(after_fb) = request_id.strip_prefix(&prefix) else {
        return false;
    };
    let Some(fp_and_rank) = after_fb.strip_suffix(&suffix) else {
        return false;
    };
    split_optional_decimal_rank(fp_and_rank).is_some_and(|fp| is_lower_hex_of_len(fp, 64))
}

/// 为稳定 `(prompt_id, model)` 主键构造单射、不含 `:` 且与生成回退键/旧版 `idx<N>` 命名空间完全不交的编码段
/// （Pass-17 P1 #5 & Pass-20 P2 #1）：
/// - 除含 `:` 或以 `p~` 开头的 `prompt_id` 外，额外保留字面量 `"fallback"` 与 `"idx<十进制>"`，统一编码为 `p~` 前缀，
///   彻底阻断 `(prompt_id="fallback", model="<fp>:M")` 与无 ID 生成键 `grok_session:<sid>:fallback:<fp>:M` 的主键空间碰撞！
pub(super) fn encode_grok_stable_prompt_segment(prompt_id: &str) -> String {
    if !prompt_id.contains(':')
        && !prompt_id.starts_with("p~")
        && prompt_id != "fallback"
        && !is_decimal_idx_segment(prompt_id)
    {
        return prompt_id.to_string();
    }
    let mut out = String::with_capacity(prompt_id.len() + 6);
    out.push_str("p~");
    for ch in prompt_id.chars() {
        match ch {
            '%' => out.push_str("%25"),
            ':' => out.push_str("%3A"),
            _ => out.push(ch),
        }
    }
    out
}

/// 校验 `session_usage_dedup` 中精确归档主键的模型与权属身份是否与预期兼容（Pass-17 P1 #5, Pass-18 P1 #2 & Pass-20 P2 #1）：
/// - 对真实模型稳定主键探针（`expected_has_entry_id && expected_model != "unknown"`），严格要求 `stored_has_entry != 0`；
/// - 若存在显式模型元数据（`grok_session_semantic:` / `grok_session_prune_bound:` / `grok_session_model:`），要求模型名逐字节相等；
/// - 若为升级前无模型元数据的自指键（`clean_sem == request_id`），仅当模型名不含 `:`（即 `rest` 单冒号无歧义）时才允许匹配。
pub(super) fn is_grok_archived_dedup_model_compatible_on_conn(
    conn: &rusqlite::Connection,
    request_id: &str,
    expected_model: &str,
    expected_has_entry_id: bool,
) -> Result<bool, AppError> {
    let stored: Option<(String, i64)> = conn
        .prepare_cached(
            "SELECT semantic_id, has_entry_id FROM session_usage_dedup
             WHERE data_source = 'grok_session' AND request_id = ?1",
        )?
        .query_row([request_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .ok();
    let Some((sem, stored_has_entry)) = stored else {
        return Ok(false);
    };
    if expected_has_entry_id && expected_model != "unknown" && stored_has_entry == 0 {
        return Ok(false);
    }
    let clean = strip_dedup_counter_suffix(&sem);
    if clean.starts_with("grok_session_semantic:")
        || clean.starts_with("grok_session_prune_bound:")
        || clean.starts_with("grok_session_model:")
    {
        Ok(extract_grok_owner_exact_model(request_id, Some(&sem)) == Some(expected_model))
    } else if clean == request_id {
        Ok(!expected_model.contains(':'))
    } else {
        Ok(true)
    }
}

/// 判定 `segment` 是否为 v2 协议 `encode_grok_stable_prompt_segment` 已编码产出的合法 `p~` 段（Pass-21 P1 & P2）：
/// 充要条件：以 `"p~"` 开头、主体非空且不含未转义字面量 `':'`、每个 `'%'` 仅作为精确的 `"%25"` 或 `"%3A"` 出现，
/// 且反转义还原后的原始 `prompt_id` 满足 v2 触发编码的充要条件（含 `':'` 或以 `"p~"` 开头）。
pub(super) fn is_valid_v2_p_tilde_encoded_segment(segment: &str) -> bool {
    let Some(body) = segment.strip_prefix("p~") else {
        return false;
    };
    if body.is_empty() || body.contains(':') {
        return false;
    }
    let mut decoded = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            match (chars.next(), chars.next()) {
                (Some('2'), Some('5')) => decoded.push('%'),
                (Some('3'), Some('A')) => decoded.push(':'),
                _ => return false,
            }
        } else {
            decoded.push(ch);
        }
    }
    decoded.contains(':') || decoded.starts_with("p~")
}

pub(super) fn extract_grok_semantic_base_fp(raw_sem: &str) -> Option<&str> {
    let clean = strip_dedup_counter_suffix(raw_sem);
    let rest = clean
        .strip_prefix("grok_session_semantic:")
        .or_else(|| clean.strip_prefix("grok_session_prune_bound:"))?;
    let (fp_and_rank, _) = rest.split_once(':')?;
    split_optional_decimal_rank(fp_and_rank).filter(|fp| is_lower_hex_of_len(fp, 64))
}

pub(super) fn extract_grok_authoritative_dedup_model(raw_sem: &str) -> Option<&str> {
    let clean = strip_dedup_counter_suffix(raw_sem);
    if let Some(m) = clean.strip_prefix("grok_session_model:") {
        return (!m.is_empty()).then_some(m);
    }
    if let Some(rest) = clean.strip_prefix("grok_session_semantic:") {
        return rest
            .split_once(':')
            .map(|(_, m)| m)
            .filter(|m| !m.is_empty());
    }
    if let Some(rest) = clean.strip_prefix("grok_session_prune_bound:") {
        let (_, after_fp) = rest.split_once(':')?;
        let mut rsplit = after_fp.rsplitn(4, ':');
        let _ccr = rsplit.next()?;
        let _cout = rsplit.next()?;
        let _cin = rsplit.next()?;
        return rsplit.next().filter(|m| !m.is_empty());
    }
    None
}

pub(super) fn merge_preferred_grok_dedup_semantic(
    primary_sem: &str,
    secondary_sem: &str,
) -> String {
    let unit_sep = char::from(31u8);
    let p_clean = strip_dedup_counter_suffix(primary_sem);
    let s_clean = strip_dedup_counter_suffix(secondary_sem);
    let chosen_clean = if p_clean.starts_with("grok_session_semantic:")
        || p_clean.starts_with("grok_session_prune_bound:")
    {
        p_clean
    } else if s_clean.starts_with("grok_session_semantic:")
        || s_clean.starts_with("grok_session_prune_bound:")
    {
        s_clean
    } else {
        p_clean
    };
    let tail = primary_sem
        .split_once(unit_sep)
        .map(|(_, t)| t)
        .or_else(|| secondary_sem.split_once(unit_sep).map(|(_, t)| t));
    match tail {
        Some(t) => format!("{chosen_clean}{unit_sep}{t}"),
        None => chosen_clean.to_string(),
    }
}

pub(super) fn extract_grok_fallback_turn_slot(
    session_id: &str,
    req_id: &str,
    base_fp: &str,
) -> Option<(String, String)> {
    let fb_prefix = format!("grok_session:{session_id}:fallback:");
    let after_fb = req_id.strip_prefix(&fb_prefix)?;
    let (fp_and_rank, model_part) = after_fb.split_once(':')?;
    if model_part.is_empty() {
        return None;
    }
    let matches_fp = if fp_and_rank == base_fp {
        true
    } else if let Some(rank_digits) = fp_and_rank.strip_prefix(&format!("{base_fp}#")) {
        !rank_digits.is_empty() && rank_digits.bytes().all(|b| b.is_ascii_digit())
    } else {
        false
    };
    if !matches_fp {
        return None;
    }
    Some((format!("{fb_prefix}{fp_and_rank}"), model_part.to_string()))
}

pub(super) fn grok_semantic_id_from_fallback_req_id(
    req_id: &str,
    session_id: &str,
    base_fp: &str,
    model: &str,
) -> String {
    let prefix = format!("grok_session:{session_id}:fallback:");
    let suffix = format!(":{model}");
    req_id
        .strip_prefix(&prefix)
        .and_then(|rest| rest.strip_suffix(&suffix))
        .map(|hash_part| format!("grok_session_semantic:{hash_part}:{model}"))
        .unwrap_or_else(|| format!("grok_session_semantic:{base_fp}:{model}"))
}

/// 从 Grok 去重账本行的 `(request_id, semantic_id)` 精确提取模型名（兼容 `\x1f` 计数后缀、大小写敏感且容忍 `prompt_id` 内含冒号：Pass-13 P1 #4 & Pass-14 P1 #13）。
pub(super) fn extract_exact_grok_dedup_model<'a>(
    req_id: &'a str,
    sem_id: &'a str,
    turn_prefix: &str,
) -> Option<&'a str> {
    let clean_sem = strip_dedup_counter_suffix(sem_id);
    if let Some(model) = clean_sem.strip_prefix("grok_session_model:") {
        return (req_id == format!("{turn_prefix}{model}")).then_some(model);
    }
    if let Some(rest) = clean_sem.strip_prefix("grok_session_semantic:") {
        let (_, model) = rest.split_once(':')?;
        return (req_id == format!("{turn_prefix}{model}")).then_some(model);
    }
    if let Some(rest) = clean_sem.strip_prefix("grok_session_prune_bound:") {
        let (_, after_fp) = rest.split_once(':')?;
        let mut rsplit = after_fp.rsplitn(4, ':');
        let _ccr = rsplit.next()?;
        let _cout = rsplit.next()?;
        let _cin = rsplit.next()?;
        let model = rsplit.next()?;
        return (req_id == format!("{turn_prefix}{model}")).then_some(model);
    }
    if clean_sem == req_id {
        let model = req_id.strip_prefix(turn_prefix)?;
        return (!model.is_empty() && !model.contains(':')).then_some(model);
    }
    None
}
