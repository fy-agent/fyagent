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
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
};

type Flags = BTreeMap<String, bool>;
type SpecDigests = BTreeMap<String, String>;

#[derive(Serialize, Deserialize)]
struct Assignment {
    target: McpTargetId,
    before: Flags,
    after: Flags,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    spec_digests: SpecDigests,
}

fn hash_canonical_json(value: &Value, hasher: &mut Sha256) {
    match value {
        Value::Null => hasher.update(b"N;"),
        Value::Bool(b) => hasher.update(if *b { b"T;" } else { b"F;" }),
        Value::Number(n) => {
            hasher.update(b"D");
            let text = n.to_string();
            hasher.update((text.len() as u64).to_be_bytes());
            hasher.update(text.as_bytes());
        }
        Value::String(s) => {
            hasher.update(b"S");
            hasher.update((s.len() as u64).to_be_bytes());
            hasher.update(s.as_bytes());
        }
        Value::Array(items) => {
            hasher.update(b"A");
            hasher.update((items.len() as u64).to_be_bytes());
            for item in items {
                hash_canonical_json(item, hasher);
            }
        }
        Value::Object(map) => {
            let sorted: BTreeMap<&str, &Value> = map.iter().map(|(k, v)| (k.as_str(), v)).collect();
            hasher.update(b"O");
            hasher.update((sorted.len() as u64).to_be_bytes());
            for (k, v) in sorted {
                hasher.update((k.len() as u64).to_be_bytes());
                hasher.update(k.as_bytes());
                hash_canonical_json(v, hasher);
            }
        }
    }
}

fn server_spec_digest(spec: &Value) -> String {
    let mut hasher = Sha256::new();
    hash_canonical_json(spec, &mut hasher);
    format!("{:x}", hasher.finalize())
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
            "apps" | "source" | "sources" | "preconfiguredTargets" => continue,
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
    let _assignment = {
        let _projection = super::projection_guard()?;
        crate::services::change_snapshot::assignment_lease()?
    };
    let _transaction = transaction_lock()?;
    let _targets = lock_operations(state, operations)?;
    let _restore = crate::services::database_restore::restore_mutex()
        .try_lock()
        .map_err(|_| database_conflict())?;
    crate::services::batch_toggle::recorded::AssignmentTarget::Cells {
        skill: false,
        cells: operations,
    }
    .check(&state.db, None)?;
    let before = observe(state, operations, false)?;
    if before.drift.contains(&true) {
        return Err(database_conflict());
    }
    if !before.changes.contains(&true) {
        return Ok(None);
    }
    let snapshot = apply_locked(state, operations, &before.files, None)?;
    let after = observe(state, operations, false)?;
    if after.drift.contains(&true) || after.changes.contains(&true) {
        return Err(database_conflict());
    }
    Ok(snapshot)
}

pub(crate) fn lock_operations(
    state: &AppState,
    operations: &[BatchToggleOperation],
) -> Result<Vec<tokio::sync::OwnedMutexGuard<()>>, AppError> {
    check_limit(operations.len())?;
    let targets = operations
        .iter()
        .map(|o| o.target.parse::<McpTargetId>())
        .collect::<Result<Vec<_>, _>>()?;
    Ok(lock_targets(state, targets))
}

pub(super) fn toggle(
    state: &AppState,
    id: &str,
    target: McpTargetId,
    enabled: bool,
) -> Result<(), AppError> {
    let operations = [BatchToggleOperation {
        id: id.to_owned(),
        target: target.as_str().into(),
        enabled,
        expected_identity: None,
    }];
    apply_operations(state, &operations).map(|_| ())
}

fn grokbuild_entry_has_implicit_http(raw_bytes: Option<&[u8]>, id: &str) -> bool {
    let Some(text) = raw_bytes.and_then(|bytes| std::str::from_utf8(bytes).ok()) else {
        return false;
    };
    let Ok(root) = toml::from_str::<toml::Table>(text) else {
        return false;
    };
    let Some(entry) = root
        .get("mcp_servers")
        .and_then(toml::Value::as_table)
        .and_then(|servers| servers.get(id))
        .and_then(toml::Value::as_table)
    else {
        return false;
    };
    entry.contains_key("url") && !entry.contains_key("type")
}

fn opencode_import_matches(comparable: &Value, live: &Value) -> bool {
    let stored_type = comparable
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("stdio");
    let live_type = live.get("type").and_then(Value::as_str).unwrap_or("stdio");
    if stored_type != live_type {
        return false;
    }
    let Ok(expected) = mcp::convert_to_opencode_format(comparable) else {
        return false;
    };
    let Ok(actual) = mcp::convert_to_opencode_format(live) else {
        return false;
    };
    expected == actual
}

fn hermes_import_matches(comparable: &Value, live: &Value) -> bool {
    let Some(obj) = comparable.as_object() else {
        return false;
    };
    let typ = obj.get("type").and_then(Value::as_str).unwrap_or("stdio");
    let mut projected = serde_json::Map::new();
    projected.insert("type".into(), Value::String(typ.to_owned()));
    match typ {
        "stdio" => {
            if let Some(command) = obj.get("command") {
                projected.insert("command".into(), command.clone());
            }
            if let Some(args) = obj
                .get("args")
                .filter(|value| value.as_array().is_some_and(|items| !items.is_empty()))
            {
                projected.insert("args".into(), args.clone());
            }
            if let Some(env) = obj
                .get("env")
                .filter(|value| value.as_object().is_some_and(|map| !map.is_empty()))
            {
                projected.insert("env".into(), env.clone());
            }
        }
        "http" | "sse" => {
            if let Some(url) = obj.get("url") {
                projected.insert("url".into(), url.clone());
            }
            if let Some(headers) = obj
                .get("headers")
                .filter(|value| value.as_object().is_some_and(|map| !map.is_empty()))
            {
                projected.insert("headers".into(), headers.clone());
            }
        }
        _ => return false,
    }
    mcp::server_specs_are_equivalent(&Value::Object(projected), live)
}

fn json_document_import_matches(comparable: &Value, live: &Value) -> bool {
    let Some(mut obj) = comparable.as_object().cloned() else {
        return false;
    };
    for key in [
        "source",
        "id",
        "name",
        "description",
        "tags",
        "homepage",
        "docs",
    ] {
        obj.remove(key);
    }
    mcp::server_specs_are_equivalent(&Value::Object(obj), live)
}

fn live_spec_matches(
    target: McpTargetId,
    stored: &Value,
    live: &Value,
    implicit_http: bool,
    raw_bytes: Option<&[u8]>,
    id: &str,
) -> bool {
    let mut comparable = stored.clone();
    let inferred_http = implicit_http
        || (target == McpTargetId::GrokBuild && grokbuild_entry_has_implicit_http(raw_bytes, id));
    if inferred_http && comparable.get("type").and_then(Value::as_str) == Some("sse") {
        comparable["type"] = Value::String("http".into());
    }
    if mcp::server_specs_are_equivalent(&comparable, live) {
        return true;
    }
    match target {
        McpTargetId::Gemini => mcp::gemini_import_matches(&comparable, live),
        McpTargetId::Codex => mcp::codex_import_matches(&comparable, live),
        McpTargetId::OpenCode => opencode_import_matches(&comparable, live),
        McpTargetId::Hermes => hermes_import_matches(&comparable, live),
        McpTargetId::WorkBuddy | McpTargetId::QoderWork | McpTargetId::TraeWork => {
            json_document_import_matches(&comparable, live)
        }
        McpTargetId::Claude | McpTargetId::GrokBuild => false,
    }
}

pub(crate) fn observe(
    state: &AppState,
    operations: &[BatchToggleOperation],
    preconfigure: bool,
) -> Result<crate::services::batch_toggle::Observation, AppError> {
    use crate::services::change_snapshot::config_write::proof;
    let mut view = crate::services::batch_toggle::Observation::default();
    let mut catalogs = HashMap::new();
    for op in operations {
        let target = op.target.parse::<McpTargetId>()?;
        let Some(server) = state.db.get_mcp_server(&op.id)? else {
            view.observe(false, true, None);
            continue;
        };
        let enabled = server.apps.is_enabled_for_target(&target);
        let mut drift = op
            .expected_identity
            .as_ref()
            .is_some_and(|e| !identity_matches(e, &server));
        if !preconfigure {
            if enabled != op.enabled && !mcp::target_ready_for_assignment(target)? {
                drift = true;
            }
            let path = mcp::live_config_path(target)?;
            if let std::collections::hash_map::Entry::Vacant(entry) = catalogs.entry(target) {
                let bytes = zeroize::Zeroizing::new(config::read_user_file(&path)?);
                let before = bytes.as_ref().map(|b| format!("{:x}", Sha256::digest(b)));
                let (catalog, implicit_http) = McpService::read_target(target)?;
                if *bytes != config::read_user_file(&path)? {
                    return Err(database_conflict());
                }
                view.files.insert(path.clone(), before);
                entry.insert((catalog, implicit_http, bytes));
            }
            let (catalog, implicit_http, bytes) = &catalogs[&target];
            let present = mcp::live_config_contains_id(target, &path, bytes.as_deref(), &op.id)?;
            drift |= match catalog.get(&op.id) {
                Some(live) => {
                    (live.apps.is_enabled_for_target(&target)
                        && mcp::source_server_is_enabled(&live.server))
                        != enabled
                        || !live_spec_matches(
                            target,
                            &server.server,
                            &live.server,
                            implicit_http.contains(&op.id),
                            bytes.as_deref(),
                            &op.id,
                        )
                }
                None => enabled || present,
            };
        }
        view.observe(enabled != op.enabled, drift, Some(proof(&server)?));
    }
    Ok(view)
}

pub(crate) fn apply_locked(
    state: &AppState,
    operations: &[BatchToggleOperation],
    expected: &BTreeMap<PathBuf, Option<String>>,
    publication: Option<(&str, &[bool])>,
) -> Result<Option<String>, AppError> {
    let operations = operations
        .iter()
        .map(|o| Ok((o.target.parse::<McpTargetId>()?, o)))
        .collect::<Result<Vec<_>, AppError>>()?;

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
            spec_digests: SpecDigests::new(),
        });
        assignment.before.insert(id.clone(), previous);
        assignment.after.insert(id.clone(), operation.enabled);
        assignment
            .spec_digests
            .insert(id.clone(), server_spec_digest(&server.server));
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
    let action = if projections.len() == 1 {
        "MCP 分配"
    } else {
        "MCP 批量分配"
    };
    let mut draft = SnapshotDraft::capture(
        "mcp_batch_assign",
        &format!("{names} 的 {action}（启用 {enable_count} 项，停用 {disable_count} 项）"),
        assignments
            .iter()
            .map(|item| item.target.as_str().into())
            .collect(),
        tracked_paths.clone(),
    )?;
    {
        for path in &tracked_paths {
            if draft.preimage_hash(path).as_ref() != expected.get(path) {
                return Err(database_conflict());
            }
        }
    }
    draft.add_affected_paths(&[database_path()]);
    let db_identity = crate::services::change_snapshot::business_database_identity(&state.db)?;
    let db_incarnation = state
        .db
        .get_setting(crate::database::Database::ROUTE_INCARNATION)?;
    // Before the flag transaction commits, the recorded flags are the known
    // postimage. A crash after SQLite commit requires the ordinary DB conflict check.
    let recovery: Vec<_> = assignments
        .iter()
        .map(|item| {
            json!({
                "target": item.target,
                "before": item.before,
                "after": item.before,
                "spec_digests": item.spec_digests,
            })
        })
        .collect();
    draft.stage_recovery(&json!({
        "kind": "mcpAssignment",
        "database_path": db_identity,
        "incarnation": db_incarnation,
        "assignments": recovery,
    }))?;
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
    match draft.publish_assignment(
        json!({
            "kind": "mcpAssignment",
            "database_path": db_identity,
            "incarnation": db_incarnation,
            "assignments": assignments,
        }),
        &expected,
        publication,
    ) {
        Ok(summary) => Ok(summary
            .filter(|item| item.can_undo)
            .map(|item| item.snapshot_id)),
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

struct Decoded {
    assignments: Vec<Assignment>,
    database_path: Option<String>,
    incarnation: Option<String>,
}

impl McpAssignmentDomain<'_> {
    fn decode(domain: &Value) -> Result<Decoded, AppError> {
        let database_path = match domain.get("database_path") {
            None | Some(Value::Null) => None,
            Some(Value::String(path)) => Some(path.clone()),
            Some(_) => return Err(invalid()),
        };
        let incarnation = match domain.get("incarnation") {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) => Some(value.clone()),
            Some(_) => return Err(invalid()),
        };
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
                    || (!item.spec_digests.is_empty()
                        && item.spec_digests.keys().ne(item.before.keys()))
            })
        {
            return Err(invalid());
        }
        Ok(Decoded {
            assignments,
            database_path,
            incarnation,
        })
    }

    fn verify_database_identity(&self, decoded: &Decoded) -> Result<(), AppError> {
        if let Some(recorded) = decoded.database_path.as_deref() {
            let active = crate::services::change_snapshot::business_database_identity(&self.0.db)?;
            if active != recorded {
                return Err(AppError::Conflict(
                    "快照所属数据库与当前数据库不一致，已拒绝撤销".into(),
                ));
            }
        }
        let active_incarnation = self
            .0
            .db
            .get_setting(crate::database::Database::ROUTE_INCARNATION)?;
        if active_incarnation != decoded.incarnation {
            return Err(AppError::Conflict(
                "快照所属数据库与当前数据库不一致，已拒绝撤销".into(),
            ));
        }
        Ok(())
    }

    fn read(&self, assignments: &[Assignment]) -> Result<Vec<(Flags, SpecDigests)>, AppError> {
        assignments
            .iter()
            .map(|item| {
                let mut flags = Flags::new();
                let mut digests = SpecDigests::new();
                for id in item.after.keys() {
                    let server = self
                        .0
                        .db
                        .get_mcp_server(id)?
                        .ok_or_else(database_conflict)?;
                    flags.insert(id.clone(), server.apps.is_enabled_for_target(&item.target));
                    digests.insert(id.clone(), server_spec_digest(&server.server));
                }
                Ok((flags, digests))
            })
            .collect()
    }

    fn flags_drifted(assignments: &[Assignment], observed: &[(Flags, SpecDigests)]) -> bool {
        assignments.len() != observed.len()
            || assignments
                .iter()
                .zip(observed)
                .any(|(item, (flags, _))| item.after != *flags)
    }

    fn has_unverified_reenable(assignments: &[Assignment]) -> bool {
        assignments.iter().any(|item| {
            item.before
                .iter()
                .any(|(id, &was_enabled)| was_enabled && !item.spec_digests.contains_key(id))
        })
    }

    fn spec_drifted(assignments: &[Assignment], observed: &[(Flags, SpecDigests)]) -> bool {
        assignments.len() != observed.len()
            || assignments
                .iter()
                .zip(observed)
                .any(|(item, (_, digests))| {
                    item.spec_digests
                        .iter()
                        .any(|(id, expected)| digests.get(id) != Some(expected))
                })
    }

    fn missing_spec_digest_error() -> AppError {
        AppError::Conflict(
            "旧快照缺少 MCP 服务器配置摘要，无法确认配置未变化，请核对配置后手动重新分配".into(),
        )
    }

    fn spec_drift_error() -> AppError {
        AppError::Conflict(
            "MCP 服务器配置在快照后已修改，无法直接撤销此快照，请重新检查配置后再分配".into(),
        )
    }
}

impl SnapshotDomain for McpAssignmentDomain<'_> {
    fn lock_for_undo(&self, domain: &Value) -> Result<Box<dyn std::any::Any>, AppError> {
        let decoded = Self::decode(domain)?;
        let locks = lock_targets(self.0, decoded.assignments.iter().map(|item| item.target));
        let ids = decoded
            .assignments
            .iter()
            .flat_map(|item| item.before.keys().map(String::as_str));
        if !crate::services::change_snapshot::pending_mcp_heads(&self.0.db, ids)?.is_empty() {
            return Err(AppError::Conflict(
                "服务更改尚未核对，请先检查变更历史。".into(),
            ));
        }
        Ok(Box::new(locks))
    }

    fn verify_database_binding(
        &self,
        domain: &Value,
        affected_paths: &[String],
    ) -> Result<(), AppError> {
        let decoded = Self::decode(domain)?;
        if decoded.database_path.is_none() {
            crate::services::change_snapshot::verify_legacy_database_identity(
                &self.0.db,
                affected_paths,
            )?;
        }
        self.verify_database_identity(&decoded)
    }

    fn already_restored(&self, domain: &Value) -> Result<bool, AppError> {
        let decoded = Self::decode(domain)?;
        self.verify_database_identity(&decoded)?;
        if Self::has_unverified_reenable(&decoded.assignments) {
            return Err(Self::missing_spec_digest_error());
        }
        let live = self.read(&decoded.assignments)?;
        Ok(!Self::spec_drifted(&decoded.assignments, &live)
            && decoded
                .assignments
                .iter()
                .zip(live)
                .all(|(entry, (flags, _))| entry.before == flags))
    }

    fn conflict_paths(&self, domain: &Value) -> Result<Vec<String>, AppError> {
        let decoded = Self::decode(domain)?;
        self.verify_database_identity(&decoded)?;
        if Self::has_unverified_reenable(&decoded.assignments) {
            return Err(Self::missing_spec_digest_error());
        }
        let drifted = match self.read(&decoded.assignments) {
            Ok(current) => {
                if Self::spec_drifted(&decoded.assignments, &current) {
                    return Err(Self::spec_drift_error());
                }
                Self::flags_drifted(&decoded.assignments, &current)
            }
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
        let decoded = Self::decode(domain)?;
        self.verify_database_identity(&decoded)?;
        if Self::has_unverified_reenable(&decoded.assignments) {
            return Err(Self::missing_spec_digest_error());
        }
        let observed = self.read(&decoded.assignments)?;
        if Self::spec_drifted(&decoded.assignments, &observed) {
            return Err(Self::spec_drift_error());
        }
        if Self::flags_drifted(&decoded.assignments, &observed)
            && !confirmed.contains(&config::display_user_path(&database_path()))
        {
            return Err(database_conflict());
        }
        let current: Vec<Flags> = observed.into_iter().map(|(flags, _)| flags).collect();
        Ok(json!(current))
    }

    fn restore(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let decoded = Self::decode(domain)?;
        self.verify_database_identity(&decoded)?;
        if Self::has_unverified_reenable(&decoded.assignments) {
            return Err(Self::missing_spec_digest_error());
        }
        let current: Vec<Flags> = serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        if current.len() != decoded.assignments.len() {
            return Err(invalid());
        }
        change_flags(
            self.0,
            decoded
                .assignments
                .iter()
                .zip(&current)
                .map(|(item, flags)| (item.target, flags, &item.before)),
        )
    }

    fn compensate(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let decoded = Self::decode(domain)?;
        self.verify_database_identity(&decoded)?;
        let current: Vec<Flags> = serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        if current.len() != decoded.assignments.len() {
            return Err(invalid());
        }
        let observed_flags: Vec<Flags> = self
            .read(&decoded.assignments)?
            .into_iter()
            .map(|(flags, _)| flags)
            .collect();
        if observed_flags == current {
            return Ok(());
        }
        change_flags(
            self.0,
            decoded
                .assignments
                .iter()
                .zip(&current)
                .map(|(item, flags)| (item.target, &item.before, flags)),
        )
    }
}
