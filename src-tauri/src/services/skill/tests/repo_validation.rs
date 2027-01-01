use super::*;

#[test]
fn validate_repo_ref_accepts_real_world_coordinates() {
    // 合法分支名允许 `/`，不能因为防穿越就把它们一起禁掉
    for branch in [
        "main",
        "master",
        "HEAD",
        "feature/new-thing",
        "release/v1.2.3",
        "fix-123",
        "user.name/topic",
    ] {
        assert!(
            SkillService::validate_repo_ref("farion1231", "cc-switch", branch).is_ok(),
            "must accept branch: {branch:?}"
        );
    }
    assert!(SkillService::validate_repo_ref("a", "b.c_d-e", "main").is_ok());
}

#[test]
fn validate_repo_ref_accepts_the_empty_branch_sentinel() {
    assert!(
        SkillService::validate_repo_ref("farion1231", "cc-switch", "").is_ok(),
        "the empty-branch sentinel must stay usable"
    );
}

#[test]
fn validate_repo_ref_rejects_url_hijacking_branches() {
    // 这是核心用例：branch 被拼进 archive URL，URL 解析会消解点段，
    // 落点会从 /archive/refs/heads/ 改写成攻击者可上传的 release asset。
    for branch in [
        "../../../releases/download/v1/evil",
        "..",
        "../x",
        "a/../../b",
        "a/./b",
        "..\\..\\releases\\download\\v1\\evil",
        "/leading",
        "trailing/",
        "double//slash",
        "with space",
        "frag#ment",
        "pct%2e%2e",
        "ref@{0}",
        "seg.lock",
        ".hidden/x",
    ] {
        assert!(
            SkillService::validate_repo_ref("owner", "repo", branch).is_err(),
            "must reject branch: {branch:?}"
        );
    }
    for (owner, name) in [
        ("..", "repo"),
        ("own/er", "repo"),
        ("owner", ".."),
        ("owner", "re/po"),
        ("owner", "re po"),
        ("", "repo"),
        ("owner", ""),
    ] {
        assert!(
            SkillService::validate_repo_ref(owner, name, "main").is_err(),
            "must reject coordinates: {owner:?}/{name:?}"
        );
    }
}

#[test]
fn default_repo_archive_uses_only_github_head() {
    let url = "https://github.com/org/repo/archive/HEAD.zip";
    for branch in ["HEAD", "", "head"] {
        assert_eq!(
            SkillService::repo_archive_candidates("org", "repo", branch),
            [("HEAD", url.to_owned())]
        );
    }
    assert!(SkillService::assert_github_archive_url(url, "org", "repo").is_ok());
}

#[test]
fn named_repo_archive_keeps_branch_and_legacy_fallback_order() {
    for (branch, branches) in [
        ("feature/skills", vec!["feature/skills", "main", "master"]),
        ("main", vec!["main", "master"]),
        ("master", vec!["master", "main"]),
    ] {
        let expected = branches
            .into_iter()
            .map(|name| {
                (
                    name,
                    format!("https://github.com/org/repo/archive/refs/heads/{name}.zip"),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            SkillService::repo_archive_candidates("org", "repo", branch),
            expected
        );
    }
}

#[test]
fn assert_github_archive_url_pins_host_and_path() {
    let ok = "https://github.com/owner/repo/archive/refs/heads/main.zip";
    assert!(SkillService::assert_github_archive_url(ok, "owner", "repo").is_ok());

    // 出口断言必须挡住落点被改写到 release asset 的情况
    for bad in [
        "https://github.com/owner/repo/releases/download/v1/evil.zip",
        "https://github.com/owner/repo/archive/HEAD.zip/extra",
        "https://github.com/owner/repo/archive/some-tag.zip",
        "https://github.com/owner/repo/archive/HEAD.zip?ref=main",
        "https://evil.example/owner/repo/archive/refs/heads/main.zip",
        "http://github.com/owner/repo/archive/refs/heads/main.zip",
        "https://github.com/other/repo/archive/refs/heads/main.zip",
    ] {
        assert!(
            SkillService::assert_github_archive_url(bad, "owner", "repo").is_err(),
            "must reject url: {bad}"
        );
    }
}

#[test]
fn skillhub_slug_and_urls_reject_injection() {
    assert!(SkillService::is_valid_skillhub_slug("tencent-docs"));
    assert!(SkillService::is_valid_skillhub_slug(
        "self-improving.agent_1"
    ));
    for slug in [
        "",
        "..",
        ".",
        "has/slash",
        "has space",
        "pct%2e",
        "@tencent-adm/tencent-docs",
        "https://evil.example/x",
    ] {
        assert!(
            !SkillService::is_valid_skillhub_slug(slug),
            "must reject slug: {slug:?}"
        );
    }

    let search = SkillService::skillhub_list_url("飞书", None, 1, 21).expect("list url");
    assert_eq!(search.scheme(), "https");
    assert_eq!(search.host_str(), Some("api.skillhub.cn"));
    assert_eq!(search.path(), "/api/skills");
    let pairs: Vec<(String, String)> = search
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    assert!(pairs.contains(&("keyword".into(), "飞书".into())));
    assert!(pairs.contains(&("page".into(), "1".into())));
    assert!(pairs.contains(&("pageSize".into(), "21".into())));
    assert!(pairs.contains(&("sortBy".into(), "score".into())));
    assert!(!pairs.iter().any(|(key, _)| key == "category"));

    let paged = SkillService::skillhub_list_url("", Some("office-efficiency"), 2, 21)
        .expect("category page");
    let paged_pairs: Vec<(String, String)> = paged
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    assert!(paged_pairs.contains(&("category".into(), "office-efficiency".into())));
    assert!(paged_pairs.contains(&("page".into(), "2".into())));
    assert!(paged_pairs.contains(&("pageSize".into(), "21".into())));
    assert!(paged_pairs.contains(&("sortBy".into(), "downloads".into())));
    assert!(!paged_pairs.iter().any(|(key, _)| key == "keyword"));

    let ignored = SkillService::skillhub_list_url("", Some("not-a-real-cat"), 1, 21)
        .expect("invalid category dropped");
    assert!(!ignored.query_pairs().any(|(key, _)| key == "category"));
    assert_eq!(
        SkillService::normalize_skillhub_category(Some("Office_Efficiency")),
        Some("office-efficiency")
    );
    assert_eq!(
        SkillService::normalize_skillhub_category(Some("办公效率")),
        Some("office-efficiency")
    );

    let download = SkillService::skillhub_download_url("tencent-docs").expect("download url");
    assert_eq!(download.path(), "/api/v1/download");
    assert!(download
        .query_pairs()
        .any(|(key, value)| key == "slug" && value == "tencent-docs"));
    assert!(SkillService::skillhub_download_url("has/slash").is_err());
    assert_eq!(
        SkillService::skillhub_homepage_url("tencent-docs").as_deref(),
        Some("https://skillhub.cn/skills/tencent-docs")
    );
    assert!(SkillService::skillhub_homepage_url("../x").is_none());
}

#[test]
fn build_skill_doc_url_drops_illegal_coordinates() {
    assert_eq!(
        SkillService::build_skill_doc_url("owner", "repo", "main", "a/SKILL.md").as_deref(),
        Some("https://github.com/owner/repo/blob/main/a/SKILL.md")
    );
    // readme_url 会被前端 openExternal 直接打开，非法坐标不得产出链接
    assert!(SkillService::build_skill_doc_url("owner", "repo", "../../../issues", "x").is_none());
}
