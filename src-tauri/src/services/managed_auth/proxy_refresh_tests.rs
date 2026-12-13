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
        access_expires_at: None,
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
                .replace_grant(&credential.secret_handle, &next, bundle.encode().unwrap())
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
            .create_grant(&credential.secret_handle, bytes)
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
    let resumed = fence::read_state(&service.secrets, &credential).unwrap();
    assert!(
        matches!(resumed, GrantState::Cooling{retry_at,attempts:2,server:false} if retry_at<=chrono::Utc::now().timestamp())
    );
    assert!(service.apply_connection_action(&request, None).is_err());
    let limited = GrantState::Cooling {
        retry_at: chrono::Utc::now().timestamp() + 3600,
        attempts: 0,
        server: true,
    };
    service
        .publish_grant_state(&credential, resumed, limited)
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
    for (purpose, consumer) in [
        (
            CredentialPurpose::ProxyUpstream,
            ManagedAuthConsumer::FyagentProxy,
        ),
        (
            CredentialPurpose::OpencodeProvider,
            ManagedAuthConsumer::Opencode,
        ),
    ] {
        assert_interrupted_relogin_recovered(purpose, consumer);
    }
}

fn assert_interrupted_relogin_recovered(purpose: CredentialPurpose, consumer: ManagedAuthConsumer) {
    let material = || {
        let mut sample = input();
        sample.purpose = purpose;
        sample.consumer = Some(consumer);
        sample.make_default = purpose == CredentialPurpose::ProxyUpstream;
        sample
    };
    use crate::services::secret::MemoryFailureMode;
    let dir = tempfile::tempdir().unwrap();
    let vault = MemorySecretBackend::new();
    let db = Arc::new(Database::memory().unwrap());
    let service = ManagedAuthService::new(
        db.clone(),
        SecretService::new(vault.clone()),
        dir.path().into(),
    );
    let old = service.provision_legacy_credential(material()).unwrap();
    let injected = vault.clone();
    db.set_change_listener(move |table| {
        if table == "managed_auth_credentials" {
            injected.set_mode(MemoryFailureMode::Locked);
        }
    })
    .unwrap();
    let mut fresh = material();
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

fn member_jwt(workspace: &str, member: &str) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let claims = serde_json::json!({"chatgpt_account_id":workspace,"chatgpt_user_id":member});
    format!("e30.{}.sig", URL_SAFE_NO_PAD.encode(claims.to_string()))
}

#[test]
fn refresh_cannot_publish_a_different_member_or_workspace() {
    use crate::services::managed_auth::providers::openai::{extract_identity, OpenAiTokenGrant};
    for (workspace, member) in [("same", "other"), ("other", "original")] {
        let dir = tempfile::tempdir().unwrap();
        let service = ManagedAuthService::new(
            Arc::new(Database::memory().unwrap()),
            SecretService::new(MemorySecretBackend::new()),
            dir.path().into(),
        );
        let mut initial = input();
        let original = OpenAiTokenGrant {
            access_token: member_jwt("same", "original"),
            id_token: None,
            refresh_token: None,
            expires_in: None,
        };
        let identity = extract_identity(&original).unwrap();
        initial.provider_subject = identity.subject;
        initial.provider_tenant = identity.tenant;
        let old = service.provision_legacy_credential(initial).unwrap();
        let result = runtime().block_on(service.resolve_credential_access_with(
            old.clone(),
            None,
            |_, _| async { Ok(grant(&member_jwt(workspace, member))) },
        ));
        assert!(matches!(result, Err(ManagedAuthCoreError::Conflict)));
        let row = service
            .repository
            .get_credential(&old.credential_id)
            .unwrap()
            .unwrap();
        assert_eq!(row.generation, old.generation);
        assert_eq!(row.status, CredentialStatus::RequiresReauth);
        assert!(service.admitted_bundle(&row).is_err());
    }
}

#[test]
fn mismatched_default_scope_is_not_used_or_treated_as_absent() {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::memory().unwrap());
    let service = ManagedAuthService::new(
        db.clone(),
        SecretService::new(MemorySecretBackend::new()),
        dir.path().into(),
    );
    let old = service.provision_legacy_credential(input()).unwrap();
    runtime()
        .block_on(
            service.resolve_credential_access_with(old.clone(), None, |_, _| async {
                Ok(grant("cached-fixture"))
            }),
        )
        .unwrap();
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE managed_auth_defaults SET provider='xai' WHERE credential_id=?1",
            [&old.credential_id],
        )
        .unwrap();
    let result =
        runtime().block_on(service.resolve_access_material(ManagedAuthProvider::Xai, None));
    assert!(matches!(result, Err(ManagedAuthCoreError::Conflict)));
}

#[test]
fn restored_legacy_file_must_not_recreate_a_missing_rotated_slot() {
    let (service, old, _dir) = fixture();
    runtime()
        .block_on(
            service.resolve_credential_access_with(old.clone(), None, |_, _| async {
                Ok(grant("cached-fixture"))
            }),
        )
        .unwrap();
    let rotated = service
        .repository
        .get_credential(&old.credential_id)
        .unwrap()
        .unwrap();
    service
        .secrets
        .delete_grant(&rotated.secret_handle)
        .unwrap();
    let mut restored = input();
    restored.migration_id = Some(CODEX_MIGRATION_ID);
    assert!(service.provision_legacy_credential(restored).is_err());
    assert!(service.readback_bundle(&rotated.secret_handle).is_err());
}

#[test]
fn vault_interruption_after_refresh_sql_is_reconciled_without_a_second_exchange() {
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
    let result = runtime().block_on(service.resolve_credential_access_with(
        old.clone(),
        None,
        |_, _| async { Ok(grant("cached-fixture")) },
    ));
    assert!(result.is_err());
    vault.set_mode(MemoryFailureMode::Healthy);
    db.set_change_listener(|_| {}).unwrap();
    let committed = service
        .repository
        .get_credential(&old.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(committed.generation, old.generation + 1);
    drop(service);
    let reopened = ManagedAuthService::new(db, SecretService::new(vault), dir.path().into());
    reopened.startup().unwrap();
    assert_eq!(
        reopened
            .admitted_bundle(&committed)
            .unwrap()
            .refresh_token(),
        Some("synthetic-rotated-refresh")
    );
    assert!(reopened.admitted_bundle(&old).is_err());
}

#[test]
fn deleting_an_unanchored_restored_row_cannot_delete_another_accounts_slot() {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::memory().unwrap());
    let service = ManagedAuthService::new(
        db.clone(),
        SecretService::new(MemorySecretBackend::new()),
        dir.path().into(),
    );
    let mut material = input();
    material.make_default = false;
    let owner = service.provision_legacy_credential(material).unwrap();
    let foreign = stable_credential_id(
        owner.provider,
        owner.purpose,
        owner.consumer,
        "foreign-legacy",
    );
    db.conn.lock().unwrap().execute("UPDATE managed_auth_credentials SET credential_id=?1,legacy_account_id='foreign-legacy' WHERE credential_id=?2",rusqlite::params![foreign,owner.credential_id]).unwrap();
    let row = service
        .repository
        .get_credential(&foreign)
        .unwrap()
        .unwrap();
    assert!(service.remove_credential_record(&row).is_err());
    assert!(service.readback_bundle(&owner.secret_handle).is_ok());
}

#[test]
fn blocked_restore_cannot_return_to_legacy_refresh() {
    let (service, old, dir) = fixture();
    service.remove_credential_record(&old).unwrap();
    let source = dir.path().join("codex_oauth_auth.json");
    std::fs::write(&source,r#"{"version":2,"accounts":{"refresh-fixture":{"credential_id":"refresh-fixture","chatgpt_account_id":"fixture-subject","email":"fixture@example.test","refresh_token":"synthetic-refresh","authenticated_at":1700000000}}}"#).unwrap();
    service.startup().unwrap();
    assert!(source.exists());
    assert!(service.legacy_store_sealed(CODEX_MIGRATION_ID));
    assert!(service
        .repository
        .list_all_credentials()
        .unwrap()
        .is_empty());
}

#[test]
fn id_and_access_claims_must_agree_even_with_an_explicit_member() {
    use crate::services::managed_auth::providers::openai::{
        extract_identity, refresh_matches_identity, OpenAiTokenGrant,
    };
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let jwt = |claims: serde_json::Value| {
        format!("e30.{}.sig", URL_SAFE_NO_PAD.encode(claims.to_string()))
    };
    let mut grant = OpenAiTokenGrant {
        id_token: Some(jwt(
            serde_json::json!({"chatgpt_account_id":"work","chatgpt_user_id":"member-a","sub":"subject-a"}),
        )),
        access_token: jwt(serde_json::json!({"chatgpt_account_id":"work","sub":"subject-a"})),
        refresh_token: None,
        expires_in: None,
    };
    let a = extract_identity(&grant).unwrap();
    grant.access_token = jwt(serde_json::json!({"chatgpt_account_id":"work","sub":"subject-b"}));
    assert!(!refresh_matches_identity(
        ManagedAuthProvider::Openai,
        &a.subject,
        &a.tenant,
        &grant.access_token,
        grant.id_token.as_deref()
    ));
    assert!(extract_identity(&grant).is_err());
}

#[test]
fn ignored_rotation_can_be_retired_after_restart_without_reenabling_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let vault = MemorySecretBackend::new();
    let db = Arc::new(Database::memory().unwrap());
    let open = || {
        ManagedAuthService::new(
            db.clone(),
            SecretService::new(vault.clone()),
            dir.path().into(),
        )
    };
    let service = open();
    let old = service.provision_legacy_credential(input()).unwrap();
    db.conn.lock().unwrap().execute_batch("CREATE TEMP TRIGGER refuse_version BEFORE UPDATE OF generation ON managed_auth_credentials BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let result = runtime().block_on(service.resolve_credential_access_with(
        old.clone(),
        None,
        |_, _| async { Ok(grant("fixture-rotated")) },
    ));
    assert!(result.is_err());
    db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER refuse_version")
        .unwrap();
    drop(service);
    let recovered = open();
    recovered.startup().unwrap();
    let current = recovered
        .repository
        .get_credential(&old.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(current.generation, old.generation);
    assert!(recovered.admitted_bundle(&current).is_err());
    recovered.remove_credential_record(&current).unwrap();
    assert!(!vault.contains(old.secret_handle.secret_ref()));
}

#[test]
fn new_login_after_restoring_a_database_without_the_replacing_row_retires_both_slots() {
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
    fresh.refresh_token = Some(Zeroizing::new("synthetic-second".into()));
    assert!(service
        .provision_confirmed_grant(Some(&old), fresh)
        .is_err());
    vault.set_mode(MemoryFailureMode::Healthy);
    db.set_change_listener(|_| {}).unwrap();
    let second = service
        .repository
        .get_credential(&old.credential_id)
        .unwrap()
        .unwrap();
    assert_ne!(
        old.secret_handle.secret_ref(),
        second.secret_handle.secret_ref()
    );
    drop(service);
    let restored = ManagedAuthService::new(
        Arc::new(Database::memory().unwrap()),
        SecretService::new(vault.clone()),
        dir.path().into(),
    );
    restored.startup().unwrap();
    let mut third = input();
    third.refresh_token = Some(Zeroizing::new("synthetic-third".into()));
    let current = restored.provision_confirmed_grant(None, third).unwrap();
    assert!(restored.admitted_bundle(&current).is_ok());
    restored.remove_credential_record(&current).unwrap();
    assert!(!vault.contains(old.secret_handle.secret_ref()));
    assert!(!vault.contains(second.secret_handle.secret_ref()));
}

#[test]
fn ignored_rotation_then_unpublished_login_retains_the_retirement_proof() {
    let dir = tempfile::tempdir().unwrap();
    let vault = MemorySecretBackend::new();
    let db = Arc::new(Database::memory().unwrap());
    let open = || {
        ManagedAuthService::new(
            db.clone(),
            SecretService::new(vault.clone()),
            dir.path().into(),
        )
    };
    let service = open();
    let old = service.provision_legacy_credential(input()).unwrap();
    db.conn.lock().unwrap().execute_batch("CREATE TEMP TRIGGER refuse_version BEFORE UPDATE OF generation ON managed_auth_credentials BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let result = runtime().block_on(service.resolve_credential_access_with(
        old.clone(),
        None,
        |_, _| async { Ok(grant("fixture-rotated")) },
    ));
    assert!(result.is_err());
    drop(service);
    let retry = open();
    retry.startup().unwrap();
    let mut fresh = input();
    fresh.refresh_token = Some(Zeroizing::new("synthetic-second".into()));
    assert!(retry.provision_confirmed_grant(Some(&old), fresh).is_err());
    drop(retry);
    db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER refuse_version")
        .unwrap();
    let recovered = open();
    recovered.startup().unwrap();
    let current = recovered
        .repository
        .get_credential(&old.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(current.generation, old.generation);
    assert!(recovered.admitted_bundle(&current).is_err());
    recovered.remove_credential_record(&current).unwrap();
    assert!(!vault.contains(old.secret_handle.secret_ref()));
}

#[test]
fn new_login_after_empty_restore_retires_the_active_orphan() {
    let dir = tempfile::tempdir().unwrap();
    let vault = MemorySecretBackend::new();
    let db = Arc::new(Database::memory().unwrap());
    let service = ManagedAuthService::new(
        db.clone(),
        SecretService::new(vault.clone()),
        dir.path().into(),
    );
    let old = service.provision_legacy_credential(input()).unwrap();
    drop(service);
    let restored = ManagedAuthService::new(
        Arc::new(Database::memory().unwrap()),
        SecretService::new(vault.clone()),
        dir.path().into(),
    );
    restored.startup().unwrap();
    let mut third = input();
    third.refresh_token = Some(Zeroizing::new("synthetic-third".into()));
    let current = restored.provision_confirmed_grant(None, third).unwrap();
    assert!(restored.admitted_bundle(&current).is_ok());
    restored.remove_credential_record(&current).unwrap();
    assert!(!vault.contains(old.secret_handle.secret_ref()));

    assert!(!vault.contains(current.secret_handle.secret_ref()));
}

#[test]
fn interrupted_first_login_never_loses_the_vault_handle_across_an_empty_restore() {
    let mut interrupted = 0;
    for n in 0..48 {
        let dir = tempfile::tempdir().unwrap();
        let vault = MemorySecretBackend::new();
        let open = || {
            ManagedAuthService::new(
                Arc::new(Database::memory().unwrap()),
                SecretService::new(vault.clone()),
                dir.path().into(),
            )
        };
        let service = open();
        vault.interrupt_after(n);
        let result = service.provision_confirmed_grant(None, input());
        if result.is_ok() {
            break;
        }
        let Some(row) = service
            .repository
            .list_all_credentials()
            .unwrap()
            .into_iter()
            .next()
        else {
            continue;
        };
        let handle = row.credential.secret_handle;
        if !vault.contains(handle.secret_ref()) {
            continue;
        }
        interrupted += 1;
        drop(service);
        let recovered = open();
        recovered.startup().unwrap();
        let mut fresh = input();
        fresh.refresh_token = Some(Zeroizing::new("synthetic-recovery-login".into()));
        let current = recovered.provision_confirmed_grant(None, fresh).unwrap();
        recovered.remove_credential_record(&current).unwrap();
        assert!(
            !vault.contains(handle.secret_ref()),
            "old login left in native store at interruption {n}"
        );
    }
    assert!(interrupted > 0);
}

impl ManagedAuthService<MemorySecretBackend> {
    pub(crate) fn simulate_unknown_proxy_exchange(
        &self,
        credential: CredentialRecord,
        rejected: &str,
    ) {
        let result = runtime().block_on(self.resolve_credential_access_with(
            credential,
            Some(rejected),
            |_, _| async { Err(ProxyRefreshFailure::Unknown) },
        ));
        assert!(result.is_err());
    }
}
