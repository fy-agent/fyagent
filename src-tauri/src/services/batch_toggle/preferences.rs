//! A saved preference is never an activation bit. Only a separate, explicit
//! assignment may project files after the application has been installed.
use super::{BatchToggleOperation as Cell, Observation};
use crate::{
    config,
    database::Database,
    error::AppError,
    services::{
        change_snapshot::{business_database_identity, SnapshotDomain, SnapshotDraft},
        database_restore,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
type Image = BTreeMap<String, Option<String>>;

pub(crate) fn selected(
    values: &BTreeMap<String, String>,
    skill: bool,
    id: &str,
    target: &str,
) -> bool {
    !values.is_empty()
        && values
            .get(&Database::assignment_preference_key(skill, id, target))
            .is_some_and(|v| v.starts_with("1:"))
}

pub(super) fn observe(
    db: &Database,
    skill: bool,
    cells: &[Cell],
    view: &mut Observation,
) -> Result<(), AppError> {
    let values = db.assignment_preferences()?;
    for (i, c) in cells.iter().enumerate() {
        let k = Database::assignment_preference_key(skill, &c.id, &c.target);
        view.changes[i] = selected(&values, skill, &c.id, &c.target) != c.enabled;
        view.preferences.insert(k.clone(), values.get(&k).cloned());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    kind: String,
    database_path: String,
    incarnation: Option<String>,
    before: Image,
    after: Image,
}
fn conflict() -> AppError {
    AppError::Conflict(config::display_user_path(
        &config::get_app_config_dir().join("fyagent.db"),
    ))
}

pub(super) fn save(
    db: &Database,
    skill: bool,
    cells: &[Cell],
    view: &Observation,
    nonce: &str,
) -> Result<Option<String>, AppError> {
    let mut before = Image::new();
    let mut after = Image::new();
    let mut targets = BTreeSet::new();
    for (cell, changed) in cells.iter().zip(&view.changes) {
        if !changed {
            continue;
        }
        let k = Database::assignment_preference_key(skill, &cell.id, &cell.target);
        before.insert(
            k.clone(),
            view.preferences.get(&k).ok_or_else(conflict)?.clone(),
        );
        after.insert(k, Some(format!("{}:{nonce}", u8::from(cell.enabled))));
        targets.insert(cell.target.clone());
    }
    if before.is_empty() {
        return Ok(None);
    }
    let change = Change {
        kind: "assignmentPreference".into(),
        database_path: business_database_identity(db)?,
        incarnation: db.get_setting(Database::ROUTE_INCARNATION)?,
        before,
        after,
    };
    let (action, name) = if skill {
        ("skill_batch_assign", "Skill")
    } else {
        ("mcp_batch_assign", "MCP")
    };
    let mut draft = SnapshotDraft::capture(
        action,
        &format!("更新 {name} 预配置（{} 项）", change.after.len()),
        targets.into_iter().collect(),
        vec![],
    )?;
    draft.add_affected_paths(&[config::get_app_config_dir().join("fyagent.db")]);
    let document = serde_json::to_value(&change).map_err(|_| conflict())?;
    draft.stage_recovery(&document)?;
    db.swap_assignment_preferences(&change.before, &change.after)?;
    match draft.publish_assignment(document, &[], Some((nonce, &view.changes))) {
        Ok(summary) => Ok(summary.filter(|s| s.can_undo).map(|s| s.snapshot_id)),
        Err(error) => {
            if let Err(e) = db.swap_assignment_preferences(&change.after, &change.before) {
                draft.preserve_staged();
                return Err(e);
            }
            Err(error)
        }
    }
}

pub(crate) struct Domain<'a>(pub(crate) &'a Database);
impl Domain<'_> {
    fn decode(&self, record: &Value) -> Result<Change, AppError> {
        let change: Change = serde_json::from_value(record.clone()).map_err(|_| conflict())?;
        if change.kind != "assignmentPreference"
            || change.database_path != business_database_identity(self.0)?
            || change.incarnation != self.0.get_setting(Database::ROUTE_INCARNATION)?
            || change.before.keys().ne(change.after.keys())
        {
            return Err(conflict());
        }
        Ok(change)
    }
}
impl SnapshotDomain for Domain<'_> {
    fn lock_for_undo(&self, record: &Value) -> Result<Box<dyn std::any::Any>, AppError> {
        let guard = database_restore::restore_mutex()
            .try_lock()
            .map_err(|_| conflict())?;
        let change = self.decode(record)?;
        crate::services::change_snapshot::config_write::check_preference_undo(
            &change.database_path,
            change.before.keys(),
        )?;
        Ok(Box::new(guard))
    }
    fn preflight(&self, record: &Value, _: &[String]) -> Result<Value, AppError> {
        let change = self.decode(record)?;
        let values = self.0.assignment_preferences()?;
        let matches = |expected: &Image| expected.iter().all(|(k, v)| values.get(k) == v.as_ref());
        if matches(&change.after) {
            Ok(Value::Bool(true))
        } else if matches(&change.before) {
            Ok(Value::Bool(false))
        } else {
            Err(conflict())
        }
    }
    fn restore(&self, record: &Value, current: &Value) -> Result<(), AppError> {
        let change = self.decode(record)?;
        if current == &Value::Bool(true) {
            self.0
                .swap_assignment_preferences(&change.after, &change.before)?;
        }
        Ok(())
    }
    fn compensate(&self, record: &Value, current: &Value) -> Result<(), AppError> {
        let change = self.decode(record)?;
        if current == &Value::Bool(true) {
            self.0
                .swap_assignment_preferences(&change.before, &change.after)?;
        }
        Ok(())
    }
}
