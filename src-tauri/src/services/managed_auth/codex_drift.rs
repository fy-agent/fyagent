//! Resolving a change made by the external CLI never imports that session.
//! The observation used to admit a resolution stays in the native process.
use super::*;
use crate::services::managed_auth::ManagedAuthConnectionAction as Action;

pub(super) struct Resolution {
    home: String,
    binding: Option<ConnectionRecord>,
    previous: Option<CredentialWithIdentity>,
    selected: Option<CredentialWithIdentity>,
    proof: String,
    blocked: bool,
}

impl<B: SecretBackend> ManagedAuthService<B> {
    pub(in crate::services::managed_auth) fn detached_codex(&self, c: &CredentialRecord) -> bool {
        c.provider == ManagedAuthProvider::Openai
            && c.consumer == Some(ManagedAuthConsumer::Codex)
            && c.purpose == CredentialPurpose::CodexNative
            && c.status == CredentialStatus::RequiresReauth
            && c.refresh_owner == RefreshOwner::CodexNative
            && matches!(self.codex_intent_path().try_exists(), Ok(false))
            && fence::require(&self.secrets, c, GrantState::Suspended).is_ok()
            && self.repository.list_connections().is_ok_and(|rows| {
                !rows
                    .iter()
                    .any(|r| r.credential_id.as_ref() == Some(&c.credential_id))
            })
    }

    // Caller holds the authority lock. The exact suspended native grant
    // proves a previous detach reached the OS store but not SQLite. Never
    // trust a returned file or a restored database to undo that suspension.
    pub(in crate::services::managed_auth) fn finish_suspended_codex_detach(
        &self,
    ) -> Result<(), ManagedAuthCoreError> {
        for binding in self
            .repository
            .list_connections()?
            .into_iter()
            .filter(|b| b.consumer == ManagedAuthConsumer::Codex && b.provider_slot == "openai")
        {
            let Some(id) = binding.credential_id.as_ref() else {
                continue;
            };
            let Some(c) = self.repository.get_credential(id)? else {
                continue;
            };
            if c.refresh_owner == RefreshOwner::CodexNative
                && c.status == CredentialStatus::Ready
                && c.purpose == CredentialPurpose::CodexNative
                && fence::require(&self.secrets, &c, GrantState::Suspended).is_ok()
                && !self
                    .repository
                    .database()
                    .managed_auth_detach_codex(&c, &binding, None)?
            {
                return Err(ManagedAuthCoreError::Conflict);
            }
        }
        Ok(())
    }

    // Recovery can only reduce authority. A crash between the OS write
    // and SQL, or before journal removal, is safe to resume idempotently.
    pub(super) fn retire_uncertain_projection(
        &self,
        intent: &Intent,
        rows: &[CredentialWithIdentity],
        home: &Path,
        live: &CodexManagedAuthObservation,
    ) -> Result<(), Reason> {
        let c = &rows
            .iter()
            .find(|row| {
                let c = &row.credential;
                c.credential_id == intent.incoming.id
                    && c.generation == intent.incoming.generation
                    && c.secret_handle.version().as_str() == intent.incoming.version
                    && c.consumer == Some(ManagedAuthConsumer::Codex)
                    && c.provider == ManagedAuthProvider::Openai
                    && c.purpose == CredentialPurpose::CodexNative
            })
            .ok_or(STALE)?
            .credential;
        let mut original = c.clone();
        original.refresh_owner = RefreshOwner::Fyagent;
        let pending = GrantState::Transferring(intent.operation);
        let state = fence::read_state(&self.secrets, &original).map_err(|_| STALE)?;
        if state == GrantState::Active
            && c.status == CredentialStatus::Ready
            && c.refresh_owner == RefreshOwner::Fyagent
            && live.connection_revision() == intent.before
        {
            // No durable reservation was ever made. Never promote a grant
            // based on the journal or the presence of the old file alone.
            return fs::remove_file(self.codex_intent_path()).map_err(|_| UNKNOWN);
        }
        if matches!(
            c.refresh_owner,
            RefreshOwner::Unavailable | RefreshOwner::Fyagent
        ) && c.status == CredentialStatus::Ready
        {
            if state == pending {
                self.publish_grant_state(&original, pending, GrantState::Suspended)
                    .map_err(|e| e.reason_code())?;
            } else if state != GrantState::Suspended {
                return Err(STALE);
            }
            if live.config_revision != intent.before_config {
                if c.refresh_owner != RefreshOwner::Unavailable {
                    return Err(STALE);
                }
                target::restore_selector(home, &intent.before_config, &intent.after_config)?;
            }
            if codex::observe_codex_home(home).connection_revision() != intent.before {
                return Err(STALE);
            }
            if !self
                .repository
                .database()
                .managed_auth_retire_uncertain_projection(c)
                .map_err(|_| UNKNOWN)?
            {
                return Err(UNKNOWN);
            }
        } else if c.refresh_owner != RefreshOwner::Fyagent
            || c.status != CredentialStatus::RequiresReauth
            || state != GrantState::Suspended
        {
            return Err(STALE);
        }
        fs::remove_file(self.codex_intent_path()).map_err(|_| UNKNOWN)
    }

    fn codex_resolution(
        &self,
        request: &ManagedAuthConnectionActionRequest,
    ) -> Result<Resolution, Reason> {
        if !matches!(
            request.action,
            Action::AdoptExternal | Action::ReapplyAccount
        ) || request.connection_id
            != stable_connection_id(ManagedAuthConsumer::Codex, "", "openai")
        {
            return Err(STALE);
        }
        request.validate().map_err(|_| STALE)?;
        let home = self.codex_home();
        let physical = target::identity(&home)?;
        let live = codex::observe_codex_home(&home);
        if live.connection_revision() != request.expected_revision
            || !live.effective_store.allows_native_file_projection()
            || !matches!(
                live.auth_state,
                codex::CodexNativeAuthState::Missing
                    | codex::CodexNativeAuthState::ChatGptKnown { .. }
            )
        {
            return Err(STALE);
        }
        if let Some(revision) = &live.auth_revision {
            let bytes = Zeroizing::new(
                codex::capture_auth_preimage(&codex::auth_path_in(&home))
                    .map_err(|_| STALE)?
                    .ok_or(STALE)?,
            );
            if codex::revision_for_bytes(&bytes) != *revision {
                return Err(STALE);
            }
            let doc = CodexChatGptAuthDocument::try_from_live_bytes(&bytes).ok_or(STALE)?;
            if !codex::auth_matches_account(
                &live.auth_state,
                doc.account_id().ok_or(STALE)?,
                doc.member(),
            ) {
                return Err(STALE);
            }
        }
        let bindings = self.repository.list_connections().map_err(|_| UNKNOWN)?;
        let mut slots = bindings
            .into_iter()
            .filter(|row| row.consumer == ManagedAuthConsumer::Codex);
        let binding = slots.next();
        if slots.next().is_some()
            || binding.as_ref().is_some_and(|b| {
                b.connection_id != request.connection_id
                    || b.provider_slot != "openai"
                    || !b.target_id.is_empty()
            })
        {
            return Err(STALE);
        }
        let rows = self
            .repository
            .list_all_credentials()
            .map_err(|_| UNKNOWN)?;
        let candidates = || {
            rows.iter().filter(|r| {
                r.credential.purpose == CredentialPurpose::CodexNative
                    && r.credential.provider == ManagedAuthProvider::Openai
                    && r.credential.consumer == Some(ManagedAuthConsumer::Codex)
            })
        };
        let ambiguous_member =
            if let codex::CodexNativeAuthState::ChatGptKnown {
                account_id, member, ..
            } = &live.auth_state
            {
                candidates().any(|row| {
                    row.identity.provider_subject == *account_id
                        && (member.is_none()
                            || codex::verified_member(&row.identity.provider_tenant).is_none())
                })
            } else {
                false
            };
        let previous = binding
            .as_ref()
            .and_then(|b| b.credential_id.as_ref())
            .map(|id| {
                candidates()
                    .find(|r| {
                        r.credential.credential_id == *id
                            && r.credential.refresh_owner == RefreshOwner::CodexNative
                            && r.credential.status == CredentialStatus::Ready
                    })
                    .cloned()
                    .ok_or(STALE)
            })
            .transpose()?;
        let is_live = |r: &CredentialWithIdentity| {
            codex::auth_matches_account(
                &live.auth_state,
                &r.identity.provider_subject,
                codex::verified_member(&r.identity.provider_tenant),
            )
        };
        if previous.as_ref().is_some_and(is_live)
            || previous.is_none()
                && (request.action == Action::AdoptExternal || live.auth_revision.is_none())
            || candidates().any(|r| {
                r.credential.status == CredentialStatus::Ready
                    && r.credential.refresh_owner == RefreshOwner::Unavailable
            })
        {
            return Err(STALE);
        }
        let selected = request
            .account_id
            .as_ref()
            .map(|account| {
                let mut matches = candidates().filter(|r| {
                    r.identity.identity_id == *account
                        && r.credential.status == CredentialStatus::Ready
                        && r.credential.refresh_owner == RefreshOwner::Fyagent
                });
                let row = matches.next().ok_or(STALE)?;
                if matches.next().is_some() {
                    return Err(STALE);
                }
                // Refreshing the external file cannot identify a saved target
                // that was created without verifiable membership.
                if row.identity.provider_tenant.starts_with("unverified-v2:") {
                    return Err(Reason::RequiresReauth);
                }
                Ok(row.clone())
            })
            .transpose()?;
        // Never overwrite another managed identity or guess who owns a second
        // copy. Ask the user to sign out in the external client first.
        let blocked = ambiguous_member || (selected.is_some() && candidates().any(is_live));
        let proof = stable_revision(&[
            "codex-drift-v1",
            &physical,
            &request.expected_revision,
            &previous.as_ref().map(account_revision).unwrap_or_default(),
            &selected.as_ref().map(account_revision).unwrap_or_default(),
            &binding
                .as_ref()
                .map(|b| {
                    stable_revision(&[
                        &b.desired_revision,
                        b.observed_revision.as_deref().unwrap_or_default(),
                        b.status.as_str(),
                        &b.updated_at.to_string(),
                        &b.created_at.to_string(),
                        if b.pending_restart {
                            "restart"
                        } else {
                            "settled"
                        },
                    ])
                })
                .unwrap_or_default(),
            if blocked { "held" } else { "eligible" },
        ]);
        Ok(Resolution {
            home: physical,
            binding,
            previous,
            selected,
            proof,
            blocked,
        })
    }

    pub(in crate::services::managed_auth) fn codex_resolution_preview(
        &self,
        request: &ManagedAuthConnectionActionRequest,
    ) -> Result<(String, bool), Reason> {
        let _operation = self.guard_codex_mutation()?;
        let _authority = self.authority_lock().map_err(|e| e.reason_code())?;
        let resolution = self.codex_resolution(request)?;
        Ok((resolution.proof, !resolution.blocked))
    }

    pub(in crate::services::managed_auth) fn resolve_external_codex(
        &self,
        request: &ManagedAuthConnectionActionRequest,
        proof: &str,
        needs_restart: impl Fn() -> bool,
    ) -> Result<Option<CodexProjectionOutcome>, Reason> {
        let _operation = self.guard_codex_mutation()?;
        let _authority = self.authority_lock().map_err(|e| e.reason_code())?;
        let resolution = self.codex_resolution(request)?;
        if resolution.blocked || resolution.proof != proof {
            return Err(STALE);
        }
        if let Some(selected) = resolution.selected.as_ref() {
            self.project_codex_locked(
                selected,
                &request.expected_revision,
                needs_restart,
                Some(&resolution),
            )
            .map(Some)
        } else {
            self.detach_replaced_codex(&resolution, &request.expected_revision)?;
            Ok(None)
        }
    }

    pub(super) fn detach_replaced_codex(
        &self,
        resolution: &Resolution,
        expected: &str,
    ) -> Result<(), Reason> {
        let check = || {
            let home = self.codex_home();
            if target::identity(&home)? != resolution.home
                || codex::observe_codex_home(&home).connection_revision() != expected
            {
                return Err(STALE);
            }
            Ok(())
        };
        check()?;
        let Some(row) = &resolution.previous else {
            return Ok(());
        };
        let binding = resolution.binding.as_ref().ok_or(STALE)?;
        let c = &row.credential;
        let lock = self.refresh.lock_for(&c.credential_id);
        let _previous = lock.try_lock().map_err(|_| Reason::OperationConflict)?;
        // SQL may have failed after a durable suspension. Retrying the exact
        // observation can finish the detach but cannot reactivate that grant.
        if fence::require(&self.secrets, c, GrantState::Suspended).is_err() {
            self.publish_grant_state(c, GrantState::Active, GrantState::Suspended)
                .map_err(|e| e.reason_code())?;
        }
        check()?;
        if !self
            .repository
            .database()
            .managed_auth_detach_codex(
                c,
                binding,
                resolution.selected.is_none().then_some(expected),
            )
            .map_err(|_| UNKNOWN)?
        {
            return Err(UNKNOWN);
        }
        check()
    }
}
