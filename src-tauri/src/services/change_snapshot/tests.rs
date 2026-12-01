use super::*;
use std::{cell::Cell, fs};

struct NoDomain;
impl SnapshotDomain for NoDomain {
    fn preflight(&self, _: &Value, _: bool) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn restore(&self, _: &Value, _: &Value) -> Result<(), AppError> {
        Ok(())
    }
    fn compensate(&self, _: &Value, _: &Value) -> Result<(), AppError> {
        Ok(())
    }
}

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    #[cfg(target_os = "windows")]
    crate::windows_runtime::initialize_windows_user_context().expect("frozen shell user");
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let history = root.join("history");
    (temp, root, history)
}
fn draft(history: &Path, paths: Vec<PathBuf>) -> SnapshotDraft {
    SnapshotDraft::capture_at(history.into(), "save", "Saved", vec!["Codex".into()], paths).unwrap()
}
fn save(history: &Path, files: &[(PathBuf, &[u8])]) -> ChangeSnapshotSummary {
    let draft = draft(history, files.iter().map(|(p, _)| p.clone()).collect());
    let mut expected = vec![];
    for (path, bytes) in files {
        fs::write(path, bytes).unwrap();
        expected.push((path.clone(), digest(Some(bytes))));
    }
    draft
        .commit_expected(Value::Null, &expected)
        .unwrap()
        .unwrap()
}

#[test]
fn exact_bytes_first_creation_deletion_and_private_metadata() {
    let (_temp, root, history) = fixture();
    let existing = root.join("existing");
    let new = root.join("new");
    let deleted = root.join("deleted");
    fs::write(&existing, [0, 1, 255]).unwrap();
    fs::write(&deleted, b"removed secret").unwrap();
    let mut draft = draft(
        &history,
        vec![existing.clone(), new.clone(), deleted.clone()],
    );
    draft
        .stage_domain(&serde_json::json!({"secret":"hidden"}))
        .unwrap();
    assert!(list_at(&history, None).unwrap().is_empty());
    fs::write(&existing, b"token secret").unwrap();
    fs::write(&new, b"created").unwrap();
    fs::remove_file(&deleted).unwrap();
    let expected = vec![
        (existing.clone(), digest(Some(b"token secret"))),
        (new.clone(), digest(Some(b"created"))),
        (deleted.clone(), None),
    ];
    let summary = draft
        .commit_expected(Value::Null, &expected)
        .unwrap()
        .unwrap();
    let json = serde_json::to_value(&summary).unwrap();
    assert_eq!(json.as_object().unwrap().len(), 8);
    assert!(!json.to_string().contains("secret"));
    assert_eq!(json["affectedPaths"].as_array().unwrap().len(), 3);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&history).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(history.join("history.sqlite3"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let undone = undo::undo_at(&history, &summary.snapshot_id, false, &NoDomain).unwrap();
    assert_eq!(undone.status, "undone");
    assert!(undone.snapshot.undone_at.is_some());
    assert_eq!(fs::read(&existing).unwrap(), [0, 1, 255]);
    assert!(!new.exists());
    assert_eq!(fs::read(&deleted).unwrap(), b"removed secret");
    fs::write(&existing, b"after undo").unwrap();
    assert_eq!(
        undo::undo_at(&history, &summary.snapshot_id, true, &NoDomain)
            .unwrap()
            .status,
        "already_undone"
    );
    assert_eq!(fs::read(&existing).unwrap(), b"after undo");
}

#[test]
fn all_conflicts_precede_any_writes_and_force_uses_current_preimages() {
    let (_temp, root, history) = fixture();
    let a = root.join("a");
    let b = root.join("b");
    let c = root.join("c");
    let snapshot = save(
        &history,
        &[
            (a.clone(), b"first"),
            (b.clone(), b"second"),
            (c.clone(), b"third"),
        ],
    );
    fs::write(&b, b"manual").unwrap();
    fs::remove_file(&c).unwrap();
    let blocked = undo::undo_at(&history, &snapshot.snapshot_id, false, &NoDomain).unwrap();
    assert_eq!(blocked.status, "conflict");
    assert_eq!(blocked.conflict_paths.len(), 2);
    assert_eq!(fs::read(&a).unwrap(), b"first");
    assert_eq!(fs::read(&b).unwrap(), b"manual");
    assert!(list_at(&history, None).unwrap()[0].can_undo);
    undo::undo_at(&history, &snapshot.snapshot_id, true, &NoDomain).unwrap();
    assert!(!a.exists() && !b.exists() && !c.exists());
}

struct FailSecond(Cell<usize>);
impl SnapshotDomain for FailSecond {
    fn preflight(&self, _: &Value, _: bool) -> Result<Value, AppError> {
        unreachable!()
    }
    fn restore(&self, _: &Value, _: &Value) -> Result<(), AppError> {
        unreachable!()
    }
    fn compensate(&self, _: &Value, _: &Value) -> Result<(), AppError> {
        unreachable!()
    }
    fn restore_file(
        &self,
        path: &Path,
        bytes: Option<&[u8]>,
        expected: Option<&str>,
    ) -> Result<(), AppError> {
        self.0.set(self.0.get() + 1);
        if self.0.get() == 2 {
            return Err(error("fixture_failure"));
        }
        undo::restore_file(path, bytes, expected)
    }
}

#[test]
fn mid_restore_failure_compensates_and_remains_retryable() {
    let (_temp, root, history) = fixture();
    let a = root.join("a");
    let b = root.join("b");
    let snapshot = save(&history, &[(a.clone(), b"first"), (b.clone(), b"second")]);
    fs::write(&a, b"manual").unwrap();
    assert!(undo::undo_at(
        &history,
        &snapshot.snapshot_id,
        true,
        &FailSecond(Cell::new(0))
    )
    .is_err());
    assert_eq!(fs::read(&a).unwrap(), b"manual");
    assert_eq!(fs::read(&b).unwrap(), b"second");
    assert!(list_at(&history, None).unwrap()[0].can_undo);
}

#[test]
fn timeline_limits_retention_and_skips_noops() {
    let (_temp, root, history) = fixture();
    let p = root.join("model");
    assert!(draft(&history, vec![p.clone()])
        .commit(Value::Null)
        .unwrap()
        .is_none());
    let mut ids = vec![];
    for i in 0..32u8 {
        ids.push(save(&history, &[(p.clone(), &[i])]).snapshot_id);
    }
    let all = list_at(&history, None).unwrap();
    assert_eq!(all.len(), 30);
    assert_eq!(all[0].snapshot_id, ids[31]);
    assert_eq!(all[29].snapshot_id, ids[2]);
    assert_eq!(list_at(&history, Some(1)).unwrap().len(), 1);
    assert!(undo::undo_at(&history, &ids[0], true, &NoDomain).is_err());
    assert!(undo::undo_at(&history, "../../foreign", true, &NoDomain).is_err());
    assert_eq!(fs::read(p).unwrap(), [31]);
}

#[cfg(target_os = "macos")]
#[test]
fn linked_source_and_linked_store_are_rejected_even_when_forced() {
    use std::os::unix::fs::symlink;
    let (_temp, root, history) = fixture();
    let p = root.join("model");
    let other = root.join("outside");
    let snap = save(&history, &[(p.clone(), b"published")]);
    fs::write(&other, b"external").unwrap();
    fs::remove_file(&p).unwrap();
    symlink(&other, &p).unwrap();
    assert_eq!(
        undo::undo_at(&history, &snap.snapshot_id, false, &NoDomain)
            .unwrap()
            .conflict_paths,
        vec![config::display_user_path(&p)]
    );
    assert!(undo::undo_at(&history, &snap.snapshot_id, true, &NoDomain).is_err());
    assert!(SnapshotDraft::capture_at(history.clone(), "save", "s", vec![], vec![p]).is_err());
    assert_eq!(fs::read(&other).unwrap(), b"external");
    fs::remove_file(history.join("history.sqlite3")).unwrap();
    symlink(&other, history.join("history.sqlite3")).unwrap();
    assert!(list_at(&history, None).is_err());
    assert_eq!(fs::read(other).unwrap(), b"external");
}

#[test]
fn pending_lease_excludes_other_writers_and_scavenges_after_crash() {
    let (_temp, _, dir) = fixture();
    let mut pending = draft(&dir, vec![]);
    let domain = serde_json::json!({"credentialPins":["private-ref"]});
    pending.stage_domain(&domain).unwrap();
    assert!(credential_pinned_at(&dir, "private-ref").unwrap());
    assert!(SnapshotDraft::capture_at(dir.clone(), "second", "second", vec![], vec![]).is_err());
    assert!(list_at(&dir, None).unwrap().is_empty());
    // Simulate an abrupt exit: leave the persisted row and release only the native handle.
    pending.pending = false;
    drop(pending);
    let draft = draft(&dir, vec![]);
    assert!(!credential_pinned_at(&dir, "private-ref").unwrap());
    let record = draft.commit(domain).unwrap().unwrap();
    assert!(credential_pinned_at(&dir, "private-ref").unwrap());
    undo::undo_at(&dir, &record.snapshot_id, false, &NoDomain).unwrap();
    assert!(!credential_pinned_at(&dir, "private-ref").unwrap());
}

#[test]
fn previous_native_receipt_cannot_claim_a_new_external_edit() {
    let (_temp, root, dir) = fixture();
    let p = root.join("config");
    fs::write(&p, b"old").unwrap();
    config::atomic_write(&p, b"historical").unwrap();
    fs::write(&p, b"old").unwrap();
    let draft = draft(&dir, vec![p.clone()]);
    fs::write(&p, b"historical").unwrap();
    assert!(matches!(
        draft.commit(Value::Null),
        Err(AppError::Conflict(_))
    ));
    assert_eq!(fs::read(&p).unwrap(), b"historical");
    assert!(list_at(&dir, None).unwrap().is_empty());
}

#[test]
fn existing_foreign_database_is_never_adopted() {
    let (_temp, _, dir) = fixture();
    let _lease = storage::lease(&dir).unwrap();
    let path = dir.join("history.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("CREATE TABLE foreign_value(id TEXT)", [])
        .unwrap();
    drop(db);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let before = fs::read(&path).unwrap();
    assert!(storage::writer(&_lease).is_err());
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn failed_publication_preserves_external_edits_and_one_private_recovery_stage() {
    let (_temp, root, dir) = fixture();
    let path = root.join("model");
    fs::write(&path, b"baseline").unwrap();
    let draft = draft(&dir, vec![path.clone()]);
    fs::write(&path, b"external").unwrap();
    assert!(draft
        .commit_expected(Value::Null, &[(path.clone(), digest(Some(b"ours")))])
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external");
    assert!(list_at(&dir, None).unwrap().is_empty());
    let db = storage::reader(&dir).unwrap().unwrap();
    let bytes: Vec<u8> = db
        .query_row(
            "SELECT preimage FROM files JOIN history USING(id) WHERE published=-1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bytes, b"baseline");
}

#[test]
fn failed_domain_readback_compensates_domain_and_files() {
    struct Domain(Cell<bool>);
    impl SnapshotDomain for Domain {
        fn preflight(&self, _: &Value, _: bool) -> Result<Value, AppError> {
            Ok(Value::Bool(self.0.get()))
        }
        fn restore(&self, _: &Value, _: &Value) -> Result<(), AppError> {
            self.0.set(false);
            Err(error("domain_readback_failed"))
        }
        fn compensate(&self, _: &Value, current: &Value) -> Result<(), AppError> {
            self.0.set(current.as_bool().unwrap());
            Ok(())
        }
    }
    let (_temp, root, dir) = fixture();
    let path = root.join("config");
    let draft = draft(&dir, vec![path.clone()]);
    fs::write(&path, b"saved").unwrap();
    let saved = draft
        .commit_expected(
            serde_json::json!({"kind":"test"}),
            &[(path.clone(), digest(Some(b"saved")))],
        )
        .unwrap()
        .unwrap();
    let domain = Domain(Cell::new(true));
    assert!(undo::undo_at(&dir, &saved.snapshot_id, false, &domain).is_err());
    assert!(domain.0.get());
    assert_eq!(fs::read(path).unwrap(), b"saved");
    assert!(list_at(&dir, None).unwrap()[0].can_undo);
}

#[cfg(target_os = "macos")]
#[test]
fn inherited_duplicate_descriptor_does_not_extend_the_finished_writer_lease() {
    let (_temp, _, dir) = fixture();
    let first = draft(&dir, vec![]);
    // fork inherits the same open file description until the child execs.
    let _inherited = first._lease.duplicate_for_test().unwrap();
    drop(first);
    let _next = draft(&dir, vec![]);
}

#[test]
fn empty_private_ledger_recovers_after_interrupted_first_creation() {
    let (_temp, root, dir) = fixture();
    let lease = storage::lease(&dir).unwrap();
    let ledger = dir.join("history.sqlite3");
    let mut open = fs::OpenOptions::new();
    open.create_new(true).write(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    drop(open.open(&ledger).unwrap());
    drop(lease);
    assert!(list_at(&dir, None).unwrap().is_empty());
    assert_eq!(fs::metadata(&ledger).unwrap().len(), 0);
    let p = root.join("config");
    let saved = save(&dir, &[(p, b"first save")]);
    assert_eq!(
        list_at(&dir, None).unwrap()[0].snapshot_id,
        saved.snapshot_id
    );
}
