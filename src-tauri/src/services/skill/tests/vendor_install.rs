use super::*;

fn assert_install_source(db: &Arc<Database>, result: &impl Serialize) {
    let receipt = serde_json::to_value(result).unwrap();
    let current = || {
        SkillService::get_all_installed(db)
            .unwrap()
            .into_iter()
            .find(|skill| skill.id == receipt["id"].as_str().unwrap())
            .unwrap()
    };
    let loaded = current();
    let signature = SkillService::assignment_source_revision(&loaded).unwrap();
    let original = PathBuf::from(loaded.path.as_ref().unwrap());
    let old_record = db.get_installed_skill(&loaded.id).unwrap().unwrap();
    fs::write(original.join("SKILL.md"), b"other source").unwrap();
    let changed = current();
    assert_eq!(old_record.content_hash, changed.content_hash);
    assert_ne!(
        SkillService::assignment_source_revision(&changed).unwrap(),
        signature
    );
    assert_eq!(receipt["sourceRevision"].as_str(), Some(signature.as_str()));
    assert!(serde_json::to_value(old_record)
        .unwrap()
        .get("sourceRevision")
        .is_none());
}

#[test]
#[serial_test::serial]
fn install499_archive_pins_source_before_the_first_catalogue_read() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let path = home.path().join("input.zip");
    let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    archive
        .start_file("pinned/SKILL.md", SimpleFileOptions::default())
        .unwrap();
    archive
        .write_all(b"---\nname: pinned\n---\noriginal source")
        .unwrap();
    archive.finish().unwrap();
    let installed = SkillService::install_from_zip(&db, &path, &SkillTargetId::WorkBuddy).unwrap();
    assert_eq!(installed.len(), 1);
    assert_install_source(&db, &installed[0]);
}

#[tokio::test]
#[serial_test::serial]
async fn install499_repository_reuse_binds_the_actual_local_source() {
    let home = tempdir().unwrap();
    let _home = TestHomeGuard::set(home.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let skill = sample_installed("existing-skill", Some("owner"), Some("repo"));
    db.save_skill(&skill).unwrap();
    write_skill(
        &SkillService::get_ssot_dir().unwrap().join(&skill.directory),
        "initial",
    );
    let source = sample_discoverable("existing", "Existing-Skill", "owner", "repo", "");
    let installed = SkillService::new()
        .install(&db, &source, &SkillTargetId::WorkBuddy)
        .await
        .unwrap();
    assert_install_source(&db, &installed);
}

#[test]
#[serial_test::serial]
fn local_zip_installs_a_large_skill_to_a_vendor_copy_target() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let home = tempdir().expect("home");
    let _home = TestHomeGuard::set(home.path());
    let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().expect("db"));
    let zip_path = home.path().join("large-skill.zip");
    const ENTRIES: usize = 13_248;
    let mut archive = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
    let options = SimpleFileOptions::default();
    archive.start_file("large-skill/SKILL.md", options).unwrap();
    archive.write_all(b"---\nname: large-skill\n---\n").unwrap();
    for i in 1..ENTRIES {
        archive
            .start_file(format!("large-skill/file-{i}.txt"), options)
            .unwrap();
        // Empty files still incur the minimum archive block charge.
    }
    archive.finish().unwrap();

    let installed = SkillService::install_from_zip(&db, &zip_path, &SkillTargetId::WorkBuddy)
        .expect("13k-entry local ZIP must pass extraction and vendor tree validation");
    assert_eq!(installed.len(), 1);
    assert_eq!(db.get_all_installed_skills().unwrap().len(), 1);
    let ssot = SkillService::get_ssot_dir().unwrap().join("large-skill");
    let dest = SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
        .unwrap()
        .join("large-skill");
    let tree = SkillService::scan_vendor_tree(&dest).unwrap();
    assert_eq!(tree.entries.len(), ENTRIES + 1); // files plus the root directory
    assert!(!SkillService::is_symlink(&dest));
    assert_eq!(
        SkillService::compute_dir_hash(&ssot).unwrap(),
        SkillService::compute_dir_hash(&dest).unwrap()
    );
    assert!(dest.join(format!("file-{}.txt", ENTRIES - 1)).is_file());
}

#[test]
fn vendor_tree_entry_limit_counts_the_root_and_rejects_overflow() {
    let temp = tempdir().expect("source");
    for i in 0..MAX_ARCHIVE_ENTRIES - 1 {
        fs::File::create(temp.path().join(format!("entry-{i}"))).unwrap();
    }
    let accepted = SkillService::scan_vendor_tree(temp.path()).expect("exact entry limit");
    assert_eq!(accepted.entries.len(), MAX_ARCHIVE_ENTRIES);
    fs::File::create(temp.path().join("overflow")).unwrap();
    let error = SkillService::scan_vendor_tree(temp.path()).expect_err("root also counts");
    assert!(error.to_string().contains("条目或深度上限"));
}

#[test]
#[serial_test::serial]
fn vendor_copy_rejects_hardlinks_and_keeps_existing_destination() {
    let source_root = tempdir().expect("source temp");
    let trusted_home = tempdir().expect("home temp");
    let source = source_root.path().join("skill");
    write_skill(&source, "vendor");
    fs::hard_link(source.join("SKILL.md"), source.join("hard-link.md"))
        .expect("create hardlink fixture");

    let dest = trusted_home
        .path()
        .join(".qoderworkcn")
        .join("skills")
        .join("skill");
    write_skill(&dest, "existing");
    let error = SkillService::replace_vendor_dest_with_copy_inner(
        &source,
        &dest,
        "skill",
        trusted_home.path(),
        true,
        || Ok(()),
    )
    .expect_err("hardlinked source files must fail closed");
    assert!(error.to_string().contains("hardlink"));
    assert!(fs::read_to_string(dest.join("SKILL.md"))
        .expect("read existing destination")
        .contains("existing"));
}

#[test]
#[serial_test::serial]
fn vendor_copy_rejects_source_drift_and_preserves_existing_destination() {
    let source_root = tempdir().expect("source temp");
    let trusted_home = tempdir().expect("home temp");
    let source = source_root.path().join("skill");
    write_skill(&source, "before");
    let dest = trusted_home
        .path()
        .join(".trae-cn")
        .join("skills")
        .join("skill");
    write_skill(&dest, "existing");

    let error = SkillService::replace_vendor_dest_with_copy_inner(
        &source,
        &dest,
        "skill",
        trusted_home.path(),
        true,
        || {
            fs::write(
                source.join("SKILL.md"),
                "---\nname: after\ndescription: drift\n---\n",
            )?;
            Ok(())
        },
    )
    .expect_err("source drift must fail closed");
    assert!(error.to_string().contains("复制期间发生变化"));
    assert!(fs::read_to_string(dest.join("SKILL.md"))
        .expect("read existing destination")
        .contains("existing"));
}

#[test]
#[serial_test::serial]
fn vendor_copy_succeeds_when_parent_mtime_changes_from_temp_dir() {
    let source_root = tempdir().expect("source temp");
    let trusted_home = tempdir().expect("home temp");
    let source = source_root.path().join("humanizer");
    write_skill(&source, "humanizer");
    let dest = trusted_home
        .path()
        .join(".workbuddy")
        .join("skills")
        .join("humanizer");

    SkillService::replace_vendor_dest_with_copy_inner(
        &source,
        &dest,
        "humanizer",
        trusted_home.path(),
        false,
        || Ok(()),
    )
    .expect("creating vendor tmp must not treat parent mtime as directory swap");
    assert!(dest.join("SKILL.md").is_file());
}

#[test]
#[serial_test::serial]
fn vendor_copy_preserves_unassigned_directory_created_during_staging() {
    let source_root = tempdir().unwrap();
    let trusted_home = tempdir().unwrap();
    let source = source_root.path().join("skill");
    write_skill(&source, "Managed");
    let dest = trusted_home.path().join(".workbuddy/skills/skill");
    let note = dest.join("notes.txt");

    let error = SkillService::replace_vendor_dest_with_copy_inner(
        &source,
        &dest,
        "skill",
        trusted_home.path(),
        false,
        || {
            fs::create_dir(&dest)?;
            fs::write(&note, b"new user directory")?;
            Ok(())
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("目标位置已有同名文件或目录"));
    assert_eq!(fs::read(&note).unwrap(), b"new user directory");
    assert!(!dest.join("SKILL.md").exists());
}

#[test]
#[serial_test::serial]
fn vendor_scanner_rejects_symlink_entries() {
    let temp = tempdir().expect("vendor temp");
    let source = temp.path().join("skill");
    write_skill(&source, "vendor");
    let outside = temp.path().join("outside.txt");
    fs::write(&outside, "outside").expect("write outside fixture");
    let link = source.join("linked.txt");

    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&outside, &link);
    #[cfg(target_os = "macos")]
    let linked = std::os::unix::fs::symlink(&outside, &link);
    if linked.is_err() {
        return;
    }

    let error =
        SkillService::scan_vendor_tree(&source).expect_err("symlink entries must fail closed");
    assert!(error.to_string().contains("symlink"));
}
