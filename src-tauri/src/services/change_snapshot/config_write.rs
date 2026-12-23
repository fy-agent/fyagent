//! Native preview and guarded transaction for one MCP definition or prompt.
//! Previews carry a process-bound proof, while durable receipts survive restart.
#[path = "config_review.rs"]
mod review;
use super::{
    business_database_identity, config, digest, error,
    receipts::{self, ItemState, OperationReceipt, OperationResult, TargetReceipt, WriteRequest},
    transaction_lock, AppError, ChangeSnapshotSummary, SnapshotDomain, SnapshotDraft,
};
use crate::{
    app_config::{AppType, McpServer, McpTargetId},
    database::{dao::mcp::McpImage as McpRow, Database},
    mcp,
    prompt::Prompt,
    prompt_files::prompt_file_path,
    services::{database_restore, prompt, McpService, PromptService},
    store::AppState,
};
pub(crate) use review::{
    check_preference_undo, keep_interrupted_config, preview_interrupted_config,
};
use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{any::Any, collections::BTreeMap, path::PathBuf, sync::LazyLock};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct McpEditorBaseline {
    original: McpServer,
    retain_only: Vec<McpTargetId>,
}

impl McpEditorBaseline {
    fn check(&self, previous: Option<&McpServer>, next: &McpServer) -> Result<(), AppError> {
        if self.original.id != next.id
            || json!(previous) != json!(self.original)
            || self.retain_only.iter().any(|target| {
                !self.original.apps.is_enabled_for_target(target)
                    || !next.apps.is_enabled_for_target(target)
            })
        {
            return Err(AppError::Conflict("服务已改变，请重新核对。".into()));
        }
        Ok(())
    }
}

fn editor_installed(state: &AppState, target: McpTargetId) -> bool {
    use crate::services::external_agents::AgentCatalogId as Agent;
    let agent = match target {
        McpTargetId::Claude => Agent::ClaudeCode,
        McpTargetId::Codex => Agent::Codex,
        McpTargetId::GrokBuild => Agent::GrokBuild,
        McpTargetId::OpenCode => Agent::OpenCode,
        McpTargetId::WorkBuddy => Agent::WorkBuddy,
        McpTargetId::QoderWork => Agent::QoderWork,
        McpTargetId::TraeWork => Agent::TraeWork,
        McpTargetId::Gemini | McpTargetId::Hermes => return false,
    };
    crate::agent_install::configuration_target_installed(agent, state)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "targetId", deny_unknown_fields)]
pub(crate) enum UserConfigWrite {
    #[serde(rename = "mcp.upsert")]
    McpUpsert {
        server: McpServer,
        #[serde(default, rename = "createOnly")]
        create_only: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<Box<McpEditorBaseline>>,
    },
    #[serde(rename = "mcp.delete")]
    McpDelete { id: String },
    #[serde(rename = "prompt.upsert")]
    PromptUpsert {
        app: AppType,
        id: String,
        prompt: Prompt,
    },
    #[serde(rename = "prompt.delete")]
    PromptDelete { app: AppType, id: String },
    #[serde(rename = "prompt.enable")]
    PromptEnable { app: AppType, id: String },
}

#[derive(Clone, Serialize, Deserialize)]
enum Image {
    Mcp {
        id: String,
        row: Box<McpRow>,
    },
    Prompts {
        app: AppType,
        enabled_set: bool,
        rows: BTreeMap<String, Option<Prompt>>,
    },
}

fn invalid() -> AppError {
    error("snapshot_image_invalid")
}

impl Image {
    fn contains_authorization(&self) -> bool {
        use super::private_image::rotating;
        fn nested(value: &Value) -> bool {
            match value {
                Value::String(value) => rotating(value.as_bytes()),
                Value::Array(values) => values.iter().any(nested),
                Value::Object(fields) => fields
                    .iter()
                    .any(|(name, value)| rotating(name.as_bytes()) || nested(value)),
                _ => false,
            }
        }
        let image = json!(self);
        // Inspect decoded prompt contents as well as the serialized envelope.
        // Escaped authorization lines must not become recoverable after undo.
        nested(&image) || rotating(Zeroizing::new(image.to_string()).as_bytes())
    }

    fn read(&self, db: &Database) -> Result<Self, AppError> {
        let mut result = self.clone();
        match &mut result {
            Self::Mcp { id, row } => **row = db.mcp_image(id)?,
            Self::Prompts {
                app,
                enabled_set,
                rows,
            } => {
                let current = db.get_prompts(app.as_str())?;
                if *enabled_set
                    && current
                        .values()
                        .any(|p| p.enabled && !rows.contains_key(&p.id))
                {
                    return Err(AppError::Conflict("提示词库".into()));
                }
                for (id, row) in rows {
                    *row = current.get(id).cloned();
                }
            }
        }
        Ok(result)
    }

    fn swap(&self, db: &Database, next: &Self, create_only: bool) -> Result<(), AppError> {
        match (self, next) {
            (
                Self::Mcp { id, row },
                Self::Mcp {
                    id: next_id,
                    row: after,
                },
            ) if id == next_id => db.swap_mcp_image(id, row, after, create_only),
            (
                Self::Prompts {
                    app,
                    enabled_set,
                    rows,
                },
                Self::Prompts {
                    app: next_app,
                    rows: after,
                    ..
                },
            ) if app == next_app => db.swap_prompt_rows(app.as_str(), *enabled_set, rows, after),
            _ => Err(invalid()),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Change {
    kind: String,
    database: String,
    incarnation: Option<String>,
    before: Image,
    after_digest: String,
    targets: Vec<McpTargetId>,
    paths: Vec<PathBuf>,
}

struct Plan {
    head: super::config_head::Baseline,
    record: Change,
    checked_files: BTreeMap<PathBuf, Option<String>>,
    after: Image,
    summary: &'static str,
    apps: Vec<String>,
}

impl Plan {
    fn summary(&self) -> String {
        match (&self.record.before, &self.after) {
            (Image::Mcp { row: before, .. }, Image::Mcp { row: after, .. }) => {
                let (Some(old), Some(new)) = (&before.0, &after.0) else {
                    return self.summary.to_owned();
                };
                let mut fields = Vec::new();
                if old.server != new.server {
                    fields.push("连接配置".to_owned());
                }
                if json!(old.apps) != json!(new.apps) {
                    let previous = old.apps.enabled_targets().len();
                    let current = new.apps.enabled_targets().len();
                    fields.push(if previous == current {
                        "启用范围".into()
                    } else {
                        format!("启用的应用从 {previous} 个变为 {current} 个")
                    });
                }
                if old.name != new.name
                    || old.homepage != new.homepage
                    || old.docs != new.docs
                    || old.tags != new.tags
                    || old.description != new.description
                {
                    fields.push("服务信息".into());
                }
                format!("修改 MCP 服务，{}", fields.join("、"))
            }
            (Image::Prompts { rows: old, .. }, Image::Prompts { rows: next, .. }) => {
                let content = old.iter().any(|(id, p)| {
                    p.as_ref()
                        .zip(next[id].as_ref())
                        .is_some_and(|(a, b)| a.content != b.content)
                });
                if content {
                    format!("{}，正文已更新", self.summary)
                } else {
                    self.summary.to_owned()
                }
            }
            _ => self.summary.to_owned(),
        }
    }
}

fn hash(image: &Image) -> Result<String, AppError> {
    let body = Zeroizing::new(serde_json::to_vec(image).map_err(|_| invalid())?);
    digest(Some(&body)).ok_or_else(invalid)
}

fn lock(state: &AppState, is_mcp: bool) -> Result<Box<dyn Any>, AppError> {
    let resource: Box<dyn Any> = if is_mcp {
        Box::new(McpService::lock_all_targets(state))
    } else {
        Box::new(prompt::prompt_mutation_lock())
    };
    let restore = database_restore::restore_mutex()
        .try_lock()
        .map_err(|_| AppError::Message("数据库正在恢复，请稍后重试。".into()))?;
    Ok(Box::new((resource, restore)))
}

pub(crate) fn proof(value: impl Serialize) -> Result<String, AppError> {
    static KEY: LazyLock<hmac::Key> = LazyLock::new(|| {
        let seed = Zeroizing::new([*Uuid::new_v4().as_bytes(), *Uuid::new_v4().as_bytes()]);
        hmac::Key::new(hmac::HMAC_SHA256, seed.as_flattened())
    });
    let encoded = Zeroizing::new(serde_json::to_vec(&value).map_err(|_| invalid())?);
    digest(Some(hmac::sign(&KEY, &encoded).as_ref())).ok_or_else(invalid)
}

// The legacy API reports failure if a later target cannot be cleaned,
// but keeps the successful prefix disabled for a retry. Capture that prefix
// as one checked change. Versioned deletes keep their all-or-nothing preview.
fn project_legacy_delete(plan: &mut Plan, draft: &SnapshotDraft) -> Result<bool, AppError> {
    let Image::Mcp { id, row } = &plan.record.before else {
        return Err(invalid());
    };
    let server = row.0.as_ref().ok_or_else(invalid)?;
    let mut remaining = server.clone();
    for (index, target) in plan.record.targets.iter().enumerate() {
        if let Err(error) =
            McpService::commit_snapshot(server, std::slice::from_ref(target), false, draft, || {
                Ok(())
            })
        {
            if index == 0 {
                return Err(error);
            }
            plan.after = Image::Mcp {
                id: id.clone(),
                row: Box::new(McpRow(Some(remaining), row.1.clone(), row.2.clone())),
            };
            plan.record.after_digest = hash(&plan.after)?;
            draft.checkpoint_domain(&json!(plan.record))?;
            return Ok(true);
        }
        remaining.apps.set_enabled_for_target(target, false);
    }
    Ok(false)
}

fn rollback_projected(draft: &mut SnapshotDraft, paths: &[PathBuf]) -> Result<(), AppError> {
    let mut expected = Vec::new();
    let mut unknown = false;
    for path in paths {
        match config::file_mutation_expected_hash(path) {
            Ok(Some(post)) => expected.push((path.clone(), post)),
            Ok(None) => (),
            Err(_) => unknown = true,
        }
    }
    draft.rollback_expected_in_place(&expected)?;
    if unknown {
        draft.preserve_staged();
        return Err(error("snapshot_compensation_incomplete"));
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    static EXIT_AFTER_CONFIG_STAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static STOP_AFTER_CONFIG_STAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

const COMPENSATED: &str = "snapshot_config_compensated";

// Keep both the checkpoint and the original pending receipt on any unknown
// read, changed database generation, or incomplete compensation. Only an
// exact readback authorizes the atomic unwritten result and stage cleanup.
fn verified_rollback(
    state: &AppState,
    write: &WriteRequest,
    change: &Change,
    draft: &mut SnapshotDraft,
    err: AppError,
) -> AppError {
    let conflict = matches!(&err, AppError::Conflict(_));
    let status = if conflict {
        ItemState::Conflict
    } else {
        ItemState::Failed
    };
    let result = super::as_user(|| {
        if !draft.pending
            || state.db.get_setting(Database::ROUTE_INCARNATION)? != change.incarnation
            || business_database_identity(&state.db)? != change.database
            || json!(change.before.read(&state.db)?) != json!(change.before)
        {
            return Err(invalid());
        }
        for path in &change.paths {
            let bytes = Zeroizing::new(config::read_user_file(path)?);
            if Some(digest(bytes.as_deref())) != draft.preimage_hash(path) {
                return Err(invalid());
            }
        }
        let db = super::storage::writer(&draft._lease)?;
        let snapshot = &draft.info.snapshot_id;
        draft
            .config
            .as_ref()
            .ok_or_else(invalid)?
            .finish(&db, &draft.cipher, snapshot, None)?;
        super::operation_journal::finish_config(
            &db,
            &draft.cipher,
            &write.operation_id,
            status,
            None,
        )?;
        if db.execute("DELETE FROM history WHERE id=? AND published=2", [snapshot])? != 1 {
            return Err(invalid());
        }
        db.execute_batch("COMMIT")?;
        Ok(())
    });
    draft.preserve_staged();
    if result.is_err() {
        return error("snapshot_compensation_incomplete");
    }
    if conflict {
        err
    } else {
        error(COMPENSATED)
    }
}

const PARTIAL_DELETE: &str = "已停用部分应用，其他应用清理失败。请检查剩余配置后重试删除。";

pub(crate) fn check_mcp_write(db: &Database, id: &str) -> Result<(), AppError> {
    super::config_head::Baseline::load(&business_database_identity(db)?, "mcp", id)?;
    Ok(())
}

pub(crate) fn preview_user_config_write(
    state: &AppState,
    request: UserConfigWrite,
) -> Result<WriteRequest, AppError> {
    let _guard = lock(state, request.is_mcp())?;
    request.check_pending_assignment(state)?;
    let plan = request.plan(state)?;
    request.preview(
        &plan,
        Uuid::new_v4().to_string(),
        Uuid::new_v4().to_string(),
        None,
    )
}

impl UserConfigWrite {
    fn check_pending_assignment(&self, state: &AppState) -> Result<(), AppError> {
        let id = match self {
            Self::McpUpsert { server, .. } => &server.id,
            Self::McpDelete { id } => id,
            _ => return Ok(()),
        };
        crate::services::batch_toggle::recorded::AssignmentTarget::Definition(id)
            .check(&state.db, None)
    }

    fn target(&self) -> &'static str {
        match self {
            Self::McpUpsert { .. } => "mcp.upsert",
            Self::McpDelete { .. } => "mcp.delete",
            Self::PromptUpsert { .. } => "prompt.upsert",
            Self::PromptDelete { .. } => "prompt.delete",
            Self::PromptEnable { .. } => "prompt.enable",
        }
    }

    fn is_mcp(&self) -> bool {
        matches!(self, Self::McpUpsert { .. } | Self::McpDelete { .. })
    }

    fn preview(
        &self,
        plan: &Plan,
        operation_id: String,
        preview_id: String,
        draft: Option<&SnapshotDraft>,
    ) -> Result<WriteRequest, AppError> {
        let mut files = Vec::new();
        for path in &plan.record.paths {
            let actual = if let Some(draft) = draft {
                draft.preimage_hash(path).ok_or_else(invalid)?
            } else {
                let bytes = Zeroizing::new(config::read_user_file(path)?);
                digest(bytes.as_deref())
            };
            if plan
                .checked_files
                .get(path)
                .is_some_and(|old| old != &actual)
            {
                return Err(AppError::Conflict("目标配置已改变，请重新核对。".into()));
            }
            files.push(actual);
        }
        let expected_revision = proof(("revision", &plan.head.previous, &plan.record, files))?;
        let request_digest = proof((
            "configWrite",
            self,
            &operation_id,
            &preview_id,
            &expected_revision,
        ))?;
        Ok(WriteRequest {
            operation_id,
            preview_id,
            request_digest,
            expected_revision,
            target_id: self.target().into(),
        })
    }

    fn plan(&self, state: &AppState) -> Result<Plan, AppError> {
        let db = &state.db;
        let database = business_database_identity(db)?;
        let (domain, key) = match self {
            Self::McpUpsert { server, .. } => ("mcp", server.id.as_str()),
            Self::McpDelete { id } => ("mcp", id.as_str()),
            Self::PromptUpsert { app, .. }
            | Self::PromptDelete { app, .. }
            | Self::PromptEnable { app, .. } => ("prompt", app.as_str()),
        };
        let head = super::config_head::Baseline::load(&database, domain, key)?;
        let mut targets = Vec::new();
        let mut paths = Vec::new();
        let mut checked_files = BTreeMap::new();
        let mut apps = Vec::new();
        let (before, after, summary) = match self {
            Self::McpUpsert { .. } | Self::McpDelete { .. } => {
                let (id, next) = match self {
                    Self::McpUpsert { server, .. } => {
                        mcp::validate_server_spec(&server.server)?;
                        (&server.id, Some(server.clone()))
                    }
                    Self::McpDelete { id } => (id, None),
                    _ => unreachable!(),
                };
                let row = db.mcp_image(id)?;
                let (creating, baseline) = match self {
                    Self::McpUpsert {
                        server,
                        create_only: true,
                        expected: None,
                    } => {
                        db.check_new_mcp_server(server)?;
                        (true, None)
                    }
                    Self::McpUpsert {
                        create_only: true, ..
                    } => return Err(invalid()),
                    Self::McpUpsert {
                        server,
                        expected: Some(expected),
                        ..
                    } => {
                        expected.check(row.0.as_ref(), server)?;
                        (false, Some(expected.as_ref()))
                    }
                    _ => (false, None),
                };
                let summary = match (&row.0, &next) {
                    (_, None) => "删除 MCP 服务",
                    (None, _) => "新增 MCP 服务",
                    _ => "修改 MCP 服务配置或启用范围",
                };
                for target in McpTargetId::all() {
                    let enabled = |server: &McpServer| server.apps.is_enabled_for_target(&target);
                    let previous = row.0.as_ref().is_some_and(enabled);
                    let desired = next.as_ref().is_some_and(enabled);
                    if !previous && !desired {
                        continue;
                    }
                    if baseline.is_some_and(|b| b.retain_only.contains(&target)) {
                        continue;
                    }
                    let editor = creating || baseline.is_some();
                    if (desired || (previous && editor))
                        && (!mcp::target_ready_for_assignment(target)?
                            || (editor && !editor_installed(state, target)))
                    {
                        // Keeping a historical library association is not
                        // permission to recreate an absent client directory.
                        if !editor && previous && desired {
                            continue;
                        }
                        return Err(AppError::Conflict(
                            "目标软件还未就绪。请先只保存服务，或在分配时选择仅保存预配置。".into(),
                        ));
                    }
                    if previous || desired {
                        targets.push(target);
                        apps.push(target.as_str().to_owned());
                        let path = mcp::live_config_path(target)?;
                        if editor {
                            let before = Zeroizing::new(config::read_user_file(&path)?);
                            let present =
                                mcp::live_config_contains_id(target, &path, before.as_deref(), id)?;
                            let owned = if previous && present {
                                McpService::live_definition_matches(
                                    target,
                                    row.0.as_ref().ok_or_else(invalid)?,
                                )?
                            } else {
                                !previous && !present
                            };
                            if !owned || *before != config::read_user_file(&path)? {
                                return Err(AppError::Conflict(
                                    "目标服务已改变或存在同名服务，请先核对。".into(),
                                ));
                            }
                            checked_files.insert(path.clone(), digest(before.as_deref()));
                        }
                        paths.push(path);
                    }
                }
                let preferences = if row.0.is_some() && next.is_some() {
                    row.2.clone()
                } else {
                    BTreeMap::new()
                };
                let sources = if next.is_some() || row.0.is_none() {
                    row.1.clone()
                } else {
                    None
                };
                (
                    Image::Mcp {
                        id: id.clone(),
                        row: Box::new(row),
                    },
                    Image::Mcp {
                        id: id.clone(),
                        row: Box::new(McpRow(next, sources, preferences)),
                    },
                    summary,
                )
            }
            Self::PromptUpsert { app, id, .. }
            | Self::PromptDelete { app, id }
            | Self::PromptEnable { app, id } => {
                apps.push(app.as_str().to_owned());
                let all = db.get_prompts(app.as_str())?;
                let old = all.get(id);
                let active = old.is_some_and(|p| p.enabled);
                let next = match self {
                    Self::PromptUpsert { prompt, .. } => {
                        if id != &prompt.id {
                            return Err(AppError::InvalidInput(
                                "提示词条目已变化，请刷新后重试。".into(),
                            ));
                        }
                        let mut p = prompt.clone();
                        if let Some(saved) = old {
                            let time = p.updated_at;
                            p.updated_at = saved.updated_at;
                            if json!(p) != json!(saved) {
                                p.updated_at = time;
                            }
                        }
                        Some(p)
                    }
                    Self::PromptEnable { .. } => {
                        let mut p = old
                            .cloned()
                            .ok_or_else(|| AppError::InvalidInput("提示词不存在".into()))?;
                        p.enabled = true;
                        Some(p)
                    }
                    Self::PromptDelete { .. } => {
                        if active {
                            return Err(AppError::InvalidInput("无法删除已启用的提示词".into()));
                        }
                        None
                    }
                    _ => unreachable!(),
                };
                let enabling = next.as_ref().is_some_and(|p| p.enabled);
                let enabled_set = active || enabling;
                let summary = match (old, &next) {
                    (_, None) => "删除提示词",
                    (None, _) if enabling => "新增并启用提示词",
                    (None, _) => "新增提示词",
                    _ if active && !enabling => "停用提示词",
                    _ if !active && enabling => "切换启用的提示词",
                    _ => "修改提示词",
                };
                let mut rows = BTreeMap::from([(id.clone(), old.cloned())]);
                if enabled_set {
                    for p in all.values().filter(|p| p.enabled) {
                        rows.insert(p.id.clone(), Some(p.clone()));
                    }
                    if enabling || rows.len() == 1 {
                        paths.push(prompt_file_path(app)?);
                    }
                }
                let before = Image::Prompts {
                    app: app.clone(),
                    enabled_set,
                    rows: rows.clone(),
                };
                if enabling && (!active || matches!(self, Self::PromptEnable { .. })) {
                    for p in rows.values_mut().flatten() {
                        p.enabled = false;
                    }
                }
                rows.insert(id.clone(), next);
                (
                    before,
                    Image::Prompts {
                        app: app.clone(),
                        enabled_set,
                        rows,
                    },
                    summary,
                )
            }
        };
        let record = Change {
            kind: "configWrite".into(),
            database,
            incarnation: db.get_setting(Database::ROUTE_INCARNATION)?,
            before,
            after_digest: hash(&after)?,
            targets,
            paths,
        };
        Ok(Plan {
            head,
            record,
            checked_files,
            after,
            summary,
            apps,
        })
    }

    pub(crate) fn apply(
        &self,
        state: &AppState,
        write: Option<&WriteRequest>,
    ) -> Result<Option<ChangeSnapshotSummary>, AppError> {
        if self.is_mcp() {
            // The active profile may belong to someone other than the elevated
            // process. Use the same identity for planning, atomic replacement,
            // post-write checks and compensation, with no async thread hop.
            return super::as_user(|| self.apply_in_profile(state, write));
        }
        self.apply_in_profile(state, write)
    }

    fn apply_in_profile(
        &self,
        state: &AppState,
        write: Option<&WriteRequest>,
    ) -> Result<Option<ChangeSnapshotSummary>, AppError> {
        #[cfg(test)]
        if !self.is_mcp() {
            prompt::before_prompt_lock();
        }
        let _assignment = self
            .is_mcp()
            .then(super::assignment_lease)
            .transpose()
            .map_err(|err| {
                if matches!(&err, AppError::Io { source, .. } if super::storage::lease_busy(source))
                {
                    AppError::Conflict("正在更新分配，请稍后重新核对。".into())
                } else {
                    err
                }
            })?;
        let _guard = transaction_lock()?;
        let _domain = lock(state, self.is_mcp())?;
        self.check_pending_assignment(state)?;
        let mut plan = self.plan(state)?;
        let change = &plan.record;
        let verify = |draft: Option<&SnapshotDraft>| -> Result<(), AppError> {
            if let Some(draft) = draft {
                for (path, expected) in &plan.checked_files {
                    if draft.preimage_hash(path).as_ref() != Some(expected) {
                        return Err(AppError::Conflict("目标配置已改变，请重新核对。".into()));
                    }
                }
            }
            if let Some(write) = write {
                let current = self.preview(
                    &plan,
                    write.operation_id.clone(),
                    write.preview_id.clone(),
                    draft,
                )?;
                if current.request_digest != write.request_digest
                    || current.expected_revision != write.expected_revision
                    || current.target_id != write.target_id
                {
                    return Err(AppError::Conflict("预览已失效，请刷新后重试。".into()));
                }
            }
            Ok(())
        };
        verify(None)?;
        if json!(change.before) == json!(plan.after) {
            return Ok(None);
        }
        let mut draft = SnapshotDraft::capture(
            self.target(),
            &plan.summary(),
            plan.apps.clone(),
            change.paths.clone(),
        )?;
        verify(Some(&draft))?;
        draft.info.can_undo &=
            !change.before.contains_authorization() && !plan.after.contains_authorization();
        draft.add_affected_paths(&[PathBuf::from(&change.database)]);
        draft.config = Some(plan.head.checkpoint(
            write.map(|w| w.operation_id.as_str()),
            review::evidence(change, &draft, &state.db)?,
        ));
        if let Err(err) = draft.stage_recovery(&json!(change)) {
            draft.config = None;
            return Err(err);
        }
        #[cfg(test)]
        if EXIT_AFTER_CONFIG_STAGE.replace(false) {
            std::process::exit(86);
        }
        #[cfg(test)]
        if STOP_AFTER_CONFIG_STAGE.replace(false) {
            draft.preserve_staged();
            receipts::LOSE_CONFIG_RESULT.set(true);
            return Err(error("injected_shutdown_after_staging"));
        }
        let _scope = config::file_mutation_scope();
        let legacy_delete = write.is_none() && matches!(self, Self::McpDelete { .. });
        let partial = if legacy_delete {
            match project_legacy_delete(&mut plan, &draft) {
                Ok(partial) => partial,
                Err(err) => {
                    rollback_projected(&mut draft, &plan.record.paths)?;
                    return Err(err);
                }
            }
        } else {
            false
        };
        if partial {
            draft.info.summary = "仅停用部分应用，MCP 服务仍保留".into();
        }
        let change = &plan.record;
        let document = json!(change);
        let commit = || {
            if let Self::McpUpsert {
                server,
                expected,
                create_only,
            } = self
            {
                for target in &change.targets {
                    let editor = *create_only || expected.is_some();
                    if (editor && !editor_installed(state, *target))
                        || ((editor || server.apps.is_enabled_for_target(target))
                            && !mcp::target_ready_for_assignment(*target)?)
                    {
                        return Err(AppError::Conflict(
                            "目标软件的安装状态已变化，请刷新后再试。".into(),
                        ));
                    }
                }
            }
            // Checkpoint each writer receipt before SQLite can commit. A crash
            // after this commit can be reconciled against the staged hashes.
            for path in &change.paths {
                let base = draft.preimage_hash(path).ok_or_else(invalid)?;
                let expected =
                    config::file_mutation_expected_hash(path)?.unwrap_or_else(|| base.clone());
                let current = Zeroizing::new(config::read_user_file(path)?);
                if digest(current.as_deref()) != expected {
                    return Err(AppError::Conflict(config::display_user_path(path)));
                }
                if expected != base {
                    draft.checkpoint_file(path, expected.as_deref())?;
                }
            }
            if state.db.get_setting(Database::ROUTE_INCARNATION)? != change.incarnation {
                return Err(AppError::Conflict("配置库".into()));
            }
            change.before.swap(
                &state.db,
                &plan.after,
                matches!(
                    self,
                    Self::McpUpsert {
                        create_only: true,
                        ..
                    }
                ),
            )
        };
        let result = match (&change.before, &plan.after) {
            (Image::Mcp { .. }, _) if legacy_delete => commit(),
            (Image::Mcp { row, .. }, Image::Mcp { row: next, .. }) => {
                let server = next.0.as_ref().or(row.0.as_ref()).ok_or_else(invalid)?;
                McpService::commit_snapshot(
                    server,
                    &change.targets,
                    next.0.is_some(),
                    &draft,
                    commit,
                )
            }
            (Image::Prompts { app, rows, .. }, Image::Prompts { rows: after, .. })
                if !change.paths.is_empty() =>
            {
                let id = match self {
                    Self::PromptUpsert { id, .. } | Self::PromptEnable { id, .. } => id,
                    _ => return Err(invalid()),
                };
                let path = &change.paths[0];
                let live = draft.before.get(path).ok_or_else(invalid)?.as_deref();
                PromptService::commit_snapshot(
                    state,
                    app,
                    path,
                    live,
                    rows[id].as_ref(),
                    after[id].as_ref().ok_or_else(invalid)?,
                    commit,
                )
            }
            (Image::Prompts { .. }, Image::Prompts { .. }) => commit(),
            _ => return Err(invalid()),
        };
        if let Err(err) = result {
            if legacy_delete {
                rollback_projected(&mut draft, &change.paths)?;
            }
            if let Some(write) = write {
                return Err(verified_rollback(state, write, change, &mut draft, err));
            }
            if change.paths.iter().any(|p| {
                config::read_user_file(p).map_or(true, |bytes| {
                    Some(digest(bytes.as_deref())) != draft.preimage_hash(p)
                })
            }) {
                draft.preserve_staged();
            }
            return Err(err);
        }
        // SQLite performed a checked read inside the transaction. Verify the
        // committed image again before publishing the encrypted preimage.
        let verified = change.before.read(&state.db).and_then(|image| {
            if hash(&image)? == change.after_digest {
                Ok(())
            } else {
                Err(AppError::Conflict("配置库".into()))
            }
        });
        let result = match verified {
            Ok(()) => draft.publish(document),
            Err(err) => rollback_projected(&mut draft, &change.paths).and(Err(err)),
        };
        if result.is_err() && plan.after.swap(&state.db, &change.before, false).is_err() {
            draft.preserve_staged();
            return Err(error("snapshot_compensation_incomplete"));
        }
        match (result, write) {
            (Err(err), Some(write)) => {
                Err(verified_rollback(state, write, change, &mut draft, err))
            }
            (Ok(_), _) if partial => Err(AppError::Message(PARTIAL_DELETE.into())),
            (result, _) => result,
        }
    }

    pub(crate) fn execute(
        &self,
        state: &AppState,
        write: &WriteRequest,
    ) -> Result<OperationReceipt, TargetReceipt> {
        receipts::execute_recorded(write, self.target(), &[self], || {
            let result = match self.apply(state, Some(write)) {
                Ok(Some(summary)) => {
                    let mut outcome = OperationResult::uniform(1, ItemState::Confirmed);
                    if summary.can_undo {
                        outcome.items[0].snapshot_id = Some(summary.snapshot_id.clone());
                        outcome.snapshot_id = Some(summary.snapshot_id);
                    }
                    return Ok(outcome);
                }
                Ok(None) => ItemState::Unchanged,
                Err(AppError::Conflict(_)) => ItemState::Conflict,
                Err(AppError::Config(code)) if code == COMPENSATED => ItemState::Failed,
                Err(AppError::InvalidInput(_) | AppError::McpValidation(_)) => ItemState::Failed,
                Err(_) => ItemState::PendingVerification,
            };
            Ok(OperationResult::uniform(1, result))
        })
    }

    pub(crate) async fn command(
        self,
        state: &AppState,
        write: Option<WriteRequest>,
    ) -> Result<Value, String> {
        let state = state.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if let Some(write) = write {
                self.execute(&state, &write)
                    .map(|reply| json!(reply))
                    .map_err(|failed| failed.reason.to_owned())
            } else {
                self.apply(&state, None)
                    .map(|snapshot| {
                        if matches!(self, Self::McpDelete { .. }) {
                            json!(snapshot.is_some())
                        } else {
                            Value::Null
                        }
                    })
                    .map_err(|error| match error {
                        AppError::Message(text) if text == PARTIAL_DELETE => text,
                        _ => "无法确认配置是否已更新。请刷新后核对。".to_string(),
                    })
            }
        })
        .await
        .map_err(|_| "无法确认配置是否已更新。请刷新后核对。".to_string())?
    }
}

pub(crate) struct ConfigWriteDomain<'a>(pub &'a AppState);

fn decode(record: &Value) -> Result<Change, AppError> {
    serde_json::from_value(record.clone()).map_err(|_| invalid())
}
// File equality cannot identify the owner of a later edit. Prompt drafts
// may be database-only, and separate drafts in one app are independent.
pub(super) fn newer_owner(
    db: &rusqlite::Connection,
    cipher: &super::private_image::Cipher,
    id: &str,
    document: &Value,
) -> Result<Option<String>, AppError> {
    let original = decode(document)?;
    let mut query = db.prepare(
        "SELECT id, domain, action FROM history
         WHERE seq > (SELECT seq FROM history WHERE id = ?)
           AND published IN (1,2) AND undone IS NULL
           AND action IN ('mcp.upsert','mcp.delete','prompt.upsert','prompt.enable','prompt.delete')",
    )?;
    let mut rows = query.query([id])?;
    while let Some(row) = rows.next()? {
        let action: String = row.get(2)?;
        if action.starts_with("mcp.") != matches!(&original.before, Image::Mcp { .. }) {
            continue;
        }
        let encoded: String = row.get(1)?;
        let overlap = if super::private_image::available(&encoded) {
            let next = decode(&cipher.open_domain(&row.get::<_, String>(0)?, &encoded)?)?;
            if original.database != next.database || original.incarnation != next.incarnation {
                continue;
            }
            match (&original.before, &next.before) {
                (Image::Mcp { id, .. }, Image::Mcp { id: other, .. }) => id == other,
                (
                    Image::Prompts { app, rows, .. },
                    Image::Prompts {
                        app: other,
                        rows: later,
                        ..
                    },
                ) => app == other && rows.keys().any(|key| later.contains_key(key)),
                _ => return Err(invalid()),
            }
        } else {
            review::overlaps(db, cipher, &row.get::<_, String>(0)?, &original)?
        };
        if overlap {
            return Ok(Some(config::display_user_path(&PathBuf::from(
                &original.database,
            ))));
        }
    }
    Ok(None)
}

impl SnapshotDomain for ConfigWriteDomain<'_> {
    fn lock_for_undo(&self, record: &Value) -> Result<Box<dyn Any>, AppError> {
        lock(self.0, matches!(decode(record)?.before, Image::Mcp { .. }))
    }

    fn verify_database_binding(
        &self,
        record: &Value,
        _affected_paths: &[String],
    ) -> Result<(), AppError> {
        let change = decode(record)?;
        let db = &self.0.db;
        if business_database_identity(db)? != change.database
            || db.get_setting(Database::ROUTE_INCARNATION)? != change.incarnation
        {
            return Err(AppError::Conflict(
                "快照所属数据库与当前数据库不一致，已拒绝撤销".into(),
            ));
        }
        Ok(())
    }

    fn already_restored(&self, record: &Value) -> Result<bool, AppError> {
        self.verify_database_binding(record, &[])?;
        let change = decode(record)?;
        Ok(json!(change.before.read(&self.0.db)?) == json!(change.before))
    }

    fn preflight(&self, record: &Value, _confirmed: &[String]) -> Result<Value, AppError> {
        let change = decode(record)?;
        let db = &self.0.db;
        let paths = match &change.before {
            Image::Mcp { .. } => change
                .targets
                .iter()
                .copied()
                .map(mcp::live_config_path)
                .collect::<Result<Vec<_>, _>>()?,
            Image::Prompts { app, .. } if !change.paths.is_empty() => vec![prompt_file_path(app)?],
            Image::Prompts { .. } => vec![],
        };
        let current = change.before.read(db)?;
        if business_database_identity(db)? != change.database
            || db.get_setting(Database::ROUTE_INCARNATION)? != change.incarnation
            || paths != change.paths
            || hash(&current)? != change.after_digest
        {
            return Err(AppError::Conflict(config::display_user_path(
                &PathBuf::from(&change.database),
            )));
        }
        Ok(json!(current))
    }

    fn restore(&self, record: &Value, current: &Value) -> Result<(), AppError> {
        let current: Image = serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        let before = decode(record)?.before;
        current.swap(&self.0.db, &before, false)?;
        if json!(before.read(&self.0.db)?) != json!(before) {
            return Err(error("snapshot_readback_mismatch"));
        }
        Ok(())
    }

    fn compensate(&self, record: &Value, current: &Value) -> Result<(), AppError> {
        let before = decode(record)?.before;
        if json!(before.read(&self.0.db)?) == *current {
            return Ok(());
        }
        before.swap(
            &self.0.db,
            &serde_json::from_value(current.clone()).map_err(|_| invalid())?,
            false,
        )
    }
}

#[cfg(test)]
#[path = "config_write_tests.rs"]
mod tests;
