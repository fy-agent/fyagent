use super::*;

#[tokio::test]
#[serial]
async fn codex_takeover_hot_switches_between_builtin_official_and_third_party() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    // Exercise the default setting: takeover itself must now preserve native
    // auth regardless of the legacy compatibility toggle.
    crate::settings::update_settings(crate::settings::AppSettings::default())
        .expect("reset settings");

    let db = Arc::new(Database::memory().expect("init db"));
    use_ephemeral_proxy_port(&db).await;
    let service = ProxyService::new(db.clone());
    let oauth_auth = json!({
        "auth_mode": "chatgpt",
        "tokens": {
            "id_token": "oauth-id",
            "access_token": "oauth-access"
        }
    });
    let official_config = format!(
        r#"model = "gpt-5.4"
model_provider = "custom"

[model_providers.custom]
name = "OpenAI"
requires_openai_auth = true
wire_api = "responses"
supports_websockets = true
http_headers = {{ "{}" = "{}" }}
"#,
        crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER,
        crate::codex_config::CODEX_IMAGE_EXTENSION_VALUE
    );
    crate::codex_config::write_codex_live_atomic(&oauth_auth, Some(&official_config))
        .expect("seed official live config");

    let mut official = Provider::with_id(
        "codex-official".to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": official_config }),
        None,
    );
    official.category = Some("official".to_string());
    db.save_provider("codex", &official)
        .expect("save official provider");

    let mut third_party = Provider::with_id(
        "rightcode".to_string(),
        "RightCode".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "rightcode-key" },
            "config": r#"model_provider = "rightcode"

[model_providers.rightcode]
name = "RightCode"
base_url = "https://rightcode.example/v1"
wire_api = "responses"
"#
        }),
        None,
    );
    third_party.category = Some("custom".to_string());
    db.save_provider("codex", &third_party)
        .expect("save third-party provider");
    db.set_current_provider("codex", "codex-official")
        .expect("set current provider");
    crate::settings::set_current_provider(&AppType::Codex, Some("codex-official"))
        .expect("set local current provider");

    service
        .set_takeover_for_app("codex", true)
        .await
        .expect("enable official takeover");

    let read_auth = || -> Value {
        crate::config::read_json_file(&crate::codex_config::get_codex_auth_path())
            .expect("read live auth")
    };
    assert_eq!(read_auth(), oauth_auth);
    let official_live = std::fs::read_to_string(crate::codex_config::get_codex_config_path())
        .expect("read official takeover config");
    assert!(crate::codex_config::codex_config_has_official_proxy_route(
        &official_live
    ));
    assert!(official_live.contains("requires_openai_auth = true"));
    assert!(official_live.contains("supports_websockets = true"));
    assert!(official_live.contains(crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER));
    assert!(!official_live.contains(PROXY_TOKEN_PLACEHOLDER));

    service
        .hot_switch_provider("codex", "rightcode")
        .await
        .expect("switch to third-party provider");
    assert_eq!(
        read_auth(),
        oauth_auth,
        "third-party route must preserve OAuth"
    );
    let third_party_live = std::fs::read_to_string(crate::codex_config::get_codex_config_path())
        .expect("read third-party takeover config");
    assert!(third_party_live.contains(PROXY_TOKEN_PLACEHOLDER));
    assert!(!crate::codex_config::codex_config_has_official_proxy_route(
        &third_party_live
    ));

    service
        .hot_switch_provider("codex", "codex-official")
        .await
        .expect("switch back to official provider");
    assert_eq!(
        read_auth(),
        oauth_auth,
        "official switch must reuse native OAuth"
    );
    let official_live = std::fs::read_to_string(crate::codex_config::get_codex_config_path())
        .expect("read restored official takeover config");
    assert!(crate::codex_config::codex_config_has_official_proxy_route(
        &official_live
    ));
    assert!(official_live.contains("supports_websockets = true"));
    assert!(official_live.contains(crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER));
    assert!(!official_live.contains(PROXY_TOKEN_PLACEHOLDER));

    service
        .set_takeover_for_app("codex", false)
        .await
        .expect("disable takeover");
    assert_eq!(read_auth(), oauth_auth);
    let restored_live = std::fs::read_to_string(crate::codex_config::get_codex_config_path())
        .expect("read restored official config");
    assert!(restored_live.contains("supports_websockets = true"));
    assert!(restored_live.contains(crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER));
}

#[tokio::test]
#[serial]
async fn codex_takeover_hot_switch_preserves_outgoing_native_auth() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    crate::settings::update_settings(crate::settings::AppSettings::default())
        .expect("reset settings");

    let db = Arc::new(Database::memory().expect("init db"));
    use_ephemeral_proxy_port(&db).await;
    let service = ProxyService::new(db.clone());
    service
        .codex_oauth_manager
        .add_test_account_with_user_identity("acct-managed", "managed-access", "managed-user")
        .await
        .expect("seed managed account");

    let mut managed = Provider::with_id(
        "managed-official".to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
        None,
    );
    managed.meta = Some(ProviderMeta {
        auth_binding: Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("acct-managed".to_string()),
        }),
        ..Default::default()
    });
    let mut third_party = Provider::with_id(
        "rightcode".to_string(),
        "RightCode".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "rightcode-key" },
            "config": r#"model_provider = "rightcode"
[model_providers.rightcode]
name = "RightCode"
base_url = "https://rightcode.example/v1"
wire_api = "responses"
"#
        }),
        None,
    );
    third_party.category = Some("custom".to_string());
    db.save_provider("codex", &managed)
        .expect("save managed official");
    db.save_provider("codex", &third_party)
        .expect("save third party");
    db.set_current_provider("codex", &managed.id)
        .expect("set managed current");
    crate::settings::set_current_provider(&AppType::Codex, Some(&managed.id))
        .expect("set local current");
    let manager_refresh_before = service
        .codex_oauth_manager
        .test_refresh_token_for_account("acct-managed")
        .await;
    crate::codex_config::write_codex_live_atomic(
        &json!({"auth_mode": "chatgpt", "tokens": {"refresh_token": "native-refresh"}}),
        Some("model = \"gpt-5.4\"\n"),
    )
    .expect("seed independent native login");

    service
        .set_takeover_for_app("codex", true)
        .await
        .expect("enable managed takeover");
    let id_token = crate::codex_config::test_codex_id_token("managed-user");
    crate::config::write_json_file(
        &crate::codex_config::get_codex_auth_path(),
        &crate::codex_config::codex_managed_oauth_auth_value(
            "acct-managed",
            "cli-access-r1",
            Some(&id_token),
            "cli-refresh-r1",
            "2099-02-01T00:00:00Z",
        ),
    )
    .expect("simulate CLI refresh during takeover");

    let native_auth_bytes = std::fs::read(crate::codex_config::get_codex_auth_path()).unwrap();

    service
        .hot_switch_provider("codex", &third_party.id)
        .await
        .expect("hot switch managed official to third party");

    assert_eq!(
        read_json_file::<Value>(&crate::codex_config::get_codex_auth_path())
            .unwrap()
            .pointer("/tokens/refresh_token")
            .and_then(Value::as_str),
        Some("cli-refresh-r1"),
        "takeover hot-switch must preserve the independent native login"
    );
    assert!(!crate::codex_config::codex_managed_oauth_live_auth_marker_exists());
    assert_eq!(
        service
            .codex_oauth_manager
            .test_refresh_token_for_account("acct-managed")
            .await
            .as_deref(),
        manager_refresh_before.as_deref()
    );
    let backup = db
        .get_live_backup("codex")
        .await
        .expect("read backup")
        .expect("backup exists");
    let backup: Value = serde_json::from_str(&backup.original_config).expect("parse backup");
    assert_eq!(
        backup
            .pointer("/auth/OPENAI_API_KEY")
            .and_then(Value::as_str),
        Some("rightcode-key"),
        "the target provider key must survive independently of native login"
    );
    assert_eq!(
        std::fs::read(crate::codex_config::get_codex_auth_path()).unwrap(),
        native_auth_bytes
    );
}

#[tokio::test]
#[serial]
async fn codex_active_takeover_hot_switches_between_managed_accounts() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    crate::settings::update_settings(crate::settings::AppSettings::default())
        .expect("reset settings");

    let db = Arc::new(Database::memory().expect("init db"));
    use_ephemeral_proxy_port(&db).await;
    let service = ProxyService::new(db.clone());
    service
        .codex_oauth_manager
        .add_test_account_with_user_identity("acct-managed-a", "managed-access-a", "user-a")
        .await
        .expect("seed managed account A");
    service
        .codex_oauth_manager
        .add_test_account_with_user_identity("acct-managed-b", "managed-access-b", "user-b")
        .await
        .expect("seed managed account B");

    let mut managed_a = Provider::with_id(
        "managed-a".to_string(),
        "OpenAI Official A".to_string(),
        json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
        None,
    );
    managed_a.category = Some("official".to_string());
    managed_a.meta = Some(ProviderMeta {
        auth_binding: Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("acct-managed-a".to_string()),
        }),
        ..Default::default()
    });
    let mut managed_b = Provider::with_id(
        "managed-official-b".to_string(),
        "OpenAI Official B".to_string(),
        json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
        None,
    );
    managed_b.category = Some("official".to_string());
    managed_b.meta = Some(ProviderMeta {
        auth_binding: Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("acct-managed-b".to_string()),
        }),
        ..Default::default()
    });
    db.save_provider("codex", &managed_a)
        .expect("save managed provider A");
    db.save_provider("codex", &managed_b)
        .expect("save managed provider B");
    db.set_current_provider("codex", &managed_a.id)
        .expect("set managed A current");
    crate::settings::set_current_provider(&AppType::Codex, Some(&managed_a.id))
        .expect("set local managed A current");
    let manager_refresh_before = service
        .codex_oauth_manager
        .test_refresh_token_for_account("acct-managed-a")
        .await;
    crate::codex_config::write_codex_live_atomic(
        &json!({"auth_mode": "chatgpt", "tokens": {"refresh_token": "native-refresh"}}),
        Some("model = \"gpt-5.4\"\n"),
    )
    .expect("seed independent native login");

    service
        .set_takeover_for_app("codex", true)
        .await
        .expect("enable managed A takeover");
    let id_token_a = crate::codex_config::test_codex_id_token("user-a");
    crate::config::write_json_file(
        &crate::codex_config::get_codex_auth_path(),
        &crate::codex_config::codex_managed_oauth_auth_value(
            "acct-managed-a",
            "cli-access-a1",
            Some(&id_token_a),
            "cli-refresh-a1",
            "2099-02-01T00:00:00Z",
        ),
    )
    .expect("simulate account A CLI refresh during takeover");

    let native_auth_bytes = std::fs::read(crate::codex_config::get_codex_auth_path()).unwrap();

    service
        .hot_switch_provider("codex", &managed_b.id)
        .await
        .expect("hot switch managed A to managed B");

    assert_eq!(
        service
            .codex_oauth_manager
            .test_refresh_token_for_account("acct-managed-a")
            .await
            .as_deref(),
        manager_refresh_before.as_deref(),
        "provider selection must not import independent native credentials into the manager"
    );
    let live_auth: Value =
        crate::config::read_json_file(&crate::codex_config::get_codex_auth_path())
            .expect("read managed B live auth");
    assert_eq!(
        live_auth
            .pointer("/tokens/account_id")
            .and_then(Value::as_str),
        Some("acct-managed-a")
    );
    assert_eq!(
        live_auth
            .pointer("/tokens/access_token")
            .and_then(Value::as_str),
        Some("cli-access-a1")
    );
    assert!(
        !crate::codex_config::codex_managed_oauth_live_auth_marker_exists(),
        "provider selection must not create ownership over native auth"
    );

    assert_eq!(
        db.get_provider_by_id(&managed_b.id, "codex")
            .unwrap()
            .unwrap()
            .meta
            .unwrap()
            .managed_account_id_for("codex_oauth")
            .as_deref(),
        Some("acct-managed-b")
    );
    let backup = db
        .get_live_backup("codex")
        .await
        .expect("read managed B backup")
        .expect("managed B backup exists");
    let backup_value: Value =
        serde_json::from_str(&backup.original_config).expect("parse managed B backup");
    assert!(
        backup_value.get("auth").is_none(),
        "managed official auth must remain live-only instead of freezing account A in backup"
    );
    assert!(
        !backup.original_config.contains("cli-access-a1")
            && !backup.original_config.contains("cli-refresh-a1")
            && !backup.original_config.contains("cli-id-a1"),
        "the restore backup must not contain account A's rotated auth generation"
    );
    assert_eq!(
        db.get_current_provider("codex")
            .expect("read DB current provider")
            .as_deref(),
        Some(managed_b.id.as_str())
    );
    assert_eq!(
        std::fs::read(crate::codex_config::get_codex_auth_path()).unwrap(),
        native_auth_bytes
    );
}

#[tokio::test]
#[serial]
async fn codex_half_takeover_hot_switch_preserves_native_auth_without_marker() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db.clone());
    service
        .codex_oauth_manager
        .add_test_account_with_user_identity("acct-managed", "managed-access", "managed-user")
        .await
        .expect("seed managed account");

    let previous = Provider::with_id(
        "previous".to_string(),
        "Previous".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "previous-key" },
            "config": "model_provider = \"previous\"\n"
        }),
        None,
    );
    let mut managed = Provider::with_id(
        "managed-official".to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
        None,
    );
    managed.category = Some("official".to_string());
    managed.meta = Some(ProviderMeta {
        auth_binding: Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("acct-managed".to_string()),
        }),
        ..Default::default()
    });
    db.save_provider("codex", &previous)
        .expect("save previous provider");
    db.save_provider("codex", &managed)
        .expect("save managed provider");
    db.set_current_provider("codex", &previous.id)
        .expect("set previous current");
    crate::settings::set_current_provider(&AppType::Codex, Some(&previous.id))
        .expect("set local current");
    db.save_live_backup(
        "codex",
        &serde_json::to_string(&previous.settings_config).expect("serialize backup"),
    )
    .await
    .expect("seed backup without live takeover marker");

    let native_auth =
        json!({"auth_mode": "chatgpt", "tokens": {"refresh_token": "native-refresh"}});
    crate::codex_config::write_codex_live_atomic(&native_auth, Some("model = \"gpt-5.4\"\n"))
        .expect("seed independent native login");

    service
        .hot_switch_provider("codex", &managed.id)
        .await
        .expect("hot switch half-takeover to managed official");

    let live_auth: Value =
        crate::config::read_json_file(&crate::codex_config::get_codex_auth_path())
            .expect("read managed auth");
    assert!(
        !crate::codex_config::codex_managed_oauth_live_auth_marker_exists(),
        "semi-takeover must not claim native auth ownership"
    );
    assert_eq!(live_auth, native_auth);
    assert_eq!(
        db.get_current_provider("codex").unwrap().as_deref(),
        Some(managed.id.as_str())
    );
}
