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
        ("grokbuild", "两"),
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
    let dir = path.parent().unwrap();
    let failed = Database::stage_legacy(dir, |conn| {
        conn.execute_batch(
            "CREATE TRIGGER stop_import BEFORE INSERT ON providers BEGIN SELECT RAISE(ABORT,'stop'); END;"
        )?;
        Ok(())
    });
    assert!(failed.is_err());
    assert!(
        !db_path.exists(),
        "an empty live file masks the pending import on restart"
    );
    assert!(std::fs::read(&path).unwrap() == original);
    let receipt = Database::import_on_first_open(dir).unwrap().unwrap();
    assert!(!receipt.source_changed);
    assert!(!path.exists());
    assert!(std::fs::read(path.with_extension("json.migrated")).unwrap() == original);
    let db = Database::init_with_import(
        Box::new(crate::services::secret::MemorySecretBackend::new()),
        Some(&receipt),
    )
    .unwrap();
    assert!(db.get_all_providers("codex").unwrap()["q"].in_failover_queue);
    assert!(db.get_all_mcp_servers().unwrap()["tools"].apps.opencode);
    drop(db);
    assert!(Database::import_on_first_open(dir).unwrap().is_none());
}

#[test]
#[serial_test::serial]
fn migration504_protects_source_archive_and_intervening_database() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let path = get_app_config_path();
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let archive = path.with_extension("json.migrated");
    std::fs::write(&archive, b"older archive").unwrap();
    std::fs::write(&path, serde_json::to_vec(&extended()).unwrap()).unwrap();
    let live = dir.join("fyagent.db");
    let changed = serde_json::to_vec(&MultiAppConfig::default()).unwrap();
    assert!(Database::stage_legacy(dir, |_| {
        std::fs::write(&path, &changed).unwrap();
        Ok(())
    })
    .is_err());
    assert!(!live.exists());
    assert!(std::fs::read(&path).unwrap() == changed);
    let wal = dir.join("fyagent.db-wal");
    std::fs::write(&wal, b"pending recovery").unwrap();
    assert!(Database::import_on_first_open(dir).is_err());
    assert!(!live.exists());
    std::fs::remove_file(&wal).unwrap();
    assert!(Database::stage_legacy(dir, |_| {
        std::fs::write(&live, b"concurrent").unwrap();
        Ok(())
    })
    .is_err());
    assert_eq!(std::fs::read(&live).unwrap(), b"concurrent");
    std::fs::remove_file(&live).unwrap();
    assert!(Database::import_on_first_open(dir).unwrap().is_some());
    assert_eq!(std::fs::read(&archive).unwrap(), b"older archive");
    assert!(std::fs::read(&path).unwrap() == changed);
    assert!(Database::import_on_first_open(dir).unwrap().is_none());
}

#[test]
fn migration504_same_tool_preserves_complementary_metadata_and_refuses_conflicts() {
    let mut source = MultiAppConfig::default();
    source.mcp.servers = None;
    source.mcp.claude.servers.insert("x".into(),json!({
        "enabled":false, "server":{"command":"a"}, "homepage":"https://home.invalid", "tags":["a"]
    }));
    source.mcp.codex.servers.insert(
        "x".into(),
        json!({
            "name":"项目工具", "enabled":true,"server":{"command":"a"}, "tags":["b","a"],
            "docs":"https://docs.invalid", "description":"只读"
        }),
    );
    let mut conflict = source.clone();
    source.migrate_mcp_to_unified().unwrap();
    let all = source.mcp.servers.unwrap();
    let kept = &all["x"];
    assert!(!kept.apps.claude && kept.apps.codex);
    assert_eq!(kept.description.as_deref(), Some("只读"));
    assert_eq!(kept.homepage.as_deref(), Some("https://home.invalid"));
    assert_eq!(kept.docs.as_deref(), Some("https://docs.invalid"));
    assert_eq!(kept.name, "项目工具");
    assert_eq!(kept.tags, ["a", "b"]);
    conflict.mcp.claude.servers.get_mut("x").unwrap()["description"] = json!("另一条说明");
    let before = serde_json::to_value(&conflict).unwrap();
    assert!(conflict.migrate_mcp_to_unified().is_err());
    assert_eq!(before, serde_json::to_value(&conflict).unwrap());
}

#[test]
#[serial_test::serial]
fn migration504_user_removed_all_repositories_stays_empty_after_startup_seed_and_reopen() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let path = get_app_config_path();
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(&path, br#"{"version":2,"skills":{"skills":{},"repos":[]}}"#).unwrap();
    assert!(Database::import_on_first_open(dir).unwrap().is_some());
    for _ in 0..2 {
        let db = Database::init_with_provider_secrets(Box::new(
            crate::services::secret::MemorySecretBackend::new(),
        ))
        .unwrap();
        assert_eq!(db.init_default_skill_repos().unwrap(), 0);
        assert!(db.get_skill_repos().unwrap().is_empty());
    }
}

#[test]
#[serial_test::serial]
fn migration504_external_skill_store_appearance_or_changed_opt_in_stops_publication() {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let path = get_app_config_path();
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let secondary = dir.join("skills.json");
    std::fs::write(&path, br#"{"version":2}"#).unwrap();
    let edit = |enabled: bool| {
        let store = json!({"skills":{},"repos":[{"owner":"org","name":"x","branch":"main","enabled":enabled}]});
        std::fs::write(&secondary, serde_json::to_vec(&store).unwrap()).unwrap();
    };
    edit(true);
    let external_edit = |enabled| {
        Database::stage_legacy(dir, |_| {
            edit(enabled);
            Ok(())
        })
    };
    assert!(external_edit(false).is_err());
    assert!(!dir.join("fyagent.db").exists());
    std::fs::remove_file(&secondary).unwrap();
    assert!(external_edit(false).is_err());
    assert!(!dir.join("fyagent.db").exists());
    assert!(Database::import_on_first_open(dir).unwrap().is_some());
    let db = Database::init_with_provider_secrets(Box::new(
        crate::services::secret::MemorySecretBackend::new(),
    ))
    .unwrap();
    assert_eq!(db.init_default_skill_repos().unwrap(), 0);
    let repos = db.get_skill_repos().unwrap();
    assert_eq!(repos.len(), 1);
    assert_eq!(repos[0].name, "x");
    assert!(!repos[0].enabled);
}

fn check_published_database_change(replace: bool) {
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let path = get_app_config_path();
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(&path, serde_json::to_vec(&extended()).unwrap()).unwrap();
    let db = dir.join("fyagent.db");
    let publication = Database::import_on_first_open(dir).unwrap();
    std::fs::rename(&db, dir.join("moved.db")).unwrap();
    let previous = if replace {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE external_notes (note TEXT);")
            .unwrap();
        drop(conn);
        Some(std::fs::read(&db).unwrap())
    } else {
        None
    };
    // A late save leaves a legacy source at the old path while the user
    // is looking at the warning. Continuing must not replay it or seed a DB.
    let changed = br#"{"version":2}"#;
    std::fs::write(&path, changed).unwrap();
    let started = Database::init_with_import(
        Box::new(crate::services::secret::MemorySecretBackend::new()),
        publication.as_ref(),
    );
    assert!(
        started.is_err(),
        "must stop when the published file changed"
    );
    assert_eq!(std::fs::read(&db).ok(), previous);
    assert_eq!(std::fs::read(path).unwrap(), changed);
}

#[test]
#[serial_test::serial]
fn migration504_do_not_recreate_a_published_database_moved_during_warning() {
    check_published_database_change(false);
}

#[test]
#[serial_test::serial]
fn migration504_do_not_initialize_a_replacement_after_publication() {
    check_published_database_change(true);
}
