//! macOS Grok Build distribution-owner lifecycle.
//!
//! Native/internal and official npm stay two official owners. macOS never
//! composes `grok update || installer || npm` as one job. Windows command
//! composition is owned by `lifecycle.rs` and is not changed here.

#[cfg(target_os = "macos")]
use super::npm_runtime::execution_path as grok_execution_path;
#[cfg(all(target_os = "windows", not(test)))]
use super::ToolLifecycleAction;
#[cfg(any(target_os = "macos", test))]
use super::*;
#[cfg(any(target_os = "macos", test))]
use std::future::Future;
#[cfg(target_os = "macos")]
use std::path::Path;
use std::sync::Mutex;
#[cfg(target_os = "macos")]
use std::time::Duration;

#[cfg(any(target_os = "macos", test))]
pub(super) const GROK_DISTRIBUTION_NATIVE: &str = "native_internal";
#[cfg(any(target_os = "macos", test))]
pub(super) const GROK_DISTRIBUTION_NPM: &str = "official_npm";

#[cfg(any(target_os = "macos", test))]
const GROK_INSTALL_SCRIPT_URL: &str = "https://x.ai/cli/install.sh";
#[cfg(any(target_os = "macos", test))]
const GROK_INSTALL_SCRIPT_MAX_BYTES: usize = 1024 * 1024;
#[cfg(any(target_os = "macos", test))]
const GROK_INSTALL_SCRIPT_MAX_REDIRECTS: usize = 10;
#[cfg(target_os = "macos")]
const GROK_INSTALL_SCRIPT_TIMEOUT: Duration = Duration::from_secs(60);
#[cfg(target_os = "macos")]
const GROK_CHECK_TIMEOUT: Duration = Duration::from_secs(20);
#[cfg(target_os = "macos")]
const GROK_UPDATE_TIMEOUT: Duration = Duration::from_secs(300);
#[cfg(target_os = "macos")]
const GROK_INSTALLER_TIMEOUT: Duration = Duration::from_secs(300);
#[cfg(target_os = "macos")]
const GROK_OUTPUT_LIMIT: usize = 32 * 1024;
#[cfg(any(target_os = "macos", test))]
const GROK_LOG_LINES: usize = 12;

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum GrokDistributionOwner {
    NativeInternal,
    OfficialNpm,
}

#[cfg(any(target_os = "macos", test))]
impl GrokDistributionOwner {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::NativeInternal => GROK_DISTRIBUTION_NATIVE,
            Self::OfficialNpm => GROK_DISTRIBUTION_NPM,
        }
    }
}

#[cfg(any(target_os = "macos", test))]
impl From<GrokDistributionOwner> for fyagent_user_helper::GrokOwner {
    fn from(owner: GrokDistributionOwner) -> Self {
        match owner {
            GrokDistributionOwner::NativeInternal => Self::Native,
            GrokDistributionOwner::OfficialNpm => Self::Npm,
        }
    }
}

#[cfg(any(target_os = "macos", test))]
impl From<fyagent_user_helper::GrokOwner> for GrokDistributionOwner {
    fn from(owner: fyagent_user_helper::GrokOwner) -> Self {
        match owner {
            fyagent_user_helper::GrokOwner::Native => Self::NativeInternal,
            fyagent_user_helper::GrokOwner::Npm => Self::OfficialNpm,
        }
    }
}

#[cfg(any(target_os = "macos", test))]
impl From<GrokOwnerObservation> for fyagent_user_helper::GrokOwnerObservation {
    fn from(observation: GrokOwnerObservation) -> Self {
        match observation {
            GrokOwnerObservation::NativeInternal => Self::Native,
            GrokOwnerObservation::OfficialNpm => Self::Npm,
            GrokOwnerObservation::Ambiguous => Self::Ambiguous,
            GrokOwnerObservation::Absent => Self::Absent,
        }
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GrokOwnerObservation {
    NativeInternal,
    OfficialNpm,
    Ambiguous,
    Absent,
}

#[cfg(any(target_os = "macos", test))]
impl GrokOwnerObservation {
    fn owner(self) -> Option<GrokDistributionOwner> {
        match self {
            Self::NativeInternal => Some(GrokDistributionOwner::NativeInternal),
            Self::OfficialNpm => Some(GrokDistributionOwner::OfficialNpm),
            Self::Ambiguous | Self::Absent => None,
        }
    }

    #[cfg(target_os = "macos")]
    fn wire(self) -> Option<&'static str> {
        self.owner().map(GrokDistributionOwner::as_str)
    }
}

#[cfg(target_os = "macos")]
pub(super) fn owner_observation_wire(observation: GrokOwnerObservation) -> Option<&'static str> {
    observation.wire()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GrokLifecycleStage {
    #[cfg(target_os = "macos")]
    Checking,
    #[cfg(target_os = "macos")]
    Preflight,
    #[cfg(target_os = "macos")]
    Executing,
    #[cfg(target_os = "macos")]
    Verifying,
    Succeeded,
    Failed,
    Cancelled,
}

impl GrokLifecycleStage {
    #[cfg(any(target_os = "macos", test))]
    fn as_str(self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            Self::Checking => "checking",
            #[cfg(target_os = "macos")]
            Self::Preflight => "preflight",
            #[cfg(target_os = "macos")]
            Self::Executing => "executing",
            #[cfg(target_os = "macos")]
            Self::Verifying => "verifying",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct GrokLifecycleSnapshot {
    stage: String,
    action: String,
    owner: Option<String>,
    reason: Option<String>,
    redacted_log: String,
    exit_code: Option<i32>,
    timed_out: bool,
    source_category: Option<String>,
}

impl GrokLifecycleSnapshot {
    pub fn stage(&self) -> &str {
        &self.stage
    }

    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    #[allow(dead_code)]
    pub fn redacted_log(&self) -> &str {
        &self.redacted_log
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn owner(&self) -> Option<&str> {
        self.owner.as_deref()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn timed_out(&self) -> bool {
        self.timed_out
    }
}

fn grok_terminal_stage(stage: &str) -> Option<GrokLifecycleStage> {
    match stage {
        "failed" => Some(GrokLifecycleStage::Failed),
        "cancelled" => Some(GrokLifecycleStage::Cancelled),
        "succeeded" => Some(GrokLifecycleStage::Succeeded),
        _ => None,
    }
}

pub(super) fn last_grok_lifecycle_error() -> Option<String> {
    let snapshot = last_grok_lifecycle_snapshot()?;
    let stage = grok_terminal_stage(snapshot.stage())?;
    if !stage.is_terminal() || matches!(stage, GrokLifecycleStage::Succeeded) {
        return None;
    }
    Some(grok_user_facing_failure(
        snapshot.reason().unwrap_or("cancelled"),
    ))
}

static LAST_GROK_JOB: Mutex<Option<GrokLifecycleSnapshot>> = Mutex::new(None);

pub(crate) fn last_grok_lifecycle_snapshot() -> Option<GrokLifecycleSnapshot> {
    LAST_GROK_JOB.lock().ok().and_then(|guard| guard.clone())
}

#[cfg(any(target_os = "macos", test))]
fn store_grok_snapshot(snapshot: GrokLifecycleSnapshot) {
    if let Ok(mut guard) = LAST_GROK_JOB.lock() {
        *guard = Some(snapshot);
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GrokPlan {
    NativeFresh,
    NativeUpdate { bin_path: String },
    OfficialNpm { bin_path: Option<String> },
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GrokPlanError {
    reason: &'static str,
    owner: Option<GrokDistributionOwner>,
    detail: String,
}

#[cfg(any(target_os = "macos", test))]
impl GrokPlanError {
    fn new(
        reason: &'static str,
        owner: Option<GrokDistributionOwner>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            reason,
            owner,
            detail: detail.into(),
        }
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GrokCheckResult {
    AlreadyCurrent { version: String },
    UpdateAvailable { version: String },
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_grok_cli_installer(config_toml: &str) -> Option<GrokDistributionOwner> {
    let document: toml::Value = config_toml.parse().ok()?;
    let installer = document.get("cli")?.get("installer")?.as_str()?;
    fyagent_user_helper::grok::owner_from_installer_value(installer).map(Into::into)
}

#[cfg(any(target_os = "macos", test))]
fn owner_from_install(
    bin_path: &str,
    real_target: &str,
    install_source: &str,
    config_owner: Option<GrokDistributionOwner>,
) -> GrokDistributionOwner {
    fyagent_user_helper::grok::owner_from_install_paths(
        bin_path,
        real_target,
        install_source,
        config_owner.map(Into::into),
    )
    .into()
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn observe_grok_owner(
    installs: &[ToolInstallation],
    config_toml: Option<&str>,
) -> GrokOwnerObservation {
    let Some(install) = default_install(installs) else {
        return if installs.is_empty() {
            GrokOwnerObservation::Absent
        } else {
            GrokOwnerObservation::Ambiguous
        };
    };
    let config_owner = config_toml.and_then(parse_grok_cli_installer);
    let owner = owner_from_install(
        &install.path,
        &install.real.to_string_lossy(),
        &install.source,
        config_owner,
    );
    match owner {
        GrokDistributionOwner::NativeInternal => GrokOwnerObservation::NativeInternal,
        GrokDistributionOwner::OfficialNpm => GrokOwnerObservation::OfficialNpm,
    }
}

#[cfg(target_os = "macos")]
pub(super) fn grok_owner_wire_label(
    installs: &[ToolInstallation],
    config_toml: Option<&str>,
) -> Option<&'static str> {
    observe_grok_owner(installs, config_toml).wire()
}

#[cfg(target_os = "macos")]
pub(super) fn grok_owner_wire_from_disk(installs: &[ToolInstallation]) -> Option<&'static str> {
    grok_owner_wire_label(installs, read_grok_config_toml().as_deref())
}

#[cfg(target_os = "macos")]
fn read_grok_config_toml() -> Option<String> {
    let path = crate::grok_config::get_grok_config_path();
    let bytes = std::fs::read(&path).ok()?;
    if bytes.len() > 256 * 1024 {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(target_os = "macos")]
pub(super) fn observe_installed_grok_owner() -> GrokOwnerObservation {
    let installs = enumerate_tool_installations("grok");
    observe_grok_owner(&installs, read_grok_config_toml().as_deref())
}

#[cfg(target_os = "macos")]
pub(super) fn native_latest_from_update_check(local: Option<&str>) -> Option<String> {
    let installs = enumerate_tool_installations("grok");
    let bin_path = default_install(&installs)?.path.clone();
    let output = run_anchored_grok(&bin_path, &["update", "--check"], GROK_CHECK_TIMEOUT).ok()?;
    if !output.status.success() {
        return None;
    }
    let combined = format!(
        "{}\n{}",
        decode_command_output(&output.stdout),
        decode_command_output(&output.stderr)
    );
    match parse_grok_update_check(&combined, local) {
        Ok(GrokCheckResult::AlreadyCurrent { version })
        | Ok(GrokCheckResult::UpdateAvailable { version }) => Some(version),
        Err(_) => None,
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn grok_plan_from_installs(
    action: ToolLifecycleAction,
    installs: &[ToolInstallation],
    config_toml: Option<&str>,
) -> Result<GrokPlan, GrokPlanError> {
    let observation = observe_grok_owner(installs, config_toml);
    let (tool_action, expected_owner) = match action {
        ToolLifecycleAction::Install => (fyagent_user_helper::GrokToolAction::Install, None),
        ToolLifecycleAction::InstallOfficialNpm => (
            fyagent_user_helper::GrokToolAction::Install,
            Some(fyagent_user_helper::GrokOwner::Npm),
        ),
        ToolLifecycleAction::InstallNative => (
            fyagent_user_helper::GrokToolAction::Install,
            Some(fyagent_user_helper::GrokOwner::Native),
        ),
        ToolLifecycleAction::Update => (fyagent_user_helper::GrokToolAction::Update, None),
    };
    match fyagent_user_helper::grok::plan_grok_operation(
        tool_action,
        observation.into(),
        expected_owner,
    ) {
        Ok(fyagent_user_helper::GrokPlanKind::NativeFresh) => Ok(GrokPlan::NativeFresh),
        Ok(fyagent_user_helper::GrokPlanKind::NativeUpdate) => {
            let install = default_install(installs).ok_or_else(|| {
                GrokPlanError::new(
                    "distribution_owner_mismatch",
                    Some(GrokDistributionOwner::NativeInternal),
                    "未找到可锚定的 Grok Build 安装",
                )
            })?;
            Ok(GrokPlan::NativeUpdate {
                bin_path: install.path.clone(),
            })
        }
        Ok(fyagent_user_helper::GrokPlanKind::OfficialNpm) => Ok(GrokPlan::OfficialNpm {
            bin_path: default_install(installs).map(|install| install.path.clone()),
        }),
        Ok(
            fyagent_user_helper::GrokPlanKind::Observe
            | fyagent_user_helper::GrokPlanKind::Preflight,
        ) => Err(GrokPlanError::new(
            "distribution_owner_mismatch",
            None,
            "Grok Build 安装来源不一致，需要先选择目标",
        )),
        Err(fyagent_user_helper::GrokPlanFailure::OwnerMismatch) => Err(GrokPlanError::new(
            "distribution_owner_mismatch",
            observation.owner(),
            match observation {
                GrokOwnerObservation::OfficialNpm => "当前是官方 npm 安装，不会改用官方命令行安装",
                GrokOwnerObservation::Ambiguous => "Grok Build 安装来源不一致，需要先选择目标",
                _ => "Grok Build 安装来源不一致，不能自动选择更新方式",
            },
        )),
        Err(fyagent_user_helper::GrokPlanFailure::NotDetected) => Err(GrokPlanError::new(
            "post_install_not_observed",
            None,
            "未发现可更新的 Grok Build 安装",
        )),
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_grok_update_check(
    output: &str,
    local_version: Option<&str>,
) -> Result<GrokCheckResult, &'static str> {
    let text = output.trim();
    if text.is_empty() {
        return Err("official_source_unreachable");
    }
    let lower = text.to_ascii_lowercase();
    let extracted = extract_version(text);
    let parsed = super::versions::compare_semver(&extracted, &extracted)
        .is_some()
        .then_some(extracted.as_str());
    let current_markers = [
        "up to date",
        "already current",
        "already up-to-date",
        "no update",
        "is current",
    ];
    let looks_current = current_markers.iter().any(|marker| lower.contains(marker));

    if let Some(version) = parsed {
        if looks_current || local_version.is_some_and(|local| local == version) {
            return Ok(GrokCheckResult::AlreadyCurrent {
                version: version.to_string(),
            });
        }
        return Ok(GrokCheckResult::UpdateAvailable {
            version: version.to_string(),
        });
    }

    if looks_current {
        if let Some(local) = local_version {
            return Ok(GrokCheckResult::AlreadyCurrent {
                version: local.to_string(),
            });
        }
    }

    Err("official_source_unreachable")
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn grok_installer_url_is_allowed(url: &url::Url) -> bool {
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    match url.host_str() {
        Some("x.ai") => true,
        Some(host) if host.ends_with(".x.ai") && host.len() > ".x.ai".len() => true,
        _ => false,
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn redact_grok_lifecycle_text(raw: &str) -> String {
    let home = crate::config::get_home_dir();
    let temp = crate::config::get_user_temp_dir();
    let mut text = raw.replace('\0', "");
    let home_display = home.to_string_lossy();
    if !home_display.is_empty() {
        text = text.replace(home_display.as_ref(), "~");
    }
    let temp_display = temp.to_string_lossy();
    if !temp_display.is_empty() {
        text = text.replace(temp_display.as_ref(), "<temp>");
    }
    text = redact_url_queries(&text);
    text = redact_secret_tokens(&text);
    last_lines(text.trim(), GROK_LOG_LINES)
}

#[cfg(any(target_os = "macos", test))]
fn redact_url_queries(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, part) in text.split("https://").enumerate() {
        if index > 0 {
            out.push_str("https://");
        }
        if let Some((head, rest)) = part.split_once('?') {
            out.push_str(head);
            out.push_str("?<redacted>");
            if let Some(tail) = rest.find(|c: char| c.is_whitespace()) {
                out.push_str(&rest[tail..]);
            }
        } else {
            out.push_str(part);
        }
    }
    out
}

#[cfg(any(target_os = "macos", test))]
fn redact_secret_tokens(text: &str) -> String {
    let mut out = text.to_string();
    for prefix in ["npm_", "ghp_", "gho_", "github_pat_"] {
        while let Some(start) = out.find(prefix) {
            let rest = &out[start + prefix.len()..];
            let end = rest
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
                .unwrap_or(rest.len());
            let replace_to = start + prefix.len() + end;
            out.replace_range(start..replace_to, "<redacted>");
        }
    }
    out
}

#[cfg(any(target_os = "macos", test))]
fn action_wire(action: ToolLifecycleAction) -> String {
    match action {
        ToolLifecycleAction::Install => "install".to_string(),
        ToolLifecycleAction::Update => "update".to_string(),
        ToolLifecycleAction::InstallOfficialNpm => "install_official_npm".to_string(),
        ToolLifecycleAction::InstallNative => "install_native".to_string(),
    }
}

fn grok_fail_copy(reason: &str) -> &'static str {
    match reason {
        "source_exhausted" => "官方来源都不可用。",
        "official_source_unreachable" => "暂时无法访问官方来源。",
        "distribution_owner_mismatch" => "当前安装方式与所选操作不一致。",
        "post_install_not_observed" => "安装后未发现可用的 Grok Build。",
        "external_installer_failed" => "官方安装未完成。",
        "external_installer_timed_out" => "官方安装超时。",
        "cancelled" => "操作已取消。",
        _ => "操作未完成。",
    }
}

fn grok_user_facing_failure(reason: &str) -> String {
    format!("Grok Build 未完成。{}", grok_fail_copy(reason))
}

#[cfg(target_os = "macos")]
fn store_stage(
    stage: GrokLifecycleStage,
    action: ToolLifecycleAction,
    owner: Option<GrokDistributionOwner>,
    source_category: Option<&str>,
) {
    store_grok_snapshot(GrokLifecycleSnapshot {
        stage: stage.as_str().to_string(),
        action: action_wire(action),
        owner: owner.map(GrokDistributionOwner::as_str).map(str::to_string),
        reason: None,
        redacted_log: String::new(),
        exit_code: None,
        timed_out: false,
        source_category: source_category.map(str::to_string),
    });
}

#[cfg(any(target_os = "macos", test))]
fn fail_job(
    action: ToolLifecycleAction,
    owner: Option<GrokDistributionOwner>,
    reason: &str,
    detail: &str,
    exit_code: Option<i32>,
    timed_out: bool,
    source_category: Option<&str>,
) -> String {
    let redacted = redact_grok_lifecycle_text(detail);
    store_grok_snapshot(GrokLifecycleSnapshot {
        stage: GrokLifecycleStage::Failed.as_str().to_string(),
        action: action_wire(action),
        owner: owner.map(GrokDistributionOwner::as_str).map(str::to_string),
        reason: Some(reason.to_string()),
        redacted_log: redacted,
        exit_code,
        timed_out,
        source_category: source_category.map(str::to_string),
    });
    grok_user_facing_failure(reason)
}

#[cfg(any(target_os = "macos", test))]
fn succeed_job(
    action: ToolLifecycleAction,
    owner: GrokDistributionOwner,
    detail: &str,
    source_category: Option<&str>,
) {
    store_grok_snapshot(GrokLifecycleSnapshot {
        stage: GrokLifecycleStage::Succeeded.as_str().to_string(),
        action: action_wire(action),
        owner: Some(owner.as_str().to_string()),
        reason: None,
        redacted_log: redact_grok_lifecycle_text(detail),
        exit_code: Some(0),
        timed_out: false,
        source_category: source_category.map(str::to_string),
    });
}

#[cfg(target_os = "macos")]
pub(super) async fn run_macos_grok_lifecycle(
    action: ToolLifecycleAction,
    confirmed_manifest: Option<&super::grok_npm::GrokNpmManifest>,
    confirmed_npm_target: Option<fyagent_user_helper::NpmTargetBinding>,
) -> Result<(), String> {
    store_stage(GrokLifecycleStage::Checking, action, None, None);

    let prepared = tokio::task::spawn_blocking(move || {
        let installs = enumerate_tool_installations("grok");
        let config = read_grok_config_toml();
        grok_plan_from_installs(action, &installs, config.as_deref())
            .map(|plan| (plan, observe_grok_owner(&installs, config.as_deref())))
    })
    .await
    .map_err(|error| format!("tool lifecycle task join error: {error}"))?;

    let (plan, observation) = match prepared {
        Ok(value) => value,
        Err(error) => {
            return Err(fail_job(
                action,
                error.owner,
                error.reason,
                &error.detail,
                None,
                false,
                None,
            ));
        }
    };

    store_stage(
        GrokLifecycleStage::Preflight,
        action,
        observation.owner(),
        None,
    );

    match plan {
        GrokPlan::NativeFresh => run_native_fresh_install(action).await,
        GrokPlan::NativeUpdate { bin_path } => run_native_update(action, bin_path).await,
        GrokPlan::OfficialNpm { bin_path } => {
            run_official_npm(action, bin_path, confirmed_manifest, confirmed_npm_target).await
        }
    }
}

#[cfg(target_os = "macos")]
async fn run_native_fresh_install(action: ToolLifecycleAction) -> Result<(), String> {
    let script = match fetch_official_installer_script().await {
        Ok(bytes) => bytes,
        Err(reason) => {
            return Err(fail_job(
                action,
                Some(GrokDistributionOwner::NativeInternal),
                reason,
                "官方安装脚本不可用。可以使用独立的官方 npm 安装动作，而不是自动切换。",
                None,
                false,
                Some("official_primary"),
            ));
        }
    };

    tokio::task::spawn_blocking(move || execute_native_fresh(action, script))
        .await
        .map_err(|error| format!("tool lifecycle task join error: {error}"))?
}

#[cfg(target_os = "macos")]
async fn fetch_official_installer_script() -> Result<Vec<u8>, &'static str> {
    // This scoped client honors the installer proxy and never follows redirects itself.
    let client = super::grok_npm::metadata_client().ok_or("official_source_unreachable")?;
    tokio::time::timeout(
        GROK_INSTALL_SCRIPT_TIMEOUT,
        download_installer_script(|url| {
            client.get(url).timeout(GROK_INSTALL_SCRIPT_TIMEOUT).send()
        }),
    )
    .await
    .ok()
    .flatten()
    .ok_or("official_source_unreachable")
}

#[cfg(any(target_os = "macos", test))]
async fn download_installer_script<F>(mut send: impl FnMut(url::Url) -> F) -> Option<Vec<u8>>
where
    F: Future<Output = Result<reqwest::Response, reqwest::Error>>,
{
    use reqwest::StatusCode;
    let mut url = url::Url::parse(GROK_INSTALL_SCRIPT_URL).ok()?;
    for _ in 0..=GROK_INSTALL_SCRIPT_MAX_REDIRECTS {
        if !grok_installer_url_is_allowed(&url) {
            return None;
        }
        let mut response = send(url.clone()).await.ok()?;
        match response.status() {
            StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT => {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)?
                    .to_str()
                    .ok()?;
                url = url.join(location).ok()?;
                continue;
            }
            StatusCode::OK => {}
            _ => return None,
        }
        if response
            .content_length()
            .is_some_and(|size| size > GROK_INSTALL_SCRIPT_MAX_BYTES as u64)
        {
            return None;
        }
        let mut script = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > GROK_INSTALL_SCRIPT_MAX_BYTES - script.len() {
                return None;
            }
            script.extend_from_slice(&chunk);
        }
        return script.starts_with(b"#!").then_some(script);
    }
    None
}

#[cfg(target_os = "macos")]
fn execute_native_fresh(action: ToolLifecycleAction, script: Vec<u8>) -> Result<(), String> {
    store_stage(
        GrokLifecycleStage::Executing,
        action,
        Some(GrokDistributionOwner::NativeInternal),
        Some("official_primary"),
    );

    let path = match write_persisted_temp_file("fyagent_grok_install_", ".sh", &script) {
        Ok(path) => path,
        Err(error) => {
            return Err(fail_job(
                action,
                Some(GrokDistributionOwner::NativeInternal),
                "external_installer_failed",
                &error,
                None,
                false,
                Some("official_primary"),
            ));
        }
    };

    let output = run_bash_script(&path, GROK_INSTALLER_TIMEOUT);
    let _ = std::fs::remove_file(&path);
    finish_native_command(
        action,
        GrokDistributionOwner::NativeInternal,
        output,
        Some("official_primary"),
    )
}

#[cfg(target_os = "macos")]
async fn run_native_update(action: ToolLifecycleAction, bin_path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || execute_native_update(action, bin_path))
        .await
        .map_err(|error| format!("tool lifecycle task join error: {error}"))?
}

#[cfg(target_os = "macos")]
fn execute_native_update(action: ToolLifecycleAction, bin_path: String) -> Result<(), String> {
    let before = grok_post_observe();
    let local = before
        .as_ref()
        .ok()
        .and_then(|observed| observed.version.clone());

    store_stage(
        GrokLifecycleStage::Executing,
        action,
        Some(GrokDistributionOwner::NativeInternal),
        Some("native_updater"),
    );

    let check = run_anchored_grok(&bin_path, &["update", "--check"], GROK_CHECK_TIMEOUT);
    let check_output = match check {
        Ok(output) => output,
        Err(error) => {
            let timed_out = error.contains("timed out");
            return Err(fail_job(
                action,
                Some(GrokDistributionOwner::NativeInternal),
                if timed_out {
                    "external_installer_timed_out"
                } else {
                    "official_source_unreachable"
                },
                &error,
                None,
                timed_out,
                Some("native_updater"),
            ));
        }
    };

    if !check_output.status.success() {
        return finish_native_command(
            action,
            GrokDistributionOwner::NativeInternal,
            Ok(check_output),
            Some("native_updater"),
        );
    }

    let combined = format!(
        "{}\n{}",
        decode_command_output(&check_output.stdout),
        decode_command_output(&check_output.stderr)
    );
    let parsed = parse_grok_update_check(&combined, local.as_deref());
    match parsed {
        Ok(GrokCheckResult::AlreadyCurrent { version }) => verify_after_action(
            action,
            GrokDistributionOwner::NativeInternal,
            Some(&format!("already current {version}")),
            Some("native_updater"),
            before.ok(),
        ),
        Ok(GrokCheckResult::UpdateAvailable { version }) => {
            if !version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            {
                return Err(fail_job(
                    action,
                    Some(GrokDistributionOwner::NativeInternal),
                    "official_source_unreachable",
                    "官方检查返回了无法使用的版本号",
                    None,
                    false,
                    Some("native_updater"),
                ));
            }
            let update = run_anchored_grok(
                &bin_path,
                &["update", "--version", &version],
                GROK_UPDATE_TIMEOUT,
            );
            finish_native_command(
                action,
                GrokDistributionOwner::NativeInternal,
                update,
                Some("native_updater"),
            )
        }
        Err(reason) => Err(fail_job(
            action,
            Some(GrokDistributionOwner::NativeInternal),
            reason,
            &redact_grok_lifecycle_text(&combined),
            check_output.status.code(),
            false,
            Some("native_updater"),
        )),
    }
}

#[cfg(target_os = "macos")]
async fn run_official_npm(
    action: ToolLifecycleAction,
    bin_path: Option<String>,
    confirmed_manifest: Option<&super::grok_npm::GrokNpmManifest>,
    confirmed_npm_target: Option<fyagent_user_helper::NpmTargetBinding>,
) -> Result<(), String> {
    let is_update = matches!(action, ToolLifecycleAction::Update);
    if is_update && bin_path.is_none() {
        return Err(fail_job(
            action,
            Some(GrokDistributionOwner::OfficialNpm),
            "post_install_not_observed",
            "未找到可锚定的 npm，不能用 PATH 上的 npm 做更新",
            None,
            false,
            Some("official_npm"),
        ));
    }

    let manifest = match confirmed_manifest {
        Some(manifest) => manifest.clone(),
        None => {
            match super::grok_npm::resolve_published_manifest(
                fyagent_user_helper::grok_npm::OfficialNpmTool::Grok,
            )
            .await
            {
                Ok(manifest) => manifest,
                Err(_) => {
                    return Err(fail_job(
                        action,
                        Some(GrokDistributionOwner::OfficialNpm),
                        "official_source_unreachable",
                        "暂时无法读取官方 npm 最新版本",
                        None,
                        false,
                        Some("official_npm"),
                    ));
                }
            }
        }
    };

    let matching = super::grok_npm::registries_matching_manifest(&manifest).await;
    if matching.is_empty() {
        return Err(fail_job(
            action,
            Some(GrokDistributionOwner::OfficialNpm),
            "source_exhausted",
            "官方 npm 镜像都未能提供匹配的版本",
            None,
            false,
            Some("official_npm"),
        ));
    }

    tokio::task::spawn_blocking(move || {
        execute_official_npm(action, bin_path, manifest, matching, confirmed_npm_target)
    })
    .await
    .map_err(|error| format!("tool lifecycle task join error: {error}"))?
}

#[cfg(target_os = "macos")]
fn execute_official_npm(
    action: ToolLifecycleAction,
    bin_path: Option<String>,
    manifest: super::grok_npm::GrokNpmManifest,
    registries: Vec<fyagent_user_helper::GrokNpmRegistry>,
    confirmed_npm_target: Option<fyagent_user_helper::NpmTargetBinding>,
) -> Result<(), String> {
    let target_version = manifest.version().to_string();
    let before = grok_post_observe().ok();
    if let Some(local) = before
        .as_ref()
        .and_then(|observed| observed.version.as_deref())
    {
        if fyagent_user_helper::grok_npm::version_is_at_least(local, &target_version) {
            succeed_job(
                action,
                GrokDistributionOwner::OfficialNpm,
                &format!("already current {local}"),
                Some("official_npm"),
            );
            return Ok(());
        }
    }

    store_stage(
        GrokLifecycleStage::Executing,
        action,
        Some(GrokDistributionOwner::OfficialNpm),
        Some("official_npm"),
    );

    let is_update = matches!(action, ToolLifecycleAction::Update);
    if is_update
        && bin_path
            .as_deref()
            .and_then(|path| super::anchored_npm_command(path, "--version"))
            .is_none()
    {
        return Err(fail_job(
            action,
            Some(GrokDistributionOwner::OfficialNpm),
            "post_install_not_observed",
            "未找到可锚定的 npm，不能用 PATH 上的 npm 做更新",
            None,
            false,
            Some("official_npm"),
        ));
    }

    let npm_major = detect_npm_major(bin_path.as_deref());
    let mut last_detail = String::from("官方 npm 安装未完成");
    for registry in registries {
        let Ok(mut plan) = super::grok_npm::plan_for_registry(
            &manifest,
            registry,
            npm_major.is_some_and(fyagent_user_helper::grok_npm::npm_major_allows_scripts),
        ) else {
            continue;
        };
        if let Some(target) = confirmed_npm_target.clone() {
            plan = plan.with_npm_target(target);
        }
        let output = run_npm_install_plan(bin_path.as_deref(), &plan);
        match output {
            Ok(output) if output.status.success() => {
                if grok_version_matches_target(&target_version) {
                    return finish_native_command(
                        action,
                        GrokDistributionOwner::OfficialNpm,
                        Ok(output),
                        Some("official_npm"),
                    );
                }
                last_detail = format!(
                    "grok --version 与目标版本 {} 不一致\n{}\n{}",
                    target_version,
                    decode_command_output(&output.stdout),
                    decode_command_output(&output.stderr)
                );
            }
            Ok(output) => {
                last_detail = format!(
                    "{}\n{}",
                    decode_command_output(&output.stdout),
                    decode_command_output(&output.stderr)
                );
            }
            Err(error) => last_detail = error,
        }
    }

    let _ = before;
    Err(fail_job(
        action,
        Some(GrokDistributionOwner::OfficialNpm),
        "source_exhausted",
        &last_detail,
        None,
        false,
        Some("official_npm"),
    ))
}

#[cfg(target_os = "macos")]
fn detect_npm_major(bin_path: Option<&str>) -> Option<u32> {
    super::npm_runtime::npm_major(bin_path)
}

#[cfg(target_os = "macos")]
fn run_npm_install_plan(
    bin_path: Option<&str>,
    plan: &fyagent_user_helper::GrokNpmInstallPlan,
) -> Result<std::process::Output, String> {
    super::npm_runtime::install(
        fyagent_user_helper::grok_npm::OfficialNpmTool::Grok,
        bin_path,
        plan,
    )
}

#[cfg(target_os = "macos")]
fn grok_version_matches_target(target: &str) -> bool {
    grok_post_observe()
        .ok()
        .and_then(|observed| observed.version)
        .is_some_and(|version| {
            fyagent_user_helper::grok::parse_normalized_version(&version).as_deref() == Some(target)
                || version == target
        })
}

#[cfg(target_os = "macos")]
struct GrokObservation {
    version: Option<String>,
    owner: GrokOwnerObservation,
    runnable: bool,
}

#[cfg(target_os = "macos")]
fn grok_post_observe() -> Result<GrokObservation, String> {
    let installs = enumerate_tool_installations("grok");
    let owner = observe_grok_owner(&installs, read_grok_config_toml().as_deref());
    let default = default_install(&installs);
    Ok(GrokObservation {
        version: default.and_then(|install| install.version.clone()),
        owner,
        runnable: default.is_some_and(|install| install.runnable),
    })
}

#[cfg(target_os = "macos")]
fn finish_native_command(
    action: ToolLifecycleAction,
    expected_owner: GrokDistributionOwner,
    output: Result<std::process::Output, String>,
    source_category: Option<&str>,
) -> Result<(), String> {
    match output {
        Err(error) => {
            let timed_out = error.contains("timed out");
            Err(fail_job(
                action,
                Some(expected_owner),
                if timed_out {
                    "external_installer_timed_out"
                } else {
                    "external_installer_failed"
                },
                &error,
                None,
                timed_out,
                source_category,
            ))
        }
        Ok(output) => {
            let combined = format!(
                "{}\n{}",
                decode_command_output(&output.stdout),
                decode_command_output(&output.stderr)
            );
            if !output.status.success() {
                return Err(fail_job(
                    action,
                    Some(expected_owner),
                    "external_installer_failed",
                    &combined,
                    output.status.code(),
                    false,
                    source_category,
                ));
            }
            verify_after_action(
                action,
                expected_owner,
                Some(&combined),
                source_category,
                None,
            )
        }
    }
}

#[cfg(target_os = "macos")]
fn verify_after_action(
    action: ToolLifecycleAction,
    expected_owner: GrokDistributionOwner,
    log: Option<&str>,
    source_category: Option<&str>,
    previous: Option<GrokObservation>,
) -> Result<(), String> {
    store_stage(
        GrokLifecycleStage::Verifying,
        action,
        Some(expected_owner),
        source_category,
    );

    let observed = match grok_post_observe() {
        Ok(observed) if observed.runnable && observed.version.is_some() => observed,
        Ok(_) | Err(_) => {
            let preserved = previous
                .as_ref()
                .and_then(|before| before.version.as_deref())
                .unwrap_or("previous");
            return Err(fail_job(
                action,
                Some(expected_owner),
                "post_install_not_observed",
                &format!(
                    "安装后无法确认 Grok Build 是否可用。请刷新安装状态并检查原版本（{preserved}）。\n{}",
                    log.unwrap_or("")
                ),
                None,
                false,
                source_category,
            ));
        }
    };

    if observed.owner.owner() != Some(expected_owner)
        && observed.owner != GrokOwnerObservation::Absent
    {
        return Err(fail_job(
            action,
            Some(expected_owner),
            "distribution_owner_mismatch",
            "安装后的分发方式与本次选择不一致",
            None,
            false,
            source_category,
        ));
    }

    succeed_job(
        action,
        expected_owner,
        &format!("version {}", observed.version.unwrap_or_default()),
        source_category,
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn grok_args_are_closed(args: &[&str]) -> bool {
    args.iter().all(|arg| {
        !arg.is_empty()
            && arg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    })
}

#[cfg(target_os = "macos")]
fn validate_anchored_grok_bin(path: &str) -> Result<&Path, String> {
    let path = Path::new(path);
    if !path.is_absolute() || path.as_os_str().is_empty() {
        return Err("未找到可锚定的 Grok Build 安装".to_string());
    }
    if path.file_name().and_then(|name| name.to_str()) != Some("grok") {
        return Err("未找到可锚定的 Grok Build 安装".to_string());
    }
    let meta = std::fs::symlink_metadata(path)
        .map_err(|_| "未找到可锚定的 Grok Build 安装".to_string())?;
    if meta.is_dir() {
        return Err("未找到可锚定的 Grok Build 安装".to_string());
    }
    Ok(path)
}

#[cfg(target_os = "macos")]
fn run_anchored_grok(
    bin_path: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<std::process::Output, String> {
    use std::process::{Command, Stdio};

    if !grok_args_are_closed(args) {
        return Err("Invalid tool command arguments".to_string());
    }
    let path = validate_anchored_grok_bin(bin_path)?;
    let mut cmd = Command::new(path);
    cmd.args(args)
        .current_dir(crate::config::get_home_dir())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path_value) = grok_execution_path() {
        cmd.env("PATH", path_value);
    }
    isolate_child_process_group(&mut cmd);
    let child = cmd
        .spawn()
        .map_err(|error| format!("启动 Grok Build 失败: {error}"))?;
    wait_child_output_with_limit(
        child,
        CommandDeadline::from_timeout(Some(timeout)),
        Some(GROK_OUTPUT_LIMIT),
    )
}

#[cfg(target_os = "macos")]
fn run_bash_script(path: &Path, timeout: Duration) -> Result<std::process::Output, String> {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("设置安装脚本权限失败: {error}"))?;

    let mut cmd = Command::new("/bin/bash");
    cmd.arg(path)
        .current_dir(crate::config::get_home_dir())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path_value) = grok_execution_path() {
        cmd.env("PATH", path_value);
    }
    isolate_child_process_group(&mut cmd);
    let child = cmd
        .spawn()
        .map_err(|error| format!("启动官方安装脚本失败: {error}"))?;
    wait_child_output_with_limit(
        child,
        CommandDeadline::from_timeout(Some(timeout)),
        Some(GROK_OUTPUT_LIMIT),
    )
}

#[cfg(target_os = "windows")]
pub(super) async fn run_windows_grok_helper_lifecycle(
    action: ToolLifecycleAction,
    confirmed_manifest: Option<&super::grok_npm::GrokNpmManifest>,
    confirmed_npm_target: Option<fyagent_user_helper::NpmTargetBinding>,
) -> Result<(), String> {
    let (tool_action, expected_owner) = grok_helper_request(action);
    let plans =
        windows_npm_plans_for_action(action, confirmed_manifest, confirmed_npm_target).await;
    let requires_npm_plan = matches!(
        action,
        ToolLifecycleAction::Install | ToolLifecycleAction::InstallOfficialNpm
    );
    tokio::task::spawn_blocking(move || {
        let context = crate::windows_runtime::require_interactive_user_context();
        if requires_npm_plan && plans.is_empty() {
            return Err("官方 npm 镜像都未能提供匹配的版本".to_string());
        }
        if plans.is_empty() {
            return crate::codex_desktop::platform::windows::run_grok_tool_operation(
                context,
                tool_action,
                expected_owner,
                None,
            )
            .map(|_| ())
            .map_err(|error| map_grok_helper_error(tool_action, error));
        }
        run_grok_registry_attempts(plans.into_iter().map(|plan| {
            crate::codex_desktop::platform::windows::run_grok_tool_operation(
                context,
                tool_action,
                expected_owner,
                Some(plan),
            )
            .map(|_| ())
        }))
        .map_err(|error| map_grok_helper_error(tool_action, error))
    })
    .await
    .map_err(|error| format!("tool lifecycle task join error: {error}"))?
}

#[cfg(any(target_os = "windows", test))]
fn run_grok_registry_attempts(
    mut attempts: impl Iterator<Item = Result<(), crate::codex_desktop::error::InstallerError>>,
) -> Result<(), crate::codex_desktop::error::InstallerError> {
    let mut result = attempts.next().expect("at least one plan");
    while let Err(error) = &result {
        if error.to_dto().details.platform_error_code.as_deref()
            != Some("grok_tool_execution_failed")
        {
            break;
        }
        let Some(next) = attempts.next() else { break };
        result = next;
    }
    result
}

#[cfg(target_os = "windows")]
async fn windows_npm_plans_for_action(
    action: ToolLifecycleAction,
    confirmed_manifest: Option<&super::grok_npm::GrokNpmManifest>,
    confirmed_npm_target: Option<fyagent_user_helper::NpmTargetBinding>,
) -> Vec<fyagent_user_helper::GrokNpmInstallPlan> {
    if matches!(action, ToolLifecycleAction::InstallNative)
        || matches!(
            grok_helper_request(action).0,
            fyagent_user_helper::GrokToolAction::Observe
        )
    {
        return Vec::new();
    }
    let manifest = match confirmed_manifest {
        Some(manifest) => manifest.clone(),
        None => {
            let Ok(manifest) = super::grok_npm::resolve_published_manifest(
                fyagent_user_helper::grok_npm::OfficialNpmTool::Grok,
            )
            .await
            else {
                return Vec::new();
            };
            manifest
        }
    };
    let matching = super::grok_npm::registries_matching_manifest(&manifest).await;
    matching
        .into_iter()
        .filter_map(|registry| {
            super::grok_npm::plan_for_registry(&manifest, registry, false)
                .ok()
                .map(|plan| match confirmed_npm_target.clone() {
                    Some(target) => plan.with_npm_target(target),
                    None => plan,
                })
        })
        .collect()
}

#[cfg(target_os = "windows")]
pub(super) async fn windows_live_npm_install_commands() -> Vec<String> {
    windows_npm_plans_for_action(ToolLifecycleAction::Install, None, None)
        .await
        .iter()
        .map(super::grok_npm::command_for_plan)
        .collect()
}

#[cfg(target_os = "windows")]
pub(super) async fn observe_windows_grok_via_helper(
) -> Result<fyagent_user_helper::ToolOperationResult, String> {
    tokio::task::spawn_blocking(|| {
        let context = crate::windows_runtime::require_interactive_user_context();
        crate::codex_desktop::platform::windows::run_grok_tool_operation(
            context,
            fyagent_user_helper::GrokToolAction::Observe,
            None,
            None,
        )
        .map_err(|error| map_grok_helper_error(fyagent_user_helper::GrokToolAction::Observe, error))
    })
    .await
    .map_err(|error| format!("tool observe task join error: {error}"))?
}

#[cfg(target_os = "windows")]
fn grok_helper_request(
    action: ToolLifecycleAction,
) -> (
    fyagent_user_helper::GrokToolAction,
    Option<fyagent_user_helper::GrokOwner>,
) {
    match action {
        ToolLifecycleAction::Install => (fyagent_user_helper::GrokToolAction::Install, None),
        ToolLifecycleAction::InstallOfficialNpm => (
            fyagent_user_helper::GrokToolAction::Install,
            Some(fyagent_user_helper::GrokOwner::Npm),
        ),
        ToolLifecycleAction::InstallNative => (
            fyagent_user_helper::GrokToolAction::Install,
            Some(fyagent_user_helper::GrokOwner::Native),
        ),
        ToolLifecycleAction::Update => (fyagent_user_helper::GrokToolAction::Update, None),
    }
}

#[cfg(any(target_os = "windows", test))]
fn map_grok_helper_error(
    action: fyagent_user_helper::GrokToolAction,
    error: crate::codex_desktop::error::InstallerError,
) -> String {
    use fyagent_user_helper::HelperErrorCode;
    match error.to_dto().details.platform_error_code.as_deref() {
        code if super::windows_helper_left_state_unconfirmed(action, error.code(), code) => {
            super::WINDOWS_HELPER_UNCONFIRMED_MESSAGE
        }
        Some("grok_tool_host_missing") => HelperErrorCode::ToolHostMissing.redacted_message(),
        Some("grok_tool_timed_out") => HelperErrorCode::ToolTimedOut.redacted_message(),
        Some("grok_tool_output_limit") => HelperErrorCode::ToolOutputLimit.redacted_message(),
        Some("grok_tool_owner_mismatch") => HelperErrorCode::ToolOwnerMismatch.redacted_message(),
        Some("grok_tool_not_detected") => HelperErrorCode::ToolNotDetected.redacted_message(),
        Some("grok_tool_execution_failed") => {
            HelperErrorCode::ToolExecutionFailed.redacted_message()
        }
        Some("insufficient_disk_space") => {
            HelperErrorCode::InsufficientDiskSpace.redacted_message()
        }
        Some("tool_candidate_conflict") => {
            HelperErrorCode::ToolCandidateConflict.redacted_message()
        }
        Some("tool_target_changed") => HelperErrorCode::ToolTargetChanged.redacted_message(),
        _ => "Grok Build is unavailable for the current Windows user.",
    }
    .to_owned()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::codex_desktop::error::{InstallerError, InstallerErrorCode};
    use fyagent_user_helper::GrokToolAction;

    pub(in crate::services::tooling) fn probe_failure(
        error: InstallerError,
    ) -> super::super::ToolVersion {
        super::super::ToolVersion::failed_windows_probe(
            "grok",
            map_grok_helper_error(GrokToolAction::Observe, error),
        )
    }

    #[test]
    fn registry_retry_preserves_the_first_non_execution_failure() {
        for code in [
            "helper_launch_pending",
            "helper_pipe_interrupted",
            "helper_quarantined",
            "grok_tool_timed_out",
            "agent_installer_user_cancelled",
            "insufficient_disk_space",
            "tool_target_changed",
            "grok_tool_owner_mismatch",
            "tool_permission_denied",
        ] {
            let mut attempts = [
                "grok_tool_execution_failed",
                code,
                "helper_launch_not_invoked",
            ]
            .into_iter()
            .map(|reason| {
                Err(
                    InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
                        .with_platform_error_code(reason),
                )
            });
            let error = run_grok_registry_attempts(&mut attempts).unwrap_err();
            assert_eq!(
                error.to_dto().details.platform_error_code.as_deref(),
                Some(code)
            );
            assert_eq!(attempts.len(), 1);
        }
    }

    #[test]
    fn registry_retry_stops_after_success() {
        let execution_failure = InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
            .with_platform_error_code("grok_tool_execution_failed");
        let mut attempts = [Err(execution_failure), Ok(()), Ok(())].into_iter();
        run_grok_registry_attempts(&mut attempts).unwrap();
        assert_eq!(attempts.len(), 1);
    }

    #[test]
    fn timed_out_observation_is_not_a_failed_install() {
        let error = InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
            .with_platform_error_code("grok_tool_timed_out");
        assert_eq!(
            probe_failure(error).error(),
            Some(super::super::WINDOWS_HELPER_UNCONFIRMED_MESSAGE)
        );
    }

    #[test]
    fn interrupted_write_keeps_lifecycle_failure() {
        for code in [
            "helper_launch_pending",
            "helper_pipe_interrupted",
            "helper_handshake_interrupted",
            "helper_quarantined",
            "grok_tool_timed_out",
        ] {
            for action in [GrokToolAction::Install, GrokToolAction::Update] {
                let error = InstallerError::new(InstallerErrorCode::WindowsDeploymentFailed)
                    .with_platform_error_code(code);
                assert_ne!(
                    map_grok_helper_error(action, error),
                    super::super::WINDOWS_HELPER_UNCONFIRMED_MESSAGE
                );
            }
        }
    }

    fn install(path: &str, real: &str, source: &str, is_default: bool) -> ToolInstallation {
        ToolInstallation {
            path: path.to_string(),
            version: Some("1.0.5".to_string()),
            runnable: true,
            error: None,
            source: source.to_string(),
            is_path_default: is_default,
            real: PathBuf::from(real),
        }
    }

    #[test]
    fn characterization_native_layout_is_internal_owner() {
        let installs = [install(
            "/Users/me/.grok/bin/grok",
            "/Users/me/.grok/downloads/grok-macos-aarch64",
            "system",
            true,
        )];
        assert_eq!(
            observe_grok_owner(&installs, Some("[cli]\ninstaller = \"internal\"\n")),
            GrokOwnerObservation::NativeInternal
        );
    }

    #[test]
    fn npm_layout_is_official_npm_owner() {
        let installs = [install(
            "/Users/me/.nvm/versions/node/v22.14.0/bin/grok",
            "/Users/me/.nvm/versions/node/v22.14.0/lib/node_modules/@xai-official/grok/bin/grok",
            "nvm",
            true,
        )];
        assert_eq!(
            observe_grok_owner(&installs, None),
            GrokOwnerObservation::OfficialNpm
        );
    }

    #[test]
    fn native_layout_with_npm_installer_config_stays_npm_owner() {
        let installs = [install(
            "/Users/me/.grok/bin/grok",
            "/Users/me/.grok/bin/grok",
            "system",
            true,
        )];
        assert_eq!(
            observe_grok_owner(&installs, Some("[cli]\ninstaller = \"npm\"\n")),
            GrokOwnerObservation::OfficialNpm
        );
    }

    #[test]
    fn mixed_installs_follow_path_default() {
        let installs = [
            install(
                "/Users/me/.grok/bin/grok",
                "/Users/me/.grok/downloads/grok-macos-aarch64",
                "system",
                true,
            ),
            install(
                "/Users/me/.nvm/versions/node/v22.14.0/bin/grok",
                "/Users/me/.nvm/versions/node/v22.14.0/lib/node_modules/@xai-official/grok/bin/grok",
                "nvm",
                false,
            ),
        ];
        assert_eq!(
            observe_grok_owner(&installs, Some("[cli]\ninstaller = \"internal\"\n")),
            GrokOwnerObservation::NativeInternal
        );
    }

    #[test]
    fn mixed_installs_without_path_default_are_ambiguous() {
        let installs = [
            install(
                "/Users/me/.grok/bin/grok",
                "/Users/me/.grok/downloads/grok-macos-aarch64",
                "system",
                false,
            ),
            install(
                "/Users/me/.nvm/versions/node/v22.14.0/bin/grok",
                "/Users/me/.nvm/versions/node/v22.14.0/lib/node_modules/@xai-official/grok/bin/grok",
                "nvm",
                false,
            ),
        ];
        assert_eq!(
            observe_grok_owner(&installs, Some("[cli]\ninstaller = \"internal\"\n")),
            GrokOwnerObservation::Ambiguous
        );
    }

    #[test]
    fn native_failure_plan_does_not_switch_to_npm() {
        let installs = [install(
            "/Users/me/.grok/bin/grok",
            "/Users/me/.grok/downloads/grok-macos-aarch64",
            "system",
            true,
        )];
        let plan = grok_plan_from_installs(
            ToolLifecycleAction::Update,
            &installs,
            Some("[cli]\ninstaller = \"internal\"\n"),
        )
        .expect("native update plan");
        assert_eq!(
            plan,
            GrokPlan::NativeUpdate {
                bin_path: "/Users/me/.grok/bin/grok".to_string()
            }
        );
        assert!(
            grok_plan_from_installs(
                ToolLifecycleAction::InstallOfficialNpm,
                &installs,
                Some("[cli]\ninstaller = \"internal\"\n"),
            )
            .is_ok(),
            "explicit npm remains a separate action"
        );
    }

    #[test]
    fn default_absent_install_uses_official_npm() {
        let plan = grok_plan_from_installs(ToolLifecycleAction::Install, &[], None)
            .expect("default install");
        assert_eq!(plan, GrokPlan::OfficialNpm { bin_path: None });
        let native = grok_plan_from_installs(ToolLifecycleAction::InstallNative, &[], None)
            .expect("explicit native");
        assert_eq!(plan_kind_name(&native), "native");
    }

    fn plan_kind_name(plan: &GrokPlan) -> &'static str {
        match plan {
            GrokPlan::NativeFresh => "native",
            GrokPlan::NativeUpdate { .. } => "native-update",
            GrokPlan::OfficialNpm { .. } => "npm",
        }
    }

    #[test]
    fn default_install_does_not_convert_existing_npm() {
        let installs = [install(
            "/Users/me/.nvm/versions/node/v22.14.0/bin/grok",
            "/Users/me/.nvm/versions/node/v22.14.0/lib/node_modules/@xai-official/grok/bin/grok",
            "nvm",
            true,
        )];
        let error = grok_plan_from_installs(ToolLifecycleAction::Install, &installs, None)
            .expect_err("must not convert npm to native");
        assert_eq!(error.reason, "distribution_owner_mismatch");
    }

    #[test]
    fn update_without_install_does_not_silently_install_npm() {
        let error = grok_plan_from_installs(ToolLifecycleAction::Update, &[], None)
            .expect_err("update must not invent an npm install");
        assert_eq!(error.reason, "post_install_not_observed");
    }

    #[test]
    fn parse_update_check_freezes_newer_version() {
        let parsed =
            parse_grok_update_check("Update available: 1.0.6 (current 1.0.5)\n", Some("1.0.5"))
                .expect("parse");
        assert_eq!(
            parsed,
            GrokCheckResult::UpdateAvailable {
                version: "1.0.6".to_string()
            }
        );
    }

    #[test]
    fn parse_update_check_already_current() {
        let parsed =
            parse_grok_update_check("grok 1.0.5 is up to date\n", Some("1.0.5")).expect("parse");
        assert_eq!(
            parsed,
            GrokCheckResult::AlreadyCurrent {
                version: "1.0.5".to_string()
            }
        );
    }

    #[test]
    fn parse_update_check_rejects_empty() {
        assert_eq!(
            parse_grok_update_check("   ", None),
            Err("official_source_unreachable")
        );
    }

    #[test]
    fn installer_url_allows_only_https_xai() {
        assert!(grok_installer_url_is_allowed(
            &url::Url::parse("https://x.ai/cli/install.sh").expect("url")
        ));
        assert!(!grok_installer_url_is_allowed(
            &url::Url::parse("http://x.ai/cli/install.sh").expect("url")
        ));
        assert!(!grok_installer_url_is_allowed(
            &url::Url::parse(
                "https://storage.googleapis.com/grok-build-public-artifacts/install.sh"
            )
            .expect("url")
        ));
        assert!(!grok_installer_url_is_allowed(
            &url::Url::parse("https://example.com/install.sh").expect("url")
        ));
    }

    #[tokio::test]
    async fn installer_resolves_relative_hops_at_the_last_allowed_host() {
        let script = download_installer_script(|url| {
            let response = match url.as_str() {
                GROK_INSTALL_SCRIPT_URL => http::Response::builder()
                    .status(301)
                    .header(
                        http::header::LOCATION,
                        "https://cdn.x.ai:443/releases/current",
                    )
                    .body(""),
                "https://cdn.x.ai/releases/current" => http::Response::builder()
                    .status(302)
                    .header(http::header::LOCATION, "install.sh")
                    .body(""),
                "https://cdn.x.ai/releases/install.sh" => {
                    http::Response::builder().body("#!/bin/sh\n")
                }
                _ => panic!("unexpected installer destination"),
            };
            std::future::ready(Ok(response.unwrap().into()))
        })
        .await;
        assert_eq!(script.unwrap(), b"#!/bin/sh\n");
    }

    #[tokio::test]
    async fn installer_rejects_unsafe_intermediate_redirects_before_sending() {
        for location in [
            "http://x.ai/install.sh",
            "https://x.ai:8443/install.sh",
            "https://x.ai.example.org/",
            "https://user@cdn.x.ai/",
        ] {
            let mut calls = 0;
            let script = download_installer_script(|_| {
                calls += 1;
                let target = match calls {
                    1 => "https://cdn.x.ai:443/scripts/first",
                    2 => location,
                    _ => panic!("attempted a forbidden redirect"),
                };
                let response = http::Response::builder()
                    .status(302)
                    .header(http::header::LOCATION, target)
                    .body("")
                    .unwrap();
                std::future::ready(Ok(response.into()))
            })
            .await;
            assert!(script.is_none());
            assert_eq!(calls, 2);
        }
    }

    #[tokio::test]
    async fn installer_bounds_relative_redirect_loops() {
        let mut calls = 0;
        let script = download_installer_script(|_| {
            calls += 1;
            assert!(calls <= GROK_INSTALL_SCRIPT_MAX_REDIRECTS + 1);
            let response = http::Response::builder()
                .status(307)
                .header(http::header::LOCATION, "install.sh")
                .body("")
                .unwrap();
            std::future::ready(Ok(response.into()))
        })
        .await;
        assert!(script.is_none());
        assert_eq!(calls, GROK_INSTALL_SCRIPT_MAX_REDIRECTS + 1);
    }

    #[tokio::test]
    async fn installer_stops_polling_on_the_first_oversize_chunk() {
        for extra in [0, 1] {
            let script = download_installer_script(|_| {
                let chunks = [
                    b"#!".to_vec(),
                    vec![b'x'; GROK_INSTALL_SCRIPT_MAX_BYTES - 2 + extra],
                ]
                .into_iter()
                .map(Ok::<_, std::io::Error>)
                .chain(std::iter::from_fn(move || {
                    assert_eq!(extra, 0, "read past the size limit");
                    None
                }));
                let body = reqwest::Body::wrap_stream(futures::stream::iter(chunks));
                std::future::ready(Ok(http::Response::new(body).into()))
            })
            .await;
            assert_eq!(
                script.map(|s| s.len()),
                (extra == 0).then_some(GROK_INSTALL_SCRIPT_MAX_BYTES)
            );
        }
    }

    #[tokio::test]
    async fn installer_discards_a_script_when_the_stream_is_interrupted() {
        let script = download_installer_script(|_| {
            let chunks = [
                Ok(b"#!/bin/sh".as_slice()),
                Err(std::io::Error::other("interrupted")),
            ];
            let body = reqwest::Body::wrap_stream(futures::stream::iter(chunks));
            std::future::ready(Ok(http::Response::new(body).into()))
        })
        .await;
        assert!(script.is_none());
    }

    #[tokio::test]
    async fn installer_rejects_non_script_and_partial_responses() {
        for (status, body) in [(200u16, ""), (200, "not a script"), (206, "#!/bin/sh")] {
            let script = download_installer_script(|_| {
                let response = http::Response::builder().status(status).body(body).unwrap();
                std::future::ready(Ok(response.into()))
            })
            .await;
            assert!(script.is_none());
        }
    }

    #[test]
    fn redaction_hides_home_query_and_tokens() {
        let home = crate::config::get_home_dir();
        let raw = format!(
            "downloading https://x.ai/cli/install.sh?token=secret npm_abc123DEF from {}/.grok/bin",
            home.display()
        );
        let redacted = redact_grok_lifecycle_text(&raw);
        assert!(!redacted.contains("secret"), "{redacted}");
        assert!(!redacted.contains("npm_abc123DEF"), "{redacted}");
        assert!(
            !redacted.contains(&home.to_string_lossy().into_owned()),
            "{redacted}"
        );
        assert!(
            redacted.contains('~') || redacted.contains("<redacted>"),
            "{redacted}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn renderer_facing_grok_errors_omit_registry_urls_and_npm_commands() {
        let message = fail_job(
            ToolLifecycleAction::Install,
            Some(GrokDistributionOwner::OfficialNpm),
            "source_exhausted",
            "npm i -g @xai-official/grok@1.0.13 --registry=https://mirrors.tencent.com/npm/\nERR!",
            Some(1),
            false,
            Some("official_npm"),
        );
        assert!(message.contains("官方来源都不可用"));
        assert!(!message.contains("https://"));
        assert!(!message.contains("--registry"));
        assert!(!message.contains("npm i"));
        assert!(!message.contains("mirrors.tencent.com"));
        let error = last_grok_lifecycle_error().expect("renderer error");
        assert!(!error.contains("https://"));
        assert!(!error.contains("npm i"));
        let stored = last_grok_lifecycle_snapshot().expect("snapshot");
        assert!(stored.redacted_log().contains("npm i -g"));
    }

    #[test]
    #[serial_test::serial]
    fn failed_snapshot_is_terminal_and_persists() {
        let message = fail_job(
            ToolLifecycleAction::Update,
            Some(GrokDistributionOwner::NativeInternal),
            "source_exhausted",
            "exit 1 from official updater",
            Some(1),
            false,
            Some("native_updater"),
        );
        assert!(message.contains("官方来源都不可用"));
        assert!(!message.contains("source_exhausted"));
        assert!(!message.contains("exit 1 from official updater"));
        let stored = last_grok_lifecycle_snapshot().expect("snapshot");
        assert_eq!(stored.stage(), "failed");
        assert_eq!(stored.reason(), Some("source_exhausted"));
        assert_eq!(stored.owner(), Some(GROK_DISTRIBUTION_NATIVE));
        assert!(!stored.redacted_log().is_empty());
        assert!(!stored.timed_out());
        assert!(GrokLifecycleStage::Failed.is_terminal());
        assert!(GrokLifecycleStage::Cancelled.is_terminal());
        assert_eq!(GrokLifecycleStage::Cancelled.as_str(), "cancelled");
        assert_eq!(
            last_grok_lifecycle_error().as_deref(),
            Some(message.as_str())
        );
        succeed_job(
            ToolLifecycleAction::Update,
            GrokDistributionOwner::NativeInternal,
            "updated",
            Some("native_updater"),
        );
        assert_eq!(last_grok_lifecycle_error(), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn anchored_grok_rejects_relative_and_wrong_names() {
        assert!(validate_anchored_grok_bin("grok").is_err());
        assert!(validate_anchored_grok_bin("/tmp/not-grok").is_err());
        assert!(validate_anchored_grok_bin("").is_err());
    }
}
