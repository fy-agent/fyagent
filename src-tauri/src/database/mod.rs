//! 数据库模块 - SQLite 数据持久化
//!
//! 此模块提供应用的核心数据存储功能，包括：
//! - 供应商配置管理
//! - MCP 服务器配置
//! - 提示词管理
//! - Skills 管理
//! - 通用设置存储
//!
//! ## 架构设计
//!
//! ```text
//! database/
//! ├── mod.rs        - Database 结构体 + 初始化
//! ├── schema.rs     - 表结构定义 + Schema 迁移
//! ├── backup.rs     - SQL 导入导出 + 快照备份
//! ├── migration.rs  - JSON → SQLite 数据迁移
//! └── dao/          - 数据访问对象
//!     ├── providers.rs
//!     ├── mcp.rs
//!     ├── prompts.rs
//!     ├── skills.rs
//!     └── settings.rs
//! ```

pub(crate) mod backup;
pub(crate) mod dao;
mod migration;
pub(crate) mod retired_customer_projects;
mod schema;

#[cfg(test)]
mod tests;

// DAO 类型导出供外部使用
pub(crate) use dao::provider_credentials::{CredentialStorage, ProviderCredentialRecord};
pub(crate) use dao::providers_seed::{
    is_official_seed_id, CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID, CODEX_OFFICIAL_PROVIDER_ID,
    GROKBUILD_OFFICIAL_PROVIDER_ID,
};
pub(crate) use dao::proxy::{PRICING_SOURCE_REQUEST, PRICING_SOURCE_RESPONSE};
pub use dao::FailoverQueueItem;
pub use dao::Profile;

use crate::config::get_app_config_dir;
use crate::error::AppError;
#[cfg(test)]
use rusqlite::hooks::Action;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;

// DAO 方法通过 impl Database 提供，无需额外导出

/// 当前 Schema 版本号
/// 每次修改表结构时递增，并在 schema.rs 中添加相应的迁移逻辑
pub(crate) const SCHEMA_VERSION: i32 = 30;

/// 安全地序列化 JSON，避免 unwrap panic
pub(crate) fn to_json_string<T: Serialize>(value: &T) -> Result<String, AppError> {
    serde_json::to_string(value)
        .map_err(|e| AppError::Config(format!("JSON serialization failed: {e}")))
}

/// 安全地获取 Mutex 锁，避免 unwrap panic
macro_rules! lock_conn {
    ($mutex:expr) => {
        $mutex
            .lock()
            .map_err(|e| AppError::Database(format!("Mutex lock failed: {}", e)))?
    };
}

// 导出宏供子模块使用
pub(crate) use lock_conn;

/// Reserve the leaf before SQLite opens it, so its default creation mode never
/// applies to a database or historical archive.
fn create_database_file(path: &Path) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    drop(file);
    Ok(())
}

#[cfg(target_os = "macos")]
fn restrict_database_file(path: &Path) -> Result<(), AppError> {
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};

    let metadata = std::fs::symlink_metadata(path).map_err(|e| AppError::io(path, e))?;
    if !metadata.is_file() {
        return Err(AppError::InvalidInput("Invalid database file".into()));
    }
    if metadata.permissions().mode() & 0o7777 != 0o600 {
        let filename = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|e| AppError::io(path, e.into()))?;
        // Closing another descriptor to a live SQLite inode can release this
        // process's POSIX locks. chmod the leaf without following a swapped link.
        // SAFETY: filename is NUL-terminated and lives for the entire call.
        let result = unsafe {
            libc::fchmodat(
                libc::AT_FDCWD,
                filename.as_ptr(),
                0o600,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result != 0 {
            return Err(AppError::io(path, std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

/// Open the prepared leaf without recreating it if it was removed. SQLite's
/// NOFOLLOW also checks parent components, so resolve legitimate directory
/// aliases (e.g. macOS /var) without resolving a link at the database itself.
fn open_existing_database(path: &Path, flags: OpenFlags) -> Result<Connection, AppError> {
    #[cfg(target_os = "macos")]
    let path = {
        let name = path
            .file_name()
            .ok_or_else(|| AppError::InvalidInput("Invalid database path".into()))?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::canonicalize(parent)
            .map_err(|e| AppError::io(parent, e))?
            .join(name)
    };
    #[cfg(target_os = "macos")]
    let flags = flags | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    Connection::open_with_flags(path, flags - OpenFlags::SQLITE_OPEN_CREATE)
        .map_err(|e| AppError::Database(e.to_string()))
}

/// 数据库连接封装
///
/// 使用 Mutex 包装 Connection 以支持在多线程环境（如 Tauri State）中共享。
/// rusqlite::Connection 本身不是 Sync 的，因此需要这层包装。
pub struct Database {
    pub(crate) log_count_cache: Mutex<Option<crate::services::usage_stats::LogCountCache>>,
    pub(crate) conn: Mutex<Connection>,
    // Injected dependency for the Provider persistence compatibility facade.
    // DAO methods never access the native backend themselves.
    pub(crate) provider_secrets:
        crate::services::secret::SecretService<Box<dyn crate::services::secret::SecretBackend>>,
    pub(crate) provider_secret_guard: Mutex<()>,
    pub(crate) credential_stores: crate::services::secret::CredentialStores,
}

impl Database {
    /// Install a connection-local test listener after production cloud retirement.
    /// This is a dirty hint, not a commit notification; never reenter this DB in the callback.
    #[cfg(test)]
    pub(crate) fn set_change_listener(
        &self,
        listener: impl Fn(&str) + Send + 'static,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.update_hook(Some(
            move |action: Action, _database: &str, table: &str, _row_id: i64| {
                if matches!(
                    action,
                    Action::SQLITE_INSERT | Action::SQLITE_UPDATE | Action::SQLITE_DELETE
                ) {
                    listener(table);
                }
            },
        ));
        Ok(())
    }

    /// 初始化数据库连接并创建表
    ///
    /// 数据库文件位于 `~/.fyagent/fyagent.db`
    pub fn init() -> Result<Self, AppError> {
        Self::init_with_provider_secrets(Box::new(
            crate::services::secret::NativeSecretBackend::new(),
        ))
    }

    #[cfg(feature = "test-hooks")]
    pub fn init_with_memory_secrets_for_test() -> Result<Self, AppError> {
        Self::init_with_provider_secrets(Box::new(
            crate::services::secret::MemorySecretBackend::new(),
        ))
    }

    #[cfg(feature = "test-hooks")]
    pub fn seed_legacy_provider_for_test(
        &self,
        app: &str,
        provider: &crate::provider::Provider,
    ) -> Result<(), AppError> {
        self.save_provider_record(app, provider)
    }

    pub(crate) fn init_after_import(
        publication: Option<&migration::Publication>,
    ) -> Result<Self, AppError> {
        Self::init_with_import(
            Box::new(crate::services::secret::NativeSecretBackend::new()),
            publication,
        )
    }

    fn init_with_provider_secrets(
        backend: Box<dyn crate::services::secret::SecretBackend>,
    ) -> Result<Self, AppError> {
        Self::init_with_import(backend, None)
    }

    fn init_with_import(
        backend: Box<dyn crate::services::secret::SecretBackend>,
        publication: Option<&migration::Publication>,
    ) -> Result<Self, AppError> {
        let db_path = get_app_config_dir().join("fyagent.db");

        let (db_exists, conn) = if let Some(published) = publication {
            (true, published.open(&db_path)?)
        } else {
            // 确保父目录存在
            if let Some(parent) = db_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
            }

            #[cfg(target_os = "macos")]
            let db_exists = match create_database_file(&db_path) {
                Ok(()) => false,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    restrict_database_file(&db_path)?;
                    true
                }
                Err(e) => return Err(AppError::io(&db_path, e)),
            };
            #[cfg(windows)]
            let db_exists = db_path.exists();

            #[cfg(target_os = "macos")]
            let conn = open_existing_database(&db_path, OpenFlags::default())?;
            #[cfg(windows)]
            let conn = Connection::open(&db_path).map_err(|e| AppError::Database(e.to_string()))?;

            (db_exists, conn)
        };

        // 启用外键约束
        conn.execute("PRAGMA foreign_keys = ON;", [])
            .map_err(|e| AppError::Database(e.to_string()))?;
        if !db_exists {
            // For a brand-new database, configure incremental auto-vacuum
            // before creating any tables so no rebuild is needed later.
            conn.execute("PRAGMA auto_vacuum = INCREMENTAL;", [])
                .map_err(|e| AppError::Database(e.to_string()))?;
        }
        let db = Self {
            conn: Mutex::new(conn),
            provider_secrets: crate::services::secret::SecretService::new(backend),
            provider_secret_guard: Mutex::new(()),
            credential_stores: crate::services::secret::CredentialStores::new()?,
            log_count_cache: Mutex::new(None),
        };
        // Recognize the existing version before any schema write. A failed
        // safety snapshot authorizes no create_tables or migration work.
        {
            let conn = lock_conn!(db.conn);
            let version = Self::get_user_version(&conn)?;
            drop(conn);
            if version > SCHEMA_VERSION {
                return Err(AppError::Database(format!(
                    "数据库版本过新（{version}），当前应用仅支持 {SCHEMA_VERSION}，请升级应用后再尝试。"
                )));
            }
            if db_exists && version < SCHEMA_VERSION {
                log::info!(
                    "Creating pre-migration database backup (v{version} → v{SCHEMA_VERSION})"
                );
                db.upgrade_from(version)?;
            } else {
                db.create_tables()?;
                db.apply_schema_migrations()?;
            }
        }

        if let Err(e) = db.ensure_incremental_auto_vacuum() {
            log::warn!("Failed to ensure incremental auto-vacuum: {e}");
        }
        db.initialize_model_pricing()?;
        if let Err(e) = crate::services::model_pricing::sync_local_model_pricing(&db) {
            log::warn!("Failed to sync local model pricing file: {e}");
        }

        // Startup cleanup: prune old logs and reclaim space
        if let Err(e) = db.cleanup_old_stream_check_logs(7) {
            log::warn!("Startup stream_check_logs cleanup failed: {e}");
        }
        if let Err(e) = db.rollup_and_prune(30) {
            log::warn!("Startup rollup_and_prune failed: {e}");
        }
        // Reclaim disk space after cleanup
        {
            let conn = lock_conn!(db.conn);
            if let Err(e) = Self::incremental_vacuum_on_conn(&conn) {
                log::warn!("Startup incremental vacuum failed: {e}");
            }
        }

        Ok(db)
    }

    /// 读取磁盘上数据库的 `user_version`；仅当它比应用支持的 [`SCHEMA_VERSION`]
    /// 更新时返回 `Some(version)`。
    ///
    /// 用于初始化失败后判断是否为「数据库版本过新（应用过旧，需升级应用）」的可恢复
    /// 场景——此时不应反复弹出无效的重试对话框，而应引导用户在应用内升级。
    pub fn stored_user_version_exceeds_supported(
        db_path: &std::path::Path,
    ) -> Result<Option<i32>, AppError> {
        if !db_path.exists() {
            return Ok(None);
        }
        #[cfg(target_os = "macos")]
        restrict_database_file(db_path)?;
        let conn = open_existing_database(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let version = Self::get_user_version(&conn)?;
        Ok((version > SCHEMA_VERSION).then_some(version))
    }

    /// Advance this data version when adding default prices or price repairs.
    /// The marker and rows commit together; an interrupted startup is retryable.
    fn initialize_model_pricing(&self) -> Result<(), AppError> {
        const PRICE_VERSION: &str = "2026-12-12.1";
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let ready: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key='model_pricing_data_version' AND value=?1)
             AND EXISTS(SELECT 1 FROM model_pricing)",
            [PRICE_VERSION],
            |row| row.get(0),
        )?;
        if !ready {
            Self::ensure_model_pricing_seeded_on_conn(&tx)?;
            tx.execute(
                "INSERT INTO settings(key,value) VALUES('model_pricing_data_version',?1)
                ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [PRICE_VERSION],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 创建内存数据库（用于测试）
    pub fn memory() -> Result<Self, AppError> {
        let conn = Connection::open_in_memory().map_err(|e| AppError::Database(e.to_string()))?;

        // 启用外键约束
        conn.execute("PRAGMA foreign_keys = ON;", [])
            .map_err(|e| AppError::Database(e.to_string()))?;
        conn.execute("PRAGMA auto_vacuum = INCREMENTAL;", [])
            .map_err(|e| AppError::Database(e.to_string()))?;
        let db = Self {
            conn: Mutex::new(conn),
            provider_secrets: crate::services::secret::SecretService::new(Box::new(
                crate::services::secret::MemorySecretBackend::new(),
            )),
            provider_secret_guard: Mutex::new(()),
            credential_stores: crate::services::secret::CredentialStores::new()?,
            log_count_cache: Mutex::new(None),
        };
        db.create_tables()?;
        db.initialize_model_pricing()?;

        Ok(db)
    }

    pub(crate) fn get_auto_vacuum_mode(conn: &Connection) -> Result<i32, AppError> {
        conn.query_row("PRAGMA auto_vacuum;", [], |row| row.get(0))
            .map_err(|e| AppError::Database(format!("读取 auto_vacuum 失败: {e}")))
    }

    /// 回收全部空闲页。`PRAGMA incremental_vacuum` 每释放一页产出一行结果，
    /// 必须把结果读完才会回收完；`execute_batch` 只 step 一次，只能回收 1 页。
    pub(crate) fn incremental_vacuum_on_conn(conn: &Connection) -> Result<(), AppError> {
        let mut stmt = conn
            .prepare("PRAGMA incremental_vacuum;")
            .map_err(|e| AppError::Database(format!("执行 incremental_vacuum 失败: {e}")))?;
        let mut rows = stmt
            .query([])
            .map_err(|e| AppError::Database(format!("执行 incremental_vacuum 失败: {e}")))?;
        while rows
            .next()
            .map_err(|e| AppError::Database(format!("执行 incremental_vacuum 失败: {e}")))?
            .is_some()
        {}
        Ok(())
    }

    fn has_user_tables(conn: &Connection) -> Result<bool, AppError> {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| AppError::Database(format!("读取表数量失败: {e}")))?;
        Ok(count > 0)
    }

    pub(crate) fn ensure_incremental_auto_vacuum_on_conn(
        conn: &Connection,
    ) -> Result<bool, AppError> {
        let mode = Self::get_auto_vacuum_mode(conn)?;
        if mode == 2 {
            return Ok(false);
        }

        let has_tables = Self::has_user_tables(conn)?;
        conn.execute("PRAGMA auto_vacuum = INCREMENTAL;", [])
            .map_err(|e| AppError::Database(format!("设置 auto_vacuum 失败: {e}")))?;

        if !has_tables {
            return Ok(false);
        }

        conn.execute("VACUUM;", [])
            .map_err(|e| AppError::Database(format!("执行 VACUUM 失败: {e}")))?;
        conn.execute("PRAGMA foreign_keys = ON;", [])
            .map_err(|e| AppError::Database(format!("恢复 foreign_keys 失败: {e}")))?;
        Ok(true)
    }

    pub(crate) fn ensure_incremental_auto_vacuum(&self) -> Result<bool, AppError> {
        let mode = {
            let conn = lock_conn!(self.conn);
            Self::get_auto_vacuum_mode(&conn)?
        };
        if mode == 2 {
            return Ok(false);
        }

        let has_tables = {
            let conn = lock_conn!(self.conn);
            Self::has_user_tables(&conn)?
        };
        if has_tables {
            log::info!(
                "Detected auto_vacuum={mode}, rebuilding database to enable incremental vacuum"
            );
            self.backup_database_file()?;
        }

        let rebuilt = {
            let conn = lock_conn!(self.conn);
            Self::ensure_incremental_auto_vacuum_on_conn(&conn)?
        };

        if rebuilt {
            log::info!("Incremental auto-vacuum enabled after database rebuild");
        } else {
            log::info!("Incremental auto-vacuum configured for new database");
        }

        Ok(rebuilt)
    }

    /// 检查 MCP 服务器表是否为空
    pub fn is_mcp_table_empty(&self) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM mcp_servers", [], |row| row.get(0))
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(count == 0)
    }

    /// 检查提示词表是否为空
    pub fn is_prompts_table_empty(&self) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM prompts", [], |row| row.get(0))
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(count == 0)
    }
}

#[test]
fn pricing_version_skips_second_seed_and_preserves_custom_values() {
    let db = Database::memory().unwrap();
    {
        let conn = db.conn.lock().unwrap();
        conn.execute_batch("UPDATE model_pricing SET input_cost_per_million='99.99' WHERE model_id='o3-mini';
            CREATE TEMP TRIGGER count_seed_attempt BEFORE INSERT ON model_pricing BEGIN SELECT RAISE(ABORT,'seed repeated'); END;").unwrap();
    }
    db.initialize_model_pricing().unwrap();
    let conn = db.conn.lock().unwrap();
    let value: String = conn
        .query_row(
            "SELECT input_cost_per_million FROM model_pricing WHERE model_id='o3-mini'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(value, "99.99");
}
