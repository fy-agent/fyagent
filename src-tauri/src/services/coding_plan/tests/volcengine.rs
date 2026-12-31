#![cfg(test)]
use super::*;

#[test]
fn minimax_skips_video_and_finds_general_in_any_position() {
    // 防御性:即使 video 排在数组前面,general 排在后面,仍应被定位到。
    let body = json!({
        "model_remains": [
            {
                "model_name": "video",
                "current_interval_remaining_percent": 50.0,
                "current_weekly_remaining_percent": 50.0
            },
            {
                "model_name": "general",
                "current_interval_remaining_percent": 80.0,
                "current_weekly_remaining_percent": 70.0,
                "current_interval_status": 1,
                "current_weekly_status": 1
            }
        ]
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 2);
    // 取的是 general 桶,不是 video(20%/30% 而非 50%/50%)
    assert_eq!(tiers[0].utilization, 20.0);
    assert_eq!(tiers[1].utilization, 30.0);
}

#[test]
fn minimax_missing_general_returns_empty() {
    // model_remains 只有 video / 空 / 缺字段 → 不应崩溃,tiers 为空
    let body = json!({
        "model_remains": [
            {
                "model_name": "video",
                "current_interval_remaining_percent": 100.0,
                "current_weekly_remaining_percent": 100.0
            }
        ]
    });
    assert!(parse_minimax_tiers(&body).is_empty());

    let body_empty: serde_json::Value = json!({ "model_remains": [] });
    assert!(parse_minimax_tiers(&body_empty).is_empty());

    let body_no_field = json!({});
    assert!(parse_minimax_tiers(&body_no_field).is_empty());
}

#[test]
fn minimax_missing_percent_fields_skips_tier() {
    // 字段缺失时只跳过对应桶,另一边仍能展示
    let body = json!({
        "model_remains": [{
            "model_name": "general",
            "current_interval_remaining_percent": 60.0,
            "current_weekly_status": 1
            // 缺 current_weekly_remaining_percent
        }]
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 40.0);
}

#[test]
fn minimax_negative_percent_passes_through() {
    // 防御性:与 parse_zhipu_token_tiers 约定一致,负数 / 超 100 不做范围裁剪
    let body = json!({
        "model_remains": [{
            "model_name": "general",
            "current_interval_remaining_percent": -5.0,
            "current_weekly_remaining_percent": 150.0,
            "current_interval_status": 1,
            "current_weekly_status": 1
        }]
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 2);
    assert_eq!(tiers[0].utilization, 105.0); // 100 - (-5)
    assert_eq!(tiers[1].utilization, -50.0); // 100 - 150
}

#[test]
fn minimax_weekly_status_3_skips_weekly_tier() {
    // 无周限额套餐:current_weekly_status=3,remaining_percent 恒为 100,
    // 不应推 weekly_limit tier(否则会显示"0% 已用"的假周桶)
    let body = json!({
        "model_remains": [
            {
                "model_name": "general",
                "start_time": 1_780_347_600_000_i64,
                "end_time": 1_780_365_600_000_i64,
                "remains_time": 4_161_372_i64,
                "current_interval_remaining_percent": 99,
                "current_interval_status": 1,
                "current_weekly_total_count": 0,
                "current_weekly_usage_count": 0,
                "weekly_start_time": 1_780_243_200_000_i64,
                "weekly_end_time": 1_780_848_000_000_i64,
                "weekly_remains_time": 486_561_372_i64,
                "current_weekly_status": 3,
                "current_weekly_remaining_percent": 100
            },
            {
                "model_name": "video",
                "current_interval_remaining_percent": 100,
                "current_weekly_status": 3,
                "current_weekly_remaining_percent": 100
            }
        ],
        "base_resp": { "status_code": 0, "status_msg": "success" }
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 1.0);
    assert!(tiers[0].resets_at.is_some());
}

#[test]
fn minimax_weekly_status_2_also_skips_weekly_tier() {
    // 防御性:除 1 之外的 status 都视为周桶未激活,跳过
    let body = json!({
        "model_remains": [{
            "model_name": "general",
            "current_interval_remaining_percent": 80.0,
            "current_weekly_remaining_percent": 50.0,
            "current_weekly_status": 2
        }]
    });
    let tiers = parse_minimax_tiers(&body);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(tiers[0].utilization, 20.0);
}

#[test]
fn zhipu_quota_base_routes_bigmodel_url_to_cn_endpoint() {
    assert_eq!(
        zhipu_quota_base("https://open.bigmodel.cn/api/paas/v4"),
        "https://open.bigmodel.cn"
    );
}

#[test]
fn zhipu_quota_base_routes_z_ai_url_to_en_endpoint() {
    assert_eq!(
        zhipu_quota_base("https://api.z.ai/api/paas/v4"),
        "https://api.z.ai"
    );
}

#[test]
fn zhipu_quota_base_defaults_to_en_for_unknown_url() {
    // 没有明显 Zhipu 域名特征时,默认走国际站(更通用的入口)
    assert_eq!(
        zhipu_quota_base("https://example.com/zhipu"),
        "https://api.z.ai"
    );
}

#[test]
fn zhipu_quota_base_routes_uppercase_cn_url_to_cn_endpoint() {
    // 大小写不敏感:与 detect_provider 保持一致的约定,避免大写 preset URL 静默路由到国际站
    assert_eq!(
        zhipu_quota_base("HTTPS://OPEN.BIGMODEL.CN/api/paas/v4"),
        "https://open.bigmodel.cn"
    );
    assert_eq!(
        zhipu_quota_base("https://Open.BigModel.cn/api/paas/v4"),
        "https://open.bigmodel.cn"
    );
}

// ── 火山方舟 Agent Plan / Coding Plan ──

#[test]
fn volcengine_afp_three_windows_from_official_example() {
    // 官方文档 GetAFPUsage 返回示例（逐字）：5h 25% / weekly 30% / monthly
    // 42.525%；AFPDaily 被控制台隐藏，应跳过。
    let result = json!({
        "PlanType": "Large",
        "AFPFiveHour": { "Quota": 50.0,   "Used": 12.5,  "SubscribeTime": 1778788800000_i64, "ResetTime": 1778806800000_i64 },
        "AFPDaily":    { "Quota": 100.0,  "Used": 22.5,  "SubscribeTime": 1778716800000_i64, "ResetTime": 1778803200000_i64 },
        "AFPWeekly":   { "Quota": 500.0,  "Used": 150.0, "SubscribeTime": 1778457600000_i64, "ResetTime": 1779062400000_i64 },
        "AFPMonthly":  { "Quota": 2000.0, "Used": 850.5, "SubscribeTime": 1777939200000_i64, "ResetTime": 1780531200000_i64 }
    });
    let tiers = parse_afp_tiers(&result);
    assert_eq!(tiers.len(), 3, "daily 应被跳过，只剩 5h/周/月");
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert!((tiers[0].utilization - 25.0).abs() < 1e-9);
    assert!(tiers[0].resets_at.is_some());
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert!((tiers[1].utilization - 30.0).abs() < 1e-9);
    assert_eq!(tiers[2].name, TIER_MONTHLY);
    assert!((tiers[2].utilization - 42.525).abs() < 1e-9);
    assert!(tiers[2].resets_at.is_some());
}

#[test]
fn volcengine_afp_zero_quota_windows_treated_as_unbound() {
    // 已鉴权但无 Agent Plan：窗口 Quota=0 → 空结果，调用方据此回落 Coding Plan。
    let result = json!({
        "PlanType": "",
        "AFPFiveHour": { "Quota": 0.0, "Used": 0.0 },
        "AFPWeekly":   { "Quota": 0.0, "Used": 0.0 },
        "AFPMonthly":  { "Quota": 0.0, "Used": 0.0 }
    });
    assert!(parse_afp_tiers(&result).is_empty());
}

#[test]
fn volcengine_afp_partial_windows_only_subscribed_ones() {
    // 仅 5h 窗口有额度（缺周/月）→ 只产出一个 tier。
    let result = json!({
        "AFPFiveHour": { "Quota": 40.0, "Used": 10.0, "ResetTime": 1778806800000_i64 },
        "AFPWeekly":   { "Quota": 0.0,  "Used": 0.0 }
    });
    let tiers = parse_afp_tiers(&result);
    assert_eq!(tiers.len(), 1);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert!((tiers[0].utilization - 25.0).abs() < 1e-9);
}

#[test]
fn volcengine_coding_plan_real_response_levels() {
    // 真实 GetCodingPlanUsage 响应（用户实测 2026-06-21）：字段名是 `Level`（非 `Type`），
    // 仅百分比，秒级 ResetTimestamp；session 无活跃窗口回 -1 → 无重置时间。
    let result = json!({
        "Status": "Running",
        "UpdateTimestamp": 1782053286_i64,
        "QuotaUsage": [
            { "Level": "session", "Percent": 0.0,      "ResetTimestamp": -1_i64 },
            { "Level": "weekly",  "Percent": 1.672568, "ResetTimestamp": 1782057600_i64 },
            { "Level": "monthly", "Percent": 0.836284, "ResetTimestamp": 1784303999_i64 }
        ]
    });
    let tiers = parse_coding_plan_tiers(&result);
    assert_eq!(tiers.len(), 3);
    assert_eq!(tiers[0].name, TIER_FIVE_HOUR);
    assert!((tiers[0].utilization - 0.0).abs() < 1e-9);
    assert!(
        tiers[0].resets_at.is_none(),
        "session ResetTimestamp=-1 应无重置时间"
    );
    assert_eq!(tiers[1].name, TIER_WEEKLY_LIMIT);
    assert!((tiers[1].utilization - 1.672568).abs() < 1e-6);
    assert!(tiers[1].resets_at.is_some());
    assert_eq!(tiers[2].name, TIER_MONTHLY);
    assert!((tiers[2].utilization - 0.836284).abs() < 1e-6);
}

#[test]
fn volcengine_coding_plan_unknown_window_skipped_and_missing_array_empty() {
    let result = json!({
        "QuotaUsage": [
            { "Level": "daily", "Percent": 9.0 },
            { "Level": "weekly", "Percent": 20.0 }
        ]
    });
    let tiers = parse_coding_plan_tiers(&result);
    assert_eq!(tiers.len(), 1, "未知 daily 窗口跳过");
    assert_eq!(tiers[0].name, TIER_WEEKLY_LIMIT);

    assert!(parse_coding_plan_tiers(&json!({})).is_empty());
}

#[test]
fn volcengine_region_derivation() {
    assert_eq!(
        volcengine_region("https://ark.cn-beijing.volces.com/api/coding"),
        "cn-beijing"
    );
    // 其他 region 的数据面域名按段提取。
    assert_eq!(
        volcengine_region("https://ark.cn-shanghai.volces.com/api/coding/v3"),
        "cn-shanghai"
    );
    // 无可识别 region 段时回落默认 cn-beijing。
    assert_eq!(
        volcengine_region("https://example.com/api/coding"),
        "cn-beijing"
    );
}

#[test]
fn volcengine_canonical_query_is_sorted_and_encoded() {
    // 按 key 字母序：Action < Region < Version；值含 `-` 属 unreserved，不编码。
    assert_eq!(
        volcengine_canonical_query("GetAFPUsage", "cn-beijing"),
        "Action=GetAFPUsage&Region=cn-beijing&Version=2024-01-01"
    );
}

#[test]
fn volcengine_sign_structure_and_determinism() {
    // 没有服务端金标准向量时，锁定签名的结构契约 + 确定性（足以抓住 header 顺序、
    // scope 后缀、algorithm 前缀、空 body hash 等实现错误）。真实正确性靠用户实测。
    let now = chrono::DateTime::parse_from_rfc3339("2024-06-21T00:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let region = "cn-beijing";
    let query = volcengine_canonical_query("GetAFPUsage", region);
    let (auth, x_date, x_content) =
        volcengine_sign("AKLTtest", "secretkey", region, &query, b"", now);

    // 空 body 的 SHA-256（固定值），证明走的是空 body。
    assert_eq!(
        x_content,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    // X-Date 形如 20240621T000000Z。
    assert_eq!(x_date, "20240621T000000Z");
    // Authorization 结构：算法无 AWS4 前缀、scope 结尾 ark/request、固定 SignedHeaders。
    assert!(
        auth.starts_with("HMAC-SHA256 Credential=AKLTtest/20240621/cn-beijing/ark/request,"),
        "unexpected credential/scope: {auth}"
    );
    assert!(
        auth.contains("SignedHeaders=host;x-date;x-content-sha256;content-type,"),
        "unexpected signed headers: {auth}"
    );
    // Signature 是 64 位十六进制。
    let sig = auth.rsplit("Signature=").next().unwrap();
    assert_eq!(sig.len(), 64);
    assert!(sig.bytes().all(|b| b.is_ascii_hexdigit()));

    // 确定性：同输入同输出。
    let (auth2, _, _) = volcengine_sign("AKLTtest", "secretkey", region, &query, b"", now);
    assert_eq!(auth, auth2);
}

#[test]
fn volcengine_auth_error_code_detection_and_extraction() {
    assert!(volcengine_is_auth_error_code("AccessDenied"));
    assert!(volcengine_is_auth_error_code("SignatureDoesNotMatch"));
    assert!(volcengine_is_auth_error_code("InvalidAuthorization"));
    assert!(volcengine_is_auth_error_code("Unauthorized"));
    assert!(!volcengine_is_auth_error_code("InvalidParameter.Action"));
    assert!(!volcengine_is_auth_error_code("InternalError"));

    // ResponseMetadata.Error 抽取
    let body = json!({
        "ResponseMetadata": { "RequestId": "x", "Error": { "Code": "AccessDenied", "Message": "no permission" } }
    });
    let (code, msg) = volcengine_response_error(&body).expect("应抽到 Error");
    assert_eq!(code, "AccessDenied");
    assert_eq!(msg, "no permission");

    // 无 Error 时返回 None
    let ok_body = json!({ "ResponseMetadata": { "RequestId": "x" }, "Result": {} });
    assert!(volcengine_response_error(&ok_body).is_none());
}

#[tokio::test]
async fn transient_connection_refused_returns_err() {
    ensure_no_proxy_for_loopback();
    // 绑定后立刻释放端口 → 连接被拒（send 失败）
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    drop(listener);

    let result = query_zenmux_at(&format!("http://127.0.0.1:{port}/zenmux"), "k").await;
    let err = result.expect_err("send 失败必须走 Err 通道（瞬时，前端 reject 后重试）");
    assert!(err.contains("Network error"), "err={err}");
}

#[tokio::test]
async fn transient_connection_closed_before_response_returns_err() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) = spawn_once_server(None);

    let result = query_zenmux_at(&base_url, "k").await;
    let err = result.expect_err("响应前连接中断必须走 Err 通道（瞬时）");
    assert!(err.contains("Network error"), "err={err}");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn transient_truncated_body_returns_err() {
    ensure_no_proxy_for_loopback();
    // 声明 content-length: 100 但只写一小段就断开 → 读体中断。
    // 锁定 bytes() 先于解析：这类失败必须走 Err（瞬时），不能因 reqwest 把
    // 读体错误包成 decode 而被误判成确定性的 "Failed to parse response"。
    let (base_url, handle) = spawn_once_server(Some(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\npartial"
            .to_string(),
    ));

    let result = query_zenmux_at(&base_url, "k").await;
    let err = result.expect_err("读体中断必须走 Err 通道（瞬时，前端 reject 后重试）");
    assert!(err.contains("Failed to read response"), "err={err}");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn deterministic_http_401_stays_ok_with_auth_error() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) = spawn_once_server(Some(http_response("401 Unauthorized", "{}")));

    let quota = query_zenmux_at(&base_url, "k")
        .await
        .expect("鉴权失败是确定性失败，必须保持 Ok(success:false) 展示文案");
    assert!(!quota.success);
    assert!(matches!(quota.credential_status, CredentialStatus::Expired));
    let err = quota.error.expect("应有错误文案");
    assert!(err.contains("Authentication failed (HTTP 401"), "err={err}");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn deterministic_http_429_stays_ok_with_status_in_error() {
    ensure_no_proxy_for_loopback();
    let (base_url, handle) =
        spawn_once_server(Some(http_response("429 Too Many Requests", "slow down")));

    let quota = query_zenmux_at(&base_url, "k")
        .await
        .expect("非 2xx 保持 Ok(success:false)，状态码留在文案里交前端分类");
    assert!(!quota.success);
    // 前端 isTransientUsageError 靠 /http\s+(\d{3})/ 提取状态码把 429 归瞬时，
    // 文案格式是跨层契约，勿改。
    let err = quota.error.expect("应有错误文案");
    assert!(err.contains("HTTP 429"), "err={err}");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn deterministic_invalid_json_body_stays_ok_with_parse_error() {
    ensure_no_proxy_for_loopback();
    // 完整读到响应体但不是 JSON → is_decode → 确定性解析失败
    let (base_url, handle) = spawn_once_server(Some(http_response("200 OK", "not-json")));

    let quota = query_zenmux_at(&base_url, "k")
        .await
        .expect("完整但非法的响应体是确定性失败，必须保持 Ok(success:false)");
    assert!(!quota.success);
    let err = quota.error.expect("应有错误文案");
    assert!(err.contains("Failed to parse response"), "err={err}");
    handle.join().expect("server thread");
}

#[tokio::test]
async fn zhipu_team_missing_creds_returns_not_found() {
    // 团队版必需 api_key + 组织 ID + 项目 ID，缺任一在触网前返回 NotFound（不联网）。
    let cases: [(&str, Option<&str>, Option<&str>); 3] = [
        ("key", Some("org"), None),        // 缺 project
        ("key", None, Some("proj")),       // 缺 organization
        ("  ", Some("org"), Some("proj")), // 空 api_key
    ];
    for (api_key, org, project) in cases {
        let q = get_coding_plan_quota(
            "https://open.bigmodel.cn/api/coding",
            api_key,
            None,
            None,
            Some("zhipu_team"),
            org,
            project,
        )
        .await
        .expect("凭据缺失是确定性失败，保持 Ok(success:false)");
        assert!(!q.success, "应失败: api_key={api_key:?}");
        assert!(
            matches!(q.credential_status, CredentialStatus::NotFound),
            "应为 NotFound: api_key={api_key:?}"
        );
    }

    // 标识大小写不敏感（eq_ignore_ascii_case），大写仍命中 team 分支并返回引导文案。
    let msg = get_coding_plan_quota(
        "https://open.bigmodel.cn/api/coding",
        "key",
        None,
        None,
        Some("Zhipu_Team"),
        None,
        None,
    )
    .await
    .expect("ok")
    .error
    .expect("应有错误文案");
    assert!(
        msg.contains("API key + organization ID + project ID"),
        "err={msg}"
    );
}

#[tokio::test]
async fn zhipu_team_request_carries_type2_and_org_project_headers() {
    ensure_no_proxy_for_loopback();
    // 响应 shape 与个人版一致：两条 TOKENS_LIMIT（unit 3/6）→ five_hour + weekly。
    let body = serde_json::json!({
        "success": true,
        "data": {
            "level": "max",
            "limits": [
                { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 26.0 },
                { "type": "TOKENS_LIMIT", "unit": 6, "number": 1, "percentage": 5.0 }
            ]
        }
    });
    let body_str = body.to_string();
    let resp = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body_str}",
            body_str.len()
        );
    let (base, captured, handle) = spawn_request_capturing_server(Some(resp));

    let quota = query_zhipu_team_at(&base, "team-key", "org-xxx", "proj_xxx")
        .await
        .expect("2xx + 合法 body 应成功");
    handle.join().expect("server thread");

    // 请求形状契约（与 token-monitor zaiTeamLimits 对齐）：
    // 同路径加 ?type=2 + bigmodel-organization / bigmodel-project 头 + 鉴权头。
    // reqwest/hyper 发头会小写化，故整体转小写做包含匹配。
    let raw = captured.lock().unwrap().clone().expect("应捕获到请求");
    let raw_lc = raw.to_lowercase();
    assert!(raw_lc.contains("/team?type=2"), "缺 ?type=2: {raw}");
    assert!(
        raw_lc.contains("bigmodel-organization: org-xxx"),
        "缺组织头: {raw}"
    );
    assert!(
        raw_lc.contains("bigmodel-project: proj_xxx"),
        "缺项目头: {raw}"
    );
    assert!(
        raw_lc.contains("authorization: team-key"),
        "缺鉴权头: {raw}"
    );

    // 解析复用个人版 zhipu_quota_from_body / parse_zhipu_token_tiers。
    assert!(quota.success);
    assert_eq!(quota.tiers.len(), 2);
    assert_eq!(quota.tiers[0].name, TIER_FIVE_HOUR);
    assert_eq!(quota.tiers[0].utilization, 26.0);
    assert_eq!(quota.tiers[1].name, TIER_WEEKLY_LIMIT);
    assert_eq!(quota.tiers[1].utilization, 5.0);
}
