#[test]
fn removal_rejects_a_second_grant_added_after_preview() {
    let (service, _dir) = service_with_memory();
    let a = service
        .provision_legacy_credential(sample_input("original", "one", false))
        .unwrap();
    let account = service.overview().accounts.pop().unwrap();
    let preview = service
        .preview_account_removal(&account.account_id, &account.revision)
        .unwrap();
    service
        .provision_legacy_credential(sample_input("second", "two", false))
        .unwrap();
    assert!(service
        .remove_account(&preview.preview_id, &account.account_id, &account.revision)
        .is_err());
    assert!(service.admitted_bundle(&a).is_ok());
    assert_eq!(service.repository.list_all_credentials().unwrap().len(), 2);
}

#[test]
fn removal_does_not_claim_native_signout_or_upstream_revocation() {
    let (service, _dir) = service_with_memory();
    service
        .provision_legacy_credential(sample_input("first", "synthetic", false))
        .unwrap();
    let account = service.overview().accounts.pop().unwrap();
    let preview = service
        .preview_account_removal(&account.account_id, &account.revision)
        .unwrap();
    let result = service
        .remove_account(&preview.preview_id, &account.account_id, &account.revision)
        .unwrap();
    let receipt = serde_json::to_value(result).unwrap();
    assert_eq!(
        receipt["removal"],
        serde_json::json!({
            "refresh":"completed","connections":"completed","nativeSignOut":"not_requested",
            "local":"completed","serverRevocation":"unsupported"
        })
    );
    assert!(!receipt.to_string().contains("synthetic"));
}

#[test]
fn removal_returns_partial_receipt_when_first_revocation_fails_after_tombstone() {
    let (service, _dir) = service_with_memory();
    let c = service
        .provision_legacy_credential(sample_input("original", "one", false))
        .unwrap();
    let account = service.overview().accounts.pop().unwrap();
    let preview = service
        .preview_account_removal(&account.account_id, &account.revision)
        .unwrap();
    let db = service.repository.database();
    db.conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_revoke BEFORE UPDATE OF status ON managed_auth_credentials
             WHEN NEW.status = 'revoked' BEGIN SELECT RAISE(ABORT, 'fixture'); END;",
        )
        .unwrap();
    let partial = service
        .remove_account(&preview.preview_id, &account.account_id, &account.revision)
        .unwrap();
    assert_eq!(partial.outcome, ManagedAuthMutationOutcome::Partial);
    assert_eq!(
        partial.reason_code,
        Some(ManagedAuthReasonCode::PartialCompletion)
    );
    assert_eq!(
        serde_json::to_value(partial).unwrap()["removal"],
        serde_json::json!({
            "refresh":"unknown","connections":"not_started","local":"not_started",
            "nativeSignOut":"not_requested","serverRevocation":"unsupported"
        })
    );
    let row = service
        .repository
        .get_credential(&c.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(row.status, CredentialStatus::Ready);
    assert!(fence::require(&service.secrets, &row, GrantState::Deleted).is_ok());
    assert!(service.admitted_bundle(&row).is_err());
}

#[test]
fn removal_keeps_tombstone_until_local_cleanup_is_retried() {
    let dir = tempdir().unwrap();
    let db = Arc::new(Database::memory().unwrap());
    let service = ManagedAuthService::new(
        db.clone(),
        SecretService::new(MemorySecretBackend::new()),
        dir.path().into(),
    );
    let c = service
        .provision_legacy_credential(sample_input("original", "one", false))
        .unwrap();
    let account = service.overview().accounts.pop().unwrap();
    let preview = service
        .preview_account_removal(&account.account_id, &account.revision)
        .unwrap();
    db.conn.lock().unwrap().execute_batch("CREATE TRIGGER hold_removal BEFORE DELETE ON managed_auth_credentials BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let partial = service
        .remove_account(&preview.preview_id, &account.account_id, &account.revision)
        .unwrap();
    assert_eq!(partial.outcome, ManagedAuthMutationOutcome::Partial);
    assert_eq!(
        serde_json::to_value(&partial).unwrap()["removal"]["local"],
        "unknown"
    );
    assert!(fence::require(&service.secrets, &c, GrantState::Deleted).is_ok());
    assert!(service.admitted_bundle(&c).is_err());
    db.conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER hold_removal;")
        .unwrap();
    let account = service.overview().accounts.pop().unwrap();
    let preview = service
        .preview_account_removal(&account.account_id, &account.revision)
        .unwrap();
    let done = service
        .remove_account(&preview.preview_id, &account.account_id, &account.revision)
        .unwrap();
    assert_eq!(done.outcome, ManagedAuthMutationOutcome::Completed);
    assert!(done.overview.accounts.is_empty());
}
