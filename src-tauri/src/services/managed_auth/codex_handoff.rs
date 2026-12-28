//! File projection and vault ownership have different commit points. Reserve
//! both credentials in SQLite first. The device-local intent contains no
//! grant, path, or account name. Recovery only observes; it never swaps auth.
#[path = "codex_drift.rs"]
mod drift;
#[path = "codex_handoff_target.rs"]
mod target;
use super::*;
use crate::services::managed_auth::consumers::codex::{
    self, CodexChatGptAuthDocument, CodexManagedAuthDelta, CodexManagedAuthObservation,
    CodexProjectionOutcome,
};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

type Reason = ManagedAuthReasonCode;
const UNKNOWN: Reason = Reason::PartialCompletion;
const STALE: Reason = Reason::ExternalChangeDetected;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Lineage {
    id: String,
    generation: u64,
    version: String,
}

impl Lineage {
    fn new(c: &CredentialRecord) -> Self {
        Self {
            id: c.credential_id.clone(),
            generation: c.generation,
            version: c.secret_handle.version().as_str().into(),
        }
    }

    fn resolve<'a>(
        &self,
        rows: &'a [CredentialWithIdentity],
    ) -> Result<&'a CredentialWithIdentity, Reason> {
        rows.iter()
            .find(|row| {
                let c = &row.credential;
                c.credential_id == self.id
                    && c.generation == self.generation
                    && c.secret_handle.version().as_str() == self.version
                    && c.status == CredentialStatus::Ready
                    && c.purpose == CredentialPurpose::CodexNative
                    && c.consumer == Some(ManagedAuthConsumer::Codex)
                    && c.provider == ManagedAuthProvider::Openai
            })
            .ok_or(STALE)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    operation: uuid::Uuid,
    home: String,
    before: String,
    before_config: String,
    after_config: String,
    before_auth: Option<String>,
    rotated: Option<Lineage>,
    after_auth: String,
    incoming: Lineage,
    outgoing: Option<Lineage>,
}

impl<B: SecretBackend> ManagedAuthService<B> {
    fn codex_intent_path(&self) -> PathBuf {
        self.config_dir.join("codex-handoff-v1.json")
    }

    fn lock_codex_handoff(&self) -> Result<File, Reason> {
        let path = self.config_dir.join("codex-handoff.lock");
        if path.is_symlink() {
            return Err(STALE);
        }
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|_| UNKNOWN)?;
        fence::lock_file(&lock, false).map_err(|_| Reason::OperationConflict)?;
        Ok(lock)
    }

    pub(in crate::services::managed_auth) fn guard_codex_mutation(&self) -> Result<File, Reason> {
        let guard = self.lock_codex_handoff()?;
        let path = self.codex_intent_path();
        if path.try_exists().map_err(|_| UNKNOWN)? || path.is_symlink() {
            return Err(Reason::OperationConflict);
        }
        Ok(guard)
    }

    fn checked_codex_bundle(
        &self,
        c: &CredentialRecord,
    ) -> Result<ManagedAuthSecretBundle, Reason> {
        let bundle = self
            .readback_bundle(&c.secret_handle)
            .map_err(|_| Reason::SecretUnavailable)?;
        if !bundle_matches_credential(&bundle, c) {
            return Err(Reason::RequiresReauth);
        }
        Ok(bundle)
    }

    /// Absorb rotations while the outgoing grant is still native-owned.
    /// Ownership is released only in the final two-row transaction.
    fn reconcile_outgoing_codex_live_tokens(
        &self,
        home: &Path,
        live: &CodexManagedAuthObservation,
        row: &CredentialWithIdentity,
    ) -> Result<Option<ManagedAuthSecretBundle>, Reason> {
        let current = &row.credential;
        if current.refresh_owner != RefreshOwner::CodexNative
            || current.status != CredentialStatus::Ready
        {
            return Err(STALE);
        }
        let bytes = Zeroizing::new(
            codex::capture_auth_preimage(&codex::auth_path_in(home))
                .map_err(|_| UNKNOWN)?
                .ok_or(STALE)?,
        );
        if live.auth_revision.as_deref() != Some(&codex::revision_for_bytes(&bytes)) {
            return Err(STALE);
        }
        let document =
            CodexChatGptAuthDocument::try_from_live_bytes(&bytes).ok_or(Reason::RequiresReauth)?;
        if !document.identity_matches(&row.identity.provider_subject)
            || document.member() != codex::verified_member(&row.identity.provider_tenant)
        {
            return Err(Reason::IdentityMismatch);
        }
        let previous = self.checked_codex_bundle(current)?;
        if previous.refresh_token() == Some(document.refresh_token())
            && previous.access_token() == Some(document.access_token())
            && previous.id_token() == Some(document.id_token())
        {
            return Ok(None);
        }
        let generation = current.generation.checked_add(1).ok_or(STALE)?;
        let bundle = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
            credential_id: current.credential_id.clone(),
            provider: current.provider,
            generation,
            access_token: Some(document.access_token().into()),
            refresh_token: Some(document.refresh_token().into()),
            id_token: Some(document.id_token().into()),
            token_type: Some("Bearer".into()),
            granted_scopes: Vec::new(),
            issued_at: Some(chrono::Utc::now().timestamp()),
            expires_at: if previous.access_token() == Some(document.access_token()) {
                previous.expires_at()
            } else {
                crate::services::managed_auth::providers::openai::native_access_expiry(
                    document.access_token(),
                )
            },
        })
        .map_err(|e| e.reason_code())?;
        bundle
            .require_lossless_encoding()
            .map_err(|e| e.reason_code())?;
        Ok(Some(bundle))
    }

    // A crash can leave the native vault one generation ahead of SQLite.
    // Advance only the reserved version after proving the exact outgoing live
    // grant. Never reconstruct a refresh token from a database backup.
    fn publish_rotation(
        &self,
        old: &CredentialRecord,
        next: &Lineage,
        home: &Path,
        auth_revision: &str,
    ) -> Result<(), Reason> {
        let grant = self
            .readback_bundle(&old.secret_handle)
            .map_err(|_| Reason::SecretUnavailable)?;
        let bytes = Zeroizing::new(
            codex::capture_auth_preimage(&codex::auth_path_in(home))
                .map_err(|_| UNKNOWN)?
                .ok_or(STALE)?,
        );
        let live = CodexChatGptAuthDocument::try_from_live_bytes(&bytes).ok_or(STALE)?;
        if codex::revision_for_bytes(&bytes) != auth_revision
            || next.id != old.credential_id
            || old.generation.checked_add(1) != Some(next.generation)
            || grant.credential_id() != old.credential_id
            || grant.provider() != old.provider
            || grant.generation() != next.generation
            || grant.refresh_token() != Some(live.refresh_token())
            || grant.access_token() != Some(live.access_token())
            || grant.id_token() != Some(live.id_token())
        {
            return Err(STALE);
        }
        let version = SecretVersion::parse(&next.version).map_err(|_| STALE)?;
        if !self
            .repository
            .update_secret_cas(
                &old.credential_id,
                old.generation,
                RefreshOwner::Unavailable,
                next.generation,
                &version,
                grant.expires_at(),
                CredentialStatus::Ready,
                chrono::Utc::now().timestamp(),
                None,
            )
            .map_err(|e| e.reason_code())?
        {
            return Err(STALE);
        }
        Ok(())
    }

    pub(in crate::services::managed_auth) fn apply_codex_handoff(
        &self,
        selected: &CredentialWithIdentity,
        expected: &str,
        needs_restart: impl Fn() -> bool,
    ) -> Result<CodexProjectionOutcome, Reason> {
        let _operation = self.guard_codex_mutation()?;
        let _authority = self.authority_lock().map_err(|e| e.reason_code())?;
        self.project_codex_locked(selected, expected, needs_restart, None)
    }

    fn project_codex_locked(
        &self,
        selected: &CredentialWithIdentity,
        expected: &str,
        needs_restart: impl Fn() -> bool,
        resolution: Option<&drift::Resolution>,
    ) -> Result<CodexProjectionOutcome, Reason> {
        let path = self.codex_intent_path();
        let home = self.codex_home();
        let live = codex::observe_codex_home(&home);
        if live.connection_revision() != expected {
            return Err(STALE);
        }
        let subject = &selected.identity.provider_subject;
        let delta = codex::plan_codex_managed_auth_delta(
            &live,
            subject,
            codex::verified_member(&selected.identity.provider_tenant),
        )
        .map_err(|e| e.reason_code())?;
        let rows = self
            .repository
            .list_all_credentials()
            .map_err(|_| UNKNOWN)?;
        let target = Lineage::new(&selected.credential).resolve(&rows)?;
        if account_revision(target) != account_revision(selected)
            || target.identity.identity_id != selected.identity.identity_id
            || target.identity.provider_subject != *subject
            || target.identity.provider_tenant != selected.identity.provider_tenant
            || target
                .identity
                .provider_tenant
                .starts_with("unverified-v2:")
        {
            return Err(STALE);
        }
        fence::require(&self.secrets, &target.credential, GrantState::Active)
            .map_err(|e| e.reason_code())?;
        let target_lock = self.refresh.lock_for(&target.credential.credential_id);
        let _incoming = target_lock
            .try_lock()
            .map_err(|_| Reason::OperationConflict)?;
        let source = codex::live_chatgpt_account_id(&live.auth_state)
            .filter(|_| resolution.is_none())
            .map(|account| {
                let mut candidates = rows.iter().filter(|r| {
                    r.credential.purpose == CredentialPurpose::CodexNative
                        && r.identity.provider_subject == account
                        && !r.identity.provider_tenant.starts_with("unverified-v2:")
                        && codex::auth_matches_account(
                            &live.auth_state,
                            account,
                            codex::verified_member(&r.identity.provider_tenant),
                        )
                        && r.credential.consumer == Some(ManagedAuthConsumer::Codex)
                });
                let row = candidates.next().ok_or(STALE)?;
                if candidates.next().is_some()
                    || row.credential.refresh_owner != RefreshOwner::CodexNative
                {
                    return Err(STALE);
                }
                Ok(row)
            })
            .transpose()?;
        if let Some(row) = source {
            fence::require(&self.secrets, &row.credential, GrantState::Active)
                .map_err(|e| e.reason_code())?;
        }
        let binding = self
            .repository
            .list_connections()
            .map_err(|_| UNKNOWN)?
            .into_iter()
            .find(|c| c.consumer == ManagedAuthConsumer::Codex && c.provider_slot == "openai");
        if resolution.is_none()
            && binding
                .as_ref()
                .and_then(|c| c.credential_id.as_ref())
                .is_some_and(|id| source.is_none_or(|s| s.credential.credential_id != *id))
        {
            return Err(STALE);
        }
        if delta == CodexManagedAuthDelta::Noop {
            // A selector-only edit must never rotate or replay live native credentials.
            if source.is_none_or(|s| s.credential.credential_id != target.credential.credential_id)
            {
                return Err(STALE);
            }
            let bytes = Zeroizing::new(
                codex::capture_auth_preimage(&codex::auth_path_in(&home))
                    .map_err(|_| UNKNOWN)?
                    .ok_or(STALE)?,
            );
            let document = CodexChatGptAuthDocument::try_from_live_bytes(&bytes).ok_or(STALE)?;
            let mut outcome = codex::project_under_guard(&home, subject, &document, expected)?;
            outcome.pending_restart = needs_restart();
            outcome.outcome = ManagedAuthMutationOutcome::Partial;
            outcome.reason = Some(if outcome.pending_restart {
                Reason::PendingRestart
            } else {
                Reason::PartialCompletion
            });
            self.repository
                .upsert_connection(&Self::codex_binding(target, outcome.pending_restart))
                .map_err(|_| UNKNOWN)?;
            return Ok(outcome);
        }
        if target.credential.refresh_owner != RefreshOwner::Fyagent {
            return Err(Reason::OperationConflict);
        }
        // Incomplete material requires re-authentication. A projection must
        // not silently initiate a network refresh on a stale or native grant.
        let bundle = self.checked_codex_bundle(&target.credential)?;
        let document = codex::materialize_from_bundle(&bundle, subject)?;
        if document.member() != codex::verified_member(&target.identity.provider_tenant) {
            return Err(Reason::IdentityMismatch);
        }
        let bytes = Zeroizing::new(
            document
                .serialize_bytes()
                .map_err(|_| Reason::RequiresReauth)?,
        );
        let source_lock = source.map(|s| self.refresh.lock_for(&s.credential.credential_id));
        let _outgoing = source_lock
            .as_ref()
            .map(|l| l.try_lock().map_err(|_| Reason::OperationConflict))
            .transpose()?;
        if (source.is_some() || resolution.is_some()) && needs_restart() {
            return Err(Reason::CodexExitRequired);
        }
        fs::create_dir_all(&home).map_err(|_| UNKNOWN)?;
        let rotation = source
            .map(|row| self.reconcile_outgoing_codex_live_tokens(&home, &live, row))
            .transpose()?
            .flatten();
        let outgoing = source.map(|s| &s.credential);
        let next = rotation.as_ref().zip(outgoing).map(|(bundle, c)| Lineage {
            id: c.credential_id.clone(),
            generation: bundle.generation(),
            version: SecretVersion::generate().as_str().into(),
        });
        let intent = Intent {
            operation: uuid::Uuid::new_v4(),
            home: target::identity(&home)?,
            before: expected.to_owned(),
            before_auth: live.auth_revision.clone(),
            before_config: live.config_revision.clone(),
            after_config: target::planned_config(&home, &live.config_revision)?,
            rotated: next,
            after_auth: codex::revision_for_bytes(&bytes),
            incoming: Lineage::new(&target.credential),
            outgoing: outgoing.map(Lineage::new),
        };
        if let Some(resolution) = resolution {
            self.detach_replaced_codex(resolution, expected)?;
        }
        let encoded = serde_json::to_vec(&intent).map_err(|_| UNKNOWN)?;
        crate::config::write_backup_file(&path, &encoded).map_err(|_| UNKNOWN)?;
        if fs::read(&path).map_err(|_| UNKNOWN)? != encoded {
            return Err(UNKNOWN);
        }
        // Persist the exact pre-handoff lineage, independent of the journal
        // and SQLite. A restored intent cannot thaw a newer grant.
        let pending = GrantState::Transferring(intent.operation);
        let reserved = GrantState::CodexReserved(intent.operation);
        self.publish_grant_state(
            &target.credential,
            GrantState::Active,
            if outgoing.is_some() {
                reserved
            } else {
                pending
            },
        )
        .map_err(|e| e.reason_code())?;
        if let Some(old) = outgoing {
            self.publish_grant_state(old, GrantState::Active, pending)
                .map_err(|e| e.reason_code())?;
        }
        let mut freeze = vec![(&target.credential, RefreshOwner::Unavailable)];
        if let Some(old) = outgoing {
            freeze.push((old, RefreshOwner::Unavailable));
        }
        self.repository
            .transition_codex_owners(&freeze, None)
            .map_err(|e| e.reason_code())?;
        if let (Some(bundle), Some(next), Some(old)) = (rotation, intent.rotated.as_ref(), outgoing)
        {
            let token = bundle.refresh_token().ok_or(STALE)?;
            let previous = self
                .readback_bundle(&old.secret_handle)
                .map_err(|_| Reason::SecretUnavailable)?;
            if !bundle_matches_credential(&previous, old) {
                return Err(STALE);
            }
            if previous.refresh_token() != Some(token) {
                fence::claim_native_rotation(&self.secrets, token, old).map_err(|_| STALE)?;
            }
            let handle = SecretHandle::new(
                old.secret_handle.secret_ref().clone(),
                SecretVersion::parse(&next.version).map_err(|_| STALE)?,
            );
            self.secrets
                .replace_grant(
                    &old.secret_handle,
                    &handle,
                    bundle.encode().map_err(|e| e.reason_code())?,
                )
                .map_err(|_| Reason::SecretUnavailable)?;
            self.publish_rotation(
                old,
                next,
                &home,
                live.auth_revision.as_deref().ok_or(STALE)?,
            )?;
        }
        if self.codex_home() != home || target::identity(&home)? != intent.home {
            return Err(STALE);
        }
        if outgoing.is_some() {
            // Advance before the first native write. A lost acknowledgement
            // can leave either preimage on disk even after B was consumed.
            self.publish_grant_state(&target.credential, reserved, pending)
                .map_err(|e| e.reason_code())?;
        }
        let mut outcome = codex::project_under_guard(&home, subject, &document, expected)?;
        if !outcome.wrote_auth {
            return Err(STALE);
        }
        // Projected files establish local state, not the identity billed on
        // the first real request. Keep the operation partial until corroborated.
        outcome.outcome = ManagedAuthMutationOutcome::Partial;
        outcome.pending_restart = needs_restart();
        outcome.reason = Some(if outcome.pending_restart {
            Reason::PendingRestart
        } else {
            Reason::PartialCompletion
        });
        if (outgoing.is_some() || resolution.is_some()) && outcome.pending_restart {
            return Err(Reason::PendingRestart);
        }
        self.settle_codex_handoff(&intent, &home, outcome.pending_restart, false)?;
        Ok(outcome)
    }

    pub(crate) fn recover_codex_on_startup<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        needs_restart: impl Fn(&crate::store::AppState) -> bool,
    ) -> Result<(), Reason> {
        if self.fail_closed_snapshot().secret_unavailable {
            return Err(Reason::SecretUnavailable);
        }
        self.recover_codex_handoff_with(|| {
            app.try_state::<crate::store::AppState>()
                .is_none_or(|state| needs_restart(&state))
        })
    }

    pub(in crate::services::managed_auth) fn recover_codex_handoff(&self) -> Result<(), Reason> {
        self.recover_codex_handoff_with(|| {
            self.with_app_state(codex::live_codex_requires_restart_for_app)
                .unwrap_or(true)
        })
    }

    pub(super) fn recover_codex_handoff_with(
        &self,
        needs_restart: impl Fn() -> bool,
    ) -> Result<(), Reason> {
        let path = self.codex_intent_path();
        if path.is_symlink() {
            return Err(STALE);
        }
        if !path.try_exists().map_err(|_| UNKNOWN)? {
            return Ok(());
        }
        let _operation = self.lock_codex_handoff()?;
        let _authority = self.authority_lock().map_err(|e| e.reason_code())?;
        let file = File::open(path).map_err(|_| UNKNOWN)?;
        if !file.metadata().map_err(|_| UNKNOWN)?.is_file() {
            return Err(STALE);
        }
        let intent: Intent = serde_json::from_reader(file.take(4096)).map_err(|_| UNKNOWN)?;
        let home = self.codex_home();
        if needs_restart() {
            return Err(Reason::PendingRestart);
        }
        self.settle_codex_handoff(&intent, &home, true, true)
    }

    fn settle_codex_handoff(
        &self,
        intent: &Intent,
        home: &Path,
        pending_restart: bool,
        recovery: bool,
    ) -> Result<(), Reason> {
        if target::identity(home)? != intent.home || self.codex_home() != home {
            return Err(STALE);
        }
        let mut live = codex::observe_codex_home(home);
        if !live.effective_store.allows_native_file_projection()
            || !matches!(
                live.auth_state,
                codex::CodexNativeAuthState::Missing
                    | codex::CodexNativeAuthState::ThirdPartyApiKeyOnly { .. }
                    | codex::CodexNativeAuthState::ChatGptKnown { .. }
            )
        {
            return Err(STALE);
        }
        let mut rows = self
            .repository
            .list_all_credentials()
            .map_err(|_| UNKNOWN)?;
        if let (Some(old), Some(next)) = (&intent.outgoing, &intent.rotated) {
            if let Ok(previous) = old.resolve(&rows) {
                let grant = self
                    .readback_bundle(&previous.credential.secret_handle)
                    .map_err(|_| Reason::SecretUnavailable)?;
                if grant.generation() != previous.credential.generation {
                    if !recovery
                        || live.connection_revision() != intent.before
                        || previous.credential.refresh_owner != RefreshOwner::Unavailable
                    {
                        return Err(STALE);
                    }
                    self.publish_rotation(
                        &previous.credential,
                        next,
                        home,
                        intent.before_auth.as_deref().ok_or(STALE)?,
                    )?;
                    rows = self
                        .repository
                        .list_all_credentials()
                        .map_err(|_| UNKNOWN)?;
                }
            }
        }
        // An identical external preimage is not proof that the selected
        // login was never published: the client could already have used it
        // and restored the prior file (including the logged-out state).
        if recovery
            && (intent.outgoing.is_none()
                || rows.iter().any(|row| {
                    row.credential.credential_id == intent.incoming.id
                        && row.credential.status == CredentialStatus::RequiresReauth
                }))
            && live.auth_revision == intent.before_auth
            && (live.config_revision == intent.before_config
                || live.config_revision == intent.after_config)
        {
            return self.retire_uncertain_projection(intent, &rows, home, &live);
        }
        let incoming = intent.incoming.resolve(&rows)?;
        let outgoing = intent
            .outgoing
            .as_ref()
            .map(|old| {
                if let Some(next) = &intent.rotated {
                    if let Ok(rotated) = next.resolve(&rows) {
                        return Ok(rotated);
                    }
                    if !recovery || live.connection_revision() != intent.before {
                        return Err(STALE);
                    }
                }
                old.resolve(&rows)
            })
            .transpose()?;
        if recovery
            && live.auth_revision == intent.before_auth
            && live.config_revision == intent.after_config
            && intent.before_config != intent.after_config
        {
            if incoming.credential.refresh_owner != RefreshOwner::Unavailable
                || outgoing.is_some_and(|r| r.credential.refresh_owner != RefreshOwner::Unavailable)
            {
                return Err(STALE);
            }
            target::restore_selector(home, &intent.before_config, &intent.after_config)?;
            live = codex::observe_codex_home(home);
        }
        let projected = live.auth_revision.as_ref() == Some(&intent.after_auth)
            && live.config_revision == intent.after_config
            && live.provider_route.is_official()
            && codex::auth_matches_account(
                &live.auth_state,
                &incoming.identity.provider_subject,
                codex::verified_member(&incoming.identity.provider_tenant),
            );
        let unchanged = recovery
            && live.auth_revision == intent.before_auth
            && (intent.before_auth.is_some()
                || matches!(live.auth_state, codex::CodexNativeAuthState::Missing))
            && live.connection_revision() == intent.before
            && outgoing.map_or_else(
                || codex::live_chatgpt_account_id(&live.auth_state).is_none(),
                |row| {
                    codex::auth_matches_account(
                        &live.auth_state,
                        &row.identity.provider_subject,
                        codex::verified_member(&row.identity.provider_tenant),
                    )
                },
            );
        if !projected && !unchanged {
            return Err(STALE);
        }
        let (to, from) = if projected {
            (RefreshOwner::CodexNative, RefreshOwner::Fyagent)
        } else {
            (RefreshOwner::Fyagent, RefreshOwner::CodexNative)
        };
        let done = incoming.credential.refresh_owner == to
            && outgoing.is_none_or(|row| row.credential.refresh_owner == from);
        let pending = GrantState::Transferring(intent.operation);
        let reserved = GrantState::CodexReserved(intent.operation);
        let mut retire_incoming = false;
        let mut transitions = Vec::new();
        for (row, old, prior, final_owner) in
            std::iter::once((incoming, &intent.incoming, RefreshOwner::Fyagent, to)).chain(
                outgoing
                    .zip(intent.outgoing.as_ref())
                    .map(|(r, l)| (r, l, RefreshOwner::CodexNative, from)),
            )
        {
            let mut previous = row.credential.clone();
            previous.refresh_owner = prior;
            previous.generation = old.generation;
            previous.secret_handle = SecretHandle::new(
                previous.secret_handle.secret_ref().clone(),
                SecretVersion::parse(&old.version).map_err(|_| STALE)?,
            );
            let mut resolved = row.credential.clone();
            resolved.refresh_owner = final_owner;
            if done && fence::require(&self.secrets, &resolved, GrantState::Active).is_ok() {
                continue;
            }
            let state = fence::read_state(&self.secrets, &previous).map_err(|_| STALE)?;
            if unchanged && prior == RefreshOwner::Fyagent {
                if state == pending || (done && state == GrantState::Suspended) {
                    retire_incoming = true;
                    continue;
                }
                if state != reserved {
                    return Err(STALE);
                }
            } else if state != pending {
                return Err(STALE);
            }
            transitions.push((previous, resolved, state));
        }
        if !done {
            if incoming.credential.refresh_owner != RefreshOwner::Unavailable
                || outgoing.is_some_and(|r| r.credential.refresh_owner != RefreshOwner::Unavailable)
            {
                return Err(STALE);
            }
            self.checked_codex_bundle(&incoming.credential)?;
            let mut changes = vec![(&incoming.credential, to)];
            if let Some(previous) = outgoing {
                self.checked_codex_bundle(&previous.credential)?;
                changes.push((&previous.credential, from));
            }
            let binding = projected.then(|| Self::codex_binding(incoming, pending_restart));
            self.repository
                .transition_codex_owners(&changes, binding.as_ref())
                .map_err(|e| e.reason_code())?;
        }
        for (prior, resolved, state) in transitions {
            fence::advance(
                &self.secrets,
                &resolved,
                Some((&prior, state)),
                GrantState::Active,
                false,
            )
            .map_err(|e| e.reason_code())?;
        }
        if retire_incoming {
            // Restore A first. B remains fenced throughout SQL publication,
            // including a crash before its final requires_reauth write.
            let current = self
                .repository
                .list_all_credentials()
                .map_err(|_| UNKNOWN)?;
            return self.retire_uncertain_projection(intent, &current, home, &live);
        }
        fs::remove_file(self.codex_intent_path()).map_err(|_| UNKNOWN)
    }
    fn codex_binding(row: &CredentialWithIdentity, pending_restart: bool) -> ConnectionRecord {
        let now = chrono::Utc::now().timestamp();
        let connection_id = stable_connection_id(ManagedAuthConsumer::Codex, "", "openai");
        ConnectionRecord {
            connection_id: connection_id.clone(),
            consumer: ManagedAuthConsumer::Codex,
            target_id: String::new(),
            provider_slot: "openai".to_string(),
            credential_id: Some(row.credential.credential_id.clone()),
            desired_revision: stable_revision(&[&connection_id, "desired"]),
            observed_revision: Some(stable_revision(&[&connection_id, "observed"])),
            status: if pending_restart {
                ConnectionStatus::PendingRestart
            } else {
                ConnectionStatus::Checking
            },
            request_mode: ManagedAuthRequestMode::Unknown,
            request_provider_label: None,
            official_session_preserved: Some(true),
            pending_restart,
            created_at: now,
            updated_at: now,
        }
    }
}
