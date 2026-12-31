//! Closed desktop source resolve + macOS DMG install. Windows EXE is not
//! installed through a generic elevated ShellExecute.

use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

#[cfg(target_os = "windows")]
use super::fetch::{artifact_download_hosts, fetch_artifact_to_job};
use super::fetch::{fetch_metadata_bytes, fetch_redirect_location};
use super::lifecycle_policy::{lifecycle_policy, ManagedDesktopSourceId};
#[cfg(target_os = "windows")]
use super::sources::PackageFormat;
use super::sources::{
    bounded_version, current_host_target, parse_qoderwork_latest, parse_traework_latest,
    parse_workbuddy_update, qoderwork_latest_yml_url, resolve_opencode_desktop_latest,
    resolve_opencode_windows_arm64_from_x64_redirect, workbuddy_update_url, AgentArch,
    AgentPlatform, ResolvedDesktopSource, SourceResolveError, OPENCODE_DOWNLOAD_HOSTS,
    OPENCODE_WINDOWS_X64_NSIS, QODERWORK_METADATA_HOSTS, TRAEWORK_METADATA_ENDPOINTS,
    TRAEWORK_METADATA_HOSTS, WORKBUDDY_METADATA_HOSTS,
};
use super::types::{
    AgentReasonCode, AgentSurface, InstallationEvidenceCode, InstallationOwner,
    InstallationPackageKind, InstallationScope,
};
#[cfg(target_os = "windows")]
use crate::codex_desktop::cancellation::Cancellation;
#[cfg(target_os = "windows")]
use crate::codex_desktop::{
    download::{DownloadProgressSink, DownloadedArtifact},
    temp::JobTempDir,
    verify::ArtifactKind,
};
use crate::config::get_home_dir;
use crate::services::external_agents::AgentCatalogId;

const MAX_TRAE_PRODUCT_JSON_BYTES: usize = 256 * 1024;
const MAX_WINDOWS_IDENTITY_WINDOW: usize = 512 * 1024;
const MAX_WINDOWS_IDENTITY_FILE: u64 = 512 * 1024 * 1024;
/// Official WorkBuddy macOS identity from the signed 5.5.3 package.
const WORKBUDDY_MACOS_BUNDLE_ID: &str = "com.tencent.workbuddy.mac";

pub(super) struct DesktopProduct {
    pub(super) agent_id: AgentCatalogId,
    pub(super) macos_bundle_id: &'static str,
    pub(super) windows_product_names: &'static [&'static str],
    pub(super) windows_relative_exes: &'static [&'static str],
}

const DESKTOP_PRODUCTS: &[DesktopProduct] = &[
    DesktopProduct {
        agent_id: AgentCatalogId::WorkBuddy,
        macos_bundle_id: WORKBUDDY_MACOS_BUNDLE_ID,
        windows_product_names: &["WorkBuddy"],
        windows_relative_exes: &["WorkBuddy/WorkBuddy.exe"],
    },
    DesktopProduct {
        agent_id: AgentCatalogId::QoderWork,
        macos_bundle_id: "com.qoder.work.cn",
        windows_product_names: &["QoderWork CN", "QoderWorkCN"],
        windows_relative_exes: &[
            "QoderWork CN/QoderWork CN.exe",
            "QoderWorkCN/QoderWorkCN.exe",
        ],
    },
    DesktopProduct {
        agent_id: AgentCatalogId::TraeWork,
        macos_bundle_id: "cn.trae.solo.app",
        windows_product_names: &["TRAE SOLO CN", "Trae Work CN", "TraeWork CN", "TraeWork_CN"],
        windows_relative_exes: &[
            "TRAE SOLO CN/TRAE SOLO CN.exe",
            "Trae Work CN/Trae Work CN.exe",
            "TraeWork_CN/TraeWork_CN.exe",
        ],
    },
    DesktopProduct {
        agent_id: AgentCatalogId::OpenCode,
        macos_bundle_id: "ai.opencode.desktop",
        // Frozen from the official windows-x64-nsis installer and the
        // installed current-user target after WinVerifyTrust Valid. The v2
        // installer (package `@opencode/desktop`, 2.0.19 inspected offline on
        // 2026-09-30, not yet verified on a Windows host) derives its
        // per-user directory `@opencodedesktop`; the 1.x directory stays for
        // existing installs.
        windows_product_names: &["OpenCode"],
        windows_relative_exes: &[
            "@opencodedesktop/OpenCode.exe",
            "@opencode-aidesktop/OpenCode.exe",
            "OpenCode/OpenCode.exe",
        ],
    },
    DesktopProduct {
        agent_id: AgentCatalogId::ClaudeCode,
        macos_bundle_id: "com.anthropic.claudefordesktop",
        windows_product_names: &[],
        windows_relative_exes: &[],
    },
];

pub(super) fn desktop_product(agent_id: AgentCatalogId) -> Option<&'static DesktopProduct> {
    DESKTOP_PRODUCTS
        .iter()
        .find(|product| product.agent_id == agent_id)
}

/// Windows EXE install is admitted only after closed ProductName identity exists.
/// Source resolution can succeed without this; inventory stays fail-closed.
pub(super) fn windows_exe_install_admitted(agent_id: AgentCatalogId) -> bool {
    desktop_product(agent_id).is_some_and(|product| !product.windows_product_names.is_empty())
}

/// Platform evidence stays on the struct for install verification; this AND
/// is the inventory-facing update eligibility for a discovered desktop app.
/// Windows discovery keeps the raw evidence `true` and applies the same AND
/// at inventory projection so post-install readback still sees a trusted EXE.
pub(super) fn discovered_update_eligible(
    agent_id: AgentCatalogId,
    evidence_eligible: bool,
) -> bool {
    evidence_eligible
        && lifecycle_policy(agent_id, AgentSurface::Desktop).is_ok_and(|policy| policy.update)
}

#[cfg(target_os = "macos")]
pub(super) fn macos_bundle_id_for(agent_id: AgentCatalogId) -> Option<&'static str> {
    desktop_product(agent_id).map(|product| product.macos_bundle_id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DesktopInstallationEvidence {
    pub stable_key: String,
    pub path: PathBuf,
    pub scope: InstallationScope,
    pub package_kind: InstallationPackageKind,
    pub local_version: Option<String>,
    pub owner: InstallationOwner,
    pub launch_eligible: bool,
    pub update_eligible: bool,
    pub reason_codes: Vec<AgentReasonCode>,
    pub evidence_codes: Vec<InstallationEvidenceCode>,
}

pub(super) struct DesktopInstallationDiscovery {
    pub(super) installations: Vec<DesktopInstallationEvidence>,
    pub(super) complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DesktopInstallationBaseline {
    installations: Vec<BaselineInstallation>,
    complete: bool,
}

impl DesktopInstallationBaseline {
    #[cfg(target_os = "windows")]
    pub(super) const fn complete(&self) -> bool {
        self.complete
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BaselineInstallation {
    path: PathBuf,
    scope: InstallationScope,
    stable_key: String,
    local_version: Option<String>,
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WindowsDeploymentExpectation {
    Existing {
        path: PathBuf,
        scope: InstallationScope,
    },
    FreshCurrentUser,
    FreshVendorChoice,
}

pub async fn resolve_desktop_source(
    agent_id: AgentCatalogId,
) -> Result<ResolvedDesktopSource, SourceResolveError> {
    let (platform, arch) = current_host_target().ok_or(SourceResolveError::PlatformUnsupported)?;
    let policy = lifecycle_policy(agent_id, AgentSurface::Desktop)
        .map_err(|_| SourceResolveError::PlatformUnsupported)?;
    match policy.managed_desktop_source {
        Some(ManagedDesktopSourceId::QoderWork) => resolve_qoderwork(platform, arch).await,
        Some(ManagedDesktopSourceId::TraeWork) => resolve_traework(platform, arch).await,
        Some(ManagedDesktopSourceId::WorkBuddy) => resolve_workbuddy(platform, arch).await,
        Some(ManagedDesktopSourceId::OpenCodeDesktop) => resolve_opencode(platform, arch).await,
        Some(ManagedDesktopSourceId::CodexDesktopDedicated)
        | Some(ManagedDesktopSourceId::GrokCliTooling)
        | Some(ManagedDesktopSourceId::ClaudeCliTooling)
        | None => Err(SourceResolveError::PlatformUnsupported),
    }
}

async fn resolve_qoderwork(
    platform: AgentPlatform,
    arch: AgentArch,
) -> Result<ResolvedDesktopSource, SourceResolveError> {
    let url = qoderwork_latest_yml_url(platform, arch)?;
    let body = fetch_metadata_bytes(url, QODERWORK_METADATA_HOSTS).await?;
    parse_qoderwork_latest(&body, platform, arch)
}

async fn resolve_traework(
    platform: AgentPlatform,
    arch: AgentArch,
) -> Result<ResolvedDesktopSource, SourceResolveError> {
    let mut last = SourceResolveError::SchemaInvalid;
    for endpoint in TRAEWORK_METADATA_ENDPOINTS {
        let url = url::Url::parse(endpoint).map_err(|_| SourceResolveError::SchemaInvalid)?;
        match fetch_metadata_bytes(url, TRAEWORK_METADATA_HOSTS).await {
            Ok(body) => return parse_traework_latest(&body, platform, arch),
            Err(error) => last = error,
        }
    }
    Err(last)
}

async fn resolve_opencode(
    platform: AgentPlatform,
    arch: AgentArch,
) -> Result<ResolvedDesktopSource, SourceResolveError> {
    if (platform, arch) != (AgentPlatform::Windows, AgentArch::Aarch64) {
        return resolve_opencode_desktop_latest(platform, arch).await;
    }
    let alias = url::Url::parse(OPENCODE_WINDOWS_X64_NSIS)
        .map_err(|_| SourceResolveError::SchemaInvalid)?;
    let location = fetch_redirect_location(alias, OPENCODE_DOWNLOAD_HOSTS).await?;
    resolve_opencode_windows_arm64_from_x64_redirect(&location)
}

async fn resolve_workbuddy(
    platform: AgentPlatform,
    arch: AgentArch,
) -> Result<ResolvedDesktopSource, SourceResolveError> {
    let url = workbuddy_update_url(platform, arch)?;
    let body = fetch_metadata_bytes(url, WORKBUDDY_METADATA_HOSTS).await?;
    parse_workbuddy_update(&body, platform, arch)
}

pub fn source_reason(error: SourceResolveError) -> AgentReasonCode {
    match error {
        SourceResolveError::PlatformUnsupported => AgentReasonCode::PlatformUnsupported,
        SourceResolveError::Cancelled => AgentReasonCode::Cancelled,
        _ => AgentReasonCode::SourceNotVerified,
    }
}

pub(super) fn readiness_source_codes(error: SourceResolveError) -> Vec<AgentReasonCode> {
    let mut codes = vec![source_reason(error)];
    if !matches!(
        error,
        SourceResolveError::PlatformUnsupported | SourceResolveError::Cancelled
    ) {
        codes.push(AgentReasonCode::OfficialPageOnly);
    }
    codes
}

#[cfg(target_os = "windows")]
pub async fn download_windows_exe_to_job(
    source: &ResolvedDesktopSource,
    job_directory: &JobTempDir,
    cancellation: &dyn Cancellation,
    progress: &dyn DownloadProgressSink,
) -> Result<DownloadedArtifact, AgentReasonCode> {
    if source.platform != AgentPlatform::Windows || source.format != PackageFormat::Exe {
        return Err(AgentReasonCode::PlatformUnsupported);
    }
    if !windows_exe_install_admitted(source.product) {
        return Err(AgentReasonCode::PlatformUnsupported);
    }
    let hosts = artifact_download_hosts(source.product)?;
    fetch_artifact_to_job(
        source.download_url.clone(),
        hosts,
        job_directory,
        ArtifactKind::Exe,
        cancellation,
        progress,
        source.product,
    )
    .await
}

#[cfg(target_os = "windows")]
pub fn verify_windows_exe_source(
    source: &ResolvedDesktopSource,
    artifact: &DownloadedArtifact,
) -> Result<(), AgentReasonCode> {
    let product = desktop_product(source.product).ok_or(AgentReasonCode::SourceNotVerified)?;
    artifact
        .revalidate()
        .map_err(|_| AgentReasonCode::SourceNotVerified)?;
    super::windows::verify_windows_installer(product, artifact.path(), source.architecture)?;
    artifact
        .revalidate()
        .map_err(|_| AgentReasonCode::SourceNotVerified)
}

pub(super) fn user_applications_dir() -> Result<PathBuf, AgentReasonCode> {
    Ok(get_home_dir().join("Applications"))
}

#[cfg(target_os = "macos")]
pub(super) fn user_applications_writable() -> bool {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let applications = match user_applications_dir() {
        Ok(path) => path,
        Err(_) => return false,
    };
    let probe = if applications.exists() {
        applications
    } else {
        match applications.parent() {
            Some(parent) => parent.to_path_buf(),
            None => return false,
        }
    };
    let Ok(path) = CString::new(probe.as_os_str().as_bytes()) else {
        return false;
    };
    // Read-only capability projection: do not create probe files while the UI
    // merely asks for an inventory snapshot.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

fn isolation_home_override() -> Option<PathBuf> {
    let home = std::env::var("FYAGENT_TEST_HOME").ok()?;
    let trimmed = home.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

#[allow(dead_code)]
pub(super) fn macos_application_roots() -> Vec<PathBuf> {
    let home_apps = user_applications_dir().unwrap_or_else(|_| PathBuf::from("/Applications"));
    if isolation_home_override().is_some() {
        vec![home_apps]
    } else {
        vec![home_apps, PathBuf::from("/Applications")]
    }
}

#[allow(dead_code)]
fn windows_program_roots() -> Vec<PathBuf> {
    if let Some(home) = isolation_home_override() {
        return vec![
            home.join("AppData").join("Local").join("Programs"),
            home.join("Program Files"),
            home.join("Program Files (x86)"),
        ];
    }
    production_windows_program_roots()
}

#[cfg(target_os = "windows")]
fn production_windows_program_roots() -> Vec<PathBuf> {
    let mut roots = vec![crate::windows_runtime::user_local_app_data_dir().join("Programs")];
    roots.extend(crate::windows_runtime::machine_program_files_directories());
    roots
}

#[cfg(target_os = "macos")]
fn production_windows_program_roots() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod non_product_host {
    use super::*;

    pub(super) fn launch_on_host(_product: &DesktopProduct) -> Result<(), AgentReasonCode> {
        Err(AgentReasonCode::PlatformUnsupported)
    }

    pub(super) fn production_windows_program_roots() -> Vec<PathBuf> {
        Vec::new()
    }

    pub(super) fn launch_macos_bundle(_path: &Path) -> Result<(), AgentReasonCode> {
        Err(AgentReasonCode::PlatformUnsupported)
    }

    pub(super) fn launch_windows_exe(_path: &Path) -> Result<(), AgentReasonCode> {
        Err(AgentReasonCode::PlatformUnsupported)
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
use non_product_host::{
    launch_macos_bundle, launch_on_host, launch_windows_exe, production_windows_program_roots,
};

pub(super) fn discover_desktop_installations(
    agent_id: AgentCatalogId,
) -> Vec<DesktopInstallationEvidence> {
    discover_desktop_installation_inventory(agent_id).installations
}

pub(super) fn discover_desktop_installation_inventory(
    agent_id: AgentCatalogId,
) -> DesktopInstallationDiscovery {
    let Some(product) = desktop_product(agent_id) else {
        return DesktopInstallationDiscovery {
            installations: Vec::new(),
            complete: true,
        };
    };
    discover_desktop_installation_inventory_on_host(product)
}

pub(super) fn capture_desktop_installation_baseline(
    agent_id: AgentCatalogId,
) -> DesktopInstallationBaseline {
    let discovery = discover_desktop_installation_inventory(agent_id);
    DesktopInstallationBaseline {
        installations: discovery
            .installations
            .into_iter()
            .map(|candidate| BaselineInstallation {
                path: fs::canonicalize(&candidate.path).unwrap_or(candidate.path),
                scope: candidate.scope,
                stable_key: candidate.stable_key,
                local_version: candidate.local_version,
            })
            .collect(),
        complete: discovery.complete,
    }
}

#[cfg(target_os = "macos")]
pub(super) fn verify_desktop_deployment(
    agent_id: AgentCatalogId,
    baseline: &DesktopInstallationBaseline,
    target_path: &Path,
    expected_scope: InstallationScope,
    expected_local_version: &str,
) -> Result<(), AgentReasonCode> {
    verify_desktop_deployment_candidates(
        baseline,
        discover_desktop_installations(agent_id),
        target_path,
        expected_scope,
        expected_local_version,
    )
}

#[cfg(any(target_os = "macos", test))]
fn verify_desktop_deployment_candidates(
    baseline: &DesktopInstallationBaseline,
    after: Vec<DesktopInstallationEvidence>,
    target_path: &Path,
    expected_scope: InstallationScope,
    expected_local_version: &str,
) -> Result<(), AgentReasonCode> {
    let target = fs::canonicalize(target_path)
        .map_err(|_| AgentReasonCode::InstallationVerificationFailed)?;
    let selected = after
        .iter()
        .find(|candidate| {
            candidate.scope == expected_scope
                && candidate.package_kind == InstallationPackageKind::AppBundle
                && fs::canonicalize(&candidate.path)
                    .map(|path| path == target)
                    .unwrap_or(false)
        })
        .ok_or(AgentReasonCode::InstallationVerificationFailed)?;
    if selected.local_version.as_deref() != Some(expected_local_version) {
        return Err(AgentReasonCode::InstallationVerificationFailed);
    }
    for candidate in after {
        let canonical = fs::canonicalize(&candidate.path)
            .map_err(|_| AgentReasonCode::InstallationVerificationFailed)?;
        let existed_before = baseline
            .installations
            .iter()
            .any(|item| item.path == canonical && item.scope == candidate.scope);
        if canonical != target && !existed_before {
            return Err(AgentReasonCode::InstallationVerificationFailed);
        }
    }
    Ok(())
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn verify_windows_deployment_candidates(
    baseline: &DesktopInstallationBaseline,
    after: Vec<DesktopInstallationEvidence>,
    expectation: &WindowsDeploymentExpectation,
    expected_local_version: Option<&str>,
) -> Result<(), AgentReasonCode> {
    if !baseline.complete {
        return Err(AgentReasonCode::NativeProjectionUnavailable);
    }
    let actionable = after
        .iter()
        .filter(|candidate| {
            candidate.package_kind == InstallationPackageKind::Exe
                && candidate.launch_eligible
                && candidate.update_eligible
        })
        .collect::<Vec<_>>();
    let selected = match expectation {
        WindowsDeploymentExpectation::Existing { path, scope } => {
            let target = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            let selected = actionable
                .iter()
                .copied()
                .find(|candidate| {
                    candidate.scope == *scope
                        && fs::canonicalize(&candidate.path)
                            .unwrap_or_else(|_| candidate.path.clone())
                            == target
                })
                .ok_or(AgentReasonCode::InstallationVerificationFailed)?;
            let before = baseline
                .installations
                .iter()
                .find(|item| item.path == target && item.scope == *scope)
                .ok_or(AgentReasonCode::InstallationVerificationFailed)?;
            if before.stable_key == selected.stable_key
                && before.local_version == selected.local_version
            {
                return Err(AgentReasonCode::InstallationVerificationFailed);
            }
            selected
        }
        WindowsDeploymentExpectation::FreshCurrentUser => {
            let new = actionable
                .iter()
                .copied()
                .filter(|candidate| {
                    candidate.scope == InstallationScope::CurrentUser
                        && !baseline_contains_candidate(baseline, candidate)
                })
                .collect::<Vec<_>>();
            match new.as_slice() {
                [candidate] => *candidate,
                _ => return Err(AgentReasonCode::InstallationVerificationFailed),
            }
        }
        WindowsDeploymentExpectation::FreshVendorChoice => {
            let new = actionable
                .iter()
                .copied()
                .filter(|candidate| !baseline_contains_candidate(baseline, candidate))
                .collect::<Vec<_>>();
            match new.as_slice() {
                [candidate] => *candidate,
                _ => return Err(AgentReasonCode::InstallationVerificationFailed),
            }
        }
    };

    if let Some(expected) = expected_local_version {
        let actual = selected
            .local_version
            .as_deref()
            .ok_or(AgentReasonCode::InstallationVerificationFailed)?;
        if !super::desktop_versions_equivalent(actual, expected) {
            return Err(AgentReasonCode::InstallationVerificationFailed);
        }
    }
    for candidate in actionable {
        if candidate.path != selected.path && !baseline_contains_candidate(baseline, candidate) {
            return Err(AgentReasonCode::InstallationVerificationFailed);
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
#[allow(dead_code)]
pub(super) fn verify_windows_deployment(
    agent_id: AgentCatalogId,
    baseline: &DesktopInstallationBaseline,
    expectation: &WindowsDeploymentExpectation,
    expected_local_version: Option<&str>,
) -> Result<(), AgentReasonCode> {
    let discovery = discover_desktop_installation_inventory(agent_id);
    if !discovery.complete {
        return Err(AgentReasonCode::NativeProjectionUnavailable);
    }
    verify_windows_deployment_candidates(
        baseline,
        discovery.installations,
        expectation,
        expected_local_version,
    )
}

#[cfg(any(target_os = "windows", test))]
fn baseline_contains_candidate(
    baseline: &DesktopInstallationBaseline,
    candidate: &DesktopInstallationEvidence,
) -> bool {
    let canonical = fs::canonicalize(&candidate.path).unwrap_or_else(|_| candidate.path.clone());
    baseline
        .installations
        .iter()
        .any(|item| item.path == canonical && item.scope == candidate.scope)
}

#[cfg(target_os = "macos")]
fn discover_desktop_installation_inventory_on_host(
    product: &DesktopProduct,
) -> DesktopInstallationDiscovery {
    DesktopInstallationDiscovery {
        installations: discover_macos_installations(product, &macos_application_roots()),
        complete: true,
    }
}

#[cfg(target_os = "windows")]
fn discover_desktop_installation_inventory_on_host(
    product: &DesktopProduct,
) -> DesktopInstallationDiscovery {
    let discovery = super::windows::discover_windows_inventory(product, &windows_program_roots());
    DesktopInstallationDiscovery {
        installations: discovery.installations,
        complete: discovery.complete,
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn discover_desktop_installation_inventory_on_host(
    _product: &DesktopProduct,
) -> DesktopInstallationDiscovery {
    DesktopInstallationDiscovery {
        installations: Vec::new(),
        complete: true,
    }
}

#[allow(dead_code)]
fn is_regular_app_bundle(path: &Path) -> bool {
    if path.extension().and_then(|ext| ext.to_str()) != Some("app") {
        return false;
    }
    fs::symlink_metadata(path)
        .map(|meta| !meta.file_type().is_symlink() && meta.is_dir())
        .unwrap_or(false)
}

#[allow(dead_code)]
fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| !meta.file_type().is_symlink() && meta.is_file())
        .unwrap_or(false)
}

#[allow(dead_code)]
fn discover_macos_installations(
    product: &DesktopProduct,
    roots: &[PathBuf],
) -> Vec<DesktopInstallationEvidence> {
    let user_root = user_applications_dir().ok();
    let mut found = Vec::new();
    for root in roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_regular_app_bundle(&path)
                || read_bundle_id(&path).as_deref() != Some(product.macos_bundle_id)
                || !path.starts_with(root)
            {
                continue;
            }
            let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            let scope = if user_root.as_ref().is_some_and(|value| root == value) {
                InstallationScope::CurrentUser
            } else if root == Path::new("/Applications") {
                InstallationScope::AllUsers
            } else {
                InstallationScope::Custom
            };
            found.push(DesktopInstallationEvidence {
                stable_key: format!("{}:{}", product.macos_bundle_id, canonical.display()),
                path,
                scope,
                package_kind: InstallationPackageKind::AppBundle,
                local_version: read_macos_local_version(product, &canonical),
                owner: InstallationOwner::VendorInstaller,
                launch_eligible: true,
                update_eligible: discovered_update_eligible(product.agent_id, true),
                reason_codes: Vec::new(),
                evidence_codes: vec![InstallationEvidenceCode::BundleIdentity],
            });
        }
    }
    found
}

#[allow(dead_code)]
pub(super) fn discover_windows_known_path_installations(
    product: &DesktopProduct,
    roots: &[PathBuf],
) -> Vec<DesktopInstallationEvidence> {
    let mut found = Vec::new();
    for (root_index, root) in roots.iter().enumerate() {
        for relative in product.windows_relative_exes {
            let path = root.join(Path::new(relative));
            if !is_regular_file(&path) || !path.starts_with(root) {
                continue;
            }
            let Some(identity) = read_windows_exe_identity(&path) else {
                continue;
            };
            if !product
                .windows_product_names
                .iter()
                .any(|name| identity.product_name == *name)
            {
                continue;
            }
            let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            found.push(DesktopInstallationEvidence {
                stable_key: format!("{}:{}", identity.product_name, canonical.display()),
                path: path.clone(),
                scope: if root_index == 0 {
                    InstallationScope::CurrentUser
                } else {
                    InstallationScope::AllUsers
                },
                package_kind: InstallationPackageKind::Exe,
                local_version: read_windows_local_version(product, &path, identity.product_version),
                owner: InstallationOwner::VendorInstaller,
                launch_eligible: true,
                update_eligible: true,
                reason_codes: Vec::new(),
                evidence_codes: vec![
                    InstallationEvidenceCode::KnownPath,
                    InstallationEvidenceCode::FileIdentity,
                ],
            });
        }
    }
    found
}

struct WindowsExeIdentity {
    product_name: String,
    product_version: Option<String>,
}

#[allow(dead_code)]
fn read_windows_exe_identity(path: &Path) -> Option<WindowsExeIdentity> {
    let bytes = read_windows_identity_window(path)?;
    let product_name = utf16le_value_after_key(&bytes, "ProductName")
        .or_else(|| utf16le_value_after_key(&bytes, "FileDescription"))?;
    let product_version = utf16le_value_after_key(&bytes, "ProductVersion")
        .or_else(|| utf16le_value_after_key(&bytes, "FileVersion"));
    Some(WindowsExeIdentity {
        product_name,
        product_version,
    })
}

#[allow(dead_code)]
fn read_windows_identity_window(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() == 0 || meta.len() > MAX_WINDOWS_IDENTITY_FILE {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let len = meta.len() as usize;
    if len <= MAX_WINDOWS_IDENTITY_WINDOW * 2 {
        let mut bytes = vec![0_u8; len];
        file.read_exact(&mut bytes).ok()?;
        return Some(bytes);
    }
    let mut bytes = vec![0_u8; MAX_WINDOWS_IDENTITY_WINDOW * 2];
    file.read_exact(&mut bytes[..MAX_WINDOWS_IDENTITY_WINDOW])
        .ok()?;
    file.seek(SeekFrom::End(-(MAX_WINDOWS_IDENTITY_WINDOW as i64)))
        .ok()?;
    file.read_exact(&mut bytes[MAX_WINDOWS_IDENTITY_WINDOW..])
        .ok()?;
    Some(bytes)
}

#[allow(dead_code)]
fn utf16le_value_after_key(bytes: &[u8], key: &str) -> Option<String> {
    let mut needle: Vec<u8> = key.encode_utf16().flat_map(u16::to_le_bytes).collect();
    needle.extend_from_slice(&[0, 0]);
    let mut offset = 0;
    while offset + needle.len() + 2 <= bytes.len() {
        if bytes[offset..].starts_with(&needle) {
            let start = offset + needle.len();
            if let Some(value) = read_utf16le_zstring(&bytes[start..]) {
                return Some(value);
            }
            let aligned = (start + 3) & !3;
            if aligned > start {
                if let Some(value) = read_utf16le_zstring(bytes.get(aligned..)?) {
                    return Some(value);
                }
            }
        }
        offset += 2;
    }
    None
}

#[allow(dead_code)]
fn read_utf16le_zstring(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .take_while(|unit| *unit != 0)
        .take(128)
        .collect();
    if units.is_empty() {
        return None;
    }
    let value = String::from_utf16(&units).ok()?;
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(super) fn launch_desktop_installation(
    agent_id: AgentCatalogId,
    selected_path: &Path,
) -> Result<(), AgentReasonCode> {
    let candidates = discover_desktop_installations(agent_id);
    let selected = candidates
        .into_iter()
        .find(|candidate| candidate.path == selected_path)
        .ok_or(AgentReasonCode::TargetChanged)?;
    match selected.package_kind {
        InstallationPackageKind::AppBundle => launch_macos_bundle(&selected.path),
        InstallationPackageKind::Exe => launch_windows_exe(&selected.path),
        _ => Err(AgentReasonCode::TargetNotExecutable),
    }
}

#[allow(dead_code)]
fn launch_macos_if_present(
    product: &DesktopProduct,
    roots: &[PathBuf],
) -> Result<(), AgentReasonCode> {
    for root in roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_regular_app_bundle(&path) {
                continue;
            }
            if read_bundle_id(&path).as_deref() != Some(product.macos_bundle_id) {
                continue;
            }
            if !path.starts_with(root) {
                return Err(AgentReasonCode::SourceNotVerified);
            }
            return launch_macos_bundle(&path);
        }
    }
    Err(AgentReasonCode::InstalledNotRunnable)
}

#[allow(dead_code)]
fn launch_windows_if_present(
    product: &DesktopProduct,
    roots: &[PathBuf],
) -> Result<(), AgentReasonCode> {
    let candidates = super::windows::discover_windows_installations(product, roots)
        .into_iter()
        .filter(|candidate| candidate.launch_eligible)
        .collect::<Vec<_>>();
    match candidates.as_slice() {
        [candidate] => launch_windows_exe(&candidate.path),
        [] => Err(AgentReasonCode::InstalledNotRunnable),
        _ => Err(AgentReasonCode::TargetSelectionRequired),
    }
}

#[cfg(target_os = "macos")]
fn launch_macos_bundle(path: &Path) -> Result<(), AgentReasonCode> {
    crate::platform::process_launch::launch_trusted_macos_application_as_user(path).map_err(
        |public_code| {
            if public_code == "external_launch_invalid_macos_application" {
                AgentReasonCode::TargetNotExecutable
            } else {
                AgentReasonCode::ApplicationLaunchFailed
            }
        },
    )
}

#[cfg(target_os = "windows")]
fn launch_windows_exe(path: &Path) -> Result<(), AgentReasonCode> {
    crate::platform::process_launch::launch_trusted_windows_exe_as_user(path)
        .map_err(|_| AgentReasonCode::InteractiveUserUnavailable)
}

#[cfg(target_os = "windows")]
fn launch_macos_bundle(_path: &Path) -> Result<(), AgentReasonCode> {
    Err(AgentReasonCode::PlatformUnsupported)
}

#[cfg(target_os = "macos")]
fn launch_windows_exe(_path: &Path) -> Result<(), AgentReasonCode> {
    Err(AgentReasonCode::PlatformUnsupported)
}

#[allow(dead_code)]
fn read_macos_local_version(product: &DesktopProduct, app: &Path) -> Option<String> {
    if product.agent_id == AgentCatalogId::TraeWork {
        if let Some(version) = trae_macos_product_json(app).and_then(read_trae_tron_build_version) {
            return Some(version);
        }
    }
    read_bundle_version(app)
}

#[allow(dead_code)]
fn read_windows_local_version(
    product: &DesktopProduct,
    exe: &Path,
    pe_version: Option<String>,
) -> Option<String> {
    if product.agent_id == AgentCatalogId::TraeWork {
        if let Some(version) = trae_windows_product_json(exe).and_then(read_trae_tron_build_version)
        {
            return Some(version);
        }
    }
    pe_version
}

#[allow(dead_code)]
fn trae_macos_product_json(app: &Path) -> Option<PathBuf> {
    let path = app
        .join("Contents")
        .join("Resources")
        .join("app")
        .join("product.json");
    if path.starts_with(app) && is_regular_file(&path) {
        Some(path)
    } else {
        None
    }
}

#[allow(dead_code)]
fn trae_windows_product_json(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let path = dir.join("resources").join("app").join("product.json");
    if path.starts_with(dir) && is_regular_file(&path) {
        Some(path)
    } else {
        None
    }
}

#[allow(dead_code)]
fn read_trae_tron_build_version(path: PathBuf) -> Option<String> {
    let meta = fs::metadata(&path).ok()?;
    if meta.len() == 0 || meta.len() > MAX_TRAE_PRODUCT_JSON_BYTES as u64 {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let version = value.get("tronBuildVersion")?.as_str()?;
    bounded_version(version).map(str::to_string)
}

struct StructuredBundlePlist {
    bundle_identifier: Option<String>,
    short_version: Option<String>,
    bundle_version: Option<String>,
}

#[allow(dead_code)]
fn read_bundle_id(app: &Path) -> Option<String> {
    bounded_plist_string(read_structured_plist(app)?.bundle_identifier)
}

#[allow(dead_code)]
fn read_bundle_version(app: &Path) -> Option<String> {
    let raw = read_structured_plist(app)?;
    bounded_plist_string(raw.short_version).or_else(|| bounded_plist_string(raw.bundle_version))
}

#[allow(dead_code)]
fn read_structured_plist(app: &Path) -> Option<StructuredBundlePlist> {
    #[cfg(any(target_os = "macos", test))]
    {
        let raw = crate::codex_desktop::platform::macos::bundle::read_structured_bundle_plist(app)?;
        Some(StructuredBundlePlist {
            bundle_identifier: raw.bundle_identifier,
            short_version: raw.short_version,
            bundle_version: raw.bundle_version,
        })
    }
    #[cfg(not(any(target_os = "macos", test)))]
    {
        let _ = app;
        None
    }
}

#[allow(dead_code)]
fn bounded_plist_string(value: Option<String>) -> Option<String> {
    let value = value?;
    if value.is_empty()
        || value.trim() != value
        || value.len() > 128
        || value.chars().any(char::is_control)
    {
        None
    } else {
        Some(value)
    }
}

#[cfg(test)]
mod tests;
