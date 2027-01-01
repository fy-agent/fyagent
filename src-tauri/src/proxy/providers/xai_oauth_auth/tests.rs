#![cfg(test)]
use super::*;

#[tokio::test]
async fn sealed_legacy_source_cannot_serve_reintroduced_json() {
    let dir = tempfile::tempdir().unwrap();
    let writer = XaiOAuthManager::open_legacy_fixture(dir.path().into());
    writer
        .add_account_internal("account".into(), None, "fixture".into(), None, None)
        .await
        .unwrap();
    let protected = XaiOAuthManager::new(dir.path().into());
    assert!(protected.list_accounts().await.is_empty());
    let live = XaiOAuthManager::open_legacy_fixture(dir.path().into());
    assert_eq!(live.list_accounts().await.len(), 1);
    let restored = XaiOAuthManager::with_store_policy(dir.path().into(), true);
    assert!(restored.list_accounts().await.is_empty());
    assert!(restored.default_account_id().await.is_none());
}

#[test]
fn managed_proxy_refresh_never_revokes_on_transient_or_malformed_errors() {
    let invalid = serde_json::json!({"error": "invalid_grant"});
    for status in [408, 425, 429, 500, 503] {
        assert!(!managed_proxy_refresh_is_terminal(
            reqwest::StatusCode::from_u16(status).unwrap(),
            Some(&invalid)
        ));
    }
    assert!(managed_proxy_refresh_is_terminal(
        reqwest::StatusCode::BAD_REQUEST,
        Some(&invalid)
    ));
    assert!(!managed_proxy_refresh_is_terminal(
        reqwest::StatusCode::BAD_REQUEST,
        None
    ));
    assert!(!managed_proxy_refresh_is_terminal(
        reqwest::StatusCode::BAD_REQUEST,
        Some(&serde_json::json!({"error": "invalid_grant<script>"}))
    ));
    assert!(managed_proxy_refresh_is_terminal(
        reqwest::StatusCode::UNAUTHORIZED,
        None
    ));
    assert!(managed_proxy_refresh_is_terminal(
        reqwest::StatusCode::FORBIDDEN,
        None
    ));
}

fn unsigned_jwt(payload: &serde_json::Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload).unwrap());
    format!("{header}.{payload}.")
}

#[test]
fn identity_requires_nonempty_sub() {
    let tokens = OAuthTokenResponse {
        access_token: "opaque".to_string(),
        refresh_token: Some("refresh".to_string()),
        id_token: Some(unsigned_jwt(&serde_json::json!({"email":"a@b.c"}))),
        expires_in: Some(3_600),
    };
    assert!(extract_identity_from_tokens(&tokens).is_none());
}

#[test]
fn identity_uses_sub_without_shared_fallback_id() {
    let tokens = OAuthTokenResponse {
        access_token: "opaque".to_string(),
        refresh_token: Some("refresh".to_string()),
        id_token: Some(unsigned_jwt(
            &serde_json::json!({"sub":"user-123","email":"a@b.c"}),
        )),
        expires_in: Some(3_600),
    };
    assert_eq!(
        extract_identity_from_tokens(&tokens),
        Some(("user-123".to_string(), Some("a@b.c".to_string())))
    );
}

#[test]
fn oauth_error_never_embeds_upstream_body() {
    let value = serde_json::json!({
        "error": "invalid_grant<script>",
        "error_description": "refresh_token=super-secret"
    });
    let message = format_oauth_error(reqwest::StatusCode::BAD_REQUEST, &value);
    assert_eq!(message, "HTTP 400 Bad Request (invalid_grantscript)");
    assert!(!message.contains("super-secret"));
    assert!(!message.contains("refresh_token"));
}

#[test]
fn malformed_token_response_never_embeds_upstream_values() {
    let result = parse_token_response(serde_json::json!({
        "access_token": ["upstream-secret"],
        "refresh_token": "another-secret",
        "expires_in": "refresh_token=third-secret"
    }));
    let error = match result {
        Ok(_) => panic!("token response must be rejected"),
        Err(error) => error.to_string(),
    };
    assert_eq!(error, "解析错误: OAuth Token 响应字段无效");
    assert!(!error.contains("secret"));
    assert!(validate_access_token("  ").is_err());
}

#[test]
fn refresh_auth_status_is_classified_before_body_parsing() {
    assert!(refresh_response_requires_reauth(
        reqwest::StatusCode::UNAUTHORIZED,
        true,
    ));
    assert!(refresh_response_requires_reauth(
        reqwest::StatusCode::FORBIDDEN,
        true,
    ));
    assert!(refresh_response_requires_reauth(
        reqwest::StatusCode::BAD_REQUEST,
        true,
    ));
    assert!(!refresh_response_requires_reauth(
        reqwest::StatusCode::BAD_REQUEST,
        false,
    ));
    assert!(!refresh_response_requires_reauth(
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        true,
    ));
    assert!(!refresh_response_requires_reauth(
        reqwest::StatusCode::INTERNAL_SERVER_ERROR,
        true,
    ));
}

#[test]
fn fallback_default_skips_accounts_requiring_reauth() {
    let mut accounts = HashMap::new();
    accounts.insert(
        "invalid".to_string(),
        XaiAccountData {
            account_id: "invalid".to_string(),
            login: None,
            refresh_token: "r1".to_string(),
            authenticated_at: 20,
            requires_reauth: true,
        },
    );
    accounts.insert(
        "valid".to_string(),
        XaiAccountData {
            account_id: "valid".to_string(),
            login: None,
            refresh_token: "r2".to_string(),
            authenticated_at: 10,
            requires_reauth: false,
        },
    );
    assert_eq!(
        XaiOAuthManager::fallback_default_account_id(&accounts),
        Some("valid".to_string())
    );
}

#[test]
fn discovery_endpoints_must_stay_on_xai_origin() {
    assert!(validate_xai_endpoint("https://auth.x.ai/oauth2/token").is_ok());
    assert!(validate_xai_endpoint("http://auth.x.ai/oauth2/token").is_err());
    assert!(validate_xai_endpoint("https://auth.x.ai:8443/oauth2/token").is_err());
    assert!(validate_xai_endpoint("https://user@auth.x.ai/oauth2/token").is_err());
    assert!(validate_xai_endpoint("https://attacker.example/token").is_err());
}

#[test]
fn device_token_poll_classifies_pending_slow_down_and_expiry() {
    assert!(matches!(
        classify_xai_device_token_payload(
            reqwest::StatusCode::BAD_REQUEST,
            serde_json::json!({"error": "authorization_pending"}),
        ),
        Ok(XaiDeviceTokenPoll::Pending)
    ));
    assert!(matches!(
        classify_xai_device_token_payload(
            reqwest::StatusCode::BAD_REQUEST,
            serde_json::json!({"error": "slow_down"}),
        ),
        Ok(XaiDeviceTokenPoll::SlowDown)
    ));
    assert!(matches!(
        classify_xai_device_token_payload(
            reqwest::StatusCode::BAD_REQUEST,
            serde_json::json!({"error": "expired_token"}),
        ),
        Err(XaiOAuthError::ExpiredToken)
    ));
    assert!(matches!(
        classify_xai_device_token_payload(
            reqwest::StatusCode::BAD_REQUEST,
            serde_json::json!({"error": "access_denied"}),
        ),
        Err(XaiOAuthError::AccessDenied)
    ));
    assert_eq!(next_xai_poll_interval(5), 10);
    assert_eq!(
        next_xai_poll_interval(MAX_POLL_INTERVAL_SECS + POLLING_SAFETY_MARGIN_SECS),
        MAX_POLL_INTERVAL_SECS + POLLING_SAFETY_MARGIN_SECS
    );
}

#[tokio::test]
async fn account_store_round_trips_and_persists_reauth_state() {
    let data_dir = tempfile::tempdir().unwrap();
    let manager = XaiOAuthManager::open_legacy_fixture(data_dir.path().to_path_buf());
    manager
        .add_account_internal(
            "account-one".to_string(),
            Some("one@example.com".to_string()),
            "refresh-one".to_string(),
            None,
            None,
        )
        .await
        .unwrap();
    manager
        .add_account_internal(
            "account-two".to_string(),
            Some("two@example.com".to_string()),
            "refresh-two".to_string(),
            None,
            None,
        )
        .await
        .unwrap();
    manager.set_default_account("account-one").await.unwrap();

    let reloaded = XaiOAuthManager::open_legacy_fixture(data_dir.path().to_path_buf());
    let status = reloaded.get_status().await;
    assert_eq!(status.accounts.len(), 2);
    assert_eq!(status.default_account_id.as_deref(), Some("account-one"));
    assert!(status
        .accounts
        .iter()
        .all(|account| !account.requires_reauth));

    reloaded.mark_reauth_required("account-one").await.unwrap();
    let after_reauth = XaiOAuthManager::open_legacy_fixture(data_dir.path().to_path_buf())
        .get_status()
        .await;
    assert_eq!(
        after_reauth.default_account_id.as_deref(),
        Some("account-two")
    );
    assert!(after_reauth
        .accounts
        .iter()
        .find(|account| account.id == "account-one")
        .is_some_and(|account| account.requires_reauth));

    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(data_dir.path().join("xai_oauth_auth.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[tokio::test]
async fn failed_persistence_does_not_commit_account_in_memory() {
    let data_dir = tempfile::tempdir().unwrap();
    let blocker = data_dir.path().join("not-a-directory");
    fs::write(&blocker, b"block").unwrap();
    let manager = XaiOAuthManager::open_legacy_fixture(blocker);

    let result = manager
        .add_account_internal(
            "account-one".to_string(),
            None,
            "refresh-one".to_string(),
            None,
            None,
        )
        .await;
    assert!(matches!(result, Err(XaiOAuthError::IoError(_))));
    assert!(manager.list_accounts().await.is_empty());
}

#[tokio::test]
async fn cached_token_cannot_bypass_account_state() {
    let data_dir = tempfile::tempdir().unwrap();
    let manager = XaiOAuthManager::open_legacy_fixture(data_dir.path().to_path_buf());
    let cached_token = CachedAccessToken {
        token: "cached-access-token".to_string(),
        expires_at_ms: chrono::Utc::now().timestamp_millis() + 3_600_000,
    };

    manager
        .access_tokens
        .write()
        .await
        .insert("missing-account".to_string(), cached_token.clone());
    assert!(matches!(
        manager.get_valid_token_for_account("missing-account").await,
        Err(XaiOAuthError::AccountNotFound(_))
    ));

    manager
        .add_account_internal(
            "reauth-account".to_string(),
            None,
            "refresh-token".to_string(),
            None,
            None,
        )
        .await
        .unwrap();
    manager
        .mark_reauth_required("reauth-account")
        .await
        .unwrap();
    manager
        .access_tokens
        .write()
        .await
        .insert("reauth-account".to_string(), cached_token);
    assert!(matches!(
        manager.get_valid_token_for_account("reauth-account").await,
        Err(XaiOAuthError::ReauthRequired(_))
    ));
}

#[tokio::test]
async fn refresh_commit_cannot_restore_removed_or_replaced_account() {
    let data_dir = tempfile::tempdir().unwrap();
    let manager = XaiOAuthManager::open_legacy_fixture(data_dir.path().to_path_buf());
    manager
        .add_account_internal(
            "account-one".to_string(),
            None,
            "old-refresh-token".to_string(),
            None,
            None,
        )
        .await
        .unwrap();
    manager.remove_account("account-one").await.unwrap();

    let removed_result = manager
        .commit_refreshed_tokens(
            "account-one",
            "old-refresh-token",
            OAuthTokenResponse {
                access_token: "stale-access-token".to_string(),
                refresh_token: None,
                id_token: None,
                expires_in: Some(3_600),
            },
        )
        .await;
    assert!(matches!(
        removed_result,
        Err(XaiOAuthError::AccountNotFound(_))
    ));
    assert!(!manager
        .access_tokens
        .read()
        .await
        .contains_key("account-one"));

    manager
        .add_account_internal(
            "account-one".to_string(),
            None,
            "new-refresh-token".to_string(),
            None,
            None,
        )
        .await
        .unwrap();
    let replaced_result = manager
        .commit_refreshed_tokens(
            "account-one",
            "old-refresh-token",
            OAuthTokenResponse {
                access_token: "stale-access-token".to_string(),
                refresh_token: Some("stale-rotated-token".to_string()),
                id_token: None,
                expires_in: Some(3_600),
            },
        )
        .await;
    assert!(matches!(
        replaced_result,
        Err(XaiOAuthError::TokenFetchFailed(_))
    ));
    assert!(!manager
        .access_tokens
        .read()
        .await
        .contains_key("account-one"));
    assert_eq!(
        manager
            .accounts
            .read()
            .await
            .get("account-one")
            .map(|account| account.refresh_token.as_str()),
        Some("new-refresh-token")
    );
}

#[tokio::test]
async fn cancelled_pending_login_cannot_restore_account_or_cache() {
    let data_dir = tempfile::tempdir().unwrap();
    let manager = XaiOAuthManager::open_legacy_fixture(data_dir.path().to_path_buf());
    let result = manager
        .add_account_internal(
            "account-one".to_string(),
            None,
            "refresh-token".to_string(),
            Some("cancelled-device-code"),
            Some(CachedAccessToken {
                token: "access-token".to_string(),
                expires_at_ms: chrono::Utc::now().timestamp_millis() + 3_600_000,
            }),
        )
        .await;

    assert!(matches!(result, Err(XaiOAuthError::TokenFetchFailed(_))));
    assert!(manager.list_accounts().await.is_empty());
    assert!(manager.access_tokens.read().await.is_empty());
    assert!(!data_dir.path().join("xai_oauth_auth.json").exists());
}
