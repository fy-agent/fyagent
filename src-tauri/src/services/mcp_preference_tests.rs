use super::*;
use crate::services::{
    batch_toggle::recorded::Request, change_snapshot::undo, snapshot_domains::ManagedSnapshotDomain,
};

fn configure(state: &AppState, enabled: bool) -> String {
    let request = Request {
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_id: "mcp.bulk".into(),
        operations: vec![operation(Codex, enabled, None)],
        preconfigure_only: true,
    };
    let preview = request.preview(state).unwrap();
    let receipt = request.execute(state, &preview).unwrap();
    assert_eq!(receipt.confirmed_net_changed_count, 1);
    receipt.snapshot_id.unwrap()
}

#[test]
#[serial_test::serial]
fn prefs499_mcp_reusing_id_does_not_inherit_or_replay_a_preference() {
    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let state = state();
    let selected = || {
        McpService::get_server_views(&state).unwrap()["managed"]
            .preconfigured_targets
            .clone()
    };
    state.db.save_mcp_server(&server("first", &[])).unwrap();
    configure(&state, true);
    assert_eq!(selected(), vec![Codex]);
    let old_disable = configure(&state, false);
    configure(&state, true);
    assert!(McpService::delete_server(&state, "managed").unwrap());
    state.db.save_mcp_server(&server("second", &[])).unwrap();
    assert!(selected().is_empty());
    let domain = ManagedSnapshotDomain(&state);
    assert!(matches!(
        undo(&old_disable, false, None, &domain),
        Err(crate::error::AppError::Config(code)) if code == "snapshot_unrestorable"
    ));
    assert!(selected().is_empty());
    assert!(!crate::codex_config::get_codex_config_dir().exists());
}

#[test]
#[serial_test::serial]
fn prefs499_mcp_legacy_delete_invalidates_disabled_marker() {
    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let state = state();
    state.db.save_mcp_server(&server("first", &[])).unwrap();
    configure(&state, true);
    let old_disable = configure(&state, false);
    state.db.delete_mcp_server("managed").unwrap();
    state.db.save_mcp_server(&server("second", &[])).unwrap();
    let domain = ManagedSnapshotDomain(&state);
    assert!(matches!(
        undo(&old_disable, false, None, &domain),
        Err(crate::error::AppError::Config(code)) if code == "snapshot_unrestorable"
    ));
    assert!(McpService::get_server_views(&state).unwrap()["managed"]
        .preconfigured_targets
        .is_empty());
}

#[test]
#[serial_test::serial]
fn prefs499_mcp_delete_restores_preference_with_undo_and_database_rollback() {
    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let state = state();
    state.db.save_mcp_server(&server("first", &[])).unwrap();
    configure(&state, true);
    let initial = state.db.assignment_preferences().unwrap();
    assert_eq!(initial.len(), 1);
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER stop_delete BEFORE DELETE ON settings
         WHEN OLD.key GLOB 'assignment_pref_v1:*'
         BEGIN SELECT RAISE(ABORT,'injected preference write failure'); END;",
        )
        .unwrap();
    assert!(McpService::delete_server(&state, "managed").is_err());
    assert!(state.db.get_mcp_server("managed").unwrap().is_some());
    assert_eq!(state.db.assignment_preferences().unwrap(), initial);
    state
        .db
        .conn
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER stop_delete")
        .unwrap();
    let before = snapshot_ids();
    assert!(McpService::delete_server(&state, "managed").unwrap());
    assert!(state.db.assignment_preferences().unwrap().is_empty());
    let deletion = snapshot_ids()
        .into_iter()
        .find(|id| !before.contains(id))
        .unwrap();
    let domain = ManagedSnapshotDomain(&state);
    assert_eq!(
        undo(&deletion, false, None, &domain).unwrap().status,
        "undone"
    );
    assert_eq!(state.db.assignment_preferences().unwrap(), initial);
    assert_eq!(
        McpService::get_server_views(&state).unwrap()["managed"].preconfigured_targets,
        vec![Codex]
    );
}

#[test]
#[serial_test::serial]
fn prefs499_mcp_view_cannot_join_older_preferences_to_a_replacement() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let home = tempfile::tempdir().unwrap();
    let _guard = HomeGuard::new(home.path());
    let state = state();
    state.db.save_mcp_server(&server("first", &[])).unwrap();
    state
        .db
        .set_setting("mcp_import_sources_v1:managed", r#"["claude"]"#)
        .unwrap();
    configure(&state, true);

    // A second SQLite connection commits the replacement precisely between
    // reading the settings and preparing the server query. WAL allows the old
    // reader to finish from the same revision without blocking the writer.
    let path = home.path().join("catalogue.db");
    let switched = Arc::new(AtomicBool::new(false));
    let hook = switched.clone();
    {
        let mut conn = state.db.conn.lock().unwrap();
        conn.execute("VACUUM INTO ?1", [path.to_str().unwrap()])
            .unwrap();
        *conn = rusqlite::Connection::open(&path).unwrap();
        let journal: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Read {
                    table_name: "mcp_servers",
                    ..
                }
            ) && !hook.swap(true, Ordering::SeqCst)
            {
                let writer = Database::memory().unwrap();
                *writer.conn.lock().unwrap() = rusqlite::Connection::open(&path).unwrap();
                writer.delete_mcp_server("managed").unwrap();
                writer.save_mcp_server(&server("second", &[])).unwrap();
            }
            Authorization::Allow
        }));
    }
    let old = McpService::get_server_views(&state).unwrap();
    assert!(switched.load(Ordering::SeqCst));
    assert_eq!(old["managed"].server.server["command"], "first");
    assert_eq!(old["managed"].sources, vec![Claude]);
    assert_eq!(old["managed"].preconfigured_targets, vec![Codex]);
    let current = McpService::get_server_views(&state).unwrap();
    assert_eq!(current["managed"].server.server["command"], "second");
    assert!(current["managed"].sources.is_empty());
    assert!(current["managed"].preconfigured_targets.is_empty());
}
