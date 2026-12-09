//! Object-safe boundary for platform-specific installation adapters.
//!
//! This module deliberately contains no Windows, macOS, or command-runner
//! implementation.  Platform adapters receive a release descriptor while
//! preparing local handoff evidence and receive only a prepared package when installing.
//! That prevents a raw downloaded path from reaching an installer entry point.

use std::{
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::future::BoxFuture;

use super::{
    download::DownloadedArtifact,
    error::{InstallerError, InstallerErrorCode},
    types::{
        CpuArchitecture, DesktopPlatform, InstalledApplication, JobProgress, LocalInstallStatus,
        ReleaseDescriptor, UnsupportedReason,
    },
};

// The command/filesystem boundary is target-neutral, so test builds include it
// on every host and can exercise the adapter with fakes. Runtime construction
// remains macOS-only in the platform factory.
#[cfg(any(target_os = "macos", test))]
pub mod macos;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(any(target_os = "windows", test))]
#[path = "platform/windows/helper/transport.rs"]
mod helper_transport;

/// Exact stable package identity for the Windows Codex application.
///
/// This is a product allowlist, not metadata: the release source must never
/// be able to select a different local package identity.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) const WINDOWS_CODEX_STABLE_IDENTITY: &str = "OpenAI.Codex";

/// Exact stable bundle identifier for the macOS Codex application.
///
/// See [`WINDOWS_CODEX_STABLE_IDENTITY`] for why this remains a local
/// allowlist rather than release metadata.
#[cfg(any(target_os = "macos", test))]
pub(crate) const MACOS_CODEX_STABLE_IDENTITY: &str = "com.openai.codex";

/// Reports one normalized platform progress update.  The caller owns mapping
/// the update to the current job snapshot and must not expose raw platform
/// messages through this boundary.
pub trait PlatformProgressReporter: Send + Sync {
    fn report_progress(&self, progress: JobProgress);
}

impl<F> PlatformProgressReporter for F
where
    F: Fn(JobProgress) + Send + Sync,
{
    fn report_progress(&self, progress: JobProgress) {
        self(progress);
    }
}

/// An owned, cloneable progress reporter suitable for platform async work.
pub type PlatformProgressSink = Arc<dyn PlatformProgressReporter>;

/// Opaque, platform-bound runtime evidence. It is deliberately crate-private
/// and non-serializable so IPC callers cannot select a process, bundle, path,
/// AUMID, or package family for a shutdown operation.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum TrustedRuntimeInstance {
    /// The one visible top-level window process for the verified Windows
    /// package family. Renderer/helper processes are deliberately excluded;
    /// more than one top-level window is reported as ambiguous instead of
    /// being collapsed into a process-name-style group.
    #[cfg_attr(
        all(target_os = "macos", not(test)),
        expect(
            dead_code,
            reason = "the Windows adapter constructs this evidence only on Windows"
        )
    )]
    Windows {
        package_family_name: String,
        process_id: u32,
        /// The process creation timestamp prevents a recycled numeric PID from
        /// being mistaken for the runtime that passed the initial identity
        /// check.
        creation_time: u64,
    },
    /// macOS represents an app instance by an NSRunningApplication PID plus
    /// the canonical bundle path verified against the installed bundle.
    #[cfg_attr(
        all(target_os = "windows", not(test)),
        expect(
            dead_code,
            reason = "the macOS adapter constructs this evidence only on macOS"
        )
    )]
    Macos {
        process_id: i32,
        bundle_path: PathBuf,
        reported_bundle_path: PathBuf,
        /// Like the Windows creation timestamp, this distinguishes a newly
        /// launched app that reused a PID from the instance approved for the
        /// current restart operation.
        launch_timestamp_ms: u64,
    },
}

impl fmt::Debug for TrustedRuntimeInstance {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Windows { .. } => formatter
                .debug_struct("TrustedRuntimeInstance::Windows")
                .finish(),
            Self::Macos { .. } => formatter
                .debug_struct("TrustedRuntimeInstance::Macos")
                .finish(),
        }
    }
}

impl TrustedRuntimeInstance {
    /// Produces an internal-only identity key used to deduplicate a close set
    /// and revision a restart plan. This value is never serialized, logged, or
    /// returned across IPC: it can contain process identity evidence.
    pub(crate) fn restart_identity_key(&self) -> String {
        match self {
            Self::Windows {
                package_family_name,
                process_id,
                creation_time,
            } => format!("windows:{package_family_name}:{process_id}:{creation_time}"),
            Self::Macos {
                process_id,
                bundle_path,
                launch_timestamp_ms,
                ..
            } => format!(
                "macos:{}:{process_id}:{launch_timestamp_ms}",
                bundle_path.to_string_lossy()
            ),
        }
    }
}

/// Runtime detection uses only [`TrustedRuntimeInstance`] evidence. A platform
/// may report ambiguity instead of trying to disambiguate with an executable
/// or display-name heuristic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RuntimeInspection {
    NotRunning,
    Running(Vec<TrustedRuntimeInstance>),
    // Exact PFN inspection on Windows reports only running/not-running. macOS
    // and platform-neutral tests retain the explicit ambiguity state.
    #[cfg_attr(all(target_os = "windows", not(test)), allow(dead_code))]
    Ambiguous,
}

/// Trust scope used only to resolve a deterministic restart launch target.
/// It is never serialized to the renderer because scope can reveal an
/// installation arrangement that is irrelevant to the user-facing dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestartInstallationScope {
    // The comparator retains system scope as an explicit ordering input even
    // though current platform adapters report current-user installations.
    // Production macOS builds omit this Windows-only scope; platform-neutral
    // tests retain it to exercise the deterministic ordering contract.
    #[cfg(any(target_os = "windows", test))]
    #[cfg_attr(all(target_os = "windows", not(test)), allow(dead_code))]
    System,
    CurrentUser,
}

impl RestartInstallationScope {
    pub(crate) const fn priority(self) -> u8 {
        match self {
            #[cfg(any(target_os = "windows", test))]
            Self::System => 0,
            Self::CurrentUser => 1,
        }
    }
}

/// A platform-verified installation candidate. `stable_key` is kept private
/// to the backend and derives from an exact platform target (PFN/AUMID or a
/// verified bundle record), never a display name, title, executable name, or
/// path fallback supplied by IPC.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct TrustedInstallationCandidate {
    pub(crate) application: InstalledApplication,
    pub(crate) scope: RestartInstallationScope,
    pub(crate) stable_key: String,
}

impl fmt::Debug for TrustedInstallationCandidate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TrustedInstallationCandidate")
            .field("stable_identity", &self.application.stable_identity)
            .field("scope", &self.scope)
            .field("stable_key", &"<redacted>")
            .finish()
    }
}

/// Candidate discovery is deliberately separate from legacy local installer
/// discovery. Multiple individually trusted installations remain an explicit
/// ambiguity, while an adapter without exact lifecycle identity returns
/// `UntrustedTarget`; both states authorize zero close/launch work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RestartCandidateInspection {
    NotInstalled,
    Trusted(Vec<TrustedInstallationCandidate>),
    AmbiguousInstallations,
    // Only macOS currently constructs this cross-platform outcome. The common
    // service still matches it on every target so the public state remains
    // stable when another adapter gains equivalent fail-closed discovery.
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    UntrustedTarget,
    Unsupported(UnsupportedReason),
}

fn stable_restart_key(application: &InstalledApplication) -> String {
    let launch_component = match &application.launch_target {
        super::types::LaunchTarget::WindowsAumid(aumid) => format!("windows:{aumid}"),
        super::types::LaunchTarget::MacBundlePath(path) => {
            format!("macos:{}", path.to_string_lossy())
        }
    };
    format!(
        "{}:{}:{launch_component}",
        application.stable_identity,
        application.platform_version.canonical()
    )
}

fn default_restart_candidate(application: InstalledApplication) -> TrustedInstallationCandidate {
    TrustedInstallationCandidate {
        stable_key: stable_restart_key(&application),
        application,
        // Legacy `inspect_local` can only discover the active user scope. A
        // platform that can enumerate more scopes must override the method
        // below rather than allowing ambiguity to select one accidentally.
        scope: RestartInstallationScope::CurrentUser,
    }
}

/// Platform-specific preflight output consumed by the service's shared disk
/// check.  Paths are crate-private and intentionally omitted from `Debug` so
/// they cannot leak a user's home directory through diagnostics.
#[derive(Clone, Default)]
pub struct PlatformInstallPlan {
    additional_disk_paths: Vec<PathBuf>,
    confirmation_target: Option<PathBuf>,
}

impl PlatformInstallPlan {
    /// Creates a plan containing target-volume paths in addition to the
    /// downloader's temporary directory.  Platform implementations should add
    /// only stable target roots required for free-space preflight.
    pub(crate) fn new(additional_disk_paths: Vec<PathBuf>) -> Self {
        Self {
            additional_disk_paths,
            confirmation_target: None,
        }
    }

    pub(crate) fn additional_disk_paths(&self) -> &[PathBuf] {
        &self.additional_disk_paths
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn with_confirmation_target(mut self, target: PathBuf) -> Self {
        self.confirmation_target = Some(target);
        self
    }

    pub(crate) fn confirmation_target(&self) -> Option<&Path> {
        self.confirmation_target.as_deref()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ConfirmedInstallTarget {
    pub(crate) local: LocalInstallStatus,
    pub(crate) target_root: Option<PathBuf>,
}

impl fmt::Debug for PlatformInstallPlan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlatformInstallPlan")
            .field(
                "additional_disk_path_count",
                &self.additional_disk_paths.len(),
            )
            .finish()
    }
}

/// Evidence that a platform adapter has prepared one downloader-owned package.
///
/// The package path is deliberately private and this value is neither
/// serializable nor publicly constructible. Only platform preparation code in
/// this module or one of its child adapters may create it through
/// `from_prepared_artifact`; installers then receive a reference without
/// accepting a caller-controlled path.
#[derive(Clone)]
pub struct PreparedInstallPackage {
    confirmed_target: Option<ConfirmedInstallTarget>,
    // Windows production consumes the downloader-retained file capability.
    // The raw path remains necessary for macOS production and regression tests.
    #[cfg_attr(all(target_os = "windows", not(test)), allow(dead_code))]
    artifact_path: PathBuf,
    locked_release: ReleaseDescriptor,
    // Production evidence always contains the downloader capability. The
    // absent state exists only for trait-object unit fakes, which never reach
    // a native parser, mount, or deployment boundary.
    artifact: Option<DownloadedArtifact>,
}

impl PreparedInstallPackage {
    fn from_prepared_artifact(
        release: &ReleaseDescriptor,
        artifact: DownloadedArtifact,
    ) -> Result<Self, InstallerError> {
        // The streaming download hash may later bind a same-I/O copy, but
        // installers must not reread the whole file for SHA-256 admission.
        let artifact_path = artifact.path().to_path_buf();

        Ok(Self {
            confirmed_target: None,
            artifact_path,
            locked_release: release.clone(),
            artifact: Some(artifact),
        })
    }

    pub(crate) fn bind_confirmed_target(&mut self, target: ConfirmedInstallTarget) {
        self.confirmed_target = Some(target);
    }

    #[cfg_attr(all(target_os = "windows", not(test)), allow(dead_code))]
    fn artifact_path(&self) -> &Path {
        &self.artifact_path
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    fn job_id(&self) -> Option<&str> {
        self.artifact.as_ref().map(DownloadedArtifact::job_id)
    }

    fn platform(&self) -> DesktopPlatform {
        self.locked_release.platform
    }

    fn architecture(&self) -> CpuArchitecture {
        self.locked_release.architecture
    }

    /// Repeats the controlled-artifact path/capability identity check retained
    /// during package preparation. This is not a full-file SHA-256 reread.
    pub(crate) fn revalidate_artifact(&self) -> Result<(), InstallerError> {
        match self.artifact.as_ref() {
            Some(artifact) => artifact.revalidate(),
            #[cfg(test)]
            None => Ok(()),
            #[cfg(not(test))]
            None => Err(InstallerError::new(InstallerErrorCode::InternalError)
                .with_diagnostic_message(
                    "prepared package is missing local artifact handoff evidence",
                )),
        }
    }

    /// Returns the final MSIX already opened through the downloader's retained
    /// job-directory capability. The Windows pin factory must consume this
    /// handle instead of reopening `artifact_path` from a mutable full path.
    #[cfg(target_os = "windows")]
    pub(crate) fn open_artifact_for_pinning(&self) -> Result<std::fs::File, InstallerError> {
        self.artifact
            .as_ref()
            .ok_or_else(|| {
                InstallerError::new(InstallerErrorCode::InternalError).with_diagnostic_message(
                    "prepared package is missing its retained artifact capability",
                )
            })?
            .open_for_read()
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn locked_release(&self) -> &ReleaseDescriptor {
        &self.locked_release
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn actual_size(&self) -> u64 {
        self.artifact
            .as_ref()
            .map(DownloadedArtifact::actual_size)
            .unwrap_or(0)
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn local_sha256(&self) -> &str {
        self.artifact
            .as_ref()
            .map(DownloadedArtifact::local_sha256)
            .unwrap_or("")
    }

    /// Creates opaque prepared-package evidence for service unit tests. Production
    /// callers cannot construct a package: platform preparation remains the
    /// only non-test path that can bind a downloaded artifact to a release.
    #[cfg(test)]
    pub(crate) fn for_test(release: &ReleaseDescriptor) -> Self {
        Self::for_test_at(release, PathBuf::from("verified-test-package"))
    }

    #[cfg(test)]
    pub(crate) fn for_test_at(release: &ReleaseDescriptor, artifact_path: PathBuf) -> Self {
        Self {
            artifact_path,
            locked_release: release.clone(),
            artifact: None,
            confirmed_target: None,
        }
    }
}

impl fmt::Debug for PreparedInstallPackage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedInstallPackage")
            .field("release_id", &self.locked_release.release_id)
            .field("platform", &self.locked_release.platform)
            .field("architecture", &self.locked_release.architecture)
            .field("artifact_path", &"<prepared-install-package>")
            .finish()
    }
}

/// Confirms that a re-detected installation exposes the minimum operational
/// identity and platform shape required by the current installer flow.
pub(crate) fn installed_application_has_operational_shape(
    application: &InstalledApplication,
    release: &ReleaseDescriptor,
) -> Result<bool, InstallerError> {
    Ok(!application.stable_identity.is_empty()
        && installed_platform(&application.platform_version) == release.platform)
}

const fn installed_platform(version: &super::types::PlatformVersion) -> DesktopPlatform {
    match version {
        super::types::PlatformVersion::WindowsMsix { .. } => DesktopPlatform::Windows,
        super::types::PlatformVersion::MacBundle { .. } => DesktopPlatform::Macos,
    }
}

/// Platform interface used by the common service.
///
/// `BoxFuture` keeps this trait object-safe without adding `async-trait`.
/// `platform` is optional because unsupported hosts cannot be misrepresented
/// by the Windows/macOS enum.
pub(crate) trait CodexDesktopPlatform: Send + Sync {
    fn platform(&self) -> Option<DesktopPlatform>;

    fn architecture(&self) -> CpuArchitecture;

    fn inspect_local(&self) -> BoxFuture<'_, Result<LocalInstallStatus, InstallerError>>;

    /// Enumerate only candidates with exact lifecycle identity evidence. The
    /// default supports the old unique-installation adapters but preserves an
    /// ambiguous result without selecting an arbitrary candidate. Windows
    /// overrides this to bind its one exact same-user PFN or return explicit
    /// installation ambiguity; macOS presently fails closed until its target
    /// bundle identity is independently validated.
    fn inspect_restart_candidates(
        &self,
    ) -> BoxFuture<'_, Result<RestartCandidateInspection, InstallerError>> {
        Box::pin(async move {
            match self.inspect_local().await? {
                LocalInstallStatus::NotInstalled { .. } => {
                    Ok(RestartCandidateInspection::NotInstalled)
                }
                LocalInstallStatus::Installed { application } => {
                    Ok(RestartCandidateInspection::Trusted(vec![
                        default_restart_candidate(application),
                    ]))
                }
                LocalInstallStatus::Unsupported { reason } => {
                    Ok(RestartCandidateInspection::Unsupported(reason))
                }
                LocalInstallStatus::Ambiguous { .. } => {
                    Ok(RestartCandidateInspection::AmbiguousInstallations)
                }
            }
        })
    }

    fn preflight<'a>(
        &'a self,
        release: &'a ReleaseDescriptor,
        temp_root: &'a Path,
    ) -> BoxFuture<'a, Result<PlatformInstallPlan, InstallerError>>;

    /// Prepares a core-owned artifact while preserving its locally computed
    /// same-file hash and size evidence. No platform trait operation accepts a raw path.
    fn prepare_install_package<'a>(
        &'a self,
        release: &'a ReleaseDescriptor,
        artifact: &'a DownloadedArtifact,
    ) -> BoxFuture<'a, Result<PreparedInstallPackage, InstallerError>>;

    /// Installs only a package whose local handoff evidence is represented by
    /// `PreparedInstallPackage`; a raw path is intentionally absent from this API.
    fn install_current_user<'a>(
        &'a self,
        package: &'a PreparedInstallPackage,
        progress: PlatformProgressSink,
    ) -> BoxFuture<'a, Result<Option<InstalledApplication>, InstallerError>>;

    fn launch<'a>(
        &'a self,
        installed: &'a InstalledApplication,
    ) -> BoxFuture<'a, Result<(), InstallerError>>;

    /// Detect runtime instances that are bound to `installed`'s already
    /// verified identity. The default fails closed so a platform adapter cannot
    /// accidentally gain restart control merely by implementing installer
    /// discovery and launch.
    fn inspect_runtime<'a>(
        &'a self,
        _installed: &'a InstalledApplication,
    ) -> BoxFuture<'a, Result<RuntimeInspection, InstallerError>> {
        Box::pin(async {
            Err(InstallerError::new(InstallerErrorCode::PlatformUnsupported)
                .with_diagnostic_message("trusted runtime inspection is unavailable"))
        })
    }

    /// Force only the previously verified runtime instance(s) after the one
    /// explicit renderer confirmation. Implementations must revalidate exact
    /// identity immediately before terminating anything; graceful shutdown is
    /// intentionally absent from v1.0.2's lifecycle contract.
    fn force_shutdown<'a>(
        &'a self,
        _installed: &'a InstalledApplication,
        _instances: &'a [TrustedRuntimeInstance],
    ) -> BoxFuture<'a, Result<(), InstallerError>> {
        Box::pin(async {
            Err(InstallerError::new(InstallerErrorCode::PlatformUnsupported)
                .with_diagnostic_message("trusted force shutdown is unavailable"))
        })
    }

    /// Check whether the exact runtime evidence captured before a force request
    /// is still alive. Unlike general runtime discovery, this is
    /// allowed to observe a just-closed primary process while package helper
    /// processes finish their own shutdown; it must never select a replacement
    /// PID or a different instance.
    fn is_runtime_instance_running<'a>(
        &'a self,
        _installed: &'a InstalledApplication,
        _instances: &'a [TrustedRuntimeInstance],
    ) -> BoxFuture<'a, Result<bool, InstallerError>> {
        Box::pin(async {
            Err(InstallerError::new(InstallerErrorCode::PlatformUnsupported)
                .with_diagnostic_message("trusted runtime liveness inspection is unavailable"))
        })
    }
}

/// A fail-closed adapter for operating systems the shipped desktop product
/// does not support.
///
/// Windows and macOS production construction never uses this type. Other
/// development hosts compile it so `cargo check` and tests can run without
/// claiming product support.
#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
#[derive(Debug, Clone)]
pub(crate) struct UnsupportedPlatformAdapter {
    platform: Option<DesktopPlatform>,
    architecture: CpuArchitecture,
    reason: UnsupportedReason,
    error_code: InstallerErrorCode,
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
impl UnsupportedPlatformAdapter {
    pub(crate) fn platform_unsupported(architecture: CpuArchitecture) -> Self {
        Self {
            platform: None,
            architecture,
            reason: UnsupportedReason::Platform,
            error_code: InstallerErrorCode::PlatformUnsupported,
        }
    }

    #[cfg(test)]
    pub(crate) fn architecture_unsupported(
        platform: DesktopPlatform,
        architecture: CpuArchitecture,
    ) -> Self {
        Self {
            platform: Some(platform),
            architecture,
            reason: UnsupportedReason::Architecture,
            error_code: InstallerErrorCode::ArchitectureUnsupported,
        }
    }

    fn unsupported_error(&self) -> InstallerError {
        InstallerError::new(self.error_code)
            .with_context("architecture", self.architecture.as_str())
            .with_diagnostic_message("the current host is unsupported by the desktop installer")
    }
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
impl CodexDesktopPlatform for UnsupportedPlatformAdapter {
    fn platform(&self) -> Option<DesktopPlatform> {
        self.platform
    }

    fn architecture(&self) -> CpuArchitecture {
        self.architecture
    }

    fn inspect_local(&self) -> BoxFuture<'_, Result<LocalInstallStatus, InstallerError>> {
        let reason = self.reason.clone();
        Box::pin(async move { Ok(LocalInstallStatus::Unsupported { reason }) })
    }

    fn preflight<'a>(
        &'a self,
        _release: &'a ReleaseDescriptor,
        _temp_root: &'a Path,
    ) -> BoxFuture<'a, Result<PlatformInstallPlan, InstallerError>> {
        Box::pin(async move { Err(self.unsupported_error()) })
    }

    fn prepare_install_package<'a>(
        &'a self,
        _release: &'a ReleaseDescriptor,
        _artifact: &'a DownloadedArtifact,
    ) -> BoxFuture<'a, Result<PreparedInstallPackage, InstallerError>> {
        Box::pin(async move { Err(self.unsupported_error()) })
    }

    fn install_current_user<'a>(
        &'a self,
        _package: &'a PreparedInstallPackage,
        _progress: PlatformProgressSink,
    ) -> BoxFuture<'a, Result<Option<InstalledApplication>, InstallerError>> {
        Box::pin(async move { Err(self.unsupported_error()) })
    }

    fn launch<'a>(
        &'a self,
        _installed: &'a InstalledApplication,
    ) -> BoxFuture<'a, Result<(), InstallerError>> {
        Box::pin(async move { Err(self.unsupported_error()) })
    }
}

/// A fail-closed adapter used only when the host-specific production adapter
/// cannot be constructed without weakening an installation trust boundary.
///
/// Keeping startup alive lets the renderer receive the structured reason and
/// open the existing log directory, while every local inspection, download
/// preflight, install, and launch operation still fails with that same stable
/// error. It must never be used as a successful fallback for a supported host.
#[derive(Debug, Clone)]
pub(crate) struct UnavailablePlatformAdapter {
    platform: DesktopPlatform,
    architecture: CpuArchitecture,
    error: InstallerError,
}

impl UnavailablePlatformAdapter {
    pub(crate) fn new(
        platform: DesktopPlatform,
        architecture: CpuArchitecture,
        error: InstallerError,
    ) -> Self {
        Self {
            platform,
            architecture,
            error,
        }
    }

    fn unavailable_error(&self) -> InstallerError {
        self.error.clone()
    }
}

impl CodexDesktopPlatform for UnavailablePlatformAdapter {
    fn platform(&self) -> Option<DesktopPlatform> {
        Some(self.platform)
    }

    fn architecture(&self) -> CpuArchitecture {
        self.architecture
    }

    fn inspect_local(&self) -> BoxFuture<'_, Result<LocalInstallStatus, InstallerError>> {
        let error = self.unavailable_error();
        Box::pin(async move { Err(error) })
    }

    fn preflight<'a>(
        &'a self,
        _release: &'a ReleaseDescriptor,
        _temp_root: &'a Path,
    ) -> BoxFuture<'a, Result<PlatformInstallPlan, InstallerError>> {
        let error = self.unavailable_error();
        Box::pin(async move { Err(error) })
    }

    fn prepare_install_package<'a>(
        &'a self,
        _release: &'a ReleaseDescriptor,
        _artifact: &'a DownloadedArtifact,
    ) -> BoxFuture<'a, Result<PreparedInstallPackage, InstallerError>> {
        let error = self.unavailable_error();
        Box::pin(async move { Err(error) })
    }

    fn install_current_user<'a>(
        &'a self,
        _package: &'a PreparedInstallPackage,
        _progress: PlatformProgressSink,
    ) -> BoxFuture<'a, Result<Option<InstalledApplication>, InstallerError>> {
        let error = self.unavailable_error();
        Box::pin(async move { Err(error) })
    }

    fn launch<'a>(
        &'a self,
        _installed: &'a InstalledApplication,
    ) -> BoxFuture<'a, Result<(), InstallerError>> {
        let error = self.unavailable_error();
        Box::pin(async move { Err(error) })
    }
}

#[cfg(test)]
mod tests {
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
            installed_application_has_operational_shape(&wrong_windows_architecture, &windows)
                .unwrap()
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
            installed_application_has_operational_shape(&windows_identity_on_macos, &macos)
                .unwrap()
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
        assert!(
            installed_application_has_operational_shape(&invalid_macos_version, &macos).unwrap()
        );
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
        let error =
            futures::executor::block_on(unsupported.preflight(&release(), Path::new("temp")))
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
        let error =
            futures::executor::block_on(intel_macos.preflight(&release(), Path::new("temp")))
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
}
