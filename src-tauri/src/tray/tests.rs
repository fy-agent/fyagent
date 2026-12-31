#![cfg(test)]
use super::{
    format_script_summary, format_subscription_summary, format_usage_suffix, managed_subscription,
    provider_uses_official_subscription, tray_usage_source, ManagedAuthProvider, TrayUsageSource,
    TRAY_ID, TRAY_SECTIONS,
};
use crate::app_config::AppType;
use crate::provider::{Provider, UsageData, UsageResult};
use crate::services::subscription::{
    CredentialStatus, QuotaTier, SubscriptionQuota, TIER_FIVE_HOUR, TIER_GEMINI_FLASH,
    TIER_GEMINI_FLASH_LITE, TIER_GEMINI_PRO, TIER_MONTHLY, TIER_SEVEN_DAY, TIER_SEVEN_DAY_FABLE,
    TIER_SEVEN_DAY_OPUS, TIER_SEVEN_DAY_SONNET, TIER_THIRTY_DAY, TIER_WEEKLY_LIMIT,
};
use crate::services::usage_cache::UsageCache;

#[test]
fn tray_id_is_unique_to_app() {
    assert_eq!(TRAY_ID, "fyagent");
    assert_ne!(TRAY_ID, "main");
}

fn codex_provider(account_id: Option<&str>, enabled: Option<bool>) -> Provider {
    serde_json::from_value(serde_json::json!({
        "id": "managed-codex",
        "name": "Managed Codex",
        "settingsConfig": {"auth": {}, "config": ""},
        "category": "official",
        "meta": {
            "authBinding": account_id.map(|id| serde_json::json!({
                "source": "managed_account",
                "authProvider": "codex_oauth",
                "accountId": id
            })),
            "usage_script": enabled.map(|enabled| serde_json::json!({
                "enabled": enabled,
                "language": "javascript",
                "code": "",
                "templateType": "official_subscription"
            }))
        }
    }))
    .unwrap()
}

#[test]
fn managed_codex_legacy_official_binding_uses_the_managed_reading() {
    let p = codex_provider(Some(" old-explicit "), None);
    assert!(!p.uses_subscription_proxy());
    assert_eq!(
        managed_subscription(&p),
        Some((ManagedAuthProvider::Openai, "old-explicit".into()))
    );
    assert_eq!(
        managed_subscription(&codex_provider(None, Some(true))),
        None
    );
}

#[test]
fn managed_subscription_tray_requires_an_explicit_matching_account() {
    let mut p = codex_provider(Some("bound"), None);
    let meta = p.meta.as_mut().unwrap();
    meta.provider_type = Some("codex_oauth".into());
    assert_eq!(
        managed_subscription(&p),
        Some((ManagedAuthProvider::Openai, "bound".into()))
    );
    p.meta.as_mut().unwrap().provider_type = Some("xai_oauth".into());
    assert_eq!(managed_subscription(&p), None);
    p.meta
        .as_mut()
        .unwrap()
        .auth_binding
        .as_mut()
        .unwrap()
        .auth_provider = Some("xai_oauth".into());
    assert_eq!(
        managed_subscription(&p),
        Some((ManagedAuthProvider::Xai, "bound".into()))
    );
}

#[test]
fn managed_codex_quota_stays_out_of_the_app_wide_tray_cache() {
    let provider = |id| codex_provider(id, Some(true));
    assert!(!provider_uses_official_subscription(&provider(Some(
        "account-1"
    ))));
    assert!(provider_uses_official_subscription(&provider(None)));
}

#[test]
fn managed_codex_tray_refresh_respects_binding_and_usage_toggle() {
    for enabled in [Some(true), None] {
        let provider = codex_provider(Some("account-1"), enabled);
        assert_eq!(
            tray_usage_source(&AppType::Codex, &provider),
            Some(TrayUsageSource::Managed(
                ManagedAuthProvider::Openai,
                "account-1".to_string()
            ))
        );
    }
    let disabled = codex_provider(Some("account-1"), Some(false));
    assert_eq!(tray_usage_source(&AppType::Codex, &disabled), None);

    let mut fixed = codex_provider(Some("account-1"), Some(true));
    fixed.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
    assert_eq!(
        tray_usage_source(&AppType::Codex, &fixed),
        Some(TrayUsageSource::Managed(
            ManagedAuthProvider::Openai,
            "account-1".to_string()
        ))
    );
    assert_eq!(
        tray_usage_source(&AppType::Codex, &codex_provider(None, Some(true))),
        Some(TrayUsageSource::Script)
    );
    let mut legacy = codex_provider(Some(" account-1 "), None);
    legacy.category = None;
    assert_eq!(
        tray_usage_source(&AppType::Codex, &legacy),
        Some(TrayUsageSource::Managed(
            ManagedAuthProvider::Openai,
            "account-1".to_string()
        ))
    );
}

#[test]
fn managed_codex_tray_uses_bound_account_after_switch_or_rebind() {
    let cache = UsageCache::new();
    let first = codex_provider(Some("account-1"), Some(true));
    let mut second = codex_provider(Some("account-2"), Some(true));
    second.id = "second-provider".to_string();
    let readings = std::cell::RefCell::new(std::collections::HashMap::new());
    let label = |provider: &Provider| {
        format_usage_suffix(
            &cache,
            &AppType::Codex,
            provider,
            &provider.id,
            |kind, id| {
                assert_eq!(kind, ManagedAuthProvider::Openai);
                readings.borrow().get(id).cloned()
            },
        )
    };
    cache.put_subscription(
        AppType::Codex,
        make_quota("codex", true, vec![tier(TIER_FIVE_HOUR, 99.0)]),
    );
    cache.put_script(
        AppType::Codex,
        first.id.clone(),
        usage_result(true, vec![usage_data(Some(TIER_FIVE_HOUR), 99.0)]),
    );
    cache.put_codex_oauth(
        "account-1".into(),
        make_quota("codex_oauth", true, vec![tier(TIER_FIVE_HOUR, 12.0)]),
    );
    assert_eq!(label(&first).as_deref(), Some(" · 暂不可查"));
    readings
        .borrow_mut()
        .insert("account-1", "已过时 · 5 小时剩余 88%".to_string());
    assert_eq!(label(&first).as_deref(), Some(" · 已过时 · 5 小时剩余 88%"));
    assert_eq!(label(&second).as_deref(), Some(" · 暂不可查"));
    readings
        .borrow_mut()
        .insert("account-2", "7 天剩余 75%".to_string());
    assert_eq!(label(&second).as_deref(), Some(" · 7 天剩余 75%"));
    second.id = first.id.clone();
    readings
        .borrow_mut()
        .insert("account-1", "5 小时剩余 60%".to_string());
    assert_eq!(label(&second).as_deref(), Some(" · 7 天剩余 75%"));
    assert_eq!(label(&first).as_deref(), Some(" · 5 小时剩余 60%"));
    let disabled = codex_provider(Some("account-2"), Some(false));
    assert_eq!(label(&disabled), None);
    assert_eq!(label(&second).as_deref(), Some(" · 7 天剩余 75%"));
    readings.borrow_mut().remove("account-2");
    assert_eq!(label(&second).as_deref(), Some(" · 暂不可查"));
    assert_eq!(label(&first).as_deref(), Some(" · 5 小时剩余 60%"));
}

#[test]
fn native_codex_tray_still_uses_cli_subscription() {
    let cache = UsageCache::new();
    let mut native = codex_provider(None, Some(true));
    native.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
    cache.put_codex_oauth(
        "account-1".to_string(),
        make_quota("codex_oauth", true, vec![tier(TIER_FIVE_HOUR, 12.0)]),
    );
    cache.put_subscription(
        AppType::Codex,
        make_quota("codex", true, vec![tier(TIER_FIVE_HOUR, 25.0)]),
    );
    assert_eq!(
        format_usage_suffix(&cache, &AppType::Codex, &native, &native.id, |_, _| panic!(
            "unbound native account must stay on CLI"
        ))
        .as_deref(),
        Some(" · 🟢 h25%")
    );
}

#[test]
fn locale_maps_traditional_chinese_variants_to_zh_tw() {
    use super::map_locale_to_tray_language;
    for locale in [
        "zh-TW",
        "zh-HK",
        "zh-MO",
        "zh-Hant",
        "zh-Hant-TW",
        "zh-hant-hk",
    ] {
        assert_eq!(
            map_locale_to_tray_language(locale),
            "zh-TW",
            "expected {locale} -> zh-TW"
        );
    }
}

#[test]
fn locale_maps_simplified_chinese_variants_to_zh() {
    use super::map_locale_to_tray_language;
    for locale in ["zh", "zh-CN", "zh-SG", "zh-Hans", "zh-Hans-CN"] {
        assert_eq!(
            map_locale_to_tray_language(locale),
            "zh",
            "expected {locale} -> zh"
        );
    }
}

#[test]
fn locale_maps_japanese_and_english() {
    use super::map_locale_to_tray_language;
    assert_eq!(map_locale_to_tray_language("ja-JP"), "ja");
    assert_eq!(map_locale_to_tray_language("ja"), "ja");
    assert_eq!(map_locale_to_tray_language("en-US"), "en");
    assert_eq!(map_locale_to_tray_language("en"), "en");
}

#[test]
fn locale_unknown_falls_back_to_zh() {
    use super::map_locale_to_tray_language;
    // 与前端 getInitialLanguage 的默认值保持一致。
    for locale in ["de-DE", "fr", "ko-KR", ""] {
        assert_eq!(
            map_locale_to_tray_language(locale),
            "zh",
            "expected {locale} -> zh (default)"
        );
    }
}

#[test]
fn tray_sections_include_grokbuild_provider_switching() {
    let section = TRAY_SECTIONS
        .iter()
        .find(|section| section.app_type == AppType::GrokBuild)
        .expect("Grok Build tray section should exist");

    assert_eq!(section.prefix, "grokbuild_");
    assert_eq!(section.empty_id, "grokbuild_empty");
    assert_eq!(section.header_label, "Grok Build");
}

fn make_quota(tool: &str, success: bool, tiers: Vec<QuotaTier>) -> SubscriptionQuota {
    SubscriptionQuota {
        tool: tool.to_string(),
        credential_status: CredentialStatus::Valid,
        credential_message: None,
        success,
        tiers,
        extra_usage: None,
        error: None,
        queried_at: Some(0),
        credits_balance: None,
        reset_credits: None,
    }
}

fn tier(name: &str, utilization: f64) -> QuotaTier {
    QuotaTier {
        name: name.to_string(),
        utilization,
        resets_at: None,
        used_value_usd: None,
        max_value_usd: None,
    }
}

#[test]
fn claude_summary_uses_h_and_w_labels() {
    let quota = make_quota(
        "claude",
        true,
        vec![tier("five_hour", 9.0), tier("seven_day", 27.0)],
    );
    let s = format_subscription_summary(&quota).expect("should format");
    assert!(s.contains("h9%"), "expected h9% in {s}");
    assert!(s.contains("w27%"), "expected w27% in {s}");
}

#[test]
fn claude_fable_summary_keeps_weekly_total_and_model_limit_separate() {
    let quota = make_quota(
        "claude",
        true,
        vec![
            tier(TIER_FIVE_HOUR, 12.0),
            tier(TIER_SEVEN_DAY, 25.0),
            tier(TIER_SEVEN_DAY_FABLE, 95.0),
        ],
    );
    assert_eq!(
        format_subscription_summary(&quota).as_deref(),
        Some("🔴 h12% w25% Fable95%")
    );
    // 模板查询扁平化后的 UsageData 也必须生成相同摘要。
    let result = usage_result(
        true,
        vec![
            usage_data(Some(TIER_FIVE_HOUR), 12.0),
            usage_data(Some(TIER_SEVEN_DAY), 25.0),
            usage_data(Some(TIER_SEVEN_DAY_FABLE), 95.0),
        ],
    );
    assert_eq!(
        format_script_summary(&result),
        format_subscription_summary(&quota)
    );
}

#[test]
fn claude_fable_summary_shows_unused_model_limit() {
    let quota = make_quota("claude", true, vec![tier(TIER_SEVEN_DAY_FABLE, 0.0)]);
    assert_eq!(
        format_subscription_summary(&quota).as_deref(),
        Some("🟢 Fable0%")
    );
}

#[test]
fn gemini_summary_uses_p_and_f_labels() {
    let quota = make_quota(
        "gemini",
        true,
        vec![tier("gemini_pro", 15.0), tier("gemini_flash", 42.0)],
    );
    let s = format_subscription_summary(&quota).expect("should format");
    assert!(s.contains("p15%"), "expected p15% in {s}");
    assert!(s.contains("f42%"), "expected f42% in {s}");
}

#[test]
fn gemini_summary_includes_all_three_tiers() {
    let quota = make_quota(
        "gemini",
        true,
        vec![
            tier("gemini_pro", 5.0),
            tier("gemini_flash", 42.0),
            tier("gemini_flash_lite", 80.0),
        ],
    );
    let s = format_subscription_summary(&quota).expect("should format");
    assert!(s.contains("p5%"), "expected p5% in {s}");
    assert!(s.contains("f42%"), "expected f42% in {s}");
    assert!(s.contains("l80%"), "expected l80% in {s}");
}

#[test]
fn gemini_summary_lite_only_still_renders() {
    // flash_lite 如果是 API 返回的唯一 tier，仍应显示（避免前端 footer 能看到、
    // 托盘空白的不对称）。
    let quota = make_quota("gemini", true, vec![tier("gemini_flash_lite", 80.0)]);
    let s = format_subscription_summary(&quota).expect("should format");
    assert!(s.contains("l80%"), "expected l80% in {s}");
}

#[test]
fn codex_summary_thirty_day_only_still_renders() {
    // Codex 免费方案的唯一 tier 是 30 天窗口。前端 footer 已能显示（TIER_I18N_KEYS
    // 有 "30_day"），托盘也必须能显示——否则就是这条不变量要防的非对称：footer
    // 能看到、托盘却空白。30_day 归入 "m" 月分组。见 #3651。
    let quota = make_quota("codex", true, vec![tier(TIER_THIRTY_DAY, 85.0)]);
    let s = format_subscription_summary(&quota).expect("should format");
    assert!(s.contains("m85%"), "expected m85% in {s}");
}

#[test]
fn gemini_summary_emoji_reflects_highest_tier_including_lite() {
    // lite 是利用率最高的那条 → emoji 必须是红色，不能被 pro/flash 掩盖。
    let quota = make_quota(
        "gemini",
        true,
        vec![
            tier("gemini_pro", 10.0),
            tier("gemini_flash", 20.0),
            tier("gemini_flash_lite", 95.0),
        ],
    );
    let s = format_subscription_summary(&quota).unwrap();
    assert!(
        s.starts_with("\u{1F534}"),
        "expected red emoji (lite worst) in {s}"
    );
}

#[test]
fn worst_emoji_reflects_highest_utilization() {
    // 🔴 = \u{1F534}; 任一 tier ≥ 90% 时预期显示红色。
    let quota = make_quota(
        "claude",
        true,
        vec![tier("five_hour", 10.0), tier("seven_day", 95.0)],
    );
    let s = format_subscription_summary(&quota).unwrap();
    assert!(s.starts_with("\u{1F534}"), "expected red emoji in {s}");
}

#[test]
fn subscription_summary_week_aliases_use_highest_utilization() {
    let quota = make_quota(
        "claude",
        true,
        vec![
            tier(TIER_FIVE_HOUR, 10.0),
            tier(TIER_SEVEN_DAY_OPUS, 20.0),
            tier(TIER_SEVEN_DAY_SONNET, 95.0),
        ],
    );
    let s = format_subscription_summary(&quota).unwrap();
    assert!(s.contains("w95%"), "expected w95% in {s}");
    assert!(s.starts_with("\u{1F534}"), "expected red emoji in {s}");
}

#[test]
fn failure_quota_returns_none() {
    let quota = make_quota("claude", false, vec![tier("five_hour", 50.0)]);
    assert!(format_subscription_summary(&quota).is_none());
}

#[test]
fn unknown_tiers_return_none() {
    let quota = make_quota("claude", true, vec![tier("one_hour", 80.0)]);
    assert!(format_subscription_summary(&quota).is_none());
}

#[test]
fn gemini_without_any_known_tiers_returns_none() {
    // 完全没有 pro/flash/flash_lite 三种 tier 的退化响应 → None。
    let quota = make_quota("gemini", true, vec![tier("some_future_tier", 80.0)]);
    assert!(format_subscription_summary(&quota).is_none());
}

fn usage_data(plan_name: Option<&str>, utilization: f64) -> UsageData {
    UsageData {
        plan_name: plan_name.map(String::from),
        extra: None,
        is_valid: Some(true),
        invalid_message: None,
        total: Some(100.0),
        used: Some(utilization),
        remaining: Some(100.0 - utilization),
        unit: Some("%".to_string()),
    }
}

fn usage_result(success: bool, data: Vec<UsageData>) -> UsageResult {
    UsageResult {
        success,
        data: if data.is_empty() { None } else { Some(data) },
        error: None,
    }
}

#[test]
fn script_summary_token_plan_two_tiers() {
    let r = usage_result(
        true,
        vec![
            usage_data(Some(TIER_FIVE_HOUR), 12.0),
            usage_data(Some(TIER_WEEKLY_LIMIT), 80.0),
        ],
    );
    let s = format_script_summary(&r).expect("should format");
    assert!(s.contains("h12%"), "expected h12% in {s}");
    assert!(s.contains("w80%"), "expected w80% in {s}");
    assert!(s.starts_with("\u{1F7E0}"), "expected orange emoji in {s}");
}

#[test]
fn script_summary_token_plan_worst_drives_emoji() {
    let r = usage_result(
        true,
        vec![
            usage_data(Some(TIER_FIVE_HOUR), 20.0),
            usage_data(Some(TIER_WEEKLY_LIMIT), 95.0),
        ],
    );
    let s = format_script_summary(&r).unwrap();
    assert!(s.starts_with("\u{1F534}"), "expected red emoji in {s}");
}

#[test]
fn script_summary_token_plan_five_hour_only() {
    let r = usage_result(true, vec![usage_data(Some(TIER_FIVE_HOUR), 8.0)]);
    let s = format_script_summary(&r).expect("should format");
    assert!(s.contains("h8%"), "expected h8% in {s}");
    assert!(
        !s.contains("plan_name"),
        "plan_name should not leak into label: {s}"
    );
}

#[test]
fn script_summary_token_plan_weekly_only() {
    let r = usage_result(true, vec![usage_data(Some(TIER_WEEKLY_LIMIT), 50.0)]);
    let s = format_script_summary(&r).expect("should format");
    assert!(s.contains("w50%"), "expected w50% in {s}");
}

#[test]
fn script_summary_token_plan_volcengine_three_tiers_with_monthly() {
    // 火山方舟 Agent Plan 回 5h/周/月三档，托盘应包含 m（月）窗口，
    // 不再静默丢弃。
    let r = usage_result(
        true,
        vec![
            usage_data(Some(TIER_FIVE_HOUR), 25.0),
            usage_data(Some(TIER_WEEKLY_LIMIT), 30.0),
            usage_data(Some(TIER_MONTHLY), 42.0),
        ],
    );
    let s = format_script_summary(&r).expect("should format");
    assert!(s.contains("h25%"), "expected h25% in {s}");
    assert!(s.contains("w30%"), "expected w30% in {s}");
    assert!(s.contains("m42%"), "expected m42% in {s}");
}

#[test]
fn script_summary_token_plan_monthly_only_renders_label_not_raw_name() {
    // 仅月窗口激活时不应回落到原始 "monthly" 机器名，而是走 m 标签。
    let r = usage_result(true, vec![usage_data(Some(TIER_MONTHLY), 60.0)]);
    let s = format_script_summary(&r).expect("should format");
    assert!(s.contains("m60%"), "expected m60% in {s}");
    assert!(
        !s.contains("monthly"),
        "raw tier name should not leak into label: {s}"
    );
}

#[test]
fn script_summary_official_subscription_claude_uses_h_and_w_labels() {
    let r = usage_result(
        true,
        vec![
            usage_data(Some(TIER_FIVE_HOUR), 12.0),
            usage_data(Some(TIER_SEVEN_DAY), 80.0),
        ],
    );
    let s = format_script_summary(&r).expect("should format");
    assert!(s.contains("h12%"), "expected h12% in {s}");
    assert!(s.contains("w80%"), "expected w80% in {s}");
    assert!(
        !s.contains(TIER_SEVEN_DAY),
        "tier machine name should not leak into label: {s}"
    );
}

#[test]
fn script_summary_week_aliases_use_highest_utilization() {
    let r = usage_result(
        true,
        vec![
            usage_data(Some(TIER_FIVE_HOUR), 10.0),
            usage_data(Some(TIER_SEVEN_DAY_OPUS), 20.0),
            usage_data(Some(TIER_SEVEN_DAY_SONNET), 95.0),
        ],
    );
    let s = format_script_summary(&r).unwrap();
    assert!(s.contains("w95%"), "expected w95% in {s}");
    assert!(s.starts_with("\u{1F534}"), "expected red emoji in {s}");
}

#[test]
fn script_summary_official_subscription_gemini_uses_short_labels() {
    let r = usage_result(
        true,
        vec![
            usage_data(Some(TIER_GEMINI_PRO), 15.0),
            usage_data(Some(TIER_GEMINI_FLASH), 42.0),
            usage_data(Some(TIER_GEMINI_FLASH_LITE), 80.0),
        ],
    );
    let s = format_script_summary(&r).expect("should format");
    assert!(s.contains("p15%"), "expected p15% in {s}");
    assert!(s.contains("f42%"), "expected f42% in {s}");
    assert!(s.contains("l80%"), "expected l80% in {s}");
    assert!(
        !s.contains("gemini_"),
        "Gemini tier machine names should not leak into label: {s}"
    );
}

#[test]
fn script_summary_single_bucket_fallback_with_plan_name() {
    let r = usage_result(true, vec![usage_data(Some("Copilot Pro"), 40.0)]);
    let s = format_script_summary(&r).expect("should format");
    assert!(s.contains("Copilot Pro"), "expected plan name in {s}");
    assert!(s.contains("40%"), "expected 40% in {s}");
    assert!(
        !s.contains("h40%"),
        "must not relabel non-token-plan data as h: {s}"
    );
}

#[test]
fn script_summary_single_bucket_fallback_without_plan_name() {
    let r = usage_result(true, vec![usage_data(None, 15.0)]);
    let s = format_script_summary(&r).expect("should format");
    assert_eq!(s, "\u{1F7E2} 15%", "expected emoji + pct only, got {s}");
}

#[test]
fn script_summary_failure_returns_none() {
    let r = usage_result(false, vec![usage_data(Some(TIER_FIVE_HOUR), 12.0)]);
    assert!(format_script_summary(&r).is_none());
}

#[test]
fn script_summary_empty_data_returns_none() {
    let r = usage_result(true, vec![]);
    assert!(format_script_summary(&r).is_none());
}
