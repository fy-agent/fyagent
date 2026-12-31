#![cfg(test)]
use super::*;
use serial_test::serial;
use sha2::Digest;

struct HomeGuard(Option<std::ffi::OsString>);

impl HomeGuard {
    fn set(home: &Path) -> Self {
        let guard = Self(std::env::var_os("FYAGENT_TEST_HOME"));
        std::env::set_var("FYAGENT_TEST_HOME", home);
        guard
    }
}

impl Drop for HomeGuard {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
    }
}

fn command(value: &str, timeout: Option<u16>) -> QoderHookCommand {
    QoderHookCommand {
        kind: QoderHookType::Command,
        command: value.to_string(),
        timeout,
    }
}

fn group(event: QoderHookEvent, matcher: Option<&str>, value: &str) -> QoderHookGroup {
    QoderHookGroup {
        event,
        matcher: matcher.map(str::to_string),
        hooks: vec![command(value, Some(60))],
    }
}

fn request(revision: Option<String>, groups: Vec<QoderHookGroup>) -> SaveQoderworkHooksRequest {
    SaveQoderworkHooksRequest {
        expected_revision: revision,
        groups,
        overwrite_token: None,
    }
}

fn paths(temp: &tempfile::TempDir) -> QoderPaths {
    QoderPaths::from_home(temp.path())
}

fn seed(paths: &QoderPaths, value: Value) {
    fs::create_dir_all(&paths.directory).unwrap();
    fs::write(&paths.settings, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
}

fn token(outcome: SaveQoderworkHooksOutcome) -> String {
    match outcome {
        SaveQoderworkHooksOutcome::OverwriteConfirmationRequired { token } => token,
        other => panic!("expected confirmation token, got {other:?}"),
    }
}

#[tokio::test]
#[serial]
async fn missing_read_is_side_effect_free_and_restart_is_always_required() {
    let temp = tempfile::tempdir().unwrap();
    let _home = HomeGuard::set(temp.path());
    let snapshot = get_qoderwork_hooks(&QoderHooksState::new()).await.unwrap();
    assert_eq!(
        snapshot,
        QoderHooksSnapshot {
            revision: None,
            exists: false,
            groups: Vec::new(),
            restart_required: true,
            supported_structure: true,
        }
    );
    assert!(!temp.path().join(".qoderwork").exists());
}

#[test]
fn projection_accepts_only_the_documented_shape_and_events() {
    let key = random_mac_key();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "theme": "dark",
        "hooks": {
            "SessionStart": [{
                "matcher": "startup|resume",
                "hooks": [{"type":"command","command":"notify", "timeout":30}]
            }],
            "Stop": [{"hooks":[{"type":"command","command":"check"}]}]
        }
    }))
    .unwrap();
    let loaded = load_document_bytes(Some(bytes), &key).unwrap();
    assert!(loaded.supported_structure);
    assert_eq!(loaded.groups.len(), 2);
    assert_eq!(loaded.groups[0].event, QoderHookEvent::SessionStart);
    assert_eq!(loaded.groups[1].hooks[0].timeout, None);
}

#[test]
fn invalid_json_non_object_and_unsupported_values_are_controlled() {
    let key = random_mac_key();
    assert_eq!(
        load_document_bytes(Some(b"not-json".to_vec()), &key)
            .unwrap_err()
            .code(),
        QoderHooksErrorCode::InvalidJson
    );
    assert_eq!(
        load_document_bytes(Some(b"[]".to_vec()), &key)
            .unwrap_err()
            .code(),
        QoderHooksErrorCode::RootNotObject
    );
    for value in [
        serde_json::json!({"hooks": []}),
        serde_json::json!({"hooks": {"Unknown": []}}),
        serde_json::json!({"hooks":{"Stop":[{"extra":"raw","hooks":[]}]}}),
        serde_json::json!({"hooks":{"Stop":[{"hooks":[{"type":"prompt","command":"secret"}]}]}}),
    ] {
        let loaded = load_document_bytes(Some(serde_json::to_vec(&value).unwrap()), &key).unwrap();
        assert!(!loaded.supported_structure);
    }
}

#[test]
fn unsupported_raw_commands_never_cross_the_snapshot_or_error_boundary() {
    let sentinel = "RAW-UNKNOWN-QODER-COMMAND-SENTINEL";
    let loaded = load_document_bytes(
        Some(
            serde_json::to_vec(&serde_json::json!({
                "hooks": {
                    "Stop": [{
                        "hooks": [{"type":"prompt", "command": sentinel, "private": sentinel}]
                    }]
                }
            }))
            .unwrap(),
        ),
        &random_mac_key(),
    )
    .unwrap();
    let snapshot = snapshot_from_loaded(&loaded);
    assert!(!snapshot.supported_structure);
    assert!(snapshot.groups.is_empty());
    assert!(!serde_json::to_string(&snapshot).unwrap().contains(sentinel));
    assert!(
        !QoderHooksError::new(QoderHooksErrorCode::UnsupportedStructure)
            .to_string()
            .contains(sentinel)
    );
}

#[test]
fn public_snapshot_and_save_outcomes_use_the_exact_camel_case_wire() {
    let snapshot = QoderHooksSnapshot {
        revision: Some("opaque".to_string()),
        exists: true,
        groups: vec![group(QoderHookEvent::Stop, None, "command")],
        restart_required: true,
        supported_structure: true,
    };
    assert_eq!(
        serde_json::to_value(SaveQoderworkHooksOutcome::Saved {
            snapshot: snapshot.clone()
        })
        .unwrap(),
        serde_json::json!({
            "state": "saved",
            "snapshot": {
                "revision": "opaque",
                "exists": true,
                "groups": [{
                    "event": "Stop",
                    "hooks": [{"type":"command", "command":"command", "timeout":60}]
                }],
                "restartRequired": true,
                "supportedStructure": true
            }
        })
    );
    assert_eq!(
        serde_json::to_value(SaveQoderworkHooksOutcome::OverwriteConfirmationRequired {
            token: "opaque-token".to_string()
        })
        .unwrap(),
        serde_json::json!({
            "state": "overwrite_confirmation_required",
            "token": "opaque-token"
        })
    );
}

#[tokio::test]
#[serial]
async fn save_preserves_unknown_top_level_fields_and_writes_backup_first() {
    let temp = tempfile::tempdir().unwrap();
    let _home = HomeGuard::set(temp.path());
    let paths = paths(&temp);
    seed(
        &paths,
        serde_json::json!({"theme":{"custom":true},"hooks":{}}),
    );
    let state = QoderHooksState::new();
    let before = get_qoderwork_hooks(&state).await.unwrap();
    let original = fs::read(&paths.settings).unwrap();
    let outcome = save_qoderwork_hooks(
        &state,
        request(
            before.revision,
            vec![group(QoderHookEvent::PreToolUse, Some("Bash"), "guard")],
        ),
    )
    .await
    .unwrap();
    let SaveQoderworkHooksOutcome::Saved { snapshot } = outcome else {
        panic!("save should commit");
    };
    assert_eq!(snapshot.groups.len(), 1);
    assert_eq!(fs::read(&paths.backup).unwrap(), original);
    let root: Value = serde_json::from_slice(&fs::read(&paths.settings).unwrap()).unwrap();
    assert_eq!(root["theme"], serde_json::json!({"custom":true}));
    assert_eq!(
        root["hooks"]["PreToolUse"][0]["hooks"][0]["type"],
        "command"
    );
    assert!(fs::read_dir(&paths.directory).unwrap().all(|entry| !entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .contains(".tmp.")));
}

#[tokio::test]
#[serial]
async fn revision_drift_writes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let _home = HomeGuard::set(temp.path());
    let paths = paths(&temp);
    seed(&paths, serde_json::json!({"hooks":{}}));
    let state = QoderHooksState::new();
    let stale = get_qoderwork_hooks(&state).await.unwrap().revision;
    fs::write(&paths.settings, br#"{"external":true,"hooks":{}}"#).unwrap();
    let authoritative = fs::read(&paths.settings).unwrap();
    assert_eq!(
        save_qoderwork_hooks(
            &state,
            request(stale, vec![group(QoderHookEvent::Stop, None, "command")]),
        )
        .await
        .unwrap(),
        SaveQoderworkHooksOutcome::ConcurrentModification
    );
    assert_eq!(fs::read(&paths.settings).unwrap(), authoritative);
    assert!(!paths.backup.exists());
}

#[tokio::test]
#[serial]
async fn destructive_save_token_is_request_bound_expiring_and_one_use() {
    let temp = tempfile::tempdir().unwrap();
    let _home = HomeGuard::set(temp.path());
    let paths = paths(&temp);
    seed(
        &paths,
        serde_json::json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":"old"}]}]}}),
    );
    let state = QoderHooksState::new();
    let snapshot = get_qoderwork_hooks(&state).await.unwrap();
    let next = request(
        snapshot.revision.clone(),
        vec![group(QoderHookEvent::Stop, None, "new")],
    );
    let issued = token(save_qoderwork_hooks(&state, next.clone()).await.unwrap());

    let mut mismatched = next.clone();
    mismatched.groups[0].hooks[0].command = "different".to_string();
    mismatched.overwrite_token = Some(issued.clone());
    assert_eq!(
        save_qoderwork_hooks(&state, mismatched)
            .await
            .unwrap_err()
            .code(),
        QoderHooksErrorCode::OverwriteTokenInvalid
    );
    let mut reused = next.clone();
    reused.overwrite_token = Some(issued);
    assert_eq!(
        save_qoderwork_hooks(&state, reused)
            .await
            .unwrap_err()
            .code(),
        QoderHooksErrorCode::OverwriteTokenInvalid
    );

    let expiring = token(save_qoderwork_hooks(&state, next.clone()).await.unwrap());
    state.expire_token(&expiring);
    let mut expired = next;
    expired.overwrite_token = Some(expiring);
    assert_eq!(
        save_qoderwork_hooks(&state, expired)
            .await
            .unwrap_err()
            .code(),
        QoderHooksErrorCode::OverwriteTokenExpired
    );
    assert!(!paths.backup.exists());
}

#[tokio::test]
#[serial]
async fn repeated_confirmation_preflights_keep_pending_capabilities_bounded() {
    let temp = tempfile::tempdir().unwrap();
    let _home = HomeGuard::set(temp.path());
    let paths = paths(&temp);
    seed(
        &paths,
        serde_json::json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":"old"}]}]}}),
    );
    let state = QoderHooksState::new();
    let snapshot = get_qoderwork_hooks(&state).await.unwrap();
    let next = request(
        snapshot.revision,
        vec![group(QoderHookEvent::Stop, None, "new")],
    );
    let mut tokens = Vec::new();
    for _ in 0..(MAX_PENDING_OVERWRITES + 5) {
        tokens.push(token(
            save_qoderwork_hooks(&state, next.clone()).await.unwrap(),
        ));
    }
    assert_eq!(state.pending().len(), MAX_PENDING_OVERWRITES);

    let mut evicted = next.clone();
    evicted.overwrite_token = Some(tokens[0].clone());
    assert_eq!(
        save_qoderwork_hooks(&state, evicted)
            .await
            .unwrap_err()
            .code(),
        QoderHooksErrorCode::OverwriteTokenInvalid
    );

    let mut newest = next;
    newest.overwrite_token = tokens.last().cloned();
    assert!(matches!(
        save_qoderwork_hooks(&state, newest).await.unwrap(),
        SaveQoderworkHooksOutcome::Saved { .. }
    ));
}

#[tokio::test]
#[serial]
async fn confirmed_destructive_save_commits_and_token_cannot_be_reused() {
    let temp = tempfile::tempdir().unwrap();
    let _home = HomeGuard::set(temp.path());
    let paths = paths(&temp);
    seed(
        &paths,
        serde_json::json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":"old"}]}]}}),
    );
    let state = QoderHooksState::new();
    let snapshot = get_qoderwork_hooks(&state).await.unwrap();
    let mut next = request(
        snapshot.revision,
        vec![group(QoderHookEvent::Stop, None, "new")],
    );
    next.overwrite_token = Some(token(
        save_qoderwork_hooks(&state, next.clone()).await.unwrap(),
    ));
    let saved = save_qoderwork_hooks(&state, next.clone()).await.unwrap();
    assert!(matches!(saved, SaveQoderworkHooksOutcome::Saved { .. }));
    assert_eq!(
        save_qoderwork_hooks(&state, next).await.unwrap_err().code(),
        QoderHooksErrorCode::OverwriteTokenInvalid
    );
}

#[test]
fn revision_is_an_opaque_hmac_not_a_bare_digest() {
    let bytes = br#"{"hooks":{}}"#;
    let key = random_mac_key();
    let revision = revision_for(&key, bytes);
    assert_eq!(revision.len(), 64);
    assert_ne!(revision, format!("{:x}", Sha256::digest(bytes)));
    assert_ne!(revision, revision_for(&random_mac_key(), bytes));
}

#[test]
fn bounds_reject_commands_matchers_timeouts_and_total_counts_without_execution() {
    let too_long = "x".repeat(MAX_COMMAND_BYTES + 1);
    assert_eq!(
        validate_groups(&[group(QoderHookEvent::Stop, None, &too_long)])
            .unwrap_err()
            .code(),
        QoderHooksErrorCode::InvalidRequest
    );
    let matcher = "m".repeat(MAX_MATCHER_BYTES + 1);
    assert!(validate_groups(&[group(QoderHookEvent::Stop, Some(&matcher), "ok")]).is_err());
    assert!(validate_groups(&[QoderHookGroup {
        event: QoderHookEvent::Stop,
        matcher: None,
        hooks: vec![command("ok", Some(0))],
    }])
    .is_err());
    assert!(validate_groups(&[QoderHookGroup {
        event: QoderHookEvent::Stop,
        matcher: None,
        hooks: vec![command("ok", Some(MAX_TIMEOUT_SECONDS + 1))],
    }])
    .is_err());
}

#[tokio::test]
#[serial]
async fn oversized_file_is_rejected_before_json_parsing() {
    let temp = tempfile::tempdir().unwrap();
    let _home = HomeGuard::set(temp.path());
    let paths = paths(&temp);
    fs::create_dir_all(&paths.directory).unwrap();
    let file = fs::File::create(&paths.settings).unwrap();
    file.set_len(MAX_DOCUMENT_BYTES + 1).unwrap();
    drop(file);
    let error = get_qoderwork_hooks(&QoderHooksState::new())
        .await
        .unwrap_err();
    assert_eq!(error.code(), QoderHooksErrorCode::DocumentTooLarge);
}

#[test]
fn debug_errors_revisions_tokens_and_requests_never_expose_command_sentinels() {
    let sentinel = "QODER-SECRET-COMMAND-SENTINEL";
    let request = SaveQoderworkHooksRequest {
        expected_revision: Some(format!("revision-{sentinel}")),
        groups: vec![group(QoderHookEvent::Stop, Some(sentinel), sentinel)],
        overwrite_token: Some(format!("token-{sentinel}")),
    };
    let outputs = [
        format!("{request:?}"),
        format!("{:?}", request.groups[0]),
        QoderHooksError::new(QoderHooksErrorCode::InvalidRequest).to_string(),
        serde_json::to_string(&QoderHooksErrorDto::from(QoderHooksError::new(
            QoderHooksErrorCode::InvalidRequest,
        )))
        .unwrap(),
    ];
    for output in outputs {
        assert!(!output.contains(sentinel));
    }
}

#[cfg(target_os = "windows")]
#[tokio::test]
#[serial]
async fn windows_reparse_directory_and_hardlinked_leaf_fail_closed() {
    use std::process::{Command, Stdio};

    let temp = tempfile::tempdir().unwrap();
    let _home = HomeGuard::set(temp.path());
    let redirected = tempfile::tempdir().unwrap();
    let qoder = temp.path().join(".qoderwork");
    let status = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(&qoder)
        .arg(redirected.path())
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        get_qoderwork_hooks(&QoderHooksState::new())
            .await
            .unwrap_err()
            .code(),
        QoderHooksErrorCode::ReadFailed
    );
    assert!(fs::read_dir(redirected.path()).unwrap().next().is_none());

    fs::remove_dir(&qoder).unwrap();
    fs::create_dir(&qoder).unwrap();
    let source = temp.path().join("source.json");
    fs::write(&source, br#"{"hooks":{}}"#).unwrap();
    fs::hard_link(&source, qoder.join(SETTINGS_FILE_NAME)).unwrap();
    assert_eq!(
        get_qoderwork_hooks(&QoderHooksState::new())
            .await
            .unwrap_err()
            .code(),
        QoderHooksErrorCode::ReadFailed
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_missing_primary_create_race_is_concurrent_and_writes_no_backup() {
    let temp = tempfile::tempdir().unwrap();
    let paths = paths(&temp);
    let mut storage = FixedDocumentStorage::open(&paths, true).unwrap();
    let mut snapshot = storage.snapshot_settings().unwrap();
    assert!(snapshot.bytes().is_none());

    let raced = br#"{"external":true,"hooks":{}}"#;
    fs::write(&paths.settings, raced).unwrap();
    assert_eq!(
        storage.commit(&mut snapshot, br#"{"hooks":{}}"#),
        Err(CommitError::Concurrent)
    );
    assert_eq!(fs::read(&paths.settings).unwrap(), raced);
    assert!(!paths.backup.exists());
    assert!(fs::read_dir(&paths.directory).unwrap().all(|entry| !entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .contains(".tmp.")));
}
