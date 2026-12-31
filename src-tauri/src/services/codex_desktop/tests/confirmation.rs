#![cfg(test)]
use super::*;

#[test]
fn restart_capabilities_exceed_the_required_random_entropy_floor() {
    let first = new_opaque_restart_capability_token();
    let second = new_opaque_restart_capability_token();

    assert_eq!(first.len(), 64);
    assert_eq!(second.len(), 64);
    assert_ne!(first, second);
}

#[tokio::test]
async fn confirmation_preflight_has_no_install_job_and_token_is_single_use() {
    let artifact = b"fixture installer package".to_vec();
    let harness = harness(release_for(&artifact, "1.2.3.4"), artifact, None);
    let release = harness.service.check_latest(false).await.unwrap();
    let prepared = harness
        .service
        .prepare_install(StartInstallRequest {
            expected_release_id: release.release_id.clone(),
        })
        .await
        .unwrap();
    assert!(harness.service.get_job().unwrap().is_none());
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
    assert!(prepared.available_bytes > 0);
    assert!(!prepared.updating);
    assert!(harness
        .service
        .start_confirmed_install(ConfirmedStartInstallRequest {
            expected_release_id: release.release_id.clone(),
            confirmation_id: "unknown".to_string(),
        })
        .is_err());
    assert!(harness.service.get_job().unwrap().is_none());
    let started = harness
        .service
        .start_confirmed_install(ConfirmedStartInstallRequest {
            expected_release_id: release.release_id.clone(),
            confirmation_id: prepared.confirmation_id.clone(),
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;
    assert_eq!(terminal.stage, JobStage::Succeeded);
    assert!(harness
        .service
        .start_confirmed_install(ConfirmedStartInstallRequest {
            expected_release_id: release.release_id,
            confirmation_id: prepared.confirmation_id,
        })
        .is_err());
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn confirmation_rejects_local_target_changes_before_downloading() {
    let artifact = b"fixture installer package".to_vec();
    let harness = harness(release_for(&artifact, "1.2.3.4"), artifact, None);
    let release = harness.service.check_latest(false).await.unwrap();
    let prepared = harness
        .service
        .prepare_install(StartInstallRequest {
            expected_release_id: release.release_id.clone(),
        })
        .await
        .unwrap();
    harness
        .platform
        .set_initial_local_status(LocalInstallStatus::Installed {
            application: harness.platform.installed_application(),
        });
    let started = harness
        .service
        .start_confirmed_install(ConfirmedStartInstallRequest {
            expected_release_id: release.release_id,
            confirmation_id: prepared.confirmation_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;
    assert_eq!(
        terminal.error.unwrap().code,
        InstallerErrorCode::MetadataChanged
    );
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn confirmation_fails_on_insufficient_disk_without_creating_job() {
    let artifact = b"fixture installer package".to_vec();
    let root = tempfile::tempdir().unwrap();
    let temp = root.path().join("installer-temp");
    let harness = harness_with_temp_root(
        release_for(&artifact, "1.2.3.4"),
        artifact,
        None,
        root,
        temp,
        Arc::new(FixtureDiskProbe::insufficient()),
    );
    let release = harness.service.check_latest(false).await.unwrap();
    let error = harness
        .service
        .prepare_install(StartInstallRequest {
            expected_release_id: release.release_id,
        })
        .await
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::InsufficientDiskSpace);
    assert!(harness.service.get_job().unwrap().is_none());
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn happy_path_revalidates_downloads_verifies_installs_and_cleans_up() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let harness = harness(release, artifact, None);
    let events = Arc::new(RecordingSink::default());
    harness.service.attach_job_event_sink(events.clone());

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    assert_eq!(started.stage, JobStage::Checking);

    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;
    assert_eq!(terminal.stage, JobStage::Succeeded);
    assert_eq!(terminal.result.as_ref().unwrap().warnings, Vec::new());
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);

    let disk_paths = harness.disk_probe.paths();
    assert_eq!(disk_paths.len(), 2);
    assert!(disk_paths
        .iter()
        .any(|path| path.ends_with(Path::new(&started.job_id))));
    assert!(disk_paths
        .iter()
        .any(|path| path == Path::new("fixture-install-target")));

    let temporary_root = harness.temporary_parent.path().join("installer-temp");
    assert_eq!(std::fs::read_dir(temporary_root).unwrap().count(), 0);

    let stages = events
        .snapshots()
        .into_iter()
        .map(|snapshot| snapshot.stage)
        .collect::<Vec<_>>();
    for expected in [
        JobStage::Checking,
        JobStage::Preflight,
        JobStage::Downloading,
        JobStage::Installing,
        JobStage::VerifyingInstallation,
        JobStage::Succeeded,
    ] {
        assert!(stages.contains(&expected), "missing stage {expected:?}");
    }
}

#[tokio::test]
async fn unwritable_staging_root_fails_before_preflight_disk_probe_or_download() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let temporary_parent = tempfile::tempdir().unwrap();
    let blocked_ancestor = temporary_parent.path().join("not-a-directory");
    std::fs::write(&blocked_ancestor, b"blocks staging root creation").unwrap();
    let disk_probe = Arc::new(FixtureDiskProbe::default());
    let harness = harness_with_temp_root(
        release,
        artifact,
        None,
        temporary_parent,
        blocked_ancestor.join("codex-installer"),
        disk_probe,
    );

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Failed);
    assert_eq!(
        terminal.error.as_ref().map(|error| error.code),
        Some(InstallerErrorCode::InternalError)
    );
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
    assert!(harness.disk_probe.paths().is_empty());
}

#[tokio::test]
async fn unresolved_staging_volume_fails_without_probing_a_fallback_path() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let temporary_parent = tempfile::tempdir().unwrap();
    let temp_root = temporary_parent.path().join("installer-temp");
    let disk_probe = Arc::new(FixtureDiskProbe::unavailable());
    let harness = harness_with_temp_root(
        release,
        artifact,
        None,
        temporary_parent,
        temp_root,
        disk_probe,
    );

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Failed);
    assert_eq!(
        terminal.error.as_ref().map(|error| error.code),
        Some(InstallerErrorCode::InternalError)
    );
    let disk_paths = harness.disk_probe.paths();
    assert_eq!(disk_paths.len(), 1);
    assert!(disk_paths[0].ends_with(Path::new(&started.job_id)));
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn insufficient_space_on_the_staging_volume_fails_before_download() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let temporary_parent = tempfile::tempdir().unwrap();
    let temp_root = temporary_parent.path().join("installer-temp");
    let disk_probe = Arc::new(FixtureDiskProbe::insufficient());
    let harness = harness_with_temp_root(
        release,
        artifact,
        None,
        temporary_parent,
        temp_root,
        disk_probe,
    );

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Failed);
    assert_eq!(
        terminal.error.as_ref().map(|error| error.code),
        Some(InstallerErrorCode::InsufficientDiskSpace)
    );
    let disk_paths = harness.disk_probe.paths();
    assert_eq!(disk_paths.len(), 1);
    assert!(disk_paths[0].ends_with(Path::new(&started.job_id)));
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn direct_install_request_treats_an_equal_local_version_as_already_current_without_launching()
{
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let harness = harness(release.clone(), artifact, None);
    harness
        .platform
        .set_initial_local_status(LocalInstallStatus::Installed {
            application: FixturePlatform::application_for(&release),
        });

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Succeeded);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
    assert!(harness.disk_probe.paths().is_empty());
    assert!(!harness
        .temporary_parent
        .path()
        .join("installer-temp")
        .exists());
}

#[tokio::test]
async fn direct_install_request_keeps_a_newer_local_version_without_downgrading_or_launching() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let local_newer = release_for(&artifact, "1.2.3.5");
    let harness = harness(release, artifact, None);
    harness
        .platform
        .set_initial_local_status(LocalInstallStatus::Installed {
            application: FixturePlatform::application_for(&local_newer),
        });

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Succeeded);
    assert_eq!(
        terminal
            .result
            .as_ref()
            .map(|result| &result.installed.platform_version),
        Some(&local_newer.platform_version)
    );
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
    assert!(harness.disk_probe.paths().is_empty());
}

#[tokio::test]
async fn windows_ambiguous_install_preserves_the_platform_neutral_error() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let harness = harness(release, artifact, None);
    harness
        .platform
        .set_initial_local_status(LocalInstallStatus::Ambiguous {
            candidates: Vec::new(),
            error: InstallerError::new(InstallerErrorCode::MultipleInstallations).to_dto(),
        });

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Failed);
    assert_eq!(
        terminal.error.as_ref().map(|error| error.code),
        Some(InstallerErrorCode::MultipleInstallations)
    );
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
    assert!(harness.disk_probe.paths().is_empty());
}

#[tokio::test]
async fn post_install_ambiguity_preserves_the_platform_neutral_error() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let harness = harness(release, artifact, None);
    harness
        .platform
        .set_post_install_local_status(LocalInstallStatus::Ambiguous {
            candidates: Vec::new(),
            error: InstallerError::new(InstallerErrorCode::MultipleInstallations).to_dto(),
        });

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Failed);
    let error = terminal
        .error
        .expect("post-install ambiguity must be visible");
    assert_eq!(error.code, InstallerErrorCode::MultipleInstallations);
    assert!(!error.retryable);
    assert_eq!(error.suggested_action, SuggestedAction::ResolvePathConflict);
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn metadata_change_after_check_fails_before_preflight_or_install() {
    let artifact = b"fixture installer package".to_vec();
    let original = release_for(&artifact, "1.2.3.4");
    let changed = release_for(&artifact, "1.2.3.5");
    let harness = harness(original, artifact, None);
    harness.source.set_forced_release(changed);

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Failed);
    assert_eq!(
        terminal.error.as_ref().map(|error| error.code),
        Some(InstallerErrorCode::MetadataChanged)
    );
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn remote_checksum_drift_does_not_trigger_a_metadata_reanchor() {
    let expected_artifact = b"expected".to_vec();
    let served_artifact = b"tampered".to_vec();
    let original = release_for(&expected_artifact, "1.2.3.4");
    let harness = harness(original.clone(), served_artifact, None);
    harness
        .source
        .queue_forced_releases([original.clone(), original]);

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Succeeded);
    assert!(terminal.error.is_none());
    assert_eq!(
        recover_lock(&harness.source.calls).as_slice(),
        [CacheMode::UseCache, CacheMode::ForceRefresh]
    );
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 1);
    let temporary_root = harness.temporary_parent.path().join("installer-temp");
    assert_eq!(std::fs::read_dir(temporary_root).unwrap().count(), 0);
}

#[tokio::test]
async fn remote_size_hint_drift_does_not_block_installation() {
    let expected_artifact = b"short".to_vec();
    let served_artifact = b"a substantially larger installer body".to_vec();
    let release = release_for(&expected_artifact, "1.2.3.4");
    let harness = harness(release.clone(), served_artifact, None);
    harness
        .source
        .queue_forced_releases([release.clone(), release]);

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Succeeded);
    assert!(terminal.error.is_none());
    assert_eq!(
        recover_lock(&harness.source.calls).as_slice(),
        [CacheMode::UseCache, CacheMode::ForceRefresh]
    );
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancellation_while_revalidating_never_reaches_platform_install() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let force_gate = Arc::new(Notify::new());
    let harness = harness(release, artifact, Some(force_gate));

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id.clone(),
        })
        .unwrap();
    let cancellation_requested = harness.service.cancel_install(&started.job_id).unwrap();
    assert_eq!(cancellation_requested.stage, JobStage::Checking);
    assert!(!cancellation_requested.cancellable);
    let blocked_start = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap_err();
    assert_eq!(blocked_start.code(), InstallerErrorCode::JobAlreadyRunning);
    harness.source.release_force_gate();

    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;
    assert_eq!(terminal.stage, JobStage::Cancelled);
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn source_panic_settles_failed_internal_error_and_releases_restart_claim() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let harness = harness(release, artifact, None);
    let events = Arc::new(RecordingSink::default());
    harness.service.attach_job_event_sink(events.clone());
    harness.source.set_panic_on_forced_refresh(true);

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Failed);
    assert_eq!(
        terminal.error.as_ref().map(|error| error.code),
        Some(InstallerErrorCode::InternalError)
    );
    let published = events
        .snapshots()
        .into_iter()
        .last()
        .expect("the failed snapshot is published");
    assert_eq!(published.job_id, started.job_id);
    assert_eq!(published.stage, JobStage::Failed);
    assert_eq!(
        published.error.as_ref().map(|error| error.code),
        Some(InstallerErrorCode::InternalError)
    );
    harness
        .service
        .claim_process_lifecycle_transition(ProcessLifecycleTransition::Restart)
        .expect("a failed worker no longer blocks restart claim");
}

#[tokio::test]
async fn platform_panic_cleans_temp_and_releases_job_slot_for_next_start() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let harness = harness(release, artifact, None);
    harness.platform.set_panic_on_preflight(true);

    let checked = harness.service.check_latest(false).await.unwrap();
    let started = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id.clone(),
        })
        .unwrap();
    let terminal = wait_for_terminal(&harness.service, &started.job_id).await;

    assert_eq!(terminal.stage, JobStage::Failed);
    assert_eq!(
        terminal.error.as_ref().map(|error| error.code),
        Some(InstallerErrorCode::InternalError)
    );
    let temporary_root = harness.temporary_parent.path().join("installer-temp");
    assert_eq!(std::fs::read_dir(&temporary_root).unwrap().count(), 0);

    harness.platform.set_panic_on_preflight(false);
    let replacement = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .expect("a failed worker no longer blocks a new install");
    assert_ne!(replacement.job_id, started.job_id);
    let replacement_terminal = wait_for_terminal(&harness.service, &replacement.job_id).await;
    assert_eq!(replacement_terminal.stage, JobStage::Succeeded);
}

#[tokio::test]
async fn process_lifecycle_claim_blocks_a_subsequent_start_install() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let harness = harness(release, artifact, None);

    let checked = harness.service.check_latest(false).await.unwrap();
    harness
        .service
        .claim_process_lifecycle_transition(ProcessLifecycleTransition::Exit)
        .unwrap();

    let error = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: checked.release_id,
        })
        .unwrap_err();

    assert_eq!(error.code(), InstallerErrorCode::JobAlreadyRunning);
    assert!(harness.service.get_job().unwrap().is_none());
    assert_eq!(harness.platform.preflight_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.install_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn only_the_checked_release_id_can_claim_a_job_slot_and_launch_stays_local() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let harness = harness(release.clone(), artifact, None);

    let error = harness
        .service
        .start_install(StartInstallRequest {
            expected_release_id: release.release_id().to_owned(),
        })
        .expect_err("a release must first be checked in this process");
    assert_eq!(error.code(), InstallerErrorCode::MetadataChanged);

    harness
        .platform
        .set_initial_local_status(LocalInstallStatus::Installed {
            application: FixturePlatform::application_for(&release),
        });
    harness.service.launch().await.unwrap();
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 1);
    assert!(recover_lock(&harness.source.calls).is_empty());
}

#[tokio::test]
async fn windows_ambiguous_launch_preserves_the_platform_neutral_error() {
    let artifact = b"fixture installer package".to_vec();
    let release = release_for(&artifact, "1.2.3.4");
    let harness = harness(release, artifact, None);
    harness
        .platform
        .set_initial_local_status(LocalInstallStatus::Ambiguous {
            candidates: Vec::new(),
            error: InstallerError::new(InstallerErrorCode::MultipleInstallations).to_dto(),
        });

    let error = harness.service.launch().await.unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::MultipleInstallations);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
    assert!(recover_lock(&harness.source.calls).is_empty());
}

#[test]
fn restart_deadlines_match_the_documented_close_and_verify_bounds() {
    let timing = RestartTiming::default();
    assert_eq!(timing.close_timeout, Duration::from_secs(8));
    assert_eq!(timing.launch_verify_timeout, Duration::from_secs(15));
    assert_eq!(timing.poll_interval, Duration::from_millis(200));
    assert_eq!(timing.capability_ttl, Duration::from_secs(120));
}

#[tokio::test]
async fn confirmation_is_inert_then_reenumerates_and_force_closes_all_exact_instances() {
    let installed = restart_application("primary");
    let original_instance = restart_instance(4242);
    let instance_started_after_confirmation = restart_instance(4243);
    let harness = restart_harness(installed.clone());
    harness.platform.queue_runtime([
        RuntimeInspection::Running(vec![original_instance.clone()]),
        // The execution-time scan observes a new exact instance. It must
        // enter the same close set without asking the user again.
        RuntimeInspection::Running(vec![
            original_instance.clone(),
            instance_started_after_confirmation.clone(),
        ]),
        RuntimeInspection::Running(vec![restart_instance(9000)]),
    ]);
    harness.platform.queue_liveness([false]);

    let first = harness.service.request_restart().await;
    let CodexDesktopRestartOutcome::ConfirmationRequired { token, .. } = first else {
        panic!("a running exact target must require one opaque confirmation");
    };

    // Preparing confirmation is observational only: no force close or
    // launch is allowed before the user confirms.
    assert_eq!(harness.platform.force_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);

    let outcome = harness.service.continue_restart_with_force(&token).await;
    assert_eq!(outcome, CodexDesktopRestartOutcome::Restarted);
    assert_eq!(harness.platform.force_calls.load(Ordering::SeqCst), 1);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        recover_lock(&harness.platform.force_targets).as_slice(),
        [vec![
            original_instance.clone(),
            instance_started_after_confirmation,
        ]]
    );
    assert_eq!(
        recover_lock(&harness.platform.liveness_targets).as_slice(),
        [vec![original_instance, restart_instance(4243)]]
    );
    assert_eq!(
        recover_lock(&harness.platform.launch_targets).as_slice(),
        [installed],
        "restart must launch the selected exact installation exactly once"
    );
}

#[tokio::test]
async fn identity_binding_ambiguity_prompts_then_fails_incomplete_without_process_actions() {
    let harness = restart_harness(restart_application("primary"));
    harness.platform.queue_runtime([
        RuntimeInspection::Ambiguous,
        RuntimeInspection::Ambiguous,
        RuntimeInspection::Ambiguous,
    ]);

    assert_eq!(
        harness.service.get_runtime_status().await.unwrap(),
        CodexDesktopRuntimeStatus::Ambiguous {
            reason: CodexDesktopRuntimeAmbiguity::IdentityVerification
        }
    );
    let first = harness.service.request_restart().await;
    let CodexDesktopRestartOutcome::ConfirmationRequired { token, reason } = first else {
        panic!("an identity ambiguity must enter the one-confirmation UI state");
    };
    assert_eq!(
        reason,
        crate::codex_desktop::types::CodexDesktopRestartPromptReason::IdentityBindingAmbiguous
    );
    let outcome = harness.service.continue_restart_with_force(&token).await;
    assert!(matches!(
        outcome,
        CodexDesktopRestartOutcome::Incomplete { .. }
    ));
    assert_eq!(harness.platform.force_calls.load(Ordering::SeqCst), 0);
    assert_eq!(harness.platform.launch_calls.load(Ordering::SeqCst), 0);
}
