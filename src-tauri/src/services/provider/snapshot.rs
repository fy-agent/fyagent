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
    // WorkBuddy owns its binding, not the shared listener or any app's proxy row.
    let runtime = if track_runtime && app != "workbuddy" {
        let global = state
            .db
            .read_global_proxy_config()?
            .ok_or_else(|| AppError::Conflict(db_path()))?;
        // OpenCode materializes its per-app defaults in the activation writer.
        let proxy_app = kind.as_ref().ok_or_else(invalid)?.as_str();
        let app = match state.db.read_proxy_config_for_app(proxy_app)? {
            Some(config) => config,
            None if capture_baseline => {
                crate::database::Database::uninitialized_app_proxy_config(proxy_app)
            }
            None => return Err(AppError::Conflict(db_path())),
        };
        json!({"global":global, "app":app, "was_running":futures::executor::block_on(state.proxy_service.is_running())})
    } else {
        Value::Null
    };
    Ok(Device { pointer, runtime })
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
        let staged = Payload {
            app: app.into(),
            rows: RowChanges::unverified(rows.clone(), scope.clone()),
            before: before.clone(),
            after: before.clone(),
            pointer_changed: !database_only && AppType::from_str(app).is_ok(),
            database_path: Some(database_path.clone()),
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
        let rows = match observed_rows {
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
                headers: self.headers,
            };
            domain_document(&payload)
        };
        let revert_domain = || -> Result<(), AppError> {
            if !domain.is_null() {
                let adapter = ProviderDomain(state);
                let p = payload(&domain)?;
                adapter.verify_database_path(&p)?;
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
    fn verify_database_path(&self, p: &Payload) -> Result<(), AppError> {
        let Some(recorded) = p.database_path.as_deref() else {
            return Ok(());
        };
        let active = crate::services::change_snapshot::business_database_identity(&self.0.db)?;
        if active != recorded {
            return Err(AppError::Conflict(
                "快照所属数据库与当前数据库不一致，已拒绝撤销".into(),
            ));
        }
        Ok(())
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
        if &current != expected || &dev != from {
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
            if actual != *rows || dev != *to {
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
                if observed.runtime != to.runtime {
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
    let mut payload: Payload =
        serde_json::from_value(domain.get("payload").cloned().ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
    if payload.app == "workbuddy" {
        // Older captures incorrectly embedded Codex runtime on both sides.
        payload.before.runtime = Value::Null;
        payload.after.runtime = Value::Null;
    }
    Ok(payload)
}
impl SnapshotDomain for ProviderDomain<'_> {
    fn lock_for_undo(&self, domain: &Value) -> Result<Box<dyn std::any::Any>, AppError> {
        let p = payload(domain)?;
        if p.app == "workbuddy" {
            return Ok(Box::new(
                crate::services::workbuddy::write_lock().blocking_lock(),
            ));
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
        affected_paths: &[String],
    ) -> Result<(), AppError> {
        let p = payload(domain)?;
        let touches_database = p.headers.is_some()
            || !p.rows.before.is_empty()
            || !p.rows.after.is_empty()
            || !p.after.runtime.is_null();
        if !touches_database {
            return Ok(());
        }
        if p.database_path.is_some() {
            self.verify_database_path(&p)
        } else {
            crate::services::change_snapshot::verify_legacy_database_identity(
                &self.0.db,
                affected_paths,
            )
        }
    }
    fn conflict_paths(&self, domain: &Value) -> Result<Vec<String>, AppError> {
        let p = payload(domain)?;
        self.verify_database_path(&p)?;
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
        self.verify_database_path(&p)?;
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
        self.verify_database_path(&p)?;
        let (rows, dev): (Image, Device) =
            serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        self.apply(&p, &rows, &p.rows.before, &dev, &p.before, Direction::Undo)
    }
    fn compensate(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let p = payload(domain)?;
        self.verify_database_path(&p)?;
        let (rows, dev): (Image, Device) =
            serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        if self.read(&p)? == (rows.clone(), dev.clone())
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
