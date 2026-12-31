use super::*;

#[test]
#[serial_test::serial]
fn get_all_installed_uses_skill_file_times() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    let db = Arc::new(Database::memory().expect("memory db"));
    let mut skill = poisoned_skill("local:review-skill", "review-skill");
    skill.installed_at = 1;
    skill.updated_at = 0;
    db.save_skill(&skill).expect("seed skill");

    let skill_dir = SkillService::get_ssot_dir()
        .expect("ssot dir")
        .join("review-skill");
    fs::create_dir_all(&skill_dir).expect("create skill dir");
    let skill_md = skill_dir.join("SKILL.md");
    fs::write(&skill_md, "---\nname: Review\n---\n").expect("write SKILL.md");
    let metadata = fs::metadata(&skill_md).expect("skill file metadata");
    let modified = metadata
        .modified()
        .ok()
        .and_then(SkillService::unix_timestamp_from_system_time)
        .expect("modified time");

    let listed = SkillService::get_all_installed(&db).expect("list installed");
    let got = listed
        .iter()
        .find(|item| item.id == "local:review-skill")
        .expect("listed skill");
    assert_eq!(got.installed_at, 0);
    assert_eq!(got.updated_at, modified);
    assert_ne!(got.updated_at, 0);
    assert_eq!(
        got.path.as_deref(),
        Some(skill_dir.to_string_lossy().as_ref())
    );
}

#[test]
#[serial_test::serial]
fn get_all_installed_leaves_installed_at_empty_when_skill_files_are_missing() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    let db = Arc::new(Database::memory().expect("memory db"));
    let mut skill = poisoned_skill("local:missing-skill", "missing-skill");
    skill.installed_at = 1_700_000_000;
    skill.updated_at = 0;
    db.save_skill(&skill).expect("seed skill");

    let listed = SkillService::get_all_installed(&db).expect("list installed");
    let got = listed
        .iter()
        .find(|item| item.id == "local:missing-skill")
        .expect("listed skill");
    let expected_path = SkillService::get_ssot_dir()
        .expect("ssot dir")
        .join("missing-skill");
    assert_eq!(got.installed_at, 0);
    assert_eq!(got.updated_at, 0);
    assert_eq!(
        got.path.as_deref(),
        Some(expected_path.to_string_lossy().as_ref())
    );
}

#[test]
#[serial_test::serial]
fn get_all_installed_observes_every_skill_target_directory_without_writing_db() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    let db = Arc::new(Database::memory().expect("memory db"));
    let mut expected = Vec::new();
    for target in SkillTargetId::all() {
        let directory = format!("observed-{}", target.as_str().replace('-', "_"));
        let skill_dir = SkillService::get_target_skills_dir(&target)
            .expect("target dir")
            .join(&directory);
        write_skill(&skill_dir, &directory);
        expected.push((directory, target, skill_dir));
    }
    write_skill(
        &temp
            .path()
            .join(".codex")
            .join("skills")
            .join(".system")
            .join("skill-installer"),
        "Bundled",
    );

    let listed = SkillService::get_all_installed(&db).expect("list installed");
    for (directory, target, skill_dir) in &expected {
        let got = listed
            .iter()
            .find(|item| item.directory == *directory)
            .unwrap_or_else(|| panic!("missing observed skill for {}", target.as_str()));
        assert_eq!(got.id, format!("local:{directory}"));
        assert!(
            got.apps.is_enabled_for_target(target),
            "{} must be assigned from {}",
            directory,
            target.as_str()
        );
        assert_eq!(
            got.path.as_deref(),
            Some(skill_dir.to_string_lossy().as_ref())
        );
    }
    assert!(listed
        .iter()
        .all(|item| item.directory != "skill-installer" && !item.directory.starts_with('.')));
    assert!(
        db.get_all_installed_skills().expect("db skills").is_empty(),
        "GET must not adopt observed skills into SQLite"
    );
}

#[test]
#[serial_test::serial]
fn get_all_installed_merges_the_same_directory_across_skill_targets() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    let db = Arc::new(Database::memory().expect("memory db"));
    for target in [
        SkillTargetId::WorkBuddy,
        SkillTargetId::Claude,
        SkillTargetId::GrokBuild,
    ] {
        write_skill(
            &SkillService::get_target_skills_dir(&target)
                .expect("target dir")
                .join("shared-skill"),
            "Shared",
        );
    }

    let listed = SkillService::get_all_installed(&db).expect("list installed");
    let got = listed
        .iter()
        .find(|item| item.directory == "shared-skill")
        .expect("merged observed skill");
    assert_eq!(got.id, "local:shared-skill");
    assert!(got.apps.workbuddy);
    assert!(got.apps.claude);
    assert!(got.apps.grokbuild);
    assert!(!got.apps.codex);
    assert_eq!(
        listed
            .iter()
            .filter(|item| item.directory == "shared-skill")
            .count(),
        1
    );
}

#[test]
#[serial_test::serial]
fn toggle_adopts_observed_skill_before_mutating() {
    let temp = tempdir().expect("tempdir");
    let _guard = TestHomeGuard::set(temp.path());
    let db = Arc::new(Database::memory().expect("memory db"));
    write_skill(
        &SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
            .expect("workbuddy dir")
            .join("qqmusic"),
        "QQ Music",
    );

    SkillService::toggle_target(&db, "local:qqmusic", &SkillTargetId::Claude, true)
        .expect("adopt then enable claude");
    let stored = db
        .get_installed_skill("local:qqmusic")
        .expect("db")
        .expect("adopted");
    assert!(stored.apps.workbuddy);
    assert!(stored.apps.claude);
    assert!(SkillService::get_ssot_dir()
        .expect("ssot")
        .join("qqmusic")
        .join("SKILL.md")
        .is_file());
}
