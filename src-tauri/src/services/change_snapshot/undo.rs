use super::*;
use std::collections::VecDeque;

/// Callbacks run under the outer change lock. A domain must guard edits made
/// between its preview and publication and verify its own persisted readback.
pub(crate) trait SnapshotDomain {
    fn lock_files_for_undo(&self, _apps: &[String]) -> Result<Box<dyn std::any::Any>, AppError> {
        Ok(Box::new(()))
    }
    fn lock_for_undo(&self, _domain: &Value) -> Result<Box<dyn std::any::Any>, AppError> {
        Ok(Box::new(()))
    }
    fn verify_database_binding(
        &self,
        _domain: &Value,
        _affected_paths: &[String],
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn conflict_paths(&self, _domain: &Value) -> Result<Vec<String>, AppError> {
        Ok(vec![])
    }
    fn preflight(&self, domain: &Value, confirmed: &[String]) -> Result<Value, AppError>;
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conflict_review_id: Option<String>,
}

/// The caller owns the assignment transaction, app locks and restore guard.
/// Check the published postimage without preparing, recording or invoking undo.
pub(crate) fn assignment_current(id: &str, domain: &dyn SnapshotDomain) -> Result<bool, AppError> {
    let dir = storage::directory();
    let Some(db) = storage::reader(&dir)? else {
        return Ok(false);
    };
    let row: Option<(ChangeSnapshotSummary, String)> = db
        .query_row(
            &format!(
                "SELECT {},domain FROM history WHERE id=? AND published=1 AND undone IS NULL",
                storage::COLUMNS
            ),
            [id],
            |row| Ok((storage::summary(row)?, row.get(7)?)),
        )
        .optional()?;
    let Some((snapshot, encoded)) = row else {
        return Ok(false);
    };
    let document = private_image::Cipher::load(&db)?.open_domain(id, &encoded)?;
    if !matches!(
        document.get("kind").and_then(Value::as_str),
        Some("mcpAssignment" | "skillAssignment" | "assignmentPreference")
    ) {
        return Ok(false);
    }
    domain.verify_database_binding(&document, &snapshot.affected_paths)?;
    if !domain.conflict_paths(&document)?.is_empty()
        || domain.preflight(&document, &[])? == Value::Bool(false)
    {
        return Ok(false);
    }
    if document.get("kind").and_then(Value::as_str) == Some("skillAssignment") {
        for (path, _) in
            crate::services::skill::bulk_assignment::SkillAssignmentDomain::observed_trees(
                &document,
                &Value::Null,
            )?
        {
            if newer_skill_owner(&db, &config::display_user_path(&path), id)? {
                return Ok(false);
            }
        }
    }
    let mut stmt = db.prepare("SELECT path,posthash FROM files WHERE id=?")?;
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        let path = row.get::<_, String>(0)?;
        if newer_file_owner(&db, &path, id)? {
            return Ok(false);
        }
        let current = Zeroizing::new(config::read_user_file(Path::new(&path))?);
        if digest(current.as_deref()) != row.get::<_, Option<String>>(1)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn newer_skill_owner(db: &rusqlite::Connection, path: &str, id: &str) -> Result<bool, AppError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM history h, json_each(h.paths) path
         WHERE h.action='skill_batch_assign' AND h.seq>(SELECT seq FROM history WHERE id=?1)
          AND h.published IN (1,2) AND h.undone IS NULL AND path.value=?2)",
        rusqlite::params![id, path],
        |row| row.get(0),
    )?)
}

fn newer_file_owner(db: &rusqlite::Connection, path: &str, id: &str) -> Result<bool, AppError> {
    Ok(db.query_row(
        "SELECT EXISTS (SELECT 1 FROM files f JOIN history newer ON newer.id=f.id
              WHERE f.path=?1 AND newer.seq>(SELECT seq FROM history WHERE id=?2)
              AND newer.published IN (1,2) AND newer.undone IS NULL)",
        rusqlite::params![path, id],
        |row| row.get::<_, bool>(0),
    )?)
}

pub(crate) fn undo(
    id: &str,
    force: bool,
    expected_conflict_paths: Option<&[String]>,
    domain: &impl SnapshotDomain,
) -> Result<UndoChangeSnapshotResult, AppError> {
    undo_reviewed(id, force, expected_conflict_paths, None, domain)
}

pub(crate) fn undo_reviewed(
    id: &str,
    force: bool,
    expected_conflict_paths: Option<&[String]>,
    review: Option<&str>,
    domain: &impl SnapshotDomain,
) -> Result<UndoChangeSnapshotResult, AppError> {
    let _guard = transaction_lock()?;
    as_user(|| {
        undo_reviewed_at(
            &storage::directory(),
            id,
            force,
            expected_conflict_paths,
            review,
            domain,
        )
    })
}

// One prompt authorizes one set of observed bytes. The identifier and digests
// never enter the history DB, and a later conflict invalidates an older reply.
#[derive(Clone)]
struct Review {
    token: String,
    paths: Vec<String>,
    images: Vec<(PathBuf, Option<String>)>,
}

// Older callers confirm by UUID alone. Keep their displayed paths in memory so
// cancelling, losing a prompt or restarting the app never writes to the ledger.
struct ReportedConflicts {
    latest: Review,
    id: String,
    paths: Vec<String>,
    multiple_prompts: bool,
    images: Vec<(PathBuf, Option<String>)>,
}
static REPORTED: Mutex<VecDeque<ReportedConflicts>> = Mutex::new(VecDeque::new());

fn remember_conflicts(
    id: &str,
    paths: &[String],
    retry: bool,
    writes: &[ChangeSnapshotFileEntry],
    trees: &[(PathBuf, Option<String>)],
) -> String {
    let images: Vec<_> = writes
        .iter()
        .map(|w| (w.path.clone(), w.observed.clone()))
        .chain(trees.iter().cloned())
        .collect();
    let token = uuid::Uuid::new_v4().to_string();
    let latest = Review {
        token: token.clone(),
        paths: paths.to_vec(),
        images: images.clone(),
    };
    let mut reported = REPORTED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = reported.iter_mut().find(|entry| entry.id == id) {
        entry.latest = latest;
        // An unacknowledged retry cannot expand a legacy confirmation to
        // include another version of a file at the same path.
        if !retry {
            entry.multiple_prompts = true;
        }
        if entry.multiple_prompts {
            // With multiple outstanding legacy prompts the caller cannot tell
            // us which one it confirmed. Only their common paths are safe.
            entry.paths.retain(|path| paths.contains(path));
            entry.images.retain(|image| images.contains(image));
        } else {
            // A newly reported path can be explicitly added by legacy
            // callers. Never refresh the proof for an already displayed path.
            entry.images = images
                .into_iter()
                .filter(|image| {
                    !entry.paths.contains(&config::display_user_path(&image.0))
                        || entry.images.contains(image)
                })
                .collect();
            entry.paths = paths.to_vec();
        }
    } else {
        if reported.len() >= 30 {
            reported.pop_front();
        }
        reported.push_back(ReportedConflicts {
            latest,
            id: id.to_owned(),
            paths: paths.to_vec(),
            multiple_prompts: false,
            images,
        });
    }
    token
}

struct ChangeSnapshotFileEntry {
    path: PathBuf,
    preimage: Zeroizing<Option<Vec<u8>>>,
    current: Zeroizing<Option<Vec<u8>>>,
    observed: Option<String>,
}

#[cfg(test)]
pub(super) fn undo_at(
    dir: &Path,
    id: &str,
    force: bool,
    expected_conflict_paths: Option<&[String]>,
    domain: &impl SnapshotDomain,
) -> Result<UndoChangeSnapshotResult, AppError> {
    undo_reviewed_at(dir, id, force, expected_conflict_paths, None, domain)
}

fn undo_reviewed_at(
    dir: &Path,
    id: &str,
    force: bool,
    expected_conflict_paths: Option<&[String]>,
    review: Option<&str>,
    domain: &impl SnapshotDomain,
) -> Result<UndoChangeSnapshotResult, AppError> {
    if !uuid::Uuid::try_parse(id).is_ok_and(|uuid| {
        uuid.get_version() == Some(uuid::Version::Random) && uuid.to_string() == id
    }) {
        return Err(error("snapshot_invalid_id"));
    }
    let db = storage::reader(dir)?.ok_or_else(|| error("snapshot_not_found"))?;
    let lease = storage::lease(dir)?;
    let sql = format!(
        "SELECT {},domain FROM history WHERE id=? AND published IN (1,2)",
        storage::COLUMNS
    );
    let (mut snapshot, document): (ChangeSnapshotSummary, String) = db
        .query_row(&sql, [id], |row| Ok((storage::summary(row)?, row.get(7)?)))
        .optional()?
        .ok_or_else(|| error("snapshot_not_found"))?;
    if config_head::requires_review(&db, id)? {
        return Err(error("snapshot_config_review_required"));
    }
    if !snapshot.can_undo {
        return Ok(UndoChangeSnapshotResult {
            status: "already_undone".into(),
            snapshot,
            conflict_paths: vec![],
            conflict_review_id: None,
        });
    }
    if !private_image::available(&document) {
        return Err(error("snapshot_quarantined"));
    }
    let cipher = private_image::Cipher::load(&db)?;
    let document = cipher.open_domain(id, &document)?;
    let _domain_guard = if document.is_null() {
        domain.lock_files_for_undo(&snapshot.apps)?
    } else {
        domain.lock_for_undo(&document)?
    };
    let guarded_headers = document.get("kind").and_then(Value::as_str) == Some("provider")
        && document.pointer("/payload/headers").is_some();
    let codex_provider = document.get("kind").and_then(Value::as_str) == Some("provider")
        && document.pointer("/payload/app").and_then(Value::as_str) == Some("codex");
    let guarded_assignment = matches!(
        document.get("kind").and_then(Value::as_str),
        Some("mcpAssignment" | "skillAssignment")
    );
    let mut writes = vec![];
    let mut conflicts = vec![];
    let mut unrestorable = false;
    let guarded_config = document.get("kind").and_then(Value::as_str) == Some("configWrite");
    if guarded_config {
        if let Some(conflict) = super::config_write::newer_owner(&db, &cipher, id, &document)? {
            conflicts.push(conflict);
            unrestorable = true;
        }
    }
    let reviewed = if force {
        REPORTED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|e| e.id == id)
            .and_then(|entry| {
                if let Some(token) = review {
                    (entry.latest.token == token
                        && expected_conflict_paths == Some(entry.latest.paths.as_slice()))
                    .then(|| entry.latest.clone())
                } else {
                    Some(Review {
                        token: String::new(),
                        paths: entry.paths.clone(),
                        images: entry.images.clone(),
                    })
                }
            })
    } else {
        None
    };
    let confirmed = if !force {
        &[][..]
    } else if review.is_none() && expected_conflict_paths.is_some() {
        expected_conflict_paths.unwrap_or_default()
    } else {
        reviewed
            .as_ref()
            .map(|r| r.paths.as_slice())
            .unwrap_or_default()
    };
    let was_shown = |path: &Path, hash: &Option<String>| {
        reviewed
            .as_ref()
            .is_some_and(|r| r.images.iter().any(|(p, h)| p == path && h == hash))
    };
    let mut stmt =
        db.prepare("SELECT path,preimage,posthash FROM files WHERE id=? ORDER BY path")?;
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        let path = PathBuf::from(row.get::<_, String>(0)?);
        let parent = path
            .parent()
            .ok_or_else(|| error("snapshot_path_encoding"))?;
        if config::resolved_parent(parent)?.starts_with(config::resolved_parent(dir)?) {
            return Err(error("snapshot_recursive_target"));
        }
        let current = match config::read_user_file(&path) {
            Ok(bytes) => Zeroizing::new(bytes),
            Err(AppError::Config(code))
                if matches!(
                    code.as_str(),
                    "config_file_not_regular"
                        | "config_directory_not_regular"
                        | "config_file_size_or_type_invalid"
                ) =>
            {
                conflicts.push(config::display_user_path(&path));
                unrestorable = true;
                continue;
            }
            Err(err) => return Err(err),
        };
        if current.as_deref().is_some_and(private_image::rotating) {
            conflicts.push(config::display_user_path(&path));
            unrestorable = true;
            continue;
        }
        let observed = digest(current.as_deref());
        let codex_config =
            codex_provider && path.file_name().is_some_and(|name| name == "config.toml");
        if codex_config && path != crate::codex_config::get_codex_config_path() {
            conflicts.push(config::display_user_path(&path));
            unrestorable = true;
        }
        if (guarded_assignment || guarded_headers || codex_config || guarded_config)
            && newer_file_owner(&db, &row.get::<_, String>(0)?, id)?
        {
            // A later operation still owns this file, even when it reproduced
            // exactly the same bytes. Undo that operation first.
            conflicts.push(config::display_user_path(&path));
            unrestorable = true;
        }
        if row.get::<_, Option<String>>(2)? != observed {
            if force && (guarded_assignment || review.is_some()) && !was_shown(&path, &observed) {
                unrestorable = true;
            }
            conflicts.push(config::display_user_path(&path));
        }
        let encoded: Vec<u8> = row.get(1)?;
        let preimage = cipher.open_file(
            id,
            path.to_str()
                .ok_or_else(|| error("snapshot_path_encoding"))?,
            &encoded,
        )?;
        // Unmarked snapshots predate the header ledger or belong to a
        // different provider mutation. They cannot replace managed header
        // values or reintroduce a retired header from a historical TOML file.
        if codex_config
            && !guarded_headers
            && crate::services::provider::headers::history::requires_binding(
                preimage.as_deref(),
                current.as_deref(),
            )
        {
            conflicts.push(config::display_user_path(&path));
            unrestorable = true;
        }
        writes.push(ChangeSnapshotFileEntry {
            path,
            preimage,
            current,
            observed,
        });
    }
    drop(rows);
    drop(stmt);
    let mut current_domain = Value::Null;
    if !document.is_null() {
        domain.verify_database_binding(&document, &snapshot.affected_paths)?;
        conflicts.extend(domain.conflict_paths(&document)?);
        match domain.preflight(&document, confirmed) {
            Ok(current) => current_domain = current,
            Err(AppError::Conflict(resource)) => {
                if !conflicts.contains(&resource) {
                    // The state changed during preflight. Include any other
                    // newly changed resources in the replacement prompt.
                    conflicts.extend(domain.conflict_paths(&document)?);
                }
                conflicts.push(resource);
                unrestorable = true;
            }
            Err(err) => return Err(err),
        }
    }
    let mut trees = Vec::new();
    if document.get("kind").and_then(Value::as_str) == Some("skillAssignment") {
        trees = match crate::services::skill::bulk_assignment::SkillAssignmentDomain::observed_trees(
            &document,
            &current_domain,
        ) {
            Ok(trees) => trees,
            Err(AppError::Conflict(path)) if unrestorable && conflicts.contains(&path) => {
                // A foreign projection link already blocked preflight. No
                // approval can be bound to it, including an earlier prompt.
                REPORTED
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .retain(|entry| entry.id != id);
                conflicts.sort();
                conflicts.dedup();
                return Ok(UndoChangeSnapshotResult {
                    status: "conflict".into(),
                    snapshot,
                    conflict_paths: conflicts,
                    conflict_review_id: None,
                });
            }
            Err(err) => return Err(err),
        };
        for image in &trees {
            let display = config::display_user_path(&image.0);
            // Confirming a path neither releases another snapshot's ownership
            // nor authorizes a second external edit at the very same path.
            if newer_skill_owner(&db, &display, id)?
                || (force
                    && conflicts.contains(&display)
                    && confirmed.contains(&display)
                    && !was_shown(&image.0, &image.1))
            {
                conflicts.push(display);
                unrestorable = true;
            }
        }
    }
    // Guarded catalogue writes never overwrite an external edit, including
    // when an older renderer resubmits a confirmed list of conflict paths.
    if (guarded_headers || document.get("kind").and_then(Value::as_str) == Some("configWrite"))
        && !conflicts.is_empty()
    {
        unrestorable = true;
    }
    if unrestorable || conflicts.iter().any(|path| !confirmed.contains(path)) {
        conflicts.sort();
        conflicts.dedup();
        let token = remember_conflicts(id, &conflicts, force, &writes, &trees);
        return Ok(UndoChangeSnapshotResult {
            status: "conflict".into(),
            snapshot,
            conflict_paths: conflicts,
            conflict_review_id: Some(token),
        });
    }

    drop(db);
    let db = storage::writer(&lease)?;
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
            "UPDATE history SET undone=?,published=1 WHERE id=? AND undone IS NULL",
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
    REPORTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|entry| entry.id != id);
    Ok(UndoChangeSnapshotResult {
        status: "undone".into(),
        snapshot,
        conflict_paths: vec![],
        conflict_review_id: None,
    })
}
