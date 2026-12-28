use super::*;
use crate::services::managed_auth::consumers::codex::{
    auth_path_in, observe_codex_home, CodexChatGptAuthDocument,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

struct Switch {
    service: ManagedAuthService<MemorySecretBackend>,
    db: Arc<Database>,
    target: CredentialWithIdentity,
    outgoing: CredentialRecord,
    _dir: tempfile::TempDir,
}

fn native_input(subject: &str, owner: RefreshOwner) -> LegacyCredentialInput {
    let mut input = sample_input(subject, &format!("synthetic-old-{subject}"), false);
    input.migration_id = None;
    input.purpose = CredentialPurpose::CodexNative;
    input.consumer = Some(ManagedAuthConsumer::Codex);
    input.provider_subject = subject.into();
    input.refresh_owner = owner;
    let payload = URL_SAFE_NO_PAD.encode(
        serde_json::json!({
            "chatgpt_account_id": subject, "email":"test@example.com"
        })
        .to_string(),
    );
    let token = format!("e30.{payload}.sig");
    input.id_token = Some(Zeroizing::new(token.clone()));
    input.access_token = Some(Zeroizing::new(token));
    input
}

impl Switch {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let db = Arc::new(Database::memory().unwrap());
        let service = ManagedAuthService::new(
            db.clone(),
            SecretService::new(MemorySecretBackend::new()),
            dir.path().into(),
        );
        let from = native_input("first", RefreshOwner::CodexNative);
        let live = CodexChatGptAuthDocument::from_tokens(
            from.id_token.as_ref().unwrap(),
            from.access_token.as_ref().unwrap(),
            "synthetic-rotated",
            Some("first"),
            Some(1_700_000_000),
        )
        .unwrap();
        std::fs::create_dir_all(service.codex_home()).unwrap();
        std::fs::write(
            auth_path_in(&service.codex_home()),
            live.serialize_bytes().unwrap(),
        )
        .unwrap();
        let outgoing = service.provision_legacy_credential(from).unwrap();
        let to = service
            .provision_legacy_credential(native_input("second", RefreshOwner::Fyagent))
            .unwrap();
        let target = service
            .repository
            .list_all_credentials()
            .unwrap()
            .into_iter()
            .find(|r| r.credential.credential_id == to.credential_id)
            .unwrap();
        Self {
            service,
            db,
            target,
            outgoing,
            _dir: dir,
        }
    }

    fn switch(&self) -> Result<(), ManagedAuthReasonCode> {
        let revision = observe_codex_home(&self.service.codex_home()).connection_revision();
        self.service
            .apply_codex_handoff(&self.target, &revision, || false)
            .map(|_| ())
    }

    fn inject(&self, event: &str, failure: &str) {
        self.db.conn.lock().unwrap().execute_batch(&format!(
            "CREATE TEMP TRIGGER handoff_fault BEFORE UPDATE OF {event} BEGIN SELECT RAISE({failure}); END;"
        )).unwrap();
    }
}

#[test]
fn codex_handoff_outgoing_reconcile_error_stops_before_writing() {
    let f = Switch::new();
    let path = auth_path_in(&f.service.codex_home());
    let before = std::fs::read(&path).unwrap();
    f.inject("generation ON managed_auth_credentials", "ABORT, 'fixture'");
    let result = f.switch();
    assert!(result.is_err(), "swallowed outgoing vault metadata failure");
    assert!(std::fs::read(path).unwrap() == before);
}

fn owner_fault(to: &str, failure: &str) {
    let f = Switch::new();
    f.inject(
        &format!("refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner = '{to}'"),
        failure,
    );
    let result = f.switch();
    assert!(result.is_err(), "ignored handoff to {to} with {failure}");
    for id in [
        &f.outgoing.credential_id,
        &f.target.credential.credential_id,
    ] {
        assert_ne!(
            f.service
                .repository
                .get_credential(id)
                .unwrap()
                .unwrap()
                .refresh_owner,
            RefreshOwner::Fyagent
        );
    }
}

#[test]
fn codex_handoff_forward_error() {
    owner_fault("codex_native", "ABORT, 'fixture'");
}
#[test]
fn codex_handoff_forward_miss() {
    owner_fault("codex_native", "IGNORE");
}
#[test]
fn codex_handoff_reverse_error() {
    owner_fault("fyagent", "ABORT, 'fixture'");
}
#[test]
fn codex_handoff_reverse_miss() {
    owner_fault("fyagent", "IGNORE");
}

#[test]
fn codex_handoff_switch_succeeds_without_faults() {
    let f = Switch::new();
    f.switch().unwrap();
    let previous = f
        .service
        .repository
        .get_credential(&f.outgoing.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(previous.refresh_owner, RefreshOwner::Fyagent);
    let material = f.service.readback_bundle(&previous.secret_handle).unwrap();
    assert!(material.refresh_token() == Some("synthetic-rotated"));
    assert_eq!(
        f.service
            .repository
            .get_credential(&f.target.credential.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner,
        RefreshOwner::CodexNative
    );
}

#[test]
#[serial_test::serial]
fn codex_handoff_startup_waits_for_registered_app_state() {
    let f = Switch::new();
    let _home = TestHome::set(f._dir.path());
    f.inject(
        "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner = 'fyagent'",
        "IGNORE",
    );
    assert!(f.switch().is_err());
    f.db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER handoff_fault;")
        .unwrap();
    let intent = f.service.config_dir.join("codex-handoff-v1.json");
    f.service.startup().unwrap();
    assert_eq!(
        f.service.recover_codex_handoff(),
        Err(ManagedAuthReasonCode::PendingRestart)
    );
    let app = tauri::test::mock_app();
    let stopped = |_: &crate::store::AppState| false;
    assert_eq!(
        f.service.recover_codex_on_startup(app.handle(), stopped),
        Err(ManagedAuthReasonCode::PendingRestart)
    );
    assert!(intent.is_file());
    assert_eq!(
        f.credential(&f.outgoing).refresh_owner,
        RefreshOwner::Unavailable
    );

    app.manage(crate::store::AppState::new(f.db.clone()));
    f.service
        .recover_codex_on_startup(app.handle(), stopped)
        .unwrap();
    assert!(!intent.try_exists().unwrap());
    assert_eq!(f.credential(&f.outgoing).refresh_owner, RefreshOwner::Fyagent);
    assert_eq!(
        f.credential(&f.target.credential).refresh_owner,
        RefreshOwner::CodexNative
    );
}

#[test]
fn codex_handoff_recovery_observes_postimage_and_never_replays_it() {
    let f = Switch::new();
    f.inject(
        "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner = 'fyagent'",
        "IGNORE",
    );
    assert!(f.switch().is_err());
    let file = auth_path_in(&f.service.codex_home());
    let after = std::fs::read(&file).unwrap();
    let receipt =
        std::fs::read_to_string(f.service.config_dir.join("codex-handoff-v1.json")).unwrap();
    assert!(!receipt.contains("synthetic-") && !receipt.contains("example.com"));
    assert!(f.service.repository.list_connections().unwrap().is_empty());
    f.db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER handoff_fault;")
        .unwrap();
    f.service.startup().unwrap();
    f.service.recover_codex_handoff_with(|| false).unwrap();
    assert!(std::fs::read(&file).unwrap() == after);
    let connections = f.service.repository.list_connections().unwrap();
    let binding = connections
        .iter()
        .find(|c| c.consumer == ManagedAuthConsumer::Codex)
        .unwrap();
    assert_eq!(
        binding.credential_id.as_deref(),
        Some(f.target.credential.credential_id.as_str())
    );
    assert!(binding.pending_restart);
    assert_eq!(
        f.service
            .repository
            .get_credential(&f.target.credential.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner,
        RefreshOwner::CodexNative
    );
}

#[test]
fn codex_handoff_external_edit_blocks_recovery() {
    let f = Switch::new();
    f.inject(
        "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner = 'codex_native'",
        "IGNORE",
    );
    assert!(f.switch().is_err());
    let file = auth_path_in(&f.service.codex_home());
    std::fs::write(&file, b"external").unwrap();
    assert!(f.service.recover_codex_handoff_with(|| false).is_err());
    assert!(f.switch().is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"external");
    assert_eq!(
        f.service
            .repository
            .get_credential(&f.target.credential.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner,
        RefreshOwner::Unavailable
    );
}

#[test]
fn codex_handoff_does_not_absorb_tokens_from_inactive_file_store() {
    let f = Switch::new();
    let path = auth_path_in(&f.service.codex_home());
    let before = std::fs::read(&path).unwrap();
    for mode in ["keyring", "auto", "ephemeral", "unsupported"] {
        std::fs::write(
            f.service.codex_home().join("config.toml"),
            format!("cli_auth_credentials_store = '{mode}'\n"),
        )
        .unwrap();
        assert_eq!(
            f.switch(),
            Err(ManagedAuthReasonCode::NativeProjectionUnavailable)
        );
        assert!(std::fs::read(&path).unwrap() == before);
        assert_eq!(
            f.service
                .repository
                .get_credential(&f.outgoing.credential_id)
                .unwrap()
                .unwrap()
                .generation,
            f.outgoing.generation
        );
    }
}

#[test]
fn codex_handoff_vault_ahead_retries_after_restart() {
    for failure in ["ABORT, 'fixture'", "IGNORE"] {
        let mut f = Switch::new();
        // Deterministically cross a revision boundary without sleeping.
        f.db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE managed_auth_credentials SET updated_at = 1 WHERE credential_id = ?1",
                [&f.target.credential.credential_id],
            )
            .unwrap();
        f.target.credential.updated_at = 1;
        f.inject("generation ON managed_auth_credentials", failure);
        assert!(f.switch().is_err());
        f.db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER handoff_fault;")
            .unwrap();
        f.service.startup().unwrap();
        f.service.recover_codex_handoff_with(|| false).unwrap();
        assert_eq!(
            f.switch(),
            Err(ManagedAuthReasonCode::ExternalChangeDetected),
            "an approval from before the handoff cannot be replayed"
        );
        f.target = f
            .service
            .repository
            .list_all_credentials()
            .unwrap()
            .into_iter()
            .find(|row| row.credential.credential_id == f.target.credential.credential_id)
            .unwrap();
        assert_eq!(f.target.credential.refresh_owner, RefreshOwner::Fyagent);
        f.switch()
            .expect("fresh approval of the verified live lineage must recover");
    }
}

#[test]
fn codex_handoff_selector_only_interruption_never_replays_auth() {
    let f = Switch::new();
    let home = f.service.codex_home();
    let config = home.join("config.toml");
    std::fs::write(&config, b"model_provider = 'third-party'\n").unwrap();
    let path = auth_path_in(&home);
    let old = std::fs::read(&path).unwrap();
    f.inject(
        "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner = 'fyagent'",
        "IGNORE",
    );
    assert!(f.switch().is_err());
    assert!(std::fs::read(&path).unwrap() != old, "B was published");
    f.db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER handoff_fault;")
        .unwrap();
    // The files now look like an interruption after selector commit, but B was exposed.
    std::fs::write(&path, &old).unwrap();
    f.service.recover_codex_handoff_with(|| false).unwrap();
    assert!(std::fs::read(&path).unwrap() == old);
    assert_eq!(
        std::fs::read(&config).unwrap(),
        b"model_provider = 'third-party'\n"
    );
    assert_eq!(
        f.service
            .repository
            .get_credential(&f.outgoing.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner,
        RefreshOwner::CodexNative
    );
    assert!(fence::require(&f.service.secrets, &f.target.credential, GrantState::Active).is_err());
    f.service.recover_codex_handoff_with(|| false).unwrap();
    let selected = f
        .service
        .repository
        .get_credential(&f.target.credential.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(selected.status, CredentialStatus::RequiresReauth);
}

#[test]
fn codex_handoff_relocated_empty_home_cannot_release_grant() {
    let f = Switch::new();
    let home = f.service.codex_home();
    std::fs::remove_file(auth_path_in(&home)).unwrap();
    f.inject(
        "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner = 'codex_native'",
        "IGNORE",
    );
    assert!(f.switch().is_err());
    f.db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER handoff_fault;")
        .unwrap();
    assert!(auth_path_in(&home).exists());
    std::fs::rename(&home, f.service.config_dir.join("prior-home")).unwrap();
    std::fs::create_dir(&home).unwrap();
    assert!(f.service.recover_codex_handoff_with(|| false).is_err());
    assert_eq!(
        f.service
            .repository
            .get_credential(&f.target.credential.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner,
        RefreshOwner::Unavailable
    );
}

#[test]
fn codex_handoff_outstanding_blocks_account_removal() {
    let f = Switch::new();
    f.inject(
        "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner = 'fyagent'",
        "IGNORE",
    );
    assert!(f.switch().is_err());
    let account = &f.target.identity.identity_id;
    let revision = account_revision(&f.service.credentials_for_account(account).unwrap()[0]);
    let preview = f
        .service
        .preview_account_removal(account, &revision)
        .unwrap();
    assert!(f
        .service
        .remove_account(&preview.preview_id, account, &revision)
        .is_err());
    assert!(f
        .service
        .repository
        .get_credential(&f.target.credential.credential_id)
        .unwrap()
        .is_some());
}

#[test]
fn codex_handoff_does_not_archive_a_rotating_credential() {
    let f = Switch::new();
    f.switch().unwrap();
    let path = auth_path_in(&f.service.codex_home());
    assert!(!crate::config::rolling_backup_path(&path).exists());
}

#[test]
fn codex_handoff_pending_grant_offers_reconciliation_only() {
    let f = Switch::new();
    f.inject(
        "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner = 'fyagent'",
        "IGNORE",
    );
    assert!(f.switch().is_err());
    let rows = f.service.repository.list_all_credentials().unwrap();
    let summary = crate::services::managed_auth::consumers::codex::connection_summary(
        &observe_codex_home(&f.service.codex_home()),
        None,
        None,
        &rows,
        String::new(),
    );
    assert_eq!(summary.auth_status, ManagedAuthConnectionState::Unavailable);
    assert_eq!(
        summary.allowed_actions,
        [ManagedAuthConnectionAction::Refresh]
    );
    assert!(summary
        .reason_codes
        .contains(&ManagedAuthReasonCode::OperationConflict));
}

#[test]
fn codex_handoff_running_process_cannot_release_native_grant() {
    let f = Switch::new();
    let path = auth_path_in(&f.service.codex_home());
    let before = std::fs::read(&path).unwrap();
    let revision = observe_codex_home(&f.service.codex_home()).connection_revision();
    assert!(f
        .service
        .apply_codex_handoff(&f.target, &revision, || true)
        .is_err());
    assert!(std::fs::read(&path).unwrap() == before);
    assert_eq!(
        f.service
            .repository
            .get_credential(&f.outgoing.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner,
        RefreshOwner::CodexNative
    );
}

#[test]
fn codex_handoff_another_process_holds_the_lock() {
    let f = Switch::new();
    let _guard = f.service.guard_codex_mutation().unwrap();
    assert_eq!(f.switch(), Err(ManagedAuthReasonCode::OperationConflict));
    assert!(!f.service.config_dir.join("codex-handoff-v1.json").exists());
}

#[test]
fn codex_handoff_restart_without_runtime_evidence_stays_pending() {
    let f = Switch::new();
    f.switch().unwrap();
    let mut connection = f.service.repository.list_connections().unwrap().remove(0);
    connection.pending_restart = true;
    connection.status = ConnectionStatus::PendingRestart;
    f.service.repository.upsert_connection(&connection).unwrap();
    let request = ManagedAuthConnectionActionRequest {
        connection_id: connection.connection_id,
        expected_revision: observe_codex_home(&f.service.codex_home()).connection_revision(),
        action: ManagedAuthConnectionAction::Restart,
        account_id: None,
    };
    let result = f.service.apply_prepared_connection_action(&request, None);
    assert!(result.is_err() || result.unwrap().outcome != ManagedAuthMutationOutcome::Completed);
    assert!(f.service.repository.list_connections().unwrap()[0].pending_restart);
}

#[test]
fn codex_handoff_unknown_rename_result_preserves_projected_selector() {
    let f = Switch::new();
    let home = f.service.codex_home();
    let config = home.join("config.toml");
    std::fs::write(&config, b"model_provider = 'third-party'\n").unwrap();
    crate::services::managed_auth::consumers::codex::FAIL_AFTER_REPLACE.set(true);
    assert!(f.switch().is_err());
    let auth = auth_path_in(&home);
    let after = std::fs::read(&auth).unwrap();
    f.service.recover_codex_handoff_with(|| false).unwrap();
    assert!(std::fs::read(auth).unwrap() == after);
    assert!(observe_codex_home(&home).provider_route.is_official());
    assert_eq!(
        f.service
            .repository
            .get_credential(&f.target.credential.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner,
        RefreshOwner::CodexNative
    );
}

#[test]
fn codex_handoff_initial_projection_cannot_release_while_process_running() {
    let f = Switch::new();
    let auth = auth_path_in(&f.service.codex_home());
    std::fs::remove_file(&auth).unwrap();
    f.inject(
        "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner = 'codex_native'",
        "IGNORE",
    );
    assert!(f.switch().is_err());
    f.db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER handoff_fault;")
        .unwrap();
    std::fs::remove_file(&auth).unwrap();
    assert_eq!(
        f.service.recover_codex_handoff_with(|| true),
        Err(ManagedAuthReasonCode::PendingRestart)
    );
    assert_eq!(
        f.service
            .repository
            .get_credential(&f.target.credential.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner,
        RefreshOwner::Unavailable
    );
    f.service.recover_codex_handoff_with(|| false).unwrap();
}

#[test]
fn codex_handoff_oversized_or_unreadable_never_proves_absence() {
    for oversized in [true, false] {
        let f = Switch::new();
        let home = f.service.codex_home();
        let auth = auth_path_in(&home);
        std::fs::remove_file(&auth).unwrap();
        f.inject(
            "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner = 'codex_native'",
            "IGNORE",
        );
        assert!(f.switch().is_err());
        f.db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER handoff_fault;")
            .unwrap();
        if oversized {
            let mut live = std::fs::read(&auth).unwrap();
            live.resize(256 * 1024 + 1, b' ');
            std::fs::write(&auth, live).unwrap();
        } else {
            std::fs::remove_file(&auth).unwrap();
            std::fs::create_dir(&auth).unwrap();
        }
        assert!(f.service.recover_codex_handoff_with(|| false).is_err());
        assert!(f.service.config_dir.join("codex-handoff-v1.json").exists());
        assert_eq!(
            f.service
                .repository
                .get_credential(&f.target.credential.credential_id)
                .unwrap()
                .unwrap()
                .refresh_owner,
            RefreshOwner::Unavailable
        );
    }
}

#[test]
fn codex_handoff_reapplying_same_grant_cannot_confirm_runtime_pickup() {
    let f = Switch::new();
    f.switch().unwrap();
    let revision = observe_codex_home(&f.service.codex_home()).connection_revision();
    // A previous preview still refers to FyAgent ownership. It must be
    // rejected even when the file is unchanged. A new observation can
    // confirm the selection, but cannot prove that the process picked it up.
    assert!(f
        .service
        .apply_codex_handoff(&f.target, &revision, || true)
        .is_err());
    let selected = f
        .service
        .repository
        .list_all_credentials()
        .unwrap()
        .into_iter()
        .find(|r| r.credential.credential_id == f.target.credential.credential_id)
        .unwrap();
    let result = f
        .service
        .apply_codex_handoff(&selected, &revision, || true)
        .unwrap();
    assert!(result.pending_restart);
    assert_eq!(result.outcome, ManagedAuthMutationOutcome::Partial);
    assert_eq!(result.reason, Some(ManagedAuthReasonCode::PendingRestart));

    // Neither file needs changing. A stopped client still supplies no pickup evidence.
    let stopped = f
        .service
        .apply_codex_handoff(&selected, &revision, || false)
        .unwrap();
    assert!(!stopped.wrote_auth && !stopped.pending_restart);
    let receipt = f.service.mutation_result(stopped.outcome, stopped.reason);
    let codex = receipt
        .overview
        .connections
        .iter()
        .find(|connection| connection.consumer == ManagedAuthConsumer::Codex)
        .unwrap();
    assert_eq!(codex.revision, revision);
    assert_eq!(codex.auth_status, ManagedAuthConnectionState::Checking);
    assert!(!codex.pending_restart);
    let wire = serde_json::to_value(receipt).unwrap();
    assert_eq!(wire["outcome"], "partial");
    assert_eq!(wire["reasonCode"], "partial_completion");
}

#[test]
fn codex_handoff_does_not_overwrite_a_grant_that_cannot_be_saved_losslessly() {
    let f = Switch::new();
    let payload = URL_SAFE_NO_PAD.encode(
        serde_json::json!({
            "chatgpt_account_id":"first", "email":"test@example.com",
            "padding":"x".repeat(7000)
        })
        .to_string(),
    );
    let token = format!("e30.{payload}.sig");
    let original = CodexChatGptAuthDocument::from_tokens(
        &token,
        &token,
        &"r".repeat(196),
        Some("first"),
        Some(1_700_000_000),
    )
    .unwrap()
    .serialize_bytes()
    .unwrap();
    let auth = auth_path_in(&f.service.codex_home());
    std::fs::write(&auth, &original).unwrap();
    assert_eq!(f.switch(), Err(ManagedAuthReasonCode::CredentialTooLarge));
    assert!(std::fs::read(&auth).unwrap() == original);
    assert!(!f.service.config_dir.join("codex-handoff-v1.json").exists());
}

#[test]
fn codex_handoff_first_login_must_not_drop_id_token_or_leave_a_provisioning_row() {
    let f = Switch::new();
    let mut input = native_input("third", RefreshOwner::Fyagent);
    let payload = URL_SAFE_NO_PAD.encode(
        serde_json::json!({
            "chatgpt_account_id": "third", "email": "test@example.com", "padding":"x".repeat(7000)
        })
        .to_string(),
    );
    let token = format!("e30.{payload}.sig");
    input.access_token = Some(Zeroizing::new(token.clone()));
    input.id_token = Some(Zeroizing::new(token));
    assert!(matches!(
        f.service.provision_legacy_credential(input),
        Err(ManagedAuthCoreError::CredentialTooLarge)
    ));
    assert_eq!(
        f.service.repository.list_all_credentials().unwrap().len(),
        2
    );
}

fn team_grant(member: &str, owner: RefreshOwner) -> LegacyCredentialInput {
    use crate::services::managed_auth::providers::openai::{extract_identity, OpenAiTokenGrant};
    let mut input = native_input("team", owner);
    let payload = URL_SAFE_NO_PAD
        .encode(serde_json::json!({"chatgpt_account_id":"team","sub":member}).to_string());
    let token = format!("e30.{payload}.sig");
    let grant = OpenAiTokenGrant {
        access_token: token.clone(),
        refresh_token: Some(format!("synthetic-{member}")),
        id_token: Some(token.clone()),
        expires_in: None,
    };
    input.provider_tenant = extract_identity(&grant).unwrap().tenant;
    input.legacy_account_id = format!("native-team-{member}");
    input.access_token = Some(Zeroizing::new(token.clone()));
    input.id_token = Some(Zeroizing::new(token));
    input.refresh_token = grant.refresh_token.map(Zeroizing::new);
    input
}

#[test]
fn codex_handoff_uses_member_and_workspace_for_selection_and_projection() {
    let dir = tempdir().unwrap();
    let service = ManagedAuthService::new(
        Arc::new(Database::memory().unwrap()),
        SecretService::new(MemorySecretBackend::new()),
        dir.path().into(),
    );
    let home = service.codex_home();
    std::fs::create_dir_all(&home).unwrap();
    let a = team_grant("alice", RefreshOwner::CodexNative);
    let doc = CodexChatGptAuthDocument::from_tokens(
        a.id_token.as_ref().unwrap(),
        a.access_token.as_ref().unwrap(),
        "synthetic-alice",
        Some("team"),
        Some(1_700_000_000),
    )
    .unwrap();
    std::fs::write(auth_path_in(&home), doc.serialize_bytes().unwrap()).unwrap();
    let previous = service.provision_legacy_credential(a).unwrap();
    let b = service
        .provision_legacy_credential(team_grant("bob", RefreshOwner::Fyagent))
        .unwrap();
    let rows = service.repository.list_all_credentials().unwrap();
    let target = rows
        .iter()
        .find(|r| r.credential.credential_id == b.credential_id)
        .unwrap();
    let live = observe_codex_home(&home);
    let result = service
        .apply_codex_handoff(target, &live.connection_revision(), || false)
        .unwrap();
    assert!(result.wrote_auth);
    let bytes = std::fs::read(auth_path_in(&home)).unwrap();
    let readback = CodexChatGptAuthDocument::try_from_live_bytes(&bytes).unwrap();
    assert_eq!(readback.refresh_token(), "synthetic-bob");
    assert_eq!(
        service
            .repository
            .get_credential(&previous.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner,
        RefreshOwner::Fyagent
    );
    assert_eq!(
        service
            .repository
            .get_credential(&b.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner,
        RefreshOwner::CodexNative
    );
}

#[test]
fn codex_handoff_failed_credential_commit_preserves_previous_secret() {
    let switch = Switch::new();
    let before = &switch.target.credential;
    switch.inject(
        "secret_version ON managed_auth_credentials",
        "ABORT, 'synthetic metadata fault'",
    );
    let mut input = native_input("second", RefreshOwner::Fyagent);
    input.refresh_token = Some(Zeroizing::new("synthetic-not-committed".into()));
    assert!(switch
        .service
        .provision_confirmed_grant(Some(before), input)
        .is_err());
    let latest = switch
        .service
        .repository
        .get_credential(&before.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(before.secret_handle, latest.secret_handle);
    let grant = switch
        .service
        .readback_bundle(&latest.secret_handle)
        .unwrap();
    assert_eq!(grant.generation(), before.generation);
    assert_eq!(grant.refresh_token(), Some("synthetic-old-second"));
}

#[test]
fn codex_handoff_rejects_previous_session_of_same_member_after_reauth() {
    let dir = tempdir().unwrap();
    let service = ManagedAuthService::new(
        Arc::new(Database::memory().unwrap()),
        SecretService::new(MemorySecretBackend::new()),
        dir.path().into(),
    );
    let home = service.codex_home();
    std::fs::create_dir_all(&home).unwrap();
    let a = team_grant("alice", RefreshOwner::Fyagent);
    let old = CodexChatGptAuthDocument::from_tokens(
        a.id_token.as_ref().unwrap(),
        a.access_token.as_ref().unwrap(),
        "synthetic-alice",
        Some("team"),
        Some(1_700_000_000),
    )
    .unwrap()
    .serialize_bytes()
    .unwrap();
    let first = service.provision_legacy_credential(a).unwrap();
    let mut renewed = team_grant("alice", RefreshOwner::Fyagent);
    renewed.refresh_token = Some(Zeroizing::new("renewed-synthetic".into()));
    service
        .provision_confirmed_grant(Some(&first), renewed)
        .unwrap();
    let b = service
        .provision_legacy_credential(team_grant("bob", RefreshOwner::Fyagent))
        .unwrap();
    let switch = |id: &str| {
        let rows = service.repository.list_all_credentials().unwrap();
        let target = rows
            .iter()
            .find(|r| r.credential.credential_id == id)
            .unwrap();
        service.apply_codex_handoff(
            target,
            &observe_codex_home(&home).connection_revision(),
            || false,
        )
    };
    switch(&first.credential_id).unwrap();
    std::fs::write(auth_path_in(&home), &old).unwrap();
    assert!(switch(&b.credential_id).is_err());
    assert!(std::fs::read(auth_path_in(&home)).unwrap().as_slice() == old.as_slice());
}

#[test]
fn codex_large_jwt_round_trip_preserves_all_native_grant_fields() {
    let f = Switch::new();
    let mut input = native_input("third", RefreshOwner::Fyagent);
    let jwt = |typ: &str| {
        format!(
            "e30.{}.sig",
            URL_SAFE_NO_PAD.encode(
                serde_json::json!({"chatgpt_account_id":"third","email":"test@example.com",
            "scope":typ,"padding":"x".repeat(1850)})
                .to_string()
            )
        )
    };
    let (access, id) = (jwt("access"), jwt("identity"));
    input.access_token = Some(Zeroizing::new(access.clone()));
    input.id_token = Some(Zeroizing::new(id.clone()));
    let c = f
        .service
        .provision_legacy_credential(input)
        .expect("native login");
    f.service.startup().unwrap();
    let grant = f.service.readback_bundle(&c.secret_handle).unwrap();
    assert!(grant.access_token() == Some(access.as_str()));
    assert!(grant.id_token() == Some(id.as_str()));
    assert!(grant.refresh_token() == Some("synthetic-old-third"));
}

#[test]
fn codex_handoff_failed_first_freeze_can_retry_the_same_live_rotation() {
    let f = Switch::new();
    f.inject(
        "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner='unavailable'",
        "IGNORE",
    );
    assert!(f.switch().is_err());
    f.db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER handoff_fault")
        .unwrap();
    f.service.recover_codex_handoff_with(|| false).unwrap();
    f.switch().unwrap();
    let current = f
        .service
        .repository
        .get_credential(&f.outgoing.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(current.refresh_owner, RefreshOwner::Fyagent);
    assert_eq!(current.generation, f.outgoing.generation + 1);
}

#[test]
fn codex_handoff_new_access_with_same_refresh_does_not_claim_the_token_twice() {
    let f = Switch::new();
    let from = native_input("first", RefreshOwner::CodexNative);
    let payload = URL_SAFE_NO_PAD
        .encode(serde_json::json!({"chatgpt_account_id":"first","iat":1700000100}).to_string());
    let next_access = format!("e30.{payload}.sig");
    let live = CodexChatGptAuthDocument::from_tokens(
        from.id_token.as_ref().unwrap(),
        &next_access,
        from.refresh_token.as_ref().unwrap(),
        Some("first"),
        Some(1_700_000_100),
    )
    .unwrap();
    std::fs::write(
        auth_path_in(&f.service.codex_home()),
        live.serialize_bytes().unwrap(),
    )
    .unwrap();
    f.switch().unwrap();
    let current = f
        .service
        .repository
        .get_credential(&f.outgoing.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(current.refresh_owner, RefreshOwner::Fyagent);
    assert!(
        f.service
            .readback_bundle(&current.secret_handle)
            .unwrap()
            .access_token()
            == Some(next_access.as_str())
    );
}

#[test]
fn codex_handoff_inactive_store_cannot_identify_a_suspended_file_binding() {
    use crate::services::managed_auth::{
        ManagedAuthConnectionAction, ManagedAuthConnectionState, ManagedAuthCredentialManager,
    };
    let f = Switch::new();
    f.switch().unwrap();
    let home = f.service.codex_home();
    let auth = auth_path_in(&home);
    let original = std::fs::read(&auth).unwrap();
    let connection = || {
        f.service
            .overview()
            .connections
            .into_iter()
            .find(|c| c.consumer == ManagedAuthConsumer::Codex)
            .unwrap()
    };
    assert!(connection().account_id.is_some());
    for store in [
        "keyring",
        "auto",
        "ephemeral",
        "unsupported",
        "invalid",
        "unreadable",
    ] {
        let config = home.join("config.toml");
        match store {
            "invalid" => std::fs::write(&config, "cli_auth_credentials_store = [").unwrap(),
            "unreadable" => std::fs::write(&config, [0xff, 0xfe]).unwrap(),
            _ => std::fs::write(&config, format!("cli_auth_credentials_store = '{store}'\n"))
                .unwrap(),
        }
        let current = connection();
        assert!(current.account_id.is_none(), "{store} inferred an account");
        assert_eq!(
            current.auth_status,
            ManagedAuthConnectionState::Unavailable,
            "{store}"
        );
        assert_eq!(
            current.credential_manager,
            ManagedAuthCredentialManager::Unavailable
        );
        assert_eq!(
            current.allowed_actions,
            vec![ManagedAuthConnectionAction::Refresh]
        );
        assert!(current
            .reason_codes
            .contains(&ManagedAuthReasonCode::NativeProjectionUnavailable));
        assert!(!current.pending_restart);
        assert!(current.official_session_preserved.is_none());
        assert!(std::fs::read(&auth).unwrap() == original);
        std::fs::write(&auth, b"unused file changed").unwrap();
        let changed = connection();
        assert_eq!(
            changed.revision, current.revision,
            "{store} included stale bytes"
        );
        assert_eq!(changed.reason_codes, current.reason_codes);
        std::fs::write(&auth, &original).unwrap();
    }
    std::fs::write(
        home.join("config.toml"),
        "cli_auth_credentials_store = 'file'\n",
    )
    .unwrap();
    assert!(connection().account_id.is_some());
}

impl Switch {
    fn codex_connection(&self) -> crate::services::managed_auth::ManagedAuthConnectionSummary {
        self.service
            .overview()
            .connections
            .into_iter()
            .find(|c| c.consumer == ManagedAuthConsumer::Codex)
            .unwrap()
    }

    fn replace_externally(&self) -> Vec<u8> {
        let external = native_input("external", RefreshOwner::CodexNative);
        let bytes = CodexChatGptAuthDocument::from_tokens(
            external.id_token.as_ref().unwrap(),
            external.access_token.as_ref().unwrap(),
            "synthetic-external",
            Some("external"),
            Some(1_700_000_000),
        )
        .unwrap()
        .serialize_bytes()
        .unwrap();
        std::fs::write(auth_path_in(&self.service.codex_home()), &bytes).unwrap();
        bytes
    }
}

#[test]
fn codex_handoff_external_login_retires_preview_and_never_shows_previous_identity() {
    use crate::services::managed_auth::{
        ManagedAuthConnectionAction as Action, ManagedAuthConnectionActionRequest,
    };
    let f = Switch::new();
    f.switch().unwrap();
    let before = f.codex_connection();
    let request = ManagedAuthConnectionActionRequest {
        connection_id: before.connection_id,
        action: Action::SwitchAccount,
        account_id: Some(f.outgoing.identity_id.clone()),
        expected_revision: before.revision,
    };
    let preview = f.service.preview_connection_action(&request).unwrap();
    let external = f.replace_externally();
    for reason in [
        ManagedAuthReasonCode::ExternalChangeDetected,
        ManagedAuthReasonCode::TargetChanged,
    ] {
        let result = f
            .service
            .apply_connection_action(&request, Some(&preview.preview_id));
        assert_eq!(result.unwrap_err().reason_code, reason);
    }
    let now = f.codex_connection();
    assert!(
        now.reason_codes
            .contains(&ManagedAuthReasonCode::ExternalChangeDetected),
        "external login was silently treated as disconnected"
    );
    assert!(now.account_id.is_none());
    assert!(!now.allowed_actions.iter().any(|a| matches!(
        a,
        Action::SwitchAccount | Action::ConnectAccount | Action::Disconnect
    )));
    assert!(std::fs::read(auth_path_in(&f.service.codex_home())).unwrap() == external);
}

impl Switch {
    fn drift_request(&self, reapply: bool) -> ManagedAuthConnectionActionRequest {
        let current = self.codex_connection();
        let action = if reapply {
            ManagedAuthConnectionAction::ReapplyAccount
        } else {
            ManagedAuthConnectionAction::AdoptExternal
        };
        assert!(current.allowed_actions.contains(&action));
        ManagedAuthConnectionActionRequest {
            connection_id: current.connection_id,
            action,
            account_id: reapply.then(|| self.outgoing.identity_id.clone()),
            expected_revision: current.revision,
        }
    }
    fn credential(&self, original: &CredentialRecord) -> CredentialRecord {
        self.service
            .repository
            .get_credential(&original.credential_id)
            .unwrap()
            .unwrap()
    }
}

#[test]
fn codex_drift_adoption_preserves_files_and_allows_only_fresh_reauthentication() {
    let f = Switch::new();
    f.switch().unwrap();
    let external = f.replace_externally();
    let home = f.service.codex_home();
    let selector =
        b"#model_provider = \"local\"\n[model_providers.local]\nbase_url='https://example.test/'\n";
    std::fs::write(home.join("config.toml"), selector).unwrap();
    let request = f.drift_request(false);
    let preview = f.service.preview_connection_action(&request).unwrap();
    assert!(preview.can_apply);
    assert!(preview.write_targets.is_empty());
    assert_eq!(preview.preserved_paths.len(), 2);
    let (proof, allowed) = f.service.codex_resolution_preview(&request).unwrap();
    assert!(allowed);
    let old = f.credential(&f.target.credential);
    assert_eq!(old.refresh_owner, RefreshOwner::CodexNative);
    assert!(f
        .service
        .resolve_external_codex(&request, &proof, || true)
        .unwrap()
        .is_none());
    assert!(std::fs::read(auth_path_in(&home)).unwrap() == external);
    assert_eq!(std::fs::read(home.join("config.toml")).unwrap(), selector);
    let suspended = f.credential(&old);
    assert!(f.service.detached_codex(&suspended));
    assert_eq!(suspended.status, CredentialStatus::RequiresReauth);
    assert_eq!(
        f.credential(&f.outgoing).refresh_owner,
        RefreshOwner::Fyagent
    );
    assert!(f.codex_connection().account_id.is_none());
    assert!(f
        .service
        .resolve_external_codex(&request, &proof, || false)
        .is_err());
    assert!(fence::require(&f.service.secrets, &old, GrantState::Active).is_err());
    let mut fresh = native_input("second", RefreshOwner::Fyagent);
    fresh.refresh_token = Some(Zeroizing::new("synthetic-fresh-second".to_owned()));
    let next = f
        .service
        .provision_confirmed_grant(Some(&suspended), fresh)
        .unwrap();
    assert_eq!(next.generation, old.generation + 1);
    assert_eq!(next.refresh_owner, RefreshOwner::Fyagent);
    assert!(std::fs::read(auth_path_in(&home)).unwrap() == external);
}

#[test]
fn codex_drift_reapply_requires_stopped_client_and_rechecks_both_sides() {
    let f = Switch::new();
    f.switch().unwrap();
    let external = f.replace_externally();
    let request = f.drift_request(true);
    let preview = f.service.preview_connection_action(&request).unwrap();
    assert!(preview.can_apply);
    assert_eq!(preview.write_targets.len(), 1);
    assert!(preview.write_targets[0].backup_path.is_none());
    let (proof, allowed) = f.service.codex_resolution_preview(&request).unwrap();
    assert!(allowed);
    let original = f.credential(&f.target.credential);
    assert!(matches!(
        f.service.resolve_external_codex(&request, &proof, || true),
        Err(ManagedAuthReasonCode::CodexExitRequired)
    ));
    assert_eq!(f.credential(&original).status, CredentialStatus::Ready);
    assert!(std::fs::read(auth_path_in(&f.service.codex_home())).unwrap() == external);
    let receipt = f
        .service
        .resolve_external_codex(&request, &proof, || false)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.outcome, ManagedAuthMutationOutcome::Partial);
    assert!(receipt.wrote_auth);
    let wire =
        serde_json::to_value(f.service.mutation_result(receipt.outcome, receipt.reason)).unwrap();
    assert_eq!(wire["outcome"], "partial");
    assert_eq!(wire["reasonCode"], "partial_completion");
    assert_eq!(
        f.codex_connection().account_id.as_deref(),
        Some(f.outgoing.identity_id.as_str())
    );
    assert!(f.service.detached_codex(&f.credential(&original)));
    assert_eq!(
        f.credential(&f.outgoing).refresh_owner,
        RefreshOwner::CodexNative
    );
    assert!(!f.service.codex_home().join("auth.json.bak").exists());
}

#[test]
fn codex_drift_changed_file_or_binding_cannot_consume_old_confirmation() {
    for change in ["file", "binding", "store", "target"] {
        let f = Switch::new();
        f.switch().unwrap();
        f.replace_externally();
        let request = f.drift_request(true);
        let (proof, _) = f.service.codex_resolution_preview(&request).unwrap();
        let home = f.service.codex_home();
        let path = auth_path_in(&home);
        match change {
            "file" => std::fs::write(&path, b"other edit").unwrap(),
            "store" => std::fs::write(
                home.join("config.toml"),
                "cli_auth_credentials_store='keyring'",
            )
            .unwrap(),
            "binding" => {
                f.db.conn.lock().unwrap().execute("UPDATE managed_auth_connections SET updated_at=updated_at+1 WHERE consumer='codex'",[]).unwrap();
            }
            _ => {
                f.db.conn.lock().unwrap().execute("UPDATE managed_auth_credentials SET updated_at=updated_at+1 WHERE credential_id=?1",[&f.outgoing.credential_id]).unwrap();
            }
        }
        let before = std::fs::read(&path).unwrap();
        assert!(
            f.service
                .resolve_external_codex(&request, &proof, || false)
                .is_err(),
            "{change}"
        );
        assert!(std::fs::read(&path).unwrap() == before);
        assert_eq!(
            f.credential(&f.target.credential).status,
            CredentialStatus::Ready
        );
    }
}

#[test]
fn codex_drift_disconnect_rechecks_storage_after_admission() {
    let f = Switch::new();
    f.switch().unwrap();
    let home = f.service.codex_home();
    let selector =
        "#model_provider = \"local\"\n[model_providers.local]\nbase_url='https://example.test/'\n";
    std::fs::write(home.join("config.toml"), selector).unwrap();
    let current = f.codex_connection();
    let request = ManagedAuthConnectionActionRequest {
        connection_id: current.connection_id,
        expected_revision: current.revision,
        action: ManagedAuthConnectionAction::Disconnect,
        account_id: None,
    };
    assert!(
        f.service
            .preview_connection_action(&request)
            .unwrap()
            .can_apply
    );
    let changed = format!("cli_auth_credentials_store='keyring'\n{selector}");
    std::fs::write(home.join("config.toml"), &changed).unwrap();
    let auth = std::fs::read(auth_path_in(&home)).unwrap();
    assert!(f
        .service
        .apply_prepared_connection_action(&request, None)
        .is_err());
    assert_eq!(
        std::fs::read_to_string(home.join("config.toml")).unwrap(),
        changed
    );
    assert!(std::fs::read(auth_path_in(&home)).unwrap() == auth);
    assert!(f
        .service
        .repository
        .list_connections()
        .unwrap()
        .iter()
        .any(|b| b.credential_id.as_ref() == Some(&f.target.credential.credential_id)));
}

#[test]
fn codex_drift_adopted_logout_never_labels_a_spare_account_as_current() {
    let f = Switch::new();
    f.switch().unwrap();
    std::fs::remove_file(auth_path_in(&f.service.codex_home())).unwrap();
    let request = f.drift_request(false);
    let (proof, _) = f.service.codex_resolution_preview(&request).unwrap();
    f.service
        .resolve_external_codex(&request, &proof, || false)
        .unwrap();
    let current = f.codex_connection();
    assert!(current.account_id.is_none());
    assert!(!current
        .reason_codes
        .contains(&ManagedAuthReasonCode::ExternalChangeDetected));
    assert!(current
        .allowed_actions
        .contains(&ManagedAuthConnectionAction::ConnectAccount));
}

#[test]
fn codex_drift_adopted_login_remains_native_until_another_external_change() {
    let f = Switch::new();
    f.switch().unwrap();
    f.replace_externally();
    let request = f.drift_request(false);
    let (proof, _) = f.service.codex_resolution_preview(&request).unwrap();
    f.service
        .resolve_external_codex(&request, &proof, || false)
        .unwrap();
    let current = f.codex_connection();
    assert_eq!(
        current.reason_codes,
        vec![ManagedAuthReasonCode::NativeOnly]
    );
    assert!(current.account_id.is_none());
    assert!(!current
        .allowed_actions
        .contains(&ManagedAuthConnectionAction::AdoptExternal));
    assert!(current
        .allowed_actions
        .contains(&ManagedAuthConnectionAction::ReapplyAccount));
}

#[test]
fn codex_drift_suspension_survives_sql_miss_and_original_file_return() {
    let f = Switch::new();
    f.switch().unwrap();
    let path = auth_path_in(&f.service.codex_home());
    let old = std::fs::read(&path).unwrap();
    f.replace_externally();
    let request = f.drift_request(false);
    let (proof, _) = f.service.codex_resolution_preview(&request).unwrap();
    f.inject("credential_id ON managed_auth_connections", "IGNORE");
    assert!(f
        .service
        .resolve_external_codex(&request, &proof, || false)
        .is_err());
    f.db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER handoff_fault;")
        .unwrap();
    std::fs::write(&path, &old).unwrap();
    f.service.recover_credentials().unwrap();
    let row = f.credential(&f.target.credential);
    assert!(f.service.detached_codex(&row));
    assert_eq!(row.status, CredentialStatus::RequiresReauth);
    assert!(f.codex_connection().account_id.is_none());
    assert!(std::fs::read(&path).unwrap() == old);
}

#[test]
fn codex_drift_mixed_native_document_is_never_replaceable() {
    for (field, value) in [
        ("OPENAI_API_KEY", "synthetic-other-config"),
        ("auth_mode", "apikey"),
    ] {
        let f = Switch::new();
        f.switch().unwrap();
        let mut mixed: serde_json::Value = serde_json::from_slice(&f.replace_externally()).unwrap();
        mixed[field] = value.into();
        let bytes = serde_json::to_vec(&mixed).unwrap();
        let path = auth_path_in(&f.service.codex_home());
        std::fs::write(&path, &bytes).unwrap();
        let current = f.codex_connection();
        for action in [
            ManagedAuthConnectionAction::AdoptExternal,
            ManagedAuthConnectionAction::ReapplyAccount,
        ] {
            let request = ManagedAuthConnectionActionRequest {
                connection_id: current.connection_id.clone(),
                expected_revision: current.revision.clone(),
                action,
                account_id: (action == ManagedAuthConnectionAction::ReapplyAccount)
                    .then(|| f.outgoing.identity_id.clone()),
            };
            assert!(
                f.service.codex_resolution_preview(&request).is_err(),
                "{field}"
            );
        }
        assert!(std::fs::read(path).unwrap() == bytes);
    }
}

#[test]
fn codex_drift_unknown_publication_cannot_make_the_original_grant_refreshable_again() {
    for logout in [false, true] {
        let f = Switch::new();
        f.switch().unwrap();
        let path = auth_path_in(&f.service.codex_home());
        let external = f.replace_externally();
        if logout {
            std::fs::remove_file(&path).unwrap();
        }
        let request = f.drift_request(true);
        let (proof, _) = f.service.codex_resolution_preview(&request).unwrap();
        let grant = f.credential(&f.outgoing);
        crate::services::managed_auth::consumers::codex::FAIL_AFTER_REPLACE.set(true);
        assert!(f
            .service
            .resolve_external_codex(&request, &proof, || false)
            .is_err());
        assert!(std::fs::read(&path).unwrap() != external);
        if logout {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::write(&path, &external).unwrap();
        }
        f.service.recover_codex_handoff_with(|| false).unwrap();
        f.service.recover_codex_handoff_with(|| false).unwrap();
        assert!(fence::require(&f.service.secrets, &grant, GrantState::Active).is_err());
        assert_eq!(
            f.credential(&f.outgoing).status,
            CredentialStatus::RequiresReauth
        );
        if logout {
            assert!(!path.exists());
        } else {
            assert!(std::fs::read(&path).unwrap() == external);
        }
    }
}

#[test]
fn codex_drift_database_freeze_failure_cannot_strand_the_intent() {
    for fault in ["ABORT, 'fixture'", "IGNORE"] {
        let f = Switch::new();
        f.switch().unwrap();
        let external = f.replace_externally();
        let request = f.drift_request(true);
        let (proof, _) = f.service.codex_resolution_preview(&request).unwrap();
        f.inject(
            "refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner='unavailable'",
            fault,
        );
        assert!(f
            .service
            .resolve_external_codex(&request, &proof, || false)
            .is_err());
        f.db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER handoff_fault;")
            .unwrap();
        f.service.recover_codex_handoff_with(|| false).unwrap();
        f.service.recover_codex_handoff_with(|| false).unwrap();
        assert!(f.service.guard_codex_mutation().is_ok());
        assert_eq!(
            f.credential(&f.outgoing).status,
            CredentialStatus::RequiresReauth
        );
        assert!(std::fs::read(auth_path_in(&f.service.codex_home())).unwrap() == external);
    }
}

#[test]
fn codex_drift_first_connection_then_logout_is_also_unknown() {
    let f = Switch::new();
    f.switch().unwrap();
    let path = auth_path_in(&f.service.codex_home());
    std::fs::remove_file(&path).unwrap();
    let request = f.drift_request(false);
    let (proof, _) = f.service.codex_resolution_preview(&request).unwrap();
    f.service
        .resolve_external_codex(&request, &proof, || false)
        .unwrap();
    let selected = f
        .service
        .repository
        .list_all_credentials()
        .unwrap()
        .into_iter()
        .find(|r| r.credential.credential_id == f.outgoing.credential_id)
        .unwrap();
    crate::services::managed_auth::consumers::codex::FAIL_AFTER_REPLACE.set(true);
    let revision = f.codex_connection().revision;
    assert!(f
        .service
        .apply_codex_handoff(&selected, &revision, || false)
        .is_err());
    assert!(path.exists());
    std::fs::remove_file(&path).unwrap();
    f.service.recover_codex_handoff_with(|| false).unwrap();
    f.service.recover_codex_handoff_with(|| false).unwrap();
    assert!(fence::require(&f.service.secrets, &selected.credential, GrantState::Active).is_err());
    assert_eq!(
        f.credential(&selected.credential).status,
        CredentialStatus::RequiresReauth
    );
    assert!(!path.exists());
}

#[test]
fn codex_drift_selector_is_restored_before_retiring_an_uncertain_projection() {
    let f = Switch::new();
    f.switch().unwrap();
    let home = f.service.codex_home();
    let config = home.join("config.toml");
    let before = b"model_provider = 'third-party'\n";
    std::fs::write(&config, before).unwrap();
    let external = f.replace_externally();
    let request = f.drift_request(true);
    let (proof, _) = f.service.codex_resolution_preview(&request).unwrap();
    crate::services::managed_auth::consumers::codex::FAIL_AFTER_REPLACE.set(true);
    assert!(f
        .service
        .resolve_external_codex(&request, &proof, || false)
        .is_err());
    assert_ne!(std::fs::read(&config).unwrap(), before);
    std::fs::write(auth_path_in(&home), &external).unwrap();
    f.service.recover_codex_handoff_with(|| false).unwrap();
    assert_eq!(std::fs::read(config).unwrap(), before);
    assert_eq!(
        f.credential(&f.outgoing).status,
        CredentialStatus::RequiresReauth
    );
    assert!(std::fs::read(auth_path_in(&home)).unwrap() == external);
}

#[test]
fn codex_drift_kept_native_session_has_an_explicit_preservation_receipt() {
    let f = Switch::new();
    f.switch().unwrap();
    f.replace_externally();
    let request = f.drift_request(false);
    let (proof, _) = f.service.codex_resolution_preview(&request).unwrap();
    f.service
        .resolve_external_codex(&request, &proof, || false)
        .unwrap();
    let current = f.codex_connection();
    assert_eq!(current.official_session_preserved, Some(true));
    assert!(current.account_id.is_none());
}

#[test]
fn codex_drift_ambiguous_external_member_gives_blocked_preview_without_mutation() {
    let f = Switch::new();
    let path = auth_path_in(&f.service.codex_home());
    let original = std::fs::read(&path).unwrap();
    f.switch().unwrap();
    std::fs::write(&path, &original).unwrap();
    for reapply in [false, true] {
        let request = f.drift_request(reapply);
        let preview = f.service.preview_connection_action(&request).unwrap();
        assert!(!preview.can_apply);
        assert!(preview
            .reason_codes
            .contains(&ManagedAuthReasonCode::ExternalChangeDetected));
        if !reapply {
            assert!(preview
                .reason_codes
                .contains(&ManagedAuthReasonCode::IdentityMismatch));
        }
        assert!(f
            .service
            .apply_connection_action(&request, Some(&preview.preview_id))
            .is_err());
        assert!(std::fs::read(&path).unwrap() == original);
        assert_eq!(
            f.credential(&f.target.credential).status,
            CredentialStatus::Ready
        );
        assert_eq!(
            f.credential(&f.outgoing).refresh_owner,
            RefreshOwner::Fyagent
        );
    }
}

#[test]
fn codex_handoff_lost_receipt_then_original_file_retries_retirement_without_reactivating_b() {
    let mut f = Switch::new();
    let path = auth_path_in(&f.service.codex_home());
    let old = std::fs::read(&path).unwrap();
    crate::services::managed_auth::consumers::codex::FAIL_AFTER_REPLACE.set(true);
    assert!(f.switch().is_err());
    assert!(std::fs::read(&path).unwrap() != old);
    std::fs::write(&path, &old).unwrap();
    f.inject(
        "status ON managed_auth_credentials WHEN NEW.status='requires_reauth'",
        "IGNORE",
    );
    assert!(f.service.recover_codex_handoff_with(|| false).is_err());
    assert!(fence::require(&f.service.secrets, &f.target.credential, GrantState::Active).is_err());
    f.db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER handoff_fault")
        .unwrap();

    // Rebuild the service over the same isolated database, vault and config root.
    let root = f.service.config_dir.clone();
    let intent = root.join("codex-handoff-v1.json");
    assert!(intent.is_file());
    let vault = f.service.secrets.native_backend().clone();
    drop(f.service);
    f.service = ManagedAuthService::new(f.db.clone(), SecretService::new(vault), root);
    f.service.startup().unwrap();
    f.service.recover_codex_handoff_with(|| false).unwrap();
    assert!(!intent.try_exists().unwrap());
    f.service.recover_codex_handoff().unwrap();
    f.service.recover_codex_handoff().unwrap();
    assert!(std::fs::read(&path).unwrap() == old);
    let a = f.credential(&f.outgoing);
    assert_eq!(a.refresh_owner, RefreshOwner::CodexNative);
    assert!(fence::require(&f.service.secrets, &a, GrantState::Active).is_ok());
    let b = f.credential(&f.target.credential);
    assert_eq!(b.status, CredentialStatus::RequiresReauth);
    assert!(fence::require(&f.service.secrets, &b, GrantState::Suspended).is_ok());
}

#[test]
fn codex_drift_unverified_reapply_target_requires_reauth_without_external_logout() {
    let f = Switch::new();
    f.switch().unwrap();
    let external = f.replace_externally();

    // Match a separate account saved after confirming a login without member evidence.
    let mut input = native_input("unverified-target", RefreshOwner::Fyagent);
    input.provider_tenant = format!("unverified-v2:{}", uuid::Uuid::new_v4());
    let id = stable_identity_id(
        input.provider,
        &input.provider_subject,
        &input.provider_tenant,
    );
    input.legacy_account_id = format!("{}:{id}", input.purpose.as_str());
    let saved = f.service.provision_confirmed_grant(None, input).unwrap();
    let verified = f
        .service
        .provision_confirmed_grant(None, team_grant("verified", RefreshOwner::Fyagent))
        .unwrap();
    let overview = f.service.overview();
    let selected = overview
        .accounts
        .iter()
        .find(|account| account.account_id == saved.identity_id)
        .unwrap();
    assert_eq!(selected.provider, ManagedAuthProvider::Openai);
    assert_eq!(selected.health, ManagedAuthHealth::Ready);
    assert!(selected.billing_identity.is_none());

    // Isolate target eligibility from an actual change to the external login.
    let mut request = f.drift_request(true);
    request.account_id = Some(verified.identity_id);
    assert!(
        f.service
            .preview_connection_action(&request)
            .unwrap()
            .can_apply
    );
    request.account_id = Some(selected.account_id.clone());
    let refusal = f.service.preview_connection_action(&request).err();
    assert!(std::fs::read(auth_path_in(&f.service.codex_home())).unwrap() == external);
    assert_eq!(f.codex_connection().revision, request.expected_revision);
    let bound = f.credential(&f.target.credential);
    assert_eq!(bound.refresh_owner, RefreshOwner::CodexNative);
    assert_eq!(bound.status, CredentialStatus::Ready);
    assert!(fence::require(&f.service.secrets, &bound, GrantState::Active).is_ok());
    assert_eq!(f.credential(&saved).refresh_owner, RefreshOwner::Fyagent);
    assert_eq!(
        refusal.map(|error| error.reason_code),
        Some(ManagedAuthReasonCode::RequiresReauth)
    );
}
