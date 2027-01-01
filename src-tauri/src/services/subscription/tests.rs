#![cfg(test)]
use super::*;

#[test]
fn managed_quota_recognizes_only_closed_plans_and_real_windows() {
    let mut details = QuotaDetails::default();
    let body = serde_json::from_value(serde_json::json!({
        "plan_type":"plus",
        "rate_limit":{"primary_window":{"used_percent":12,"limit_window_seconds":18000},
                      "secondary_window":{"used_percent":58,"limit_window_seconds":604800}}
    }))
    .unwrap();
    let quota = codex_usage_quota(body, "codex_oauth", &mut details);
    assert_eq!(details.plan, Some("ChatGPT Plus"));
    assert_eq!(quota.tiers[0].name, "five_hour");
    assert_eq!(quota.tiers[1].name, "seven_day");
    for plan in [
        serde_json::json!("unexpected raw account"),
        serde_json::json!({"secret":"value"}),
        serde_json::Value::Null,
    ] {
        let body = serde_json::from_value(serde_json::json!({"plan_type":plan})).unwrap();
        let quota = codex_usage_quota(body, "codex_oauth", &mut details);
        assert_eq!(details.plan, None);
        assert!(quota.tiers.is_empty());
    }
    let before = chrono::Utc::now().timestamp();
    let response = http::Response::builder()
        .status(429)
        .header("Retry-After", "35")
        .body("")
        .unwrap();
    details.observe_rate_limit(&response.into());
    assert!(details.retry_at.unwrap() >= before + 35);
}

#[test]
fn codex_reset_credits_count_only_unexpired_available() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-10-04T00:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let raw = br#"{
            "available_count": 9,
            "credits": [
                {"id":"a","reset_type":"weekly","status":"available","granted_at":"2026-09-20T00:00:00Z","expires_at":"2026-10-20T00:00:00Z"},
                {"id":"b","reset_type":"weekly","status":"available","granted_at":"2026-09-01T00:00:00Z","expires_at":"2026-10-03T00:00:00Z"},
                {"id":"c","reset_type":"weekly","status":"redeemed","granted_at":"2026-09-01T00:00:00Z","expires_at":"2026-10-30T00:00:00Z"},
                {"id":"d","reset_type":"weekly","status":"available","granted_at":"2026-09-01T00:00:00Z","expires_at":null},
                {"id":"e","reset_type":"weekly","status":"available","granted_at":"2026-09-25T00:00:00.123Z","expires_at":"2026-10-08T12:00:00.123Z"}
            ]
        }"#;
    let credits = parse_codex_reset_credits(raw, now).unwrap();
    // b 已过期、c 已用掉；剩下按到期先后，不过期的排最后
    assert_eq!(credits.expires_at.len(), 3);
    assert!(credits.expires_at[0]
        .as_deref()
        .unwrap()
        .starts_with("2026-10-08T12:00:00.123"));
    assert!(credits.expires_at[1]
        .as_deref()
        .unwrap()
        .starts_with("2026-10-20"));
    assert_eq!(credits.expires_at[2], None);
}

#[test]
fn codex_reset_credits_empty_and_malformed() {
    let now = chrono::Utc::now();
    let empty = parse_codex_reset_credits(br#"{"available_count":0,"credits":[]}"#, now);
    assert_eq!(empty.unwrap().expires_at.len(), 0);
    assert!(parse_codex_reset_credits(b"<html>", now).is_none());
    // 新序列化的字段对旧缓存是可选的
    let quota: SubscriptionQuota = serde_json::from_str(
        r#"{"tool":"codex","credentialStatus":"valid","credentialMessage":null,
                "success":true,"tiers":[],"extraUsage":null,"error":null,"queriedAt":1}"#,
    )
    .unwrap();
    assert!(quota.reset_credits.is_none());
    assert!(quota.credits_balance.is_none());
}

#[test]
fn codex_credits_balance_from_usage_response() {
    let parse = |raw: &str| {
        let body: CodexUsageResponse = serde_json::from_str(raw).unwrap();
        body.credits.as_ref().and_then(parse_codex_credits_balance)
    };
    // 实测形状：balance 是字符串
    assert_eq!(
        parse(
            r#"{"credits":{"has_credits":true,"unlimited":false,"overage_limit_reached":false,
                    "balance":"62500","approx_local_messages":[15625,81250]}}"#
        ),
        Some(62500.0)
    );
    assert_eq!(
        parse(r#"{"credits":{"has_credits":true,"unlimited":false,"balance":42.5}}"#),
        Some(42.5)
    );
    // 只有明确测得的有限零余额才是零。旧命令序列化时继续省略零值。
    assert_eq!(
        parse(r#"{"credits":{"has_credits":true,"unlimited":false,"balance":"0"}}"#),
        Some(0.0)
    );
    assert_eq!(
        parse(r#"{"credits":{"has_credits":true,"unlimited":true,"balance":"10"}}"#),
        None
    );
    assert_eq!(
        parse(r#"{"credits":{"has_credits":false,"unlimited":false,"balance":"10"}}"#),
        None
    );
    assert_eq!(parse(r#"{"credits":{"has_credits":true}}"#), None);
    assert_eq!(parse(r#"{"credits":"weird","rate_limit":null}"#), None);
    assert_eq!(parse(r#"{}"#), None);
}

/// 和 codex-rs `compute_store_key` 同一算法：路径不存在时按原样算，存在时先规范化
/// （符号链接和它指向的目录是同一个账户）。
#[cfg(target_os = "macos")]
#[test]
fn codex_keychain_account_matches_codex() {
    assert_eq!(
        codex_keychain_account(std::path::Path::new("/nonexistent/codex-home")),
        "cli|b5d85b424b15c4d9"
    );

    let dir = tempfile::TempDir::new().unwrap();
    let real = dir.path().join("codex-home");
    std::fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert_eq!(codex_keychain_account(&link), codex_keychain_account(&real));
}

#[test]
fn claude_expired_access_token_with_live_refresh_token_is_refresh_pending() {
    let past = now_millis() - 60_000;
    let future = now_millis() + 3_600_000;
    let status = |entry: serde_json::Value| {
        parse_claude_credentials_json(&serde_json::json!({ "claudeAiOauth": entry }).to_string()).1
    };

    assert!(matches!(
        status(serde_json::json!({
            "accessToken": "a", "expiresAt": past,
            "refreshToken": "r", "refreshTokenExpiresAt": future
        })),
        CredentialStatus::RefreshPending
    ));
    // 旧版凭据没有刷新令牌的过期时间：有刷新令牌就按能刷新算。
    assert!(matches!(
        status(serde_json::json!({
            "accessToken": "a", "expiresAt": past, "refreshToken": "r"
        })),
        CredentialStatus::RefreshPending
    ));
    // 刷新令牌也过期了 / 根本没有：真的要重新登录。
    assert!(matches!(
        status(serde_json::json!({
            "accessToken": "a", "expiresAt": past,
            "refreshToken": "r", "refreshTokenExpiresAt": past
        })),
        CredentialStatus::Expired
    ));
    assert!(matches!(
        status(serde_json::json!({ "accessToken": "a", "expiresAt": past })),
        CredentialStatus::Expired
    ));
    assert!(matches!(
        status(serde_json::json!({
            "accessToken": "a", "expiresAt": future, "refreshToken": "r"
        })),
        CredentialStatus::Valid
    ));
}

fn scoped_limit(model: &str, percent: f64) -> serde_json::Value {
    serde_json::json!({
        "kind": "weekly_scoped",
        "group": "weekly",
        "percent": percent,
        "resets_at": "2026-09-12T00:00:00Z",
        "is_active": true,
        "scope": { "model": { "id": null, "display_name": model }, "surface": null }
    })
}

#[test]
fn claude_quota_preserves_legacy_windows_and_extra_usage() {
    let quota = parse_claude_quota(&serde_json::json!({
        "five_hour": { "utilization": 12.0, "resets_at": "2026-09-09T15:00:00Z" },
        "seven_day": { "utilization": 25.0, "resets_at": null },
        "seven_day_opus": { "utilization": 8.0 },
        "seven_day_sonnet": null,
        "other_window": { "utilization": 4.0 },
        "extra_usage": { "is_enabled": true, "monthly_limit": 100.0,
            "used_credits": 9.0, "utilization": 9.0, "currency": "USD" }
    }));
    assert!(quota.success);
    assert_eq!(quota.tool, "claude");
    assert_eq!(
        quota
            .tiers
            .iter()
            .map(|t| (t.name.as_str(), t.utilization))
            .collect::<Vec<_>>(),
        vec![
            (TIER_FIVE_HOUR, 12.0),
            (TIER_SEVEN_DAY, 25.0),
            (TIER_SEVEN_DAY_OPUS, 8.0),
            ("other_window", 4.0)
        ]
    );
    assert_eq!(
        quota.tiers[0].resets_at.as_deref(),
        Some("2026-09-09T15:00:00Z")
    );
    let extra = quota.extra_usage.unwrap();
    assert!(extra.is_enabled);
    assert_eq!(extra.used_credits, Some(9.0));
    assert_eq!(extra.monthly_limit, Some(100.0));
    assert_eq!(extra.currency.as_deref(), Some("USD"));
}

#[test]
fn claude_quota_adds_fable_from_limits_array() {
    let quota = parse_claude_quota(&serde_json::json!({
        "five_hour": { "utilization": 12.0 },
        "seven_day": { "utilization": 25.0 },
        "seven_day_opus": null,
        "seven_day_sonnet": null,
        "limits": [scoped_limit("Fable", 37.5)]
    }));
    assert_eq!(quota.tiers.len(), 3);
    let tier = &quota.tiers[2];
    assert_eq!(tier.name, TIER_SEVEN_DAY_FABLE);
    assert_eq!(tier.utilization, 37.5);
    assert_eq!(tier.resets_at.as_deref(), Some("2026-09-12T00:00:00Z"));
    // 前端与缓存使用同一份 camelCase 数据，无需额外字段。
    let serialized = serde_json::to_value(&quota).unwrap();
    assert_eq!(serialized["tiers"][2]["resetsAt"], "2026-09-12T00:00:00Z");
}

#[test]
fn claude_quota_scoped_windows_override_legacy_and_deduplicate() {
    let mut fable = scoped_limit("  fAbLe  ", 0.0);
    fable["is_active"] = serde_json::json!(false);
    fable["resets_at"] = serde_json::Value::Null;
    let quota = parse_claude_quota(&serde_json::json!({
        "seven_day_fable": { "utilization": 80.0, "resets_at": "2026-09-11T00:00:00Z" },
        "seven_day_opus": { "utilization": 20.0 },
        "seven_day_sonnet": { "utilization": 30.0 },
        "limits": [scoped_limit("Sonnet", 5.0), fable, scoped_limit("Fable", 90.0), scoped_limit("Opus", 6.0)]
    }));
    assert_eq!(
        quota
            .tiers
            .iter()
            .map(|t| (t.name.as_str(), t.utilization))
            .collect::<Vec<_>>(),
        vec![
            (TIER_SEVEN_DAY_FABLE, 0.0),
            (TIER_SEVEN_DAY_OPUS, 6.0),
            (TIER_SEVEN_DAY_SONNET, 5.0)
        ]
    );
    assert_eq!(quota.tiers[0].resets_at, None);
}

#[test]
fn claude_quota_skips_invalid_or_unrelated_scoped_rows() {
    let valid = scoped_limit("Fable", 37.0);
    let mut invalid = vec![serde_json::Value::Null, serde_json::json!("invalid")];
    for (pointer, value) in [
        ("/kind", serde_json::json!("spend")),
        ("/group", serde_json::json!("daily")),
        ("/percent", serde_json::Value::Null),
        ("/percent", serde_json::json!("37")),
        ("/percent", serde_json::json!(-1)),
        ("/resets_at", serde_json::json!(123)),
        ("/scope/model/display_name", serde_json::Value::Null),
        ("/scope/model/display_name", serde_json::json!("Unknown")),
        ("/scope/surface", serde_json::json!("claude_code")),
    ] {
        let mut row = valid.clone();
        *row.pointer_mut(pointer).unwrap() = value;
        invalid.push(row);
    }
    let mut body = serde_json::json!({
        "five_hour": { "utilization": 12.0 },
        "seven_day_fable": { "utilization": 8.0 },
        "limits": invalid
    });
    let fallback = parse_claude_quota(&body);
    assert_eq!(fallback.tiers.len(), 2);
    assert_eq!(fallback.tiers[1].utilization, 8.0);
    body["limits"].as_array_mut().unwrap().push(valid);
    let quota = parse_claude_quota(&body);
    assert_eq!(quota.tiers.len(), 2);
    assert_eq!(quota.tiers[0].utilization, 12.0);
    assert_eq!(quota.tiers[1].utilization, 37.0);
}

#[test]
fn claude_quota_does_not_invent_missing_fable_usage() {
    for limits in [
        serde_json::Value::Null,
        serde_json::json!([]),
        serde_json::json!({}),
    ] {
        let quota = parse_claude_quota(&serde_json::json!({
            "five_hour": { "utilization": 12.0 },
            "limits": limits
        }));
        assert_eq!(quota.tiers.len(), 1);
        assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    }
    let quota =
        parse_claude_quota(&serde_json::json!({ "limits": [scoped_limit("Fable", 100.0)] }));
    assert_eq!(quota.tiers.len(), 1);
    assert_eq!(quota.tiers[0].name, TIER_SEVEN_DAY_FABLE);
    assert_eq!(quota.tiers[0].utilization, 100.0);
}

#[test]
fn window_seconds_map_to_expected_tier_names() {
    // 官方特例窗口
    assert_eq!(window_seconds_to_tier_name(18000), TIER_FIVE_HOUR);
    assert_eq!(window_seconds_to_tier_name(604800), TIER_SEVEN_DAY);
    // Codex 免费方案的次要窗口是 30 天（30 * 24 * 3600 = 2_592_000 秒）。
    // 前端 TIER_I18N_KEYS 与 tray 月分组都需要认得 "30_day"，见 #3651。
    assert_eq!(window_seconds_to_tier_name(2_592_000), TIER_THIRTY_DAY);
    // 其他窗口按小时/天回退命名
    assert_eq!(window_seconds_to_tier_name(3600), "1_hour");
    assert_eq!(window_seconds_to_tier_name(86400), "1_day");
}
