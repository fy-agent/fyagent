#![cfg(test)]
use super::*;
use serde_json::json;

#[test]
fn line_change_counts_ignores_shared_context() {
    assert_eq!(line_change_counts("a\nb\nc", "a\nb\nx\nc"), (1, 0));
    assert_eq!(line_change_counts("a\nb", "a\nc\nd"), (2, 1));
    assert_eq!(line_change_counts("", "x\ny"), (2, 0));
    assert_eq!(line_change_counts("same", "same"), (0, 0));
}

fn kind(source: ToolSource, name: &str) -> ToolKind {
    normalize_tool(source, name, None).kind
}

#[test]
fn normalize_tool_claude() {
    use ToolKind::*;
    let cases = [
        ("Bash", Shell),
        ("Read", Read),
        ("Grep", Search),
        ("Glob", Search),
        ("ToolSearch", Search),
        ("Edit", Edit),
        ("MultiEdit", Edit),
        ("NotebookEdit", Edit),
        ("Write", Write),
        ("WebFetch", Web),
        ("WebSearch", Web),
        ("Agent", Agent),
        ("Task", Agent),
        ("AskUserQuestion", Ask),
        ("TodoWrite", Todo),
        ("Skill", Other),
        ("EnterWorktree", Other),
    ];
    for (name, expected) in cases {
        assert_eq!(kind(ToolSource::Claude, name), expected, "{name}");
    }
    assert_eq!(
        normalize_tool(ToolSource::Claude, "mcp__claude-in-chrome__computer", None),
        NormalizedTool::mcp("claude-in-chrome")
    );
}

#[test]
fn normalize_tool_codex() {
    use ToolKind::*;
    for (name, expected) in [
        ("exec", Shell),
        ("exec_command", Shell),
        ("write_stdin", Shell),
        ("read_file", Read),
        ("apply_patch", Edit),
        ("write_file", Write),
        ("web_search", Web),
        ("web.search", Web),
        ("spawn_agent", Agent),
        ("request_user_input_async", Ask),
        ("update_plan", Todo),
        ("sleep", Other),
        ("js", Other),
    ] {
        assert_eq!(kind(ToolSource::Codex, name), expected, "{name}");
    }
    // namespace 以 mcp__ 开头 → MCP，server 去前缀
    assert_eq!(
        normalize_tool(ToolSource::Codex, "js", Some("mcp__cua_repl")),
        NormalizedTool::mcp("cua_repl")
    );
    // 非 MCP namespace 不影响
    assert_eq!(kind(ToolSource::Codex, "sleep"), Other);
    assert_eq!(
        normalize_tool(ToolSource::Codex, "send_message", Some("collaboration")).kind,
        Agent
    );
}

#[test]
fn normalize_tool_gemini_opencode_pi_generic() {
    use ToolKind::*;
    assert_eq!(kind(ToolSource::Gemini, "run_shell_command"), Shell);
    assert_eq!(kind(ToolSource::Gemini, "read_many_files"), Read);
    assert_eq!(kind(ToolSource::Gemini, "list_directory"), Search);
    assert_eq!(kind(ToolSource::Gemini, "replace"), Edit);
    assert_eq!(kind(ToolSource::Gemini, "google_web_search"), Web);
    assert_eq!(kind(ToolSource::Gemini, "write_todos"), Todo);
    assert_eq!(
        normalize_tool(ToolSource::Gemini, "github/search_issues", None),
        NormalizedTool::mcp("github")
    );

    assert_eq!(kind(ToolSource::OpenCode, "bash"), Shell);
    assert_eq!(kind(ToolSource::OpenCode, "ast_grep_search"), Search);
    assert_eq!(kind(ToolSource::OpenCode, "patch"), Edit);
    assert_eq!(kind(ToolSource::OpenCode, "background_output"), Agent);
    assert_eq!(kind(ToolSource::OpenCode, "question"), Ask);
    assert_eq!(kind(ToolSource::OpenCode, "todowrite"), Todo);
    assert_eq!(kind(ToolSource::OpenCode, "invalid"), Other);
    assert_eq!(
        normalize_tool(ToolSource::OpenCode, "context7_resolve-library-id", None),
        NormalizedTool::mcp("context7")
    );

    assert_eq!(kind(ToolSource::Pi, "bashExecution"), Shell);
    assert_eq!(kind(ToolSource::Pi, "ls"), Search);
    assert_eq!(kind(ToolSource::Pi, "fetch"), Web);
    assert_eq!(kind(ToolSource::Pi, "custom"), Other);

    assert_eq!(kind(ToolSource::Generic, "terminal"), Shell);
    assert_eq!(kind(ToolSource::Generic, "read_file"), Read);
    assert_eq!(kind(ToolSource::Generic, "search_files"), Search);
    assert_eq!(kind(ToolSource::Generic, "web_search"), Web);
    assert_eq!(kind(ToolSource::Generic, "patch"), Edit);
    assert_eq!(kind(ToolSource::Generic, "write_file"), Write);
    assert_eq!(kind(ToolSource::Generic, "vision_analyze"), Other);
}

#[test]
fn split_mcp_name_requires_server_and_tool() {
    assert_eq!(split_mcp_name("mcp__slack__post"), Some(("slack", "post")));
    assert_eq!(split_mcp_name("mcp__slack"), None);
    assert_eq!(split_mcp_name("mcp____x"), None);
    assert_eq!(split_mcp_name("Bash"), None);
}

#[test]
fn refine_shell_kind_detects_search_programs() {
    assert_eq!(refine_shell_kind("rg -n foo src"), ToolKind::Search);
    assert_eq!(
        refine_shell_kind("/usr/bin/find . -name x"),
        ToolKind::Search
    );
    assert_eq!(refine_shell_kind("cargo build"), ToolKind::Shell);
    assert_eq!(refine_shell_kind(""), ToolKind::Shell);
    assert_eq!(kind_from_codex_parsed_cmd("read"), Some(ToolKind::Read));
    assert_eq!(kind_from_codex_parsed_cmd("list"), Some(ToolKind::Search));
    assert_eq!(kind_from_codex_parsed_cmd("unknown"), None);
}

#[test]
fn preview_keeps_short_text_untouched() {
    let p = preview("a\nb\n");
    assert_eq!(p.text, "a\nb");
    assert_eq!((p.total_len, p.line_count, p.truncated), (4, 2, false));

    let empty = preview("");
    assert_eq!(
        (empty.text.as_str(), empty.line_count, empty.truncated),
        ("", 0, false)
    );
}

#[test]
fn preview_cuts_at_line_limit() {
    let exact: String = (1..=12).map(|i| format!("l{i}\n")).collect();
    let p = preview(&exact);
    assert!(!p.truncated, "恰好 12 行不算截断");
    assert_eq!(p.line_count, 12);

    let over: String = (1..=13).map(|i| format!("l{i}\n")).collect();
    let p = preview(&over);
    assert!(p.truncated);
    assert_eq!(p.text.lines().count(), PREVIEW_LINES);
    assert!(p.text.ends_with("l12"));
    assert_eq!(p.line_count, 13);
}

#[test]
fn preview_cuts_at_char_limit_on_char_boundary() {
    let exact = "字".repeat(PREVIEW_CHARS);
    let p = preview(&exact);
    assert!(!p.truncated);
    assert_eq!(p.total_len as usize, PREVIEW_CHARS);

    let over = "字".repeat(PREVIEW_CHARS + 1);
    let p = preview(&over);
    assert!(p.truncated);
    assert_eq!(p.text.chars().count(), PREVIEW_CHARS);
    assert_eq!(p.total_len as usize, PREVIEW_CHARS + 1);
    assert_eq!(p.line_count, 1);

    let p = preview_chars("abcdef", 3);
    assert_eq!((p.text.as_str(), p.truncated), ("abc", true));
}

#[test]
fn titles_are_single_line_and_bounded() {
    assert_eq!(title_shell("cargo build"), "cargo build");
    assert_eq!(title_shell("cd a\ncargo test"), "cd a…");
    let long = "x".repeat(TITLE_CHARS + 5);
    let t = title_shell(&long);
    assert_eq!(t.chars().count(), TITLE_CHARS + 1);
    assert!(t.ends_with('…'));

    assert_eq!(
        title_read("/a/b.rs", Some(10), Some(31)),
        ("/a/b.rs".to_string(), Some(":10-40".to_string()))
    );
    assert_eq!(title_read("/a/b.rs", None, None).1, None);
    assert_eq!(title_search("foo", Some("src")), "foo in src");
    assert_eq!(title_search("foo", None), "foo");
    assert_eq!(title_web(&["a", "b"]), "a, b");
    assert_eq!(title_mcp("slack", "post"), "slack.post");
    assert_eq!(title_todo(3), "3 项");
    assert_eq!(
        first_string_field(&json!({"n": 1, "q": "", "url": "https://x"})),
        Some("https://x".to_string())
    );
    assert_eq!(estimate_base64_size(8), 6);
}

#[test]
fn title_from_input_covers_each_kind() {
    use ToolKind::*;
    let t = |kind, name: &str, input: Value| title_from_input(kind, name, None, &input);
    assert_eq!(
        t(
            Shell,
            "bash",
            json!({"command": "ls -la", "description": "List"})
        ),
        ("ls -la".into(), Some("List".into()))
    );
    assert_eq!(
        t(
            Read,
            "read",
            json!({"filePath": "/a.rs", "offset": 10, "limit": 31})
        ),
        ("/a.rs".into(), Some(":10-40".into()))
    );
    assert_eq!(
        t(Read, "read_many_files", json!({"paths": ["a", "b"]})).0,
        "a, b"
    );
    assert_eq!(
        t(Search, "grep", json!({"pattern": "foo", "path": "src"})).0,
        "foo in src"
    );
    assert_eq!(
        t(Search, "list_directory", json!({"dir_path": "/p"})).0,
        "/p"
    );
    assert_eq!(t(Edit, "edit", json!({"file_path": "/p/a"})).0, "/p/a");
    assert_eq!(
        t(Web, "webfetch", json!({"url": "https://x"})).0,
        "https://x"
    );
    assert_eq!(
        t(
            Agent,
            "task",
            json!({"description": "Find", "subagent_type": "explore"})
        ),
        ("Find".into(), Some("explore".into()))
    );
    assert_eq!(
        t(
            Ask,
            "question",
            json!({"questions": [{"question": "删吗？"}]})
        )
        .0,
        "删吗？"
    );
    assert_eq!(t(Todo, "todowrite", json!({"todos": [1, 2]})).0, "2 项");
    assert_eq!(
        t(Other, "skill", json!({"name": "commit"})),
        ("skill".into(), Some("commit".into()))
    );
    assert_eq!(t(Shell, "bash", json!({})).0, "");
    assert_eq!(
        title_from_input(
            Mcp,
            "context7_resolve-library-id",
            Some("context7"),
            &json!({})
        )
        .0,
        "context7.resolve-library-id"
    );
}

#[test]
fn diff_helpers_count_lines() {
    assert_eq!(
        count_diff_lines("--- a\n+++ b\n@@\n-x\n+y\n+z\n ctx"),
        (2, 1)
    );
    assert_eq!(count_diff_lines(" 10 a\n-11 x\n+11 y"), (1, 1));

    let edit = diff_from_input(
            ToolKind::Edit,
            &json!({"path": "/a", "edits": [{"oldText": "a\nb", "newText": "c"}, {"oldText": "d", "newText": "e\nf"}]}),
        )
        .unwrap();
    assert_eq!((edit.added, edit.removed), (3, 3));
    let write = diff_from_input(
        ToolKind::Write,
        &json!({"file_path": "/a", "content": "1\n2\n"}),
    )
    .unwrap();
    assert_eq!(
        (write.added, write.removed, write.files[0].op),
        (2, 0, DiffOp::Add)
    );
    assert!(diff_from_input(ToolKind::Edit, &json!({"path": "/a"})).is_none());
}

#[test]
fn arguments_and_turns() {
    assert_eq!(parse_arguments(&json!("{\"a\":1}")), json!({"a": 1}));
    assert_eq!(parse_arguments(&json!("not json")), json!("not json"));
    assert_eq!(parse_arguments(&json!("42")), json!("42"));

    let msg = |role: &str, injected: bool, blocks: Vec<SessionBlock>| SessionMessage {
        role: role.into(),
        injected,
        blocks,
        ..SessionMessage::default()
    };
    let q = || vec![SessionBlock::text("q")];
    let by_user = tool_call_block(ToolSource::Pi, "u1", "bash", &json!({}), || None);
    let mut messages = vec![
        msg("system", false, q()),
        msg("user", false, q()),
        msg("assistant", false, q()),
        msg("user", true, q()),
        // 中断、用户自己跑的命令不开新轮
        msg(
            "user",
            false,
            vec![SessionBlock::event(EventKind::Aborted, None, None)],
        ),
        msg("user", false, vec![by_user]),
        msg("user", false, q()),
        msg(
            "user",
            false,
            vec![SessionBlock::event(
                EventKind::SlashCommand,
                Some("/compact".into()),
                None,
            )],
        ),
    ];
    assign_turn_ids(&mut messages);
    let turns: Vec<_> = messages
        .iter()
        .map(|m| m.turn_id.clone().unwrap())
        .collect();
    assert_eq!(turns, ["t0", "t1", "t1", "t1", "t1", "t1", "t2", "t3"]);
}
