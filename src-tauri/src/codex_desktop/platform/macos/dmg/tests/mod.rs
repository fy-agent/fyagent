#![cfg(test)]
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::*;

use crate::codex_desktop::{
    download::DownloadedArtifact,
    platform::macos::{
        stable_bundle_id,
        test_support::{FakeFilesystem, FakeRunner},
        MacosFilesystemErrorKind,
    },
    temp::JobTempDir,
    types::{PlatformVersion, TrustedDownloadEndpoint},
    verify::ArtifactKind,
};

use uuid::Uuid;

const SYSTEM_APPLICATIONS: &str = "/Applications";

const USER_APPLICATIONS: &str = "/Users/test/Applications";

const MOUNT_POINT: &str = "/Volumes/FyAgent Codex";

const ARTIFACT: &str = "/tmp/fyagent-job/installer.dmg";

fn host() -> MacosHost {
    MacosHost::new(
        CpuArchitecture::Aarch64,
        "14.4",
        SYSTEM_APPLICATIONS.into(),
        USER_APPLICATIONS.into(),
    )
    .unwrap()
}

fn release(version: &str) -> ReleaseDescriptor {
    ReleaseDescriptor::new(
        DesktopPlatform::Macos,
        CpuArchitecture::Aarch64,
        "1.0",
        PlatformVersion::parse_mac_bundle(version).unwrap(),
        Some(1024),
        TrustedDownloadEndpoint::MacArm64,
    )
    .unwrap()
}

fn release_for_artifact(bytes: &[u8], version: &str) -> ReleaseDescriptor {
    ReleaseDescriptor::new(
        DesktopPlatform::Macos,
        CpuArchitecture::Aarch64,
        "1.0",
        PlatformVersion::parse_mac_bundle(version).unwrap(),
        Some(bytes.len() as u64),
        TrustedDownloadEndpoint::MacArm64,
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
    fs::write(directory.final_path(ArtifactKind::Dmg), bytes).unwrap();
    let artifact = DownloadedArtifact::from_test_file(&directory, release).unwrap();
    (root, artifact)
}

fn plist(bundle_identifier: &str, bundle_version: &str) -> Vec<u8> {
    format!(
            "{{\"CFBundleIdentifier\":\"{bundle_identifier}\",\"CFBundleVersion\":\"{bundle_version}\",\"CFBundleShortVersionString\":\"1.0\",\"CFBundleExecutable\":\"Codex\",\"LSMinimumSystemVersion\":\"14.0\"}}"
        )
        .into_bytes()
}

fn managed_plist(bundle_identifier: &str, bundle_version: &str, short_version: &str) -> Vec<u8> {
    format!(
            "{{\"CFBundleIdentifier\":\"{bundle_identifier}\",\"CFBundleVersion\":\"{bundle_version}\",\"CFBundleShortVersionString\":\"{short_version}\",\"CFBundleExecutable\":\"Codex\"}}"
        )
        .into_bytes()
}

fn mount_plist(mount_point: &str) -> Vec<u8> {
    format!(
            "<?xml version=\"1.0\"?><plist><dict><key>mount-point</key><string>{mount_point}</string></dict></plist>"
        )
        .into_bytes()
}

fn add_bundle(filesystem: &FakeFilesystem, bundle_path: &Path) {
    filesystem.add_dir(bundle_path);
    filesystem.add_file(bundle_path.join("Contents/Info.plist"));
    filesystem.add_file(bundle_path.join("Contents/MacOS/Codex"));
}

fn add_trae_product_json(filesystem: &FakeFilesystem, bundle_path: &Path, version: &str) {
    filesystem.add_file_with_contents(
        bundle_path
            .join("Contents")
            .join("Resources")
            .join("app")
            .join("product.json"),
        format!(r#"{{"tronBuildVersion":"{version}"}}"#).into_bytes(),
    );
}

fn queue_read_and_validate(runner: &FakeRunner, version: &str) {
    queue_read_with_identity(runner, stable_bundle_id(), version);
}

fn queue_read_with_identity(runner: &FakeRunner, bundle_id: &str, version: &str) {
    runner.queue_success("plutil", plist(bundle_id, version));
}

fn queue_managed_read(
    runner: &FakeRunner,
    bundle_id: &str,
    bundle_version: &str,
    short_version: &str,
) {
    runner.queue_success(
        "plutil",
        managed_plist(bundle_id, bundle_version, short_version),
    );
}

fn managed_policy(
    bundle_id: &'static str,
    version_source: ManagedBundleVersionSource,
    version_equivalence: ManagedVersionEquivalence,
) -> ManagedDmgProductPolicy {
    ManagedDmgProductPolicy {
        expected_bundle_id: bundle_id,
        version_source,
        version_equivalence,
    }
}

fn install_copy_hook(runner: &Arc<FakeRunner>, filesystem: &Arc<FakeFilesystem>) {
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
}

fn fixture_filesystem_at(artifact_path: &Path) -> (Arc<FakeFilesystem>, PathBuf) {
    let filesystem = Arc::new(FakeFilesystem::new());
    filesystem.add_file(artifact_path);
    filesystem.add_dir(MOUNT_POINT);
    let source_bundle = Path::new(MOUNT_POINT).join("ChatGPT.app");
    add_bundle(filesystem.as_ref(), &source_bundle);
    filesystem.add_dir(SYSTEM_APPLICATIONS);
    filesystem.add_dir(USER_APPLICATIONS);
    (filesystem, source_bundle)
}

fn fixture_filesystem() -> (Arc<FakeFilesystem>, PathBuf) {
    fixture_filesystem_at(Path::new(ARTIFACT))
}

fn package(release: &ReleaseDescriptor) -> PreparedInstallPackage {
    PreparedInstallPackage::for_test_at(release, PathBuf::from(ARTIFACT))
}

fn queue_fresh_install(runner: &FakeRunner, version: &str) {
    queue_fresh_install_with_identity(runner, stable_bundle_id(), version);
}

fn queue_fresh_install_with_identity(runner: &FakeRunner, bundle_id: &str, version: &str) {
    runner.queue_success("hdiutil", mount_plist(MOUNT_POINT));
    queue_read_with_identity(runner, bundle_id, version); // mounted source
    runner.queue_success("ditto", Vec::<u8>::new());
    queue_read_with_identity(runner, bundle_id, version); // staging
    queue_read_with_identity(runner, bundle_id, version); // target
    runner.queue_success("hdiutil", Vec::<u8>::new());
}

mod managed;
mod managed_cases;
