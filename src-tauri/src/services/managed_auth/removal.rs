//! Stop the entire reviewed account before removing any of its credentials.
//! Neither a native logout nor an upstream revocation is implied by local cleanup.
use super::*;
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    NotStarted,
    Completed,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalReceipt {
    #[serde(skip)]
    tombstone_verified: bool,
    refresh: Step,
    connections: Step,
    local: Step,
    native_sign_out: &'static str,
    server_revocation: &'static str,
}

impl RemovalReceipt {
    fn new() -> Self {
        Self {
            tombstone_verified: false,
            refresh: Step::Unknown,
            connections: Step::NotStarted,
            local: Step::NotStarted,
            native_sign_out: "not_requested",
            server_revocation: "unsupported",
        }
    }
}

pub(super) fn preview_id(
    account: &str,
    revision: &str,
    rows: &[CredentialWithIdentity],
    connections: &[ConnectionRecord],
) -> String {
    let mut parts = Vec::new();
    for row in rows {
        let c = &row.credential;
        parts.push(stable_revision(&[
            &c.credential_id,
            &c.identity_id,
            &c.generation.to_string(),
            c.secret_handle.secret_ref().as_str(),
            c.secret_handle.version().as_str(),
            c.refresh_owner.as_str(),
            c.status.as_str(),
            c.purpose.as_str(),
            if row.is_default { "default" } else { "other" },
        ]));
    }
    for c in connections.iter().filter(|c| {
        rows.iter()
            .any(|r| c.credential_id.as_deref() == Some(r.credential.credential_id.as_str()))
    }) {
        parts.push(stable_revision(&[
            &c.connection_id,
            &c.target_id,
            c.consumer.as_str(),
            &c.provider_slot,
            c.credential_id.as_deref().unwrap_or_default(),
            &c.desired_revision,
            c.observed_revision.as_deref().unwrap_or_default(),
            c.request_mode.as_str(),
            c.request_provider_label.as_deref().unwrap_or_default(),
        ]));
    }
    parts.sort_unstable();
    stable_revision(&["removal-v2", account, revision, &parts.join("|")])
        .replacen("mr1:", "mp1:", 1)[..36]
        .to_string()
}

impl<B: SecretBackend> ManagedAuthService<B> {
    fn verify_removal_slot(&self, c: &CredentialRecord) -> Result<(), ManagedAuthCoreError> {
        // A restored database is not authority to erase an arbitrary sec_*
        // reference. Even an old unanchored row needs a matching grant.
        match self.readback_bundle(&c.secret_handle) {
            Ok(bundle) if bundle_matches_credential(&bundle, c) => Ok(()),
            Ok(bundle)
                if bundle.credential_id() == c.credential_id
                    && bundle.provider() == c.provider
                    && fence::may_retire_generation(&self.secrets, c, bundle.generation())? =>
            {
                Ok(())
            }
            Err(ManagedAuthCoreError::SecretMissing) => {
                let probe = self
                    .secrets
                    .probe(&c.secret_handle, SecretPurpose::ManagedOAuthCredential)?;
                if probe.presence() == SecretPresence::Missing {
                    Ok(())
                } else {
                    Err(ManagedAuthCoreError::Conflict)
                }
            }
            Err(error) => Err(error),
            Ok(_) => Err(ManagedAuthCoreError::Conflict),
        }
    }

    fn remove_reviewed(
        &self,
        rows: &[&CredentialRecord],
        receipt: &mut RemovalReceipt,
    ) -> Result<(), ManagedAuthCoreError> {
        for c in rows {
            if c.purpose == CredentialPurpose::OpencodeProvider {
                // A pending handoff may change the reviewed owner. Resolve
                // under this lease, then require a new preview if it did.
                self.settle_slot(c.provider, true)?;
            }
            let live = self
                .repository
                .get_credential(&c.credential_id)?
                .ok_or(ManagedAuthCoreError::NotFound)?;
            if live.secret_handle != c.secret_handle
                || live.generation != c.generation
                || live.refresh_owner != c.refresh_owner
                || live.status != c.status
            {
                return Err(ManagedAuthCoreError::Stale);
            }
            // Complete an interrupted replacement before publishing a
            // tombstone. Do not discard the other slot's retirement proof.
            self.finish_login_replacement(c, None)?;
            self.verify_removal_slot(c)?;
        }
        for c in rows {
            if fence::require(&self.secrets, c, GrantState::Deleted).is_err() {
                fence::advance(&self.secrets, c, None, GrantState::Deleted, false)?;
            }
            // The native fence is durable even if the first SQLite update fails.
            receipt.tombstone_verified = true;
            if c.status != CredentialStatus::Revoked {
                self.repository.set_status(
                    &c.credential_id,
                    CredentialStatus::Revoked,
                    chrono::Utc::now().timestamp(),
                )?;
            }
        }
        receipt.refresh = Step::Completed;
        receipt.connections = Step::Unknown;
        for c in rows {
            if c.purpose == CredentialPurpose::OpencodeProvider {
                let slot = fence::native_slot(&self.secrets, c.provider.as_str())?;
                if slot.active.as_ref().is_some_and(|p| {
                    p.credential == c.credential_id && p.binding == fence::binding(c)
                }) {
                    let mut retired = slot.clone();
                    retired.active = None;
                    fence::commit_slot(&self.secrets, c.provider.as_str(), &slot, &retired)?;
                }
            }
            self.repository
                .delete_connections_for_credential(&c.credential_id)?;
        }
        if self
            .repository
            .list_connections()?
            .iter()
            .any(|connection| {
                rows.iter()
                    .any(|c| connection.credential_id.as_deref() == Some(c.credential_id.as_str()))
            })
        {
            return Err(ManagedAuthCoreError::Database);
        }
        receipt.connections = Step::Completed;
        receipt.local = Step::Unknown;
        for c in rows {
            self.verify_removal_slot(c)?;
            match self.secrets.delete_grant(&c.secret_handle) {
                Ok(_) => {}
                Err(e) if e.code() == SecretErrorCode::Missing => {}
                Err(e) => return Err(e.into()),
            }
            let probe = self
                .secrets
                .probe(&c.secret_handle, SecretPurpose::ManagedOAuthCredential)?;
            if probe.presence() != SecretPresence::Missing {
                return Err(ManagedAuthCoreError::SecretUnavailable);
            }
            self.repository.remove_credential(&c.credential_id)?;
            if self.repository.get_credential(&c.credential_id)?.is_some() {
                return Err(ManagedAuthCoreError::Database);
            }
        }
        receipt.local = Step::Completed;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn remove_credential_record(
        &self,
        c: &CredentialRecord,
    ) -> Result<(), ManagedAuthCoreError> {
        let _lock = self.authority_lock()?;
        self.remove_reviewed(&[c], &mut RemovalReceipt::new())
    }

    pub(crate) fn remove_account(
        &self,
        preview_id: &str,
        account_id: &str,
        expected_revision: &str,
    ) -> Result<ManagedAuthMutationResult, ManagedAuthCoreError> {
        let _guard = self
            .credentials_for_account(account_id)?
            .iter()
            .any(|r| r.credential.purpose == CredentialPurpose::CodexNative)
            .then(|| {
                self.guard_codex_mutation()
                    .map_err(|_| ManagedAuthCoreError::Conflict)
            })
            .transpose()?;
        let _authority = self.authority_lock()?;
        let preview = self.preview_account_removal(account_id, expected_revision)?;
        if preview.preview_id != preview_id {
            return Err(ManagedAuthCoreError::Stale);
        }
        let rows = self.credentials_for_account(account_id)?;
        let mut receipt = RemovalReceipt::new();
        let selected: Vec<_> = rows.iter().map(|r| &r.credential).collect();
        let cleanup = self.remove_reviewed(&selected, &mut receipt);
        drop(_authority);
        let mut result = match cleanup {
            Err(e)
                if !receipt.tombstone_verified
                    && !selected
                        .iter()
                        .any(|c| c.status == CredentialStatus::Revoked) =>
            {
                return Err(e)
            }
            Err(_) => self.mutation_result(
                ManagedAuthMutationOutcome::Partial,
                Some(ManagedAuthReasonCode::PartialCompletion),
            ),
            Ok(()) => self.mutation_result(ManagedAuthMutationOutcome::Completed, None),
        };
        result.removal = Some(receipt);
        Ok(result)
    }
}
