use super::*;
use crate::{
    config,
    database::{
        dao::provider_headers::{Ledger, Row, Set},
        Database,
    },
    error::AppError,
    provider::Provider,
    services::{
        change_snapshot::{check_private_file, private_lease, PrivateLease},
        secret::local_vault::LocalEncryptedVaultBackend,
    },
    store::AppState,
};
use material::Credentials;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

type RouteVerifier = fn(&Database) -> Result<String, AppError>;

#[derive(Clone)]
pub(crate) struct HeaderContext {
    incarnation: String,
    vault: Option<Arc<LocalEncryptedVaultBackend>>,
    verifier: Option<RouteVerifier>,
}

impl HeaderContext {
    pub(crate) fn for_database(db: &Database) -> Self {
        // Missing or invalid ownership never permits resolution. Only startup
        // may initialize the installation, never a draft or a forwarded call.
        Self::new(
            db.route_incarnation().unwrap_or_default(),
            Some(db.credential_stores.local.clone()),
        )
        .with_verifier(Database::route_incarnation)
    }
    pub(crate) fn new(incarnation: String, vault: Option<Arc<LocalEncryptedVaultBackend>>) -> Self {
        Self {
            incarnation,
            vault,
            verifier: None,
        }
    }
    pub(crate) fn with_verifier(mut self, verifier: RouteVerifier) -> Self {
        self.verifier = Some(verifier);
        self
    }
    pub(super) fn owner(&self, db: &Database, provider: &str) -> Result<String, HeaderError> {
        if self.incarnation.is_empty()
            || self.verifier.ok_or(HeaderCode::Stale)?(db).map_err(|_| HeaderCode::Stale)?
                != self.incarnation
        {
            return Err(HeaderCode::Stale.into());
        }
        let dir = config::get_app_config_dir();
        let parent = config::Parent::open(&dir, false).map_err(|_| HeaderCode::Storage)?;
        let directory = config::Identity::of(&parent.handle).map_err(|_| HeaderCode::Storage)?;
        let file = parent
            .identity(&dir.join("fyagent.db"))
            .map_err(|_| HeaderCode::Storage)?;
        Ok(fingerprint(&[
            &self.incarnation,
            "codex",
            provider,
            &format!("{directory:?}/{file:?}"),
        ]))
    }
    pub(super) fn credentials<'a>(&'a self, db: &'a Database) -> Credentials<'a> {
        Credentials {
            native: &db.provider_secrets,
            vault: self.vault.as_deref(),
        }
    }
}

pub(super) fn fingerprint(parts: &[&str]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

pub(super) fn text(provider: &Provider) -> Result<&str, HeaderError> {
    provider
        .settings_config
        .get("config")
        .and_then(serde_json::Value::as_str)
        .ok_or(HeaderCode::InvalidInput.into())
}

pub(super) fn definition(provider: &Provider) -> Result<String, HeaderError> {
    if provider.uses_subscription_proxy() {
        return Err(HeaderCode::UnsupportedClient.into());
    }
    let config = text(provider)?;
    let (id, url) = codex::endpoint(config)?;
    let doc = codex::parse(config)?;
    let table = doc
        .get("model_providers")
        .and_then(|m| m.get(&id))
        .ok_or(HeaderCode::InvalidInput)?;
    let wire = table
        .get("wire_api")
        .and_then(toml_edit::Item::as_str)
        .unwrap_or("");
    let credential = provider
        .settings_config
        .get("credentialRef")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    Ok(fingerprint(&[
        &provider.id,
        &provider.name,
        &id,
        &url,
        wire,
        credential,
        provider.category.as_deref().unwrap_or_default(),
    ]))
}

pub(super) fn root() -> PathBuf {
    config::get_app_config_dir().join("credentials-headers")
}

fn check(path: &Path) -> Result<(), HeaderError> {
    for file in [
        "headers.sqlite3",
        "headers.sqlite3-wal",
        "headers.sqlite3-shm",
        "headers.sqlite3-journal",
    ] {
        check_private_file(&path.join(file)).map_err(|_| HeaderCode::Storage)?;
    }
    Ok(())
}

fn initialize_ledger(path: &Path) -> Result<(), HeaderError> {
    config::create_private_file(path, &[]).map_err(|_| HeaderCode::Storage.into())
}

#[test]
fn header_creation_preserves_a_file_that_appeared_after_the_existence_check() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("headers.sqlite3");
    assert!(!path.try_exists().unwrap());
    std::fs::write(&path, b"concurrent version").unwrap();
    let result = initialize_ledger(&path);
    assert_eq!(std::fs::read(&path).unwrap(), b"concurrent version");
    assert!(result.is_err());
}

pub(super) struct Store {
    pub ledger: Ledger,
    _lease: PrivateLease,
}
enum OpenMode {
    Read,
    Create,
    ExistingWrite,
    Observe,
}
impl Store {
    pub fn open(write: bool) -> Result<Option<Self>, HeaderError> {
        Self::open_inner(if write {
            OpenMode::Create
        } else {
            OpenMode::Read
        })
    }
    pub(super) fn open_existing_write() -> Result<Option<Self>, HeaderError> {
        Self::open_inner(OpenMode::ExistingWrite)
    }
    pub(super) fn observe() -> Result<Option<Self>, HeaderError> {
        Self::open_inner(OpenMode::Observe)
    }
    fn open_inner(mode: OpenMode) -> Result<Option<Self>, HeaderError> {
        let create = matches!(mode, OpenMode::Create);
        let write = create || matches!(mode, OpenMode::ExistingWrite);
        let observe = matches!(mode, OpenMode::Observe);
        let dir = config::resolved_parent(&root()).map_err(|_| HeaderCode::Storage)?;
        let path = dir.join("headers.sqlite3");
        config::validate_user_file_path(&path).map_err(|_| HeaderCode::Storage)?;
        if observe {
            for name in [
                "headers.sqlite3-wal",
                "headers.sqlite3-shm",
                "headers.sqlite3-journal",
            ] {
                if dir
                    .join(name)
                    .try_exists()
                    .map_err(|_| HeaderCode::Storage)?
                {
                    return Err(HeaderCode::Unknown.into());
                }
            }
        }
        if !create && !path.try_exists().map_err(|_| HeaderCode::Storage)? {
            return Ok(None);
        }
        let lease = if observe {
            let lease = PrivateLease::existing_lease(&dir).map_err(|_| HeaderCode::Storage)?;
            lease
                .require_rollback_format(&path)
                .map_err(|_| HeaderCode::Storage)?;
            lease
        } else {
            private_lease(&dir).map_err(|_| HeaderCode::Storage)?
        };
        check(&dir)?;
        if create && !path.try_exists().map_err(|_| HeaderCode::Storage)? {
            initialize_ledger(&path)?;
        }
        check(&dir)?;
        let ledger = Ledger::open(&path, write)?;
        check(&dir)?;
        Ok(Some(Self {
            ledger,
            _lease: lease,
        }))
    }
}

pub(super) fn check_set(
    db: &Database,
    ledger: Option<&Ledger>,
    provider: &str,
    owner: &str,
) -> Result<Option<Set>, HeaderError> {
    if let Some(l) = ledger {
        if l.unsettled(provider)? {
            return Err(HeaderCode::Unknown.into());
        }
    }
    let set = ledger.map(|l| l.get(provider)).transpose()?.flatten();
    if let Some(set) = &set {
        let current = db
            .get_provider_by_id(provider, "codex")
            .map_err(|_| HeaderCode::Storage)?
            .ok_or(HeaderCode::Stale)?;
        if set.owner != owner
            || definition(&current)? != set.definition
            || origin(&codex::endpoint(text(&current)?)?.1)? != set.origin
        {
            return Err(HeaderCode::Stale.into());
        }
    }
    Ok(set)
}

pub(super) fn resolve(
    db: &Database,
    context: &HeaderContext,
    draft: &HeaderDraft,
    endpoint: &str,
    default_auth: bool,
    ledger: Option<&Ledger>,
    set: Option<&Set>,
) -> Result<ResolvedHeaders, HeaderError> {
    if set.map_or(0, |s| s.version) != draft.expected_version {
        return Err(HeaderCode::Stale.into());
    }
    let credentials = context.credentials(db);
    draft.resolve(
        endpoint,
        set.map(|s| s.origin.as_str()),
        default_auth,
        |id, name, reference| {
            credentials.resolve(
                ledger.ok_or(HeaderCode::CredentialMissing)?,
                &draft.provider_id,
                set.ok_or(HeaderCode::CredentialMissing)?,
                id,
                name,
                reference,
            )
        },
    )
}

pub(crate) fn resolve_draft(
    state: &AppState,
    context: &HeaderContext,
    draft: &HeaderDraft,
    base_url: &str,
    default_auth: bool,
) -> Result<ResolvedHeaders, HeaderError> {
    let owner = context.owner(&state.db, &draft.provider_id)?;
    let store = Store::open(false)?;
    let ledger = store.as_ref().map(|s| &s.ledger);
    let set = check_set(&state.db, ledger, &draft.provider_id, &owner)?;
    let result = resolve(
        &state.db,
        context,
        draft,
        base_url,
        default_auth,
        ledger,
        set.as_ref(),
    )?;
    if context.owner(&state.db, &draft.provider_id)? != owner {
        return Err(HeaderCode::Stale.into());
    }
    Ok(result)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HeaderSummary {
    version: u64,
    origin: String,
    rules: Vec<SummaryRow>,
}

#[derive(Serialize)]
struct SummaryRow {
    id: String,
    name: String,
    sensitive: bool,
    source: serde_json::Value,
    state: &'static str,
}

pub(super) fn source(row: &Row) -> Result<HeaderSourceInput, HeaderError> {
    Ok(match row.source.as_str() {
        "literal"
            if !row.sensitive && public_literal(&row.name.to_ascii_lowercase(), &row.argument) =>
        {
            HeaderSourceInput::Literal {
                value: Zeroizing::new(row.argument.clone()),
            }
        }
        "env" if valid_variable(&row.argument) => HeaderSourceInput::Env {
            variable: row.argument.clone(),
        },
        "credential" if row.argument.starts_with("hc_") && valid_id(&row.argument) => {
            HeaderSourceInput::Credential {
                ref_id: row.argument.clone(),
            }
        }
        _ => return Err(HeaderCode::Storage.into()),
    })
}

pub(crate) fn summary(
    state: &AppState,
    context: &HeaderContext,
    provider_id: &str,
) -> Result<HeaderSummary, HeaderError> {
    let owner = context.owner(&state.db, provider_id)?;
    let store = Store::open(false)?;
    let ledger = store.as_ref().map(|s| &s.ledger);
    let Some(set) = check_set(&state.db, ledger, provider_id, &owner)? else {
        return Ok(HeaderSummary {
            version: 0,
            origin: String::new(),
            rules: vec![],
        });
    };
    let mut rules = Vec::new();
    for row in &set.rows {
        let (value, status) = match source(row)? {
            HeaderSourceInput::Literal { value } => (
                serde_json::json!({"kind":"literal","value":value.as_str()}),
                "ready",
            ),
            HeaderSourceInput::Env { variable } => {
                let present = std::env::var(&variable)
                    .ok()
                    .map(Zeroizing::new)
                    .is_some_and(|v| validate_value(&v).is_ok());
                (
                    serde_json::json!({"kind":"env","variable":variable}),
                    if present { "ready" } else { "missing" },
                )
            }
            HeaderSourceInput::Credential { ref_id } => {
                let found = context.credentials(&state.db).resolve(
                    ledger.ok_or(HeaderCode::Storage)?,
                    provider_id,
                    &set,
                    &row.id,
                    &row.name.to_ascii_lowercase(),
                    &ref_id,
                );
                let status = match found {
                    Ok(_) => "ready",
                    Err(HeaderError {
                        code: HeaderCode::CredentialMissing,
                        ..
                    }) => "missing",
                    Err(HeaderError {
                        code: HeaderCode::CredentialLocked,
                        ..
                    }) => "locked",
                    Err(_) => "unavailable",
                };
                (
                    serde_json::json!({"kind":"credential","refId":ref_id}),
                    status,
                )
            }
        };
        rules.push(SummaryRow {
            id: row.id.clone(),
            name: row.name.clone(),
            sensitive: row.sensitive,
            source: value,
            state: status,
        });
    }
    Ok(HeaderSummary {
        version: set.version,
        origin: set.origin,
        rules,
    })
}

pub(crate) fn resolve_saved(
    db: &Database,
    context: &HeaderContext,
    provider: &Provider,
    destination: &str,
) -> Result<Option<ResolvedHeaders>, HeaderError> {
    let Some(store) = Store::open(false)? else {
        return Ok(None);
    };
    let owner = context.owner(db, &provider.id)?;
    let Some(set) = check_set(db, Some(&store.ledger), &provider.id, &owner)? else {
        return Ok(None);
    };
    if set.rows.is_empty() {
        return Ok(None);
    }
    if definition(provider)? != set.definition {
        return Err(HeaderCode::Stale.into());
    }
    require_origin(&set.origin, destination)?;
    let draft = HeaderDraft {
        target: "codex".into(),
        provider_id: provider.id.clone(),
        expected_version: set.version,
        rules: set
            .rows
            .iter()
            .map(|row| {
                Ok(HeaderRuleInput {
                    id: row.id.clone(),
                    name: row.name.clone(),
                    source: source(row)?,
                    user_marked_sensitive: row.sensitive,
                })
            })
            .collect::<Result<Vec<_>, HeaderError>>()?,
        authorized_for_origin: vec![],
        credential_store: HeaderStoreKind::Native,
    };
    let resolved = resolve(
        db,
        context,
        &draft,
        destination,
        true,
        Some(&store.ledger),
        Some(&set),
    )?;
    if context.owner(db, &provider.id)? != owner {
        return Err(HeaderCode::Stale.into());
    }
    Ok(Some(resolved))
}

pub(super) fn previous(
    context: &HeaderContext,
    db: &Database,
    ledger: Option<&Ledger>,
    provider: &str,
    set: Option<&Set>,
) -> Result<Vec<codex::Managed>, HeaderError> {
    let Some(set) = set else {
        return Ok(vec![]);
    };
    let mut prior = Vec::new();
    for row in &set.rows {
        let (env, value) = match source(row)? {
            HeaderSourceInput::Literal { value } => (false, value),
            HeaderSourceInput::Env { variable } => (true, Zeroizing::new(variable)),
            HeaderSourceInput::Credential { ref_id } => (
                false,
                context.credentials(db).resolve(
                    ledger.ok_or(HeaderCode::Storage)?,
                    provider,
                    set,
                    &row.id,
                    &row.name.to_ascii_lowercase(),
                    &ref_id,
                )?,
            ),
        };
        prior.push(codex::Managed {
            name: row.name.clone(),
            env,
            value,
        });
    }
    Ok(prior)
}

/// Rebuild protected rows from the selected provider on every attempt.
/// A client cannot authorize forwarding a previous provider's values.
pub(crate) fn strip_inbound_managed(headers: &mut HeaderMap) -> Result<(), HeaderError> {
    if let Some(store) = Store::open(false)? {
        for name in store.ledger.managed_names()? {
            let name = parse_name(&name)?;
            if protected(&name) {
                return Err(HeaderCode::AuthenticationConflict.into());
            }
            headers.remove(name);
        }
    }
    Ok(())
}
