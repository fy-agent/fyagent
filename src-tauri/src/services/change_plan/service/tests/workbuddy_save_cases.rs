use super::*;

use super::workbuddy_save::workbuddy_drafts;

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
                        std::fs::remove_file(home.path().join(".workbuddy/models.json")).unwrap();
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
        ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None)).unwrap();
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
        ChangePlanService::repreview_workbuddy_save(&state, input, &plan.plan_id, &plan.plan_digest)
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
        ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None)).unwrap();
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
        ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None)).unwrap();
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
    let prior_ids: std::collections::HashSet<String> = crate::services::change_snapshot::list(None)
        .unwrap()
        .into_iter()
        .map(|entry| entry.snapshot_id)
        .collect();
    let plan =
        ChangePlanService::plan_workbuddy_save(&state, workbuddy_save_request(None, None)).unwrap();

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
