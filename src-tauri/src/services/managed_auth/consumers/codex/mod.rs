//! Codex Managed Auth consumer: observation, delta, auth swap, and projection.

mod auth_document;
mod delta;
mod observation;
mod project;
mod swap;

pub(crate) use auth_document::{verified_member, CodexChatGptAuthDocument, CodexNativeAuthState};
pub(crate) use delta::{plan_codex_managed_auth_delta, CodexManagedAuthDelta};
pub(crate) use observation::{
    auth_matches_account, live_chatgpt_account_id, observe_managed_auth, revision_for_bytes,
    CodexManagedAuthObservation,
};
pub(crate) use project::{
    live_codex_requires_restart_for_app, materialize_from_bundle, project_under_guard,
    restore_unofficial_codex_selector, CodexProjectionOutcome,
};
#[cfg(test)]
pub(crate) use swap::FAIL_AFTER_REPLACE;
pub(crate) use swap::{auth_path_in, capture_auth_preimage};

use crate::services::managed_auth::{
    stable_connection_id, ConnectionRecord, CredentialPurpose, CredentialStatus,
    CredentialWithIdentity, ManagedAuthConnectionAction, ManagedAuthConnectionState,
    ManagedAuthConnectionSummary, ManagedAuthConsumer, ManagedAuthCredentialManager,
    ManagedAuthProvider, ManagedAuthReasonCode, RefreshOwner,
};

pub(crate) fn file_projection_enabled() -> bool {
    // Retained as a soft helper for call sites that only need "is file projection
    // generally available". Unsupported stores still fail closed at plan time.
    true
}

pub(crate) fn observe_codex_home(codex_home: &std::path::Path) -> CodexManagedAuthObservation {
    observe_managed_auth(codex_home)
}

pub(crate) fn connection_summary(
    observation: &CodexManagedAuthObservation,
    account: Option<&CredentialWithIdentity>,
    connection: Option<&ConnectionRecord>,
    all_accounts: &[CredentialWithIdentity],
    checked_at: String,
) -> ManagedAuthConnectionSummary {
    let connection_id = connection
        .map(|row| row.connection_id.clone())
        .unwrap_or_else(|| stable_connection_id(ManagedAuthConsumer::Codex, "", "openai"));
    let revision = observation.connection_revision();

    if !observation.effective_store.allows_native_file_projection() {
        return ManagedAuthConnectionSummary {
            connection_id,
            revision,
            consumer: ManagedAuthConsumer::Codex,
            target_id: None,
            target_label: None,
            provider: Some(ManagedAuthProvider::Openai),
            account_id: None,
            auth_status: ManagedAuthConnectionState::Unavailable,
            credential_manager: ManagedAuthCredentialManager::Unavailable,
            request_mode: observation.request_mode,
            request_provider_label: observation.request_provider_label.clone(),
            official_session_preserved: None,
            pending_restart: false,
            allowed_actions: vec![ManagedAuthConnectionAction::Refresh],
            checked_at,
            reason_codes: vec![ManagedAuthReasonCode::NativeProjectionUnavailable],
        };
    }

    let bound = connection
        .and_then(|row| row.credential_id.as_ref())
        .and_then(|credential_id| {
            all_accounts
                .iter()
                .find(|row| row.credential.credential_id == *credential_id)
        })
        .or(account.filter(|row| {
            connection.is_some_and(|conn| {
                conn.credential_id.as_deref() == Some(row.credential.credential_id.as_str())
            })
        }));

    // Prefer the connection-bound credential; fall back only for action ads when
    // a ready CodexNative credential exists but is not yet projected.
    let ready_saved = all_accounts.iter().find(|row| {
        row.credential.purpose == CredentialPurpose::CodexNative
            && row.credential.status == CredentialStatus::Ready
    });

    let live_matches_bound = bound.is_some_and(|row| {
        auth_matches_account(
            &observation.auth_state,
            &row.identity.provider_subject,
            verified_member(&row.identity.provider_tenant),
        )
    });

    let pending_restart = connection.is_some_and(|row| row.pending_restart);
    let mut reason_codes = Vec::new();

    let frozen = all_accounts.iter().any(|row| {
        row.credential.purpose == CredentialPurpose::CodexNative
            && row.credential.refresh_owner == RefreshOwner::Unavailable
            && row.credential.status == CredentialStatus::Ready
    });
    // An external CLI can replace a well-formed grant with a different,
    // equally well-formed identity. Never attribute it to the previous row.
    let native_identity = live_chatgpt_account_id(&observation.auth_state);
    let native_saved = native_identity.is_some_and(|subject| {
        all_accounts.iter().any(|row| {
            row.credential.purpose == CredentialPurpose::CodexNative
                && row.credential.refresh_owner == RefreshOwner::CodexNative
                && row.credential.status == CredentialStatus::Ready
                && row.identity.provider_subject == subject
                && auth_matches_account(
                    &observation.auth_state,
                    subject,
                    verified_member(&row.identity.provider_tenant),
                )
        })
    });
    let external =
        !live_matches_bound && (bound.is_some() || (native_identity.is_some() && !native_saved));
    let resolvable = matches!(
        observation.auth_state,
        CodexNativeAuthState::ChatGptKnown { .. } | CodexNativeAuthState::Missing
    );
    let accepted = native_identity.is_some()
        && connection.is_some_and(|c| {
            c.credential_id.is_none() && c.observed_revision.as_deref() == Some(revision.as_str())
        });
    let auth_status = if frozen {
        reason_codes.push(ManagedAuthReasonCode::OperationConflict);
        ManagedAuthConnectionState::Unavailable
    } else if external {
        reason_codes.push(if accepted {
            ManagedAuthReasonCode::NativeOnly
        } else {
            ManagedAuthReasonCode::ExternalChangeDetected
        });
        ManagedAuthConnectionState::Disconnected
    } else if pending_restart {
        ManagedAuthConnectionState::PendingRestart
    } else if live_matches_bound
        && connection
            .is_some_and(|c| c.status == crate::services::managed_auth::ConnectionStatus::Checking)
    {
        ManagedAuthConnectionState::Checking
    } else if live_matches_bound {
        ManagedAuthConnectionState::Connected
    } else {
        ManagedAuthConnectionState::Disconnected
    };

    if !external
        && matches!(
            observation.auth_state,
            CodexNativeAuthState::ChatGptUnmanaged { .. }
        )
    {
        reason_codes.push(ManagedAuthReasonCode::ExternalChangeDetected);
    }
    if !external
        && matches!(
            &observation.auth_state,
            CodexNativeAuthState::Invalid { .. }
                | CodexNativeAuthState::Unreadable
                | CodexNativeAuthState::Oversized
        )
    {
        reason_codes.push(ManagedAuthReasonCode::ExternalChangeDetected);
    }

    let official_session_preserved = matches!(
        &observation.auth_state,
        CodexNativeAuthState::ChatGptKnown { .. }
    ) && (accepted || !observation.provider_route.is_official());

    let mut allowed_actions = vec![ManagedAuthConnectionAction::Refresh];
    if live_matches_bound {
        allowed_actions.push(ManagedAuthConnectionAction::Disconnect);
        if all_accounts.iter().any(|row| {
            row.credential.purpose == CredentialPurpose::CodexNative
                && row.credential.status == CredentialStatus::Ready
                && bound.is_none_or(|bound| row.identity.identity_id != bound.identity.identity_id)
        }) {
            allowed_actions.push(ManagedAuthConnectionAction::SwitchAccount);
        }
    } else if account_connectable(ready_saved) {
        allowed_actions.push(ManagedAuthConnectionAction::ConnectAccount);
    }
    if !live_matches_bound && observation.selector_commented {
        allowed_actions.push(ManagedAuthConnectionAction::Disconnect);
    }
    if pending_restart {
        allowed_actions.push(ManagedAuthConnectionAction::Restart);
    }

    if external {
        allowed_actions.truncate(1);
        if resolvable {
            if bound.is_some() {
                allowed_actions.push(ManagedAuthConnectionAction::AdoptExternal);
            }
            if all_accounts.iter().any(|row| {
                row.credential.purpose == CredentialPurpose::CodexNative
                    && row.credential.refresh_owner == RefreshOwner::Fyagent
                    && row.credential.status == CredentialStatus::Ready
            }) {
                allowed_actions.push(ManagedAuthConnectionAction::ReapplyAccount);
            }
        }
    }
    if frozen {
        allowed_actions.retain(|action| *action == ManagedAuthConnectionAction::Refresh);
    }
    // A saved fallback may be selectable, never the observed native identity.
    let display_account = bound.filter(|_| live_matches_bound && !frozen);

    ManagedAuthConnectionSummary {
        connection_id,
        revision,
        consumer: ManagedAuthConsumer::Codex,
        target_id: None,
        target_label: None,
        provider: Some(ManagedAuthProvider::Openai),
        account_id: display_account.map(|row| row.identity.identity_id.clone()),
        auth_status,
        credential_manager: ManagedAuthCredentialManager::Codex,
        request_mode: observation.request_mode,
        request_provider_label: observation.request_provider_label.clone(),
        official_session_preserved: Some(official_session_preserved),
        pending_restart: pending_restart && !external && !frozen,
        allowed_actions,
        checked_at,
        reason_codes,
    }
}

fn account_connectable(account: Option<&CredentialWithIdentity>) -> bool {
    account.is_some_and(|row| {
        row.credential.purpose == CredentialPurpose::CodexNative
            && row.credential.status == CredentialStatus::Ready
    })
}

#[allow(dead_code)]
pub(crate) fn default_codex_home() -> std::path::PathBuf {
    crate::codex_config::get_codex_config_dir()
}

#[cfg(test)]
mod tests {
    use super::observation::CodexProviderRoute;
    use super::*;
    use crate::services::managed_auth::now_timestamp;
    use tempfile::tempdir;

    #[test]
    fn credential_presence_is_not_connected() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "model_provider = \"openai\"\n",
        )
        .unwrap();
        let observed = observe_codex_home(dir.path());
        let summary = connection_summary(&observed, None, None, &[], now_timestamp());
        assert_eq!(
            summary.auth_status,
            ManagedAuthConnectionState::Disconnected
        );
        assert!(!summary
            .reason_codes
            .contains(&ManagedAuthReasonCode::NativeProjectionUnavailable));
        assert!(summary
            .allowed_actions
            .contains(&ManagedAuthConnectionAction::Refresh));
        assert!(!summary
            .allowed_actions
            .contains(&ManagedAuthConnectionAction::SwitchToOfficial));
        assert!(!summary
            .allowed_actions
            .contains(&ManagedAuthConnectionAction::Disconnect));
    }

    #[test]
    fn commented_selector_while_disconnected_offers_disconnect() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "#model_provider = \"OpenAI\"\n[model_providers.OpenAI]\nbase_url = \"https://example.test/v1\"\n",
        )
        .unwrap();
        let observed = observe_codex_home(dir.path());
        assert!(observed.selector_commented);
        let summary = connection_summary(&observed, None, None, &[], now_timestamp());
        assert_eq!(
            summary.auth_status,
            ManagedAuthConnectionState::Disconnected
        );
        assert!(summary
            .allowed_actions
            .contains(&ManagedAuthConnectionAction::Disconnect));
        assert!(!summary
            .allowed_actions
            .contains(&ManagedAuthConnectionAction::ConnectAccount));
    }

    #[test]
    fn missing_model_provider_is_official() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), "model = \"gpt-5\"\n").unwrap();
        let observed = observe_codex_home(dir.path());
        assert_eq!(observed.provider_route, CodexProviderRoute::Official);
        assert_eq!(
            observed.request_mode,
            crate::services::managed_auth::ManagedAuthRequestMode::OfficialSubscription
        );
    }

    #[test]
    fn native_auth_observation_keeps_route_store_and_managed_binding_separate() {
        use crate::services::managed_auth::ManagedAuthRequestMode;
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

        let dir = tempdir().unwrap();
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let payload = URL_SAFE_NO_PAD
            .encode(br#"{"chatgpt_account_id":"fixture-account","email":"fixture@example.test"}"#);
        let token = format!("{header}.{payload}.sig");
        let auth = CodexChatGptAuthDocument::from_tokens(
            &token,
            &token,
            "synthetic-refresh",
            Some("fixture-account"),
            Some(1_700_000_000),
        )
        .unwrap()
        .serialize_bytes()
        .unwrap();
        let auth_path = dir.path().join("auth.json");
        std::fs::write(&auth_path, &auth).unwrap();
        for (config, official_route, file_store) in [
            ("model = 'fixture'\n", true, true),
            ("model_provider = 'openai'\ncli_auth_credentials_store = 'file'\n", true, true),
            ("model_provider = 'custom'\n", false, true),
            ("model_provider = 'openai'\n[model_providers.openai]\nbase_url = 'https://example.test/v1'\n", false, true),
            ("cli_auth_credentials_store = 'keyring'\n", true, false),
        ] {
            std::fs::write(dir.path().join("config.toml"), config).unwrap();
            // Observe real temporary auth/config bytes rather than injecting auth_state.
            let observed = observe_codex_home(dir.path());
            assert_eq!(live_chatgpt_account_id(&observed.auth_state), file_store.then_some("fixture-account"));
            assert_eq!(observed.provider_route.is_official(), official_route);
            assert_eq!(observed.effective_store.allows_native_file_projection(), file_store);
            let summary = connection_summary(&observed, None, None, &[], now_timestamp());
            // Native OAuth presence and an official route do not create a managed binding.
            assert_eq!(summary.auth_status, if file_store {
                ManagedAuthConnectionState::Disconnected
            } else {
                ManagedAuthConnectionState::Unavailable
            });
            assert!(summary.account_id.is_none());
            assert_eq!(summary.request_mode, if official_route {
                ManagedAuthRequestMode::OfficialSubscription
            } else {
                ManagedAuthRequestMode::ThirdPartyApi
            });
            assert_eq!(summary.credential_manager, if file_store {
                ManagedAuthCredentialManager::Codex
            } else {
                ManagedAuthCredentialManager::Unavailable
            });
            assert_eq!(summary.official_session_preserved, file_store.then_some(!official_route));
            assert_eq!(summary.reason_codes.contains(&ManagedAuthReasonCode::NativeProjectionUnavailable), !file_store);
            assert_eq!(std::fs::read(&auth_path).unwrap(), auth);
        }
    }

    #[test]
    fn third_party_preserves_official_session_flag_shape() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "model_provider = \"deepseek\"\ncli_auth_credentials_store = \"file\"\n",
        )
        .unwrap();
        let observed = observe_codex_home(dir.path());
        let summary = connection_summary(&observed, None, None, &[], now_timestamp());
        assert_eq!(
            summary.request_mode,
            crate::services::managed_auth::ManagedAuthRequestMode::ThirdPartyApi
        );
        let text = serde_json::to_string(&summary)
            .unwrap()
            .to_ascii_lowercase();
        assert!(!text.contains("auth.json"));
        assert!(!text.contains("secret"));
    }

    #[test]
    fn keyring_store_marks_projection_unavailable() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "cli_auth_credentials_store = \"keyring\"\n",
        )
        .unwrap();
        let observed = observe_codex_home(dir.path());
        let summary = connection_summary(&observed, None, None, &[], now_timestamp());
        assert!(summary
            .reason_codes
            .contains(&ManagedAuthReasonCode::NativeProjectionUnavailable));
        assert_eq!(
            summary.credential_manager,
            ManagedAuthCredentialManager::Unavailable
        );
    }
}
