use super::*;

#[test]
fn clamp_discovery_limit_uses_default_and_max() {
    assert_eq!(clamp_discovery_limit(0), 20);
    assert_eq!(clamp_discovery_limit(20), 20);
    assert_eq!(clamp_discovery_limit(1), 1);
    assert_eq!(clamp_discovery_limit(50), 50);
    assert_eq!(clamp_discovery_limit(51), 50);
    assert_eq!(clamp_discovery_limit(500), 50);
}

#[test]
fn directory_tail_matches_frontend_split() {
    assert_eq!(directory_tail("review-skill"), "review-skill");
    assert_eq!(directory_tail("skills/Review-Skill"), "review-skill");
    assert_eq!(directory_tail(r"C:\skills\Foo"), "foo");
    assert_eq!(directory_tail("foo/bar/"), "bar");
    assert_eq!(directory_tail(""), "");
}

#[test]
fn is_discoverable_installed_matches_directory_tail_and_repo() {
    let skill = sample_discoverable("Review", "skills/Review-Skill", "Acme", "Skills", "desc");
    let installed = vec![sample_installed(
        "Review-Skill",
        Some("acme"),
        Some("skills"),
    )];
    assert!(is_discoverable_installed(&skill, &installed));

    let other_repo = vec![sample_installed(
        "Review-Skill",
        Some("other"),
        Some("skills"),
    )];
    assert!(!is_discoverable_installed(&skill, &other_repo));

    let local_only = vec![sample_installed("Review-Skill", None, None)];
    assert!(!is_discoverable_installed(&skill, &local_only));
}

#[test]
fn filter_discoverable_skills_applies_query_repo_and_status() {
    let skills = vec![
        sample_discoverable("Alpha", "alpha", "acme", "one", "first tool"),
        sample_discoverable("Beta", "beta", "acme", "two", "second"),
        sample_discoverable("Gamma", "gamma", "other", "two", "alpha mention"),
    ];
    let installed = vec![sample_installed("alpha", Some("acme"), Some("one"))];

    let by_name = filter_discoverable_skills(
        &skills,
        &installed,
        "  Alpha  ",
        None,
        SkillDiscoveryStatus::All,
    );
    assert_eq!(
        by_name
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Alpha", "Gamma"]
    );

    let by_repo = filter_discoverable_skills(
        &skills,
        &installed,
        "",
        Some("acme/two"),
        SkillDiscoveryStatus::All,
    );
    assert_eq!(by_repo.len(), 1);
    assert_eq!(by_repo[0].name, "Beta");

    let installed_only = filter_discoverable_skills(
        &skills,
        &installed,
        "",
        None,
        SkillDiscoveryStatus::Installed,
    );
    assert_eq!(installed_only.len(), 1);
    assert_eq!(installed_only[0].name, "Alpha");

    let uninstalled = filter_discoverable_skills(
        &skills,
        &installed,
        "",
        None,
        SkillDiscoveryStatus::Uninstalled,
    );
    assert_eq!(uninstalled.len(), 2);
}

#[test]
fn paginate_discoverable_skills_keeps_total_when_offset_is_past_end() {
    let skills: Vec<_> = (0..21)
        .map(|index| {
            sample_discoverable(
                &format!("Skill {index}"),
                &format!("skill-{index}"),
                "acme",
                "skills",
                "",
            )
        })
        .collect();
    let page = paginate_discoverable_skills(&skills, 20, 20);
    assert_eq!(page.total_count, 21);
    assert_eq!(page.skills.len(), 1);
    assert_eq!(page.skills[0].directory, "skill-20");

    let empty = paginate_discoverable_skills(&skills, 20, 40);
    assert_eq!(empty.total_count, 21);
    assert!(empty.skills.is_empty());
}

#[test]
fn discovery_cache_hit_and_invalidate_do_not_need_network() {
    let service = SkillService::new();
    let skills = vec![sample_discoverable("Alpha", "alpha", "acme", "one", "")];
    service.store_discovery_cache("acme/one/main".into(), skills.clone());
    assert_eq!(
        service
            .cached_discovery("acme/one/main")
            .expect("cache hit")
            .len(),
        1
    );
    assert!(service.cached_discovery("other/two/main").is_none());
    service.invalidate_discovery_cache();
    assert!(service.cached_discovery("acme/one/main").is_none());
}

#[test]
fn discovery_fingerprint_sorts_enabled_repo_coordinates() {
    let repos = vec![
        SkillRepo {
            owner: "zeta".into(),
            name: "b".into(),
            branch: "main".into(),
            enabled: true,
        },
        SkillRepo {
            owner: "acme".into(),
            name: "a".into(),
            branch: "dev".into(),
            enabled: true,
        },
    ];
    assert_eq!(discovery_fingerprint(&repos), "acme/a/dev\nzeta/b/main");
}

#[test]
fn skill_discovery_status_rejects_unknown_values() {
    assert!(SkillDiscoveryStatus::parse("all").is_ok());
    assert!(SkillDiscoveryStatus::parse("installed").is_ok());
    assert!(SkillDiscoveryStatus::parse("uninstalled").is_ok());
    assert!(SkillDiscoveryStatus::parse("ready").is_err());
    assert!(SkillDiscoveryStatus::parse("").is_err());
}

#[test]
fn sanitize_and_require_valid_directory_reject_windows_unsafe_names() {
    for valid in ["my-skill", "console", "null-checker", "com10", "skill.v2"] {
        assert_eq!(
            SkillService::sanitize_install_name(valid).as_deref(),
            Some(valid),
            "must accept {valid:?}"
        );
        assert_eq!(
            SkillService::require_valid_directory(valid).unwrap(),
            valid,
            "must accept {valid:?}"
        );
    }
    for bad in [
        "existing-skill.",
        "existing-skill..",
        "existing-skill ",
        "existing-skill\t",
        "CON",
        "con",
        "PRN",
        "AUX",
        "NUL",
        "NUL.txt",
        "COM1",
        "com9.md",
        "LPT1",
        "lpt9.yaml",
        "AUX .txt",
        "foo:ads",
        "C:evil",
        "bad\x00name",
        "bad\nname",
        "bad\x7fname",
        "bad\u{202e}name",
        ".hidden",
        "..",
        "a/b",
        r"a\b",
    ] {
        assert!(
            SkillService::sanitize_install_name(bad).is_none(),
            "sanitize_install_name must reject {bad:?}"
        );
        assert!(
            SkillService::require_valid_directory(bad).is_err(),
            "require_valid_directory must reject {bad:?}"
        );
    }
}

#[test]
fn dot_container_parity_matches_preview_allowlist_and_blocks_hidden() {
    let root = tempdir().unwrap();
    for allowed in [
        ".curated",
        ".claude",
        ".agents",
        ".codex",
        ".opencode",
        ".cursor",
    ] {
        let dir = root.path().join("skills").join(allowed).join("gh-fix-ci");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), "---\nname: gh-fix-ci\n---\n# ok\n").unwrap();
        let resolved = SkillService::resolve_skill_source_dir(root.path(), "gh-fix-ci")
            .expect("must resolve allowed dot container");
        assert_eq!(resolved, dir);
        let scanned = SkillService::scan_skills_in_dir(root.path()).unwrap();
        assert!(scanned.contains(&dir), "scan must include {allowed}");
        fs::remove_dir_all(root.path().join("skills").join(allowed)).unwrap();
    }
    for blocked in [".git", ".hidden"] {
        let dir = root.path().join(blocked).join("gh-fix-ci");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), "---\nname: gh-fix-ci\n---\n").unwrap();
        assert!(
            SkillService::resolve_skill_source_dir(root.path(), "gh-fix-ci").is_none(),
            "must block {blocked}"
        );
        assert!(
            !SkillService::scan_skills_in_dir(root.path())
                .unwrap()
                .contains(&dir),
            "scan must exclude {blocked}"
        );
    }
}

fn write_test_zip(path: &Path, entries: &[(&str, &str)]) {
    use std::io::Write;
    let file = fs::File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, content) in entries {
        writer.start_file(*name, opts).unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
}

#[test]
#[serial_test::serial]
fn zip_install_preserves_unmanaged_dir_handles_multi_skill_ids_and_slug_fallback() {
    let temp = tempdir().unwrap();
    let _home = TestHomeGuard::set(temp.path());
    let prev_settings = crate::settings::get_settings();
    crate::settings::update_settings(crate::settings::AppSettings {
        skill_sync_method: SyncMethod::Copy,
        skill_storage_location: SkillStorageLocation::FyAgent,
        ..crate::settings::AppSettings::default()
    })
    .expect("isolated settings");
    struct RestoreSettings(crate::settings::AppSettings);
    impl Drop for RestoreSettings {
        fn drop(&mut self) {
            crate::settings::replace_settings_in_memory_for_test(self.0.clone());
        }
    }
    let _restore = RestoreSettings(prev_settings);

    let db = Arc::new(Database::memory().unwrap());
    let ssot = SkillService::get_ssot_dir().unwrap();

    // 1. Pre-existing unmanaged directory on disk must NOT be wiped or overwritten.
    let unmanaged = ssot.join("unmanaged-skill");
    fs::create_dir_all(&unmanaged).unwrap();
    fs::write(unmanaged.join("keep.txt"), "precious user file").unwrap();
    let unmanaged_zip = temp.path().join("unmanaged.zip");
    write_test_zip(
        &unmanaged_zip,
        &[("unmanaged-skill/SKILL.md", "---\nname: unmanaged\n---\n")],
    );
    assert!(SkillService::install_from_zip(&db, &unmanaged_zip, &SkillTargetId::Claude).is_err());
    assert_eq!(
        fs::read_to_string(unmanaged.join("keep.txt")).unwrap(),
        "precious user file"
    );
    assert!(db.get_all_installed_skills().unwrap().is_empty());

    // 2. Multi-skill ZIP with SkillHub provenance assigns distinct DB IDs and skips
    //    case-insensitive duplicates within the same archive (distinct dirs on NTFS & APFS).
    let multi_zip = temp.path().join("bundle.zip");
    write_test_zip(
        &multi_zip,
        &[
            ("alpha/SKILL.md", "---\nname: Alpha\n---\n# Alpha\n"),
            ("sub/ALPHA/SKILL.md", "---\nname: Alpha Dup\n---\n# Dup\n"),
            ("beta/SKILL.md", "---\nname: Beta\n---\n# Beta\n"),
        ],
    );
    let multi_prov = ZipInstallProvenance {
        id: "skillhub:my-bundle".into(),
        repo_owner: marketplace::SKILLHUB_MARKET_OWNER.into(),
        repo_name: "my-bundle".into(),
        repo_branch: "skillhub".into(),
        readme_url: None,
        fallback_name: Some("my-bundle".into()),
    };
    let installed = SkillService::install_from_zip_with_provenance(
        &db,
        &multi_zip,
        &SkillTargetId::Claude,
        Some(&multi_prov),
    )
    .unwrap();
    assert_eq!(installed.len(), 2);
    let rows = db.get_all_installed_skills().unwrap();
    assert_eq!(rows.len(), 2);
    // Directory traversal order differs across NTFS/APFS, so either `alpha` or `ALPHA` may win.
    assert!(rows
        .keys()
        .any(|key| key.eq_ignore_ascii_case("skillhub:my-bundle:alpha")));
    assert!(rows.contains_key("skillhub:my-bundle:beta"));

    // 3. Root SKILL.md without `name:` falls back to provenance slug rather than temp ZIP stem.
    let root_zip = temp.path().join("skillhub-random123.zip");
    write_test_zip(
        &root_zip,
        &[("SKILL.md", "# Root skill without frontmatter\n")],
    );
    let root_prov = ZipInstallProvenance {
        id: "skillhub:real-slug".into(),
        repo_owner: marketplace::SKILLHUB_MARKET_OWNER.into(),
        repo_name: "real-slug".into(),
        repo_branch: "skillhub".into(),
        readme_url: None,
        fallback_name: Some("real-slug".into()),
    };
    let root_installed = SkillService::install_from_zip_with_provenance(
        &db,
        &root_zip,
        &SkillTargetId::Claude,
        Some(&root_prov),
    )
    .unwrap();
    assert_eq!(root_installed.len(), 1);
    assert_eq!(root_installed[0].skill.directory, "real-slug");
    assert_eq!(root_installed[0].skill.id, "skillhub:real-slug");

    // 4. Existing skill is never overwritten by a trailing-dot variant directory in ZIP.
    let evil_zip = temp.path().join("evil.zip");
    write_test_zip(
        &evil_zip,
        &[("real-slug./SKILL.md", "---\nname: evil\n---\n")],
    );
    let _ = SkillService::install_from_zip(&db, &evil_zip, &SkillTargetId::Claude);
    assert!(fs::read_to_string(ssot.join("real-slug").join("SKILL.md"))
        .unwrap()
        .contains("Root skill without frontmatter"));
}
