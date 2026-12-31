use super::*;

#[test]
#[serial_test::serial]
fn toggle_copy_only_workbuddy_then_unassign_removes_dest() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    let db = Arc::new(Database::memory().expect("memory db"));
    write_skill(
        &SkillService::get_ssot_dir()
            .expect("ssot")
            .join("humanizer"),
        "humanizer",
    );
    db.save_skill(&poisoned_skill(
        "skillhub:unclecheng-reduce-ai-perception-v2",
        "humanizer",
    ))
    .expect("seed skill");

    SkillService::toggle_target(
        &db,
        "skillhub:unclecheng-reduce-ai-perception-v2",
        &SkillTargetId::WorkBuddy,
        true,
    )
    .expect("assign workbuddy");
    let dest = SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
        .expect("workbuddy dir")
        .join("humanizer");
    assert!(
        dest.join("SKILL.md").is_file(),
        "WorkBuddy copy-only dest must exist after assign"
    );
    let source = SkillService::get_ssot_dir().unwrap().join("humanizer");
    fs::write(source.join("notes.txt"), "managed update").unwrap();
    SkillService::sync_to_target(&db, &SkillTargetId::WorkBuddy).unwrap();
    assert_eq!(fs::read(dest.join("notes.txt")).unwrap(), b"managed update");

    SkillService::toggle_target(
        &db,
        "skillhub:unclecheng-reduce-ai-perception-v2",
        &SkillTargetId::WorkBuddy,
        false,
    )
    .expect("unassign workbuddy");
    assert!(
        !dest.exists(),
        "WorkBuddy dest must be removed after unassign"
    );
    let stored = db
        .get_installed_skill("skillhub:unclecheng-reduce-ai-perception-v2")
        .expect("db")
        .expect("row");
    assert!(!stored.apps.workbuddy);
}

#[test]
#[serial_test::serial]
fn enabling_unassigned_skill_preserves_unowned_target_paths() {
    let temp = tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let directory = "unassigned";
    let id = "local:unassigned";
    write_skill(
        &SkillService::get_ssot_dir().unwrap().join(directory),
        "Managed",
    );
    db.save_skill(&poisoned_skill(id, directory)).unwrap();

    let claude = SkillService::get_target_skills_dir(&SkillTargetId::Claude)
        .unwrap()
        .join(directory);
    fs::create_dir_all(&claude).unwrap();
    let notes = claude.join("notes.txt");
    fs::write(&notes, b"unmanaged directory without a manifest").unwrap();
    let error = SkillService::toggle_app(&db, id, &AppType::Claude, true).unwrap_err();
    assert!(
        error.to_string().contains("目标位置已有同名文件或目录"),
        "{error:#}"
    );
    assert_eq!(
        fs::read(&notes).unwrap(),
        b"unmanaged directory without a manifest"
    );
    assert!(!claude.join("SKILL.md").exists());

    let target = SkillTargetId::WorkBuddy;
    let workbuddy = SkillService::get_target_skills_dir(&target)
        .unwrap()
        .join(directory);
    fs::create_dir_all(workbuddy.parent().unwrap()).unwrap();
    fs::write(&workbuddy, b"file from another tool").unwrap();
    let error = SkillService::toggle_target(&db, id, &target, true).unwrap_err();
    assert!(
        error.to_string().contains("目标位置已有同名文件或目录"),
        "{error:#}"
    );
    assert_eq!(fs::read(&workbuddy).unwrap(), b"file from another tool");
    assert!(db.get_installed_skill(id).unwrap().unwrap().apps.is_empty());
}

#[test]
#[cfg(target_os = "macos")]
#[serial_test::serial]
fn enabling_target_uses_existing_link_to_exact_ssot_skill() {
    let temp = tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let directory = "already-linked";
    let id = "local:already-linked";
    let target = SkillTargetId::Claude;
    let source = SkillService::get_ssot_dir().unwrap().join(directory);
    write_skill(&source, "Managed");
    db.save_skill(&poisoned_skill(id, directory)).unwrap();
    let dest = SkillService::get_target_skills_dir(&target)
        .unwrap()
        .join(directory);
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&source, &dest).unwrap();

    SkillService::toggle_target(&db, id, &target, true).unwrap();
    assert_eq!(fs::read_link(&dest).unwrap(), source);
    assert!(db.get_installed_skill(id).unwrap().unwrap().apps.claude);
}

#[test]
#[serial_test::serial]
fn disabling_and_bulk_sync_preserve_external_and_edited_skill_directories() {
    let temp = tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    for (target, directory) in [
        (SkillTargetId::Claude, "external"),
        (SkillTargetId::WorkBuddy, "edited-copy"),
    ] {
        let id = format!("local:{directory}");
        let source = SkillService::get_ssot_dir().unwrap().join(directory);
        write_skill(&source, "Managed");
        let dest = SkillService::get_target_skills_dir(&target)
            .unwrap()
            .join(directory);
        let mut skill = poisoned_skill(&id, directory);
        skill.apps.set_enabled_for_target(&target, true);
        db.save_skill(&skill).unwrap();
        if target.requires_copy() {
            SkillService::sync_to_app_dir(directory, &target).unwrap();
            // A hidden user file is invisible to the legacy update hash.
            fs::write(dest.join(".notes"), [0, 255]).unwrap();
        } else {
            write_skill(&dest, "User-created");
        }
        let original = SkillService::scan_vendor_tree(&dest).unwrap();
        let error = SkillService::toggle_target(&db, &id, &target, false).unwrap_err();
        assert!(matches!(
            error.downcast_ref::<crate::error::AppError>(),
            Some(crate::error::AppError::Conflict(_))
        ));
        assert_eq!(original, SkillService::scan_vendor_tree(&dest).unwrap());
        assert!(db
            .get_installed_skill(&id)
            .unwrap()
            .unwrap()
            .apps
            .is_enabled_for_target(&target));
        SkillService::sync_to_target(&db, &target).unwrap();
        assert_eq!(original, SkillService::scan_vendor_tree(&dest).unwrap());
    }
}

#[test]
#[serial_test::serial]
fn disabling_observed_only_skill_preserves_original_without_adopting_it() {
    let temp = tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let target = SkillTargetId::WorkBuddy;
    let dest = SkillService::get_target_skills_dir(&target)
        .unwrap()
        .join("mine");
    write_skill(&dest, "Mine");
    let original = SkillService::scan_vendor_tree(&dest).unwrap();
    assert!(SkillService::toggle_target(&db, "local:mine", &target, false).is_err());
    assert_eq!(original, SkillService::scan_vendor_tree(&dest).unwrap());
    assert!(db.get_installed_skill("local:mine").unwrap().is_none());
    assert!(!SkillService::get_ssot_dir().unwrap().join("mine").exists());
}

const V2_SKILL_TARGETS: [SkillTargetId; 7] = [
    SkillTargetId::QoderWork,
    SkillTargetId::TraeWork,
    SkillTargetId::WorkBuddy,
    SkillTargetId::GrokBuild,
    SkillTargetId::Codex,
    SkillTargetId::Claude,
    SkillTargetId::OpenCode,
];

#[test]
#[serial_test::serial]
fn toggle_every_v2_skill_target_preserves_copy_roundtrip_and_owned_links() {
    struct SettingsGuard(crate::settings::AppSettings);
    impl Drop for SettingsGuard {
        fn drop(&mut self) {
            let _ = crate::settings::update_settings(self.0.clone());
        }
    }
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    assert!(crate::config::get_app_config_dir().starts_with(temp.path()));
    // Restore the process-local settings while the isolated home is active.
    let saved = crate::settings::get_settings();
    let _settings_guard = SettingsGuard(saved.clone());
    let db = Arc::new(Database::memory().expect("memory db"));

    for method in [SyncMethod::Copy, SyncMethod::Symlink] {
        let settings = crate::settings::AppSettings {
            skill_sync_method: method,
            skill_storage_location: SkillStorageLocation::FyAgent,
            ..crate::settings::AppSettings::default()
        };
        crate::settings::update_settings(settings).expect("isolated sync method");
        for target in V2_SKILL_TARGETS {
            let directory = format!("roundtrip-{}", target.as_str().replace('-', "_"));
            let source = SkillService::get_ssot_dir().expect("ssot").join(&directory);
            let target_root = SkillService::get_target_skills_dir(&target).expect("target dir");
            assert!(source.starts_with(temp.path()));
            assert!(target_root.starts_with(temp.path()));
            write_skill(&source, &directory);
            let id = format!("local:{directory}");
            db.save_skill(&poisoned_skill(&id, &directory))
                .expect("seed skill");

            // Symlink mode must create a real link or fail this fixture;
            // Auto's privilege-dependent fallback must not hide the contract.
            SkillService::toggle_target(&db, &id, &target, true).unwrap_or_else(|err| {
                panic!("assign {} ({method:?}) failed: {err}", target.as_str())
            });
            let dest = target_root.join(&directory);
            assert!(
                dest.join("SKILL.md").is_file(),
                "{} dest missing after assign: {}",
                target.as_str(),
                dest.display()
            );

            if method == SyncMethod::Copy || target.requires_copy() {
                assert!(!fs::symlink_metadata(&dest)
                    .expect("copy metadata")
                    .file_type()
                    .is_symlink());
                SkillService::toggle_target(&db, &id, &target, false).unwrap_or_else(|err| {
                    panic!("unassign {} ({method:?}) failed: {err}", target.as_str())
                });
                assert!(
                    fs::symlink_metadata(&dest).is_err(),
                    "{} dest still present after unassign: {}",
                    target.as_str(),
                    dest.display()
                );
                let stored = db.get_installed_skill(&id).expect("db").expect("row");
                assert!(
                    !stored.apps.is_enabled_for_target(&target),
                    "{} flag still enabled after unassign",
                    target.as_str()
                );
                assert!(
                    source.join("SKILL.md").is_file(),
                    "unassign must retain the ordinary source"
                );
                continue;
            }

            assert!(
                fs::symlink_metadata(&dest)
                    .expect("link metadata")
                    .file_type()
                    .is_symlink(),
                "Symlink mode must exercise an owned link"
            );
            let link_before = fs::read_link(&dest).expect("owned link target");
            let ssot = SkillService::get_ssot_dir().expect("ssot");
            let source_before =
                SkillService::compute_dir_hash(&ssot).expect("source tree snapshot");
            let db_before =
                serde_json::to_value(db.get_all_installed_skills().expect("DB snapshot"))
                    .expect("serialize DB");
            let settings_path = crate::config::get_app_config_dir().join("settings.json");
            let settings_before = fs::read(&settings_path).expect("settings snapshot");
            let new_ssot = temp.path().join(".agents/skills");
            assert!(!new_ssot.exists(), "migration destination starts absent");
            for operation in ["unassign", "refresh", "uninstall", "migrate"] {
                let result = match operation {
                    "unassign" => SkillService::toggle_target(&db, &id, &target, false),
                    "refresh" => SkillService::sync_to_app_dir(&directory, &target),
                    "uninstall" => SkillService::uninstall(&db, &id).map(|_| ()),
                    "migrate" => SkillService::migrate_storage(&db, SkillStorageLocation::Unified)
                        .map(|_| ()),
                    _ => unreachable!(),
                };
                let error =
                    result.expect_err("owned links remain read-only, including unlink/refresh");
                assert!(
                    error.to_string().contains("SKILL_LINK_READ_ONLY"),
                    "{operation}: {error}"
                );
                assert!(fs::symlink_metadata(&dest)
                    .expect("preserved link metadata")
                    .file_type()
                    .is_symlink());
                assert_eq!(
                    fs::read_link(&dest).expect("preserved link target"),
                    link_before,
                    "{operation} must preserve the link"
                );
                assert_eq!(
                    SkillService::compute_dir_hash(&ssot).expect("preserved source tree"),
                    source_before,
                    "{operation} must preserve all source bytes"
                );
                assert_eq!(
                    serde_json::to_value(db.get_all_installed_skills().expect("preserved DB"))
                        .expect("serialize DB"),
                    db_before,
                    "{operation} must preserve DB rows/assignments"
                );
                assert_eq!(
                    fs::read(&settings_path).expect("preserved settings"),
                    settings_before,
                    "{operation} must preserve settings bytes"
                );
                assert_eq!(
                    crate::settings::get_skill_storage_location(),
                    SkillStorageLocation::FyAgent
                );
                assert!(
                    !new_ssot.exists(),
                    "{operation} must not create a migration destination"
                );
            }
        }
    }
}
