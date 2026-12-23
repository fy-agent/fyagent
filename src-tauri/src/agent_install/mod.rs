//! Agent install/action façade. Canonical catalog IDs only; renderer input is
//! `agentId + action` plus an optional opaque backend-generated release ID.

mod auth_actions;
mod auth_sessions;
mod cli;
#[cfg(target_os = "macos")]
pub(crate) mod configuration_macos;
mod desktop;
mod diagnostics;
mod fetch;
mod inventory;
mod jobs;
mod lifecycle_policy;
mod macos;
mod preflight;
mod sources;
mod types;
mod windows;

#[cfg(target_os = "windows")]
pub(crate) use windows::verify_pinned_authenticode;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub use auth_sessions::{
    auth_observation_for, get_active_agent_auth_session, get_agent_auth_session,
    start_agent_auth_session, stop_waiting_for_agent_auth, AgentAuthSessionStore,
};
pub use inventory::{inventory_for, AgentInstallationInventoryStore};
pub use jobs::AgentActionJobStore;
#[cfg(test)]
pub(crate) use lifecycle_policy::{default_surface, lifecycle_policy as directory_lifecycle};
#[cfg(target_os = "macos")]
pub(crate) use preflight::directory_writable;
pub(crate) use preflight::{display_user_path, existing_directory};
pub use preflight::{preflight_for, AgentInstallPreflightDto};
pub use types::{
    resolve_requested_surface, validate_opaque_release_id, AgentActionErrorDto, AgentActionId,
    AgentActionJobSnapshot, AgentActionJobStage, AgentActionResult, AgentAuthErrorDto,
    AgentAuthObservationDto, AgentAuthOwnership, AgentAuthSessionSnapshot, AgentAuthState,
    AgentInstallReadinessDto, AgentInstallState, AgentInstallationInventoryDto, AgentReasonCode,
    AgentSourceKind, AgentSurface, AgentUpdateState, InstallationInventoryState,
    StartAgentActionRequest, StartAgentAuthSessionRequest, AGENT_ACTION_CONTRACT_VERSION,
    AGENT_INSTALL_READINESS_CONTRACT_VERSION, AGENT_INSTALL_READINESS_REVIEWED_AT,
};

use types::{AgentConfigurationEligibility, AgentConfigurationEvidence, AgentConfigurationState};

use auth_actions::observe_auth_state;
use cli::{observe_cli, run_cli_lifecycle};
#[cfg(target_os = "windows")]
use desktop::{
    capture_desktop_installation_baseline, download_windows_exe_to_job, verify_windows_exe_source,
    WindowsDeploymentExpectation,
};
use desktop::{
    launch_desktop_installation, readiness_source_codes, resolve_desktop_source, source_reason,
};
use fetch::download_macos_dmg_to_job;
use inventory::{
    inventory_readiness_projection, validate_action_target, InventoryReadinessProjection,
    ValidatedActionTarget,
};
use jobs::download_progress_sink;
use lifecycle_policy::{admit_action, should_resolve_desktop_source, AgentLifecyclePolicy};
use macos::deploy_macos_dmg;
use sources::PackageFormat;

#[cfg(any(target_os = "windows", test))]
use crate::codex_desktop::error::InstallerErrorCode;
#[cfg(target_os = "windows")]
use crate::codex_desktop::platform::{
    windows::run_verified_agent_exe_installer, PlatformProgressSink,
};
use crate::codex_desktop::temp::JobTempRoot;
use crate::codex_desktop::types::LocalInstallStatus;
use crate::services::external_agents::AgentCatalogId;
use crate::store::AppState;
#[cfg(any(target_os = "windows", test))]
use fyagent_user_helper::AgentInstallerProduct;

fn desktop_versions_equivalent(local: &str, remote: &str) -> bool {
    if local == remote {
        return true;
    }
    let local_parts: Vec<&str> = local.split('.').collect();
    let remote_parts: Vec<&str> = remote.split('.').collect();
    let shared = local_parts.len().min(remote_parts.len());
    shared > 0
        && local_parts[..shared] == remote_parts[..shared]
        && local_parts.len() != remote_parts.len()
}

#[cfg(test)]
type ConfigurationProbe = Box<dyn Fn(AgentCatalogId) -> InstallationInventoryState>;

#[cfg(test)]
thread_local! {
    static CONFIGURATION_PROBE: std::cell::RefCell<Option<ConfigurationProbe>> =
        std::cell::RefCell::new(Some(Box::new(|_| InstallationInventoryState::Unknown)));
}

#[cfg(test)]
pub(crate) fn mock_configuration_targets(
    probe: impl Fn(AgentCatalogId) -> InstallationInventoryState + 'static,
) -> impl Drop {
    struct Restore(Option<ConfigurationProbe>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CONFIGURATION_PROBE.set(self.0.take());
        }
    }
    Restore(CONFIGURATION_PROBE.replace(Some(Box::new(probe))))
}

/// Text instructions use the same configuration directory across app
/// forms. This is a read-only inventory query, never an installation probe
/// that launches a helper, updates a package or requests a network resource.
pub(crate) fn persona_installed(agent: AgentCatalogId) -> bool {
    #[cfg(target_os = "macos")]
    {
        configuration_macos::cli_installed(agent) || configuration_macos::desktop_installed(agent)
    }
    #[cfg(target_os = "windows")]
    {
        windows::configuration_desktop_installed(agent)
            || crate::services::tooling::persona_cli_installed(agent)
    }
}

/// Fresh, local evidence only. A config path, install destination or update
/// check is not proof that this application is installed.
pub(crate) fn configuration_target_installed(agent_id: AgentCatalogId, state: &AppState) -> bool {
    #[cfg(test)]
    if let Some(observed) =
        CONFIGURATION_PROBE.with_borrow(|p| p.as_ref().map(|probe| probe(agent_id)))
    {
        return observed == InstallationInventoryState::Single;
    }
    #[cfg(target_os = "macos")]
    if !matches!(
        agent_id,
        AgentCatalogId::ClaudeCode | AgentCatalogId::GrokBuild | AgentCatalogId::Omp
    ) {
        return configuration_macos::desktop_installed(agent_id);
    }
    wait_for_local_probe(async {
        match agent_id {
            // The regular CLI inventory also checks for remote updates.
            AgentCatalogId::ClaudeCode | AgentCatalogId::GrokBuild | AgentCatalogId::Omp => {
                crate::services::tooling::configuration_cli_installed(agent_id).await
            }
            #[cfg(target_os = "windows")]
            AgentCatalogId::OpenCode
            | AgentCatalogId::QoderWork
            | AgentCatalogId::TraeWork
            | AgentCatalogId::WorkBuddy => windows::configuration_desktop_installed(agent_id),
            _ => {
                inventory_readiness_projection(agent_id, state).await.state
                    == InstallationInventoryState::Single
            }
        }
    })
}

// Synchronous writers may already be inside the runtime. Keep the local
// observer (including its blocking helper tasks) independent of that pool.
fn wait_for_local_probe(probe: impl std::future::Future<Output = bool> + Send) -> bool {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .is_ok_and(|runtime| runtime.block_on(probe))
            })
            .is_ok_and(|worker| worker.join().unwrap_or(false))
    })
}

pub async fn readiness_for(agent_id: AgentCatalogId, state: &AppState) -> AgentInstallReadinessDto {
    let (inventory, observation) = match agent_id {
        AgentCatalogId::GrokBuild | AgentCatalogId::ClaudeCode => {
            let observation = observe_cli(agent_id).await;
            let inventory =
                inventory::cli_inventory_readiness_projection(agent_id, observation.as_ref());
            (inventory, observation)
        }
        _ => (inventory_readiness_projection(agent_id, state).await, None),
    };
    let mut readiness = match agent_id {
        AgentCatalogId::Codex => codex_readiness(state).await,
        AgentCatalogId::GrokBuild | AgentCatalogId::ClaudeCode => {
            cli_readiness(agent_id, observation.as_ref())
        }
        AgentCatalogId::Omp => omp_readiness_from_inventory(&inventory),
        AgentCatalogId::OpenCode
        | AgentCatalogId::QoderWork
        | AgentCatalogId::TraeWork
        | AgentCatalogId::WorkBuddy => desktop_readiness(agent_id, &inventory).await,
    };
    apply_inventory_overlay(&mut readiness, &inventory);
    readiness
}

fn configuration_eligibility(
    observed_state: AgentInstallState,
    agent_id: AgentCatalogId,
) -> AgentConfigurationEligibility {
    let cli = matches!(
        agent_id,
        AgentCatalogId::ClaudeCode | AgentCatalogId::GrokBuild | AgentCatalogId::Omp
    );
    let (state, evidence) = match observed_state {
        AgentInstallState::Installed if cli => (
            AgentConfigurationState::Eligible,
            AgentConfigurationEvidence::CliRunnable,
        ),
        AgentInstallState::InstalledNotRunnable if cli => (
            AgentConfigurationState::Eligible,
            AgentConfigurationEvidence::CliDetected,
        ),
        AgentInstallState::Installed | AgentInstallState::InstalledNotRunnable => (
            AgentConfigurationState::Eligible,
            AgentConfigurationEvidence::InstallationDetected,
        ),
        AgentInstallState::NotInstalled => (
            AgentConfigurationState::NotDetected,
            AgentConfigurationEvidence::None,
        ),
        AgentInstallState::Unknown => (
            AgentConfigurationState::Unknown,
            AgentConfigurationEvidence::None,
        ),
        AgentInstallState::Unavailable => (
            AgentConfigurationState::Unavailable,
            AgentConfigurationEvidence::None,
        ),
    };
    AgentConfigurationEligibility { state, evidence }
}

fn apply_inventory_overlay(
    readiness: &mut AgentInstallReadinessDto,
    inventory: &InventoryReadinessProjection,
) {
    readiness.inventory_state = inventory.state;
    readiness.requires_target_selection =
        matches!(inventory.state, InstallationInventoryState::Multiple);
    if readiness.source_kind != AgentSourceKind::ManagedDesktop
        && matches!(
            inventory.state,
            InstallationInventoryState::Multiple | InstallationInventoryState::Unknown
        )
        && matches!(
            readiness.install_state,
            AgentInstallState::Installed | AgentInstallState::InstalledNotRunnable
        )
    {
        readiness.install_state = AgentInstallState::Unknown;
        readiness.local_version = None;
        readiness.update_state = AgentUpdateState::Unknown;
    }
    for reason in &inventory.reason_codes {
        if !readiness.reason_codes.contains(reason) {
            readiness.reason_codes.push(*reason);
        }
    }
    if readiness.requires_target_selection
        && !readiness
            .reason_codes
            .contains(&AgentReasonCode::TargetSelectionRequired)
    {
        readiness
            .reason_codes
            .push(AgentReasonCode::TargetSelectionRequired);
    }
}

fn cli_readiness(
    agent_id: AgentCatalogId,
    observation: Option<&cli::CliObservation>,
) -> AgentInstallReadinessDto {
    let auth_state = observe_auth_state(
        agent_id,
        observation.is_some_and(|value| value.detected),
        observation.is_some_and(|value| value.unavailable),
    );
    cli_readiness_from_observation(agent_id, observation, auth_state)
}

fn omp_readiness_from_inventory(
    inventory: &InventoryReadinessProjection,
) -> AgentInstallReadinessDto {
    let install_state = match inventory.state {
        InstallationInventoryState::Single => AgentInstallState::Installed,
        InstallationInventoryState::NotObserved => AgentInstallState::NotInstalled,
        InstallationInventoryState::Unsupported => AgentInstallState::Unavailable,
        InstallationInventoryState::Multiple | InstallationInventoryState::Unknown => {
            AgentInstallState::Unknown
        }
    };
    let mut reason_codes = vec![AgentReasonCode::AuthStateUnknown];
    if install_state != AgentInstallState::Installed {
        reason_codes.push(AgentReasonCode::OfficialPageOnly);
    }
    AgentInstallReadinessDto {
        contract_version: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
        agent_id: AgentCatalogId::Omp,
        reviewed_at: AGENT_INSTALL_READINESS_REVIEWED_AT,
        configuration_eligibility: configuration_eligibility(install_state, AgentCatalogId::Omp),
        install_state,
        inventory_state: InstallationInventoryState::Unknown,
        requires_target_selection: false,
        update_state: AgentUpdateState::Unavailable,
        release_id: None,
        local_version: (install_state == AgentInstallState::Installed)
            .then(|| inventory.single_local_version.clone())
            .flatten(),
        remote_version: None,
        auth_ownership: AgentAuthOwnership::AgentOwned,
        auth_state: AgentAuthState::Unknown,
        source_kind: AgentSourceKind::CliTooling,
        allowed_actions: Vec::new(),
        reason_codes,
        surfaces: Vec::new(),
    }
}

fn cli_readiness_from_observation(
    agent_id: AgentCatalogId,
    observation: Option<&cli::CliObservation>,
    auth_state: AgentAuthState,
) -> AgentInstallReadinessDto {
    let (install_state, local_version, remote_version, unavailable) = match &observation {
        Some(value) if value.unconfirmed => (
            AgentInstallState::Unknown,
            None,
            value.latest_version.clone(),
            false,
        ),
        Some(value) if value.unavailable => (AgentInstallState::Unavailable, None, None, true),
        Some(value) if value.runnable => (
            AgentInstallState::Installed,
            value.local_version.clone(),
            value.latest_version.clone(),
            false,
        ),
        Some(value) if value.detected => (
            AgentInstallState::InstalledNotRunnable,
            value.local_version.clone(),
            value.latest_version.clone(),
            false,
        ),
        Some(value) => (
            AgentInstallState::NotInstalled,
            None,
            value.latest_version.clone(),
            false,
        ),
        None => (AgentInstallState::Unknown, None, None, false),
    };
    let update_state = cli_update_state(
        install_state,
        local_version.as_deref(),
        remote_version.as_deref(),
    );
    let auth_ownership = if agent_id == AgentCatalogId::OpenCode {
        AgentAuthOwnership::ProviderOwned
    } else {
        AgentAuthOwnership::AgentOwned
    };
    let mut reason_codes = Vec::new();
    let mut allowed_actions = Vec::new();
    if unavailable {
        reason_codes.push(AgentReasonCode::InteractiveUserUnavailable);
    } else {
        if install_state == AgentInstallState::NotInstalled
            || install_state == AgentInstallState::Unknown
        {
            allowed_actions.push(AgentActionId::Install);
        }
        if matches!(
            update_state,
            AgentUpdateState::UpdateAvailable | AgentUpdateState::LatestUnknown
        ) && install_state != AgentInstallState::NotInstalled
            && observation
                .as_ref()
                .is_some_and(|value| value.update_supported)
        {
            allowed_actions.push(AgentActionId::Update);
        }
        if install_state == AgentInstallState::NotInstalled
            && update_state == AgentUpdateState::UpdateAvailable
        {
            // first install uses Install, not Update
        }
    }
    if install_state == AgentInstallState::InstalledNotRunnable {
        reason_codes.push(AgentReasonCode::InstalledNotRunnable);
    }
    if auth_state == AgentAuthState::Unknown {
        reason_codes.push(AgentReasonCode::AuthStateUnknown);
    }
    if auth_state == AgentAuthState::ProviderConnectionRequired {
        reason_codes.push(AgentReasonCode::ProviderConnectionRequired);
    }
    AgentInstallReadinessDto {
        contract_version: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
        agent_id,
        reviewed_at: AGENT_INSTALL_READINESS_REVIEWED_AT,
        configuration_eligibility: configuration_eligibility(install_state, agent_id),
        install_state,
        inventory_state: InstallationInventoryState::Unknown,
        requires_target_selection: false,
        update_state,
        release_id: None,
        local_version,
        remote_version,
        auth_ownership,
        auth_state,
        source_kind: AgentSourceKind::CliTooling,
        allowed_actions,
        reason_codes,
        surfaces: Vec::new(),
    }
}

fn cli_update_state(
    install_state: AgentInstallState,
    local: Option<&str>,
    remote: Option<&str>,
) -> AgentUpdateState {
    match (install_state, local, remote) {
        (AgentInstallState::Unavailable, _, _) => AgentUpdateState::Unavailable,
        (AgentInstallState::Unknown, _, _) => AgentUpdateState::Unknown,
        (_, _, None) => AgentUpdateState::Unknown,
        (
            AgentInstallState::Installed | AgentInstallState::InstalledNotRunnable,
            Some(local),
            Some(remote),
        ) if local == remote => AgentUpdateState::UpToDate,
        (_, _, Some(_)) => AgentUpdateState::UpdateAvailable,
    }
}

async fn desktop_readiness(
    agent_id: AgentCatalogId,
    inventory: &InventoryReadinessProjection,
) -> AgentInstallReadinessDto {
    let mut reason_codes = Vec::new();
    let mut allowed_actions = Vec::new();
    let install_state = desktop_install_state_from_inventory(inventory);
    let policy = match lifecycle_policy::lifecycle_policy(agent_id, AgentSurface::Desktop) {
        Ok(policy) => policy,
        Err(reason) => {
            reason_codes.push(reason);
            return AgentInstallReadinessDto {
                contract_version: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
                agent_id,
                reviewed_at: AGENT_INSTALL_READINESS_REVIEWED_AT,
                configuration_eligibility: configuration_eligibility(
                    AgentInstallState::Unavailable,
                    agent_id,
                ),
                install_state: AgentInstallState::Unavailable,
                inventory_state: InstallationInventoryState::Unknown,
                requires_target_selection: false,
                update_state: AgentUpdateState::Unavailable,
                release_id: None,
                local_version: None,
                remote_version: None,
                auth_ownership: desktop_auth_ownership(agent_id),
                auth_state: AgentAuthState::Unavailable,
                source_kind: AgentSourceKind::ManagedDesktop,
                allowed_actions,
                reason_codes,
                surfaces: Vec::new(),
            };
        }
    };
    let (release_id, remote_version, source_ok, package_installable) =
        if should_resolve_desktop_source(policy, install_state) {
            match resolve_desktop_source(agent_id).await {
                Ok(resolved) => {
                    let installable = (cfg!(target_os = "macos")
                        && resolved.format == PackageFormat::Dmg
                        && resolved.platform == sources::AgentPlatform::Macos)
                        || (cfg!(target_os = "windows")
                            && resolved.format == PackageFormat::Exe
                            && resolved.platform == sources::AgentPlatform::Windows
                            && desktop::windows_exe_install_admitted(agent_id));
                    (
                        Some(resolved.release_id.clone()),
                        resolved.display_version.clone(),
                        true,
                        installable,
                    )
                }
                Err(error) => {
                    reason_codes.extend(readiness_source_codes(error));
                    (None, None, false, false)
                }
            }
        } else {
            (None, None, false, false)
        };
    let local_version = inventory.single_local_version.clone();
    let update_state = if should_resolve_desktop_source(policy, install_state) {
        desktop_update_state(
            source_ok,
            install_state,
            local_version.as_deref(),
            remote_version.as_deref(),
        )
    } else {
        skipped_desktop_source_update_state(policy, install_state)
    };
    allowed_actions = desktop_allowed_actions(policy, inventory, update_state, package_installable);
    if install_state == AgentInstallState::InstalledNotRunnable {
        reason_codes.push(AgentReasonCode::InstalledNotRunnable);
    }
    let auth_state = observe_auth_state(agent_id, false, false);
    if auth_state == AgentAuthState::Unknown {
        reason_codes.push(AgentReasonCode::AuthStateUnknown);
    }
    AgentInstallReadinessDto {
        contract_version: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
        agent_id,
        reviewed_at: AGENT_INSTALL_READINESS_REVIEWED_AT,
        configuration_eligibility: configuration_eligibility(install_state, agent_id),
        install_state,
        inventory_state: InstallationInventoryState::Unknown,
        requires_target_selection: false,
        update_state,
        release_id,
        local_version,
        remote_version,
        auth_ownership: desktop_auth_ownership(agent_id),
        auth_state,
        source_kind: AgentSourceKind::ManagedDesktop,
        allowed_actions,
        reason_codes,
        surfaces: Vec::new(),
    }
}

fn desktop_allowed_actions(
    policy: &AgentLifecyclePolicy,
    inventory: &InventoryReadinessProjection,
    update_state: AgentUpdateState,
    package_installable: bool,
) -> Vec<AgentActionId> {
    let mut allowed_actions = Vec::new();
    if package_installable {
        match inventory.state {
            InstallationInventoryState::NotObserved if policy.install => {
                allowed_actions.push(AgentActionId::Install)
            }
            InstallationInventoryState::Single
                if policy.update
                    && inventory.single_update_eligible
                    && update_state != AgentUpdateState::UpToDate =>
            {
                allowed_actions.push(AgentActionId::Update)
            }
            _ => {}
        }
    }
    if inventory.state == InstallationInventoryState::Single
        && inventory.single_launch_eligible
        && policy.launch
    {
        allowed_actions.push(AgentActionId::Launch);
    }
    allowed_actions
}

fn desktop_auth_ownership(agent_id: AgentCatalogId) -> AgentAuthOwnership {
    if agent_id == AgentCatalogId::OpenCode {
        AgentAuthOwnership::ProviderOwned
    } else {
        AgentAuthOwnership::AgentOwned
    }
}

fn skipped_desktop_source_update_state(
    policy: &AgentLifecyclePolicy,
    install_state: AgentInstallState,
) -> AgentUpdateState {
    let install_only_skip = matches!(
        install_state,
        AgentInstallState::Installed | AgentInstallState::InstalledNotRunnable
    ) && !policy.update;
    if install_only_skip || install_state == AgentInstallState::Unavailable {
        AgentUpdateState::Unavailable
    } else {
        AgentUpdateState::Unknown
    }
}

fn desktop_install_state_from_inventory(
    inventory: &InventoryReadinessProjection,
) -> AgentInstallState {
    match inventory.state {
        InstallationInventoryState::NotObserved => AgentInstallState::NotInstalled,
        InstallationInventoryState::Single if inventory.single_launch_eligible => {
            AgentInstallState::Installed
        }
        InstallationInventoryState::Single => AgentInstallState::InstalledNotRunnable,
        InstallationInventoryState::Multiple | InstallationInventoryState::Unknown => {
            AgentInstallState::Unknown
        }
        InstallationInventoryState::Unsupported => AgentInstallState::Unavailable,
    }
}

fn desktop_update_state(
    source_ok: bool,
    install_state: AgentInstallState,
    local: Option<&str>,
    remote: Option<&str>,
) -> AgentUpdateState {
    if !source_ok || install_state == AgentInstallState::Unavailable {
        return AgentUpdateState::Unavailable;
    }
    match install_state {
        AgentInstallState::Unknown => AgentUpdateState::Unknown,
        AgentInstallState::NotInstalled => {
            if remote.is_some() {
                AgentUpdateState::UpdateAvailable
            } else {
                AgentUpdateState::LatestUnknown
            }
        }
        AgentInstallState::Installed | AgentInstallState::InstalledNotRunnable => {
            match (local, remote) {
                (Some(local), Some(remote)) if desktop_versions_equivalent(local, remote) => {
                    AgentUpdateState::UpToDate
                }
                (_, Some(_)) => AgentUpdateState::UpdateAvailable,
                (_, None) => AgentUpdateState::LatestUnknown,
            }
        }
        AgentInstallState::Unavailable => AgentUpdateState::Unavailable,
    }
}

async fn codex_readiness(state: &AppState) -> AgentInstallReadinessDto {
    let local = state.codex_desktop_service.get_local_status().await.ok();
    let (install_state, local_version) = match local {
        Some(LocalInstallStatus::Installed { application }) => {
            (AgentInstallState::Installed, application.display_version)
        }
        Some(LocalInstallStatus::NotInstalled { .. }) => (AgentInstallState::NotInstalled, None),
        Some(LocalInstallStatus::Unsupported { .. }) => (AgentInstallState::Unavailable, None),
        Some(LocalInstallStatus::Ambiguous { .. }) => (AgentInstallState::Unknown, None),
        None => (AgentInstallState::Unknown, None),
    };
    let remote = state.codex_desktop_service.check_latest(false).await.ok();
    let (release_id, remote_version, update_state) = match remote {
        Some(status) => {
            let update = match (local_version.as_deref(), status.display_version.as_str()) {
                (Some(local), remote) if local == remote => AgentUpdateState::UpToDate,
                (Some(_), _) => AgentUpdateState::UpdateAvailable,
                (None, _) if install_state == AgentInstallState::Installed => {
                    AgentUpdateState::LatestUnknown
                }
                (None, _) => AgentUpdateState::UpdateAvailable,
            };
            (
                Some(status.release_id),
                Some(status.display_version),
                update,
            )
        }
        None => (None, None, AgentUpdateState::Unknown),
    };
    AgentInstallReadinessDto {
        contract_version: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
        agent_id: AgentCatalogId::Codex,
        reviewed_at: AGENT_INSTALL_READINESS_REVIEWED_AT,
        configuration_eligibility: configuration_eligibility(install_state, AgentCatalogId::Codex),
        install_state,
        inventory_state: InstallationInventoryState::Unknown,
        requires_target_selection: false,
        update_state,
        release_id,
        local_version,
        remote_version,
        auth_ownership: AgentAuthOwnership::FyagentManaged,
        auth_state: AgentAuthState::Unknown,
        source_kind: AgentSourceKind::CodexDesktop,
        allowed_actions: Vec::new(),
        reason_codes: vec![
            AgentReasonCode::ManagedByCodexDesktop,
            AgentReasonCode::AuthStateUnknown,
        ],
        surfaces: Vec::new(),
    }
}

pub async fn start_agent_action(
    request: StartAgentActionRequest,
    state: &AppState,
) -> Result<AgentActionResult, AgentReasonCode> {
    let surface = resolve_requested_surface(request.agent_id, request.surface)?;
    lifecycle_policy::lifecycle_policy(request.agent_id, surface)?;
    if matches!(
        request.action,
        AgentActionId::AuthLogin | AgentActionId::AuthLogout | AgentActionId::AuthConnectProvider
    ) {
        return Err(AgentReasonCode::ExecutorNotImplemented);
    }
    admit_action(request.agent_id, surface, request.action)?;
    if let Some(release_id) = request.expected_release_id.as_deref() {
        if !validate_opaque_release_id(release_id) {
            return Err(AgentReasonCode::RefreshRequired);
        }
    }
    let target = validate_action_target(&request, state).await?;
    let confirmed_target = if request.agent_id != AgentCatalogId::Codex
        && matches!(
            request.action,
            AgentActionId::Install | AgentActionId::Update
        ) {
        Some(preflight::confirm_preflight(request.clone(), state).await?)
    } else {
        None
    };
    match (request.agent_id, surface, request.action) {
        (
            AgentCatalogId::Codex,
            AgentSurface::Desktop,
            AgentActionId::Install | AgentActionId::Update,
        ) => Err(AgentReasonCode::ManagedByCodexDesktop),
        (AgentCatalogId::Codex, AgentSurface::Desktop, AgentActionId::Launch) => {
            state
                .codex_desktop_service
                .launch()
                .await
                .map_err(|_| AgentReasonCode::ApplicationLaunchFailed)?;
            Ok(immediate_result(
                request.agent_id,
                request.action,
                surface,
                AgentActionJobStage::Succeeded,
                None,
            ))
        }
        (
            AgentCatalogId::GrokBuild | AgentCatalogId::ClaudeCode,
            AgentSurface::Cli,
            AgentActionId::Install | AgentActionId::Update,
        ) => {
            let manifest = match confirmed_target.as_ref().map(|target| &target.plan) {
                Some(preflight::PreparedPlanPayload::CliNpm(manifest)) => Some(manifest),
                _ => None,
            };
            let npm_target = confirmed_target
                .as_ref()
                .and_then(|target| target.npm_target.clone());
            run_cli_lifecycle(request.agent_id, request.action, manifest, npm_target).await?;
            Ok(immediate_result(
                request.agent_id,
                request.action,
                surface,
                AgentActionJobStage::Succeeded,
                None,
            ))
        }
        (
            AgentCatalogId::QoderWork
            | AgentCatalogId::TraeWork
            | AgentCatalogId::WorkBuddy
            | AgentCatalogId::OpenCode,
            AgentSurface::Desktop,
            AgentActionId::Install | AgentActionId::Update,
        ) => start_desktop_job(request, surface, state, target).await,
        (
            AgentCatalogId::QoderWork
            | AgentCatalogId::TraeWork
            | AgentCatalogId::WorkBuddy
            | AgentCatalogId::OpenCode,
            AgentSurface::Desktop,
            AgentActionId::Launch,
        ) => {
            let path = target
                .desktop_path()
                .ok_or(AgentReasonCode::TargetNotExecutable)?;
            launch_desktop_installation(request.agent_id, path)?;
            Ok(immediate_result(
                request.agent_id,
                request.action,
                surface,
                AgentActionJobStage::Succeeded,
                None,
            ))
        }
        _ => Err(AgentReasonCode::SurfaceNotSupported),
    }
}

async fn start_desktop_job(
    request: StartAgentActionRequest,
    surface: AgentSurface,
    state: &AppState,
    target: ValidatedActionTarget,
) -> Result<AgentActionResult, AgentReasonCode> {
    match request.action {
        AgentActionId::Install if target.fresh_destination().is_none() => {
            return Err(AgentReasonCode::TargetSelectionRequired);
        }
        AgentActionId::Update if target.desktop_path().is_none() => {
            return Err(AgentReasonCode::TargetSelectionRequired);
        }
        _ => {}
    }
    let deployment_target = target
        .into_desktop_deployment_target()
        .ok_or(AgentReasonCode::TargetSelectionRequired)?;
    let source = resolve_desktop_source(request.agent_id)
        .await
        .map_err(source_reason)?;
    if !source.versionless_latest {
        let expected = request
            .expected_release_id
            .as_deref()
            .ok_or(AgentReasonCode::RefreshRequired)?;
        if expected != source.release_id {
            return Err(AgentReasonCode::RefreshRequired);
        }
    } else if let Some(expected) = request.expected_release_id.as_deref() {
        if expected != source.release_id {
            return Err(AgentReasonCode::RefreshRequired);
        }
    }
    let (snapshot, cancel) =
        state
            .agent_action_jobs
            .start(request.agent_id, request.action, surface)?;
    let job_id = snapshot.job_id.clone();
    let jobs = Arc::clone(&state.agent_action_jobs);
    tokio::spawn(async move {
        run_desktop_install_job(jobs, job_id, source, deployment_target, cancel).await;
    });
    Ok(AgentActionResult {
        contract_version: AGENT_ACTION_CONTRACT_VERSION,
        agent_id: request.agent_id,
        action: request.action,
        job_id: Some(snapshot.job_id),
        stage: snapshot.stage,
        reason_code: None,
        surface,
    })
}

async fn run_desktop_install_job(
    jobs: Arc<AgentActionJobStore>,
    job_id: String,
    source: sources::ResolvedDesktopSource,
    target: inventory::DesktopDeploymentTarget,
    cancel: Arc<AtomicBool>,
) {
    #[cfg(target_os = "windows")]
    if source.platform == sources::AgentPlatform::Windows {
        run_windows_desktop_install_job(jobs, job_id, source, target, cancel).await;
        return;
    }

    if jobs.is_cancelled(&cancel) {
        let _ = jobs.transition(
            &job_id,
            AgentActionJobStage::Cancelled,
            Some(AgentReasonCode::Cancelled),
        );
        return;
    }
    let job_directory = match JobTempRoot::for_current_process().create_job(&job_id) {
        Ok(directory) => directory,
        Err(error) => {
            // Log before any temp cleanup. This failure has no job directory yet.
            diagnostics::log_install_diagnostic(&diagnostics::diagnostic_from_installer(
                source.product,
                AgentActionJobStage::Checking,
                &error,
                None,
            ));
            let _ = jobs.transition(
                &job_id,
                AgentActionJobStage::Failed,
                Some(AgentReasonCode::InstallerArtifactUnavailable),
            );
            return;
        }
    };
    if jobs.is_cancelled(&cancel) {
        let _ = job_directory.cleanup();
        let _ = jobs.transition(
            &job_id,
            AgentActionJobStage::Cancelled,
            Some(AgentReasonCode::Cancelled),
        );
        return;
    }
    let _ = jobs.transition(&job_id, AgentActionJobStage::Downloading, None);
    if jobs.is_cancelled(&cancel) {
        let _ = job_directory.cleanup();
        let _ = jobs.transition(
            &job_id,
            AgentActionJobStage::Cancelled,
            Some(AgentReasonCode::Cancelled),
        );
        return;
    }
    let progress = download_progress_sink(Arc::clone(&jobs), job_id.clone());
    let artifact = match download_macos_dmg_to_job(
        &source,
        &job_directory,
        cancel.as_ref(),
        &progress,
    )
    .await
    {
        Ok(artifact) => artifact,
        Err(AgentReasonCode::Cancelled) => {
            let _ = job_directory.cleanup();
            let _ = jobs.transition(
                &job_id,
                AgentActionJobStage::Cancelled,
                Some(AgentReasonCode::Cancelled),
            );
            return;
        }
        Err(reason) => {
            // fetch_artifact_to_job already wrote the diagnostic line.
            let _ = job_directory.cleanup();
            let _ = jobs.transition(&job_id, AgentActionJobStage::Failed, Some(reason));
            return;
        }
    };
    if jobs.is_cancelled(&cancel) {
        let _ = job_directory.cleanup();
        let _ = jobs.transition(
            &job_id,
            AgentActionJobStage::Cancelled,
            Some(AgentReasonCode::Cancelled),
        );
        return;
    }
    let _ = jobs.transition(&job_id, AgentActionJobStage::Staging, None);
    let jobs_for_commit = Arc::clone(&jobs);
    let jobs_for_verify = Arc::clone(&jobs);
    let commit_job_id = job_id.clone();
    let verify_job_id = job_id.clone();
    let cancel_for_commit = Arc::clone(&cancel);
    let product = source.product;
    let expected_release_version = source.display_version.clone();
    let deployment = tokio::task::spawn_blocking(move || {
        deploy_macos_dmg(
            product,
            &artifact,
            target,
            expected_release_version,
            |awaiting_user| {
                if jobs_for_commit.is_cancelled(&cancel_for_commit) {
                    return Err(AgentReasonCode::Cancelled);
                }
                jobs_for_commit
                    .transition(
                        &commit_job_id,
                        if awaiting_user {
                            AgentActionJobStage::AwaitingUser
                        } else {
                            AgentActionJobStage::Installing
                        },
                        None,
                    )
                    .map(|_| ())
            },
            || {
                jobs_for_verify
                    .transition(
                        &verify_job_id,
                        AgentActionJobStage::VerifyingInstallation,
                        None,
                    )
                    .map(|_| ())
            },
        )
    })
    .await;
    if let Some(reason) = desktop_install_failure_reason(&deployment) {
        log_agent_prepare_failure(
            product,
            AgentActionJobStage::Installing,
            reason,
            Some(job_directory.path()),
            "desktop install did not finish",
        );
    }
    let cleanup_failed = job_directory.cleanup().is_err();
    match deployment {
        Ok(Ok(_)) if cleanup_failed => {
            let _ = jobs.transition(
                &job_id,
                AgentActionJobStage::Incomplete,
                Some(AgentReasonCode::RecoveryRequired),
            );
        }
        Ok(Ok(_)) => {
            let _ = jobs.transition(&job_id, AgentActionJobStage::Succeeded, None);
        }
        Ok(Err(AgentReasonCode::Cancelled)) => {
            let _ = jobs.transition(
                &job_id,
                AgentActionJobStage::Cancelled,
                Some(AgentReasonCode::Cancelled),
            );
        }
        Ok(Err(_)) if cleanup_failed => {
            let _ = jobs.transition(
                &job_id,
                AgentActionJobStage::Failed,
                Some(AgentReasonCode::RecoveryRequired),
            );
        }
        Ok(Err(reason)) => {
            let _ = jobs.transition(&job_id, AgentActionJobStage::Failed, Some(reason));
        }
        Err(_) => {
            let _ = jobs.transition(
                &job_id,
                AgentActionJobStage::Failed,
                Some(AgentReasonCode::RecoveryRequired),
            );
        }
    }
}

#[cfg(target_os = "windows")]
enum WindowsInstallerOutcome {
    Rejected(AgentReasonCode),
    CancelledBeforeCommit,
    Invoked(Result<(), AgentReasonCode>),
}

#[cfg(target_os = "windows")]
async fn run_windows_desktop_install_job(
    jobs: Arc<AgentActionJobStore>,
    job_id: String,
    source: sources::ResolvedDesktopSource,
    target: inventory::DesktopDeploymentTarget,
    cancel: Arc<AtomicBool>,
) {
    if let Err(reason) = windows_deployment_expectation(target) {
        log_agent_prepare_failure(
            source.product,
            AgentActionJobStage::Checking,
            reason,
            None,
            "windows deployment target rejected",
        );
        let _ = jobs.transition(&job_id, AgentActionJobStage::Failed, Some(reason));
        return;
    }
    let baseline = capture_desktop_installation_baseline(source.product);
    if !baseline.complete() {
        log_agent_prepare_failure(
            source.product,
            AgentActionJobStage::Checking,
            AgentReasonCode::NativeProjectionUnavailable,
            None,
            "windows installation baseline incomplete",
        );
        let _ = jobs.transition(
            &job_id,
            AgentActionJobStage::Failed,
            Some(AgentReasonCode::NativeProjectionUnavailable),
        );
        return;
    }
    let job_directory = match JobTempRoot::for_current_process().create_job(&job_id) {
        Ok(directory) => directory,
        Err(error) => {
            diagnostics::log_install_diagnostic(&diagnostics::diagnostic_from_installer(
                source.product,
                AgentActionJobStage::Checking,
                &error,
                None,
            ));
            let _ = jobs.transition(
                &job_id,
                AgentActionJobStage::Failed,
                Some(AgentReasonCode::InstallerArtifactUnavailable),
            );
            return;
        }
    };

    if jobs.is_cancelled(&cancel) {
        let _ = job_directory.cleanup();
        let _ = jobs.transition(
            &job_id,
            AgentActionJobStage::Cancelled,
            Some(AgentReasonCode::Cancelled),
        );
        return;
    }
    let _ = jobs.transition(&job_id, AgentActionJobStage::Downloading, None);
    let progress = download_progress_sink(Arc::clone(&jobs), job_id.clone());
    let artifact = match download_windows_exe_to_job(
        &source,
        &job_directory,
        cancel.as_ref(),
        &progress,
    )
    .await
    {
        Ok(artifact) => artifact,
        Err(AgentReasonCode::Cancelled) => {
            let _ = job_directory.cleanup();
            let _ = jobs.transition(
                &job_id,
                AgentActionJobStage::Cancelled,
                Some(AgentReasonCode::Cancelled),
            );
            return;
        }
        Err(reason) => {
            // The download owner already logged code, message_key, and job_stage.
            let _ = job_directory.cleanup();
            let _ = jobs.transition(&job_id, AgentActionJobStage::Failed, Some(reason));
            return;
        }
    };

    let _ = jobs.transition(&job_id, AgentActionJobStage::Staging, None);
    let helper_product = match agent_helper_product(source.product) {
        Ok(product) => product,
        Err(reason) => {
            log_agent_prepare_failure(
                source.product,
                AgentActionJobStage::Staging,
                reason,
                Some(artifact.path()),
                "windows installer product rejected",
            );
            drop(artifact);
            let _ = job_directory.cleanup();
            let _ = jobs.transition(&job_id, AgentActionJobStage::Failed, Some(reason));
            return;
        }
    };
    let jobs_for_install = Arc::clone(&jobs);
    let install_job_id = job_id.clone();
    let source_for_install = source.clone();
    let cancel_for_install = Arc::clone(&cancel);
    let outcome = tokio::task::spawn_blocking(move || {
        if let Err(reason) = verify_windows_exe_source(&source_for_install, &artifact) {
            log_agent_prepare_failure(
                source_for_install.product,
                AgentActionJobStage::Staging,
                reason,
                Some(artifact.path()),
                "windows installer verification failed",
            );
            return WindowsInstallerOutcome::Rejected(reason);
        }
        if jobs_for_install.is_cancelled(&cancel_for_install) {
            return WindowsInstallerOutcome::CancelledBeforeCommit;
        }
        if jobs_for_install
            .transition(
                &install_job_id,
                AgentActionJobStage::LaunchingInstaller,
                None,
            )
            .is_err()
        {
            return WindowsInstallerOutcome::Rejected(AgentReasonCode::OperationConflict);
        }
        let Some(context) = crate::windows_runtime::interactive_user_context() else {
            return WindowsInstallerOutcome::Rejected(AgentReasonCode::InteractiveUserUnavailable);
        };
        let progress_jobs = Arc::clone(&jobs_for_install);
        let progress_job_id = install_job_id.clone();
        let progress: PlatformProgressSink = Arc::new(move |_| {
            let _ =
                progress_jobs.transition(&progress_job_id, AgentActionJobStage::AwaitingUser, None);
        });
        WindowsInstallerOutcome::Invoked(
            run_verified_agent_exe_installer(
                context,
                helper_product,
                &install_job_id,
                &artifact,
                progress,
            )
            .map_err(|error| {
                diagnostics::log_install_diagnostic(&diagnostics::diagnostic_from_installer(
                    source_for_install.product,
                    AgentActionJobStage::Installing,
                    &error,
                    Some(artifact.path()),
                ));
                map_windows_installer_error(error)
            }),
        )
    })
    .await;

    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(_) => {
            log_agent_prepare_failure(
                source.product,
                AgentActionJobStage::Installing,
                AgentReasonCode::RecoveryRequired,
                Some(job_directory.path()),
                "windows installer task stopped before completion",
            );
            let _ = job_directory.cleanup();
            let _ = jobs.transition(
                &job_id,
                AgentActionJobStage::Incomplete,
                Some(AgentReasonCode::RecoveryRequired),
            );
            return;
        }
    };
    if job_directory.cleanup().is_err() {
        log_agent_prepare_failure(
            source.product,
            AgentActionJobStage::Installing,
            AgentReasonCode::RecoveryRequired,
            None,
            "installer temp cleanup failed after the attempt",
        );
        let stage = if matches!(&outcome, WindowsInstallerOutcome::Invoked(_)) {
            AgentActionJobStage::Incomplete
        } else {
            AgentActionJobStage::Failed
        };
        let _ = jobs.transition(&job_id, stage, Some(AgentReasonCode::RecoveryRequired));
        return;
    }
    match outcome {
        WindowsInstallerOutcome::Rejected(reason) => {
            let _ = jobs.transition(&job_id, AgentActionJobStage::Failed, Some(reason));
        }
        WindowsInstallerOutcome::CancelledBeforeCommit => {
            let _ = jobs.transition(
                &job_id,
                AgentActionJobStage::Cancelled,
                Some(AgentReasonCode::Cancelled),
            );
        }
        WindowsInstallerOutcome::Invoked(helper_result) => {
            let (stage, reason) = settle_windows_vendor_installer_outcome(helper_result);
            let _ = jobs.transition(&job_id, stage, reason);
        }
    }
}

#[cfg(target_os = "windows")]
fn windows_deployment_expectation(
    target: inventory::DesktopDeploymentTarget,
) -> Result<WindowsDeploymentExpectation, AgentReasonCode> {
    match target {
        inventory::DesktopDeploymentTarget::Existing {
            path,
            scope,
            package_kind: types::InstallationPackageKind::Exe,
        } => Ok(WindowsDeploymentExpectation::Existing { path, scope }),
        inventory::DesktopDeploymentTarget::Fresh(
            inventory::FreshDestinationCapability::WindowsCurrentUser,
        ) => Ok(WindowsDeploymentExpectation::FreshCurrentUser),
        inventory::DesktopDeploymentTarget::Fresh(
            inventory::FreshDestinationCapability::VendorInstallerChoice,
        ) => Ok(WindowsDeploymentExpectation::FreshVendorChoice),
        _ => Err(AgentReasonCode::TargetScopeUnsupported),
    }
}

#[cfg(any(target_os = "windows", test))]
fn agent_helper_product(
    agent_id: AgentCatalogId,
) -> Result<AgentInstallerProduct, AgentReasonCode> {
    match agent_id {
        AgentCatalogId::QoderWork => Ok(AgentInstallerProduct::QoderWork),
        AgentCatalogId::TraeWork => Ok(AgentInstallerProduct::TraeWork),
        AgentCatalogId::WorkBuddy => Ok(AgentInstallerProduct::WorkBuddy),
        AgentCatalogId::OpenCode => Ok(AgentInstallerProduct::OpenCode),
        _ => Err(AgentReasonCode::ExecutorNotImplemented),
    }
}

fn desktop_install_failure_reason<T>(
    deployment: &Result<Result<T, AgentReasonCode>, tokio::task::JoinError>,
) -> Option<AgentReasonCode> {
    match deployment {
        Ok(Err(reason)) if !matches!(reason, AgentReasonCode::Cancelled) => Some(*reason),
        Err(_) => Some(AgentReasonCode::RecoveryRequired),
        _ => None,
    }
}

fn log_agent_prepare_failure(
    agent: AgentCatalogId,
    job_stage: AgentActionJobStage,
    reason: AgentReasonCode,
    target: Option<&std::path::Path>,
    detail: &str,
) {
    diagnostics::log_install_diagnostic(&diagnostics::diagnostic_from_reason(
        agent,
        job_stage,
        reason,
        target,
        None,
        Some(detail),
    ));
}

#[cfg(target_os = "windows")]
fn map_windows_installer_error(
    error: crate::codex_desktop::error::InstallerError,
) -> AgentReasonCode {
    let platform_error_code = error.to_dto().details.platform_error_code;
    map_windows_installer_error_parts(error.code(), platform_error_code.as_deref())
}

#[cfg(any(target_os = "windows", test))]
fn map_windows_installer_error_parts(
    code: InstallerErrorCode,
    platform_error_code: Option<&str>,
) -> AgentReasonCode {
    diagnostics::agent_reason_from_installer_parts(code, platform_error_code)
}

#[cfg(any(target_os = "windows", test))]
fn settle_windows_vendor_installer_outcome(
    helper_result: Result<(), AgentReasonCode>,
) -> (AgentActionJobStage, Option<AgentReasonCode>) {
    match helper_result {
        Ok(()) => (AgentActionJobStage::Succeeded, None),
        Err(AgentReasonCode::InstallerUserCancelled) => (
            AgentActionJobStage::Cancelled,
            Some(AgentReasonCode::InstallerUserCancelled),
        ),
        Err(
            reason @ (AgentReasonCode::InstallerProcessUnobservable
            | AgentReasonCode::InstallerTimedOut),
        ) => (AgentActionJobStage::Incomplete, Some(reason)),
        Err(reason) => (AgentActionJobStage::Failed, Some(reason)),
    }
}

fn immediate_result(
    agent_id: AgentCatalogId,
    action: AgentActionId,
    surface: AgentSurface,
    stage: AgentActionJobStage,
    reason_code: Option<AgentReasonCode>,
) -> AgentActionResult {
    AgentActionResult {
        contract_version: AGENT_ACTION_CONTRACT_VERSION,
        agent_id,
        action,
        job_id: None,
        stage,
        reason_code,
        surface,
    }
}

pub fn cancel_agent_action(
    job_id: &str,
    state: &AppState,
) -> Result<AgentActionJobSnapshot, AgentReasonCode> {
    state.agent_action_jobs.request_cancel(job_id)
}

pub fn get_agent_action_job(
    job_id: &str,
    state: &AppState,
) -> Result<AgentActionJobSnapshot, AgentReasonCode> {
    state.agent_action_jobs.get(job_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: [AgentCatalogId; 8] = [
        AgentCatalogId::QoderWork,
        AgentCatalogId::TraeWork,
        AgentCatalogId::WorkBuddy,
        AgentCatalogId::GrokBuild,
        AgentCatalogId::Codex,
        AgentCatalogId::ClaudeCode,
        AgentCatalogId::OpenCode,
        AgentCatalogId::Omp,
    ];

    #[tokio::test]
    async fn configuration_probe_works_inside_a_runtime_without_nesting_it() {
        assert!(wait_for_local_probe(async {
            tokio::task::spawn_blocking(|| true).await.unwrap()
        }));
        assert!(!wait_for_local_probe(async { false }));
    }

    #[test]
    #[serial_test::serial]
    fn configuration_probe_is_scoped_to_the_observed_agent_and_fails_closed() {
        let home = tempfile::tempdir().unwrap();
        let _home = crate::config::TestHomeGuard::set(home.path());
        let state = AppState::new(Arc::new(crate::database::Database::memory().unwrap()));
        let installed = |id| configuration_target_installed(id, &state);
        assert!(!installed(AgentCatalogId::Omp));
        {
            let _observed = mock_configuration_targets(|id| match id {
                AgentCatalogId::Omp => InstallationInventoryState::Single,
                AgentCatalogId::ClaudeCode => InstallationInventoryState::Multiple,
                AgentCatalogId::GrokBuild => InstallationInventoryState::NotObserved,
                AgentCatalogId::WorkBuddy => InstallationInventoryState::Unsupported,
                _ => InstallationInventoryState::Unknown,
            });
            for id in IDS {
                assert_eq!(installed(id), id == AgentCatalogId::Omp);
            }
        }
        assert!(!installed(AgentCatalogId::Omp));
    }

    fn dto_keys() -> &'static [&'static str] {
        &[
            "agentId",
            "allowedActions",
            "authOwnership",
            "authState",
            "configurationEligibility",
            "contractVersion",
            "installState",
            "inventoryState",
            "localVersion",
            "reasonCodes",
            "releaseId",
            "remoteVersion",
            "requiresTargetSelection",
            "reviewedAt",
            "sourceKind",
            "updateState",
        ]
    }

    fn forbidden_substrings() -> &'static [&'static str] {
        &[
            "http://",
            "https://",
            "token",
            "secret",
            "api_key",
            "apiKey",
            "sha256",
            "script",
            "packageFormat",
            "managed_package",
        ]
    }

    #[test]
    fn cli_configuration_evidence_survives_uncertain_inventory() {
        for agent_id in [AgentCatalogId::ClaudeCode, AgentCatalogId::GrokBuild] {
            for runnable in [true, false] {
                for inventory_state in [
                    InstallationInventoryState::Single,
                    InstallationInventoryState::Multiple,
                    InstallationInventoryState::Unknown,
                ] {
                    let observation = cli::CliObservation {
                        detected: true,
                        runnable,
                        local_version: runnable.then(|| "1.0.0".to_string()),
                        latest_version: None,
                        unavailable: false,
                        unconfirmed: false,
                        update_supported: false,
                    };
                    let mut readiness = cli_readiness_from_observation(
                        agent_id,
                        Some(&observation),
                        AgentAuthState::Unknown,
                    );
                    apply_inventory_overlay(
                        &mut readiness,
                        &inventory_projection(inventory_state, None, false, false),
                    );
                    assert_eq!(
                        readiness.configuration_eligibility.state,
                        AgentConfigurationState::Eligible
                    );
                    assert_eq!(
                        readiness.configuration_eligibility.evidence,
                        if runnable {
                            AgentConfigurationEvidence::CliRunnable
                        } else {
                            AgentConfigurationEvidence::CliDetected
                        }
                    );
                    assert_eq!(readiness.inventory_state, inventory_state);
                    assert_eq!(
                        readiness.requires_target_selection,
                        inventory_state == InstallationInventoryState::Multiple
                    );
                    if inventory_state != InstallationInventoryState::Single {
                        assert_eq!(readiness.install_state, AgentInstallState::Unknown);
                        assert_eq!(readiness.local_version, None);
                        assert_eq!(readiness.update_state, AgentUpdateState::Unknown);
                    }
                    // Navigation eligibility does not manufacture lifecycle authority.
                    assert!(readiness.allowed_actions.is_empty());
                }
            }
        }
    }

    #[test]
    fn missing_or_failed_cli_observation_never_grants_configuration() {
        let absent = cli::CliObservation {
            detected: false,
            runnable: false,
            local_version: None,
            latest_version: None,
            unavailable: false,
            unconfirmed: false,
            update_supported: false,
        };
        let unavailable = cli::CliObservation {
            unavailable: true,
            ..absent.clone()
        };
        for (observation, expected) in [
            (None, AgentConfigurationState::Unknown),
            (Some(&absent), AgentConfigurationState::NotDetected),
            (Some(&unavailable), AgentConfigurationState::Unavailable),
        ] {
            for inventory_state in [
                InstallationInventoryState::Single,
                InstallationInventoryState::Multiple,
                InstallationInventoryState::Unknown,
            ] {
                let mut readiness = cli_readiness_from_observation(
                    AgentCatalogId::ClaudeCode,
                    observation,
                    AgentAuthState::Unknown,
                );
                apply_inventory_overlay(
                    &mut readiness,
                    &inventory_projection(inventory_state, Some("1.0.0"), true, true),
                );
                assert_eq!(
                    readiness.configuration_eligibility,
                    AgentConfigurationEligibility {
                        state: expected,
                        evidence: AgentConfigurationEvidence::None
                    }
                );
            }
        }
    }

    #[test]
    fn omp_readiness_uses_inventory_projection_without_granting_lifecycle_actions() {
        let readiness = omp_readiness_from_inventory(&inventory_projection(
            InstallationInventoryState::Single,
            Some("18.12.5"),
            false,
            false,
        ));
        assert_eq!(readiness.agent_id, AgentCatalogId::Omp);
        assert_eq!(readiness.install_state, AgentInstallState::Installed);
        assert_eq!(readiness.local_version.as_deref(), Some("18.12.5"));
        assert_eq!(readiness.source_kind, AgentSourceKind::CliTooling);
        assert_eq!(readiness.auth_ownership, AgentAuthOwnership::AgentOwned);
        assert_eq!(readiness.auth_state, AgentAuthState::Unknown);
        assert_eq!(
            readiness.configuration_eligibility,
            AgentConfigurationEligibility {
                state: AgentConfigurationState::Eligible,
                evidence: AgentConfigurationEvidence::CliRunnable,
            }
        );
        assert!(readiness.allowed_actions.is_empty());
        assert_eq!(readiness.update_state, AgentUpdateState::Unavailable);
        assert!(!readiness
            .reason_codes
            .contains(&AgentReasonCode::OfficialPageOnly));

        let no_version = omp_readiness_from_inventory(&inventory_projection(
            InstallationInventoryState::Single,
            None,
            false,
            false,
        ));
        assert_eq!(no_version.install_state, AgentInstallState::Installed);
        assert_eq!(no_version.local_version, None);
        assert_eq!(
            no_version.configuration_eligibility,
            AgentConfigurationEligibility {
                state: AgentConfigurationState::Eligible,
                evidence: AgentConfigurationEvidence::CliRunnable,
            }
        );

        let readiness = omp_readiness_from_inventory(&inventory_projection(
            InstallationInventoryState::NotObserved,
            None,
            false,
            false,
        ));
        assert_eq!(readiness.install_state, AgentInstallState::NotInstalled);
        assert_eq!(
            readiness.configuration_eligibility,
            AgentConfigurationEligibility {
                state: AgentConfigurationState::NotDetected,
                evidence: AgentConfigurationEvidence::None,
            }
        );
        assert!(readiness.allowed_actions.is_empty());
        assert!(readiness
            .reason_codes
            .contains(&AgentReasonCode::OfficialPageOnly));

        let failed = omp_readiness_from_inventory(&inventory_projection(
            InstallationInventoryState::Unknown,
            None,
            false,
            false,
        ));
        assert_eq!(failed.install_state, AgentInstallState::Unknown);
        assert_eq!(
            failed.configuration_eligibility.state,
            AgentConfigurationState::Unknown
        );
    }

    #[test]
    fn unconfirmed_cli_observation_is_unknown_and_stays_installable() {
        for agent_id in [AgentCatalogId::ClaudeCode, AgentCatalogId::GrokBuild] {
            let observation = cli::CliObservation {
                detected: false,
                runnable: false,
                local_version: None,
                latest_version: Some("2.0.0".to_string()),
                unavailable: false,
                unconfirmed: true,
                update_supported: true,
            };
            let readiness = cli_readiness_from_observation(
                agent_id,
                Some(&observation),
                AgentAuthState::Unknown,
            );
            assert_eq!(readiness.install_state, AgentInstallState::Unknown);
            assert_ne!(readiness.install_state, AgentInstallState::NotInstalled);
            assert_eq!(
                readiness.configuration_eligibility.state,
                AgentConfigurationState::Unknown
            );
            assert!(!readiness
                .reason_codes
                .contains(&AgentReasonCode::InteractiveUserUnavailable));
            assert_eq!(readiness.update_state, AgentUpdateState::Unknown);
            assert_eq!(readiness.allowed_actions, vec![AgentActionId::Install]);
        }
    }

    #[test]
    fn workbuddy_marketing_version_matches_longer_product_version() {
        assert!(desktop_versions_equivalent("5.3.14", "5.3.14.36279234"));
        assert!(desktop_versions_equivalent("5.3.14.36279234", "5.3.14"));
        assert!(desktop_versions_equivalent("0.9.15", "0.9.15"));
        assert!(!desktop_versions_equivalent("0.9.12", "0.9.15"));
        assert!(!desktop_versions_equivalent("2.3.71801", "2.3.76122"));
        assert!(!desktop_versions_equivalent("5.3.14", "5.3.15"));
    }

    fn inventory_projection(
        state: InstallationInventoryState,
        local_version: Option<&str>,
        launch_eligible: bool,
        update_eligible: bool,
    ) -> InventoryReadinessProjection {
        InventoryReadinessProjection {
            state,
            single_local_version: local_version.map(str::to_string),
            single_launch_eligible: launch_eligible,
            single_update_eligible: update_eligible,
            reason_codes: Vec::new(),
        }
    }

    #[test]
    fn desktop_readiness_uses_inventory_as_the_only_local_install_authority() {
        let custom = inventory_projection(
            InstallationInventoryState::Single,
            Some("5.3.14"),
            true,
            true,
        );
        assert_eq!(
            desktop_install_state_from_inventory(&custom),
            AgentInstallState::Installed
        );
        assert_eq!(
            desktop_update_state(
                true,
                AgentInstallState::Installed,
                custom.single_local_version.as_deref(),
                Some("5.3.14.36279234"),
            ),
            AgentUpdateState::UpToDate
        );

        let not_runnable = inventory_projection(
            InstallationInventoryState::Single,
            Some("1.0.0"),
            false,
            false,
        );
        assert_eq!(
            desktop_install_state_from_inventory(&not_runnable),
            AgentInstallState::InstalledNotRunnable
        );

        let absent =
            inventory_projection(InstallationInventoryState::NotObserved, None, false, false);
        assert_eq!(
            desktop_install_state_from_inventory(&absent),
            AgentInstallState::NotInstalled
        );

        for state in [
            InstallationInventoryState::Multiple,
            InstallationInventoryState::Unknown,
        ] {
            let ambiguous = inventory_projection(state, Some("9.9.9"), true, true);
            assert_eq!(
                desktop_install_state_from_inventory(&ambiguous),
                AgentInstallState::Unknown
            );
            assert_eq!(
                desktop_update_state(
                    true,
                    AgentInstallState::Unknown,
                    ambiguous.single_local_version.as_deref(),
                    Some("10.0.0"),
                ),
                AgentUpdateState::Unknown
            );
        }
    }

    #[test]
    fn windows_vendor_installer_handoff_succeeds_without_inventory_proof() {
        assert_eq!(
            settle_windows_vendor_installer_outcome(Ok(())),
            (AgentActionJobStage::Succeeded, None)
        );
        assert_eq!(
            settle_windows_vendor_installer_outcome(Err(AgentReasonCode::InstallerUserCancelled)),
            (
                AgentActionJobStage::Cancelled,
                Some(AgentReasonCode::InstallerUserCancelled)
            )
        );
        assert_eq!(
            settle_windows_vendor_installer_outcome(Err(
                AgentReasonCode::InstallerProcessUnobservable
            )),
            (
                AgentActionJobStage::Incomplete,
                Some(AgentReasonCode::InstallerProcessUnobservable)
            )
        );
        assert_eq!(
            settle_windows_vendor_installer_outcome(Err(AgentReasonCode::InstallerExitedNonzero)),
            (
                AgentActionJobStage::Failed,
                Some(AgentReasonCode::InstallerExitedNonzero)
            )
        );
    }

    #[test]
    fn windows_installer_errors_never_mislabel_known_failures_as_unimplemented() {
        assert_eq!(
            map_windows_installer_error_parts(
                InstallerErrorCode::WindowsDeploymentFailed,
                Some("agent_installer_process_unobservable"),
            ),
            AgentReasonCode::InstallerProcessUnobservable
        );
        assert_eq!(
            map_windows_installer_error_parts(InstallerErrorCode::DownloadFailed, None),
            AgentReasonCode::DownloadFailed
        );
        assert_eq!(
            map_windows_installer_error_parts(InstallerErrorCode::ChecksumMismatch, None),
            AgentReasonCode::ChecksumMismatch
        );
        assert_eq!(
            map_windows_installer_error_parts(InstallerErrorCode::InstallationVerifyFailed, None,),
            AgentReasonCode::InstallationVerificationFailed
        );
        assert_eq!(
            map_windows_installer_error_parts(InstallerErrorCode::JobAlreadyRunning, None),
            AgentReasonCode::OperationConflict
        );
        assert_eq!(
            map_windows_installer_error_parts(
                InstallerErrorCode::WindowsDeploymentFailed,
                Some("tool_target_changed"),
            ),
            AgentReasonCode::TargetChanged
        );
    }

    #[test]
    fn catalog_ids_remain_the_canonical_eight() {
        let encoded: Vec<_> = IDS
            .into_iter()
            .map(|id| serde_json::to_value(id).unwrap())
            .collect();
        assert_eq!(
            encoded,
            [
                "qoderwork",
                "trae-work",
                "workbuddy",
                "grokbuild",
                "codex",
                "claude-code",
                "opencode",
                "omp",
            ]
        );
        for invalid in ["pi", "qoderwork-cn", "codex-cli", "claude"] {
            assert!(serde_json::from_str::<AgentCatalogId>(&format!("\"{invalid}\"")).is_err());
        }
    }

    #[test]
    fn start_request_rejects_path_url_and_bypass_fields() {
        assert!(
            serde_json::from_value::<StartAgentActionRequest>(serde_json::json!({
                "agentId": "qoderwork",
                "action": "install",
                "url": "https://example.invalid"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<StartAgentActionRequest>(serde_json::json!({
                "agentId": "claude-code",
                "action": "install",
                "path": "/tmp/installer"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<StartAgentActionRequest>(serde_json::json!({
                "agentId": "workbuddy",
                "action": "install",
                "bypass": true
            }))
            .is_err()
        );
        let ok = serde_json::from_value::<StartAgentActionRequest>(serde_json::json!({
            "agentId": "trae-work",
            "action": "update",
            "expectedReleaseId": "v1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        }))
        .unwrap();
        assert_eq!(ok.agent_id, AgentCatalogId::TraeWork);
    }

    #[test]
    fn readiness_wire_omits_sensitive_and_legacy_fields() {
        let dto = AgentInstallReadinessDto {
            contract_version: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
            agent_id: AgentCatalogId::QoderWork,
            reviewed_at: AGENT_INSTALL_READINESS_REVIEWED_AT,
            configuration_eligibility: configuration_eligibility(
                AgentInstallState::Unknown,
                AgentCatalogId::QoderWork,
            ),
            install_state: AgentInstallState::Unknown,
            inventory_state: InstallationInventoryState::Unknown,
            requires_target_selection: false,
            update_state: AgentUpdateState::LatestUnknown,
            release_id: Some(
                "v1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            ),
            local_version: None,
            remote_version: None,
            auth_ownership: AgentAuthOwnership::AgentOwned,
            auth_state: AgentAuthState::Unknown,
            source_kind: AgentSourceKind::ManagedDesktop,
            allowed_actions: vec![AgentActionId::Install],
            reason_codes: vec![AgentReasonCode::AuthStateUnknown],
            surfaces: Vec::new(),
        };
        let value = serde_json::to_value(&dto).unwrap();
        let mut keys: Vec<_> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, dto_keys());
        let encoded = value.to_string();
        for needle in forbidden_substrings() {
            assert!(
                !encoded
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase())
                    || *needle == "token" && !encoded.contains("token"),
                "forbidden {needle} in {encoded}"
            );
        }
        assert_eq!(
            value["contractVersion"],
            AGENT_INSTALL_READINESS_CONTRACT_VERSION
        );
        assert!(value.get("automation").is_none());
        assert!(value.get("plan").is_none());
        assert!(value.get("integrity").is_none());
        assert!(value.get("surfaces").is_none());
    }

    #[test]
    fn opencode_readiness_wire_is_compact_desktop_only() {
        let dto = AgentInstallReadinessDto {
            contract_version: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
            agent_id: AgentCatalogId::OpenCode,
            reviewed_at: AGENT_INSTALL_READINESS_REVIEWED_AT,
            configuration_eligibility: configuration_eligibility(
                AgentInstallState::NotInstalled,
                AgentCatalogId::OpenCode,
            ),
            install_state: AgentInstallState::NotInstalled,
            inventory_state: InstallationInventoryState::NotObserved,
            requires_target_selection: false,
            update_state: AgentUpdateState::LatestUnknown,
            release_id: Some(
                "v1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            ),
            local_version: None,
            remote_version: None,
            auth_ownership: AgentAuthOwnership::ProviderOwned,
            auth_state: AgentAuthState::Unknown,
            source_kind: AgentSourceKind::ManagedDesktop,
            allowed_actions: vec![AgentActionId::Install],
            reason_codes: vec![AgentReasonCode::AuthStateUnknown],
            surfaces: Vec::new(),
        };
        let value = serde_json::to_value(&dto).unwrap();
        assert!(value.get("surfaces").is_none());
        assert_eq!(value["sourceKind"], "managed_desktop");
        assert_eq!(value["authOwnership"], "provider_owned");
        assert_eq!(value["allowedActions"], serde_json::json!(["install"]));
        let encoded = value.to_string();
        assert!(!encoded.contains("https://"));
        assert!(!encoded.contains("ai.opencode.desktop"));
        assert!(!encoded.contains("cli_tooling"));
    }

    #[test]
    fn opaque_release_id_shape_matches_codex() {
        assert!(validate_opaque_release_id(
            "v1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        ));
        assert!(!validate_opaque_release_id("v1:zzz"));
        assert!(!validate_opaque_release_id(
            "https://static.qoder.com.cn/qoder-work-cn/releases/latest/QoderWorkCN-arm64.dmg"
        ));
    }

    #[test]
    fn cli_mapping_never_includes_gemini_hermes_or_openclaw() {
        assert!(super::cli::tooling_id_for(AgentCatalogId::Codex).is_none());
        assert_eq!(
            super::cli::tooling_id_for(AgentCatalogId::ClaudeCode),
            Some("claude")
        );
        assert_eq!(
            super::cli::tooling_id_for(AgentCatalogId::GrokBuild),
            Some("grok")
        );
        assert_eq!(
            super::cli::tooling_id_for(AgentCatalogId::OpenCode),
            Some("opencode")
        );
        assert_eq!(super::cli::tooling_id_for(AgentCatalogId::Omp), None);
    }

    fn start_request(
        agent_id: AgentCatalogId,
        action: AgentActionId,
        surface: Option<AgentSurface>,
    ) -> StartAgentActionRequest {
        StartAgentActionRequest {
            agent_id,
            action,
            expected_release_id: None,
            inventory_id: None,
            target_id: None,
            expected_target_revision: None,
            surface,
        }
    }

    fn test_app_state() -> AppState {
        #[cfg(target_os = "windows")]
        let _ = crate::initialize_windows_user_context();
        #[cfg(target_os = "windows")]
        // AppState construction creates the production Codex service, whose log
        // root must remain temporary with or without an interactive desktop.
        crate::panic_hook::init_app_config_dir(
            std::env::temp_dir()
                .join("fyagent-agent-install-tests")
                .join(".fyagent"),
        );
        let db = crate::database::Database::memory().expect("memory db");
        AppState::new(std::sync::Arc::new(db))
    }

    #[test]
    fn managed_desktop_update_projection_exposes_update_only_when_needed() {
        let installed = inventory_projection(
            InstallationInventoryState::Single,
            Some("1.0.0"),
            true,
            true,
        );
        for agent_id in [
            AgentCatalogId::QoderWork,
            AgentCatalogId::TraeWork,
            AgentCatalogId::WorkBuddy,
        ] {
            let policy = lifecycle_policy::lifecycle_policy(agent_id, AgentSurface::Desktop)
                .expect("managed desktop policy");
            let update_state = desktop_update_state(
                true,
                AgentInstallState::Installed,
                installed.single_local_version.as_deref(),
                Some("2.0.0"),
            );
            assert_eq!(update_state, AgentUpdateState::UpdateAvailable);
            assert_eq!(
                desktop_allowed_actions(policy, &installed, update_state, true),
                vec![AgentActionId::Launch]
            );
            assert_eq!(
                desktop_allowed_actions(policy, &installed, AgentUpdateState::UpToDate, true,),
                vec![AgentActionId::Launch]
            );
        }
        {
            let agent_id = AgentCatalogId::OpenCode;
            let policy = lifecycle_policy::lifecycle_policy(agent_id, AgentSurface::Desktop)
                .expect("updatable desktop policy");
            let update_state = desktop_update_state(
                true,
                AgentInstallState::Installed,
                installed.single_local_version.as_deref(),
                Some("2.0.0"),
            );
            assert_eq!(
                desktop_allowed_actions(policy, &installed, update_state, true),
                vec![AgentActionId::Update, AgentActionId::Launch]
            );
        }
    }

    #[tokio::test]
    async fn unknown_desktop_inventory_does_not_resolve_source() {
        let ambiguous = inventory_projection(
            InstallationInventoryState::Multiple,
            Some("1.0.0"),
            true,
            true,
        );
        let dto = desktop_readiness(AgentCatalogId::OpenCode, &ambiguous).await;
        assert_eq!(dto.install_state, AgentInstallState::Unknown);
        assert_eq!(dto.update_state, AgentUpdateState::Unknown);
        assert!(dto.release_id.is_none());
        assert_eq!(dto.auth_ownership, AgentAuthOwnership::ProviderOwned);
        assert!(!dto.allowed_actions.contains(&AgentActionId::Update));
        assert!(!dto.allowed_actions.contains(&AgentActionId::Install));
    }

    #[tokio::test]
    async fn managed_desktop_update_requires_a_bound_existing_target() {
        let state = test_app_state();
        for agent_id in [
            AgentCatalogId::QoderWork,
            AgentCatalogId::TraeWork,
            AgentCatalogId::WorkBuddy,
        ] {
            let result =
                start_agent_action(start_request(agent_id, AgentActionId::Update, None), &state)
                    .await;
            assert_eq!(
                result,
                Err(AgentReasonCode::ActionNotSupported),
                "{agent_id:?} must not admit FyAgent one-click update"
            );
        }
        for agent_id in [AgentCatalogId::ClaudeCode, AgentCatalogId::OpenCode] {
            let result =
                start_agent_action(start_request(agent_id, AgentActionId::Update, None), &state)
                    .await;
            assert_eq!(
                result,
                Err(AgentReasonCode::TargetSelectionRequired),
                "{agent_id:?} update must be admitted but require an inventory-bound target"
            );
        }
    }

    #[tokio::test]
    async fn omp_lifecycle_requests_are_not_supported() {
        let state = test_app_state();
        for action in [
            AgentActionId::Install,
            AgentActionId::Update,
            AgentActionId::Launch,
        ] {
            let result =
                start_agent_action(start_request(AgentCatalogId::Omp, action, None), &state).await;
            assert_eq!(result, Err(AgentReasonCode::ActionNotSupported));
        }
    }

    #[tokio::test]
    async fn opencode_cli_requests_are_surface_not_supported() {
        let state = test_app_state();
        {
            let agent_id = AgentCatalogId::OpenCode;
            let result = start_agent_action(
                start_request(agent_id, AgentActionId::Install, Some(AgentSurface::Cli)),
                &state,
            )
            .await;
            assert_eq!(
                result,
                Err(AgentReasonCode::SurfaceNotSupported),
                "{agent_id:?} CLI must not reach a CLI executor"
            );
        }
    }

    #[tokio::test]
    async fn grok_cli_install_still_reaches_target_selection() {
        let state = test_app_state();
        let result = start_agent_action(
            start_request(
                AgentCatalogId::GrokBuild,
                AgentActionId::Install,
                Some(AgentSurface::Cli),
            ),
            &state,
        )
        .await;
        assert_eq!(result, Err(AgentReasonCode::TargetSelectionRequired));
    }

    #[tokio::test]
    async fn claude_desktop_install_is_rejected_before_target_or_source_lookup() {
        let state = test_app_state();
        let result = start_agent_action(
            start_request(
                AgentCatalogId::ClaudeCode,
                AgentActionId::Install,
                Some(AgentSurface::Desktop),
            ),
            &state,
        )
        .await;
        assert_eq!(result, Err(AgentReasonCode::SurfaceNotSupported));
    }

    #[tokio::test]
    async fn skipped_source_update_state_is_unavailable_only_for_install_only_products() {
        let install_only = AgentLifecyclePolicy {
            surfaces: &[AgentSurface::Desktop],
            install: true,
            update: false,
            launch: true,
            managed_desktop_source: None,
        };
        assert_eq!(
            skipped_desktop_source_update_state(&install_only, AgentInstallState::Installed),
            AgentUpdateState::Unavailable
        );
        let opencode =
            lifecycle_policy::lifecycle_policy(AgentCatalogId::OpenCode, AgentSurface::Desktop)
                .unwrap();
        assert_eq!(
            skipped_desktop_source_update_state(opencode, AgentInstallState::Unknown),
            AgentUpdateState::Unknown
        );
    }

    #[test]
    fn start_request_rejects_unknown_actions_and_command_fields() {
        assert!(
            serde_json::from_value::<StartAgentActionRequest>(serde_json::json!({
                "agentId": "claude-code",
                "action": "repair"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<StartAgentActionRequest>(serde_json::json!({
                "agentId": "codex",
                "action": "install",
                "command": "codex install"
            }))
            .is_err()
        );
    }

    #[test]
    fn opencode_routes_to_closed_helper_exe_product_without_reusing_grok_wire() {
        use fyagent_user_helper::UserHelperAction;

        assert_eq!(
            agent_helper_product(AgentCatalogId::OpenCode),
            Ok(AgentInstallerProduct::OpenCode)
        );
        let action = UserHelperAction::AgentExeInstall(AgentInstallerProduct::OpenCode);
        assert_eq!(action.wire_code(), 14);
        assert!(action.requires_package_bridge());
        assert_eq!(
            UserHelperAction::from_wire(5).map(UserHelperAction::wire_code),
            Some(5)
        );
        assert_eq!(
            UserHelperAction::from_wire(13).map(UserHelperAction::wire_code),
            Some(13)
        );
        assert_eq!(
            agent_helper_product(AgentCatalogId::ClaudeCode),
            Err(AgentReasonCode::ExecutorNotImplemented)
        );
        assert_eq!(
            agent_helper_product(AgentCatalogId::GrokBuild),
            Err(AgentReasonCode::ExecutorNotImplemented)
        );
    }
}
