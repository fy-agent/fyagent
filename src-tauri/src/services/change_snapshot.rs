//! Device-local history. Only native writers construct a draft or supply paths.
//! Renderer authority for an undo consists solely of a published snapshot UUID.
use crate::{config, error::AppError};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use zeroize::Zeroizing;

mod storage;
mod undo;
pub(crate) use undo::{undo, SnapshotDomain, UndoChangeSnapshotResult};

static TRANSACTION: Mutex<()> = Mutex::new(());
pub(crate) fn transaction_lock() -> Result<MutexGuard<'static, ()>, AppError> {
    TRANSACTION
        .lock()
        .map_err(|_| error("snapshot_lock_unavailable"))
}

fn as_user<R>(operation: impl FnOnce() -> Result<R, AppError>) -> Result<R, AppError> {
    #[cfg(target_os = "windows")]
    {
        crate::windows_runtime::with_snapshot_user(operation)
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
    pub can_undo: bool,
    pub undone_at: Option<String>,
}

pub(crate) struct SnapshotDraft {
    info: ChangeSnapshotSummary,
    before: BTreeMap<PathBuf, Zeroizing<Option<Vec<u8>>>>,
    pending: bool,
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
            let info = ChangeSnapshotSummary {
                snapshot_id: uuid::Uuid::new_v4().to_string(),
                created_at: now(),
                action_type: action_type.into(),
                summary: summary.into(),
                apps,
                affected_paths: vec![],
                can_undo: true,
                undone_at: None,
            };
            let mut before = BTreeMap::new();
            let lease = storage::lease(&directory)?;
            let db = storage::writer(&lease)?;
            db.execute("DELETE FROM history WHERE published=0", [])?;
            db.execute("INSERT INTO history(id,created,action,title,apps,paths,domain) VALUES(?,?,?,?,?,'[]','null')",params![info.snapshot_id,info.created_at,info.action_type,info.summary,serde_json::json!(info.apps).to_string()])?;
            for path in paths.into_iter().collect::<BTreeSet<_>>() {
                if path.starts_with(&directory) {
                    return Err(error("snapshot_recursive_target"));
                }
                let name = path
                    .to_str()
                    .ok_or_else(|| error("snapshot_path_encoding"))?;
                let bytes = Zeroizing::new(config::read_user_file(&path)?);
                db.execute(
                    "INSERT INTO files(id,path,preimage) VALUES(?,?,?)",
                    params![info.snapshot_id, name, bytes.as_deref()],
                )?;
                before.insert(path, bytes);
            }
            db.execute_batch("COMMIT")?;
            Ok(Self {
                info,
                before,
                pending: true,
                _lease: lease,
            })
        })
    }

    pub(crate) fn add_affected_paths(&mut self, paths: &[PathBuf]) {
        self.info
            .affected_paths
            .extend(paths.iter().map(|p| config::display_user_path(p)));
    }
    pub(crate) fn preimage_hash(&self, path: &Path) -> Option<Option<String>> {
        self.before.get(path).map(|image| digest(image.as_deref()))
    }

    pub(crate) fn stage_domain(&mut self, before: &Value) -> Result<(), AppError> {
        as_user(|| {
            let db = storage::writer(&self._lease)?;
            db.execute(
                "UPDATE history SET domain=? WHERE id=? AND published=0",
                params![before.to_string(), self.info.snapshot_id],
            )?;
            db.execute_batch("COMMIT")?;
            Ok(())
        })
    }

    pub(crate) fn commit(self, domain: Value) -> Result<Option<ChangeSnapshotSummary>, AppError> {
        self.commit_expected(domain, &[])
    }

    pub(crate) fn commit_expected(
        mut self,
        domain: Value,
        expected: &[(PathBuf, Option<String>)],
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
                let updated = db.execute(
                    "UPDATE history SET published=1,domain=?,paths=? WHERE id=? AND published=0",
                    params![domain.to_string(), affected, self.info.snapshot_id],
                )?;
                if updated != 1 {
                    return Err(error("snapshot_stage_missing"));
                }
                db.execute("DELETE FROM history WHERE published=1 AND seq NOT IN (SELECT seq FROM history WHERE published=1 ORDER BY seq DESC LIMIT 30)",[])?;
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
                self.restore_owned(&written)?;
            }
            result
        })
    }

    pub(crate) fn rollback_expected(
        mut self,
        expected: &[(PathBuf, Option<String>)],
    ) -> Result<(), AppError> {
        as_user(|| self.restore_owned(&expected.iter().cloned().collect()))
    }

    fn restore_owned(
        &mut self,
        written: &BTreeMap<PathBuf, Option<String>>,
    ) -> Result<(), AppError> {
        let mut failed = false;
        for (path, hash) in written.iter().rev() {
            let before = self
                .before
                .get(path)
                .ok_or_else(|| error("snapshot_unplanned_target"))?;
            if undo::restore_file(path, before.as_deref(), hash.as_deref()).is_err() {
                failed = true
            }
        }
        if failed {
            // Keep one private, unpublished preimage for local recovery when a
            // CAS refuses a later writer. Never advertise it as a safe undo.
            self.pending = false;
            let db = storage::writer(&self._lease)?;
            db.execute("DELETE FROM history WHERE published=-1", [])?;
            for (path, hash) in written {
                db.execute(
                    "UPDATE files SET posthash=? WHERE id=? AND path=?",
                    params![hash, self.info.snapshot_id, path.to_str()],
                )?;
            }
            db.execute(
                "UPDATE history SET published=-1 WHERE id=? AND published=0",
                [&self.info.snapshot_id],
            )?;
            db.execute_batch("COMMIT")?;
            return Err(error("snapshot_compensation_incomplete"));
        }
        Ok(())
    }
}

impl Drop for SnapshotDraft {
    fn drop(&mut self) {
        if self.pending {
            let _ = as_user(|| {
                let db = storage::writer(&self._lease)?;
                db.execute(
                    "DELETE FROM history WHERE id=? AND published=0",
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
    let sql = format!(
        "SELECT {} FROM history WHERE published=1 ORDER BY seq DESC LIMIT ?",
        storage::COLUMNS
    );
    let mut stmt = db.prepare(&sql)?;
    let rows = stmt.query_map([limit.unwrap_or(30).min(30) as i64], storage::summary)?;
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
            WHERE h.undone IS NULL AND p.value=?)",
        [id],
        |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests;
