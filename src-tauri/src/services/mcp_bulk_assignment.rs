//! One target lock, one live preimage and one SQLite transaction for a bulk assignment.
use super::McpService;
use crate::{
    app_config::McpTargetId,
    config,
    error::AppError,
    mcp,
    services::change_snapshot::{transaction_lock, SnapshotDomain, SnapshotDraft},
    store::AppState,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
struct Assignment {
    target: McpTargetId,
    before: BTreeMap<String, bool>,
    after: BTreeMap<String, bool>,
}

fn database_path() -> std::path::PathBuf {
    config::get_app_config_dir().join("fyagent.db")
}

fn invalid() -> AppError {
    AppError::InvalidInput("MCP 分配快照无效".into())
}

fn change_flags(
    state: &AppState,
    target: McpTargetId,
    from: &BTreeMap<String, bool>,
    to: &BTreeMap<String, bool>,
) -> Result<(), AppError> {
    if from.keys().ne(to.keys()) {
        return Err(invalid());
    }
    let changes = from
        .iter()
        .map(|(id, before)| (id.as_str(), *before, to[id]))
        .collect::<Vec<_>>();
    state.db.change_mcp_assignment_flags(target, &changes)
}

pub(crate) fn apply(
    state: &AppState,
    ids: &[String],
    target: McpTargetId,
    enabled: bool,
) -> Result<Option<String>, AppError> {
    if ids.len() > 512 {
        return Err(AppError::InvalidInput("单次最多分配 512 项".into()));
    }
    let _transaction = transaction_lock()?;
    let _target =
        futures::executor::block_on(state.proxy_service.lock_switch_for_app(target.as_str()));
    let mut before = BTreeMap::new();
    let mut servers = Vec::new();
    for id in ids {
        if before.contains_key(id) {
            continue;
        }
        let server = state
            .db
            .get_mcp_server(id)?
            .ok_or_else(|| AppError::Conflict(format!("MCP {id}")))?;
        let flag = server.apps.is_enabled_for_target(&target);
        if flag != enabled {
            if enabled {
                mcp::validate_server_spec(&server.server)?;
            }
            before.insert(id.clone(), flag);
            servers.push(server);
        }
    }
    if before.is_empty() {
        return Ok(None);
    }

    let after = before.keys().map(|id| (id.clone(), enabled)).collect();
    let domain = Assignment {
        target,
        before,
        after,
    };
    let path = mcp::live_config_path(target)?;
    let mut draft = SnapshotDraft::capture(
        "mcp_batch_assign",
        &format!(
            "{} {} 个 MCP",
            if enabled {
                "批量分配"
            } else {
                "取消分配"
            },
            servers.len()
        ),
        vec![target.as_str().into()],
        vec![path.clone()],
    )?;
    draft.add_affected_paths(&[database_path()]);
    draft.stage_domain(&json!({"kind":"mcpAssignment","assignment":domain}))?;
    let _operation = config::file_mutation_scope();
    let preimage = draft.preimage_hash(&path).ok_or_else(invalid)?;
    let scope = config::file_restore_scope(vec![(path.clone(), preimage)])?;
    let outcome = (|| {
        for server in &servers {
            if enabled {
                McpService::sync_server_to_target(server, &target)?;
            } else {
                McpService::remove_server_from_target(&server.id, &target)?;
            }
        }
        change_flags(state, target, &domain.before, &domain.after)
    })();
    let expected = [(
        path.clone(),
        scope.expected_hash(&path).ok_or_else(invalid)?,
    )];
    drop(scope);
    if let Err(error) = outcome {
        draft.rollback_expected(&expected)?;
        return Err(error);
    }
    match draft.commit_expected(
        json!({"kind":"mcpAssignment","assignment":domain}),
        &expected,
    ) {
        Ok(summary) => Ok(summary.map(|item| item.snapshot_id)),
        Err(error) => {
            change_flags(state, target, &domain.after, &domain.before)?;
            Err(error)
        }
    }
}

pub(crate) struct McpAssignmentDomain<'a>(pub &'a AppState);

impl McpAssignmentDomain<'_> {
    fn decode(domain: &Value) -> Result<Assignment, AppError> {
        serde_json::from_value(domain["assignment"].clone()).map_err(|_| invalid())
    }

    fn read(&self, assignment: &Assignment) -> Result<BTreeMap<String, bool>, AppError> {
        assignment
            .after
            .keys()
            .map(|id| {
                let server = self.0.db.get_mcp_server(id)?.ok_or_else(|| {
                    AppError::Conflict(config::display_user_path(&database_path()))
                })?;
                Ok((
                    id.clone(),
                    server.apps.is_enabled_for_target(&assignment.target),
                ))
            })
            .collect()
    }
}

impl SnapshotDomain for McpAssignmentDomain<'_> {
    fn lock_for_undo(&self, domain: &Value) -> Result<Box<dyn std::any::Any>, AppError> {
        let assignment = Self::decode(domain)?;
        Ok(Box::new(futures::executor::block_on(
            self.0
                .proxy_service
                .lock_switch_for_app(assignment.target.as_str()),
        )))
    }
    fn conflict_paths(&self, domain: &Value) -> Result<Vec<String>, AppError> {
        let assignment = Self::decode(domain)?;
        let mut conflicts = Vec::new();
        for (id, expected) in &assignment.after {
            if self
                .0
                .db
                .get_mcp_server(id)?
                .map(|row| row.apps.is_enabled_for_target(&assignment.target))
                != Some(*expected)
            {
                conflicts.push(config::display_user_path(&database_path()));
                break;
            }
        }
        Ok(conflicts)
    }

    fn preflight(&self, domain: &Value, force: bool) -> Result<Value, AppError> {
        let assignment = Self::decode(domain)?;
        let current = self.read(&assignment)?;
        if !force && current != assignment.after {
            return Err(AppError::Conflict(config::display_user_path(
                &database_path(),
            )));
        }
        Ok(json!(current))
    }

    fn restore(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let assignment = Self::decode(domain)?;
        let current = serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        change_flags(self.0, assignment.target, &current, &assignment.before)
    }

    fn compensate(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let assignment = Self::decode(domain)?;
        let current = serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        if self.read(&assignment)? == current {
            return Ok(());
        }
        change_flags(self.0, assignment.target, &assignment.before, &current)
    }
}
