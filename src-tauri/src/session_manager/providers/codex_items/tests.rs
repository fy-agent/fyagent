#![cfg(test)]
use super::*;
use serde_json::json;

#[test]
fn str_borrows_unescaped_strings() {
    #[derive(Deserialize)]
    struct Probe<'a> {
        #[serde(borrow)]
        a: Option<Str<'a>>,
        #[serde(borrow)]
        b: Option<Str<'a>>,
    }
    let raw = r#"{"a":"plain","b":"line\nbreak"}"#;
    let probe: Probe = serde_json::from_str(raw).unwrap();
    assert!(matches!(probe.a.unwrap().0, Cow::Borrowed("plain")));
    assert!(matches!(probe.b.unwrap().0, Cow::Owned(ref s) if s == "line\nbreak"));
}

#[test]
fn contents_accepts_string_or_items() {
    let text: Contents = serde_json::from_str(r#""hi""#).unwrap();
    assert_eq!(text.joined_text("\n"), "hi");
    assert_eq!(text.text_pointer("/payload/output"), "/payload/output");

    let items: Contents = serde_json::from_str(
            r#"[{"type":"input_text","text":"a"},{"type":"input_image","image_url":"data:x"},{"type":"input_text","text":"b"}]"#,
        )
        .unwrap();
    assert_eq!(items.joined_text("\n"), "a\nb");
    assert_eq!(items.text_pointer("/payload/output"), "/payload/output");

    let single: Contents = serde_json::from_str(
        r#"[{"type":"input_image","image_url":"x"},{"type":"input_text","text":"a"}]"#,
    )
    .unwrap();
    assert_eq!(
        single.text_pointer("/payload/output"),
        "/payload/output/1/text"
    );
}

#[test]
fn strip_output_header_variants() {
    let h = strip_output_header("Script completed\nWall time 0.5 seconds\nOutput:\nhello\n");
    assert_eq!(
        (h.body, h.duration_ms, h.failed),
        ("hello\n", Some(500), false)
    );

    let h = strip_output_header(
            "Chunk ID: ab12\nWall time: 0.0012 seconds\nProcess exited with code 2\nOriginal token count: 5\nOutput:\nboom",
        );
    assert_eq!(
        (h.body, h.exit_code, h.duration_ms),
        ("boom", Some(2), Some(1))
    );

    let h = strip_output_header("Exit code: 0\nWall time: 0.2 seconds\nOutput:\nSuccess.");
    assert_eq!((h.body, h.exit_code), ("Success.", Some(0)));

    let h = strip_output_header("Script failed\nWall time 1 seconds\nOutput:\n");
    assert!(h.failed);
    assert_eq!(h.body, "");

    // 不是输出头：原样保留
    let plain = "Wall time is a nice phrase\nOutput:\nx";
    assert_eq!(strip_output_header(plain).body, plain);
    assert_eq!(strip_output_header("file1\nfile2").body, "file1\nfile2");
}

#[test]
fn exec_script_extracts_cmds_workdir_and_mcp() {
    let script = parse_exec_script(
            "const r = await tools.exec_command({cmd:\"rg -n \\\"--legacy\\\" docs\", workdir:\"/p\"});\nconst s = await tools.exec_command({\"cmd\":\"ls\"});",
        );
    assert_eq!(script.cmds, vec!["rg -n \"--legacy\" docs", "ls"]);
    assert_eq!(script.workdir.as_deref(), Some("/p"));
    let (kind, title) = exec_title(&script, "");
    assert_eq!(kind, ToolKind::Search);
    assert_eq!(title, "rg -n \"--legacy\" docs…");

    let mcp = parse_exec_script("text(await tools.mcp__codex_app__list_projects({}));");
    assert_eq!(
        mcp.mcp,
        Some(("codex_app".to_string(), "list_projects".to_string()))
    );
    assert_eq!(
        exec_title(&mcp, ""),
        (ToolKind::Mcp, "codex_app.list_projects".to_string())
    );

    // D12：都取不到 → JS 源首行
    let js = "const x = 1;\ntext(x);";
    assert_eq!(
        exec_title(&parse_exec_script(js), js),
        (ToolKind::Shell, "const x = 1;…".to_string())
    );
}

#[test]
fn command_from_value_unwraps_shell() {
    assert_eq!(
        command_from_value(&json!(["/bin/zsh", "-lc", "cargo test"])),
        "cargo test"
    );
    assert_eq!(command_from_value(&json!(["ls", "-la"])), "ls -la");
    assert_eq!(
        command_from_value(&json!("/bin/bash -lc 'echo hi'")),
        "echo hi"
    );
    assert!(same_command("git  status", "git status"));
    assert!(!same_command("git status", "ls"));
}

#[test]
fn apply_patch_counts_ignore_minus_lines_in_added_files_and_after_end() {
    let files = parse_apply_patch(
            "*** Begin Patch\n*** Add File: a.md\n+# A\n- missing plus\n*** Update File: b.md\n@@\n-old\n+new\n*** End Patch\n- trailing\n+trailing",
        );
    assert_eq!(
        files
            .iter()
            .map(|f| (f.added, f.removed))
            .collect::<Vec<_>>(),
        vec![(1, 0), (1, 1)]
    );
    assert!(apply_patch_rejected(
        "apply_patch verification failed: invalid hunk"
    ));
    assert!(apply_patch_rejected("patch rejected by user"));
    assert!(!apply_patch_rejected(
        "Success. Updated the following files:\nM a.md"
    ));
}

#[test]
fn apply_patch_and_unified_diff_counts() {
    let files = parse_apply_patch(
            "*** Begin Patch\n*** Update File: a.rs\n@@\n-old\n+new\n+more\n*** Add File: b.rs\n+x\n*** Delete File: c.rs\n*** End Patch",
        );
    assert_eq!(files.len(), 3);
    assert_eq!(
        (files[0].op, files[0].added, files[0].removed),
        (DiffOp::Update, 2, 1)
    );
    assert_eq!((files[1].op, files[1].added), (DiffOp::Add, 1));
    assert_eq!(files[2].op, DiffOp::Delete);
    let diff = diff_summary(files, None);
    assert_eq!((diff.added, diff.removed), (3, 1));
    assert_eq!(diff_kind(&diff), ToolKind::Edit);
    assert_eq!(diff_title(&diff), "a.rs 等 3 个文件");

    assert_eq!(
        count_diff_lines("--- a\n+++ b\n@@\n-x\n+y\n+z\n ctx"),
        (2, 1)
    );
}

#[test]
fn data_url_becomes_inline_image() {
    let span = JsonlSpan {
        offset: 10,
        len: 20,
    };
    let image = image_from_url("data:image/jpeg;base64,AAAABBBB", span, "/p".to_string()).unwrap();
    assert_eq!(image.media_type, "image/jpeg");
    assert_eq!(image.size, 6);
    assert!(matches!(
        image.source,
        ImageSource::Inline {
            content: ContentRef::Jsonl {
                offset: 10,
                len: 20,
                ..
            }
        }
    ));
    assert!(image_from_url("https://x/y.png", span, String::new()).is_none());
    assert!(matches!(
        image_from_url("file:///tmp/a.png", span, String::new()).unwrap().source,
        ImageSource::LocalFile { ref path } if path == "/tmp/a.png"
    ));
    assert_eq!(escape_pointer_token("/a/b~c"), "~1a~1b~0c");
}
