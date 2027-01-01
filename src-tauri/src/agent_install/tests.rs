#![cfg(test)]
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
        let readiness =
            cli_readiness_from_observation(agent_id, Some(&observation), AgentAuthState::Unknown);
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

    let absent = inventory_projection(InstallationInventoryState::NotObserved, None, false, false);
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
        settle_windows_vendor_installer_outcome(Err(AgentReasonCode::InstallerProcessUnobservable)),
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
            start_agent_action(start_request(agent_id, AgentActionId::Update, None), &state).await;
        assert_eq!(
            result,
            Err(AgentReasonCode::ActionNotSupported),
            "{agent_id:?} must not admit FyAgent one-click update"
        );
    }
    for agent_id in [AgentCatalogId::ClaudeCode, AgentCatalogId::OpenCode] {
        let result =
            start_agent_action(start_request(agent_id, AgentActionId::Update, None), &state).await;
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
