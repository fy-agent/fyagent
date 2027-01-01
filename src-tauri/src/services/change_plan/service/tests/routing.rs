use super::*;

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
    let readback = inspect_codex_switch(&state, &target.id, CodexSwitchIntent::Provider).unwrap();
    assert_eq!(
        readback.live_projection_digest,
        readback.target_projection_digest
    );
}
