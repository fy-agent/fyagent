//! One native validation and materialization boundary for header drafts,
//! Codex rendering, discovery, probes and upstream requests.
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, Weak};
use zeroize::Zeroizing;

const MAX_ROWS: usize = 64;
const MAX_BYTES: usize = 2480;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HeaderCode {
    InvalidInput,
    AmbiguousHeaders,
    TooManyHeaders,
    DuplicateId,
    InvalidName,
    DuplicateName,
    InvalidValue,
    ReservedHeader,
    AuthenticationConflict,
    UnsupportedClient,
    InvalidEnvironment,
    EnvironmentMissing,
    CredentialMissing,
    CredentialLocked,
    CredentialDenied,
    CredentialUnavailable,
    OriginConfirmationRequired,
    InvalidOrigin,
    CrossOrigin,
    DowngradeBlocked,
    ExternalConflict,
    ExtensionConflict,
    PlaintextConfirmationRequired,
    Stale,
    PreviewExpired,
    Storage,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HeaderError {
    pub(crate) code: HeaderCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) row_id: Option<String>,
}

impl From<HeaderCode> for HeaderError {
    fn from(code: HeaderCode) -> Self {
        Self { code, row_id: None }
    }
}

impl HeaderError {
    fn row(mut self, id: &str) -> Self {
        if valid_id(id) {
            self.row_id = Some(id.to_owned());
        }
        self
    }
    pub(crate) fn safe_code(&self) -> String {
        serde_json::to_value(self.code)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "invalid_input".to_owned())
    }
}

fn valid_id(id: &str) -> bool {
    (1..=80).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn secret_string<'de, D: Deserializer<'de>>(d: D) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(d).map(Zeroizing::new)
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum HeaderSourceInput {
    Literal {
        #[serde(deserialize_with = "secret_string")]
        value: Zeroizing<String>,
    },
    Credential {
        ref_id: String,
    },
    Env {
        variable: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HeaderRuleInput {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) source: HeaderSourceInput,
    #[serde(default)]
    pub(crate) user_marked_sensitive: bool,
}

#[derive(Copy, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum HeaderStoreKind {
    #[default]
    Native,
    LocalVault,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Authorization {
    id: String,
    origin: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HeaderDraft {
    pub(crate) target: String,
    pub(crate) provider_id: String,
    pub(crate) expected_version: u64,
    pub(crate) rules: Vec<HeaderRuleInput>,
    #[serde(default)]
    authorized_for_origin: Vec<Authorization>,
    #[serde(default)]
    pub(crate) credential_store: HeaderStoreKind,
}

pub(crate) fn origin(raw: &str) -> Result<String, HeaderError> {
    let url = url::Url::parse(raw).map_err(|_| HeaderCode::InvalidOrigin)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || raw.chars().any(char::is_control)
        || raw.trim() != raw
    {
        return Err(HeaderCode::InvalidOrigin.into());
    }
    Ok(url.origin().ascii_serialization())
}

pub(crate) fn require_origin(from: &str, to: &str) -> Result<(), HeaderError> {
    let old = origin(from)?;
    let next = origin(to)?;
    if old.starts_with("https:") && next.starts_with("http:") {
        return Err(HeaderCode::DowngradeBlocked.into());
    }
    if old != next {
        return Err(HeaderCode::CrossOrigin.into());
    }
    Ok(())
}

/// A stopped redirect is a normal response in reqwest. Resolve relative
/// locations against the last safe hop; never return either URL to callers.
pub(crate) fn redirect_blocker(response: &reqwest::Response) -> Option<HeaderCode> {
    let from = response.url();
    let target = response
        .headers()
        .get(http::header::LOCATION)?
        .to_str()
        .ok()
        .and_then(|location| from.join(location).ok());
    match target {
        Some(to) => require_origin(from.as_str(), to.as_str())
            .err()
            .map(|e| e.code),
        None => Some(HeaderCode::InvalidOrigin),
    }
}

pub(crate) fn same_origin_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10
            || !attempt.previous().first().is_some_and(|previous| {
                require_origin(previous.as_str(), attempt.url().as_str()).is_ok()
            })
        {
            attempt.stop()
        } else {
            attempt.follow()
        }
    })
}

fn parse_name(raw: &str) -> Result<HeaderName, HeaderError> {
    if raw.len() > 256 {
        return Err(HeaderCode::InvalidName.into());
    }
    let name = HeaderName::from_bytes(raw.as_bytes()).map_err(|_| HeaderCode::InvalidName)?;
    if matches!(
        name.as_str(),
        "host"
            | "content-length"
            | "transfer-encoding"
            | "connection"
            | "te"
            | "trailer"
            | "upgrade"
            | "keep-alive"
            | "proxy-connection"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "content-type"
            | "content-encoding"
            | "accept"
            | "accept-encoding"
            | "user-agent"
            | "expect"
            | "forwarded"
            | "via"
            | "chatgpt-account-id"
            | "session_id"
            | "x-codex-window-id"
            | "x-client-request-id"
    ) || name.as_str().starts_with("x-forwarded-")
    {
        return Err(HeaderCode::ReservedHeader.into());
    }
    Ok(name)
}

fn valid_variable(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && !name.as_bytes()[0].is_ascii_digit()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn protected(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "authorization" | "x-api-key" | "x-goog-api-key" | "api-key"
    )
}

fn validate_value(raw: &str) -> Result<(), HeaderError> {
    if raw.trim().is_empty()
        || raw.len() > MAX_BYTES
        || raw.chars().any(char::is_control)
        || raw.trim() != raw
    {
        return Err(HeaderCode::InvalidValue.into());
    }
    Ok(())
}

fn header_value(raw: &str) -> Result<HeaderValue, HeaderError> {
    validate_value(raw)?;
    // HeaderMap clones share the owner. The final request drop clears its
    // backing allocation on success, failure, timeout and cancellation.
    let bytes = Bytes::from_owner(Zeroizing::new(raw.as_bytes().to_vec()));
    let mut value = HeaderValue::from_maybe_shared(bytes).map_err(|_| HeaderCode::InvalidValue)?;
    value.set_sensitive(true);
    Ok(value)
}

pub(super) fn public_literal(name: &str, raw: &str) -> bool {
    if !matches!(
        name,
        "x-team-id" | "x-tenant-id" | "x-project-id" | "x-api-version"
    ) || raw.len() > 24
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return false;
    }
    let lower = Zeroizing::new(raw.to_ascii_lowercase());
    ![
        "token", "secret", "auth", "key", "bearer", "sk-", "sk_", "ghp_", "eyj", "cookie",
        "session", "password",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn admit_name(
    raw: &str,
    seen: &mut HashSet<HeaderName>,
    has_auth: &mut bool,
) -> Result<HeaderName, HeaderError> {
    let name = parse_name(raw)?;
    if !seen.insert(name.clone()) {
        return Err(HeaderCode::DuplicateName.into());
    }
    if protected(&name) && std::mem::replace(has_auth, true) {
        return Err(HeaderCode::AuthenticationConflict.into());
    }
    Ok(name)
}

pub(crate) fn add_legacy(
    headers: &mut HeaderMap,
    custom: &BTreeMap<String, String>,
) -> Result<(), HeaderError> {
    if custom.len() > MAX_ROWS {
        return Err(HeaderCode::TooManyHeaders.into());
    }
    let mut seen = HashSet::new();
    let mut has_auth = headers.keys().any(protected);
    for (raw, value) in custom {
        let name = admit_name(raw, &mut seen, &mut has_auth)?;
        headers.insert(name, header_value(value)?);
    }
    Ok(())
}

struct ResolvedRow {
    id: String,
    original_name: String,
    name: HeaderName,
    value: Zeroizing<String>,
    sensitive: bool,
    variable: Option<String>,
}

pub(crate) struct ResolvedHeaders {
    origin: String,
    rows: Vec<ResolvedRow>,
}

impl ResolvedHeaders {
    pub(crate) fn attach(&self, url: &str, headers: &mut HeaderMap) -> Result<(), HeaderError> {
        require_origin(&self.origin, url)?;
        let mut has_auth = headers.keys().any(protected);
        for row in &self.rows {
            if protected(&row.name) && std::mem::replace(&mut has_auth, true) {
                return Err(HeaderError::from(HeaderCode::AuthenticationConflict).row(&row.id));
            }
            if headers.contains_key(&row.name) {
                return Err(HeaderError::from(HeaderCode::DuplicateName).row(&row.id));
            }
            headers.insert(row.name.clone(), header_value(&row.value)?);
        }
        Ok(())
    }
    pub(crate) fn has_authorization(&self) -> bool {
        self.rows
            .iter()
            .any(|row| row.name == http::header::AUTHORIZATION)
    }
}

impl HeaderDraft {
    pub(crate) fn resolve(
        &self,
        endpoint: &str,
        prior_origin: Option<&str>,
        default_auth: bool,
        mut credential: impl FnMut(&str, &str, &str) -> Result<Zeroizing<String>, HeaderError>,
    ) -> Result<ResolvedHeaders, HeaderError> {
        self.resolve_using(
            endpoint,
            prior_origin,
            default_auth,
            &mut credential,
            |variable| std::env::var(variable).ok().map(Zeroizing::new),
        )
    }

    fn resolve_using(
        &self,
        endpoint: &str,
        prior_origin: Option<&str>,
        mut default_auth: bool,
        credential: &mut impl FnMut(&str, &str, &str) -> Result<Zeroizing<String>, HeaderError>,
        mut env: impl FnMut(&str) -> Option<Zeroizing<String>>,
    ) -> Result<ResolvedHeaders, HeaderError> {
        if self.target != "codex" {
            return Err(HeaderCode::UnsupportedClient.into());
        }
        if self.provider_id.trim().is_empty()
            || self.provider_id.len() > 256
            || self.provider_id.chars().any(char::is_control)
        {
            return Err(HeaderCode::InvalidInput.into());
        }
        if self.rules.len() > MAX_ROWS || self.authorized_for_origin.len() > MAX_ROWS {
            return Err(HeaderCode::TooManyHeaders.into());
        }
        let target = origin(endpoint)?;
        let changed = prior_origin
            .map(origin)
            .transpose()?
            .is_some_and(|old| old != target);
        let mut authorized = HashSet::new();
        for grant in &self.authorized_for_origin {
            if grant.origin != target || !authorized.insert(&grant.id) {
                return Err(HeaderError::from(HeaderCode::InvalidInput).row(&grant.id));
            }
        }
        let mut ids = HashSet::new();
        let mut seen = HashSet::new();
        let mut checked = Vec::new();
        for rule in &self.rules {
            let fail = |code| HeaderError::from(code).row(&rule.id);
            if !valid_id(&rule.id) {
                return Err(HeaderCode::InvalidInput.into());
            }
            if !ids.insert(&rule.id) {
                return Err(fail(HeaderCode::DuplicateId));
            }
            let name = admit_name(&rule.name, &mut seen, &mut default_auth)
                .map_err(|e| e.row(&rule.id))?;
            let sensitive = match &rule.source {
                HeaderSourceInput::Literal { value } => {
                    validate_value(value).map_err(|e| e.row(&rule.id))?;
                    rule.user_marked_sensitive || !public_literal(name.as_str(), value)
                }
                HeaderSourceInput::Env { variable } => {
                    if !valid_variable(variable) {
                        return Err(fail(HeaderCode::InvalidEnvironment));
                    }
                    true
                }
                HeaderSourceInput::Credential { ref_id } => {
                    if !ref_id.starts_with("hc_") || !valid_id(ref_id) {
                        return Err(fail(HeaderCode::CredentialMissing));
                    }
                    true
                }
            };
            if sensitive && changed && !authorized.contains(&rule.id) {
                return Err(fail(HeaderCode::OriginConfirmationRequired));
            }
            checked.push((rule, name, sensitive));
        }
        if !authorized.is_subset(&ids) {
            return Err(HeaderCode::InvalidInput.into());
        }
        let mut rows = Vec::new();
        for (rule, name, sensitive) in checked {
            let (value, variable) = match &rule.source {
                HeaderSourceInput::Literal { value } => (Zeroizing::new(value.to_string()), None),
                HeaderSourceInput::Env { variable } => (
                    env(variable).ok_or_else(|| {
                        HeaderError::from(HeaderCode::EnvironmentMissing).row(&rule.id)
                    })?,
                    Some(variable.clone()),
                ),
                HeaderSourceInput::Credential { ref_id } => (
                    credential(&rule.id, name.as_str(), ref_id).map_err(|e| e.row(&rule.id))?,
                    None,
                ),
            };
            validate_value(&value).map_err(|e| e.row(&rule.id))?;
            rows.push(ResolvedRow {
                id: rule.id.clone(),
                original_name: rule.name.clone(),
                name,
                value,
                sensitive,
                variable,
            });
        }
        Ok(ResolvedHeaders {
            origin: target,
            rows,
        })
    }
}

#[cfg(test)]
mod tests;

mod codex;
pub(crate) mod distribution;

mod material;
impl From<rusqlite::Error> for HeaderError {
    fn from(_: rusqlite::Error) -> Self {
        HeaderCode::Storage.into()
    }
}
pub(crate) mod history;
mod recovery;

// The reachability command supplies a saved provider but not AppState. Reuse
// the installation's actual vault and ownership verifier, never reopen the DB.
static PROBE_DB: Mutex<Weak<crate::database::Database>> = Mutex::new(Weak::new());

pub(crate) fn reconcile(
    state: &crate::store::AppState,
    context: &HeaderContext,
    provider_id: &str,
) -> Result<(), HeaderError> {
    recovery::reconcile(state, context, provider_id)?;
    *PROBE_DB.lock().map_err(|_| HeaderCode::Storage)? = std::sync::Arc::downgrade(&state.db);
    Ok(())
}

pub(crate) fn resolve_reachability(
    provider: &crate::provider::Provider,
    destination: &str,
) -> Result<Option<ResolvedHeaders>, HeaderError> {
    let db = PROBE_DB.lock().map_err(|_| HeaderCode::Storage)?.upgrade();
    let Some(db) = db else {
        guard_direct(provider)?;
        return Ok(None);
    };
    resolve_saved(
        &db,
        &HeaderContext::for_database(&db),
        provider,
        destination,
    )
}
mod store;
pub(crate) use store::{
    resolve_draft, resolve_saved, strip_inbound_managed, summary, HeaderContext, HeaderSummary,
};
mod plan;
pub(crate) use plan::{guard_direct, HeaderApply, HeaderCommit};
pub use plan::{HeaderPlan, HeaderPreview, Projection};

/// Portable evidence only. A credential's header name identifies the binding
/// to recreate; neither its local handle nor its material is portable.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum PortableHeader {
    Literal { name: String, value: String },
    Env { name: String, variable: String },
    Credential { name: String },
}

impl PortableHeader {
    fn validate(&self) -> Result<(), HeaderError> {
        let name = match self {
            Self::Literal { name, value } => {
                validate_value(value)?;
                if !public_literal(&name.to_ascii_lowercase(), value) {
                    return Err(HeaderCode::InvalidValue.into());
                }
                name
            }
            Self::Env { name, variable } => {
                if !valid_variable(variable) {
                    return Err(HeaderCode::InvalidEnvironment.into());
                }
                name
            }
            Self::Credential { name } => name,
        };
        parse_name(name)?;
        Ok(())
    }
}

pub(crate) fn portable_headers(
    db: &crate::database::Database,
    provider_id: &str,
    base_url: &str,
) -> Result<Vec<PortableHeader>, HeaderError> {
    let provider = db
        .get_provider_by_id(provider_id, "codex")
        .map_err(|_| HeaderCode::Storage)?
        .ok_or(HeaderCode::Stale)?;
    let doc = codex::parse(store::text(&provider)?)?;
    let (_, table, endpoint) = codex::selected_provider(&doc)?;
    require_origin(base_url, endpoint)?;
    let mut external = codex::values(table)?;
    external.remove(crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER);
    let mut result = Vec::new();
    if let Some(store) = store::Store::observe()? {
        let context = HeaderContext::for_database(db);
        let owner = context.owner(db, provider_id)?;
        if let Some(set) = store::check_set(db, Some(&store.ledger), provider_id, &owner)? {
            require_origin(&set.origin, base_url)?;
            for row in set.rows {
                let source = store::source(&row)?;
                let name = row.name;
                external.remove(&name.to_ascii_lowercase());
                result.push(match source {
                    HeaderSourceInput::Literal { value } => PortableHeader::Literal {
                        name,
                        value: value.to_string(),
                    },
                    HeaderSourceInput::Env { variable } => PortableHeader::Env { name, variable },
                    HeaderSourceInput::Credential { .. } => PortableHeader::Credential { name },
                });
            }
        }
        if context.owner(db, provider_id)? != owner {
            return Err(HeaderCode::Stale.into());
        }
    }
    // Legacy Codex tables have no sensitivity flag. Only the native public
    // literal allowlist may cross the boundary, even with encrypted export.
    for (key, row) in external {
        let name = row.name;
        result.push(if row.env && valid_variable(&row.value) {
            PortableHeader::Env {
                name,
                variable: row.value.to_string(),
            }
        } else if !row.env && public_literal(&key, &row.value) && !row.value.is_empty() {
            PortableHeader::Literal {
                name,
                value: row.value.to_string(),
            }
        } else {
            PortableHeader::Credential { name }
        });
    }
    validate_portable_headers(&result)?;
    Ok(result)
}

pub(crate) fn validate_portable_headers(rows: &[PortableHeader]) -> Result<(), HeaderError> {
    if rows.len() > MAX_ROWS {
        return Err(HeaderCode::TooManyHeaders.into());
    }
    rows.iter().try_for_each(PortableHeader::validate)
}

#[cfg(test)]
#[tokio::test]
#[serial_test::serial]
async fn stream_check_sends_only_origin_bound_saved_headers_and_stops_at_redirect() {
    use crate::{
        app_config::AppType,
        database::{
            dao::provider_headers::{Admission, Row},
            Database,
        },
        provider::Provider,
        services::stream_check::{StreamCheckConfig, StreamCheckService},
        store::AppState,
    };
    use axum::{routing::get, Router};
    use tokio::net::TcpListener;

    let home = tempfile::tempdir().unwrap();
    let _home = crate::config::TestHomeGuard::set(&home.path().canonicalize().unwrap());
    std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
    let state = AppState::new(std::sync::Arc::new(Database::memory().unwrap()));
    state.db.ensure_route_incarnation().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = format!("http://{}/?key=query-canary", other.local_addr().unwrap());
    let config =
        format!("model_provider = 'main'\n[model_providers.main]\nbase_url = '{origin}'\n");
    let provider = Provider::with_id(
        "fixture".into(),
        "Gateway".into(),
        serde_json::json!({"config": config}),
        None,
    );
    let db = &state.db;
    db.save_provider_record("codex", &provider).unwrap();
    let context = HeaderContext::for_database(db);
    reconcile(&state, &context, &provider.id).unwrap();
    let owner = context.owner(db, &provider.id).unwrap();
    let admission = Admission {
        provider: &provider.id,
        owner: &owner,
        origin: &origin,
        operation: "probe-op",
        stamp: "probe-stamp",
        preview: "probe-preview",
        expected: 0,
    };
    let row = ResolvedRow {
        id: "gateway".into(),
        original_name: "X-Gateway-Auth".into(),
        name: HeaderName::from_static("x-gateway-auth"),
        value: Zeroizing::new("private-canary".into()),
        sensitive: true,
        variable: None,
    };
    let mut store = store::Store::open(true).unwrap().unwrap();
    let ledger = &mut store.ledger;
    ledger.admit(&admission).unwrap();
    let reference = context
        .credentials(db)
        .create(ledger, &admission, &row, HeaderStoreKind::Native)
        .unwrap();
    ledger
        .publishing(
            &admission,
            &[Row {
                id: row.id,
                name: row.original_name,
                source: "credential".into(),
                argument: reference,
                sensitive: true,
            }],
        )
        .unwrap();
    ledger.verified(&admission, "proof").unwrap();
    ledger
        .finish(&admission, &store::definition(&provider).unwrap(), "proof")
        .unwrap();
    drop(store);
    let metadata = portable_headers(db, &provider.id, &origin).unwrap();
    assert_eq!(
        serde_json::to_value(metadata).unwrap(),
        serde_json::json!([
            {"kind":"credential","name":"X-Gateway-Auth"}
        ])
    );
    let route = Router::new().route(
        "/",
        get(move |headers: HeaderMap| async move {
            assert!(headers["x-gateway-auth"] == "private-canary");
            assert!(!headers.contains_key(http::header::AUTHORIZATION));
            axum::response::Redirect::temporary(&destination)
        }),
    );
    let task = tokio::spawn(async move { axum::serve(listener, route).await.unwrap() });
    let config = StreamCheckConfig {
        timeout_secs: 2,
        max_retries: 0,
        ..Default::default()
    };
    let result = StreamCheckService::check_with_retry(&AppType::Codex, &provider, &config, None)
        .await
        .unwrap();
    assert_eq!(result.http_status, Some(307));
    assert!(!serde_json::to_string(&result).unwrap().contains("canary"));
    let foreign = format!("http://{}", other.local_addr().unwrap());
    let err =
        StreamCheckService::check_with_retry(&AppType::Codex, &provider, &config, Some(foreign))
            .await
            .unwrap_err();
    assert!(err.to_string().contains("cross_origin"));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), other.accept())
            .await
            .is_err()
    );
    task.abort();
}

pub(super) fn public_provider_headers(value: &serde_json::Value) -> bool {
    let Some(values) = value.as_object() else {
        return false;
    };
    let mut seen = HashSet::new();
    values.len() <= MAX_ROWS
        && values.iter().all(|(key, value)| {
            let Some(raw) = value.as_str() else {
                return false;
            };
            let Ok(name) = parse_name(key) else {
                return false;
            };
            if !seen.insert(name.clone()) || validate_value(raw).is_err() {
                return false;
            }
            (name.as_str() == crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER
                && raw == crate::codex_config::CODEX_IMAGE_EXTENSION_VALUE)
                || public_literal(name.as_str(), raw)
        })
}
