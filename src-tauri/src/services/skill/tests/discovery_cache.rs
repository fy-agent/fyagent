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
