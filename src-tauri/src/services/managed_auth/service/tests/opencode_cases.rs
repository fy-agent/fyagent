#![cfg(test)]
use super::*;

#[test]
fn blocked_copilot_v1_does_not_seal_or_degrade_codex_migration() {
    let (service, dir) = service_with_memory();
    let codex = dir.path().join("codex_oauth_auth.json");
    std::fs::write(
            &codex,
            r#"{
              "version": 2,
              "accounts": {
                "legacy-credential": {
                  "credential_id": "legacy-credential",
                  "chatgpt_account_id": "workspace-subject",
                  "id_token": "e30.eyJjaGF0Z3B0X2FjY291bnRfaWQiOiJ3b3Jrc3BhY2Utc3ViamVjdCIsImNoYXRncHRfdXNlcl9pZCI6ImZpeHR1cmUtcGVyc29uIn0.sig",
                  "email": "person@example.com",
                  "refresh_token": "refresh-value",
                  "authenticated_at": 1700000000
                }
              },
              "default_account_id": "legacy-credential"
            }"#,
        )
        .expect("write codex");
    let copilot = dir.path().join("copilot_auth.json");
    std::fs::write(
        &copilot,
        r#"{"version":1,"accounts":{},"github_token":"token"}"#,
    )
    .expect("write copilot");
    service.startup().expect("startup");
    let backup = dir.path().join("codex_oauth_auth.json.managed-auth-v1.bak");
    assert!(
        backup.exists(),
        "successful Codex migration must still finalize"
    );
    assert!(!codex.exists());
    assert!(copilot.exists(), "blocked Copilot source must remain");
    assert!(service.legacy_store_sealed(CODEX_MIGRATION_ID));
    assert!(!service.legacy_store_sealed(COPILOT_MIGRATION_ID));
    let overview = service.overview();
    assert_eq!(overview.accounts.len(), 1);
    assert_eq!(overview.accounts[0].login, "person@example.com");
    assert_eq!(overview.accounts[0].health, ManagedAuthHealth::Ready);
    assert!(overview
        .reason_codes
        .contains(&ManagedAuthReasonCode::MigrationBlocked));
}

#[tokio::test]
async fn early_migration_read_failure_cannot_restore_plaintext_rotation() {
    use crate::proxy::providers::xai_oauth_auth::XaiOAuthManager;
    let (service, dir) = service_with_memory();
    let source = dir.path().join("xai_oauth_auth.json");
    let mut body = serde_json::to_vec(&serde_json::json!({
        "version": 1, "default_account_id": "fixture",
        "accounts": {"fixture": {"account_id": "fixture","authenticated_at": 42,
                    "refresh_token": "synthetic-revoked"}}
    }))
    .unwrap();
    body.resize(1024 * 1024 + 1, b' ');
    std::fs::write(&source, &body).unwrap();
    service.startup().unwrap();
    assert!(service
        .repository
        .get_migration(XAI_MIGRATION_ID)
        .unwrap()
        .is_none());
    assert_eq!(std::fs::read(&source).unwrap().len(), body.len());
    let manager = XaiOAuthManager::with_store_policy(
        dir.path().into(),
        service.legacy_store_sealed(XAI_MIGRATION_ID),
    );
    assert!(manager.list_accounts().await.is_empty());
    assert!(manager.default_account_id().await.is_none());
}

#[test]
fn empty_rotating_store_is_preserved_but_cannot_be_repopulated_as_a_fallback() {
    let (service, dir) = service_with_memory();
    let source = dir.path().join("codex_oauth_auth.json");
    std::fs::write(&source, r#"{"version":2,"accounts":{}}"#).expect("write");
    service.startup().expect("startup");
    assert!(source.exists());
    assert!(service.legacy_store_sealed(CODEX_MIGRATION_ID));
    assert!(service.legacy_store_sealed(XAI_MIGRATION_ID));
    assert!(!service.legacy_store_sealed(COPILOT_MIGRATION_ID));
    assert!(service
        .repository
        .get_migration(CODEX_MIGRATION_ID)
        .unwrap()
        .is_none());
    assert!(service.overview().accounts.is_empty());
}

#[test]
#[serial_test::serial]
fn empty_restore_after_opencode_publication_allows_fresh_login_without_touching_native() {
    let dir = tempfile::tempdir().unwrap();
    let _home = TestHome::set(dir.path());
    let db = Arc::new(Database::memory().unwrap());
    let vault = MemorySecretBackend::new();
    let open = || {
        ManagedAuthService::new(
            db.clone(),
            SecretService::new(vault.clone()),
            dir.path().into(),
        )
    };
    let service = open();
    let first = service
        .provision_legacy_credential(opencode_input("handoff"))
        .unwrap();
    let provider = first.provider;
    let path = service.opencode_auth_path();
    let action = ManagedAuthConnectionActionRequest {
        connection_id: opencode::slot_connection_id(provider),
        expected_revision: opencode::observe_auth_store(&path).revision,
        action: ManagedAuthConnectionAction::ConnectAccount,
        account_id: Some(first.identity_id.clone()),
    };
    let preview = service.preview_connection_action(&action).unwrap();
    db.conn.lock().unwrap().execute_batch("CREATE TEMP TRIGGER reject_oc BEFORE UPDATE OF refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner='opencode' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    assert!(service
        .apply_connection_action(&action, Some(&preview.preview_id))
        .is_err());
    let bytes = std::fs::read(&path).unwrap();
    drop(service);
    let restored = ManagedAuthService::new(
        Arc::new(Database::memory().unwrap()),
        SecretService::new(vault.clone()),
        dir.path().into(),
    );
    restored.recover_opencode().unwrap();
    let mut fresh = opencode_input("handoff");
    fresh.refresh_token = Some(Zeroizing::new("synthetic-new-opencode-grant".into()));
    let current = restored.provision_confirmed_grant(None, fresh).unwrap();
    restored.remove_credential_record(&current).unwrap();
    assert!(!vault.contains(first.secret_handle.secret_ref()));
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[test]
#[serial_test::serial]
fn removal_cannot_strand_a_published_opencode_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let _home = TestHome::set(dir.path());
    let db = Arc::new(Database::memory().unwrap());
    let vault = MemorySecretBackend::new();
    let open = || {
        ManagedAuthService::new(
            db.clone(),
            SecretService::new(vault.clone()),
            dir.path().into(),
        )
    };
    let service = open();
    let first = service
        .provision_legacy_credential(opencode_input("handoff"))
        .unwrap();
    let provider = first.provider;
    let path = service.opencode_auth_path();
    let action = ManagedAuthConnectionActionRequest {
        connection_id: opencode::slot_connection_id(provider),
        expected_revision: opencode::observe_auth_store(&path).revision,
        action: ManagedAuthConnectionAction::ConnectAccount,
        account_id: Some(first.identity_id.clone()),
    };
    let preview = service.preview_connection_action(&action).unwrap();
    db.conn.lock().unwrap().execute_batch("CREATE TEMP TRIGGER reject_oc BEFORE UPDATE OF refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner='opencode' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    assert!(service
        .apply_connection_action(&action, Some(&preview.preview_id))
        .is_err());
    let bytes = std::fs::read(&path).unwrap();
    db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_oc")
        .unwrap();
    assert!(
        service.remove_credential_record(&first).is_err(),
        "the preview no longer describes the owner"
    );
    drop(service);
    let recovered = open();
    recovered.recover_opencode().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let stored = recovered
        .repository
        .get_credential(&first.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.refresh_owner, RefreshOwner::Opencode);
    recovered.remove_credential_record(&stored).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let slot = fence::native_slot(&recovered.secrets, provider.as_str()).unwrap();
    assert!(slot.pending.is_none() && slot.active.is_none());
}

#[test]
#[serial_test::serial]
fn opencode_transfer_recovers_after_native_publication_and_requires_new_grant_after_disconnect() {
    for failure in [
            "BEFORE UPDATE OF refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner='opencode' BEGIN SELECT RAISE(IGNORE); END",
            "BEFORE INSERT ON managed_auth_connections WHEN NEW.consumer='opencode' BEGIN SELECT RAISE(ABORT,'fixture'); END",
        ] {
            let dir=tempfile::tempdir().unwrap();
            let _home=TestHome::set(dir.path());
            let db=Arc::new(Database::memory().unwrap());
            let vault=MemorySecretBackend::new();
            let open=||ManagedAuthService::new(db.clone(),SecretService::new(vault.clone()),dir.path().into());
            let service=open();
            let first=service.provision_legacy_credential(opencode_input("handoff")).unwrap();
            let provider=first.provider;
            let path=service.opencode_auth_path();
            let action=ManagedAuthConnectionActionRequest {
                connection_id:opencode::slot_connection_id(provider),
                expected_revision:opencode::observe_auth_store(&path).revision,
                action:ManagedAuthConnectionAction::ConnectAccount,
                account_id:Some(first.identity_id.clone()),
            };
            let preview=service.preview_connection_action(&action).unwrap();
            db.conn.lock().unwrap().execute_batch(&format!("CREATE TEMP TRIGGER reject_oc {failure};")).unwrap();
            assert!(service.apply_connection_action(&action,Some(&preview.preview_id)).is_err());
            let bytes=std::fs::read(&path).unwrap();
            assert!(service.admitted_bundle(&first).is_err());
            db.conn.lock().unwrap().execute_batch("DROP TRIGGER reject_oc").unwrap();
            drop(service);
            let recovered=open();
            recovered.startup().unwrap();
            recovered.recover_opencode().unwrap();
            assert_eq!(std::fs::read(&path).unwrap(),bytes);
            let stored=recovered.repository.get_credential(&first.credential_id).unwrap().unwrap();
            assert_eq!(stored.refresh_owner,RefreshOwner::Opencode);
            assert!(!recovered.detached_opencode(&stored));
            let actual=opencode::observe_auth_store(&path);
            let proof=recovered.owned_slot(provider).unwrap().unwrap();
            assert!(actual.slot_fingerprint(provider)==Some(&proof.fingerprint));
            let record=recovered.repository.list_connections().unwrap().into_iter().find(|c|c.consumer==ManagedAuthConsumer::Opencode).unwrap();
            assert_ne!(proof.fingerprint,record.desired_revision);
            let other=br#"{"openai":{"type":"api","key":"someone-else"}}"#;
            std::fs::write(&path,other).unwrap();
            let stale=opencode::observe_auth_store(&path);
            assert!(recovered.opencode_disconnect(provider,&stale.revision).is_err());
            assert!(recovered.opencode_ack_restart(provider,&stale.revision).is_err());
            assert_eq!(std::fs::read(&path).unwrap(),other);
            std::fs::write(&path,bytes).unwrap();
            let revision=opencode::observe_auth_store(&path).revision;
            recovered.opencode_disconnect(provider,&revision).unwrap();
            assert!(recovered.detached_opencode(&stored));
            let empty=opencode::observe_auth_store(&path);
            assert!(empty.slot_empty(provider));
            recovered.opencode_ack_restart(provider,&empty.revision).unwrap();
            let account=recovered.overview().accounts.into_iter().find(|a|a.account_id==stored.identity_id).unwrap();
            assert!(account.reauth_consumers.contains(&ManagedAuthConsumer::Opencode));
            assert!(recovered.admitted_bundle(&first).is_err());
            let mut fresh=opencode_input("handoff");
            fresh.refresh_token=Some(Zeroizing::new("new-login-rt".into()));
            let replacement=recovered.provision_confirmed_grant(Some(&stored),fresh).unwrap();
            assert_eq!(replacement.refresh_owner,RefreshOwner::Fyagent);
            assert!(replacement.secret_handle.secret_ref()!=first.secret_handle.secret_ref());
            assert!(recovered.admitted_bundle(&replacement).is_ok());
        }
}

#[test]
fn opencode_overview_observes_auth_json_without_leaking_tokens() {
    let (service, dir) = service_with_memory();
    let path = dir.path().join("opencode-data").join("auth.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "openai": {
                "type": "oauth",
                "refresh": "rt-secret",
                "access": "at-secret",
                "expires": 9
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let overview = service.overview();
    let opencode = overview
        .connections
        .iter()
        .filter(|row| row.consumer == ManagedAuthConsumer::Opencode)
        .collect::<Vec<_>>();
    assert_eq!(opencode.len(), 3);
    assert!(opencode.iter().any(|row| {
        row.provider == Some(ManagedAuthProvider::Openai)
            && row.auth_status == ManagedAuthConnectionState::Connected
    }));
    let text = serde_json::to_string(&overview)
        .unwrap()
        .to_ascii_lowercase();
    assert!(!text.contains("rt-secret"));
    assert!(!text.contains("at-secret"));
    assert!(!text.contains("auth.json"));
}

#[test]
#[serial_test::serial]
fn opencode_oversized_grant_is_rejected_before_secret_write() {
    let (service, dir, backend) = service_with_shared_memory();
    let _home = TestHome::set(dir.path());
    let mut input = opencode_input("opencode-oversized-grant");
    input.access_token = Some(Zeroizing::new(
        "a".repeat(crate::services::secret::MAX_GRANT_BYTES + 1),
    ));

    // Size validation precedes both the OS claim lookup and SQLite admission.
    assert!(matches!(
        service.provision_legacy_credential(input),
        Err(ManagedAuthCoreError::CredentialTooLarge)
    ));
    let rows = service
        .repository
        .list_all_credentials()
        .expect("credentials after rejected save");
    assert!(
        rows.is_empty(),
        "invalid grants must not leave a provisioning row"
    );
    assert_eq!(backend.operation_count(), 0, "no secret backend operations");
    assert!(!service.opencode_auth_path().exists());
}

#[test]
#[serial_test::serial]
fn connection_preview_cannot_apply_a_reauthenticated_target() {
    let (service, dir) = service_with_memory();
    let _home = TestHome::set(dir.path());
    let previous = service
        .provision_legacy_credential(opencode_input("preview"))
        .unwrap();
    let connection = service
        .overview()
        .connections
        .into_iter()
        .find(|c| {
            c.consumer == ManagedAuthConsumer::Opencode
                && c.provider == Some(ManagedAuthProvider::Openai)
        })
        .unwrap();
    let request = ManagedAuthConnectionActionRequest {
        connection_id: connection.connection_id,
        expected_revision: connection.revision,
        account_id: Some(previous.identity_id.clone()),
        action: ManagedAuthConnectionAction::ConnectAccount,
    };
    let preview = service.preview_connection_action(&request).unwrap();
    let mut changed = opencode_input("preview");
    changed.refresh_token = Some(Zeroizing::new("new-synthetic".into()));
    service
        .provision_confirmed_grant(Some(&previous), changed)
        .unwrap();
    assert!(service
        .apply_connection_action(&request, Some(&preview.preview_id))
        .is_err());
    assert!(!service.opencode_auth_path().exists());
}

#[test]
#[serial_test::serial]
fn opencode_connect_projects_independent_session_and_rejects_proxy_lineage() {
    let (service, dir) = service_with_memory();
    let _home = TestHome::set(dir.path());
    let proxy = service
        .provision_legacy_credential(sample_input("proxy-lineage", "refresh-value", true))
        .expect("proxy");
    let independent = service
        .provision_legacy_credential(opencode_input("opencode-session"))
        .expect("opencode");
    let overview = service.overview();
    let openai = overview
        .connections
        .iter()
        .find(|row| {
            row.consumer == ManagedAuthConsumer::Opencode
                && row.provider == Some(ManagedAuthProvider::Openai)
        })
        .expect("openai slot");
    let proxy_err = service
        .preview_connection_action(&ManagedAuthConnectionActionRequest {
            connection_id: openai.connection_id.clone(),
            expected_revision: openai.revision.clone(),
            action: ManagedAuthConnectionAction::ConnectAccount,
            account_id: Some(proxy.identity_id.clone()),
        })
        .expect_err("proxy lineage");
    assert_eq!(
        proxy_err.reason_code,
        ManagedAuthReasonCode::ProviderNotSupported
    );
    assert!(!dir.path().join("opencode-data").join("auth.json").exists());

    let mut copilot_input = sample_input("copilot-lineage", "copilot-refresh", false);
    copilot_input.migration_id = None;
    copilot_input.provider = ManagedAuthProvider::GithubCopilot;
    copilot_input.purpose = CredentialPurpose::Copilot;
    copilot_input.consumer = Some(ManagedAuthConsumer::FyagentProxy);
    copilot_input.provider_subject = "github-copilot-user".to_string();
    copilot_input.login = "copilot@example.com".to_string();
    let copilot = service
        .provision_legacy_credential(copilot_input)
        .expect("copilot");
    let github = overview
        .connections
        .iter()
        .find(|row| {
            row.consumer == ManagedAuthConsumer::Opencode
                && row.provider == Some(ManagedAuthProvider::GithubCopilot)
        })
        .expect("github slot");
    let copilot_err = service
        .preview_connection_action(&ManagedAuthConnectionActionRequest {
            connection_id: github.connection_id.clone(),
            expected_revision: github.revision.clone(),
            action: ManagedAuthConnectionAction::ConnectAccount,
            account_id: Some(copilot.identity_id.clone()),
        })
        .expect_err("copilot lineage");
    assert_eq!(
        copilot_err.reason_code,
        ManagedAuthReasonCode::ProviderNotSupported
    );

    let request = ManagedAuthConnectionActionRequest {
        connection_id: openai.connection_id.clone(),
        expected_revision: openai.revision.clone(),
        action: ManagedAuthConnectionAction::ConnectAccount,
        account_id: Some(independent.identity_id.clone()),
    };
    assert!(service.apply_connection_action(&request, None).is_err());
    assert!(!dir.path().join("opencode-data").join("auth.json").exists());
    let preview = service
        .preview_connection_action(&request)
        .expect("preview");
    assert_eq!(preview.write_targets.len(), 1);
    assert!(preview.write_targets[0].path.ends_with("auth.json"));
    assert!(preview.write_targets[0].backup_path.is_none());
    assert!(!dir.path().join("opencode-data").join("auth.json").exists());
    let result = service
        .apply_connection_action(&request, Some(&preview.preview_id))
        .expect("project");
    assert!(service
        .apply_connection_action(&request, Some(&preview.preview_id))
        .is_err());
    assert_eq!(result.outcome, ManagedAuthMutationOutcome::Completed);
    assert!(result
        .pending_restart_consumers
        .contains(&ManagedAuthConsumer::Opencode));
    let raw: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dir.path().join("opencode-data").join("auth.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(raw["openai"]["type"], "oauth");
    assert_eq!(raw["openai"]["refresh"], "rt-opencode");
    let owner = service
        .repository
        .get_credential(&independent.credential_id)
        .unwrap()
        .unwrap()
        .refresh_owner;
    assert_eq!(owner, RefreshOwner::Opencode);
    let committed = service
        .repository
        .get_credential(&independent.credential_id)
        .unwrap()
        .unwrap();
    fence::require(&service.secrets, &committed, GrantState::Active)
        .expect("native ownership and durable authority must agree");
    assert!(service.admitted_bundle(&independent).is_err());
    let openai = result
        .overview
        .connections
        .iter()
        .find(|row| {
            row.consumer == ManagedAuthConsumer::Opencode
                && row.provider == Some(ManagedAuthProvider::Openai)
        })
        .expect("projected");
    assert!(openai.pending_restart);
    assert_eq!(
        openai.auth_status,
        ManagedAuthConnectionState::PendingRestart
    );
    assert!(openai
        .reason_codes
        .contains(&ManagedAuthReasonCode::PendingRestart));
    assert!(!openai
        .reason_codes
        .contains(&ManagedAuthReasonCode::NativeProjectionUnavailable));
    let text = serde_json::to_string(&result.overview)
        .unwrap()
        .to_ascii_lowercase();
    assert!(!text.contains("rt-opencode"));
}

#[test]
fn secret_missing_account_removal_waits_for_durable_tombstone() {
    let (service, _dir, backend) = service_with_shared_memory();
    service
        .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
        .expect("provision first");
    service
        .provision_legacy_credential(sample_input(
            "legacy-credential-2",
            "refresh-value-2",
            false,
        ))
        .expect("provision second");
    let rows = service.repository.list_all_credentials().expect("rows");
    assert_eq!(rows.len(), 2);
    let now = chrono::Utc::now().timestamp();
    for row in &rows {
        service
            .repository
            .set_status(
                &row.credential.credential_id,
                CredentialStatus::SecretMissing,
                now,
            )
            .expect("mark missing");
    }
    backend.set_mode(MemoryFailureMode::Denied);
    let account = service
        .overview()
        .accounts
        .into_iter()
        .find(|account| account.login == "person@example.com")
        .expect("account");
    let preview = service
        .preview_account_removal(&account.account_id, &account.revision)
        .expect("preview");
    let denied = service.remove_account(
        &preview.preview_id,
        &account.account_id,
        &preview.expected_revision,
    );
    assert!(matches!(
        denied,
        Err(ManagedAuthCoreError::SecretUnavailable)
    ));
    assert!(!service
        .repository
        .list_all_credentials()
        .unwrap()
        .is_empty());
    backend.set_mode(MemoryFailureMode::Healthy);
    let result = service
        .remove_account(
            &preview.preview_id,
            &account.account_id,
            &preview.expected_revision,
        )
        .expect("can finish after unlocking the vault");
    assert_eq!(result.outcome, ManagedAuthMutationOutcome::Completed);
    assert!(result.overview.accounts.is_empty());
    assert!(service
        .repository
        .list_all_credentials()
        .expect("rows")
        .is_empty());
}

#[test]
fn migration_blocked_account_removal_waits_for_durable_tombstone() {
    let (service, _dir, backend) = service_with_shared_memory();
    service
        .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
        .expect("provision");
    let rows = service.repository.list_all_credentials().expect("rows");
    let now = chrono::Utc::now().timestamp();
    service
        .repository
        .set_status(
            &rows[0].credential.credential_id,
            CredentialStatus::MigrationBlocked,
            now,
        )
        .expect("mark blocked");
    backend.set_mode(MemoryFailureMode::Denied);
    let account = service
        .overview()
        .accounts
        .into_iter()
        .next()
        .expect("account");
    assert_eq!(account.health, ManagedAuthHealth::MigrationBlocked);
    assert!(account
        .allowed_actions
        .contains(&ManagedAuthAccountAction::Remove));
    let preview = service
        .preview_account_removal(&account.account_id, &account.revision)
        .expect("preview");
    let denied = service.remove_account(
        &preview.preview_id,
        &account.account_id,
        &preview.expected_revision,
    );
    assert!(matches!(
        denied,
        Err(ManagedAuthCoreError::SecretUnavailable)
    ));
    assert!(!service
        .repository
        .list_all_credentials()
        .unwrap()
        .is_empty());
    backend.set_mode(MemoryFailureMode::Healthy);
    let result = service
        .remove_account(
            &preview.preview_id,
            &account.account_id,
            &preview.expected_revision,
        )
        .expect("can finish after unlocking the vault");
    assert_eq!(result.outcome, ManagedAuthMutationOutcome::Completed);
    assert!(result.overview.accounts.is_empty());
}

#[test]
fn ready_account_stays_when_vault_delete_is_denied() {
    let (service, _dir, backend) = service_with_shared_memory();
    service
        .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
        .expect("provision");
    backend.set_mode(MemoryFailureMode::Denied);
    let account = service
        .overview()
        .accounts
        .into_iter()
        .next()
        .expect("account");
    let preview = service
        .preview_account_removal(&account.account_id, &account.revision)
        .expect("preview");
    let error = service
        .remove_account(
            &preview.preview_id,
            &account.account_id,
            &preview.expected_revision,
        )
        .expect_err("authoritative credential must stay");
    assert!(matches!(error, ManagedAuthCoreError::SecretUnavailable));
    assert_eq!(service.overview().accounts.len(), 1);
    assert_eq!(
        service
            .repository
            .list_all_credentials()
            .expect("rows")
            .len(),
        1
    );
}
