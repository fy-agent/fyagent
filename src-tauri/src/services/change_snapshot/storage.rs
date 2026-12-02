use super::*;
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::fs::{self, OpenOptions};
use std::io::Read;

pub(super) fn directory() -> PathBuf {
    #[cfg(test)]
    {
        static ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        ROOT.get_or_init(|| tempfile::tempdir().expect("private test history"))
            .path()
            .canonicalize()
            .expect("canonical test directory")
            .join("change-snapshots")
    }
    #[cfg(not(test))]
    config::get_home_dir()
        .join(".fyagent")
        .join("change-snapshots")
}

fn check_file(path: &Path) -> Result<(), AppError> {
    config::validate_user_file_path(path)?;
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(AppError::io(path, e)),
        };
        if !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.mode() & 0o077 != 0
            || metadata.uid() != unsafe { libc::geteuid() }
        {
            return Err(error("snapshot_store_permissions"));
        }
        macos_private::require_no_acl(path)?;
    }
    #[cfg(target_os = "windows")]
    if path.try_exists().map_err(|e| AppError::io(path, e))? {
        windows_private::validate(path, false)?;
    }
    Ok(())
}

fn prepare_directory(directory: &Path, create: bool) -> Result<(), AppError> {
    config::validate_user_file_path(&directory.join("history.sqlite3"))?;
    #[cfg(target_os = "windows")]
    {
        windows_private::prepare_directory(directory, create)?;
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        if create {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)
                .map_err(|e| AppError::io(directory, e))?;
        }
        let meta = fs::symlink_metadata(directory).map_err(|e| AppError::io(directory, e))?;
        if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
            return Err(error("snapshot_store_permissions"));
        }
        macos_private::require_no_acl(directory)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[path = "macos_private.rs"]
mod macos_private;

#[cfg(target_os = "windows")]
#[path = "windows_private.rs"]
mod windows_private;

// The OS releases this lease even after an abrupt exit. Only its exclusive
// holder may discard a previous writer's unpublished staging rows.
pub(super) struct Lease {
    directory: PathBuf,
    _file: fs::File,
}

impl Lease {
    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn duplicate_for_test(&self) -> std::io::Result<fs::File> {
        self._file.try_clone()
    }
}

#[cfg(target_os = "macos")]
impl Drop for Lease {
    fn drop(&mut self) {
        // flock is attached to the open file description. A concurrent fork
        // can hold a duplicate until exec even after this process closes it.
        let _ = rustix::fs::flock(&self._file, rustix::fs::FlockOperation::Unlock);
    }
}

pub(super) fn lease_busy(source: &std::io::Error) -> bool {
    #[cfg(target_os = "macos")]
    {
        source.kind() == std::io::ErrorKind::WouldBlock
    }
    #[cfg(target_os = "windows")]
    {
        source.raw_os_error()
            == Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32)
    }
}

pub(super) fn lease(directory: &Path) -> Result<Lease, AppError> {
    prepare_directory(directory, true)?;
    let path = directory.join("writer.lock");
    check_file(&path)?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .share_mode(0)
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(&path).map_err(|e| AppError::io(&path, e))?;
    #[cfg(target_os = "macos")]
    {
        check_file(&path)?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|e| AppError::io(&path, e.into()))?;
    }
    Ok(Lease {
        directory: directory.to_path_buf(),
        _file: file,
    })
}

pub(crate) fn normalize_database_path(path: &Path) -> String {
    let mut suffix = Vec::new();
    let mut current = Some(path);
    while let Some(candidate) = current {
        if let Ok(canonical) = fs::canonicalize(candidate) {
            let mut resolved = canonical;
            for component in suffix.into_iter().rev() {
                resolved.push(component);
            }
            return resolved.to_string_lossy().into_owned();
        }
        let Some(name) = candidate.file_name() else {
            break;
        };
        suffix.push(name.to_os_string());
        current = candidate.parent();
    }
    path.to_string_lossy().into_owned()
}

pub(crate) fn business_database_identity(
    db: &crate::database::Database,
) -> Result<String, AppError> {
    let file_path = {
        let conn = db
            .conn
            .lock()
            .map_err(|e| AppError::Database(format!("Mutex lock failed: {e}")))?;
        let mut stmt = conn.prepare("PRAGMA database_list")?;
        let mut rows = stmt.query([])?;
        let mut main_file = None;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            if name == "main" {
                let file: String = row.get(2)?;
                if !file.is_empty() {
                    main_file = Some(PathBuf::from(file));
                }
                break;
            }
        }
        main_file
    };
    let path = file_path.unwrap_or_else(|| config::get_app_config_dir().join("fyagent.db"));
    Ok(normalize_database_path(&path))
}

pub(crate) fn verify_legacy_database_identity(
    db: &crate::database::Database,
    affected_paths: &[String],
) -> Result<(), AppError> {
    let active = business_database_identity(db)?;
    let active_display = config::display_user_path(Path::new(&active));
    let home = config::get_home_dir();
    let matches = affected_paths.iter().any(|recorded| {
        if recorded == &active_display {
            return true;
        }
        let expanded = if let Some(rest) = recorded
            .strip_prefix("~/")
            .or_else(|| recorded.strip_prefix("~\\"))
        {
            home.join(rest)
        } else {
            PathBuf::from(recorded)
        };
        normalize_database_path(&expanded) == active
    });
    if !matches {
        return Err(AppError::Conflict(
            "旧快照缺少可验证的数据库标识或与当前数据库不一致，已拒绝撤销".into(),
        ));
    }
    Ok(())
}

const SIDECAR_NAMES: [&str; 3] = [
    "history.sqlite3-journal",
    "history.sqlite3-wal",
    "history.sqlite3-shm",
];

enum OpenError {
    App(AppError),
    NeedsJournalRecovery(rusqlite::Error),
}

impl From<AppError> for OpenError {
    fn from(error: AppError) -> Self {
        Self::App(error)
    }
}

fn has_journal_sidecar(directory: &Path) -> bool {
    SIDECAR_NAMES
        .iter()
        .any(|name| directory.join(name).try_exists().unwrap_or(false))
}

fn map_sqlite_open_error(directory: &Path, create: bool, err: rusqlite::Error) -> OpenError {
    if !create
        && has_journal_sidecar(directory)
        && matches!(
            &err,
            rusqlite::Error::SqliteFailure(ffi_err, _)
                if matches!(ffi_err.code, ErrorCode::ReadOnly | ErrorCode::CannotOpen)
        )
    {
        return OpenError::NeedsJournalRecovery(err);
    }
    OpenError::App(AppError::from(err))
}

fn has_fyagent_sqlite_header(path: &Path) -> Result<bool, AppError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = options.open(path).map_err(|e| AppError::io(path, e))?;
    let mut header = [0u8; 100];
    match file.read_exact(&mut header) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(e) => return Err(AppError::io(path, e)),
    }
    let user_version = i32::from_be_bytes([header[60], header[61], header[62], header[63]]);
    let app_id = i32::from_be_bytes([header[68], header[69], header[70], header[71]]);
    Ok(&header[..16] == b"SQLite format 3\0".as_slice()
        && app_id == 0x4659534E
        && user_version == 1)
}

fn open_inner(directory: &Path, create: bool) -> Result<Option<Connection>, OpenError> {
    let path = directory.join("history.sqlite3");
    check_file(&path)?;
    if !path.try_exists().map_err(|e| AppError::io(&path, e))? && !create {
        return Ok(None);
    }
    prepare_directory(directory, create)?;
    // SQLite may open these itself, including during crash recovery.
    for name in SIDECAR_NAMES {
        check_file(&directory.join(name))?;
    }
    if create {
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(AppError::io(&path, e).into()),
        }
    }
    check_file(&path)?;
    // A crash between private create_new and SQLite initialization leaves an
    // empty primary. Readers leave it alone. Only the leased writer initializes it.
    let fresh = fs::metadata(&path)
        .map_err(|e| AppError::io(&path, e))?
        .len()
        == 0;
    if fresh {
        for ext in ["sqlite3-journal", "sqlite3-wal", "sqlite3-shm"] {
            let sidecar = path.with_extension(ext);
            if sidecar
                .try_exists()
                .map_err(|e| AppError::io(&sidecar, e))?
            {
                return Err(error("snapshot_unrecognized_store").into());
            }
        }
        if !create {
            return Ok(None);
        }
    }
    let flags = if create {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let conn = Connection::open_with_flags(&path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)
        .map_err(|err| map_sqlite_open_error(directory, create, err))?;
    conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")
        .map_err(|err| map_sqlite_open_error(directory, create, err))?;
    if fresh {
        conn.execute_batch("BEGIN IMMEDIATE; PRAGMA application_id=0x4659534E; PRAGMA user_version=1;
            CREATE TABLE history(
                seq INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, created TEXT NOT NULL,
                action TEXT NOT NULL, title TEXT NOT NULL, apps TEXT NOT NULL,
                paths TEXT NOT NULL, domain TEXT NOT NULL, undone TEXT, published INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE files(
                id TEXT NOT NULL REFERENCES history(id) ON DELETE CASCADE,
                path TEXT NOT NULL, preimage BLOB, posthash TEXT, PRIMARY KEY(id,path)
            ); COMMIT;")
            .map_err(|err| map_sqlite_open_error(directory, create, err))?;
    } else {
        let id: i32 = conn
            .pragma_query_value(None, "application_id", |r| r.get(0))
            .map_err(|err| map_sqlite_open_error(directory, create, err))?;
        let version: i32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|err| map_sqlite_open_error(directory, create, err))?;
        if id != 0x4659534E || version != 1 {
            return Err(error("snapshot_unrecognized_store").into());
        }
    }
    if create {
        conn.execute_batch("PRAGMA secure_delete=ON")
            .map_err(|err| map_sqlite_open_error(directory, create, err))?;
    }
    Ok(Some(conn))
}

fn open(directory: &Path, create: bool) -> Result<Option<Connection>, AppError> {
    match open_inner(directory, create) {
        Ok(conn) => Ok(conn),
        Err(OpenError::App(err)) => Err(err),
        Err(OpenError::NeedsJournalRecovery(err)) => Err(AppError::from(err)),
    }
}

fn recover_hot_journal(directory: &Path) -> Result<(), AppError> {
    let path = directory.join("history.sqlite3");
    check_file(&path)?;
    for name in SIDECAR_NAMES {
        check_file(&directory.join(name))?;
    }
    if !has_fyagent_sqlite_header(&path)? {
        return Err(error("snapshot_unrecognized_store"));
    }
    let lease = lease(directory)?;
    let conn = open(&lease.directory, true)?.ok_or_else(|| error("snapshot_store_missing"))?;
    let _: i64 = conn.query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))?;
    drop(conn);
    drop(lease);
    Ok(())
}

pub(super) fn reader(directory: &Path) -> Result<Option<Connection>, AppError> {
    match open_inner(directory, false) {
        Ok(conn) => Ok(conn),
        Err(OpenError::App(err)) => Err(err),
        Err(OpenError::NeedsJournalRecovery(sqlite_err)) => {
            recover_hot_journal(directory)?;
            match open_inner(directory, false) {
                Ok(conn) => Ok(conn),
                Err(OpenError::App(err)) => Err(err),
                Err(OpenError::NeedsJournalRecovery(_)) => Err(AppError::from(sqlite_err)),
            }
        }
    }
}

pub(super) fn writer(lease: &Lease) -> Result<Connection, AppError> {
    let conn = open(&lease.directory, true)?.ok_or_else(|| error("snapshot_store_missing"))?;
    conn.execute_batch("BEGIN IMMEDIATE")?;
    Ok(conn)
}

pub(super) const COLUMNS: &str = "id,created,action,title,apps,paths,undone";

pub(super) fn summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChangeSnapshotSummary> {
    fn strings(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<Vec<String>> {
        serde_json::from_str(&row.get::<_, String>(idx)?).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, Box::new(e))
        })
    }
    let undone_at: Option<String> = row.get(6)?;
    Ok(ChangeSnapshotSummary {
        snapshot_id: row.get(0)?,
        created_at: row.get(1)?,
        action_type: row.get(2)?,
        summary: row.get(3)?,
        apps: strings(row, 4)?,
        affected_paths: strings(row, 5)?,
        can_undo: undone_at.is_none(),
        undone_at,
    })
}
