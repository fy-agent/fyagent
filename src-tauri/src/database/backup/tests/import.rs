#![cfg(test)]
use super::*;

#[cfg(target_os = "macos")]
#[test]
#[serial]
fn database_exports_and_binary_backups_are_owner_only() -> Result<(), Box<dyn std::error::Error>> {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let home = TestHomeGuard::new();
    let db_path = crate::config::get_app_config_dir().join("fyagent.db");
    // A directory alias is valid even though NOFOLLOW rejects a link at the leaf.
    let app_dir = db_path.parent().unwrap();
    let real_dir = home.path().join("database-location");
    fs::rename(app_dir, &real_dir)?;
    std::os::unix::fs::symlink(&real_dir, app_dir)?;
    fs::remove_file(&db_path)?;
    let db = Database::init()?;
    let mode = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode(&db_path), 0o600);
    db.set_setting("permission_fixture", "preserved")?;
    drop(db);
    fs::set_permissions(&db_path, fs::Permissions::from_mode(0o444))?;
    let db = Database::init()?;
    assert_eq!(mode(&db_path), 0o600);
    assert_eq!(
        db.get_setting("permission_fixture")?.as_deref(),
        Some("preserved")
    );

    let export = home.path().join("export.sql");
    fs::write(&export, "old export")?;
    fs::set_permissions(&export, fs::Permissions::from_mode(0o644))?;
    db.export_sql(&export)?;
    assert_eq!(mode(&export), 0o600);
    assert!(fs::read_to_string(&export)?.starts_with(FYAGENT_SQL_EXPORT_HEADER));

    let backup = db.backup_database_file()?.expect("binary snapshot");
    assert_eq!(mode(&backup), 0o600);
    fs::set_permissions(&backup, fs::Permissions::from_mode(0o644))?;
    db.restore_from_backup(backup.file_name().unwrap().to_str().unwrap())?;
    assert_eq!(mode(&backup), 0o600);

    {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute("CREATE TABLE fde_customers (id TEXT)", [])?;
    }
    db.archive_retired_customer_project_data_before_replace()?;
    let dir = crate::config::get_app_config_dir()
        .join(crate::database::retired_customer_projects::RETIRED_ARCHIVE_DIRNAME);
    let archive = fs::read_dir(dir)?
        .next()
        .expect("historical archive")?
        .path();
    assert_eq!(mode(&archive), 0o600);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
#[serial]
fn database_open_rejects_symlink_without_changing_target() -> Result<(), Box<dyn std::error::Error>>
{
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};

    let home = TestHomeGuard::new();
    let db_path = crate::config::get_app_config_dir().join("fyagent.db");
    let target = home.path().join("unrelated");
    fs::write(&target, "unchanged")?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644))?;
    fs::remove_file(&db_path)?;
    symlink(&target, &db_path)?;

    assert!(matches!(Database::init(), Err(AppError::InvalidInput(_))));
    // A link swapped in after the permission check is also rejected by SQLite.
    assert!(
        crate::database::open_existing_database(&db_path, rusqlite::OpenFlags::default()).is_err()
    );
    assert_eq!(fs::metadata(&target)?.permissions().mode() & 0o7777, 0o644);
    assert_eq!(fs::read_to_string(&target)?, "unchanged");
    Ok(())
}

#[test]
#[serial]
fn ordinary_sql_excludes_lan_key_and_preserves_local_key_on_import() -> Result<(), AppError> {
    let _home = TestHomeGuard::new();
    let source = Database::memory()?;
    source.set_setting("proxy_access_key", "foreign-lan-secret")?;
    let sql = source.export_sql_string()?;
    assert!(!sql.contains("proxy_access_key"));
    assert!(!sql.contains("foreign-lan-secret"));
    assert_eq!(
        source.get_setting("proxy_access_key")?.as_deref(),
        Some("foreign-lan-secret")
    );
    let legacy_sql = format!(
        "{sql}\nINSERT INTO settings (key, value) VALUES ('proxy_access_key', 'old-lan-secret');\n"
    );
    for local in [None, Some("device-lan-secret")] {
        let target = Database::memory()?;
        if let Some(key) = local {
            target.set_setting("proxy_access_key", key)?;
        }
        target.import_sql_string(&legacy_sql)?;
        assert_eq!(target.get_setting("proxy_access_key")?.as_deref(), local);
        target.import_sql_string(&sql)?;
        assert_eq!(target.get_setting("proxy_access_key")?.as_deref(), local);
    }
    Ok(())
}

#[test]
#[serial]
fn binary_restore_preserves_unconfigured_lan_key() -> Result<(), AppError> {
    let _home = TestHomeGuard::new();
    let db = Database::init()?;
    db.set_setting("proxy_access_key", "backup-key")?;
    let backup = db.backup_database_file()?.unwrap();
    let filename = backup.file_name().unwrap().to_str().unwrap();
    for local in [None, Some("")] {
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute("DELETE FROM settings WHERE key = 'proxy_access_key'", [])?;
        }
        if let Some(key) = local {
            db.set_setting("proxy_access_key", key)?;
        }
        db.restore_from_backup(filename)?;
        assert_eq!(db.get_setting("proxy_access_key")?.as_deref(), local);
    }
    Ok(())
}

#[test]
#[serial]
fn binary_restore_serializes_key_preservation_with_rotation() -> Result<(), AppError> {
    let _home = TestHomeGuard::new();
    let db = std::sync::Arc::new(Database::init()?);
    let old = db.regenerate_proxy_access_key()?;
    let backup = db.backup_database_file()?.unwrap();
    let current = db.regenerate_proxy_access_key()?;
    assert_ne!(old, current);
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let mut rotation = None;
    db.restore_from_backup_with_hook(backup.file_name().unwrap().to_str().unwrap(), |_| {
        let db = db.clone();
        rotation = Some(std::thread::spawn(move || {
            assert!(matches!(
                db.conn.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            ));
            entered_tx.send(()).unwrap();
            db.regenerate_proxy_access_key().unwrap()
        }));
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        Ok(())
    })?;
    let rotated = rotation.unwrap().join().unwrap();
    assert_ne!(rotated, current);
    assert_eq!(db.get_setting("proxy_access_key")?, Some(rotated));
    Ok(())
}

#[test]
fn retired_customer_project_tables_are_not_local_receipt_preserve() {
    for table in super::super::RETIRED_MODULE_TABLES {
        assert!(
            !super::super::LOCAL_ONLY_RECEIPT_TABLES.contains(table),
            "{table}"
        );
    }
}

#[test]
fn sql_import_requires_the_fyagent_wire_header() {
    assert_eq!(FYAGENT_SQL_EXPORT_HEADER, "-- FyAgent SQLite 导出");
    assert!(Database::validate_fyagent_sql_export(FYAGENT_SQL_EXPORT_HEADER).is_ok());
}

#[test]
fn sql_import_rejects_the_former_cc_switch_wire_header() {
    // Negative contract fixture: clean break intentionally has no old-header reader.
    assert!(Database::validate_fyagent_sql_export("-- CC Switch SQLite 导出").is_err());
}

#[test]
fn sql_import_validation_error_uses_the_fyagent_brand() {
    let error = Database::validate_fyagent_sql_export("-- untrusted export")
        .expect_err("an untrusted export must be rejected");

    match error {
        AppError::Localized { key, zh, en } => {
            assert_eq!(key, "backup.sql.invalid_format");
            assert_eq!(zh, "仅支持导入由 FyAgent 导出的 SQL 备份文件。");
            assert_eq!(en, "Only SQL backups exported by FyAgent are supported.");
        }
        other => panic!("expected a localized validation error, got {other:?}"),
    }
}

#[test]
#[serial]
fn import_rejects_cross_file_statements_and_leaves_no_file_behind() -> Result<(), AppError> {
    let test_home = TestHomeGuard::new();
    // `VACUUM INTO` 是关键字扫描方案最容易漏的一条：它不含 "ATTACH" 字样，
    // 却和 ATTACH 一样落到 `AuthAction::Attach`（实测），因此同一条规则挡住两者。
    let cases: [(&str, &str); 2] = [
        ("attach", "ATTACH DATABASE '{path}' AS evil;"),
        ("vacuum-into", "VACUUM INTO '{path}';"),
    ];

    for (label, template) in cases {
        let target = test_home
            .path()
            .join(format!("fyagent-authorizer-{label}.sqlite"));

        // 合法的导出头 + 越界语句。头部校验只比前缀，这份输入过得了它，
        // 真正拦下来的必须是 authorizer。
        let malicious = format!(
            "{}\n{}\n",
            FYAGENT_SQL_EXPORT_HEADER,
            template.replace("{path}", &target.to_string_lossy().replace('\'', "''"))
        );

        let db = Database::memory()?;
        let result = db.import_sql_string(&malicious);

        let error = result.expect_err("越界 SQL 必须被拒绝");
        assert!(
            error.to_string().to_ascii_lowercase().contains("authoriz"),
            "{label} 必须由 authorizer 拒绝，实际错误: {error}"
        );
        // 光报错不够：文件创建发生在 prepare 之后、暂存库 schema 校验之前，
        // 守卫若失效，即便导入整体失败，文件也已经躺在磁盘上了。
        assert!(
            !target.exists(),
            "rejected {label} must not leave a file behind: {}",
            target.display()
        );
    }
    Ok(())
}

#[test]
#[serial]
fn import_still_accepts_a_genuine_export() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    // 白名单收得紧，必须有一条回归防线证明它没误伤自家导出格式——
    // 这条测试红了就说明 dump_sql 写出了白名单没覆盖的语句。
    let source = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(source.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('p1', 'claude', 'Provider One', '{}', '{}')",
            [],
        )?;
    }
    let exported = source.export_sql_string()?;

    let target = Database::memory()?;
    target.import_sql_string(&exported)?;

    let conn = crate::database::lock_conn!(target.conn);
    let name: String = conn.query_row(
        "SELECT name FROM providers WHERE id = 'p1' AND app_type = 'claude'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(name, "Provider One");
    Ok(())
}

#[test]
#[serial]
fn import_accepts_genuine_export_without_provider_or_mcp_rows() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let source = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(source.conn);
        let counts: (i64, i64) = conn.query_row(
            "SELECT
                    (SELECT COUNT(*) FROM providers),
                    (SELECT COUNT(*) FROM mcp_servers)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(counts, (0, 0));
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('empty-export-marker', 'kept')",
            [],
        )?;
    }
    let sql = source.export_sql_string()?;

    let target = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(target.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('target-sentinel', 'claude', 'Must Be Cleared', '{}', '{}')",
            [],
        )?;
    }
    target.import_sql_string(&sql)?;

    let conn = crate::database::lock_conn!(target.conn);
    let counts: (i64, i64) = conn.query_row(
        "SELECT
                (SELECT COUNT(*) FROM providers),
                (SELECT COUNT(*) FROM mcp_servers)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(counts, (0, 0));
    let marker: String = conn.query_row(
        "SELECT value FROM settings WHERE key = 'empty-export-marker'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(marker, "kept");
    Ok(())
}

#[test]
#[serial]
fn import_rejects_header_only_sql_and_keeps_existing_database() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let target = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(target.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('sentinel', 'claude', 'Existing Provider', '{}', '{}')",
            [],
        )?;
    }

    let header_only = format!(
        "{}\nPRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;\nCOMMIT;\n",
        super::FYAGENT_SQL_EXPORT_HEADER
    );
    let error = target
        .import_sql_string(&header_only)
        .expect_err("缺少原始 schema 的文件必须被拒绝");
    assert!(
        error.to_string().contains("required CC Switch tables")
            || error.to_string().contains("CC Switch 必需表"),
        "应由原始 schema 校验拒绝，实际错误: {error}"
    );

    let conn = crate::database::lock_conn!(target.conn);
    let provider: (i64, String) = conn.query_row(
        "SELECT COUNT(*), MIN(name) FROM providers WHERE id = 'sentinel'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(provider, (1, "Existing Provider".into()));
    Ok(())
}

#[test]
#[serial]
fn sql_import_preserves_incremental_auto_vacuum() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let source = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(source.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('vacuum-provider', 'claude', 'Vacuum Provider', '{}', '{}')",
            [],
        )?;
    }
    let sql = source.export_sql_string()?;

    let target = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(target.conn);
        assert_eq!(Database::get_auto_vacuum_mode(&conn)?, 2);
    }

    target.import_sql_string(&sql)?;

    let conn = crate::database::lock_conn!(target.conn);
    assert_eq!(
        Database::get_auto_vacuum_mode(&conn)?,
        2,
        "SQL 导入不得把主库的 INCREMENTAL auto_vacuum 降级为 NONE"
    );
    Ok(())
}

#[test]
#[serial]
fn sql_file_api_round_trips_existing_export_behavior() -> Result<(), AppError> {
    let test_home = TestHomeGuard::new();
    let source = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(source.conn);
        conn.execute_batch(
                "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('file-provider', 'claude', 'File Provider', '{}', '{}');
                 INSERT INTO proxy_request_logs (
                     request_id, provider_id, app_type, model,
                     input_tokens, output_tokens, total_cost_usd,
                     latency_ms, status_code, created_at
                 ) VALUES ('file-request', 'file-provider', 'claude', 'claude-file', 5, 3, '0', 10, 200, 1);",
            )?;
    }

    let backup_path = test_home.path().join("round-trip.sql");
    source.export_sql(&backup_path)?;

    let target = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(target.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('target-sentinel', 'claude', 'Must Be Replaced', '{}', '{}')",
            [],
        )?;
    }
    target.import_sql(&backup_path)?;

    let conn = crate::database::lock_conn!(target.conn);
    let providers = conn
        .prepare("SELECT id FROM providers ORDER BY id")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(providers, vec!["file-provider"]);
    let request_exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = 'file-request')",
        [],
        |row| row.get(0),
    )?;
    assert!(request_exists, "文件 API 必须完整恢复导出数据");
    Ok(())
}

#[test]
#[serial]
fn failed_sql_import_keeps_the_existing_database_unchanged() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let target = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(target.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('sentinel', 'claude', 'Existing Provider', '{}', '{}')",
            [],
        )?;
    }

    let invalid_sql = format!(
        "{}\nBEGIN TRANSACTION;\nCREATE TABLE partial (id INTEGER);\nTHIS IS NOT SQL;\n",
        FYAGENT_SQL_EXPORT_HEADER
    );
    assert!(target.import_sql_string(&invalid_sql).is_err());

    let conn = crate::database::lock_conn!(target.conn);
    let provider: (i64, String, String) = conn.query_row(
        "SELECT COUNT(*), MIN(id), MIN(name) FROM providers",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(provider, (1, "sentinel".into(), "Existing Provider".into()));
    let partial_exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'partial')",
        [],
        |row| row.get(0),
    )?;
    assert!(!partial_exists, "失败导入的临时对象不得进入主库");
    Ok(())
}

#[test]
#[serial]
fn import_rejects_truncated_open_transaction_and_keeps_live_database() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let source = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(source.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('remote-provider', 'claude', 'Remote Provider', '{}', '{}')",
            [],
        )?;
    }
    let exported = source.export_sql_string()?;
    let truncated = exported
        .strip_suffix("COMMIT;\nPRAGMA foreign_keys=ON;\n")
        .expect("CC Switch export should end with a committed transaction");

    let target = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(target.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('live-provider', 'claude', 'Live Provider', '{}', '{}')",
            [],
        )?;
    }

    let error = target
        .import_sql_string(truncated)
        .expect_err("an export truncated before COMMIT must be rejected");
    assert!(
        error.to_string().contains("incomplete")
            || error.to_string().contains("未完成")
            || error.to_string().contains("截断"),
        "unexpected error: {error}"
    );

    let conn = crate::database::lock_conn!(target.conn);
    let providers = conn
        .prepare("SELECT id FROM providers ORDER BY id")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(providers, vec!["live-provider"]);
    Ok(())
}

#[test]
#[serial]
fn import_still_accepts_legacy_single_row_insert_exports() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    // This schema is copied from the v3.8.3 tag. Its data statements use
    // the historical one-row-per-INSERT format and omit all newer columns.
    let legacy = format!(
        "{}\nPRAGMA foreign_keys=OFF;\nPRAGMA user_version=1;\nBEGIN TRANSACTION;\n{}
             INSERT INTO providers (
                 id, app_type, name, settings_config, meta, is_current
             ) VALUES (
                 'legacy-provider', 'claude', 'Legacy Provider',
                 '{{\"anthropicApiKey\":\"sk-old\"}}', '{{}}', 1
             );
             INSERT INTO skills (key, installed, installed_at)
             VALUES ('claude:legacy-skill', 1, 1700000000);
             COMMIT;\nPRAGMA foreign_keys=ON;\n",
        FYAGENT_SQL_EXPORT_HEADER,
        crate::database::tests::V3_8_SCHEMA_V1_SQL,
    );

    let target = Database::memory()?;
    target.import_sql_string(&legacy)?;

    let conn = crate::database::lock_conn!(target.conn);
    let user_version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    assert_eq!(user_version, crate::database::SCHEMA_VERSION);
    let provider: (String, String) = conn.query_row(
        "SELECT name, settings_config FROM providers WHERE id = 'legacy-provider'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(
        provider,
        (
            "Legacy Provider".into(),
            "{\"anthropicApiKey\":\"sk-old\"}".into()
        )
    );
    let cost_multiplier: String = conn.query_row(
        "SELECT cost_multiplier FROM providers WHERE id = 'legacy-provider'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(cost_multiplier, "1.0");
    let skill_snapshot: String = conn.query_row(
        "SELECT value FROM settings WHERE key = 'skills_ssot_migration_snapshot'",
        [],
        |row| row.get(0),
    )?;
    assert!(
        skill_snapshot.contains("legacy-skill"),
        "重建 skills 表时必须保留旧数据迁移快照"
    );
    conn.execute(
            "UPDATE providers SET name='Updated Legacy Provider' WHERE id='legacy-provider' AND app_type='claude'",
            [],
        )?;
    let updated_name: String = conn.query_row(
        "SELECT name FROM providers WHERE id='legacy-provider'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(updated_name, "Updated Legacy Provider");
    let skill_triggers: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_schema WHERE type='trigger' AND name LIKE 'fde_resource_%'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(skill_triggers, 0);
    assert!(
        !Database::table_exists(&conn, "fde_resource_generations")?,
        "legacy SQL import must not revive retired customer-project storage"
    );
    Ok(())
}

#[test]
#[serial]
fn dump_sql_batches_rows_into_multi_row_inserts() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    // 每行一条 INSERT 是导入慢的根源（恢复侧逐条解析，2 万行实测 21s）。
    // 这条测试钉死批量格式：450 行必须合并成 ceil(450/200) = 3 条语句。
    // 一旦退回到逐行导出，这里立刻变红。
    let db = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(db.conn);
        for i in 0..450 {
            conn.execute(
                "INSERT INTO providers (id, app_type, name, settings_config, meta)
                     VALUES (?1, 'claude', 'p', '{}', '{}')",
                [format!("p{i}")],
            )?;
        }
    }

    let sql = db.export_sql_string()?;
    let insert_count = sql.matches("INSERT INTO \"providers\"").count();
    assert_eq!(
        insert_count, 3,
        "450 行应合并为 3 条多行 INSERT（每批 200 行），实际 {insert_count} 条"
    );

    let target = Database::memory()?;
    target.import_sql_string(&sql)?;
    let conn = crate::database::lock_conn!(target.conn);
    let row_count: i64 = conn.query_row("SELECT COUNT(*) FROM providers", [], |row| row.get(0))?;
    assert_eq!(row_count, 450, "批次边界不得漏行或重复行");
    for boundary in [0, 199, 200, 399, 400, 449] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM providers WHERE id = ?1)",
            [format!("p{boundary}")],
            |row| row.get(0),
        )?;
        assert!(exists, "批次边界行 p{boundary} 必须完整恢复");
    }
    Ok(())
}

#[test]
fn dump_sql_splits_large_rows_by_statement_bytes() -> Result<(), AppError> {
    let source = Connection::open_in_memory()?;
    source.execute(
        "CREATE TABLE large_rows (id INTEGER PRIMARY KEY, payload TEXT NOT NULL)",
        [],
    )?;

    // Each row fits below the byte cap, while any pair exceeds it.
    let payload = "x".repeat(super::super::INSERT_BATCH_MAX_BYTES / 2 + 1024);
    for id in 1..=3 {
        source.execute(
            "INSERT INTO large_rows (id, payload) VALUES (?1, ?2)",
            rusqlite::params![id, payload],
        )?;
    }

    let sql = Database::dump_sql(&source, &[])?;
    let inserts = sql
        .lines()
        .filter(|line| line.starts_with("INSERT INTO \"large_rows\""))
        .collect::<Vec<_>>();
    assert_eq!(inserts.len(), 3, "超大字段应按 SQL 字节数提前切批");
    assert!(
        inserts
            .iter()
            .all(|statement| statement.len() <= super::super::INSERT_BATCH_MAX_BYTES),
        "每条可独立容纳的 INSERT 都应保持在字节上限内"
    );

    let target = Connection::open_in_memory()?;
    target.execute_batch(&sql)?;
    let (count, min_len, max_len): (i64, i64, i64) = target.query_row(
        "SELECT COUNT(*), MIN(length(payload)), MAX(length(payload)) FROM large_rows",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(count, 3);
    assert_eq!(min_len, payload.len() as i64);
    assert_eq!(max_len, payload.len() as i64);
    Ok(())
}

#[test]
fn dump_sql_round_trips_generated_columns_and_quoted_identifiers() -> Result<(), AppError> {
    let source = Connection::open_in_memory()?;
    source.execute_batch(
        r#"
            CREATE TABLE "generated""values" (
                "a" TEXT NOT NULL,
                "computed" TEXT GENERATED ALWAYS AS ("a" || '-generated') STORED,
                "b""tail" TEXT NOT NULL
            );
            INSERT INTO "generated""values" ("a", "b""tail")
            VALUES ('source', 'ordinary-tail');
            "#,
    )?;

    let sql = Database::dump_sql(&source, &[])?;
    assert!(sql.contains("INSERT INTO \"generated\"\"values\" (\"a\", \"b\"\"tail\") VALUES"));

    let target = Connection::open_in_memory()?;
    target.execute_batch(&sql)?;
    let values: (String, String, String) = target.query_row(
        "SELECT \"a\", \"computed\", \"b\"\"tail\" FROM \"generated\"\"values\"",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(
        values,
        (
            "source".to_string(),
            "source-generated".to_string(),
            "ordinary-tail".to_string()
        )
    );
    Ok(())
}
