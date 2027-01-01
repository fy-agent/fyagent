//! Domain DTOs and value objects for the Codex desktop installer.
//!
//! This module owns the backend contract. In particular, a release descriptor
//! never contains a manifest-provided URL and the only public install input is
//! the release identifier observed by the UI.

use std::{cmp::Ordering, path::PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::error::{InstallerError, InstallerErrorCode, InstallerErrorDto};

const RELEASE_ID_SCHEMA: &str = "fyagent-codex-release-v1";

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DesktopPlatform {
    Windows,
    Macos,
}

impl DesktopPlatform {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Macos => "macos",
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CpuArchitecture {
    X86_64,
    Aarch64,
    X86_64UnsupportedMac,
    Unsupported,
}

impl CpuArchitecture {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
            Self::X86_64UnsupportedMac => "x86_64_unsupported_mac",
            Self::Unsupported => "unsupported",
        }
    }
}

/// The only URLs that the installer can request. Manifest data may describe
/// upstream URLs and delta artifacts, but neither can be represented here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrustedDownloadEndpoint {
    Manifest,
    WinX64,
    WinArm64,
    MacArm64,
}

impl TrustedDownloadEndpoint {
    pub(crate) const fn url(self) -> &'static str {
        match self {
            Self::Manifest => "https://codexapp.agentsmirror.com/latest/manifest",
            Self::WinX64 => "https://codexapp.agentsmirror.com/latest/win-x64",
            Self::WinArm64 => "https://codexapp.agentsmirror.com/latest/win-arm64",
            Self::MacArm64 => "https://codexapp.agentsmirror.com/latest/mac-arm64",
        }
    }

    pub(crate) const fn kind(self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::WinX64 => "win-x64",
            Self::WinArm64 => "win-arm64",
            Self::MacArm64 => "mac-arm64",
        }
    }

    pub(crate) const fn is_artifact(self) -> bool {
        matches!(self, Self::WinX64 | Self::WinArm64 | Self::MacArm64)
    }

    pub(crate) const fn matches_release(
        self,
        platform: DesktopPlatform,
        architecture: CpuArchitecture,
    ) -> bool {
        matches!(
            (self, platform, architecture),
            (
                Self::WinX64,
                DesktopPlatform::Windows,
                CpuArchitecture::X86_64
            ) | (
                Self::WinArm64,
                DesktopPlatform::Windows,
                CpuArchitecture::Aarch64
            ) | (
                Self::MacArm64,
                DesktopPlatform::Macos,
                CpuArchitecture::Aarch64
            )
        )
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlatformVersion {
    WindowsMsix {
        major: u16,
        minor: u16,
        build: u16,
        revision: u16,
    },
    MacBundle {
        #[serde(rename = "bundleVersion")]
        bundle_version: String,
    },
}

impl PlatformVersion {
    pub fn parse_windows_msix(value: &str) -> Result<Self, InstallerError> {
        let parts = value.split('.').collect::<Vec<_>>();
        if parts.len() != 4 {
            return Err(invalid_metadata(
                "Windows MSIX version must have four components",
            ));
        }

        let values = parts
            .into_iter()
            .map(|part| {
                if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(invalid_metadata(
                        "Windows MSIX version contains a non-numeric component",
                    ));
                }
                part.parse::<u16>()
                    .map_err(|_| invalid_metadata("Windows MSIX version component is out of range"))
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self::WindowsMsix {
            major: values[0],
            minor: values[1],
            build: values[2],
            revision: values[3],
        })
    }

    pub fn parse_mac_bundle(value: impl Into<String>) -> Result<Self, InstallerError> {
        let components = parse_mac_bundle_components(&value.into()).map_err(|_| {
            invalid_metadata("macOS CFBundleVersion must contain dot-separated unsigned integers")
        })?;
        let bundle_version = format!("{}.{}.{}", components[0], components[1], components[2]);
        Ok(Self::MacBundle { bundle_version })
    }

    pub fn canonical(&self) -> String {
        match self {
            Self::WindowsMsix {
                major,
                minor,
                build,
                revision,
            } => format!("windows_msix:{major}.{minor}.{build}.{revision}"),
            Self::MacBundle { bundle_version } => format!("mac_bundle:{bundle_version}"),
        }
    }

    pub fn compare(&self, other: &Self) -> Result<Ordering, InstallerError> {
        match (self, other) {
            (
                Self::WindowsMsix {
                    major: left_major,
                    minor: left_minor,
                    build: left_build,
                    revision: left_revision,
                },
                Self::WindowsMsix {
                    major: right_major,
                    minor: right_minor,
                    build: right_build,
                    revision: right_revision,
                },
            ) => Ok(
                (*left_major, *left_minor, *left_build, *left_revision).cmp(&(
                    *right_major,
                    *right_minor,
                    *right_build,
                    *right_revision,
                )),
            ),
            (
                Self::MacBundle {
                    bundle_version: left,
                },
                Self::MacBundle {
                    bundle_version: right,
                },
            ) => {
                let left = parse_mac_bundle_components(left).map_err(|_| {
                    InstallerError::new(InstallerErrorCode::InstallationVerifyFailed)
                        .with_diagnostic_message("installed macOS bundle version is not comparable")
                })?;
                let right = parse_mac_bundle_components(right).map_err(|_| {
                    InstallerError::new(InstallerErrorCode::ReleaseMetadataInvalid)
                        .with_diagnostic_message("target macOS bundle version is not comparable")
                })?;
                Ok(left.cmp(&right))
            }
            _ => Err(
                InstallerError::new(InstallerErrorCode::InstallationVerifyFailed)
                    .with_diagnostic_message("cannot compare versions from different platforms"),
            ),
        }
    }

    pub fn is_at_least(&self, target: &Self) -> Result<bool, InstallerError> {
        Ok(self.compare(target)? != Ordering::Less)
    }
}

fn parse_mac_bundle_components(value: &str) -> Result<[u64; 3], ()> {
    if value.is_empty() || value.len() > 128 {
        return Err(());
    }

    // CFBundleVersion compares major/minor/patch numerically: absent values
    // are zero, leading zeroes are not significant, and later numeric fields
    // do not change the system version. Keeping this canonical form also
    // prevents semantically equivalent manifests from changing release_id.
    let mut normalized = [0_u64; 3];
    for (index, part) in value.split('.').enumerate() {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(());
        }
        let component = part.parse::<u64>().map_err(|_| ())?;
        if index < normalized.len() {
            normalized[index] = component;
        }
    }

    Ok(normalized)
}

#[derive(Debug, Clone)]
pub struct ReleaseDescriptor {
    pub(crate) release_id: String,
    pub(crate) platform: DesktopPlatform,
    pub(crate) architecture: CpuArchitecture,
    pub(crate) display_version: String,
    pub(crate) platform_version: PlatformVersion,
    /// Optional upstream estimate used only for progress and disk planning.
    /// It is never an admission condition for downloaded bytes.
    pub(crate) download_size_hint: Option<u64>,
    pub(crate) download_endpoint: TrustedDownloadEndpoint,
}

impl ReleaseDescriptor {
    pub(crate) fn new(
        platform: DesktopPlatform,
        architecture: CpuArchitecture,
        display_version: impl Into<String>,
        platform_version: PlatformVersion,
        download_size_hint: Option<u64>,
        download_endpoint: TrustedDownloadEndpoint,
    ) -> Result<Self, InstallerError> {
        let display_version = display_version.into();
        if display_version.trim().is_empty() || display_version.len() > 128 {
            return Err(invalid_metadata("release display version is invalid"));
        }
        if download_size_hint == Some(0) {
            return Err(invalid_metadata(
                "release artifact size hint must be positive",
            ));
        }
        if !download_endpoint.is_artifact()
            || !download_endpoint.matches_release(platform, architecture)
        {
            return Err(invalid_metadata(
                "release endpoint does not match platform and architecture",
            ));
        }
        if !platform_version_matches(platform, &platform_version) {
            return Err(invalid_metadata(
                "release platform version kind does not match platform",
            ));
        }
        let release_id =
            compute_release_id(platform, architecture, &platform_version, download_endpoint);

        Ok(Self {
            release_id,
            platform,
            architecture,
            display_version,
            platform_version,
            download_size_hint,
            download_endpoint,
        })
    }

    pub fn release_id(&self) -> &str {
        &self.release_id
    }

    pub fn remote_status(&self, checked_at: impl Into<String>) -> RemoteReleaseStatus {
        RemoteReleaseStatus {
            release_id: self.release_id.clone(),
            display_version: self.display_version.clone(),
            platform_version: self.platform_version.clone(),
            download_size_hint: self.download_size_hint,
            checked_at: checked_at.into(),
        }
    }
}

fn platform_version_matches(platform: DesktopPlatform, version: &PlatformVersion) -> bool {
    matches!(
        (platform, version),
        (
            DesktopPlatform::Windows,
            PlatformVersion::WindowsMsix { .. }
        ) | (DesktopPlatform::Macos, PlatformVersion::MacBundle { .. })
    )
}

/// Normalize the digest representation used for local same-file handoff
/// evidence. Uppercase hex is accepted as an input compatibility detail but
/// never retained in a handoff receipt.
#[cfg(test)]
pub(crate) fn normalize_sha256(value: &str) -> Result<String, InstallerError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid_metadata(
            "SHA-256 must be exactly 64 hexadecimal characters",
        ));
    }
    Ok(value.to_ascii_lowercase())
}

fn compute_release_id(
    platform: DesktopPlatform,
    architecture: CpuArchitecture,
    platform_version: &PlatformVersion,
    download_endpoint: TrustedDownloadEndpoint,
) -> String {
    let canonical_payload = format!(
        "schema={RELEASE_ID_SCHEMA}\nsource=agentsmirror\nplatform={}\narchitecture={}\nplatform_version={}\nendpoint={}\n",
        platform.as_str(),
        architecture.as_str(),
        platform_version.canonical(),
        download_endpoint.kind(),
    );
    let digest = Sha256::digest(canonical_payload.as_bytes());
    format!("v1:{digest:x}")
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteReleaseStatus {
    pub release_id: String,
    pub display_version: String,
    pub platform_version: PlatformVersion,
    pub download_size_hint: Option<u64>,
    pub checked_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartInstallRequest {
    pub expected_release_id: String,
}

impl StartInstallRequest {
    pub fn validate(&self) -> Result<(), InstallerError> {
        let release_id = self.expected_release_id.as_str();
        if release_id.len() != 67
            || !release_id.starts_with("v1:")
            || !release_id[3..]
                .bytes()
                .all(|character| character.is_ascii_digit() || (b'a'..=b'f').contains(&character))
        {
            return Err(InstallerError::new(InstallerErrorCode::MetadataChanged)
                .with_diagnostic_message("expected release ID is invalid"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApplication {
    pub stable_identity: String,
    pub display_name: Option<String>,
    pub display_version: Option<String>,
    pub platform_version: PlatformVersion,
    pub architecture: CpuArchitecture,
    #[serde(skip_serializing)]
    pub(crate) location: Option<String>,
    #[serde(skip_serializing)]
    pub(crate) launch_target: LaunchTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LaunchTarget {
    #[cfg_attr(
        all(target_os = "macos", not(test)),
        expect(
            dead_code,
            reason = "the Windows adapter constructs this target only on Windows"
        )
    )]
    WindowsAumid(String),
    #[cfg_attr(
        all(target_os = "windows", not(test)),
        expect(
            dead_code,
            reason = "the macOS adapter constructs this target only on macOS"
        )
    )]
    MacBundlePath(PathBuf),
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApplicationSummary {
    pub stable_identity: String,
    pub display_version: Option<String>,
    pub platform_version: PlatformVersion,
    pub architecture: CpuArchitecture,
}

impl From<&InstalledApplication> for InstalledApplicationSummary {
    fn from(value: &InstalledApplication) -> Self {
        Self {
            stable_identity: value.stable_identity.clone(),
            display_version: value.display_version.clone(),
            platform_version: value.platform_version.clone(),
            architecture: value.architecture,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UnsupportedReason {
    Platform,
    Architecture,
    OsVersion,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LocalInstallStatus {
    NotInstalled {
        platform: DesktopPlatform,
        architecture: CpuArchitecture,
    },
    Installed {
        application: InstalledApplication,
    },
    Unsupported {
        reason: UnsupportedReason,
    },
    Ambiguous {
        candidates: Vec<InstalledApplicationSummary>,
        error: InstallerErrorDto,
    },
}

/// Privacy-safe runtime state used only by the Codex restart coordinator.
/// The backend never serializes PIDs, executable paths, bundle paths, AUMIDs,
/// or package family names: those stay inside the trusted platform boundary.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CodexDesktopRuntimeStatus {
    NotInstalled,
    NotRunning,
    Running,
    Ambiguous {
        reason: CodexDesktopRuntimeAmbiguity,
    },
    Unsupported {
        reason: UnsupportedReason,
    },
    /// The host exposed a display-level installation record but did not
    /// provide the exact PFN / Bundle ID evidence required for lifecycle
    /// control.  This is intentionally distinct from an unsupported host:
    /// callers may still ask the user to restart manually, but must not select
    /// a process or launch target from a name, title, or path fallback.
    UntrustedTarget,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CodexDesktopRuntimeAmbiguity {
    Installations,
    Instances,
    IdentityVerification,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CodexDesktopRestartPromptReason {
    /// The standard single-installation/single-instance destructive action.
    /// It is separate from the three ambiguity reasons so the renderer never
    /// has to claim that multiple applications were found when that is false.
    UniqueRuntime,
    MultipleInstances,
    MultipleInstallations,
    IdentityBindingAmbiguous,
}

/// A lifecycle capability is unavailable without exposing local process or
/// installation details. The renderer can only offer a manual restart path.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CodexDesktopManualRestartReason {
    UntrustedTarget,
    Unsupported,
}

/// Result of a capability-scoped Codex Desktop restart. Opaque capabilities
/// stay server-side and never encode a PID, path, package family, bundle ID,
/// version, candidate count, or failure phase. The only destructive branch is
/// entered after `ConfirmationRequired`; it always force-closes exact trusted
/// instances and never performs a graceful-close / second-confirmation flow.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CodexDesktopRestartOutcome {
    Restarted,
    ConfirmationRequired {
        token: String,
        reason: CodexDesktopRestartPromptReason,
    },
    NotRunning,
    ManualRestartRequired {
        reason: CodexDesktopManualRestartReason,
    },
    Incomplete {
        #[serde(rename = "retryToken")]
        retry_token: String,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallerWarningCode {
    TempCleanupFailed,
    MacDmgDetachWarning,
    LogWriteFailed,
    EventEmitFailed,
    RemoteCheckFailedLocalAvailable,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InstallResult {
    pub installed: InstalledApplicationSummary,
    pub warnings: Vec<InstallerWarningCode>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobStage {
    Checking,
    Preflight,
    Downloading,
    Installing,
    VerifyingInstallation,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobStage {
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }

    pub const fn is_cancellable(self) -> bool {
        matches!(self, Self::Checking | Self::Preflight | Self::Downloading)
    }

    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Checking,
                Self::Preflight | Self::Failed | Self::Cancelled
            ) | (
                Self::Preflight,
                Self::Downloading | Self::Failed | Self::Cancelled
            ) | (
                Self::Downloading,
                Self::Downloading | Self::Installing | Self::Failed | Self::Cancelled
            ) | (Self::Installing, Self::VerifyingInstallation | Self::Failed)
                | (Self::VerifyingInstallation, Self::Succeeded | Self::Failed)
        )
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProgressPhase {
    Download,
    Verification,
    Installation,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JobProgress {
    pub phase: ProgressPhase,
    pub completed_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub percent: Option<f32>,
}

impl JobProgress {
    pub fn new(
        phase: ProgressPhase,
        completed_bytes: Option<u64>,
        total_bytes: Option<u64>,
    ) -> Self {
        let percent = match (completed_bytes, total_bytes) {
            (Some(completed), Some(total)) if total > 0 => {
                Some(((completed as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
            }
            _ => None,
        };
        Self {
            phase,
            completed_bytes,
            total_bytes,
            percent,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JobSnapshot {
    pub job_id: String,
    pub sequence: u64,
    pub stage: JobStage,
    pub release: RemoteReleaseStatus,
    pub started_at: String,
    pub updated_at: String,
    pub progress: Option<JobProgress>,
    pub cancellable: bool,
    pub result: Option<InstallResult>,
    pub error: Option<InstallerErrorDto>,
}

impl JobSnapshot {
    pub(crate) fn checking(
        job_id: impl Into<String>,
        release: RemoteReleaseStatus,
        timestamp: impl Into<String>,
    ) -> Self {
        let timestamp = timestamp.into();
        Self {
            job_id: job_id.into(),
            sequence: 0,
            stage: JobStage::Checking,
            release,
            started_at: timestamp.clone(),
            updated_at: timestamp,
            progress: None,
            cancellable: true,
            result: None,
            error: None,
        }
    }
}

fn invalid_metadata(message: &str) -> InstallerError {
    InstallerError::new(InstallerErrorCode::ReleaseMetadataInvalid).with_diagnostic_message(message)
}

#[cfg(test)]
mod tests;
