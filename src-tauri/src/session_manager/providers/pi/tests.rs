#![cfg(test)]
    use super::*;

    fn write_session_header(path: &Path, id: &str) {
        fs::create_dir_all(path.parent().expect("session parent")).expect("create session parent");
        fs::write(
            path,
            format!("{{\"type\":\"session\",\"version\":3,\"id\":\"{id}\",\"cwd\":\"/work\"}}\n"),
        )
        .expect("write session");
    }

    #[test]
    fn latest_leaf_defines_the_active_branch() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        fs::create_dir_all(&root).expect("root");
        let path = root.join("tree.jsonl");
        fs::write(
            &path,
            "{\"type\":\"session\",\"version\":3,\"id\":\"session-1\",\"cwd\":\"/work\"}\n\
             {\"type\":\"message\",\"id\":\"root\",\"parentId\":null,\"message\":{\"role\":\"user\",\"content\":\"question\"}}\n\
             {\"type\":\"message\",\"id\":\"dead\",\"parentId\":\"root\",\"message\":{\"role\":\"assistant\",\"content\":\"abandoned\"}}\n\
             {\"type\":\"message\",\"id\":\"live\",\"parentId\":\"root\",\"message\":{\"role\":\"assistant\",\"content\":\"active\"}}\n",
        )
        .expect("session");
        let messages =
            load_messages_with_layout(&root, &path, SessionLayout::Flat).expect("messages");
        assert_eq!(
            messages
                .into_iter()
                .map(|message| message.content)
                .collect::<Vec<_>>(),
            vec!["question", "active"]
        );
    }

    #[test]
    fn future_session_versions_are_read_with_current_semantics() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        fs::create_dir_all(&root).expect("root");
        let path = root.join("future.jsonl");
        fs::write(
            &path,
            "{\"type\":\"session\",\"version\":4,\"id\":\"session-1\",\"cwd\":\"/work\"}\n\
             {\"type\":\"message\",\"id\":\"message-1\",\"parentId\":null,\"message\":{\"role\":\"user\",\"content\":\"future\"}}\n",
        )
        .expect("session");

        let session = parse_session(&path).expect("parse future session");
        assert_eq!(session.summary.as_deref(), Some("future"));
    }

    #[test]
    fn duplicate_entry_ids_use_the_latest_entry() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        fs::create_dir_all(&root).expect("root");
        let path = root.join("duplicate.jsonl");
        fs::write(
            &path,
            "{\"type\":\"session\",\"version\":3,\"id\":\"session-1\",\"cwd\":\"/work\"}\n\
             {\"type\":\"message\",\"id\":\"root\",\"parentId\":null,\"message\":{\"role\":\"user\",\"content\":\"root\"}}\n\
             {\"type\":\"message\",\"id\":\"duplicate\",\"parentId\":\"root\",\"message\":{\"role\":\"assistant\",\"content\":\"stale\"}}\n\
             {\"type\":\"message\",\"id\":\"duplicate\",\"parentId\":\"root\",\"message\":{\"role\":\"assistant\",\"content\":\"latest\"}}\n",
        )
        .expect("session");

        let messages =
            load_messages_with_layout(&root, &path, SessionLayout::Flat).expect("messages");
        assert_eq!(
            messages
                .into_iter()
                .map(|message| message.content)
                .collect::<Vec<_>>(),
            vec!["root", "latest"]
        );
    }

    #[test]
    fn missing_parents_and_cycles_stop_at_the_readable_branch() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        fs::create_dir_all(&root).expect("root");

        let missing = root.join("missing.jsonl");
        fs::write(
            &missing,
            "{\"type\":\"session\",\"version\":3,\"id\":\"session-1\",\"cwd\":\"/work\"}\n\
             {\"type\":\"message\",\"id\":\"orphan\",\"parentId\":\"missing\",\"message\":{\"role\":\"assistant\",\"content\":\"visible orphan\"}}\n",
        )
        .expect("missing-parent session");
        let messages = load_messages_with_layout(&root, &missing, SessionLayout::Flat)
            .expect("missing parent is tolerated");
        assert_eq!(messages[0].content, "visible orphan");

        let cycle = root.join("cycle.jsonl");
        fs::write(
            &cycle,
            "{\"type\":\"session\",\"version\":3,\"id\":\"session-2\",\"cwd\":\"/work\"}\n\
             {\"type\":\"message\",\"id\":\"a\",\"parentId\":\"b\",\"message\":{\"role\":\"user\",\"content\":\"a\"}}\n\
             {\"type\":\"message\",\"id\":\"b\",\"parentId\":\"a\",\"message\":{\"role\":\"assistant\",\"content\":\"b\"}}\n",
        )
        .expect("cyclic session");
        let messages = load_messages_with_layout(&root, &cycle, SessionLayout::Flat)
            .expect("cycle is tolerated");
        assert_eq!(
            messages
                .into_iter()
                .map(|message| message.content)
                .collect::<Vec<_>>(),
            vec!["a", "b"]
        );
    }

    #[test]
    fn global_name_and_malformed_line_follow_pi_semantics() {
        // Pi keeps the latest global session_info even when its branch is
        // inactive, and skips malformed JSONL lines when opening a session.
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("captured.jsonl");
        fs::write(
            &path,
            "{\"type\":\"session\",\"version\":3,\"id\":\"session-1\",\"cwd\":\"/work\"}\n\
             {\"type\":\"message\",\"id\":\"root\",\"parentId\":null,\"message\":{\"role\":\"user\",\"content\":\"root\"}}\n\
             {not valid json\n\
             {\"type\":\"session_info\",\"id\":\"dead-name\",\"parentId\":\"root\",\"name\":\"Abandoned branch name\"}\n\
             {\"type\":\"message\",\"id\":\"dead\",\"parentId\":\"dead-name\",\"message\":{\"role\":\"assistant\",\"content\":\"abandoned\"}}\n\
             {\"type\":\"message\",\"id\":\"live\",\"parentId\":\"root\",\"message\":{\"role\":\"user\",\"content\":\"active branch\"}}\n",
        )
        .expect("captured session");

        let session = parse_session(&path).expect("parse capture semantics");
        assert_eq!(session.title.as_deref(), Some("Abandoned branch name"));
        assert_eq!(session.summary.as_deref(), Some("active branch"));
    }

    #[test]
    fn relative_root_is_explicitly_non_enumerable() {
        assert_eq!(
            resolve_global_session_dir(".pi/sessions", Path::new("/Users/pi")),
            None
        );
        assert_eq!(
            classify_configured_session_dir(".pi/sessions", Path::new("/Users/pi"), "settings"),
            SessionRootResolution::RequiresProjectContext {
                configured_path: ".pi/sessions".to_string(),
            }
        );
    }

    #[test]
    fn unavailable_explicit_roots_are_not_reported_as_empty_history() {
        let temp = tempfile::tempdir().expect("tempdir");
        let missing = temp.path().join("missing");
        assert!(matches!(
            classify_configured_session_dir(
                missing.to_string_lossy().as_ref(),
                temp.path(),
                "settings"
            ),
            SessionRootResolution::Unavailable { .. }
        ));

        let file = temp.path().join("sessions.jsonl");
        fs::write(&file, b"").expect("session file");
        assert!(matches!(
            classify_configured_session_dir(
                file.to_string_lossy().as_ref(),
                temp.path(),
                "settings"
            ),
            SessionRootResolution::Unavailable { .. }
        ));

        let directory = temp.path().join("sessions");
        fs::create_dir(&directory).expect("session directory");
        assert!(matches!(
            classify_configured_session_dir(
                directory.to_string_lossy().as_ref(),
                temp.path(),
                "settings"
            ),
            SessionRootResolution::Available { root, .. } if root == directory
        ));

        let unavailable = SessionRootResolution::Unavailable {
            reason: "fixture unavailable".to_string(),
        };
        assert_eq!(
            session_files_from_resolution(unavailable).expect_err("discovery error"),
            "fixture unavailable"
        );
        let relative = SessionRootResolution::RequiresProjectContext {
            configured_path: ".pi/sessions".to_string(),
        };
        assert!(session_files_from_resolution(relative)
            .expect_err("relative discovery error")
            .contains("requires a project cwd"));
    }

    #[test]
    fn v3_shape_round_trips_all_consumed_fields() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        fs::create_dir_all(&root).expect("root");
        let path = root.join("captured.jsonl");
        fs::write(
            &path,
            "{\"type\":\"session\",\"version\":3,\"id\":\"cc-switch-capture-session\",\"timestamp\":\"2023-11-14T22:13:20.000Z\",\"cwd\":\"/work/captured\",\"parentSession\":null}\n\
             {\"type\":\"session_info\",\"id\":\"00000000-0000-7000-8000-000000000001\",\"parentId\":null,\"timestamp\":\"2023-11-14T22:13:20.100Z\",\"name\":\"Captured session\"}\n\
             {\"type\":\"message\",\"id\":\"00000000-0000-7000-8000-000000000002\",\"parentId\":\"00000000-0000-7000-8000-000000000001\",\"timestamp\":\"2023-11-14T22:13:20.200Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"captured question\"}],\"timestamp\":1700000000000}}\n\
             {\"type\":\"message\",\"id\":\"00000000-0000-7000-8000-000000000003\",\"parentId\":\"00000000-0000-7000-8000-000000000002\",\"timestamp\":\"2023-11-14T22:13:21.200Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"captured answer\"}],\"api\":\"openai-responses\",\"provider\":\"capture\",\"model\":\"capture-model\",\"usage\":{\"input\":1,\"output\":1,\"cacheRead\":0,\"cacheWrite\":0,\"totalTokens\":2,\"cost\":{\"input\":0,\"output\":0,\"cacheRead\":0,\"cacheWrite\":0,\"total\":0}},\"stopReason\":\"stop\",\"timestamp\":1700000001000}}\n",
        )
        .expect("captured session");

        let session = parse_session(&path).expect("parse capture-generated session");
        assert_eq!(session.session_id, "cc-switch-capture-session");
        assert_eq!(session.title.as_deref(), Some("Captured session"));
        assert_eq!(session.summary.as_deref(), Some("captured answer"));
        assert_eq!(session.project_dir.as_deref(), Some("/work/captured"));
        assert_eq!(session.created_at, Some(1_700_000_000_000));
        // Pi's session picker prefers the message timestamp over the enclosing
        // entry timestamp when both are present.
        assert_eq!(session.last_active_at, Some(1_700_000_001_000));
        // Pi resumes a session by its exact file path.
        assert!(session
            .resume_command
            .as_deref()
            .is_some_and(|command| command.starts_with("pi --session ")));

        let messages =
            load_messages_with_layout(&root, &path, SessionLayout::Flat).expect("load messages");
        assert_eq!(
            messages
                .iter()
                .map(|message| (message.role.as_str(), message.content.as_str(), message.ts))
                .collect::<Vec<_>>(),
            vec![
                ("user", "captured question", Some(1_700_000_000_000)),
                ("assistant", "captured answer", Some(1_700_000_001_000)),
            ]
        );
    }

    #[test]
    fn deletion_requires_containment_and_matching_header_id() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        fs::create_dir_all(&root).expect("root");
        let path = root.join("session.jsonl");
        write_session_header(&path, "session-1");
        assert!(delete_session_with_layout(&root, &path, "other", SessionLayout::Flat).is_err());
        assert!(path.exists());
        assert!(
            delete_session_with_layout(&root, &path, "session-1", SessionLayout::Flat)
                .expect("delete")
        );
    }

    #[test]
    fn scanning_respects_the_active_directory_layout() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        let flat = root.join("flat.jsonl");
        let project = root.join("project").join("project.jsonl");
        write_session_header(&flat, "flat-session");
        write_session_header(&project, "project-session");

        let flat_sessions = scan_sessions_in_root(&root, SessionLayout::Flat);
        assert_eq!(flat_sessions.len(), 1);
        assert_eq!(flat_sessions[0].session_id, "flat-session");

        let project_sessions = scan_sessions_in_root(&root, SessionLayout::ProjectDirectories);
        assert_eq!(project_sessions.len(), 1);
        assert_eq!(project_sessions[0].session_id, "project-session");
    }

    #[test]
    fn usage_collection_keeps_oversized_files_for_error_reporting() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        fs::create_dir_all(&root).expect("root");
        let path = root.join("oversized.jsonl");
        File::create(&path)
            .expect("create sparse session")
            .set_len(MAX_SESSION_BYTES + 1)
            .expect("size sparse session");

        let mut browser_files = Vec::new();
        collect_jsonl_files(&root, SessionLayout::Flat, &mut browser_files, true);
        assert!(browser_files.is_empty());

        let mut usage_files = Vec::new();
        collect_jsonl_files(&root, SessionLayout::Flat, &mut usage_files, false);
        assert_eq!(usage_files, vec![path]);
    }

    #[test]
    fn deletion_rejects_files_outside_the_active_directory_layout() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        let flat = root.join("flat.jsonl");
        let project = root.join("project").join("project.jsonl");
        write_session_header(&flat, "flat-session");
        write_session_header(&project, "project-session");

        assert!(delete_session_with_layout(
            &root,
            &project,
            "project-session",
            SessionLayout::Flat
        )
        .is_err());
        assert!(project.exists());

        assert!(delete_session_with_layout(
            &root,
            &flat,
            "flat-session",
            SessionLayout::ProjectDirectories
        )
        .is_err());
        assert!(flat.exists());

        assert!(delete_session_with_layout(
            &root,
            &project,
            "project-session",
            SessionLayout::ProjectDirectories
        )
        .expect("delete project session"));
    }

    #[test]
    fn active_branch_maps_to_blocks_with_line_refs() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("sessions");
        fs::create_dir_all(&root).expect("root");
        let path = root.join("blocks.jsonl");
        let lines = [
            r#"{"type":"session","version":3,"id":"session-1","cwd":"/work"}"#,
            r#"{"type":"model_change","id":"m1","parentId":null,"provider":"openai-codex","modelId":"gpt-5.4"}"#,
            r#"{"type":"message","id":"u1","parentId":"m1","message":{"role":"user","content":[{"type":"text","text":"run pwd"}],"timestamp":1000}}"#,
            r#"{"type":"message","id":"dead","parentId":"u1","message":{"role":"assistant","content":"abandoned"}}"#,
            r#"{"type":"message","id":"a1","parentId":"u1","message":{"role":"assistant","content":[{"type":"toolCall","id":"c1","name":"bash","arguments":{"command":"pwd"}}],"stopReason":"toolUse"}}"#,
            r#"{"type":"message","id":"r1","parentId":"a1","message":{"role":"toolResult","toolCallId":"c1","toolName":"bash","content":[{"type":"text","text":"l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\nl13\n"}],"isError":false}}"#,
        ];
        fs::write(&path, lines.join("\n") + "\n").expect("session");

        let messages =
            load_messages_with_layout(&root, &path, SessionLayout::Flat).expect("messages");
        let summary: Vec<_> = messages
            .iter()
            .map(|m| {
                (
                    m.role.as_str(),
                    m.id.as_deref().unwrap_or(""),
                    m.turn_id.as_deref().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("system", "m1", "t0"),
                ("user", "u1", "t1"),
                ("assistant", "a1", "t1"),
                ("tool", "r1", "t1"),
            ]
        );
        assert_eq!(messages[0].content, "openai-codex/gpt-5.4");
        assert_eq!(messages[2].content, "[Tool: bash] pwd");
        assert!(messages[3].content.starts_with("l1\nl2"));

        // 截断的结果带 Jsonl 引用，字节区间正好是 toolResult 那一行
        let Some(crate::session_manager::model::SessionBlock::ToolResult {
            full:
                Some(crate::session_manager::model::ContentRef::Jsonl {
                    offset,
                    len,
                    pointer,
                }),
            truncated: true,
            ..
        }) = messages[3].blocks.first()
        else {
            panic!(
                "expected truncated result with jsonl ref: {:?}",
                messages[3].blocks
            );
        };
        assert_eq!(pointer, "/message/content/0/text");
        let raw = fs::read(&path).expect("read back");
        let start: usize = lines[..5].iter().map(|l| l.len() + 1).sum();
        assert_eq!(
            (*offset as usize, *len as usize),
            (start, lines[5].len() + 1)
        );
        let slice = &raw[start..start + *len as usize];
        let value: Value = serde_json::from_slice(slice).expect("line json");
        assert_eq!(value["id"], "r1");
    }
