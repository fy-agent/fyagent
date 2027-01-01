#![cfg(test)]
use super::*;

#[test]
fn delete_session_removes_session_diff_messages_and_parts() {
    let temp = tempdir().expect("tempdir");
    let storage = temp.path();
    let project_id = "project-123";
    let session_id = "ses_123";
    let session_dir = storage.join("session").join(project_id);
    let message_dir = storage.join("message").join(session_id);
    let session_diff = storage
        .join("session_diff")
        .join(format!("{session_id}.json"));
    let part_dir = storage.join("part").join("msg_1");
    let session_file = session_dir.join(format!("{session_id}.json"));

    std::fs::create_dir_all(&session_dir).expect("create session dir");
    std::fs::create_dir_all(&message_dir).expect("create message dir");
    std::fs::create_dir_all(&part_dir).expect("create part dir");
    std::fs::create_dir_all(storage.join("project")).expect("create project dir");
    std::fs::create_dir_all(storage.join("session_diff")).expect("create session diff dir");

    std::fs::write(
        &session_file,
        format!(
            r#"{{
                  "id": "{session_id}",
                  "projectID": "{project_id}",
                  "directory": "/tmp/project",
                  "time": {{ "created": 1, "updated": 2 }}
                }}"#
        ),
    )
    .expect("write session file");
    std::fs::write(
        message_dir.join("msg_1.json"),
        format!(r#"{{"id":"msg_1","sessionID":"{session_id}","role":"user"}}"#),
    )
    .expect("write message file");
    std::fs::write(
        part_dir.join("prt_1.json"),
        r#"{"id":"prt_1","messageID":"msg_1"}"#,
    )
    .expect("write part file");
    std::fs::write(&session_diff, "[]").expect("write session diff");
    std::fs::write(
        storage.join("project").join(format!("{project_id}.json")),
        r#"{"id":"project-123"}"#,
    )
    .expect("write project file");

    delete_session(storage, &message_dir, session_id).expect("delete session");

    assert!(!session_file.exists());
    assert!(!message_dir.exists());
    assert!(!session_diff.exists());
    assert!(!part_dir.exists());
    assert!(storage
        .join("project")
        .join(format!("{project_id}.json"))
        .exists());
}

#[test]
fn delete_session_rejects_absolute_message_id_before_any_deletion() {
    let temp = tempdir().expect("tempdir");
    let storage = temp.path().join("storage");
    let session_id = "ses_absolute_escape";
    let outside = temp.path().join("outside-absolute");
    std::fs::create_dir_all(&outside).expect("create outside dir");
    let sentinel = outside.join("sentinel.txt");
    std::fs::write(&sentinel, "keep").expect("write sentinel");
    let message_dir = write_file_session_message(
        &storage,
        session_id,
        "message.json",
        outside.to_str().expect("utf-8 path"),
    );

    let result = delete_session(&storage, &message_dir, session_id);
    assert!(
        result.is_err(),
        "absolute message id was accepted: {result:?}; outside sentinel exists: {}",
        sentinel.exists()
    );
    let error = result.expect_err("checked error");

    assert!(error.contains("message ID"));
    assert!(sentinel.exists());
    assert!(message_dir.exists());
}

#[test]
fn delete_session_rejects_parent_traversal_before_any_deletion() {
    let temp = tempdir().expect("tempdir");
    let storage = temp.path().join("storage");
    let session_id = "ses_parent_escape";
    std::fs::create_dir_all(storage.join("part")).expect("create part root");
    let outside = temp.path().join("outside-parent");
    std::fs::create_dir_all(&outside).expect("create outside dir");
    let sentinel = outside.join("sentinel.txt");
    std::fs::write(&sentinel, "keep").expect("write sentinel");
    let message_dir =
        write_file_session_message(&storage, session_id, "message.json", "../../outside-parent");

    let result = delete_session(&storage, &message_dir, session_id);
    assert!(
        result.is_err(),
        "parent traversal was accepted: {result:?}; outside sentinel exists: {}",
        sentinel.exists()
    );
    let error = result.expect_err("checked error");

    assert!(error.contains("message ID"));
    assert!(sentinel.exists());
    assert!(message_dir.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn delete_session_rejects_symlink_part_target_before_any_deletion() {
    use std::os::unix::fs::symlink;

    let temp = tempdir().expect("tempdir");
    let storage = temp.path().join("storage");
    let session_id = "ses_symlink_escape";
    let part_root = storage.join("part");
    std::fs::create_dir_all(&part_root).expect("create part root");
    let outside = temp.path().join("outside-symlink");
    std::fs::create_dir_all(&outside).expect("create outside dir");
    let sentinel = outside.join("sentinel.txt");
    std::fs::write(&sentinel, "keep").expect("write sentinel");
    symlink(&outside, part_root.join("msg_symlink")).expect("create part symlink");
    let message_dir =
        write_file_session_message(&storage, session_id, "message.json", "msg_symlink");

    let result = delete_session(&storage, &message_dir, session_id);
    assert!(
        result.is_err(),
        "symlink part target was accepted: {result:?}; outside sentinel exists: {}",
        sentinel.exists()
    );
    let error = result.expect_err("checked error");

    assert!(error.contains("outside"));
    assert!(sentinel.exists());
    assert!(message_dir.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn delete_session_rejects_symlink_part_root_before_any_deletion() {
    use std::os::unix::fs::symlink;

    let temp = tempdir().expect("tempdir");
    let storage = temp.path().join("storage");
    let session_id = "ses_part_root_symlink";
    std::fs::create_dir_all(&storage).expect("create storage");
    let outside = temp.path().join("outside-part-root");
    let outside_part = outside.join("msg_external");
    std::fs::create_dir_all(&outside_part).expect("create outside part");
    let sentinel = outside_part.join("sentinel.txt");
    std::fs::write(&sentinel, "keep").expect("write sentinel");
    symlink(&outside, storage.join("part")).expect("create part-root symlink");
    let message_dir =
        write_file_session_message(&storage, session_id, "message.json", "msg_external");

    let result = delete_session(&storage, &message_dir, session_id);
    assert!(
        result.is_err(),
        "symlink part root was accepted: {result:?}; outside sentinel exists: {}",
        sentinel.exists()
    );
    let error = result.expect_err("checked error");

    assert!(error.contains("outside"));
    assert!(sentinel.exists());
    assert!(message_dir.exists());
}

#[test]
fn delete_session_prevalidates_all_message_ids_atomically() {
    let temp = tempdir().expect("tempdir");
    let storage = temp.path().join("storage");
    let session_id = "ses_atomic_validation";
    let good_part = storage.join("part").join("msg_good");
    std::fs::create_dir_all(&good_part).expect("create good part");
    let good_sentinel = good_part.join("sentinel.txt");
    std::fs::write(&good_sentinel, "keep").expect("write good sentinel");
    let outside = temp.path().join("outside-atomic");
    std::fs::create_dir_all(&outside).expect("create outside dir");
    let outside_sentinel = outside.join("sentinel.txt");
    std::fs::write(&outside_sentinel, "keep").expect("write outside sentinel");
    let message_dir = write_file_session_message(&storage, session_id, "00-good.json", "msg_good");
    write_file_session_message(
        &storage,
        session_id,
        "99-malicious.json",
        outside.to_str().expect("utf-8 path"),
    );
    let session_diff = storage
        .join("session_diff")
        .join(format!("{session_id}.json"));
    std::fs::create_dir_all(session_diff.parent().expect("diff parent")).expect("create diff dir");
    std::fs::write(&session_diff, "[]").expect("write session diff");

    let result = delete_session(&storage, &message_dir, session_id);
    assert!(
            result.is_err(),
            "mixed valid/malicious IDs were accepted: {result:?}; good sentinel exists: {}; outside sentinel exists: {}",
            good_sentinel.exists(),
            outside_sentinel.exists()
        );

    assert!(good_sentinel.exists());
    assert!(outside_sentinel.exists());
    assert!(message_dir.exists());
    assert!(session_diff.exists());
}

#[test]
fn load_messages_includes_tool_parts() {
    let temp = tempdir().expect("tempdir");
    let storage = temp.path();
    let session_id = "ses_test";
    let msg_id = "msg_1";

    let msg_dir = storage.join("message").join(session_id);
    let part_dir = storage.join("part").join(msg_id);
    std::fs::create_dir_all(&msg_dir).expect("create msg dir");
    std::fs::create_dir_all(&part_dir).expect("create part dir");

    std::fs::write(
        msg_dir.join(format!("{msg_id}.json")),
        r#"{"id":"msg_1","role":"assistant","time":{"created":"2026-03-06T10:00:00Z"}}"#,
    )
    .expect("write msg");

    std::fs::write(
            part_dir.join("prt_1.json"),
            r#"{"id":"prt_1","type":"tool","tool":"bash","state":{"status":"completed","input":{"command":"ls"},"output":"file.txt"}}"#,
        )
        .expect("write tool part");

    std::fs::write(
        part_dir.join("prt_2.json"),
        r#"{"id":"prt_2","type":"text","text":"Here are the files."}"#,
    )
    .expect("write text part");

    let msgs = load_messages(&msg_dir).expect("load");
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].role, "assistant");
    assert!(msgs[0].content.contains("[Tool: bash]"));
    assert!(msgs[0].content.contains("Here are the files."));
}

#[test]
fn parse_json_session_does_not_follow_unsafe_session_or_message_ids() {
    let temp = tempdir().expect("tempdir");
    let storage = temp.path().join("storage");
    let session_dir = storage.join("session").join("project");
    std::fs::create_dir_all(&session_dir).expect("create session dir");

    let outside_messages = temp.path().join("outside-messages");
    let outside_parts = temp.path().join("outside-parts");
    std::fs::create_dir_all(&outside_messages).expect("create outside messages");
    std::fs::create_dir_all(&outside_parts).expect("create outside parts");
    std::fs::write(
        outside_messages.join("message.json"),
        serde_json::json!({
            "id": outside_parts.to_str().expect("utf-8 path"),
            "role": "user",
            "time": { "created": 1 }
        })
        .to_string(),
    )
    .expect("write outside message");
    std::fs::write(
        outside_parts.join("part.json"),
        r#"{"type":"text","text":"must-not-leak"}"#,
    )
    .expect("write outside part");

    let session_path = session_dir.join("unsafe.json");
    std::fs::write(
        &session_path,
        serde_json::json!({
            "id": outside_messages.to_str().expect("utf-8 path"),
            "time": { "created": 1 }
        })
        .to_string(),
    )
    .expect("write session");

    let meta = parse_session(&storage, &session_path).expect("parse session metadata");
    assert_eq!(meta.source_path, None);
    assert_eq!(meta.summary, None);
    assert_eq!(meta.resume_command, None);
}

#[test]
fn load_messages_rejects_unsafe_message_id_before_reading_parts() {
    let temp = tempdir().expect("tempdir");
    let storage = temp.path().join("storage");
    let message_dir = storage.join("message").join("ses_safe");
    let outside_parts = temp.path().join("outside-parts");
    std::fs::create_dir_all(&message_dir).expect("create message dir");
    std::fs::create_dir_all(&outside_parts).expect("create outside parts");
    std::fs::write(
        message_dir.join("message.json"),
        serde_json::json!({
            "id": outside_parts.to_str().expect("utf-8 path"),
            "role": "user"
        })
        .to_string(),
    )
    .expect("write message");
    std::fs::write(
        outside_parts.join("part.json"),
        r#"{"type":"text","text":"must-not-leak"}"#,
    )
    .expect("write outside part");

    let error = load_messages(&message_dir).expect_err("unsafe message id must fail closed");
    assert!(error.contains("message ID"));
    assert!(!error.contains("must-not-leak"));
}

#[cfg(target_os = "macos")]
#[test]
fn load_messages_rejects_symlink_part_directory() {
    use std::os::unix::fs::symlink;

    let temp = tempdir().expect("tempdir");
    let storage = temp.path().join("storage");
    let message_dir = storage.join("message").join("ses_safe");
    let part_root = storage.join("part");
    let outside_parts = temp.path().join("outside-parts");
    std::fs::create_dir_all(&message_dir).expect("create message dir");
    std::fs::create_dir_all(&part_root).expect("create part root");
    std::fs::create_dir_all(&outside_parts).expect("create outside parts");
    std::fs::write(
        message_dir.join("message.json"),
        r#"{"id":"msg_safe","role":"user"}"#,
    )
    .expect("write message");
    std::fs::write(
        outside_parts.join("part.json"),
        r#"{"type":"text","text":"must-not-leak"}"#,
    )
    .expect("write outside part");
    symlink(&outside_parts, part_root.join("msg_safe")).expect("create part symlink");

    let error = load_messages(&message_dir).expect_err("symlink part directory must fail closed");
    assert!(error.contains("outside"));
    assert!(!error.contains("must-not-leak"));
}

#[test]
fn parse_sqlite_source_accepts_valid_references() {
    let parsed = parse_sqlite_source("sqlite:/tmp/opencode.db:ses_123").expect("valid source");

    assert_eq!(parsed.0, PathBuf::from("/tmp/opencode.db"));
    assert_eq!(parsed.1, "ses_123");
}

#[test]
fn parse_sqlite_source_rejects_invalid_references() {
    assert!(parse_sqlite_source("/tmp/opencode.db:ses_123").is_none());
    assert!(parse_sqlite_source("sqlite:/tmp/opencode.db:msg_123").is_none());
    assert!(parse_sqlite_source("sqlite:/tmp/opencode.db").is_none());
}

#[test]
fn scan_sessions_sqlite_reads_temp_database() {
    let temp = tempdir().expect("tempdir");
    let base_dir = temp.path().join("opencode");
    std::fs::create_dir_all(&base_dir).expect("create base dir");
    let db_path = base_dir.join("opencode.db");
    let conn = Connection::open(&db_path).expect("open sqlite db");
    create_sqlite_schema(&conn);

    conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_1", "", "/tmp/project-a", 1_771_061_953_033_i64, 1_771_061_954_033_i64),
        )
        .expect("insert session 1");
    conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_2", "Named Session", "/tmp/project-b", 1_771_061_950_000_i64, 1_771_061_955_000_i64),
        )
        .expect("insert session 2");
    drop(conn);

    let sessions = scan_sessions_sqlite_at(&db_path);

    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].session_id, "ses_2");
    assert_eq!(sessions[0].title.as_deref(), Some("Named Session"));
    assert_eq!(sessions[1].session_id, "ses_1");
    assert_eq!(sessions[1].title.as_deref(), Some("project-a"));
    assert_eq!(sessions[1].project_dir.as_deref(), Some("/tmp/project-a"));
    let expected_source = format!("sqlite:{}:ses_1", db_path.display());
    assert_eq!(
        sessions[1].source_path.as_deref(),
        Some(expected_source.as_str())
    );
    assert_eq!(
        sessions[1].resume_command.as_deref(),
        Some("opencode -s ses_1")
    );
}

#[test]
fn scan_sessions_sqlite_suppresses_unsafe_resume_commands() {
    let temp = tempdir().expect("tempdir");
    let base_dir = temp.path().join("opencode");
    std::fs::create_dir_all(&base_dir).expect("create base dir");
    let db_path = base_dir.join("opencode.db");
    let conn = Connection::open(&db_path).expect("open sqlite db");
    create_sqlite_schema(&conn);
    for (index, session_id) in [
        "x; /usr/bin/touch /tmp/fyagent-opencode-sqlite-injection #",
        "session & calc.exe & rem",
        "--dangerously-bypass-approvals-and-sandbox",
    ]
    .into_iter()
    .enumerate()
    {
        conn.execute(
                "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
                (session_id, "Hostile ID", "/tmp/project", 1000_i64, 3000_i64 + index as i64),
            )
            .expect("insert session");
    }
    drop(conn);

    let sessions = scan_sessions_sqlite_at(&db_path);

    assert_eq!(sessions.len(), 3);
    assert!(sessions
        .iter()
        .all(|session| session.resume_command.is_none()));
}

#[test]
fn parse_json_session_preserves_plain_and_suppresses_unsafe_resume_commands() {
    let temp = tempdir().expect("tempdir");
    let storage = temp.path();

    let plain_path = storage.join("plain.json");
    std::fs::write(
        &plain_path,
        serde_json::json!({ "id": "ses_plain-1", "title": "Plain" }).to_string(),
    )
    .expect("write plain session");
    let plain = parse_session(storage, &plain_path).expect("parse plain session");
    assert_eq!(
        plain.resume_command.as_deref(),
        Some("opencode -s ses_plain-1")
    );

    for (index, session_id) in [
        "line-one\n\"line-two\"",
        "session & calc.exe & rem",
        "--dangerously-bypass-approvals-and-sandbox",
    ]
    .into_iter()
    .enumerate()
    {
        let hostile_path = storage.join(format!("hostile-{index}.json"));
        std::fs::write(
            &hostile_path,
            serde_json::json!({ "id": session_id, "title": "Hostile" }).to_string(),
        )
        .expect("write hostile session");
        let hostile = parse_session(storage, &hostile_path).expect("parse hostile session");
        assert_eq!(hostile.resume_command, None, "unsafe id: {session_id}");
    }
}

#[test]
#[serial_test::serial]
fn load_messages_sqlite_reads_messages_and_parts() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join("opencode.db");
    let conn = Connection::open(&db_path).expect("open sqlite db");
    create_sqlite_schema(&conn);

    conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_1", "Session", "/tmp/project-a", 1000_i64, 3000_i64),
        )
        .expect("insert session");
    conn.execute(
        "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
        ("msg_1", "ses_1", 1000_i64, r#"{"role":"user"}"#),
    )
    .expect("insert message 1");
    conn.execute(
        "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
        ("msg_2", "ses_1", 2000_i64, r#"{"role":"assistant"}"#),
    )
    .expect("insert message 2");
    conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("prt_1", "ses_1", "msg_1", 1000_i64, r#"{"type":"text","text":"Hello"}"#),
        )
        .expect("insert part 1");
    conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                "prt_2",
                "ses_1",
                "msg_2",
                2000_i64,
                r#"{"type":"tool","tool":"bash"}"#,
            ),
        )
        .expect("insert part 2");
    conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                "prt_3",
                "ses_1",
                "msg_2",
                2001_i64,
                r#"{"type":"text","text":"Done"}"#,
            ),
        )
        .expect("insert part 3");
    drop(conn);

    let source = format!("sqlite:{}:ses_1", db_path.display());
    let messages = load_messages_sqlite(&source).expect("load sqlite messages");

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].content, "Hello");
    assert_eq!(messages[0].ts, Some(1000));
    assert_eq!(messages[1].role, "assistant");
    assert_eq!(messages[1].content, "[Tool: bash]\n\nDone");
    assert_eq!(messages[1].blocks.len(), 3);
    assert_eq!(messages[1].ts, Some(2000));
}

#[test]
#[serial_test::serial]
fn delete_session_sqlite_removes_session() {
    let temp = tempdir().expect("tempdir");
    let base_dir = temp.path().join("opencode");
    std::fs::create_dir_all(&base_dir).expect("create base dir");
    let db_path = base_dir.join("opencode.db");
    let conn = Connection::open(&db_path).expect("open sqlite db");
    create_sqlite_schema(&conn);

    conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_1", "Session", "/tmp/project-a", 1000_i64, 3000_i64),
        )
        .expect("insert session");
    conn.execute(
        "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
        ("msg_1", "ses_1", 1000_i64, r#"{"role":"user"}"#),
    )
    .expect("insert message");
    conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("prt_1", "ses_1", "msg_1", 1000_i64, r#"{"type":"text","text":"Hello"}"#),
        )
        .expect("insert part");
    drop(conn);

    let source = format!("sqlite:{}:ses_1", db_path.display());
    let deleted =
        delete_session_sqlite_at("ses_1", &source, &db_path).expect("delete sqlite session");
    assert!(deleted);

    let conn = Connection::open(&db_path).expect("re-open sqlite db");
    let remaining_sessions: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM session WHERE id = 'ses_1'",
            [],
            |row| row.get(0),
        )
        .expect("count sessions");
    let remaining_messages: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM message WHERE session_id = 'ses_1'",
            [],
            |row| row.get(0),
        )
        .expect("count messages");
    let remaining_parts: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM part WHERE session_id = 'ses_1'",
            [],
            |row| row.get(0),
        )
        .expect("count parts");

    assert_eq!(remaining_sessions, 0);
    assert_eq!(remaining_messages, 0);
    assert_eq!(remaining_parts, 0);
}

#[test]
#[serial_test::serial]
fn delete_session_sqlite_rejects_foreign_db_path() {
    let temp = tempdir().expect("tempdir");
    let expected_base_dir = temp.path().join("opencode");
    std::fs::create_dir_all(&expected_base_dir).expect("create expected base dir");
    let expected_db_path = expected_base_dir.join("opencode.db");
    Connection::open(&expected_db_path).expect("create expected sqlite db");

    let db_path = temp.path().join("foreign.db");
    let conn = Connection::open(&db_path).expect("open sqlite db");
    create_sqlite_schema(&conn);
    conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_1", "Session", "/tmp/project", 1000_i64, 3000_i64),
        )
        .expect("insert session");
    drop(conn);

    let source = format!("sqlite:{}:ses_1", db_path.display());
    let err = delete_session_sqlite_at("ses_1", &source, &expected_db_path)
        .expect_err("should reject foreign db");
    assert!(err.contains("expected OpenCode database"));
}

#[test]
fn scan_sessions_sqlite_v2_reads_temp_database() {
    let temp = tempdir().expect("tempdir");

    let base_dir = temp.path().join("opencode");
    std::fs::create_dir_all(&base_dir).expect("create base dir");
    let db_path = base_dir.join("opencode.db");
    let conn = Connection::open(&db_path).expect("open sqlite db");
    // V1 tables also exist (empty) after migration
    create_sqlite_schema(&conn);
    create_sqlite_schema_v2(&conn);

    conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v2_1", Option::<&str>::None, "/tmp/project-v2-a", 1_000_i64, 2_000_i64),
        )
        .expect("insert v2 session 1");
    conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v2_2", "V2 Named Session", "/tmp/project-v2-b", 1_500_i64, 2_500_i64),
        )
        .expect("insert v2 session 2");
    // Message in ses_v2_1 has a newer time_updated (3_000) so ses_v2_1 should sort first
    conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_v2_1", "ses_v2_1", "user", 1_i64, r#"{"text":"hi"}"#, 1_100_i64, 3_000_i64),
        )
        .expect("insert v2 message");
    drop(conn);

    let sessions = scan_sessions_sqlite_at(&db_path);

    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].session_id, "ses_v2_1");
    assert_eq!(sessions[0].title.as_deref(), Some("project-v2-a"));
    assert_eq!(sessions[0].last_active_at, Some(3_000));
    assert_eq!(sessions[1].session_id, "ses_v2_2");
    assert_eq!(sessions[1].title.as_deref(), Some("V2 Named Session"));
    assert_eq!(sessions[1].last_active_at, Some(2_500));
}

#[test]
#[serial_test::serial]
fn load_messages_sqlite_v2_reads_messages() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join("opencode.db");
    let conn = Connection::open(&db_path).expect("open sqlite db");
    create_sqlite_schema_v2(&conn);

    conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v2_1", "Session V2", "/tmp/project-a", 1000_i64, 3000_i64),
        )
        .expect("insert session_v2");
    conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_1", "ses_v2_1", "user", 1_i64, r#"{"text":"Hello V2"}"#, 1000_i64, 1000_i64),
        )
        .expect("insert user message");
    conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            (
                "msg_2",
                "ses_v2_1",
                "assistant",
                2_i64,
                r#"{"content":[{"type":"reasoning","text":"thinking"},{"type":"tool","name":"shell","id":"call_1"},{"type":"text","text":"All done in V2"}]}"#,
                2000_i64,
                2500_i64,
            ),
        )
        .expect("insert assistant message");
    conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_3", "ses_v2_1", "compaction", 3_i64, r#"{"status":"completed"}"#, 2600_i64, 2600_i64),
        )
        .expect("insert compaction message");
    drop(conn);

    let source = format!("sqlite:{}:ses_v2_1", db_path.display());
    let messages = load_messages_sqlite(&source).expect("load v2 sqlite messages");

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].content, "Hello V2");
    assert_eq!(messages[0].ts, Some(1000));
    assert_eq!(messages[1].role, "assistant");
    assert_eq!(messages[1].content, "[Tool: shell] shell\n\nAll done in V2");
    assert!(matches!(
        messages[1].blocks.first(),
        Some(crate::session_manager::model::SessionBlock::Thinking { text, .. })
            if text == "thinking"
    ));
    assert_eq!(messages[1].ts, Some(2000));
}
