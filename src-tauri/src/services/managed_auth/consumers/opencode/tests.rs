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
