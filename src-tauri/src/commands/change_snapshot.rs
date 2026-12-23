//! Confirmation paths narrow an undo to conflicts shown by the client.
//! The native snapshot ID determines the restore targets.
use crate::error::AppError;
use crate::services::batch_toggle::recorded::Request as AssignmentWrite;
use crate::services::change_snapshot::{self, ChangeSnapshotSummary, UndoChangeSnapshotResult};
use crate::services::snapshot_domains::ManagedSnapshotDomain;
use crate::store::AppState;
use tauri::{AppHandle, Manager};

#[tauri::command]
pub(crate) async fn preview_assignment_write(
    app_handle: AppHandle,
    request: AssignmentWrite,
    verify_only: Option<bool>,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or("应用状态不可用")?;
        if verify_only==Some(true){
            return Ok(serde_json::json!({"operationId":request.operation_id,"verified":request.verify(&state).unwrap_or(false)}));
        }
        request
            .preview(&state)
            .map(|ticket|serde_json::json!(ticket))
            .map_err(|_| "无法核对当前配置，请刷新后重试".to_owned())
    })
    .await
    .map_err(|_| "未能完成检查，尚未更改配置".to_owned())?
}

#[tauri::command]
pub(crate) async fn apply_assignment_write(
    app_handle: AppHandle,
    request: AssignmentWrite,
    write: change_snapshot::receipts::WriteRequest,
) -> Result<change_snapshot::receipts::OperationReceipt, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or("应用状态不可用")?;
        request
            .execute(&state, &write)
            .map_err(|_| "无法确认分配结果，请先核对当前配置".to_owned())
    })
    .await
    .map_err(|_| "暂时无法核对结果，请勿重复提交".to_owned())?
}

#[tauri::command]
pub(crate) async fn preview_user_config_write(
    app_handle: AppHandle,
    request: change_snapshot::config_write::UserConfigWrite,
) -> Result<change_snapshot::receipts::WriteRequest, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or("应用状态不可用")?;
        change_snapshot::config_write::preview_user_config_write(&state, request)
            .map_err(|_| "无法核对当前配置，请刷新后重试".to_owned())
    })
    .await
    .map_err(|_| "未能完成检查，尚未更改配置".to_owned())?
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn get_write_operation_receipt(
    app_handle: AppHandle,
    operation_id: String,
    resolve_assignment: Option<bool>,
) -> Result<Option<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| AppError::Config("应用状态不可用".into()))?;
        crate::services::batch_toggle::recorded::lookup(
            &state,
            &operation_id,
            resolve_assignment.unwrap_or(false),
        )
    })
    .await
    .map_err(|_| "暂时无法核对结果，请勿重复提交".to_owned())?
    .map_err(|_| "未能读取操作记录，请先核对当前配置".to_owned())
}

#[tauri::command]
pub(crate) async fn preview_interrupted_config(
    app_handle: AppHandle,
    snapshot_id: String,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or("应用状态不可用")?;
        change_snapshot::config_write::preview_interrupted_config(&state, &snapshot_id)
            .map_err(|_| "无法核对这次更改，请刷新变更历史后重试".to_owned())
    })
    .await
    .map_err(|_| "未能读取当前配置，请稍后再试".to_owned())?
}

#[tauri::command]
pub(crate) async fn keep_interrupted_config(
    app_handle: AppHandle,
    snapshot_id: String,
    review_id: String,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or("应用状态不可用")?;
        change_snapshot::config_write::keep_interrupted_config(&state, &snapshot_id, &review_id)
            .map_err(|_| "未能确认当前配置，请刷新变更历史并重新核对".to_owned())
    })
    .await
    .map_err(|_| "无法确认结果，请刷新变更历史".to_owned())?
}

#[tauri::command]
pub(crate) async fn preview_legacy_snapshot_cleanup(
) -> Result<change_snapshot::LegacyCleanupPreview, String> {
    tauri::async_runtime::spawn_blocking(change_snapshot::preview_legacy_cleanup)
        .await
        .map_err(|_| "无法检查旧版变更记录，请稍后重试".to_owned())?
        .map_err(|_| "无法读取本机变更历史，请检查应用数据目录".to_owned())
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn confirm_legacy_snapshot_cleanup(
    preview_id: String,
) -> Result<change_snapshot::LegacyCleanupReceipt, String> {
    if uuid::Uuid::parse_str(&preview_id).is_err() {
        return Err("请重新检查旧版变更记录".to_owned());
    }
    tauri::async_runtime::spawn_blocking(move || {
        change_snapshot::confirm_legacy_cleanup(&preview_id)
    })
    .await
    .map_err(|_| "暂时无法确认清理结果，请重新检查".to_owned())?
    .map_err(|_| "清理结果待核对，请重新检查本机变更历史".to_owned())
}

#[tauri::command]
pub(crate) async fn list_change_snapshots(
    limit: Option<usize>,
) -> Result<Vec<ChangeSnapshotSummary>, String> {
    tauri::async_runtime::spawn_blocking(move || change_snapshot::list(limit))
        .await
        .map_err(|_| "无法读取变更历史".to_owned())?
        .map_err(|_| "无法读取本机变更历史，请检查应用数据目录".to_owned())
}

#[tauri::command]
pub(crate) async fn undo_change_snapshot(
    app_handle: AppHandle,
    snapshot_id: String,
    force_overwrite_external: Option<bool>,
    expected_conflict_paths: Option<Vec<String>>,
    expected_conflict_review_id: Option<String>,
) -> Result<UndoChangeSnapshotResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or("应用状态不可用")?;
        let result = change_snapshot::undo_reviewed(
            &snapshot_id,
            force_overwrite_external.unwrap_or(false),
            expected_conflict_paths.as_deref(),
            expected_conflict_review_id.as_deref(),
            &ManagedSnapshotDomain(&state),
        )
        .map_err(map_undo_error)?;
        refresh_tray_after_undo(&result.status, || {
            crate::tray::refresh_tray_menu(&app_handle)
        });
        Ok(result)
    })
    .await
    .map_err(|_| "无法撤销变更".to_owned())?
}

fn map_undo_error(error: AppError) -> String {
    match error {
        AppError::Config(code) if code == "snapshot_not_found" || code == "snapshot_invalid_id" => {
            "找不到这条变更记录，请刷新历史列表".to_owned()
        }
        AppError::Config(code) if code == "snapshot_compensation_incomplete" => {
            "撤销中断，请检查受影响的文件和当前配置".to_owned()
        }
        AppError::Config(code) if code == "snapshot_target_unrestorable" => {
            "目标路径类型已变更或包含受保护凭证，无法自动撤销，请先检查目标文件".to_owned()
        }
        AppError::Config(code) if code == "snapshot_undo_compensated" => {
            "上次中断的撤销已自动回滚，请核对当前配置后再决定是否重试".to_owned()
        }
        _ => "无法安全撤销这次变更，请重新读取当前配置".to_owned(),
    }
}

fn refresh_tray_after_undo(status: &str, refresh: impl FnOnce()) {
    if status == "undone" {
        refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_refreshes_once_after_a_successful_undo() {
        let mut refreshes = 0;
        for status in ["conflict", "undone", "already_undone"] {
            refresh_tray_after_undo(status, || refreshes += 1);
        }
        assert_eq!(refreshes, 1);
    }

    #[test]
    fn map_undo_error_exposes_only_safe_chinese_messages() {
        let unrestorable = map_undo_error(AppError::Config("snapshot_target_unrestorable".into()));
        assert!(!unrestorable.contains("snapshot_"));
        assert!(unrestorable.contains("无法自动撤销"));

        let compensated = map_undo_error(AppError::Config("snapshot_undo_compensated".into()));
        assert!(!compensated.contains("snapshot_"));
        assert!(compensated.contains("已自动回滚"));

        let cross_db = map_undo_error(AppError::Conflict("raw internal conflict".into()));
        assert_eq!(cross_db, "无法安全撤销这次变更，请重新读取当前配置");
    }
}

#[tauri::command]
pub(crate) async fn list_pending_assignments(
    app_handle: AppHandle,
    kind: String,
) -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or("应用状态不可用")?;
        crate::services::batch_toggle::recorded::pending(&state, &kind)
            .map_err(|_| "暂时无法核对上一次分配，请刷新后再试".to_owned())
    })
    .await
    .map_err(|_| "未能读取分配记录".to_owned())?
}

#[tauri::command]
pub(crate) async fn acknowledge_assignment(
    app_handle: AppHandle,
    operation_id: String,
    delivery_id: Option<String>,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or("应用状态不可用")?;
        use crate::services::batch_toggle::recorded;
        let record = recorded::acknowledge(&state, &operation_id, delivery_id.as_deref())
            .map_err(|_| "暂时无法核对上一次分配，请刷新后再试".to_owned())?;
        if let Some(delivery_id) = delivery_id {
            return Ok(serde_json::json!({"operationId":operation_id,"deliveryId":delivery_id,"delivered":true}));
        }
        Ok(serde_json::json!({"operationId":operation_id,"acknowledged":true,"record":record,"deliveryId":recorded::delivery_id(&record)}))
    })
    .await
    .map_err(|_| "未能确认分配记录".to_owned())?
}
