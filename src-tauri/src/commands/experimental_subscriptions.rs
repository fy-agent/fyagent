use crate::database::Database;
use crate::services::experimental_subscriptions::{
    accept, bindings, disconnect, pause, set_visible, snapshot, Accept, Accepted, Binding,
    Disconnect, Pause, Result, Snapshot, BLOCKED,
};
use tauri::{AppHandle, Manager};

#[tauri::command]
pub(crate) async fn disconnect_experimental_subscription(
    app_handle: AppHandle,
    target: String,
) -> Result<Disconnect> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<crate::store::AppState>()
            .ok_or(BLOCKED)?;
        disconnect(&state, &target)
    })
    .await
    .map_err(|_| BLOCKED)?
}
async fn with_db<T: Send + 'static>(
    app: AppHandle,
    run: impl FnOnce(&Database) -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.try_state::<crate::store::AppState>().ok_or(BLOCKED)?;
        run(&state.db)
    })
    .await
    .map_err(|_| BLOCKED)?
}
#[tauri::command]
pub(crate) async fn get_experimental_subscriptions(app_handle: AppHandle) -> Result<Snapshot> {
    with_db(app_handle, snapshot).await
}
#[tauri::command]
pub(crate) async fn set_experimental_subscriptions_visible(
    app_handle: AppHandle,
    visible: bool,
) -> Result<Snapshot> {
    with_db(app_handle, move |db| set_visible(db, visible)).await
}
#[tauri::command]
pub(crate) async fn accept_experimental_subscription(
    app_handle: AppHandle,
    request: Accept,
) -> Result<Accepted> {
    with_db(app_handle, move |db| accept(db, request)).await
}

#[tauri::command]
pub(crate) async fn list_experimental_subscription_bindings(
    app_handle: AppHandle,
) -> Result<Vec<Binding>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<crate::store::AppState>()
            .ok_or(BLOCKED)?;
        let auth = app_handle.try_state::<crate::commands::ManagedAuthState>();
        bindings(&state, auth.as_ref().map(|auth| auth.0.as_ref()))
    })
    .await
    .map_err(|_| BLOCKED)?
}

#[tauri::command]
pub(crate) async fn pause_experimental_subscription(
    app_handle: AppHandle,
    target: String,
) -> Result<Pause> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<crate::store::AppState>()
            .ok_or(BLOCKED)?;
        pause(&state, &target)
    })
    .await
    .map_err(|_| BLOCKED)?
}
