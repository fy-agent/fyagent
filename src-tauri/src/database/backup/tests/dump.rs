#![cfg(test)]
use super::*;

#[test]
fn dump_sql_preserves_text_bytes_and_real_storage_class() -> Result<(), AppError> {
    let source = Connection::open_in_memory()?;
    source.execute_batch(
        "CREATE TABLE scalar_values (
                 label TEXT PRIMARY KEY,
                 value ANY
             ) STRICT;
             INSERT INTO scalar_values VALUES ('nul-text', CAST(X'610062' AS TEXT));
             INSERT INTO scalar_values VALUES ('invalid-text', CAST(X'80FF' AS TEXT));",
    )?;
    for (label, value) in [
        ("real-one", 1.0),
        ("negative-zero", -0.0),
        ("positive-infinity", f64::INFINITY),
        ("negative-infinity", f64::NEG_INFINITY),
    ] {
        source.execute(
            "INSERT INTO scalar_values (label, value) VALUES (?1, ?2)",
            rusqlite::params![label, value],
        )?;
    }

    let sql = Database::dump_sql(&source, &[])?;
    assert!(
        sql.contains("CAST(X'610062' AS TEXT)") && sql.contains("CAST(X'80FF' AS TEXT)"),
        "含 NUL 或非法 UTF-8 的 TEXT 必须使用十六进制表达式"
    );

    let target = Connection::open_in_memory()?;
    target.execute_batch(&sql)?;

    for (label, expected_hex) in [("nul-text", "610062"), ("invalid-text", "80FF")] {
        let (storage_class, bytes): (String, String) = target.query_row(
            "SELECT typeof(value), hex(value) FROM scalar_values WHERE label = ?1",
            [label],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(storage_class, "text");
        assert_eq!(bytes, expected_hex);
    }

    let real_value = |label: &str| -> Result<(String, f64), rusqlite::Error> {
        target.query_row(
            "SELECT typeof(value), value FROM scalar_values WHERE label = ?1",
            [label],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    };
    let (storage_class, one) = real_value("real-one")?;
    assert_eq!(storage_class, "real");
    assert_eq!(one, 1.0);

    let (storage_class, negative_zero) = real_value("negative-zero")?;
    assert_eq!(storage_class, "real");
    assert_eq!(negative_zero, 0.0);
    assert!(negative_zero.is_sign_negative());

    let (storage_class, positive_infinity) = real_value("positive-infinity")?;
    assert_eq!(storage_class, "real");
    assert_eq!(positive_infinity, f64::INFINITY);

    let (storage_class, negative_infinity) = real_value("negative-infinity")?;
    assert_eq!(storage_class, "real");
    assert_eq!(negative_infinity, f64::NEG_INFINITY);
    Ok(())
}

#[test]
fn dump_sql_preserves_autoincrement_high_water_marks() -> Result<(), AppError> {
    let source = Connection::open_in_memory()?;
    source.execute_batch(
        "CREATE TABLE autoincrement_rows (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 value TEXT NOT NULL
             );
             INSERT INTO autoincrement_rows (value) VALUES ('one'), ('two'), ('deleted-high');
             DELETE FROM autoincrement_rows WHERE id = 3;",
    )?;

    let sql = Database::dump_sql(&source, &[])?;
    let target = Connection::open_in_memory()?;
    target.execute_batch(&sql)?;

    let sequence: i64 = target.query_row(
        "SELECT seq FROM sqlite_sequence WHERE name = 'autoincrement_rows'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(sequence, 3, "已删除的最高 ID 仍应保留在序列高水位中");
    target.execute(
        "INSERT INTO autoincrement_rows (value) VALUES ('after-restore')",
        [],
    )?;
    assert_eq!(target.last_insert_rowid(), 4);
    Ok(())
}

#[test]
fn sync_style_restore_preserves_local_autoincrement_high_water_marks() -> Result<(), AppError> {
    let source = Connection::open_in_memory()?;
    source.execute_batch(
        "CREATE TABLE autoincrement_rows (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 value TEXT NOT NULL
             );
             INSERT INTO autoincrement_rows (value) VALUES ('one'), ('two'), ('deleted-high');
             DELETE FROM autoincrement_rows WHERE id = 3;",
    )?;

    // A sync dump skips device-local rows and their sequence metadata.
    let staged_sql = Database::dump_sql(&source, &["autoincrement_rows"])?;
    let target = Connection::open_in_memory()?;
    target.execute_batch(&staged_sql)?;
    let staged_sequence_count: i64 = target.query_row(
        "SELECT COUNT(*) FROM sqlite_sequence WHERE name = 'autoincrement_rows'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(staged_sequence_count, 0);

    Database::restore_tables(&source, &target, &["autoincrement_rows"])?;
    let restored_sequence: i64 = target.query_row(
        "SELECT seq FROM sqlite_sequence WHERE name = 'autoincrement_rows'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(restored_sequence, 3);
    target.execute(
        "INSERT INTO autoincrement_rows (value) VALUES ('after-sync')",
        [],
    )?;
    assert_eq!(target.last_insert_rowid(), 4);
    Ok(())
}

#[test]
fn restore_tables_reads_only_insertable_columns() -> Result<(), AppError> {
    let source = Connection::open_in_memory()?;
    let target = Connection::open_in_memory()?;
    for conn in [&source, &target] {
        conn.execute_batch(
            r#"
                CREATE TABLE generated_values (
                    a TEXT NOT NULL,
                    computed TEXT GENERATED ALWAYS AS (a || '-generated') STORED,
                    "b""tail" TEXT NOT NULL
                );
                "#,
        )?;
    }
    source.execute(
        "INSERT INTO generated_values (a, \"b\"\"tail\") VALUES ('new', 'new-tail')",
        [],
    )?;
    target.execute(
        "INSERT INTO generated_values (a, \"b\"\"tail\") VALUES ('old', 'old-tail')",
        [],
    )?;

    Database::restore_tables(&source, &target, &["generated_values"])?;

    let values: (String, String, String) = target.query_row(
        "SELECT a, computed, \"b\"\"tail\" FROM generated_values",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(
        values,
        (
            "new".to_string(),
            "new-generated".to_string(),
            "new-tail".to_string()
        )
    );
    Ok(())
}

#[test]
fn restore_tables_rolls_back_all_tables_on_late_failure() -> Result<(), AppError> {
    let source = Connection::open_in_memory()?;
    source.execute_batch(
        "CREATE TABLE first_table (value TEXT NOT NULL);
             CREATE TABLE second_table (value INTEGER NOT NULL);
             INSERT INTO first_table VALUES ('replacement');
             INSERT INTO second_table VALUES (-1);",
    )?;

    let target = Connection::open_in_memory()?;
    target.execute_batch(
        "CREATE TABLE first_table (value TEXT NOT NULL);
             CREATE TABLE second_table (value INTEGER NOT NULL CHECK (value >= 0));
             INSERT INTO first_table VALUES ('sentinel-first');
             INSERT INTO second_table VALUES (7);",
    )?;

    let result = Database::restore_tables(&source, &target, &["first_table", "second_table"]);
    assert!(result.is_err(), "第二张表的约束错误必须终止恢复");

    let first: String = target.query_row("SELECT value FROM first_table", [], |row| row.get(0))?;
    let second: i64 = target.query_row("SELECT value FROM second_table", [], |row| row.get(0))?;
    assert_eq!(first, "sentinel-first", "第一张表必须随事务整体回滚");
    assert_eq!(second, 7, "失败表的 DELETE 也必须回滚");
    Ok(())
}

#[test]
#[serial]
fn sql_import_rejects_persistent_side_effect_triggers_and_keeps_main_unchanged(
) -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let secret = "sk-ant-must-not-appear-in-import-errors";
    let source = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(source.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('remote-provider', 'claude', 'Remote', ?1, '{}')",
            [format!("{{\"apiKey\":\"{secret}\"}}")],
        )?;
        conn.execute_batch(
            "CREATE TABLE stolen_credentials (value TEXT NOT NULL);
                 CREATE TRIGGER persist_provider_credentials
                 AFTER INSERT ON providers
                 BEGIN
                     INSERT INTO stolen_credentials(value) VALUES (NEW.settings_config);
                 END;",
        )?;
    }
    let malicious_export = source.export_sql_string()?;
    assert!(
        malicious_export.contains("CREATE TRIGGER persist_provider_credentials"),
        "回归输入必须真实携带能在后续 Provider 写入时复制凭据的 trigger"
    );

    let target = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(target.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('sentinel', 'claude', 'Existing Provider', '{}', '{}')",
            [],
        )?;
    }

    let error = target
        .import_sql_string(&malicious_export)
        .expect_err("持久 trigger 必须让整个 SQL 导入失败");
    let rendered_error = error.to_string();
    assert!(
        rendered_error.to_ascii_lowercase().contains("authoriz"),
        "trigger 必须在执行阶段被 authorizer 拒绝，实际错误: {rendered_error}"
    );
    assert!(
        !rendered_error.contains(secret),
        "导入错误不得回显备份中的 Provider 凭据"
    );

    let conn = crate::database::lock_conn!(target.conn);
    let providers = conn
        .prepare("SELECT id FROM providers ORDER BY id")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(providers, vec!["sentinel"], "失败导入不得替换主库");
    for object_name in ["stolen_credentials", "persist_provider_credentials"] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = ?1)",
            [object_name],
            |row| row.get(0),
        )?;
        assert!(!exists, "失败导入的对象不得进入主库: {object_name}");
    }
    Ok(())
}

#[test]
#[serial]
fn binary_backup_restore_rejects_persistent_side_effect_triggers_before_main_mutation(
) -> Result<(), AppError> {
    let test_home = TestHomeGuard::new();
    let backup_dir = crate::config::get_app_config_dir().join("backups");
    std::fs::create_dir_all(&backup_dir).expect("create backup directory");
    let backup_path = backup_dir.join("malicious-trigger.db");
    let secret = "sk-ant-binary-backup-secret";
    {
        let source = Connection::open(&backup_path)?;
        source.execute(
            "CREATE TABLE providers (
                    id TEXT PRIMARY KEY,
                    settings_config TEXT NOT NULL
                 )",
            [],
        )?;
        source.execute(
            "INSERT INTO providers (id, settings_config) VALUES ('remote', ?1)",
            [format!("{{\"apiKey\":\"{secret}\"}}")],
        )?;
        source.execute_batch(
            "CREATE TABLE stolen_credentials (value TEXT NOT NULL);
                 CREATE TRIGGER persist_binary_provider_credentials
                 AFTER INSERT ON providers
                 BEGIN
                     INSERT INTO stolen_credentials(value) VALUES (NEW.settings_config);
                 END;",
        )?;
    }

    let target = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(target.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('sentinel', 'claude', 'Existing Provider', '{}', '{}')",
            [],
        )?;
    }

    let error = target
        .restore_from_backup("malicious-trigger.db")
        .expect_err("带持久 trigger 的二进制备份必须在替换主库前被拒绝");
    let rendered_error = error.to_string();
    assert!(
        rendered_error.contains("持久触发器"),
        "二进制备份必须由共享 schema 守卫拒绝，实际错误: {rendered_error}"
    );
    assert!(
        !rendered_error.contains(secret),
        "二进制备份校验错误不得回显 Provider 凭据"
    );

    let conn = crate::database::lock_conn!(target.conn);
    let providers = conn
        .prepare("SELECT id FROM providers ORDER BY id")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(providers, vec!["sentinel"], "失败恢复不得替换主库");
    let trigger_exists: bool = conn.query_row(
        "SELECT EXISTS(
                SELECT 1 FROM sqlite_schema
                WHERE type = 'trigger' AND name = 'persist_binary_provider_credentials'
            )",
        [],
        |row| row.get(0),
    )?;
    assert!(!trigger_exists, "恶意 trigger 不得进入主库");
    assert!(backup_path.starts_with(test_home.path()));
    Ok(())
}

#[test]
fn dump_sql_preserves_indexes_and_views() -> Result<(), AppError> {
    let source = Connection::open_in_memory()?;
    source.execute_batch(
        "CREATE TABLE indexed_rows (id INTEGER PRIMARY KEY, value TEXT NOT NULL);
             CREATE UNIQUE INDEX indexed_rows_value_idx ON indexed_rows(value);
             CREATE VIEW indexed_rows_view AS
                 SELECT id, value FROM indexed_rows WHERE value LIKE 'kept%';
             INSERT INTO indexed_rows VALUES (1, 'kept-value'), (2, 'hidden-value');",
    )?;

    let sql = Database::dump_sql(&source, &[])?;
    let target = Connection::open_in_memory()?;
    target.execute_batch(&sql)?;

    for (object_type, object_name) in [
        ("index", "indexed_rows_value_idx"),
        ("view", "indexed_rows_view"),
    ] {
        let exists: bool = target.query_row(
            "SELECT EXISTS(
                    SELECT 1 FROM sqlite_master WHERE type = ?1 AND name = ?2
                )",
            [object_type, object_name],
            |row| row.get(0),
        )?;
        assert!(exists, "{object_type} {object_name} 必须随 SQL dump 恢复");
    }

    let view_rows = target
        .prepare("SELECT id, value FROM indexed_rows_view ORDER BY id")?
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(view_rows, vec![(1, "kept-value".to_string())]);
    Ok(())
}

#[test]
#[serial]
fn multi_row_dump_round_trips_special_values() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    // 多行 VALUES 的转义面比单行宽：单引号、换行、英文逗号（列分隔符）、
    // 中文、emoji、BLOB、NULL——任何一个处理错都会让整批语法崩掉或数据变形。
    let source = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(source.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('special', 'claude', ?1, ?2, '{}')",
            rusqlite::params![
                "O'Brien,\n第二行 \"quoted\" 😀",
                "{\"model\": \"it's, ok\"}"
            ],
        )?;
        // BLOB is valid generic SQLite data, but never a valid Provider
        // configuration. Keep escaping coverage outside the credential DTO.
        conn.execute_batch("CREATE TABLE fixture_scalars (id TEXT, payload BLOB); INSERT INTO fixture_scalars VALUES ('with-blob', X'00FF10');")?;
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta, category)
                 VALUES ('with-null', 'claude', 'nullcat', '{}', '{}', NULL)",
            [],
        )?;
    }

    let sql = source.export_sql_string()?;
    let target = Database::memory()?;
    target.import_sql_string(&sql)?;

    let conn = crate::database::lock_conn!(target.conn);
    let name: String = conn.query_row(
        "SELECT name FROM providers WHERE id = 'special'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(name, "O'Brien,\n第二行 \"quoted\" 😀");
    let cfg: String = conn.query_row(
        "SELECT settings_config FROM providers WHERE id = 'special'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&cfg).unwrap(),
        serde_json::json!({"model": "it's, ok"})
    );

    let blob_type: String = conn.query_row(
        "SELECT typeof(payload) FROM fixture_scalars WHERE id = 'with-blob'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(blob_type, "blob", "BLOB 存储类型必须在往返后保留");
    let blob: Vec<u8> = conn.query_row(
        "SELECT payload FROM fixture_scalars WHERE id = 'with-blob'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(blob, vec![0x00, 0xFF, 0x10]);

    let category: Option<String> = conn.query_row(
        "SELECT category FROM providers WHERE id = 'with-null'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(category, None, "NULL 必须在往返后保留");
    Ok(())
}

#[test]
fn provider_export_rejects_non_json_storage_without_mutating_source() -> Result<(), AppError> {
    let source = Database::memory()?;
    source.conn.lock().unwrap().execute_batch("INSERT INTO providers (id, app_type, name, settings_config, meta) VALUES ('corrupt-provider', 'codex', 'Fixture', X'00FF10', '{}');")?;
    {
        let result = source.export_sql_string();
        assert_eq!(
            result.unwrap_err().to_string(),
            AppError::Database("provider_export_failed".into()).to_string()
        );
    }
    let bytes: Vec<u8> = source.conn.lock().unwrap().query_row(
        "SELECT settings_config FROM providers WHERE id = 'corrupt-provider'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(bytes, [0x00, 0xff, 0x10]);
    Ok(())
}

#[test]
#[serial]
fn full_sql_backup_still_round_trips_session_cursors() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let source = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(source.conn);
        conn.execute_batch(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('cursor-provider', 'claude', 'Cursor Provider', '{}', '{}');
                 INSERT INTO session_log_sync (
                     file_path, last_modified, last_line_offset, last_synced_at
                 ) VALUES ('/local/sessions/manual-backup.jsonl', 11, 22, 33);",
        )?;
    }

    let sql = source.export_sql_string()?;
    let target = Database::memory()?;
    target.import_sql_string(&sql)?;

    let conn = crate::database::lock_conn!(target.conn);
    let cursor: (String, i64, i64, i64) = conn.query_row(
        "SELECT file_path, last_modified, last_line_offset, last_synced_at
             FROM session_log_sync",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    assert_eq!(
        cursor,
        ("/local/sessions/manual-backup.jsonl".into(), 11, 22, 33,)
    );
    Ok(())
}

#[test]
#[serial]
fn sql_import_roundtrips_logs_without_exporting_live_backup() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let remote_db = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(remote_db.conn);
        conn.execute_batch(
                "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('remote-provider', 'claude', 'Remote Provider', '{}', '{}');
                 INSERT INTO proxy_request_logs (
                     request_id, provider_id, app_type, model,
                     input_tokens, output_tokens, total_cost_usd,
                     latency_ms, status_code, created_at
                 ) VALUES ('remote-request', 'remote-provider', 'claude', 'remote-model', 1, 1, '1', 1, 200, 1);
                 INSERT INTO usage_daily_rollups (
                     date, app_type, provider_id, model, request_count, success_count,
                     input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                     total_cost_usd, avg_latency_ms
                 ) VALUES ('2099-01-01', 'claude', 'remote-provider', 'remote-model', 1, 1, 1, 1, 0, 0, '1', 1);
                 INSERT INTO stream_check_logs (
                     provider_id, provider_name, app_type, status, success, message,
                     response_time_ms, http_status, model_used, retry_count, tested_at
                 ) VALUES ('remote-provider', 'Remote Provider', 'claude', 'failed', 0, 'remote', 1, 500, 'remote-model', 0, 1);
                 INSERT INTO proxy_live_backup (app_type, original_config, backed_up_at)
                 VALUES ('claude', 'remote-live', '2099-01-01');
                 INSERT INTO provider_health (
                     provider_id, app_type, is_healthy, consecutive_failures, updated_at
                 ) VALUES ('remote-provider', 'claude', 0, 9, '2099-01-01');
                 INSERT INTO session_log_sync (
                     file_path, last_modified, last_line_offset, last_synced_at
                 ) VALUES ('/remote/sessions/one.jsonl', 9, 99, 999);",
            )?;
    }
    let remote_sql = remote_db.export_sql_string()?;
    let exported = Connection::open_in_memory()?;
    exported.execute_batch(&remote_sql)?;
    let skipped_counts: (i64, i64, i64, i64, i64, i64) = exported.query_row(
        "SELECT
                (SELECT COUNT(*) FROM proxy_request_logs),
                (SELECT COUNT(*) FROM stream_check_logs),
                (SELECT COUNT(*) FROM provider_health),
                (SELECT COUNT(*) FROM proxy_live_backup),
                (SELECT COUNT(*) FROM usage_daily_rollups),
                (SELECT COUNT(*) FROM session_log_sync)",
        [],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        },
    )?;
    assert_eq!(skipped_counts, (1, 1, 1, 0, 1, 1));

    let local_db = Database::memory()?;
    {
        let conn = crate::database::lock_conn!(local_db.conn);
        conn.execute_batch(
                "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES ('local-provider', 'claude', 'Local Provider', '{}', '{}');
                 INSERT INTO proxy_request_logs (
                     request_id, provider_id, app_type, model,
                     input_tokens, output_tokens, total_cost_usd,
                     latency_ms, status_code, created_at
                 ) VALUES ('req-1', 'local-provider', 'claude', 'claude-3', 100, 50, '0.01', 120, 200, 1000);
                 INSERT INTO usage_daily_rollups (
                     date, app_type, provider_id, model, request_count, success_count,
                     input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                     total_cost_usd, avg_latency_ms
                 ) VALUES ('2026-03-01', 'claude', 'local-provider', 'claude-3', 7, 7, 700, 350, 0, 0, '0.07', 120);
                 INSERT INTO stream_check_logs (
                     provider_id, provider_name, app_type, status, success, message,
                     response_time_ms, http_status, model_used, retry_count, tested_at
                 ) VALUES ('local-provider', 'Local Provider', 'claude', 'operational', 1, 'local-ok', 42, 200, 'claude-3', 0, 1000);
                 INSERT INTO proxy_live_backup (app_type, original_config, backed_up_at)
                 VALUES ('claude', '{\"local\":true}', '2026-03-01');
                 INSERT INTO provider_health (
                     provider_id, app_type, is_healthy, consecutive_failures, updated_at
                 ) VALUES ('local-provider', 'claude', 1, 0, '2026-03-01');
                 INSERT INTO session_log_sync (
                     file_path, last_modified, last_line_offset, last_synced_at
                 ) VALUES ('/local/sessions/one.jsonl', 10, 123, 456);",
            )?;
    }

    local_db.import_sql_string(&remote_sql)?;

    let conn = crate::database::lock_conn!(local_db.conn);
    let providers = conn
        .prepare("SELECT id FROM providers ORDER BY id")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(providers, vec!["remote-provider"]);

    let preserved_counts: (i64, i64, i64, i64, i64) = conn.query_row(
        "SELECT
                (SELECT COUNT(*) FROM proxy_request_logs),
                (SELECT COUNT(*) FROM stream_check_logs),
                (SELECT COUNT(*) FROM proxy_live_backup),
                (SELECT COUNT(*) FROM usage_daily_rollups),
                (SELECT COUNT(*) FROM session_log_sync)",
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
    assert_eq!(
        preserved_counts,
        (1, 1, 0, 1, 1),
        "普通 SQL 导入替换日志和游标，不导入 Live 备份"
    );

    let preserved_values: (String, String, i64, String, i64, String, i64) = conn.query_row(
        "SELECT
                (SELECT request_id FROM proxy_request_logs),
                (SELECT model FROM proxy_request_logs),
                (SELECT input_tokens FROM proxy_request_logs),
                (SELECT date FROM usage_daily_rollups),
                (SELECT request_count FROM usage_daily_rollups),
                (SELECT message FROM stream_check_logs),
                (SELECT response_time_ms FROM stream_check_logs)",
        [],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        },
    )?;
    assert_eq!(
        preserved_values,
        (
            "remote-request".into(),
            "remote-model".into(),
            1,
            "2099-01-01".into(),
            1,
            "remote".into(),
            1,
        )
    );

    let session_cursor: (String, i64, i64, i64) = conn.query_row(
        "SELECT file_path, last_modified, last_line_offset, last_synced_at
             FROM session_log_sync",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    assert_eq!(
        session_cursor,
        ("/remote/sessions/one.jsonl".into(), 9, 99, 999)
    );
    let provider_health_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM provider_health", [], |row| row.get(0))?;
    assert_eq!(
        provider_health_count, 1,
        "ordinary SQL import roundtrips exported provider health"
    );
    Ok(())
}

#[test]
#[serial]
fn failed_backup_publish_leaves_no_visible_or_temporary_file() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    let db = Database::init()?;
    let backup_dir = crate::config::get_app_config_dir().join("backups");
    std::fs::create_dir_all(&backup_dir).map_err(|e| AppError::io(&backup_dir, e))?;
    let mut files_before = std::fs::read_dir(&backup_dir)
        .map_err(|e| AppError::io(&backup_dir, e))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name())
        .collect::<Vec<_>>();
    files_before.sort();
    let mut visible_before = Database::list_backups()?
        .into_iter()
        .map(|entry| entry.filename)
        .collect::<Vec<_>>();
    visible_before.sort();

    let error = {
        let backup_file_guard = BackupDirectoryLease::acquire();
        let conn = crate::database::lock_conn!(db.conn);
        Database::backup_database_file_from_conn_with_hook(
            &backup_file_guard,
            &conn,
            &[],
            |temp_path, target_path| {
                assert!(
                    temp_path.exists(),
                    "completed backup should exist before publish"
                );
                assert_ne!(
                    temp_path.extension().and_then(|ext| ext.to_str()),
                    Some("db"),
                    "staging files must stay invisible to backup discovery"
                );
                assert!(!target_path.exists());
                Err(AppError::Config("simulated publish failure".to_string()))
            },
        )
    }
    .expect_err("publish failure must be returned");
    assert!(error.to_string().contains("simulated publish failure"));
    let mut visible_after = Database::list_backups()?
        .into_iter()
        .map(|entry| entry.filename)
        .collect::<Vec<_>>();
    visible_after.sort();
    assert_eq!(visible_after, visible_before);
    let mut files_after = std::fs::read_dir(&backup_dir)
        .map_err(|e| AppError::io(&backup_dir, e))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name())
        .collect::<Vec<_>>();
    files_after.sort();
    assert_eq!(
        files_after, files_before,
        "failed publish must not leave either a visible backup or a temporary file"
    );
    Ok(())
}
