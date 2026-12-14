//! This image lives only in the sealed provider snapshot. The ledger carries
//! public literals and references, never a resolved secret or a vault key.
use super::{
    store::{self, Store},
    HeaderContext,
};
use crate::{database::dao::provider_headers::Set, error::AppError, store::AppState};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct HeaderChange {
    provider: String,
    preview_id: String,
    target: String,
    before: Option<Set>,
    // A staged snapshot without a verified postimage must not restore files.
    after: Option<Set>,
}

pub(crate) use crate::database::dao::provider_headers::Direction;

// Compare parsed header tables and their destinations. A comment or
// unrelated model edit must not prevent an ordinary file undo.
#[derive(PartialEq, Eq)]
struct Section {
    active: bool,
    base_url: Option<String>,
    headers: std::collections::BTreeMap<String, super::codex::Managed>,
}

fn sections(bytes: Option<&[u8]>) -> Option<std::collections::BTreeMap<String, Section>> {
    let mut sections = std::collections::BTreeMap::new();
    let Some(bytes) = bytes else {
        return Some(sections);
    };
    let file = super::codex::parse(std::str::from_utf8(bytes).ok()?).ok()?;
    let selected = file.get("model_provider").and_then(|v| v.as_str());
    let Some(providers) = file.get("model_providers") else {
        return Some(sections);
    };
    for (name, item) in providers.as_table_like()?.iter() {
        let table = item.as_table_like()?;
        let headers = super::codex::values(table).ok()?;
        if headers.is_empty() {
            continue;
        }
        let base_url = match table.get("base_url") {
            Some(value) => Some(value.as_str()?.to_owned()),
            None => None,
        };
        sections.insert(
            name.to_owned(),
            Section {
                active: selected == Some(name),
                base_url,
                headers,
            },
        );
    }
    Some(sections)
}

pub(crate) fn requires_binding(before: Option<&[u8]>, current: Option<&[u8]>) -> bool {
    let (Some(previous), Some(active)) = (sections(before), sections(current)) else {
        return true;
    };
    if previous != active {
        return true;
    }
    match Store::open(false) {
        Ok(None) => false,
        Ok(Some(store)) => store.ledger.has_active_headers().unwrap_or(true),
        Err(_) => true,
    }
}

fn target() -> Result<String, AppError> {
    let path = crate::codex_config::get_codex_config_path();
    let parent = crate::config::resolved_parent(path.parent().ok_or_else(conflict)?)
        .map_err(|_| conflict())?;
    Ok(store::fingerprint(&[
        parent.to_str().ok_or_else(conflict)?,
        "config.toml",
    ]))
}

pub(crate) fn ledger_path() -> std::path::PathBuf {
    store::root().join("headers.sqlite3")
}
fn display_path() -> String {
    crate::config::display_user_path(&ledger_path())
}

fn conflict() -> AppError {
    AppError::Conflict(display_path())
}

fn observed(provider: &str) -> Result<Option<Set>, AppError> {
    let Some(store) = Store::open(false).map_err(|_| conflict())? else {
        return Ok(None);
    };
    if store.ledger.unsettled(provider).map_err(|_| conflict())? {
        return Err(conflict());
    }
    store.ledger.get(provider).map_err(|_| conflict())
}

impl HeaderChange {
    pub(crate) fn start(provider: &str, preview: &super::HeaderPreview) -> Result<Self, AppError> {
        let before = observed(provider)?;
        if before.as_ref().map_or(0, |set| set.version) != preview.expected_version {
            return Err(conflict());
        }
        Ok(Self {
            provider: provider.to_owned(),
            preview_id: preview.preview_id.clone(),
            target: target()?,
            before,
            after: None,
        })
    }

    pub(crate) fn finish(&mut self) -> Result<(), AppError> {
        if self.target != target()? {
            return Err(conflict());
        }
        let after = observed(&self.provider)?.ok_or_else(conflict)?;
        if self
            .before
            .as_ref()
            .map_or(0, |set| set.version)
            .checked_add(1)
            != Some(after.version)
            || self
                .before
                .as_ref()
                .is_some_and(|set| set.owner != after.owner)
        {
            return Err(conflict());
        }
        self.after = Some(after);
        Ok(())
    }

    pub(crate) fn check_undo(&self, state: &AppState) -> Result<(), AppError> {
        let after = self.after.as_ref().ok_or_else(conflict)?;
        if self.target != target()? {
            return Err(conflict());
        }
        // Restoring a credential or environment binding needs a fresh approval
        // through the provider editor. Generic history confirmation cannot grant it.
        if let Some(before) = &self.before {
            if before.owner != after.owner
                || before.version.checked_add(1) != Some(after.version)
                || before.rows.iter().any(|r| {
                    r.source != "literal"
                        || r.sensitive
                        || !super::public_literal(&r.name.to_ascii_lowercase(), &r.argument)
                })
            {
                return Err(conflict());
            }
        }
        let owner = HeaderContext::for_database(&state.db)
            .owner(&state.db, &self.provider)
            .map_err(|_| conflict())?;
        let store = Store::open(false)
            .map_err(|_| conflict())?
            .ok_or_else(conflict)?;
        let current = store::check_set(&state.db, Some(&store.ledger), &self.provider, &owner)
            .map_err(|_| conflict())?;
        if current.as_ref() != Some(after) {
            return Err(conflict());
        }
        Ok(())
    }

    pub(crate) fn unchanged(&self) -> Result<bool, AppError> {
        Ok(self.after.is_some() && observed(&self.provider)? == self.after)
    }

    pub(crate) fn apply(&self, state: &AppState, direction: Direction) -> Result<(), AppError> {
        let after = self.after.as_ref().ok_or_else(conflict)?;
        if matches!(direction, Direction::Undo) && self.target != target()? {
            return Err(conflict());
        }
        let mut restored = self.before.clone();
        if let Some(set) = &mut restored {
            set.version = after.version.checked_add(1).ok_or_else(conflict)?;
        }
        let (expected, replacement) = match direction {
            Direction::Undo => (Some(after), restored.as_ref()),
            Direction::AbortSave => (Some(after), self.before.as_ref()),
            Direction::AbortUndo => (restored.as_ref(), Some(after)),
        };
        let mut store = Store::open_existing_write()
            .map_err(|_| conflict())?
            .ok_or_else(conflict)?;
        store
            .ledger
            .swap_snapshot(
                &self.provider,
                expected,
                replacement,
                &self.preview_id,
                direction,
            )
            .map_err(|_| conflict())?;
        if matches!(direction, Direction::AbortSave) {
            let context = HeaderContext::for_database(&state.db);
            if context.owner(&state.db, &self.provider).as_deref() == Ok(after.owner.as_str()) {
                // An offline vault can be retried by the existing orphan collector.
                let _ = context
                    .credentials(&state.db)
                    .cleanup(&store.ledger, &after.owner);
            }
        }
        Ok(())
    }
}
