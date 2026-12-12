//! Refresh policy tests use the real vault/CAS owner and an injected grant
//! exchange. They never call an authorization server or use a real account.

use super::*;
use crate::services::secret::MemorySecretBackend;
use std::sync::atomic::{AtomicUsize, Ordering};

fn fixture() -> (
    ManagedAuthService<MemorySecretBackend>,
    CredentialRecord,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let service = ManagedAuthService::new(
        Arc::new(Database::memory().unwrap()),
        SecretService::new(MemorySecretBackend::new()),
        dir.path().into(),
    );
    let credential = service.provision_legacy_credential(input()).unwrap();
    (service, credential, dir)
}

fn input() -> LegacyCredentialInput {
    LegacyCredentialInput {
        migration_id: None,
        provider: ManagedAuthProvider::Openai,
        purpose: CredentialPurpose::ProxyUpstream,
        consumer: Some(ManagedAuthConsumer::FyagentProxy),
        legacy_account_id: "refresh-fixture".into(),
        provider_subject: "fixture-subject".into(),
        provider_tenant: String::new(),
        login: "fixture@example.test".into(),
        display_name: None,
        avatar_url: None,
        access_token: None,
        refresh_token: Some(Zeroizing::new("synthetic-refresh".into())),
        id_token: None,
        desired_status: CredentialStatus::Ready,
        refresh_owner: RefreshOwner::Fyagent,
        authenticated_at: 1_700_000_000,
        make_default: true,
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn grant(access: &str) -> RefreshedGrant {
    RefreshedGrant {
        access_token: access.into(),
        refresh_token: Some("synthetic-rotated-refresh".into()),
        id_token: None,
        expires_in: Some(3600),
    }
}

#[test]
fn concurrent_expired_requests_share_one_refresh_and_preserve_lineage() {
    let (service, credential, _dir) = fixture();
    let calls = AtomicUsize::new(0);
    let calls = &calls;
    runtime().block_on(async {
        let resolve = || {
            service.resolve_credential_access_with(
                credential.clone(),
                None,
                |provider, token| async move {
                    assert_eq!(provider, ManagedAuthProvider::Openai);
                    assert_eq!(token.as_str(), "synthetic-refresh");
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    Ok(grant("synthetic-access"))
                },
            )
        };
        let (first, second, third) = tokio::join!(resolve(), resolve(), resolve());
        for material in [first.unwrap(), second.unwrap(), third.unwrap()] {
            assert_eq!(material.access_token(), "synthetic-access");
            assert_eq!(material.routing_subject(), Some("fixture-subject"));
            assert_eq!(material.credential.generation, credential.generation + 1);
            assert!(same_proxy_lineage(&credential, &material.credential));
            assert!(!format!("{material:?}").contains("synthetic-access"));
        }
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn forced_refresh_compares_rejected_token_and_coalesces_concurrent_401s() {
    let (service, credential, _dir) = fixture();
    let calls = AtomicUsize::new(0);
    let calls = &calls;
    runtime().block_on(async {
        let rejected = service
            .resolve_credential_access_with(credential, None, |_, _| async {
                Ok(grant("old-access"))
            })
            .await
            .unwrap();
        let retry = || {
            service.resolve_credential_access_with(
                rejected.credential.clone(),
                Some(rejected.access_token()),
                |_, token| async move {
                    assert_eq!(token.as_str(), "synthetic-rotated-refresh");
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    Ok(grant("fresh-access"))
                },
            )
        };
        let (first, second) = tokio::join!(retry(), retry());
        for material in [first.unwrap(), second.unwrap()] {
            assert_eq!(material.access_token(), "fresh-access");
            assert_eq!(
                material.credential.generation,
                rejected.credential.generation + 1
            );
        }
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn terminal_refresh_requires_reauth_but_transient_failure_keeps_session() {
    for terminal in [false, true] {
        let (service, credential, _dir) = fixture();
        let result = runtime().block_on(service.resolve_credential_access_with(
            credential.clone(),
            None,
            |_, _| async move {
                Err(if terminal {
                    ProxyRefreshFailure::Terminal
                } else {
                    ProxyRefreshFailure::Retriable
                })
            },
        ));
        if terminal {
            assert!(matches!(result, Err(ManagedAuthCoreError::Conflict)));
        } else {
            assert!(matches!(result, Err(ManagedAuthCoreError::Io)));
        }
        let current = service
            .repository
            .get_credential(&credential.credential_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            current.status,
            if terminal {
                CredentialStatus::RequiresReauth
            } else {
                CredentialStatus::Ready
            }
        );
        assert_eq!(current.generation, credential.generation);
        assert_eq!(
            service
                .readback_bundle(&current.secret_handle)
                .unwrap()
                .refresh_token(),
            Some("synthetic-refresh")
        );
    }
}

#[test]
fn deleted_credential_cannot_be_resurrected_by_inflight_refresh() {
    let (service, credential, _dir) = fixture();
    let result = runtime().block_on(service.resolve_credential_access_with(
        credential.clone(),
        None,
        |_, _| async {
            service.remove_credential_record(&credential).unwrap();
            Ok(grant("must-not-be-returned"))
        },
    ));
    assert!(matches!(result, Err(ManagedAuthCoreError::NotFound)));
    assert!(service
        .repository
        .get_credential(&credential.credential_id)
        .unwrap()
        .is_none());
}

#[test]
fn native_owner_change_during_refresh_rejects_success_and_terminal_failure() {
    for terminal in [false, true] {
        let (service, credential, _dir) = fixture();
        let result = runtime().block_on(service.resolve_credential_access_with(
            credential.clone(),
            None,
            |_, _| async {
                assert!(service
                    .repository
                    .transfer_refresh_owner(
                        &credential.credential_id,
                        credential.generation,
                        RefreshOwner::Fyagent,
                        RefreshOwner::CodexNative,
                        chrono::Utc::now().timestamp(),
                    )
                    .unwrap());
                if terminal {
                    Err(ProxyRefreshFailure::Terminal)
                } else {
                    Ok(grant("must-not-be-returned"))
                }
            },
        ));
        assert!(matches!(result, Err(ManagedAuthCoreError::Stale)));
        let current = service
            .repository
            .get_credential(&credential.credential_id)
            .unwrap()
            .unwrap();
        assert_eq!(current.refresh_owner, RefreshOwner::CodexNative);
        assert_eq!(current.status, CredentialStatus::Ready);
        assert_eq!(current.generation, credential.generation);
    }
}

#[test]
fn new_generation_during_http_is_not_used_as_a_fallback() {
    let (service, credential, _dir) = fixture();
    let result = runtime().block_on(service.resolve_credential_access_with(
        credential.clone(),
        None,
        |_, _| async {
            let bundle = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
                credential_id: credential.credential_id.clone(),
                provider: credential.provider,
                generation: credential.generation + 1,
                access_token: Some("other-access".into()),
                refresh_token: Some("other-refresh".into()),
                id_token: None,
                token_type: Some("Bearer".into()),
                granted_scopes: Vec::new(),
                issued_at: None,
                expires_at: Some(chrono::Utc::now().timestamp() + 3600),
            })
            .unwrap();
            // Simulate an authoritative external generation change while the
            // exchange is in flight; normal callers use the same lock.
            let next = credential.secret_handle.rotate();
            service
                .secrets
                .replace_reserved(
                    &credential.secret_handle,
                    &next,
                    bundle.encode().unwrap(),
                    SecretPurpose::ManagedOAuthCredential,
                )
                .unwrap();
            assert!(service
                .repository
                .update_secret_cas(
                    &credential.credential_id,
                    credential.generation,
                    RefreshOwner::Fyagent,
                    credential.generation + 1,
                    next.version(),
                    None,
                    CredentialStatus::Ready,
                    chrono::Utc::now().timestamp(),
                    None,
                )
                .unwrap());
            Ok(grant("stale-access"))
        },
    ));
    assert!(matches!(result, Err(ManagedAuthCoreError::Stale)));
    let current = service
        .repository
        .get_credential(&credential.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        service
            .readback_bundle(&current.secret_handle)
            .unwrap()
            .access_token(),
        Some("other-access")
    );
}

#[test]
fn relogin_with_same_account_and_generation_rejects_queued_old_request() {
    let (service, credential, _dir) = fixture();
    service.remove_credential_record(&credential).unwrap();
    let mut fresh = input();
    fresh.refresh_token = Some(Zeroizing::new("synthetic-relogin".into()));
    let replacement = service.provision_legacy_credential(fresh).unwrap();
    assert_eq!(replacement.credential_id, credential.credential_id);
    assert_eq!(replacement.generation, credential.generation);
    assert_ne!(
        replacement.secret_handle.secret_ref(),
        credential.secret_handle.secret_ref()
    );
    let result = runtime().block_on(service.resolve_credential_access_with(
        credential,
        None,
        |_, _| async { panic!("stale lineage must not refresh") },
    ));
    assert!(matches!(result, Err(ManagedAuthCoreError::Stale)));
}

#[test]
fn current_status_revocation_is_checked_before_cached_access_can_escape() {
    let (service, credential, _dir) = fixture();
    runtime().block_on(async {
        let material = service
            .resolve_credential_access_with(credential, None, |_, _| async {
                Ok(grant("cached-access"))
            })
            .await
            .unwrap();
        service
            .repository
            .set_status(
                &material.credential.credential_id,
                CredentialStatus::Revoked,
                chrono::Utc::now().timestamp(),
            )
            .unwrap();
        let result = service
            .resolve_credential_access_with(material.credential, None, |_, _| async {
                panic!("revoked session must not refresh")
            })
            .await;
        assert!(matches!(result, Err(ManagedAuthCoreError::Conflict)));
    });
}

// Re-create a stale business database and even put its old credential bytes
// back. The independent OS authority store must still refuse the stale grant.
fn restore_old_grant(deleted: bool, copy_authority: bool) {
    let dir = tempfile::tempdir().unwrap();
    let vault = MemorySecretBackend::new();
    let original = ManagedAuthService::new(
        Arc::new(Database::memory().unwrap()),
        SecretService::new(vault.clone()),
        dir.path().into(),
    );
    let credential = original.provision_legacy_credential(input()).unwrap();
    let row = original
        .repository
        .list_all_credentials()
        .unwrap()
        .pop()
        .unwrap();
    let backup = Database::memory().unwrap();
    backup
        .managed_auth_begin_provisioning(&NewCredential {
            identity: row.identity,
            credential: row.credential,
        })
        .unwrap();
    let bytes = original
        .readback_bundle(&credential.secret_handle)
        .unwrap()
        .encode()
        .unwrap();
    if deleted {
        original.remove_credential_record(&credential).unwrap();
    } else if copy_authority {
        let _ = runtime().block_on(original.resolve_credential_access_with(
            credential.clone(),
            None,
            |_, _| async { Err(ProxyRefreshFailure::Terminal) },
        ));
    }
    let restored = ManagedAuthService::new(
        Arc::new(backup),
        SecretService::new(if copy_authority {
            vault
        } else {
            MemorySecretBackend::new()
        }),
        dir.path().into(),
    );
    if deleted || !copy_authority {
        restored
            .secrets
            .create_reserved(
                &credential.secret_handle,
                bytes,
                SecretPurpose::ManagedOAuthCredential,
            )
            .unwrap();
    }
    restored.recover_credentials().unwrap();
    let sent = AtomicUsize::new(0);
    let result = runtime().block_on(restored.resolve_credential_access_with(
        credential,
        None,
        |_, _| async {
            sent.fetch_add(1, Ordering::SeqCst);
            Ok(grant("stale"))
        },
    ));
    assert_eq!(sent.load(Ordering::SeqCst), 0);
    assert!(result.is_err());
}

#[test]
fn rollback_fence_refuses_restored_deleted_grant() {
    restore_old_grant(true, true);
}

#[test]
fn rollback_fence_refuses_restored_terminal_grant() {
    restore_old_grant(false, true);
}

#[test]
fn rollback_fence_refuses_grant_with_missing_authority() {
    restore_old_grant(false, false);
}

#[test]
fn rollback_fence_aborted_exchange_cannot_replay_on_restart() {
    let (service, credential, _dir) = fixture();
    runtime().block_on(async {
        let (entered, started) = tokio::sync::oneshot::channel();
        {
            let attempt =
                service.resolve_credential_access_with(credential.clone(), None, |_, _| async {
                    entered.send(()).unwrap();
                    std::future::pending().await
                });
            tokio::select! {
                _ = started => {}
                _ = attempt => panic!("unexpected completion"),
            }
        }
        let result = service
            .resolve_credential_access_with(credential, None, |_, _| async {
                panic!("must not resend after an ambiguous network outcome")
            })
            .await;
        assert!(result.is_err());
    });
}

#[cfg(unix)]
#[test]
fn read_only_publication_directory_refuses_exchange_before_network() {
    use std::os::unix::fs::PermissionsExt;
    let (service, credential, dir) = fixture();
    let original = std::fs::metadata(dir.path()).unwrap().permissions();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let sent = AtomicUsize::new(0);
    let result = runtime().block_on(service.resolve_credential_access_with(
        credential,
        None,
        |_, _| async {
            sent.fetch_add(1, Ordering::SeqCst);
            Ok(grant("must-not-send"))
        },
    ));
    std::fs::set_permissions(dir.path(), original).unwrap();
    assert_eq!(sent.load(Ordering::SeqCst), 0);
    assert!(result.is_err());
}

#[test]
fn unsent_refresh_backs_off_across_restart_before_issuing_another_exchange() {
    let dir = tempfile::tempdir().unwrap();
    let backend = MemorySecretBackend::new();
    let db = Arc::new(Database::memory().unwrap());
    let make_service = || {
        ManagedAuthService::new(
            db.clone(),
            SecretService::new(backend.clone()),
            dir.path().into(),
        )
    };
    let first = make_service();
    let credential = first.provision_legacy_credential(input()).unwrap();
    let attempts = AtomicUsize::new(0);
    runtime().block_on(async {
        for service in [first, make_service()] {
            let result = service
                .resolve_credential_access_with(credential.clone(), None, |_, _| async {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    Err(ProxyRefreshFailure::Retriable)
                })
                .await;
            assert!(result.is_err());
        }
    });
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[test]
fn apparent_ready_grant_with_unknown_outcome_cannot_be_default_or_present_as_connected() {
    let (service, credential, _dir) = fixture();
    let overview = || {
        service
            .observe_overview_inner_with_proxy_observer(|_, _, _| Some(true))
            .unwrap()
    };
    let old = overview().accounts.remove(0);
    let result = runtime().block_on(service.resolve_credential_access_with(
        credential,
        None,
        |_, _| async { Err(ProxyRefreshFailure::Unknown) },
    ));
    assert!(result.is_err());
    let current = overview();
    assert_ne!(current.accounts[0].health, ManagedAuthHealth::Ready);
    assert!(current.accounts[0]
        .reason_codes
        .contains(&ManagedAuthReasonCode::RefreshOutcomeUnknown));
    assert!(current
        .connections
        .iter()
        .filter(|c| c.consumer == ManagedAuthConsumer::FyagentProxy)
        .all(|c| c.auth_status != ManagedAuthConnectionState::Connected));
    assert!(service
        .set_default_account(&old.account_id, &old.revision)
        .is_err());
}

#[test]
fn server_retry_after_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let backend = MemorySecretBackend::new();
    let db = Arc::new(Database::memory().unwrap());
    let make_service = || {
        ManagedAuthService::new(
            db.clone(),
            SecretService::new(backend.clone()),
            dir.path().into(),
        )
    };
    let first = make_service();
    let credential = first.provision_legacy_credential(input()).unwrap();
    let until = chrono::Utc::now().timestamp() + 3600;
    runtime().block_on(async {
        let result = first
            .resolve_credential_access_with(credential.clone(), None, |_, _| async {
                Err(ProxyRefreshFailure::RateLimited(until))
            })
            .await;
        assert!(result.is_err());
        let restarted = make_service();
        assert!(
            matches!(fence::read_state(&restarted.secrets, &credential).unwrap(),
            GrantState::Cooling { retry_at, server: true, .. } if retry_at == until)
        );
        assert!(restarted
            .resolve_credential_access_with(credential, None, |_, _| async {
                panic!("server still asks us to wait")
            })
            .await
            .is_err());
    });
}

#[test]
fn manual_resume_only_clears_local_backoff_for_the_reviewed_attempt() {
    let (service, credential, _dir) = fixture();
    let pause = GrantState::Cooling {
        retry_at: chrono::Utc::now().timestamp() + 3600,
        attempts: 2,
        server: false,
    };
    service
        .publish_grant_state(&credential, GrantState::Active, pause)
        .unwrap();
    let connection = service
        .overview()
        .connections
        .into_iter()
        .find(|c| c.consumer == ManagedAuthConsumer::FyagentProxy)
        .unwrap();
    assert!(connection
        .reason_codes
        .contains(&ManagedAuthReasonCode::RefreshPaused));
    let request = ManagedAuthConnectionActionRequest {
        connection_id: connection.connection_id,
        expected_revision: connection.revision,
        action: ManagedAuthConnectionAction::Refresh,
        account_id: None,
    };
    service.apply_connection_action(&request, None).unwrap();
    fence::require(&service.secrets, &credential, GrantState::Active).unwrap();
    let limited = GrantState::Cooling {
        retry_at: chrono::Utc::now().timestamp() + 3600,
        attempts: 0,
        server: true,
    };
    service
        .publish_grant_state(&credential, GrantState::Active, limited)
        .unwrap();
    assert!(service.apply_connection_action(&request, None).is_err());
    fence::require(&service.secrets, &credential, limited).unwrap();
}

#[test]
fn an_old_token_is_not_a_fresh_login_after_deletion() {
    let (service, credential, _dir) = fixture();
    service.remove_credential_record(&credential).unwrap();
    assert!(service.provision_legacy_credential(input()).is_err());
    assert!(service
        .repository
        .list_all_credentials()
        .unwrap()
        .is_empty());
}

#[test]
fn a_rotating_grant_is_not_shareable_between_consumers() {
    let (service, _credential, _dir) = fixture();
    let mut duplicate = input();
    duplicate.purpose = CredentialPurpose::OpencodeProvider;
    duplicate.consumer = Some(ManagedAuthConsumer::Opencode);
    assert!(service.provision_legacy_credential(duplicate).is_err());
}

#[test]
fn relogin_interrupted_at_sql_publication_never_serves_the_old_grant() {
    use crate::services::secret::MemoryFailureMode;
    let dir = tempfile::tempdir().unwrap();
    let vault = MemorySecretBackend::new();
    let db = Arc::new(Database::memory().unwrap());
    let service = ManagedAuthService::new(
        db.clone(),
        SecretService::new(vault.clone()),
        dir.path().into(),
    );
    let old = service.provision_legacy_credential(input()).unwrap();
    let injected = vault.clone();
    db.set_change_listener(move |table| {
        if table == "managed_auth_credentials" {
            injected.set_mode(MemoryFailureMode::Locked);
        }
    })
    .unwrap();
    let mut fresh = input();
    fresh.refresh_token = Some(Zeroizing::new("fixture-replacement".into()));
    let result = service.provision_confirmed_grant(Some(&old), fresh);
    assert!(result.is_err());
    vault.set_mode(MemoryFailureMode::Healthy);
    db.set_change_listener(|_| {}).unwrap();
    let committed = service
        .repository
        .get_credential(&old.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(committed.generation, old.generation + 1);
    assert!(
        service.admitted_bundle(&old).is_err(),
        "previous grant still usable after SQL commit"
    );
    drop(service);
    let reopened =
        ManagedAuthService::new(db, SecretService::new(vault.clone()), dir.path().into());
    reopened.startup().unwrap();
    let current = reopened.admitted_bundle(&committed).unwrap();
    assert_eq!(current.refresh_token(), Some("fixture-replacement"));
    assert!(!vault.contains(old.secret_handle.secret_ref()));
    assert!(reopened.admitted_bundle(&old).is_err());
}
