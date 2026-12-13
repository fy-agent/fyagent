use super::*;

fn save_team_header(state: &AppState, version: u64, team: &str) -> String {
    let mut intended = provider(QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "gpt-upsert");
    intended.category = Some("custom".to_owned());
    let context = || HeaderContext::for_database(&state.db);
    let draft = json!({
        "target":"codex","providerId":QUICK_SETUP_CODEX_PROVIDER_ID,"expectedVersion":version,
        "rules":[{"id":"team","name":"X-Team-Id","source":{"kind":"literal","value":team}}]
    });
    let plan = ChangePlanService::plan_codex_upsert_with_headers(
        state,
        intended,
        serde_json::from_value(draft.clone()).unwrap(),
        context(),
    )
    .unwrap();
    let approval = serde_json::from_value(json!({
        "operationId":uuid::Uuid::new_v4().to_string(),
        "previewId":plan.request_header_preview.as_ref().unwrap().preview_id,
        "draft":draft,"plaintextConfirmedIds":[],"externalRedirectRiskConfirmed":false
    }))
    .unwrap();
    let outcome = ChangePlanService::with_header_approval(
        state,
        &plan.plan_id,
        &plan.plan_digest,
        approval,
        context(),
        || {
            ChangePlanService::apply_with_writers(
                state,
                &plan.plan_id,
                &plan.plan_digest,
                |_| Err::<WriterReceipt, ()>(()),
                |provider| {
                    ProviderService::apply_quick_setup_with_lock_held(
                        state,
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
    .unwrap();
    assert_eq!(
        outcome.job.as_ref().map(|j| j.status),
        Some(ChangeJobStatus::Succeeded),
        "{outcome:?}"
    );
    outcome
        .job
        .unwrap()
        .snapshot_id
        .expect("header writes need an undo record")
}

#[test]
#[serial]
fn headers_502_undo_restores_both_the_live_and_the_resolved_header() {
    use crate::services::provider::headers;
    let (_home, _guard, db, state, _, _) = setup_switch_state();
    db.ensure_route_incarnation().unwrap();
    std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
    let id = QUICK_SETUP_CODEX_PROVIDER_ID;
    let first = save_team_header(&state, 0, "team-a");
    let second = save_team_header(&state, 1, "team-b");
    assert_ne!(first, second);
    let path = crate::codex_config::get_codex_config_path();
    assert!(std::fs::read_to_string(&path).unwrap().contains("team-b"));
    let owner = crate::services::provider::snapshot::ProviderDomain(&state);
    let result = crate::services::change_snapshot::undo(&second, false, None, &owner).unwrap();
    assert_eq!(result.status, "undone");
    let live = std::fs::read_to_string(&path).unwrap();
    assert!(live.contains("team-a") && !live.contains("team-b"));
    let context = HeaderContext::for_database(&db);
    let view = serde_json::to_value(headers::summary(&state, &context, id).unwrap()).unwrap();
    assert_eq!(view["rules"][0]["source"]["value"], "team-a");
    assert_eq!(view["version"], 3);
    let provider = db.get_provider_by_id(id, "codex").unwrap().unwrap();
    let url = "https://example.test/v1";
    let resolved = headers::resolve_saved(&db, &context, &provider, url)
        .unwrap()
        .unwrap();
    let mut headers = http::HeaderMap::new();
    resolved.attach(url, &mut headers).unwrap();
    assert_eq!(headers["x-team-id"], "team-a");
}
