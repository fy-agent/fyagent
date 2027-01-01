#![cfg(test)]
use std::{
    sync::{Arc, Barrier, Mutex},
    thread,
};

use uuid::{Uuid, Version};

use super::*;
use crate::codex_desktop::{
    error::InstallerErrorCode,
    types::{CpuArchitecture, InstalledApplicationSummary, PlatformVersion, ProgressPhase},
};

#[derive(Default)]
struct RecordingSink {
    snapshots: Mutex<Vec<JobSnapshot>>,
}

impl RecordingSink {
    fn snapshots(&self) -> Vec<JobSnapshot> {
        self.snapshots.lock().unwrap().clone()
    }
}

impl JobEventSink for RecordingSink {
    fn emit_snapshot(&self, snapshot: JobSnapshot) {
        self.snapshots.lock().unwrap().push(snapshot);
    }
}

fn release() -> RemoteReleaseStatus {
    RemoteReleaseStatus {
        release_id: "v1:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
            .to_owned(),
        display_version: "1.2.3.4".to_owned(),
        platform_version: PlatformVersion::WindowsMsix {
            major: 1,
            minor: 2,
            build: 3,
            revision: 4,
        },
        download_size_hint: Some(1024),
        checked_at: "2026-07-29T00:00:00Z".to_owned(),
    }
}

fn advance_to_installing(store: &JobStore, job_id: &str) {
    store
        .update_stage(job_id, JobStage::Preflight, "t1")
        .unwrap();
    store
        .update_stage(job_id, JobStage::Downloading, "t2")
        .unwrap();
    store
        .update_stage(job_id, JobStage::Installing, "t3")
        .unwrap();
}

fn advance_to_verifying_installation(store: &JobStore, job_id: &str) {
    advance_to_installing(store, job_id);
    store
        .update_stage(job_id, JobStage::VerifyingInstallation, "t5")
        .unwrap();
}

#[test]
fn cancellation_keeps_the_slot_until_worker_cleanup_acknowledges_it() {
    let store = JobStore::new();
    let first = store.try_start(release(), "t0").unwrap();
    let parsed = Uuid::parse_str(&first.job_id).expect("job ids use UUID syntax");
    assert_eq!(parsed.get_version(), Some(Version::Random));

    let conflict = store.try_start(release(), "t1").unwrap_err();
    assert_eq!(conflict.code(), InstallerErrorCode::JobAlreadyRunning);

    let cancellation_requested = store.request_cancel(&first.job_id, "t2").unwrap();
    assert_eq!(cancellation_requested.stage, JobStage::Checking);
    assert!(!cancellation_requested.cancellable);

    let still_running = store.try_start(release(), "t3").unwrap_err();
    assert_eq!(still_running.code(), InstallerErrorCode::JobAlreadyRunning);

    let cancelled = store.complete_cancellation(&first.job_id, "t4").unwrap();
    assert_eq!(cancelled.stage, JobStage::Cancelled);

    let second = store.try_start(release(), "t5").unwrap();
    assert_ne!(first.job_id, second.job_id);
    assert_eq!(second.sequence, 0);
}

#[test]
fn process_lifecycle_claim_allows_only_missing_or_terminal_jobs() {
    assert!(process_lifecycle_claim_is_allowed(None));
    for terminal in [JobStage::Succeeded, JobStage::Failed, JobStage::Cancelled] {
        assert!(process_lifecycle_claim_is_allowed(Some(terminal)));
    }
    for active in [
        JobStage::Checking,
        JobStage::Preflight,
        JobStage::Downloading,
        JobStage::Installing,
        JobStage::VerifyingInstallation,
    ] {
        assert!(!process_lifecycle_claim_is_allowed(Some(active)));
    }
}

#[test]
fn lifecycle_claim_rejects_cancellation_pending_and_installing_without_modifying_them() {
    let cancellation_pending_store = JobStore::new();
    let cancellation_pending_job = cancellation_pending_store
        .try_start(release(), "t0")
        .unwrap();
    let cancellation_pending = cancellation_pending_store
        .request_cancel(&cancellation_pending_job.job_id, "t1")
        .unwrap();

    let cancellation_error = cancellation_pending_store
        .claim_process_lifecycle_transition(ProcessLifecycleTransition::Exit)
        .unwrap_err();
    assert_eq!(
        cancellation_error.code(),
        InstallerErrorCode::JobAlreadyRunning
    );
    let after_cancellation_claim = cancellation_pending_store.get().unwrap().unwrap();
    assert_eq!(after_cancellation_claim.stage, JobStage::Checking);
    assert!(!after_cancellation_claim.cancellable);
    assert_eq!(
        after_cancellation_claim.sequence,
        cancellation_pending.sequence
    );

    let installing_store = JobStore::new();
    let installing_job = installing_store.try_start(release(), "t2").unwrap();
    advance_to_installing(&installing_store, &installing_job.job_id);
    let installing = installing_store.get().unwrap().unwrap();

    let installing_error = installing_store
        .claim_process_lifecycle_transition(ProcessLifecycleTransition::Restart)
        .unwrap_err();
    assert_eq!(
        installing_error.code(),
        InstallerErrorCode::JobAlreadyRunning
    );
    let after_installing_claim = installing_store.get().unwrap().unwrap();
    assert_eq!(after_installing_claim.stage, JobStage::Installing);
    assert!(!after_installing_claim.cancellable);
    assert_eq!(after_installing_claim.sequence, installing.sequence);
}

#[test]
fn duplicate_exit_and_restart_claims_do_not_issue_another_cleanup_permit() {
    let empty_store = JobStore::new();
    assert_eq!(
        empty_store
            .claim_process_lifecycle_transition(ProcessLifecycleTransition::Exit)
            .unwrap(),
        ProcessLifecycleClaim::StartCleanup(ProcessLifecycleTransition::Exit)
    );
    assert_eq!(
        empty_store
            .claim_process_lifecycle_transition(ProcessLifecycleTransition::Exit)
            .unwrap(),
        ProcessLifecycleClaim::CleanupInProgress(ProcessLifecycleTransition::Exit)
    );
    let empty_start_error = empty_store.try_start(release(), "t0").unwrap_err();
    assert_eq!(
        empty_start_error.code(),
        InstallerErrorCode::JobAlreadyRunning
    );

    let restart_store = JobStore::new();
    assert_eq!(
        restart_store
            .claim_process_lifecycle_transition(ProcessLifecycleTransition::Restart)
            .unwrap(),
        ProcessLifecycleClaim::StartCleanup(ProcessLifecycleTransition::Restart)
    );
    assert_eq!(
        restart_store
            .claim_process_lifecycle_transition(ProcessLifecycleTransition::Restart)
            .unwrap(),
        ProcessLifecycleClaim::CleanupInProgress(ProcessLifecycleTransition::Restart)
    );
}

#[test]
fn standalone_coordinator_keeps_pre_app_cleanup_single_flight() {
    let mut coordinator = ProcessLifecycleCoordinator::new();
    assert_eq!(
        coordinator.claim(ProcessLifecycleTransition::Exit),
        ProcessLifecycleClaim::StartCleanup(ProcessLifecycleTransition::Exit)
    );
    assert_eq!(
        coordinator.claim(ProcessLifecycleTransition::Restart),
        ProcessLifecycleClaim::CleanupInProgress(ProcessLifecycleTransition::Exit)
    );
    assert_eq!(
        coordinator.finalize(),
        Some(ProcessLifecycleTransition::Exit)
    );
    assert_eq!(coordinator.finalize(), None);
}

#[test]
fn first_lifecycle_action_wins_across_exit_restart_races() {
    let exit_first = JobStore::new();
    assert_eq!(
        exit_first
            .claim_process_lifecycle_transition(ProcessLifecycleTransition::Exit)
            .unwrap(),
        ProcessLifecycleClaim::StartCleanup(ProcessLifecycleTransition::Exit)
    );
    assert_eq!(
        exit_first
            .claim_process_lifecycle_transition(ProcessLifecycleTransition::Restart)
            .unwrap(),
        ProcessLifecycleClaim::CleanupInProgress(ProcessLifecycleTransition::Exit)
    );
    assert_eq!(
        exit_first.finalize_process_lifecycle_transition().unwrap(),
        Some(ProcessLifecycleTransition::Exit)
    );

    let restart_first = JobStore::new();
    assert_eq!(
        restart_first
            .claim_process_lifecycle_transition(ProcessLifecycleTransition::Restart)
            .unwrap(),
        ProcessLifecycleClaim::StartCleanup(ProcessLifecycleTransition::Restart)
    );
    assert_eq!(
        restart_first
            .claim_process_lifecycle_transition(ProcessLifecycleTransition::Exit)
            .unwrap(),
        ProcessLifecycleClaim::CleanupInProgress(ProcessLifecycleTransition::Restart)
    );
    assert_eq!(
        restart_first
            .finalize_process_lifecycle_transition()
            .unwrap(),
        Some(ProcessLifecycleTransition::Restart)
    );
    assert_eq!(
        restart_first
            .finalize_process_lifecycle_transition()
            .unwrap(),
        None,
        "only the original cleanup owner may execute the terminal action"
    );
}

#[test]
fn lifecycle_claim_allows_a_terminal_slot_and_blocks_later_starts() {
    let terminal_store = JobStore::new();
    let terminal_job = terminal_store.try_start(release(), "t1").unwrap();
    let terminal = terminal_store
        .fail(
            &terminal_job.job_id,
            InstallerError::new(InstallerErrorCode::SourceUnavailable),
            "t2",
        )
        .unwrap();
    assert_eq!(terminal.stage, JobStage::Failed);

    assert_eq!(
        terminal_store
            .claim_process_lifecycle_transition(ProcessLifecycleTransition::Restart)
            .unwrap(),
        ProcessLifecycleClaim::StartCleanup(ProcessLifecycleTransition::Restart)
    );
    let terminal_start_error = terminal_store.try_start(release(), "t3").unwrap_err();
    assert_eq!(
        terminal_start_error.code(),
        InstallerErrorCode::JobAlreadyRunning
    );
    assert_eq!(
        terminal_store.get().unwrap().unwrap().stage,
        JobStage::Failed
    );
}

#[test]
fn lifecycle_claim_and_start_compete_for_one_atomic_slot() {
    let store = Arc::new(JobStore::new());
    let barrier = Arc::new(Barrier::new(3));

    let claim_store = store.clone();
    let claim_barrier = barrier.clone();
    let claim = thread::spawn(move || {
        claim_barrier.wait();
        claim_store.claim_process_lifecycle_transition(ProcessLifecycleTransition::Exit)
    });

    let start_store = store.clone();
    let start_barrier = barrier.clone();
    let start = thread::spawn(move || {
        start_barrier.wait();
        start_store.try_start(release(), "start")
    });

    barrier.wait();
    let claim_result = claim.join().unwrap();
    let start_result = start.join().unwrap();

    assert_ne!(claim_result.is_ok(), start_result.is_ok());
    if let Err(error) = claim_result {
        assert_eq!(error.code(), InstallerErrorCode::JobAlreadyRunning);
    }
    if let Err(error) = start_result {
        assert_eq!(error.code(), InstallerErrorCode::JobAlreadyRunning);
    }
}

#[test]
fn illegal_transition_does_not_change_the_snapshot() {
    let store = JobStore::new();
    let job = store.try_start(release(), "t0").unwrap();

    let error = store
        .update_stage(&job.job_id, JobStage::Installing, "t1")
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::InternalError);

    let current = store.get().unwrap().unwrap();
    assert_eq!(current.stage, JobStage::Checking);
    assert_eq!(current.sequence, 0);
}

#[test]
fn snapshots_and_events_have_strictly_increasing_sequences() {
    let sink = Arc::new(RecordingSink::default());
    let store = JobStore::with_event_sink(sink.clone());
    let job = store.try_start(release(), "t0").unwrap();
    store
        .update_stage(&job.job_id, JobStage::Preflight, "t1")
        .unwrap();
    store
        .update_stage(&job.job_id, JobStage::Downloading, "t2")
        .unwrap();
    store
        .update_progress(
            &job.job_id,
            JobProgress::new(ProgressPhase::Download, Some(512), Some(1024)),
            "t3",
        )
        .unwrap();
    let failed = store
        .fail(
            &job.job_id,
            InstallerError::new(InstallerErrorCode::DownloadFailed),
            "t4",
        )
        .unwrap();

    assert_eq!(failed.sequence, 4);
    assert_eq!(
        failed.error.as_ref().and_then(|error| error.stage),
        Some(JobStage::Downloading)
    );
    assert_eq!(
        sink.snapshots()
            .iter()
            .map(|snapshot| snapshot.sequence)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4]
    );
}

#[test]
fn terminal_snapshots_are_immutable_and_do_not_reemit() {
    let sink = Arc::new(RecordingSink::default());
    let store = JobStore::with_event_sink(sink.clone());
    let job = store.try_start(release(), "t0").unwrap();
    let terminal = store
        .fail(
            &job.job_id,
            InstallerError::new(InstallerErrorCode::SourceUnavailable),
            "t1",
        )
        .unwrap();
    let event_count = sink.snapshots().len();

    let after_progress = store
        .update_progress(
            &job.job_id,
            JobProgress::new(ProgressPhase::Download, Some(1), Some(1)),
            "t2",
        )
        .unwrap();
    let after_cancel = store.request_cancel(&job.job_id, "t3").unwrap();

    assert_eq!(after_progress.stage, JobStage::Failed);
    assert_eq!(after_progress.sequence, terminal.sequence);
    assert_eq!(after_cancel.stage, JobStage::Failed);
    assert_eq!(after_cancel.sequence, terminal.sequence);
    assert_eq!(sink.snapshots().len(), event_count);
}

#[test]
fn cancellation_and_entering_installing_are_decided_by_one_boundary() {
    let store = Arc::new(JobStore::new());
    let job = store.try_start(release(), "t0").unwrap();
    store
        .update_stage(&job.job_id, JobStage::Preflight, "t1")
        .unwrap();
    store
        .update_stage(&job.job_id, JobStage::Downloading, "t2")
        .unwrap();
    let cancellation = store.cancellation_handle(&job.job_id).unwrap();

    let barrier = Arc::new(Barrier::new(3));
    let install_store = store.clone();
    let install_job_id = job.job_id.clone();
    let install_barrier = barrier.clone();
    let install = thread::spawn(move || {
        install_barrier.wait();
        install_store.update_stage(&install_job_id, JobStage::Installing, "install")
    });
    let cancel_store = store.clone();
    let cancel_job_id = job.job_id.clone();
    let cancel_barrier = barrier.clone();
    let cancel = thread::spawn(move || {
        cancel_barrier.wait();
        cancel_store.request_cancel(&cancel_job_id, "cancel")
    });

    barrier.wait();
    let install_snapshot = install.join().unwrap().unwrap();
    let cancel_snapshot = cancel.join().unwrap().unwrap();
    let final_snapshot = store.get().unwrap().unwrap();

    assert!(matches!(
        final_snapshot.stage,
        JobStage::Installing | JobStage::Downloading
    ));
    assert_eq!(install_snapshot.stage, final_snapshot.stage);
    assert_eq!(cancel_snapshot.stage, final_snapshot.stage);
    assert_eq!(
        cancellation.is_requested(),
        final_snapshot.stage == JobStage::Downloading
    );

    if final_snapshot.stage == JobStage::Downloading {
        let cancelled = store.complete_cancellation(&job.job_id, "cleanup").unwrap();
        assert_eq!(cancelled.stage, JobStage::Cancelled);
    }
}

#[test]
fn superseded_job_id_is_rejected_without_touching_the_new_job() {
    let store = JobStore::new();
    let old_job = store.try_start(release(), "t0").unwrap();
    store.request_cancel(&old_job.job_id, "t1").unwrap();
    store.complete_cancellation(&old_job.job_id, "t2").unwrap();
    let new_job = store.try_start(release(), "t3").unwrap();

    let error = store
        .update_stage(&old_job.job_id, JobStage::Preflight, "t4")
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::JobNotFound);

    let current = store.get().unwrap().unwrap();
    assert_eq!(current.job_id, new_job.job_id);
    assert_eq!(current.stage, JobStage::Checking);
}

#[test]
fn only_verified_post_install_state_can_succeed() {
    let store = JobStore::new();
    let job = store.try_start(release(), "t0").unwrap();
    let result = InstallResult {
        installed: InstalledApplicationSummary {
            stable_identity: "fixture.identity".to_owned(),
            display_version: Some("1.2.3.4".to_owned()),
            platform_version: PlatformVersion::WindowsMsix {
                major: 1,
                minor: 2,
                build: 3,
                revision: 4,
            },
            architecture: CpuArchitecture::X86_64,
        },
        warnings: Vec::new(),
    };

    let error = store
        .succeed(&job.job_id, result.clone(), "t1")
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::InternalError);

    advance_to_verifying_installation(&store, &job.job_id);
    let succeeded = store.succeed(&job.job_id, result, "t6").unwrap();
    assert_eq!(succeeded.stage, JobStage::Succeeded);
    assert!(succeeded.result.is_some());
    assert!(succeeded.error.is_none());
}

#[test]
fn already_current_success_is_limited_to_checking_and_honors_cancellation() {
    let result = InstallResult {
        installed: InstalledApplicationSummary {
            stable_identity: "fixture.identity".to_owned(),
            display_version: Some("1.2.3.4".to_owned()),
            platform_version: PlatformVersion::WindowsMsix {
                major: 1,
                minor: 2,
                build: 3,
                revision: 4,
            },
            architecture: CpuArchitecture::X86_64,
        },
        warnings: Vec::new(),
    };

    let store = JobStore::new();
    let job = store.try_start(release(), "t0").unwrap();
    let succeeded = store
        .succeed_already_current(&job.job_id, result.clone(), "t1")
        .unwrap();
    assert_eq!(succeeded.stage, JobStage::Succeeded);
    assert_eq!(succeeded.result, Some(result.clone()));

    let cancelled_store = JobStore::new();
    let cancelled_job = cancelled_store.try_start(release(), "t0").unwrap();
    cancelled_store
        .request_cancel(&cancelled_job.job_id, "t1")
        .unwrap();
    let cancelled = cancelled_store
        .succeed_already_current(&cancelled_job.job_id, result, "t2")
        .unwrap();
    assert_eq!(cancelled.stage, JobStage::Cancelled);
    assert!(cancelled.result.is_none());
}

#[test]
fn progress_is_limited_to_its_matching_stage() {
    let store = JobStore::new();
    let job = store.try_start(release(), "t0").unwrap();

    let error = store
        .update_progress(
            &job.job_id,
            JobProgress::new(ProgressPhase::Download, Some(1), Some(1)),
            "t1",
        )
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::InternalError);
}

#[test]
fn failure_diagnostic_line_logs_stage_code_and_redacted_details() {
    let error = InstallerError::new(InstallerErrorCode::WindowsDeploymentBlocked)
            .with_platform_error_code("0x80073D28")
            .with_diagnostic_message(
                "Authorization: Bearer sk-secret-token\nC:\\Users\\alice\\AppData\\Local requires elevation",
            );
    let dto = error.with_stage(JobStage::Installing).to_dto();
    let line = format_failure_diagnostic(JobStage::Installing, &dto);
    assert!(line.contains("codex_desktop_diagnostic"));
    assert!(line.contains("code=WindowsDeploymentBlocked"));
    assert!(line.contains("message_key="));
    assert!(line.contains("job_stage=installing"));
    assert!(line.contains("os_error=0x80073D28"));
    assert!(!line.contains('\n'));
    assert!(!line.contains("sk-secret-token"));
    assert!(!line.contains("alice"));
}
