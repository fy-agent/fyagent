use super::recovery_outcome_tests::{write_connection, IsolatedDatabaseHome};
use crate::database::{Database, SCHEMA_VERSION};
use crate::error::AppError;
use rusqlite::{Connection, OpenFlags};
use serial_test::serial;

fn old_database(home: &IsolatedDatabaseHome) -> Result<Vec<u8>, AppError> {
    let old = Database::memory()?;
    let conn = crate::database::lock_conn!(old.conn);
    // Genuine immediately preceding shape: no restore-receipt table yet.
    conn.execute_batch(
        "DROP TABLE session_restore_attempts;
        INSERT INTO settings(key,value) VALUES('upgrade_fixture','old-data')",
    )?;
    Database::set_user_version(&conn, SCHEMA_VERSION - 1)?;
    write_connection(&conn, &home.db_path())?;
    Ok(std::fs::read(home.db_path()).unwrap())
}

#[test]
#[serial]
fn old_schema_snapshot_precedes_first_schema_write() -> Result<(), AppError> {
    let home = IsolatedDatabaseHome::new();
    old_database(&home)?;
    let upgraded = Database::init()?;
    let entries = Database::list_backups()?;
    assert!(!entries.is_empty());
    let backup = Connection::open_with_flags(
        home.backup_dir().join(&entries[0].filename),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    assert_eq!(Database::get_user_version(&backup)?, SCHEMA_VERSION - 1);
    assert!(!Database::table_exists(
        &backup,
        "session_restore_attempts"
    )?);
    assert_eq!(
        backup.query_row::<String, _, _>(
            "SELECT value FROM settings WHERE key='upgrade_fixture'",
            [],
            |r| r.get(0)
        )?,
        "old-data"
    );
    assert_eq!(
        backup.query_row::<String, _, _>("PRAGMA integrity_check", [], |r| r.get(0))?,
        "ok"
    );
    let live = upgraded.conn.lock().unwrap();
    assert_eq!(Database::get_user_version(&live)?, SCHEMA_VERSION);
    assert!(Database::table_exists(&live, "session_restore_attempts")?);
    Ok(())
}

#[test]
#[serial]
fn backup_failure_leaves_old_bytes_and_allows_same_init_retry() -> Result<(), AppError> {
    let home = IsolatedDatabaseHome::new();
    let before = old_database(&home)?;
    std::fs::write(home.backup_dir(), b"backups-directory-blocker").unwrap();
    assert!(Database::init().is_err());
    assert_eq!(std::fs::read(home.db_path()).unwrap(), before);
    let old = Connection::open_with_flags(home.db_path(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(Database::get_user_version(&old)?, SCHEMA_VERSION - 1);
    assert!(!Database::table_exists(&old, "session_restore_attempts")?);
    assert_eq!(
        old.query_row::<String, _, _>(
            "SELECT value FROM settings WHERE key='upgrade_fixture'",
            [],
            |r| r.get(0)
        )?,
        "old-data"
    );
    drop(old);
    std::fs::remove_file(home.backup_dir()).unwrap();
    let upgraded = Database::init()?;
    assert_eq!(
        Database::get_user_version(&upgraded.conn.lock().unwrap())?,
        SCHEMA_VERSION
    );
    drop(upgraded);
    let reopened = Database::init()?;
    assert_eq!(
        Database::get_user_version(&reopened.conn.lock().unwrap())?,
        SCHEMA_VERSION
    );
    Ok(())
}

#[test]
#[serial]
fn backup_verification_failure_aborts_old_schema_writes() -> Result<(), AppError> {
    let home = IsolatedDatabaseHome::new();
    let before = old_database(&home)?;
    crate::database::backup::RECOVERY_TEST_FAULT.with(|fault| {
        fault.set(Some(
            crate::database::backup::RecoveryTestFault::SafetyVerification,
        ))
    });
    assert!(Database::init().is_err());
    crate::database::backup::RECOVERY_TEST_FAULT.with(|fault| fault.set(None));
    assert_eq!(std::fs::read(home.db_path()).unwrap(), before);
    assert!(Database::list_backups()?.is_empty());
    let upgraded = Database::init()?;
    assert_eq!(
        Database::get_user_version(&upgraded.conn.lock().unwrap())?,
        SCHEMA_VERSION
    );
    Ok(())
}

#[test]
#[serial]
fn future_schema_fails_before_create_tables_or_backup() -> Result<(), AppError> {
    let home = IsolatedDatabaseHome::new();
    let future = Connection::open(home.db_path())?;
    future.execute_batch(
        "CREATE TABLE future_only(value TEXT); INSERT INTO future_only VALUES('future-data')",
    )?;
    Database::set_user_version(&future, SCHEMA_VERSION + 1)?;
    drop(future);
    let before = std::fs::read(home.db_path()).unwrap();
    assert!(Database::init().is_err());
    assert_eq!(std::fs::read(home.db_path()).unwrap(), before);
    let future = Connection::open_with_flags(home.db_path(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(Database::get_user_version(&future)?, SCHEMA_VERSION + 1);
    assert!(!Database::table_exists(&future, "providers")?);
    assert!(!home.backup_dir().exists());
    Ok(())
}

#[test]
#[serial]
fn new_database_has_no_fabricated_upgrade_backup() -> Result<(), AppError> {
    let home = IsolatedDatabaseHome::new();
    assert!(!home.db_path().exists());
    let fresh = Database::init()?;
    let conn = fresh.conn.lock().unwrap();
    assert_eq!(Database::get_user_version(&conn)?, SCHEMA_VERSION);
    assert!(Database::table_exists(&conn, "session_restore_attempts")?);
    assert!(
        conn.query_row::<i64, _, _>("SELECT COUNT(*) FROM model_pricing", [], |r| r.get(0))? > 0
    );
    assert!(Database::list_backups()?.is_empty());
    assert!(!home.backup_dir().exists());
    Ok(())
}

#[test]
#[serial]
fn zero_version_unfinished_copy_is_not_a_valid_safety_snapshot() -> Result<(), AppError> {
    let home = IsolatedDatabaseHome::new();
    let old = Connection::open(home.db_path())?;
    old.execute_batch(
        "CREATE TABLE old_payload(value TEXT); INSERT INTO old_payload VALUES('preimage')",
    )?;
    assert_eq!(Database::get_user_version(&old)?, 0);
    drop(old);
    let before = std::fs::read(home.db_path()).unwrap();
    let mut db = Database::memory()?;
    db.conn = std::sync::Mutex::new(Connection::open(home.db_path())?);
    assert!(!db.check_recovery_readability());
    db.conn
        .lock()
        .unwrap()
        .execute_batch("BEGIN IMMEDIATE; UPDATE old_payload SET value='uncommitted'")?;
    assert!(db.create_validated_binary_backup().is_err());
    assert!(Database::list_backups()?.is_empty());
    db.conn.lock().unwrap().execute_batch("ROLLBACK")?;
    assert_eq!(std::fs::read(home.db_path()).unwrap(), before);
    assert_eq!(Database::get_user_version(&db.conn.lock().unwrap())?, 0);
    assert!(!Database::table_exists(
        &db.conn.lock().unwrap(),
        "providers"
    )?);
    Ok(())
}

#[test]
#[serial]
fn managed_auth_export_boundaries() -> Result<(), AppError> {
    use crate::database::dao::managed_auth::tests::new_credential;
    use crate::services::config_pack::{self, ConfigPack, ConfigPackService, PackApp};
    use crate::services::managed_auth::{
        CredentialStatus, ManagedAuthSecretBundle, ManagedAuthSecretBundleParts,
    };
    use crate::services::secret::{MaterialMatches, MemorySecretBackend, SecretPurpose};

    fn contains(bytes: &[u8], marker: &str) -> bool {
        bytes
            .windows(marker.len())
            .any(|part| part == marker.as_bytes())
    }
    fn check_rows(conn: &Connection, expected: i64) -> Result<(), AppError> {
        for table in [
            "managed_auth_identities",
            "managed_auth_credentials",
            "managed_auth_defaults",
            "managed_auth_connections",
            "managed_auth_migrations",
        ] {
            let count: i64 =
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?;
            assert_eq!(count, expected, "{table}");
        }
        Ok(())
    }

    let home = IsolatedDatabaseHome::new();
    assert!(!home.db_path().exists());
    let db = Database::init_with_provider_secrets(Box::new(MemorySecretBackend::new()))?;
    let root = home.db_path().parent().unwrap().canonicalize().unwrap();
    let marker = || uuid::Uuid::new_v4().simple().to_string();
    let tokens = [marker(), marker(), marker()];
    let account = marker();
    let mut input = new_credential(&db);
    input.identity.display_name = Some(account.clone());
    let c = db.managed_auth_begin_provisioning(&input)?;
    let grant = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
        credential_id: c.credential_id.clone(),
        generation: c.generation,
        provider: c.provider,
        access_token: Some(tokens[0].clone()),
        refresh_token: Some(tokens[1].clone()),
        id_token: Some(tokens[2].clone()),
        token_type: None,
        granted_scopes: vec![],
        issued_at: None,
        expires_at: None,
    })
    .unwrap()
    .encode()
    .unwrap();
    assert!(tokens.iter().all(|value| contains(&grant, value)));
    db.provider_secrets
        .create_grant(&c.secret_handle, grant.clone())
        .unwrap();
    assert!(db
        .provider_secrets
        .with_material(
            &c.secret_handle,
            SecretPurpose::ManagedOAuthCredential,
            MaterialMatches::new(&grant)
        )
        .unwrap());
    assert!(db.managed_auth_mark_ready(
        &c.credential_id,
        c.generation,
        c.secret_handle.version(),
        CredentialStatus::Ready,
        c.created_at + 1
    )?);
    assert!(db.managed_auth_set_default(
        c.provider,
        c.purpose,
        c.consumer,
        &c.credential_id,
        c.created_at + 2
    )?);
    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO managed_auth_connections(connection_id,consumer,provider_slot,credential_id,desired_revision,status,request_mode,created_at,updated_at)
             VALUES('fixture-route','fyagent_proxy','openai',?1,'v1','connected','official_subscription',1,1)",
            [&c.credential_id],
        )?;
        conn.execute(
            "INSERT INTO managed_auth_migrations(migration_id,source_kind,source_hash,status,created_at,updated_at)
             VALUES(?1,'codex_oauth_v2','fixture','completed',1,2)",
            [&c.migration_id],
        )?;
        check_rows(&conn, 1)?;
    }

    // Private recovery snapshots retain local rows and references, not vault material.
    let local = [
        account.as_str(),
        &c.credential_id,
        c.secret_handle.secret_ref().as_str(),
        c.secret_handle.version().as_str(),
    ];
    let snapshot = db.create_validated_binary_backup()?.unwrap();
    assert!(snapshot.starts_with(home.backup_dir()));
    let image = std::fs::read(&snapshot).unwrap();
    assert!(local.iter().all(|value| contains(&image, value)));
    assert!(tokens.iter().all(|value| !contains(&image, value)));
    let reopened = Connection::open_with_flags(&snapshot, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    check_rows(&reopened, 1)?;
    drop(reopened);

    // Only after the private snapshot, challenge the public projections with
    // synthetic legacy plaintext. Never give these fields to a real login.
    let expected = ConfigPack::parse(include_bytes!(
        "../../../../tests/fixtures/configPackDtoContract.v1.json"
    ))
    .unwrap()
    .providers
    .into_iter()
    .find(|p| p.app == PackApp::Codex)
    .unwrap();
    let mut settings = expected.settings().unwrap();
    let code = marker();
    let state = marker();
    settings["auth"] = serde_json::json!({
        "tokens": {"access_token": tokens[0], "refresh_token": tokens[1], "id_token": tokens[2]}
    });
    let settings = settings.to_string();
    let notes = format!("?code={code}&state={state}");
    let provider_id = "export-fixture";
    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO providers(id,app_type,name,settings_config,meta,category,notes)
             VALUES(?1,'codex',?2,?3,'{}','custom',?4)",
            rusqlite::params![provider_id, expected.name, settings, notes],
        )?;
    }
    let check_public = |bytes: &[u8]| {
        assert!(local.iter().all(|value| !contains(bytes, value)));
        assert!(tokens.iter().all(|value| !contains(bytes, value)));
        assert!(!contains(bytes, &code) && !contains(bytes, &state));
    };
    let sql_path = root.join("portable.sql");
    db.export_sql(&sql_path)?;
    let sql = std::fs::read_to_string(sql_path).unwrap();
    check_public(sql.as_bytes());
    let exported = Connection::open_in_memory()?;
    assert!(exported.execute_batch(&sql).is_ok());
    check_rows(&exported, 0)?;
    let projected: String = exported.query_row(
        "SELECT settings_config FROM providers WHERE id=?1 AND app_type='codex' AND notes IS NULL",
        [provider_id],
        |row| row.get(0),
    )?;
    check_public(projected.as_bytes());
    assert!(projected.contains(&expected.model));

    let mut service = ConfigPackService::default();
    let selection = ConfigPackService::candidates(&db)
        .unwrap()
        .entries
        .into_iter()
        .find(|row| row.provider == expected)
        .unwrap()
        .selection_id;
    let preview = service.preview_export(&db, vec![selection]).unwrap();
    check_public(preview.text.as_bytes());
    let bytes = service
        .export_bytes(&preview.export_id, &preview.digest)
        .unwrap();
    let path = root.join("connections.fyagent-config.json");
    config_pack::export_file(&path, &bytes).unwrap();
    let written = std::fs::read(&path).unwrap();
    assert!(written == bytes && written == preview.text.as_bytes());
    check_public(&written);
    let parsed = ConfigPack::parse(&written).unwrap();
    assert!(parsed.providers == [expected]);

    let live = crate::database::lock_conn!(db.conn);
    check_rows(&live, 1)?;
    assert!(live.query_row(
        "SELECT settings_config=?1 AND notes=?2 FROM providers WHERE id=?3 AND app_type='codex'",
        rusqlite::params![settings, notes, provider_id],
        |r| r.get::<_, bool>(0),
    )?);
    Ok(())
}
