//! Narrow IPC commands for OpenCode provider model snapshot, fetch, and save.

use crate::services::opencode_models::{
    self, FetchOpenCodeModelsRequest, FetchedModelList, OpenCodeModelSnapshot,
    OpenCodeModelsErrorDto, SaveOpenCodeModelsRequest, SaveReply,
};

#[tauri::command(rename_all = "camelCase")]
pub fn get_opencode_model_snapshot() -> Result<OpenCodeModelSnapshot, OpenCodeModelsErrorDto> {
    opencode_models::get_opencode_model_snapshot()
}

#[tauri::command(rename_all = "camelCase")]
pub async fn fetch_opencode_provider_models(
    request: FetchOpenCodeModelsRequest,
) -> Result<FetchedModelList, OpenCodeModelsErrorDto> {
    opencode_models::fetch_opencode_provider_models(request).await
}

#[tauri::command(rename_all = "camelCase")]
pub fn save_opencode_models(
    request: SaveOpenCodeModelsRequest,
    write: Option<crate::services::change_snapshot::receipts::WriteRequest>,
) -> Result<SaveReply, OpenCodeModelsErrorDto> {
    opencode_models::save_with_receipt(
        request,
        write.as_ref(),
        opencode_models::save_opencode_models,
    )
}
