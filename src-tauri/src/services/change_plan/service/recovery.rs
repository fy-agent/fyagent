use super::*;

impl ChangePlanService {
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
                super::super::sanitize::sanitize_display_name(&item.target_provider_name);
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

pub(super) fn set_step(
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

pub(super) fn job_hint(job: &ChangeJobSnapshot) -> ChangeJobEventHint {
    ChangeJobEventHint {
        job_id: job.job_id.clone(),
        event_seq: job.event_seq,
    }
}

pub(super) fn persist_transition<O>(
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

pub(super) fn normalize_job_projection(job: &mut ChangeJobSnapshot) {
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
