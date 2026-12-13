pub(crate) mod palette;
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

fn subscription_drafts() -> &'static Mutex<HashMap<String, SubscriptionDraft>> {
    static DRAFTS: OnceLock<Mutex<HashMap<String, SubscriptionDraft>>> = OnceLock::new();
    DRAFTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn workbuddy_drafts() -> &'static Mutex<HashMap<String, WorkBuddyDraft>> {
    static DRAFTS: OnceLock<Mutex<HashMap<String, WorkBuddyDraft>>> = OnceLock::new();
    DRAFTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn store_workbuddy_draft(
    plan_id: String,
    draft: WorkBuddyDraft,
    now: i64,
) -> Result<(), ChangePlanErrorCode> {
    let mut drafts = workbuddy_drafts()
        .lock()
        .map_err(|_| ChangePlanErrorCode::Internal)?;
    drafts.retain(|_, entry| entry.expires_at > now);
    if drafts.len() >= 16 {
        if let Some(oldest) = drafts
            .iter()
            .min_by_key(|(_, entry)| entry.expires_at)
            .map(|(id, _)| id.clone())
        {
            drafts.remove(&oldest);
        }
    }
    drafts.insert(plan_id, draft);
    Ok(())
}

fn clone_workbuddy_draft(
    plan_id: &str,
) -> Result<Option<(SaveWorkBuddyModelsRequest, String)>, ChangePlanErrorCode> {
    Ok(workbuddy_drafts()
        .lock()
        .map_err(|_| ChangePlanErrorCode::Internal)?
        .get(plan_id)
        .map(|draft| (draft.request.clone(), draft.expected_config.clone())))
}

fn take_workbuddy_draft(plan_id: &str) -> Result<Option<WorkBuddyDraft>, ChangePlanErrorCode> {
    Ok(workbuddy_drafts()
        .lock()
        .map_err(|_| ChangePlanErrorCode::Internal)?
        .remove(plan_id))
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
    /// Create an immutable, credential-free plan. The existing Provider
    /// mutation guard makes the DB/device/live baseline one stable snapshot;
    /// this path performs no Provider write or network request.
    pub fn plan_codex_switch(
        state: &AppState,
        target_provider_id: &str,
    ) -> Result<ChangePlan, ChangePlanErrorCode> {
        Self::plan_codex_switch_at(state, target_provider_id, chrono::Utc::now().timestamp())
    }

    pub(crate) fn plan_codex_switch_at(
        state: &AppState,
        target_provider_id: &str,
        now: i64,
    ) -> Result<ChangePlan, ChangePlanErrorCode> {
        if !is_safe_opaque_id(target_provider_id) {
            return Err(ChangePlanErrorCode::InvalidTarget);
        }

        let _provider_guard = ProviderService::lock_provider_mutation(state, &AppType::Codex);
        let plan =
            Self::codex_switch_locked(state, target_provider_id, now, CodexSwitchIntent::Provider)?;
        state
            .db
            .insert_change_plan(&plan)
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        Ok(plan.public)
    }

    fn codex_switch_locked(
        state: &AppState,
        target_provider_id: &str,
        now: i64,
        intent: CodexSwitchIntent,
    ) -> Result<StoredChangePlan, ChangePlanErrorCode> {
        if let Some(provider) = state
            .db
            .get_provider_by_id(target_provider_id, "codex")
            .map_err(|_| ChangePlanErrorCode::InvalidTarget)?
        {
            if !crate::services::experimental_subscriptions::allowed(&state.db, "codex", &provider)
            {
                return Err(ChangePlanErrorCode::ManagedBindingUnavailable);
            }
        }
        let adapter = CodexProviderSwitchAdapter::for_plan(state, target_provider_id, intent);
        let inspection = adapter.inspect()?;
        let secret_capability = inspection.secret_capability;
        if inspection.is_fully_target() {
            return Err(ChangePlanErrorCode::TargetAlreadyCurrent);
        }

        let descriptor = adapter.descriptor();
        if descriptor.compensation_mode != adapter.compensation_capability() {
            return Err(ChangePlanErrorCode::Internal);
        }
        let plan_fields = adapter.plan(&inspection);
        let public = ChangePlan {
            request_header_preview: None,
            plan_id: uuid::Uuid::new_v4().to_string(),
            operation: ChangeOperation::CodexProviderSwitch,
            target_provider_id: target_provider_id.to_string(),
            target_provider_name: plan_fields.target_provider_name,
            plan_digest: plan_approval_digest(
                ChangeOperation::CodexProviderSwitch,
                target_provider_id,
                &inspection.baseline_digest,
                secret_capability,
                &descriptor,
            ),
            baseline_digest: inspection.baseline_digest,
            db_baseline_provider_id: inspection.db_current_provider_id,
            device_baseline_provider_id: inspection.device_current_provider_id,
            secret_capability,
            created_at: now,
            expires_at: now + CHANGE_PLAN_TTL_SECONDS,
            status: ChangePlanStatus::Ready,
            adapter: descriptor,
            current_provider_code: plan_fields.current_provider_code,
            target_provider_code: plan_fields.target_provider_code,
            restart_expectation: plan_fields.restart_expectation,
            risks: plan_fields.risks,
            evidence_note: plan_fields.evidence_note,
        };
        let plan = StoredChangePlan {
            public,
            target_definition_digest: inspection.target_definition_digest,
            live_baseline_digest: inspection.live_projection_digest,
            target_projection_digest: inspection.target_projection_digest,
            contract_digest: CHANGE_PLAN_CONTRACT_VERSION.to_string(),
        };
        if intent == CodexSwitchIntent::Provider {
            inspection.review.register(&plan.public.plan_id, None)?;
        }
        Ok(plan)
    }

    /// Create a zero-write plan for Codex Quick Setup save + set-current.
    /// The intended Provider is held in a process-private draft; SQLite only
    /// stores the credential-free ledger row.
    pub fn plan_codex_upsert(
        state: &AppState,
        provider: Provider,
    ) -> Result<ChangePlan, ChangePlanErrorCode> {
        Self::plan_codex_upsert_at(state, provider, chrono::Utc::now().timestamp())
    }

    pub(crate) fn plan_codex_upsert_with_headers(
        state: &AppState,
        mut provider: Provider,
        draft: HeaderDraft,
        context: HeaderContext,
    ) -> Result<ChangePlan, HeaderError> {
        if provider.id != QUICK_SETUP_CODEX_PROVIDER_ID
            || state
                .proxy_service
                .detect_takeover_in_live_config_for_app(&AppType::Codex)
            || futures::executor::block_on(state.db.get_live_backup("codex"))
                .map_err(|_| HeaderCode::Storage)?
                .is_some()
        {
            return Err(HeaderCode::UnsupportedClient.into());
        }
        let plan = HeaderPlan::preview(state, &provider, draft, context)?;
        provider
            .meta
            .get_or_insert_with(Default::default)
            .native_header_plan = Some(plan.clone());
        let mut public = Self::plan_codex_upsert(state, provider).map_err(|code| match code {
            ChangePlanErrorCode::CredentialReadFailed | ChangePlanErrorCode::MissingApiKey => {
                HeaderCode::CredentialMissing
            }
            ChangePlanErrorCode::Stale => HeaderCode::Stale,
            _ => HeaderCode::InvalidInput,
        })?;
        public.request_header_preview = Some(plan.preview.clone());
        Ok(public)
    }

    pub(crate) fn with_header_approval(
        state: &AppState,
        plan_id: &str,
        plan_digest: &str,
        approval: HeaderApply,
        context: HeaderContext,
        run: impl FnOnce() -> Result<ApplyChangePlanOutcome, ChangePlanErrorCode>,
    ) -> Result<ApplyChangePlanOutcome, HeaderError> {
        let stored = state
            .db
            .get_stored_change_plan(plan_id)
            .map_err(|_| HeaderCode::Storage)?
            .ok_or(HeaderCode::PreviewExpired)?;
        if stored.public.plan_digest != plan_digest
            || stored.contract_digest != HEADER_CONTRACT
            || stored.public.operation != ChangeOperation::CodexProviderUpsertAndSwitch
        {
            return Err(HeaderCode::Stale.into());
        }
        if let Some(existing) =
            Self::replay_with_contract(state, plan_id, plan_digest, HEADER_CONTRACT)
                .map_err(|_| HeaderCode::Unknown)?
        {
            approval.check_replay(state, &context, plan_id)?;
            return Ok(existing);
        }
        Review::check_header_input(plan_id).map_err(|_| HeaderCode::Stale)?;
        let provider = Review::clone_draft(plan_id)
            .map_err(|_| HeaderCode::Storage)?
            .ok_or(HeaderCode::PreviewExpired)?;
        let plan = provider
            .meta
            .as_ref()
            .and_then(|m| m.native_header_plan.as_ref())
            .ok_or(HeaderCode::Stale)?;
        let _approval = plan
            .authorize(plan_id, state, &provider, approval, context)
            .inspect_err(|_| {
                let _ = Review::check_header_input(plan_id);
            })?;
        run().map_err(|_| HeaderCode::Unknown.into())
    }

    pub(crate) fn plan_codex_upsert_at(
        state: &AppState,
        provider: Provider,
        now: i64,
    ) -> Result<ChangePlan, ChangePlanErrorCode> {
        if provider.id != QUICK_SETUP_CODEX_PROVIDER_ID || !is_safe_opaque_id(&provider.id) {
            return Err(ChangePlanErrorCode::InvalidTarget);
        }

        let _provider_guard = ProviderService::lock_provider_mutation(state, &AppType::Codex);
        let (plan, provider, review) = Self::codex_upsert_locked(state, provider, now)?;
        state
            .db
            .insert_change_plan(&plan)
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        review.register(&plan.public.plan_id, Some(provider))?;
        Ok(plan.public)
    }

    fn codex_upsert_locked(
        state: &AppState,
        provider: Provider,
        now: i64,
    ) -> Result<(StoredChangePlan, Provider, Arc<Review>), ChangePlanErrorCode> {
        let existing_reserved_row = state
            .db
            .get_provider_by_id(&provider.id, AppType::Codex.as_str())
            .map_err(|_| ChangePlanErrorCode::Internal)?
            .is_some();
        let mut provider = crate::services::provider::ProviderCredentials::merge_edit(
            &state.db, "codex", &provider,
        )
        .map_err(credential_failure)?;
        crate::codex_config::prepare_codex_provider_features_for_save(
            &mut provider,
            !existing_reserved_row,
        )
        .map_err(|_| ChangePlanErrorCode::InvalidConfiguration)?;
        let adapter =
            CodexProviderUpsertAdapter::for_plan(state, provider.clone(), existing_reserved_row);
        let inspection = adapter.inspect()?;
        let secret_capability = inspection.secret_capability;
        if inspection.is_fully_target()
            && !provider
                .meta
                .as_ref()
                .is_some_and(|m| m.native_header_plan.is_some())
        {
            return Err(ChangePlanErrorCode::TargetAlreadyCurrent);
        }

        let descriptor = adapter.descriptor();
        if descriptor.compensation_mode != adapter.compensation_capability() {
            return Err(ChangePlanErrorCode::Internal);
        }
        let plan_fields = adapter.plan(&inspection);
        let public = ChangePlan {
            request_header_preview: None,
            plan_id: uuid::Uuid::new_v4().to_string(),
            operation: ChangeOperation::CodexProviderUpsertAndSwitch,
            target_provider_id: provider.id.clone(),
            target_provider_name: plan_fields.target_provider_name,
            plan_digest: plan_approval_digest(
                ChangeOperation::CodexProviderUpsertAndSwitch,
                &provider.id,
                &inspection.baseline_digest,
                secret_capability,
                &descriptor,
            ),
            baseline_digest: inspection.baseline_digest,
            db_baseline_provider_id: inspection.db_current_provider_id,
            device_baseline_provider_id: inspection.device_current_provider_id,
            secret_capability,
            created_at: now,
            expires_at: now + CHANGE_PLAN_TTL_SECONDS,
            status: ChangePlanStatus::Ready,
            adapter: descriptor,
            current_provider_code: plan_fields.current_provider_code,
            target_provider_code: plan_fields.target_provider_code,
            restart_expectation: plan_fields.restart_expectation,
            risks: plan_fields.risks,
            evidence_note: plan_fields.evidence_note,
        };
        let plan = StoredChangePlan {
            public,
            target_definition_digest: inspection.target_definition_digest,
            live_baseline_digest: inspection.live_projection_digest,
            target_projection_digest: inspection.target_projection_digest,
            contract_digest: if provider
                .meta
                .as_ref()
                .is_some_and(|meta| meta.native_header_plan.is_some())
            {
                HEADER_CONTRACT.to_owned()
            } else {
                CHANGE_PLAN_CONTRACT_VERSION.to_owned()
            },
        };
        Ok((plan, provider, inspection.review))
    }

    pub fn plan_workbuddy_save(
        state: &AppState,
        request: SaveWorkBuddyModelsRequest,
    ) -> Result<ChangePlan, ChangePlanErrorCode> {
        Self::plan_workbuddy_save_at(state, request, chrono::Utc::now().timestamp())
    }

    pub(crate) fn plan_workbuddy_save_at(
        state: &AppState,
        request: SaveWorkBuddyModelsRequest,
        now: i64,
    ) -> Result<ChangePlan, ChangePlanErrorCode> {
        Self::issue_workbuddy_save(state, request, now, None)
    }

    pub(crate) fn repreview_workbuddy_save(
        state: &AppState,
        request: SaveWorkBuddyModelsRequest,
        plan_id: &str,
        digest: &str,
    ) -> Result<ChangePlan, ChangePlanErrorCode> {
        let _transaction = crate::services::change_snapshot::transaction_lock()
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        let _guard = write_lock().blocking_lock();
        let stored = state
            .db
            .get_stored_change_plan(plan_id)
            .map_err(|_| ChangePlanErrorCode::Internal)?
            .ok_or(ChangePlanErrorCode::PlanNotFound)?;
        let now = chrono::Utc::now().timestamp();
        if stored.public.operation != ChangeOperation::WorkbuddyModelsSave
            || stored.public.status != ChangePlanStatus::Ready
            || stored.contract_digest != CHANGE_PLAN_CONTRACT_VERSION
            || stored.public.plan_digest != digest
            || approval_for(&stored.public) != digest
        {
            return Err(ChangePlanErrorCode::Stale);
        }
        // Consume first, including on conflict. A subsequent edit must begin
        // from an explicit new preview, never the superseded confirmation.
        let prior = take_workbuddy_draft(plan_id)?.ok_or(ChangePlanErrorCode::Stale)?;
        if now >= stored.public.expires_at || now >= prior.expires_at {
            return Err(ChangePlanErrorCode::Expired);
        }
        Self::issue_workbuddy_save(state, request, now, Some(&prior))
    }

    fn issue_workbuddy_save(
        state: &AppState,
        mut request: SaveWorkBuddyModelsRequest,
        now: i64,
        prior: Option<&WorkBuddyDraft>,
    ) -> Result<ChangePlan, ChangePlanErrorCode> {
        request.overwrite_token = None;
        let adapter = WorkBuddySaveAdapter::for_plan(request.clone());
        let inspection = adapter.inspect()?;
        request.expected_revision = inspection.revision.clone();
        let descriptor = adapter.descriptor();
        if descriptor.compensation_mode != adapter.compensation_capability() {
            return Err(ChangePlanErrorCode::Internal);
        }
        let plan_fields = adapter.plan(&inspection);
        let secret_capability = SecretCapabilityResult::NoNewCredentialMaterial;
        let draft =
            WorkBuddyDraft::capture(request, &inspection, now + CHANGE_PLAN_TTL_SECONDS, prior)?;
        let plan_id = uuid::Uuid::new_v4().to_string();
        let public = ChangePlan {
            request_header_preview: None,
            plan_id: plan_id.clone(),
            operation: ChangeOperation::WorkbuddyModelsSave,
            target_provider_id: WORKBUDDY_MODELS_TARGET_ID.to_string(),
            target_provider_name: plan_fields.target_provider_name,
            plan_digest: workbuddy_approval(&plan_id, &inspection.baseline_digest, &descriptor),
            baseline_digest: inspection.baseline_digest.clone(),
            db_baseline_provider_id: None,
            device_baseline_provider_id: None,
            secret_capability,
            created_at: now,
            expires_at: now + CHANGE_PLAN_TTL_SECONDS,
            status: ChangePlanStatus::Ready,
            adapter: descriptor,
            current_provider_code: plan_fields.current_provider_code,
            target_provider_code: plan_fields.target_provider_code,
            restart_expectation: plan_fields.restart_expectation,
            risks: plan_fields.risks,
            evidence_note: plan_fields.evidence_note,
        };
        state
            .db
            .insert_change_plan(&StoredChangePlan {
                public: public.clone(),
                target_definition_digest: inspection.config_digest,
                live_baseline_digest: inspection.backup_digest,
                target_projection_digest: inspection.target_projection_digest,
                contract_digest: CHANGE_PLAN_CONTRACT_VERSION.to_string(),
            })
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        store_workbuddy_draft(plan_id, draft, now)?;
        Ok(public)
    }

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

    fn apply_registered_inner<FS, FU, O>(
        state: &AppState,
        identity: CodexApplyIdentity<'_>,
        switch_writer: FS,
        upsert_writer: FU,
        observer: O,
        injected_fault: Option<ChangeFaultPoint>,
    ) -> Result<ApplyChangePlanOutcome, ChangePlanErrorCode>
    where
        FS: FnOnce(&str) -> Result<WriterReceipt, ()>,
        FU: FnOnce(Provider) -> Result<WriterReceipt, ()>,
        O: Fn(ChangeJobEventHint),
    {
        let CodexApplyIdentity {
            plan_id,
            plan_digest,
            ..
        } = identity;
        if let Some(existing) = Self::idempotent_replay_if_consumed(state, plan_id, plan_digest)? {
            return Ok(existing);
        }
        let _transaction = crate::services::change_snapshot::transaction_lock()
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        let _provider_guard = ProviderService::lock_provider_mutation(state, &AppType::Codex);
        Self::apply_registered_locked(
            state,
            identity,
            None,
            switch_writer,
            upsert_writer,
            observer,
            injected_fault,
        )
    }

    fn apply_registered_locked<FS, FU, O>(
        state: &AppState,
        identity: CodexApplyIdentity<'_>,
        mut approved: Option<palette::Approval<'_>>,
        switch_writer: FS,
        upsert_writer: FU,
        observer: O,
        injected_fault: Option<ChangeFaultPoint>,
    ) -> Result<ApplyChangePlanOutcome, ChangePlanErrorCode>
    where
        FS: FnOnce(&str) -> Result<WriterReceipt, ()>,
        FU: FnOnce(Provider) -> Result<WriterReceipt, ()>,
        O: Fn(ChangeJobEventHint),
    {
        let CodexApplyIdentity {
            plan_id,
            plan_digest,
            now,
        } = identity;
        if let Some(existing) = Self::replay_with_contract(
            state,
            plan_id,
            plan_digest,
            approved
                .as_ref()
                .map_or(CHANGE_PLAN_CONTRACT_VERSION, |a| a.contract),
        )? {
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
        if stored.public.secret_capability != SecretCapabilityResult::NoNewCredentialMaterial {
            return Ok(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::SecretDependencyUnavailable,
            ));
        }
        let contract = approved
            .as_ref()
            .map_or(CHANGE_PLAN_CONTRACT_VERSION, |a| a.contract);
        let header_order = stored.contract_digest == HEADER_CONTRACT
            && approved.is_none()
            && stored.public.operation == ChangeOperation::CodexProviderUpsertAndSwitch;
        if stored.contract_digest != contract && !header_order {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        if stored.public.adapter != descriptor_for_operation(stored.public.operation) {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        if stored.public.plan_digest != approval_for(&stored.public) {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }

        // Every genuine attempt retires this confirmation, even if a broken
        // file prevents the precheck from constructing a fresh projection.
        let (previous_review, private_draft) = if approved.is_none() {
            match super::codex_review::Review::claim(plan_id) {
                Ok((review, draft)) => (Some(review), draft),
                Err(code) => return Ok(ApplyChangePlanOutcome::rejected(code)),
            }
        } else {
            (None, None)
        };
        let mut adapter = match stored.public.operation {
            ChangeOperation::CodexProviderSwitch => {
                drop(upsert_writer);
                CodexExecutionAdapter::Switch(CodexProviderSwitchAdapter::for_execution(
                    state,
                    &stored.public.target_provider_id,
                    if approved.is_some() {
                        CodexSwitchIntent::ReviewedRoute
                    } else {
                        CodexSwitchIntent::Provider
                    },
                    switch_writer,
                ))
            }
            ChangeOperation::CodexProviderUpsertAndSwitch => {
                drop(switch_writer);
                let draft = approved
                    .as_mut()
                    .and_then(|a| a.provider.take())
                    .or(private_draft);
                let Some(provider) = draft else {
                    return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
                };
                let existing_reserved_row = state
                    .db
                    .get_provider_by_id(&provider.id, AppType::Codex.as_str())
                    .map_err(|_| ChangePlanErrorCode::Internal)?
                    .is_some();
                CodexExecutionAdapter::Upsert(Box::new(CodexProviderUpsertAdapter::for_execution(
                    state,
                    provider,
                    existing_reserved_row,
                    upsert_writer,
                )))
            }
            ChangeOperation::WorkbuddyModelsSave | ChangeOperation::WorkbuddySubscriptionSave => {
                return Ok(ApplyChangePlanOutcome::rejected(
                    ChangePlanErrorCode::Internal,
                ));
            }
        };
        let observed = match adapter.precheck() {
            Ok(observed) => observed,
            Err(error) => return Ok(ApplyChangePlanOutcome::rejected(error)),
        };
        if let Some(previous) = previous_review {
            if let Err(code) = observed.review.check(&previous) {
                let code = if header_order && code == ChangePlanErrorCode::RepreviewRequired {
                    ChangePlanErrorCode::Stale
                } else {
                    code
                };
                return Ok(ApplyChangePlanOutcome::rejected(code));
            }
        }
        let captured = adapter.snapshot(&observed);
        let expected = CodexSwitchSnapshot {
            baseline_digest: stored.public.baseline_digest.clone(),
            target_definition_digest: stored.target_definition_digest.clone(),
            target_projection_digest: stored.target_projection_digest.clone(),
        };
        if header_order
            != observed
                .target
                .meta
                .as_ref()
                .is_some_and(|meta| meta.native_header_plan.is_some())
            || captured != expected
        {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        let job_id = uuid::Uuid::new_v4().to_string();
        let admitted = state
            .db
            .admit_change_plan(
                plan_id,
                plan_digest,
                &observed.baseline_digest,
                &job_id,
                now,
            )
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        if admitted.kind == ChangeApplyOutcomeKind::Rejected {
            return Ok(admitted);
        }

        let mut job = admitted.job.ok_or(ChangePlanErrorCode::Internal)?;
        normalize_job_projection(&mut job);
        let execution = ActiveExecutionRegistration::register(&job.job_id, approved.is_none())?;
        observer(job_hint(&job));

        job.status = ChangeJobStatus::Running;
        job.result_code = ChangeResultCode::Running;
        set_step(
            &mut job,
            ChangeStepKind::Precheck,
            ChangeStepStatus::Succeeded,
            "baseline_matched",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Precheck,
            "precheck_succeeded",
            now,
            &observer,
        )?;

        set_step(
            &mut job,
            ChangeStepKind::Snapshot,
            ChangeStepStatus::Succeeded,
            "snapshot_bound",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Snapshot,
            "snapshot_succeeded",
            now,
            &observer,
        )?;

        if injected_fault == Some(ChangeFaultPoint::BeforeManagedWrite) {
            return Err(ChangePlanErrorCode::Internal);
        }

        if !execution.gate.claim_managed_write() {
            set_step(
                &mut job,
                ChangeStepKind::ManagedWrite,
                ChangeStepStatus::Skipped,
                "cancelled_before_write",
            );
            set_step(
                &mut job,
                ChangeStepKind::Readback,
                ChangeStepStatus::Skipped,
                "cancelled_before_write",
            );
            set_step(
                &mut job,
                ChangeStepKind::Finalize,
                ChangeStepStatus::Succeeded,
                "cancelled_before_write",
            );
            job.status = ChangeJobStatus::Cancelled;
            job.result_code = ChangeResultCode::CancelledBeforeWrite;
            job.restart_requirement = RestartRequirement::NotRequired;
            job.recovery_state = RecoveryState::NotNeeded;
            job.diagnostic_code = Some("cancelled_before_write".to_string());
            persist_transition(
                state,
                &mut job,
                ChangeStepKind::Finalize,
                "cancelled_before_write",
                now,
                &observer,
            )?;
            execution.gate.mark_terminal();
            return Ok(ApplyChangePlanOutcome {
                kind: ChangeApplyOutcomeKind::Admitted,
                job: Some(job),
                error_code: None,
            });
        }

        set_step(
            &mut job,
            ChangeStepKind::ManagedWrite,
            ChangeStepStatus::Running,
            "managed_write_started",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::ManagedWrite,
            "managed_write_started",
            now,
            &observer,
        )?;

        // Admission and event delivery do not authorize a second file image.
        // The palette has its own reviewed scope and separate exact-input check.
        let pinned = if approved.is_none() {
            match require_direct_mode().and_then(|_| observed.review.pin()) {
                Ok(pin) => Some(pin),
                Err(_) => {
                    let reason = "interrupted_before_write";
                    for kind in [ChangeStepKind::ManagedWrite, ChangeStepKind::Readback] {
                        set_step(&mut job, kind, ChangeStepStatus::Skipped, reason);
                    }
                    set_step(
                        &mut job,
                        ChangeStepKind::Finalize,
                        ChangeStepStatus::Succeeded,
                        reason,
                    );
                    job.status = ChangeJobStatus::Failed;
                    job.result_code = ChangeResultCode::InterruptedBeforeWrite;
                    job.restart_requirement = RestartRequirement::NotRequired;
                    job.recovery_state = RecoveryState::NotNeeded;
                    job.diagnostic_code = Some(reason.to_owned());
                    persist_transition(
                        state,
                        &mut job,
                        ChangeStepKind::Finalize,
                        reason,
                        now,
                        &observer,
                    )?;
                    execution.gate.mark_terminal();
                    return Ok(ApplyChangePlanOutcome {
                        kind: ChangeApplyOutcomeKind::Admitted,
                        job: Some(job),
                        error_code: None,
                    });
                }
            }
        } else {
            None
        };

        let _file_scope = crate::config::file_mutation_scope();
        let mut snapshot = crate::services::provider::snapshot::Capture::start(
            state,
            "codex",
            if stored.public.operation == ChangeOperation::CodexProviderSwitch {
                "model_switch"
            } else {
                "model_save"
            },
            observed.target.uses_subscription_proxy(),
            Some(&observed.target.name),
            &[&observed.target.id],
            false,
        )
        .map_err(|_| ChangePlanErrorCode::Internal)?;
        // Approval is process-local. The persisted plan intentionally omits
        // the preview, which exists only on the authorized provider draft.
        if let Some(header_plan) = observed
            .target
            .meta
            .as_ref()
            .and_then(|meta| meta.native_header_plan.as_ref())
        {
            snapshot
                .bind_headers(&observed.target.id, &header_plan.preview)
                .map_err(|_| ChangePlanErrorCode::Internal)?;
        }
        let writer_result = adapter.managed_write();
        drop(pinned);
        if writer_result.is_ok() {
            job.snapshot_id = snapshot
                .finish(state)
                .map_err(|_| ChangePlanErrorCode::Internal)?;
        } else {
            snapshot.preserve_staged();
            drop(snapshot);
        }

        if injected_fault == Some(ChangeFaultPoint::AfterManagedWriteBeforeRecord) {
            return Err(ChangePlanErrorCode::Internal);
        }
        set_step(
            &mut job,
            ChangeStepKind::ManagedWrite,
            if writer_result.is_ok() {
                ChangeStepStatus::Succeeded
            } else {
                ChangeStepStatus::Failed
            },
            if writer_result.is_ok() {
                "writer_returned"
            } else {
                "writer_failed"
            },
        );
        set_step(
            &mut job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Running,
            "readback_started",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Readback,
            "readback_started",
            now,
            &observer,
        )?;

        let readback = adapter.verify().and_then(|checked| {
            if (header_order && writer_result.is_err())
                || approved.as_ref().is_some_and(|a| !(a.verified)())
            {
                return Err(ChangePlanErrorCode::Stale);
            }
            Ok(checked)
        });
        classify_job(&stored, &mut job, writer_result, readback, now);
        let terminal_reason = job
            .diagnostic_code
            .clone()
            .unwrap_or_else(|| "recovery_required".to_string());
        set_step(
            &mut job,
            ChangeStepKind::Finalize,
            ChangeStepStatus::Succeeded,
            "finalized",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Finalize,
            &terminal_reason,
            now,
            &observer,
        )?;
        execution.gate.mark_terminal();
        Ok(ApplyChangePlanOutcome {
            kind: ChangeApplyOutcomeKind::Admitted,
            job: Some(job),
            error_code: None,
        })
    }

    /// Preview freezes business intent and native authorities; it performs no
    /// WorkBuddy publication and keeps the executable draft process-local.
    pub fn plan_workbuddy_subscription(
        state: &AppState,
        request: SaveWorkBuddySubscriptionRequest,
    ) -> Result<ChangePlan, ChangePlanErrorCode> {
        let _guard = write_lock().blocking_lock();
        let draft =
            subscription::prepare_subscription(state, request).map_err(|error| {
                match error.code() {
                    crate::services::workbuddy::error::WorkBuddySubscriptionErrorCode::Stale => {
                        ChangePlanErrorCode::Stale
                    }
                    _ => ChangePlanErrorCode::InvalidTarget,
                }
            })?;
        let disk = inspect_workbuddy_disk()?;
        let baseline = subscription_plan_baseline(state, &draft)?;
        let operation = ChangeOperation::WorkbuddySubscriptionSave;
        let descriptor = descriptor_for_operation(operation);
        let secret_capability = SecretCapabilityResult::NoNewCredentialMaterial;
        let now = chrono::Utc::now().timestamp();
        let public = ChangePlan {
            request_header_preview: None,
            plan_id: uuid::Uuid::new_v4().to_string(),
            operation,
            target_provider_id: WORKBUDDY_MODELS_TARGET_ID.to_string(),
            target_provider_name: draft.target_source().local_base_url,
            plan_digest: plan_approval_digest(
                operation,
                WORKBUDDY_MODELS_TARGET_ID,
                &baseline,
                secret_capability,
                &descriptor,
            ),
            baseline_digest: baseline,
            db_baseline_provider_id: None,
            device_baseline_provider_id: None,
            secret_capability,
            created_at: now,
            expires_at: now + CHANGE_PLAN_TTL_SECONDS,
            status: ChangePlanStatus::Ready,
            adapter: descriptor,
            current_provider_code: "workbuddy_configuration".to_string(),
            target_provider_code: "workbuddy_subscription".to_string(),
            restart_expectation: RestartRequirement::NotRequired,
            risks: vec![ChangePlanRisk {
                code: "local_configuration_write".to_string(),
                severity: "notice".to_string(),
            }],
            evidence_note: "usage_not_observed".to_string(),
        };
        state
            .db
            .insert_change_plan(&StoredChangePlan {
                public: public.clone(),
                target_definition_digest: subscription_state_digest(state)?,
                live_baseline_digest: if disk.exists {
                    disk.config_digest
                } else {
                    disk.backup_digest
                },
                target_projection_digest: subscription_source_digest(&draft.target_source()),
                contract_digest: CHANGE_PLAN_CONTRACT_VERSION.to_string(),
            })
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        subscription_drafts()
            .lock()
            .map_err(|_| ChangePlanErrorCode::Internal)?
            .insert(public.plan_id.clone(), draft);
        Ok(public)
    }

    fn apply_workbuddy_subscription_inner<O>(
        state: &AppState,
        identity: CodexApplyIdentity<'_>,
        observer: O,
        injected_fault: Option<ChangeFaultPoint>,
    ) -> Result<ApplyChangePlanOutcome, ChangePlanErrorCode>
    where
        O: Fn(ChangeJobEventHint),
    {
        let CodexApplyIdentity {
            plan_id,
            plan_digest,
            now,
        } = identity;
        if let Some(existing) = Self::idempotent_replay_if_consumed(state, plan_id, plan_digest)? {
            return Ok(existing);
        }
        let _transaction = crate::services::change_snapshot::transaction_lock()
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        let _guard = write_lock().blocking_lock();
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
        if stored.public.operation != ChangeOperation::WorkbuddySubscriptionSave {
            return Ok(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::Internal,
            ));
        }
        if stored.public.secret_capability != SecretCapabilityResult::NoNewCredentialMaterial {
            return Ok(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::SecretDependencyUnavailable,
            ));
        }
        if stored.contract_digest != CHANGE_PLAN_CONTRACT_VERSION {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        if stored.public.adapter != descriptor_for_operation(stored.public.operation) {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        if stored.public.plan_digest != approval_for(&stored.public) {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        let draft = subscription_drafts()
            .lock()
            .map_err(|_| ChangePlanErrorCode::Internal)?
            .get(plan_id)
            .cloned();
        let Some(draft) = draft else {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        };
        if subscription::validate_subscription_draft(state, &draft).is_err()
            || subscription_state_digest(state)? != stored.target_definition_digest
            || subscription_plan_baseline(state, &draft)? != stored.public.baseline_digest
        {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        let job_id = uuid::Uuid::new_v4().to_string();
        let admitted = state
            .db
            .admit_change_plan(
                plan_id,
                plan_digest,
                &stored.public.baseline_digest,
                &job_id,
                now,
            )
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        if admitted.kind == ChangeApplyOutcomeKind::Rejected {
            return Ok(admitted);
        }

        let mut job = admitted.job.ok_or(ChangePlanErrorCode::Internal)?;
        subscription_drafts()
            .lock()
            .map_err(|_| ChangePlanErrorCode::Internal)?
            .remove(plan_id);
        normalize_job_projection(&mut job);
        let execution = ActiveExecutionRegistration::register(&job.job_id, true)?;
        observer(job_hint(&job));

        job.status = ChangeJobStatus::Running;
        job.result_code = ChangeResultCode::Running;
        set_step(
            &mut job,
            ChangeStepKind::Precheck,
            ChangeStepStatus::Succeeded,
            "baseline_matched",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Precheck,
            "precheck_succeeded",
            now,
            &observer,
        )?;

        set_step(
            &mut job,
            ChangeStepKind::Snapshot,
            ChangeStepStatus::Succeeded,
            "snapshot_bound",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Snapshot,
            "snapshot_succeeded",
            now,
            &observer,
        )?;

        if injected_fault == Some(ChangeFaultPoint::BeforeManagedWrite) {
            return Err(ChangePlanErrorCode::Internal);
        }

        if !execution.gate.claim_managed_write() {
            set_step(
                &mut job,
                ChangeStepKind::ManagedWrite,
                ChangeStepStatus::Skipped,
                "cancelled_before_write",
            );
            set_step(
                &mut job,
                ChangeStepKind::Readback,
                ChangeStepStatus::Skipped,
                "cancelled_before_write",
            );
            set_step(
                &mut job,
                ChangeStepKind::Finalize,
                ChangeStepStatus::Succeeded,
                "cancelled_before_write",
            );
            job.status = ChangeJobStatus::Cancelled;
            job.result_code = ChangeResultCode::CancelledBeforeWrite;
            job.restart_requirement = RestartRequirement::NotRequired;
            job.recovery_state = RecoveryState::NotNeeded;
            job.diagnostic_code = Some("cancelled_before_write".to_string());
            persist_transition(
                state,
                &mut job,
                ChangeStepKind::Finalize,
                "cancelled_before_write",
                now,
                &observer,
            )?;
            execution.gate.mark_terminal();
            return Ok(ApplyChangePlanOutcome {
                kind: ChangeApplyOutcomeKind::Admitted,
                job: Some(job),
                error_code: None,
            });
        }

        set_step(
            &mut job,
            ChangeStepKind::ManagedWrite,
            ChangeStepStatus::Running,
            "managed_write_started",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::ManagedWrite,
            "managed_write_started",
            now,
            &observer,
        )?;

        let _file_scope = crate::config::file_mutation_scope();
        let mut snapshot = crate::services::provider::snapshot::Capture::start(
            state,
            "workbuddy",
            "model_save",
            true,
            None,
            &[],
            false,
        )
        .map_err(|_| ChangePlanErrorCode::Internal)?;
        let writer_result = subscription::commit_subscription_locked(state, &draft);
        if writer_result.is_ok() {
            job.snapshot_id = snapshot
                .finish(state)
                .map_err(|_| ChangePlanErrorCode::Internal)?;
        } else {
            snapshot.preserve_staged();
            drop(snapshot);
        }

        if injected_fault == Some(ChangeFaultPoint::AfterManagedWriteBeforeRecord) {
            return Err(ChangePlanErrorCode::Internal);
        }
        set_step(
            &mut job,
            ChangeStepKind::ManagedWrite,
            if writer_result.is_ok() {
                ChangeStepStatus::Succeeded
            } else {
                ChangeStepStatus::Failed
            },
            if writer_result.is_ok() {
                "writer_returned"
            } else {
                "writer_failed"
            },
        );
        set_step(
            &mut job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Running,
            "readback_started",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Readback,
            "readback_started",
            now,
            &observer,
        )?;

        classify_subscription_job(state, &stored, &mut job, writer_result.is_ok(), now);
        let terminal_reason = job
            .diagnostic_code
            .clone()
            .unwrap_or_else(|| "recovery_required".to_string());
        set_step(
            &mut job,
            ChangeStepKind::Finalize,
            ChangeStepStatus::Succeeded,
            "finalized",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Finalize,
            &terminal_reason,
            now,
            &observer,
        )?;
        execution.gate.mark_terminal();
        Ok(ApplyChangePlanOutcome {
            kind: ChangeApplyOutcomeKind::Admitted,
            job: Some(job),
            error_code: None,
        })
    }

    fn apply_workbuddy_inner<FW, O>(
        state: &AppState,
        identity: CodexApplyIdentity<'_>,
        workbuddy_writer: FW,
        observer: O,
        injected_fault: Option<ChangeFaultPoint>,
    ) -> Result<ApplyChangePlanOutcome, ChangePlanErrorCode>
    where
        FW: FnOnce(SaveWorkBuddyModelsRequest) -> Result<WriterReceipt, ()>,
        O: Fn(ChangeJobEventHint),
    {
        let CodexApplyIdentity {
            plan_id,
            plan_digest,
            now,
        } = identity;
        if let Some(existing) = Self::idempotent_replay_if_consumed(state, plan_id, plan_digest)? {
            return Ok(existing);
        }
        let _transaction = crate::services::change_snapshot::transaction_lock()
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        let _guard = write_lock().blocking_lock();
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
        if stored.public.operation != ChangeOperation::WorkbuddyModelsSave {
            return Ok(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::Internal,
            ));
        }
        if stored.public.secret_capability != SecretCapabilityResult::NoNewCredentialMaterial {
            return Ok(ApplyChangePlanOutcome::rejected(
                ChangePlanErrorCode::SecretDependencyUnavailable,
            ));
        }
        if stored.contract_digest != CHANGE_PLAN_CONTRACT_VERSION {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        if stored.public.adapter != descriptor_for_operation(stored.public.operation) {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        if stored.public.plan_digest != approval_for(&stored.public) {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        let Some((request, expected_config)) = clone_workbuddy_draft(&stored.public.plan_id)?
        else {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        };
        let mut adapter = WorkBuddySaveAdapter::for_execution(request, workbuddy_writer);
        let observed = adapter.precheck()?;
        let captured = adapter.snapshot(&observed);
        let expected = WorkBuddySaveSnapshot {
            config_digest: stored.target_definition_digest.clone(),
            backup_digest: stored.live_baseline_digest.clone(),
            revision: observed.revision.clone(),
        };
        if captured.config_digest != expected.config_digest
            || captured.backup_digest != expected.backup_digest
            || observed.baseline_digest != stored.public.baseline_digest
        {
            return Ok(ApplyChangePlanOutcome::rejected(ChangePlanErrorCode::Stale));
        }
        let job_id = uuid::Uuid::new_v4().to_string();
        let admitted = state
            .db
            .admit_change_plan(
                plan_id,
                plan_digest,
                &observed.baseline_digest,
                &job_id,
                now,
            )
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        if admitted.kind == ChangeApplyOutcomeKind::Rejected {
            return Ok(admitted);
        }

        let mut job = admitted.job.ok_or(ChangePlanErrorCode::Internal)?;
        let _ = take_workbuddy_draft(&stored.public.plan_id);
        normalize_job_projection(&mut job);
        let execution = ActiveExecutionRegistration::register(&job.job_id, true)?;
        observer(job_hint(&job));

        job.status = ChangeJobStatus::Running;
        job.result_code = ChangeResultCode::Running;
        set_step(
            &mut job,
            ChangeStepKind::Precheck,
            ChangeStepStatus::Succeeded,
            "baseline_matched",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Precheck,
            "precheck_succeeded",
            now,
            &observer,
        )?;

        set_step(
            &mut job,
            ChangeStepKind::Snapshot,
            ChangeStepStatus::Succeeded,
            "snapshot_bound",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Snapshot,
            "snapshot_succeeded",
            now,
            &observer,
        )?;

        if injected_fault == Some(ChangeFaultPoint::BeforeManagedWrite) {
            return Err(ChangePlanErrorCode::Internal);
        }

        if !execution.gate.claim_managed_write() {
            set_step(
                &mut job,
                ChangeStepKind::ManagedWrite,
                ChangeStepStatus::Skipped,
                "cancelled_before_write",
            );
            set_step(
                &mut job,
                ChangeStepKind::Readback,
                ChangeStepStatus::Skipped,
                "cancelled_before_write",
            );
            set_step(
                &mut job,
                ChangeStepKind::Finalize,
                ChangeStepStatus::Succeeded,
                "cancelled_before_write",
            );
            job.status = ChangeJobStatus::Cancelled;
            job.result_code = ChangeResultCode::CancelledBeforeWrite;
            job.restart_requirement = RestartRequirement::NotRequired;
            job.recovery_state = RecoveryState::NotNeeded;
            job.diagnostic_code = Some("cancelled_before_write".to_string());
            persist_transition(
                state,
                &mut job,
                ChangeStepKind::Finalize,
                "cancelled_before_write",
                now,
                &observer,
            )?;
            execution.gate.mark_terminal();
            return Ok(ApplyChangePlanOutcome {
                kind: ChangeApplyOutcomeKind::Admitted,
                job: Some(job),
                error_code: None,
            });
        }

        set_step(
            &mut job,
            ChangeStepKind::ManagedWrite,
            ChangeStepStatus::Running,
            "managed_write_started",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::ManagedWrite,
            "managed_write_started",
            now,
            &observer,
        )?;

        let _file_scope = crate::config::file_mutation_scope();
        let mut snapshot = crate::services::provider::snapshot::Capture::start(
            state,
            "workbuddy",
            "model_save",
            false,
            None,
            &[],
            false,
        )
        .map_err(|_| ChangePlanErrorCode::Internal)?;
        let writer_result = adapter.managed_write();
        if writer_result.is_ok() {
            job.snapshot_id = snapshot
                .finish(state)
                .map_err(|_| ChangePlanErrorCode::Internal)?;
        } else {
            snapshot.preserve_staged();
            drop(snapshot);
        }

        if injected_fault == Some(ChangeFaultPoint::AfterManagedWriteBeforeRecord) {
            return Err(ChangePlanErrorCode::Internal);
        }
        set_step(
            &mut job,
            ChangeStepKind::ManagedWrite,
            if writer_result.is_ok() {
                ChangeStepStatus::Succeeded
            } else {
                ChangeStepStatus::Failed
            },
            if writer_result.is_ok() {
                "writer_returned"
            } else {
                "writer_failed"
            },
        );
        set_step(
            &mut job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Running,
            "readback_started",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Readback,
            "readback_started",
            now,
            &observer,
        )?;

        let readback = adapter.verify();
        classify_workbuddy_job(
            &stored,
            &mut job,
            writer_result,
            readback,
            Some(&expected_config),
            now,
        );
        let terminal_reason = job
            .diagnostic_code
            .clone()
            .unwrap_or_else(|| "recovery_required".to_string());
        set_step(
            &mut job,
            ChangeStepKind::Finalize,
            ChangeStepStatus::Succeeded,
            "finalized",
        );
        persist_transition(
            state,
            &mut job,
            ChangeStepKind::Finalize,
            &terminal_reason,
            now,
            &observer,
        )?;
        execution.gate.mark_terminal();
        Ok(ApplyChangePlanOutcome {
            kind: ChangeApplyOutcomeKind::Admitted,
            job: Some(job),
            error_code: None,
        })
    }

    #[cfg(test)]
    pub fn get_job(
        state: &AppState,
        job_id: &str,
    ) -> Result<ChangeJobSnapshot, ChangePlanErrorCode> {
        Self::get_job_with_observer(state, job_id, |_| {})
    }

    pub(crate) fn get_job_with_observer<O>(
        state: &AppState,
        job_id: &str,
        observer: O,
    ) -> Result<ChangeJobSnapshot, ChangePlanErrorCode>
    where
        O: Fn(ChangeJobEventHint),
    {
        let mut job = state
            .db
            .get_gui_change_job(job_id)
            .map_err(|_| ChangePlanErrorCode::Internal)?
            .ok_or(ChangePlanErrorCode::JobNotFound)?;
        normalize_job_projection(&mut job);
        if active_execution_gate(job_id).is_some() {
            return Ok(job);
        }
        if !job.needs_reconcile() {
            return Ok(job);
        }
        Self::reconcile_job_at_with_observer(
            state,
            &job.job_id,
            chrono::Utc::now().timestamp(),
            &observer,
        )
    }

    fn reconcile_job_at_with_observer<O>(
        state: &AppState,
        job_id: &str,
        now: i64,
        observer: &O,
    ) -> Result<ChangeJobSnapshot, ChangePlanErrorCode>
    where
        O: Fn(ChangeJobEventHint),
    {
        if let Some(mut job) = state
            .db
            .get_gui_change_job(job_id)
            .map_err(|_| ChangePlanErrorCode::Internal)?
        {
            normalize_job_projection(&mut job);
            if active_execution_gate(job_id).is_some() || !job.needs_reconcile() {
                return Ok(job);
            }
        }
        let stored_hint = state
            .db
            .get_stored_change_plan(
                &state
                    .db
                    .get_gui_change_job(job_id)
                    .map_err(|_| ChangePlanErrorCode::Internal)?
                    .ok_or(ChangePlanErrorCode::JobNotFound)?
                    .plan_id,
            )
            .map_err(|_| ChangePlanErrorCode::Internal)?
            .ok_or(ChangePlanErrorCode::PlanNotFound)?;
        let _workbuddy_guard;
        let _provider_guard;
        match stored_hint.public.operation {
            ChangeOperation::WorkbuddyModelsSave | ChangeOperation::WorkbuddySubscriptionSave => {
                _workbuddy_guard = Some(write_lock().blocking_lock());
                _provider_guard = None;
            }
            ChangeOperation::CodexProviderSwitch
            | ChangeOperation::CodexProviderUpsertAndSwitch => {
                _workbuddy_guard = None;
                _provider_guard = Some(ProviderService::lock_provider_mutation(
                    state,
                    &AppType::Codex,
                ));
            }
        }
        let mut job = state
            .db
            .get_gui_change_job(job_id)
            .map_err(|_| ChangePlanErrorCode::Internal)?
            .ok_or(ChangePlanErrorCode::JobNotFound)?;
        normalize_job_projection(&mut job);
        if !job.needs_reconcile() {
            return Ok(job);
        }
        let previous = job.clone();
        let stored = state
            .db
            .get_stored_change_plan(&job.plan_id)
            .map_err(|_| ChangePlanErrorCode::Internal)?
            .ok_or(ChangePlanErrorCode::PlanNotFound)?;
        let pending = job
            .steps
            .iter()
            .find(|step| step.kind == ChangeStepKind::ManagedWrite)
            .ok_or(ChangePlanErrorCode::Internal)?
            .status
            == ChangeStepStatus::Pending;
        // The writer cannot run before this transition is durable. A later
        // external edit belongs to the user even if it resembles our target.
        if pending {
            job.status = ChangeJobStatus::Failed;
            job.result_code = ChangeResultCode::InterruptedBeforeWrite;
            job.recovery_state = RecoveryState::Succeeded;
            job.restart_requirement = RestartRequirement::NotRequired;
            job.diagnostic_code = Some("interrupted_before_write".to_string());
            set_step(
                &mut job,
                ChangeStepKind::ManagedWrite,
                ChangeStepStatus::Skipped,
                "interrupted_before_write",
            );
            set_step(
                &mut job,
                ChangeStepKind::Readback,
                ChangeStepStatus::Skipped,
                "interrupted_before_write",
            );
        } else {
            match stored.public.operation {
                ChangeOperation::WorkbuddySubscriptionSave => {
                    classify_subscription_job(state, &stored, &mut job, false, now);
                }
                ChangeOperation::WorkbuddyModelsSave => {
                    classify_workbuddy_job(
                        &stored,
                        &mut job,
                        Err(()),
                        inspect_workbuddy_disk(),
                        None,
                        now,
                    );
                }
                ChangeOperation::CodexProviderSwitch
                | ChangeOperation::CodexProviderUpsertAndSwitch => {
                    // A restarted palette job no longer has its reviewed secret.
                    // A routing-only match cannot attest credential readback.
                    let readback = if palette::is_order(&stored.contract_digest)
                        || stored.contract_digest == HEADER_CONTRACT
                    {
                        Err(ChangePlanErrorCode::Stale)
                    } else {
                        inspect_codex_switch(
                            state,
                            &stored.public.target_provider_id,
                            CodexSwitchIntent::Provider,
                        )
                    };
                    classify_job(&stored, &mut job, Err(()), readback, now);
                }
            }
        }
        if !pending && job.result_code == ChangeResultCode::WriterErrorTargetReached {
            job.result_code = ChangeResultCode::RecoveredTargetReached;
            job.restart_requirement =
                if stored.public.operation == ChangeOperation::WorkbuddyModelsSave {
                    RestartRequirement::NotRequired
                } else {
                    RestartRequirement::Recommended
                };
            job.diagnostic_code = Some("recovered_target_reached".to_string());
            set_step(
                &mut job,
                ChangeStepKind::ManagedWrite,
                ChangeStepStatus::Succeeded,
                "target_reached_after_unknown_outcome",
            );
        }
        // Classification may refresh timestamps even when the evidence is
        // unchanged. Repeated reads must not manufacture a new event.
        job.updated_at = previous.updated_at;
        normalize_job_projection(&mut job);
        if job == previous {
            return Ok(previous);
        }
        let finalize_status = if job.recovery_state == RecoveryState::RecoveryRequired {
            ChangeStepStatus::Failed
        } else {
            ChangeStepStatus::Succeeded
        };
        set_step(
            &mut job,
            ChangeStepKind::Finalize,
            finalize_status,
            "reconciled_without_replay",
        );
        let event = append_event(
            &mut job,
            ChangeStepKind::Finalize,
            "reconciled_without_replay",
            now,
        );
        normalize_job_projection(&mut job);
        state
            .db
            .save_change_job(&job, &event)
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        observer(job_hint(&job));
        Ok(job)
    }

    pub fn cancel_job(
        state: &AppState,
        job_id: &str,
    ) -> Result<CancelChangeJobOutcome, ChangePlanErrorCode> {
        if let Some(gate) = active_execution_gate(job_id) {
            let code = if gate.gui {
                gate.request_cancel()
            } else {
                ChangeCancelCode::JobNotFound
            };
            return Ok(CancelChangeJobOutcome {
                accepted: code == ChangeCancelCode::Accepted,
                code,
                job_id: job_id.to_string(),
            });
        }
        let job = state
            .db
            .get_gui_change_job(job_id)
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        let code = match job {
            None => ChangeCancelCode::JobNotFound,
            Some(job) if job.status.is_terminal() => ChangeCancelCode::AlreadyTerminal,
            Some(_) => ChangeCancelCode::NotActive,
        };
        Ok(CancelChangeJobOutcome {
            accepted: false,
            code,
            job_id: job_id.to_string(),
        })
    }

    /// Recovery after losing the *first* response has no job ID. Query the
    /// admitted plan directly, including completed jobs. Do not reconcile from
    /// this read path or re-run an adapter to discover its result.
    pub(crate) fn read_receipts(
        state: &AppState,
        query: ChangeReceiptQuery,
    ) -> Result<ChangeReceiptPage, ChangePlanErrorCode> {
        if query.plan_id.is_some() && query.before_plan_id.is_some()
            || query
                .plan_id
                .as_deref()
                .is_some_and(|id| !is_safe_opaque_id(id))
            || query
                .before_plan_id
                .as_deref()
                .is_some_and(|id| !is_safe_opaque_id(id))
        {
            return Err(ChangePlanErrorCode::InvalidTarget);
        }
        let header = (query.operation == ChangeOperation::CodexProviderUpsertAndSwitch)
            .then_some(HEADER_CONTRACT);
        let mut page = state
            .db
            .gui_change_receipts(&query, CHANGE_PLAN_CONTRACT_VERSION, header)
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        let expected = resources_for_operation(query.operation);
        for item in &mut page.items {
            let job = &mut item.job;
            if !is_safe_opaque_id(&job.plan_id)
                || !is_safe_opaque_id(&job.job_id)
                || !is_safe_opaque_id(&job.target_provider_id)
                || !job
                    .resources
                    .iter()
                    .map(|r| r.kind)
                    .eq(expected.iter().copied())
            {
                return Err(ChangePlanErrorCode::Internal);
            }
            item.target_provider_name =
                super::sanitize::sanitize_display_name(&item.target_provider_name);
            normalize_job_projection(job);
        }
        Ok(page)
    }

    pub(crate) fn list_recoverable_jobs_with_observer<O>(
        state: &AppState,
        observer: O,
    ) -> Result<Vec<ChangeJobSnapshot>, ChangePlanErrorCode>
    where
        O: Fn(ChangeJobEventHint),
    {
        let jobs = state
            .db
            .list_recoverable_change_jobs()
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        jobs.into_iter()
            .map(|job| {
                Self::reconcile_job_at_with_observer(
                    state,
                    &job.job_id,
                    chrono::Utc::now().timestamp(),
                    &observer,
                )
            })
            .collect()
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

fn set_step(
    job: &mut ChangeJobSnapshot,
    kind: ChangeStepKind,
    status: ChangeStepStatus,
    code: &str,
) {
    if let Some(step) = job.steps.iter_mut().find(|step| step.kind == kind) {
        step.status = status;
        step.code = code.to_string();
    }
}

fn set_resource(
    job: &mut ChangeJobSnapshot,
    kind: ChangeResourceKind,
    status: ChangeResourceStatus,
    code: &str,
) {
    if let Some(resource) = job.resources.iter_mut().find(|item| item.kind == kind) {
        resource.status = status;
        resource.code = code.to_string();
    }
}

fn append_event(
    job: &mut ChangeJobSnapshot,
    phase: ChangeStepKind,
    reason_code: &str,
    now: i64,
) -> ChangeJobEvent {
    job.revision += 1;
    job.event_seq += 1;
    job.updated_at = now;
    let event = ChangeJobEvent {
        sequence: job.event_seq,
        phase,
        reason_code: reason_code.to_string(),
        created_at: now,
    };
    job.events.push(event.clone());
    event
}

fn job_hint(job: &ChangeJobSnapshot) -> ChangeJobEventHint {
    ChangeJobEventHint {
        job_id: job.job_id.clone(),
        event_seq: job.event_seq,
    }
}

fn persist_transition<O>(
    state: &AppState,
    job: &mut ChangeJobSnapshot,
    phase: ChangeStepKind,
    reason_code: &str,
    now: i64,
    observer: &O,
) -> Result<(), ChangePlanErrorCode>
where
    O: Fn(ChangeJobEventHint),
{
    let event = append_event(job, phase, reason_code, now);
    normalize_job_projection(job);
    state
        .db
        .save_change_job(job, &event)
        .map_err(|_| ChangePlanErrorCode::Internal)?;
    observer(job_hint(job));
    Ok(())
}

fn adapter_error_for_result(result: ChangeResultCode) -> Option<ChangeAdapterErrorCode> {
    match result {
        ChangeResultCode::WriterFailedBaselineRestored
        | ChangeResultCode::WriterErrorTargetReached => Some(ChangeAdapterErrorCode::WriterFailed),
        ChangeResultCode::PostWriteMismatch => Some(ChangeAdapterErrorCode::VerifyFailed),
        ChangeResultCode::ReadbackUnavailable
        | ChangeResultCode::RecoveryRequired
        | ChangeResultCode::RecoveredTargetReached => Some(ChangeAdapterErrorCode::UnknownOutcome),
        _ => None,
    }
}

fn normalize_job_projection(job: &mut ChangeJobSnapshot) {
    job.execution_id.clone_from(&job.job_id);
    job.idempotency_key.clone_from(&job.plan_id);
    if job.result_code == ChangeResultCode::CancelledBeforeWrite {
        job.status = ChangeJobStatus::Cancelled;
    }
    job.adapter_error_code = adapter_error_for_result(job.result_code);

    let succeeded_steps = job
        .steps
        .iter()
        .filter(|step| step.status == ChangeStepStatus::Succeeded)
        .map(|step| step.kind)
        .collect::<Vec<_>>();
    let compensated_steps = job
        .steps
        .iter()
        .filter(|step| step.status == ChangeStepStatus::Compensated)
        .map(|step| step.kind)
        .collect::<Vec<_>>();
    let managed_write_may_have_effect = job
        .steps
        .iter()
        .find(|step| step.kind == ChangeStepKind::ManagedWrite)
        .is_some_and(|step| {
            matches!(
                step.status,
                ChangeStepStatus::Running | ChangeStepStatus::Succeeded | ChangeStepStatus::Failed
            )
        });
    let readback_succeeded = job.steps.iter().any(|step| {
        step.kind == ChangeStepKind::Readback && step.status == ChangeStepStatus::Succeeded
    });
    let unverified_steps = if managed_write_may_have_effect && !readback_succeeded {
        vec![ChangeStepKind::ManagedWrite]
    } else {
        Vec::new()
    };
    let remaining_effects = if job.recovery_state == RecoveryState::Succeeded {
        Vec::new()
    } else {
        job.resources
            .iter()
            .filter(|resource| {
                matches!(
                    resource.status,
                    ChangeResourceStatus::Mismatched | ChangeResourceStatus::Unavailable
                )
            })
            .map(|resource| resource.kind)
            .collect::<Vec<_>>()
    };
    let mut manual_actions = Vec::new();
    if job.result_code == ChangeResultCode::ReadbackUnavailable {
        manual_actions.push(ChangeManualActionCode::RetryReadback);
    }
    if job.recovery_state == RecoveryState::RecoveryRequired || !remaining_effects.is_empty() {
        manual_actions.push(ChangeManualActionCode::ReviewConfiguration);
    }

    let needs_partial = matches!(
        job.status,
        ChangeJobStatus::Running | ChangeJobStatus::Warning | ChangeJobStatus::Failed
    ) || job.recovery_state == RecoveryState::RecoveryRequired;
    job.partial_result = needs_partial.then_some(ChangePartialResult {
        succeeded_steps,
        compensated_steps,
        unverified_steps,
        remaining_effects,
        manual_actions,
    });
}

fn definition_matches_after_first_secretref(
    stored: &StoredChangePlan,
    readback: &CodexSwitchInspection,
) -> bool {
    if readback.target_definition_digest == stored.target_definition_digest {
        return true;
    }
    // A first persist assigns credentialRef after preview. Compare the same
    // unbound definition the plan hashed; rotation of an existing binding
    // still mismatches because the stored digest includes that reference.
    let mut unbound = readback.target.clone();
    if let Some(settings) = unbound.settings_config.as_object_mut() {
        settings.remove("credentialRef");
    }
    provider_definition_digest(&unbound)
        .is_ok_and(|digest| digest == stored.target_definition_digest)
}

// Reconciliation does not run a writer. Its missing receipt cannot turn
// a successful or interrupted attempt into a confirmed failed write.
fn recorded_writer_failure(job: &ChangeJobSnapshot) -> bool {
    job.steps.iter().any(|step| {
        step.kind == ChangeStepKind::ManagedWrite && step.status == ChangeStepStatus::Failed
    })
}

fn classify_job(
    stored: &StoredChangePlan,
    job: &mut ChangeJobSnapshot,
    writer_result: Result<WriterReceipt, ()>,
    readback: Result<CodexSwitchInspection, ChangePlanErrorCode>,
    now: i64,
) {
    job.updated_at = now;
    let Ok(readback) = readback else {
        job.status = ChangeJobStatus::Failed;
        job.result_code = ChangeResultCode::ReadbackUnavailable;
        job.recovery_state = RecoveryState::RecoveryRequired;
        job.restart_requirement = RestartRequirement::Unknown;
        job.diagnostic_code = Some("readback_unavailable".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Failed,
            "readback_unavailable",
        );
        return;
    };

    let target_id = &stored.public.target_provider_id;
    let db_target = readback.db_current_provider_id.as_ref() == Some(target_id);
    let device_target = readback.device_current_provider_id.as_ref() == Some(target_id);
    let definition_target = definition_matches_after_first_secretref(stored, &readback);
    let live_target = readback.live_projection_available
        && readback.live_projection_digest == stored.target_projection_digest;
    let baseline_db = readback.db_current_provider_id == stored.public.db_baseline_provider_id;
    let baseline_device =
        readback.device_current_provider_id == stored.public.device_baseline_provider_id;
    let baseline_live = readback.live_projection_available
        && readback.live_projection_digest == stored.live_baseline_digest;

    set_resource(
        job,
        ChangeResourceKind::ProviderDbCurrent,
        if db_target {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if db_target {
            "target_current"
        } else {
            "target_not_current"
        },
    );
    set_resource(
        job,
        ChangeResourceKind::DeviceCurrent,
        if device_target {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if device_target {
            "target_current"
        } else {
            "target_not_current"
        },
    );
    set_resource(
        job,
        ChangeResourceKind::TargetDefinition,
        if definition_target {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if definition_target {
            "definition_matched"
        } else {
            "definition_drifted"
        },
    );
    set_resource(
        job,
        ChangeResourceKind::CodexLiveProjection,
        if !readback.live_projection_available {
            ChangeResourceStatus::Unavailable
        } else if live_target {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if !readback.live_projection_available {
            "live_unavailable"
        } else if live_target {
            "live_matched"
        } else {
            "live_mismatched"
        },
    );

    if db_target && device_target && definition_target && live_target {
        match writer_result {
            Ok(receipt) => {
                job.live_config_changed = receipt.live_config_changed;
                job.restart_requirement = if job.live_config_changed {
                    RestartRequirement::Recommended
                } else {
                    RestartRequirement::NotRequired
                };
                job.status = ChangeJobStatus::Succeeded;
                job.result_code = if job.live_config_changed {
                    ChangeResultCode::AppliedRestartRecommended
                } else {
                    ChangeResultCode::Applied
                };
            }
            Err(()) => {
                job.live_config_changed = false;
                job.restart_requirement = RestartRequirement::Recommended;
                job.status = ChangeJobStatus::Warning;
                job.result_code = ChangeResultCode::WriterErrorTargetReached;
            }
        }
        job.recovery_state = RecoveryState::NotNeeded;
        job.diagnostic_code = Some("target_readback_matched".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Succeeded,
            "target_matched",
        );
    } else if recorded_writer_failure(job) && baseline_db && baseline_device && baseline_live && definition_target
        // Routing alone cannot establish that the reviewed file was restored.
        // Losing the process-local version also loses that proof.
        && readback.baseline_digest == stored.public.baseline_digest
    {
        job.status = ChangeJobStatus::Failed;
        job.result_code = ChangeResultCode::WriterFailedBaselineRestored;
        job.restart_requirement = RestartRequirement::NotRequired;
        job.recovery_state = RecoveryState::Succeeded;
        job.diagnostic_code = Some("baseline_restored".to_string());
        if job
            .steps
            .iter()
            .find(|step| step.kind == ChangeStepKind::ManagedWrite)
            .is_some_and(|step| step.status != ChangeStepStatus::Pending)
        {
            set_step(
                job,
                ChangeStepKind::ManagedWrite,
                ChangeStepStatus::Compensated,
                "writer_owned_rollback_confirmed",
            );
        }
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Succeeded,
            "baseline_restored",
        );
    } else {
        job.status = ChangeJobStatus::Failed;
        job.result_code = if readback.live_projection_available {
            ChangeResultCode::PostWriteMismatch
        } else {
            ChangeResultCode::ReadbackUnavailable
        };
        job.restart_requirement = RestartRequirement::Unknown;
        job.recovery_state = RecoveryState::RecoveryRequired;
        job.diagnostic_code = Some("recovery_required".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Failed,
            "state_mixed",
        );
    }
}

fn subscription_source_digest(source: &WorkBuddySubscriptionSource) -> String {
    digest_json("fyagent.change-plan.workbuddy-source.v1", &json!(source))
}

fn subscription_state_digest(state: &AppState) -> Result<String, ChangePlanErrorCode> {
    let disk = inspect_workbuddy_disk()?;
    let binding = state
        .db
        .get_workbuddy_subscription_binding()
        .map_err(|_| ChangePlanErrorCode::Internal)?;
    Ok(digest_json(
        "fyagent.change-plan.workbuddy-state.v1",
        &json!({
            "config": disk.config_digest, "backup": disk.backup_digest, "binding": binding,
        }),
    ))
}

fn subscription_plan_baseline(
    state: &AppState,
    draft: &SubscriptionDraft,
) -> Result<String, ChangePlanErrorCode> {
    Ok(digest_json(
        "fyagent.change-plan.workbuddy-subscription.v1",
        &json!({
            "state": subscription_state_digest(state)?,
            "admission": draft.baseline_digest(),
            "target": draft.target_source(),
        }),
    ))
}

fn classify_subscription_job(
    state: &AppState,
    stored: &StoredChangePlan,
    job: &mut ChangeJobSnapshot,
    writer_succeeded: bool,
    now: i64,
) {
    job.updated_at = now;
    let observed = (|| {
        let source = subscription::read_subscription_source(state)
            .map_err(|_| ChangePlanErrorCode::Internal)?;
        let disk = inspect_workbuddy_disk()?;
        let baseline = subscription_state_digest(state)? == stored.target_definition_digest;
        let target = source.source.as_ref().is_some_and(|source| {
            subscription_source_digest(source) == stored.target_projection_digest
        }) && disk.backup_digest == stored.live_baseline_digest;
        Ok::<_, ChangePlanErrorCode>((baseline, target))
    })();
    let (baseline, target) = observed
        .as_ref()
        .map(|value| *value)
        .unwrap_or((false, false));
    let restored = baseline && !writer_succeeded && recorded_writer_failure(job);
    for resource in resources_for_operation(ChangeOperation::WorkbuddySubscriptionSave) {
        set_resource(
            job,
            resource,
            if baseline || target {
                ChangeResourceStatus::Matched
            } else if observed.is_err() {
                ChangeResourceStatus::Unavailable
            } else {
                ChangeResourceStatus::Mismatched
            },
            if target {
                "target_matched"
            } else if restored {
                "baseline_restored"
            } else {
                "state_unconfirmed"
            },
        );
    }
    job.status = if target && writer_succeeded {
        ChangeJobStatus::Succeeded
    } else {
        ChangeJobStatus::Failed
    };
    job.result_code = if target && writer_succeeded {
        ChangeResultCode::Applied
    } else if restored {
        ChangeResultCode::WriterFailedBaselineRestored
    } else if observed.is_err() {
        ChangeResultCode::ReadbackUnavailable
    } else {
        ChangeResultCode::PostWriteMismatch
    };
    job.recovery_state = if target && writer_succeeded {
        RecoveryState::NotNeeded
    } else if restored {
        RecoveryState::Succeeded
    } else {
        RecoveryState::RecoveryRequired
    };
    job.restart_requirement = if job.recovery_state == RecoveryState::RecoveryRequired {
        RestartRequirement::Unknown
    } else {
        RestartRequirement::NotRequired
    };
    job.diagnostic_code = Some(
        if target && writer_succeeded {
            "target_readback_matched"
        } else if restored {
            "baseline_restored"
        } else {
            "recovery_required"
        }
        .to_string(),
    );
    set_step(
        job,
        ChangeStepKind::Readback,
        if job.recovery_state == RecoveryState::RecoveryRequired {
            ChangeStepStatus::Failed
        } else {
            ChangeStepStatus::Succeeded
        },
        if target && writer_succeeded {
            "target_matched"
        } else if restored {
            "baseline_restored"
        } else {
            "state_unconfirmed"
        },
    );
    if restored {
        set_step(
            job,
            ChangeStepKind::ManagedWrite,
            ChangeStepStatus::Compensated,
            "writer_owned_rollback_confirmed",
        );
    }
}

fn classify_workbuddy_job(
    stored: &StoredChangePlan,
    job: &mut ChangeJobSnapshot,
    writer_result: Result<WriterReceipt, ()>,
    readback: Result<WorkBuddySaveInspection, ChangePlanErrorCode>,
    expected_config: Option<&str>,
    now: i64,
) {
    job.updated_at = now;
    let Ok(readback) = readback else {
        job.status = ChangeJobStatus::Failed;
        job.result_code = ChangeResultCode::ReadbackUnavailable;
        job.recovery_state = RecoveryState::RecoveryRequired;
        job.restart_requirement = RestartRequirement::Unknown;
        job.diagnostic_code = Some("readback_unavailable".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Failed,
            "readback_unavailable",
        );
        return;
    };

    let absent = workbuddy_file_digest(None);
    let original_existed = stored.target_definition_digest != absent;
    let config_at_baseline = readback.config_digest == stored.target_definition_digest;
    let config_matches = expected_config == Some(readback.config_digest.as_str());
    let backup_at_baseline = readback.backup_digest == stored.live_baseline_digest;
    let backup_is_old_config = readback.backup_digest == stored.target_definition_digest;
    let backup_ok = if original_existed {
        backup_is_old_config
    } else {
        backup_at_baseline
    };
    let target_reached = config_matches && backup_ok;

    set_resource(
        job,
        ChangeResourceKind::WorkBuddyModelsConfig,
        if config_matches || config_at_baseline {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if config_matches {
            "config_matched"
        } else if config_at_baseline {
            "config_baseline"
        } else {
            "config_drifted"
        },
    );
    set_resource(
        job,
        ChangeResourceKind::WorkBuddyBackup,
        if backup_ok || backup_at_baseline {
            ChangeResourceStatus::Matched
        } else {
            ChangeResourceStatus::Mismatched
        },
        if backup_ok {
            "backup_matched"
        } else if backup_at_baseline {
            "backup_baseline"
        } else {
            "backup_drifted"
        },
    );

    if target_reached {
        match writer_result {
            Ok(receipt) => {
                job.live_config_changed = receipt.live_config_changed;
                job.restart_requirement = RestartRequirement::NotRequired;
                job.status = ChangeJobStatus::Succeeded;
                job.result_code = ChangeResultCode::Applied;
            }
            Err(()) => {
                job.live_config_changed = false;
                job.restart_requirement = RestartRequirement::NotRequired;
                job.status = ChangeJobStatus::Warning;
                job.result_code = ChangeResultCode::WriterErrorTargetReached;
            }
        }
        job.recovery_state = RecoveryState::NotNeeded;
        job.diagnostic_code = Some("target_readback_matched".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Succeeded,
            "target_matched",
        );
    } else if recorded_writer_failure(job)
        && config_at_baseline
        && (backup_at_baseline || backup_ok)
    {
        job.status = ChangeJobStatus::Failed;
        job.result_code = ChangeResultCode::WriterFailedBaselineRestored;
        job.restart_requirement = RestartRequirement::NotRequired;
        job.recovery_state = RecoveryState::Succeeded;
        job.diagnostic_code = Some("baseline_restored".to_string());
        if job
            .steps
            .iter()
            .find(|step| step.kind == ChangeStepKind::ManagedWrite)
            .is_some_and(|step| step.status != ChangeStepStatus::Pending)
        {
            set_step(
                job,
                ChangeStepKind::ManagedWrite,
                ChangeStepStatus::Compensated,
                "writer_owned_rollback_confirmed",
            );
        }
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Succeeded,
            "baseline_restored",
        );
    } else {
        job.status = ChangeJobStatus::Failed;
        job.result_code = ChangeResultCode::PostWriteMismatch;
        job.restart_requirement = RestartRequirement::Unknown;
        job.recovery_state = RecoveryState::RecoveryRequired;
        job.diagnostic_code = Some("recovery_required".to_string());
        set_step(
            job,
            ChangeStepKind::Readback,
            ChangeStepStatus::Failed,
            "state_mixed",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::services::provider::{read_live_settings, write_live_with_common_config};
    use serde_json::json;
    use serial_test::serial;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier, Mutex};

    struct TestHome(Option<std::ffi::OsString>);

    impl TestHome {
        fn set(path: &std::path::Path) -> Self {
            let previous = std::env::var_os("FYAGENT_TEST_HOME");
            std::env::set_var("FYAGENT_TEST_HOME", path);
            Self(previous)
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
        }
    }

    fn provider(id: &str, name: &str, model: &str) -> Provider {
        Provider::with_id(
            id.to_string(),
            name.to_string(),
            json!({
                "auth": {"OPENAI_API_KEY": format!("sentinel-{id}")},
                "config": format!(
                    "model_provider = \"custom\"\nmodel = \"{model}\"\n\
                     [model_providers.custom]\nname = \"Custom\"\nbase_url = \"https://example.test/v1\"\nwire_api = \"responses\"\n"
                )
            }),
            None,
        )
    }

    fn setup_switch_state() -> (
        tempfile::TempDir,
        TestHome,
        Arc<Database>,
        Arc<AppState>,
        Provider,
        Provider,
    ) {
        let home = tempfile::tempdir().expect("test home");
        let home_guard = TestHome::set(home.path());
        let db = Arc::new(Database::memory().expect("database"));
        db.create_change_plan_tables_for_tests().unwrap();
        let current = provider("current", "Current", "gpt-current");
        let target = provider("target", "Target", "gpt-target");
        db.save_provider(AppType::Codex.as_str(), &current).unwrap();
        db.save_provider(AppType::Codex.as_str(), &target).unwrap();
        db.set_current_provider(AppType::Codex.as_str(), &current.id)
            .unwrap();
        crate::settings::set_current_provider(&AppType::Codex, Some(&current.id)).unwrap();
        write_live_with_common_config(db.as_ref(), &AppType::Codex, &current).unwrap();
        let state = Arc::new(AppState::new(db.clone()));
        (home, home_guard, db, state, current, target)
    }

    fn retarget_path(config: &str) -> String {
        let updated = config.replace("https://example.test/v1", "https://example.test/team-b/v1");
        assert_ne!(updated, config);
        updated
    }

    #[test]
    #[serial]
    fn codex515_route_same_origin_other_path_is_not_the_saved_target() {
        let (_home, _guard, _db, state, current, _) = setup_switch_state();
        let path = crate::codex_config::get_codex_config_path();
        let changed = retarget_path(&std::fs::read_to_string(&path).unwrap());
        std::fs::write(&path, &changed).unwrap();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &current.id, 100).unwrap();
        assert!(!json!(plan).to_string().contains("team-b"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), changed);
    }

    #[test]
    #[serial]
    fn codex515_route_same_origin_path_drift_stops_before_writer() {
        for target_changed in [false, true] {
            let (_home, _guard, db, state, _current, mut target) = setup_switch_state();
            let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
            let path = crate::codex_config::get_codex_config_path();
            if target_changed {
                let changed = retarget_path(target.settings_config["config"].as_str().unwrap());
                target.settings_config["config"] = Value::String(changed);
                db.save_provider("codex", &target).unwrap();
            } else {
                let changed = retarget_path(&std::fs::read_to_string(&path).unwrap());
                std::fs::write(&path, changed).unwrap();
            }
            let bytes = std::fs::read(&path).unwrap();
            let calls = AtomicUsize::new(0);
            let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                101,
                |_| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err::<WriterReceipt, _>(())
                },
            )
            .unwrap();
            assert_eq!(
                calls.load(Ordering::SeqCst),
                0,
                "target_changed={target_changed}"
            );
            assert_eq!(outcome.error_code, Some(ChangePlanErrorCode::Stale));
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
    }

    fn switch_test_target(state: &AppState, id: &str) -> Result<WriterReceipt, ()> {
        ProviderService::with_live_config_result(AppType::Codex, || {
            ProviderService::switch_with_lock_held(state, AppType::Codex, id).map(|_| true)
        })
        .map(|result| WriterReceipt {
            live_config_changed: result.live_config_changed,
        })
        .map_err(|_| ())
    }

    #[test]
    #[serial]
    fn codex515_owned_field_drift_invalidates_an_unconsumed_approval_even_if_model_and_route_match()
    {
        let (_home, _guard, db, state, _, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let path = crate::codex_config::get_codex_config_path();
        let changed = format!(
            "model_reasoning_effort = 'high'\n{}",
            std::fs::read_to_string(&path).unwrap()
        );
        std::fs::write(&path, &changed).unwrap();
        let calls = AtomicUsize::new(0);
        let result = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |id| {
                calls.fetch_add(1, Ordering::SeqCst);
                switch_test_target(&state, id)
            },
        )
        .unwrap();
        assert!(
            std::fs::read_to_string(&path).unwrap() == changed,
            "unreviewed edit lost"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(result.error_code, Some(ChangePlanErrorCode::Stale));
        assert!(db
            .get_change_job_by_plan_id(&plan.plan_id)
            .unwrap()
            .is_none());
    }

    #[test]
    #[serial]
    fn codex515_second_edit_after_admission_does_not_reach_the_direct_writer() {
        let (_home, _guard, _db, state, _, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let path = crate::codex_config::get_codex_config_path();
        let changed = format!(
            "model_reasoning_effort = 'high'\n{}",
            std::fs::read_to_string(&path).unwrap()
        );
        let edited = std::cell::Cell::new(false);
        let calls = AtomicUsize::new(0);
        let result = ChangePlanService::apply_codex_switch_at_with_writer_observer_and_fault(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |id| {
                calls.fetch_add(1, Ordering::SeqCst);
                switch_test_target(&state, id)
            },
            |_| {
                if !edited.replace(true) {
                    std::fs::write(&path, &changed).unwrap();
                }
            },
            None,
        )
        .unwrap();
        assert!(edited.get());
        assert!(
            std::fs::read_to_string(&path).unwrap() == changed,
            "edit after admission lost"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_ne!(result.job.unwrap().status, ChangeJobStatus::Succeeded);
    }

    #[test]
    #[serial]
    fn codex515_external_edit_during_publication_cannot_attest_restoration() {
        use crate::mode::operation::failpoint;
        let (_home, _guard, _db, state, _, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let path = crate::codex_config::get_codex_config_path();
        let changed = format!(
            "{}\n[tui]\nspinner = 'dots'\n",
            std::fs::read_to_string(&path).unwrap()
        );
        let (file, contents) = (path.clone(), changed.clone());
        failpoint::on_before_publish(Some(Box::new(move |at, _| {
            if at == 0 {
                std::fs::write(&file, &contents).unwrap();
            }
        })));
        let result = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |id| switch_test_target(&state, id),
        );
        failpoint::on_before_publish(None);
        let job = result.unwrap().job.unwrap();
        assert!(std::fs::read_to_string(&path).unwrap() == changed);
        assert_eq!(job.status, ChangeJobStatus::Failed);
        assert_ne!(
            job.result_code,
            ChangeResultCode::WriterFailedBaselineRestored
        );
        assert!(!job
            .steps
            .iter()
            .any(|step| step.status == ChangeStepStatus::Compensated));
        assert_ne!(job.recovery_state, RecoveryState::Succeeded);
    }

    #[test]
    #[serial]
    fn codex515_parser_rejection_also_retires_the_review() {
        let (_home, _guard, db, state, _, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let path = crate::codex_config::get_codex_config_path();
        let before = std::fs::read(&path).unwrap();
        let calls = AtomicUsize::new(0);
        let apply = || {
            ChangePlanService::apply_codex_switch_at_with_writer(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                101,
                |id| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    switch_test_target(&state, id)
                },
            )
            .unwrap()
        };
        std::fs::write(&path, "[unfinished").unwrap();
        assert_eq!(apply().kind, ChangeApplyOutcomeKind::Rejected);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        std::fs::write(&path, before).unwrap();
        let old = apply();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(old.error_code, Some(ChangePlanErrorCode::Stale));
        assert!(db
            .get_change_job_by_plan_id(&plan.plan_id)
            .unwrap()
            .is_none());
    }

    #[test]
    #[serial]
    fn codex515_lost_private_review_cannot_admit_a_saved_switch() {
        let (_home, _guard, db, state, _, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        super::super::codex_review::forget(&plan.plan_id);
        let result = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |_| -> Result<WriterReceipt, ()> { panic!("process evidence is gone") },
        )
        .unwrap();
        assert_eq!(result.error_code, Some(ChangePlanErrorCode::Stale));
        assert!(db
            .get_change_job_by_plan_id(&plan.plan_id)
            .unwrap()
            .is_none());
    }

    #[test]
    #[serial]
    fn codex515_unrelated_edit_is_preserved_only_on_explicit_new_review() {
        let (_home, _guard, db, state, _, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let path = crate::codex_config::get_codex_config_path();
        let before = std::fs::read_to_string(&path).unwrap();
        let extra = "\n# owned by the user\n[tui]\nspinner = 'dots'\n";
        let changed = format!("{before}{extra}");
        std::fs::write(&path, &changed).unwrap();
        let reject = || {
            ChangePlanService::apply_codex_switch_at_with_writer(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                101,
                |_| -> Result<WriterReceipt, ()> { panic!("old approval was reused") },
            )
            .unwrap()
        };
        assert_eq!(
            reject().error_code,
            Some(ChangePlanErrorCode::RepreviewRequired)
        );
        assert!(std::fs::read_to_string(&path).unwrap() == changed);
        assert!(db
            .get_change_job_by_plan_id(&plan.plan_id)
            .unwrap()
            .is_none());
        std::fs::write(&path, &before).unwrap();
        assert_eq!(reject().error_code, Some(ChangePlanErrorCode::Stale));
        std::fs::write(&path, changed).unwrap();
        let fresh = ChangePlanService::plan_codex_switch_at(&state, &target.id, 102).unwrap();
        assert_ne!(fresh.plan_id, plan.plan_id);
        assert_ne!(fresh.plan_digest, plan.plan_digest);
        let applied = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &fresh.plan_id,
            &fresh.plan_digest,
            103,
            |id| switch_test_target(&state, id),
        )
        .unwrap();
        assert_eq!(applied.job.unwrap().status, ChangeJobStatus::Succeeded);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("# owned by the user"));
        assert_eq!(
            written.parse::<toml::Value>().unwrap()["tui"]["spinner"].as_str(),
            Some("dots")
        );
    }

    #[test]
    #[serial]
    fn receipt515_completed_gui_write_remains_discoverable_after_lost_admission_reply() {
        for quick in [false, true] {
            let (_home, _guard, db, state, _, target) = setup_switch_state();
            let target = if quick {
                let saved = provider("fyagent-v2-quick-setup-codex", "FyAgent Codex", "gpt-quick");
                db.save_provider("codex", &saved).unwrap();
                saved
            } else {
                target
            };
            let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
            let calls = AtomicUsize::new(0);
            let discarded = ChangePlanService::apply_codex_switch_at_with_writer(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                101,
                |id| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    switch_test_target(&state, id)
                },
            )
            .unwrap();
            drop(discarded);
            let saved = db
                .get_change_job_by_plan_id(&plan.plan_id)
                .unwrap()
                .unwrap();
            assert_eq!(
                saved.status,
                ChangeJobStatus::Succeeded,
                "quick={quick}, result={:?}",
                saved.result_code
            );
            let path = crate::codex_config::get_codex_config_path();
            let before = std::fs::read(&path).unwrap();
            let reopened = AppState::new(db.clone());
            assert!(
                ChangePlanService::list_recoverable_jobs_with_observer(&reopened, |_| {})
                    .unwrap()
                    .is_empty()
            );
            for plan_id in [None, Some(plan.plan_id.clone())] {
                let page = ChangePlanService::read_receipts(
                    &reopened,
                    ChangeReceiptQuery {
                        operation: ChangeOperation::CodexProviderSwitch,
                        plan_id,
                        before_plan_id: None,
                    },
                )
                .unwrap();
                assert_eq!(page.items.len(), 1);
                let found = &page.items[0].job;
                assert_eq!(found.idempotency_key, plan.plan_id);
                assert_eq!(found.job_id, saved.job_id);
                assert_eq!(found.status, saved.status);
                assert_eq!(found.events, saved.events);
                assert_eq!(found.snapshot_id, saved.snapshot_id);
                let encoded = serde_json::to_string(&page).unwrap();
                assert!(!encoded.contains("sentinel-"));
            }
            assert_eq!(
                db.get_change_job_by_plan_id(&plan.plan_id)
                    .unwrap()
                    .unwrap(),
                saved
            );
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert_eq!(before, std::fs::read(path).unwrap());
        }
    }

    fn palette_contract() -> String {
        let id = uuid::Uuid::nil();
        palette::contract(id, id, id)
    }

    #[test]
    #[serial]
    fn palette515_reuses_a_distinct_saved_route_without_replacing_user_settings() {
        let (_home, _guard, db, state, _, _) = setup_switch_state();
        let mut saved = crate::commands::ProviderQuickSetupRequest::from_palette(
            "gpt-5",
            "sk-synthetic-palette-fixture",
        )
        .unwrap();
        saved.id = "existing-exact-match".into();
        saved.name = "Reviewed earlier".into();
        saved.settings_config["config"] = Value::String(
            saved.settings_config["config"]
                .as_str()
                .unwrap()
                .replace("fyagent_openai", "earlier"),
        );
        db.save_provider("codex", &saved).unwrap();
        let path = crate::codex_config::get_codex_config_path();
        let now = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            format!("review_model = 'keep-review'\n{now}\n[profiles.work]\nmodel='keep-model'\n"),
        )
        .unwrap();
        let text=zeroize::Zeroizing::new("OPENAI_BASE_URL=https://api.openai.com/v1\nOPENAI_MODEL=gpt-5\nOPENAI_API_KEY=sk-synthetic-palette-fixture".to_owned());
        let intent = palette::Intent::review(&state, text).unwrap();
        assert!(matches!(
            intent.display().unwrap().1,
            palette::Disposition::Reuse
        ));
        let result = palette::apply(
            &state,
            uuid::Uuid::new_v4(),
            &palette_contract(),
            || Some(intent),
            || true,
            |_, _| panic!("unexpected new source"),
            |_| {},
        )
        .unwrap();
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("keep-review"));
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("keep-model"));
        assert_eq!(result.job.unwrap().status, ChangeJobStatus::Succeeded);
        assert_eq!(db.get_current_provider("codex").unwrap(), Some(saved.id));
        assert!(db
            .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
            .unwrap()
            .is_none());
        let receipts = db.palette_receipts(&palette_contract()).unwrap();
        assert_eq!(receipts.len(), 1);
        assert!(db.palette_receipts("unrelated").unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn palette515_prevents_unrelated_drift_while_admitting_the_plan() {
        let (_home, _guard, db, state, _, _) = setup_switch_state();
        let text=zeroize::Zeroizing::new("OPENAI_BASE_URL=https://api.openai.com/v1\nOPENAI_MODEL=gpt-5\nOPENAI_API_KEY=sk-synthetic-palette-fixture".to_owned());
        let intent = palette::Intent::review(&state, text).unwrap();
        let path = crate::codex_config::get_codex_config_path();
        let mut edited = std::fs::read_to_string(&path).unwrap();
        edited.push_str("\n# changed during admission\n");
        let first = std::cell::Cell::new(true);
        let _result = palette::apply(
            &state,
            uuid::Uuid::new_v4(),
            &palette_contract(),
            || Some(intent),
            || true,
            |m, k| crate::commands::ProviderQuickSetupRequest::from_palette(m, k).ok(),
            |_| {
                if first.replace(false) {
                    std::fs::write(&path, &edited).unwrap();
                }
            },
        );
        assert!(db
            .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
            .unwrap()
            .is_none());
        assert!(std::fs::read_to_string(&path).unwrap() == edited);
    }

    #[test]
    #[serial]
    fn palette515_wrong_credential_during_readback_cannot_report_success() {
        let (_home, _guard, db, state, _, _) = setup_switch_state();
        let text=zeroize::Zeroizing::new("OPENAI_BASE_URL=https://api.openai.com/v1\nOPENAI_MODEL=gpt-5\nOPENAI_API_KEY=sk-synthetic-palette-fixture".to_owned());
        let intent = palette::Intent::review(&state, text).unwrap();
        let path = crate::codex_config::get_codex_config_path();
        let changed = std::cell::Cell::new(false);
        let order = uuid::Uuid::new_v4();
        let result = palette::apply(
            &state,
            order,
            &palette_contract(),
            || Some(intent),
            || true,
            |m, k| crate::commands::ProviderQuickSetupRequest::from_palette(m, k).ok(),
            |event| {
                let job = db.get_change_job(&event.job_id).unwrap().unwrap();
                if job.steps.iter().any(|s| {
                    s.kind == ChangeStepKind::Readback && s.status == ChangeStepStatus::Running
                }) && !changed.replace(true)
                {
                    let config = std::fs::read_to_string(&path).unwrap();
                    assert!(config.contains("sk-synthetic-palette-fixture"));
                    std::fs::write(
                        &path,
                        config
                            .replace("sk-synthetic-palette-fixture", "sk-another-palette-fixture"),
                    )
                    .unwrap();
                }
            },
        )
        .unwrap();
        assert!(changed.get());
        let job = result.job.unwrap();
        assert_ne!(job.status, ChangeJobStatus::Succeeded);
        assert!(matches!(
            ChangePlanService::get_job(&state, &job.job_id),
            Err(ChangePlanErrorCode::JobNotFound)
        ));
        let history = db.palette_receipts(&palette_contract()).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].job_id, job.job_id);
        assert_ne!(history[0].status, ChangeJobStatus::Succeeded);
    }

    #[test]
    #[serial]
    fn palette515_detached_create_drift_and_idempotent_receipt() {
        use palette::{Disposition, Intent};
        use zeroize::Zeroizing;
        let (_home, _guard, db, state, _, _) = setup_switch_state();
        let text = || {
            Zeroizing::new("OPENAI_BASE_URL=https://api.openai.com/v1\nOPENAI_MODEL=gpt-5\nOPENAI_API_KEY=sk-synthetic-palette-fixture".to_owned())
        };
        let build = |model: &str, key: &str| {
            crate::commands::ProviderQuickSetupRequest::from_palette(model, key).ok()
        };
        let intent = Intent::review(&state, text()).unwrap();
        assert!(matches!(intent.display().unwrap().1, Disposition::Create));
        let order = uuid::Uuid::new_v4();
        let id = order.to_string();
        assert!(db.get_stored_change_plan(&id).unwrap().is_none());
        assert!(Review::clone_draft(&id).unwrap().is_none());
        let path = crate::codex_config::get_codex_config_path();
        let mut drift = std::fs::read_to_string(&path).unwrap();
        drift.push_str("\n# user edit after review\n");
        std::fs::write(&path, &drift).unwrap();
        assert!(matches!(
            palette::apply(
                &state,
                order,
                &palette_contract(),
                || Some(intent),
                || true,
                build,
                |_| {}
            ),
            Err(ChangePlanErrorCode::Stale)
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), drift);
        assert!(db.get_stored_change_plan(&id).unwrap().is_none());
        let intent = Intent::review(&state, text()).unwrap();
        let result = palette::apply(
            &state,
            order,
            &palette_contract(),
            || Some(intent),
            || true,
            build,
            |_| {},
        )
        .unwrap();
        let job = result.job.unwrap();
        assert_eq!(job.status, ChangeJobStatus::Succeeded);
        assert!(Review::clone_draft(&id).unwrap().is_none());
        let plan = db.get_stored_change_plan(&id).unwrap().unwrap();
        assert!(!serde_json::to_string(&plan.public)
            .unwrap()
            .contains("synthetic-palette"));
        let replay =
            ChangePlanService::idempotent_replay_if_consumed(&state, &id, &plan.public.plan_digest)
                .unwrap()
                .unwrap();
        assert_eq!(replay.error_code, Some(ChangePlanErrorCode::Stale));
        let owned = ChangePlanService::replay_with_contract(
            &state,
            &id,
            &plan.public.plan_digest,
            &palette_contract(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(owned.job.unwrap().job_id, job.job_id);
        let persisted = db
            .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
            .unwrap()
            .unwrap();
        assert!(
            palette::plain_endpoint(&persisted, "gpt-5"),
            "stored routing changed"
        );
        let resolved =
            crate::services::provider::ProviderCredentials::resolve(&state.db, "codex", &persisted)
                .unwrap();
        assert!(
            palette::plain_endpoint(&resolved, "gpt-5"),
            "resolved routing changed"
        );
        assert!(
            resolved
                .settings_config
                .pointer("/auth/OPENAI_API_KEY")
                .and_then(Value::as_str)
                == Some("sk-synthetic-palette-fixture"),
            "stored credential does not match"
        );
        assert!(
            !state
                .proxy_service
                .detect_takeover_in_live_config_for_app(&AppType::Codex),
            "proxy takeover"
        );
        palette::check_live_key("sk-synthetic-palette-fixture").unwrap();
        assert!(palette::check_live_key("sk-other-palette-fixture").is_err());
        let again = Intent::review(&state, text()).unwrap();
        assert!(matches!(again.display().unwrap().1, Disposition::Unchanged));
        assert!(Intent::review(
            &state,
            Zeroizing::new(text().replace("fixture", "otherkey"))
        )
        .is_err());
    }

    #[test]
    #[serial]
    fn tracked_provider_edit_preserves_external_changes_until_forced_undo() {
        let (_home, _guard, db, state, _current, target) = setup_switch_state();
        let mut edited = target.clone();
        edited.name = "Renamed provider".into();
        let receipt = ProviderService::tracked_mutation(
            &state,
            AppType::Codex,
            crate::services::provider::snapshot::Mutation::Update {
                provider: &target,
                original: None,
            },
            || ProviderService::update_for_tracked_mutation(&state, AppType::Codex, None, edited),
        )
        .unwrap();
        let id = receipt.snapshot_id.expect("a row-only edit has an undo ID");
        let mut external = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
        external.name = "External name".into();
        db.save_provider("codex", &external).unwrap();
        let owner = crate::services::provider::snapshot::ProviderDomain(&state);
        let refused = crate::services::change_snapshot::undo(&id, false, None, &owner).unwrap();
        assert_eq!(refused.status, "conflict");
        assert_eq!(
            refused.conflict_paths,
            vec![crate::config::display_user_path(
                &crate::config::get_app_config_dir().join("fyagent.db")
            )]
        );
        assert_eq!(
            db.get_provider_by_id(&target.id, "codex")
                .unwrap()
                .unwrap()
                .name,
            "External name"
        );
        assert_eq!(
            crate::services::change_snapshot::undo(&id, true, None, &owner)
                .unwrap()
                .status,
            "undone"
        );
        assert_eq!(
            db.get_provider_by_id(&target.id, "codex")
                .unwrap()
                .unwrap()
                .name,
            target.name
        );
    }

    #[test]
    #[serial]
    fn undo_provider_key_rotation_recovers_the_old_native_handle() {
        let (_home, _guard, db, state, _current, target) = setup_switch_state();
        let old = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
        let mut rotated = target.clone();
        rotated.settings_config["auth"]["OPENAI_API_KEY"] = json!("new-native-test-material");
        let result = ProviderService::tracked_mutation(
            &state,
            AppType::Codex,
            crate::services::provider::snapshot::Mutation::Update {
                provider: &target,
                original: None,
            },
            || ProviderService::update_for_tracked_mutation(&state, AppType::Codex, None, rotated),
        )
        .unwrap();
        let new = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
        assert_ne!(
            old.settings_config["credentialRef"],
            new.settings_config["credentialRef"]
        );
        crate::services::provider::ProviderCredentials::cleanup(&db).unwrap();
        let owner = crate::services::provider::snapshot::ProviderDomain(&state);
        crate::services::change_snapshot::undo(&result.snapshot_id.unwrap(), false, None, &owner)
            .unwrap();
        let restored = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
        assert_eq!(
            restored.settings_config["credentialRef"],
            old.settings_config["credentialRef"]
        );
        crate::services::provider::ProviderCredentials::resolve(&db, "codex", &restored).unwrap();
    }

    #[test]
    #[serial]
    fn plan_is_unique_stable_side_effect_free_and_secret_free() {
        let (home, _guard, db, state, current, target) = setup_switch_state();
        let before_live = read_live_settings(AppType::Codex).unwrap();
        let first = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let second = ChangePlanService::plan_codex_switch_at(&state, &target.id, 101).unwrap();
        assert_ne!(first.plan_id, second.plan_id);
        assert_eq!(first.plan_digest, second.plan_digest);
        assert_eq!(first.baseline_digest, second.baseline_digest);
        assert_eq!(first.adapter.adapter_id, "codex_provider_switch");
        assert_eq!(first.adapter.adapter_version, "1");
        assert_eq!(
            first.adapter.phases,
            vec![
                ChangeStepKind::Precheck,
                ChangeStepKind::Snapshot,
                ChangeStepKind::ManagedWrite,
                ChangeStepKind::Readback,
                ChangeStepKind::Finalize,
            ]
        );
        assert_eq!(
            first.adapter.idempotency_scope,
            ChangeIdempotencyScope::Plan
        );
        assert_eq!(
            first.adapter.cancel_mode,
            ChangeCancelMode::BeforeManagedWrite
        );
        assert_eq!(
            first.adapter.compensation_mode,
            ChangeCompensationMode::WriterOwnedRollback
        );
        assert_eq!(
            db.get_current_provider(AppType::Codex.as_str()).unwrap(),
            Some(current.id)
        );
        assert_eq!(read_live_settings(AppType::Codex).unwrap(), before_live);
        assert!(db.list_recoverable_change_jobs().unwrap().is_empty());

        let conn = db.conn.lock().unwrap();
        let persisted: String = conn
            .query_row(
                "SELECT group_concat(quote(plan_id || operation || target_provider_id || target_provider_name || plan_digest || baseline_digest || coalesce(db_baseline_provider_id,'') || coalesce(device_baseline_provider_id,'') || target_definition_digest || live_baseline_digest || target_projection_digest || contract_digest || secret_capability)) FROM change_plans",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!persisted.contains("sentinel"));
        assert!(!persisted.contains("settingsConfig"));
        assert!(!persisted.contains(home.path().to_string_lossy().as_ref()));
    }

    #[test]
    #[serial]
    fn apply_uses_the_lock_held_provider_writer_once_without_reentrant_locking() {
        let (_home, _guard, db, state, current, target) = setup_switch_state();
        let live_before = std::fs::read(crate::codex_config::get_codex_config_path()).unwrap();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let writer_calls = AtomicUsize::new(0);

        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |target_id| {
                writer_calls.fetch_add(1, Ordering::SeqCst);
                ProviderService::with_live_config_result(AppType::Codex, || {
                    ProviderService::switch_with_lock_held(&state, AppType::Codex, target_id)
                        .map(|_| true)
                })
                .map(|result| WriterReceipt {
                    live_config_changed: result.live_config_changed,
                })
            },
        )
        .unwrap();

        assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
        assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Admitted);
        assert_eq!(
            db.get_current_provider(AppType::Codex.as_str()).unwrap(),
            Some(target.id)
        );
        let job = outcome.job.unwrap();
        let snapshot_id = job
            .snapshot_id
            .as_deref()
            .expect("Codex switch published a snapshot");
        let persisted = db.get_change_job(&job.job_id).unwrap().unwrap();
        assert_eq!(persisted.snapshot_id, job.snapshot_id);
        let undo = crate::services::change_snapshot::undo(
            snapshot_id,
            false,
            None,
            &crate::services::provider::snapshot::ProviderDomain(&state),
        )
        .unwrap();
        assert_eq!(undo.status, "undone");
        assert_eq!(
            db.get_current_provider("codex").unwrap().as_deref(),
            Some(current.id.as_str())
        );
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Codex).as_deref(),
            Some(current.id.as_str())
        );
        assert_eq!(
            std::fs::read(crate::codex_config::get_codex_config_path()).unwrap(),
            live_before
        );
    }

    #[test]
    #[serial]
    fn codex515_quick_switch_keeps_reconfirmed_mcp_edits_even_for_known_servers() {
        let (_home, _guard, db, state, _, _) = setup_switch_state();
        let quick = provider("fyagent-v2-quick-setup-codex", "FyAgent Codex", "gpt-quick");
        db.save_provider("codex", &quick).unwrap();
        for (id, enabled) in [("demo", true), ("paused", false)] {
            db.save_mcp_server(
                &serde_json::from_value(json!({
                    "id": id, "name": id, "apps": {"codex": enabled},
                    "server": {"command": "echo", "args": ["database"]}
                }))
                .unwrap(),
            )
            .unwrap();
        }
        let plan = ChangePlanService::plan_codex_switch_at(&state, &quick.id, 100).unwrap();
        let path = crate::codex_config::get_codex_config_path();
        let original = std::fs::read_to_string(&path).unwrap();
        let extra = r#"
[mcp_servers.demo]
command = "echo"
args = ["local"] # user changed this
[mcp_servers.paused]
command = "echo"
args = ["also local"]
"#;
        std::fs::write(&path, format!("{original}{extra}")).unwrap();
        let apply = |id: &str, digest: &str| {
            ChangePlanService::apply_codex_switch_at_with_writer(
                &state,
                id,
                digest,
                103,
                |target| switch_test_target(&state, target),
            )
            .unwrap()
        };
        assert_eq!(
            apply(&plan.plan_id, &plan.plan_digest).error_code,
            Some(ChangePlanErrorCode::RepreviewRequired)
        );
        let fresh = ChangePlanService::plan_codex_switch_at(&state, &quick.id, 102).unwrap();
        assert_eq!(
            apply(&fresh.plan_id, &fresh.plan_digest)
                .job
                .unwrap()
                .status,
            ChangeJobStatus::Succeeded
        );
        let written = std::fs::read_to_string(&path).unwrap();
        let parsed: toml::Value = toml::from_str(&written).unwrap();
        assert_eq!(
            parsed["mcp_servers"]["demo"]["args"][0].as_str(),
            Some("local")
        );
        assert_eq!(
            parsed["mcp_servers"]["paused"]["args"][0].as_str(),
            Some("also local")
        );
        assert!(written.contains("# user changed this"));
    }

    #[test]
    #[serial]
    fn quick_setup_target_projection_matches_targeted_live_patch_writer() {
        let (_home, _guard, db, state, current, _target) = setup_switch_state();
        let quick_setup = provider("fyagent-v2-quick-setup-codex", "FyAgent Codex", "gpt-quick");
        db.save_provider(AppType::Codex.as_str(), &quick_setup)
            .unwrap();

        let live_config = "# user-owned-comment\nmodel_provider = \"custom\"\nmodel = \"gpt-current\"\nreview_model = \"gpt-review\"\n\
             [model_providers.custom]\nname = \"Current\"\nbase_url = \"https://example.test/v1\"\nwire_api = \"responses\"\ncustom_user_field = \"keep-me\"\n\
             [features]\nplugins = true\n\n[mcp_servers.user_owned]\ncommand = \"echo\"\nargs = [\"keep\"]\n"
            .to_string();
        crate::codex_config::write_codex_live_atomic(
            &json!({"OPENAI_API_KEY": format!("sentinel-{}", current.id)}),
            Some(&live_config),
        )
        .unwrap();

        let plan = ChangePlanService::plan_codex_switch_at(&state, &quick_setup.id, 100).unwrap();
        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |target_id| {
                ProviderService::with_live_config_result(AppType::Codex, || {
                    ProviderService::switch_with_lock_held(&state, AppType::Codex, target_id)
                        .map(|_| true)
                })
                .map(|result| WriterReceipt {
                    live_config_changed: result.live_config_changed,
                })
            },
        )
        .unwrap();
        let job = outcome.job.expect("admitted job");
        assert_eq!(job.status, ChangeJobStatus::Succeeded);
        assert_eq!(job.recovery_state, RecoveryState::NotNeeded);

        let live = crate::codex_config::read_codex_config_text().unwrap();
        assert!(live.contains("# user-owned-comment"));
        let parsed: toml::Value = toml::from_str(&live).unwrap();
        assert_eq!(parsed["review_model"].as_str(), Some("gpt-review"));
        assert_eq!(parsed["features"]["plugins"].as_bool(), Some(true));
        assert_eq!(
            parsed["mcp_servers"]["user_owned"]["command"].as_str(),
            Some("echo")
        );
        assert_eq!(
            parsed["model_providers"]["custom"]["custom_user_field"].as_str(),
            Some("keep-me"),
            "Quick Setup owns route fields, not unrelated fields in the selected table"
        );
    }

    #[test]
    #[serial]
    fn review501_local_precheck_exposes_four_distinct_reasons_without_a_job() {
        let (_home, _guard, db, state, _current, target) = setup_switch_state();
        let mut missing = target.clone();
        missing.id = "missing-key".into();
        missing.settings_config["auth"] = json!({});
        let mut malformed = target.clone();
        malformed.id = "bad-shape".into();
        malformed.settings_config["config"] = json!("invalid = [toml");
        let mut managed = target.clone();
        managed.id = "managed-no-account".into();
        managed.meta = Some(crate::provider::ProviderMeta {
            provider_type: Some("codex_oauth".into()),
            ..Default::default()
        });
        for fixture in [&missing, &malformed, &managed] {
            db.save_provider_record("codex", fixture).unwrap();
        }
        let bound = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
        let id = bound.settings_config["credentialRef"].as_str().unwrap();
        let credential = db.provider_credential(id, &target.id).unwrap().unwrap();
        db.provider_secrets.delete(&credential.handle).unwrap();
        let observed = [&target, &managed, &malformed, &missing].map(|source| {
            let failure =
                ChangePlanService::plan_codex_switch_at(&state, &source.id, 101).unwrap_err();
            serde_json::to_value(failure).unwrap()
        });
        assert_eq!(
            json!(observed),
            json!([
                "credential_read_failed",
                "managed_binding_unavailable",
                "invalid_configuration",
                "missing_api_key"
            ])
        );
        assert!(db.list_recoverable_change_jobs().unwrap().is_empty());
        let count: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM change_plans", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn review501_legacy_unavailable_stays_neutral_and_unknown_codes_are_rejected() {
        let old: ChangePlanErrorCode =
            serde_json::from_value(json!("secret_dependency_unavailable")).unwrap();
        assert_eq!(
            serde_json::to_value(ApplyChangePlanOutcome::rejected(old)).unwrap(),
            json!({"kind":"rejected","errorCode":"secret_dependency_unavailable"})
        );
        assert!(
            serde_json::from_value::<ChangePlanErrorCode>(json!("arbitrary_provider_reply"))
                .is_err()
        );
    }

    #[test]
    #[serial]
    fn credential_capability_accepts_only_extractable_unmanaged_target_material() {
        let (_home, _guard, db, state, _current, target) = setup_switch_state();

        let mut active_token = target.clone();
        active_token.id = "active-token".to_string();
        active_token.settings_config = json!({
            "auth": {},
            "config": "model_provider = \"active\"\nmodel = \"gpt-target\"\n[model_providers.active]\nname = \"Active\"\nbase_url = \"https://example.test/v1\"\nwire_api = \"responses\"\nexperimental_bearer_token = \"token-active\"\n"
        });
        db.save_provider(AppType::Codex.as_str(), &active_token)
            .unwrap();
        assert!(ChangePlanService::plan_codex_switch_at(&state, &active_token.id, 100).is_ok());

        let mut inactive_token = active_token.clone();
        inactive_token.id = "inactive-token".to_string();
        inactive_token.settings_config = json!({
            "auth": {},
            "config": "model_provider = \"active\"\nmodel = \"gpt-target\"\n[model_providers.active]\nname = \"Active\"\nbase_url = \"https://example.test/v1\"\nwire_api = \"responses\"\n[model_providers.inactive]\nexperimental_bearer_token = \"token-inactive\"\n"
        });
        db.save_provider_record(AppType::Codex.as_str(), &inactive_token)
            .unwrap();
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &inactive_token.id, 101),
            Err(ChangePlanErrorCode::MissingApiKey)
        );

        let mut managed = target.clone();
        managed.id = "managed".to_string();
        managed.meta = Some(crate::provider::ProviderMeta {
            provider_type: Some("codex_oauth".to_string()),
            ..Default::default()
        });
        db.save_provider(AppType::Codex.as_str(), &managed).unwrap();
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &managed.id, 102),
            Err(ChangePlanErrorCode::ManagedBindingUnavailable)
        );

        let mut unknown = target.clone();
        unknown.id = "unknown-type".to_string();
        unknown.meta = Some(crate::provider::ProviderMeta {
            provider_type: Some("future_managed_type".to_string()),
            ..Default::default()
        });
        db.save_provider(AppType::Codex.as_str(), &unknown).unwrap();
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &unknown.id, 103),
            Err(ChangePlanErrorCode::InvalidConfiguration)
        );
    }

    #[test]
    #[serial]
    fn credential_capability_rejects_legacy_json_without_vault_account() {
        let (home, _guard, db, state, _current, target) = setup_switch_state();
        let store_dir = home.path().join(".fyagent");
        std::fs::create_dir_all(&store_dir).unwrap();
        std::fs::write(
            store_dir.join("xai_oauth_auth.json"),
            r#"{"version":1,"default_account_id":"acct-xai","accounts":{"acct-xai":{"account_id":"acct-xai","login":"fixture","refresh_token":"fixture-refresh","authenticated_at":1,"requires_reauth":false}}}"#,
        )
        .unwrap();

        let mut xai = target.clone();
        xai.id = "xai-oauth-target".to_string();
        xai.meta = Some(crate::provider::ProviderMeta {
            provider_type: Some("xai_oauth".to_string()),
            auth_binding: Some(crate::provider::AuthBinding {
                source: crate::provider::AuthBindingSource::ManagedAccount,
                auth_provider: Some("xai_oauth".to_string()),
                account_id: Some("acct-xai".to_string()),
            }),
            ..Default::default()
        });
        db.save_provider(AppType::Codex.as_str(), &xai).unwrap();
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &xai.id, 300),
            Err(ChangePlanErrorCode::ManagedBindingUnavailable)
        );

        xai.meta
            .as_mut()
            .unwrap()
            .auth_binding
            .as_mut()
            .unwrap()
            .account_id = Some("missing-account".to_string());
        db.save_provider(AppType::Codex.as_str(), &xai).unwrap();
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &xai.id, 301),
            Err(ChangePlanErrorCode::ManagedBindingUnavailable)
        );
    }

    #[test]
    #[serial]
    fn malformed_target_and_live_read_error_fail_closed_without_plan() {
        let (_home, _guard, db, state, _current, mut target) = setup_switch_state();
        target.settings_config["config"] = Value::String("not = [valid".to_string());
        // A legacy/corrupt row can predate the credential-aware save boundary.
        db.save_provider_record(AppType::Codex.as_str(), &target)
            .unwrap();
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &target.id, 100),
            Err(ChangePlanErrorCode::InvalidConfiguration)
        );

        target.settings_config = provider("fixture", "Fixture", "gpt-target").settings_config;
        db.save_provider(AppType::Codex.as_str(), &target).unwrap();
        std::fs::write(crate::codex_config::get_codex_auth_path(), b"{invalid-json")
            .expect("corrupt test-only live auth");
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &target.id, 101),
            Err(ChangePlanErrorCode::InvalidConfiguration)
        );

        let plans: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM change_plans", [], |row| row.get(0))
            .unwrap();
        assert_eq!(plans, 0);
    }

    #[test]
    #[serial]
    fn apply_revalidates_credentials_before_consuming_plan_or_calling_writer() {
        let (_home, _guard, db, state, _current, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let stored = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
        let reference = stored.settings_config["credentialRef"].as_str().unwrap();
        let credential = db
            .provider_credential(reference, &target.id)
            .unwrap()
            .unwrap();
        db.provider_secrets.delete(&credential.handle).unwrap();
        let calls = AtomicUsize::new(0);

        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();

        assert_eq!(
            outcome.error_code,
            Some(ChangePlanErrorCode::CredentialReadFailed)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            db.get_stored_change_plan(&plan.plan_id)
                .unwrap()
                .unwrap()
                .public
                .status,
            ChangePlanStatus::Ready
        );
        assert!(db.list_recoverable_change_jobs().unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn official_source_requires_preserved_login_and_never_uses_saved_provider_credentials() {
        let (_home, _guard, db, state, _current, _target) = setup_switch_state();
        let mut official = provider(
            crate::database::CODEX_OFFICIAL_PROVIDER_ID,
            "Codex Official",
            "gpt-official",
        );
        official.category = Some("official".to_string());
        official.settings_config["config"] = json!("model = 'gpt-official'\n");
        official.settings_config["auth"] = json!({});
        db.save_provider(AppType::Codex.as_str(), &official)
            .unwrap();

        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &official.id, 100),
            Err(ChangePlanErrorCode::ManagedBindingUnavailable)
        );

        let live = read_live_settings(AppType::Codex).unwrap();
        crate::codex_config::write_codex_live_atomic(
            &json!({"tokens": {"access_token": "strict-login"}}),
            live.get("config").and_then(Value::as_str),
        )
        .unwrap();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &official.id, 101).unwrap();

        official.settings_config["auth"] =
            json!({"last_refresh": "metadata", "tokens": {"account_id": "metadata-only"}});
        db.save_provider(AppType::Codex.as_str(), &official)
            .unwrap();
        assert!(ChangePlanService::plan_codex_switch_at(&state, &official.id, 102).is_ok());

        official.settings_config["auth"] = json!({});
        db.save_provider(AppType::Codex.as_str(), &official)
            .unwrap();
        crate::codex_config::write_codex_live_atomic(
            &json!({}),
            live.get("config").and_then(Value::as_str),
        )
        .unwrap();
        let calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            102,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();
        assert_eq!(
            outcome.error_code,
            Some(ChangePlanErrorCode::ManagedBindingUnavailable)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            db.get_stored_change_plan(&plan.plan_id)
                .unwrap()
                .unwrap()
                .public
                .status,
            ChangePlanStatus::Ready
        );

        official.settings_config["auth"] = json!({"tokens": {"refresh_token": "target-login"}});
        db.save_provider(AppType::Codex.as_str(), &official)
            .unwrap();
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &official.id, 200),
            Err(ChangePlanErrorCode::ManagedBindingUnavailable)
        );

        official.settings_config["auth"] = json!({"OPENAI_API_KEY": "target-key"});
        db.save_provider(AppType::Codex.as_str(), &official)
            .unwrap();
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &official.id, 201),
            Err(ChangePlanErrorCode::ManagedBindingUnavailable)
        );

        official.settings_config["auth"] = json!({});
        official.meta = Some(crate::provider::ProviderMeta {
            auth_binding: Some(crate::provider::AuthBinding {
                source: crate::provider::AuthBindingSource::ManagedAccount,
                auth_provider: Some("managed-codex".to_string()),
                account_id: Some("account".to_string()),
            }),
            ..Default::default()
        });
        db.save_provider(AppType::Codex.as_str(), &official)
            .unwrap();
        crate::codex_config::write_codex_live_atomic(
            &json!({"tokens": {"access_token": "strict-login"}}),
            live.get("config").and_then(Value::as_str),
        )
        .unwrap();
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &official.id, 202),
            Err(ChangePlanErrorCode::ManagedBindingUnavailable)
        );
    }

    #[test]
    #[serial]
    fn route515_invalid_saved_model_cannot_receive_a_switch_approval() {
        let (_home, _guard, db, state, _, _) = setup_switch_state();
        let invalid = provider("invalid-row", "Mock", "   ");
        db.save_provider("codex", &invalid).unwrap();
        assert!(ChangePlanService::plan_codex_switch_at(&state, &invalid.id, 100).is_err());
    }

    #[test]
    #[serial]
    fn route515_palette_must_not_reuse_a_reserved_provider_table() {
        let mut saved = crate::commands::ProviderQuickSetupRequest::from_palette(
            "gpt-5",
            "sk-synthetic-palette-fixture",
        )
        .unwrap();
        saved.id = "legacy".into();
        saved.settings_config["config"] = Value::String(
            saved.settings_config["config"]
                .as_str()
                .unwrap()
                .replace("fyagent_openai", "ollama"),
        );
        assert!(!palette::plain_endpoint(&saved, "gpt-5"));
    }

    #[tokio::test]
    #[serial]
    async fn route515_backup_only_quick_switch_must_match_its_actual_writer() {
        let (_home, _guard, db, state, _, _) = setup_switch_state();
        let live = read_live_settings(AppType::Codex).unwrap();
        db.save_live_backup("codex", &serde_json::to_string(&live).unwrap())
            .await
            .unwrap();
        let quick = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-quick");
        db.save_provider("codex", &quick).unwrap();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &quick.id, 100).unwrap();
        let result = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |id| switch_test_target(&state, id),
        )
        .unwrap();
        assert_eq!(result.job.unwrap().status, ChangeJobStatus::Succeeded);
    }

    #[tokio::test]
    #[serial]
    async fn route515_unowned_placeholder_does_not_choose_a_hot_switch() {
        let (_home, _guard, db, state, current, target) = setup_switch_state();
        state
            .proxy_service
            .sync_codex_live_from_provider_while_proxy_active(&current)
            .await
            .unwrap();
        db.delete_live_backup("codex").await.unwrap();
        let env = inspect_codex_switch_environment(&state).unwrap();
        assert!(env.live_taken_over && !env.has_live_backup);
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let result = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |id| switch_test_target(&state, id),
        )
        .unwrap();
        assert_eq!(result.job.unwrap().status, ChangeJobStatus::Succeeded);
    }

    fn route515_proxy_state(id: &str, attached: bool) {
        use crate::mode::state::{self, Mode, ModeState};
        state::update(&crate::live::engine::DeviceStore::for_device(), |live| {
            live.apps
                .entry("codex".into())
                .or_default()
                .set_mode_state(ModeState {
                    mode: Some(Mode::Proxy),
                    attached,
                    proxy_route: Some(id.into()),
                    ..Default::default()
                });
        })
        .unwrap();
    }

    #[tokio::test]
    #[serial]
    async fn route515_quick_switch_success_requires_the_effective_proxy_route() {
        let (_home, _guard, db, state, current, _) = setup_switch_state();
        let target = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-quick");
        db.save_provider("codex", &target).unwrap();
        state
            .proxy_service
            .sync_codex_live_from_provider_while_proxy_active(&current)
            .await
            .unwrap();
        route515_proxy_state(&current.id, true);
        let path = crate::codex_config::get_codex_config_path();
        let original = std::fs::read(&path).unwrap();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100);
        if let Ok(plan) = plan {
            let result = ChangePlanService::apply_codex_switch_at_with_writer(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                101,
                |id| switch_test_target(&state, id),
            )
            .unwrap();
            let job = result.job.unwrap();
            assert_eq!(job.status, ChangeJobStatus::Succeeded);
            let actual = crate::mode::current::provider_in_use(&db, &AppType::Codex)
                .unwrap()
                .unwrap();
            assert_eq!(
                actual.id, target.id,
                "reported success but traffic stayed on the old route"
            );
        } else {
            assert_eq!(plan, Err(ChangePlanErrorCode::ProxyRouteRequired));
            assert!(std::fs::read(&path).unwrap() == original);
            assert_eq!(db.get_current_provider("codex").unwrap(), Some(current.id));
        }
    }

    #[test]
    #[serial]
    fn route515_detached_proxy_switch_must_not_report_restoration_after_changing_route() {
        let (_home, _guard, db, state, current, target) = setup_switch_state();
        route515_proxy_state(&current.id, false);
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100);
        if let Ok(plan) = plan {
            let result = ChangePlanService::apply_codex_switch_at_with_writer(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                101,
                |id| switch_test_target(&state, id),
            )
            .unwrap();
            let actual = crate::mode::current::provider_in_use(&db, &AppType::Codex)
                .unwrap()
                .unwrap();
            assert_eq!(actual.id, target.id);
            assert_eq!(result.job.unwrap().status, ChangeJobStatus::Succeeded);
        } else {
            assert_eq!(plan, Err(ChangePlanErrorCode::ProxyRouteRequired));
            assert_eq!(
                crate::mode::current::mode_state(&AppType::Codex).proxy_route,
                Some(current.id)
            );
        }
    }

    #[test]
    #[serial]
    fn takeover_mode_drift_is_stale_before_writer_and_does_not_consume_plan() {
        let (_home, _guard, db, state, _current, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let live = read_live_settings(AppType::Codex).unwrap();
        futures::executor::block_on(db.save_live_backup(
            AppType::Codex.as_str(),
            &serde_json::to_string(&live).unwrap(),
        ))
        .unwrap();
        let calls = AtomicUsize::new(0);

        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();

        assert_eq!(outcome.error_code, Some(ChangePlanErrorCode::Stale));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            db.get_stored_change_plan(&plan.plan_id)
                .unwrap()
                .unwrap()
                .public
                .status,
            ChangePlanStatus::Ready
        );
    }

    #[tokio::test]
    #[serial]
    async fn takeover_plan_projection_matches_the_real_hot_switch_writer() {
        let (_home, _guard, db, state, current, target) = setup_switch_state();
        let live = read_live_settings(AppType::Codex).unwrap();
        db.save_live_backup(
            AppType::Codex.as_str(),
            &serde_json::to_string(&live).unwrap(),
        )
        .await
        .unwrap();
        state
            .proxy_service
            .sync_codex_live_from_provider_while_proxy_active(&current)
            .await
            .unwrap();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let calls = AtomicUsize::new(0);

        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |target_id| {
                calls.fetch_add(1, Ordering::SeqCst);
                ProviderService::with_live_config_result(AppType::Codex, || {
                    ProviderService::switch_with_lock_held(&state, AppType::Codex, target_id)
                        .map(|_| true)
                })
                .map(|result| WriterReceipt {
                    live_config_changed: result.live_config_changed,
                })
            },
        )
        .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Admitted);
        assert_eq!(outcome.job.unwrap().status, ChangeJobStatus::Succeeded);
    }

    #[tokio::test]
    #[serial]
    async fn backup_only_plan_projection_matches_the_real_hot_switch_writer() {
        let (_home, _guard, db, state, _current, target) = setup_switch_state();
        let live = read_live_settings(AppType::Codex).unwrap();
        db.save_live_backup(
            AppType::Codex.as_str(),
            &serde_json::to_string(&live).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(
            inspect_codex_switch_environment(&state)
                .unwrap()
                .mode_code(),
            "backup_only"
        );
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let calls = AtomicUsize::new(0);

        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |target_id| {
                calls.fetch_add(1, Ordering::SeqCst);
                ProviderService::with_live_config_result(AppType::Codex, || {
                    ProviderService::switch_with_lock_held(&state, AppType::Codex, target_id)
                        .map(|_| true)
                })
                .map(|result| WriterReceipt {
                    live_config_changed: result.live_config_changed,
                })
            },
        )
        .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Admitted);
        assert_eq!(outcome.job.unwrap().status, ChangeJobStatus::Succeeded);
        let readback =
            inspect_codex_switch(&state, &target.id, CodexSwitchIntent::Provider).unwrap();
        assert_eq!(
            readback.live_projection_digest,
            readback.target_projection_digest
        );
    }

    #[test]
    #[serial]
    fn secret_blocked_plan_and_apply_write_nothing_and_never_call_writer() {
        let (_home, _guard, db, state, _current, target) = setup_switch_state();
        let mut blocked = target.clone();
        blocked.id = "blocked".to_string();
        blocked.settings_config["auth"] = json!({});
        db.save_provider(AppType::Codex.as_str(), &blocked).unwrap();
        assert_eq!(
            ChangePlanService::plan_codex_switch_at(&state, &blocked.id, 100),
            Err(ChangePlanErrorCode::MissingApiKey)
        );
        let count: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM change_plans", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);

        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE change_plans SET secret_capability='secret_dependency_unavailable' WHERE plan_id=?1",
                [&plan.plan_id],
            )
            .unwrap();
        let calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();
        assert_eq!(
            outcome.error_code,
            Some(ChangePlanErrorCode::SecretDependencyUnavailable)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(db.list_recoverable_change_jobs().unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn persisted_plan_digest_remains_bound_to_the_current_adapter_descriptor() {
        let (_home, _guard, db, state, _current, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let tampered_digest = "0".repeat(64);
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE change_plans SET plan_digest=?1 WHERE plan_id=?2",
                [&tampered_digest, &plan.plan_id],
            )
            .unwrap();

        let calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &tampered_digest,
            101,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();
        assert_eq!(outcome.error_code, Some(ChangePlanErrorCode::Stale));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(db
            .get_change_job_by_plan_id(&plan.plan_id)
            .unwrap()
            .is_none());
    }

    #[test]
    #[serial]
    fn normal_apply_calls_writer_once_and_replay_stale_expired_call_zero_times() {
        let (_home, _guard, _db, state, _current, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                switch_test_target(&state, &target.id)
            },
        )
        .unwrap();
        let job = outcome.job.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(job.status, ChangeJobStatus::Succeeded);
        assert_eq!(job.result_code, ChangeResultCode::AppliedRestartRecommended);
        assert_eq!(job.usage_evidence, UsageEvidence::NotObserved);
        assert_eq!(job.events.len(), 6);
        assert!(job
            .events
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence));

        let replay = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            102,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();
        assert_eq!(replay.kind, ChangeApplyOutcomeKind::IdempotentReplay);
        assert_eq!(replay.error_code, None);
        assert_eq!(
            replay.job.as_ref().map(|job| job.job_id.as_str()),
            Some(job.job_id.as_str())
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    #[serial]
    fn concurrent_apply_admits_one_consumer_only() {
        let (_home, _guard, _db, state, _current, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let barrier = Arc::new(Barrier::new(3));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let state = state.clone();
            let barrier = barrier.clone();
            let calls = calls.clone();
            let plan_id = plan.plan_id.clone();
            let plan_digest = plan.plan_digest.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                ChangePlanService::apply_codex_switch_at_with_writer(
                    &state,
                    &plan_id,
                    &plan_digest,
                    101,
                    |_| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Err::<WriterReceipt, _>(())
                    },
                )
                .unwrap()
            }));
        }
        barrier.wait();
        let outcomes: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| outcome.kind == ChangeApplyOutcomeKind::Admitted)
                .count(),
            1
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| outcome.kind == ChangeApplyOutcomeKind::IdempotentReplay)
                .count(),
            1
        );
    }

    #[test]
    #[serial]
    fn credential_rotation_after_plan_is_stale_before_writer() {
        let (_home, _guard, db, state, _current, mut target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        target.settings_config["auth"]["OPENAI_API_KEY"] = json!("fixture-rotated-native-key");
        db.save_provider("codex", &target).unwrap();
        let calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();
        assert_eq!(outcome.error_code, Some(ChangePlanErrorCode::Stale));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    #[serial]
    fn retargeted_plan_to_another_valid_provider_is_rejected_without_writing() {
        let (_home, _guard, db, state, _current, target) = setup_switch_state();
        let target2 = provider("target2", "Target 2", "gpt-target2");
        db.save_provider(AppType::Codex.as_str(), &target2).unwrap();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE change_plans SET target_provider_id=?1 WHERE plan_id=?2",
                [&target2.id, &plan.plan_id],
            )
            .unwrap();

        let calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();
        assert_eq!(outcome.error_code, Some(ChangePlanErrorCode::Stale));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(db
            .get_change_job_by_plan_id(&plan.plan_id)
            .unwrap()
            .is_none());
        assert!(db.list_recoverable_change_jobs().unwrap().is_empty());
    }

    #[test]
    #[serial]
    fn stale_expired_and_invalid_requests_never_call_writer() {
        let (_home, _guard, db, state, _current, mut target) = setup_switch_state();
        let calls = AtomicUsize::new(0);

        let stale = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        target.settings_config["config"] = Value::String(
            "model_provider = \"custom\"\nmodel = \"drifted\"\n[model_providers.custom]\nname=\"Custom\"\nbase_url=\"https://example.test/v1\"\nwire_api=\"responses\"\n".into(),
        );
        db.save_provider(AppType::Codex.as_str(), &target).unwrap();
        let stale_outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &stale.plan_id,
            &stale.plan_digest,
            101,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();
        assert_eq!(stale_outcome.error_code, Some(ChangePlanErrorCode::Stale));

        let expired = ChangePlanService::plan_codex_switch_at(&state, &target.id, 200).unwrap();
        let expired_outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &expired.plan_id,
            &expired.plan_digest,
            expired.expires_at,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();
        assert_eq!(
            expired_outcome.error_code,
            Some(ChangePlanErrorCode::Expired)
        );

        let invalid = ChangePlanService::plan_codex_switch_at(&state, &target.id, 300).unwrap();
        let invalid_outcome = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &invalid.plan_id,
            "wrong-digest",
            301,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
        )
        .unwrap();
        assert_eq!(
            invalid_outcome.error_code,
            Some(ChangePlanErrorCode::InvalidDigest)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    #[serial]
    fn mixed_readback_requires_recovery_and_reconcile_never_replays_writer() {
        let (_home, _guard, db, state, current, target) = setup_switch_state();
        let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        let calls = AtomicUsize::new(0);
        let mixed = ChangePlanService::apply_codex_switch_at_with_writer(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            101,
            |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                db.set_current_provider(AppType::Codex.as_str(), &target.id)
                    .unwrap();
                Err::<WriterReceipt, _>(())
            },
        )
        .unwrap()
        .job
        .unwrap();
        assert_eq!(mixed.status, ChangeJobStatus::Failed);
        assert_eq!(mixed.recovery_state, RecoveryState::RecoveryRequired);
        assert_eq!(mixed.result_code, ChangeResultCode::PostWriteMismatch);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(db.list_recoverable_change_jobs().unwrap().len(), 1);

        let first_review = ChangePlanService::get_job(&state, &mixed.job_id).unwrap();
        let second_review = ChangePlanService::get_job(&state, &mixed.job_id).unwrap();
        assert_eq!(mixed.revision, first_review.revision);
        assert_eq!(mixed.events, first_review.events);
        assert_eq!(first_review.revision, second_review.revision);
        assert_eq!(first_review.events, second_review.events);

        ProviderService::switch(&state, AppType::Codex, &target.id).unwrap();
        let converged = ChangePlanService::get_job(&state, &mixed.job_id).unwrap();
        assert_eq!(converged.status, ChangeJobStatus::Warning);
        assert_eq!(
            converged.result_code,
            ChangeResultCode::RecoveredTargetReached
        );
        assert_eq!(converged.recovery_state, RecoveryState::NotNeeded);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "reconcile must not replay writer"
        );
        assert!(db.list_recoverable_change_jobs().unwrap().is_empty());

        let second = ChangePlanService::plan_codex_switch_at(&state, &current.id, 200).unwrap();
        let inspected =
            inspect_codex_switch(&state, &current.id, CodexSwitchIntent::Provider).unwrap();
        db.admit_change_plan(
            &second.plan_id,
            &second.plan_digest,
            &inspected.baseline_digest,
            "interrupted-job",
            201,
        )
        .unwrap();
        let before = db.get_current_provider(AppType::Codex.as_str()).unwrap();
        let barrier = Arc::new(Barrier::new(3));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let state = state.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                ChangePlanService::get_job(&state, "interrupted-job").unwrap()
            }));
        }
        barrier.wait();
        let reconciled = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            db.get_current_provider(AppType::Codex.as_str()).unwrap(),
            before
        );
        for snapshot in &reconciled {
            assert_eq!(
                snapshot
                    .steps
                    .iter()
                    .find(|step| step.kind == ChangeStepKind::Finalize)
                    .unwrap()
                    .code,
                "reconciled_without_replay"
            );
            assert_eq!(
                snapshot
                    .events
                    .iter()
                    .filter(|event| event.phase == ChangeStepKind::Finalize)
                    .count(),
                1
            );
        }
    }

    #[test]
    #[serial]
    fn cancellation_wins_only_before_managed_write_and_observer_reads_committed_snapshots() {
        {
            let (_home, _guard, db, state, _current, target) = setup_switch_state();
            let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
            let writer_calls = AtomicUsize::new(0);
            let cancel_sent = AtomicBool::new(false);
            let cancel_code = Mutex::new(None);
            let hints = Mutex::new(Vec::new());

            let outcome = ChangePlanService::apply_codex_switch_at_with_writer_observer_and_fault(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                101,
                |_| {
                    writer_calls.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, ()>(WriterReceipt {
                        live_config_changed: false,
                    })
                },
                |hint| {
                    let persisted = db
                        .get_change_job(&hint.job_id)
                        .unwrap()
                        .expect("observer hint must reference a committed snapshot");
                    assert_eq!(persisted.event_seq, hint.event_seq);
                    hints.lock().unwrap().push(hint.event_seq);

                    let snapshot_done = persisted.steps.iter().any(|step| {
                        step.kind == ChangeStepKind::Snapshot
                            && step.status == ChangeStepStatus::Succeeded
                    });
                    let write_pending = persisted.steps.iter().any(|step| {
                        step.kind == ChangeStepKind::ManagedWrite
                            && step.status == ChangeStepStatus::Pending
                    });
                    if snapshot_done && write_pending && !cancel_sent.swap(true, Ordering::SeqCst) {
                        let cancelled =
                            ChangePlanService::cancel_job(&state, &persisted.job_id).unwrap();
                        *cancel_code.lock().unwrap() = Some(cancelled.code);
                    }
                },
                None,
            )
            .unwrap();

            let job = outcome.job.expect("cancelled job");
            assert_eq!(writer_calls.load(Ordering::SeqCst), 0);
            assert_eq!(
                *cancel_code.lock().unwrap(),
                Some(ChangeCancelCode::Accepted)
            );
            assert_eq!(job.status, ChangeJobStatus::Cancelled);
            assert_eq!(job.result_code, ChangeResultCode::CancelledBeforeWrite);
            assert!(job.partial_result.is_none());
            assert!(hints
                .lock()
                .unwrap()
                .windows(2)
                .all(|pair| pair[0] < pair[1]));

            let (stored_status, stored_result): (String, String) = db
                .conn
                .lock()
                .unwrap()
                .query_row(
                    "SELECT status, result_code FROM change_jobs WHERE job_id=?1",
                    [&job.job_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(stored_status, "failed");
            assert_eq!(stored_result, "cancelled_before_write");
            assert_eq!(
                db.get_change_job(&job.job_id).unwrap().unwrap().status,
                ChangeJobStatus::Cancelled
            );
        }

        {
            let (_home, _guard, db, state, _current, target) = setup_switch_state();
            let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 200).unwrap();
            let writer_calls = AtomicUsize::new(0);
            let cancel_code = Mutex::new(None);

            let outcome = ChangePlanService::apply_codex_switch_at_with_writer_observer_and_fault(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                201,
                |_| {
                    writer_calls.fetch_add(1, Ordering::SeqCst);
                    switch_test_target(&state, &target.id)
                },
                |hint| {
                    let persisted = db.get_change_job(&hint.job_id).unwrap().unwrap();
                    let write_started = persisted.steps.iter().any(|step| {
                        step.kind == ChangeStepKind::ManagedWrite
                            && step.status == ChangeStepStatus::Running
                    });
                    if write_started && cancel_code.lock().unwrap().is_none() {
                        let cancelled =
                            ChangePlanService::cancel_job(&state, &persisted.job_id).unwrap();
                        *cancel_code.lock().unwrap() = Some(cancelled.code);
                    }
                },
                None,
            )
            .unwrap();

            assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
            assert_eq!(
                *cancel_code.lock().unwrap(),
                Some(ChangeCancelCode::CommitPointPassed)
            );
            assert_eq!(outcome.job.unwrap().status, ChangeJobStatus::Succeeded);
        }
    }

    #[test]
    #[serial]
    fn executor_fault_points_recover_by_readback_without_replaying_writer() {
        {
            let (_home, _guard, _db, state, _current, target) = setup_switch_state();
            let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
            let writer_calls = AtomicUsize::new(0);
            let result = ChangePlanService::apply_codex_switch_at_with_writer_observer_and_fault(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                101,
                |_| {
                    writer_calls.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, ()>(WriterReceipt {
                        live_config_changed: false,
                    })
                },
                |_| {},
                Some(ChangeFaultPoint::BeforeManagedWrite),
            );
            assert_eq!(result, Err(ChangePlanErrorCode::Internal));
            assert_eq!(writer_calls.load(Ordering::SeqCst), 0);

            let recovered = ChangePlanService::get_job(
                &state,
                &state
                    .db
                    .get_change_job_by_plan_id(&plan.plan_id)
                    .unwrap()
                    .unwrap()
                    .job_id,
            )
            .unwrap();
            assert_eq!(recovered.status, ChangeJobStatus::Failed);
            assert_eq!(
                recovered.result_code,
                ChangeResultCode::InterruptedBeforeWrite
            );
            assert_eq!(recovered.recovery_state, RecoveryState::Succeeded);
            assert_eq!(writer_calls.load(Ordering::SeqCst), 0);
            assert!(recovered.steps.iter().any(|step| {
                step.kind == ChangeStepKind::ManagedWrite
                    && step.status == ChangeStepStatus::Skipped
            }));
        }

        {
            let (_home, _guard, db, state, _current, target) = setup_switch_state();
            let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 200).unwrap();
            let writer_calls = AtomicUsize::new(0);
            let result = ChangePlanService::apply_codex_switch_at_with_writer_observer_and_fault(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                201,
                |_| {
                    writer_calls.fetch_add(1, Ordering::SeqCst);
                    switch_test_target(&state, &target.id)
                },
                |_| {},
                Some(ChangeFaultPoint::AfterManagedWriteBeforeRecord),
            );
            assert_eq!(result, Err(ChangePlanErrorCode::Internal));
            assert_eq!(writer_calls.load(Ordering::SeqCst), 1);

            let job_id = db
                .get_change_job_by_plan_id(&plan.plan_id)
                .unwrap()
                .unwrap()
                .job_id;
            let recovery_hints = Mutex::new(Vec::new());
            let recovered = ChangePlanService::get_job_with_observer(&state, &job_id, |hint| {
                let persisted = db
                    .get_change_job(&hint.job_id)
                    .unwrap()
                    .expect("recovery hint must reference a committed snapshot");
                assert_eq!(persisted.event_seq, hint.event_seq);
                recovery_hints.lock().unwrap().push(hint.event_seq);
            })
            .unwrap();
            assert_eq!(
                recovery_hints.lock().unwrap().as_slice(),
                &[recovered.event_seq]
            );
            assert_eq!(recovered.status, ChangeJobStatus::Warning);
            assert_eq!(
                recovered.result_code,
                ChangeResultCode::RecoveredTargetReached
            );
            assert_eq!(recovered.recovery_state, RecoveryState::NotNeeded);
            assert_eq!(
                recovered.adapter_error_code,
                Some(ChangeAdapterErrorCode::UnknownOutcome)
            );
            assert_eq!(
                recovered.restart_requirement,
                RestartRequirement::Recommended
            );
            assert!(recovered.steps.iter().any(|step| {
                step.kind == ChangeStepKind::ManagedWrite
                    && step.status == ChangeStepStatus::Succeeded
                    && step.code == "target_reached_after_unknown_outcome"
            }));
            assert!(recovered.partial_result.as_ref().is_some_and(|partial| {
                partial.unverified_steps.is_empty() && partial.remaining_effects.is_empty()
            }));
            assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
            let reread = ChangePlanService::get_job(&state, &job_id).unwrap();
            assert_eq!(reread.event_seq, recovered.event_seq);
            assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn partial_projection_distinguishes_compensated_and_unverified_effects() {
        let mut restored = ChangeJobSnapshot::planned(
            "restored-job".into(),
            "restored-plan".into(),
            "target".into(),
            100,
            ChangeOperation::CodexProviderSwitch,
        );
        restored.status = ChangeJobStatus::Failed;
        restored.result_code = ChangeResultCode::WriterFailedBaselineRestored;
        restored.recovery_state = RecoveryState::Succeeded;
        set_step(
            &mut restored,
            ChangeStepKind::ManagedWrite,
            ChangeStepStatus::Compensated,
            "writer_owned_rollback_confirmed",
        );
        set_step(
            &mut restored,
            ChangeStepKind::Readback,
            ChangeStepStatus::Succeeded,
            "baseline_restored",
        );
        for resource in &mut restored.resources {
            resource.status = ChangeResourceStatus::Mismatched;
        }
        normalize_job_projection(&mut restored);
        let partial = restored.partial_result.expect("restored partial truth");
        assert_eq!(
            partial.compensated_steps,
            vec![ChangeStepKind::ManagedWrite]
        );
        assert!(partial.unverified_steps.is_empty());
        assert!(partial.remaining_effects.is_empty());
        assert!(partial.manual_actions.is_empty());

        let mut unknown = ChangeJobSnapshot::planned(
            "unknown-job".into(),
            "unknown-plan".into(),
            "target".into(),
            100,
            ChangeOperation::CodexProviderSwitch,
        );
        unknown.status = ChangeJobStatus::Failed;
        unknown.result_code = ChangeResultCode::ReadbackUnavailable;
        unknown.recovery_state = RecoveryState::RecoveryRequired;
        set_step(
            &mut unknown,
            ChangeStepKind::ManagedWrite,
            ChangeStepStatus::Running,
            "managed_write_started",
        );
        set_step(
            &mut unknown,
            ChangeStepKind::Readback,
            ChangeStepStatus::Failed,
            "readback_unavailable",
        );
        unknown.resources[0].status = ChangeResourceStatus::Unavailable;
        normalize_job_projection(&mut unknown);
        let partial = unknown.partial_result.expect("unknown partial truth");
        assert_eq!(partial.unverified_steps, vec![ChangeStepKind::ManagedWrite]);
        assert_eq!(
            partial.manual_actions,
            vec![
                ChangeManualActionCode::RetryReadback,
                ChangeManualActionCode::ReviewConfiguration,
            ]
        );
    }

    mod header_undo;

    #[test]
    #[serial]
    fn truth515_header_approval_cannot_revive_after_external_edit() {
        let (_home, _guard, _db, state, _current, _target) = setup_switch_state();
        std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
        let mut intended = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-upsert");
        intended.category = Some("custom".to_owned());
        let context = || {
            HeaderContext::new("isolated-v1".into(), None)
                .with_verifier(|_| Ok("isolated-v1".into()))
        };
        let draft = |secret: &str| {
            json!({
                "target":"codex","providerId":QUICK_SETUP_CODEX_PROVIDER_ID,"expectedVersion":0,
                "rules":[
                    {"id":"team","name":"X-Team-Id","source":{"kind":"literal","value":"team-a"}},
                    {"id":"gateway","name":"X-Gateway-Auth","source":{"kind":"literal","value":secret},"userMarkedSensitive":false}
                ]
            })
        };
        let canary = "synthetic-header-fixture";
        let plan = ChangePlanService::plan_codex_upsert_with_headers(
            &state,
            intended.clone(),
            serde_json::from_value(draft(canary)).unwrap(),
            context(),
        )
        .unwrap();
        let preview = plan.request_header_preview.as_ref().unwrap();
        assert_eq!(preview.plaintext.len(), 1);
        assert_eq!(preview.plaintext[0].id, "gateway");
        assert!(!serde_json::to_string(&plan).unwrap().contains(canary));
        let op = uuid::Uuid::new_v4().to_string();
        let apply = |secret: &str, confirmed: bool| {
            let approval=serde_json::from_value(json!({"operationId":op,"previewId":preview.preview_id,
                "draft":draft(secret),"plaintextConfirmedIds":if confirmed{vec!["gateway"]}else{vec![]},
                "externalRedirectRiskConfirmed":confirmed})).unwrap();
            ChangePlanService::with_header_approval(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                approval,
                context(),
                || panic!("a retired header approval reached the writer"),
            )
        };
        let path = crate::codex_config::get_codex_config_path();
        let before = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{before}\n# external edit\n")).unwrap();
        assert_eq!(apply(canary, true).unwrap_err().code, HeaderCode::Stale);
        std::fs::write(&path, &before).unwrap();
        assert!(apply(canary, true).is_err());
        assert!(Review::clone_draft(&plan.plan_id).unwrap().is_none());
    }

    #[test]
    #[serial]
    fn headers_502_change_plan_admits_only_approved_rows_and_rejects_changed_values() {
        use crate::services::provider::headers;
        let (home, _guard, db, state, _current, _target) = setup_switch_state();
        std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
        let mut intended = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-upsert");
        intended.category = Some("custom".to_owned());
        let context = || {
            HeaderContext::new("isolated-v1".into(), None)
                .with_verifier(|_| Ok("isolated-v1".into()))
        };
        let draft = |secret: &str| {
            json!({
                "target":"codex","providerId":QUICK_SETUP_CODEX_PROVIDER_ID,"expectedVersion":0,
                "rules":[
                    {"id":"team","name":"X-Team-Id","source":{"kind":"literal","value":"team-a"}},
                    {"id":"gateway","name":"X-Gateway-Auth","source":{"kind":"literal","value":secret},"userMarkedSensitive":false}
                ]
            })
        };
        let canary = "synthetic-header-fixture";
        let plan = ChangePlanService::plan_codex_upsert_with_headers(
            &state,
            intended.clone(),
            serde_json::from_value(draft(canary)).unwrap(),
            context(),
        )
        .unwrap();
        let preview = plan.request_header_preview.as_ref().unwrap();
        assert_eq!(preview.plaintext.len(), 1);
        assert_eq!(preview.plaintext[0].id, "gateway");
        assert!(!serde_json::to_string(&plan).unwrap().contains(canary));
        let file = crate::config::get_app_config_dir()
            .join("credentials-headers")
            .join("headers.sqlite3");
        assert!(file.starts_with(home.path()));
        assert!(!file.exists());
        let op = uuid::Uuid::new_v4().to_string();
        let apply = |secret: &str, confirmed: bool| {
            let approval=serde_json::from_value(json!({"operationId":op,"previewId":preview.preview_id,
                "draft":draft(secret),"plaintextConfirmedIds":if confirmed{vec!["gateway"]}else{vec![]},
                "externalRedirectRiskConfirmed":confirmed})).unwrap();
            ChangePlanService::with_header_approval(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                approval,
                context(),
                || {
                    ChangePlanService::apply_with_writers(
                        &state,
                        &plan.plan_id,
                        &plan.plan_digest,
                        |_| Err::<WriterReceipt, ()>(()),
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
                        |_| Err::<WriterReceipt, ()>(()),
                        |_| {},
                    )
                },
            )
        };
        assert_eq!(
            apply(canary, false).unwrap_err().code,
            HeaderCode::PlaintextConfirmationRequired
        );
        assert_eq!(apply("changed", true).unwrap_err().code, HeaderCode::Stale);
        assert!(!file.exists());
        let outcome = apply(canary, true).unwrap();
        assert_eq!(
            outcome.job.as_ref().map(|j| j.status),
            Some(ChangeJobStatus::Succeeded),
            "{outcome:?}"
        );
        let provider = db
            .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
            .unwrap()
            .unwrap();
        assert!(!serde_json::to_string(&provider).unwrap().contains(canary));
        assert!(!std::fs::read(&file)
            .unwrap()
            .windows(canary.len())
            .any(|w| w == canary.as_bytes()));
        let live = std::fs::read_to_string(crate::codex_config::get_codex_config_path()).unwrap();
        assert!(live.contains(canary) && live.contains("team-a"));
        let summary = headers::summary(&state, &context(), QUICK_SETUP_CODEX_PROVIDER_ID).unwrap();
        let summary = serde_json::to_value(summary).unwrap();
        assert_eq!(summary["version"], 1);
        assert_eq!(summary["rules"][1]["source"]["kind"], "credential");
        assert!(!summary.to_string().contains(canary));
        assert_eq!(
            apply(canary, true).unwrap().kind,
            ChangeApplyOutcomeKind::IdempotentReplay
        );
        assert_eq!(
            apply("different", true).unwrap_err().code,
            HeaderCode::Stale
        );
        let omitted = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            |_| {},
        )
        .unwrap();
        assert_eq!(omitted.kind, ChangeApplyOutcomeKind::Rejected);
        let bad =
            HeaderContext::new("restored".into(), None).with_verifier(|_| Ok("restored".into()));
        assert!(headers::summary(&state, &bad, QUICK_SETUP_CODEX_PROVIDER_ID).is_err());
        assert!(headers::guard_direct(&provider).is_err());
    }

    #[test]
    #[serial]
    fn upsert_plan_is_side_effect_free_and_apply_writes_once() {
        let (home, _guard, db, state, current, _target) = setup_switch_state();
        let mut intended = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-upsert");
        intended.category = Some("custom".to_string());
        let before_live = read_live_settings(AppType::Codex).unwrap();
        let plan = ChangePlanService::plan_codex_upsert(&state, intended.clone()).unwrap();
        assert_eq!(
            plan.operation,
            ChangeOperation::CodexProviderUpsertAndSwitch
        );
        assert_eq!(plan.adapter.adapter_id, "codex_provider_upsert_and_switch");
        assert_eq!(plan.target_provider_code, "quick_setup_create");
        assert_eq!(
            db.get_current_provider(AppType::Codex.as_str()).unwrap(),
            Some(current.id.clone())
        );
        assert_eq!(read_live_settings(AppType::Codex).unwrap(), before_live);
        assert!(db
            .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
            .unwrap()
            .is_none());

        let persisted: String = {
            let conn = db.conn.lock().unwrap();
            conn.query_row(
                "SELECT group_concat(quote(plan_id || operation || target_provider_id || target_provider_name || plan_digest || baseline_digest || secret_capability)) FROM change_plans WHERE plan_id=?1",
                rusqlite::params![plan.plan_id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert!(!persisted.contains("sentinel"));
        assert!(!persisted.contains(home.path().to_string_lossy().as_ref()));

        let writer_calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |provider| {
                writer_calls.fetch_add(1, Ordering::SeqCst);
                ProviderService::apply_quick_setup_with_lock_held(&state, AppType::Codex, provider)
                    .map(|result| WriterReceipt {
                        live_config_changed: result.live_config_changed,
                    })
            },
            |_| Err::<WriterReceipt, ()>(()),
            |_| {},
        )
        .unwrap();
        assert_eq!(
            outcome.kind,
            ChangeApplyOutcomeKind::Admitted,
            "{:?}",
            outcome.error_code
        );
        assert_eq!(
            outcome.job.as_ref().map(|job| job.status),
            Some(ChangeJobStatus::Succeeded)
        );
        assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            db.get_current_provider(AppType::Codex.as_str())
                .unwrap()
                .as_deref(),
            Some(QUICK_SETUP_CODEX_PROVIDER_ID)
        );

        let replay = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| {
                writer_calls.fetch_add(1, Ordering::SeqCst);
                Err(())
            },
            |_| Err::<WriterReceipt, ()>(()),
            |_| {},
        )
        .unwrap();
        assert_eq!(replay.kind, ChangeApplyOutcomeKind::IdempotentReplay);
        assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    #[serial]
    fn upsert_failed_create_without_insert_restores_unchanged_baseline() {
        let (_home, _guard, db, state, current, _target) = setup_switch_state();
        let before_live = read_live_settings(AppType::Codex).unwrap();
        let mut intended = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-upsert");
        intended.category = Some("custom".to_string());
        let plan = ChangePlanService::plan_codex_upsert(&state, intended).unwrap();
        let writer_calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| {
                writer_calls.fetch_add(1, Ordering::SeqCst);
                Err::<WriterReceipt, ()>(())
            },
            |_| Err::<WriterReceipt, ()>(()),
            |_| {},
        )
        .unwrap();
        assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Admitted);
        let job = outcome.job.expect("failed create still produces a job");
        assert_eq!(job.status, ChangeJobStatus::Failed);
        assert_eq!(
            job.result_code,
            ChangeResultCode::WriterFailedBaselineRestored
        );
        assert_eq!(job.recovery_state, RecoveryState::Succeeded);
        assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
        assert!(db
            .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, AppType::Codex.as_str())
            .unwrap()
            .is_none());
        assert_eq!(
            db.get_current_provider(AppType::Codex.as_str()).unwrap(),
            Some(current.id.clone())
        );
        assert_eq!(read_live_settings(AppType::Codex).unwrap(), before_live);
    }

    #[test]
    #[serial]
    fn upsert_retained_binding_rotation_is_stale_before_writer() {
        let (_home, _guard, db, state, _current, _target) = setup_switch_state();
        let mut reserved = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-upsert");
        reserved.category = Some("custom".to_string());
        db.save_provider(AppType::Codex.as_str(), &reserved)
            .unwrap();
        let plan = ChangePlanService::plan_codex_upsert(&state, reserved.clone()).unwrap();
        reserved.settings_config["auth"]["OPENAI_API_KEY"] = json!("fixture-rotated-native-key");
        db.save_provider(AppType::Codex.as_str(), &reserved)
            .unwrap();
        let writer_calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| {
                writer_calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, ()>(WriterReceipt {
                    live_config_changed: false,
                })
            },
            |_| Err::<WriterReceipt, ()>(()),
            |_| {},
        )
        .unwrap();
        assert_eq!(outcome.error_code, Some(ChangePlanErrorCode::Stale));
        assert_eq!(writer_calls.load(Ordering::SeqCst), 0);
        assert!(Review::clone_draft(&plan.plan_id).unwrap().is_none());
    }

    #[test]
    #[serial]
    fn codex515_evicted_review_discards_its_private_draft() {
        let (_home, _guard, _db, state, _, target) = setup_switch_state();
        let mut intended = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-upsert");
        intended.category = Some("custom".to_string());
        let plan = ChangePlanService::plan_codex_upsert(&state, intended).unwrap();
        assert!(Review::clone_draft(&plan.plan_id).unwrap().is_some());
        for _ in 0..32 {
            ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
        }
        assert!(Review::clone_draft(&plan.plan_id).unwrap().is_none());
    }

    #[test]
    #[serial]
    fn upsert_plan_for_existing_reserved_row_is_update_and_side_effect_free() {
        let (_home, _guard, db, state, current, _target) = setup_switch_state();
        let mut intended = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-upsert");
        intended.category = Some("custom".to_string());
        db.save_provider(AppType::Codex.as_str(), &intended)
            .unwrap();
        let before_live = read_live_settings(AppType::Codex).unwrap();
        let mut updated = intended.clone();
        updated.name = "Gateway Updated".to_string();
        let plan = ChangePlanService::plan_codex_upsert(&state, updated).unwrap();
        assert_eq!(plan.target_provider_code, "quick_setup_update");
        assert_eq!(
            db.get_current_provider(AppType::Codex.as_str()).unwrap(),
            Some(current.id.clone())
        );
        assert_eq!(read_live_settings(AppType::Codex).unwrap(), before_live);
    }

    #[test]
    #[serial]
    fn upsert_apply_without_process_draft_is_stale() {
        let (_home, _guard, _db, state, _current, _target) = setup_switch_state();
        let mut intended = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-upsert");
        intended.category = Some("custom".to_string());
        let plan = ChangePlanService::plan_codex_upsert(&state, intended).unwrap();
        super::super::codex_review::forget(&plan.plan_id);
        let outcome = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            |_| {},
        )
        .unwrap();
        assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Rejected);
        assert_eq!(outcome.error_code, Some(ChangePlanErrorCode::Stale));
    }

    fn workbuddy_save_request(
        expected_revision: Option<String>,
        overwrite_token: Option<String>,
    ) -> SaveWorkBuddyModelsRequest {
        SaveWorkBuddyModelsRequest {
            base_url: "https://api.example.test/v1".to_string(),
            api_key: "TEST-SECRET-WORKBUDDY-KEY".to_string(),
            allow_no_api_key: false,
            selected_model_ids: vec!["model-a".to_string()],
            manual_model_ids: Vec::new(),
            removed_model_ids: Vec::new(),
            clear_existing_api_keys: false,
            expected_revision,
            overwrite_token,
        }
    }

    fn write_workbuddy_models(home: &std::path::Path, body: &str) {
        let directory = home.join(".workbuddy");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("models.json"), body).unwrap();
    }

    fn workbuddy_plan_blob(db: &Database, plan_id: &str) -> String {
        let conn = db.conn.lock().unwrap();
        conn.query_row(
            "SELECT group_concat(quote(plan_id || operation || target_provider_id || target_provider_name || plan_digest || baseline_digest || coalesce(db_baseline_provider_id,'') || coalesce(device_baseline_provider_id,'') || target_definition_digest || live_baseline_digest || target_projection_digest || contract_digest || secret_capability)) FROM change_plans WHERE plan_id=?1",
            rusqlite::params![plan_id],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    #[serial]
    fn workbuddy_plan_is_side_effect_free_and_secret_free() {
        let (home, _guard, db, state, _current, _target) = setup_switch_state();
        write_workbuddy_models(
            home.path(),
            r#"{"models":[{"id":"model-a","url":"https://old.example.test/v1"}]}"#,
        );
        let before = std::fs::read(home.path().join(".workbuddy/models.json")).unwrap();
        let request = workbuddy_save_request(None, Some("leaked-overwrite-token".to_string()));
        let plan = ChangePlanService::plan_workbuddy_save(&state, request).unwrap();
        assert_eq!(plan.operation, ChangeOperation::WorkbuddyModelsSave);
        assert_eq!(plan.adapter.adapter_id, "workbuddy_models_save");
        assert_eq!(
            plan.adapter.read_set,
            vec![
                ChangeResourceKind::WorkBuddyModelsConfig,
                ChangeResourceKind::WorkBuddyBackup,
            ]
        );
        assert_eq!(plan.adapter.write_set, plan.adapter.read_set);
        assert_eq!(plan.restart_expectation, RestartRequirement::NotRequired);
        assert_eq!(plan.current_provider_code, "object_root");
        assert_eq!(plan.target_provider_code, "object_root");
        assert!(plan
            .risks
            .iter()
            .any(|risk| risk.code == "local_configuration_write"));
        assert!(plan
            .risks
            .iter()
            .any(|risk| risk.code == "existing_model_ids_will_be_updated"));
        assert_eq!(
            std::fs::read(home.path().join(".workbuddy/models.json")).unwrap(),
            before
        );
        let public = serde_json::to_string(&plan).unwrap();
        let persisted = workbuddy_plan_blob(db.as_ref(), &plan.plan_id);
        for secret in [
            "TEST-SECRET-WORKBUDDY-KEY",
            "leaked-overwrite-token",
            "overwrite_token",
            "apiKey",
            "api_key",
        ] {
            assert!(!public.contains(secret), "{secret} leaked in public plan");
            assert!(!persisted.contains(secret), "{secret} leaked in sqlite");
        }
    }

    #[test]
    #[serial]
    fn truth515_workbuddy_replacement_between_write_and_readback_cannot_report_applied() {
        for removed in [false, true] {
            let (home, _guard, db, state, _, _) = setup_switch_state();
            let plan =
                ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None))
                    .unwrap();
            let external = r#"{"models":[{"id":"external"}]}"#;
            let changed = std::cell::Cell::new(false);
            let outcome = ChangePlanService::apply_with_writers(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                |_| Err::<WriterReceipt, ()>(()),
                |_| Err::<WriterReceipt, ()>(()),
                write_workbuddy_save_locked,
                |hint| {
                    let current = db.get_change_job(&hint.job_id).unwrap().unwrap();
                    if current.events.last().unwrap().phase == ChangeStepKind::Readback
                        && !changed.replace(true)
                    {
                        if removed {
                            std::fs::remove_file(home.path().join(".workbuddy/models.json"))
                                .unwrap();
                        } else {
                            write_workbuddy_models(home.path(), external);
                        }
                    }
                },
            )
            .unwrap();
            assert!(changed.get());
            let job = outcome.job.unwrap();
            assert_eq!(job.status, ChangeJobStatus::Failed);
            assert_eq!(job.recovery_state, RecoveryState::RecoveryRequired);
            let later = ChangePlanService::get_job(&state, &job.job_id).unwrap();
            assert_eq!(later.status, ChangeJobStatus::Failed);
            assert_eq!(later.recovery_state, RecoveryState::RecoveryRequired);
            assert_eq!(later.events, job.events);
            let path = home.path().join(".workbuddy/models.json");
            if removed {
                assert!(!path.exists());
            } else {
                assert_eq!(std::fs::read_to_string(path).unwrap(), external);
            }
        }
    }

    #[test]
    #[serial]
    fn truth515_workbuddy_never_claims_external_writes_after_interruption() {
        for fault in [
            ChangeFaultPoint::BeforeManagedWrite,
            ChangeFaultPoint::AfterManagedWriteBeforeRecord,
        ] {
            let (home, _guard, db, state, _, _) = setup_switch_state();
            let plan =
                ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None))
                    .unwrap();
            let calls = std::cell::Cell::new(0);
            let result = ChangePlanService::apply_workbuddy_inner(
                &state,
                CodexApplyIdentity {
                    plan_id: &plan.plan_id,
                    plan_digest: &plan.plan_digest,
                    now: chrono::Utc::now().timestamp(),
                },
                |request| {
                    calls.set(calls.get() + 1);
                    write_workbuddy_save_locked(request)
                },
                |_| {},
                Some(fault),
            );
            assert!(result.is_err());
            let started = fault == ChangeFaultPoint::AfterManagedWriteBeforeRecord;
            assert_eq!(calls.get(), if started { 1 } else { 0 });
            let external = r#"{"models":[{"id":"external"}]}"#;
            write_workbuddy_models(home.path(), external);
            let id = db
                .get_change_job_by_plan_id(&plan.plan_id)
                .unwrap()
                .unwrap()
                .job_id;
            let job = ChangePlanService::get_job(&state, &id).unwrap();
            assert_eq!(job.status, ChangeJobStatus::Failed);
            if started {
                assert_eq!(job.recovery_state, RecoveryState::RecoveryRequired);
            } else {
                assert_eq!(job.result_code, ChangeResultCode::InterruptedBeforeWrite);
            }
            assert_eq!(
                std::fs::read_to_string(home.path().join(".workbuddy/models.json")).unwrap(),
                external
            );
        }
    }

    #[test]
    #[serial]
    fn workbuddy_apply_writes_once_and_replays_without_writer() {
        let (home, _guard, _db, state, _current, _target) = setup_switch_state();
        let request = workbuddy_save_request(None, None);
        let plan = ChangePlanService::plan_workbuddy_save(&state, request).unwrap();
        let writer_calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            |request| {
                writer_calls.fetch_add(1, Ordering::SeqCst);
                write_workbuddy_save_locked(request)
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(
            outcome.kind,
            ChangeApplyOutcomeKind::Admitted,
            "{:?}",
            outcome.error_code
        );
        assert_eq!(
            outcome.job.as_ref().map(|job| job.status),
            Some(ChangeJobStatus::Succeeded)
        );
        assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
        assert!(home.path().join(".workbuddy/models.json").exists());
        let replay = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            |_| {
                writer_calls.fetch_add(1, Ordering::SeqCst);
                Err(())
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(replay.kind, ChangeApplyOutcomeKind::IdempotentReplay);
        assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
        let snapshot = outcome
            .job
            .unwrap()
            .snapshot_id
            .expect("WorkBuddy save published a snapshot");
        assert_eq!(
            replay.job.unwrap().snapshot_id.as_deref(),
            Some(snapshot.as_str())
        );
        let undo = crate::services::change_snapshot::undo(
            &snapshot,
            false,
            None,
            &crate::services::provider::snapshot::ProviderDomain(&state),
        )
        .unwrap();
        assert_eq!(undo.status, "undone");
        assert!(!home.path().join(".workbuddy/models.json").exists());
    }

    #[test]
    #[serial]
    fn workbuddy_apply_without_process_draft_is_stale() {
        let (_home, _guard, _db, state, _current, _target) = setup_switch_state();
        let plan =
            ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None))
                .unwrap();
        workbuddy_drafts().lock().unwrap().clear();
        let writer_calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            |_| {
                writer_calls.fetch_add(1, Ordering::SeqCst);
                Err(())
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Rejected);
        assert_eq!(outcome.error_code, Some(ChangePlanErrorCode::Stale));
        assert_eq!(writer_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    #[serial]
    fn workbuddy_overwrite_stays_adapter_internal_and_writes_once() {
        let (home, _guard, db, state, _current, _target) = setup_switch_state();
        write_workbuddy_models(
            home.path(),
            r#"{"models":[{"id":"model-a","url":"https://old.example.test/v1"}]}"#,
        );
        let request = workbuddy_save_request(None, Some("renderer-token".to_string()));
        let plan = ChangePlanService::plan_workbuddy_save(&state, request).unwrap();
        let public = serde_json::to_string(&plan).unwrap();
        let persisted = workbuddy_plan_blob(db.as_ref(), &plan.plan_id);
        assert!(!public.contains("renderer-token"));
        assert!(!persisted.contains("renderer-token"));
        let writer_calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            |request| {
                writer_calls.fetch_add(1, Ordering::SeqCst);
                write_workbuddy_save_locked(request)
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Admitted);
        assert_eq!(
            outcome.job.as_ref().map(|job| job.status),
            Some(ChangeJobStatus::Succeeded)
        );
        assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
        let saved = std::fs::read_to_string(home.path().join(".workbuddy/models.json")).unwrap();
        assert!(saved.contains("https://api.example.test/v1"));
        assert!(home.path().join(".workbuddy/models.json.backup").exists());
    }

    #[test]
    #[serial]
    fn workbuddy_confirmation_is_unique_and_no_change_cannot_be_confirmed() {
        let (home, _guard, _db, state, _current, _target) = setup_switch_state();
        let issue =
            || ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None));
        let first = issue().unwrap();
        let second = issue().unwrap();
        assert_ne!(first.plan_digest, second.plan_digest);
        write_workbuddy_models(
            home.path(),
            r#"{"models":[{"id":"model-a","url":"https://api.example.test/v1","apiKey":"TEST-SECRET-WORKBUDDY-KEY"}]}"#,
        );
        assert_eq!(
            issue().unwrap_err(),
            ChangePlanErrorCode::TargetAlreadyCurrent
        );
    }

    #[test]
    #[serial]
    fn workbuddy_repreview_preserves_external_changes_and_retires_old_confirmation() {
        let (home, _guard, db, state, _current, _target) = setup_switch_state();
        let original = r#"{"models":[{"id":"model-a","url":"https://before.example"}]}"#;
        let external = r#"{"models":[{"id":"model-a","url":"https://before.example","custom":true},{"id":"user-edit"}],"note":"EXT-SECRET"}"#;
        write_workbuddy_models(home.path(), original);
        let request = || workbuddy_save_request(None, None);
        let first = ChangePlanService::plan_workbuddy_save(&state, request()).unwrap();
        write_workbuddy_models(home.path(), external);
        let regenerate = || {
            ChangePlanService::repreview_workbuddy_save(
                &state,
                request(),
                &first.plan_id,
                &first.plan_digest,
            )
        };
        let next = regenerate().unwrap();
        assert_ne!(first.plan_id, next.plan_id);
        assert_ne!(first.plan_digest, next.plan_digest);
        assert_eq!(regenerate().unwrap_err(), ChangePlanErrorCode::Stale);
        let path = home.path().join(".workbuddy/models.json");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), external);
        for secret in ["EXT-SECRET", "TEST-SECRET-WORKBUDDY-KEY"] {
            assert!(!workbuddy_plan_blob(&db, &next.plan_id).contains(secret));
            assert!(!serde_json::to_string(&next).unwrap().contains(secret));
        }
        let apply = |plan: &ChangePlan| {
            ChangePlanService::apply_with_writers(
                &state,
                &plan.plan_id,
                &plan.plan_digest,
                |_| Err::<WriterReceipt, ()>(()),
                |_| Err::<WriterReceipt, ()>(()),
                write_workbuddy_save_locked,
                |_| {},
            )
            .unwrap()
        };
        // Reverting the bytes does not revive superseded approval.
        write_workbuddy_models(home.path(), original);
        assert_eq!(apply(&first).error_code, Some(ChangePlanErrorCode::Stale));
        write_workbuddy_models(home.path(), external);
        assert_eq!(apply(&next).job.unwrap().status, ChangeJobStatus::Succeeded);
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["models"][0]["url"], "https://api.example.test/v1");
        assert_eq!(saved["models"][0]["custom"], true);
        assert_eq!(saved["models"][1]["id"], "user-edit");
        assert_eq!(saved["note"], "EXT-SECRET");
        assert_eq!(apply(&next).kind, ChangeApplyOutcomeKind::IdempotentReplay);
    }

    #[test]
    #[serial]
    fn workbuddy_repreview_rejects_conflicts_draft_substitution_expiry_and_second_drift() {
        let (home, _guard, _db, state, _current, _target) = setup_switch_state();
        let base = r#"{"models":[{"id":"model-a","url":"https://before.example"}]}"#;
        let edited = r#"{"models":[{"id":"model-a","url":"https://external.example"}]}"#;
        let request = || workbuddy_save_request(None, None);
        let issue = || ChangePlanService::plan_workbuddy_save(&state, request()).unwrap();
        let reissue = |plan: &ChangePlan, input| {
            ChangePlanService::repreview_workbuddy_save(
                &state,
                input,
                &plan.plan_id,
                &plan.plan_digest,
            )
        };
        write_workbuddy_models(home.path(), base);
        let expired = ChangePlanService::plan_workbuddy_save_at(
            &state,
            request(),
            chrono::Utc::now().timestamp() - CHANGE_PLAN_TTL_SECONDS,
        )
        .unwrap();
        assert_eq!(
            reissue(&expired, request()).unwrap_err(),
            ChangePlanErrorCode::Expired
        );
        let mut changed = request();
        changed.api_key = "DIFFERENT-SECRET".into();
        assert_eq!(
            reissue(&issue(), changed).unwrap_err(),
            ChangePlanErrorCode::Stale
        );
        let conflict = issue();
        let harmless = issue();
        write_workbuddy_models(home.path(), edited);
        assert_eq!(
            reissue(&conflict, request()).unwrap_err(),
            ChangePlanErrorCode::Stale
        );
        write_workbuddy_models(home.path(), &format!(" {base}"));
        let merged = reissue(&harmless, request()).unwrap();
        write_workbuddy_models(home.path(), &format!("  {base}"));
        let result = ChangePlanService::apply_with_writers(
            &state,
            &merged.plan_id,
            &merged.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            |_| -> Result<WriterReceipt, ()> { panic!("second drift must not reach writer") },
            |_| {},
        )
        .unwrap();
        assert_eq!(result.error_code, Some(ChangePlanErrorCode::Stale));
        assert!(!home.path().join(".workbuddy/models.json.backup").exists());
    }

    #[test]
    #[serial]
    fn workbuddy_revision_drift_rejects_stale_without_writer() {
        let (home, _guard, _db, state, _current, _target) = setup_switch_state();
        write_workbuddy_models(home.path(), r#"{"models":[{"id":"keep-me"}]}"#);
        let plan =
            ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None))
                .unwrap();
        write_workbuddy_models(
            home.path(),
            r#"{"models":[{"id":"keep-me"},{"id":"external-edit"}]}"#,
        );
        let writer_calls = AtomicUsize::new(0);
        let outcome = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            |_| {
                writer_calls.fetch_add(1, Ordering::SeqCst);
                Err(())
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Rejected);
        assert_eq!(outcome.error_code, Some(ChangePlanErrorCode::Stale));
        assert_eq!(writer_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    #[serial]
    fn workbuddy_read_failure_does_not_restore_an_unrelated_backup() {
        let (home, _guard, _db, _state, _current, _target) = setup_switch_state();
        let external = b"user's unfinished JSON edit";
        write_workbuddy_models(home.path(), std::str::from_utf8(external).unwrap());
        let backup = home.path().join(".workbuddy/models.json.backup");
        std::fs::write(&backup, br#"{"models":[{"id":"old"}]}"#).unwrap();
        let backup_before = std::fs::read(&backup).unwrap();

        assert!(write_workbuddy_save_locked(workbuddy_save_request(None, None)).is_err());
        assert_eq!(
            std::fs::read(home.path().join(".workbuddy/models.json")).unwrap(),
            external
        );
        assert_eq!(std::fs::read(&backup).unwrap(), backup_before);
    }

    #[test]
    #[serial]
    fn workbuddy_invalid_request_does_not_roll_back_a_previous_success() {
        let (home, _guard, _db, _state, _current, _target) = setup_switch_state();
        let current = br#"{"models":[{"id":"current"}]}"#;
        write_workbuddy_models(home.path(), std::str::from_utf8(current).unwrap());
        let backup = home.path().join(".workbuddy/models.json.backup");
        std::fs::write(&backup, br#"{"models":[{"id":"older"}]}"#).unwrap();
        let backup_before = std::fs::read(&backup).unwrap();
        let mut request = workbuddy_save_request(None, None);
        request.api_key.clear();

        assert!(write_workbuddy_save_locked(request).is_err());
        assert_eq!(
            std::fs::read(home.path().join(".workbuddy/models.json")).unwrap(),
            current
        );
        assert_eq!(std::fs::read(&backup).unwrap(), backup_before);
    }

    #[test]
    #[serial]
    fn workbuddy_writer_failure_restores_backup_and_marks_compensated() {
        if !crate::services::workbuddy::arm_next_workbuddy_primary_write_fault() {
            return;
        }
        let (home, _guard, _db, state, _current, _target) = setup_switch_state();
        write_workbuddy_models(
            home.path(),
            r#"{"models":[{"id":"model-a","url":"https://old.example.test/v1"}]}"#,
        );
        let original = std::fs::read(home.path().join(".workbuddy/models.json")).unwrap();
        let plan =
            ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None))
                .unwrap();
        let outcome = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            write_workbuddy_save_locked,
            |_| {},
        )
        .unwrap();
        assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Admitted);
        let job = outcome.job.expect("failed write still produces a job");
        assert_eq!(job.status, ChangeJobStatus::Failed);
        assert_eq!(
            job.result_code,
            ChangeResultCode::WriterFailedBaselineRestored
        );
        assert_eq!(job.recovery_state, RecoveryState::Succeeded);
        assert_eq!(
            job.steps
                .iter()
                .find(|step| step.kind == ChangeStepKind::ManagedWrite)
                .map(|step| step.status),
            Some(ChangeStepStatus::Compensated)
        );
        assert_eq!(
            std::fs::read(home.path().join(".workbuddy/models.json")).unwrap(),
            original
        );
    }

    #[test]
    #[serial]
    fn partial_workbuddy_managed_write_failure_preserves_staged_recovery_snapshot() {
        let (home, _guard, _db, state, _current, _target) = setup_switch_state();
        write_workbuddy_models(
            home.path(),
            r#"{"models":[{"id":"model-a","url":"https://old.example.test/v1"}]}"#,
        );
        let models_path = home.path().join(".workbuddy/models.json");
        let original = std::fs::read(&models_path).unwrap();
        let prior_ids: std::collections::HashSet<String> =
            crate::services::change_snapshot::list(None)
                .unwrap()
                .into_iter()
                .map(|entry| entry.snapshot_id)
                .collect();
        let plan =
            ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None))
                .unwrap();

        let partial_path = models_path.clone();
        let outcome = ChangePlanService::apply_with_writers(
            &state,
            &plan.plan_id,
            &plan.plan_digest,
            |_| Err::<WriterReceipt, ()>(()),
            |_| Err::<WriterReceipt, ()>(()),
            move |_| {
                std::fs::write(&partial_path, br#"{"models":[{"id":"partial-write"}]}"#).unwrap();
                Err(())
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Admitted);
        assert_eq!(
            outcome.job.as_ref().map(|job| job.status),
            Some(ChangeJobStatus::Failed)
        );
        assert_eq!(
            std::fs::read(&models_path).unwrap(),
            br#"{"models":[{"id":"partial-write"}]}"#
        );

        let recovered: Vec<_> = crate::services::change_snapshot::list(None)
            .unwrap()
            .into_iter()
            .filter(|entry| !prior_ids.contains(&entry.snapshot_id))
            .collect();
        assert_eq!(recovered.len(), 1);
        assert!(recovered[0].can_undo);
        assert!(recovered[0].summary.starts_with("恢复中断操作"));

        let owner = crate::services::provider::snapshot::ProviderDomain(&state);
        let blocked =
            crate::services::change_snapshot::undo(&recovered[0].snapshot_id, false, None, &owner)
                .unwrap();
        assert_eq!(blocked.status, "conflict");
        let undone = crate::services::change_snapshot::undo(
            &recovered[0].snapshot_id,
            true,
            Some(&blocked.conflict_paths),
            &owner,
        )
        .unwrap();
        assert_eq!(undone.status, "undone");
        assert_eq!(std::fs::read(&models_path).unwrap(), original);
    }
}

#[cfg(all(test, any(target_os = "windows", target_os = "macos")))]
#[path = "subscription_tests.rs"]
mod subscription_tests;
