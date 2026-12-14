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
mod tests {
    mod recovery_outcome_tests {
        include!("backup/recovery_tests.rs");
    }
    mod upgrade_backup_tests {
        include!("backup/upgrade_backup_tests.rs");
        include!("backup/upgrade_atomic_tests.rs");
    }
    mod fde_restore_tests {
        include!("fde_restore_tests.rs");
    }
    use super::{BackupDirectoryLease, Database, FYAGENT_SQL_EXPORT_HEADER};
    use crate::error::AppError;
    use crate::settings::{get_settings, update_settings, AppSettings};
    use rusqlite::Connection;
    use serial_test::serial;

    #[cfg(target_os = "macos")]
    #[test]
    #[serial]
    fn database_exports_and_binary_backups_are_owner_only() -> Result<(), Box<dyn std::error::Error>>
    {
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
        let mode =
            |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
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
    fn database_open_rejects_symlink_without_changing_target(
    ) -> Result<(), Box<dyn std::error::Error>> {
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
        assert!(super::open_existing_database(&db_path, rusqlite::OpenFlags::default()).is_err());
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
        let legacy_sql = format!("{sql}\nINSERT INTO settings (key, value) VALUES ('proxy_access_key', 'old-lan-secret');\n");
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

    struct TestHomeGuard {
        previous_test_home: Option<std::ffi::OsString>,
        temp_dir: tempfile::TempDir,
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

    impl TestHomeGuard {
        fn new() -> Self {
            let temp_dir = tempfile::tempdir().expect("create isolated test home");
            let previous_test_home = std::env::var_os("FYAGENT_TEST_HOME");
            std::env::set_var("FYAGENT_TEST_HOME", temp_dir.path());
            let config_dir = temp_dir.path().join(".fyagent");
            std::fs::create_dir_all(&config_dir).expect("create isolated config directory");
            std::fs::File::create(config_dir.join("fyagent.db"))
                .expect("create isolated database sentinel");
            let guard = Self {
                previous_test_home,
                temp_dir,
            };
            let resolved = crate::config::get_app_config_dir();
            assert!(
                resolved.starts_with(guard.path()),
                "isolated test home resolved outside its temp directory: {}",
                resolved.display()
            );
            guard
        }

        fn path(&self) -> &std::path::Path {
            self.temp_dir.path()
        }
    }

    impl Drop for TestHomeGuard {
        fn drop(&mut self) {
            match self.previous_test_home.take() {
                Some(previous) => std::env::set_var("FYAGENT_TEST_HOME", previous),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
        }
    }

    struct SettingsGuard {
        previous: AppSettings,
    }

    impl SettingsGuard {
        fn with_backup_retain_count(retain: u32) -> Self {
            let previous = get_settings();
            let mut next = previous.clone();
            next.backup_retain_count = Some(retain);
            update_settings(next).expect("set backup retention for test");
            Self { previous }
        }
    }

    impl Drop for SettingsGuard {
        fn drop(&mut self) {
            let _ = update_settings(self.previous.clone());
        }
    }

    #[test]
    fn retired_customer_project_tables_are_not_local_receipt_preserve() {
        for table in super::RETIRED_MODULE_TABLES {
            assert!(!super::LOCAL_ONLY_RECEIPT_TABLES.contains(table), "{table}");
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
        let row_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM providers", [], |row| row.get(0))?;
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
        let payload = "x".repeat(super::INSERT_BATCH_MAX_BYTES / 2 + 1024);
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
                .all(|statement| statement.len() <= super::INSERT_BATCH_MAX_BYTES),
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

        let first: String =
            target.query_row("SELECT value FROM first_table", [], |row| row.get(0))?;
        let second: i64 =
            target.query_row("SELECT value FROM second_table", [], |row| row.get(0))?;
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
        let published_conn = Connection::open_with_flags(
            &published_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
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
            super::LOCAL_ONLY_RECEIPT_TABLES,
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
            super::LOCAL_ONLY_RECEIPT_TABLES,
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
            let safety_path = safety_path.ok_or_else(|| {
                AppError::Config("restore should create a safety backup".to_string())
            })?;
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
            let stream_logs =
                conn.query_row("SELECT COUNT(*) FROM stream_check_logs", [], |row| {
                    row.get(0)
                })?;
            let rollups =
                conn.query_row("SELECT COUNT(*) FROM usage_daily_rollups", [], |row| {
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

    #[test]
    #[serial]
    fn sql_never_reinstates_foreign_write_authority_or_displaces_local_receipts(
    ) -> Result<(), AppError> {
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
}
