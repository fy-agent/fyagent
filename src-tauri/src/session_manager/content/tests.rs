#![cfg(test)]
use super::*;
use tempfile::tempdir;

fn file_source(root: &Path, path: &Path) -> ValidatedSource {
    let roots = vec![root.to_path_buf()];
    let (root, path) = resolve_under_roots("claude", path, &roots).expect("valid source");
    ValidatedSource {
        provider_id: "claude".into(),
        raw: path.to_string_lossy().into_owned(),
        location: SourceLocation::Path { path, root },
    }
}

fn jsonl(offset: u64, len: u32, pointer: &str) -> ContentRef {
    ContentRef::Jsonl {
        offset,
        len,
        pointer: pointer.into(),
    }
}

/// 两行 JSONL，返回 (源, 第二行的偏移, 第二行长度含换行)
fn two_line_session() -> (tempfile::TempDir, ValidatedSource, u64, u32) {
    let dir = tempdir().unwrap();
    let line1 = "{\"a\":1}\n";
    let line2 =
        "{\"message\":{\"content\":[{\"text\":\"x\"},{\"text\":\"y\"}],\"n\":3,\"s\":\"full\"}}\n";
    let path = dir.path().join("s.jsonl");
    std::fs::write(&path, format!("{line1}{line2}")).unwrap();
    let source = file_source(dir.path(), &path);
    (dir, source, line1.len() as u64, line2.len() as u32)
}

#[test]
fn source_outside_roots_or_via_symlink_is_rejected() {
    let root = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let secret = outside.path().join("secret.jsonl");
    std::fs::write(&secret, "{}").unwrap();
    let roots = vec![root.path().to_path_buf()];

    let err = resolve_under_roots("claude", &secret, &roots).unwrap_err();
    assert!(err.contains("outside provider roots"));

    let traversal = root.path().join("..").join(
        outside
            .path()
            .strip_prefix(outside.path().parent().unwrap())
            .unwrap(),
    );
    let err = resolve_under_roots("claude", &traversal.join("secret.jsonl"), &roots).unwrap_err();
    assert!(err.contains("outside provider roots"));

    #[cfg(target_os = "macos")]
    {
        let link = root.path().join("link.jsonl");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let err = resolve_under_roots("claude", &link, &roots).unwrap_err();
        assert!(err.contains("outside provider roots"));
    }
}

#[test]
fn sqlite_source_must_be_provider_database() {
    let dir = tempdir().unwrap();
    let own = dir.path().join("opencode.db");
    let other = dir.path().join("other.db");
    std::fs::write(&own, "").unwrap();
    std::fs::write(&other, "").unwrap();

    let raw = format!("sqlite:{}:ses_1", own.display());
    let ok = validate_sqlite_source(&raw, opencode::parse_sqlite_source(&raw), &own).unwrap();
    assert!(matches!(ok, SourceLocation::Sqlite { ref session_id, .. } if session_id == "ses_1"));

    let raw = format!("sqlite:{}:ses_1", other.display());
    assert!(validate_sqlite_source(&raw, opencode::parse_sqlite_source(&raw), &own).is_err());
    assert!(hermes::parse_sqlite_source("sqlite:/x/state.db#").is_none());
}

/// 超长注入文本与压缩摘要只下发预览：`full` 必须能取回原文（Claude 与 Codex 解析器）
#[test]
fn oversized_injected_text_and_summary_refs_resolve_to_original() {
    use super::super::model::{SessionBlock, SessionMessage};
    use super::super::providers::{claude, codex};
    use serde_json::json;

    fn check(source: &ValidatedSource, messages: &[SessionMessage], originals: &[&str]) {
        let mut resolved = Vec::new();
        for block in messages.iter().flat_map(|m| &m.blocks) {
            let (preview, full) = match block {
                SessionBlock::Text {
                    text,
                    full: Some(full),
                } => (text.clone(), full),
                SessionBlock::Event {
                    text: Some(text),
                    full: Some(full),
                    ..
                } => (text.clone(), full),
                _ => continue,
            };
            let text = resolve_content_ref(source, full).unwrap();
            assert!(text.starts_with(preview.trim_end()), "预览应是全文开头");
            assert!(text.chars().count() > preview.chars().count());
            resolved.push(text);
        }
        let mut expected: Vec<&str> = originals.to_vec();
        expected.sort_unstable();
        let mut resolved: Vec<&str> = resolved.iter().map(String::as_str).collect();
        resolved.sort_unstable();
        assert_eq!(resolved, expected);
    }

    let dir = tempdir().unwrap();
    let notification = format!(
        "<task-notification>{}</task-notification>",
        "n".repeat(9000)
    );
    let summary = format!("This session is being continued. {}", "s".repeat(800));
    let lines = [
        json!({ "type": "user", "uuid": "u1", "message": { "role": "user", "content": notification } }),
        json!({ "type": "user", "uuid": "u2", "message": { "role": "user", "content": "short question" } }),
        json!({ "type": "user", "isCompactSummary": true, "uuid": "u3", "message": { "role": "user", "content": summary } }),
    ];
    let path = dir.path().join("claude.jsonl");
    std::fs::write(&path, lines.map(|l| format!("{l}\n")).concat()).unwrap();
    let messages = claude::load_messages(&path).unwrap();
    check(
        &file_source(dir.path(), &path),
        &messages,
        &[&notification, &summary],
    );
    // 短文本照常完整下发
    assert!(messages
        .iter()
        .flat_map(|m| &m.blocks)
        .any(|b| matches!(b, SessionBlock::Text { text, full: None } if text == "short question")));

    let developer = format!("<permissions instructions>{}", "d".repeat(9000));
    let agents = format!("# AGENTS.md instructions for /repo\n\n{}", "a".repeat(9000));
    let compacted = format!("Summary: {}", "c".repeat(800));
    let ts = "2026-03-06T21:50:12Z";
    let lines = [
        json!({ "timestamp": ts, "type": "response_item", "payload": { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": developer }] } }),
        json!({ "timestamp": ts, "type": "response_item", "payload": { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": agents }, { "type": "input_text", "text": "real question" }] } }),
        json!({ "timestamp": ts, "type": "compacted", "payload": { "message": compacted } }),
    ];
    let path = dir.path().join("rollout.jsonl");
    std::fs::write(&path, lines.map(|l| format!("{l}\n")).concat()).unwrap();
    let messages = codex::load_messages(&path).unwrap();
    check(
        &file_source(dir.path(), &path),
        &messages,
        &[&developer, &agents, &compacted],
    );
}

/// Grok Build：sourcePath 是 summary.json，Jsonl 引用读同目录的 chat_history.jsonl
#[test]
fn grokbuild_jsonl_refs_read_chat_history_next_to_summary() {
    use super::super::model::SessionBlock;
    use super::super::providers::grokbuild;
    use serde_json::json;

    let root = tempdir().unwrap();
    let dir = root.path().join("s1");
    std::fs::create_dir(&dir).unwrap();
    let summary = dir.join("summary.json");
    std::fs::write(&summary, "{}").unwrap();
    let output = (0..40).map(|i| format!("line {i}\n")).collect::<String>();
    let lines = [
        json!({ "type": "user", "content": "run it" }),
        json!({ "type": "assistant", "content": "", "tool_calls": [{ "id": "c1", "function": { "name": "bash", "arguments": "{\"command\":\"ls\"}" } }] }),
        json!({ "type": "tool", "tool_call_id": "c1", "content": output }),
    ];
    std::fs::write(
        dir.join(GROK_CHAT_HISTORY),
        lines.map(|l| format!("{l}\n")).concat(),
    )
    .unwrap();

    let messages = grokbuild::load_messages(&summary).unwrap();
    let full = messages
        .iter()
        .flat_map(|m| &m.blocks)
        .find_map(|b| match b {
            SessionBlock::ToolResult { full, .. } => full.clone(),
            _ => None,
        })
        .expect("长输出应带引用");
    let mut source = file_source(root.path(), &summary);
    source.provider_id = "grokbuild".into();
    assert_eq!(resolve_content_ref(&source, &full).unwrap(), output);

    // 源不是 summary.json 时不改读别的文件
    let mut other = file_source(root.path(), &dir.join(GROK_CHAT_HISTORY));
    other.provider_id = "grokbuild".into();
    assert_eq!(resolve_content_ref(&other, &full).unwrap_err(), OUTSIDE);

    // chat_history.jsonl 是指向会话根外的符号链接时拒绝
    #[cfg(target_os = "macos")]
    {
        let outside = tempdir().unwrap();
        let target = outside.path().join(GROK_CHAT_HISTORY);
        std::fs::rename(dir.join(GROK_CHAT_HISTORY), &target).unwrap();
        std::os::unix::fs::symlink(&target, dir.join(GROK_CHAT_HISTORY)).unwrap();
        assert_eq!(resolve_content_ref(&source, &full).unwrap_err(), OUTSIDE);
    }
}

/// Hermes：推理全文与 tool_calls 参数按白名单列回取，仍限定本会话的行
#[test]
fn hermes_sqlite_refs_cover_reasoning_and_tool_calls() {
    use super::super::model::SessionBlock;
    use super::super::providers::hermes;

    let dir = tempdir().unwrap();
    let db = dir.path().join("state.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE messages (
                 id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL,
                 role TEXT NOT NULL, content TEXT, tool_call_id TEXT, tool_calls TEXT,
                 tool_name TEXT, timestamp REAL NOT NULL, reasoning TEXT);",
    )
    .unwrap();
    let reasoning = "r".repeat(1000);
    let command = "c".repeat(1000);
    let calls = serde_json::json!([
        { "id": "c1", "function": { "name": "terminal", "arguments": serde_json::json!({ "command": command }).to_string() } },
        { "id": "c2", "name": "terminal", "arguments": serde_json::json!({ "command": command }).to_string() },
    ]);
    conn.execute(
        "INSERT INTO messages (session_id, role, content, tool_calls, timestamp, reasoning)
             VALUES ('s1', 'assistant', 'ok', ?1, 1.0, ?2)",
        rusqlite::params![calls.to_string(), reasoning],
    )
    .unwrap();
    drop(conn);

    let messages = hermes::load_messages_sqlite(&format!("sqlite:{}#s1", db.display())).unwrap();
    let source = ValidatedSource {
        provider_id: "hermes".into(),
        raw: String::new(),
        location: SourceLocation::Sqlite {
            db: db.canonicalize().unwrap(),
            session_id: "s1".into(),
        },
    };
    let mut seen = Vec::new();
    for block in messages.iter().flat_map(|m| &m.blocks) {
        let full = match block {
            SessionBlock::Thinking { full: Some(f), .. } => f,
            SessionBlock::ToolCall {
                input_full: Some(f),
                ..
            } => f,
            _ => continue,
        };
        seen.push(resolve_content_ref(&source, full).unwrap());
    }
    let args = serde_json::json!({ "command": command }).to_string();
    assert_eq!(seen, vec![reasoning, args.clone(), args]);

    // 别的会话读不到这一行；白名单外的列被拒
    let other = ValidatedSource {
        location: SourceLocation::Sqlite {
            db: db.canonicalize().unwrap(),
            session_id: "s2".into(),
        },
        ..source.clone()
    };
    let cell = |column: &str| ContentRef::Sqlite {
        table: "messages".into(),
        id: "1".into(),
        column: column.into(),
        pointer: String::new(),
    };
    assert_eq!(
        resolve_content_ref(&other, &cell("reasoning")).unwrap_err(),
        STALE
    );
    assert!(resolve_content_ref(&source, &cell("role")).is_err());
}

/// Gemini：多条思考合并成一个块，全文按同一口径格式化（不是 JSON）
#[test]
fn gemini_merged_thoughts_resolve_to_formatted_text() {
    use super::super::model::SessionBlock;
    use super::super::providers::gemini;
    use serde_json::json;

    let root = tempdir().unwrap();
    let chats = root.path().join("hash").join("chats");
    std::fs::create_dir_all(&chats).unwrap();
    let path = chats.join("session-1.json");
    let long = "d".repeat(500);
    let session = json!({
        "sessionId": "s1",
        "messages": [
            { "id": "1", "type": "user", "content": "hi" },
            { "id": "2", "type": "gemini", "content": "done", "thoughts": [
                { "subject": "Plan", "description": long, "timestamp": "x" },
                { "subject": "Check", "description": "ok" }
            ] }
        ]
    });
    std::fs::write(&path, session.to_string()).unwrap();

    let messages = gemini::load_messages(&path).unwrap();
    let (preview, full) = messages
        .iter()
        .flat_map(|m| &m.blocks)
        .find_map(|b| match b {
            SessionBlock::Thinking {
                text,
                full: Some(full),
                ..
            } => Some((text.clone(), full.clone())),
            _ => None,
        })
        .expect("长思考应带引用");
    let mut source = file_source(root.path(), &path);
    source.provider_id = "gemini".into();
    let text = resolve_content_ref(&source, &full).unwrap();
    assert_eq!(text, format!("**Plan**\n\n{long}\n\n**Check**\n\nok"));
    assert!(text.starts_with(&preview));
}

/// Gemini JSONL：`/messages/<i>` 指针按回放后的消息编号解析
#[test]
fn gemini_jsonl_tool_output_resolves_by_replayed_index() {
    use super::super::model::SessionBlock;
    use super::super::providers::gemini;
    use serde_json::json;

    let root = tempdir().unwrap();
    let chats = root.path().join("hash").join("chats");
    std::fs::create_dir_all(&chats).unwrap();
    let path = chats.join("session-1.jsonl");
    let long: String = (1..=20).map(|i| format!("line {i}\n")).collect();
    let lines = [
        json!({ "sessionId": "s1", "projectHash": "h" }),
        json!({ "id": "1", "type": "user", "content": [{ "text": "hi" }] }),
        json!({ "id": "2", "type": "gemini", "content": "", "toolCalls": [
                { "id": "c1", "name": "run_shell_command", "args": { "command": "ls" },
                  "status": "success", "resultDisplay": long }
            ] }),
    ];
    let data: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(&path, data).unwrap();

    let messages = gemini::load_messages(&path).unwrap();
    let full = messages
        .iter()
        .flat_map(|m| &m.blocks)
        .find_map(|b| match b {
            SessionBlock::ToolResult {
                full: Some(full), ..
            } => Some(full.clone()),
            _ => None,
        })
        .expect("长输出应带引用");
    let mut source = file_source(root.path(), &path);
    source.provider_id = "gemini".into();
    assert_eq!(resolve_content_ref(&source, &full).unwrap(), long);
}

#[test]
fn jsonl_ref_reads_line_and_pointer() {
    let (_dir, source, offset, len) = two_line_session();
    // len 含换行与不含换行都接受
    for len in [len, len - 1] {
        let text = resolve_content_ref(&source, &jsonl(offset, len, "/message/s")).unwrap();
        assert_eq!(text, "full");
    }
    let joined = resolve_content_ref(&source, &jsonl(offset, len, "/message/content")).unwrap();
    assert_eq!(joined, "x\ny");
    let first = resolve_content_ref(&source, &jsonl(0, 8, "")).unwrap();
    assert!(first.contains("\"a\": 1"));
}

#[test]
fn jsonl_ref_out_of_bounds_is_rejected() {
    let (_dir, source, offset, len) = two_line_session();
    let err = resolve_content_ref(&source, &jsonl(offset, len + 1, "/message/s")).unwrap_err();
    assert_eq!(err, STALE);
    let err = resolve_content_ref(&source, &jsonl(u64::MAX, 1, "")).unwrap_err();
    assert_eq!(err, STALE);
    let err = resolve_content_ref(&source, &jsonl(0, 0, "")).unwrap_err();
    assert_eq!(err, STALE);
}

#[test]
fn jsonl_ref_partial_line_is_rejected() {
    let (_dir, source, offset, len) = two_line_session();
    // 起点不在行首
    let err = resolve_content_ref(&source, &jsonl(offset + 1, len - 1, "")).unwrap_err();
    assert_eq!(err, STALE);
    // 终点不在行尾
    let err = resolve_content_ref(&source, &jsonl(offset, len - 5, "")).unwrap_err();
    assert_eq!(err, STALE);
    // 跨两行
    let err = resolve_content_ref(&source, &jsonl(0, 8 + len, "")).unwrap_err();
    assert_eq!(err, STALE);
}

#[test]
fn jsonl_ref_pointer_must_resolve_to_text() {
    let (_dir, source, offset, len) = two_line_session();
    let err = resolve_content_ref(&source, &jsonl(offset, len, "/message/n")).unwrap_err();
    assert_eq!(err, NOT_TEXT);
    let err = resolve_content_ref(&source, &jsonl(offset, len, "/message/missing")).unwrap_err();
    assert_eq!(err, STALE);
}

#[test]
fn sidecar_and_file_refs_reject_traversal() {
    let root = tempdir().unwrap();
    let outside = tempdir().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    let session = root.path().join("abc.jsonl");
    std::fs::write(&session, "{}\n").unwrap();
    std::fs::create_dir_all(root.path().join("abc/tool-results")).unwrap();
    std::fs::write(root.path().join("abc/tool-results/out.txt"), "full output").unwrap();
    std::fs::write(
        root.path().join("part.json"),
        "{\"state\":{\"output\":\"ok\"}}",
    )
    .unwrap();
    let source = file_source(root.path(), &session);

    let ok = resolve_content_ref(
        &source,
        &ContentRef::Sidecar {
            rel_path: "tool-results/out.txt".into(),
        },
    )
    .unwrap();
    assert_eq!(ok, "full output");
    let ok = resolve_content_ref(
        &source,
        &ContentRef::File {
            rel_path: "part.json".into(),
            pointer: "/state/output".into(),
        },
    )
    .unwrap();
    assert_eq!(ok, "ok");

    let outside_abs = outside
        .path()
        .join("secret.txt")
        .to_string_lossy()
        .into_owned();
    for rel in [
        "../../etc/passwd",
        "tool-results/../../x",
        outside_abs.as_str(),
        "",
    ] {
        let err = resolve_content_ref(
            &source,
            &ContentRef::Sidecar {
                rel_path: rel.into(),
            },
        )
        .unwrap_err();
        assert_eq!(err, OUTSIDE, "sidecar {rel}");
        let err = resolve_content_ref(
            &source,
            &ContentRef::File {
                rel_path: rel.into(),
                pointer: String::new(),
            },
        )
        .unwrap_err();
        assert_eq!(err, OUTSIDE, "file {rel}");
    }

    #[cfg(target_os = "macos")]
    {
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            root.path().join("abc/tool-results/link.txt"),
        )
        .unwrap();
        let err = resolve_content_ref(
            &source,
            &ContentRef::Sidecar {
                rel_path: "tool-results/link.txt".into(),
            },
        )
        .unwrap_err();
        assert_eq!(err, OUTSIDE);
    }
}

#[test]
fn sqlite_ref_is_scoped_to_whitelist_and_session() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("opencode.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
            "CREATE TABLE part (id TEXT, session_id TEXT, data TEXT);
             INSERT INTO part VALUES ('p1', 'ses_1', '{\"state\":{\"output\":\"hello\"}}');
             INSERT INTO part VALUES ('p2', 'ses_2', '{\"state\":{\"output\":\"other\"}}');
             CREATE TABLE session_part (session_id TEXT, message_id TEXT, ordinal INTEGER, data TEXT);
             INSERT INTO session_part VALUES ('ses_1', 'm:1', 2, '{\"state\":{\"output\":\"matched\"}}');
             INSERT INTO session_part VALUES ('ses_2', 'm2', 2, '{\"state\":{\"output\":\"other\"}}');",
        )
        .unwrap();
    drop(conn);
    let source = ValidatedSource {
        provider_id: "opencode".into(),
        raw: String::new(),
        location: SourceLocation::Sqlite {
            db,
            session_id: "ses_1".into(),
        },
    };
    let sqlite = |table: &str, id: &str, column: &str| ContentRef::Sqlite {
        table: table.into(),
        id: id.into(),
        column: column.into(),
        pointer: "/state/output".into(),
    };
    assert_eq!(
        resolve_content_ref(&source, &sqlite("part", "p1", "data")).unwrap(),
        "hello"
    );
    // 其他会话的行读不到
    assert_eq!(
        resolve_content_ref(&source, &sqlite("part", "p2", "data")).unwrap_err(),
        STALE
    );
    // 表 / 列不在白名单
    assert_eq!(
        resolve_content_ref(&source, &sqlite("session_part", "m:1:2", "data")).unwrap(),
        "matched"
    );
    for id in ["m2:2", "m:1:3", "bad", "m:1:bad"] {
        assert_eq!(
            resolve_content_ref(&source, &sqlite("session_part", id, "data")).unwrap_err(),
            STALE
        );
    }
    assert!(resolve_content_ref(&source, &sqlite("session_part", "m:1:2", "content")).is_err());
    assert!(resolve_content_ref(&source, &sqlite("sqlite_master", "p1", "sql")).is_err());
    assert!(resolve_content_ref(&source, &sqlite("part; DROP TABLE part", "p1", "data")).is_err());
}

#[test]
fn reveal_path_requires_existing_absolute_path() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x").unwrap();
    assert!(resolve_reveal_path(&file.to_string_lossy()).is_ok());
    assert!(resolve_reveal_path("relative/a.txt").is_err());
    assert!(resolve_reveal_path(&dir.path().join("missing").to_string_lossy()).is_err());
}

#[test]
fn paginate_counts_chars() {
    let page = paginate("你好世界abc", Some(2), Some(3));
    assert_eq!(page.text, "世界a");
    assert_eq!(page.total_len, 7);
    assert!(page.truncated);
    assert_eq!(page.next_offset, Some(5));

    let last = paginate("你好世界abc", Some(5), None);
    assert_eq!(last.text, "bc");
    assert!(!last.truncated);
    assert_eq!(last.next_offset, None);
}

#[test]
fn inline_image_decodes_and_enforces_limit() {
    let engine = base64::engine::general_purpose::STANDARD;
    let encoded = engine.encode([1u8, 2, 3, 4]);
    assert_eq!(
        decode_inline_image(&format!("data:image/png;base64,{encoded}"), 1024).unwrap(),
        vec![1, 2, 3, 4]
    );
    let big = engine.encode(vec![0u8; 64]);
    assert_eq!(decode_inline_image(&big, 32).unwrap_err(), TOO_LARGE_IMAGE);
    assert!(decode_inline_image("not base64!!", 1024).is_err());
}

#[test]
fn local_image_checks_extension_dir_and_size() {
    let allowed = tempdir().unwrap();
    let outside = tempdir().unwrap();
    let ok = allowed.path().join("a.png");
    std::fs::write(&ok, vec![0u8; 16]).unwrap();
    let other = outside.path().join("b.png");
    std::fs::write(&other, vec![0u8; 16]).unwrap();
    let dirs = vec![allowed.path().canonicalize().unwrap()];

    let canonical = canonical_local_image(&ok.to_string_lossy()).unwrap();
    assert_eq!(read_local_image(&canonical, &dirs, 1024).unwrap().len(), 16);
    assert_eq!(
        read_local_image(&canonical, &dirs, 8).unwrap_err(),
        TOO_LARGE_IMAGE
    );

    let canonical = canonical_local_image(&other.to_string_lossy()).unwrap();
    assert!(read_local_image(&canonical, &dirs, 1024).is_err());

    let file_url = url::Url::from_file_path(&ok).unwrap().to_string();
    assert!(canonical_local_image(&file_url).is_ok());
    assert!(canonical_local_image("relative.png").is_err());
    assert!(canonical_local_image("/tmp/x.svg").is_err());
    assert!(canonical_local_image("/etc/passwd").is_err());
}
