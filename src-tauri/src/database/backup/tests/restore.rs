#![cfg(test)]
use super::*;

#[test]
#[serial]
fn backup_publish_retries_a_noclobber_name_collision() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let _settings = SettingsGuard::with_backup_retain_count(10);
    let db = Database::init()?;
    let mut claimed_path = None;

    let published_path = {
        let backup_file_guard = BackupDirectoryLease::acquire();
        let conn = crate::database::lock_conn!(db.conn);
        Database::backup_database_file_from_conn_with_hook(
            &backup_file_guard,
            &conn,
            &[],
            |_, target_path| {
                claimed_path = Some(target_path.to_path_buf());
                std::fs::write(target_path, b"claimed by another process")
                    .map_err(|e| AppError::io(target_path, e))?;
                Ok(())
            },
        )?
        .expect("file-backed database should create a backup")
    };

    let claimed_path = claimed_path.expect("publish hook should receive the first target");
    assert_ne!(published_path, claimed_path);
    assert_eq!(
        std::fs::read(&claimed_path).map_err(|e| AppError::io(&claimed_path, e))?,
        b"claimed by another process"
    );
    let published_conn =
        Connection::open_with_flags(&published_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Database::validate_sqlite_integrity(&published_conn)?;

    let backup_dir = crate::config::get_app_config_dir().join("backups");
    let temporary_files = std::fs::read_dir(&backup_dir)
        .map_err(|e| AppError::io(&backup_dir, e))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".fyagent-backup-")
        })
        .count();
    assert_eq!(
        temporary_files, 0,
        "publish retry must consume the temp file"
    );
    Ok(())
}

#[test]
#[serial]
fn concurrent_backup_renames_never_overwrite_the_shared_target() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let _settings = SettingsGuard::with_backup_retain_count(10);
    let db = Database::init()?;
    let mut source_filenames = Vec::new();
    for provider_id in ["first-source", "second-source"] {
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute("DELETE FROM providers", [])?;
            conn.execute(
                "INSERT INTO providers (id, app_type, name, settings_config, meta)
                     VALUES (?1, 'claude', ?1, '{}', '{}')",
                [provider_id],
            )?;
        }
        let source_path = db
            .backup_database_file()?
            .expect("file-backed database should create a backup");
        source_filenames.push(
            source_path
                .file_name()
                .expect("backup should have a filename")
                .to_string_lossy()
                .into_owned(),
        );
    }

    let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
    let handles = source_filenames
        .iter()
        .cloned()
        .map(|source_filename| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                Database::rename_backup(&source_filename, "shared-target")
                    .map_err(|e| e.to_string())
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let results = handles
        .into_iter()
        .map(|handle| {
            handle
                .join()
                .map_err(|_| AppError::Config("rename thread panicked".to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(results.iter().filter(|result| result.is_err()).count(), 1);

    let backup_dir = crate::config::get_app_config_dir().join("backups");
    let target_path = backup_dir.join("shared-target.db");
    let remaining_source = source_filenames
        .iter()
        .map(|filename| backup_dir.join(filename))
        .find(|path| path.exists())
        .expect("the losing source must remain after the target collision");
    let mut provider_ids = [&target_path, &remaining_source]
        .into_iter()
        .map(|path| -> Result<String, AppError> {
            let conn =
                Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            conn.query_row("SELECT id FROM providers", [], |row| row.get(0))
                .map_err(AppError::from)
        })
        .collect::<Result<Vec<_>, _>>()?;
    provider_ids.sort();
    assert_eq!(provider_ids, vec!["first-source", "second-source"]);
    Ok(())
}

#[test]
#[serial]
fn sql_import_replaces_logs_that_arrive_after_staging() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let remote_db = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(remote_db.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('remote-provider', 'claude', 'Remote Provider', '{}', '{}')",
            [],
        )?;
    }
    let remote_sql = remote_db.export_sql_string()?;

    let local_db = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(local_db.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('local-provider', 'claude', 'Local Provider', '{}', '{}')",
            [],
        )?;
    }

    local_db.import_sql_string_inner_with_hook(
            &remote_sql,
            super::super::LOCAL_ONLY_RECEIPT_TABLES,
            || {
                // Deterministically simulate writes after the remote SQL has
                // finished staging but before the main database is replaced.
                let conn = crate::database::lock_conn!(local_db.conn);
                conn.execute_batch(
                    "INSERT INTO proxy_request_logs (
                         request_id, provider_id, app_type, model,
                         input_tokens, output_tokens, total_cost_usd,
                         latency_ms, status_code, created_at
                     ) VALUES ('late-request', 'local-provider', 'claude', 'late-model', 1, 1, '0', 1, 200, 1);
                     INSERT INTO usage_daily_rollups (
                         date, app_type, provider_id, model, request_count, success_count,
                         input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                         total_cost_usd, avg_latency_ms
                     ) VALUES ('2026-08-04', 'claude', 'local-provider', 'late-model', 1, 1, 1, 1, 0, 0, '0', 1);
                     INSERT INTO stream_check_logs (
                         provider_id, provider_name, app_type, status, success, message,
                         response_time_ms, http_status, model_used, retry_count, tested_at
                     ) VALUES ('local-provider', 'Local Provider', 'claude', 'operational', 1, 'late', 1, 200, 'late-model', 0, 1);
                     INSERT INTO proxy_live_backup (app_type, original_config, backed_up_at)
                     VALUES ('claude', 'late-live', '2026-08-04');
                     INSERT INTO session_log_sync (
                         file_path, last_modified, last_line_offset, last_synced_at
                     ) VALUES ('/local/sessions/late.jsonl', 1, 2, 3);",
                )?;
                Ok(())
            },
        )?;

    let conn = crate::database::lock_conn!(local_db.conn);
    let providers = conn
        .prepare("SELECT id FROM providers ORDER BY id")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(providers, vec!["remote-provider"]);
    let preserved_counts: (i64, i64, i64, i64, i64) = conn.query_row(
            "SELECT
                (SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = 'late-request'),
                (SELECT COUNT(*) FROM usage_daily_rollups WHERE date = '2026-08-04'),
                (SELECT COUNT(*) FROM stream_check_logs WHERE message = 'late'),
                (SELECT COUNT(*) FROM proxy_live_backup WHERE original_config = 'late-live'),
                (SELECT COUNT(*) FROM session_log_sync WHERE file_path = '/local/sessions/late.jsonl')",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )?;
    assert_eq!(preserved_counts, (0, 0, 0, 0, 0));
    Ok(())
}

#[test]
#[serial]
fn sql_import_safety_backup_captures_late_local_writes() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let remote_db = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(remote_db.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('remote-provider', 'claude', 'Remote Provider', '{}', '{}')",
            [],
        )?;
    }
    let remote_sql = remote_db.export_sql_string()?;

    let local_db = Database::init()?;
    {
        let conn = crate::database::lock_conn!(local_db.conn);
        conn.execute("DELETE FROM providers", [])?;
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('local-provider', 'claude', 'Local Provider', '{}', '{}')",
            [],
        )?;
    }

    let safety_id = local_db.import_sql_string_inner_with_hook(
            &remote_sql,
            super::super::LOCAL_ONLY_RECEIPT_TABLES,
            || {
                let conn = crate::database::lock_conn!(local_db.conn);
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                         request_id, provider_id, app_type, model,
                         input_tokens, output_tokens, total_cost_usd,
                         latency_ms, status_code, created_at
                     ) VALUES ('late-request', 'local-provider', 'claude', 'late-model', 1, 1, '0', 1, 200, 1)",
                    [],
                )?;
                Ok(())
            },
        )?;
    assert!(!safety_id.is_empty());

    {
        let conn = crate::database::lock_conn!(local_db.conn);
        let live_provider: String =
            conn.query_row("SELECT id FROM providers", [], |row| row.get(0))?;
        assert_eq!(live_provider, "remote-provider");
        let late_request_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = 'late-request'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(late_request_count, 0);
    }

    let safety_path = crate::config::get_app_config_dir()
        .join("backups")
        .join(format!("{safety_id}.db"));
    let safety_conn =
        Connection::open_with_flags(&safety_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let safety_provider: String =
        safety_conn.query_row("SELECT id FROM providers", [], |row| row.get(0))?;
    assert_eq!(
        safety_provider, "local-provider",
        "safety backup must capture the exact pre-import provider state"
    );
    let safety_late_request_count: i64 = safety_conn.query_row(
        "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = 'late-request'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(
        safety_late_request_count, 1,
        "safety backup must include writes that arrived after staging"
    );
    Ok(())
}

#[test]
#[serial]
fn restore_with_retain_one_keeps_source_and_exact_safety_snapshot() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let _settings = SettingsGuard::with_backup_retain_count(1);
    let db = Database::init()?;

    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute("DELETE FROM providers", [])?;
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('restore-source', 'claude', 'Restore Source', '{}', '{}')",
            [],
        )?;
    }
    let source_path = db
        .backup_database_file()?
        .expect("file-backed database should create a backup");
    let source_filename = source_path
        .file_name()
        .expect("backup should have a filename")
        .to_string_lossy()
        .into_owned();
    let backup_dir = crate::config::get_app_config_dir().join("backups");
    let stale_path = backup_dir.join("stale-unprotected.db");
    std::fs::write(&stale_path, b"stale").map_err(|e| AppError::io(&stale_path, e))?;

    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute("DELETE FROM providers", [])?;
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('live-before-restore', 'claude', 'Live Before Restore', '{}', '{}')",
            [],
        )?;
    }

    let safety_id = db.restore_from_backup(&source_filename)?;
    let safety_path = backup_dir.join(format!("{safety_id}.db"));
    assert!(
        source_path.exists(),
        "selected restore source must be retained"
    );
    assert!(
        safety_path.exists(),
        "pre-restore safety backup must be retained"
    );
    assert!(
        !stale_path.exists(),
        "retention should still remove an unprotected stale backup"
    );

    let backup_count = std::fs::read_dir(&backup_dir)
        .map_err(|e| AppError::io(&backup_dir, e))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "db"))
        .count();
    assert_eq!(
        backup_count, 2,
        "retain=1 may be exceeded temporarily to protect both recovery endpoints"
    );

    let live_provider: String = {
        let conn = crate::database::lock_conn!(db.conn);
        conn.query_row("SELECT id FROM providers", [], |row| row.get(0))?
    };
    assert_eq!(live_provider, "restore-source");

    let safety_conn =
        Connection::open_with_flags(&safety_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let safety_provider: String =
        safety_conn.query_row("SELECT id FROM providers", [], |row| row.get(0))?;
    assert_eq!(
        safety_provider, "live-before-restore",
        "safety backup must exactly represent the live state being replaced"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
#[serial]
fn restore_protects_case_variant_source_path_from_retention() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let _settings = SettingsGuard::with_backup_retain_count(1);
    let db = Database::init()?;
    let source_path = db
        .backup_database_file()?
        .expect("file-backed database should create a backup");
    let source_filename = source_path
        .file_name()
        .expect("backup should have a filename")
        .to_string_lossy()
        .into_owned();
    let case_variant = format!(
        "{}.db",
        source_filename
            .strip_suffix(".db")
            .expect("generated backup should use a .db suffix")
            .to_ascii_uppercase()
    );

    db.restore_from_backup(&case_variant)?;
    assert!(
        source_path.exists(),
        "retention must recognize a case-variant path as the selected source"
    );
    Ok(())
}

#[test]
#[serial]
fn restore_blocks_backup_deletion_until_live_replacement_finishes() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let db = Database::init()?;
    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute("DELETE FROM providers", [])?;
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('restore-source', 'claude', 'Restore Source', '{}', '{}')",
            [],
        )?;
    }
    let source_path = db
        .backup_database_file()?
        .expect("file-backed database should create a backup");
    let source_filename = source_path
        .file_name()
        .expect("backup should have a filename")
        .to_string_lossy()
        .into_owned();
    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute("DELETE FROM providers", [])?;
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('live-before-restore', 'claude', 'Live Before Restore', '{}', '{}')",
            [],
        )?;
    }

    let (attempt_tx, attempt_rx) = std::sync::mpsc::channel();
    let (result_tx, result_rx) = std::sync::mpsc::channel();
    let mut delete_handle = None;
    let mut observed_safety_filename = None;
    let safety_id = db.restore_from_backup_with_hook(&source_filename, |safety_path| {
        let safety_path = safety_path
            .ok_or_else(|| AppError::Config("restore should create a safety backup".to_string()))?;
        let safety_filename = safety_path
            .file_name()
            .ok_or_else(|| AppError::Config("safety backup has no filename".to_string()))?
            .to_string_lossy()
            .into_owned();
        observed_safety_filename = Some(safety_filename.clone());
        delete_handle = Some(std::thread::spawn(move || {
            let _ = attempt_tx.send(());
            let result = Database::delete_backup(&safety_filename).map_err(|e| e.to_string());
            let _ = result_tx.send(result);
        }));

        attempt_rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .map_err(|e| AppError::Config(format!("delete thread did not start: {e}")))?;
        match result_rx.recv_timeout(std::time::Duration::from_millis(150)) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(()),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(AppError::Config(
                "delete thread disconnected before restore completed".to_string(),
            )),
            Ok(result) => Err(AppError::Config(format!(
                "backup deletion completed before live replacement: {result:?}"
            ))),
        }
    })?;

    let delete_result = result_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .map_err(|e| AppError::Config(format!("delete did not resume after restore: {e}")))?;
    delete_result.map_err(AppError::Config)?;
    delete_handle
        .expect("delete thread should be created")
        .join()
        .map_err(|_| AppError::Config("delete thread panicked".to_string()))?;

    let expected_safety_filename = format!("{safety_id}.db");
    assert_eq!(
        observed_safety_filename.as_deref(),
        Some(expected_safety_filename.as_str())
    );
    let live_provider: String = {
        let conn = crate::database::lock_conn!(db.conn);
        conn.query_row("SELECT id FROM providers", [], |row| row.get(0))?
    };
    assert_eq!(live_provider, "restore-source");
    Ok(())
}

#[test]
#[serial]
fn restore_rejects_corrupt_db_before_touching_live_database() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let db = Database::init()?;
    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute("DELETE FROM providers", [])?;
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('live-provider', 'claude', 'Live Provider', '{}', '{}')",
            [],
        )?;
    }

    let backup_dir = crate::config::get_app_config_dir().join("backups");
    std::fs::create_dir_all(&backup_dir).map_err(|e| AppError::io(&backup_dir, e))?;
    let corrupt_path = backup_dir.join("corrupt.db");
    std::fs::write(&corrupt_path, b"not a sqlite database")
        .map_err(|e| AppError::io(&corrupt_path, e))?;
    let mut backups_before = Database::list_backups()?
        .into_iter()
        .map(|entry| entry.filename)
        .collect::<Vec<_>>();
    backups_before.sort();

    db.restore_from_backup("corrupt.db")
        .expect_err("corrupt backup must be rejected");

    let live_provider: String = {
        let conn = crate::database::lock_conn!(db.conn);
        conn.query_row("SELECT id FROM providers", [], |row| row.get(0))?
    };
    assert_eq!(live_provider, "live-provider");
    let mut backups_after = Database::list_backups()?
        .into_iter()
        .map(|entry| entry.filename)
        .collect::<Vec<_>>();
    backups_after.sort();
    assert_eq!(
        backups_after, backups_before,
        "failed staging must not create a safety backup"
    );
    Ok(())
}

#[test]
#[serial]
fn restore_rejects_future_schema_before_touching_live_database() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let db = Database::init()?;

    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute("DELETE FROM providers", [])?;
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('future-source', 'claude', 'Future Source', '{}', '{}')",
            [],
        )?;
    }
    let source_path = db
        .backup_database_file()?
        .expect("file-backed database should create a backup");
    let source_filename = source_path
        .file_name()
        .expect("backup should have a filename")
        .to_string_lossy()
        .into_owned();
    {
        let source_conn = Connection::open(&source_path)?;
        source_conn.execute_batch(&format!(
            "PRAGMA user_version = {};",
            crate::database::SCHEMA_VERSION + 1
        ))?;
    }

    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute("DELETE FROM providers", [])?;
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('live-provider', 'claude', 'Live Provider', '{}', '{}')",
            [],
        )?;
    }

    let backup_dir = crate::config::get_app_config_dir().join("backups");
    let backup_count_before = std::fs::read_dir(&backup_dir)
        .map_err(|e| AppError::io(&backup_dir, e))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "db"))
        .count();

    let error = db
        .restore_from_backup(&source_filename)
        .expect_err("future-schema backup must be rejected");
    assert!(
        matches!(&error, AppError::Database(code) if code == "database_backup_version_unsupported"),
        "unexpected error: {error}"
    );

    let live_provider: String = {
        let conn = crate::database::lock_conn!(db.conn);
        conn.query_row("SELECT id FROM providers", [], |row| row.get(0))?
    };
    assert_eq!(
        live_provider, "live-provider",
        "failed staging validation must not replace the live database"
    );

    let backup_count_after = std::fs::read_dir(&backup_dir)
        .map_err(|e| AppError::io(&backup_dir, e))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "db"))
        .count();
    assert_eq!(
        backup_count_after, backup_count_before,
        "staging failure should occur before creating a redundant safety backup"
    );
    Ok(())
}

#[test]
#[serial]
fn periodic_maintenance_runs_even_when_auto_backup_disabled() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();

    let settings = AppSettings {
        backup_interval_hours: Some(0),
        ..AppSettings::default()
    };
    update_settings(settings).expect("disable auto backup");

    let db = Database::memory()?;
    let now = chrono::Utc::now().timestamp();
    let old_ts = now - 40 * 86400;
    let old_stream_ts = now - 8 * 86400;

    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES ('old-req', 'p1', 'claude', 'claude-3', 100, 50, '0.01', 100, 200, ?1)",
            [old_ts],
        )?;
        conn.execute(
                "INSERT INTO stream_check_logs (
                    provider_id, provider_name, app_type, status, success, message,
                    response_time_ms, http_status, model_used, retry_count, tested_at
                ) VALUES ('p1', 'Provider 1', 'claude', 'operational', 1, 'ok', 42, 200, 'claude-3', 0, ?1)",
                [old_stream_ts],
            )?;
    }

    db.periodic_backup_if_needed()?;

    let (remaining_request_logs, stream_logs, rollups): (i64, i64, i64) = {
        let conn = crate::database::lock_conn!(db.conn);
        let remaining_request_logs =
            conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
                row.get(0)
            })?;
        let stream_logs = conn.query_row("SELECT COUNT(*) FROM stream_check_logs", [], |row| {
            row.get(0)
        })?;
        let rollups = conn.query_row("SELECT COUNT(*) FROM usage_daily_rollups", [], |row| {
            row.get(0)
        })?;
        (remaining_request_logs, stream_logs, rollups)
    };

    assert_eq!(
        remaining_request_logs, 0,
        "old request logs should still be pruned when auto backup is disabled"
    );
    assert_eq!(
        stream_logs, 0,
        "old stream check logs should still be pruned when auto backup is disabled"
    );
    assert_eq!(rollups, 1, "old request logs should be rolled up");

    Ok(())
}
