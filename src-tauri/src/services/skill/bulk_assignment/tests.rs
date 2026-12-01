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
    let fixture = Fixture::new();
    let id = fixture.install("mixed");
    SkillService::toggle_target(&fixture.db, &id, &WorkBuddy, true).unwrap();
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
    let id = fixture.install("legacy");
    fixture
        .db
        .change_skill_assignment_flag(&id, WorkBuddy, false, true)
        .unwrap();
    let mut draft = SnapshotDraft::capture(
        "skills_batch_assign",
        "旧批量分配",
        vec!["workbuddy".into()],
        vec![],
    )
    .unwrap();
    draft.add_affected_paths(&[database_path()]);
    let snapshot = draft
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
    drop(draft);

    let domain = SkillAssignmentDomain(&fixture.db);
    assert_eq!(
        undo(&snapshot.snapshot_id, false, None, &domain)
            .unwrap()
            .status,
        "undone"
    );
    assert!(!fixture.apps(&id).workbuddy);
}
