use super::*;

impl ChangePlanService {
    pub(super) fn apply_registered_inner<FS, FU, O>(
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

    pub(super) fn apply_registered_locked<FS, FU, O>(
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
            match Review::claim(plan_id) {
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
}
