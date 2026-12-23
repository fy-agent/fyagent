//! Keep authority publication and deletion mutually exclusive even when a
//! second process uses a different SQLite connection to this installation.
use super::*;
use std::fs::File;

impl<B: SecretBackend> ManagedAuthService<B> {
    pub(super) fn authority_lock(&self) -> Result<File, ManagedAuthCoreError> {
        let lock = fence::open_authority_lock(&self.config_dir)?;
        fence::lock_file(&lock, true).map_err(|_| ManagedAuthCoreError::Conflict)?;
        Ok(lock)
    }

    /// Opening an existing lock does not prove we can stage its successor.
    /// Check publication in the same directory without persisting a grant.
    pub(super) fn preflight_exchange(&self) -> Result<(), ManagedAuthCoreError> {
        use std::io::Write;
        let mut scratch =
            tempfile::tempfile_in(&self.config_dir).map_err(|_| ManagedAuthCoreError::Io)?;
        scratch
            .write_all(b"1")
            .and_then(|_| scratch.sync_all())
            .map_err(|_| ManagedAuthCoreError::Io)
    }

    pub(super) fn admitted_bundle(
        &self,
        c: &CredentialRecord,
    ) -> Result<ManagedAuthSecretBundle, ManagedAuthCoreError> {
        if !matches!(
            fence::read_state(&self.secrets, c)?,
            GrantState::Active | GrantState::Cooling { .. }
        ) {
            return Err(ManagedAuthCoreError::Conflict);
        }
        let grant = self.readback_bundle(&c.secret_handle)?;
        if !bundle_matches_credential(&grant, c) {
            return Err(ManagedAuthCoreError::SecretMissing);
        }
        Ok(grant)
    }

    pub(super) fn publish_grant_state(
        &self,
        c: &CredentialRecord,
        from: GrantState,
        to: GrantState,
    ) -> Result<(), ManagedAuthCoreError> {
        fence::advance(&self.secrets, c, Some((c, from)), to, false)
    }
}

/// A database row only describes the last committed local state. A running
/// listener cannot prove that the grant still has permission to refresh.
impl<B: SecretBackend> ManagedAuthService<B> {
    /// Observe the named proxy grant without loading access material, choosing
    /// a default identity, or starting another exchange.
    pub(crate) fn proxy_grant_ready(&self, provider: &str, legacy: &str) -> bool {
        let Ok(rows) = self.repository.list_all_credentials() else {
            return false;
        };
        let mut matching = rows.iter().filter(|row| {
            let c = &row.credential;
            c.provider.as_str() == provider
                && c.legacy_account_id == legacy
                && row.identity.identity_id == c.identity_id
                && row.identity.provider == c.provider
                && super::super::proxy_credential_ready(c)
        });
        let Some(row) = matching.next() else {
            return false;
        };
        matching.next().is_none() && self.refresh_advisory(&row.credential).is_none()
    }

    pub(in crate::services::managed_auth) fn refresh_advisory(
        &self,
        c: &CredentialRecord,
    ) -> Option<ManagedAuthReasonCode> {
        use ManagedAuthReasonCode as Reason;
        if c.status != CredentialStatus::Ready {
            return None;
        }
        if self.detached_opencode(c) {
            return Some(Reason::RequiresReauth);
        }
        match fence::read_state(&self.secrets, c) {
            Ok(GrantState::Active) => None,
            Ok(GrantState::Cooling {
                retry_at, server, ..
            }) => (chrono::Utc::now().timestamp() < retry_at).then_some(if server {
                Reason::RefreshRateLimited
            } else {
                Reason::RefreshPaused
            }),
            Ok(GrantState::Exchanging(_)) => Some(Reason::RefreshOutcomeUnknown),
            Ok(GrantState::Transferring(_) | GrantState::CodexReserved(_)) => {
                Some(Reason::OperationConflict)
            }
            Err(ManagedAuthCoreError::SecretUnavailable) => Some(Reason::SecretUnavailable),
            _ => Some(Reason::RequiresReauth),
        }
    }

    pub(in crate::services::managed_auth) fn resume_local_refresh(
        &self,
        request: &ManagedAuthConnectionActionRequest,
    ) -> Result<ManagedAuthMutationResult, ManagedAuthCoreError> {
        let lock = self.authority_lock()?;
        let rows = self.repository.list_all_credentials()?;
        let connection = Self::projected_proxy_connections(&rows)
            .into_iter()
            .find(|entry| entry.connection_id == request.connection_id)
            .ok_or(ManagedAuthCoreError::Stale)?;
        let selected = rows
            .iter()
            .find(|r| Some(&r.credential.credential_id) == connection.credential_id.as_ref())
            .ok_or(ManagedAuthCoreError::Stale)?;
        let c = &selected.credential;
        let state = fence::read_state(&self.secrets, c)?;
        let GrantState::Cooling {
            server: false,
            retry_at,
            attempts,
        } = state
        else {
            return Err(ManagedAuthCoreError::Stale);
        };
        let now = chrono::Utc::now().timestamp();
        if retry_at <= now
            || c.status != CredentialStatus::Ready
            || c.refresh_owner != RefreshOwner::Fyagent
            || request.expected_revision != pause_revision(selected, state)
        {
            return Err(ManagedAuthCoreError::Stale);
        }
        // Only release the wait. A previously rejected token still needs replacement.
        self.publish_grant_state(
            c,
            state,
            GrantState::Cooling {
                retry_at: now,
                attempts,
                server: false,
            },
        )?;
        drop(lock);
        Ok(self.mutation_result(ManagedAuthMutationOutcome::Completed, None))
    }
}

pub(super) fn pause_revision(row: &CredentialWithIdentity, state: GrantState) -> String {
    let GrantState::Cooling {
        retry_at, attempts, ..
    } = state
    else {
        return account_revision(row);
    };
    stable_revision(&[
        &account_revision(row),
        "local-pause",
        &retry_at.to_string(),
        &attempts.to_string(),
    ])
}
