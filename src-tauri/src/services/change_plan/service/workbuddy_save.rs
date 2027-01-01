use super::*;

pub(super) fn workbuddy_drafts() -> &'static Mutex<HashMap<String, WorkBuddyDraft>> {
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

impl ChangePlanService {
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
}

impl ChangePlanService {
    pub(super) fn apply_workbuddy_inner<FW, O>(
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
}
