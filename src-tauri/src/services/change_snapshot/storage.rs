use super::*;
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::fs::{self, OpenOptions};
use std::io::Read;

pub(super) fn directory() -> PathBuf {
    #[cfg(test)]
    {
        if let Some(home) = ASSIGNMENT_TEST_HOME.get() {
            return home.join("process-fixture-history");
        }
        static ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        ROOT.get_or_init(|| tempfile::tempdir().expect("private test history"))
            .path()
            .join("change-snapshots")
    }
    #[cfg(not(test))]
    config::get_home_dir()
        .join(".fyagent")
        .join("change-snapshots")
}

pub(crate) fn check_file(path: &Path) -> Result<(), AppError> {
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
pub(crate) struct Lease {
    directory: PathBuf,
    _file: fs::File,
    parent: config::Parent,
}

impl Lease {
    /// Observers must never create a directory or repair a missing writer lock.
    pub(crate) fn existing_lease(directory: &Path) -> Result<Self, AppError> {
        lease_at(directory, "writer.lock", false, false)
    }

    /// SQLite can create a WAL index even for SQLITE_OPEN_READ_ONLY. An
    /// observer must establish rollback-journal format before SQLite opens.
    pub(crate) fn require_rollback_format(&self, path: &Path) -> Result<(), AppError> {
        self.parent
            .verify(path.parent().ok_or_else(|| error("snapshot_store_path"))?)?;
        check_file(path)?;
        if !read_sqlite_header(path)?
            .is_some_and(|h| &h[..16] == b"SQLite format 3\0" && h[18..20] == [1, 1])
        {
            return Err(error("snapshot_unrecognized_store"));
        }
        Ok(())
    }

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

pub(crate) fn lease_busy(source: &std::io::Error) -> bool {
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

pub(crate) fn lease(directory: &Path) -> Result<Lease, AppError> {
    lease_at(directory, "writer.lock", true, true)
}

// Cover the interval between the journal reservation and final publication,
// including the gaps between individual snapshot writer transactions.
pub(crate) fn assignment_lease() -> Result<Lease, AppError> {
    super::as_user(|| lease_at(&directory(), "assignment.lock", true, true))
}

fn lease_at(
    directory: &Path,
    name: &str,
    create_dir: bool,
    create_lock: bool,
) -> Result<Lease, AppError> {
    let original = directory;
    let directory = &config::resolved_parent(directory)?;
    prepare_directory(directory, create_dir)?;
    let parent = config::Parent::open(original, false)?;
    parent.verify(directory)?;
    let path = directory.join(name);
    check_file(&path)?;
    #[cfg(target_os = "macos")]
    let file = {
        use rustix::fs::{openat, Mode, OFlags};
        let mut flags = OFlags::NOFOLLOW | OFlags::CLOEXEC;
        flags |= if create_lock {
            OFlags::RDWR | OFlags::CREATE
        } else {
            OFlags::RDONLY
        };
        fs::File::from(
            openat(
                &parent.handle,
                std::ffi::OsStr::new(name),
                flags,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(|e| AppError::io(&path, e.into()))?,
        )
    };
    #[cfg(target_os = "windows")]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        let mut options = OpenOptions::new();
        options
            .create(create_lock)
            .truncate(false)
            .read(true)
            .write(create_lock)
            .share_mode(0)
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
        let opened = options.open(&path).map_err(|e| AppError::io(&path, e))?;
        if !opened
            .metadata()
            .map_err(|e| AppError::io(&path, e))?
            .is_file()
        {
            return Err(error("snapshot_store_permissions"));
        }
        opened
    };
    #[cfg(target_os = "macos")]
    {
        let lock_id = config::Identity::of(&file).map_err(|e| AppError::io(&path, e))?;
        if parent.identity(&path)? != Some(lock_id) {
            return Err(error("snapshot_store_permissions"));
        }
        check_file(&path)?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|e| AppError::io(&path, e.into()))?;
    }
    parent.verify(original)?;
    Ok(Lease {
        directory: original.to_path_buf(),
        parent,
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

fn sidecar_present(sidecar: &Path) -> Result<bool, AppError> {
    match fs::symlink_metadata(sidecar) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(AppError::io(sidecar, e)),
    }
}

fn has_journal_sidecar(directory: &Path) -> bool {
    SIDECAR_NAMES
        .iter()
        .any(|name| sidecar_present(&directory.join(name)).unwrap_or(false))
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

fn read_sqlite_header(path: &Path) -> Result<Option<[u8; 100]>, AppError> {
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
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(AppError::io(path, e)),
    }
    Ok(Some(header))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderFormat {
    Rollback,
    Wal,
}

fn fyagent_sqlite_header(path: &Path) -> Result<Option<HeaderFormat>, AppError> {
    let Some(header) = read_sqlite_header(path)? else {
        return Ok(None);
    };
    let user_version = i32::from_be_bytes([header[60], header[61], header[62], header[63]]);
    let app_id = i32::from_be_bytes([header[68], header[69], header[70], header[71]]);
    if &header[..16] != b"SQLite format 3\0".as_slice() || app_id != 0x4659534E || user_version != 1
    {
        return Ok(None);
    }
    match (header[18], header[19]) {
        (1, 1) => Ok(Some(HeaderFormat::Rollback)),
        (2, 2) => Ok(Some(HeaderFormat::Wal)),
        _ => Ok(None),
    }
}

fn has_fyagent_sqlite_header(path: &Path) -> Result<bool, AppError> {
    Ok(fyagent_sqlite_header(path)?.is_some())
}

// This guard is declared before the SQLite connection, so the connection
// and all open handles have been closed by the time cleanup is attempted.
struct NewPrimary<'a> {
    lease: &'a Lease,
    path: PathBuf,
    id: config::Identity,
}

impl Drop for NewPrimary<'_> {
    fn drop(&mut self) {
        let parent = &self.lease.parent;
        if parent.verify(&self.lease.directory).is_err()
            || parent.identity(&self.path).ok() != Some(Some(self.id))
            || !fs::symlink_metadata(&self.path).is_ok_and(|m| m.is_file() && m.len() == 0)
            || SIDECAR_NAMES
                .iter()
                .any(|name| !matches!(parent.identity(&parent.resolved.join(name)), Ok(None)))
        {
            return;
        }
        parent.remove_if_matches(&self.path, self.id);
    }
}

#[cfg(test)]
std::thread_local! {
    static NEXT_INIT_ERROR: std::cell::Cell<Option<std::io::ErrorKind>> = const { std::cell::Cell::new(None) };
}

fn open_inner(directory: &Path, writer: Option<&Lease>) -> Result<Option<Connection>, OpenError> {
    if let Some(lease) = writer {
        lease.parent.verify(directory)?;
    }
    let create = writer.is_some();
    let directory = &config::resolved_parent(directory)?;
    let path = directory.join("history.sqlite3");
    check_file(&path)?;
    let exists = path.try_exists().map_err(|e| AppError::io(&path, e))?;
    // Reject orphaned sidecars before create_new. Even a failed open must
    // not change the recovery evidence left by another process.
    for name in SIDECAR_NAMES {
        let sidecar = directory.join(name);
        check_file(&sidecar)?;
        if !exists && sidecar_present(&sidecar)? {
            return Err(error("snapshot_unrecognized_store").into());
        }
    }
    if !exists && !create {
        return Ok(None);
    }
    prepare_directory(directory, false)?;
    let mut created = None;
    if let Some(lease) = writer {
        lease.parent.verify(directory)?;
        #[cfg(target_os = "macos")]
        let opened = {
            use rustix::fs::{openat, Mode, OFlags};
            openat(
                &lease.parent.handle,
                std::ffi::OsStr::new("history.sqlite3"),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
            .map(fs::File::from)
            .map_err(std::io::Error::from)
        };
        #[cfg(target_os = "windows")]
        let opened = OpenOptions::new().create_new(true).write(true).open(&path);
        match opened {
            Ok(file) => {
                let id = config::Identity::of(&file).map_err(|e| AppError::io(&path, e))?;
                drop(file);
                created = Some(NewPrimary {
                    lease,
                    path: path.clone(),
                    id,
                });
            }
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
        for name in SIDECAR_NAMES {
            if sidecar_present(&directory.join(name))? {
                return Err(error("snapshot_unrecognized_store").into());
            }
        }
        if !create {
            return Ok(None);
        }
    }
    let header_format = if !fresh {
        Some(fyagent_sqlite_header(&path)?.ok_or_else(|| error("snapshot_unrecognized_store"))?)
    } else {
        None
    };
    if !create && header_format == Some(HeaderFormat::Wal) {
        // Opening a WAL-mode database even with SQLITE_OPEN_READ_ONLY can
        // create `-shm` on disk without holding the writer lease. Recover
        // and normalize back to rollback-journal mode under the writer lease.
        return Err(OpenError::NeedsJournalRecovery(
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_READONLY),
                None,
            ),
        ));
    }
    if let Some(lease) = writer {
        lease.parent.verify(directory)?;
        if let Some(new) = created.as_ref() {
            if lease.parent.identity(&path)? != Some(new.id) {
                return Err(error("snapshot_unrecognized_store").into());
            }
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
        #[cfg(test)]
        if let Some(kind) = NEXT_INIT_ERROR.take() {
            return Err(AppError::io(&path, std::io::Error::from(kind)).into());
        }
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
    }
    {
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
    if create && header_format == Some(HeaderFormat::Wal) {
        let switched: String = conn
            .query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))
            .map_err(|err| map_sqlite_open_error(directory, create, err))?;
        if !switched.eq_ignore_ascii_case("delete") {
            return Err(error("snapshot_unrecognized_store").into());
        }
    }
    if create {
        conn.execute_batch("PRAGMA secure_delete=ON")
            .map_err(|err| map_sqlite_open_error(directory, create, err))?;
    }
    drop(created);
    Ok(Some(conn))
}

fn open(lease: &Lease) -> Result<Option<Connection>, AppError> {
    match open_inner(&lease.directory, Some(lease)) {
        Ok(conn) => Ok(conn),
        Err(OpenError::App(err)) => Err(err),
        Err(OpenError::NeedsJournalRecovery(err)) => Err(AppError::from(err)),
    }
}

fn recover_hot_journal(directory: &Path) -> Result<(), AppError> {
    let resolved = config::resolved_parent(directory)?;
    prepare_directory(&resolved, false)?;
    let path = resolved.join("history.sqlite3");
    check_file(&path)?;
    for name in SIDECAR_NAMES {
        check_file(&resolved.join(name))?;
    }
    if !has_fyagent_sqlite_header(&path)? {
        return Err(error("snapshot_unrecognized_store"));
    }
    let lease = lease_at(directory, "writer.lock", false, true)?;
    lease.parent.verify(directory)?;
    let locked_path = lease.parent.resolved.join("history.sqlite3");
    check_file(&locked_path)?;
    for name in SIDECAR_NAMES {
        check_file(&lease.parent.resolved.join(name))?;
    }
    if !has_fyagent_sqlite_header(&locked_path)? {
        return Err(error("snapshot_unrecognized_store"));
    }
    let conn = open(&lease)?.ok_or_else(|| error("snapshot_store_missing"))?;
    let _: i64 = conn.query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))?;
    drop(conn);
    drop(lease);
    Ok(())
}

pub(super) fn reader(directory: &Path) -> Result<Option<Connection>, AppError> {
    match open_inner(directory, None) {
        Ok(conn) => Ok(conn),
        Err(OpenError::App(err)) => Err(err),
        Err(OpenError::NeedsJournalRecovery(sqlite_err)) => {
            recover_hot_journal(directory)?;
            match open_inner(directory, None) {
                Ok(conn) => Ok(conn),
                Err(OpenError::App(err)) => Err(err),
                Err(OpenError::NeedsJournalRecovery(_)) => Err(AppError::from(sqlite_err)),
            }
        }
    }
}

pub(super) fn writer(lease: &Lease) -> Result<Connection, AppError> {
    let conn = open(lease)?.ok_or_else(|| error("snapshot_store_missing"))?;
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
        file_changes: Vec::new(),
        interrupted: None,
        can_undo: undone_at.is_none(),
        undone_at,
    })
}

#[test]
fn orphaned_history_sidecars_block_read_and_creation() {
    for name in SIDECAR_NAMES {
        for create in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap().join("history");
            prepare_directory(&root, true).unwrap();
            let journal = root.join(name);
            fs::write(&journal, b"evidence").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&journal, fs::Permissions::from_mode(0o600)).unwrap();
            }
            let writer = create.then(|| lease(&root).unwrap());
            assert!(
                open_inner(&root, writer.as_ref()).is_err(),
                "{name}/{create}"
            );
            assert!(!root.join("history.sqlite3").exists());
            assert_eq!(fs::read(journal).unwrap(), b"evidence");
        }
    }
}

#[test]
fn failed_creation_only_discards_our_empty_file_without_sidecars() {
    for scenario in [
        "empty",
        "moved",
        "written",
        "history.sqlite3-journal",
        "history.sqlite3-wal",
        "history.sqlite3-shm",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("history");
        let writer = lease(&root).unwrap();
        let path = writer.parent.resolved.join("history.sqlite3");
        let file = fs::File::create_new(&path).unwrap();
        let guard = NewPrimary {
            lease: &writer,
            path: path.clone(),
            id: config::Identity::of(&file).unwrap(),
        };
        drop(file);
        match scenario {
            "empty" => (),
            "moved" => {
                fs::rename(&path, root.join("original")).unwrap();
                fs::File::create_new(&path).unwrap();
            }
            "written" => fs::write(&path, b"foreign").unwrap(),
            name => fs::write(root.join(name), b"preserve").unwrap(),
        }
        drop(guard);
        assert_eq!(path.exists(), scenario != "empty", "{scenario}");
        if scenario.starts_with("history.") {
            assert_eq!(fs::read(root.join(scenario)).unwrap(), b"preserve");
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn leased_store_resolves_alias_and_refuses_swapped_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let target = root.join("private");
    let alias = root.join("home");
    fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    let dir = alias.join("history");
    let first = lease(&dir).unwrap();
    assert!(lease(&target.join("history")).is_err());
    let conn = writer(&first).unwrap();
    conn.execute_batch("COMMIT").unwrap();
    drop(conn);
    assert!(reader(&dir).unwrap().is_some());
    fs::rename(&dir, target.join("moved")).unwrap();
    prepare_directory(&dir, true).unwrap();
    assert!(writer(&first).is_err());
    assert!(!dir.join("history.sqlite3").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn existing_empty_primary_with_any_sidecar_is_preserved() {
    use std::os::unix::fs::OpenOptionsExt;
    for name in SIDECAR_NAMES {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("history");
        let guard = lease(&dir).unwrap();
        let path = dir.join("history.sqlite3");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let journal = dir.join(name);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&journal)
            .unwrap();
        std::io::Write::write_all(&mut file, b"preserve").unwrap();
        drop(file);
        assert!(reader(&dir).is_err());
        assert!(writer(&guard).is_err());
        assert_eq!(fs::metadata(path).unwrap().len(), 0);
        assert_eq!(fs::read(journal).unwrap(), b"preserve");
    }
}

#[test]
fn interrupted_initialization_cleans_only_its_own_empty_file_and_retries() {
    for kind in [
        std::io::ErrorKind::StorageFull,
        std::io::ErrorKind::PermissionDenied,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("history");
        let path = root.join("history.sqlite3");
        let guard = lease(&root).unwrap();
        NEXT_INIT_ERROR.set(Some(kind));
        assert!(matches!(writer(&guard),Err(AppError::Io{source,..}) if source.kind()==kind));
        assert!(!path.exists());
        let conn = writer(&guard).unwrap();
        conn.execute_batch("COMMIT").unwrap();
        assert!(reader(&root).unwrap().is_some());
    }
}

#[test]
fn reader_recovers_wal_sidecar_under_alias_and_never_creates_missing_store() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let missing = base.join("absent-history");
    assert!(recover_hot_journal(&missing).is_err());
    assert!(!missing.exists());

    let real = base.join("real");
    fs::create_dir(&real).unwrap();
    #[cfg(target_os = "macos")]
    let dir = {
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        alias.join("history")
    };
    #[cfg(target_os = "windows")]
    let dir = real.join("history");

    super::as_user(|| {
        let guard = lease(&dir)?;
        let conn = writer(&guard)?;
        conn.execute(
            "INSERT INTO history(id,created,action,title,apps,paths,domain,published)
             VALUES('wal-1','2026-01-01T00:00:00.000Z','save','wal','[]','[]','null',1)",
            [],
        )?;
        conn.execute_batch("COMMIT")?;
        drop(conn);
        drop(guard);

        let db_path = real.join("history").join("history.sqlite3");
        let wal_conn = Connection::open(&db_path)?;
        let _: String = wal_conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        wal_conn.execute(
            "INSERT INTO history(id,created,action,title,apps,paths,domain,published)
             VALUES('wal-2','2026-01-01T00:00:01.000Z','save','wal2','[]','[]','null',1)",
            [],
        )?;
        // Read raw bytes while WAL frames are uncheckpointed on disk, then
        // drop the clean connection and restore the crashed WAL snapshot.
        let raw_db = fs::read(&db_path).map_err(|e| AppError::io(&db_path, e))?;
        let wal_path = real.join("history").join("history.sqlite3-wal");
        let raw_wal = fs::read(&wal_path).map_err(|e| AppError::io(&wal_path, e))?;
        assert!(!raw_wal.is_empty());
        drop(wal_conn);
        fs::write(&db_path, raw_db).map_err(|e| AppError::io(&db_path, e))?;
        fs::write(&wal_path, raw_wal).map_err(|e| AppError::io(&wal_path, e))?;
        let _ = fs::remove_file(real.join("history").join("history.sqlite3-shm"));
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600)).unwrap();
            fs::set_permissions(&wal_path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(fyagent_sqlite_header(&db_path)?, Some(HeaderFormat::Wal));

        let ro = reader(&dir)?.expect("recovered connection");
        let count: i64 = ro.query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))?;
        assert_eq!(count, 2);
        drop(ro);
        assert_eq!(
            fyagent_sqlite_header(&db_path)?,
            Some(HeaderFormat::Rollback)
        );
        assert!(!wal_path.exists());
        assert!(!real.join("history").join("history.sqlite3-shm").exists());
        Ok::<(), AppError>(())
    })
    .unwrap();
}
