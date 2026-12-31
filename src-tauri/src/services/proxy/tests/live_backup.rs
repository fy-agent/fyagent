use super::*;

#[tokio::test]
#[serial]
async fn update_live_backup_from_provider_applies_claude_common_config() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    db.set_config_snippet(
        "claude",
        Some(
            serde_json::json!({
                "includeCoAuthoredBy": false
            })
            .to_string(),
        ),
    )
    .expect("set common config snippet");

    let service = ProxyService::new(db.clone());

    let mut provider = Provider::with_id(
        "p1".to_string(),
        "P1".to_string(),
        json!({
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "token",
                "ANTHROPIC_BASE_URL": "https://claude.example"
            }
        }),
        None,
    );
    provider.meta = Some(ProviderMeta {
        common_config_enabled: Some(true),
        ..Default::default()
    });

    service
        .update_live_backup_from_provider("claude", &provider)
        .await
        .expect("update live backup");

    let backup = db
        .get_live_backup("claude")
        .await
        .expect("get live backup")
        .expect("backup exists");
    let stored: Value = serde_json::from_str(&backup.original_config).expect("parse backup json");

    assert_eq!(
        stored.get("includeCoAuthoredBy").and_then(|v| v.as_bool()),
        Some(false),
        "common config should be applied into Claude restore backup"
    );
}

#[tokio::test]
#[serial]
async fn update_live_backup_from_provider_applies_codex_common_config() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    db.set_config_snippet(
        "codex",
        Some("disable_response_storage = true\n".to_string()),
    )
    .expect("set common config snippet");

    let service = ProxyService::new(db.clone());

    let mut provider = Provider::with_id(
        "p1".to_string(),
        "P1".to_string(),
        json!({
            "auth": {
                "OPENAI_API_KEY": "token"
            },
            "config": r#"model_provider = "any"
model = "gpt-5"

[model_providers.any]
base_url = "https://codex.example/v1"
"#
        }),
        None,
    );
    provider.meta = Some(ProviderMeta {
        common_config_enabled: Some(true),
        ..Default::default()
    });

    service
        .update_live_backup_from_provider("codex", &provider)
        .await
        .expect("update live backup");

    let backup = db
        .get_live_backup("codex")
        .await
        .expect("get live backup")
        .expect("backup exists");
    let stored: Value = serde_json::from_str(&backup.original_config).expect("parse backup json");
    let config = stored
        .get("config")
        .and_then(|v| v.as_str())
        .expect("config string");

    assert!(
        config.contains("disable_response_storage = true"),
        "common config should be applied into Codex restore backup"
    );
}

#[tokio::test]
#[serial]
async fn update_live_backup_from_managed_official_does_not_freeze_oauth_tokens() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    crate::settings::update_settings(crate::settings::AppSettings {
        preserve_codex_official_auth_on_switch: true,
        ..Default::default()
    })
    .expect("enable official auth preservation");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db.clone());
    service
        .codex_oauth_manager
        .add_test_account_with_user_identity("acct-managed", "managed-token", "managed-user")
        .await
        .expect("seed managed Codex OAuth account");

    db.save_live_backup(
        "codex",
        &serde_json::to_string(&json!({
            "auth": {
                "auth_mode": "chatgpt",
                "OPENAI_API_KEY": null,
                "tokens": {
                    "access_token": "old-native-token",
                    "account_id": "acct-native"
                }
            },
            "config": ""
        }))
        .expect("serialize seed backup"),
    )
    .await
    .expect("seed live backup");

    let mut provider = Provider::with_id(
        "managed-official".to_string(),
        "OpenAI Official".to_string(),
        json!({
            "auth": {},
            "config": ""
        }),
        None,
    );
    provider.category = Some("official".to_string());
    provider.meta = Some(ProviderMeta {
        auth_binding: Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("acct-managed".to_string()),
        }),
        ..Default::default()
    });

    service
        .update_live_backup_from_provider("codex", &provider)
        .await
        .expect("update live backup");

    let backup = db
        .get_live_backup("codex")
        .await
        .expect("get live backup")
        .expect("backup exists");
    let stored: Value = serde_json::from_str(&backup.original_config).expect("parse backup json");

    assert!(
        stored.get("auth").is_none(),
        "official OAuth generations must remain live-only so restore cannot roll them back"
    );
}

#[tokio::test]
#[serial]
async fn codex_takeover_switch_to_managed_official_preserves_native_account() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    db.update_proxy_config(ProxyConfig {
        listen_port: 15_721,
        ..Default::default()
    })
    .await
    .expect("set proxy port");
    let service = ProxyService::new(db);
    service
        .codex_oauth_manager
        .add_test_account_with_user_identity("acct-managed", "managed-access", "managed-user")
        .await
        .expect("seed managed account");

    let native_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": "native-id",
            "access_token": "native-access",
            "refresh_token": "native-refresh",
            "account_id": "acct-native"
        },
        "last_refresh": "2026-01-01T00:00:00Z"
    });
    crate::codex_config::write_codex_live_atomic(&native_auth, Some("model = \"gpt-5.4\"\n"))
        .expect("seed native auth");

    let mut provider = Provider::with_id(
        "managed-official".to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
        None,
    );
    provider.category = Some("official".to_string());
    provider.meta = Some(ProviderMeta {
        auth_binding: Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("acct-managed".to_string()),
        }),
        ..Default::default()
    });

    let native_auth_bytes = std::fs::read(crate::codex_config::get_codex_auth_path()).unwrap();

    service
        .sync_codex_live_from_provider_while_proxy_active(&provider)
        .await
        .expect("sync managed official takeover");

    let live_auth: Value =
        crate::config::read_json_file(&crate::codex_config::get_codex_auth_path())
            .expect("read managed live auth");
    assert_eq!(
        live_auth
            .pointer("/tokens/account_id")
            .and_then(Value::as_str),
        Some("acct-native")
    );
    assert_eq!(
        live_auth
            .pointer("/tokens/access_token")
            .and_then(Value::as_str),
        Some("native-access")
    );
    assert!(
        !crate::codex_config::codex_managed_oauth_live_auth_marker_exists(),
        "takeover must not claim ownership over native auth"
    );
    assert_eq!(live_auth, native_auth);
    assert_eq!(
        std::fs::read(crate::codex_config::get_codex_auth_path()).unwrap(),
        native_auth_bytes
    );
}

#[tokio::test]
#[serial]
async fn codex_takeover_unbound_official_preserves_native_account() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    db.update_proxy_config(ProxyConfig {
        listen_port: 15_721,
        ..Default::default()
    })
    .await
    .expect("set proxy port");
    let service = ProxyService::new(db);
    let native_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": "native-id",
            "access_token": "native-access",
            "refresh_token": "native-refresh",
            "account_id": "acct-native"
        },
        "last_refresh": "2026-01-01T00:00:00Z"
    });
    crate::codex_config::write_codex_live_atomic(&native_auth, Some("model = \"gpt-5.4\"\n"))
        .expect("seed native auth");

    let mut provider = Provider::with_id(
        crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
        None,
    );
    provider.category = Some("official".to_string());

    service
        .sync_codex_live_from_provider_while_proxy_active(&provider)
        .await
        .expect("sync unbound official takeover");

    let live_auth: Value =
        crate::config::read_json_file(&crate::codex_config::get_codex_auth_path())
            .expect("read native live auth");
    assert_eq!(live_auth, native_auth);
}

#[tokio::test]
#[serial]
async fn restoring_official_codex_takeover_preserves_rotated_live_auth() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db.clone());
    let mut provider = Provider::with_id(
        "managed-official".to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "" }),
        None,
    );
    provider.category = Some("official".to_string());
    provider.meta = Some(ProviderMeta {
        auth_binding: Some(AuthBinding {
            source: AuthBindingSource::ManagedAccount,
            auth_provider: Some("codex_oauth".to_string()),
            account_id: Some("acct-managed".to_string()),
        }),
        ..Default::default()
    });
    db.save_provider("codex", &provider)
        .expect("save official provider");
    db.set_current_provider("codex", &provider.id)
        .expect("set DB current");
    crate::settings::set_current_provider(&AppType::Codex, Some(&provider.id))
        .expect("set local current");

    let stale_backup_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": "id-r0",
            "access_token": "access-r0",
            "refresh_token": "refresh-r0",
            "account_id": "acct-managed"
        },
        "last_refresh": "2026-01-01T00:00:00Z"
    });
    db.save_live_backup(
        "codex",
        &serde_json::to_string(&json!({
            "auth": stale_backup_auth,
            "config": "model = \"gpt-5.4\"\n"
        }))
        .expect("serialize stale backup"),
    )
    .await
    .expect("save stale backup");

    let rotated_live_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": "id-r1",
            "access_token": "access-r1",
            "refresh_token": "refresh-r1",
            "account_id": "acct-managed"
        },
        "last_refresh": "2026-01-02T00:00:00Z"
    });
    crate::codex_config::write_codex_live_atomic(
        &rotated_live_auth,
        Some(
            r#"model_provider = "cc-switch"
[model_providers.cc-switch]
base_url = "http://127.0.0.1:15721/v1"
wire_api = "responses"
"#,
        ),
    )
    .expect("seed rotated takeover live");

    seed_codex_backup_takeover_receipt(&service).await;

    service
        .restore_live_config_for_app_with_fallback(&AppType::Codex)
        .await
        .expect("restore official Codex config");

    let restored = service.read_codex_live().expect("read restored Codex live");
    assert_eq!(restored.get("auth"), Some(&rotated_live_auth));
    assert_eq!(
        restored.get("config").and_then(Value::as_str),
        Some("model = \"gpt-5.4\"\n")
    );
}

#[test]
#[serial]
fn codex_snapshot_rollback_preserves_newer_native_login_without_marker() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let id_token = crate::codex_config::test_codex_id_token("native-user");

    let auth_r0 = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": id_token,
            "access_token": "access-r0",
            "refresh_token": "refresh-r0",
            "account_id": "acct-a"
        },
        "last_refresh": "2026-01-01T00:00:00Z"
    });
    crate::codex_config::write_codex_live_atomic(&auth_r0, Some("model = \"before\"\n"))
        .expect("seed R0 live");
    let snapshot = crate::codex_config::CodexLiveStateSnapshot::capture()
        .expect("capture transaction snapshot");

    let auth_r1 = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": crate::codex_config::test_codex_id_token("native-user"),
            "access_token": "access-r1",
            "refresh_token": "refresh-r1",
            "account_id": "acct-a"
        },
        "last_refresh": "2026-01-02T00:00:00Z"
    });
    crate::codex_config::write_codex_live_atomic(&auth_r1, Some("model = \"after\"\n"))
        .expect("write concurrent R1 live");

    snapshot
        .restore_preserving_newer_same_account_auth()
        .expect("selective rollback");

    let restored: Value =
        crate::config::read_json_file(&crate::codex_config::get_codex_auth_path())
            .expect("read restored auth");
    assert_eq!(restored, auth_r1, "newer same-account auth must survive");
    assert!(!crate::codex_config::codex_managed_oauth_live_auth_marker_exists());
    assert_eq!(
        std::fs::read_to_string(crate::codex_config::get_codex_config_path())
            .expect("read rolled-back config"),
        "model = \"before\"\n"
    );
}

#[test]
#[serial]
fn codex_snapshot_rollback_restores_previous_local_account_in_same_workspace() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    let id_token_a = crate::codex_config::test_codex_id_token("user-a");

    let auth_a = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": id_token_a,
            "access_token": "access-a",
            "refresh_token": "refresh-a",
            "account_id": "workspace-shared"
        },
        "last_refresh": "2026-01-01T00:00:00Z"
    });
    crate::codex_config::write_codex_live_atomic(&auth_a, Some("model = \"before\"\n"))
        .expect("seed account A live");
    crate::codex_config::record_codex_managed_oauth_live_auth(&auth_a, "local-a")
        .expect("record A marker");
    let snapshot =
        crate::codex_config::CodexLiveStateSnapshot::capture().expect("capture account A snapshot");

    let auth_b = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": crate::codex_config::test_codex_id_token("user-b"),
            "access_token": "access-b",
            "refresh_token": "refresh-b",
            "account_id": "workspace-shared"
        },
        "last_refresh": "2026-01-02T00:00:00Z"
    });
    crate::codex_config::write_codex_live_atomic(&auth_b, Some("model = \"after\"\n"))
        .expect("write account B live");
    crate::codex_config::record_codex_managed_oauth_live_auth(&auth_b, "local-b")
        .expect("record B marker");

    snapshot
        .restore_preserving_newer_same_account_auth()
        .expect("cross-account rollback");

    let restored: Value =
        crate::config::read_json_file(&crate::codex_config::get_codex_auth_path())
            .expect("read restored auth");
    assert_eq!(restored, auth_a, "failed A to B change must restore A");
    assert!(
        crate::codex_config::codex_auth_matches_recorded_managed_oauth(&restored, "local-a")
            .expect("check restored A marker")
    );
    assert_eq!(
        std::fs::read_to_string(crate::codex_config::get_codex_config_path())
            .expect("read rolled-back config"),
        "model = \"before\"\n"
    );
}

#[tokio::test]
#[serial]
async fn update_live_backup_clearing_managed_codex_auth_keeps_official_auth_live_only() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    crate::settings::update_settings(crate::settings::AppSettings {
        preserve_codex_official_auth_on_switch: true,
        ..Default::default()
    })
    .expect("enable official auth preservation");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db.clone());
    let native_auth = json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "access_token": "native-token",
            "account_id": "acct-managed"
        }
    });

    db.save_live_backup(
        "codex",
        &serde_json::to_string(&json!({
            "auth": native_auth,
            "config": ""
        }))
        .expect("serialize seed backup"),
    )
    .await
    .expect("seed live backup");

    let mut provider = Provider::with_id(
        crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string(),
        "OpenAI Official".to_string(),
        json!({
            "auth": {},
            "config": ""
        }),
        None,
    );
    provider.category = Some("official".to_string());

    service
        .update_live_backup_from_provider_inner("codex", &provider, Some("acct-managed"))
        .await
        .expect("update live backup");

    let backup = db
        .get_live_backup("codex")
        .await
        .expect("get live backup")
        .expect("backup exists");
    let stored: Value = serde_json::from_str(&backup.original_config).expect("parse backup json");

    assert!(
        stored.get("auth").is_none(),
        "official native auth must not be frozen into the restore backup"
    );
}
