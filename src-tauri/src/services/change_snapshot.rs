//! Device-local history. Only native writers construct a draft or supply paths.
//! The snapshot UUID determines restore targets. Confirmations refer to their display paths.
use crate::{config, error::AppError};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use zeroize::Zeroizing;

pub(crate) mod byok;
mod config_head;
pub(crate) use config_head::{mcp_revisions, pending_mcp_heads};
pub(crate) mod config_write;
mod file_changes;
mod legacy_cleanup;
mod legacy_inspection;
mod operation_journal;
pub(crate) use operation_journal::begin_assignment;
pub(crate) use operation_journal::inbox::{
    acknowledge as acknowledge_assignment, pending_ids as pending_assignment_ids,
};
pub(crate) use storage::lease_busy as assignment_busy;
mod private_image;
pub(crate) use legacy_cleanup::{
    confirm_legacy_cleanup, preview_legacy_cleanup, LegacyCleanupPreview, LegacyCleanupReceipt,
};
pub(crate) use private_image::rotating as contains_rotating_authorization;
pub(crate) mod receipts;
mod recovery;
mod registry;
mod storage;
mod undo;
pub(crate) mod workbench;
pub(crate) mod workbuddy;
pub(crate) use storage::{
    assignment_lease, business_database_identity, verify_legacy_database_identity,
};
pub(crate) use storage::{
    check_file as check_private_file, lease as private_lease, Lease as PrivateLease,
};
pub(crate) use undo::recover_interrupted_undos;
pub(crate) use undo::{
    assignment_current, undo, undo_reviewed, SnapshotDomain, UndoChangeSnapshotResult,
};

// Explicitly registered by a single test subprocess. Unrelated unit tests
// keep their own process-local history and in-memory credential backend.
#[cfg(test)]
static ASSIGNMENT_TEST_HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) fn register_assignment_test_home(home: &Path) -> std::io::Result<()> {
    let root = home.canonicalize()?;
    let tmp = std::env::temp_dir().canonicalize()?;
    if !home.is_absolute() || !root.is_dir() || root == tmp || !root.starts_with(tmp) {
        return Err(std::io::Error::other(
            "expected an isolated process fixture",
        ));
    }
    ASSIGNMENT_TEST_HOME
        .set(root)
        .map_err(|_| std::io::Error::other("process fixture already set"))
}

static TRANSACTION: Mutex<()> = Mutex::new(());
pub(crate) fn transaction_lock() -> Result<MutexGuard<'static, ()>, AppError> {
    TRANSACTION
        .lock()
        .map_err(|_| error("snapshot_lock_unavailable"))
}

#[cfg(all(feature = "test-hooks", debug_assertions))]
static SNAPSHOT_TEST_HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Bind the integration-test process to the temp home its harness created.
/// The desktop application never registers a home.
#[cfg(all(feature = "test-hooks", debug_assertions))]
pub fn register_snapshot_test_home(home: &Path) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};

    #[cfg(target_os = "windows")]
    if crate::windows_runtime::formal_windows_build() {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "release manifest cannot register a snapshot test home",
        ));
    }
    if !home.is_absolute() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "expected an absolute test home",
        ));
    }
    let home = home.canonicalize()?;
    let temp = std::env::temp_dir().canonicalize()?;
    if !home.is_dir() || home == temp || !home.starts_with(temp) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "expected an isolated temp directory",
        ));
    }
    if SNAPSHOT_TEST_HOME.get_or_init(|| home.clone()) != &home {
        return Err(Error::new(
            ErrorKind::AlreadyExists,
            "snapshot test home already registered",
        ));
    }
    Ok(())
}

#[cfg(all(not(test), feature = "test-hooks", debug_assertions))]
fn registered_test_home() -> bool {
    let Some(registered) = SNAPSHOT_TEST_HOME.get() else {
        return false;
    };
    let home = crate::config::get_home_dir();
    home.is_absolute()
        && home.canonicalize().as_ref().ok() == Some(registered)
        && std::env::var_os("FYAGENT_TEST_HOME")
            .map(PathBuf::from)
            .is_some_and(|p| p.is_absolute() && p.canonicalize().as_ref().ok() == Some(registered))
}

// Unit-test histories live in TempDir. Integration-test histories require
// the harness-registered home. Exercise the real Explorer context first.
#[cfg(all(
    target_os = "windows",
    any(test, all(feature = "test-hooks", debug_assertions))
))]
fn headless_test_store() -> bool {
    #[cfg(not(test))]
    if !registered_test_home() {
        return false;
    }
    crate::windows_runtime::initialize_windows_user_context().is_err()
}

#[cfg(test)]
thread_local! {
    static USER_SCOPE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn assert_user_scope() {
    assert!(
        USER_SCOPE.get(),
        "private file operation outside the snapshot user scope"
    );
}

pub(super) fn as_user<R>(operation: impl FnOnce() -> Result<R, AppError>) -> Result<R, AppError> {
    #[cfg(test)]
    let _scope = {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                USER_SCOPE.set(self.0);
            }
        }
        Restore(USER_SCOPE.replace(true))
    };
    #[cfg(target_os = "windows")]
    {
        #[cfg(any(test, all(feature = "test-hooks", debug_assertions)))]
        if headless_test_store() {
            return operation();
        }
        crate::windows_runtime::with_snapshot_user(|| error("snapshot_user_unavailable"), operation)
    }
    #[cfg(target_os = "macos")]
    operation()
}

fn error(code: &str) -> AppError {
    AppError::Config(code.to_owned())
}
fn digest(value: Option<&[u8]>) -> Option<String> {
    value.map(|bytes| format!("{:x}", Sha256::digest(bytes)))
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSnapshotSummary {
    pub snapshot_id: String,
    pub created_at: String,
    pub action_type: String,
    pub summary: String,
    pub apps: Vec<String>,
    pub affected_paths: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    file_changes: Vec<file_changes::FileChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<bool>,
    pub can_undo: bool,
    pub undone_at: Option<String>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static FAIL_HEADER_PUBLICATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) struct SnapshotDraft {
    info: ChangeSnapshotSummary,
    before: BTreeMap<PathBuf, Zeroizing<Option<Vec<u8>>>>,
    cipher: private_image::Cipher,
    pending: bool,
    config: Option<config_head::Checkpoint>,
    _lease: storage::Lease,
}

impl SnapshotDraft {
    pub(crate) fn capture(
        action_type: &str,
        summary: &str,
        apps: Vec<String>,
        paths: Vec<PathBuf>,
    ) -> Result<Self, AppError> {
        Self::capture_at(storage::directory(), action_type, summary, apps, paths)
    }

    fn capture_at(
        directory: PathBuf,
        action_type: &str,
        summary: &str,
        apps: Vec<String>,
        paths: Vec<PathBuf>,
    ) -> Result<Self, AppError> {
        as_user(|| {
            let mut info = ChangeSnapshotSummary {
                snapshot_id: uuid::Uuid::new_v4().to_string(),
                created_at: now(),
                action_type: action_type.into(),
                summary: summary.into(),
                apps,
                affected_paths: vec![],
                file_changes: vec![],
                interrupted: None,
                can_undo: true,
                undone_at: None,
            };
            let mut before = BTreeMap::new();
            let lease = storage::lease(&directory)?;
            let db = storage::writer(&lease)?;
            recovery::recover_orphans(&db)?;
            let cipher = private_image::Cipher::create_or_load(&db)?;
            let resolved_store = config::resolved_parent(&directory)?;
            let mut targets = BTreeSet::new();
            db.execute("INSERT INTO history(id,created,action,title,apps,paths,domain) VALUES(?,?,?,?,?,'[]',?)",
                params![info.snapshot_id,info.created_at,info.action_type,info.summary,
                serde_json::json!(info.apps).to_string(),cipher.domain(&info.snapshot_id,&Value::Null,true)?])?;
            for path in paths.into_iter().collect::<BTreeSet<_>>() {
                let resolved = config::resolved_parent(
                    path.parent()
                        .ok_or_else(|| error("snapshot_path_encoding"))?,
                )?
                .join(
                    path.file_name()
                        .ok_or_else(|| error("snapshot_path_encoding"))?,
                );
                if resolved.starts_with(&resolved_store) || !targets.insert(resolved) {
                    return Err(error("snapshot_recursive_target"));
                }
                let name = path
                    .to_str()
                    .ok_or_else(|| error("snapshot_path_encoding"))?;
                let bytes = Zeroizing::new(config::read_user_file(&path)?);
                info.can_undo &= !bytes.as_deref().is_some_and(private_image::rotating);
                let protected = cipher.file(&info.snapshot_id, name, bytes.as_deref())?;
                db.execute(
                    "INSERT INTO files(id,path,preimage) VALUES(?,?,?)",
                    params![info.snapshot_id, name, protected],
                )?;
                before.insert(path, bytes);
            }
            if !info.can_undo {
                db.execute(
                    "UPDATE history SET domain=? WHERE id=?",
                    params![
                        cipher.domain(&info.snapshot_id, &Value::Null, false)?,
                        info.snapshot_id
                    ],
                )?;
            }
            db.execute_batch("COMMIT")?;
            Ok(Self {
                info,
                cipher,
                before,
                pending: true,
                config: None,
                _lease: lease,
            })
        })
    }

    pub(crate) fn staged_id(&self) -> String {
        self.info.snapshot_id.clone()
    }

    pub(crate) fn preserve_staged(&mut self) {
        self.pending = false;
    }

    pub(crate) fn add_affected_paths(&mut self, paths: &[PathBuf]) {
        self.info
            .affected_paths
            .extend(paths.iter().map(|p| config::display_user_path(p)));
    }
    pub(crate) fn preimage_hash(&self, path: &Path) -> Option<Option<String>> {
        self.before.get(path).map(|image| digest(image.as_deref()))
    }

    fn protected_domain(&self, domain: &Value) -> Result<String, AppError> {
        self.cipher
            .domain(&self.info.snapshot_id, domain, self.info.can_undo)
    }

    #[cfg(test)]
    fn stage_domain(&mut self, before: &Value) -> Result<(), AppError> {
        as_user(|| {
            let db = storage::writer(&self._lease)?;
            db.execute(
                "UPDATE history SET domain=? WHERE id=? AND published=0",
                params![self.protected_domain(before)?, self.info.snapshot_id],
            )?;
            db.execute_batch("COMMIT")?;
            Ok(())
        })
    }

    /// Persist an undo-ready domain and baseline file hashes before the first write.
    pub(crate) fn stage_recovery(&mut self, domain: &Value) -> Result<(), AppError> {
        self.stage_recovery_with_paths(domain, &[])
    }

    pub(crate) fn stage_recovery_with_paths(
        &mut self,
        domain: &Value,
        stage_paths: &[PathBuf],
    ) -> Result<(), AppError> {
        as_user(|| {
            let db = storage::writer(&self._lease)?;
            let mut paths = self.info.affected_paths.clone();
            paths.extend(
                stage_paths
                    .iter()
                    .map(|path| config::display_user_path(path)),
            );
            for (path, bytes) in &self.before {
                paths.push(config::display_user_path(path));
                db.execute(
                    "UPDATE files SET posthash=? WHERE id=? AND path=?",
                    params![
                        digest(bytes.as_deref()),
                        self.info.snapshot_id,
                        path.to_str()
                    ],
                )?;
            }
            paths.sort();
            paths.dedup();
            let updated = db.execute(
                "UPDATE history SET published=2,domain=?,paths=? WHERE id=? AND published=0",
                params![
                    self.protected_domain(domain)?,
                    serde_json::json!(paths).to_string(),
                    self.info.snapshot_id
                ],
            )?;
            if updated != 1 {
                return Err(error("snapshot_stage_missing"));
            }
            if let Some(checkpoint) = &self.config {
                checkpoint.stage(&db, &self.cipher, &self.info.snapshot_id)?;
            }
            db.execute_batch("COMMIT")?;
            Ok(())
        })
    }

    pub(crate) fn checkpoint_file(&self, path: &Path, hash: Option<&str>) -> Result<(), AppError> {
        as_user(|| {
            let db = storage::writer(&self._lease)?;
            if db.execute(
                "UPDATE files SET posthash=? WHERE id=? AND path=?",
                params![hash, self.info.snapshot_id, path.to_str()],
            )? != 1
            {
                return Err(error("snapshot_unplanned_target"));
            }
            db.execute_batch("COMMIT")?;
            Ok(())
        })
    }

    /// Until the header ledger has committed, the owner cannot supply an
    /// undoable postimage. A crash leaves read-only recovery material.
    pub(crate) fn stage_unverified_domain(&self, domain: &Value) -> Result<(), AppError> {
        as_user(|| {
            let db = storage::writer(&self._lease)?;
            if db.execute(
                "UPDATE history SET domain=?,published=0 WHERE id=? AND published=2",
                params![self.protected_domain(domain)?, self.info.snapshot_id],
            )? != 1
            {
                return Err(error("snapshot_stage_missing"));
            }
            db.execute_batch("COMMIT")?;
            Ok(())
        })
    }

    pub(crate) fn checkpoint_domain(&self, domain: &Value) -> Result<(), AppError> {
        as_user(|| {
            let db = storage::writer(&self._lease)?;
            if db.execute(
                "UPDATE history SET domain=? WHERE id=? AND published=2",
                params![self.protected_domain(domain)?, self.info.snapshot_id],
            )? != 1
            {
                return Err(error("snapshot_stage_missing"));
            }
            db.execute_batch("COMMIT")?;
            Ok(())
        })
    }

    #[cfg(test)]
    fn commit(self, domain: Value) -> Result<Option<ChangeSnapshotSummary>, AppError> {
        self.commit_expected(domain, &[])
    }

    pub(crate) fn commit_expected(
        mut self,
        domain: Value,
        expected: &[(PathBuf, Option<String>)],
    ) -> Result<Option<ChangeSnapshotSummary>, AppError> {
        self.publish_expected(domain, expected)
    }

    /// Keep the stage and its lease alive while the caller compensates domain writes.
    pub(crate) fn publish(
        &mut self,
        domain: Value,
    ) -> Result<Option<ChangeSnapshotSummary>, AppError> {
        self.publish_expected(domain, &[])
    }

    pub(crate) fn publish_expected(
        &mut self,
        domain: Value,
        expected: &[(PathBuf, Option<String>)],
    ) -> Result<Option<ChangeSnapshotSummary>, AppError> {
        self.publish_assignment(domain, expected, None)
    }

    pub(crate) fn publish_assignment(
        &mut self,
        domain: Value,
        expected: &[(PathBuf, Option<String>)],
        operation: Option<(&str, &[bool])>,
    ) -> Result<Option<ChangeSnapshotSummary>, AppError> {
        as_user(|| {
            let known: BTreeMap<_, _> = expected.iter().cloned().collect();
            if known.len() != expected.len()
                || known.keys().any(|path| !self.before.contains_key(path))
            {
                return Err(error("snapshot_unplanned_target"));
            }
            let mut written = BTreeMap::new();
            let result = (|| {
                // Establish every writer-owned postimage before reading a single
                // live target. A mismatch on the first path must not skip the
                // compensation for a successfully changed later path.
                for (path, before) in &self.before {
                    let expected = match known.get(path) {
                        Some(hash) => Some(hash.clone()),
                        None => config::file_mutation_expected_hash(path)?,
                    };
                    if let Some(hash) = expected {
                        if hash != digest(before.as_deref()) {
                            written.insert(path.clone(), hash);
                        }
                    }
                }
                for (path, before) in &self.before {
                    let current = Zeroizing::new(config::read_user_file(path)?);
                    let expected = written
                        .get(path)
                        .cloned()
                        .unwrap_or_else(|| digest(before.as_deref()));
                    if written.contains_key(path)
                        && current.as_deref().is_some_and(private_image::rotating)
                    {
                        self.info.can_undo = false;
                    }
                    if expected != digest(current.as_deref()) {
                        return Err(AppError::Conflict(config::display_user_path(path)));
                    }
                }
                if written.is_empty() && domain.is_null() {
                    return Ok(None);
                }
                let db = storage::writer(&self._lease)?;
                for path in self.before.keys() {
                    let key = path
                        .to_str()
                        .ok_or_else(|| error("snapshot_path_encoding"))?;
                    if let Some(hash) = written.get(path) {
                        db.execute(
                            "UPDATE files SET posthash=? WHERE id=? AND path=?",
                            params![hash, self.info.snapshot_id, key],
                        )?;
                        self.info
                            .affected_paths
                            .push(config::display_user_path(path));
                    } else {
                        db.execute(
                            "DELETE FROM files WHERE id=? AND path=?",
                            params![self.info.snapshot_id, key],
                        )?;
                    }
                }
                self.info.affected_paths.sort();
                self.info.affected_paths.dedup();
                let affected = serde_json::json!(self.info.affected_paths).to_string();
                let encoded = self.protected_domain(&domain)?;
                self.info.can_undo &= private_image::available(&encoded);
                #[cfg(test)]
                if domain.pointer("/payload/headers/after").is_some()
                    && FAIL_HEADER_PUBLICATION.replace(false)
                {
                    return Err(error("injected_header_publication_failure"));
                }
                let updated = db.execute(
                    "UPDATE history SET published=1,domain=?,paths=?,title=? WHERE id=? AND published IN (0,2)",
                    params![encoded, affected, self.info.summary, self.info.snapshot_id],
                )?;
                if updated != 1 {
                    return Err(error("snapshot_stage_missing"));
                }
                // A recovery checkpoint can describe an unchanged target. Record
                // the net effect only when committing verified postimages.
                file_changes::record(
                    &db,
                    &self.info.snapshot_id,
                    written.iter().map(|(path, hash)| {
                        (path.as_path(), self.before[path].is_some(), hash.is_some())
                    }),
                )?;
                if let Some((operation_id, changes)) = operation {
                    if !self.info.can_undo {
                        return Err(error("snapshot_receipt_unavailable"));
                    }
                    operation_journal::publish_assignment(
                        &db,
                        &self.cipher,
                        operation_id,
                        changes,
                        &self.info.snapshot_id,
                    )?;
                }
                if let Some(checkpoint) = &self.config {
                    checkpoint.finish(
                        &db,
                        &self.cipher,
                        &self.info.snapshot_id,
                        Some(self.info.can_undo),
                    )?;
                }
                recovery::trim_history(&db)?;
                db.execute_batch("COMMIT")?;
                self.pending = false;
                Ok(Some(self.info.clone()))
            })();
            if result.is_err() {
                // Known postimages also cover files after the first verification error.
                for (path, hash) in known {
                    if digest(self.before[&path].as_deref()) != hash {
                        written.insert(path, hash);
                    }
                }
                self.restore_owned(&written, expected)?;
            }
            result
        })
    }

    pub(crate) fn rollback_expected(
        mut self,
        expected: &[(PathBuf, Option<String>)],
    ) -> Result<(), AppError> {
        self.rollback_expected_in_place(expected)
    }

    pub(crate) fn rollback_expected_in_place(
        &mut self,
        expected: &[(PathBuf, Option<String>)],
    ) -> Result<(), AppError> {
        let written: BTreeMap<_, _> = expected.iter().cloned().collect();
        if written.len() != expected.len()
            || written.keys().any(|path| !self.before.contains_key(path))
        {
            return Err(error("snapshot_unplanned_target"));
        }
        as_user(|| self.restore_owned(&written, expected))
    }

    fn restore_owned(
        &mut self,
        written: &BTreeMap<PathBuf, Option<String>>,
        expected: &[(PathBuf, Option<String>)],
    ) -> Result<(), AppError> {
        let mut failed = false;
        // A BTreeMap's lexical order is unrelated to the caller's write order.
        let declared: BTreeSet<_> = expected.iter().map(|(path, _)| path).collect();
        let reverse = expected
            .iter()
            .rev()
            .filter_map(|(path, _)| written.get(path).map(|hash| (path, hash)));
        let implicit = written
            .iter()
            .rev()
            .filter(|(path, _)| !declared.contains(path));
        for (path, hash) in reverse.chain(implicit) {
            let before = self
                .before
                .get(path)
                .ok_or_else(|| error("snapshot_unplanned_target"))?;
            if undo::restore_file(path, before.as_deref(), hash.as_deref()).is_err() {
                failed = true
            }
        }
        if failed {
            // Keep the preimages if another writer prevents compensation.
            // An undo-ready stage still requires its normal conflict checks.
            self.pending = false;
            let db = storage::writer(&self._lease)?;
            for (path, hash) in written {
                db.execute(
                    "UPDATE files SET posthash=? WHERE id=? AND path=?",
                    params![hash, self.info.snapshot_id, path.to_str()],
                )?;
            }
            db.execute(
                "UPDATE history SET published=CASE WHEN published=2 THEN 2 ELSE -1 END WHERE id=? AND published IN (0,2)",
                [&self.info.snapshot_id],
            )?;
            // Bound private file-only compensation evidence separately from timeline entries.
            db.execute(
                "DELETE FROM history WHERE published=-1 AND seq NOT IN
                (SELECT seq FROM history WHERE published=-1 ORDER BY seq DESC LIMIT 30)",
                [],
            )?;
            db.execute_batch("COMMIT")?;
            return Err(error("snapshot_compensation_incomplete"));
        }
        Ok(())
    }
}

impl Drop for SnapshotDraft {
    fn drop(&mut self) {
        // Unwinding can interrupt a writer after a file was replaced but
        // before it checkpointed the new hash. Keep the same recovery data
        // that an abrupt process exit would leave.
        if self.pending && !std::thread::panicking() {
            let _ = as_user(|| {
                let db = storage::writer(&self._lease)?;
                if let Some(checkpoint) = &self.config {
                    // Recorded writes only discard their checkpoint after
                    // explicit verification of the complete preimage.
                    if checkpoint.recorded() {
                        return Ok(());
                    }
                    checkpoint.finish(&db, &self.cipher, &self.info.snapshot_id, None)?;
                }
                db.execute(
                    "DELETE FROM history WHERE id=? AND published IN (0,2)",
                    [&self.info.snapshot_id],
                )?;
                db.execute_batch("COMMIT")?;
                Ok(())
            });
        }
    }
}

pub(crate) fn list(limit: Option<usize>) -> Result<Vec<ChangeSnapshotSummary>, AppError> {
    as_user(|| list_at(&storage::directory(), limit))
}

fn list_at(dir: &Path, limit: Option<usize>) -> Result<Vec<ChangeSnapshotSummary>, AppError> {
    let Some(db) = storage::reader(dir)? else {
        return Ok(vec![]);
    };
    if recovery::has_staged(&db)? {
        // A live writer keeps its stage private. An exited writer has released the OS lease.
        match storage::lease(dir) {
            Ok(lease) => {
                let writer = storage::writer(&lease)?;
                recovery::recover_orphans(&writer)?;
                writer.execute_batch("COMMIT")?;
            }
            Err(AppError::Io { source, .. }) if storage::lease_busy(&source) => (),
            Err(err) => return Err(err),
        }
    }
    let interrupted = "history.id IN (SELECT value FROM json_each(?2))";
    let incomplete_undo = "history.id IN (SELECT value FROM json_each(?3))";
    // Outstanding reviews and incomplete undo recoveries survive turnover of the
    // ordinary timeline. Small callers asking only for the newest entry still get
    // exactly that.
    let sql = format!(
        "SELECT {},published,domain,{interrupted},{incomplete_undo} FROM history
         WHERE published IN (1,-3,-4,-5)
           AND (seq IN (SELECT seq FROM history WHERE published IN (1,-3,-4,-5) ORDER BY seq DESC LIMIT ?1)
                OR (?1=30 AND ({interrupted} OR {incomplete_undo}))) ORDER BY seq DESC",
        storage::COLUMNS
    );
    let mut stmt = db.prepare(&sql)?;
    let mut files = file_changes::reader(&db)?;
    let rows = stmt.query_map(
        params![
            limit.unwrap_or(30).min(30) as i64,
            config_head::review_ids(&db)?,
            undo::incomplete_journal_ids(&db)?
        ],
        |row| {
            let mut item = storage::summary(row)?;
            let published = row.get::<_, i64>(7)?;
            let available = published == 1 && private_image::available(&row.get::<_, String>(8)?);
            item.interrupted = row.get::<_, bool>(9)?.then_some(true);
            let incomplete_undo = row.get::<_, bool>(10)?;
            item.can_undo &= available && item.interrupted.is_none() && !incomplete_undo;
            if published == 1 {
                if let Some(files) = files.as_mut() {
                    item.file_changes = file_changes::list(files, &item)?;
                }
            }
            if matches!(published, -4 | -5) {
                item.summary = "旧版变更已隔离，不能直接撤销".to_owned();
                item.affected_paths.clear();
            }
            Ok(item)
        },
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(crate) fn provider_credential_is_pinned(id: &str) -> Result<bool, AppError> {
    as_user(|| credential_pinned_at(&storage::directory(), id))
}

fn credential_pinned_at(dir: &Path, id: &str) -> Result<bool, AppError> {
    let Some(db) = storage::reader(dir)? else {
        return Ok(false);
    };
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM history h,json_each(h.domain,'$.credentialPins') p
            WHERE h.undone IS NULL AND p.value IN (?1,?2))",
        params![id, digest(Some(id.as_bytes()))],
        |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests;
