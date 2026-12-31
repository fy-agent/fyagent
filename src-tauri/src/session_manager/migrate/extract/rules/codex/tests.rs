#![cfg(test)]
use super::*;
use crate::session_manager::migrate::extract::build_session;
use crate::session_manager::migrate::model::{MessageKind, MigrationError, PathFamily};
use serde_json::json;

/// Rollout lines in the shape recorded by the 0.154.0 isolated probe
/// (`evidence/codex-probe/findings.md`, technical design §6.4 table).
fn line(payload: Value) -> RawRecord {
    RawRecord {
        value: json!({
            "timestamp": "2026-09-22T01:16:15Z",
            "type": "response_item",
            "payload": payload,
        }),
        ts: Some(1_790_000_000_000),
    }
}

fn user_text(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
        "internal_chat_message_metadata_passthrough": {
            "turn_id": "turn-1",
            "content_item_kinds": ["user.text"]
        }
    })
}

fn final_answer(text: &str) -> Value {
    json!({
        "type": "message",
        "role": "assistant",
        "phase": "final_answer",
        "content": [{"type": "output_text", "text": text}],
        "internal_chat_message_metadata_passthrough": {
            "turn_id": "turn-1",
            "content_item_kinds": ["assistant.text"]
        }
    })
}

fn session_meta() -> RawRecord {
    RawRecord {
        value: json!({
            "timestamp": "2026-09-22T01:16:14Z",
            "type": "session_meta",
            "payload": {"id": "01a0c4f7-e678-7063-8763-390ed30a27e1", "cwd": "/tmp/my-project", "cli_version": "0.154.0"}
        }),
        ts: Some(1_790_000_000_000),
    }
}

fn extract(
    records: Vec<RawRecord>,
) -> MigrationResult<crate::session_manager::migrate::model::MigratableSession> {
    extract_from_store(records, "unit-test-store", "unit-test-source")
}

fn extract_from_store(
    records: Vec<RawRecord>,
    store_key: &str,
    source_path: &str,
) -> MigrationResult<crate::session_manager::migrate::model::MigratableSession> {
    let state = tempfile::tempdir().expect("state dir");
    crate::session_manager::migrate::identity::with_local_state_dir(state.path(), || {
        let source = build_source(records, store_key.to_string(), None);
        build_session(&CodexRolloutPhaseV1, &source, source_path)
    })
}

#[test]
fn optional_header_fields_accept_absence_but_reject_corrupt_types() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.jsonl");
    let path = path.to_str().unwrap();
    for payload in [json!({}), json!({"id":null,"cli_version":null})] {
        let record = json!({"type":"session_meta","payload":payload});
        std::fs::write(path, record.to_string()).unwrap();
        assert!(CodexRolloutPhaseV1.load_source(path).is_ok());
    }
    for payload in [json!({"cli_version":166}), json!({"id":[]}), json!([])] {
        let record = json!({"type":"session_meta","payload":payload});
        std::fs::write(path, record.to_string()).unwrap();
        assert!(matches!(
            CodexRolloutPhaseV1.load_source(path),
            Err(MigrationError::SourceUnreadable { .. })
        ));
    }
}

#[test]
fn rejects_unknown_envelopes_and_untyped_user_blocks() {
    let unknown = json!({"type":"new_record_type","payload":{}});
    assert!(matches!(
        classify_record(&unknown),
        Classification::Indeterminate { .. }
    ));
    let mut user = user_text("question");
    user["content"] = json!([{"text":"untyped"}]);
    assert!(matches!(
        classify_record(&line(user).value),
        Classification::Indeterminate { .. }
    ));
    for kind in ["tool_call", "tool_output"] {
        assert_eq!(
            classify_record(&line(json!({"type":kind,"text":"not a final answer"})).value),
            Classification::ToolEvent
        );
    }
}

#[test]
fn keeps_user_text_and_final_answers_in_order() {
    let session = extract(vec![
        session_meta(),
        line(user_text("My codeword is maple-73.")),
        line(final_answer("Noted.")),
        line(user_text("Repeat it.")),
        line(final_answer("maple-73")),
    ])
    .expect("extract");

    let projection: Vec<(MessageKind, &str)> = session
        .messages
        .iter()
        .map(|message| (message.kind, message.text.as_str()))
        .collect();
    assert_eq!(
        projection,
        vec![
            (MessageKind::UserText, "My codeword is maple-73."),
            (MessageKind::AssistantFinal, "Noted."),
            (MessageKind::UserText, "Repeat it."),
            (MessageKind::AssistantFinal, "maple-73"),
        ]
    );
    assert_eq!(session.extraction.rule_id, RULE_ID);
    assert_eq!(
        session.extraction.rule_verified_versions,
        vec!["=0.154.0", "=0.166.0"]
    );
    assert!(session.extraction.open_user_messages.is_empty());
    assert_eq!(
        session.messages.iter().map(|m| m.seq).collect::<Vec<_>>(),
        vec![0, 1, 2, 3]
    );
}

#[test]
fn drops_developer_and_user_role_runtime_injections() {
    let injected_as_user = json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": "# AGENTS.md instructions"}],
        "internal_chat_message_metadata_passthrough": {
            "content_item_kinds": ["agents_md.instructions", "environments.environment_context"]
        }
    });
    let developer = json!({
        "type": "message",
        "role": "developer",
        "content": [{"type": "input_text", "text": "<permissions>"}],
        "internal_chat_message_metadata_passthrough": {
            "content_item_kinds": ["permissions.instructions"]
        }
    });

    let session = extract(vec![
        session_meta(),
        line(developer),
        line(injected_as_user),
        line(user_text("Fix the login bug")),
        line(final_answer("Fixed.")),
    ])
    .expect("extract");

    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.messages[0].text, "Fix the login bug");
    assert_eq!(session.extraction.omitted.runtime_injections, 2);
    assert!(!session
        .messages
        .iter()
        .any(|message| message.text.contains("AGENTS.md")));
}

#[test]
fn commentary_is_omitted_not_treated_as_a_final_answer() {
    let commentary = json!({
        "type": "message",
        "role": "assistant",
        "phase": "commentary",
        "content": [{"type": "output_text", "text": "Checking now."}],
    });
    let session = extract(vec![
        session_meta(),
        line(user_text("Do it")),
        line(commentary),
        line(final_answer("Done")),
    ])
    .expect("extract");

    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.extraction.omitted.commentary_messages, 1);
    assert!(!session
        .messages
        .iter()
        .any(|message| message.text.contains("Checking now")));
}

#[test]
fn missing_phase_blocks_the_export_at_any_position() {
    let no_phase = json!({
        "type": "message",
        "role": "assistant",
        "content": [{"type": "output_text", "text": "Probably done?"}],
    });

    // Mid-transcript.
    let error = extract(vec![
        session_meta(),
        line(user_text("q1")),
        line(no_phase.clone()),
        line(user_text("q2")),
        line(final_answer("a2")),
    ])
    .expect_err("missing phase must block");
    assert!(matches!(
        error,
        MigrationError::FinalAnswerIndeterminate { ref reason, .. } if reason == "缺少回复阶段 phase，无法确认最终回复"
    ));

    // Last turn: no exemption.
    let error = extract(vec![session_meta(), line(user_text("q1")), line(no_phase)])
        .expect_err("missing phase must block on the final turn too");
    assert_eq!(error.code(), "finalAnswerIndeterminate");
}

#[test]
fn unknown_inject_only_items_are_not_re_exportable() {
    // Restored threads come back with content_item_kinds ["unknown"].
    // Accepting them would let a round trip launder unverified content.
    let injected_user = json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": "migrated question"}],
        "internal_chat_message_metadata_passthrough": {"content_item_kinds": ["unknown"]}
    });
    let error =
        extract(vec![session_meta(), line(injected_user)]).expect_err("unknown kinds must block");
    assert!(matches!(
        error,
        MigrationError::FinalAnswerIndeterminate { ref reason, .. }
            if reason.contains("来源标记无法识别")
    ));
}

#[test]
fn mixed_user_and_runtime_provenance_blocks_instead_of_losing_user_text() {
    let mut user = user_text("genuine question");
    user["internal_chat_message_metadata_passthrough"]["content_item_kinds"] =
        json!(["user.text", "agents_md.instructions"]);
    assert!(matches!(
        classify_record(&line(user).value),
        Classification::Indeterminate { .. }
    ));
    let mut user = user_text("genuine question");
    user["internal_chat_message_metadata_passthrough"]["content_item_kinds"] =
        json!(["user.text", null]);
    assert!(matches!(
        classify_record(&line(user).value),
        Classification::Indeterminate { .. }
    ));
}

#[test]
fn item_provenance_must_cover_each_block_and_agree_with_kinds() {
    let mut user = user_text("question");
    let meta = "internal_chat_message_metadata_passthrough";
    user[meta]["content_item_metadata"] = json!([{"provenance":{"type":"harness"}}]);
    assert!(matches!(
        classify_user(&user),
        Classification::Indeterminate { .. }
    ));
    user[meta]
        .as_object_mut()
        .unwrap()
        .remove("content_item_kinds");
    assert_eq!(classify_user(&user), Classification::RuntimeInjection);
    user[meta]["content_item_metadata"][0]["provenance"]["type"] = json!("user");
    assert!(matches!(
        classify_user(&user),
        Classification::RealUser { .. }
    ));
    user["content"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"input_text","text":"extra"}));
    assert!(matches!(
        classify_user(&user),
        Classification::Indeterminate { .. }
    ));
}

#[test]
fn recorded_final_missing_response_after_crash_blocks_and_counts_duplicates() {
    let event = || RawRecord {
        value: json!({"type":"event_msg","payload":{"type":"agent_message","phase":"final_answer","message":"same final"}}),
        ts: None,
    };
    let response = || line(final_answer("same final"));
    assert!(validate_final_events(&[event(), response()]).is_ok());
    assert!(validate_final_events(&[event(), response(), event()]).is_err());
    assert!(validate_final_events(&[event(), response(), event(), response()]).is_ok());
    let mut cited = event();
    cited.value["payload"]["memory_citation"] = json!({"entries":[]});
    for (suffix, valid) in [
        ("<oai-mem-citation>a</oai-mem-citation>", true),
        ("<oai-mem-citation></oai-mem-citation>", true),
        (
            "<oai-mem-citation>foo</oai-mem-citation>bar<oai-mem-citation>baz</oai-mem-citation>",
            false,
        ),
        (
            "<oai-mem-citation>a<oai-mem-citation>b</oai-mem-citation>",
            false,
        ),
        (
            "<oai-mem-citation>a</oai-mem-citation>hidden</oai-mem-citation>",
            false,
        ),
        ("hidden <oai-mem-citation>a</oai-mem-citation>", false),
        ("<oai-mem-citation>a</oai-mem-citation>hidden", false),
        (
            "<oai-mem-citation>a</oai-mem-citation><oai-mem-citation>b</oai-mem-citation>",
            false,
        ),
    ] {
        let response = line(final_answer(&format!("same final\n{suffix}")));
        assert_eq!(
            validate_final_events(&[cited.clone(), response]).is_ok(),
            valid,
            "unexpected citation validation for {suffix:?}"
        );
    }
    // Cited turn followed by uncited turn with identical displayed base text
    // must match the cited response first so the uncited turn is not starved.
    let cited_response = line(final_answer(
        "same final\n<oai-mem-citation>a</oai-mem-citation>",
    ));
    assert!(validate_final_events(&[cited, cited_response, event(), response()]).is_ok());
    let mut legacy = event();
    legacy.value["payload"]
        .as_object_mut()
        .unwrap()
        .remove("phase");
    assert!(validate_final_events(&[legacy]).is_ok());
}

#[test]
fn missing_user_kinds_block_instead_of_defaulting_to_real_user() {
    let no_kinds = json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": "who wrote this?"}],
    });
    let error = extract(vec![session_meta(), line(no_kinds)]).expect_err("must block");
    assert!(matches!(
        error,
        MigrationError::FinalAnswerIndeterminate { ref reason, .. }
            if reason == "用户消息缺少可验证的来源标记 content_item_kinds"
    ));
}

#[test]
fn a_final_answer_with_a_non_text_block_is_indeterminate() {
    let mixed = json!({
        "type": "message",
        "role": "assistant",
        "phase": "final_answer",
        "content": [
            {"type": "output_text", "text": "see the image"},
            {"type": "image", "source": {}}
        ],
    });
    let error =
        extract(vec![session_meta(), line(user_text("q")), line(mixed)]).expect_err("must block");
    assert!(matches!(
        error,
        MigrationError::FinalAnswerIndeterminate { ref reason, .. }
            if reason == "最终回复缺少有效的 output_text 正文块"
    ));
}

#[test]
fn tool_events_and_reasoning_are_counted_and_never_inlined() {
    let call = RawRecord {
        value: json!({
            "timestamp": "2026-09-22T01:16:16Z",
            "type": "response_item",
            "payload": {"type": "function_call", "name": "shell", "call_id": "c1"}
        }),
        ts: None,
    };
    let output = RawRecord {
        value: json!({
            "timestamp": "2026-09-22T01:16:17Z",
            "type": "response_item",
            "payload": {"type": "function_call_output", "call_id": "c1",
                        "output": "TOOL_OUTPUT_MUST_NOT_BE_KEPT"}
        }),
        ts: None,
    };
    let reasoning = RawRecord {
        value: json!({
            "timestamp": "2026-09-22T01:16:18Z",
            "type": "response_item",
            "payload": {"type": "reasoning", "summary": []}
        }),
        ts: None,
    };

    let session = extract(vec![
        session_meta(),
        line(user_text("list files")),
        call,
        output,
        reasoning,
        line(final_answer("Two files.")),
    ])
    .expect("extract");

    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.extraction.omitted.tool_events, 2);
    assert_eq!(session.extraction.omitted.reasoning_blocks, 1);
    let body = session
        .messages
        .iter()
        .map(|message| message.text.as_str())
        .collect::<String>();
    assert!(!body.contains("TOOL_OUTPUT_MUST_NOT_BE_KEPT"));
    assert!(!body.contains("[Tool:"));
}

#[test]
fn unanswered_and_repeated_questions_stay_in_the_transcript() {
    let session = extract(vec![
        session_meta(),
        line(user_text("first ask")),
        line(user_text("resend after interrupt")),
        line(final_answer("answer")),
        line(user_text("trailing question")),
    ])
    .expect("extract");

    assert_eq!(session.messages.len(), 4);
    assert_eq!(session.extraction.open_user_messages, vec![0, 3]);
}

#[test]
fn package_keeps_only_the_workspace_basename_and_path_family() {
    let session = extract(vec![
        session_meta(),
        line(user_text("q")),
        line(final_answer("a")),
    ])
    .expect("extract");

    assert_eq!(session.workspace_label.as_deref(), Some("my-project"));
    assert_eq!(session.extraction.source_path_family, PathFamily::Posix);
    let encoded = serde_json::to_string(&session).expect("encode");
    assert!(!encoded.contains("/tmp/my-project"));
}

#[test]
fn body_paths_are_preserved_verbatim() {
    // Product decision: a Windows path inside an answer stays as written,
    // and the UI warns using sourcePathFamily instead.
    let session = extract(vec![
        session_meta(),
        line(user_text("where is it?")),
        line(final_answer("It lives at C:\\work\\repo\\main.rs")),
    ])
    .expect("extract");
    assert_eq!(
        session.messages[1].text,
        "It lives at C:\\work\\repo\\main.rs"
    );
}

#[test]
fn identical_transcripts_from_different_sources_keep_separate_snapshots() {
    let records = || {
        vec![
            session_meta(),
            line(user_text("same question")),
            line(final_answer("same answer")),
        ]
    };
    let state = tempfile::tempdir().expect("state dir");
    let (first, second) =
        crate::session_manager::migrate::identity::with_local_state_dir(state.path(), || {
            let first = build_session(
                &CodexRolloutPhaseV1,
                &build_source(records(), "store-a".to_string(), None),
                "source-a",
            )
            .expect("first");
            let second = build_session(
                &CodexRolloutPhaseV1,
                &build_source(records(), "store-b".to_string(), None),
                "source-b",
            )
            .expect("second");
            (first, second)
        });

    assert_eq!(first.content_digest, second.content_digest);
    assert_ne!(first.origin.origin_id, second.origin.origin_id);
    assert_ne!(first.snapshot_id, second.snapshot_id);
}

#[test]
fn only_complete_single_line_image_wrappers_are_stripped() {
    let image = json!({"type":"input_image"});
    let text = |s: &str| json!({"type":"input_text","text":s});
    for path in ["a\nb", "a\rb", "a\0b", "a<b", "a>b", "a\"b"] {
        let open = text(&format!("<image name=[Image #1] path=\"/tmp/{path}\">"));
        let blocks = [open, image.clone(), text("</image>"), text("question")];
        if path.contains('"') {
            assert_eq!(extract_user_content(&blocks).unwrap().text, "question");
        } else {
            assert!(extract_user_content(&blocks).is_none());
        }
    }
    for tag in [
        "</image>",
        "</IMAGE>",
        "</image >",
        "</ image>",
        "prefix <image path=/tmp/private>",
        "<image name=[Image #abc] path=\"/Users/secret/a.png\">",
        "<image name=[Image #] path=\"/Users/secret/a.png\">",
        "<image name=[Image #0] path=\"/Users/secret/a.png\">",
        "<image name=[Image #01] path=\"/Users/secret/a.png\">",
        "<image name=[Image #1] path=\"/Users/secret/a.png\"> trailing",
        "<IMAGE name=[Image #1] path=\"C:\\Users\\secret\\a.png\">",
        "< image name=[Image #1] path=\"C:\\Users\\secret\\a.png\">",
        "<\tImage path=\"C:\\Users\\secret\\a.png\">",
    ] {
        assert!(
            extract_user_content(&[image.clone(), text(tag)]).is_none(),
            "expected adjacent post-image tag to fail closed: {tag:?}"
        );
        assert!(
            extract_user_content(&[text(tag), image.clone()]).is_none(),
            "expected adjacent pre-image tag to fail closed: {tag:?}"
        );
        assert!(
            extract_user_content(&[text(tag), image.clone(), text("</image>")]).is_none(),
            "expected malformed 3-block wrapper to fail closed: {tag:?}"
        );
        // When NOT adjacent to input_image, legitimate user discussion of <image>
        // tags must be preserved verbatim.
        assert_eq!(
            extract_user_content(&[text(tag)]).unwrap().text,
            tag,
            "expected standalone user discussion to be preserved: {tag:?}"
        );
    }
    // Valid Windows path, bracketed path, path-less tag, and multi-digit #10 strip cleanly,
    // while subsequent non-adjacent user discussion of <image> stays intact.
    for open_tag in [
        "<image name=[Image #1] path=\"C:\\Users\\secret\\a.png\">",
        "<image name=[Image #10] path=\"/tmp/shot[2].png\">",
        "<image name=[Image #2]>",
    ] {
        let discussion = "Explain <IMAGE name=[Image #abc] path=\"/Users/secret/a.png\">";
        let blocks = [
            text(open_tag),
            image.clone(),
            text("</image>"),
            text(discussion),
        ];
        let extracted = extract_user_content(&blocks).unwrap();
        assert_eq!(extracted.text, discussion);
        assert_eq!(extracted.omitted.attachments, 1);
        assert_eq!(extracted.omitted.runtime_injections, 2);
    }
}

#[test]
fn classify_user_strips_synthetic_image_wrappers_and_rejects_image_only_wrappers() {
    let with_prompt = json!({
        "type": "message",
        "role": "user",
        "content": [
            {"type": "input_text", "text": "<image name=[Image #1] path=\"/Users/alice/secret.png\">"},
            {"type": "input_image", "image_url": "data:image/png;base64,AA=="},
            {"type": "input_text", "text": "</image>"},
            {"type": "input_text", "text": "解释这张图"}
        ],
        "internal_chat_message_metadata_passthrough": {
            "turn_id": "turn-1",
            "content_item_kinds": ["user.text", "user.image", "user.text", "user.text"]
        }
    });
    assert_eq!(
        classify_user(&with_prompt),
        Classification::RealUser {
            text: "解释这张图".to_string(),
            omitted: OmittedCounts {
                attachments: 1,
                runtime_injections: 2,
                ..OmittedCounts::default()
            },
        }
    );

    let image_only = json!({
        "type": "message",
        "role": "user",
        "content": [
            {"type": "input_text", "text": "<image name=[Image #1] path=\"/Users/alice/secret.png\">"},
            {"type": "input_image", "image_url": "data:image/png;base64,AA=="},
            {"type": "input_text", "text": "</image>"}
        ],
        "internal_chat_message_metadata_passthrough": {
            "turn_id": "turn-1",
            "content_item_kinds": ["user.text", "user.image", "user.text"]
        }
    });
    assert!(matches!(
        classify_user(&image_only),
        Classification::Indeterminate { ref reason }
            if reason == "用户消息缺少有效的 input_text 正文块"
    ));
}
