#![cfg(test)]
use super::*;

#[tokio::test]
async fn sealed_legacy_source_cannot_serve_reintroduced_json() {
    let dir = tempfile::tempdir().unwrap();
    let writer = CodexOAuthManager::open_legacy_fixture(dir.path().into());
    writer
        .add_account_internal(
            "account".into(),
            "fixture".into(),
            Some("member@example.test".into()),
            "access".into(),
            Some(3600),
        )
        .await
        .unwrap();
    let protected = CodexOAuthManager::new(dir.path().into());
    assert!(protected.list_accounts().await.is_empty());
    let live = CodexOAuthManager::open_legacy_fixture(dir.path().into());
    assert_eq!(live.list_accounts().await.len(), 1);
    let restored = CodexOAuthManager::with_store_policy(dir.path().into(), true);
    assert!(restored.list_accounts().await.is_empty());
    assert!(restored.default_account_id().await.is_none());
}
use std::collections::HashMap;
use std::fs;

#[test]
fn test_parse_interval_number() {
    let v = serde_json::Value::Number(serde_json::Number::from(5));
    assert_eq!(parse_interval(Some(&v)), 5 + POLLING_SAFETY_MARGIN_SECS);
}

#[test]
fn test_parse_interval_string() {
    let v = serde_json::Value::String("10".to_string());
    assert_eq!(parse_interval(Some(&v)), 10 + POLLING_SAFETY_MARGIN_SECS);
}

#[test]
fn test_parse_interval_default() {
    assert_eq!(parse_interval(None), 5 + POLLING_SAFETY_MARGIN_SECS);
}

#[test]
fn test_parse_interval_min() {
    let v = serde_json::Value::Number(serde_json::Number::from(0));
    // 0 应被提升到 1
    assert_eq!(parse_interval(Some(&v)), 1 + POLLING_SAFETY_MARGIN_SECS);
}

#[test]
fn test_compute_expires_at_ms() {
    let result = compute_expires_at_ms(Some(3600));
    let now = chrono::Utc::now().timestamp_millis();
    // 应在未来约 3600 秒处（允许少量误差）
    assert!(result > now + 3500 * 1000);
    assert!(result < now + 3700 * 1000);
}

#[test]
fn test_compute_expires_at_ms_default() {
    let result = compute_expires_at_ms(None);
    let now = chrono::Utc::now().timestamp_millis();
    assert!(result > now);
}

#[test]
fn test_cached_token_expiring_soon() {
    let now = chrono::Utc::now().timestamp_millis();
    // 30 秒后过期 - 在缓冲期内
    let expiring = CachedAccessToken {
        token: "t".to_string(),
        expires_at_ms: now + 30_000,
    };
    assert!(expiring.is_expiring_soon());

    // 1 小时后过期 - 不在缓冲期内
    let valid = CachedAccessToken {
        token: "t".to_string(),
        expires_at_ms: now + 3_600_000,
    };
    assert!(!valid.is_expiring_soon());
}

#[test]
fn test_parse_jwt_claims_invalid() {
    assert!(parse_jwt_claims("not-a-jwt").is_none());
    assert!(parse_jwt_claims("only.two").is_none());
}

#[test]
fn test_parse_jwt_claims_valid() {
    // Header: {"alg":"none"}
    // Payload: {"chatgpt_account_id":"acc-123","email":"test@example.com"}
    // Signature: empty
    let header = URL_SAFE_NO_PAD.encode(b"{\"alg\":\"none\"}");
    let payload = URL_SAFE_NO_PAD
        .encode(b"{\"chatgpt_account_id\":\"acc-123\",\"email\":\"test@example.com\"}");
    let jwt = format!("{header}.{payload}.");
    let claims = parse_jwt_claims(&jwt).unwrap();
    assert_eq!(claims.chatgpt_account_id.as_deref(), Some("acc-123"));
    assert_eq!(claims.email.as_deref(), Some("test@example.com"));
}

#[test]
fn test_extract_account_metadata_does_not_use_organization_id() {
    let header = URL_SAFE_NO_PAD.encode(b"{\"alg\":\"none\"}");
    let payload = URL_SAFE_NO_PAD.encode(b"{\"organizations\":[{\"id\":\"org-456\"}]}");
    let jwt = format!("{header}.{payload}.");
    let tokens = OAuthTokenResponse {
        access_token: jwt,
        refresh_token: None,
        id_token: None,
        expires_in: None,
    };

    assert_eq!(extract_account_metadata_from_tokens(&tokens), (None, None));
}

#[tokio::test]
async fn test_manager_initial_state() {
    let temp = tempfile::tempdir().unwrap();
    let manager = CodexOAuthManager::open_legacy_fixture(temp.path().to_path_buf());
    assert!(!manager.is_authenticated().await);
    assert!(manager.list_accounts().await.is_empty());
}

#[tokio::test]
async fn test_manager_save_and_load() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().to_path_buf();
    let credential_id;
    {
        let manager = CodexOAuthManager::open_legacy_fixture(path.clone());
        let account = manager
            .add_account_internal(
                "acc-123".to_string(),
                "rt-secret".to_string(),
                Some("user@example.com".to_string()),
                "at-secret".to_string(),
                Some(3600),
            )
            .await
            .unwrap();
        credential_id = account.id.clone();
        assert_ne!(account.id, "acc-123");
        assert_eq!(account.chatgpt_account_id.as_deref(), Some("acc-123"));
        let json = serde_json::to_string(&account).unwrap();
        assert!(!json.contains("rt-secret"));
        assert!(!json.contains("at-secret"));
    }

    let manager2 = CodexOAuthManager::open_legacy_fixture(path);
    let accounts = manager2.list_accounts().await;
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, credential_id);
    assert_eq!(accounts[0].chatgpt_account_id.as_deref(), Some("acc-123"));
}

#[tokio::test]
async fn test_remove_account() {
    let temp = tempfile::tempdir().unwrap();
    let manager = CodexOAuthManager::open_legacy_fixture(temp.path().to_path_buf());

    let first = manager
        .add_account_internal(
            "acc-123".to_string(),
            "rt".to_string(),
            Some("a@example.com".to_string()),
            "at".to_string(),
            Some(3600),
        )
        .await
        .unwrap();
    let second = manager
        .add_account_internal(
            "acc-456".to_string(),
            "rt2".to_string(),
            Some("b@example.com".to_string()),
            "at2".to_string(),
            Some(3600),
        )
        .await
        .unwrap();

    manager.remove_account(&first.id).await.unwrap();
    let accounts = manager.list_accounts().await;
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, second.id);
}

#[tokio::test]
async fn same_workspace_two_users_coexist_under_distinct_credential_ids() {
    let temp = tempfile::tempdir().unwrap();
    let manager = CodexOAuthManager::open_legacy_fixture(temp.path().to_path_buf());
    let alice = manager
        .add_account_internal(
            "team-workspace".to_string(),
            "alice-rt".to_string(),
            Some("alice@example.com".to_string()),
            "alice-at".to_string(),
            Some(3600),
        )
        .await
        .unwrap();
    let bob = manager
        .add_account_internal(
            "team-workspace".to_string(),
            "bob-rt".to_string(),
            Some("bob@example.com".to_string()),
            "bob-at".to_string(),
            Some(3600),
        )
        .await
        .unwrap();
    assert_ne!(alice.id, bob.id);
    assert_eq!(alice.chatgpt_account_id, bob.chatgpt_account_id);
    let listed = manager.list_accounts().await;
    assert_eq!(listed.len(), 2);
    assert_eq!(
        manager.chatgpt_account_id_for(&alice.id).await.as_deref(),
        Some("team-workspace")
    );
}

#[tokio::test]
async fn v1_store_migrates_to_credential_ids_and_keeps_backup() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("codex_oauth_auth.json");
    let v1 = serde_json::json!({
        "version": 1,
        "default_account_id": "ws-shared",
        "accounts": {
            "ws-shared": {
                "account_id": "ws-shared",
                "email": "user@example.com",
                "refresh_token": "legacy-rt",
                "authenticated_at": 1
            }
        }
    });
    fs::write(&path, serde_json::to_vec(&v1).unwrap()).unwrap();
    let manager = CodexOAuthManager::open_legacy_fixture(temp.path().to_path_buf());
    let backup = path.with_extension("json.v1.bak");
    assert!(backup.exists());
    let migrated: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(migrated["version"], 2);
    let accounts = migrated["accounts"].as_object().unwrap();
    assert_eq!(accounts.len(), 1);
    let credential_id = accounts.keys().next().unwrap();
    assert_ne!(credential_id.as_str(), "ws-shared");
    assert_eq!(accounts[credential_id]["chatgpt_account_id"], "ws-shared");
    let accounts = manager.list_accounts().await;
    assert_eq!(accounts.len(), 1);
    assert_ne!(accounts[0].id, "ws-shared");
    assert_eq!(accounts[0].chatgpt_account_id.as_deref(), Some("ws-shared"));
}

#[test]
fn account_debug_redacts_refresh_token() {
    let data = CodexAccountData {
        credential_id: "cred".to_string(),
        chatgpt_account_id: "ws".to_string(),
        email: None,
        refresh_token: "super-secret".to_string(),
        authenticated_at: 1,
        id_token: None,
        token_updated_at_ms: 0,
    };
    let rendered = format!("{data:?}");
    assert!(!rendered.contains("super-secret"));
    assert!(rendered.contains("<redacted>"));
}

#[test]
fn unique_workspace_binding_remaps_ambiguous_unbinds() {
    let mut map = HashMap::new();
    map.insert("ws-unique".to_string(), vec!["cred-a".to_string()]);
    map.insert(
        "ws-shared".to_string(),
        vec!["cred-b".to_string(), "cred-c".to_string()],
    );
    let valid: std::collections::HashSet<String> = map.values().flatten().cloned().collect();

    assert_eq!(
        remap_managed_account_binding("cred-a", &valid, &map),
        BindingRemap::Keep
    );
    assert_eq!(
        remap_managed_account_binding("ws-unique", &valid, &map),
        BindingRemap::Replace("cred-a".to_string())
    );
    assert_eq!(
        remap_managed_account_binding("ws-shared", &valid, &map),
        BindingRemap::Unbind
    );
    assert_eq!(
        remap_managed_account_binding("missing", &valid, &map),
        BindingRemap::Unbind
    );
}

#[test]
fn corrupt_store_does_not_count_as_loaded() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("codex_oauth_auth.json"), "{not-json").unwrap();
    let manager = CodexOAuthManager::open_legacy_fixture(temp.path().to_path_buf());
    assert!(!manager.store_loaded());
}

#[test]
fn missing_store_is_an_empty_successful_load() {
    let temp = tempfile::tempdir().unwrap();
    let manager = CodexOAuthManager::open_legacy_fixture(temp.path().to_path_buf());
    assert!(manager.store_loaded());
}

#[tokio::test]
async fn v2_reload_is_idempotent_and_keeps_the_v1_backup() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("codex_oauth_auth.json");
    let v1 = serde_json::json!({
        "version": 1,
        "default_account_id": "ws-shared",
        "accounts": {
            "ws-shared": {
                "account_id": "ws-shared",
                "email": "user@example.com",
                "refresh_token": "legacy-rt",
                "authenticated_at": 1
            }
        }
    });
    fs::write(&path, serde_json::to_vec(&v1).unwrap()).unwrap();
    let first = CodexOAuthManager::open_legacy_fixture(temp.path().to_path_buf());
    let first_id = first.list_accounts().await[0].id.clone();
    let backup = fs::read_to_string(path.with_extension("json.v1.bak")).unwrap();
    let second = CodexOAuthManager::open_legacy_fixture(temp.path().to_path_buf());
    assert_eq!(second.list_accounts().await[0].id, first_id);
    assert_eq!(
        fs::read_to_string(path.with_extension("json.v1.bak")).unwrap(),
        backup
    );
    assert!(backup.contains("ws-shared"));
    assert!(second.store_loaded());
}

#[tokio::test]
async fn missing_bound_credential_does_not_yield_another_routing_id() {
    let temp = tempfile::tempdir().unwrap();
    let manager = CodexOAuthManager::open_legacy_fixture(temp.path().to_path_buf());
    let alice = manager
        .add_account_internal(
            "ws".to_string(),
            "alice-rt".to_string(),
            Some("alice@example.com".to_string()),
            "alice-at".to_string(),
            Some(3600),
        )
        .await
        .unwrap();
    assert!(manager.chatgpt_account_id_for("deleted-id").await.is_none());
    assert_eq!(
        manager.chatgpt_account_id_for(&alice.id).await.as_deref(),
        Some("ws")
    );
    assert!(matches!(
        manager.get_valid_token_for_account("deleted-id").await,
        Err(CodexOAuthError::AccountNotFound(_))
    ));
}

#[test]
fn oauth_status_errors_do_not_embed_response_bodies() {
    let failed = CodexOAuthError::TokenFetchFailed("OAuth 轮询失败 (401)".to_string());
    let rendered = failed.to_string();
    assert!(!rendered.contains("access_token"));
    assert!(!rendered.contains("refresh_token"));
    assert!(!rendered.contains("{"));
    assert!(rendered.contains("401"));
}
