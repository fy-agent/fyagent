//! Device-local authority for a single, prepaid-risk-limited alternate.
//! A version is minted on each explicit change. The request sees that version
//! before contacting the primary and may spend it only after a proven refusal.
use super::{as_user, error, private_image::Cipher, storage};
use crate::{
    app_config::AppType,
    database::Database,
    error::AppError,
    provider::Provider,
    proxy::{
        provider_router::provider_supports_failover,
        providers::{CodexAdapter, ProviderAdapter},
    },
    services::provider::{headers, ProviderCredentials},
};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[cfg(test)]
pub(crate) mod tests;

const DOMAIN: &str = "byok-backup-v1";
const MAX_QUOTE: u64 = 10_000_000_000;
const MONTH: i64 = 30 * 24 * 60 * 60 * 1000;

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn denied() -> AppError {
    error("backup_authority_unavailable")
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Personal,
    Team,
    Enterprise,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Identity {
    kind: Kind,
    org_id: String,
    billing_entity: String,
    region: String,
    compliance_domain: String,
}
impl Identity {
    fn valid(&self) -> bool {
        [
            &self.org_id,
            &self.billing_entity,
            &self.region,
            &self.compliance_domain,
        ]
        .iter()
        .all(|s| {
            !s.is_empty()
                && s.trim() == s.as_str()
                && s.chars().count() <= 80
                && !s.chars().any(char::is_control)
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Party {
    id: String,
    revision: String,
    billing: Identity,
    fixed_usd_micros: u64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Scope {
    CodexPlainText,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct BackupPolicy {
    primary: Party,
    backup: Party,
    cap_usd_micros: u64,
    expires_at_ms: i64,
    scope: Scope,
    confirmed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Update {
    expected_version: Option<String>,
    policy: Option<BackupPolicy>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Unknown,
    Received,
    Rejected,
    NotSent,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Attempt {
    id: String,
    version: String,
    at_ms: i64,
    primary_id: String,
    backup_id: String,
    reserved_usd_micros: u64,
    outcome: Outcome,
    reason: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Ledger {
    version: Option<String>,
    policy: Option<BackupPolicy>,
    used_usd_micros: u64,
    attempts: Vec<Attempt>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    id: String,
    name: String,
    origin: String,
    model: String,
    revision: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Overview {
    version: Option<String>,
    policy: Option<BackupPolicy>,
    used_usd_micros: u64,
    sources: Vec<Source>,
    active_id: Option<String>,
    pub(crate) eligible: bool,
    attempts: Vec<Attempt>,
}

fn load(conn: &Connection) -> Result<Ledger, AppError> {
    let present: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='byok_authority')",
        [],
        |r| r.get(0),
    )?;
    if !present {
        return Ok(Ledger::default());
    }
    let encoded: Option<String> = conn
        .query_row("SELECT encrypted FROM byok_authority WHERE id=1", [], |r| {
            r.get(0)
        })
        .optional()?;
    let value = Cipher::load(conn)?.open_domain(DOMAIN, &encoded.ok_or_else(denied)?)?;
    serde_json::from_value(value).map_err(|_| denied())
}

fn snapshot() -> Result<Ledger, AppError> {
    as_user(|| match storage::reader(&storage::directory())? {
        Some(db) => load(&db),
        None => Ok(Ledger::default()),
    })
}

fn transaction<T>(change: impl FnOnce(&mut Ledger) -> Result<T, AppError>) -> Result<T, AppError> {
    as_user(|| {
        let lease = storage::lease(&storage::directory())?;
        let conn = storage::writer(&lease)?;
        let mut current = load(&conn)?;
        let result = change(&mut current)?;
        let cipher = Cipher::create_or_load(&conn)?;
        let value = serde_json::to_value(current).map_err(|_| denied())?;
        let encoded = cipher.domain(DOMAIN, &value, true)?;
        conn.execute_batch("CREATE TABLE IF NOT EXISTS byok_authority(id INTEGER PRIMARY KEY CHECK(id=1),encrypted TEXT NOT NULL)")?;
        conn.execute("INSERT INTO byok_authority(id,encrypted) VALUES(1,?) ON CONFLICT(id) DO UPDATE SET encrypted=excluded.encrypted",[&encoded])?;
        conn.execute_batch("COMMIT")?;
        Ok(result)
    })
}

fn active() -> Option<String> {
    if crate::proxy::http_client::get_current_proxy_url().is_some() {
        return None;
    }
    let app = AppType::Codex;
    let state = crate::mode::current::mode_state(&app);
    if !state.is_proxy() || !state.attached || crate::mode::stack::stack_mode_now(&app) {
        return None;
    }
    state.proxy_route
}

struct Candidate {
    info: Source,
    provider: Provider,
    url: String,
}

fn source(db: &Database, id: &str) -> Option<Candidate> {
    let stored = db.get_provider_by_id(id, "codex").ok()??;
    if stored.id != id
        || !provider_supports_failover("codex", &stored)
        || stored.uses_subscription_proxy()
        || stored.uses_proxy_injected_oauth()
        || stored.is_github_copilot()
        || stored.meta.as_ref().is_some_and(|m| {
            m.auth_binding.is_some()
                || m.is_full_url == Some(true)
                || m.local_proxy_request_overrides.is_some()
                || m.endpoint_auto_select == Some(true)
                || m.api_key_field.is_some()
                || m.api_format
                    .as_deref()
                    .is_some_and(|a| !matches!(a, "responses" | "openai_responses"))
        })
    {
        return None;
    }
    headers::guard_direct(&stored).ok()?;
    let binding = stored.settings_config.get("credentialRef")?.as_str()?;
    if binding.is_empty() {
        return None;
    }
    let provider = ProviderCredentials::resolve(db, "codex", &stored).ok()?;
    let data = &provider.settings_config;
    let key = data.pointer("/auth/OPENAI_API_KEY")?.as_str()?;
    if key.trim().is_empty() || key.trim() != key || key.chars().any(char::is_control) {
        return None;
    }
    let config: toml::Value = data.get("config")?.as_str()?.parse().ok()?;
    let model = config.get("model")?.as_str()?.to_owned();
    let section = config
        .get("model_providers")?
        .get(config.get("model_provider")?.as_str()?)?
        .as_table()?;
    if model.is_empty()
        || model.len() > 192
        || model.chars().any(char::is_control)
        || section.get("wire_api")?.as_str()? != "responses"
        || [
            "http_headers",
            "env_http_headers",
            "query_params",
            "env_key",
        ]
        .iter()
        .any(|k| section.contains_key(*k))
        || ["headers", "apiFormat", "api_format", "baseURL", "base_url"]
            .iter()
            .any(|k| data.get(*k).is_some())
    {
        return None;
    }
    let adapter = CodexAdapter::new();
    let base = adapter.extract_base_url(&provider).ok()?;
    if base != section.get("base_url")?.as_str()?.trim_end_matches('/')
        || adapter.extract_auth(&provider)?.api_key != key
    {
        return None;
    }
    let parsed = url::Url::parse(&base).ok()?;
    let secure = parsed.scheme() == "https";
    #[cfg(test)]
    let secure = secure || (parsed.scheme() == "http" && parsed.host_str() == Some("127.0.0.1"));
    if !secure
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !matches!(parsed.path(), "/" | "/v1")
    {
        return None;
    }
    let origin = parsed.origin().ascii_serialization();
    let url = format!("{origin}/v1/responses");
    if url::Url::parse(&adapter.build_url(&base, "/v1/responses"))
        .ok()?
        .as_str()
        != url
    {
        return None;
    }
    let revision = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!([
                DOMAIN,
                db.route_incarnation().ok()?,
                id,
                binding,
                url,
                model
            ]))
            .ok()?
        )
    );
    let info = Source {
        id: id.to_owned(),
        name: stored.name,
        model,
        origin,
        revision,
    };
    Some(Candidate {
        info,
        provider,
        url,
    })
}

impl BackupPolicy {
    fn available(&self, used: u64) -> bool {
        let t = now();
        self.confirmed
            && self.expires_at_ms > t
            && self.expires_at_ms <= t + MONTH
            && self.primary.id != self.backup.id
            && self.primary.billing.valid()
            && self.primary.billing == self.backup.billing
            && [
                self.primary.fixed_usd_micros,
                self.backup.fixed_usd_micros,
                self.cap_usd_micros,
            ]
            .into_iter()
            .all(|cost| (1..=MAX_QUOTE).contains(&cost))
            && used
                .checked_add(self.backup.fixed_usd_micros)
                .is_some_and(|v| v <= self.cap_usd_micros)
    }

    fn resolve(&self, db: &Database, used: u64) -> Option<(Candidate, Candidate)> {
        if !self.available(used) || active().as_deref() != Some(&self.primary.id) {
            return None;
        }
        let a = source(db, &self.primary.id)?;
        let b = source(db, &self.backup.id)?;
        if a.info.revision != self.primary.revision
            || b.info.revision != self.backup.revision
            || a.info.model != b.info.model
            || a.provider.settings_config.pointer("/auth/OPENAI_API_KEY")
                == b.provider.settings_config.pointer("/auth/OPENAI_API_KEY")
        {
            return None;
        }
        Some((a, b))
    }
}

impl Ledger {
    fn allowed(&self) -> Option<&BackupPolicy> {
        let version = self.version.as_ref()?;
        if self
            .attempts
            .iter()
            .any(|a| a.version == *version && matches!(a.outcome, Outcome::Unknown))
        {
            return None;
        }
        self.policy
            .as_ref()
            .filter(|p| p.available(self.used_usd_micros))
    }
}

pub(crate) fn read(db: &Database) -> Result<Overview, AppError> {
    let state = snapshot()?;
    let eligible = state
        .allowed()
        .and_then(|p| p.resolve(db, state.used_usd_micros))
        .is_some();
    // Even a missing key or provider must not prevent explicit revocation.
    let sources = db
        .get_all_providers("codex")
        .unwrap_or_default()
        .keys()
        .filter_map(|id| source(db, id).map(|s| s.info))
        .collect();
    Ok(Overview {
        version: state.version,
        policy: state.policy,
        used_usd_micros: state.used_usd_micros,
        sources,
        active_id: active(),
        eligible,
        attempts: state.attempts,
    })
}

pub(crate) fn update(db: &Database, request: Update) -> Result<Overview, AppError> {
    if let Some(policy) = &request.policy {
        policy.resolve(db, 0).ok_or_else(denied)?;
    }
    transaction(|current| {
        if current.version != request.expected_version
            || current.policy.is_some() == request.policy.is_some()
        {
            return Err(denied());
        }
        current.version = Some(Uuid::new_v4().to_string());
        current.used_usd_micros = 0;
        current.policy = request.policy;
        Ok(())
    })?;
    read(db)
}

pub(crate) struct Ticket {
    request_id: String,
    pub(crate) destination: [u8; 32],
    version: String,
    pub(crate) backup_id: String,
}
pub(crate) struct Grant {
    pub(crate) id: String,
    pub(crate) provider: Provider,
    pub(crate) url: String,
}

pub(crate) fn ticket(db: &Database, primary: &Provider, body: &Value) -> Option<Ticket> {
    let data = body.as_object()?;
    if !data
        .keys()
        .all(|key| matches!(key.as_str(), "model" | "input" | "stream" | "store"))
        || data.get("stream").is_some_and(|s| s != false)
        || data.get("store").is_some_and(|s| s != false)
        || data.get("input")?.as_str()?.trim().is_empty()
    {
        return None;
    }
    let state = snapshot().ok()?;
    let policy = state.allowed()?;
    if primary.id != policy.primary.id {
        return None;
    }
    let (a, _) = policy.resolve(db, state.used_usd_micros)?;
    if a.info.model != data.get("model")?.as_str()?
        || a.provider.settings_config != primary.settings_config
        || !provider_supports_failover("codex", primary)
    {
        return None;
    }
    Some(Ticket {
        request_id: Uuid::new_v4().to_string(),
        destination: Sha256::digest(a.url.as_bytes()).into(),
        version: state.version.clone()?,
        backup_id: policy.backup.id.clone(),
    })
}

// Re-resolve both bindings and recheck the consent version at the debit.
// Never keep the history writer locked while reading secrets or using the network.
pub(crate) fn charge(db: &Database, primary: &Provider, ticket: &Ticket) -> Option<Grant> {
    let state = snapshot().ok()?;
    if state.version.as_ref() != Some(&ticket.version) {
        return None;
    }
    let (a, b) = state.allowed()?.resolve(db, state.used_usd_micros)?;
    if primary.id != a.provider.id
        || a.provider.settings_config != primary.settings_config
        || ticket.backup_id != b.provider.id
    {
        return None;
    }
    transaction(|current| {
        if current.version.as_ref() != Some(&ticket.version) {
            return Err(denied());
        }
        let policy = current.allowed().ok_or_else(denied)?;
        let id = ticket.request_id.clone();
        if current.attempts.iter().any(|a| a.id == id) {
            return Err(denied());
        }
        let cost = policy.backup.fixed_usd_micros;
        let attempt = Attempt {
            id: id.clone(),
            version: ticket.version.clone(),
            at_ms: now(),
            primary_id: primary.id.clone(),
            backup_id: ticket.backup_id.clone(),
            reserved_usd_micros: cost,
            outcome: Outcome::Unknown,
            reason: "connect_not_sent".to_owned(),
        };
        current.used_usd_micros += cost;
        current.attempts.insert(0, attempt);
        current.attempts.truncate(100);
        Ok(Grant {
            id,
            provider: b.provider,
            url: b.url,
        })
    })
    .ok()
}

pub(crate) fn finish(id: &str, outcome: Outcome) -> Result<(), AppError> {
    transaction(|current| {
        let entry = current
            .attempts
            .iter_mut()
            .find(|a| a.id == id && matches!(a.outcome, Outcome::Unknown))
            .ok_or_else(denied)?;
        entry.outcome = outcome;
        Ok(())
    })
}

impl Overview {
    pub(crate) fn revocation(self) -> Option<Update> {
        self.policy.map(|_| Update {
            expected_version: self.version,
            policy: None,
        })
    }
}

// A failed or partial primary reply is evidence of uncertainty, never a debit.
// Keep its ticket even if the authorization was withdrawn while in flight.
pub(crate) fn primary_unknown(ticket: &Ticket, primary: &str) -> String {
    let id = ticket.request_id.clone();
    if transaction(|ledger| {
        if !ledger.attempts.iter().any(|a| a.id == id) {
            ledger.attempts.insert(
                0,
                Attempt {
                    id: id.clone(),
                    version: ticket.version.clone(),
                    at_ms: now(),
                    primary_id: primary.to_owned(),
                    backup_id: ticket.backup_id.clone(),
                    reserved_usd_micros: 0,
                    outcome: Outcome::Unknown,
                    reason: "primary_incomplete".into(),
                },
            );
            ledger.attempts.truncate(100);
        }
        Ok(())
    })
    .is_err()
    {
        log::warn!("主来源待核对记录未能保存");
    }
    id
}
// Native workbench requests share the sealed provider checks with BYOK,
// never its backup authorization or any failover queue.
pub(crate) struct WorkbenchTarget {
    pub id: String,
    pub revision: String,
    pub model: String,
    pub origin: String,
    pub url: String,
    pub key: zeroize::Zeroizing<String>,
}

pub(crate) fn workbench_source(db: &Database) -> Option<WorkbenchTarget> {
    use crate::{
        live::engine::DeviceStore,
        mode::{current, stack, state},
    };
    let app = AppType::Codex;
    if stack::stack_mode_now(&app)
        || state::pending(&DeviceStore::for_device(), "codex")
            .ok()?
            .is_some()
        || crate::proxy::http_client::get_current_proxy_url().is_some()
    {
        return None;
    }
    let mode = current::mode_state(&app);
    // Do not use provider_in_use here. It repairs stale direct pointers
    // and falls back to a different account on read.
    let id = if mode.is_proxy() {
        if !mode.attached {
            return None;
        }
        mode.proxy_route?
    } else {
        let saved = crate::settings::snapshot_current_provider(&app).ok()?;
        if saved != crate::settings::get_current_provider(&app) {
            return None;
        }
        match saved {
            Some(id) => id,
            None => db.get_current_provider("codex").ok()??,
        }
    };
    let candidate = source(db, &id)?;
    let key = candidate
        .provider
        .settings_config
        .pointer("/auth/OPENAI_API_KEY")?
        .as_str()?;
    Some(WorkbenchTarget {
        id,
        revision: candidate.info.revision,
        model: candidate.info.model,
        origin: candidate.info.origin,
        url: candidate.url,
        key: zeroize::Zeroizing::new(key.to_owned()),
    })
}
