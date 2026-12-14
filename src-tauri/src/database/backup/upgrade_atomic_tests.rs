mod ac504_upgrade {
    use crate::database::backup::tests::{
        recovery_outcome_tests::IsolatedDatabaseHome, SettingsGuard,
    };
    use crate::database::{Database, SCHEMA_VERSION};
    use crate::error::AppError;
    use crate::services::secret::MemorySecretBackend;
    use rusqlite::{Connection, OpenFlags};
    use serial_test::serial;
    use std::path::PathBuf;

    fn open_for_upgrade() -> Result<Database, AppError> {
        Database::init_with_provider_secrets(Box::new(MemorySecretBackend::new()))
    }

    // The fixture contains synthetic rows only. Compare every schema definition,
    // row, sequence and user_version in its dump. Only the two comment lines for
    // the brand and wall-clock export timestamp are not database contents.
    fn logical_image(conn: &Connection) -> Result<String, AppError> {
        let sql = Database::dump_sql(conn, &[])?;
        Ok(sql.splitn(3, '\n').nth(2).expect("dump body").to_owned())
    }

    fn seed_v29(home: &IsolatedDatabaseHome, ddl_conflict: bool) -> Result<String, AppError> {
        assert_eq!(SCHEMA_VERSION, 30, "revisit when the target schema changes");
        let conn = Connection::open(home.db_path())?;
        conn.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA auto_vacuum=NONE;")?;
        Database::create_tables_on_conn(&conn)?;
        conn.execute_batch(
            "DROP TABLE provider_credentials;
             CREATE TABLE provider_credentials(
               credential_id TEXT PRIMARY KEY, provider_id TEXT NOT NULL,
               secret_ref TEXT NOT NULL UNIQUE, secret_version TEXT NOT NULL,
               status TEXT NOT NULL CHECK(status IN ('pending','ready','revoked','deleted'))
             );
             CREATE INDEX idx_provider_credentials_provider ON provider_credentials(provider_id);
             INSERT INTO providers(id,app_type,name,settings_config,meta)
               VALUES('p504','codex','before-upgrade','{}','{}');
             INSERT INTO provider_credentials VALUES('c504','p504','fixture-ref','fixture-v1','revoked');
             INSERT INTO settings(key,value) VALUES('upgrade_504','original');
             PRAGMA user_version=29;",
        )?;
        if ddl_conflict {
            // A synthetic, SQLite-valid prior schema with a reserved column
            // collision. table_info omits a generated column. v29 -> v30 then
            // attempts ALTER ADD COLUMN after create_tables repairs legacy state.
            conn.execute_batch(
                "ALTER TABLE provider_credentials ADD COLUMN storage_binding
                     TEXT GENERATED ALWAYS AS (provider_id || '-fixture') VIRTUAL;
                 INSERT OR REPLACE INTO settings(key,value)
                     VALUES('current_profile_id','legacy'),('current_profile_id_claude','keep');
                 CREATE TABLE failover_queue(marker TEXT);
                 INSERT INTO failover_queue VALUES('must-survive');",
            )?;
            assert_eq!(
                conn.query_row::<i64, _, _>(
                    "SELECT count(*) FROM pragma_table_xinfo('provider_credentials')
                       WHERE name='storage_binding' AND hidden=2",
                    [],
                    |r| r.get(0)
                )?,
                1
            );
        }
        assert!(!Database::has_column(
            &conn,
            "provider_credentials",
            "storage_binding"
        )?);
        assert_eq!(Database::get_auto_vacuum_mode(&conn)?, 0);
        assert_eq!(Database::get_user_version(&conn)?, 29);
        assert_eq!(
            conn.query_row::<String, _, _>("PRAGMA integrity_check", [], |r| r.get(0))?,
            "ok"
        );
        logical_image(&conn)
    }

    fn available_backups(home: &IsolatedDatabaseHome) -> Result<Vec<PathBuf>, AppError> {
        let dir = home.db_path().with_file_name("upgrade-snapshots");
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let e = entry.unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("v29-to-v30-") && name.ends_with(".sqlite3") {
                found.push(e.path());
            }
        }
        Ok(found)
    }

    fn require_preimage(home: &IsolatedDatabaseHome, expected: &str) -> Result<(), AppError> {
        let mut found = false;
        for path in available_backups(home)? {
            let copy = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            if Database::get_user_version(&copy)? != 29 {
                continue;
            }
            assert_eq!(
                copy.query_row::<String, _, _>("PRAGMA integrity_check", [], |r| r.get(0))?,
                "ok"
            );
            assert_eq!(Database::get_auto_vacuum_mode(&copy)?, 0);
            assert_eq!(
                copy.query_row::<String, _, _>(
                    "SELECT value FROM settings WHERE key='upgrade_504'",
                    [],
                    |r| r.get(0)
                )?,
                "original"
            );
            assert_eq!(
                copy.query_row::<i64, _, _>(
                    "SELECT count(*) FROM provider_credentials WHERE credential_id='c504'
                 AND provider_id='p504' AND secret_ref='fixture-ref'
                 AND secret_version='fixture-v1' AND status='revoked'",
                    [],
                    |r| r.get(0)
                )?,
                1
            );
            assert_eq!(logical_image(&copy)?, expected);
            found = true;
        }
        assert!(
            found,
            "the complete pre-upgrade v29 image must survive startup retention"
        );
        Ok(())
    }

    #[test]
    #[serial]
    fn ac504_first_start_retain_one_preserves_exact_v29_before_vacuum() -> Result<(), AppError> {
        let home = IsolatedDatabaseHome::new();
        let _settings = SettingsGuard::with_backup_retain_count(1);
        assert_eq!(crate::settings::effective_backup_retain_count(), 1);
        let expected = seed_v29(&home, false)?;
        let live = open_for_upgrade()?;
        {
            let conn = live.conn.lock().unwrap();
            assert_eq!(Database::get_user_version(&conn)?, 30);
            assert_eq!(Database::get_auto_vacuum_mode(&conn)?, 2);
            assert_eq!(
                conn.query_row::<i64, _, _>(
                    "SELECT count(*) FROM provider_credentials WHERE credential_id='c504'
                   AND status='revoked' AND storage_binding IS NULL",
                    [],
                    |r| r.get(0)
                )?,
                1
            );
        }
        require_preimage(&home, &expected)?;
        live.backup_database_file()?.expect("ordinary backup");
        drop(live);
        let reopened = open_for_upgrade()?;
        assert_eq!(
            Database::get_user_version(&reopened.conn.lock().unwrap())?,
            30
        );
        require_preimage(&home, &expected)
    }

    #[test]
    #[serial]
    fn ac505_upgrade_and_reopen_keep_revoked_codex_provider_key_unusable() -> Result<(), AppError> {
        use crate::services::provider::ProviderCredentials;
        use crate::services::secret::{
            SecretBackend, SecretHandle, SecretMaterial, SecretPurpose, SecretRef, SecretVersion,
        };

        let home = IsolatedDatabaseHome::new();
        seed_v29(&home, false)?;
        let handle = SecretHandle::new(SecretRef::generate(), SecretVersion::generate());
        let expected = {
            let conn = Connection::open(home.db_path())?;
            conn.execute(
                "INSERT INTO providers(id,app_type,name,settings_config,meta)
                 VALUES('p505','codex','revoked-before-upgrade','{\"auth\":{},\"credentialRef\":\"c505\"}','{}')",
                [],
            )?;
            conn.execute(
                "INSERT INTO provider_credentials(credential_id,provider_id,secret_ref,secret_version,status)
                 VALUES('c505','p505',?1,?2,'revoked')",
                [handle.secret_ref().as_str(), handle.version().as_str()],
            )?;
            logical_image(&conn)?
        };

        // Even if the memory backend retains the old Codex key, the v29 revocation must win.
        let backend = MemorySecretBackend::new();
        let material = SecretMaterial::from_native_input(
            b"synthetic-revoked-fixture".to_vec(),
            SecretPurpose::CodexApiKey,
        )
        .expect("synthetic material");
        backend
            .create_new(handle.secret_ref(), &material)
            .expect("seed memory backend");
        let operations = backend.operation_count();

        for _ in 0..2 {
            let db = Database::init_with_provider_secrets(Box::new(backend.clone()))?;
            assert_eq!(Database::get_user_version(&db.conn.lock().unwrap())?, 30);
            let record = db
                .provider_credential("c505", "p505")?
                .expect("revoked record");
            assert_eq!(record.status, "revoked");
            assert_eq!(record.handle, handle);
            assert!(record.storage.is_none());
            let provider = db
                .get_provider_by_id("p505", "codex")?
                .expect("saved provider");
            for result in [
                ProviderCredentials::resolve(&db, "codex", &provider),
                ProviderCredentials::comparison(&db, &provider, &provider),
                ProviderCredentials::merge_edit(&db, "codex", &provider),
            ] {
                assert!(
                    matches!(result, Err(AppError::Message(code)) if code == "provider_secret_revoked")
                );
            }
            assert_eq!(backend.operation_count(), operations);
            assert!(backend.contains(handle.secret_ref()));
            require_preimage(&home, &expected)?;
        }
        Ok(())
    }

    #[test]
    #[serial]
    fn ac504_failed_v30_ddl_rolls_back_earlier_schema_and_settings_writes() -> Result<(), AppError>
    {
        let home = IsolatedDatabaseHome::new();
        let expected = seed_v29(&home, true)?;
        let bytes = std::fs::read(home.db_path()).unwrap();
        assert!(
            open_for_upgrade().is_err(),
            "incompatible binding column must stop migration"
        );
        let conn = Connection::open_with_flags(home.db_path(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        assert_eq!(Database::get_user_version(&conn)?, 29);
        assert_eq!(
            conn.query_row::<i64, _, _>(
                "SELECT count(*) FROM settings WHERE (key='current_profile_id' AND value='legacy')
             OR (key='current_profile_id_claude' AND value='keep')",
                [],
                |r| r.get(0)
            )?,
            2,
            "legacy profile keys changed despite a failed migration"
        );
        assert!(Database::table_exists(&conn, "failover_queue")?);
        assert_eq!(
            conn.query_row::<String, _, _>("SELECT marker FROM failover_queue", [], |r| r.get(0))?,
            "must-survive"
        );
        assert_eq!(logical_image(&conn)?, expected);
        drop(conn);
        assert_eq!(std::fs::read(home.db_path()).unwrap(), bytes);
        require_preimage(&home, &expected)
    }
}
