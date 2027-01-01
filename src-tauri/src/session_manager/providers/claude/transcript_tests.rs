#![cfg(test)]
use super::*;
use serde_json::json;
use tempfile::tempdir;

/// 把记录写成 JSONL 并解析；返回消息与每行的字节偏移（用来校验 ContentRef）。
fn parse_lines(lines: &[Value]) -> (tempfile::TempDir, PathBuf, Vec<SessionMessage>, Vec<u64>) {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    let mut body = String::new();
    let mut offsets = Vec::new();
    for line in lines {
        offsets.push(body.len() as u64);
        body.push_str(&serde_json::to_string(line).unwrap());
        body.push('\n');
    }
    std::fs::write(&path, body).expect("write");
    let messages = load_messages(&path).expect("load");
    (temp, path, messages, offsets)
}

fn user(uuid: &str, content: Value) -> Value {
    json!({
        "type": "user", "uuid": uuid, "timestamp": "2026-10-03T10:00:00Z",
        "message": { "role": "user", "content": content }
    })
}

fn assistant(uuid: &str, msg_id: &str, content: Value) -> Value {
    json!({
        "type": "assistant", "uuid": uuid, "timestamp": "2026-10-03T10:00:01Z",
        "message": { "id": msg_id, "role": "assistant", "model": "claude-opus-5-5", "content": content }
    })
}

fn block_types(message: &SessionMessage) -> Vec<String> {
    serde_json::to_value(&message.blocks)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["type"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn thinking_redacted_and_split_records_merge() {
    let (_t, _p, msgs, _) = parse_lines(&[
        user("u1", json!("hi")),
        {
            let mut v = assistant(
                "a1",
                "msg_1",
                json!([{ "type": "thinking", "thinking": "", "signature": "EuYBCkQ" }]),
            );
            v["thinkingDurationMs"] = json!(3200);
            v
        },
        assistant("a2", "msg_1", json!([{ "type": "text", "text": "answer" }])),
        assistant(
            "a3",
            "msg_2",
            json!([{ "type": "thinking", "thinking": "x".repeat(500), "signature": "s" }]),
        ),
        // 既无正文又无签名的 thinking 直接丢弃
        assistant(
            "a4",
            "msg_3",
            json!([{ "type": "thinking", "thinking": "" }]),
        ),
    ]);
    assert_eq!(msgs.len(), 3, "同 message.id 的拆分记录合并为一条");
    assert_eq!(msgs[1].id.as_deref(), Some("a1"));
    assert_eq!(block_types(&msgs[1]), ["thinking", "text"]);
    assert_eq!(msgs[1].content, "answer", "thinking 不进入 content");
    match &msgs[1].blocks[0] {
        SessionBlock::Thinking {
            text,
            redacted,
            duration_ms,
            full,
            ..
        } => {
            assert!(text.is_empty());
            assert!(*redacted);
            assert_eq!(*duration_ms, Some(3200));
            assert!(full.is_none());
        }
        other => panic!("unexpected {other:?}"),
    }
    match &msgs[2].blocks[0] {
        SessionBlock::Thinking {
            text,
            redacted,
            full,
            ..
        } => {
            assert_eq!(text.chars().count(), THINKING_PREVIEW_CHARS);
            assert!(!*redacted);
            assert!(matches!(
                full,
                Some(ContentRef::Jsonl { pointer, .. }) if pointer == "/message/content/0/thinking"
            ));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn tool_result_images_become_refs() {
    let data = "QUJD".repeat(1000);
    let (_t, path, msgs, offsets) = parse_lines(&[
        user("u1", json!("截个图")),
        assistant(
            "a1",
            "msg_1",
            json!([{ "type": "tool_use", "id": "toolu_1", "name": "mcp__claude-in-chrome__computer", "input": { "action": "screenshot", "tabId": 1 } }]),
        ),
        user(
            "u2",
            json!([{ "type": "tool_result", "tool_use_id": "toolu_1", "content": [
                { "type": "text", "text": "Successfully captured screenshot" },
                { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": data } }
            ]}]),
        ),
        user(
            "u3",
            json!([
                { "type": "text", "text": "看这张图" },
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": data } }
            ]),
        ),
    ]);
    let raw = std::fs::read(&path).unwrap();

    assert_eq!(
        msgs[1].content,
        "[Tool: mcp__claude-in-chrome__computer] claude-in-chrome.computer"
    );
    match &msgs[1].blocks[0] {
        SessionBlock::ToolCall {
            kind,
            server,
            detail,
            ..
        } => {
            assert_eq!(*kind, ToolKind::Mcp);
            assert_eq!(server.as_deref(), Some("claude-in-chrome"));
            assert_eq!(detail.as_deref(), Some("screenshot"));
        }
        other => panic!("unexpected {other:?}"),
    }

    assert_eq!(msgs[2].role, "tool");
    let SessionBlock::ToolResult {
        images, preview, ..
    } = &msgs[2].blocks[0]
    else {
        panic!("expected tool_result");
    };
    assert_eq!(preview, "Successfully captured screenshot");
    assert_eq!(images.len(), 1);
    let image = &images[0];
    assert_eq!(image.media_type, "image/jpeg");
    assert_eq!(image.size, 3000);
    let ImageSource::Inline {
        content:
            ContentRef::Jsonl {
                offset,
                len,
                pointer,
            },
    } = &image.source
    else {
        panic!("expected inline jsonl ref");
    };
    assert_eq!(*offset, offsets[2]);
    assert_eq!(pointer, "/message/content/0/content/1/source/data");
    // 引用能回取：行区间可解析，pointer 指向 base64 原文
    let line: Value =
        serde_json::from_slice(&raw[*offset as usize..*offset as usize + *len as usize]).unwrap();
    assert_eq!(
        line.pointer(pointer).and_then(Value::as_str),
        Some(data.as_str())
    );
    assert!(
        !serde_json::to_string(&msgs).unwrap().contains(&data),
        "不内联 base64"
    );

    // 用户贴图
    assert_eq!(msgs[3].role, "user");
    assert_eq!(block_types(&msgs[3]), ["text", "image"]);
    assert_eq!(msgs[3].content, "看这张图\n\n[Image: image/png 3000]");
    assert_eq!(msgs[3].turn_id.as_deref(), Some("t2"));
}

#[test]
fn edit_diff_is_backfilled_from_structured_patch() {
    let mut result = user(
        "u2",
        json!([{ "type": "tool_result", "tool_use_id": "toolu_e", "content": "The file a.rs has been updated successfully." }]),
    );
    result["toolUseResult"] = json!({
        "filePath": "/p/a.rs",
        "oldString": "x",
        "newString": "y",
        "structuredPatch": [
            { "oldStart": 1, "oldLines": 3, "newStart": 1, "newLines": 4, "lines": [" a", "-b", "+c", "+d", " e"] },
            { "oldStart": 9, "oldLines": 1, "newStart": 10, "newLines": 1, "lines": ["-f", "+g"] }
        ]
    });
    let mut create = user(
        "u4",
        json!([{ "type": "tool_result", "tool_use_id": "toolu_w", "content": "File created successfully at: /p/new.md" }]),
    );
    create["toolUseResult"] = json!({ "type": "create", "filePath": "/p/new.md", "content": "1\n2\n3\n", "structuredPatch": [] });
    let failed = user(
        "u6",
        json!([{ "type": "tool_result", "tool_use_id": "toolu_f", "is_error": true, "content": "String to replace not found" }]),
    );

    let (_t, _p, msgs, _) = parse_lines(&[
        user("u1", json!("改一下")),
        assistant(
            "a1",
            "m1",
            json!([{ "type": "tool_use", "id": "toolu_e", "name": "Edit", "input": { "file_path": "/p/a.rs", "old_string": "b", "new_string": "c\nd" } }]),
        ),
        result,
        assistant(
            "a2",
            "m2",
            json!([{ "type": "tool_use", "id": "toolu_w", "name": "Write", "input": { "file_path": "/p/new.md", "content": "1\n2\n3\n" } }]),
        ),
        create,
        assistant(
            "a3",
            "m3",
            json!([{ "type": "tool_use", "id": "toolu_f", "name": "Edit", "input": { "file_path": "/p/b.rs", "old_string": "q", "new_string": "r" } }]),
        ),
        failed,
    ]);

    let diff_of = |m: &SessionMessage| match &m.blocks[0] {
        SessionBlock::ToolCall { diff, .. } => diff.clone(),
        other => panic!("unexpected {other:?}"),
    };
    let edit = diff_of(&msgs[1]).expect("edit diff");
    assert_eq!(
        (edit.added, edit.removed),
        (3, 2),
        "以 structuredPatch 为准"
    );
    assert_eq!(edit.files[0].path, "/p/a.rs");
    assert_eq!(edit.files[0].op, DiffOp::Update);

    let write = diff_of(&msgs[3]).expect("write diff");
    assert_eq!(write.files[0].op, DiffOp::Add);
    assert_eq!((write.added, write.removed), (3, 0), "新建文件按内容行数");

    assert!(diff_of(&msgs[5]).is_none(), "失败的改动不显示 diff");
    let SessionBlock::ToolResult {
        status, exit_code, ..
    } = &msgs[6].blocks[0]
    else {
        panic!("expected tool_result");
    };
    assert_eq!(*status, ToolStatus::Error);
    assert_eq!(*exit_code, None);
}

#[test]
fn system_reminders_are_stripped_or_marked_injected() {
    let (_t, _p, msgs, _) = parse_lines(&[
            user(
                "u1",
                json!("<system-reminder>\nThe user opened a.rs\n</system-reminder>\n\n修一下这个 bug"),
            ),
            user("u2", json!("<system-reminder>\nonly a reminder\n</system-reminder>")),
            user(
                "u3",
                json!("<task-notification>\n<task-id>t1</task-id>\n<status>completed</status>\n</task-notification>"),
            ),
            user(
                "u4",
                json!([
                    { "type": "tool_result", "tool_use_id": "toolu_x", "content": "ok\n<system-reminder>noise</system-reminder>" },
                    { "type": "text", "text": "<system-reminder>also noise</system-reminder>" }
                ]),
            ),
        ]);
    assert_eq!(msgs.len(), 4);
    assert_eq!(msgs[0].content, "修一下这个 bug");
    assert!(!msgs[0].injected);
    assert_eq!(msgs[0].turn_id.as_deref(), Some("t1"));

    assert!(msgs[1].injected);
    assert!(
        msgs[1].content.starts_with("<system-reminder>"),
        "整条注入时保留原文"
    );
    assert_eq!(msgs[1].turn_id.as_deref(), Some("t1"), "注入内容不开新轮");

    assert!(msgs[2].injected);
    assert_eq!(msgs[2].turn_id.as_deref(), Some("t1"));

    assert_eq!(msgs[3].role, "tool");
    assert_eq!(msgs[3].content, "ok");
    assert!(!msgs[3].injected);
}

#[test]
fn slash_commands_interrupts_and_system_events() {
    let mut boundary = json!({ "type": "system", "subtype": "compact_boundary", "content": "Conversation compacted", "uuid": "s1", "timestamp": "2026-10-03T10:01:00Z" });
    boundary["compactMetadata"] = json!({ "trigger": "manual" });
    let (_t, _p, msgs, _) = parse_lines(&[
            user("u1", json!("第一问")),
            json!({ "type": "pr-link", "prNumber": 128, "prUrl": "https://github.com/o/r/pull/128", "timestamp": "2026-10-03T10:00:02Z" }),
            json!({ "type": "pr-link", "prNumber": 128, "prUrl": "https://github.com/o/r/pull/128", "timestamp": "2026-10-03T10:00:03Z" }),
            json!({ "type": "attachment", "attachment": { "type": "deferred_tools_delta" } }),
            json!({ "type": "user", "isMeta": true, "message": { "role": "user", "content": "<local-command-caveat>Caveat</local-command-caveat>" } }),
            user(
                "u2",
                json!("<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args></command-args>"),
            ),
            boundary,
            json!({ "type": "user", "isCompactSummary": true, "uuid": "u3", "message": { "role": "user", "content": "This session is being continued…" } }),
            user("u4", json!("<local-command-stdout>Compacted </local-command-stdout>")),
            user("u5", json!([{ "type": "text", "text": "[Request interrupted by user for tool use]" }])),
            json!({ "type": "system", "subtype": "stop_hook_summary", "hookErrors": [], "timestamp": "2026-10-03T10:02:00Z" }),
            json!({ "type": "system", "subtype": "stop_hook_summary", "hookErrors": ["notify.sh exited with code 127"], "timestamp": "2026-10-03T10:02:01Z" }),
            json!({ "type": "system", "subtype": "local_command", "uuid": "s2", "content": "<command-name>/status</command-name>\n<command-args>verbose</command-args>" }),
            user("u6", json!("<bash-input>git status</bash-input><bash-stdout>clean</bash-stdout><bash-stderr></bash-stderr>")),
        ]);

    let summary: Vec<(String, String, String, bool, String)> = msgs
        .iter()
        .map(|m| {
            (
                m.role.clone(),
                m.turn_id.clone().unwrap(),
                block_types(m).join(","),
                m.injected,
                m.content.clone(),
            )
        })
        .collect();
    let row = |role: &str, turn: &str, types: &str, injected: bool, content: &str| {
        (
            role.to_string(),
            turn.to_string(),
            types.to_string(),
            injected,
            content.to_string(),
        )
    };
    assert_eq!(
        summary,
        vec![
            row("user", "t1", "text", false, "第一问"),
            row("system", "t1", "event", false, "PR #128"),
            row("user", "t2", "event", false, "/compact"),
            row(
                "system",
                "t2",
                "event",
                false,
                "This session is being continued…"
            ),
            row(
                "user",
                "t2",
                "text",
                true,
                "<local-command-stdout>Compacted </local-command-stdout>"
            ),
            row(
                "user",
                "t2",
                "event",
                false,
                "[Request interrupted by user for tool use]"
            ),
            row(
                "system",
                "t2",
                "event",
                false,
                "notify.sh exited with code 127"
            ),
            row("user", "t3", "event", false, "/status verbose"),
            row(
                "user",
                "t3",
                "tool_call,tool_result",
                false,
                "[Tool: Bash] git status\n\nclean"
            ),
        ]
    );
    let kinds: Vec<EventKind> = msgs
        .iter()
        .filter_map(|m| match m.blocks.first() {
            Some(SessionBlock::Event { kind, .. }) => Some(*kind),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            EventKind::PrLink,
            EventKind::SlashCommand,
            EventKind::Compaction,
            EventKind::Aborted,
            EventKind::Hook,
            EventKind::SlashCommand
        ]
    );
    assert!(matches!(
        &msgs[1].blocks[0],
        SessionBlock::Event { url: Some(url), .. } if url == "https://github.com/o/r/pull/128"
    ));
    assert!(matches!(
        &msgs[8].blocks[0],
        SessionBlock::ToolCall { by_user: true, .. }
    ));
}

#[test]
fn tool_titles_project_into_content() {
    let (_t, _p, msgs, _) = parse_lines(&[assistant(
        "a1",
        "m1",
        json!([
            { "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "rg -n foo src\necho done", "description": "Search foo" } },
            { "type": "tool_use", "id": "t2", "name": "Read", "input": { "file_path": "/p/a.rs", "offset": 10, "limit": 31 } },
            { "type": "tool_use", "id": "t3", "name": "Grep", "input": { "pattern": "foo", "path": "src", "output_mode": "content" } },
            { "type": "tool_use", "id": "t4", "name": "WebSearch", "input": { "query": "tokio util" } },
            { "type": "tool_use", "id": "t5", "name": "TodoWrite", "input": { "todos": [{}, {}] } },
            { "type": "tool_use", "id": "t6", "name": "AskUserQuestion", "input": { "questions": [{ "question": "用哪个版本？" }] } },
            { "type": "tool_use", "id": "t7", "name": "Skill", "input": { "skill": "commit" } },
            { "type": "tool_use", "id": "t8", "name": "Agent", "input": { "description": "Review README", "model": "fable", "prompt": "x" } }
        ]),
    )]);
    assert_eq!(
        msgs[0].content,
        [
            "[Tool: Bash] rg -n foo src…",
            "[Tool: Read] /p/a.rs",
            "[Tool: Grep] foo in src",
            "[Tool: WebSearch] tokio util",
            "[Tool: TodoWrite] 2 项",
            "[Tool: AskUserQuestion] 用哪个版本？",
            "[Tool: Skill] Skill",
            "[Tool: Agent] Review README",
        ]
        .join("\n\n")
    );
    let details: Vec<(ToolKind, Option<String>)> = msgs[0]
        .blocks
        .iter()
        .map(|b| match b {
            SessionBlock::ToolCall { kind, detail, .. } => (*kind, detail.clone()),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(
        details,
        vec![
            (ToolKind::Search, Some("Search foo".to_string())),
            (ToolKind::Read, Some(":10-40".to_string())),
            (ToolKind::Search, Some("content".to_string())),
            (ToolKind::Web, None),
            (ToolKind::Todo, None),
            (ToolKind::Ask, None),
            (ToolKind::Other, Some("commit".to_string())),
            (ToolKind::Agent, Some("fable".to_string())),
        ]
    );
}

#[test]
fn large_tool_results_only_carry_preview_and_refs() {
    let long: String = (1..=200).map(|i| format!("line {i}\n")).collect();
    let mut interrupted = user(
        "u3",
        json!([{ "type": "tool_result", "tool_use_id": "toolu_b", "content": long }]),
    );
    let temp_marker = "__SIDECAR__";
    interrupted["toolUseResult"] = json!({
        "stdout": long, "stderr": "", "interrupted": true,
        "persistedOutputPath": format!("{temp_marker}/tool-results/toolu_b.txt")
    });
    let (temp, _p, msgs, offsets) = {
        // persistedOutputPath 需要真实的附属目录前缀，先算出路径再替换
        let temp = tempdir().expect("tempdir");
        let path = temp.path().join("session.jsonl");
        let sidecar = path.with_extension("");
        // 替换发生在序列化之后，路径要按 JSON 字符串转义（Windows 的反斜杠）
        let sidecar_json = serde_json::to_string(&sidecar.to_string_lossy()).unwrap();
        let sidecar_json = &sidecar_json[1..sidecar_json.len() - 1];
        let lines = [
            user("u1", json!("跑测试")),
            assistant(
                "a1",
                "m1",
                json!([
                    { "type": "tool_use", "id": "toolu_a", "name": "Bash", "input": { "command": "cargo build" } },
                    { "type": "tool_use", "id": "toolu_b", "name": "Bash", "input": { "command": "cargo test", "description": "x".repeat(2000) } }
                ]),
            ),
            {
                let mut v = user(
                    "u2",
                    json!([{ "type": "tool_result", "tool_use_id": "toolu_a", "is_error": true, "content": format!("Exit code 101\n{long}") }]),
                );
                v["timestamp"] = json!("2026-10-03T10:00:13Z");
                v
            },
            interrupted,
        ];
        let mut body = String::new();
        let mut offsets = Vec::new();
        for line in &lines {
            offsets.push(body.len() as u64);
            body.push_str(
                &serde_json::to_string(line)
                    .unwrap()
                    .replace(temp_marker, sidecar_json),
            );
            body.push('\n');
        }
        std::fs::write(&path, body).unwrap();
        let msgs = load_messages(&path).unwrap();
        (temp, path, msgs, offsets)
    };
    let _ = temp;

    let SessionBlock::ToolCall {
        input_full,
        input_total_len,
        input_preview,
        ..
    } = &msgs[1].blocks[1]
    else {
        panic!("expected tool_call");
    };
    assert_eq!(input_preview.chars().count(), INPUT_PREVIEW_CHARS);
    assert!(*input_total_len as usize > INPUT_PREVIEW_CHARS);
    assert!(matches!(
        input_full,
        Some(ContentRef::Jsonl { offset, pointer, .. }) if *offset == offsets[1] && pointer == "/message/content/1/input"
    ));

    let SessionBlock::ToolResult {
        status,
        preview,
        truncated,
        line_count,
        full,
        exit_code,
        duration_ms,
        ..
    } = &msgs[2].blocks[0]
    else {
        panic!("expected tool_result");
    };
    assert_eq!(*status, ToolStatus::Error);
    assert_eq!(*exit_code, Some(101));
    assert_eq!(*duration_ms, Some(12_000));
    assert!(*truncated);
    assert_eq!(*line_count, 201);
    assert_eq!(preview.lines().count(), 12);
    assert!(matches!(
        full,
        Some(ContentRef::Jsonl { offset, pointer, .. }) if *offset == offsets[2] && pointer == "/message/content/0/content"
    ));

    let SessionBlock::ToolResult {
        status,
        full,
        saved_path,
        exit_code,
        ..
    } = &msgs[3].blocks[0]
    else {
        panic!("expected tool_result");
    };
    assert_eq!(*status, ToolStatus::Interrupted);
    assert_eq!(*exit_code, None);
    assert!(saved_path
        .as_deref()
        .unwrap()
        .ends_with("tool-results/toolu_b.txt"));
    assert_eq!(
        full,
        &Some(ContentRef::Sidecar {
            rel_path: "tool-results/toolu_b.txt".to_string()
        })
    );
}

/// 与契约 fixture `tests/fixtures/sessions/claude.messages.json` 同构的会话：
/// 解析结果的「形状」（角色、轮次、注入标记、块类型/kind/status 与字段集合）必须一致。
#[test]
fn output_shape_matches_shared_fixture() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/sessions/claude.messages.json"
    ))
    .unwrap();

    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    let sidecar = path.with_extension("");
    let img = "iVBORw0KGgo".repeat(400);
    let long_err: String = std::iter::once("Exit code 101".to_string())
        .chain((1..=40).map(|i| format!("error line {i}")))
        .collect::<Vec<_>>()
        .join("\n");
    let long_read: String = (1..=40).map(|i| format!("{i:>6}\tline {i}\n")).collect();
    let long_test: String = (1..=231).map(|i| format!("test {i} ... ok\n")).collect();

    let mut ts = 0;
    let mut at = |mut v: Value| {
        ts += 1;
        v["timestamp"] = json!(format!("2026-10-03T10:{:02}:{:02}Z", ts / 60, ts % 60));
        v
    };
    let usage = json!({ "input_tokens": 3, "output_tokens": 214, "cache_read_input_tokens": 18432, "cache_creation_input_tokens": 2048 });
    let ai = |uuid: &str, id: &str, content: Value| {
        let mut v = assistant(uuid, id, content);
        v["message"]["usage"] = usage.clone();
        v["message"]["stop_reason"] = json!("tool_use");
        v
    };
    let result = |uuid: &str, call: &str, content: Value| {
        user(
            uuid,
            json!([{ "type": "tool_result", "tool_use_id": call, "content": content }]),
        )
    };
    let tool = |id: &str, name: &str, input: Value| json!({ "type": "tool_use", "id": id, "name": name, "input": input });

    let mut lines = vec![
            at(user("u01", json!([
                { "type": "text", "text": "cargo build 报错，帮我看看。" },
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": img } }
            ]))),
            at(user("u02", json!("<system-reminder>\nThe user opened src/net/client.rs\n</system-reminder>"))),
            at({
                let mut v = ai("u03", "msg_a", json!([{ "type": "thinking", "thinking": "", "signature": "sig" }]));
                v["thinkingDurationMs"] = json!(3200);
                v
            }),
            at(ai("u03b", "msg_a", json!([{ "type": "text", "text": "我先跑一遍构建。" }]))),
            at(ai("u03c", "msg_a", json!([tool("toolu_01Bash", "Bash", json!({ "command": "cargo build 2>&1 | tail -50", "description": "Build the project" }))]))),
            at({
                let mut v = user("u04", json!([{ "type": "tool_result", "tool_use_id": "toolu_01Bash", "is_error": true, "content": long_err }]));
                v["toolUseResult"] = json!("Error: Exit code 101");
                v
            }),
            at({
                let mut v = ai("u05", "msg_b", json!([{ "type": "thinking", "thinking": "缺少 tokio-util 依赖。", "signature": "sig" }]));
                v["thinkingDurationMs"] = json!(1800);
                v
            }),
            at(ai("u05b", "msg_b", json!([
                tool("toolu_02Read", "Read", json!({ "file_path": "/p/Cargo.toml", "offset": 1, "limit": 40 })),
                tool("toolu_03Grep", "Grep", json!({ "pattern": "tokio_util", "path": "src", "output_mode": "content" }))
            ]))),
            at(result("u06", "toolu_02Read", json!(long_read))),
            at(result("u07", "toolu_03Grep", json!("src/net/client.rs:7:use tokio_util::codec::LinesCodec;"))),
            at(ai("u08", "msg_c", json!([
                { "type": "text", "text": "补上依赖。" },
                tool("toolu_04Edit", "Edit", json!({ "file_path": "/p/Cargo.toml", "old_string": "a", "new_string": "a\nb" })),
                tool("toolu_05Edit", "Edit", json!({ "file_path": "/p/src/net/client.rs", "old_string": "x", "new_string": "y\nz" }))
            ]))),
            at({
                let mut v = result("u09", "toolu_04Edit", json!("The file /p/Cargo.toml has been updated successfully."));
                v["toolUseResult"] = json!({ "filePath": "/p/Cargo.toml", "structuredPatch": [{ "lines": [" a", "+b"] }] });
                v
            }),
            at(result("u0a", "toolu_05Edit", json!("The file /p/src/net/client.rs has been updated successfully."))),
            at(ai("u0b", "msg_d", json!([tool("toolu_06Bash", "Bash", json!({ "command": "cargo build", "description": "Rebuild" }))]))),
            at({
                let mut v = result("u0c", "toolu_06Bash", json!("Finished `dev` profile"));
                v["toolUseResult"] = json!({ "stdout": "Finished `dev` profile", "stderr": "", "interrupted": false });
                v
            }),
            at(ai("u0d", "msg_e", json!([tool("toolu_07Mcp", "mcp__claude-in-chrome__computer", json!({ "action": "screenshot", "tabId": 1820356711 }))]))),
            at(result("u0e", "toolu_07Mcp", json!([
                { "type": "text", "text": "Successfully captured screenshot" },
                { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": img } }
            ]))),
            at(ai("u0f", "msg_f", json!([{ "type": "text", "text": "构建已经通过。" }]))),
            at(json!({ "type": "pr-link", "prNumber": 128, "prUrl": "https://github.com/o/r/pull/128" })),
            at(user("u10", json!("<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args></command-args>"))),
            at(json!({ "type": "system", "subtype": "compact_boundary", "content": "Conversation compacted", "uuid": "s1" })),
            at(json!({ "type": "user", "isCompactSummary": true, "uuid": "u10b", "message": { "role": "user", "content": "Conversation compacted: fixed tokio-util." } })),
            at(user("u11", json!("再把全部测试跑一遍。"))),
            at(ai("u12", "msg_g", json!([
                tool("toolu_08Todo", "TodoWrite", json!({ "todos": [{ "content": "a" }, { "content": "b" }] })),
                tool("toolu_09Agent", "Agent", json!({ "description": "Review README install steps", "subagent_type": "Explore", "model": "fable", "prompt": "Check README." })),
                tool("toolu_10Bash", "Bash", json!({ "command": "cargo test --workspace", "description": "Run all tests", "timeout": 600000 }))
            ]))),
            at(result("u13", "toolu_08Todo", json!("Todos have been modified successfully."))),
            at({
                let mut v = result("u14", "toolu_10Bash", json!(long_test));
                v["toolUseResult"] = json!({
                    "interrupted": true,
                    "persistedOutputPath": format!("{}/tool-results/toolu_10Bash.txt", sidecar.display())
                });
                v
            }),
            at(user("u15", json!([{ "type": "text", "text": "[Request interrupted by user for tool use]" }]))),
            at(json!({ "type": "system", "subtype": "stop_hook_summary", "hookErrors": ["Stop hook failed: notify.sh exited with code 127"] })),
            at(user("u16", json!("继续，把 CHANGELOG 也补一条。"))),
            at(ai("u17", "msg_h", json!([tool("toolu_11Ask", "AskUserQuestion", json!({ "questions": [{ "question": "CHANGELOG 用哪个版本号？" }] }))]))),
            at(result("u18", "toolu_11Ask", json!("User has answered your questions."))),
            at(ai("u19", "msg_i", json!([
                tool("toolu_12Web", "WebFetch", json!({ "url": "https://keepachangelog.com/en/1.1.0/", "prompt": "Summarize" })),
                tool("toolu_13Write", "Write", json!({ "file_path": "/p/CHANGELOG.md", "content": "# Changelog\n\n## [0.3.2]\n" }))
            ]))),
            at(result("u1a", "toolu_12Web", json!("Added, Changed, Fixed."))),
            at({
                let mut v = result("u1b", "toolu_13Write", json!("File created successfully at: /p/CHANGELOG.md"));
                v["toolUseResult"] = json!({ "type": "create", "filePath": "/p/CHANGELOG.md", "structuredPatch": [] });
                v
            }),
            at(ai("u1c", "msg_j", json!([{ "type": "text", "text": "已新增 0.3.2 条目。" }]))),
        ];
    // 噪声记录：应被跳过
    lines.insert(
        1,
        json!({ "type": "attachment", "attachment": { "type": "deferred_tools_delta" } }),
    );
    lines.push(json!({ "type": "custom-title", "customTitle": "x" }));
    lines.push(json!({ "type": "last-prompt", "lastPrompt": "x" }));

    let body: String = lines
        .iter()
        .map(|l| serde_json::to_string(l).unwrap() + "\n")
        .collect();
    std::fs::write(&path, body).unwrap();
    let parsed = serde_json::to_value(load_messages(&path).unwrap()).unwrap();

    /// 形状：角色、轮次、注入标记、有无 id/meta，以及每个块的类型、判别值和字段集合
    fn shape(messages: &Value) -> Vec<Value> {
        messages
                .as_array()
                .unwrap()
                .iter()
                .map(|m| {
                    let blocks: Vec<Value> = m["blocks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|b| {
                            let mut keys: Vec<&str> =
                                b.as_object().unwrap().keys().map(String::as_str).collect();
                            keys.sort_unstable();
                            json!({
                                "type": b["type"], "kind": b["kind"], "status": b["status"],
                                "rawName": b["rawName"], "redacted": b["redacted"], "keys": keys,
                                "full": b["full"]["kind"], "imageKinds": b["images"].as_array().map(|i| i.len()),
                                "diffOp": b["diff"]["files"][0]["op"],
                            })
                        })
                        .collect();
                    json!({
                        "role": m["role"], "turnId": m["turnId"], "injected": m.get("injected"),
                        "hasId": m.get("id").is_some(), "hasMeta": m.get("meta").is_some(),
                        "blocks": blocks,
                    })
                })
                .collect()
    }

    let expected = shape(&fixture);
    let actual = shape(&parsed);
    assert_eq!(actual.len(), expected.len(), "消息条数");
    for (i, (a, e)) in actual.iter().zip(&expected).enumerate() {
        assert_eq!(a, e, "第 {i} 条消息形状不一致");
    }

    // 回填与配对
    let messages: Vec<SessionMessage> = serde_json::from_value(parsed).unwrap();
    let call_ids: HashSet<&str> = messages
        .iter()
        .flat_map(|m| &m.blocks)
        .filter_map(|b| match b {
            SessionBlock::ToolCall { id, .. } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    for block in messages.iter().flat_map(|m| &m.blocks) {
        if let SessionBlock::ToolResult { call_id, .. } = block {
            assert!(call_ids.contains(call_id.as_str()), "{call_id} 未配对");
        }
    }
    // FyAgent retains the compatibility text projection alongside typed blocks.
    assert!(messages
        .iter()
        .all(|m| m.content == crate::session_manager::model::project_content(&m.blocks)));
}
