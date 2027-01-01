#![cfg(test)]
use std::{collections::HashMap, path::PathBuf};

use super::*;
use crate::services::external_agents::AgentCatalogId;

struct FakeInspector {
    outcomes: HashMap<PathBuf, Result<InspectedWindowsExecutable, WindowsInspectionFailure>>,
}

impl WindowsExecutableInspector for FakeInspector {
    fn inspect(
        &self,
        path: &Path,
        _policy: &WindowsProductPolicy,
    ) -> Result<InspectedWindowsExecutable, WindowsInspectionFailure> {
        self.outcomes
            .get(path)
            .cloned()
            .unwrap_or(Err(WindowsInspectionFailure::Missing))
    }
}

fn product() -> DesktopProduct {
    DesktopProduct {
        agent_id: AgentCatalogId::WorkBuddy,
        macos_bundle_id: "com.tencent.workbuddy.mac",
        windows_product_names: &["WorkBuddy"],
        windows_relative_exes: &["WorkBuddy/WorkBuddy.exe"],
    }
}

#[test]
fn trusted_file_identity_merges_registry_and_known_path_evidence_later() {
    let user_root = PathBuf::from("C:/Users/test/AppData/Local/Programs");
    let path = user_root.join("WorkBuddy/WorkBuddy.exe");
    let inspector = FakeInspector {
        outcomes: HashMap::from([(
            path.clone(),
            Ok(InspectedWindowsExecutable {
                stable_file_key: "windows-file:1:2".into(),
                product_version: Some("5.3.14".into()),
                machine: 0x8664,
            }),
        )]),
    };
    let rows = normalize_hints(
        &product(),
        std::slice::from_ref(&user_root),
        vec![
            WindowsPathHint {
                path: path.clone(),
                source: WindowsEvidenceSource::KnownPath,
                registration_scope: InstallationScope::CurrentUser,
                registration_version: None,
            },
            WindowsPathHint {
                path,
                source: WindowsEvidenceSource::AppPaths,
                registration_scope: InstallationScope::CurrentUser,
                registration_version: Some("5.3.14".into()),
            },
        ],
        &inspector,
    );
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.stable_key == "windows-file:1:2"));
    assert!(rows
        .iter()
        .all(|row| row.launch_eligible && row.update_eligible));
}

#[test]
fn stale_registration_remains_visible_but_known_path_absence_does_not() {
    let path = PathBuf::from("C:/Missing/WorkBuddy.exe");
    let inspector = FakeInspector {
        outcomes: HashMap::new(),
    };
    let rows = normalize_hints(
        &product(),
        &[],
        vec![
            WindowsPathHint {
                path: path.clone(),
                source: WindowsEvidenceSource::KnownPath,
                registration_scope: InstallationScope::CurrentUser,
                registration_version: None,
            },
            WindowsPathHint {
                path,
                source: WindowsEvidenceSource::Uninstall,
                registration_scope: InstallationScope::AllUsers,
                registration_version: Some("5.3.14".into()),
            },
        ],
        &inspector,
    );
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].launch_eligible);
    assert_eq!(rows[0].reason_codes, [AgentReasonCode::TargetNotExecutable]);
    assert_eq!(rows[0].scope, InstallationScope::Custom);
}

#[test]
fn registry_discovery_outside_known_roots_is_custom_not_the_registry_hive_scope() {
    let path = PathBuf::from("D:/Apps/WorkBuddy/WorkBuddy.exe");
    let inspector = FakeInspector {
        outcomes: HashMap::from([(
            path.clone(),
            Ok(InspectedWindowsExecutable {
                stable_file_key: "windows-file:9:9".into(),
                product_version: Some("5.3.14".into()),
                machine: 0x8664,
            }),
        )]),
    };
    let rows = normalize_hints(
        &product(),
        &[
            PathBuf::from("C:/Users/test/AppData/Local/Programs"),
            PathBuf::from("C:/Program Files"),
        ],
        vec![WindowsPathHint {
            path,
            source: WindowsEvidenceSource::Uninstall,
            registration_scope: InstallationScope::AllUsers,
            registration_version: Some("5.3.14".into()),
        }],
        &inspector,
    );

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].scope, InstallationScope::Custom);
    assert!(rows[0].launch_eligible);
}

#[test]
fn signer_or_product_mismatch_never_becomes_actionable() {
    for failure in [
        WindowsInspectionFailure::ProductIdentityMismatch,
        WindowsInspectionFailure::SignatureInvalid,
        WindowsInspectionFailure::SignerMismatch,
        WindowsInspectionFailure::ArchitectureUnsupported,
        WindowsInspectionFailure::IdentityChanged,
        WindowsInspectionFailure::UnsafeFileShape,
        WindowsInspectionFailure::Unavailable,
    ] {
        let path = PathBuf::from("C:/Programs/WorkBuddy.exe");
        let inspector = FakeInspector {
            outcomes: HashMap::from([(path.clone(), Err(failure))]),
        };
        let rows = normalize_hints(
            &product(),
            &[],
            vec![WindowsPathHint {
                path,
                source: WindowsEvidenceSource::AppPaths,
                registration_scope: InstallationScope::CurrentUser,
                registration_version: None,
            }],
            &inspector,
        );
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].launch_eligible);
        assert!(!rows[0].update_eligible);
    }
}

#[test]
fn display_icon_parser_never_treats_arguments_as_a_path() {
    assert_eq!(
        display_icon_path(r#""C:\Apps\WorkBuddy.exe",0"#),
        Some(PathBuf::from(r"C:\Apps\WorkBuddy.exe"))
    );
    assert_eq!(
        display_icon_path(r"C:\Apps\WorkBuddy.exe,12"),
        Some(PathBuf::from(r"C:\Apps\WorkBuddy.exe"))
    );
    assert!(display_icon_path("\"C:\\Apps\\WorkBuddy.exe -flag").is_none());
}

#[cfg(target_os = "windows")]
#[test]
fn nsis_uninstall_string_parent_is_install_dir() {
    assert_eq!(
        install_dir_from_registered_path_value(
            r#""C:\Program Files\QoderWork CN\QoderWork CN\Uninstall QoderWork CN.exe" /allusers"#
        ),
        Some(PathBuf::from(r"C:\Program Files\QoderWork CN\QoderWork CN"))
    );
    assert_eq!(
        install_dir_from_registered_path_value(
            r"C:\Program Files\QoderWork CN\QoderWork CN\uninstallerIcon.ico"
        ),
        Some(PathBuf::from(r"C:\Program Files\QoderWork CN\QoderWork CN"))
    );
    assert_eq!(
        install_dir_from_registered_path_value(
            r#""C:\Program Files\WorkBuddy\Uninstall WorkBuddy.exe" /allusers"#
        ),
        Some(PathBuf::from(r"C:\Program Files\WorkBuddy"))
    );
}

#[test]
fn uninstall_display_name_matches_closed_name_or_bounded_version_suffix() {
    assert!(uninstall_display_name_matches("OpenCode", &["OpenCode"]));
    assert!(uninstall_display_name_matches(
        "OpenCode 1.18.27",
        &["OpenCode"]
    ));
    assert!(!uninstall_display_name_matches(
        "OpenCode Dev",
        &["OpenCode"]
    ));
    assert!(!uninstall_display_name_matches(
        "OpenCode Beta",
        &["OpenCode"]
    ));
    assert!(!uninstall_display_name_matches("OpenCodeAI", &["OpenCode"]));
    assert!(!uninstall_display_name_matches(
        "OpenCode 1.18.27-beta",
        &["OpenCode"]
    ));
}

#[test]
fn opencode_windows_identity_is_frozen_from_winverifytrust_hil() {
    let product = crate::agent_install::desktop::desktop_product(AgentCatalogId::OpenCode)
        .expect("OpenCode is a managed desktop product");
    let policy = product_policy(product);
    assert_eq!(product.windows_product_names, &["OpenCode"]);
    assert_eq!(
        product.windows_relative_exes,
        &[
            "@opencodedesktop/OpenCode.exe",
            "@opencode-aidesktop/OpenCode.exe",
            "OpenCode/OpenCode.exe",
        ]
    );
    assert_eq!(
        policy.signer_subjects,
        &["Anomaly Innovations, Inc https://anoma.ly/"]
    );
}

#[test]
fn current_products_have_reviewed_signer_subjects() {
    for agent_id in [
        AgentCatalogId::QoderWork,
        AgentCatalogId::TraeWork,
        AgentCatalogId::WorkBuddy,
        AgentCatalogId::OpenCode,
    ] {
        let product = crate::agent_install::desktop::desktop_product(agent_id)
            .expect("every managed desktop agent has one closed product policy");
        let policy = product_policy(product);
        assert!(!policy.product_names.is_empty());
        assert!(!policy.signer_subjects.is_empty());
        if agent_id == AgentCatalogId::TraeWork {
            assert!(policy.product_names.contains(&"TraeWork CN"));
        }
    }
}

#[test]
fn nsis_pe32_stub_is_admitted_only_as_vendor_installer() {
    assert!(vendor_installer_machine_admitted(
        AgentArch::X86_64,
        PE_MACHINE_I386
    ));
    assert!(vendor_installer_machine_admitted(
        AgentArch::X86_64,
        PE_MACHINE_AMD64
    ));
    assert!(!vendor_installer_machine_admitted(
        AgentArch::X86_64,
        PE_MACHINE_ARM64
    ));
    assert!(vendor_installer_machine_admitted(
        AgentArch::Aarch64,
        PE_MACHINE_I386
    ));
    assert!(vendor_installer_machine_admitted(
        AgentArch::Aarch64,
        PE_MACHINE_ARM64
    ));
    assert!(!vendor_installer_machine_admitted(
        AgentArch::Aarch64,
        PE_MACHINE_AMD64
    ));
    assert!(!installed_application_machine_admitted(PE_MACHINE_I386));
    assert!(installed_application_machine_admitted(PE_MACHINE_AMD64));
    assert!(installed_application_machine_admitted(PE_MACHINE_ARM64));
}
