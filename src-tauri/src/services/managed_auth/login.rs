//! Backend-owned OpenAI login workers.

use std::io::ErrorKind;
use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use zeroize::Zeroizing;

use super::consumers::codex::{
    file_projection_enabled, live_codex_requires_restart_for_app, restore_unofficial_codex_selector,
};
use super::core::{stable_connection_id, ConnectionStatus};
use super::login_sessions::{map_openai_reason, LoginSessionHandle};
use super::migration::LegacyCredentialInput;
use super::providers::openai::{
    accept_one_callback, bind_registered_loopback, build_authorize_url,
    exchange_authorization_code, extract_identity, generate_pkce, generate_state,
    loopback_redirect_uri, open_system_browser, poll_device_authorization, request_device_usercode,
    CallbackDecision, LoopbackBindOutcome, OpenAiOAuthEndpoints, OpenAiOAuthError, PkceCodes,
    LOOPBACK_FALLBACK_PORT, OPENAI_DEVICE_VERIFICATION_URL,
};
use super::{
    CredentialPurpose, CredentialStatus, CredentialWithIdentity, ManagedAuthConsumer,
    ManagedAuthCoreError, ManagedAuthErrorDto, ManagedAuthLoginMethod, ManagedAuthLoginPurpose,
    ManagedAuthLoginSessionSnapshot, ManagedAuthLoginStage, ManagedAuthMutationOutcome,
    ManagedAuthMutationResult, ManagedAuthProvider, ManagedAuthReasonCode, RefreshOwner,
    StartManagedAuthLoginRequest,
};
use crate::services::secret::SecretBackend;

use super::service::ManagedAuthService;

#[derive(Clone)]
pub(crate) struct LoginHooks {
    pub endpoints: OpenAiOAuthEndpoints,
    pub open_browser: fn(&str) -> Result<(), ErrorKind>,
    pub occupy_preferred: bool,
    pub occupy_fallback: bool,
    pub bind_ephemeral: bool,
    pub fixed_state: Option<String>,
    pub fixed_pkce: Option<PkceCodes>,
    pub bound_port: std::sync::Arc<std::sync::Mutex<Option<u16>>>,
    pub open_count: Arc<AtomicU32>,
}

impl Default for LoginHooks {
    fn default() -> Self {
        Self {
            endpoints: OpenAiOAuthEndpoints::production(),
            open_browser: open_system_browser,
            occupy_preferred: false,
            occupy_fallback: false,
            bind_ephemeral: false,
            fixed_state: None,
            fixed_pkce: None,
            bound_port: std::sync::Arc::new(std::sync::Mutex::new(None)),
            open_count: Arc::new(AtomicU32::new(0)),
        }
    }
}

impl<B> ManagedAuthService<B>
where
    B: SecretBackend + 'static,
{
    pub(crate) fn start_login(
        self: &Arc<Self>,
        request: StartManagedAuthLoginRequest,
    ) -> Result<ManagedAuthLoginSessionSnapshot, ManagedAuthErrorDto> {
        request.validate()?;
        let mut request = request;
        self.resolve_login_consumer(&mut request)?;
        if request.provider == ManagedAuthProvider::Xai {
            return self.start_xai_login(request);
        }
        if request.provider != ManagedAuthProvider::Openai {
            return Err(ManagedAuthErrorDto::from_reason(
                ManagedAuthReasonCode::ProviderNotSupported,
            ));
        }
        let fail = self.fail_closed_snapshot();
        if fail.secret_unavailable {
            return Err(ManagedAuthErrorDto::from_reason(
                ManagedAuthReasonCode::SecretUnavailable,
            ));
        }
        if fail.migration_blocked {
            return Err(ManagedAuthErrorDto::from_reason(
                ManagedAuthReasonCode::MigrationBlocked,
            ));
        }
        let mut method = request.method;
        let loopback_busy =
            method == ManagedAuthLoginMethod::BrowserLoopback && self.loopback_both_busy();
        if loopback_busy {
            method = ManagedAuthLoginMethod::DeviceCode;
        }
        let (snapshot, handle) = self.login_sessions.create(
            &request,
            method,
            ManagedAuthLoginStage::Preparing,
            None,
            None,
            None,
            None,
        )?;
        self.spawn_login(request, method, handle);
        Ok(snapshot)
    }

    pub(crate) fn get_login_session(
        &self,
        session_id: &str,
    ) -> Result<ManagedAuthLoginSessionSnapshot, ManagedAuthErrorDto> {
        self.login_sessions.get(session_id)
    }

    pub(crate) fn confirm_login(
        &self,
        session_id: &str,
        confirmation_id: &str,
    ) -> Result<ManagedAuthLoginSessionSnapshot, ManagedAuthErrorDto> {
        self.login_sessions
            .confirm_review(session_id, confirmation_id)
    }

    pub(crate) fn cancel_login(
        &self,
        session_id: &str,
    ) -> Result<ManagedAuthLoginSessionSnapshot, ManagedAuthErrorDto> {
        self.login_sessions.cancel(session_id)
    }

    pub(crate) fn reopen_login(
        &self,
        session_id: &str,
    ) -> Result<ManagedAuthLoginSessionSnapshot, ManagedAuthErrorDto> {
        let snapshot = self.login_sessions.get(session_id)?;
        if snapshot.terminal {
            return Ok(snapshot);
        }
        if let Some(url) = self.login_sessions.reopen_target(session_id)? {
            let hooks = self.login_hooks();
            if (hooks.open_browser)(&url).is_ok() {
                hooks.open_count.fetch_add(1, AtomicOrdering::SeqCst);
            }
        }
        self.login_sessions.get(session_id)
    }

    pub(crate) fn switch_login_method(
        self: &Arc<Self>,
        session_id: &str,
        method: ManagedAuthLoginMethod,
    ) -> Result<ManagedAuthLoginSessionSnapshot, ManagedAuthErrorDto> {
        if method != ManagedAuthLoginMethod::DeviceCode {
            return Err(ManagedAuthErrorDto::invalid_request());
        }
        let current = self.login_sessions.get(session_id)?;
        if current.terminal
            || current.provider != ManagedAuthProvider::Openai
            || current.method != ManagedAuthLoginMethod::BrowserLoopback
        {
            return Err(ManagedAuthErrorDto::invalid_request());
        }
        let generation = self.login_sessions.bump_generation(session_id)?;
        let snapshot = self.login_sessions.update(session_id, generation, |item| {
            item.method = ManagedAuthLoginMethod::DeviceCode;
            item.stage = ManagedAuthLoginStage::Preparing;
            item.user_code = None;
            item.verification_uri = None;
            item.expires_at = None;
            item.reason_code = None;
        })?;
        let request = StartManagedAuthLoginRequest {
            provider: current.provider,
            purpose: current.purpose,
            consumer: current.consumer,
            method: ManagedAuthLoginMethod::DeviceCode,
            account_id: current.account_id.clone(),
        };
        let handle = self.login_sessions.handle_for(session_id, generation)?;
        self.spawn_login(request, ManagedAuthLoginMethod::DeviceCode, handle);
        Ok(snapshot)
    }

    pub(super) fn apply_prepared_connection_action(
        &self,
        request: &super::ManagedAuthConnectionActionRequest,
        target_revision: Option<&str>,
    ) -> Result<ManagedAuthMutationResult, ManagedAuthErrorDto> {
        let grok_slot = stable_connection_id(ManagedAuthConsumer::Grokbuild, "", "xai");
        if super::consumers::opencode::slot_for_connection_id(&request.connection_id).is_some() {
            return self.apply_opencode_connection_action(request, target_revision);
        }
        if request.connection_id == grok_slot
            || self
                .repository
                .list_connections()
                .ok()
                .into_iter()
                .flatten()
                .any(|row| {
                    row.connection_id == request.connection_id
                        && row.consumer == ManagedAuthConsumer::Grokbuild
                })
        {
            return self.apply_grok_connection_action(request, target_revision);
        }
        let _guard = matches!(
            request.action,
            super::ManagedAuthConnectionAction::Disconnect
                | super::ManagedAuthConnectionAction::Restart
        )
        .then(|| {
            self.guard_codex_mutation()
                .map_err(ManagedAuthErrorDto::from_reason)
        })
        .transpose()?;
        match request.action {
            super::ManagedAuthConnectionAction::Refresh => {
                self.recover_codex_handoff()
                    .map_err(ManagedAuthErrorDto::from_reason)?;
                Ok(self.mutation_result(ManagedAuthMutationOutcome::Completed, None))
            }
            super::ManagedAuthConnectionAction::Disconnect => {
                let rows = self
                    .repository
                    .list_connections()
                    .map_err(ManagedAuthErrorDto::from_core)?;
                let is_codex = rows.iter().any(|row| {
                    row.connection_id == request.connection_id
                        && row.consumer == ManagedAuthConsumer::Codex
                }) || request.connection_id
                    == stable_connection_id(ManagedAuthConsumer::Codex, "", "openai");
                let restored = if is_codex {
                    restore_unofficial_codex_selector(
                        &self.codex_home(),
                        &request.expected_revision,
                    )
                    .map_err(ManagedAuthErrorDto::from_reason)?
                } else {
                    false
                };
                let was_pending = rows
                    .iter()
                    .any(|row| row.connection_id == request.connection_id && row.pending_restart);
                let pending_restart = (restored || was_pending)
                    && self
                        .with_app_state(live_codex_requires_restart_for_app)
                        .unwrap_or(true);
                if let Some(connection) = rows
                    .into_iter()
                    .find(|row| row.connection_id == request.connection_id)
                {
                    let mut cleared = connection;
                    cleared.credential_id = None;
                    cleared.status = ConnectionStatus::Disconnected;
                    cleared.pending_restart = pending_restart;
                    cleared.updated_at = chrono::Utc::now().timestamp();
                    self.repository
                        .upsert_connection(&cleared)
                        .map_err(ManagedAuthErrorDto::from_core)?;
                }
                Ok(self.mutation_result(
                    if pending_restart {
                        ManagedAuthMutationOutcome::Partial
                    } else {
                        ManagedAuthMutationOutcome::Completed
                    },
                    pending_restart.then_some(ManagedAuthReasonCode::PendingRestart),
                ))
            }
            super::ManagedAuthConnectionAction::AdoptExternal
            | super::ManagedAuthConnectionAction::ReapplyAccount => {
                let proof = target_revision.ok_or_else(ManagedAuthErrorDto::invalid_request)?;
                let result = self
                    .with_app_state(|state| {
                        let _guard = futures::executor::block_on(
                            state
                                .proxy_service
                                .lock_switch_for_app(crate::app_config::AppType::Codex.as_str()),
                        );
                        self.resolve_external_codex(request, proof, || {
                            live_codex_requires_restart_for_app(state)
                        })
                    })
                    .ok_or_else(|| {
                        ManagedAuthErrorDto::with_reason(
                            ManagedAuthReasonCode::ConnectionUnavailable,
                        )
                    })?
                    .map_err(ManagedAuthErrorDto::with_reason)?;
                Ok(match result {
                    Some(receipt) => self.mutation_result(receipt.outcome, receipt.reason),
                    None => self.mutation_result(ManagedAuthMutationOutcome::Completed, None),
                })
            }
            super::ManagedAuthConnectionAction::ConnectAccount
            | super::ManagedAuthConnectionAction::SwitchAccount => {
                self.apply_codex_official_projection(request, target_revision)
            }
            super::ManagedAuthConnectionAction::Restart => {
                let mut connection = self
                    .repository
                    .list_connections()
                    .map_err(ManagedAuthErrorDto::from_core)?
                    .into_iter()
                    .find(|row| {
                        row.connection_id == request.connection_id
                            && row.consumer == ManagedAuthConsumer::Codex
                            && row.pending_restart
                    })
                    .ok_or_else(|| {
                        ManagedAuthErrorDto::from_reason(
                            ManagedAuthReasonCode::ConnectionUnavailable,
                        )
                    })?;
                if self
                    .with_app_state(live_codex_requires_restart_for_app)
                    .unwrap_or(true)
                {
                    return Ok(self.mutation_result(
                        ManagedAuthMutationOutcome::Partial,
                        Some(ManagedAuthReasonCode::PendingRestart),
                    ));
                }
                let live = super::consumers::codex::observe_codex_home(&self.codex_home());
                if live.connection_revision() != request.expected_revision {
                    return Err(ManagedAuthErrorDto::from_reason(
                        ManagedAuthReasonCode::ExternalChangeDetected,
                    ));
                }
                connection.pending_restart = false;
                connection.status = if connection.credential_id.is_some() {
                    ConnectionStatus::Checking
                } else {
                    ConnectionStatus::Disconnected
                };
                connection.updated_at = chrono::Utc::now().timestamp();
                self.repository
                    .upsert_connection(&connection)
                    .map_err(ManagedAuthErrorDto::from_core)?;
                Ok(self.mutation_result(
                    if connection.credential_id.is_some() {
                        ManagedAuthMutationOutcome::Partial
                    } else {
                        ManagedAuthMutationOutcome::Completed
                    },
                    connection
                        .credential_id
                        .as_ref()
                        .map(|_| ManagedAuthReasonCode::PartialCompletion),
                ))
            }
            _ => Err(ManagedAuthErrorDto::from_reason(
                ManagedAuthReasonCode::ProviderNotSupported,
            )),
        }
    }

    fn apply_codex_official_projection(
        &self,
        request: &super::ManagedAuthConnectionActionRequest,
        target_revision: Option<&str>,
    ) -> Result<ManagedAuthMutationResult, ManagedAuthErrorDto> {
        let selected = self.resolve_codex_target_account(request)?.ok_or_else(|| {
            ManagedAuthErrorDto::from_reason(ManagedAuthReasonCode::TargetSelectionRequired)
        })?;
        if target_revision != Some(super::service::account_revision(&selected).as_str()) {
            return Err(ManagedAuthErrorDto::with_reason(
                ManagedAuthReasonCode::TargetChanged,
            ));
        }
        if !file_projection_enabled() {
            return Err(ManagedAuthErrorDto::from_reason(
                ManagedAuthReasonCode::NativeProjectionUnavailable,
            ));
        }
        let Some(app_state_result) = self.with_app_state(|app_state| {
            let _guard = futures::executor::block_on(
                app_state
                    .proxy_service
                    .lock_switch_for_app(crate::app_config::AppType::Codex.as_str()),
            );
            self.apply_codex_handoff(&selected, &request.expected_revision, || {
                live_codex_requires_restart_for_app(app_state)
            })
        }) else {
            return Err(ManagedAuthErrorDto::from_reason(
                ManagedAuthReasonCode::ConnectionUnavailable,
            ));
        };
        let outcome = app_state_result.map_err(ManagedAuthErrorDto::from_reason)?;
        Ok(self.mutation_result(outcome.outcome, outcome.reason))
    }

    fn resolve_codex_target_account(
        &self,
        request: &super::ManagedAuthConnectionActionRequest,
    ) -> Result<Option<CredentialWithIdentity>, ManagedAuthErrorDto> {
        if request.action == super::ManagedAuthConnectionAction::SwitchToOfficial {
            let connection = self
                .repository
                .list_connections()
                .map_err(ManagedAuthErrorDto::from_core)?
                .into_iter()
                .find(|row| row.connection_id == request.connection_id);
            let Some(credential_id) = connection.and_then(|row| row.credential_id) else {
                return Ok(None);
            };
            let rows = self
                .repository
                .list_all_credentials()
                .map_err(ManagedAuthErrorDto::from_core)?;
            return Ok(rows.into_iter().find(|row| {
                row.credential.credential_id == credential_id
                    && row.credential.purpose == CredentialPurpose::CodexNative
                    && row.credential.status == CredentialStatus::Ready
            }));
        }
        let account_id = request
            .account_id
            .as_deref()
            .ok_or_else(ManagedAuthErrorDto::invalid_request)?;
        let rows = self
            .credentials_for_account(account_id)
            .map_err(ManagedAuthErrorDto::from_core)?;
        Ok(rows.into_iter().find(|row| {
            row.credential.purpose == CredentialPurpose::CodexNative
                && row.credential.status == CredentialStatus::Ready
        }))
    }

    fn spawn_login(
        self: &Arc<Self>,
        request: StartManagedAuthLoginRequest,
        method: ManagedAuthLoginMethod,
        handle: LoginSessionHandle,
    ) {
        let service = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let result = match method {
                ManagedAuthLoginMethod::BrowserLoopback => {
                    service.run_browser_login(&request, &handle).await
                }
                ManagedAuthLoginMethod::DeviceCode => {
                    service.run_device_login(&request, &handle).await
                }
            };
            if !handle.is_current() {
                return;
            }
            if let Err((stage, reason)) = result {
                let _ = service.login_sessions.finish(
                    &handle.session_id,
                    handle.generation,
                    stage,
                    Some(reason),
                    None,
                    None,
                );
            }
        });
    }

    async fn run_browser_login(
        &self,
        request: &StartManagedAuthLoginRequest,
        handle: &LoginSessionHandle,
    ) -> Result<(), (ManagedAuthLoginStage, ManagedAuthReasonCode)> {
        let hooks = self.login_hooks();
        self.set_stage(handle, ManagedAuthLoginStage::Preparing, None)?;
        let listener = match self.bind_loopback(&hooks) {
            Ok(listener) => listener,
            Err(LoopbackBindOutcome::BothBusy) => {
                return self.run_device_login(request, handle).await;
            }
        };
        let port = listener.port;
        *hooks
            .bound_port
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(port);
        let pkce = hooks.fixed_pkce.clone().unwrap_or_else(generate_pkce);
        let state = hooks.fixed_state.clone().unwrap_or_else(generate_state);
        let redirect_uri = loopback_redirect_uri(port);
        let authorize_url = build_authorize_url(&hooks.endpoints, &redirect_uri, &pkce, &state);
        self.login_sessions
            .set_reopen_target(&handle.session_id, handle.generation, authorize_url.clone())
            .map_err(|_| {
                (
                    ManagedAuthLoginStage::Cancelled,
                    ManagedAuthReasonCode::Cancelled,
                )
            })?;
        self.set_stage(handle, ManagedAuthLoginStage::OpeningBrowser, None)?;
        if (hooks.open_browser)(&authorize_url).is_err() {
            return Err((
                ManagedAuthLoginStage::Failed,
                ManagedAuthReasonCode::CallbackUnavailable,
            ));
        }
        hooks.open_count.fetch_add(1, AtomicOrdering::SeqCst);
        self.set_stage(handle, ManagedAuthLoginStage::AwaitingUser, None)?;
        let decision_res = accept_one_callback(
            listener,
            state,
            handle.generation,
            handle.expected_generation.clone(),
            handle.cancel.clone(),
        )
        .await;
        let decision = decision_res.map_err(map_openai_reason)?;
        if !handle.is_current() {
            return Err((
                ManagedAuthLoginStage::Cancelled,
                ManagedAuthReasonCode::Cancelled,
            ));
        }
        let code = match decision {
            CallbackDecision::Authorized { code } => code,
            CallbackDecision::Denied => {
                return Err((
                    ManagedAuthLoginStage::Cancelled,
                    ManagedAuthReasonCode::Cancelled,
                ));
            }
            CallbackDecision::Invalid => {
                return Err((
                    ManagedAuthLoginStage::Failed,
                    ManagedAuthReasonCode::CallbackUnavailable,
                ));
            }
        };
        self.set_stage(handle, ManagedAuthLoginStage::ExchangingCode, None)?;
        let grant = exchange_authorization_code(
            &hooks.endpoints,
            &code,
            &pkce.code_verifier,
            &redirect_uri,
        )
        .await
        .map_err(map_openai_reason)?;
        self.save_grant(request, handle, grant).await
    }

    async fn run_device_login(
        &self,
        request: &StartManagedAuthLoginRequest,
        handle: &LoginSessionHandle,
    ) -> Result<(), (ManagedAuthLoginStage, ManagedAuthReasonCode)> {
        let hooks = self.login_hooks();
        self.set_stage(handle, ManagedAuthLoginStage::Preparing, None)?;
        let grant = request_device_usercode(&hooks.endpoints)
            .await
            .map_err(map_openai_reason)?;
        if !handle.is_current() {
            return Err((
                ManagedAuthLoginStage::Cancelled,
                ManagedAuthReasonCode::Cancelled,
            ));
        }
        let expires_at = Utc::now()
            .checked_add_signed(chrono::TimeDelta::seconds(grant.expires_in as i64))
            .unwrap_or_else(Utc::now)
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        self.login_sessions
            .update(&handle.session_id, handle.generation, |snapshot| {
                snapshot.method = ManagedAuthLoginMethod::DeviceCode;
                snapshot.stage = ManagedAuthLoginStage::AwaitingUser;
                snapshot.user_code = Some(grant.user_code.clone());
                snapshot.verification_uri = Some(OPENAI_DEVICE_VERIFICATION_URL.to_string());
                snapshot.expires_at = Some(expires_at.clone());
                snapshot.reason_code = None;
            })
            .map_err(|_| {
                (
                    ManagedAuthLoginStage::Cancelled,
                    ManagedAuthReasonCode::Cancelled,
                )
            })?;
        let _ = self.login_sessions.set_reopen_target(
            &handle.session_id,
            handle.generation,
            OPENAI_DEVICE_VERIFICATION_URL.to_string(),
        );
        let deadline = Utc::now() + chrono::TimeDelta::seconds(grant.expires_in as i64);
        loop {
            if !handle.is_current() {
                return Err((
                    ManagedAuthLoginStage::Cancelled,
                    ManagedAuthReasonCode::Cancelled,
                ));
            }
            if Utc::now() >= deadline {
                return Err((
                    ManagedAuthLoginStage::Expired,
                    ManagedAuthReasonCode::DeviceCodeExpired,
                ));
            }
            match poll_device_authorization(
                &hooks.endpoints,
                &grant.device_auth_id,
                &grant.user_code,
            )
            .await
            {
                Ok((code, verifier)) => {
                    if !handle.is_current() {
                        return Err((
                            ManagedAuthLoginStage::Cancelled,
                            ManagedAuthReasonCode::Cancelled,
                        ));
                    }
                    self.set_stage(handle, ManagedAuthLoginStage::ExchangingCode, None)?;
                    let tokens = exchange_authorization_code(
                        &hooks.endpoints,
                        &code,
                        &verifier,
                        &hooks.endpoints.device_redirect_uri,
                    )
                    .await
                    .map_err(map_openai_reason)?;
                    return self.save_grant(request, handle, tokens).await;
                }
                Err(OpenAiOAuthError::AuthorizationPending) => {
                    tokio::time::sleep(Duration::from_secs(grant.interval.max(1))).await;
                }
                Err(OpenAiOAuthError::ExpiredToken) => {
                    return Err((
                        ManagedAuthLoginStage::Expired,
                        ManagedAuthReasonCode::DeviceCodeExpired,
                    ));
                }
                Err(error) => return Err(map_openai_reason(error)),
            }
        }
    }

    pub(super) fn check_login_target(
        &self,
        request: &StartManagedAuthLoginRequest,
        account: &str,
        purpose: CredentialPurpose,
        consumer: Option<ManagedAuthConsumer>,
    ) -> Result<(), (ManagedAuthLoginStage, ManagedAuthReasonCode)> {
        if request.purpose != ManagedAuthLoginPurpose::Reauthenticate {
            return Ok(());
        }
        let mismatch = (
            ManagedAuthLoginStage::Failed,
            ManagedAuthReasonCode::IdentityMismatch,
        );
        if request.account_id.as_deref() != Some(account) {
            return Err(mismatch);
        }
        let existing = self
            .credentials_for_account(account)
            .map_err(|_| mismatch)?;
        if !existing.iter().any(|row| {
            row.credential.provider == request.provider
                && row.credential.purpose == purpose
                && row.credential.consumer == consumer
        }) {
            return Err(mismatch);
        }
        Ok(())
    }

    async fn save_grant(
        &self,
        request: &StartManagedAuthLoginRequest,
        handle: &LoginSessionHandle,
        grant: super::providers::openai::OpenAiTokenGrant,
    ) -> Result<(), (ManagedAuthLoginStage, ManagedAuthReasonCode)> {
        if !handle.is_current() {
            return Err((
                ManagedAuthLoginStage::Cancelled,
                ManagedAuthReasonCode::Cancelled,
            ));
        }
        let issued_at = Utc::now().timestamp();
        let identity_res = extract_identity(&grant);
        let mut identity = identity_res.map_err(map_openai_reason)?;
        let verified = identity.tenant.starts_with("member-v2:");
        if !verified {
            identity.tenant = format!("unverified-v2:{}", uuid::Uuid::new_v4());
        }
        let (purpose, consumer) = purpose_for_login(request);
        if grant.access_token.trim().is_empty()
            || (purpose == CredentialPurpose::CodexNative
                && [grant.refresh_token.as_deref(), grant.id_token.as_deref()]
                    .into_iter()
                    .any(|value| value.is_none_or(|v| v.trim().is_empty())))
        {
            return Err((
                ManagedAuthLoginStage::Failed,
                ManagedAuthReasonCode::InvalidResponse,
            ));
        }
        let account =
            super::core::stable_identity_id(request.provider, &identity.subject, &identity.tenant);
        let target = self.login_target(request, &account, purpose, consumer)?;
        let matches = self
            .check_login_target(request, &account, purpose, consumer)
            .is_ok();
        let review = crate::services::managed_auth::login_review::LoginReview::new(
            &identity.login,
            &account,
            &identity.subject,
            verified,
            matches,
            target.is_some(),
        );
        self.login_sessions.review(handle, review).await?;
        self.check_login_target(request, &account, purpose, consumer)?;
        let provision_res = tokio::task::block_in_place(|| {
            self.provision_confirmed_grant(
                target.as_ref(),
                LegacyCredentialInput {
                    migration_id: None,
                    provider: ManagedAuthProvider::Openai,
                    purpose,
                    consumer,
                    legacy_account_id: target
                        .as_ref()
                        .map(|c| c.legacy_account_id.clone())
                        .unwrap_or_else(|| format!("{}:{}", purpose.as_str(), account)),
                    provider_subject: identity.subject.clone(),
                    provider_tenant: identity.tenant.clone(),
                    login: identity.login.clone(),
                    display_name: None,
                    avatar_url: None,
                    access_token: Some(Zeroizing::new(grant.access_token.clone())),
                    refresh_token: grant.refresh_token.clone().map(Zeroizing::new),
                    id_token: grant.id_token.clone().map(Zeroizing::new),
                    access_expires_at: super::service::exchange_expiry(issued_at, grant.expires_in),
                    desired_status: CredentialStatus::Ready,
                    refresh_owner: RefreshOwner::Fyagent,
                    authenticated_at: issued_at,
                    // Saving a login never authorizes changing the default billing identity.
                    make_default: false,
                },
            )
        });
        let admitted = provision_res.map_err(|error| match error {
            ManagedAuthCoreError::CredentialTooLarge => (
                ManagedAuthLoginStage::Failed,
                ManagedAuthReasonCode::CredentialTooLarge,
            ),
            ManagedAuthCoreError::SecretUnavailable | ManagedAuthCoreError::SecretMissing => (
                ManagedAuthLoginStage::Failed,
                ManagedAuthReasonCode::SecretUnavailable,
            ),
            _ => (
                ManagedAuthLoginStage::Failed,
                ManagedAuthReasonCode::LoginFailed,
            ),
        })?;
        if purpose == CredentialPurpose::ProxyUpstream {
            let _ = self.upsert_proxy_connections();
        }
        let account_id = admitted.identity_id.clone();
        // Obtaining a grant authorizes saving the account, not replacing a
        // consumer's files. Connection requires a fresh impact preview and a
        // separate explicit confirmation after login completes.
        self.set_stage(handle, ManagedAuthLoginStage::Verifying, None)?;
        self.login_sessions
            .finish(
                &handle.session_id,
                handle.generation,
                ManagedAuthLoginStage::Completed,
                None,
                Some(account_id),
                None,
            )
            .map_err(|_| {
                (
                    ManagedAuthLoginStage::Cancelled,
                    ManagedAuthReasonCode::Cancelled,
                )
            })?;
        Ok(())
    }

    pub(crate) fn set_stage(
        &self,
        handle: &LoginSessionHandle,
        stage: ManagedAuthLoginStage,
        reason: Option<ManagedAuthReasonCode>,
    ) -> Result<(), (ManagedAuthLoginStage, ManagedAuthReasonCode)> {
        if !handle.is_current() {
            return Err((
                ManagedAuthLoginStage::Cancelled,
                ManagedAuthReasonCode::Cancelled,
            ));
        }
        self.login_sessions
            .update(&handle.session_id, handle.generation, |snapshot| {
                snapshot.stage = stage;
                snapshot.reason_code = reason;
            })
            .map(|_| ())
            .map_err(|_| {
                (
                    ManagedAuthLoginStage::Cancelled,
                    ManagedAuthReasonCode::Cancelled,
                )
            })
    }

    fn loopback_both_busy(&self) -> bool {
        let hooks = self.login_hooks();
        if hooks.occupy_preferred && hooks.occupy_fallback {
            return true;
        }
        bind_registered_loopback().is_err()
    }

    fn bind_loopback(
        &self,
        hooks: &LoginHooks,
    ) -> Result<super::providers::openai::LoopbackListener, LoopbackBindOutcome> {
        if hooks.occupy_preferred && hooks.occupy_fallback {
            return Err(LoopbackBindOutcome::BothBusy);
        }
        if hooks.bind_ephemeral {
            return bind_port(0).map_err(|_| LoopbackBindOutcome::BothBusy);
        }
        if hooks.occupy_preferred {
            return bind_port(LOOPBACK_FALLBACK_PORT).map_err(|_| LoopbackBindOutcome::BothBusy);
        }
        bind_registered_loopback()
    }

    fn login_hooks(&self) -> LoginHooks {
        self.login_hooks
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

fn purpose_for_login(
    request: &StartManagedAuthLoginRequest,
) -> (CredentialPurpose, Option<ManagedAuthConsumer>) {
    match request.purpose {
        ManagedAuthLoginPurpose::ConnectConsumer
            if request.consumer == Some(ManagedAuthConsumer::Codex) =>
        {
            (
                CredentialPurpose::CodexNative,
                Some(ManagedAuthConsumer::Codex),
            )
        }
        ManagedAuthLoginPurpose::ConnectConsumer
            if request.consumer == Some(ManagedAuthConsumer::Opencode) =>
        {
            (
                CredentialPurpose::OpencodeProvider,
                Some(ManagedAuthConsumer::Opencode),
            )
        }
        ManagedAuthLoginPurpose::Reauthenticate => match request.consumer {
            Some(ManagedAuthConsumer::Codex) => (
                CredentialPurpose::CodexNative,
                Some(ManagedAuthConsumer::Codex),
            ),
            Some(ManagedAuthConsumer::Opencode) => (
                CredentialPurpose::OpencodeProvider,
                Some(ManagedAuthConsumer::Opencode),
            ),
            _ => (
                CredentialPurpose::ProxyUpstream,
                Some(ManagedAuthConsumer::FyagentProxy),
            ),
        },
        _ => (
            CredentialPurpose::ProxyUpstream,
            Some(ManagedAuthConsumer::FyagentProxy),
        ),
    }
}

fn bind_port(port: u16) -> std::io::Result<super::providers::openai::LoopbackListener> {
    super::providers::openai::bind_loopback_port(port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::services::managed_auth::ManagedAuthConnectionState;
    use crate::services::secret::{MemorySecretBackend, SecretService};
    use axum::extract::Form;
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::{Json, Router};
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use std::collections::HashMap;
    use std::sync::atomic::Ordering;
    use tempfile::tempdir;

    mod guard_tests {
        include!("login_guard_tests.rs");
    }

    fn jwt(payload: &str) -> String {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let body = URL_SAFE_NO_PAD.encode(payload.as_bytes());
        format!("{header}.{body}.sig")
    }

    fn token_json() -> serde_json::Value {
        let access = jwt(
            r#"{"sub":"user-1","chatgpt_account_id":"acct-login-1","email":"person@example.com","organizations":[{"id":"ws-1"}]}"#,
        );
        serde_json::json!({
            "access_token": access,
            "refresh_token": "refresh-login",
            "id_token": access,
            "expires_in": 3600
        })
    }

    async fn spawn_issuer(pending_polls: u32) -> String {
        let remaining = Arc::new(AtomicU32::new(pending_polls));
        let app = Router::new()
            .route(
                "/api/accounts/deviceauth/usercode",
                post(|| async {
                    Json(serde_json::json!({
                        "device_auth_id": "device-auth-1",
                        "user_code": "ABCD-EFGH",
                        "expires_in": 120,
                        "interval": 1
                    }))
                }),
            )
            .route(
                "/api/accounts/deviceauth/token",
                post({
                    let remaining = Arc::clone(&remaining);
                    move || {
                        let remaining = Arc::clone(&remaining);
                        async move {
                            if remaining.fetch_sub(1, Ordering::SeqCst) > 0 {
                                return (
                                    StatusCode::FORBIDDEN,
                                    Json(serde_json::json!({"error": "authorization_pending"})),
                                );
                            }
                            (
                                StatusCode::OK,
                                Json(serde_json::json!({
                                    "authorization_code": "one-time-code",
                                    "code_verifier": "device-verifier"
                                })),
                            )
                        }
                    }
                }),
            )
            .route(
                "/oauth/token",
                post(|Form(_form): Form<HashMap<String, String>>| async { Json(token_json()) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("issuer bind");
        let addr = listener.local_addr().expect("issuer addr");
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("issuer serve");
        });
        format!("http://127.0.0.1:{}", addr.port())
    }

    fn service() -> (
        Arc<ManagedAuthService<MemorySecretBackend>>,
        tempfile::TempDir,
    ) {
        let dir = tempdir().expect("tempdir");
        let db = Arc::new(Database::memory().expect("db"));
        let service = Arc::new(ManagedAuthService::new(
            db,
            SecretService::new(MemorySecretBackend::new()),
            dir.path().to_path_buf(),
        ));
        (service, dir)
    }

    fn silent_browser(_: &str) -> Result<(), ErrorKind> {
        Ok(())
    }

    async fn wait_terminal(
        service: &ManagedAuthService<MemorySecretBackend>,
        session_id: &str,
    ) -> ManagedAuthLoginSessionSnapshot {
        for _ in 0..80 {
            let snapshot = service.get_login_session(session_id).expect("session");
            if let Some(review) = &snapshot.review {
                service
                    .confirm_login(session_id, &review.confirmation_id)
                    .unwrap();
            }
            if snapshot.terminal {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("login session did not terminate");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn device_code_saves_account_without_leaking_device_auth_id() {
        let issuer = spawn_issuer(0).await;
        let (service, _dir) = service();
        service.set_login_hooks(LoginHooks {
            endpoints: OpenAiOAuthEndpoints::for_issuer(&issuer),
            open_browser: silent_browser,
            occupy_preferred: true,
            occupy_fallback: true,
            bind_ephemeral: false,
            fixed_state: None,
            fixed_pkce: None,
            bound_port: Arc::new(std::sync::Mutex::new(None)),
            open_count: Arc::new(AtomicU32::new(0)),
        });
        let snapshot = service
            .start_login(StartManagedAuthLoginRequest {
                provider: ManagedAuthProvider::Openai,
                purpose: ManagedAuthLoginPurpose::SaveOnly,
                consumer: None,
                method: ManagedAuthLoginMethod::BrowserLoopback,
                account_id: None,
            })
            .expect("start");
        assert_eq!(snapshot.method, ManagedAuthLoginMethod::DeviceCode);
        assert!(snapshot.can_cancel);
        assert!(!snapshot.can_switch_to_device_code);
        let finished = wait_terminal(&service, &snapshot.session_id).await;
        assert_eq!(finished.stage, ManagedAuthLoginStage::Completed);
        assert!(finished.account_id.is_some());
        assert!(finished.reason_code.is_none());
        let json = serde_json::to_string(&finished)
            .unwrap()
            .to_ascii_lowercase();
        for forbidden in [
            "device-auth-1",
            "device_auth_id",
            "refresh-login",
            "one-time-code",
            "device-verifier",
            "secretref",
            "access_token",
        ] {
            assert!(!json.contains(forbidden), "leaked {forbidden}");
        }
        let overview = serde_json::to_value(service.overview()).unwrap();
        assert_eq!(overview["providers"][0]["available"], true);
        assert_eq!(overview["accounts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn purpose_for_login_isolates_opencode_from_proxy_and_codex() {
        let request = StartManagedAuthLoginRequest {
            provider: ManagedAuthProvider::Openai,
            purpose: ManagedAuthLoginPurpose::ConnectConsumer,
            consumer: Some(ManagedAuthConsumer::Opencode),
            method: ManagedAuthLoginMethod::DeviceCode,
            account_id: None,
        };
        assert_eq!(
            purpose_for_login(&request),
            (
                CredentialPurpose::OpencodeProvider,
                Some(ManagedAuthConsumer::Opencode)
            )
        );
        let proxy = StartManagedAuthLoginRequest {
            consumer: None,
            purpose: ManagedAuthLoginPurpose::SaveOnly,
            ..request
        };
        assert_eq!(
            purpose_for_login(&proxy),
            (
                CredentialPurpose::ProxyUpstream,
                Some(ManagedAuthConsumer::FyagentProxy)
            )
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn device_code_saves_independent_opencode_session_without_writing_vendor_files() {
        let issuer = spawn_issuer(0).await;
        let (service, dir) = service();
        service.set_login_hooks(LoginHooks {
            endpoints: OpenAiOAuthEndpoints::for_issuer(&issuer),
            open_browser: silent_browser,
            occupy_preferred: true,
            occupy_fallback: true,
            bind_ephemeral: false,
            fixed_state: None,
            fixed_pkce: None,
            bound_port: Arc::new(std::sync::Mutex::new(None)),
            open_count: Arc::new(AtomicU32::new(0)),
        });
        let snapshot = service
            .start_login(StartManagedAuthLoginRequest {
                provider: ManagedAuthProvider::Openai,
                purpose: ManagedAuthLoginPurpose::ConnectConsumer,
                consumer: Some(ManagedAuthConsumer::Opencode),
                method: ManagedAuthLoginMethod::BrowserLoopback,
                account_id: None,
            })
            .expect("start");
        let finished = wait_terminal(&service, &snapshot.session_id).await;
        assert_eq!(finished.stage, ManagedAuthLoginStage::Completed);
        assert_eq!(finished.reason_code, None);
        assert_eq!(finished.connection_id, None);
        let rows = service.repository.list_all_credentials().expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].credential.purpose,
            CredentialPurpose::OpencodeProvider
        );
        assert_eq!(
            rows[0].credential.consumer,
            Some(ManagedAuthConsumer::Opencode)
        );
        assert_eq!(rows[0].credential.refresh_owner, RefreshOwner::Fyagent);
        assert!(!dir.path().join("opencode-data").join("auth.json").exists());
        let openai = service
            .overview()
            .connections
            .into_iter()
            .find(|row| {
                row.consumer == ManagedAuthConsumer::Opencode
                    && row.provider == Some(ManagedAuthProvider::Openai)
            })
            .expect("slot");
        assert_eq!(openai.auth_status, ManagedAuthConnectionState::Disconnected);
        assert!(!openai.pending_restart);
        assert!(openai
            .allowed_actions
            .contains(&super::super::ManagedAuthConnectionAction::ConnectAccount));
        assert!(!openai
            .reason_codes
            .contains(&ManagedAuthReasonCode::NativeProjectionUnavailable));
        let json = serde_json::to_string(&finished)
            .unwrap()
            .to_ascii_lowercase();
        for forbidden in [
            "refresh-login",
            "device-auth-1",
            "secretref",
            "access_token",
        ] {
            assert!(!json.contains(forbidden), "leaked {forbidden}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial_test::serial(managed_auth_loopback)]
    async fn browser_callback_saves_codex_purpose_without_automatic_projection() {
        let issuer = spawn_issuer(0).await;
        let (service, dir) = service();
        let state = "fixed-state-value-32bytes-aaaa".to_string();
        let bound_port = Arc::new(std::sync::Mutex::new(None));
        service.set_login_hooks(LoginHooks {
            endpoints: OpenAiOAuthEndpoints::for_issuer(&issuer),
            open_browser: silent_browser,
            occupy_preferred: false,
            occupy_fallback: false,
            bind_ephemeral: true,
            fixed_state: Some(state.clone()),
            fixed_pkce: Some(generate_pkce()),
            bound_port: Arc::clone(&bound_port),
            open_count: Arc::new(AtomicU32::new(0)),
        });
        let snapshot = service
            .start_login(StartManagedAuthLoginRequest {
                provider: ManagedAuthProvider::Openai,
                purpose: ManagedAuthLoginPurpose::ConnectConsumer,
                consumer: Some(ManagedAuthConsumer::Codex),
                method: ManagedAuthLoginMethod::BrowserLoopback,
                account_id: None,
            })
            .expect("start");
        let mut port = None;
        for _ in 0..40 {
            port = *bound_port.lock().unwrap();
            if port.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let port = port.expect("loopback bound");
        let url = format!("http://127.0.0.1:{port}/auth/callback?code=browser-code&state={state}");
        reqwest::get(url).await.expect("callback");
        let finished = wait_terminal(&service, &snapshot.session_id).await;
        assert_eq!(finished.stage, ManagedAuthLoginStage::Completed);
        assert_eq!(finished.reason_code, None);
        assert_eq!(finished.connection_id, None);
        assert!(!dir.path().join("codex-home").join("auth.json").exists());
        assert!(!dir.path().join("codex-home").join("config.toml").exists());
        assert!(finished.account_id.is_some());
        let rows = service.repository.list_all_credentials().expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].credential.purpose, CredentialPurpose::CodexNative);
        let expiry = rows[0]
            .credential
            .access_expires_at
            .expect("access expiry returned by exchange");
        assert!((3500..=3600).contains(&(expiry - chrono::Utc::now().timestamp())));
        assert_eq!(
            service
                .readback_bundle(&rows[0].credential.secret_handle)
                .unwrap()
                .expires_at(),
            Some(expiry)
        );
        service
            .assert_exchange_quota(&rows[0].credential.identity_id)
            .await;
        let json = serde_json::to_string(&finished)
            .unwrap()
            .to_ascii_lowercase();
        for forbidden in [
            "browser-code",
            "fixed-state-value-32bytes-aaaa",
            "code_verifier",
            "secretref",
            "access_token",
        ] {
            assert!(!json.contains(forbidden), "leaked {forbidden}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    #[serial_test::serial(managed_auth_loopback)]
    async fn reopen_browser_login_opens_official_page_again_without_leaking_url() {
        let issuer = spawn_issuer(0).await;
        let (service, _dir) = service();
        let state = "fixed-state-value-32bytes-bbbb".to_string();
        let bound_port = Arc::new(std::sync::Mutex::new(None));
        let open_count = Arc::new(AtomicU32::new(0));
        service.set_login_hooks(LoginHooks {
            endpoints: OpenAiOAuthEndpoints::for_issuer(&issuer),
            open_browser: silent_browser,
            occupy_preferred: false,
            occupy_fallback: false,
            bind_ephemeral: true,
            fixed_state: Some(state.clone()),
            fixed_pkce: Some(generate_pkce()),
            bound_port: Arc::clone(&bound_port),
            open_count: Arc::clone(&open_count),
        });
        let snapshot = service
            .start_login(StartManagedAuthLoginRequest {
                provider: ManagedAuthProvider::Openai,
                purpose: ManagedAuthLoginPurpose::SaveOnly,
                consumer: None,
                method: ManagedAuthLoginMethod::BrowserLoopback,
                account_id: None,
            })
            .expect("start");
        for _ in 0..40 {
            if bound_port.lock().unwrap().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(bound_port.lock().unwrap().is_some(), "loopback bound");
        for _ in 0..40 {
            if open_count.load(Ordering::SeqCst) >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(open_count.load(Ordering::SeqCst) >= 1);
        let reopened = service.reopen_login(&snapshot.session_id).expect("reopen");
        assert!(!reopened.terminal);
        assert_eq!(open_count.load(Ordering::SeqCst), 2);
        let json = serde_json::to_string(&reopened)
            .unwrap()
            .to_ascii_lowercase();
        assert!(!json.contains("/oauth/authorize"));
        assert!(!json.contains("code_challenge"));
        assert!(!json.contains(&state.to_ascii_lowercase()));
        service.cancel_login(&snapshot.session_id).expect("cancel");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cancel_drops_late_device_result() {
        let issuer = spawn_issuer(8).await;
        let (service, _dir) = service();
        service.set_login_hooks(LoginHooks {
            endpoints: OpenAiOAuthEndpoints::for_issuer(&issuer),
            open_browser: silent_browser,
            occupy_preferred: true,
            occupy_fallback: true,
            bind_ephemeral: false,
            fixed_state: None,
            fixed_pkce: None,
            bound_port: Arc::new(std::sync::Mutex::new(None)),
            open_count: Arc::new(AtomicU32::new(0)),
        });
        let snapshot = service
            .start_login(StartManagedAuthLoginRequest {
                provider: ManagedAuthProvider::Openai,
                purpose: ManagedAuthLoginPurpose::SaveOnly,
                consumer: None,
                method: ManagedAuthLoginMethod::DeviceCode,
                account_id: None,
            })
            .expect("start");
        tokio::time::sleep(Duration::from_millis(30)).await;
        let cancelled = service.cancel_login(&snapshot.session_id).expect("cancel");
        assert_eq!(cancelled.stage, ManagedAuthLoginStage::Cancelled);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(service
            .repository
            .list_all_credentials()
            .unwrap()
            .is_empty());
        let again = service.get_login_session(&snapshot.session_id).unwrap();
        assert_eq!(again.stage, ManagedAuthLoginStage::Cancelled);
    }

    #[test]
    fn same_identity_can_hold_proxy_and_codex_sessions() {
        let (service, _dir) = service();
        let proxy = service
            .provision_legacy_credential(LegacyCredentialInput {
                migration_id: None,
                provider: ManagedAuthProvider::Openai,
                purpose: CredentialPurpose::ProxyUpstream,
                consumer: Some(ManagedAuthConsumer::FyagentProxy),
                legacy_account_id: "proxy_upstream:acct-1".into(),
                provider_subject: "acct-1".into(),
                provider_tenant: "ws-1".into(),
                login: "person@example.com".into(),
                display_name: None,
                avatar_url: None,
                access_token: None,
                refresh_token: Some(Zeroizing::new("proxy-refresh".into())),
                id_token: None,
                access_expires_at: None,
                desired_status: CredentialStatus::Ready,
                refresh_owner: RefreshOwner::Fyagent,
                authenticated_at: 1_700_000_000,
                make_default: true,
            })
            .expect("proxy");
        let token = jwt(r#"{"chatgpt_account_id":"acct-1","email":"person@example.com"}"#);
        let codex = service
            .provision_legacy_credential(LegacyCredentialInput {
                migration_id: None,
                provider: ManagedAuthProvider::Openai,
                purpose: CredentialPurpose::CodexNative,
                consumer: Some(ManagedAuthConsumer::Codex),
                legacy_account_id: "codex_native:acct-1".into(),
                provider_subject: "acct-1".into(),
                provider_tenant: "ws-1".into(),
                login: "person@example.com".into(),
                display_name: None,
                avatar_url: None,
                access_token: Some(Zeroizing::new(token.clone())),
                refresh_token: Some(Zeroizing::new("codex-refresh".into())),
                id_token: Some(Zeroizing::new(token)),
                access_expires_at: None,
                desired_status: CredentialStatus::Ready,
                refresh_owner: RefreshOwner::Fyagent,
                authenticated_at: 1_700_000_000,
                make_default: true,
            })
            .expect("codex");
        assert_eq!(proxy.identity_id, codex.identity_id);
        assert_ne!(proxy.credential_id, codex.credential_id);
        // A saved grant is not a connection. Keep both identity and count
        // assertions after a real projection into the isolated Codex home.
        let saved = service.overview();
        assert_eq!(saved.accounts[0].connected_consumer_count, 1);
        let observed = saved
            .connections
            .iter()
            .find(|c| c.consumer == ManagedAuthConsumer::Codex)
            .unwrap();
        assert!(observed.account_id.is_none());
        let selected = service
            .credentials_for_account(&codex.identity_id)
            .unwrap()
            .into_iter()
            .find(|row| row.credential.credential_id == codex.credential_id)
            .unwrap();
        service
            .apply_codex_handoff(&selected, &observed.revision, || false)
            .unwrap();
        let overview = service.overview();
        assert_eq!(overview.accounts.len(), 1);
        let account_id = overview.accounts[0].account_id.as_str();
        assert!(overview.connections.iter().any(|connection| {
            connection.consumer == ManagedAuthConsumer::Codex
                && connection.account_id.as_deref() == Some(account_id)
        }));
        assert!(overview.connections.iter().any(|connection| {
            connection.consumer == ManagedAuthConsumer::FyagentProxy
                && connection.account_id.as_deref() == Some(account_id)
        }));
        assert_eq!(overview.accounts[0].connected_consumer_count, 2);
    }
}
