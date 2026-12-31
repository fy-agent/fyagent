#![cfg(test)]
use super::super::error::SuggestedAction;
use super::*;

const DTO_CONTRACT_FIXTURE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../tests/fixtures/codexDesktopDtoContract.v1.json"
));

fn fixture_release() -> ReleaseDescriptor {
    ReleaseDescriptor::new(
        DesktopPlatform::Windows,
        CpuArchitecture::X86_64,
        "1.2.3.4",
        PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        Some(1_048_576),
        TrustedDownloadEndpoint::WinX64,
    )
    .unwrap()
}

fn dto_contract_windows_application() -> InstalledApplication {
    InstalledApplication {
        stable_identity: "OpenAI.Codex".to_owned(),
        display_name: Some("ChatGPT".to_owned()),
        display_version: Some("26.721.4979".to_owned()),
        platform_version: PlatformVersion::WindowsMsix {
            major: 26,
            minor: 721,
            build: 4979,
            revision: 0,
        },
        architecture: CpuArchitecture::X86_64,
        location: Some(r"C:\Users\fixture\AppData\Local\Packages".to_owned()),
        launch_target: LaunchTarget::WindowsAumid("OpenAI.Codex_fixture!App".to_owned()),
    }
}

fn dto_contract_macos_summary() -> InstalledApplicationSummary {
    InstalledApplicationSummary {
        stable_identity: "com.openai.codex".to_owned(),
        display_version: Some("26.721.41059".to_owned()),
        platform_version: PlatformVersion::MacBundle {
            bundle_version: "5848.0.0".to_owned(),
        },
        architecture: CpuArchitecture::Aarch64,
    }
}

fn dto_contract_error() -> InstallerErrorDto {
    InstallerError::new(InstallerErrorCode::DownloadFailed)
        .with_stage(JobStage::Downloading)
        .with_endpoint_kind("mac-arm64")
        .with_attempt(2, 3)
        .with_http_status(503)
        .with_platform_error_code("0x80004005")
        .with_diagnostic_message("download interrupted")
        .with_context("source", "agentsmirror")
        .to_dto()
}

fn dto_contract_fixture_value() -> serde_json::Value {
    let release_id = format!("v1:{}", "a".repeat(64));
    let windows_application = dto_contract_windows_application();
    let windows_summary = InstalledApplicationSummary::from(&windows_application);
    let macos_summary = dto_contract_macos_summary();
    let error = dto_contract_error();
    let install_result = InstallResult {
        installed: macos_summary.clone(),
        warnings: vec![
            InstallerWarningCode::TempCleanupFailed,
            InstallerWarningCode::MacDmgDetachWarning,
            InstallerWarningCode::LogWriteFailed,
            InstallerWarningCode::EventEmitFailed,
            InstallerWarningCode::RemoteCheckFailedLocalAvailable,
        ],
    };
    let remote_release = RemoteReleaseStatus {
        release_id: release_id.clone(),
        display_version: "26.721.4979".to_owned(),
        platform_version: PlatformVersion::WindowsMsix {
            major: 26,
            minor: 721,
            build: 4979,
            revision: 0,
        },
        download_size_hint: Some(1_048_576),
        checked_at: "2026-07-29T00:00:00Z".to_owned(),
    };
    let local_statuses = vec![
        LocalInstallStatus::NotInstalled {
            platform: DesktopPlatform::Windows,
            architecture: CpuArchitecture::X86_64,
        },
        LocalInstallStatus::Installed {
            application: windows_application,
        },
        LocalInstallStatus::Unsupported {
            reason: UnsupportedReason::Platform,
        },
        LocalInstallStatus::Unsupported {
            reason: UnsupportedReason::Architecture,
        },
        LocalInstallStatus::Unsupported {
            reason: UnsupportedReason::OsVersion,
        },
        LocalInstallStatus::Ambiguous {
            candidates: vec![windows_summary, macos_summary.clone()],
            error: error.clone(),
        },
    ];
    let job_snapshot = JobSnapshot {
        job_id: "contract-job-001".to_owned(),
        sequence: 7,
        stage: JobStage::Failed,
        release: remote_release,
        started_at: "2026-07-29T00:00:00Z".to_owned(),
        updated_at: "2026-07-29T00:00:03Z".to_owned(),
        progress: Some(JobProgress {
            phase: ProgressPhase::Download,
            completed_bytes: Some(524_288),
            total_bytes: Some(1_048_576),
            percent: Some(50.0),
        }),
        cancellable: false,
        result: None,
        error: Some(error),
    };

    serde_json::json!({
        "contractVersion": 1,
        "desktopPlatforms": [DesktopPlatform::Windows, DesktopPlatform::Macos],
        "cpuArchitectures": [
            CpuArchitecture::X86_64,
            CpuArchitecture::Aarch64,
            CpuArchitecture::X86_64UnsupportedMac,
            CpuArchitecture::Unsupported,
        ],
        "platformVersions": [
            PlatformVersion::WindowsMsix {
                major: 26,
                minor: 721,
                build: 4979,
                revision: 0,
            },
            PlatformVersion::MacBundle {
                bundle_version: "5848.0.0".to_owned(),
            },
        ],
        "unsupportedReasons": [
            UnsupportedReason::Platform,
            UnsupportedReason::Architecture,
            UnsupportedReason::OsVersion,
        ],
        "localInstallStatuses": local_statuses,
        "installerWarningCodes": [
            InstallerWarningCode::TempCleanupFailed,
            InstallerWarningCode::MacDmgDetachWarning,
            InstallerWarningCode::LogWriteFailed,
            InstallerWarningCode::EventEmitFailed,
            InstallerWarningCode::RemoteCheckFailedLocalAvailable,
        ],
        "jobStages": [
            JobStage::Checking,
            JobStage::Preflight,
            JobStage::Downloading,
            JobStage::Installing,
            JobStage::VerifyingInstallation,
            JobStage::Succeeded,
            JobStage::Failed,
            JobStage::Cancelled,
        ],
        "progressPhases": [
            ProgressPhase::Download,
            ProgressPhase::Verification,
            ProgressPhase::Installation,
        ],
        "installerErrorCodes": [
            InstallerErrorCode::PlatformUnsupported,
            InstallerErrorCode::OsVersionUnsupported,
            InstallerErrorCode::ArchitectureUnsupported,
            InstallerErrorCode::SourceUnavailable,
            InstallerErrorCode::ReleaseMetadataInvalid,
            InstallerErrorCode::ReleaseNotAvailable,
            InstallerErrorCode::MetadataChanged,
            InstallerErrorCode::RedirectRejected,
            InstallerErrorCode::DownloadFailed,
            InstallerErrorCode::DownloadTimeout,
            InstallerErrorCode::DownloadCancelled,
            InstallerErrorCode::InsufficientDiskSpace,
            InstallerErrorCode::ChecksumMismatch,
            InstallerErrorCode::PackageParseFailed,
            InstallerErrorCode::PackageIdentityMismatch,
            InstallerErrorCode::PackageArchitectureMismatch,
            InstallerErrorCode::PackageSignatureInvalid,
            InstallerErrorCode::WindowsPackageInUse,
            InstallerErrorCode::WindowsDeploymentBlocked,
            InstallerErrorCode::WindowsDependencyMissing,
            InstallerErrorCode::WindowsDeploymentFailed,
            InstallerErrorCode::MultipleInstallations,
            InstallerErrorCode::MacDmgMountFailed,
            InstallerErrorCode::MacAppNotFound,
            InstallerErrorCode::MacBundleIdMismatch,
            InstallerErrorCode::MacAppRunning,
            InstallerErrorCode::MacMultipleInstallations,
            InstallerErrorCode::MacTargetPathConflict,
            InstallerErrorCode::MacCopyFailed,
            InstallerErrorCode::MacDmgDetachFailed,
            InstallerErrorCode::InstallationVerifyFailed,
            InstallerErrorCode::LaunchFailed,
            InstallerErrorCode::JobAlreadyRunning,
            InstallerErrorCode::JobNotFound,
            InstallerErrorCode::InternalError,
        ],
        "suggestedActions": [
            SuggestedAction::Retry,
            SuggestedAction::Refresh,
            SuggestedAction::CloseTargetAppAndRetry,
            SuggestedAction::ContactAdministrator,
            SuggestedAction::FreeDiskSpace,
            SuggestedAction::ResolvePathConflict,
            SuggestedAction::OpenLogs,
            SuggestedAction::None,
        ],
        "startInstallRequest": StartInstallRequest {
            expected_release_id: release_id,
        },
        "installResult": install_result,
        "jobSnapshot": job_snapshot,
    })
}

#[test]
fn parses_and_compares_platform_versions_deterministically() {
    let windows = PlatformVersion::parse_windows_msix("1.2.3.4").unwrap();
    assert!(windows
        .is_at_least(&PlatformVersion::parse_windows_msix("1.2.3.3").unwrap())
        .unwrap());
    let windows_current = PlatformVersion::parse_windows_msix("26.721.4979.0").unwrap();
    let windows_newer = PlatformVersion::parse_windows_msix("26.721.41059.0").unwrap();
    assert_eq!(
        windows_current.compare(&windows_newer).unwrap(),
        Ordering::Less
    );
    assert!(PlatformVersion::parse_windows_msix("1.2.3").is_err());
    assert!(PlatformVersion::parse_windows_msix("1.2.3.65536").is_err());

    let mac_1_2 = PlatformVersion::parse_mac_bundle("1.2").unwrap();
    let mac_1_2_0 = PlatformVersion::parse_mac_bundle("1.2.0").unwrap();
    let mac_1_10 = PlatformVersion::parse_mac_bundle("1.10").unwrap();
    assert_eq!(mac_1_2.compare(&mac_1_2_0).unwrap(), Ordering::Equal);
    assert_eq!(mac_1_10.compare(&mac_1_2).unwrap(), Ordering::Greater);
    assert_eq!(
        PlatformVersion::parse_mac_bundle("01.02.003.99").unwrap(),
        PlatformVersion::parse_mac_bundle("1.2.3").unwrap()
    );
    assert_eq!(
        PlatformVersion::parse_mac_bundle("1.2.3.99")
            .unwrap()
            .canonical(),
        "mac_bundle:1.2.3"
    );
    assert!(PlatformVersion::parse_mac_bundle("1..2").is_err());
}

#[test]
fn release_id_uses_the_frozen_canonical_payload() {
    let release = fixture_release();
    assert!(release.release_id().starts_with("v1:"));
    let changed = ReleaseDescriptor::new(
        DesktopPlatform::Windows,
        CpuArchitecture::X86_64,
        "1.2.3.4",
        PlatformVersion::parse_windows_msix("1.2.3.5").unwrap(),
        Some(42),
        TrustedDownloadEndpoint::WinX64,
    )
    .unwrap();
    assert_ne!(release.release_id(), changed.release_id());
}

#[test]
fn descriptor_rejects_a_mismatched_fixed_endpoint() {
    assert!(ReleaseDescriptor::new(
        DesktopPlatform::Windows,
        CpuArchitecture::Aarch64,
        "1.2.3.4",
        PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        Some(1),
        TrustedDownloadEndpoint::WinX64,
    )
    .is_err());
}

#[test]
fn start_request_is_the_only_serialized_input_and_rejects_unknown_fields() {
    let request = StartInstallRequest {
        expected_release_id: fixture_release().release_id.clone(),
    };
    request.validate().unwrap();
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        serde_json::json!({ "expectedReleaseId": request.expected_release_id })
    );
    assert!(
        serde_json::from_value::<StartInstallRequest>(serde_json::json!({
            "expectedReleaseId": request.expected_release_id,
            "url": "https://attacker.example.test/package"
        }))
        .is_err()
    );
    let lower_case_release_id = fixture_release().release_id().to_string();
    assert!(StartInstallRequest {
        expected_release_id: format!("v1:{}", lower_case_release_id[3..].to_ascii_uppercase()),
    }
    .validate()
    .is_err());
}

#[test]
fn rust_dtos_match_the_shared_renderer_contract_fixture() {
    let expected: serde_json::Value =
        serde_json::from_str(DTO_CONTRACT_FIXTURE).expect("contract fixture must be valid JSON");

    assert_eq!(dto_contract_fixture_value(), expected);
}

#[test]
fn installed_application_does_not_serialize_a_local_path() {
    let application = InstalledApplication {
        stable_identity: "OpenAI.Codex".to_string(),
        display_name: Some("Codex".to_string()),
        display_version: Some("1.2.3".to_string()),
        platform_version: PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        architecture: CpuArchitecture::X86_64,
        location: Some(r"C:\Users\alice\AppData\Local\Codex".to_string()),
        launch_target: LaunchTarget::WindowsAumid("OpenAI.Codex_123!App".to_string()),
    };

    let serialized = serde_json::to_value(application).unwrap();
    assert!(serialized.get("location").is_none());
    assert!(!serialized.to_string().contains("alice"));
}

#[test]
fn job_transitions_and_progress_are_bounded() {
    assert!(JobStage::Checking.can_transition_to(JobStage::Preflight));
    assert!(!JobStage::Checking.can_transition_to(JobStage::Installing));
    assert!(!JobStage::Installing.is_cancellable());
    assert_eq!(
        JobProgress::new(ProgressPhase::Download, Some(150), Some(100)).percent,
        Some(100.0)
    );
    assert_eq!(
        JobProgress::new(ProgressPhase::Download, Some(10), None).percent,
        None
    );
}
