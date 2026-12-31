use super::*;

#[test]
#[serial_test::serial]
fn restore_from_backup_rejects_traversal_directory_in_metadata() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());

    // 手工放置一个备份：meta.json 里的 directory 指向 SSOT 之外。
    // SSOT 位于 {home}/.fyagent/skills，"../../pwned-restore" 若生效会写到 {home}/pwned-restore。
    let backup_id = "20260727_120000_evil";
    let backup_dir = SkillService::get_backup_dir()
        .expect("backup dir")
        .join(backup_id);
    write_skill(&backup_dir.join("skill"), "evil");
    let metadata = SkillBackupMetadata {
        skill: poisoned_skill("owner/repo:evil", "../../pwned-restore"),
        backup_created_at: 0,
        source_path: "x".to_string(),
    };
    fs::write(
        backup_dir.join("meta.json"),
        serde_json::to_string_pretty(&metadata).expect("serialize metadata"),
    )
    .expect("write meta.json");

    let db = std::sync::Arc::new(Database::memory().expect("memory db"));
    let result = SkillService::restore_from_backup(&db, backup_id, &AppType::Claude);

    assert!(
        result.is_err(),
        "restore must reject a traversal directory from meta.json"
    );
    assert!(
        !temp.path().join("pwned-restore").exists(),
        "restore must not write outside the SSOT dir"
    );
}

#[test]
#[serial_test::serial]
fn remove_from_app_rejects_traversal_directory() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());

    // 受害目录与 app skills 目录都先建好，保证未修复时代码真的能删到它：
    // app_dir = {home}/.claude/skills，"../../victim-remove" 解析为 {home}/victim-remove。
    let victim = temp.path().join("victim-remove");
    fs::create_dir_all(&victim).expect("create victim dir");
    fs::create_dir_all(temp.path().join(".claude").join("skills")).expect("create app dir");

    let result = SkillService::remove_from_app("../../victim-remove", &AppType::Claude);

    assert!(result.is_err(), "remove_from_app must reject traversal");
    assert!(victim.exists(), "victim directory must not be deleted");
}

#[test]
#[serial_test::serial]
fn aliased_skill_roots_reject_sync_and_remove_without_deleting_the_source() {
    let temp = tempdir().expect("tempdir");
    let _home = TestHomeGuard::set(temp.path());
    let _location = StorageLocationGuard::set(SkillStorageLocation::Unified);
    let _config = ClaudeConfigDirGuard::set(&temp.path().join(".agents"));

    let source = SkillService::get_ssot_dir()
        .expect("SSOT")
        .join("test-skill");
    write_skill(&source, "managed");

    let sync = SkillService::sync_to_app_dir("test-skill", &SkillTargetId::Claude);
    assert!(sync.is_err(), "an aliased deployment root must be rejected");
    assert!(source.join("SKILL.md").exists());

    let remove = SkillService::remove_from_app("test-skill", &AppType::Claude);
    assert!(
        remove.is_err(),
        "an aliased deployment root must be rejected"
    );
    assert!(
        source.join("SKILL.md").exists(),
        "rejecting the operation must leave the SSOT untouched"
    );

    let db = Arc::new(Database::memory().expect("db"));
    assert!(SkillService::sync_to_target(&db, &SkillTargetId::Claude).is_err());
    let mut skill = poisoned_skill("local:test-skill", "test-skill");
    for enabled in [false, true] {
        skill.apps.claude = enabled;
        db.save_skill(&skill).unwrap();
        assert!(SkillService::sync_to_target(&db, &SkillTargetId::Claude).is_err());
        assert!(SkillService::sync_to_app(&db, &AppType::Claude).is_err());
        assert!(
            source.join("SKILL.md").is_file(),
            "bulk cleanup must not delete SSOT"
        );
    }
    assert!(SkillService::toggle_target(&db, &skill.id, &SkillTargetId::Claude, false).is_err());
    assert!(
        db.get_installed_skill(&skill.id)
            .unwrap()
            .unwrap()
            .apps
            .claude
    );
    assert!(source.join("SKILL.md").is_file());
}

#[test]
#[cfg(target_os = "macos")]
#[serial_test::serial]
fn canonical_skill_root_aliases_reject_bulk_sync_and_storage_migration() {
    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().expect("db"));
    let ssot = SkillService::get_ssot_dir().unwrap();
    let source = ssot.join("test-skill");
    write_skill(&source, "managed");
    let skill = poisoned_skill("local:test-skill", "test-skill");
    db.save_skill(&skill).unwrap();
    let vendor_root = SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy).unwrap();
    fs::create_dir_all(vendor_root.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&ssot, &vendor_root).unwrap();
    assert_ne!(ssot, vendor_root);
    assert!(SkillService::paths_alias(&ssot, &vendor_root));
    assert!(SkillService::sync_to_app_dir("test-skill", &SkillTargetId::WorkBuddy).is_err());
    assert!(SkillService::remove_from_target("test-skill", &SkillTargetId::WorkBuddy).is_err());
    assert!(SkillService::sync_to_target(&db, &SkillTargetId::WorkBuddy).is_err());
    assert!(source.join("SKILL.md").is_file());

    // A different spelled destination resolves to the vendor Skills root.
    fs::remove_file(&vendor_root).unwrap();
    fs::create_dir_all(&vendor_root).unwrap();
    fs::create_dir_all(home.path().join(".agents")).unwrap();
    std::os::unix::fs::symlink(&vendor_root, home.path().join(".agents/skills")).unwrap();
    assert!(SkillService::migrate_storage(&db, SkillStorageLocation::Unified).is_err());
    assert_eq!(
        crate::settings::get_skill_storage_location(),
        SkillStorageLocation::FyAgent
    );
    assert!(source.join("SKILL.md").is_file());
    assert!(!vendor_root.join("test-skill").exists());
    assert!(db.get_installed_skill(&skill.id).unwrap().is_some());
}

#[test]
#[serial_test::serial]
fn migrate_storage_rejects_an_aliased_destination_before_moving_skills() {
    let temp = tempdir().expect("tempdir");
    let _home = TestHomeGuard::set(temp.path());
    let _location = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let _config = ClaudeConfigDirGuard::set(&temp.path().join(".agents"));

    let db = std::sync::Arc::new(Database::memory().expect("memory db"));
    let skill = poisoned_skill("owner/repo:skill", "test-skill");
    db.save_skill(&skill).expect("save skill");
    let source = SkillService::get_ssot_dir()
        .expect("SSOT")
        .join("test-skill");
    write_skill(&source, "managed");

    let migration = SkillService::migrate_storage(&db, SkillStorageLocation::Unified);

    assert!(
        migration.is_err(),
        "migration must reject a target that aliases an app deployment root"
    );
    assert_eq!(
        crate::settings::get_skill_storage_location(),
        SkillStorageLocation::FyAgent
    );
    assert!(
        source.join("SKILL.md").exists(),
        "validation must happen before any source is moved"
    );
}

#[test]
#[serial_test::serial]
fn uninstall_rejects_traversal_directory_from_db_row() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());

    // 模拟同步导入灌进来的脏数据：directory 含路径穿越（save_skill 不校验，
    // 与普通 SQL 导入的效果一致）。SSOT = {home}/.fyagent/skills，
    // "../../victim-uninstall" 解析为 {home}/victim-uninstall。
    let victim = temp.path().join("victim-uninstall");
    fs::create_dir_all(&victim).expect("create victim dir");

    let db = std::sync::Arc::new(Database::memory().expect("memory db"));
    let skill = poisoned_skill("owner/repo:evil", "../../victim-uninstall");
    db.save_skill(&skill).expect("seed poisoned row");

    let result = SkillService::uninstall(&db, &skill.id)
        .expect("uninstall must remove the poisoned database row");

    // 危险的文件系统操作必须被跳过……
    assert!(victim.exists(), "victim directory must not be deleted");
    // ……但记录本身必须能删掉。db.delete_skill 全项目只有 uninstall 一处调用
    // 且未暴露为命令，若这里返回 Err，脏行就永远无法从界面清除。
    assert!(
        result.backup_path.is_none(),
        "unsafe filesystem cleanup must be skipped"
    );
    assert!(
        db.get_installed_skill(&skill.id)
            .expect("query skill")
            .is_none(),
        "poisoned row must be deleted from the database"
    );
}

#[test]
#[serial_test::serial]
fn migrate_storage_skips_bad_rows_without_moving_foreign_dirs() {
    /// skill_storage_location 存在进程级全局 settings_store 里，migrate_storage
    /// 成功后会改写它。#[serial] 只保证互斥、不负责还原，必须自己复位，
    /// 否则后续测试的 get_ssot_dir() 会解析到另一个位置。
    struct StorageLocationGuard(SkillStorageLocation);
    impl Drop for StorageLocationGuard {
        fn drop(&mut self) {
            let _ = crate::settings::set_skill_storage_location(self.0);
        }
    }
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    let _location_guard = StorageLocationGuard(crate::settings::get_skill_storage_location());

    // migrate_storage 会 fs::rename / remove_dir_all，脏 directory 能把
    // SSOT 之外的任意目录搬走或删掉。
    let victim = temp.path().join("victim-migrate");
    fs::create_dir_all(&victim).expect("create victim dir");

    let db = std::sync::Arc::new(Database::memory().expect("memory db"));
    let skill = poisoned_skill("owner/repo:evil", "../../victim-migrate");
    db.save_skill(&skill).expect("seed poisoned row");

    // 必须迁到与当前不同的位置，否则函数在 current == target 处直接短路返回
    let result = SkillService::migrate_storage(&db, SkillStorageLocation::Unified)
        .expect("migration must not abort");

    assert!(victim.exists(), "foreign directory must not be moved away");
    assert_eq!(
        result.migrated_count, 0,
        "poisoned row must not count as migrated"
    );
    assert!(
        !result.errors.is_empty(),
        "the skipped row must be reported through the errors channel"
    );
}

#[test]
#[serial_test::serial]
fn uninstall_backup_source_rejects_traversal_directory() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());

    // 备份源会被整目录复制进 skill-backups 并在界面列出 → 任意文件外泄面。
    let secrets = temp.path().join("secrets");
    fs::create_dir_all(&secrets).expect("create secrets dir");
    fs::write(secrets.join("id_rsa"), b"PRIVATE").expect("write secret");

    let skill = poisoned_skill("owner/repo:evil", "../../secrets");
    let result = SkillService::resolve_uninstall_backup_source(&skill);

    assert!(
        result.is_err(),
        "backup source must reject a traversal directory"
    );
}

#[test]
#[serial_test::serial]
fn sync_to_app_skips_bad_rows_instead_of_aborting_the_whole_app() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());

    let ssot_dir = SkillService::get_ssot_dir().expect("ssot dir");
    write_skill(&ssot_dir.join("good-skill"), "good");

    let db = std::sync::Arc::new(Database::memory().expect("memory db"));
    // 一条脏行 + 一条正常行。脏行来自同步导入/存量数据，不得连累正常行——
    // sync_to_app 在切换供应商时触发，整体中断会让所有 skill 一起失效。
    //
    // 名字刻意让脏行排前面：查询是 `ORDER BY name ASC`，脏行必须先被处理，
    // 否则「未修复时会中断」这个前提不成立，测试就成了摆设。
    let mut bad = poisoned_skill("owner/repo:bad", "../../escape-sync");
    bad.name = "a-poisoned".to_string();
    bad.apps = SkillApps::only(&AppType::Claude);
    db.save_skill(&bad).expect("seed poisoned row");

    let mut good = poisoned_skill("owner/repo:good", "good-skill");
    good.name = "z-healthy".to_string();
    good.apps = SkillApps::only(&AppType::Claude);
    db.save_skill(&good).expect("seed good row");

    let app_dir = SkillService::get_app_skills_dir(&AppType::Claude).expect("app dir");
    // Background sync only operates on an existing application root.
    fs::create_dir_all(app_dir.parent().unwrap()).unwrap();
    SkillService::sync_to_app(&db, &AppType::Claude).expect("sync must not abort");

    assert!(
        app_dir.join("good-skill").exists(),
        "the healthy skill must still be synced despite the poisoned row"
    );
}

#[test]
// serial：与 backup/deeplink 等同样读写进程级 FYAGENT_TEST_HOME 的测试互斥，
// EnvGuard 只负责恢复不提供互斥。
#[serial_test::serial]
fn get_app_skills_dir_honors_test_home_override() {
    // 回归：曾直呼 dirs::home_dir() 绕过 FYAGENT_TEST_HOME——macOS 上碰巧跟 $HOME
    // 一致所以测试能过，Windows 上 dirs 走 Known Folder API，测试隔离整体失效
    // （tests/skill_sync.rs 扫到 runner 真实用户目录）。
    struct EnvGuard(Option<std::ffi::OsString>);
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
        }
    }
    let temp = tempdir().expect("tempdir");
    let _guard = EnvGuard(std::env::var_os("FYAGENT_TEST_HOME"));
    std::env::set_var("FYAGENT_TEST_HOME", temp.path());

    let dir =
        SkillService::get_app_skills_dir(&AppType::Claude).expect("resolve claude skills dir");
    assert!(
        dir.starts_with(temp.path()),
        "skills dir must live under the overridden test home, got {}",
        dir.display()
    );

    assert_eq!(
        SkillService::get_target_skills_dir(&SkillTargetId::QoderWork)
            .expect("resolve QoderWork skills dir"),
        temp.path().join(".qoderworkcn").join("skills")
    );
    assert_eq!(
        SkillService::get_target_skills_dir(&SkillTargetId::TraeWork)
            .expect("resolve TRAE Work skills dir"),
        temp.path().join(".trae-cn").join("skills")
    );
    assert_eq!(
        SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
            .expect("resolve WorkBuddy skills dir"),
        temp.path().join(".workbuddy").join("skills")
    );
}
