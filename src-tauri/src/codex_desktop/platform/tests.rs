#![cfg(test)]
use std::{fs, path::Path, sync::Arc};

use super::*;
use crate::codex_desktop::{
    download::DownloadedArtifact,
    error::InstallerErrorCode,
    temp::JobTempDir,
    types::{PlatformVersion, TrustedDownloadEndpoint},
    verify::ArtifactKind,
};
use uuid::Uuid;

fn release() -> ReleaseDescriptor {
    ReleaseDescriptor::new(
        DesktopPlatform::Windows,
        CpuArchitecture::X86_64,
        "1.2.3.4",
        PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        Some(1024),
        TrustedDownloadEndpoint::WinX64,
    )
    .unwrap()
}

fn macos_release() -> ReleaseDescriptor {
    ReleaseDescriptor::new(
        DesktopPlatform::Macos,
        CpuArchitecture::Aarch64,
        "26.721.41059",
        PlatformVersion::parse_mac_bundle("5848").unwrap(),
        Some(1024),
        TrustedDownloadEndpoint::MacArm64,
    )
    .unwrap()
}

fn release_for_artifact(bytes: &[u8]) -> ReleaseDescriptor {
    ReleaseDescriptor::new(
        DesktopPlatform::Windows,
        CpuArchitecture::X86_64,
        "1.2.3.4",
        PlatformVersion::parse_windows_msix("1.2.3.4").unwrap(),
        Some(bytes.len() as u64),
        TrustedDownloadEndpoint::WinX64,
    )
    .unwrap()
}

fn downloaded_artifact_for(
    release: &ReleaseDescriptor,
    bytes: &[u8],
) -> (tempfile::TempDir, DownloadedArtifact) {
    let root = tempfile::tempdir().unwrap();
    let directory =
        JobTempDir::create(root.path(), &Uuid::new_v4().hyphenated().to_string()).unwrap();
    fs::write(directory.final_path(ArtifactKind::Msix), bytes).unwrap();
    let artifact = DownloadedArtifact::from_test_file(&directory, release).unwrap();
    (root, artifact)
}

fn installed_application(
    stable_identity: &str,
    platform_version: PlatformVersion,
    architecture: CpuArchitecture,
) -> InstalledApplication {
    let launch_target = match &platform_version {
        PlatformVersion::WindowsMsix { .. } => {
            super::super::types::LaunchTarget::WindowsAumid("fixture.app".to_owned())
        }
        PlatformVersion::MacBundle { .. } => super::super::types::LaunchTarget::MacBundlePath(
            PathBuf::from("/Applications/Codex.app"),
        ),
    };

    InstalledApplication {
        stable_identity: stable_identity.to_owned(),
        display_name: Some("Codex".to_owned()),
        display_version: None,
        platform_version,
        architecture,
        location: Some("/redacted".to_owned()),
        launch_target,
    }
}

#[test]
fn prepared_package_is_private_path_evidence_tied_to_one_release() {
    let downloaded_bytes = b"downloaded package bytes";
    let release = release_for_artifact(downloaded_bytes);
    let (_root, artifact) = downloaded_artifact_for(&release, downloaded_bytes);
    let artifact_path = artifact.path().to_path_buf();
    let package = PreparedInstallPackage::from_prepared_artifact(&release, artifact).unwrap();

    assert_eq!(package.artifact_path(), artifact_path);
    let debug = format!("{package:?}");
    assert!(debug.contains("<prepared-install-package>"));
    assert!(!debug.contains(artifact_path.to_string_lossy().as_ref()));

    let mut replacement = fs::read(&artifact_path).unwrap();
    replacement[0] ^= 0x01;
    fs::write(&artifact_path, replacement).unwrap();
    package
        .revalidate_artifact()
        .expect("same-path content drift is not a package-hash admission gate");
}

#[test]
fn install_plan_debug_redacts_local_paths() {
    let plan = PlatformInstallPlan::new(vec![PathBuf::from("C:\\Users\\alice\\Apps")]);
    assert_eq!(plan.additional_disk_paths().len(), 1);
    let debug = format!("{plan:?}");
    assert!(debug.contains("additional_disk_path_count"));
    assert!(!debug.contains("alice"));
}

#[test]
fn installed_application_shape_check_allows_identity_version_and_architecture_drift() {
    let windows = release();
    let matching_windows = installed_application(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PlatformVersion::parse_windows_msix("1.2.3.5").unwrap(),
        CpuArchitecture::X86_64,
    );
    assert!(installed_application_has_operational_shape(&matching_windows, &windows).unwrap());

    let wrong_windows_identity = installed_application(
        "OpenAI.CodexBeta",
        PlatformVersion::parse_windows_msix("1.2.3.5").unwrap(),
        CpuArchitecture::X86_64,
    );
    assert!(
        installed_application_has_operational_shape(&wrong_windows_identity, &windows).unwrap()
    );

    let older_windows = installed_application(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PlatformVersion::parse_windows_msix("1.2.3.3").unwrap(),
        CpuArchitecture::X86_64,
    );
    assert!(installed_application_has_operational_shape(&older_windows, &windows).unwrap());

    let wrong_windows_architecture = installed_application(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PlatformVersion::parse_windows_msix("1.2.3.5").unwrap(),
        CpuArchitecture::Aarch64,
    );
    assert!(
        installed_application_has_operational_shape(&wrong_windows_architecture, &windows).unwrap()
    );

    let macos = macos_release();
    let matching_macos = installed_application(
        MACOS_CODEX_STABLE_IDENTITY,
        PlatformVersion::parse_mac_bundle("5848").unwrap(),
        CpuArchitecture::Aarch64,
    );
    assert!(installed_application_has_operational_shape(&matching_macos, &macos).unwrap());

    let windows_identity_on_macos = installed_application(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PlatformVersion::parse_mac_bundle("5848").unwrap(),
        CpuArchitecture::Aarch64,
    );
    assert!(
        installed_application_has_operational_shape(&windows_identity_on_macos, &macos).unwrap()
    );
}

#[test]
fn installed_application_shape_check_rejects_empty_identity_or_wrong_platform_shape() {
    let windows = release();
    let macos_shape = installed_application(
        WINDOWS_CODEX_STABLE_IDENTITY,
        PlatformVersion::parse_mac_bundle("5848").unwrap(),
        CpuArchitecture::X86_64,
    );
    assert!(!installed_application_has_operational_shape(&macos_shape, &windows).unwrap());

    let macos = macos_release();
    let invalid_macos_version = installed_application(
        MACOS_CODEX_STABLE_IDENTITY,
        PlatformVersion::MacBundle {
            bundle_version: "not-a-version".to_owned(),
        },
        CpuArchitecture::Aarch64,
    );
    assert!(installed_application_has_operational_shape(&invalid_macos_version, &macos).unwrap());
    let empty_identity = installed_application(
        "",
        PlatformVersion::parse_mac_bundle("5848").unwrap(),
        CpuArchitecture::Aarch64,
    );
    assert!(!installed_application_has_operational_shape(&empty_identity, &macos).unwrap());
}

#[test]
fn unsupported_adapter_returns_structured_platform_and_architecture_failures() {
    let unsupported = UnsupportedPlatformAdapter::platform_unsupported(CpuArchitecture::X86_64);
    assert_eq!(unsupported.platform(), None);
    assert_eq!(unsupported.architecture(), CpuArchitecture::X86_64);
    assert!(matches!(
        futures::executor::block_on(unsupported.inspect_local()).unwrap(),
        LocalInstallStatus::Unsupported {
            reason: UnsupportedReason::Platform
        }
    ));
    let error = futures::executor::block_on(unsupported.preflight(&release(), Path::new("temp")))
        .expect_err("unsupported hosts never preflight successfully");
    assert_eq!(error.code(), InstallerErrorCode::PlatformUnsupported);

    let intel_macos = UnsupportedPlatformAdapter::architecture_unsupported(
        DesktopPlatform::Macos,
        CpuArchitecture::X86_64UnsupportedMac,
    );
    assert_eq!(intel_macos.platform(), Some(DesktopPlatform::Macos));
    assert!(matches!(
        futures::executor::block_on(intel_macos.inspect_local()).unwrap(),
        LocalInstallStatus::Unsupported {
            reason: UnsupportedReason::Architecture
        }
    ));
    let error = futures::executor::block_on(intel_macos.preflight(&release(), Path::new("temp")))
        .expect_err("unsupported architectures never preflight successfully");
    assert_eq!(error.code(), InstallerErrorCode::ArchitectureUnsupported);
}

struct FakePlatform;

impl CodexDesktopPlatform for FakePlatform {
    fn platform(&self) -> Option<DesktopPlatform> {
        Some(DesktopPlatform::Windows)
    }

    fn architecture(&self) -> CpuArchitecture {
        CpuArchitecture::X86_64
    }

    fn inspect_local(&self) -> BoxFuture<'_, Result<LocalInstallStatus, InstallerError>> {
        Box::pin(async {
            Ok(LocalInstallStatus::NotInstalled {
                platform: DesktopPlatform::Windows,
                architecture: CpuArchitecture::X86_64,
            })
        })
    }

    fn preflight<'a>(
        &'a self,
        _release: &'a ReleaseDescriptor,
        _temp_root: &'a Path,
    ) -> BoxFuture<'a, Result<PlatformInstallPlan, InstallerError>> {
        Box::pin(async { Ok(PlatformInstallPlan::default()) })
    }

    fn prepare_install_package<'a>(
        &'a self,
        release: &'a ReleaseDescriptor,
        _artifact: &'a DownloadedArtifact,
    ) -> BoxFuture<'a, Result<PreparedInstallPackage, InstallerError>> {
        Box::pin(async move { Ok(PreparedInstallPackage::for_test(release)) })
    }

    fn install_current_user<'a>(
        &'a self,
        package: &'a PreparedInstallPackage,
        progress: PlatformProgressSink,
    ) -> BoxFuture<'a, Result<Option<InstalledApplication>, InstallerError>> {
        Box::pin(async move {
            assert_eq!(package.platform(), DesktopPlatform::Windows);
            progress.report_progress(JobProgress::new(
                super::super::types::ProgressPhase::Installation,
                Some(1),
                Some(1),
            ));
            Ok(None)
        })
    }

    fn launch<'a>(
        &'a self,
        _installed: &'a InstalledApplication,
    ) -> BoxFuture<'a, Result<(), InstallerError>> {
        Box::pin(async { Ok(()) })
    }
}

#[test]
fn fake_adapter_confirms_the_trait_is_object_safe_and_package_only_at_install() {
    let adapter: Arc<dyn CodexDesktopPlatform> = Arc::new(FakePlatform);
    let release = release();
    let package = PreparedInstallPackage::for_test(&release);
    let reports = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink_reports = reports.clone();
    let sink: PlatformProgressSink = Arc::new(move |progress| {
        sink_reports.lock().unwrap().push(progress);
    });

    futures::executor::block_on(adapter.install_current_user(&package, sink)).unwrap();
    assert_eq!(reports.lock().unwrap().len(), 1);
}
