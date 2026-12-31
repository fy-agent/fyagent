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
        let Some(selected) = rows
            .iter()
            .find(|row| row.credential.status == CredentialStatus::Ready)
        else {
            return Err(ManagedAuthCoreError::NotFound);
        };
        if account_revision(selected) != expected_revision {
            return Err(ManagedAuthCoreError::Stale);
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
        let Some(selected) = rows.first() else {
            return Err(ManagedAuthCoreError::NotFound);
        };
        let actual_revision = account_revision(selected);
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
    let mut allowed_actions = Vec::new();
    if health == ManagedAuthHealth::Ready {
        allowed_actions.push(ManagedAuthAccountAction::Reauthenticate);
        allowed_actions.push(ManagedAuthAccountAction::SetDefault);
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
        revision: account_revision(row),
        provider: row.identity.provider,
        login,
        display_name: row
            .identity
            .display_name
            .clone()
            .filter(|name| !private_label(name)),
        health,
        is_default: siblings.iter().any(|item| item.is_default),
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
mod tests;
