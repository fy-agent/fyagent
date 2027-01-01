use super::*;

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
    let inspected = inspect_codex_switch(&state, &current.id, CodexSwitchIntent::Provider).unwrap();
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
            step.kind == ChangeStepKind::ManagedWrite && step.status == ChangeStepStatus::Skipped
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
