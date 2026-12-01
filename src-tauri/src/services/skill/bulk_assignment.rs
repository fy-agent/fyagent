//! Batch assignment and guarded reversal for managed and first-adopted Skills.
use super::{assignment, assignment_tree::Tree, skill_state_write_guard, SkillService};
use crate::{
    app_config::{InstalledSkill, SkillApps, SkillTargetId},
    database::Database,
    error::AppError,
    services::change_snapshot::{transaction_lock, SnapshotDomain, SnapshotDraft},
};
use anyhow::{anyhow, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc};

#[derive(Clone, Serialize, Deserialize)]
struct Resource {
    directory: String,
    target: Option<SkillTargetId>,
    bound: PathBuf,
}

impl Resource {
    fn resolve(directory: &str, target: Option<SkillTargetId>) -> Result<PathBuf> {
        let name = SkillService::require_valid_directory(directory)?;
        let root = match target {
            Some(target) => {
                SkillService::get_distinct_app_skills_dir(&SkillService::get_ssot_dir()?, &target)?
            }
            None => SkillService::get_ssot_dir()?,
        };
        Ok(root.join(name))
    }
    fn source(&self) -> Result<PathBuf> {
        Self::resolve(&self.directory, None)
    }
    fn path(&self) -> Result<&std::path::Path> {
        ensure!(
            Self::resolve(&self.directory, self.target)? == self.bound,
            "Skill 存储位置已变更"
        );
        Ok(&self.bound)
    }
    fn capture(&self) -> Result<Tree> {
        Tree::capture(self.path()?, &self.source()?)
    }
    fn restore(&self, desired: &Tree, expected: &Tree) -> Result<()> {
        let path = self.path()?;
        if desired != expected && self.target.is_some_and(|target| target.requires_copy()) {
            SkillService::ensure_vendor_target_parent(&crate::config::get_home_dir(), path)?;
        }
        desired.replace(path, &self.source()?, expected)
    }
}

#[derive(Serialize, Deserialize)]
struct Row {
    id: String,
    // Existing assignments own one bit. First adoption owns the new row.
    adopted: bool,
    directory: String,
    #[serde(skip)]
    input: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Selection {
    target: SkillTargetId,
    rows: Vec<Row>,
    paths: Vec<Resource>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    flags: Vec<Value>,
    trees: Vec<Tree>,
}

#[derive(Serialize, Deserialize)]
struct Domain {
    selection: Selection,
    before: State,
    after_flags: Vec<Value>,
    after_trees: Vec<String>,
}

fn database_path() -> PathBuf {
    crate::config::get_app_config_dir().join("fyagent.db")
}

fn err(e: anyhow::Error) -> AppError {
    e.downcast::<AppError>()
        .unwrap_or_else(|error| AppError::Message(error.to_string()))
}

impl Selection {
    fn push_path(&mut self, directory: &str, target: Option<SkillTargetId>) -> Result<()> {
        let bound = Resource::resolve(directory, target)?;
        if !self.paths.iter().any(|item| item.bound == bound) {
            self.paths.push(Resource {
                directory: directory.into(),
                target,
                bound,
            });
        }
        Ok(())
    }

    fn prepare(
        db: &Arc<Database>,
        ids: &[String],
        target: SkillTargetId,
        enabled: bool,
    ) -> Result<Self> {
        let mut selection = Self {
            target,
            rows: Vec::new(),
            paths: Vec::new(),
        };
        let mut seen = BTreeSet::new();
        let mut unmanaged = None;
        for id in ids {
            if !seen.insert(id) {
                continue;
            }
            let (directory, adopted, input) = if let Some(row) = db.get_installed_skill(id)? {
                if row.apps.is_enabled_for_target(&target) == enabled {
                    continue;
                }
                {
                    let source = Resource::resolve(&row.directory, None)?;
                    (row.directory, false, source)
                }
            } else {
                if unmanaged.is_none() {
                    unmanaged = Some(SkillService::scan_unmanaged_unlocked(db)?);
                }
                let item = unmanaged
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .find(|item| SkillService::observed_skill_id(&item.directory) == *id)
                    .ok_or_else(|| anyhow!("Skill 不存在：{id}"))?;
                let apps = SkillApps::from_labels(&item.found_in);
                if apps.is_enabled_for_target(&target) == enabled {
                    continue;
                }
                ensure!(enabled, "无法停用未受管的 Skill");
                let source = Resource::resolve(&item.directory, None)?;
                SkillService::require_writable_skill_path(&source)?;
                if !source.exists() {
                    selection.push_path(&item.directory, None)?;
                }
                for discovered in apps.enabled_targets() {
                    // An existing source is read-only during adoption and may share the SSOT root.
                    let path =
                        SkillService::get_target_skills_dir(&discovered)?.join(&item.directory);
                    if !path.exists() {
                        selection.push_path(&item.directory, Some(discovered))?;
                    }
                }
                (
                    item.directory.clone(),
                    true,
                    if source.exists() {
                        source
                    } else {
                        PathBuf::from(&item.path)
                    },
                )
            };
            SkillService::require_writable_skill_target(&directory, &target)?;
            selection.push_path(&directory, Some(target))?;
            selection.rows.push(Row {
                id: id.clone(),
                adopted,
                directory,
                input,
            });
        }
        Ok(selection)
    }

    fn flag(&self, db: &Database, row: &Row) -> Result<Value> {
        let value = db.get_installed_skill(&row.id)?;
        if row.adopted {
            Ok(serde_json::to_value(value)?)
        } else {
            Ok(value.map_or(Value::Null, |skill| {
                json!(skill.apps.is_enabled_for_target(&self.target))
            }))
        }
    }
    fn read(&self, db: &Database) -> Result<State> {
        let mut size = 0usize;
        let mut trees = Vec::new();
        for resource in &self.paths {
            let tree = resource.capture().map_err(|_| {
                AppError::Conflict(crate::config::display_user_path(&resource.bound))
            })?;
            size = size.saturating_add(tree.stored_size());
            ensure!(size <= 64 * 1024 * 1024, "Skill 批量快照超过 64 MiB");
            trees.push(tree);
        }
        Ok(State {
            flags: self
                .rows
                .iter()
                .map(|row| self.flag(db, row))
                .collect::<Result<_>>()?,
            trees,
        })
    }

    fn set_flag(&self, db: &Database, row: &Row, expected: &Value, to: &Value) -> Result<()> {
        ensure!(
            self.flag(db, row)? == *expected,
            "Skill {} 状态已变更",
            row.id
        );
        if expected == to {
            return Ok(());
        }
        if row.adopted {
            if to.is_null() {
                ensure!(db.delete_skill(&row.id)?, "Skill 已被移除");
            } else {
                let skill: InstalledSkill = serde_json::from_value(to.clone())?;
                ensure!(skill.id == row.id, "Skill 快照记录不匹配");
                db.save_skill(&skill)?;
            }
        } else {
            let old = expected
                .as_bool()
                .ok_or_else(|| anyhow!("Skill 分配记录无效"))?;
            let new = to.as_bool().ok_or_else(|| anyhow!("Skill 分配记录无效"))?;
            db.change_skill_assignment_flag(&row.id, self.target, old, new)?;
        }
        Ok(())
    }

    // All paths are checked before the first write and checked again at replacement.
    fn replace(&self, db: &Database, from: &State, to: &State) -> Result<()> {
        ensure!(
            self.paths.len() == from.trees.len()
                && self.paths.len() == to.trees.len()
                && self.rows.len() == from.flags.len()
                && self.rows.len() == to.flags.len(),
            "Skill 快照损坏"
        );
        let current = self.read(db)?;
        ensure!(
            current.flags == from.flags && current.trees == from.trees,
            "Skill 分配状态已变更"
        );
        let mut paths = 0;
        let mut rows = 0;
        let outcome = (|| -> Result<()> {
            for (i, res) in self.paths.iter().enumerate() {
                res.restore(&to.trees[i], &from.trees[i])?;
                paths += 1;
            }
            for (i, row) in self.rows.iter().enumerate() {
                self.set_flag(db, row, &from.flags[i], &to.flags[i])?;
                rows += 1;
            }
            ensure!(self.read(db)? == *to, "Skill 撤销后回读不一致");
            Ok(())
        })();
        if let Err(error) = outcome {
            let mut failures = Vec::new();
            for i in (0..rows).rev() {
                if let Err(e) = self.set_flag(db, &self.rows[i], &to.flags[i], &from.flags[i]) {
                    failures.push(e.to_string());
                }
            }
            for i in (0..paths).rev() {
                let res = &self.paths[i];
                if let Err(e) = res.restore(&from.trees[i], &to.trees[i]) {
                    failures.push(e.to_string());
                }
            }
            ensure!(
                failures.is_empty(),
                "{error}；恢复未完成：{}",
                failures.join("、")
            );
            return Err(error);
        }
        Ok(())
    }
}

pub(crate) fn apply(
    db: &Arc<Database>,
    ids: &[String],
    target: SkillTargetId,
    enabled: bool,
) -> Result<Option<String>> {
    ensure!(ids.len() <= 512, "单次最多分配 512 项");
    let _tx = transaction_lock()?;
    let _guard = skill_state_write_guard();
    let selection = Selection::prepare(db, ids, target, enabled)?;
    if selection.rows.is_empty() {
        return Ok(None);
    }
    let before = selection.read(db)?;
    // Use the source's bytes to identify our copy even when an external writer
    // changes the destination before the failed batch can compensate it.
    let mut inputs = std::collections::HashMap::new();
    for row in &selection.rows {
        if enabled {
            let source = row.input.canonicalize()?;
            let digest = Tree::capture(&source, &source)?
                .content_digest()?
                .ok_or_else(|| anyhow!("Skill 源已变更"))?;
            inputs.insert(row.directory.clone(), digest);
        }
    }
    let mut draft = SnapshotDraft::capture(
        "skills_batch_assign",
        &format!(
            "{} {} 个 Skill",
            if enabled {
                "批量分配"
            } else {
                "取消分配"
            },
            selection.rows.len()
        ),
        vec![target.as_str().into()],
        vec![],
    )?;
    draft.add_affected_paths(&[database_path()]);
    draft.stage_domain(&json!({"kind":"skillAssignment","selection":selection,"before":before}))?;
    let mut attempted = BTreeSet::new();
    let owned = |resource: &Resource, tree: &Tree| -> Result<bool> {
        if !enabled {
            return Ok(matches!(tree, Tree::Missing));
        }
        Ok(match tree {
            Tree::Missing => false,
            Tree::ProjectionLink => resource.target.is_some_and(|app| !app.requires_copy()),
            Tree::Directory(_) => {
                tree.content_digest()?.as_ref() == inputs.get(&resource.directory)
            }
        })
    };
    let result = (|| -> Result<_> {
        for (index, row) in selection.rows.iter().enumerate() {
            ensure!(
                selection.flag(db, row)? == before.flags[index],
                "Skill 分配状态已变更"
            );
            for (i, path) in selection
                .paths
                .iter()
                .enumerate()
                .filter(|(_, p)| p.directory == row.directory)
            {
                ensure!(path.capture()? == before.trees[i], "Skill 目录已变更");
            }
            attempted.insert(row.directory.clone());
            assignment::toggle_unlocked(db, &row.id, &target, enabled, false)?;
        }
        let after = selection.read(db)?;
        for (row, actual) in selection.rows.iter().zip(&after.flags) {
            let flag = if row.adopted {
                let skill: InstalledSkill = serde_json::from_value(actual.clone())?;
                skill.apps.is_enabled_for_target(&target)
            } else {
                actual.as_bool().ok_or_else(|| anyhow!("Skill 已被移除"))?
            };
            ensure!(flag == enabled, "Skill {} 分配后回读不一致", row.id);
        }
        let mut paths = Vec::new();
        let mut trees = Vec::new();
        let mut hashes = Vec::new();
        for (i, path) in selection.paths.iter().enumerate() {
            if after.trees[i] == before.trees[i] {
                continue;
            }
            ensure!(owned(path, &after.trees[i])?, "Skill 目录写入后已变更");
            paths.push(path);
            trees.push(&before.trees[i]);
            hashes.push(after.trees[i].digest()?);
        }
        draft.add_affected_paths(
            &paths
                .iter()
                .map(|res| res.bound.clone())
                .collect::<Vec<_>>(),
        );
        let domain = json!({"kind":"skillAssignment","assignment":{
            "selection":{"target":target,"rows":selection.rows,"paths":paths},
            "before":{"flags":before.flags,"trees":trees},"after_flags":after.flags,"after_trees":hashes}});
        Ok(draft.commit(domain)?.map(|item| item.snapshot_id))
    })();
    if let Err(error) = result {
        let mut failures = Vec::new();
        for (i, path) in selection.paths.iter().enumerate().rev() {
            if !attempted.contains(&path.directory) {
                continue;
            }
            let restore = (|| -> Result<()> {
                let current = path.capture()?;
                if current != before.trees[i] {
                    ensure!(owned(path, &current)?, "Skill 目录已被外部修改");
                    path.restore(&before.trees[i], &current)?;
                }
                Ok(())
            })();
            if let Err(err) = restore {
                failures.push(err.to_string());
            }
        }
        for (i, row) in selection.rows.iter().enumerate().rev() {
            if !attempted.contains(&row.directory) {
                continue;
            }
            let restore = (|| -> Result<()> {
                let current = selection.flag(db, row)?;
                selection.set_flag(db, row, &current, &before.flags[i])
            })();
            if let Err(err) = restore {
                failures.push(err.to_string());
            }
        }
        ensure!(
            failures.is_empty(),
            "{error}；未能恢复：{}",
            failures.join("、")
        );
        return Err(error);
    }
    result
}

pub(crate) struct SkillAssignmentDomain<'a>(pub &'a Arc<Database>);

impl SkillAssignmentDomain<'_> {
    fn decode(domain: &Value) -> Result<Domain, AppError> {
        serde_json::from_value(domain["assignment"].clone())
            .map_err(|_| AppError::InvalidInput("Skill 快照无效".into()))
    }
    fn conflicts(domain: &Domain, current: &State) -> Result<Vec<String>> {
        ensure!(
            current.flags.len() == domain.after_flags.len()
                && current.trees.len() == domain.after_trees.len(),
            "Skill 快照损坏"
        );
        let mut conflicts = Vec::new();
        if current.flags != domain.after_flags {
            conflicts.push(crate::config::display_user_path(&database_path()));
        }
        for (i, path) in domain.selection.paths.iter().enumerate() {
            if current.trees[i].digest()? != domain.after_trees[i] {
                conflicts.push(crate::config::display_user_path(&path.bound));
            }
        }
        Ok(conflicts)
    }
}

impl SnapshotDomain for SkillAssignmentDomain<'_> {
    fn conflict_paths(&self, domain: &Value) -> Result<Vec<String>, AppError> {
        let _guard = skill_state_write_guard();
        let domain = Self::decode(domain)?;
        let mut conflicts = Vec::new();
        for (i, path) in domain.selection.paths.iter().enumerate() {
            let current = path.capture().and_then(|tree| tree.digest());
            if current.ok().as_ref() != domain.after_trees.get(i) {
                conflicts.push(crate::config::display_user_path(&path.bound));
            }
        }
        for (i, row) in domain.selection.rows.iter().enumerate() {
            if domain.selection.flag(self.0, row).map_err(err)?.ne(domain
                .after_flags
                .get(i)
                .ok_or_else(|| AppError::InvalidInput("Skill 快照无效".into()))?)
            {
                conflicts.push(crate::config::display_user_path(&database_path()));
                break;
            }
        }
        Ok(conflicts)
    }
    fn preflight(&self, domain: &Value, force: bool) -> Result<Value, AppError> {
        let _guard = skill_state_write_guard();
        let domain = Self::decode(domain)?;
        let current = domain.selection.read(self.0).map_err(err)?;
        // Force may overwrite an ordinary changed copy. A link is removable
        // only when the forward operation itself published that link.
        for (i, tree) in current.trees.iter().enumerate() {
            if matches!(tree, Tree::ProjectionLink)
                && tree.digest().map_err(err)?.as_str()
                    != domain.after_trees.get(i).map(String::as_str).unwrap_or("")
            {
                return Err(AppError::Conflict(crate::config::display_user_path(
                    &domain.selection.paths[i].bound,
                )));
            }
        }
        for (i, row) in domain.selection.rows.iter().enumerate() {
            if !row.adopted && current.flags[i].is_null() {
                return Err(AppError::Conflict(crate::config::display_user_path(
                    &database_path(),
                )));
            }
        }
        if !force {
            if let Some(conflict) = Self::conflicts(&domain, &current)
                .map_err(err)?
                .into_iter()
                .next()
            {
                return Err(AppError::Conflict(conflict));
            }
        }
        serde_json::to_value(current).map_err(|_| AppError::Config("Skill 快照无效".into()))
    }
    fn restore(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let _guard = skill_state_write_guard();
        let domain = Self::decode(domain)?;
        let current = serde_json::from_value(current.clone())
            .map_err(|_| AppError::Config("Skill 快照无效".into()))?;
        domain
            .selection
            .replace(self.0, &current, &domain.before)
            .map_err(err)
    }
    fn compensate(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let _guard = skill_state_write_guard();
        let domain = Self::decode(domain)?;
        let current = serde_json::from_value(current.clone())
            .map_err(|_| AppError::Config("Skill 快照无效".into()))?;
        if domain.selection.read(self.0).map_err(err)? == current {
            return Ok(());
        }
        domain
            .selection
            .replace(self.0, &domain.before, &current)
            .map_err(err)
    }
}
