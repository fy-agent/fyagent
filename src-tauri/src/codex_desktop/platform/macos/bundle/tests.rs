#![cfg(test)]
use std::{path::Path, sync::Arc};

use super::*;
use crate::codex_desktop::{
    error::InstallerErrorCode,
    platform::macos::{
        test_support::{FakeFilesystem, FakeRunner},
        MacosHost,
    },
};

const SYSTEM_APPLICATIONS: &str = "/Applications";
const USER_APPLICATIONS: &str = "/Users/test/Applications";

fn host() -> MacosHost {
    MacosHost::new(
        CpuArchitecture::Aarch64,
        "14.4",
        SYSTEM_APPLICATIONS.into(),
        USER_APPLICATIONS.into(),
    )
    .unwrap()
}

fn plist(bundle_identifier: &str, bundle_version: &str, minimum_os: Option<&str>) -> Vec<u8> {
    let minimum_os = minimum_os
        .map(|value| format!(",\"LSMinimumSystemVersion\":\"{value}\""))
        .unwrap_or_default();
    format!(
            "{{\"CFBundleIdentifier\":\"{bundle_identifier}\",\"CFBundleVersion\":\"{bundle_version}\",\"CFBundleShortVersionString\":\"1.0\",\"CFBundleExecutable\":\"Codex\"{minimum_os}}}"
        )
        .into_bytes()
}

fn add_bundle(filesystem: &FakeFilesystem, bundle_path: &Path) {
    filesystem.add_dir(bundle_path);
    filesystem.add_file(bundle_path.join("Contents/Info.plist"));
    filesystem.add_file(bundle_path.join("Contents/MacOS/Codex"));
}

fn queue_bundle_read(runner: &FakeRunner, plist: Vec<u8>) {
    runner.queue_success("plutil", plist);
}

fn queue_stable_bundle_scan(runner: &FakeRunner, bundle_version: &str) {
    let bundle_plist = plist(stable_bundle_id(), bundle_version, None);
    queue_bundle_read(runner, bundle_plist.clone());
    queue_bundle_read(runner, bundle_plist);
}

fn read_stable_bundle(runner: &FakeRunner, filesystem: &FakeFilesystem, path: &Path) -> BundleInfo {
    queue_bundle_read(runner, plist(stable_bundle_id(), "5848", Some("14.0")));
    read_bundle_info(runner, filesystem, path).unwrap()
}

#[test]
fn stable_bundle_uses_identity_not_its_display_directory_name() {
    let filesystem = FakeFilesystem::new();
    let bundle_path = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    add_bundle(&filesystem, &bundle_path);
    let runner = FakeRunner::new();

    let bundle = read_stable_bundle(&runner, &filesystem, &bundle_path);
    validate_stable_bundle(&runner, &filesystem, &host(), &bundle, None).unwrap();
    runner.assert_drained();

    let invocations = runner.invocations();
    assert_eq!(invocations[0].program(), "plutil");
    assert_eq!(invocations[0].arguments()[0], "-convert");
    assert_eq!(invocations[0].arguments()[1], "json");
    assert_eq!(invocations.len(), 1);
    assert!(invocations.iter().all(|invocation| {
        invocation.program() != "xattr"
            && !invocation
                .arguments()
                .iter()
                .any(|argument| argument == "--force")
    }));
}

#[test]
fn structured_plist_json_parser_accepts_typed_fields_and_rejects_garbage() {
    let xml_shaped = br#"{"CFBundleIdentifier":"ai.opencode.desktop","CFBundleShortVersionString":"1.2.3","CFBundleVersion":"123","CFBundleExecutable":"OpenCode"}"#;
    let parsed = parse_structured_info_plist_json(xml_shaped).expect("typed json");
    assert_eq!(
        parsed.bundle_identifier.as_deref(),
        Some("ai.opencode.desktop")
    );
    assert_eq!(parsed.short_version.as_deref(), Some("1.2.3"));
    assert!(parse_structured_info_plist_json(b"not-json").is_none());
    assert!(parse_structured_info_plist_json(b"").is_none());
    assert!(
        parse_structured_info_plist_json(&vec![b'x'; MAX_STRUCTURED_PLIST_JSON_BYTES + 1])
            .is_none()
    );
}

#[test]
fn classic_and_beta_bundles_are_not_promoted_by_directory_name_or_team() {
    let filesystem = FakeFilesystem::new();
    filesystem.add_dir(SYSTEM_APPLICATIONS);
    filesystem.add_dir(USER_APPLICATIONS);
    let classic = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    let beta = Path::new(USER_APPLICATIONS).join("Codex Beta.app");
    add_bundle(&filesystem, &classic);
    add_bundle(&filesystem, &beta);
    let runner = FakeRunner::new();
    queue_bundle_read(&runner, plist("com.openai.chat", "5848", None));
    queue_bundle_read(&runner, plist("com.openai.codex.beta", "5848", None));

    assert!(matches!(
        inspect_local(&runner, &filesystem, &host()).unwrap(),
        LocalInstallStatus::NotInstalled {
            platform: DesktopPlatform::Macos,
            architecture: CpuArchitecture::Aarch64,
        }
    ));
    assert!(runner
        .invocations()
        .iter()
        .all(|invocation| invocation.program() == "plutil"));
    runner.assert_drained();
}

#[test]
fn malformed_unrelated_bundle_does_not_block_a_valid_stable_bundle() {
    let filesystem = FakeFilesystem::new();
    let malformed = Path::new(SYSTEM_APPLICATIONS).join("Archive.app");
    let stable = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    add_bundle(&filesystem, &malformed);
    add_bundle(&filesystem, &stable);
    let runner = FakeRunner::new();
    runner.queue_success(
        "plutil",
        br#"{"CFBundleIdentifier":"com.example.unrelated"}"#.to_vec(),
    );
    queue_stable_bundle_scan(&runner, "5848");

    let LocalInstallStatus::Installed { application } =
        inspect_local(&runner, &filesystem, &host()).unwrap()
    else {
        panic!("the valid Stable bundle must remain discoverable");
    };
    assert_eq!(application.location.as_deref(), stable.to_str());
    assert_eq!(
        runner
            .invocations()
            .iter()
            .filter(|invocation| invocation.program() == "lipo")
            .count(),
        0
    );
    runner.assert_drained();
}

#[test]
fn escaped_unrelated_bundle_symlink_does_not_block_local_discovery() {
    let filesystem = FakeFilesystem::new();
    let escaped = Path::new(SYSTEM_APPLICATIONS).join("Archive.app");
    let escaped_target = Path::new("/Volumes/Archive/Archive.app");
    let stable = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    filesystem.add_dir(escaped_target);
    filesystem.add_symlink(&escaped, escaped_target);
    add_bundle(&filesystem, &stable);
    let runner = FakeRunner::new();
    queue_stable_bundle_scan(&runner, "5848");

    let LocalInstallStatus::Installed { application } =
        inspect_local(&runner, &filesystem, &host()).unwrap()
    else {
        panic!("the valid Stable bundle must remain discoverable");
    };
    assert_eq!(application.location.as_deref(), stable.to_str());
    assert_eq!(
        runner
            .invocations()
            .iter()
            .filter(|invocation| invocation.program() == "plutil")
            .count(),
        2
    );
    runner.assert_drained();
}

#[test]
fn strict_package_candidate_check_rejects_an_escaped_bundle_symlink() {
    let filesystem = FakeFilesystem::new();
    let mount_point = Path::new("/Volumes/Codex Installer");
    let escaped = mount_point.join("Codex.app");
    let escaped_target = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    filesystem.add_dir(mount_point);
    filesystem.add_dir(&escaped_target);
    filesystem.add_symlink(&escaped, &escaped_target);

    assert_eq!(
        canonical_top_level_bundle(&filesystem, mount_point, &escaped)
            .unwrap_err()
            .code(),
        InstallerErrorCode::PackageParseFailed
    );
}

#[test]
fn malformed_unrelated_bundle_is_not_installed() {
    let filesystem = FakeFilesystem::new();
    let malformed = Path::new(SYSTEM_APPLICATIONS).join("Archive.app");
    add_bundle(&filesystem, &malformed);
    let runner = FakeRunner::new();
    runner.queue_success("plutil", b"not-json".to_vec());

    assert!(matches!(
        inspect_local(&runner, &filesystem, &host()).unwrap(),
        LocalInstallStatus::NotInstalled {
            platform: DesktopPlatform::Macos,
            architecture: CpuArchitecture::Aarch64,
        }
    ));
    runner.assert_drained();
}

#[test]
fn identified_stable_bundle_with_malformed_strict_metadata_fails_closed() {
    let filesystem = FakeFilesystem::new();
    let stable = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    add_bundle(&filesystem, &stable);
    let runner = FakeRunner::new();
    let stable_identity_only = format!(
        "{{\"CFBundleIdentifier\":\"{}\",\"CFBundleVersion\":5848}}",
        stable_bundle_id()
    )
    .into_bytes();
    runner.queue_success("plutil", stable_identity_only.clone());
    runner.queue_success("plutil", stable_identity_only);

    assert_eq!(
        inspect_local(&runner, &filesystem, &host())
            .unwrap_err()
            .code(),
        InstallerErrorCode::PackageParseFailed
    );
    runner.assert_drained();
}

#[test]
fn multiple_stable_bundles_are_ambiguous_and_never_auto_selected() {
    let filesystem = FakeFilesystem::new();
    let system_bundle = Path::new(SYSTEM_APPLICATIONS).join("Codex.app");
    let user_bundle = Path::new(USER_APPLICATIONS).join("ChatGPT.app");
    add_bundle(&filesystem, &system_bundle);
    add_bundle(&filesystem, &user_bundle);
    let runner = FakeRunner::new();

    queue_stable_bundle_scan(&runner, "5848");
    queue_stable_bundle_scan(&runner, "5849");

    let status = inspect_local(&runner, &filesystem, &host()).unwrap();
    let LocalInstallStatus::Ambiguous { candidates, error } = status else {
        panic!("multiple Stable bundles must be ambiguous");
    };
    assert_eq!(candidates.len(), 2);
    assert_eq!(error.code, InstallerErrorCode::MacMultipleInstallations);
    runner.assert_drained();
}

#[test]
fn stable_discovery_does_not_admit_on_team_architecture_gatekeeper_or_minimum_os() {
    let filesystem = FakeFilesystem::new();
    let bundle_path = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    add_bundle(&filesystem, &bundle_path);

    let runner = FakeRunner::new();
    queue_bundle_read(&runner, plist(stable_bundle_id(), "5848", Some("15.0")));
    let bundle = read_bundle_info(&runner, &filesystem, &bundle_path).unwrap();
    validate_stable_bundle(&runner, &filesystem, &host(), &bundle, None).unwrap();
    assert!(runner
        .invocations()
        .iter()
        .all(|invocation| invocation.program() == "plutil"));
    runner.assert_drained();
}

#[test]
fn malformed_plist_is_a_package_parse_failure() {
    let filesystem = FakeFilesystem::new();
    let bundle_path = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    add_bundle(&filesystem, &bundle_path);
    let runner = FakeRunner::new();
    runner.queue_success("plutil", b"not-json".to_vec());

    assert_eq!(
        read_bundle_info(&runner, &filesystem, &bundle_path)
            .unwrap_err()
            .code(),
        InstallerErrorCode::PackageParseFailed
    );
    runner.assert_drained();
}

#[test]
fn running_applications_script_emits_only_the_stable_bundle_id() {
    assert!(RUNNING_APPLICATIONS_JXA.contains(stable_bundle_id()));
    assert!(RUNNING_APPLICATIONS_JXA.contains(r#"if (bundleIdentifier !== "com.openai.codex")"#));
}

#[test]
fn running_state_matches_exact_bundle_id_and_canonical_path() {
    let filesystem = FakeFilesystem::new();
    let bundle_path = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    filesystem.add_dir(&bundle_path);
    let runner = FakeRunner::new();
    runner.queue_success(
        "osascript",
        format!(
            "[{{\"bundleIdentifier\":\"{}\",\"bundlePath\":\"{}\"}}]",
            stable_bundle_id(),
            bundle_path.display()
        )
        .into_bytes(),
    );

    assert_eq!(
        ensure_not_running(&runner, &filesystem, &bundle_path)
            .unwrap_err()
            .code(),
        InstallerErrorCode::MacAppRunning
    );
    let invocation = runner.invocations().pop().unwrap();
    assert_eq!(invocation.program(), "osascript");
    assert_eq!(invocation.arguments()[0], "-l");
    assert_eq!(invocation.arguments()[1], "JavaScript");
    assert_eq!(invocation.arguments()[2], "-e");
    assert_ne!(invocation.arguments()[3], bundle_path.as_os_str());
    runner.assert_drained();
}

#[test]
fn runtime_requires_a_matching_bundle_to_finish_launching_before_it_is_ready() {
    let filesystem = FakeFilesystem::new();
    let bundle_path = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    filesystem.add_dir(&bundle_path);
    let installed = InstalledApplication {
        stable_identity: stable_bundle_id().to_owned(),
        display_name: Some("Codex".to_owned()),
        display_version: Some("1.0".to_owned()),
        platform_version: PlatformVersion::parse_mac_bundle("5848").unwrap(),
        architecture: CpuArchitecture::Aarch64,
        location: None,
        launch_target: LaunchTarget::MacBundlePath(bundle_path.clone()),
    };
    let runner = FakeRunner::new();

    for is_finished_launching in [false, true] {
        runner.queue_success(
            "osascript",
            serde_json::json!([{
                "bundleIdentifier": stable_bundle_id(),
                "bundlePath": bundle_path.to_string_lossy(),
                "processIdentifier": 4242,
                "launchTimestampMs": 1000,
                "isFinishedLaunching": is_finished_launching,
            }])
            .to_string()
            .into_bytes(),
        );
    }

    assert!(matches!(
        inspect_runtime(&runner, &filesystem, &installed).unwrap(),
        RuntimeInspection::NotRunning,
    ));
    let ready = inspect_runtime(&runner, &filesystem, &installed).unwrap();
    assert!(matches!(
        ready,
        RuntimeInspection::Running(ref instances) if instances.len() == 1,
    ));

    let invocations = runner.invocations();
    assert!(invocations.iter().all(|invocation| {
        invocation.program() == "osascript"
            && invocation.arguments()[3]
                .to_string_lossy()
                .contains("isFinishedLaunching")
    }));
    runner.assert_drained();
}

#[test]
fn launch_rechecks_the_verified_path_and_never_uses_open_by_name() {
    let filesystem = Arc::new(FakeFilesystem::new());
    let bundle_path = Path::new(SYSTEM_APPLICATIONS).join("ChatGPT.app");
    add_bundle(filesystem.as_ref(), &bundle_path);
    filesystem.add_dir(USER_APPLICATIONS);
    let runner = FakeRunner::new();
    queue_stable_bundle_scan(&runner, "5848");
    runner.queue_success("open", Vec::<u8>::new());
    let installed = InstalledApplication {
        stable_identity: stable_bundle_id().to_owned(),
        display_name: Some("Codex".to_owned()),
        display_version: Some("1.0".to_owned()),
        platform_version: PlatformVersion::parse_mac_bundle("5848").unwrap(),
        architecture: CpuArchitecture::Aarch64,
        location: None,
        launch_target: LaunchTarget::MacBundlePath(bundle_path.clone()),
    };

    launch_verified(&runner, filesystem.as_ref(), &host(), &installed).unwrap();
    let invocation = runner.invocations().pop().unwrap();
    assert_eq!(invocation.program(), "open");
    assert_eq!(invocation.arguments(), [bundle_path.as_os_str()]);
    runner.assert_drained();
}
