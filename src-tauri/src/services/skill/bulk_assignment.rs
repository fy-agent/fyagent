//! Batch assignment and guarded reversal for managed and first-adopted Skills.
use super::{assignment, assignment_tree::Tree, skill_state_write_guard, SkillService};
use crate::{
    app_config::{InstalledSkill, SkillApps, SkillTargetId},
    database::Database,
    error::AppError,
    services::{
        batch_toggle::{check_limit, BatchToggleOperation},
        change_snapshot::{config_write::proof, transaction_lock, SnapshotDomain, SnapshotDraft},
    },
};
use anyhow::{anyhow, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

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
    fn capture_within_budget(&self, remaining_budget: usize) -> Result<Tree> {
        Tree::capture_within_budget(self.path()?, &self.source()?, remaining_budget)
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<SkillTargetId>,
}

#[derive(Serialize, Deserialize)]
struct Selection {
    // Already-published snapshots have a single selection-wide target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<SkillTargetId>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    planned_projection_links: Vec<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    database_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    database_incarnation: Option<String>,
}

struct Step {
    row: usize,
    target: SkillTargetId,
    enabled: bool,
    paths: Vec<usize>,
    input: PathBuf,
    observed_apps: Option<SkillApps>,
}

impl Step {
    fn matches_flag(&self, actual: &Value) -> Result<bool> {
        if self.observed_apps.is_none() {
            return Ok(actual.as_bool() == Some(self.enabled));
        }
        let skill: InstalledSkill = serde_json::from_value(actual.clone())?;
        Ok(skill.apps.is_enabled_for_target(&self.target) == self.enabled)
    }

    fn owns_flag(&self, row: &Row, expected: &Value, actual: &Value) -> Result<bool> {
        let Some(observed) = &self.observed_apps else {
            return self.matches_flag(actual);
        };
        let mut skill: InstalledSkill = serde_json::from_value(actual.clone())?;
        if skill.id != row.id || skill.directory != row.directory {
            return Ok(false);
        }
        if expected.is_null() {
            let mut apps = observed.clone();
            apps.set_enabled_for_target(&self.target, self.enabled);
            return Ok(skill.apps == apps || skill.apps == *observed);
        }
        let before: InstalledSkill = serde_json::from_value(expected.clone())?;
        if !self.matches_flag(actual)? {
            return Ok(false);
        }
        skill.apps.set_enabled_for_target(
            &self.target,
            before.apps.is_enabled_for_target(&self.target),
        );
        Ok(serde_json::to_value(skill)? == *expected)
    }

    fn owns_tree(&self, planned_link: bool, tree: &Tree, input: Option<&String>) -> Result<bool> {
        if !self.enabled {
            return Ok(matches!(tree, Tree::Missing));
        }
        Ok(match tree {
            Tree::Missing | Tree::ProjectionAlias(_) => false,
            Tree::ProjectionLink => planned_link,
            Tree::Directory(_) => tree.content_digest()?.as_ref() == input,
        })
    }
}

fn database_path() -> PathBuf {
    crate::config::get_app_config_dir().join("fyagent.db")
}

fn same_json(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => {
            left.iter()
                .all(|(key, value)| same_json(value, right.get(key).unwrap_or(&Value::Null)))
                && right
                    .iter()
                    .all(|(key, value)| value.is_null() || left.contains_key(key))
        }
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(a, b)| same_json(a, b))
        }
        _ => left == right,
    }
}

// The transfer into managed storage changes timestamps, the stored update
// hash and path. Bind the remaining identity to the entire observed tree.
fn source_revision(skill: &InstalledSkill, path: &std::path::Path, digest: &str) -> Result<String> {
    Ok(proof((
        "skill-source/v1",
        &skill.id,
        &skill.directory,
        &skill.name,
        &skill.description,
        &skill.repo_owner,
        &skill.repo_name,
        &skill.repo_branch,
        &skill.readme_url,
        path,
        digest,
    ))?)
}

fn content_at(path: &std::path::Path) -> Result<String> {
    Tree::capture(path, path)?
        .content_digest()?
        .ok_or_else(|| anyhow!("Skill 源已变更"))
}

impl SkillService {
    /// Only called on paths resolved by the native installer or Skills list.
    pub(crate) fn assignment_source_revision(skill: &InstalledSkill) -> Result<String> {
        let path = std::path::Path::new(
            skill
                .path
                .as_ref()
                .ok_or_else(|| anyhow!("Skill 来源不可用"))?,
        );
        source_revision(skill, path, &content_at(path)?)
    }
}

fn skill_identity_matches(expected: &Value, skill: &InstalledSkill) -> bool {
    let parsed: Value;
    let expected = if let Some(text) = expected.as_str() {
        let Ok(value) = serde_json::from_str(text) else {
            return false;
        };
        parsed = value;
        &parsed
    } else {
        expected
    };
    let Some(expected) = expected.as_object() else {
        return false;
    };
    let Ok(current) = serde_json::to_value(skill) else {
        return false;
    };
    let mut compared = false;
    for (field, value) in expected {
        match field.as_str() {
            // Observation-only and assignment fields are excluded from skill identity.
            "apps" | "readOnly" | "readOnlyTargets" => continue,
            "sourceRevision" => {
                if !value.as_str().is_some_and(|revision| {
                    SkillService::assignment_source_revision(skill)
                        .is_ok_and(|current| current == revision)
                }) {
                    return false;
                }
                compared = true;
                continue;
            }
            "id" | "name" | "description" | "directory" | "repoOwner" | "repoName"
            | "repoBranch" | "readmeUrl" | "installedAt" | "contentHash" | "updatedAt" | "path" => {
            }
            _ => return false,
        }
        compared = true;
        let actual = current.get(field.as_str()).unwrap_or(&Value::Null);
        if !same_json(value, actual) {
            return false;
        }
    }
    if !compared {
        return false;
    }
    // A full InstalledSkill identity object omits None optional fields; detect if
    // any optional field became populated after the caller observed the row.
    if expected.contains_key("id") && expected.contains_key("directory") {
        for optional_field in [
            "description",
            "repoOwner",
            "repoName",
            "repoBranch",
            "readmeUrl",
            "contentHash",
            "path",
        ] {
            if !expected.contains_key(optional_field)
                && !current
                    .get(optional_field)
                    .unwrap_or(&Value::Null)
                    .is_null()
            {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
static TEST_SIMULATE_CRASH_AFTER_FIRST_STEP: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn err(e: anyhow::Error) -> AppError {
    e.downcast::<AppError>()
        .unwrap_or_else(|error| AppError::Message(error.to_string()))
}

impl Selection {
    fn push_path(&mut self, directory: &str, target: Option<SkillTargetId>) -> Result<usize> {
        let bound = Resource::resolve(directory, target)?;
        ensure!(
            !self.paths.iter().any(|item| item.bound == bound),
            "Skill 批量分配的目标路径重复"
        );
        let index = self.paths.len();
        self.paths.push(Resource {
            directory: directory.into(),
            target,
            bound,
        });
        Ok(index)
    }

    fn prepare(
        db: &Arc<Database>,
        operations: &[BatchToggleOperation],
    ) -> Result<(Self, Vec<Step>)> {
        let mut ordered: BTreeMap<(&str, &str), (SkillTargetId, bool, Option<&Value>)> =
            BTreeMap::new();
        for operation in operations {
            let target: SkillTargetId = operation.target.parse()?;
            if let Some((_, enabled, existing_identity)) = ordered.insert(
                (target.as_str(), operation.id.as_str()),
                (
                    target,
                    operation.enabled,
                    operation.expected_identity.as_ref(),
                ),
            ) {
                ensure!(
                    enabled == operation.enabled
                        && existing_identity == operation.expected_identity.as_ref(),
                    "Skill 批量分配包含冲突操作"
                );
            }
        }
        let mut selection = Self {
            target: None,
            rows: Vec::new(),
            paths: Vec::new(),
        };
        let mut steps = Vec::new();
        let mut adopted_rows = BTreeMap::new();
        let mut unmanaged = None;
        let mut agents_lock = None;
        let ssot_dir = SkillService::get_ssot_dir().ok();
        for ((_, id), (target, enabled, expected_identity)) in ordered {
            let mut paths = Vec::new();
            let (directory, input, observed_apps) = if let Some(row) = db.get_installed_skill(id)? {
                if let Some(expected) = expected_identity {
                    let observed =
                        SkillService::with_skill_file_times(row.clone(), ssot_dir.as_deref());
                    if !skill_identity_matches(expected, &observed) {
                        return Err(AppError::Conflict(format!("Skill {id}")).into());
                    }
                }
                if row.apps.is_enabled_for_target(&target) == enabled {
                    continue;
                }
                let source = Resource::resolve(&row.directory, None)?;
                (row.directory, source, None)
            } else {
                if unmanaged.is_none() {
                    unmanaged = Some(SkillService::scan_unmanaged_unlocked(db)?);
                }
                let item = unmanaged
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .find(|item| SkillService::observed_skill_id(&item.directory) == id)
                    .ok_or_else(|| anyhow!("Skill 不存在：{id}"))?;
                if let Some(expected) = expected_identity {
                    let lock = agents_lock.get_or_insert_with(super::parse_agents_lock);
                    let observed = SkillService::installed_from_unmanaged(item.clone(), lock);
                    if !skill_identity_matches(expected, &observed) {
                        return Err(AppError::Conflict(format!("Skill {id}")).into());
                    }
                }
                let apps = SkillApps::from_labels(&item.found_in);
                if apps.is_enabled_for_target(&target) == enabled {
                    continue;
                }
                if !enabled {
                    SkillService::require_writable_skill_resources(&item.directory)?;
                    return Err(anyhow!("无法停用未受管的 Skill"));
                }
                let source = Resource::resolve(&item.directory, None)?;
                SkillService::require_writable_skill_path(&source)?;
                if !adopted_rows.contains_key(id) {
                    if !source.exists() {
                        paths.push(selection.push_path(&item.directory, None)?);
                    }
                    for discovered in apps.enabled_targets() {
                        // Adoption leaves existing observations alone, including a shared SSOT root.
                        let path =
                            SkillService::get_target_skills_dir(&discovered)?.join(&item.directory);
                        if !path.exists() {
                            paths.push(selection.push_path(&item.directory, Some(discovered))?);
                        }
                    }
                }
                (
                    item.directory.clone(),
                    if source.exists() {
                        source
                    } else {
                        PathBuf::from(&item.path)
                    },
                    Some(apps),
                )
            };
            if enabled {
                SkillService::require_available_skill_projection(&directory, &target, false)?;
            } else {
                SkillService::require_writable_skill_target(&directory, &target)?;
            }
            paths.push(selection.push_path(&directory, Some(target))?);
            let adopted = observed_apps.is_some();
            let row = adopted_rows.get(id).copied().unwrap_or_else(|| {
                let index = selection.rows.len();
                selection.rows.push(Row {
                    id: id.to_owned(),
                    adopted,
                    directory,
                    target: (!adopted).then_some(target),
                });
                if adopted {
                    adopted_rows.insert(id, index);
                }
                index
            });
            steps.push(Step {
                row,
                target,
                enabled,
                paths,
                input,
                observed_apps,
            });
        }
        Ok((selection, steps))
    }

    fn target_for(&self, row: &Row) -> Result<SkillTargetId> {
        row.target
            .or(self.target)
            .ok_or_else(|| anyhow!("Skill 快照缺少分配目标"))
    }

    fn flag(&self, db: &Database, row: &Row) -> Result<Value> {
        let value = db.get_installed_skill(&row.id)?;
        if row.adopted {
            Ok(serde_json::to_value(value)?)
        } else {
            let target = self.target_for(row)?;
            Ok(value
                .filter(|skill| skill.directory == row.directory)
                .map_or(Value::Null, |skill| {
                    json!(skill.apps.is_enabled_for_target(&target))
                }))
        }
    }
    fn read(&self, db: &Database) -> Result<State> {
        let batch_limit = super::assignment_tree::batch_snapshot_limit();
        let mut size = 0usize;
        let mut trees = Vec::new();
        for resource in &self.paths {
            let remaining = batch_limit.saturating_sub(size);
            let tree = resource.capture_within_budget(remaining).map_err(|error| {
                if error.is::<super::assignment_tree::SnapshotLimitExceeded>() {
                    error
                } else {
                    AppError::Conflict(crate::config::display_user_path(&resource.bound)).into()
                }
            })?;
            size = size.saturating_add(tree.stored_size());
            ensure!(size <= batch_limit, "Skill 批量快照超过 64 MiB");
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
            if !expected.is_null() {
                let skill: InstalledSkill = serde_json::from_value(expected.clone())?;
                ensure!(
                    skill.id == row.id && skill.directory == row.directory,
                    "Skill 快照记录不匹配"
                );
            }
            if to.is_null() {
                ensure!(db.delete_skill(&row.id)?, "Skill 已被移除");
            } else {
                let skill: InstalledSkill = serde_json::from_value(to.clone())?;
                ensure!(
                    skill.id == row.id && skill.directory == row.directory,
                    "Skill 快照记录不匹配"
                );
                db.save_skill(&skill)?;
            }
        } else {
            let old = expected
                .as_bool()
                .ok_or_else(|| anyhow!("Skill 分配记录无效"))?;
            let new = to.as_bool().ok_or_else(|| anyhow!("Skill 分配记录无效"))?;
            db.change_skill_assignment_flag(&row.id, self.target_for(row)?, old, new)?;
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
        let phase1 = (0..self.paths.len()).filter(|&i| {
            self.paths[i].target.is_some()
                && (from.trees[i].is_projection_link() || matches!(to.trees[i], Tree::Missing))
        });
        let phase2 = (0..self.paths.len()).filter(|&i| self.paths[i].target.is_none());
        let phase3 = (0..self.paths.len()).filter(|&i| {
            self.paths[i].target.is_some()
                && !from.trees[i].is_projection_link()
                && !matches!(to.trees[i], Tree::Missing)
        });
        let ordered_paths: Vec<usize> = phase1.chain(phase2).chain(phase3).collect();
        let mut executed_paths = Vec::with_capacity(self.paths.len());
        let mut rows = 0;
        let outcome = (|| -> Result<()> {
            for i in ordered_paths {
                self.paths[i].restore(&to.trees[i], &from.trees[i])?;
                executed_paths.push(i);
            }
            for (i, row) in self.rows.iter().enumerate() {
                self.set_flag(db, row, &from.flags[i], &to.flags[i])?;
                rows += 1;
            }
            ensure!(self.read(db)? == *to, "撤销后检查 Skill 状态与预期不一致");
            Ok(())
        })();
        if let Err(error) = outcome {
            let mut failures = Vec::new();
            for i in (0..rows).rev() {
                if let Err(e) = self.set_flag(db, &self.rows[i], &to.flags[i], &from.flags[i]) {
                    failures.push(e.to_string());
                }
            }
            for i in executed_paths.into_iter().rev() {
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

#[cfg(test)]
pub(crate) fn apply(
    db: &Arc<Database>,
    ids: &[String],
    target: SkillTargetId,
    enabled: bool,
) -> Result<Option<String>> {
    let operations: Vec<_> = ids
        .iter()
        .map(|id| BatchToggleOperation {
            id: id.clone(),
            target: target.as_str().into(),
            enabled,
            expected_identity: None,
        })
        .collect();
    apply_operations(db, &operations)
}

pub(crate) fn apply_operations(
    db: &Arc<Database>,
    operations: &[BatchToggleOperation],
) -> Result<Option<String>> {
    check_limit(operations.len())?;
    let _assignment = crate::services::change_snapshot::assignment_lease()?;
    let _tx = transaction_lock()?;
    let _guard = skill_state_write_guard();
    let _restore = crate::services::database_restore::restore_mutex()
        .try_lock()
        .map_err(|_| AppError::Conflict("正在恢复数据".into()))?;
    crate::services::batch_toggle::recorded::AssignmentTarget::Cells {
        skill: true,
        cells: operations,
    }
    .check(db, None)?;
    project_locked(db, operations, None, None)
}

type Observation = crate::services::batch_toggle::Observation;

pub(crate) fn observe(
    db: &Arc<Database>,
    operations: &[BatchToggleOperation],
    preconfigure: bool,
) -> std::result::Result<Observation, AppError> {
    observe_inner(db, operations, preconfigure, None).map_err(err)
}

pub(crate) fn observe_after(
    db: &Arc<Database>,
    operations: &[BatchToggleOperation],
    preconfigure: bool,
    before: &Observation,
) -> std::result::Result<Observation, AppError> {
    observe_inner(db, operations, preconfigure, Some(before)).map_err(err)
}

fn observe_inner(
    db: &Arc<Database>,
    operations: &[BatchToggleOperation],
    preconfigure: bool,
    before: Option<&Observation>,
) -> Result<Observation> {
    let mut view = Observation::default();
    let mut unmanaged = None;
    for cell in operations {
        let target = cell.target.parse::<SkillTargetId>()?;
        let (skill, adopted, source) = match db.get_installed_skill(&cell.id)? {
            Some(row) => {
                let path = Resource::resolve(&row.directory, None)?;
                (
                    SkillService::with_skill_file_times(
                        row,
                        SkillService::get_ssot_dir().ok().as_deref(),
                    ),
                    false,
                    path,
                )
            }
            None if !preconfigure => {
                if unmanaged.is_none() {
                    unmanaged = Some(SkillService::scan_unmanaged_unlocked(db)?);
                }
                let Some(raw) = unmanaged
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .find(|s| SkillService::observed_skill_id(&s.directory) == cell.id)
                else {
                    view.observe(false, true, None);
                    continue;
                };
                let source = Resource::resolve(&raw.directory, None)?;
                (
                    SkillService::installed_from_unmanaged(
                        raw.clone(),
                        &super::parse_agents_lock(),
                    ),
                    true,
                    if source.exists() {
                        source
                    } else {
                        PathBuf::from(&raw.path)
                    },
                )
            }
            None => {
                view.observe(false, true, None);
                continue;
            }
        };
        let enabled = skill.apps.is_enabled_for_target(&target);
        let input = Tree::capture(&source, &source)?.content_digest()?;
        let key = format!("{}:{}", cell.target, cell.id);
        let mut drift = input.is_none()
            && (cell.enabled || before.is_some_and(|prior| prior.skill_sources.contains_key(&key)));
        let mut verified_adoption = false;
        if let Some(digest) = &input {
            let original = skill
                .path
                .as_deref()
                .map(PathBuf::from)
                .ok_or_else(|| anyhow!("Skill 来源不可用"))?;
            if adopted && original != source && content_at(&original)? != *digest {
                drift = true;
            }
            let binding = |path: &std::path::Path, unmanaged: bool| -> Result<String> {
                Ok(proof((
                    cell,
                    source_revision(&skill, path, digest)?,
                    unmanaged,
                ))?)
            };
            let current = binding(&original, adopted)?;
            if let Some(prior) = before {
                if let Some((old_path, old_binding)) = prior.skill_sources.get(&key) {
                    if old_binding != &current || old_path != &original {
                        verified_adoption = !preconfigure
                            && !adopted
                            && enabled
                            && cell.enabled
                            && prior.drift.get(view.changes.len()) == Some(&false)
                            && binding(old_path, true)? == *old_binding
                            && content_at(old_path)? == *digest
                            && skill.content_hash.as_ref()
                                == Some(&SkillService::compute_dir_hash(&source)?);
                        drift |= !verified_adoption;
                    }
                } else {
                    drift = true;
                }
            }
            view.skill_sources.insert(key, (original, current));
        }
        if !verified_adoption {
            drift |= cell
                .expected_identity
                .as_ref()
                .is_some_and(|e| !skill_identity_matches(e, &skill));
        }
        if !preconfigure {
            let dest = Resource::resolve(&skill.directory, Some(target))?;
            let tree = Tree::capture(&dest, &Resource::resolve(&skill.directory, None)?)?;
            if !adopted {
                drift |= if enabled {
                    match &tree {
                        Tree::Missing => true,
                        Tree::ProjectionLink | Tree::ProjectionAlias(_) => {
                            target.requires_copy() || input.is_none()
                        }
                        Tree::Directory(_) => tree.content_digest()? != input,
                    }
                } else {
                    !matches!(
                        tree,
                        Tree::Missing | Tree::ProjectionLink | Tree::ProjectionAlias(_)
                    )
                };
            } else if !cell.enabled && enabled {
                drift = true;
            }
            view.files.insert(dest, Some(tree.digest()?));
        }
        view.observe(
            enabled != cell.enabled,
            drift,
            Some(proof((&skill, &source, input, adopted))?),
        );
    }
    Ok(view)
}

pub(crate) fn apply_locked(
    db: &Arc<Database>,
    operations: &[BatchToggleOperation],
    observed: &Observation,
    publication: Option<(&str, &[bool])>,
) -> std::result::Result<Option<String>, AppError> {
    project_locked(db, operations, Some(observed), publication).map_err(err)
}

fn project_locked(
    db: &Arc<Database>,
    operations: &[BatchToggleOperation],
    observed: Option<&Observation>,
    publication: Option<(&str, &[bool])>,
) -> Result<Option<String>> {
    let (selection, steps) = Selection::prepare(db, operations)?;
    let current = observe(db, operations, false)?;
    if current.drift.contains(&true)
        || observed.is_some_and(|view| {
            view.skill_sources != current.skill_sources
                || view.files != current.files
                || view.changes != current.changes
        })
    {
        return Err(AppError::Conflict("Skill 来源或目标已变化，已保留原内容".into()).into());
    }
    if steps.is_empty() {
        return Ok(None);
    }
    let before = selection.read(db)?;
    for (path, tree) in selection.paths.iter().zip(&before.trees) {
        if let Some(digest) = current.files.get(&path.bound) {
            ensure!(
                digest.as_deref() == Some(tree.digest()?.as_str()),
                "Skill 目标目录已被修改"
            );
        }
    }
    // Freeze the method for the entire batch and enforce the 64 MiB snapshot
    // budget before allocating Base64 preimages, creating a draft, or writing.
    let sync_method = SkillService::get_sync_method();
    let planned_projection_links: Vec<usize> = steps
        .iter()
        .filter(|step| step.enabled && sync_method == super::SyncMethod::Symlink)
        .flat_map(|step| step.paths.iter().copied())
        .filter(|&index| {
            selection.paths[index]
                .target
                .is_some_and(|app| !app.requires_copy())
                && matches!(before.trees[index], Tree::Missing)
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let batch_limit = super::assignment_tree::batch_snapshot_limit();
    let mut source_estimates: BTreeMap<&str, usize> = BTreeMap::new();
    let mut projected_after_size = 0usize;
    for (index, _resource) in selection.paths.iter().enumerate() {
        let step = steps.iter().find(|step| step.paths.contains(&index));
        let next_size = match step {
            None => before.trees[index].stored_size(),
            Some(step) if !step.enabled => 0,
            Some(_) if planned_projection_links.contains(&index) => 0,
            Some(step) => {
                let dir_key = selection.rows[step.row].directory.as_str();
                match source_estimates.entry(dir_key) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        let source = step.input.canonicalize()?;
                        let estimated = Tree::estimate_stored_size(&source, &source)?;
                        *entry.insert(estimated)
                    }
                }
            }
        };
        projected_after_size = projected_after_size.saturating_add(next_size);
        ensure!(
            projected_after_size <= batch_limit,
            "Skill 批量快照超过 64 MiB"
        );
    }

    let mut inputs = BTreeMap::new();
    for step in &steps {
        let row = &selection.rows[step.row];
        let baseline = &before.flags[step.row];
        if row.adopted {
            ensure!(baseline.is_null(), "Skill 分配状态已变更");
        } else {
            ensure!(
                baseline.as_bool() == Some(!step.enabled),
                "Skill 分配状态已变更"
            );
        }
        if step.enabled {
            if let Entry::Vacant(entry) = inputs.entry(row.directory.as_str()) {
                let source = step.input.canonicalize()?;
                let digest = Tree::capture(&source, &source)?
                    .content_digest()?
                    .ok_or_else(|| anyhow!("Skill 源已变更"))?;
                entry.insert(digest);
            }
        }
    }

    let apps: Vec<String> = steps
        .iter()
        .map(|step| step.target.as_str().to_owned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut draft = SnapshotDraft::capture(
        "skill_batch_assign",
        &format!("更新 {} 项 Skill 分配（{}）", steps.len(), apps.join("、")),
        apps,
        vec![],
    )?;
    draft.add_affected_paths(&[database_path()]);
    let db_identity = crate::services::change_snapshot::business_database_identity(db)?;
    // A recorded batch already has a receipt scoped to the database at
    // preview time. Never create a new incarnation underneath that receipt.
    let db_incarnation = if publication.is_some() {
        db.route_incarnation()?
    } else {
        db.ensure_route_incarnation()?
    };
    let mut baseline_hashes = before
        .trees
        .iter()
        .map(Tree::digest)
        .collect::<Result<Vec<_>>>()?;
    let recovery_domain = |hashes: &[String]| {
        json!({"kind":"skillAssignment","assignment":{
            "selection":selection,
            "before":before,
            "after_flags":before.flags,
            "after_trees":hashes,
            "planned_projection_links":planned_projection_links,
            "database_path":db_identity,
            "database_incarnation":db_incarnation,
        }})
    };
    draft.stage_recovery_with_paths(
        &recovery_domain(&baseline_hashes),
        &selection
            .paths
            .iter()
            .map(|path| path.bound.clone())
            .collect::<Vec<_>>(),
    )?;

    let mut flags = before.flags.clone();
    let mut trees = vec![None; selection.paths.len()];
    let mut attempted_flags = vec![None; selection.rows.len()];
    let mut attempted_trees = vec![None; selection.paths.len()];
    #[cfg(test)]
    let mut simulated_crash = false;
    let result = (|| -> Result<_> {
        for step in &steps {
            let row = &selection.rows[step.row];
            ensure!(
                selection.flag(db, row)? == flags[step.row],
                "Skill 分配状态已变更"
            );
            for &index in &step.paths {
                ensure!(
                    selection.paths[index].capture()? == before.trees[index],
                    "Skill 目录已变更"
                );
            }

            attempted_flags[step.row] = Some(step);
            for &index in &step.paths {
                attempted_trees[index] = Some(step);
            }
            assignment::toggle_unlocked_with_readback(
                db,
                &row.id,
                &step.target,
                step.enabled,
                false,
                sync_method,
                || {
                    for &index in &step.paths {
                        let path = &selection.paths[index];
                        let tree = path.capture()?;
                        ensure!(
                            (step.enabled && tree == before.trees[index])
                                || step.owns_tree(
                                    planned_projection_links.contains(&index),
                                    &tree,
                                    inputs.get(row.directory.as_str())
                                )?,
                            "Skill 目录写入后已变更"
                        );
                        trees[index] = Some(tree);
                    }
                    Ok(())
                },
            )?;

            #[cfg(test)]
            if TEST_SIMULATE_CRASH_AFTER_FIRST_STEP.swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                simulated_crash = true;
                return Err(anyhow!("simulated crash after symlink creation"));
            }

            let actual = selection.flag(db, row)?;
            ensure!(
                step.matches_flag(&actual)? && step.owns_flag(row, &flags[step.row], &actual)?,
                "Skill {} 分配后状态与预期不一致",
                row.id
            );
            flags[step.row] = actual;
        }

        let after = selection.read(db)?;
        ensure!(after.flags == flags, "Skill 分配状态已变更");
        let verified = observe_after(db, operations, false, &current)?;
        ensure!(
            !verified.changes.contains(&true) && !verified.drift.contains(&true),
            "Skill 来源或目标已变化，请重新检查"
        );
        let mut paths = Vec::new();
        let mut preimages = Vec::new();
        let mut hashes = Vec::new();
        for (index, path) in selection.paths.iter().enumerate() {
            let expected = trees[index].as_ref().unwrap_or(&before.trees[index]);
            ensure!(after.trees[index] == *expected, "Skill 目录写入后已变更");
            if *expected != before.trees[index] {
                paths.push(path);
                preimages.push(&before.trees[index]);
                hashes.push(expected.digest()?);
            }
        }
        draft.add_affected_paths(
            &paths
                .iter()
                .map(|path| path.bound.clone())
                .collect::<Vec<_>>(),
        );
        let domain = json!({"kind":"skillAssignment","assignment":{
            "selection":{"rows":selection.rows,"paths":paths},
            "before":{"flags":before.flags,"trees":preimages},
            "after_flags":after.flags,"after_trees":hashes,
            "database_path":db_identity,
            "database_incarnation":db_incarnation,
        }});
        Ok(draft
            .publish_assignment(domain, &[], publication)?
            .filter(|item| item.can_undo)
            .map(|item| item.snapshot_id))
    })();

    #[cfg(test)]
    if simulated_crash {
        draft.preserve_staged();
        return result;
    }

    if let Err(error) = result {
        let mut failures = Vec::new();
        let mut retained_links: Vec<usize> = Vec::new();
        let mut published_retained_links: Vec<usize> = Vec::new();
        let mut retained_ssots: Vec<usize> = Vec::new();
        let non_ssot_indices = (0..selection.paths.len())
            .rev()
            .filter(|&i| selection.paths[i].target.is_some());
        let ssot_indices = (0..selection.paths.len())
            .rev()
            .filter(|&i| selection.paths[i].target.is_none());
        for index in non_ssot_indices.chain(ssot_indices) {
            let Some(step) = attempted_trees[index] else {
                continue;
            };
            let path = &selection.paths[index];
            // Never delete a newly adopted SSOT while a target ProjectionLink pointing
            // to it could not be removed; otherwise the preserved recovery snapshot
            // becomes permanently non-undoable with a dangling symlink.
            if path.target.is_none()
                && matches!(before.trees[index], Tree::Missing)
                && retained_links
                    .iter()
                    .any(|&link_idx| selection.paths[link_idx].directory == path.directory)
            {
                retained_ssots.push(index);
                continue;
            }
            let restore = (|| -> Result<()> {
                let current = path.capture()?;
                if current != before.trees[index] {
                    let owned = if let Some(postimage) = &trees[index] {
                        current == *postimage
                    } else {
                        step.owns_tree(false, &current, inputs.get(path.directory.as_str()))?
                    };
                    ensure!(owned, "Skill 目录已被外部修改");
                    path.restore(&before.trees[index], &current)?;
                }
                Ok(())
            })();
            if let Err(error) = restore {
                failures.push(error.to_string());
                let may_retain_link = match &trees[index] {
                    Some(Tree::ProjectionLink) => true,
                    Some(_) => false,
                    None => step.enabled && path.target.is_some_and(|app| !app.requires_copy()),
                };
                if may_retain_link && !before.trees[index].is_projection_link() {
                    retained_links.push(index);
                    if matches!(trees[index], Some(Tree::ProjectionLink)) {
                        published_retained_links.push(index);
                    }
                }
            }
        }
        for (index, step) in attempted_flags.into_iter().enumerate().rev() {
            let Some(step) = step else { continue };
            let row = &selection.rows[index];
            let restore = (|| -> Result<()> {
                let current = selection.flag(db, row)?;
                if current == before.flags[index] {
                    return Ok(());
                }
                ensure!(
                    current == flags[index] || step.owns_flag(row, &flags[index], &current)?,
                    "Skill {} 状态已被外部修改",
                    row.id
                );
                selection.set_flag(db, row, &current, &before.flags[index])?;
                ensure!(
                    selection.flag(db, row)? == before.flags[index],
                    "恢复后检查 Skill 状态与预期不一致"
                );
                Ok(())
            })();
            if let Err(error) = restore {
                failures.push(error.to_string());
            }
        }
        if !failures.is_empty() {
            let snapshot_id = draft.staged_id();
            draft.preserve_staged();
            if !published_retained_links.is_empty() || !retained_ssots.is_empty() {
                let preserve_links = (|| -> Result<()> {
                    let hash = Tree::ProjectionLink.digest()?;
                    for index in published_retained_links {
                        baseline_hashes[index] = hash.clone();
                    }
                    for index in retained_ssots {
                        if let Some(tree) = &trees[index] {
                            baseline_hashes[index] = tree.digest()?;
                        }
                    }
                    draft.checkpoint_domain(&recovery_domain(&baseline_hashes))?;
                    Ok(())
                })();
                if let Err(error) = preserve_links {
                    failures.push(error.to_string());
                }
            }
            return Err(anyhow!(
                "{error}；未能恢复：{}（历史记录 {snapshot_id}）",
                failures.join("、")
            ));
        }
        return Err(error);
    }
    result
}

#[cfg(test)]
mod tests;

pub(crate) struct SkillAssignmentDomain<'a>(pub &'a Arc<Database>);

impl SkillAssignmentDomain<'_> {
    fn decode(domain: &Value) -> Result<Domain, AppError> {
        serde_json::from_value(domain["assignment"].clone())
            .map_err(|_| AppError::InvalidInput("Skill 快照无效".into()))
    }
    // Skill projections are whole directory trees. They are not regular files
    // in the snapshot file table, but confirmations must bind to their bytes too.
    pub(crate) fn observed_trees(
        document: &Value,
        current: &Value,
    ) -> Result<Vec<(PathBuf, Option<String>)>, AppError> {
        let domain = Self::decode(document)?;
        let captured = if current.is_null() {
            None
        } else {
            Some(
                serde_json::from_value::<State>(current.clone())
                    .map_err(|_| AppError::Config("Skill 快照无效".into()))?,
            )
        };
        domain
            .selection
            .paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let hash = if let Some(state) = &captured {
                    state
                        .trees
                        .get(i)
                        .ok_or_else(|| AppError::Config("Skill 快照无效".into()))?
                        .digest()
                } else {
                    // A foreign link is a known conflict, never a hash that a
                    // caller can approve. Do not classify other read failures.
                    path.capture()
                        .map_err(|error| {
                            if error.is::<super::assignment_tree::UnownedProjectionLink>() {
                                AppError::Conflict(crate::config::display_user_path(&path.bound))
                            } else {
                                err(error)
                            }
                        })?
                        .digest()
                }
                .map_err(err)?;
                Ok((path.bound.clone(), Some(hash)))
            })
            .collect()
    }
    fn verify_database_identity(&self, domain: &Domain) -> Result<(), AppError> {
        let Some(recorded_path) = domain
            .database_path
            .as_deref()
            .filter(|path| !path.is_empty())
        else {
            return Err(AppError::Conflict(
                "旧快照缺少可验证的数据库标识，已拒绝撤销".into(),
            ));
        };
        let active_path = crate::services::change_snapshot::business_database_identity(self.0)?;
        if active_path != recorded_path {
            return Err(AppError::Conflict(
                "快照所属数据库与当前数据库不一致，已拒绝撤销".into(),
            ));
        }
        let Some(recorded_incarnation) = domain
            .database_incarnation
            .as_deref()
            .filter(|incarnation| !incarnation.is_empty())
        else {
            return Err(AppError::Conflict(
                "旧快照缺少数据库代次标识，已拒绝撤销".into(),
            ));
        };
        let active_incarnation = self.0.route_incarnation().map_err(|_| {
            AppError::Conflict("快照所属数据库与当前数据库不一致，已拒绝撤销".into())
        })?;
        if active_incarnation != recorded_incarnation {
            return Err(AppError::Conflict(
                "快照所属数据库已发生整库恢复或切换，已拒绝撤销".into(),
            ));
        }
        Ok(())
    }
    // A successful disable verified the removed copy against its source.
    // Its existing preimage therefore supplies a durable content digest even
    // after restart. Never add the read-only source to the writable paths.
    fn source_conflicts(domain: &Domain) -> Result<Vec<String>> {
        let mut conflicts = BTreeSet::new();
        for (index, resource) in domain.selection.paths.iter().enumerate() {
            let Some(target) = resource.target else {
                continue;
            };
            if !domain.selection.rows.iter().enumerate().any(|(i, row)| {
                !row.adopted
                    && row.directory == resource.directory
                    && row.target.or(domain.selection.target) == Some(target)
                    && domain.before.flags.get(i) == Some(&Value::Bool(true))
            }) {
                continue;
            }
            let source = resource.source()?;
            let before = domain
                .before
                .trees
                .get(index)
                .ok_or_else(|| anyhow!("Skill 快照损坏"))?;
            if let Some(expected) = before.content_digest()? {
                if content_at(&source).ok().as_ref() != Some(&expected) {
                    conflicts.insert(crate::config::display_user_path(&source));
                }
            }
        }
        Ok(conflicts.into_iter().collect())
    }
    fn verify_sources(domain: &Domain) -> Result<(), AppError> {
        if let Some(path) = Self::source_conflicts(domain)
            .map_err(err)?
            .into_iter()
            .next()
        {
            return Err(AppError::Conflict(path));
        }
        Ok(())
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
    fn lock_for_undo(&self, _domain: &Value) -> Result<Box<dyn std::any::Any>, AppError> {
        Ok(Box::new(skill_state_write_guard()))
    }

    fn verify_database_binding(
        &self,
        domain: &Value,
        _affected_paths: &[String],
    ) -> Result<(), AppError> {
        let domain = Self::decode(domain)?;
        self.verify_database_identity(&domain)
    }

    fn already_restored(&self, domain: &Value) -> Result<bool, AppError> {
        let domain = Self::decode(domain)?;
        self.verify_database_identity(&domain)?;
        let current = domain.selection.read(self.0).map_err(err)?;
        Ok(current == domain.before)
    }

    fn conflict_paths(&self, domain: &Value) -> Result<Vec<String>, AppError> {
        let domain = Self::decode(domain)?;
        self.verify_database_identity(&domain)?;
        let mut conflicts = Self::source_conflicts(&domain).map_err(err)?;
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
    fn preflight(&self, domain: &Value, confirmed: &[String]) -> Result<Value, AppError> {
        let domain = Self::decode(domain)?;
        self.verify_database_identity(&domain)?;
        Self::verify_sources(&domain)?;
        let current = domain.selection.read(self.0).map_err(err)?;
        // Force may overwrite an ordinary changed copy. A link is removable
        // only when the forward operation itself published that link, or staged
        // creating an exact ProjectionLink from Missing before an interrupted
        // write and the caller explicitly confirmed that path.
        for (i, tree) in current.trees.iter().enumerate() {
            if tree.is_projection_link()
                && tree.digest().map_err(err)?.as_str()
                    != domain.after_trees.get(i).map(String::as_str).unwrap_or("")
            {
                let path_display =
                    crate::config::display_user_path(&domain.selection.paths[i].bound);
                let staged_owned_link = matches!(tree, Tree::ProjectionLink)
                    && domain.planned_projection_links.contains(&i)
                    && matches!(domain.before.trees.get(i), Some(Tree::Missing))
                    && domain
                        .selection
                        .paths
                        .get(i)
                        .and_then(|res| res.target)
                        .is_some_and(|app| !app.requires_copy());
                if !(staged_owned_link && confirmed.contains(&path_display)) {
                    return Err(AppError::Conflict(path_display));
                }
            }
        }
        for (i, row) in domain.selection.rows.iter().enumerate() {
            let valid = if row.adopted {
                current.flags[i].is_null()
                    || serde_json::from_value::<InstalledSkill>(current.flags[i].clone())
                        .is_ok_and(|skill| skill.id == row.id && skill.directory == row.directory)
            } else {
                !current.flags[i].is_null()
            };
            if !valid {
                return Err(AppError::Conflict(crate::config::display_user_path(
                    &database_path(),
                )));
            }
        }
        if let Some(conflict) = Self::conflicts(&domain, &current)
            .map_err(err)?
            .into_iter()
            .find(|path| !confirmed.contains(path))
        {
            return Err(AppError::Conflict(conflict));
        }
        serde_json::to_value(current).map_err(|_| AppError::Config("Skill 快照无效".into()))
    }
    fn restore(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let domain = Self::decode(domain)?;
        self.verify_database_identity(&domain)?;
        let current = serde_json::from_value(current.clone())
            .map_err(|_| AppError::Config("Skill 快照无效".into()))?;
        Self::verify_sources(&domain)?;
        domain
            .selection
            .replace(self.0, &current, &domain.before)
            .map_err(err)
    }
    fn compensate(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let domain = Self::decode(domain)?;
        self.verify_database_identity(&domain)?;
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
