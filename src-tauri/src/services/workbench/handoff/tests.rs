use super::*;
use crate::services::delivery_contract::TargetVersion;
use policy::{Confidence, Expiry, Origin, Provenance};
use serde_json::{json, to_value};

const NOW: u64 = 1_800_000_000_000;

fn input() -> Input {
    serde_json::from_value(json!({
        "packet": {
            "goal": "整理上线计划",
            "confirmedDecisions": ["先做小范围验证"],
            "openQuestions": ["何时发布"],
            "touchedFiles": ["docs/发布方案.md"],
            "nextStep": "核对结果"
        },
        "artifactIds": [],
        "ruleIds": []
    }))
    .unwrap()
}

fn live<'a>(floors: &'a policy::Floors, required: &'a BTreeSet<String>) -> Live<'a> {
    Live {
        project_id: Uuid::from_u128(1),
        scope: Uuid::from_u128(2),
        source_session_ref: None,
        target_seat_ref: Uuid::from_u128(3),
        target_agent: "claude",
        source_revision: "local-1",
        billing: None,
        grant_generation: 7,
        memory_revision: None,
        items: &[],
        floors,
        team: None,
        required_rule_ids: required,
        artifacts: &[],
        native: None,
    }
}

fn rule(id: &str, text: &str, agent: &str) -> MemoryItem {
    MemoryItem {
        id: id.into(),
        text: text.into(),
        revision: 1,
        source: Provenance {
            origin: Origin::Manual,
            locator: "private source".into(),
            captured_at: (NOW / 1000) as i64 - 1,
        },
        confidence: Confidence::UserConfirmed,
        scope: Scope::User(UserScope::Project {
            project_id: Uuid::from_u128(1).to_string(),
            allowed_agents: [agent.into()].into(),
        }),
        expiry: Expiry::Manual,
        rule_key: None,
        paused: false,
    }
}

fn approval(p: &Preview) -> Approval {
    serde_json::from_value(json!({
        "contextManifestDigest":p.context_manifest_digest,
        "grantGeneration":p.grant_generation,
        "expiresAtMs":p.expires_at_ms
    }))
    .unwrap()
}

#[test]
fn handoff_wire_empty_local_source_manual_only_explicit_choices() {
    let floors = policy::Floors::default();
    let required = BTreeSet::new();
    let mut state = live(&floors, &required);
    let items = [
        rule("source", "仅供原软件", "codex"),
        rule("target", "采用中文标题", "claude"),
    ];
    let artifacts = [Artifact {
        id: Uuid::from_u128(4),
        stamp: Uuid::from_u128(5),
        title: "上线清单",
    }];
    state.items = &items;
    state.artifacts = &artifacts;
    let mut req = input();
    let initial = preview(&req, &state, NOW).unwrap();
    let wire = to_value(&initial).unwrap();
    assert_eq!(wire["sourceSessionRef"], json!(null));
    assert_eq!(wire["targetAgent"], "claude");
    assert_eq!(wire["manualPasteOnly"], true);
    assert_eq!(wire["verifyBilling"], true);
    assert_eq!(
        wire["rules"],
        json!([{"id":"target","scope":"project","text":"采用中文标题","required":false,"selected":false}])
    );
    assert!(!wire.to_string().contains("private source"));
    let ok = approval(&initial);
    let draft = confirm(&req, &state, &ok, NOW + 1).unwrap();
    assert!(draft.manual_paste_only && draft.verify_billing);
    assert!(draft.content.contains("docs/发布方案.md"));
    for omitted in ["仅供原软件", "采用中文标题", "上线清单", "private source"] {
        assert!(!draft.content.contains(omitted));
    }
    req.artifact_ids.insert(artifacts[0].id);
    req.rule_ids.insert("target".into());
    assert_eq!(confirm(&req, &state, &ok, NOW).err(), Some(Gap::Stale));
    let next = approval(&preview(&req, &state, NOW).unwrap());
    let draft = confirm(&req, &state, &next, NOW + 1).unwrap();
    assert!(draft.content.contains("采用中文标题") && draft.content.contains("上线清单"));
    assert!(!draft.content.contains("private source"));
    state.artifacts = &[];
    assert!(confirm(&req, &state, &next, NOW).is_err());
}

#[test]
fn handoff_no_raw_turns_credentials_or_paths_on_either_pass() {
    let floors = policy::Floors::default();
    let required = BTreeSet::new();
    let state = live(&floors, &required);
    let mut req = input();
    let grant = approval(&preview(&req, &state, NOW).unwrap());
    for bad in [
        "请检查 /Users/example/project/private.md",
        "User: sample\nAssistant: answer",
        "用户：昨天\n助手：备忘",
        r#"{"messages":[{"role":"user","content":"hello"}]}"#,
        r"C:\demo\secret.txt",
        r"\\server\share\file",
        r"\Users\demo\secret.txt",
        "历史记录\n### User\n原文\n### Assistant\n答复",
        "file:///Users/demo",
        "~/private",
        "API_KEY=sample",
        "Authorization=sample",
        r#"{"history":["raw message"]}"#,
        "Authorization: demo",
        "密码：测试值",
        "api\u{200b}_key=demo",
    ] {
        req.packet.goal = bad.into();
        assert_eq!(
            preview(&req, &state, NOW).err(),
            Some(Gap::Sensitive),
            "{bad}"
        );
        assert_eq!(
            confirm(&req, &state, &grant, NOW).err(),
            Some(Gap::Sensitive),
            "{bad}"
        );
    }
    let mut req = input();
    for bad in [
        "../private",
        "src/../private",
        "src//demo",
        "%2Fprivate",
        r"root\local.md",
    ] {
        req.packet.touched_files = vec![bad.to_owned()];
        assert!(preview(&req, &state, NOW).is_err(), "{bad}");
    }
    let mut forged = to_value(input()).unwrap();
    forged["packet"]["messages"] = json!([]);
    assert!(serde_json::from_value::<Input>(forged).is_err());
}

#[test]
fn handoff_required_rules_use_recipient_policy_and_real_revocation_floor() {
    let floors = policy::Floors::default();
    let required = BTreeSet::from(["base".to_owned()]);
    let mut state = live(&floors, &required);
    let mut rules = [
        rule("base", "中文", "claude"),
        rule("extra", "英文", "claude"),
    ];
    for item in &mut rules {
        item.rule_key = Some("language".into());
    }
    state.items = &rules;
    let mut req = Input::default();
    let empty = preview(&req, &state, NOW).unwrap();
    assert_eq!(
        empty.gaps,
        [MissingGoal, MissingNextStep, MissingRule].into()
    );
    assert!(empty.rules[0].required && !empty.rules[0].selected);
    req = input();
    req.rule_ids.insert("base".into());
    let prior = approval(&preview(&req, &state, NOW).unwrap());
    assert!(confirm(&req, &state, &prior, NOW).is_ok());
    req.rule_ids.insert("extra".into());
    let conflict = preview(&req, &state, NOW).unwrap();
    assert!(conflict.gaps.contains(&RuleConflict));
    assert_eq!(
        confirm(&req, &state, &approval(&conflict), NOW).err(),
        Some(RuleConflict)
    );
    req.rule_ids.remove("extra");
    let mut revoked = floors.clone();
    policy::revoke(&rules[0], 1, &mut revoked, policy::Action::Withdraw).unwrap();
    state.floors = &revoked;
    assert_eq!(
        confirm(&req, &state, &prior, NOW).err(),
        Some(RuleUnavailable)
    );
}

#[test]
fn handoff_team_publication_requires_explicit_selection_and_live_lease() {
    let floors = policy::Floors::default();
    let required = BTreeSet::new();
    let mut state = live(&floors, &required);
    let mut item = rule("rule", "请先审阅", "claude");
    item.scope = Scope::TeamReadOnly {
        team_id: "group".into(),
        required: true,
    };
    item.source.origin = Origin::TeamPublication;
    state.team = Some(policy::TeamLease {
        team_id: "group",
        expires_at: (NOW / 1000) as i64 + 1,
        rules: std::slice::from_ref(&item),
    });
    let mut req = input();
    assert!(preview(&req, &state, NOW)
        .unwrap()
        .gaps
        .contains(&MissingRule));
    req.rule_ids.insert(item.id.clone());
    let approved = approval(&preview(&req, &state, NOW).unwrap());
    assert_eq!(approved.expires_at_ms, NOW + 1000);
    assert!(confirm(&req, &state, &approved, NOW + 999).is_ok());
    assert_eq!(
        confirm(&req, &state, &approved, NOW + 1000).err(),
        Some(Expired)
    );
}

#[test]
fn handoff_manifest_rechecks_all_native_bindings_and_expiry() {
    let floors = policy::Floors::default();
    let required = BTreeSet::new();
    let state = live(&floors, &required);
    let mut req = input();
    let grant = approval(&preview(&req, &state, NOW).unwrap());
    assert_eq!(
        confirm(&req, &state, &grant, grant.expires_at_ms).err(),
        Some(Expired)
    );
    assert_eq!(confirm(&req, &state, &grant, NOW - 1).err(), Some(Expired));
    let mut tampered = grant.clone();
    tampered.expires_at_ms -= 1;
    assert_eq!(confirm(&req, &state, &tampered, NOW).err(), Some(Stale));
    let id = Uuid::from_u128(77);
    for changed in [
        Live {
            project_id: id,
            ..live(&floors, &required)
        },
        Live {
            scope: id,
            ..live(&floors, &required)
        },
        Live {
            source_session_ref: Some(id),
            ..live(&floors, &required)
        },
        Live {
            target_seat_ref: id,
            ..live(&floors, &required)
        },
        Live {
            target_agent: "codex",
            ..live(&floors, &required)
        },
        Live {
            source_revision: "another",
            ..live(&floors, &required)
        },
        Live {
            grant_generation: 8,
            ..live(&floors, &required)
        },
        Live {
            memory_revision: Some(id),
            ..live(&floors, &required)
        },
    ] {
        assert_eq!(confirm(&req, &changed, &grant, NOW).err(), Some(Stale));
    }
    req.packet.open_questions.push("增加一个问题".into());
    assert_eq!(confirm(&req, &state, &grant, NOW).err(), Some(Stale));
}

#[test]
fn handoff_expiry_and_narrowed_grant_under_same_display_require_a_new_review() {
    let floors = policy::Floors::default();
    let required = BTreeSet::new();
    let mut state = live(&floors, &required);
    let before = rule("base", "请复核", "claude");
    state.items = std::slice::from_ref(&before);
    let mut req = input();
    req.rule_ids.insert("base".into());
    let grant = approval(&preview(&req, &state, NOW).unwrap());
    let mut limited = before.clone();
    limited.expiry = Expiry::Until((NOW / 1000) as i64 + 1);
    state.items = std::slice::from_ref(&limited);
    assert_eq!(confirm(&req, &state, &grant, NOW).err(), Some(Stale));
    let limited_grant = approval(&preview(&req, &state, NOW).unwrap());
    assert_eq!(limited_grant.expires_at_ms, NOW + 1000);
    assert!(confirm(&req, &state, &limited_grant, NOW + 1000).is_err());
}

#[test]
fn handoff_size_check_includes_selected_context_and_rechecks_the_edited_text() {
    let floors = policy::Floors::default();
    let required = BTreeSet::new();
    let mut state = live(&floors, &required);
    let mut req = input();
    req.packet.goal = "a".repeat(64_000);
    let instruction = rule("extra", &"b".repeat(3000), "claude");
    state.items = std::slice::from_ref(&instruction);
    let reviewed = approval(&preview(&req, &state, NOW).unwrap());
    req.rule_ids.insert("extra".to_owned());
    assert_eq!(confirm(&req, &state, &reviewed, NOW).err(), Some(TooLarge));
    req.rule_ids.clear();
    req.packet.open_questions.push("Password=sample".into());
    assert_eq!(confirm(&req, &state, &reviewed, NOW).err(), Some(Sensitive));
}

#[test]
fn handoff_native_session_needs_live_billing_and_full_receipt_contract() {
    let floors = policy::Floors::default();
    let required = BTreeSet::new();
    let mut state = live(&floors, &required);
    let req = input();
    let caps = Capabilities {
        can_send: true,
        has_receipt: true,
        can_cancel: false,
        supports_dedup: true,
        target_version: TargetVersion {
            kind: VersionKind::SessionRevision,
            min_supported_version: Some("1.0.0".into()),
        },
    };
    for unsupported in [
        Capabilities {
            can_send: false,
            ..caps.clone()
        },
        Capabilities {
            has_receipt: false,
            ..caps.clone()
        },
        Capabilities {
            supports_dedup: false,
            ..caps.clone()
        },
        Capabilities {
            target_version: TargetVersion {
                kind: VersionKind::WindowFocus,
                min_supported_version: None,
            },
            ..caps.clone()
        },
    ] {
        let manual = preview(
            &req,
            &Live {
                native: Some(&unsupported),
                ..live(&floors, &required)
            },
            NOW,
        )
        .unwrap();
        assert!(manual.manual_paste_only && manual.verify_billing);
    }
    state.native = Some(&caps);
    let missing = preview(&req, &state, NOW).unwrap();
    assert!(missing.gaps.contains(&BillingUnclear));
    assert_eq!(
        confirm(&req, &state, &approval(&missing), NOW).err(),
        Some(BillingUnclear)
    );
    let account = |identity_revision| Billing {
        identity_revision,
        model: "model",
        disclosure: "由 https://service.invalid 按用量计费",
    };
    state.billing = Some(account("unknown"));
    assert!(preview(&req, &state, NOW)
        .unwrap()
        .gaps
        .contains(&BillingUnclear));
    state.billing = Some(account("identity-1"));
    let grant = approval(&preview(&req, &state, NOW).unwrap());
    let draft = confirm(&req, &state, &grant, NOW).unwrap();
    assert!(!draft.manual_paste_only && !draft.verify_billing);
    state.billing = Some(account("identity-2"));
    assert_eq!(confirm(&req, &state, &grant, NOW).err(), Some(Stale));
    state.native = None;
    assert_eq!(confirm(&req, &state, &grant, NOW).err(), Some(Stale));
}

#[test]
fn handoff_unsafe_refs_do_not_escape_and_selected_artifact_stamp_is_bound() {
    let floors = policy::Floors::default();
    let required = BTreeSet::new();
    let mut state = live(&floors, &required);
    let id = Uuid::from_u128(77);
    let mut req = input();
    let rule = rule("unsafe", "password=sample", "claude");
    state.items = std::slice::from_ref(&rule);
    let item = Artifact {
        id,
        stamp: Uuid::from_u128(1),
        title: "/Users/example/hidden",
    };
    state.artifacts = std::slice::from_ref(&item);
    let clean = preview(&req, &state, NOW).unwrap();
    assert!(clean.rules.is_empty() && clean.artifacts.is_empty() && clean.gaps.is_empty());
    req.artifact_ids.insert(id);
    req.rule_ids.insert("unsafe".into());
    let blocked = preview(&req, &state, NOW).unwrap();
    assert!(blocked.gaps.contains(&Sensitive));
    let wire = to_value(&blocked).unwrap().to_string();
    assert!(!wire.contains("sample") && !wire.contains("hidden"));
    req.rule_ids.clear();
    let item = Artifact {
        id,
        stamp: Uuid::from_u128(1),
        title: "已完成的清单",
    };
    state.artifacts = std::slice::from_ref(&item);
    let grant = approval(&preview(&req, &state, NOW).unwrap());
    let changed = Artifact {
        id,
        stamp: Uuid::from_u128(2),
        title: "已完成的清单",
    };
    state.artifacts = std::slice::from_ref(&changed);
    assert_eq!(confirm(&req, &state, &grant, NOW).err(), Some(Stale));
}
