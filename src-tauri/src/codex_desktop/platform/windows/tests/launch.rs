#![cfg(test)]
use super::*;

#[tokio::test]
async fn current_user_inventory_uses_exact_identity_publisher_architecture_and_aumid() {
    let manager = Arc::new(FakePackageManager::with_records(vec![
        record(
            "OpenAI.CodexBeta",
            PUBLISHER,
            CpuArchitecture::X86_64,
            vec!["Beta"],
        ),
        record(
            WINDOWS_CODEX_STABLE_IDENTITY,
            PUBLISHER,
            CpuArchitecture::X86_64,
            vec!["CodexApp"],
        ),
    ]));
    let status = adapter(manager.clone()).inspect_local().await.unwrap();
    let LocalInstallStatus::Installed { application } = status else {
        panic!("exact Stable record should be installed")
    };
    assert_eq!(application.stable_identity, WINDOWS_CODEX_STABLE_IDENTITY);
    assert_eq!(application.display_version.as_deref(), Some("1.2.3.4"));
    assert_eq!(
        application.launch_target,
        LaunchTarget::WindowsAumid(format!("{FAMILY_NAME}!CodexApp"))
    );
    assert_eq!(application.location, None);
    assert_eq!(
        manager.operations(),
        vec![FakePackageOperation::InventoryMain {
            canonical_sid: USER_SID.to_owned(),
        }]
    );
}

#[tokio::test]
async fn explicit_sid_main_inventory_ignores_other_users() {
    let manager = Arc::new(FakePackageManager::with_user_records([
        (
            USER_SID,
            vec![record(
                WINDOWS_CODEX_STABLE_IDENTITY,
                PUBLISHER,
                CpuArchitecture::X86_64,
                vec!["CodexApp"],
            )],
        ),
        (
            OTHER_USER_SID,
            vec![
                record(
                    WINDOWS_CODEX_STABLE_IDENTITY,
                    PUBLISHER,
                    CpuArchitecture::X86_64,
                    vec!["OtherOne"],
                ),
                record(
                    WINDOWS_CODEX_STABLE_IDENTITY,
                    PUBLISHER,
                    CpuArchitecture::X86_64,
                    vec!["OtherTwo"],
                ),
            ],
        ),
    ]));

    let status = adapter(manager.clone()).inspect_local().await.unwrap();
    let LocalInstallStatus::Installed { application } = status else {
        panic!("the one same-SID Stable Main package must be selected")
    };
    assert_eq!(
        application.launch_target,
        LaunchTarget::WindowsAumid(format!("{FAMILY_NAME}!CodexApp"))
    );
    assert_eq!(
        manager.operations(),
        vec![FakePackageOperation::InventoryMain {
            canonical_sid: USER_SID.to_owned(),
        }]
    );
}

#[tokio::test]
async fn other_user_packages_do_not_change_same_user_absence() {
    let manager = Arc::new(FakePackageManager::with_user_records([(
        OTHER_USER_SID,
        vec![record(
            WINDOWS_CODEX_STABLE_IDENTITY,
            PUBLISHER,
            CpuArchitecture::X86_64,
            vec!["OtherCodex"],
        )],
    )]));
    let adapter = adapter(manager.clone());

    assert_eq!(
        adapter.inspect_local().await.unwrap(),
        LocalInstallStatus::NotInstalled {
            platform: DesktopPlatform::Windows,
            architecture: CpuArchitecture::X86_64,
        }
    );
    assert_eq!(
        adapter.inspect_restart_candidates().await.unwrap(),
        RestartCandidateInspection::NotInstalled
    );
    assert!(manager.operations().iter().all(|operation| matches!(
        operation,
        FakePackageOperation::InventoryMain { canonical_sid }
            if canonical_sid == USER_SID
    )));
}

#[tokio::test]
async fn multiple_same_sid_stable_main_packages_are_ambiguous_for_discovery_and_restart() {
    let manager = Arc::new(FakePackageManager::with_records(vec![
        record(
            WINDOWS_CODEX_STABLE_IDENTITY,
            PUBLISHER,
            CpuArchitecture::X86_64,
            vec!["CodexOne"],
        ),
        record(
            WINDOWS_CODEX_STABLE_IDENTITY,
            PUBLISHER,
            CpuArchitecture::X86_64,
            vec!["CodexTwo"],
        ),
    ]));
    let adapter = adapter(manager.clone());

    let LocalInstallStatus::Ambiguous { candidates, .. } = adapter.inspect_local().await.unwrap()
    else {
        panic!("same-user duplicate Stable Main packages must be ambiguous")
    };
    assert_eq!(candidates.len(), 2);
    assert_eq!(
        adapter.inspect_restart_candidates().await.unwrap(),
        RestartCandidateInspection::AmbiguousInstallations
    );
    assert!(manager.operations().iter().all(|operation| matches!(
        operation,
        FakePackageOperation::InventoryMain { canonical_sid }
            if canonical_sid == USER_SID
    )));
}

#[tokio::test]
async fn missing_or_wrong_context_inventory_evidence_fails_closed() {
    let manager = Arc::new(FakePackageManager::with_records(vec![record(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PUBLISHER,
        CpuArchitecture::X86_64,
        vec!["CodexApp"],
    )]));
    let adapter = adapter(manager.clone());

    manager.set_inventory_evidence(FakeEvidence::Missing);
    let missing = adapter.inspect_local().await.unwrap_err();
    assert_eq!(missing.code(), InstallerErrorCode::PackageIdentityMismatch);

    let other_context = InteractiveUserContext::for_test(OTHER_USER_SID, 1);
    manager.set_inventory_evidence(FakeEvidence::Override(
        WindowsUserContextEvidence::for_test(&other_context),
    ));
    let wrong_owner = adapter.inspect_local().await.unwrap_err();
    assert_eq!(
        wrong_owner.code(),
        InstallerErrorCode::PackageIdentityMismatch
    );
}

#[tokio::test]
async fn local_inventory_ignores_publisher_but_keeps_operational_shape_checks() {
    let publisher_drift = adapter(Arc::new(FakePackageManager::with_records(vec![record(
        WINDOWS_CODEX_STABLE_IDENTITY,
        "CN=changed-upstream",
        CpuArchitecture::X86_64,
        vec!["CodexApp"],
    )])))
    .inspect_local()
    .await
    .unwrap();
    assert!(matches!(
        publisher_drift,
        LocalInstallStatus::Installed { .. }
    ));

    for record in [
        record(
            WINDOWS_CODEX_STABLE_IDENTITY,
            PUBLISHER,
            CpuArchitecture::Aarch64,
            vec!["CodexApp"],
        ),
        record(
            WINDOWS_CODEX_STABLE_IDENTITY,
            PUBLISHER,
            CpuArchitecture::X86_64,
            vec!["One", "Two"],
        ),
    ] {
        let error = adapter(Arc::new(FakePackageManager::with_records(vec![record])))
            .inspect_local()
            .await
            .unwrap_err();
        assert!(matches!(
            error.code(),
            InstallerErrorCode::PackageIdentityMismatch
                | InstallerErrorCode::PackageArchitectureMismatch
                | InstallerErrorCode::PackageParseFailed
        ));
    }
}

#[tokio::test]
async fn preflight_rejects_architecture_but_ignores_upstream_minimum_os() {
    let adapter = adapter(Arc::new(FakePackageManager::default()));
    let temporary = tempfile::tempdir().unwrap();
    let plan = adapter
        .preflight(&release(CpuArchitecture::X86_64, None), temporary.path())
        .await
        .unwrap();
    #[cfg(target_os = "windows")]
    {
        let bridge_probe = package_bridge::program_data_bridge_probe_path().unwrap();
        assert_eq!(
            plan.additional_disk_paths(),
            std::slice::from_ref(&bridge_probe)
        );
    }
    #[cfg(target_os = "macos")]
    assert!(plan.additional_disk_paths().is_empty());

    let architecture_error = adapter
        .preflight(&release(CpuArchitecture::Aarch64, None), temporary.path())
        .await
        .unwrap_err();
    assert_eq!(
        architecture_error.code(),
        InstallerErrorCode::ArchitectureUnsupported
    );

    adapter
        .preflight(
            &release(CpuArchitecture::X86_64, Some("10.0.65535.0")),
            temporary.path(),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn common_install_orchestration_holds_pin_reports_progress_and_consumes_job_id() {
    let manager = Arc::new(FakePackageManager::with_records(vec![record(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PUBLISHER,
        CpuArchitecture::X86_64,
        vec!["CodexApp"],
    )]));
    let harness = FakeInstallHarness::new();
    let adapter = adapter_with_harness(manager.clone(), &harness);
    let trusted_bytes = b"fixture";
    let release = release_for_artifact(trusted_bytes);
    let (_root, artifact) = downloaded_artifact_for(&release, trusted_bytes);
    let package = PreparedInstallPackage::from_prepared_artifact(&release, artifact).unwrap();
    let expected_job_id = package.job_id().unwrap().to_owned();
    let reported = Arc::new(Mutex::new(Vec::<u64>::new()));
    let reported_for_sink = reported.clone();
    let progress: PlatformProgressSink = Arc::new(move |progress: JobProgress| {
        reported_for_sink
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(progress.completed_bytes.unwrap());
    });
    adapter
        .install_current_user(&package, progress)
        .await
        .unwrap();
    assert_eq!(
        *reported
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        vec![0, 35, 80, 100]
    );
    assert_eq!(harness.pin_state.opened.load(Ordering::Acquire), 1);
    assert_eq!(harness.pin_state.rechecked.load(Ordering::Acquire), 1);
    assert_eq!(harness.pin_state.dropped.load(Ordering::Acquire), 1);
    assert_eq!(harness.helper_state.calls.load(Ordering::Acquire), 1);
    assert_eq!(harness.context.calls.load(Ordering::Acquire), 4);
    assert_eq!(
        *harness
            .helper_state
            .job_ids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        vec![expected_job_id]
    );
    assert_eq!(
        *harness
            .helper_state
            .deadlines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        vec![WindowsHelperDeadlines::PRODUCTION]
    );
    assert_eq!(
        manager.operations(),
        vec![
            FakePackageOperation::InventoryMain {
                canonical_sid: USER_SID.to_owned(),
            },
            FakePackageOperation::InventoryMain {
                canonical_sid: USER_SID.to_owned(),
            },
        ]
    );
}

#[tokio::test]
async fn install_uses_the_unique_inventory_delta_and_rejects_an_ambiguous_delta() {
    let release = release_for_artifact(b"fixture");

    let unique_manager = Arc::new(FakePackageManager::default());
    let unique_harness = FakeInstallHarness::new();
    let manager_for_callback = unique_manager.clone();
    unique_harness.helper.after_run(Arc::new(move || {
        manager_for_callback.set_user_records(
            USER_SID,
            vec![record(
                "OpenAI.FutureProduct",
                "CN=changed-upstream",
                CpuArchitecture::X86_64,
                vec!["FutureApp"],
            )],
        );
    }));
    let (_root, artifact) = downloaded_artifact_for(&release, b"fixture");
    let package = PreparedInstallPackage::from_prepared_artifact(&release, artifact).unwrap();
    let installed = adapter_with_harness(unique_manager, &unique_harness)
        .install_current_user(&package, Arc::new(|_| {}))
        .await
        .unwrap()
        .expect("Windows install returns the current-job inventory result");
    assert_eq!(installed.stable_identity, "OpenAI.FutureProduct");

    let ambiguous_manager = Arc::new(FakePackageManager::default());
    let ambiguous_harness = FakeInstallHarness::new();
    let manager_for_callback = ambiguous_manager.clone();
    ambiguous_harness.helper.after_run(Arc::new(move || {
        manager_for_callback.set_user_records(
            USER_SID,
            vec![
                record(
                    "OpenAI.FutureProduct",
                    "CN=one",
                    CpuArchitecture::X86_64,
                    vec!["FutureApp"],
                ),
                record(
                    "OpenAI.OtherProduct",
                    "CN=two",
                    CpuArchitecture::X86_64,
                    vec!["OtherApp"],
                ),
            ],
        );
    }));
    let (_root, artifact) = downloaded_artifact_for(&release, b"fixture");
    let package = PreparedInstallPackage::from_prepared_artifact(&release, artifact).unwrap();
    let error = adapter_with_harness(ambiguous_manager, &ambiguous_harness)
        .install_current_user(&package, Arc::new(|_| {}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::MultipleInstallations);
}

#[tokio::test]
async fn helper_failure_is_bounded_and_a_retained_pin_is_not_dropped() {
    let manager = Arc::new(FakePackageManager::with_records(vec![record(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PUBLISHER,
        CpuArchitecture::X86_64,
        vec!["CodexApp"],
    )]));
    let harness = FakeInstallHarness::new();
    harness
        .helper
        .set_error(Some(InstallerErrorCode::WindowsPackageInUse));
    harness.helper.retain_pin(true);
    let adapter = adapter_with_harness(manager.clone(), &harness);
    let trusted_bytes = b"fixture";
    let release = release_for_artifact(trusted_bytes);
    let (_root, artifact) = downloaded_artifact_for(&release, trusted_bytes);
    let package = PreparedInstallPackage::from_prepared_artifact(&release, artifact).unwrap();

    let error = adapter
        .install_current_user(&package, Arc::new(|_| {}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::WindowsPackageInUse);
    assert_eq!(harness.pin_state.dropped.load(Ordering::Acquire), 0);
    assert!(harness
        .helper_state
        .retained_pin
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some());
    assert_eq!(manager.operations().len(), 1);
}

#[tokio::test]
async fn install_revalidates_context_before_and_after_the_helper_side_effect() {
    let trusted_bytes = b"fixture";
    let release = release_for_artifact(trusted_bytes);
    let (_root, artifact) = downloaded_artifact_for(&release, trusted_bytes);
    let package = PreparedInstallPackage::from_prepared_artifact(&release, artifact).unwrap();

    let manager = Arc::new(FakePackageManager::default());
    let before = FakeInstallHarness::new();
    before.context.set_current(false);
    let error = adapter_with_harness(manager.clone(), &before)
        .install_current_user(&package, Arc::new(|_| {}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::PackageIdentityMismatch);
    assert_eq!(before.pin_state.opened.load(Ordering::Acquire), 0);
    assert_eq!(before.helper_state.calls.load(Ordering::Acquire), 0);

    let after = FakeInstallHarness::new();
    after.helper.drift_after_run(true);
    let error = adapter_with_harness(manager.clone(), &after)
        .install_current_user(&package, Arc::new(|_| {}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::PackageIdentityMismatch);
    assert_eq!(after.helper_state.calls.load(Ordering::Acquire), 1);
    assert_eq!(manager.operations().len(), 1);
}

#[tokio::test]
async fn same_size_content_replacement_is_not_a_package_hash_admission_gate() {
    let manager = Arc::new(FakePackageManager::default());
    let harness = FakeInstallHarness::new();
    let adapter = WindowsPlatformAdapter::new(
        manager.clone(),
        user_context(USER_SID),
        host(CpuArchitecture::X86_64, "10.0.22631.0"),
        harness.dependencies(),
    );
    let (_root, release, artifact) = verified_msix_artifact();
    let package = adapter
        .prepare_install_package(&release, &artifact)
        .await
        .unwrap();
    let mut replacement = fs::read(package.artifact_path()).unwrap();
    replacement[0] ^= 0x01;
    fs::write(package.artifact_path(), replacement).unwrap();

    let error = adapter
        .install_current_user(&package, Arc::new(|_| {}))
        .await
        .expect_err("install still requires a unique post-install result");

    assert_ne!(error.code(), InstallerErrorCode::ChecksumMismatch);
    assert!(harness.pin_state.opened.load(Ordering::Acquire) >= 1);
    assert!(harness.helper_state.calls.load(Ordering::Acquire) >= 1);
}

#[tokio::test]
async fn launch_accepts_only_verified_aumid_and_preserves_a_stable_error() {
    let manager = Arc::new(FakePackageManager::with_records(vec![record(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PUBLISHER,
        CpuArchitecture::X86_64,
        vec!["CodexApp"],
    )]));
    let adapter = adapter(manager.clone());
    let installed = InstalledApplication {
        stable_identity: WINDOWS_CODEX_STABLE_IDENTITY.to_owned(),
        display_name: Some("Codex".to_owned()),
        display_version: Some("1.2.3.4".to_owned()),
        platform_version: PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        architecture: CpuArchitecture::X86_64,
        location: None,
        launch_target: LaunchTarget::WindowsAumid(format!("{FAMILY_NAME}!CodexApp")),
    };
    adapter.launch(&installed).await.unwrap();
    assert_eq!(
        *manager
            .launched_aumids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        vec![format!("{FAMILY_NAME}!CodexApp")]
    );
    assert_eq!(
        &manager.operations()[..2],
        &[
            FakePackageOperation::InventoryMain {
                canonical_sid: USER_SID.to_owned(),
            },
            FakePackageOperation::Launch {
                canonical_sid: USER_SID.to_owned(),
                aumid: format!("{FAMILY_NAME}!CodexApp"),
            },
        ]
    );

    manager.set_launch_result(Err(WindowsNativeError::from_hresult(
        0x8000_4005_u32 as i32,
    )));
    let error = adapter.launch(&installed).await.unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::LaunchFailed);

    let invalid = InstalledApplication {
        launch_target: LaunchTarget::WindowsAumid("not-an-aumid".to_owned()),
        ..installed
    };
    let error = adapter.launch(&invalid).await.unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::LaunchFailed);
}

#[tokio::test]
async fn launch_requeries_unique_same_context_installation_before_activation() {
    let manager = Arc::new(FakePackageManager::with_records(vec![record(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PUBLISHER,
        CpuArchitecture::X86_64,
        vec!["CodexApp"],
    )]));
    let adapter = adapter(manager.clone());
    let LocalInstallStatus::Installed { application } = adapter.inspect_local().await.unwrap()
    else {
        panic!("fixture must select one installed application")
    };
    manager
        .operations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();

    let mut replacement = record(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PUBLISHER,
        CpuArchitecture::X86_64,
        vec!["CodexApp"],
    );
    replacement.family_name = "OpenAI.Codex_replacement".to_owned();
    manager.set_user_records(USER_SID, vec![replacement]);
    let error = adapter.launch(&application).await.unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::LaunchFailed);
    assert!(manager
        .launched_aumids
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_empty());

    manager.set_user_records(
        USER_SID,
        vec![
            record(
                WINDOWS_CODEX_STABLE_IDENTITY,
                PUBLISHER,
                CpuArchitecture::X86_64,
                vec!["CodexApp"],
            ),
            record(
                WINDOWS_CODEX_STABLE_IDENTITY,
                PUBLISHER,
                CpuArchitecture::X86_64,
                vec!["SecondApp"],
            ),
        ],
    );
    let error = adapter.launch(&application).await.unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::MultipleInstallations);
    let error = error.to_dto();
    assert!(!error.retryable);
    assert_eq!(error.suggested_action, SuggestedAction::ResolvePathConflict);
    assert!(manager
        .launched_aumids
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_empty());
}

#[tokio::test]
async fn launch_blocks_context_drift_and_rejects_a_wrong_context_receipt() {
    let installed_record = record(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PUBLISHER,
        CpuArchitecture::X86_64,
        vec!["CodexApp"],
    );
    let installed = installed_application_from_record(
        &installed_record,
        &host(CpuArchitecture::X86_64, "10.0.22631.0"),
    )
    .unwrap();

    let drifted = Arc::new(FakePackageManager::with_records(vec![
        installed_record.clone()
    ]));
    drifted.set_context_is_current(false);
    let error = adapter(drifted.clone())
        .launch(&installed)
        .await
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::PackageIdentityMismatch);
    assert!(drifted
        .launched_aumids
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_empty());

    let wrong_receipt = Arc::new(FakePackageManager::with_records(vec![installed_record]));
    let other_context = InteractiveUserContext::for_test(OTHER_USER_SID, 1);
    wrong_receipt.set_launch_evidence(FakeEvidence::Override(
        WindowsUserContextEvidence::for_test(&other_context),
    ));
    let error = adapter(wrong_receipt.clone())
        .launch(&installed)
        .await
        .unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::PackageIdentityMismatch);
    assert_eq!(
        wrong_receipt
            .launched_aumids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len(),
        1
    );
}
