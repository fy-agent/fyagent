use super::*;
use crate::config::{get_app_config_path, TestHomeGuard};
use serde_json::json;

fn extended() -> MultiAppConfig {
    let mut cfg = MultiAppConfig::default();
    cfg.mcp.servers = Some(
        serde_json::from_value(json!({
            "tools":{"id":"tools","name":"工具","server":{"command":"demo"},
            "apps":{"opencode":true,"grokbuild":true,"hermes":true,"qoderwork":true,
                    "trae-work":true,"workbuddy":true,"gemini":true}}
        }))
        .unwrap(),
    );
    cfg.prompts = serde_json::from_value(json!({
        "opencode":{"prompts":{"p":{"id":"p","name":"简要","content":"一段话","enabled":true}}},
        "claude-desktop":{"prompts":{"p":{"id":"p","name":"详细","content":"三段话"}}},
        "grokbuild":{"prompts":{"p":{"id":"p","name":"口语","content":"两段话"}}},
        "openclaw":{"prompts":{"p":{"id":"p","name":"报告","content":"四段话"}}},
        "hermes":{"prompts":{"p":{"id":"p","name":"概览","content":"五段话"}}}
    }))
    .unwrap();
    cfg.common_config_snippets = serde_json::from_value(json!({
        "opencode":"setting1","openclaw":"setting2","hermes":"setting3"
    }))
    .unwrap();
    let provider = serde_json::from_value(
        json!({"id":"q","name":"备用","settingsConfig":{},"inFailoverQueue":true}),
    )
    .unwrap();
    cfg.apps
        .entry("codex".into())
        .or_default()
        .providers
        .insert("q".into(), provider);
    cfg
}

#[test]
fn migration504_full_mcp_assignments_survive_import() {
    let db = Database::memory().unwrap();
    db.migrate_from_json(&extended()).unwrap();
    let servers = db.get_all_mcp_servers().unwrap();
    let a = &servers["tools"].apps;
    assert!(a.gemini && a.opencode && a.hermes && a.grokbuild);
    assert!(a.workbuddy && a.qoderwork && a.trae_work);
    assert!(!a.codex && !a.claude);
}

#[test]
fn migration504_distinct_prompts_and_snippets_survive_import() {
    let db = Database::memory().unwrap();
    db.migrate_from_json(&extended()).unwrap();
    for (app, n) in [
        ("opencode", "一"),
        ("claude-desktop", "三"),
        ("grokbuild", "二"),
        ("openclaw", "四"),
        ("hermes", "五"),
    ] {
        let p = db.get_prompts(app).unwrap();
        assert_eq!(
            p.get("p").map(|v| v.content.clone()),
            Some(format!("{n}段话")),
            "{app}"
        );
    }
    for (i, app) in ["opencode", "openclaw", "hermes"].iter().enumerate() {
        assert_eq!(
            db.get_setting(&format!("common_config_{app}")).unwrap(),
            Some(format!("setting{}", i + 1))
        );
    }
}

#[test]
fn migration504_failover_selection_survives_import() {
    let db = Database::memory().unwrap();
    db.migrate_from_json(&extended()).unwrap();
    assert!(db.get_all_providers("codex").unwrap()["q"].in_failover_queue);
}

#[test]
fn migration504_conflicting_servers_never_reassign_permission_to_the_first_definition() {
    let mut cfg = MultiAppConfig::default();
    cfg.mcp.servers = None;
    cfg.mcp.claude.servers.insert(
        "x".into(),
        json!({"enabled":false,"server":{"command":"a"}}),
    );
    cfg.mcp
        .codex
        .servers
        .insert("x".into(), json!({"enabled":true,"server":{"command":"b"}}));
    let before = serde_json::to_value(&cfg).unwrap();
    assert!(cfg.migrate_mcp_to_unified().is_err());
    assert_eq!(before, serde_json::to_value(&cfg).unwrap());
}

#[test]
#[serial_test::serial]
fn migration504_loading_before_import_must_not_rewrite_legacy_json() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let path = get_app_config_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut cfg = MultiAppConfig::default();
    cfg.mcp.servers = None;
    cfg.mcp
        .codex
        .servers
        .insert("x".into(), json!({"enabled":true,"server":{"command":"b"}}));
    let original = serde_json::to_vec(&cfg).unwrap();
    std::fs::write(&path, &original).unwrap();
    let result = MultiAppConfig::load().unwrap();
    assert!(result.mcp.servers.unwrap()["x"].apps.codex);
    assert!(std::fs::read(&path).unwrap() == original);
}

#[test]
#[serial_test::serial]
fn migration504_aborted_import_leaves_no_live_database_that_blocks_retry() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let path = get_app_config_path();
    let db_path = path.with_file_name("fyagent.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = serde_json::to_vec(&extended()).unwrap();
    std::fs::write(&path, &original).unwrap();
    // Reproduce startup through the commit boundary. Refuse the final settings write.
    let cfg = MultiAppConfig::load().unwrap();
    let db = Database::init_with_memory_secrets_for_test().unwrap();
    db.conn.lock().unwrap().execute_batch(
        "CREATE TRIGGER stop_import BEFORE INSERT ON providers BEGIN SELECT RAISE(ABORT,'stop'); END;"
    ).unwrap();
    assert!(db.migrate_from_json(&cfg).is_err());
    drop(db);
    assert!(
        !db_path.exists(),
        "an empty live file masks the pending import on restart"
    );
    assert!(std::fs::read(&path).unwrap() == original);
}
