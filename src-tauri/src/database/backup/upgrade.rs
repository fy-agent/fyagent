//! Upgrade images are local recovery material. Ordinary backup rotation must
//! never select them, including during the first incremental-vacuum rebuild.
use super::*;
use crate::database::SCHEMA_VERSION;

const DIRECTORY: &str = "upgrade-snapshots";

fn invalid() -> AppError {
    AppError::Database("database_upgrade_safety_backup_invalid".into())
}

fn standalone(path: &Path) -> Result<(), AppError> {
    for suffix in ["-shm", "-wal", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match fs::symlink_metadata(&name) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(invalid()),
        }
    }
    Ok(())
}

impl Database {
    // Hold the same SQLite snapshot from the first version read through the
    // first write. A concurrent writer causes contention, not a stale upgrade.
    pub(in crate::database) fn upgrade_from(&self, expected: i32) -> Result<(), AppError> {
        let guard = BackupDirectoryLease::acquire();
        let mut conn = lock_conn!(self.conn);
        let tx = conn.transaction()?;
        let version = Self::get_user_version(&tx)?;
        if version != expected || version >= SCHEMA_VERSION {
            return Err(invalid());
        }
        let mut image = None;
        let ordinary =
            Self::backup_database_file_from_conn_with_hook(&guard, &tx, &[], |tmp, _| {
                image = Some(Self::safety_image(tmp)?);
                Ok(())
            })?
            .ok_or_else(invalid)?;
        let verified = image.ok_or_else(invalid)?;
        standalone(&ordinary)?;
        if Self::safety_image(&ordinary)? != verified {
            return Err(invalid());
        }
        Self::retain_upgrade_image(&ordinary, version, verified.1)?;
        // create_tables also repairs legacy rows and retires old tables. The
        // versioned migration's nested savepoint alone cannot undo that work.
        Self::create_tables_on_conn(&tx)?;
        Self::apply_schema_migrations_on_conn(&tx)?;
        if Self::get_user_version(&tx)? != SCHEMA_VERSION {
            return Err(invalid());
        }
        Self::validate_sqlite_integrity(&tx)?;
        tx.commit()?;
        Ok(())
    }

    fn retain_upgrade_image(source: &Path, version: i32, digest: [u8; 32]) -> Result<(), AppError> {
        use std::fmt::Write as _;
        let dir = get_app_config_dir().join(DIRECTORY);
        fs::create_dir_all(&dir).map_err(|e| AppError::io(&dir, e))?;
        Self::validate_backup_directory(&dir)?;
        let parent = crate::config::Parent::open(&dir, false)?;
        let mut name = format!("v{version}-to-v{SCHEMA_VERSION}-");
        for byte in digest {
            write!(name, "{byte:02x}").expect("write to String");
        }
        let target = dir.join(format!("{name}.sqlite3"));
        standalone(&target)?;
        let identity = if let Some(identity) = parent.identity(&target)? {
            // A retry may reuse the exact verified bytes, never overwrite an
            // earlier artifact or accept an unrelated valid SQLite database.
            identity
        } else {
            let mut temp = Builder::new()
                .prefix(".upgrade-")
                .tempfile_in(&dir)
                .map_err(|e| AppError::io(&dir, e))?;
            let mut input = fs::File::open(source).map_err(|e| AppError::io(source, e))?;
            std::io::copy(&mut input, &mut temp).map_err(|e| AppError::io(&dir, e))?;
            temp.as_file()
                .sync_all()
                .map_err(|e| AppError::io(&dir, e))?;
            let file = temp.into_temp_path();
            let (identity, staged) = Self::safety_image(&file)?;
            if staged != digest {
                return Err(invalid());
            }
            parent.verify(&dir)?;
            file.persist_noclobber(&target)
                .map_err(|e| AppError::io(&target, e.error))?;
            identity
        };
        parent.verify(&dir)?;
        standalone(&target)?;
        if Self::safety_image(&target)? != (identity, digest) {
            return Err(invalid());
        }
        Self::verify_binary_snapshot(&target, version)?;
        standalone(&target)?;
        if Self::safety_image(&target)? != (identity, digest) {
            return Err(invalid());
        }
        #[cfg(target_os = "macos")]
        parent
            .handle
            .sync_all()
            .map_err(|e| AppError::io(&dir, e))?;
        Ok(())
    }
}
