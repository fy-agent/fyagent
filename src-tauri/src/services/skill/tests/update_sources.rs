use super::*;

#[test]
fn persist_updated_skill_metadata_uses_database_apps() {
    let db = Arc::new(Database::memory().expect("memory db"));
    let mut installed = poisoned_skill("owner/repo:skill", "skill");
    installed.name = "old name".to_string();
    installed.apps = SkillApps::only(&AppType::Claude);
    db.save_skill(&installed).expect("seed skill");

    // 模拟下载期间用户将 Skill 从 Claude 切换到 Codex。待写入的 metadata
    // 仍携带下载开始时的旧 apps 快照。
    let authoritative_apps = SkillApps::only(&AppType::Codex);
    db.update_skill_apps(&installed.id, &authoritative_apps)
        .expect("toggle apps");

    let mut updated_metadata = installed.clone();
    updated_metadata.name = "new name".to_string();
    updated_metadata.content_hash = Some("new hash".to_string());
    updated_metadata.updated_at = 42;

    let persisted = SkillService::persist_updated_skill_metadata(&db, &updated_metadata)
        .expect("persist metadata");

    assert_eq!(persisted.name, "new name");
    assert_eq!(persisted.content_hash.as_deref(), Some("new hash"));
    assert_eq!(persisted.updated_at, 42);
    assert_eq!(persisted.apps, authoritative_apps);
    assert_eq!(
        db.get_installed_skill(&installed.id)
            .expect("query skill")
            .expect("skill remains installed")
            .apps,
        authoritative_apps
    );
}

#[test]
fn persist_updated_skill_metadata_does_not_restore_uninstalled_skill() {
    let db = Arc::new(Database::memory().expect("memory db"));
    let installed = poisoned_skill("owner/repo:skill", "skill");
    db.save_skill(&installed).expect("seed skill");

    // 模拟下载期间卸载完成，随后旧的更新任务才尝试落库。
    assert!(db.delete_skill(&installed.id).expect("uninstall skill"));

    let mut updated_metadata = installed.clone();
    updated_metadata.name = "downloaded update".to_string();
    let err = SkillService::persist_updated_skill_metadata(&db, &updated_metadata)
        .expect_err("an uninstalled skill must not be restored");

    assert!(
        err.to_string().contains("Skill no longer installed"),
        "unexpected error: {err}"
    );
    assert!(db
        .get_installed_skill(&installed.id)
        .expect("query skill")
        .is_none());
}

#[test]
fn require_valid_directory_accepts_single_segment_names_only() {
    assert_eq!(
        SkillService::require_valid_directory("my-skill").expect("valid name"),
        "my-skill"
    );
    for bad in [
        "..",
        "../..",
        "../../etc",
        "a/b",
        "a\\b",
        "",
        ".hidden",
        "C:\\evil",
        "/etc",
    ] {
        assert!(
            SkillService::require_valid_directory(bad).is_err(),
            "must reject: {bad:?}"
        );
    }
}

#[test]
fn local_hash_for_update_check_ignores_cached_hash_when_dir_missing() {
    // 换机恢复数据库备份的现场：content_hash 还在库里，SSOT 目录已不在。
    // 必须无视缓存返回 None，让 Skill 进入更新列表以便重建文件；
    // 若信任缓存则界面显示「无更新」，缺失状态被永久掩盖。
    let ssot = tempdir().expect("tempdir");
    assert_eq!(
        SkillService::local_hash_for_update_check(ssot.path(), "my-skill", Some("cached")),
        None
    );
}

#[test]
fn local_hash_for_update_check_uses_cache_when_dir_exists() {
    let ssot = tempdir().expect("tempdir");
    fs::create_dir(ssot.path().join("my-skill")).expect("create skill dir");
    assert_eq!(
        SkillService::local_hash_for_update_check(ssot.path(), "my-skill", Some("cached")),
        Some(("cached".to_string(), false))
    );
}

#[test]
fn local_hash_for_update_check_computes_and_backfills_when_cache_empty() {
    let ssot = tempdir().expect("tempdir");
    let dir = ssot.path().join("my-skill");
    fs::create_dir(&dir).expect("create skill dir");
    fs::write(dir.join("SKILL.md"), "---\nname: x\n---\n").expect("write skill");

    let expected = SkillService::compute_dir_hash(&dir).expect("hash");
    assert_eq!(
        SkillService::local_hash_for_update_check(ssot.path(), "my-skill", None),
        Some((expected, true))
    );
}

#[test]
fn local_hash_for_update_check_keeps_cache_for_invalid_directory() {
    // 非法 directory 无法安全拼路径，做不了存在性检查：有缓存沿用缓存
    // （维持修复前行为），无缓存返回 None。不能因非法值报「可更新」，
    // 否则用户点更新会在 update_skill 的同一校验上硬报错。
    let ssot = tempdir().expect("tempdir");
    assert_eq!(
        SkillService::local_hash_for_update_check(ssot.path(), "../evil", Some("cached")),
        Some(("cached".to_string(), false))
    );
    assert_eq!(
        SkillService::local_hash_for_update_check(ssot.path(), "../evil", None),
        None
    );
}

#[test]
fn resolve_skill_source_dir_returns_repo_root_for_root_level_skill() {
    let temp = tempdir().expect("tempdir");
    write_skill(temp.path(), "Root Skill");

    let resolved = SkillService::resolve_skill_source_dir(temp.path(), "last30days-skill-cn")
        .expect("root-level skill should resolve to the extracted repo root");

    assert_eq!(resolved, temp.path());
}

#[test]
fn resolve_skill_source_dir_returns_direct_nested_directory_when_present() {
    let temp = tempdir().expect("tempdir");
    let nested = temp.path().join("skills").join("nested-skill");
    write_skill(&nested, "Nested Skill");

    let resolved = SkillService::resolve_skill_source_dir(temp.path(), "skills/nested-skill")
        .expect("nested skill should resolve from its relative source path");

    assert_eq!(resolved, nested);
}

#[test]
fn resolve_skill_source_dir_falls_back_to_matching_install_name() {
    let temp = tempdir().expect("tempdir");
    let nested = temp.path().join("skills").join("nested-skill");
    write_skill(&nested, "Nested Skill");

    let resolved = SkillService::resolve_skill_source_dir(temp.path(), "nested-skill")
        .expect("install name should fall back to the matching discovered skill directory");

    assert_eq!(resolved, nested);
}

#[test]
fn resolve_skill_source_dir_falls_back_to_unique_metadata_name() {
    // tencent/WeChatReading: skills.sh returns `weread-skills`, while the
    // repository stores it at skills/SKILL.md with `name: weread-skills`.
    let temp = tempdir().expect("tempdir");
    let skill_dir = temp.path().join("skills");
    write_skill(&skill_dir, "weread-skills");

    let resolved = SkillService::resolve_skill_source_dir(temp.path(), "weread-skills")
        .expect("skillId should resolve through the SKILL.md metadata name");

    assert_eq!(resolved, skill_dir);
}

#[test]
fn resolve_skill_source_dir_rejects_duplicate_metadata_names() {
    let temp = tempdir().expect("tempdir");
    write_skill(&temp.path().join("skills-a"), "duplicate-skill");
    write_skill(&temp.path().join("skills-b"), "duplicate-skill");

    let resolved = SkillService::resolve_skill_source_dir(temp.path(), "duplicate-skill");

    assert!(
        resolved.is_none(),
        "ambiguous metadata names must not select an arbitrary skill directory"
    );
}

#[test]
fn update_lookup_uses_unique_metadata_name_without_overriding_directory_match() {
    let temp = tempdir().expect("tempdir");
    write_skill(&temp.path().join("skills"), "weread-skills");
    let repo = SkillRepo {
        owner: "owner".to_string(),
        name: "repo".to_string(),
        branch: "main".to_string(),
        enabled: true,
    };
    let scan = || {
        let mut skills = Vec::new();
        SkillService::new()
            .scan_dir_recursive(temp.path(), temp.path(), &repo, &mut skills)
            .expect("scan skills");
        skills
    };

    let skills = scan();
    assert_eq!(
        SkillService::find_remote_skill_for_install(&skills, "weread-skills", None)
            .map(|skill| skill.directory.as_str()),
        Some("skills")
    );

    write_skill(&temp.path().join("other"), "weread-skills");
    assert!(
        SkillService::find_remote_skill_for_install(&scan(), "weread-skills", None).is_none(),
        "duplicate metadata names must remain ambiguous during updates"
    );

    write_skill(&temp.path().join("weread-skills"), "Other Skill");
    assert_eq!(
        SkillService::find_remote_skill_for_install(&scan(), "weread-skills", None)
            .map(|skill| skill.directory.as_str()),
        Some("weread-skills"),
        "an exact directory match must keep its original priority"
    );

    let root_only = tempdir().expect("root tempdir");
    write_skill(root_only.path(), "Root Skill");
    let mut root_skills = Vec::new();
    SkillService::new()
        .scan_dir_recursive(root_only.path(), root_only.path(), &repo, &mut root_skills)
        .expect("scan root skill");
    assert!(
        SkillService::find_remote_skill_for_install(&root_skills, "removed-child", None).is_none(),
        "a removed child skill must not fall back to an unrelated root skill"
    );
}

#[test]
fn ordinary_file_ancestor_is_not_a_link_preflight_failure() {
    let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let blocked = home.path().join("blocked");
    fs::write(&blocked, "ordinary file").unwrap();
    SkillService::require_writable_skill_path(&blocked.join("skill")).unwrap();
    assert_eq!(fs::read(&blocked).unwrap(), b"ordinary file");
    assert!(fs::create_dir_all(blocked.join("skill")).is_err());
    #[cfg(target_os = "macos")]
    {
        let linked = home.path().join("linked");
        std::os::unix::fs::symlink(home.path(), &linked).unwrap();
        let error =
            SkillService::require_writable_skill_path(&linked.join("blocked/skill")).unwrap_err();
        assert!(error.to_string().contains("SKILL_LINK_READ_ONLY"));
        assert!(error.to_string().contains("useOrdinaryDirectory"));
        assert!(fs::symlink_metadata(&linked)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read(&blocked).unwrap(), b"ordinary file");
    }
}

#[test]
fn update_lookup_prefers_persisted_source_path_after_metadata_rename() {
    let temp = tempdir().expect("tempdir");
    write_skill(&temp.path().join("skills"), "renamed-skill");
    write_skill(&temp.path().join("weread-skills"), "weread-skills");
    let repo = SkillRepo {
        owner: "owner".to_string(),
        name: "repo".to_string(),
        branch: "main".to_string(),
        enabled: true,
    };
    let mut skills = Vec::new();
    SkillService::new()
        .scan_dir_recursive(temp.path(), temp.path(), &repo, &mut skills)
        .expect("scan skills");

    let stored_url = "https://github.com/owner/repo/blob/main/skills/SKILL.md";
    assert_eq!(
        SkillService::find_remote_skill_for_install(&skills, "weread-skills", Some(stored_url),)
            .map(|skill| skill.directory.as_str()),
        Some("skills"),
        "persisted source path should survive metadata changes and competing matches"
    );
}

#[tokio::test]
#[serial_test::serial]
async fn update_skill_persists_relocated_source_before_metadata_rename() {
    for location in [SkillStorageLocation::FyAgent, SkillStorageLocation::Unified] {
        for (directory, old_path, new_path) in [
            ("weread-skills", "skills", "new-location"),
            ("ordinary-skill", "old/ordinary-skill", "new/ordinary-skill"),
            ("weread-skills", "skills", "."),
        ] {
            let home = tempdir().expect("home");
            let config_dir = home.path().join(".fyagent");
            fs::create_dir_all(&config_dir).expect("isolated config directory");
            // Keep Windows' legacy-HOME fallback out of this destructive test.
            fs::File::create(config_dir.join("fyagent.db")).expect("isolated database sentinel");
            let _home = TestHomeGuard::set(home.path());
            assert_eq!(crate::config::get_app_config_dir(), config_dir);
            let _storage = StorageLocationGuard::set(location);
            let remote = tempdir().expect("remote repo");
            let db = Arc::new(Database::memory().expect("memory db"));
            let service = SkillService {
                repo_fixture: Some(remote.path().to_path_buf()),
                ..SkillService::new()
            };
            let mut installed = poisoned_skill("owner/repo:skill", directory);
            installed.name = directory.to_string();
            installed.apps = SkillApps::only_target(&SkillTargetId::WorkBuddy);
            installed.repo_owner = Some("owner".to_string());
            installed.repo_name = Some("repo".to_string());
            installed.repo_branch = Some("main".to_string());
            installed.readme_url = SkillService::build_skill_doc_url(
                "owner",
                "repo",
                "main",
                &format!("{old_path}/SKILL.md"),
            );
            db.save_skill(&installed).expect("seed installed skill");
            let local = SkillService::get_ssot_dir().unwrap().join(directory);
            assert!(local.starts_with(home.path()), "SSOT must stay isolated");
            write_skill(&local, directory);
            write_skill(&remote.path().join(new_path), directory);

            let updated = service
                .update_skill(&db, &installed.id)
                .await
                .expect("update moved skill");
            let expected_path = if new_path == "." {
                "SKILL.md".to_string()
            } else {
                format!("{new_path}/SKILL.md")
            };
            let expected_url =
                SkillService::build_skill_doc_url("owner", "repo", "main", &expected_path);
            let saved = db.get_installed_skill(&installed.id).unwrap().unwrap();
            assert_eq!(
                updated.readme_url, expected_url,
                "update must return the resolved source URL"
            );
            assert_eq!(
                saved.readme_url, expected_url,
                "the next update must read the new source URL from the DB"
            );
            assert_eq!(saved.directory, installed.directory);
            assert_eq!(saved.apps, installed.apps);
            assert_eq!(saved.installed_at, installed.installed_at);
            assert_eq!(
                saved.content_hash,
                Some(SkillService::compute_dir_hash(&local).unwrap())
            );
            let deployed = SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
                .unwrap()
                .join(directory);
            assert_eq!(
                SkillService::compute_dir_hash(&deployed).unwrap(),
                SkillService::compute_dir_hash(&local).unwrap()
            );
            assert!(service.check_updates(&db).await.unwrap().is_empty());

            write_skill(&remote.path().join(new_path), "renamed-skill");
            // Competing directory/name matches must not override the saved source.
            write_skill(&remote.path().join(directory), directory);
            let updates = service
                .check_updates(&db)
                .await
                .expect("check renamed skill");
            assert_eq!(
                updates.len(),
                1,
                "renamed skill must not silently disappear from update checks"
            );
            let updated = service
                .update_skill(&db, &installed.id)
                .await
                .expect("update renamed skill");
            assert_eq!(updated.name, "renamed-skill");
            assert_eq!(updated.readme_url, expected_url);
            assert_eq!(updated.directory, installed.directory);
            assert_eq!(updated.apps, installed.apps);
            assert_eq!(
                SkillService::read_skill_name_desc(&local.join("SKILL.md"), directory).0,
                "renamed-skill"
            );
            assert_eq!(
                SkillService::read_skill_name_desc(&deployed.join("SKILL.md"), directory).0,
                "renamed-skill"
            );
            assert!(service.check_updates(&db).await.unwrap().is_empty());
        }
    }
}

#[test]
fn replace_dest_with_copy_rejects_empty_source_without_touching_existing_dest() {
    let temp = tempdir().expect("tempdir");
    let source = temp.path().join("source-skill");
    let dest = temp.path().join("app-skills").join("source-skill");
    fs::create_dir_all(&source).expect("create empty source");
    write_skill(&dest, "Existing Skill");

    let err = SkillService::replace_dest_with_copy(&source, &dest, "source-skill", true)
        .expect_err("empty source should not replace existing app skill");

    assert!(
        err.to_string().contains("SKILL.md"),
        "unexpected error: {err:#}"
    );
    assert!(
        dest.join("SKILL.md").is_file(),
        "existing destination skill should be preserved"
    );
}

#[test]
fn resolve_skill_source_dir_rejects_same_name_wrapper_without_skill_md() {
    // 复刻 issue #4141：ast-grep/agent-skill 结构。仓库根下有同名目录 ast-grep/
    // （plugin 包，无 SKILL.md），真正的 skill 在 ast-grep/skills/ast-grep/SKILL.md。
    let temp = tempdir().expect("tempdir");
    let wrapper = temp.path().join("ast-grep");
    fs::create_dir_all(wrapper.join(".claude-plugin")).expect("create wrapper plugin dir");
    fs::write(
        wrapper.join(".claude-plugin").join("plugin.json"),
        "{\"name\":\"ast-grep\"}",
    )
    .expect("write plugin.json");
    let real_skill = wrapper.join("skills").join("ast-grep");
    write_skill(&real_skill, "ast-grep");

    // directory 只给了 skill 名 "ast-grep"（skills.sh API 的语义），不能命中空壳 wrapper。
    let resolved = SkillService::resolve_skill_source_dir(temp.path(), "ast-grep")
        .expect("should resolve to the inner skill dir, not the same-name wrapper");

    assert_eq!(resolved, real_skill);
    assert!(resolved.join("SKILL.md").is_file());
}

#[test]
fn resolve_skill_source_dir_finds_two_level_catalog_skill() {
    // catalog layout：skills/category/foo/SKILL.md（depth 3，find_skill_dir_by_name 可达）。
    let temp = tempdir().expect("tempdir");
    let catalog_skill = temp.path().join("skills").join("category").join("foo");
    write_skill(&catalog_skill, "Foo Skill");

    let resolved = SkillService::resolve_skill_source_dir(temp.path(), "foo")
        .expect("should resolve the two-level catalog skill by name");

    assert_eq!(resolved, catalog_skill);
}

#[test]
fn resolve_skill_source_dir_returns_none_for_wrapper_without_inner_skill() {
    // 同名 wrapper 存在、无 SKILL.md，且无 inner skill / root SKILL.md 可兜底时，
    // 必须返回 None——守住 #4141 这个 bug class 的负例（不能把空壳目录当源目录）。
    let temp = tempdir().expect("tempdir");
    let wrapper = temp.path().join("ast-grep");
    fs::create_dir_all(wrapper.join(".claude-plugin")).expect("create wrapper plugin dir");
    fs::write(
        wrapper.join(".claude-plugin").join("plugin.json"),
        "{\"name\":\"ast-grep\"}",
    )
    .expect("write plugin.json");

    let resolved = SkillService::resolve_skill_source_dir(temp.path(), "ast-grep");
    assert!(
        resolved.is_none(),
        "wrapper dir without SKILL.md and no inner skill must resolve to None, got {:?}",
        resolved
    );
}

#[test]
fn resolve_skill_source_dir_returns_none_when_no_skill_md_anywhere() {
    let temp = tempdir().expect("tempdir");
    fs::create_dir_all(temp.path().join("skills").join("foo")).expect("create empty skill dir");
    fs::write(temp.path().join("README.md"), "no skills here").expect("write README");

    let resolved = SkillService::resolve_skill_source_dir(temp.path(), "foo");
    assert!(
        resolved.is_none(),
        "no SKILL.md anywhere must resolve to None"
    );
}

#[test]
fn choose_doc_path_prefers_resolved_source_over_stale_readme_url() {
    // #6111 现场还原：skills.sh 安装嵌套目录 skill——directory 是 skillId
    // （末级目录名），readme_url 是仓库根 URL，真实嵌套路径只能来自
    // 解析出的源目录。若退回"readme_url 提取优先、directory 拼接兜底"，
    // 本断言即失败（旧逻辑产出 alibabacloud-cli-guidance/SKILL.md → 404）。
    let doc_path = SkillService::choose_doc_path(
        Some("skills/developertools/solutions/alibabacloud-cli-guidance/SKILL.md".to_string()),
        Some("https://github.com/aliyun/alibabacloud-aiops-skills"),
        "alibabacloud-cli-guidance",
    );
    assert_eq!(
        doc_path,
        "skills/developertools/solutions/alibabacloud-cli-guidance/SKILL.md"
    );
}

#[test]
fn choose_doc_path_falls_back_to_readme_url_path_then_directory() {
    // 无解析结果（SSOT 目录已存在、未重新下载）时沿用旧 readme_url 的仓库内
    // 路径，兼容 blob/tree 两种格式并补 SKILL.md 后缀
    let doc_path = SkillService::choose_doc_path(
        None,
        Some("https://github.com/o/r/tree/main/skills/foo"),
        "foo",
    );
    assert_eq!(doc_path, "skills/foo/SKILL.md");

    // 旧 readme_url 已是完整文档路径时原样保留
    let doc_path = SkillService::choose_doc_path(
        None,
        Some("https://github.com/o/r/blob/main/skills/foo/SKILL.md"),
        "foo",
    );
    assert_eq!(doc_path, "skills/foo/SKILL.md");

    // 两者都没有时按 directory 拼接
    let doc_path = SkillService::choose_doc_path(None, None, "skills/foo");
    assert_eq!(doc_path, "skills/foo/SKILL.md");
}

#[test]
fn doc_path_for_source_returns_repo_relative_skill_md_path() {
    let temp = tempdir().expect("tempdir");
    let nested = temp
        .path()
        .join("skills")
        .join("developertools")
        .join("solutions")
        .join("foo");
    fs::create_dir_all(&nested).expect("create nested dirs");

    assert_eq!(
        SkillService::doc_path_for_source(temp.path(), &nested),
        Some("skills/developertools/solutions/foo/SKILL.md".to_string())
    );
    // 源目录即仓库根：文档路径就是根下的 SKILL.md
    assert_eq!(
        SkillService::doc_path_for_source(temp.path(), temp.path()),
        Some("SKILL.md".to_string())
    );
    // 仓库根之外：None（调用方已做包含性校验，防御性兜底）
    assert_eq!(
        SkillService::doc_path_for_source(temp.path(), std::path::Path::new("/elsewhere")),
        None
    );
}
