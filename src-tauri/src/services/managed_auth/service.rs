#[path = "authority.rs"]
mod authority;
#[path = "removal.rs"]
pub(super) mod removal;
use crate::services::auth_fence::{self as fence, State as GrantState};
#[path = "codex_handoff.rs"]
mod codex_handoff;
#[path = "opencode_handoff.rs"]
mod opencode_handoff;
#[path = "quota.rs"]
mod quota;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chrono::SecondsFormat;
use tauri::Manager;
use zeroize::{Zeroize, Zeroizing};

use crate::database::Database;
use crate::proxy::providers::copilot_auth::exchange_github_token_for_copilot;
use crate::proxy::providers::xai_oauth_auth::XaiOAuthManager;
use crate::services::managed_auth::login::LoginHooks;
use crate::services::managed_auth::login_sessions::LoginSessionStore;
use crate::services::managed_auth::providers::openai;
use crate::services::managed_auth::providers::xai::XaiLoginHooks;
use crate::services::secret::{
    DecodeSecret, SecretAvailability, SecretBackend, SecretErrorCode, SecretHandle, SecretPresence,
    SecretPurpose, SecretRef, SecretService, SecretVersion,
};

use super::consumers::opencode::{self, ProjectionEntry};
use super::migration::{
    self, LegacyCredentialInput, CODEX_MIGRATION_ID, COPILOT_MIGRATION_ID, XAI_MIGRATION_ID,
};
use super::{
    now_timestamp, stable_connection_id, stable_credential_id, stable_identity_id, stable_revision,
    ConnectionRecord, ConnectionStatus, CredentialPurpose, CredentialRecord, CredentialStatus,
    CredentialWithIdentity, IdentityRecord, ManagedAuthAccountAction, ManagedAuthAccountQuota,
    ManagedAuthAccountRemovalImpact, ManagedAuthAccountRemovalPreview, ManagedAuthAccountSummary,
    ManagedAuthConnectionAction, ManagedAuthConnectionActionRequest, ManagedAuthConnectionState,
    ManagedAuthConnectionSummary, ManagedAuthConsumer, ManagedAuthCoreError,
    ManagedAuthCredentialManager, ManagedAuthErrorDto, ManagedAuthHealth, ManagedAuthLoginMethod,
    ManagedAuthMutationOutcome, ManagedAuthMutationResult, ManagedAuthOverview,
    ManagedAuthProvider, ManagedAuthProviderSummary, ManagedAuthQuotaStatus,
    ManagedAuthQuotaWindow, ManagedAuthReasonCode, ManagedAuthRepository, ManagedAuthRequestMode,
    ManagedAuthSecretBundle, ManagedAuthSecretBundleParts, MigrationStatus, NewCredential,
    RefreshOwner, MANAGED_AUTH_CONTRACT_VERSION,
};

pub(crate) type NativeManagedAuthService =
    ManagedAuthService<crate::services::secret::NativeSecretBackend>;

/// Routing identity for one explicit WorkBuddy account. No token material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkBuddyAccountAdmission {
    pub(crate) identity_id: String,
    pub(crate) legacy_account_id: String,
    pub(crate) provider: ManagedAuthProvider,
    pub(crate) credential_id: String,
    pub(crate) generation: u64,
}

pub(crate) struct AccessMaterial {
    access_token: Zeroizing<String>,
    routing_subject: Option<String>,
    // Retain the admitted lineage for a bounded 401 refresh. Never resolve the
    // default account again after a request has already been authenticated.
    credential: CredentialRecord,
}

impl AccessMaterial {
    pub(crate) fn access_token(&self) -> &str {
        self.access_token.as_str()
    }

    pub(crate) fn routing_subject(&self) -> Option<&str> {
        self.routing_subject.as_deref()
    }

    fn into_quota_access(self) -> QuotaAccess {
        QuotaAccess {
            provider: self.credential.provider,
            access_token: self.access_token,
            routing_subject: self.routing_subject,
            credential: self.credential,
            native_owned: false,
        }
    }
}

struct QuotaAccess {
    credential: CredentialRecord,
    provider: ManagedAuthProvider,
    access_token: Zeroizing<String>,
    routing_subject: Option<String>,
    native_owned: bool,
}

impl QuotaAccess {
    fn provider(&self) -> ManagedAuthProvider {
        self.provider
    }

    fn access_token(&self) -> &str {
        self.access_token.as_str()
    }

    fn routing_subject(&self) -> Option<&str> {
        self.routing_subject.as_deref()
    }
}

enum NativeQuotaRead {
    Expired,
    Missing,
    Unavailable(ManagedAuthCoreError),
}

#[derive(Zeroize)]
#[zeroize(drop)]
struct RefreshedGrant {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    #[zeroize(skip)]
    expires_in: Option<i64>,
}

enum ProxyRefreshFailure {
    Terminal,
    Retriable,
    RateLimited(i64),
    Unknown,
}

impl std::fmt::Debug for AccessMaterial {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AccessMaterial")
            .field("access_token", &"<redacted>")
            .field("routing_subject", &self.routing_subject)
            .finish()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CompatibilityAccount {
    pub(crate) id: String,
    pub(crate) login: String,
    pub(crate) avatar_url: Option<String>,
    pub(crate) authenticated_at: i64,
    pub(crate) is_default: bool,
    pub(crate) requires_reauth: bool,
    pub(crate) chatgpt_account_id: Option<String>,
    pub(crate) github_domain: String,
}

pub(crate) struct FailClosedState {
    pub(crate) secret_unavailable: bool,
    pub(crate) migration_blocked: bool,
}

struct RefreshCoordinator {
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl RefreshCoordinator {
    fn new() -> Self {
        Self {
            locks: Mutex::new(HashMap::new()),
        }
    }

    fn lock_for(&self, credential_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(|error| error.into_inner());
        locks
            .entry(credential_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }
}

pub(crate) struct ManagedAuthService<B>
where
    B: SecretBackend,
{
    pub(crate) repository: ManagedAuthRepository,
    secrets: SecretService<B>,
    config_dir: PathBuf,
    refresh: RefreshCoordinator,
    quota: quota::Readings,
    fail_closed: Mutex<FailClosedState>,
    pub(crate) login_sessions: LoginSessionStore,
    pub(crate) login_hooks: Mutex<LoginHooks>,
    pub(crate) xai_hooks: Mutex<XaiLoginHooks>,
    pub(super) connection_previews: super::connection_actions::ConnectionActionPreviews,
    app_handle: Mutex<Option<tauri::AppHandle>>,
}

impl<B> ManagedAuthService<B>
where
    B: SecretBackend,
{
    pub(crate) fn new(db: Arc<Database>, secrets: SecretService<B>, config_dir: PathBuf) -> Self {
        Self {
            repository: ManagedAuthRepository::new(db),
            secrets,
            config_dir,
            refresh: RefreshCoordinator::new(),
            quota: Default::default(),
            fail_closed: Mutex::new(FailClosedState {
                secret_unavailable: false,
                migration_blocked: false,
            }),
            login_sessions: LoginSessionStore::default(),
            login_hooks: Mutex::new(LoginHooks::default()),
            xai_hooks: Mutex::new(XaiLoginHooks::default()),
            connection_previews: super::connection_actions::ConnectionActionPreviews::default(),
            app_handle: Mutex::new(None),
        }
    }

    pub(crate) fn attach_app_handle(&self, handle: tauri::AppHandle) {
        *self
            .app_handle
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(handle);
    }

    pub(crate) fn with_app_state<R>(
        &self,
        callback: impl FnOnce(&crate::store::AppState) -> R,
    ) -> Option<R> {
        let guard = self
            .app_handle
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let handle = guard.as_ref()?;
        let state = handle.try_state::<crate::store::AppState>()?;
        Some(callback(&state))
    }

    pub(crate) fn repository(&self) -> &ManagedAuthRepository {
        &self.repository
    }

    #[cfg(test)]
    pub(crate) fn set_login_hooks(&self, hooks: LoginHooks) {
        *self
            .login_hooks
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = hooks;
    }

    #[cfg(test)]
    pub(crate) fn set_xai_login_hooks(&self, hooks: XaiLoginHooks) {
        *self
            .xai_hooks
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = hooks;
    }

    pub(crate) fn startup(&self) -> Result<(), ManagedAuthCoreError> {
        if !self.secret_backend_ready() {
            // Preserve the source untouched. A locked store cannot attest
            // that an old rotating grant has not already been revoked.
            self.set_fail_closed(true, false);
            return Ok(());
        }
        if let Err(error) = self.recover_credentials() {
            log::warn!("[ManagedAuth] credential recovery failed: {error}");
            self.set_fail_closed(false, true);
        }
        if self.recover_opencode().is_err() {
            log::warn!("[ManagedAuth] OpenCode ownership could not be verified");
        }
        if self.recover_codex_handoff().is_err() {
            log::warn!("[ManagedAuth] Codex ownership remains suspended pending reconciliation");
        }
        match migration::prepare_legacy_stores(self, &self.config_dir) {
            Ok(()) => {}
            Err(ManagedAuthCoreError::SecretUnavailable) => {
                self.set_fail_closed(true, true);
            }
            Err(error) => {
                log::warn!("[ManagedAuth] legacy store migration blocked: {error}");
                self.set_fail_closed(false, true);
            }
        }
        if let Err(error) = self.finalize_prepared_sources() {
            log::warn!("[ManagedAuth] legacy store finalize deferred: {error}");
            if matches!(
                error,
                ManagedAuthCoreError::SecretUnavailable | ManagedAuthCoreError::SecretMissing
            ) {
                self.set_fail_closed(true, true);
            }
        }
        if let Err(error) = self.upsert_proxy_connections() {
            log::warn!("[ManagedAuth] proxy connection projection failed: {error}");
        }
        Ok(())
    }

    pub(crate) fn legacy_store_sealed(&self, migration_id: &str) -> bool {
        // An absent migration row does not prove absence of a legacy file.
        // A read failure can precede the journal, or a restored file can
        // appear after startup. Only the importer may read rotating grants.
        if matches!(migration_id, CODEX_MIGRATION_ID | XAI_MIGRATION_ID) {
            return true;
        }
        match self.repository.get_migration(migration_id) {
            Ok(Some(record)) => matches!(
                record.status,
                MigrationStatus::Prepared | MigrationStatus::Completed
            ),
            Ok(None) => false,
            Err(_) => true,
        }
    }

    pub(crate) fn provision_legacy_credential(
        &self,
        input: LegacyCredentialInput,
    ) -> Result<CredentialRecord, ManagedAuthCoreError> {
        let lock = self.refresh.lock_for(&stable_credential_id(
            input.provider,
            input.purpose,
            input.consumer,
            &input.legacy_account_id,
        ));
        let _guard = lock.blocking_lock();
        self.provision_legacy_credential_locked(input)
    }

    /// Revalidate the exact credential that was shown in the login review.
    /// A refresh, deletion or replacement invalidates that confirmation.
    pub(super) fn provision_confirmed_grant(
        &self,
        expected: Option<&CredentialRecord>,
        input: LegacyCredentialInput,
    ) -> Result<CredentialRecord, ManagedAuthCoreError> {
        let id = stable_credential_id(
            input.provider,
            input.purpose,
            input.consumer,
            &input.legacy_account_id,
        );
        let lock = self.refresh.lock_for(&id);
        let _guard = lock.blocking_lock();
        match (expected, self.repository.get_credential(&id)?) {
            (None, None) => self.provision_legacy_credential_locked(input),
            (Some(old), Some(now))
                if old.credential_id == now.credential_id
                    && old.secret_handle == now.secret_handle
                    && old.generation == now.generation
                    && now.identity_id
                        == stable_identity_id(
                            input.provider,
                            &input.provider_subject,
                            &input.provider_tenant,
                        )
                    && old.status == now.status
                    && matches!(
                        now.status,
                        CredentialStatus::Ready | CredentialStatus::RequiresReauth
                    )
                    && old.refresh_owner == now.refresh_owner =>
            {
                self.replace_fresh_fyagent_grant_locked(now, input)
            }
            _ => Err(ManagedAuthCoreError::Stale),
        }
    }

    pub(crate) fn recover_credentials(&self) -> Result<(), ManagedAuthCoreError> {
        {
            let _authority = self.authority_lock()?;
            self.finish_suspended_codex_detach()?;
            for row in self.repository.list_all_credentials()? {
                let c = &row.credential;
                if (matches!(
                    c.refresh_owner,
                    RefreshOwner::Fyagent | RefreshOwner::Opencode
                ) || (c.refresh_owner == RefreshOwner::CodexNative
                    && c.status == CredentialStatus::RequiresReauth))
                    && matches!(
                        c.status,
                        CredentialStatus::Ready | CredentialStatus::RequiresReauth
                    )
                {
                    self.finish_login_replacement(c, None)?;
                }
            }
        }
        let recoverable = self.repository.list_recoverable_credentials()?;
        for credential in recoverable {
            let lock = self.refresh.lock_for(&credential.credential_id);
            let _guard = lock.blocking_lock();
            self.recover_one(&credential)?;
        }
        Ok(())
    }

    pub(crate) fn overview(&self) -> ManagedAuthOverview {
        match self.overview_inner() {
            Ok(overview) => overview,
            Err(error) => {
                log::warn!("[ManagedAuth] overview failed: {error}");
                let mut overview = ManagedAuthOverview::unavailable();
                overview.reason_codes = vec![error.reason_code()];
                overview
            }
        }
    }

    /// Resolve the public overview identity to the one FyAgent-owned Proxy
    /// credential. This is an admission/readback check, never a refresh or an
    /// export of native consumer credentials.
    pub(crate) fn xai_proxy_account(
        &self,
        account_id: &str,
    ) -> Result<CredentialWithIdentity, ManagedAuthCoreError> {
        let selected = self.proxy_account(account_id)?;
        if selected.credential.provider != ManagedAuthProvider::Xai {
            return Err(ManagedAuthCoreError::NotFound);
        }
        Ok(selected)
    }

    pub(crate) fn proxy_account(
        &self,
        account_id: &str,
    ) -> Result<CredentialWithIdentity, ManagedAuthCoreError> {
        let selected = self
            .credentials_for_account(account_id)?
            .into_iter()
            .find(|row| {
                matches!(
                    row.credential.provider,
                    ManagedAuthProvider::Openai | ManagedAuthProvider::Xai
                ) && row.credential.purpose == CredentialPurpose::ProxyUpstream
                    && row.credential.consumer == Some(ManagedAuthConsumer::FyagentProxy)
            })
            .ok_or(ManagedAuthCoreError::NotFound)?;
        let credential = &selected.credential;
        if credential.status != CredentialStatus::Ready
            || credential.refresh_owner != RefreshOwner::Fyagent
        {
            return Err(ManagedAuthCoreError::Conflict);
        }
        let bundle = self.admitted_bundle(credential)?;
        if !bundle_matches_credential(&bundle, credential)
            || (bundle.refresh_token().is_none()
                && (bundle.access_token().is_none()
                    || access_expired(credential.access_expires_at)))
        {
            return Err(ManagedAuthCoreError::SecretMissing);
        }
        Ok(selected)
    }

    /// Admit one explicit proxy account. The default account is never selected.
    pub(crate) fn admit_explicit_workbuddy_account(
        &self,
        account_id: &str,
    ) -> Result<WorkBuddyAccountAdmission, ManagedAuthCoreError> {
        let selected = self.proxy_account(account_id)?;
        if selected.identity.identity_id != account_id {
            return Err(ManagedAuthCoreError::NotFound);
        }
        Ok(WorkBuddyAccountAdmission {
            identity_id: selected.identity.identity_id,
            legacy_account_id: selected.credential.legacy_account_id,
            provider: selected.credential.provider,
            credential_id: selected.credential.credential_id,
            generation: selected.credential.generation,
        })
    }

    pub(crate) async fn fetch_xai_models(
        &self,
        account_id: &str,
        scope: Option<crate::services::experimental_subscriptions::ModelScope>,
    ) -> Result<Vec<crate::services::model_fetch::FetchedModel>, String> {
        let scope = scope.ok_or(crate::services::experimental_subscriptions::BLOCKED)?;
        if crate::services::experimental_subscriptions::require(
            self.repository.database(),
            account_id,
            &scope.target,
            Some(&scope.consent_id),
        )? != "xai"
        {
            return Err(crate::services::experimental_subscriptions::BLOCKED.into());
        }
        self.xai_proxy_account(account_id)
            .map_err(|_| "Grok subscription account is unavailable".to_string())?;
        // The official CLI documents this routing alias, not an entitlement
        // catalog. Never send a session token to the API-key /models endpoint.
        Ok(vec![crate::services::model_fetch::FetchedModel {
            id: "grok-build".into(),
            owned_by: Some("xai".into()),
        }])
    }

    async fn query_quota_serialized<F, Fut>(
        &self,
        access: QuotaAccess,
        query: F,
    ) -> Result<Fut::Output, ManagedAuthCoreError>
    where
        F: FnOnce(QuotaAccess) -> Fut,
        Fut: std::future::Future,
    {
        let expected = access.credential.clone();
        let lock = self.refresh.lock_for(&expected.credential_id);
        let _guard = lock.lock().await;
        let check = || {
            let current = self
                .repository
                .get_credential(&expected.credential_id)?
                .ok_or(ManagedAuthCoreError::Stale)?;
            if current.status != CredentialStatus::Ready
                || fence::binding(&current) != fence::binding(&expected)
            {
                return Err(ManagedAuthCoreError::Stale);
            }
            fence::require(&self.secrets, &current, GrantState::Active)?;
            Ok(())
        };
        check()?;
        let result = query(access).await;
        check()?;
        Ok(result)
    }

    fn read_native_quota_access(
        &self,
        rows: &[CredentialWithIdentity],
        provider: ManagedAuthProvider,
    ) -> Result<QuotaAccess, NativeQuotaRead> {
        let mut expired = false;
        for row in rows {
            if row.credential.provider != provider
                || row.credential.status != CredentialStatus::Ready
                || !is_native_quota_session(&row.credential)
                || self.detached_opencode(&row.credential)
            {
                continue;
            }
            let bundle = self
                .admitted_bundle(&row.credential)
                .map_err(NativeQuotaRead::Unavailable)?;
            if !bundle_matches_credential(&bundle, &row.credential) {
                continue;
            }
            match bundle.access_token() {
                Some(token) if !access_expired(row.credential.access_expires_at) => {
                    return Ok(QuotaAccess {
                        provider,
                        access_token: Zeroizing::new(token.to_string()),
                        routing_subject: Some(row.identity.provider_subject.clone()),
                        credential: row.credential.clone(),
                        native_owned: true,
                    });
                }
                _ => expired = true,
            }
        }
        if expired {
            Err(NativeQuotaRead::Expired)
        } else {
            Err(NativeQuotaRead::Missing)
        }
    }

    pub(crate) async fn resolve_access_material(
        &self,
        provider: ManagedAuthProvider,
        legacy_account_id: Option<&str>,
    ) -> Result<AccessMaterial, ManagedAuthCoreError> {
        let (purpose, consumer) = purpose_for_provider(provider);
        let credential = match legacy_account_id {
            Some(legacy_id) => self
                .repository
                .get_credential_by_legacy(provider, purpose, consumer, legacy_id)?
                .ok_or(ManagedAuthCoreError::NotFound)?,
            None => {
                let default_id = self
                    .repository
                    .get_default(provider, purpose, consumer)?
                    .ok_or(ManagedAuthCoreError::NotFound)?;
                self.repository
                    .get_credential(&default_id)?
                    .ok_or(ManagedAuthCoreError::NotFound)?
            }
        };
        if (credential.provider, credential.purpose, credential.consumer)
            != (provider, purpose, consumer)
        {
            return Err(ManagedAuthCoreError::Conflict);
        }
        self.resolve_credential_access(credential).await
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn replace_bundle_cas(
        &self,
        credential_id: &str,
        expected_generation: u64,
        expected_owner: RefreshOwner,
        bundle: ManagedAuthSecretBundle,
    ) -> Result<bool, ManagedAuthCoreError> {
        let lock = self.refresh.lock_for(credential_id);
        let _guard = lock.blocking_lock();
        let _authority = self.authority_lock()?;
        self.publish_rotation_cas(
            credential_id,
            expected_generation,
            expected_owner,
            bundle,
            GrantState::Active,
        )
    }

    pub(crate) fn set_default_account(
        &self,
        account_id: &str,
        expected_revision: &str,
    ) -> Result<ManagedAuthMutationResult, ManagedAuthCoreError> {
        let authority = self.authority_lock()?;
        let rows = self.credentials_for_account(account_id)?;
        if rows.is_empty() {
            return Err(ManagedAuthCoreError::NotFound);
        }
        let sibling_refs: Vec<&CredentialWithIdentity> = rows.iter().collect();
        if account_summary_revision(&sibling_refs) != expected_revision {
            return Err(ManagedAuthCoreError::Stale);
        }
        let provider = rows[0].identity.provider;
        let (purpose, consumer) = purpose_for_provider(provider);
        let Some(selected) = rows.iter().find(|row| {
            row.credential.provider == provider
                && row.credential.purpose == purpose
                && row.credential.consumer == consumer
                && row.credential.status == CredentialStatus::Ready
                && row.credential.refresh_owner == RefreshOwner::Fyagent
        }) else {
            return Err(ManagedAuthCoreError::Conflict);
        };
        if let Some(reason) = self.refresh_advisory(&selected.credential) {
            if !matches!(
                reason,
                ManagedAuthReasonCode::RefreshPaused | ManagedAuthReasonCode::RefreshRateLimited
            ) {
                return Err(ManagedAuthCoreError::Conflict);
            }
        }
        self.admitted_bundle(&selected.credential)?;
        let now = chrono::Utc::now().timestamp();
        if !self.repository.set_default(
            selected.credential.provider,
            selected.credential.purpose,
            selected.credential.consumer,
            &selected.credential.credential_id,
            now,
        )? {
            return Err(ManagedAuthCoreError::Conflict);
        }
        drop(authority);
        Ok(self.mutation_result(ManagedAuthMutationOutcome::Completed, None))
    }

    pub(crate) fn preview_account_removal(
        &self,
        account_id: &str,
        expected_revision: &str,
    ) -> Result<ManagedAuthAccountRemovalPreview, ManagedAuthCoreError> {
        self.upsert_proxy_connections()?;
        let rows = self.credentials_for_account(account_id)?;
        if rows.is_empty() {
            return Err(ManagedAuthCoreError::NotFound);
        }
        let sibling_refs: Vec<&CredentialWithIdentity> = rows.iter().collect();
        let actual_revision = account_summary_revision(&sibling_refs);
        if actual_revision != expected_revision {
            return Err(ManagedAuthCoreError::Stale);
        }
        let connections = self.repository.list_connections()?;
        let credential_ids: Vec<&str> = rows
            .iter()
            .map(|row| row.credential.credential_id.as_str())
            .collect();
        let disconnects = connections
            .iter()
            .filter(|connection| {
                connection
                    .credential_id
                    .as_deref()
                    .is_some_and(|id| credential_ids.contains(&id))
            })
            .map(|connection| ManagedAuthAccountRemovalImpact {
                consumer: connection.consumer,
                target_label: connection.request_provider_label.clone(),
                request_mode: connection.request_mode,
            })
            .collect::<Vec<_>>();
        Ok(ManagedAuthAccountRemovalPreview {
            contract_version: MANAGED_AUTH_CONTRACT_VERSION,
            preview_id: removal::preview_id(account_id, expected_revision, &rows, &connections),
            account_id: account_id.to_string(),
            expected_revision: expected_revision.to_string(),
            disconnects,
            preserved: Vec::new(),
            can_apply: true,
            reason_codes: Vec::new(),
        })
    }

    pub(crate) fn apply_opencode_connection_action(
        &self,
        request: &ManagedAuthConnectionActionRequest,
        target_revision: Option<&str>,
    ) -> Result<ManagedAuthMutationResult, ManagedAuthErrorDto> {
        let provider = opencode::slot_for_connection_id(&request.connection_id)
            .ok_or_else(ManagedAuthErrorDto::unavailable)?;
        match request.action {
            ManagedAuthConnectionAction::Refresh => {
                Ok(self.mutation_result(ManagedAuthMutationOutcome::Completed, None))
            }
            ManagedAuthConnectionAction::Disconnect => {
                self.opencode_disconnect(provider, &request.expected_revision)
            }
            ManagedAuthConnectionAction::ConnectAccount
            | ManagedAuthConnectionAction::SwitchAccount => {
                self.opencode_connect(provider, request, target_revision)
            }
            ManagedAuthConnectionAction::Restart => {
                self.opencode_ack_restart(provider, &request.expected_revision)
            }
            _ => Err(ManagedAuthErrorDto::unavailable()),
        }
    }

    pub(crate) fn compatibility_accounts(
        &self,
        provider: ManagedAuthProvider,
    ) -> Result<Vec<CompatibilityAccount>, ManagedAuthCoreError> {
        let (purpose, consumer) = purpose_for_provider(provider);
        let rows = self
            .repository
            .list_credentials(provider, purpose, consumer)?;
        Ok(rows
            .into_iter()
            .filter(|row| {
                matches!(
                    row.credential.status,
                    CredentialStatus::Ready | CredentialStatus::RequiresReauth
                )
            })
            .map(|row| CompatibilityAccount {
                id: row.credential.legacy_account_id.clone(),
                login: row.identity.login.clone(),
                avatar_url: row.identity.avatar_url.clone(),
                authenticated_at: row.credential.authenticated_at,
                is_default: row.is_default,
                requires_reauth: row.credential.status == CredentialStatus::RequiresReauth,
                chatgpt_account_id: (provider == ManagedAuthProvider::Openai)
                    .then(|| row.identity.provider_subject.clone()),
                github_domain: if provider == ManagedAuthProvider::GithubCopilot {
                    row.identity.provider_tenant.clone()
                } else {
                    "github.com".to_string()
                },
            })
            .collect())
    }

    pub(crate) fn has_legacy_credential(
        &self,
        provider: ManagedAuthProvider,
        legacy_account_id: &str,
    ) -> bool {
        let (purpose, consumer) = purpose_for_provider(provider);
        self.repository
            .get_credential_by_legacy(provider, purpose, consumer, legacy_account_id)
            .ok()
            .flatten()
            .is_some_and(|credential| {
                matches!(
                    credential.status,
                    CredentialStatus::Ready | CredentialStatus::RequiresReauth
                )
            })
    }

    fn provision_legacy_credential_locked(
        &self,
        input: LegacyCredentialInput,
    ) -> Result<CredentialRecord, ManagedAuthCoreError> {
        let now = chrono::Utc::now().timestamp();
        let identity_id = stable_identity_id(
            input.provider,
            &input.provider_subject,
            &input.provider_tenant,
        );
        let credential_id = stable_credential_id(
            input.provider,
            input.purpose,
            input.consumer,
            &input.legacy_account_id,
        );
        let reserved = self.secrets.reserve();
        let desired_status = input.desired_status;
        let make_default = input.make_default;
        let new_credential = NewCredential {
            identity: IdentityRecord {
                identity_id: identity_id.clone(),
                provider: input.provider,
                provider_subject: input.provider_subject.clone(),
                provider_tenant: input.provider_tenant.clone(),
                login: input.login.clone(),
                display_name: input.display_name.clone(),
                avatar_url: input.avatar_url.clone(),
                created_at: input.authenticated_at,
                updated_at: now,
            },
            credential: CredentialRecord {
                credential_id: credential_id.clone(),
                identity_id,
                provider: input.provider,
                purpose: input.purpose,
                consumer: input.consumer,
                legacy_account_id: input.legacy_account_id.clone(),
                secret_handle: reserved.clone(),
                refresh_owner: input.refresh_owner,
                generation: 1,
                access_expires_at: input.access_expires_at,
                status: CredentialStatus::Provisioning,
                authenticated_at: input.authenticated_at,
                refreshed_at: None,
                migration_id: input.migration_id.map(str::to_string),
                created_at: now,
                updated_at: now,
            },
        };
        // A Codex grant without its ID token cannot be restored. Reject a
        // lossy first login before committing even a provisioning row.
        let encode_for = |stored: &CredentialRecord| {
            let bundle = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
                credential_id: stored.credential_id.clone(),
                provider: stored.provider,
                generation: stored.generation,
                access_token: input.access_token.as_deref().cloned(),
                refresh_token: input.refresh_token.as_deref().cloned(),
                id_token: input.id_token.as_deref().cloned(),
                token_type: None,
                granted_scopes: Vec::new(),
                issued_at: Some(input.authenticated_at),
                expires_at: input.access_expires_at,
            })?;
            if stored.purpose == CredentialPurpose::CodexNative {
                bundle.require_lossless_encoding()?;
            }
            bundle.encode()
        };
        // Validate size and representation before even reading a rotation
        // claim. A rejected grant must not create a row or prompt the OS.
        let preflight = encode_for(&new_credential.credential)?;
        let _authority = self.authority_lock()?;
        let existing = self.repository.get_credential(&credential_id)?;
        // A migration retry may verify a completed row, never recreate a
        // missing or rotated root from a restored plaintext file.
        if let (Some(source), Some(row)) = (input.migration_id, existing.as_ref()) {
            if row.migration_id.as_deref() != Some(source)
                || row.generation != 1
                || row.identity_id != new_credential.identity.identity_id
                || row.authenticated_at != input.authenticated_at
                || row.refresh_owner != input.refresh_owner
                || row.status != desired_status
            {
                return Err(ManagedAuthCoreError::Stale);
            }
            let saved = self.readback_bundle(&row.secret_handle)?;
            if !bundle_matches_credential(&saved, row)
                || saved.refresh_token() != input.refresh_token.as_ref().map(|s| s.as_str())
                || saved.access_token() != input.access_token.as_ref().map(|s| s.as_str())
                || saved.id_token() != input.id_token.as_ref().map(|s| s.as_str())
            {
                return Err(ManagedAuthCoreError::Stale);
            }
            let state = if row.status == CredentialStatus::Ready {
                GrantState::Active
            } else {
                GrantState::Suspended
            };
            fence::require(&self.secrets, row, state)?;
            return Ok(row.clone());
        }
        if input.provider != ManagedAuthProvider::GithubCopilot && existing.is_none() {
            if let Some(token) = &input.refresh_token {
                fence::refuse_claimed(&self.secrets, token)?;
            }
        }
        if existing.is_none() && input.migration_id.is_none() {
            fence::retire_orphaned_grant(&self.secrets, &credential_id, |key| {
                match self.readback_bundle(key) {
                    Ok(bundle)
                        if bundle.credential_id() == credential_id
                            && bundle.provider() == input.provider =>
                    {
                        Ok(())
                    }
                    Err(ManagedAuthCoreError::SecretMissing) => Ok(()),
                    Err(e) => Err(e),
                    _ => Err(ManagedAuthCoreError::Conflict),
                }
            })?;
        }
        let stored_res = self.repository.begin_provisioning(&new_credential);
        let stored = stored_res?;
        if input.migration_id.is_none()
            && matches!(
                stored.status,
                CredentialStatus::Ready | CredentialStatus::RequiresReauth
            )
        {
            if stored.purpose != CredentialPurpose::ProxyUpstream
                || stored.consumer != Some(ManagedAuthConsumer::FyagentProxy)
            {
                return Err(ManagedAuthCoreError::Conflict);
            }
            drop(_authority);
            return self.replace_fresh_fyagent_grant_locked(stored, input);
        }
        if stored.secret_handle != reserved {
            return Err(ManagedAuthCoreError::Stale);
        }
        let handle = stored.secret_handle.clone();
        let encoded = if stored.credential_id == new_credential.credential.credential_id
            && stored.provider == new_credential.credential.provider
            && stored.generation == new_credential.credential.generation
        {
            preflight
        } else {
            encode_for(&stored)?
        };
        // Bind the random vault reference before writing any token. This
        // reservation is not authority to refresh or use a partial login.
        // Even an empty catalog restore can retire it after interruption.
        fence::advance(
            &self.secrets,
            &stored,
            None,
            GrantState::Suspended,
            input.migration_id.is_none(),
        )?;
        let create_res = self.secrets.create_grant(&handle, encoded);
        let created = match create_res {
            Ok(_) => true,
            Err(error) if error.code() == SecretErrorCode::AlreadyExists => false,
            Err(error) if error.code() == SecretErrorCode::Missing => {
                self.repository.set_status(
                    &stored.credential_id,
                    CredentialStatus::SecretMissing,
                    now,
                )?;
                return Err(error.into());
            }
            Err(error)
                if matches!(
                    error.code(),
                    SecretErrorCode::BackendUnavailable
                        | SecretErrorCode::Locked
                        | SecretErrorCode::PermissionDenied
                ) =>
            {
                // create_reserved never wrote an item. Do not mark
                // migration_blocked: that health hid Remove and trapped
                // login leftovers.
                self.repository.set_status(
                    &stored.credential_id,
                    CredentialStatus::SecretMissing,
                    now,
                )?;
                return Err(ManagedAuthCoreError::SecretUnavailable);
            }
            Err(error) => {
                return Err(error.into());
            }
        };
        let readback = self.readback_bundle(&handle)?;
        if !bundle_matches_credential(&readback, &stored) {
            return Err(ManagedAuthCoreError::InvalidData);
        }
        if stored.provider != ManagedAuthProvider::GithubCopilot {
            if let Some(token) = readback.refresh_token() {
                fence::claim_rotation(&self.secrets, token, handle.version())?;
            }
        }
        if created && handle == reserved {
            let state = if desired_status == CredentialStatus::Ready {
                GrantState::Active
            } else {
                GrantState::Suspended
            };
            fence::advance(
                &self.secrets,
                &stored,
                Some((&stored, GrantState::Suspended)),
                state,
                false,
            )?;
        } else if desired_status == CredentialStatus::Ready {
            fence::require(&self.secrets, &stored, GrantState::Active)?;
        }
        let marked_res = self.repository.mark_ready(
            &stored.credential_id,
            stored.generation,
            handle.version(),
            desired_status,
            now,
        );
        let marked = marked_res?;
        if !marked {
            return Err(ManagedAuthCoreError::Stale);
        }
        if make_default && desired_status == CredentialStatus::Ready {
            let _ = self.repository.set_default(
                stored.provider,
                stored.purpose,
                stored.consumer,
                &stored.credential_id,
                now,
            )?;
        }
        self.repository
            .get_credential(&stored.credential_id)?
            .ok_or(ManagedAuthCoreError::NotFound)
    }

    fn recover_one(&self, credential: &CredentialRecord) -> Result<(), ManagedAuthCoreError> {
        let now = chrono::Utc::now().timestamp();
        match self.secrets.probe(
            &credential.secret_handle,
            SecretPurpose::ManagedOAuthCredential,
        ) {
            Ok(summary)
                if summary.presence() == SecretPresence::Present
                    && summary.availability() == SecretAvailability::Ready =>
            {
                match self.readback_bundle(&credential.secret_handle) {
                    Ok(bundle) => {
                        if bundle.credential_id() != credential.credential_id
                            || bundle.provider() != credential.provider
                        {
                            return Err(ManagedAuthCoreError::InvalidData);
                        }
                        let desired = if credential.status == CredentialStatus::RequiresReauth
                            || !bundle_matches_credential(&bundle, credential)
                            || fence::require(&self.secrets, credential, GrantState::Active)
                                .is_err()
                        {
                            CredentialStatus::RequiresReauth
                        } else {
                            CredentialStatus::Ready
                        };
                        let _ = self.repository.mark_ready(
                            &credential.credential_id,
                            credential.generation,
                            credential.secret_handle.version(),
                            desired,
                            now,
                        )?;
                    }
                    Err(_) => {
                        // Native item exists but cannot be decoded. Keep the
                        // SecretRef; do not delete it.
                    }
                }
            }
            Ok(summary) if summary.presence() == SecretPresence::Missing => {
                self.repository.set_status(
                    &credential.credential_id,
                    CredentialStatus::SecretMissing,
                    now,
                )?;
            }
            Ok(_) | Err(_) => {
                self.repository.set_status(
                    &credential.credential_id,
                    CredentialStatus::MigrationBlocked,
                    now,
                )?;
                self.set_fail_closed(true, true);
            }
        }
        Ok(())
    }

    pub(super) fn readback_bundle(
        &self,
        handle: &SecretHandle,
    ) -> Result<ManagedAuthSecretBundle, ManagedAuthCoreError> {
        self.secrets
            .with_material(
                handle,
                SecretPurpose::ManagedOAuthCredential,
                DecodeSecret::new(ManagedAuthSecretBundle::decode),
            )?
            .map_err(|_| ManagedAuthCoreError::InvalidData)
    }

    fn publish_rotation_cas(
        &self,
        credential_id: &str,
        expected_generation: u64,
        expected_owner: RefreshOwner,
        bundle: ManagedAuthSecretBundle,
        admitted: GrantState,
    ) -> Result<bool, ManagedAuthCoreError> {
        let current = self
            .repository
            .get_credential(credential_id)?
            .ok_or(ManagedAuthCoreError::NotFound)?;
        if current.generation != expected_generation || current.refresh_owner != expected_owner {
            return Ok(false);
        }
        if bundle.generation() != expected_generation.saturating_add(1) {
            return Err(ManagedAuthCoreError::InvalidData);
        }
        fence::require(&self.secrets, &current, admitted)?;
        let next_handle = current.secret_handle.rotate();
        if let Some(token) = bundle.refresh_token() {
            let previous = self.readback_bundle(&current.secret_handle)?;
            if previous.refresh_token() != Some(token) {
                fence::claim_rotation(&self.secrets, token, next_handle.version())?;
            }
        }
        let next_generation = bundle.generation();
        let access_expires_at = bundle.expires_at();
        let mut next = current.clone();
        next.generation = next_generation;
        next.secret_handle = next_handle;
        if !bundle_matches_credential(&bundle, &next) {
            return Err(ManagedAuthCoreError::InvalidData);
        }
        let encoded = bundle.encode()?;
        fence::begin_rotation(&self.secrets, &current, &next)?;
        self.secrets
            .replace_grant(&current.secret_handle, &next.secret_handle, encoded)?;
        if !bundle_matches_credential(&self.readback_bundle(&next.secret_handle)?, &next) {
            return Err(ManagedAuthCoreError::InvalidData);
        }
        let publication = self.repository.update_secret_cas(
            credential_id,
            expected_generation,
            expected_owner,
            next_generation,
            next.secret_handle.version(),
            access_expires_at,
            CredentialStatus::Ready,
            chrono::Utc::now().timestamp(),
            None,
        );
        // A failed acknowledgement does not establish whether SQLite committed.
        let observed = self
            .repository
            .get_credential(credential_id)?
            .ok_or(ManagedAuthCoreError::Stale)?;
        self.finish_login_replacement(&observed, None)?;
        if fence::binding(&observed) != fence::binding(&next)
            || observed.status != CredentialStatus::Ready
        {
            publication?;
            return Ok(false);
        }
        fence::require(&self.secrets, &observed, GrantState::Active)?;
        Ok(true)
    }

    fn finish_login_replacement(
        &self,
        c: &CredentialRecord,
        not_published: Option<GrantState>,
    ) -> Result<(), ManagedAuthCoreError> {
        fence::reconcile_replacement(&self.secrets, c, not_published, || {
            if bundle_matches_credential(&self.readback_bundle(&c.secret_handle)?, c) {
                Ok(())
            } else {
                Err(ManagedAuthCoreError::SecretMissing)
            }
        })
    }

    fn replace_fresh_fyagent_grant_locked(
        &self,
        current: CredentialRecord,
        input: LegacyCredentialInput,
    ) -> Result<CredentialRecord, ManagedAuthCoreError> {
        if (current.refresh_owner != RefreshOwner::Fyagent
            && !self.detached_opencode(&current)
            && !self.detached_codex(&current))
            || input.refresh_owner != RefreshOwner::Fyagent
            || current.provider != input.provider
            || current.purpose != input.purpose
            || current.consumer != input.consumer
            || current.identity_id
                != stable_identity_id(
                    input.provider,
                    &input.provider_subject,
                    &input.provider_tenant,
                )
        {
            return Err(ManagedAuthCoreError::Conflict);
        }
        let next_generation = current
            .generation
            .checked_add(1)
            .ok_or(ManagedAuthCoreError::InvalidData)?;
        let authenticated_at = input
            .authenticated_at
            .max(current.authenticated_at.saturating_add(1));
        let bundle = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
            credential_id: current.credential_id.clone(),
            provider: current.provider,
            generation: next_generation,
            access_token: input.access_token.map(|value| value.to_string()),
            refresh_token: input.refresh_token.map(|value| value.to_string()),
            id_token: input.id_token.map(|value| value.to_string()),
            token_type: None,
            granted_scopes: Vec::new(),
            issued_at: Some(authenticated_at),
            expires_at: input.access_expires_at,
        })?;
        if input.purpose == CredentialPurpose::CodexNative {
            bundle.require_lossless_encoding()?;
        }
        let _authority = self.authority_lock()?;
        let latest = self
            .repository
            .get_credential(&current.credential_id)?
            .ok_or(ManagedAuthCoreError::NotFound)?;
        if fence::binding(&latest) != fence::binding(&current) || latest.status != current.status {
            return Err(ManagedAuthCoreError::Stale);
        }
        if latest.refresh_owner != RefreshOwner::Fyagent
            && !self.detached_opencode(&latest)
            && !self.detached_codex(&latest)
        {
            return Err(ManagedAuthCoreError::Conflict);
        }
        self.finish_login_replacement(&latest, None)?;
        let next = self.secrets.reserve();
        if current.provider != ManagedAuthProvider::GithubCopilot {
            if let Some(token) = bundle.refresh_token() {
                fence::claim_rotation(&self.secrets, token, next.version())?;
            }
        }
        let access_expires_at = bundle.expires_at();
        let encoded = bundle.encode()?;
        let mut successor = current.clone();
        successor.generation = next_generation;
        successor.secret_handle = next.clone();
        successor.authenticated_at = authenticated_at;
        successor.access_expires_at = access_expires_at;
        successor.refresh_owner = RefreshOwner::Fyagent;
        // Invalidate the previous grant *before* publishing the successor.
        // On a lost acknowledgement, the durable OS intent and a fresh DB
        // read decide which slot can safely be retired.
        let previous = fence::begin_replacement(&self.secrets, &current, &successor)?;
        // Reserve both handles durably before the first write. An ambiguous
        // write must leave enough information to find the new slot at startup.
        let staged = self
            .secrets
            .create_grant(&next, encoded)
            .map_err(ManagedAuthCoreError::from)
            .and_then(|_| self.readback_bundle(&next))
            .and_then(|value| {
                if bundle_matches_credential(&value, &successor) {
                    Ok(())
                } else {
                    Err(ManagedAuthCoreError::SecretMissing)
                }
            });
        if let Err(error) = staged {
            self.finish_login_replacement(&current, Some(previous))?;
            return Err(error);
        }
        let published =
            self.repository
                .publish_login(&current, &next, authenticated_at, access_expires_at);
        let committed = self
            .repository
            .get_credential(&current.credential_id)?
            .ok_or(ManagedAuthCoreError::Stale)?;
        if fence::binding(&committed) != fence::binding(&successor) {
            let unchanged = fence::binding(&committed) == fence::binding(&current)
                && committed.status == current.status;
            if unchanged && !matches!(published, Ok(true)) {
                self.finish_login_replacement(&committed, Some(previous))?;
            }
            published?;
            return Err(ManagedAuthCoreError::Stale);
        }
        if committed.status != CredentialStatus::Ready {
            return Err(ManagedAuthCoreError::Stale);
        }
        self.finish_login_replacement(&committed, None)?;
        if input.make_default && input.desired_status == CredentialStatus::Ready {
            let _ = self.repository.set_default(
                current.provider,
                current.purpose,
                current.consumer,
                &current.credential_id,
                chrono::Utc::now().timestamp(),
            )?;
        }
        Ok(committed)
    }

    pub(crate) async fn resolve_credential_access(
        &self,
        credential: CredentialRecord,
    ) -> Result<AccessMaterial, ManagedAuthCoreError> {
        self.resolve_credential_access_with(credential, None, refresh_proxy_grant)
            .await
    }

    pub(crate) async fn refresh_rejected_access(
        &self,
        rejected: &AccessMaterial,
    ) -> Result<AccessMaterial, ManagedAuthCoreError> {
        self.resolve_credential_access_with(
            rejected.credential.clone(),
            Some(rejected.access_token()),
            refresh_proxy_grant,
        )
        .await
    }

    async fn resolve_credential_access_with<F, Fut>(
        &self,
        credential: CredentialRecord,
        rejected_access: Option<&str>,
        refresh_grant: F,
    ) -> Result<AccessMaterial, ManagedAuthCoreError>
    where
        F: FnOnce(ManagedAuthProvider, Zeroizing<String>) -> Fut + Send,
        Fut: std::future::Future<Output = Result<RefreshedGrant, ProxyRefreshFailure>> + Send,
    {
        if !matches!(
            credential.purpose,
            CredentialPurpose::ProxyUpstream | CredentialPurpose::Copilot
        ) {
            return Err(ManagedAuthCoreError::Conflict);
        }
        if credential.refresh_owner != RefreshOwner::Fyagent
            || (credential.purpose == CredentialPurpose::ProxyUpstream
                && credential.consumer != Some(ManagedAuthConsumer::FyagentProxy))
        {
            return Err(ManagedAuthCoreError::Conflict);
        }
        let identity = self
            .repository
            .list_all_credentials()?
            .into_iter()
            .find(|row| row.credential.credential_id == credential.credential_id)
            .map(|row| row.identity)
            .ok_or(ManagedAuthCoreError::NotFound)?;
        let lock = self.refresh.lock_for(&credential.credential_id);
        let _guard = lock.lock().await;
        let current = self
            .repository
            .get_credential(&credential.credential_id)?
            .ok_or(ManagedAuthCoreError::NotFound)?;
        if !same_proxy_lineage(&credential, &current) {
            return Err(ManagedAuthCoreError::Stale);
        }
        if current.status != CredentialStatus::Ready {
            return Err(ManagedAuthCoreError::Conflict);
        }
        let bundle = self.admitted_bundle(&current)?;
        if !bundle_matches_credential(&bundle, &current) {
            return Err(ManagedAuthCoreError::SecretMissing);
        }
        if current.provider == ManagedAuthProvider::GithubCopilot {
            let github_token = bundle
                .access_token()
                .ok_or(ManagedAuthCoreError::SecretMissing)?;
            let domain = if identity.provider_tenant.is_empty() {
                "github.com"
            } else {
                identity.provider_tenant.as_str()
            };
            let exchanged = exchange_github_token_for_copilot(github_token, domain)
                .await
                .map_err(|_| ManagedAuthCoreError::InvalidData)?;
            return Ok(AccessMaterial {
                access_token: Zeroizing::new(exchanged.token),
                routing_subject: None,
                credential: current,
            });
        }
        if let Some(access) = bundle.access_token() {
            // A concurrent request may already have refreshed this same
            // lineage. Reuse that token, not another account or a re-login.
            // A rejected token remains unusable even when Retry-After
            // expires before its advertised lifetime. Only the exchange
            // below may move a cooled grant back into active service.
            if !access_expired(current.access_expires_at)
                && rejected_access != Some(access)
                && fence::read_state(&self.secrets, &current)? == GrantState::Active
            {
                return Ok(AccessMaterial {
                    access_token: Zeroizing::new(access.to_string()),
                    routing_subject: Some(identity.provider_subject.clone()),
                    credential: current,
                });
            }
        }
        let Some(refresh_token) = bundle.refresh_token() else {
            self.repository.set_status(
                &current.credential_id,
                CredentialStatus::RequiresReauth,
                chrono::Utc::now().timestamp(),
            )?;
            return Err(ManagedAuthCoreError::Conflict);
        };
        let refresh_token = Zeroizing::new(refresh_token.to_string());
        let exchange = GrantState::Exchanging(uuid::Uuid::new_v4());
        let previous_attempts = {
            let _authority = self.authority_lock()?;
            let state = fence::read_state(&self.secrets, &current)?;
            let attempts = match state {
                GrantState::Active => 0,
                GrantState::Cooling {
                    retry_at, attempts, ..
                } if chrono::Utc::now().timestamp() >= retry_at => attempts,
                _ => return Err(ManagedAuthCoreError::Conflict),
            };
            self.preflight_exchange()?;
            self.publish_grant_state(&current, state, exchange)?;
            attempts
        };
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            refresh_grant(current.provider, refresh_token.clone()),
        )
        .await
        .unwrap_or(Err(ProxyRefreshFailure::Unknown));
        let _authority = self.authority_lock()?;
        let latest = self
            .repository
            .get_credential(&current.credential_id)?
            .ok_or(ManagedAuthCoreError::NotFound)?;
        // Check before processing either success or terminal failure: neither
        // may overwrite/revoke a session changed while HTTP was in flight.
        if !same_proxy_lineage(&current, &latest)
            || latest.generation != current.generation
            || latest.status != CredentialStatus::Ready
        {
            return Err(ManagedAuthCoreError::Stale);
        }
        fence::require(&self.secrets, &current, exchange)?;
        let mut refreshed = match result {
            Ok(grant) => grant,
            Err(ProxyRefreshFailure::Terminal) => {
                self.publish_grant_state(&current, exchange, GrantState::Suspended)?;
                self.repository.set_status(
                    &current.credential_id,
                    CredentialStatus::RequiresReauth,
                    chrono::Utc::now().timestamp(),
                )?;
                return Err(ManagedAuthCoreError::Conflict);
            }
            Err(ProxyRefreshFailure::Retriable) => {
                let attempts = previous_attempts.saturating_add(1).min(8);
                let jitter = (uuid::Uuid::new_v4().as_u128() % 4) as i64;
                let retry_at = chrono::Utc::now()
                    .timestamp()
                    .saturating_add((1i64 << attempts) + jitter);
                self.publish_grant_state(
                    &current,
                    exchange,
                    GrantState::Cooling {
                        retry_at,
                        attempts,
                        server: false,
                    },
                )?;
                return Err(ManagedAuthCoreError::Io);
            }
            Err(ProxyRefreshFailure::RateLimited(retry_at)) => {
                self.publish_grant_state(
                    &current,
                    exchange,
                    GrantState::Cooling {
                        retry_at,
                        attempts: 0,
                        server: true,
                    },
                )?;
                return Err(ManagedAuthCoreError::Io);
            }
            Err(ProxyRefreshFailure::Unknown) => return Err(ManagedAuthCoreError::Conflict),
        };
        if !openai::refresh_matches_identity(
            current.provider,
            &identity.provider_subject,
            &identity.provider_tenant,
            &refreshed.access_token,
            refreshed.id_token.as_deref(),
        ) {
            self.publish_grant_state(&current, exchange, GrantState::Suspended)?;
            self.repository.set_status(
                &current.credential_id,
                CredentialStatus::RequiresReauth,
                chrono::Utc::now().timestamp(),
            )?;
            return Err(ManagedAuthCoreError::Conflict);
        }
        let next_generation = current
            .generation
            .checked_add(1)
            .ok_or(ManagedAuthCoreError::InvalidData)?;
        let next_refresh = refreshed
            .refresh_token
            .clone()
            .unwrap_or_else(|| refresh_token.to_string());
        let expires_at = exchange_expiry(chrono::Utc::now().timestamp(), refreshed.expires_in);
        let next_bundle = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
            credential_id: current.credential_id.clone(),
            provider: current.provider,
            generation: next_generation,
            access_token: Some(refreshed.access_token.clone()),
            refresh_token: Some(next_refresh),
            id_token: refreshed.id_token.clone(),
            token_type: Some("Bearer".to_string()),
            granted_scopes: Vec::new(),
            issued_at: Some(chrono::Utc::now().timestamp()),
            expires_at,
        })?;
        if !self.publish_rotation_cas(
            &current.credential_id,
            current.generation,
            RefreshOwner::Fyagent,
            next_bundle,
            exchange,
        )? {
            return Err(ManagedAuthCoreError::Stale);
        }
        let committed = self
            .repository
            .get_credential(&current.credential_id)?
            .ok_or(ManagedAuthCoreError::NotFound)?;
        if !same_proxy_lineage(&current, &committed)
            || committed.generation != next_generation
            || committed.status != CredentialStatus::Ready
        {
            return Err(ManagedAuthCoreError::Stale);
        }
        let readback = self.admitted_bundle(&committed)?;
        if readback.credential_id() != committed.credential_id
            || readback.provider() != committed.provider
            || readback.generation() != committed.generation
        {
            return Err(ManagedAuthCoreError::SecretMissing);
        }
        Ok(AccessMaterial {
            access_token: Zeroizing::new(std::mem::take(&mut refreshed.access_token)),
            routing_subject: Some(identity.provider_subject),
            credential: committed,
        })
    }

    fn finalize_prepared_sources(&self) -> Result<(), ManagedAuthCoreError> {
        let mut blocked = false;
        for source in [CODEX_MIGRATION_ID, XAI_MIGRATION_ID, COPILOT_MIGRATION_ID] {
            if let Some(record) = self.repository.get_migration(source)? {
                if record.status == MigrationStatus::Prepared
                    || (record.status == MigrationStatus::Completed
                        && self.config_dir.join(source_filename(source)).exists())
                {
                    match migration::finalize_legacy_store(self, &self.config_dir, source) {
                        Ok(()) => {}
                        Err(
                            ManagedAuthCoreError::SecretUnavailable
                            | ManagedAuthCoreError::SecretMissing,
                        ) => {
                            return Err(ManagedAuthCoreError::SecretUnavailable);
                        }
                        Err(_) => blocked = true,
                    }
                }
            }
        }
        if blocked {
            Err(ManagedAuthCoreError::MigrationBlocked)
        } else {
            Ok(())
        }
    }

    pub(crate) fn upsert_proxy_connections(&self) -> Result<(), ManagedAuthCoreError> {
        let rows = self.repository.list_all_credentials()?;
        for connection in Self::projected_proxy_connections(&rows) {
            self.repository.upsert_connection(&connection)?;
        }
        self.repository.prune_subscription_proxy_connections()?;
        Ok(())
    }

    /// One pure projection serves management reconciliation and read-only
    /// Health observations, including every independently selectable account.
    fn projected_proxy_connections(rows: &[CredentialWithIdentity]) -> Vec<ConnectionRecord> {
        let now = chrono::Utc::now().timestamp();
        let mut projected = Vec::new();
        for provider in [
            ManagedAuthProvider::Openai,
            ManagedAuthProvider::Xai,
            ManagedAuthProvider::GithubCopilot,
        ] {
            let (purpose, consumer) = purpose_for_provider(provider);
            let copilot = provider == ManagedAuthProvider::GithubCopilot;
            for row in rows.iter().filter(|row| {
                row.credential.provider == provider
                    && row.credential.purpose == purpose
                    && row.credential.consumer == consumer
                    && (!copilot || row.is_default)
            }) {
                // Copilot keeps its independent default-account projection.
                if copilot && row.credential.status != CredentialStatus::Ready {
                    continue;
                }
                let status = if copilot {
                    ConnectionStatus::Connected
                } else if row.credential.status == CredentialStatus::RequiresReauth {
                    ConnectionStatus::RequiresReauth
                } else if row.credential.status == CredentialStatus::Ready
                    && row.credential.refresh_owner == RefreshOwner::Fyagent
                {
                    ConnectionStatus::Checking
                } else {
                    ConnectionStatus::Unavailable
                };
                // Each independently selectable lineage needs a stable slot.
                // The private slot is hashed into the existing public connection
                // ID; it is not a lifecycle target or a renderer credential ID.
                let provider_slot = if copilot {
                    provider.as_str().to_string()
                } else {
                    format!("{}:{}", provider.as_str(), row.credential.credential_id)
                };
                let connection_id =
                    stable_connection_id(ManagedAuthConsumer::FyagentProxy, "", &provider_slot);
                projected.push(ConnectionRecord {
                    connection_id: connection_id.clone(),
                    consumer: ManagedAuthConsumer::FyagentProxy,
                    target_id: String::new(),
                    provider_slot,
                    credential_id: Some(row.credential.credential_id.clone()),
                    desired_revision: stable_revision(&[
                        &connection_id,
                        &row.credential.credential_id,
                        status.as_str(),
                    ]),
                    observed_revision: copilot.then(|| stable_revision(&[&connection_id, "proxy"])),
                    status,
                    request_mode: if copilot {
                        ManagedAuthRequestMode::OfficialSubscription
                    } else {
                        ManagedAuthRequestMode::Unknown
                    },
                    request_provider_label: Some(provider.as_str().to_string()),
                    official_session_preserved: copilot.then_some(true),
                    pending_restart: false,
                    created_at: now,
                    updated_at: now,
                });
            }
        }
        projected
    }

    fn overview_inner(&self) -> Result<ManagedAuthOverview, ManagedAuthCoreError> {
        self.overview_inner_with_proxy_observer(|auth_kind, account, is_default| {
            self.with_app_state(|state| {
                state
                    .proxy_service
                    .observe_managed_account_route(auth_kind, account, is_default)
            })
            .flatten()
        })
    }

    fn overview_inner_with_proxy_observer(
        &self,
        observe_proxy: impl FnMut(&str, &str, bool) -> Option<bool>,
    ) -> Result<ManagedAuthOverview, ManagedAuthCoreError> {
        // Reconcile missing/changed defaults as well as ready accounts. A
        // persisted login row is never evidence of a running local route.
        self.upsert_proxy_connections()?;
        self.observe_overview_inner_with_proxy_observer(observe_proxy)
    }

    fn observe_overview_inner_with_proxy_observer(
        &self,
        mut observe_proxy: impl FnMut(&str, &str, bool) -> Option<bool>,
    ) -> Result<ManagedAuthOverview, ManagedAuthCoreError> {
        let fail = self.fail_closed_snapshot();
        let rows = self.repository.list_all_credentials()?;
        self.quota.retain_current(&rows);
        let mut connections = self.repository.list_connections()?;
        // Hide superseded/orphaned subscription slots without a persisted
        // mutation during projection. Management prunes them in its DAO.
        connections.retain(|record| {
            record.consumer != ManagedAuthConsumer::FyagentProxy
                || !record.target_id.is_empty()
                || !(record.provider_slot == "openai"
                    || record.provider_slot.starts_with("openai:mcred1:")
                    || record.provider_slot == "xai"
                    || record.provider_slot.starts_with("xai:mcred1:"))
        });
        for projected in Self::projected_proxy_connections(&rows) {
            connections.retain(|record| record.connection_id != projected.connection_id);
            connections.push(projected);
        }
        let advisories: HashMap<_, _> = rows
            .iter()
            .filter_map(|row| {
                self.refresh_advisory(&row.credential)
                    .map(|reason| (row.credential.credential_id.as_str(), reason))
            })
            .collect();
        let mut accounts = Vec::new();
        let mut seen = Vec::new();
        for row in &rows {
            if seen.contains(&row.identity.identity_id) {
                continue;
            }
            seen.push(row.identity.identity_id.clone());
            let mut account = account_summary(row, &rows, &connections, &fail);
            for sibling in rows
                .iter()
                .filter(|other| other.identity.identity_id == row.identity.identity_id)
            {
                if self.detached_codex(&sibling.credential)
                    && !account
                        .reauth_consumers
                        .contains(&ManagedAuthConsumer::Codex)
                {
                    account.reauth_consumers.push(ManagedAuthConsumer::Codex);
                }
                if self.detached_opencode(&sibling.credential)
                    && !account
                        .reauth_consumers
                        .contains(&ManagedAuthConsumer::Opencode)
                {
                    account.reauth_consumers.push(ManagedAuthConsumer::Opencode);
                }
                let Some(&reason) = advisories.get(sibling.credential.credential_id.as_str())
                else {
                    continue;
                };
                if super::proxy_credential_ready(&sibling.credential) {
                    account.proxy_ready = Some(false);
                }
                if !account.reason_codes.contains(&reason) {
                    account.reason_codes.push(reason);
                }
                if !matches!(
                    reason,
                    ManagedAuthReasonCode::RefreshPaused
                        | ManagedAuthReasonCode::RefreshRateLimited
                ) && matches!(
                    account.health,
                    ManagedAuthHealth::Ready | ManagedAuthHealth::Checking
                ) {
                    account.health = match reason {
                        ManagedAuthReasonCode::SecretUnavailable => ManagedAuthHealth::Unavailable,
                        ManagedAuthReasonCode::OperationConflict => ManagedAuthHealth::Checking,
                        _ => ManagedAuthHealth::RequiresReauth,
                    };
                    account
                        .allowed_actions
                        .retain(|action| !matches!(action, ManagedAuthAccountAction::SetDefault));
                }
            }
            let can_reauthenticate = matches!(
                row.identity.provider,
                ManagedAuthProvider::Openai | ManagedAuthProvider::Xai
            ) && !account.reauth_consumers.is_empty();
            if !can_reauthenticate {
                account
                    .allowed_actions
                    .retain(|action| !matches!(action, ManagedAuthAccountAction::Reauthenticate));
            }
            self.quota.project(&mut account, &rows);
            accounts.push(account);
        }
        let mut reason_codes = Vec::new();
        if fail.migration_blocked {
            reason_codes.push(ManagedAuthReasonCode::MigrationBlocked);
        }
        if fail.secret_unavailable {
            reason_codes.push(ManagedAuthReasonCode::SecretUnavailable);
        }
        let mut connection_summaries = merge_consumer_connections(
            &self.codex_home(),
            &self.opencode_auth_path(),
            &rows,
            &self.observed_connections(&connections),
        );
        for connection in &mut connection_summaries {
            if connection.consumer != ManagedAuthConsumer::FyagentProxy {
                continue;
            }
            let selected = connections
                .iter()
                .find(|record| record.connection_id == connection.connection_id)
                .and_then(|record| record.credential_id.as_deref())
                .and_then(|credential_id| {
                    rows.iter().find(|row| {
                        row.credential.credential_id == credential_id
                            && row.credential.consumer == Some(ManagedAuthConsumer::FyagentProxy)
                    })
                });
            let Some(row) = selected else {
                continue;
            };
            if row.credential.status != CredentialStatus::Ready
                || row.credential.refresh_owner != RefreshOwner::Fyagent
            {
                continue;
            }
            if let Some(&reason) = advisories.get(row.credential.credential_id.as_str()) {
                connection.auth_status = match reason {
                    ManagedAuthReasonCode::RefreshOutcomeUnknown
                    | ManagedAuthReasonCode::RequiresReauth => {
                        ManagedAuthConnectionState::RequiresReauth
                    }
                    ManagedAuthReasonCode::SecretUnavailable => {
                        ManagedAuthConnectionState::Unavailable
                    }
                    _ => ManagedAuthConnectionState::Checking,
                };
                connection.reason_codes = vec![reason];
                if reason == ManagedAuthReasonCode::RefreshPaused {
                    if let Ok(state @ GrantState::Cooling { server: false, .. }) =
                        fence::read_state(&self.secrets, &row.credential)
                    {
                        connection.revision = authority::pause_revision(row, state);
                        connection.allowed_actions = vec![ManagedAuthConnectionAction::Refresh];
                    }
                }
                continue;
            }
            let auth_kind = match row.credential.provider {
                ManagedAuthProvider::Openai => "codex_oauth",
                ManagedAuthProvider::Xai => "xai_oauth",
                // Preserve Copilot's independent exchange path; its account
                // readiness is not local listener evidence either.
                ManagedAuthProvider::GithubCopilot => continue,
            };
            let observed =
                observe_proxy(auth_kind, &row.credential.legacy_account_id, row.is_default);
            apply_proxy_route_observation(connection, observed);
        }
        for account in &mut accounts {
            account.connected_consumer_count =
                wire_connected_consumer_count(&account.account_id, &connection_summaries);
        }
        Ok(ManagedAuthOverview {
            contract_version: MANAGED_AUTH_CONTRACT_VERSION,
            checked_at: now_timestamp(),
            providers: vec![
                provider_summary(ManagedAuthProvider::Openai, &fail, &connection_summaries),
                provider_summary(ManagedAuthProvider::Xai, &fail, &connection_summaries),
                provider_summary(
                    ManagedAuthProvider::GithubCopilot,
                    &fail,
                    &connection_summaries,
                ),
            ],
            accounts,
            connections: connection_summaries,
            active_sessions: self.login_sessions.active_snapshots(),
            reason_codes,
        })
    }

    pub(crate) fn credentials_for_account(
        &self,
        account_id: &str,
    ) -> Result<Vec<CredentialWithIdentity>, ManagedAuthCoreError> {
        let rows = self
            .repository
            .list_all_credentials()?
            .into_iter()
            .filter(|row| row.identity.identity_id == account_id)
            .collect::<Vec<_>>();
        if rows.is_empty() {
            Err(ManagedAuthCoreError::NotFound)
        } else {
            Ok(rows)
        }
    }

    pub(crate) fn mutation_result(
        &self,
        outcome: ManagedAuthMutationOutcome,
        reason_code: Option<ManagedAuthReasonCode>,
    ) -> ManagedAuthMutationResult {
        self.mutation_result_with(outcome, reason_code, Vec::new())
    }

    fn mutation_result_with(
        &self,
        outcome: ManagedAuthMutationOutcome,
        reason_code: Option<ManagedAuthReasonCode>,
        pending_restart_consumers: Vec<ManagedAuthConsumer>,
    ) -> ManagedAuthMutationResult {
        ManagedAuthMutationResult {
            removal: None,
            contract_version: MANAGED_AUTH_CONTRACT_VERSION,
            operation_id: uuid::Uuid::new_v4().to_string(),
            outcome,
            overview: self.overview(),
            pending_restart_consumers,
            reason_code,
        }
    }

    pub(crate) fn codex_home(&self) -> PathBuf {
        #[cfg(test)]
        {
            self.config_dir.join("codex-home")
        }
        #[cfg(not(test))]
        {
            crate::codex_config::get_codex_config_dir()
        }
    }

    pub(super) fn opencode_auth_path(&self) -> PathBuf {
        #[cfg(test)]
        {
            self.config_dir.join("opencode-data").join("auth.json")
        }
        #[cfg(not(test))]
        {
            opencode::default_auth_json_path()
        }
    }

    fn opencode_disconnect(
        &self,
        provider: ManagedAuthProvider,
        expected_revision: &str,
    ) -> Result<ManagedAuthMutationResult, ManagedAuthErrorDto> {
        let authority = self
            .authority_lock()
            .map_err(ManagedAuthErrorDto::from_core)?;
        self.settle_slot(provider, true)
            .map_err(ManagedAuthErrorDto::from_core)?;
        let owned = self
            .owned_slot(provider)
            .map_err(ManagedAuthErrorDto::from_core)?
            .ok_or_else(|| ManagedAuthErrorDto::from_core(ManagedAuthCoreError::Conflict))?;
        let path = self.opencode_auth_path();
        let live = opencode::observe_auth_store(&path);
        if live.revision != expected_revision
            || live.slot_fingerprint(provider) != Some(owned.fingerprint.as_str())
        {
            return Err(ManagedAuthErrorDto::from_core(ManagedAuthCoreError::Stale));
        }
        self.stage_slot(
            provider,
            fence::SlotChange::Disconnect(uuid::Uuid::new_v4()),
        )
        .map_err(ManagedAuthErrorDto::from_core)?;
        let result =
            opencode::remove_projection(&path, provider, expected_revision, &owned.fingerprint);
        self.complete_opencode_operation(provider, authority, result)
    }

    fn complete_opencode_operation(
        &self,
        provider: ManagedAuthProvider,
        authority: std::fs::File,
        result: Result<opencode::AuthJsonWriteReceipt, opencode::OpencodeAuthError>,
    ) -> Result<ManagedAuthMutationResult, ManagedAuthErrorDto> {
        let pending = result.as_ref().map_or(true, |r| r.pending_restart);
        let settled = self.settle_slot(provider, pending);
        drop(authority);
        if let Err(error) = settled {
            return Err(match result {
                Err(write_error) => map_opencode_error(write_error),
                Ok(_) => ManagedAuthErrorDto::from_core(error),
            });
        }
        Ok(self.opencode_write_result(pending))
    }

    fn opencode_connect(
        &self,
        provider: ManagedAuthProvider,
        request: &ManagedAuthConnectionActionRequest,
        target_revision: Option<&str>,
    ) -> Result<ManagedAuthMutationResult, ManagedAuthErrorDto> {
        let account_id = request
            .account_id
            .as_deref()
            .ok_or_else(ManagedAuthErrorDto::invalid_request)?;
        let authority = self
            .authority_lock()
            .map_err(ManagedAuthErrorDto::from_core)?;
        self.settle_slot(provider, true)
            .map_err(ManagedAuthErrorDto::from_core)?;
        let rows = self
            .credentials_for_account(account_id)
            .map_err(ManagedAuthErrorDto::from_core)?;
        let independent = rows.iter().find(|row| {
            row.credential.provider == provider
                && row.credential.purpose == CredentialPurpose::OpencodeProvider
                && row.credential.status == CredentialStatus::Ready
        });
        let Some(selected) = independent else {
            let copied_lineage = rows.iter().any(|row| {
                row.credential.provider == provider
                    && matches!(
                        row.credential.purpose,
                        CredentialPurpose::ProxyUpstream
                            | CredentialPurpose::CodexNative
                            | CredentialPurpose::GrokNative
                            | CredentialPurpose::Copilot
                    )
            });
            return Err(ManagedAuthErrorDto::with_reason(if copied_lineage {
                ManagedAuthReasonCode::ProviderNotSupported
            } else {
                ManagedAuthReasonCode::NativeProjectionUnavailable
            }));
        };
        if target_revision != Some(account_revision(selected).as_str()) {
            return Err(ManagedAuthErrorDto::with_reason(
                ManagedAuthReasonCode::TargetChanged,
            ));
        }
        // Never mirror a second time from our pre-handoff cache. OpenCode
        // may already have rotated it. Reconnecting needs a fresh login.
        if selected.credential.refresh_owner != RefreshOwner::Fyagent {
            return Err(ManagedAuthErrorDto::with_reason(
                ManagedAuthReasonCode::RequiresReauth,
            ));
        }
        let bundle = self
            .admitted_bundle(&selected.credential)
            .map_err(ManagedAuthErrorDto::from_core)?;
        let entry = projection_from_bundle(provider, &bundle).ok_or_else(|| {
            ManagedAuthErrorDto::with_reason(ManagedAuthReasonCode::NativeProjectionUnavailable)
        })?;
        let path = self.opencode_auth_path();
        let owned = self
            .owned_slot(provider)
            .map_err(ManagedAuthErrorDto::from_core)?;
        let plan = opencode::prepare_projection(
            &path,
            provider,
            &entry,
            &request.expected_revision,
            owned.as_ref().map(|slot| slot.fingerprint.as_str()),
        )
        .map_err(map_opencode_error)?;
        self.connect_slot(&selected.credential, plan.fingerprint.clone())
            .map_err(ManagedAuthErrorDto::from_core)?;
        self.complete_opencode_operation(provider, authority, plan.publish())
    }

    fn opencode_write_result(&self, pending_restart: bool) -> ManagedAuthMutationResult {
        if pending_restart {
            self.mutation_result_with(
                ManagedAuthMutationOutcome::Completed,
                Some(ManagedAuthReasonCode::PendingRestart),
                vec![ManagedAuthConsumer::Opencode],
            )
        } else {
            self.mutation_result(ManagedAuthMutationOutcome::Completed, None)
        }
    }

    fn opencode_ack_restart(
        &self,
        provider: ManagedAuthProvider,
        expected_revision: &str,
    ) -> Result<ManagedAuthMutationResult, ManagedAuthErrorDto> {
        let authority = self
            .authority_lock()
            .map_err(ManagedAuthErrorDto::from_core)?;
        self.settle_slot(provider, true)
            .map_err(ManagedAuthErrorDto::from_core)?;
        let observed = opencode::observe_auth_store(&self.opencode_auth_path());
        if observed.readable
            && observed.revision == expected_revision
            && observed.slot_empty(provider)
        {
            self.acknowledge_empty_slot(provider)
                .map_err(ManagedAuthErrorDto::from_core)?;
            drop(authority);
            return Ok(self.mutation_result(ManagedAuthMutationOutcome::Completed, None));
        }
        let owned = self
            .owned_slot(provider)
            .map_err(ManagedAuthErrorDto::from_core)?
            .ok_or_else(|| ManagedAuthErrorDto::from_core(ManagedAuthCoreError::Conflict))?;
        if observed.revision != expected_revision
            || observed.slot_fingerprint(provider) != Some(owned.fingerprint.as_str())
        {
            return Err(ManagedAuthErrorDto::from_core(ManagedAuthCoreError::Stale));
        }
        self.upsert_opencode_connection(
            provider,
            Some(owned.credential),
            &owned.receipt.to_string(),
            false,
        )
        .map_err(ManagedAuthErrorDto::from_core)?;
        drop(authority);
        Ok(self.mutation_result(ManagedAuthMutationOutcome::Completed, None))
    }

    fn upsert_opencode_connection(
        &self,
        provider: ManagedAuthProvider,
        credential_id: Option<String>,
        revision: &str,
        pending_restart: bool,
    ) -> Result<(), ManagedAuthCoreError> {
        let now = chrono::Utc::now().timestamp();
        let connection_id = opencode::slot_connection_id(provider);
        let status = if pending_restart {
            ConnectionStatus::PendingRestart
        } else if credential_id.is_some() {
            ConnectionStatus::Connected
        } else {
            ConnectionStatus::Disconnected
        };
        self.repository.upsert_connection(&ConnectionRecord {
            connection_id: connection_id.clone(),
            consumer: ManagedAuthConsumer::Opencode,
            target_id: String::new(),
            provider_slot: provider.as_str().to_string(),
            credential_id,
            desired_revision: revision.to_string(),
            observed_revision: Some(revision.to_string()),
            status,
            request_mode: ManagedAuthRequestMode::ProviderConnections,
            request_provider_label: Some(provider.as_str().to_string()),
            official_session_preserved: Some(true),
            pending_restart,
            created_at: now,
            updated_at: now,
        })
    }

    fn secret_backend_ready(&self) -> bool {
        let probe = SecretHandle::new(SecretRef::generate(), SecretVersion::generate());
        match self
            .secrets
            .probe(&probe, SecretPurpose::ManagedOAuthCredential)
        {
            Ok(summary) => {
                matches!(
                    summary.availability(),
                    SecretAvailability::Missing | SecretAvailability::Ready
                ) && summary.presence() != SecretPresence::Unknown
            }
            Err(_) => false,
        }
    }

    fn set_fail_closed(&self, secret_unavailable: bool, migration_blocked: bool) {
        let mut state = self
            .fail_closed
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.secret_unavailable |= secret_unavailable;
        state.migration_blocked |= migration_blocked;
    }

    pub(crate) fn fail_closed_snapshot(&self) -> FailClosedState {
        let state = self
            .fail_closed
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        FailClosedState {
            secret_unavailable: state.secret_unavailable,
            migration_blocked: state.migration_blocked,
        }
    }
}

fn purpose_for_provider(
    provider: ManagedAuthProvider,
) -> (CredentialPurpose, Option<ManagedAuthConsumer>) {
    match provider {
        ManagedAuthProvider::GithubCopilot => (
            CredentialPurpose::Copilot,
            Some(ManagedAuthConsumer::FyagentProxy),
        ),
        _ => (
            CredentialPurpose::ProxyUpstream,
            Some(ManagedAuthConsumer::FyagentProxy),
        ),
    }
}

fn source_filename(migration_id: &str) -> &'static str {
    match migration_id {
        CODEX_MIGRATION_ID => "codex_oauth_auth.json",
        XAI_MIGRATION_ID => "xai_oauth_auth.json",
        COPILOT_MIGRATION_ID => "copilot_auth.json",
        _ => "unknown.json",
    }
}

// Measure lifetime at exchange, before waiting for the human review.
pub(super) fn exchange_expiry(issued_at: i64, lifetime: Option<i64>) -> Option<i64> {
    let expires = issued_at.checked_add(lifetime?.max(0))?;
    chrono::DateTime::from_timestamp(expires, 0).map(|v| v.timestamp())
}

fn access_expired(expires_at: Option<i64>) -> bool {
    match expires_at {
        Some(expires_at) => expires_at <= chrono::Utc::now().timestamp() + 60,
        None => true,
    }
}

fn same_proxy_lineage(before: &CredentialRecord, after: &CredentialRecord) -> bool {
    before.credential_id == after.credential_id
        && before.identity_id == after.identity_id
        && before.provider == after.provider
        && before.purpose == after.purpose
        && before.consumer == after.consumer
        && before.secret_handle.secret_ref() == after.secret_handle.secret_ref()
        && before.authenticated_at == after.authenticated_at
        && after.generation >= before.generation
        && after.refresh_owner == RefreshOwner::Fyagent
}

async fn refresh_proxy_grant(
    provider: ManagedAuthProvider,
    refresh_token: Zeroizing<String>,
) -> Result<RefreshedGrant, ProxyRefreshFailure> {
    match provider {
        ManagedAuthProvider::Openai => {
            let token = openai::refresh_oauth_grant(&refresh_token)
                .await
                .map_err(|error| match error {
                    openai::OpenAiOAuthError::RefreshTokenInvalid => ProxyRefreshFailure::Terminal,
                    openai::OpenAiOAuthError::RefreshNotSent => ProxyRefreshFailure::Retriable,
                    openai::OpenAiOAuthError::RefreshRateLimited(until) => {
                        ProxyRefreshFailure::RateLimited(until)
                    }
                    _ => ProxyRefreshFailure::Unknown,
                })?;
            Ok(RefreshedGrant {
                access_token: token.access_token,
                refresh_token: token.refresh_token,
                id_token: token.id_token,
                expires_in: token.expires_in,
            })
        }
        ManagedAuthProvider::Xai => {
            use crate::proxy::providers::xai_oauth_auth::XaiOAuthError;
            let token = XaiOAuthManager::refresh_oauth_grant(&refresh_token)
                .await
                .map_err(|error| match error {
                    XaiOAuthError::RefreshTokenInvalid | XaiOAuthError::ReauthRequired(_) => {
                        ProxyRefreshFailure::Terminal
                    }
                    XaiOAuthError::RefreshNotSent => ProxyRefreshFailure::Retriable,
                    XaiOAuthError::RefreshRateLimited(until) => {
                        ProxyRefreshFailure::RateLimited(until)
                    }
                    _ => ProxyRefreshFailure::Unknown,
                })?;
            Ok(RefreshedGrant {
                access_token: token.access_token,
                refresh_token: token.refresh_token,
                id_token: token.id_token,
                expires_in: token.expires_in,
            })
        }
        ManagedAuthProvider::GithubCopilot => Err(ProxyRefreshFailure::Terminal),
    }
}

pub(super) fn account_revision(row: &CredentialWithIdentity) -> String {
    stable_revision(&[
        &row.identity.identity_id,
        &row.credential.credential_id,
        row.credential.secret_handle.version().as_str(),
        row.credential.refresh_owner.as_str(),
        row.credential.status.as_str(),
        &row.credential.generation.to_string(),
        &row.credential.updated_at.to_string(),
    ])
}

pub(super) fn account_summary_revision(rows: &[&CredentialWithIdentity]) -> String {
    match rows {
        [single] => account_revision(single),
        _ => {
            let identity_id = rows
                .first()
                .map(|row| row.identity.identity_id.as_str())
                .unwrap_or_default();
            let mut parts: Vec<String> = rows.iter().map(|row| account_revision(row)).collect();
            parts.sort_unstable();
            stable_revision(&[identity_id, &parts.join("|")])
        }
    }
}

fn account_summary(
    row: &CredentialWithIdentity,
    all: &[CredentialWithIdentity],
    connections: &[ConnectionRecord],
    fail: &FailClosedState,
) -> ManagedAuthAccountSummary {
    let siblings: Vec<&CredentialWithIdentity> = all
        .iter()
        .filter(|other| other.identity.identity_id == row.identity.identity_id)
        .collect();
    let health = account_health(&siblings, fail);
    let credential_ids: Vec<&str> = siblings
        .iter()
        .map(|item| item.credential.credential_id.as_str())
        .collect();
    let connected_consumer_count = connections
        .iter()
        .filter(|connection| {
            connection
                .credential_id
                .as_deref()
                .is_some_and(|id| credential_ids.contains(&id))
        })
        .map(|connection| connection.consumer)
        .collect::<std::collections::HashSet<_>>()
        .len();
    let mut reason_codes = Vec::new();
    if health == ManagedAuthHealth::MigrationBlocked {
        reason_codes.push(ManagedAuthReasonCode::MigrationBlocked);
    }
    if fail.secret_unavailable || health == ManagedAuthHealth::Unavailable {
        reason_codes.push(ManagedAuthReasonCode::SecretUnavailable);
    }
    if health == ManagedAuthHealth::RequiresReauth {
        reason_codes.push(ManagedAuthReasonCode::RequiresReauth);
    }
    let (default_purpose, default_consumer) = purpose_for_provider(row.identity.provider);
    let has_default_eligible_credential = !fail.secret_unavailable
        && !fail.migration_blocked
        && siblings.iter().any(|item| {
            item.credential.provider == row.identity.provider
                && item.credential.purpose == default_purpose
                && item.credential.consumer == default_consumer
                && item.credential.status == CredentialStatus::Ready
                && item.credential.refresh_owner == RefreshOwner::Fyagent
        });
    let mut allowed_actions = Vec::new();
    if health == ManagedAuthHealth::Ready {
        allowed_actions.push(ManagedAuthAccountAction::Reauthenticate);
        if has_default_eligible_credential {
            allowed_actions.push(ManagedAuthAccountAction::SetDefault);
        }
        allowed_actions.push(ManagedAuthAccountAction::Remove);
    } else {
        if health == ManagedAuthHealth::RequiresReauth {
            allowed_actions.push(ManagedAuthAccountAction::Reauthenticate);
        }
        allowed_actions.push(ManagedAuthAccountAction::Remove);
    }
    let mut reauth_consumers = Vec::new();
    for item in &siblings {
        if item.credential.refresh_owner == RefreshOwner::Fyagent {
            if let Some(
                consumer @ (ManagedAuthConsumer::FyagentProxy
                | ManagedAuthConsumer::Codex
                | ManagedAuthConsumer::Opencode),
            ) = item.credential.consumer
            {
                if !reauth_consumers.contains(&consumer) {
                    reauth_consumers.push(consumer);
                }
            }
        }
    }
    let billing_identity = super::billing_identity(&row.identity);
    let supported = matches!(
        row.identity.provider,
        ManagedAuthProvider::Openai | ManagedAuthProvider::Xai
    );
    let proxy_ready = supported.then(|| {
        let mut proxies = siblings
            .iter()
            .filter(|item| is_proxy_quota_credential(item));
        !fail.secret_unavailable
            && !fail.migration_blocked
            && proxies.next().is_some_and(|item| {
                item.credential.identity_id == row.identity.identity_id
                    && item.credential.provider == row.identity.provider
                    && super::proxy_credential_ready(&item.credential)
            })
            && proxies.next().is_none()
    });
    // Providers without a profile can return the subject as the login, or an
    // older migration's prefix placeholder. Neither is a public display name.
    let private_label = |text: &str| {
        if !supported {
            return false;
        }
        let subject = &row.identity.provider_subject;
        let prefix = subject.chars().take(12).collect::<String>();
        text == subject
            || text == format!("ChatGPT ({prefix})")
            || text == format!("xAI ({prefix})")
    };
    let login = if private_label(&row.identity.login) {
        billing_identity
            .as_ref()
            .map(|id| format!("账号 {}", id.member_tag))
            .unwrap_or_else(|| "账号待核对".into())
    } else {
        row.identity.login.clone()
    };
    ManagedAuthAccountSummary {
        billing_identity,
        proxy_ready,
        quota_revision: None,
        reauth_consumers,
        account_id: row.identity.identity_id.clone(),
        revision: account_summary_revision(&siblings),
        provider: row.identity.provider,
        login,
        display_name: row
            .identity
            .display_name
            .clone()
            .filter(|name| !private_label(name)),
        health,
        is_default: siblings.iter().any(|item| {
            item.is_default
                && item.credential.provider == row.identity.provider
                && item.credential.purpose == default_purpose
                && item.credential.consumer == default_consumer
        }),
        last_authenticated_at: Some(
            chrono::DateTime::from_timestamp(row.credential.authenticated_at, 0)
                .map(|value| value.to_rfc3339_opts(SecondsFormat::Secs, true))
                .unwrap_or_else(now_timestamp),
        ),
        connected_consumer_count,
        plan_summary: None,
        quota_summary: None,
        allowed_actions,
        reason_codes,
    }
}

const CLOSED_QUOTA_WINDOW_IDS: &[&str] = &[
    "five_hour",
    "seven_day",
    "seven_day_fable",
    "seven_day_opus",
    "seven_day_sonnet",
    "30_day",
    "weekly_limit",
    "monthly",
    "credits",
];

fn bundle_matches_credential(
    bundle: &ManagedAuthSecretBundle,
    credential: &CredentialRecord,
) -> bool {
    bundle.credential_id() == credential.credential_id
        && bundle.provider() == credential.provider
        && bundle.generation() == credential.generation
}

fn is_native_quota_session(credential: &CredentialRecord) -> bool {
    matches!(
        (
            credential.purpose,
            credential.refresh_owner,
            credential.consumer
        ),
        (
            CredentialPurpose::CodexNative,
            RefreshOwner::CodexNative | RefreshOwner::Fyagent,
            Some(ManagedAuthConsumer::Codex)
        ) | (
            CredentialPurpose::GrokNative,
            RefreshOwner::GrokNative,
            Some(ManagedAuthConsumer::Grokbuild)
        ) | (
            CredentialPurpose::OpencodeProvider,
            RefreshOwner::Opencode | RefreshOwner::Fyagent,
            Some(ManagedAuthConsumer::Opencode)
        )
    )
}

fn is_proxy_quota_credential(row: &CredentialWithIdentity) -> bool {
    matches!(
        row.credential.provider,
        ManagedAuthProvider::Openai | ManagedAuthProvider::Xai
    ) && row.credential.purpose == CredentialPurpose::ProxyUpstream
        && row.credential.consumer == Some(ManagedAuthConsumer::FyagentProxy)
}

fn map_ineligible_proxy_quota(
    account_id: &str,
    provider: ManagedAuthProvider,
    rows: &[CredentialWithIdentity],
    proxy_error: ManagedAuthCoreError,
) -> Result<ManagedAuthAccountQuota, ManagedAuthErrorDto> {
    if rows.iter().any(|row| {
        is_proxy_quota_credential(row)
            && row.credential.status == CredentialStatus::RequiresReauth
            && row.credential.refresh_owner == RefreshOwner::Fyagent
    }) {
        return Ok(closed_account_quota(
            account_id,
            provider,
            ManagedAuthQuotaStatus::RequiresReauth,
            Some(ManagedAuthReasonCode::RequiresReauth),
            Vec::new(),
        ));
    }
    Err(ManagedAuthErrorDto::from_core(proxy_error))
}

fn closed_account_quota(
    account_id: &str,
    provider: ManagedAuthProvider,
    status: ManagedAuthQuotaStatus,
    reason_code: Option<ManagedAuthReasonCode>,
    windows: Vec<ManagedAuthQuotaWindow>,
) -> ManagedAuthAccountQuota {
    ManagedAuthAccountQuota {
        contract_version: MANAGED_AUTH_CONTRACT_VERSION,
        account_id: account_id.to_string(),
        provider,
        checked_at: now_timestamp(),
        status,
        reason_code,
        windows,
        plan_summary: None,
    }
}

fn map_subscription_quota(
    account_id: &str,
    provider: ManagedAuthProvider,
    quota: Result<crate::services::subscription::SubscriptionQuota, String>,
) -> ManagedAuthAccountQuota {
    let Ok(quota) = quota else {
        return closed_account_quota(
            account_id,
            provider,
            ManagedAuthQuotaStatus::Unavailable,
            Some(ManagedAuthReasonCode::ObserverUnavailable),
            Vec::new(),
        );
    };
    if matches!(
        quota.credential_status,
        crate::services::subscription::CredentialStatus::Expired
    ) {
        return closed_account_quota(
            account_id,
            provider,
            ManagedAuthQuotaStatus::RequiresReauth,
            Some(ManagedAuthReasonCode::RequiresReauth),
            Vec::new(),
        );
    }
    if !quota.success {
        return closed_account_quota(
            account_id,
            provider,
            ManagedAuthQuotaStatus::Unavailable,
            Some(ManagedAuthReasonCode::ObserverUnavailable),
            Vec::new(),
        );
    }
    let windows = map_quota_windows(&quota.tiers);
    if windows.is_empty() {
        return closed_account_quota(
            account_id,
            provider,
            ManagedAuthQuotaStatus::Unavailable,
            Some(ManagedAuthReasonCode::ObserverUnavailable),
            Vec::new(),
        );
    }
    closed_account_quota(
        account_id,
        provider,
        ManagedAuthQuotaStatus::Available,
        None,
        windows,
    )
}

fn map_quota_windows(
    tiers: &[crate::services::subscription::QuotaTier],
) -> Vec<ManagedAuthQuotaWindow> {
    let mut windows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for tier in tiers {
        let Some(window_id) = closed_window_id(&tier.name) else {
            continue;
        };
        let Some(remaining_percent) = remaining_percent(tier.utilization) else {
            continue;
        };
        if !seen.insert(window_id.clone()) {
            continue;
        }
        windows.push(ManagedAuthQuotaWindow {
            window_id,
            remaining_percent,
            resets_at: closed_reset_timestamp(tier.resets_at.as_deref()),
        });
        if windows.len() == 8 {
            break;
        }
    }
    windows
}

fn closed_window_id(name: &str) -> Option<String> {
    if CLOSED_QUOTA_WINDOW_IDS.contains(&name) {
        return Some(name.to_string());
    }
    let (head, tail) = name.split_once('_')?;
    if !head.is_empty()
        && head.len() <= 2
        && head.bytes().all(|byte| byte.is_ascii_digit())
        && (tail == "hour" || tail == "day")
    {
        Some(name.to_string())
    } else {
        None
    }
}

fn remaining_percent(utilization: f64) -> Option<u8> {
    if !utilization.is_finite() {
        return None;
    }
    Some((100.0 - utilization).clamp(0.0, 100.0).round() as u8)
}

fn closed_reset_timestamp(value: Option<&str>) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(value?)
        .ok()
        .map(|value| {
            value
                .with_timezone(&chrono::Utc)
                .to_rfc3339_opts(SecondsFormat::Secs, true)
        })
}

fn account_health(rows: &[&CredentialWithIdentity], fail: &FailClosedState) -> ManagedAuthHealth {
    if rows
        .iter()
        .any(|row| row.credential.status == CredentialStatus::MigrationBlocked)
    {
        return ManagedAuthHealth::MigrationBlocked;
    }
    if fail.secret_unavailable
        || rows.iter().any(|row| {
            matches!(
                row.credential.status,
                CredentialStatus::SecretMissing | CredentialStatus::Revoked
            )
        })
    {
        return ManagedAuthHealth::Unavailable;
    }
    if rows
        .iter()
        .any(|row| row.credential.status == CredentialStatus::RequiresReauth)
    {
        return ManagedAuthHealth::RequiresReauth;
    }
    if rows
        .iter()
        .any(|row| row.credential.status == CredentialStatus::Provisioning)
    {
        return ManagedAuthHealth::Checking;
    }
    if rows
        .iter()
        .any(|row| row.credential.status == CredentialStatus::Ready)
    {
        return ManagedAuthHealth::Ready;
    }
    ManagedAuthHealth::Unavailable
}

fn provider_summary(
    provider: ManagedAuthProvider,
    fail: &FailClosedState,
    connections: &[super::ManagedAuthConnectionSummary],
) -> ManagedAuthProviderSummary {
    let mut reason_codes = Vec::new();
    if fail.secret_unavailable {
        reason_codes.push(ManagedAuthReasonCode::SecretUnavailable);
    }
    if fail.migration_blocked {
        reason_codes.push(ManagedAuthReasonCode::MigrationBlocked);
    }
    let mut consumers = match provider {
        ManagedAuthProvider::Openai => vec![
            ManagedAuthConsumer::Codex,
            ManagedAuthConsumer::Opencode,
            ManagedAuthConsumer::FyagentProxy,
        ],
        ManagedAuthProvider::Xai => vec![
            ManagedAuthConsumer::Opencode,
            ManagedAuthConsumer::FyagentProxy,
        ],
        ManagedAuthProvider::GithubCopilot => Vec::new(),
    };
    // A grant may be saved independently, but the purpose picker must not
    // promise a consumer whose current native store cannot be written safely.
    consumers.retain(|consumer| {
        !connections.iter().any(|connection| {
            connection.consumer == *consumer
                && connection.provider == Some(provider)
                && ((connection.consumer == ManagedAuthConsumer::Opencode
                    && connection.auth_status == ManagedAuthConnectionState::Unavailable)
                    || connection.reason_codes.iter().any(|reason| {
                        matches!(
                            reason,
                            ManagedAuthReasonCode::NativeProjectionUnavailable
                                | ManagedAuthReasonCode::ObserverUnavailable
                        )
                    }))
        })
    });
    let vault_ready = !fail.secret_unavailable && !fail.migration_blocked;
    let (available, login_methods) = match provider {
        ManagedAuthProvider::Openai if vault_ready => (
            true,
            vec![
                ManagedAuthLoginMethod::BrowserLoopback,
                ManagedAuthLoginMethod::DeviceCode,
            ],
        ),
        ManagedAuthProvider::Xai if vault_ready => (true, vec![ManagedAuthLoginMethod::DeviceCode]),
        _ => (false, Vec::new()),
    };
    if available {
        reason_codes.clear();
    } else if reason_codes.is_empty() {
        reason_codes.push(if vault_ready {
            ManagedAuthReasonCode::ProviderNotSupported
        } else if fail.secret_unavailable {
            ManagedAuthReasonCode::SecretUnavailable
        } else {
            ManagedAuthReasonCode::NativeProjectionUnavailable
        });
    }
    ManagedAuthProviderSummary {
        provider,
        available,
        login_methods,
        consumers,
        reason_codes,
    }
}

fn merge_consumer_connections(
    codex_home: &std::path::Path,
    opencode_auth: &std::path::Path,
    rows: &[CredentialWithIdentity],
    connections: &[ConnectionRecord],
) -> Vec<crate::services::managed_auth::ManagedAuthConnectionSummary> {
    let observation =
        crate::services::managed_auth::consumers::codex::observe_codex_home(codex_home);
    let checked_at = now_timestamp();
    let mut summaries: Vec<_> = connections
        .iter()
        .filter(|connection| {
            connection.consumer != ManagedAuthConsumer::Codex
                && connection.consumer != ManagedAuthConsumer::Grokbuild
                && connection.consumer != ManagedAuthConsumer::Opencode
        })
        .map(|connection| connection_summary(connection, rows))
        .collect();
    summaries.insert(
        0,
        crate::services::managed_auth::consumers::grok::connection_summary(
            rows.iter().find(|row| {
                row.credential.purpose == CredentialPurpose::GrokNative
                    && row.credential.status == CredentialStatus::Ready
            }),
            connections
                .iter()
                .find(|connection| connection.consumer == ManagedAuthConsumer::Grokbuild),
            checked_at.clone(),
        ),
    );
    summaries.insert(
        0,
        crate::services::managed_auth::consumers::codex::connection_summary(
            &observation,
            rows.iter().find(|row| {
                row.credential.purpose == CredentialPurpose::CodexNative
                    && row.credential.status == CredentialStatus::Ready
            }),
            connections
                .iter()
                .find(|connection| connection.consumer == ManagedAuthConsumer::Codex),
            rows,
            checked_at.clone(),
        ),
    );
    summaries.extend(opencode::connection_summaries(
        &opencode::observe_auth_store(opencode_auth),
        rows,
        connections,
        checked_at,
    ));
    summaries
}

fn request_provider_label_for(
    mode: ManagedAuthRequestMode,
    label: Option<String>,
) -> Option<String> {
    if mode == ManagedAuthRequestMode::None {
        None
    } else {
        label
    }
}

fn apply_proxy_route_observation(
    connection: &mut ManagedAuthConnectionSummary,
    observed: Option<bool>,
) {
    let (status, mode, reason) = match observed {
        Some(true) => (
            ManagedAuthConnectionState::Connected,
            ManagedAuthRequestMode::OfficialSubscription,
            None,
        ),
        Some(false) => (
            ManagedAuthConnectionState::Disconnected,
            ManagedAuthRequestMode::None,
            Some(ManagedAuthReasonCode::ConnectionUnavailable),
        ),
        None => (
            ManagedAuthConnectionState::Checking,
            ManagedAuthRequestMode::Unknown,
            Some(ManagedAuthReasonCode::ObserverUnavailable),
        ),
    };
    connection.auth_status = status;
    connection.request_mode = mode;
    connection.request_provider_label =
        request_provider_label_for(mode, connection.request_provider_label.clone());
    connection.reason_codes = reason.into_iter().collect();
}

fn wire_connected_consumer_count(
    account_id: &str,
    connections: &[ManagedAuthConnectionSummary],
) -> usize {
    connections
        .iter()
        .filter(|connection| connection.account_id.as_deref() == Some(account_id))
        .map(|connection| connection.consumer)
        .collect::<std::collections::HashSet<_>>()
        .len()
}

fn connection_summary(
    connection: &ConnectionRecord,
    rows: &[CredentialWithIdentity],
) -> ManagedAuthConnectionSummary {
    let account = connection
        .credential_id
        .as_ref()
        .and_then(|id| rows.iter().find(|row| row.credential.credential_id == *id));
    ManagedAuthConnectionSummary {
        connection_id: connection.connection_id.clone(),
        revision: connection
            .observed_revision
            .clone()
            .unwrap_or_else(|| connection.desired_revision.clone()),
        consumer: connection.consumer,
        target_id: (!connection.target_id.is_empty()).then(|| connection.target_id.clone()),
        target_label: None,
        provider: account.map(|row| row.identity.provider),
        account_id: account.map(|row| row.identity.identity_id.clone()),
        auth_status: match connection.status {
            ConnectionStatus::Connected => ManagedAuthConnectionState::Connected,
            ConnectionStatus::Disconnected => ManagedAuthConnectionState::Disconnected,
            ConnectionStatus::Checking => ManagedAuthConnectionState::Checking,
            ConnectionStatus::RequiresReauth => ManagedAuthConnectionState::RequiresReauth,
            ConnectionStatus::PendingRestart => ManagedAuthConnectionState::PendingRestart,
            _ => ManagedAuthConnectionState::Unavailable,
        },
        credential_manager: ManagedAuthCredentialManager::Fyagent,
        request_mode: connection.request_mode,
        request_provider_label: request_provider_label_for(
            connection.request_mode,
            connection.request_provider_label.clone(),
        ),
        official_session_preserved: connection.official_session_preserved,
        pending_restart: connection.pending_restart,
        allowed_actions: Vec::new(),
        checked_at: now_timestamp(),
        reason_codes: if connection.consumer == ManagedAuthConsumer::FyagentProxy {
            vec![match connection.status {
                ConnectionStatus::RequiresReauth => ManagedAuthReasonCode::RequiresReauth,
                ConnectionStatus::Unavailable => ManagedAuthReasonCode::SecretUnavailable,
                _ => ManagedAuthReasonCode::ConnectionUnavailable,
            }]
        } else {
            vec![ManagedAuthReasonCode::NativeProjectionUnavailable]
        },
    }
}

fn projection_from_bundle(
    provider: ManagedAuthProvider,
    bundle: &ManagedAuthSecretBundle,
) -> Option<ProjectionEntry> {
    match (bundle.refresh_token(), bundle.access_token()) {
        (Some(refresh), Some(access)) => Some(ProjectionEntry::Oauth {
            refresh: Zeroizing::new(refresh.to_string()),
            access: Zeroizing::new(access.to_string()),
            expires: opencode::opencode_expires_ms(bundle.expires_at()),
            account_id: None,
        }),
        (None, Some(access)) => Some(ProjectionEntry::Api {
            key: Zeroizing::new(access.to_string()),
        }),
        _ => {
            let _ = provider;
            None
        }
    }
}

fn map_opencode_error(error: opencode::OpencodeAuthError) -> ManagedAuthErrorDto {
    ManagedAuthErrorDto::with_reason(error.reason_code())
}

#[cfg(test)]
#[path = "proxy_refresh_tests.rs"]
mod proxy_refresh_tests;

#[cfg(test)]
#[path = "proxy_overview_tests.rs"]
mod proxy_overview_tests;

#[cfg(test)]
#[path = "quota_tests.rs"]
mod quota_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::managed_auth::{ManagedAuthLoginPurpose, StartManagedAuthLoginRequest};
    use crate::services::secret::{MemoryFailureMode, MemorySecretBackend};
    use tempfile::tempdir;

    fn service_with_memory() -> (ManagedAuthService<MemorySecretBackend>, tempfile::TempDir) {
        let dir = tempdir().expect("tempdir");
        let db = Arc::new(Database::memory().expect("db"));
        let service = ManagedAuthService::new(
            db,
            SecretService::new(MemorySecretBackend::new()),
            dir.path().to_path_buf(),
        );
        (service, dir)
    }

    struct TestHome(Option<std::ffi::OsString>);

    impl TestHome {
        fn set(path: &std::path::Path) -> Self {
            let previous = std::env::var_os("FYAGENT_TEST_HOME");
            let guard = Self(previous);
            std::env::set_var("FYAGENT_TEST_HOME", path);
            assert_eq!(crate::config::get_home_dir(), path);
            guard
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
        }
    }

    fn service_with_shared_memory() -> (
        ManagedAuthService<MemorySecretBackend>,
        tempfile::TempDir,
        MemorySecretBackend,
    ) {
        let dir = tempdir().expect("tempdir");
        let db = Arc::new(Database::memory().expect("db"));
        let backend = MemorySecretBackend::new();
        let service = ManagedAuthService::new(
            db,
            SecretService::new(backend.clone()),
            dir.path().to_path_buf(),
        );
        (service, dir, backend)
    }

    include!("removal_tests.rs");

    mod codex_handoff_tests {
        include!("codex_handoff_tests.rs");
    }

    fn sample_input(legacy: &str, token: &str, make_default: bool) -> LegacyCredentialInput {
        LegacyCredentialInput {
            migration_id: Some(CODEX_MIGRATION_ID),
            provider: ManagedAuthProvider::Openai,
            purpose: CredentialPurpose::ProxyUpstream,
            consumer: Some(ManagedAuthConsumer::FyagentProxy),
            legacy_account_id: legacy.to_string(),
            provider_subject: "workspace-subject".to_string(),
            provider_tenant: String::new(),
            login: "person@example.com".to_string(),
            display_name: None,
            avatar_url: None,
            access_token: None,
            refresh_token: Some(Zeroizing::new(token.to_string())),
            id_token: None,
            access_expires_at: None,
            desired_status: CredentialStatus::Ready,
            refresh_owner: RefreshOwner::Fyagent,
            authenticated_at: 1_700_000_000,
            make_default,
        }
    }

    #[test]
    fn refreshed_grant_zeroizes_all_original_tokens() {
        let mut grant = RefreshedGrant {
            access_token: "access-test".into(),
            refresh_token: Some("refresh-test".into()),
            id_token: Some("id-test".into()),
            expires_in: Some(3600),
        };
        grant.zeroize();
        assert!(grant.access_token.is_empty());
        assert!(grant.refresh_token.as_deref().is_none_or(str::is_empty));
        assert!(grant.id_token.as_deref().is_none_or(str::is_empty));
        assert_eq!(grant.expires_in, Some(3600));
    }

    #[test]
    fn provisioning_persists_secret_ref_before_native_create_and_recovers() {
        let (service, _dir) = service_with_memory();
        let credential = service
            .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
            .expect("provision");
        assert_eq!(credential.status, CredentialStatus::Ready);
        assert!(service
            .repository()
            .get_credential(&credential.credential_id)
            .expect("read")
            .is_some());
        let bundle = service
            .readback_bundle(&credential.secret_handle)
            .expect("readback");
        assert_eq!(bundle.refresh_token(), Some("refresh-value"));
        assert_eq!(
            service
                .repository()
                .get_default(
                    ManagedAuthProvider::Openai,
                    CredentialPurpose::ProxyUpstream,
                    Some(ManagedAuthConsumer::FyagentProxy),
                )
                .expect("default")
                .as_deref(),
            Some(credential.credential_id.as_str())
        );
    }

    fn assert_reauthentication_replaces_existing_proxy_grant(previous_status: CredentialStatus) {
        let (service, _dir) = service_with_memory();
        let mut original = sample_input("proxy_upstream:workspace-subject", "refresh-before", true);
        original.migration_id = None;
        original.access_token = Some(Zeroizing::new("access-before".into()));
        let before = service.provision_legacy_credential(original).unwrap();
        if previous_status != CredentialStatus::Ready {
            service
                .repository
                .set_status(&before.credential_id, previous_status, 1_700_000_030)
                .unwrap();
        }
        let before = service
            .repository
            .get_credential(&before.credential_id)
            .unwrap()
            .unwrap();

        let mut renewed = sample_input("proxy_upstream:workspace-subject", "refresh-after", true);
        renewed.migration_id = None;
        renewed.access_token = Some(Zeroizing::new("access-after".into()));
        renewed.authenticated_at = 1_700_000_060;
        renewed.access_expires_at = Some(1_700_003_660);
        let after = service
            .provision_legacy_credential(renewed)
            .expect("a fresh login grant must replace the prior proxy grant");
        let bundle = service.readback_bundle(&after.secret_handle).unwrap();

        assert_eq!(after.identity_id, before.identity_id);
        assert_eq!(after.credential_id, before.credential_id);
        assert_eq!(after.refresh_owner, RefreshOwner::Fyagent);
        assert_eq!(after.status, CredentialStatus::Ready);
        assert!(after.generation > before.generation);
        assert_eq!(after.authenticated_at, 1_700_000_060);
        assert_eq!(after.access_expires_at, Some(1_700_003_660));
        assert_eq!(bundle.expires_at(), after.access_expires_at);
        assert_eq!(bundle.access_token(), Some("access-after"));
        assert_eq!(bundle.refresh_token(), Some("refresh-after"));
        assert!(!same_proxy_lineage(&before, &after));
    }

    #[test]
    fn reauthentication_replaces_existing_ready_proxy_grant() {
        assert_reauthentication_replaces_existing_proxy_grant(CredentialStatus::Ready);
    }

    #[test]
    fn reauthentication_replaces_existing_expired_proxy_grant() {
        assert_reauthentication_replaces_existing_proxy_grant(CredentialStatus::RequiresReauth);
    }

    #[test]
    fn reauthentication_stales_prior_admitted_lineage_without_refresh() {
        let (service, _dir) = service_with_memory();
        let mut original = sample_input("proxy_upstream:workspace-subject", "refresh-before", true);
        original.migration_id = None;
        original.access_token = Some(Zeroizing::new("access-before".into()));
        let before = service.provision_legacy_credential(original).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let admitted = runtime
            .block_on(
                service.resolve_credential_access_with(before, None, |_, _| async {
                    Ok(RefreshedGrant {
                        access_token: "admitted-access".into(),
                        refresh_token: Some("admitted-refresh".into()),
                        id_token: None,
                        expires_in: Some(3600),
                    })
                }),
            )
            .expect("admit");
        assert_eq!(admitted.credential.authenticated_at, 1_700_000_000);
        let mut renewed = sample_input("proxy_upstream:workspace-subject", "refresh-after", true);
        renewed.migration_id = None;
        renewed.access_token = Some(Zeroizing::new("access-after".into()));
        renewed.authenticated_at = admitted.credential.authenticated_at;
        let after = service
            .provision_legacy_credential(renewed)
            .expect("reauth");
        assert!(after.authenticated_at > admitted.credential.authenticated_at);
        assert!(!same_proxy_lineage(&admitted.credential, &after));
        let error = runtime
            .block_on(service.resolve_credential_access_with(
                admitted.credential,
                None,
                |_, _| async { panic!("prior login must not refresh") },
            ))
            .expect_err("stale lineage");
        assert!(matches!(error, ManagedAuthCoreError::Stale));
    }

    #[test]
    fn reauthentication_does_not_take_over_native_refresh_owner() {
        let (service, _dir) = service_with_memory();
        let mut original = sample_input("proxy_upstream:workspace-subject", "refresh-native", true);
        original.migration_id = None;
        original.refresh_owner = RefreshOwner::CodexNative;
        let before = service.provision_legacy_credential(original).unwrap();
        let mut renewed =
            sample_input("proxy_upstream:workspace-subject", "refresh-takeover", true);
        renewed.migration_id = None;
        renewed.access_token = Some(Zeroizing::new("access-takeover".into()));
        renewed.authenticated_at = 1_700_000_060;
        let error = service
            .provision_legacy_credential(renewed)
            .expect_err("native owner");
        assert!(matches!(error, ManagedAuthCoreError::Conflict));
        let current = service
            .repository
            .get_credential(&before.credential_id)
            .unwrap()
            .unwrap();
        let bundle = service.readback_bundle(&current.secret_handle).unwrap();
        assert_eq!(current.refresh_owner, RefreshOwner::CodexNative);
        assert_eq!(current.generation, before.generation);
        assert_eq!(current.authenticated_at, before.authenticated_at);
        assert_eq!(bundle.refresh_token(), Some("refresh-native"));
    }

    #[test]
    fn migration_repeat_does_not_replace_existing_grant() {
        let (service, _dir) = service_with_memory();
        let first = service
            .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
            .unwrap();
        let mut repeated = sample_input("legacy-credential", "refresh-replaced", true);
        repeated.access_token = Some(Zeroizing::new("access-replaced".into()));
        repeated.authenticated_at = 1_700_000_999;
        let error = service
            .provision_legacy_credential(repeated)
            .expect_err("migration repeat");
        assert!(matches!(error, ManagedAuthCoreError::Stale));
        let current = service
            .repository
            .get_credential(&first.credential_id)
            .unwrap()
            .unwrap();
        let bundle = service.readback_bundle(&current.secret_handle).unwrap();
        assert_eq!(current.generation, first.generation);
        assert_eq!(current.authenticated_at, first.authenticated_at);
        assert_eq!(current.status, CredentialStatus::Ready);
        assert_eq!(current.refresh_owner, RefreshOwner::Fyagent);
        assert_eq!(bundle.refresh_token(), Some("refresh-value"));
        assert_eq!(bundle.access_token(), None);
    }

    #[test]
    fn recover_after_create_without_mark_ready() {
        let (service, _dir) = service_with_memory();
        let input = sample_input("legacy-credential", "refresh-value", false);
        let reserved = service.secrets.reserve();
        let identity_id = stable_identity_id(
            input.provider,
            &input.provider_subject,
            &input.provider_tenant,
        );
        let credential_id = stable_credential_id(
            input.provider,
            input.purpose,
            input.consumer,
            &input.legacy_account_id,
        );
        let now = 1_700_000_000;
        let stored = service
            .repository
            .begin_provisioning(&NewCredential {
                identity: IdentityRecord {
                    identity_id: identity_id.clone(),
                    provider: input.provider,
                    provider_subject: input.provider_subject.clone(),
                    provider_tenant: input.provider_tenant.clone(),
                    login: input.login.clone(),
                    display_name: None,
                    avatar_url: None,
                    created_at: now,
                    updated_at: now,
                },
                credential: CredentialRecord {
                    credential_id: credential_id.clone(),
                    identity_id,
                    provider: input.provider,
                    purpose: input.purpose,
                    consumer: input.consumer,
                    legacy_account_id: input.legacy_account_id.clone(),
                    secret_handle: reserved.clone(),
                    refresh_owner: RefreshOwner::Fyagent,
                    generation: 1,
                    access_expires_at: None,
                    status: CredentialStatus::Provisioning,
                    authenticated_at: now,
                    refreshed_at: None,
                    migration_id: Some(CODEX_MIGRATION_ID.to_string()),
                    created_at: now,
                    updated_at: now,
                },
            })
            .expect("insert provisioning");
        let bundle = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
            credential_id: stored.credential_id.clone(),
            provider: stored.provider,
            generation: 1,
            access_token: None,
            refresh_token: Some("refresh-value".to_string()),
            id_token: None,
            token_type: None,
            granted_scopes: Vec::new(),
            issued_at: Some(now),
            expires_at: None,
        })
        .expect("bundle");
        service
            .secrets
            .create_grant(&reserved, bundle.encode().expect("encode"))
            .expect("native create");
        fence::advance(&service.secrets, &stored, None, GrantState::Active, false)
            .expect("independent grant committed before crash");
        service.recover_credentials().expect("recover");
        let recovered = service
            .repository
            .get_credential(&credential_id)
            .expect("read")
            .expect("present");
        assert_eq!(recovered.status, CredentialStatus::Ready);
    }

    #[test]
    fn cas_rejects_stale_generation() {
        let (service, _dir) = service_with_memory();
        let credential = service
            .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", false))
            .expect("provision");
        let next = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
            credential_id: credential.credential_id.clone(),
            provider: credential.provider,
            generation: 2,
            access_token: Some("access-2".to_string()),
            refresh_token: Some("refresh-2".to_string()),
            id_token: None,
            token_type: None,
            granted_scopes: Vec::new(),
            issued_at: None,
            expires_at: None,
        })
        .expect("bundle");
        assert!(service
            .replace_bundle_cas(&credential.credential_id, 1, RefreshOwner::Fyagent, next,)
            .expect("cas"));
        let stale = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
            credential_id: credential.credential_id.clone(),
            provider: credential.provider,
            generation: 2,
            access_token: Some("access-stale".to_string()),
            refresh_token: Some("refresh-stale".to_string()),
            id_token: None,
            token_type: None,
            granted_scopes: Vec::new(),
            issued_at: None,
            expires_at: None,
        })
        .expect("stale bundle");
        assert!(!service
            .replace_bundle_cas(&credential.credential_id, 1, RefreshOwner::Fyagent, stale,)
            .expect("stale cas"));
        let current = service
            .repository
            .get_credential(&credential.credential_id)
            .expect("read")
            .expect("present");
        assert_eq!(current.generation, 2);
        let bundle = service
            .readback_bundle(&current.secret_handle)
            .expect("readback");
        assert_eq!(bundle.refresh_token(), Some("refresh-2"));
    }

    #[test]
    fn resolver_rejects_native_refresh_owner() {
        let (service, _dir) = service_with_memory();
        let mut input = sample_input("legacy-credential", "refresh-value", false);
        input.refresh_owner = RefreshOwner::CodexNative;
        let credential = service
            .provision_legacy_credential(input)
            .expect("provision");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let error = runtime
            .block_on(service.resolve_access_material(
                ManagedAuthProvider::Openai,
                Some(&credential.legacy_account_id),
            ))
            .expect_err("native owner");
        assert!(matches!(error, ManagedAuthCoreError::Conflict));
    }

    #[test]
    fn resolver_rejects_grok_native_purpose_even_with_fyagent_owner() {
        let (service, _dir) = service_with_memory();
        let mut input = sample_input("xai-user-1", "refresh-proxy", false);
        input.provider = ManagedAuthProvider::Xai;
        input.purpose = CredentialPurpose::GrokNative;
        input.consumer = Some(ManagedAuthConsumer::Grokbuild);
        input.refresh_owner = RefreshOwner::Fyagent;
        let credential = service
            .provision_legacy_credential(input)
            .expect("provision");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let error = runtime
            .block_on(service.resolve_credential_access(credential))
            .expect_err("grok native");
        assert!(matches!(error, ManagedAuthCoreError::Conflict));
        let overview = service.overview();
        let xai = overview
            .providers
            .iter()
            .find(|provider| provider.provider == ManagedAuthProvider::Xai)
            .expect("xai");
        assert!(xai.available);
        assert_eq!(
            xai.consumers,
            vec![
                ManagedAuthConsumer::Opencode,
                ManagedAuthConsumer::FyagentProxy
            ]
        );
        assert_eq!(
            xai.login_methods,
            vec![crate::services::managed_auth::ManagedAuthLoginMethod::DeviceCode]
        );
        let grok = overview
            .connections
            .iter()
            .find(|connection| connection.consumer == ManagedAuthConsumer::Grokbuild)
            .expect("grok");
        assert_ne!(
            grok.auth_status,
            crate::services::managed_auth::ManagedAuthConnectionState::Connected
        );
        assert!(grok
            .reason_codes
            .contains(&ManagedAuthReasonCode::NativeProjectionUnavailable));
        assert_eq!(
            grok.allowed_actions,
            vec![super::super::ManagedAuthConnectionAction::Refresh]
        );
        assert_eq!(grok.official_session_preserved, None);
        assert_eq!(grok.request_mode, ManagedAuthRequestMode::Unknown);
        assert_eq!(grok.request_provider_label, None);
    }

    #[test]
    fn proxy_and_grok_sessions_stay_separate_lineages() {
        let (service, _dir) = service_with_memory();
        let mut proxy = sample_input("xai-user-1", "refresh-proxy", true);
        proxy.provider = ManagedAuthProvider::Xai;
        let mut grok = sample_input("xai-user-1", "refresh-grok", false);
        grok.provider = ManagedAuthProvider::Xai;
        grok.purpose = CredentialPurpose::GrokNative;
        grok.consumer = Some(ManagedAuthConsumer::Grokbuild);
        let proxy_cred = service.provision_legacy_credential(proxy).expect("proxy");
        let grok_cred = service.provision_legacy_credential(grok).expect("grok");
        assert_ne!(proxy_cred.credential_id, grok_cred.credential_id);
        let proxy_bundle = service
            .readback_bundle(&proxy_cred.secret_handle)
            .expect("proxy bundle");
        let grok_bundle = service
            .readback_bundle(&grok_cred.secret_handle)
            .expect("grok bundle");
        assert_eq!(proxy_bundle.refresh_token(), Some("refresh-proxy"));
        assert_eq!(grok_bundle.refresh_token(), Some("refresh-grok"));
    }

    #[test]
    fn unreadable_opencode_file_exposes_no_write_action_until_repaired() {
        let (service, _dir) = service_with_memory();
        let mut input = sample_input("opencode-auth-reuse", "fixture-refresh", false);
        input.purpose = CredentialPurpose::OpencodeProvider;
        input.consumer = Some(ManagedAuthConsumer::Opencode);
        service
            .provision_legacy_credential(input)
            .expect("fixture credential");
        let path = service.opencode_auth_path();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("temp dir");
        std::fs::write(&path, b"{broken fixture}").expect("malformed fixture");
        let summary = service
            .overview()
            .connections
            .into_iter()
            .find(|row| {
                row.consumer == ManagedAuthConsumer::Opencode
                    && row.provider == Some(ManagedAuthProvider::Openai)
            })
            .expect("slot");
        assert_eq!(
            summary.allowed_actions,
            vec![super::super::ManagedAuthConnectionAction::Refresh]
        );
        assert!(!service
            .overview()
            .providers
            .iter()
            .find(|row| row.provider == ManagedAuthProvider::Openai)
            .expect("provider")
            .consumers
            .contains(&ManagedAuthConsumer::Opencode));
        assert_eq!(
            std::fs::read(&path).expect("unchanged fixture"),
            b"{broken fixture}"
        );
        std::fs::write(&path, b"{}").expect("manual repair");
        let summary = service
            .overview()
            .connections
            .into_iter()
            .find(|row| {
                row.consumer == ManagedAuthConsumer::Opencode
                    && row.provider == Some(ManagedAuthProvider::Openai)
            })
            .expect("repaired slot");
        assert!(summary
            .allowed_actions
            .contains(&super::super::ManagedAuthConnectionAction::ConnectAccount));
        assert!(service
            .overview()
            .providers
            .iter()
            .find(|row| row.provider == ManagedAuthProvider::Openai)
            .expect("provider")
            .consumers
            .contains(&ManagedAuthConsumer::Opencode));
        assert_eq!(std::fs::read(&path).expect("read-only observation"), b"{}");
    }

    #[test]
    fn overview_has_no_secret_fields() {
        let (service, _dir) = service_with_memory();
        service
            .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
            .expect("provision");
        let value = serde_json::to_value(service.overview()).expect("json");
        let text = value.to_string().to_ascii_lowercase();
        for forbidden in [
            "access_token",
            "refresh_token",
            "id_token",
            "authorization_code",
            "device_auth_id",
            "\"devicecode\"",
            "secretref",
            "secret_ref",
            "verifier",
            "refresh-value",
        ] {
            assert!(!text.contains(forbidden), "leaked {forbidden}");
        }
    }

    #[test]
    fn unrouted_proxy_observation_clears_provider_label() {
        let record = ConnectionRecord {
            connection_id: "mc1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            consumer: ManagedAuthConsumer::FyagentProxy,
            target_id: String::new(),
            provider_slot: "openai".into(),
            credential_id: None,
            desired_revision:
                "mr1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            observed_revision: None,
            status: ConnectionStatus::Checking,
            request_mode: ManagedAuthRequestMode::Unknown,
            request_provider_label: Some("openai".into()),
            official_session_preserved: None,
            pending_restart: false,
            created_at: 1,
            updated_at: 1,
        };
        let mut summary = connection_summary(&record, &[]);
        assert_eq!(summary.request_provider_label.as_deref(), Some("openai"));
        apply_proxy_route_observation(&mut summary, Some(false));
        assert_eq!(
            summary.auth_status,
            ManagedAuthConnectionState::Disconnected
        );
        assert_eq!(summary.request_mode, ManagedAuthRequestMode::None);
        assert_eq!(summary.request_provider_label, None);
    }

    #[test]
    fn overview_counts_named_proxy_slots_that_are_not_routing() {
        let (service, _dir) = service_with_memory();
        service
            .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
            .expect("provision");
        let overview = service.overview();
        assert_eq!(overview.accounts.len(), 1);
        let proxy = overview
            .connections
            .iter()
            .find(|connection| connection.consumer == ManagedAuthConsumer::FyagentProxy)
            .expect("proxy");
        assert_eq!(
            proxy.account_id.as_deref(),
            Some(overview.accounts[0].account_id.as_str())
        );
        assert_ne!(proxy.auth_status, ManagedAuthConnectionState::Connected);
        assert_eq!(overview.accounts[0].connected_consumer_count, 1);
        for connection in &overview.connections {
            if connection.request_mode == ManagedAuthRequestMode::None {
                assert_eq!(connection.request_provider_label, None);
            }
        }
    }

    #[test]
    fn migration_finalizes_after_readback_and_is_idempotent() {
        let (service, dir) = service_with_memory();
        let source = dir.path().join("codex_oauth_auth.json");
        std::fs::write(
            &source,
            r#"{
              "version": 2,
              "accounts": {
                "legacy-credential": {
                  "credential_id": "legacy-credential",
                  "chatgpt_account_id": "workspace-subject",
                  "email": "person@example.com",
                  "refresh_token": "refresh-value",
                  "authenticated_at": 1700000000
                }
              },
              "default_account_id": "legacy-credential"
            }"#,
        )
        .expect("write source");
        service.startup().expect("startup");
        let backup = dir.path().join("codex_oauth_auth.json.managed-auth-v1.bak");
        assert!(backup.exists(), "source should be renamed after readback");
        assert!(!source.exists());
        assert!(service.legacy_store_sealed(CODEX_MIGRATION_ID));
        service.startup().expect("second startup");
        assert!(backup.exists());
        let overview = service.overview();
        assert_eq!(overview.accounts.len(), 1);
        assert_eq!(overview.accounts[0].login, "person@example.com");
    }

    #[test]
    fn migration_failure_leaves_source_file() {
        let (service, dir) = service_with_memory();
        let source = dir.path().join("copilot_auth.json");
        std::fs::write(
            &source,
            r#"{"version":1,"accounts":{},"github_token":"token"}"#,
        )
        .expect("write");
        let _ = service.startup();
        assert!(source.exists(), "blocked migration must not rename source");
        let fail = service.fail_closed_snapshot();
        assert!(fail.migration_blocked);
        assert!(!service.legacy_store_sealed(COPILOT_MIGRATION_ID));
    }

    #[test]
    fn cas_serializes_refresh_and_rejects_stale_generation_race() {
        let (service, _dir) = service_with_memory();
        let credential = service
            .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", false))
            .expect("provision");
        let first = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
            credential_id: credential.credential_id.clone(),
            provider: credential.provider,
            generation: 2,
            access_token: Some("access-first".to_string()),
            refresh_token: Some("refresh-first".to_string()),
            id_token: None,
            token_type: None,
            granted_scopes: Vec::new(),
            issued_at: None,
            expires_at: None,
        })
        .expect("first");
        let second = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
            credential_id: credential.credential_id.clone(),
            provider: credential.provider,
            generation: 2,
            access_token: Some("access-second".to_string()),
            refresh_token: Some("refresh-second".to_string()),
            id_token: None,
            token_type: None,
            granted_scopes: Vec::new(),
            issued_at: None,
            expires_at: None,
        })
        .expect("second");
        std::thread::scope(|scope| {
            let left = scope.spawn(|| {
                service.replace_bundle_cas(
                    &credential.credential_id,
                    1,
                    RefreshOwner::Fyagent,
                    first,
                )
            });
            let right = scope.spawn(|| {
                service.replace_bundle_cas(
                    &credential.credential_id,
                    1,
                    RefreshOwner::Fyagent,
                    second,
                )
            });
            let left = left.join().expect("left").expect("cas");
            let right = right.join().expect("right").expect("cas");
            assert_ne!(left, right, "exactly one generation-1 CAS may commit");
        });
        let current = service
            .repository
            .get_credential(&credential.credential_id)
            .expect("read")
            .expect("present");
        assert_eq!(current.generation, 2);
        let bundle = service
            .readback_bundle(&current.secret_handle)
            .expect("readback");
        let refresh = bundle.refresh_token().expect("refresh");
        assert!(refresh == "refresh-first" || refresh == "refresh-second");
        assert_ne!(refresh, "refresh-value");
    }

    #[test]
    fn completed_source_hash_mismatch_is_blocked_and_leaves_new_file() {
        let (service, dir) = service_with_memory();
        let source = dir.path().join("codex_oauth_auth.json");
        std::fs::write(
            &source,
            r#"{
              "version": 2,
              "accounts": {
                "legacy-credential": {
                  "credential_id": "legacy-credential",
                  "chatgpt_account_id": "workspace-subject",
                  "email": "person@example.com",
                  "refresh_token": "refresh-value",
                  "authenticated_at": 1700000000
                }
              },
              "default_account_id": "legacy-credential"
            }"#,
        )
        .expect("write source");
        service.startup().expect("startup");
        std::fs::write(
            &source,
            r#"{
              "version": 2,
              "accounts": {
                "other": {
                  "credential_id": "other",
                  "chatgpt_account_id": "other-subject",
                  "email": "other@example.com",
                  "refresh_token": "other-refresh",
                  "authenticated_at": 1700000001
                }
              }
            }"#,
        )
        .expect("write changed source");
        service.startup().expect("blocked startup still returns");
        assert!(source.exists(), "changed source must remain recoverable");
        let fail = service.fail_closed_snapshot();
        assert!(fail.migration_blocked);
        let overview = service.overview();
        assert!(overview
            .reason_codes
            .contains(&ManagedAuthReasonCode::MigrationBlocked));
    }

    #[test]
    fn unavailable_secret_backend_does_not_rename_legacy_json() {
        let dir = tempdir().expect("tempdir");
        let source = dir.path().join("codex_oauth_auth.json");
        std::fs::write(
            &source,
            r#"{
              "version": 2,
              "accounts": {
                "legacy-credential": {
                  "credential_id": "legacy-credential",
                  "chatgpt_account_id": "workspace-subject",
                  "email": "person@example.com",
                  "refresh_token": "refresh-value",
                  "authenticated_at": 1700000000
                }
              }
            }"#,
        )
        .expect("write");
        let service = ManagedAuthService::new(
            Arc::new(Database::memory().expect("db")),
            SecretService::new(crate::services::secret::UnavailableSecretBackend::new()),
            dir.path().to_path_buf(),
        );
        service.startup().expect("fail closed");
        assert!(source.exists());
        let fail = service.fail_closed_snapshot();
        assert!(fail.secret_unavailable);
        assert!(!fail.migration_blocked);
        assert!(service.legacy_store_sealed(CODEX_MIGRATION_ID));
        assert!(service.overview().accounts.is_empty());
    }

    #[test]
    fn mutation_operation_id_matches_frontend_uuid_contract() {
        let (service, _dir) = service_with_memory();
        let credential = service
            .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
            .expect("provision");
        let row = service
            .repository
            .list_all_credentials()
            .expect("rows")
            .into_iter()
            .find(|row| row.credential.credential_id == credential.credential_id)
            .expect("row");
        let result = service
            .set_default_account(&row.identity.identity_id, &account_revision(&row))
            .expect("set default");
        let parsed = uuid::Uuid::parse_str(&result.operation_id).expect("uuid");
        assert_eq!(parsed.get_version_num(), 4);
        assert!(!result.operation_id.contains("mo1:"));
        let serialized = serde_json::to_value(&result).expect("json");
        assert!(serialized.get("secretRef").is_none());
        assert!(serialized.get("secret_ref").is_none());
    }

    #[test]
    fn blocked_copilot_v1_does_not_seal_or_degrade_codex_migration() {
        let (service, dir) = service_with_memory();
        let codex = dir.path().join("codex_oauth_auth.json");
        std::fs::write(
            &codex,
            r#"{
              "version": 2,
              "accounts": {
                "legacy-credential": {
                  "credential_id": "legacy-credential",
                  "chatgpt_account_id": "workspace-subject",
                  "id_token": "e30.eyJjaGF0Z3B0X2FjY291bnRfaWQiOiJ3b3Jrc3BhY2Utc3ViamVjdCIsImNoYXRncHRfdXNlcl9pZCI6ImZpeHR1cmUtcGVyc29uIn0.sig",
                  "email": "person@example.com",
                  "refresh_token": "refresh-value",
                  "authenticated_at": 1700000000
                }
              },
              "default_account_id": "legacy-credential"
            }"#,
        )
        .expect("write codex");
        let copilot = dir.path().join("copilot_auth.json");
        std::fs::write(
            &copilot,
            r#"{"version":1,"accounts":{},"github_token":"token"}"#,
        )
        .expect("write copilot");
        service.startup().expect("startup");
        let backup = dir.path().join("codex_oauth_auth.json.managed-auth-v1.bak");
        assert!(
            backup.exists(),
            "successful Codex migration must still finalize"
        );
        assert!(!codex.exists());
        assert!(copilot.exists(), "blocked Copilot source must remain");
        assert!(service.legacy_store_sealed(CODEX_MIGRATION_ID));
        assert!(!service.legacy_store_sealed(COPILOT_MIGRATION_ID));
        let overview = service.overview();
        assert_eq!(overview.accounts.len(), 1);
        assert_eq!(overview.accounts[0].login, "person@example.com");
        assert_eq!(overview.accounts[0].health, ManagedAuthHealth::Ready);
        assert!(overview
            .reason_codes
            .contains(&ManagedAuthReasonCode::MigrationBlocked));
    }

    #[tokio::test]
    async fn early_migration_read_failure_cannot_restore_plaintext_rotation() {
        use crate::proxy::providers::xai_oauth_auth::XaiOAuthManager;
        let (service, dir) = service_with_memory();
        let source = dir.path().join("xai_oauth_auth.json");
        let mut body = serde_json::to_vec(&serde_json::json!({
            "version": 1, "default_account_id": "fixture",
            "accounts": {"fixture": {"account_id": "fixture","authenticated_at": 42,
                        "refresh_token": "synthetic-revoked"}}
        }))
        .unwrap();
        body.resize(1024 * 1024 + 1, b' ');
        std::fs::write(&source, &body).unwrap();
        service.startup().unwrap();
        assert!(service
            .repository
            .get_migration(XAI_MIGRATION_ID)
            .unwrap()
            .is_none());
        assert_eq!(std::fs::read(&source).unwrap().len(), body.len());
        let manager = XaiOAuthManager::with_store_policy(
            dir.path().into(),
            service.legacy_store_sealed(XAI_MIGRATION_ID),
        );
        assert!(manager.list_accounts().await.is_empty());
        assert!(manager.default_account_id().await.is_none());
    }

    #[test]
    fn empty_rotating_store_is_preserved_but_cannot_be_repopulated_as_a_fallback() {
        let (service, dir) = service_with_memory();
        let source = dir.path().join("codex_oauth_auth.json");
        std::fs::write(&source, r#"{"version":2,"accounts":{}}"#).expect("write");
        service.startup().expect("startup");
        assert!(source.exists());
        assert!(service.legacy_store_sealed(CODEX_MIGRATION_ID));
        assert!(service.legacy_store_sealed(XAI_MIGRATION_ID));
        assert!(!service.legacy_store_sealed(COPILOT_MIGRATION_ID));
        assert!(service
            .repository
            .get_migration(CODEX_MIGRATION_ID)
            .unwrap()
            .is_none());
        assert!(service.overview().accounts.is_empty());
    }

    fn opencode_input(legacy: &str) -> LegacyCredentialInput {
        LegacyCredentialInput {
            migration_id: None,
            provider: ManagedAuthProvider::Openai,
            purpose: CredentialPurpose::OpencodeProvider,
            consumer: Some(ManagedAuthConsumer::Opencode),
            legacy_account_id: legacy.to_string(),
            provider_subject: "opencode-subject".to_string(),
            provider_tenant: String::new(),
            login: "opencode@example.com".to_string(),
            display_name: None,
            avatar_url: None,
            access_token: Some(Zeroizing::new("at-opencode".to_string())),
            refresh_token: Some(Zeroizing::new("rt-opencode".to_string())),
            id_token: None,
            access_expires_at: None,
            desired_status: CredentialStatus::Ready,
            refresh_owner: RefreshOwner::Fyagent,
            authenticated_at: 1_700_000_000,
            make_default: false,
        }
    }

    #[test]
    #[serial_test::serial]
    fn empty_restore_after_opencode_publication_allows_fresh_login_without_touching_native() {
        let dir = tempfile::tempdir().unwrap();
        let _home = TestHome::set(dir.path());
        let db = Arc::new(Database::memory().unwrap());
        let vault = MemorySecretBackend::new();
        let open = || {
            ManagedAuthService::new(
                db.clone(),
                SecretService::new(vault.clone()),
                dir.path().into(),
            )
        };
        let service = open();
        let first = service
            .provision_legacy_credential(opencode_input("handoff"))
            .unwrap();
        let provider = first.provider;
        let path = service.opencode_auth_path();
        let action = ManagedAuthConnectionActionRequest {
            connection_id: opencode::slot_connection_id(provider),
            expected_revision: opencode::observe_auth_store(&path).revision,
            action: ManagedAuthConnectionAction::ConnectAccount,
            account_id: Some(first.identity_id.clone()),
        };
        let preview = service.preview_connection_action(&action).unwrap();
        db.conn.lock().unwrap().execute_batch("CREATE TEMP TRIGGER reject_oc BEFORE UPDATE OF refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner='opencode' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        assert!(service
            .apply_connection_action(&action, Some(&preview.preview_id))
            .is_err());
        let bytes = std::fs::read(&path).unwrap();
        drop(service);
        let restored = ManagedAuthService::new(
            Arc::new(Database::memory().unwrap()),
            SecretService::new(vault.clone()),
            dir.path().into(),
        );
        restored.recover_opencode().unwrap();
        let mut fresh = opencode_input("handoff");
        fresh.refresh_token = Some(Zeroizing::new("synthetic-new-opencode-grant".into()));
        let current = restored.provision_confirmed_grant(None, fresh).unwrap();
        restored.remove_credential_record(&current).unwrap();
        assert!(!vault.contains(first.secret_handle.secret_ref()));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    #[serial_test::serial]
    fn removal_cannot_strand_a_published_opencode_transfer() {
        let dir = tempfile::tempdir().unwrap();
        let _home = TestHome::set(dir.path());
        let db = Arc::new(Database::memory().unwrap());
        let vault = MemorySecretBackend::new();
        let open = || {
            ManagedAuthService::new(
                db.clone(),
                SecretService::new(vault.clone()),
                dir.path().into(),
            )
        };
        let service = open();
        let first = service
            .provision_legacy_credential(opencode_input("handoff"))
            .unwrap();
        let provider = first.provider;
        let path = service.opencode_auth_path();
        let action = ManagedAuthConnectionActionRequest {
            connection_id: opencode::slot_connection_id(provider),
            expected_revision: opencode::observe_auth_store(&path).revision,
            action: ManagedAuthConnectionAction::ConnectAccount,
            account_id: Some(first.identity_id.clone()),
        };
        let preview = service.preview_connection_action(&action).unwrap();
        db.conn.lock().unwrap().execute_batch("CREATE TEMP TRIGGER reject_oc BEFORE UPDATE OF refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner='opencode' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        assert!(service
            .apply_connection_action(&action, Some(&preview.preview_id))
            .is_err());
        let bytes = std::fs::read(&path).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute_batch("DROP TRIGGER reject_oc")
            .unwrap();
        assert!(
            service.remove_credential_record(&first).is_err(),
            "the preview no longer describes the owner"
        );
        drop(service);
        let recovered = open();
        recovered.recover_opencode().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let stored = recovered
            .repository
            .get_credential(&first.credential_id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.refresh_owner, RefreshOwner::Opencode);
        recovered.remove_credential_record(&stored).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let slot = fence::native_slot(&recovered.secrets, provider.as_str()).unwrap();
        assert!(slot.pending.is_none() && slot.active.is_none());
    }

    #[test]
    #[serial_test::serial]
    fn opencode_transfer_recovers_after_native_publication_and_requires_new_grant_after_disconnect()
    {
        for failure in [
            "BEFORE UPDATE OF refresh_owner ON managed_auth_credentials WHEN NEW.refresh_owner='opencode' BEGIN SELECT RAISE(IGNORE); END",
            "BEFORE INSERT ON managed_auth_connections WHEN NEW.consumer='opencode' BEGIN SELECT RAISE(ABORT,'fixture'); END",
        ] {
            let dir=tempfile::tempdir().unwrap();
            let _home=TestHome::set(dir.path());
            let db=Arc::new(Database::memory().unwrap());
            let vault=MemorySecretBackend::new();
            let open=||ManagedAuthService::new(db.clone(),SecretService::new(vault.clone()),dir.path().into());
            let service=open();
            let first=service.provision_legacy_credential(opencode_input("handoff")).unwrap();
            let provider=first.provider;
            let path=service.opencode_auth_path();
            let action=ManagedAuthConnectionActionRequest {
                connection_id:opencode::slot_connection_id(provider),
                expected_revision:opencode::observe_auth_store(&path).revision,
                action:ManagedAuthConnectionAction::ConnectAccount,
                account_id:Some(first.identity_id.clone()),
            };
            let preview=service.preview_connection_action(&action).unwrap();
            db.conn.lock().unwrap().execute_batch(&format!("CREATE TEMP TRIGGER reject_oc {failure};")).unwrap();
            assert!(service.apply_connection_action(&action,Some(&preview.preview_id)).is_err());
            let bytes=std::fs::read(&path).unwrap();
            assert!(service.admitted_bundle(&first).is_err());
            db.conn.lock().unwrap().execute_batch("DROP TRIGGER reject_oc").unwrap();
            drop(service);
            let recovered=open();
            recovered.startup().unwrap();
            recovered.recover_opencode().unwrap();
            assert_eq!(std::fs::read(&path).unwrap(),bytes);
            let stored=recovered.repository.get_credential(&first.credential_id).unwrap().unwrap();
            assert_eq!(stored.refresh_owner,RefreshOwner::Opencode);
            assert!(!recovered.detached_opencode(&stored));
            let actual=opencode::observe_auth_store(&path);
            let proof=recovered.owned_slot(provider).unwrap().unwrap();
            assert!(actual.slot_fingerprint(provider)==Some(&proof.fingerprint));
            let record=recovered.repository.list_connections().unwrap().into_iter().find(|c|c.consumer==ManagedAuthConsumer::Opencode).unwrap();
            assert_ne!(proof.fingerprint,record.desired_revision);
            let other=br#"{"openai":{"type":"api","key":"someone-else"}}"#;
            std::fs::write(&path,other).unwrap();
            let stale=opencode::observe_auth_store(&path);
            assert!(recovered.opencode_disconnect(provider,&stale.revision).is_err());
            assert!(recovered.opencode_ack_restart(provider,&stale.revision).is_err());
            assert_eq!(std::fs::read(&path).unwrap(),other);
            std::fs::write(&path,bytes).unwrap();
            let revision=opencode::observe_auth_store(&path).revision;
            recovered.opencode_disconnect(provider,&revision).unwrap();
            assert!(recovered.detached_opencode(&stored));
            let empty=opencode::observe_auth_store(&path);
            assert!(empty.slot_empty(provider));
            recovered.opencode_ack_restart(provider,&empty.revision).unwrap();
            let account=recovered.overview().accounts.into_iter().find(|a|a.account_id==stored.identity_id).unwrap();
            assert!(account.reauth_consumers.contains(&ManagedAuthConsumer::Opencode));
            assert!(recovered.admitted_bundle(&first).is_err());
            let mut fresh=opencode_input("handoff");
            fresh.refresh_token=Some(Zeroizing::new("new-login-rt".into()));
            let replacement=recovered.provision_confirmed_grant(Some(&stored),fresh).unwrap();
            assert_eq!(replacement.refresh_owner,RefreshOwner::Fyagent);
            assert!(replacement.secret_handle.secret_ref()!=first.secret_handle.secret_ref());
            assert!(recovered.admitted_bundle(&replacement).is_ok());
        }
    }

    #[test]
    fn opencode_overview_observes_auth_json_without_leaking_tokens() {
        let (service, dir) = service_with_memory();
        let path = dir.path().join("opencode-data").join("auth.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "openai": {
                    "type": "oauth",
                    "refresh": "rt-secret",
                    "access": "at-secret",
                    "expires": 9
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let overview = service.overview();
        let opencode = overview
            .connections
            .iter()
            .filter(|row| row.consumer == ManagedAuthConsumer::Opencode)
            .collect::<Vec<_>>();
        assert_eq!(opencode.len(), 3);
        assert!(opencode.iter().any(|row| {
            row.provider == Some(ManagedAuthProvider::Openai)
                && row.auth_status == ManagedAuthConnectionState::Connected
        }));
        let text = serde_json::to_string(&overview)
            .unwrap()
            .to_ascii_lowercase();
        assert!(!text.contains("rt-secret"));
        assert!(!text.contains("at-secret"));
        assert!(!text.contains("auth.json"));
    }

    #[test]
    #[serial_test::serial]
    fn opencode_oversized_grant_is_rejected_before_secret_write() {
        let (service, dir, backend) = service_with_shared_memory();
        let _home = TestHome::set(dir.path());
        let mut input = opencode_input("opencode-oversized-grant");
        input.access_token = Some(Zeroizing::new(
            "a".repeat(crate::services::secret::MAX_GRANT_BYTES + 1),
        ));

        // Size validation precedes both the OS claim lookup and SQLite admission.
        assert!(matches!(
            service.provision_legacy_credential(input),
            Err(ManagedAuthCoreError::CredentialTooLarge)
        ));
        let rows = service
            .repository
            .list_all_credentials()
            .expect("credentials after rejected save");
        assert!(
            rows.is_empty(),
            "invalid grants must not leave a provisioning row"
        );
        assert_eq!(backend.operation_count(), 0, "no secret backend operations");
        assert!(!service.opencode_auth_path().exists());
    }

    #[test]
    #[serial_test::serial]
    fn connection_preview_cannot_apply_a_reauthenticated_target() {
        let (service, dir) = service_with_memory();
        let _home = TestHome::set(dir.path());
        let previous = service
            .provision_legacy_credential(opencode_input("preview"))
            .unwrap();
        let connection = service
            .overview()
            .connections
            .into_iter()
            .find(|c| {
                c.consumer == ManagedAuthConsumer::Opencode
                    && c.provider == Some(ManagedAuthProvider::Openai)
            })
            .unwrap();
        let request = ManagedAuthConnectionActionRequest {
            connection_id: connection.connection_id,
            expected_revision: connection.revision,
            account_id: Some(previous.identity_id.clone()),
            action: ManagedAuthConnectionAction::ConnectAccount,
        };
        let preview = service.preview_connection_action(&request).unwrap();
        let mut changed = opencode_input("preview");
        changed.refresh_token = Some(Zeroizing::new("new-synthetic".into()));
        service
            .provision_confirmed_grant(Some(&previous), changed)
            .unwrap();
        assert!(service
            .apply_connection_action(&request, Some(&preview.preview_id))
            .is_err());
        assert!(!service.opencode_auth_path().exists());
    }

    #[test]
    #[serial_test::serial]
    fn opencode_connect_projects_independent_session_and_rejects_proxy_lineage() {
        let (service, dir) = service_with_memory();
        let _home = TestHome::set(dir.path());
        let proxy = service
            .provision_legacy_credential(sample_input("proxy-lineage", "refresh-value", true))
            .expect("proxy");
        let independent = service
            .provision_legacy_credential(opencode_input("opencode-session"))
            .expect("opencode");
        let overview = service.overview();
        let openai = overview
            .connections
            .iter()
            .find(|row| {
                row.consumer == ManagedAuthConsumer::Opencode
                    && row.provider == Some(ManagedAuthProvider::Openai)
            })
            .expect("openai slot");
        let proxy_err = service
            .preview_connection_action(&ManagedAuthConnectionActionRequest {
                connection_id: openai.connection_id.clone(),
                expected_revision: openai.revision.clone(),
                action: ManagedAuthConnectionAction::ConnectAccount,
                account_id: Some(proxy.identity_id.clone()),
            })
            .expect_err("proxy lineage");
        assert_eq!(
            proxy_err.reason_code,
            ManagedAuthReasonCode::ProviderNotSupported
        );
        assert!(!dir.path().join("opencode-data").join("auth.json").exists());

        let mut copilot_input = sample_input("copilot-lineage", "copilot-refresh", false);
        copilot_input.migration_id = None;
        copilot_input.provider = ManagedAuthProvider::GithubCopilot;
        copilot_input.purpose = CredentialPurpose::Copilot;
        copilot_input.consumer = Some(ManagedAuthConsumer::FyagentProxy);
        copilot_input.provider_subject = "github-copilot-user".to_string();
        copilot_input.login = "copilot@example.com".to_string();
        let copilot = service
            .provision_legacy_credential(copilot_input)
            .expect("copilot");
        let github = overview
            .connections
            .iter()
            .find(|row| {
                row.consumer == ManagedAuthConsumer::Opencode
                    && row.provider == Some(ManagedAuthProvider::GithubCopilot)
            })
            .expect("github slot");
        let copilot_err = service
            .preview_connection_action(&ManagedAuthConnectionActionRequest {
                connection_id: github.connection_id.clone(),
                expected_revision: github.revision.clone(),
                action: ManagedAuthConnectionAction::ConnectAccount,
                account_id: Some(copilot.identity_id.clone()),
            })
            .expect_err("copilot lineage");
        assert_eq!(
            copilot_err.reason_code,
            ManagedAuthReasonCode::ProviderNotSupported
        );

        let request = ManagedAuthConnectionActionRequest {
            connection_id: openai.connection_id.clone(),
            expected_revision: openai.revision.clone(),
            action: ManagedAuthConnectionAction::ConnectAccount,
            account_id: Some(independent.identity_id.clone()),
        };
        assert!(service.apply_connection_action(&request, None).is_err());
        assert!(!dir.path().join("opencode-data").join("auth.json").exists());
        let preview = service
            .preview_connection_action(&request)
            .expect("preview");
        assert_eq!(preview.write_targets.len(), 1);
        assert!(preview.write_targets[0].path.ends_with("auth.json"));
        assert!(preview.write_targets[0].backup_path.is_none());
        assert!(!dir.path().join("opencode-data").join("auth.json").exists());
        let result = service
            .apply_connection_action(&request, Some(&preview.preview_id))
            .expect("project");
        assert!(service
            .apply_connection_action(&request, Some(&preview.preview_id))
            .is_err());
        assert_eq!(result.outcome, ManagedAuthMutationOutcome::Completed);
        assert!(result
            .pending_restart_consumers
            .contains(&ManagedAuthConsumer::Opencode));
        let raw: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.path().join("opencode-data").join("auth.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(raw["openai"]["type"], "oauth");
        assert_eq!(raw["openai"]["refresh"], "rt-opencode");
        let owner = service
            .repository
            .get_credential(&independent.credential_id)
            .unwrap()
            .unwrap()
            .refresh_owner;
        assert_eq!(owner, RefreshOwner::Opencode);
        let committed = service
            .repository
            .get_credential(&independent.credential_id)
            .unwrap()
            .unwrap();
        fence::require(&service.secrets, &committed, GrantState::Active)
            .expect("native ownership and durable authority must agree");
        assert!(service.admitted_bundle(&independent).is_err());
        let openai = result
            .overview
            .connections
            .iter()
            .find(|row| {
                row.consumer == ManagedAuthConsumer::Opencode
                    && row.provider == Some(ManagedAuthProvider::Openai)
            })
            .expect("projected");
        assert!(openai.pending_restart);
        assert_eq!(
            openai.auth_status,
            ManagedAuthConnectionState::PendingRestart
        );
        assert!(openai
            .reason_codes
            .contains(&ManagedAuthReasonCode::PendingRestart));
        assert!(!openai
            .reason_codes
            .contains(&ManagedAuthReasonCode::NativeProjectionUnavailable));
        let text = serde_json::to_string(&result.overview)
            .unwrap()
            .to_ascii_lowercase();
        assert!(!text.contains("rt-opencode"));
    }

    #[test]
    fn secret_missing_account_removal_waits_for_durable_tombstone() {
        let (service, _dir, backend) = service_with_shared_memory();
        service
            .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
            .expect("provision first");
        service
            .provision_legacy_credential(sample_input(
                "legacy-credential-2",
                "refresh-value-2",
                false,
            ))
            .expect("provision second");
        let rows = service.repository.list_all_credentials().expect("rows");
        assert_eq!(rows.len(), 2);
        let now = chrono::Utc::now().timestamp();
        for row in &rows {
            service
                .repository
                .set_status(
                    &row.credential.credential_id,
                    CredentialStatus::SecretMissing,
                    now,
                )
                .expect("mark missing");
        }
        backend.set_mode(MemoryFailureMode::Denied);
        let account = service
            .overview()
            .accounts
            .into_iter()
            .find(|account| account.login == "person@example.com")
            .expect("account");
        let preview = service
            .preview_account_removal(&account.account_id, &account.revision)
            .expect("preview");
        let denied = service.remove_account(
            &preview.preview_id,
            &account.account_id,
            &preview.expected_revision,
        );
        assert!(matches!(
            denied,
            Err(ManagedAuthCoreError::SecretUnavailable)
        ));
        assert!(!service
            .repository
            .list_all_credentials()
            .unwrap()
            .is_empty());
        backend.set_mode(MemoryFailureMode::Healthy);
        let result = service
            .remove_account(
                &preview.preview_id,
                &account.account_id,
                &preview.expected_revision,
            )
            .expect("can finish after unlocking the vault");
        assert_eq!(result.outcome, ManagedAuthMutationOutcome::Completed);
        assert!(result.overview.accounts.is_empty());
        assert!(service
            .repository
            .list_all_credentials()
            .expect("rows")
            .is_empty());
    }

    #[test]
    fn migration_blocked_account_removal_waits_for_durable_tombstone() {
        let (service, _dir, backend) = service_with_shared_memory();
        service
            .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
            .expect("provision");
        let rows = service.repository.list_all_credentials().expect("rows");
        let now = chrono::Utc::now().timestamp();
        service
            .repository
            .set_status(
                &rows[0].credential.credential_id,
                CredentialStatus::MigrationBlocked,
                now,
            )
            .expect("mark blocked");
        backend.set_mode(MemoryFailureMode::Denied);
        let account = service
            .overview()
            .accounts
            .into_iter()
            .next()
            .expect("account");
        assert_eq!(account.health, ManagedAuthHealth::MigrationBlocked);
        assert!(account
            .allowed_actions
            .contains(&ManagedAuthAccountAction::Remove));
        let preview = service
            .preview_account_removal(&account.account_id, &account.revision)
            .expect("preview");
        let denied = service.remove_account(
            &preview.preview_id,
            &account.account_id,
            &preview.expected_revision,
        );
        assert!(matches!(
            denied,
            Err(ManagedAuthCoreError::SecretUnavailable)
        ));
        assert!(!service
            .repository
            .list_all_credentials()
            .unwrap()
            .is_empty());
        backend.set_mode(MemoryFailureMode::Healthy);
        let result = service
            .remove_account(
                &preview.preview_id,
                &account.account_id,
                &preview.expected_revision,
            )
            .expect("can finish after unlocking the vault");
        assert_eq!(result.outcome, ManagedAuthMutationOutcome::Completed);
        assert!(result.overview.accounts.is_empty());
    }

    #[test]
    fn ready_account_stays_when_vault_delete_is_denied() {
        let (service, _dir, backend) = service_with_shared_memory();
        service
            .provision_legacy_credential(sample_input("legacy-credential", "refresh-value", true))
            .expect("provision");
        backend.set_mode(MemoryFailureMode::Denied);
        let account = service
            .overview()
            .accounts
            .into_iter()
            .next()
            .expect("account");
        let preview = service
            .preview_account_removal(&account.account_id, &account.revision)
            .expect("preview");
        let error = service
            .remove_account(
                &preview.preview_id,
                &account.account_id,
                &preview.expected_revision,
            )
            .expect_err("authoritative credential must stay");
        assert!(matches!(error, ManagedAuthCoreError::SecretUnavailable));
        assert_eq!(service.overview().accounts.len(), 1);
        assert_eq!(
            service
                .repository
                .list_all_credentials()
                .expect("rows")
                .len(),
            1
        );
    }

    #[test]
    #[serial_test::serial]
    fn opencode_switch_marks_outgoing_account_requires_reauth_and_blocks_detached_quota_read() {
        let (raw_service, dir) = service_with_memory();
        let service = Arc::new(raw_service);
        let _home = TestHome::set(dir.path());

        let mut first_input = opencode_input("opencode-a");
        first_input.provider_subject = "opencode-subject-a".to_string();
        first_input.login = "opencode-a@example.com".to_string();
        first_input.access_expires_at = Some(chrono::Utc::now().timestamp() + 3600);
        let first = service
            .provision_legacy_credential(first_input)
            .expect("first opencode");

        let mut second_input = opencode_input("opencode-b");
        second_input.provider_subject = "opencode-subject-b".to_string();
        second_input.login = "opencode-b@example.com".to_string();
        second_input.access_token = Some(Zeroizing::new("at-opencode-b".to_string()));
        second_input.refresh_token = Some(Zeroizing::new("rt-opencode-b".to_string()));
        second_input.access_expires_at = Some(chrono::Utc::now().timestamp() + 3600);
        let second = service
            .provision_legacy_credential(second_input)
            .expect("second opencode");

        let initial_overview = service.overview();
        let openai_slot = initial_overview
            .connections
            .iter()
            .find(|row| {
                row.consumer == ManagedAuthConsumer::Opencode
                    && row.provider == Some(ManagedAuthProvider::Openai)
            })
            .expect("openai slot");
        let connect_req = ManagedAuthConnectionActionRequest {
            connection_id: openai_slot.connection_id.clone(),
            expected_revision: openai_slot.revision.clone(),
            action: ManagedAuthConnectionAction::ConnectAccount,
            account_id: Some(first.identity_id.clone()),
        };
        let connect_preview = service
            .preview_connection_action(&connect_req)
            .expect("connect preview");
        service
            .apply_connection_action(&connect_req, Some(&connect_preview.preview_id))
            .expect("connect first");

        let after_connect = service.overview();
        let active_first = after_connect
            .accounts
            .iter()
            .find(|account| account.account_id == first.identity_id)
            .expect("active first summary");
        assert_eq!(active_first.health, ManagedAuthHealth::Ready);
        assert!(active_first.reauth_consumers.is_empty());
        assert!(!active_first
            .allowed_actions
            .contains(&ManagedAuthAccountAction::Reauthenticate));
        assert!(!active_first
            .allowed_actions
            .contains(&ManagedAuthAccountAction::SetDefault));

        let blocked_reauth = service
            .start_login(StartManagedAuthLoginRequest {
                provider: ManagedAuthProvider::Openai,
                method: ManagedAuthLoginMethod::DeviceCode,
                purpose: ManagedAuthLoginPurpose::Reauthenticate,
                consumer: Some(ManagedAuthConsumer::Opencode),
                account_id: Some(first.identity_id.clone()),
            })
            .expect_err("active native-owned session must fail before spawning OAuth");
        assert_eq!(
            blocked_reauth.reason_code,
            ManagedAuthReasonCode::OperationConflict
        );
        assert!(service.overview().active_sessions.is_empty());

        let connected_slot = after_connect
            .connections
            .iter()
            .find(|row| row.connection_id == openai_slot.connection_id)
            .expect("connected slot");
        let switch_req = ManagedAuthConnectionActionRequest {
            connection_id: connected_slot.connection_id.clone(),
            expected_revision: connected_slot.revision.clone(),
            action: ManagedAuthConnectionAction::SwitchAccount,
            account_id: Some(second.identity_id.clone()),
        };
        let switch_preview = service
            .preview_connection_action(&switch_req)
            .expect("switch preview");
        service
            .apply_connection_action(&switch_req, Some(&switch_preview.preview_id))
            .expect("switch to second");

        let stored_first = service
            .repository
            .get_credential(&first.credential_id)
            .expect("query first")
            .expect("first present");
        assert!(service.detached_opencode(&stored_first));

        let after_switch = service.overview();
        let outgoing_summary = after_switch
            .accounts
            .iter()
            .find(|account| account.account_id == first.identity_id)
            .expect("outgoing first summary");
        assert_eq!(outgoing_summary.health, ManagedAuthHealth::RequiresReauth);
        assert!(outgoing_summary
            .reason_codes
            .contains(&ManagedAuthReasonCode::RequiresReauth));
        assert_eq!(
            outgoing_summary.reauth_consumers,
            vec![ManagedAuthConsumer::Opencode]
        );
        assert!(outgoing_summary
            .allowed_actions
            .contains(&ManagedAuthAccountAction::Reauthenticate));

        let first_rows = service
            .credentials_for_account(&first.identity_id)
            .expect("first rows");
        assert!(matches!(
            service.read_native_quota_access(&first_rows, ManagedAuthProvider::Openai),
            Err(NativeQuotaRead::Missing)
        ));

        let mut reauth_req = StartManagedAuthLoginRequest {
            provider: ManagedAuthProvider::Openai,
            method: ManagedAuthLoginMethod::DeviceCode,
            purpose: ManagedAuthLoginPurpose::Reauthenticate,
            consumer: None,
            account_id: Some(first.identity_id.clone()),
        };
        service
            .resolve_login_consumer(&mut reauth_req)
            .expect("detached opencode resolves for reauth");
        assert_eq!(reauth_req.consumer, Some(ManagedAuthConsumer::Opencode));
    }

    #[test]
    fn multi_credential_account_set_default_targets_proxy_grant_without_dual_defaults_or_stale_revision(
    ) {
        let (service, _dir) = service_with_memory();
        let mut default_a = sample_input("proxy-a", "refresh-a", true);
        default_a.migration_id = None;
        default_a.provider_subject = "workspace-a".to_string();
        default_a.login = "account-a@example.com".to_string();
        let cred_a = service
            .provision_legacy_credential(default_a)
            .expect("provision account A");

        let mut proxy_b_input = sample_input("proxy-b", "refresh-proxy-b", false);
        proxy_b_input.migration_id = None;
        proxy_b_input.provider_subject = "workspace-b".to_string();
        proxy_b_input.provider_tenant = "member-b".to_string();
        proxy_b_input.login = "account-b@example.com".to_string();
        proxy_b_input.authenticated_at = 1_700_000_000;
        let proxy_b = service
            .provision_legacy_credential(proxy_b_input)
            .expect("provision account B proxy");

        let mut codex_b_input = sample_input("codex-b", "refresh-codex-b", false);
        codex_b_input.migration_id = None;
        codex_b_input.purpose = CredentialPurpose::CodexNative;
        codex_b_input.consumer = Some(ManagedAuthConsumer::Codex);
        codex_b_input.provider_subject = "workspace-b".to_string();
        codex_b_input.provider_tenant = "member-b".to_string();
        codex_b_input.login = "account-b@example.com".to_string();
        codex_b_input.authenticated_at = 1_700_000_100;
        service
            .provision_legacy_credential(codex_b_input)
            .expect("provision account B newer codex sibling");

        let before = service.overview();
        let summary_b = before
            .accounts
            .iter()
            .find(|account| account.account_id == proxy_b.identity_id)
            .expect("account B summary");
        assert!(!summary_b.is_default);
        assert!(summary_b
            .allowed_actions
            .contains(&ManagedAuthAccountAction::SetDefault));

        service
            .set_default_account(&summary_b.account_id, &summary_b.revision)
            .expect("set default on multi-credential account");

        assert_eq!(
            service
                .repository
                .get_default(
                    ManagedAuthProvider::Openai,
                    CredentialPurpose::ProxyUpstream,
                    Some(ManagedAuthConsumer::FyagentProxy),
                )
                .expect("proxy default"),
            Some(proxy_b.credential_id)
        );
        assert_eq!(
            service
                .repository
                .get_default(
                    ManagedAuthProvider::Openai,
                    CredentialPurpose::CodexNative,
                    Some(ManagedAuthConsumer::Codex),
                )
                .expect("codex default must stay empty"),
            None
        );

        let after = service.overview();
        let default_accounts: Vec<&str> = after
            .accounts
            .iter()
            .filter(|account| account.is_default)
            .map(|account| account.account_id.as_str())
            .collect();
        assert_eq!(default_accounts, vec![proxy_b.identity_id.as_str()]);
        assert_ne!(cred_a.identity_id, proxy_b.identity_id);

        let updated_b = after
            .accounts
            .iter()
            .find(|account| account.account_id == proxy_b.identity_id)
            .expect("updated account B");
        service
            .preview_account_removal(&updated_b.account_id, &updated_b.revision)
            .expect("removal preview uses matching multi-credential revision");
    }
}
