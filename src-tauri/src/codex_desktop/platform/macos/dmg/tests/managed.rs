#![cfg(test)]
use super::*;

#[test]
fn managed_running_probe_uses_jxa_completion_value_not_console_log() {
    assert!(!MANAGED_RUNNING_APPLICATION_JXA.contains("console.log"));
    assert!(MANAGED_RUNNING_APPLICATION_JXA.contains("let result = 'not_running'"));
    assert!(MANAGED_RUNNING_APPLICATION_JXA.contains("result;"));
}

#[test]
fn plist_mount_point_requires_one_absolute_string_and_decodes_entities() {
    assert_eq!(
        parse_mount_point_plist(
            b"<plist><dict><key>mount-point</key><string>/Volumes/A&amp;B</string></dict></plist>"
        )
        .unwrap(),
        PathBuf::from("/Volumes/A&B")
    );
    assert_eq!(
            parse_mount_point_plist(
                b"<plist><dict><key>mount-point</key><string>/Volumes/A</string><key>mount-point</key><string>/Volumes/B</string></dict></plist>"
            )
            .unwrap_err()
            .code(),
            InstallerErrorCode::MacDmgMountFailed
        );
    assert_eq!(
            parse_mount_point_plist(
                b"<plist><dict><key>mount-point</key><key>other</key><string>/Volumes/A</string></dict></plist>"
            )
            .unwrap_err()
            .code(),
            InstallerErrorCode::MacDmgMountFailed
        );
}

#[test]
fn attach_validation_failure_still_detaches_the_mounted_image() {
    let filesystem = FakeFilesystem::new();
    let runner = FakeRunner::new();
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    runner.queue_success("hdiutil", Vec::<u8>::new());

    let mount_error = mount_dmg(&runner, &filesystem, Path::new(ARTIFACT))
        .err()
        .expect("an uncanonicalizable mounted path must fail");
    assert_eq!(mount_error.code(), InstallerErrorCode::MacDmgMountFailed);
    let commands = runner
        .invocations()
        .into_iter()
        .map(|invocation| invocation.program())
        .collect::<Vec<_>>();
    assert_eq!(commands, ["hdiutil", "hdiutil"]);
    runner.assert_drained();
}

#[test]
fn preparation_only_binds_the_fixed_download_and_mount_discovery_stays_bounded() {
    let trusted_bytes = b"trusted dmg";
    let release = release_for_artifact(trusted_bytes, "5848");
    let (_root, artifact) = downloaded_artifact_for(&release, trusted_bytes);
    let (filesystem, _) = fixture_filesystem_at(artifact.path());
    let runner = FakeRunner::new();
    let prepared =
        prepare_install_package(&runner, filesystem.as_ref(), &host(), &release, artifact).unwrap();
    assert_eq!(prepared.platform(), DesktopPlatform::Macos);
    assert_eq!(prepared.architecture(), CpuArchitecture::Aarch64);
    runner.assert_drained();

    let filesystem = FakeFilesystem::new();
    filesystem.add_dir(MOUNT_POINT);
    filesystem.add_dir(Path::new(MOUNT_POINT).join("One.app"));
    filesystem.add_dir(Path::new(MOUNT_POINT).join("Two.app"));
    let runner = FakeRunner::new();
    assert_eq!(
        discover_single_bundle(&runner, &filesystem, Path::new(MOUNT_POINT))
            .unwrap_err()
            .code(),
        InstallerErrorCode::PackageParseFailed
    );
    runner.assert_drained();
}

#[test]
fn same_size_content_replacement_is_not_a_package_hash_admission_gate() {
    let trusted_bytes = b"trusted dmg";
    let release = release_for_artifact(trusted_bytes, "5848");
    let (_root, artifact) = downloaded_artifact_for(&release, trusted_bytes);
    let (filesystem, _) = fixture_filesystem_at(artifact.path());
    let runner = FakeRunner::new();
    let package =
        prepare_install_package(&runner, filesystem.as_ref(), &host(), &release, artifact).unwrap();
    runner.assert_drained();
    let mut replacement = fs::read(package.artifact_path()).unwrap();
    replacement[0] ^= 0x01;
    fs::write(package.artifact_path(), replacement).unwrap();

    package
        .revalidate_artifact()
        .expect("same-path content drift is not a package-hash admission gate");
}

#[test]
fn confirmation_preflight_uses_user_directory_and_blocks_unwritable_target() {
    let (filesystem, _) = fixture_filesystem();
    filesystem.add_dir("/tmp/fyagent-job");
    let runner = FakeRunner::new();
    let plan = preflight(
        &runner,
        filesystem.as_ref(),
        &host(),
        &release("5848"),
        Path::new("/tmp/fyagent-job"),
    )
    .unwrap();
    assert_eq!(
        plan.confirmation_target(),
        Some(Path::new(USER_APPLICATIONS))
    );
    assert!(runner.invocations().is_empty());
    filesystem.fail_create_dir_under(
        USER_APPLICATIONS,
        MacosFilesystemErrorKind::PermissionDenied,
    );
    let error = preflight(
        &runner,
        filesystem.as_ref(),
        &host(),
        &release("5848"),
        Path::new("/tmp/fyagent-job"),
    )
    .unwrap_err();
    assert_eq!(
        error.to_dto().details.platform_error_code.as_deref(),
        Some("target_permission_denied")
    );
    assert!(runner.invocations().is_empty());
}

#[test]
fn confirmed_fresh_install_cannot_fall_back_to_system_applications() {
    let (filesystem, _) = fixture_filesystem();
    let runner = Arc::new(FakeRunner::new());
    install_copy_hook(&runner, &filesystem);
    queue_fresh_install(runner.as_ref(), "5848");
    let mut package = package(&release("5848"));
    package.bind_confirmed_target(crate::codex_desktop::platform::ConfirmedInstallTarget {
        local: crate::codex_desktop::types::LocalInstallStatus::NotInstalled {
            platform: DesktopPlatform::Macos,
            architecture: CpuArchitecture::Aarch64,
        },
        target_root: Some(PathBuf::from(USER_APPLICATIONS)),
    });
    install_current_user(
        runner.as_ref(),
        filesystem.as_ref(),
        &host(),
        &package,
        Arc::new(|_| {}),
    )
    .unwrap();
    assert!(filesystem.contains(Path::new(USER_APPLICATIONS).join("ChatGPT.app")));
    assert!(!filesystem.contains(Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app")));
    runner.assert_drained();
}

#[test]
fn fresh_install_preserves_dmg_bundle_basename_and_reports_progress() {
    let (filesystem, source_bundle) = fixture_filesystem();
    let runner = Arc::new(FakeRunner::new());
    let filesystem_for_ditto = filesystem.clone();
    runner.set_hook(Arc::new(move |invocation| {
        if invocation.program() == "ditto" {
            filesystem_for_ditto
                .copy_tree(
                    PathBuf::from(invocation.arguments()[0].clone()),
                    PathBuf::from(invocation.arguments()[1].clone()),
                )
                .unwrap();
        }
    }));
    queue_fresh_install(runner.as_ref(), "5848");
    let release = release("5848");
    let progress_values = Arc::new(Mutex::new(Vec::new()));
    let progress_for_sink = progress_values.clone();
    let progress: PlatformProgressSink = Arc::new(move |value| {
        progress_for_sink
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(value);
    });

    install_current_user(
        runner.as_ref(),
        filesystem.as_ref(),
        &host(),
        &package(&release),
        progress,
    )
    .unwrap();

    let installed = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    assert!(filesystem.contains(&installed));
    assert!(!filesystem.contains(Path::new(USER_APPLICATIONS).join("ChatGPT.app")));
    assert_eq!(
        progress_values
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|progress| progress.completed_bytes)
            .collect::<Vec<_>>(),
        [Some(0), Some(1), Some(2), Some(3)]
    );
    let invocations = runner.invocations();
    let attach = invocations.first().unwrap();
    assert_eq!(attach.program(), "hdiutil");
    assert!(attach
        .arguments()
        .iter()
        .any(|argument| argument == "-readonly"));
    assert!(attach
        .arguments()
        .iter()
        .any(|argument| argument == "-nobrowse"));
    assert!(attach
        .arguments()
        .iter()
        .any(|argument| argument == "-plist"));
    assert!(invocations.iter().all(|invocation| {
        invocation.program() != "xattr"
            && !invocation
                .arguments()
                .iter()
                .any(|argument| argument == "-noverify" || argument == "--force")
    }));
    let ditto = invocations
        .iter()
        .find(|invocation| invocation.program() == "ditto")
        .unwrap();
    assert_eq!(ditto.arguments()[0], source_bundle.as_os_str());
    assert!(Path::new(&ditto.arguments()[1])
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(STAGING_PREFIX) && name.ends_with(".app")));
    runner.assert_drained();
}

#[test]
fn downloaded_bundle_identity_and_version_drift_do_not_block_fresh_install() {
    let (filesystem, _) = fixture_filesystem();
    let runner = Arc::new(FakeRunner::new());
    let filesystem_for_ditto = filesystem.clone();
    runner.set_hook(Arc::new(move |invocation| {
        if invocation.program() == "ditto" {
            filesystem_for_ditto
                .copy_tree(
                    PathBuf::from(invocation.arguments()[0].clone()),
                    PathBuf::from(invocation.arguments()[1].clone()),
                )
                .unwrap();
        }
    }));
    queue_fresh_install_with_identity(runner.as_ref(), "com.example.future", "1");
    let release = release("9999");

    let installed = install_current_user(
        runner.as_ref(),
        filesystem.as_ref(),
        &host(),
        &package(&release),
        Arc::new(|_| {}),
    )
    .unwrap();

    assert_eq!(installed.stable_identity, "com.example.future");
    assert_eq!(
        installed.platform_version,
        PlatformVersion::parse_mac_bundle("1").unwrap()
    );
    runner.assert_drained();
}

#[test]
fn failed_bundle_copy_cleans_the_generated_staging_bundle() {
    let (filesystem, _) = fixture_filesystem();
    let runner = Arc::new(FakeRunner::new());
    let filesystem_for_ditto = filesystem.clone();
    runner.set_hook(Arc::new(move |invocation| {
        if invocation.program() == "ditto" {
            filesystem_for_ditto
                .copy_tree(
                    PathBuf::from(invocation.arguments()[0].clone()),
                    PathBuf::from(invocation.arguments()[1].clone()),
                )
                .unwrap();
        }
    }));
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_read_and_validate(runner.as_ref(), "5848"); // mounted source
    runner.queue_failure("ditto", Some(1), b"copy failed".to_vec());
    runner.queue_success("hdiutil", Vec::<u8>::new()); // detach
    let release = release("5848");
    let progress: PlatformProgressSink = Arc::new(|_| {});

    assert_eq!(
        install_current_user(
            runner.as_ref(),
            filesystem.as_ref(),
            &host(),
            &package(&release),
            progress,
        )
        .unwrap_err()
        .code(),
        InstallerErrorCode::MacCopyFailed
    );

    let staging = runner
        .invocations()
        .into_iter()
        .find(|invocation| invocation.program() == "ditto")
        .map(|invocation| PathBuf::from(invocation.arguments()[1].clone()))
        .expect("the failed copy still used a generated staging bundle");
    assert!(!filesystem.contains(staging));
    runner.assert_drained();
}

#[test]
fn failed_staging_validation_cleans_the_generated_staging_bundle() {
    let (filesystem, _) = fixture_filesystem();
    let runner = Arc::new(FakeRunner::new());
    let filesystem_for_ditto = filesystem.clone();
    runner.set_hook(Arc::new(move |invocation| {
        if invocation.program() == "ditto" {
            filesystem_for_ditto
                .copy_tree(
                    PathBuf::from(invocation.arguments()[0].clone()),
                    PathBuf::from(invocation.arguments()[1].clone()),
                )
                .unwrap();
        }
    }));
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_read_and_validate(runner.as_ref(), "5848"); // mounted source
    runner.queue_success("ditto", Vec::<u8>::new());
    runner.queue_failure("plutil", Some(1), b"invalid staged plist".to_vec());
    runner.queue_success("hdiutil", Vec::<u8>::new()); // detach
    let release = release("5848");
    let progress: PlatformProgressSink = Arc::new(|_| {});

    assert_eq!(
        install_current_user(
            runner.as_ref(),
            filesystem.as_ref(),
            &host(),
            &package(&release),
            progress,
        )
        .unwrap_err()
        .code(),
        InstallerErrorCode::PackageParseFailed
    );

    let staging = runner
        .invocations()
        .into_iter()
        .find(|invocation| invocation.program() == "ditto")
        .map(|invocation| PathBuf::from(invocation.arguments()[1].clone()))
        .expect("the staging validation followed a generated copy target");
    assert!(!filesystem.contains(staging));
    runner.assert_drained();
}

#[test]
fn explicit_system_permission_failure_falls_back_to_user_applications() {
    let (filesystem, _) = fixture_filesystem();
    filesystem.fail_create_dir_under(
        SYSTEM_APPLICATIONS,
        MacosFilesystemErrorKind::PermissionDenied,
    );
    let runner = Arc::new(FakeRunner::new());
    let filesystem_for_ditto = filesystem.clone();
    runner.set_hook(Arc::new(move |invocation| {
        if invocation.program() == "ditto" {
            filesystem_for_ditto
                .copy_tree(
                    PathBuf::from(invocation.arguments()[0].clone()),
                    PathBuf::from(invocation.arguments()[1].clone()),
                )
                .unwrap();
        }
    }));
    queue_fresh_install(runner.as_ref(), "5848");
    let release = release("5848");
    let progress: PlatformProgressSink = Arc::new(|_| {});

    install_current_user(
        runner.as_ref(),
        filesystem.as_ref(),
        &host(),
        &package(&release),
        progress,
    )
    .unwrap();

    assert!(filesystem.contains(Path::new(USER_APPLICATIONS).join("ChatGPT.app")));
    assert!(!filesystem.contains(Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app")));
    runner.assert_drained();
}

#[test]
fn managed_system_fresh_install_hands_only_verified_revisions_to_commit_owner() {
    const BUNDLE_ID: &str = "ai.opencode.desktop";
    let (filesystem, source_bundle) = fixture_filesystem();
    let target = Path::new(SYSTEM_APPLICATIONS).join("OpenCode.app");
    let runner = FakeRunner::new();
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_managed_read(&runner, BUNDLE_ID, "1.2.3", "1.2.3");
    queue_managed_read(&runner, BUNDLE_ID, "1.2.3", "1.2.3");
    runner.queue_success("hdiutil", Vec::<u8>::new());
    let policy = managed_policy(
        BUNDLE_ID,
        ManagedBundleVersionSource::InfoPlist,
        ManagedVersionEquivalence::Exact,
    );
    let commits = Arc::new(Mutex::new(Vec::new()));
    let commits_for_callback = Arc::clone(&commits);
    let filesystem_for_callback = Arc::clone(&filesystem);
    let source_for_callback = source_bundle.clone();
    let target_for_callback = target.clone();

    let installed = install_managed_system_exact(
        &runner,
        filesystem.as_ref(),
        ManagedDmgSystemCommitRequest {
            artifact_path: Path::new(ARTIFACT),
            target_path: &target,
            intent: ManagedDmgSystemIntent::Fresh,
            product: &policy,
            expected_release_version: Some("1.2.3"),
        },
        move |source| {
            commits_for_callback
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((
                    source.bundle_path.clone(),
                    source.source_revision,
                    source.target_revision,
                ));
            filesystem_for_callback
                .copy_tree(source_for_callback.clone(), target_for_callback.clone())
                .unwrap();
            Ok::<(), ()>(())
        },
    )
    .unwrap();

    assert_eq!(installed.target_path, target);
    assert_eq!(installed.local_version, "1.2.3");
    let recorded = commits
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0, source_bundle);
    assert_ne!(recorded[0].1, [0; 32]);
    assert_eq!(recorded[0].2, [0; 32]);
    assert!(runner
        .invocations()
        .iter()
        .all(|invocation| invocation.program() != "ditto"));
    runner.assert_drained();
}

#[test]
fn managed_system_update_rechecks_target_and_running_state_before_commit() {
    const BUNDLE_ID: &str = "ai.opencode.desktop";
    let (filesystem, source_bundle) = fixture_filesystem();
    let target = Path::new(SYSTEM_APPLICATIONS).join("OpenCode.app");
    add_bundle(filesystem.as_ref(), &target);
    let runner = FakeRunner::new();
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_managed_read(&runner, BUNDLE_ID, "1.2.3", "1.2.3");
    queue_managed_read(&runner, BUNDLE_ID, "1.2.2", "1.2.2");
    runner.queue_success("osascript", b"not_running\n".to_vec());
    queue_managed_read(&runner, BUNDLE_ID, "1.2.3", "1.2.3");
    runner.queue_success("hdiutil", Vec::<u8>::new());
    let policy = managed_policy(
        BUNDLE_ID,
        ManagedBundleVersionSource::InfoPlist,
        ManagedVersionEquivalence::Exact,
    );
    let filesystem_for_callback = Arc::clone(&filesystem);
    let source_for_callback = source_bundle.clone();
    let target_for_callback = target.clone();
    let captured_target_revision = Arc::new(Mutex::new(None));
    let captured_for_callback = Arc::clone(&captured_target_revision);

    let installed = install_managed_system_exact(
        &runner,
        filesystem.as_ref(),
        ManagedDmgSystemCommitRequest {
            artifact_path: Path::new(ARTIFACT),
            target_path: &target,
            intent: ManagedDmgSystemIntent::Update,
            product: &policy,
            expected_release_version: Some("1.2.3"),
        },
        move |source| {
            *captured_for_callback
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(source.target_revision);
            filesystem_for_callback
                .remove_dir_all(&target_for_callback)
                .unwrap();
            filesystem_for_callback
                .copy_tree(source_for_callback.clone(), target_for_callback.clone())
                .unwrap();
            Ok::<(), ()>(())
        },
    )
    .unwrap();

    assert_eq!(installed.local_version, "1.2.3");
    assert_ne!(
        captured_target_revision
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .expect("update commit must carry the target revision"),
        [0; 32]
    );
    assert_eq!(
        runner
            .invocations()
            .iter()
            .filter(|invocation| invocation.program() == "osascript")
            .count(),
        1
    );
    runner.assert_drained();
}

#[test]
fn managed_system_running_application_blocks_before_commit() {
    const BUNDLE_ID: &str = "ai.opencode.desktop";
    let (filesystem, _) = fixture_filesystem();
    let target = Path::new(SYSTEM_APPLICATIONS).join("OpenCode.app");
    add_bundle(filesystem.as_ref(), &target);
    let runner = FakeRunner::new();
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_managed_read(&runner, BUNDLE_ID, "1.2.3", "1.2.3");
    queue_managed_read(&runner, BUNDLE_ID, "1.2.2", "1.2.2");
    runner.queue_success("osascript", b"running\n".to_vec());
    runner.queue_success("hdiutil", Vec::<u8>::new());
    let policy = managed_policy(
        BUNDLE_ID,
        ManagedBundleVersionSource::InfoPlist,
        ManagedVersionEquivalence::Exact,
    );
    let commit_called = Arc::new(Mutex::new(false));
    let commit_called_for_callback = Arc::clone(&commit_called);

    let failure = install_managed_system_exact(
        &runner,
        filesystem.as_ref(),
        ManagedDmgSystemCommitRequest {
            artifact_path: Path::new(ARTIFACT),
            target_path: &target,
            intent: ManagedDmgSystemIntent::Update,
            product: &policy,
            expected_release_version: Some("1.2.3"),
        },
        move |_| {
            *commit_called_for_callback
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
            Ok::<(), ()>(())
        },
    )
    .unwrap_err();

    assert!(matches!(
        failure,
        ManagedDmgSystemFailure::Package(ManagedDmgFailureKind::ApplicationRunning)
    ));
    assert!(!*commit_called
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()));
    runner.assert_drained();
}

#[test]
fn managed_system_unknown_commit_outcome_preserves_package_error_and_detaches() {
    const BUNDLE_ID: &str = "ai.opencode.desktop";
    let (filesystem, _) = fixture_filesystem();
    let target = Path::new(SYSTEM_APPLICATIONS).join("OpenCode.app");
    let runner = FakeRunner::new();
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_managed_read(&runner, BUNDLE_ID, "1.2.3", "1.2.3");
    runner.queue_success("hdiutil", Vec::<u8>::new());
    let policy = managed_policy(
        BUNDLE_ID,
        ManagedBundleVersionSource::InfoPlist,
        ManagedVersionEquivalence::Exact,
    );

    let failure = install_managed_system_exact(
        &runner,
        filesystem.as_ref(),
        ManagedDmgSystemCommitRequest {
            artifact_path: Path::new(ARTIFACT),
            target_path: &target,
            intent: ManagedDmgSystemIntent::Fresh,
            product: &policy,
            expected_release_version: Some("1.2.3"),
        },
        |_| Err::<(), _>("outcome-unknown"),
    )
    .unwrap_err();

    assert!(matches!(
        failure,
        ManagedDmgSystemFailure::Commit("outcome-unknown")
    ));
    assert!(!filesystem.contains(target));
    assert_eq!(
        runner
            .invocations()
            .iter()
            .filter(|invocation| invocation.program() == "hdiutil")
            .count(),
        2
    );
    runner.assert_drained();
}

#[test]
fn managed_system_post_commit_identity_mismatch_requires_recovery() {
    const BUNDLE_ID: &str = "ai.opencode.desktop";
    let (filesystem, source_bundle) = fixture_filesystem();
    let target = Path::new(SYSTEM_APPLICATIONS).join("OpenCode.app");
    let runner = FakeRunner::new();
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_managed_read(&runner, BUNDLE_ID, "1.2.3", "1.2.3");
    queue_managed_read(&runner, BUNDLE_ID, "1.2.2", "1.2.2");
    runner.queue_success("hdiutil", Vec::<u8>::new());
    let policy = managed_policy(
        BUNDLE_ID,
        ManagedBundleVersionSource::InfoPlist,
        ManagedVersionEquivalence::Exact,
    );
    let filesystem_for_callback = Arc::clone(&filesystem);
    let source_for_callback = source_bundle.clone();
    let target_for_callback = target.clone();

    let failure = install_managed_system_exact(
        &runner,
        filesystem.as_ref(),
        ManagedDmgSystemCommitRequest {
            artifact_path: Path::new(ARTIFACT),
            target_path: &target,
            intent: ManagedDmgSystemIntent::Fresh,
            product: &policy,
            expected_release_version: Some("1.2.3"),
        },
        move |_| {
            filesystem_for_callback
                .copy_tree(source_for_callback.clone(), target_for_callback.clone())
                .unwrap();
            Ok::<(), ()>(())
        },
    )
    .unwrap_err();

    assert!(matches!(
        failure,
        ManagedDmgSystemFailure::Package(ManagedDmgFailureKind::RecoveryRequired)
    ));
    runner.assert_drained();
}

#[test]
fn managed_update_preserves_the_selected_bundle_path_without_scope_fallback() {
    const BUNDLE_ID: &str = "com.tencent.workbuddy.mac";
    let (filesystem, _) = fixture_filesystem();
    let target = Path::new(USER_APPLICATIONS).join("Existing WorkBuddy.app");
    add_bundle(filesystem.as_ref(), &target);
    let runner = Arc::new(FakeRunner::new());
    install_copy_hook(&runner, &filesystem);
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "36279234", "5.3.14");
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "36200000", "5.3.13");
    runner.queue_success("osascript", b"not_running\n".to_vec());
    runner.queue_success("ditto", Vec::<u8>::new());
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "36279234", "5.3.14");
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "36200000", "5.3.13");
    runner.queue_success("osascript", b"not_running\n".to_vec());
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "36279234", "5.3.14");
    runner.queue_success("hdiutil", Vec::<u8>::new());
    let commits = Arc::new(Mutex::new(0_u8));
    let commits_for_gate = commits.clone();
    let policy = managed_policy(
        BUNDLE_ID,
        ManagedBundleVersionSource::InfoPlist,
        ManagedVersionEquivalence::DottedPrefix,
    );

    let installed = install_managed_exact(
        runner.as_ref(),
        filesystem.as_ref(),
        ManagedDmgInstallRequest {
            artifact_path: Path::new(ARTIFACT),
            intent: ManagedDmgInstallIntent::Update {
                target: target.clone(),
            },
            product: &policy,
            expected_release_version: Some("5.3.14.36279234"),
        },
        move || {
            *commits_for_gate
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) += 1;
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();

    assert_eq!(installed.target_path, target);
    assert_eq!(installed.local_version, "5.3.14");
    assert_eq!(
        *commits
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        1
    );
    assert!(filesystem.contains(&installed.target_path));
    assert!(!filesystem.contains(Path::new(USER_APPLICATIONS).join("ChatGPT.app")));
    assert!(!filesystem.contains(Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app")));
    runner.assert_drained();
}
