use super::*;
use crate::codex_config::{
    CODEX_IMAGE_EXTENSION_HEADER as IMAGE, CODEX_IMAGE_EXTENSION_VALUE as MARKER,
};
use std::collections::BTreeMap;
use toml_edit::{DocumentMut, Item, TableLike};

const DIRECT: &str = "http_headers";
const ENV: &str = "env_http_headers";

#[derive(PartialEq, Eq)]
pub(super) struct Managed {
    pub(super) name: String,
    pub(super) env: bool,
    pub(super) value: Zeroizing<String>,
}
impl Managed {
    fn table(&self) -> &'static str {
        if self.env {
            ENV
        } else {
            DIRECT
        }
    }
}

#[derive(Default, Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Changes {
    pub(crate) added: Vec<String>,
    pub(crate) changed: Vec<String>,
    pub(crate) removed: Vec<String>,
    pub(crate) preserved: Vec<String>,
}

pub(super) fn parse(raw: &str) -> Result<DocumentMut, HeaderError> {
    raw.parse::<DocumentMut>()
        .map_err(|_| HeaderCode::ExternalConflict.into())
}

pub(super) fn selected_provider(
    doc: &DocumentMut,
) -> Result<(&str, &dyn TableLike, &str), HeaderError> {
    let id = doc
        .get("model_provider")
        .and_then(Item::as_str)
        .ok_or(HeaderCode::InvalidInput)?;
    let table = doc
        .get("model_providers")
        .and_then(|p| p.get(id))
        .and_then(Item::as_table_like)
        .ok_or(HeaderCode::InvalidOrigin)?;
    let url = table
        .get("base_url")
        .and_then(Item::as_str)
        .ok_or(HeaderCode::InvalidOrigin)?;
    Ok((id, table, url))
}

pub(super) fn endpoint(text: &str) -> Result<(String, String), HeaderError> {
    let doc = parse(text)?;
    let (id, _, url) = selected_provider(&doc)?;
    origin(url)?;
    Ok((id.to_owned(), url.to_owned()))
}

pub(super) fn values(provider: &dyn TableLike) -> Result<BTreeMap<String, Managed>, HeaderError> {
    let mut live = BTreeMap::new();
    for kind in [DIRECT, ENV] {
        let Some(table) = provider.get(kind) else {
            continue;
        };
        let table = table.as_table_like().ok_or(HeaderCode::ExternalConflict)?;
        for (name, item) in table.iter() {
            let raw = item.as_str().ok_or(HeaderCode::ExternalConflict)?;
            let normalized = name.to_ascii_lowercase();
            let entry = Managed {
                name: name.to_owned(),
                env: kind == ENV,
                value: Zeroizing::new(raw.to_owned()),
            };
            if normalized == IMAGE && (entry.env || raw != MARKER) {
                return Err(HeaderCode::ExtensionConflict.into());
            }
            if live.insert(normalized, entry).is_some() {
                return Err(HeaderCode::ExternalConflict.into());
            }
        }
    }
    Ok(live)
}

pub(super) fn projected(
    live: &str,
    patched: &str,
    old: &[Managed],
    desired: &ResolvedHeaders,
) -> Result<(Zeroizing<String>, Changes), HeaderError> {
    let (id, base) = endpoint(patched)?;
    require_origin(&desired.origin, &base)?;
    let mut document = parse(patched)?;
    let target = document
        .get_mut("model_providers")
        .and_then(|m| m.get_mut(&id))
        .and_then(Item::as_table_like_mut)
        .ok_or(HeaderCode::ExternalConflict)?;
    let baseline = parse(live)?;
    let source = baseline
        .get("model_providers")
        .and_then(|m| m.get(&id))
        .and_then(Item::as_table_like);
    let mut external = source.map(values).transpose()?.unwrap_or_default();
    let mut changes = Changes::default();
    let mut previous = HashSet::new();
    for owned in old {
        let lower = owned.name.to_ascii_lowercase();
        let existing = external
            .remove(&lower)
            .ok_or(HeaderCode::ExternalConflict)?;
        if existing.env != owned.env || existing.value != owned.value {
            return Err(HeaderCode::ExternalConflict.into());
        }
        let table = target
            .get_mut(existing.table())
            .and_then(Item::as_table_like_mut)
            .ok_or(HeaderCode::ExternalConflict)?;
        if table.get(&existing.name).and_then(Item::as_str) != Some(existing.value.as_str()) {
            return Err(HeaderCode::ExternalConflict.into());
        }
        table.remove(&existing.name);
        if !desired.rows.iter().any(|r| r.name.as_str() == lower) {
            changes.removed.push(existing.name.clone());
        }
        previous.insert(lower);
    }

    let origin_change = source
        .and_then(|p| p.get("base_url"))
        .and_then(Item::as_str)
        .is_some_and(|previous| require_origin(previous, &base).is_err());
    for (key, item) in &external {
        if key == IMAGE {
            continue;
        }
        if origin_change
            || matches!(
                key.as_str(),
                "authorization" | "x-api-key" | "x-goog-api-key" | "api-key"
            )
        {
            return Err(HeaderCode::ExternalConflict.into());
        }
        if target
            .get(item.table())
            .and_then(|table| table.get(&item.name))
            .and_then(Item::as_str)
            != Some(item.value.as_str())
        {
            return Err(HeaderCode::ExternalConflict.into());
        }
        changes.preserved.push(item.name.clone());
    }
    for desired in &desired.rows {
        let name = desired.name.as_str();
        let failure = |code| HeaderError::from(code).row(&desired.id);
        if name == IMAGE {
            if desired.variable.is_some() || desired.value.as_str() != MARKER {
                return Err(failure(HeaderCode::ExtensionConflict));
            }
            if let Some(item) = values(target)?.get(name) {
                changes.preserved.push(item.name.clone());
                continue;
            }
        } else if external.contains_key(name) {
            return Err(failure(HeaderCode::ExternalConflict));
        }
        let (table_name, raw) = match &desired.variable {
            Some(variable) => (ENV, variable.as_str()),
            None => (DIRECT, desired.value.as_str()),
        };
        if target.get(table_name).is_none() {
            target.insert(table_name, toml_edit::value(toml_edit::InlineTable::new()));
        }
        let table = target
            .get_mut(table_name)
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| failure(HeaderCode::ExternalConflict))?;
        if table.contains_key(&desired.original_name) {
            return Err(failure(HeaderCode::ExternalConflict));
        }
        table.insert(&desired.original_name, toml_edit::value(raw));
        if previous.contains(name) {
            changes.changed.push(desired.original_name.clone());
        } else {
            changes.added.push(desired.original_name.clone());
        }
    }
    // Wait until replacements are inserted so retained tables keep their
    // original inline/section form, comments and position.
    for kind in [DIRECT, ENV] {
        if old.iter().any(|row| row.table() == kind)
            && target
                .get(kind)
                .and_then(Item::as_table_like)
                .is_some_and(|table| table.is_empty())
        {
            target.remove(kind);
        }
    }
    Ok((Zeroizing::new(document.to_string()), changes))
}

pub(super) fn verify<'a>(
    config: &str,
    desired: &ResolvedHeaders,
    previous: impl Iterator<Item = &'a str>,
) -> Result<(), HeaderError> {
    let (id, base) = endpoint(config)?;
    require_origin(&desired.origin, &base)?;
    let doc = parse(config)?;
    let actual = values(
        doc.get("model_providers")
            .and_then(|m| m.get(&id))
            .and_then(Item::as_table_like)
            .ok_or(HeaderCode::Unknown)?,
    )?;
    for old in previous {
        if !desired
            .rows
            .iter()
            .any(|row| row.name.as_str().eq_ignore_ascii_case(old))
            && actual.contains_key(&old.to_ascii_lowercase())
        {
            return Err(HeaderCode::Unknown.into());
        }
    }
    for row in &desired.rows {
        let item = actual.get(row.name.as_str()).ok_or(HeaderCode::Unknown)?;
        let expected = row.variable.as_deref().unwrap_or(&row.value);
        if item.env != row.variable.is_some() || item.value.as_str() != expected {
            return Err(HeaderCode::Unknown.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rules() -> ResolvedHeaders {
        let draft:HeaderDraft=serde_json::from_value(json!({
            "target":"codex","providerId":"fixture","expectedVersion":0,
            "rules":[
                {"id":"team","name":"X-Team-Id","source":{"kind":"literal","value":"team-a"}},
                {"id":"gate","name":"X-Gateway-Auth","source":{"kind":"credential","refId":"hc_synthetic"}},
                {"id":"env","name":"X-Custom","source":{"kind":"env","variable":"FIXTURE_HEADER"}},
                {"id":"image","name":IMAGE,"source":{"kind":"literal","value":MARKER}},
            ]
        })).unwrap();
        draft
            .resolve_using(
                "https://gateway.invalid/v1",
                None,
                true,
                &mut |_, _, _| Ok(Zeroizing::new("synthetic-value".to_owned())),
                |_| Some(Zeroizing::new("synthetic-env".to_owned())),
            )
            .unwrap()
    }
    const LIVE: &str = r#"model_provider = "main"
[model_providers.main]
base_url = "https://gateway.invalid/v1"
http_headers = { "Old" = "remove", "x-openai-actor-authorization" = "local-image-extension", "X-External" = "untouched" } # hand written
[model_providers.main.env_http_headers]
Other = "OTHER_VAR"
[unrelated]
opaque = true
"#;
    #[test]
    fn removing_last_owned_keys_prunes_inline_and_section_tables() {
        let live = r#"model_provider = "main"
[model_providers.main]
base_url = "https://gateway.invalid/v1"
http_headers = { X-Old = "old" }
[model_providers.main.env_http_headers]
X-Env = "OLD_VAR"
[model_providers.other.http_headers]
X-Other = "keep"
"#;
        let old = [
            Managed {
                name: "X-Old".into(),
                env: false,
                value: Zeroizing::new("old".into()),
            },
            Managed {
                name: "X-Env".into(),
                env: true,
                value: Zeroizing::new("OLD_VAR".into()),
            },
        ];
        let desired = ResolvedHeaders {
            origin: "https://gateway.invalid".into(),
            rows: vec![],
        };
        let (text, changes) = projected(live, live, &old, &desired).unwrap();
        assert_eq!(changes.removed, ["X-Old", "X-Env"]);
        let doc = parse(&text).unwrap();
        let main = &doc["model_providers"]["main"];
        assert!(main.get(DIRECT).is_none() && main.get(ENV).is_none());
        assert_eq!(
            doc["model_providers"]["other"][DIRECT]["X-Other"].as_str(),
            Some("keep")
        );
    }

    #[test]
    fn three_way_merge_preserves_unknown_and_legacy_keys() {
        let old = [Managed {
            name: "old".into(),
            env: false,
            value: Zeroizing::new("remove".to_owned()),
        }];
        let rows = rules();
        let (text, changes) = projected(LIVE, LIVE, &old, &rows).unwrap();
        verify(&text, &rows, std::iter::empty()).unwrap();
        assert!(
            !text.contains("hc_synthetic")
                && !text.contains("synthetic-env")
                && !text.contains("remove")
        );
        assert!(
            text.contains("# hand written")
                && text.contains("untouched")
                && text.contains("OTHER_VAR")
                && text.contains("opaque = true")
        );
        assert_eq!(text.matches(IMAGE).count(), 1);
        assert_eq!(changes.removed, vec!["Old"]);
        assert_eq!(
            changes.added,
            vec!["X-Team-Id", "X-Gateway-Auth", "X-Custom"]
        );
        for conflict in [
            LIVE.replace("X-External", "X-teAm-id"),
            LIVE.replace("remove", "external"),
            LIVE.replace(MARKER, "conflict"),
        ] {
            assert!(projected(&conflict, &conflict, &old, &rows).is_err());
        }
    }
}
