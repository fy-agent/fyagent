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
    fn already_restored(&self, _domain: &Value) -> Result<bool, AppError> {
        Ok(false)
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InterruptedUndoRecovery {
    pub(crate) resumed_ids: Vec<String>,
    pub(crate) compensated_ids: Vec<String>,
    pub(crate) incomplete_ids: Vec<String>,
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UndoCrashPoint {
    AfterFileWriteBeforeCommit(usize),
    AfterFileCommit(usize),
    AfterDomainRestoreBeforeCommit,
    BeforeFinalCommit,
    DuringCompensationAfterFile(usize),
}

#[cfg(test)]
thread_local! {
    static NEXT_UNDO_CRASH: std::cell::Cell<Option<UndoCrashPoint>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(super) fn arm_undo_crash(point: Option<UndoCrashPoint>) {
    NEXT_UNDO_CRASH.set(point);
}

#[cfg(test)]
fn should_fail_undo_stage(point: UndoCrashPoint) -> bool {
    if NEXT_UNDO_CRASH.get() == Some(point) {
        NEXT_UNDO_CRASH.set(None);
        true
    } else {
        false
    }
}

fn has_undo_journal_table(db: &rusqlite::Connection) -> Result<bool, AppError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='undo_journal')",
        [],
        |row| row.get(0),
    )?)
}

fn ensure_undo_journal_tables(db: &rusqlite::Connection) -> Result<(), AppError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS undo_journal(
            id TEXT PRIMARY KEY REFERENCES history(id) ON DELETE CASCADE,
            state TEXT NOT NULL CHECK(state IN ('applying','compensating','incomplete')),
            step INTEGER NOT NULL DEFAULT 0,
            domain_done INTEGER NOT NULL DEFAULT 0,
            payload TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS undo_journal_files(
            id TEXT NOT NULL REFERENCES undo_journal(id) ON DELETE CASCADE,
            ord INTEGER NOT NULL,
            path TEXT NOT NULL,
            pre_undo BLOB NOT NULL,
            observed TEXT,
            preimage_hash TEXT,
            done INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(id, ord)
        );",
    )?;
    Ok(())
}

pub(super) fn active_journal_ids(db: &rusqlite::Connection) -> Result<String, AppError> {
    if !has_undo_journal_table(db)? {
        return Ok("[]".to_owned());
    }
    let mut stmt = db.prepare("SELECT id FROM undo_journal")?;
    let ids: Vec<String> = stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    serde_json::to_string(&ids).map_err(|_| error("snapshot_image_invalid"))
}

pub(super) fn incomplete_journal_ids(db: &rusqlite::Connection) -> Result<String, AppError> {
    if !has_undo_journal_table(db)? {
        return Ok("[]".to_owned());
    }
    let mut stmt = db.prepare("SELECT id FROM undo_journal WHERE state='incomplete'")?;
    let ids: Vec<String> = stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    serde_json::to_string(&ids).map_err(|_| error("snapshot_image_invalid"))
}

fn has_active_journal(db: &rusqlite::Connection, id: &str) -> Result<bool, AppError> {
    if !has_undo_journal_table(db)? {
        return Ok(false);
    }
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM undo_journal WHERE id=?)",
        [id],
        |row| row.get(0),
    )?)
}

fn undo_file_scope(ord: usize, path: &str) -> String {
    format!("undo-pre:{ord}:{path}")
}

fn commit_tx(
    db: &rusqlite::Connection,
    op: impl FnOnce(&rusqlite::Connection) -> Result<(), AppError>,
) -> Result<(), AppError> {
    if db.is_autocommit() {
        db.execute_batch("BEGIN IMMEDIATE")?;
    }
    match op(db) {
        Ok(()) => {
            db.execute_batch("COMMIT")?;
            Ok(())
        }
        Err(err) => {
            if !db.is_autocommit() {
                let _ = db.execute_batch("ROLLBACK");
            }
            Err(err)
        }
    }
}

fn verify_not_in_store(dir: &Path, path: &Path) -> Result<(), AppError> {
    let parent = path
        .parent()
        .ok_or_else(|| error("snapshot_path_encoding"))?;
    let resolved_store = config::resolved_parent(dir)?;
    let resolved_parent = config::resolved_parent(parent)?;
    if resolved_parent.starts_with(&resolved_store) {
        return Err(error("snapshot_recursive_target"));
    }
    Ok(())
}

fn restore_and_verify_file(
    dir: &Path,
    domain: &impl SnapshotDomain,
    path: &Path,
    target: Option<&[u8]>,
    expected_hash: Option<&str>,
) -> Result<(), AppError> {
    verify_not_in_store(dir, path)?;
    let parent_path = path
        .parent()
        .ok_or_else(|| error("snapshot_path_encoding"))?;
    // Pin an existing parent directory handle across restore and readback so a
    // concurrent rename or symlink swap cannot redirect verification or escape
    // into the snapshot store.
    let pinned = match config::Parent::open(parent_path, false) {
        Ok(handle) => {
            if handle.resolved.starts_with(config::resolved_parent(dir)?) {
                return Err(error("snapshot_recursive_target"));
            }
            Some(handle)
        }
        Err(AppError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    domain.restore_file(path, target, expected_hash)?;
    if let Some(handle) = pinned.as_ref() {
        handle.verify(parent_path)?;
    } else {
        verify_not_in_store(dir, path)?;
    }
    if Zeroizing::new(config::read_user_file(path)?).as_deref() != target {
        return Err(error("snapshot_readback_mismatch"));
    }
    if let Some(handle) = pinned.as_ref() {
        handle.verify(parent_path)?;
    }
    Ok(())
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
    if has_active_journal(&db, id)? {
        return Ok(false);
    }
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

struct JournalFileEntry {
    ord: usize,
    path: PathBuf,
    preimage: Zeroizing<Option<Vec<u8>>>,
    current: Zeroizing<Option<Vec<u8>>>,
    observed: Option<String>,
    preimage_hash: Option<String>,
    done: bool,
}

struct LoadedJournal {
    state: String,
    step: usize,
    domain_done: bool,
    current_domain: Value,
    files: Vec<JournalFileEntry>,
}

fn load_journal(
    db: &rusqlite::Connection,
    cipher: &private_image::Cipher,
    id: &str,
) -> Result<Option<LoadedJournal>, AppError> {
    if !has_undo_journal_table(db)? {
        return Ok(None);
    }
    let header: Option<(String, i64, i64, String)> = db
        .query_row(
            "SELECT state, step, domain_done, payload FROM undo_journal WHERE id=?",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((state, step_i64, domain_done, sealed_payload)) = header else {
        return Ok(None);
    };
    let step = usize::try_from(step_i64).map_err(|_| error("snapshot_image_invalid"))?;
    if state == "incomplete" {
        return Ok(Some(LoadedJournal {
            state,
            step,
            domain_done: domain_done != 0,
            current_domain: Value::Null,
            files: Vec::new(),
        }));
    }
    let raw_domain = cipher.open_file(id, "undo-domain", sealed_payload.as_bytes())?;
    let current_domain: Value = serde_json::from_slice(
        raw_domain
            .as_deref()
            .ok_or_else(|| error("snapshot_image_invalid"))?,
    )
    .map_err(|_| error("snapshot_image_invalid"))?;
    let expected_count: i64 = db.query_row(
        "SELECT COUNT(*) FROM undo_journal_files WHERE id=?",
        [id],
        |row| row.get(0),
    )?;
    let mut stmt = db.prepare(
        "SELECT j.ord, j.path, j.pre_undo, j.observed, j.preimage_hash, j.done, f.preimage
         FROM undo_journal_files j
         JOIN files f ON f.id = j.id AND f.path = j.path
         WHERE j.id=?
         ORDER BY j.ord ASC",
    )?;
    let mut rows = stmt.query([id])?;
    let mut files = Vec::new();
    while let Some(row) = rows.next()? {
        let ord_i64: i64 = row.get(0)?;
        let ord = usize::try_from(ord_i64).map_err(|_| error("snapshot_image_invalid"))?;
        let path_str: String = row.get(1)?;
        let pre_undo_blob: Vec<u8> = row.get(2)?;
        let observed: Option<String> = row.get(3)?;
        let preimage_hash: Option<String> = row.get(4)?;
        let done = row.get::<_, i64>(5)? != 0;
        let preimage_blob: Vec<u8> = row.get(6)?;
        let current = cipher.open_file(id, &undo_file_scope(ord, &path_str), &pre_undo_blob)?;
        let preimage = cipher.open_file(id, &path_str, &preimage_blob)?;
        if digest(preimage.as_deref()) != preimage_hash {
            return Err(error("snapshot_image_invalid"));
        }
        files.push(JournalFileEntry {
            ord,
            path: PathBuf::from(path_str),
            preimage,
            current,
            observed,
            preimage_hash,
            done,
        });
    }
    if files.len() as i64 != expected_count {
        return Err(error("snapshot_image_invalid"));
    }
    Ok(Some(LoadedJournal {
        state,
        step,
        domain_done: domain_done != 0,
        current_domain,
        files,
    }))
}

#[allow(clippy::too_many_arguments)]
fn compensate_journal(
    dir: &Path,
    db: &rusqlite::Connection,
    id: &str,
    document: &Value,
    current_domain: &Value,
    writes: &mut [JournalFileEntry],
    domain_attempted: bool,
    domain: &impl SnapshotDomain,
) -> Result<(), AppError> {
    commit_tx(db, |db| {
        db.execute(
            "UPDATE undo_journal SET state='compensating' WHERE id=?",
            [id],
        )?;
        Ok(())
    })?;
    let mut failed = false;
    if !document.is_null() && domain_attempted {
        if domain.compensate(document, current_domain).is_err() {
            failed = true;
        } else if commit_tx(db, |db| {
            db.execute("UPDATE undo_journal SET domain_done=0 WHERE id=?", [id])?;
            Ok(())
        })
        .is_err()
        {
            failed = true;
        }
    }
    for file in writes.iter_mut().rev() {
        // A failed or interrupted write may have reached disk before its
        // checkpoint committed. Revert only bytes proven to be our preimage.
        let compensation = (|| {
            let current = Zeroizing::new(config::read_user_file(&file.path)?);
            if current.as_deref() == file.current.as_deref() {
                return Ok(());
            }
            if current.as_deref() == file.preimage.as_deref() {
                restore_and_verify_file(
                    dir,
                    domain,
                    &file.path,
                    file.current.as_deref(),
                    file.preimage_hash.as_deref(),
                )?;
                return Ok(());
            }
            // A third state is not ours to overwrite or claim as compensated.
            Err(error("snapshot_compensation_incomplete"))
        })();
        if compensation.is_ok() {
            if file.done {
                file.done = false;
                if commit_tx(db, |db| {
                    db.execute(
                        "UPDATE undo_journal_files SET done=0 WHERE id=? AND ord=?",
                        params![id, file.ord as i64],
                    )?;
                    Ok(())
                })
                .is_err()
                {
                    failed = true;
                }
            }
            #[cfg(test)]
            if should_fail_undo_stage(UndoCrashPoint::DuringCompensationAfterFile(file.ord)) {
                return Err(error("injected_undo_crash"));
            }
        } else {
            failed = true;
        }
    }
    if failed {
        let _ = commit_tx(db, |db| {
            db.execute(
                "UPDATE undo_journal SET state='incomplete' WHERE id=?",
                [id],
            )?;
            Ok(())
        });
        return Err(error("snapshot_compensation_incomplete"));
    }
    commit_tx(db, |db| {
        db.execute("DELETE FROM undo_journal WHERE id=?", [id])?;
        Ok(())
    })?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_and_finalize(
    dir: &Path,
    db: &rusqlite::Connection,
    id: &str,
    snapshot: &mut ChangeSnapshotSummary,
    document: &Value,
    current_domain: &Value,
    writes: &mut [JournalFileEntry],
    step: usize,
    domain_done: bool,
    resuming: bool,
    domain: &impl SnapshotDomain,
) -> Result<UndoChangeSnapshotResult, AppError> {
    if !document.is_null() {
        domain.verify_database_binding(document, &snapshot.affected_paths)?;
    }
    let mut apply_err: Option<AppError> = None;
    let mut touched = step.min(writes.len());
    let mut domain_attempted = domain_done;

    for file in writes.iter_mut() {
        if file.done {
            touched = touched.max(file.ord + 1);
            continue;
        }
        if resuming {
            let actual = match config::read_user_file(&file.path) {
                Ok(bytes) => Zeroizing::new(bytes),
                Err(err) => {
                    apply_err = Some(err);
                    break;
                }
            };
            if actual.as_deref() == file.preimage.as_deref() {
                file.done = true;
                touched = touched.max(file.ord + 1);
                if let Err(err) = commit_tx(db, |db| {
                    db.execute(
                        "UPDATE undo_journal_files SET done=1 WHERE id=? AND ord=?",
                        params![id, file.ord as i64],
                    )?;
                    db.execute(
                        "UPDATE undo_journal SET step=? WHERE id=?",
                        params![touched as i64, id],
                    )?;
                    Ok(())
                }) {
                    apply_err = Some(err);
                    break;
                }
                continue;
            }
            if actual.as_deref() != file.current.as_deref() {
                apply_err = Some(AppError::Conflict(config::display_user_path(&file.path)));
                break;
            }
        }
        // Record the high-water mark before writing so recovery knows which
        // files may have been mutated and which were never reached.
        touched = touched.max(file.ord + 1);
        if let Err(err) = commit_tx(db, |db| {
            db.execute(
                "UPDATE undo_journal SET step=? WHERE id=?",
                params![touched as i64, id],
            )?;
            Ok(())
        }) {
            apply_err = Some(err);
            break;
        }
        if let Err(err) = restore_and_verify_file(
            dir,
            domain,
            &file.path,
            file.preimage.as_deref(),
            file.observed.as_deref(),
        ) {
            apply_err = Some(err);
            break;
        }
        #[cfg(test)]
        if should_fail_undo_stage(UndoCrashPoint::AfterFileWriteBeforeCommit(file.ord)) {
            return Err(error("injected_undo_crash"));
        }
        file.done = true;
        if let Err(err) = commit_tx(db, |db| {
            db.execute(
                "UPDATE undo_journal_files SET done=1 WHERE id=? AND ord=?",
                params![id, file.ord as i64],
            )?;
            Ok(())
        }) {
            apply_err = Some(err);
            break;
        }
        #[cfg(test)]
        if should_fail_undo_stage(UndoCrashPoint::AfterFileCommit(file.ord)) {
            return Err(error("injected_undo_crash"));
        }
    }

    if apply_err.is_none() && !document.is_null() && !domain_done {
        let skip_restore = if resuming {
            match domain.already_restored(document) {
                Ok(done) => done,
                Err(err) => {
                    apply_err = Some(err);
                    false
                }
            }
        } else {
            false
        };
        if apply_err.is_none() {
            if skip_restore {
                domain_attempted = true;
                if let Err(err) = commit_tx(db, |db| {
                    db.execute("UPDATE undo_journal SET domain_done=1 WHERE id=?", [id])?;
                    Ok(())
                }) {
                    apply_err = Some(err);
                }
            } else {
                domain_attempted = true;
                if let Err(err) = domain.restore(document, current_domain) {
                    apply_err = Some(err);
                } else {
                    #[cfg(test)]
                    if should_fail_undo_stage(UndoCrashPoint::AfterDomainRestoreBeforeCommit) {
                        return Err(error("injected_undo_crash"));
                    }
                    if let Err(err) = commit_tx(db, |db| {
                        db.execute("UPDATE undo_journal SET domain_done=1 WHERE id=?", [id])?;
                        Ok(())
                    }) {
                        apply_err = Some(err);
                    }
                }
            }
        }
    }

    if let Some(cause) = apply_err {
        compensate_journal(
            dir,
            db,
            id,
            document,
            current_domain,
            &mut writes[..touched],
            domain_attempted,
            domain,
        )?;
        return Err(cause);
    }

    #[cfg(test)]
    if should_fail_undo_stage(UndoCrashPoint::BeforeFinalCommit) {
        return Err(error("injected_undo_crash"));
    }

    let time = now();
    if let Err(cause) = commit_tx(db, |db| {
        db.execute(
            "UPDATE history SET undone=?,published=1 WHERE id=? AND undone IS NULL",
            params![time, id],
        )?;
        db.execute("DELETE FROM undo_journal WHERE id=?", [id])?;
        Ok(())
    }) {
        compensate_journal(
            dir,
            db,
            id,
            document,
            current_domain,
            &mut writes[..touched],
            domain_attempted,
            domain,
        )?;
        return Err(cause);
    }
    snapshot.undone_at = Some(time);
    snapshot.can_undo = false;
    REPORTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|entry| entry.id != id);
    Ok(UndoChangeSnapshotResult {
        status: "undone".into(),
        snapshot: snapshot.clone(),
        conflict_paths: vec![],
        conflict_review_id: None,
    })
}

pub(crate) fn recover_interrupted_undos(
    domain: &impl SnapshotDomain,
) -> Result<InterruptedUndoRecovery, AppError> {
    let _guard = transaction_lock()?;
    as_user(|| recover_interrupted_undos_at(&storage::directory(), domain))
}

pub(super) fn recover_interrupted_undos_at(
    dir: &Path,
    domain: &impl SnapshotDomain,
) -> Result<InterruptedUndoRecovery, AppError> {
    let Some(db) = storage::reader(dir)? else {
        return Ok(InterruptedUndoRecovery::default());
    };
    if !has_undo_journal_table(&db)? {
        return Ok(InterruptedUndoRecovery::default());
    }
    let mut stmt = db.prepare("SELECT id, state FROM undo_journal ORDER BY rowid ASC")?;
    let entries: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    drop(stmt);
    drop(db);

    let mut report = InterruptedUndoRecovery::default();
    for (id, state) in entries {
        if state == "incomplete" {
            report.incomplete_ids.push(id);
            continue;
        }
        match undo_reviewed_at(dir, &id, false, None, None, domain) {
            Ok(result) if result.status == "undone" => report.resumed_ids.push(id),
            Ok(_) => report.incomplete_ids.push(id),
            Err(AppError::Config(code)) if code == "snapshot_undo_compensated" => {
                report.compensated_ids.push(id);
            }
            Err(AppError::Config(code)) if code == "snapshot_compensation_incomplete" => {
                report.incomplete_ids.push(id);
            }
            Err(_) => {
                let still_pending = storage::reader(dir)?
                    .map(|reader| has_active_journal(&reader, &id))
                    .transpose()?
                    .unwrap_or(true);
                if still_pending {
                    report.incomplete_ids.push(id);
                } else {
                    report.compensated_ids.push(id);
                }
            }
        }
    }
    Ok(report)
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
    if let Some(mut journal) = load_journal(&db, &cipher, id)? {
        if journal.state == "incomplete" {
            return Err(error("snapshot_compensation_incomplete"));
        }
        if !document.is_null() {
            domain.verify_database_binding(&document, &snapshot.affected_paths)?;
        }
        let touched = journal.step.min(journal.files.len());
        drop(db);
        let db = storage::writer(&lease)?;
        return match journal.state.as_str() {
            "applying" => apply_and_finalize(
                dir,
                &db,
                id,
                &mut snapshot,
                &document,
                &journal.current_domain,
                &mut journal.files,
                journal.step,
                journal.domain_done,
                true,
                domain,
            ),
            "compensating" => {
                compensate_journal(
                    dir,
                    &db,
                    id,
                    &document,
                    &journal.current_domain,
                    &mut journal.files[..touched],
                    !document.is_null(),
                    domain,
                )?;
                Err(error("snapshot_undo_compensated"))
            }
            _ => Err(error("snapshot_compensation_incomplete")),
        };
    }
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
        verify_not_in_store(dir, &path)?;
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
                return Err(error("snapshot_target_unrestorable"));
            }
            Err(err) => return Err(err),
        };
        if current.as_deref().is_some_and(private_image::rotating) {
            return Err(error("snapshot_target_unrestorable"));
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

    // Seal the complete pre-undo file bytes and domain state under SnapshotV2
    // before mutating any target so an abrupt crash mid-undo can safely resume
    // or compensate without false conflicts or plaintext secret leakage.
    let domain_bytes = Zeroizing::new(
        serde_json::to_vec(&current_domain).map_err(|_| error("snapshot_image_invalid"))?,
    );
    let sealed_domain = String::from_utf8(cipher.file(id, "undo-domain", Some(&domain_bytes))?)
        .map_err(|_| error("snapshot_image_invalid"))?;
    if !private_image::available(&sealed_domain) {
        return Err(error("snapshot_target_unrestorable"));
    }
    let mut journal_rows = Vec::with_capacity(writes.len());
    let mut journal_files = Vec::with_capacity(writes.len());
    for (ord, file) in writes.into_iter().enumerate() {
        let path_str = file
            .path
            .to_str()
            .ok_or_else(|| error("snapshot_path_encoding"))?
            .to_owned();
        let pre_undo_blob = cipher.file(
            id,
            &undo_file_scope(ord, &path_str),
            file.current.as_deref(),
        )?;
        if !private_image::available(std::str::from_utf8(&pre_undo_blob).unwrap_or("")) {
            return Err(error("snapshot_target_unrestorable"));
        }
        let preimage_hash = digest(file.preimage.as_deref());
        journal_rows.push((
            ord as i64,
            path_str,
            pre_undo_blob,
            file.observed.clone(),
            preimage_hash.clone(),
        ));
        journal_files.push(JournalFileEntry {
            ord,
            path: file.path,
            preimage: file.preimage,
            current: file.current,
            observed: file.observed,
            preimage_hash,
            done: false,
        });
    }

    drop(db);
    let db = storage::writer(&lease)?;
    commit_tx(&db, |db| {
        ensure_undo_journal_tables(db)?;
        db.execute(
            "INSERT INTO undo_journal(id,state,step,domain_done,payload) VALUES(?,'applying',0,0,?)",
            params![id, sealed_domain],
        )?;
        for (ord, path_str, pre_undo_blob, observed, preimage_hash) in &journal_rows {
            db.execute(
                "INSERT INTO undo_journal_files(id,ord,path,pre_undo,observed,preimage_hash,done)
                 VALUES(?,?,?,?,?,?,0)",
                params![id, ord, path_str, pre_undo_blob, observed, preimage_hash],
            )?;
        }
        Ok(())
    })?;

    apply_and_finalize(
        dir,
        &db,
        id,
        &mut snapshot,
        &document,
        &current_domain,
        &mut journal_files,
        0,
        false,
        false,
        domain,
    )
}
