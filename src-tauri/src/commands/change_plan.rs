use tauri::{AppHandle, Emitter, Manager};

use super::provider::ProviderQuickSetupRequest;
use crate::app_config::AppType;
use crate::services::change_plan::{
    write_workbuddy_save_locked, ApplyChangePlanOutcome, CancelChangeJobOutcome,
    ChangeJobEventHint, ChangeJobSnapshot, ChangePlan, ChangePlanErrorCode, ChangePlanService,
    WriterReceipt,
};
use crate::services::change_plan::{ChangeReceiptPage, ChangeReceiptQuery};
use crate::services::provider::headers::{
    self, HeaderApply, HeaderContext, HeaderDraft, HeaderError, HeaderSummary,
};
use crate::services::workbuddy::types::SaveWorkBuddyModelsRequest;
use crate::services::ProviderService;
use crate::store::AppState;

#[derive(serde::Serialize)]
#[serde(untagged)]
pub(crate) enum PlanCommandError {
    Plan(ChangePlanErrorCode),
    Header(HeaderError),
}
impl From<ChangePlanErrorCode> for PlanCommandError {
    fn from(value: ChangePlanErrorCode) -> Self {
        Self::Plan(value)
    }
}

const CODEX_QUICK: &str = "fyagent-v2-quick-setup-codex";

pub(crate) fn recover_provider_headers(state: &AppState) -> Result<(), HeaderError> {
    headers::reconcile(state, &HeaderContext::for_database(&state.db), CODEX_QUICK)
}

#[tauri::command]
pub(crate) async fn get_provider_header_summary(
    state: tauri::State<'_, AppState>,
    provider_id: String,
) -> Result<HeaderSummary, HeaderError> {
    if provider_id != CODEX_QUICK {
        return Err(headers::HeaderCode::UnsupportedClient.into());
    }
    headers::summary(
        &state,
        &HeaderContext::for_database(&state.db),
        &provider_id,
    )
}

#[tauri::command]
pub(crate) async fn retry_provider_headers(
    state: tauri::State<'_, AppState>,
) -> Result<HeaderSummary, HeaderError> {
    recover_provider_headers(&state)?;
    get_provider_header_summary(state, CODEX_QUICK.into()).await
}

#[tauri::command]
pub async fn create_codex_provider_switch_plan(
    app_handle: AppHandle,
    target_provider_id: String,
) -> Result<ChangePlan, ChangePlanErrorCode> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(ChangePlanErrorCode::Internal)?;
        ChangePlanService::plan_codex_switch(&state, &target_provider_id)
    })
    .await
    .map_err(|_| ChangePlanErrorCode::Internal)?
}

#[tauri::command]
pub(crate) async fn create_codex_provider_upsert_plan(
    app_handle: AppHandle,
    request: ProviderQuickSetupRequest,
    credential_storage: Option<crate::provider::ProviderStorageIntent>,
    request_header_draft: Option<HeaderDraft>,
) -> Result<ChangePlan, PlanCommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(ChangePlanErrorCode::Internal)?;
        let mut provider = request
            .into_provider(&AppType::Codex)
            .map_err(|_| ChangePlanErrorCode::InvalidConfiguration)?;
        if let Some(choice) = credential_storage {
            provider
                .meta
                .get_or_insert_with(Default::default)
                .native_storage = Some(choice);
        }
        match request_header_draft {
            Some(draft) => ChangePlanService::plan_codex_upsert_with_headers(
                &state,
                provider,
                draft,
                HeaderContext::for_database(&state.db),
            )
            .map_err(PlanCommandError::Header),
            None => ChangePlanService::plan_codex_upsert(&state, provider)
                .map_err(PlanCommandError::Plan),
        }
    })
    .await
    .map_err(|_| ChangePlanErrorCode::Internal)?
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviousPlan {
    plan_id: String,
    plan_digest: String,
}

#[tauri::command]
pub async fn create_workbuddy_save_plan(
    app_handle: AppHandle,
    request: SaveWorkBuddyModelsRequest,
    previous_plan: Option<PreviousPlan>,
) -> Result<ChangePlan, ChangePlanErrorCode> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(ChangePlanErrorCode::Internal)?;
        match previous_plan {
            Some(previous) => ChangePlanService::repreview_workbuddy_save(
                &state,
                request,
                &previous.plan_id,
                &previous.plan_digest,
            ),
            None => ChangePlanService::plan_workbuddy_save(&state, request),
        }
    })
    .await
    .map_err(|_| ChangePlanErrorCode::Internal)?
}

#[tauri::command]
pub async fn create_workbuddy_subscription_plan(
    app_handle: AppHandle,
    request: crate::services::workbuddy::types::SaveWorkBuddySubscriptionRequest,
) -> Result<ChangePlan, ChangePlanErrorCode> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(ChangePlanErrorCode::Internal)?;
        ChangePlanService::plan_workbuddy_subscription(&state, request)
    })
    .await
    .map_err(|_| ChangePlanErrorCode::Internal)?
}

#[tauri::command]
pub(crate) async fn apply_change_plan(
    app_handle: AppHandle,
    plan_id: String,
    plan_digest: String,
    request_header_approval: Option<HeaderApply>,
) -> Result<ApplyChangePlanOutcome, PlanCommandError> {
    let app_for_work = app_handle.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_for_work
            .try_state::<AppState>()
            .ok_or(ChangePlanErrorCode::Internal)?;
        let app_for_events = app_for_work.clone();
        let run = || {
            ChangePlanService::apply_with_writers(
                &state,
                &plan_id,
                &plan_digest,
                |target_provider_id| {
                    ProviderService::with_live_config_result(AppType::Codex, || {
                        ProviderService::switch_with_lock_held(
                            &state,
                            AppType::Codex,
                            target_provider_id,
                        )
                        .map(|_| true)
                    })
                    .map(|result| WriterReceipt {
                        live_config_changed: result.live_config_changed,
                    })
                },
                |provider| {
                    ProviderService::apply_quick_setup_with_lock_held(
                        &state,
                        AppType::Codex,
                        provider,
                    )
                    .map(|result| WriterReceipt {
                        live_config_changed: result.live_config_changed,
                    })
                },
                write_workbuddy_save_locked,
                move |hint: ChangeJobEventHint| {
                    let _ = app_for_events.emit("change-job://updated", hint);
                },
            )
        };
        match request_header_approval {
            Some(approval) => ChangePlanService::with_header_approval(
                &state,
                &plan_id,
                &plan_digest,
                approval,
                HeaderContext::for_database(&state.db),
                run,
            )
            .map_err(PlanCommandError::Header),
            None => run().map_err(PlanCommandError::Plan),
        }
    })
    .await
    .map_err(|_| ChangePlanErrorCode::Internal)?
}

#[tauri::command]
pub async fn cancel_change_job(
    app_handle: AppHandle,
    job_id: String,
) -> Result<CancelChangeJobOutcome, ChangePlanErrorCode> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(ChangePlanErrorCode::Internal)?;
        ChangePlanService::cancel_job(&state, &job_id)
    })
    .await
    .map_err(|_| ChangePlanErrorCode::Internal)?
}

#[tauri::command]
pub async fn read_change_plan_receipts(
    app_handle: AppHandle,
    input: ChangeReceiptQuery,
) -> Result<ChangeReceiptPage, ChangePlanErrorCode> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(ChangePlanErrorCode::Internal)?;
        ChangePlanService::read_receipts(&state, input)
    })
    .await
    .map_err(|_| ChangePlanErrorCode::Internal)?
}

#[tauri::command]
pub async fn get_change_job(
    app_handle: AppHandle,
    job_id: String,
) -> Result<ChangeJobSnapshot, ChangePlanErrorCode> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(ChangePlanErrorCode::Internal)?;
        let app_for_events = app_handle.clone();
        ChangePlanService::get_job_with_observer(&state, &job_id, move |hint| {
            let _ = app_for_events.emit("change-job://updated", hint);
        })
    })
    .await
    .map_err(|_| ChangePlanErrorCode::Internal)?
}

#[tauri::command]
pub async fn list_recoverable_change_jobs(
    app_handle: AppHandle,
) -> Result<Vec<ChangeJobSnapshot>, ChangePlanErrorCode> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(ChangePlanErrorCode::Internal)?;
        let app_for_events = app_handle.clone();
        ChangePlanService::list_recoverable_jobs_with_observer(&state, move |hint| {
            let _ = app_for_events.emit("change-job://updated", hint);
        })
    })
    .await
    .map_err(|_| ChangePlanErrorCode::Internal)?
}
