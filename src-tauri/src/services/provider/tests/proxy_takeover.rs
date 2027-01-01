use super::*;

/// Saving the active provider while takeover has never been enabled must
/// rewrite the real live file immediately.
#[tokio::test]
#[serial]
async fn update_current_claude_provider_writes_live_when_proxy_never_enabled() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    let original = Provider::with_id(
        "p1".into(),
        "Claude A".into(),
        json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "token-a",
                "ANTHROPIC_BASE_URL": "https://api.old.example"
            }
        }),
        None,
    );
    db.save_provider("claude", &original)
        .expect("save provider");
    db.set_current_provider("claude", "p1")
        .expect("set current provider");
    crate::settings::set_current_provider(&AppType::Claude, Some("p1"))
        .expect("set local current provider");
    write_live_with_common_config(state.db.as_ref(), &AppType::Claude, &original)
        .expect("seed live file");

    let mut updated = original.clone();
    updated.settings_config["env"]["ANTHROPIC_BASE_URL"] =
        Value::String("https://api.new.example".into());
    ProviderService::update(&state, AppType::Claude, None, updated)
        .expect("update current provider");

    let live: Value = read_json_file(&get_claude_settings_path()).expect("read live");
    assert_eq!(
        live["env"]["ANTHROPIC_BASE_URL"].as_str(),
        Some("https://api.new.example")
    );
}

/// A stale backup row must be refreshed but must not divert the live write.
#[tokio::test]
#[serial]
async fn update_current_claude_provider_writes_live_when_backup_row_is_stale() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    let original = Provider::with_id(
        "p1".into(),
        "Claude A".into(),
        json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "token-a",
                "ANTHROPIC_BASE_URL": "https://api.old.example"
            }
        }),
        None,
    );
    db.save_provider("claude", &original)
        .expect("save provider");
    db.set_current_provider("claude", "p1")
        .expect("set current provider");
    crate::settings::set_current_provider(&AppType::Claude, Some("p1"))
        .expect("set local current provider");
    write_live_with_common_config(state.db.as_ref(), &AppType::Claude, &original)
        .expect("seed live file");
    db.save_live_backup(
        "claude",
        &serde_json::to_string(&original.settings_config).expect("serialize backup"),
    )
    .await
    .expect("seed stale backup");
    assert!(!state.proxy_service.is_running().await);

    let mut updated = original.clone();
    updated.settings_config["env"]["ANTHROPIC_BASE_URL"] =
        Value::String("https://api.new.example".into());
    ProviderService::update(&state, AppType::Claude, None, updated)
        .expect("update current provider");

    let live: Value = read_json_file(&get_claude_settings_path()).expect("read live");
    assert_eq!(
        live["env"]["ANTHROPIC_BASE_URL"].as_str(),
        Some("https://api.new.example")
    );
    let backup = db
        .get_live_backup("claude")
        .await
        .expect("read backup")
        .expect("backup remains");
    assert!(backup.original_config.contains("https://api.new.example"));
}

/// An enabled flag left behind by an interrupted teardown is not enough to
/// suppress a live write when neither placeholder nor backup evidence exists.
#[tokio::test]
#[serial]
async fn update_current_claude_provider_ignores_enabled_flag_without_evidence() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());
    let original = Provider::with_id(
        "p1".into(),
        "Claude A".into(),
        json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "token-a",
                "ANTHROPIC_BASE_URL": "https://api.old.example"
            }
        }),
        None,
    );
    db.save_provider("claude", &original)
        .expect("save provider");
    db.set_current_provider("claude", "p1")
        .expect("set current provider");
    crate::settings::set_current_provider(&AppType::Claude, Some("p1"))
        .expect("set local current provider");
    write_live_with_common_config(state.db.as_ref(), &AppType::Claude, &original)
        .expect("seed live file");
    let mut config = db
        .get_proxy_config_for_app("claude")
        .await
        .expect("read proxy config");
    config.enabled = true;
    db.update_proxy_config_for_app(config)
        .await
        .expect("leave enabled flag set");
    assert!(!state.proxy_service.is_running().await);

    let mut updated = original.clone();
    updated.settings_config["env"]["ANTHROPIC_BASE_URL"] =
        Value::String("https://api.new.example".into());
    ProviderService::update(&state, AppType::Claude, None, updated)
        .expect("update current provider");

    let live: Value = read_json_file(&get_claude_settings_path()).expect("read live");
    assert_eq!(
        live["env"]["ANTHROPIC_BASE_URL"].as_str(),
        Some("https://api.new.example")
    );
}

#[tokio::test]
#[serial]
async fn update_current_claude_provider_syncs_live_when_proxy_takeover_detected_without_backup() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());

    let original = Provider::with_id(
        "p1".into(),
        "Claude A".into(),
        json!({
            "env": {
                "ANTHROPIC_API_KEY": "token-a",
                "ANTHROPIC_BASE_URL": "https://api.a.example",
                "ANTHROPIC_MODEL": "model-a"
            },
            "permissions": { "allow": ["Bash"] }
        }),
        None,
    );
    db.save_provider("claude", &original)
        .expect("save provider");
    db.set_current_provider("claude", "p1")
        .expect("set current provider");
    crate::settings::set_current_provider(&AppType::Claude, Some("p1"))
        .expect("set local current provider");

    db.update_proxy_config(ProxyConfig {
        live_takeover_active: true,
        listen_port: 0,
        ..Default::default()
    })
    .await
    .expect("update proxy config");
    {
        let mut config = db
            .get_proxy_config_for_app("claude")
            .await
            .expect("get app proxy config");
        config.enabled = true;
        db.update_proxy_config_for_app(config)
            .await
            .expect("update app proxy config");
    }

    write_json_file(
        &get_claude_settings_path(),
        &json!({
            "env": {
                "ANTHROPIC_BASE_URL": "http://127.0.0.1:15721",
                "ANTHROPIC_API_KEY": "PROXY_MANAGED",
                "ANTHROPIC_MODEL": "stale-model"
            },
            "permissions": { "allow": ["Bash"] }
        }),
    )
    .expect("seed taken-over live file");

    let proxy_info = state
        .proxy_service
        .start()
        .await
        .expect("start proxy service");

    let updated = Provider::with_id(
        "p1".into(),
        "Claude A".into(),
        json!({
            "env": {
                "ANTHROPIC_API_KEY": "token-updated",
                "ANTHROPIC_BASE_URL": "https://api.updated.example",
                "ANTHROPIC_MODEL": "model-updated"
            },
            "permissions": { "allow": ["Read"] }
        }),
        None,
    );

    ProviderService::update(&state, AppType::Claude, None, updated.clone())
        .expect("update current provider");

    let backup = db
        .get_live_backup("claude")
        .await
        .expect("get live backup")
        .expect("backup exists");
    let stored_provider = db
        .get_provider_by_id("p1", "claude")
        .expect("get stored provider")
        .expect("stored provider exists");
    let expected_backup =
        serde_json::to_string(&stored_provider.settings_config).expect("serialize");
    assert_eq!(backup.original_config, expected_backup);

    let live: Value = read_json_file(&get_claude_settings_path()).expect("read live");
    assert_eq!(
        live.get("permissions"),
        updated.settings_config.get("permissions"),
        "provider edits should propagate into Claude live config during takeover"
    );
    assert_eq!(
        live.get("env")
            .and_then(|env| env.get("ANTHROPIC_API_KEY"))
            .and_then(|v| v.as_str()),
        Some("PROXY_MANAGED"),
        "takeover placeholder should stay intact"
    );
    assert_eq!(
        live.get("env")
            .and_then(|env| env.get("ANTHROPIC_BASE_URL"))
            .and_then(|v| v.as_str()),
        Some(format!("http://127.0.0.1:{}", proxy_info.port).as_str()),
        "proxy base URL should stay intact"
    );
    assert!(
        live.get("env")
            .and_then(|env| env.get("ANTHROPIC_MODEL"))
            .is_none(),
        "model override should be removed in takeover live config"
    );
}

#[tokio::test]
#[serial]
async fn update_current_codex_provider_refreshes_and_clears_catalog_during_takeover() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());

    let mut original = Provider::with_id(
        "p1".into(),
        "Codex A".into(),
        json!({
            "auth": { "OPENAI_API_KEY": "token-a" },
            "config": r#"model_provider = "custom"
model = "old-model"

[model_providers.custom]
name = "Codex A"
base_url = "https://api.a.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#,
            "modelCatalog": {
                "models": [{ "model": "old-model" }]
            }
        }),
        None,
    );
    original.meta = Some(ProviderMeta {
        api_format: Some("openai_responses".into()),
        ..Default::default()
    });
    db.save_provider("codex", &original).expect("save provider");
    db.set_current_provider("codex", "p1")
        .expect("set current provider");
    crate::settings::set_current_provider(&AppType::Codex, Some("p1"))
        .expect("set local current provider");

    db.update_proxy_config(ProxyConfig {
        live_takeover_active: true,
        listen_port: 0,
        ..Default::default()
    })
    .await
    .expect("update proxy config");
    {
        let mut config = db
            .get_proxy_config_for_app("codex")
            .await
            .expect("get app proxy config");
        config.enabled = true;
        db.update_proxy_config_for_app(config)
            .await
            .expect("enable Codex proxy config");
    }
    db.save_live_backup(
        "codex",
        &serde_json::to_string(&original.settings_config).expect("serialize backup"),
    )
    .await
    .expect("seed live backup");

    state
        .proxy_service
        .start()
        .await
        .expect("start proxy service");
    state
        .proxy_service
        .sync_codex_live_from_provider_while_proxy_active(&original)
        .await
        .expect("seed taken-over Codex live config");
    assert!(
        state
            .proxy_service
            .detect_takeover_in_live_config_for_app(&AppType::Codex),
        "seeded Codex live config should be recognized as takeover-owned"
    );

    let mut updated = original.clone();
    updated.settings_config["config"] = json!(
        r#"model_provider = "custom"
model = "gpt-5.4"

[model_providers.custom]
name = "Codex A"
base_url = "https://api.updated.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#
    );
    updated.settings_config["modelCatalog"] = json!({
        "models": [{ "model": "gpt-5.4", "displayName": "GPT 5.4" }]
    });

    ProviderService::update(&state, AppType::Codex, None, updated.clone())
        .expect("update current Codex provider mapping");

    let catalog_path = crate::codex_config::get_codex_model_catalog_path();
    let catalog: Value = read_json_file(&catalog_path).expect("read generated catalog");
    assert_eq!(catalog["models"][0]["slug"], "gpt-5.4");
    assert_eq!(
        catalog["models"][0]["input_modalities"],
        json!(["text", "image"]),
        "unknown/GPT models must fail open to image input"
    );
    let live_config = fs::read_to_string(crate::codex_config::get_codex_config_path())
        .expect("read Codex config.toml");
    assert!(live_config.contains("model_catalog_json"));

    updated.settings_config["modelCatalog"] = json!({ "models": [] });
    ProviderService::update(&state, AppType::Codex, None, updated)
        .expect("remove current Codex provider mapping");

    let live_config = fs::read_to_string(crate::codex_config::get_codex_config_path())
        .expect("read Codex config.toml after mapping removal");
    assert!(
        !live_config.contains("model_catalog_json"),
        "removing mappings during takeover must clear the stale catalog pointer"
    );

    state
        .proxy_service
        .stop()
        .await
        .expect("stop proxy service");
}

#[cfg(any(target_os = "macos", windows))]
#[tokio::test]
#[serial]
async fn update_current_claude_desktop_provider_syncs_profile_when_proxy_takeover_is_active() {
    let home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let state = AppState::new(db.clone());

    let mut original = Provider::with_id(
        "p1".into(),
        "Desktop A".into(),
        json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "token-a",
                "ANTHROPIC_BASE_URL": "https://opencode.ai/zen/go"
            }
        }),
        None,
    );
    original.meta = Some(ProviderMeta {
        api_format: Some("openai_chat".into()),
        claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
        claude_desktop_model_routes: std::collections::HashMap::from([(
            "claude-sonnet-4-6".into(),
            ClaudeDesktopModelRoute {
                model: "deepseek-v4-flash".into(),
                label_override: Some("DeepSeek V4 Flash".into()),
                supports_1m: None,
            },
        )]),
        ..Default::default()
    });
    db.save_provider("claude-desktop", &original)
        .expect("save provider");
    db.set_current_provider("claude-desktop", "p1")
        .expect("set current provider");
    crate::settings::set_current_provider(&AppType::ClaudeDesktop, Some("p1"))
        .expect("set local current provider");

    db.update_proxy_config(ProxyConfig {
        listen_port: 0,
        ..Default::default()
    })
    .await
    .expect("use an OS-assigned test proxy port");

    // Claude Desktop keeps backup state from takeover startup; this sentinel only
    // marks takeover as active so provider updates rewrite the 3P profile.
    db.save_live_backup("claude-desktop", "{}")
        .await
        .expect("seed live backup");
    {
        let mut config = db
            .get_proxy_config_for_app("claude-desktop")
            .await
            .expect("get app proxy config");
        config.enabled = true;
        db.update_proxy_config_for_app(config)
            .await
            .expect("update app proxy config");
    }

    let proxy_info = state
        .proxy_service
        .start()
        .await
        .expect("start proxy service");
    assert_ne!(proxy_info.port, 0, "listener must expose its bound port");

    let mut updated = Provider::with_id(
        "p1".into(),
        "Desktop A".into(),
        json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "token-updated",
                "ANTHROPIC_BASE_URL": "https://opencode.ai/zen/go"
            }
        }),
        None,
    );
    updated.meta = Some(ProviderMeta {
        api_format: Some("openai_chat".into()),
        claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
        claude_desktop_model_routes: std::collections::HashMap::from([(
            "claude-sonnet-4-6".into(),
            ClaudeDesktopModelRoute {
                model: "deepseek-v4-flash".into(),
                label_override: Some("DeepSeek V4 Flash Updated".into()),
                supports_1m: Some(true),
            },
        )]),
        ..Default::default()
    });

    ProviderService::update(&state, AppType::ClaudeDesktop, None, updated.clone())
        .expect("update current provider");

    let backup = db
        .get_live_backup("claude-desktop")
        .await
        .expect("get live backup")
        .expect("backup exists");
    assert_eq!(
        backup.original_config, "{}",
        "Claude Desktop provider edits should not rewrite takeover backup"
    );

    let profile_path = claude_desktop_profile_path(home.dir.path());
    let profile: Value = read_json_file(&profile_path).expect("read desktop profile");
    assert_eq!(
        profile["inferenceGatewayBaseUrl"],
        json!(format!(
            "http://127.0.0.1:{}/claude-desktop",
            proxy_info.port
        )),
        "desktop profile should stay pointed at the local gateway during takeover"
    );
    assert_eq!(profile["inferenceGatewayAuthScheme"], json!("bearer"));
    assert_eq!(
        profile["inferenceModels"],
        json!([{ "name": "claude-sonnet-4-6", "labelOverride": "DeepSeek V4 Flash Updated", "supports1m": true }]),
        "provider edits should propagate into the Claude Desktop 3P profile during takeover"
    );
    state
        .proxy_service
        .stop()
        .await
        .expect("stop test proxy service");
}
