#![cfg(test)]
use super::*;
use tempfile::tempdir;

#[test]
fn delete_session_removes_main_file_and_sidecar_directory() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("abc123-session.jsonl");
    let sidecar = temp.path().join("abc123-session");
    let subagents = sidecar.join("subagents");
    let tool_results = sidecar.join("tool-results");

    std::fs::create_dir_all(&subagents).expect("create subagents");
    std::fs::create_dir_all(&tool_results).expect("create tool-results");
    std::fs::write(subagents.join("agent-1.jsonl"), "{}").expect("write subagent");
    std::fs::write(tool_results.join("tool-1.txt"), "result").expect("write tool result");
    std::fs::write(
            &path,
            concat!(
                "{\"sessionId\":\"session-123\",\"cwd\":\"/tmp/project\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"message\":{\"role\":\"user\",\"content\":\"hello\"},\"timestamp\":\"2026-03-06T10:01:00Z\"}\n"
            ),
        )
        .expect("write session");

    delete_session(temp.path(), &path, "session-123").expect("delete session");

    assert!(!path.exists());
    assert!(!sidecar.exists());
}

#[test]
fn load_messages_tool_use_shows_as_assistant() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"Write\",\"input\":{\"file_path\":\"a.txt\"}}]},\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"toolu_1\",\"content\":\"File written\"}]},\"timestamp\":\"2026-03-06T10:00:01Z\"}\n",
            ),
        )
        .expect("write");

    let msgs = load_messages(&path).expect("load");
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, "assistant");
    assert!(msgs[0].content.contains("[Tool: Write]"));
    assert_eq!(msgs[1].role, "tool");
    assert_eq!(msgs[1].content, "File written");
}

#[test]
fn load_messages_mixed_text_and_tool_use() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            "{\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"Let me help.\"},{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"Read\",\"input\":{}}]},\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
        )
        .expect("write");

    let msgs = load_messages(&path).expect("load");
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].role, "assistant");
    assert!(msgs[0].content.contains("Let me help."));
    assert!(msgs[0].content.contains("[Tool: Read]"));
}

#[test]
fn load_messages_mixed_user_tool_result_and_text_stays_user() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
            &path,
            "{\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"toolu_1\",\"content\":\"result\"},{\"type\":\"text\",\"text\":\"Please continue\"}]},\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
        )
        .expect("write");

    let msgs = load_messages(&path).expect("load");
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].role, "user");
    assert!(msgs[0].content.contains("Please continue"));
}

/// 审查 #7825 的复现：会话文件暂时读不了（权限），恢复后文件没变也要重新出现在列表里
#[cfg(target_os = "macos")]
#[test]
fn scan_recovers_session_after_read_permission_returns() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session-perm.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"sessionId\":\"session-perm\",\"cwd\":\"/tmp/project\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hello\"},\"sessionId\":\"session-perm\",\"timestamp\":\"2026-03-06T10:01:00Z\"}\n",
            ),
        )
        .expect("write");
    let cache = FileParseCache::new();

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    if std::fs::read(&path).is_ok() {
        // 以 root 运行时权限不起作用，这个场景复现不了
        return;
    }
    assert!(cache.scan(vec![path.clone()], scan_session_file).is_empty());

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    let sessions = cache.scan(vec![path], scan_session_file);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session_id, "session-perm");
}

#[test]
fn parse_session_uses_first_user_message_as_title() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session-abc.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"sessionId\":\"session-abc\",\"cwd\":\"/tmp/project\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"How do I deploy?\"},\"sessionId\":\"session-abc\",\"timestamp\":\"2026-03-06T10:01:00Z\"}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"Here is how...\"},\"timestamp\":\"2026-03-06T10:02:00Z\"}\n",
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("How do I deploy?"));
    assert_eq!(
        meta.resume_command.as_deref(),
        Some("claude --resume session-abc")
    );
}

#[test]
fn parse_session_suppresses_unsafe_resume_commands() {
    let temp = tempdir().expect("tempdir");
    for (index, session_id) in [
        "x; /usr/bin/touch /tmp/fyagent-claude-session-id-injection #",
        "session & calc.exe & rem",
        "--dangerously-bypass-approvals-and-sandbox",
    ]
    .into_iter()
    .enumerate()
    {
        let path = temp.path().join(format!("hostile-session-{index}.jsonl"));
        let line = serde_json::json!({
            "sessionId": session_id,
            "cwd": "/tmp/project",
            "timestamp": "2026-03-06T10:00:00Z"
        });
        std::fs::write(&path, format!("{line}\n")).expect("write session");

        let meta = parse_session(&path).expect("parse session");
        assert_eq!(meta.resume_command, None, "unsafe id: {session_id}");
    }
}

#[test]
fn parse_session_custom_title_overrides_first_message() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session-def.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"sessionId\":\"session-def\",\"cwd\":\"/tmp/project\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"fix something\"},\"sessionId\":\"session-def\",\"timestamp\":\"2026-03-06T10:01:00Z\"}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"Done.\"},\"timestamp\":\"2026-03-06T10:02:00Z\"}\n",
                "{\"type\":\"custom-title\",\"customTitle\":\"fix-login-bug\",\"sessionId\":\"session-def\"}\n",
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("fix-login-bug"));
}

#[test]
fn parse_session_falls_back_to_dir_basename() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session-ghi.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"sessionId\":\"session-ghi\",\"cwd\":\"/tmp/my-project\",\"timestamp\":\"2026-03-06T10:00:00Z\"}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"Hello\"},\"timestamp\":\"2026-03-06T10:01:00Z\"}\n",
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    // No user message and no custom-title → falls back to dir basename
    assert_eq!(meta.title.as_deref(), Some("my-project"));
}

#[test]
fn parse_session_truncates_long_title() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session-trunc.jsonl");
    let long_msg = "a".repeat(200);
    std::fs::write(
            &path,
            format!(
                "{{\"sessionId\":\"session-trunc\",\"cwd\":\"/tmp/p\",\"timestamp\":\"2026-03-06T10:00:00Z\"}}\n\
                 {{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{long_msg}\"}},\"sessionId\":\"session-trunc\",\"timestamp\":\"2026-03-06T10:01:00Z\"}}\n",
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    let title = meta.title.unwrap();
    assert!(title.len() <= TITLE_MAX_CHARS + 3); // +3 for "..."
    assert!(title.ends_with("..."));
}

#[test]
fn parse_session_new_format_with_snapshot() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session-new.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"type\":\"file-history-snapshot\",\"messageId\":\"msg-1\",\"snapshot\":{},\"isSnapshotUpdate\":false}\n",
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"请帮我重构这个函数\"},\"sessionId\":\"session-new\",\"timestamp\":\"2026-03-06T10:00:00Z\",\"cwd\":\"/tmp/project\"}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"OK\"},\"timestamp\":\"2026-03-06T10:01:00Z\",\"cwd\":\"/tmp/project\"}\n",
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("请帮我重构这个函数"));
}

#[test]
fn parse_session_skips_command_caveat_and_slash_commands() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("session-clear.jsonl");
    std::fs::write(
            &path,
            concat!(
                "{\"type\":\"file-history-snapshot\",\"messageId\":\"msg-1\",\"snapshot\":{},\"isSnapshotUpdate\":false}\n",
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"<local-command-caveat>Caveat: The messages below were generated by the user while running local commands.</local-command-caveat>\"},\"sessionId\":\"session-clear\",\"timestamp\":\"2026-03-06T10:00:00Z\",\"cwd\":\"/tmp/project\"}\n",
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"<command-name>/clear</command-name>\\n<command-message>clear</command-message>\"},\"sessionId\":\"session-clear\",\"timestamp\":\"2026-03-06T10:00:01Z\",\"cwd\":\"/tmp/project\"}\n",
                "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":\"Done.\"},\"timestamp\":\"2026-03-06T10:00:02Z\",\"cwd\":\"/tmp/project\"}\n",
                "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"帮我看看工作区的改动\"},\"sessionId\":\"session-clear\",\"timestamp\":\"2026-03-06T10:01:00Z\",\"cwd\":\"/tmp/project\"}\n",
            ),
        )
        .expect("write");

    let meta = parse_session(&path).unwrap();
    assert_eq!(meta.title.as_deref(), Some("帮我看看工作区的改动"));
}

#[test]
fn workflow_journal_log_is_excluded_from_sessions() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("journal.jsonl");
    std::fs::write(
        &path,
        "{\"type\":\"started\",\"key\":\"k\",\"agentId\":\"a\"}\n",
    )
    .expect("write");

    assert!(is_agent_session(&path));
}

#[test]
fn agent_session_files_are_still_excluded() {
    let temp = tempdir().expect("tempdir");
    let path = temp.path().join("agent-abc123.jsonl");
    std::fs::write(&path, "{\"type\":\"user\",\"isSidechain\":true}\n").expect("write");

    assert!(is_agent_session(&path));
}

#[test]
fn real_session_file_is_not_excluded() {
    let temp = tempdir().expect("tempdir");
    let path = temp
        .path()
        .join("8f8e7c8e-0000-0000-0000-000000000000.jsonl");
    std::fs::write(
        &path,
        "{\"sessionId\":\"8f8e7c8e-0000-0000-0000-000000000000\"}\n",
    )
    .expect("write");

    assert!(!is_agent_session(&path));
}
