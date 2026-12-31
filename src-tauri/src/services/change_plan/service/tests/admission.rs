use super::*;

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
