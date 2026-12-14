//! An accepted import and a later full projection touch different sets of cells.
use super::{
    import_tests::{server, HomeGuard},
    McpService,
};
use crate::{
    app_config::McpTargetId::{self, Claude, Codex},
    database::Database,
    mcp::{live_config_path, McpImportCounts},
    services::{
        batch_toggle::{recorded::Request, BatchToggleOperation},
        change_snapshot::receipts::{
            lookup_operation, lose_next_assignment_result, ItemState, OperationReceipt,
        },
    },
    store::AppState,
};
use std::{fs, path::PathBuf, sync::Arc};

const CODEX_MANAGED: &str = "[mcp_servers.managed]\ncommand = 'echo'\n";
const CODEX_OTHER: &str = "[mcp_servers.other]\ncommand = 'independent'\n";
const CLAUDE_OTHER: &str =
    r#"{ "custom": true, "mcpServers": {"other":{"command":"independent"}} }"#;

fn pending_assignment(target: McpTargetId, enabled: bool) -> (AppState, PathBuf, OperationReceipt) {
    let state = AppState::new(Arc::new(Database::memory().unwrap()));
    state.db.ensure_route_incarnation().unwrap();
    let path = live_config_path(target).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let initial = match (target, enabled) {
        (Codex, false) => CODEX_MANAGED,
        (Codex, true) => "# local settings\n",
        (Claude, true) => r#"{"custom":true,"mcpServers":{}}"#,
        _ => unreachable!(),
    };
    fs::write(&path, initial).unwrap();
    let mut original = server("echo", &[]);
    original.apps.set_enabled_for_target(&target, !enabled);
    state.db.save_mcp_server(&original).unwrap();
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![BatchToggleOperation {
            id: original.id.clone(),
            target: target.as_str().into(),
            enabled,
            expected_identity: None,
        }],
        preconfigure_only: false,
    };
    let preview = request.preview(&state).unwrap();
    lose_next_assignment_result();
    assert!(request.execute(&state, &preview).is_err());
    let pending = lookup_operation(&request.operation_id).unwrap().unwrap();
    assert_eq!(pending.state, ItemState::PendingVerification);
    assert!(pending.items[0].committed);
    let row = state.db.get_mcp_server(&original.id).unwrap().unwrap();
    assert_eq!(row.apps.is_enabled_for_target(&target), enabled);
    assert_eq!(
        McpService::live_definition_matches(target, &row).unwrap(),
        enabled
    );
    (state, path, pending)
}

#[test]
#[serial_test::serial]
fn assignment_fence_import_rejects_reenabled_source_and_accepts_independent_target() {
    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let (state, path, pending) = pending_assignment(Codex, false);
    // An external editor put the same definition back after the disable.
    fs::write(&path, CODEX_MANAGED).unwrap();
    assert!(McpService::live_definition_matches(Codex, &server("echo", &[])).unwrap());
    fs::write(live_config_path(Claude).unwrap(), CLAUDE_OTHER).unwrap();

    let report = McpService::import_from_sources(&state, vec![Codex, Claude]).unwrap();
    assert!(
        !state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex
    );
    assert_eq!(fs::read(&path).unwrap(), CODEX_MANAGED.as_bytes());
    assert_eq!(report.sources[0].failure_code, Some("source_failed"));
    assert_eq!(report.sources[0].counts, McpImportCounts::default());
    assert!(report.sources[1].failure_code.is_none());
    assert_eq!(report.sources[1].counts.added, 1);
    assert!(
        state
            .db
            .get_mcp_server("other")
            .unwrap()
            .unwrap()
            .apps
            .claude
    );
    assert_eq!(report.projection_failed, 0);
    assert_eq!(
        lookup_operation(&pending.operation_id).unwrap().unwrap(),
        pending
    );
}

fn check_unlisted_projection(target: McpTargetId, external: &str) {
    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let (state, path, pending) = pending_assignment(target, true);
    fs::write(&path, external).unwrap();
    let report = McpService::import_from_sources(&state, vec![target]).unwrap();
    assert!(report.sources[0].failure_code.is_none());
    assert_eq!(report.sources[0].counts.added, 1);
    let rows = state.db.get_all_mcp_servers().unwrap();
    assert!(rows["other"].apps.is_enabled_for_target(&target));
    assert!(rows["managed"].apps.is_enabled_for_target(&target));
    let (live, _) = McpService::read_target(target).unwrap();
    assert!(live.contains_key("other"));
    assert!(!live.contains_key("managed"));
    assert_eq!(report.projection_failed, 1);
    assert_eq!(report.projection_failures.len(), 1);
    let failure = &report.projection_failures[0];
    assert_eq!(failure.target, target);
    if target == Claude {
        assert_eq!(fs::read(&path).unwrap(), external.as_bytes());
        assert!(failure.server_id.is_none());
    } else {
        assert_eq!(failure.server_id.as_deref(), Some("managed"));
    }
    assert_eq!(
        lookup_operation(&pending.operation_id).unwrap().unwrap(),
        pending
    );
}

#[test]
#[serial_test::serial]
fn assignment_fence_codex_import_does_not_recreate_unlisted_pending_entry() {
    check_unlisted_projection(Codex, CODEX_OTHER);
}

#[test]
#[serial_test::serial]
fn assignment_fence_claude_import_preserves_collection_with_unlisted_pending_entry() {
    check_unlisted_projection(Claude, CLAUDE_OTHER);
}

fn check_manual_sync(target: McpTargetId, external: &str) {
    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let (state, path, pending) = pending_assignment(target, true);
    fs::write(&path, external).unwrap();
    let result = McpService::sync_enabled_for_app(&state, &target.as_app_type().unwrap());
    assert_eq!(fs::read(&path).unwrap(), external.as_bytes());
    assert!(result.is_err());
    assert_eq!(
        lookup_operation(&pending.operation_id).unwrap().unwrap(),
        pending
    );
}

#[test]
#[serial_test::serial]
fn assignment_fence_codex_manual_sync_preserves_pending_entry() {
    check_manual_sync(Codex, CODEX_OTHER);
}

#[test]
#[serial_test::serial]
fn assignment_fence_claude_manual_sync_preserves_pending_collection() {
    check_manual_sync(Claude, CLAUDE_OTHER);
}
