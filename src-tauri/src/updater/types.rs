use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateSourceMode {
    #[default]
    Auto,
    Official,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppUpdateStatus {
    #[default]
    Idle,
    UpToDate,
    Checking,
    Available,
    Downloading,
    Verifying,
    ReadyToInstall,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateChannel {
    GhProxy,
    GithubOfficial,
    CustomMirror,
}

impl UpdateChannel {
    pub(super) fn display_label(self) -> &'static str {
        match self {
            Self::GhProxy => "gh-proxy.com 镜像加速",
            Self::GithubOfficial => "GitHub 官方",
            Self::CustomMirror => "自定义镜像",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdaterErrorStage {
    Check,
    Download,
    Verify,
    Apply,
    Cache,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterCacheInfo {
    pub total_bytes: u64,
    pub file_count: u64,
    pub downloads_bytes: u64,
    pub has_partial_download: bool,
    pub has_verified_installer: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateStateSnapshot {
    pub status: AppUpdateStatus,
    pub request_revision: u64,
    pub current_version: String,
    pub platform: String,
    pub architecture: String,
    pub source_mode: UpdateSourceMode,
    pub custom_mirror_url: Option<String>,
    pub startup_check_update: bool,
    pub skipped_version: Option<String>,
    pub has_checked: bool,
    pub checked_at: Option<String>,
    pub latest_version: Option<String>,
    pub release_tag: Option<String>,
    pub published_at: Option<String>,
    pub release_notes: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size_bytes: Option<u64>,
    pub asset_sha256: Option<String>,
    pub active_channel: Option<UpdateChannel>,
    pub active_channel_label: Option<String>,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub progress_percent: Option<f64>,
    pub speed_bytes_per_sec: Option<u64>,
    pub verified_file_path: Option<String>,
    pub error_stage: Option<UpdaterErrorStage>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub cache_info: UpdaterCacheInfo,
}

// Missing uses the saved prefix. Explicit null clears the per-request override.
fn supplied_url<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[derive(Default, Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CheckAppUpdateOptions {
    pub manual: Option<bool>,
    pub source_mode: Option<UpdateSourceMode>,
    #[serde(deserialize_with = "supplied_url")]
    pub custom_mirror_url: Option<Option<String>>,
    pub request_revision: Option<u64>,
}

#[derive(Default, Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DownloadAppUpdateOptions {
    pub source_mode: Option<UpdateSourceMode>,
    #[serde(deserialize_with = "supplied_url")]
    pub custom_mirror_url: Option<Option<String>>,
    pub request_revision: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplyAppUpdateAction {
    Install,
    OpenDmg,
    RevealInFinder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ApplyAppUpdateConfirmation {
    pub target_version: String,
    pub codex_job_id: Option<String>,
    pub agent_job_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ApplyAppUpdateOptions {
    pub action: Option<ApplyAppUpdateAction>,
    pub request_id: Option<uuid::Uuid>,
    pub confirmation_token: Option<uuid::Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApplyAppUpdateOutcome {
    HandoffScheduled,
    OpenedDmg,
    RevealedInFinder,
    ConfirmationRequired,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyAppUpdateResult {
    pub outcome: ApplyAppUpdateOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_job_summary: Option<String>,
    #[serde(skip)]
    pub(super) confirmation: Option<ApplyAppUpdateConfirmation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PendingUpdate {
    pub target_version: String,
    pub asset_name: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub verified_at: String,
    pub source_channel: UpdateChannel,
}

pub(super) fn native_target() -> (&'static str, &'static str) {
    #[cfg(target_os = "macos")]
    {
        ("macos", "universal")
    }
    #[cfg(target_os = "windows")]
    {
        // ARCH is the Rust compilation target, including when running under emulation.
        const ARCHITECTURE: &str = match std::env::consts::ARCH.as_bytes() {
            b"x86_64" => "x64",
            b"aarch64" => "arm64",
            _ => panic!("No FyAgent updater asset for this Windows architecture"),
        };
        ("windows", ARCHITECTURE)
    }
}
