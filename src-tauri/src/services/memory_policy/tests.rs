use super::*;
use serde_json::{from_value, json, to_value};

const NOW: i64 = 1_800_000_000;

fn set(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|s| s.to_string()).collect()
}

fn capture(id: &str) -> Capture {
    Capture {
        id: id.into(),
        revision: 5,
        text: "draft".into(),
        source: Provenance {
            origin: Origin::Conversation,
            locator: "meeting-12".into(),
            captured_at: NOW - 10,
        },
        confidence: Confidence::ModelInferred,
    }
}

fn review(project: Option<&str>) -> Review {
    let allowed_agents = set(&["a", "b", "c"]);
    Review {
        text: "reviewed".into(),
        scope: match project {
            Some(id) => UserScope::Project {
                project_id: id.into(),
                allowed_agents,
            },
            None => UserScope::Personal { allowed_agents },
        },
        expiry: Expiry::Manual,
        rule_key: None,
    }
}

fn entry(id: &str, project: Option<&str>) -> MemoryItem {
    capture(id)
        .confirm(5, review(project), NOW, &Floors::default())
        .unwrap()
}

fn context<'a>(empty: &'a BTreeSet<String>) -> Context<'a> {
    Context {
        agent: "a",
        project_id: Some("p"),
        now: NOW,
        excluded: empty,
        prefer_project: empty,
        team: None,
    }
}

fn selected_ids<'a>(list: &'a [MemoryItem], floors: &Floors, ctx: &Context<'a>) -> Vec<&'a str> {
    inspect(list, floors, ctx)
        .unwrap()
        .selected()
        .unwrap()
        .iter()
        .map(|x| x.id.as_str())
        .collect()
}

#[test]
fn restored_capture_is_never_an_item_and_requires_current_review() {
    let draft = capture("id");
    let data = to_value(&draft).unwrap();
    assert!(from_value::<MemoryItem>(data.clone()).is_err());
    let restored = from_value::<Capture>(data).unwrap();
    assert!(!restored.review_due(NOW));
    assert!(restored.review_due(NOW - 10 + 30 * 86400));
    let floors = Floors::default();
    assert!(matches!(
        restored.confirm(4, review(None), NOW, &floors),
        Err(PolicyError::Stale)
    ));
    let approved = restored
        .confirm(5, review(Some("p")), NOW, &floors)
        .unwrap();
    assert_eq!(approved.revision, 6);
    assert_eq!(approved.text, "reviewed");
    assert_eq!(approved.source.locator, "meeting-12");
    assert_eq!(approved.source.captured_at, NOW - 10);
    assert_eq!(approved.confidence, Confidence::UserConfirmed);
    assert_eq!(restored.confidence, Confidence::ModelInferred);
    let mut row = to_value(&approved).unwrap();
    row["automatic"] = json!(true);
    assert!(from_value::<MemoryItem>(row).is_err());
    let mut row = to_value(&approved).unwrap();
    row["source"]["override"] = json!(true);
    assert!(from_value::<MemoryItem>(row).is_err());
}

#[test]
fn malformed_provenance_invalid_whitelist_and_expired_review_do_not_promote() {
    let mut draft = capture("id");
    let f = Floors::default();
    for (source, when) in [(" ", NOW), ("id", 0), ("id", NOW + 1)] {
        draft.source.locator = source.into();
        draft.source.captured_at = when;
        assert!(draft.confirm(5, review(None), NOW, &f).is_err());
    }
    let mut r = review(None);
    r.expiry = Expiry::Until(NOW);
    assert!(capture("id").confirm(5, r, NOW, &f).is_err());
    let mut r = review(None);
    r.scope = UserScope::Personal {
        allowed_agents: set(&[" "]),
    };
    assert!(capture("id").confirm(5, r, NOW, &f).is_err());
    let mut d = capture("id");
    d.revision = u64::MAX;
    assert!(d.confirm(u64::MAX, review(None), NOW, &f).is_err());
}

#[test]
fn project_and_agent_filters_apply_before_preview_and_at_expiry() {
    let empty = set(&[]);
    let mut ctx = context(&empty);
    let f = Floors::default();
    let mut entries = vec![
        entry("P", Some("p")),
        entry("Q", Some("q")),
        entry("me", None),
        entry("paused", None),
    ];
    entries[0].expiry = Expiry::Until(NOW + 1);
    entries[3].paused = true;
    let plan = inspect(&entries, &f, &ctx).unwrap();
    assert_eq!(plan.visible.len(), 2);
    assert_eq!(selected_ids(&entries, &f, &ctx), ["P", "me"]);
    ctx.now += 1;
    assert_eq!(selected_ids(&entries, &f, &ctx), ["me"]);
    ctx.project_id = Some("q");
    assert_eq!(selected_ids(&entries, &f, &ctx), ["Q", "me"]);
    ctx.agent = "d";
    assert!(selected_ids(&entries, &f, &ctx).is_empty());
    ctx.agent = "a";
    ctx.project_id = None;
    assert_eq!(selected_ids(&entries, &f, &ctx), ["me"]);
    entries[2].confidence = Confidence::Unknown;
    assert!(inspect(&entries, &f, &ctx).is_err());
}

#[test]
fn conflict_needs_explicit_choice_and_selection_is_final() {
    let empty = set(&[]);
    let mut ctx = context(&empty);
    let f = Floors::default();
    let mut entries = [
        entry("me", None),
        entry("project", Some("p")),
        entry("another", None),
    ];
    entries[0].text = "English".into();
    for r in &mut entries[..2] {
        r.rule_key = Some("lang".into());
    }
    let plan = inspect(&entries, &f, &ctx).unwrap();
    assert!(plan.conflicts.contains("lang"));
    assert!(matches!(plan.selected(), Err(PolicyError::Conflict)));
    let keys = set(&["lang"]);
    ctx.prefer_project = &keys;
    assert_eq!(selected_ids(&entries, &f, &ctx), ["project", "another"]);
    let excluded = set(&["another"]);
    ctx.excluded = &excluded;
    assert_eq!(selected_ids(&entries, &f, &ctx), ["project"]);
    ctx.prefer_project = &empty;
    let excluded = set(&["project"]);
    ctx.excluded = &excluded;
    assert_eq!(selected_ids(&entries, &f, &ctx), ["me", "another"]);
    let excluded = set(&["unknown"]);
    ctx.excluded = &excluded;
    assert!(matches!(
        inspect(&entries, &f, &ctx),
        Err(PolicyError::Stale)
    ));
}

fn team_rule() -> MemoryItem {
    let mut r = entry("required", None);
    r.scope = Scope::TeamReadOnly {
        team_id: "team".into(),
        required: true,
    };
    r.rule_key = Some("lang".into());
    r.source.origin = Origin::TeamPublication;
    r
}

#[test]
fn only_current_native_team_input_can_contribute_and_cannot_be_bypassed() {
    let empty = set(&[]);
    let mut ctx = context(&empty);
    let mut floors = Floors::default();
    let mut rules = [team_rule()];
    assert!(inspect(&rules, &floors, &ctx).is_err());
    assert!(matches!(
        revoke(&rules[0], 6, &mut floors, Action::Withdraw),
        Err(PolicyError::ReadOnly)
    ));
    ctx.team = Some(TeamLease {
        team_id: "team",
        expires_at: NOW + 1,
        rules: &rules,
    });
    assert_eq!(selected_ids(&[], &floors, &ctx), ["required"]);
    let excluded = set(&["required"]);
    ctx.excluded = &excluded;
    assert!(matches!(
        inspect(&[], &floors, &ctx),
        Err(PolicyError::Required)
    ));
    ctx.excluded = &empty;
    ctx.now += 1;
    assert!(matches!(
        inspect(&[], &floors, &ctx),
        Err(PolicyError::LeaseExpired)
    ));
    ctx.now = NOW;
    ctx.team = Some(TeamLease {
        team_id: "other",
        expires_at: NOW + 1,
        rules: &rules,
    });
    assert!(inspect(&[], &floors, &ctx).is_err());
    rules[0].expiry = Expiry::Until(NOW);
    let ctx = Context {
        team: Some(TeamLease {
            team_id: "team",
            expires_at: NOW + 1,
            rules: &rules,
        }),
        ..context(&empty)
    };
    assert!(inspect(&[], &floors, &ctx).is_err());
}

#[test]
fn prefer_project_never_silently_discards_a_team_requirement() {
    let empty = set(&[]);
    let keys = set(&["lang"]);
    let rules = [team_rule()];
    let ctx = Context {
        team: Some(TeamLease {
            team_id: "team",
            expires_at: NOW + 1,
            rules: &rules,
        }),
        prefer_project: &keys,
        ..context(&empty)
    };
    let mut entries = [entry("project", Some("p")), entry("me", None)];
    for (i, e) in entries.iter_mut().enumerate() {
        e.rule_key = Some("lang".into());
        e.text = i.to_string();
    }
    let f = Floors::default();
    let plan = inspect(&entries, &f, &ctx).unwrap();
    assert!(matches!(plan.selected(), Err(PolicyError::Conflict)));
}

fn targets() -> BTreeSet<Target> {
    [
        Target::Index("search".into()),
        Target::Cache("context".into()),
        Target::ManagedBlock {
            agent: "a".into(),
            id: "file".into(),
        },
        Target::Projection {
            agent: "b".into(),
            id: "slot".into(),
        },
    ]
    .into_iter()
    .collect()
}

#[test]
fn shrink_keeps_record_and_only_cleans_removed_projections_across_restart() {
    let mut floors = Floors::default();
    let original = entry("x", Some("p"));
    let empty = set(&[]);
    let mut ctx = context(&empty);
    let mut change = revoke(&original, 6, &mut floors, Action::Narrow(set(&["a"]))).unwrap();
    assert!(!change.job.complete());
    change.job.discover(&targets()).unwrap();
    assert_eq!(change.job.receipts().len(), 1);
    assert!(matches!(
        change.job.receipts()[0].target,
        Target::Projection { .. }
    ));
    let kept = change.retained.unwrap();
    assert_eq!(kept.revision, 7);
    assert_eq!(kept.text, original.text);
    let floors: Floors = from_value(to_value(&floors).unwrap()).unwrap();
    assert!(selected_ids(std::slice::from_ref(&original), &floors, &ctx).is_empty());
    assert_eq!(
        selected_ids(std::slice::from_ref(&kept), &floors, &ctx),
        ["x"]
    );
    ctx.agent = "b";
    assert!(selected_ids(&[kept], &floors, &ctx).is_empty());
    let mut forged = original;
    forged.revision = 100;
    assert!(selected_ids(&[forged], &floors, &ctx).is_empty());
}

#[test]
fn withdrawal_survives_old_snapshot_high_revision_and_old_capture_reapproval() {
    let mut floors = Floors::default();
    let empty = set(&[]);
    let ctx = context(&empty);
    let mut original = entry("x", None);
    let change = revoke(&original, 6, &mut floors, Action::Withdraw).unwrap();
    assert!(change.retained.is_none());
    let mut recovered: Floors = from_value(to_value(&floors).unwrap()).unwrap();
    assert!(selected_ids(std::slice::from_ref(&original), &recovered, &ctx).is_empty());
    original.revision = 99;
    assert!(selected_ids(std::slice::from_ref(&original), &recovered, &ctx).is_empty());
    assert!(revoke(&original, 99, &mut recovered, Action::Narrow(set(&["a"]))).is_err());
    assert!(capture("x")
        .confirm(5, review(None), NOW, &recovered)
        .is_err());
}

#[test]
fn readback_binds_item_generation_and_target_and_retries_after_restart() {
    let mut floors = Floors::default();
    let original = entry("x", None);
    let mut job = revoke(&original, 6, &mut floors, Action::Withdraw)
        .unwrap()
        .job;
    let inventory = targets();
    job.discover(&inventory).unwrap();
    assert_eq!(job.receipts().len(), 4);
    for target in &inventory {
        assert!(job
            .record("y", job.generation, target, Observation::Absent)
            .is_err());
        assert!(job
            .record(
                "x",
                Generation {
                    revision: 6,
                    restore: 0
                },
                target,
                Observation::Absent
            )
            .is_err());
        job.record("x", job.generation, target, Observation::Offline)
            .unwrap();
    }
    assert!(!job.complete());
    let mut job: ForgetJob = from_value(to_value(&job).unwrap()).unwrap();
    assert!(job
        .record(
            "x",
            job.generation,
            &Target::Index("foreign".into()),
            Observation::Absent
        )
        .is_err());
    for target in &inventory {
        job.record("x", job.generation, target, Observation::Present)
            .unwrap();
        assert!(!job.complete());
        job.record("x", job.generation, target, Observation::Absent)
            .unwrap();
    }
    assert!(job.complete());
}

#[test]
fn duplicate_id_is_ambiguous_even_when_only_one_scope_is_visible() {
    let empty = set(&[]);
    let ctx = context(&empty);
    let rows = [entry("x", Some("p")), entry("x", Some("q"))];
    assert!(inspect(&rows, &Floors::default(), &ctx).is_err());
}

#[test]
fn failed_rediscovery_cannot_inherit_a_completed_cleanup() {
    let mut f = Floors::default();
    let mut job = revoke(&entry("x", None), 6, &mut f, Action::Withdraw)
        .unwrap()
        .job;
    job.discover(&BTreeSet::new()).unwrap();
    assert!(job.complete());
    assert!(job
        .discover(&[Target::Index("".into())].into_iter().collect())
        .is_err());
    assert!(!job.complete());
}

#[test]
fn narrowing_cannot_change_projects_expand_or_repeat_a_revision() {
    let mut floors = Floors::default();
    let empty = set(&[]);
    let mut ctx = context(&empty);
    let item = entry("x", Some("p"));
    for agents in [set(&["a", "b", "c"]), set(&["a", "d"])] {
        assert!(revoke(&item, 6, &mut floors, Action::Narrow(agents)).is_err());
    }
    let kept = revoke(&item, 6, &mut floors, Action::Narrow(set(&["a", "b"])))
        .unwrap()
        .retained
        .unwrap();
    assert!(revoke(&item, 6, &mut floors, Action::Withdraw).is_err());
    let mut other = kept.clone();
    other.scope = Scope::User(UserScope::Project {
        project_id: "q".into(),
        allowed_agents: set(&["a", "b"]),
    });
    ctx.project_id = Some("q");
    assert!(selected_ids(&[other], &floors, &ctx).is_empty());
    let kept = revoke(&kept, 7, &mut floors, Action::Narrow(set(&[])))
        .unwrap()
        .retained
        .unwrap();
    ctx.project_id = Some("p");
    assert!(selected_ids(&[kept], &floors, &ctx).is_empty());
}

#[test]
fn shrinking_filters_managed_blocks_by_the_owner_instead_of_filename() {
    let mut f = Floors::default();
    let mut job = revoke(
        &entry("x", None),
        6,
        &mut f,
        Action::Narrow(set(&["b", "c"])),
    )
    .unwrap()
    .job;
    let mut all = targets();
    all.insert(Target::ManagedBlock {
        agent: "b".into(),
        id: "file".into(),
    });
    job.discover(&all).unwrap();
    assert_eq!(job.receipts().len(), 1);
    assert!(matches!(&job.receipts()[0].target, Target::ManagedBlock {agent, ..} if agent == "a"));
    job.discover(&BTreeSet::new()).unwrap();
    assert_eq!(job.receipts().len(), 1);
    assert!(!job.complete());
}

#[test]
fn restore_reopens_old_targets_and_discards_late_readback_from_before_restore() {
    let mut f = Floors::default();
    let mut job = revoke(&entry("x", None), 6, &mut f, Action::Withdraw)
        .unwrap()
        .job;
    let t = Target::Index("index".into());
    job.discover(&[t.clone()].into_iter().collect()).unwrap();
    let prior = job.generation;
    job.record("x", prior, &t, Observation::Absent).unwrap();
    assert!(job.complete());
    let mut restored: ForgetJob = from_value(to_value(job).unwrap()).unwrap();
    restored.recheck_after_restore().unwrap();
    assert!(!restored.complete());
    assert!(restored
        .record("x", restored.generation, &t, Observation::Absent)
        .is_err());
    restored.discover(&BTreeSet::new()).unwrap();
    assert!(restored
        .record("x", prior, &t, Observation::Absent)
        .is_err());
    assert!(!restored.complete());
    restored
        .record("x", restored.generation, &t, Observation::Absent)
        .unwrap();
    assert!(restored.complete());
}

#[test]
fn before_showing_a_restored_capture_check_its_source_and_protected_id() {
    let mut f = Floors::default();
    let mut d = capture("x");
    d.validate(NOW, &f).unwrap();
    d.source.origin = Origin::TeamPublication;
    assert!(d.validate(NOW, &f).is_err());
    d.source.origin = Origin::Manual;
    revoke(&entry("x", None), 6, &mut f, Action::Withdraw).unwrap();
    assert_eq!(d.validate(NOW, &f), Err(PolicyError::Stale));
}

#[test]
fn ordinary_team_rules_can_be_excluded_but_a_personal_override_cannot_hide_them() {
    let empty = set(&[]);
    let excluded = set(&["required"]);
    let mut rule = team_rule();
    rule.scope = Scope::TeamReadOnly {
        team_id: "team".into(),
        required: false,
    };
    let rules = [rule];
    let floors = Floors::default();
    let mut ctx = Context {
        team: Some(TeamLease {
            team_id: "team",
            expires_at: NOW + 1,
            rules: &rules,
        }),
        ..context(&empty)
    };
    let mut personal = entry("choice", None);
    personal.rule_key = Some("lang".into());
    personal.text = "other".into();
    let items = [personal];
    assert!(matches!(
        inspect(&items, &floors, &ctx).unwrap().selected(),
        Err(PolicyError::Conflict)
    ));
    ctx.excluded = &excluded;
    assert_eq!(selected_ids(&items, &floors, &ctx), ["choice"]);
}
