//! Narrow IPC commands for OpenCode provider model snapshot, fetch, and save.

use crate::services::opencode_models::{
    self, FetchOpenCodeModelsRequest, FetchedModelList, OpenCodeModelSnapshot,
    OpenCodeModelsErrorDto, SaveOpenCodeModelsRequest, SaveReply,
};
use crate::store::AppState;
use tauri::State;

#[tauri::command(rename_all = "camelCase")]
pub fn get_opencode_model_snapshot(
    state: State<'_, AppState>,
) -> Result<OpenCodeModelSnapshot, OpenCodeModelsErrorDto> {
    opencode_models::snapshot_for_editor(Some(&state.proxy_service))
}

#[tauri::command(rename_all = "camelCase")]
pub async fn fetch_opencode_provider_models(
    state: State<'_, AppState>,
    request: FetchOpenCodeModelsRequest,
) -> Result<FetchedModelList, OpenCodeModelsErrorDto> {
    opencode_models::fetch_for_editor(Some(&state.proxy_service), request).await
}

#[tauri::command(rename_all = "camelCase")]
pub fn save_opencode_models(
    state: State<'_, AppState>,
    request: SaveOpenCodeModelsRequest,
    write: Option<crate::services::change_snapshot::receipts::WriteRequest>,
) -> Result<SaveReply, OpenCodeModelsErrorDto> {
    opencode_models::save_with_receipt(request, write.as_ref(), |request| {
        opencode_models::save_for_editor(Some(&state.proxy_service), request, None)
    })
}
