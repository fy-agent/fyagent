//! Focused regressions for #489:
//! - Cross-platform Skill directory name sanitization (trailing dots/spaces,
//!   Windows reserved device names, NTFS ADS colons, hidden/control characters);
//! - Local ZIP installation protection for unmanaged SSOT directories, multi-skill
//!   ZIP ID/directory deduplication, and root fallback naming;
//! - Controlled dot-container directory parity (`.curated`, `.claude`, `.agents`,
//!   `.codex`, `.opencode`, `.cursor`) across source resolution and ZIP scanning;
//! - Pack import `requires_copy()` symlink-to-copy isolation and safe unlink when
//!   disabling a formerly enabled SSOT symlink target.

use super::*;

#[cfg(target_os = "macos")]
fn isolated_tempdir() -> io::Result<tempfile::TempDir> {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)
}

#[cfg(target_os = "windows")]
fn isolated_tempdir() -> io::Result<tempfile::TempDir> {
    tempfile::tempdir()
}

struct HomeEnvGuard(Option<std::ffi::OsString>);

impl HomeEnvGuard {
    fn set(home: &Path) -> Self {
        let previous = std::env::var_os("FYAGENT_TEST_HOME");
        std::env::set_var("FYAGENT_TEST_HOME", home);
        let _ = crate::settings::reload_settings();
        Self(previous)
    }
}

impl Drop for HomeEnvGuard {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
        let _ = crate::settings::reload_settings();
    }
}

struct StorageGuard(SkillStorageLocation);

impl StorageGuard {
    fn set(location: SkillStorageLocation) -> Self {
        let previous = crate::settings::get_skill_storage_location();
        crate::settings::set_skill_storage_location(location)
            .expect("set test skill storage location");
        Self(previous)
    }
}

impl Drop for StorageGuard {
    fn drop(&mut self) {
        let _ = crate::settings::set_skill_storage_location(self.0);
    }
}

fn write_skill_manifest(dir: &Path, name: &str, body: &str) {
    fs::create_dir_all(dir).expect("create skill fixture dir");
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: Fixture skill\n---\n{body}\n"),
    )
    .expect("write SKILL.md");
}

fn build_zip_file(path: &Path, entries: &[(&str, &[u8])]) {
    let file = fs::File::create(path).expect("create zip fixture");
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for (entry_path, content) in entries {
        writer
            .start_file(*entry_path, options)
            .expect("start zip entry");
        writer.write_all(content).expect("write zip entry");
    }
    writer.finish().expect("finish zip fixture");
}

#[cfg(target_os = "macos")]
fn try_create_dir_symlink(src: &Path, dst: &Path) -> bool {
    std::os::unix::fs::symlink(src, dst).expect("create unix symlink");
    true
}

#[cfg(target_os = "windows")]
fn try_create_dir_symlink(src: &Path, dst: &Path) -> bool {
    match std::os::windows::fs::symlink_dir(src, dst) {
        Ok(()) => true,
        Err(error)
            if error.kind() == io::ErrorKind::PermissionDenied
                || error.raw_os_error() == Some(1314) =>
        {
            eprintln!("skipping Windows symlink fixture without privilege: {error}");
            false
        }
        Err(error) => panic!("create Windows directory symlink: {error}"),
    }
}

#[cfg(target_os = "macos")]
fn cleanup_dir_symlink(link: &Path) {
    let _ = fs::remove_file(link);
}

#[cfg(target_os = "windows")]
fn cleanup_dir_symlink(link: &Path) {
    let _ = fs::remove_dir(link);
}

#[test]
fn issue_489_rejects_windows_trailing_dots_reserved_devices_ads_and_controls() {
    for invalid in [
        "existing-skill.",
        "existing-skill...",
        "existing-skill. ",
        "existing-skill .",
        "CON",
        "con",
        "PRN",
        "aux",
        "NUL",
        "NUL.txt",
        "nul.tar.gz",
        "NUL .txt",
        "CONIN$",
        "conout$",
        "COM0",
        "COM1",
        "com9.md",
        "COM\u{00b2}",
        "LPT0",
        "LPT1",
        "lpt9.json",
        "LPT\u{00b3}",
        "foo:ads",
        "C:evil",
        "bad<name",
        "bad>name",
        "bad\"name",
        "bad|name",
        "bad?name",
        "bad*name",
        "bad\0name",
        "bad\x07name",
        "bad\x1fname",
        "bad\x7fname",
        "bad\u{202e}name",
    ] {
        assert_eq!(
            SkillService::sanitize_install_name(invalid),
            None,
            "sanitize_install_name must reject {invalid:?}"
        );
        assert!(
            SkillService::require_valid_directory(invalid).is_err(),
            "require_valid_directory must reject {invalid:?}"
        );
    }

    // Stored/raw directory identifiers with leading or trailing spaces remain invalid.
    for unnormalized in [" existing-skill", "existing-skill "] {
        assert!(
            SkillService::require_valid_directory(unnormalized).is_err(),
            "require_valid_directory must reject unnormalized {unnormalized:?}"
        );
    }

    // Ordinary names that merely share a prefix with device names must stay valid.
    for valid in [
        "existing-skill",
        "console",
        "com10",
        "lpt10",
        "null-safety",
        "prn-helper",
        "self-improving.agent_1",
        "v1.2.3",
    ] {
        assert_eq!(
            SkillService::sanitize_install_name(valid).as_deref(),
            Some(valid),
            "must accept ordinary skill directory {valid:?}"
        );
        assert_eq!(
            SkillService::require_valid_directory(valid).unwrap(),
            valid,
            "require_valid_directory must accept {valid:?}"
        );
    }

    assert_eq!(
        SkillService::directory_collision_key("Existing-Skill."),
        SkillService::directory_collision_key("existing-skill")
    );
    assert_eq!(
        SkillService::directory_collision_key("Existing-Skill "),
        SkillService::directory_collision_key("existing-skill")
    );
}

#[test]
#[serial_test::serial]
fn issue_489_zip_install_preserves_unmanaged_ssot_directory_without_partial_writes() {
    let temp = isolated_tempdir().unwrap();
    let _home = HomeEnvGuard::set(temp.path());
    let _storage = StorageGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());

    let ssot = SkillService::get_ssot_dir().unwrap();
    let unmanaged = ssot.join("my-skill");
    fs::create_dir_all(&unmanaged).unwrap();
    let user_notes = unmanaged.join("user_notes.txt");
    fs::write(&user_notes, b"keep user local notes intact").unwrap();

    // Case 1: Single-skill ZIP colliding (case-insensitively) with unmanaged SSOT directory.
    let single_zip = temp.path().join("single-collide.zip");
    build_zip_file(
        &single_zip,
        &[(
            "My-Skill/SKILL.md",
            b"---\nname: My-Skill\n---\nreplacement\n",
        )],
    );
    let err = SkillService::install_from_zip(&db, &single_zip, &SkillTargetId::Claude)
        .expect_err("ZIP install must refuse overwriting unmanaged SSOT directory");
    assert!(
        err.to_string().contains("SKILL_DIRECTORY_CONFLICT"),
        "unexpected error: {err:#}"
    );
    assert_eq!(
        fs::read(&user_notes).unwrap(),
        b"keep user local notes intact"
    );
    assert!(!unmanaged.join("SKILL.md").exists());
    assert!(db.get_all_installed_skills().unwrap().is_empty());

    // Case 2: Multi-skill ZIP where the second entry hits unmanaged SSOT directory must fail preflight cleanly.
    let multi_zip = temp.path().join("multi-collide.zip");
    build_zip_file(
        &multi_zip,
        &[
            ("alpha-new/SKILL.md", b"---\nname: alpha-new\n---\nalpha\n"),
            (
                "my-skill/SKILL.md",
                b"---\nname: my-skill\n---\noverwrite\n",
            ),
        ],
    );
    let err = SkillService::install_from_zip(&db, &multi_zip, &SkillTargetId::WorkBuddy)
        .expect_err("multi-skill ZIP preflight must reject before partial writes");
    assert!(
        err.to_string().contains("SKILL_DIRECTORY_CONFLICT"),
        "unexpected error: {err:#}"
    );
    assert_eq!(
        fs::read(&user_notes).unwrap(),
        b"keep user local notes intact"
    );
    assert!(!ssot.join("alpha-new").exists());
    assert!(db.get_all_installed_skills().unwrap().is_empty());
}

#[test]
#[serial_test::serial]
fn issue_489_multi_skill_zip_assigns_unique_ids_dedupes_aliases_and_uses_slug_fallback() {
    let temp = isolated_tempdir().unwrap();
    let _home = HomeEnvGuard::set(temp.path());
    let _storage = StorageGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());

    // Part A: 2-skill ZIP with shared provenance ID keeps distinct DB rows and zero orphan dirs.
    let bundle_zip = temp.path().join("skillhub-temp-bundle.zip");
    build_zip_file(
        &bundle_zip,
        &[
            (
                "skill-alpha/SKILL.md",
                b"---\nname: Alpha Skill\n---\nalpha body\n",
            ),
            (
                "skill-beta/SKILL.md",
                b"---\nname: Beta Skill\n---\nbeta body\n",
            ),
        ],
    );
    let provenance = ZipInstallProvenance {
        id: "skillhub:bundle".to_string(),
        repo_owner: "skillhub.cn".to_string(),
        repo_name: "bundle".to_string(),
        repo_branch: "skillhub".to_string(),
        readme_url: Some("https://skillhub.cn/skills/bundle".to_string()),
    };
    let installed = SkillService::install_from_zip_with_provenance(
        &db,
        &bundle_zip,
        &SkillTargetId::WorkBuddy,
        Some(&provenance),
    )
    .expect("install 2-skill bundle");
    assert_eq!(installed.len(), 2);
    let rows = db.get_all_installed_skills().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.contains_key("skillhub:bundle:skill-alpha"));
    assert!(rows.contains_key("skillhub:bundle:skill-beta"));
    let ssot = SkillService::get_ssot_dir().unwrap();
    assert!(ssot.join("skill-alpha/SKILL.md").is_file());
    assert!(ssot.join("skill-beta/SKILL.md").is_file());

    // Part B: Root SKILL.md without `name:` falls back to provenance.repo_name (slug), not temp filename.
    let nameless_root_zip = temp.path().join("skillhub-rand987654.zip");
    build_zip_file(
        &nameless_root_zip,
        &[("SKILL.md", b"# Root skill without frontmatter\n")],
    );
    let slug_prov = ZipInstallProvenance {
        id: "skillhub:clean-slug".to_string(),
        repo_owner: "skillhub.cn".to_string(),
        repo_name: "clean-slug".to_string(),
        repo_branch: "skillhub".to_string(),
        readme_url: None,
    };
    let root_installed = SkillService::install_from_zip_with_provenance(
        &db,
        &nameless_root_zip,
        &SkillTargetId::WorkBuddy,
        Some(&slug_prov),
    )
    .expect("install nameless root skill with provenance");
    assert_eq!(root_installed.len(), 1);
    assert_eq!(root_installed[0].skill.id, "skillhub:clean-slug");
    assert_eq!(root_installed[0].skill.directory, "clean-slug");
    assert!(ssot.join("clean-slug/SKILL.md").is_file());
    assert!(!ssot.join("skillhub-rand987654").exists());

    // Part C: Local ZIP with case-colliding duplicate subdirectories installs the first and skips the alias.
    let dup_local_zip = temp.path().join("dup-local.zip");
    build_zip_file(
        &dup_local_zip,
        &[
            (
                "a/dup-skill/SKILL.md",
                b"---\nname: First Dup\n---\nfirst\n",
            ),
            (
                "b/DUP-SKILL/SKILL.md",
                b"---\nname: Second Dup\n---\nsecond\n",
            ),
        ],
    );
    let local_installed =
        SkillService::install_from_zip(&db, &dup_local_zip, &SkillTargetId::WorkBuddy)
            .expect("install local zip with duplicate case aliases");
    assert_eq!(local_installed.len(), 1);
    assert_eq!(local_installed[0].skill.directory, "dup-skill");
    assert!(fs::read_to_string(ssot.join("dup-skill/SKILL.md"))
        .unwrap()
        .contains("first"));
}

#[test]
#[serial_test::serial]
fn issue_489_dot_container_directories_resolve_for_repo_and_local_zip() {
    let repo_root = isolated_tempdir().unwrap();
    let curated = repo_root.path().join("skills/.curated/code-audit");
    write_skill_manifest(&curated, "code-audit", "curated body");
    let claude_meta = repo_root.path().join(".claude/skills/folder-a");
    write_skill_manifest(&claude_meta, "claude-meta-skill", "claude container body");
    let visible_dual = repo_root.path().join("skills/dual-skill");
    write_skill_manifest(&visible_dual, "dual-skill", "visible wins");
    let hidden_dual = repo_root.path().join(".codex/skills/dual-skill");
    write_skill_manifest(&hidden_dual, "dual-skill", "dot fallback");
    // Blocked dot directories must remain unreachable.
    write_skill_manifest(
        &repo_root.path().join(".git/hooks-skill"),
        "hooks-skill",
        "blocked git dir",
    );
    write_skill_manifest(
        &repo_root.path().join(".system/internal-skill"),
        "internal-skill",
        "blocked system dir",
    );

    assert_eq!(
        SkillService::resolve_skill_source_dir(repo_root.path(), "code-audit"),
        Some(curated)
    );
    assert_eq!(
        SkillService::resolve_skill_source_dir(repo_root.path(), "claude-meta-skill"),
        Some(claude_meta)
    );
    assert_eq!(
        SkillService::resolve_skill_source_dir(repo_root.path(), "dual-skill"),
        Some(visible_dual),
        "visible skill directory must take priority over dot-container fallback"
    );
    assert_eq!(
        SkillService::resolve_skill_source_dir(repo_root.path(), "hooks-skill"),
        None
    );
    assert_eq!(
        SkillService::resolve_skill_source_dir(repo_root.path(), "internal-skill"),
        None
    );

    // Local ZIP scanning also discovers skills inside `.curated` while ignoring `.git` / `.github`.
    let temp = isolated_tempdir().unwrap();
    let _home = HomeEnvGuard::set(temp.path());
    let _storage = StorageGuard::set(SkillStorageLocation::FyAgent);
    let db = Arc::new(Database::memory().unwrap());
    let zip_path = temp.path().join("curated-pack.zip");
    build_zip_file(
        &zip_path,
        &[
            (
                "skills/.curated/curated-local/SKILL.md",
                b"---\nname: Curated Local\n---\ncurated zip content\n",
            ),
            (
                ".github/workflows-skill/SKILL.md",
                b"---\nname: Ignored GitHub\n---\nmust stay ignored\n",
            ),
        ],
    );
    let installed = SkillService::install_from_zip(&db, &zip_path, &SkillTargetId::WorkBuddy)
        .expect("install .curated skill from local ZIP");
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].skill.directory, "curated-local");
    assert!(!SkillService::get_ssot_dir()
        .unwrap()
        .join("workflows-skill")
        .exists());
}

#[test]
#[serial_test::serial]
fn issue_489_pack_import_enforces_copy_isolation_and_unlinks_disabled_ssot_symlink() {
    let temp = isolated_tempdir().unwrap();
    let _home = HomeEnvGuard::set(temp.path());
    let _storage = StorageGuard::set(SkillStorageLocation::FyAgent);
    let db = Database::memory().unwrap();
    let ssot = SkillService::get_ssot_dir().unwrap();

    // ── Part 1: requires_copy() target (WorkBuddy) replaces an existing SSOT symlink with a real isolated copy ──
    let copy_dir = "wb-copy-iso";
    let ssot_copy_skill = ssot.join(copy_dir);
    write_skill_manifest(&ssot_copy_skill, "wb-v1", "OLD_V1_CONTENT");
    let wb_root = SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy).unwrap();
    fs::create_dir_all(&wb_root).unwrap();
    let wb_dest = wb_root.join(copy_dir);
    if !try_create_dir_symlink(&ssot_copy_skill, &wb_dest) {
        return;
    }

    let mut prev_wb = InstalledSkill {
        id: format!("local:{copy_dir}"),
        name: "wb-v1".to_string(),
        description: None,
        directory: copy_dir.to_string(),
        repo_owner: None,
        repo_name: None,
        repo_branch: None,
        readme_url: None,
        apps: SkillApps::only_target(&SkillTargetId::WorkBuddy),
        installed_at: 1,
        content_hash: Some(SkillService::compute_dir_hash(&ssot_copy_skill).unwrap()),
        updated_at: 1,
        path: None,
    };
    db.save_skill(&prev_wb).unwrap();

    prev_wb.name = "wb-v2".to_string();
    let warnings = SkillService::import_pack_skill(&db, prev_wb, 0, true, |staged| {
        write_skill_manifest(staged, "wb-v2", "NEW_V2_ISOLATED_CONTENT");
        Ok(())
    })
    .expect("import pack skill for WorkBuddy");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    let wb_meta = fs::symlink_metadata(&wb_dest).expect("WorkBuddy dest exists");
    assert!(
        !skill_metadata_is_link(&wb_meta) && wb_meta.is_dir(),
        "WorkBuddy requires_copy() target must never retain a symlink"
    );
    assert!(fs::read_to_string(wb_dest.join("SKILL.md"))
        .unwrap()
        .contains("NEW_V2_ISOLATED_CONTENT"));
    // Mutating SSOT afterward must NOT leak into WorkBuddy's isolated copy.
    fs::write(
        ssot_copy_skill.join("SKILL.md"),
        "---\nname: mutated\n---\nSSOT_MUTATION_AFTER_IMPORT\n",
    )
    .unwrap();
    assert!(
        !fs::read_to_string(wb_dest.join("SKILL.md"))
            .unwrap()
            .contains("SSOT_MUTATION_AFTER_IMPORT"),
        "WorkBuddy destination must be an isolated copy, not aliased to SSOT"
    );

    // ── Part 2: Disabling a formerly enabled SSOT symlink target (Codex) cleanly unlinks it ──
    let link_dir = "dis-link-skill";
    let ssot_link_skill = ssot.join(link_dir);
    write_skill_manifest(&ssot_link_skill, "dis-v1", "OLD_LINKED_CONTENT");
    let codex_root = SkillService::get_target_skills_dir(&SkillTargetId::Codex).unwrap();
    fs::create_dir_all(&codex_root).unwrap();
    let codex_dest = codex_root.join(link_dir);
    assert!(try_create_dir_symlink(&ssot_link_skill, &codex_dest));

    let mut prev_codex = InstalledSkill {
        id: format!("local:{link_dir}"),
        name: "dis-v1".to_string(),
        description: None,
        directory: link_dir.to_string(),
        repo_owner: None,
        repo_name: None,
        repo_branch: None,
        readme_url: None,
        apps: SkillApps::only_target(&SkillTargetId::Codex),
        installed_at: 1,
        content_hash: Some(SkillService::compute_dir_hash(&ssot_link_skill).unwrap()),
        updated_at: 1,
        path: None,
    };
    db.save_skill(&prev_codex).unwrap();

    // Import updated pack with Codex disabled.
    prev_codex.name = "dis-v2".to_string();
    prev_codex.apps = SkillApps::default();
    let warnings = SkillService::import_pack_skill(&db, prev_codex, 0, true, |staged| {
        write_skill_manifest(staged, "dis-v2", "NEW_UPDATED_SSOT_CONTENT");
        Ok(())
    })
    .expect("import pack disabling Codex symlink");
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    let saved = db
        .get_installed_skill(&format!("local:{link_dir}"))
        .unwrap()
        .unwrap();
    assert!(!saved.apps.codex);
    assert_eq!(
        fs::symlink_metadata(&codex_dest).unwrap_err().kind(),
        io::ErrorKind::NotFound,
        "disabled SSOT symlink must be removed so new SSOT content is not exposed"
    );
    assert!(
        fs::read_to_string(ssot_link_skill.join("SKILL.md"))
            .unwrap()
            .contains("NEW_UPDATED_SSOT_CONTENT"),
        "unlinking target projection must leave new SSOT files intact"
    );

    // ── Part 3: Unowned symlink pointing outside SSOT is NEVER unlinked or overwritten ──
    let external_dir = temp.path().join("external-user-skill");
    write_skill_manifest(&external_dir, "external", "USER_EXTERNAL_TARGET");
    let ext_skill_name = "ext-guard-skill";
    let ssot_ext = ssot.join(ext_skill_name);
    write_skill_manifest(&ssot_ext, "ext-v1", "MANAGED_V1");
    let foreign_codex_link = codex_root.join(ext_skill_name);
    let foreign_wb_link = wb_root.join(ext_skill_name);
    assert!(try_create_dir_symlink(&external_dir, &foreign_codex_link));
    assert!(try_create_dir_symlink(&external_dir, &foreign_wb_link));

    let mut prev_ext = InstalledSkill {
        id: format!("local:{ext_skill_name}"),
        name: "ext-v1".to_string(),
        description: None,
        directory: ext_skill_name.to_string(),
        repo_owner: None,
        repo_name: None,
        repo_branch: None,
        readme_url: None,
        apps: SkillApps::only_target(&SkillTargetId::Codex),
        installed_at: 1,
        content_hash: Some(SkillService::compute_dir_hash(&ssot_ext).unwrap()),
        updated_at: 1,
        path: None,
    };
    db.save_skill(&prev_ext).unwrap();

    // Disable Codex (has foreign link) and enable WorkBuddy (has foreign link): both foreign links must stay untouched!
    prev_ext.apps = SkillApps::only_target(&SkillTargetId::WorkBuddy);
    let warnings = SkillService::import_pack_skill(&db, prev_ext, 0, true, |staged| {
        write_skill_manifest(staged, "ext-v2", "MANAGED_V2");
        Ok(())
    })
    .expect("import pack with foreign target links");
    assert_eq!(
        warnings.len(),
        2,
        "both foreign links must report read-only warnings: {warnings:?}"
    );
    assert!(warnings.iter().all(|w| w.contains("SKILL_LINK_READ_ONLY")));
    assert_eq!(fs::read_link(&foreign_codex_link).unwrap(), external_dir);
    assert_eq!(fs::read_link(&foreign_wb_link).unwrap(), external_dir);
    assert!(fs::read_to_string(external_dir.join("SKILL.md"))
        .unwrap()
        .contains("USER_EXTERNAL_TARGET"));
    cleanup_dir_symlink(&foreign_codex_link);
    cleanup_dir_symlink(&foreign_wb_link);
}
