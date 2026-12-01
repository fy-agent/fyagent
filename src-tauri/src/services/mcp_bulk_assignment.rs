//! One snapshot and flag transaction for a mixed batch across MCP targets.
use super::McpService;
use crate::{
    app_config::{McpServer, McpTargetId},
    config,
    error::AppError,
    mcp,
    services::{
        batch_toggle::{check_limit, BatchToggleOperation},
        change_snapshot::{transaction_lock, SnapshotDomain, SnapshotDraft},
    },
    store::AppState,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
};

type Flags = BTreeMap<String, bool>;

#[derive(Serialize, Deserialize)]
struct Assignment {
    target: McpTargetId,
    before: Flags,
    after: Flags,
}

fn database_path() -> PathBuf {
    config::get_app_config_dir().join("fyagent.db")
}

fn database_conflict() -> AppError {
    AppError::Conflict(config::display_user_path(&database_path()))
}

fn invalid() -> AppError {
    AppError::InvalidInput("MCP 分配快照无效".into())
}

fn lock_targets(
    state: &AppState,
    targets: impl IntoIterator<Item = McpTargetId>,
) -> Vec<tokio::sync::OwnedMutexGuard<()>> {
    let targets: HashSet<_> = targets.into_iter().collect();
    // Match whole-row upsert/delete, which lock every target in this order.
    McpTargetId::all()
        .filter(|target| targets.contains(target))
        .map(|target| {
            futures::executor::block_on(state.proxy_service.lock_switch_for_app(target.as_str()))
        })
        .collect()
}

fn target_name(target: McpTargetId) -> &'static str {
    match target {
        McpTargetId::Claude => "Claude Code",
        McpTargetId::Codex => "Codex",
        McpTargetId::Gemini => "Gemini",
        McpTargetId::GrokBuild => "Grok Build",
        McpTargetId::OpenCode => "OpenCode",
        McpTargetId::Hermes => "Hermes",
        McpTargetId::WorkBuddy => "WorkBuddy",
        McpTargetId::QoderWork => "QoderWork",
        McpTargetId::TraeWork => "TRAE Work",
    }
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

fn identity_matches(expected: &Value, server: &McpServer) -> bool {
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
    let current = json!(server);
    let mut compared = false;
    for (field, value) in expected {
        match field.as_str() {
            // The read view also includes import provenance outside the writable row.
            "apps" | "source" | "sources" => continue,
            "id" | "name" | "server" | "description" | "tags" | "homepage" | "docs" => {}
            _ => return false,
        }
        compared = true;
        let actual = &current[field.as_str()];
        let empty_tags = field == "tags"
            && server.tags.is_empty()
            && value.as_array().is_some_and(Vec::is_empty);
        if !empty_tags && !same_json(value, actual) {
            return false;
        }
    }
    compared
}

fn change_flags<'a>(
    state: &AppState,
    changes: impl IntoIterator<Item = (McpTargetId, &'a Flags, &'a Flags)>,
) -> Result<(), AppError> {
    let mut updates = Vec::new();
    for (target, from, to) in changes {
        if from.keys().ne(to.keys()) {
            return Err(invalid());
        }
        updates.extend(
            from.iter()
                .map(|(id, before)| (target, id.as_str(), *before, to[id])),
        );
    }
    state.db.change_mcp_assignment_flags(&updates)
}

pub(crate) fn apply_operations(
    state: &AppState,
    operations: &[BatchToggleOperation],
) -> Result<Option<String>, AppError> {
    check_limit(operations.len())?;
    let operations = operations
        .iter()
        .map(|operation| Ok((operation.target.parse::<McpTargetId>()?, operation)))
        .collect::<Result<Vec<_>, AppError>>()?;
    let _transaction = transaction_lock()?;
    let _targets = lock_targets(state, operations.iter().map(|(target, _)| *target));

    let mut changes = HashMap::new();
    let mut projections = Vec::new();
    let mut enable_count = 0;
    let mut disable_count = 0;
    // Validate the entire preview before capturing/staging any files. Check
    // identities even on a cell whose enabled flag already matches the request.
    for (target, operation) in operations {
        let id = &operation.id;
        let conflict = || AppError::Conflict(format!("MCP {id}"));
        let server = state.db.get_mcp_server(id)?.ok_or_else(conflict)?;
        if operation
            .expected_identity
            .as_ref()
            .is_some_and(|expected| !identity_matches(expected, &server))
        {
            return Err(conflict());
        }
        let previous = server.apps.is_enabled_for_target(&target);
        if previous == operation.enabled {
            continue;
        }
        if operation.enabled {
            mcp::validate_server_spec(&server.server)?;
            enable_count += 1;
        } else {
            disable_count += 1;
        }
        let assignment = changes.entry(target).or_insert_with(|| Assignment {
            target,
            before: Flags::new(),
            after: Flags::new(),
        });
        assignment.before.insert(id.clone(), previous);
        assignment.after.insert(id.clone(), operation.enabled);
        projections.push((target, server, operation.enabled));
    }
    if projections.is_empty() {
        return Ok(None);
    }

    let assignments: Vec<_> = McpTargetId::all()
        .filter_map(|target| changes.remove(&target))
        .collect();
    let paths: HashMap<_, _> = assignments
        .iter()
        .map(|item| Ok((item.target, mcp::live_config_path(item.target)?)))
        .collect::<Result<_, AppError>>()?;
    let tracked_paths: Vec<_> = paths
        .values()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let names = assignments
        .iter()
        .map(|item| target_name(item.target))
        .collect::<Vec<_>>()
        .join("、");
    let mut draft = SnapshotDraft::capture(
        "mcp_batch_assign",
        &format!("{names} 的 MCP 批量分配（启用 {enable_count} 项，停用 {disable_count} 项）"),
        assignments
            .iter()
            .map(|item| item.target.as_str().into())
            .collect(),
        tracked_paths.clone(),
    )?;
    draft.add_affected_paths(&[database_path()]);
    // Before the flag transaction commits, the recorded flags are the known
    // postimage. A crash after SQLite commit requires the ordinary DB conflict check.
    let recovery: Vec<_> = assignments
        .iter()
        .map(|item| json!({"target":item.target, "before":item.before, "after":item.before}))
        .collect();
    draft.stage_recovery(&json!({"kind":"mcpAssignment","assignments":recovery}))?;
    let baseline = tracked_paths
        .iter()
        .map(|path| Ok((path.clone(), draft.preimage_hash(path).ok_or_else(invalid)?)))
        .collect::<Result<Vec<_>, AppError>>()?;
    let _operation = config::file_mutation_scope();
    let scope = config::file_restore_scope(baseline)?;
    let outcome = (|| {
        for (target, server, enabled) in projections {
            if enabled {
                McpService::sync_server_to_target(&server, &target)?;
            } else {
                McpService::remove_server_from_target(&server.id, &target)?;
            }
            let path = &paths[&target];
            let hash = scope.expected_hash(path).ok_or_else(invalid)?;
            draft.checkpoint_file(path, hash.as_deref())?;
        }
        change_flags(
            state,
            assignments
                .iter()
                .map(|item| (item.target, &item.before, &item.after)),
        )
    })();
    let expected = tracked_paths
        .into_iter()
        .map(|path| {
            let hash = scope.expected_hash(&path).ok_or_else(invalid)?;
            Ok((path, hash))
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    drop(scope);
    if let Err(error) = outcome {
        let changed: Vec<_> = expected
            .into_iter()
            .filter(|(path, hash)| draft.preimage_hash(path).as_ref() != Some(hash))
            .collect();
        draft.rollback_expected(&changed)?;
        return Err(error);
    }
    match draft.publish_expected(
        json!({"kind":"mcpAssignment","assignments":assignments}),
        &expected,
    ) {
        Ok(summary) => Ok(summary.map(|item| item.snapshot_id)),
        Err(error) => {
            if let Err(compensation) = change_flags(
                state,
                assignments
                    .iter()
                    .map(|item| (item.target, &item.after, &item.before)),
            ) {
                draft.preserve_staged();
                return Err(compensation);
            }
            Err(error)
        }
    }
}

#[cfg(test)]
pub(crate) fn apply(
    state: &AppState,
    ids: &[String],
    target: McpTargetId,
    enabled: bool,
) -> Result<Option<String>, AppError> {
    let operations = crate::services::batch_toggle::normalize(
        None,
        Some(ids.to_vec()),
        Some(target.as_str().into()),
        Some(enabled),
        None,
        |target| target.parse::<McpTargetId>().map(McpTargetId::as_str),
    )?;
    apply_operations(state, &operations)
}

pub(crate) struct McpAssignmentDomain<'a>(pub &'a AppState);

impl McpAssignmentDomain<'_> {
    fn decode(domain: &Value) -> Result<Vec<Assignment>, AppError> {
        let assignments: Vec<Assignment> = if let Some(items) = domain.get("assignments") {
            serde_json::from_value(items.clone()).map_err(|_| invalid())?
        } else {
            vec![serde_json::from_value(domain["assignment"].clone()).map_err(|_| invalid())?]
        };
        let mut seen = HashSet::new();
        if assignments.is_empty()
            || assignments.iter().any(|item| {
                !seen.insert(item.target)
                    || item.before.is_empty()
                    || item.before.keys().ne(item.after.keys())
            })
        {
            return Err(invalid());
        }
        Ok(assignments)
    }

    fn read(&self, assignments: &[Assignment]) -> Result<Vec<Flags>, AppError> {
        assignments
            .iter()
            .map(|item| {
                item.after
                    .keys()
                    .map(|id| {
                        let server = self
                            .0
                            .db
                            .get_mcp_server(id)?
                            .ok_or_else(database_conflict)?;
                        Ok((id.clone(), server.apps.is_enabled_for_target(&item.target)))
                    })
                    .collect()
            })
            .collect()
    }
}

impl SnapshotDomain for McpAssignmentDomain<'_> {
    fn lock_for_undo(&self, domain: &Value) -> Result<Box<dyn std::any::Any>, AppError> {
        let assignments = Self::decode(domain)?;
        Ok(Box::new(lock_targets(
            self.0,
            assignments.iter().map(|item| item.target),
        )))
    }

    fn conflict_paths(&self, domain: &Value) -> Result<Vec<String>, AppError> {
        let assignments = Self::decode(domain)?;
        let drifted = match self.read(&assignments) {
            Ok(current) => assignments.iter().map(|item| &item.after).ne(&current),
            Err(AppError::Conflict(_)) => true,
            Err(error) => return Err(error),
        };
        Ok(if drifted {
            vec![config::display_user_path(&database_path())]
        } else {
            vec![]
        })
    }

    fn preflight(&self, domain: &Value, confirmed: &[String]) -> Result<Value, AppError> {
        let assignments = Self::decode(domain)?;
        let current = self.read(&assignments)?;
        if assignments.iter().map(|item| &item.after).ne(&current)
            && !confirmed.contains(&config::display_user_path(&database_path()))
        {
            return Err(database_conflict());
        }
        Ok(json!(current))
    }

    fn restore(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let assignments = Self::decode(domain)?;
        let current: Vec<Flags> = serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        if current.len() != assignments.len() {
            return Err(invalid());
        }
        change_flags(
            self.0,
            assignments
                .iter()
                .zip(&current)
                .map(|(item, flags)| (item.target, flags, &item.before)),
        )
    }

    fn compensate(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let assignments = Self::decode(domain)?;
        let current: Vec<Flags> = serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        if current.len() != assignments.len() {
            return Err(invalid());
        }
        if self.read(&assignments)? == current {
            return Ok(());
        }
        change_flags(
            self.0,
            assignments
                .iter()
                .zip(&current)
                .map(|(item, flags)| (item.target, &item.before, flags)),
        )
    }
}
