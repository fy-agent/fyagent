//! 数据库备份和恢复
//!
//! 提供 SQL 导出/导入和二进制快照备份功能。

mod upgrade;

use super::{lock_conn, open_existing_database, Database};
use crate::config::get_app_config_dir;
use crate::error::AppError;
use chrono::{Local, Utc};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use tempfile::{Builder, NamedTempFile};

mod authorization;
pub(crate) mod recovery_outcome;
use recovery_outcome::{DatabaseRestoreOutcome, RestorePhase, RestoreTracker};

// Directory operations precede the live connection lock. Never acquire this
// lease while holding Database::conn; it is not a gate for ordinary DAO writes.
static BACKUP_DIRECTORY_LIFECYCLE: Mutex<()> = Mutex::new(());

struct BackupDirectoryLease {
    _guard: MutexGuard<'static, ()>,
}

impl BackupDirectoryLease {
    fn acquire() -> Self {
        #[cfg(test)]
        let probe = BACKUP_LIFECYCLE_TEST_PROBE.with(|probe| probe.borrow().clone());
        #[cfg(test)]
        if let Some(probe) = probe.as_ref() {
            match BACKUP_DIRECTORY_LIFECYCLE.try_lock() {
                Ok(guard) => {
                    let _ = probe.send(BackupLifecycleTestEvent::Acquired);
                    return Self { _guard: guard };
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    let _ = probe.send(BackupLifecycleTestEvent::Blocked);
                }
                Err(std::sync::TryLockError::Poisoned(error)) => {
                    let _ = probe.send(BackupLifecycleTestEvent::Acquired);
                    return Self {
                        _guard: error.into_inner(),
                    };
                }
            }
        }
        // The mutex contains no state to repair. A lost worker must not make
        // all later directory operations permanently unavailable.
        let guard = BACKUP_DIRECTORY_LIFECYCLE.lock().unwrap_or_else(|error| {
            log::warn!("Recovering database backup directory lease after a lost worker");
            error.into_inner()
        });
        #[cfg(test)]
        if let Some(probe) = probe {
            let _ = probe.send(BackupLifecycleTestEvent::Acquired);
        }
        Self { _guard: guard }
    }
}

#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
enum BackupLifecycleTestEvent {
    Blocked,
    Acquired,
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum RecoveryTestFault {
    SafetyCreation,
    SafetyVerification,
    Readback,
    Retention,
}

#[cfg(test)]
type RecoveryTestCheckpoint = Box<dyn Fn(RestorePhase)>;

#[cfg(test)]
thread_local! {
    static RECOVERY_TEST_FAULT: std::cell::Cell<Option<RecoveryTestFault>> = const { std::cell::Cell::new(None) };
    static BACKUP_LIFECYCLE_TEST_PROBE: std::cell::RefCell<Option<std::sync::mpsc::Sender<BackupLifecycleTestEvent>>> = const { std::cell::RefCell::new(None) };
    static RECOVERY_TEST_CHECKPOINT: std::cell::RefCell<Option<RecoveryTestCheckpoint>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn recovery_test_checkpoint(phase: RestorePhase) {
    RECOVERY_TEST_CHECKPOINT.with(|checkpoint| {
        if let Some(checkpoint) = checkpoint.borrow().as_ref() {
            checkpoint(phase);
        }
    });
}

#[cfg(test)]
fn recovery_test_fault(point: RecoveryTestFault) -> Result<(), AppError> {
    if RECOVERY_TEST_FAULT.with(|fault| fault.get() == Some(point)) {
        Err(AppError::Database("isolated_recovery_test_fault".into()))
    } else {
        Ok(())
    }
}

// Persisted import/export marker owned by FyAgent.
const FYAGENT_SQL_EXPORT_HEADER: &str = "-- FyAgent SQLite 导出";

/// Bound combined INSERT batches while still amortizing statement parsing.
/// A row larger than this cap is emitted alone because it cannot be split.
const INSERT_BATCH_MAX_ROWS: usize = 200;
const INSERT_BATCH_MAX_BYTES: usize = 1024 * 1024;

/// `dump_sql` 会写出的 PRAGMA。其余 PRAGMA 一律拒绝——`temp_store_directory`
/// 能把临时文件重定向到任意目录，`writable_schema` 能绕过 schema 完整性检查。
const IMPORT_ALLOWED_PRAGMAS: &[&str] = &["foreign_keys", "user_version"];

/// 执行外部 SQL 期间的 authorizer：拒绝一切能**离开临时数据库文件**的动作，
/// 以及会作为可执行 schema 持久化到主库的 trigger。
///
/// 头部校验（`validate_fyagent_sql_export`）只比较一个注释前缀，任何人都能在
/// 合法前缀后面接着写别的语句。`ATTACH DATABASE '/path/x.db'` 的副作用发生在
/// `validate_basic_state` 之前，导入即使最终失败，文件也已经被创建。
/// Ordinary SQL import executes untrusted statements before candidate validation;
/// the authorizer must reject all actions that escape the temporary database.
///
/// 为什么是 authorizer 而不是「扫描 ATTACH 关键字」：字符串扫描会被 `/*x*/ATTACH`、
/// 大小写、换行绕过，还漏掉 `VACUUM INTO`。authorizer 在 prepare 阶段按**解析结果**
/// 回调，绕不过语法层。
///
/// 普通表、索引和视图只是导入数据本身；持久 trigger 不同，它会在导入完成后继续
/// 运行，并能在 Provider quick setup 等后续写入时复制凭据。因此 trigger 属于越过
/// 本次导入生命周期的可执行输入，必须 fail closed。退役项目资源代际触发器不再
/// 由应用重建，也不写入 SQL 导出。二进制恢复只接受兼容层保存的已知历史定义；
/// 未知定义一律拒绝。SQL 导入的 authorizer 仍禁止一切 CREATE TRIGGER。
///
/// 越界动作是实测出来的，不是推断的：
/// - `ATTACH DATABASE 'x'`、`VACUUM INTO 'x'`、裸 `VACUUM` **三者都**报
///   `AuthAction::Attach`，所以拒 `Attach` 一条即可覆盖
/// - 文件后端的虚拟表模块（`csvfile`、`zipfile` 等）能读写任意路径 → 拒 vtable
/// - `Unknown` 是 rusqlite 对未识别动作码的兜底 → 未知即拒，将来 SQLite 新增的
///   跨文件语句会默认落进这里，不依赖有人记得回来补名单
fn import_authorizer(context: rusqlite::hooks::AuthContext<'_>) -> rusqlite::hooks::Authorization {
    use rusqlite::hooks::{AuthAction, Authorization};

    let unsafe_import_action = match context.action {
        AuthAction::Attach { .. } | AuthAction::Detach { .. } => true,
        AuthAction::CreateVtable { .. } | AuthAction::DropVtable { .. } => true,
        AuthAction::CreateTrigger { .. } | AuthAction::CreateTempTrigger { .. } => true,
        AuthAction::Unknown { .. } => true,
        AuthAction::Pragma { pragma_name, .. } => !IMPORT_ALLOWED_PRAGMAS
            .iter()
            .any(|allowed| pragma_name.eq_ignore_ascii_case(allowed)),
        _ => false,
    };

    if unsafe_import_action {
        // SQLite 只会回一句 "not authorized"，不记日志就无从知道是哪条语句被拦。
        log::warn!("SQL 导入拒绝了越界语句: {:?}", context.action);
        Authorization::Deny
    } else {
        Authorization::Allow
    }
}

pub(crate) use super::retired_customer_projects::RETIRED_MODULE_TABLES;

/// Session migration receipts are bound to one installation and one target
/// store. Copying them to another device would let a foreign row occupy a
/// local idempotency slot, so they are excluded from ordinary SQL export and
/// preserved on ordinary SQL import as well. Cloud transport retirement does
/// not change this device-local receipt contract.
const LOCAL_ONLY_RECEIPT_TABLES: &[&str] = &["session_restore_attempts"];

/// A database backup entry for the UI
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupEntry {
    pub filename: String,
    pub size_bytes: u64,
    pub created_at: String, // ISO 8601
}

// A restored database must not turn a prior confirmation into a second write.
const EXECUTION_TABLES: &[&str] = &["change_plans", "change_jobs", "change_job_events"];

impl Database {
    /// 导出为 SQLite 兼容的 SQL 文本（内存字符串，完整导出）
    pub fn export_sql_string(&self) -> Result<String, AppError> {
        let snapshot = self.snapshot_to_memory()?;
        Self::sanitize_provider_export(&snapshot)?;
        let mut excluded = vec![
            "provider_credentials",
            "proxy_live_backup",
            "session_restore_attempts",
            "usage_source_sync",
        ];
        excluded.extend_from_slice(authorization::LOCAL);
        excluded.extend_from_slice(EXECUTION_TABLES);
        Self::dump_sql(&snapshot, &excluded)
    }

    // Ordinary SQL exports are portable configuration, unlike private binary
    // recovery backups. Never resolve a reference or export legacy API keys.
    fn sanitize_provider_export(conn: &Connection) -> Result<(), AppError> {
        // Snapshot-only projection must not activate persisted triggers while
        // removing plaintext, or a trigger could duplicate its OLD value.
        conn.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER,
            false,
        )
        .map_err(|_| AppError::Database("provider_export_failed".into()))?;
        Self::project_provider_routes(conn, true)
    }

    // In private recovery keep the original non-credential configuration. A
    // bound route or legacy key can only come from the current device.
    fn project_provider_routes(conn: &Connection, portable: bool) -> Result<(), AppError> {
        let mut statement = conn
            .prepare("SELECT id, app_type, name, settings_config, meta, notes, website_url FROM providers")
            .map_err(|_| AppError::Database("provider_export_failed".into()))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })
            .map_err(|_| AppError::Database("provider_export_failed".into()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| AppError::Database("provider_export_failed".into()))?;
        drop(statement);
        if portable {
            // These snapshot containers can embed full historical Provider copies
            // and arbitrary user scripts. They are private recovery data, not a
            // safe ordinary-export surface. Keep their local originals untouched.
            conn.execute("DELETE FROM provider_endpoints", [])
                .map_err(|_| AppError::Database("provider_export_failed".into()))?;
            conn.execute("DELETE FROM profiles", [])
                .map_err(|_| AppError::Database("provider_export_failed".into()))?;
            conn.execute(
            "DELETE FROM settings WHERE key IN ('universal_providers', 'proxy_access_key', ?1) OR key LIKE 'common_config_%'",
            [Self::ROUTE_INCARNATION],
        )
        .map_err(|_| AppError::Database("provider_export_failed".into()))?;
        }
        for (id, app, name, settings, meta, notes, website) in rows {
            let mut provider = crate::provider::Provider::with_id(
                id.clone(),
                name,
                serde_json::from_str(&settings).unwrap_or(serde_json::json!({})),
                None,
            );
            provider.meta = serde_json::from_str(&meta).ok();
            provider.notes = notes;
            provider.website_url = website;
            if !portable {
                if !crate::provider::provider_contains_credentials(&provider) {
                    continue;
                }
                conn.execute(
                    "DELETE FROM provider_endpoints WHERE provider_id=?1 AND app_type=?2",
                    [&id, &app],
                )?;
            }
            let clean = crate::provider::portable_provider_for_export(&provider);
            if clean.id != id {
                return Err(AppError::Database(
                    "provider_export_unsafe_identifier".into(),
                ));
            }
            conn.execute("UPDATE providers SET name = ?1, settings_config = ?2, meta = ?3, notes = ?4, is_current = 0, in_failover_queue = 0, website_url = NULL, icon = NULL, icon_color = NULL WHERE id = ?5 AND app_type = ?6", rusqlite::params![
                clean.name, clean.settings_config.to_string(), serde_json::to_string(&clean.meta.unwrap_or_default()).map_err(|_| AppError::Database("provider_export_failed".into()))?, clean.notes, id, app
            ]).map_err(|_| AppError::Database("provider_export_failed".into()))?;
        }
        Ok(())
    }

    /// 导出为 SQLite 兼容的 SQL 文本
    pub fn export_sql(&self, target_path: &Path) -> Result<(), AppError> {
        let dump = self.export_sql_string()?;

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
        }

        crate::config::write_backup_file(target_path, dump.as_bytes())
    }

    /// 从 SQL 文件导入，返回生成的备份 ID（若无备份则为空字符串）
    pub fn import_sql(&self, source_path: &Path) -> Result<String, AppError> {
        if !source_path.exists() {
            return Err(AppError::InvalidInput(format!(
                "SQL 文件不存在: {}",
                source_path.display()
            )));
        }

        let sql_raw = fs::read_to_string(source_path).map_err(|e| AppError::io(source_path, e))?;
        let sql_content = sql_raw.trim_start_matches('\u{feff}');
        self.import_sql_string(sql_content)
    }

    /// 从 SQL 字符串导入，返回生成的备份 ID（若无备份则为空字符串）
    pub fn import_sql_string(&self, sql_raw: &str) -> Result<String, AppError> {
        self.import_sql_string_inner(sql_raw, LOCAL_ONLY_RECEIPT_TABLES)
    }

    fn import_sql_string_inner(
        &self,
        sql_raw: &str,
        preserve_tables: &[&str],
    ) -> Result<String, AppError> {
        self.import_sql_string_inner_with_hook(sql_raw, preserve_tables, || Ok(()))
    }

    fn import_sql_string_inner_with_hook<F>(
        &self,
        sql_raw: &str,
        preserve_tables: &[&str],
        before_replace: F,
    ) -> Result<String, AppError>
    where
        F: FnOnce() -> Result<(), AppError>,
    {
        let _credential_guard = self
            .provider_secret_guard
            .lock()
            .map_err(|_| AppError::Database("provider_import_failed".into()))?;
        let sql_content = sql_raw.trim_start_matches('\u{feff}');
        Self::validate_fyagent_sql_export(sql_content)?;

        // 在临时数据库执行导入，确保失败不会污染主库
        let temp_root = crate::config::get_user_temp_dir();
        std::fs::create_dir_all(&temp_root).map_err(|e| AppError::IoContext {
            context: "创建用户临时目录失败".to_string(),
            source: e,
        })?;
        let temp_file = NamedTempFile::new_in(&temp_root).map_err(|e| AppError::IoContext {
            context: "创建临时数据库文件失败".to_string(),
            source: e,
        })?;
        let temp_path = temp_file.path().to_path_buf();
        let temp_conn = open_existing_database(&temp_path, OpenFlags::default())?;
        // SQLite Backup copies the source database header into the destination.
        // Configure the empty staging database before creating any tables so a
        // SQL import cannot downgrade the main DB from incremental vacuum to NONE.
        temp_conn
            .execute("PRAGMA auto_vacuum = INCREMENTAL;", [])
            .map_err(|e| AppError::Database(format!("设置暂存库 auto_vacuum 失败: {e}")))?;

        // authorizer 只覆盖外部 SQL，执行完立刻摘掉：紧随其后的
        // `create_tables_on_conn` / `apply_schema_migrations_on_conn` 是本程序自己的
        // schema 维护语句，不属于需要设防的输入，没必要让它们也过一遍守卫。
        temp_conn.authorizer(Some(import_authorizer));
        let batch_result = temp_conn.execute_batch(sql_content);
        temp_conn.authorizer(
            None::<fn(rusqlite::hooks::AuthContext<'_>) -> rusqlite::hooks::Authorization>,
        );
        batch_result.map_err(|e| AppError::Database(format!("执行 SQL 导入失败: {e}")))?;
        if !temp_conn.is_autocommit() {
            let _ = temp_conn.execute_batch("ROLLBACK;");
            return Err(AppError::localized(
                "backup.sql.incomplete_transaction",
                "SQL 备份事务未完成，文件可能已截断。",
                "The SQL backup transaction is incomplete; the file may be truncated.",
            ));
        }

        // Authorizer 是外部 SQL 的第一道守卫；schema 检查同时覆盖未来改动中可能
        // 绕开 execute_batch 的导入路径，并与二进制快照恢复共享同一安全边界。
        Self::disarm_imported_triggers(&temp_conn)?;
        Self::validate_imported_schema(&temp_conn)?;

        // 补齐缺失表/索引并进行基础校验
        Self::create_tables_on_conn(&temp_conn)?;
        Self::apply_schema_migrations_on_conn(&temp_conn)?;
        Self::drop_retired_fde_triggers_on_conn(&temp_conn)?;
        Self::assert_no_persistent_triggers(&temp_conn)?;
        self.archive_retired_customer_project_data_before_replace()?;

        before_replace()?;
        // Preserve writes that arrived while the SQL was being staged. Keep
        // the same live connection locked through preservation, safety backup
        // and replacement so the backup represents exactly the replaced state.
        // SQL is portable configuration. Neither remote nor previous local
        // proxy file preimages apply to the imported environment.
        temp_conn.execute("DELETE FROM proxy_live_backup", [])?;
        let proof = authorization::prepare(self)?;
        let backup_file_guard = BackupDirectoryLease::acquire();
        let mut main_conn = lock_conn!(self.conn);
        Self::restore_tables(&main_conn, &temp_conn, preserve_tables)?;
        let backup_path =
            Self::backup_database_file_from_conn(&backup_file_guard, &main_conn, &[])?;
        Self::replace_from_candidate_preserving_receipts_locked(
            &mut main_conn,
            &temp_conn,
            &proof,
        )?;

        let backup_id = backup_path
            .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_string()))
            .unwrap_or_default();

        Ok(backup_id)
    }

    // Native credentials are device-local. Preserve the whole local route
    // with them; never graft an existing key onto an imported remote endpoint.
    fn restore_local_provider_credentials(
        source: &Connection,
        target: &Connection,
    ) -> Result<(), AppError> {
        let safe_error = |_| AppError::Database("provider_import_failed".into());
        let columns = Self::get_table_columns(source, "providers")?;
        let names = columns
            .iter()
            .map(|c| Self::quote_identifier(c))
            .collect::<Vec<_>>()
            .join(",");
        let placeholders = (1..=columns.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let mut stmt = source
            .prepare(&format!("SELECT {names} FROM providers"))
            .map_err(safe_error)?;
        let mut rows = stmt.query([]).map_err(safe_error)?;
        let tx = target.unchecked_transaction().map_err(safe_error)?;
        while let Some(row) = rows.next().map_err(safe_error)? {
            let id: String = row.get("id").map_err(safe_error)?;
            let app: String = row.get("app_type").map_err(safe_error)?;
            let settings: String = row.get("settings_config").map_err(safe_error)?;
            let mut provider = crate::provider::Provider::with_id(
                id.clone(),
                String::new(),
                serde_json::from_str(&settings).unwrap_or(serde_json::Value::Null),
                None,
            );
            let meta: String = row.get("meta").map_err(safe_error)?;
            provider.meta = serde_json::from_str(&meta).ok();
            if !crate::provider::provider_contains_credentials(&provider) {
                continue;
            }
            if row.get::<_, bool>("is_current").map_err(safe_error)? {
                tx.execute(
                    "UPDATE providers SET is_current=0 WHERE app_type=?1",
                    [&app],
                )
                .map_err(safe_error)?;
            }
            tx.execute(
                "DELETE FROM provider_endpoints WHERE provider_id=?1 AND app_type=?2",
                [&id, &app],
            )
            .map_err(safe_error)?;
            tx.execute(
                "DELETE FROM providers WHERE id=?1 AND app_type=?2",
                [&id, &app],
            )
            .map_err(safe_error)?;
            let values = (0..columns.len())
                .map(|i| row.get::<_, rusqlite::types::Value>(i))
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(safe_error)?;
            tx.execute(
                &format!("INSERT INTO providers ({names}) VALUES ({placeholders})"),
                rusqlite::params_from_iter(values.iter()),
            )
            .map_err(safe_error)?;
            let mut endpoints = source.prepare("SELECT url, added_at FROM provider_endpoints WHERE provider_id=?1 AND app_type=?2").map_err(safe_error)?;
            let endpoints = endpoints
                .query_map([&id, &app], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
                })
                .map_err(safe_error)?;
            for endpoint in endpoints {
                let (url, added) = endpoint.map_err(safe_error)?;
                tx.execute("INSERT INTO provider_endpoints (provider_id,app_type,url,added_at) VALUES (?1,?2,?3,?4)", rusqlite::params![id, app, url, added]).map_err(safe_error)?;
            }
        }
        tx.commit().map_err(safe_error)?;
        Ok(())
    }

    /// 创建内存快照以避免长时间持有数据库锁
    pub(crate) fn snapshot_to_memory(&self) -> Result<Connection, AppError> {
        let conn = lock_conn!(self.conn);
        let mut snapshot =
            Connection::open_in_memory().map_err(|e| AppError::Database(e.to_string()))?;

        {
            let backup =
                Backup::new(&conn, &mut snapshot).map_err(|e| AppError::Database(e.to_string()))?;
            Self::complete_backup(&backup, "创建内存数据库快照")?;
        }

        Ok(snapshot)
    }

    fn complete_backup(backup: &Backup<'_, '_>, context: &str) -> Result<(), AppError> {
        let result = backup
            .step(-1)
            .map_err(|e| AppError::Database(format!("{context}失败: {e}")))?;
        match result {
            StepResult::Done => Ok(()),
            StepResult::More | StepResult::Busy | StepResult::Locked => Err(AppError::Database(
                format!("{context}未完成: SQLite Backup 返回 {result:?}"),
            )),
            _ => Err(AppError::Database(format!(
                "{context}未完成: SQLite Backup 返回未知状态"
            ))),
        }
    }

    fn validate_fyagent_sql_export(sql: &str) -> Result<(), AppError> {
        let trimmed = sql.trim_start();
        if trimmed.starts_with(FYAGENT_SQL_EXPORT_HEADER) {
            return Ok(());
        }

        Err(AppError::localized(
            "backup.sql.invalid_format",
            "仅支持导入由 FyAgent 导出的 SQL 备份文件。",
            "Only SQL backups exported by FyAgent are supported.",
        ))
    }

    fn is_retired_fde_trigger(sql: &str) -> bool {
        super::retired_customer_projects::is_known_retired_fde_trigger(sql)
    }

    fn unsupported_persistent_trigger_error() -> AppError {
        AppError::localized(
            "backup.sql.unsupported_trigger",
            "导入的数据库备份包含不受支持的持久触发器。",
            "The imported database backup contains unsupported persistent triggers.",
        )
    }

    fn reject_persistent_triggers(conn: &Connection) -> Result<(), AppError> {
        let mut statement = conn
            .prepare("SELECT sql FROM sqlite_schema WHERE type='trigger'")
            .map_err(|e| AppError::Database(e.to_string()))?;
        let definitions = statement
            .query_map([], |row| row.get::<_, Option<String>>(0))
            .map_err(|e| AppError::Database(e.to_string()))?;
        for definition in definitions {
            let sql = definition
                .map_err(|e| AppError::Database(e.to_string()))?
                .unwrap_or_default();
            if Self::is_retired_fde_trigger(&sql) {
                continue;
            }
            return Err(Self::unsupported_persistent_trigger_error());
        }
        Ok(())
    }

    fn set_triggers_enabled(conn: &Connection, enabled: bool) -> Result<(), AppError> {
        conn.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER,
            enabled,
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    fn drop_all_triggers_on_conn(conn: &Connection) -> Result<(), AppError> {
        let mut statement = conn
            .prepare("SELECT name FROM sqlite_schema WHERE type='trigger'")
            .map_err(|e| AppError::Database(e.to_string()))?;
        let names = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| AppError::Database(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(e.to_string()))?;
        drop(statement);
        for name in names {
            conn.execute(
                &format!("DROP TRIGGER IF EXISTS {}", Self::quote_identifier(&name)),
                [],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }
        Ok(())
    }

    fn disarm_imported_triggers(conn: &Connection) -> Result<(), AppError> {
        Self::reject_persistent_triggers(conn)?;
        Self::set_triggers_enabled(conn, false)?;
        Self::drop_all_triggers_on_conn(conn)?;
        Ok(())
    }

    fn assert_no_persistent_triggers(conn: &Connection) -> Result<(), AppError> {
        let count: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='trigger'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        if count != 0 {
            return Err(Self::unsupported_persistent_trigger_error());
        }
        Ok(())
    }

    fn retired_table_inventory(
        conn: &Connection,
    ) -> Result<std::collections::BTreeMap<String, i64>, AppError> {
        let mut inventory = std::collections::BTreeMap::new();
        for table in RETIRED_MODULE_TABLES {
            if !Self::table_exists(conn, table)? {
                continue;
            }
            let quoted = Self::quote_identifier(table);
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {quoted}"), [], |row| {
                    row.get(0)
                })
                .map_err(|e| AppError::Database(e.to_string()))?;
            inventory.insert((*table).to_string(), count);
        }
        Ok(inventory)
    }

    fn archive_retired_customer_project_data_before_replace(&self) -> Result<(), AppError> {
        let inventory = {
            let conn = lock_conn!(self.conn);
            Self::retired_table_inventory(&conn)?
        };
        if inventory.is_empty() {
            return Ok(());
        }

        let archive_dir =
            get_app_config_dir().join(super::retired_customer_projects::RETIRED_ARCHIVE_DIRNAME);
        let archive_dir_created = !archive_dir.exists();
        fs::create_dir_all(&archive_dir).map_err(|e| AppError::io(&archive_dir, e))?;

        let base_id = format!("historical-fde-{}", Local::now().format("%Y%m%d_%H%M%S"));
        let mut counter = 0;
        let archive_path = loop {
            let name = if counter == 0 {
                format!("{base_id}.db")
            } else {
                format!("{base_id}_{counter}.db")
            };
            let path = archive_dir.join(name);
            match super::create_database_file(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => counter += 1,
                Err(e) => return Err(AppError::io(&path, e)),
            }
        };

        let archived = (|| -> Result<(), AppError> {
            {
                let conn = lock_conn!(self.conn);
                let mut dest_conn = open_existing_database(&archive_path, OpenFlags::default())?;
                let backup = Backup::new(&conn, &mut dest_conn)
                    .map_err(|e| AppError::Database(e.to_string()))?;
                Self::complete_recovery_copy(&backup)?;
            }
            let verify_conn = open_existing_database(&archive_path, OpenFlags::default())?;
            let verified = Self::retired_table_inventory(&verify_conn)?;
            if verified != inventory {
                return Err(AppError::Database(
                    "retired_customer_project_archive_incomplete".into(),
                ));
            }
            Ok(())
        })();

        if archived.is_err() {
            let _ = fs::remove_file(&archive_path);
            if archive_dir_created {
                let _ = fs::remove_dir(&archive_dir);
            }
        }
        archived
    }

    /// Publish a validated candidate without losing receipt claims or updates
    /// made during import preparation. Hold the live connection lock across
    /// both the final receipt copy and the atomic SQLite backup replacement.
    #[cfg(test)]
    fn replace_from_candidate_preserving_receipts(
        &self,
        candidate: &Connection,
    ) -> Result<(), AppError> {
        let proof = authorization::prepare(self)?;
        let mut main_conn = lock_conn!(self.conn);
        Self::replace_from_candidate_preserving_receipts_locked(&mut main_conn, candidate, &proof)
            .map(|_| ())
    }

    fn replace_from_candidate_preserving_receipts_locked(
        main_conn: &mut Connection,
        candidate: &Connection,
        proof: &authorization::Proof,
    ) -> Result<bool, AppError> {
        // Rotation uses this same connection lock; restore never revives a backed-up LAN key.
        let local_key: Option<String> = main_conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'proxy_access_key'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        candidate.execute("DELETE FROM settings WHERE key = 'proxy_access_key'", [])?;
        if let Some(key) = local_key {
            candidate.execute(
                "INSERT INTO settings (key, value) VALUES ('proxy_access_key', ?1)",
                [&key],
            )?;
        }
        for table in LOCAL_ONLY_RECEIPT_TABLES {
            if !Self::table_exists(main_conn, table)? || !Self::table_exists(candidate, table)? {
                return Err(AppError::Database(
                    "session_restore_receipts_missing".into(),
                ));
            }
        }
        Self::restore_tables(main_conn, candidate, LOCAL_ONLY_RECEIPT_TABLES)?;
        // Never attach a surviving reference to a candidate endpoint. Restore
        // the complete *live* route with its ledger, not just its secret ID.
        Self::project_provider_routes(candidate, false)?;
        Self::restore_tables(main_conn, candidate, &["provider_credentials"])?;
        Self::restore_local_provider_credentials(main_conn, candidate)?;
        // Foreign keys may be enabled in a validated SQL candidate. Remove
        // children first, then copy parents first. No unused preview survives
        // replacement, even one issued on this machine moments earlier.
        candidate.execute_batch(
            "DELETE FROM change_job_events; DELETE FROM change_jobs; DELETE FROM change_plans;",
        )?;
        Self::restore_tables(main_conn, candidate, EXECUTION_TABLES)?;
        candidate.execute("DELETE FROM change_plans WHERE status='ready' AND NOT EXISTS(SELECT 1 FROM change_jobs j WHERE j.plan_id=change_plans.plan_id)",[])?;

        // A foreign scan cannot establish readability of logs on this machine.
        // Re-observe after replacement, against the new DB and local filesystem.
        candidate.execute("DELETE FROM usage_source_sync", [])?;
        let reauthenticate = authorization::retain_local(main_conn, candidate, proof)?;
        // Stored request headers live outside this backup. A restored route,
        // even on the original machine, must never adopt their old binding.
        candidate.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            [Self::ROUTE_INCARNATION, &uuid::Uuid::new_v4().to_string()],
        )?;
        let backup =
            Backup::new(candidate, main_conn).map_err(|e| AppError::Database(e.to_string()))?;
        Self::complete_backup(&backup, "替换数据库")?;
        Ok(reauthenticate)
    }

    fn restore_tables(
        source_conn: &Connection,
        target_conn: &Connection,
        tables: &[&str],
    ) -> Result<(), AppError> {
        // 整批复原放进一个事务：旧实现每行一条隐式自动提交的 INSERT，
        // 目标是磁盘上的暂存库，等于每行一次 fsync——2.6 万行实测 119 秒。
        // 合并成单事务后只剩最后一次提交；中途失败整体回滚，
        // 也不会留下“半张表”的中间状态。
        let tx = target_conn
            .unchecked_transaction()
            .map_err(|e| AppError::Database(format!("开启恢复事务失败: {e}")))?;

        for table in tables {
            if !Self::table_exists(source_conn, table)? || !Self::table_exists(&tx, table)? {
                continue;
            }

            let columns = Self::get_table_columns(source_conn, table)?;
            if columns.is_empty() {
                continue;
            }

            let quoted_table = Self::quote_identifier(table);
            let quoted_columns = columns
                .iter()
                .map(|column| Self::quote_identifier(column))
                .collect::<Vec<_>>()
                .join(", ");

            tx.execute(&format!("DELETE FROM {quoted_table}"), [])
                .map_err(|e| AppError::Database(format!("清空表 {table} 失败: {e}")))?;

            let placeholders = (1..=columns.len())
                .map(|idx| format!("?{idx}"))
                .collect::<Vec<_>>()
                .join(", ");
            let insert_sql =
                format!("INSERT INTO {quoted_table} ({quoted_columns}) VALUES ({placeholders})");

            // INSERT 语句每表只 prepare 一次，不再逐行重复解析。
            let mut insert_stmt = tx
                .prepare(&insert_sql)
                .map_err(|e| AppError::Database(format!("准备表 {table} 插入语句失败: {e}")))?;

            let mut stmt = source_conn
                .prepare(&format!("SELECT {quoted_columns} FROM {quoted_table}"))
                .map_err(|e| AppError::Database(format!("读取表 {table} 失败: {e}")))?;
            let mut rows = stmt
                .query([])
                .map_err(|e| AppError::Database(format!("查询表 {table} 数据失败: {e}")))?;

            while let Some(row) = rows.next().map_err(|e| AppError::Database(e.to_string()))? {
                let mut values = Vec::with_capacity(columns.len());
                for idx in 0..columns.len() {
                    values.push(
                        row.get::<_, rusqlite::types::Value>(idx)
                            .map_err(|e| AppError::Database(e.to_string()))?,
                    );
                }

                insert_stmt
                    .execute(rusqlite::params_from_iter(values.iter()))
                    .map_err(|e| AppError::Database(format!("恢复表 {table} 数据失败: {e}")))?;
            }
        }

        Self::restore_sqlite_sequences(source_conn, &tx, tables)?;

        tx.commit()
            .map_err(|e| AppError::Database(format!("提交恢复事务失败: {e}")))?;
        Ok(())
    }

    fn restore_sqlite_sequences(
        source_conn: &Connection,
        target_conn: &Connection,
        tables: &[&str],
    ) -> Result<(), AppError> {
        if !Self::table_exists(source_conn, "sqlite_sequence")?
            || !Self::table_exists(target_conn, "sqlite_sequence")?
        {
            return Ok(());
        }

        let mut source_stmt = source_conn
            .prepare(
                "SELECT seq FROM sqlite_sequence
                 WHERE name = ?1 ORDER BY rowid DESC LIMIT 1",
            )
            .map_err(|e| AppError::Database(format!("读取 AUTOINCREMENT 序列失败: {e}")))?;
        for table in tables {
            target_conn
                .execute("DELETE FROM sqlite_sequence WHERE name = ?1", [*table])
                .map_err(|e| {
                    AppError::Database(format!("清理表 {table} 的 AUTOINCREMENT 序列失败: {e}"))
                })?;

            let mut rows = source_stmt
                .query([*table])
                .map_err(|e| AppError::Database(format!("查询表 {table} 序列失败: {e}")))?;
            if let Some(row) = rows.next().map_err(|e| AppError::Database(e.to_string()))? {
                let sequence = row
                    .get::<_, rusqlite::types::Value>(0)
                    .map_err(|e| AppError::Database(format!("解析表 {table} 序列失败: {e}")))?;
                target_conn
                    .execute(
                        "INSERT INTO sqlite_sequence (name, seq) VALUES (?1, ?2)",
                        rusqlite::params![table, sequence],
                    )
                    .map_err(|e| {
                        AppError::Database(format!("恢复表 {table} 的 AUTOINCREMENT 序列失败: {e}"))
                    })?;
            }
        }
        Ok(())
    }

    /// Periodic backup: create a new backup if the latest one is older than the configured interval
    pub(crate) fn periodic_backup_if_needed(&self) -> Result<(), AppError> {
        let interval_hours = crate::settings::effective_backup_interval_hours();
        if interval_hours > 0 {
            let backup_file_guard = BackupDirectoryLease::acquire();
            let backup_dir = get_app_config_dir().join("backups");
            if !backup_dir.exists() {
                self.backup_database_file_locked(&backup_file_guard)?;
            } else {
                let latest = fs::read_dir(&backup_dir).ok().and_then(|entries| {
                    entries
                        .filter_map(|e| e.ok())
                        .filter(|e| e.path().extension().map(|ext| ext == "db").unwrap_or(false))
                        .filter_map(|e| e.metadata().ok().and_then(|m| m.modified().ok()))
                        .max()
                });

                let interval_secs = u64::from(interval_hours) * 3600;
                let needs_backup = match latest {
                    None => true,
                    Some(last_modified) => {
                        last_modified.elapsed().unwrap_or_default()
                            > std::time::Duration::from_secs(interval_secs)
                    }
                };

                if needs_backup {
                    log::info!(
                        "Periodic backup: latest backup is older than {interval_hours} hours, creating new backup"
                    );
                    self.backup_database_file_locked(&backup_file_guard)?;
                }
            }
        }

        // Periodic maintenance is always enabled, regardless of auto-backup settings.
        let mut reclaimed_rows = 0u64;
        match self.cleanup_old_stream_check_logs(7) {
            Ok(deleted) => {
                reclaimed_rows += deleted;
            }
            Err(e) => {
                log::warn!("Periodic stream_check_logs cleanup failed: {e}");
            }
        }
        match self.rollup_and_prune(30) {
            Ok(deleted) => {
                reclaimed_rows += deleted;
            }
            Err(e) => {
                log::warn!("Periodic rollup_and_prune failed: {e}");
            }
        }
        if reclaimed_rows > 0 {
            let conn = lock_conn!(self.conn);
            if let Err(e) = Self::incremental_vacuum_on_conn(&conn) {
                log::warn!("Periodic incremental vacuum failed: {e}");
            }
        }

        Ok(())
    }

    /// 生成一致性快照备份，返回备份文件路径（不存在主库时返回 None）
    pub(crate) fn backup_database_file(&self) -> Result<Option<PathBuf>, AppError> {
        let backup_file_guard = BackupDirectoryLease::acquire();
        self.backup_database_file_locked(&backup_file_guard)
    }

    fn backup_database_file_locked(
        &self,
        backup_file_guard: &BackupDirectoryLease,
    ) -> Result<Option<PathBuf>, AppError> {
        let conn = lock_conn!(self.conn);
        Self::backup_database_file_from_conn(backup_file_guard, &conn, &[])
    }

    /// Create a safety backup from a connection whose caller already owns both
    /// the backup-file operation guard and the appropriate database guard.
    fn backup_database_file_from_conn(
        backup_file_guard: &BackupDirectoryLease,
        source_conn: &Connection,
        protected_paths: &[&Path],
    ) -> Result<Option<PathBuf>, AppError> {
        let snapshot = Self::backup_database_file_from_conn_with_hook(
            backup_file_guard,
            source_conn,
            protected_paths,
            |_, _| Ok(()),
        )?;
        if let Some(path) = snapshot.as_ref() {
            let mut protected = vec![path.as_path()];
            protected.extend_from_slice(protected_paths);
            if let Err(error) = Self::cleanup_db_backups_preserving_unlocked(
                path.parent()
                    .ok_or_else(|| AppError::Config("无效的备份路径".into()))?,
                &protected,
                backup_file_guard,
            ) {
                log::warn!("Database backup retention failed: {error}");
            }
        }
        Ok(snapshot)
    }

    #[cfg(test)]
    pub(crate) fn create_validated_binary_backup(&self) -> Result<Option<PathBuf>, AppError> {
        let lifecycle = BackupDirectoryLease::acquire();
        let conn = lock_conn!(self.conn);
        Self::backup_database_file_from_conn_with_hook(&lifecycle, &conn, &[], |_, _| Ok(()))
    }

    fn backup_database_file_from_conn_with_hook<F>(
        _backup_file_guard: &BackupDirectoryLease,
        source_conn: &Connection,
        _protected_paths: &[&Path],
        before_publish: F,
    ) -> Result<Option<PathBuf>, AppError>
    where
        F: FnOnce(&Path, &Path) -> Result<(), AppError>,
    {
        let db_path = get_app_config_dir().join("fyagent.db");
        if !db_path.exists() {
            return Ok(None);
        }

        let backup_dir = db_path
            .parent()
            .ok_or_else(|| AppError::Config("无效的数据库路径".to_string()))?
            .join("backups");

        fs::create_dir_all(&backup_dir).map_err(|e| AppError::io(&backup_dir, e))?;
        Self::validate_backup_directory(&backup_dir)?;

        #[cfg(test)]
        recovery_test_fault(RecoveryTestFault::SafetyCreation)?;

        let base_id = format!("db_backup_{}", Local::now().format("%Y%m%d_%H%M%S"));
        let mut next_suffix = 0;
        let mut backup_path =
            Self::next_available_backup_path(&backup_dir, &base_id, &mut next_suffix);

        // Build and validate the backup under a non-.db temporary name. Backup
        // discovery and retention only see the final path after the complete
        // SQLite image has been atomically published.
        let temp_file = Builder::new()
            .prefix(".fyagent-backup-")
            .suffix(".tmp")
            .tempfile_in(&backup_dir)
            .map_err(|e| AppError::io(&backup_dir, e))?;
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            temp_file
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| AppError::io(temp_file.path(), e))?;
        }
        let mut temp_path = temp_file.into_temp_path();
        let temp_db_path: &Path = temp_path.as_ref();
        let mut dest_conn = open_existing_database(temp_db_path, OpenFlags::default())?;
        let backup = Backup::new(source_conn, &mut dest_conn)
            .map_err(|e| AppError::Database(e.to_string()))?;
        Self::complete_backup(&backup, "创建数据库安全备份")?;
        drop(backup);
        Self::validate_sqlite_integrity(&dest_conn)?;
        dest_conn
            .close()
            .map_err(|(_, e)| AppError::Database(format!("关闭数据库安全备份失败: {e}")))?;
        Self::verify_binary_snapshot(temp_db_path, Self::get_user_version(source_conn)?)?;
        // Windows FlushFileBuffers requires a writable handle.
        fs::OpenOptions::new()
            .write(true)
            .open(temp_db_path)
            .and_then(|file| file.sync_all())
            .map_err(|error| AppError::io(temp_db_path, error))?;
        before_publish(temp_db_path, &backup_path)?;

        loop {
            match temp_path.persist_noclobber(&backup_path) {
                Ok(()) => break,
                Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    temp_path = error.path;
                    backup_path =
                        Self::next_available_backup_path(&backup_dir, &base_id, &mut next_suffix);
                }
                Err(error) => return Err(AppError::io(&backup_path, error.error)),
            }
        }

        Ok(Some(backup_path))
    }

    fn next_available_backup_path(
        backup_dir: &Path,
        base_id: &str,
        next_suffix: &mut usize,
    ) -> PathBuf {
        loop {
            let backup_id = if *next_suffix == 0 {
                base_id.to_string()
            } else {
                format!("{base_id}_{}", *next_suffix)
            };
            *next_suffix += 1;
            let backup_path = backup_dir.join(format!("{backup_id}.db"));
            if !backup_path.exists() {
                return backup_path;
            }
        }
    }

    fn complete_recovery_copy(copy: &Backup<'_, '_>) -> Result<(), AppError> {
        match copy
            .step(-1)
            .map_err(|error| AppError::Database(error.to_string()))?
        {
            StepResult::Done => Ok(()),
            _ => Err(AppError::Database("database_backup_not_completed".into())),
        }
    }

    fn validate_backup_directory(dir: &Path) -> Result<(), AppError> {
        let metadata = fs::symlink_metadata(dir).map_err(|error| AppError::io(dir, error))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(AppError::InvalidInput("Invalid backup directory".into()));
        }
        let app_dir = get_app_config_dir();
        let canonical_app =
            fs::canonicalize(&app_dir).map_err(|error| AppError::io(&app_dir, error))?;
        let canonical_dir = fs::canonicalize(dir).map_err(|error| AppError::io(dir, error))?;
        if canonical_dir.parent() != Some(canonical_app.as_path()) {
            return Err(AppError::InvalidInput("Invalid backup directory".into()));
        }
        Ok(())
    }

    // Bind the already-verified SQLite image to the final recovery point.
    // A different healthy database can pass integrity_check and schema version.
    // Hash incrementally: a live database can exceed the config-file size limit.
    fn safety_image(path: &Path) -> Result<(crate::config::Identity, [u8; 32]), AppError> {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let invalid = || AppError::Database("database_safety_backup_invalid".into());
        let directory = path.parent().ok_or_else(invalid)?;
        Self::validate_backup_directory(directory)?;
        let parent = crate::config::Parent::open(directory, false)?;
        let identity = parent.identity(path)?.ok_or_else(invalid)?;
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(
                windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
            );
        }
        let mut file = options.open(path).map_err(|e| AppError::io(path, e))?;
        if crate::config::Identity::of(&file).map_err(|e| AppError::io(path, e))? != identity {
            return Err(invalid());
        }
        let mut digest = Sha256::new();
        let mut buffer = zeroize::Zeroizing::new(vec![0u8; 64 * 1024]);
        loop {
            let n = file.read(&mut buffer).map_err(|e| AppError::io(path, e))?;
            if n == 0 {
                break;
            }
            digest.update(&buffer[..n]);
        }
        parent.verify(directory)?;
        if parent.identity(path)? != Some(identity) {
            return Err(invalid());
        }
        Ok((identity, digest.finalize().into()))
    }

    pub(super) fn verify_binary_snapshot(
        path: &Path,
        expected_version: i32,
    ) -> Result<(), AppError> {
        #[cfg(test)]
        recovery_test_fault(RecoveryTestFault::SafetyVerification)?;
        let verify = open_existing_database(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let integrity: String = verify
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .map_err(|error| AppError::Database(error.to_string()))?;
        if integrity != "ok" || Self::get_user_version(&verify)? != expected_version {
            return Err(AppError::Database(
                "database_backup_validation_failed".into(),
            ));
        }
        Ok(())
    }

    /// 清理旧的数据库备份，保留最新的 N 个
    #[cfg(test)]
    fn cleanup_db_backups_preserving(dir: &Path, protected: &[&Path]) -> Result<(), AppError> {
        let lifecycle = BackupDirectoryLease::acquire();
        Self::cleanup_db_backups_preserving_unlocked(dir, protected, &lifecycle)
    }

    fn cleanup_db_backups_preserving_unlocked(
        dir: &Path,
        protected: &[&Path],
        _lifecycle: &BackupDirectoryLease,
    ) -> Result<(), AppError> {
        #[cfg(test)]
        recovery_test_fault(RecoveryTestFault::Retention)?;
        let retain = crate::settings::effective_backup_retain_count();
        let entries = fs::read_dir(dir)
            .map_err(|error| AppError::io(dir, error))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| AppError::io(dir, error))?
            .into_iter()
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .map(|ext| ext == "db")
                    .unwrap_or(false)
            })
            .collect::<Vec<_>>();

        if entries.len() <= retain {
            return Ok(());
        }

        // Resolve every identity before deleting anything. Windows may open
        // the same backup through a differently cased leaf; lexical paths
        // cannot establish that it is safe to remove a selected recovery point.
        let protected_identities = protected
            .iter()
            .map(|path| fs::canonicalize(path).map_err(|error| AppError::io(path, error)))
            .collect::<Result<Vec<_>, _>>()?;
        let remove_count = entries.len().saturating_sub(retain);
        let mut sorted = entries
            .into_iter()
            .map(|entry| {
                let path = entry.path();
                let identity =
                    fs::canonicalize(&path).map_err(|error| AppError::io(&path, error))?;
                Ok((entry, identity))
            })
            .collect::<Result<Vec<_>, AppError>>()?;
        sorted.sort_by_key(|(entry, _)| entry.metadata().and_then(|m| m.modified()).ok());

        for (entry, _) in sorted
            .into_iter()
            .filter(|(_, identity)| !protected_identities.contains(identity))
            .take(remove_count)
        {
            fs::remove_file(entry.path()).map_err(|error| AppError::io(entry.path(), error))?;
        }
        Ok(())
    }

    fn validate_sqlite_integrity(conn: &Connection) -> Result<(), AppError> {
        let mut stmt = conn
            .prepare("PRAGMA quick_check;")
            .map_err(|e| AppError::Database(format!("检查数据库完整性失败: {e}")))?;
        let results = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| AppError::Database(format!("检查数据库完整性失败: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Database(format!("检查数据库完整性失败: {e}")))?;

        if results.len() == 1 && results[0].eq_ignore_ascii_case("ok") {
            return Ok(());
        }

        Err(AppError::localized(
            "backup.db.integrity_failed",
            format!("数据库备份完整性检查失败: {}", results.join("; ")),
            format!(
                "Database backup integrity check failed: {}",
                results.join("; ")
            ),
        ))
    }

    /// Validate that the external SQL created a recognizable CC Switch schema.
    ///
    /// These tables all existed in the oldest supported SQL-export schema
    /// (v3.8.x). Checking before migrations keeps header-only/truncated files
    /// from being completed by `create_tables_on_conn`, while allowing a valid
    /// backup whose user-owned configuration tables happen to contain no rows.
    fn validate_imported_schema(conn: &Connection) -> Result<(), AppError> {
        const REQUIRED_TABLES: &[&str] = &[
            "providers",
            "provider_endpoints",
            "mcp_servers",
            "prompts",
            "skills",
            "skill_repos",
            "settings",
        ];

        let mut missing = Vec::new();
        for table in REQUIRED_TABLES {
            if !Self::table_exists(conn, table)? {
                missing.push(*table);
            }
        }
        if !missing.is_empty() {
            let names = missing.join(", ");
            return Err(AppError::localized(
                "backup.sql.invalid_schema",
                format!("导入的 SQL 缺少 CC Switch 必需表：{names}"),
                format!("The imported SQL is missing required CC Switch tables: {names}"),
            ));
        }
        Ok(())
    }

    /// 导出数据库为 SQL 文本
    fn dump_sql(conn: &Connection, skip_tables: &[&str]) -> Result<String, AppError> {
        let mut output = String::new();
        let timestamp = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let user_version: i64 = conn
            .query_row("PRAGMA user_version;", [], |row| row.get(0))
            .unwrap_or(0);

        output.push_str(&format!(
            "{FYAGENT_SQL_EXPORT_HEADER}\n-- 生成时间: {timestamp}\n-- user_version: {user_version}\n"
        ));
        output.push_str("PRAGMA foreign_keys=OFF;\n");
        output.push_str(&format!("PRAGMA user_version={user_version};\n"));
        output.push_str("BEGIN TRANSACTION;\n");

        // 导出 schema
        let mut stmt = conn
            .prepare(
                "SELECT type, name, tbl_name, sql
                 FROM sqlite_master
                 WHERE sql NOT NULL AND type IN ('table','index','trigger','view')
                 ORDER BY type='table' DESC, name",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut tables = Vec::new();
        let mut triggers = Vec::new();
        let mut rows = stmt
            .query([])
            .map_err(|e| AppError::Database(e.to_string()))?;
        while let Some(row) = rows.next().map_err(|e| AppError::Database(e.to_string()))? {
            let obj_type: String = row.get(0).map_err(|e| AppError::Database(e.to_string()))?;
            let name: String = row.get(1).map_err(|e| AppError::Database(e.to_string()))?;
            let tbl_name: String = row.get(2).map_err(|e| AppError::Database(e.to_string()))?;
            let sql: String = row.get(3).map_err(|e| AppError::Database(e.to_string()))?;

            // 跳过 SQLite 内部对象（如 sqlite_sequence）
            if name.starts_with("sqlite_") {
                continue;
            }
            if RETIRED_MODULE_TABLES
                .iter()
                .any(|table| *table == name || *table == tbl_name)
            {
                continue;
            }

            if obj_type == "trigger" {
                if Self::is_retired_fde_trigger(&sql) {
                    continue;
                }
                triggers.push(sql);
                continue;
            }

            output.push_str(&sql);
            output.push_str(";\n");
            if obj_type == "table" {
                tables.push(name);
            }
        }

        // 导出数据
        for table in tables {
            if skip_tables.iter().any(|t| *t == table) {
                continue;
            }
            let columns = Self::get_table_columns(conn, &table)?;
            if columns.is_empty() {
                continue;
            }

            // 每行一条 INSERT 是导入慢的根源：恢复侧要为每条语句单独
            // 解析/准备/收尾，2 万行实测 21 秒（内存库上一样慢，说明是
            // 纯 CPU 而非 I/O）。合并成多行 VALUES 后同样数据 <100ms。
            // SQLite 从 3.7.11（2012）起支持多行 VALUES，且导入侧是通用
            // execute_batch，新旧两种格式都能读——向后兼容无忧。
            let quoted_table = Self::quote_identifier(&table);
            let quoted_columns = columns
                .iter()
                .map(|column| Self::quote_identifier(column))
                .collect::<Vec<_>>()
                .join(", ");
            let insert_prefix = format!("INSERT INTO {quoted_table} ({quoted_columns}) VALUES ");

            let mut stmt = conn
                .prepare(&format!("SELECT {quoted_columns} FROM {quoted_table}"))
                .map_err(|e| AppError::Database(e.to_string()))?;
            let mut rows = stmt
                .query([])
                .map_err(|e| AppError::Database(e.to_string()))?;

            let mut pending_rows = 0usize;
            let mut batch = String::new();
            while let Some(row) = rows.next().map_err(|e| AppError::Database(e.to_string()))? {
                let mut values = Vec::with_capacity(columns.len());
                for idx in 0..columns.len() {
                    let value = row
                        .get_ref(idx)
                        .map_err(|e| AppError::Database(e.to_string()))?;
                    values.push(Self::format_sql_value(value)?);
                }

                let row_sql = format!("({})", values.join(", "));
                let separator_bytes = usize::from(pending_rows > 0);
                if pending_rows > 0
                    && batch.len() + separator_bytes + row_sql.len() + 2 > INSERT_BATCH_MAX_BYTES
                {
                    batch.push_str(";\n");
                    output.push_str(&batch);
                    pending_rows = 0;
                }

                if pending_rows == 0 {
                    batch.clear();
                    batch.push_str(&insert_prefix);
                } else {
                    batch.push(',');
                }
                batch.push_str(&row_sql);
                pending_rows += 1;

                if pending_rows >= INSERT_BATCH_MAX_ROWS {
                    batch.push_str(";\n");
                    output.push_str(&batch);
                    pending_rows = 0;
                }
            }
            if pending_rows > 0 {
                batch.push_str(";\n");
                output.push_str(&batch);
            }
        }

        Self::dump_sqlite_sequences(conn, skip_tables, &mut output)?;

        // Triggers must be created after loading table data so they cannot
        // change dump rows or abandon the remainder of a multi-row INSERT.
        for sql in triggers {
            output.push_str(&sql);
            output.push_str(";\n");
        }

        output.push_str("COMMIT;\nPRAGMA foreign_keys=ON;\n");
        Ok(output)
    }

    fn dump_sqlite_sequences(
        conn: &Connection,
        skip_tables: &[&str],
        output: &mut String,
    ) -> Result<(), AppError> {
        if !Self::table_exists(conn, "sqlite_sequence")? {
            return Ok(());
        }

        let mut stmt = conn
            .prepare("SELECT name, seq FROM sqlite_sequence ORDER BY name")
            .map_err(|e| AppError::Database(format!("读取 AUTOINCREMENT 序列失败: {e}")))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| AppError::Database(format!("查询 AUTOINCREMENT 序列失败: {e}")))?;
        let mut values = Vec::new();
        while let Some(row) = rows.next().map_err(|e| AppError::Database(e.to_string()))? {
            let table: String = row
                .get(0)
                .map_err(|e| AppError::Database(format!("解析 AUTOINCREMENT 表名失败: {e}")))?;
            if skip_tables.iter().any(|skipped| *skipped == table) {
                continue;
            }
            let sequence = row
                .get_ref(1)
                .map_err(|e| AppError::Database(format!("解析表 {table} 序列失败: {e}")))?;
            values.push(format!(
                "({}, {})",
                Self::format_sql_value(ValueRef::Text(table.as_bytes()))?,
                Self::format_sql_value(sequence)?
            ));
        }

        // Data INSERTs update sqlite_sequence to MAX(rowid), which loses a
        // deleted high-water mark. Replace those derived values with the exact
        // source metadata after all user-table rows have been loaded.
        output.push_str("DELETE FROM sqlite_sequence;\n");
        if !values.is_empty() {
            output.push_str("INSERT INTO sqlite_sequence (name, seq) VALUES ");
            output.push_str(&values.join(","));
            output.push_str(";\n");
        }
        Ok(())
    }

    fn quote_identifier(identifier: &str) -> String {
        format!("\"{}\"", identifier.replace('"', "\"\""))
    }

    /// 获取表的列名列表
    fn get_table_columns(conn: &Connection, table: &str) -> Result<Vec<String>, AppError> {
        let quoted_table = Self::quote_identifier(table);
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({quoted_table})"))
            .map_err(|e| AppError::Database(e.to_string()))?;
        let iter = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut columns = Vec::new();
        for col in iter {
            columns.push(col.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(columns)
    }

    /// 格式化 SQL 值
    fn format_sql_value(value: ValueRef<'_>) -> Result<String, AppError> {
        match value {
            ValueRef::Null => Ok("NULL".to_string()),
            ValueRef::Integer(i) => Ok(i.to_string()),
            ValueRef::Real(f) => Ok(Self::format_sql_real(f)),
            ValueRef::Text(t) => match std::str::from_utf8(t) {
                // SQLite's SQL parser treats NUL as the end of the statement.
                // Keep readable literals for normal UTF-8, and use a hex cast
                // whenever a TEXT value cannot safely appear in SQL source.
                Ok(text) if !text.contains('\0') => {
                    let escaped = text.replace('\'', "''");
                    Ok(format!("'{escaped}'"))
                }
                _ => Ok(format!("CAST({} AS TEXT)", Self::format_sql_blob(t))),
            },
            ValueRef::Blob(bytes) => Ok(Self::format_sql_blob(bytes)),
        }
    }

    fn format_sql_real(value: f64) -> String {
        if value.is_nan() {
            // SQLite normalizes bound NaN values to NULL as well.
            return "NULL".to_string();
        }
        if value.is_infinite() {
            return if value.is_sign_negative() {
                "-9.0e999".to_string()
            } else {
                "9.0e999".to_string()
            };
        }
        if value == 0.0 && value.is_sign_negative() {
            return "-0.0".to_string();
        }

        let mut literal = value.to_string();
        if !literal.contains(['.', 'e', 'E']) {
            // Without a decimal point/exponent SQLite stores integer-valued
            // REALs as INTEGER in columns without REAL affinity (e.g. STRICT ANY).
            literal.push_str(".0");
        }
        literal
    }

    fn format_sql_blob(bytes: &[u8]) -> String {
        let mut s = String::from("X'");
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(&mut s, "{b:02X}");
        }
        s.push('\'');
        s
    }

    /// List all database backup files, sorted by creation time (newest first)
    pub fn list_backups() -> Result<Vec<BackupEntry>, AppError> {
        let _backup_file_guard = BackupDirectoryLease::acquire();
        let backup_dir = get_app_config_dir().join("backups");
        if !backup_dir.exists() {
            return Ok(vec![]);
        }
        Self::validate_backup_directory(&backup_dir)?;

        let mut entries: Vec<BackupEntry> = fs::read_dir(&backup_dir)
            .map_err(|e| AppError::io(&backup_dir, e))?
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let metadata = fs::symlink_metadata(e.path()).ok()?;
                if !metadata.is_file() || metadata.file_type().is_symlink() {
                    return None;
                }
                let filename = e.file_name().to_str()?.to_string();
                if !Self::is_restore_backup_leaf(&filename) {
                    return None;
                }
                let size_bytes = metadata.len();
                let created_at = metadata
                    .modified()
                    .ok()
                    .map(|t| {
                        let dt: chrono::DateTime<Utc> = t.into();
                        dt.to_rfc3339()
                    })
                    .unwrap_or_default();
                Some(BackupEntry {
                    filename,
                    size_bytes,
                    created_at,
                })
            })
            .collect();

        // Sort by created_at descending (newest first)
        entries.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(entries)
    }

    fn is_restore_backup_leaf(filename: &str) -> bool {
        if filename != filename.trim()
            || filename.len() < 4
            || filename.chars().count() > 255
            || !filename.ends_with(".db")
            || filename.contains("..")
            || filename
                .chars()
                .any(|character| character.is_control() || "/\\:<>\"|?*".contains(character))
        {
            return false;
        }
        let stem = filename
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !(stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit()
                && stem.as_bytes()[3] != b'0')
    }

    /// Restore database from a backup file. Returns the safety backup ID.
    pub fn restore_from_backup(&self, filename: &str) -> Result<String, AppError> {
        let tracker = RestoreTracker::new();
        self.restore_from_backup_tracked(filename, &tracker)?;
        tracker
            .finish(true)
            .safety_backup_filename
            .and_then(|name| {
                Path::new(&name)
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .ok_or_else(|| AppError::Database("database_safety_backup_missing".into()))
    }

    pub(crate) fn restore_from_backup_outcome(
        &self,
        filename: &str,
        tracker: &RestoreTracker,
    ) -> DatabaseRestoreOutcome {
        let restored = self.restore_from_backup_tracked(filename, tracker);
        if let Err(error) = restored.as_ref() {
            log::warn!(
                "Database restore failed in {:?}: {error}",
                tracker.snapshot().phase
            );
        }
        tracker.finish(restored.is_ok())
    }

    /// This proves current readability only; it cannot resolve restore identity.
    pub(crate) fn check_recovery_readability(&self) -> bool {
        let checked = (|| -> Result<bool, AppError> {
            let conn = lock_conn!(self.conn);
            let integrity: String =
                conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            Ok(integrity == "ok" && Self::get_user_version(&conn)? == super::SCHEMA_VERSION)
        })();
        match checked {
            Ok(readable) => readable,
            Err(error) => {
                log::warn!("Database recovery readability unavailable: {error}");
                false
            }
        }
    }

    #[cfg(test)]
    fn restore_from_backup_with_hook<F>(
        &self,
        filename: &str,
        before_replace: F,
    ) -> Result<String, AppError>
    where
        F: FnOnce(Option<&Path>) -> Result<(), AppError>,
    {
        let tracker = RestoreTracker::new();
        self.restore_from_backup_tracked_with_hook(filename, &tracker, before_replace)?;
        tracker
            .finish(true)
            .safety_backup_filename
            .and_then(|name| {
                Path::new(&name)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
            })
            .ok_or_else(|| AppError::Database("database_safety_backup_missing".into()))
    }

    fn restore_from_backup_tracked(
        &self,
        filename: &str,
        tracker: &RestoreTracker,
    ) -> Result<(), AppError> {
        self.restore_from_backup_tracked_with_hook(filename, tracker, |_| Ok(()))
    }

    fn restore_from_backup_tracked_with_hook<F>(
        &self,
        filename: &str,
        tracker: &RestoreTracker,
        before_replace: F,
    ) -> Result<(), AppError>
    where
        F: FnOnce(Option<&Path>) -> Result<(), AppError>,
    {
        // Security: validate filename to prevent path traversal
        if !Self::is_restore_backup_leaf(filename) {
            return Err(AppError::InvalidInput(
                "Invalid backup filename".to_string(),
            ));
        }

        let _credential_guard = self
            .provider_secret_guard
            .lock()
            .map_err(|_| AppError::Database("provider_import_failed".into()))?;
        let lifecycle = BackupDirectoryLease::acquire();

        let backup_dir = get_app_config_dir().join("backups");
        let backup_path = backup_dir.join(filename);
        Self::validate_backup_directory(&backup_dir)?;

        let metadata = fs::symlink_metadata(&backup_path)
            .map_err(|error| AppError::io(&backup_path, error))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(AppError::InvalidInput("Invalid backup file".into()));
        }

        #[cfg(target_os = "macos")]
        super::restrict_database_file(&backup_path)?;

        // Validate executable schema before creating a safety backup or touching the main DB.
        let source_conn = open_existing_database(&backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Self::reject_persistent_triggers(&source_conn)?;
        // Validate every new fallible migration before replacing the live database.
        // Keep the selected backup immutable as well.
        tracker.phase(RestorePhase::Candidate);
        #[cfg(test)]
        recovery_test_checkpoint(RestorePhase::Candidate);
        let mut candidate =
            Connection::open_in_memory().map_err(|e| AppError::Database(e.to_string()))?;
        {
            let copy = Backup::new(&source_conn, &mut candidate)
                .map_err(|e| AppError::Database(e.to_string()))?;
            Self::complete_recovery_copy(&copy)?;
        }
        Self::disarm_imported_triggers(&candidate)?;
        if Self::get_user_version(&candidate)? > super::SCHEMA_VERSION {
            return Err(AppError::Database(
                "database_backup_version_unsupported".into(),
            ));
        }
        Self::create_tables_on_conn(&candidate)?;
        Self::apply_schema_migrations_on_conn(&candidate)?;
        Self::drop_retired_fde_triggers_on_conn(&candidate)?;
        Self::assert_no_persistent_triggers(&candidate)?;
        Self::ensure_model_pricing_seeded_on_conn(&candidate)?;
        tracker.phase(RestorePhase::Archive);
        self.archive_retired_customer_project_data_before_replace()?;

        tracker.phase(RestorePhase::SafetyBackup);
        let proof = authorization::prepare(self)?;
        let mut main_conn = lock_conn!(self.conn);
        let mut expected_image = None;
        let safety_backup = Self::backup_database_file_from_conn_with_hook(
            &lifecycle,
            &main_conn,
            &[backup_path.as_path()],
            |temp_path, _| {
                expected_image = Some(Self::safety_image(temp_path)?);
                Ok(())
            },
        )?
        .ok_or_else(|| AppError::Database("database_safety_backup_missing".into()))?;
        before_replace(Some(&safety_backup))?;
        if Some(Self::safety_image(&safety_backup)?) != expected_image {
            return Err(AppError::Database("database_safety_backup_invalid".into()));
        }
        let safety_filename = safety_backup
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| AppError::Database("database_safety_backup_invalid".into()))?
            .to_string();
        tracker.safety_backup(safety_filename);
        // The file currently managed by this installation may still need
        // its local preimage. A backup cannot describe its current owner.
        Self::restore_tables(&main_conn, &candidate, &["proxy_live_backup"])?;
        tracker.begin_publish();
        #[cfg(test)]
        recovery_test_checkpoint(RestorePhase::Publish);
        let reauthenticate = Self::replace_from_candidate_preserving_receipts_locked(
            &mut main_conn,
            &candidate,
            &proof,
        )?;
        tracker.committed();
        if reauthenticate {
            tracker.reauthentication_warning();
        }
        drop(main_conn);

        tracker.phase(RestorePhase::Readback);
        let readback = (|| -> Result<(), AppError> {
            #[cfg(test)]
            recovery_test_fault(RecoveryTestFault::Readback)?;
            let main_conn = lock_conn!(self.conn);
            let integrity: String =
                main_conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            let expected_pricing: i64 =
                candidate.query_row("SELECT COUNT(*) FROM model_pricing", [], |row| row.get(0))?;
            let actual_pricing: i64 =
                main_conn.query_row("SELECT COUNT(*) FROM model_pricing", [], |row| row.get(0))?;
            if integrity != "ok"
                || Self::get_user_version(&main_conn)? != super::SCHEMA_VERSION
                || expected_pricing != actual_pricing
            {
                return Err(AppError::Database(
                    "database_restore_readback_failed".into(),
                ));
            }
            Self::assert_no_persistent_triggers(&main_conn)
        })();

        // Preserve both the selected immutable file and the new recovery point.
        if let Err(error) = Self::cleanup_db_backups_preserving_unlocked(
            &backup_dir,
            &[&backup_path, &safety_backup],
            &lifecycle,
        ) {
            log::warn!("Database restore retention failed: {error}");
            tracker.retention_warning();
        }
        readback?;
        log::info!("Database restored from backup: {filename}");
        Ok(())
    }

    /// Rename a backup file. Returns the new filename.
    pub fn rename_backup(old_filename: &str, new_name: &str) -> Result<String, AppError> {
        let _lifecycle = BackupDirectoryLease::acquire();
        // Validate old filename (path traversal + .db suffix)
        if old_filename.contains("..")
            || old_filename.contains('/')
            || old_filename.contains('\\')
            || !old_filename.ends_with(".db")
        {
            return Err(AppError::InvalidInput(
                "Invalid backup filename".to_string(),
            ));
        }

        // Clean new name
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "New name cannot be empty".to_string(),
            ));
        }

        // Length limit (without .db suffix)
        let name_part = trimmed.strip_suffix(".db").unwrap_or(trimmed);
        if name_part.len() > 100 {
            return Err(AppError::InvalidInput(
                "Name too long (max 100 characters)".to_string(),
            ));
        }

        // Prevent path traversal in new name
        if name_part.contains("..")
            || name_part.contains('/')
            || name_part.contains('\\')
            || name_part.contains('\0')
        {
            return Err(AppError::InvalidInput(
                "Invalid characters in new name".to_string(),
            ));
        }

        let new_filename = format!("{name_part}.db");

        let backup_dir = get_app_config_dir().join("backups");
        let old_path = backup_dir.join(old_filename);
        let new_path = backup_dir.join(&new_filename);

        if !old_path.exists() {
            return Err(AppError::InvalidInput(format!(
                "Backup file not found: {old_filename}"
            )));
        }

        if new_path.exists() {
            return Err(AppError::InvalidInput(format!(
                "A backup named '{new_filename}' already exists"
            )));
        }

        fs::rename(&old_path, &new_path).map_err(|e| AppError::io(&old_path, e))?;
        log::info!("Renamed backup: {old_filename} -> {new_filename}");
        Ok(new_filename)
    }

    /// Delete a backup file permanently.
    pub fn delete_backup(filename: &str) -> Result<(), AppError> {
        let _lifecycle = BackupDirectoryLease::acquire();
        // Validate filename (path traversal + .db suffix)
        if filename.contains("..")
            || filename.contains('/')
            || filename.contains('\\')
            || !filename.ends_with(".db")
        {
            return Err(AppError::InvalidInput(
                "Invalid backup filename".to_string(),
            ));
        }

        let backup_path = get_app_config_dir().join("backups").join(filename);
        if !backup_path.exists() {
            return Err(AppError::InvalidInput(format!(
                "Backup file not found: {filename}"
            )));
        }

        fs::remove_file(&backup_path).map_err(|e| AppError::io(&backup_path, e))?;
        log::info!("Deleted backup: {filename}");
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests;
