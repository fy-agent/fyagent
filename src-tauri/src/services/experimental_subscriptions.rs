//! Experimental subscription consent is scoped to a native account, consumer,
//! adapter, permission set, risk disclosure and this installation. An API key or
//! a vendor's own login never enters this path.
use super::managed_auth::{billing_identity, proxy_credential_ready};
use crate::{database::Database, provider::Provider};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(crate) const BLOCKED: &str = "experimental_subscription_policy_blocked";
const KEY: &str = "experimental_subscription_ledger_v1";
const RISK: &str = "2026-12-13.2";
const SCOPE: &str = "managed_proxy/v1:catalog,configure,local_forward";
const ADAPTER_MANAGED_PROXY: &str = "managed_proxy";
const TARGETS: [&str; 5] = ["codex", "claude", "grokbuild", "opencode", "workbuddy"];
const BLOCKED_PROVIDERS: [&str; 2] = ["claude", "gemini"];
const OPENAI_TERMS_URL: &str = "https://openai.com/policies/terms-of-use/";
const CLAUDE_TERMS_URL: &str = "https://www.anthropic.com/legal/consumer-terms";
const REASON_PAUSED: &str = "paused_by_maintainer";
const REASON_VENDOR_BLOCKED: &str = "vendor_subscription_proxy_blocked";
const ALT_OFFICIAL_OR_API_KEY: &str = "official_login_or_api_key";

const CONFLICT_EXTERNAL_DRIFT: &str = "external_drift_conflict";
const CONFLICT_PROOF_UNAVAILABLE: &str = "restore_proof_unavailable";
const CONFLICT_CONFIG_UNREADABLE: &str = "config_unreadable";
const CONFLICT_STATE_INCOMPLETE: &str = "restore_state_incomplete";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Policy {
    OptInWithConsent,
    PausedByMaintainer,
    HardBlocked,
}

fn policy(db: &Database, provider: &str, target: &str) -> Policy {
    if !matches!(provider, "openai" | "xai") || !TARGETS.contains(&target) {
        return Policy::HardBlocked;
    }
    // Only a native policy flag can pause a capability. This is re-read at
    // dispatch as well as at bind time. A malformed flag must not opt in.
    match db.get_setting(&format!(
        "experimental_subscription_pause_v1:{provider}:{target}"
    )) {
        Ok(None) => Policy::OptInWithConsent,
        _ => Policy::PausedByMaintainer,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Capability {
    provider: &'static str,
    target: &'static str,
    policy: Policy,
    adapter: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason_code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recommended_alternative: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    terms_url: Option<&'static str>,
}

fn provider_terms_url(provider: &str) -> Option<&'static str> {
    match provider {
        "openai" => Some(OPENAI_TERMS_URL),
        "claude" => Some(CLAUDE_TERMS_URL),
        _ => None,
    }
}

fn capability_entry(provider: &'static str, target: &'static str, policy: Policy) -> Capability {
    let (reason_code, recommended_alternative) = match policy {
        Policy::OptInWithConsent => (None, None),
        Policy::PausedByMaintainer => (Some(REASON_PAUSED), Some(ALT_OFFICIAL_OR_API_KEY)),
        Policy::HardBlocked => (Some(REASON_VENDOR_BLOCKED), Some(ALT_OFFICIAL_OR_API_KEY)),
    };
    Capability {
        provider,
        target,
        policy,
        adapter: ADAPTER_MANAGED_PROXY,
        reason_code,
        recommended_alternative,
        terms_url: provider_terms_url(provider),
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    visible: bool,
    risk_version: &'static str,
    capabilities: Vec<Capability>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Accept {
    provider: String,
    target: String,
    account_id: String,
    risk_version: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Accepted {
    pub(crate) consent_id: String,
    risk_version: &'static str,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ModelScope {
    pub(crate) target: String,
    pub(crate) consent_id: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    visible: bool,
    records: Vec<Record>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: String,
    provider: String,
    target: String,
    subject: String,
    risk_version: String,
    risk_hash: String,
    accepted_at: i64,
    revoked_at: Option<i64>,
}

pub(crate) type Result<T> = std::result::Result<T, &'static str>;

fn ledger(db: &Database) -> Result<(Option<String>, Ledger)> {
    let raw = db.get_setting(KEY).map_err(|_| BLOCKED)?;
    let value = match &raw {
        Some(v) => serde_json::from_str(v).map_err(|_| BLOCKED)?,
        None => Ledger::default(),
    };
    Ok((raw, value))
}

fn update(db: &Database, edit: impl FnOnce(&mut Ledger)) -> Result<()> {
    let (old, mut next) = ledger(db)?;
    edit(&mut next);
    let json = serde_json::to_string(&next).map_err(|_| BLOCKED)?;
    db.exchange_subscription_ledger(old.as_deref(), &json)
        .map_err(|_| BLOCKED)?;
    if db.get_setting(KEY).map_err(|_| BLOCKED)?.as_deref() != Some(&json) {
        return Err(BLOCKED);
    }
    Ok(())
}

pub(crate) fn snapshot(db: &Database) -> Result<Snapshot> {
    let visible = ledger(db)?.1.visible;
    let mut capabilities = vec![];
    for provider in ["openai", "xai"] {
        for target in TARGETS {
            capabilities.push(capability_entry(
                provider,
                target,
                policy(db, provider, target),
            ));
        }
    }
    for provider in BLOCKED_PROVIDERS {
        for target in TARGETS {
            capabilities.push(capability_entry(provider, target, Policy::HardBlocked));
        }
    }
    Ok(Snapshot {
        visible,
        risk_version: RISK,
        capabilities,
    })
}

pub(crate) fn set_visible(db: &Database, visible: bool) -> Result<Snapshot> {
    if visible {
        db.ensure_route_incarnation().map_err(|_| BLOCKED)?;
    }
    update(db, |ledger| {
        ledger.visible = visible;
        if !visible {
            revoke(ledger, |_| true);
        }
    })?;
    snapshot(db)
}

fn revoke(ledger: &mut Ledger, select: impl Fn(&Record) -> bool) {
    let now = chrono::Utc::now().timestamp_millis();
    for row in &mut ledger.records {
        if row.revoked_at.is_none() && select(row) {
            row.revoked_at = Some(now);
        }
    }
}
pub(crate) fn revoke_target(db: &Database, target: &str) -> Result<()> {
    update(db, |ledger| revoke(ledger, |row| row.target == target))
}

fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn risk_hash() -> String {
    digest(&format!("{SCOPE}\0{RISK}"))
}

#[derive(Clone, Copy)]
enum Account<'a> {
    Identity(&'a str),
    Legacy(&'a str),
}

// Read only non-secret account metadata. Do not resolve a vault entry, start
// a listener or create a proxy key while checking the user's selection.
fn subject(db: &Database, provider: &str, account: Account<'_>) -> Result<String> {
    let incarnation = db.route_incarnation().map_err(|_| BLOCKED)?;
    let mut rows = db
        .managed_auth_list_all_credentials()
        .map_err(|_| BLOCKED)?
        .into_iter()
        .filter(|row| {
            let c = &row.credential;
            c.provider.as_str() == provider
                && row.identity.provider == c.provider
                && row.identity.identity_id == c.identity_id
                && proxy_credential_ready(c)
                && billing_identity(&row.identity).is_some()
                && match account {
                    Account::Identity(id) => id == row.identity.identity_id,
                    Account::Legacy(id) => id == c.legacy_account_id,
                }
        });
    let row = rows.next().ok_or("account_unavailable")?;
    if rows.next().is_some() {
        return Err(BLOCKED);
    }
    Ok(digest(&format!(
        "{incarnation}\0{}\0{}\0{}",
        row.identity.identity_id, row.credential.credential_id, row.credential.legacy_account_id
    )))
}

pub(crate) fn binding_account_ready(
    db: &Database,
    account: &str,
    provider: &str,
    credential: &str,
    legacy: &str,
) -> bool {
    let Ok(incarnation) = db.route_incarnation() else {
        return false;
    };
    let expected = digest(&format!("{incarnation}\0{account}\0{credential}\0{legacy}"));
    subject(db, provider, Account::Identity(account)).is_ok_and(|s| s == expected)
}

pub(crate) fn accept(db: &Database, request: Accept) -> Result<Accepted> {
    let Accept {
        provider,
        target,
        account_id,
        risk_version,
    } = request;
    if risk_version != RISK {
        return Err("risk_version_mismatch");
    }
    if !ledger(db)?.1.visible || policy(db, &provider, &target) != Policy::OptInWithConsent {
        return Err(BLOCKED);
    }
    let subject = subject(db, &provider, Account::Identity(&account_id))?;
    let id = Uuid::new_v4().to_string();
    let row = Record {
        id: id.clone(),
        provider,
        target: target.clone(),
        subject,
        risk_version,
        risk_hash: risk_hash(),
        accepted_at: chrono::Utc::now().timestamp_millis(),
        revoked_at: None,
    };
    update(db, |ledger| {
        if !ledger.visible {
            return;
        }
        revoke(ledger, |old| old.target == row.target);
        ledger.records.push(row);
    })?;
    require(db, &account_id, &target, Some(&id))?;
    Ok(Accepted {
        consent_id: id,
        risk_version: RISK,
    })
}

fn permits(
    db: &Database,
    target: &str,
    account: Account<'_>,
    provider: Option<&str>,
    consent: Option<&str>,
) -> Result<String> {
    let (_, ledger) = ledger(db)?;
    if !ledger.visible || !TARGETS.contains(&target) {
        return Err(BLOCKED);
    }
    for row in ledger.records.iter().rev() {
        if row.target != target
            || row.revoked_at.is_some()
            || row.risk_version != RISK
            || row.risk_hash != risk_hash()
            || provider.is_some_and(|p| p != row.provider)
            || consent.is_some_and(|id| id != row.id)
            || policy(db, &row.provider, target) != Policy::OptInWithConsent
        {
            continue;
        }
        if subject(db, &row.provider, account).is_ok_and(|s| s == row.subject) {
            return Ok(row.provider.clone());
        }
    }
    Err(BLOCKED)
}

pub(crate) fn require(
    db: &Database,
    account: &str,
    target: &str,
    consent: Option<&str>,
) -> Result<String> {
    let consent = consent.ok_or(BLOCKED)?;
    permits(db, target, Account::Identity(account), None, Some(consent))
}

pub(crate) fn allowed(db: &Database, target: &str, provider: &Provider) -> bool {
    if !provider.uses_subscription_proxy() {
        return true;
    }
    proxy_identity(provider).is_some_and(|(source, id)| {
        permits(db, target, Account::Legacy(&id), Some(source), None).is_ok()
    })
}

fn proxy_identity(provider: &Provider) -> Option<(&'static str, String)> {
    let (kind, source) = if provider.is_xai_oauth() {
        ("xai_oauth", "xai")
    } else {
        ("codex_oauth", "openai")
    };
    let legacy = provider
        .meta
        .as_ref()
        .and_then(|m| m.managed_account_id_for(kind))?;
    Some((source, legacy))
}
pub(crate) fn workbuddy_allowed(db: &Database, account: &str, provider: &str) -> bool {
    permits(
        db,
        "workbuddy",
        Account::Identity(account),
        Some(provider),
        None,
    )
    .is_ok()
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisconnectConflict {
    pub(crate) reason_code: &'static str,
    pub(crate) affected_paths: Vec<String>,
    pub(crate) guidance: &'static str,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Disconnect {
    pub(crate) disconnected: bool,
    pub(crate) restored: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) conflict: Option<DisconnectConflict>,
}

impl Disconnect {
    const ABSENT: Self = Self {
        disconnected: false,
        restored: false,
        conflict: None,
    };
    const RESTORED: Self = Self {
        disconnected: true,
        restored: true,
        conflict: None,
    };
    fn stopped(conflict: DisconnectConflict) -> Self {
        Self {
            disconnected: true,
            restored: false,
            conflict: Some(conflict),
        }
    }
}

fn affected_paths(target: &str) -> Vec<String> {
    let paths: Vec<std::path::PathBuf> = match target {
        "claude" => vec![crate::config::get_claude_settings_path()],
        "codex" => vec![
            crate::codex_config::get_codex_config_path(),
            crate::codex_config::get_codex_model_catalog_path(),
        ],
        "grokbuild" => vec![crate::grok_config::get_grok_config_path()],
        "opencode" => crate::opencode_config::get_opencode_config_path()
            .into_iter()
            .collect(),
        "workbuddy" => vec![super::workbuddy::config::current_paths().models],
        _ => Vec::new(),
    };
    paths
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

fn classify_disconnect_conflict(
    target: &str,
    restore_err: Option<&str>,
    db_finalize_failed: bool,
) -> DisconnectConflict {
    let (reason_code, guidance) = if db_finalize_failed {
        (
            CONFLICT_STATE_INCOMPLETE,
            "配置文件可能已写入，但本地恢复状态尚未完成确认。请先退出目标软件，在模型管理中核对配置后重新检查恢复状态。",
        )
    } else if let Some(message) = restore_err {
        if message.contains("proof is missing")
            || message.contains("Managed restore proof")
            || message.contains("backup missing")
            || message.contains("归属")
        {
            (
                CONFLICT_PROOF_UNAVAILABLE,
                "缺少接管前的完整恢复依据，为避免覆盖外部改动已保留当前文件。请先退出目标软件，对照备份手动核对并保留后续修改。",
            )
        } else if message.contains("unavailable")
            || message.contains("无法读取")
            || message.contains("读取")
            || message.contains("解析")
        {
            (
                CONFLICT_CONFIG_UNREADABLE,
                "无法读取目标配置或恢复记录，已停止自动写入。请确认目标软件未占用文件并检查文件权限与格式后再试。",
            )
        } else {
            (
                CONFLICT_EXTERNAL_DRIFT,
                "目标配置存在外部修改或与接管记录冲突，已保留当前文件。请先退出目标软件，在模型管理中核对受影响文件并保留后续改动。",
            )
        }
    } else {
        (
            CONFLICT_EXTERNAL_DRIFT,
            "目标配置存在外部修改或与接管记录冲突，已保留当前文件。请先退出目标软件，在模型管理中核对受影响文件并保留后续改动。",
        )
    };
    DisconnectConflict {
        reason_code,
        affected_paths: affected_paths(target),
        guidance,
    }
}

fn selected_subscription(
    db: &Database,
    app: &crate::app_config::AppType,
) -> Result<Option<Provider>> {
    let Some(id) = crate::settings::get_current_provider(app)
        .or(db.get_current_provider(app.as_str()).map_err(|_| BLOCKED)?)
    else {
        return Ok(None);
    };
    let provider = db
        .get_provider_by_id(&id, app.as_str())
        .map_err(|_| BLOCKED)?;
    Ok(provider.filter(|p| p.uses_subscription_proxy()))
}

#[derive(Debug, Serialize)]
pub(crate) struct Binding {
    provider: &'static str,
    target: String,
    status: &'static str,
}
#[derive(Debug, Serialize)]
pub(crate) struct Pause {
    pub(crate) paused: bool,
}

fn has_projection(
    state: &crate::store::AppState,
    app: &crate::app_config::AppType,
) -> Result<bool> {
    let target = app.as_str();
    Ok(state
        .db
        .read_proxy_config_for_app(target)
        .map_err(|_| BLOCKED)?
        .is_some_and(|row| row.enabled)
        || state
            .db
            .get_live_backup_sync(target)
            .map_err(|_| BLOCKED)?
            .is_some()
        || state
            .proxy_service
            .detect_takeover_in_live_config_for_app(app))
}

fn cli_binding(
    grant_ready: &impl Fn(&str, &str) -> bool,
    state: &crate::store::AppState,
    app: &crate::app_config::AppType,
) -> Result<Option<Binding>> {
    let db = &state.db;
    let target = app.as_str();
    let Some(p) = selected_subscription(db, app)? else {
        return Ok(None);
    };
    if !has_projection(state, app)? {
        return Ok(None);
    }
    let enabled = db.get_proxy_flags_sync(target).0;
    let provider = if p.is_xai_oauth() { "xai" } else { "openai" };
    let status = if !allowed(db, target, &p) || !enabled {
        "paused"
    } else if proxy_identity(&p).is_some_and(|(source, id)| grant_ready(source, &id))
        && futures::executor::block_on(state.proxy_service.managed_binding_is_current(app, &p))
            .unwrap_or(false)
    {
        "active"
    } else {
        "unknown"
    };
    Ok(Some(Binding {
        target: target.to_owned(),
        provider,
        status,
    }))
}

/// Read only local evidence, without a login, upstream request or selecting
/// a default account. A local listener alone cannot prove a projected route.
pub(crate) fn bindings<B: super::secret::SecretBackend>(
    state: &crate::store::AppState,
    auth: Option<&super::managed_auth::ManagedAuthService<B>>,
) -> Result<Vec<Binding>> {
    inspect_bindings(state, |provider, id| {
        auth.is_some_and(|a| a.proxy_grant_ready(provider, id))
    })
}

fn inspect_bindings(
    state: &crate::store::AppState,
    grant_ready: impl Fn(&str, &str) -> bool,
) -> Result<Vec<Binding>> {
    use crate::app_config::AppType;
    let _transaction = super::change_snapshot::transaction_lock().map_err(|_| BLOCKED)?;
    let mut list = Vec::new();
    for app in [
        AppType::Claude,
        AppType::Codex,
        AppType::GrokBuild,
        AppType::OpenCode,
    ] {
        let _guard = super::provider::ProviderService::lock_provider_mutation(state, &app);
        let _activation =
            futures::executor::block_on(state.proxy_service.lock_managed_activation(&app));
        if let Some(row) = cli_binding(&grant_ready, state, &app)? {
            list.push(row);
        }
    }
    if let Some((provider, status)) =
        super::workbuddy::subscription::binding_state(state).map_err(|_| BLOCKED)?
    {
        list.push(Binding {
            target: "workbuddy".into(),
            provider,
            status,
        });
    }
    Ok(list)
}

pub(crate) fn pause(state: &crate::store::AppState, target: &str) -> Result<Pause> {
    if !TARGETS.contains(&target) {
        return Err(BLOCKED);
    }
    // Revoke admission even if we cannot inspect the live file. This also
    // blocks a request which was queued before the user clicked Pause.
    revoke_target(&state.db, target)?;
    let bound = inspect_bindings(state, |_, _| false)?
        .into_iter()
        .any(|b| b.target == target);
    if bound
        && ledger(&state.db)?
            .1
            .records
            .iter()
            .any(|r| r.target == target && r.revoked_at.is_none())
    {
        revoke_target(&state.db, target)?;
    }
    Ok(Pause { paused: bound })
}
/// Close admission before waiting on any in-flight activation. Re-read the
/// target under the same lock order used by bind. Never stop the shared server.
pub(crate) fn disconnect(state: &crate::store::AppState, target: &str) -> Result<Disconnect> {
    use super::workbuddy::{error::WorkBuddySubscriptionErrorCode, subscription};
    use crate::app_config::AppType;
    let app = match target {
        "claude" => Some(AppType::Claude),
        "codex" => Some(AppType::Codex),
        "grokbuild" => Some(AppType::GrokBuild),
        "opencode" => Some(AppType::OpenCode),
        "workbuddy" => None,
        _ => return Err(BLOCKED),
    };
    if ledger(&state.db)?
        .1
        .records
        .iter()
        .any(|row| row.target == target && row.revoked_at.is_none())
    {
        revoke_target(&state.db, target)?;
    }
    let Some(app) = app else {
        return match tauri::async_runtime::block_on(
            subscription::deactivate_workbuddy_subscription(state),
        ) {
            Ok(None) => Ok(Disconnect::ABSENT),
            Ok(Some(_)) => Ok(Disconnect::RESTORED),
            Err(error) if error.code() == WorkBuddySubscriptionErrorCode::RecoveryRequired => Ok(
                Disconnect::stopped(classify_disconnect_conflict(target, None, false)),
            ),
            Err(_) => Err(BLOCKED),
        };
    };
    let _transaction = super::change_snapshot::transaction_lock().map_err(|_| BLOCKED)?;
    let _guard = super::provider::ProviderService::lock_provider_mutation(state, &app);
    let _activation =
        futures::executor::block_on(state.proxy_service.lock_managed_activation(&app));
    if selected_subscription(&state.db, &app)?.is_none() || !has_projection(state, &app)? {
        return Ok(Disconnect::ABSENT);
    }
    // Consent could have changed while a different activation was committing.
    revoke_target(&state.db, target)?;
    if let Err(err) = futures::executor::block_on(
        state
            .proxy_service
            .restore_live_config_for_app_with_fallback_inner(&app),
    ) {
        return Ok(Disconnect::stopped(classify_disconnect_conflict(
            target,
            Some(&err),
            false,
        )));
    }
    if state.db.complete_app_restore(target).is_err() {
        return Ok(Disconnect::stopped(classify_disconnect_conflict(
            target, None, true,
        )));
    }
    Ok(Disconnect::RESTORED)
}

#[cfg(test)]
pub(crate) fn grant_for_test(db: &Database, account: &str, target: &str) -> String {
    let row = db
        .managed_auth_list_all_credentials()
        .unwrap()
        .into_iter()
        .find(|row| {
            row.credential.purpose == super::managed_auth::CredentialPurpose::ProxyUpstream
                && row.identity.identity_id == account
        })
        .expect("fixture needs an enrolled proxy account");
    set_visible(db, true).unwrap();
    accept(
        db,
        Accept {
            provider: row.credential.provider.as_str().into(),
            target: target.into(),
            account_id: account.into(),
            risk_version: RISK.into(),
        },
    )
    .unwrap()
    .consent_id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::workbuddy::subscription::plan_tests::Fixture;
    #[test]
    #[serial_test::serial]
    fn gate507_unverified_member_cannot_sign_or_reuse_consent() {
        let f = Fixture::new();
        let db = &f.state.db;
        let id = grant_for_test(db, &f.account_id, "workbuddy");
        db.conn.lock().unwrap().execute("UPDATE managed_auth_identities SET provider_tenant='unverified-v2:legacy' WHERE identity_id=?1",[&f.account_id]).unwrap();
        assert!(require(db, &f.account_id, "workbuddy", Some(&id)).is_err());
        let denied = accept(
            db,
            Accept {
                provider: "openai".into(),
                target: "workbuddy".into(),
                account_id: f.account_id.clone(),
                risk_version: RISK.into(),
            },
        );
        assert!(denied.is_err());
    }

    #[test]
    #[serial_test::serial]
    fn gate507_consent_is_scoped_and_revocation_survives_reopening() {
        let f = Fixture::new();
        let db = &f.state.db;
        let account = &f.account_id;
        assert!(!snapshot(db).unwrap().visible);
        let id = grant_for_test(db, account, "workbuddy");
        let expected = require(db, account, "workbuddy", Some(&id)).unwrap();
        assert!(workbuddy_allowed(db, account, &expected));
        assert!(require(db, account, "workbuddy", None).is_err());
        assert!(require(db, account, "opencode", Some(&id)).is_err());
        assert!(require(db, "other", "workbuddy", Some(&id)).is_err());
        assert!(require(db, account, "gemini", Some(&id)).is_err());
        assert!(accept(
            db,
            Accept {
                account_id: account.clone(),
                target: "workbuddy".into(),
                provider: expected.clone(),
                risk_version: "old".into()
            }
        )
        .is_err());
        assert!(!db.get_setting(KEY).unwrap().unwrap().contains(account));
        let next = grant_for_test(db, account, "workbuddy");
        assert!(require(db, account, "workbuddy", Some(&id)).is_err());
        db.set_setting(
            &format!("experimental_subscription_pause_v1:{expected}:workbuddy"),
            "paused",
        )
        .unwrap();
        assert!(!workbuddy_allowed(db, account, &expected));
        assert!(require(db, account, "workbuddy", Some(&next)).is_err());
        let other = grant_for_test(db, account, "codex");
        set_visible(db, false).unwrap();
        set_visible(db, true).unwrap();
        assert!(require(db, account, "codex", Some(&other)).is_err());
        let active = grant_for_test(db, account, "codex");
        revoke_target(db, "codex").unwrap();
        assert!(require(db, account, "codex", Some(&active)).is_err());
    }

    #[test]
    #[serial_test::serial]
    fn gate507_snapshot_exposes_adapter_and_hard_blocked_vendor_metadata() {
        let f = Fixture::new();
        let db = &f.state.db;
        db.set_setting("experimental_subscription_pause_v1:xai:claude", "paused")
            .unwrap();
        let snap = snapshot(db).unwrap();
        assert_eq!(snap.capabilities.len(), 20);
        for cap in &snap.capabilities {
            assert_eq!(cap.adapter, ADAPTER_MANAGED_PROXY);
        }
        let openai_codex = snap
            .capabilities
            .iter()
            .find(|c| c.provider == "openai" && c.target == "codex")
            .unwrap();
        assert_eq!(openai_codex.policy, Policy::OptInWithConsent);
        assert_eq!(openai_codex.reason_code, None);
        assert_eq!(openai_codex.recommended_alternative, None);
        assert_eq!(openai_codex.terms_url, Some(OPENAI_TERMS_URL));

        let xai_paused = snap
            .capabilities
            .iter()
            .find(|c| c.provider == "xai" && c.target == "claude")
            .unwrap();
        assert_eq!(xai_paused.policy, Policy::PausedByMaintainer);
        assert_eq!(xai_paused.reason_code, Some(REASON_PAUSED));
        assert_eq!(
            xai_paused.recommended_alternative,
            Some(ALT_OFFICIAL_OR_API_KEY)
        );
        assert_eq!(xai_paused.terms_url, None);

        for blocked_provider in BLOCKED_PROVIDERS {
            let cap = snap
                .capabilities
                .iter()
                .find(|c| c.provider == blocked_provider && c.target == "codex")
                .unwrap();
            assert_eq!(cap.policy, Policy::HardBlocked);
            assert_eq!(cap.reason_code, Some(REASON_VENDOR_BLOCKED));
            assert_eq!(cap.recommended_alternative, Some(ALT_OFFICIAL_OR_API_KEY));
            if blocked_provider == "claude" {
                assert_eq!(cap.terms_url, Some(CLAUDE_TERMS_URL));
            } else {
                assert_eq!(cap.terms_url, None);
            }
            assert_eq!(policy(db, blocked_provider, "codex"), Policy::HardBlocked);
        }
    }

    #[test]
    fn gate507_disconnect_conflict_classifies_safe_reason_without_raw_message() {
        let secret = "sk-fixture-secret-token-value";
        let drift = classify_disconnect_conflict("codex", Some(secret), false);
        assert_eq!(drift.reason_code, CONFLICT_EXTERNAL_DRIFT);
        assert!(!drift.affected_paths.is_empty());
        assert!(!drift.guidance.contains(secret));
        assert!(drift
            .affected_paths
            .iter()
            .all(|path| !path.contains(secret)));

        let proof = classify_disconnect_conflict(
            "claude",
            Some("Managed subscription recovery proof is missing; recovery requires review"),
            false,
        );
        assert_eq!(proof.reason_code, CONFLICT_PROOF_UNAVAILABLE);

        let unreadable = classify_disconnect_conflict(
            "opencode",
            Some("无法读取 OpenCode 配置，请检查文件内容"),
            false,
        );
        assert_eq!(unreadable.reason_code, CONFLICT_CONFIG_UNREADABLE);

        let incomplete = classify_disconnect_conflict("grokbuild", None, true);
        assert_eq!(incomplete.reason_code, CONFLICT_STATE_INCOMPLETE);

        let serialized = serde_json::to_value(Disconnect::stopped(drift)).unwrap();
        assert_eq!(serialized["disconnected"], true);
        assert_eq!(serialized["restored"], false);
        assert_eq!(
            serialized["conflict"]["reasonCode"],
            CONFLICT_EXTERNAL_DRIFT
        );
        assert!(!serialized.to_string().contains(secret));
    }
}
