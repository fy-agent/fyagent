#![cfg(test)]
use super::*;

#[tokio::test]
async fn grok_and_codex_do_not_resolve_managed_desktop_sources() {
    assert_eq!(
        resolve_desktop_source(AgentCatalogId::GrokBuild).await,
        Err(SourceResolveError::PlatformUnsupported)
    );
    assert_eq!(
        resolve_desktop_source(AgentCatalogId::Codex).await,
        Err(SourceResolveError::PlatformUnsupported)
    );
}

#[test]
fn source_failure_surfaces_official_page_fallback_not_cancel() {
    assert_eq!(
        source_reason(SourceResolveError::Cancelled),
        AgentReasonCode::Cancelled
    );
    assert_eq!(
        readiness_source_codes(SourceResolveError::HostRejected),
        vec![
            AgentReasonCode::SourceNotVerified,
            AgentReasonCode::OfficialPageOnly,
        ]
    );
    assert_eq!(
        readiness_source_codes(SourceResolveError::PlatformUnsupported),
        vec![AgentReasonCode::PlatformUnsupported]
    );
    assert_eq!(
        readiness_source_codes(SourceResolveError::Cancelled),
        vec![AgentReasonCode::Cancelled]
    );
}

#[cfg(target_os = "macos")]
fn write_fake_macos_app(root: &Path, name: &str, bundle_id: &str, version: &str) {
    let app = root.join(format!("{name}.app"));
    fs::create_dir_all(app.join("Contents")).expect("app contents");
    fs::write(
            app.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>{bundle_id}</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
</dict>
</plist>
"#
            ),
        )
        .expect("plist");
}

fn utf16le_key_value(key: &str, value: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(key.encode_utf16().flat_map(u16::to_le_bytes));
    bytes.extend_from_slice(&[0, 0]);
    bytes.extend(value.encode_utf16().flat_map(u16::to_le_bytes));
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn write_fake_windows_exe(path: &Path, product_name: &str, version: &str) {
    fs::create_dir_all(path.parent().expect("exe parent")).expect("exe directory");
    let mut bytes = b"MZ".to_vec();
    bytes.extend_from_slice(&[0; 32]);
    bytes.extend(utf16le_key_value("ProductName", product_name));
    bytes.extend(utf16le_key_value("ProductVersion", version));
    fs::write(path, bytes).expect("fake exe");
}

fn product(agent_id: AgentCatalogId) -> &'static DesktopProduct {
    desktop_product(agent_id).expect("closed desktop product")
}

#[cfg(target_os = "macos")]
#[test]
fn macos_observation_keys_off_bundle_id_not_folder_name() {
    let root = tempfile::tempdir().expect("temp");
    let apps = root.path().join("Applications");
    fs::create_dir_all(&apps).expect("applications");
    write_fake_macos_app(
        &apps,
        "NotTheProductName",
        WORKBUDDY_MACOS_BUNDLE_ID,
        "5.5.3",
    );
    write_fake_macos_app(&apps, "WorkBuddy", "com.evil.workbuddy", "9.9.9");
    write_fake_macos_app(
        &apps,
        "WorkBuddy Legacy",
        "com.workbuddy.workbuddy",
        "1.0.0",
    );
    write_fake_macos_app(&apps, "QoderWork CN", "com.qoder.work.cn", "0.9.12");
    write_fake_macos_app(&apps, "TRAE SOLO CN", "cn.trae.solo.app", "0.1.51");

    let workbuddy = discover_macos_installations(
        product(AgentCatalogId::WorkBuddy),
        std::slice::from_ref(&apps),
    );
    assert_eq!(workbuddy.len(), 1);
    assert_eq!(workbuddy[0].local_version.as_deref(), Some("5.5.3"));

    let qoder = discover_macos_installations(
        product(AgentCatalogId::QoderWork),
        std::slice::from_ref(&apps),
    );
    assert_eq!(qoder.len(), 1);
    assert_eq!(qoder[0].local_version.as_deref(), Some("0.9.12"));

    let trae = discover_macos_installations(
        product(AgentCatalogId::TraeWork),
        std::slice::from_ref(&apps),
    );
    assert_eq!(trae.len(), 1);
    assert_eq!(trae[0].local_version.as_deref(), Some("0.1.51"));
}

#[test]
fn opencode_is_a_managed_desktop_product_with_official_bundle_id() {
    let item = product(AgentCatalogId::OpenCode);
    assert_eq!(item.macos_bundle_id, "ai.opencode.desktop");
    assert_eq!(item.windows_product_names, &["OpenCode"]);
    assert_eq!(
        item.windows_relative_exes,
        &[
            "@opencodedesktop/OpenCode.exe",
            "@opencode-aidesktop/OpenCode.exe",
            "OpenCode/OpenCode.exe",
        ]
    );
    assert!(windows_exe_install_admitted(AgentCatalogId::OpenCode));
    assert!(windows_exe_install_admitted(AgentCatalogId::WorkBuddy));
    assert!(windows_exe_install_admitted(AgentCatalogId::QoderWork));
    assert!(windows_exe_install_admitted(AgentCatalogId::TraeWork));
    assert!(!windows_exe_install_admitted(AgentCatalogId::ClaudeCode));
}

#[test]
fn claude_is_a_managed_desktop_product_with_official_bundle_id() {
    let item = product(AgentCatalogId::ClaudeCode);
    assert_eq!(item.macos_bundle_id, "com.anthropic.claudefordesktop");
    assert!(item.windows_product_names.is_empty());
    assert!(item.windows_relative_exes.is_empty());
    assert!(desktop_product(AgentCatalogId::GrokBuild).is_none());
}

#[test]
fn discovered_update_eligibility_ands_product_policy() {
    assert!(!discovered_update_eligible(AgentCatalogId::QoderWork, true));
    assert!(!discovered_update_eligible(AgentCatalogId::TraeWork, true));
    assert!(!discovered_update_eligible(AgentCatalogId::WorkBuddy, true));
    assert!(discovered_update_eligible(AgentCatalogId::OpenCode, true));
    assert!(!discovered_update_eligible(
        AgentCatalogId::ClaudeCode,
        true
    ));
    assert!(!discovered_update_eligible(
        AgentCatalogId::WorkBuddy,
        false
    ));
    assert!(!discovered_update_eligible(AgentCatalogId::OpenCode, false));
    assert!(!discovered_update_eligible(AgentCatalogId::GrokBuild, true));
}

#[test]
fn managed_desktop_launch_delegates_to_process_launch_and_does_not_scan_launch_services() {
    let source = include_str!("../desktop.rs");
    let production = source
        .split("#[cfg(test)]")
        .next()
        .expect("production source");
    assert!(production.contains("launch_trusted_macos_application_as_user"));
    assert!(production.contains("read_structured_bundle_plist"));
    assert!(!production.contains("Command::new(\"open\")"));
    for needle in [
        "mdfind",
        "lsregister",
        "NSWorkspace",
        "MDQuery",
        "LaunchServices",
    ] {
        assert!(
            !production.contains(needle),
            "managed discovery must not grow a Launch Services scanner: {needle}"
        );
    }
}

#[cfg(target_os = "macos")]
fn convert_plist_to_binary(app: &Path) {
    let plist = app.join("Contents/Info.plist");
    let status = std::process::Command::new("plutil")
        .args(["-convert", "binary1"])
        .arg(&plist)
        .status()
        .expect("plutil");
    assert!(status.success());
}

#[cfg(target_os = "macos")]
#[test]
fn opencode_desktop_discovery_covers_zero_one_many_binary_wrong_id_symlink_and_nested() {
    let root = tempfile::tempdir().expect("temp");
    let user = root.path().join("UserApps");
    let system = root.path().join("SystemApps");
    fs::create_dir_all(&user).expect("user apps");
    fs::create_dir_all(&system).expect("system apps");

    assert!(discover_macos_installations(
        product(AgentCatalogId::OpenCode),
        &[user.clone(), system.clone()],
    )
    .is_empty());

    write_fake_macos_app(&user, "OpenCode", "ai.opencode.desktop", "1.2.3");
    write_fake_macos_app(&system, "OpenCode", "ai.opencode.desktop", "1.4.0");
    write_fake_macos_app(&user, "OpenCode Fake", "ai.opencode.imposter", "9.9.9");
    let nested = user.join("Nested");
    fs::create_dir_all(&nested).expect("nested");
    write_fake_macos_app(&nested, "OpenCode", "ai.opencode.desktop", "0.0.1");
    convert_plist_to_binary(&system.join("OpenCode.app"));

    let symlink_app = user.join("OpenCode Link.app");
    std::os::unix::fs::symlink(user.join("OpenCode.app"), &symlink_app).expect("symlink");

    let found = discover_macos_installations(
        product(AgentCatalogId::OpenCode),
        &[user.clone(), system.clone()],
    );
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|item| item
        .evidence_codes
        .contains(&InstallationEvidenceCode::BundleIdentity)));
    assert!(found
        .iter()
        .any(|item| item.local_version.as_deref() == Some("1.2.3")));
    assert!(found
        .iter()
        .any(|item| item.local_version.as_deref() == Some("1.4.0")));
    assert!(!found.iter().any(|item| item.path == symlink_app));
    assert!(!found.iter().any(|item| item.path.starts_with(&nested)));

    fs::write(
        user.join("OpenCode.app/Contents/Info.plist"),
        b"not a plist",
    )
    .expect("corrupt");
    let after_corrupt = discover_macos_installations(
        product(AgentCatalogId::OpenCode),
        std::slice::from_ref(&user),
    );
    assert!(after_corrupt.is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn claude_desktop_discovery_keys_off_bundle_id_and_info_plist_version() {
    let root = tempfile::tempdir().expect("temp");
    let apps = root.path().join("Applications");
    fs::create_dir_all(&apps).expect("applications");
    write_fake_macos_app(&apps, "Claude", "com.anthropic.claudefordesktop", "1.2.3");
    write_fake_macos_app(&apps, "Claude Fake", "com.anthropic.imposter", "9.9.9");

    let found = discover_macos_installations(
        product(AgentCatalogId::ClaudeCode),
        std::slice::from_ref(&apps),
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].local_version.as_deref(), Some("1.2.3"));
    assert_eq!(found[0].package_kind, InstallationPackageKind::AppBundle);
    assert!(found[0]
        .path
        .file_name()
        .is_some_and(|name| name == "Claude.app"));
}

fn write_trae_product_json(install_root: &Path, tron_build_version: &str) {
    fs::create_dir_all(install_root).expect("product json dir");
    fs::write(
        install_root.join("product.json"),
        format!(r#"{{"appVersion":"0.1.51","tronBuildVersion":"{tron_build_version}"}}"#),
    )
    .expect("product json");
}

#[cfg(target_os = "macos")]
#[test]
fn trae_macos_local_version_uses_tron_build_not_electron_app_version() {
    let root = tempfile::tempdir().expect("temp");
    let apps = root.path().join("Applications");
    fs::create_dir_all(&apps).expect("applications");
    write_fake_macos_app(&apps, "TRAE SOLO CN", "cn.trae.solo.app", "0.1.51");
    write_trae_product_json(
        &apps
            .join("TRAE SOLO CN.app")
            .join("Contents")
            .join("Resources")
            .join("app"),
        "2.3.71801",
    );
    let macos = discover_macos_installations(
        product(AgentCatalogId::TraeWork),
        std::slice::from_ref(&apps),
    );
    assert_eq!(macos.len(), 1);
    assert_eq!(macos[0].local_version.as_deref(), Some("2.3.71801"));
}

#[test]
fn trae_windows_local_version_uses_tron_build_not_electron_app_version() {
    let root = tempfile::tempdir().expect("temp");
    let programs = root.path().join("Programs");
    write_fake_windows_exe(
        &programs.join("TRAE SOLO CN").join("TRAE SOLO CN.exe"),
        "TRAE SOLO CN",
        "0.1.51",
    );
    write_trae_product_json(
        &programs.join("TRAE SOLO CN").join("resources").join("app"),
        "2.3.71801",
    );
    let windows = discover_windows_known_path_installations(
        product(AgentCatalogId::TraeWork),
        std::slice::from_ref(&programs),
    );
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].local_version.as_deref(), Some("2.3.71801"));
}

#[test]
fn windows_observation_requires_closed_relative_exe_and_product_name() {
    let root = tempfile::tempdir().expect("temp");
    let programs = root.path().join("Programs");
    write_fake_windows_exe(
        &programs.join("WorkBuddy").join("WorkBuddy.exe"),
        "WorkBuddy",
        "5.3.14",
    );
    write_fake_windows_exe(
        &programs.join("QoderWork CN").join("QoderWork CN.exe"),
        "Not Qoder",
        "0.9.12",
    );
    write_fake_windows_exe(
        &programs.join("QoderWorkCN").join("QoderWorkCN.exe"),
        "QoderWorkCN",
        "0.9.12",
    );
    write_fake_windows_exe(
        &programs.join("Other").join("WorkBuddy.exe"),
        "WorkBuddy",
        "5.3.14",
    );

    let workbuddy = discover_windows_known_path_installations(
        product(AgentCatalogId::WorkBuddy),
        std::slice::from_ref(&programs),
    );
    assert_eq!(workbuddy.len(), 1);
    assert_eq!(workbuddy[0].local_version.as_deref(), Some("5.3.14"));

    let qoder = discover_windows_known_path_installations(
        product(AgentCatalogId::QoderWork),
        std::slice::from_ref(&programs),
    );
    assert_eq!(qoder.len(), 1);
    assert_eq!(qoder[0].local_version.as_deref(), Some("0.9.12"));

    assert!(discover_windows_known_path_installations(
        product(AgentCatalogId::TraeWork),
        std::slice::from_ref(&programs),
    )
    .is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn vendor_config_directories_are_not_macos_install_evidence() {
    let root = tempfile::tempdir().expect("temp");
    fs::create_dir_all(root.path().join(".workbuddy")).expect("workbuddy config");
    fs::create_dir_all(root.path().join(".qoderwork")).expect("qoder config");
    fs::create_dir_all(root.path().join(".trae")).expect("trae config");
    let apps = root.path().join("Applications");
    fs::create_dir_all(&apps).expect("applications");

    for agent_id in [
        AgentCatalogId::WorkBuddy,
        AgentCatalogId::QoderWork,
        AgentCatalogId::TraeWork,
    ] {
        let item = product(agent_id);
        assert!(discover_macos_installations(item, std::slice::from_ref(&apps)).is_empty());
        assert_eq!(
            launch_macos_if_present(item, std::slice::from_ref(&apps)),
            Err(AgentReasonCode::InstalledNotRunnable)
        );
    }
}

#[test]
fn vendor_config_directories_are_not_windows_known_path_evidence() {
    let root = tempfile::tempdir().expect("temp");
    fs::create_dir_all(root.path().join(".workbuddy")).expect("workbuddy config");
    fs::create_dir_all(root.path().join(".qoderwork")).expect("qoder config");
    fs::create_dir_all(root.path().join(".trae")).expect("trae config");
    let programs = root.path().join("Programs");
    fs::create_dir_all(&programs).expect("programs");

    for agent_id in [
        AgentCatalogId::WorkBuddy,
        AgentCatalogId::QoderWork,
        AgentCatalogId::TraeWork,
    ] {
        assert!(discover_windows_known_path_installations(
            product(agent_id),
            std::slice::from_ref(&programs),
        )
        .is_empty());
    }
}

fn deployment_evidence(
    path: PathBuf,
    scope: InstallationScope,
    version: &str,
) -> DesktopInstallationEvidence {
    DesktopInstallationEvidence {
        stable_key: format!("test:{}", path.display()),
        path,
        scope,
        package_kind: InstallationPackageKind::AppBundle,
        local_version: Some(version.to_string()),
        owner: InstallationOwner::VendorInstaller,
        launch_eligible: true,
        update_eligible: true,
        reason_codes: Vec::new(),
        evidence_codes: vec![InstallationEvidenceCode::BundleIdentity],
    }
}

fn windows_deployment_evidence(
    path: PathBuf,
    scope: InstallationScope,
    version: &str,
    stable_key: &str,
) -> DesktopInstallationEvidence {
    DesktopInstallationEvidence {
        stable_key: stable_key.to_string(),
        path,
        scope,
        package_kind: InstallationPackageKind::Exe,
        local_version: Some(version.to_string()),
        owner: InstallationOwner::VendorInstaller,
        launch_eligible: true,
        update_eligible: true,
        reason_codes: Vec::new(),
        evidence_codes: vec![InstallationEvidenceCode::FileIdentity],
    }
}

#[test]
fn deployment_readback_requires_the_exact_selected_path_scope_and_version() {
    let root = tempfile::tempdir().expect("temp");
    let user = root.path().join("User Applications");
    let system = root.path().join("System Applications");
    let selected = user.join("Product.app");
    let existing_system = system.join("Product.app");
    fs::create_dir_all(&selected).expect("selected bundle");
    fs::create_dir_all(&existing_system).expect("existing system bundle");
    let selected = fs::canonicalize(selected).expect("selected canonical");
    let existing_system = fs::canonicalize(existing_system).expect("system canonical");
    let baseline = DesktopInstallationBaseline {
        installations: vec![BaselineInstallation {
            path: existing_system.clone(),
            scope: InstallationScope::AllUsers,
            stable_key: "test:existing-system".to_string(),
            local_version: Some("1.0.0".to_string()),
        }],
        complete: true,
    };
    let after = vec![
        deployment_evidence(selected.clone(), InstallationScope::CurrentUser, "2.0.0"),
        deployment_evidence(existing_system, InstallationScope::AllUsers, "1.0.0"),
    ];

    assert_eq!(
        verify_desktop_deployment_candidates(
            &baseline,
            after.clone(),
            &selected,
            InstallationScope::CurrentUser,
            "2.0.0",
        ),
        Ok(())
    );
    assert_eq!(
        verify_desktop_deployment_candidates(
            &baseline,
            after.clone(),
            &selected,
            InstallationScope::AllUsers,
            "2.0.0",
        ),
        Err(AgentReasonCode::InstallationVerificationFailed)
    );
    assert_eq!(
        verify_desktop_deployment_candidates(
            &baseline,
            after,
            &selected,
            InstallationScope::CurrentUser,
            "2.0.1",
        ),
        Err(AgentReasonCode::InstallationVerificationFailed)
    );
}

#[test]
fn deployment_readback_rejects_an_undeclared_cross_scope_copy() {
    let root = tempfile::tempdir().expect("temp");
    let selected = root.path().join("User Applications/Product.app");
    let duplicate = root.path().join("System Applications/Product.app");
    fs::create_dir_all(&selected).expect("selected bundle");
    fs::create_dir_all(&duplicate).expect("duplicate bundle");
    let selected = fs::canonicalize(selected).expect("selected canonical");
    let duplicate = fs::canonicalize(duplicate).expect("duplicate canonical");

    assert_eq!(
        verify_desktop_deployment_candidates(
            &DesktopInstallationBaseline {
                installations: Vec::new(),
                complete: true,
            },
            vec![
                deployment_evidence(selected.clone(), InstallationScope::CurrentUser, "2.0.0",),
                deployment_evidence(duplicate, InstallationScope::AllUsers, "2.0.0",),
            ],
            &selected,
            InstallationScope::CurrentUser,
            "2.0.0",
        ),
        Err(AgentReasonCode::InstallationVerificationFailed)
    );
}

#[test]
fn windows_fresh_readback_requires_one_new_candidate_in_the_selected_scope() {
    let user = PathBuf::from("C:/Users/Alice/AppData/Local/Programs/WorkBuddy/WorkBuddy.exe");
    let machine = PathBuf::from("C:/Program Files/WorkBuddy/WorkBuddy.exe");
    let baseline = DesktopInstallationBaseline {
        installations: Vec::new(),
        complete: true,
    };
    assert_eq!(
        verify_windows_deployment_candidates(
            &baseline,
            vec![windows_deployment_evidence(
                user.clone(),
                InstallationScope::CurrentUser,
                "5.3.14",
                "file:new-user",
            )],
            &WindowsDeploymentExpectation::FreshCurrentUser,
            Some("5.3.14.36279234"),
        ),
        Ok(())
    );
    assert_eq!(
        verify_windows_deployment_candidates(
            &baseline,
            vec![windows_deployment_evidence(
                machine,
                InstallationScope::AllUsers,
                "5.3.14",
                "file:new-machine",
            )],
            &WindowsDeploymentExpectation::FreshCurrentUser,
            Some("5.3.14.36279234"),
        ),
        Err(AgentReasonCode::InstallationVerificationFailed)
    );
    assert_eq!(
        verify_windows_deployment_candidates(
            &baseline,
            vec![
                windows_deployment_evidence(
                    user,
                    InstallationScope::CurrentUser,
                    "5.3.14",
                    "file:new-user",
                ),
                windows_deployment_evidence(
                    PathBuf::from("D:/Apps/WorkBuddy.exe"),
                    InstallationScope::Custom,
                    "5.3.14",
                    "file:new-custom",
                ),
            ],
            &WindowsDeploymentExpectation::FreshVendorChoice,
            Some("5.3.14.36279234"),
        ),
        Err(AgentReasonCode::InstallationVerificationFailed)
    );
}

#[test]
fn windows_readback_never_succeeds_from_an_incomplete_baseline() {
    let baseline = DesktopInstallationBaseline {
        installations: Vec::new(),
        complete: false,
    };
    let after = vec![windows_deployment_evidence(
        PathBuf::from("C:/Users/Alice/AppData/Local/Programs/WorkBuddy/WorkBuddy.exe"),
        InstallationScope::CurrentUser,
        "5.3.14",
        "file:new-user",
    )];

    assert_eq!(
        verify_windows_deployment_candidates(
            &baseline,
            after,
            &WindowsDeploymentExpectation::FreshCurrentUser,
            Some("5.3.14.36279234"),
        ),
        Err(AgentReasonCode::NativeProjectionUnavailable)
    );
}

#[test]
fn windows_update_readback_requires_authoritative_change_at_the_same_target() {
    let path = PathBuf::from("C:/Users/Alice/AppData/Local/Programs/Qoder/Qoder.exe");
    let baseline = DesktopInstallationBaseline {
        installations: vec![BaselineInstallation {
            path: path.clone(),
            scope: InstallationScope::CurrentUser,
            stable_key: "file:before".to_string(),
            local_version: Some("0.9.12".to_string()),
        }],
        complete: true,
    };
    let expectation = WindowsDeploymentExpectation::Existing {
        path: path.clone(),
        scope: InstallationScope::CurrentUser,
    };
    assert_eq!(
        verify_windows_deployment_candidates(
            &baseline,
            vec![windows_deployment_evidence(
                path.clone(),
                InstallationScope::CurrentUser,
                "0.9.15",
                "file:after",
            )],
            &expectation,
            Some("0.9.15"),
        ),
        Ok(())
    );
    assert_eq!(
        verify_windows_deployment_candidates(
            &baseline,
            vec![windows_deployment_evidence(
                path,
                InstallationScope::CurrentUser,
                "0.9.12",
                "file:before",
            )],
            &expectation,
            Some("0.9.15"),
        ),
        Err(AgentReasonCode::InstallationVerificationFailed)
    );
}
