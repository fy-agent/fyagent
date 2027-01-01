use super::*;

#[test]
#[serial_test::serial]
fn skill_state_lock_allows_snapshots_but_excludes_writers() {
    let first_reader = skill_state_read_guard();
    let second_reader = skill_state_read_guard();
    assert!(skill_state_lock().try_write().is_err());
    drop(second_reader);
    drop(first_reader);
    assert!(skill_state_lock().try_write().is_ok());
}

// 在恢复持写锁期间调用公共操作；先释放父线程锁，再处理 worker 的结果。
// 自锁线程无法安全终止，超时必须中止测试二进制，避免污染后续测试。
fn assert_skill_operation_waits_for_restore(operation: impl FnOnce() + Send + 'static) {
    use std::sync::mpsc;
    use std::time::Duration;

    let guard = skill_state_write_guard();
    let (started_tx, started_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _ = started_tx.send(());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation));
        let _ = done_tx.send(result);
    });
    let started = started_rx.recv_timeout(Duration::from_secs(5));
    let early_result = done_rx.recv_timeout(Duration::from_millis(100));
    let blocked = matches!(early_result, Err(mpsc::RecvTimeoutError::Timeout));
    drop(guard);
    let result = match early_result {
        Err(mpsc::RecvTimeoutError::Timeout) => done_rx.recv_timeout(Duration::from_secs(5)),
        result => result,
    };
    if matches!(result, Err(mpsc::RecvTimeoutError::Timeout)) {
        eprintln!("Skills 操作在恢复锁释放后仍未完成；可能存在锁重入，中止测试进程");
        std::process::abort();
    }
    worker.join().unwrap();
    started.unwrap();
    assert!(blocked, "Skills operation bypassed the state lock");
    if let Err(panic) = result.unwrap() {
        std::panic::resume_unwind(panic);
    }
}

#[test]
#[serial_test::serial]
fn skill_restore_wait_helper_propagates_worker_panic_after_unlocking() {
    let result = std::panic::catch_unwind(|| {
        assert_skill_operation_waits_for_restore(|| {
            drop(skill_state_write_guard());
            panic!("被测操作失败");
        });
    });
    let panic = result.expect_err("必须传播 worker 的原始 panic");
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"被测操作失败"));
    assert!(skill_state_lock().try_write().is_ok());
}

#[test]
#[serial_test::serial]
fn skill_restore_wait_helper_rejects_operations_that_bypass_the_lock() {
    let result = std::panic::catch_unwind(|| {
        assert_skill_operation_waits_for_restore(|| {});
    });
    assert!(result.is_err());
    assert!(skill_state_lock().try_write().is_ok());
}

#[test]
#[serial_test::serial]
fn skill_public_operations_wait_for_cloud_restore() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().expect("db"));

    let toggle_db = db.clone();
    assert_skill_operation_waits_for_restore(move || {
        assert!(SkillService::toggle_target(
            &toggle_db,
            "missing",
            &SkillTargetId::WorkBuddy,
            true
        )
        .is_err());
    });
    let sync_db = db.clone();
    assert_skill_operation_waits_for_restore(move || {
        SkillService::sync_to_target(&sync_db, &SkillTargetId::WorkBuddy).unwrap();
    });
    let compatibility_db = db.clone();
    assert_skill_operation_waits_for_restore(move || {
        SkillService::sync_to_app(&compatibility_db, &AppType::Claude).unwrap();
    });
    let restore_db = db.clone();
    assert_skill_operation_waits_for_restore(move || {
        assert!(SkillService::restore_from_backup_for_target(
            &restore_db,
            "missing",
            &SkillTargetId::WorkBuddy
        )
        .is_err());
    });
    let storage_db = db.clone();
    assert_skill_operation_waits_for_restore(move || {
        SkillService::migrate_storage(&storage_db, SkillStorageLocation::FyAgent).unwrap();
    });
    assert_skill_operation_waits_for_restore(move || {
        migrate_skills_to_ssot(&db).unwrap();
    });
}

// Keep a published preference in the unverified inbox. Its target is
// still inactive, so reusing the installation would overwrite that cell.
fn pending_workbuddy_preference(state: &crate::store::AppState) -> (InstalledSkill, String) {
    use crate::services::{
        batch_toggle::{recorded::Request, BatchToggleOperation},
        change_snapshot::receipts::{lookup_operation, lose_next_assignment_result, ItemState},
    };
    state.db.ensure_route_incarnation().unwrap();
    let mut installed = sample_installed("existing-skill", Some("owner"), Some("repo"));
    installed.id = "original-id".into();
    state.db.save_skill(&installed).unwrap();
    let source = SkillService::get_ssot_dir()
        .unwrap()
        .join(&installed.directory);
    write_skill(&source, "existing");
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "skill.bulk".into(),
        operations: vec![BatchToggleOperation {
            id: installed.id.clone(),
            target: "workbuddy".into(),
            enabled: true,
            expected_identity: None,
        }],
        preconfigure_only: true,
    };
    let ticket = request.preview(state).unwrap();
    lose_next_assignment_result();
    assert!(request.execute(state, &ticket).is_err());
    let pending = lookup_operation(&request.operation_id).unwrap().unwrap();
    assert_eq!(pending.state, ItemState::PendingVerification);
    assert!(pending.items[0].committed);
    (installed, request.operation_id)
}

fn confirm_skill_preference(state: &crate::store::AppState, id: &str) {
    use crate::services::batch_toggle::recorded::{acknowledge, delivery_id};
    let reviewed = acknowledge(state, id, None).unwrap();
    assert_eq!(reviewed["state"], "confirmed");
    acknowledge(state, id, Some(&delivery_id(&reviewed))).unwrap();
}

#[tokio::test]
#[serial_test::serial]
async fn assignment_fence_same_repo_install_checks_matched_id_before_projection() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let state = crate::store::AppState::new(db.clone());
    let (installed, pending) = pending_workbuddy_preference(&state);
    let source = sample_discoverable("existing", "Existing-Skill", "owner", "repo", "");
    assert_ne!(source.key, installed.id);
    let target = SkillTargetId::WorkBuddy;
    let projection = SkillService::get_target_skills_dir(&target)
        .unwrap()
        .join(&installed.directory);
    assert!(!projection.exists());
    let local = SkillService::get_ssot_dir()
        .unwrap()
        .join(&installed.directory)
        .join("SKILL.md");
    let bytes = fs::read(&local).unwrap();
    let snapshots = || crate::services::change_snapshot::list(None).unwrap().len();
    let before = snapshots();
    // Even if matching regresses, a fallback download must stay offline.
    let remote = tempdir().unwrap();
    write_skill(&remote.path().join(&source.directory), "replacement");
    let service = SkillService {
        repo_fixture: Some(remote.path().to_path_buf()),
        ..SkillService::new()
    };
    assert!(service.install(&db, &source, &target).await.is_err());
    assert_eq!(fs::read(&local).unwrap(), bytes);
    assert_eq!(snapshots(), before);
    assert_eq!(
        fs::symlink_metadata(&projection).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    let row = db.get_installed_skill(&installed.id).unwrap().unwrap();
    assert!(!row.apps.workbuddy);
    assert_eq!(db.get_all_installed_skills().unwrap().len(), 1);

    confirm_skill_preference(&state, &pending);
    let reused = service.install(&db, &source, &target).await.unwrap();
    assert_eq!(reused.skill.id, installed.id);
    assert!(reused.skill.apps.workbuddy);
    assert_eq!(fs::read(projection.join("SKILL.md")).unwrap(), bytes);
}

#[test]
#[serial_test::serial]
fn assignment_fence_uninstall_checks_all_targets_before_backup_or_delete() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let state = crate::store::AppState::new(db.clone());
    let (installed, pending) = pending_workbuddy_preference(&state);
    let ssot = SkillService::get_ssot_dir().unwrap();
    let source = ssot.join(&installed.directory).join("SKILL.md");
    let bytes = fs::read(&source).unwrap();
    let preferences = db.assignment_preferences().unwrap();
    assert!(!preferences.is_empty());
    assert!(SkillService::uninstall(&db, &installed.id).is_err());
    assert_eq!(fs::read(&source).unwrap(), bytes);
    assert!(db.get_installed_skill(&installed.id).unwrap().is_some());
    assert_eq!(db.assignment_preferences().unwrap(), preferences);
    assert!(SkillService::list_backups().unwrap().is_empty());

    let other = sample_installed("other", None, None);
    write_skill(&ssot.join(&other.directory), "other");
    db.save_skill(&other).unwrap();
    SkillService::uninstall(&db, &other.id).unwrap();
    assert!(db.get_installed_skill(&other.id).unwrap().is_none());
    confirm_skill_preference(&state, &pending);
    SkillService::uninstall(&db, &installed.id).unwrap();
    assert!(!source.exists());
    assert!(db.get_installed_skill(&installed.id).unwrap().is_none());
}

#[test]
#[serial_test::serial]
fn install_fast_path_waits_for_cloud_restore_and_reuses_the_record() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().expect("db"));
    let mut installed = sample_installed("existing-skill", Some("owner"), Some("repo"));
    installed.id = "original-id".to_string();
    db.save_skill(&installed).unwrap();
    write_skill(
        &SkillService::get_ssot_dir()
            .unwrap()
            .join(&installed.directory),
        "existing",
    );
    let source = sample_discoverable("existing", "Existing-Skill", "owner", "repo", "");
    let install_db = db.clone();
    assert_skill_operation_waits_for_restore(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let reused = runtime
            .block_on(SkillService::new().install(&install_db, &source, &SkillTargetId::WorkBuddy))
            .unwrap();
        assert_eq!(reused.skill.id, "original-id");
        assert!(reused.skill.apps.workbuddy);
    });
    assert_eq!(db.get_all_installed_skills().unwrap().len(), 1);
    assert!(
        SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
            .unwrap()
            .join(&installed.directory)
            .join("SKILL.md")
            .is_file()
    );
}

#[tokio::test]
#[serial_test::serial]
async fn install_rejects_a_directory_owned_by_another_repository() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().expect("db"));
    let installed = sample_installed("existing-skill", Some("owner"), Some("original"));
    db.save_skill(&installed).unwrap();
    let source_dir = SkillService::get_ssot_dir()
        .unwrap()
        .join(&installed.directory);
    write_skill(&source_dir, "original");
    let before = fs::read(source_dir.join("SKILL.md")).unwrap();
    let source = sample_discoverable("existing", "Existing-Skill", "owner", "other", "");
    let error = SkillService::new()
        .install(&db, &source, &SkillTargetId::WorkBuddy)
        .await
        .expect_err("another repo must not replace this directory");
    assert!(error.to_string().contains("SKILL_DIRECTORY_CONFLICT"));
    assert_eq!(db.get_all_installed_skills().unwrap().len(), 1);
    assert_eq!(fs::read(source_dir.join("SKILL.md")).unwrap(), before);
    assert!(
        !SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
            .unwrap()
            .join(&installed.directory)
            .exists()
    );
}

#[test]
fn skill_storage_location_uses_only_the_fyagent_serialized_identity() {
    assert_eq!(
        serde_json::to_string(&SkillStorageLocation::FyAgent).unwrap(),
        "\"fyagent\""
    );
    // Negative contract fixture: no serde alias for the former app value.
    assert!(serde_json::from_str::<SkillStorageLocation>("\"cc_switch\"").is_err());
}
