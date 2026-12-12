//! Rotating grants have no reusable undo image. The auth service journals
//! intent and settles from the actual document after an uncertain replace.
use super::{
    failure, read_file, replace, rolling_backup_path, validate_file_leaf, AppError, Path,
    Zeroizing, MAX_FILE_BYTES, RESTORE_EXPECTED, WRITER,
};

pub(crate) fn try_replace_rotating_auth(
    path: &Path,
    expected: Option<&[u8]>,
    next: &[u8],
) -> Result<(), AppError> {
    replace_checked(path, expected, next, || replace(path, Some(next), true))
}

fn replace_checked(
    path: &Path,
    expected: Option<&[u8]>,
    next: &[u8],
    apply: impl FnOnce() -> Result<(), AppError>,
) -> Result<(), AppError> {
    let _guard = WRITER
        .lock()
        .map_err(|_| failure("config_writer_unavailable"))?;
    if RESTORE_EXPECTED.with(|state| state.borrow().is_some()) {
        return Err(failure("config_restore_already_active"));
    }
    if next.is_empty() || next.len() as u64 > MAX_FILE_BYTES {
        return Err(failure("config_file_size_or_type_invalid"));
    }
    validate_file_leaf(&rolling_backup_path(path))?;
    if Zeroizing::new(read_file(path, MAX_FILE_BYTES)?).as_deref() != expected {
        return Err(failure("config_external_change"));
    }
    // A failed sync can follow a completed rename. Never roll back a grant.
    apply()?;
    if Zeroizing::new(read_file(path, MAX_FILE_BYTES)?).as_deref() != Some(next) {
        return Err(failure("config_recovery_required"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rotating_auth_preserves_external_writes_before_and_after_replace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        fs::write(&path, b"external").unwrap();
        assert!(try_replace_rotating_auth(&path, Some(b"prior"), b"new").is_err());
        assert!(fs::read(&path).unwrap() == b"external");
        assert!(replace_checked(&path, Some(b"external"), b"new", || {
            replace(&path, Some(b"another writer"), true)
        })
        .is_err());
        assert!(fs::read(&path).unwrap() == b"another writer");
    }

    #[test]
    fn rotating_auth_failed_sync_never_replays_old_grant() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        fs::write(&path, b"prior").unwrap();
        assert!(replace_checked(&path, Some(b"prior"), b"new", || {
            replace(&path, Some(b"new"), true)?;
            Err(failure("test_sync_failed"))
        })
        .is_err());
        assert!(fs::read(&path).unwrap() == b"new");
        assert!(!rolling_backup_path(&path).exists());
    }
}
