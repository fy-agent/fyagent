use super::*;
use std::{cell::Cell, fs};

struct NoDomain;
impl SnapshotDomain for NoDomain {
    fn preflight(&self, _: &Value, _: &[String]) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn restore(&self, _: &Value, _: &Value) -> Result<(), AppError> {
        Ok(())
    }
    fn compensate(&self, _: &Value, _: &Value) -> Result<(), AppError> {
        Ok(())
    }
}

// Temporary roots and displayed paths depend on process-wide environment variables.
// These tests can run together while serial home/temp overrides are excluded.
pub(super) fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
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
#[serial_test::parallel]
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
    let undone = undo::undo_at(&history, &summary.snapshot_id, false, None, &NoDomain).unwrap();
    assert_eq!(undone.status, "undone");
    assert!(undone.snapshot.undone_at.is_some());
    assert_eq!(fs::read(&existing).unwrap(), [0, 1, 255]);
    assert!(!new.exists());
    assert_eq!(fs::read(&deleted).unwrap(), b"removed secret");
    fs::write(&existing, b"after undo").unwrap();
    assert_eq!(
        undo::undo_at(&history, &summary.snapshot_id, true, None, &NoDomain)
            .unwrap()
            .status,
        "already_undone"
    );
    assert_eq!(fs::read(&existing).unwrap(), b"after undo");
}

#[test]
#[serial_test::parallel]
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
    let blocked = undo::undo_at(&history, &snapshot.snapshot_id, false, None, &NoDomain).unwrap();
    assert_eq!(blocked.status, "conflict");
    assert_eq!(blocked.conflict_paths.len(), 2);
    assert_eq!(fs::read(&a).unwrap(), b"first");
    assert_eq!(fs::read(&b).unwrap(), b"manual");
    assert!(list_at(&history, None).unwrap()[0].can_undo);
    undo::undo_at(&history, &snapshot.snapshot_id, true, None, &NoDomain).unwrap();
    assert!(!a.exists() && !b.exists() && !c.exists());
}

#[test]
#[serial_test::parallel]
fn confirmation_rechecks_all_paths_for_explicit_and_legacy_callers() {
    for explicit in [true, false] {
        let (_temp, root, history) = fixture();
        let a = root.join("a");
        let b = root.join("b");
        let snapshot = save(&history, &[(a.clone(), b"first"), (b.clone(), b"second")]);
        let id = &snapshot.snapshot_id;
        let ledger = history.join("history.sqlite3");
        let original_history = fs::read(&ledger).unwrap();
        fs::write(&a, b"external A").unwrap();
        let first = undo::undo_at(&history, id, false, None, &NoDomain).unwrap();
        assert_eq!(first.conflict_paths, [config::display_user_path(&a)]);

        fs::write(&b, b"external B").unwrap();
        let second = undo::undo_at(
            &history,
            id,
            true,
            explicit.then_some(first.conflict_paths.as_slice()),
            &NoDomain,
        )
        .unwrap();
        assert_eq!(second.status, "conflict");
        assert_eq!(
            second.conflict_paths,
            [config::display_user_path(&a), config::display_user_path(&b)]
        );
        assert_eq!(fs::read(&a).unwrap(), b"external A");
        assert_eq!(fs::read(&b).unwrap(), b"external B");
        assert_eq!(fs::read(&ledger).unwrap(), original_history);

        let result = undo::undo_at(
            &history,
            id,
            true,
            explicit.then_some(second.conflict_paths.as_slice()),
            &NoDomain,
        )
        .unwrap();
        assert_eq!(result.status, "undone");
        assert!(!a.exists() && !b.exists());
    }
}

#[test]
#[serial_test::parallel]
fn legacy_force_without_a_preview_and_ambiguous_prompts_cannot_authorize_new_paths() {
    let (_temp, root, history) = fixture();
    let a = root.join("a");
    let b = root.join("b");
    let snapshot = save(&history, &[(a.clone(), b"first"), (b.clone(), b"second")]);
    let id = &snapshot.snapshot_id;
    fs::write(&a, b"external A").unwrap();
    let first = undo::undo_at(&history, id, true, None, &NoDomain).unwrap();
    assert_eq!(first.conflict_paths, [config::display_user_path(&a)]);
    fs::write(&b, b"external B").unwrap();
    let other = undo::undo_at(&history, id, false, None, &NoDomain).unwrap();
    let retry = undo::undo_at(&history, id, true, None, &NoDomain).unwrap();
    assert_eq!(retry.status, "conflict");
    assert_eq!(retry.conflict_paths, other.conflict_paths);
    assert_eq!(fs::read(b).unwrap(), b"external B");
}

struct FailSecond(Cell<usize>);
impl SnapshotDomain for FailSecond {
    fn preflight(&self, _: &Value, _: &[String]) -> Result<Value, AppError> {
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
#[serial_test::parallel]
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
        Some(&[config::display_user_path(&a)]),
        &FailSecond(Cell::new(0))
    )
    .is_err());
    assert_eq!(fs::read(&a).unwrap(), b"manual");
    assert_eq!(fs::read(&b).unwrap(), b"second");
    assert!(list_at(&history, None).unwrap()[0].can_undo);
}

#[test]
#[serial_test::parallel]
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
    assert!(undo::undo_at(&history, &ids[0], true, None, &NoDomain).is_err());
    assert!(undo::undo_at(&history, "../../foreign", true, None, &NoDomain).is_err());
    assert_eq!(fs::read(p).unwrap(), [31]);
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::parallel]
fn linked_source_and_linked_store_are_rejected_even_when_forced() {
    use std::os::unix::fs::symlink;
    let (_temp, root, history) = fixture();
    let p = root.join("model");
    let other = root.join("outside");
    let snap = save(&history, &[(p.clone(), b"published")]);
    fs::write(&other, b"external").unwrap();
    fs::remove_file(&p).unwrap();
    symlink(&other, &p).unwrap();
    assert!(matches!(
        undo::undo_at(&history, &snap.snapshot_id, false, None, &NoDomain),
        Err(AppError::Config(code)) if code == "snapshot_target_unrestorable"
    ));
    assert!(matches!(
        undo::undo_at(&history, &snap.snapshot_id, true, None, &NoDomain),
        Err(AppError::Config(code)) if code == "snapshot_target_unrestorable"
    ));
    assert!(SnapshotDraft::capture_at(history.clone(), "save", "s", vec![], vec![p]).is_err());
    assert_eq!(fs::read(&other).unwrap(), b"external");
    fs::remove_file(history.join("history.sqlite3")).unwrap();
    symlink(&other, history.join("history.sqlite3")).unwrap();
    assert!(list_at(&history, None).is_err());
    assert_eq!(fs::read(other).unwrap(), b"external");
}

#[test]
#[serial_test::parallel]
fn pending_lease_excludes_other_writers_and_retains_unresolved_pins_after_crash() {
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
    let next = draft(&dir, vec![]);
    let retained = list_at(&dir, None).unwrap();
    assert_eq!(retained.len(), 1);
    assert!(!retained[0].can_undo);
    assert!(retained[0].undone_at.is_none());
    let record = next
        .commit(serde_json::json!({"credentialPins":["other-ref"]}))
        .unwrap()
        .unwrap();
    undo::undo_at(&dir, &record.snapshot_id, false, None, &NoDomain).unwrap();
    assert!(credential_pinned_at(&dir, "private-ref").unwrap());
    assert!(!credential_pinned_at(&dir, "other-ref").unwrap());
}

#[test]
#[serial_test::parallel]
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
#[serial_test::parallel]
fn existing_foreign_database_is_never_adopted() {
    let (_temp, _, dir) = fixture();
    as_user(|| {
        let lease = storage::lease(&dir)?;
        let path = dir.join("history.sqlite3");
        let db = rusqlite::Connection::open(&path)?;
        db.execute("CREATE TABLE foreign_value(id TEXT)", [])?;
        drop(db);
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let before = fs::read(&path).unwrap();
        assert!(matches!(storage::writer(&lease), Err(AppError::Config(code)) if code == "snapshot_unrecognized_store"));
        assert_eq!(fs::read(path).unwrap(), before);
        Ok(())
    })
    .unwrap();
}

#[test]
#[serial_test::parallel]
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
    let (id, bytes): (String, Vec<u8>) = db
        .query_row(
            "SELECT id,preimage FROM files JOIN history USING(id) WHERE published=-1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_ne!(bytes, b"baseline");
    let cipher = private_image::Cipher::load(&db).unwrap();
    assert_eq!(
        cipher
            .open_file(&id, path.to_str().unwrap(), &bytes)
            .unwrap()
            .as_deref(),
        Some(b"baseline".as_slice())
    );
}

#[test]
#[serial_test::parallel]
fn failed_domain_readback_compensates_domain_and_files() {
    struct Domain(Cell<bool>);
    impl SnapshotDomain for Domain {
        fn preflight(&self, _: &Value, _: &[String]) -> Result<Value, AppError> {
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
    assert!(undo::undo_at(&dir, &saved.snapshot_id, false, None, &domain).is_err());
    assert!(domain.0.get());
    assert_eq!(fs::read(path).unwrap(), b"saved");
    assert!(list_at(&dir, None).unwrap()[0].can_undo);
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::parallel]
fn inherited_duplicate_descriptor_does_not_extend_the_finished_writer_lease() {
    let (_temp, _, dir) = fixture();
    let first = draft(&dir, vec![]);
    // fork inherits the same open file description until the child execs.
    let _inherited = first._lease.duplicate_for_test().unwrap();
    drop(first);
    let _next = draft(&dir, vec![]);
}

#[test]
#[serial_test::parallel]
fn empty_private_ledger_recovers_after_interrupted_first_creation() {
    let (_temp, root, dir) = fixture();
    let ledger = dir.join("history.sqlite3");
    as_user(|| {
        let _lease = storage::lease(&dir)?;
        let mut open = fs::OpenOptions::new();
        open.create_new(true).write(true);
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        open.open(&ledger).map_err(|e| AppError::io(&ledger, e))?;
        Ok(())
    })
    .unwrap();
    assert!(list_at(&dir, None).unwrap().is_empty());
    assert_eq!(fs::metadata(&ledger).unwrap().len(), 0);
    let p = root.join("config");
    let saved = save(&dir, &[(p, b"first save")]);
    assert_eq!(
        list_at(&dir, None).unwrap()[0].snapshot_id,
        saved.snapshot_id
    );
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::parallel]
fn recovery_list_surfaces_insecure_lease_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let (_temp, _, ledger) = fixture();
    let mut draft =
        SnapshotDraft::capture_at(ledger.clone(), "save", "保存配置", vec![], vec![]).unwrap();
    draft.stage_recovery(&Value::Null).unwrap();
    draft.preserve_staged();
    drop(draft);
    std::fs::set_permissions(
        ledger.join("writer.lock"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(
        matches!(list_at(&ledger,None), Err(AppError::Config(code)) if code=="snapshot_store_permissions")
    );
}

#[test]
#[serial_test::parallel]
fn reader_recovers_hot_rollback_journal_for_list_and_undo() {
    use rusqlite::{Connection, ErrorCode, OpenFlags};

    let (_temp, root, history) = fixture();
    let file = root.join("config");
    fs::write(&file, b"original").unwrap();
    let saved = save(&history, &[(file.clone(), b"updated")]);
    let db_path = history.join("history.sqlite3");
    let journal_path = history.join("history.sqlite3-journal");

    let stage_hot_journal = || {
        as_user(|| {
            let conn = Connection::open(&db_path)?;
            conn.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA cache_size=1; BEGIN IMMEDIATE;")?;
            let payload = vec![b'x'; 128 * 1024];
            conn.execute(
                "INSERT INTO history(id,created,action,title,apps,paths,domain,published)
                 VALUES('uncommitted-crash','2026-01-01T00:00:00.000Z','save','crashed','[]','[]','null',1)",
                [],
            )?;
            conn.execute(
                "INSERT INTO files(id,path,preimage) VALUES('uncommitted-crash',?,?)",
                params![file.to_string_lossy().as_ref(), payload],
            )?;
            let dirty_db = fs::read(&db_path).map_err(|e| AppError::io(&db_path, e))?;
            let hot_journal =
                fs::read(&journal_path).map_err(|e| AppError::io(&journal_path, e))?;
            assert!(
                hot_journal.len() >= 512,
                "expected spilled hot rollback journal"
            );
            drop(conn);
            fs::write(&db_path, &dirty_db).map_err(|e| AppError::io(&db_path, e))?;
            fs::write(&journal_path, &hot_journal).map_err(|e| AppError::io(&journal_path, e))?;
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&journal_path, fs::Permissions::from_mode(0o600))
                    .map_err(|e| AppError::io(&journal_path, e))?;
            }
            Ok(())
        })
        .unwrap();

        let ro = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .unwrap();
        let err = ro
            .pragma_query_value(None, "application_id", |r| r.get::<_, i32>(0))
            .unwrap_err();
        assert!(
            matches!(
                err,
                rusqlite::Error::SqliteFailure(ffi_err, _)
                    if matches!(ffi_err.code, ErrorCode::ReadOnly | ErrorCode::CannotOpen)
            ),
            "expected SQLite read-only hot-journal error, got {err:?}"
        );
    };

    stage_hot_journal();
    let entries = as_user(|| list_at(&history, None)).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].snapshot_id, saved.snapshot_id);
    assert!(!journal_path.exists());

    stage_hot_journal();
    let undone =
        as_user(|| undo::undo_at(&history, &saved.snapshot_id, false, None, &NoDomain)).unwrap();
    assert_eq!(undone.status, "undone");
    assert_eq!(fs::read(&file).unwrap(), b"original");
    assert!(!journal_path.exists());
}

#[test]
#[serial_test::parallel]
fn snapshot_v2_hides_secret_preimages_and_disallows_rotating_authorization() {
    let (_temp, root, history) = fixture();
    let path = root.join("auth.json");
    let secret = "SYNTHETIC-ROTATING-CREDENTIAL";
    fs::write(
        &path,
        format!(r#"{{"tokens":{{"refresh_token":"{secret}"}}}}"#),
    )
    .unwrap();
    let entry = save(&history, &[(path.clone(), br#"{"changed":true}"#)]);
    let db = fs::read(history.join("history.sqlite3")).unwrap();
    assert!(
        !db.windows(secret.len()).any(|v| v == secret.as_bytes()),
        "raw authorization in history database"
    );
    assert!(!entry.can_undo);
    assert!(!list_at(&history, None).unwrap()[0].can_undo);
    assert!(undo::undo_at(&history, &entry.snapshot_id, true, None, &NoDomain).is_err());
    assert_eq!(fs::read(path).unwrap(), br#"{"changed":true}"#);
}

#[test]
#[serial_test::parallel]
fn snapshot_v2_keeps_exact_non_rotating_configuration_private_on_disk() {
    let (_temp, root, history) = fixture();
    let path = root.join("config.json");
    let secret = "SYNTHETIC-TEST-API-KEY";
    let original = format!(r#"{{ "options": {{ "apiKey": "{secret}" }}, "user": true }}"#);
    fs::write(&path, &original).unwrap();
    let entry = save(&history, &[(path.clone(), br#"{"changed":true}"#)]);
    assert!(entry.can_undo);
    let db = fs::read(history.join("history.sqlite3")).unwrap();
    assert!(
        !db.windows(secret.len()).any(|v| v == secret.as_bytes()),
        "raw API key in history database"
    );
    assert_eq!(
        undo::undo_at(&history, &entry.snapshot_id, false, None, &NoDomain)
            .unwrap()
            .status,
        "undone"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), original);
}

#[test]
#[serial_test::parallel]
fn legacy_raw_preimage_cannot_be_restored_even_by_forced_undo() {
    let (_temp, root, history) = fixture();
    let path = root.join("config.json");
    let entry = save(&history, &[(path.clone(), b"written")]);
    let lease = storage::lease(&history).unwrap();
    let db = storage::writer(&lease).unwrap();
    db.execute(
        "UPDATE history SET domain='null' WHERE id=?",
        [&entry.snapshot_id],
    )
    .unwrap();
    db.execute(
        "UPDATE files SET preimage=? WHERE id=?",
        params![b"legacy raw".as_slice(), entry.snapshot_id],
    )
    .unwrap();
    db.execute_batch("COMMIT").unwrap();
    drop(db);
    drop(lease);
    assert!(!list_at(&history, None).unwrap()[0].can_undo);
    assert!(undo::undo_at(&history, &entry.snapshot_id, true, None, &NoDomain).is_err());
    assert_eq!(fs::read(path).unwrap(), b"written");
}

#[test]
#[serial_test::parallel]
fn snapshot_v2_binds_file_identity_and_rejects_swapped_envelopes() {
    let (_temp, root, history) = fixture();
    let a = root.join("first.json");
    let b = root.join("second.json");
    fs::write(&a, b"original a").unwrap();
    fs::write(&b, b"original b").unwrap();
    let entry = save(
        &history,
        &[(a.clone(), b"after a"), (b.clone(), b"after b")],
    );
    let lease = storage::lease(&history).unwrap();
    let db = storage::writer(&lease).unwrap();
    db.execute("UPDATE files SET preimage=(SELECT preimage FROM files WHERE id=?1 AND path=?2) WHERE id=?1 AND path=?3",
        params![entry.snapshot_id,b.to_str(),a.to_str()]).unwrap();
    db.execute_batch("COMMIT").unwrap();
    drop(db);
    drop(lease);
    assert!(undo::undo_at(&history, &entry.snapshot_id, true, None, &NoDomain).is_err());
    assert_eq!(fs::read(a).unwrap(), b"after a");
    assert_eq!(fs::read(b).unwrap(), b"after b");
}

#[test]
#[serial_test::parallel]
fn snapshot_v2_credential_values_are_distinct_sealed_fields() {
    let (_temp, root, history) = fixture();
    let path = root.join("config.toml");
    let raw = b"model = 'test'\napi_key = 'private-synthetic-value'\n";
    fs::write(&path, raw).unwrap();
    let entry = save(&history, &[(path.clone(), b"next")]);
    let db = storage::reader(&history).unwrap().unwrap();
    let blob: Vec<u8> = db
        .query_row(
            "SELECT preimage FROM files WHERE id=?",
            [&entry.snapshot_id],
            |row| row.get(0),
        )
        .unwrap();
    let image: Value = serde_json::from_slice(&blob).unwrap();
    assert_eq!(image["snapshotVersion"], 2);
    assert_eq!(image["fields"][1]["kind"], "static_credential");
    assert!(!image.to_string().contains("private-synthetic-value"));
    drop(db);
    undo::undo_at(&history, &entry.snapshot_id, false, None, &NoDomain).unwrap();
    assert_eq!(fs::read(path).unwrap(), raw);
}

#[test]
#[serial_test::parallel]
fn snapshot_v2_excludes_authorization_from_domain_and_plaintext_from_disk() {
    let (_temp, _, history) = fixture();
    let secret = "synthetic-rotating-test-value";
    let domain = serde_json::json!({"kind":"provider","refreshToken":secret});
    let entry = draft(&history, vec![]).commit(domain).unwrap().unwrap();
    let db = storage::reader(&history).unwrap().unwrap();
    let encoded: String = db
        .query_row(
            "SELECT domain FROM history WHERE id=?",
            [&entry.snapshot_id],
            |row| row.get(0),
        )
        .unwrap();
    let image: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(image["state"], "authorization_excluded");
    assert_eq!(image["fields"].as_array().unwrap().len(), 0);
    assert!(!encoded.contains(secret));
    assert!(!entry.can_undo);
    assert!(private_image::rotating(
        br#"{"refre\u0073h_token":"synthetic"}"#
    ));
}

#[test]
#[serial_test::parallel]
fn snapshot_v2_missing_key_fails_closed_and_leaves_live_target_untouched() {
    let (_temp, root, history) = fixture();
    let path = root.join("config.json");
    fs::write(&path, b"baseline").unwrap();
    let entry = save(&history, &[(path.clone(), b"after")]);
    let lease = storage::lease(&history).unwrap();
    let db = storage::writer(&lease).unwrap();
    db.execute("UPDATE image_key SET handle='{}'", []).unwrap();
    db.execute_batch("COMMIT").unwrap();
    drop(db);
    drop(lease);
    assert!(undo::undo_at(&history, &entry.snapshot_id, false, None, &NoDomain).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"after");
    assert!(SnapshotDraft::capture_at(history, "save", "s", vec![], vec![path]).is_err());
}

#[test]
#[serial_test::serial]
fn cleanup_entrypoints_reject_unknown_tickets_without_deleting_anything() {
    let before: LegacyCleanupPreview = preview_legacy_cleanup().unwrap();
    let result: LegacyCleanupReceipt = confirm_legacy_cleanup("unissued-ticket").unwrap();
    assert_eq!(result.status, "stale");
    let after = preview_legacy_cleanup().unwrap();
    assert_eq!(before.legacy_snapshots, after.legacy_snapshots);
    assert_eq!(before.affected_files, after.affected_files);
}

#[test]
#[serial_test::serial]
fn crud508_library_changes_are_reversible_and_do_not_record_same_value_writes() {
    use crate::app_config::{AppType, McpServer};
    use crate::prompt::Prompt;
    use crate::services::{snapshot_domains::ManagedSnapshotDomain, McpService, PromptService};
    let (_temp, root, _) = fixture();
    let _guard = crate::config::TestHomeGuard::set(&root);
    let state = crate::store::AppState::new(std::sync::Arc::new(
        crate::database::Database::memory().unwrap(),
    ));
    let latest = || {
        list(Some(1))
            .unwrap()
            .first()
            .map(|v| v.snapshot_id.clone())
    };
    let start = latest();
    let server = McpServer {
        id: "mcp508".into(),
        name: "mcp508".into(),
        server: serde_json::json!({"command":"synthetic","env":{"TEST_SECRET":"PRIVATE-SENTINEL"}}),
        apps: Default::default(),
        description: None,
        homepage: None,
        docs: None,
        tags: vec![],
    };
    McpService::upsert_server(&state, server.clone()).unwrap();
    let mcp = latest();
    McpService::upsert_server(&state, server).unwrap();
    assert_eq!(latest(), mcp);
    let prompt = Prompt {
        id: "prompt508".into(),
        name: "synthetic".into(),
        content: "PRIVATE-SENTINEL".into(),
        description: None,
        enabled: false,
        created_at: Some(11),
        updated_at: Some(11),
    };
    PromptService::upsert_prompt(&state, AppType::Claude, "prompt508", prompt.clone()).unwrap();
    let prompt_id = latest();
    PromptService::upsert_prompt(&state, AppType::Claude, "prompt508", prompt).unwrap();
    assert_eq!(latest(), prompt_id);
    assert_ne!(mcp, start, "MCP create needs a new snapshot");
    assert_ne!(prompt_id, mcp, "Prompt create needs a new snapshot");
    for id in [prompt_id.unwrap(), mcp.unwrap()] {
        let result = undo(&id, false, None, &ManagedSnapshotDomain(&state)).unwrap();
        assert_eq!(result.status, "undone");
    }
    assert!(state.db.get_mcp_server("mcp508").unwrap().is_none());
    assert!(state.db.get_prompts("claude").unwrap().is_empty());
    let bytes = fs::read(storage::directory().join("history.sqlite3")).unwrap();
    assert!(!bytes
        .windows(b"PRIVATE-SENTINEL".len())
        .any(|s| s == b"PRIVATE-SENTINEL"));
}

#[test]
#[serial_test::parallel]
fn diff508_lists_verified_file_changes_without_reading_live_contents_or_exporting_values() {
    let (_temp, root, history) = fixture();
    let add = root.join("a.json");
    let edit = root.join("b.json");
    let remove = root.join("c.json");
    let same = root.join("d.json");
    fs::write(&edit, br#"{"apiKey":"synthetic-before"}"#).unwrap();
    fs::write(&remove, b"synthetic-removed").unwrap();
    fs::write(&same, b"same").unwrap();
    let pending = draft(
        &history,
        vec![edit.clone(), remove.clone(), same.clone(), add.clone()],
    );
    fs::write(&add, b"synthetic-added").unwrap();
    fs::write(&edit, b"synthetic-after").unwrap();
    fs::remove_file(&remove).unwrap();
    let changes = [
        (add.clone(), digest(Some(b"synthetic-added"))),
        (edit.clone(), digest(Some(b"synthetic-after"))),
        (remove.clone(), None),
        (same, digest(Some(b"same"))),
    ];
    pending
        .commit_expected(Value::Null, &changes)
        .unwrap()
        .unwrap();
    // The timeline describes a past commit even after a manual edit.
    fs::remove_file(&add).unwrap();
    fs::write(&remove, b"outside").unwrap();
    let listed = serde_json::to_value(list_at(&history, None).unwrap()).unwrap();
    assert!(!listed.to_string().contains("synthetic-"));
    assert_eq!(
        listed[0]["fileChanges"],
        serde_json::json!([
            {"path":config::display_user_path(&add),"kind":"created"},
            {"path":config::display_user_path(&edit),"kind":"updated"},
            {"path":config::display_user_path(&remove),"kind":"removed"}
        ])
    );
    assert_eq!(fs::read(&remove).unwrap(), b"outside");
    assert!(!add.exists());
}

#[test]
#[serial_test::parallel]
fn diff508_unfinished_stage_is_not_evidence_that_an_existing_file_changed() {
    let (_temp, root, history) = fixture();
    let file = root.join("unmodified.json");
    fs::write(&file, b"same").unwrap();
    let mut pending = draft(&history, vec![file.clone()]);
    pending.stage_recovery(&Value::Null).unwrap();
    pending.preserve_staged();
    drop(pending);
    let listed = serde_json::to_value(list_at(&history, None).unwrap()).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert!(listed[0].get("fileChanges").is_none());
    assert_eq!(fs::read(file).unwrap(), b"same");
}

#[test]
#[serial_test::parallel]
fn diff508_metadata_follows_retention_and_old_readers_need_no_schema_write() {
    let (_temp, root, history) = fixture();
    let saved = save(&history, &[(root.join("file"), b"new")]);
    let lease = storage::lease(&history).unwrap();
    let db = storage::writer(&lease).unwrap();
    let count = || {
        db.query_row("SELECT count(*) FROM snapshot_file_changes", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    assert_eq!(count(), 1);
    db.execute("DELETE FROM history WHERE id=?", [&saved.snapshot_id])
        .unwrap();
    assert_eq!(count(), 0);
    db.execute_batch("ROLLBACK; DROP TABLE snapshot_file_changes")
        .unwrap();
    drop(db);
    drop(lease);
    let listed = list_at(&history, None).unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].file_changes.is_empty());
    let db = storage::reader(&history).unwrap().unwrap();
    assert!(file_changes::reader(&db).unwrap().is_none());
}

#[test]
#[serial_test::parallel]
fn non_regular_directory_and_live_rotating_target_terminate_undo_without_conflict_loop() {
    let (_temp, root, history) = fixture();
    let dir_target = root.join("replaced-with-dir");
    fs::write(&dir_target, b"before").unwrap();
    let dir_snap = save(&history, &[(dir_target.clone(), b"after")]);
    fs::remove_file(&dir_target).unwrap();
    fs::create_dir(&dir_target).unwrap();
    for force in [false, true] {
        assert!(matches!(
            undo::undo_at(&history, &dir_snap.snapshot_id, force, None, &NoDomain),
            Err(AppError::Config(code)) if code == "snapshot_target_unrestorable"
        ));
    }
    assert!(dir_target.is_dir());

    let rotating_target = root.join("live-rotating.json");
    fs::write(&rotating_target, br#"{"mode":"plain"}"#).unwrap();
    let rot_snap = save(&history, &[(rotating_target.clone(), br#"{"mode":"v2"}"#)]);
    let live_auth = br#"{"refresh_token":"SYNTHETIC-LIVE-ROTATING-TOKEN"}"#;
    fs::write(&rotating_target, live_auth).unwrap();
    for force in [false, true] {
        assert!(matches!(
            undo::undo_at(&history, &rot_snap.snapshot_id, force, None, &NoDomain),
            Err(AppError::Config(code)) if code == "snapshot_target_unrestorable"
        ));
    }
    assert_eq!(fs::read(&rotating_target).unwrap(), live_auth);
}

#[test]
#[serial_test::serial]
fn undo_crash_mid_files_resumes_cleanly_without_false_conflict() {
    for point in [
        undo::UndoCrashPoint::AfterFileWriteBeforeCommit(0),
        undo::UndoCrashPoint::AfterFileCommit(0),
    ] {
        let (_temp, root, history) = fixture();
        let a = root.join("a.json");
        let b = root.join("b.json");
        fs::write(&a, b"orig-a").unwrap();
        fs::write(&b, b"orig-b").unwrap();
        let snap = save(
            &history,
            &[(a.clone(), b"after-a"), (b.clone(), b"after-b")],
        );

        undo::arm_undo_crash(Some(point));
        let crashed = undo::undo_at(&history, &snap.snapshot_id, false, None, &NoDomain);
        undo::arm_undo_crash(None);
        assert!(matches!(
            crashed,
            Err(AppError::Config(code)) if code == "injected_undo_crash"
        ));
        assert_eq!(fs::read(&a).unwrap(), b"orig-a");
        assert_eq!(fs::read(&b).unwrap(), b"after-b");
        assert!(list_at(&history, None).unwrap()[0].can_undo);

        // Retrying undo directly (or via startup recovery) finishes without a false conflict.
        let report = undo::recover_interrupted_undos_at(&history, &NoDomain).unwrap();
        assert_eq!(report.resumed_ids, vec![snap.snapshot_id.clone()]);
        assert!(report.compensated_ids.is_empty());
        assert!(report.incomplete_ids.is_empty());
        assert_eq!(fs::read(&a).unwrap(), b"orig-a");
        assert_eq!(fs::read(&b).unwrap(), b"orig-b");
        assert!(!list_at(&history, None).unwrap()[0].can_undo);
        assert_eq!(
            undo::undo_at(&history, &snap.snapshot_id, false, None, &NoDomain)
                .unwrap()
                .status,
            "already_undone"
        );
    }
}

#[test]
#[serial_test::serial]
fn undo_crash_during_forced_undo_compensates_to_encrypted_user_edits_without_plaintext_leak() {
    let (_temp, root, history) = fixture();
    let a = root.join("a.json");
    let b = root.join("b.json");
    fs::write(&a, b"orig-a").unwrap();
    fs::write(&b, b"orig-b").unwrap();
    let snap = save(
        &history,
        &[(a.clone(), b"after-a"), (b.clone(), b"after-b")],
    );

    let secret = "SYNTHETIC-FORCED-PREUNDO-SECRET";
    let manual_a = format!(r#"{{"apiKey":"{secret}","note":"user-edit"}}"#);
    fs::write(&a, &manual_a).unwrap();

    // Crash after file 0 (`a`) was restored and checkpointed during a forced undo.
    undo::arm_undo_crash(Some(undo::UndoCrashPoint::AfterFileCommit(0)));
    let crashed = undo::undo_at(
        &history,
        &snap.snapshot_id,
        true,
        Some(&[config::display_user_path(&a)]),
        &NoDomain,
    );
    undo::arm_undo_crash(None);
    assert!(crashed.is_err());
    assert_eq!(fs::read(&a).unwrap(), b"orig-a");

    // Persisted undo_journal_files must never store raw user secrets in plaintext.
    let raw_db = fs::read(history.join("history.sqlite3")).unwrap();
    assert!(
        !raw_db.windows(secret.len()).any(|w| w == secret.as_bytes()),
        "raw pre-undo secret leaked into undo_journal_files"
    );

    // An external write lands on `b` before recovery resumes, forcing compensation.
    fs::write(&b, b"third-state-on-b").unwrap();
    let report = undo::recover_interrupted_undos_at(&history, &NoDomain).unwrap();
    assert_eq!(report.compensated_ids, vec![snap.snapshot_id.clone()]);
    assert!(report.resumed_ids.is_empty());
    assert!(report.incomplete_ids.is_empty());
    // File `a` is compensated back to the user's pre-undo forced edit; `b` is preserved.
    assert_eq!(fs::read_to_string(&a).unwrap(), manual_a);
    assert_eq!(fs::read(&b).unwrap(), b"third-state-on-b");
    assert!(list_at(&history, None).unwrap()[0].can_undo);
}

struct TrackingDomain {
    restored: Cell<bool>,
    restore_calls: Cell<usize>,
    compensate_calls: Cell<usize>,
}

impl SnapshotDomain for TrackingDomain {
    fn already_restored(&self, _: &Value) -> Result<bool, AppError> {
        Ok(self.restored.get())
    }
    fn preflight(&self, _: &Value, _: &[String]) -> Result<Value, AppError> {
        Ok(serde_json::json!({"state": "after"}))
    }
    fn restore(&self, _: &Value, _: &Value) -> Result<(), AppError> {
        self.restore_calls.set(self.restore_calls.get() + 1);
        self.restored.set(true);
        Ok(())
    }
    fn compensate(&self, _: &Value, _: &Value) -> Result<(), AppError> {
        self.compensate_calls.set(self.compensate_calls.get() + 1);
        self.restored.set(false);
        Ok(())
    }
}

#[test]
#[serial_test::serial]
fn undo_crash_after_domain_restore_before_commit_completes_via_already_restored() {
    for point in [
        undo::UndoCrashPoint::AfterDomainRestoreBeforeCommit,
        undo::UndoCrashPoint::BeforeFinalCommit,
    ] {
        let (_temp, root, history) = fixture();
        let file = root.join("config.json");
        fs::write(&file, b"before").unwrap();
        let pending = draft(&history, vec![file.clone()]);
        fs::write(&file, b"after").unwrap();
        let snap = pending
            .commit_expected(
                serde_json::json!({"kind": "synthetic", "version": 1}),
                &[(file.clone(), digest(Some(b"after")))],
            )
            .unwrap()
            .unwrap();

        let domain = TrackingDomain {
            restored: Cell::new(false),
            restore_calls: Cell::new(0),
            compensate_calls: Cell::new(0),
        };
        undo::arm_undo_crash(Some(point));
        let crashed = undo::undo_at(&history, &snap.snapshot_id, false, None, &domain);
        undo::arm_undo_crash(None);
        assert!(crashed.is_err());
        assert_eq!(domain.restore_calls.get(), 1);
        assert!(domain.restored.get());
        assert!(list_at(&history, None).unwrap()[0].can_undo);

        // Resuming sees already_restored() == true (or domain_done == 1), does NOT
        // call restore() a second time, and commits history.undone cleanly.
        let resumed = undo::undo_at(&history, &snap.snapshot_id, false, None, &domain).unwrap();
        assert_eq!(resumed.status, "undone");
        assert_eq!(domain.restore_calls.get(), 1);
        assert_eq!(domain.compensate_calls.get(), 0);
        assert!(!list_at(&history, None).unwrap()[0].can_undo);
    }
}

#[test]
#[serial_test::serial]
fn undo_crash_mid_compensation_and_incomplete_compensation_fail_closed_and_survive_trim() {
    // Part 1: crash mid-compensation resumes cleanly on next recovery.
    {
        let (_temp, root, history) = fixture();
        let a = root.join("a.json");
        let b = root.join("b.json");
        fs::write(&a, b"orig-a").unwrap();
        fs::write(&b, b"orig-b").unwrap();
        let snap = save(
            &history,
            &[(a.clone(), b"after-a"), (b.clone(), b"after-b")],
        );

        undo::arm_undo_crash(Some(undo::UndoCrashPoint::DuringCompensationAfterFile(1)));
        let crashed = undo::undo_at(
            &history,
            &snap.snapshot_id,
            false,
            None,
            &FailSecond(Cell::new(0)),
        );
        undo::arm_undo_crash(None);
        assert!(crashed.is_err());
        assert_eq!(fs::read(&a).unwrap(), b"orig-a");
        assert_eq!(fs::read(&b).unwrap(), b"after-b");

        let report = undo::recover_interrupted_undos_at(&history, &NoDomain).unwrap();
        assert_eq!(report.compensated_ids, vec![snap.snapshot_id.clone()]);
        assert_eq!(fs::read(&a).unwrap(), b"after-a");
        assert_eq!(fs::read(&b).unwrap(), b"after-b");
        assert!(list_at(&history, None).unwrap()[0].can_undo);
    }

    // Part 2: third-state conflict during compensation marks journal incomplete,
    // disables can_undo, fails closed on retry, and survives trim_history retention.
    {
        let (_temp, root, history) = fixture();
        let a = root.join("a.json");
        let b = root.join("b.json");
        fs::write(&a, b"orig-a").unwrap();
        fs::write(&b, b"orig-b").unwrap();
        let snap = save(
            &history,
            &[(a.clone(), b"after-a"), (b.clone(), b"after-b")],
        );

        undo::arm_undo_crash(Some(undo::UndoCrashPoint::AfterFileCommit(0)));
        assert!(undo::undo_at(&history, &snap.snapshot_id, false, None, &NoDomain).is_err());
        undo::arm_undo_crash(None);

        // Both files receive independent external third-state edits during the crash window.
        fs::write(&a, b"third-a").unwrap();
        fs::write(&b, b"third-b").unwrap();
        assert!(matches!(
            undo::undo_at(&history, &snap.snapshot_id, false, None, &NoDomain),
            Err(AppError::Config(code)) if code == "snapshot_compensation_incomplete"
        ));
        // Third-state user bytes are untouched.
        assert_eq!(fs::read(&a).unwrap(), b"third-a");
        assert_eq!(fs::read(&b).unwrap(), b"third-b");
        // Retrying fails closed and list_at hides can_undo.
        assert!(matches!(
            undo::undo_at(&history, &snap.snapshot_id, true, None, &NoDomain),
            Err(AppError::Config(code)) if code == "snapshot_compensation_incomplete"
        ));
        let listed = list_at(&history, None).unwrap();
        assert_eq!(listed[0].snapshot_id, snap.snapshot_id);
        assert!(!listed[0].can_undo);

        // Saving >30 newer snapshots must NOT trim the incomplete undo journal entry.
        let other = root.join("other.json");
        for i in 0..33u8 {
            save(&history, &[(other.clone(), &[i])]);
        }
        let retained = list_at(&history, None).unwrap();
        assert!(retained
            .iter()
            .any(|entry| entry.snapshot_id == snap.snapshot_id && !entry.can_undo));
    }
}
