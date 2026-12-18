use super::*;
use std::fs;
fn live<'a>(agent_dir: &'a str, raw: Option<&'a str>, revision: &'a str) -> CurrentOmp<'a> {
    CurrentOmp {
        installation: "local-install",
        account: "owner",
        version: "19.8.0",
        authority: Authority {
            read: true,
            assign: true,
            withdraw: true,
        },
        target: Target {
            profile: "default",
            other_profile: "other",
            agent_dir,
            other_agent_dir: "other-agent",
            expected_text_sha256: [0; 32],
            server_id: "lookup",
            tool_name: "find",
            spec_json: r#"{"command":"lookup","args":["--read"]}"#,
            expected_alpha_rev: revision,
            base_beta_rev: "missing",
            base_project_rev: "missing",
        },
        observed: Observed {
            current_profile: "default",
            alpha_mcp: raw,
            beta_mcp: None,
            project_mcp: None,
            upstream_readback: None,
            other_readback: None,
        },
    }
}

#[test]
#[serial_test::serial]
fn applies_and_withdraws_only_the_reviewed_personal_file() {
    for original in [
        None,
        Some("{\r\n \"manual\": 1.00, \"mcpServers\": { } }\n"),
    ] {
        let _env = super::super::test_support::TestOmpEnv::new();
        let paths = resolve_omp_paths().unwrap();
        fs::create_dir_all(&paths.agent_dir).unwrap();
        let path = paths.agent_dir.join("mcp.json");
        let dir = paths.agent_dir.to_str().unwrap();
        let db = Database::memory().unwrap();
        db.ensure_route_incarnation().unwrap();
        let revision = content_rev(original);
        let target = live(dir, original, &revision);
        if let Some(raw) = original {
            fs::write(&path, raw).unwrap();
            let stale = preview_current(&db, &target, None).unwrap();
            assert_eq!(stale.status(), Status::Ready);
            fs::rename(&path, path.with_extension("old")).unwrap();
            fs::write(&path, raw).unwrap();
            assert_eq!(
                apply_current(&db, stale, &target).unwrap().0.status,
                Status::Conflict
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
        let plan = preview_current(&db, &target, None).unwrap();
        assert_eq!(plan.status(), Status::Ready);
        let (saved, undo) = apply_current(&db, plan, &target).unwrap();
        assert_eq!(saved.status, Status::Pending);
        let undo = undo.unwrap();
        let written = fs::read_to_string(&path).unwrap();
        assert!(written.contains("lookup"));
        let revision = content_rev(Some(&written));
        let current = live(dir, Some(&written), &revision);
        let withdraw = preview_current(&db, &current, Some(&undo)).unwrap();
        assert_eq!(withdraw.status(), Status::Ready);
        assert_eq!(
            apply_current(&db, withdraw, &current).unwrap().0.status,
            Status::Withdrawn
        );
        if let Some(raw) = original {
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        } else {
            assert!(!path.try_exists().unwrap());
        }
    }
}
