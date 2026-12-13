use super::*;
use tempfile::tempdir;

#[test]
fn corrupt_database_never_reverts_to_stale_auth_json() {
    let dir = tempdir().unwrap();
    let auth = dir.path().canonicalize().unwrap().join("auth.json");
    let db = auth.with_file_name("opencode.db");
    let legacy = br#"{"openai":{"type":"api","key":"fixture"}}"#;
    fs::write(&auth, legacy).unwrap();
    fs::write(&db, b"not a database").unwrap();
    let attempted = remove_file_key(&auth, "openai", None);
    assert_eq!(attempted.unwrap_err(), OpencodeAuthError::Corrupt);
    let observed = observe_auth_store(&auth);
    assert!(!observed.readable);
    assert!(connection_summaries(&observed, &[], &[], String::new())
        .iter()
        .all(|row| row
            .reason_codes
            .contains(&ManagedAuthReasonCode::OpencodeStoreCorrupt)
            && row.allowed_actions == [ManagedAuthConnectionAction::Refresh]));
    assert_eq!(fs::read(&auth).unwrap(), legacy);
    assert_eq!(fs::read(&db).unwrap(), b"not a database");
}

#[test]
fn channel_database_or_leftover_journal_blocks_legacy_creation() {
    for name in [
        "opencode-next.db",
        "opencode.db-wal",
        "opencode.db-shm",
        "opencode.db-journal",
    ] {
        let root = tempdir().unwrap();
        let auth = root.path().join(AUTH_JSON_NAME);
        let marker = root.path().join(name);
        fs::write(&marker, b"keep").unwrap();
        assert_eq!(auth_write_target(&auth), Err(OpencodeAuthError::Ambiguous));
        assert!(!observe_auth_store(&auth).readable);
        assert!(!auth.exists());
        assert_eq!(fs::read(marker).unwrap(), b"keep");
    }
}

#[test]
fn legacy_compare_before_commit_protects_late_changes_and_readonly_files() {
    let root = tempdir().unwrap();
    let auth = root.path().join(AUTH_JSON_NAME);
    let before = br#"{"openai":{"type":"api","key":"fixture"}}"#;
    fs::write(&auth, before).unwrap();
    assert_eq!(
        commit_map(&auth, &Map::new(), Some(b"{}")).unwrap_err(),
        OpencodeAuthError::Stale
    );
    let original = fs::metadata(&auth).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&auth, readonly).unwrap();
    let error = remove_file_key(&auth, "openai", None).unwrap_err();
    fs::set_permissions(&auth, original).unwrap();
    assert_eq!(error, OpencodeAuthError::ReadOnly);
    assert_eq!(fs::read(&auth).unwrap(), before);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

// Minimal copies of the public schema contracts. Keep both credential
// definitions identical so matching that table alone cannot pass.
fn database(migrations: usize) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap();
    let auth = dir.join(AUTH_JSON_NAME);
    let db = dir.join("opencode.db");
    let mut conn = rusqlite::Connection::open(&db).unwrap();
    let tx = conn.transaction().unwrap();
    tx.execute_batch(
        r#"CREATE TABLE `credential` (
        `id` text PRIMARY KEY, `integration_id` text,
        `label` text NOT NULL, `value` text NOT NULL,
        `connector_id` text, `method_id` text, `active` integer,
        `time_created` integer NOT NULL, `time_updated` integer NOT NULL);
        CREATE TABLE "migration" (id TEXT PRIMARY KEY, time_completed INTEGER NOT NULL);"#,
    )
    .unwrap();
    tx.execute_batch(if migrations == 38 {
        "CREATE TABLE session(id TEXT PRIMARY KEY)"
    } else {
        "CREATE TABLE session_v2(id TEXT PRIMARY KEY)"
    })
    .unwrap();
    for id in &sqlite::JOURNAL[..migrations] {
        tx.execute("INSERT INTO migration VALUES (?1, 1)", [id])
            .unwrap();
    }
    tx.commit().unwrap();
    (root, auth, db)
}

fn api_fixture() -> ProjectionEntry {
    ProjectionEntry::Api {
        key: Zeroizing::new("synthetic-key".into()),
    }
}

fn insert_fixture(db: &Path, id: &str, integration: &str) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "INSERT INTO credential(id, integration_id, label, value, time_created, time_updated)
         VALUES (?1, ?2, 'fixture-label', ?3, 1, 1)",
            [
                id,
                integration,
                r#"{"type":"key","key":"fixture","metadata":{"keep":true}}"#,
            ],
        )
        .unwrap();
}

fn stored(db: &Path, integration: &str) -> (String, String, Value) {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT id, label, value FROM credential WHERE integration_id=?1",
            [integration],
            |row| {
                let value = row.get::<_, String>(2)?;
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    serde_json::from_str(&value).unwrap(),
                ))
            },
        )
        .unwrap()
}

#[test]
fn same_named_v1_table_keeps_json_and_does_not_back_up_rotating_grants() {
    let (_root, auth, db) = database(38);
    let db_before = fs::read(&db).unwrap();
    let legacy =
        br#"{"xai":{"type":"oauth","refresh":"synthetic","access":"fixture","expires":1}}"#;
    fs::write(&auth, legacy).unwrap();
    assert_eq!(auth_write_target(&auth).unwrap(), auth);
    let observed = observe_auth_store(&auth);
    assert_eq!(
        observed.closed_kind(ManagedAuthProvider::Xai),
        Some(ObservedEntryKind::Oauth)
    );
    let written = upsert_projection(
        &auth,
        ManagedAuthProvider::Openai,
        &api_fixture(),
        Some(&observed.revision),
    )
    .unwrap();
    remove_file_key(&auth, "openai", Some(&written.revision)).unwrap();
    assert!(fs::read(&db).unwrap() == db_before);
    assert!(!crate::config::rolling_backup_path(&auth).exists());
    assert!(!auth.with_file_name("auth.json.fyagent.undo.json").exists());
    assert_eq!(fs::read_dir(auth.parent().unwrap()).unwrap().count(), 2);
    // A credential in the pre-split table makes the authority ambiguous.
    insert_fixture(&db, "other", "openai");
    assert_eq!(auth_write_target(&auth), Err(OpencodeAuthError::Ambiguous));
}

#[test]
fn both_v2_pins_round_trip_oauth_update_and_removal_without_touching_json() {
    for migrations in [59, 75] {
        let (_root, auth, db) = database(migrations);
        let legacy = br#"{"openai":{"type":"api","key":"stale-fixture"}}"#;
        fs::write(&auth, legacy).unwrap();
        insert_fixture(&db, "custom-id", "custom");
        let preserved = stored(&db, "custom");
        let initial = observe_auth_store(&auth);
        assert_eq!(initial.storage_error, None);
        assert_eq!(initial.closed_kind(ManagedAuthProvider::Openai), None);
        assert_eq!(auth_write_target(&auth).unwrap(), db);
        let oauth = ProjectionEntry::Oauth {
            access: Zeroizing::new("synthetic-access".into()),
            refresh: Zeroizing::new("synthetic-refresh".into()),
            expires: 1700000000000,
            account_id: Some("synthetic-account".into()),
        };
        let receipt = upsert_projection(
            &auth,
            ManagedAuthProvider::Openai,
            &oauth,
            Some(&initial.revision),
        )
        .unwrap();
        assert!(receipt.pending_restart);
        let (id, _, value) = stored(&db, "openai");
        assert!(id.starts_with("cred_") && id.len() == 31);
        assert_eq!(value["type"], "oauth");
        assert_eq!(value["methodID"], "chatgpt-browser");
        assert_eq!(value["metadata"]["accountID"], "synthetic-account");
        assert!(value.get("accountId").is_none());
        assert_eq!(value["expires"], 1700000000000u64);
        let observed = observe_auth_store(&auth);
        assert_eq!(observed.revision, receipt.revision);
        assert_eq!(
            observed.closed_kind(ManagedAuthProvider::Openai),
            Some(ObservedEntryKind::Oauth)
        );
        let text = format!("{observed:?}");
        for secret in [
            "synthetic-",
            "custom-id",
            "cred_",
            "stale-fixture",
            "fixture-label",
            "opencode.db",
        ] {
            assert!(!text.contains(secret));
        }
        let switched = upsert_projection(
            &auth,
            ManagedAuthProvider::Openai,
            &api_fixture(),
            Some(&receipt.revision),
        )
        .unwrap();
        let (new_id, _, key) = stored(&db, "openai");
        assert_eq!(new_id, id);
        assert_eq!(key["type"], "key");
        assert!(key.get("refresh").is_none());
        assert_eq!(
            remove_file_key(&auth, "openai", Some(&receipt.revision)).unwrap_err(),
            OpencodeAuthError::Stale
        );
        let removed =
            remove_capability(&auth, &capability_id("openai"), Some(&switched.revision)).unwrap();
        let observed = observe_auth_store(&auth);
        assert_eq!(removed.revision, observed.revision);
        assert_eq!(observed.closed_kind(ManagedAuthProvider::Openai), None);
        assert!(stored(&db, "custom") == preserved);
        assert!(fs::read(&auth).unwrap() == legacy);
        assert!(!crate::config::rolling_backup_path(&db).exists());
        assert!(!crate::config::rolling_backup_path(&auth).exists());
    }
}

#[test]
fn incomplete_migration_changed_contract_and_unrelated_schema_never_fall_back() {
    for change in [
        "DELETE FROM migration WHERE id='20260805200742_import_legacy_credentials'",
        "INSERT INTO migration VALUES ('20990101000000_unknown',1)",
        "ALTER TABLE credential ADD COLUMN future TEXT",
        "ALTER TABLE credential RENAME TO other",
        "ALTER TABLE session_v2 RENAME TO session",
        "CREATE TRIGGER unexpected AFTER INSERT ON credential BEGIN DELETE FROM credential; END",
    ] {
        let (_root, auth, db) = database(75);
        fs::write(&auth, b"{}").unwrap();
        let before = observe_auth_store(&auth);
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch(change)
            .unwrap();
        let unchanged = fs::read(&db).unwrap();
        assert_eq!(
            observe_auth_store(&auth).storage_error,
            Some(OpencodeAuthError::Unsupported)
        );
        assert_eq!(
            upsert_projection(
                &auth,
                ManagedAuthProvider::Openai,
                &api_fixture(),
                Some(&before.revision)
            )
            .unwrap_err(),
            OpencodeAuthError::Unsupported
        );
        assert!(fs::read(&db).unwrap() == unchanged);
        assert!(fs::read(&auth).unwrap() == b"{}");
    }
}

#[test]
fn busy_or_locked_is_bounded_and_never_forces_a_fallback() {
    let (_root, auth, db) = database(59);
    insert_fixture(&db, "one", "openai");
    let observed = observe_auth_store(&auth);
    let blocker = rusqlite::Connection::open(&db).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    let result = remove_file_key(&auth, "openai", Some(&observed.revision));
    let elapsed = started.elapsed();
    assert_eq!(result.unwrap_err(), OpencodeAuthError::Busy);
    assert!(elapsed >= std::time::Duration::from_millis(100));
    assert!(elapsed < std::time::Duration::from_secs(3));
    assert!(!blocker.is_autocommit());
    blocker.execute_batch("ROLLBACK; BEGIN EXCLUSIVE").unwrap();
    assert_eq!(
        observe_auth_store(&auth).storage_error,
        Some(OpencodeAuthError::Busy)
    );
    blocker.execute_batch("ROLLBACK").unwrap();
    assert_eq!(observe_auth_store(&auth).revision, observed.revision);
    assert!(!auth.exists());
    let locked = rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_LOCKED),
        None,
    );
    assert_eq!(OpencodeAuthError::from(locked), OpencodeAuthError::Busy);
}

#[test]
fn readonly_or_ambiguous_credentials_never_change_a_row() {
    let (_root, auth, db) = database(75);
    insert_fixture(&db, "one", "openai");
    let revision = observe_auth_store(&auth).revision;
    let original = fs::metadata(&db).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&db, readonly).unwrap();
    let result = remove_file_key(&auth, "openai", Some(&revision));
    fs::set_permissions(&db, original).unwrap();
    assert_eq!(result.unwrap_err(), OpencodeAuthError::ReadOnly);
    assert_eq!(observe_auth_store(&auth).revision, revision);
    insert_fixture(&db, "two", "openai");
    let observed = observe_auth_store(&auth);
    assert_eq!(
        observed.closed_kind(ManagedAuthProvider::Openai),
        Some(ObservedEntryKind::Unknown)
    );
    assert_eq!(
        remove_file_key(&auth, "openai", Some(&observed.revision)).unwrap_err(),
        OpencodeAuthError::Ambiguous
    );
    assert_eq!(observe_auth_store(&auth).revision, observed.revision);
    assert!(!auth.exists());
}

#[test]
fn failure_during_transaction_rolls_back_the_attempted_insert() {
    let (_root, auth, db) = database(59);
    for i in 0..MAX_PROVIDER_KEYS {
        insert_fixture(&db, &format!("id-{i}"), &format!("custom-{i}"));
    }
    let before = observe_auth_store(&auth);
    assert!(before.readable);
    assert_eq!(
        upsert_projection(
            &auth,
            ManagedAuthProvider::Openai,
            &api_fixture(),
            Some(&before.revision)
        )
        .unwrap_err(),
        OpencodeAuthError::Invalid
    );
    assert_eq!(observe_auth_store(&auth).revision, before.revision);
    assert!(!auth.exists());
}

#[test]
fn mixed_session_tables_require_the_official_completion_marker() {
    let (_root, auth, db) = database(75);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        r#"CREATE TABLE session(id TEXT PRIMARY KEY);
        CREATE TABLE kv(key TEXT PRIMARY KEY, value TEXT NOT NULL);
        INSERT INTO kv VALUES ('migration.v1-v2','{"phase":"sessions"}');"#,
    )
    .unwrap();
    assert_eq!(auth_write_target(&auth), Err(OpencodeAuthError::Ambiguous));
    conn.execute(
        r#"UPDATE kv SET value='{"phase":"completed"}' WHERE key='migration.v1-v2'"#,
        [],
    )
    .unwrap();
    assert_eq!(auth_write_target(&auth).unwrap(), db);
    assert!(!auth.exists());
}

#[test]
fn storage_change_invalidates_preview_without_creating_an_auth_file() {
    let (_root, auth, db) = database(59);
    let revision = observe_auth_store(&auth).revision;
    fs::rename(&db, db.with_file_name("isolated-test.db")).unwrap();
    let result = upsert_projection(
        &auth,
        ManagedAuthProvider::Openai,
        &api_fixture(),
        Some(&revision),
    );
    assert_eq!(result.unwrap_err(), OpencodeAuthError::Stale);
    assert!(!auth.exists());
    assert!(!db.exists());
}

fn managed_a() -> CredentialWithIdentity {
    use crate::services::managed_auth::{CredentialRecord, IdentityRecord, RefreshOwner};
    use crate::services::secret::{SecretHandle, SecretRef, SecretVersion};
    let provider = ManagedAuthProvider::Openai;
    let identity = IdentityRecord {
        identity_id: "identity-a".into(),
        provider,
        provider_subject: "member-a".into(),
        provider_tenant: String::new(),
        login: "a@example.invalid".into(),
        display_name: None,
        avatar_url: None,
        created_at: 1,
        updated_at: 1,
    };
    let credential = CredentialRecord {
        credential_id: "credential-a".into(),
        identity_id: identity.identity_id.clone(),
        provider,
        purpose: CredentialPurpose::OpencodeProvider,
        consumer: Some(ManagedAuthConsumer::Opencode),
        legacy_account_id: "legacy-a".into(),
        secret_handle: SecretHandle::new(SecretRef::generate(), SecretVersion::generate()),
        refresh_owner: RefreshOwner::Opencode,
        generation: 1,
        access_expires_at: None,
        status: CredentialStatus::Ready,
        authenticated_at: 1,
        refreshed_at: None,
        migration_id: None,
        created_at: 1,
        updated_at: 1,
    };
    CredentialWithIdentity {
        credential,
        identity,
        is_default: false,
    }
}

fn bound_a(fingerprint: &str) -> ConnectionRecord {
    use crate::services::managed_auth::ConnectionStatus;
    ConnectionRecord {
        connection_id: slot_connection_id(ManagedAuthProvider::Openai),
        consumer: ManagedAuthConsumer::Opencode,
        target_id: String::new(),
        provider_slot: "openai".into(),
        credential_id: Some("credential-a".into()),
        desired_revision: fingerprint.into(),
        observed_revision: Some(fingerprint.into()),
        status: ConnectionStatus::PendingRestart,
        request_mode: ManagedAuthRequestMode::ProviderConnections,
        request_provider_label: None,
        official_session_preserved: Some(true),
        pending_restart: true,
        created_at: 1,
        updated_at: 1,
    }
}

fn oauth_for(member: &str) -> ProjectionEntry {
    ProjectionEntry::Oauth {
        refresh: Zeroizing::new(format!("synthetic-refresh-{member}")),
        access: Zeroizing::new(format!("synthetic-access-{member}")),
        expires: 100,
        account_id: Some("same-workspace".into()),
    }
}

fn slot(auth: &Path, connections: &[ConnectionRecord]) -> ManagedAuthConnectionSummary {
    slot_summary(
        ManagedAuthProvider::Openai,
        &observe_auth_store(auth),
        &[managed_a()],
        connections,
        String::new(),
    )
}

#[test]
fn external_login_without_a_connection_does_not_borrow_the_first_account() {
    let root = tempdir().unwrap();
    let auth = root.path().join(AUTH_JSON_NAME);
    upsert_projection(&auth, ManagedAuthProvider::Openai, &oauth_for("b"), None).unwrap();
    let summary = slot(&auth, &[]);
    assert!(summary.account_id.is_none());
    assert_eq!(
        summary.allowed_actions,
        [ManagedAuthConnectionAction::Refresh]
    );
}

const OPENAI: ManagedAuthProvider = ManagedAuthProvider::Openai;

fn publish_a(auth: &Path) -> String {
    let initial = observe_auth_store(auth);
    assert!(initial.slot_empty(OPENAI));
    let a = oauth_for("a");
    let plan = prepare_projection(auth, OPENAI, &a, &initial.revision, None).unwrap();
    let fingerprint = plan.fingerprint.clone();
    plan.publish().unwrap();
    let observed = observe_auth_store(auth);
    let binding = bound_a(&fingerprint);
    let summary = slot(auth, &[binding]);
    assert_eq!(summary.account_id.as_deref(), Some("identity-a"));
    assert!(summary.pending_restart);
    assert!(summary
        .allowed_actions
        .contains(&ManagedAuthConnectionAction::Disconnect));
    assert_eq!(
        observed.slot_fingerprint(OPENAI),
        Some(fingerprint.as_str())
    );
    assert!(!format!("{observed:?}").contains(&fingerprint));
    assert!(!serde_json::to_string(&summary)
        .unwrap()
        .contains(&fingerprint));
    fingerprint
}

fn changed_slot(migrations: usize, replacement: ProjectionEntry) {
    let (_root, auth, _db) = database(migrations);
    let fingerprint = publish_a(&auth);
    let before = observe_auth_store(&auth);
    upsert_projection(&auth, OPENAI, &replacement, Some(&before.revision)).unwrap();
    let current = slot(&auth, &[bound_a(&fingerprint)]);
    assert_eq!(
        remove_projection(&auth, OPENAI, &current.revision, &fingerprint).unwrap_err(),
        OpencodeAuthError::Stale
    );
    assert!(matches!(
        prepare_projection(
            &auth,
            OPENAI,
            &oauth_for("c"),
            &current.revision,
            Some(&fingerprint)
        ),
        Err(OpencodeAuthError::Stale)
    ));
    assert!(matches!(
        prepare_projection(&auth, OPENAI, &oauth_for("c"), &current.revision, None),
        Err(OpencodeAuthError::Stale)
    ));
    assert_eq!(observe_auth_store(&auth).revision, current.revision);
    assert!(current.account_id.is_none());
    assert!(!current.pending_restart);
    assert_eq!(
        current.allowed_actions,
        [ManagedAuthConnectionAction::Refresh]
    );
    assert!(current
        .reason_codes
        .contains(&ManagedAuthReasonCode::ExternalChangeDetected));
}

#[test]
fn fresh_legacy_preview_cannot_delete_a_replacement_oauth() {
    changed_slot(38, oauth_for("b"));
}

#[test]
fn fresh_legacy_preview_cannot_delete_a_replacement_api_key() {
    changed_slot(38, api_fixture());
}

#[test]
fn fresh_sqlite_preview_cannot_delete_a_replacement_oauth() {
    changed_slot(59, oauth_for("b"));
}

#[test]
fn fresh_sqlite_preview_cannot_delete_a_replacement_api_key() {
    changed_slot(75, api_fixture());
}

#[test]
fn prior_store_revision_never_claims_a_live_external_credential() {
    for version in [38, 59, 75] {
        let (_root, auth, _db) = database(version);
        publish_a(&auth);
        let current = observe_auth_store(&auth);
        let summary = slot(&auth, &[bound_a(&current.revision)]);
        assert!(summary.account_id.is_none());
        assert_eq!(
            summary.allowed_actions,
            [ManagedAuthConnectionAction::Refresh]
        );
        assert!(remove_projection(&auth, OPENAI, &current.revision, &current.revision).is_err());
        assert_eq!(observe_auth_store(&auth).revision, current.revision);
    }
}

#[test]
fn unrelated_changes_keep_verified_binding_and_survive_switch_and_removal() {
    for version in [38, 59, 75] {
        let (_root, auth, _db) = database(version);
        let owned = publish_a(&auth);
        let unrelated = ManagedAuthProvider::Xai;
        upsert_projection(&auth, unrelated, &api_fixture(), None).unwrap();
        let current = observe_auth_store(&auth);
        let other = current.slot_fingerprint(unrelated).unwrap();
        assert_eq!(
            slot(&auth, &[bound_a(&owned)]).account_id.as_deref(),
            Some("identity-a")
        );
        let b = oauth_for("b");
        let switch =
            prepare_projection(&auth, OPENAI, &b, &current.revision, Some(&owned)).unwrap();
        let successor = switch.fingerprint.clone();
        assert_ne!(owned, successor);
        let receipt = switch.publish().unwrap();
        assert!(remove_projection(&auth, OPENAI, &receipt.revision, &owned).is_err());
        remove_projection(&auth, OPENAI, &receipt.revision, &successor).unwrap();
        let current = observe_auth_store(&auth);
        assert!(current.slot_empty(OPENAI));
        assert_eq!(current.slot_fingerprint(unrelated), Some(other));
        assert!(slot(&auth, &[bound_a(&owned)]).account_id.is_none());
        assert!(!crate::config::rolling_backup_path(&auth).exists());
    }
}

#[test]
fn replacing_a_sqlite_row_with_identical_value_is_not_ownership() {
    let (_root, auth, db) = database(75);
    let prior = publish_a(&auth);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE credential SET id='other-row' WHERE integration_id='openai'",
        [],
    )
    .unwrap();
    let current = observe_auth_store(&auth);
    assert!(remove_projection(&auth, OPENAI, &current.revision, &prior).is_err());
    assert!(slot(&auth, &[bound_a(&prior)]).account_id.is_none());
    assert_eq!(stored(&db, "openai").0, "other-row");
}

#[test]
fn a_writer_between_freeze_and_publication_wins_in_both_stores() {
    for version in [38, 59, 75] {
        let (_root, auth, _db) = database(version);
        let a = oauth_for("a");
        let before = observe_auth_store(&auth);
        let plan = prepare_projection(&auth, OPENAI, &a, &before.revision, None).unwrap();
        let external =
            upsert_projection(&auth, OPENAI, &oauth_for("b"), Some(&before.revision)).unwrap();
        assert_eq!(plan.publish().unwrap_err(), OpencodeAuthError::Stale);
        assert_eq!(observe_auth_store(&auth).revision, external.revision);
    }
}

#[test]
fn a_busy_publication_leaves_a_verifiable_empty_slot_after_unlock() {
    let (_root, auth, db) = database(75);
    let a = oauth_for("a");
    let before = observe_auth_store(&auth);
    let plan = prepare_projection(&auth, OPENAI, &a, &before.revision, None).unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(plan.publish().unwrap_err(), OpencodeAuthError::Busy);
    conn.execute_batch("ROLLBACK").unwrap();
    assert!(observe_auth_store(&auth).slot_empty(OPENAI));
    assert!(!auth.exists());
}

#[test]
fn unreadable_or_ambiguous_is_never_an_empty_slot() {
    let (_root, auth, db) = database(75);
    insert_fixture(&db, "a", "openai");
    insert_fixture(&db, "b", "openai");
    let ambiguous = observe_auth_store(&auth);
    assert!(!ambiguous.slot_empty(OPENAI));
    assert!(ambiguous.slot_fingerprint(OPENAI).is_none());
    fs::write(db, b"corrupt").unwrap();
    let corrupt = observe_auth_store(&auth);
    assert!(!corrupt.slot_empty(OPENAI));
    assert!(corrupt.slot_fingerprint(OPENAI).is_none());
}

#[test]
fn planning_never_creates_or_mutates_credentials_and_slot_proofs_are_path_bound() {
    for version in [38, 59, 75] {
        let (_root, auth, db) = database(version);
        let before = observe_auth_store(&auth);
        let a = oauth_for("a");
        let db_before = fs::read(&db).unwrap();
        let plan = prepare_projection(&auth, OPENAI, &a, &before.revision, None).unwrap();
        assert!(fs::read(&db).unwrap() == db_before);
        assert!(!auth.exists());
        assert_eq!(fs::read_dir(auth.parent().unwrap()).unwrap().count(), 1);
        let proof = plan.fingerprint.clone();
        plan.publish().unwrap();
        let copy = tempdir().unwrap();
        let copied = copy.path().join(AUTH_JSON_NAME);
        fs::copy(&db, copied.with_file_name("opencode.db")).unwrap();
        if auth.exists() {
            fs::copy(&auth, &copied).unwrap();
        }
        let after = observe_auth_store(&copied);
        assert!(!after.slot_empty(OPENAI));
        assert_ne!(after.slot_fingerprint(OPENAI), Some(proof.as_str()));
        assert!(remove_projection(&copied, OPENAI, &after.revision, &proof).is_err());
    }
}

#[test]
fn cold_wal_planning_changes_no_credentials_and_preserves_the_main_database() {
    let (_root, auth, db) = database(75);
    let legacy = br#"{"openai":{"type":"api","key":"legacy-fixture"}}"#;
    fs::write(&auth, legacy).unwrap();
    insert_fixture(&db, "one", "other");
    let other = stored(&db, "other");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("PRAGMA journal_mode=WAL; UPDATE migration SET time_completed = 2;")
        .unwrap();
    let before = fs::read(&db).unwrap();
    let observed = observe_auth_store(&auth);
    assert!(observed.slot_empty(OPENAI));
    let a = oauth_for("a");
    let _plan = prepare_projection(&auth, OPENAI, &a, &observed.revision, None).unwrap();
    // SQLite itself can create empty WAL / coordination files even on its
    // first SQLITE_OPEN_READ_ONLY SELECT. Do not disable locks or delete them.
    for entry in fs::read_dir(db.parent().unwrap()).unwrap() {
        let path = entry.unwrap().path();
        match path.file_name().unwrap().to_str().unwrap() {
            "auth.json" => assert!(fs::read(path).unwrap() == legacy),
            "opencode.db" => assert!(fs::read(path).unwrap() == before),
            "opencode.db-wal" => assert_eq!(path.metadata().unwrap().len(), 0),
            "opencode.db-shm" => {
                let bytes = fs::read(path).unwrap();
                for secret in [
                    "legacy-fixture",
                    "synthetic-access-a",
                    "synthetic-refresh-a",
                    "fixture-label",
                ] {
                    assert!(!bytes.windows(secret.len()).any(|v| v == secret.as_bytes()));
                }
            }
            _ => panic!("unexpected file outside native SQLite coordination"),
        }
    }
    assert!(fs::read(&auth).unwrap() == legacy);
    assert!(fs::read(&db).unwrap() == before);
    assert!(observe_auth_store(&auth).slot_empty(OPENAI));
    assert!(stored(&db, "other") == other);
}

#[test]
fn live_wal_readback_and_busy_never_consume_migration_json() {
    let (_root, auth, db) = database(75);
    let legacy = br#"{"openai":{"type":"api","key":"legacy-fixture"}}"#;
    fs::write(&auth, legacy).unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    let before = observe_auth_store(&auth);
    assert!(before.slot_empty(OPENAI));
    let a = oauth_for("a");
    let plan = prepare_projection(&auth, OPENAI, &a, &before.revision, None).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(plan.publish().unwrap_err(), OpencodeAuthError::Busy);
    assert!(!conn.is_autocommit());
    assert!(observe_auth_store(&auth).slot_empty(OPENAI));
    assert!(fs::read(&auth).unwrap() == legacy);
    conn.execute(
        "INSERT INTO credential(id,integration_id,label,value,time_created,time_updated)
         VALUES ('external','openai','fixture',?1,1,1)",
        [r#"{"type":"oauth","methodID":"chatgpt-browser","access":"external-access","refresh":"external-refresh","expires":1}"#],
    ).unwrap();
    assert!(observe_auth_store(&auth).slot_empty(OPENAI));
    conn.execute_batch("COMMIT").unwrap();
    // Only the WAL has the newer external OAuth. auth.json holds an API key.
    let live = observe_auth_store(&auth);
    assert_eq!(live.closed_kind(OPENAI), Some(ObservedEntryKind::Oauth));
    assert_ne!(live.revision, before.revision);
    assert!(prepare_projection(&auth, OPENAI, &a, &live.revision, None).is_err());
    assert!(fs::read(&auth).unwrap() == legacy);
    assert_eq!(stored(&db, "openai").0, "external");
    drop(conn);
    assert_eq!(
        observe_auth_store(&auth).slot_fingerprint(OPENAI),
        live.slot_fingerprint(OPENAI)
    );
    assert!(fs::read(&auth).unwrap() == legacy);
    assert!(!crate::config::rolling_backup_path(&auth).exists());
}
