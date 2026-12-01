//! Synthetic rollouts through the same preview, export and readback as the desktop commands.
use super::*;
use crate::session_manager::migrate::{model::MessageKind, restore};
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
fn ordinary_sources_roundtrip_by_shape_and_preserve_reported_version() {
    for version in [
        Some("0.154.0"),
        Some("0.166.0"),
        Some("0.171.0"),
        Some("0.180.0"),
        None,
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
        }
    }
}

#[test]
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

// These rollouts came from codex-cli 0.166.0 and a synthetic local model.
// The files omit host configuration and usage telemetry. Native turn and item
// IDs, completion evidence and exact question/answer pairs are preserved.
#[test]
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
