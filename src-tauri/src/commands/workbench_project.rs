use crate::{
    config::ExportDestination,
    services::{
        selection_rewrite::RewriteError,
        workbench::{
            projects::{self, Target},
            Host, Result, Workspace,
        },
    },
    store::AppState,
};
use serde_json::{json, Value};
use tauri::{Manager, Window};
use tauri_plugin_dialog::DialogExt;
use RewriteError::{Stale, Storage, Unavailable, UnsafeInput};

async fn access(
    window: Window,
    operation: impl FnOnce(Window, Workspace) -> Result<Value> + Send + 'static,
) -> Result<Value> {
    if window.label() != "main" {
        return Err(UnsafeInput);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let host = window.try_state::<Host>().ok_or(Unavailable)?;
        // A task holds a shared guard until its outcome is committed. Never
        // change the project or export a different view underneath it.
        let _exclusive = host.project_gate.try_write().map_err(|_| Stale)?;
        let db = window
            .try_state::<AppState>()
            .ok_or(Unavailable)?
            .db
            .clone();
        operation(window.clone(), Workspace::open(db)?)
    })
    .await
    .map_err(|_| Storage)?
}

#[tauri::command]
pub(crate) async fn read_workbench_project(
    window: Window,
    request: projects::Read,
) -> Result<Value> {
    access(window, move |_, ctx| ctx.project(request)).await
}

#[tauri::command]
pub(crate) async fn read_workbench_history_page(
    window: Window,
    request: projects::Page,
) -> Result<Value> {
    access(window, move |_, ctx| ctx.history_page(request)).await
}

#[tauri::command]
pub(crate) async fn create_workbench_project(
    window: Window,
    request: projects::Create,
) -> Result<Value> {
    access(window, move |_, ctx| ctx.create(request)).await
}

#[tauri::command]
pub(crate) async fn select_workbench_project(
    window: Window,
    request: projects::Target,
) -> Result<Value> {
    access(window, move |_, ctx| ctx.select(request)).await
}

#[tauri::command]
pub(crate) async fn remove_workbench_index(
    window: Window,
    request: projects::Index,
) -> Result<Value> {
    access(window, move |_, ctx| ctx.remove(request)).await
}

#[tauri::command]
pub(crate) async fn save_workbench_next_step(
    window: Window,
    request: projects::Next,
) -> Result<Value> {
    access(window, move |_, ctx| ctx.set_next(request)).await
}

#[tauri::command]
pub(crate) async fn read_workbench_outcome(
    window: Window,
    request: projects::Index,
) -> Result<Value> {
    access(window, move |_, ctx| ctx.open_item(request)).await
}

#[tauri::command]
pub(crate) async fn export_workbench_history(window: Window, request: Target) -> Result<Value> {
    access(window, move |window, ctx| {
        let preview = ctx.export_history(&request)?;
        let Some(selection) = window
            .dialog()
            .file()
            .add_filter("项目历史", &["json"])
            .set_file_name("FyAgent 项目历史.json")
            .blocking_save_file()
        else {
            return Ok(json!({"projectId":request.project_id,"status":"cancelled"}));
        };
        let path = selection.into_path().map_err(|_| UnsafeInput)?;
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            return Err(UnsafeInput);
        }
        let dest = ExportDestination::capture(&path, true).map_err(|_| Storage)?;
        if ctx.export_history(&request)? != preview {
            return Err(Stale);
        }
        dest.publish(&preview).map_err(|e| match e {
            crate::config::ExportFailure::Unknown => RewriteError::PendingVerification,
            _ => Storage,
        })?;
        Ok(json!({"projectId":request.project_id,"status":"exported"}))
    })
    .await
}
