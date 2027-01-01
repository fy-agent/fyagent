#![cfg(test)]
use super::*;

fn candidate(stable_key: &str, evidence: InstallationEvidenceCode) -> ProbeCandidate {
    let mut candidate = ProbeCandidate {
        stable_key: stable_key.to_string(),
        revision: String::new(),
        scope: InstallationScope::CurrentUser,
        owner: InstallationOwner::VendorInstaller,
        package_kind: InstallationPackageKind::AppBundle,
        local_version: Some("1.0.0".to_string()),
        launch_eligible: true,
        install_eligible: false,
        update_eligible: true,
        reason_codes: Vec::new(),
        evidence_codes: vec![evidence],
        location_label: "~/Applications/App.app".to_string(),
        capability: InstallationTargetCapability::Desktop {
            path: PathBuf::from("/opaque-test"),
            scope: InstallationScope::CurrentUser,
            package_kind: InstallationPackageKind::AppBundle,
        },
    };
    refresh_candidate_revision(&mut candidate);
    candidate
}

#[test]
fn preflight_is_bound_to_exact_request_and_native_destination_and_consumed_once() {
    use super::super::preflight::{InstallExecution, InstallRuntime, PreparedInstallTarget};
    let store = AgentInstallationInventoryStore::new();
    let dto = project_and_store(
        AgentCatalogId::OpenCode,
        AgentSurface::Desktop,
        InventoryProbe {
            state_override: None,
            candidates: vec![candidate("one", InstallationEvidenceCode::KnownPath)],
            destinations: Vec::new(),
            reason_codes: Vec::new(),
        },
        &store,
    );
    let selected = &dto.candidates[0];
    let binding = PreparedInstallTarget {
        request: StartAgentActionRequest {
            agent_id: AgentCatalogId::OpenCode,
            action: AgentActionId::Update,
            expected_release_id: None,
            inventory_id: Some(dto.inventory_id.clone()),
            target_id: Some(selected.candidate_id.clone()),
            expected_target_revision: Some(selected.candidate_revision.clone()),
            surface: None,
        },
        paths: vec![PathBuf::from("/original")],
        runtime: InstallRuntime::NativeInstaller,
        execution: InstallExecution::CurrentUser,
        target_label: "Original".to_string(),
        download_url: None,
        storage_budget: super::super::preflight::storage_budget(
            AgentSurface::Desktop,
            InstallRuntime::NativeInstaller,
            None,
        )
        .unwrap(),
        plan: super::super::preflight::PreparedPlanPayload::Desktop,
        npm_target: None,
    };
    store
        .record_preflight(&dto.inventory_id, binding.clone())
        .unwrap();
    let mut changed = binding.clone();
    changed.paths = vec![PathBuf::from("/changed")];
    assert_eq!(
        store.consume_preflight(&dto.inventory_id, &changed),
        Err(AgentReasonCode::TargetChanged)
    );
    // Reconfirm after a failed comparison; no silent acceptance of the old record.
    assert_eq!(
        store.consume_preflight(&dto.inventory_id, &binding),
        Err(AgentReasonCode::TargetChanged)
    );
    let mut changed_source = binding.clone();
    changed_source.download_url = Some("https://opencode.ai/changed".to_string());
    let mut changed_budget = binding.clone();
    changed_budget.storage_budget = super::super::preflight::storage_budget(
        AgentSurface::Desktop,
        InstallRuntime::NativeInstaller,
        Some(4096),
    )
    .unwrap();
    for changed in [changed_source, changed_budget] {
        store
            .record_preflight(&dto.inventory_id, binding.clone())
            .unwrap();
        assert_eq!(
            store.consume_preflight(&dto.inventory_id, &changed),
            Err(AgentReasonCode::TargetChanged)
        );
    }
    let mut changed_dest = binding.clone();
    changed_dest.npm_target = Some(
        fyagent_user_helper::NpmTargetBinding::new(
            r"D:\npm-prefix",
            r"D:\npm\cache-a",
            r"C:\Users\alice\AppData\Local\Temp",
            r"C:\Program Files\nodejs\npm.cmd",
        )
        .unwrap(),
    );
    store
        .record_preflight(&dto.inventory_id, binding.clone())
        .unwrap();
    assert_eq!(
        store.consume_preflight(&dto.inventory_id, &changed_dest),
        Err(AgentReasonCode::TargetChanged)
    );
    store
        .record_preflight(&dto.inventory_id, binding.clone())
        .unwrap();
    store
        .consume_preflight(&dto.inventory_id, &binding)
        .unwrap();
    assert_eq!(
        store.consume_preflight(&dto.inventory_id, &binding),
        Err(AgentReasonCode::TargetChanged)
    );
}

#[test]
fn opaque_ids_and_revisions_are_bounded() {
    assert!(validate_opaque_inventory_id(&opaque_id("i1:")));
    assert!(validate_opaque_target_id(&opaque_id("c1:")));
    assert!(validate_opaque_target_id(&opaque_id("d1:")));
    assert!(validate_opaque_target_revision(&revision_for(&["a", "b"])));
}

#[test]
fn trusted_count_never_selects_the_first_of_multiple_candidates() {
    let probe = InventoryProbe {
        state_override: None,
        candidates: vec![
            candidate("one", InstallationEvidenceCode::BundleIdentity),
            candidate("two", InstallationEvidenceCode::BundleIdentity),
        ],
        destinations: Vec::new(),
        reason_codes: Vec::new(),
    };
    assert_eq!(probe.state(), InstallationInventoryState::Multiple);
}

#[test]
fn duplicate_evidence_merges_without_creating_a_second_candidate() {
    let merged = normalize_candidates(vec![
        candidate("same", InstallationEvidenceCode::KnownPath),
        candidate("same", InstallationEvidenceCode::BundleIdentity),
    ]);

    assert_eq!(merged.len(), 1);
    assert_eq!(
        merged[0].evidence_codes,
        vec![
            InstallationEvidenceCode::KnownPath,
            InstallationEvidenceCode::BundleIdentity,
        ]
    );
    assert!(merged[0].launch_eligible);
    assert!(merged[0].update_eligible);
}

#[test]
fn conflicting_duplicate_evidence_is_visible_but_not_executable() {
    let first = candidate("same", InstallationEvidenceCode::KnownPath);
    let mut conflicting = candidate("same", InstallationEvidenceCode::BundleIdentity);
    conflicting.scope = InstallationScope::AllUsers;
    refresh_candidate_revision(&mut conflicting);

    let merged = normalize_candidates(vec![first, conflicting]);

    assert_eq!(merged.len(), 1);
    assert!(!merged[0].launch_eligible);
    assert!(!merged[0].update_eligible);
    assert!(merged[0]
        .reason_codes
        .contains(&AgentReasonCode::CandidateConflict));
}

#[test]
fn location_projection_never_contains_a_user_profile() {
    let workbuddy = Path::new("C:/Users/Alice/AppData/Local/Programs/WorkBuddy/WorkBuddy.exe");
    assert_eq!(
        desktop_location_label(
            AgentCatalogId::WorkBuddy,
            InstallationScope::CurrentUser,
            InstallationPackageKind::AppBundle,
            workbuddy,
        ),
        "~/Applications/WorkBuddy.app"
    );
    assert_eq!(
        desktop_location_label(
            AgentCatalogId::WorkBuddy,
            InstallationScope::CurrentUser,
            InstallationPackageKind::Exe,
            workbuddy,
        ),
        "%LOCALAPPDATA%\\Programs\\WorkBuddy"
    );
    assert_eq!(
        desktop_location_label(
            AgentCatalogId::WorkBuddy,
            InstallationScope::Custom,
            InstallationPackageKind::Exe,
            workbuddy,
        ),
        "自定义位置（WorkBuddy）"
    );
}

#[test]
fn opencode_current_user_label_follows_installed_directory() {
    let label = |path: &str| {
        desktop_location_label(
            AgentCatalogId::OpenCode,
            InstallationScope::CurrentUser,
            InstallationPackageKind::Exe,
            Path::new(path),
        )
    };
    assert_eq!(
        label("C:/Users/Alice/AppData/Local/Programs/@opencodedesktop/OpenCode.exe"),
        "%LOCALAPPDATA%\\Programs\\@opencodedesktop"
    );
    assert_eq!(
        label("C:/Users/Alice/AppData/Local/Programs/@opencode-aidesktop/OpenCode.exe"),
        "%LOCALAPPDATA%\\Programs\\@opencode-aidesktop"
    );
    assert_eq!(
        label("C:/Users/Alice/AppData/Local/Programs/OpenCode/OpenCode.exe"),
        "%LOCALAPPDATA%\\Programs\\OpenCode"
    );
    assert_eq!(
        desktop_location_label(
            AgentCatalogId::OpenCode,
            InstallationScope::AllUsers,
            InstallationPackageKind::Exe,
            Path::new("C:/Program Files/@opencodedesktop/OpenCode.exe"),
        ),
        "%PROGRAMFILES%\\OpenCode"
    );
    assert_eq!(
        desktop_location_label(
            AgentCatalogId::QoderWork,
            InstallationScope::CurrentUser,
            InstallationPackageKind::Exe,
            Path::new("C:/Users/Alice/AppData/Local/Programs/@opencodedesktop/x.exe"),
        ),
        "%LOCALAPPDATA%\\Programs\\QoderWork CN"
    );
}

#[test]
fn windows_current_user_destination_labels() {
    assert_eq!(
        windows_current_user_destination_label(AgentCatalogId::OpenCode),
        "当前用户安装（默认位于 %LOCALAPPDATA%\\Programs\\@opencodedesktop）"
    );
    assert_eq!(
        windows_current_user_destination_label(AgentCatalogId::QoderWork),
        "当前用户安装（默认位于 %LOCALAPPDATA%\\Programs\\QoderWork CN）"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_fresh_destination_labels_match_installer_directories() {
    let label = |agent_id| {
        desktop_destinations(agent_id)
            .into_iter()
            .map(|destination| destination.location_label)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        label(AgentCatalogId::OpenCode),
        vec!["当前用户安装（默认位于 %LOCALAPPDATA%\\Programs\\@opencodedesktop）"]
    );
    assert_eq!(
        label(AgentCatalogId::QoderWork),
        vec!["当前用户安装（默认位于 %LOCALAPPDATA%\\Programs\\QoderWork CN）"]
    );
    assert_eq!(
        label(AgentCatalogId::WorkBuddy),
        vec!["由安装向导选择安装位置（可能触发 UAC）"]
    );
}

#[test]
fn incomplete_desktop_discovery_disables_fresh_destinations_and_stays_unknown() {
    let probe = project_desktop_discovery(
        AgentCatalogId::QoderWork,
        DesktopInstallationDiscovery {
            installations: Vec::new(),
            complete: false,
        },
    );

    assert_eq!(
        probe.state_override,
        Some(InstallationInventoryState::Unknown)
    );
    assert_eq!(
        probe.reason_codes,
        vec![AgentReasonCode::NativeProjectionUnavailable]
    );
    assert!(!probe.destinations.is_empty());
    assert!(probe.destinations.iter().all(|destination| {
        !destination.eligible
            && destination
                .reason_codes
                .contains(&AgentReasonCode::NativeProjectionUnavailable)
            && validate_opaque_target_revision(&destination.revision)
    }));
}

#[test]
fn windows_cli_probe_failures_project_honest_readiness_and_install_targets() {
    use crate::codex_desktop::error::{InstallerError, InstallerErrorCode};
    use crate::services::tooling::windows_helper_probe_failure_for_test;
    use serde_json::json;

    for (agent_id, tool) in [
        (AgentCatalogId::GrokBuild, "grok"),
        (AgentCatalogId::ClaudeCode, "claude"),
    ] {
        for (error_code, platform_code, recoverable) in [
            (
                InstallerErrorCode::WindowsDeploymentFailed,
                Some("helper_launch_pending"),
                true,
            ),
            (
                InstallerErrorCode::WindowsDeploymentFailed,
                Some("helper_handshake_interrupted"),
                true,
            ),
            (
                InstallerErrorCode::WindowsDeploymentFailed,
                Some("helper_pipe_interrupted"),
                true,
            ),
            (
                InstallerErrorCode::WindowsDeploymentFailed,
                Some("helper_quarantined"),
                true,
            ),
            (InstallerErrorCode::PlatformUnsupported, None, false),
            (InstallerErrorCode::WindowsDeploymentFailed, None, false),
        ] {
            let mut error =
                InstallerError::new(error_code).with_diagnostic_message("private diagnostic");
            if let Some(code) = platform_code {
                error = error.with_platform_error_code(code);
            }
            let version = windows_helper_probe_failure_for_test(tool, error);
            let observation = CliObservation::from_tool_version(&version);
            let observation = Some(&observation);
            let mut readiness = super::super::cli_readiness(agent_id, observation);
            super::super::apply_inventory_overlay(
                &mut readiness,
                &cli_inventory_readiness_projection(agent_id, observation),
            );
            let wire = serde_json::to_value(readiness).unwrap();
            let inventory = project_and_store(
                agent_id,
                AgentSurface::Cli,
                project_cli_observation(agent_id, observation),
                &AgentInstallationInventoryStore::new(),
            );

            assert!(inventory.candidates.is_empty());
            assert_eq!(inventory.fresh_destinations.len(), 1);
            assert_eq!(inventory.fresh_destinations[0].eligible, recoverable);
            assert!(!wire.to_string().contains("private diagnostic"));
            if recoverable {
                assert_eq!(wire["installState"], "unknown");
                assert_eq!(wire["inventoryState"], "unknown");
                assert_eq!(wire["updateState"], "unknown");
                assert_eq!(wire["allowedActions"], json!(["install"]));
                assert_eq!(wire["configurationEligibility"]["state"], "unknown");
                assert_eq!(
                    inventory.reason_codes,
                    vec![AgentReasonCode::HelperObservationUnconfirmed]
                );
                assert!(wire["reasonCodes"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("helper_observation_unconfirmed")));
            } else {
                assert_eq!(wire["installState"], "unavailable");
                assert_eq!(wire["allowedActions"], json!([]));
                assert!(wire["reasonCodes"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("interactive_user_unavailable")));
            }
        }
    }
}

#[test]
fn omp_cli_inventory_projects_detected_absent_and_probe_failure_without_destinations() {
    let detected = project_omp_cli_observation(Some(super::super::cli::CliObservation {
        detected: true,
        runnable: true,
        local_version: None,
        latest_version: None,
        unavailable: false,
        unconfirmed: false,
        update_supported: false,
    }));
    assert_eq!(detected.state(), InstallationInventoryState::Single);
    assert_eq!(detected.candidates.len(), 1);
    assert!(detected.destinations.is_empty());
    assert_eq!(detected.candidates[0].local_version, None);
    assert_eq!(detected.candidates[0].owner, InstallationOwner::Unknown);
    assert_eq!(
        detected.candidates[0].package_kind,
        InstallationPackageKind::Unknown
    );
    assert!(detected.candidates[0].launch_eligible);
    assert!(!detected.candidates[0].install_eligible);
    assert!(!detected.candidates[0].update_eligible);
    assert_eq!(detected.candidates[0].location_label, "Oh My Pi CLI");

    let store = AgentInstallationInventoryStore::new();
    let dto = project_and_store(AgentCatalogId::Omp, AgentSurface::Cli, detected, &store);
    assert_eq!(dto.state, InstallationInventoryState::Single);
    assert_eq!(dto.candidates.len(), 1);
    assert!(dto.fresh_destinations.is_empty());
    assert!(!dto.candidates[0].launch_eligible);
    assert!(!dto.candidates[0].install_eligible);
    assert!(!dto.candidates[0].update_eligible);

    let absent = project_omp_cli_observation(Some(super::super::cli::CliObservation {
        detected: false,
        runnable: false,
        local_version: Some("18.12.5".to_string()),
        latest_version: None,
        unavailable: false,
        unconfirmed: false,
        update_supported: false,
    }));
    assert_eq!(absent.state(), InstallationInventoryState::NotObserved);
    assert!(absent.candidates.is_empty());
    assert!(absent.destinations.is_empty());

    let failed = project_omp_cli_observation(None);
    assert_eq!(failed.state(), InstallationInventoryState::Unknown);
    assert_eq!(failed.reason_codes, vec![AgentReasonCode::RefreshRequired]);
    assert!(failed.candidates.is_empty());
    assert!(failed.destinations.is_empty());
}

#[test]
fn complete_desktop_discovery_without_candidates_is_not_observed_and_keeps_fresh_destinations() {
    for agent_id in [
        AgentCatalogId::QoderWork,
        AgentCatalogId::TraeWork,
        AgentCatalogId::WorkBuddy,
        AgentCatalogId::OpenCode,
    ] {
        let probe = project_desktop_discovery(
            agent_id,
            DesktopInstallationDiscovery {
                installations: Vec::new(),
                complete: true,
            },
        );

        assert_eq!(probe.state(), InstallationInventoryState::NotObserved);
        assert!(probe.reason_codes.is_empty());
        assert!(!probe.destinations.is_empty());
        assert!(probe.destinations.iter().all(|destination| {
            !destination
                .reason_codes
                .contains(&AgentReasonCode::NativeProjectionUnavailable)
        }));

        #[cfg(target_os = "windows")]
        assert!(probe
            .destinations
            .iter()
            .all(|destination| destination.eligible));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn system_update_gate_tracks_runtime_and_fixed_product_policy() {
    assert_eq!(
        macos_system_update_gate(AgentCatalogId::OpenCode, InstallationScope::AllUsers, false,),
        (false, Some(AgentReasonCode::AuthorizationRequired))
    );
    assert_eq!(
        macos_system_update_gate(AgentCatalogId::OpenCode, InstallationScope::AllUsers, true,),
        (true, None)
    );
    assert_eq!(
        macos_system_update_gate(
            AgentCatalogId::ClaudeCode,
            InstallationScope::AllUsers,
            true,
        ),
        (false, Some(AgentReasonCode::TargetScopeUnsupported))
    );
    assert_eq!(
        macos_system_update_gate(
            AgentCatalogId::OpenCode,
            InstallationScope::CurrentUser,
            false,
        ),
        (true, None)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn system_destination_is_visible_but_requires_authorization() {
    let store = AgentInstallationInventoryStore::new();
    let probe = InventoryProbe {
        state_override: Some(InstallationInventoryState::NotObserved),
        candidates: Vec::new(),
        destinations: desktop_destinations(AgentCatalogId::QoderWork),
        reason_codes: Vec::new(),
    };
    let dto = project_and_store(
        AgentCatalogId::QoderWork,
        AgentSurface::Desktop,
        probe,
        &store,
    );
    let system = dto
        .fresh_destinations
        .iter()
        .find(|destination| destination.scope == InstallationScope::AllUsers)
        .expect("system destination remains user-visible");

    assert!(!system.eligible);
    assert!(system.requires_elevation);
    assert_eq!(
        system.reason_codes,
        vec![AgentReasonCode::AuthorizationRequired]
    );
    let snapshot = store
        .snapshot_target(
            &dto.inventory_id,
            AgentCatalogId::QoderWork,
            &system.destination_id,
            &system.destination_revision,
        )
        .unwrap();
    assert_eq!(
        validate_snapshot_target(
            AgentActionId::Install,
            snapshot,
            InventoryProbe {
                state_override: Some(InstallationInventoryState::NotObserved),
                candidates: Vec::new(),
                destinations: desktop_destinations(AgentCatalogId::QoderWork),
                reason_codes: Vec::new(),
            },
        ),
        Err(AgentReasonCode::AuthorizationRequired)
    );
}

#[test]
fn blocked_update_preserves_its_closed_reason() {
    let store = AgentInstallationInventoryStore::new();
    let mut blocked = candidate("system", InstallationEvidenceCode::BundleIdentity);
    blocked.scope = InstallationScope::AllUsers;
    blocked.update_eligible = false;
    blocked.reason_codes = vec![AgentReasonCode::AuthorizationRequired];
    blocked.capability = InstallationTargetCapability::Desktop {
        path: PathBuf::from("/Applications/App.app"),
        scope: InstallationScope::AllUsers,
        package_kind: InstallationPackageKind::AppBundle,
    };
    refresh_candidate_revision(&mut blocked);
    let probe = InventoryProbe {
        state_override: None,
        candidates: vec![blocked.clone()],
        destinations: Vec::new(),
        reason_codes: Vec::new(),
    };
    let dto = project_and_store(
        AgentCatalogId::WorkBuddy,
        AgentSurface::Desktop,
        probe,
        &store,
    );
    let projected = dto.candidates.first().expect("candidate projection");
    let snapshot = store
        .snapshot_target(
            &dto.inventory_id,
            AgentCatalogId::WorkBuddy,
            &projected.candidate_id,
            &projected.candidate_revision,
        )
        .unwrap();

    assert_eq!(
        validate_snapshot_target(
            AgentActionId::Update,
            snapshot,
            InventoryProbe {
                state_override: None,
                candidates: vec![blocked],
                destinations: Vec::new(),
                reason_codes: Vec::new(),
            },
        ),
        Err(AgentReasonCode::AuthorizationRequired)
    );
}

#[test]
fn managed_desktop_inventory_preserves_update_and_launch_eligibility() {
    let store = AgentInstallationInventoryStore::new();
    let mut installed = candidate("app", InstallationEvidenceCode::BundleIdentity);
    installed.update_eligible = true;
    installed.launch_eligible = true;
    refresh_candidate_revision(&mut installed);
    let probe = InventoryProbe {
        state_override: None,
        candidates: vec![installed],
        destinations: Vec::new(),
        reason_codes: Vec::new(),
    };
    let dto = project_and_store(
        AgentCatalogId::QoderWork,
        AgentSurface::Desktop,
        probe,
        &store,
    );
    let projected = dto.candidates.first().expect("candidate");
    assert!(projected.launch_eligible);
    assert!(!projected.update_eligible);
    assert!(!projected.install_eligible);

    let readiness = project_readiness(
        AgentCatalogId::TraeWork,
        AgentSurface::Desktop,
        InventoryProbe {
            state_override: None,
            candidates: vec![candidate("app", InstallationEvidenceCode::BundleIdentity)],
            destinations: Vec::new(),
            reason_codes: Vec::new(),
        },
    );
    assert!(readiness.single_launch_eligible);
    assert!(!readiness.single_update_eligible);
}

#[test]
fn desktop_opencode_keeps_update_eligibility_but_retired_claude_desktop_does_not() {
    let store = AgentInstallationInventoryStore::new();
    for agent_id in [AgentCatalogId::OpenCode, AgentCatalogId::ClaudeCode] {
        let mut installed = candidate("app", InstallationEvidenceCode::BundleIdentity);
        installed.update_eligible = true;
        refresh_candidate_revision(&mut installed);
        let dto = project_and_store(
            agent_id,
            AgentSurface::Desktop,
            InventoryProbe {
                state_override: None,
                candidates: vec![installed],
                destinations: Vec::new(),
                reason_codes: Vec::new(),
            },
            &store,
        );
        assert_eq!(
            dto.candidates[0].update_eligible,
            agent_id == AgentCatalogId::OpenCode,
            "desktop evidence must not authorize a Claude CLI mutation"
        );
        assert!(dto.surface.is_none());
    }
}
