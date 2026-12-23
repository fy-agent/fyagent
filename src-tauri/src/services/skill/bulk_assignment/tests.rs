use super::*;
use crate::{
    services::{
        change_snapshot::{list, undo, ChangeSnapshotSummary},
        skill::SkillStorageLocation,
    },
    settings,
};
use std::{fs, path::Path};

struct Fixture {
    _home_guard: crate::config::TestHomeGuard,
    previous_settings: settings::AppSettings,
    _home: tempfile::TempDir,
    db: Arc<Database>,
    prior_snapshots: BTreeSet<String>,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let home_guard = crate::config::TestHomeGuard::set(&home.path().canonicalize().unwrap());
        let db = Arc::new(Database::memory().unwrap());
        // Mirror startup before the first recorded preview, including restart tests.
        db.ensure_route_incarnation().unwrap();
        let prior_snapshots = list(None)
            .unwrap()
            .into_iter()
            .map(|entry| entry.snapshot_id)
            .collect();
        let previous_settings = settings::get_settings();
        let mut settings = previous_settings.clone();
        settings.skill_storage_location = SkillStorageLocation::FyAgent;
        settings::replace_settings_in_memory_for_test(settings);
        Self {
            _home_guard: home_guard,
            previous_settings,
            _home: home,
            db,
            prior_snapshots,
        }
    }

    fn install(&self, name: &str) -> String {
        let id = format!("local:{name}");
        write_skill(&Resource::resolve(name, None).unwrap(), name);
        self.db
            .save_skill(&InstalledSkill {
                id: id.clone(),
                directory: name.into(),
                name: name.into(),
                apps: SkillApps::default(),
                description: None,
                repo_owner: None,
                repo_name: None,
                repo_branch: None,
                readme_url: None,
                installed_at: 0,
                content_hash: None,
                updated_at: 0,
                path: None,
            })
            .unwrap();
        id
    }

    fn apps(&self, id: &str) -> SkillApps {
        self.db.get_installed_skill(id).unwrap().unwrap().apps
    }

    fn new_history(&self) -> Vec<ChangeSnapshotSummary> {
        list(None)
            .unwrap()
            .into_iter()
            .filter(|entry| !self.prior_snapshots.contains(&entry.snapshot_id))
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        settings::replace_settings_in_memory_for_test(self.previous_settings.clone());
    }
}

fn write_skill(path: &Path, name: &str) {
    fs::create_dir_all(path).unwrap();
    fs::write(path.join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
}

fn operation(id: &str, target: SkillTargetId, enabled: bool) -> BatchToggleOperation {
    BatchToggleOperation {
        id: id.into(),
        target: target.as_str().into(),
        enabled,
        expected_identity: None,
    }
}

#[test]
#[serial_test::serial]
fn mixed_targets_use_one_snapshot_and_confirm_every_conflict_before_undo() {
    use SkillTargetId::{Codex, QoderWork, WorkBuddy};
    let mut fixture = Fixture::new();
    let id = fixture.install("mixed");
    SkillService::toggle_target(&fixture.db, &id, &WorkBuddy, true).unwrap();
    let initial = fixture.new_history();
    assert_eq!(initial.len(), 1);
    fixture
        .prior_snapshots
        .insert(initial[0].snapshot_id.clone());
    let qoder = Resource::resolve("mixed", Some(QoderWork)).unwrap();
    let workbuddy = Resource::resolve("mixed", Some(WorkBuddy)).unwrap();
    let old_workbuddy = fs::read(workbuddy.join("SKILL.md")).unwrap();
    let operations = [
        operation(&id, WorkBuddy, false),
        operation(&id, Codex, false),
        operation(&id, QoderWork, true),
    ];
    let snapshot = apply_operations(&fixture.db, &operations).unwrap().unwrap();
    assert!(apply_operations(&fixture.db, &operations)
        .unwrap()
        .is_none());
    let history = fixture.new_history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].snapshot_id, snapshot);
    assert_eq!(history[0].action_type, "skill_batch_assign");
    assert_eq!(history[0].apps, ["qoderwork", "workbuddy"]);
    assert!(history[0].summary.contains("2 项"));
    assert!(qoder.exists());
    assert!(!workbuddy.exists());
    assert!(fixture.apps(&id).qoderwork);
    assert!(!fixture.apps(&id).workbuddy);

    let domain = SkillAssignmentDomain(&fixture.db);
    fs::write(qoder.join("SKILL.md"), "changed qoder").unwrap();
    let first = undo(&snapshot, false, None, &domain).unwrap();
    assert_eq!(first.status, "conflict");
    assert_eq!(
        first.conflict_paths,
        [crate::config::display_user_path(&qoder)]
    );

    write_skill(&workbuddy, "changed workbuddy");
    let later = undo(&snapshot, true, Some(&first.conflict_paths), &domain).unwrap();
    assert_eq!(later.status, "conflict");
    let mut expected = vec![
        crate::config::display_user_path(&qoder),
        crate::config::display_user_path(&workbuddy),
    ];
    expected.sort();
    assert_eq!(later.conflict_paths, expected);
    assert_eq!(
        fs::read_to_string(qoder.join("SKILL.md")).unwrap(),
        "changed qoder"
    );
    assert!(fs::read_to_string(workbuddy.join("SKILL.md"))
        .unwrap()
        .contains("changed workbuddy"));
    assert!(fixture.apps(&id).qoderwork);
    assert!(!fixture.apps(&id).workbuddy);

    fixture
        .db
        .change_skill_assignment_flag(&id, Codex, false, true)
        .unwrap();
    let receipt = undo(&snapshot, true, Some(&later.conflict_paths), &domain).unwrap();
    assert_eq!(receipt.status, "undone");
    assert!(!qoder.exists());
    assert_eq!(fs::read(workbuddy.join("SKILL.md")).unwrap(), old_workbuddy);
    let apps = fixture.apps(&id);
    assert!(apps.workbuddy && apps.codex && !apps.qoderwork);
}

#[test]
#[serial_test::serial]
fn observed_skill_is_adopted_once_for_two_new_targets() {
    use SkillTargetId::{QoderWork, TraeWork, WorkBuddy};
    let fixture = Fixture::new();
    let directory = "observed";
    let id = "local:observed";
    let observed = Resource::resolve(directory, Some(QoderWork)).unwrap();
    write_skill(&observed, "Observed");
    let input = fs::read(observed.join("SKILL.md")).unwrap();
    let snapshot = apply_operations(
        &fixture.db,
        &[
            operation(id, WorkBuddy, true),
            operation(id, QoderWork, true),
            operation(id, TraeWork, true),
        ],
    )
    .unwrap()
    .unwrap();
    let source = Resource::resolve(directory, None).unwrap();
    let trae = Resource::resolve(directory, Some(TraeWork)).unwrap();
    let workbuddy = Resource::resolve(directory, Some(WorkBuddy)).unwrap();
    for path in [&source, &trae, &workbuddy] {
        assert_eq!(fs::read(path.join("SKILL.md")).unwrap(), input);
    }
    let apps = fixture.apps(id);
    assert!(apps.qoderwork && apps.trae_work && apps.workbuddy);
    assert_eq!(fixture.new_history()[0].apps, ["trae-work", "workbuddy"]);

    let domain = SkillAssignmentDomain(&fixture.db);
    assert_eq!(
        undo(&snapshot, false, None, &domain).unwrap().status,
        "undone"
    );
    assert!(fixture.db.get_installed_skill(id).unwrap().is_none());
    assert_eq!(fs::read(observed.join("SKILL.md")).unwrap(), input);
    for path in [&source, &trae, &workbuddy] {
        assert!(!path.exists());
    }
}

#[test]
#[serial_test::serial]
fn a_colliding_target_directory_stops_the_entire_batch_before_writing() {
    use SkillTargetId::{QoderWork, WorkBuddy};
    let fixture = Fixture::new();
    let id = fixture.install("collision");
    let exclusion = Resource::resolve("collision", Some(WorkBuddy)).unwrap();
    fs::create_dir_all(&exclusion).unwrap();
    fs::write(exclusion.join("unrelated.txt"), "unowned").unwrap();

    let error = apply_operations(
        &fixture.db,
        &[
            operation(&id, QoderWork, true),
            operation(&id, WorkBuddy, true),
        ],
    )
    .unwrap_err();
    assert!(error.to_string().contains("无法确认归属"));
    assert_eq!(
        fs::read_to_string(exclusion.join("unrelated.txt")).unwrap(),
        "unowned"
    );
    assert!(!Resource::resolve("collision", Some(QoderWork))
        .unwrap()
        .exists());
    assert!(!fixture.apps(&id).qoderwork);
    assert!(!fixture.apps(&id).workbuddy);
    assert!(fixture.new_history().is_empty());
}

#[test]
#[serial_test::serial]
fn failed_compensation_retains_an_undoable_preimage() {
    use SkillTargetId::{QoderWork, WorkBuddy};
    let fixture = Fixture::new();
    let id = fixture.install("failed");
    fixture
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_forward BEFORE UPDATE OF enabled_workbuddy ON skills
         WHEN NEW.enabled_workbuddy=1
         BEGIN SELECT RAISE(ABORT,'rejected forward'); END;
         CREATE TRIGGER reject_compensation BEFORE UPDATE OF enabled_qoderwork ON skills
         WHEN OLD.enabled_qoderwork=1 AND NEW.enabled_qoderwork=0
         BEGIN SELECT RAISE(ABORT,'rejected compensation'); END;",
        )
        .unwrap();

    let changes = [
        operation(&id, WorkBuddy, true),
        operation(&id, QoderWork, true),
    ];
    let error = apply_operations(&fixture.db, &changes).unwrap_err();
    assert!(error.to_string().contains("未能恢复"));
    let history = fixture.new_history();
    assert_eq!(history.len(), 1);
    let snapshot = &history[0];
    assert!(error.to_string().contains(&snapshot.snapshot_id));
    assert!(snapshot.can_undo);
    assert!(fixture.apps(&id).qoderwork);
    assert!(!fixture.apps(&id).workbuddy);
    for target in [QoderWork, WorkBuddy] {
        assert!(!Resource::resolve("failed", Some(target)).unwrap().exists());
    }

    fixture
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_compensation;")
        .unwrap();
    let domain = SkillAssignmentDomain(&fixture.db);
    let receipt = undo(&snapshot.snapshot_id, false, None, &domain).unwrap();
    assert_eq!(receipt.status, "conflict");
    assert_eq!(
        receipt.conflict_paths,
        [crate::config::display_user_path(&database_path())]
    );
    let result = undo(
        &snapshot.snapshot_id,
        true,
        Some(&receipt.conflict_paths),
        &domain,
    )
    .unwrap();
    assert_eq!(result.status, "undone");
    assert!(!fixture.apps(&id).qoderwork);
    assert!(!fixture.apps(&id).workbuddy);

    let error = apply_operations(&fixture.db, &changes).unwrap_err();
    assert!(!error.to_string().contains("未能恢复"));
    let history = fixture.new_history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].snapshot_id, snapshot.snapshot_id);
    assert!(!fixture.apps(&id).qoderwork);
    assert!(!fixture.apps(&id).workbuddy);
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::serial]
fn recovery_can_remove_the_link_published_before_a_later_failure() {
    use crate::services::skill::SyncMethod;
    use std::os::unix::fs::symlink;
    use SkillTargetId::{Claude, WorkBuddy};
    let fixture = Fixture::new();
    let mut settings = settings::get_settings();
    settings.claude_config_dir = None;
    settings.skill_sync_method = SyncMethod::Symlink;
    settings::replace_settings_in_memory_for_test(settings);
    let id = fixture.install("link-recovery");
    let dest = Resource::resolve("link-recovery", Some(Claude)).unwrap();
    let root = dest.parent().unwrap().to_path_buf();
    let held_root = root.with_file_name("saved-skills");
    {
        let connection = fixture.db.conn.lock().unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER reject_forward BEFORE UPDATE OF enabled_workbuddy ON skills
             WHEN NEW.enabled_workbuddy=1
             BEGIN SELECT RAISE(ABORT,'rejected forward'); END;",
            )
            .unwrap();
        let root = root.clone();
        let held_root = held_root.clone();
        let mut moved = false;
        // The first SQLite write occurs after the Claude link's readback.
        // A linked ancestor temporarily blocks safe compensation of that link.
        connection.update_hook(Some(move |_, _: &str, table: &str, _: i64| {
            if !moved && table == "skills" && fs::rename(&root, &held_root).is_ok() {
                moved = true;
                let _ = symlink(&held_root, &root);
            }
        }));
    }
    let error = apply_operations(
        &fixture.db,
        &[
            operation(&id, Claude, true),
            operation(&id, WorkBuddy, true),
        ],
    )
    .unwrap_err();
    assert!(error.to_string().contains("未能恢复"));
    assert_eq!(fs::read_link(&root).unwrap(), held_root);
    fs::remove_file(&root).unwrap();
    fs::rename(&held_root, &root).unwrap();
    assert!(fs::symlink_metadata(&dest).unwrap().is_symlink());
    assert!(!fixture.apps(&id).claude);
    let history = fixture.new_history();
    let domain = SkillAssignmentDomain(&fixture.db);
    let result = undo(&history[0].snapshot_id, false, None, &domain).unwrap();
    assert_eq!(result.status, "undone");
    assert!(!dest.exists());
}

#[test]
#[serial_test::serial]
fn old_single_target_snapshot_still_undoes() {
    use SkillTargetId::WorkBuddy;
    let fixture = Fixture::new();
    let incarnation = fixture.db.ensure_route_incarnation().unwrap();
    let db_identity =
        crate::services::change_snapshot::business_database_identity(&fixture.db).unwrap();
    let id = fixture.install("legacy");
    fixture
        .db
        .change_skill_assignment_flag(&id, WorkBuddy, false, true)
        .unwrap();

    // Unbound legacy snapshot missing database_path / database_incarnation must be refused.
    let mut unbound_draft = SnapshotDraft::capture(
        "skills_batch_assign",
        "旧无代次批量分配",
        vec!["workbuddy".into()],
        vec![],
    )
    .unwrap();
    unbound_draft.add_affected_paths(&[database_path()]);
    let unbound = unbound_draft
        .publish(json!({
            "kind": "skillAssignment",
            "assignment": {
                "selection": {
                    "target": "workbuddy",
                    "rows": [{"id": id, "adopted": false, "directory": "legacy"}],
                    "paths": [],
                },
                "before": {"flags": [false], "trees": []},
                "after_flags": [true],
                "after_trees": [],
            },
        }))
        .unwrap()
        .unwrap();
    drop(unbound_draft);

    let domain = SkillAssignmentDomain(&fixture.db);
    assert!(matches!(
        undo(&unbound.snapshot_id, false, None, &domain),
        Err(AppError::Conflict(_))
    ));
    assert!(matches!(
        undo(&unbound.snapshot_id, true, None, &domain),
        Err(AppError::Conflict(_))
    ));
    assert!(fixture.apps(&id).workbuddy);

    // Same single-target schema with valid DB path + incarnation still undoes cleanly.
    let mut bound_draft = SnapshotDraft::capture(
        "skills_batch_assign",
        "单目标批量分配",
        vec!["workbuddy".into()],
        vec![],
    )
    .unwrap();
    bound_draft.add_affected_paths(&[database_path()]);
    let snapshot = bound_draft
        .publish(json!({
            "kind": "skillAssignment",
            "assignment": {
                "selection": {
                    "target": "workbuddy",
                    "rows": [{"id": id, "adopted": false, "directory": "legacy"}],
                    "paths": [],
                },
                "before": {"flags": [false], "trees": []},
                "after_flags": [true],
                "after_trees": [],
                "database_path": db_identity,
                "database_incarnation": incarnation,
            },
        }))
        .unwrap()
        .unwrap();
    drop(bound_draft);

    assert_eq!(
        undo(&snapshot.snapshot_id, false, None, &domain)
            .unwrap()
            .status,
        "undone"
    );
    assert!(!fixture.apps(&id).workbuddy);
}

fn create_dir_symlink(source: &Path, dest: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        std::os::unix::fs::symlink(source, dest)
    }
    #[cfg(target_os = "windows")]
    {
        std::os::windows::fs::symlink_dir(source, dest)
    }
}

fn remove_dir_symlink(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        fs::remove_file(path)
    }
    #[cfg(target_os = "windows")]
    {
        fs::remove_dir(path)
    }
}

fn can_create_dir_symlink(root: &Path) -> bool {
    let probe_src = root.join(".symlink-probe-src");
    let probe_dst = root.join(".symlink-probe-dst");
    let _ = fs::create_dir_all(&probe_src);
    let ok = match create_dir_symlink(&probe_src, &probe_dst) {
        Ok(()) => {
            let _ = remove_dir_symlink(&probe_dst);
            true
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::PermissionDenied
                || error.raw_os_error() == Some(1314) =>
        {
            false
        }
        Err(error) => panic!("unexpected symlink probe failure: {error}"),
    };
    let _ = fs::remove_dir_all(&probe_src);
    ok
}

fn enable_symlink_sync_for_test() {
    use crate::services::skill::SyncMethod;
    let mut settings = settings::get_settings();
    settings.claude_config_dir = None;
    settings.codex_config_dir = None;
    settings.skill_sync_method = SyncMethod::Symlink;
    settings::replace_settings_in_memory_for_test(settings);
}

#[test]
#[serial_test::serial]
fn observed_skill_adopted_with_symlink_undoes_and_compensates_in_dependency_order() {
    use SkillTargetId::{Claude, QoderWork};
    let fixture = Fixture::new();
    if !can_create_dir_symlink(fixture._home.path()) {
        return;
    }
    enable_symlink_sync_for_test();

    let directory = "adopted-symlink";
    let id = "local:adopted-symlink";
    let observed = Resource::resolve(directory, Some(QoderWork)).unwrap();
    write_skill(&observed, "Adopted Symlink");
    let input = fs::read(observed.join("SKILL.md")).unwrap();

    let snapshot = apply_operations(&fixture.db, &[operation(id, Claude, true)])
        .unwrap()
        .unwrap();
    let source = Resource::resolve(directory, None).unwrap();
    let claude = Resource::resolve(directory, Some(Claude)).unwrap();
    assert!(source.is_dir());
    assert!(fs::symlink_metadata(&claude)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read(claude.join("SKILL.md")).unwrap(), input);
    let apps = fixture.apps(id);
    assert!(apps.claude && apps.qoderwork);

    // Block DB deletion during undo so Selection::replace must compensate by
    // restoring SSOT first and recreating the Claude symlink second.
    fixture
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_skill_delete BEFORE DELETE ON skills
             BEGIN SELECT RAISE(ABORT, 'rejected delete'); END;",
        )
        .unwrap();
    let domain = SkillAssignmentDomain(&fixture.db);
    assert!(undo(&snapshot, false, None, &domain).is_err());
    assert!(source.is_dir());
    assert!(fs::symlink_metadata(&claude)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read(claude.join("SKILL.md")).unwrap(), input);
    assert!(fixture.db.get_installed_skill(id).unwrap().is_some());

    fixture
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_skill_delete;")
        .unwrap();
    assert_eq!(
        undo(&snapshot, false, None, &domain).unwrap().status,
        "undone"
    );
    assert!(fixture.db.get_installed_skill(id).unwrap().is_none());
    assert_eq!(fs::read(observed.join("SKILL.md")).unwrap(), input);
    assert!(!source.exists());
    assert!(fs::symlink_metadata(&claude).is_err());
}

#[test]
#[serial_test::serial]
fn adopted_skill_forward_failure_retains_ssot_when_link_rollback_fails() {
    use rusqlite::hooks::Action;
    use SkillTargetId::{Claude, QoderWork, WorkBuddy};

    let fixture = Fixture::new();
    if !can_create_dir_symlink(fixture._home.path()) {
        return;
    }
    enable_symlink_sync_for_test();

    let directory = "adopted-link-retained";
    let id = "local:adopted-link-retained";
    let observed = Resource::resolve(directory, Some(QoderWork)).unwrap();
    write_skill(&observed, "Adopted Link Retained");
    let input = fs::read(observed.join("SKILL.md")).unwrap();

    let source = Resource::resolve(directory, None).unwrap();
    let claude = Resource::resolve(directory, Some(Claude)).unwrap();
    let root = claude.parent().unwrap().to_path_buf();
    let held_root = root.with_file_name("saved-claude-skills");
    {
        let connection = fixture.db.conn.lock().unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER reject_workbuddy BEFORE UPDATE OF enabled_workbuddy ON skills
                 WHEN NEW.enabled_workbuddy=1
                 BEGIN SELECT RAISE(ABORT, 'rejected workbuddy'); END;",
            )
            .unwrap();
        let root = root.clone();
        let held_root = held_root.clone();
        let mut moved = false;
        // Wait for the UPDATE that records Claude's flag after adoption + symlink creation.
        connection.update_hook(Some(move |action, _: &str, table: &str, _: i64| {
            if !moved
                && action == Action::SQLITE_UPDATE
                && table == "skills"
                && fs::rename(&root, &held_root).is_ok()
            {
                moved = true;
                let _ = create_dir_symlink(&held_root, &root);
            }
        }));
    }

    let error = apply_operations(
        &fixture.db,
        &[operation(id, Claude, true), operation(id, WorkBuddy, true)],
    )
    .unwrap_err();
    assert!(error.to_string().contains("未能恢复"), "{error:#}");
    // Newly adopted SSOT must stay intact while the Claude symlink could not be removed.
    assert!(source.is_dir());

    remove_dir_symlink(&root).unwrap();
    fs::rename(&held_root, &root).unwrap();
    assert!(fs::symlink_metadata(&claude)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read(claude.join("SKILL.md")).unwrap(), input);
    assert!(fixture.db.get_installed_skill(id).unwrap().is_none());

    let history = fixture.new_history();
    assert_eq!(history.len(), 1);
    let domain = SkillAssignmentDomain(&fixture.db);
    let result = undo(&history[0].snapshot_id, false, None, &domain).unwrap();
    assert_eq!(result.status, "undone");
    assert!(fs::symlink_metadata(&claude).is_err());
    assert!(!source.exists());
    assert_eq!(fs::read(observed.join("SKILL.md")).unwrap(), input);
}

#[test]
#[serial_test::serial]
fn crash_after_symlink_creation_before_publish_remains_undoable_on_restart() {
    use SkillTargetId::{Claude, QoderWork};

    let fixture = Fixture::new();
    if !can_create_dir_symlink(fixture._home.path()) {
        return;
    }
    enable_symlink_sync_for_test();

    let directory = "crash-after-link";
    let id = "local:crash-after-link";
    let observed = Resource::resolve(directory, Some(QoderWork)).unwrap();
    write_skill(&observed, "Crash After Link");
    let input = fs::read(observed.join("SKILL.md")).unwrap();

    TEST_SIMULATE_CRASH_AFTER_FIRST_STEP.store(true, std::sync::atomic::Ordering::SeqCst);
    let err = apply_operations(&fixture.db, &[operation(id, Claude, true)]).unwrap_err();
    TEST_SIMULATE_CRASH_AFTER_FIRST_STEP.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(err.to_string().contains("simulated crash"), "{err:#}");

    let source = Resource::resolve(directory, None).unwrap();
    let claude = Resource::resolve(directory, Some(Claude)).unwrap();
    assert!(source.is_dir());
    assert!(fs::symlink_metadata(&claude)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(fixture.db.get_installed_skill(id).unwrap().is_some());

    let history = fixture.new_history();
    assert_eq!(history.len(), 1);
    assert!(history[0].can_undo);
    assert!(history[0].summary.starts_with("恢复中断操作"));

    let domain = SkillAssignmentDomain(&fixture.db);
    let first = undo(&history[0].snapshot_id, false, None, &domain).unwrap();
    assert_eq!(first.status, "conflict");
    assert!(first
        .conflict_paths
        .contains(&crate::config::display_user_path(&claude)));

    let undone = undo(
        &history[0].snapshot_id,
        true,
        Some(&first.conflict_paths),
        &domain,
    )
    .unwrap();
    assert_eq!(undone.status, "undone");
    assert!(fs::symlink_metadata(&claude).is_err());
    assert!(!source.exists());
    assert!(fixture.db.get_installed_skill(id).unwrap().is_none());
    assert_eq!(fs::read(observed.join("SKILL.md")).unwrap(), input);
}

#[test]
#[serial_test::serial]
fn expected_identity_rejects_drifted_skill_before_writing_and_accepts_current_view() {
    use SkillTargetId::{QoderWork, WorkBuddy};

    let fixture = Fixture::new();
    let id = fixture.install("identity-check");
    let observed = SkillService::get_all_installed(&fixture.db)
        .unwrap()
        .into_iter()
        .find(|item| item.id == id)
        .unwrap();
    let mut identity = serde_json::to_value(&observed).unwrap();
    identity.as_object_mut().unwrap().remove("apps");

    // Mutate the skill's content hash in DB before applying the stale preview.
    let mut updated = fixture.db.get_installed_skill(&id).unwrap().unwrap();
    updated.content_hash = Some("new-hash-v2".into());
    fixture.db.save_skill(&updated).unwrap();

    for stale in [identity.clone(), Value::String(identity.to_string())] {
        let err = apply_operations(
            &fixture.db,
            &[
                BatchToggleOperation {
                    id: id.clone(),
                    target: QoderWork.as_str().into(),
                    enabled: true,
                    expected_identity: Some(stale),
                },
                operation(&id, WorkBuddy, true),
            ],
        )
        .unwrap_err();
        assert!(
            matches!(err.downcast_ref::<AppError>(), Some(AppError::Conflict(_))),
            "expected Conflict error, got {err:#}"
        );
        assert!(!fixture.apps(&id).qoderwork);
        assert!(!fixture.apps(&id).workbuddy);
        assert!(!Resource::resolve("identity-check", Some(QoderWork))
            .unwrap()
            .exists());
        assert!(fixture.new_history().is_empty());
    }

    // Re-read the current view and confirm matching identity succeeds.
    let fresh = SkillService::get_all_installed(&fixture.db)
        .unwrap()
        .into_iter()
        .find(|item| item.id == id)
        .unwrap();
    let mut fresh_identity = serde_json::to_value(&fresh).unwrap();
    fresh_identity.as_object_mut().unwrap().remove("apps");
    let snapshot = apply_operations(
        &fixture.db,
        &[BatchToggleOperation {
            id: id.clone(),
            target: QoderWork.as_str().into(),
            enabled: true,
            expected_identity: Some(fresh_identity),
        }],
    )
    .unwrap();
    assert!(snapshot.is_some());
    assert!(fixture.apps(&id).qoderwork);
}

fn review_copy_mode() {
    let mut settings = settings::get_settings();
    settings.skill_sync_method = super::super::SyncMethod::Copy;
    settings::replace_settings_in_memory_for_test(settings);
}

#[test]
#[serial_test::serial]
fn review_499_single_preserves_hand_edited_copy_and_flag() {
    let f = Fixture::new();
    review_copy_mode();
    let id = f.install("single");
    let target = SkillTargetId::Claude;
    SkillService::toggle_target(&f.db, &id, &target, true).unwrap();
    let dest = Resource::resolve("single", Some(target))
        .unwrap()
        .join("notes.txt");
    fs::write(&dest, "local edits").unwrap();
    let result = SkillService::toggle_target(&f.db, &id, &target, false);
    assert!(result.is_err(), "disabled despite hand-edited projection");
    assert!(f.apps(&id).claude);
    assert_eq!(fs::read_to_string(dest).unwrap(), "local edits");
}

#[test]
#[serial_test::serial]
fn review_499_ids_batch_rejects_drift_before_changing_any_row() {
    let f = Fixture::new();
    review_copy_mode();
    let ids = [f.install("aaa"), f.install("zzz")];
    let target = SkillTargetId::Claude;
    apply(&f.db, &ids, target, true).unwrap();
    let dest = Resource::resolve("zzz", Some(target))
        .unwrap()
        .join("SKILL.md");
    fs::write(&dest, "local edits").unwrap();
    let before = f.new_history().len();
    assert!(
        apply(&f.db, &ids, target, false).is_err(),
        "accepted edited copy"
    );
    assert_eq!(f.new_history().len(), before);
    assert!(ids.iter().all(|id| f.apps(id).claude));
    assert_eq!(fs::read_to_string(dest).unwrap(), "local edits");
    assert!(Resource::resolve("aaa", Some(target)).unwrap().exists());
}

#[test]
#[serial_test::serial]
fn review_499_disable_undo_rejects_new_source_and_never_restores_stale_copy() {
    let f = Fixture::new();
    review_copy_mode();
    let id = f.install("guard");
    let target = SkillTargetId::Claude;
    let source = Resource::resolve("guard", None).unwrap();
    let dest = Resource::resolve("guard", Some(target)).unwrap();
    fs::write(source.join("readme"), "v1").unwrap();
    SkillService::toggle_target(&f.db, &id, &target, true).unwrap();
    let snapshot = apply(&f.db, std::slice::from_ref(&id), target, false)
        .unwrap()
        .unwrap();
    assert!(!dest.exists());
    fs::write(source.join("readme"), "v2").unwrap();
    let domain = SkillAssignmentDomain(&f.db);
    let receipt = undo(&snapshot, false, None, &domain).unwrap();
    assert_eq!(receipt.status, "conflict");
    assert_eq!(
        receipt.conflict_paths,
        [crate::config::display_user_path(&source)]
    );
    let forced = undo(&snapshot, true, Some(&receipt.conflict_paths), &domain);
    assert!(!forced.is_ok_and(|result| result.status == "undone"));
    assert!(!dest.exists());
    assert!(!f.apps(&id).claude);
    assert_eq!(fs::read_to_string(source.join("readme")).unwrap(), "v2");
    fs::write(source.join("readme"), "v1").unwrap();
    assert_eq!(
        undo(&snapshot, false, None, &domain).unwrap().status,
        "undone"
    );
    assert_eq!(fs::read_to_string(dest.join("readme")).unwrap(), "v1");
    assert!(f.apps(&id).claude);
}

#[test]
#[serial_test::serial]
fn review_499_sync_does_not_create_a_preconfigured_application_root() {
    let f = Fixture::new();
    let id = f.install("deferred");
    let target = SkillTargetId::Gemini;
    // Even legacy sync flags must not create a missing application root.
    let dest = Resource::resolve("deferred", Some(target)).unwrap();
    let root = dest.parent().unwrap().parent().unwrap();
    f.db.change_skill_assignment_flag(&id, target, false, true)
        .unwrap();
    assert!(f.apps(&id).gemini);
    assert!(!root.exists());
    SkillService::sync_to_target(&f.db, &target).unwrap();
    assert!(!root.exists(), "sync created absent Gemini root");
    assert!(f.apps(&id).gemini);
}

#[test]
#[serial_test::serial]
fn review_499_adoption_accepts_only_the_verified_source_migration() {
    let f = Fixture::new();
    review_copy_mode();
    let source = Resource::resolve("demo", Some(SkillTargetId::Claude)).unwrap();
    write_skill(&source, "demo");
    let skill = SkillService::get_all_installed(&f.db)
        .unwrap()
        .pop()
        .unwrap();
    let mut cell = operation(&skill.id, SkillTargetId::Codex, true);
    let mut expected = json!(&skill);
    expected["sourceRevision"] = json!(SkillService::assignment_source_revision(&skill).unwrap());
    cell.expected_identity = Some(expected);
    let ops = [cell];
    let _tx = transaction_lock().unwrap();
    let _guard = skill_state_write_guard();
    let before = observe(&f.db, &ops, false).unwrap();
    assert_eq!(before.drift, [false]);
    assert!(apply_locked(&f.db, &ops, &before, None).unwrap().is_some());
    let after = observe_after(&f.db, &ops, false, &before).unwrap();
    drop(_guard);
    drop(_tx);
    assert_eq!(after.changes, [false]);
    assert_eq!(after.drift, [false]);
    let drifted = || observe_after(&f.db, &ops, false, &before).unwrap().drift;
    fs::write(source.join(".new"), "edited outside").unwrap();
    assert_eq!(drifted(), [true]);
    fs::remove_file(source.join(".new")).unwrap();
    let mut row = f.db.get_installed_skill(&skill.id).unwrap().unwrap();
    row.name.push_str("-renamed");
    f.db.save_skill(&row).unwrap();
    assert_eq!(drifted(), [true]);
}

#[test]
#[serial_test::serial]
fn review_499_revision_covers_non_manifest_and_hidden_files_without_writing() {
    let f = Fixture::new();
    let id = f.install("rev");
    let source = Resource::resolve("rev", None).unwrap();
    let skill = SkillService::get_all_installed(&f.db)
        .unwrap()
        .pop()
        .unwrap();
    let initial = SkillService::assignment_source_revision(&skill).unwrap();
    let mut expected = json!(&skill);
    expected["sourceRevision"] = json!(initial);
    let mut op = operation(&id, SkillTargetId::Codex, true);
    op.expected_identity = Some(expected);
    let ops = [op];
    for file in ["other.md", ".hidden"] {
        fs::write(source.join(file), "different").unwrap();
        assert_ne!(
            SkillService::assignment_source_revision(&skill).unwrap(),
            initial
        );
        assert_eq!(observe(&f.db, &ops, false).unwrap().drift, [true]);
        assert!(apply_operations(&f.db, &ops).is_err());
        assert!(!f.apps(&id).codex);
        assert!(!Resource::resolve("rev", Some(SkillTargetId::Codex))
            .unwrap()
            .exists());
        fs::remove_file(source.join(file)).unwrap();
    }
    assert!(f.new_history().is_empty());
}

#[test]
#[serial_test::serial]
fn review_499_storage_migration_preserves_absent_gemini_and_existing_claude() {
    let f = Fixture::new();
    review_copy_mode();
    let id = f.install("deferred-migration");
    let gemini = Resource::resolve("deferred-migration", Some(SkillTargetId::Gemini)).unwrap();
    let claude = Resource::resolve("deferred-migration", Some(SkillTargetId::Claude)).unwrap();
    let root = gemini.parent().unwrap().parent().unwrap();
    fs::create_dir_all(claude.parent().unwrap().parent().unwrap()).unwrap();
    for target in [SkillTargetId::Gemini, SkillTargetId::Claude] {
        f.db.change_skill_assignment_flag(&id, target, false, true)
            .unwrap();
    }
    assert!(!root.exists());
    let result = SkillService::migrate_storage(&f.db, SkillStorageLocation::Unified).unwrap();
    assert_eq!(result.migrated_count, 1);
    assert!(claude.join("SKILL.md").is_file());
    assert!(!root.exists());
    assert!(f.apps(&id).gemini);
    assert_eq!(
        observe(
            &f.db,
            &[operation(&id, SkillTargetId::Gemini, false)],
            false
        )
        .unwrap()
        .drift,
        [true]
    );
}

#[test]
#[serial_test::serial]
fn review_499_auto_workbuddy_to_opencode_copy_can_be_toggled_twice() {
    use SkillTargetId::{OpenCode, WorkBuddy};
    let f = Fixture::new();
    settings::replace_settings_in_memory_for_test(settings::AppSettings::default());
    assert_eq!(
        settings::get_skill_sync_method(),
        super::super::SyncMethod::Auto
    );

    let directory = "auto-roundtrip";
    let id = "local:auto-roundtrip";
    let source = Resource::resolve(directory, Some(WorkBuddy)).unwrap();
    let dest = Resource::resolve(directory, Some(OpenCode)).unwrap();
    let managed = Resource::resolve(directory, None).unwrap();
    write_skill(&source, "Auto Roundtrip");
    fs::write(source.join("prompt.md"), "WorkBuddy original").unwrap();
    let original = SkillService::scan_vendor_tree(&source).unwrap();
    assert!(f.db.get_installed_skill(id).unwrap().is_none());

    for enabled in [true, false, true, false] {
        let ops = [operation(id, OpenCode, enabled)];
        let before = observe(&f.db, &ops, false).unwrap();
        assert_eq!(before.changes, [true]);
        assert_eq!(before.drift, [false]);
        SkillService::toggle_target(&f.db, id, &OpenCode, enabled).unwrap();
        let after = observe_after(&f.db, &ops, false, &before).unwrap();
        assert_eq!(after.changes, [false]);
        assert_eq!(after.drift, [false]);
        let apps = f.apps(id);
        assert!(apps.workbuddy);
        assert_eq!(apps.opencode, enabled);
        assert_eq!(SkillService::scan_vendor_tree(&source).unwrap(), original);
        assert!(original.has_same_content(&SkillService::scan_vendor_tree(&managed).unwrap()));
        if enabled {
            assert!(fs::symlink_metadata(&dest).unwrap().is_dir());
            assert!(!SkillService::observed_read_only_targets(directory)
                .contains(&OpenCode.as_str().to_owned()));
            assert!(original.has_same_content(&SkillService::scan_vendor_tree(&dest).unwrap()));
        } else {
            assert_eq!(
                fs::symlink_metadata(&dest).unwrap_err().kind(),
                std::io::ErrorKind::NotFound
            );
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
#[serial_test::serial]
fn review_499_auto_preserves_explicit_symlink_and_its_read_only_protection() {
    let f = Fixture::new();
    enable_symlink_sync_for_test();
    let id = f.install("auto-link");
    let target = SkillTargetId::Codex;
    let ops = [operation(&id, target, true)];
    let before = observe(&f.db, &ops, false).unwrap();
    let snapshot = apply_operations(&f.db, &ops).unwrap().unwrap();
    let after = observe_after(&f.db, &ops, false, &before).unwrap();
    assert_eq!(after.changes, [false]);
    assert_eq!(after.drift, [false]);
    let dest = Resource::resolve("auto-link", Some(target)).unwrap();
    let source = Resource::resolve("auto-link", None).unwrap();
    assert_eq!(fs::read_link(&dest).unwrap(), source);
    let mut settings = settings::get_settings();
    settings.skill_sync_method = super::super::SyncMethod::Auto;
    settings::replace_settings_in_memory_for_test(settings);
    SkillService::sync_to_target(&f.db, &target).unwrap();
    assert!(SkillService::observed_read_only_targets("auto-link").contains(&"codex".to_owned()));
    assert!(SkillService::toggle_target(&f.db, &id, &target, false).is_err());
    assert_eq!(fs::read_link(&dest).unwrap(), source);
    assert!(f.apps(&id).codex);
    assert_eq!(
        undo(&snapshot, false, None, &SkillAssignmentDomain(&f.db))
            .unwrap()
            .status,
        "undone"
    );
    assert!(fs::symlink_metadata(&dest).is_err());
}

#[test]
#[serial_test::serial]
fn review_499_skill_copy_force_rejects_a_second_edit_at_the_same_path() {
    let f = Fixture::new();
    review_copy_mode();
    let id = f.install("review-copy");
    let target = SkillTargetId::Claude;
    let path = Resource::resolve("review-copy", Some(target))
        .unwrap()
        .join("SKILL.md");
    let snapshot = apply_operations(&f.db, &[operation(&id, target, true)])
        .unwrap()
        .unwrap();
    let domain = SkillAssignmentDomain(&f.db);
    fs::write(&path, "first edit").unwrap();
    let first = undo(&snapshot, false, None, &domain).unwrap();
    assert_eq!(first.status, "conflict");
    fs::write(&path, "second edit").unwrap();
    let second = undo(&snapshot, true, Some(&first.conflict_paths), &domain).unwrap();
    assert_eq!(second.status, "conflict");
    assert_eq!(fs::read_to_string(&path).unwrap(), "second edit");
    // The replacement prompt was lost. The original authorization cannot
    // silently adopt the newer edit when the user retries.
    let replay = undo(&snapshot, true, Some(&first.conflict_paths), &domain).unwrap();
    assert_eq!(replay.status, "conflict");
    assert_eq!(fs::read_to_string(&path).unwrap(), "second edit");
    assert!(f.apps(&id).claude);
}

#[test]
#[serial_test::serial]
fn review_499_skill_copy_undo_rejects_identical_newer_owner() {
    let f = Fixture::new();
    review_copy_mode();
    let id = f.install("owner-copy");
    let target = SkillTargetId::Claude;
    let path = Resource::resolve("owner-copy", Some(target))
        .unwrap()
        .join("SKILL.md");
    let change = |on| {
        apply_operations(&f.db, &[operation(&id, target, on)])
            .unwrap()
            .unwrap()
    };
    let first = change(true);
    let original = fs::read(&path).unwrap();
    change(false);
    change(true);
    let domain = SkillAssignmentDomain(&f.db);
    let conflict = undo(&first, false, None, &domain).unwrap();
    assert_eq!(conflict.status, "conflict");
    assert_eq!(
        undo(&first, true, Some(&conflict.conflict_paths), &domain)
            .unwrap()
            .status,
        "conflict"
    );
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(f.apps(&id).claude);
}

#[path = "preference_tests.rs"]
mod preference_tests;

#[test]
#[serial_test::serial]
fn review_499_skill_copy_requires_the_latest_reopened_prompt() {
    use crate::services::change_snapshot::undo_reviewed;
    let f = Fixture::new();
    review_copy_mode();
    let id = f.install("prompt-copy");
    let target = SkillTargetId::Claude;
    let path = Resource::resolve("prompt-copy", Some(target))
        .unwrap()
        .join("SKILL.md");
    let snapshot = apply_operations(&f.db, &[operation(&id, target, true)])
        .unwrap()
        .unwrap();
    let domain = SkillAssignmentDomain(&f.db);
    fs::write(&path, "first").unwrap();
    let first = undo(&snapshot, false, None, &domain).unwrap();
    let click = |token: &str| {
        undo_reviewed(
            &snapshot,
            true,
            Some(&first.conflict_paths),
            Some(token),
            &domain,
        )
        .unwrap()
    };
    let old = first.conflict_review_id.as_deref().unwrap();
    fs::write(&path, "second").unwrap();
    let blocked = click(old);
    assert_eq!(blocked.status, "conflict");
    assert_ne!(blocked.conflict_review_id, first.conflict_review_id);
    assert_eq!(click(old).status, "conflict");
    assert_eq!(fs::read_to_string(&path).unwrap(), "second");
    let reopened = undo(&snapshot, false, None, &domain).unwrap();
    let approved = click(reopened.conflict_review_id.as_deref().unwrap());
    assert_eq!(approved.status, "undone");
    assert!(approved.conflict_review_id.is_none());
    assert!(!path.exists());
}

#[test]
#[serial_test::serial]
fn fix490_skill_snapshot_rejects_undo_after_database_incarnation_rotation() {
    use crate::services::snapshot_domains::ManagedSnapshotDomain;
    use crate::store::AppState;
    use SkillTargetId::WorkBuddy;

    let fixture = Fixture::new();
    let id = fixture.install("incarnation-skill");
    let dest = Resource::resolve("incarnation-skill", Some(WorkBuddy)).unwrap();
    let snapshot = apply_operations(&fixture.db, &[operation(&id, WorkBuddy, true)])
        .unwrap()
        .unwrap();
    assert!(fixture.apps(&id).workbuddy);
    assert!(dest.is_dir());

    // Simulate a whole-DB restore at the same file path rotating ROUTE_INCARNATION.
    let rotated = uuid::Uuid::new_v4().to_string();
    fixture
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            [Database::ROUTE_INCARNATION, rotated.as_str()],
        )
        .unwrap();

    let state = AppState::new(Arc::clone(&fixture.db));
    let domain = ManagedSnapshotDomain(&state);
    assert!(matches!(
        undo(&snapshot, false, None, &domain),
        Err(AppError::Conflict(_))
    ));
    let confirmed = vec![
        crate::config::display_user_path(&database_path()),
        crate::config::display_user_path(&dest),
    ];
    assert!(matches!(
        undo(&snapshot, true, Some(&confirmed), &domain),
        Err(AppError::Conflict(_))
    ));
    // Database flag and target projection must remain untouched.
    assert!(fixture.apps(&id).workbuddy);
    assert!(dest.is_dir());
}

#[test]
#[serial_test::serial]
fn fix490_tree_replace_readback_failure_restores_original_and_allows_retry() {
    use super::super::assignment_tree::set_replace_readback_hook_for_test;
    use SkillTargetId::WorkBuddy;

    let fixture = Fixture::new();
    let id = fixture.install("readback-restore");
    let dest = Resource::resolve("readback-restore", Some(WorkBuddy)).unwrap();
    // Enable first, then disable to get a snapshot that restores a directory from Missing,
    // and also test replacing an existing user-edited directory via forced undo.
    SkillService::toggle_target(&fixture.db, &id, &WorkBuddy, true).unwrap();
    let snapshot = apply_operations(&fixture.db, &[operation(&id, WorkBuddy, false)])
        .unwrap()
        .unwrap();
    assert!(!dest.exists());

    // User creates a precious manual copy at dest before forcing undo.
    write_skill(&dest, "precious-user-copy");
    fs::write(dest.join("precious.txt"), "keep-me").unwrap();

    let domain = SkillAssignmentDomain(&fixture.db);
    let conflict = undo(&snapshot, false, None, &domain).unwrap();
    assert_eq!(conflict.status, "conflict");

    // Case 1: transient readback error after rename(new, path) must move `old`
    // back to `path` cleanly, leave no scratch leftovers, and allow clean retry.
    set_replace_readback_hook_for_test(Some(Box::new(|_| {
        Err(anyhow!("injected transient readback error"))
    })));
    let failed = undo(&snapshot, true, Some(&conflict.conflict_paths), &domain);
    set_replace_readback_hook_for_test(None);
    assert!(failed.is_err());
    assert_eq!(
        fs::read_to_string(dest.join("precious.txt")).unwrap(),
        "keep-me"
    );
    assert!(!fixture.apps(&id).workbuddy);
    let parent = dest.parent().unwrap();
    let leftovers: Vec<_> = fs::read_dir(parent)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".fyagent-undo-")
        })
        .collect();
    assert!(leftovers.is_empty(), "clean rollback should remove scratch");

    // Case 2 (Repro 4G): concurrent write mutates `path` right after rename(new, path)
    // so readback observes drift -> `old` (precious) is restored to `path` AND the
    // drifted write is preserved under `.fyagent-undo-*/failed`.
    set_replace_readback_hook_for_test(Some(Box::new(|target| {
        fs::write(target.join("raced.txt"), "external-concurrent-write")?;
        Ok(())
    })));
    let raced = undo(&snapshot, true, Some(&conflict.conflict_paths), &domain);
    set_replace_readback_hook_for_test(None);
    assert!(raced.is_err());
    assert_eq!(
        fs::read_to_string(dest.join("precious.txt")).unwrap(),
        "keep-me"
    );
    assert!(!dest.join("raced.txt").exists());
    let preserved: Vec<_> = fs::read_dir(parent)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".fyagent-undo-")
        })
        .collect();
    assert_eq!(preserved.len(), 1);
    assert_eq!(
        fs::read_to_string(preserved[0].path().join("failed").join("raced.txt")).unwrap(),
        "external-concurrent-write"
    );
    let _ = fs::remove_dir_all(preserved[0].path());

    // After transient failure, retrying forced undo with current confirmation succeeds.
    let retry_conflict = undo(&snapshot, false, None, &domain).unwrap();
    assert_eq!(retry_conflict.status, "conflict");
    let undone = undo(
        &snapshot,
        true,
        Some(&retry_conflict.conflict_paths),
        &domain,
    )
    .unwrap();
    assert_eq!(undone.status, "undone");
    assert!(fixture.apps(&id).workbuddy);
    assert!(!dest.join("precious.txt").exists());
}

#[test]
#[serial_test::serial]
fn fix490_tree_replace_missing_target_keeps_old_on_concurrent_creation() {
    use super::super::assignment_tree::set_replace_readback_hook_for_test;
    use SkillTargetId::WorkBuddy;

    let fixture = Fixture::new();
    let id = fixture.install("missing-race");
    let dest = Resource::resolve("missing-race", Some(WorkBuddy)).unwrap();
    let snapshot = apply_operations(&fixture.db, &[operation(&id, WorkBuddy, true)])
        .unwrap()
        .unwrap();
    fs::write(dest.join("precious.txt"), "do-not-lose").unwrap();

    let domain = SkillAssignmentDomain(&fixture.db);
    let conflict = undo(&snapshot, false, None, &domain).unwrap();
    assert_eq!(conflict.status, "conflict");

    // During undo back to Missing, another process creates a new directory at `dest`
    // after `old` was moved into scratch. Must neither overwrite the new directory
    // nor destroy `scratch/old`.
    set_replace_readback_hook_for_test(Some(Box::new(|target| {
        fs::create_dir_all(target)?;
        fs::write(target.join("newcomer.txt"), "brand-new")?;
        Ok(())
    })));
    let err = undo(&snapshot, true, Some(&conflict.conflict_paths), &domain);
    set_replace_readback_hook_for_test(None);
    assert!(err.is_err());
    assert_eq!(
        fs::read_to_string(dest.join("newcomer.txt")).unwrap(),
        "brand-new"
    );
    let parent = dest.parent().unwrap();
    let preserved: Vec<_> = fs::read_dir(parent)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".fyagent-undo-")
        })
        .collect();
    assert_eq!(preserved.len(), 1);
    assert_eq!(
        fs::read_to_string(preserved[0].path().join("old").join("precious.txt")).unwrap(),
        "do-not-lose"
    );
    let _ = fs::remove_dir_all(preserved[0].path());
}

#[test]
#[serial_test::serial]
fn fix490_batch_snapshot_budget_preflights_before_writing_any_target_or_db() {
    use super::super::assignment_tree::TestBatchLimitGuard;
    use SkillTargetId::{QoderWork, WorkBuddy};

    let fixture = Fixture::new();
    let id = fixture.install("budget-check");
    let source = Resource::resolve("budget-check", None).unwrap();
    fs::write(source.join("payload.txt"), vec![b'x'; 2048]).unwrap();

    // Limit allows 1 copy (before is Missing = 0), but enabling 2 copy targets
    // projects after_size > limit and must abort BEFORE any disk/DB/snapshot write.
    let single_size = Tree::estimate_stored_size(&source, &source).unwrap();
    let _limit = TestBatchLimitGuard::set(single_size + 32);

    let err = apply_operations(
        &fixture.db,
        &[
            operation(&id, QoderWork, true),
            operation(&id, WorkBuddy, true),
        ],
    )
    .unwrap_err();
    assert!(err.to_string().contains("64 MiB"), "{err:#}");
    assert!(!Resource::resolve("budget-check", Some(QoderWork))
        .unwrap()
        .exists());
    assert!(!Resource::resolve("budget-check", Some(WorkBuddy))
        .unwrap()
        .exists());
    assert!(!fixture.apps(&id).qoderwork);
    assert!(!fixture.apps(&id).workbuddy);
    assert!(fixture.new_history().is_empty());

    // Enabling a single target fits within budget and still succeeds cleanly.
    let ok = apply_operations(&fixture.db, &[operation(&id, WorkBuddy, true)]).unwrap();
    assert!(ok.is_some());
    assert!(fixture.apps(&id).workbuddy);
}
