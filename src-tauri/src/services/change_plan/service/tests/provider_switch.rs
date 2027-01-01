use super::*;

#[test]
#[serial]
fn tracked_provider_edit_preserves_external_changes_until_forced_undo() {
    let (_home, _guard, db, state, _current, target) = setup_switch_state();
    let mut edited = target.clone();
    edited.name = "Renamed provider".into();
    let receipt = ProviderService::tracked_mutation(
        &state,
        AppType::Codex,
        crate::services::provider::snapshot::Mutation::Update {
            provider: &target,
            original: None,
        },
        || ProviderService::update_for_tracked_mutation(&state, AppType::Codex, None, edited),
    )
    .unwrap();
    let id = receipt.snapshot_id.expect("a row-only edit has an undo ID");
    let mut external = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
    external.name = "External name".into();
    db.save_provider("codex", &external).unwrap();
    let owner = crate::services::provider::snapshot::ProviderDomain(&state);
    let refused = crate::services::change_snapshot::undo(&id, false, None, &owner).unwrap();
    assert_eq!(refused.status, "conflict");
    assert_eq!(
        refused.conflict_paths,
        vec![crate::config::display_user_path(
            &crate::config::get_app_config_dir().join("fyagent.db")
        )]
    );
    assert_eq!(
        db.get_provider_by_id(&target.id, "codex")
            .unwrap()
            .unwrap()
            .name,
        "External name"
    );
    assert_eq!(
        crate::services::change_snapshot::undo(&id, true, None, &owner)
            .unwrap()
            .status,
        "undone"
    );
    assert_eq!(
        db.get_provider_by_id(&target.id, "codex")
            .unwrap()
            .unwrap()
            .name,
        target.name
    );
}

#[test]
#[serial]
fn undo_provider_key_rotation_recovers_the_old_native_handle() {
    let (_home, _guard, db, state, _current, target) = setup_switch_state();
    let old = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
    let mut rotated = target.clone();
    rotated.settings_config["auth"]["OPENAI_API_KEY"] = json!("new-native-test-material");
    let result = ProviderService::tracked_mutation(
        &state,
        AppType::Codex,
        crate::services::provider::snapshot::Mutation::Update {
            provider: &target,
            original: None,
        },
        || ProviderService::update_for_tracked_mutation(&state, AppType::Codex, None, rotated),
    )
    .unwrap();
    let new = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
    assert_ne!(
        old.settings_config["credentialRef"],
        new.settings_config["credentialRef"]
    );
    crate::services::provider::ProviderCredentials::cleanup(&db).unwrap();
    let owner = crate::services::provider::snapshot::ProviderDomain(&state);
    crate::services::change_snapshot::undo(&result.snapshot_id.unwrap(), false, None, &owner)
        .unwrap();
    let restored = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
    assert_eq!(
        restored.settings_config["credentialRef"],
        old.settings_config["credentialRef"]
    );
    crate::services::provider::ProviderCredentials::resolve(&db, "codex", &restored).unwrap();
}

#[test]
#[serial]
fn plan_is_unique_stable_side_effect_free_and_secret_free() {
    let (home, _guard, db, state, current, target) = setup_switch_state();
    let before_live = read_live_settings(AppType::Codex).unwrap();
    let first = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
    let second = ChangePlanService::plan_codex_switch_at(&state, &target.id, 101).unwrap();
    assert_ne!(first.plan_id, second.plan_id);
    assert_eq!(first.plan_digest, second.plan_digest);
    assert_eq!(first.baseline_digest, second.baseline_digest);
    assert_eq!(first.adapter.adapter_id, "codex_provider_switch");
    assert_eq!(first.adapter.adapter_version, "1");
    assert_eq!(
        first.adapter.phases,
        vec![
            ChangeStepKind::Precheck,
            ChangeStepKind::Snapshot,
            ChangeStepKind::ManagedWrite,
            ChangeStepKind::Readback,
            ChangeStepKind::Finalize,
        ]
    );
    assert_eq!(
        first.adapter.idempotency_scope,
        ChangeIdempotencyScope::Plan
    );
    assert_eq!(
        first.adapter.cancel_mode,
        ChangeCancelMode::BeforeManagedWrite
    );
    assert_eq!(
        first.adapter.compensation_mode,
        ChangeCompensationMode::WriterOwnedRollback
    );
    assert_eq!(
        db.get_current_provider(AppType::Codex.as_str()).unwrap(),
        Some(current.id)
    );
    assert_eq!(read_live_settings(AppType::Codex).unwrap(), before_live);
    assert!(db.list_recoverable_change_jobs().unwrap().is_empty());

    let conn = db.conn.lock().unwrap();
    let persisted: String = conn
        .query_row(
            "SELECT group_concat(quote(plan_id || operation || target_provider_id || target_provider_name || plan_digest || baseline_digest || coalesce(db_baseline_provider_id,'') || coalesce(device_baseline_provider_id,'') || target_definition_digest || live_baseline_digest || target_projection_digest || contract_digest || secret_capability)) FROM change_plans",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!persisted.contains("sentinel"));
    assert!(!persisted.contains("settingsConfig"));
    assert!(!persisted.contains(home.path().to_string_lossy().as_ref()));
}

#[test]
#[serial]
fn apply_uses_the_lock_held_provider_writer_once_without_reentrant_locking() {
    let (_home, _guard, db, state, current, target) = setup_switch_state();
    let live_before = std::fs::read(crate::codex_config::get_codex_config_path()).unwrap();
    let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
    let writer_calls = AtomicUsize::new(0);

    let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
        &state,
        &plan.plan_id,
        &plan.plan_digest,
        101,
        |target_id| {
            writer_calls.fetch_add(1, Ordering::SeqCst);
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

    assert_eq!(writer_calls.load(Ordering::SeqCst), 1);
    assert_eq!(outcome.kind, ChangeApplyOutcomeKind::Admitted);
    assert_eq!(
        db.get_current_provider(AppType::Codex.as_str()).unwrap(),
        Some(target.id)
    );
    let job = outcome.job.unwrap();
    let snapshot_id = job
        .snapshot_id
        .as_deref()
        .expect("Codex switch published a snapshot");
    let persisted = db.get_change_job(&job.job_id).unwrap().unwrap();
    assert_eq!(persisted.snapshot_id, job.snapshot_id);
    let undo = crate::services::change_snapshot::undo(
        snapshot_id,
        false,
        None,
        &crate::services::provider::snapshot::ProviderDomain(&state),
    )
    .unwrap();
    assert_eq!(undo.status, "undone");
    assert_eq!(
        db.get_current_provider("codex").unwrap().as_deref(),
        Some(current.id.as_str())
    );
    assert_eq!(
        crate::settings::get_current_provider(&AppType::Codex).as_deref(),
        Some(current.id.as_str())
    );
    assert_eq!(
        std::fs::read(crate::codex_config::get_codex_config_path()).unwrap(),
        live_before
    );
}

#[test]
#[serial]
fn codex515_quick_switch_keeps_reconfirmed_mcp_edits_even_for_known_servers() {
    let (_home, _guard, db, state, _, _) = setup_switch_state();
    let quick = provider("fyagent-v2-quick-setup-codex", "FyAgent Codex", "gpt-quick");
    db.save_provider("codex", &quick).unwrap();
    for (id, enabled) in [("demo", true), ("paused", false)] {
        db.save_mcp_server(
            &serde_json::from_value(json!({
                "id": id, "name": id, "apps": {"codex": enabled},
                "server": {"command": "echo", "args": ["database"]}
            }))
            .unwrap(),
        )
        .unwrap();
    }
    let plan = ChangePlanService::plan_codex_switch_at(&state, &quick.id, 100).unwrap();
    let path = crate::codex_config::get_codex_config_path();
    let original = std::fs::read_to_string(&path).unwrap();
    let extra = r#"
[mcp_servers.demo]
command = "echo"
args = ["local"] # user changed this
[mcp_servers.paused]
command = "echo"
args = ["also local"]
"#;
    std::fs::write(&path, format!("{original}{extra}")).unwrap();
    let apply = |id: &str, digest: &str| {
        ChangePlanService::apply_codex_switch_at_with_writer(&state, id, digest, 103, |target| {
            switch_test_target(&state, target)
        })
        .unwrap()
    };
    assert_eq!(
        apply(&plan.plan_id, &plan.plan_digest).error_code,
        Some(ChangePlanErrorCode::RepreviewRequired)
    );
    let fresh = ChangePlanService::plan_codex_switch_at(&state, &quick.id, 102).unwrap();
    assert_eq!(
        apply(&fresh.plan_id, &fresh.plan_digest)
            .job
            .unwrap()
            .status,
        ChangeJobStatus::Succeeded
    );
    let written = std::fs::read_to_string(&path).unwrap();
    let parsed: toml::Value = toml::from_str(&written).unwrap();
    assert_eq!(
        parsed["mcp_servers"]["demo"]["args"][0].as_str(),
        Some("local")
    );
    assert_eq!(
        parsed["mcp_servers"]["paused"]["args"][0].as_str(),
        Some("also local")
    );
    assert!(written.contains("# user changed this"));
}

#[test]
#[serial]
fn quick_setup_target_projection_matches_targeted_live_patch_writer() {
    let (_home, _guard, db, state, current, _target) = setup_switch_state();
    let quick_setup = provider("fyagent-v2-quick-setup-codex", "FyAgent Codex", "gpt-quick");
    db.save_provider(AppType::Codex.as_str(), &quick_setup)
        .unwrap();

    let live_config = "# user-owned-comment\nmodel_provider = \"custom\"\nmodel = \"gpt-current\"\nreview_model = \"gpt-review\"\n\
         [model_providers.custom]\nname = \"Current\"\nbase_url = \"https://example.test/v1\"\nwire_api = \"responses\"\ncustom_user_field = \"keep-me\"\n\
         [features]\nplugins = true\n\n[mcp_servers.user_owned]\ncommand = \"echo\"\nargs = [\"keep\"]\n"
        .to_string();
    crate::codex_config::write_codex_live_atomic(
        &json!({"OPENAI_API_KEY": format!("sentinel-{}", current.id)}),
        Some(&live_config),
    )
    .unwrap();

    let plan = ChangePlanService::plan_codex_switch_at(&state, &quick_setup.id, 100).unwrap();
    let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
        &state,
        &plan.plan_id,
        &plan.plan_digest,
        101,
        |target_id| {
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
    let job = outcome.job.expect("admitted job");
    assert_eq!(job.status, ChangeJobStatus::Succeeded);
    assert_eq!(job.recovery_state, RecoveryState::NotNeeded);

    let live = crate::codex_config::read_codex_config_text().unwrap();
    assert!(live.contains("# user-owned-comment"));
    let parsed: toml::Value = toml::from_str(&live).unwrap();
    assert_eq!(parsed["review_model"].as_str(), Some("gpt-review"));
    assert_eq!(parsed["features"]["plugins"].as_bool(), Some(true));
    assert_eq!(
        parsed["mcp_servers"]["user_owned"]["command"].as_str(),
        Some("echo")
    );
    assert_eq!(
        parsed["model_providers"]["custom"]["custom_user_field"].as_str(),
        Some("keep-me"),
        "Quick Setup owns route fields, not unrelated fields in the selected table"
    );
}
