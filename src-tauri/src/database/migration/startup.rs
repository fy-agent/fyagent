//! The live pathname is the commit marker. An interrupted stage can never
//! suppress the next import, and the publish operation cannot replace a DB.
use super::*;
use crate::config::legacy::{LegacySkills, LegacySource};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn absent(path: &Path) -> Result<bool, AppError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(AppError::io(path, e)),
    }
}

fn require_empty_target(dir: &Path) -> Result<(), AppError> {
    for leaf in [
        "fyagent.db",
        "fyagent.db-shm",
        "fyagent.db-wal",
        "fyagent.db-journal",
    ] {
        if !absent(&dir.join(leaf))? {
            return Err(AppError::Conflict(
                "legacy_import_destination_changed".into(),
            ));
        }
    }
    Ok(())
}

/// The startup dialog may be open for an arbitrary amount of time. Bind
/// Continue and every retry to the image actually published, never to a
/// replacement at the same name. This receipt lives only for this launch.
pub(crate) struct Publication {
    length: u64,
    digest: [u8; 32],
    pub(crate) source_changed: bool,
}

impl Publication {
    fn verify(&self, path: &Path) -> Result<(), AppError> {
        let stale = || AppError::Conflict("legacy_publication_changed".into());
        let bytes = zeroize::Zeroizing::new(
            crate::config::read_user_file_limited(path, self.length)?.ok_or_else(stale)?,
        );
        if bytes.len() as u64 != self.length
            || <[u8; 32]>::from(Sha256::digest(&bytes)) != self.digest
        {
            return Err(stale());
        }
        // SQLite may apply a hot journal on the very first read.
        for suffix in ["db-shm", "db-wal", "db-journal"] {
            if !absent(&path.with_extension(suffix))? {
                return Err(stale());
            }
        }
        Ok(())
    }

    pub(crate) fn open(&self, path: &Path) -> Result<Connection, AppError> {
        self.verify(path)?;
        let conn = crate::database::open_existing_database(path, rusqlite::OpenFlags::default())?;
        // No SQL or schema writes until both sides of the open agree.
        self.verify(path)?;
        Ok(conn)
    }
}

impl Database {
    pub(crate) fn import_on_first_open(dir: &Path) -> Result<Option<Publication>, AppError> {
        let json = dir.join("config.json");
        let db = dir.join("fyagent.db");
        if !absent(&db)? || absent(&json)? {
            return Ok(None);
        }
        Self::stage_legacy(dir, |_| Ok(())).map(Some)
    }

    pub(super) fn stage_legacy(
        dir: &Path,
        before_import: impl FnOnce(&Connection) -> Result<(), AppError>,
    ) -> Result<Publication, AppError> {
        require_empty_target(dir)?;
        let source = LegacySource::capture(&dir.join("config.json"))?;
        let mut skills = LegacySkills::default();
        let config = MultiAppConfig::decode_legacy(source.text()?, &mut skills)?;
        let stage = tempfile::Builder::new()
            .prefix(".fyagent-import-")
            .tempdir_in(dir)
            .map_err(|e| AppError::io(dir, e))?;
        let path = stage.path().join("candidate.db");
        crate::database::create_database_file(&path).map_err(|e| AppError::io(&path, e))?;
        let mut conn =
            crate::database::open_existing_database(&path, rusqlite::OpenFlags::default())?;
        conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA auto_vacuum=INCREMENTAL;")?;
        Self::create_tables_on_conn(&conn)?;
        Self::apply_schema_migrations_on_conn(&conn)?;
        before_import(&conn)?;
        let tx = conn.transaction()?;
        Self::migrate_from_json_tx(&tx, &config)?;
        tx.commit()?;
        conn.close()
            .map_err(|(_, e)| AppError::Database(e.to_string()))?;
        Self::verify_binary_snapshot(&path, crate::database::SCHEMA_VERSION)?;
        let bytes = zeroize::Zeroizing::new(fs::read(&path).map_err(|e| AppError::io(&path, e))?);
        source.install_database(&bytes, || {
            require_empty_target(dir)?;
            skills.verify()
        })?;
        let source_changed = skills.verify().is_err() || source.verify().is_err();
        if !source_changed && source.archive().is_err() {
            log::warn!("已导入旧配置，原文件保留在原位置。");
        }
        Ok(Publication {
            length: bytes.len() as u64,
            digest: Sha256::digest(&bytes).into(),
            source_changed,
        })
    }
}
