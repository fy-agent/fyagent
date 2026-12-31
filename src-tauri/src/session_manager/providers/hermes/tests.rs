#![cfg(test)]
use super::*;
use crate::session_manager::model::ToolKind;
use std::fs::File;
use std::io::Write;
use tempfile::tempdir;

#[test]
fn parse_sqlite_source_valid() {
    let (path, id) = parse_sqlite_source("sqlite:/Users/tester/.hermes/state.db#session-123")
        .expect("should parse");
    assert_eq!(path, PathBuf::from("/Users/tester/.hermes/state.db"));
    assert_eq!(id, "session-123");
}

#[test]
fn parse_sqlite_source_invalid() {
    assert!(parse_sqlite_source("not-sqlite").is_none());
    assert!(parse_sqlite_source("sqlite:").is_none());
    assert!(parse_sqlite_source("sqlite:/path#").is_none());
}

#[test]
fn parse_jsonl_session_extracts_metadata() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("test-session.jsonl");
    let mut f = File::create(&path).expect("create");
    writeln!(
        f,
        r#"{{"type":"session","id":"s1","title":"My Session","cwd":"/Users/tester/project"}}"#
    )
    .unwrap();
    writeln!(f, r#"{{"type":"message","message":{{"role":"user","content":"Hello world"}},"timestamp":"2026-01-01T00:00:00Z"}}"#).unwrap();
    writeln!(f, r#"{{"type":"message","message":{{"role":"assistant","content":"Hi there"}},"timestamp":"2026-01-01T00:01:00Z"}}"#).unwrap();
    f.flush().unwrap();

    let meta = parse_jsonl_session(&path).expect("should parse");
    assert_eq!(meta.session_id, "s1");
    assert_eq!(meta.title.as_deref(), Some("My Session"));
    assert_eq!(meta.project_dir.as_deref(), Some("/Users/tester/project"));
    assert!(meta.created_at.is_some());
    assert!(meta.last_active_at.is_some());
}

/// JSONL 行和 SQLite 行并排显示：摘要同样取最后一条 user/assistant，首条只做标题回退。
#[test]
fn parse_jsonl_session_summary_is_the_last_message() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("s2.jsonl");
    let mut f = File::create(&path).expect("create");
    writeln!(f, r#"{{"type":"session","id":"s2"}}"#).unwrap();
    writeln!(f, r#"{{"type":"message","message":{{"role":"user","content":"first question"}},"timestamp":"2026-01-01T00:00:00Z"}}"#).unwrap();
    writeln!(f, r#"{{"type":"message","message":{{"role":"assistant","content":"first answer"}},"timestamp":"2026-01-01T00:01:00Z"}}"#).unwrap();
    writeln!(f, r#"{{"type":"message","message":{{"role":"user","content":"second question"}},"timestamp":"2026-01-01T00:02:00Z"}}"#).unwrap();
    writeln!(f, r#"{{"type":"message","message":{{"role":"assistant","content":"last answer"}},"timestamp":"2026-01-01T00:03:00Z"}}"#).unwrap();
    writeln!(f, r#"{{"type":"message","message":{{"role":"tool","content":"ignored"}},"timestamp":"2026-01-01T00:04:00Z"}}"#).unwrap();
    f.flush().unwrap();

    let meta = parse_jsonl_session(&path).expect("should parse");
    assert_eq!(meta.title.as_deref(), Some("first question"));
    assert_eq!(meta.summary.as_deref(), Some("last answer"));
}

#[test]
fn parse_jsonl_session_fallback_to_filename() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("my-session.jsonl");
    let mut f = File::create(&path).expect("create");
    writeln!(f, r#"{{"role":"user","content":"Hello","ts":1700000000}}"#).unwrap();
    f.flush().unwrap();

    let meta = parse_jsonl_session(&path).expect("should parse");
    assert_eq!(meta.session_id, "my-session");
    assert!(meta.title.is_some()); // Falls back to first user message
}

#[test]
fn load_messages_flat_format() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("session.jsonl");
    let mut f = File::create(&path).expect("create");
    writeln!(
        f,
        r#"{{"role":"user","content":"What is Rust?","ts":1700000000}}"#
    )
    .unwrap();
    writeln!(
        f,
        r#"{{"role":"assistant","content":"A systems programming language.","ts":1700000001}}"#
    )
    .unwrap();
    f.flush().unwrap();

    let msgs = load_messages(&path).expect("should load");
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, "user");
    assert_eq!(msgs[1].role, "assistant");
}

#[test]
fn load_messages_nested_format() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("session.jsonl");
    let mut f = File::create(&path).expect("create");
    writeln!(f, r#"{{"type":"session","id":"s1"}}"#).unwrap();
    writeln!(f, r#"{{"type":"message","message":{{"role":"user","content":"Hello"}},"timestamp":"2026-01-01T00:00:00Z"}}"#).unwrap();
    writeln!(f, r#"{{"type":"message","message":{{"role":"assistant","content":"Hi"}},"timestamp":"2026-01-01T00:01:00Z"}}"#).unwrap();
    f.flush().unwrap();

    let msgs = load_messages(&path).expect("should load");
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, "user");
    assert!(msgs[0].ts.is_some());
}

#[test]
fn delete_session_removes_file() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("session.jsonl");
    File::create(&path).expect("create");
    assert!(path.exists());

    delete_session(dir.path(), &path, "session").expect("should delete");
    assert!(!path.exists());
}

// ── SQLite (state.db) ───────────────────────────────────────────

/// A `state.db` with the columns of Hermes' schema these readers touch.
fn hermes_db(dir: &Path) -> (PathBuf, Connection) {
    let path = dir.join("state.db");
    let conn = Connection::open(&path).expect("open db");
    conn.execute_batch(
        "CREATE TABLE sessions (
                 id TEXT PRIMARY KEY, cwd TEXT, title TEXT,
                 started_at REAL NOT NULL, ended_at REAL, last_activity_at REAL);
             CREATE TABLE messages (
                 id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL,
                 role TEXT NOT NULL, content TEXT, tool_call_id TEXT, tool_calls TEXT,
                 tool_name TEXT, timestamp REAL NOT NULL,
                 active INTEGER NOT NULL DEFAULT 1, compacted INTEGER NOT NULL DEFAULT 0,
                 display_metadata TEXT);",
    )
    .expect("create schema");
    (path, conn)
}

fn insert_message(conn: &Connection, session: &str, role: &str, content: &str, ts: f64) {
    conn.execute(
        "INSERT INTO messages (session_id, role, content, timestamp) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![session, role, content, ts],
    )
    .expect("insert message");
}

fn contents(conn: &Connection, session: &str) -> Vec<String> {
    load_messages_from_conn(conn, session)
        .expect("load messages")
        .into_iter()
        .map(|m| m.content)
        .collect()
}

#[test]
fn load_messages_sqlite_reads_timestamp_in_insertion_order() {
    let dir = tempdir().expect("tempdir");
    let (path, conn) = hermes_db(dir.path());
    // Clock went backwards between the two rows: id order still wins.
    insert_message(&conn, "s1", "user", "question", 1000.5);
    insert_message(&conn, "s1", "assistant", "answer", 999.0);
    drop(conn);

    let msgs =
        load_messages_sqlite(&format!("sqlite:{}#s1", path.display())).expect("load from source");
    assert_eq!(msgs.len(), 2);
    assert_eq!(
        (msgs[0].role.as_str(), msgs[0].content.as_str()),
        ("user", "question")
    );
    assert_eq!(msgs[0].ts, Some(1_000_500));
    assert_eq!(msgs[1].content, "answer");
}

#[test]
fn load_messages_sqlite_renders_tool_calls() {
    let dir = tempdir().expect("tempdir");
    let (_path, conn) = hermes_db(dir.path());
    conn.execute(
        "INSERT INTO messages (session_id, role, content, tool_calls, timestamp)
             VALUES ('s1', 'assistant', 'let me check', ?1, 1.0)",
        [r#"[{"id":"c1","type":"function","function":{"name":"terminal","arguments":"{}"}}]"#],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (session_id, role, content, tool_call_id, timestamp)
             VALUES ('s1', 'tool', 'file1.txt', 'c1', 2.0)",
        [],
    )
    .unwrap();

    // 正文与工具调用合在同一条助手消息里
    assert_eq!(
        contents(&conn, "s1"),
        vec!["let me check\n\n[Tool: terminal]", "file1.txt"]
    );
}

#[test]
fn load_messages_sqlite_keeps_compacted_history_and_hides_rewound_rows() {
    let dir = tempdir().expect("tempdir");
    let (_path, conn) = hermes_db(dir.path());
    insert_message(&conn, "s1", "user", "first question", 1.0);
    insert_message(&conn, "s1", "assistant", "first answer", 2.0);
    insert_message(&conn, "s1", "user", "second question", 3.0);
    insert_message(&conn, "s1", "assistant", "second answer", 4.0);
    // Compression: the carried tail is archived rewind-style, the rest is
    // compaction-archived, then protected head + summary + tail are
    // re-inserted with their original timestamps.
    conn.execute_batch(
        "UPDATE messages SET active = 0, compacted = 0 WHERE id IN (3, 4);
             UPDATE messages SET active = 0, compacted = 1 WHERE id IN (1, 2);",
    )
    .unwrap();
    insert_message(&conn, "s1", "user", "first question", 1.0);
    insert_message(
        &conn,
        "s1",
        "assistant",
        "[CONTEXT COMPACTION] summary",
        10.0,
    );
    insert_message(&conn, "s1", "user", "second question", 3.0);
    insert_message(&conn, "s1", "assistant", "second answer", 4.0);
    // A regenerated-away reply, then the live one.
    insert_message(&conn, "s1", "assistant", "discarded reply", 11.0);
    conn.execute("UPDATE messages SET active = 0 WHERE id = 9", [])
        .unwrap();
    insert_message(&conn, "s1", "assistant", "kept reply", 12.0);

    assert_eq!(
        contents(&conn, "s1"),
        vec![
            "first question",
            "first answer",
            "[CONTEXT COMPACTION] summary",
            "second question",
            "second answer",
            "kept reply",
        ]
    );
}

#[test]
fn load_messages_sqlite_skips_model_only_rows() {
    let dir = tempdir().expect("tempdir");
    let (_path, conn) = hermes_db(dir.path());
    insert_message(&conn, "s1", "user", "part one", 1.0);
    insert_message(&conn, "s1", "user", "part two", 2.0);
    conn.execute(
        "INSERT INTO messages (session_id, role, content, timestamp, display_metadata)
             VALUES ('s1', 'user', 'part one\npart two', 3.0, ?1)",
        // Pre-guard rows are double-encoded.
        [r#""{\"model_only\": true}""#],
    )
    .unwrap();

    assert_eq!(contents(&conn, "s1"), vec!["part one", "part two"]);
}

#[test]
fn load_messages_sqlite_decodes_structured_content() {
    let dir = tempdir().expect("tempdir");
    let (_path, conn) = hermes_db(dir.path());
    insert_message(
        &conn,
        "s1",
        "user",
        "\u{0}json:[{\"type\": \"text\", \"text\": \"look at this\"}, \
             {\"type\": \"image_url\", \"image_url\": {\"url\": \"data:image/png;base64,AAAA\"}}]",
        1.0,
    );

    assert_eq!(contents(&conn, "s1"), vec!["look at this"]);
}

#[test]
fn load_messages_sqlite_reads_stores_without_newer_columns() {
    let dir = tempdir().expect("tempdir");
    let conn = Connection::open(dir.path().join("state.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE messages (
                 id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL,
                 role TEXT NOT NULL, content TEXT, tool_calls TEXT, tool_name TEXT,
                 timestamp REAL NOT NULL);",
    )
    .unwrap();
    insert_message(&conn, "s1", "user", "hi", 1.0);

    assert_eq!(contents(&conn, "s1"), vec!["hi"]);
}

#[test]
fn scan_sessions_sqlite_uses_first_user_message_for_missing_title_and_last_for_summary() {
    let dir = tempdir().expect("tempdir");
    let (path, conn) = hermes_db(dir.path());
    conn.execute_batch(
        "INSERT INTO sessions (id, title, started_at, ended_at, last_activity_at)
                 VALUES ('titled', 'Hermes title', 100.0, NULL, 200.0);
             INSERT INTO sessions (id, title, started_at) VALUES ('untitled', NULL, 300.0);",
    )
    .unwrap();
    insert_message(&conn, "titled", "user", "titled question", 101.0);
    // The original first message survives compaction as an archived row.
    insert_message(&conn, "untitled", "user", "original question", 301.0);
    conn.execute(
        "UPDATE messages SET active = 0, compacted = 1 WHERE id = 2",
        [],
    )
    .unwrap();
    insert_message(
        &conn,
        "untitled",
        "user",
        "\u{0}json:[{\"type\":\"text\",\"text\":\"later\"}]",
        302.0,
    );
    drop(conn);

    let sessions = scan_sessions_sqlite_at(&path);
    let titled = sessions.iter().find(|s| s.session_id == "titled").unwrap();
    assert_eq!(titled.title.as_deref(), Some("Hermes title"));
    assert_eq!(titled.summary.as_deref(), Some("titled question"));
    assert_eq!(titled.last_active_at, Some(200_000));

    let untitled = sessions
        .iter()
        .find(|s| s.session_id == "untitled")
        .unwrap();
    assert_eq!(untitled.title.as_deref(), Some("original question"));
    // 摘要是最后一条（结构化内容解码后的文字），不是开头那句
    assert_eq!(untitled.summary.as_deref(), Some("later"));
    assert_eq!(untitled.last_active_at, Some(300_000));
}

#[test]
fn scan_sessions_sqlite_summary_is_the_last_user_or_assistant_message() {
    let dir = tempdir().expect("tempdir");
    let (path, conn) = hermes_db(dir.path());
    conn.execute_batch("INSERT INTO sessions (id, title, started_at) VALUES ('s1', 'T', 100.0);")
        .unwrap();
    insert_message(&conn, "s1", "user", "first question", 101.0);
    insert_message(&conn, "s1", "assistant", "the answer", 102.0);
    // 工具行和被 undo 藏起来的行都不算「最后」
    insert_message(&conn, "s1", "tool", "tool output", 103.0);
    insert_message(&conn, "s1", "user", "rewound question", 104.0);
    conn.execute(
        "UPDATE messages SET active = 0, compacted = 0 WHERE id = 4",
        [],
    )
    .unwrap();
    drop(conn);

    let sessions = scan_sessions_sqlite_at(&path);
    let s1 = sessions.iter().find(|s| s.session_id == "s1").unwrap();
    assert_eq!(s1.summary.as_deref(), Some("the answer"));
}

#[test]
fn first_user_messages_is_scoped_to_listed_sessions() {
    let dir = tempdir().expect("tempdir");
    let (_path, conn) = hermes_db(dir.path());
    // 一千多行逐条自动提交在 Windows runner 上每次都要刷盘，要跑 150s 以上，
    // 会撞 nextest 的 180s 上限；包进一个事务只刷一次
    conn.execute_batch("BEGIN;").unwrap();
    for i in 0..=SQLITE_SCAN_LIMIT {
        let id = format!("s{i}");
        conn.execute(
            "INSERT INTO sessions (id, started_at) VALUES (?1, 1.0)",
            [&id],
        )
        .unwrap();
        insert_message(&conn, &id, "user", "hello", 1.0);
    }
    conn.execute_batch("COMMIT;").unwrap();

    let found = first_user_messages(&conn);
    assert_eq!(found.len(), SQLITE_SCAN_LIMIT);
    assert!(
        !found.contains_key("s0"),
        "oldest session is outside the list"
    );
}

#[test]
fn load_messages_sqlite_pairs_tool_calls_with_results() {
    let dir = tempdir().expect("tempdir");
    let (_path, conn) = hermes_db(dir.path());
    conn.execute_batch("ALTER TABLE messages ADD COLUMN reasoning TEXT;")
        .unwrap();
    insert_message(&conn, "s1", "user", "看看磁盘", 1.0);
    conn.execute(
            "INSERT INTO messages (session_id, role, content, tool_calls, reasoning, timestamp)
             VALUES ('s1', 'assistant', '我先看一下。', ?1, 'need df', 2.0)",
            [r#"[{"id":"call_1","type":"function","function":{"name":"terminal","arguments":"{\"command\": \"df -h /\", \"timeout\": 30}"}},
                 {"id":"call_2","type":"function","function":{"name":"web_search","arguments":"{\"query\": \"ext4 tune2fs\"}"}}]"#],
        )
        .unwrap();
    let long: String = (1..=40).map(|i| format!("result {i}\n")).collect();
    conn.execute(
        "INSERT INTO messages (session_id, role, content, tool_call_id, timestamp)
             VALUES ('s1', 'tool', 'Filesystem  Size', 'call_1', 3.0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (session_id, role, content, tool_call_id, timestamp)
             VALUES ('s1', 'tool', ?1, 'call_2', 4.0)",
        [&long],
    )
    .unwrap();
    // 缺 tool_call_id 的旧数据：callId 为空，前端显示为通用「工具输出」
    insert_message(&conn, "s1", "tool", "orphan output", 5.0);

    let msgs = load_messages_from_conn(&conn, "s1").expect("load");
    assert_eq!(msgs.len(), 5);
    let turns: Vec<_> = msgs.iter().map(|m| m.turn_id.as_deref().unwrap()).collect();
    assert_eq!(turns, ["t1"; 5]);
    assert_eq!(msgs[1].id.as_deref(), Some("2"));

    let a = &msgs[1].blocks;
    assert!(matches!(&a[0], SessionBlock::Thinking { text, .. } if text == "need df"));
    assert!(matches!(&a[1], SessionBlock::Text { text, .. } if text == "我先看一下。"));
    match (&a[2], &a[3]) {
        (
            SessionBlock::ToolCall {
                id, kind, title, ..
            },
            SessionBlock::ToolCall {
                id: id2,
                kind: kind2,
                title: title2,
                ..
            },
        ) => {
            assert_eq!(
                (id.as_str(), *kind, title.as_str()),
                ("call_1", ToolKind::Shell, "df -h /")
            );
            assert_eq!(
                (id2.as_str(), *kind2, title2.as_str()),
                ("call_2", ToolKind::Web, "ext4 tune2fs")
            );
        }
        other => panic!("{other:?}"),
    }

    let result = |i: usize| match &msgs[i].blocks[0] {
        SessionBlock::ToolResult {
            call_id,
            status,
            full,
            truncated,
            ..
        } => (call_id.clone(), *status, full.clone(), *truncated),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        result(2),
        ("call_1".into(), ToolStatus::Unknown, None, false)
    );
    let (call_id, _, full, truncated) = result(3);
    assert_eq!(call_id, "call_2");
    assert!(truncated);
    assert_eq!(
        full,
        Some(ContentRef::Sqlite {
            table: "messages".into(),
            id: "4".into(),
            column: "content".into(),
            pointer: String::new(),
        })
    );
    assert_eq!(result(4).0, "");
    assert_eq!(msgs[4].role, "tool");
}

#[test]
fn load_messages_jsonl_pairs_tool_calls() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("session.jsonl");
    let mut f = File::create(&path).expect("create");
    writeln!(
        f,
        r#"{{"role":"user","content":"列一下文件","ts":1700000000}}"#
    )
    .unwrap();
    writeln!(
            f,
            r#"{{"role":"assistant","content":"","tool_calls":[{{"id":"c1","function":{{"name":"terminal","arguments":"{{\"command\":\"ls\"}}"}}}}],"ts":1700000001}}"#
        )
        .unwrap();
    writeln!(
        f,
        r#"{{"role":"tool","tool_call_id":"c1","content":"a.txt","ts":1700000002}}"#
    )
    .unwrap();
    f.flush().unwrap();

    let msgs = load_messages(&path).expect("load");
    assert_eq!(msgs.len(), 3);
    assert_eq!(msgs[1].content, "[Tool: terminal] ls");
    assert!(matches!(
        &msgs[2].blocks[0],
        SessionBlock::ToolResult { call_id, status: ToolStatus::Unknown, preview, .. }
            if call_id == "c1" && preview == "a.txt"
    ));
}
