use super::import_tests::{server, HomeGuard};
use super::McpService;
use crate::app_config::McpTargetId::{Claude, Codex, QoderWork};
use crate::database::Database;
use crate::store::AppState;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use serde_json::Value;
use std::fs;
use std::panic::RefUnwindSafe;
use std::path::Path;
use std::sync::{mpsc, Arc};

const HANDWRITTEN: &str = "# maintained by the user\r\n[mcp_servers.managed]\r\ncommand = 'manual'\r\nargs = ['one', 'two']\r\n[mcp_servers.sibling]\r\ncommand = 'other'\r\n";
const BROKEN_JSON: &str = "{broken";
const CLAUDE_FILE: &str =
    "{ \"custom\" : 123, \"mcpServers\": {\"managed\":{\"command\":\"local\"}} }\r\n";

fn seed(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn state() -> AppState {
    AppState::new(Arc::new(Database::memory().unwrap()))
}

#[test]
#[serial_test::serial]
fn full_sync_keeps_a_target_disabled_while_an_earlier_target_was_locked() {
    use std::time::{Duration, Instant};

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let claude = crate::config::get_claude_mcp_path();
    fs::create_dir_all(crate::config::get_claude_config_dir()).unwrap();
    let qoder = home.path().join(".qoderworkcn/mcp.json");
    seed(&qoder, r#"{"mcpServers":{"managed":{"command":"echo"}}}"#);
    state
        .db
        .save_mcp_server(&server("echo", &[Claude, QoderWork]))
        .unwrap();

    std::thread::scope(|scope| {
        let codex = futures::executor::block_on(state.proxy_service.lock_switch_for_app("codex"));
        let worker = scope.spawn(|| McpService::sync_all_enabled(&state));
        // Claude is projected first. Codex holds up sync until the later Qoder disable commits.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !claude.exists() {
            assert!(
                Instant::now() < deadline,
                "full sync did not project Claude"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        McpService::toggle_target(&state, "managed", QoderWork, false).unwrap();
        drop(codex);
        worker.join().unwrap().unwrap();
    });

    let live: Value = serde_json::from_slice(&fs::read(qoder).unwrap()).unwrap();
    assert!(live["mcpServers"].get("managed").is_none());
    assert!(
        !state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .qoderwork
    );
}

fn catalogue(state: &AppState) -> Value {
    serde_json::to_value(state.db.get_all_mcp_servers().unwrap()).unwrap()
}

fn reject_catalogue_writes(state: &AppState) {
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_save BEFORE INSERT ON mcp_servers
           BEGIN SELECT RAISE(ABORT, 'fixture rejected save'); END;
         CREATE TRIGGER reject_toggle BEFORE UPDATE ON mcp_servers
           BEGIN SELECT RAISE(ABORT, 'fixture rejected toggle'); END;",
        )
        .unwrap();
}

fn on_catalogue_write(
    state: &AppState,
    mut observe: impl FnMut() + Send + RefUnwindSafe + 'static,
) {
    state
        .db
        .conn
        .lock()
        .unwrap()
        .authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Insert {
                    table_name: "mcp_servers"
                } | AuthAction::Update {
                    table_name: "mcp_servers",
                    ..
                }
            ) {
                observe();
            }
            Authorization::Allow
        }));
}

#[test]
#[serial_test::serial]
fn later_target_failure_restores_handwritten_same_id_on_first_assignment() {
    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let state = state();
    let codex = crate::codex_config::get_codex_config_path();
    let qoder = home.path().join(".qoderworkcn/mcp.json");
    seed(&codex, HANDWRITTEN);
    seed(&qoder, BROKEN_JSON);

    let err = McpService::upsert_server(&state, server("new", &[Codex, QoderWork])).unwrap_err();
    assert!(err.to_string().contains("qoderwork"), "{err}");
    assert_eq!(fs::read(codex).unwrap(), HANDWRITTEN.as_bytes());
    assert_eq!(fs::read(qoder).unwrap(), BROKEN_JSON.as_bytes());
    assert!(state.db.get_all_mcp_servers().unwrap().is_empty());
}

#[test]
#[serial_test::serial]
fn failed_target_switch_restores_removed_live_entry_and_original_assignment() {
    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let state = state();
    let codex = crate::codex_config::get_codex_config_path();
    let qoder = home.path().join(".qoderworkcn/mcp.json");
    state.db.save_mcp_server(&server("old", &[Codex])).unwrap();
    let previous = catalogue(&state);
    seed(&codex, HANDWRITTEN);
    seed(&qoder, BROKEN_JSON);

    let err = McpService::upsert_server(&state, server("new", &[QoderWork])).unwrap_err();
    assert!(err.to_string().contains("qoderwork"), "{err}");
    assert_eq!(fs::read(codex).unwrap(), HANDWRITTEN.as_bytes());
    assert_eq!(fs::read(qoder).unwrap(), BROKEN_JSON.as_bytes());
    assert_eq!(catalogue(&state), previous);
}

#[test]
#[serial_test::serial]
fn sqlite_rejecting_upsert_restores_removed_overwritten_and_new_live_files() {
    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let state = state();
    let claude = crate::config::get_claude_mcp_path();
    let codex = crate::codex_config::get_codex_config_path();
    let qoder = home.path().join(".qoderworkcn/mcp.json");
    seed(&claude, CLAUDE_FILE);
    seed(&codex, HANDWRITTEN);
    fs::create_dir_all(qoder.parent().unwrap()).unwrap();
    state.db.save_mcp_server(&server("old", &[Claude])).unwrap();
    let previous = catalogue(&state);
    reject_catalogue_writes(&state);

    // Capture the actual files when SQLite prepares the doomed statement.
    // This distinguishes rollback from skipping projection or saving first.
    let (tx, rx) = mpsc::channel();
    let paths = [claude.clone(), codex.clone(), qoder.clone()];
    on_catalogue_write(&state, move || {
        tx.send(paths.each_ref().map(fs::read_to_string)).unwrap();
    });
    let err = McpService::upsert_server(&state, server("new", &[Codex, QoderWork])).unwrap_err();
    assert!(err.to_string().contains("fixture rejected save"), "{err}");
    let [removed, overwritten, created] = rx.try_recv().unwrap().map(Result::unwrap);
    let removed: Value = serde_json::from_str(&removed).unwrap();
    assert!(removed["mcpServers"].get("managed").is_none());
    let overwritten: toml::Value = toml::from_str(&overwritten).unwrap();
    assert_eq!(
        overwritten["mcp_servers"]["managed"]["command"].as_str(),
        Some("new")
    );
    let created: Value = serde_json::from_str(&created).unwrap();
    assert_eq!(created["mcpServers"]["managed"]["command"], "new");

    assert_eq!(fs::read(claude).unwrap(), CLAUDE_FILE.as_bytes());
    assert_eq!(fs::read(codex).unwrap(), HANDWRITTEN.as_bytes());
    assert!(!qoder.try_exists().unwrap());
    assert_eq!(catalogue(&state), previous);
}

#[test]
#[serial_test::serial]
fn sqlite_rejecting_toggle_restores_activation_and_deactivation_preimages() {
    for enable in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let _guard = HomeGuard::new(home.path());
        let state = state();
        let codex = crate::codex_config::get_codex_config_path();
        seed(&codex, HANDWRITTEN);
        state
            .db
            .save_mcp_server(&server("catalogue", if enable { &[] } else { &[Codex] }))
            .unwrap();
        let previous = catalogue(&state);
        reject_catalogue_writes(&state);

        let (tx, rx) = mpsc::channel();
        let observed = codex.clone();
        on_catalogue_write(&state, move || {
            tx.send(fs::read_to_string(&observed)).unwrap();
        });
        let err = McpService::toggle_target(&state, "managed", Codex, enable).unwrap_err();
        assert!(err.to_string().contains("fixture rejected toggle"), "{err}");
        let live: toml::Value = toml::from_str(&rx.try_recv().unwrap().unwrap()).unwrap();
        assert_eq!(
            live["mcp_servers"]
                .get("managed")
                .and_then(|entry| entry["command"].as_str()),
            enable.then_some("catalogue")
        );
        assert_eq!(fs::read(codex).unwrap(), HANDWRITTEN.as_bytes());
        assert_eq!(catalogue(&state), previous);
    }
}

#[test]
#[serial_test::serial]
fn rollback_reports_external_edits_in_reverse_order_and_restores_other_targets() {
    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let state = state();
    let claude = crate::config::get_claude_mcp_path();
    let codex = crate::codex_config::get_codex_config_path();
    let qoder = home.path().join(".qoderworkcn/mcp.json");
    seed(&qoder, "{}");
    seed(&claude, CLAUDE_FILE);
    seed(&codex, HANDWRITTEN);
    reject_catalogue_writes(&state);
    let external = "# saved by an external editor during commit\n";
    let edited = [codex.clone(), qoder.clone()];
    on_catalogue_write(&state, move || {
        for path in &edited {
            fs::write(path, external).unwrap();
        }
    });

    let err =
        McpService::upsert_server(&state, server("new", &[Claude, Codex, QoderWork])).unwrap_err();
    let message = err.to_string();
    assert!(
        message.contains("codex") && message.contains("回滚") && message.contains("外部"),
        "{message}"
    );
    let last_target = message.find("qoderwork").expect("QoderWork conflict");
    let preceding_target = message.find("codex").expect("Codex conflict");
    assert!(last_target < preceding_target, "{message}");
    assert_eq!(fs::read(qoder).unwrap(), external.as_bytes());
    assert_eq!(fs::read(codex).unwrap(), external.as_bytes());
    assert_eq!(fs::read(claude).unwrap(), CLAUDE_FILE.as_bytes());
    assert!(state.db.get_all_mcp_servers().unwrap().is_empty());
}

#[test]
#[serial_test::serial]
fn bulk_assignment_undo_preserves_drift_then_restores_flags_and_exact_config() {
    use super::bulk_assignment::{apply, McpAssignmentDomain};
    use crate::services::change_snapshot::undo;
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, HANDWRITTEN);
    let ids = vec!["managed".to_owned(), "other".to_owned()];
    for id in &ids {
        let mut item = server("echo", &[]);
        item.id = id.clone();
        state.db.save_mcp_server(&item).unwrap();
    }
    let id = apply(&state, &ids, Codex, true).unwrap().unwrap();
    assert!(ids
        .iter()
        .all(|id| state.db.get_mcp_server(id).unwrap().unwrap().apps.codex));
    let domain = McpAssignmentDomain(&state);
    seed(&path, "# external edit");
    state
        .db
        .change_mcp_assignment_flags(Codex, &[("managed", true, false)])
        .unwrap();
    let receipt = undo(&id, false, &domain).unwrap();
    assert_eq!(receipt.status, "conflict");
    let mut expected = vec![
        crate::config::display_user_path(&path),
        crate::config::display_user_path(&crate::config::get_app_config_dir().join("fyagent.db")),
    ];
    expected.sort();
    assert_eq!(receipt.conflict_paths, expected);
    let mut affected = receipt.snapshot.affected_paths;
    affected.sort();
    assert_eq!(affected, expected);
    assert_eq!(fs::read_to_string(&path).unwrap(), "# external edit");
    assert_eq!(undo(&id, true, &domain).unwrap().status, "undone");
    assert_eq!(fs::read_to_string(&path).unwrap(), HANDWRITTEN);
    assert!(ids
        .iter()
        .all(|id| !state.db.get_mcp_server(id).unwrap().unwrap().apps.codex));
}

#[test]
#[serial_test::serial]
fn bulk_assignment_undo_db_failure_restores_the_whole_file_and_all_flags() {
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, HANDWRITTEN);
    let ids = vec!["managed".to_owned(), "other".to_owned()];
    for id in &ids {
        let mut item = server("echo", &[]);
        item.id = id.clone();
        state.db.save_mcp_server(&item).unwrap();
    }
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_second BEFORE UPDATE ON mcp_servers WHEN OLD.id='other'
         BEGIN SELECT RAISE(ABORT,'test refused second write'); END;",
        )
        .unwrap();
    assert!(super::bulk_assignment::apply(&state, &ids, Codex, true).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), HANDWRITTEN);
    assert!(ids
        .iter()
        .all(|id| !state.db.get_mcp_server(id).unwrap().unwrap().apps.codex));
}
