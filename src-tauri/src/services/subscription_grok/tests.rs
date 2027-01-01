#![cfg(test)]
use super::*;

// ── protobuf 构造辅助 ──

fn varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (value & 0x7F) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
    out
}

fn field_varint(number: u64, value: u64) -> Vec<u8> {
    let mut out = varint(number << 3);
    out.extend(varint(value));
    out
}

fn field_float(number: u64, value: f32) -> Vec<u8> {
    let mut out = varint((number << 3) | 5);
    out.extend(value.to_bits().to_le_bytes());
    out
}

fn field_message(number: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = varint((number << 3) | 2);
    out.extend(varint(payload.len() as u64));
    out.extend(payload);
    out
}

fn grpc_web_frame(flags: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![flags];
    out.extend((payload.len() as u32).to_be_bytes());
    out.extend(payload);
    out
}

const NOW: i64 = 1_750_000_000;

#[test]
fn parses_percent_and_reset_from_framed_payload() {
    // message { 1: { 1: 37.5f, 5: { 1: reset_ts } } }
    let reset_ts = (NOW + 30 * 86400) as u64;
    let inner = [
        field_float(1, 37.5),
        field_message(5, &field_varint(1, reset_ts)),
    ]
    .concat();
    let payload = field_message(1, &inner);
    let data = grpc_web_frame(0, &payload);

    let snapshot = parse_billing_payload(&data, NOW).expect("parse ok");
    assert_eq!(snapshot.used_percent, 37.5);
    assert_eq!(snapshot.resets_at, Some(reset_ts as i64));
}

#[test]
fn parses_bare_protobuf_without_frame_header() {
    let payload = field_message(1, &field_float(1, 12.0));
    let snapshot = parse_billing_payload(&payload, NOW).expect("parse ok");
    assert_eq!(snapshot.used_percent, 12.0);
    assert_eq!(snapshot.resets_at, None);
}

#[test]
fn prefers_shallowest_percent_candidate() {
    // 深层 [1,2,1]=99.0 不应盖过浅层 [1,1]=25.0
    let inner = [
        field_message(2, &field_float(1, 99.0)),
        field_float(1, 25.0),
    ]
    .concat();
    let payload = field_message(1, &inner);
    let data = grpc_web_frame(0, &payload);

    let snapshot = parse_billing_payload(&data, NOW).expect("parse ok");
    assert_eq!(snapshot.used_percent, 25.0);
}

#[test]
fn zero_usage_period_without_percent_field_reads_as_zero() {
    // proto3 省略 0 值 percent：仅有 [1,5,1] 重置时间 + [1,6,1] 周期标记
    let reset_ts = (NOW + 7 * 86400) as u64;
    let inner = [
        field_message(5, &field_varint(1, reset_ts)),
        field_message(6, &field_varint(1, 3)),
    ]
    .concat();
    let payload = field_message(1, &inner);
    let data = grpc_web_frame(0, &payload);

    let snapshot = parse_billing_payload(&data, NOW).expect("parse ok");
    assert_eq!(snapshot.used_percent, 0.0);
    assert_eq!(snapshot.resets_at, Some(reset_ts as i64));
}

#[test]
fn missing_percent_without_period_marker_is_parse_error() {
    let payload = field_message(1, &field_varint(7, 42));
    let data = grpc_web_frame(0, &payload);
    assert!(parse_billing_payload(&data, NOW).is_err());
}

#[test]
fn trailer_frames_are_excluded_from_payload_and_expose_status() {
    let payload = field_message(1, &field_float(1, 50.0));
    let mut data = grpc_web_frame(0, &payload);
    data.extend(grpc_web_frame(0x80, b"grpc-status: 0\r\ngrpc-message: ok"));

    let snapshot = parse_billing_payload(&data, NOW).expect("parse ok");
    assert_eq!(snapshot.used_percent, 50.0);

    let trailers = grpc_web_trailer_fields(&data);
    assert_eq!(trailers.get("grpc-status").map(String::as_str), Some("0"));
    assert_eq!(trailers.get("grpc-message").map(String::as_str), Some("ok"));
}

#[test]
fn percent_decode_unescapes_grpc_message() {
    assert_eq!(percent_decode("no%20personal%20team"), "no personal team");
    assert_eq!(percent_decode("plain"), "plain");
    // 非法序列原样保留
    assert_eq!(percent_decode("50%ZZ"), "50%ZZ");
    // '%' + ASCII + 多字节字符：不得在字符边界内切片 panic
    assert_eq!(percent_decode("bad%1é"), "bad%1é");
    assert_eq!(percent_decode("%1é"), "%1é");
}

#[test]
fn auth_json_prefers_oidc_entry_over_legacy() {
    let content = r#"{
            "https://accounts.x.ai/sign-in": {"key": "legacy-token"},
            "https://auth.x.ai::client-id": {"key": "oidc-token"}
        }"#;
    let (token, status, _) = parse_grok_auth_json(content);
    assert_eq!(token.as_deref(), Some("oidc-token"));
    assert!(matches!(status, CredentialStatus::Valid));
}

#[test]
fn auth_json_empty_oidc_key_falls_back_to_legacy() {
    // 残缺 OIDC 记录不遮蔽健康的 legacy 条目
    let content = r#"{
            "https://auth.x.ai::client-id": {"key": ""},
            "https://accounts.x.ai/sign-in": {"key": "legacy-token"}
        }"#;
    let (token, status, _) = parse_grok_auth_json(content);
    assert_eq!(token.as_deref(), Some("legacy-token"));
    assert!(matches!(status, CredentialStatus::Valid));
}

#[test]
fn auth_json_expired_entry_reports_expired() {
    let content = r#"{
            "https://auth.x.ai::client-id": {
                "key": "token",
                "expires_at": "2020-01-01T00:00:00.000Z"
            }
        }"#;
    let (token, status, message) = parse_grok_auth_json(content);
    assert_eq!(token.as_deref(), Some("token"));
    assert!(matches!(status, CredentialStatus::Expired));
    assert!(message.is_some());
}

#[test]
fn auth_json_expired_entry_with_refresh_token_is_refresh_pending() {
    let status = |refresh_token: &str| {
        let content = serde_json::json!({
            "https://auth.x.ai::client-id": {
                "key": "token",
                "expires_at": "2020-01-01T00:00:00.000Z",
                "refresh_token": refresh_token
            }
        })
        .to_string();
        parse_grok_auth_json(&content).1
    };
    assert!(matches!(status("rt"), CredentialStatus::RefreshPending));
    // 空的刷新令牌换不了新令牌：真的要重新登录。
    assert!(matches!(status(""), CredentialStatus::Expired));
}

#[test]
fn auth_json_without_usable_entry_is_parse_error() {
    let (token, status, _) = parse_grok_auth_json(r#"{"other-scope": {"key": "x"}}"#);
    assert!(token.is_none());
    assert!(matches!(status, CredentialStatus::ParseError));
}

#[test]
fn tier_name_follows_reset_distance() {
    assert_eq!(
        tier_name_for_reset(Some(NOW + 7 * 86400), NOW),
        TIER_WEEKLY_LIMIT
    );
    assert_eq!(
        tier_name_for_reset(Some(NOW + 30 * 86400), NOW),
        TIER_MONTHLY
    );
    assert_eq!(tier_name_for_reset(Some(NOW + 86400), NOW), TIER_CREDITS);
    assert_eq!(tier_name_for_reset(None, NOW), TIER_CREDITS);
}

#[test]
fn grpc_auth_and_team_failures_classify_correctly() {
    assert!(is_grpc_auth_failure(16, ""));
    assert!(is_grpc_auth_failure(7, "Bad-Credentials: token rejected"));
    assert!(!is_grpc_auth_failure(7, "quota exceeded"));
    assert!(is_team_billing_unavailable(9, " No Personal Team "));
    assert!(!is_team_billing_unavailable(9, "other precondition"));
}

#[test]
fn transient_grpc_statuses_propagate_as_err() {
    // DEADLINE_EXCEEDED / UNAVAILABLE 无条件瞬时
    assert!(is_transient_grpc_status(4, ""));
    assert!(is_transient_grpc_status(14, ""));
    // CANCELLED 仅在带超时文案时瞬时
    assert!(is_transient_grpc_status(1, "context deadline exceeded"));
    assert!(!is_transient_grpc_status(1, "cancelled by user"));
    // 鉴权/团队/其他状态不属瞬时
    assert!(!is_transient_grpc_status(16, ""));
    assert!(!is_transient_grpc_status(9, "no personal team"));
    assert!(!is_transient_grpc_status(13, "internal"));

    // 瞬时 → Err（前端 retry + keep-last-good），确定性 → Ok(success:false)
    assert!(grpc_status_failure(4, "deadline exceeded", "grokbuild", RELOGIN_HINT).is_err());
    assert!(grpc_status_failure(14, "unavailable", "grokbuild", RELOGIN_HINT).is_err());
    let determinate =
        grpc_status_failure(13, "internal", "grokbuild", RELOGIN_HINT).expect("determinate is Ok");
    assert!(!determinate.success);
    // tool_label 参数化：两条链路（CLI / fyagent 自管 OAuth）标签正确落到快照
    let auth = grpc_status_failure(16, "", "xai_oauth", "re-login").expect("auth failure is Ok");
    assert!(matches!(auth.credential_status, CredentialStatus::Expired));
    assert_eq!(auth.tool, "xai_oauth");
}
