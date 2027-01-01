#![cfg(test)]
use super::super::types::{
    AgentAuthAuthority, AgentAuthOwnership, AgentAuthProviderConnectionState,
    AgentAuthProviderSummaryDto,
};
use super::*;

fn account(state: AgentAuthAccountState) -> AgentAuthObservationDto {
    AgentAuthObservationDto::Account {
        contract_version: AGENT_AUTH_CONTRACT_VERSION,
        agent_id: AgentCatalogId::ClaudeCode,
        ownership: AgentAuthOwnership::AgentOwned,
        authority: AgentAuthAuthority::Verified,
        state,
        allowed_intents: vec![AgentAuthIntent::Login, AgentAuthIntent::Logout],
        checked_at: "2026-08-30T00:00:00Z".into(),
        reason_codes: Vec::new(),
    }
}

fn providers(ids: &[&str]) -> AgentAuthObservationDto {
    AgentAuthObservationDto::ProviderConnections {
        contract_version: AGENT_AUTH_CONTRACT_VERSION,
        agent_id: AgentCatalogId::OpenCode,
        ownership: AgentAuthOwnership::ProviderOwned,
        authority: AgentAuthAuthority::Verified,
        state: if ids.is_empty() {
            AgentAuthProviderConnectionState::Empty
        } else {
            AgentAuthProviderConnectionState::Configured
        },
        providers: ids
            .iter()
            .map(|id| AgentAuthProviderSummaryDto {
                provider_id: (*id).into(),
                label: "Provider".into(),
            })
            .collect(),
        allowed_intents: vec![AgentAuthIntent::ConnectProvider, AgentAuthIntent::Logout],
        checked_at: "2026-08-30T00:00:00Z".into(),
        reason_codes: Vec::new(),
    }
}

fn request(agent_id: AgentCatalogId, intent: AgentAuthIntent) -> StartAgentAuthSessionRequest {
    StartAgentAuthSessionRequest {
        agent_id,
        intent,
        provider_id: None,
        inventory_id: None,
        target_id: None,
        expected_target_revision: None,
    }
}

#[test]
fn store_enforces_per_agent_single_flight_and_terminal_immutability() {
    let store = AgentAuthSessionStore::new();
    let (first, _) = store
        .start(
            AgentCatalogId::ClaudeCode,
            AgentAuthIntent::Login,
            account(AgentAuthAccountState::LoggedOut),
        )
        .unwrap();
    assert_eq!(
        store
            .start(
                AgentCatalogId::ClaudeCode,
                AgentAuthIntent::Logout,
                account(AgentAuthAccountState::LoggedOut),
            )
            .err(),
        Some(AgentAuthReasonCode::OperationConflict)
    );
    store
        .transition(
            &first.session_id,
            AgentAuthSessionStage::Failed,
            account(AgentAuthAccountState::LoggedOut),
            Some(AgentAuthSessionOutcome::Failed),
            Some(AgentAuthReasonCode::CommandFailed),
        )
        .unwrap();
    assert_eq!(
        store.transition(
            &first.session_id,
            AgentAuthSessionStage::Verified,
            account(AgentAuthAccountState::LoggedIn),
            Some(AgentAuthSessionOutcome::VerifiedLoggedIn),
            None,
        ),
        Err(AgentAuthReasonCode::OperationConflict)
    );
    assert!(store
        .start(
            AgentCatalogId::ClaudeCode,
            AgentAuthIntent::Login,
            account(AgentAuthAccountState::LoggedOut),
        )
        .is_ok());
}

#[test]
fn active_session_can_be_recovered_by_agent_until_it_becomes_terminal() {
    let store = AgentAuthSessionStore::new();
    let (snapshot, _) = store
        .start(
            AgentCatalogId::ClaudeCode,
            AgentAuthIntent::Login,
            account(AgentAuthAccountState::LoggedOut),
        )
        .unwrap();
    assert_eq!(
        store
            .active_for_agent(AgentCatalogId::ClaudeCode)
            .map(|current| current.session_id),
        Some(snapshot.session_id.clone())
    );
    assert!(store.active_for_agent(AgentCatalogId::OpenCode).is_none());

    store
        .transition(
            &snapshot.session_id,
            AgentAuthSessionStage::Failed,
            account(AgentAuthAccountState::LoggedOut),
            Some(AgentAuthSessionOutcome::Failed),
            Some(AgentAuthReasonCode::CommandFailed),
        )
        .unwrap();
    assert!(store.active_for_agent(AgentCatalogId::ClaudeCode).is_none());
}

#[test]
fn stop_waiting_is_terminal_without_claiming_external_cancellation() {
    let store = AgentAuthSessionStore::new();
    let (session, stop) = store
        .start(
            AgentCatalogId::ClaudeCode,
            AgentAuthIntent::Login,
            account(AgentAuthAccountState::LoggedOut),
        )
        .unwrap();
    store
        .transition(
            &session.session_id,
            AgentAuthSessionStage::Launching,
            account(AgentAuthAccountState::LoggedOut),
            None,
            None,
        )
        .unwrap();
    store
        .transition(
            &session.session_id,
            AgentAuthSessionStage::AwaitingUser,
            account(AgentAuthAccountState::LoggedOut),
            None,
            None,
        )
        .unwrap();
    let stopped = store.stop_waiting(&session.session_id).unwrap();
    assert_eq!(stopped.stage, AgentAuthSessionStage::Cancelled);
    assert_eq!(
        stopped.reason_code,
        Some(AgentAuthReasonCode::MonitoringStopped)
    );
    assert!(stop.load(Ordering::Acquire));
}

#[test]
fn verification_requires_authoritative_target_change() {
    assert_eq!(
        verified_outcome(
            &request(AgentCatalogId::ClaudeCode, AgentAuthIntent::Login),
            &account(AgentAuthAccountState::LoggedOut),
            &account(AgentAuthAccountState::LoggedIn),
        ),
        Some(AgentAuthSessionOutcome::VerifiedLoggedIn)
    );
    let mut connect = request(AgentCatalogId::OpenCode, AgentAuthIntent::ConnectProvider);
    assert_eq!(
        verified_outcome(
            &connect,
            &providers(&[]),
            &providers(&["p1:00000000000000000000000000000000"]),
        ),
        Some(AgentAuthSessionOutcome::VerifiedProviderChange)
    );
    connect.provider_id = None;
    assert_eq!(
        verified_outcome(&connect, &providers(&[]), &providers(&[])),
        None
    );
}

#[test]
fn bounded_history_evicts_terminal_sessions_behind_an_active_oldest_record() {
    let store = AgentAuthSessionStore::new();
    let (active, _) = store
        .start(
            AgentCatalogId::ClaudeCode,
            AgentAuthIntent::Login,
            account(AgentAuthAccountState::LoggedOut),
        )
        .unwrap();

    for _ in 0..(MAX_AUTH_SESSIONS + 16) {
        let (session, _) = store
            .start(
                AgentCatalogId::GrokBuild,
                AgentAuthIntent::Login,
                handoff_observation(),
            )
            .unwrap();
        store
            .transition(
                &session.session_id,
                AgentAuthSessionStage::Launching,
                handoff_observation(),
                None,
                None,
            )
            .unwrap();
        store
            .transition(
                &session.session_id,
                AgentAuthSessionStage::HandoffComplete,
                handoff_observation(),
                Some(AgentAuthSessionOutcome::HandoffOnly),
                Some(AgentAuthReasonCode::HandoffOnly),
            )
            .unwrap();
    }

    let cache = store
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert!(cache.records.len() <= MAX_AUTH_SESSIONS);
    assert!(cache.records.contains_key(&active.session_id));
    assert_eq!(
        cache.active_by_agent.get(&AgentCatalogId::ClaudeCode),
        Some(&active.session_id)
    );
}

fn handoff_observation() -> AgentAuthObservationDto {
    AgentAuthObservationDto::HandoffOnly {
        contract_version: AGENT_AUTH_CONTRACT_VERSION,
        agent_id: AgentCatalogId::GrokBuild,
        ownership: AgentAuthOwnership::AgentOwned,
        authority: AgentAuthAuthority::Unverified,
        allowed_intents: vec![AgentAuthIntent::Login, AgentAuthIntent::Logout],
        checked_at: "2026-08-30T00:00:00Z".into(),
        reason_codes: vec![AgentAuthReasonCode::HandoffOnly],
    }
}
