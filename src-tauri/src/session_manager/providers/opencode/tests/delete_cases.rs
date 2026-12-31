#![cfg(test)]
use super::*;

#[test]
fn sqlite_v2_reads_ordered_part_rows_and_inline_tail() {
    use crate::session_manager::content::{resolve_content_ref, SourceLocation, ValidatedSource};
    use crate::session_manager::model::{SessionBlock, ToolStatus};
    use serde_json::json;

    let temp = tempdir().unwrap();
    let db = temp.path().join("opencode.db");
    let conn = Connection::open(&db).unwrap();
    create_sqlite_schema_v2(&conn);
    conn.execute_batch(r#"
            CREATE TABLE session_part (
                message_id TEXT NOT NULL REFERENCES session_message(id),
                session_id TEXT NOT NULL REFERENCES session_v2(id),
                ordinal INTEGER NOT NULL, type TEXT NOT NULL, call_id TEXT,
                time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL,
                PRIMARY KEY (message_id, ordinal)
            );
            INSERT INTO session_v2 VALUES ('ses_fixture', '', '/project', 1000, 3000);
            INSERT INTO session_message VALUES
                ('msg_reply', 'ses_fixture', 'assistant', 2,
                 '{"content":[{"type":"text","text":"Answer"},{"type":"text","text":"Inline tail"}]}', 1000, 3000),
                ('msg_question', 'ses_fixture', 'user', 1, '{"text":"Question?"}', 2000, 2000),
                ('msg_rows_only', 'ses_fixture', 'assistant', 3, '{"content":[]}', 3000, 3000);
            INSERT INTO session_part VALUES
                ('msg_reply', 'ses_fixture', 2, 'text', NULL, 1000, 1000, '{"type":"text","text":"Answer"}'),
                ('msg_rows_only', 'ses_fixture', 0, 'text', NULL, 3000, 3000, '{"text":"Rows only"}');
        "#).unwrap();
    let thought = "long thought ".repeat(80);
    let output = "tool output ".repeat(160);
    let tool = json!({"name":"shell","state":{"status":"completed","input":{},
            "content":[{"type":"text","text":"Header"},{"type":"text","text":output}]}});
    conn.execute("INSERT INTO session_part VALUES ('msg_reply', 'ses_fixture', 1, 'tool', 'call_1', 1000, 1000, ?1)", [tool.to_string()]).unwrap();
    conn.execute("INSERT INTO session_part VALUES ('msg_reply', 'ses_fixture', 0, 'reasoning', NULL, 3000, 3000, ?1)", [json!({"type":"reasoning","text":thought}).to_string()]).unwrap();
    drop(conn);

    let source = ValidatedSource {
        provider_id: "opencode".into(),
        raw: format!("sqlite:{}:ses_fixture", db.display()),
        location: SourceLocation::Sqlite {
            db,
            session_id: "ses_fixture".into(),
        },
    };
    let messages = load_messages_sqlite(&source.raw).unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(
        (messages[0].role.as_str(), messages[0].content.as_str()),
        ("user", "Question?")
    );
    assert_eq!(
        (messages[2].role.as_str(), messages[2].content.as_str()),
        ("assistant", "Rows only")
    );
    assert_eq!(messages[1].role, "assistant");
    let [SessionBlock::Thinking {
        full: Some(thought_ref),
        ..
    }, SessionBlock::ToolCall { id, .. }, SessionBlock::ToolResult {
        call_id,
        status: ToolStatus::Success,
        full: Some(tool_ref),
        ..
    }, SessionBlock::Text { text: answer, .. }, SessionBlock::Text { text: tail, .. }] =
        messages[1].blocks.as_slice()
    else {
        panic!("unexpected assistant blocks: {:?}", messages[1].blocks);
    };
    assert_eq!((id.as_str(), call_id.as_str()), ("call_1", "call_1"));
    assert_eq!((answer.as_str(), tail.as_str()), ("Answer", "Inline tail"));
    assert_eq!(resolve_content_ref(&source, thought_ref).unwrap(), thought);
    assert_eq!(
        resolve_content_ref(&source, tool_ref).unwrap(),
        format!("Header\n{output}")
    );
}

#[test]
fn delete_session_sqlite_v2_removes_only_its_parts_before_messages() {
    let temp = tempdir().unwrap();
    let db_path = temp.path().join("opencode.db");
    let conn = Connection::open(&db_path).unwrap();
    create_sqlite_schema_v2(&conn);
    conn.execute_batch(
            "CREATE TABLE session_part (
                message_id TEXT REFERENCES session_message(id) ON DELETE RESTRICT,
                session_id TEXT REFERENCES session_v2(id)
             );
             INSERT INTO session_v2 VALUES ('ses_a', NULL, '.', 1, 1), ('ses_b', NULL, '.', 2, 2);
             INSERT INTO session_message VALUES
                ('msg_a', 'ses_a', 'user', 1, '{}', 1, 1), ('msg_b', 'ses_b', 'user', 1, '{}', 2, 2);
             INSERT INTO session_part VALUES ('msg_a', 'ses_a'), ('msg_b', 'ses_b');",
        )
        .unwrap();
    let source = format!("sqlite:{}:ses_a", db_path.display());
    assert!(delete_session_sqlite_at("ses_a", &source, &db_path).unwrap());
    for (table, column) in [
        ("session_v2", "id"),
        ("session_message", "session_id"),
        ("session_part", "session_id"),
    ] {
        let remaining: String = conn
            .query_row(
                &format!("SELECT group_concat({column}) FROM {table}"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, "ses_b", "{table}");
    }
}

#[test]
fn delete_session_sqlite_v2_removes_session() {
    let temp = tempdir().expect("tempdir");

    let base_dir = temp.path().join("opencode");
    std::fs::create_dir_all(&base_dir).expect("create base dir");
    let db_path = base_dir.join("opencode.db");
    let conn = Connection::open(&db_path).expect("open sqlite db");
    create_sqlite_schema_v2(&conn);

    conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v2_1", "Session V2", "/tmp/project-a", 1000_i64, 3000_i64),
        )
        .expect("insert session_v2");
    conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_1", "ses_v2_1", "user", 1_i64, r#"{"text":"Hello"}"#, 1000_i64, 1000_i64),
        )
        .expect("insert message");
    drop(conn);

    let source = format!("sqlite:{}:ses_v2_1", db_path.display());
    let deleted =
        delete_session_sqlite_at("ses_v2_1", &source, &db_path).expect("delete v2 sqlite session");
    assert!(deleted);

    let conn = Connection::open(&db_path).expect("re-open sqlite db");
    let remaining_sessions: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM session_v2 WHERE id = 'ses_v2_1'",
            [],
            |row| row.get(0),
        )
        .expect("count v2 sessions");
    let remaining_messages: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM session_message WHERE session_id = 'ses_v2_1'",
            [],
            |row| row.get(0),
        )
        .expect("count v2 messages");

    assert_eq!(remaining_sessions, 0);
    assert_eq!(remaining_messages, 0);
}

#[test]
#[serial_test::serial]
fn load_messages_sqlite_v2_orders_by_seq_instead_of_time_created() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join("opencode.db");
    let conn = Connection::open(&db_path).expect("open sqlite db");
    create_sqlite_schema_v2(&conn);

    conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v2_seq", "Seq Order Test", "/tmp/project-a", 1000_i64, 5000_i64),
        )
        .expect("insert session_v2");

    // seq 1: initial user prompt at t=1000
    conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_1", "ses_v2_seq", "user", 1_i64, r#"{"text":"First question"}"#, 1000_i64, 1000_i64),
        )
        .expect("insert msg_1");

    // seq 2: assistant reply that was retried later, so time_created was rewritten to 5000
    conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_2", "ses_v2_seq", "assistant", 2_i64, r#"{"content":[{"type":"text","text":"Retried first answer"}]}"#, 5000_i64, 5000_i64),
        )
        .expect("insert msg_2");

    // seq 3: second user prompt at t=3000 (earlier than msg_2's rewritten time_created)
    conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_3", "ses_v2_seq", "user", 3_i64, r#"{"text":"Follow-up question"}"#, 3000_i64, 3000_i64),
        )
        .expect("insert msg_3");
    drop(conn);

    let source = format!("sqlite:{}:ses_v2_seq", db_path.display());
    let messages = load_messages_sqlite(&source).expect("load v2 sqlite messages");

    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].content, "First question");
    assert_eq!(messages[1].role, "assistant");
    assert_eq!(messages[1].content, "Retried first answer");
    assert_eq!(messages[2].role, "user");
    assert_eq!(messages[2].content, "Follow-up question");
}

#[test]
fn mixed_v1_v2_database_scans_loads_and_deletes_post_migration_v1_sessions() {
    let temp = tempdir().expect("tempdir");

    let base_dir = temp.path().join("opencode");
    std::fs::create_dir_all(&base_dir).expect("create base dir");
    let db_path = base_dir.join("opencode.db");
    let conn = Connection::open(&db_path).expect("open sqlite db");
    create_sqlite_schema(&conn);
    create_sqlite_schema_v2(&conn);

    conn.execute_batch(
        "CREATE TABLE kv (
                key TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );",
    )
    .expect("create kv table");

    // Migration marker at t = 2000
    conn.execute(
        "INSERT INTO kv (key, value, time_created, time_updated) VALUES (?1, ?2, ?3, ?4)",
        (
            "migration.v1-v2",
            r#"{"phase":"completed"}"#,
            1900_i64,
            2000_i64,
        ),
    )
    .expect("insert migration marker");

    // 1. Pre-migration V1 session not in session_v2 (e.g. deleted in 2.x) -> should NOT be listed
    conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v1_deleted_in_v2", "Old Deleted", "/tmp/old", 1000_i64, 1500_i64),
        )
        .expect("insert old v1 session");

    // 2. Migrated session present in both V1 and V2 -> should appear once (from V2)
    conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_migrated", "Migrated Session", "/tmp/migrated", 1200_i64, 1800_i64),
        )
        .expect("insert migrated v1 row");
    conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_migrated", "Migrated Session", "/tmp/migrated", 1200_i64, 2500_i64),
        )
        .expect("insert migrated v2 row");
    conn.execute(
            "INSERT INTO session_message (id, session_id, type, seq, data, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("msg_v2_mig", "ses_migrated", "user", 1_i64, r#"{"text":"From V2 table"}"#, 1200_i64, 2500_i64),
        )
        .expect("insert v2 message");

    // 3. Post-migration V1 session (created when user switched back to 1.x after trying 2.x) -> SHOULD be listed
    conn.execute(
            "INSERT INTO session (id, title, directory, time_created, time_updated) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("ses_v1_post", "Post Migration 1.x", "/tmp/v1-post", 2800_i64, 3000_i64),
        )
        .expect("insert post-migration v1 session");
    conn.execute(
        "INSERT INTO message (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
        ("msg_v1_post", "ses_v1_post", 2800_i64, r#"{"role":"user"}"#),
    )
    .expect("insert v1 message");
    conn.execute(
            "INSERT INTO part (id, session_id, message_id, time_created, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            ("prt_v1_post", "ses_v1_post", "msg_v1_post", 2800_i64, r#"{"type":"text","text":"Hello from 1.x after migration"}"#),
        )
        .expect("insert v1 part");
    drop(conn);

    let sessions = scan_sessions_sqlite_at(&db_path);
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].session_id, "ses_v1_post");
    assert_eq!(sessions[0].title.as_deref(), Some("Post Migration 1.x"));
    assert_eq!(sessions[0].last_active_at, Some(3000));
    assert_eq!(sessions[1].session_id, "ses_migrated");
    assert_eq!(sessions[1].last_active_at, Some(2500));

    // Load messages for the post-migration V1 session (should read from V1 message/part tables)
    let v1_source = format!("sqlite:{}:ses_v1_post", db_path.display());
    let v1_msgs = load_messages_sqlite(&v1_source).expect("load post-migration v1 messages");
    assert_eq!(v1_msgs.len(), 1);
    assert_eq!(v1_msgs[0].role, "user");
    assert_eq!(v1_msgs[0].content, "Hello from 1.x after migration");

    // Load messages for the V2 session (should read from V2 session_message table)
    let v2_source = format!("sqlite:{}:ses_migrated", db_path.display());
    let v2_msgs = load_messages_sqlite(&v2_source).expect("load v2 messages");
    assert_eq!(v2_msgs.len(), 1);
    assert_eq!(v2_msgs[0].content, "From V2 table");

    // Delete the post-migration V1 session
    assert!(delete_session_sqlite_at("ses_v1_post", &v1_source, &db_path).expect("delete v1_post"));
    // Delete the migrated session (should clean up both session_v2 and legacy session)
    assert!(
        delete_session_sqlite_at("ses_migrated", &v2_source, &db_path).expect("delete migrated")
    );

    let conn = Connection::open(&db_path).expect("re-open sqlite db");
    let remaining_v2: i64 = conn
        .query_row("SELECT COUNT(*) FROM session_v2", [], |row| row.get(0))
        .expect("count v2");
    let remaining_v1_active: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM session WHERE id IN ('ses_v1_post', 'ses_migrated')",
            [],
            |row| row.get(0),
        )
        .expect("count v1");
    assert_eq!(remaining_v2, 0);
    assert_eq!(remaining_v1_active, 0);
}
