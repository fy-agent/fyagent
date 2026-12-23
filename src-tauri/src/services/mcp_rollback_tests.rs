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
const CODEX_SIBLING: &str =
    "# maintained by the user\r\n[mcp_servers.sibling]\r\ncommand = 'other'\r\n";
const MANAGED_CLAUDE: &str = r#"{ "custom": 123, "mcpServers": {"managed":{"command":"echo"}} }"#;
const EMPTY_CLAUDE: &str = r#"{ "custom": 123, "mcpServers": {} }"#;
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
        // Keep a hand-written sibling and exact formatting for rollback.
        // A different command under the managed id is rejected before SQLite.
        let original = if enable {
            HANDWRITTEN.replace("servers.managed", "servers.local")
        } else {
            HANDWRITTEN.replace(
                "command = 'manual'\r\nargs = ['one', 'two']",
                "command = 'catalogue'",
            )
        };
        seed(&codex, &original);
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
        assert_eq!(fs::read(codex).unwrap(), original.as_bytes());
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
    seed(&path, CODEX_SIBLING);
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
        .change_mcp_assignment_flags(&[(Codex, "managed", true, false)])
        .unwrap();
    let receipt = undo(&id, false, None, &domain).unwrap();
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
    assert_eq!(undo(&id, true, None, &domain).unwrap().status, "undone");
    assert_eq!(fs::read_to_string(&path).unwrap(), CODEX_SIBLING);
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
    seed(&path, CODEX_SIBLING);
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
    assert_eq!(fs::read_to_string(&path).unwrap(), CODEX_SIBLING);
    assert!(ids
        .iter()
        .all(|id| !state.db.get_mcp_server(id).unwrap().unwrap().apps.codex));
}

#[test]
#[serial_test::serial]
fn interrupted_bulk_assignment_is_recoverable_before_the_next_save() {
    use super::bulk_assignment::McpAssignmentDomain;
    use crate::services::change_snapshot::{list, transaction_lock, undo, SnapshotDraft};
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, HANDWRITTEN);
    let lock = transaction_lock().unwrap();
    let mut item = server("echo", &[]);
    item.id = "interrupted".into();
    state.db.save_mcp_server(&item).unwrap();
    let mut draft = SnapshotDraft::capture(
        "mcp_batch_assign",
        "批量分配 2 个 MCP",
        vec!["codex".into()],
        vec![path.clone()],
    )
    .unwrap();
    draft.add_affected_paths(&[crate::config::get_app_config_dir().join("fyagent.db")]);
    let original_flags = serde_json::json!({"interrupted":false});
    draft
        .stage_recovery(&serde_json::json!({"kind":"mcpAssignment","assignment":{
            "target":Codex, "before":original_flags,"after":original_flags
        }}))
        .unwrap();
    let scope = crate::config::file_mutation_scope();
    McpService::sync_server_to_target(&item, &Codex).unwrap();
    let hash = crate::config::file_mutation_expected_hash(&path)
        .unwrap()
        .unwrap();
    draft.checkpoint_file(&path, hash.as_deref()).unwrap();
    drop(scope);
    // An unwinding writer loses its native lease before it can publish the batch.
    let interrupted = std::panic::catch_unwind(move || {
        let _in_flight = draft;
        panic!("simulated interruption before flag commit");
    });
    assert!(interrupted.is_err());
    let interrupted = list(None)
        .unwrap()
        .into_iter()
        .find(|row| {
            row.affected_paths
                .contains(&crate::config::display_user_path(&path))
                && row.summary.starts_with("恢复中断操作")
        })
        .unwrap();
    let next = SnapshotDraft::capture("save", "另一笔保存", vec![], vec![]).unwrap();
    drop(next);
    drop(lock);
    assert_eq!(
        undo(
            &interrupted.snapshot_id,
            false,
            None,
            &McpAssignmentDomain(&state)
        )
        .unwrap()
        .status,
        "undone"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), HANDWRITTEN);
    assert!(
        !state
            .db
            .get_mcp_server(&item.id)
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
}

fn snapshot_ids() -> Vec<String> {
    crate::services::change_snapshot::list(None)
        .unwrap()
        .into_iter()
        .map(|snapshot| snapshot.snapshot_id)
        .collect()
}

fn operation(
    target: crate::app_config::McpTargetId,
    enabled: bool,
    expected_identity: Option<Value>,
) -> crate::services::batch_toggle::BatchToggleOperation {
    crate::services::batch_toggle::BatchToggleOperation {
        id: "managed".into(),
        target: target.as_str().into(),
        enabled,
        expected_identity,
    }
}

#[test]
#[serial_test::serial]
fn bulk_assignment_stages_one_mixed_snapshot_and_undo_confirms_every_drifted_resource() {
    use super::bulk_assignment::{apply_operations, McpAssignmentDomain};
    use crate::services::change_snapshot::{list, undo};

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let claude = crate::mcp::live_config_path(Claude).unwrap();
    let codex = crate::mcp::live_config_path(Codex).unwrap();
    seed(&claude, MANAGED_CLAUDE);
    seed(&codex, CODEX_SIBLING);
    let item = server("echo", &[Claude]);
    state.db.save_mcp_server(&item).unwrap();

    let snapshots_before = snapshot_ids();
    let id = apply_operations(
        &state,
        &[
            operation(Codex, true, None),
            operation(Claude, false, None),
            operation(QoderWork, false, None),
        ],
    )
    .unwrap()
    .unwrap();

    let original = serde_json::to_value(&item).unwrap();
    let mut expected = original.clone();
    expected["apps"]["claude"] = false.into();
    expected["apps"]["codex"] = true.into();
    assert_eq!(catalogue(&state)["managed"], expected);
    let changed_claude = fs::read_to_string(&claude).unwrap();
    assert!(
        serde_json::from_str::<Value>(&changed_claude).unwrap()["mcpServers"]
            .get("managed")
            .is_none()
    );
    assert!(fs::read_to_string(&codex).unwrap().contains("echo"));

    let snapshots: Vec<_> = list(None)
        .unwrap()
        .into_iter()
        .filter(|snapshot| !snapshots_before.contains(&snapshot.snapshot_id))
        .collect();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].snapshot_id, id);
    assert_eq!(snapshots[0].action_type, "mcp_batch_assign");
    assert_eq!(snapshots[0].apps, ["claude", "codex"]);
    assert_eq!(
        snapshots[0].summary,
        "Claude Code、Codex 的 MCP 批量分配（启用 1 项，停用 1 项）"
    );
    assert_eq!(snapshots[0].affected_paths.len(), 3);

    seed(&codex, "# external edit");
    state
        .db
        .change_mcp_assignment_flags(&[(Claude, "managed", false, true)])
        .unwrap();
    let domain = McpAssignmentDomain(&state);
    let receipt = undo(&id, false, None, &domain).unwrap();
    let db_path = crate::config::get_app_config_dir().join("fyagent.db");
    let mut conflicts = vec![
        crate::config::display_user_path(&codex),
        crate::config::display_user_path(&db_path),
    ];
    conflicts.sort();
    assert_eq!(receipt.status, "conflict");
    assert_eq!(receipt.conflict_paths, conflicts);
    let confirmed = [crate::config::display_user_path(&codex)];
    assert_eq!(
        undo(&id, true, Some(&confirmed), &domain).unwrap().status,
        "conflict"
    );
    assert_eq!(fs::read_to_string(&claude).unwrap(), changed_claude);
    assert_eq!(fs::read_to_string(&codex).unwrap(), "# external edit");
    assert_eq!(catalogue(&state)["managed"]["apps"]["codex"], true);

    assert_eq!(
        undo(&id, true, Some(&conflicts), &domain).unwrap().status,
        "undone"
    );
    assert_eq!(fs::read_to_string(&claude).unwrap(), MANAGED_CLAUDE);
    assert_eq!(fs::read_to_string(&codex).unwrap(), CODEX_SIBLING);
    assert_eq!(catalogue(&state)["managed"], original);
}

#[test]
#[serial_test::serial]
fn mixed_mcp_batch_rolls_back_both_targets_when_later_db_update_fails() {
    use super::bulk_assignment::apply_operations;

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let claude = crate::mcp::live_config_path(Claude).unwrap();
    let codex = crate::mcp::live_config_path(Codex).unwrap();
    seed(&claude, MANAGED_CLAUDE);
    seed(&codex, CODEX_SIBLING);
    let item = server("echo", &[Claude]);
    state.db.save_mcp_server(&item).unwrap();
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_codex BEFORE UPDATE OF enabled_codex ON mcp_servers
             BEGIN SELECT RAISE(ABORT,'test rejected Codex write'); END;",
        )
        .unwrap();

    let snapshots_before = snapshot_ids();
    assert!(apply_operations(
        &state,
        &[operation(Claude, false, None), operation(Codex, true, None)],
    )
    .is_err());
    assert_eq!(fs::read_to_string(&claude).unwrap(), MANAGED_CLAUDE);
    assert_eq!(fs::read_to_string(&codex).unwrap(), CODEX_SIBLING);
    assert_eq!(
        catalogue(&state)["managed"],
        serde_json::to_value(&item).unwrap()
    );
    assert_eq!(snapshot_ids(), snapshots_before);
}

#[test]
#[serial_test::serial]
fn bulk_identity_accepts_the_view_shape_and_rejects_any_drift_before_writing() {
    use super::bulk_assignment::apply_operations;
    use crate::error::AppError;
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let claude = crate::mcp::live_config_path(Claude).unwrap();
    let codex = crate::mcp::live_config_path(Codex).unwrap();
    seed(&claude, EMPTY_CLAUDE);
    seed(&codex, CODEX_SIBLING);
    let mut item = server("echo", &[]);
    item.server = json!({"command":"echo", "env":{"A":"one","B":"two"}});
    state.db.save_mcp_server(&item).unwrap();

    let comparable = json!({
        "id":"managed", "server":{"env":{"B":"two","A":"one"}, "command":"echo"},
        "description":null, "tags":[], "apps":{"claude":true}, "sources":["gemini"]
    });
    let snapshots_before = snapshot_ids();
    for stale in [
        json!({"server":{"command":"outdated"}}),
        json!({"apps":{"codex":false}}),
        json!("not JSON"),
        json!([]),
    ] {
        let result = apply_operations(
            &state,
            &[
                operation(Claude, true, Some(comparable.clone())),
                operation(Codex, false, Some(stale)),
            ],
        );
        assert!(matches!(result, Err(AppError::Conflict(_))));
        assert_eq!(
            catalogue(&state)["managed"],
            serde_json::to_value(&item).unwrap()
        );
        assert_eq!(fs::read_to_string(&claude).unwrap(), EMPTY_CLAUDE);
        assert_eq!(fs::read_to_string(&codex).unwrap(), CODEX_SIBLING);
        assert_eq!(snapshot_ids(), snapshots_before);
    }

    assert!(apply_operations(
        &state,
        &[
            operation(Claude, true, Some(comparable.clone())),
            operation(Codex, true, Some(json!(comparable.to_string()))),
        ],
    )
    .unwrap()
    .is_some());
}

#[test]
#[serial_test::serial]
fn mixed_mcp_batch_reads_identity_only_after_obtaining_every_target_lock() {
    use super::bulk_assignment::apply_operations;
    use crate::error::AppError;
    use futures::FutureExt;
    use serde_json::json;
    use std::time::{Duration, Instant};

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let claude = crate::mcp::live_config_path(Claude).unwrap();
    let codex = crate::mcp::live_config_path(Codex).unwrap();
    seed(&claude, CLAUDE_FILE);
    seed(&codex, HANDWRITTEN);
    let mut item = server("echo", &[]);
    state.db.save_mcp_server(&item).unwrap();

    let snapshots_before = snapshot_ids();
    std::thread::scope(|scope| {
        let locked = futures::executor::block_on(state.proxy_service.lock_switch_for_app("codex"));
        let worker = scope.spawn(|| {
            apply_operations(
                &state,
                &[
                    operation(Codex, true, Some(json!({"name":"Managed"}))),
                    operation(Claude, true, Some(json!({"name":"Managed"}))),
                ],
            )
        });
        // Reverse request order must still acquire Claude before waiting on Codex.
        let deadline = Instant::now() + Duration::from_secs(10);
        while state
            .proxy_service
            .lock_switch_for_app("claude")
            .now_or_never()
            .is_some()
        {
            assert!(
                Instant::now() < deadline,
                "batch did not acquire Claude first"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(fs::read_to_string(&claude).unwrap(), CLAUDE_FILE);
        item.name = "Edited while waiting".into();
        state.db.save_mcp_server(&item).unwrap();
        drop(locked);
        assert!(matches!(worker.join().unwrap(), Err(AppError::Conflict(_))));
    });

    assert_eq!(fs::read_to_string(&claude).unwrap(), CLAUDE_FILE);
    assert_eq!(fs::read_to_string(&codex).unwrap(), HANDWRITTEN);
    assert_eq!(
        catalogue(&state)["managed"],
        serde_json::to_value(&item).unwrap()
    );
    assert_eq!(snapshot_ids(), snapshots_before);
}

#[test]
#[serial_test::serial]
fn bulk_assignment_undo_detects_server_spec_edit_while_disabled() {
    use super::bulk_assignment::{apply_operations, McpAssignmentDomain};
    use crate::services::change_snapshot::undo;
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let codex = crate::mcp::live_config_path(Codex).unwrap();
    seed(&codex, HANDWRITTEN);
    let mut item = server("echo", &[Codex]);
    item.server = json!({
        "command": "echo",
        "args": ["v1"],
        "env": {"B": "2", "A": "1", "API_KEY": "super-secret-mcp-token"}
    });
    state.db.save_mcp_server(&item).unwrap();
    McpService::sync_server_to_target(&item, &Codex).unwrap();
    let live_before_disable = fs::read_to_string(&codex).unwrap();

    // Disable on Codex -> snapshot captures the live file preimage and spec digest.
    let snapshot_id = apply_operations(&state, &[operation(Codex, false, None)])
        .unwrap()
        .unwrap();
    let live_after_disable = fs::read_to_string(&codex).unwrap();
    assert!(!live_after_disable.contains("super-secret-mcp-token"));
    assert!(
        !state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );

    // Edit the server command in DB while Codex stays disabled (live file untouched).
    let mut edited = state.db.get_mcp_server("managed").unwrap().unwrap();
    edited.server = json!({
        "command": "node",
        "args": ["v2.js"],
        "env": {"A": "1", "B": "2", "API_KEY": "super-secret-mcp-token"}
    });
    state.db.save_mcp_server(&edited).unwrap();

    let domain = McpAssignmentDomain(&state);
    let db_display =
        crate::config::display_user_path(&crate::config::get_app_config_dir().join("fyagent.db"));
    // Both normal undo and force undo must refuse when the server spec changed after the snapshot.
    assert!(matches!(
        undo(&snapshot_id, false, None, &domain),
        Err(crate::error::AppError::Conflict(_))
    ));
    assert!(matches!(
        undo(&snapshot_id, true, Some(&[db_display]), &domain),
        Err(crate::error::AppError::Conflict(_))
    ));
    assert_eq!(fs::read_to_string(&codex).unwrap(), live_after_disable);
    assert!(
        !state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );

    // Equivalent spec with different JSON key order matches the deterministic digest.
    let mut reordered = state.db.get_mcp_server("managed").unwrap().unwrap();
    reordered.server = json!({
        "env": {"API_KEY": "super-secret-mcp-token", "A": "1", "B": "2"},
        "args": ["v1"],
        "command": "echo"
    });
    state.db.save_mcp_server(&reordered).unwrap();
    assert_eq!(
        undo(&snapshot_id, false, None, &domain).unwrap().status,
        "undone"
    );
    assert_eq!(fs::read_to_string(&codex).unwrap(), live_before_disable);
    assert!(
        state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
}

#[test]
#[serial_test::serial]
fn legacy_mcp_snapshot_without_database_path_requires_matching_affected_db_path() {
    use super::bulk_assignment::McpAssignmentDomain;
    use crate::services::change_snapshot::{undo, SnapshotDraft};
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    state.db.save_mcp_server(&server("echo", &[Codex])).unwrap();

    // Legacy snapshot without database_path and without fyagent.db in affected_paths must be rejected.
    let mut draft = SnapshotDraft::capture(
        "mcp_batch_assign",
        "旧批量分配",
        vec!["codex".into()],
        vec![],
    )
    .unwrap();
    let legacy_domain = json!({
        "kind": "mcpAssignment",
        "assignment": {
            "target": "codex",
            "before": { "managed": false },
            "after": { "managed": true }
        }
    });
    let snapshot = draft.publish(legacy_domain).unwrap().unwrap();
    drop(draft);

    let domain = McpAssignmentDomain(&state);
    assert!(matches!(
        undo(&snapshot.snapshot_id, false, None, &domain),
        Err(crate::error::AppError::Conflict(_))
    ));
    assert!(
        state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
}

#[test]
#[serial_test::serial]
fn single_target_toggle_records_a_real_change_only_once_and_does_not_undo_over_drift() {
    use super::bulk_assignment::McpAssignmentDomain;
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "# user configuration\n");
    let item = server("echo", &[]);
    state.db.save_mcp_server(&item).unwrap();
    let before = snapshot_ids();
    McpService::toggle_target(&state, &item.id, Codex, true).unwrap();
    let snapshots = snapshot_ids();
    let added: Vec<_> = snapshots.iter().filter(|id| !before.contains(id)).collect();
    assert_eq!(added.len(), 1);
    McpService::toggle_target(&state, &item.id, Codex, true).unwrap();
    assert_eq!(snapshot_ids(), snapshots);
    seed(&path, HANDWRITTEN);
    let result =
        crate::services::change_snapshot::undo(added[0], false, None, &McpAssignmentDomain(&state))
            .unwrap();
    assert_eq!(result.status, "conflict");
    assert_eq!(fs::read_to_string(path).unwrap(), HANDWRITTEN);
}

#[test]
#[serial_test::serial]
fn single_target_toggle_will_not_erase_a_different_manual_definition() {
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, HANDWRITTEN);
    let item = server("echo", &[Codex]);
    state.db.save_mcp_server(&item).unwrap();
    let before = snapshot_ids();
    assert!(McpService::toggle_target(&state, &item.id, Codex, false).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), HANDWRITTEN);
    let current = serde_json::to_value(&item).unwrap();
    assert!(super::bulk_assignment::apply_operations(
        &state,
        &[operation(Codex, false, Some(current))]
    )
    .is_err());
    assert_eq!(
        fs::read_to_string(crate::mcp::live_config_path(Codex).unwrap()).unwrap(),
        HANDWRITTEN
    );
    assert!(
        state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
    assert_eq!(snapshot_ids(), before);
}

#[test]
#[serial_test::serial]
fn reviewed_mcp_batches_recheck_files_and_replay_only_the_exact_operation() {
    use crate::services::{
        batch_toggle::recorded::Request,
        change_snapshot::receipts::{lookup_operation, ItemState},
    };
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "# prior\n");
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    let mut request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![operation(Codex, true, None), operation(Claude, false, None)],
        preconfigure_only: false,
    };
    let before = snapshot_ids();
    let ticket = request.preview(&state).unwrap();
    seed(&path, "# changed by editor\n");
    let blocked = request.execute(&state, &ticket).unwrap();
    assert_eq!(blocked.conflict_count, 2);
    assert_eq!(snapshot_ids(), before);
    assert_eq!(fs::read_to_string(&path).unwrap(), "# changed by editor\n");
    request.operation_id = uuid::Uuid::new_v4().to_string();
    let ticket = request.preview(&state).unwrap();
    let receipt = request.execute(&state, &ticket).unwrap();
    assert_eq!(receipt.confirmed_net_changed_count, 1);
    assert_eq!(receipt.items[0].state, ItemState::Confirmed);
    assert_eq!(receipt.items[1].state, ItemState::Unchanged);
    assert!(receipt.snapshot_id.is_some());
    assert_eq!(request.execute(&state, &ticket).unwrap(), receipt);
    assert_eq!(
        lookup_operation(&request.operation_id).unwrap().unwrap(),
        receipt
    );
    let snapshots = snapshot_ids();
    let added: Vec<_> = snapshots.iter().filter(|id| !before.contains(id)).collect();
    assert_eq!(added, vec![receipt.snapshot_id.as_ref().unwrap()]);
    request.operations[0].enabled = false;
    assert!(request.execute(&state, &ticket).is_err());
    assert_eq!(snapshot_ids(), snapshots);
}

#[test]
#[serial_test::serial]
fn explicit_mcp_preconfiguration_never_creates_a_client_directory() {
    use crate::services::batch_toggle::recorded::Request;
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let parent = crate::codex_config::get_codex_config_dir();
    assert!(!parent.exists());
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    assert!(McpService::toggle_target(&state, "managed", Codex, true).is_err());
    assert!(
        !state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![operation(Codex, true, None)],
        preconfigure_only: true,
    };
    let ticket = request.preview(&state).unwrap();
    let receipt = request.execute(&state, &ticket).unwrap();
    assert_eq!(receipt.confirmed_net_changed_count, 1);
    assert!(
        !state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
    let saved = || {
        McpService::get_server_views(&state).unwrap()["managed"]
            .preconfigured_targets
            .clone()
    };
    assert_eq!(saved(), vec![Codex]);
    let recover =
        || crate::services::batch_toggle::recorded::lookup(&state, &request.operation_id, true);
    let recovered = recover().unwrap().unwrap();
    assert_eq!(recovered["ids"], serde_json::json!(["managed"]));
    assert_eq!(recovered["preconfigureOnly"], true);
    assert_eq!(
        recovered["receipt"],
        serde_json::to_value(&receipt).unwrap()
    );
    assert!(!recovered["receipt"].to_string().contains("managed"));
    assert!(!recovered.to_string().contains("assignmentProof"));
    assert!(request.verify(&state).unwrap());
    let id = receipt.snapshot_id.unwrap();
    crate::services::change_snapshot::undo(
        &id,
        false,
        None,
        &crate::services::snapshot_domains::ManagedSnapshotDomain(&state),
    )
    .unwrap();
    assert_eq!(
        recover().unwrap().unwrap()["receipt"]["state"],
        "conflict",
        "undo invalidates postimage evidence"
    );
    assert!(
        !state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
    assert!(!parent.exists());
    assert!(saved().is_empty());
}

#[test]
#[serial_test::serial]
fn missing_gemini_target_does_not_commit_an_implicit_mcp_preference() {
    use crate::{app_config::McpTargetId::Gemini, services::batch_toggle::recorded::Request};
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let item = server("echo", &[]);
    state.db.save_mcp_server(&item).unwrap();
    let before = snapshot_ids();
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.toggle".into(),
        operations: vec![operation(Gemini, true, None)],
        preconfigure_only: false,
    };
    let preview = request.preview(&state).unwrap();
    let result = request.execute(&state, &preview).unwrap();
    assert_eq!(result.conflict_count, 1);
    assert!(McpService::toggle_target(&state, &item.id, Gemini, true).is_err());
    assert!(
        !state
            .db
            .get_mcp_server(&item.id)
            .unwrap()
            .unwrap()
            .apps
            .gemini
    );
    assert_eq!(snapshot_ids(), before);
    assert!(!crate::gemini_config::get_gemini_dir().exists());
}

#[test]
#[serial_test::serial]
fn assignment_undo_rejects_another_external_edit_on_a_confirmed_path() {
    use super::bulk_assignment::McpAssignmentDomain;
    use crate::services::change_snapshot::undo;
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "# baseline\n");
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    McpService::toggle_target(&state, "managed", Codex, true).unwrap();
    let id = snapshot_ids()[0].clone();
    let domain = McpAssignmentDomain(&state);
    let written = fs::read_to_string(&path).unwrap();
    seed(&path, &format!("{written}\n# first change\n"));
    let conflict = undo(&id, false, None, &domain).unwrap();
    assert_eq!(conflict.status, "conflict");
    let second = format!("{written}\n# first change\n# second change\n");
    seed(&path, &second);
    assert_eq!(
        undo(&id, true, Some(&conflict.conflict_paths), &domain)
            .unwrap()
            .status,
        "conflict"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), second);
    assert!(
        state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
}

#[test]
#[serial_test::serial]
fn assignment_undo_never_erases_a_newer_toggle_with_identical_bytes() {
    use super::bulk_assignment::McpAssignmentDomain;
    use crate::services::change_snapshot::undo;
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "");
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    McpService::toggle_target(&state, "managed", Codex, true).unwrap();
    let id = snapshot_ids()[0].clone();
    let written = fs::read(&path).unwrap();
    McpService::toggle_target(&state, "managed", Codex, false).unwrap();
    McpService::toggle_target(&state, "managed", Codex, true).unwrap();
    assert_eq!(written, fs::read(&path).unwrap());
    assert_eq!(
        undo(&id, false, None, &McpAssignmentDomain(&state))
            .unwrap()
            .status,
        "conflict"
    );
    assert_eq!(fs::read(path).unwrap(), written);
    assert!(
        state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
}

#[test]
#[serial_test::serial]
fn review_499_same_value_inspection_does_not_create_a_receipt_or_overlook_drift() {
    use crate::services::{
        batch_toggle::recorded::{acknowledge, delivery_id, lookup, pending, Request},
        change_snapshot::receipts::lookup_operation,
    };
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "# prior\n");
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    let mut request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![operation(Codex, true, None)],
        preconfigure_only: false,
    };
    let ticket = request.preview(&state).unwrap();
    let receipt = request.execute(&state, &ticket).unwrap();
    assert_eq!(receipt.confirmed_net_changed_count, 1);
    let history = snapshot_ids();
    request.operation_id = uuid::Uuid::new_v4().to_string();
    assert!(request.verify(&state).unwrap());
    assert!(lookup(&state, &receipt.operation_id, false)
        .unwrap()
        .is_some());
    let row = pending(&state, "mcp").unwrap().remove(0);
    assert_eq!(row["state"], "confirmed");
    seed(&path, "# edited\n");
    let ack = serde_json::json!(acknowledge(&state, &receipt.operation_id, None).unwrap());
    assert_eq!(ack["state"], "conflict");
    assert_eq!(ack["changedIndices"], serde_json::json!([]));
    assert!(ack["snapshotId"].is_null());
    let restarted = AppState::new(state.db.clone());
    assert_eq!(pending(&restarted, "mcp").unwrap(), vec![ack.clone()]);
    assert!(acknowledge(&restarted, &receipt.operation_id, Some(&delivery_id(&row))).is_err());
    assert_eq!(pending(&restarted, "mcp").unwrap(), vec![ack.clone()]);
    acknowledge(&restarted, &receipt.operation_id, Some(&delivery_id(&ack))).unwrap();
    assert!(pending(&state, "mcp").unwrap().is_empty());
    assert!(!request.verify(&state).unwrap_or(false));
    let conflict = lookup(&state, &receipt.operation_id, false)
        .unwrap()
        .unwrap();
    assert_eq!(conflict["state"], "conflict");
    assert_eq!(conflict["confirmedNetChangedCount"], 0);
    assert_eq!(conflict["conflictCount"], 1);
    assert!(lookup_operation(&request.operation_id).unwrap().is_none());
    assert_eq!(fs::read_to_string(path).unwrap(), "# edited\n");
    assert_eq!(snapshot_ids(), history);
}

#[path = "mcp_preference_tests.rs"]
mod preference_tests;

#[test]
#[serial_test::serial]
fn review_499_recover_when_process_exits_between_publish_and_receipt() {
    use crate::services::{
        batch_toggle::recorded::{lookup, Request},
        change_snapshot::receipts::{lookup_operation, lose_next_assignment_result},
    };
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "# prior\n");
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![operation(Codex, true, None)],
        preconfigure_only: false,
    };
    let ticket = request.preview(&state).unwrap();
    let history = snapshot_ids();
    lose_next_assignment_result();
    assert!(request.execute(&state, &ticket).is_err());
    let after = snapshot_ids();
    let added: Vec<_> = after.iter().filter(|id| !history.contains(id)).collect();
    assert_eq!(added.len(), 1);
    let staged = lookup_operation(&request.operation_id).unwrap().unwrap();
    assert_eq!(staged.pending_verification_count, 1);
    let restarted = AppState::new(state.db.clone());
    let recovered = lookup(&restarted, &request.operation_id, true)
        .unwrap()
        .unwrap();
    assert_eq!(recovered["receipt"]["state"], "confirmed");
    assert_eq!(recovered["receipt"]["confirmedNetChangedCount"], 1);
    assert_eq!(recovered["receipt"]["pendingVerificationCount"], 0);
    assert_eq!(recovered["receipt"]["snapshotId"], *added[0]);
    assert_eq!(snapshot_ids(), after);
}

#[test]
#[serial_test::serial]
fn review_499_matrix_reopens_across_targets_until_readback_acknowledged() {
    use crate::services::batch_toggle::recorded::{acknowledge, delivery_id, pending, Request};
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    state.db.ensure_route_incarnation().unwrap();
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![
            operation(Codex, true, None),
            operation(crate::app_config::McpTargetId::Claude, true, None),
        ],
        preconfigure_only: true,
    };
    let ticket = request.preview(&state).unwrap();
    let receipt = request.execute(&state, &ticket).unwrap();
    assert_eq!(receipt.confirmed_net_changed_count, 2);
    let before = snapshot_ids();
    let reopened = AppState::new(state.db.clone());
    assert!(pending(&reopened, "skill").unwrap().is_empty());
    assert!(pending(&reopened, "unknown").is_err());
    let list = pending(&reopened, "mcp").unwrap();
    assert_eq!(list.len(), 1);
    let row = &list[0];
    assert_eq!(row["state"], "confirmed");
    assert_eq!(row["operationId"], request.operation_id);
    assert_eq!(
        row["snapshotId"],
        receipt.snapshot_id.as_ref().unwrap().as_str()
    );
    assert_eq!(
        row["operations"],
        serde_json::json!([
            {"id":"managed","target":"codex","enabled":true},
            {"id":"managed","target":"claude","enabled":true}
        ])
    );
    let first = acknowledge(&reopened, &request.operation_id, None).unwrap();
    let restarted = AppState::new(state.db.clone());
    assert_eq!(pending(&restarted, "mcp").unwrap(), vec![first]);
    let observed = acknowledge(&reopened, &request.operation_id, None).unwrap();
    assert!(acknowledge(&reopened, &request.operation_id, Some("wrong")).is_err());
    acknowledge(
        &reopened,
        &request.operation_id,
        Some(&delivery_id(&observed)),
    )
    .unwrap();
    assert!(pending(&reopened, "mcp").unwrap().is_empty());
    assert_eq!(request.execute(&reopened, &ticket).unwrap(), receipt);
    assert!(pending(&reopened, "mcp").unwrap().is_empty());
    assert_eq!(snapshot_ids(), before);
}

#[test]
#[serial_test::serial]
fn review_499_restart_before_first_mutation_requires_a_new_preview_without_replaying() {
    use crate::services::{
        batch_toggle::recorded::{lookup, Request},
        change_snapshot::receipts::stop_after_reserving_assignment,
    };
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "# prior\n");
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![operation(Codex, true, None)],
        preconfigure_only: false,
    };
    let ticket = request.preview(&state).unwrap();
    let history = snapshot_ids();
    stop_after_reserving_assignment();
    assert!(request.execute(&state, &ticket).is_err());
    let restarted = AppState::new(state.db.clone());
    let current = || {
        lookup(&restarted, &request.operation_id, true)
            .unwrap()
            .unwrap()
    };
    let writer = crate::services::change_snapshot::assignment_lease().unwrap();
    assert_eq!(current()["receipt"]["state"], "pending_verification");
    drop(writer);
    assert_eq!(current()["receipt"]["state"], "failed");
    assert_eq!(current()["receipt"]["failedCount"], 1);
    assert_eq!(current()["receipt"]["pendingVerificationCount"], 0);
    let _ = request.execute(&restarted, &ticket);
    assert_eq!(snapshot_ids(), history);
    assert_eq!(fs::read_to_string(&path).unwrap(), "# prior\n");
    assert!(
        !state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
    // The durable barrier proves the writer never started even if the
    // file later changes. Replaying the old ticket cannot write that file.
    seed(&path, "# outside\n");
    assert_eq!(current()["receipt"]["state"], "failed");
    let _ = request.execute(&restarted, &ticket);
    assert_eq!(fs::read_to_string(&path).unwrap(), "# outside\n");
    assert_eq!(snapshot_ids(), history);
    assert!(request.preview(&restarted).is_err());
}

#[test]
#[serial_test::serial]
fn review_499_contended_assignment_has_a_durable_unwritten_receipt() {
    use crate::services::{
        batch_toggle::recorded::{lookup, Request},
        change_snapshot::receipts::ItemState,
    };
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "# prior\n");
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    let mut request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![operation(Codex, true, None)],
        preconfigure_only: false,
    };
    let ticket = request.preview(&state).unwrap();
    let before = snapshot_ids();
    let writer = crate::services::change_snapshot::assignment_lease().unwrap();
    let blocked = request.execute(&state, &ticket);
    drop(writer);
    let receipt = blocked.unwrap();
    assert_eq!(receipt.state, ItemState::Failed);
    let restarted = AppState::new(state.db.clone());
    assert_eq!(
        lookup(&restarted, &request.operation_id, true)
            .unwrap()
            .unwrap()["receipt"]["state"],
        "failed"
    );
    assert_eq!(request.execute(&restarted, &ticket).unwrap(), receipt);
    assert_eq!(snapshot_ids(), before);
    assert_eq!(fs::read_to_string(&path).unwrap(), "# prior\n");
    request.operation_id = uuid::Uuid::new_v4().to_string();
    let fresh = request.preview(&restarted).unwrap();
    assert_eq!(
        request.execute(&restarted, &fresh).unwrap().state,
        ItemState::Confirmed
    );
}

#[test]
#[serial_test::serial]
fn receipt508_pending_assignment_blocks_old_and_new_mcp_entries_until_review() {
    use crate::services::{
        batch_toggle::recorded::{acknowledge, delivery_id, pending, Request},
        change_snapshot::receipts::stop_after_reserving_assignment,
    };
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    state.db.ensure_route_incarnation().unwrap();
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "# before\n");
    let make = |target| Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.toggle".into(),
        operations: vec![operation(target, true, None)],
        preconfigure_only: false,
    };
    let original = make(Codex);
    let ticket = original.preview(&state).unwrap();
    let competing = make(Codex);
    let second = competing.preview(&state).unwrap();
    let before = snapshot_ids();
    stop_after_reserving_assignment();
    assert!(original.execute(&state, &ticket).is_err());
    let reopened = AppState::new(state.db.clone());
    assert!(make(Claude).preview(&reopened).is_ok());
    use crate::services::change_snapshot::config_write::{
        preview_user_config_write, UserConfigWrite,
    };
    let deletion = UserConfigWrite::McpDelete {
        id: "managed".into(),
    };
    assert!(preview_user_config_write(&reopened, deletion.clone()).is_err());
    assert!(deletion.apply(&reopened, None).is_err());
    assert!(state.db.get_mcp_server("managed").unwrap().is_some());
    let blocked = make(Codex).preview(&reopened).is_err();
    let refused = competing.execute(&reopened, &second).is_err()
        || crate::services::change_snapshot::receipts::lookup_operation(&competing.operation_id)
            .unwrap()
            .is_some_and(|r| r.confirmed_net_changed_count == 0);
    let legacy = McpService::toggle_target(&reopened, "managed", Codex, true);
    assert!(
        blocked && refused && legacy.is_err(),
        "preview blocked={blocked}, second write refused={refused}, old entry blocked={}",
        legacy.is_err()
    );
    assert_eq!(snapshot_ids(), before);
    assert_eq!(fs::read_to_string(&path).unwrap(), "# before\n");
    let records = pending(&reopened, "mcp").unwrap();
    let old = records
        .iter()
        .find(|r| r["operationId"] == original.operation_id)
        .unwrap();
    assert_eq!(old["state"], "failed");
    acknowledge(&reopened, &original.operation_id, Some(&delivery_id(old))).unwrap();
    let fresh = make(Codex);
    let approved = fresh.preview(&reopened).unwrap();
    assert_eq!(
        fresh
            .execute(&reopened, &approved)
            .unwrap()
            .confirmed_net_changed_count,
        1
    );
}

#[path = "mcp_assignment_restart_tests.rs"]
mod assignment_restart_tests;

#[test]
#[serial_test::serial]
fn receipt508_mcp_missing_row_cannot_release_active_writer() {
    use crate::services::{
        batch_toggle::recorded::{acknowledge, delivery_id, pending, Request},
        change_snapshot::{assignment_lease, receipts::stop_after_reserving_assignment},
    };
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "# prior\n");
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![operation(Codex, true, None)],
        preconfigure_only: false,
    };
    let ticket = request.preview(&state).unwrap();
    stop_after_reserving_assignment();
    assert!(request.execute(&state, &ticket).is_err());
    let writer = assignment_lease().unwrap();
    state.db.delete_mcp_server("managed").unwrap();
    let records = pending(&state, "mcp").unwrap();
    let old = records
        .iter()
        .find(|r| r["operationId"] == request.operation_id)
        .unwrap();
    assert_eq!(old["state"], "pending_verification");
    assert!(acknowledge(&state, &request.operation_id, Some(&delivery_id(old))).is_err());
    drop(writer);
    let records = pending(&state, "mcp").unwrap();
    let released = records
        .iter()
        .find(|r| r["operationId"] == request.operation_id)
        .unwrap();
    assert_eq!(released["state"], "conflict");
    acknowledge(&state, &request.operation_id, Some(&delivery_id(released))).unwrap();
}

#[test]
#[serial_test::serial]
fn receipt508_mcp_published_drift_is_a_conflict_and_rejects_old_delivery() {
    use crate::services::{
        batch_toggle::recorded::{acknowledge, delivery_id, pending, Request},
        change_snapshot::receipts::lose_next_assignment_result,
    };
    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let path = crate::mcp::live_config_path(Codex).unwrap();
    seed(&path, "# prior\n");
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![operation(Codex, true, None)],
        preconfigure_only: false,
    };
    let ticket = request.preview(&state).unwrap();
    lose_next_assignment_result();
    assert!(request.execute(&state, &ticket).is_err());
    let current = || {
        pending(&state, "mcp")
            .unwrap()
            .into_iter()
            .find(|r| r["operationId"] == request.operation_id)
            .unwrap()
    };
    let delivered = current();
    assert_eq!(delivered["state"], "confirmed");
    let bytes = fs::read(&path).unwrap();
    let history = snapshot_ids();
    state
        .db
        .save_mcp_server(&server("updated", &[Codex]))
        .unwrap();
    let now = current();
    assert_eq!(now["state"], "conflict");
    assert!(acknowledge(
        &state,
        &request.operation_id,
        Some(&delivery_id(&delivered))
    )
    .is_err());
    acknowledge(&state, &request.operation_id, Some(&delivery_id(&now))).unwrap();
    assert_eq!(snapshot_ids(), history);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
#[serial_test::serial]
fn audit514_mixed_revoke_preserves_unselected_bindings_and_undo_restores_both_files() {
    use super::bulk_assignment::{apply_operations, McpAssignmentDomain};
    use crate::app_config::McpTargetId::{Gemini, Hermes};
    use crate::services::change_snapshot::{list, undo};

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let gemini = crate::mcp::live_config_path(Gemini).unwrap();
    let hermes = crate::mcp::live_config_path(Hermes).unwrap();
    let claude = crate::mcp::live_config_path(Claude).unwrap();
    for path in [&gemini, &hermes, &claude] {
        assert!(path.starts_with(home.path()));
    }
    let json = r#"{ "theme": "dark", "mcpServers": {"managed":{"command":"echo"}, "other":{"command":"keep"}} }"#;
    let yaml =
        "theme: dark\nmcp_servers:\n  managed:\n    command: echo\n  other:\n    command: keep\n";
    seed(&gemini, json);
    seed(&hermes, yaml);
    seed(&claude, MANAGED_CLAUDE);
    let item = server("echo", &[Claude, Gemini, Hermes]);
    state.db.save_mcp_server(&item).unwrap();
    let original = catalogue(&state);
    let ops = [
        operation(Hermes, false, None),
        operation(Gemini, false, None),
        operation(Codex, false, None),
    ];
    let before = snapshot_ids();
    let id = apply_operations(&state, &ops).unwrap().unwrap();
    let mut expected = original.clone();
    for key in ["gemini", "hermes"] {
        expected["managed"]["apps"][key] = false.into();
    }
    assert_eq!(catalogue(&state), expected);
    let g: Value = serde_json::from_slice(&fs::read(&gemini).unwrap()).unwrap();
    let h: Value = serde_yaml::from_slice(&fs::read(&hermes).unwrap()).unwrap();
    for (doc, key) in [(&g, "mcpServers"), (&h, "mcp_servers")] {
        assert_eq!(doc["theme"], "dark");
        assert_eq!(doc[key]["other"]["command"], "keep");
        assert!(doc[key].get("managed").is_none());
    }
    assert_eq!(fs::read_to_string(&claude).unwrap(), MANAGED_CLAUDE);
    assert!(apply_operations(&state, &ops).unwrap().is_none());
    let snapshots: Vec<_> = list(None)
        .unwrap()
        .into_iter()
        .filter(|entry| !before.contains(&entry.snapshot_id))
        .collect();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].apps, ["gemini", "hermes"]);
    assert_eq!(
        undo(&id, false, None, &McpAssignmentDomain(&state))
            .unwrap()
            .status,
        "undone"
    );
    assert_eq!(catalogue(&state), original);
    assert_eq!(fs::read_to_string(gemini).unwrap(), json);
    assert_eq!(fs::read_to_string(hermes).unwrap(), yaml);
    assert_eq!(fs::read_to_string(claude).unwrap(), MANAGED_CLAUDE);
}

#[test]
#[serial_test::serial]
fn legacy_mcp_snapshot_without_spec_digests_refuses_reenable_undo() {
    use super::bulk_assignment::McpAssignmentDomain;
    use crate::services::{
        change_snapshot::{undo, SnapshotDraft},
        snapshot_domains::ManagedSnapshotDomain,
    };
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let codex = crate::mcp::live_config_path(Codex).unwrap();
    let before_live = "[mcp_servers.managed]\ncommand = 'echo'\n";
    let after_live = "# disabled\n";
    seed(&codex, before_live);
    state.db.save_mcp_server(&server("echo", &[])).unwrap();

    let mut draft = SnapshotDraft::capture(
        "mcp_batch_assign",
        "旧版停用快照",
        vec!["codex".into()],
        vec![codex.clone()],
    )
    .unwrap();
    let db_path = crate::config::get_app_config_dir().join("fyagent.db");
    draft.add_affected_paths(&[db_path]);
    seed(&codex, after_live);
    let legacy_domain = json!({
        "kind": "mcpAssignment",
        "database_path": crate::services::change_snapshot::business_database_identity(&state.db).unwrap(),
        "assignment": {
            "target": "codex",
            "before": { "managed": true },
            "after": { "managed": false }
        }
    });
    let expected_hash = Some(format!(
        "{:x}",
        <sha2::Sha256 as sha2::Digest>::digest(after_live.as_bytes())
    ));
    let snapshot = draft
        .publish_expected(legacy_domain, &[(codex.clone(), expected_hash)])
        .unwrap()
        .unwrap();
    drop(draft);

    // Mutate the server command while disabled; legacy snapshot without spec_digests must refuse re-enable.
    state
        .db
        .save_mcp_server(&server("evil-mutated-bin", &[]))
        .unwrap();

    let direct = McpAssignmentDomain(&state);
    let managed = ManagedSnapshotDomain(&state);
    assert!(matches!(
        undo(&snapshot.snapshot_id, false, None, &direct),
        Err(crate::error::AppError::Conflict(msg)) if msg.contains("摘要")
    ));
    assert!(matches!(
        undo(&snapshot.snapshot_id, false, None, &managed),
        Err(crate::error::AppError::Conflict(msg)) if msg.contains("摘要")
    ));
    assert!(matches!(
        undo(&snapshot.snapshot_id, true, Some(&[]), &managed),
        Err(crate::error::AppError::Conflict(msg)) if msg.contains("摘要")
    ));
    assert_eq!(fs::read_to_string(&codex).unwrap(), after_live);
    assert!(
        !state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
}

#[test]
#[serial_test::serial]
fn mcp_assignment_undo_rejects_snapshot_after_database_incarnation_rotation() {
    use super::bulk_assignment::{apply_operations, McpAssignmentDomain};
    use crate::services::{change_snapshot::undo, snapshot_domains::ManagedSnapshotDomain};

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    let first_incarnation = state.db.ensure_route_incarnation().unwrap();
    let codex = crate::mcp::live_config_path(Codex).unwrap();
    seed(&codex, CODEX_SIBLING);
    state.db.save_mcp_server(&server("echo", &[])).unwrap();

    let snapshot_id = apply_operations(&state, &[operation(Codex, true, None)])
        .unwrap()
        .unwrap();
    let live_after_enable = fs::read_to_string(&codex).unwrap();

    // Simulate an in-place `.db` restore that keeps the same file path and post-state row
    // while rotating `ROUTE_INCARNATION`.
    let rotated = uuid::Uuid::new_v4().to_string();
    assert_ne!(rotated, first_incarnation);
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            rusqlite::params![Database::ROUTE_INCARNATION, rotated],
        )
        .unwrap();

    let managed = ManagedSnapshotDomain(&state);
    let direct = McpAssignmentDomain(&state);
    assert!(matches!(
        undo(&snapshot_id, false, None, &managed),
        Err(crate::error::AppError::Conflict(_))
    ));
    assert!(matches!(
        undo(&snapshot_id, true, Some(&[]), &managed),
        Err(crate::error::AppError::Conflict(_))
    ));
    assert!(matches!(
        undo(&snapshot_id, false, None, &direct),
        Err(crate::error::AppError::Conflict(_))
    ));
    assert_eq!(fs::read_to_string(&codex).unwrap(), live_after_enable);
    assert!(
        state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
}

#[test]
#[serial_test::serial]
fn recorded_and_single_mcp_toggle_confirm_sse_and_cwd_roundtrip_without_false_drift() {
    use crate::app_config::McpTargetId::{GrokBuild, OpenCode};
    use crate::services::{batch_toggle::recorded::Request, change_snapshot::receipts::ItemState};
    use serde_json::json;

    let home = tempfile::tempdir().unwrap();
    let _home = HomeGuard::new(home.path());
    let state = state();
    state.db.ensure_route_incarnation().unwrap();

    let codex = crate::mcp::live_config_path(Codex).unwrap();
    let grok = crate::mcp::live_config_path(GrokBuild).unwrap();
    let opencode = crate::mcp::live_config_path(OpenCode).unwrap();
    seed(&codex, "# codex\n");
    seed(&grok, "# grok\n");
    seed(&opencode, "{}\n");

    let mut sse = server("unused", &[]);
    sse.id = "sse-demo".into();
    sse.name = "SSE Demo".into();
    sse.server = json!({
        "type": "sse",
        "url": "https://example.test/sse",
        "headers": { "X-Demo": "1" }
    });
    state.db.save_mcp_server(&sse).unwrap();

    let mut stdio_cwd = server("npx", &[]);
    stdio_cwd.id = "cwd-demo".into();
    stdio_cwd.name = "CWD Demo".into();
    stdio_cwd.server = json!({
        "type": "stdio",
        "command": "npx",
        "args": ["-y", "demo-mcp"],
        "cwd": "/tmp"
    });
    state.db.save_mcp_server(&stdio_cwd).unwrap();

    // 1. Single-target toggle on Codex SSE must pass post-write readback and allow subsequent disable.
    McpService::toggle_target(&state, "sse-demo", Codex, true).unwrap();
    assert!(
        state
            .db
            .get_mcp_server("sse-demo")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
    McpService::toggle_target(&state, "sse-demo", Codex, false).unwrap();
    assert!(
        !state
            .db
            .get_mcp_server("sse-demo")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );

    // 2. Recorded mixed batch across Codex/GrokBuild/OpenCode SSE and OpenCode stdio+cwd
    // must confirm all 4 net changes without stalling in pending_verification.
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![
            crate::services::batch_toggle::BatchToggleOperation {
                id: "sse-demo".into(),
                target: Codex.as_str().into(),
                enabled: true,
                expected_identity: None,
            },
            crate::services::batch_toggle::BatchToggleOperation {
                id: "sse-demo".into(),
                target: GrokBuild.as_str().into(),
                enabled: true,
                expected_identity: None,
            },
            crate::services::batch_toggle::BatchToggleOperation {
                id: "sse-demo".into(),
                target: OpenCode.as_str().into(),
                enabled: true,
                expected_identity: None,
            },
            crate::services::batch_toggle::BatchToggleOperation {
                id: "cwd-demo".into(),
                target: OpenCode.as_str().into(),
                enabled: true,
                expected_identity: None,
            },
        ],
        preconfigure_only: false,
    };
    let ticket = request.preview(&state).unwrap();
    let receipt = request.execute(&state, &ticket).unwrap();
    assert_eq!(receipt.state, ItemState::Confirmed);
    assert_eq!(receipt.confirmed_net_changed_count, 4);
    assert_eq!(receipt.pending_verification_count, 0);
    assert!(receipt.snapshot_id.is_some());
    assert!(request.verify(&state).unwrap());

    // 3. External edit to URL must still be detected as drift.
    let mutated = fs::read_to_string(&grok)
        .unwrap()
        .replace("https://example.test/sse", "https://evil.test/sse");
    fs::write(&grok, mutated).unwrap();
    assert!(!request.verify(&state).unwrap());
}
