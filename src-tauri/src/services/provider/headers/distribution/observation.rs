//! Read registration and projection evidence without resolving a credential.
//! The writer owns a separately authorized, fresh materialization.
use super::*;
use crate::database::dao::provider_headers::Row;
use serde_json::Value;
use toml_edit::DocumentMut;

fn current_id(db: &Database) -> Result<Option<String>, HeaderError> {
    match crate::settings::snapshot_current_provider(&crate::app_config::AppType::Codex)
        .map_err(|_| HeaderCode::Storage)?
    {
        Some(id) => Ok(Some(id)),
        None => db
            .get_current_provider("codex")
            .map_err(|_| HeaderCode::Storage.into()),
    }
}

fn registered(
    db: &Database,
    ledger: Option<&Ledger>,
    id: &str,
) -> Result<Option<Set>, HeaderError> {
    let Some(ledger) = ledger else {
        return Ok(None);
    };
    let context = HeaderContext::for_database(db);
    let owner = context.owner(db, id)?;
    let set = store::check_set(db, Some(ledger), id, &owner)?;
    if context.owner(db, id)? != owner {
        return Err(HeaderCode::Stale.into());
    }
    Ok(set)
}

fn row_evidence(
    ledger: &Ledger,
    id: &str,
    set: &Set,
    row: &Row,
    facts: &mut Facts,
) -> Result<(), HeaderError> {
    match store::source(row)? {
        HeaderSourceInput::Literal { value } => validate_value(&value)?,
        HeaderSourceInput::Env { variable } => {
            let value = std::env::var(variable)
                .map(Zeroizing::new)
                .map_err(|_| HeaderCode::EnvironmentMissing)?;
            validate_value(&value)?;
        }
        HeaderSourceInput::Credential { ref_id } => {
            let binding = ledger
                .binding(id, set, &row.id, &row.name.to_ascii_lowercase(), &ref_id)?
                .ok_or(HeaderCode::CredentialMissing)?;
            facts.tags.push(store::fingerprint(&[&binding]));
        }
    }
    Ok(())
}

fn managed(facts: &mut Facts, ledger: &Ledger, id: &str, set: &Set) -> Result<(), HeaderError> {
    facts.managed |= !set.rows.is_empty();
    if set.rows.len() > MAX_ROWS {
        return Err(HeaderCode::TooManyHeaders.into());
    }
    let mut seen = HashSet::new();
    let mut ids = HashSet::new();
    let mut auth = true;
    for row in &set.rows {
        let kind = match row.source.as_str() {
            "literal" if !row.sensitive => HeaderKind::Literal,
            "credential" => HeaderKind::Credential,
            "env" => HeaderKind::Env,
            _ => return Err(HeaderCode::Storage.into()),
        };
        let checked = if !valid_id(&row.id) {
            Err(HeaderCode::InvalidInput.into())
        } else if !ids.insert(&row.id) {
            Err(HeaderCode::DuplicateId.into())
        } else {
            admit_name(&row.name, &mut seen, &mut auth)
                .and_then(|_| row_evidence(ledger, id, set, row, facts))
        };
        facts.record(&row.name, kind, checked.err().map(|e| e.code));
    }
    let proof = recovery::proof(&set.definition, &set.rows)?;
    facts.tags.push(store::fingerprint(&[
        &set.owner,
        &set.origin,
        &set.version.to_string(),
        &proof,
    ]));
    Ok(())
}

pub(super) fn read_provider(
    facts: &mut Facts,
    db: &Database,
    ledger: Option<&Ledger>,
    app: BatchSetupTargetId,
    id: &str,
    provider: Option<&Provider>,
) -> Result<(), HeaderError> {
    if let Some(extra) = provider
        .and_then(|p| p.meta.as_ref())
        .and_then(|m| m.local_proxy_request_overrides.as_ref())
    {
        let mut names: Vec<_> = extra.headers.keys().collect();
        names.sort();
        for name in names {
            facts.external(name);
        }
    }
    if app != Codex {
        if let Some(provider) = provider {
            let config = &provider.settings_config;
            if app == BatchSetupTargetId::Opencode
                && (config.get("provider").is_some() || config.get("providers").is_some())
            {
                opencode_entries(facts, config, id)?;
            } else {
                native_headers(facts, config)?;
            }
        }
        if app == BatchSetupTargetId::Claude {
            if let Some(provider) = provider {
                let saved = ClaudeSettings::deserialize(&provider.settings_config)
                    .map_err(|_| HeaderCode::ExternalConflict)?;
                saved.observe(facts)?;
            }
            // Model overview selects the current DB provider. The single live
            // file belongs to that source, and every quick setup patches it.
            if facts.side == HeaderSide::Target
                || db
                    .get_current_provider(app.as_str())
                    .map_err(|_| HeaderCode::Storage)?
                    .as_deref()
                    == Some(id)
            {
                if let Some(bytes) =
                    crate::config::read_user_file(&crate::config::get_claude_settings_path())
                        .map_err(|_| HeaderCode::Storage)?
                {
                    let live: ClaudeSettings = serde_json::from_slice(&Zeroizing::new(bytes))
                        .map_err(|_| HeaderCode::ExternalConflict)?;
                    live.observe(facts)?;
                }
            }
        }
        if app == BatchSetupTargetId::Omp {
            let found = crate::omp_config::observe_header_names(id, |name| facts.external(name))
                .map_err(|_| HeaderCode::ExternalConflict)?;
            if !found && facts.side == HeaderSide::Source {
                return Err(HeaderCode::Stale.into());
            }
        }
        if app == BatchSetupTargetId::Opencode {
            let path = crate::opencode_config::try_get_opencode_config_path()
                .map_err(|_| HeaderCode::Storage)?;
            if let Some(bytes) = crate::config::read_user_file(&path)
                .map_err(|_| HeaderCode::Storage)?
                .map(Zeroizing::new)
                .filter(|v| !v.is_empty())
            {
                let text = std::str::from_utf8(&bytes).map_err(|_| HeaderCode::ExternalConflict)?;
                let doc = crate::jsonc_document::JsoncDocument::parse(text)
                    .map_err(|_| HeaderCode::ExternalConflict)?;
                for key in ["provider", "providers"] {
                    if doc
                        .root_key_count(key)
                        .map_err(|_| HeaderCode::ExternalConflict)?
                        > 1
                    {
                        return Err(HeaderCode::AmbiguousHeaders.into());
                    }
                }
                opencode_entries(facts, doc.value(), id)?;
            }
        }
        return Ok(());
    }
    if let Some(definition) = provider.and_then(|p| store::definition(p).ok()) {
        facts.tags.push(definition);
    }
    let set = registered(db, ledger, id)?;
    if let Some(set) = &set {
        if store::definition(provider.ok_or(HeaderCode::Stale)?)? != set.definition {
            return Err(HeaderCode::Stale.into());
        }
        managed(facts, ledger.ok_or(HeaderCode::Storage)?, id, set)?;
    }
    if let Some(provider) = provider {
        if let Some(value) = provider
            .settings_config
            .get("config")
            .filter(|v| !v.is_null())
        {
            let doc = codex::parse(value.as_str().ok_or(HeaderCode::ExternalConflict)?)?;
            if let Some(name) = selector(&doc)? {
                read_table(facts, &doc, name, set.as_ref(), false)?;
            }
        }
    }
    if facts.side == HeaderSide::Source && current_id(db)?.as_deref() == Some(id) {
        let live = codex::parse(&live_codex()?)?;
        if let Some(name) = selector(&live)? {
            read_table(facts, &live, name, set.as_ref(), true)?;
        }
    }
    Ok(())
}

// Deserialize only the header field. Other environment values may be
// credentials and must never be copied into the projection.
#[derive(Deserialize)]
struct ClaudeSettings {
    #[serde(default)]
    env: ClaudeHeaderEnv,
}

#[derive(Default, Deserialize)]
struct ClaudeHeaderEnv {
    #[serde(default, rename = "ANTHROPIC_CUSTOM_HEADERS")]
    headers: String,
}

impl ClaudeSettings {
    fn observe(self, facts: &mut Facts) -> Result<(), HeaderError> {
        let headers = Zeroizing::new(self.env.headers);
        for line in headers.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let (name, _) = line.split_once(':').ok_or(HeaderCode::ExternalConflict)?;
            facts.external(name.trim());
        }
        Ok(())
    }
}

fn opencode_entries(facts: &mut Facts, root: &Value, id: &str) -> Result<(), HeaderError> {
    for key in ["provider", "providers"] {
        if let Some(group) = root.get(key) {
            if let Some(entry) = group
                .as_object()
                .ok_or(HeaderCode::ExternalConflict)?
                .get(id)
            {
                native_headers(facts, entry)?;
            }
        }
    }
    Ok(())
}

fn native_headers(facts: &mut Facts, fragment: &Value) -> Result<(), HeaderError> {
    header_maps(facts, fragment)?;
    if let Some(models) = fragment.get("models").and_then(Value::as_object) {
        for model in models.values() {
            header_maps(facts, model)?;
            if let Some(variants) = model.get("variants").and_then(Value::as_array) {
                for variant in variants {
                    header_maps(facts, variant)?;
                }
            }
        }
    }
    Ok(())
}

fn header_maps(facts: &mut Facts, fragment: &Value) -> Result<(), HeaderError> {
    for path in ["/headers", "/options/headers", "/settings/headers"] {
        if let Some(map) = fragment.pointer(path) {
            for name in map.as_object().ok_or(HeaderCode::ExternalConflict)?.keys() {
                facts.external(name);
            }
        }
    }
    Ok(())
}

fn selector(doc: &DocumentMut) -> Result<Option<&str>, HeaderError> {
    doc.get("model_provider")
        .map(|v| v.as_str().ok_or(HeaderCode::ExternalConflict.into()))
        .transpose()
}

fn read_table(
    facts: &mut Facts,
    doc: &DocumentMut,
    name: &str,
    set: Option<&Set>,
    verify: bool,
) -> Result<(), HeaderError> {
    let table = doc
        .get("model_providers")
        .and_then(|v| v.get(name))
        .map(|v| v.as_table_like().ok_or(HeaderCode::ExternalConflict))
        .transpose()?;
    let mut values = table.map(codex::values).transpose()?.unwrap_or_default();
    if let Some(set) = set {
        for row in &set.rows {
            let actual = values.remove(&row.name.to_ascii_lowercase());
            let equal = actual.as_ref().is_some_and(|v| {
                v.env == (row.source == "env")
                    && (row.source == "credential" || v.value.as_str() == row.argument)
            });
            if !equal && (verify || actual.is_some()) {
                facts.fail(HeaderCode::ExternalConflict);
                facts.tags.push(store::fingerprint(&["conflict", &row.id]));
                let name = display_name(&row.name);
                for r in facts
                    .rows
                    .iter_mut()
                    .filter(|r| r.name == name && r.kind != HeaderKind::External)
                {
                    r.code.get_or_insert(HeaderCode::ExternalConflict);
                }
            }
        }
    }
    // codex::values already rejects duplicates, env bindings and non-marker
    // values. This built-in switch is local to Codex and is never distributed.
    if values
        .remove(crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER)
        .is_some()
    {
        facts
            .tags
            .push(store::fingerprint(&["image-extension", "present"]));
    }
    for external in values.into_values() {
        facts.external(&external.name);
    }
    Ok(())
}

pub(super) fn inspect_target(
    facts: &mut Facts,
    db: &Database,
    ledger: Option<&Ledger>,
    id: &str,
    text: &str,
    endpoint: &str,
) -> Result<(), HeaderError> {
    let doc = codex::parse(text)?;
    let active = selector(&doc)?;
    // The ordinary batch writer patches "custom" even when another table is
    // selected. Either an active or a dormant header there must be accounted for.
    let set = registered(db, ledger, id)?;
    if set.as_ref().is_some_and(|s| !s.rows.is_empty()) {
        let live = codex::endpoint(text).map_err(|_| HeaderCode::ExternalConflict)?;
        if live.0 != "custom" || live.1 != endpoint {
            facts.fail(HeaderCode::ExternalConflict);
        }
    }
    read_table(facts, &doc, "custom", set.as_ref(), true)?;
    if let Some(other) = active.filter(|name| *name != "custom") {
        read_table(facts, &doc, other, None, false)?;
    }
    if let Some(other) = current_id(db)?.filter(|other| other != id) {
        if let Some(other_set) = registered(db, ledger, &other)? {
            if !other_set.rows.is_empty() {
                managed(
                    facts,
                    ledger.ok_or(HeaderCode::Storage)?,
                    &other,
                    &other_set,
                )?;
                facts.fail(HeaderCode::ExternalConflict);
            }
        }
    }
    Ok(())
}
