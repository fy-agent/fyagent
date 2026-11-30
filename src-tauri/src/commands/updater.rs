use crate::{updater::*, AppState};
use tauri::{AppHandle, State};

#[tauri::command]
pub(crate) fn get_app_update_state(state: State<'_, AppState>) -> AppUpdateStateSnapshot {
    state.app_updater.snapshot()
}

#[tauri::command]
pub(crate) async fn check_app_update(
    state: State<'_, AppState>,
    options: Option<CheckAppUpdateOptions>,
) -> Result<AppUpdateStateSnapshot, String> {
    state.app_updater.check(options.unwrap_or_default()).await
}

#[tauri::command]
pub(crate) fn skip_app_update_version(
    state: State<'_, AppState>,
    version: Option<String>,
) -> Result<AppUpdateStateSnapshot, String> {
    state.app_updater.skip(version.as_deref())
}

#[tauri::command]
pub(crate) async fn download_app_update(
    state: State<'_, AppState>,
    options: Option<DownloadAppUpdateOptions>,
) -> Result<AppUpdateStateSnapshot, String> {
    state
        .app_updater
        .download(options.unwrap_or_default())
        .await
}

#[tauri::command]
pub(crate) fn cancel_app_update_download(
    state: State<'_, AppState>,
) -> Result<AppUpdateStateSnapshot, String> {
    state.app_updater.cancel()
}

#[tauri::command]
pub(crate) async fn apply_app_update(
    app: AppHandle,
    state: State<'_, AppState>,
    options: Option<ApplyAppUpdateOptions>,
) -> Result<ApplyAppUpdateResult, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state
            .app_updater
            .apply(&app, &state, &options.unwrap_or_default())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) fn get_updater_cache_info(
    state: State<'_, AppState>,
) -> Result<UpdaterCacheInfo, String> {
    state.app_updater.cache_info()
}

#[tauri::command]
pub(crate) async fn clear_updater_cache(
    state: State<'_, AppState>,
) -> Result<UpdaterCacheInfo, String> {
    state.app_updater.clear().await
}
