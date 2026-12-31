#![cfg(test)]
use serde_json::{json, Value};

use super::*;

fn account_observation() -> AgentAuthObservationDto {
    AgentAuthObservationDto::Account {
        contract_version: AGENT_AUTH_CONTRACT_VERSION,
        agent_id: AgentCatalogId::ClaudeCode,
        ownership: AgentAuthOwnership::AgentOwned,
        authority: AgentAuthAuthority::Verified,
        state: AgentAuthAccountState::LoggedOut,
        allowed_intents: vec![AgentAuthIntent::Login, AgentAuthIntent::Logout],
        checked_at: "2026-08-30T00:00:00Z".into(),
        reason_codes: Vec::new(),
    }
}

#[test]
fn auth_request_denies_unknown_or_locator_fields() {
    let request = json!({
        "agentId": "claude-code",
        "intent": "login"
    });
    assert!(serde_json::from_value::<StartAgentAuthSessionRequest>(request).is_ok());

    for (field, value) in [
        ("url", json!("https://example.invalid")),
        ("path", json!("/tmp/claude")),
        ("command", json!("claude auth login")),
        ("token", json!("secret")),
        ("bypass", json!(true)),
    ] {
        let mut request = json!({
            "agentId": "claude-code",
            "intent": "login"
        });
        request
            .as_object_mut()
            .expect("request is an object")
            .insert(field.into(), value);
        assert!(
            serde_json::from_value::<StartAgentAuthSessionRequest>(request).is_err(),
            "unexpectedly accepted {field}"
        );
    }
}

#[test]
fn auth_observation_and_session_use_exact_bounded_wire_keys() {
    let observation = serde_json::to_value(account_observation()).unwrap();
    assert_eq!(
        sorted_keys(&observation),
        [
            "agentId",
            "allowedIntents",
            "authority",
            "checkedAt",
            "contractVersion",
            "kind",
            "ownership",
            "reasonCodes",
            "state",
        ]
    );
    let session = AgentAuthSessionSnapshot {
        contract_version: AGENT_AUTH_CONTRACT_VERSION,
        session_id: "123e4567-e89b-12d3-a456-426614174000".into(),
        agent_id: AgentCatalogId::ClaudeCode,
        intent: AgentAuthIntent::Login,
        stage: AgentAuthSessionStage::Verified,
        can_stop_waiting: false,
        outcome: Some(AgentAuthSessionOutcome::VerifiedLoggedIn),
        observation: account_observation(),
        reason_code: None,
    };
    let session = serde_json::to_value(session).unwrap();
    assert_eq!(
        sorted_keys(&session),
        [
            "agentId",
            "canStopWaiting",
            "contractVersion",
            "intent",
            "observation",
            "outcome",
            "reasonCode",
            "sessionId",
            "stage",
        ]
    );
    let wire = session.to_string();
    for forbidden in [
        "http://",
        "https://",
        "token",
        "secret",
        "executablePath",
        "command",
        "signer",
    ] {
        assert!(!wire.contains(forbidden), "wire leaked {forbidden}");
    }
}

#[test]
fn auth_capability_identifiers_are_canonical() {
    assert!(validate_opaque_auth_provider_id(&format!(
        "p1:{}",
        "a".repeat(32)
    )));
    assert!(!validate_opaque_auth_provider_id(&format!(
        "p1:{}",
        "A".repeat(32)
    )));
    assert!(validate_auth_session_id(
        "123e4567-e89b-12d3-a456-426614174000"
    ));
    assert!(!validate_auth_session_id(
        "123E4567-E89B-12D3-A456-426614174000"
    ));
}

#[test]
fn action_job_snapshot_carries_closed_transfer_telemetry() {
    let snapshot = AgentActionJobSnapshot {
        contract_version: AGENT_ACTION_CONTRACT_VERSION,
        job_id: "123e4567-e89b-12d3-a456-426614174000".into(),
        agent_id: AgentCatalogId::QoderWork,
        action: AgentActionId::Install,
        stage: AgentActionJobStage::Downloading,
        cancellable: true,
        reason_code: None,
        transfer: Some(AgentActionTransferSnapshot {
            phase: AgentActionTransferPhase::Download,
            completed_bytes: 1_048_576,
            total_bytes: Some(2_097_152),
            attempt: 1,
            max_attempts: 1,
            sequence: 2,
            observed_at: "2026-08-31T00:00:00Z".into(),
        }),
        surface: AgentSurface::Desktop,
    };
    let value = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(
        sorted_keys(&value),
        [
            "action",
            "agentId",
            "cancellable",
            "contractVersion",
            "jobId",
            "reasonCode",
            "stage",
            "surface",
            "transfer",
        ]
    );
    let transfer = value.get("transfer").and_then(Value::as_object).unwrap();
    assert_eq!(
        sorted_keys(&Value::Object(transfer.clone())),
        [
            "attempt",
            "completedBytes",
            "maxAttempts",
            "observedAt",
            "phase",
            "sequence",
            "totalBytes",
        ]
    );
    let wire = value.to_string();
    for forbidden in [
        "http://",
        "https://",
        "path",
        "url",
        "bytesPerSecond",
        "speed",
    ] {
        assert!(!wire.contains(forbidden), "wire leaked {forbidden}");
    }
    assert_eq!(
        AgentActionTransferSample::from_progress_bytes(8, 0, 1, 1).total_bytes,
        None
    );
    assert_eq!(
        AgentActionTransferSample::from_progress_bytes(12, 8, 1, 1).total_bytes,
        None
    );
}

#[test]
fn surface_contract_rejects_unknown_values_and_illegal_product_pairs() {
    assert!(serde_json::from_value::<AgentSurface>(json!("cli")).is_ok());
    assert!(serde_json::from_value::<AgentSurface>(json!("desktop")).is_ok());
    assert!(serde_json::from_value::<AgentSurface>(json!("web")).is_err());
    assert_eq!(
        legal_surfaces(AgentCatalogId::OpenCode),
        &[AgentSurface::Desktop]
    );
    assert_eq!(
        default_surface(AgentCatalogId::OpenCode),
        AgentSurface::Desktop
    );
    assert_eq!(
        default_surface(AgentCatalogId::QoderWork),
        AgentSurface::Desktop
    );
    assert_eq!(
        default_surface(AgentCatalogId::ClaudeCode),
        AgentSurface::Cli
    );
    assert!(!surface_is_legal(
        AgentCatalogId::QoderWork,
        AgentSurface::Cli
    ));
    assert!(surface_is_legal(
        AgentCatalogId::ClaudeCode,
        AgentSurface::Cli
    ));
    assert!(!surface_is_legal(
        AgentCatalogId::ClaudeCode,
        AgentSurface::Desktop
    ));
    assert_eq!(
        resolve_requested_surface(AgentCatalogId::OpenCode, None),
        Ok(AgentSurface::Desktop)
    );
    assert_eq!(
        resolve_requested_surface(AgentCatalogId::ClaudeCode, Some(AgentSurface::Cli)),
        Ok(AgentSurface::Cli)
    );
    assert_eq!(
        resolve_requested_surface(AgentCatalogId::QoderWork, Some(AgentSurface::Cli)),
        Err(AgentReasonCode::SurfaceNotSupported)
    );
    assert!(serde_json::from_value::<StartAgentActionRequest>(json!({
        "agentId": "opencode",
        "action": "install",
        "surface": "desktop"
    }))
    .is_ok());
    assert!(serde_json::from_value::<StartAgentActionRequest>(json!({
        "agentId": "opencode",
        "action": "install",
        "surface": "web"
    }))
    .is_err());
    assert!(serde_json::from_value::<StartAgentActionRequest>(json!({
        "agentId": "qoderwork",
        "action": "launch",
        "bundleId": "ai.opencode.desktop"
    }))
    .is_err());
}

#[test]
fn helper_reason_codes_round_trip_as_snake_case_wire_values() {
    let cases = [
        (
            AgentReasonCode::HelperObservationUnconfirmed,
            "helper_observation_unconfirmed",
        ),
        (AgentReasonCode::HelperNotPackaged, "helper_not_packaged"),
        (
            AgentReasonCode::HelperSignatureInvalid,
            "helper_signature_invalid",
        ),
        (
            AgentReasonCode::HelperInstallAuthorizationCancelled,
            "helper_install_authorization_cancelled",
        ),
        (
            AgentReasonCode::HelperInstallFailed,
            "helper_install_failed",
        ),
        (
            AgentReasonCode::HelperUpdateRequired,
            "helper_update_required",
        ),
        (
            AgentReasonCode::HelperDowngradeRejected,
            "helper_downgrade_rejected",
        ),
        (
            AgentReasonCode::HelperProtocolIncompatible,
            "helper_protocol_incompatible",
        ),
        (AgentReasonCode::HelperPeerRejected, "helper_peer_rejected"),
        (
            AgentReasonCode::OperationAuthorizationCancelled,
            "operation_authorization_cancelled",
        ),
        (
            AgentReasonCode::OperationAuthorizationInvalid,
            "operation_authorization_invalid",
        ),
        (
            AgentReasonCode::SourceCapabilityInvalid,
            "source_capability_invalid",
        ),
        (AgentReasonCode::SourceChanged, "source_changed"),
        (AgentReasonCode::TargetSlotInvalid, "target_slot_invalid"),
        (
            AgentReasonCode::HelperRemovalFailed,
            "helper_removal_failed",
        ),
        (AgentReasonCode::DownloadFailed, "download_failed"),
        (AgentReasonCode::DownloadTimeout, "download_timeout"),
        (AgentReasonCode::ChecksumMismatch, "checksum_mismatch"),
        (AgentReasonCode::PackageParseFailed, "package_parse_failed"),
        (
            AgentReasonCode::PackageIdentityMismatch,
            "package_identity_mismatch",
        ),
        (AgentReasonCode::PathNotWritable, "path_not_writable"),
    ];
    for (code, expected) in cases {
        assert_eq!(serde_json::to_value(code).unwrap(), json!(expected));
        assert_eq!(
            serde_json::from_value::<AgentReasonCode>(json!(expected)).unwrap(),
            code
        );
    }
    assert_eq!(
        serde_json::to_value(AgentReasonCode::ActionNotSupported).unwrap(),
        json!("action_not_supported")
    );
    assert_eq!(
        serde_json::from_value::<AgentReasonCode>(json!("action_not_supported")).unwrap(),
        AgentReasonCode::ActionNotSupported
    );
    assert!(serde_json::from_value::<AgentReasonCode>(json!("smjobbless")).is_err());
    assert_eq!(AGENT_ACTION_CONTRACT_VERSION, 4);
    assert_eq!(AGENT_INSTALL_READINESS_CONTRACT_VERSION, 5);
    assert_eq!(AGENT_INSTALL_READINESS_REVIEWED_AT, "2026-08-31");
}

fn sorted_keys(value: &Value) -> Vec<&str> {
    let mut keys = value
        .as_object()
        .expect("wire value is an object")
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    keys.sort_unstable();
    keys
}
