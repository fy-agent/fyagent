use super::*;
use crate::{
    config::TestHomeGuard,
    database::Database,
    services::{
        skill::ImportSkillSelection,
        workspace_pack::{apply_workspace_pack_import, schema::*, WorkspacePackImportRequest},
    },
    store::AppState,
};
use serde_json::json;
use std::{fs, sync::Arc};

#[test]
fn scoped_skill_choices_cannot_turn_into_an_unassigned_import() {
    let choices = json!({"deepseek-harness":{"environment":"A","enabled":true}});
    let selection = json!({"directory":"minutes","apps":choices});
    assert!(serde_json::from_value::<ImportSkillSelection>(selection).is_err());

    let mut payload = json!(WorkspacePackPayload::default());
    payload["skills"] = json!([{
        "metadata":{"id":"local:minutes","name":"Minutes","directory":"minutes",
                    "installedAt":1,"apps":choices},
        "omittedLargeFiles":0
    }]);
    assert!(serde_json::from_value::<WorkspacePackPayload>(payload).is_err());
}

#[test]
#[serial_test::serial]
fn scoped_mcp_pack_cannot_overwrite_an_existing_assignment() {
    let home = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(home.path());
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    let original: McpServer = serde_json::from_value(json!({
        "id":"lookup","name":"Local","server":{"command":"original"},"apps":{"codex":true}
    }))
    .unwrap();
    state.db.save_mcp_server(&original).unwrap();
    let config = home.path().join(".codex/config.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let live = b"[mcp_servers.lookup]\ncommand = 'original'\n";
    fs::write(&config, live).unwrap();
    let mut payload = json!(WorkspacePackPayload::default());
    payload["mcpServers"] = json!([{
        "id":"lookup","name":"Imported","server":{"command":"replacement"},
        "apps":{"omp":{"environment":"A","enabled":true}}
    }]);
    let bytes = serde_json::to_vec(&payload).unwrap();
    let mut manifest = WorkspacePackManifest {
        schema: PACK_SCHEMA.into(),
        pack_id: "scoped".into(),
        exported_at: 1,
        app_version: env!("CARGO_PKG_VERSION").into(),
        platform: "macos".into(),
        has_encrypted_secrets: false,
        session_projection_mode: SessionProjectionMode::default(),
        payload_sha256: String::new(),
        uncompressed_bytes: 0,
        compressed_bytes: 0,
        budget_limit_bytes: HARD_LIMIT_BYTES,
        counts: PackSectionCounts {
            mcp_servers: 1,
            ..Default::default()
        },
        warnings: vec![],
    };
    let pack =
        encode_pack_container_from_json(&mut manifest, &bytes, &sha256_hex(&bytes), None).unwrap();
    let path = home.path().join("scoped.fyagent-pack");
    fs::write(&path, pack).unwrap();
    let request: WorkspacePackImportRequest = serde_json::from_value(json!({"path":path})).unwrap();
    let result = apply_workspace_pack_import(&state, request);
    let saved = state.db.get_mcp_server("lookup").unwrap().unwrap();
    assert_eq!(json!(saved), json!(original), "import result: {result:?}");
    assert_eq!(fs::read(config).unwrap(), live);
    assert!(result.is_err());
}

fn assert_legacy_import_blocked(mcp: serde_json::Value) {
    assert_raw_import_blocked(&json!({"version":2,"mcp":mcp}).to_string());
}

fn assert_raw_import_blocked(raw: &str) {
    let home = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(home.path());
    let path = get_app_config_path();
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir).unwrap();
    let bytes = raw.as_bytes();
    fs::write(&path, bytes).unwrap();
    let result = Database::import_on_first_open(dir);
    assert!(
        !dir.join("fyagent.db").exists(),
        "published an incomplete database (source archived: {})",
        path.with_extension("json.migrated").exists()
    );
    assert!(result.is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert!(!path.with_extension("json.migrated").exists());
}

#[test]
#[serial_test::serial]
fn unknown_legacy_mcp_target_must_not_be_archived_as_migrated() {
    assert_legacy_import_blocked(json!({
        "omp":{"servers":{"lookup":{"server":{"command":"demo"},"enabled":true}}}
    }));
}

#[test]
#[serial_test::serial]
fn unknown_legacy_mcp_server_list_must_not_be_archived_as_migrated() {
    assert_legacy_import_blocked(json!({
        "deepseek-harness":{"servers":[{"id":"lookup","server":{"command":"demo"}}]}
    }));
}

#[test]
#[serial_test::serial]
fn unknown_legacy_mcp_environments_must_not_be_archived_as_migrated() {
    assert_legacy_import_blocked(json!({
        "omp":{"environments":{"A":{"servers":{"lookup":{"server":{"command":"demo"}}}}}}
    }));
    assert_legacy_import_blocked(json!({
        "dsh":{"environments":[{"name":"B","servers":[{"id":"lookup","enabled":false}]}]}
    }));
}

#[test]
#[serial_test::serial]
fn known_clients_cannot_discard_scoped_servers_during_migration() {
    for key in AppType::all()
        .map(|app| app.as_str().to_owned())
        .chain(["claudeDesktop".into(), "claude_desktop".into()])
    {
        assert_legacy_import_blocked(json!({
            (key):{"environments":{"A":{"servers":{"sample":{"server":{"command":"demo"}}}}}}
        }));
    }
    assert_legacy_import_blocked(json!({
        "codex":{"servers":{"shared":{"server":{"command":"demo"}}},
                 "environments":[{"name":"A","servers":{"shared":{"enabled":false}}}]}
    }));
}

#[test]
#[serial_test::serial]
fn repeated_legacy_assignment_keys_cannot_replace_an_earlier_choice() {
    for raw in [
        r#"{"version":2,"mcp":{"servers":{"a":{"id":"a","name":"A","server":{},"apps":{"codex":false,"codex":true}}}}}"#,
        r#"{"version":2,"mcp":{"servers":{"a":{"id":"a","name":"A","server":{},"apps":{"codex":{"environment":"A"},"co\u0064ex":true}}}}}"#,
        r#"{"version":2,"mcp":{"servers":{"a":{"id":"a","name":"A","server":{},"apps":{"omp":true},"apps":{"codex":true}}}}}"#,
        r#"{"version":2,"mcp":{"codex":{"servers":{"a":{"server":{},"enabled":false},"a":{"server":{},"enabled":true}}}}}"#,
        r#"{"version":2,"mcp":{"codex":{"servers":{"a":{"server":{},"enabled":false,"enabled":true}}}}}"#,
        r#"{"version":2,"mcp":{"omp":{"servers":{"a":{"server":{}}}}},"mcp":{}}"#,
        r#"{"version":2,"mcp":{"codex":{"environments":{"A":{}},"environments":{}}}}"#,
        r#"{"version":2,"mcp":{"omp":{"servers":{"a":{"server":{}}},"servers":{}}}}"#,
        r#"{"version":2,"mcp":{"omp":{"servers":{"a":{"server":{}}}},"omp":{}}}"#,
    ] {
        assert_raw_import_blocked(raw);
    }
}

#[test]
#[serial_test::serial]
fn repeated_legacy_mcp_cannot_hide_tools_under_non_object_values() {
    for end in ["null", "false", "0", r#""oops""#, "[]", "[null]", "[{}]"] {
        let raw = r#"{"version":2,"mcp":{"codex":{"servers":{"a":{"server":{},"enabled":true}}}},"mcp":END}"#;
        assert_raw_import_blocked(&raw.replace("END", end));
    }
    for raw in [
        r#"{"version":2,"mcp":{"codex":[{"a":{"server":{},"enabled":false,"enabled":true}}]}}"#,
        r#"{"version":2,"mcp":{"servers":{"a":["a","A",{},{"codex":false,"codex":true},null,null,null]}}}"#,
    ] {
        assert_raw_import_blocked(raw);
    }
}

#[test]
#[serial_test::serial]
fn assignment_checks_do_not_change_opaque_server_or_unrelated_config_keys() {
    let home = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(home.path());
    let raw = r#"{"version":2,"common_config_snippets":{"codex":"A","codex":"B"},
        "mcp":{"codex":{"environments":[],"servers":{"a":{"enabled":false,
            "server":{"marker":1,"marker":2,"apps":{"codex":true,"codex":false}}}}}}}"#;
    let config = MultiAppConfig::decode_legacy(raw, &mut LegacySkills::default()).unwrap();
    assert_eq!(config.common_config_snippets.codex.as_deref(), Some("B"));
    let tools = config.mcp.servers.unwrap();
    assert!(tools["a"].apps.is_empty());
    assert_eq!(
        tools["a"].server,
        json!({"marker":2,"apps":{"codex":false}})
    );
}

#[test]
#[serial_test::serial]
fn unsupported_legacy_client_records_remain_blocked_even_when_disabled() {
    for key in [
        "claude-desktop",
        "claudeDesktop",
        "claude_desktop",
        "openclaw",
    ] {
        assert_legacy_import_blocked(json!({
            (key):{"servers":{"lookup":{"server":{"command":"demo"},"enabled":false}}}
        }));
    }
}

#[test]
#[serial_test::serial]
fn legacy_mcp_preserves_disabled_servers_and_tolerates_empty_sections() {
    let home = tempfile::tempdir().unwrap();
    let _guard = TestHomeGuard::set(home.path());
    let input = json!({"version":2,"mcp":{
        "version":1,"stats":{"servers":1,"environments":2},"omp":{"servers":{},"environments":[]},
        "dsh":{"servers":[],"environments":{}},"claudeDesktop":{"servers":{}},
        "servers":{"environments":{"id":"environments","name":"Local",
            "server":{"command":"retained"},"apps":{"grokbuild":true}}},
        "codex":{"servers":{"lookup":{"enabled":false,"server":{"command":"demo"}}}}
    }});
    let config =
        MultiAppConfig::decode_legacy(&input.to_string(), &mut LegacySkills::default()).unwrap();
    let servers = config.mcp.servers.unwrap();
    assert!(servers["lookup"].apps.is_empty());
    assert_eq!(servers["lookup"].server, json!({"command":"demo"}));
    assert_eq!(
        servers["environments"].apps.enabled_targets(),
        [McpTargetId::GrokBuild]
    );
}

#[test]
fn assignment_maps_reject_unknown_active_or_scoped_values() {
    for apps in [
        json!({"codex":false,"omp":true}),
        json!({"dsh":{"scope":"A","enabled":false}}),
        json!({"deepseek-harness":[{"profile":"B"}]}),
        json!({"openclaw":true}),
        json!({"claude-desktop":true}),
        json!({"codex":true,"dsh":true}),
        json!({"grok-build":true}),
        json!({"claudedesktop":true}),
        json!({"grokbuild":{"enabled":true}}),
        json!({"grokbuild":"false"}),
        json!({"codex":1}),
        json!({"claude-desktop":null}),
        json!({" Codex ":true}),
        json!({"codex":null}),
        json!([true]),
    ] {
        assert!(
            serde_json::from_value::<SkillApps>(apps.clone()).is_err(),
            "{apps}"
        );
        assert!(
            serde_json::from_value::<McpApps>(apps.clone()).is_err(),
            "{apps}"
        );
    }
    let duplicate = r#"{"codex":true,"codex":false}"#;
    assert!(serde_json::from_str::<SkillApps>(duplicate).is_err());
    assert!(serde_json::from_str::<McpApps>(duplicate).is_err());
}

#[test]
fn legacy_disabled_markers_and_missing_flags_do_not_change_supported_assignments() {
    for id in SkillTargetId::all().map(SkillTargetId::as_str) {
        let mut apps = json!({"claude-desktop":false,"openclaw":false});
        apps[id] = json!(true);
        let skill: SkillApps = serde_json::from_value(apps.clone()).unwrap();
        let mcp: McpApps = serde_json::from_value(apps).unwrap();
        assert_eq!(
            skill.enabled_targets(),
            [id.parse::<SkillTargetId>().unwrap()]
        );
        assert_eq!(mcp.enabled_targets(), [id.parse::<McpTargetId>().unwrap()]);
        assert_eq!(json!(skill)[id], true);
        assert_eq!(json!(mcp)[id], true);
    }
    let selection: ImportSkillSelection = serde_json::from_value(json!({
        "directory":"minutes","readOnly":false,
        "apps":{"claude-desktop":false,"openclaw":false,"codex":false}
    }))
    .unwrap();
    assert!(selection.apps.is_empty());
    let old: ImportSkillSelection = serde_json::from_value(json!({"directory":"minutes"})).unwrap();
    assert_eq!(old.apps, selection.apps);
    let server: McpServer = serde_json::from_value(json!({
        "id":"lookup","name":"Local","sources":["codex"],"preconfiguredTargets":[],
        "server":{"command":"demo","custom":{"omp":true}},"apps":{"codex":false}
    }))
    .unwrap();
    assert!(server.apps.is_empty());
    assert_eq!(server.server["custom"]["omp"], true);
}
