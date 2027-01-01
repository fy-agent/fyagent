#![cfg(test)]
use super::*;
use crate::database::Database;
use crate::services::managed_auth::ManagedAuthConnectionState;
use crate::services::secret::{MemorySecretBackend, SecretService};
use axum::extract::Form;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use tempfile::tempdir;

mod guard_tests {
    include!("../login_guard_tests.rs");
}

fn jwt(payload: &str) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
    let body = URL_SAFE_NO_PAD.encode(payload.as_bytes());
    format!("{header}.{body}.sig")
}

fn token_json() -> serde_json::Value {
    let access = jwt(
        r#"{"sub":"user-1","chatgpt_account_id":"acct-login-1","email":"person@example.com","organizations":[{"id":"ws-1"}]}"#,
    );
    serde_json::json!({
        "access_token": access,
        "refresh_token": "refresh-login",
        "id_token": access,
        "expires_in": 3600
    })
}

async fn spawn_issuer(pending_polls: u32) -> String {
    let remaining = Arc::new(AtomicU32::new(pending_polls));
    let app = Router::new()
        .route(
            "/api/accounts/deviceauth/usercode",
            post(|| async {
                Json(serde_json::json!({
                    "device_auth_id": "device-auth-1",
                    "user_code": "ABCD-EFGH",
                    "expires_in": 120,
                    "interval": 1
                }))
            }),
        )
        .route(
            "/api/accounts/deviceauth/token",
            post({
                let remaining = Arc::clone(&remaining);
                move || {
                    let remaining = Arc::clone(&remaining);
                    async move {
                        if remaining.fetch_sub(1, Ordering::SeqCst) > 0 {
                            return (
                                StatusCode::FORBIDDEN,
                                Json(serde_json::json!({"error": "authorization_pending"})),
                            );
                        }
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "authorization_code": "one-time-code",
                                "code_verifier": "device-verifier"
                            })),
                        )
                    }
                }
            }),
        )
        .route(
            "/oauth/token",
            post(|Form(_form): Form<HashMap<String, String>>| async { Json(token_json()) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("issuer bind");
    let addr = listener.local_addr().expect("issuer addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("issuer serve");
    });
    format!("http://127.0.0.1:{}", addr.port())
}

fn service() -> (
    Arc<ManagedAuthService<MemorySecretBackend>>,
    tempfile::TempDir,
) {
    let dir = tempdir().expect("tempdir");
    let db = Arc::new(Database::memory().expect("db"));
    let service = Arc::new(ManagedAuthService::new(
        db,
        SecretService::new(MemorySecretBackend::new()),
        dir.path().to_path_buf(),
    ));
    (service, dir)
}

fn silent_browser(_: &str) -> Result<(), ErrorKind> {
    Ok(())
}

async fn wait_terminal(
    service: &ManagedAuthService<MemorySecretBackend>,
    session_id: &str,
) -> ManagedAuthLoginSessionSnapshot {
    for _ in 0..80 {
        let snapshot = service.get_login_session(session_id).expect("session");
        if let Some(review) = &snapshot.review {
            service
                .confirm_login(session_id, &review.confirmation_id)
                .unwrap();
        }
        if snapshot.terminal {
            return snapshot;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("login session did not terminate");
}

#[tokio::test(flavor = "multi_thread")]
async fn device_code_saves_account_without_leaking_device_auth_id() {
    let issuer = spawn_issuer(0).await;
    let (service, _dir) = service();
    service.set_login_hooks(LoginHooks {
        endpoints: OpenAiOAuthEndpoints::for_issuer(&issuer),
        open_browser: silent_browser,
        occupy_preferred: true,
        occupy_fallback: true,
        bind_ephemeral: false,
        fixed_state: None,
        fixed_pkce: None,
        bound_port: Arc::new(std::sync::Mutex::new(None)),
        open_count: Arc::new(AtomicU32::new(0)),
    });
    let snapshot = service
        .start_login(StartManagedAuthLoginRequest {
            provider: ManagedAuthProvider::Openai,
            purpose: ManagedAuthLoginPurpose::SaveOnly,
            consumer: None,
            method: ManagedAuthLoginMethod::BrowserLoopback,
            account_id: None,
        })
        .expect("start");
    assert_eq!(snapshot.method, ManagedAuthLoginMethod::DeviceCode);
    assert!(snapshot.can_cancel);
    assert!(!snapshot.can_switch_to_device_code);
    let finished = wait_terminal(&service, &snapshot.session_id).await;
    assert_eq!(finished.stage, ManagedAuthLoginStage::Completed);
    assert!(finished.account_id.is_some());
    assert!(finished.reason_code.is_none());
    let json = serde_json::to_string(&finished)
        .unwrap()
        .to_ascii_lowercase();
    for forbidden in [
        "device-auth-1",
        "device_auth_id",
        "refresh-login",
        "one-time-code",
        "device-verifier",
        "secretref",
        "access_token",
    ] {
        assert!(!json.contains(forbidden), "leaked {forbidden}");
    }
    let overview = serde_json::to_value(service.overview()).unwrap();
    assert_eq!(overview["providers"][0]["available"], true);
    assert_eq!(overview["accounts"].as_array().unwrap().len(), 1);
}

#[test]
fn purpose_for_login_isolates_opencode_from_proxy_and_codex() {
    let request = StartManagedAuthLoginRequest {
        provider: ManagedAuthProvider::Openai,
        purpose: ManagedAuthLoginPurpose::ConnectConsumer,
        consumer: Some(ManagedAuthConsumer::Opencode),
        method: ManagedAuthLoginMethod::DeviceCode,
        account_id: None,
    };
    assert_eq!(
        purpose_for_login(&request),
        (
            CredentialPurpose::OpencodeProvider,
            Some(ManagedAuthConsumer::Opencode)
        )
    );
    let proxy = StartManagedAuthLoginRequest {
        consumer: None,
        purpose: ManagedAuthLoginPurpose::SaveOnly,
        ..request
    };
    assert_eq!(
        purpose_for_login(&proxy),
        (
            CredentialPurpose::ProxyUpstream,
            Some(ManagedAuthConsumer::FyagentProxy)
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn device_code_saves_independent_opencode_session_without_writing_vendor_files() {
    let issuer = spawn_issuer(0).await;
    let (service, dir) = service();
    service.set_login_hooks(LoginHooks {
        endpoints: OpenAiOAuthEndpoints::for_issuer(&issuer),
        open_browser: silent_browser,
        occupy_preferred: true,
        occupy_fallback: true,
        bind_ephemeral: false,
        fixed_state: None,
        fixed_pkce: None,
        bound_port: Arc::new(std::sync::Mutex::new(None)),
        open_count: Arc::new(AtomicU32::new(0)),
    });
    let snapshot = service
        .start_login(StartManagedAuthLoginRequest {
            provider: ManagedAuthProvider::Openai,
            purpose: ManagedAuthLoginPurpose::ConnectConsumer,
            consumer: Some(ManagedAuthConsumer::Opencode),
            method: ManagedAuthLoginMethod::BrowserLoopback,
            account_id: None,
        })
        .expect("start");
    let finished = wait_terminal(&service, &snapshot.session_id).await;
    assert_eq!(finished.stage, ManagedAuthLoginStage::Completed);
    assert_eq!(finished.reason_code, None);
    assert_eq!(finished.connection_id, None);
    let rows = service.repository.list_all_credentials().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].credential.purpose,
        CredentialPurpose::OpencodeProvider
    );
    assert_eq!(
        rows[0].credential.consumer,
        Some(ManagedAuthConsumer::Opencode)
    );
    assert_eq!(rows[0].credential.refresh_owner, RefreshOwner::Fyagent);
    assert!(!dir.path().join("opencode-data").join("auth.json").exists());
    let openai = service
        .overview()
        .connections
        .into_iter()
        .find(|row| {
            row.consumer == ManagedAuthConsumer::Opencode
                && row.provider == Some(ManagedAuthProvider::Openai)
        })
        .expect("slot");
    assert_eq!(openai.auth_status, ManagedAuthConnectionState::Disconnected);
    assert!(!openai.pending_restart);
    assert!(openai
        .allowed_actions
        .contains(&super::super::ManagedAuthConnectionAction::ConnectAccount));
    assert!(!openai
        .reason_codes
        .contains(&ManagedAuthReasonCode::NativeProjectionUnavailable));
    let json = serde_json::to_string(&finished)
        .unwrap()
        .to_ascii_lowercase();
    for forbidden in [
        "refresh-login",
        "device-auth-1",
        "secretref",
        "access_token",
    ] {
        assert!(!json.contains(forbidden), "leaked {forbidden}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[serial_test::serial(managed_auth_loopback)]
async fn browser_callback_saves_codex_purpose_without_automatic_projection() {
    let issuer = spawn_issuer(0).await;
    let (service, dir) = service();
    let state = "fixed-state-value-32bytes-aaaa".to_string();
    let bound_port = Arc::new(std::sync::Mutex::new(None));
    service.set_login_hooks(LoginHooks {
        endpoints: OpenAiOAuthEndpoints::for_issuer(&issuer),
        open_browser: silent_browser,
        occupy_preferred: false,
        occupy_fallback: false,
        bind_ephemeral: true,
        fixed_state: Some(state.clone()),
        fixed_pkce: Some(generate_pkce()),
        bound_port: Arc::clone(&bound_port),
        open_count: Arc::new(AtomicU32::new(0)),
    });
    let snapshot = service
        .start_login(StartManagedAuthLoginRequest {
            provider: ManagedAuthProvider::Openai,
            purpose: ManagedAuthLoginPurpose::ConnectConsumer,
            consumer: Some(ManagedAuthConsumer::Codex),
            method: ManagedAuthLoginMethod::BrowserLoopback,
            account_id: None,
        })
        .expect("start");
    let mut port = None;
    for _ in 0..40 {
        port = *bound_port.lock().unwrap();
        if port.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let port = port.expect("loopback bound");
    let url = format!("http://127.0.0.1:{port}/auth/callback?code=browser-code&state={state}");
    reqwest::get(url).await.expect("callback");
    let finished = wait_terminal(&service, &snapshot.session_id).await;
    assert_eq!(finished.stage, ManagedAuthLoginStage::Completed);
    assert_eq!(finished.reason_code, None);
    assert_eq!(finished.connection_id, None);
    assert!(!dir.path().join("codex-home").join("auth.json").exists());
    assert!(!dir.path().join("codex-home").join("config.toml").exists());
    assert!(finished.account_id.is_some());
    let rows = service.repository.list_all_credentials().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].credential.purpose, CredentialPurpose::CodexNative);
    let expiry = rows[0]
        .credential
        .access_expires_at
        .expect("access expiry returned by exchange");
    assert!((3500..=3600).contains(&(expiry - chrono::Utc::now().timestamp())));
    assert_eq!(
        service
            .readback_bundle(&rows[0].credential.secret_handle)
            .unwrap()
            .expires_at(),
        Some(expiry)
    );
    service
        .assert_exchange_quota(&rows[0].credential.identity_id)
        .await;
    let json = serde_json::to_string(&finished)
        .unwrap()
        .to_ascii_lowercase();
    for forbidden in [
        "browser-code",
        "fixed-state-value-32bytes-aaaa",
        "code_verifier",
        "secretref",
        "access_token",
    ] {
        assert!(!json.contains(forbidden), "leaked {forbidden}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[serial_test::serial(managed_auth_loopback)]
async fn reopen_browser_login_opens_official_page_again_without_leaking_url() {
    let issuer = spawn_issuer(0).await;
    let (service, _dir) = service();
    let state = "fixed-state-value-32bytes-bbbb".to_string();
    let bound_port = Arc::new(std::sync::Mutex::new(None));
    let open_count = Arc::new(AtomicU32::new(0));
    service.set_login_hooks(LoginHooks {
        endpoints: OpenAiOAuthEndpoints::for_issuer(&issuer),
        open_browser: silent_browser,
        occupy_preferred: false,
        occupy_fallback: false,
        bind_ephemeral: true,
        fixed_state: Some(state.clone()),
        fixed_pkce: Some(generate_pkce()),
        bound_port: Arc::clone(&bound_port),
        open_count: Arc::clone(&open_count),
    });
    let snapshot = service
        .start_login(StartManagedAuthLoginRequest {
            provider: ManagedAuthProvider::Openai,
            purpose: ManagedAuthLoginPurpose::SaveOnly,
            consumer: None,
            method: ManagedAuthLoginMethod::BrowserLoopback,
            account_id: None,
        })
        .expect("start");
    for _ in 0..40 {
        if bound_port.lock().unwrap().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(bound_port.lock().unwrap().is_some(), "loopback bound");
    for _ in 0..40 {
        if open_count.load(Ordering::SeqCst) >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(open_count.load(Ordering::SeqCst) >= 1);
    let reopened = service.reopen_login(&snapshot.session_id).expect("reopen");
    assert!(!reopened.terminal);
    assert_eq!(open_count.load(Ordering::SeqCst), 2);
    let json = serde_json::to_string(&reopened)
        .unwrap()
        .to_ascii_lowercase();
    assert!(!json.contains("/oauth/authorize"));
    assert!(!json.contains("code_challenge"));
    assert!(!json.contains(&state.to_ascii_lowercase()));
    service.cancel_login(&snapshot.session_id).expect("cancel");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_drops_late_device_result() {
    let issuer = spawn_issuer(8).await;
    let (service, _dir) = service();
    service.set_login_hooks(LoginHooks {
        endpoints: OpenAiOAuthEndpoints::for_issuer(&issuer),
        open_browser: silent_browser,
        occupy_preferred: true,
        occupy_fallback: true,
        bind_ephemeral: false,
        fixed_state: None,
        fixed_pkce: None,
        bound_port: Arc::new(std::sync::Mutex::new(None)),
        open_count: Arc::new(AtomicU32::new(0)),
    });
    let snapshot = service
        .start_login(StartManagedAuthLoginRequest {
            provider: ManagedAuthProvider::Openai,
            purpose: ManagedAuthLoginPurpose::SaveOnly,
            consumer: None,
            method: ManagedAuthLoginMethod::DeviceCode,
            account_id: None,
        })
        .expect("start");
    tokio::time::sleep(Duration::from_millis(30)).await;
    let cancelled = service.cancel_login(&snapshot.session_id).expect("cancel");
    assert_eq!(cancelled.stage, ManagedAuthLoginStage::Cancelled);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(service
        .repository
        .list_all_credentials()
        .unwrap()
        .is_empty());
    let again = service.get_login_session(&snapshot.session_id).unwrap();
    assert_eq!(again.stage, ManagedAuthLoginStage::Cancelled);
}

#[test]
fn same_identity_can_hold_proxy_and_codex_sessions() {
    let (service, _dir) = service();
    let proxy = service
        .provision_legacy_credential(LegacyCredentialInput {
            migration_id: None,
            provider: ManagedAuthProvider::Openai,
            purpose: CredentialPurpose::ProxyUpstream,
            consumer: Some(ManagedAuthConsumer::FyagentProxy),
            legacy_account_id: "proxy_upstream:acct-1".into(),
            provider_subject: "acct-1".into(),
            provider_tenant: "ws-1".into(),
            login: "person@example.com".into(),
            display_name: None,
            avatar_url: None,
            access_token: None,
            refresh_token: Some(Zeroizing::new("proxy-refresh".into())),
            id_token: None,
            access_expires_at: None,
            desired_status: CredentialStatus::Ready,
            refresh_owner: RefreshOwner::Fyagent,
            authenticated_at: 1_700_000_000,
            make_default: true,
        })
        .expect("proxy");
    let token = jwt(r#"{"chatgpt_account_id":"acct-1","email":"person@example.com"}"#);
    let codex = service
        .provision_legacy_credential(LegacyCredentialInput {
            migration_id: None,
            provider: ManagedAuthProvider::Openai,
            purpose: CredentialPurpose::CodexNative,
            consumer: Some(ManagedAuthConsumer::Codex),
            legacy_account_id: "codex_native:acct-1".into(),
            provider_subject: "acct-1".into(),
            provider_tenant: "ws-1".into(),
            login: "person@example.com".into(),
            display_name: None,
            avatar_url: None,
            access_token: Some(Zeroizing::new(token.clone())),
            refresh_token: Some(Zeroizing::new("codex-refresh".into())),
            id_token: Some(Zeroizing::new(token)),
            access_expires_at: None,
            desired_status: CredentialStatus::Ready,
            refresh_owner: RefreshOwner::Fyagent,
            authenticated_at: 1_700_000_000,
            make_default: true,
        })
        .expect("codex");
    assert_eq!(proxy.identity_id, codex.identity_id);
    assert_ne!(proxy.credential_id, codex.credential_id);
    // A saved grant is not a connection. Keep both identity and count
    // assertions after a real projection into the isolated Codex home.
    let saved = service.overview();
    assert_eq!(saved.accounts[0].connected_consumer_count, 1);
    let observed = saved
        .connections
        .iter()
        .find(|c| c.consumer == ManagedAuthConsumer::Codex)
        .unwrap();
    assert!(observed.account_id.is_none());
    let selected = service
        .credentials_for_account(&codex.identity_id)
        .unwrap()
        .into_iter()
        .find(|row| row.credential.credential_id == codex.credential_id)
        .unwrap();
    service
        .apply_codex_handoff(&selected, &observed.revision, || false)
        .unwrap();
    let overview = service.overview();
    assert_eq!(overview.accounts.len(), 1);
    let account_id = overview.accounts[0].account_id.as_str();
    assert!(overview.connections.iter().any(|connection| {
        connection.consumer == ManagedAuthConsumer::Codex
            && connection.account_id.as_deref() == Some(account_id)
    }));
    assert!(overview.connections.iter().any(|connection| {
        connection.consumer == ManagedAuthConsumer::FyagentProxy
            && connection.account_id.as_deref() == Some(account_id)
    }));
    assert_eq!(overview.accounts[0].connected_consumer_count, 2);
}
