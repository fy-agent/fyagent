use super::*;

const NOW: i64 = 1_800_000_000_000;
const READ: Effects = Effects {
    untrusted_input: false,
    sensitive_read: true,
    disk_write: false,
    network_send: false,
};
const INPUT: Effects = Effects {
    untrusted_input: true,
    sensitive_read: false,
    disk_write: false,
    network_send: false,
};

fn sample(operation: Operation) -> Snapshot {
    let facts = if operation == Operation::Connect {
        None
    } else {
        Some(Facts {
            kind: Kind::Mcp,
            effects: READ,
            lock: CapabilityLock {
                version: "1.0".into(),
                artifact_hash: "a".repeat(64),
                schema_hash: "b".repeat(64),
            },
        })
    };
    Snapshot {
        binding: Binding {
            project_id: "p".into(),
            seat_id: "owner".into(),
            app_id: "codex".into(),
            source_id: "search".into(),
            source_digest: "c".repeat(64),
        },
        operation,
        facts,
        policy_revision: 5,
        generation: 10,
        expires_at: NOW + 1000,
    }
}

fn execution() -> Snapshot {
    sample(Operation::Execute("lookup".into()))
}
fn live(current: &Snapshot) -> Live<'_> {
    Live {
        current,
        now: NOW,
        revoked: false,
        isolated: true,
        bans: Some(&[]),
        active: Some(&[]),
    }
}
fn review<'a>(reviewed: &'a Snapshot, id: &'a str) -> Option<Confirmation<'a>> {
    Some(Confirmation { id, reviewed })
}
fn grant(s: &Snapshot) -> CapabilityGrant {
    approve(review(s, "initial"), None, &live(s)).unwrap()
}

#[test]
fn no_installation_or_higher_or_lower_level_grants_execution_by_inheritance() {
    let rows = [
        sample(Operation::Connect),
        sample(Operation::LoadSchema("lookup".into())),
        execution(),
    ];
    for approved in &rows {
        assert_eq!(check(None, &live(approved)), Err(Denied::Unapproved));
        assert!(matches!(
            approve(None, None, &live(approved)),
            Err(Denied::Unapproved)
        ));
        let g = grant(approved);
        for current in &rows {
            assert_eq!(
                check(Some(&g), &live(current)).is_ok(),
                current.operation == approved.operation
            );
        }
    }
}

#[test]
fn bind_exact_target_seat_tool_and_native_source_before_every_call() {
    let base = execution();
    let g = grant(&base);
    for change in [
        (|s: &mut Snapshot| s.binding.project_id = "q".into()) as fn(&mut Snapshot),
        |s| s.binding.seat_id = "other".into(),
        |s| s.binding.app_id = "claude".into(),
        |s| s.binding.source_id = "other".into(),
        |s| s.binding.source_digest = "d".repeat(64),
        |s| s.operation = Operation::Execute("list".into()),
        |s| s.expires_at += 1,
        |s| s.generation += 1,
        |s| s.policy_revision += 1,
    ] {
        let mut current = base.clone();
        change(&mut current);
        assert!(check(Some(&g), &live(&current)).is_err());
        assert!(approve(review(&base, "initial"), None, &live(&current)).is_err());
    }
    let mut now = live(&base);
    now.now = base.expires_at;
    assert_eq!(check(Some(&g), &now), Err(Denied::Expired));
    let mut now = live(&base);
    now.revoked = true;
    assert_eq!(check(Some(&g), &now), Err(Denied::Revoked));
    let mut now = live(&base);
    now.isolated = false;
    assert_eq!(check(Some(&g), &now), Err(Denied::IsolationUnavailable));
}

#[test]
fn artifact_and_catalog_drift_suspend_even_when_version_is_unchanged() {
    let base = execution();
    let g = grant(&base);
    for (artifact, schema) in [(true, false), (false, true), (true, true)] {
        let mut now = base.clone();
        let l = &mut now.facts.as_mut().unwrap().lock;
        if artifact {
            l.artifact_hash = "d".repeat(64);
        }
        if schema {
            l.schema_hash = "e".repeat(64);
        }
        assert!(
            matches!(check(Some(&g),&live(&now)),Err(Denied::Drift(d)) if d.artifact==artifact && d.schema==schema && !d.version)
        );
    }
    let mut now = base.clone();
    now.facts.as_mut().unwrap().lock.version = "2".into();
    assert!(matches!(check(Some(&g),&live(&now)),Err(Denied::Drift(d)) if d.version));
    let mut now = base.clone();
    now.facts.as_mut().unwrap().effects = INPUT;
    assert!(matches!(check(Some(&g),&live(&now)),Err(Denied::Drift(d)) if d.risk));
}

#[test]
fn publisher_read_only_hint_is_not_evidence_and_unknown_never_defaults_to_safe() {
    let mut now = execution();
    now.facts = None;
    assert!(matches!(
        approve(review(&now, "yes"), None, &live(&now)),
        Err(Denied::Unverified)
    ));
    let mut now = execution();
    now.facts.as_mut().unwrap().lock.schema_hash = "unknown".into();
    assert!(approve(review(&now, "yes"), None, &live(&now)).is_err());
    let now = sample(Operation::Execute("*".into()));
    assert!(approve(review(&now, "yes"), None, &live(&now)).is_err());
    let now = execution();
    let g = grant(&now);
    let mut current = live(&now);
    current.active = None;
    assert_eq!(check(Some(&g), &current), Err(Denied::Unverified));
}

fn source<'a>(binding: &'a Binding, effects: Effects) -> Exposure<'a> {
    Exposure {
        binding,
        effects: Some(effects),
        expires_at: NOW + 100,
        revoked: false,
    }
}

#[test]
fn toxic_combination_across_apps_blocks_both_approval_and_recheck_even_after_confirmation() {
    let a = execution();
    let mut b = a.clone();
    b.binding.app_id = "claude".into();
    b.binding.source_id = "external".into();
    let mut c = b.clone();
    c.binding.app_id = "opencode".into();
    c.binding.source_id = "writer".into();
    let approved = grant(&a);
    for network in [false, true] {
        let sink = Effects {
            disk_write: !network,
            network_send: network,
            untrusted_input: false,
            sensitive_read: false,
        };
        let active = [source(&b.binding, INPUT), source(&c.binding, sink)];
        let mut current = live(&a);
        current.active = Some(&active);
        assert_eq!(
            check(Some(&approved), &current),
            Err(Denied::ToxicCombination)
        );
        assert!(matches!(
            approve(review(&a, "first"), review(&a, "second"), &current),
            Err(Denied::ToxicCombination)
        ));
    }
}

#[test]
fn no_cross_project_or_cross_seat_contamination_and_missing_classification_fails_closed() {
    let a = execution();
    let g = grant(&a);
    let sink = Effects {
        disk_write: true,
        ..INPUT
    };
    let mut b = a.clone();
    b.binding.project_id = "other".into();
    let mut c = a.clone();
    c.binding.seat_id = "other".into();
    let mut active = [
        source(&b.binding, sink),
        source(&c.binding, sink),
        source(&a.binding, sink),
        source(&a.binding, sink),
    ];
    active[2].revoked = true;
    active[3].expires_at = NOW;
    assert!(check(
        Some(&g),
        &Live {
            active: Some(&active),
            ..live(&a)
        }
    )
    .is_ok());
    active[2].revoked = false;
    active[2].effects = None;
    assert_eq!(
        check(
            Some(&g),
            &Live {
                active: Some(&active),
                ..live(&a)
            }
        ),
        Err(Denied::Unverified)
    );
}

#[test]
fn organization_wins_before_personal_review_and_missing_policy_denies() {
    let base = execution();
    let g = grant(&base);
    for ban in [
        Ban::All,
        Ban::App("codex"),
        Ban::Source("search"),
        Ban::Tool {
            source_id: "search",
            tool_id: "lookup",
        },
    ] {
        let bans = [ban];
        let now = Live {
            bans: Some(&bans),
            revoked: true,
            ..live(&base)
        };
        assert!(matches!(
            approve(review(&base, "first"), review(&base, "again"), &now),
            Err(Denied::TeamBan)
        ));
        assert_eq!(check(Some(&g), &now), Err(Denied::TeamBan));
    }
    assert_eq!(
        check(
            Some(&g),
            &Live {
                bans: None,
                ..live(&base)
            }
        ),
        Err(Denied::Unverified)
    );
}

#[test]
fn scripts_and_nested_skills_need_distinct_confirmation_of_the_exact_snapshot() {
    for (scripts, nested) in [(true, false), (false, true), (true, true)] {
        let mut skill = sample(Operation::LoadSchema("skill".into()));
        skill.facts.as_mut().unwrap().kind = Kind::Skill { scripts, nested };
        let first = review(&skill, "first");
        let now = live(&skill);
        assert!(matches!(
            approve(first, None, &now),
            Err(Denied::RiskReviewRequired)
        ));
        assert!(matches!(
            approve(first, first, &now),
            Err(Denied::RiskReviewRequired)
        ));
        let mut old = skill.clone();
        old.facts.as_mut().unwrap().lock.schema_hash = "f".repeat(64);
        assert!(approve(first, review(&old, "second"), &now).is_err());
        let granted = approve(first, review(&skill, "second"), &now).unwrap();
        assert!(check(Some(&granted), &now).is_ok());
        assert!(check(Some(&granted), &live(&old)).is_err());
    }
}

#[test]
fn a_missing_part_of_an_active_exposure_is_not_proof_of_expiry_or_a_different_seat() {
    let current = execution();
    let g = grant(&current);
    let mut incomplete = current.binding.clone();
    incomplete.seat_id.clear();
    let mut no_lease = source(&current.binding, INPUT);
    no_lease.expires_at = 0;
    for entry in [source(&incomplete, INPUT), no_lease] {
        let active = [entry];
        assert_eq!(
            check(
                Some(&g),
                &Live {
                    active: Some(&active),
                    ..live(&current)
                }
            ),
            Err(Denied::Unverified)
        );
    }
}

#[test]
fn no_implicit_wildcard_policy_or_silent_scope_broadening() {
    let current = execution();
    let g = grant(&current);
    for entry in [
        Ban::Source("*"),
        Ban::App(" "),
        Ban::Tool {
            source_id: "search",
            tool_id: "*",
        },
    ] {
        let bans = [entry];
        assert_eq!(
            check(
                Some(&g),
                &Live {
                    bans: Some(&bans),
                    ..live(&current)
                }
            ),
            Err(Denied::Unverified)
        );
    }
}

#[test]
fn mcp_tools_are_identifiers_from_the_verified_catalogue() {
    for tool in ["a/b".to_string(), "two words".into(), "a".repeat(129)] {
        let current = sample(Operation::Execute(tool));
        assert!(matches!(
            approve(review(&current, "first"), None, &live(&current)),
            Err(Denied::Unverified)
        ));
    }
}

#[test]
fn native_record_is_closed_and_cannot_adopt_readonly_hint_as_classification() {
    let current = execution();
    let g = grant(&current);
    let mut data = serde_json::to_value(&g).unwrap();
    let from_store = serde_json::from_value::<CapabilityGrant>(data.clone()).unwrap();
    assert!(check(Some(&from_store), &live(&current)).is_ok());
    data["approved"]["facts"]["effects"] = serde_json::json!({"readOnlyHint":true});
    assert!(serde_json::from_value::<CapabilityGrant>(data).is_err());
    let mut data = serde_json::to_value(&g).unwrap();
    data["approved"]["binding"]["ignoreTeams"] = true.into();
    assert!(serde_json::from_value::<CapabilityGrant>(data).is_err());
}

#[test]
fn restored_skill_execute_needs_valid_separate_risk_proof_and_current_classification() {
    let mut skill = execution();
    skill.facts.as_mut().unwrap().kind = Kind::Skill {
        scripts: true,
        nested: false,
    };
    let g = approve(
        review(&skill, "first"),
        review(&skill, "again"),
        &live(&skill),
    )
    .unwrap();
    for lost in [serde_json::Value::Null, "first".into(), " ".into()] {
        let mut data = serde_json::to_value(&g).unwrap();
        data["risk_confirmation"] = lost;
        let restored = serde_json::from_value::<CapabilityGrant>(data).unwrap();
        assert_eq!(
            check(Some(&restored), &live(&skill)),
            Err(Denied::RiskReviewRequired)
        );
    }
    skill.facts.as_mut().unwrap().kind = Kind::Skill {
        scripts: true,
        nested: true,
    };
    assert!(matches!(check(Some(&g),&live(&skill)),Err(Denied::Drift(d)) if d.risk));
}

#[test]
fn first_probe_is_source_bound_and_never_reuses_the_catalogue_for_execution() {
    let mut connect = sample(Operation::Connect);
    let g = grant(&connect);
    assert!(check(Some(&g), &live(&connect)).is_ok());
    connect.binding.source_digest = "b".repeat(64);
    assert!(
        matches!(check(Some(&g),&live(&connect)),Err(Denied::Drift(d)) if d.source && !d.version && !d.schema && !d.artifact)
    );
    connect.facts = execution().facts;
    assert!(matches!(
        approve(review(&connect, "yes"), None, &live(&connect)),
        Err(Denied::Unverified)
    ));
}

#[test]
fn two_factors_do_not_block_and_unrelated_bans_do_not_grant_or_deny_other_tools() {
    let s = execution();
    let g = grant(&s);
    let active = [source(&s.binding, INPUT)];
    let bans = [
        Ban::Tool {
            source_id: "search",
            tool_id: "other",
        },
        Ban::Tool {
            source_id: "other",
            tool_id: "lookup",
        },
    ];
    let current = Live {
        active: Some(&active),
        bans: Some(&bans),
        ..live(&s)
    };
    assert!(check(Some(&g), &current).is_ok());
    let mut all = execution();
    all.facts.as_mut().unwrap().effects = Effects {
        untrusted_input: true,
        disk_write: true,
        ..READ
    };
    assert!(matches!(
        approve(review(&all, "yes"), None, &live(&all)),
        Err(Denied::ToxicCombination)
    ));
}
