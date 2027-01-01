use super::*;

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

    pub(super) fn codex_switch_locked(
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

    pub(super) fn codex_upsert_locked(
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
}
