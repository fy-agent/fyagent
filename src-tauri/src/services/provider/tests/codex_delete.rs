use super::*;

#[test]
#[serial]
fn delete_current_codex_clears_live_projection_and_both_current_sources() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let state = AppState::new(Arc::new(Database::memory().expect("init db")));
    seed_current_codex_provider(&state, "current-codex");

    let original_live =
        b"model_provider = \"custom\"\n[model_providers.custom]\nname = \"custom\"\n";
    write_test_codex_live_config(original_live);
    let auth_path = crate::codex_config::get_codex_auth_path();
    fs::write(&auth_path, b"{\"tokens\":\"keep\"}").expect("seed Codex auth");

    let result = ProviderService::with_live_config_result(AppType::Codex, || {
        ProviderService::delete(&state, AppType::Codex, "current-codex").map(|()| true)
    })
    .expect("delete current Codex provider");

    assert!(result.value);
    assert!(result.live_config_changed);
    assert_eq!(
        fs::read(get_codex_config_path()).expect("read cleared live config"),
        b""
    );
    assert_eq!(
        fs::read(auth_path).expect("read preserved Codex auth"),
        b"{\"tokens\":\"keep\"}"
    );
    assert_eq!(crate::settings::get_current_provider(&AppType::Codex), None);
    assert_eq!(
        state
            .db
            .get_current_provider(AppType::Codex.as_str())
            .expect("get database current"),
        None
    );
    assert!(state
        .db
        .get_provider_by_id("current-codex", AppType::Codex.as_str())
        .expect("get deleted provider")
        .is_none());
}

#[test]
#[serial]
fn delete_current_codex_with_unchanged_final_bytes_reports_no_live_change() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let state = AppState::new(Arc::new(Database::memory().expect("init db")));
    seed_current_codex_provider(&state, "current-codex");
    write_test_codex_live_config(b"");

    let result = ProviderService::with_live_config_result(AppType::Codex, || {
        ProviderService::delete(&state, AppType::Codex, "current-codex")
    })
    .expect("delete current Codex provider with empty live projection");

    assert!(
        !result.live_config_changed,
        "the restart prompt must follow final bytes, not database deletion"
    );
    assert_eq!(
        fs::read(get_codex_config_path()).expect("read unchanged empty live config"),
        b""
    );
    assert_eq!(crate::settings::get_current_provider(&AppType::Codex), None);
    assert_eq!(
        state
            .db
            .get_current_provider(AppType::Codex.as_str())
            .expect("get cleared database current"),
        None
    );
}

#[test]
#[serial]
fn delete_noncurrent_codex_keeps_live_bytes_and_reports_no_live_change() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let state = AppState::new(Arc::new(Database::memory().expect("init db")));
    seed_current_codex_provider(&state, "current-codex");
    let other = codex_provider_with_usage(
        "other-codex",
        "https://gateway.example.test/v1",
        "test-only-key",
        None,
        None,
        None,
    );
    state
        .db
        .save_provider(AppType::Codex.as_str(), &other)
        .expect("save noncurrent provider");

    let original_live = b"# unchanged bytes\r\nmodel_provider = \"custom\"\r\n";
    write_test_codex_live_config(original_live);

    let result = ProviderService::with_live_config_result(AppType::Codex, || {
        ProviderService::delete(&state, AppType::Codex, "other-codex")
    })
    .expect("delete noncurrent Codex provider");

    assert!(!result.live_config_changed);
    assert_eq!(
        fs::read(get_codex_config_path()).expect("read unchanged live config"),
        original_live
    );
    assert_eq!(
        crate::settings::get_current_provider(&AppType::Codex),
        Some("current-codex".to_owned())
    );
    assert_eq!(
        state
            .db
            .get_current_provider(AppType::Codex.as_str())
            .expect("get database current"),
        Some("current-codex".to_owned())
    );
    assert!(state
        .db
        .get_provider_by_id("other-codex", AppType::Codex.as_str())
        .expect("get deleted provider")
        .is_none());
}

#[test]
#[serial]
fn failed_current_codex_delete_restores_live_and_current_state() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let state = AppState::new(Arc::new(Database::memory().expect("init db")));
    seed_current_codex_provider(&state, "current-codex");

    let original_live =
        b"model_provider = \"custom\"\n[model_providers.custom]\nname = \"custom\"\n";
    write_test_codex_live_config(original_live);
    state
        .db
        .conn
        .lock()
        .expect("lock database")
        .execute_batch(
            "CREATE TRIGGER fail_current_codex_provider_delete\n\
             BEFORE DELETE ON providers\n\
             WHEN OLD.id = 'current-codex' AND OLD.app_type = 'codex'\n\
             BEGIN\n\
               SELECT RAISE(ABORT, 'injected current Codex delete failure');\n\
             END;",
        )
        .expect("install deletion failure trigger");

    let error = ProviderService::delete(&state, AppType::Codex, "current-codex")
        .expect_err("database deletion is injected to fail");
    assert!(error
        .to_string()
        .contains("injected current Codex delete failure"));
    assert_eq!(
        fs::read(get_codex_config_path()).expect("read restored live config"),
        original_live
    );
    assert_eq!(
        crate::settings::get_current_provider(&AppType::Codex),
        Some("current-codex".to_owned())
    );
    assert_eq!(
        state
            .db
            .get_current_provider(AppType::Codex.as_str())
            .expect("get restored database current"),
        Some("current-codex".to_owned())
    );
    assert!(state
        .db
        .get_provider_by_id("current-codex", AppType::Codex.as_str())
        .expect("get retained provider")
        .is_some());
}

#[test]
#[serial]
fn failed_current_codex_live_clear_does_not_touch_settings_or_database() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let state = AppState::new(Arc::new(Database::memory().expect("init db")));
    seed_current_codex_provider(&state, "current-codex");

    let original_live = b"model_provider = \"custom\"\n";
    write_test_codex_live_config(original_live);
    let restore_called = Cell::new(false);
    let error = ProviderService::delete_current_codex_with_live_actions(
        &state,
        "current-codex",
        Some("current-codex".to_owned()),
        Some("current-codex".to_owned()),
        || Err(AppError::Message("injected live clear failure".to_owned())),
        || {
            restore_called.set(true);
            Ok(())
        },
    )
    .expect_err("live clear is injected to fail");

    assert!(error.to_string().contains("injected live clear failure"));
    assert!(!restore_called.get(), "no later mutation requires rollback");
    assert_eq!(
        fs::read(get_codex_config_path()).expect("read untouched live config"),
        original_live
    );
    assert_eq!(
        crate::settings::get_current_provider(&AppType::Codex),
        Some("current-codex".to_owned())
    );
    assert_eq!(
        state
            .db
            .get_current_provider(AppType::Codex.as_str())
            .expect("get unchanged database current"),
        Some("current-codex".to_owned())
    );
    assert!(state
        .db
        .get_provider_by_id("current-codex", AppType::Codex.as_str())
        .expect("get retained provider")
        .is_some());
}

#[test]
#[serial]
fn current_codex_delete_is_rejected_while_proxy_owns_live_config() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let state = AppState::new(Arc::new(Database::memory().expect("init db")));
    seed_current_codex_provider(&state, "current-codex");

    let original_live = b"model_provider = \"custom\"\n";
    write_test_codex_live_config(original_live);
    futures::executor::block_on(state.db.save_live_backup(AppType::Codex.as_str(), "{}"))
        .expect("seed takeover backup");

    let error = ProviderService::delete(&state, AppType::Codex, "current-codex")
        .expect_err("proxy-owned live config must block delete");
    assert!(error.to_string().contains("代理接管状态"));
    assert_eq!(
        fs::read(get_codex_config_path()).expect("read unchanged live config"),
        original_live
    );
    assert_eq!(
        crate::settings::get_current_provider(&AppType::Codex),
        Some("current-codex".to_owned())
    );
    assert_eq!(
        state
            .db
            .get_current_provider(AppType::Codex.as_str())
            .expect("get unchanged database current"),
        Some("current-codex".to_owned())
    );
}
