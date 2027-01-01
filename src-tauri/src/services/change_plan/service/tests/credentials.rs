use super::*;

#[test]
#[serial]
fn review501_local_precheck_exposes_four_distinct_reasons_without_a_job() {
    let (_home, _guard, db, state, _current, target) = setup_switch_state();
    let mut missing = target.clone();
    missing.id = "missing-key".into();
    missing.settings_config["auth"] = json!({});
    let mut malformed = target.clone();
    malformed.id = "bad-shape".into();
    malformed.settings_config["config"] = json!("invalid = [toml");
    let mut managed = target.clone();
    managed.id = "managed-no-account".into();
    managed.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("codex_oauth".into()),
        ..Default::default()
    });
    for fixture in [&missing, &malformed, &managed] {
        db.save_provider_record("codex", fixture).unwrap();
    }
    let bound = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
    let id = bound.settings_config["credentialRef"].as_str().unwrap();
    let credential = db.provider_credential(id, &target.id).unwrap().unwrap();
    db.provider_secrets.delete(&credential.handle).unwrap();
    let observed = [&target, &managed, &malformed, &missing].map(|source| {
        let failure = ChangePlanService::plan_codex_switch_at(&state, &source.id, 101).unwrap_err();
        serde_json::to_value(failure).unwrap()
    });
    assert_eq!(
        json!(observed),
        json!([
            "credential_read_failed",
            "managed_binding_unavailable",
            "invalid_configuration",
            "missing_api_key"
        ])
    );
    assert!(db.list_recoverable_change_jobs().unwrap().is_empty());
    let count: i64 = db
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM change_plans", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn review501_legacy_unavailable_stays_neutral_and_unknown_codes_are_rejected() {
    let old: ChangePlanErrorCode =
        serde_json::from_value(json!("secret_dependency_unavailable")).unwrap();
    assert_eq!(
        serde_json::to_value(ApplyChangePlanOutcome::rejected(old)).unwrap(),
        json!({"kind":"rejected","errorCode":"secret_dependency_unavailable"})
    );
    assert!(
        serde_json::from_value::<ChangePlanErrorCode>(json!("arbitrary_provider_reply")).is_err()
    );
}

#[test]
#[serial]
fn credential_capability_accepts_only_extractable_unmanaged_target_material() {
    let (_home, _guard, db, state, _current, target) = setup_switch_state();

    let mut active_token = target.clone();
    active_token.id = "active-token".to_string();
    active_token.settings_config = json!({
        "auth": {},
        "config": "model_provider = \"active\"\nmodel = \"gpt-target\"\n[model_providers.active]\nname = \"Active\"\nbase_url = \"https://example.test/v1\"\nwire_api = \"responses\"\nexperimental_bearer_token = \"token-active\"\n"
    });
    db.save_provider(AppType::Codex.as_str(), &active_token)
        .unwrap();
    assert!(ChangePlanService::plan_codex_switch_at(&state, &active_token.id, 100).is_ok());

    let mut inactive_token = active_token.clone();
    inactive_token.id = "inactive-token".to_string();
    inactive_token.settings_config = json!({
        "auth": {},
        "config": "model_provider = \"active\"\nmodel = \"gpt-target\"\n[model_providers.active]\nname = \"Active\"\nbase_url = \"https://example.test/v1\"\nwire_api = \"responses\"\n[model_providers.inactive]\nexperimental_bearer_token = \"token-inactive\"\n"
    });
    db.save_provider_record(AppType::Codex.as_str(), &inactive_token)
        .unwrap();
    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &inactive_token.id, 101),
        Err(ChangePlanErrorCode::MissingApiKey)
    );

    let mut managed = target.clone();
    managed.id = "managed".to_string();
    managed.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("codex_oauth".to_string()),
        ..Default::default()
    });
    db.save_provider(AppType::Codex.as_str(), &managed).unwrap();
    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &managed.id, 102),
        Err(ChangePlanErrorCode::ManagedBindingUnavailable)
    );

    let mut unknown = target.clone();
    unknown.id = "unknown-type".to_string();
    unknown.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("future_managed_type".to_string()),
        ..Default::default()
    });
    db.save_provider(AppType::Codex.as_str(), &unknown).unwrap();
    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &unknown.id, 103),
        Err(ChangePlanErrorCode::InvalidConfiguration)
    );
}

#[test]
#[serial]
fn credential_capability_rejects_legacy_json_without_vault_account() {
    let (home, _guard, db, state, _current, target) = setup_switch_state();
    let store_dir = home.path().join(".fyagent");
    std::fs::create_dir_all(&store_dir).unwrap();
    std::fs::write(
        store_dir.join("xai_oauth_auth.json"),
        r#"{"version":1,"default_account_id":"acct-xai","accounts":{"acct-xai":{"account_id":"acct-xai","login":"fixture","refresh_token":"fixture-refresh","authenticated_at":1,"requires_reauth":false}}}"#,
    )
    .unwrap();

    let mut xai = target.clone();
    xai.id = "xai-oauth-target".to_string();
    xai.meta = Some(crate::provider::ProviderMeta {
        provider_type: Some("xai_oauth".to_string()),
        auth_binding: Some(crate::provider::AuthBinding {
            source: crate::provider::AuthBindingSource::ManagedAccount,
            auth_provider: Some("xai_oauth".to_string()),
            account_id: Some("acct-xai".to_string()),
        }),
        ..Default::default()
    });
    db.save_provider(AppType::Codex.as_str(), &xai).unwrap();
    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &xai.id, 300),
        Err(ChangePlanErrorCode::ManagedBindingUnavailable)
    );

    xai.meta
        .as_mut()
        .unwrap()
        .auth_binding
        .as_mut()
        .unwrap()
        .account_id = Some("missing-account".to_string());
    db.save_provider(AppType::Codex.as_str(), &xai).unwrap();
    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &xai.id, 301),
        Err(ChangePlanErrorCode::ManagedBindingUnavailable)
    );
}

#[test]
#[serial]
fn malformed_target_and_live_read_error_fail_closed_without_plan() {
    let (_home, _guard, db, state, _current, mut target) = setup_switch_state();
    target.settings_config["config"] = Value::String("not = [valid".to_string());
    // A legacy/corrupt row can predate the credential-aware save boundary.
    db.save_provider_record(AppType::Codex.as_str(), &target)
        .unwrap();
    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &target.id, 100),
        Err(ChangePlanErrorCode::InvalidConfiguration)
    );

    target.settings_config = provider("fixture", "Fixture", "gpt-target").settings_config;
    db.save_provider(AppType::Codex.as_str(), &target).unwrap();
    std::fs::write(crate::codex_config::get_codex_auth_path(), b"{invalid-json")
        .expect("corrupt test-only live auth");
    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &target.id, 101),
        Err(ChangePlanErrorCode::InvalidConfiguration)
    );

    let plans: i64 = db
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM change_plans", [], |row| row.get(0))
        .unwrap();
    assert_eq!(plans, 0);
}

#[test]
#[serial]
fn apply_revalidates_credentials_before_consuming_plan_or_calling_writer() {
    let (_home, _guard, db, state, _current, target) = setup_switch_state();
    let plan = ChangePlanService::plan_codex_switch_at(&state, &target.id, 100).unwrap();
    let stored = db.get_provider_by_id(&target.id, "codex").unwrap().unwrap();
    let reference = stored.settings_config["credentialRef"].as_str().unwrap();
    let credential = db
        .provider_credential(reference, &target.id)
        .unwrap()
        .unwrap();
    db.provider_secrets.delete(&credential.handle).unwrap();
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
        Some(ChangePlanErrorCode::CredentialReadFailed)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        db.get_stored_change_plan(&plan.plan_id)
            .unwrap()
            .unwrap()
            .public
            .status,
        ChangePlanStatus::Ready
    );
    assert!(db.list_recoverable_change_jobs().unwrap().is_empty());
}

#[test]
#[serial]
fn official_source_requires_preserved_login_and_never_uses_saved_provider_credentials() {
    let (_home, _guard, db, state, _current, _target) = setup_switch_state();
    let mut official = provider(
        crate::database::CODEX_OFFICIAL_PROVIDER_ID,
        "Codex Official",
        "gpt-official",
    );
    official.category = Some("official".to_string());
    official.settings_config["config"] = json!("model = 'gpt-official'\n");
    official.settings_config["auth"] = json!({});
    db.save_provider(AppType::Codex.as_str(), &official)
        .unwrap();

    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &official.id, 100),
        Err(ChangePlanErrorCode::ManagedBindingUnavailable)
    );

    let live = read_live_settings(AppType::Codex).unwrap();
    crate::codex_config::write_codex_live_atomic(
        &json!({"tokens": {"access_token": "strict-login"}}),
        live.get("config").and_then(Value::as_str),
    )
    .unwrap();
    let plan = ChangePlanService::plan_codex_switch_at(&state, &official.id, 101).unwrap();

    official.settings_config["auth"] =
        json!({"last_refresh": "metadata", "tokens": {"account_id": "metadata-only"}});
    db.save_provider(AppType::Codex.as_str(), &official)
        .unwrap();
    assert!(ChangePlanService::plan_codex_switch_at(&state, &official.id, 102).is_ok());

    official.settings_config["auth"] = json!({});
    db.save_provider(AppType::Codex.as_str(), &official)
        .unwrap();
    crate::codex_config::write_codex_live_atomic(
        &json!({}),
        live.get("config").and_then(Value::as_str),
    )
    .unwrap();
    let calls = AtomicUsize::new(0);
    let outcome = ChangePlanService::apply_codex_switch_at_with_writer(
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
    assert_eq!(
        outcome.error_code,
        Some(ChangePlanErrorCode::ManagedBindingUnavailable)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        db.get_stored_change_plan(&plan.plan_id)
            .unwrap()
            .unwrap()
            .public
            .status,
        ChangePlanStatus::Ready
    );

    official.settings_config["auth"] = json!({"tokens": {"refresh_token": "target-login"}});
    db.save_provider(AppType::Codex.as_str(), &official)
        .unwrap();
    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &official.id, 200),
        Err(ChangePlanErrorCode::ManagedBindingUnavailable)
    );

    official.settings_config["auth"] = json!({"OPENAI_API_KEY": "target-key"});
    db.save_provider(AppType::Codex.as_str(), &official)
        .unwrap();
    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &official.id, 201),
        Err(ChangePlanErrorCode::ManagedBindingUnavailable)
    );

    official.settings_config["auth"] = json!({});
    official.meta = Some(crate::provider::ProviderMeta {
        auth_binding: Some(crate::provider::AuthBinding {
            source: crate::provider::AuthBindingSource::ManagedAccount,
            auth_provider: Some("managed-codex".to_string()),
            account_id: Some("account".to_string()),
        }),
        ..Default::default()
    });
    db.save_provider(AppType::Codex.as_str(), &official)
        .unwrap();
    crate::codex_config::write_codex_live_atomic(
        &json!({"tokens": {"access_token": "strict-login"}}),
        live.get("config").and_then(Value::as_str),
    )
    .unwrap();
    assert_eq!(
        ChangePlanService::plan_codex_switch_at(&state, &official.id, 202),
        Err(ChangePlanErrorCode::ManagedBindingUnavailable)
    );
}
