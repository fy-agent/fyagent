#![cfg(test)]
use super::*;

#[test]
fn managed_update_cancellation_before_commit_keeps_the_original_bundle() {
    const BUNDLE_ID: &str = "com.qoder.work.cn";
    let (filesystem, _) = fixture_filesystem();
    let target = Path::new(USER_APPLICATIONS).join("QoderWork CN.app");
    add_bundle(filesystem.as_ref(), &target);
    let runner = Arc::new(FakeRunner::new());
    install_copy_hook(&runner, &filesystem);
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.9.15", "0.9.15");
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.9.12", "0.9.12");
    runner.queue_success("osascript", b"not_running\n".to_vec());
    runner.queue_success("ditto", Vec::<u8>::new());
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.9.15", "0.9.15");
    runner.queue_success("hdiutil", Vec::<u8>::new());
    let policy = managed_policy(
        BUNDLE_ID,
        ManagedBundleVersionSource::InfoPlist,
        ManagedVersionEquivalence::Exact,
    );

    let failure = install_managed_exact(
        runner.as_ref(),
        filesystem.as_ref(),
        ManagedDmgInstallRequest {
            artifact_path: Path::new(ARTIFACT),
            intent: ManagedDmgInstallIntent::Update {
                target: target.clone(),
            },
            product: &policy,
            expected_release_version: Some("0.9.15"),
        },
        || Err(InstallerError::new(InstallerErrorCode::DownloadCancelled)),
        |_| Ok(()),
    )
    .unwrap_err();

    assert_eq!(failure.kind(), ManagedDmgFailureKind::Cancelled);
    assert!(filesystem.contains(&target));
    let staging = runner
        .invocations()
        .into_iter()
        .find(|invocation| invocation.program() == "ditto")
        .map(|invocation| PathBuf::from(invocation.arguments()[1].clone()))
        .expect("managed update must stage before the commit gate");
    assert!(!filesystem.contains(staging));
    runner.assert_drained();
}

#[test]
fn managed_post_commit_failure_restores_and_reverifies_the_old_bundle() {
    const BUNDLE_ID: &str = "com.qoder.work.cn";
    let (filesystem, _) = fixture_filesystem();
    let target = Path::new(USER_APPLICATIONS).join("QoderWork CN.app");
    add_bundle(filesystem.as_ref(), &target);
    let runner = Arc::new(FakeRunner::new());
    install_copy_hook(&runner, &filesystem);
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.9.15", "0.9.15");
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.9.12", "0.9.12");
    runner.queue_success("osascript", b"not_running\n".to_vec());
    runner.queue_success("ditto", Vec::<u8>::new());
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.9.15", "0.9.15");
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.9.12", "0.9.12");
    runner.queue_success("osascript", b"not_running\n".to_vec());
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.9.15", "0.9.15");
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.9.15", "0.9.15");
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.9.12", "0.9.12");
    runner.queue_success("hdiutil", Vec::<u8>::new());
    let policy = managed_policy(
        BUNDLE_ID,
        ManagedBundleVersionSource::InfoPlist,
        ManagedVersionEquivalence::Exact,
    );

    let failure = install_managed_exact(
        runner.as_ref(),
        filesystem.as_ref(),
        ManagedDmgInstallRequest {
            artifact_path: Path::new(ARTIFACT),
            intent: ManagedDmgInstallIntent::Update {
                target: target.clone(),
            },
            product: &policy,
            expected_release_version: Some("0.9.15"),
        },
        || Ok(()),
        |_| {
            Err(InstallerError::new(
                InstallerErrorCode::InstallationVerifyFailed,
            ))
        },
    )
    .unwrap_err();

    assert_eq!(
        failure.kind(),
        ManagedDmgFailureKind::VerificationFailedRestored
    );
    assert!(filesystem.contains(&target));
    runner.assert_drained();
}

#[test]
fn managed_running_application_blocks_before_any_staging_write() {
    const BUNDLE_ID: &str = "com.tencent.workbuddy.mac";
    let (filesystem, _) = fixture_filesystem();
    let target = Path::new(USER_APPLICATIONS).join("WorkBuddy.app");
    add_bundle(filesystem.as_ref(), &target);
    let runner = FakeRunner::new();
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_managed_read(&runner, BUNDLE_ID, "100", "5.3.14");
    queue_managed_read(&runner, BUNDLE_ID, "99", "5.3.13");
    runner.queue_success("osascript", b"running\n".to_vec());
    runner.queue_success("hdiutil", Vec::<u8>::new());
    let policy = managed_policy(
        BUNDLE_ID,
        ManagedBundleVersionSource::InfoPlist,
        ManagedVersionEquivalence::DottedPrefix,
    );

    let failure = install_managed_exact(
        &runner,
        filesystem.as_ref(),
        ManagedDmgInstallRequest {
            artifact_path: Path::new(ARTIFACT),
            intent: ManagedDmgInstallIntent::Update {
                target: target.clone(),
            },
            product: &policy,
            expected_release_version: Some("5.3.14.1"),
        },
        || Ok(()),
        |_| Ok(()),
    )
    .unwrap_err();

    assert_eq!(failure.kind(), ManagedDmgFailureKind::ApplicationRunning);
    assert!(filesystem.contains(target));
    assert!(runner
        .invocations()
        .iter()
        .all(|invocation| invocation.program() != "ditto"));
    runner.assert_drained();
}

#[test]
fn trae_managed_install_uses_bounded_product_json_for_release_verification() {
    const BUNDLE_ID: &str = "cn.trae.solo.app";
    let (filesystem, source_bundle) = fixture_filesystem();
    add_trae_product_json(filesystem.as_ref(), &source_bundle, "2.3.71801");
    let runner = Arc::new(FakeRunner::new());
    install_copy_hook(&runner, &filesystem);
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.1.51", "0.1.51");
    runner.queue_success("ditto", Vec::<u8>::new());
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.1.51", "0.1.51");
    queue_managed_read(runner.as_ref(), BUNDLE_ID, "0.1.51", "0.1.51");
    runner.queue_success("hdiutil", Vec::<u8>::new());
    let policy = managed_policy(
        BUNDLE_ID,
        ManagedBundleVersionSource::TraeProductJson,
        ManagedVersionEquivalence::Exact,
    );

    let installed = install_managed_exact(
        runner.as_ref(),
        filesystem.as_ref(),
        ManagedDmgInstallRequest {
            artifact_path: Path::new(ARTIFACT),
            intent: ManagedDmgInstallIntent::Fresh {
                parent: PathBuf::from(USER_APPLICATIONS),
            },
            product: &policy,
            expected_release_version: Some("2.3.71801"),
        },
        || Ok(()),
        |_| Ok(()),
    )
    .unwrap();

    assert_eq!(installed.local_version, "2.3.71801");
    assert_eq!(
        installed.target_path,
        Path::new(USER_APPLICATIONS).join("ChatGPT.app")
    );
    runner.assert_drained();
}

#[test]
fn restore_refuses_to_delete_a_replacement_with_changed_identity() {
    let filesystem = FakeFilesystem::new();
    let parent = Path::new(SYSTEM_APPLICATIONS);
    let target = parent.join("ChatGPT.app");
    let backup = parent.join(format!("{BACKUP_PREFIX}test{BACKUP_SUFFIX}"));
    filesystem.add_dir(parent);
    add_bundle(&filesystem, &target);
    filesystem.add_dir(&backup);
    let runner = FakeRunner::new();
    let host = host();
    let policy = BundleTransactionPolicy::Codex { host: &host };
    runner.queue_success("plutil", plist(stable_bundle_id(), "5848"));
    let expected = policy
        .inspect_source(&runner, &filesystem, &target)
        .unwrap();
    runner.queue_success("plutil", plist("com.example.changed", "5848"));

    assert_eq!(
        restore_backup(
            &runner,
            &filesystem,
            &policy,
            RestoreRequest {
                parent,
                target: &target,
                backup: &backup,
                expected_replacement: &expected,
                expected_backup: &expected,
            },
        )
        .unwrap_err()
        .code(),
        InstallerErrorCode::InstallationVerifyFailed
    );
    assert!(filesystem.contains(&target));
    assert!(filesystem.contains(&backup));
    runner.assert_drained();
}
