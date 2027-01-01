#![cfg(test)]
use super::*;

#[test]
fn missing_measurements_and_invalid_endpoints_are_unavailable() {
    assert!(matches!(
        detect_provider("https://api.kimi.ai/coding/v1"),
        Some(CodingPlanProvider::KimiGlobal)
    ));
    assert!(super::super::kimi_tier(&json!({"limit": 20}), "5h").is_none());
    assert_eq!(
        super::super::kimi_tier(&json!({"limit": 20, "remaining": 0}), "5h")
            .unwrap()
            .utilization,
        100.0
    );
    assert!(parse_afp_tiers(&json!({"AFPFiveHour":{"Quota":10}})).is_empty());
    assert!(parse_coding_plan_tiers(&json!({"QuotaUsage":[{"Level":"weekly"}]})).is_empty());
    for url in [
        "https://example.com/open.bigmodel.cn",
        "https://api.kimi.com.example/coding",
        "http://zenmux.ai",
        "https://opencode.ai/zen/gope",
    ] {
        assert!(detect_provider(url).is_none());
    }
    assert_eq!(
        zhipu_quota_base("https://api.z.ai/open.bigmodel.cn"),
        "https://api.z.ai"
    );
}

#[test]
fn minimax_cn_detects_current_and_legacy_hosts() {
    for base_url in [
        "https://api.minimax.cn/v1",
        "https://API.MINIMAX.CN/anthropic",
        "https://api.minimaxi.com/v1",
    ] {
        assert!(matches!(
            detect_provider(base_url),
            Some(CodingPlanProvider::MiniMaxCn)
        ));
    }
    assert!(matches!(
        detect_provider("https://api.minimax.io/v1"),
        Some(CodingPlanProvider::MiniMaxEn)
    ));
    assert!(detect_provider("https://api.minimax.cn.example.com/v1").is_none());
    assert!(detect_provider("https://api.minimax.io.example.com/v1").is_none());
}

#[test]
fn command_code_detects_both_provider_base_variants() {
    assert!(matches!(
        detect_provider("https://api.commandcode.ai/provider"),
        Some(CodingPlanProvider::CommandCode)
    ));
    assert!(matches!(
        detect_provider("https://api.commandcode.ai/provider/v1"),
        Some(CodingPlanProvider::CommandCode)
    ));
    assert!(detect_provider("https://commandcode.ai/provider").is_none());
}

#[test]
fn command_code_maps_balance_and_window_limits() {
    let credits = json!({
        "credits": {
            "planId": "provider",
            "monthlyCredits": 12.5,
            "purchasedCredits": 3.0,
            "freeCredits": 0.5,
            "windowLimits": {
                "limited": true,
                "fiveHour": {
                    "used": 4.0,
                    "cap": 14.0,
                    "resetAt": "2026-09-12T18:00:00.000Z"
                },
                "weekly": {
                    "used": 12.0,
                    "cap": 40.0,
                    "resetAt": "2026-09-16T00:00:00.000Z"
                }
            }
        }
    });
    let subscription = json!({
        "data": {
            "planId": "goat",
            "status": "active",
            "currentPeriodStart": "2026-09-01T00:00:00.000Z",
            "currentPeriodEnd": "2026-10-01T00:00:00.000Z"
        }
    });
    let summary = json!({ "totalCost": 7.0 });

    let quota = parse_command_code_quota(&credits, Some(&subscription), &summary);

    assert!(quota.success);
    assert!(matches!(quota.credential_status, CredentialStatus::Valid));
    assert_eq!(quota.credential_message.as_deref(), Some("goat"));
    assert_eq!(quota.tiers.len(), 3);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert!((quota.tiers[0].utilization - (4.0 / 14.0 * 100.0)).abs() < 1e-9);
    assert_eq!(
        quota.tiers[0].resets_at.as_deref(),
        Some("2026-09-12T18:00:00.000Z")
    );
    assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
    assert!((quota.tiers[1].utilization - 30.0).abs() < 1e-9);
    assert_eq!(quota.tiers[2].name, TIER_MONTHLY);
    assert!((quota.tiers[2].utilization - (7.0 / 23.0 * 100.0)).abs() < 1e-9);
    assert_eq!(quota.tiers[2].used_value_usd, None);
    assert_eq!(quota.tiers[2].max_value_usd, None);
    assert_eq!(
        quota.tiers[2].resets_at.as_deref(),
        Some("2026-10-01T00:00:00.000Z")
    );
}

#[test]
fn command_code_parses_real_goat_subscription_shape() {
    let credits = json!({
        "credits": {
            "belowThreshold": false,
            "creditThreshold": 0,
            "monthlyCredits": 70,
            "purchasedCredits": 0,
            "freeCredits": 0
        },
        "windowLimits": {
            "limited": true,
            "exceeded": null,
            "fiveHour": {
                "used": 0,
                "cap": 14,
                "exceeded": false,
                "resetAt": 0
            },
            "weekly": {
                "used": 0,
                "cap": 35,
                "exceeded": false,
                "resetAt": 0
            }
        }
    });
    let subscription = json!({
        "success": true,
        "data": {
            "status": "active",
            "currentPeriodStart": "2026-09-13T01:01:27.000Z",
            "currentPeriodEnd": "2026-10-13T01:01:27.000Z",
            "planId": "individual-goat"
        }
    });
    let summary = json!({
        "totalCost": 0,
        "periodBasis": "billing-period"
    });

    let quota = parse_command_code_quota(&credits, Some(&subscription), &summary);

    assert!(quota.success);
    assert!(matches!(quota.credential_status, CredentialStatus::Valid));
    assert_eq!(quota.credential_message.as_deref(), Some("individual-goat"));
    assert_eq!(quota.tiers.len(), 3);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert!((quota.tiers[0].utilization - 0.0).abs() < 1e-9);
    assert!(quota.tiers[0].resets_at.is_none());
    assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
    assert!((quota.tiers[1].utilization - 0.0).abs() < 1e-9);
    assert!(quota.tiers[1].resets_at.is_none());
    assert_eq!(quota.tiers[2].name, TIER_MONTHLY);
    assert!((quota.tiers[2].utilization - 0.0).abs() < 1e-9);
    assert_eq!(quota.tiers[2].used_value_usd, None);
    assert_eq!(quota.tiers[2].max_value_usd, None);
    assert_eq!(
        quota.tiers[2].resets_at.as_deref(),
        Some("2026-10-13T01:01:27.000Z")
    );
}

#[test]
fn command_code_pay_as_you_go_has_balance_without_subscription() {
    let credits = json!({
        "credits": {
            "planId": "provider",
            "monthlyCredits": 0,
            "purchasedCredits": 18.25,
            "freeCredits": 0,
            "windowLimits": { "limited": false }
        }
    });

    let quota = parse_command_code_quota(
        &credits,
        None,
        &json!({
            "totalCost": 0
        }),
    );

    assert!(quota.success);
    assert_eq!(quota.credential_message.as_deref(), Some("provider"));
    assert_eq!(quota.tiers.len(), 1);
    assert_eq!(quota.tiers[0].name, TIER_MONTHLY);
    assert_eq!(quota.tiers[0].used_value_usd, None);
    assert_eq!(quota.tiers[0].max_value_usd, None);
    assert!(quota.tiers[0].resets_at.is_none());
}

#[test]
fn command_code_skips_malformed_windows() {
    let credits = json!({
        "credits": {
            "monthlyCredits": 1,
            "purchasedCredits": 0,
            "freeCredits": 0,
            "windowLimits": {
                "limited": true,
                "fiveHour": { "used": 1, "cap": 0 },
                "weekly": { "used": 1, "cap": 10, "resetAt": "2026-09-16T00:00:00Z" }
            }
        }
    });

    let quota = parse_command_code_quota(
        &credits,
        None,
        &json!({
            "totalCost": 1
        }),
    );

    assert!(quota.success);
    assert_eq!(quota.tiers.len(), 2);
    assert_eq!(quota.tiers[0].name, TIER_WEEKLY_LIMIT);
    assert_eq!(quota.tiers[1].name, TIER_MONTHLY);
}

#[test]
fn command_code_missing_credits_is_deterministic_error() {
    let quota = parse_command_code_quota(&json!({}), None, &json!({}));
    assert!(!quota.success);
    assert!(quota
        .error
        .expect("error")
        .contains("Missing 'credits' field"));
}

#[test]
fn command_code_missing_total_cost_is_deterministic_error() {
    let quota = parse_command_code_quota(&json!({ "credits": {} }), None, &json!({}));

    assert!(!quota.success);
    assert!(quota
        .error
        .expect("error")
        .contains("Missing 'totalCost' field"));
}

#[tokio::test]
async fn command_code_401_maps_to_expired_credentials() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) = spawn_once_server(Some(http_response("401 Unauthorized", "{}")));

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("auth failure must be deterministic");

    assert!(!quota.success);
    assert!(matches!(quota.credential_status, CredentialStatus::Expired));
    assert!(quota
        .error
        .expect("error")
        .contains("Authentication failed (HTTP 401"));
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_403_is_reported_with_body() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) = spawn_once_server(Some(http_response(
        "403 Forbidden",
        r#"{"error":{"code":"upgrade_required"}}"#,
    )));

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("403 must be deterministic");

    assert!(!quota.success);
    assert!(quota.error.expect("error").contains("HTTP 403"));
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_429_is_reported_as_deterministic_error() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) =
        spawn_once_server(Some(http_response("429 Too Many Requests", "slow down")));

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("non-2xx must remain a deterministic result");

    assert!(!quota.success);
    assert!(quota.error.expect("error").contains("HTTP 429"));
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_invalid_json_is_deterministic_parse_error() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) = spawn_once_server(Some(http_response("200 OK", "not-json")));

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("invalid JSON must be deterministic");

    assert!(!quota.success);
    assert!(quota
        .error
        .expect("error")
        .contains("Failed to parse response"));
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_subscription_transient_is_err() {
    ensure_no_proxy_for_loopback();
    let responses = vec![
        Some(http_response(
            "200 OK",
            r#"{"success":true,"user":{"id":"u-1"},"org":{"id":"org-1"}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"credits":{"monthlyCredits":70,"purchasedCredits":0,"freeCredits":0},"windowLimits":{"limited":true,"fiveHour":{"used":0,"cap":14},"weekly":{"used":0,"cap":35}}}"#,
        )),
        None,
    ];
    let (base_url, _, handle) = spawn_sequence_server(responses);

    query_command_code_at(&base_url, "k")
        .await
        .expect_err("subscription 传输失败必须返回 Err，不能降级成无订阅");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_summary_transient_is_err() {
    ensure_no_proxy_for_loopback();
    let responses = vec![
        Some(http_response(
            "200 OK",
            r#"{"success":true,"user":{"id":"u-1"},"org":{"id":"org-1"}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"credits":{"monthlyCredits":70,"purchasedCredits":0,"freeCredits":0},"windowLimits":{"limited":true,"fiveHour":{"used":0,"cap":14},"weekly":{"used":0,"cap":35}}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"success":true,"data":{"status":"active","currentPeriodStart":"2026-09-13T01:01:27.000Z","currentPeriodEnd":"2026-10-13T01:01:27.000Z","planId":"individual-goat"}}"#,
        )),
        None,
    ];
    let (base_url, _, handle) = spawn_sequence_server(responses);

    query_command_code_at(&base_url, "k")
        .await
        .expect_err("summary 传输失败必须返回 Err，不能把已用量降级成 0");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_summary_http_error_is_deterministic() {
    ensure_no_proxy_for_loopback();
    let responses = vec![
        Some(http_response(
            "200 OK",
            r#"{"success":true,"user":{"id":"u-1"},"org":{"id":"org-1"}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"credits":{"monthlyCredits":70,"purchasedCredits":0,"freeCredits":0},"windowLimits":{"limited":true,"fiveHour":{"used":0,"cap":14},"weekly":{"used":0,"cap":35}}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"success":true,"data":{"status":"active","currentPeriodStart":"2026-09-13T01:01:27.000Z","currentPeriodEnd":"2026-10-13T01:01:27.000Z","planId":"individual-goat"}}"#,
        )),
        Some(http_response("500 Internal Server Error", "{}")),
    ];
    let (base_url, _, handle) = spawn_sequence_server(responses);

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("summary 非 2xx 必须是确定性结果");
    assert!(!quota.success);
    assert!(quota.error.expect("error").contains("HTTP 500"));
    handle.join().expect("server thread");
}

#[tokio::test]
async fn command_code_queries_all_four_alpha_endpoints_in_order() {
    ensure_no_proxy_for_loopback();
    let responses = vec![
        Some(http_response(
            "200 OK",
            r#"{"success":true,"user":{"id":"u-1"},"org":{"id":"org-1"}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"credits":{"belowThreshold":false,"creditThreshold":0,"monthlyCredits":70,"purchasedCredits":0,"freeCredits":0},"windowLimits":{"limited":true,"exceeded":null,"fiveHour":{"used":0,"cap":14,"exceeded":false,"resetAt":0},"weekly":{"used":0,"cap":35,"exceeded":false,"resetAt":0}}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"success":true,"data":{"status":"active","currentPeriodStart":"2026-09-13T01:01:27.000Z","currentPeriodEnd":"2026-10-13T01:01:27.000Z","planId":"individual-goat"}}"#,
        )),
        Some(http_response(
            "200 OK",
            r#"{"totalCost":0,"periodBasis":"billing-period"}"#,
        )),
    ];
    let (base_url, captured_paths, handle) = spawn_sequence_server(responses);

    let quota = query_command_code_at(&base_url, "k")
        .await
        .expect("完整链路必须返回成功");

    let paths = captured_paths.lock().unwrap().clone();
    assert_eq!(
        paths,
        vec![
            "/alpha/whoami?limits=1",
            "/alpha/billing/credits?orgId=org-1",
            "/alpha/billing/subscriptions?orgId=org-1",
            "/alpha/usage/summary?since=2026-09-13T01%3A01%3A27.000Z&orgId=org-1"
        ]
    );
    assert!(quota.success);
    assert_eq!(quota.tiers.len(), 3);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(quota.tiers[2].name, TIER_MONTHLY);
    handle.join().expect("server thread");
}

#[test]
fn opencode_go_detects_both_base_variants_but_not_zen() {
    // claude/claude-desktop 预设 base 是 /zen/go，codex/opencode/pi 是
    // /zen/go/v1，两档都要命中；Zen 按量版（/zen/v1）无用量 API，不得命中。
    assert!(matches!(
        detect_provider("https://opencode.ai/zen/go"),
        Some(CodingPlanProvider::OpencodeGo)
    ));
    assert!(matches!(
        detect_provider("https://opencode.ai/zen/go/v1"),
        Some(CodingPlanProvider::OpencodeGo)
    ));
    assert!(detect_provider("https://opencode.ai/zen/v1").is_none());
}

#[test]
fn opencode_go_three_windows_map_to_known_tiers() {
    let body = json!({
        "usage": {
            "rolling": { "status": "ok", "percent": 37, "resetsAt": "2026-08-26T14:12:03.000Z" },
            "weekly":  { "status": "ok", "percent": 62, "resetsAt": "2026-08-31T00:00:00.000Z" },
            "monthly": { "status": "rate-limited", "percent": 100, "resetsAt": "2026-09-11T00:00:00.000Z" }
        }
    });
    let tiers = parse_opencode_go_tiers(&body);
    assert_eq!(tiers.len(), 3);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 37.0);
    assert_eq!(
        tiers[0].resets_at.as_deref(),
        Some("2026-08-26T14:12:03.000Z")
    );
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 62.0);
    assert_eq!(tiers[2].name, TIER_MONTHLY);
    assert_eq!(tiers[2].utilization, 100.0);
}

#[test]
fn opencode_go_zero_percent_drops_placeholder_reset_time() {
    // percent==0 时上游 resetsAt 是 now+窗口时长的占位值（整窗早已清零），
    // 不能当真实重置时刻展示倒计时。
    let body = json!({
        "usage": {
            "rolling": { "status": "ok", "percent": 0, "resetsAt": "2026-08-26T15:00:00.000Z" }
        }
    });
    let tiers = parse_opencode_go_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].utilization, 0.0);
    assert!(tiers[0].resets_at.is_none());
}

#[test]
fn opencode_go_partial_windows_skip_malformed() {
    // 防御：未文档化端点上线当天就改过形态——坏窗口跳过、好窗口保留，
    // percent 兼容字符串数字。
    let body = json!({
        "usage": {
            "rolling": { "status": "ok" },
            "weekly":  { "status": "ok", "percent": "12" },
            "monthly": null
        }
    });
    let tiers = parse_opencode_go_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[0].utilization, 12.0);
}

#[test]
fn opencode_go_legacy_flat_shape_returns_empty() {
    // 2026-08-11 上线当天仅存在 53 分钟的旧扁平形态：不兼容，返回空
    // 由调用方按「响应形态不认识」报错。
    let body = json!({
        "useBalance": false,
        "rollingUsage": { "status": "ok", "usagePercent": 37, "resetInSec": 3600 }
    });
    assert!(parse_opencode_go_tiers(&body).is_empty());
}

#[test]
fn zhipu_new_plan_two_tiers_sorted_by_reset_time() {
    // 新套餐：两条 TOKENS_LIMIT，nextResetTime 较近的归 five_hour、较远的归 weekly_limit。
    // 故意把"周限"放数组前面，验证不依赖输入顺序。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "percentage": 53.0, "nextResetTime": 2_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 44.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TIME_LIMIT",   "percentage":  7.0 },
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 44.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 53.0);
}

#[test]
fn zhipu_old_plan_single_tier_falls_back_to_five_hour() {
    // 老套餐（2026-02-12 前订阅）：仅一条 TOKENS_LIMIT，无周限。
    let data = json!({
        "limits": [
            {
                "type": "TOKENS_LIMIT",
                "percentage": 2.0,
                "nextResetTime": 1_774_967_594_803_i64
            },
            { "type": "TIME_LIMIT", "percentage": 0.0 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 2.0);
}

#[test]
fn zhipu_no_token_limits_returns_empty() {
    let data = json!({ "limits": [{ "type": "TIME_LIMIT", "percentage": 5.0 }] });
    assert!(parse_zhipu_token_tiers(&data).is_empty());
}

#[test]
fn zhipu_missing_reset_time_is_five_hour_when_weekly_has_reset() {
    // 真实反馈：5 小时桶为 0% 时可能没有 nextResetTime；每周桶带 reset。
    // 这种形态不能按 reset 升序把每周桶误判为 five_hour。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "percentage": 25.0, "nextResetTime": 2_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 0.0 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 0.0);
    assert!(tiers[0].resets_at.is_none());
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 25.0);
    assert!(tiers[1].resets_at.is_some());
}

#[test]
fn zhipu_type_is_case_insensitive() {
    // 防御性：上游若把 "TOKENS_LIMIT" 改成 "tokens_limit"（仅大小写变化）仍能识别。
    // 注意：分隔符差异（如 "TokensLimit" 去掉下划线）不在兼容范围。
    let data = json!({
        "limits": [
            { "type": "tokens_limit", "percentage": 12.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "Tokens_Limit", "percentage": 34.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 12.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 34.0);
}

#[test]
fn zhipu_unreported_percentage_is_omitted_but_reported_zero_is_retained() {
    // 不完整的窗口不能把真实窗口挤出展示。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "percentage": "invalid", "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": null,      "nextResetTime": 2_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 0 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].utilization, 0.0);
    assert!(tiers[0].resets_at.is_none());
}

#[test]
fn zhipu_extreme_percentage_values_pass_through() {
    // 负数 / 超 100 不做范围裁剪——下游渲染层负责显示策略，解析层只负责忠实搬运。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "percentage": -5.0,  "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 150.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].utilization, -5.0);
    assert_eq!(tiers[1].utilization, 150.0);
}

#[test]
fn zhipu_unit_field_overrides_reset_order_when_weekly_resets_sooner() {
    // 真实案例（issue #3036，2026-06-10 再次复现）：每周周期末尾，周桶比
    // 5 小时桶更早重置。官网真实值：5h 用 1%（约 5h 后重置）、每周用 42%
    // （约 1h 后重置）。旧逻辑按 reset 升序必然标反，unit 字段须优先。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "unit": 6, "number": 7, "percentage": 42.0, "nextResetTime": 1_000_003_600_000_i64 },
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 1.0,  "nextResetTime": 1_000_018_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 1.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 42.0);
}

#[test]
fn zhipu_weekly_unit_six_number_one_variant() {
    // z.ai 也观测过 (unit:6, number:1) 表示每周窗口（按"1 周"计），
    // 分类只看 unit，number 取值不影响。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "unit": 6, "number": 1, "percentage": 30.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 10.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 10.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 30.0);
}

#[test]
fn zhipu_partial_unit_fields_fill_remaining_slot() {
    // 只有周桶带 unit 时，缺 unit 的另一条应填入剩下的 five_hour 槽位，
    // 即便它的 reset 更晚——显式分类结果不受时间排序干扰。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "unit": 6, "number": 7, "percentage": 42.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 1.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 1.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 42.0);
}

#[test]
fn zhipu_unknown_unit_values_fall_back_to_reset_order() {
    // 未识别的 unit 枚举值不猜语义，整体回落旧的重置时间启发式。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "unit": 9, "percentage": 44.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "unit": 9, "percentage": 53.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 44.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 53.0);
}

#[test]
fn zhipu_duplicate_unit_classification_fills_other_slot() {
    // 防御性：两条都标成 5 小时窗（上游异常）时，第一条占 five_hour，
    // 第二条降级走兜底填入 weekly，保证不丢数据也不 panic。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 10.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 20.0, "nextResetTime": 2_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 10.0);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 20.0);
}

#[test]
fn zhipu_more_than_two_token_limits_keeps_first_two() {
    // 防御性：智谱当前最多两条 TOKENS_LIMIT，若上游意外增加第三条应被丢弃，避免命名空缺。
    let data = json!({
        "limits": [
            { "type": "TOKENS_LIMIT", "percentage": 1.0, "nextResetTime": 1_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 2.0, "nextResetTime": 2_000_000_000_000_i64 },
            { "type": "TOKENS_LIMIT", "percentage": 3.0, "nextResetTime": 3_000_000_000_000_i64 }
        ]
    });
    let tiers = parse_zhipu_token_tiers(&data);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
}

// ── MiniMax ──

#[test]
fn minimax_general_two_tiers_from_remaining_percent() {
    // 主路径:general 桶 5h 剩 98% / weekly 剩 95% → 已用 2% / 5%
    let body = json!({
        "model_remains": [
            {
                "model_name": "general",
                "current_interval_remaining_percent": 98.0,
                "current_weekly_remaining_percent": 95.0,
                "current_interval_status": 1,
                "current_weekly_status": 1,
                "end_time": 1_780_329_600_000_i64,
                "weekly_end_time": 1_780_848_000_000_i64
            },
            {
                "model_name": "video",
                "current_interval_remaining_percent": 100.0,
                "current_weekly_remaining_percent": 100.0
            }
        ],
        "base_resp": { "status_code": 0, "status_msg": "success" }
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 2.0);
    assert!(tiers[0].resets_at.is_some());
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(tiers[1].utilization, 5.0);
    assert!(tiers[1].resets_at.is_some());
}
