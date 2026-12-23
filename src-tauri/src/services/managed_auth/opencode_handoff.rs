//! A connection receipt is valid only for one credential, generation and
//! native slot. Recovery observes the slot and never repeats an external edit.
use super::*;
use fence::{SlotChange, SlotProof};
use uuid::Uuid;
use ManagedAuthCoreError as Error;
use ManagedAuthProvider as Provider;

impl<B: SecretBackend> ManagedAuthService<B> {
    fn verified_slot(
        &self,
        provider: Provider,
        stored: &ConnectionRecord,
    ) -> Result<SlotProof, Error> {
        let slot = fence::native_slot(&self.secrets, provider.as_str())?;
        let proof = slot.active.ok_or(Error::Conflict)?;
        if slot.pending.is_some()
            || stored.consumer != ManagedAuthConsumer::Opencode
            || stored.connection_id != opencode::slot_connection_id(provider)
            || stored.provider_slot != provider.as_str()
            || !stored.target_id.is_empty()
            || !matches!(
                stored.status,
                ConnectionStatus::Connected | ConnectionStatus::PendingRestart
            )
            || stored.credential_id.as_ref() != Some(&proof.credential)
            || stored.desired_revision != proof.receipt.to_string()
            || stored.observed_revision.as_ref() != Some(&stored.desired_revision)
        {
            return Err(Error::Stale);
        }
        let row = self
            .repository
            .get_credential(&proof.credential)?
            .ok_or(Error::Stale)?;
        if row.provider != provider
            || row.purpose != CredentialPurpose::OpencodeProvider
            || row.consumer != Some(ManagedAuthConsumer::Opencode)
            || row.refresh_owner != RefreshOwner::Opencode
            || row.status != CredentialStatus::Ready
            || fence::binding(&row) != proof.binding
        {
            return Err(Error::Conflict);
        }
        fence::require(&self.secrets, &row, GrantState::Active)?;
        Ok(proof)
    }

    pub(super) fn observed_connections(&self, rows: &[ConnectionRecord]) -> Vec<ConnectionRecord> {
        let mut checked = rows.to_vec();
        for row in &mut checked {
            if row.consumer != ManagedAuthConsumer::Opencode {
                continue;
            }
            let proof = Provider::parse(&row.provider_slot)
                .ok()
                .and_then(|p| self.verified_slot(p, row).ok());
            // A database restored or edited outside this process must never
            // supply its own verifier to the native observation.
            row.desired_revision.clear();
            row.observed_revision = None;
            if let Some(proof) = proof {
                row.desired_revision = proof.fingerprint.clone();
                row.observed_revision = Some(proof.fingerprint);
            }
        }
        checked
    }

    pub(super) fn owned_slot(&self, provider: Provider) -> Result<Option<SlotProof>, Error> {
        let rows = self.repository.list_connections()?;
        let mut matches = rows.iter().filter(|r| {
            r.consumer == ManagedAuthConsumer::Opencode && r.provider_slot == provider.as_str()
        });
        let stored = matches.next();
        if matches.next().is_some() {
            return Err(Error::Conflict);
        }
        match stored {
            Some(row) if row.credential_id.is_some() => self.verified_slot(provider, row).map(Some),
            _ => Ok(None),
        }
    }

    pub(super) fn acknowledge_empty_slot(&self, provider: Provider) -> Result<(), Error> {
        let slot = fence::native_slot(&self.secrets, provider.as_str())?;
        let receipt = slot.disconnected.ok_or(Error::Conflict)?.to_string();
        let rows = self.repository.list_connections()?;
        let mut matches = rows.iter().filter(|r| {
            r.consumer == ManagedAuthConsumer::Opencode && r.provider_slot == provider.as_str()
        });
        let row = matches.next().ok_or(Error::Stale)?;
        if matches.next().is_some()
            || slot.pending.is_some()
            || slot.active.is_some()
            || row.credential_id.is_some()
            || row.connection_id != opencode::slot_connection_id(provider)
            || !row.target_id.is_empty()
            || row.status != ConnectionStatus::PendingRestart
            || !row.pending_restart
            || row.desired_revision != receipt
            || row.observed_revision.as_ref() != Some(&receipt)
        {
            return Err(Error::Stale);
        }
        self.upsert_opencode_connection(provider, None, &receipt, false)?;
        let mut next = slot.clone();
        next.disconnected = None;
        fence::commit_slot(&self.secrets, provider.as_str(), &slot, &next)
    }

    pub(super) fn stage_slot(&self, provider: Provider, change: SlotChange) -> Result<(), Error> {
        let previous = fence::native_slot(&self.secrets, provider.as_str())?;
        if previous.pending.is_some() {
            return Err(Error::Conflict);
        }
        let mut staged = previous.clone();
        staged.pending = Some(change);
        fence::commit_slot(&self.secrets, provider.as_str(), &previous, &staged)
    }

    pub(super) fn connect_slot(
        &self,
        row: &CredentialRecord,
        fingerprint: String,
    ) -> Result<(), Error> {
        let mut projected = row.clone();
        projected.refresh_owner = RefreshOwner::Opencode;
        let receipt = Uuid::new_v4();
        let proof = SlotProof {
            receipt,
            credential: row.credential_id.clone(),
            binding: fence::binding(&projected),
            fingerprint,
        };
        self.stage_slot(row.provider, SlotChange::Connect(proof))?;
        self.publish_grant_state(row, GrantState::Active, GrantState::Transferring(receipt))
    }

    pub(super) fn recover_opencode(&self) -> Result<(), Error> {
        let _authority = self.authority_lock()?;
        let mut result = Ok(());
        for provider in [Provider::Openai, Provider::Xai, Provider::GithubCopilot] {
            if let Err(error) = self.settle_slot(provider, true) {
                result = Err(error);
            }
        }
        result
    }

    // The caller holds the native authorization lock. A failed read never
    // establishes that a slot was empty or that publication failed.
    pub(super) fn settle_slot(&self, provider: Provider, restart: bool) -> Result<(), Error> {
        let slot = fence::native_slot(&self.secrets, provider.as_str())?;
        let Some(change) = slot.pending.as_ref() else {
            return Ok(());
        };
        let observed = opencode::observe_auth_store(&self.opencode_auth_path());
        if !observed.readable {
            return Err(Error::Conflict);
        }
        let mut next = slot.clone();
        next.pending = None;
        let applied = match change {
            SlotChange::Disconnect(receipt) => {
                if observed.slot_empty(provider) {
                    self.upsert_opencode_connection(provider, None, &receipt.to_string(), restart)?;
                    next.active = None;
                    next.disconnected = Some(*receipt);
                    true
                } else {
                    false
                }
            }
            SlotChange::Connect(proof) => {
                let Some(mut row) = self.repository.get_credential(&proof.credential)? else {
                    // A removed account must not permanently reserve a native
                    // slot. Dropping the intent confers no authority to the
                    // current file and does not touch the native grant.
                    fence::suspend_missing_transfer(&self.secrets, proof)?;
                    fence::commit_slot(&self.secrets, provider.as_str(), &slot, &next)?;
                    return Ok(());
                };
                let mut after = row.clone();
                after.refresh_owner = RefreshOwner::Opencode;
                if row.status != CredentialStatus::Ready
                    || row.provider != provider
                    || row.purpose != CredentialPurpose::OpencodeProvider
                    || row.consumer != Some(ManagedAuthConsumer::Opencode)
                    || fence::binding(&after) != proof.binding
                {
                    return Err(Error::Stale);
                }
                let mut before = after.clone();
                before.refresh_owner = RefreshOwner::Fyagent;
                let pending = GrantState::Transferring(proof.receipt);
                let transferring = fence::require(&self.secrets, &before, pending).is_ok();
                let exact = observed.slot_fingerprint(provider) == Some(proof.fingerprint.as_str());
                if !exact && row.refresh_owner == RefreshOwner::Fyagent {
                    // A native client may already have taken and rotated the
                    // grant. Never resume refresh from a pre-transfer copy.
                    if transferring {
                        self.publish_grant_state(&before, pending, GrantState::Suspended)?;
                    } else if fence::require(&self.secrets, &before, GrantState::Active).is_err() {
                        fence::require(&self.secrets, &before, GrantState::Suspended)?;
                    }
                    false
                } else {
                    if row.refresh_owner == RefreshOwner::Fyagent {
                        fence::require(&self.secrets, &before, pending)?;
                        if !self.repository.transfer_refresh_owner(
                            &row.credential_id,
                            row.generation,
                            RefreshOwner::Fyagent,
                            RefreshOwner::Opencode,
                            chrono::Utc::now().timestamp(),
                        )? {
                            return Err(Error::Stale);
                        }
                        row = self
                            .repository
                            .get_credential(&proof.credential)?
                            .ok_or(Error::Stale)?;
                    }
                    if fence::binding(&row) != proof.binding
                        || row.status != CredentialStatus::Ready
                    {
                        return Err(Error::Stale);
                    }
                    if transferring {
                        fence::advance(
                            &self.secrets,
                            &after,
                            Some((&before, pending)),
                            GrantState::Active,
                            false,
                        )?;
                    }
                    fence::require(&self.secrets, &after, GrantState::Active)?;
                    self.upsert_opencode_connection(
                        provider,
                        Some(proof.credential.clone()),
                        &proof.receipt.to_string(),
                        restart,
                    )?;
                    next.active = Some(proof.clone());
                    next.disconnected = None;
                    exact
                }
            }
        };
        fence::commit_slot(&self.secrets, provider.as_str(), &slot, &next)?;
        if applied {
            Ok(())
        } else {
            Err(Error::Stale)
        }
    }

    pub(in crate::services::managed_auth) fn detached_opencode(
        &self,
        row: &CredentialRecord,
    ) -> bool {
        if row.refresh_owner != RefreshOwner::Opencode
            || row.purpose != CredentialPurpose::OpencodeProvider
            || row.consumer != Some(ManagedAuthConsumer::Opencode)
        {
            return false;
        }
        let Ok(slot) = fence::native_slot(&self.secrets, row.provider.as_str()) else {
            return false;
        };
        slot.pending.is_none()
            && slot
                .active
                .as_ref()
                .is_none_or(|proof| proof.credential != row.credential_id)
            && fence::require(&self.secrets, row, GrantState::Active).is_ok()
            && self.repository.list_connections().is_ok_and(|rows| {
                !rows
                    .iter()
                    .any(|r| r.credential_id.as_ref() == Some(&row.credential_id))
                    && (slot.active.is_some()
                        || slot.disconnected.is_some()
                        || rows.iter().any(|r| {
                            r.consumer == ManagedAuthConsumer::Opencode
                                && r.provider_slot == row.provider.as_str()
                        }))
            })
    }
}
