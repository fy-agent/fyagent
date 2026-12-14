//! A reading belongs to one admitted grant. Only closed display data and a
//! binding digest are retained, never provider responses or token material.
use super::*;
use crate::services::subscription::{QuotaDetails, SubscriptionQuota};
use ManagedAuthQuotaStatus as Status;
use ManagedAuthReasonCode as Reason;

#[derive(Default)]
pub(super) struct Readings(Mutex<HashMap<String, Arc<Reading>>>);

struct Reading {
    binding: [u8; 32],
    subject: String,
    quota: ManagedAuthAccountQuota,
    retry_at: Option<i64>,
}

fn subject(row: &CredentialWithIdentity) -> String {
    stable_revision(&[
        &row.identity.provider_subject,
        &row.identity.provider_tenant,
    ])
}

impl Reading {
    fn matches(&self, row: &CredentialWithIdentity) -> bool {
        row.identity.identity_id == self.quota.account_id
            && row.identity.provider == self.quota.provider
            && row.credential.status == CredentialStatus::Ready
            && !(is_native_quota_session(&row.credential)
                && access_expired(row.credential.access_expires_at))
            && fence::binding(&row.credential) == self.binding
            && subject(row) == self.subject
    }

    fn summary(&self, paused: bool) -> String {
        match self.quota.status {
            Status::NativeRefreshRequired | Status::RequiresReauth => {
                return "请重新登录以读取额度".into()
            }
            Status::Unavailable => return "暂不可查".into(),
            Status::Stale | Status::Available => {}
        }
        let stale = paused
            || self.quota.status == Status::Stale
            || chrono::DateTime::parse_from_rfc3339(&self.quota.checked_at).map_or(true, |stamp| {
                chrono::Utc::now().timestamp() - stamp.timestamp() >= 900
            });
        let mut parts = Vec::new();
        if stale {
            parts.push("已过时".to_string());
        }
        for window in self.quota.windows.iter().take(3) {
            let label = match window.window_id.as_str() {
                "five_hour" => "5 小时".into(),
                "seven_day" => "7 天".into(),
                "seven_day_fable" => "7 天 Fable".into(),
                "seven_day_opus" => "7 天 Opus".into(),
                "seven_day_sonnet" => "7 天 Sonnet".into(),
                "weekly_limit" => "每周".into(),
                "monthly" => "每月".into(),
                "credits" => "额度".into(),
                id => id.replace("_hour", " 小时").replace("_day", " 天"),
            };
            parts.push(format!("{label}剩余 {}%", window.remaining_percent));
        }
        parts.join(" · ")
    }
}

impl Readings {
    pub(super) fn retain_current(&self, rows: &[CredentialWithIdentity]) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, reading| rows.iter().any(|row| reading.matches(row)));
    }

    fn get(&self, id: &str) -> Option<Arc<Reading>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
    }

    fn set(&self, id: &str, next: Option<Reading>) {
        let mut readings = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(reading) = next {
            readings.insert(id.into(), Arc::new(reading));
        } else {
            readings.remove(id);
        }
    }

    pub(super) fn project(
        &self,
        account: &mut ManagedAuthAccountSummary,
        rows: &[CredentialWithIdentity],
    ) {
        if account.provider == ManagedAuthProvider::GithubCopilot {
            account.quota_summary = Some("暂不可查".into());
            return;
        }
        // Write previews still use their original target revision. A reading can
        // use a different grant, so include every sibling of this identity.
        let mut versions: Vec<_> = rows
            .iter()
            .filter(|r| r.identity.identity_id == account.account_id)
            .map(account_revision)
            .collect();
        versions.sort_unstable();
        account.quota_revision = Some(stable_revision(
            &versions.iter().map(String::as_str).collect::<Vec<_>>(),
        ));
        if account.health != ManagedAuthHealth::Ready {
            return;
        }
        if let Some(reading) = self
            .get(&account.account_id)
            .filter(|r| rows.iter().any(|row| r.matches(row)))
        {
            account.plan_summary = reading.quota.plan_summary.map(str::to_owned);
            account.quota_summary = Some(
                reading.summary(
                    account
                        .reason_codes
                        .iter()
                        .any(|r| matches!(r, Reason::RefreshRateLimited | Reason::RefreshPaused)),
                ),
            );
        }
    }
}

impl<B: SecretBackend> ManagedAuthService<B> {
    // Grant backoff is separate from a quota endpoint's Retry-After. Never
    // extend it here: an approved local resume must take effect immediately.
    fn cooling_quota(&self, row: &CredentialWithIdentity) -> Option<ManagedAuthAccountQuota> {
        let credential = &row.credential;
        let GrantState::Cooling {
            retry_at, server, ..
        } = fence::read_state(&self.secrets, credential).ok()?
        else {
            return None;
        };
        if retry_at <= chrono::Utc::now().timestamp() {
            return None;
        }
        let reason = if server {
            Reason::RefreshRateLimited
        } else {
            Reason::ObserverUnavailable
        };
        let id = &row.identity.identity_id;
        let old = self.quota.get(id).filter(|reading| reading.matches(row));
        let mut quota = old
            .as_ref()
            .filter(|r| !r.quota.windows.is_empty())
            .map(|r| r.quota.clone())
            .unwrap_or_else(|| {
                closed_account_quota(
                    id,
                    credential.provider,
                    Status::Unavailable,
                    Some(reason),
                    vec![],
                )
            });
        if !quota.windows.is_empty() {
            quota.status = Status::Stale;
        }
        quota.reason_code = Some(reason);
        self.quota.set(
            id,
            Some(Reading {
                binding: fence::binding(credential),
                subject: subject(row),
                retry_at: old.and_then(|r| r.retry_at),
                quota: quota.clone(),
            }),
        );
        Some(quota)
    }

    pub(crate) async fn get_account_quota(
        &self,
        account_id: &str,
    ) -> Result<ManagedAuthAccountQuota, ManagedAuthErrorDto> {
        self.observe_quota(account_id, query_managed_provider_quota)
            .await
    }

    #[cfg(test)]
    pub(super) async fn get_account_quota_with<F, Fut>(
        &self,
        account_id: &str,
        query: F,
    ) -> Result<ManagedAuthAccountQuota, ManagedAuthErrorDto>
    where
        F: FnOnce(QuotaAccess) -> Fut,
        Fut: std::future::Future<Output = Result<SubscriptionQuota, String>>,
    {
        self.observe_quota(account_id, |access| async move {
            query(access).await.map(|q| (q, QuotaDetails::default()))
        })
        .await
    }

    pub(super) async fn observe_quota<F, Fut>(
        &self,
        account_id: &str,
        query: F,
    ) -> Result<ManagedAuthAccountQuota, ManagedAuthErrorDto>
    where
        F: FnOnce(QuotaAccess) -> Fut,
        Fut: std::future::Future<Output = Result<(SubscriptionQuota, QuotaDetails), String>>,
    {
        self.observe_quota_using(account_id, query, |row| self.resolve_credential_access(row))
            .await
    }

    pub(super) async fn observe_quota_using<F, Fut, R, Resolved>(
        &self,
        account_id: &str,
        query: F,
        resolve: R,
    ) -> Result<ManagedAuthAccountQuota, ManagedAuthErrorDto>
    where
        F: FnOnce(QuotaAccess) -> Fut,
        Fut: std::future::Future<Output = Result<(SubscriptionQuota, QuotaDetails), String>>,
        R: FnOnce(CredentialRecord) -> Resolved,
        Resolved: std::future::Future<Output = Result<AccessMaterial, ManagedAuthCoreError>>,
    {
        let credentials = || {
            self.credentials_for_account(account_id)
                .map_err(ManagedAuthErrorDto::from_core)
        };
        let rows = credentials()?;
        let provider = rows[0].identity.provider;
        if !matches!(
            provider,
            ManagedAuthProvider::Openai | ManagedAuthProvider::Xai
        ) {
            return Err(ManagedAuthErrorDto::with_reason(
                Reason::ProviderNotSupported,
            ));
        }

        // Account IDs (ma1) and grant IDs (mcred1) have disjoint namespaces.
        // Join overlapping requests only. Later explicit refreshes must still run.
        let before = self.quota.get(account_id);
        let gate = self.refresh.lock_for(account_id);
        let _guard = gate.lock().await;
        let current = self.quota.get(account_id);
        let rows = credentials()?;
        let bound_proxy = |row: &&CredentialWithIdentity| {
            is_proxy_quota_credential(row)
                && row.credential.status == CredentialStatus::Ready
                && row.credential.refresh_owner == RefreshOwner::Fyagent
        };
        if let Some(cooling) = rows
            .iter()
            .find(bound_proxy)
            .and_then(|row| self.cooling_quota(row))
        {
            return Ok(cooling);
        }
        if let Some(reading) = current.as_ref() {
            let joined = before.as_ref().is_none_or(|old| !Arc::ptr_eq(old, reading));
            let cooling = reading
                .retry_at
                .is_some_and(|time| time > chrono::Utc::now().timestamp());
            if joined || cooling {
                if let Some(row) = rows.iter().find(|row| reading.matches(row)) {
                    // An expired access backoff still requires renewal, but it
                    // cannot shorten the independent server quota Retry-After.
                    match fence::read_state(&self.secrets, &row.credential)
                        .map_err(ManagedAuthErrorDto::from_core)?
                    {
                        GrantState::Active => return Ok(reading.quota.clone()),
                        GrantState::Cooling { .. } if cooling => return Ok(reading.quota.clone()),
                        GrantState::Cooling { .. } => {}
                        _ => {
                            return Err(ManagedAuthErrorDto::from_core(
                                ManagedAuthCoreError::Conflict,
                            ))
                        }
                    }
                }
            }
        }

        let access = match self.proxy_account(account_id) {
            Ok(selected) => match resolve(selected.credential.clone()).await {
                Ok(material) => material.into_quota_access(),
                Err(error) => {
                    if matches!(
                        error,
                        ManagedAuthCoreError::Io | ManagedAuthCoreError::Conflict
                    ) {
                        if let Some(cooling) = credentials()?
                            .iter()
                            .find(bound_proxy)
                            .filter(|r| {
                                fence::binding(&r.credential)
                                    == fence::binding(&selected.credential)
                            })
                            .and_then(|r| self.cooling_quota(r))
                        {
                            return Ok(cooling);
                        }
                    }
                    self.quota.set(account_id, None);
                    if matches!(error, ManagedAuthCoreError::Conflict) {
                        return Ok(closed_account_quota(
                            account_id,
                            provider,
                            Status::RequiresReauth,
                            Some(Reason::RequiresReauth),
                            vec![],
                        ));
                    }
                    return Err(ManagedAuthErrorDto::from_core(error));
                }
            },
            Err(proxy_error) => match self.read_native_quota_access(&rows, provider) {
                Ok(access) => access,
                Err(error) => {
                    self.quota.set(account_id, None);
                    return match error {
                        NativeQuotaRead::Expired => Ok(closed_account_quota(
                            account_id,
                            provider,
                            Status::NativeRefreshRequired,
                            None,
                            vec![],
                        )),
                        NativeQuotaRead::Missing => {
                            map_ineligible_proxy_quota(account_id, provider, &rows, proxy_error)
                        }
                        NativeQuotaRead::Unavailable(error) => {
                            Err(ManagedAuthErrorDto::from_core(error))
                        }
                    };
                }
            },
        };
        let native_owned = access.native_owned;
        let binding = fence::binding(&access.credential);
        let subject = subject(&rows[0]);
        let response = self
            .query_quota_serialized(access, query)
            .await
            .map_err(|error| {
                self.quota.set(account_id, None);
                ManagedAuthErrorDto::from_core(error)
            })?;
        let (raw, mut details) = match response {
            Ok((quota, details)) => (Ok(quota), details),
            Err(error) => (Err(error), QuotaDetails::default()),
        };
        let failed = !raw.as_ref().is_ok_and(|q| q.success);
        let mut quota = map_subscription_quota(account_id, provider, raw);
        if native_owned && quota.status == Status::RequiresReauth {
            quota.status = Status::NativeRefreshRequired;
            quota.reason_code = None;
        }
        if quota.status == Status::Unavailable && failed {
            if details.retry_at.is_some() {
                quota.reason_code = Some(Reason::RefreshRateLimited);
            }
            if let Some(old) = current.filter(|old| {
                old.binding == binding
                    && old.subject == subject
                    && !old.quota.windows.is_empty()
                    && details
                        .plan
                        .is_none_or(|plan| old.quota.plan_summary == Some(plan))
            }) {
                quota.status = Status::Stale;
                quota.checked_at.clone_from(&old.quota.checked_at);
                quota.windows.clone_from(&old.quota.windows);
                details.plan = old.quota.plan_summary;
            }
        }
        quota.plan_summary = details.plan;
        let reading = Reading {
            binding,
            subject,
            retry_at: details.retry_at,
            quota: quota.clone(),
        };
        if !credentials()?.iter().any(|row| reading.matches(row)) {
            return Err(ManagedAuthErrorDto::from_core(ManagedAuthCoreError::Stale));
        }
        self.quota.set(account_id, Some(reading));
        Ok(quota)
    }

    pub(crate) fn tray_quota_summary(
        &self,
        provider: ManagedAuthProvider,
        id: &str,
    ) -> Option<String> {
        let rows = self
            .repository
            .list_credentials(
                provider,
                CredentialPurpose::ProxyUpstream,
                Some(ManagedAuthConsumer::FyagentProxy),
            )
            .ok()?;
        let mut candidates = rows.iter().filter(|row| {
            if id.starts_with("ma1:") {
                row.identity.identity_id == id
            } else {
                row.credential.legacy_account_id == id
            }
        });
        let row = candidates.next()?;
        let advisory = self.refresh_advisory(&row.credential);
        if candidates.next().is_some()
            || row.credential.refresh_owner != RefreshOwner::Fyagent
            || !matches!(
                advisory,
                None | Some(Reason::RefreshRateLimited | Reason::RefreshPaused)
            )
        {
            return None;
        }
        let reading = self
            .quota
            .get(&row.identity.identity_id)
            .filter(|r| r.matches(row))?;
        let summary = reading.summary(advisory.is_some());
        Some(match reading.quota.plan_summary {
            Some(plan) => format!("{plan} · {summary}"),
            None => summary,
        })
    }
}

async fn query_managed_provider_quota(
    access: QuotaAccess,
) -> Result<(SubscriptionQuota, QuotaDetails), String> {
    let mut details = QuotaDetails::default();
    let quota = match access.provider() {
        ManagedAuthProvider::Openai => {
            crate::services::subscription::query_codex_usage(
                access.access_token(),
                access.routing_subject(),
                "codex_oauth",
                "Codex OAuth access token expired or rejected. Please re-login via fyagent.",
                &mut details,
            )
            .await
        }
        ManagedAuthProvider::Xai => {
            crate::services::subscription_grok::query_grok_usage(
                access.access_token(),
                "xai_oauth",
                "Please re-login via fyagent.",
                &mut details,
            )
            .await
        }
        ManagedAuthProvider::GithubCopilot => Err("unsupported".to_string()),
    }?;
    Ok((quota, details))
}
