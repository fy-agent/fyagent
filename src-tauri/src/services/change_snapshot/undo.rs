use super::*;

/// Callbacks run under the outer change lock. A domain must guard edits made
/// between its preview and publication and verify its own persisted readback.
pub(crate) trait SnapshotDomain {
    fn lock_files_for_undo(&self, _apps: &[String]) -> Result<Box<dyn std::any::Any>, AppError> {
        Ok(Box::new(()))
    }
    fn lock_for_undo(&self, _domain: &Value) -> Result<Box<dyn std::any::Any>, AppError> {
        Ok(Box::new(()))
    }
    fn conflict_paths(&self, _domain: &Value) -> Result<Vec<String>, AppError> {
        Ok(vec![])
    }
    fn preflight(&self, domain: &Value, force: bool) -> Result<Value, AppError>;
    fn restore(&self, domain: &Value, current: &Value) -> Result<(), AppError>;
    fn compensate(&self, domain: &Value, current: &Value) -> Result<(), AppError>;
    fn restore_file(
        &self,
        path: &Path,
        bytes: Option<&[u8]>,
        expected_hash: Option<&str>,
    ) -> Result<(), AppError> {
        restore_file(path, bytes, expected_hash)
    }
}

pub(super) fn restore_file(
    path: &Path,
    bytes: Option<&[u8]>,
    expected_hash: Option<&str>,
) -> Result<(), AppError> {
    config::validate_user_file_path(path)?;
    #[cfg(target_os = "windows")]
    {
        let paths = crate::services::workbuddy::current_paths();
        if path == paths.models || path == paths.backup {
            return crate::services::workbuddy::config::restore_history_file(
                path,
                bytes,
                expected_hash,
            );
        }
    }
    config::restore_file_preimage_if_owned(path, bytes, expected_hash)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoChangeSnapshotResult {
    pub status: String,
    pub snapshot: ChangeSnapshotSummary,
    pub conflict_paths: Vec<String>,
}

pub(crate) fn undo(
    id: &str,
    force: bool,
    domain: &impl SnapshotDomain,
) -> Result<UndoChangeSnapshotResult, AppError> {
    let _guard = transaction_lock()?;
    as_user(|| undo_at(&storage::directory(), id, force, domain))
}

struct ChangeSnapshotFileEntry {
    path: PathBuf,
    preimage: Zeroizing<Option<Vec<u8>>>,
    postimage_hash: Option<String>,
    current: Zeroizing<Option<Vec<u8>>>,
    observed: Option<String>,
}

pub(super) fn undo_at(
    dir: &Path,
    id: &str,
    force: bool,
    domain: &impl SnapshotDomain,
) -> Result<UndoChangeSnapshotResult, AppError> {
    if !uuid::Uuid::try_parse(id).is_ok_and(|uuid| {
        uuid.get_version() == Some(uuid::Version::Random) && uuid.to_string() == id
    }) {
        return Err(error("snapshot_invalid_id"));
    }
    if storage::reader(dir)?.is_none() {
        return Err(error("snapshot_not_found"));
    }
    let _lease = storage::lease(dir)?;
    let db = storage::writer(&_lease)?;
    let sql = format!(
        "SELECT {},domain FROM history WHERE id=? AND published=1",
        storage::COLUMNS
    );
    let (mut snapshot, document): (ChangeSnapshotSummary, String) = db
        .query_row(&sql, [id], |row| Ok((storage::summary(row)?, row.get(7)?)))
        .optional()?
        .ok_or_else(|| error("snapshot_not_found"))?;
    if !snapshot.can_undo {
        return Ok(UndoChangeSnapshotResult {
            status: "already_undone".into(),
            snapshot,
            conflict_paths: vec![],
        });
    }
    let document: Value =
        serde_json::from_str(&document).map_err(|_| error("snapshot_invalid_domain"))?;
    let _domain_guard = if document.is_null() {
        domain.lock_files_for_undo(&snapshot.apps)?
    } else {
        domain.lock_for_undo(&document)?
    };
    let mut writes = vec![];
    let mut conflicts = vec![];
    let mut stmt =
        db.prepare("SELECT path,preimage,posthash FROM files WHERE id=? ORDER BY path")?;
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        let path = PathBuf::from(row.get::<_, String>(0)?);
        if path.starts_with(dir) {
            return Err(error("snapshot_recursive_target"));
        }
        let current = match config::read_user_file(&path) {
            Ok(bytes) => Zeroizing::new(bytes),
            Err(AppError::Config(code))
                if !force
                    && matches!(
                        code.as_str(),
                        "config_file_not_regular"
                            | "config_directory_not_regular"
                            | "config_file_size_or_type_invalid"
                    ) =>
            {
                conflicts.push(config::display_user_path(&path));
                continue;
            }
            Err(err) => return Err(err),
        };
        let observed = digest(current.as_deref());
        let entry = ChangeSnapshotFileEntry {
            path,
            preimage: Zeroizing::new(row.get(1)?),
            postimage_hash: row.get(2)?,
            current,
            observed,
        };
        if !force && entry.postimage_hash != entry.observed {
            conflicts.push(config::display_user_path(&entry.path));
        }
        writes.push(entry);
    }
    drop(rows);
    drop(stmt);
    let mut current_domain = Value::Null;
    if !document.is_null() {
        if !force {
            conflicts.extend(domain.conflict_paths(&document)?);
        }
        match domain.preflight(&document, force) {
            Ok(current) => current_domain = current,
            Err(AppError::Conflict(resource)) => conflicts.push(resource),
            Err(err) => return Err(err),
        }
    }
    if !conflicts.is_empty() {
        conflicts.sort();
        conflicts.dedup();
        return Ok(UndoChangeSnapshotResult {
            status: "conflict".into(),
            snapshot,
            conflict_paths: conflicts,
        });
    }

    let mut attempted = 0;
    let mut domain_attempted = false;
    let result = (|| {
        for file in &writes {
            attempted += 1;
            domain.restore_file(
                &file.path,
                file.preimage.as_deref(),
                file.observed.as_deref(),
            )?;
            if Zeroizing::new(config::read_user_file(&file.path)?).as_deref()
                != file.preimage.as_deref()
            {
                return Err(error("snapshot_readback_mismatch"));
            }
        }
        if !document.is_null() {
            domain_attempted = true;
            domain.restore(&document, &current_domain)?;
        }
        let time = now();
        db.execute(
            "UPDATE history SET undone=? WHERE id=? AND undone IS NULL",
            params![time, id],
        )?;
        db.execute_batch("COMMIT")?;
        snapshot.undone_at = Some(time);
        snapshot.can_undo = false;
        Ok(())
    })();
    if let Err(err) = result {
        let mut failed = domain_attempted && domain.compensate(&document, &current_domain).is_err();
        for file in writes[..attempted].iter().rev() {
            // A failed write may have reached disk. Revert only our own bytes.
            let compensation = (|| {
                let current = Zeroizing::new(config::read_user_file(&file.path)?);
                if current.as_deref() == file.preimage.as_deref() {
                    domain.restore_file(
                        &file.path,
                        file.current.as_deref(),
                        digest(file.preimage.as_deref()).as_deref(),
                    )?;
                    if Zeroizing::new(config::read_user_file(&file.path)?).as_deref()
                        != file.current.as_deref()
                    {
                        return Err(error("snapshot_readback_mismatch"));
                    }
                } else if current.as_deref() != file.current.as_deref() {
                    // A third state is not ours to overwrite or claim as compensated.
                    return Err(error("snapshot_compensation_incomplete"));
                }
                Ok::<(), AppError>(())
            })();
            failed |= compensation.is_err();
        }
        if failed {
            return Err(error("snapshot_compensation_incomplete"));
        }
        return Err(err);
    }
    Ok(UndoChangeSnapshotResult {
        status: "undone".into(),
        snapshot,
        conflict_paths: vec![],
    })
}
