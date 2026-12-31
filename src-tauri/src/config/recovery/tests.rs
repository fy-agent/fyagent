#![cfg(test)]
use super::*;

fn assert_late_edit_survives(next: Option<&[u8]>) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("config.json");
    fs::write(&path, b"ours!!").unwrap();
    BEFORE_PUBLICATION.with(|slot| slot.replace(Some(path.clone())));
    let result = restore_file_preimage_if_owned(&path, next, digest(Some(b"ours!!")).as_deref());
    assert_eq!(fs::read(&path).ok().as_deref(), Some(b"editor".as_slice()));
    assert!(result.is_err());
}

#[test]
fn late_edit_during_rollback_rename() {
    assert_late_edit_survives(Some(b"before"));
}

#[test]
fn late_edit_during_rollback_delete() {
    assert_late_edit_survives(None);
}

#[test]
fn restore_scope_rechecks_external_edits_and_rejects_unplanned_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let auth = dir.path().join("auth.json");
    write(&path, Some(b"proxy"), false).unwrap();
    let before = fs::read(record_path(&path)).unwrap();
    let _scope = file_restore_scope(vec![(path.clone(), digest(Some(b"proxy")))]).unwrap();
    assert!(write(&auth, Some(b"must not write login"), false).is_err());
    assert!(!auth.exists());
    fs::write(&path, b"external edit").unwrap();
    assert!(write(&path, Some(b"restored"), false).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external edit");
    assert_eq!(fs::read(record_path(&path)).unwrap(), before);
}

#[test]
fn restore_scope_tracks_internal_writes_without_reentry_or_lock_recursion() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, b"proxy").unwrap();
    {
        let _restore = file_restore_scope(vec![(path.clone(), digest(Some(b"proxy")))]).unwrap();
        let _operation = file_mutation_scope();
        assert!(file_restore_scope(vec![]).is_err());
        write(&path, Some(b"source"), false).unwrap();
        write(&path, Some(b"source and mcp"), false).unwrap();
        assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"proxy");
    }
    write(&path, Some(b"next normal save"), false).unwrap();
}

#[test]
fn restore_scope_keeps_prior_completed_file_when_later_file_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("catalog.json");
    let second = dir.path().join("config.toml");
    fs::write(&first, b"projected catalog").unwrap();
    fs::write(&second, b"projected config").unwrap();
    let _restore = file_restore_scope(vec![
        (first.clone(), digest(Some(b"projected catalog"))),
        (second.clone(), digest(Some(b"projected config"))),
    ])
    .unwrap();
    write(&first, Some(b"original catalog"), false).unwrap();
    fs::write(&second, b"external config").unwrap();
    assert!(write(&second, Some(b"original config"), false).is_err());
    assert_eq!(fs::read(first).unwrap(), b"original catalog");
    assert_eq!(fs::read(second).unwrap(), b"external config");
}

#[test]
fn subscription_compensation_rechecks_postimage_at_the_writer_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, b"original").unwrap();
    let _scope = file_mutation_scope();
    write(&path, Some(b"managed"), false).unwrap();
    let expected = file_mutation_expected_hash(&path).unwrap().unwrap();
    fs::write(&path, b"external after admission").unwrap();
    assert!(restore_file_preimage_if_owned(&path, Some(b"original"), expected.as_deref()).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external after admission");
}

#[test]
fn one_operation_retains_the_first_preimage_across_internal_rewrites() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, b"original").unwrap();
    {
        let _scope = file_mutation_scope();
        write(&path, Some(b"source updated"), false).unwrap();
        let first = file_recovery(&path).unwrap().unwrap();
        let _nested = file_mutation_scope();
        write(&path, Some(b"source and mcp updated"), false).unwrap();
        let final_receipt = file_recovery(&path).unwrap().unwrap();
        assert_eq!(first.receipt_id, final_receipt.receipt_id);
        assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"original");
        restore_file_recovery(&path, &final_receipt.receipt_id).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"original");
    }
    write(&path, Some(b"next operation"), false).unwrap();
    assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"original");
}

#[test]
fn operation_returning_to_original_state_remains_recoverable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, b"original").unwrap();
    let _scope = file_mutation_scope();
    write(&path, Some(b"intermediate"), false).unwrap();
    write(&path, Some(b"original"), false).unwrap();
    let receipt = file_recovery(&path).unwrap().unwrap();
    assert!(receipt.can_restore);
    restore_file_recovery(&path, &receipt.receipt_id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"original");
}

#[test]
fn backup_is_exact_single_rolling_preimage_and_undo_survives_reread() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, b"# keep comments\r\nmodel = 'old'\r\n").unwrap();
    let old = fs::read(&path).unwrap();
    write(&path, Some(b"new"), false).unwrap();
    assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), old);
    let receipt = file_recovery(&path).unwrap().unwrap();
    assert!(receipt.had_file && receipt.can_restore);
    restore_file_recovery(&path, &receipt.receipt_id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), old);
    assert!(file_recovery(&path).unwrap().is_none());
}

#[test]
fn first_creation_undo_removes_file_without_fabricating_empty_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auth.json");
    write(&path, Some(b"{}"), true).unwrap();
    let receipt = file_recovery(&path).unwrap().unwrap();
    assert!(!receipt.had_file);
    assert!(!rolling_backup_path(&path).exists());
    restore_file_recovery(&path, &receipt.receipt_id).unwrap();
    assert!(!path.exists());
}

#[test]
fn no_op_does_not_rotate_useful_backup_or_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, b"old").unwrap();
    write(&path, Some(b"new"), false).unwrap();
    let marker = fs::read(record_path(&path)).unwrap();
    write(&path, Some(b"new"), false).unwrap();
    assert_eq!(fs::read(record_path(&path)).unwrap(), marker);
    assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"old");
}

#[test]
fn backup_failure_preserves_primary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, b"old").unwrap();
    fs::create_dir(rolling_backup_path(&path)).unwrap();
    assert!(write(&path, Some(b"new"), false).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert!(!record_path(&path).exists());
}

#[test]
fn failed_primary_write_restores_previous_recovery_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, b"original").unwrap();
    write(&path, Some(b"first"), false).unwrap();
    let marker = fs::read(record_path(&path)).unwrap();
    let result = write_with(&path, Some(b"second"), |_, _, _, _, _| {
        Err(failure("injected"))
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"first");
    assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"original");
    assert_eq!(fs::read(record_path(&path)).unwrap(), marker);
}

#[test]
fn late_write_failure_compensates_but_external_edit_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, b"original").unwrap();
    let result = write_with(&path, Some(b"new"), |path, bytes, _, _, _| {
        replace(path, bytes, false)?;
        Err(failure("late_failure"))
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"original");
    let result = write_with(&path, Some(b"new"), |path, _, _, _, _| {
        fs::write(path, b"external").unwrap();
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external");
    assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"original");
}

#[test]
fn undo_rejects_external_edit_corrupt_backup_and_stale_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auth.json");
    fs::write(&path, b"old").unwrap();
    write(&path, Some(b"new"), true).unwrap();
    let receipt = file_recovery(&path).unwrap().unwrap();
    assert!(restore_file_recovery(&path, &uuid::Uuid::new_v4().to_string()).is_err());
    fs::write(&path, b"external").unwrap();
    assert!(!file_recovery(&path).unwrap().unwrap().can_restore);
    assert!(restore_file_recovery(&path, &receipt.receipt_id).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external");
    fs::write(&path, b"new").unwrap();
    fs::write(rolling_backup_path(&path), b"tampered").unwrap();
    assert!(restore_file_recovery(&path, &receipt.receipt_id).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"new");
}

#[test]
fn deletion_is_recoverable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, b"old").unwrap();
    write(&path, None, false).unwrap();
    assert!(!path.exists());
    let receipt = file_recovery(&path).unwrap().unwrap();
    restore_file_recovery(&path, &receipt.receipt_id).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"old");
}

#[test]
fn copied_receipt_does_not_authorize_a_different_file() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("first.json");
    let target = dir.path().join("second.json");
    fs::write(&source, b"old").unwrap();
    write(&source, Some(b"new"), true).unwrap();
    let receipt = file_recovery(&source).unwrap().unwrap();
    fs::write(&target, b"new").unwrap();
    fs::copy(rolling_backup_path(&source), rolling_backup_path(&target)).unwrap();
    fs::copy(record_path(&source), record_path(&target)).unwrap();
    assert!(restore_file_recovery(&target, &receipt.receipt_id).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"new");
}

#[cfg(target_os = "macos")]
#[test]
fn secrets_are_private_and_symlink_backups_are_rejected() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auth.json");
    fs::write(&path, b"old").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    write(&path, Some(b"new"), true).unwrap();
    for file in [&path, &rolling_backup_path(&path), &record_path(&path)] {
        assert_eq!(
            fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    fs::remove_file(rolling_backup_path(&path)).unwrap();
    let unrelated = dir.path().join("unrelated");
    fs::write(&unrelated, b"do not touch").unwrap();
    symlink(&unrelated, rolling_backup_path(&path)).unwrap();
    assert!(write(&path, Some(b"next"), true).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read(unrelated).unwrap(), b"do not touch");
}
#[cfg(unix)]
#[test]
fn trusted_parent_alias_allows_regular_managed_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let target = root.join("managed");
    fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, root.join("alias")).unwrap();
    let file = root.join("alias").join("config.json");
    fs::write(&file, b"original").unwrap();
    assert_eq!(
        read_user_file(&file).unwrap().as_deref(),
        Some(b"original".as_slice())
    );
}
#[cfg(target_os = "macos")]
#[test]
fn alias_escape_loop_writable_target_and_leaf_are_rejected() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();
    let external = outside.join("config.json");
    fs::write(&external, b"external").unwrap();
    symlink(&outside, home.join("escape")).unwrap();
    symlink("loop", home.join("loop")).unwrap();
    let open = home.join("shared");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
    symlink(&open, home.join("unsafe")).unwrap();
    symlink(&external, home.join("leaf")).unwrap();
    for relative in [
        "escape/config.json",
        "loop/config.json",
        "unsafe/config.json",
        "leaf",
    ] {
        let file = home.join(relative);
        assert!(read_user_file(&file).is_err(), "{relative}");
        assert!(write(&file, Some(b"ours"), false).is_err(), "{relative}");
    }
    assert_eq!(fs::read(external).unwrap(), b"external");
    assert!(fs::read_dir(open).unwrap().next().is_none());
}
