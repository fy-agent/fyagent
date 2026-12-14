//! Run the writer, inbox review and post-ack read in separate test processes.
use super::{operation, seed, server, snapshot_ids, AppState, Codex, Database, HomeGuard};
use crate::services::{
    batch_toggle::recorded::{acknowledge, delivery_id, lookup, pending, Request},
    change_snapshot::{
        receipts::{
            lookup_operation, lose_next_assignment_result, stop_after_reserving_assignment,
            WriteRequest,
        },
        register_assignment_test_home,
    },
};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::SystemTime,
};
use uuid::Uuid;

const PREFIX: &str = "fyagent-mcp-restart-";
const PHASE: &str = "FYAGENT_MCP_RESTART_PHASE";
const BEFORE: &str = "# prior\n";

#[test]
#[serial_test::serial]
fn receipt508_mcp_cross_process_recovery() {
    if let Ok(phase) = env::var(PHASE) {
        let home = PathBuf::from(env::var_os("FYAGENT_TEST_HOME").unwrap());
        assert_eq!(home.parent(), Some(env::temp_dir().as_path()));
        assert!(home
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(PREFIX));
        assert!(matches!(
            phase.as_str(),
            "write" | "review" | "acknowledged"
        ));
        register_assignment_test_home(&home).unwrap();
        assert_eq!(crate::config::get_home_dir(), home);
        assert_eq!(crate::config::get_app_config_dir(), home.join(".fyagent"));
        let _guard = HomeGuard::new(&home);
        let path = crate::mcp::live_config_path(Codex).unwrap();
        assert!(path.starts_with(&home));
        let published = match env::var("FYAGENT_MCP_RESTART_CASE").unwrap().as_str() {
            "reserved" => false,
            "published" => true,
            _ => panic!("unrecognised assignment restart case"),
        };
        if phase == "write" {
            write_and_lose_reply(&home, &path, published);
        } else {
            reopen(&home, &path, published, phase == "review");
        }
        fs::write(home.join(phase), b"done").unwrap();
        return;
    }

    // libtest names omit the crate component of module_path!().
    let full = concat!(module_path!(), "::receipt508_mcp_cross_process_recovery");
    let test = full.split_once("::").unwrap().1;
    for case in ["reserved", "published"] {
        let root = tempfile::Builder::new().prefix(PREFIX).tempdir().unwrap();
        let home = root.path();
        for phase in ["write", "review", "acknowledged"] {
            let output = Command::new(env::current_exe().unwrap())
                .args(["--exact", test, "--test-threads=1"])
                .current_dir(home)
                .env("FYAGENT_TEST_HOME", home)
                .env("HOME", home)
                .env("USERPROFILE", home)
                .env("CODEX_HOME", home.join(".codex"))
                .env("FYAGENT_MCP_RESTART_CASE", case)
                .env(PHASE, phase)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{case}/{phase}: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            // An exact filter matching zero tests also exits successfully.
            assert_eq!(fs::read(home.join(phase)).unwrap(), b"done");
        }
    }
}

fn open_state(create: bool) -> AppState {
    // Keep the test-only memory secret backend, but use a physical catalogue.
    // Neither restart may recreate a missing database or route incarnation.
    let mut db = Database::memory().unwrap();
    let dir = crate::config::get_app_config_dir();
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
    if create {
        fs::create_dir_all(&dir).unwrap();
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let conn = Connection::open_with_flags(dir.join("fyagent.db"), flags).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    db.conn = Mutex::new(conn);
    if create {
        db.create_tables().unwrap();
        db.ensure_route_incarnation().unwrap();
    }
    AppState::new(Arc::new(db))
}

fn request(id: String, enabled: bool) -> Request {
    Request {
        operation_id: id,
        target_id: "mcp.bulk".into(),
        operations: vec![operation(Codex, enabled, None)],
        preconfigure_only: false,
    }
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    ticket: WriteRequest,
    incarnation: String,
    snapshots: Vec<String>,
    config: String,
    modified: SystemTime,
}

fn write_and_lose_reply(home: &Path, path: &Path, published: bool) {
    let state = open_state(true);
    seed(path, BEFORE);
    state.db.save_mcp_server(&server("echo", &[])).unwrap();
    let original = request(Uuid::new_v4().to_string(), true);
    let ticket = original.preview(&state).unwrap();
    assert!(snapshot_ids().is_empty());
    if published {
        lose_next_assignment_result();
    } else {
        stop_after_reserving_assignment();
    }
    assert!(original.execute(&state, &ticket).is_err());
    let staged = lookup_operation(&ticket.operation_id).unwrap().unwrap();
    assert_eq!(staged.pending_verification_count, 1);
    assert_eq!(staged.items[0].committed, published);
    let saved = Checkpoint {
        ticket,
        incarnation: state.db.route_incarnation().unwrap(),
        snapshots: snapshot_ids(),
        config: fs::read_to_string(path).unwrap(),
        modified: fs::metadata(path).unwrap().modified().unwrap(),
    };
    assert_eq!(saved.snapshots.len(), usize::from(published));
    if published {
        let live: toml::Value = toml::from_str(&saved.config).unwrap();
        assert_eq!(
            live["mcp_servers"]["managed"]["command"].as_str(),
            Some("echo")
        );
    } else {
        assert_eq!(saved.config, BEFORE);
    }
    fs::write(
        home.join("checkpoint.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
}

fn reopen(home: &Path, path: &Path, published: bool, needs_review: bool) {
    let saved: Checkpoint =
        serde_json::from_slice(&fs::read(home.join("checkpoint.json")).unwrap()).unwrap();
    let state = open_state(false);
    assert_eq!(state.db.route_incarnation().unwrap(), saved.incarnation);
    let wrote = Arc::new(AtomicBool::new(false));
    let listener = wrote.clone();
    state
        .db
        .set_change_listener(move |table| {
            if table == "mcp_servers" {
                listener.store(true, Ordering::SeqCst);
            }
        })
        .unwrap();
    let id = &saved.ticket.operation_id;
    let expected = if published { "confirmed" } else { "failed" };
    let inbox = pending(&state, "mcp").unwrap();
    let resolved = lookup(&state, id, true).unwrap().unwrap();
    assert_eq!(resolved["ids"], json!(["managed"]));
    let receipt = &resolved["receipt"];
    assert_eq!(receipt["operationId"], *id);
    assert_eq!(receipt["previewId"], saved.ticket.preview_id);
    assert_eq!(receipt["state"], expected);
    assert_eq!(receipt["pendingVerificationCount"], 0);
    assert_eq!(receipt["confirmedNetChangedCount"], usize::from(published));
    assert_eq!(receipt["failedCount"], usize::from(!published));
    assert_eq!(receipt["snapshotId"], json!(saved.snapshots.first()));
    // Ask for a real change in both cases, never a no-op preview.
    let fresh = request(Uuid::new_v4().to_string(), !published);
    if needs_review {
        assert_eq!(inbox.len(), 1);
        let row = &inbox[0];
        assert_eq!(row["operationId"], *id);
        assert_eq!(row["state"], expected);
        assert_eq!(
            row["operations"],
            json!([{"id":"managed","target":"codex","enabled":true}])
        );
        assert_eq!(row["snapshotId"], json!(saved.snapshots.first()));
        assert_eq!(
            row["changedIndices"],
            if published { json!([0]) } else { json!([]) }
        );
        assert!(matches!(
            fresh.preview(&state),
            Err(crate::error::AppError::Conflict(_))
        ));
        assert_eq!(acknowledge(&state, id, None).unwrap(), *row);
        acknowledge(&state, id, Some(&delivery_id(row))).unwrap();
    } else {
        assert!(inbox.is_empty());
    }
    assert!(pending(&state, "mcp").unwrap().is_empty());
    let next = fresh.preview(&state).unwrap();
    assert_ne!(next.preview_id, saved.ticket.preview_id);
    // Re-delivery of the old request must only consult the original journal.
    let replay = request(id.clone(), true)
        .execute(&state, &saved.ticket)
        .unwrap();
    assert_eq!(replay.operation_id, *id);
    assert_eq!(lookup(&state, id, true).unwrap().unwrap(), resolved);
    assert!(pending(&state, "mcp").unwrap().is_empty());
    assert_eq!(snapshot_ids(), saved.snapshots);
    assert_eq!(
        state
            .db
            .get_mcp_server("managed")
            .unwrap()
            .unwrap()
            .apps
            .codex,
        published
    );
    assert!(!wrote.load(Ordering::SeqCst));
    assert_eq!(fs::read_to_string(path).unwrap(), saved.config);
    assert_eq!(
        fs::metadata(path).unwrap().modified().unwrap(),
        saved.modified
    );
}
