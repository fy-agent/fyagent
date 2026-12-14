use super::*;

fn save_team_header(state: &AppState, version: u64, team: &str) -> String {
    save_literal(state, version, team).unwrap()
}

fn save_literal(
    state: &AppState,
    version: u64,
    team: &str,
) -> Result<String, crate::services::provider::headers::HeaderError> {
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
        "draft":draft,"plaintextConfirmedIds":plan.request_header_preview.as_ref().unwrap().plaintext.iter().map(|row|row.id.as_str()).collect::<Vec<_>>(),"externalRedirectRiskConfirmed":true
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
    )?;
    assert_eq!(
        outcome.job.as_ref().map(|j| j.status),
        Some(ChangeJobStatus::Succeeded),
        "{outcome:?}"
    );
    Ok(outcome
        .job
        .unwrap()
        .snapshot_id
        .expect("header writes need an undo record"))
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

fn summary(state: &AppState) -> Value {
    serde_json::to_value(
        crate::services::provider::headers::summary(
            state,
            &HeaderContext::for_database(&state.db),
            QUICK_SETUP_CODEX_PROVIDER_ID,
        )
        .unwrap(),
    )
    .unwrap()
}

#[test]
#[serial]
fn headers_502_publication_failure_restores_the_ledger_and_file() {
    let (_home, _guard, db, state, _, _) = setup_switch_state();
    db.ensure_route_incarnation().unwrap();
    std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
    save_team_header(&state, 0, "team-a");
    let path = crate::codex_config::get_codex_config_path();
    let before = std::fs::read(&path).unwrap();
    let original = summary(&state);
    crate::services::change_snapshot::FAIL_HEADER_PUBLICATION.set(true);
    assert!(save_literal(&state, 1, "team-b").is_err());
    assert!(!crate::services::change_snapshot::FAIL_HEADER_PUBLICATION.replace(false));
    assert!(std::fs::read(path).unwrap() == before);
    assert!(summary(&state) == original);
    let pending = db.list_recoverable_change_jobs().unwrap();
    assert_eq!(pending.len(), 1);
    let recovered = ChangePlanService::get_job(&state, &pending[0].job_id).unwrap();
    assert_eq!(
        recovered.recovery_state,
        RecoveryState::RecoveryRequired,
        "{recovered:?}"
    );
}

#[test]
#[serial]
fn headers_502_first_save_undo_does_not_leave_a_dangling_set() {
    let (_home, _guard, db, state, _, _) = setup_switch_state();
    db.ensure_route_incarnation().unwrap();
    std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
    let id = save_team_header(&state, 0, "team-a");
    let owner = crate::services::provider::snapshot::ProviderDomain(&state);
    let result = crate::services::change_snapshot::undo(&id, false, None, &owner).unwrap();
    assert_eq!(result.status, "undone");
    assert_eq!(summary(&state)["version"], 0);
    assert!(db
        .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
        .unwrap()
        .is_none());
    save_team_header(&state, 0, "team-c");
    assert_eq!(summary(&state)["rules"][0]["source"]["value"], "team-c");
}

#[test]
#[serial]
fn headers_502_user_confirmation_cannot_overwrite_external_or_reactivate_secrets() {
    for external in [true, false] {
        let (_home, _guard, db, state, _, _) = setup_switch_state();
        db.ensure_route_incarnation().unwrap();
        std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
        let original = if external {
            "team-a"
        } else {
            "synthetic-secret-fixture"
        };
        save_team_header(&state, 0, original);
        let id = save_team_header(&state, 1, "team-b");
        let path = crate::codex_config::get_codex_config_path();
        if external {
            let current = std::fs::read_to_string(&path).unwrap();
            std::fs::write(
                &path,
                format!("{current}\n[profiles.external]\nmodel='handwritten'\n"),
            )
            .unwrap();
        }
        let file = std::fs::read(&path).unwrap();
        let owner = crate::services::provider::snapshot::ProviderDomain(&state);
        let denied = crate::services::change_snapshot::undo(&id, false, None, &owner).unwrap();
        assert_eq!(denied.status, "conflict");
        for confirmed in [Some(denied.conflict_paths.as_slice()), None] {
            let blocked =
                crate::services::change_snapshot::undo(&id, true, confirmed, &owner).unwrap();
            assert_eq!(blocked.status, "conflict");
            assert!(std::fs::read(&path).unwrap() == file);
        }
        assert_eq!(summary(&state)["rules"][0]["source"]["value"], "team-b");
    }
}

#[test]
#[serial]
fn headers_502_legacy_snapshot_cannot_force_away_a_later_header() {
    let (_home, _guard, db, state, current, _) = setup_switch_state();
    db.ensure_route_incarnation().unwrap();
    std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
    let path = crate::codex_config::get_codex_config_path();
    let old_id = {
        let _scope = crate::config::file_mutation_scope();
        let snapshot = crate::services::provider::snapshot::Capture::start(
            &state,
            "codex",
            "model_save",
            false,
            None,
            &[&current.id],
            false,
        )
        .unwrap();
        let original = std::fs::read_to_string(&path).unwrap();
        crate::config::atomic_write(&path, format!("{original}\n# earlier change\n").as_bytes())
            .unwrap();
        snapshot.finish(&state).unwrap().unwrap()
    };
    save_team_header(&state, 0, "team-a");
    let owner = crate::services::provider::snapshot::ProviderDomain(&state);
    let before = std::fs::read(&path).unwrap();
    let refused = crate::services::change_snapshot::undo(&old_id, false, None, &owner).unwrap();
    assert_eq!(refused.status, "conflict");
    let forced = crate::services::change_snapshot::undo(&old_id, true, None, &owner).unwrap();
    assert_eq!(forced.status, "conflict");
    assert!(std::fs::read(&path).unwrap() == before);
}

#[test]
#[serial]
fn headers_502_unchanged_external_headers_and_comments_allow_ordinary_undo() {
    let (_home, _guard, db, state, current, _) = setup_switch_state();
    db.ensure_route_incarnation().unwrap();
    std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
    let path = crate::codex_config::get_codex_config_path();
    let initial = std::fs::read_to_string(&path).unwrap();
    for suffix in ["# http_headers is just a comment".to_string(),format!(
        "[model_providers.custom.http_headers]\nX-External='manual'\n'{}'='{}'\n[model_providers.custom.env_http_headers]\nX-Trace='FIXTURE_TRACE'",
        crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER,
        crate::codex_config::CODEX_IMAGE_EXTENSION_VALUE
    )] {
        let before=format!("{initial}\n{suffix}\n");
        std::fs::write(&path,&before).unwrap();
        let id={
            let _scope=crate::config::file_mutation_scope();
            let snapshot=crate::services::provider::snapshot::Capture::start(&state,"codex","model_save",false,None,&[&current.id],false).unwrap();
            crate::config::atomic_write(&path,before.replace("gpt-current","gpt-other").as_bytes()).unwrap();
            snapshot.finish(&state).unwrap().unwrap()
        };
        let owner=crate::services::provider::snapshot::ProviderDomain(&state);
        assert_eq!(crate::services::change_snapshot::undo(&id,false,None,&owner).unwrap().status,"undone");
        assert!(std::fs::read_to_string(&path).unwrap()==before);
    }
}

#[test]
#[serial]
fn headers_502_undo_stays_bound_to_the_reviewed_codex_directory() {
    let (_home, _guard, db, state, _, _) = setup_switch_state();
    db.ensure_route_incarnation().unwrap();
    std::fs::create_dir_all(crate::config::get_app_config_dir()).unwrap();
    save_team_header(&state, 0, "team-a");
    let id = save_team_header(&state, 1, "team-b");
    let original = crate::codex_config::get_codex_config_path();
    let bytes = std::fs::read(&original).unwrap();
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("config.toml"), &bytes).unwrap();
    // The override also lives in a process-wide cache. Restore it before
    // either temporary directory is dropped, including on assertion failure.
    struct RestoreSettings(crate::settings::AppSettings);
    impl Drop for RestoreSettings {
        fn drop(&mut self) {
            let _ = crate::settings::update_settings(self.0.clone());
        }
    }
    let mut settings = crate::settings::get_settings();
    let _restore = RestoreSettings(settings.clone());
    settings.codex_config_dir = Some(other.path().to_str().unwrap().to_string());
    crate::settings::update_settings(settings).unwrap();
    assert_ne!(crate::codex_config::get_codex_config_path(), original);
    let owner = crate::services::provider::snapshot::ProviderDomain(&state);
    for force in [false, true] {
        let result = crate::services::change_snapshot::undo(&id, force, None, &owner).unwrap();
        assert_eq!(result.status, "conflict");
    }
    assert!(std::fs::read(&original).unwrap() == bytes);
    assert_eq!(summary(&state)["rules"][0]["source"]["value"], "team-b");
}
