//! Windows installation evidence and product policy.
//!
//! Registry/App Paths/MSIX records are discovery evidence only. A path becomes
//! actionable only after the native inspector proves a regular, non-reparse
//! executable, a closed product identity, a trusted Authenticode chain, the
//! reviewed signer subject, and a stable file identity. Renderer input never
//! reaches this module.

use std::path::PathBuf;

#[cfg(any(target_os = "windows", test))]
use std::path::Path;

use super::desktop::{DesktopInstallationEvidence, DesktopProduct};

#[cfg(any(target_os = "windows", test))]
use super::sources::{bounded_version, AgentArch};
#[cfg(any(target_os = "windows", test))]
use super::types::{
    AgentReasonCode, InstallationEvidenceCode, InstallationOwner, InstallationPackageKind,
    InstallationScope,
};

#[cfg(target_os = "windows")]
const MAX_REGISTRY_CHILDREN: usize = 4096;
#[cfg(any(target_os = "windows", test))]
const MAX_REGISTRY_STRING_CHARS: usize = 32 * 1024;

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum WindowsEvidenceSource {
    KnownPath,
    AppPaths,
    Uninstall,
}

#[cfg(any(target_os = "windows", test))]
impl WindowsEvidenceSource {
    fn code(self) -> InstallationEvidenceCode {
        match self {
            Self::KnownPath => InstallationEvidenceCode::KnownPath,
            Self::AppPaths => InstallationEvidenceCode::AppPathsRegistration,
            Self::Uninstall => InstallationEvidenceCode::UninstallRegistration,
        }
    }

    fn retains_missing_observation(self) -> bool {
        !matches!(self, Self::KnownPath)
    }
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct WindowsPathHint {
    path: PathBuf,
    source: WindowsEvidenceSource,
    registration_scope: InstallationScope,
    registration_version: Option<String>,
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct InspectedWindowsExecutable {
    stable_file_key: String,
    product_version: Option<String>,
    machine: u16,
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsInspectionFailure {
    Missing,
    UnsafeFileShape,
    ProductIdentityMismatch,
    SignatureInvalid,
    #[allow(dead_code)]
    SignerMismatch,
    ArchitectureUnsupported,
    #[allow(dead_code)]
    IdentityChanged,
    Unavailable,
}

#[cfg(any(target_os = "windows", test))]
trait WindowsExecutableInspector {
    fn inspect(
        &self,
        path: &Path,
        policy: &WindowsProductPolicy,
    ) -> Result<InspectedWindowsExecutable, WindowsInspectionFailure>;
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy)]
struct WindowsProductPolicy {
    product_names: &'static [&'static str],
    signer_subjects: &'static [&'static str],
}

#[cfg(any(target_os = "windows", test))]
fn product_policy(product: &DesktopProduct) -> WindowsProductPolicy {
    let signer_subjects: &[&str] = match product.agent_id {
        crate::services::external_agents::AgentCatalogId::QoderWork => {
            &["Alibaba Cloud Computing Co., Ltd."]
        }
        crate::services::external_agents::AgentCatalogId::TraeWork => &["北京引力弹弓科技有限公司"],
        crate::services::external_agents::AgentCatalogId::WorkBuddy => {
            &["Tencent Technology (Shenzhen) Company Limited"]
        }
        crate::services::external_agents::AgentCatalogId::OpenCode => {
            &["Anomaly Innovations, Inc https://anoma.ly/"]
        }
        _ => &[],
    };
    WindowsProductPolicy {
        product_names: product.windows_product_names,
        signer_subjects,
    }
}

/// Uninstall DisplayName matches a closed ProductName exactly (ASCII-case
/// insensitive) or `{name} {bounded_version}`. Channel suffixes such as
/// `Dev`/`Beta` and prerelease versions are not identity.
#[cfg(any(target_os = "windows", test))]
fn uninstall_display_name_matches(display_name: &str, product_names: &[&str]) -> bool {
    product_names.iter().any(|expected| {
        if display_name.eq_ignore_ascii_case(expected) {
            return true;
        }
        let Some(head) = display_name.get(..expected.len()) else {
            return false;
        };
        if !head.eq_ignore_ascii_case(expected) {
            return false;
        }
        display_name
            .get(expected.len()..)
            .and_then(|suffix| suffix.strip_prefix(' '))
            .is_some_and(|version| bounded_version(version).is_some())
    })
}

#[cfg(target_os = "windows")]
pub(super) fn discover_windows_installations(
    product: &DesktopProduct,
    roots: &[PathBuf],
) -> Vec<DesktopInstallationEvidence> {
    discover_windows_inventory(product, roots).installations
}

#[cfg(not(target_os = "windows"))]
pub(super) fn discover_windows_installations(
    product: &DesktopProduct,
    roots: &[PathBuf],
) -> Vec<DesktopInstallationEvidence> {
    // Platform-neutral tests keep their existing fake-PE fixture. The shipped
    // Windows build never uses the UTF-16 window scanner.
    super::desktop::discover_windows_known_path_installations(product, roots)
}

#[cfg(target_os = "windows")]
pub(super) struct WindowsInstallationDiscovery {
    pub(super) installations: Vec<DesktopInstallationEvidence>,
    pub(super) complete: bool,
}

#[cfg(target_os = "windows")]
pub(super) fn discover_windows_inventory(
    product: &DesktopProduct,
    roots: &[PathBuf],
) -> WindowsInstallationDiscovery {
    native::discover(product, roots)
}

#[cfg(target_os = "windows")]
pub(super) fn verify_windows_installer(
    product: &DesktopProduct,
    path: &Path,
    architecture: super::sources::AgentArch,
) -> Result<Option<String>, AgentReasonCode> {
    native::verify_installer(path, &product_policy(product), architecture)
        .map(|inspection| inspection.product_version)
        .map_err(install_inspection_reason)
}

#[cfg(target_os = "windows")]
pub(crate) fn verify_pinned_authenticode(
    path: &Path,
    publisher: &str,
    certificate_sha256: &str,
) -> Result<(), String> {
    native::verify_pinned_signer(path, publisher, certificate_sha256)
        .map_err(|error| format!("Windows installer signature rejected: {error:?}"))
}

#[cfg(target_os = "windows")]
fn install_inspection_reason(failure: WindowsInspectionFailure) -> AgentReasonCode {
    match failure {
        WindowsInspectionFailure::Missing => AgentReasonCode::TargetNotExecutable,
        WindowsInspectionFailure::UnsafeFileShape => AgentReasonCode::PackageParseFailed,
        WindowsInspectionFailure::ProductIdentityMismatch
        | WindowsInspectionFailure::IdentityChanged => AgentReasonCode::PackageIdentityMismatch,
        WindowsInspectionFailure::SignatureInvalid | WindowsInspectionFailure::SignerMismatch => {
            AgentReasonCode::ChecksumMismatch
        }
        WindowsInspectionFailure::ArchitectureUnsupported => AgentReasonCode::PlatformUnsupported,
        WindowsInspectionFailure::Unavailable => AgentReasonCode::SourceNotVerified,
    }
}

#[cfg(any(target_os = "windows", test))]
fn normalize_hints(
    product: &DesktopProduct,
    roots: &[PathBuf],
    hints: Vec<WindowsPathHint>,
    inspector: &dyn WindowsExecutableInspector,
) -> Vec<DesktopInstallationEvidence> {
    let policy = product_policy(product);
    let mut evidence = Vec::new();
    for hint in deduplicate_hints(hints) {
        let scope = scope_for_path(&hint.path, roots).unwrap_or(match hint.source {
            WindowsEvidenceSource::KnownPath => hint.registration_scope,
            WindowsEvidenceSource::AppPaths | WindowsEvidenceSource::Uninstall => {
                InstallationScope::Custom
            }
        });
        match inspector.inspect(&hint.path, &policy) {
            Ok(inspection) => evidence.push(DesktopInstallationEvidence {
                stable_key: inspection.stable_file_key,
                path: hint.path,
                scope,
                package_kind: InstallationPackageKind::Exe,
                local_version: inspection.product_version.or(hint.registration_version),
                owner: InstallationOwner::VendorInstaller,
                launch_eligible: true,
                update_eligible: true,
                reason_codes: Vec::new(),
                evidence_codes: vec![hint.source.code(), InstallationEvidenceCode::FileIdentity],
            }),
            Err(WindowsInspectionFailure::Missing)
                if !hint.source.retains_missing_observation() => {}
            Err(failure) => evidence.push(DesktopInstallationEvidence {
                stable_key: format!(
                    "windows-observation:{:?}:{}",
                    hint.source,
                    hint.path.to_string_lossy()
                ),
                path: hint.path,
                scope,
                package_kind: InstallationPackageKind::Exe,
                local_version: hint.registration_version,
                owner: InstallationOwner::VendorInstaller,
                launch_eligible: false,
                update_eligible: false,
                reason_codes: vec![inspection_reason(failure)],
                evidence_codes: vec![hint.source.code()],
            }),
        }
    }
    evidence
}

#[cfg(any(target_os = "windows", test))]
fn deduplicate_hints(hints: Vec<WindowsPathHint>) -> Vec<WindowsPathHint> {
    let mut result = Vec::new();
    for hint in hints {
        if let Some(existing) = result.iter_mut().find(|existing: &&mut WindowsPathHint| {
            existing.path == hint.path
                && existing.source == hint.source
                && existing.registration_scope == hint.registration_scope
        }) {
            if existing.registration_version.is_none() {
                existing.registration_version = hint.registration_version;
            }
        } else {
            result.push(hint);
        }
    }
    result
}

#[cfg(any(target_os = "windows", test))]
fn scope_for_path(path: &Path, roots: &[PathBuf]) -> Option<InstallationScope> {
    roots.iter().enumerate().find_map(|(index, root)| {
        path.starts_with(root).then_some(if index == 0 {
            InstallationScope::CurrentUser
        } else {
            InstallationScope::AllUsers
        })
    })
}

#[cfg(any(target_os = "windows", test))]
fn inspection_reason(failure: WindowsInspectionFailure) -> AgentReasonCode {
    match failure {
        WindowsInspectionFailure::Missing => AgentReasonCode::TargetNotExecutable,
        WindowsInspectionFailure::ProductIdentityMismatch
        | WindowsInspectionFailure::IdentityChanged => AgentReasonCode::CandidateConflict,
        WindowsInspectionFailure::ArchitectureUnsupported => AgentReasonCode::PlatformUnsupported,
        WindowsInspectionFailure::UnsafeFileShape
        | WindowsInspectionFailure::SignatureInvalid
        | WindowsInspectionFailure::SignerMismatch
        | WindowsInspectionFailure::Unavailable => AgentReasonCode::SourceNotVerified,
    }
}

/// NSIS / electron-builder setup stubs are PE32 i386 even when the payload is
/// x64 or ARM64. Installed applications stay AMD64/ARM64 only so a 32-bit
/// uninstaller cannot become launchable.
#[cfg(any(target_os = "windows", test))]
const PE_MACHINE_I386: u16 = 0x014c;
#[cfg(any(target_os = "windows", test))]
const PE_MACHINE_AMD64: u16 = 0x8664;
#[cfg(any(target_os = "windows", test))]
const PE_MACHINE_ARM64: u16 = 0xaa64;

#[cfg(any(target_os = "windows", test))]
fn installed_application_machine_admitted(machine: u16) -> bool {
    machine == PE_MACHINE_AMD64 || machine == PE_MACHINE_ARM64
}

#[cfg(any(target_os = "windows", test))]
fn vendor_installer_machine_admitted(host: AgentArch, machine: u16) -> bool {
    match host {
        AgentArch::X86_64 => machine == PE_MACHINE_I386 || machine == PE_MACHINE_AMD64,
        AgentArch::Aarch64 => machine == PE_MACHINE_I386 || machine == PE_MACHINE_ARM64,
    }
}

#[cfg(any(target_os = "windows", test))]
fn bounded_registry_string(value: String) -> Option<String> {
    let trimmed = value.trim().trim_matches('"').trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_REGISTRY_STRING_CHARS
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_control)
    {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(any(target_os = "windows", test))]
fn display_icon_path(value: &str) -> Option<PathBuf> {
    let trimmed = value.trim();
    let raw = if let Some(remainder) = trimmed.strip_prefix('"') {
        let end = remainder.find('"')?;
        &remainder[..end]
    } else if let Some((path, index)) = trimmed.rsplit_once(',') {
        if index.trim().parse::<i32>().is_ok() {
            path.trim()
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    bounded_registry_string(raw.to_string()).map(PathBuf::from)
}

/// Parent of a registered file path. ARP `UninstallString` / `DisplayIcon` are
/// NSIS `$INSTDIR\file` evidence and must never be executed.
#[cfg(target_os = "windows")]
fn install_dir_from_registered_path_value(value: &str) -> Option<PathBuf> {
    let path = display_icon_path(value)?;
    let parent = path.parent()?;
    if parent.as_os_str().is_empty() || !parent.is_absolute() {
        None
    } else {
        Some(parent.to_path_buf())
    }
}

#[cfg(target_os = "windows")]
pub(super) fn configuration_desktop_installed(
    agent_id: crate::services::external_agents::AgentCatalogId,
) -> bool {
    let Some(product) = super::desktop::desktop_product(agent_id) else {
        return false;
    };
    crate::services::tooling::configuration_windows::with_shell_user(|context| {
        let mut roots = vec![context.user_local_app_data().join("Programs")];
        roots.extend(crate::windows_runtime::machine_program_files_directories());
        native::configuration_installed(product, &roots)
    })
}

#[cfg(target_os = "windows")]
mod native {
    use std::{
        collections::HashSet,
        ffi::{c_void, OsStr},
        mem::size_of,
        os::windows::ffi::OsStrExt,
        path::{Path, PathBuf},
        ptr,
    };

    use windows::{
        core::{GUID, PCWSTR, PWSTR},
        Win32::{
            Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE},
            Security::{
                Cryptography::{
                    CertCloseStore, CertFreeCertificateContext, CertGetNameStringW, CryptMsgClose,
                    CryptMsgGetAndVerifySigner, CryptMsgGetParam, CryptQueryObject, CERT_CONTEXT,
                    CERT_NAME_SIMPLE_DISPLAY_TYPE, CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
                    CERT_QUERY_FORMAT_FLAG_BINARY, CERT_QUERY_OBJECT_FILE, CMSG_SIGNER_COUNT_PARAM,
                    HCERTSTORE,
                },
                WinTrust::{
                    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA,
                    WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE,
                    WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT, WTD_REVOKE_WHOLECHAIN,
                    WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UICONTEXT_EXECUTE,
                    WTD_UI_NONE,
                },
            },
            Storage::FileSystem::{
                CreateFileW, GetFileInformationByHandle, GetFileVersionInfoSizeW,
                GetFileVersionInfoW, VerQueryValueW, BY_HANDLE_FILE_INFORMATION,
                FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
                FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
                OPEN_EXISTING,
            },
        },
    };
    use winreg::RegKey;

    use super::{
        bounded_registry_string, display_icon_path, install_dir_from_registered_path_value,
        normalize_hints, InspectedWindowsExecutable, WindowsEvidenceSource,
        WindowsExecutableInspector, WindowsInspectionFailure, WindowsInstallationDiscovery,
        WindowsPathHint, WindowsProductPolicy, MAX_REGISTRY_CHILDREN,
    };
    use crate::{
        agent_install::{desktop::DesktopProduct, sources::AgentArch, types::InstallationScope},
        windows_runtime::{
            open_inventory_child_read, open_machine_inventory_parent,
            open_shell_user_inventory_parent, require_interactive_user_context,
            revalidate_interactive_user_context, MachineRegistryLocation, RegistryView,
            ShellUserRegistryLocation,
        },
    };

    pub(super) fn discover(
        product: &DesktopProduct,
        roots: &[PathBuf],
    ) -> WindowsInstallationDiscovery {
        let context = require_interactive_user_context();
        let mut hints = known_path_hints(product, roots);
        let (registry_hints, registry_complete) = registry_hints(product);
        hints.extend(registry_hints);
        let context_ok = revalidate_interactive_user_context(context);
        if !context_ok {
            return WindowsInstallationDiscovery {
                installations: Vec::new(),
                complete: false,
            };
        }
        let installations = normalize_hints(product, roots, hints, &NativeInspector);
        WindowsInstallationDiscovery {
            installations,
            complete: registry_complete,
        }
    }

    pub(super) fn configuration_installed(product: &DesktopProduct, roots: &[PathBuf]) -> bool {
        use crate::services::tooling::configuration_windows::LocalFile;
        let (mut hints, complete) = registry_hints(product);
        if !complete {
            return false;
        }
        hints.extend(known_path_hints(product, roots));
        let policy = super::product_policy(product);
        let mut seen = HashSet::new();
        let mut installed = None;
        for hint in hints {
            // Registry icons can also point to uninstallers. Only inspect
            // reviewed executable names, even at a custom install location.
            if !product.windows_relative_exes.iter().any(|relative| {
                Path::new(relative)
                    .file_name()
                    .zip(hint.path.file_name())
                    .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
            }) || !seen.insert(hint.path.clone())
            {
                continue;
            }
            let Some(path) = executable_path_for(hint.path, true) else {
                return false;
            };
            let _guard = match LocalFile::open(&path) {
                Ok(guard) => guard,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return false,
            };
            let Ok(inspection) = inspect_executable(&path, &policy, true) else {
                return false;
            };
            if !super::installed_application_machine_admitted(inspection.machine)
                || installed
                    .as_ref()
                    .is_some_and(|id| id != &inspection.stable_file_key)
            {
                return false;
            }
            installed = Some(inspection.stable_file_key);
        }
        installed.is_some()
    }

    fn known_path_hints(product: &DesktopProduct, roots: &[PathBuf]) -> Vec<WindowsPathHint> {
        let mut hints = Vec::new();
        for (index, root) in roots.iter().enumerate() {
            let scope = if index == 0 {
                InstallationScope::CurrentUser
            } else {
                InstallationScope::AllUsers
            };
            for relative in product.windows_relative_exes {
                hints.push(WindowsPathHint {
                    path: root.join(relative),
                    source: WindowsEvidenceSource::KnownPath,
                    registration_scope: scope,
                    registration_version: None,
                });
            }
        }
        hints
    }

    fn registry_hints(product: &DesktopProduct) -> (Vec<WindowsPathHint>, bool) {
        let mut hints = Vec::new();
        let mut complete = true;
        for view in [RegistryView::Registry64, RegistryView::Registry32] {
            complete &= collect_optional_parent(
                open_shell_user_inventory_parent(ShellUserRegistryLocation::AppPaths, view),
                |parent| {
                    collect_app_paths(
                        parent,
                        view,
                        product,
                        InstallationScope::CurrentUser,
                        &mut hints,
                    )
                },
            );
            complete &= collect_optional_parent(
                open_machine_inventory_parent(MachineRegistryLocation::AppPaths, view),
                |parent| {
                    collect_app_paths(
                        parent,
                        view,
                        product,
                        InstallationScope::AllUsers,
                        &mut hints,
                    )
                },
            );
            complete &= collect_optional_parent(
                open_shell_user_inventory_parent(ShellUserRegistryLocation::Uninstall, view),
                |parent| {
                    collect_uninstall(
                        parent,
                        view,
                        product,
                        InstallationScope::CurrentUser,
                        &mut hints,
                    )
                },
            );
            complete &= collect_optional_parent(
                open_machine_inventory_parent(MachineRegistryLocation::Uninstall, view),
                |parent| {
                    collect_uninstall(
                        parent,
                        view,
                        product,
                        InstallationScope::AllUsers,
                        &mut hints,
                    )
                },
            );
        }
        (hints, complete)
    }

    fn collect_optional_parent(
        parent: std::io::Result<RegKey>,
        collect: impl FnOnce(&RegKey) -> bool,
    ) -> bool {
        match parent {
            Ok(parent) => collect(&parent),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) if crate::windows_runtime::is_rejected_symbolic_link_component(&error) => {
                true
            }
            Err(_) => false,
        }
    }

    fn collect_app_paths(
        parent: &RegKey,
        view: RegistryView,
        product: &DesktopProduct,
        scope: InstallationScope,
        hints: &mut Vec<WindowsPathHint>,
    ) -> bool {
        let mut complete = true;
        let mut names = HashSet::new();
        for relative in product.windows_relative_exes {
            if let Some(name) = Path::new(relative)
                .file_name()
                .and_then(|name| name.to_str())
            {
                names.insert(name.to_string());
            }
        }
        for name in names {
            let key = match open_inventory_child_read(parent, &name, view) {
                Ok(key) => key,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    complete = false;
                    continue;
                }
            };
            let Ok(value) = key.get_value::<String, _>("") else {
                continue;
            };
            let Some(path) = executable_registry_path(&value) else {
                continue;
            };
            hints.push(WindowsPathHint {
                path,
                source: WindowsEvidenceSource::AppPaths,
                registration_scope: scope,
                registration_version: None,
            });
        }
        complete
    }

    fn collect_uninstall(
        parent: &RegKey,
        view: RegistryView,
        product: &DesktopProduct,
        scope: InstallationScope,
        hints: &mut Vec<WindowsPathHint>,
    ) -> bool {
        let mut complete = true;
        for (count, name) in parent.enum_keys().enumerate() {
            if count >= MAX_REGISTRY_CHILDREN {
                complete = false;
                break;
            }
            let name = match name {
                Ok(name) => name,
                Err(_) => {
                    complete = false;
                    continue;
                }
            };
            let key = match open_inventory_child_read(parent, &name, view) {
                Ok(key) => key,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    complete = false;
                    continue;
                }
            };
            let Ok(display_name) = key.get_value::<String, _>("DisplayName") else {
                continue;
            };
            let Some(display_name) = bounded_registry_string(display_name) else {
                continue;
            };
            let matched =
                super::uninstall_display_name_matches(&display_name, product.windows_product_names);
            if !matched {
                continue;
            }
            let version = key
                .get_value::<String, _>("DisplayVersion")
                .ok()
                .and_then(bounded_registry_string);
            let icon_raw = key.get_value::<String, _>("DisplayIcon").ok();
            let location_raw = key.get_value::<String, _>("InstallLocation").ok();
            let uninstall_raw = key.get_value::<String, _>("UninstallString").ok();
            let icon_path = icon_raw
                .as_deref()
                .and_then(display_icon_path)
                .and_then(validate_executable_path);
            if let Some(path) = icon_path.clone() {
                hints.push(WindowsPathHint {
                    path,
                    source: WindowsEvidenceSource::Uninstall,
                    registration_scope: scope,
                    registration_version: version.clone(),
                });
            }
            if let Some(location) = location_raw
                .clone()
                .and_then(bounded_registry_string)
                .map(PathBuf::from)
            {
                push_uninstall_location_hints(
                    &location,
                    product,
                    scope,
                    version.as_deref(),
                    true,
                    hints,
                );
            }
            let mut derived_dirs = Vec::new();
            for value in [uninstall_raw.as_deref(), icon_raw.as_deref()]
                .into_iter()
                .flatten()
            {
                if let Some(dir) = install_dir_from_registered_path_value(value) {
                    if !derived_dirs.contains(&dir) {
                        derived_dirs.push(dir);
                    }
                }
            }
            for location in &derived_dirs {
                push_uninstall_location_hints(
                    location,
                    product,
                    scope,
                    version.as_deref(),
                    false,
                    hints,
                );
            }
        }
        complete
    }

    fn push_uninstall_location_hints(
        location: &Path,
        product: &DesktopProduct,
        scope: InstallationScope,
        version: Option<&str>,
        include_closed_relative: bool,
        hints: &mut Vec<WindowsPathHint>,
    ) {
        for relative in product.windows_relative_exes {
            let relative = Path::new(relative);
            let mut candidates = Vec::new();
            if let Some(name) = relative.file_name() {
                candidates.push(location.join(name));
            }
            if include_closed_relative {
                candidates.push(location.join(relative));
            }
            for candidate in candidates {
                if let Some(path) = validate_executable_path(candidate) {
                    hints.push(WindowsPathHint {
                        path,
                        source: WindowsEvidenceSource::Uninstall,
                        registration_scope: scope,
                        registration_version: version.map(str::to_string),
                    });
                }
            }
        }
    }

    fn executable_registry_path(value: &str) -> Option<PathBuf> {
        bounded_registry_string(value.to_string())
            .map(PathBuf::from)
            .and_then(validate_executable_path)
    }

    fn validate_executable_path(path: PathBuf) -> Option<PathBuf> {
        executable_path_for(path, false)
    }

    fn executable_path_for(path: PathBuf, configuration: bool) -> Option<PathBuf> {
        if path.is_absolute()
            && (!configuration
                || crate::services::tooling::configuration_windows::local_path(&path))
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
            && !path.to_string_lossy().contains('%')
        {
            Some(path)
        } else {
            None
        }
    }

    struct NativeInspector;

    impl WindowsExecutableInspector for NativeInspector {
        fn inspect(
            &self,
            path: &Path,
            policy: &WindowsProductPolicy,
        ) -> Result<InspectedWindowsExecutable, WindowsInspectionFailure> {
            inspect_installed_application(path, policy)
        }
    }

    fn inspect_executable(
        path: &Path,
        policy: &WindowsProductPolicy,
        configuration: bool,
    ) -> Result<InspectedWindowsExecutable, WindowsInspectionFailure> {
        let before = file_identity(path)?;
        let version = version_resource(path, configuration)?;
        if !policy
            .product_names
            .iter()
            .any(|expected| version.product_name.eq_ignore_ascii_case(expected))
        {
            return Err(WindowsInspectionFailure::ProductIdentityMismatch);
        }
        let machine = pe_machine(path)?;
        let wide = wide_path(path)?;
        if !verify_authenticode(&wide, None, configuration.then_some(policy.signer_subjects)) {
            return Err(WindowsInspectionFailure::SignatureInvalid);
        }
        Ok(InspectedWindowsExecutable {
            stable_file_key: format!(
                "windows-file:{:08x}:{:016x}",
                before.volume_serial, before.file_index
            ),
            product_version: version.product_version,
            machine,
        })
    }

    fn inspect_installed_application(
        path: &Path,
        policy: &WindowsProductPolicy,
    ) -> Result<InspectedWindowsExecutable, WindowsInspectionFailure> {
        let inspection = inspect_executable(path, policy, false)?;
        if !super::installed_application_machine_admitted(inspection.machine) {
            return Err(WindowsInspectionFailure::ArchitectureUnsupported);
        }
        Ok(inspection)
    }

    pub(super) fn verify_installer(
        path: &Path,
        policy: &WindowsProductPolicy,
        architecture: AgentArch,
    ) -> Result<InspectedWindowsExecutable, WindowsInspectionFailure> {
        let inspection = inspect_executable(path, policy, false)?;
        if !super::vendor_installer_machine_admitted(architecture, inspection.machine) {
            return Err(WindowsInspectionFailure::ArchitectureUnsupported);
        }
        Ok(inspection)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct FileIdentity {
        volume_serial: u32,
        file_index: u64,
    }

    fn file_identity(path: &Path) -> Result<FileIdentity, WindowsInspectionFailure> {
        let wide = wide_path(path)?;
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_READ_ATTRIBUTES.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
        }
        .map_err(|_| {
            if path.exists() {
                WindowsInspectionFailure::UnsafeFileShape
            } else {
                WindowsInspectionFailure::Missing
            }
        })?;
        if handle == INVALID_HANDLE_VALUE {
            return Err(WindowsInspectionFailure::Missing);
        }
        let owned = OwnedHandle(handle);
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(owned.0, &mut info) }
            .map_err(|_| WindowsInspectionFailure::Unavailable)?;
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(WindowsInspectionFailure::UnsafeFileShape);
        }
        Ok(FileIdentity {
            volume_serial: info.dwVolumeSerialNumber,
            file_index: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        })
    }

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE {
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    struct VersionResource {
        product_name: String,
        product_version: Option<String>,
    }

    fn version_resource(
        path: &Path,
        configuration: bool,
    ) -> Result<VersionResource, WindowsInspectionFailure> {
        use windows::Win32::Storage::FileSystem::{
            GetFileVersionInfoExW, GetFileVersionInfoSizeExW, FILE_VER_GET_NEUTRAL,
        };
        let wide = wide_path(path)?;
        let file = PCWSTR(wide.as_ptr());
        // Configuration identity must come from the protected executable,
        // never a separately resolved language resource.
        let size = if configuration {
            unsafe { GetFileVersionInfoSizeExW(FILE_VER_GET_NEUTRAL, file, ptr::null_mut()) }
        } else {
            unsafe { GetFileVersionInfoSizeW(file, None) }
        };
        if size == 0 || size > 16 * 1024 * 1024 {
            return Err(WindowsInspectionFailure::ProductIdentityMismatch);
        }
        let mut bytes = vec![0_u8; size as usize];
        let output = bytes.as_mut_ptr().cast();
        if configuration {
            unsafe { GetFileVersionInfoExW(FILE_VER_GET_NEUTRAL, file, None, size, output) }
        } else {
            unsafe { GetFileVersionInfoW(file, None, size, output) }
        }
        .map_err(|_| WindowsInspectionFailure::ProductIdentityMismatch)?;
        let translations = query_translation(&bytes).unwrap_or(vec![(0x0409, 0x04b0)]);
        let product_name = query_version_string(&bytes, &translations, "ProductName")
            .or_else(|| query_version_string(&bytes, &translations, "FileDescription"))
            .ok_or(WindowsInspectionFailure::ProductIdentityMismatch)?;
        let product_version = query_version_string(&bytes, &translations, "ProductVersion")
            .or_else(|| query_version_string(&bytes, &translations, "FileVersion"));
        Ok(VersionResource {
            product_name,
            product_version,
        })
    }

    fn query_translation(bytes: &[u8]) -> Option<Vec<(u16, u16)>> {
        let query = wide_string("\\VarFileInfo\\Translation");
        let mut pointer = ptr::null_mut();
        let mut length = 0_u32;
        let queried = unsafe {
            VerQueryValueW(
                bytes.as_ptr().cast(),
                PCWSTR(query.as_ptr()),
                &mut pointer,
                &mut length,
            )
        };
        if !queried.as_bool() {
            return None;
        }
        if pointer.is_null() || !(4..=256).contains(&length) || length % 4 != 0 {
            return None;
        }
        let pairs =
            unsafe { std::slice::from_raw_parts(pointer.cast::<u16>(), length as usize / 2) };
        Some(
            pairs
                .chunks_exact(2)
                .take(16)
                .map(|pair| (pair[0], pair[1]))
                .collect(),
        )
    }

    fn query_version_string(
        bytes: &[u8],
        translations: &[(u16, u16)],
        name: &str,
    ) -> Option<String> {
        translations.iter().find_map(|(language, codepage)| {
            let query = wide_string(&format!(
                "\\StringFileInfo\\{language:04x}{codepage:04x}\\{name}"
            ));
            let mut pointer = ptr::null_mut();
            let mut length = 0_u32;
            let queried = unsafe {
                VerQueryValueW(
                    bytes.as_ptr().cast(),
                    PCWSTR(query.as_ptr()),
                    &mut pointer,
                    &mut length,
                )
            };
            if !queried.as_bool() {
                return None;
            }
            if pointer.is_null() || length == 0 || length > 1024 {
                return None;
            }
            let units =
                unsafe { std::slice::from_raw_parts(pointer.cast::<u16>(), length as usize) };
            let end = units
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(units.len());
            bounded_registry_string(String::from_utf16(&units[..end]).ok()?)
        })
    }

    fn pe_machine(path: &Path) -> Result<u16, WindowsInspectionFailure> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::File::open(path).map_err(|_| WindowsInspectionFailure::Missing)?;
        let mut dos = [0_u8; 64];
        file.read_exact(&mut dos)
            .map_err(|_| WindowsInspectionFailure::UnsafeFileShape)?;
        if &dos[..2] != b"MZ" {
            return Err(WindowsInspectionFailure::UnsafeFileShape);
        }
        let pe_offset = u32::from_le_bytes(dos[0x3c..0x40].try_into().unwrap()) as u64;
        if pe_offset > 16 * 1024 * 1024 {
            return Err(WindowsInspectionFailure::UnsafeFileShape);
        }
        file.seek(SeekFrom::Start(pe_offset))
            .map_err(|_| WindowsInspectionFailure::UnsafeFileShape)?;
        let mut header = [0_u8; 6];
        file.read_exact(&mut header)
            .map_err(|_| WindowsInspectionFailure::UnsafeFileShape)?;
        if &header[..4] != b"PE\0\0" {
            return Err(WindowsInspectionFailure::UnsafeFileShape);
        }
        Ok(u16::from_le_bytes([header[4], header[5]]))
    }

    fn trust_flags(
        configuration: bool,
    ) -> windows::Win32::Security::WinTrust::WINTRUST_DATA_PROVIDER_FLAGS {
        use windows::Win32::Security::WinTrust::{
            WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_LIFETIME_SIGNING_FLAG,
        };
        if configuration {
            WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT
                | WTD_CACHE_ONLY_URL_RETRIEVAL
                | WTD_LIFETIME_SIGNING_FLAG
        } else {
            WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT
        }
    }

    fn verify_authenticode(
        wide_path: &[u16],
        expected_certificate: Option<&str>,
        configuration_signers: Option<&[&str]>,
    ) -> bool {
        let mut file = WINTRUST_FILE_INFO {
            cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR(wide_path.as_ptr()),
            hFile: HANDLE::default(),
            pgKnownSubject: ptr::null_mut(),
        };
        let mut data = WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            pPolicyCallbackData: ptr::null_mut(),
            pSIPClientData: ptr::null_mut(),
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
            dwStateAction: WTD_STATEACTION_VERIFY,
            hWVTStateData: HANDLE::default(),
            pwszURLReference: PWSTR::null(),
            dwProvFlags: trust_flags(configuration_signers.is_some()),
            dwUIContext: WTD_UICONTEXT_EXECUTE,
            pSignatureSettings: ptr::null_mut(),
        };
        let mut action: GUID = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let status = unsafe {
            WinVerifyTrust(
                HWND::default(),
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast::<c_void>(),
            )
        };
        let trusted = status == 0
            && match (expected_certificate, configuration_signers) {
                (None, None) => true,
                (expected, signers) => trusted_leaf_hash(data.hWVTStateData, signers)
                    .is_some_and(|hash| expected.is_none_or(|value| hash == value)),
            };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        let _ = unsafe {
            WinVerifyTrust(
                HWND::default(),
                &mut action,
                (&mut data as *mut WINTRUST_DATA).cast::<c_void>(),
            )
        };
        trusted
    }

    fn trusted_leaf_hash(state: HANDLE, configuration_signers: Option<&[&str]>) -> Option<String> {
        use windows::Win32::Security::WinTrust::{
            WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
            WTHelperProvDataFromStateData,
        };
        // WinTrust owns this chain until WTD_STATEACTION_CLOSE.
        unsafe {
            let provider = WTHelperProvDataFromStateData(state).as_mut()?;
            let signer = WTHelperGetProvSignerFromChain(provider, 0, false, 0).as_mut()?;
            let leaf = WTHelperGetProvCertFromChain(signer, 0).as_ref()?;
            let context = leaf.pCert.as_ref()?;
            if let Some(signers) = configuration_signers {
                if !currently_valid(context)
                    || !signers.contains(&certificate_simple_name(context).ok()?.as_str())
                {
                    return None;
                }
            }
            certificate_hash(context)
        }
    }

    fn currently_valid(context: &CERT_CONTEXT) -> bool {
        use windows::Win32::Security::Cryptography::CertVerifyTimeValidity;
        !context.pCertInfo.is_null()
            && unsafe { CertVerifyTimeValidity(None, context.pCertInfo) } == 0
    }

    fn certificate_hash(context: &CERT_CONTEXT) -> Option<String> {
        use sha2::{Digest, Sha256};
        if context.pbCertEncoded.is_null() || context.cbCertEncoded == 0 {
            return None;
        }
        let der = unsafe {
            std::slice::from_raw_parts(context.pbCertEncoded, context.cbCertEncoded as usize)
        };
        Some(format!("{:x}", Sha256::digest(der)))
    }

    pub(super) fn verify_pinned_signer(
        path: &Path,
        publisher: &str,
        certificate_sha256: &str,
    ) -> Result<(), WindowsInspectionFailure> {
        let wide = wide_path(path)?;
        if !verify_authenticode(&wide, Some(certificate_sha256), None) {
            return Err(WindowsInspectionFailure::SignatureInvalid);
        }
        let signer = embedded_signer(&wide)?;
        let context =
            unsafe { signer.0.as_ref() }.ok_or(WindowsInspectionFailure::SignatureInvalid)?;
        if certificate_simple_name(signer.0)? != publisher
            || certificate_hash(context).as_deref() != Some(certificate_sha256)
        {
            return Err(WindowsInspectionFailure::SignerMismatch);
        }
        Ok(())
    }

    fn embedded_signer(wide_path: &[u16]) -> Result<OwnedCertContext, WindowsInspectionFailure> {
        let mut raw_store = HCERTSTORE::default();
        let mut raw_message = ptr::null_mut();
        unsafe {
            CryptQueryObject(
                CERT_QUERY_OBJECT_FILE,
                wide_path.as_ptr().cast(),
                CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
                CERT_QUERY_FORMAT_FLAG_BINARY,
                0,
                None,
                None,
                None,
                Some(&mut raw_store),
                Some(&mut raw_message),
                None,
            )
        }
        .map_err(|_| WindowsInspectionFailure::SignatureInvalid)?;
        let store = OwnedCertStore(raw_store);
        let message = OwnedCryptMessage(raw_message);
        if store.0.is_invalid() || message.0.is_null() {
            return Err(WindowsInspectionFailure::SignatureInvalid);
        }

        let mut signer_count = 0_u32;
        let mut signer_count_bytes = size_of::<u32>() as u32;
        unsafe {
            CryptMsgGetParam(
                message.0,
                CMSG_SIGNER_COUNT_PARAM,
                0,
                Some((&mut signer_count as *mut u32).cast()),
                &mut signer_count_bytes,
            )
        }
        .map_err(|_| WindowsInspectionFailure::SignatureInvalid)?;
        if signer_count != 1 || signer_count_bytes != size_of::<u32>() as u32 {
            return Err(WindowsInspectionFailure::SignatureInvalid);
        }

        let stores = [store.0];
        let mut raw_signer = ptr::null_mut::<CERT_CONTEXT>();
        unsafe {
            CryptMsgGetAndVerifySigner(message.0, Some(&stores), 0, Some(&mut raw_signer), None)
        }
        .map_err(|_| WindowsInspectionFailure::SignatureInvalid)?;
        let signer = OwnedCertContext(raw_signer);
        if signer.0.is_null() {
            return Err(WindowsInspectionFailure::SignatureInvalid);
        }
        Ok(signer)
    }

    fn certificate_simple_name(
        context: *const CERT_CONTEXT,
    ) -> Result<String, WindowsInspectionFailure> {
        let required =
            unsafe { CertGetNameStringW(context, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, None) };
        if required <= 1 || required > 2048 {
            return Err(WindowsInspectionFailure::SignatureInvalid);
        }
        let mut buffer = vec![0_u16; required as usize];
        let written = unsafe {
            CertGetNameStringW(
                context,
                CERT_NAME_SIMPLE_DISPLAY_TYPE,
                0,
                None,
                Some(&mut buffer),
            )
        };
        if written <= 1 || written != required {
            return Err(WindowsInspectionFailure::SignatureInvalid);
        }
        let value = String::from_utf16(&buffer[..written as usize - 1])
            .map_err(|_| WindowsInspectionFailure::SignatureInvalid)?;
        bounded_registry_string(value).ok_or(WindowsInspectionFailure::SignatureInvalid)
    }

    struct OwnedCertStore(HCERTSTORE);

    impl Drop for OwnedCertStore {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                let _ = unsafe { CertCloseStore(Some(self.0), 0) };
            }
        }
    }

    struct OwnedCryptMessage(*mut c_void);

    impl Drop for OwnedCryptMessage {
        fn drop(&mut self) {
            if !self.0.is_null() {
                let _ = unsafe { CryptMsgClose(Some(self.0)) };
            }
        }
    }

    struct OwnedCertContext(*mut CERT_CONTEXT);

    impl Drop for OwnedCertContext {
        fn drop(&mut self) {
            if !self.0.is_null() {
                let _ = unsafe { CertFreeCertificateContext(Some(self.0)) };
            }
        }
    }

    fn wide_path(path: &Path) -> Result<Vec<u16>, WindowsInspectionFailure> {
        if !path.is_absolute() || path.as_os_str().is_empty() {
            return Err(WindowsInspectionFailure::UnsafeFileShape);
        }
        let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
        if wide.len() > 32 * 1024 || wide.contains(&0) {
            return Err(WindowsInspectionFailure::UnsafeFileShape);
        }
        wide.push(0);
        Ok(wide)
    }

    #[test]
    fn configuration_windows_trust_uses_only_cached_revocation_without_relaxing_policy() {
        use windows::Win32::Security::WinTrust::{
            WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_LIFETIME_SIGNING_FLAG,
        };
        assert_eq!(trust_flags(false), WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT);
        let offline = trust_flags(true);
        for flag in [
            WTD_CACHE_ONLY_URL_RETRIEVAL,
            WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
            WTD_LIFETIME_SIGNING_FLAG,
        ] {
            assert_eq!(offline.0 & flag.0, flag.0);
        }
    }

    #[test]
    fn configuration_windows_rejects_unsigned_files_and_expired_leaf_certificates() {
        use windows::Win32::Security::Cryptography::CERT_INFO;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("WorkBuddy.exe");
        std::fs::write(&path, b"MZ").unwrap();
        assert!(!verify_authenticode(
            &wide_path(&path).unwrap(),
            None,
            Some(&["test"])
        ));
        assert!(!currently_valid(&CERT_CONTEXT::default()));
        let mut expired = CERT_INFO::default();
        assert!(!currently_valid(&CERT_CONTEXT {
            pCertInfo: &mut expired,
            ..Default::default()
        }));
    }

    #[test]
    fn configuration_windows_rejects_remote_or_ambiguous_path_before_opening() {
        for untrusted in [
            r"\\example.invalid\share\WorkBuddy.exe",
            r"\\?\UNC\example.invalid\share\WorkBuddy.exe",
            r"\\.\C:\WorkBuddy.exe",
            r"C:\Programs\..\app.exe",
            r"C:\Programs\app.exe:alias.exe",
        ] {
            assert!(executable_path_for(untrusted.into(), true).is_none());
        }
    }

    fn wide_string(value: &str) -> Vec<u16> {
        OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }
}

#[cfg(test)]
mod tests {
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
}
