use crate::services::{selection_rewrite::*, workbench::*};
use crate::store::AppState;
use serde_json::Value;
use tauri::{Manager, Window};
use tauri_plugin_dialog::DialogExt;
use RewriteError::{Storage, Unavailable, UnsafeInput};

async fn run<T: Send + 'static>(
    window: Window,
    scope: Option<uuid::Uuid>,
    operation: impl FnOnce(Window, &Host, Workspace) -> Result<T> + Send + 'static,
) -> Result<T> {
    run_local(window, move |window, host, ctx| {
        ctx.verify_scope(scope)?;
        operation(window, host, ctx)
    })
    .await
}

async fn run_local<T: Send + 'static>(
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
        let _read = host
            .project_gate
            .try_read()
            .map_err(|_| RewriteError::Stale)?;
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
pub(crate) async fn get_workbench_source(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<Option<Summary>> {
    run(window, scope, move |_, _, ctx| ctx.source()).await
}

#[tauri::command]
pub(crate) async fn submit_workbench_task(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: Submission,
) -> Result<Completed> {
    run(window, scope, move |window, host, ctx| {
        let _dispatch = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        let f = focus(&window, false)?;
        let mut request = request;
        ctx.pin_method(host, &mut request)?;
        ctx.submit(f, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn read_workbench_review(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<Option<ReviewState>> {
    run(window, scope, move |_, _, ctx| ctx.review()).await
}

#[tauri::command]
pub(crate) async fn acknowledge_workbench_review(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: Acknowledge,
) -> Result<Acknowledged> {
    run(window, scope, move |window, host, ctx| {
        let _dispatch = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        let _focus = focus(&window, false)?;
        ctx.acknowledge(request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_workbench_result(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: Lookup,
) -> Result<Option<Completed>> {
    run(window, scope, move |_, _, ctx| {
        ctx.lookup(request.request_id, None)
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_workbench_draft(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<DraftView> {
    run(window, scope, move |_, host, ctx| host.draft(&ctx)).await
}

#[tauri::command]
pub(crate) async fn save_workbench_draft(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: SaveDraft,
) -> Result<DraftView> {
    run(window, scope, move |_, host, ctx| {
        host.update_draft(&ctx, request.expected_revision, Some(request.draft))
    })
    .await
}

#[tauri::command]
pub(crate) async fn clear_workbench_draft(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: ClearDraft,
) -> Result<DraftView> {
    run(window, scope, move |_, host, ctx| {
        host.update_draft(&ctx, request.expected_revision, None)
    })
    .await
}

#[tauri::command]
pub(crate) async fn observe_workbench_first_use(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: FirstUseObservation,
) -> Result<()> {
    run(window, scope, move |_, host, ctx| {
        let _guard = host.first_use_gate.lock().map_err(|_| Storage)?;
        request.check_session(host)?;
        ctx.observe_first_use(request, crate::settings::get_first_use_guide_state())
    })
    .await
}

#[tauri::command]
pub(crate) async fn read_workbench_first_use_sample(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<Option<FirstUseSample>> {
    run(window, scope, move |_, _, ctx| ctx.read_first_use_sample()).await
}

#[tauri::command]
pub(crate) async fn record_workbench_metric(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: Metric,
) -> Result<()> {
    run(window, scope, move |_, host, ctx| {
        let _guard = host.first_use_gate.lock().map_err(|_| Storage)?;
        ctx.confirm(request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_selection_rewrite(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<Snapshot> {
    run(window, scope, move |_, host, ctx| host.read(&ctx)).await
}

#[tauri::command]
pub(crate) async fn save_selection_rewrite(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: SaveRequest,
) -> Result<Snapshot> {
    run(window, scope, move |window, host, ctx| {
        host.save(&ctx, focus(&window, false)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn prepare_selection_rewrite(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: SelectionRequest,
) -> Result<Review> {
    run(window, scope, move |window, host, ctx| {
        host.prepare_selection(&ctx, focus(&window, true)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn generate_selection_rewrite(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: ConfirmRequest,
) -> Result<Snapshot> {
    run(window, scope, move |window, host, ctx| {
        let _dispatch = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        host.generate(&ctx, focus(&window, true)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn replace_selection_rewrite(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: ReplaceRequest,
) -> Result<Snapshot> {
    run(window, scope, move |window, host, ctx| {
        host.replace(&ctx, focus(&window, true)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn undo_selection_rewrite(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: UndoRequest,
) -> Result<Snapshot> {
    run(window, scope, move |window, host, ctx| {
        host.undo(&ctx, focus(&window, true)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn read_workbench_memory(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<serde_json::Value> {
    run(window, scope, move |_, _, ctx| ctx.memory()).await
}
#[tauri::command]
pub(crate) async fn update_workbench_memory(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: memory::EditMemory,
) -> Result<serde_json::Value> {
    run(window, scope, move |window, host, ctx| {
        let _dispatch = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        let _focus = focus(&window, false)?;
        ctx.edit_memory(request)
    })
    .await
}
#[tauri::command]
pub(crate) async fn inspect_workbench_context(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: context::InspectRequest,
) -> Result<serde_json::Value> {
    run(window, scope, move |_, _, ctx| ctx.inspect_context(request)).await
}

#[tauri::command]
pub(crate) async fn preview_workbench_rules(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: memory::rules::Select,
) -> Result<serde_json::Value> {
    use tauri_plugin_dialog::DialogExt;
    run(window, scope, move |window, host, ctx| {
        focus(&window, false)?;
        let mut slot = host
            .rules_preview
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        *slot = None;
        let Some(dir) = window
            .dialog()
            .file()
            .set_title("选择项目所在文件夹，先预览规则")
            .blocking_pick_folder()
        else {
            return Ok(serde_json::Value::Null);
        };
        let path = dir.into_path().map_err(|_| UnsafeInput)?;
        let (plan, view) = ctx.preview_rules(&path, request)?;
        *slot = Some(plan);
        Ok(view)
    })
    .await
}

#[tauri::command]
pub(crate) async fn confirm_workbench_rules(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: memory::rules::Confirm,
) -> Result<serde_json::Value> {
    run(window, scope, move |window, host, ctx| {
        let _guard = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        focus(&window, false)?;
        let plan = host
            .rules_preview
            .try_lock()
            .map_err(|_| RewriteError::Stale)?
            .take()
            .ok_or(RewriteError::Stale)?;
        ctx.confirm_rules(plan, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn read_tool_catalog_drift(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<Value> {
    run(window, scope, |_, _, ctx| ctx.catalog_drift()).await
}

#[tauri::command]
pub(crate) async fn read_tool_catalog(
    window: Window,
    scope: Option<uuid::Uuid>,
    server_id: String,
) -> Result<serde_json::Value> {
    run(window, scope, move |_, host, ctx| {
        ctx.catalog(host, &server_id)
    })
    .await
}
#[tauri::command]
pub(crate) async fn probe_tool_catalog(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: catalog::Probe,
) -> Result<serde_json::Value> {
    run(window, scope, move |window, host, ctx| {
        let _single = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        ctx.probe_catalog(host, focus(&window, false)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn read_workbench_methods(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<Value> {
    run(window, scope, move |_window, _, ctx| ctx.methods_view()).await
}

#[tauri::command]
pub(crate) async fn update_workbench_methods(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: methods::Change,
) -> Result<Value> {
    run(window, scope, move |window, _, ctx| {
        ctx.update_methods(focus(&window, false)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn preview_workbench_method(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: methods::host::PreviewRequest,
) -> Result<Value> {
    run(window, scope, move |window, host, ctx| {
        ctx.preview_method(host, focus(&window, false)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn preview_method_export(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: methods::host::Pin,
) -> Result<Value> {
    run(window, scope, move |window, host, ctx| {
        ctx.preview_export(host, focus(&window, false)?, request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn export_workbench_method(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: methods::host::ExportRequest,
) -> Result<Value> {
    run(window, scope, move |window, host, ctx| {
        focus(&window, false)?;
        ctx.export_method(host, request, || {
            window
                .dialog()
                .file()
                .add_filter("工作方法", &["json"])
                .set_file_name("FyAgent 工作方法.json")
                .blocking_save_file()
                .map(|file| file.into_path().map_err(|_| UnsafeInput))
                .transpose()
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn import_workbench_method(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<Value> {
    run(window, scope, move |window, _, ctx| {
        focus(&window, false)?;
        let Some(file) = window
            .dialog()
            .file()
            .add_filter("工作方法", &["json"])
            .blocking_pick_file()
        else {
            return Ok(Value::Null);
        };
        ctx.import_method(
            focus(&window, false)?,
            &file.into_path().map_err(|_| UnsafeInput)?,
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn read_workbench_team(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<Value> {
    run(window, scope, move |_, host, ctx| {
        let _gate = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        ctx.read_team()
    })
    .await
}
#[tauri::command]
pub(crate) async fn preview_team_package(
    window: Window,
    scope: Option<uuid::Uuid>,
) -> Result<Value> {
    run(window, scope, move |window, host, ctx| {
        focus(&window, false)?;
        let Some(file) = window
            .dialog()
            .file()
            .add_filter("团队规范", &["json"])
            .blocking_pick_file()
        else {
            return Ok(Value::Null);
        };
        ctx.preview_team(
            host,
            focus(&window, false)?,
            &file.into_path().map_err(|_| UnsafeInput)?,
        )
    })
    .await
}
#[tauri::command]
pub(crate) async fn accept_team_package(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: team::Accept,
) -> Result<Value> {
    run(window, scope, move |window, host, ctx| {
        let _gate = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        ctx.accept_team(host, focus(&window, false)?, request)
    })
    .await
}
#[tauri::command]
pub(crate) async fn revoke_workbench_team(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: team::Revoke,
) -> Result<Value> {
    run(window, scope, move |window, host, ctx| {
        let _gate = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        ctx.revoke_team(focus(&window, false)?, request)
    })
    .await
}
#[tauri::command]
pub(crate) async fn preview_workbench_handoff(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: handoff::host::Request,
) -> std::result::Result<handoff::Preview, handoff::Gap> {
    run(window, scope, move |window, host, ctx| {
        let _review = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        Ok(ctx.preview_handoff(host, focus(&window, false)?, request))
    })
    .await
    .map_err(|_| handoff::Gap::Stale)?
}
#[tauri::command]
pub(crate) async fn prepare_workbench_handoff(
    window: Window,
    scope: Option<uuid::Uuid>,
    request: handoff::host::Prepare,
) -> std::result::Result<handoff::Draft, handoff::Gap> {
    run(window, scope, move |window, host, ctx| {
        let _review = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        Ok(ctx.prepare_handoff(host, focus(&window, false)?, request))
    })
    .await
    .map_err(|_| handoff::Gap::Stale)?
}

// The palette is available outside the workbench page, without renderer project
// data. Bind the currently selected project under the native project gate.
async fn in_palette<T: Send + 'static>(
    window: Window,
    operation: impl FnOnce(&Window, &AppState, Workspace) -> Result<T> + Send + 'static,
) -> Result<T> {
    if window.label() != "main" {
        return Err(UnsafeInput);
    }
    let epoch = current_epoch();
    tauri::async_runtime::spawn_blocking(move || {
        let state = window.try_state::<AppState>().ok_or(Unavailable)?;
        let host = window.try_state::<Host>().ok_or(Unavailable)?;
        let _gate = host
            .project_gate
            .try_read()
            .map_err(|_| RewriteError::Stale)?;
        let ctx = Workspace::open(state.db.clone())?;
        focus(&window, false)?;
        if epoch != current_epoch() {
            return Err(RewriteError::Stale);
        }
        operation(&window, &state, ctx)
    })
    .await
    .map_err(|_| Storage)?
}
#[tauri::command]
pub(crate) async fn begin_palette_import(window: Window) -> Result<uuid::Uuid> {
    in_palette(window, |w, _, ctx| ctx.begin_import(focus(w, true)?)).await
}
#[tauri::command]
pub(crate) async fn preview_palette_import(
    window: Window,
    ticket: uuid::Uuid,
) -> Result<palette::Preview> {
    in_palette(window, move |_, state, ctx| {
        ctx.preview_import(state, ticket, || {
            arboard::Clipboard::new()
                .and_then(|mut c| c.get_text())
                .map(zeroize::Zeroizing::new)
                .map_err(|_| UnsafeInput)
        })
    })
    .await
}
#[tauri::command]
pub(crate) fn cancel_palette_import(window: Window, ticket: uuid::Uuid) -> Result<()> {
    if window.label() != "main" {
        return Err(UnsafeInput);
    }
    palette::cancel(ticket);
    Ok(())
}
#[tauri::command]
pub(crate) async fn apply_palette_import(
    window: Window,
    ticket: uuid::Uuid,
    order_id: uuid::Uuid,
) -> Result<palette::Receipt> {
    use tauri::Emitter;
    in_palette(window, move |w, state, ctx| {
        ctx.apply_import(
            state,
            ticket,
            order_id,
            |model, key| super::provider::ProviderQuickSetupRequest::from_palette(model, key).ok(),
            |hint| {
                let _ = w.app_handle().emit("change-job://updated", hint);
            },
        )
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_palette_receipt(window: Window) -> Result<Vec<palette::History>> {
    in_palette(window, |_, _, ctx| ctx.import_receipt()).await
}

// Persona revisions bind the native profile and active project. A preview
// permits one confirmation and carries no renderer-provided filesystem paths.
#[tauri::command]
pub(crate) async fn persona_read(window: Window, request: persona::Read) -> Result<persona::State> {
    run_local(window, move |_, _, ctx| ctx.persona_read(request.scope)).await
}

#[tauri::command]
pub(crate) async fn persona_save(window: Window, request: persona::Save) -> Result<persona::State> {
    run_local(window, move |window, host, ctx| {
        let _gate = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        focus(&window, false)?;
        ctx.persona_save(request)
    })
    .await
}

#[tauri::command]
pub(crate) async fn persona_preview(
    window: Window,
    request: persona::Preview,
) -> Result<persona::Report> {
    run_local(window, move |window, host, ctx| {
        focus(&window, false)?;
        let mut slot = host
            .persona_preview
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        *slot = None;
        let root = if request.scope == persona::Scope::Project {
            Some(
                window
                    .dialog()
                    .file()
                    .set_title("选择项目文件夹，先预览将要写入的内容")
                    .blocking_pick_folder()
                    .ok_or(Unavailable)?
                    .into_path()
                    .map_err(|_| UnsafeInput)?,
            )
        } else {
            None
        };
        let (plan, report) = ctx.persona_preview(request, root)?;
        host.persona_control.arm(report.token);
        *slot = plan;
        Ok(report)
    })
    .await
}

#[tauri::command]
pub(crate) async fn persona_apply(
    window: Window,
    webview: tauri::Webview,
    request: persona::Apply,
    on_progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<persona::Report> {
    let channel = on_progress.map(|id| id.channel_on(webview));
    run_local(window, move |window, host, ctx| {
        let _gate = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        focus(&window, false)?;
        let mut slot = host
            .persona_preview
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        slot.as_ref()
            .ok_or(RewriteError::Stale)?
            .verify(request.token)?;
        ctx.persona_apply(
            slot.take().ok_or(RewriteError::Stale)?,
            &host.persona_control,
            |event| {
                if let Some(channel) = &channel {
                    let _ = channel.send(event);
                }
            },
        )
    })
    .await
}

// Cancellation must not queue behind the transaction or the preview lock.
#[tauri::command]
pub(crate) fn persona_cancel(window: Window, request: persona::Apply) -> Result<bool> {
    if window.label() != "main" {
        return Err(UnsafeInput);
    }
    let host = window.try_state::<Host>().ok_or(Unavailable)?;
    Ok(host.persona_control.cancel(request.token))
}

#[tauri::command]
pub(crate) async fn persona_undo(
    window: Window,
    request: persona::Undo,
) -> Result<persona::Report> {
    run_local(window, move |window, host, ctx| {
        let _gate = host
            .review_gate
            .try_lock()
            .map_err(|_| RewriteError::Stale)?;
        focus(&window, false)?;
        ctx.persona_undo(request)
    })
    .await
}
