//! Catalog → Tooling adapter. Do not copy lifecycle command construction.

use super::types::AgentReasonCode;
use crate::services::external_agents::AgentCatalogId;
use crate::services::tooling::{self, ToolVersion};

pub const CLAUDE_TOOL_ID: &str = "claude";
pub const GROK_TOOL_ID: &str = "grok";
pub const OPENCODE_TOOL_ID: &str = "opencode";

pub fn tooling_id_for(agent_id: AgentCatalogId) -> Option<&'static str> {
    match agent_id {
        AgentCatalogId::ClaudeCode => Some(CLAUDE_TOOL_ID),
        AgentCatalogId::GrokBuild => Some(GROK_TOOL_ID),
        AgentCatalogId::OpenCode => Some(OPENCODE_TOOL_ID),
        AgentCatalogId::QoderWork
        | AgentCatalogId::TraeWork
        | AgentCatalogId::WorkBuddy
        | AgentCatalogId::Codex
        | AgentCatalogId::Omp => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliObservation {
    pub detected: bool,
    pub runnable: bool,
    pub local_version: Option<String>,
    pub latest_version: Option<String>,
    pub unavailable: bool,
    /// The Windows helper could not confirm the observation.
    /// Readiness stays `unknown`; the CLI is neither unavailable nor absent.
    pub unconfirmed: bool,
    pub update_supported: bool,
}

impl CliObservation {
    pub fn from_tool_version(version: &ToolVersion) -> Self {
        let unconfirmed = cli_error_is_unconfirmed(version.error());
        let unavailable = !unconfirmed
            && cli_unavailable(
                version.error(),
                version.local_version().is_some(),
                version.installed_but_broken(),
            );
        Self {
            detected: version.is_detected(),
            runnable: version.local_version().is_some() && !version.installed_but_broken(),
            local_version: version.local_version().map(str::to_string),
            latest_version: version.latest_version().map(str::to_string),
            unavailable,
            unconfirmed,
            update_supported: version.name() != CLAUDE_TOOL_ID
                || version.distribution_owner() == Some("official_npm"),
        }
    }
}

fn cli_unavailable(error: Option<&str>, has_local: bool, installed_but_broken: bool) -> bool {
    if has_local || installed_but_broken {
        return false;
    }
    match error {
        Some(message) if cli_error_is_absence(message) => false,
        Some(_) => true,
        None => false,
    }
}

fn cli_error_is_unconfirmed(error: Option<&str>) -> bool {
    error == Some(tooling::WINDOWS_HELPER_UNCONFIRMED_MESSAGE)
}

fn cli_error_is_absence(message: &str) -> bool {
    message.to_ascii_lowercase().contains("not installed")
}

pub async fn observe_cli(agent_id: AgentCatalogId) -> Option<CliObservation> {
    let tool = tooling_id_for(agent_id)?;
    let versions = tooling::get_tool_versions(Some(vec![tool.to_string()]))
        .await
        .ok()?;
    versions
        .iter()
        .find(|version| version.name() == tool)
        .map(CliObservation::from_tool_version)
}

pub fn omp_observation_from_discovery(
    discovery: &crate::omp_config::OmpCliDiscovery,
) -> CliObservation {
    CliObservation {
        detected: discovery.detected,
        runnable: discovery.detected,
        local_version: discovery
            .detected
            .then(|| discovery.version.clone())
            .flatten(),
        latest_version: None,
        unavailable: false,
        unconfirmed: false,
        update_supported: false,
    }
}

pub async fn observe_omp_cli() -> Option<CliObservation> {
    crate::omp_config::discover_omp_cli()
        .await
        .ok()
        .map(|discovery| omp_observation_from_discovery(&discovery))
}

pub async fn run_cli_lifecycle(
    agent_id: AgentCatalogId,
    action: super::types::AgentActionId,
    confirmed_manifest: Option<&crate::services::tooling::grok_npm::GrokNpmManifest>,
    confirmed_npm_target: Option<fyagent_user_helper::NpmTargetBinding>,
) -> Result<(), AgentReasonCode> {
    let tool = tooling_id_for(agent_id).ok_or(AgentReasonCode::ExecutorNotImplemented)?;
    let lifecycle = match action {
        super::types::AgentActionId::Install => "install",
        super::types::AgentActionId::Update => "update",
        _ => return Err(AgentReasonCode::ExecutorNotImplemented),
    };
    if agent_id == AgentCatalogId::ClaudeCode {
        return tooling::run_claude_cli_lifecycle_with_manifest(
            lifecycle,
            confirmed_manifest,
            confirmed_npm_target,
        )
        .await
        .map_err(AgentReasonCode::from);
    }
    tooling::run_tool_lifecycle_action_with_manifest(
        vec![tool.to_string()],
        lifecycle.to_string(),
        confirmed_manifest,
        confirmed_npm_target,
    )
    .await
    .map_err(|error| map_cli_lifecycle_error(&error))
}

fn map_cli_lifecycle_error(error: &str) -> AgentReasonCode {
    if error == tooling::WINDOWS_HELPER_UNCONFIRMED_MESSAGE {
        AgentReasonCode::HelperObservationUnconfirmed
    } else if error.contains("elevated Windows")
        || error.contains("unavailable for the current Windows user")
    {
        AgentReasonCode::InteractiveUserUnavailable
    } else if error.contains("confirmed npm install destination")
        || error.contains("确认后的 npm 安装目标")
    {
        AgentReasonCode::TargetChanged
    } else if error.contains("enough disk space") {
        AgentReasonCode::InsufficientDiskSpace
    } else if error.contains("conflicting global CLI") {
        AgentReasonCode::CandidateConflict
    } else if error.contains("Codex CLI lifecycle")
        || error.contains("only available for Grok Build")
    {
        AgentReasonCode::ExecutorNotImplemented
    } else {
        AgentReasonCode::SourceNotVerified
    }
}

impl From<tooling::ClaudeLifecycleError> for AgentReasonCode {
    fn from(error: tooling::ClaudeLifecycleError) -> Self {
        use tooling::ClaudeLifecycleError;
        match error {
            ClaudeLifecycleError::UnsupportedAction => Self::ActionNotSupported,
            ClaudeLifecycleError::OperationConflict => Self::OperationConflict,
            ClaudeLifecycleError::HostMissing => Self::ToolHostMissing,
            ClaudeLifecycleError::OwnerUnsupported => Self::ToolOwnerUnsupported,
            ClaudeLifecycleError::SourceUnverified => Self::SourceNotVerified,
            ClaudeLifecycleError::TargetChanged => Self::TargetChanged,
            ClaudeLifecycleError::ExecutionFailed => Self::InstallerExitedNonzero,
            ClaudeLifecycleError::VerificationFailed => Self::InstallationVerificationFailed,
            ClaudeLifecycleError::HelperUnconfirmed => Self::HelperObservationUnconfirmed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_maps_only_the_three_cli_agents() {
        assert_eq!(tooling_id_for(AgentCatalogId::ClaudeCode), Some("claude"));
        assert_eq!(tooling_id_for(AgentCatalogId::GrokBuild), Some("grok"));
        assert_eq!(tooling_id_for(AgentCatalogId::OpenCode), Some("opencode"));
        assert_eq!(tooling_id_for(AgentCatalogId::Codex), None);
        assert_eq!(tooling_id_for(AgentCatalogId::QoderWork), None);
        assert_eq!(tooling_id_for(AgentCatalogId::TraeWork), None);
        assert_eq!(tooling_id_for(AgentCatalogId::WorkBuddy), None);
        assert_eq!(tooling_id_for(AgentCatalogId::Omp), None);
    }

    #[test]
    fn omp_discovery_projection_trusts_detection_and_preserves_optional_version() {
        for (version, expected_version) in
            [(Some("18.12.5".to_string()), Some("18.12.5")), (None, None)]
        {
            let discovery = crate::omp_config::OmpCliDiscovery {
                detected: true,
                version,
                executable_path: Some("C:/Users/Alice/AppData/Local/omp/omp.exe".to_string()),
            };
            let observation = omp_observation_from_discovery(&discovery);
            assert!(observation.detected);
            assert!(observation.runnable);
            assert_eq!(observation.local_version.as_deref(), expected_version);
            assert!(!observation.update_supported);
        }

        let absent_with_stale_version = crate::omp_config::OmpCliDiscovery {
            detected: false,
            version: Some("18.12.5".to_string()),
            executable_path: None,
        };
        let observation = omp_observation_from_discovery(&absent_with_stale_version);
        assert!(!observation.detected);
        assert!(!observation.runnable);
        assert_eq!(observation.local_version, None);
    }

    #[test]
    fn mapping_never_routes_gemini_hermes_or_openclaw() {
        for id in [
            AgentCatalogId::ClaudeCode,
            AgentCatalogId::GrokBuild,
            AgentCatalogId::OpenCode,
        ] {
            let tool = tooling_id_for(id).unwrap();
            assert_ne!(tool, "gemini");
            assert_ne!(tool, "hermes");
            assert_ne!(tool, "openclaw");
            assert_ne!(tool, "codex");
        }
    }

    #[test]
    fn absent_cli_is_installable_not_unavailable() {
        assert!(!cli_unavailable(
            Some("not installed or not executable"),
            false,
            false
        ));
        assert!(!cli_unavailable(
            Some("Grok Build is not installed for the current user"),
            false,
            false
        ));
        assert!(!cli_unavailable(None, false, false));
        assert!(!cli_unavailable(Some("host missing"), true, false));
        assert!(!cli_unavailable(Some("host missing"), false, true));
    }

    #[test]
    fn helper_unconfirmed_error_is_unknown_not_unavailable() {
        let message = Some(tooling::WINDOWS_HELPER_UNCONFIRMED_MESSAGE);
        assert!(cli_error_is_unconfirmed(message));
        assert!(!cli_error_is_absence(
            tooling::WINDOWS_HELPER_UNCONFIRMED_MESSAGE
        ));
        assert!(!cli_error_is_unconfirmed(Some(
            "Grok Build is unavailable for the current Windows user."
        )));
        assert!(!cli_error_is_unconfirmed(Some(
            "Claude Code is not installed"
        )));
        assert!(!cli_error_is_unconfirmed(None));
    }

    #[test]
    fn inspection_boundary_errors_stay_unavailable() {
        assert!(cli_unavailable(
            Some(
                "CLI inspection and lifecycle actions are unavailable in the elevated Windows release."
            ),
            false,
            false
        ));
        assert!(cli_unavailable(
            Some("Grok Build is unavailable for the current Windows user."),
            false,
            false
        ));
        assert!(cli_unavailable(
            Some("The official Grok Build host is unavailable"),
            false,
            false
        ));
    }

    #[test]
    fn grok_lifecycle_maps_unconfirmed_helper_separately_from_unavailable_user() {
        assert_eq!(
            map_cli_lifecycle_error(tooling::WINDOWS_HELPER_UNCONFIRMED_MESSAGE),
            AgentReasonCode::HelperObservationUnconfirmed
        );
        assert_eq!(
            map_cli_lifecycle_error("Grok Build is unavailable for the current Windows user."),
            AgentReasonCode::InteractiveUserUnavailable
        );
        assert_eq!(
            map_cli_lifecycle_error(
                "CLI inspection and lifecycle actions are unavailable in the elevated Windows release."
            ),
            AgentReasonCode::InteractiveUserUnavailable
        );
        assert_eq!(
            map_cli_lifecycle_error("confirmed npm install destination changed"),
            AgentReasonCode::TargetChanged
        );
        assert_eq!(
            map_cli_lifecycle_error("not enough disk space"),
            AgentReasonCode::InsufficientDiskSpace
        );
        assert_eq!(
            map_cli_lifecycle_error("conflicting global CLI found"),
            AgentReasonCode::CandidateConflict
        );
    }
}
