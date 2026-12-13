//! The live pathname is the commit marker. An interrupted stage can never
//! suppress the next import, and the publish operation cannot replace a DB.
use super::*;
use crate::config::legacy::{LegacySkills, LegacySource};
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

impl Database {
    pub(crate) fn import_on_first_open(dir: &Path) -> Result<bool, AppError> {
        let json = dir.join("config.json");
        let db = dir.join("fyagent.db");
        if !absent(&db)? || absent(&json)? {
            return Ok(false);
        }
        Self::stage_legacy(dir, |_| Ok(()))?;
        Ok(true)
    }

    pub(super) fn stage_legacy(
        dir: &Path,
        before_import: impl FnOnce(&Connection) -> Result<(), AppError>,
    ) -> Result<(), AppError> {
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
        if skills.verify().is_err() || source.verify().is_err() {
            return Err(AppError::Conflict("legacy_changed_after_publish".into()));
        }
        // A crash or an archive collision here leaves a *complete* live DB.
        // The next startup must use it instead of replaying the legacy input.
        if source.archive().is_err() {
            log::warn!("已导入旧配置，原文件保留在原位置。");
        }
        Ok(())
    }
}
