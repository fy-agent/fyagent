//! A provider response stays with the original worker until the user confirms
//! this particular account, workspace and intended consumer.
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{
    login_sessions::{LoginSessionHandle, LoginSessionStore},
    ManagedAuthErrorDto, ManagedAuthLoginSessionSnapshot, ManagedAuthLoginStage as Stage,
    ManagedAuthReasonCode as Reason,
};

use super::{
    core::{CredentialPurpose, CredentialRecord, RefreshOwner},
    service::ManagedAuthService,
    ManagedAuthConsumer as Consumer, ManagedAuthLoginPurpose as Purpose,
    ManagedAuthProvider as Provider, StartManagedAuthLoginRequest,
};
use crate::services::secret::SecretBackend;

const REVIEW_TTL: Duration = Duration::from_secs(180);

pub(super) struct PendingReview {
    pub(super) deadline: Instant,
    pub(super) accept: oneshot::Sender<()>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginReview {
    pub confirmation_id: String,
    pub member_label: String,
    pub member_tag: String,
    pub workspace_label: String,
    pub verified_member: bool,
    pub matches_expected: bool,
    pub replaces_existing: bool,
}

fn mask_login(login: &str) -> String {
    if let Some((name, domain)) = login.split_once('@') {
        if let Some(first) = name.chars().next().filter(|c| c.is_alphanumeric()) {
            if domain.len() <= 100
                && !domain.is_empty()
                && domain
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'.'))
            {
                return format!("{first}•••@{domain}");
            }
        }
    }
    format!("账号 {}", short_tag(login))
}

fn short_tag(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))[..8].to_owned()
}

impl LoginReview {
    pub(super) fn new(
        login: &str,
        account: &str,
        workspace: &str,
        verified_member: bool,
        matches_expected: bool,
        replaces_existing: bool,
    ) -> Self {
        Self {
            confirmation_id: Uuid::new_v4().to_string(),
            member_label: mask_login(login),
            member_tag: account
                .chars()
                .rev()
                .take(8)
                .collect::<String>()
                .chars()
                .rev()
                .collect(),
            workspace_label: short_tag(workspace),
            verified_member,
            matches_expected,
            replaces_existing,
        }
    }
}

impl LoginSessionStore {
    pub(super) async fn review(
        &self,
        handle: &LoginSessionHandle,
        review: LoginReview,
    ) -> Result<(), (Stage, Reason)> {
        let (accept, response) = oneshot::channel();
        let cancelled = (Stage::Cancelled, Reason::Cancelled);
        let expired = (Stage::Expired, Reason::TimedOut);
        let deadline = Instant::now() + REVIEW_TTL;
        {
            let mut sessions = self.lock();
            let row = sessions.get_mut(&handle.session_id).ok_or(cancelled)?;
            if row.generation != handle.generation
                || !handle.is_current()
                || row.snapshot.terminal
                || row.pending.is_some()
                || !row.snapshot.can_cancel
            {
                return Err(cancelled);
            }
            if row.snapshot.expires_at.as_deref().is_some_and(|s| {
                chrono::DateTime::parse_from_rfc3339(s)
                    .map_or(true, |expiry| expiry <= chrono::Utc::now())
            }) {
                return Err(expired);
            }
            row.reopen_target = None;
            row.snapshot.stage = Stage::AwaitingConfirmation;
            row.snapshot.review = Some(review);
            row.snapshot.can_switch_to_device_code = false;
            row.snapshot.user_code = None;
            row.snapshot.verification_uri = None;
            row.snapshot.expires_at = None;
            row.pending = Some(PendingReview { deadline, accept });
        }
        match tokio::time::timeout_at(deadline.into(), response).await {
            Ok(Ok(())) if handle.is_current() => Ok(()),
            Ok(Err(_)) if handle.is_current() => Err(expired),
            Err(_) => Err(expired),
            _ => Err(cancelled),
        }
    }

    pub(super) fn confirm_review(
        &self,
        session_id: &str,
        confirmation_id: &str,
    ) -> Result<ManagedAuthLoginSessionSnapshot, ManagedAuthErrorDto> {
        let mut sessions = self.lock();
        let row = sessions
            .get_mut(session_id)
            .ok_or_else(ManagedAuthErrorDto::invalid_request)?;
        let conflict = || ManagedAuthErrorDto::from_reason(Reason::OperationConflict);
        if row.snapshot.stage != Stage::AwaitingConfirmation
            || !row
                .snapshot
                .review
                .as_ref()
                .is_some_and(|r| r.matches_expected && r.confirmation_id == confirmation_id)
        {
            return Err(conflict());
        }
        let pending = row.pending.take().ok_or_else(conflict)?;
        if Instant::now() >= pending.deadline || pending.accept.send(()).is_err() {
            return Err(ManagedAuthErrorDto::from_reason(Reason::TimedOut));
        }
        row.snapshot.review = None;
        row.snapshot.stage = Stage::SavingAccount;
        row.snapshot.can_cancel = false;
        row.snapshot.can_switch_to_device_code = false;
        Ok(row.snapshot.clone())
    }
}

impl<B: SecretBackend + 'static> ManagedAuthService<B> {
    pub(super) fn resolve_login_consumer(
        &self,
        request: &mut StartManagedAuthLoginRequest,
    ) -> Result<(), ManagedAuthErrorDto> {
        if request.purpose == Purpose::Reauthenticate {
            let rows = self
                .credentials_for_account(request.account_id.as_deref().unwrap_or_default())
                .map_err(|_| ManagedAuthErrorDto::from_reason(Reason::IdentityMismatch))?;
            let provider_rows: Vec<&CredentialRecord> = rows
                .iter()
                .map(|row| &row.credential)
                .filter(|c| c.provider == request.provider)
                .collect();
            if provider_rows.is_empty()
                || request
                    .consumer
                    .is_some_and(|target| !provider_rows.iter().any(|c| c.consumer == Some(target)))
            {
                return Err(ManagedAuthErrorDto::from_reason(Reason::IdentityMismatch));
            }
            let mut eligible = provider_rows.into_iter().filter(|c| {
                request
                    .consumer
                    .is_none_or(|target| c.consumer == Some(target))
                    && c.consumer.is_some()
                    && (c.refresh_owner == RefreshOwner::Fyagent
                        || self.detached_opencode(c)
                        || self.detached_codex(c))
            });
            let Some(row) = eligible.next() else {
                return Err(ManagedAuthErrorDto::from_reason(Reason::OperationConflict));
            };
            if eligible.next().is_some() {
                return Err(ManagedAuthErrorDto::from_reason(Reason::OperationConflict));
            }
            request.consumer = row.consumer;
        }
        match (request.provider, request.consumer) {
            (Provider::Openai, Some(Consumer::Codex))
            | (
                Provider::Openai | Provider::Xai,
                None | Some(Consumer::FyagentProxy | Consumer::Opencode),
            ) => Ok(()),
            _ => Err(ManagedAuthErrorDto::from_reason(
                Reason::ProviderNotSupported,
            )),
        }
    }

    pub(super) fn login_target(
        &self,
        request: &StartManagedAuthLoginRequest,
        account: &str,
        purpose: CredentialPurpose,
        consumer: Option<Consumer>,
    ) -> Result<Option<CredentialRecord>, (Stage, Reason)> {
        let rows = self
            .repository
            .list_all_credentials()
            .map_err(|_| (Stage::Failed, Reason::LoginFailed))?;
        let mut matching = rows.into_iter().map(|r| r.credential).filter(|r| {
            r.identity_id == account
                && r.provider == request.provider
                && r.purpose == purpose
                && r.consumer == consumer
        });
        let target = matching.next();
        if matching.next().is_some()
            || target.as_ref().is_some_and(|c| {
                c.refresh_owner != RefreshOwner::Fyagent
                    && !self.detached_opencode(c)
                    && !self.detached_codex(c)
            })
        {
            return Err((Stage::Failed, Reason::OperationConflict));
        }
        Ok(target)
    }
}
