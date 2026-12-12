//! Resolve the data path before observing or changing any legacy bytes.

use super::{fs, OpencodeAuthError as Error, Path, PathBuf, AUTH_JSON_NAME};

pub(super) fn regular_file(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_file() => Ok(true),
        Ok(_) => Err(Error::Unsupported),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Error::Io),
    }
}

pub(super) fn ensure_writable(path: &Path) -> Result<(), Error> {
    for candidate in [path, path.parent().ok_or(Error::Unsupported)?] {
        match fs::symlink_metadata(candidate) {
            Ok(info) if info.file_type().is_symlink() => return Err(Error::Unsupported),
            Ok(info) if info.permissions().readonly() => return Err(Error::ReadOnly),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(Error::Io),
        }
    }
    Ok(())
}

// OpenCode v2.5.1 packages/cli/src/database-path.ts and util/src/global-roots.ts.
// Explicit fixture roots stay local. Windows uses the frozen shell-user path,
// never a database selected from the elevated process environment.
fn resolve_db(path: &Path) -> Result<(PathBuf, bool), Error> {
    let parent = path.parent().ok_or(Error::Unsupported)?;
    if path.file_name().is_none_or(|name| name != AUTH_JSON_NAME) || !path.is_absolute() {
        return Err(Error::Unsupported);
    }
    #[cfg(target_os = "macos")]
    if path == super::default_auth_json_path() {
        if std::env::var_os("OPENCODE_AUTH_CONTENT").is_some_and(|v| !v.is_empty()) {
            return Err(Error::Ambiguous);
        }
        if let Some(value) = std::env::var_os("OPENCODE_DB") {
            let value = value.to_str().ok_or(Error::Unsupported)?;
            if value.is_empty() || value == ":memory:" {
                return Err(Error::Unsupported);
            }
            return Ok((crate::opencode_config::get_opencode_db_path(), true));
        }
    }
    Ok((parent.join("opencode.db"), false))
}

pub(super) fn database_candidate(path: &Path) -> Result<Option<PathBuf>, Error> {
    let (db, explicit) = resolve_db(path)?;
    let present = regular_file(&db)?;
    if explicit {
        return if present && db != path {
            Ok(Some(db))
        } else {
            Err(Error::Unsupported)
        };
    }
    let dir = match fs::read_dir(path.parent().ok_or(Error::Unsupported)?) {
        Ok(dir) => dir,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && !present => return Ok(None),
        Err(_) => return Err(Error::Io),
    };
    for entry in dir {
        let name = entry.map_err(|_| Error::Io)?.file_name();
        let name = name.to_string_lossy().to_ascii_lowercase();
        if (name.starts_with("opencode-") && (name.ends_with(".db") || name.contains(".db-")))
            || (!present
                && matches!(
                    name.as_str(),
                    "opencode.db-wal" | "opencode.db-shm" | "opencode.db-journal"
                ))
        {
            return Err(Error::Ambiguous);
        }
    }
    Ok(present.then_some(db))
}
