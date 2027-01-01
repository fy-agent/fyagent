use super::*;

fn palette_contract() -> String {
    let id = uuid::Uuid::nil();
    palette::contract(id, id, id)
}

#[test]
#[serial]
fn palette515_reuses_a_distinct_saved_route_without_replacing_user_settings() {
    let (_home, _guard, db, state, _, _) = setup_switch_state();
    let mut saved = crate::commands::ProviderQuickSetupRequest::from_palette(
        "gpt-5",
        "sk-synthetic-palette-fixture",
    )
    .unwrap();
    saved.id = "existing-exact-match".into();
    saved.name = "Reviewed earlier".into();
    saved.settings_config["config"] = Value::String(
        saved.settings_config["config"]
            .as_str()
            .unwrap()
            .replace("fyagent_openai", "earlier"),
    );
    db.save_provider("codex", &saved).unwrap();
    let path = crate::codex_config::get_codex_config_path();
    let now = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        format!("review_model = 'keep-review'\n{now}\n[profiles.work]\nmodel='keep-model'\n"),
    )
    .unwrap();
    let text=zeroize::Zeroizing::new("OPENAI_BASE_URL=https://api.openai.com/v1\nOPENAI_MODEL=gpt-5\nOPENAI_API_KEY=sk-synthetic-palette-fixture".to_owned());
    let intent = palette::Intent::review(&state, text).unwrap();
    assert!(matches!(
        intent.display().unwrap().1,
        palette::Disposition::Reuse
    ));
    let result = palette::apply(
        &state,
        uuid::Uuid::new_v4(),
        &palette_contract(),
        || Some(intent),
        || true,
        |_, _| panic!("unexpected new source"),
        |_| {},
    )
    .unwrap();
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("keep-review"));
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("keep-model"));
    assert_eq!(result.job.unwrap().status, ChangeJobStatus::Succeeded);
    assert_eq!(db.get_current_provider("codex").unwrap(), Some(saved.id));
    assert!(db
        .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
        .unwrap()
        .is_none());
    let receipts = db.palette_receipts(&palette_contract()).unwrap();
    assert_eq!(receipts.len(), 1);
    assert!(db.palette_receipts("unrelated").unwrap().is_empty());
}

#[test]
#[serial]
fn palette515_prevents_unrelated_drift_while_admitting_the_plan() {
    let (_home, _guard, db, state, _, _) = setup_switch_state();
    let text=zeroize::Zeroizing::new("OPENAI_BASE_URL=https://api.openai.com/v1\nOPENAI_MODEL=gpt-5\nOPENAI_API_KEY=sk-synthetic-palette-fixture".to_owned());
    let intent = palette::Intent::review(&state, text).unwrap();
    let path = crate::codex_config::get_codex_config_path();
    let mut edited = std::fs::read_to_string(&path).unwrap();
    edited.push_str("\n# changed during admission\n");
    let first = std::cell::Cell::new(true);
    let _result = palette::apply(
        &state,
        uuid::Uuid::new_v4(),
        &palette_contract(),
        || Some(intent),
        || true,
        |m, k| crate::commands::ProviderQuickSetupRequest::from_palette(m, k).ok(),
        |_| {
            if first.replace(false) {
                std::fs::write(&path, &edited).unwrap();
            }
        },
    );
    assert!(db
        .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
        .unwrap()
        .is_none());
    assert!(std::fs::read_to_string(&path).unwrap() == edited);
}

#[test]
#[serial]
fn palette515_wrong_credential_during_readback_cannot_report_success() {
    let (_home, _guard, db, state, _, _) = setup_switch_state();
    let text=zeroize::Zeroizing::new("OPENAI_BASE_URL=https://api.openai.com/v1\nOPENAI_MODEL=gpt-5\nOPENAI_API_KEY=sk-synthetic-palette-fixture".to_owned());
    let intent = palette::Intent::review(&state, text).unwrap();
    let path = crate::codex_config::get_codex_config_path();
    let changed = std::cell::Cell::new(false);
    let order = uuid::Uuid::new_v4();
    let result = palette::apply(
        &state,
        order,
        &palette_contract(),
        || Some(intent),
        || true,
        |m, k| crate::commands::ProviderQuickSetupRequest::from_palette(m, k).ok(),
        |event| {
            let job = db.get_change_job(&event.job_id).unwrap().unwrap();
            if job.steps.iter().any(|s| {
                s.kind == ChangeStepKind::Readback && s.status == ChangeStepStatus::Running
            }) && !changed.replace(true)
            {
                let config = std::fs::read_to_string(&path).unwrap();
                assert!(config.contains("sk-synthetic-palette-fixture"));
                std::fs::write(
                    &path,
                    config.replace("sk-synthetic-palette-fixture", "sk-another-palette-fixture"),
                )
                .unwrap();
            }
        },
    )
    .unwrap();
    assert!(changed.get());
    let job = result.job.unwrap();
    assert_ne!(job.status, ChangeJobStatus::Succeeded);
    assert!(matches!(
        ChangePlanService::get_job(&state, &job.job_id),
        Err(ChangePlanErrorCode::JobNotFound)
    ));
    let history = db.palette_receipts(&palette_contract()).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].job_id, job.job_id);
    assert_ne!(history[0].status, ChangeJobStatus::Succeeded);
}

#[test]
#[serial]
fn palette515_detached_create_drift_and_idempotent_receipt() {
    use palette::{Disposition, Intent};
    use zeroize::Zeroizing;
    let (_home, _guard, db, state, _, _) = setup_switch_state();
    let text = || {
        Zeroizing::new("OPENAI_BASE_URL=https://api.openai.com/v1\nOPENAI_MODEL=gpt-5\nOPENAI_API_KEY=sk-synthetic-palette-fixture".to_owned())
    };
    let build = |model: &str, key: &str| {
        crate::commands::ProviderQuickSetupRequest::from_palette(model, key).ok()
    };
    let intent = Intent::review(&state, text()).unwrap();
    assert!(matches!(intent.display().unwrap().1, Disposition::Create));
    let order = uuid::Uuid::new_v4();
    let id = order.to_string();
    assert!(db.get_stored_change_plan(&id).unwrap().is_none());
    assert!(Review::clone_draft(&id).unwrap().is_none());
    let path = crate::codex_config::get_codex_config_path();
    let mut drift = std::fs::read_to_string(&path).unwrap();
    drift.push_str("\n# user edit after review\n");
    std::fs::write(&path, &drift).unwrap();
    assert!(matches!(
        palette::apply(
            &state,
            order,
            &palette_contract(),
            || Some(intent),
            || true,
            build,
            |_| {}
        ),
        Err(ChangePlanErrorCode::Stale)
    ));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), drift);
    assert!(db.get_stored_change_plan(&id).unwrap().is_none());
    let intent = Intent::review(&state, text()).unwrap();
    let result = palette::apply(
        &state,
        order,
        &palette_contract(),
        || Some(intent),
        || true,
        build,
        |_| {},
    )
    .unwrap();
    let job = result.job.unwrap();
    assert_eq!(job.status, ChangeJobStatus::Succeeded);
    assert!(Review::clone_draft(&id).unwrap().is_none());
    let plan = db.get_stored_change_plan(&id).unwrap().unwrap();
    assert!(!serde_json::to_string(&plan.public)
        .unwrap()
        .contains("synthetic-palette"));
    let replay =
        ChangePlanService::idempotent_replay_if_consumed(&state, &id, &plan.public.plan_digest)
            .unwrap()
            .unwrap();
    assert_eq!(replay.error_code, Some(ChangePlanErrorCode::Stale));
    let owned = ChangePlanService::replay_with_contract(
        &state,
        &id,
        &plan.public.plan_digest,
        &palette_contract(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(owned.job.unwrap().job_id, job.job_id);
    let persisted = db
        .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
        .unwrap()
        .unwrap();
    assert!(
        palette::plain_endpoint(&persisted, "gpt-5"),
        "stored routing changed"
    );
    let resolved =
        crate::services::provider::ProviderCredentials::resolve(&state.db, "codex", &persisted)
            .unwrap();
    assert!(
        palette::plain_endpoint(&resolved, "gpt-5"),
        "resolved routing changed"
    );
    assert!(
        resolved
            .settings_config
            .pointer("/auth/OPENAI_API_KEY")
            .and_then(Value::as_str)
            == Some("sk-synthetic-palette-fixture"),
        "stored credential does not match"
    );
    assert!(
        !state
            .proxy_service
            .detect_takeover_in_live_config_for_app(&AppType::Codex),
        "proxy takeover"
    );
    palette::check_live_key("sk-synthetic-palette-fixture").unwrap();
    assert!(palette::check_live_key("sk-other-palette-fixture").is_err());
    let again = Intent::review(&state, text()).unwrap();
    assert!(matches!(again.display().unwrap().1, Disposition::Unchanged));
    assert!(Intent::review(
        &state,
        Zeroizing::new(text().replace("fixture", "otherkey"))
    )
    .is_err());
}
