mod cache;
mod check;
mod download;
mod handoff;
mod install;
mod manifest;
pub(crate) mod mirror;
mod types;
mod verify;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, MutexGuard, OnceLock,
};
use tauri::{Emitter, Manager};
use tokio_util::sync::CancellationToken;

pub use types::*;
use {cache::Cache, manifest::Asset};

pub(crate) static STARTUP_UPDATE_CHECKED: AtomicBool = AtomicBool::new(false);
const STATE_EVENT: &str = "app-updater-state";

fn claim_startup(flag: &AtomicBool) -> bool {
    flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

pub(crate) fn trigger_one_shot_startup_check(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<crate::AppState>() else {
        return;
    };
    if claim_startup(&STARTUP_UPDATE_CHECKED) {
        let service = Arc::clone(&state.app_updater);
        tauri::async_runtime::spawn(async move {
            if let Err(error) = service.startup().await {
                log::warn!("启动更新检查未完成: {error}");
            }
        });
    }
}

type EventSink = Box<dyn Fn(&AppUpdateStateSnapshot) + Send + Sync>;

pub(crate) struct AppUpdaterService {
    state: Mutex<UpdateState>,
    // Cancelling invalidates a revision immediately. The next writer waits for
    // its predecessor to drop all open file handles before touching the same part.
    writer: tokio::sync::Mutex<()>,
    cache: OnceLock<Cache>,
    events: OnceLock<EventSink>,
    verifier: Arc<dyn verify::CodeSignatureVerifier>,
    #[cfg(test)]
    manifest_url: Option<String>,
}

struct UpdateState {
    view: AppUpdateStateSnapshot,
    asset: Option<Asset>,
    pending: Option<PendingUpdate>,
    // The renderer knows the request ID. Only native code owns the job IDs it authorized.
    confirmation: Option<(uuid::Uuid, ApplyAppUpdateConfirmation)>,
    cancel: CancellationToken,
    applying: bool,
}

impl UpdateState {
    fn advance(&mut self) -> u64 {
        self.confirmation = None;
        self.cancel.cancel();
        self.cancel = CancellationToken::new();
        self.view.request_revision += 1;
        self.view.request_revision
    }

    fn forget_release(&mut self) {
        self.asset = None;
        self.pending = None;
        let s = &mut self.view;
        *s = AppUpdateStateSnapshot {
            request_revision: s.request_revision,
            current_version: s.current_version.clone(),
            platform: s.platform.clone(),
            architecture: s.architecture.clone(),
            source_mode: s.source_mode,
            custom_mirror_url: s.custom_mirror_url.clone(),
            startup_check_update: s.startup_check_update,
            skipped_version: s.skipped_version.clone(),
            has_checked: s.has_checked,
            checked_at: s.checked_at.clone(),
            cache_info: s.cache_info.clone(),
            ..Default::default()
        };
    }

    fn check_revision(&self, expected: Option<u64>) -> Result<(), String> {
        if expected.is_some_and(|r| r != self.view.request_revision) {
            Err("更新状态已改变，请使用最新状态重试".into())
        } else if self.applying {
            Err("正在打开已核验的安装包".into())
        } else {
            Ok(())
        }
    }

    fn channel(&mut self, channel: UpdateChannel) {
        self.view.active_channel = Some(channel);
        self.view.active_channel_label = Some(channel.display_label().to_owned());
    }

    fn fail(&mut self, stage: UpdaterErrorStage, code: &str, message: String) {
        self.view.status = AppUpdateStatus::Error;
        self.view.error_stage = Some(stage);
        self.view.error_code = Some(code.to_owned());
        self.view.error_message = Some(message);
    }

    fn clear_error(&mut self) {
        self.view.error_stage = None;
        self.view.error_code = None;
        self.view.error_message = None;
    }

    fn busy(&self) -> bool {
        self.applying
            || matches!(
                self.view.status,
                AppUpdateStatus::Checking
                    | AppUpdateStatus::Downloading
                    | AppUpdateStatus::Verifying
            )
    }

    fn source(
        &self,
        mode: Option<UpdateSourceMode>,
        url: Option<Option<String>>,
    ) -> Result<(UpdateSourceMode, Option<String>), String> {
        let mode = mode.unwrap_or(self.view.source_mode);
        let url = url
            .unwrap_or_else(|| self.view.custom_mirror_url.clone())
            .as_deref()
            .map(mirror::validate_custom_mirror_url)
            .transpose()?;
        if mode == UpdateSourceMode::Custom && url.is_none() {
            return Err("请先设置自定义镜像地址".into());
        }
        Ok((mode, url))
    }
}

impl AppUpdaterService {
    pub(crate) fn new() -> Self {
        let (platform, architecture) = types::native_target();
        let view = AppUpdateStateSnapshot {
            platform: platform.into(),
            architecture: architecture.into(),
            current_version: env!("CARGO_PKG_VERSION").into(),
            startup_check_update: true,
            ..Default::default()
        };
        Self {
            state: Mutex::new(UpdateState {
                view,
                asset: None,
                pending: None,
                confirmation: None,
                cancel: CancellationToken::new(),
                applying: false,
            }),
            writer: Default::default(),
            cache: OnceLock::new(),
            events: OnceLock::new(),
            verifier: Arc::new(verify::PlatformSignatureVerifier),
            #[cfg(test)]
            manifest_url: None,
        }
    }

    pub(crate) fn attach(&self, app: &tauri::AppHandle) {
        #[cfg(windows)]
        let base = windows_cache_dir(
            crate::windows_runtime::interactive_user_context(),
            &app.config().identifier,
        );
        #[cfg(target_os = "macos")]
        let base = app.path().app_cache_dir();
        match base {
            Ok(path) => {
                let _ = self.cache.set(Cache::new(path));
            }
            Err(error) => log::warn!("无法获取更新缓存目录: {error}"),
        }
        self.refresh_preferences();
        let app = app.clone();
        let _ = self.events.set(Box::new(move |s| {
            if let Err(error) = app.emit(STATE_EVENT, s) {
                log::warn!("更新状态事件发送失败: {error}");
            }
        }));
    }

    fn cache(&self) -> Result<&Cache, String> {
        self.cache
            .get()
            .ok_or_else(|| "无法获取应用更新缓存目录".to_string())
    }

    fn lock(&self) -> MutexGuard<'_, UpdateState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Emit under the state lock to keep same-revision progress and terminal
    // snapshots in order, including against a concurrent settings save.
    fn publish(&self, state: &UpdateState) {
        if let Some(send) = self.events.get() {
            send(&state.view);
        }
    }

    pub(crate) fn snapshot(&self) -> AppUpdateStateSnapshot {
        self.lock().view.clone()
    }

    pub(crate) fn refresh_preferences(&self) {
        let mut state = self.lock();
        // Read after acquiring the manager lock so simultaneous saves/skip
        // cannot apply older preferences after a newer settings transaction.
        self.sync_preferences(&mut state, &crate::settings::get_settings());
    }

    fn sync_preferences(&self, state: &mut UpdateState, prefs: &crate::AppSettings) {
        let source_changed = state.view.source_mode != prefs.update_source_mode
            || state.view.custom_mirror_url != prefs.custom_update_mirror_url;
        let startup_changed = state.view.startup_check_update != prefs.startup_check_update;
        if !source_changed
            && !startup_changed
            && state.view.skipped_version == prefs.skipped_version
        {
            return;
        }
        state.view.source_mode = prefs.update_source_mode;
        state
            .view
            .custom_mirror_url
            .clone_from(&prefs.custom_update_mirror_url);
        state.view.startup_check_update = prefs.startup_check_update;
        state
            .view
            .skipped_version
            .clone_from(&prefs.skipped_version);
        if source_changed {
            state.advance();
            if state.view.status != AppUpdateStatus::ReadyToInstall {
                state.forget_release();
            }
        }
        self.publish(state);
    }

    pub(crate) fn skip(&self, version: Option<&str>) -> Result<AppUpdateStateSnapshot, String> {
        let mut state = self.lock();
        if state.busy()
            || !matches!(
                state.view.status,
                AppUpdateStatus::Available | AppUpdateStatus::ReadyToInstall
            )
        {
            return Err("当前没有可跳过的更新".into());
        }
        let latest = state
            .view
            .latest_version
            .as_deref()
            .ok_or("当前没有更新版本")?;
        if version.is_some_and(|v| v != latest) {
            return Err("待跳过的版本已改变".into());
        }
        crate::settings::persist_skipped_update_version(latest).map_err(|e| e.to_string())?;
        state.view.skipped_version = Some(latest.to_owned());
        state.advance();
        state.forget_release();
        self.publish(&state);
        Ok(state.view.clone())
    }

    pub(crate) fn cache_info(&self) -> Result<UpdaterCacheInfo, String> {
        let mut state = self.lock();
        let info = self.cache()?.info()?;
        state.view.cache_info = info.clone();
        Ok(info)
    }

    pub(crate) async fn clear(&self) -> Result<UpdaterCacheInfo, String> {
        if self.lock().busy() {
            return Err("更新操作进行中，暂时无法清理缓存".into());
        }
        let _writer = self.writer.lock().await;
        let mut state = self.lock();
        if state.busy() {
            return Err("更新操作进行中，暂时无法清理缓存".into());
        }
        let result = self.cache()?.clear();
        if state.view.status == AppUpdateStatus::ReadyToInstall {
            // A failed clear may already have removed the verified file.
            state.advance();
            state.forget_release();
        }
        let info = match result {
            Ok(info) => info,
            Err(error) => {
                state.fail(UpdaterErrorStage::Cache, "cache_failed", error.clone());
                self.publish(&state);
                return Err(error);
            }
        };
        state.view.cache_info = info.clone();
        self.publish(&state);
        Ok(info)
    }
}

#[cfg(test)]
mod tests;

#[cfg(windows)]
fn windows_cache_dir(
    user: Option<&crate::windows_runtime::WindowsInteractiveUserContext>,
    identifier: &str,
) -> Result<std::path::PathBuf, &'static str> {
    user.map(|user| user.user_local_app_data().join(identifier))
        .ok_or("缺少 Windows 交互用户目录")
}
