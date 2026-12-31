#![cfg(test)]
use super::*;

#[test]
#[serial]
fn sql_never_reinstates_foreign_write_authority_or_displaces_local_receipts() -> Result<(), AppError>
{
    let _test_home = TestHomeGuard::new();
    fn insert_ledger(db: &Database, suffix: &str) -> Result<(), AppError> {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES (?1, 'codex', 'SQL Fixture', '{}', '{}')",
            [format!("provider-{suffix}")],
        )?;
        conn.execute(
            "INSERT INTO change_plans (
                    plan_id, operation, target_provider_id, target_provider_name,
                    plan_digest, baseline_digest, target_definition_digest,
                    live_baseline_digest, target_projection_digest, contract_digest,
                    secret_capability, created_at, expires_at, status, consumed_at
                 ) VALUES (?1, 'codex_provider_switch', 'target', 'Target',
                    'plan-digest', 'baseline-digest', 'definition-digest',
                    'live-digest', 'projection-digest', 'fyagent-change-plan/v1',
                    'no_new_credential_material', 1, 2, 'consumed', 1)",
            [format!("plan-{suffix}")],
        )?;
        conn.execute(
            "INSERT INTO change_jobs (
                    job_id, plan_id, target_provider_id, revision, event_seq, status,
                    result_code, steps_json, resources_json, restart_requirement,
                    usage_evidence, recovery_state, live_config_changed, created_at, updated_at
                 ) VALUES (?1, ?2, 'target', 1, 1, 'running', 'running', '[]', '[]',
                    'unknown', 'not_observed', 'recovery_required', 0, 1, 1)",
            rusqlite::params![format!("job-{suffix}"), format!("plan-{suffix}")],
        )?;
        conn.execute(
            "INSERT INTO change_job_events
                    (job_id, event_seq, phase, reason_code, created_at)
                 VALUES (?1, 1, 'precheck', 'planned', 1)",
            [format!("job-{suffix}")],
        )?;
        Ok(())
    }

    let remote = Database::memory()?;
    insert_ledger(&remote, "remote")?;
    let sql = remote.export_sql_string()?;
    let exported = Connection::open_in_memory()?;
    exported.execute_batch(&sql)?;
    let exported_counts: (i64, i64, i64) = exported.query_row(
        "SELECT
                (SELECT COUNT(*) FROM change_plans),
                (SELECT COUNT(*) FROM change_jobs),
                (SELECT COUNT(*) FROM change_job_events)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(exported_counts, (0, 0, 0));
    // Old exports can still carry ledger rows. The authority boundary
    // must be enforced on import regardless of the exporting version.
    let sql = {
        let conn = crate::database::lock_conn!(remote.conn);
        Database::dump_sql(&conn, &[])?
    };

    let local = Database::memory()?;
    insert_ledger(&local, "local")?;
    {
        let conn = crate::database::lock_conn!(local.conn);
        conn.execute("INSERT INTO change_plans SELECT 'unused',operation,target_provider_id,target_provider_name,
                plan_digest,baseline_digest,db_baseline_provider_id,device_baseline_provider_id,
                target_definition_digest,live_baseline_digest,target_projection_digest,contract_digest,
                secret_capability,created_at,expires_at,'ready',NULL FROM change_plans LIMIT 1",[])?;
    }
    local.import_sql_string(&sql)?;
    let conn = crate::database::lock_conn!(local.conn);
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM change_plans", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    let preserved: (String, String, String) = conn.query_row(
        "SELECT
                (SELECT plan_id FROM change_plans),
                (SELECT job_id FROM change_jobs),
                (SELECT job_id FROM change_job_events)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(
        preserved,
        ("plan-local".into(), "job-local".into(), "job-local".into())
    );
    Ok(())
}

#[test]
fn dump_sql_omits_retired_customer_project_tables() -> Result<(), AppError> {
    let source = Connection::open_in_memory()?;
    Database::create_tables_on_conn(&source)?;
    source.execute_batch(
            "CREATE TABLE fde_customers (customer_id TEXT PRIMARY KEY, name TEXT NOT NULL, revision INTEGER NOT NULL, archived INTEGER NOT NULL);
             INSERT INTO fde_customers VALUES ('customer','local',0,0);",
        )?;
    let sql = Database::dump_sql(&source, &[])?;
    assert!(!sql.contains("fde_customers"));
    assert!(!sql.contains("INSERT INTO fde_customers"));
    Ok(())
}

#[test]
#[serial]
fn sql_excludes_login_rows_and_preserves_local_metadata_on_restore() -> Result<(), AppError> {
    let _test_home = TestHomeGuard::new();
    fn insert_managed_auth(db: &Database, suffix: &str) -> Result<(), AppError> {
        let conn = crate::database::lock_conn!(db.conn);
        conn.execute(
            "INSERT INTO providers (id, app_type, name, settings_config, meta)
                 VALUES (?1, 'codex', 'SQL Fixture', '{}', '{}')",
            [format!("provider-{suffix}")],
        )?;
        let identity_id = format!("ma1:{suffix:0<32}");
        let credential_id = format!("mcred1:{suffix:0<32}");
        conn.execute(
            "INSERT INTO managed_auth_identities (
                    identity_id, provider, provider_subject, provider_tenant,
                    login, display_name, avatar_url, created_at, updated_at
                 ) VALUES (?1, 'openai', ?2, '', 'person@example.com', NULL, NULL, 1, 1)",
            rusqlite::params![identity_id, format!("subject-{suffix}")],
        )?;
        conn.execute(
            "INSERT INTO managed_auth_credentials (
                    credential_id, identity_id, provider, purpose, consumer,
                    legacy_account_id, secret_ref, secret_version, refresh_owner,
                    generation, access_expires_at, status, authenticated_at,
                    refreshed_at, migration_id, created_at, updated_at
                 ) VALUES (?1, ?2, 'openai', 'proxy_upstream', 'fyagent_proxy',
                    ?3, 'sec_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
                    'sv_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', 'fyagent', 1, NULL,
                    'ready', 1, NULL, 'legacy-codex-oauth-v2', 1, 1)",
            rusqlite::params![credential_id, identity_id, format!("legacy-{suffix}")],
        )?;
        conn.execute(
            "INSERT INTO managed_auth_defaults (
                    provider, purpose, consumer, credential_id, updated_at
                 ) VALUES ('openai', 'proxy_upstream', 'fyagent_proxy', ?1, 1)",
            rusqlite::params![credential_id],
        )?;
        conn.execute(
            "INSERT INTO managed_auth_migrations (
                    migration_id, source_kind, source_hash, status, reason_code,
                    backup_name, created_at, updated_at, completed_at
                 ) VALUES (?1, 'codex_oauth_v2', 'abc', 'completed', NULL, NULL, 1, 1, 1)",
            rusqlite::params![format!("migration-{suffix}")],
        )?;
        Ok(())
    }

    let remote = Database::memory()?;
    insert_managed_auth(&remote, "remote")?;
    let sql = remote.export_sql_string()?;
    assert!(
        !sql.to_ascii_lowercase().contains("access_token"),
        "SQL export must not invent token columns"
    );
    let exported = Connection::open_in_memory()?;
    exported.execute_batch(&sql)?;
    let exported_counts: (i64, i64, i64) = exported.query_row(
        "SELECT
                (SELECT COUNT(*) FROM managed_auth_identities),
                (SELECT COUNT(*) FROM managed_auth_credentials),
                (SELECT COUNT(*) FROM managed_auth_migrations)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(exported_counts, (0, 0, 0));
    assert!(!sql.contains("legacy-remote"));
    assert!(!sql.contains("person@example.com"));

    let local = Database::memory()?;
    insert_managed_auth(&local, "local")?;
    local.import_sql_string(&sql)?;
    let conn = crate::database::lock_conn!(local.conn);
    let preserved: (String, String) = conn.query_row(
        "SELECT
                (SELECT login FROM managed_auth_identities),
                (SELECT legacy_account_id FROM managed_auth_credentials)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(
        preserved,
        ("person@example.com".into(), "legacy-local".into())
    );
    Ok(())
}

/// 性能基准（不是回归测试）：用接近重度代理用户的行数测量
/// Measure ordinary SQL export and import on a populated local database.
///
/// 手动运行：`cargo test --lib perf_backup -- --ignored --nocapture`
#[test]
#[ignore = "perf harness, run explicitly"]
#[serial]
fn perf_backup_export_import_paths() -> Result<(), AppError> {
    use std::time::Instant;

    const LOG_ROWS: usize = 20_000;
    const STREAM_ROWS: usize = 5_000;
    const ROLLUP_ROWS: usize = 1_000;

    let _test_home = TestHomeGuard::new();

    fn populate(
        db: &Database,
        log_rows: usize,
        stream_rows: usize,
        rollup_rows: usize,
    ) -> Result<(), AppError> {
        let mut conn = crate::database::lock_conn!(db.conn);
        let tx = conn.transaction()?;
        for i in 0..50 {
            tx.execute(
                "INSERT INTO providers (id, app_type, name, settings_config, meta)
                     VALUES (?1, 'claude', ?2, '{}', '{}')",
                rusqlite::params![format!("p{i}"), format!("Provider {i}")],
            )?;
        }
        for i in 0..log_rows {
            tx.execute(
                "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at
                    ) VALUES (?1, 'p1', 'claude', 'claude-3', 100, 50, '0.01', 120, 200, 1000)",
                [format!("req-{i}")],
            )?;
        }
        for i in 0..stream_rows {
            tx.execute(
                    "INSERT INTO stream_check_logs (
                        provider_id, provider_name, app_type, status, success, message,
                        response_time_ms, http_status, model_used, retry_count, tested_at
                    ) VALUES ('p1', 'Provider 1', 'claude', 'operational', 1, 'ok', 42, 200, 'claude-3', 0, ?1)",
                    [1000i64 + i as i64],
                )?;
        }
        for i in 0..rollup_rows {
            // (date, app_type, provider_id, model, request_model, pricing_model)
            // 上有 UNIQUE 约束，日期必须逐行唯一。
            let date = format!(
                "{:04}-{:02}-{:02}",
                2025 + i / 336,
                i / 28 % 12 + 1,
                i % 28 + 1
            );
            tx.execute(
                "INSERT INTO usage_daily_rollups (
                        date, app_type, provider_id, model, request_count, success_count,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        total_cost_usd, avg_latency_ms
                    ) VALUES (?1, 'claude', 'p1', 'claude-3', 7, 7, 700, 350, 0, 0, '0.07', 120)",
                [date],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    let source = Database::memory()?;
    populate(&source, LOG_ROWS, STREAM_ROWS, ROLLUP_ROWS)?;

    let t = Instant::now();
    let full_sql = source.export_sql_string()?;
    println!(
        "export_sql_string (full): {:?}, {} bytes",
        t.elapsed(),
        full_sql.len()
    );

    let t = Instant::now();
    let import_target = Database::memory()?;
    import_target.import_sql_string(&full_sql)?;
    println!("import_sql_string (local file path): {:?}", t.elapsed());
    {
        let conn = crate::database::lock_conn!(import_target.conn);
        let counts: (i64, i64, i64, i64) = conn.query_row(
            "SELECT
                    (SELECT COUNT(*) FROM providers),
                    (SELECT COUNT(*) FROM proxy_request_logs),
                    (SELECT COUNT(*) FROM stream_check_logs),
                    (SELECT COUNT(*) FROM usage_daily_rollups)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        assert_eq!(
            counts,
            (50, LOG_ROWS as i64, STREAM_ROWS as i64, ROLLUP_ROWS as i64)
        );
    }

    let portable_sql = source.export_sql_string()?;
    println!("portable SQL payload: {} bytes", portable_sql.len());

    // Exercise ordinary SQL replacement with an already populated target.
    let local = Database::memory()?;
    populate(&local, LOG_ROWS, STREAM_ROWS, ROLLUP_ROWS)?;
    let t = Instant::now();
    local.import_sql_string(&portable_sql)?;
    println!(
        "import_sql_string ({} imported log rows): {:?}",
        LOG_ROWS + STREAM_ROWS + ROLLUP_ROWS,
        t.elapsed()
    );
    {
        let conn = crate::database::lock_conn!(local.conn);
        let counts: (i64, i64, i64) = conn.query_row(
            "SELECT
                    (SELECT COUNT(*) FROM proxy_request_logs),
                    (SELECT COUNT(*) FROM stream_check_logs),
                    (SELECT COUNT(*) FROM usage_daily_rollups)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(
            counts,
            (LOG_ROWS as i64, STREAM_ROWS as i64, ROLLUP_ROWS as i64)
        );
    }
    Ok(())
}

/// 分阶段拆解 import_sql_string 的耗时，定位慢在哪一步。
///
/// 手动运行：`cargo test --lib perf_import_phases -- --ignored --nocapture`
#[test]
#[ignore = "perf diagnostic, run explicitly"]
fn perf_import_phases() -> Result<(), AppError> {
    use rusqlite::Connection;
    use std::time::Instant;
    use tempfile::NamedTempFile;

    const LOG_ROWS: usize = 20_000;

    let source = Database::memory()?;
    {
        let mut conn = crate::database::lock_conn!(source.conn);
        let tx = conn.transaction()?;
        for i in 0..50 {
            tx.execute(
                "INSERT INTO providers (id, app_type, name, settings_config, meta)
                     VALUES (?1, 'claude', ?2, '{}', '{}')",
                rusqlite::params![format!("p{i}"), format!("Provider {i}")],
            )?;
        }
        for i in 0..LOG_ROWS {
            tx.execute(
                "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at
                    ) VALUES (?1, 'p1', 'claude', 'claude-3', 100, 50, '0.01', 120, 200, 1000)",
                [format!("req-{i}")],
            )?;
        }
        tx.commit()?;
    }
    let sql = source.export_sql_string()?;
    println!("payload: {} bytes, {LOG_ROWS} log rows", sql.len());

    let temp_file = NamedTempFile::new().expect("temp file");
    let temp_conn = Connection::open(temp_file.path()).expect("open temp conn");

    let t = Instant::now();
    temp_conn
        .execute_batch(&sql)
        .expect("execute_batch should succeed");
    println!("phase execute_batch: {:?}", t.elapsed());

    let t = Instant::now();
    Database::create_tables_on_conn(&temp_conn)?;
    Database::apply_schema_migrations_on_conn(&temp_conn)?;
    println!("phase schema+migrations: {:?}", t.elapsed());

    let t = Instant::now();
    let target = Database::memory()?;
    {
        let mut main_conn = crate::database::lock_conn!(target.conn);
        let backup =
            rusqlite::backup::Backup::new(&temp_conn, &mut main_conn).expect("backup init");
        backup.step(-1).expect("backup step");
    }
    println!("phase backup-to-main: {:?}", t.elapsed());

    // 对照组：同样的语句但临时库关掉 journal / synchronous。
    let temp_file2 = NamedTempFile::new().expect("temp file 2");
    let temp_conn2 = Connection::open(temp_file2.path()).expect("open temp conn 2");
    temp_conn2
        .execute_batch("PRAGMA journal_mode=MEMORY; PRAGMA synchronous=OFF;")
        .expect("pragmas");
    let t = Instant::now();
    temp_conn2
        .execute_batch(&sql)
        .expect("execute_batch should succeed");
    println!(
        "phase execute_batch (journal=MEMORY, sync=OFF): {:?}",
        t.elapsed()
    );

    // 对照组 B：同一份脚本跑在内存库上，区分“纯 CPU/解析”还是“文件 I/O”。
    let mem_conn = Connection::open_in_memory().expect("open mem conn");
    let t = Instant::now();
    mem_conn
        .execute_batch(&sql)
        .expect("execute_batch mem should succeed");
    println!("phase execute_batch (in-memory): {:?}", t.elapsed());

    // 对照组 C：同样的数据改成多行 VALUES（每 200 行一条 INSERT），
    // 验证“每行一条语句”的解析开销占比。
    let mut batched = String::from("PRAGMA foreign_keys=OFF;\nBEGIN TRANSACTION;\n");
    batched.push_str(
        "CREATE TABLE bench_logs (
                request_id TEXT, provider_id TEXT, app_type TEXT, model TEXT,
                input_tokens INTEGER, output_tokens INTEGER, total_cost_usd TEXT,
                latency_ms INTEGER, status_code INTEGER, created_at INTEGER
            );\n",
    );
    const BATCH: usize = 200;
    for chunk_start in (0..LOG_ROWS).step_by(BATCH) {
        batched.push_str("INSERT INTO bench_logs VALUES ");
        for i in chunk_start..(chunk_start + BATCH).min(LOG_ROWS) {
            if i > chunk_start {
                batched.push(',');
            }
            batched.push_str(&format!(
                "('req-{i}','p1','claude','claude-3',100,50,'0.01',120,200,1000)"
            ));
        }
        batched.push_str(";\n");
    }
    batched.push_str("COMMIT;\n");
    let mem_conn2 = Connection::open_in_memory().expect("open mem conn 2");
    let t = Instant::now();
    mem_conn2
        .execute_batch(&batched)
        .expect("batched should succeed");
    println!(
        "phase execute_batch (in-memory, multi-row VALUES x{BATCH}): {:?}",
        t.elapsed()
    );

    Ok(())
}
