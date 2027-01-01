#![cfg(test)]
use super::*;

#[test]
fn scan_sessions_in_roots_includes_active_and_archived_files() {
    let temp = tempdir().expect("tempdir");
    let active = temp.path().join("sessions");
    let archived = temp.path().join("archived_sessions");
    std::fs::create_dir_all(&active).expect("active dir");
    std::fs::create_dir_all(&archived).expect("archived dir");

    write_codex_session(&active.join("active.jsonl"), "active-id", "Active session");
    write_codex_session(
        &archived.join("archived.jsonl"),
        "archived-id",
        "Archived session",
    );

    let sessions = scan_sessions_in_roots(&[active, archived]);
    let ids = sessions
        .into_iter()
        .map(|session| session.session_id)
        .collect::<Vec<_>>();

    assert!(ids.contains(&"active-id".to_string()));
    assert!(ids.contains(&"archived-id".to_string()));
}

#[test]
fn compressed_rollout_is_browsable_but_read_only() {
    use crate::session_manager::content::{resolve_content_ref, SourceLocation, ValidatedSource};
    use crate::session_manager::migrate::{capability, extract};

    let temp = tempdir().unwrap();
    let path = temp.path().join("fixture.jsonl.zst");
    let context = "synthetic context ".repeat(650);
    let context_line = serde_json::json!({
        "type": "response_item", "payload": {
            "type": "message", "role": "developer", "content": context
        }
    });
    let plain = format!(
        "{}\n{context_line}\n{}\n{}\n",
        r#"{"timestamp":"2026-01-01T00:00:00Z","type":"session_meta","payload":{"id":"archive-id","cwd":"/example","cli_version":"0.155.0"}}"#,
        r#"{"timestamp":"2026-01-01T00:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":"测试问题"}}"#,
        r#"{"timestamp":"2026-01-01T00:00:02Z","type":"response_item","payload":{"type":"message","role":"assistant","content":"测试回复"}}"#,
    );
    let archive = zstd::encode_all(plain.as_bytes(), 1).unwrap();
    std::fs::write(&path, &archive).unwrap();
    let roots = [temp.path().to_owned()];
    let scan = || scan_sessions_in_roots_with_titles(&roots, &HashMap::new());
    let sessions = scan();
    assert_eq!(sessions.len(), 1);
    let meta = &sessions[0];
    assert_eq!(meta.source_path.as_deref(), path.to_str());
    assert_eq!(meta.session_id, "archive-id");
    assert_eq!(meta.title.as_deref(), Some("测试问题"));
    assert_eq!(meta.summary.as_deref(), Some("测试回复"));
    assert_eq!(meta.created_at, Some(1_767_225_600_000));
    assert_eq!(meta.last_active_at, Some(1_767_225_602_000));
    assert_eq!(meta.resume_command, None);

    let messages = load_messages(&path).unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1].content, "测试问题");
    assert_eq!(messages[2].content, "测试回复");
    assert_eq!(messages[2].ts, meta.last_active_at);
    let SessionBlock::Text {
        full: Some(reference),
        ..
    } = &messages[0].blocks[0]
    else {
        panic!("expected lazy context reference")
    };
    let source = ValidatedSource {
        provider_id: "codex".into(),
        raw: path.to_string_lossy().into_owned(),
        location: SourceLocation::Path {
            path: path.clone(),
            root: roots[0].clone(),
        },
    };
    assert_eq!(resolve_content_ref(&source, reference).unwrap(), context);

    // The archive decoded successfully. Its display-only string messages
    // carry neither user provenance nor a final-answer phase.
    assert_eq!(
        extract::extract_session("codex", path.to_str().unwrap(), None)
            .unwrap_err()
            .code(),
        "finalAnswerIndeterminate"
    );
    assert!(!capability::build_probe("codex", Some("0.155.0".into())).write_supported);
    assert!(delete_session(temp.path(), &path, "archive-id").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), archive);

    let plain_path = path.with_extension("");
    write_codex_session(&plain_path, "archive-id", "Plain copy");
    let sessions = scan();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].source_path.as_deref(), plain_path.to_str());
    assert_eq!(sessions[0].title.as_deref(), Some("Plain copy"));
    assert!(sessions[0].resume_command.is_some());
}

#[test]
fn compressed_rollout_rejects_corruption_and_bounds_all_frames_together() {
    let mut archive = zstd::encode_all("first".as_bytes(), 1).unwrap();
    archive.extend(zstd::encode_all("second".as_bytes(), 1).unwrap());
    assert_eq!(
        decode_rollout(archive.as_slice(), 11).unwrap(),
        b"firstsecond"
    );
    assert!(decode_rollout(archive.as_slice(), 10).is_err());
    archive.pop();
    assert!(decode_rollout(archive.as_slice(), 11).is_err());
}

#[test]
fn delete_session_removes_jsonl_file() {
    let temp = tempdir().expect("tempdir");
    let path = temp
        .path()
        .join("rollout-2026-03-06T21-50-12-019cc369-bd7c-7891-b371-7b20b4fe0b18.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"019cc369-bd7c-7891-b371-7b20b4fe0b18\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"hello\"}}\n"
            ),
        )
        .expect("write session");

    delete_session(temp.path(), &path, "019cc369-bd7c-7891-b371-7b20b4fe0b18")
        .expect("delete session");

    assert!(!path.exists());
}

#[test]
fn parse_session_uses_first_user_message_as_title() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"How do I deploy?\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:14Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":\"Here is how...\"}}\n"
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("How do I deploy?"));
    assert_eq!(meta.resume_command.as_deref(), Some("codex resume test-id"));
}

#[test]
fn parse_session_uses_real_prompt_after_structured_context() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    std::fs::write(
        &path,
        include_str!("../../../../../../tests/session-migration/fixtures/codex-golden.jsonl"),
    )
    .unwrap();
    let expected = Some("合成档案：纸鹤的编号是 KITE-728。\n保持大小写。");
    assert_eq!(parse_session(&path).unwrap().title.as_deref(), expected);
    let scanned = scan_session_file(&path).unwrap().unwrap();
    assert_eq!(scanned.title.as_deref(), expected);
}

#[test]
fn display_title_skips_mixed_unknown_and_malformed_provenance() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("session.jsonl");
    for kinds in [
        serde_json::json!(["user.text", "attachment"]),
        serde_json::json!(["unknown.kind"]),
        serde_json::json!(["user.text", null]),
        serde_json::json!([]),
        serde_json::json!("user.text"),
        Value::Null,
    ] {
        let records = [
            serde_json::json!({"type": "session_meta", "payload": {"id": "test-id"}}),
            serde_json::json!({"type": "response_item", "payload": {
                "type": "message", "role": "user", "content": "Not a title",
                "internal_chat_message_metadata_passthrough": {"content_item_kinds": kinds}
            }}),
            serde_json::json!({"type": "response_item", "payload": {
                "type": "message", "role": "user", "content": "Legacy prompt"
            }}),
        ];
        std::fs::write(
            &path,
            format!("{}\n{}\n{}\n", records[0], records[1], records[2]),
        )
        .unwrap();
        assert_eq!(
            parse_session(&path).unwrap().title.as_deref(),
            Some("Legacy prompt"),
            "unexpected title with provenance {kinds}"
        );
    }
}

#[test]
fn parse_session_suppresses_unsafe_resume_commands() {
    let temp = tempdir().expect("tempdir");
    for (index, session_id) in [
        "$(touch /tmp/fyagent-codex-session-id-injection)",
        "session & calc.exe & rem",
        "--dangerously-bypass-approvals-and-sandbox",
    ]
    .into_iter()
    .enumerate()
    {
        let path = temp.path().join(format!("session-{index}.jsonl"));
        write_codex_session(&path, session_id, "hello");

        let meta = parse_session(&path).expect("parse session");
        assert_eq!(meta.resume_command, None, "unsafe id: {session_id}");
    }
}

#[test]
fn parse_session_prefers_thread_title() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"How do I deploy?\"}}\n"
            ),
        )
        .expect("write");

    let mut thread_titles = HashMap::new();
    thread_titles.insert(
        "test-id".to_string(),
        "Renamed deployment thread".to_string(),
    );

    let meta = parse_session_with_titles(&path, &thread_titles).unwrap();
    assert_eq!(meta.title.as_deref(), Some("Renamed deployment thread"));
}

#[test]
fn load_thread_titles_from_state_db_trims_and_filters_titles() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join(CODEX_STATE_DB_FILENAME);
    let conn = Connection::open(&db_path).expect("open sqlite db");
    conn.execute(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, first_user_message TEXT NOT NULL)",
            [],
        )
        .expect("create threads table");
    conn.execute(
        "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
        ("thread-1", "  Renamed Codex thread  ", "First prompt"),
    )
    .expect("insert renamed thread");
    conn.execute(
        "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
        ("thread-2", "   ", "First prompt"),
    )
    .expect("insert blank thread");
    conn.execute(
        "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
        ("thread-3", "  First prompt  ", "First prompt"),
    )
    .expect("insert first-message title");
    drop(conn);

    let titles = load_thread_titles_from_db(&db_path);

    assert_eq!(
        titles.get("thread-1").map(String::as_str),
        Some("Renamed Codex thread")
    );
    assert!(!titles.contains_key("thread-2"));
    assert!(!titles.contains_key("thread-3"));
}

#[test]
fn load_thread_titles_from_state_db_keeps_title_when_first_user_message_null() {
    let temp = tempdir().expect("tempdir");
    let db_path = temp.path().join(CODEX_STATE_DB_FILENAME);
    let conn = Connection::open(&db_path).expect("open sqlite db");
    // Codex stores first_user_message as a nullable column (Option<String>);
    // a renamed thread can have a title before any first message is synced.
    conn.execute(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, first_user_message TEXT)",
        [],
    )
    .expect("create threads table");
    conn.execute(
        "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, NULL)",
        ("thread-1", "Renamed thread"),
    )
    .expect("insert renamed thread without first message");
    conn.execute(
        "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
        ("thread-2", "First prompt", "First prompt"),
    )
    .expect("insert first-message title");
    drop(conn);

    let titles = load_thread_titles_from_db(&db_path);

    // Kept: title present and no first message to compare against.
    assert_eq!(
        titles.get("thread-1").map(String::as_str),
        Some("Renamed thread")
    );
    // Filtered: title equals the first user message.
    assert!(!titles.contains_key("thread-2"));
}

#[test]
fn load_thread_titles_from_session_index_uses_latest_name() {
    let temp = tempdir().expect("tempdir");
    let index_path = temp.path().join(CODEX_SESSION_INDEX_FILENAME);
    std::fs::write(
            &index_path,
            concat!(
                "{\"id\":\"thread-1\",\"thread_name\":\"Old name\",\"updated_at\":\"2026-07-01T00:00:00Z\"}\n",
                "{\"id\":\"thread-2\",\"thread_name\":\"   \",\"updated_at\":\"2026-07-01T00:00:00Z\"}\n",
                "not json\n",
                "{\"id\":\"thread-1\",\"thread_name\":\"  New name  \",\"updated_at\":\"2026-07-02T00:00:00Z\"}\n"
            ),
        )
        .expect("write session index");

    let titles = load_thread_titles_from_session_index(&index_path);

    assert_eq!(titles.get("thread-1").map(String::as_str), Some("New name"));
    assert!(!titles.contains_key("thread-2"));
}

#[test]
fn load_thread_titles_prefers_state_db_explicit_title_over_session_index() {
    let temp = tempdir().expect("tempdir");
    let index_path = temp.path().join(CODEX_SESSION_INDEX_FILENAME);
    std::fs::write(
            &index_path,
            concat!(
                "{\"id\":\"thread-1\",\"thread_name\":\"Legacy name\",\"updated_at\":\"2026-07-01T00:00:00Z\"}\n",
                "{\"id\":\"thread-2\",\"thread_name\":\"Legacy fallback\",\"updated_at\":\"2026-07-01T00:00:00Z\"}\n"
            ),
        )
        .expect("write session index");

    let db_path = temp.path().join(CODEX_STATE_DB_FILENAME);
    let conn = Connection::open(&db_path).expect("open sqlite db");
    conn.execute(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, title TEXT NOT NULL, first_user_message TEXT NOT NULL)",
            [],
        )
        .expect("create threads table");
    conn.execute(
        "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
        ("thread-1", "SQLite name", "First prompt"),
    )
    .expect("insert sqlite title");
    conn.execute(
        "INSERT INTO threads (id, title, first_user_message) VALUES (?1, ?2, ?3)",
        ("thread-2", "First prompt", "First prompt"),
    )
    .expect("insert first-message sqlite title");
    drop(conn);

    let titles = load_thread_titles_from_paths(&index_path, &[db_path]);

    assert_eq!(
        titles.get("thread-1").map(String::as_str),
        Some("SQLite name")
    );
    assert_eq!(
        titles.get("thread-2").map(String::as_str),
        Some("Legacy fallback")
    );
}

#[test]
fn parse_session_skips_agents_md_injection() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"developer\",\"content\":\"<permissions>\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# AGENTS.md instructions for /tmp/project\\n<INSTRUCTIONS>Do stuff</INSTRUCTIONS>\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:14Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"Fix the login bug\"}}\n"
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    // Should skip AGENTS.md injection and use the real user message
    assert_eq!(meta.title.as_deref(), Some("Fix the login bug"));
}

#[test]
fn parse_session_skips_subagent_sessions() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-04-28T10:00:00Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"subagent-id\",\"cwd\":\"/tmp/project\",\"originator\":\"codex-tui\",\"source\":{\"subagent\":{\"thread_spawn\":{\"parent_thread_id\":\"parent-id\",\"depth\":1,\"agent_role\":\"explorer\"}}}}}\n",
                "{\"timestamp\":\"2026-04-28T10:00:01Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"Inspect the project\"}}\n"
            ),
        )
        .expect("write");

    assert!(parse_session(&path).is_none());
}

#[test]
fn parse_session_skips_environment_context_injection() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"<environment_context>\\n  <cwd>/tmp/project</cwd>\\n</environment_context>\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:14Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"Fix the login bug\"}}\n"
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    // Should skip environment_context injection and use the real user message
    assert_eq!(meta.title.as_deref(), Some("Fix the login bug"));
}

#[test]
fn parse_session_extracts_vscode_ide_request_as_title() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## Active file: src/main.ts\\n\\n## My request for Codex:\\nFix the session title preview\"}}\n"
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("Fix the session title preview"));
}

#[test]
fn parse_session_extracts_inline_vscode_ide_request_as_title() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## My request for Codex: Fix the TOC preview\"}}\n"
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("Fix the TOC preview"));
}

#[test]
fn parse_session_ignores_marker_mentions_before_request_heading() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## Active selection:\\nMy request for Codex: not the prompt\\n\\n## My request for Codex:\\nUse the real request heading\"}}\n"
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("Use the real request heading"));
}

#[test]
fn parse_session_uses_last_request_heading_when_selection_has_one() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## Active selection: docs/codex-format.md\\n## My request for Codex:\\nselected document content, not the real request\\n\\n## My request for Codex:\\nUse the last request heading\"}}\n"
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("Use the last request heading"));
}

// Known limitation: the IDE marker is matched purely by text, so a
// "## My request for Codex:" line inside the real request body is treated as
// a new boundary and only the trailing part is kept. This pins the
// best-effort behavior; fully fixing it needs structured IDE section data
// that the Codex VS Code context does not provide.
#[test]
fn parse_session_keeps_trailing_part_when_request_body_repeats_heading() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## Active file: foo.ts\\n\\n## My request for Codex:\\nDocument the format, for example:\\n## My request for Codex:\\nand the rest follows.\"}}\n"
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("and the rest follows."));
}

#[test]
fn parse_session_skips_vscode_ide_context_without_request() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"# Context from my IDE setup:\\n\\n## Active file: src/main.ts\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:14Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"Fix the login bug\"}}\n"
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("Fix the login bug"));
}

#[test]
fn parse_session_falls_back_to_dir_basename() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp/my-project\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":\"Hello\"}}\n"
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    // No user message → falls back to dir basename
    assert_eq!(meta.title.as_deref(), Some("my-project"));
}

#[test]
fn parse_session_truncates_long_title() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    let long_msg = "a".repeat(200);
    std::fs::write(
            &path,
            format!(
                "{{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"test-id\",\"cwd\":\"/tmp/p\"}}}}\n\
                 {{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":\"{long_msg}\"}}}}\n",
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    let title = meta.title.unwrap();
    assert!(title.len() <= TITLE_MAX_CHARS + 3); // +3 for "..."
    assert!(title.ends_with("..."));
}

#[test]
fn load_messages_includes_function_call_and_output() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"timestamp\":\"2026-03-06T21:50:12Z\",\"type\":\"session_meta\",\"payload\":{\"id\":\"test-id\",\"cwd\":\"/tmp\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:13Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":\"list files\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:14Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"function_call\",\"name\":\"shell\",\"arguments\":\"{\\\"cmd\\\":[\\\"ls\\\"]}\",\"call_id\":\"call_1\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:15Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"function_call_output\",\"call_id\":\"call_1\",\"output\":\"file1.txt\\nfile2.txt\"}}\n",
                "{\"timestamp\":\"2026-03-06T21:50:16Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Done.\"}]}}\n",
            ),
        )
        .expect("write");

    let msgs = load_messages(&path).expect("load");
    assert_eq!(msgs.len(), 4);

    assert_eq!(msgs[0].role, "user");
    assert_eq!(msgs[0].content, "list files");

    assert_eq!(msgs[1].role, "assistant");
    assert!(msgs[1].content.contains("[Tool: shell]"));

    assert_eq!(msgs[2].role, "tool");
    assert!(msgs[2].content.contains("file1.txt"));

    assert_eq!(msgs[3].role, "assistant");
    assert_eq!(msgs[3].content, "Done.");
}

/// 审查 #7825：Codex 0.119–0.128 的写入顺序是「调用 → 输出 → item_completed」，
/// 迟到的 CommandExecution 不能再单独成一个步骤，只回填退出码和耗时
/// 模型写坏的补丁被 `apply_patch verification failed` 拒绝：显示失败、不报增删行数；
/// 正文里漏了前缀、以 `- ` 开头的 Markdown 列表行不算删除
#[test]
fn rejected_apply_patch_is_an_error_without_line_counts() {
    use serde_json::json;
    let patch = "*** Begin Patch\n*** Update File: notes.md\n@@\n## Todo\n- old item\n+- new item\n*** Add File: list.md\n+# List\n- forgot the plus\n*** End Patch\n- trailing";
    let lines = vec![
        line(0, "session_meta", json!({ "id": "s1", "cwd": "/p" })),
        line(
            0,
            "event_msg",
            json!({ "type": "task_started", "turn_id": T1 }),
        ),
        line(
            0,
            "response_item",
            json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "edit notes" }] }),
        ),
        line(
            1,
            "response_item",
            json!({ "type": "custom_tool_call", "id": "ctc_1", "call_id": "call_bad", "name": "apply_patch", "input": patch }),
        ),
        line(
            2,
            "response_item",
            json!({ "type": "custom_tool_call_output", "call_id": "call_bad",
                "output": "apply_patch verification failed: Failed to find expected lines in /p/notes.md:\n## Todo\n- old item" }),
        ),
    ];
    let (_tmp, _path, msgs) = load_fixture(&lines);

    let SessionBlock::ToolCall { diff, .. } = find_call(&msgs, "call_bad") else {
        unreachable!()
    };
    let diff = diff.as_ref().unwrap();
    assert_eq!(diff.files.len(), 2);
    assert_eq!((diff.added, diff.removed), (0, 0));
    assert!(diff.files.iter().all(|f| f.added == 0 && f.removed == 0));
    let SessionBlock::ToolResult { status, .. } = find_result(&msgs, "call_bad") else {
        unreachable!()
    };
    assert_eq!(*status, ToolStatus::Error);
}

#[test]
fn late_item_completed_after_output_does_not_duplicate_the_command() {
    use serde_json::json;
    let lines = vec![
        line(0, "session_meta", json!({ "id": "s1", "cwd": "/p" })),
        line(
            0,
            "event_msg",
            json!({ "type": "task_started", "turn_id": T1 }),
        ),
        line(
            0,
            "response_item",
            json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "list files" }] }),
        ),
        line(
            1,
            "response_item",
            json!({ "type": "function_call", "id": "fc_1", "name": "exec_command",
                "arguments": "{\"cmd\":\"ls -la\",\"workdir\":\"/p\"}", "call_id": "call_ls" }),
        ),
        line(
            2,
            "response_item",
            json!({ "type": "function_call_output", "call_id": "call_ls", "output": "total 0\nREADME.md\n" }),
        ),
        item(
            3,
            json!({ "type": "CommandExecution", "id": "call_ls", "command": ["/bin/zsh", "-lc", "ls -la"], "cwd": "file:///p",
                "parsed_cmd": [{ "type": "unknown", "cmd": "ls -la" }], "status": "failed", "exit_code": 2,
                "duration": { "secs": 1, "nanos": 500_000_000 }, "aggregated_output": "total 0\nREADME.md\n" }),
        ),
    ];
    let (_temp, _path, msgs) = load_fixture(&lines);

    assert_eq!(calls(&msgs).len(), 1, "同一条命令只能有一个步骤");
    let results: Vec<_> = msgs
        .iter()
        .flat_map(|m| &m.blocks)
        .filter(|b| matches!(b, SessionBlock::ToolResult { .. }))
        .collect();
    assert_eq!(results.len(), 1);
    match find_result(&msgs, "call_ls") {
        SessionBlock::ToolResult {
            status,
            exit_code,
            duration_ms,
            ..
        } => {
            assert_eq!(*exit_code, Some(2), "退出码从迟到的 item_completed 回填");
            assert_eq!(*duration_ms, Some(1500));
            assert_eq!(
                *status,
                ToolStatus::Error,
                "失败状态从迟到的 item_completed 回填"
            );
        }
        other => panic!("unexpected block {other:?}"),
    }
}
