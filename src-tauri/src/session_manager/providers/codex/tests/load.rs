#![cfg(test)]
use super::*;

#[test]
fn load_messages_maps_messages_and_injections() {
    let (_tmp, path, msgs) = load_fixture(&rollout_fixture());

    // developer → system 注入；AGENTS.md / environment_context → user 注入
    assert_eq!((msgs[0].role.as_str(), msgs[0].injected), ("system", true));
    assert!(msgs[1].injected && msgs[1].content.starts_with("# AGENTS.md"));
    assert!(msgs[2].injected && msgs[2].content.starts_with("<environment_context>"));
    assert_eq!(msgs[0].turn_id.as_deref(), Some(T1));

    // 用户提问：文字 + 图片（剥掉 <image> 包装标签）
    let question = &msgs[3];
    assert_eq!((question.role.as_str(), question.injected), ("user", false));
    assert!(
        matches!(&question.blocks[0], SessionBlock::Text { text, .. } if text == "按截图更新 README")
    );
    let SessionBlock::Image { image } = &question.blocks[1] else {
        panic!("缺图片块: {:?}", question.blocks);
    };
    assert_eq!(image.media_type, "image/png");
    let ImageSource::Inline { content } = &image.source else {
        panic!("应为内联图片");
    };
    assert_eq!(resolve(&path, content), Value::String(PNG.to_string()));
    assert!(question.content.contains("[Image: image/png"));

    // reasoning summary 并入下一条工具调用消息
    let thinking = &msgs[4];
    assert!(matches!(
        &thinking.blocks[0],
        SessionBlock::Thinking { summary: Some(s), redacted: false, .. } if s == "**Inspecting README**"
    ));
    assert!(matches!(&thinking.blocks[1], SessionBlock::ToolCall { id, .. } if id == "call_read"));

    // IDE 上下文提取出真正的提问
    let ide = msgs
        .iter()
        .find(|m| m.role == "user" && m.turn_id.as_deref() == Some(T3))
        .unwrap();
    assert_eq!(ide.content, "检查 docs 死链");
    assert!(!ide.injected);

    // 最终回复挂上模型、token 与 phase
    let reply = msgs
        .iter()
        .find(|m| m.content == "README 已更新。")
        .unwrap();
    let meta = reply.meta.as_ref().unwrap();
    assert_eq!(meta.model.as_deref(), Some("gpt-6.1"));
    assert_eq!(
        (
            meta.input_tokens,
            meta.output_tokens,
            meta.cache_read_tokens,
            meta.cache_write_tokens,
            meta.reasoning_tokens
        ),
        (Some(48211), Some(1290), Some(40960), None, Some(512))
    );
    assert_eq!(meta.stop_reason.as_deref(), Some("final_answer"));

    // 子代理消息
    let sub = msgs.last().unwrap();
    assert!(matches!(
        &sub.blocks[0],
        SessionBlock::Event { kind: EventKind::SubAgent, text: Some(t), .. } if t == "/root/docs: Found 2 broken links"
    ));
    assert!(matches!(&sub.blocks[1], SessionBlock::Text { text, .. } if text == "docs/a.md:14"));
}

#[test]
fn load_messages_pairs_exec_with_command_execution() {
    let (_tmp, path, msgs) = load_fixture(&rollout_fixture());

    let SessionBlock::ToolCall {
        raw_name,
        kind,
        title,
        detail,
        input_preview,
        ..
    } = find_call(&msgs, "call_read")
    else {
        unreachable!()
    };
    assert_eq!(raw_name, "exec");
    assert_eq!(*kind, ToolKind::Read, "parsed_cmd=read");
    assert_eq!(
        title, "sed -n '1,80p' README.md",
        "取 CommandExecution 命令并去掉 zsh -lc"
    );
    assert_eq!(detail.as_deref(), Some("/p"));
    assert!(input_preview.starts_with("const r = await tools.exec_command"));

    let SessionBlock::ToolResult {
        status,
        preview,
        exit_code,
        duration_ms,
        full,
        truncated,
        ..
    } = find_result(&msgs, "call_read")
    else {
        unreachable!()
    };
    assert_eq!(*status, ToolStatus::Success);
    assert_eq!(
        preview, "# demo\n\n## Install",
        "去掉 Script completed 输出头"
    );
    assert_eq!((*exit_code, *duration_ms), (Some(0), Some(118)));
    assert!(!truncated && full.is_none());

    // 结果消息独立成 tool 角色
    let result_msg = msgs
        .iter()
        .find(|m| {
            m.blocks.iter().any(
                |b| matches!(b, SessionBlock::ToolResult { call_id, .. } if call_id == "call_read"),
            )
        })
        .unwrap();
    assert_eq!(result_msg.role, "tool");
    assert_eq!(result_msg.id.as_deref(), Some("ctco_1"));
    let _ = path;
}

#[test]
fn load_messages_exec_falls_back_to_regex_and_splits_multi_commands() {
    let (_tmp, _path, msgs) = load_fixture(&rollout_fixture());

    // 正则兜底（D12）：rg 开头 → search
    let SessionBlock::ToolCall { kind, title, .. } = find_call(&msgs, "call_rg") else {
        unreachable!()
    };
    assert_eq!(
        (*kind, title.as_str()),
        (ToolKind::Search, "rg -n \"--legacy\" docs")
    );
    let SessionBlock::ToolResult {
        status,
        preview,
        duration_ms,
        ..
    } = find_result(&msgs, "call_rg")
    else {
        unreachable!()
    };
    assert_eq!(
        (*status, preview.as_str(), *duration_ms),
        (ToolStatus::Success, "", Some(42))
    );

    // 两条 CommandExecution → call_multi#1 / #2
    assert!(calls(&msgs)
        .iter()
        .all(|b| !matches!(b, SessionBlock::ToolCall { id, .. } if id == "call_multi")));
    let SessionBlock::ToolCall { title, .. } = find_call(&msgs, "call_multi#1") else {
        unreachable!()
    };
    assert_eq!(title, "git status");
    let SessionBlock::ToolCall { title, .. } = find_call(&msgs, "call_multi#2") else {
        unreachable!()
    };
    assert_eq!(title, "cargo test");
    let SessionBlock::ToolResult {
        status, preview, ..
    } = find_result(&msgs, "call_multi#1")
    else {
        unreachable!()
    };
    assert_eq!(
        (*status, preview.as_str()),
        (ToolStatus::Success, "On branch main")
    );
    let SessionBlock::ToolResult {
        status,
        exit_code,
        duration_ms,
        ..
    } = find_result(&msgs, "call_multi#2")
    else {
        unreachable!()
    };
    assert_eq!(
        (*status, *exit_code, *duration_ms),
        (ToolStatus::Error, Some(101), Some(3000))
    );

    // 没有调用可归属的 CommandExecution 单独成块；ImageView 成图片消息
    let SessionBlock::ToolCall {
        raw_name, title, ..
    } = find_call(&msgs, "exec-bg")
    else {
        unreachable!()
    };
    assert_eq!(
        (raw_name.as_str(), title.as_str()),
        ("CommandExecution", "pnpm install")
    );
    assert!(matches!(
        find_result(&msgs, "exec-bg"),
        SessionBlock::ToolResult {
            status: ToolStatus::Success,
            ..
        }
    ));
    assert!(msgs.iter().flat_map(|m| &m.blocks).any(|b| matches!(
            b,
            SessionBlock::Image { image } if matches!(&image.source, ImageSource::LocalFile { path } if path == "/p/shot.png")
        )));
}

#[test]
fn load_messages_apply_patch_uses_file_change_diff() {
    let (_tmp, path, msgs) = load_fixture(&rollout_fixture());

    // 两条加密思考合并为一个 redacted 块，并入 apply_patch 调用消息
    let patch_msg = msgs
        .iter()
        .find(|m| {
            m.blocks
                .iter()
                .any(|b| matches!(b, SessionBlock::ToolCall { id, .. } if id == "call_patch"))
        })
        .unwrap();
    assert_eq!(patch_msg.blocks.len(), 2);
    assert!(
        matches!(&patch_msg.blocks[0], SessionBlock::Thinking { redacted: true, text, .. } if text.is_empty())
    );
    assert_eq!(patch_msg.content, "[Tool: apply_patch] README.md");

    let SessionBlock::ToolCall {
        kind, title, diff, ..
    } = find_call(&msgs, "call_patch")
    else {
        unreachable!()
    };
    assert_eq!((*kind, title.as_str()), (ToolKind::Edit, "README.md"));
    let diff = diff.as_ref().unwrap();
    assert_eq!((diff.added, diff.removed), (3, 2));
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].path, "/p/README.md");
    assert_eq!(diff.files[0].op, DiffOp::Update);
    let full = resolve(&path, diff.full.as_ref().unwrap());
    assert!(full.as_str().unwrap().starts_with("@@ -1,4 +1,5 @@"));

    let SessionBlock::ToolResult {
        status,
        preview,
        exit_code,
        duration_ms,
        ..
    } = find_result(&msgs, "call_patch")
    else {
        unreachable!()
    };
    assert_eq!(*status, ToolStatus::Success);
    assert_eq!(
        preview,
        "Success. Updated the following files:\nM README.md"
    );
    assert_eq!((*exit_code, *duration_ms), (Some(0), Some(64)));
}

#[test]
fn load_messages_maps_mcp_web_search_and_events() {
    let (_tmp, path, msgs) = load_fixture(&rollout_fixture());

    let SessionBlock::ToolCall {
        kind,
        title,
        server,
        detail,
        ..
    } = find_call(&msgs, "call_mcp")
    else {
        unreachable!()
    };
    assert_eq!((*kind, title.as_str()), (ToolKind::Mcp, "cua_repl.js"));
    assert_eq!(server.as_deref(), Some("cua_repl"));
    assert_eq!(
        detail.as_deref(),
        Some("await page.goto('http://localhost:4173');")
    );
    let SessionBlock::ToolResult {
        status,
        preview,
        duration_ms,
        images,
        ..
    } = find_result(&msgs, "call_mcp")
    else {
        unreachable!()
    };
    assert_eq!(*status, ToolStatus::Success);
    assert_eq!(preview, "Navigated to http://localhost:4173");
    assert_eq!(*duration_ms, Some(2800));
    assert_eq!(images.len(), 1);
    let ImageSource::Inline { content } = &images[0].source else {
        panic!("应为内联图片");
    };
    assert_eq!(resolve(&path, content), Value::String(PNG.to_string()));

    // web_search_call：调用 + 空结果在同一条消息
    let web = msgs
        .iter()
        .find(|m| {
            m.blocks
                .iter()
                .any(|b| matches!(b, SessionBlock::ToolCall { id, .. } if id == "ws_1"))
        })
        .unwrap();
    assert!(matches!(
        &web.blocks[..],
        [SessionBlock::ToolCall { kind: ToolKind::Web, title, raw_name, .. }, SessionBlock::ToolResult { status: ToolStatus::Success, .. }]
            if title == "demo doctor" && raw_name == "web_search"
    ));

    // 模型切换事件归到新一轮开头
    let change = msgs
        .iter()
        .position(|m| {
            matches!(
                m.blocks.first(),
                Some(SessionBlock::Event {
                    kind: EventKind::ModelChange,
                    ..
                })
            )
        })
        .unwrap();
    assert_eq!(msgs[change].content, "gpt-6.1-codex");
    assert_eq!(msgs[change].turn_id.as_deref(), Some(T2));
    assert_eq!(msgs[change + 1].content, "再跑一遍 pnpm build");

    // turn_aborted：未完成的调用记为中断，再接 Aborted 事件
    let SessionBlock::ToolCall {
        kind,
        title,
        detail,
        ..
    } = find_call(&msgs, "call_build")
    else {
        unreachable!()
    };
    assert_eq!(
        (*kind, title.as_str(), detail.as_deref()),
        (ToolKind::Shell, "pnpm build", Some("/p/docs"))
    );
    assert!(matches!(
        find_result(&msgs, "call_build"),
        SessionBlock::ToolResult {
            status: ToolStatus::Interrupted,
            ..
        }
    ));
    let aborted = msgs
        .iter()
        .find(|m| {
            matches!(
                m.blocks.first(),
                Some(SessionBlock::Event {
                    kind: EventKind::Aborted,
                    ..
                })
            )
        })
        .unwrap();
    assert_eq!(
        (aborted.role.as_str(), aborted.content.as_str()),
        ("system", "interrupted")
    );

    // compacted + ContextCompaction 只出一条压缩事件
    let compactions: Vec<_> = msgs
        .iter()
        .filter(|m| {
            matches!(
                m.blocks.first(),
                Some(SessionBlock::Event {
                    kind: EventKind::Compaction,
                    ..
                })
            )
        })
        .collect();
    assert_eq!(compactions.len(), 1);
    assert_eq!(compactions[0].content, "Summary: README updated.");
}

/// 输出与契约 fixture 同形：能被模型无损往返，content 等于 blocks 投影，
/// 且每种块用到的字段都在共享 fixture 出现过（或是可选的引用字段）。
#[test]
fn load_messages_output_matches_fixture_shape() {
    let (_tmp, _path, msgs) = load_fixture(&rollout_fixture());
    let json = serde_json::to_value(&msgs).unwrap();
    let round: Vec<SessionMessage> = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&round).unwrap(), json);
    for msg in &msgs {
        assert_eq!(msg.content, project_content(&msg.blocks));
        assert!(!msg.blocks.is_empty(), "Codex 消息都应有 blocks");
    }

    let mut known: HashMap<String, std::collections::HashSet<String>> = HashMap::new();
    for raw in [
        include_str!("../../../../../../tests/fixtures/sessions/codex.messages.json"),
        include_str!("../../../../../../tests/fixtures/sessions/claude.messages.json"),
        include_str!("../../../../../../tests/fixtures/sessions/opencode.messages.json"),
    ] {
        let fixture: Value = serde_json::from_str(raw).unwrap();
        for block in fixture
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["blocks"].as_array().cloned().unwrap_or_default())
        {
            let ty = block["type"].as_str().unwrap().to_string();
            known
                .entry(ty)
                .or_default()
                .extend(block.as_object().unwrap().keys().cloned());
        }
    }
    for block in json
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["blocks"].as_array().cloned().unwrap_or_default())
    {
        let ty = block["type"].as_str().unwrap();
        let keys = known
            .get(ty)
            .unwrap_or_else(|| panic!("fixture 里没有块类型 {ty}"));
        for key in block.as_object().unwrap().keys() {
            assert!(keys.contains(key), "{ty}.{key} 不在 fixture 字段集合里");
        }
    }
}

#[test]
fn wrapped_tag_text_is_injected() {
    assert!(is_wrapped_in_tag(
        "<recommended_plugins>\nx\n</recommended_plugins>"
    ));
    assert!(is_wrapped_in_tag(
        "<in-app-browser-context src=\"a\">x</in-app-browser-context>"
    ));
    assert!(!is_wrapped_in_tag("<div> 为什么不渲染"));
    assert!(!is_wrapped_in_tag("修一下 <b>x</b>"));
    assert!(!is_wrapped_in_tag("<a>x</b>"));
}

#[test]
fn load_messages_handles_legacy_shell_output_and_truncation() {
    use serde_json::json;
    let long: String = (1..=40).map(|i| format!("line {i}\n")).collect();
    let legacy = json!({ "output": long, "metadata": { "exit_code": 2, "duration_seconds": 1.5 } })
        .to_string();
    let lines = vec![
            line(1, "response_item", json!({ "type": "message", "role": "user", "content": "run it" })),
            line(2, "response_item", json!({ "type": "function_call", "name": "shell",
                "arguments": "{\"command\":[\"bash\",\"-lc\",\"make\"]}", "call_id": "c1" })),
            line(3, "response_item", json!({ "type": "function_call_output", "call_id": "c1", "output": legacy })),
            // 键序不同的行：嗅探失败后走完整解析
            json!({ "payload": { "role": "assistant", "type": "message", "content": [{ "type": "output_text", "text": "ok" }] },
                "type": "response_item", "timestamp": ts(4) }).to_string(),
            "not json".to_string(),
        ];
    let (_tmp, path, msgs) = load_fixture(&lines);
    assert_eq!(msgs.len(), 4);
    let SessionBlock::ToolCall { title, .. } = find_call(&msgs, "c1") else {
        unreachable!()
    };
    assert_eq!(title, "make");
    let SessionBlock::ToolResult {
        status,
        exit_code,
        duration_ms,
        truncated,
        line_count,
        full,
        preview,
        ..
    } = find_result(&msgs, "c1")
    else {
        unreachable!()
    };
    assert_eq!(
        (*status, *exit_code, *duration_ms),
        (ToolStatus::Error, Some(2), Some(1500))
    );
    assert!(*truncated);
    assert_eq!(*line_count, 40);
    assert_eq!(preview.lines().count(), 12);
    assert!(resolve(&path, full.as_ref().unwrap())
        .as_str()
        .unwrap()
        .contains("line 40"));
    assert_eq!(msgs[3].content, "ok");
}
