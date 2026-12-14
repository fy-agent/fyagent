//! Exact-account quota observation. Injected query callbacks never call an
//! authorization server, CLI auth file, or default-account resolver.

use super::*;
use crate::database::Database;
use crate::services::secret::{MemorySecretBackend, SecretService};
use crate::services::subscription::{
    CredentialStatus as SubscriptionCredentialStatus, QuotaTier, SubscriptionQuota,
};
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn service() -> (ManagedAuthService<MemorySecretBackend>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let service = ManagedAuthService::new(
        Arc::new(Database::memory().unwrap()),
        SecretService::new(MemorySecretBackend::new()),
        dir.path().into(),
    );
    (service, dir)
}

fn input(
    legacy: &str,
    subject: &str,
    provider: ManagedAuthProvider,
    purpose: CredentialPurpose,
    consumer: Option<ManagedAuthConsumer>,
    owner: RefreshOwner,
    make_default: bool,
) -> LegacyCredentialInput {
    LegacyCredentialInput {
        migration_id: None,
        provider,
        purpose,
        consumer,
        legacy_account_id: legacy.into(),
        provider_subject: subject.into(),
        provider_tenant: String::new(),
        login: format!("{legacy}@example.test"),
        display_name: None,
        avatar_url: None,
        access_token: None,
        refresh_token: Some(Zeroizing::new(format!("quota-refresh-{legacy}"))),
        id_token: None,
        access_expires_at: None,
        desired_status: CredentialStatus::Ready,
        refresh_owner: owner,
        authenticated_at: 1_700_000_000,
        make_default,
    }
}

fn install_access(
    service: &ManagedAuthService<MemorySecretBackend>,
    credential: &CredentialRecord,
    legacy: &str,
    expires_at: i64,
) -> CredentialRecord {
    let bundle = ManagedAuthSecretBundle::new(ManagedAuthSecretBundleParts {
        credential_id: credential.credential_id.clone(),
        provider: credential.provider,
        generation: credential.generation + 1,
        access_token: Some(format!("quota-access-{legacy}")),
        refresh_token: Some(format!("quota-refresh-{legacy}")),
        id_token: None,
        token_type: Some("Bearer".into()),
        granted_scopes: vec![],
        issued_at: Some(chrono::Utc::now().timestamp()),
        expires_at: Some(expires_at),
    })
    .unwrap();
    assert!(service
        .replace_bundle_cas(
            &credential.credential_id,
            credential.generation,
            credential.refresh_owner,
            bundle,
        )
        .unwrap());
    service
        .repository
        .get_credential(&credential.credential_id)
        .unwrap()
        .unwrap()
}

fn seed_proxy(
    service: &ManagedAuthService<MemorySecretBackend>,
    legacy: &str,
    subject: &str,
    provider: ManagedAuthProvider,
    make_default: bool,
) -> CredentialRecord {
    let credential = service
        .provision_legacy_credential(input(
            legacy,
            subject,
            provider,
            CredentialPurpose::ProxyUpstream,
            Some(ManagedAuthConsumer::FyagentProxy),
            RefreshOwner::Fyagent,
            make_default,
        ))
        .unwrap();
    install_access(
        service,
        &credential,
        legacy,
        chrono::Utc::now().timestamp() + 3600,
    )
}

fn seed_native(
    service: &ManagedAuthService<MemorySecretBackend>,
    legacy: &str,
    subject: &str,
    provider: ManagedAuthProvider,
    (purpose, consumer, owner): (CredentialPurpose, ManagedAuthConsumer, RefreshOwner),
    expires_at: i64,
) -> CredentialRecord {
    let credential = service
        .provision_legacy_credential(input(
            legacy,
            subject,
            provider,
            purpose,
            Some(consumer),
            owner,
            false,
        ))
        .unwrap();
    install_access(service, &credential, legacy, expires_at)
}

impl ManagedAuthService<MemorySecretBackend> {
    pub(in crate::services::managed_auth) async fn assert_exchange_quota(&self, account: &str) {
        let mut queried = false;
        let quota = self
            .get_account_quota_with(account, |access| {
                queried = true;
                assert!(!access.access_token().is_empty());
                async { Ok(success_quota()) }
            })
            .await
            .unwrap();
        assert!(queried);
        assert_eq!(quota.account_id, account);
    }
}

fn success_quota() -> SubscriptionQuota {
    SubscriptionQuota {
        tool: "codex_oauth".into(),
        credential_status: SubscriptionCredentialStatus::Valid,
        credential_message: Some("credential_message sentinel".into()),
        success: true,
        tiers: vec![QuotaTier {
            name: "five_hour".into(),
            utilization: 12.0,
            resets_at: Some("2026-09-09T15:00:00+00:00".into()),
            used_value_usd: None,
            max_value_usd: None,
        }],
        extra_usage: None,
        reset_credits: None,
        credits_balance: None,
        error: Some("raw quota.error access_token=sk-leak".into()),
        queried_at: Some(1),
    }
}

fn leak_text(value: &ManagedAuthAccountQuota) -> String {
    serde_json::to_string(value).unwrap().to_ascii_lowercase()
}

#[test]
fn quota_uses_exact_account_and_ignores_default_sibling() {
    let (service, _dir) = service();
    let default_account = seed_proxy(
        &service,
        "alpha",
        "quota-subject-alpha",
        ManagedAuthProvider::Openai,
        true,
    );
    let selected = seed_proxy(
        &service,
        "beta",
        "quota-subject-beta",
        ManagedAuthProvider::Openai,
        false,
    );
    assert_ne!(default_account.identity_id, selected.identity_id);
    let seen = Mutex::new(Vec::new());
    let quota = runtime()
        .block_on(
            service.get_account_quota_with(&selected.identity_id, |access| {
                seen.lock().unwrap().push((
                    access.provider(),
                    access.access_token().to_string(),
                    access.routing_subject().map(str::to_string),
                ));
                async { Ok(success_quota()) }
            }),
        )
        .expect("selected quota");
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, ManagedAuthProvider::Openai);
    assert_eq!(seen[0].1, "quota-access-beta");
    assert_eq!(seen[0].2.as_deref(), Some("quota-subject-beta"));
    assert_eq!(quota.account_id, selected.identity_id);
    assert_ne!(quota.account_id, default_account.identity_id);
    assert_eq!(quota.provider, ManagedAuthProvider::Openai);
    assert_eq!(quota.status, ManagedAuthQuotaStatus::Available);
    assert_eq!(quota.reason_code, None);
    assert_eq!(quota.windows[0].window_id, "five_hour");
    assert_eq!(quota.windows[0].remaining_percent, 88);
    assert_eq!(
        quota.windows[0].resets_at.as_deref(),
        Some("2026-09-09T15:00:00Z")
    );
}

#[test]
fn quota_admits_ready_native_access_for_exact_account() {
    let (service, _dir) = service();
    let default_proxy = seed_proxy(
        &service,
        "alpha",
        "quota-subject-alpha",
        ManagedAuthProvider::Openai,
        true,
    );
    let native = seed_native(
        &service,
        "native",
        "quota-subject-native",
        ManagedAuthProvider::Openai,
        (
            CredentialPurpose::CodexNative,
            ManagedAuthConsumer::Codex,
            RefreshOwner::CodexNative,
        ),
        chrono::Utc::now().timestamp() + 3600,
    );
    let opencode = seed_native(
        &service,
        "opencode",
        "quota-subject-opencode",
        ManagedAuthProvider::Xai,
        (
            CredentialPurpose::OpencodeProvider,
            ManagedAuthConsumer::Opencode,
            RefreshOwner::Opencode,
        ),
        chrono::Utc::now().timestamp() + 3600,
    );
    let seen = Mutex::new(Vec::new());
    let quota = runtime()
        .block_on(
            service.get_account_quota_with(&native.identity_id, |access| {
                seen.lock().unwrap().push((
                    access.provider(),
                    access.access_token().to_string(),
                    access.routing_subject().map(str::to_string),
                ));
                async { Ok(success_quota()) }
            }),
        )
        .expect("native quota");
    let opencode_quota = runtime()
        .block_on(
            service.get_account_quota_with(&opencode.identity_id, |access| {
                seen.lock().unwrap().push((
                    access.provider(),
                    access.access_token().to_string(),
                    access.routing_subject().map(str::to_string),
                ));
                async { Ok(success_quota()) }
            }),
        )
        .expect("opencode quota");
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].1, "quota-access-native");
    assert_eq!(seen[0].2.as_deref(), Some("quota-subject-native"));
    assert_eq!(seen[1].1, "quota-access-opencode");
    assert_eq!(quota.account_id, native.identity_id);
    assert_ne!(quota.account_id, default_proxy.identity_id);
    assert_eq!(opencode_quota.account_id, opencode.identity_id);

    let rejected = runtime()
        .block_on(
            service.get_account_quota_with(&native.identity_id, |_| async {
                Ok(SubscriptionQuota::error(
                    "codex_oauth",
                    SubscriptionCredentialStatus::Expired,
                    "upstream rejected the token".into(),
                ))
            }),
        )
        .unwrap();
    assert_eq!(
        rejected.status,
        ManagedAuthQuotaStatus::NativeRefreshRequired
    );
    let current = service
        .repository
        .get_credential(&native.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(current.refresh_owner, RefreshOwner::CodexNative);
    assert_eq!(current.generation, native.generation);
    assert_eq!(current.status, CredentialStatus::Ready);
    assert_eq!(quota.status, ManagedAuthQuotaStatus::Available);
}

#[test]
fn quota_expired_native_access_does_not_refresh() {
    let (service, _dir) = service();
    let native = seed_native(
        &service,
        "stale-native",
        "quota-subject-stale",
        ManagedAuthProvider::Openai,
        (
            CredentialPurpose::CodexNative,
            ManagedAuthConsumer::Codex,
            RefreshOwner::CodexNative,
        ),
        chrono::Utc::now().timestamp() - 120,
    );
    let queried = Arc::new(Mutex::new(false));
    let quota = runtime()
        .block_on(service.get_account_quota_with(&native.identity_id, |_| {
            *queried.lock().unwrap() = true;
            async { Ok(success_quota()) }
        }))
        .expect("expired native");
    assert!(!*queried.lock().unwrap());
    assert_eq!(quota.account_id, native.identity_id);
    assert_eq!(quota.status, ManagedAuthQuotaStatus::NativeRefreshRequired);
    assert_eq!(quota.reason_code, None);
    assert!(quota.windows.is_empty());
    let current = service
        .repository
        .get_credential(&native.credential_id)
        .unwrap()
        .unwrap();
    assert_eq!(current.status, CredentialStatus::Ready);
    assert_eq!(current.refresh_owner, RefreshOwner::CodexNative);
    let text = leak_text(&quota);
    assert!(!text.contains("quota-access-stale-native"));
    assert!(!text.contains("quota-refresh-stale-native"));
}

#[test]
fn quota_rejects_unsupported_provider() {
    let (service, _dir) = service();
    let copilot = service
        .provision_legacy_credential(input(
            "copilot",
            "quota-subject-copilot",
            ManagedAuthProvider::GithubCopilot,
            CredentialPurpose::Copilot,
            Some(ManagedAuthConsumer::FyagentProxy),
            RefreshOwner::Fyagent,
            true,
        ))
        .unwrap();
    let queried = Arc::new(Mutex::new(false));
    let copilot_error = runtime()
        .block_on(service.get_account_quota_with(&copilot.identity_id, |_| {
            *queried.lock().unwrap() = true;
            async { Ok(success_quota()) }
        }))
        .expect_err("copilot");
    assert_eq!(
        copilot_error.reason_code,
        ManagedAuthReasonCode::ProviderNotSupported
    );
    assert!(!*queried.lock().unwrap());
}

#[test]
fn quota_dto_omits_raw_secret_and_upstream_error() {
    let (service, _dir) = service();
    let selected = seed_proxy(
        &service,
        "gamma",
        "quota-subject-gamma",
        ManagedAuthProvider::Xai,
        true,
    );
    let quota = runtime()
        .block_on(
            service.get_account_quota_with(&selected.identity_id, |access| {
                assert_eq!(access.provider(), ManagedAuthProvider::Xai);
                assert_eq!(access.access_token(), "quota-access-gamma");
                async {
                    Ok(SubscriptionQuota::error(
                        "xai_oauth",
                        SubscriptionCredentialStatus::Valid,
                        "raw quota.error refresh_token=rt-secret secret_ref=vault".into(),
                    ))
                }
            }),
        )
        .expect("mapped failure");
    assert_eq!(quota.account_id, selected.identity_id);
    assert_eq!(quota.status, ManagedAuthQuotaStatus::Unavailable);
    assert_eq!(
        quota.reason_code,
        Some(ManagedAuthReasonCode::ObserverUnavailable)
    );
    assert!(quota.windows.is_empty());
    let text = leak_text(&quota);
    for forbidden in [
        "access_token",
        "refresh_token",
        "secret_ref",
        "secretref",
        "quota-access-gamma",
        "quota-refresh-gamma",
        "rt-secret",
        "credential_message",
        "raw quota.error",
        "xai_oauth",
    ] {
        assert!(!text.contains(forbidden), "{forbidden} leaked: {text}");
    }
}

#[test]
fn quota_dto_binds_requested_account_id() {
    let (service, _dir) = service();
    let first = seed_proxy(
        &service,
        "one",
        "quota-subject-one",
        ManagedAuthProvider::Openai,
        true,
    );
    let second = seed_proxy(
        &service,
        "two",
        "quota-subject-two",
        ManagedAuthProvider::Openai,
        false,
    );
    let quota = runtime()
        .block_on(
            service.get_account_quota_with(&second.identity_id, |access| {
                assert_eq!(access.access_token(), "quota-access-two");
                assert_eq!(access.routing_subject(), Some("quota-subject-two"));
                async { Ok(success_quota()) }
            }),
        )
        .expect("bound");
    assert_eq!(quota.account_id, second.identity_id);
    assert_ne!(quota.account_id, first.identity_id);
    let value = serde_json::to_value(&quota).unwrap();
    let keys: std::collections::BTreeSet<_> = value.as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        keys,
        [
            "accountId",
            "checkedAt",
            "contractVersion",
            "provider",
            "reasonCode",
            "status",
            "windows",
        ]
        .into_iter()
        .map(str::to_string)
        .collect()
    );
}

#[test]
fn quota_nonfinite_windows_are_not_success() {
    let mut quota = success_quota();
    quota.tiers[0].utilization = f64::NAN;
    let mapped = map_subscription_quota(
        "ma1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ManagedAuthProvider::Openai,
        Ok(quota),
    );
    assert_eq!(mapped.status, ManagedAuthQuotaStatus::Unavailable);
    assert_eq!(
        mapped.reason_code,
        Some(ManagedAuthReasonCode::ObserverUnavailable)
    );
    assert!(mapped.windows.is_empty());
}

#[test]
fn quota_rejects_response_when_another_writer_rotated_during_observation() {
    let (service, _dir) = service();
    let c = seed_proxy(
        &service,
        "epoch",
        "quota-epoch",
        ManagedAuthProvider::Openai,
        true,
    );
    let observed = runtime().block_on(service.get_account_quota_with(&c.identity_id, |_| async {
        // Simulate a different writer that does not share this process's async lock.
        assert!(service
            .repository
            .update_secret_cas(
                &c.credential_id,
                c.generation,
                c.refresh_owner,
                c.generation + 1,
                c.secret_handle.version(),
                c.access_expires_at,
                c.status,
                chrono::Utc::now().timestamp(),
                None,
            )
            .unwrap());
        Ok(success_quota())
    }));
    assert_eq!(
        observed.unwrap_err().reason_code,
        ManagedAuthReasonCode::ExternalChangeDetected
    );
}

#[test]
fn quota_coalesces_only_simultaneous_queries_for_the_same_account() {
    let (service, _dir) = service();
    let a = seed_proxy(
        &service,
        "first",
        "quota-first",
        ManagedAuthProvider::Openai,
        true,
    );
    let b = seed_proxy(
        &service,
        "second",
        "quota-second",
        ManagedAuthProvider::Openai,
        false,
    );
    let calls = std::cell::Cell::new(0);
    let query = |_| async {
        calls.set(calls.get() + 1);
        tokio::task::yield_now().await;
        Ok(success_quota())
    };
    runtime().block_on(async {
        let (first, second, other) = tokio::join!(
            service.get_account_quota_with(&a.identity_id, query),
            service.get_account_quota_with(&a.identity_id, query),
            service.get_account_quota_with(&b.identity_id, query),
        );
        assert_eq!(first.unwrap(), second.unwrap());
        assert_eq!(other.unwrap().account_id, b.identity_id);
        assert_eq!(calls.get(), 2);
        service
            .get_account_quota_with(&a.identity_id, query)
            .await
            .unwrap();
        assert_eq!(calls.get(), 3);
    });
}

#[test]
fn quota_stale_retains_the_verified_windows_only_until_the_generation_changes() {
    let (service, _dir) = service();
    let c = seed_proxy(
        &service,
        "stale",
        "quota-stale",
        ManagedAuthProvider::Openai,
        true,
    );
    let rt = runtime();
    let mut windows = success_quota();
    windows.tiers.push(QuotaTier {
        name: "seven_day".into(),
        utilization: 58.0,
        resets_at: None,
        used_value_usd: None,
        max_value_usd: None,
    });
    let fresh = rt
        .block_on(service.get_account_quota_with(&c.identity_id, |_| async { Ok(windows) }))
        .unwrap();
    let fail = || {
        rt.block_on(service.get_account_quota_with(&c.identity_id, |_| async {
            Err("secret upstream details".into())
        }))
        .unwrap()
    };
    let stale = fail();
    assert_eq!(stale.windows, fresh.windows);
    assert_eq!(stale.windows.len(), 2);
    assert_eq!(stale.checked_at, fresh.checked_at);
    assert_eq!(serde_json::to_value(&stale).unwrap()["status"], "stale");
    assert_eq!(
        stale.reason_code,
        Some(ManagedAuthReasonCode::ObserverUnavailable)
    );
    assert!(!leak_text(&stale).contains("secret"));
    install_access(
        &service,
        &c,
        "new-epoch",
        chrono::Utc::now().timestamp() + 3600,
    );
    let failed = fail();
    assert!(failed.windows.is_empty());
    assert_eq!(failed.status, ManagedAuthQuotaStatus::Unavailable);
}

#[test]
fn quota_projects_closed_plan_and_windows_to_the_same_tray_account() {
    use crate::services::subscription::QuotaDetails;
    let (service, _dir) = service();
    let provider = ManagedAuthProvider::Openai;
    let c = seed_proxy(&service, "bound", "quota-bound", provider, true);
    let rt = runtime();
    let read = |plan, quota| {
        rt.block_on(service.observe_quota(&c.identity_id, |_| async move {
            Ok((
                quota,
                QuotaDetails {
                    plan: Some(plan),
                    retry_at: None,
                },
            ))
        }))
        .unwrap()
    };
    let mut both = success_quota();
    let mut day = both.tiers[0].clone();
    day.name = "seven_day".into();
    day.utilization = 58.0;
    both.tiers.push(day);
    let first = read("ChatGPT Plus", both);
    assert_eq!(first.plan_summary, Some("ChatGPT Plus"));
    let account = service
        .observe_overview_inner_with_proxy_observer(|_, _, _| None)
        .unwrap()
        .accounts
        .remove(0);
    assert_eq!(account.plan_summary.as_deref(), first.plan_summary);
    assert_eq!(
        account.quota_summary.as_deref(),
        Some("5 小时剩余 88% · 7 天剩余 42%")
    );
    let label = service
        .tray_quota_summary(provider, &c.identity_id)
        .unwrap();
    assert_eq!(label, "ChatGPT Plus · 5 小时剩余 88% · 7 天剩余 42%");
    assert_eq!(service.tray_quota_summary(provider, "bound"), Some(label));
    assert_eq!(service.tray_quota_summary(provider, "other"), None);
    assert_eq!(
        service.tray_quota_summary(ManagedAuthProvider::Xai, "bound"),
        None
    );
    read("ChatGPT Pro", success_quota());
    assert_eq!(
        service.tray_quota_summary(provider, "bound").as_deref(),
        Some("ChatGPT Pro · 5 小时剩余 88%")
    );
    let mut no_limit = success_quota();
    no_limit.tiers.clear();
    let missing = read("ChatGPT Pro", no_limit);
    assert!(missing.windows.is_empty());
    assert_eq!(missing.status, ManagedAuthQuotaStatus::Unavailable);
    install_access(&service, &c, "next", chrono::Utc::now().timestamp() + 3600);
    assert_eq!(service.tray_quota_summary(provider, "bound"), None);
}

#[test]
fn quota_server_cooldown_blocks_only_the_bound_grant_without_blind_retries() {
    use crate::services::subscription::QuotaDetails;
    let (service, _dir) = service();
    let provider = ManagedAuthProvider::Openai;
    let a = seed_proxy(&service, "limited", "quota-limited", provider, true);
    let b = seed_proxy(&service, "other", "quota-other", provider, false);
    let rt = runtime();
    rt.block_on(service.get_account_quota_with(&a.identity_id, |_| async { Ok(success_quota()) }))
        .unwrap();
    let stale = rt
        .block_on(service.observe_quota(&a.identity_id, |_| async {
            Ok((
                SubscriptionQuota::error(
                    "codex_oauth",
                    SubscriptionCredentialStatus::Valid,
                    "private server body".into(),
                ),
                QuotaDetails {
                    plan: None,
                    retry_at: Some(chrono::Utc::now().timestamp() + 90),
                },
            ))
        }))
        .unwrap();
    assert_eq!(stale.status, ManagedAuthQuotaStatus::Stale);
    assert_eq!(
        stale.reason_code,
        Some(ManagedAuthReasonCode::RefreshRateLimited)
    );
    // A shorter local pause ending cannot cancel the server's quota window.
    service
        .publish_grant_state(
            &a,
            GrantState::Active,
            GrantState::Cooling {
                retry_at: chrono::Utc::now().timestamp() - 1,
                attempts: 1,
                server: false,
            },
        )
        .unwrap();
    let cached = rt
        .block_on(service.get_account_quota_with(&a.identity_id, |_| async {
            panic!("cooldown must not query")
        }))
        .unwrap();
    assert_eq!(cached, stale);
    assert!(service
        .tray_quota_summary(provider, "limited")
        .unwrap()
        .contains("已过时"));
    let other = rt
        .block_on(service.get_account_quota_with(&b.identity_id, |_| async { Ok(success_quota()) }))
        .unwrap();
    assert_eq!(other.status, ManagedAuthQuotaStatus::Available);
}

#[test]
fn quota_deleted_during_refresh_cannot_restore_a_reading_or_a_tray_label() {
    let (service, _dir) = service();
    let provider = ManagedAuthProvider::Openai;
    let c = seed_proxy(&service, "removed", "quota-removed", provider, true);
    let rt = runtime();
    rt.block_on(service.get_account_quota_with(&c.identity_id, |_| async { Ok(success_quota()) }))
        .unwrap();
    assert!(service.tray_quota_summary(provider, "removed").is_some());
    let late = rt.block_on(service.get_account_quota_with(&c.identity_id, |_| async {
        service
            .repository
            .remove_credential(&c.credential_id)
            .unwrap()
            .unwrap();
        Ok(success_quota())
    }));
    assert_eq!(
        late.unwrap_err().reason_code,
        ManagedAuthReasonCode::ExternalChangeDetected
    );
    assert!(service
        .observe_overview_inner_with_proxy_observer(|_, _, _| None)
        .unwrap()
        .accounts
        .is_empty());
    assert_eq!(service.tray_quota_summary(provider, "removed"), None);
}

fn quota_access_failure(server: bool, manual: bool) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (service, _dir) = service();
    let c = seed_proxy(
        &service,
        "access-failed",
        "quota-access-failed",
        ManagedAuthProvider::Openai,
        true,
    );
    let calls = AtomicUsize::new(0);
    let rt = runtime();
    let fresh = rt
        .block_on(service.get_account_quota_with(&c.identity_id, |_| async { Ok(success_quota()) }))
        .unwrap();
    let resolve = |row| {
        service.resolve_credential_access_with(
            row,
            Some("quota-access-access-failed"),
            |_, _| async {
                calls.fetch_add(1, Ordering::SeqCst);
                if server {
                    Err(ProxyRefreshFailure::RateLimited(
                        chrono::Utc::now().timestamp() + 90,
                    ))
                } else {
                    Err(ProxyRefreshFailure::Retriable)
                }
            },
        )
    };
    let observe = || {
        rt.block_on(service.observe_quota_using(
            &c.identity_id,
            |_| async { panic!("billing must not run while access is cooling") },
            resolve,
        ))
    };
    let first = observe();
    let again = observe();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    for reading in [first, again] {
        let stale = reading.expect("a cooling credential is not an expired login");
        assert_eq!(stale.status, ManagedAuthQuotaStatus::Stale);
        assert_eq!(
            stale.reason_code,
            Some(if server {
                ManagedAuthReasonCode::RefreshRateLimited
            } else {
                ManagedAuthReasonCode::ObserverUnavailable
            })
        );
        assert_eq!(stale.windows, fresh.windows);
        assert_eq!(stale.checked_at, fresh.checked_at);
    }
    assert!(service
        .tray_quota_summary(c.provider, "access-failed")
        .unwrap()
        .contains("已过时"));
    let account = service
        .observe_overview_inner_with_proxy_observer(|_, _, _| None)
        .unwrap()
        .accounts
        .remove(0);
    assert_eq!(account.health, ManagedAuthHealth::Ready);
    assert!(account.quota_summary.unwrap().contains("已过时"));
    // A rejected access token may still have time left on its clock. The
    // first request after the pause must renew it rather than reuse it.
    if manual {
        let connection = service
            .overview()
            .connections
            .into_iter()
            .find(|c| c.consumer == ManagedAuthConsumer::FyagentProxy)
            .unwrap();
        assert!(connection
            .reason_codes
            .contains(&ManagedAuthReasonCode::RefreshPaused));
        let request = ManagedAuthConnectionActionRequest {
            connection_id: connection.connection_id,
            expected_revision: connection.revision,
            action: ManagedAuthConnectionAction::Refresh,
            account_id: None,
        };
        service.apply_connection_action(&request, None).unwrap();
    } else {
        let old = fence::read_state(&service.secrets, &c).unwrap();
        let GrantState::Cooling { attempts, .. } = old else {
            panic!("expected an active pause")
        };
        service
            .publish_grant_state(
                &c,
                old,
                GrantState::Cooling {
                    retry_at: chrono::Utc::now().timestamp() - 1,
                    attempts,
                    server,
                },
            )
            .unwrap();
    }
    let resumed = rt
        .block_on(service.observe_quota_using(
            &c.identity_id,
            |access| async move {
                assert_eq!(access.access_token(), "renewed-after-pause");
                Ok((
                    success_quota(),
                    crate::services::subscription::QuotaDetails::default(),
                ))
            },
            |row| {
                service.resolve_credential_access_with(row, None, |_, _| async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(RefreshedGrant {
                        access_token: "renewed-after-pause".into(),
                        refresh_token: Some("fixture-after-pause".into()),
                        id_token: None,
                        expires_in: Some(3600),
                    })
                })
            },
        ))
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(resumed.status, fresh.status);
    assert_eq!(resumed.windows, fresh.windows);
}

#[test]
fn quota_manual_resume_renews_rejected_access_before_reuse() {
    quota_access_failure(false, true);
}

#[test]
fn quota_preserves_windows_when_access_refresh_returns_429() {
    quota_access_failure(true, false);
}

#[test]
fn quota_preserves_windows_when_access_refresh_temporarily_fails() {
    quota_access_failure(false, false);
}

#[test]
fn quota_version_changes_with_proxy_when_newer_native_login_owns_the_action_revision() {
    let (service, _dir) = service();
    let provider = ManagedAuthProvider::Openai;
    let proxy = seed_proxy(&service, "proxy", "same-member", provider, true);
    let mut native = input(
        "later-codex",
        "same-member",
        provider,
        CredentialPurpose::CodexNative,
        Some(ManagedAuthConsumer::Codex),
        RefreshOwner::CodexNative,
        false,
    );
    native.authenticated_at += 300;
    let native = service.provision_legacy_credential(native).unwrap();
    install_access(
        &service,
        &native,
        "later-codex",
        chrono::Utc::now().timestamp() + 3600,
    );
    let rows = service.credentials_for_account(&proxy.identity_id).unwrap();
    assert_eq!(rows[0].credential.credential_id, native.credential_id);
    let read = || {
        service
            .observe_overview_inner_with_proxy_observer(|_, _, _| None)
            .unwrap()
            .accounts
            .remove(0)
    };
    let rt = runtime();
    rt.block_on(
        service.get_account_quota_with(&proxy.identity_id, |access| {
            assert_eq!(access.credential.credential_id, proxy.credential_id);
            async { Ok(success_quota()) }
        }),
    )
    .unwrap();
    let first = read();
    assert_eq!(first.revision, account_revision(&rows[0]));
    let preview = service
        .preview_account_removal(&proxy.identity_id, &first.revision)
        .unwrap();
    install_access(
        &service,
        &proxy,
        "rotated",
        chrono::Utc::now().timestamp() + 3600,
    );
    let rotated = read();
    assert_eq!(first.revision, rotated.revision);
    assert_ne!(
        preview.preview_id,
        service
            .preview_account_removal(&proxy.identity_id, &rotated.revision)
            .unwrap()
            .preview_id
    );
    assert_ne!(
        serde_json::to_value(&first).unwrap()["quotaRevision"],
        serde_json::to_value(&rotated).unwrap()["quotaRevision"]
    );
    assert!(rotated.quota_summary.is_none());
}
