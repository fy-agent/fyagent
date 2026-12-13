use crate::services::{selection_rewrite::*, workbench::*};
use crate::store::AppState;
use tauri::{Manager, Window};
use RewriteError::{Storage, Unavailable, UnsafeInput};

async fn run<T: Send + 'static>(
    window: Window,
    operation: impl FnOnce(Window, &Host, Workspace) -> Result<T> + Send + 'static,
) -> Result<T> {
    if window.label() != "main" {
        return Err(UnsafeInput);
    }
    let entered = current_epoch();
    tauri::async_runtime::spawn_blocking(move || {
        let db = window
            .try_state::<AppState>()
            .ok_or(Unavailable)?
            .db
            .clone();
        let host = window.try_state::<Host>().ok_or(Unavailable)?;
        let ctx = Workspace::open(db)?;
        if entered != current_epoch() {
            return Err(RewriteError::NotFocused);
        }
        operation(window.clone(), &host, ctx)
    })
    .await
    .map_err(|_| Storage)?
}

#[tauri::command]
pub(crate) async fn get_workbench_source(window: Window) -> Result<Option<Summary>> {
    run(window, move |_, _, ctx| ctx.source()).await
}

#[tauri::command]
pub(crate) async fn submit_workbench_task(
    window: Window,
    request: Submission,
) -> Result<Completed> {
    run(window, move |window, _, ctx| {
        ctx.submit(focus(&window, false)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_workbench_result(
    window: Window,
    request: Lookup,
) -> Result<Option<Completed>> {
    run(window, move |_, _, ctx| {
        ctx.lookup(request.request_id, None)
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_workbench_draft(window: Window) -> Result<DraftView> {
    run(window, move |_, host, ctx| host.draft(&ctx)).await
}

#[tauri::command]
pub(crate) async fn save_workbench_draft(window: Window, request: SaveDraft) -> Result<DraftView> {
    run(window, move |_, host, ctx| {
        host.update_draft(&ctx, request.expected_revision, Some(request.draft))
    })
    .await
}

#[tauri::command]
pub(crate) async fn clear_workbench_draft(
    window: Window,
    request: ClearDraft,
) -> Result<DraftView> {
    run(window, move |_, host, ctx| {
        host.update_draft(&ctx, request.expected_revision, None)
    })
    .await
}

#[tauri::command]
pub(crate) async fn record_workbench_metric(window: Window, request: Metric) -> Result<()> {
    run(window, move |_, _, ctx| ctx.confirm(request)).await
}

#[tauri::command]
pub(crate) async fn get_selection_rewrite(window: Window) -> Result<Snapshot> {
    run(window, move |_, host, ctx| host.read(&ctx)).await
}

#[tauri::command]
pub(crate) async fn save_selection_rewrite(
    window: Window,
    request: SaveRequest,
) -> Result<Snapshot> {
    run(window, move |window, host, ctx| {
        host.save(&ctx, focus(&window, false)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn prepare_selection_rewrite(
    window: Window,
    request: SelectionRequest,
) -> Result<Review> {
    run(window, move |window, host, ctx| {
        host.prepare(&ctx, focus(&window, true)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn generate_selection_rewrite(
    window: Window,
    request: ConfirmRequest,
) -> Result<Snapshot> {
    run(window, move |window, host, ctx| {
        host.generate(&ctx, focus(&window, true)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn replace_selection_rewrite(
    window: Window,
    request: ReplaceRequest,
) -> Result<Snapshot> {
    run(window, move |window, host, ctx| {
        host.replace(&ctx, focus(&window, true)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn undo_selection_rewrite(
    window: Window,
    request: UndoRequest,
) -> Result<Snapshot> {
    run(window, move |window, host, ctx| {
        host.undo(&ctx, focus(&window, true)?, request)
    })
    .await
}
