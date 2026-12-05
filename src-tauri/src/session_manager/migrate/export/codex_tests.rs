//! Synthetic rollouts through the same preview, export and readback as the desktop commands.
use super::*;
use crate::session_manager::migrate::{
    model::{ExtractionCompatibilityMode, MessageKind},
    restore,
};
use serde_json::{json, Value};
use std::path::Path;

const QUESTION: &str = "  合成问题\r\n`code`  ";
const ANSWER: &str = " 第一行\r\n第二行 ✓\n";

fn record(kind: &str, payload: Value) -> Value {
    json!({"type": kind, "timestamp": "2026-12-01T12:00:00Z", "payload": payload})
}

fn header(version: Option<&str>) -> Value {
    let mut payload = json!({
        "id": "018c6595-b5a3-7f09-9c32-b09687f89912",
        "cwd": "/synthetic/project"
    });
    if let Some(version) = version {
        payload["cli_version"] = json!(version);
    }
    record("session_meta", payload)
}

fn response(payload: Value) -> Value {
    record("response_item", payload)
}

fn input(role: &str, kind: &str, text: &str) -> Value {
    response(json!({
        "type": "message", "role": role, "content": [{"type": "input_text", "text": text}],
        "internal_chat_message_metadata_passthrough": {"content_item_kinds": [kind]}
    }))
}

fn output(phase: &str, text: &str) -> Value {
    response(json!({
        "type": "message", "role": "assistant", "phase": phase,
        "content": [{"type": "output_text", "text": text}]
    }))
}

fn turn(question: &str, answer: &str) -> Vec<Value> {
    vec![
        input("user", "user.text", question),
        record(
            "event_msg",
            json!({"type":"user_message", "message":question}),
        ),
        record(
            "event_msg",
            json!({"type":"agent_message", "phase":"final_answer", "message":answer}),
        ),
        output("final_answer", answer),
    ]
}

fn write_rollout(path: &Path, records: &[Value]) {
    let mut bytes = Vec::new();
    for record in records {
        serde_json::to_writer(&mut bytes, record).unwrap();
        bytes.push(b'\n');
    }
    if path.extension().is_some_and(|ext| ext == "zst") {
        bytes = zstd::stream::encode_all(bytes.as_slice(), 1).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

fn roundtrip(records: &[Value], compressed: bool) -> MigratableSession {
    let root = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(root.path());
    let source = root.path().join(if compressed {
        "rollout.jsonl.zst"
    } else {
        "rollout.jsonl"
    });
    let target = root.path().join("package.json");
    write_rollout(&source, records);
    let path = source.to_str().unwrap();
    let db = Database::memory().unwrap();
    identity::with_local_state_dir(root.path(), || {
        let preview = preview_session(&db, "codex", path).unwrap();
        let outcome = export_package(
            &db,
            &[ExportItem {
                provider_id: "codex".into(),
                source_path: path.into(),
            }],
            target.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(outcome.session_count, 1);
        let read = restore::read_for_restore(&db, &outcome.path).unwrap();
        assert!(read.attempts.is_empty());
        assert_eq!(read.package.sessions, [preview]);
        read.package.sessions.into_iter().next().unwrap()
    })
}

fn assert_messages(session: &MigratableSession, expected: &[(MessageKind, &str)]) {
    let messages: Vec<_> = session
        .messages
        .iter()
        .map(|m| (m.kind, m.text.as_str()))
        .collect();
    assert_eq!(messages, expected);
}

#[test]
#[serial_test::serial]
fn ordinary_sources_roundtrip_by_shape_and_preserve_reported_version() {
    for (version, expected_mode) in [
        (Some("0.154.0"), ExtractionCompatibilityMode::Verified),
        (Some("0.166.0"), ExtractionCompatibilityMode::Verified),
        (Some("v0.166.0"), ExtractionCompatibilityMode::Verified),
        (Some("0.171.0"), ExtractionCompatibilityMode::Tolerant),
        (
            Some("0.171.0-alpha.1"),
            ExtractionCompatibilityMode::Tolerant,
        ),
        (Some("0.180.0"), ExtractionCompatibilityMode::Tolerant),
        (Some("1.0.0"), ExtractionCompatibilityMode::Tolerant),
        (None, ExtractionCompatibilityMode::Tolerant),
    ] {
        let mut records = vec![header(version)];
        records.extend(turn(QUESTION, ANSWER));
        for compressed in [false, true] {
            let session = roundtrip(&records, compressed);
            assert_messages(
                &session,
                &[
                    (MessageKind::UserText, QUESTION),
                    (MessageKind::AssistantFinal, ANSWER),
                ],
            );
            assert_eq!(session.origin.cli_version.as_deref(), version);
            assert_eq!(session.extraction_compatibility_mode(), expected_mode);
        }
    }
}

#[test]
#[serial_test::serial]
fn plain_and_compressed_multiturn_export_only_user_text_and_final_answers() {
    let mut records = vec![
        header(Some("0.166.0")),
        input(
            "system",
            "permissions.instructions",
            "private system context",
        ),
        input(
            "developer",
            "permissions.instructions",
            "private developer context",
        ),
        input(
            "user",
            "environments.environment_context",
            "injected environment",
        ),
        input("user", "user.text", QUESTION),
        output("commentary", "intermediate status"),
        response(
            json!({"type":"reasoning", "summary":[{"type":"summary_text","text":"private reasoning"}]}),
        ),
        response(
            json!({"type":"function_call","name":"lookup","call_id":"call-1","arguments":"{}"}),
        ),
        response(
            json!({"type":"function_call_output","call_id":"call-1","output":"private tool result"}),
        ),
        output("final_answer", ANSWER),
    ];
    records.extend(turn("再问", "再答"));
    records.push(input("user", "user.text", "尚未回答"));
    for compressed in [false, true] {
        let session = roundtrip(&records, compressed);
        assert_messages(
            &session,
            &[
                (MessageKind::UserText, QUESTION),
                (MessageKind::AssistantFinal, ANSWER),
                (MessageKind::UserText, "再问"),
                (MessageKind::AssistantFinal, "再答"),
                (MessageKind::UserText, "尚未回答"),
            ],
        );
        assert_eq!(session.extraction.open_user_messages, [4]);
        let omitted = &session.extraction.omitted;
        assert_eq!(omitted.tool_events, 2);
        assert_eq!(omitted.runtime_injections, 3);
        assert_eq!(omitted.reasoning_blocks, 1);
        assert_eq!(omitted.commentary_messages, 1);
    }
}

fn reject_rollout(extra: &[Value], suffix: &[u8]) -> MigrationError {
    use std::io::Write;

    let root = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(root.path());
    let source = root.path().join("rollout.jsonl");
    let target = root.path().join("package.json");
    let mut records = vec![
        header(Some("0.166.0")),
        input("user", "user.text", "synthetic question"),
    ];
    records.extend_from_slice(extra);
    write_rollout(&source, &records);
    std::fs::OpenOptions::new()
        .append(true)
        .open(&source)
        .unwrap()
        .write_all(suffix)
        .unwrap();

    let db = Database::memory().unwrap();
    let path = source.to_str().unwrap();
    let err = identity::with_local_state_dir(root.path(), || {
        export_package(
            &db,
            &[ExportItem {
                provider_id: "codex".into(),
                source_path: path.into(),
            }],
            target.to_str().unwrap(),
        )
        .unwrap_err()
    });
    assert!(!target.exists());
    let original = crate::session_manager::load_messages("codex", path).unwrap();
    assert!(original
        .iter()
        .any(|m| m.role == "user" && m.content == "synthetic question"));
    err
}

#[test]
#[serial_test::serial]
fn broken_json_identifies_the_physical_line() {
    for suffix in [
        b"\n{bad json\n".as_slice(),
        br#"
{"type":"event_msg","type":"response_item"}"#,
        br#"
{"type":"turn_context","payload":{},"timestamp":-9223372036854775808}"#,
    ] {
        let err = reject_rollout(&[output("final_answer", ANSWER)], suffix);
        assert!(
            matches!(&err, MigrationError::SourceUnreadable { reason, .. }
            if reason.contains("第 5 行") && reason.contains("JSON")),
            "{err:?}"
        );
    }
}

#[test]
#[serial_test::serial]
fn unknown_response_item_cannot_hide_behind_a_completed_turn() {
    let err = reject_rollout(
        &[
            output("final_answer", ANSWER),
            response(json!({"type":"future_unknown_item"})),
        ],
        &[],
    );
    assert!(
        matches!(&err, MigrationError::FinalAnswerIndeterminate { reason, .. }
        if reason.contains("future_unknown_item")),
        "{err:?}"
    );
}

#[test]
#[serial_test::serial]
fn rollout_without_a_nonempty_answer_explains_why_export_is_unavailable() {
    for extra in [
        vec![],
        vec![output("commentary", "still working")],
        vec![output("final_answer", "  ")],
    ] {
        let err = reject_rollout(&extra, &[]);
        assert!(
            matches!(&err, MigrationError::SourceUnreadable { reason, .. }
        if reason.contains("完整问答")),
            "{err:?}"
        );
    }
}

fn in_turn(mut message: Value, id: &str) -> Value {
    message["payload"]["internal_chat_message_metadata_passthrough"]["turn_id"] = json!(id);
    message
}

fn retained_in_turn(mut message: Value, id: &str) -> Value {
    message["metadata"]["retained_source"]["id"]["turn_id"] = json!(id);
    message
}

#[test]
#[serial_test::serial]
fn different_turns_never_become_a_question_and_answer() {
    let user = || in_turn(input("user", "user.text", QUESTION), "a");
    let answer = || in_turn(output("final_answer", ANSWER), "b");
    for mut extra in [
        vec![user(), answer()],
        vec![
            retained_in_turn(input("user", "user.text", QUESTION), "a"),
            retained_in_turn(output("final_answer", ANSWER), "b"),
        ],
        vec![
            user(),
            retained_in_turn(in_turn(output("final_answer", ANSWER), "a"), "b"),
        ],
        vec![
            user(),
            in_turn(output("final_answer", ANSWER), "a"),
            answer(),
        ],
        vec![user(), output("final_answer", ANSWER)],
        vec![input("user", "user.text", QUESTION), answer()],
        vec![
            record("event_msg", json!({"type":"task_started","turn_id":"a"})),
            input("user", "user.text", QUESTION),
            record("event_msg", json!({"type":"turn_aborted","turn_id":"a"})),
            record("event_msg", json!({"type":"task_started","turn_id":"b"})),
            output("final_answer", ANSWER),
        ],
    ] {
        for with_complete_turn in [false, true] {
            if with_complete_turn {
                extra.splice(0..0, turn("完整提问", "完整回复"));
            }
            let err = reject_rollout(&extra, &[]);
            assert!(
                matches!(&err, MigrationError::SourceUnreadable { reason, .. }
                if reason.contains("同一轮")),
                "{err:?}"
            );
        }
    }
}

#[test]
#[serial_test::serial]
fn native_turn_context_preserves_open_questions_around_an_answered_turn() {
    let rows = [
        header(Some("0.166.0")),
        in_turn(input("user", "user.text", "开放提问"), "a"),
        record("turn_context", json!({"turn_id":"b"})),
        input("user", "user.text", QUESTION),
        retained_in_turn(output("final_answer", ANSWER), "b"),
        output("final_answer", "同轮补充"),
        record("turn_context", json!({"turn_id":"c"})),
        in_turn(input("user", "user.text", "尚待回答"), "c"),
    ];
    for compressed in [false, true] {
        let session = roundtrip(&rows, compressed);
        assert_eq!(session.messages.len(), 5);
        assert_eq!(session.extraction.open_user_messages, [0, 4]);
    }
}

// These rollouts came from codex-cli 0.166.0 and a synthetic local model.
// The files omit host configuration and usage telemetry. Native turn and item
// IDs, completion evidence and exact question/answer pairs are preserved.
#[test]
#[serial_test::serial]
fn generated_0166_single_multi_and_tool_rollouts_roundtrip() {
    use MessageKind::{AssistantFinal, UserText};
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/session-migration/fixtures/codex-0.166.0");
    for (name, expected, tool_events) in [
        (
            "phased",
            vec![
                (UserText, "Fixture question 1"),
                (AssistantFinal, "Fixture answer 1"),
            ],
            0,
        ),
        (
            "multi",
            vec![
                (UserText, "Fixture question 1"),
                (AssistantFinal, "Fixture answer 1"),
                (UserText, "Fixture question 2"),
                (AssistantFinal, "Fixture answer 2"),
            ],
            0,
        ),
        (
            "tool",
            vec![
                (UserText, "Fixture question 1"),
                (AssistantFinal, "Fixture answer 2"),
            ],
            2,
        ),
    ] {
        let raw = std::fs::read_to_string(fixtures.join(format!("{name}.jsonl"))).unwrap();
        let rows: Vec<Value> = raw
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        for compressed in [false, true] {
            let session = roundtrip(&rows, compressed);
            assert_messages(&session, &expected);
            assert_eq!(session.origin.cli_version.as_deref(), Some("0.166.0"));
            assert_eq!(session.extraction.omitted.tool_events, tool_events);
        }
    }
}

#[test]
#[serial_test::serial]
fn codex_0166_local_image_wrapper_never_leaks_host_path_into_user_text() {
    let secret_path = r"C:\Users\secret\photo.png";
    let open_tag = format!("<image name=[Image #1] path=\"{secret_path}\">");
    let prompt_text = "请解释这张图片里的报错";
    let answer_text = "已经定位到配置项缺失。";
    let turn_id = "turn-image-leak-1";
    let records = vec![
        header(Some("0.166.0")),
        record(
            "event_msg",
            json!({"type": "task_started", "turn_id": turn_id}),
        ),
        response(json!({
            "type": "message",
            "id": "msg-user-img-1",
            "role": "user",
            "content": [
                {"type": "input_text", "text": open_tag},
                {"type": "input_image", "image_url": "data:image/png;base64,AA=="},
                {"type": "input_text", "text": "</image>"},
                {"type": "input_text", "text": prompt_text}
            ],
            "internal_chat_message_metadata_passthrough": {
                "turn_id": turn_id,
                "content_item_kinds": ["user.text", "user.image", "user.text", "user.text"]
            }
        })),
        record(
            "event_msg",
            json!({
                "type": "item_completed",
                "turn_id": turn_id,
                "item": {
                    "type": "UserMessage",
                    "id": "evt-user-img-1",
                    "content": [
                        {"type": "local_image", "path": secret_path},
                        {"type": "text", "text": prompt_text}
                    ]
                }
            }),
        ),
        record(
            "event_msg",
            json!({
                "type": "item_completed",
                "turn_id": turn_id,
                "item": {
                    "type": "AgentMessage",
                    "id": "msg-assistant-img-1",
                    "content": [{"type": "Text", "text": answer_text}]
                }
            }),
        ),
        response(json!({
            "type": "message",
            "id": "msg-assistant-img-1",
            "role": "assistant",
            "content": [{"type": "output_text", "text": answer_text}],
            "internal_chat_message_metadata_passthrough": {
                "turn_id": turn_id,
                "content_item_kinds": ["unknown"]
            }
        })),
        record(
            "event_msg",
            json!({
                "type": "task_complete",
                "turn_id": turn_id,
                "last_agent_message": answer_text
            }),
        ),
    ];

    for compressed in [false, true] {
        let session = roundtrip(&records, compressed);
        assert_messages(
            &session,
            &[
                (MessageKind::UserText, prompt_text),
                (MessageKind::AssistantFinal, answer_text),
            ],
        );
        assert!(!session.messages[0].text.contains("path="));
        assert!(!session.messages[0].text.contains(secret_path));
        assert!(!session.messages[0].text.contains("<image"));
        let serialized = serde_json::to_string(&session).unwrap();
        assert!(!serialized.contains(secret_path));
        assert!(!serialized.contains("path="));
        assert_eq!(session.extraction.omitted.attachments, 1);
        assert_eq!(session.extraction.omitted.runtime_injections, 2);
    }
}

#[test]
#[serial_test::serial]
fn codex_0166_image_only_prompt_rejects_instead_of_exporting_wrapper_tags() {
    let secret_path = r"C:\Users\secret\photo.png";
    let open_tag = format!("<image name=[Image #1] path=\"{secret_path}\">");
    let answer_text = "看到了这张图片。";
    let turn_id = "turn-image-only-1";
    let records = vec![
        header(Some("0.166.0")),
        record(
            "event_msg",
            json!({"type": "task_started", "turn_id": turn_id}),
        ),
        response(json!({
            "type": "message",
            "id": "msg-user-img-only",
            "role": "user",
            "content": [
                {"type": "input_text", "text": open_tag},
                {"type": "input_image", "image_url": "data:image/png;base64,AA=="},
                {"type": "input_text", "text": "</image>"}
            ],
            "internal_chat_message_metadata_passthrough": {
                "turn_id": turn_id,
                "content_item_kinds": ["user.text", "user.image", "user.text"]
            }
        })),
        record(
            "event_msg",
            json!({
                "type": "item_completed",
                "turn_id": turn_id,
                "item": {
                    "type": "UserMessage",
                    "id": "evt-user-img-only",
                    "content": [
                        {"type": "local_image", "path": secret_path}
                    ]
                }
            }),
        ),
        record(
            "event_msg",
            json!({
                "type": "item_completed",
                "turn_id": turn_id,
                "item": {
                    "type": "AgentMessage",
                    "id": "msg-assistant-img-only",
                    "content": [{"type": "Text", "text": answer_text}]
                }
            }),
        ),
        response(json!({
            "type": "message",
            "id": "msg-assistant-img-only",
            "role": "assistant",
            "content": [{"type": "output_text", "text": answer_text}],
            "internal_chat_message_metadata_passthrough": {
                "turn_id": turn_id,
                "content_item_kinds": ["unknown"]
            }
        })),
        record(
            "event_msg",
            json!({
                "type": "task_complete",
                "turn_id": turn_id,
                "last_agent_message": answer_text
            }),
        ),
    ];

    let root = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(root.path());
    let source = root.path().join("rollout.jsonl");
    write_rollout(&source, &records);
    let db = Database::memory().unwrap();
    let err = identity::with_local_state_dir(root.path(), || {
        preview_session(&db, "codex", source.to_str().unwrap()).unwrap_err()
    });
    assert!(
        matches!(err, MigrationError::FinalAnswerIndeterminate { .. }),
        "{err:?}"
    );
}
