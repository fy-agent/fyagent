//! Keeps the native provider row, device pointer and client files in the same
//! undo operation. Only changed rows and pointer/runtime fields survive commit.
use crate::{
    app_config::AppType,
    database::dao::provider_snapshot::{Image, RowChanges},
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

fn device(state: &AppState, app: &str, track_runtime: bool) -> Result<Device, AppError> {
    let kind = AppType::from_str(app).ok();
    let pointer = kind
        .as_ref()
        .map(crate::settings::snapshot_current_provider)
        .transpose()?
        .flatten();
    if !track_runtime {
        return Ok(Device {
            pointer,
            runtime: Value::Null,
        });
    }
    // WorkBuddy shares the global listener. Its own routing binding is captured
    // in the settings DAO. The Codex app row here is only read for comparison.
    let runtime = futures::executor::block_on(
        state
            .proxy_service
            .snapshot_managed_takeover_runtime(kind.as_ref().unwrap_or(&AppType::Codex)),
    )
    .map_err(|_| invalid())?;
    Ok(Device {
        pointer,
        runtime: serde_json::to_value(runtime).map_err(|_| invalid())?,
    })
}

impl Device {
    fn filter(&mut self, template: &Device) {
        if template.runtime.is_null() {
            self.runtime = Value::Null
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Payload {
    app: String,
    rows: RowChanges,
    before: Device,
    after: Device,
    pointer_changed: bool,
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
    before: Device,
}

impl Capture {
    pub(crate) fn start(
        state: &AppState,
        app: &str,
        action: &str,
        track_runtime: bool,
        target_name: Option<&str>,
    ) -> Result<Self, AppError> {
        let rows = state.db.provider_snapshot_image(app)?;
        let before = device(state, app, track_runtime)?;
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
        let mut draft = SnapshotDraft::capture(action, &summary, vec![app.into()], paths(app)?)?;
        let pins = RowChanges::pins_from(&rows);
        draft.stage_domain(
            &json!({"kind":"provider","app":app,"rows":rows,"device":before,"credentialPins":pins}),
        )?;
        let receipt = (app == "workbuddy").then(|| {
            WORKBUDDY_RECEIPT.with(|slot| slot.replace(Some(vec![])));
            WorkBuddyReceipt
        });
        Ok(Self {
            receipt,
            draft,
            app: app.into(),
            rows,
            before,
        })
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
        for path in paths(&self.app)? {
            if let Some(hash) = crate::config::file_mutation_expected_hash(&path)? {
                written.entry(path).or_insert(hash);
            }
        }
        let written: Vec<_> = written
            .into_iter()
            .filter(|(path, hash)| self.draft.preimage_hash(path).as_ref() != Some(hash))
            .collect();
        let rows = RowChanges::between(self.rows, state.db.provider_snapshot_image(&self.app)?);
        let mut after = device(state, &self.app, !self.before.runtime.is_null())?;
        let pointer_changed = self.before.pointer != after.pointer;
        if self.before.runtime == after.runtime {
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
        let domain = if rows.before.is_empty()
            && rows.after.is_empty()
            && written.is_empty()
            && !pointer_changed
            && after.runtime.is_null()
        {
            Value::Null
        } else {
            let pins = RowChanges::pins_from(&rows.before);
            let payload = Payload {
                app: self.app,
                rows,
                before: self.before,
                after,
                pointer_changed,
            };
            json!({"kind":"provider","payload":payload,"credentialPins":pins})
        };
        let revert_domain = || -> Result<(), AppError> {
            if !domain.is_null() {
                let adapter = ProviderDomain(state);
                let current = adapter.preflight(&domain, false)?;
                adapter.restore(&domain, &current)?;
            }
            Ok(())
        };
        if !publish {
            let files = self.draft.rollback_expected(&written);
            let rows = revert_domain();
            files?;
            rows?;
            return Ok(None);
        }
        match self.draft.commit_expected(domain.clone(), &written) {
            Ok(receipt) => Ok(receipt.map(|entry| entry.snapshot_id)),
            Err(error) => {
                revert_domain()?;
                Err(error)
            }
        }
    }
}

pub(crate) struct ProviderDomain<'a>(pub(crate) &'a AppState);

impl ProviderDomain<'_> {
    fn read(&self, p: &Payload) -> Result<(Image, Device), AppError> {
        let rows = p.rows.current(self.0.db.provider_snapshot_image(&p.app)?);
        let mut dev = device(self.0, &p.app, !p.after.runtime.is_null())?;
        dev.filter(&p.after);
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
    ) -> Result<(), AppError> {
        let (current, dev) = self.read(p)?;
        if &current != expected || &dev != from {
            return Err(AppError::Conflict("供应商配置".into()));
        }
        self.0
            .db
            .apply_provider_snapshot_rows(&p.app, &p.rows, expected, rows)?;
        let apply_device = |source: &Device, target: &Device| -> Result<(), AppError> {
            if p.pointer_changed {
                let kind = AppType::from_str(&p.app).map_err(|_| invalid())?;
                crate::settings::restore_current_provider(
                    &kind,
                    source.pointer.as_deref(),
                    target.pointer.as_deref(),
                )?;
            }
            if !target.runtime.is_null() {
                let snapshot =
                    serde_json::from_value(target.runtime.clone()).map_err(|_| invalid())?;
                futures::executor::block_on(
                    self.0
                        .proxy_service
                        .restore_provider_snapshot_runtime(&snapshot),
                )
                .map_err(|_| invalid())?;
            }
            Ok(())
        };
        let applied = apply_device(from, to).and_then(|()| {
            let (actual, dev) = self.read(p)?;
            if actual != *rows || dev != *to {
                return Err(invalid());
            }
            Ok(())
        });
        if let Err(error) = applied {
            self.0
                .db
                .apply_provider_snapshot_rows(&p.app, &p.rows, rows, expected)?;
            let (_, observed) = self.read(p)?;
            apply_device(&observed, from)?;
            return Err(error);
        }
        Ok(())
    }
}

fn payload(domain: &Value) -> Result<Payload, AppError> {
    serde_json::from_value(domain.get("payload").cloned().ok_or_else(invalid)?)
        .map_err(|_| invalid())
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
    fn conflict_paths(&self, domain: &Value) -> Result<Vec<String>, AppError> {
        let p = payload(domain)?;
        let rows = p.rows.current(self.0.db.provider_snapshot_image(&p.app)?);
        let mut conflicts = Vec::new();
        let db_path = crate::config::display_user_path(
            &crate::config::get_app_config_dir().join("fyagent.db"),
        );
        if rows != p.rows.after {
            conflicts.push(db_path.clone())
        }
        match device(self.0, &p.app, !p.after.runtime.is_null()) {
            Ok(dev) => {
                if dev.runtime != p.after.runtime {
                    conflicts.push(db_path)
                }
                if p.pointer_changed && dev.pointer != p.after.pointer {
                    conflicts.push(crate::config::display_user_path(
                        &DeviceStore::for_device().file("settings.json"),
                    ));
                }
            }
            Err(AppError::Conflict(path)) => conflicts.push(path),
            Err(error) => return Err(error),
        }
        conflicts.sort();
        conflicts.dedup();
        Ok(conflicts)
    }
    fn preflight(&self, domain: &Value, force: bool) -> Result<Value, AppError> {
        let p = payload(domain)?;
        let (rows, dev) = self.read(&p)?;
        if !force {
            if rows != p.rows.after || dev.runtime != p.after.runtime {
                return Err(AppError::Conflict(crate::config::display_user_path(
                    &crate::config::get_app_config_dir().join("fyagent.db"),
                )));
            }
            if dev.pointer != p.after.pointer {
                return Err(AppError::Conflict(crate::config::display_user_path(
                    &DeviceStore::for_device().file("settings.json"),
                )));
            }
        }
        Ok(json!([rows, dev]))
    }
    fn restore(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let p = payload(domain)?;
        let (rows, dev): (Image, Device) =
            serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        self.apply(&p, &rows, &p.rows.before, &dev, &p.before)
    }
    fn compensate(&self, domain: &Value, current: &Value) -> Result<(), AppError> {
        let p = payload(domain)?;
        let (rows, dev): (Image, Device) =
            serde_json::from_value(current.clone()).map_err(|_| invalid())?;
        if self.read(&p)? == (rows.clone(), dev.clone()) {
            return Ok(());
        }
        self.apply(&p, &p.rows.before, &rows, &p.before, &dev)
    }
}
