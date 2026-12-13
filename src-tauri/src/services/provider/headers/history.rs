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
    before: Option<Set>,
    // A staged snapshot without a verified postimage must not restore files.
    after: Option<Set>,
}

#[derive(Clone, Copy)]
pub(crate) enum Direction {
    Undo,
    AbortSave,
    AbortUndo,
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
    pub(crate) fn start(provider: &str, version: u64) -> Result<Self, AppError> {
        let before = observed(provider)?;
        if before.as_ref().map_or(0, |set| set.version) != version {
            return Err(conflict());
        }
        Ok(Self {
            provider: provider.to_owned(),
            before,
            after: None,
        })
    }

    pub(crate) fn finish(&mut self) -> Result<(), AppError> {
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

    pub(crate) fn apply(&self, direction: Direction) -> Result<(), AppError> {
        let after = self.after.as_ref().ok_or_else(conflict)?;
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
                !matches!(direction, Direction::Undo),
            )
            .map_err(|_| conflict())
    }
}
