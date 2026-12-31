#![cfg(test)]
use super::*;
use serde_json::json;
use std::sync::{Arc, Barrier};
use std::thread;

fn test_server() -> McpServer {
    McpServer {
        id: "shared-server".to_string(),
        name: "Shared Server".to_string(),
        server: json!({ "command": "echo", "args": ["hello"] }),
        apps: McpApps {
            gemini: true,
            ..McpApps::default()
        },
        description: Some("description".to_string()),
        homepage: Some("https://example.com".to_string()),
        docs: None,
        tags: vec!["shared".to_string()],
    }
}

#[test]
fn single_server_lookup_preserves_metadata_and_target_flags() {
    let db = Database::memory().expect("create memory db");
    let mut expected = test_server();
    for target in McpTargetId::all() {
        expected.apps.set_enabled_for_target(&target, true);
    }
    expected.docs = Some("https://example.com/docs".to_string());
    db.save_mcp_server(&expected).expect("seed server");

    let observed = db
        .get_mcp_server(&expected.id)
        .expect("read server")
        .expect("server exists");
    assert_eq!(
        serde_json::to_value(observed).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
}

#[test]
fn single_server_lookup_matches_literal_ids_and_leaves_missing_rows_absent() {
    let db = Database::memory().expect("create memory db");
    db.save_mcp_server(&test_server()).expect("seed server");
    let mut quoted = test_server();
    quoted.id = "server' OR 1=1 --".to_string();
    db.save_mcp_server(&quoted).expect("seed quoted server");

    let observed = db
        .get_mcp_server(&quoted.id)
        .expect("read quoted server")
        .expect("quoted server exists");
    assert_eq!(observed.id, quoted.id);
    assert!(db
        .get_mcp_server("missing")
        .expect("read missing")
        .is_none());
    assert_eq!(db.get_all_mcp_servers().expect("read servers").len(), 2);
}

#[test]
fn single_server_lookup_isolates_unrelated_unreadable_records() {
    let db = Database::memory().expect("create memory db");
    let expected = test_server();
    db.save_mcp_server(&expected).expect("seed server");
    let mut unreadable = test_server();
    unreadable.id = "unreadable".to_string();
    db.save_mcp_server(&unreadable)
        .expect("seed unreadable server");
    db.conn
        .lock()
        .expect("lock database")
        .execute(
            "UPDATE mcp_servers SET server_config = ?1 WHERE id = ?2",
            params![vec![0xffu8], unreadable.id],
        )
        .expect("set unreadable column");

    let observed = db
        .get_mcp_server(&expected.id)
        .expect("read requested server")
        .expect("requested server exists");
    assert_eq!(
        serde_json::to_value(observed).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    assert!(db.get_mcp_server(&unreadable.id).is_err());
    assert!(db.get_all_mcp_servers().is_err());
}

fn assert_invalid_json_is_reported(column: &str, index: usize, value: &str) {
    let db = Database::memory().expect("create memory db");
    let server = test_server();
    db.save_mcp_server(&server).expect("seed server");
    {
        let conn = db.conn.lock().expect("lock database");
        conn.execute(
            &format!("UPDATE mcp_servers SET {column} = ?1 WHERE id = ?2"),
            params![value, server.id],
        )
        .expect("set invalid JSON");
        let error = conn
            .query_row(MCP_SERVER_SELECT, [], row_to_mcp_server)
            .expect_err("invalid JSON must fail row conversion");
        match error {
            rusqlite::Error::FromSqlConversionFailure(actual_index, kind, source) => {
                assert_eq!(actual_index, index);
                assert_eq!(kind, rusqlite::types::Type::Text);
                let json_error = source
                    .downcast_ref::<McpJsonError>()
                    .expect("preserve safe JSON diagnostics");
                let expected = if column == "tags" {
                    serde_json::from_str::<Vec<String>>(value)
                        .unwrap_err()
                        .classify()
                } else {
                    serde_json::from_str::<serde_json::Value>(value)
                        .unwrap_err()
                        .classify()
                };
                assert_eq!(json_error.category, expected);
                assert_eq!(json_error.column, column);
                assert_eq!(json_error.line, 1);
                assert!(json_error.offset > 0);
                assert!(source.to_string().contains(column));
                assert!(source.to_string().contains(&format!("{expected:?}")));
                assert!(!source.to_string().contains("FAKE_SECRET_DO_NOT_LEAK"));
            }
            other => panic!("expected JSON conversion failure, got {other:?}"),
        }
    }
    assert!(matches!(
        db.get_mcp_server(&server.id),
        Err(AppError::Database(_))
    ));
    assert!(matches!(
        db.get_all_mcp_servers(),
        Err(AppError::Database(_))
    ));
    for error in [
        db.get_mcp_server(&server.id).unwrap_err(),
        db.get_all_mcp_servers().unwrap_err(),
    ] {
        let text = error.to_string();
        assert!(text.contains(column));
        let category = if column == "tags" {
            serde_json::from_str::<Vec<String>>(value)
                .unwrap_err()
                .classify()
        } else {
            serde_json::from_str::<serde_json::Value>(value)
                .unwrap_err()
                .classify()
        };
        assert!(text.contains(&format!("{category:?}")));
        assert!(!text.contains("FAKE_SECRET_DO_NOT_LEAK"));
    }
    let stored: String = db
        .conn
        .lock()
        .expect("lock database")
        .query_row(
            &format!("SELECT {column} FROM mcp_servers WHERE id = ?1"),
            params![server.id],
            |row| row.get(0),
        )
        .expect("read original bytes");
    assert_eq!(stored, value);
}

#[test]
fn malformed_server_config_returns_json_conversion_error() {
    assert_invalid_json_is_reported("server_config", 2, "{");
}

#[test]
fn malformed_tags_returns_json_conversion_error() {
    assert_invalid_json_is_reported("tags", 6, "[");
}

#[test]
fn tags_with_invalid_json_type_returns_json_conversion_error() {
    assert_invalid_json_is_reported("tags", 6, "null");
}

#[test]
fn invalid_json_errors_redact_secret_values() {
    assert_invalid_json_is_reported("tags", 6, r#""FAKE_SECRET_DO_NOT_LEAK""#);
    assert_invalid_json_is_reported(
        "server_config",
        2,
        r#"{"key":"FAKE_SECRET_DO_NOT_LEAK", invalid}"#,
    );
}

#[test]
fn target_toggle_rolls_back_when_row_json_is_invalid() {
    let db = Database::memory().expect("create memory db");
    let server = test_server();
    db.save_mcp_server(&server).expect("seed server");
    db.conn
        .lock()
        .unwrap()
        .execute(
            "UPDATE mcp_servers SET tags = ?1 WHERE id = ?2",
            params![r#""FAKE_SECRET_DO_NOT_LEAK""#, server.id],
        )
        .unwrap();
    let error = db
        .update_mcp_server_target_enabled(&server.id, &McpTargetId::Claude, true)
        .expect_err("invalid row must roll back toggle")
        .to_string();
    assert!(error.contains("tags"));
    assert!(error.contains("Data"));
    assert!(!error.contains("FAKE_SECRET_DO_NOT_LEAK"));
    let stored: (bool, String) = db
        .conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT enabled_claude, tags FROM mcp_servers WHERE id = ?1",
            params![server.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(!stored.0, "failed toggle must preserve original flag");
    assert_eq!(stored.1, r#""FAKE_SECRET_DO_NOT_LEAK""#);
}

#[test]
fn valid_empty_json_round_trips() {
    let db = Database::memory().expect("create memory db");
    let mut expected = test_server();
    expected.server = serde_json::Value::Null;
    expected.tags.clear();
    db.save_mcp_server(&expected).expect("seed empty JSON");

    let single = db
        .get_mcp_server(&expected.id)
        .expect("read empty JSON")
        .expect("server exists");
    let all = db.get_all_mcp_servers().expect("read all empty JSON");
    for observed in [&single, all.get(&expected.id).expect("server in list")] {
        assert_eq!(
            serde_json::to_value(observed).unwrap(),
            serde_json::to_value(&expected).unwrap()
        );
    }
}

#[test]
fn app_flag_updates_preserve_other_flags_and_return_authoritative_row() {
    let db = Database::memory().expect("create memory db");
    db.save_mcp_server(&test_server()).expect("seed server");

    let after_claude = db
        .update_mcp_server_app_enabled("shared-server", &AppType::Claude, true)
        .expect("enable Claude")
        .expect("server exists");
    assert!(after_claude.apps.claude);
    assert!(after_claude.apps.gemini);

    let after_codex = db
        .update_mcp_server_app_enabled("shared-server", &AppType::Codex, true)
        .expect("enable Codex")
        .expect("server exists");
    assert!(after_codex.apps.claude);
    assert!(after_codex.apps.codex);
    assert!(after_codex.apps.gemini);
    assert_eq!(after_codex.description.as_deref(), Some("description"));
    assert_eq!(after_codex.tags, vec!["shared"]);

    let stored = db
        .get_all_mcp_servers()
        .expect("read servers")
        .shift_remove("shared-server")
        .expect("stored server");
    assert_eq!(stored.apps, after_codex.apps);
}

#[test]
fn concurrent_app_flag_updates_do_not_lose_each_other() {
    let db = Arc::new(Database::memory().expect("create memory db"));
    db.save_mcp_server(&test_server()).expect("seed server");
    let barrier = Arc::new(Barrier::new(3));

    let handles = [AppType::Claude, AppType::Codex].map(|app| {
        let db = Arc::clone(&db);
        let barrier = Arc::clone(&barrier);
        thread::spawn(move || {
            barrier.wait();
            db.update_mcp_server_app_enabled("shared-server", &app, true)
                .expect("update app flag")
                .expect("server exists");
        })
    });

    barrier.wait();
    for handle in handles {
        handle.join().expect("join app toggle");
    }

    let stored = db
        .get_all_mcp_servers()
        .expect("read servers")
        .shift_remove("shared-server")
        .expect("stored server");
    assert!(stored.apps.claude);
    assert!(stored.apps.codex);
    assert!(stored.apps.gemini);
}

#[test]
fn app_flag_update_does_not_insert_a_missing_server() {
    let db = Database::memory().expect("create memory db");

    let updated = db
        .update_mcp_server_app_enabled("missing", &AppType::Claude, true)
        .expect("update missing server");

    assert!(updated.is_none());
    assert!(db.get_all_mcp_servers().expect("read servers").is_empty());
}

#[test]
fn unsupported_mcp_apps_keep_the_existing_noop_semantics() {
    let db = Database::memory().expect("create memory db");
    let original = test_server();
    db.save_mcp_server(&original).expect("seed server");

    for app in [AppType::ClaudeDesktop, AppType::OpenClaw] {
        let returned = db
            .update_mcp_server_app_enabled("shared-server", &app, true)
            .expect("toggle unsupported app")
            .expect("server exists");
        assert_eq!(returned.apps, original.apps);
    }
}

#[test]
fn codex_reimport_matches_projected_fields_and_preserves_catalogue_extensions() {
    let db = Database::memory().unwrap();
    for (native, changes) in [
        (
            json!({"command":"echo", "args":["hello"], "enabled_tools":[],
                    "tools":{"echo":{"approval_mode":"prompt"}}}),
            vec![
                ("command", json!("other")),
                ("args", json!(["changed"])),
                ("enabled_tools", json!(["echo"])),
                ("tools", json!({"echo":{"approval_mode":"approve"}})),
            ],
        ),
        (
            json!({"type":"http", "url":"https://example.test", "headers":{"X-Test":"one"}}),
            vec![
                ("url", json!("https://changed.test")),
                ("headers", json!({"X-Test":"two"})),
            ],
        ),
    ] {
        let mut stored = test_server();
        stored.server = native.clone();
        stored.server["timeout"] = json!(30);
        db.save_mcp_server(&stored).unwrap();
        let mut source = stored.clone();
        source.apps.codex = true;
        source.server = native;
        let import = |row: &McpServer| {
            db.import_mcp_servers_with_report(std::slice::from_ref(row), &McpTargetId::Codex)
        };
        assert_eq!(import(&source).unwrap().assignment_changed, 1);
        assert_eq!(import(&source).unwrap().unchanged, 1);
        for (key, value) in changes.into_iter().chain([("timeout", json!(45))]) {
            let mut changed = source.clone();
            changed.server[key] = value;
            assert!(import(&changed).is_err(), "{key}");
        }
        let observed = db.get_mcp_server(&stored.id).unwrap().unwrap();
        assert_eq!(observed.server, stored.server);
        assert!(observed.apps.codex && observed.apps.gemini);
    }
}

#[test]
fn codex_reimport_recognizes_url_only_and_implicitly_typed_sse() {
    let db = Database::memory().unwrap();
    let mut row = test_server();
    let source = json!({"type":"http","url":"https://example.test"});
    for stored in [
        json!({"url":"https://example.test","timeout":30}),
        json!({"type":"sse","url":"https://example.test","timeout":30}),
    ] {
        row.server = stored.clone();
        db.save_mcp_server(&row).unwrap();
        let mut incoming = row.clone();
        incoming.apps.codex = true;
        incoming.server = source.clone();
        let batch = std::slice::from_ref(&incoming);
        if stored["type"] == "sse" {
            assert!(db
                .import_mcp_servers_with_report(batch, &McpTargetId::Codex)
                .is_err());
        }
        let implicit = HashSet::from([row.id.clone()]);
        db.import_mcp_servers_with_implicit_http(batch, &McpTargetId::Codex, &implicit)
            .unwrap();
        assert_eq!(db.get_mcp_server(&row.id).unwrap().unwrap().server, stored);
    }
}

#[test]
fn imported_mcp_batch_rolls_back_app_flags_when_a_later_insert_fails() {
    let db = Database::memory().expect("create memory db");
    let existing = test_server();
    db.save_mcp_server(&existing).expect("seed server");

    {
        let conn = db.conn.lock().expect("lock database");
        conn.execute_batch(
            "CREATE TRIGGER reject_second_mcp_import
                 BEFORE INSERT ON mcp_servers
                 WHEN NEW.id = 'zeta'
                 BEGIN
                   SELECT RAISE(ABORT, 'forced MCP import failure');
                 END;",
        )
        .expect("install failure trigger");
    }

    let mut equivalent = existing.clone();
    equivalent.apps.claude = true;
    equivalent.server = json!({
        "type": "stdio",
        "command": "echo",
        "args": ["hello"],
        "env": {},
        "cwd": ""
    });
    let mut rejected = existing.clone();
    rejected.id = "zeta".to_string();
    rejected.name = "Zeta".to_string();
    rejected.apps.claude = true;

    db.import_mcp_servers_atomically(&[equivalent, rejected], &AppType::Claude)
        .expect_err("second insert must fail the complete batch");

    let stored = db.get_all_mcp_servers().expect("read servers");
    let existing = stored.get("shared-server").expect("existing row remains");
    assert!(!existing.apps.claude, "earlier app update must roll back");
    assert!(existing.apps.gemini, "unrelated app flag must remain");
    assert!(
        !stored.contains_key("zeta"),
        "failed insert must not persist"
    );
    assert!(
        db.get_mcp_import_sources().unwrap().is_empty(),
        "provenance must roll back with the source"
    );
}

#[test]
fn disabled_source_mcp_clears_existing_assignment_without_inserting_a_new_row() {
    let db = Database::memory().expect("create memory db");
    let mut existing = test_server();
    existing.apps.opencode = true;
    db.save_mcp_server(&existing).expect("seed existing server");

    let mut disabled_existing = existing.clone();
    disabled_existing.apps.opencode = false;
    let mut disabled_new = existing.clone();
    disabled_new.id = "disabled-new".to_string();
    disabled_new.name = "Disabled New".to_string();
    disabled_new.apps.opencode = false;

    let new_count = db
        .import_mcp_servers_atomically(&[disabled_existing, disabled_new], &AppType::OpenCode)
        .expect("import disabled source entries");

    assert_eq!(new_count, 0);
    let stored = db.get_all_mcp_servers().expect("read servers");
    assert!(
        !stored
            .get("shared-server")
            .expect("existing row remains")
            .apps
            .opencode,
        "explicit source disablement must clear the existing assignment"
    );
    assert!(
        !stored.contains_key("disabled-new"),
        "an explicitly disabled source command must not become a new managed row"
    );
}

#[test]
fn unknown_provenance_is_unrecorded_and_cannot_be_overwritten_by_import() {
    let db = Database::memory().unwrap();
    let existing = test_server();
    db.save_mcp_server(&existing).unwrap();
    let key = format!("{MCP_SOURCE_PREFIX}{}", existing.id);
    let future = r#"{"contractVersion":2,"source":"future"}"#;
    db.conn
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)",
            params![key, future],
        )
        .unwrap();
    assert!(db.get_mcp_import_sources().unwrap().is_empty());
    let mut imported = existing.clone();
    imported.apps.qoderwork = true;
    assert!(db
        .import_mcp_servers_with_report(&[imported], &McpTargetId::QoderWork)
        .is_err());
    assert_eq!(
        db.get_mcp_server(&existing.id).unwrap().unwrap().apps,
        existing.apps
    );
    let stored: String = db
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT value FROM settings WHERE key = ?1", [&key], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(stored, future);
}

#[test]
fn deleting_a_server_removes_only_its_import_provenance() {
    let db = Database::memory().unwrap();
    let mut first = test_server();
    first.apps.qoderwork = true;
    let mut second = first.clone();
    second.id = "other-server".into();
    db.import_mcp_servers_with_report(&[first.clone(), second.clone()], &McpTargetId::QoderWork)
        .unwrap();
    db.delete_mcp_server(&first.id).unwrap();
    let sources = db.get_mcp_import_sources().unwrap();
    assert!(!sources.contains_key(&first.id));
    assert_eq!(sources[&second.id], vec![McpTargetId::QoderWork]);
}

#[test]
fn workbuddy_mcp_flag_round_trips_without_an_app_type() {
    let db = Database::memory().expect("create memory db");
    let mut server = test_server();
    server.apps.workbuddy = true;
    db.save_mcp_server(&server).expect("seed server");

    let stored = db
        .get_all_mcp_servers()
        .expect("read servers")
        .shift_remove("shared-server")
        .expect("stored server");
    assert!(stored.apps.workbuddy);
    assert!(stored.apps.gemini);

    let after_disable = db
        .update_mcp_server_target_enabled("shared-server", &McpTargetId::WorkBuddy, false)
        .expect("disable workbuddy")
        .expect("server exists");
    assert!(!after_disable.apps.workbuddy);
    assert!(after_disable.apps.gemini);
}

#[test]
fn qoderwork_and_trae_work_mcp_flags_round_trip_without_an_app_type() {
    let db = Database::memory().expect("create memory db");
    let mut server = test_server();
    server.apps.qoderwork = true;
    server.apps.trae_work = true;
    db.save_mcp_server(&server).expect("seed server");

    let stored = db
        .get_all_mcp_servers()
        .expect("read servers")
        .shift_remove("shared-server")
        .expect("stored server");
    assert!(stored.apps.qoderwork);
    assert!(stored.apps.trae_work);
    assert!(stored.apps.gemini);

    let after_disable = db
        .update_mcp_server_target_enabled("shared-server", &McpTargetId::QoderWork, false)
        .expect("disable qoderwork")
        .expect("server exists");
    assert!(!after_disable.apps.qoderwork);
    assert!(after_disable.apps.trae_work);
    assert!(after_disable.apps.gemini);
}
