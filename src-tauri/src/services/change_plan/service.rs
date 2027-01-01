mod codex_apply;
mod codex_plan;
pub(crate) mod palette;
mod readback;
mod recovery;
mod workbuddy_save;
mod workbuddy_subscription;

use super::codex_review::Review;
use super::workbuddy_merge::Draft as WorkBuddyDraft;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;
use serde_json::{json, Value};

use crate::app_config::AppType;
use crate::provider::Provider;
use crate::services::provider::headers::{
    HeaderApply, HeaderCode, HeaderContext, HeaderDraft, HeaderError, HeaderPlan,
};
use crate::services::provider::{
    build_codex_switch_target_live_projection, inspect_codex_switch_environment, CodexSwitchIntent,
    QUICK_SETUP_CODEX_PROVIDER_ID,
};
use crate::services::workbuddy::subscription::{self, SubscriptionDraft};
use crate::services::workbuddy::types::WorkBuddyConfigFormat;
use crate::services::workbuddy::types::{
    SaveWorkBuddySubscriptionRequest, WorkBuddySubscriptionSource,
};
use crate::services::workbuddy::url::{
    normalize_workbuddy_base_url, reject_url_credential_collision,
};
use crate::services::workbuddy::{
    credential_matches_model_id, current_paths, load_workbuddy_files, normalized_target_ids,
    save_workbuddy_models_at_locked, write_lock, SaveWorkBuddyModelsOutcome,
    SaveWorkBuddyModelsRequest,
};
use crate::services::ProviderService;
use crate::store::AppState;

use super::adapter::{
    descriptor_for_operation, ChangeAdapter, CodexExecutionAdapter, CodexProviderSwitchAdapter,
    CodexProviderUpsertAdapter, CodexSwitchSnapshot, WorkBuddySaveAdapter, WorkBuddySaveSnapshot,
};
use super::domain::*;
use super::projection::{
    credential_neutral_codex_projection, digest_json, digest_serializable,
    provider_definition_digest, workbuddy_baseline_digest, workbuddy_file_digest,
};
use super::sanitize::is_safe_opaque_id;
use readback::{classify_job, classify_workbuddy_job, recorded_writer_failure, set_resource};
use recovery::{job_hint, normalize_job_projection, persist_transition, set_step};
use workbuddy_subscription::classify_subscription_job;
#[cfg(all(test, any(target_os = "windows", target_os = "macos")))]
use workbuddy_subscription::subscription_drafts;

#[derive(Debug, Clone, Serialize)]
struct BaselineDigestInput<'a> {
    contract: &'a str,
    db_current_provider_id: &'a Option<String>,
    device_current_provider_id: &'a Option<String>,
    current_definition_digest: &'a Option<String>,
    target_provider_id: &'a str,
    target_definition_digest: &'a str,
    live_projection_digest: &'a str,
    reviewed_input_revision: uuid::Uuid,
    switch_mode_code: &'a str,
}

#[derive(Debug, Clone)]
pub(crate) struct CodexSwitchInspection {
    review: Arc<super::codex_review::Review>,
    pub db_current_provider_id: Option<String>,
    pub device_current_provider_id: Option<String>,
    pub target: Provider,
    pub target_definition_digest: String,
    pub live_projection_digest: String,
    pub live_projection_available: bool,
    pub target_projection_digest: String,
    pub baseline_digest: String,
    pub secret_capability: SecretCapabilityResult,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkBuddySaveInspection {
    pub exists: bool,
    pub format: WorkBuddyConfigFormat,
    pub revision: Option<String>,
    pub config_digest: String,
    pub backup_digest: String,
    pub backup_exists: bool,
    pub existing_update_ids: Vec<String>,
    pub canonical_base_url: String,
    pub target_model_ids: Vec<String>,
    pub baseline_digest: String,
    pub target_projection_digest: String,
}

pub struct ChangePlanService;

const EXECUTION_CANCEL_SAFE: u8 = 0;
const EXECUTION_WRITE_CLAIMED: u8 = 1;
const EXECUTION_CANCELLED: u8 = 2;
const EXECUTION_TERMINAL: u8 = 3;

struct ExecutionGate {
    gui: bool,
    state: AtomicU8,
}

impl ExecutionGate {
    fn new(gui: bool) -> Self {
        Self {
            gui,
            state: AtomicU8::new(EXECUTION_CANCEL_SAFE),
        }
    }

    fn request_cancel(&self) -> ChangeCancelCode {
        match self.state.compare_exchange(
            EXECUTION_CANCEL_SAFE,
            EXECUTION_CANCELLED,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) | Err(EXECUTION_CANCELLED) => ChangeCancelCode::Accepted,
            Err(EXECUTION_TERMINAL) => ChangeCancelCode::AlreadyTerminal,
            Err(_) => ChangeCancelCode::CommitPointPassed,
        }
    }

    fn claim_managed_write(&self) -> bool {
        self.state
            .compare_exchange(
                EXECUTION_CANCEL_SAFE,
                EXECUTION_WRITE_CLAIMED,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
    }

    fn mark_terminal(&self) {
        self.state.store(EXECUTION_TERMINAL, Ordering::SeqCst);
    }
}

fn active_executions() -> &'static Mutex<HashMap<String, Arc<ExecutionGate>>> {
    static EXECUTIONS: OnceLock<Mutex<HashMap<String, Arc<ExecutionGate>>>> = OnceLock::new();
    EXECUTIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn active_execution_gate(job_id: &str) -> Option<Arc<ExecutionGate>> {
    active_executions()
        .lock()
        .ok()
        .and_then(|executions| executions.get(job_id).cloned())
}

struct ActiveExecutionRegistration {
    job_id: String,
    gate: Arc<ExecutionGate>,
}

impl ActiveExecutionRegistration {
    fn register(job_id: &str, gui: bool) -> Result<Self, ChangePlanErrorCode> {
        let gate = Arc::new(ExecutionGate::new(gui));
        let mut executions = active_executions()
            .lock()
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        if executions
            .insert(job_id.to_string(), gate.clone())
            .is_some()
        {
            return Err(ChangePlanErrorCode::Internal);
        }
        Ok(Self {
            job_id: job_id.to_string(),
            gate,
        })
    }
}

impl Drop for ActiveExecutionRegistration {
    fn drop(&mut self) {
        if let Ok(mut executions) = active_executions().lock() {
            if executions
                .get(&self.job_id)
                .is_some_and(|current| Arc::ptr_eq(current, &self.gate))
            {
                executions.remove(&self.job_id);
            }
        }
    }
}

struct CodexApplyIdentity<'a> {
    plan_id: &'a str,
    plan_digest: &'a str,
    now: i64,
}

// The header data stays in memory. A route match after a restart is
// insufficient evidence of the header operation.
pub(crate) const HEADER_CONTRACT: &str = "codex-provider-headers-v1";

impl ChangePlanService {
    #[cfg(test)]
    pub(crate) fn apply_codex_switch_at_with_writer<F, E>(
        state: &AppState,
        plan_id: &str,
        plan_digest: &str,
        now: i64,
        writer: F,
    ) -> Result<ApplyChangePlanOutcome, ChangePlanErrorCode>
    where
        F: FnOnce(&str) -> Result<WriterReceipt, E>,
    {
        Self::apply_codex_switch_at_with_writer_observer_and_fault(
            state,
            plan_id,
            plan_digest,
            now,
            writer,
            |_| {},
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn apply_codex_switch_at_with_writer_observer_and_fault<F, E, O>(
        state: &AppState,
        plan_id: &str,
        plan_digest: &str,
        now: i64,
        writer: F,
        observer: O,
        injected_fault: Option<ChangeFaultPoint>,
    ) -> Result<ApplyChangePlanOutcome, ChangePlanErrorCode>
    where
        F: FnOnce(&str) -> Result<WriterReceipt, E>,
        O: Fn(ChangeJobEventHint),
    {
        let writer = move |target: &str| writer(target).map_err(|_| ());
        Self::apply_registered_inner(
            state,
            CodexApplyIdentity {
                plan_id,
                plan_digest,
                now,
            },
            writer,
            |_| Err(()),
            observer,
            injected_fault,
        )
    }

    /// Apply using lock-held writers. Codex operations take the Provider
    /// mutation guard; WorkBuddy operations take the WorkBuddy write lock
    /// instead and never acquire the Codex lock.
    pub(crate) fn apply_with_writers<FS, FU, FW, ES, EU, EW, O>(
        state: &AppState,
        plan_id: &str,
        plan_digest: &str,
        switch_writer: FS,
        upsert_writer: FU,
        workbuddy_writer: FW,
        observer: O,
    ) -> Result<ApplyChangePlanOutcome, ChangePlanErrorCode>
    where
        FS: FnOnce(&str) -> Result<WriterReceipt, ES>,
        FU: FnOnce(Provider) -> Result<WriterReceipt, EU>,
        FW: FnOnce(SaveWorkBuddyModelsRequest) -> Result<WriterReceipt, EW>,
        O: Fn(ChangeJobEventHint),
    {
        if let Some(existing) = Self::idempotent_replay_if_consumed(state, plan_id, plan_digest)? {
            return Ok(existing);
        }
        let stored = state
            .db
            .get_stored_change_plan(plan_id)
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        let Some(stored) = stored else {
            return Ok(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::PlanNotFound,
            ));
        };
        let identity = CodexApplyIdentity {
            plan_id,
            plan_digest,
            now: chrono::Utc::now().timestamp(),
        };
        match stored.public.operation {
            ChangeOperation::WorkbuddySubscriptionSave => {
                Self::apply_workbuddy_subscription_inner(state, identity, observer, None)
            }
            ChangeOperation::WorkbuddyModelsSave => {
                drop(switch_writer);
                drop(upsert_writer);
                Self::apply_workbuddy_inner(
                    state,
                    identity,
                    move |request| workbuddy_writer(request).map_err(|_| ()),
                    observer,
                    None,
                )
            }
            ChangeOperation::CodexProviderSwitch
            | ChangeOperation::CodexProviderUpsertAndSwitch => {
                drop(workbuddy_writer);
                Self::apply_registered_inner(
                    state,
                    identity,
                    move |target| switch_writer(target).map_err(|_| ()),
                    move |provider| upsert_writer(provider).map_err(|_| ()),
                    observer,
                    None,
                )
            }
        }
    }

    fn idempotent_replay_if_consumed(
        state: &AppState,
        plan_id: &str,
        plan_digest: &str,
    ) -> Result<Option<ApplyChangePlanOutcome>, ChangePlanErrorCode> {
        Self::replay_with_contract(state, plan_id, plan_digest, CHANGE_PLAN_CONTRACT_VERSION)
    }

    fn replay_with_contract(
        state: &AppState,
        plan_id: &str,
        plan_digest: &str,
        contract: &str,
    ) -> Result<Option<ApplyChangePlanOutcome>, ChangePlanErrorCode> {
        let stored = state
            .db
            .get_stored_change_plan(plan_id)
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        let Some(stored) = stored else {
            return Ok(Some(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::PlanNotFound,
            )));
        };
        if stored.public.plan_digest != plan_digest {
            return Ok(Some(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::InvalidDigest,
            )));
        }
        if stored.public.status != ChangePlanStatus::Consumed {
            return Ok(None);
        }
        if stored.contract_digest != contract
            || stored.public.adapter != descriptor_for_operation(stored.public.operation)
        {
            return Ok(Some(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::Stale,
            )));
        }
        if stored.public.plan_digest != approval_for(&stored.public) {
            return Ok(Some(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::Stale,
            )));
        }
        let mut job = state
            .db
            .get_change_job_by_plan_id(plan_id)
            .map_err(|_| ChangePlanErrorCode::Internal)?
            .ok_or(ChangePlanErrorCode::Internal)?;
        normalize_job_projection(&mut job);
        Ok(Some(ApplyChangePlanOutcome {
            kind: ChangeApplyOutcomeKind::IdempotentReplay,
            job: Some(job),
            error_code: None,
        }))
    }
}

impl CodexSwitchInspection {
    fn is_fully_target(&self) -> bool {
        self.db_current_provider_id.as_ref() == Some(&self.target.id)
            && self.device_current_provider_id.as_ref() == Some(&self.target.id)
            && self.live_projection_available
            && self.live_projection_digest == self.target_projection_digest
    }
}

fn codex_live_projection_digest(home: &std::path::Path, projection: &Value) -> String {
    // A configuration-directory change must invalidate a preview even when the
    // new directory happens to contain the same routing/model values. Neither
    // the physical path nor credential bytes are persisted in the public plan.
    let destination = digest_json(
        "fyagent.change-plan.codex-destination.v1",
        &json!(home.to_string_lossy()),
    );
    digest_json(
        "fyagent.change-plan.codex-live.v3",
        &json!({ "destination": destination, "projection": projection }),
    )
}

pub(crate) fn inspect_codex_switch(
    state: &AppState,
    target_provider_id: &str,
    intent: CodexSwitchIntent,
) -> Result<CodexSwitchInspection, ChangePlanErrorCode> {
    if !is_safe_opaque_id(target_provider_id) {
        return Err(ChangePlanErrorCode::InvalidTarget);
    }
    let target = state
        .db
        .get_provider_by_id(target_provider_id, AppType::Codex.as_str())
        .map_err(|_| ChangePlanErrorCode::Internal)?
        .ok_or(ChangePlanErrorCode::TargetNotFound)?;
    inspect_codex_intended_provider(state, target, intent)
}

// Direct plans cannot attest a change to the separate proxy route or stack.
// The existing connection mode flow owns those writes and their readback.
fn require_direct_mode() -> Result<(), ChangePlanErrorCode> {
    let mode =
        crate::mode::state::mode_state(&crate::live::engine::DeviceStore::for_device(), "codex")
            .map_err(|_| ChangePlanErrorCode::InvalidConfiguration)?;
    if mode.is_proxy() {
        return Err(ChangePlanErrorCode::ProxyRouteRequired);
    }
    Ok(())
}

pub(crate) fn inspect_codex_intended_provider(
    state: &AppState,
    target: Provider,
    intent: CodexSwitchIntent,
) -> Result<CodexSwitchInspection, ChangePlanErrorCode> {
    require_direct_mode()?;
    if !is_safe_opaque_id(&target.id) {
        return Err(ChangePlanErrorCode::InvalidTarget);
    }
    let Some(target_settings) = target.settings_config.as_object() else {
        return Err(ChangePlanErrorCode::InvalidConfiguration);
    };
    if let Some(config_value) = target_settings.get("config") {
        let Some(config_text) = config_value.as_str() else {
            return Err(ChangePlanErrorCode::InvalidConfiguration);
        };
        if config_text.parse::<toml::Table>().is_err() {
            return Err(ChangePlanErrorCode::InvalidConfiguration);
        }
    }
    let db_current_provider_id = validate_optional_provider_id(
        state
            .db
            .get_current_provider(AppType::Codex.as_str())
            .map_err(|_| ChangePlanErrorCode::Internal)?,
    )?;
    let device_current_provider_id =
        validate_optional_provider_id(crate::settings::get_current_provider(&AppType::Codex))?;
    // Match the direct writer without repairing a stale device preference during a preview.
    let read_provider = |id: &String| {
        state
            .db
            .get_provider_by_id(id, AppType::Codex.as_str())
            .map_err(|_| ChangePlanErrorCode::Internal)
    };
    let current = match device_current_provider_id
        .as_ref()
        .map(read_provider)
        .transpose()?
        .flatten()
    {
        Some(provider) => Some(provider),
        None => db_current_provider_id
            .as_ref()
            .map(|id| read_provider(id)?.ok_or(ChangePlanErrorCode::Internal))
            .transpose()?,
    };
    let current_definition_digest = current
        .as_ref()
        .map(provider_definition_digest)
        .transpose()?;
    let target_definition_digest = provider_definition_digest(&target)
        .map_err(|_| ChangePlanErrorCode::InvalidConfiguration)?;
    let environment = inspect_codex_switch_environment(state).map_err(credential_failure)?;
    // Inspect before building the live projection, which also requires a key.
    // Both preview and apply must return the same cause without starting a writer.
    let secret_capability = prove_codex_target_credential_capability(
        state,
        &target,
        environment.preserved_strict_login,
    )?;
    let live_projection = credential_neutral_codex_projection(&environment.live_settings)
        .map_err(|_| ChangePlanErrorCode::InvalidConfiguration)?;
    let codex_home = crate::codex_config::get_codex_config_dir();
    let live_projection_digest = codex_live_projection_digest(&codex_home, &live_projection);
    let live_projection_available = true;
    let target_live_projection = build_codex_switch_target_live_projection(
        state,
        &target,
        current.as_ref(),
        intent,
        &environment,
    )
    .map_err(credential_failure)?;
    let target_projection = credential_neutral_codex_projection(&target_live_projection)
        .map_err(|_| ChangePlanErrorCode::InvalidConfiguration)?;
    let target_projection_digest = codex_live_projection_digest(&codex_home, &target_projection);
    let review =
        super::codex_review::Review::capture(&environment.live_settings, &target_live_projection)?;
    let baseline_digest = digest_serializable(
        "fyagent.change-plan.baseline.v2",
        &BaselineDigestInput {
            contract: CHANGE_PLAN_CONTRACT_VERSION,
            db_current_provider_id: &db_current_provider_id,
            device_current_provider_id: &device_current_provider_id,
            current_definition_digest: &current_definition_digest,
            target_provider_id: &target.id,
            target_definition_digest: &target_definition_digest,
            live_projection_digest: &live_projection_digest,
            reviewed_input_revision: review.revision()?,
            switch_mode_code: environment.mode_code(),
        },
    )?;
    let baseline_digest = if let Some(storage) = target.meta.as_ref().and_then(|m| m.native_storage)
    {
        digest_serializable(
            "fyagent.change-plan.credential-placement.v1",
            &(&baseline_digest, storage),
        )?
    } else {
        baseline_digest
    };
    Ok(CodexSwitchInspection {
        review,
        db_current_provider_id,
        device_current_provider_id,
        target,
        target_definition_digest,
        live_projection_digest,
        live_projection_available,
        target_projection_digest,
        baseline_digest,
        secret_capability,
    })
}

pub(crate) fn inspect_workbuddy_save(
    request: &SaveWorkBuddyModelsRequest,
) -> Result<WorkBuddySaveInspection, ChangePlanErrorCode> {
    let mut request = request.clone();
    request.overwrite_token = None;
    let target_ids = normalized_target_ids(&request);
    if target_ids.is_empty() {
        return Err(ChangePlanErrorCode::InvalidTarget);
    }
    if request.api_key.trim().is_empty() && !request.allow_no_api_key {
        return Err(ChangePlanErrorCode::InvalidTarget);
    }
    let normalized = normalize_workbuddy_base_url(&request.base_url)
        .map_err(|_| ChangePlanErrorCode::InvalidTarget)?;
    reject_url_credential_collision(&normalized, &request.api_key)
        .map_err(|_| ChangePlanErrorCode::InvalidTarget)?;
    let credential = request.api_key.trim();
    if target_ids
        .iter()
        .any(|id| credential_matches_model_id(credential, id))
    {
        return Err(ChangePlanErrorCode::InvalidTarget);
    }
    let (loaded, backup_bytes) =
        load_workbuddy_files(&current_paths()).map_err(|_| ChangePlanErrorCode::Internal)?;
    let config_digest =
        workbuddy_file_digest(loaded.exists.then_some(loaded.original_bytes.as_slice()));
    let backup_digest = workbuddy_file_digest(backup_bytes.as_deref());
    let canonical_base_url = normalized.base_url.to_string();
    Ok(WorkBuddySaveInspection {
        exists: loaded.exists,
        format: loaded.document.format(),
        revision: loaded.revision.clone(),
        config_digest: config_digest.clone(),
        backup_digest: backup_digest.clone(),
        backup_exists: backup_bytes.is_some(),
        existing_update_ids: loaded.document.existing_target_ids(&target_ids),
        canonical_base_url: canonical_base_url.clone(),
        target_model_ids: target_ids.clone(),
        baseline_digest: workbuddy_baseline_digest(
            &config_digest,
            &backup_digest,
            loaded.revision.as_deref(),
        ),
        target_projection_digest: digest_json(
            "fyagent.change-plan.workbuddy-intent.v1",
            &json!({
                "baseUrl": canonical_base_url,
                "modelIds": target_ids,
            }),
        ),
    })
}

fn inspect_workbuddy_disk() -> Result<WorkBuddySaveInspection, ChangePlanErrorCode> {
    let (loaded, backup_bytes) =
        load_workbuddy_files(&current_paths()).map_err(|_| ChangePlanErrorCode::Internal)?;
    let config_digest =
        workbuddy_file_digest(loaded.exists.then_some(loaded.original_bytes.as_slice()));
    let backup_digest = workbuddy_file_digest(backup_bytes.as_deref());
    let baseline_digest =
        workbuddy_baseline_digest(&config_digest, &backup_digest, loaded.revision.as_deref());
    Ok(WorkBuddySaveInspection {
        exists: loaded.exists,
        format: loaded.document.format(),
        revision: loaded.revision,
        config_digest,
        backup_digest,
        backup_exists: backup_bytes.is_some(),
        existing_update_ids: Vec::new(),
        canonical_base_url: String::new(),
        target_model_ids: Vec::new(),
        baseline_digest,
        target_projection_digest: String::new(),
    })
}

pub(crate) fn write_workbuddy_save_locked(
    mut request: SaveWorkBuddyModelsRequest,
) -> Result<WriterReceipt, ()> {
    request.overwrite_token = None;
    let paths = current_paths();
    match save_workbuddy_models_at_locked(&paths, &request) {
        Ok(SaveWorkBuddyModelsOutcome::Saved { .. }) => Ok(WriterReceipt {
            live_config_changed: false,
        }),
        Ok(SaveWorkBuddyModelsOutcome::OverwriteConfirmationRequired { token, .. }) => {
            request.overwrite_token = Some(token);
            match save_workbuddy_models_at_locked(&paths, &request) {
                Ok(SaveWorkBuddyModelsOutcome::Saved { .. }) => Ok(WriterReceipt {
                    live_config_changed: false,
                }),
                Ok(SaveWorkBuddyModelsOutcome::ConcurrentModification) => Err(()),
                Ok(SaveWorkBuddyModelsOutcome::OverwriteConfirmationRequired { .. }) => Err(()),
                Err(_) => Err(()),
            }
        }
        Ok(SaveWorkBuddyModelsOutcome::ConcurrentModification) => Err(()),
        Err(_) => Err(()),
    }
}

fn credential_failure(error: crate::error::AppError) -> SecretDependencyReason {
    use crate::error::AppError;
    // Only native, closed error codes are evidence of an inaccessible credential.
    // Never parse upstream text, surface a binding ID or guess that the store is locked.
    match error {
        AppError::Message(code)
            if matches!(
                code.as_str(),
                "provider_secret_locked"
                    | "provider_secret_denied"
                    | "provider_secret_missing"
                    | "provider_secret_unavailable"
                    | "provider_secret_operation_failed"
                    | "provider_secret_revoked"
            ) =>
        {
            SecretDependencyReason::CredentialReadFailed
        }
        AppError::Io { .. }
        | AppError::IoContext { .. }
        | AppError::Database(_)
        | AppError::Lock(_) => SecretDependencyReason::CredentialReadFailed,
        _ => SecretDependencyReason::InvalidConfiguration,
    }
}

fn prove_codex_target_credential_capability(
    state: &AppState,
    target: &Provider,
    preserved_strict_login: bool,
) -> Result<SecretCapabilityResult, SecretDependencyReason> {
    use SecretDependencyReason::{InvalidConfiguration, ManagedBindingUnavailable, MissingApiKey};
    let resolved =
        crate::services::provider::ProviderCredentials::resolve(&state.db, "codex", target)
            .map_err(credential_failure)?;
    let provider = &resolved;
    let available = SecretCapabilityResult::NoNewCredentialMaterial;
    if ProviderService::managed_proxy_account_is_ready(state, provider) {
        return ProviderService::managed_proxy_codex_shape_is_valid(provider)
            .then_some(available)
            .ok_or(InvalidConfiguration);
    }
    if provider.uses_managed_account_auth()
        || provider.is_xai_oauth()
        || provider.is_codex_oauth()
        || provider
            .meta
            .as_ref()
            .and_then(|meta| meta.auth_binding.as_ref())
            .is_some_and(|binding| {
                binding.source == crate::provider::AuthBindingSource::ManagedAccount
            })
    {
        return Err(ManagedBindingUnavailable);
    }
    if provider
        .meta
        .as_ref()
        .and_then(|meta| meta.provider_type.as_deref())
        .is_some()
    {
        return Err(InvalidConfiguration);
    }
    let settings = provider
        .settings_config
        .as_object()
        .ok_or(InvalidConfiguration)?;
    let auth = settings
        .get("auth")
        .filter(|v| v.is_object())
        .ok_or(InvalidConfiguration)?;
    let config = settings
        .get("config")
        .and_then(Value::as_str)
        .ok_or(InvalidConfiguration)?;
    if auth
        .get("OPENAI_API_KEY")
        .is_some_and(|k| !k.is_null() && !k.is_string())
        || config.parse::<toml::Table>().is_err()
    {
        return Err(InvalidConfiguration);
    }
    if crate::proxy::providers::is_codex_official_provider(provider) {
        // A saved login is never a substitute for the consumer's verified session.
        return preserved_strict_login
            .then_some(available)
            .ok_or(ManagedBindingUnavailable);
    }
    if provider.category.as_deref() == Some("official") {
        return Err(ManagedBindingUnavailable);
    }
    crate::codex_config::extract_codex_api_key(Some(auth), Some(config))
        .filter(|key| !key.trim().is_empty())
        .map(|_| available)
        .ok_or(MissingApiKey)
}

fn validate_optional_provider_id(
    value: Option<String>,
) -> Result<Option<String>, ChangePlanErrorCode> {
    if value.as_deref().is_some_and(|id| !is_safe_opaque_id(id)) {
        return Err(ChangePlanErrorCode::Internal);
    }
    Ok(value)
}

pub(crate) fn approval_for(plan: &ChangePlan) -> String {
    if plan.operation == ChangeOperation::WorkbuddyModelsSave
        && plan.target_provider_id == WORKBUDDY_MODELS_TARGET_ID
        && plan.secret_capability == SecretCapabilityResult::NoNewCredentialMaterial
    {
        return workbuddy_approval(&plan.plan_id, &plan.baseline_digest, &plan.adapter);
    }
    plan_approval_digest(
        plan.operation,
        &plan.target_provider_id,
        &plan.baseline_digest,
        plan.secret_capability,
        &plan.adapter,
    )
}

// The unique native plan reference binds the confirmation to one immutable
// payload, including edits whose cleartext must not appear in the digest.
fn workbuddy_approval(plan_id: &str, baseline: &str, adapter: &ChangeAdapterDescriptor) -> String {
    let approval = plan_approval_digest(
        ChangeOperation::WorkbuddyModelsSave,
        WORKBUDDY_MODELS_TARGET_ID,
        baseline,
        SecretCapabilityResult::NoNewCredentialMaterial,
        adapter,
    );
    digest_json(
        "fyagent.change-plan.workbuddy-approval.v1",
        &json!([plan_id, approval]),
    )
}

fn plan_approval_digest(
    operation: ChangeOperation,
    target_provider_id: &str,
    baseline_digest: &str,
    secret_capability: SecretCapabilityResult,
    adapter: &ChangeAdapterDescriptor,
) -> String {
    let semantic = serde_json::json!({
        "operation": operation,
        "targetProviderId": target_provider_id,
        "baselineDigest": baseline_digest,
        "secretCapability": secret_capability,
        "adapter": adapter,
        "contract": CHANGE_PLAN_CONTRACT_VERSION,
    });
    digest_json("fyagent.change-plan.plan.v2", &semantic)
}

#[cfg(test)]
mod tests;

#[cfg(all(test, any(target_os = "windows", target_os = "macos")))]
#[path = "subscription_tests.rs"]
mod subscription_tests;
