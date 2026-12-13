//! Desktop-only Codex intake. Until confirmation the credential exists in one
//! expiring native slot. It is never registered as a normal quick-setup draft.
use super::*;
use crate::codex_config::{
    get_codex_auth_path, get_codex_config_path, get_codex_model_catalog_path,
};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(crate) const BASE_URL: &str = "https://api.openai.com/v1";
type Result<T> = std::result::Result<T, ChangePlanErrorCode>;
use ChangePlanErrorCode::{InvalidConfiguration as Invalid, Stale};

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Disposition {
    Create,
    Reuse,
    Unchanged,
}

struct Fields<'a> {
    key: &'a str,
    model: &'a str,
}

fn parse(raw: &str) -> Result<Fields<'_>> {
    if raw.len() > 8192 || !raw.is_ascii() {
        return Err(Invalid);
    }
    let mut key = None;
    let mut model = None;
    let mut url = None;
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        let (name, value) = line.trim().split_once('=').ok_or(Invalid)?;
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(value);
        let slot = match name.trim() {
            "OPENAI_API_KEY" => &mut key,
            "OPENAI_MODEL" => &mut model,
            "OPENAI_BASE_URL" => &mut url,
            _ => return Err(Invalid),
        };
        if slot.replace(value).is_some() {
            return Err(Invalid);
        }
    }
    let key = key.ok_or(Invalid)?;
    let model = model.ok_or(Invalid)?;
    if !matches!(
        model,
        "gpt-5"
            | "gpt-5-mini"
            | "gpt-5.1"
            | "gpt-5.2"
            | "gpt-5.3-codex"
            | "gpt-5.4"
            | "gpt-5.5"
            | "gpt-4.1"
            | "gpt-4o"
    ) || url.map(|s| s.strip_suffix('/').unwrap_or(s)) != Some(BASE_URL)
        || !(16..=1024).contains(&key.len())
        || !key.starts_with("sk-")
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(Invalid);
    }
    Ok(Fields { key, model })
}

#[derive(PartialEq, Eq)]
struct Baseline {
    fingerprint: [u8; 32],
    config_hash: Option<String>,
    disposition: Disposition,
    reuse: Option<String>,
}

pub(crate) struct Intent {
    text: Zeroizing<String>,
    baseline: Baseline,
}
impl Intent {
    #[cfg(test)]
    pub(super) fn review(state: &AppState, text: Zeroizing<String>) -> Result<Self> {
        Self::read_for_review(state, || Some(text))
    }
    pub(crate) fn read_for_review(
        state: &AppState,
        read: impl FnOnce() -> Option<Zeroizing<String>>,
    ) -> Result<Self> {
        let _guard = ProviderService::lock_provider_mutation(state, &AppType::Codex);
        let text = read().ok_or(Invalid)?;
        let fields = parse(&text)?;
        let baseline = inspect(state, &fields)?;
        Ok(Self { text, baseline })
    }
    pub(crate) fn display(&self) -> Result<(String, Disposition)> {
        Ok((
            parse(&self.text)?.model.to_owned(),
            self.baseline.disposition,
        ))
    }
}

pub(super) fn plain_endpoint(provider: &Provider, model: &str) -> bool {
    if provider.uses_managed_account_auth()
        || provider.uses_subscription_proxy()
        || provider.is_codex_oauth()
        || provider.is_xai_oauth()
        || crate::proxy::providers::is_codex_official_provider(provider)
        || provider
            .meta
            .as_ref()
            .is_some_and(|m| m.auth_binding.is_some() || m.provider_type.is_some())
    {
        return false;
    }
    let Some(doc) = provider
        .settings_config
        .get("config")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<toml::Table>().ok())
    else {
        return false;
    };
    let Some(route) = doc
        .get("model_provider")
        .and_then(toml::Value::as_str)
        .and_then(|id| doc.get("model_providers")?.get(id)?.as_table())
    else {
        return false;
    };
    doc.get("model").and_then(toml::Value::as_str) == Some(model)
        && route.get("wire_api").and_then(toml::Value::as_str) == Some("responses")
        && route.get("base_url").and_then(toml::Value::as_str) == Some(BASE_URL)
        && route
            .get("requires_openai_auth")
            .and_then(toml::Value::as_bool)
            == Some(true)
        && route.keys().all(|k| {
            matches!(
                k.as_str(),
                "name" | "base_url" | "requires_openai_auth" | "wire_api"
            )
        })
}

// The Codex writer may preserve an unrelated official login or remove
// auth.json when the selected provider supplies its own bearer. Inspect that
// exact active table first. Never accept another provider's inactive token.
pub(super) fn check_live_key(key: &str) -> Result<()> {
    let config =
        Zeroizing::new(std::fs::read_to_string(get_codex_config_path()).map_err(|_| Invalid)?);
    let doc = config.parse::<toml::Table>().map_err(|_| Invalid)?;
    let route = doc
        .get("model_provider")
        .and_then(toml::Value::as_str)
        .and_then(|id| doc.get("model_providers")?.get(id)?.as_table())
        .ok_or(Invalid)?;
    if route.get("base_url").and_then(toml::Value::as_str) != Some(BASE_URL)
        || [
            "env_key",
            "auth",
            "aws",
            "http_headers",
            "env_http_headers",
            "query_params",
        ]
        .iter()
        .any(|k| route.contains_key(*k))
    {
        return Err(Invalid);
    }
    if let Some(token) = route.get("experimental_bearer_token") {
        return (token.as_str() == Some(key)).then_some(()).ok_or(Invalid);
    }
    if route
        .get("requires_openai_auth")
        .and_then(toml::Value::as_bool)
        != Some(true)
    {
        return Err(Invalid);
    }
    let bytes = Zeroizing::new(std::fs::read(get_codex_auth_path()).map_err(|_| Invalid)?);
    let auth: Value = serde_json::from_slice(&bytes).map_err(|_| Invalid)?;
    (auth.get("OPENAI_API_KEY").and_then(Value::as_str) == Some(key)
        && auth
            .get("auth_mode")
            .is_none_or(|v| v.as_str() == Some("apikey"))
        && crate::codex_config::native_file_projection_allowed(&config).unwrap_or(false)
        && auth.as_object().is_some_and(|o| {
            o.keys()
                .all(|k| matches!(k.as_str(), "OPENAI_API_KEY" | "auth_mode"))
        }))
    .then_some(())
    .ok_or(Invalid)
}

fn file_fingerprint(hash: &mut Sha256, path: std::path::PathBuf) -> Result<Option<String>> {
    hash.update(path.as_os_str().as_encoded_bytes());
    hash.update([0]);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            hash.update([0]);
            Ok(None)
        }
        Ok(meta) if meta.is_file() && meta.len() <= 8 * 1024 * 1024 => {
            let bytes = Zeroizing::new(std::fs::read(path).map_err(|_| Invalid)?);
            hash.update([1]);
            let digest = Sha256::digest(bytes.as_slice());
            hash.update(digest);
            Ok(Some(format!("{digest:x}")))
        }
        _ => Err(Invalid),
    }
}

// Fingerprints are short-lived and local. They cover the whole reviewed file,
// including unrelated edits that are outside the routing projection of #478.
fn inspect(state: &AppState, fields: &Fields<'_>) -> Result<Baseline> {
    let env = inspect_codex_switch_environment(state).map_err(credential_failure)?;
    if env.has_live_backup || env.live_taken_over || crate::mode::current::is_proxy(&AppType::Codex)
    {
        return Err(Invalid);
    }
    let providers = state.db.get_all_providers("codex").map_err(|_| Invalid)?;
    let mut hash = Sha256::new();
    let current = state
        .db
        .get_current_provider("codex")
        .map_err(|_| Invalid)?;
    let device = crate::settings::get_current_provider(&AppType::Codex);
    let snippet = state.db.get_config_snippet("codex").map_err(|_| Invalid)?;
    let mut rows = providers.iter().collect::<Vec<_>>();
    rows.sort_by_key(|(id, _)| *id);
    if current
        .iter()
        .chain(device.iter())
        .any(|id| id.contains(fields.key))
        || rows
            .iter()
            .any(|(id, row)| id.contains(fields.key) || row.name.contains(fields.key))
    {
        return Err(Invalid);
    }
    let mut records =
        serde_json::to_value((&current, &device, &snippet, &rows)).map_err(|_| Invalid)?;
    records.sort_all_objects();
    let bytes = Zeroizing::new(serde_json::to_vec(&records).map_err(|_| Invalid)?);
    hash.update(Sha256::digest(bytes.as_slice()));
    let config_hash = file_fingerprint(&mut hash, get_codex_config_path())?;
    for path in [
        get_codex_auth_path(),
        get_codex_model_catalog_path(),
        crate::codex_config::get_codex_managed_oauth_live_auth_marker_path(),
    ] {
        file_fingerprint(&mut hash, path)?;
    }
    let mut reuse = None;
    for (id, provider) in rows {
        if !plain_endpoint(provider, fields.model) {
            continue;
        }
        let resolved =
            crate::services::provider::ProviderCredentials::resolve(&state.db, "codex", provider)
                .map_err(credential_failure)?;
        if !plain_endpoint(&resolved, fields.model)
            || resolved
                .settings_config
                .pointer("/auth/OPENAI_API_KEY")
                .and_then(Value::as_str)
                != Some(fields.key)
        {
            continue;
        }
        // Multiple identities are never collapsed by name or endpoint.
        // Never overwrite a user-owned route with the same name, including
        // dormant routes with their own credentials or request parameters.
        let desired = resolved
            .settings_config
            .get("config")
            .and_then(Value::as_str)
            .ok_or(Invalid)?
            .parse::<toml::Table>()
            .map_err(|_| Invalid)?;
        let route = desired
            .get("model_provider")
            .and_then(toml::Value::as_str)
            .ok_or(Invalid)?;
        let live = env
            .live_settings
            .get("config")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .parse::<toml::Table>()
            .map_err(|_| Invalid)?;
        if let Some(table) = live.get("model_providers").and_then(|t| t.get(route)) {
            let mut table = table.as_table().cloned().ok_or(Invalid)?;
            if let Some(token) = table.remove("experimental_bearer_token") {
                if token.as_str() != Some(fields.key) {
                    return Err(Invalid);
                }
            }
            if desired
                .get("model_providers")
                .and_then(|t| t.get(route))
                .and_then(toml::Value::as_table)
                != Some(&table)
            {
                return Err(Invalid);
            }
        }
        if reuse.replace(id.clone()).is_some() {
            return Err(Invalid);
        }
    }
    let disposition = match &reuse {
        Some(id) => {
            let inspection = inspect_codex_switch(state, id, CodexSwitchIntent::ReviewedRoute)?;
            if inspection.is_fully_target() {
                check_live_key(fields.key)?;
                Disposition::Unchanged
            } else {
                Disposition::Reuse
            }
        }
        None if providers.contains_key(QUICK_SETUP_CODEX_PROVIDER_ID) => return Err(Invalid),
        None => {
            // Never adopt an unowned (even inactive) provider table. The
            // palette uses its own name so an existing custom route survives.
            for contents in [
                env.live_settings.get("config").and_then(Value::as_str),
                snippet.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                let doc = contents.parse::<toml::Table>().map_err(|_| Invalid)?;
                if let Some(tables) = doc.get("model_providers") {
                    if tables.as_table().ok_or(Invalid)?.contains_key(ROUTE) {
                        return Err(Invalid);
                    }
                }
            }
            Disposition::Create
        }
    };
    Ok(Baseline {
        fingerprint: hash.finalize().into(),
        config_hash,
        reuse,
        disposition,
    })
}

pub(crate) const ROUTE: &str = "fyagent_openai";
const CONTRACT_PREFIX: &str = "fyagent-change-plan/v2/palette/";
pub(crate) fn contract(tenant: Uuid, route: Uuid, project: Uuid) -> String {
    let mut hash = Sha256::new();
    for id in [tenant, route, project] {
        hash.update(id.as_bytes());
    }
    format!("{CONTRACT_PREFIX}{:x}", hash.finalize())
}
pub(super) fn is_order(value: &str) -> bool {
    value
        .strip_prefix(CONTRACT_PREFIX)
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

pub(super) struct Approval<'a> {
    pub(super) contract: &'a str,
    pub(super) provider: Option<Provider>,
    pub(super) verified: &'a dyn Fn() -> bool,
}

// Recheck under the same transaction and provider locks as the existing
// executor. Materialize the provider only for an approved create, then move it
// directly into the admitted writer. No separate IPC can retrieve this draft.
pub(crate) fn apply(
    state: &AppState,
    order: Uuid,
    scope: &str,
    claim: impl FnOnce() -> Option<Intent>,
    valid: impl Fn() -> bool,
    build: impl FnOnce(&str, &str) -> Option<Provider>,
    observer: impl Fn(ChangeJobEventHint),
) -> Result<ApplyChangePlanOutcome> {
    let _tx = crate::services::change_snapshot::transaction_lock().map_err(|_| Stale)?;
    let _guard = ProviderService::lock_provider_mutation(state, &AppType::Codex);
    if !is_order(scope) || !valid() {
        return Err(Stale);
    }
    let intent = claim().ok_or(Stale)?;
    let fields = parse(&intent.text)?;
    if !valid() || intent.baseline != inspect(state, &fields)? {
        return Err(Stale);
    }
    let now = chrono::Utc::now().timestamp();
    let (mut plan, approved) = match intent.baseline.disposition {
        Disposition::Unchanged => return Err(ChangePlanErrorCode::TargetAlreadyCurrent),
        Disposition::Reuse => (
            ChangePlanService::codex_switch_locked(
                state,
                intent.baseline.reuse.as_deref().ok_or(Invalid)?,
                now,
                CodexSwitchIntent::ReviewedRoute,
            )?,
            None,
        ),
        Disposition::Create => {
            let provider = build(fields.model, fields.key).ok_or(Invalid)?;
            if provider.id != QUICK_SETUP_CODEX_PROVIDER_ID
                || !plain_endpoint(&provider, fields.model)
            {
                return Err(Invalid);
            }
            let (plan, draft) = ChangePlanService::codex_upsert_locked(
                state,
                provider,
                now,
                CodexSwitchIntent::ReviewedRoute,
            )?;
            (plan, Some(draft))
        }
    };
    if intent.baseline != inspect(state, &fields)? || !valid() {
        return Err(Stale);
    }
    let still_reviewed =
        || inspect(state, &fields).is_ok_and(|live| live == intent.baseline) && valid();
    let verified = || {
        inspect(state, &fields).is_ok_and(|live| {
            live.disposition == Disposition::Unchanged
                && live.reuse.as_deref() == Some(plan.public.target_provider_id.as_str())
        })
    };
    plan.contract_digest = scope.into();
    plan.public.plan_id = order.to_string();
    state.db.insert_change_plan(&plan).map_err(|_| Stale)?;
    let write = |provider: Provider, reuse: bool| {
        let request = crate::services::provider::PaletteWrite {
            reuse,
            expected: intent.baseline.config_hash.clone(),
            valid: &still_reviewed,
        };
        ProviderService::activate_reviewed_codex(state, provider, &request)
            .map(|r| WriterReceipt {
                live_config_changed: r.live_config_changed,
            })
            .map_err(|_| ())
    };
    ChangePlanService::apply_registered_locked(
        state,
        CodexApplyIdentity {
            plan_id: &plan.public.plan_id,
            plan_digest: &plan.public.plan_digest,
            now,
        },
        Some(Approval {
            contract: scope,
            provider: approved,
            verified: &verified,
        }),
        |id| {
            let provider = state
                .db
                .get_provider_by_id(id, "codex")
                .map_err(|_| ())?
                .ok_or(())?;
            write(provider, true)
        },
        |p| write(p, false),
        observer,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const ENV:&str="OPENAI_BASE_URL=https://api.openai.com/v1\nOPENAI_MODEL='gpt-5'\r\nOPENAI_API_KEY=sk-synthetic-palette-fixture";
    #[test]
    fn palette515_closed_env_and_duplicate_rejection() {
        assert_eq!(parse(ENV).unwrap().model, "gpt-5");
        for text in [
            format!("{ENV}\nFREE=ignore"),
            format!("{ENV}\nOPENAI_MODEL=gpt-5"),
            ENV.replace("openai.com", "openai.com.invalid"),
            ENV.replace("v1", "v1?token=test"),
            ENV.replace("gpt-5", "sk-unverified"),
            ENV.replace("gpt-5", "gpt-5\0"),
            "sk-synthetic-palette-fixture".into(),
            format!("{ENV}\nplain text"),
        ] {
            assert!(parse(&text).is_err());
        }
    }
}
