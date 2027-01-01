use super::*;

#[test]
#[serial_test::serial]
fn bulk_assignment_recorded_skill_rechecks_sources_and_undoes_only_the_saved_preference() {
    use crate::services::{
        batch_toggle::{recorded::Request, BatchToggleOperation},
        change_snapshot::undo,
    };
    let temp = tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let state = crate::store::AppState::new(db.clone());
    let managed = SkillService::get_ssot_dir().unwrap().join("managed");
    write_skill(&managed, "Managed");
    db.save_skill(&poisoned_skill("local:managed", "managed"))
        .unwrap();
    let dest = crate::codex_config::get_codex_config_dir();
    assert!(!dest.exists());
    let mut request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "skill.bulk".into(),
        preconfigure_only: true,
        operations: vec![BatchToggleOperation {
            id: "local:managed".into(),
            target: "codex".into(),
            enabled: true,
            expected_identity: None,
        }],
    };
    let enabled = || {
        db.get_installed_skill("local:managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    };
    let preview = request.preview(&state).unwrap();
    write_skill(&managed, "Edited");
    assert_eq!(request.execute(&state, &preview).unwrap().conflict_count, 1);
    assert!(!enabled());
    request.operation_id = uuid::Uuid::new_v4().to_string();
    let preview = request.preview(&state).unwrap();
    let receipt = request.execute(&state, &preview).unwrap();
    assert_eq!(receipt.confirmed_net_changed_count, 1);
    assert!(!enabled(), "a preference cannot be an active skill");
    assert!(!dest.exists());
    assert_eq!(request.execute(&state, &preview).unwrap(), receipt);
    let saved = || {
        crate::services::batch_toggle::preferences::selected(
            &db.assignment_preferences().unwrap(),
            true,
            "local:managed",
            "codex",
        )
    };
    assert!(saved());
    let domain = crate::services::snapshot_domains::ManagedSnapshotDomain(&state);
    assert_eq!(
        undo(&receipt.snapshot_id.unwrap(), false, None, &domain)
            .unwrap()
            .status,
        "undone"
    );
    assert!(!enabled());
    assert!(!saved());
    assert!(!dest.exists());
}

#[test]
#[serial_test::serial]
fn bulk_assignment_undo_preserves_drift_then_restores_adopted_and_existing_skills() {
    use super::bulk_assignment::{apply, SkillAssignmentDomain};
    use crate::services::change_snapshot::{undo, undo_reviewed};
    let temp = tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let managed = SkillService::get_ssot_dir().unwrap().join("managed");
    write_skill(&managed, "Managed");
    db.save_skill(&poisoned_skill("local:managed", "managed"))
        .unwrap();
    let observed = SkillService::get_target_skills_dir(&SkillTargetId::Claude)
        .unwrap()
        .join("observed");
    write_skill(&observed, "Observed");
    let target = SkillTargetId::WorkBuddy;
    let dest = SkillService::get_target_skills_dir(&target)
        .unwrap()
        .join("managed");
    let id = apply(
        &db,
        &["local:managed".into(), "local:observed".into()],
        target,
        true,
    )
    .unwrap()
    .unwrap();
    assert!(
        db.get_installed_skill("local:observed")
            .unwrap()
            .unwrap()
            .apps
            .workbuddy
    );
    fs::write(dest.join("SKILL.md"), "outside edit").unwrap();
    let domain = SkillAssignmentDomain(&db);
    db.change_skill_assignment_flag("local:managed", target, true, false)
        .unwrap();
    // A force flag before any review does not authorize these changes.
    assert_eq!(undo(&id, true, None, &domain).unwrap().status, "conflict");
    let receipt = undo(&id, false, None, &domain).unwrap();
    assert_eq!(receipt.status, "conflict");
    let database =
        crate::config::display_user_path(&crate::config::get_app_config_dir().join("fyagent.db"));
    let mut expected = vec![crate::config::display_user_path(&dest), database.clone()];
    expected.sort();
    assert_eq!(receipt.conflict_paths, expected);
    assert!(receipt.snapshot.affected_paths.contains(&database));
    assert_eq!(
        fs::read_to_string(dest.join("SKILL.md")).unwrap(),
        "outside edit"
    );
    #[cfg(target_os = "macos")]
    {
        let saved = temp.path().join("saved-copy");
        fs::rename(&dest, &saved).unwrap();
        std::os::unix::fs::symlink(&managed, &dest).unwrap();
        assert!(
            matches!(undo(&id, true, None, &domain), Err(crate::error::AppError::Config(code)) if code == "snapshot_unrestorable")
        );
        assert_eq!(fs::read_link(&dest).unwrap(), managed);
        fs::remove_file(&dest).unwrap();
        fs::rename(&saved, &dest).unwrap();
    }
    let review = undo(&id, false, None, &domain).unwrap();
    assert_eq!(review.conflict_paths, expected);
    assert_ne!(review.conflict_review_id, receipt.conflict_review_id);
    // Neither an earlier prompt nor only one of the two paths is enough.
    let confirm = |paths: &[String], token: &str| {
        undo_reviewed(&id, true, Some(paths), Some(token), &domain).unwrap()
    };
    let stale = confirm(&expected, receipt.conflict_review_id.as_deref().unwrap());
    assert_eq!(stale.status, "conflict");
    let partial = confirm(
        std::slice::from_ref(&database),
        stale.conflict_review_id.as_deref().unwrap(),
    );
    assert_eq!(partial.status, "conflict");
    assert_eq!(partial.conflict_paths, expected);
    assert_eq!(
        fs::read_to_string(dest.join("SKILL.md")).unwrap(),
        "outside edit"
    );
    assert!(db.get_installed_skill("local:observed").unwrap().is_some());
    let approved = confirm(
        &partial.conflict_paths,
        partial.conflict_review_id.as_deref().unwrap(),
    );
    assert_eq!(approved.status, "undone");
    assert!(approved.conflict_review_id.is_none());
    assert!(!dest.exists());
    assert!(observed.join("SKILL.md").is_file());
    assert!(db.get_installed_skill("local:observed").unwrap().is_none());
    assert!(
        !db.get_installed_skill("local:managed")
            .unwrap()
            .unwrap()
            .apps
            .workbuddy
    );
    assert!(!SkillService::get_ssot_dir()
        .unwrap()
        .join("observed")
        .exists());
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::serial]
fn bulk_assignment_undo_removes_only_the_new_projection_link() {
    use crate::services::change_snapshot::{assignment_current, undo, undo_reviewed};
    let temp = tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let mut settings = crate::settings::get_settings();
    settings.skill_sync_method = SyncMethod::Symlink;
    crate::settings::replace_settings_in_memory_for_test(settings);
    let db = Arc::new(Database::memory().unwrap());
    let source = SkillService::get_ssot_dir().unwrap().join("linked");
    write_skill(&source, "Linked");
    db.save_skill(&poisoned_skill("local:linked", "linked"))
        .unwrap();
    let target = SkillTargetId::Claude;
    let dest = SkillService::get_target_skills_dir(&target)
        .unwrap()
        .join("linked");
    let id = super::bulk_assignment::apply(&db, &["local:linked".into()], target, true)
        .unwrap()
        .unwrap();
    assert_eq!(fs::read_link(&dest).unwrap(), source);
    let domain = super::bulk_assignment::SkillAssignmentDomain(&db);
    let saved = temp.path().join("user-copy");
    fs::remove_file(&dest).unwrap();
    write_skill(&dest, "Manual edit");
    let edited = fs::read(dest.join("SKILL.md")).unwrap();
    let first = undo(&id, false, None, &domain).unwrap();
    assert_eq!(first.status, "conflict");
    assert_eq!(
        first.conflict_paths,
        [crate::config::display_user_path(&dest)]
    );
    let prior = first.conflict_review_id.as_deref().unwrap();
    let confirm_old =
        || undo_reviewed(&id, true, Some(&first.conflict_paths), Some(prior), &domain);

    // A replacement link never grants ownership over another directory, even on force.
    let outside = temp.path().join("separate");
    write_skill(&outside, "Separate");
    let untouched = fs::read(outside.join("SKILL.md")).unwrap();
    fs::rename(&dest, &saved).unwrap();
    std::os::unix::fs::symlink(&outside, &dest).unwrap();
    for blocked in [undo(&id, true, None, &domain), confirm_old()] {
        assert!(
            matches!(blocked, Err(crate::error::AppError::Config(code)) if code == "snapshot_unrestorable")
        );
    }
    assert!(!assignment_current(&id, &domain).unwrap());
    assert!(
        db.get_installed_skill("local:linked")
            .unwrap()
            .unwrap()
            .apps
            .claude
    );
    assert_eq!(fs::read_link(&dest).unwrap(), outside);
    assert_eq!(fs::read(outside.join("SKILL.md")).unwrap(), untouched);

    // Returning the exact reviewed bytes does not revive the invalidated approval.
    fs::remove_file(&dest).unwrap();
    fs::rename(&saved, &dest).unwrap();
    let again = confirm_old().unwrap();
    assert_eq!(again.status, "conflict");
    assert_ne!(again.conflict_review_id, first.conflict_review_id);
    assert!(again.conflict_review_id.is_some());
    assert_eq!(fs::read(dest.join("SKILL.md")).unwrap(), edited);
    fs::rename(&dest, &saved).unwrap();

    // An inaccessible tree is not proof of a replacement link.
    let parent = dest.parent().unwrap();
    let held = temp.path().join("held-parent");
    fs::rename(parent, &held).unwrap();
    fs::write(parent, b"not a directory").unwrap();
    assert!(undo(&id, false, None, &domain).is_err());
    assert_eq!(fs::read(parent).unwrap(), b"not a directory");
    fs::remove_file(parent).unwrap();
    fs::rename(held, parent).unwrap();

    std::os::unix::fs::symlink(&source, &dest).unwrap();
    assert_eq!(undo(&id, false, None, &domain).unwrap().status, "undone");
    assert_eq!(fs::read(saved.join("SKILL.md")).unwrap(), edited);
    assert_eq!(fs::read(outside.join("SKILL.md")).unwrap(), untouched);
    assert!(!dest.exists());
    assert!(source.join("SKILL.md").is_file());
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::serial]
fn bulk_assignment_undo_keeps_existing_relative_projection_link() {
    let temp = tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let directory = "relative-link";
    let id = "local:relative-link";
    let source = SkillService::get_ssot_dir().unwrap().join(directory);
    write_skill(&source, "Relative link source");
    db.save_skill(&poisoned_skill(id, directory)).unwrap();

    let target = SkillTargetId::Claude;
    let root = SkillService::get_target_skills_dir(&target).unwrap();
    fs::create_dir_all(&root).unwrap();
    let dest = root.join(directory);
    let mut relative = PathBuf::new();
    for _ in root.strip_prefix(temp.path()).unwrap().components() {
        relative.push("..");
    }
    relative.push(source.strip_prefix(temp.path()).unwrap());
    std::os::unix::fs::symlink(&relative, &dest).unwrap();
    assert_eq!(dest.canonicalize().unwrap(), source.canonicalize().unwrap());

    let snapshot = super::bulk_assignment::apply(&db, &[id.into()], target, true)
        .unwrap()
        .unwrap();
    assert!(db.get_installed_skill(id).unwrap().unwrap().apps.claude);
    assert_eq!(fs::read_link(&dest).unwrap(), relative);

    let domain = super::bulk_assignment::SkillAssignmentDomain(&db);
    let receipt = crate::services::change_snapshot::undo(&snapshot, false, None, &domain).unwrap();
    assert_eq!(receipt.status, "undone");
    assert!(!db.get_installed_skill(id).unwrap().unwrap().apps.claude);
    assert_eq!(fs::read_link(&dest).unwrap(), relative);
}

#[test]
#[serial_test::serial]
fn bulk_assignment_undo_failed_second_skill_preserves_both_preimages() {
    let temp = tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let ids = vec!["local:a".to_string(), "local:b".to_string()];
    for (name, id) in ["a", "b"].iter().zip(&ids) {
        write_skill(&SkillService::get_ssot_dir().unwrap().join(name), name);
        db.save_skill(&poisoned_skill(id, name)).unwrap();
    }
    db.conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_second BEFORE UPDATE ON skills WHEN OLD.id='local:b'
             BEGIN SELECT RAISE(ABORT,'test refused second write'); END;",
        )
        .unwrap();
    let target = SkillTargetId::WorkBuddy;
    assert!(super::bulk_assignment::apply(&db, &ids, target, true).is_err());
    for (name, id) in ["a", "b"].iter().zip(&ids) {
        assert!(!db.get_installed_skill(id).unwrap().unwrap().apps.workbuddy);
        assert!(!SkillService::get_target_skills_dir(&target)
            .unwrap()
            .join(name)
            .exists());
    }
}
