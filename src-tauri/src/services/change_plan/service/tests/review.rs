use super::*;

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

#[test]
#[serial]
fn codex515_owned_field_drift_invalidates_an_unconsumed_approval_even_if_model_and_route_match() {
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
    super::super::super::codex_review::forget(&plan.plan_id);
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
