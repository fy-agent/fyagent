//! Keeps the native provider row, device pointer and client files in the same
//! undo operation. Only changed rows and pointer/runtime fields survive commit.
use super::headers::history::{Direction, HeaderChange};
use crate::{
    app_config::AppType,
    database::dao::provider_snapshot::{CaptureScope, Image, RowChanges},
    error::AppError,
    live::engine::DeviceStore,
    services::change_snapshot::{SnapshotDomain, SnapshotDraft},
    store::AppState,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::PathBuf, str::FromStr};

fn invalid() -> AppError {
    AppError::Config("provider_snapshot_unavailable".into())
}

pub(crate) fn supported(app: &AppType) -> bool {
    matches!(
        app,
        AppType::Codex | AppType::Claude | AppType::GrokBuild | AppType::OpenCode
    )
}

fn paths(app: &str) -> Result<Vec<PathBuf>, AppError> {
    let device = DeviceStore::for_device();
    let paths = match app {
        "codex" => vec![
            crate::codex_config::get_codex_config_path(),
            crate::codex_config::get_codex_model_catalog_path(),
            device.state_path(),
        ],
        "claude" => vec![
            crate::config::get_claude_settings_path(),
            crate::config::get_claude_mcp_path(),
            device.state_path(),
        ],
        "grokbuild" => vec![
            crate::grok_config::get_grok_config_path(),
            device.state_path(),
        ],
        "opencode" => {
            let mut paths = crate::services::omo::OmoService::managed_config_paths();
            paths.extend([
                crate::opencode_config::get_opencode_config_path()?,
                crate::opencode_config::get_opencode_dir().join("opencode.json.backup"),
            ]);
            paths
        }
        "workbuddy" => {
            let p = crate::services::workbuddy::current_paths();
            vec![p.models, p.backup]
        }
        _ => return Err(invalid()),
    };
    Ok(paths)
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Device {
    pointer: Option<String>,
    runtime: Value,
}

fn db_path() -> String {
    crate::config::display_user_path(&crate::config::get_app_config_dir().join("fyagent.db"))
}

fn device(
    state: &AppState,
    app: &str,
    track_pointer: bool,
    track_runtime: bool,
    capture_baseline: bool,
) -> Result<Device, AppError> {
    let kind = AppType::from_str(app).ok();
    let pointer = if track_pointer {
        kind.as_ref()
            .map(crate::settings::snapshot_current_provider)
            .transpose()?
            .flatten()
    } else {
        None
    };
    let runtime = if track_runtime {
        let global = state
            .db
            .read_global_proxy_config()?
            .ok_or_else(|| AppError::Conflict(db_path()))?;
        let was_running = futures::executor::block_on(state.proxy_service.is_running());
        // WorkBuddy uses the shared listener only and owns no per-app proxy_config row.
        // Never fall back to Codex's proxy_config row.
        if app == "workbuddy" {
            json!({"global": global, "was_running": was_running})
        } else {
            // OpenCode materializes its per-app defaults in the activation writer.
            let proxy_app = kind.as_ref().ok_or_else(invalid)?.as_str();
            let app_config = match state.db.read_proxy_config_for_app(proxy_app)? {
                Some(config) => config,
                None if capture_baseline => {
                    crate::database::Database::uninitialized_app_proxy_config(proxy_app)
                }
                None => return Err(AppError::Conflict(db_path())),
            };
            json!({"global": global, "app": app_config, "was_running": was_running})
        }
    } else {
        Value::Null
    };
    Ok(Device { pointer, runtime })
}

#[derive(Deserialize)]
struct WorkBuddyRuntimeSnapshot {
    global: crate::proxy::types::GlobalProxyConfig,
    was_running: bool,
}

fn normalize_runtime(app: &str, runtime: Value) -> Result<Value, AppError> {
    if app != "workbuddy" || runtime.is_null() {
        return Ok(runtime);
    }
    // Strip any legacy per-app field captured before WorkBuddy stopped falling
    // back to Codex so old WorkBuddy snapshots never conflict with or overwrite Codex.
    let global: crate::proxy::types::GlobalProxyConfig =
        serde_json::from_value(runtime.get("global").cloned().ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
    let was_running = runtime
        .get("was_running")
        .and_then(Value::as_bool)
        .ok_or_else(invalid)?;
    Ok(json!({"global": global, "was_running": was_running}))
}

async fn restore_workbuddy_runtime(state: &AppState, target: &Value) -> Result<(), AppError> {
    let snapshot: WorkBuddyRuntimeSnapshot =
        serde_json::from_value(target.clone()).map_err(|_| invalid())?;
    let prev_was_running = state.proxy_service.is_running().await;
    let prev_global = state
        .db
        .read_global_proxy_config()?
        .ok_or_else(|| AppError::Conflict(db_path()))?;

    let mut global_written = false;
    let mut started_listener = false;

    let outcome: Result<(), AppError> = async {
        if snapshot.was_running && !prev_was_running {
            state
                .db
                .update_global_proxy_config(snapshot.global.clone())
                .await?;
            global_written = true;
            state.proxy_service.start().await.map_err(|_| invalid())?;
            started_listener = true;
        }
        let another_active = state.db.is_live_takeover_active().await?
            || crate::services::workbuddy::subscription::needs_listener(&state.db);
        if !snapshot.was_running && !another_active {
            if state.proxy_service.is_running().await {
                global_written = true;
                state.proxy_service.stop().await.map_err(|_| invalid())?;
            }
            state
                .db
                .update_global_proxy_config(snapshot.global.clone())
                .await?;
            global_written = true;
            let observed = state.db.get_global_proxy_config().await?;
            if serde_json::to_value(observed).map_err(|_| invalid())?
                != serde_json::to_value(&snapshot.global).map_err(|_| invalid())?
                || state.proxy_service.is_running().await
            {
                return Err(invalid());
            }
        } else if snapshot.was_running && !state.proxy_service.is_running().await {
            return Err(invalid());
        } else if snapshot.was_running {
            let current_global = state.db.read_global_proxy_config()?;
            if current_global
                .as_ref()
                .and_then(|g| serde_json::to_value(g).ok())
                != serde_json::to_value(&snapshot.global).ok()
            {
                state
                    .db
                    .update_global_proxy_config(snapshot.global.clone())
                    .await?;
                global_written = true;
            }
        }
        Ok(())
    }
    .await;

    if let Err(err) = outcome {
        let mut failed = false;
        if started_listener && state.proxy_service.stop().await.is_err() {
            failed = true;
        }
        if global_written
            && state
                .db
                .update_global_proxy_config(prev_global.clone())
                .await
                .is_err()
        {
            failed = true;
        }
        if prev_was_running && !state.proxy_service.is_running().await {
            if state.proxy_service.start().await.is_err() {
                failed = true;
            } else if !prev_global.proxy_enabled
                && state
                    .db
                    .update_global_proxy_config(prev_global)
                    .await
                    .is_err()
            {
                failed = true;
            }
        }
        if failed {
            return Err(AppError::Config("snapshot_compensation_incomplete".into()));
        }
        return Err(err);
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Payload {
    app: String,
    rows: RowChanges,
    before: Device,
    after: Device,
    pointer_changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    database_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    database_incarnation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    headers: Option<HeaderChange>,
}

type WrittenFiles = Vec<(PathBuf, Option<String>)>;
thread_local! {
    static WORKBUDDY_RECEIPT: std::cell::RefCell<Option<WrittenFiles>> = const {std::cell::RefCell::new(None)};
}

pub(crate) fn record_workbuddy_write(files: &[(PathBuf, Option<String>)]) {
    WORKBUDDY_RECEIPT.with(|receipt| {
        if let Some(current) = receipt.borrow_mut().as_mut() {
            current.extend_from_slice(files)
        }
    });
}

struct WorkBuddyReceipt;
impl Drop for WorkBuddyReceipt {
    fn drop(&mut self) {
        WORKBUDDY_RECEIPT.with(|receipt| {
            receipt.take();
        });
    }
}

pub(crate) struct Capture {
    receipt: Option<WorkBuddyReceipt>,
    draft: SnapshotDraft,
    app: String,
    rows: Image,
    scope: CaptureScope,
    paths: Vec<PathBuf>,
    track_pointer: bool,
    before: Device,
    database_path: String,
    database_incarnation: String,
    headers: Option<HeaderChange>,
}

pub(crate) enum Mutation<'a> {
    Add {
        provider: &'a crate::provider::Provider,
        live: bool,
    },
    Update {
        provider: &'a crate::provider::Provider,
        original: Option<&'a str>,
    },
    Switch {
        id: &'a str,
    },
}

impl Mutation<'_> {
    pub(super) fn capture(
        self,
        state: &AppState,
        app: &AppType,
    ) -> Result<(Capture, bool), AppError> {
        let switch_target;
        let (action, provider, owners, database_only) = match self {
            Self::Add { provider, live } => {
                let database_only = if app.is_additive_mode() {
                    !live || matches!(provider.category.as_deref(), Some("omo" | "omo-slim"))
                } else {
                    state.db.get_current_provider(app.as_str())?.is_some()
                };
                (
                    "model_save",
                    Some(provider),
                    vec![provider.id.as_str()],
                    database_only,
                )
            }
            Self::Update { provider, original } => {
                let mut owners = vec![provider.id.as_str()];
                owners.extend(original);
                ("model_save", Some(provider), owners, false)
            }
            Self::Switch { id } => {
                switch_target = state.db.get_provider_by_id(id, app.as_str())?;
                ("model_switch", switch_target.as_ref(), vec![id], false)
            }
        };
        let capture = Capture::start(
            state,
            app.as_str(),
            action,
            provider.is_some_and(crate::provider::Provider::uses_subscription_proxy),
            provider.map(|p| p.name.as_str()),
            &owners,
            database_only,
        )?;
        Ok((capture, database_only))
    }
}

impl Capture {
    pub(crate) fn start(
        state: &AppState,
        app: &str,
        action: &str,
        track_runtime: bool,
        target_name: Option<&str>,
        targets: &[&str],
        database_only: bool,
    ) -> Result<Self, AppError> {
        let before = device(
            state,
            app,
            !database_only,
            track_runtime && !database_only,
            true,
        )?;
        let targets: Vec<String> = targets.iter().map(|id| (*id).to_owned()).collect();
        let mut providers = targets.clone();
        if !database_only {
            providers.extend(state.db.get_current_provider(app)?);
            providers.extend(before.pointer.clone());
        }
        let scope = CaptureScope {
            targets,
            providers,
            database_only,
        };
        let rows = state.db.capture_provider_rows(app, &scope)?;
        let tool = match app {
            "codex" => "Codex",
            "claude" => "Claude Code",
            "workbuddy" => "WorkBuddy",
            "grokbuild" => "Grok Build",
            "opencode" => "OpenCode",
            _ => return Err(invalid()),
        };
        // Only emit catalog-owned names. Free-form provider labels can contain
        // arbitrary URLs, paths or tokens even when they resemble model names.
        let catalog_name = target_name.and_then(|name| {
            crate::database::dao::providers_seed::OFFICIAL_SEEDS
                .iter()
                .map(|seed| seed.name)
                .chain([
                    "Kimi",
                    "Kimi Global",
                    "Kimi For Coding",
                    "Kimi For Coding Global",
                    "DeepSeek",
                    "OpenAI",
                    "Anthropic",
                    "OpenRouter",
                    "Qwen",
                    "MiniMax",
                    "Zhipu",
                    "Moonshot",
                    "xAI",
                ])
                .find(|known| known.eq_ignore_ascii_case(name.trim()))
        });
        let summary = match (action == "model_switch", catalog_name) {
            (true, Some(name)) => format!("切换 {tool} 模型为 {name}"),
            (false, Some(name)) => format!("为 {tool} 保存 {name} 模型配置"),
            (true, None) => format!("切换 {tool} 模型"),
            (false, None) => format!("保存 {tool} 模型配置"),
        };
        let paths = if database_only {
            Vec::new()
        } else {
            paths(app)?
        };
        let mut draft = SnapshotDraft::capture(action, &summary, vec![app.into()], paths.clone())?;
        let database_path =
            crate::services::change_snapshot::business_database_identity(&state.db)?;
        let database_incarnation = state.db.ensure_route_incarnation()?;
        let staged = Payload {
            app: app.into(),
            rows: RowChanges::unverified(rows.clone(), scope.clone()),
            before: before.clone(),
            after: before.clone(),
            pointer_changed: !database_only && AppType::from_str(app).is_ok(),
            database_path: Some(database_path.clone()),
            database_incarnation: Some(database_incarnation.clone()),
            headers: None,
        };
        let mut stage_paths = vec![crate::config::get_app_config_dir().join("fyagent.db")];
        if staged.pointer_changed {
            stage_paths.push(DeviceStore::for_device().file("settings.json"));
        }
        draft.stage_recovery_with_paths(&domain_document(&staged), &stage_paths)?;
        let receipt = (app == "workbuddy").then(|| {
            WORKBUDDY_RECEIPT.with(|slot| slot.replace(Some(vec![])));
            WorkBuddyReceipt
        });
        Ok(Self {
            receipt,
            scope,
            paths,
            track_pointer: !database_only,
            draft,
            app: app.into(),
            rows,
            before,
            database_path,
            database_incarnation,
            headers: None,
        })
    }
    pub(crate) fn bind_headers(
        &mut self,
        provider: &str,
        preview: &super::headers::HeaderPreview,
    ) -> Result<(), AppError> {
        if self.app != "codex" || self.scope.targets.as_slice() != [provider] {
            return Err(invalid());
        }
        let change = HeaderChange::start(provider, preview)?;
        let staged = Payload {
            app: self.app.clone(),
            rows: RowChanges::unverified(self.rows.clone(), self.scope.clone()),
            before: self.before.clone(),
            after: self.before.clone(),
            pointer_changed: self.track_pointer,
            database_path: Some(self.database_path.clone()),
            database_incarnation: Some(self.database_incarnation.clone()),
            headers: Some(change.clone()),
        };
        self.draft
            .stage_unverified_domain(&domain_document(&staged))?;
        self.headers = Some(change);
        Ok(())
    }
    pub(crate) fn preserve_staged(&mut self) {
        self.draft.preserve_staged();
    }
    pub(crate) fn staged_id(&self) -> String {
        self.draft.staged_id()
    }
    pub(crate) fn finish(self, state: &AppState) -> Result<Option<String>, AppError> {
        self.complete(state, true)
    }
    pub(crate) fn abort(self, state: &AppState) -> Result<(), AppError> {
        self.complete(state, false).map(|_| ())
    }
    fn complete(mut self, state: &AppState, publish: bool) -> Result<Option<String>, AppError> {
        let expected = self
            .receipt
            .as_ref()
            .and_then(|_| WORKBUDDY_RECEIPT.with(|r| r.take()))
            .unwrap_or_default();
        let mut written: std::collections::BTreeMap<_, _> = expected.into_iter().collect();
        let mut receipt_error = None;
        for path in self.paths {
            match crate::config::file_mutation_expected_hash(&path) {
                Ok(Some(hash)) => {
                    written.entry(path).or_insert(hash);
                }
                Ok(None) => {}
                Err(error) => receipt_error = Some(error),
            }
        }
        let written: Vec<_> = written
            .into_iter()
            .filter(|(path, hash)| self.draft.preimage_hash(path).as_ref() != Some(hash))
            .collect();
        // Preserve the recoverable baseline on a post-write observation failure.
        // Each valid file receipt can already be compared at undo, independently
        // of whether another receipt or the business database is readable.
        let observed_rows = match receipt_error {
            Some(error) => Err(error),
            #[cfg(test)]
            None if FAIL_ROWS_AFTER_WRITE.replace(false) => {
                Err(AppError::Config("injected_postwrite_read_failure".into()))
            }
            None => state.db.capture_provider_rows(&self.app, &self.scope),
        };
        let mut rows = match observed_rows {
            Ok(after) => RowChanges::between(self.rows, after),
            Err(error) => {
                self.draft.preserve_staged();
                for (path, hash) in &written {
                    self.draft.checkpoint_file(path, hash.as_deref())?;
                }
                return if publish {
                    Err(AppError::Config("snapshot_observation_failed".into()))
                } else {
                    Err(error)
                };
            }
        };
        // Concurrent proxy traffic can update operational provider_health rows
        // while saving or switching an existing provider. Never capture those
        // health rows as user config changes unless the parent provider was deleted.
        let deleted_providers: std::collections::BTreeSet<String> = rows
            .before
            .get("providers")
            .into_iter()
            .flat_map(|map| map.keys())
            .filter(|key| {
                !rows
                    .after
                    .get("providers")
                    .is_some_and(|map| map.contains_key(*key))
            })
            .cloned()
            .collect();
        for image in [&mut rows.before, &mut rows.after] {
            if let Some(health) = image.get_mut("provider_health") {
                health.retain(|key, _| deleted_providers.contains(key));
            }
            image.retain(|_, entries| !entries.is_empty());
        }
        if let Some(change) = self.headers.as_mut() {
            if let Err(error) = change.finish() {
                self.draft.preserve_staged();
                for (path, hash) in &written {
                    self.draft.checkpoint_file(path, hash.as_deref())?;
                }
                return Err(error);
            }
        }
        let pointer_observation = device(state, &self.app, self.track_pointer, false, false);
        let runtime_observation = device(
            state,
            &self.app,
            false,
            !self.before.runtime.is_null(),
            false,
        );
        let pointer_unknown = pointer_observation.is_err();
        let runtime_unknown = runtime_observation.is_err();
        let mut after = Device {
            pointer: pointer_observation
                .map(|d| d.pointer)
                .unwrap_or_else(|_| self.before.pointer.clone()),
            runtime: runtime_observation
                .map(|d| d.runtime)
                .unwrap_or_else(|_| self.before.runtime.clone()),
        };
        let pointer_changed = pointer_unknown || self.before.pointer != after.pointer;
        if !runtime_unknown && self.before.runtime == after.runtime {
            self.before.runtime = Value::Null;
            after.runtime = Value::Null;
        }
        if !rows.before.is_empty() || !rows.after.is_empty() || !after.runtime.is_null() {
            self.draft
                .add_affected_paths(&[crate::config::get_app_config_dir().join("fyagent.db")]);
        }
        if pointer_changed {
            self.draft
                .add_affected_paths(&[DeviceStore::for_device().file("settings.json")]);
        }
        if self.headers.is_some() {
            self.draft
                .add_affected_paths(&[super::headers::history::ledger_path()]);
        }
        let domain = if self.headers.is_none()
            && rows.before.is_empty()
            && rows.after.is_empty()
            && written.is_empty()
            && !pointer_changed
            && after.runtime.is_null()
        {
            Value::Null
        } else {
            let payload = Payload {
                app: self.app,
                rows,
                before: self.before,
                after,
                pointer_changed,
                database_path: Some(self.database_path),
                database_incarnation: Some(self.database_incarnation),
                headers: self.headers,
            };
            domain_document(&payload)
        };
        let revert_domain = || -> Result<(), AppError> {
            if !domain.is_null() {
                let adapter = ProviderDomain(state);
                let p = payload(&domain)?;
                adapter.verify_database_identity(&p)?;
                adapter.apply(
                    &p,
                    &p.rows.after,
                    &p.rows.before,
                    &p.after,
                    &p.before,
                    Direction::AbortSave,
                )?;
            }
            Ok(())
        };
        if !publish {
            if pointer_unknown || runtime_unknown {
                self.draft.preserve_staged();
            }
            let files = self.draft.rollback_expected_in_place(&written);
            let rows = revert_domain();
            if files.is_err() || rows.is_err() {
                self.draft.preserve_staged();
            }
            files?;
            rows?;
            return Ok(None);
        }
        match self.draft.publish_expected(domain.clone(), &written) {
            Ok(receipt) => Ok(receipt.map(|entry| entry.snapshot_id)),
            Err(error) => {
                if let Err(compensation) = revert_domain() {
                    self.draft.preserve_staged();
                    return Err(compensation);
                }
                Err(error)
            }
        }
    }
}

pub(crate) struct ProviderDomain<'a>(pub(crate) &'a AppState);

impl ProviderDomain<'_> {
    fn touches_database(p: &Payload) -> bool {
        p.headers.is_some()
            || !p.rows.before.is_empty()
            || !p.rows.after.is_empty()
            || !p.after.runtime.is_null()
    }

    fn verify_database_identity(&self, p: &Payload) -> Result<(), AppError> {
        if !Self::touches_database(p) {
            return Ok(());
        }
        let Some(recorded_path) = p.database_path.as_deref().filter(|path| !path.is_empty()) else {
            return Err(AppError::Conflict(
                "旧快照缺少可验证的数据库标识，已拒绝撤销".into(),
            ));
        };
        let active_path = crate::services::change_snapshot::business_database_identity(&self.0.db)?;
        if active_path != recorded_path {
            return Err(AppError::Conflict(
                "快照所属数据库与当前数据库不一致，已拒绝撤销".into(),
            ));
        }
        let Some(recorded_incarnation) = p
            .database_incarnation
            .as_deref()
            .filter(|incarnation| !incarnation.is_empty())
        else {
            return Err(AppError::Conflict(
                "旧快照缺少数据库代次标识，已拒绝撤销".into(),
            ));
        };
        let active_incarnation = self.0.db.route_incarnation().map_err(|_| {
            AppError::Conflict("快照所属数据库与当前数据库不一致，已拒绝撤销".into())
        })?;
        if active_incarnation != recorded_incarnation {
            return Err(AppError::Conflict(
                "快照所属数据库已发生整库恢复或切换，已拒绝撤销".into(),
            ));
        }
        Ok(())
    }

    fn runtime_matches(&self, p: &Payload, observed: &Value, expected: &Value) -> bool {
        if observed == expected {
            return true;
        }
        // When another agent still owns live takeover or an active WorkBuddy
        // binding needs the shared listener, undoing WorkBuddy leaves the
        // listener running rather than disrupting the other agent.
        if p.app == "workbuddy"
            && expected.get("was_running").and_then(Value::as_bool) == Some(false)
            && observed.get("was_running").and_then(Value::as_bool) == Some(true)
        {
            return futures::executor::block_on(self.0.db.is_live_takeover_active())
                .unwrap_or(true)
                || crate::services::workbuddy::subscription::needs_listener(&self.0.db);
        }
        false
    }

    fn read(&self, p: &Payload) -> Result<(Image, Device), AppError> {
        let rows = self.0.db.observed_provider_rows(&p.app, &p.rows)?;
        let mut dev = device(
            self.0,
            &p.app,
            p.pointer_changed,
            !p.after.runtime.is_null(),
            false,
        )?;
        if !p.pointer_changed {
            dev.pointer = p.after.pointer.clone()
        }
        Ok((rows, dev))
    }
    fn apply(
        &self,
        p: &Payload,
        expected: &Image,
        rows: &Image,
        from: &Device,
        to: &Device,
        direction: Direction,
    ) -> Result<(), AppError> {
        let (current, dev) = self.read(p)?;
        if &current != expected
            || dev.pointer != from.pointer
            || !self.runtime_matches(p, &dev.runtime, &from.runtime)
        {
            return Err(AppError::Conflict("供应商配置".into()));
        }
        self.0
            .db
            .apply_provider_snapshot_rows(&p.app, &p.rows, expected, rows)?;
        let restore_pointer = |source: &Device, target: &Device| -> Result<(), AppError> {
            let kind = AppType::from_str(&p.app).map_err(|_| invalid())?;
            crate::settings::restore_current_provider(
                &kind,
                source.pointer.as_deref(),
                target.pointer.as_deref(),
            )
        };
        let restore_runtime = |target: &Device| -> Result<(), AppError> {
            if p.app == "workbuddy" {
                return futures::executor::block_on(restore_workbuddy_runtime(
                    self.0,
                    &target.runtime,
                ));
            }
            let snapshot = serde_json::from_value(target.runtime.clone()).map_err(|_| invalid())?;
            futures::executor::block_on(
                self.0
                    .proxy_service
                    .restore_provider_snapshot_runtime(&snapshot),
            )
            .map_err(|_| invalid())
        };
        let mut pointer_written = false;
        let mut runtime_written = false;
        let applied = (|| {
            if p.pointer_changed && from.pointer != to.pointer {
                restore_pointer(from, to)?;
                pointer_written = true;
            }
            if !to.runtime.is_null() && from.runtime != to.runtime {
                restore_runtime(to)?;
                runtime_written = true;
            }
            let (actual, dev) = self.read(p)?;
            if actual != *rows
                || dev.pointer != to.pointer
                || !self.runtime_matches(p, &dev.runtime, &to.runtime)
            {
                return Err(invalid());
            }
            // The ledger is last. Its own compare-and-swap either commits the
            // complete set or leaves it untouched for the rollback below.
            if let Some(headers) = &p.headers {
                headers.apply(self.0, direction)?;
            }
            Ok(())
        })();
        if let Err(error) = applied {
            let rows_result = self
                .0
                .db
                .apply_provider_snapshot_rows(&p.app, &p.rows, rows, expected);
            let pointer_result = if pointer_written {
                restore_pointer(to, from)
            } else {
                Ok(())
            };
            let runtime_result = if runtime_written {
                let observed = device(self.0, &p.app, false, true, false)?;
                if !self.runtime_matches(p, &observed.runtime, &to.runtime) {
                    Err(AppError::Conflict(db_path()))
                } else {
                    restore_runtime(from)
                }
            } else {
                Ok(())
            };
            rows_result?;
            pointer_result?;
            runtime_result?;
            return Err(error);
        }
        Ok(())
    }
}

fn domain_document(payload: &Payload) -> Value {
    json!({"kind":"provider","payload":payload,"credentialPins":RowChanges::pins_from(&payload.rows.before)})
}

fn payload(domain: &Value) -> Result<Payload, AppError> {
    let mut p: Payload =
        serde_json::from_value(domain.get("payload").cloned().ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
    p.before.runtime = normalize_runtime(&p.app, p.before.runtime)?;
    p.after.runtime = normalize_runtime(&p.app, p.after.runtime)?;
    Ok(p)
}
impl SnapshotDomain for ProviderDomain<'_> {
    fn lock_for_undo(&self, domain: &Value) -> Result<Box<dyn std::any::Any>, AppError> {
        let p = payload(domain)?;
        if p.app == "workbuddy" {
            let write = crate::services::workbuddy::write_lock().blocking_lock();
            let activation = (!p.after.runtime.is_null()).then(|| {
                futures::executor::block_on(
                    self.0
                        .proxy_service
                        .lock_managed_activation(&AppType::OpenCode),
                )
            });
            return Ok(Box::new((write, activation)));
        }
        let app = AppType::from_str(&p.app).map_err(|_| invalid())?;
        let guard = super::ProviderService::lock_provider_mutation(self.0, &app);
        let activation = (!p.after.runtime.is_null()).then(|| {
            futures::executor::block_on(self.0.proxy_service.lock_managed_activation(&app))
        });
        let config = (app == AppType::OpenCode).then(crate::opencode_config::lock_opencode_config);
        Ok(Box::new((guard, activation, config)))
    }
    fn verify_database_binding(
        &self,
        domain: &Value,
        _affected_paths: &[String],
    ) -> Result<(), AppError> {
        let p = payload(domain)?;
        self.verify_database_identity(&p)
    }
    fn already_restored(&self, domain: &Value) -> Result<bool, AppError> {
        let p = payload(domain)?;
        self.verify_database_identity(&p)?;
        if p.headers.is_some() {
            return Ok(false);
        }
        let (rows, dev) = self.read(&p)?;
        let expected_pointer = if p.pointer_changed {
            p.before.pointer.as_deref()
        } else {
            p.after.pointer.as_deref()
        };
        Ok(rows == p.rows.before
            && dev.pointer.as_deref() == expected_pointer
            && self.runtime_matches(&p, &dev.runtime, &p.before.runtime))
    }
    fn conflict_paths(&self, domain: &Value) -> Result<Vec<String>, AppError> {
        let p = payload(domain)?;
        self.verify_database_identity(&p)?;
        let rows = self.0.db.observed_provider_rows(&p.app, &p.rows)?;
        let mut conflicts = Vec::new();
        if rows != p.rows.after {
            conflicts.push(db_path());
        }
        if p.pointer_changed {
            match device(self.0, &p.app, true, false, false) {
                Ok(dev) if dev.pointer != p.after.pointer => {
                    conflicts.push(crate::config::display_user_path(
                        &DeviceStore::for_device().file("settings.json"),
                    ))
                }
                Ok(_) => {}
                Err(AppError::Conflict(path)) => conflicts.push(path),
                Err(error) => return Err(error),
            }
        }
        if !p.after.runtime.is_null() {
            match device(self.0, &p.app, false, true, false) {
                Ok(dev) if dev.runtime != p.after.runtime => conflicts.push(db_path()),
                Ok(_) => {}
                Err(AppError::Conflict(path)) => conflicts.push(path),
                Err(error) => return Err(error),
            }
        }
        conflicts.sort();
        conflicts.dedup();
        Ok(conflicts)
    }
    fn preflight(&self, domain: &Value, confirmed: &[String]) -> Result<Value, AppError> {
        let p = payload(domain)?;
        self.verify_database_identity(&p)?;
        if let Some(headers) = &p.headers {
            headers.check_undo(self.0)?;
        }
        let (rows, dev) = self.read(&p)?;
        if rows != p.rows.after || dev.runtime != p.after.runtime {
            let path = db_path();
            if !confirmed.contains(&path) {
                return Err(AppError::Conflict(path));
            }
        }
        if dev.pointer != p.after.pointer {
            let path =
                crate::config::display_user_path(&DeviceStore::for_device().file("settings.json"));
            if !confirmed.contains(&path) {
                return Err(AppError::Conflict(path));
            }
        }
        Ok(json!([rows, dev]))
    }
    fn restore(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let p = payload(domain)?;
        self.verify_database_identity(&p)?;
        let (rows, dev): (Image, Device) =
            serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        self.apply(&p, &rows, &p.rows.before, &dev, &p.before, Direction::Undo)
    }
    fn compensate(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let p = payload(domain)?;
        self.verify_database_identity(&p)?;
        let (rows, dev): (Image, Device) =
            serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        let (observed_rows, observed_dev) = self.read(&p)?;
        if observed_rows == rows
            && observed_dev.pointer == dev.pointer
            && self.runtime_matches(&p, &observed_dev.runtime, &dev.runtime)
            && p.headers
                .as_ref()
                .map(HeaderChange::unchanged)
                .transpose()?
                .unwrap_or(true)
        {
            return Ok(());
        }
        self.apply(
            &p,
            &p.rows.before,
            &rows,
            &p.before,
            &dev,
            Direction::AbortUndo,
        )
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static FAIL_ROWS_AFTER_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;

#[cfg(test)]
mod regression_tests {
    use super::super::{tests::with_test_home, ProviderService};
    use super::*;
    use crate::database::Database;
    use crate::provider::Provider;
    use crate::services::change_snapshot::{list, undo, workbuddy};
    use crate::services::snapshot_domains::ManagedSnapshotDomain;

    fn test_provider(id: &str, name: &str) -> Provider {
        Provider::with_id(
            id.into(),
            name.into(),
            json!({"env": {"ANTHROPIC_BASE_URL": "https://example.test"}}),
            None,
        )
    }

    #[test]
    #[serial_test::serial]
    fn workbuddy_runtime_undo_does_not_conflict_with_or_overwrite_codex_proxy_config() {
        with_test_home(|state, _home| {
            let rt = tokio::runtime::Runtime::new().unwrap();
            let _enter = rt.enter();

            // Customize Codex's per-app proxy_config before WorkBuddy captures.
            let mut codex_before =
                futures::executor::block_on(state.db.get_proxy_config_for_app("codex")).unwrap();
            codex_before.max_retries = 9;
            codex_before.streaming_first_byte_timeout = 77;
            codex_before.streaming_idle_timeout = 88;
            codex_before.non_streaming_timeout = 99;
            futures::executor::block_on(state.db.update_proxy_config_for_app(codex_before.clone()))
                .unwrap();

            // Capture a WorkBuddy subscription activation (listener initially stopped).
            assert!(!futures::executor::block_on(
                state.proxy_service.is_running()
            ));
            let wb_paths = crate::services::workbuddy::current_paths();
            std::fs::create_dir_all(&wb_paths.directory).unwrap();
            std::fs::write(&wb_paths.models, br#"{"models":[]}"#).unwrap();

            let _scope = crate::config::file_mutation_scope();
            let capture =
                Capture::start(state, "workbuddy", "model_save", true, None, &[], false).unwrap();

            state
                .db
                .set_workbuddy_subscription_binding(r#"{"schemaVersion":1,"routeId":"workbuddy"}"#)
                .unwrap();
            crate::config::atomic_write(&wb_paths.models, br#"{"models":[{"id":"sub"}]}"#).unwrap();
            let mut global = state.db.read_global_proxy_config().unwrap().unwrap();
            global.listen_address = "127.0.0.1".into();
            global.listen_port = 0;
            global.proxy_enabled = true;
            futures::executor::block_on(state.db.update_global_proxy_config(global)).unwrap();
            let _info = futures::executor::block_on(state.proxy_service.start()).unwrap();
            assert!(futures::executor::block_on(
                state.proxy_service.is_running()
            ));

            let snapshot_id = capture.finish(state).unwrap().unwrap();

            // Mutate Codex's per-app proxy_config AFTER WorkBuddy saved.
            let mut codex_after =
                futures::executor::block_on(state.db.get_proxy_config_for_app("codex")).unwrap();
            codex_after.max_retries = 11;
            codex_after.streaming_first_byte_timeout = 66;
            futures::executor::block_on(state.db.update_proxy_config_for_app(codex_after.clone()))
                .unwrap();

            // Undoing WorkBuddy must neither conflict with Codex nor overwrite Codex's fields.
            let undone = undo(&snapshot_id, false, None, &ManagedSnapshotDomain(state)).unwrap();
            assert_eq!(undone.status, "undone");
            assert!(!futures::executor::block_on(
                state.proxy_service.is_running()
            ));
            assert!(state
                .db
                .get_workbuddy_subscription_binding()
                .unwrap()
                .is_none());
            assert_eq!(
                std::fs::read(&wb_paths.models).unwrap(),
                br#"{"models":[]}"#
            );

            let codex_final =
                futures::executor::block_on(state.db.get_proxy_config_for_app("codex")).unwrap();
            assert_eq!(codex_final.max_retries, 11);
            assert_eq!(codex_final.streaming_first_byte_timeout, 66);
            assert_eq!(codex_final.streaming_idle_timeout, 88);
            assert_eq!(codex_final.non_streaming_timeout, 99);
        });
    }

    #[test]
    #[serial_test::serial]
    fn workbuddy_legacy_runtime_payload_strips_codex_app_row_on_decode() {
        let global = crate::proxy::types::GlobalProxyConfig {
            proxy_enabled: false,
            listen_address: "127.0.0.1".into(),
            listen_port: 15721,
            enable_logging: true,
        };
        let codex_row = Database::uninitialized_app_proxy_config("codex");
        let legacy_doc = json!({
            "kind": "provider",
            "payload": {
                "app": "workbuddy",
                "rows": {"before": {}, "after": {}},
                "before": {"pointer": null, "runtime": {"global": global, "app": codex_row, "was_running": false}},
                "after": {"pointer": null, "runtime": {"global": global, "app": codex_row, "was_running": true}},
                "pointer_changed": false,
                "database_path": "/tmp/example/fyagent.db",
                "database_incarnation": "00000000-0000-4000-8000-000000000001"
            }
        });
        let decoded = payload(&legacy_doc).unwrap();
        assert!(decoded.before.runtime.get("app").is_none());
        assert!(decoded.after.runtime.get("app").is_none());
        assert_eq!(decoded.before.runtime["was_running"], json!(false));
        assert_eq!(decoded.after.runtime["was_running"], json!(true));
    }

    #[test]
    #[serial_test::serial]
    fn provider_and_workbuddy_reject_same_path_db_after_incarnation_rotation() {
        with_test_home(|state, _home| {
            let another = test_provider("another", "Another");
            state.db.save_provider("claude", &another).unwrap();
            state
                .db
                .set_current_provider("claude", &another.id)
                .unwrap();
            let target = test_provider("incarnation-target", "Incarnation Target");
            let receipt = ProviderService::tracked_mutation(
                state,
                AppType::Claude,
                Mutation::Add {
                    provider: &target,
                    live: false,
                },
                || {
                    ProviderService::add_for_tracked_mutation(
                        state,
                        AppType::Claude,
                        target.clone(),
                        false,
                    )
                },
            )
            .unwrap();
            let provider_snap_id = receipt.snapshot_id.unwrap();

            // Also capture a WorkBuddy binding snapshot under the same DB incarnation.
            let wb_paths = crate::services::workbuddy::current_paths();
            std::fs::create_dir_all(&wb_paths.directory).unwrap();
            std::fs::write(&wb_paths.models, br#"{"models":[]}"#).unwrap();
            let _scope = crate::config::file_mutation_scope();
            let wb_capture =
                Capture::start(state, "workbuddy", "model_save", false, None, &[], false).unwrap();
            state
                .db
                .set_workbuddy_subscription_binding(r#"{"schemaVersion":1,"routeId":"workbuddy"}"#)
                .unwrap();
            crate::config::atomic_write(&wb_paths.models, br#"{"models":[{"id":"sub"}]}"#).unwrap();
            let _wb_snap_id = wb_capture.finish(state).unwrap().unwrap();

            // Before incarnation rotation, workbuddy::visit succeeds against this DB.
            workbuddy::visit(state, |_| Ok(true)).unwrap();

            // Simulate whole-DB .db restore / SQL import at the exact same path
            // rotating ROUTE_INCARNATION (as done by database::backup).
            let rotated = uuid::Uuid::new_v4().to_string();
            state
                .db
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                    [Database::ROUTE_INCARNATION, rotated.as_str()],
                )
                .unwrap();

            // Provider undo via ManagedSnapshotDomain must be hard-refused even with force=true.
            let domain = ManagedSnapshotDomain(state);
            assert!(matches!(
                undo(&provider_snap_id, false, None, &domain),
                Err(AppError::Conflict(_))
            ));
            let confirmed = vec![db_path()];
            assert!(matches!(
                undo(&provider_snap_id, true, Some(&confirmed), &domain),
                Err(AppError::Conflict(_))
            ));
            assert!(state
                .db
                .get_provider_by_id(&target.id, "claude")
                .unwrap()
                .is_some());

            // WorkBuddy offline projection reader must also reject the pre-restore snapshot.
            assert!(matches!(
                workbuddy::visit(state, |_| Ok(true)),
                Err(AppError::Config(code)) if code == "snapshot_binding_invalid"
            ));
        });
    }

    #[test]
    #[serial_test::serial]
    fn managed_snapshot_domain_forwards_verify_database_binding_for_legacy_provider_snapshot() {
        with_test_home(|state, _home| {
            state.db.ensure_route_incarnation().unwrap();
            let legacy_doc = json!({
                "kind": "provider",
                "payload": {
                    "app": "claude",
                    "rows": {
                        "before": {},
                        "after": {"providers": {"[\"p1\",\"claude\"]": "[\"p1\",\"claude\"]"}}
                    },
                    "before": {"pointer": null, "runtime": null},
                    "after": {"pointer": null, "runtime": null},
                    "pointer_changed": false
                }
            });
            let domain = ManagedSnapshotDomain(state);
            let err = domain
                .verify_database_binding(&legacy_doc, &[db_path()])
                .unwrap_err();
            assert!(matches!(err, AppError::Conflict(_)));
        });
    }

    #[test]
    #[serial_test::serial]
    fn provider_snapshot_ignores_concurrent_provider_health_telemetry_for_existing_provider() {
        with_test_home(|state, _home| {
            let existing = test_provider("existing", "Before Name");
            state.db.save_provider("claude", &existing).unwrap();
            state
                .db
                .set_current_provider("claude", &existing.id)
                .unwrap();
            state
                .db
                .conn
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO provider_health (provider_id, app_type, is_healthy, consecutive_failures, updated_at)
                     VALUES ('existing', 'claude', 1, 0, '2026-01-01T00:00:00Z')",
                    [],
                )
                .unwrap();

            let capture = Capture::start(
                state,
                "claude",
                "model_save",
                false,
                None,
                &[&existing.id],
                false,
            )
            .unwrap();
            let mut updated = existing.clone();
            updated.name = "After Name".into();
            state.db.save_provider("claude", &updated).unwrap();
            // Concurrent proxy request writes operational provider_health while saving.
            state
                .db
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE provider_health SET is_healthy=0, consecutive_failures=3, updated_at='2026-01-01T00:01:00Z'
                     WHERE provider_id='existing' AND app_type='claude'",
                    [],
                )
                .unwrap();
            let snapshot_id = capture.finish(state).unwrap().unwrap();
            assert!(list(None)
                .unwrap()
                .iter()
                .any(|entry| entry.snapshot_id == snapshot_id && entry.can_undo));

            // Subsequent proxy requests update provider_health again before undo.
            state
                .db
                .conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE provider_health SET consecutive_failures=5, updated_at='2026-01-01T00:02:00Z'
                     WHERE provider_id='existing' AND app_type='claude'",
                    [],
                )
                .unwrap();

            // Undoing the provider edit must not conflict with or revert provider_health.
            let undone = undo(&snapshot_id, false, None, &ManagedSnapshotDomain(state)).unwrap();
            assert_eq!(undone.status, "undone");
            assert_eq!(
                state
                    .db
                    .get_provider_by_id("existing", "claude")
                    .unwrap()
                    .unwrap()
                    .name,
                "Before Name"
            );
            let failures: i64 = state
                .db
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT consecutive_failures FROM provider_health WHERE provider_id='existing' AND app_type='claude'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(failures, 5);
        });
    }
}
