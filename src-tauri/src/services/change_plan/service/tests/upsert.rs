use super::*;

#[test]
#[serial]
fn truth515_header_approval_cannot_revive_after_external_edit() {
    let (_home, _guard, _db, state, _current, _target) = setup_switch_state();
    std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
    let mut intended = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-upsert");
    intended.category = Some("custom".to_owned());
    let context = || {
        HeaderContext::new("isolated-v1".into(), None).with_verifier(|_| Ok("isolated-v1".into()))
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
        let approval =
            serde_json::from_value(json!({"operationId":op,"previewId":preview.preview_id,
            "draft":draft(secret),"plaintextConfirmedIds":if confirmed{vec!["gateway"]}else{vec![]},
            "externalRedirectRiskConfirmed":confirmed}))
            .unwrap();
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
        HeaderContext::new("isolated-v1".into(), None).with_verifier(|_| Ok("isolated-v1".into()))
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
        let approval =
            serde_json::from_value(json!({"operationId":op,"previewId":preview.preview_id,
            "draft":draft(secret),"plaintextConfirmedIds":if confirmed{vec!["gateway"]}else{vec![]},
            "externalRedirectRiskConfirmed":confirmed}))
            .unwrap();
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
    let bad = HeaderContext::new("restored".into(), None).with_verifier(|_| Ok("restored".into()));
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
            ProviderService::apply_quick_setup_with_lock_held(&state, AppType::Codex, provider).map(
                |result| WriterReceipt {
                    live_config_changed: result.live_config_changed,
                },
            )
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
    super::super::super::codex_review::forget(&plan.plan_id);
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
