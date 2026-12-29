use super::*;
use serde_json::json;

const VERSION: &str = "19.8.0";
const SPEC: &str = r#"{"command":"lookup","args":["--read"],"enabled":true,"description":"local"}"#;

fn fixture<'a>(raw: Option<&'a str>, revision: &'a str) -> (Target<'a>, Observed<'a>) {
    (
        Target {
            profile: "work",
            other_profile: "personal",
            agent_dir: "work-agent",
            other_agent_dir: "personal-agent",
            expected_text_sha256: [0; 32],
            server_id: "lookup",
            tool_name: "find",
            spec_json: SPEC,
            expected_alpha_rev: revision,
            base_beta_rev: "missing",
            base_project_rev: "missing",
        },
        Observed {
            current_profile: "work",
            alpha_mcp: raw,
            beta_mcp: None,
            project_mcp: None,
            upstream_readback: None,
            other_readback: None,
        },
    )
}

#[test]
fn omp_edit_changes_one_member_and_restores_the_exact_preimage() {
    let manual = concat!(
        "{\r\n\t\"nested\":{\"mcpServers\":{\"lookup\":{}}},\"decimal\":1.00e2,\r\n",
        "\t\"mcp\\u0053ervers\": {\r\n",
        "\t\t\"手写\": {\"command\":\"other\",\"env\":{\"TOKEN\":\"keep\"}},\r\n",
        "\t\t\"off\": {\"enabled\":false,\"command\":\"x } { \\\"\"}\r\n",
        "\t},\r\n\t\"suffix\":\"\\u0061\"\r\n}\r\n"
    );
    for raw in [
        None,
        Some("{}"),
        Some(r#"{"mcpServers":{}}"#),
        Some(" {} \n"),
        Some(r#"{"list":[null,true,{"other":"}"}],"n":0,"mcpServers":{},"尾":1}"#),
        Some("{\n  \"extra\" : 0.0\n}"),
        Some(manual),
    ] {
        let before = content_rev(raw);
        let (target, observation) = fixture(raw, &before);
        let next = plan_add_server(VERSION, &target, &observation).unwrap();
        let doc: Value = serde_json::from_str(&next).unwrap();
        assert_eq!(
            doc["mcpServers"]["lookup"],
            json!({"command":"lookup","args":["--read"]})
        );
        if raw == Some(manual) {
            let addition = ",\r\n\t\t\"lookup\":{\"command\":\"lookup\",\"args\":[\"--read\"]}";
            assert_eq!(next.replacen(addition, "", 1), manual);
        }
        let rev = content_rev(Some(&next));
        let (target, observed) = fixture(Some(&next), &rev);
        assert!(plan_add_server(VERSION, &target, &observed).is_err());
        let original = raw.map_or(OmpMcpOriginal::Absent, OmpMcpOriginal::Present);
        assert_eq!(
            plan_remove_server(VERSION, &target, &observed, original, &next).unwrap(),
            raw
        );
        if raw.is_some() {
            assert!(
                plan_remove_server(VERSION, &target, &observed, OmpMcpOriginal::Absent, &next)
                    .is_err()
            );
        }
        if raw != Some("{}") {
            assert!(plan_remove_server(
                VERSION,
                &target,
                &observed,
                OmpMcpOriginal::Present("{}"),
                &next
            )
            .is_err());
        }
    }
}

#[test]
fn omp_edit_requires_both_exact_images_and_a_current_personal_scope() {
    let original = r#"{"other":1}"#;
    let rev = content_rev(Some(original));
    let (target, observed) = fixture(Some(original), &rev);
    let next = plan_add_server(VERSION, &target, &observed).unwrap();
    let after_rev = content_rev(Some(&next));
    let (current, after) = fixture(Some(&next), &after_rev);
    let original = OmpMcpOriginal::Present(original);
    let edited = format!("{next}\n");
    let manual = Observed {
        alpha_mcp: Some(&edited),
        ..after
    };
    assert_eq!(
        plan_remove_server(VERSION, &current, &manual, original, &next),
        Err(OmpMcpEditError::Changed)
    );
    let changed_rev = content_rev(Some(&edited));
    let changed = Target {
        expected_alpha_rev: &changed_rev,
        ..current
    };
    assert_eq!(
        plan_remove_server(VERSION, &changed, &manual, original, &edited),
        Err(OmpMcpEditError::UnverifiedOrigin)
    );
    assert!(plan_remove_server(VERSION, &current, &after, OmpMcpOriginal::Absent, &next).is_err());
    assert!(plan_remove_server(VERSION, &target, &after, original, &next).is_err());
    assert!(plan_add_server("19.8.1", &target, &observed).is_err());
    let switched = Observed {
        current_profile: "personal",
        ..observed
    };
    assert!(plan_add_server(VERSION, &target, &switched).is_err());
    let project = r#"{"mcpServers":{"lookup":{"command":"shared"}}}"#;
    let project_rev = content_rev(Some(project));
    let shared = Target {
        base_project_rev: &project_rev,
        ..target
    };
    let mounted = Observed {
        project_mcp: Some(project),
        ..observed
    };
    assert!(plan_add_server(VERSION, &shared, &mounted).is_err());
}

#[test]
fn omp_edit_does_not_override_conflicts_or_transfer_secrets_and_approvals() {
    for raw in [
        r#"{"mcpServers":{},"mcp\u0053ervers":{}}"#,
        r#"{"mcpServers":{"other":{"command":"a","command":"b"}}}"#,
        r#"{"mcpServers":{"LookUP":{"command":"manual"}}}"#,
        r#"{"mcpServers":{"other":{"command":"lookup","args":["--read"]}}}"#,
        r#"{"mcpServers":[]}"#,
        r#"{"disabledServers":["lookup"]}"#,
        r#"{"enabledServers":["LOOKUP"]}"#,
        "[]",
        "",
    ] {
        let rev = content_rev(Some(raw));
        let (t, o) = fixture(Some(raw), &rev);
        assert!(plan_add_server(VERSION, &t, &o).is_err());
    }
    for spec in [
        r#"{"command":"a","command":"b"}"#,
        r#"{"command":"a","enabled":false}"#,
        r#"{"command":"a","url":"https://example.invalid"}"#,
        r#"{"command":"a","args":[4]}"#,
        r#"{"command":"a","env":{"TOKEN":"private"}}"#,
        r#"{"command":"a","autoApprove":["write"]}"#,
        r#"{"type":"http","url":"https://example.invalid","headers":{"Authorization":"private"}}"#,
    ] {
        let (mut t, o) = fixture(None, "missing");
        t.spec_json = spec;
        assert!(plan_add_server(VERSION, &t, &o).is_err());
    }
}
