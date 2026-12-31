//! Orchestration for the Codex desktop installer.
//!
//! This layer deliberately owns no Tauri state and accepts no installer paths,
//! URLs, scopes, identities, or checksum values from IPC. It coordinates the
//! already-constrained core adapters and exposes only the fixed V1 operations
//! that the Tauri command shell delegates to.

mod install_confirmation;
mod restart_plan;
use install_confirmation::PendingInstallConfirmation;
pub use install_confirmation::{CodexInstallPreflight, ConfirmedStartInstallRequest};

use std::{
    collections::HashMap,
    panic::AssertUnwindSafe,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use chrono::Utc;
use futures::FutureExt;

use crate::codex_desktop::{
    cancellation::{cancellation_error, NeverCancelled},
    download::{download_release, DownloadProgressSink, DownloadProgressUpdate, HttpTransport},
    error::{InstallerError, InstallerErrorCode},
    jobs::{
        JobCancellation, JobEventSink, JobStore, ProcessLifecycleClaim, ProcessLifecycleTransition,
    },
    platform::{
        installed_application_has_operational_shape, CodexDesktopPlatform,
        PlatformProgressReporter, PlatformProgressSink, RestartCandidateInspection,
        RuntimeInspection, TrustedInstallationCandidate,
    },
    source::{CacheMode, ReleaseSource},
    temp::{JobTempDir, JobTempRoot},
    types::{
        CodexDesktopManualRestartReason, CodexDesktopRestartOutcome, CodexDesktopRuntimeAmbiguity,
        CodexDesktopRuntimeStatus, CpuArchitecture, DesktopPlatform, InstallResult,
        InstalledApplication, InstallerWarningCode, JobProgress, JobSnapshot, JobStage,
        LocalInstallStatus, ProgressPhase, ReleaseDescriptor, RemoteReleaseStatus,
        StartInstallRequest, UnsupportedReason,
    },
    verify::{ensure_required_disk_space, DiskSpaceProbe},
};

#[cfg(test)]
use crate::codex_desktop::platform::TrustedRuntimeInstance;

use self::restart_plan::{RestartInstallationRuntime, RestartPlan};

/// Fixed event name used by the Tauri integration adapter.
pub const JOB_UPDATED_EVENT: &str = "codex-desktop-installer://job-updated";

const PROGRESS_MINIMUM_INTERVAL: Duration = Duration::from_millis(100);
const PROGRESS_MINIMUM_BYTE_DELTA: u64 = 1024 * 1024;
const RESTART_CLOSE_TIMEOUT: Duration = Duration::from_secs(8);
const RESTART_LAUNCH_VERIFY_TIMEOUT: Duration = Duration::from_secs(15);
const RESTART_POLL_INTERVAL: Duration = Duration::from_millis(200);
const RESTART_CAPABILITY_TTL: Duration = Duration::from_secs(120);

/// Time boundary for deterministic service tests and complete job snapshots.
pub trait InstallerClock: Send + Sync {
    fn now_rfc3339(&self) -> String;
}

#[derive(Debug, Default)]
struct SystemInstallerClock;

impl InstallerClock for SystemInstallerClock {
    fn now_rfc3339(&self) -> String {
        Utc::now().to_rfc3339()
    }
}

/// Opens only the application-owned log directory selected during service
/// construction. The integration layer provides the platform/Tauri adapter;
/// the IPC command never accepts a path.
pub trait LogDirectoryOpener: Send + Sync {
    fn open(&self, directory: &Path) -> Result<(), InstallerError>;
}

impl<F> LogDirectoryOpener for F
where
    F: Fn(&Path) -> Result<(), InstallerError> + Send + Sync,
{
    fn open(&self, directory: &Path) -> Result<(), InstallerError> {
        self(directory)
    }
}

/// Dependencies that can perform I/O or observe host state. Construction is
/// inert: no metadata request, disk probe, temporary-directory creation, or
/// local installer inspection happens until a caller invokes an operation.
pub(crate) struct CodexDesktopServiceDependencies {
    source: Arc<dyn ReleaseSource>,
    platform: Arc<dyn CodexDesktopPlatform>,
    transport: Arc<dyn HttpTransport>,
    disk_space_probe: Arc<dyn DiskSpaceProbe>,
    temp_root: JobTempRoot,
    log_directory: PathBuf,
}

impl CodexDesktopServiceDependencies {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        source: Arc<dyn ReleaseSource>,
        platform: Arc<dyn CodexDesktopPlatform>,
        transport: Arc<dyn HttpTransport>,
        disk_space_probe: Arc<dyn DiskSpaceProbe>,
        temp_root: impl Into<JobTempRoot>,
        log_directory: PathBuf,
    ) -> Self {
        Self {
            source,
            platform,
            transport,
            disk_space_probe,
            temp_root: temp_root.into(),
            log_directory,
        }
    }
}

#[derive(Clone)]
struct CheckedRelease {
    descriptor: ReleaseDescriptor,
    status: RemoteReleaseStatus,
}

#[derive(Debug, Clone, Copy)]
struct RestartTiming {
    close_timeout: Duration,
    launch_verify_timeout: Duration,
    poll_interval: Duration,
    capability_ttl: Duration,
}

impl Default for RestartTiming {
    fn default() -> Self {
        Self {
            close_timeout: RESTART_CLOSE_TIMEOUT,
            launch_verify_timeout: RESTART_LAUNCH_VERIFY_TIMEOUT,
            poll_interval: RESTART_POLL_INTERVAL,
            capability_ttl: RESTART_CAPABILITY_TTL,
        }
    }
}

#[derive(Debug, Clone)]
struct PendingRestart {
    action: PendingRestartAction,
    app_identity: String,
    selected_installation: String,
    plan_revision: String,
    expires_at_millis: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingRestartAction {
    Confirm,
    Retry,
}

#[derive(Default)]
struct RestartState {
    in_progress: bool,
    pending: HashMap<String, PendingRestart>,
}

/// A tiny injectable clock used only for opaque restart capability expiry.
/// It intentionally does not expose wall-clock values through IPC; fake tests
/// can advance it without sleeping or touching any desktop application.
trait RestartCapabilityClock: Send + Sync {
    fn now_millis(&self) -> u64;
}

#[derive(Debug, Default)]
struct SystemRestartCapabilityClock;

impl RestartCapabilityClock for SystemRestartCapabilityClock {
    fn now_millis(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }
}

/// Concatenating two independent UUID v4 values leaves 244 random bits after
/// their version/variant bits. The value remains an opaque printable token,
/// but now exceeds the shared 128-bit capability-entropy floor.
fn new_opaque_restart_capability_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Process-local V1 installer service.
///
/// Its `JobStore` is intentionally in memory only. A restart does not revive
/// an old worker or attempt to reuse an old temporary directory.
#[derive(Clone)]
pub struct CodexDesktopService {
    source: Arc<dyn ReleaseSource>,
    platform: Arc<dyn CodexDesktopPlatform>,
    transport: Arc<dyn HttpTransport>,
    disk_space_probe: Arc<dyn DiskSpaceProbe>,
    temp_root: JobTempRoot,
    log_directory: PathBuf,
    clock: Arc<dyn InstallerClock>,
    job_store: JobStore,
    checked_release: Arc<Mutex<Option<CheckedRelease>>>,
    install_confirmation: Arc<Mutex<Option<PendingInstallConfirmation>>>,
    event_sink: Arc<ForwardingJobEventSink>,
    log_directory_opener: Arc<Mutex<Option<Arc<dyn LogDirectoryOpener>>>>,
    restart_timing: RestartTiming,
    restart_capability_clock: Arc<dyn RestartCapabilityClock>,
    restart_state: Arc<Mutex<RestartState>>,
}

enum InstallFlowOutcome {
    Installed(InstalledApplication),
    AlreadyCurrent(InstalledApplication),
}

enum RestartPlanInspection {
    NotInstalled,
    AmbiguousInstallations,
    UntrustedTarget,
    Unsupported(UnsupportedReason),
    Plan(RestartPlan),
}

fn manual_untrusted_restart() -> CodexDesktopRestartOutcome {
    // Invalid/expired/reused capabilities intentionally collapse into the
    // same safe manual path as an untrusted target. This avoids turning token
    // probing into an oracle for local process or installation state.
    CodexDesktopRestartOutcome::ManualRestartRequired {
        reason: CodexDesktopManualRestartReason::UntrustedTarget,
    }
}

impl CodexDesktopService {
    pub(crate) fn new(dependencies: CodexDesktopServiceDependencies) -> Self {
        Self::with_clock(dependencies, Arc::new(SystemInstallerClock))
    }

    #[cfg(test)]
    pub(crate) fn with_clock(
        dependencies: CodexDesktopServiceDependencies,
        clock: Arc<dyn InstallerClock>,
    ) -> Self {
        Self::build(dependencies, clock)
    }

    #[cfg(test)]
    fn with_restart_timing(mut self, restart_timing: RestartTiming) -> Self {
        self.restart_timing = restart_timing;
        self
    }

    #[cfg(test)]
    fn with_restart_capability_clock(
        mut self,
        restart_capability_clock: Arc<dyn RestartCapabilityClock>,
    ) -> Self {
        self.restart_capability_clock = restart_capability_clock;
        self
    }

    #[cfg(not(test))]
    fn with_clock(
        dependencies: CodexDesktopServiceDependencies,
        clock: Arc<dyn InstallerClock>,
    ) -> Self {
        Self::build(dependencies, clock)
    }

    fn build(
        dependencies: CodexDesktopServiceDependencies,
        clock: Arc<dyn InstallerClock>,
    ) -> Self {
        let event_sink = Arc::new(ForwardingJobEventSink::default());
        let job_store = JobStore::with_event_sink(event_sink.clone());

        Self {
            source: dependencies.source,
            platform: dependencies.platform,
            transport: dependencies.transport,
            disk_space_probe: dependencies.disk_space_probe,
            temp_root: dependencies.temp_root,
            log_directory: dependencies.log_directory,
            clock,
            job_store,
            checked_release: Arc::new(Mutex::new(None)),
            install_confirmation: Arc::new(Mutex::new(None)),
            event_sink,
            log_directory_opener: Arc::new(Mutex::new(None)),
            restart_timing: RestartTiming::default(),
            restart_capability_clock: Arc::new(SystemRestartCapabilityClock),
            restart_state: Arc::new(Mutex::new(RestartState::default())),
        }
    }

    /// Attaches the integration-owned best-effort event publisher. Replacing
    /// the sink is useful during app setup/tests and does not affect job state.
    pub fn attach_job_event_sink(&self, sink: Arc<dyn JobEventSink>) {
        *recover_lock(&self.event_sink.sink) = Some(sink);
    }

    /// Attaches the trusted log-directory opener after the Tauri `AppHandle`
    /// exists. Until then, `open_log_directory` fails closed.
    pub fn attach_log_directory_opener(&self, opener: Arc<dyn LogDirectoryOpener>) {
        *recover_lock(&self.log_directory_opener) = Some(opener);
    }

    /// Performs a local-only status inspection. It never resolves metadata or
    /// looks at the currently cached remote release.
    pub async fn get_local_status(&self) -> Result<LocalInstallStatus, InstallerError> {
        self.platform.inspect_local().await
    }

    /// Inspect the privacy-safe runtime state without selecting, closing, or
    /// launching anything. Multiple exact candidates remain an actionable
    /// restart-plan state rather than an automatic no-op; untrusted discovery
    /// remains fail-closed.
    pub async fn get_runtime_status(&self) -> Result<CodexDesktopRuntimeStatus, InstallerError> {
        Ok(match self.inspect_restart_plan().await? {
            RestartPlanInspection::NotInstalled => CodexDesktopRuntimeStatus::NotInstalled,
            RestartPlanInspection::AmbiguousInstallations => CodexDesktopRuntimeStatus::Ambiguous {
                reason: CodexDesktopRuntimeAmbiguity::Installations,
            },
            RestartPlanInspection::UntrustedTarget => CodexDesktopRuntimeStatus::UntrustedTarget,
            RestartPlanInspection::Unsupported(reason) => {
                CodexDesktopRuntimeStatus::Unsupported { reason }
            }
            RestartPlanInspection::Plan(plan) if plan.is_not_running() => {
                CodexDesktopRuntimeStatus::NotRunning
            }
            RestartPlanInspection::Plan(plan) if plan.has_identity_binding_ambiguity() => {
                CodexDesktopRuntimeStatus::Ambiguous {
                    reason: CodexDesktopRuntimeAmbiguity::IdentityVerification,
                }
            }
            RestartPlanInspection::Plan(plan) if plan.installations.len() > 1 => {
                CodexDesktopRuntimeStatus::Ambiguous {
                    reason: CodexDesktopRuntimeAmbiguity::Installations,
                }
            }
            RestartPlanInspection::Plan(plan) if plan.runtime_instances.len() > 1 => {
                CodexDesktopRuntimeStatus::Ambiguous {
                    reason: CodexDesktopRuntimeAmbiguity::Instances,
                }
            }
            RestartPlanInspection::Plan(_) => CodexDesktopRuntimeStatus::Running,
        })
    }

    /// Prepare the one explicit destructive confirmation. This call never
    /// requests a graceful shutdown, force-closes a process, or launches an
    /// application. All close/launch work happens only when the opaque token
    /// is consumed by `continue_restart_with_force`.
    pub async fn request_restart(&self) -> CodexDesktopRestartOutcome {
        if !self.claim_restart_operation() {
            return manual_untrusted_restart();
        }

        let outcome = match self.inspect_restart_plan().await {
            Err(error) => {
                log::warn!(
                    "Codex restart plan could not be prepared: code={:?}",
                    error.code()
                );
                CodexDesktopRestartOutcome::ManualRestartRequired {
                    reason: CodexDesktopManualRestartReason::Unsupported,
                }
            }
            Ok(RestartPlanInspection::UntrustedTarget) => manual_untrusted_restart(),
            Ok(RestartPlanInspection::AmbiguousInstallations) => manual_untrusted_restart(),
            Ok(RestartPlanInspection::Unsupported(_)) => {
                CodexDesktopRestartOutcome::ManualRestartRequired {
                    reason: CodexDesktopManualRestartReason::Unsupported,
                }
            }
            Ok(RestartPlanInspection::Plan(plan)) if plan.is_not_running() => {
                CodexDesktopRestartOutcome::NotRunning
            }
            Ok(RestartPlanInspection::Plan(plan)) => {
                let token = self.issue_restart_capability(&plan, PendingRestartAction::Confirm);
                CodexDesktopRestartOutcome::ConfirmationRequired {
                    token,
                    reason: plan.prompt_reason(),
                }
            }
            Ok(RestartPlanInspection::NotInstalled) => CodexDesktopRestartOutcome::NotRunning,
        };

        if !matches!(
            outcome,
            CodexDesktopRestartOutcome::ConfirmationRequired { .. }
        ) {
            self.complete_restart_operation();
        }
        outcome
    }

    /// Consume an opaque confirmation or retry capability and directly carry
    /// out the force-close-and-relaunch algorithm. The capability is single
    /// use; the current exact candidates and runtime evidence are always
    /// re-enumerated so a process that appeared after confirmation is included
    /// and no stale PID becomes a lifecycle target.
    pub async fn continue_restart_with_force(&self, token: &str) -> CodexDesktopRestartOutcome {
        let Some(_pending) = self.take_restart_capability(token) else {
            return manual_untrusted_restart();
        };

        let outcome = match self.inspect_restart_plan().await {
            Err(error) => {
                log::warn!(
                    "Codex restart execution plan could not be rebuilt: code={:?}",
                    error.code()
                );
                CodexDesktopRestartOutcome::ManualRestartRequired {
                    reason: CodexDesktopManualRestartReason::Unsupported,
                }
            }
            Ok(RestartPlanInspection::UntrustedTarget) => manual_untrusted_restart(),
            Ok(RestartPlanInspection::AmbiguousInstallations) => manual_untrusted_restart(),
            Ok(RestartPlanInspection::Unsupported(_)) => {
                CodexDesktopRestartOutcome::ManualRestartRequired {
                    reason: CodexDesktopManualRestartReason::Unsupported,
                }
            }
            Ok(RestartPlanInspection::NotInstalled) => manual_untrusted_restart(),
            Ok(RestartPlanInspection::Plan(plan)) if plan.has_identity_binding_ambiguity() => {
                self.incomplete_restart(&plan)
            }
            Ok(RestartPlanInspection::Plan(plan)) => {
                // This must happen before the first force-close. If a selected
                // installation vanished or lost its exact identity, no live
                // instance is touched and the renderer receives only the
                // generic retry/manual recovery UI.
                if self
                    .revalidate_selected_installation(plan.selected())
                    .await
                    .is_err()
                {
                    self.incomplete_restart(&plan)
                } else {
                    let close_targets = plan.close_targets();
                    let close_result = self.force_shutdown_targets(&close_targets).await;
                    if close_result.is_ok()
                        && self
                            .wait_for_bound_instances_exit(&close_targets)
                            .await
                            .unwrap_or(false)
                    {
                        match self.launch_and_verify_restart(plan.selected()).await {
                            Ok(()) => CodexDesktopRestartOutcome::Restarted,
                            Err(_) => self.incomplete_restart(&plan),
                        }
                    } else {
                        // Any failed force call, liveness read, or timeout is
                        // terminal for this attempt. Never launch after a
                        // partial close set.
                        self.incomplete_restart(&plan)
                    }
                }
            }
        };
        self.complete_restart_operation();
        outcome
    }

    /// Discard a force-confirmation continuation after the user elects to
    /// restart manually. Invalid, expired, or already-consumed tokens are an
    /// intentional no-op so this capability cannot reveal process state.
    pub fn cancel_restart_with_force(&self, token: &str) {
        self.discard_restart_capability(token);
    }

    async fn inspect_restart_plan(&self) -> Result<RestartPlanInspection, InstallerError> {
        let candidates = match self.platform.inspect_restart_candidates().await? {
            RestartCandidateInspection::NotInstalled => {
                return Ok(RestartPlanInspection::NotInstalled)
            }
            RestartCandidateInspection::UntrustedTarget => {
                return Ok(RestartPlanInspection::UntrustedTarget)
            }
            RestartCandidateInspection::AmbiguousInstallations => {
                return Ok(RestartPlanInspection::AmbiguousInstallations)
            }
            RestartCandidateInspection::Unsupported(reason) => {
                return Ok(RestartPlanInspection::Unsupported(reason))
            }
            RestartCandidateInspection::Trusted(candidates) => candidates,
        };

        if candidates.is_empty()
            || candidates.iter().any(|candidate| {
                candidate.application.stable_identity != candidates[0].application.stable_identity
            })
        {
            return Ok(RestartPlanInspection::UntrustedTarget);
        }

        let mut installations = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let (instances, identity_binding_ambiguous) =
                match self.platform.inspect_runtime(&candidate.application).await {
                    Ok(RuntimeInspection::NotRunning) => (Vec::new(), false),
                    Ok(RuntimeInspection::Running(instances)) => (instances, false),
                    Ok(RuntimeInspection::Ambiguous) => (Vec::new(), true),
                    Err(error)
                        if matches!(error.code(), InstallerErrorCode::PlatformUnsupported) =>
                    {
                        return Ok(RestartPlanInspection::Unsupported(
                            UnsupportedReason::Platform,
                        ));
                    }
                    Err(error) => return Err(error),
                };
            installations.push(RestartInstallationRuntime {
                candidate,
                instances,
                identity_binding_ambiguous,
            });
        }

        RestartPlan::new(installations)
            .map(RestartPlanInspection::Plan)
            .ok_or_else(|| {
                InstallerError::new(InstallerErrorCode::InstallationVerifyFailed)
                    .with_diagnostic_message("restart plan did not contain a trusted candidate")
            })
    }

    /// Re-enumerate trusted candidates and require the selected stable key to
    /// remain exact before force-closing any runtime. This check deliberately
    /// does not substitute a newly preferred candidate; execution itself has
    /// already rebuilt the plan with the fixed comparator.
    async fn revalidate_selected_installation(
        &self,
        expected: &TrustedInstallationCandidate,
    ) -> Result<(), InstallerError> {
        match self.platform.inspect_restart_candidates().await? {
            RestartCandidateInspection::Trusted(candidates)
                if candidates.iter().any(|candidate| {
                    candidate.stable_key == expected.stable_key
                        && candidate.application == expected.application
                }) =>
            {
                Ok(())
            }
            _ => Err(InstallerError::new(InstallerErrorCode::MetadataChanged)
                .with_diagnostic_message(
                    "the selected Codex installation changed before force restart",
                )),
        }
    }

    async fn force_shutdown_targets(
        &self,
        targets: &[RestartInstallationRuntime],
    ) -> Result<(), InstallerError> {
        for target in targets {
            self.platform
                .force_shutdown(&target.candidate.application, &target.instances)
                .await?;
        }
        Ok(())
    }

    async fn wait_for_bound_instances_exit(
        &self,
        targets: &[RestartInstallationRuntime],
    ) -> Result<bool, InstallerError> {
        let deadline = Instant::now() + self.restart_timing.close_timeout;
        loop {
            let mut any_running = false;
            for target in targets {
                if self
                    .platform
                    .is_runtime_instance_running(&target.candidate.application, &target.instances)
                    .await?
                {
                    any_running = true;
                }
            }
            if !any_running {
                return Ok(true);
            }

            if Instant::now() >= deadline {
                return Ok(false);
            }
            tokio::time::sleep(self.restart_timing.poll_interval).await;
        }
    }

    async fn launch_and_verify_restart(
        &self,
        expected: &TrustedInstallationCandidate,
    ) -> Result<(), InstallerError> {
        self.revalidate_selected_installation(expected).await?;
        self.platform.launch(&expected.application).await?;

        let deadline = Instant::now() + self.restart_timing.launch_verify_timeout;
        loop {
            self.revalidate_selected_installation(expected).await?;
            match self.platform.inspect_runtime(&expected.application).await {
                Ok(RuntimeInspection::Running(instances)) if !instances.is_empty() => return Ok(()),
                Ok(RuntimeInspection::Running(_)) => {}
                Ok(RuntimeInspection::Ambiguous) => {
                    return Err(InstallerError::new(InstallerErrorCode::LaunchFailed)
                        .with_diagnostic_message(
                            "the trusted runtime could not be bound after launch",
                        ));
                }
                Ok(RuntimeInspection::NotRunning) => {}
                Err(error) => return Err(error),
            }
            if Instant::now() >= deadline {
                return Err(InstallerError::new(InstallerErrorCode::LaunchFailed)
                    .with_diagnostic_message("the trusted runtime did not appear after launch"));
            }
            tokio::time::sleep(self.restart_timing.poll_interval).await;
        }
    }

    fn claim_restart_operation(&self) -> bool {
        let now = self.restart_capability_clock.now_millis();
        let mut state = recover_lock(&self.restart_state);
        state
            .pending
            .retain(|_, pending| pending.expires_at_millis > now);
        if state.in_progress || !state.pending.is_empty() {
            return false;
        }
        state.in_progress = true;
        true
    }

    fn complete_restart_operation(&self) {
        let mut state = recover_lock(&self.restart_state);
        state.in_progress = false;
    }

    fn issue_restart_capability(&self, plan: &RestartPlan, action: PendingRestartAction) -> String {
        let token = new_opaque_restart_capability_token();
        let now = self.restart_capability_clock.now_millis();
        let capability_ttl_millis = self
            .restart_timing
            .capability_ttl
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let mut state = recover_lock(&self.restart_state);
        state.pending.insert(
            token.clone(),
            PendingRestart {
                action,
                app_identity: plan.app_identity.clone(),
                selected_installation: plan.selected_installation.clone(),
                plan_revision: plan.plan_revision.clone(),
                expires_at_millis: now.saturating_add(capability_ttl_millis),
            },
        );
        state.in_progress = false;
        token
    }

    fn take_restart_capability(&self, token: &str) -> Option<PendingRestart> {
        let now = self.restart_capability_clock.now_millis();
        let mut state = recover_lock(&self.restart_state);
        state
            .pending
            .retain(|_, pending| pending.expires_at_millis > now);
        let pending = state.pending.remove(token)?;
        // The token is opaque, but its server-side capability record still
        // binds it to a known action, exact app identity, selected stable key,
        // and a fixed plan revision. We intentionally do not compare those
        // transient selections to the execution plan: the algorithm must
        // re-enumerate and apply the current deterministic comparator.
        if !matches!(
            pending.action,
            PendingRestartAction::Confirm | PendingRestartAction::Retry
        ) || pending.app_identity.is_empty()
            || pending.selected_installation.is_empty()
            || pending.plan_revision.len() != 64
        {
            return None;
        }
        state.in_progress = true;
        Some(pending)
    }

    fn discard_restart_capability(&self, token: &str) {
        let now = self.restart_capability_clock.now_millis();
        let mut state = recover_lock(&self.restart_state);
        state
            .pending
            .retain(|_, pending| pending.expires_at_millis > now);
        // Do not mutate `in_progress`: a continuation removes its token before
        // it starts and owns that flag until it completes. A cancellation
        // racing with it must never unlock a live destructive operation.
        state.pending.remove(token);
    }

    fn incomplete_restart(&self, plan: &RestartPlan) -> CodexDesktopRestartOutcome {
        let retry_token = self.issue_restart_capability(plan, PendingRestartAction::Retry);
        CodexDesktopRestartOutcome::Incomplete { retry_token }
    }

    /// Resolves the latest trusted descriptor and remembers it as the only
    /// release an IPC caller may subsequently request for installation.
    pub async fn check_latest(&self, force: bool) -> Result<RemoteReleaseStatus, InstallerError> {
        let descriptor = self
            .resolve_latest(
                if force {
                    CacheMode::ForceRefresh
                } else {
                    CacheMode::UseCache
                },
                &NeverCancelled,
            )
            .await?;
        let status = descriptor.remote_status(self.clock.now_rfc3339());
        *recover_lock(&self.checked_release) = Some(CheckedRelease {
            descriptor,
            status: status.clone(),
        });
        Ok(status)
    }

    pub fn get_job(&self) -> Result<Option<JobSnapshot>, InstallerError> {
        self.job_store.get()
    }

    /// Reserves the process-local installation slot for an approved process
    /// exit or restart. The transition never cancels or replaces an active
    /// worker; callers must wait for a terminal snapshot before claiming it.
    /// Only `StartCleanup` authorizes the caller to spawn the shared cleanup
    /// worker; repeated requests join the transition already in progress.
    pub(crate) fn claim_process_lifecycle_transition(
        &self,
        requested: ProcessLifecycleTransition,
    ) -> Result<ProcessLifecycleClaim, InstallerError> {
        self.job_store.claim_process_lifecycle_transition(requested)
    }

    /// Selects the first accepted post-cleanup process action once. Later
    /// conflicting requests cannot reverse that frozen action.
    pub(crate) fn finalize_process_lifecycle_transition(
        &self,
    ) -> Result<Option<ProcessLifecycleTransition>, InstallerError> {
        self.job_store.finalize_process_lifecycle_transition()
    }

    /// Atomically claims the process-local job slot and starts the worker only
    /// after returning the initial `Checking` snapshot to the caller.
    #[cfg(test)]
    pub fn start_install(
        &self,
        request: StartInstallRequest,
    ) -> Result<JobSnapshot, InstallerError> {
        self.start_install_with_target(request, None)
    }

    fn start_install_with_target(
        &self,
        request: StartInstallRequest,
        confirmed_target: Option<crate::codex_desktop::platform::ConfirmedInstallTarget>,
    ) -> Result<JobSnapshot, InstallerError> {
        request.validate()?;

        let checked = recover_lock(&self.checked_release)
            .clone()
            .filter(|release| release.descriptor.release_id() == request.expected_release_id)
            .ok_or_else(|| {
                InstallerError::new(InstallerErrorCode::MetadataChanged).with_diagnostic_message(
                    "the requested release was not checked in this application session",
                )
            })?;

        let snapshot = self
            .job_store
            .try_start(checked.status, self.clock.now_rfc3339())?;
        let cancellation = self.job_store.cancellation_handle(&snapshot.job_id)?;
        let service = self.clone();
        let job_id = snapshot.job_id.clone();
        let expected_release_id = request.expected_release_id;

        tokio::spawn(async move {
            service
                .run_job(job_id, expected_release_id, cancellation, confirmed_target)
                .await;
        });

        Ok(snapshot)
    }

    pub fn cancel_install(&self, job_id: &str) -> Result<JobSnapshot, InstallerError> {
        self.job_store
            .request_cancel(job_id, self.clock.now_rfc3339())
    }

    /// Re-detects a trusted local install on every call. Remote metadata is not
    /// consulted, so a mirror outage cannot prevent launching an installed app.
    pub async fn launch(&self) -> Result<(), InstallerError> {
        match self.platform.inspect_local().await? {
            LocalInstallStatus::Installed { application } => {
                self.platform.launch(&application).await
            }
            LocalInstallStatus::Unsupported { reason } => Err(unsupported_status_error(reason)),
            LocalInstallStatus::Ambiguous { error, .. } => {
                Err(ambiguous_local_status_error(error.code))
            }
            LocalInstallStatus::NotInstalled { .. } => {
                Err(InstallerError::new(InstallerErrorCode::LaunchFailed)
                    .with_diagnostic_message("a supported Codex installation was not found"))
            }
        }
    }

    /// Opens the fixed, application-owned log directory through an integration
    /// adapter. No user-provided path reaches this operation.
    pub fn open_log_directory(&self) -> Result<(), InstallerError> {
        if !self.log_directory.is_dir() {
            return Err(InstallerError::new(InstallerErrorCode::InternalError)
                .with_diagnostic_message("the application log directory is unavailable"));
        }

        let opener = recover_lock(&self.log_directory_opener)
            .clone()
            .ok_or_else(|| {
                InstallerError::new(InstallerErrorCode::InternalError)
                    .with_diagnostic_message("the log directory opener is not attached")
            })?;
        opener.open(&self.log_directory)
    }

    async fn run_job(
        &self,
        job_id: String,
        expected_release_id: String,
        cancellation: JobCancellation,
        confirmed_target: Option<crate::codex_desktop::platform::ConfirmedInstallTarget>,
    ) {
        let mut temporary_directory = None;
        let outcome = AssertUnwindSafe(self.run_install_flow(
            &job_id,
            &expected_release_id,
            &cancellation,
            &mut temporary_directory,
            confirmed_target.as_ref(),
        ))
        .catch_unwind()
        .await;

        match outcome {
            Ok(Ok(outcome)) => {
                let (application, already_current) = match outcome {
                    InstallFlowOutcome::Installed(application) => (application, false),
                    InstallFlowOutcome::AlreadyCurrent(application) => (application, true),
                };
                let warnings = temporary_directory
                    .as_ref()
                    .is_some_and(|directory| self.cleanup_temporary_directory(directory))
                    .then_some(InstallerWarningCode::TempCleanupFailed)
                    .into_iter()
                    .collect();
                let result = InstallResult {
                    installed: (&application).into(),
                    warnings,
                };
                if already_current {
                    self.settle_already_current(&job_id, result);
                } else {
                    self.settle_success(&job_id, result);
                }
            }
            Ok(Err(error)) => {
                if let Some(directory) = temporary_directory.as_ref() {
                    self.cleanup_temporary_directory(directory);
                }
                if cancellation.is_requested() {
                    self.settle_cancellation(&job_id);
                } else {
                    self.settle_failure(&job_id, error);
                }
            }
            Err(_) => {
                if let Some(directory) = temporary_directory.as_ref() {
                    self.cleanup_temporary_directory(directory);
                }
                // A caught worker panic is not a cancellation acknowledgement.
                // Preserve the fail-closed cleanup boundary, then make the
                // still-current job terminal so it cannot block future work.
                log::error!("Codex desktop installer worker flow panicked");
                self.settle_failure(
                    &job_id,
                    InstallerError::new(InstallerErrorCode::InternalError)
                        .with_diagnostic_message("the desktop installation worker panicked"),
                );
            }
        }
    }

    async fn run_install_flow(
        &self,
        job_id: &str,
        expected_release_id: &str,
        cancellation: &JobCancellation,
        temporary_directory: &mut Option<JobTempDir>,
        confirmed_target: Option<&crate::codex_desktop::platform::ConfirmedInstallTarget>,
    ) -> Result<InstallFlowOutcome, InstallerError> {
        let release = self
            .resolve_latest(CacheMode::ForceRefresh, cancellation)
            .await?;
        if release.release_id() != expected_release_id {
            return Err(InstallerError::new(InstallerErrorCode::MetadataChanged)
                .with_diagnostic_message(
                    "the release changed after the installation request was created",
                ));
        }

        // Treat a direct IPC invocation exactly like the renderer's version
        // decision: an already-installed equal or newer Stable app is a pure
        // readback no-op. Install/update never launches the application.
        let local = self.platform.inspect_local().await?;
        if confirmed_target.is_some_and(|target| target.local != local) {
            return Err(InstallerError::new(InstallerErrorCode::MetadataChanged));
        }
        match local {
            LocalInstallStatus::Installed { application } => {
                if application
                    .platform_version
                    .is_at_least(&release.platform_version)?
                {
                    self.ensure_not_cancelled(cancellation)?;
                    return Ok(InstallFlowOutcome::AlreadyCurrent(application));
                }
            }
            LocalInstallStatus::Unsupported { reason } => {
                return Err(unsupported_status_error(reason));
            }
            LocalInstallStatus::Ambiguous { error, .. } => {
                return Err(ambiguous_local_status_error(error.code));
            }
            LocalInstallStatus::NotInstalled { .. } => {}
        }
        self.ensure_not_cancelled(cancellation)?;

        self.transition_to(job_id, JobStage::Preflight, cancellation)?;
        *temporary_directory = Some(self.temp_root.create_job(job_id)?);
        let plan = self
            .platform
            .preflight(
                &release,
                temporary_directory
                    .as_ref()
                    .expect("job temporary directory is assigned before preflight")
                    .path(),
            )
            .await?;
        self.ensure_not_cancelled(cancellation)?;

        if confirmed_target
            .is_some_and(|target| target.target_root.as_deref() != plan.confirmation_target())
        {
            return Err(InstallerError::new(InstallerErrorCode::MetadataChanged));
        }

        // The platform probe is path-shaped because it resolves capacity by
        // volume only. Revalidate the held directory identities on both sides;
        // all later artifact access remains relative to those held handles.
        temporary_directory
            .as_ref()
            .expect("job temporary directory is assigned before disk preflight")
            .revalidate()?;
        if let Some(download_size_hint) = release.download_size_hint {
            let disk_paths = std::iter::once(
                temporary_directory
                    .as_ref()
                    .expect("job temporary directory is assigned before disk preflight")
                    .path(),
            )
            .chain(plan.additional_disk_paths().iter().map(PathBuf::as_path));
            ensure_required_disk_space(
                self.disk_space_probe.as_ref(),
                disk_paths,
                download_size_hint,
            )?;
        }
        temporary_directory
            .as_ref()
            .expect("job temporary directory is assigned after disk preflight")
            .revalidate()?;
        self.ensure_not_cancelled(cancellation)?;

        self.transition_to(job_id, JobStage::Downloading, cancellation)?;
        let download_progress = DownloadJobProgressBridge::new(
            self.job_store.clone(),
            self.clock.clone(),
            job_id.to_owned(),
        );
        let artifact = download_release(
            self.transport.as_ref(),
            &release,
            temporary_directory
                .as_ref()
                .expect("job temporary directory is assigned before downloading"),
            cancellation,
            &download_progress,
        )
        .await?;
        download_progress.take_error()?;
        self.ensure_not_cancelled(cancellation)?;

        let mut package = self
            .platform
            .prepare_install_package(&release, &artifact)
            .await?;
        if let Some(target) = confirmed_target {
            if self.platform.inspect_local().await? != target.local {
                return Err(InstallerError::new(InstallerErrorCode::MetadataChanged));
            }
            package.bind_confirmed_target(target.clone());
        }
        self.ensure_not_cancelled(cancellation)?;

        // `JobStore::update_stage` arbitrates cancellation and Installing under
        // one mutex. Only call the irreversible platform installer after this
        // method has confirmed the actual stage is `Installing`.
        self.transition_to(job_id, JobStage::Installing, cancellation)?;
        let installation_progress = Arc::new(InstallationProgressBridge::new(
            self.job_store.clone(),
            self.clock.clone(),
            job_id.to_owned(),
        ));
        let sink: PlatformProgressSink = installation_progress.clone();
        let installed_result = self.platform.install_current_user(&package, sink).await?;
        installation_progress.take_error()?;

        self.transition_to(job_id, JobStage::VerifyingInstallation, cancellation)?;
        self.publish_verification_progress(job_id)?;
        let application = match installed_result {
            Some(application) => application,
            None => match self.platform.inspect_local().await? {
                LocalInstallStatus::Installed { application } => application,
                LocalInstallStatus::Ambiguous { error, .. } => {
                    return Err(ambiguous_local_status_error(error.code));
                }
                LocalInstallStatus::NotInstalled { .. }
                | LocalInstallStatus::Unsupported { .. } => {
                    return Err(
                        InstallerError::new(InstallerErrorCode::InstallationVerifyFailed)
                            .with_diagnostic_message(
                            "post-install inspection did not find one matching Codex application",
                        ),
                    );
                }
            },
        };
        if !installed_application_has_operational_shape(&application, &release)? {
            return Err(
                InstallerError::new(InstallerErrorCode::InstallationVerifyFailed)
                    .with_diagnostic_message(
                        "post-install application has no operational identity or platform shape",
                    ),
            );
        }

        Ok(InstallFlowOutcome::Installed(application))
    }

    async fn resolve_latest(
        &self,
        cache_mode: CacheMode,
        cancellation: &dyn crate::codex_desktop::cancellation::Cancellation,
    ) -> Result<ReleaseDescriptor, InstallerError> {
        let (platform, architecture) = self.platform_target()?;
        self.source
            .resolve_latest(platform, architecture, cache_mode, cancellation)
            .await
    }

    fn platform_target(&self) -> Result<(DesktopPlatform, CpuArchitecture), InstallerError> {
        self.platform
            .platform()
            .map(|platform| (platform, self.platform.architecture()))
            .ok_or_else(|| {
                InstallerError::new(InstallerErrorCode::PlatformUnsupported)
                    .with_diagnostic_message("the current host has no V1 desktop installer")
            })
    }

    fn transition_to(
        &self,
        job_id: &str,
        next_stage: JobStage,
        cancellation: &JobCancellation,
    ) -> Result<(), InstallerError> {
        if cancellation.is_requested() {
            return Err(cancellation_error());
        }
        let current = self.current_job(job_id)?;
        if current.stage == next_stage {
            return Ok(());
        }
        if current.stage == JobStage::Cancelled {
            return Err(cancellation_error());
        }
        if current.stage.is_terminal() {
            return Err(InstallerError::new(InstallerErrorCode::InternalError)
                .with_diagnostic_message("a terminal installation job cannot advance"));
        }

        let updated = self
            .job_store
            .update_stage(job_id, next_stage, self.clock.now_rfc3339())?;
        if updated.stage == next_stage {
            return Ok(());
        }
        if cancellation.is_requested() || updated.stage == JobStage::Cancelled {
            return Err(cancellation_error());
        }

        Err(InstallerError::new(InstallerErrorCode::InternalError)
            .with_diagnostic_message("the installation job did not enter its requested stage"))
    }

    fn publish_verification_progress(&self, job_id: &str) -> Result<(), InstallerError> {
        self.job_store
            .update_progress(
                job_id,
                JobProgress::new(ProgressPhase::Verification, None, None),
                self.clock.now_rfc3339(),
            )
            .map(|_| ())
    }

    fn current_job(&self, job_id: &str) -> Result<JobSnapshot, InstallerError> {
        let snapshot = self.job_store.get()?.ok_or_else(|| {
            InstallerError::new(InstallerErrorCode::JobNotFound)
                .with_diagnostic_message("the desktop installation job is not current")
        })?;
        if snapshot.job_id == job_id {
            Ok(snapshot)
        } else {
            Err(InstallerError::new(InstallerErrorCode::JobNotFound)
                .with_diagnostic_message("the desktop installation job is not current"))
        }
    }

    fn ensure_not_cancelled(&self, cancellation: &JobCancellation) -> Result<(), InstallerError> {
        if cancellation.is_requested() {
            Err(cancellation_error())
        } else {
            Ok(())
        }
    }

    fn cleanup_temporary_directory(&self, directory: &JobTempDir) -> bool {
        match directory.cleanup() {
            Ok(()) => false,
            Err(error) => {
                // `JobTempDir::cleanup` is fail-closed and does not recurse.
                // Do not replace a primary terminal error or log a local path.
                log::warn!(
                    "Codex desktop installer temporary cleanup failed with {:?}",
                    error.code()
                );
                true
            }
        }
    }

    fn settle_success(&self, job_id: &str, result: InstallResult) {
        if let Err(error) = self
            .job_store
            .succeed(job_id, result, self.clock.now_rfc3339())
        {
            log::warn!(
                "Codex desktop installer could not publish success with {:?}",
                error.code()
            );
        }
    }

    fn settle_already_current(&self, job_id: &str, result: InstallResult) {
        if let Err(error) =
            self.job_store
                .succeed_already_current(job_id, result, self.clock.now_rfc3339())
        {
            log::warn!(
                "Codex desktop installer could not publish already-current success with {:?}",
                error.code()
            );
        }
    }

    fn settle_failure(&self, job_id: &str, error: InstallerError) {
        if let Err(settlement_error) = self.job_store.fail(job_id, error, self.clock.now_rfc3339())
        {
            if settlement_error.code() != InstallerErrorCode::JobNotFound {
                log::warn!(
                    "Codex desktop installer could not publish failure with {:?}",
                    settlement_error.code()
                );
            }
        }
    }

    fn settle_cancellation(&self, job_id: &str) {
        if let Err(error) = self
            .job_store
            .complete_cancellation(job_id, self.clock.now_rfc3339())
        {
            if error.code() != InstallerErrorCode::JobNotFound {
                log::warn!(
                    "Codex desktop installer could not publish cancellation with {:?}",
                    error.code()
                );
            }
        }
    }
}

#[derive(Default)]
struct ForwardingJobEventSink {
    sink: Mutex<Option<Arc<dyn JobEventSink>>>,
}

impl JobEventSink for ForwardingJobEventSink {
    fn emit_snapshot(&self, snapshot: JobSnapshot) {
        let sink = recover_lock(&self.sink).clone();
        if let Some(sink) = sink {
            sink.emit_snapshot(snapshot);
        }
    }
}

struct DownloadJobProgressBridge {
    job_store: JobStore,
    clock: Arc<dyn InstallerClock>,
    job_id: String,
    throttle: Mutex<ProgressThrottle>,
    error: Mutex<Option<InstallerError>>,
}

impl DownloadJobProgressBridge {
    fn new(job_store: JobStore, clock: Arc<dyn InstallerClock>, job_id: String) -> Self {
        Self {
            job_store,
            clock,
            job_id,
            throttle: Mutex::new(ProgressThrottle::default()),
            error: Mutex::new(None),
        }
    }

    fn take_error(&self) -> Result<(), InstallerError> {
        recover_lock(&self.error).take().map_or(Ok(()), Err)
    }

    fn publish(&self, update: DownloadProgressUpdate) -> Result<(), InstallerError> {
        let snapshot = current_job_snapshot(&self.job_store, &self.job_id)?;
        if snapshot.stage.is_terminal() {
            return Ok(());
        }

        match update.phase {
            ProgressPhase::Download => {
                if snapshot.stage != JobStage::Downloading {
                    return Err(progress_stage_error());
                }
            }
            ProgressPhase::Verification => return Err(progress_stage_error()),
            ProgressPhase::Installation => return Err(progress_stage_error()),
        }

        let progress = JobProgress::new(
            update.phase,
            Some(update.completed_bytes),
            Some(update.total_bytes),
        );
        if !recover_lock(&self.throttle).should_emit(&progress, Some(update.attempt)) {
            return Ok(());
        }
        self.job_store
            .update_progress(&self.job_id, progress, self.clock.now_rfc3339())?;
        Ok(())
    }

    fn record_error(&self, error: InstallerError) {
        let mut stored = recover_lock(&self.error);
        if stored.is_none() {
            *stored = Some(error);
        }
    }
}

impl DownloadProgressSink for DownloadJobProgressBridge {
    fn emit(&self, update: DownloadProgressUpdate) {
        if let Err(error) = self.publish(update) {
            self.record_error(error);
        }
    }
}

struct InstallationProgressBridge {
    job_store: JobStore,
    clock: Arc<dyn InstallerClock>,
    job_id: String,
    throttle: Mutex<ProgressThrottle>,
    error: Mutex<Option<InstallerError>>,
}

impl InstallationProgressBridge {
    fn new(job_store: JobStore, clock: Arc<dyn InstallerClock>, job_id: String) -> Self {
        Self {
            job_store,
            clock,
            job_id,
            throttle: Mutex::new(ProgressThrottle::default()),
            error: Mutex::new(None),
        }
    }

    fn take_error(&self) -> Result<(), InstallerError> {
        recover_lock(&self.error).take().map_or(Ok(()), Err)
    }

    fn record_error(&self, error: InstallerError) {
        let mut stored = recover_lock(&self.error);
        if stored.is_none() {
            *stored = Some(error);
        }
    }
}

impl PlatformProgressReporter for InstallationProgressBridge {
    fn report_progress(&self, progress: JobProgress) {
        let result = (|| {
            let snapshot = current_job_snapshot(&self.job_store, &self.job_id)?;
            if snapshot.stage.is_terminal() {
                return Ok(());
            }
            if snapshot.stage != JobStage::Installing
                || progress.phase != ProgressPhase::Installation
            {
                return Err(progress_stage_error());
            }
            if !recover_lock(&self.throttle).should_emit(&progress, None) {
                return Ok(());
            }
            self.job_store
                .update_progress(&self.job_id, progress, self.clock.now_rfc3339())?;
            Ok(())
        })();
        if let Err(error) = result {
            self.record_error(error);
        }
    }
}

#[derive(Default)]
struct ProgressThrottle {
    last_phase: Option<ProgressPhase>,
    last_attempt: Option<u8>,
    last_completed_bytes: Option<u64>,
    last_emitted_at: Option<Instant>,
}

impl ProgressThrottle {
    fn should_emit(&mut self, progress: &JobProgress, attempt: Option<u8>) -> bool {
        let now = Instant::now();
        let is_complete = matches!(
            (progress.completed_bytes, progress.total_bytes),
            (Some(completed), Some(total)) if total > 0 && completed >= total
        );
        let phase_changed = self.last_phase != Some(progress.phase);
        let attempt_changed = attempt.is_some() && self.last_attempt != attempt;
        let byte_threshold_crossed = matches!(
            (progress.completed_bytes, self.last_completed_bytes),
            (Some(completed), Some(previous)) if completed.saturating_sub(previous) >= PROGRESS_MINIMUM_BYTE_DELTA
        );
        let time_elapsed = self
            .last_emitted_at
            .is_none_or(|previous| now.duration_since(previous) >= PROGRESS_MINIMUM_INTERVAL);
        let should_emit = is_complete
            || phase_changed
            || attempt_changed
            || byte_threshold_crossed
            || time_elapsed;
        if should_emit {
            self.last_phase = Some(progress.phase);
            self.last_attempt = attempt;
            self.last_completed_bytes = progress.completed_bytes;
            self.last_emitted_at = Some(now);
        }
        should_emit
    }
}

fn current_job_snapshot(job_store: &JobStore, job_id: &str) -> Result<JobSnapshot, InstallerError> {
    let snapshot = job_store.get()?.ok_or_else(|| {
        InstallerError::new(InstallerErrorCode::JobNotFound)
            .with_diagnostic_message("the desktop installation job is not current")
    })?;
    if snapshot.job_id == job_id {
        Ok(snapshot)
    } else {
        Err(InstallerError::new(InstallerErrorCode::JobNotFound)
            .with_diagnostic_message("the desktop installation job is not current"))
    }
}

fn progress_stage_error() -> InstallerError {
    InstallerError::new(InstallerErrorCode::InternalError)
        .with_diagnostic_message("installer progress did not match the active job stage")
}

fn unsupported_status_error(reason: UnsupportedReason) -> InstallerError {
    let code = match reason {
        UnsupportedReason::Platform => InstallerErrorCode::PlatformUnsupported,
        UnsupportedReason::Architecture => InstallerErrorCode::ArchitectureUnsupported,
        UnsupportedReason::OsVersion => InstallerErrorCode::OsVersionUnsupported,
    };
    InstallerError::new(code).with_diagnostic_message("the current host cannot launch Codex")
}

fn ambiguous_local_status_error(code: InstallerErrorCode) -> InstallerError {
    InstallerError::new(code).with_diagnostic_message("local Codex installations are ambiguous")
}

fn recover_lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests;
