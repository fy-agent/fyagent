#![cfg(test)]
use super::*;

#[test]
fn a_relative_or_missing_target_directory_is_refused() {
    assert_eq!(
        resolve_workspace("relative/dir").unwrap_err().code(),
        "targetDirectoryNotFound"
    );
    assert_eq!(
        resolve_workspace("/definitely/not/here/fyagent")
            .unwrap_err()
            .code(),
        "targetDirectoryNotFound"
    );
}

#[test]
fn an_existing_directory_resolves_to_a_canonical_path() {
    let dir = tempfile::tempdir().expect("temp dir");
    let resolved = resolve_workspace(&dir.path().to_string_lossy()).expect("resolve");
    assert!(resolved.is_absolute());
    assert!(resolved.is_dir());
}

#[test]
fn a_file_is_not_a_target_directory() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("package.json");
    std::fs::write(&file, b"{}").expect("write");
    assert_eq!(
        resolve_workspace(&file.to_string_lossy())
            .unwrap_err()
            .code(),
        "targetDirectoryNotFound"
    );
}

#[test]
#[serial_test::serial]
fn a_resume_invocation_pins_the_executable_and_the_store() {
    let writer = native::writer_for("codex").expect("codex writer");
    let session_id = "d48fbc0c-029c-4143-8794-c26891c02bf3";
    let home = tempfile::tempdir().expect("temp home");
    let _home = crate::config::TestHomeGuard::set(home.path());

    let missing = resume_invocation(writer, session_id).expect_err("must refuse when uninstalled");
    assert_eq!(missing.code(), "providerNotInstalled");

    // The first installer directory is shared by both desktop platforms.
    // Only resolve the quoted path here. Never run the fixture.
    let executable = home.path().join(".local/bin").join("codex");
    std::fs::create_dir_all(executable.parent().expect("installer dir"))
        .expect("create installer dir");
    std::fs::write(&executable, b"").expect("write placeholder launcher");

    let store_dir = home.path().join(".codex");
    let command = resume_invocation(writer, session_id).expect("invocation");
    let quoted_executable = shell_quote(&executable.to_string_lossy());
    let pinned_store = format!("CODEX_HOME={}", shell_quote(&store_dir.to_string_lossy()));
    assert_eq!(
        command,
        format!("{pinned_store} {quoted_executable} resume {session_id}")
    );
    // A bare launcher name would be resolved by the login shell's PATH,
    // which is the installation this feature may never have touched.
    assert!(!command.starts_with("codex "), "{command}");
}

#[test]
fn a_provider_without_a_verified_resume_is_refused_rather_than_guessed() {
    let writer = native::writer_for("hermes").expect("hermes writer");
    let error = resume_invocation(writer, "session123").expect_err("must refuse");
    assert_eq!(error.code(), "nativeProtocolFailed");
}

#[test]
fn a_hostile_native_id_never_reaches_a_terminal() {
    let writer = native::writer_for("codex").expect("codex writer");
    for hostile in [
        "x; touch /tmp/fyagent-restore-injection #",
        "$(touch /tmp/fyagent-restore-substitution)",
        "--dangerously-bypass-approvals-and-sandbox",
        "",
    ] {
        let error = resume_invocation(writer, hostile).expect_err(hostile);
        assert_eq!(error.code(), "identityFieldInvalid", "{hostile}");
    }
}

#[test]
fn shell_quoting_neutralizes_a_hostile_store_path() {
    assert_eq!(shell_quote("/tmp/$(id -un)"), "'/tmp/$(id -un)'");
    assert_eq!(shell_quote("/tmp/it's"), r"'/tmp/it'\''s'");
}

#[test]
fn selection_is_by_snapshot_id_and_missing_ids_fail_closed() {
    let sessions = vec![sample_session("fys1:a"), sample_session("fys1:b")];
    assert!(select_sessions(&sessions, &[]).is_err());

    let one = select_sessions(&sessions, &["fys1:b".to_string()]).expect("one");
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].snapshot_id, "fys1:b");

    let error = select_sessions(&sessions, &["fys1:missing".to_string()]).unwrap_err();
    assert_eq!(error.code(), "packageMalformed");
}

fn sample_session(snapshot_id: &str) -> MigratableSession {
    session_from("fyo1:origin", snapshot_id, "codex")
}

/// A session whose digest and snapshot ID are the real computed ones, so
/// it survives `write_package`. Different `text` means a different
/// snapshot of the same origin, which is what the conflict cases need.
fn valid_session(origin_id: &str, text: &str, provider_id: &str) -> MigratableSession {
    let mut session = session_from(origin_id, "", provider_id);
    session.messages[0].text = text.to_string();
    session.content_digest = identity::content_digest(&session.messages);
    session.snapshot_id = identity::snapshot_id(origin_id, &session.content_digest);
    session
}

fn session_from(origin_id: &str, snapshot_id: &str, provider_id: &str) -> MigratableSession {
    use super::super::model::{
        ExtractionReport, MessageKind, MigratableMessage, OmittedCounts, OriginIdentity, PathFamily,
    };
    MigratableSession {
        snapshot_id: snapshot_id.to_string(),
        content_digest: format!("fyc1:{snapshot_id}"),
        origin: OriginIdentity {
            origin_id: origin_id.to_string(),
            provider_id: provider_id.to_string(),
            session_id: None,
            cli_version: None,
            store_fingerprint: None,
        },
        title: None,
        created_at: None,
        last_active_at: None,
        workspace_label: None,
        messages: vec![MigratableMessage {
            seq: 0,
            kind: MessageKind::UserText,
            text: "hello".to_string(),
            ts: None,
        }],
        extraction: ExtractionReport {
            rule_id: "codex.rollout.phase-v1".to_string(),
            rule_verified_versions: vec!["=0.154.0".to_string()],
            open_user_messages: vec![0],
            omitted: OmittedCounts::default(),
            source_path_family: PathFamily::Posix,
        },
    }
}

// —— orchestration against a fake target ————————————————————————
//
// These exercise the production path: real receipt table, real claim,
// real ordering, real stage decisions. Only the native call is replaced,
// because the questions here — does a repeated action write twice, does
// an unknown outcome get retried — are about the orchestration and
// cannot be answered by testing a writer.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex as StdMutex;

/// What the fake target does on one `restore` call.
#[derive(Clone, Copy)]
enum Act {
    /// Record the ID first, then report a successful write.
    Write,
    /// Record the ID, then prove nothing was written. Retryable.
    RecordThenFail,
    /// Return without being able to rule out a partial write.
    Unresolved,
}

/// What its read channel answers.
#[derive(Clone, Copy)]
enum Answer {
    Visible,
    Mismatch,
    NotVisible,
    Unavailable,
}

struct FakeTarget {
    store_id: StdMutex<String>,
    acts: StdMutex<VecDeque<Act>>,
    answers: StdMutex<VecDeque<Answer>>,
    writes: AtomicUsize,
    reads: AtomicUsize,
    /// The `target_native_id` each `restore` call was handed.
    offered_ids: StdMutex<Vec<Option<String>>>,
}

impl FakeTarget {
    fn new(acts: &[Act], answers: &[Answer]) -> Self {
        Self {
            store_id: StdMutex::new("store-1".to_string()),
            acts: StdMutex::new(acts.iter().copied().collect()),
            answers: StdMutex::new(answers.iter().copied().collect()),
            writes: AtomicUsize::new(0),
            reads: AtomicUsize::new(0),
            offered_ids: StdMutex::new(Vec::new()),
        }
    }

    fn writes(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }

    fn next_act(&self) -> Act {
        self.acts.lock().unwrap().pop_front().unwrap_or(Act::Write)
    }

    fn next_answer(&self) -> Answer {
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Answer::Visible)
    }
}

impl NativeSessionWriter for FakeTarget {
    fn provider_id(&self) -> &'static str {
        "codex"
    }

    fn write_strategy(&self) -> &'static str {
        "fake.v1"
    }

    fn verified_write_versions(&self) -> &'static [&'static str] {
        &["=0.0.0"]
    }

    fn resolve_target_store_id(&self) -> MigrationResult<String> {
        Ok(self.store_id.lock().unwrap().clone())
    }

    fn restore(
        &self,
        input: &NativeRestoreInput,
        context: &dyn NativeWriteContext,
    ) -> NativeWriteOutcome {
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.offered_ids
            .lock()
            .unwrap()
            .push(input.target_native_id.clone());
        // A real writer either reuses the ID the receipt already carries
        // or mints one and persists it before touching content.
        let native_id = input
            .target_native_id
            .clone()
            .unwrap_or_else(|| format!("fake-{}", self.writes()));
        match self.next_act() {
            Act::Write => {
                if let Err(error) = context.record_native_id(&native_id) {
                    return NativeWriteOutcome::ProvenNoSideEffect { error };
                }
                NativeWriteOutcome::Written {
                    target_native_id: Some(native_id),
                    nonce_carrier: native::NonceCarrier::NotUsed,
                }
            }
            Act::RecordThenFail => {
                if let Err(error) = context.record_native_id(&native_id) {
                    return NativeWriteOutcome::ProvenNoSideEffect { error };
                }
                NativeWriteOutcome::ProvenNoSideEffect {
                    error: MigrationError::NativeProtocolFailed {
                        provider_id: "codex".to_string(),
                        method: "import".to_string(),
                        reason: "refused before writing".to_string(),
                    },
                }
            }
            Act::Unresolved => NativeWriteOutcome::Unresolved {
                error: MigrationError::NativeProtocolFailed {
                    provider_id: "codex".to_string(),
                    method: "import".to_string(),
                    reason: "the importer was killed".to_string(),
                },
            },
        }
    }

    fn verify_readback(
        &self,
        _native_id: &str,
        expected: &MigratableSession,
    ) -> MigrationResult<ReadbackVerdict> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        match self.next_answer() {
            Answer::Visible => Ok(ReadbackVerdict::Visible {
                observed_digest: expected.content_digest.clone(),
            }),
            Answer::Mismatch => Ok(ReadbackVerdict::Mismatch {
                observed: "different-digest".into(),
            }),
            Answer::NotVisible => Ok(ReadbackVerdict::NotVisible),
            Answer::Unavailable => Err(MigrationError::NativeProtocolFailed {
                provider_id: "codex".to_string(),
                method: "export".to_string(),
                reason: "the read channel did not answer".to_string(),
            }),
        }
    }

    fn locate_by_nonce(&self, _nonce: &str) -> MigrationResult<Vec<String>> {
        Ok(Vec::new())
    }
}

struct Fixture {
    _state: tempfile::TempDir,
    workspace: tempfile::TempDir,
    package_path: String,
    snapshot_ids: Vec<String>,
}

impl Fixture {
    fn new(sessions: Vec<MigratableSession>) -> Self {
        let state = tempfile::tempdir().expect("state dir");
        let workspace = tempfile::tempdir().expect("workspace");
        let package_path = workspace
            .path()
            .join("package.json")
            .to_string_lossy()
            .to_string();
        let snapshot_ids = sessions
            .iter()
            .map(|session| session.snapshot_id.clone())
            .collect();
        let package = package::build_package(sessions, 1_700_000_000_000);
        package::write_package(&package, &package_path).expect("write package");
        Self {
            _state: state,
            workspace,
            package_path,
            snapshot_ids,
        }
    }

    fn state(&self) -> &std::path::Path {
        self._state.path()
    }

    fn request(&self, request_id: &str, kind: RestoreRequestKind) -> RestoreRequest {
        RestoreRequest {
            package_path: self.package_path.clone(),
            request_id: request_id.to_string(),
            snapshot_ids: self.snapshot_ids.clone(),
            target_provider_id: "codex".to_string(),
            target_workspace: self.workspace.path().to_string_lossy().to_string(),
            request_kind: kind,
        }
    }
}

#[test]
fn repeating_one_action_writes_once() {
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::Visible, Answer::Visible]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let request = fixture.request("action-1", RestoreRequestKind::DefaultImport);

        let first = restore_with_writer(&db, &request, &target).expect("first");
        let second = restore_with_writer(&db, &request, &target).expect("second");

        assert_eq!(first[0].attempt_id, second[0].attempt_id);
        assert_eq!(first[0].stage, RestoreStage::NativeReadbackVerified);
        assert_eq!(second[0].stage, RestoreStage::NativeReadbackVerified);
        // The second call found the row already written and did not go
        // near the target again.
        assert_eq!(target.writes(), 1);
        assert_eq!(ReceiptStore::new(&db).list().expect("list").len(), 1);
    });
}

#[test]
fn a_second_action_on_the_same_snapshot_returns_the_existing_receipt() {
    // Different request ID, same default-import slot: the conversation is
    // already here and a second copy is not what the user asked for.
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::Visible]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let first = restore_with_writer(
            &db,
            &fixture.request("action-1", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect("first");
        let second = restore_with_writer(
            &db,
            &fixture.request("action-2", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect("second");

        assert_eq!(second[0].attempt_id, first[0].attempt_id);
        assert_eq!(target.writes(), 1);
    });
}

#[test]
fn an_unresolved_write_is_never_retried_into_a_duplicate() {
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(&[Act::Unresolved, Act::Write], &[Answer::Visible]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let request = fixture.request("action-1", RestoreRequestKind::DefaultImport);

        let first = restore_with_writer(&db, &request, &target).expect("first");
        assert_eq!(first[0].stage, RestoreStage::NeedsReconciliation);

        // Retrying the same action must not write again: the first
        // outcome could have left a session behind.
        let second = restore_with_writer(&db, &request, &target).expect("second");
        assert_eq!(second[0].stage, RestoreStage::NeedsReconciliation);
        assert_eq!(
            second[0].last_error.as_ref().map(|error| error.code()),
            Some("reconciliationRequired")
        );
        assert_eq!(target.writes(), 1);
    });
}

#[test]
fn a_proven_failure_retries_with_the_id_the_receipt_already_carries() {
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(&[Act::RecordThenFail, Act::Write], &[Answer::Visible]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let request = fixture.request("action-1", RestoreRequestKind::DefaultImport);

        let first = restore_with_writer(&db, &request, &target).expect("first");
        assert_eq!(first[0].stage, RestoreStage::Failed);
        let recorded = first[0]
            .target_native_id
            .clone()
            .expect("the id was recorded before the failure");

        let second = restore_with_writer(&db, &request, &target).expect("second");
        assert_eq!(second[0].stage, RestoreStage::NativeReadbackVerified);
        assert_eq!(second[0].target_native_id.as_ref(), Some(&recorded));
        assert_eq!(target.writes(), 2);

        // Minting a fresh ID on the retry would leave the receipt
        // pointing at the first, non-existent thread: the DAO refuses to
        // replace an ID that is already set.
        let offered = target.offered_ids.lock().unwrap().clone();
        assert_eq!(offered, vec![None, Some(recorded)]);
    });
}

#[test]
fn a_changed_snapshot_of_one_source_is_refused_before_any_write() {
    // Same conversation, continued and re-exported. A default import of
    // the new snapshot would silently produce a second copy of a
    // conversation the user already has.
    let first_snapshot = valid_session("fyo1:same", "first turn", "codex");
    let second_snapshot = valid_session("fyo1:same", "first turn, then another", "codex");
    let first_fixture = Fixture::new(vec![first_snapshot]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::Visible]);
    identity::with_local_state_dir(first_fixture.state(), || {
        let db = Database::memory().expect("db");
        restore_with_writer(
            &db,
            &first_fixture.request("action-1", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect("first");

        let second_fixture = Fixture::new(vec![second_snapshot]);
        let error = restore_with_writer(
            &db,
            &second_fixture.request("action-2", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect_err("the changed snapshot must be refused");
        assert_eq!(error.code(), "sourceSnapshotConflict");
        assert_eq!(target.writes(), 1);

        // Asking for an explicit extra copy is a different request and is
        // allowed, because the user said so.
        let copy = restore_with_writer(
            &db,
            &second_fixture.request("action-3", RestoreRequestKind::SaveAsNewCopy),
            &target,
        )
        .expect("explicit copy");
        assert_eq!(copy[0].stage, RestoreStage::NativeReadbackVerified);
        assert_eq!(target.writes(), 2);
    });
}

#[test]
fn a_conflict_anywhere_in_a_batch_prevents_every_write_in_it() {
    // The conflict is on the second session. If claiming were per-row,
    // the first would already be in the target by the time it surfaced,
    // and the call-level error would hide that.
    let existing = valid_session("fyo1:same", "as exported before", "codex");
    let setup = Fixture::new(vec![existing]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::Visible]);
    identity::with_local_state_dir(setup.state(), || {
        let db = Database::memory().expect("db");
        restore_with_writer(
            &db,
            &setup.request("action-1", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect("setup");
        assert_eq!(target.writes(), 1);

        let batch = Fixture::new(vec![
            valid_session("fyo1:other", "an unrelated conversation", "codex"),
            valid_session("fyo1:same", "as exported before, plus more", "codex"),
        ]);
        let error = restore_with_writer(
            &db,
            &batch.request("action-2", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect_err("the batch must be refused");
        assert_eq!(error.code(), "sourceSnapshotConflict");
        assert_eq!(
            target.writes(),
            1,
            "the innocent session must not be written"
        );
        assert_eq!(ReceiptStore::new(&db).list().expect("list").len(), 1);
    });
}

#[test]
fn a_package_from_another_product_is_refused_before_any_write() {
    let fixture = Fixture::new(vec![
        valid_session("fyo1:a", "from codex", "codex"),
        valid_session("fyo1:b", "from opencode", "opencode"),
    ]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::Visible]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let error = restore_with_writer(
            &db,
            &fixture.request("action-1", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect_err("mixed providers must be refused");
        assert_eq!(error.code(), "providerMismatch");
        assert_eq!(target.writes(), 0);
        assert!(ReceiptStore::new(&db).list().expect("list").is_empty());
    });
}

#[test]
fn two_concurrent_calls_for_one_action_write_once() {
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(
        &[Act::Write, Act::Write],
        &[Answer::Visible, Answer::Visible],
    );
    let state = fixture.state().to_path_buf();
    // Materialize the install identity once, so both threads read the
    // same one rather than racing to create it.
    identity::with_local_state_dir(&state, || {
        identity::device_binding("store-1").expect("binding");
    });
    let db = Database::memory().expect("db");
    let request = fixture.request("action-1", RestoreRequestKind::DefaultImport);

    let results = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let state = state.clone();
                let db = &db;
                let request = &request;
                let target = &target;
                scope.spawn(move || {
                    identity::with_local_state_dir(&state, || {
                        restore_with_writer(db, request, target)
                    })
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("thread"))
            .collect::<Vec<_>>()
    });

    for result in &results {
        let attempts = result.as_ref().expect("both calls succeed");
        assert_eq!(attempts.len(), 1);
    }
    assert_eq!(target.writes(), 1);
    identity::with_local_state_dir(&state, || {
        assert_eq!(ReceiptStore::new(&db).list().expect("list").len(), 1);
    });
}

#[test]
fn a_read_channel_that_does_not_answer_leaves_the_write_evidence_alone() {
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::Unavailable]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let attempts = restore_with_writer(
            &db,
            &fixture.request("action-1", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect("restore");

        // The write succeeded and verification could not run. Neither
        // fact may be upgraded into the other.
        assert_eq!(attempts[0].stage, RestoreStage::NativeWritten);
        assert_eq!(
            attempts[0].last_error.as_ref().map(|error| error.code()),
            Some("nativeProtocolFailed")
        );
    });
}

#[test]
fn an_empty_selection_cannot_claim_or_write_an_entire_package() {
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::Visible]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let mut request = fixture.request("action-empty", RestoreRequestKind::DefaultImport);
        request.snapshot_ids.clear();
        assert!(restore_with_writer(&db, &request, &target).is_err());
        assert_eq!(target.writes(), 0);
        assert!(ReceiptStore::new(&db).list().unwrap().is_empty());
    });
}

#[test]
fn contradictory_readback_becomes_ambiguous_and_never_repeats_a_write() {
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::Mismatch, Answer::Mismatch]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let request = fixture.request("action-mismatch", RestoreRequestKind::DefaultImport);
        let attempts = restore_with_writer(&db, &request, &target).unwrap();
        assert_eq!(attempts[0].stage, RestoreStage::Ambiguous);
        assert!(attempts[0].stage.blocks_native_write());
        let replay = restore_with_writer(&db, &request, &target).unwrap();
        assert_eq!(replay[0].stage, RestoreStage::Ambiguous);
        assert_eq!(target.writes(), 1);
        // Later negative evidence must also invalidate an older stronger stage.
        let store = ReceiptStore::new(&db);
        store
            .set_stage(
                &attempts[0].attempt_id,
                RestoreStage::NextTurnRequestVerified,
                None,
                now_ms(),
            )
            .unwrap();
        let current = store.get(&attempts[0].attempt_id).unwrap();
        let session = package::read_package(&fixture.package_path)
            .unwrap()
            .sessions
            .remove(0);
        apply_readback(
            &store,
            &target,
            &current,
            current.target_native_id.as_deref().unwrap(),
            &session,
        )
        .unwrap();
        assert_eq!(
            store.get(&current.attempt_id).unwrap().stage,
            RestoreStage::Ambiguous
        );
    });
}

#[test]
fn a_target_that_denies_the_write_needs_reconciliation() {
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::NotVisible]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let attempts = restore_with_writer(
            &db,
            &fixture.request("action-1", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect("restore");
        assert_eq!(attempts[0].stage, RestoreStage::NeedsReconciliation);
        assert!(attempts[0].stage.blocks_native_write());
    });
}

#[test]
fn a_write_that_was_never_read_back_cannot_be_opened() {
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::Unavailable]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let attempts = restore_with_writer(
            &db,
            &fixture.request("action-1", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect("restore");
        assert_eq!(attempts[0].stage, RestoreStage::NativeWritten);

        let error = open_restored_session(&db, &attempts[0].attempt_id)
            .expect_err("an unverified write must not be openable");
        assert_eq!(error.code(), "reconciliationRequired");

        // And the refusal did not invent a stage on the way out.
        let after = ReceiptStore::new(&db)
            .get(&attempts[0].attempt_id)
            .expect("row");
        assert_eq!(after.stage, RestoreStage::NativeWritten);
    });
}

#[test]
fn a_replaced_store_invalidates_the_receipt() {
    let fixture = Fixture::new(vec![valid_session("fyo1:origin", "hello", "codex")]);
    let target = FakeTarget::new(&[Act::Write], &[Answer::Visible]);
    identity::with_local_state_dir(fixture.state(), || {
        let db = Database::memory().expect("db");
        let attempts = restore_with_writer(
            &db,
            &fixture.request("action-1", RestoreRequestKind::DefaultImport),
            &target,
        )
        .expect("restore");

        // The provider was reinstalled: same path, different store.
        *target.store_id.lock().unwrap() = "store-2".to_string();
        let error = require_same_store(&target, &attempts[0]).expect_err("the receipt is stale");
        assert_eq!(error.code(), "targetStoreUnidentified");
    });
}
