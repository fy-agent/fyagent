use crate::{
    services::{
        external_agents::AgentCatalogId,
        state_diagnostics::{diagnose, StateDiagnostics},
    },
    store::AppState,
};
use tauri::{State, Window};

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn read_state_diagnostics(
    window: Window,
    state: State<'_, AppState>,
    agent_id: AgentCatalogId,
) -> Result<StateDiagnostics, &'static str> {
    if window.label() != "main" {
        return Err("unavailable");
    }
    let owned = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || diagnose(&owned, agent_id))
        .await
        .map_err(|_| "unavailable")
}
