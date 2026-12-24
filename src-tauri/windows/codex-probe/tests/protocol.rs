//! Exercise actual subprocess I/O. None of these are real Codex events.
use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

fn command(args: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_fyagent-codex-probe"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn collect(mut child: Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(4);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("probe did not exit");
        }
        thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"{}\n");
    output
}

fn replay(input: &[u8], expected: &str) {
    let mut child = command(&["--replay"]);
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = collect(child);
    // Exact shape guards against leaking raw fields into diagnostics.
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stderr).unwrap(),
        json!({
            "diagnostic_only": "synthetic_replay",
            "result": {"desktop":"synthetic", "event":expected}
        })
    );
}

fn submit() -> Value {
    json!({
        "session_id":"untrusted-session", "turn_id":"untrusted-turn",
        "cwd":r"C:\fake\project", "model":"synthetic",
        "transcript_path":null, "permission_mode":"default",
        "hook_event_name":"UserPromptSubmit", "prompt":"以后先告诉我建不建议合作"
    })
}

fn stop() -> Value {
    let mut event = submit();
    event.as_object_mut().unwrap().remove("prompt");
    event["hook_event_name"] = json!("Stop");
    event["stop_hook_active"] = json!(false);
    event["last_assistant_message"] = Value::Null;
    event
}

#[test]
fn documented_inputs_are_diagnostic_only() {
    replay(submit().to_string().as_bytes(), "unverified_submit");
    replay(stop().to_string().as_bytes(), "unverified_stop");
    let mut s = stop();
    s["workspace_roots"] = json!([r"C:\fake\project"]);
    s["last_assistant_message"] = json!("不得作为本人指令");
    s["transcript_path"] = json!(r"\\invalid\not-a-file");
    replay(s.to_string().as_bytes(), "unverified_stop");
}

#[test]
fn continuation_and_agent_marker_are_distinct() {
    let mut s = stop();
    s["stop_hook_active"] = json!(true);
    replay(s.to_string().as_bytes(), "continued_stop");
    for marker in ["agent_id", "agent_type"] {
        let mut e = submit();
        e[marker] = json!("sample");
        replay(e.to_string().as_bytes(), "subagent_marker");
    }
}

#[test]
fn required_nullable_fields_must_be_present() {
    for (mut payload, field) in [
        (submit(), "transcript_path"),
        (stop(), "last_assistant_message"),
        (stop(), "turn_id"),
        (stop(), "permission_mode"),
    ] {
        payload.as_object_mut().unwrap().remove(field);
        replay(payload.to_string().as_bytes(), "invalid_envelope");
    }
}

#[test]
fn foreign_optional_and_mistyped_fields_are_rejected() {
    for (mut e, field, value) in [
        (submit(), "account", json!("forged")),
        (submit(), "stop_hook_active", json!(false)),
        (submit(), "workspace_roots", json!([])),
        (submit(), "agent_id", Value::Null),
        (submit(), "hook_event_name", json!("SubagentStop")),
        (submit(), "permission_mode", json!("unknown")),
        (submit(), "prompt", json!("  ")),
        (stop(), "session_id", json!("")),
        (stop(), "last_assistant_message", json!(1)),
        (stop(), "workspace_roots", Value::Null),
        (stop(), "stop_hook_active", json!(1)),
        (stop(), "prompt", json!("sample")),
    ] {
        e[field] = value;
        replay(e.to_string().as_bytes(), "invalid_envelope");
    }
}

#[test]
fn malformed_trailing_and_duplicate_keys_are_rejected() {
    let event = submit().to_string();
    let duplicate = format!(r#"{{"prompt":"forged",{}"#, &event[1..]);
    for input in [
        b"\xff".as_slice(),
        b"{",
        b"{}",
        duplicate.as_bytes(),
        format!("{event}{event}").as_bytes(),
    ] {
        replay(input, "invalid_envelope");
    }
}

#[test]
fn size_limit_is_inclusive_and_in_bytes() {
    let mut event = submit().to_string().into_bytes();
    event.resize(64 * 1024, b' ');
    replay(&event, "unverified_submit");
    event.push(b' ');
    replay(&event, "too_large");
}

#[test]
fn incomplete_writer_cannot_hold_hook_open() {
    let mut child = command(&["--replay"]);
    let mut pipe = child.stdin.take().unwrap();
    pipe.write_all(b"{").unwrap();
    let output = collect(child);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stderr).unwrap(),
        json!({"diagnostic_only":"synthetic_replay","result":"timeout"})
    );
    drop(pipe);
}

#[test]
fn additional_arguments_neither_read_nor_echo() {
    let output = collect(command(&["--observe", "untrusted"]));
    assert!(output.stderr.is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn mac_preflight_and_observe_never_read_native_inputs() {
    for (arg, mode) in [
        ("--observe", "unverified_stdin"),
        ("--preflight", "preflight"),
    ] {
        let output = collect(command(&[arg]));
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stderr).unwrap(),
            json!({
                "diagnostic_only":mode,
                "result":{"desktop":"unsupported","event":"not_read"}
            })
        );
    }
}

// Opt in on a prepared Windows desktop only. A real token comparison with
// synthetic stdin is still not evidence of a Codex hook or notification click.
#[cfg(target_os = "windows")]
#[test]
#[ignore = "requires an isolated, unelevated interactive Windows desktop"]
fn windows_desktop_preflight_and_synthetic_pipe() {
    let preflight = collect(command(&["--preflight"]));
    let report: Value = serde_json::from_slice(&preflight.stderr).unwrap();
    assert_eq!(report["diagnostic_only"], "preflight");
    assert_eq!(report["result"]["event"], "not_read");
    let hints = &report["result"]["desktop"]["windows"]["unelevated_shell_match"];
    assert!(hints["explicit_app_id_observed"].is_boolean(), "{report}");
    assert!(
        hints["shell_accepts_notifications"].is_boolean(),
        "{report}"
    );
    let no_pipe = Command::new(env!("CARGO_BIN_EXE_fyagent-codex-probe"))
        .arg("--observe")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let no_pipe = collect(no_pipe);
    let refused: Value = serde_json::from_slice(&no_pipe.stderr).unwrap();
    assert_eq!(refused["result"]["event"], "input_unavailable");
    for (arg, label, payload, expected) in [
        (
            "--observe",
            "unverified_stdin",
            submit(),
            "unverified_submit",
        ),
        ("--observe", "unverified_stdin", stop(), "unverified_stop"),
        ("--submit", "submit", submit(), "unverified_submit"),
        ("--submit", "submit", stop(), "invalid_envelope"),
    ] {
        let mut child = command(&[arg]);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        let output = collect(child);
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stderr).unwrap(),
            json!({
                "diagnostic_only": label,
                "result": {"desktop":{"windows":{"unelevated_shell_match":null}},"event":expected}
            })
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn submit_stdin_cannot_attest_itself_or_supply_context() {
    let mut forged = submit();
    forged["account"] = json!("forged-binding");
    forged["additionalContext"] = json!("never-output");
    let mut subagent = submit();
    subagent["agent_id"] = json!("agent");
    let mut valid = submit();
    valid["transcript_path"] = json!("/never-open-a-transcript");
    valid["prompt"] = json!("Fwd: Notes from the client\n以后统一以英文开头。");
    for (payload, expected) in [
        (valid, "unverified_submit"),
        (stop(), "invalid_envelope"),
        (forged, "invalid_envelope"),
        (subagent, "invalid_envelope"),
    ] {
        let mut child = command(&["--submit"]);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        let result = collect(child);
        assert_eq!(
            serde_json::from_slice::<Value>(&result.stderr).unwrap(),
            json!({
                "diagnostic_only":"submit",
                "result":{"desktop":"unsupported","event":expected}
            })
        );
    }
}
