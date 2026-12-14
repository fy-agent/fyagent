//! Passive observations only. The ordinary effective-source, credential and
//! reload services can repair settings, prompt, refresh or record history.
use crate::app_config::AppType;
use crate::database::{CredentialStorage, Database};
use crate::jsonc_document::JsoncDocument;
use crate::opencode_config;
use crate::provider::{OpenCodeConfigFormat, Provider};
use crate::services::external_agents::AgentCatalogId;
use crate::services::managed_auth::{
    ConnectionStatus, CredentialPurpose, CredentialStatus, ManagedAuthConsumer,
};
use crate::store::AppState;
use hmac::{Hmac, Mac};
use serde::Serialize;
use sha2::Sha256;

// The renderer can compare two observations in this process only. Never
// expose a reusable, unkeyed hash of a local file or a credential handle.
struct Revision(Hmac<Sha256>);
impl Revision {
    fn start() -> Self {
        static KEY: std::sync::LazyLock<[u8; 32]> = std::sync::LazyLock::new(|| {
            let mut key = [0; 32];
            for chunk in key.chunks_mut(16) {
                chunk.copy_from_slice(uuid::Uuid::new_v4().as_bytes());
            }
            key
        });
        Self(Hmac::<Sha256>::new_from_slice(&*KEY).expect("fixed diagnostic key"))
    }
    fn append(&mut self, bytes: &[u8]) {
        self.0.update(&(bytes.len() as u64).to_be_bytes());
        self.0.update(bytes);
    }
    fn bind<T: Serialize>(&mut self, value: &T) {
        let bytes =
            zeroize::Zeroizing::new(serde_json::to_vec(value).expect("fixed diagnostic fields"));
        self.append(&bytes);
    }
    fn finish(self) -> String {
        format!("{:x}", self.0.finalize().into_bytes())
    }
}
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Normal,
    Error,
    Locked,
    Expired,
    Drift,
    Unknown,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Evidence {
    UnsupportedTarget,
    ReadFailed,
    NoManagedSource,
    SourcePresent,
    InvalidRecord,
    BindingMissing,
    FileMissing,
    InvalidFile,
    SyntaxOnly,
    FieldsMatch,
    FieldsChanged,
    MetadataUnavailable,
    CredentialMissing,
    CredentialRevoked,
    VaultLocked,
    CredentialExpired,
    NoManagedCredential,
    PendingReload,
    NoAdoptionProof,
    StateChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticLayer {
    pub status: Status,
    pub evidence: Evidence,
    pub checked_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StateDiagnostics {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence_revision: Option<String>,
    pub agent_id: AgentCatalogId,
    pub database: DiagnosticLayer,
    pub configuration: DiagnosticLayer,
    pub credentials: DiagnosticLayer,
    pub adoption: DiagnosticLayer,
}

impl Evidence {
    fn layer(self, checked_at_ms: i64) -> DiagnosticLayer {
        let status = match self {
            Self::SourcePresent | Self::FieldsMatch => Status::Normal,
            Self::InvalidRecord
            | Self::BindingMissing
            | Self::InvalidFile
            | Self::CredentialMissing
            | Self::CredentialRevoked => Status::Error,
            Self::FieldsChanged => Status::Drift,
            Self::VaultLocked => Status::Locked,
            Self::CredentialExpired => Status::Expired,
            Self::NoManagedCredential => Status::NotApplicable,
            Self::UnsupportedTarget
            | Self::ReadFailed
            | Self::NoManagedSource
            | Self::FileMissing
            | Self::SyntaxOnly
            | Self::MetadataUnavailable
            | Self::PendingReload
            | Self::NoAdoptionProof
            | Self::StateChanged => Status::Unknown,
        };
        DiagnosticLayer {
            status,
            evidence: self,
            checked_at_ms,
        }
    }
}

pub(crate) fn diagnose(state: &AppState, agent_id: AgentCatalogId) -> StateDiagnostics {
    inspect(
        &state.db,
        agent_id,
        chrono::Utc::now().timestamp_millis(),
        || crate::settings::snapshot_current_provider(&AppType::Codex).map_err(|_| ()),
        || {
            let path = match agent_id {
                AgentCatalogId::Codex => crate::codex_config::get_codex_config_path(),
                AgentCatalogId::OpenCode => {
                    opencode_config::try_get_opencode_config_path().map_err(|_| ())?
                }
                _ => return Err(()),
            };
            crate::config::read_user_file(&path).map_err(|_| ())
        },
    )
}

fn inspect(
    db: &Database,
    agent_id: AgentCatalogId,
    now: i64,
    current: impl Fn() -> Result<Option<String>, ()>,
    read: impl FnOnce() -> Result<Option<Vec<u8>>, ()>,
) -> StateDiagnostics {
    let consumer = match agent_id {
        AgentCatalogId::Codex => ManagedAuthConsumer::Codex,
        AgentCatalogId::OpenCode => ManagedAuthConsumer::Opencode,
        _ => {
            let unknown = Evidence::UnsupportedTarget.layer(now);
            return StateDiagnostics {
                evidence_revision: None,
                agent_id,
                database: unknown,
                configuration: unknown,
                credentials: unknown,
                adoption: unknown,
            };
        }
    };
    let observe = || {
        let mut binding = Revision::start();
        let rows = sources(db, agent_id, &current, &mut binding);
        (rows, binding.finish())
    };
    let (before, origin) = observe();
    let mut revision = Revision::start();
    revision.bind(&agent_id);
    revision.bind(&origin);
    if let Ok(rows) = &before {
        for source in rows {
            revision.bind(&(&source.id, &source.fields, &source.credential));
        }
    }
    let (mut credentials, adoption) = account_evidence(db, consumer, &before, now, &mut revision);
    let file = read().map(|bytes| bytes.map(zeroize::Zeroizing::new));
    let mut database = match &before {
        Ok(rows) if rows.is_empty() => Evidence::NoManagedSource,
        Ok(_) => Evidence::SourcePresent,
        Err(evidence) => *evidence,
    };
    if let Ok(Some(bytes)) = &file {
        revision.append(bytes);
    }
    let mut configuration = match file {
        Err(()) => Evidence::ReadFailed,
        Ok(None) => Evidence::FileMissing,
        Ok(Some(bytes)) => std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| compare(agent_id, text, before.as_deref().unwrap_or_default()))
            .unwrap_or(Evidence::InvalidFile),
    }
    .layer(now);
    let (after, updated) = observe();
    if after != before || origin != updated {
        database = Evidence::StateChanged;
        credentials = Evidence::StateChanged;
        if matches!(
            configuration.evidence,
            Evidence::FieldsChanged | Evidence::FieldsMatch | Evidence::FileMissing
        ) {
            configuration = Evidence::StateChanged.layer(now);
        }
    } else if configuration.evidence == Evidence::FileMissing
        && before
            .as_ref()
            .is_ok_and(|rows| rows.iter().any(|s| s.fields.is_some()))
    {
        configuration.status = Status::Drift;
    }
    revision.bind(&(
        database,
        configuration.status,
        configuration.evidence,
        credentials,
        adoption,
    ));
    StateDiagnostics {
        evidence_revision: Some(revision.finish()),
        agent_id,
        database: database.layer(now),
        configuration,
        credentials: credentials.layer(now),
        adoption: adoption.layer(now),
    }
}

// Private, non-serializable comparison keys. Never carry auth, headers or
// arbitrary source fragments across the diagnostic boundary.
type Fields = BTreeMap<&'static str, Value>;
#[derive(PartialEq)]
struct Source {
    id: String,
    fields: Option<Fields>,
    credential: Option<String>,
}
type Sources = Result<Vec<Source>, Evidence>;

fn sources(
    db: &Database,
    agent: AgentCatalogId,
    current: &impl Fn() -> Result<Option<String>, ()>,
    binding: &mut Revision,
) -> Sources {
    let providers = match agent {
        AgentCatalogId::Codex => {
            let id = match current().map_err(|_| Evidence::ReadFailed)? {
                Some(id) => Some(id),
                None => db
                    .get_current_provider("codex")
                    .map_err(|_| Evidence::ReadFailed)?,
            };
            binding.bind(&id);
            let Some(id) = id else { return Ok(Vec::new()) };
            vec![db
                .get_provider_by_id(&id, "codex")
                .map_err(|_| Evidence::ReadFailed)?
                .ok_or(Evidence::BindingMissing)?]
        }
        AgentCatalogId::OpenCode => db
            .get_all_providers("opencode")
            .map_err(|_| Evidence::ReadFailed)?
            .into_values()
            .filter(|p| {
                p.meta.as_ref().and_then(|m| m.live_config_managed) != Some(false)
                    && !matches!(p.category.as_deref(), Some("omo" | "omo-slim"))
            })
            .collect(),
        _ => return Err(Evidence::UnsupportedTarget),
    };
    for provider in &providers {
        binding.bind(&(&provider.id, &provider.settings_config));
    }
    providers
        .into_iter()
        .map(|p| source(p, agent).ok_or(Evidence::InvalidRecord))
        .collect()
}

fn source(provider: Provider, agent: AgentCatalogId) -> Option<Source> {
    let settings = &provider.settings_config;
    if !settings.is_object() || provider.id.trim().is_empty() {
        return None;
    }
    let mut credential = None;
    let fields = if provider.uses_managed_account_auth() {
        // An upstream definition is not a local proxy projection.
        None
    } else if agent == AgentCatalogId::Codex {
        if let Some(reference) = settings.get("credentialRef") {
            credential = Some(reference.as_str().filter(|s| !s.is_empty())?.to_owned());
        }
        match settings.get("config") {
            None | Some(Value::Null) => None,
            Some(text) => Some(codex_fields(text.as_str()?)?),
        }
    } else {
        let fields = if settings.get("provider").is_some() || settings.get("providers").is_some() {
            opencode_entry(settings, &provider.id)??
        } else {
            opencode_fields(
                settings,
                opencode_config::provider_format(settings, provider.opencode_config_format()),
            )?
        };
        Some(fields)
    };
    Some(Source {
        id: provider.id,
        fields: fields.filter(|f| !f.is_empty()),
        credential,
    })
}

fn compare(agent: AgentCatalogId, text: &str, expected: &[Source]) -> Option<Evidence> {
    let mut compared = !expected.is_empty();
    if agent == AgentCatalogId::Codex {
        let actual = codex_fields(text)?;
        let Some(fields) = expected.first().and_then(|s| s.fields.as_ref()) else {
            return Some(Evidence::SyntaxOnly);
        };
        if fields != &actual {
            return Some(Evidence::FieldsChanged);
        }
    } else {
        let doc = JsoncDocument::parse(text).ok()?;
        let root = doc.value();
        for key in ["provider", "providers"] {
            if doc.root_key_count(key).ok()? > 1 || root.get(key).is_some_and(|v| !v.is_object()) {
                return None;
            }
        }
        for source in expected {
            let Some(fields) = &source.fields else {
                compared = false;
                continue;
            };
            if opencode_entry(root, &source.id)?.as_ref() != Some(fields) {
                return Some(Evidence::FieldsChanged);
            }
        }
    }
    Some(if compared {
        Evidence::FieldsMatch
    } else {
        Evidence::SyntaxOnly
    })
}

fn codex_fields(text: &str) -> Option<Fields> {
    // The exact session-sharing table is generated for an official route.
    let normalized = crate::codex_config::strip_codex_unified_session_bucket(text).ok()?;
    let doc = normalized.parse::<toml::Table>().ok()?;
    let mut fields = Fields::new();
    for key in [
        "model",
        "model_provider",
        "base_url",
        "wire_api",
        "openai_base_url",
    ] {
        if let Some(value) = doc.get(key) {
            fields.insert(key, Value::from(value.as_str()?));
        }
    }
    if let Some(id) = doc.get("model_provider").and_then(toml::Value::as_str) {
        if let Some(table) = doc.get("model_providers").and_then(|v| v.get(id)) {
            let table = table.as_table()?;
            for (key, label) in [
                ("base_url", "provider.url"),
                ("wire_api", "provider.protocol"),
            ] {
                if let Some(value) = table.get(key) {
                    fields.insert(label, Value::from(value.as_str()?));
                }
            }
        }
    }
    Some(fields)
}

// Respect native declaration precedence without invoking the writer's
// fallback logger, which can include an external provider ID.
fn opencode_entry(root: &Value, id: &str) -> Option<Option<Fields>> {
    let native = root.get("providers").and_then(|m| m.get(id));
    let legacy = root.get("provider").and_then(|m| m.get(id));
    match (native, legacy) {
        (Some(v), _) if opencode_config::is_native_provider(v) => {
            opencode_fields(v, OpenCodeConfigFormat::V2).map(Some)
        }
        (_, Some(v)) => opencode_fields(v, OpenCodeConfigFormat::V1).map(Some),
        (Some(_), None) => None,
        (None, None) => Some(None),
    }
}

fn opencode_fields(fragment: &Value, format: OpenCodeConfigFormat) -> Option<Fields> {
    fragment.as_object()?;
    let native = format == OpenCodeConfigFormat::V2;
    if (native && !opencode_config::is_native_provider(fragment))
        || (!native
            && fragment
                .get("options")
                .is_some_and(|value| !value.is_object()))
    {
        return None;
    }
    let mut fields = Fields::from([("native", Value::Bool(native))]);
    for key in [
        "npm",
        "package",
        "canonical",
        "options/baseURL",
        "settings/baseURL",
        "settings/baseUrl",
    ] {
        if let Some(value) = fragment.pointer(&format!("/{key}")) {
            fields.insert(key, Value::from(value.as_str()?));
        }
    }
    if let Some(models) = fragment.get("models") {
        // An alias can retain its key while switching models or being disabled.
        // Compare only routing facts in memory, never serialize a model body.
        let mut routes = BTreeMap::new();
        for (id, model) in models.as_object()? {
            let model = model.as_object()?;
            let mut route = BTreeMap::new();
            for key in ["modelID", "package", "id"] {
                if let Some(value) = model.get(key) {
                    route.insert(key, Value::from(value.as_str()?));
                }
            }
            if let Some(disabled) = model.get("disabled") {
                route.insert("disabled", Value::Bool(disabled.as_bool()?));
            }
            routes.insert(id, route);
        }
        fields.insert("models", serde_json::to_value(routes).ok()?);
    }
    Some(fields)
}

fn account_evidence(
    db: &Database,
    consumer: ManagedAuthConsumer,
    sources: &Sources,
    now: i64,
    revision: &mut Revision,
) -> (Evidence, Evidence) {
    let mut findings = Vec::new();
    if let Ok(rows) = sources {
        for source in rows {
            if let Some(id) = &source.credential {
                let evidence = match db.provider_credential(id, &source.id) {
                    Ok(None) => Evidence::CredentialMissing,
                    Err(_) => Evidence::ReadFailed,
                    Ok(Some(row)) => {
                        revision.bind(&(&row.id, &row.handle, &row.storage, &row.status));
                        match row.status.as_str() {
                            "deleted" | "revoked" => Evidence::CredentialRevoked,
                            "ready" if matches!(row.storage, Some(CredentialStorage::Local(_))) => {
                                local_evidence(db.credential_stores.local.diagnostic_locked())
                            }
                            _ => Evidence::MetadataUnavailable,
                        }
                    }
                };
                findings.push(evidence);
            } else if source.fields.is_none() {
                findings.push(Evidence::MetadataUnavailable);
            }
        }
    } else {
        findings.push(Evidence::MetadataUnavailable);
    }

    let mut adoption = Evidence::NoAdoptionProof;
    match db.managed_auth_list_connections() {
        Err(_) => {
            findings.push(Evidence::ReadFailed);
            adoption = Evidence::ReadFailed;
        }
        Ok(rows) => {
            for link in rows
                .into_iter()
                .filter(|r| r.consumer == consumer && r.status != ConnectionStatus::Disconnected)
            {
                revision.bind(&(
                    &link.connection_id,
                    &link.target_id,
                    &link.credential_id,
                    &link.desired_revision,
                    &link.observed_revision,
                    link.status.as_str(),
                    link.pending_restart,
                    link.updated_at,
                ));
                if adoption_evidence(link.status, link.pending_restart) == Evidence::PendingReload {
                    adoption = Evidence::PendingReload;
                }
                let Some(id) = link.credential_id else {
                    findings.push(Evidence::MetadataUnavailable);
                    continue;
                };
                findings.push(match db.managed_auth_get_credential(&id) {
                    Err(_) => Evidence::ReadFailed,
                    Ok(None) => Evidence::CredentialMissing,
                    Ok(Some(row))
                        if row.consumer == Some(consumer)
                            && matches!(
                                (consumer, row.purpose),
                                (ManagedAuthConsumer::Codex, CredentialPurpose::CodexNative)
                                    | (
                                        ManagedAuthConsumer::Opencode,
                                        CredentialPurpose::OpencodeProvider
                                    )
                            ) =>
                    {
                        revision.bind(&(
                            &row.credential_id,
                            &row.identity_id,
                            row.generation,
                            row.access_expires_at,
                            row.status.as_str(),
                        ));
                        auth_evidence(row.status, row.access_expires_at, now)
                    }
                    Ok(Some(_)) => Evidence::BindingMissing,
                });
            }
        }
    }
    // A positive issue on one binding must not be hidden by an unobservable
    // store on another. A ready database row never proves secret availability.
    let credentials = findings
        .into_iter()
        .min_by_key(|e| match e {
            Evidence::CredentialRevoked
            | Evidence::CredentialMissing
            | Evidence::BindingMissing => 0,
            Evidence::VaultLocked => 1,
            Evidence::CredentialExpired => 2,
            Evidence::ReadFailed => 3,
            _ => 4,
        })
        .unwrap_or(Evidence::NoManagedCredential);
    (credentials, adoption)
}

fn local_evidence(locked: Option<bool>) -> Evidence {
    if locked == Some(true) {
        Evidence::VaultLocked
    } else {
        Evidence::MetadataUnavailable
    }
}

fn auth_evidence(status: CredentialStatus, expires_at: Option<i64>, now: i64) -> Evidence {
    match status {
        CredentialStatus::Revoked => Evidence::CredentialRevoked,
        CredentialStatus::SecretMissing => Evidence::CredentialMissing,
        CredentialStatus::Ready if expires_at.is_some_and(|seconds| seconds <= now / 1000) => {
            Evidence::CredentialExpired
        }
        _ => Evidence::MetadataUnavailable,
    }
}

fn adoption_evidence(status: ConnectionStatus, pending_restart: bool) -> Evidence {
    if status != ConnectionStatus::Disconnected
        && (pending_restart || status == ConnectionStatus::PendingRestart)
    {
        Evidence::PendingReload
    } else {
        Evidence::NoAdoptionProof
    }
}

#[cfg(test)]
mod tests;
