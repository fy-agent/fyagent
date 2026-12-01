use super::{error, AppError, Path};
use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;

// Darwin <sys/acl.h>. A mode-0700 directory may still grant inherited
// access to other accounts, including through inheritable-only entries.
const ACL_TYPE_EXTENDED: libc::c_int = 0x100;
unsafe extern "C" {
    fn acl_get_link_np(path: *const libc::c_char, acl_type: libc::c_int) -> *mut libc::c_void;
    fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
}

pub(super) fn require_no_acl(path: &Path) -> Result<(), AppError> {
    let name = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| error("snapshot_store_permissions"))?;
    // Inspect the leaf without following symlinks or opening a second file
    // descriptor on a database that may already have SQLite POSIX locks.
    let acl = unsafe { acl_get_link_np(name.as_ptr(), ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        let err = io::Error::last_os_error();
        // Darwin reports ENOENT for a leaf with no extended ACL.
        return if err.raw_os_error() == Some(libc::ENOENT) {
            Ok(())
        } else {
            Err(AppError::io(path, err))
        };
    }
    unsafe { acl_free(acl) };
    Err(error("snapshot_store_permissions"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::change_snapshot::storage::{lease, reader, writer};
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;
    use std::process::Command;

    fn chmod_acl(path: &Path, operation: &str, entry: &str) {
        assert!(Command::new("/bin/chmod")
            .args([operation, entry])
            .arg(path)
            .status()
            .unwrap()
            .success());
    }

    fn denied<T>(result: Result<T, AppError>) {
        assert!(
            matches!(result, Err(AppError::Config(code)) if code == "snapshot_store_permissions")
        );
    }

    #[test]
    #[serial_test::parallel]
    fn inherited_directory_acl_stops_before_creating_history() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        chmod_acl(
            &parent,
            "+a",
            "everyone allow list,search,file_inherit,directory_inherit",
        );
        let dir = parent.join("change-snapshots");
        denied(lease(&dir));
        assert!(dir.is_dir());
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 0);
    }

    #[test]
    #[serial_test::parallel]
    fn existing_acl_blocks_database_sidecars_and_lock() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap().join("change-snapshots");
        let guard = lease(&dir).unwrap();
        writer(&guard).unwrap().execute_batch("COMMIT").unwrap();
        assert!(reader(&dir).unwrap().is_some());
        for name in [
            "history.sqlite3",
            "history.sqlite3-journal",
            "history.sqlite3-wal",
            "history.sqlite3-shm",
        ] {
            let path = dir.join(name);
            if name != "history.sqlite3" {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)
                    .unwrap();
            }
            chmod_acl(&path, "+a", "everyone allow read");
            denied(reader(&dir));
            denied(writer(&guard));
            chmod_acl(&path, "-a", "everyone allow read");
            if name != "history.sqlite3" {
                std::fs::remove_file(path).unwrap();
            }
        }
        drop(guard);
        chmod_acl(&dir.join("writer.lock"), "+a", "everyone allow read");
        denied(lease(&dir));
    }
}
