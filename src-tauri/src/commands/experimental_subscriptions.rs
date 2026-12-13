use crate::database::Database;
use crate::services::experimental_subscriptions::{
    accept, disconnect, set_visible, snapshot, Accept, Accepted, Disconnect, Result, Snapshot,
    BLOCKED,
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
