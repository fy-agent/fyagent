use super::*;

#[test]
#[serial]
fn guarded_codex_restore_rejects_a_changed_auth_file() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db);
    let auth_path = crate::codex_config::get_codex_auth_path();
    write_json_file(
        &auth_path,
        &json!({ "OPENAI_API_KEY": PROXY_TOKEN_PLACEHOLDER }),
    )
    .expect("seed observed auth");
    let observed = CodexAuthFileSnapshot::capture().expect("capture auth");
    write_json_file(
        &auth_path,
        &json!({
            "auth_mode": "chatgpt",
            "tokens": { "refresh_token": "new-rt" }
        }),
    )
    .expect("simulate concurrent login");

    let error = service
        .write_codex_live_verbatim_with_auth_guard(
            &json!({
                "auth": { "OPENAI_API_KEY": "stale-key" },
                "config": "model_provider = \"any\"\n"
            }),
            Some(&observed),
        )
        .expect_err("changed auth must cancel restore");

    assert!(error.contains("发生变化"));
    let current: Value = read_json_file(&auth_path).expect("read current auth");
    assert_eq!(
        current
            .pointer("/tokens/refresh_token")
            .and_then(Value::as_str),
        Some("new-rt")
    );
}

#[tokio::test]
#[serial]
async fn restore_empty_auth_without_config_keeps_auth_file_absent() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db.clone());
    let provider = Provider::with_id(
        "third-party".to_string(),
        "Third Party".to_string(),
        json!({
            "auth": { "OPENAI_API_KEY": "sk-third-party" },
            "config": "model_provider = \"third-party\"\n"
        }),
        None,
    );
    db.save_provider("codex", &provider)
        .expect("save current provider");
    db.set_current_provider("codex", &provider.id)
        .expect("set current provider");
    db.save_live_backup(
        "codex",
        &serde_json::to_string(&json!({
            "auth": {},
            "config": null
        }))
        .expect("serialize backup"),
    )
    .await
    .expect("seed live backup");

    service
        .restore_live_config_for_app_with_fallback(&AppType::Codex)
        .await
        .expect_err("an absent config without ownership evidence must fail closed");
    assert!(db.get_live_backup("codex").await.unwrap().is_some());

    assert!(
        !crate::codex_config::get_codex_auth_path().exists(),
        "an empty backup must preserve the missing-file logout state"
    );
}

#[test]
#[serial]
fn changed_auth_after_catalog_prepare_rolls_catalog_back() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    seed_codex_model_template();

    let catalog_path = crate::codex_config::get_codex_model_catalog_path();
    write_json_file(&catalog_path, &json!({ "models": ["old"] })).expect("seed catalog");
    let auth_snapshot = CodexAuthFileSnapshot::capture().expect("capture missing auth");

    let auth_path = crate::codex_config::get_codex_auth_path();
    write_json_file(
        &auth_path,
        &json!({
            "auth_mode": "chatgpt",
            "tokens": { "refresh_token": "new-rt" }
        }),
    )
    .expect("simulate concurrent login");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db);
    let error = service
        .write_codex_live_verbatim_with_auth_guard(
            &json!({
                "auth": { "OPENAI_API_KEY": "stale-key" },
                "config": "model = \"model-a\"\n",
                "modelCatalog": { "models": [{ "model": "model-a" }] }
            }),
            Some(&auth_snapshot),
        )
        .expect_err("changed auth must cancel the prepared restore");

    assert!(error.contains("发生变化"));
    let catalog: Value = read_json_file(&catalog_path).expect("read rolled-back catalog");
    assert_eq!(catalog, json!({ "models": ["old"] }));
    let auth: Value = read_json_file(&auth_path).expect("read concurrent auth");
    assert_eq!(
        auth.pointer("/tokens/refresh_token")
            .and_then(Value::as_str),
        Some("new-rt")
    );
}

#[test]
#[serial]
fn guarded_restore_delete_preserves_login_created_after_auth_claim() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let auth_path = crate::codex_config::get_codex_auth_path();
    write_json_file(
        &auth_path,
        &json!({ "OPENAI_API_KEY": PROXY_TOKEN_PLACEHOLDER }),
    )
    .expect("seed takeover auth");
    let auth_snapshot = CodexAuthFileSnapshot::capture().expect("capture takeover auth");
    let mut transaction =
        CodexAuthFileTransaction::begin(&auth_snapshot).expect("claim takeover auth");

    write_json_file(
        &auth_path,
        &json!({
            "auth_mode": "chatgpt",
            "tokens": { "refresh_token": "new-rt" }
        }),
    )
    .expect("simulate login after claim");
    transaction.install(None).expect("stage auth deletion");
    transaction.commit().expect("commit auth deletion");

    let current: Value = read_json_file(&auth_path).expect("read newer auth");
    assert_eq!(
        current
            .pointer("/tokens/refresh_token")
            .and_then(Value::as_str),
        Some("new-rt")
    );
}

#[test]
#[serial]
fn guarded_restore_write_rejects_login_created_after_auth_claim() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let auth_path = crate::codex_config::get_codex_auth_path();
    write_json_file(
        &auth_path,
        &json!({ "OPENAI_API_KEY": PROXY_TOKEN_PLACEHOLDER }),
    )
    .expect("seed takeover auth");
    let auth_snapshot = CodexAuthFileSnapshot::capture().expect("capture takeover auth");
    let mut transaction =
        CodexAuthFileTransaction::begin(&auth_snapshot).expect("claim takeover auth");

    write_json_file(
        &auth_path,
        &json!({
            "auth_mode": "chatgpt",
            "tokens": { "refresh_token": "new-rt" }
        }),
    )
    .expect("simulate login after claim");
    transaction
        .install(Some(br#"{"OPENAI_API_KEY":"stale-key"}"#.to_vec()))
        .expect_err("newer login must win the no-clobber install");

    let current: Value = read_json_file(&auth_path).expect("read newer auth");
    assert_eq!(
        current
            .pointer("/tokens/refresh_token")
            .and_then(Value::as_str),
        Some("new-rt")
    );
}

#[test]
#[serial]
fn guarded_restore_final_config_failure_rolls_back_auth_and_catalog() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");
    seed_codex_model_template();

    let auth_path = crate::codex_config::get_codex_auth_path();
    let original_auth = json!({ "OPENAI_API_KEY": PROXY_TOKEN_PLACEHOLDER });
    write_json_file(&auth_path, &original_auth).expect("seed takeover auth");
    let auth_snapshot = CodexAuthFileSnapshot::capture().expect("capture takeover auth");

    let catalog_path = crate::codex_config::get_codex_model_catalog_path();
    let original_catalog = json!({ "models": ["old"] });
    write_json_file(&catalog_path, &original_catalog).expect("seed catalog");

    let config_path = crate::codex_config::get_codex_config_path();
    std::fs::create_dir(&config_path).expect("make config target unwritable as a file");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db);
    let error = service
        .write_codex_live_verbatim_with_auth_guard(
            &json!({
                "auth": { "OPENAI_API_KEY": "restored-key" },
                "config": "model = \"model-a\"\n",
                "modelCatalog": { "models": [{ "model": "model-a" }] }
            }),
            Some(&auth_snapshot),
        )
        .expect_err("config write must fail");

    assert!(error.contains("config"));
    let auth: Value = read_json_file(&auth_path).expect("read rolled-back auth");
    assert_eq!(auth, original_auth);
    let catalog: Value = read_json_file(&catalog_path).expect("read rolled-back catalog");
    assert_eq!(catalog, original_catalog);
}

/// Live auth.json can advance through Codex login/token refresh or a managed
/// account switch. That state is newer than the takeover-start snapshot, so
/// even an official-shape backup must not roll live tokens back. The auth
/// check must not depend on config.toml parsing.
#[tokio::test]
#[serial]
async fn restore_rejects_corrupt_codex_config_without_rolling_back_live_oauth() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db.clone());

    db.save_live_backup(
        "codex",
        &serde_json::to_string(&json!({
            "auth": {
                "auth_mode": "chatgpt",
                "OPENAI_API_KEY": null,
                "tokens": { "refresh_token": "backup-rt" }
            },
            "config": "model_provider = \"any\"\n"
        }))
        .expect("serialize backup"),
    )
    .await
    .expect("seed live backup");

    crate::codex_config::write_codex_live_atomic(
        &json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": { "refresh_token": "live-rt" }
        }),
        Some("model_provider = \"any\"\n"),
    )
    .expect("seed live codex files");
    crate::config::write_text_file(
        &crate::codex_config::get_codex_config_path(),
        "model_provider = [",
    )
    .expect("corrupt live config after writing valid auth");

    service
        .restore_live_config_for_app_with_fallback(&AppType::Codex)
        .await
        .expect_err("an externally corrupted config must retain its backup and native login");
    assert!(db.get_live_backup("codex").await.unwrap().is_some());
    assert_eq!(
        std::fs::read_to_string(crate::codex_config::get_codex_config_path()).unwrap(),
        "model_provider = ["
    );

    let live = json!({"auth": read_json_file::<Value>(&crate::codex_config::get_codex_auth_path()).unwrap()});
    assert_eq!(
        live.get("auth")
            .and_then(|auth| auth.get("tokens"))
            .and_then(|t| t.get("refresh_token"))
            .and_then(|v| v.as_str()),
        Some("live-rt"),
        "restore must not roll live tokens back to the takeover-start snapshot"
    );
}

/// Regression for #6277 with the metadata-residue backup shape: an
/// `OPENAI_API_KEY` accompanied by `last_refresh` / `tokens.account_id`
/// is NOT a login and must not be restored over a real live login.
#[tokio::test]
#[serial]
async fn restore_keeps_codex_oauth_login_when_backup_key_carries_metadata_residue() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db.clone());

    db.save_live_backup(
        "codex",
        &serde_json::to_string(&json!({
            "auth": {
                "OPENAI_API_KEY": "sk-third-party",
                "last_refresh": "2026-08-01T00:00:00Z",
                "tokens": { "account_id": "acc" }
            },
            "config": r#"model_provider = "any"

[model_providers.any]
base_url = "https://third.example/v1"
"#
        }))
        .expect("serialize backup"),
    )
    .await
    .expect("seed live backup");

    crate::codex_config::write_codex_live_atomic(
        &json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": { "refresh_token": "rt" }
        }),
        Some("model_provider = \"any\"\n"),
    )
    .expect("seed live codex files");

    seed_codex_backup_takeover_receipt(&service).await;

    service
        .restore_live_config_for_app_with_fallback(&AppType::Codex)
        .await
        .expect("restore codex");

    let live = service.read_codex_live().expect("read live");
    assert_eq!(
        live.get("auth")
            .and_then(|auth| auth.get("tokens"))
            .and_then(|t| t.get("refresh_token"))
            .and_then(|v| v.as_str()),
        Some("rt"),
        "metadata residue must not shield the backup API key from demotion"
    );
    assert!(
        live.get("config")
            .and_then(|v| v.as_str())
            .is_some_and(|cfg| cfg.contains("sk-third-party")),
        "backup API key must still be demoted into config.toml"
    );
}

/// Metadata residue is not a login, but remains outside proxy ownership.
/// Restore the backed-up API key into config.toml without rewriting it.
#[tokio::test]
#[serial]
async fn restore_projects_codex_backup_key_preserving_native_metadata_residue() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db.clone());

    db.save_live_backup(
        "codex",
        &serde_json::to_string(&json!({
            "auth": { "OPENAI_API_KEY": "sk-restored" },
            "config": "model_provider = \"any\"\n"
        }))
        .expect("serialize backup"),
    )
    .await
    .expect("seed live backup");

    crate::codex_config::write_codex_live_atomic(
        &json!({
            "OPENAI_API_KEY": "sk-stale",
            "last_refresh": "2026-08-01T00:00:00Z",
            "tokens": { "account_id": "acc" }
        }),
        Some("model_provider = \"any\"\n"),
    )
    .expect("seed live codex files");

    seed_codex_backup_takeover_receipt(&service).await;

    service
        .restore_live_config_for_app_with_fallback(&AppType::Codex)
        .await
        .expect("restore codex");

    let live = service.read_codex_live().expect("read live");
    assert_eq!(
        live.get("auth")
            .and_then(|auth| auth.get("OPENAI_API_KEY"))
            .and_then(|v| v.as_str()),
        Some("sk-stale"),
        "native auth remains user-owned even when it only carries metadata"
    );
    assert!(live["config"].as_str().unwrap().contains("sk-restored"));
}

/// The simple restore path (`restore_live_config_for_app_inner`, used by
/// takeover rebuild and takeover-failure rollback) must apply the same
/// OAuth-login protection as the with_fallback path.
#[tokio::test]
#[serial]
async fn simple_restore_path_keeps_codex_oauth_login() {
    let _home = TempHome::new();
    crate::settings::reload_settings().expect("reload settings");

    let db = Arc::new(Database::memory().expect("init db"));
    let service = ProxyService::new(db.clone());

    db.save_live_backup(
        "codex",
        &serde_json::to_string(&json!({
            "auth": { "OPENAI_API_KEY": "sk-third-party" },
            "config": "model_provider = \"any\"\n"
        }))
        .expect("serialize backup"),
    )
    .await
    .expect("seed live backup");

    crate::codex_config::write_codex_live_atomic(
        &json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": { "refresh_token": "rt" }
        }),
        Some("model_provider = \"any\"\n"),
    )
    .expect("seed live codex files");

    seed_codex_backup_takeover_receipt(&service).await;

    service
        .restore_live_config_for_app_inner(&AppType::Codex)
        .await
        .expect("restore codex via simple path");

    let live = service.read_codex_live().expect("read live");
    assert_eq!(
        live.get("auth")
            .and_then(|auth| auth.get("tokens"))
            .and_then(|t| t.get("refresh_token"))
            .and_then(|v| v.as_str()),
        Some("rt"),
        "takeover rebuild / rollback restore must not wipe the ChatGPT login"
    );
    assert!(
        live.get("config")
            .and_then(|v| v.as_str())
            .is_some_and(|cfg| cfg.contains("sk-third-party")),
        "backup API key must be demoted into config.toml on the simple path too"
    );
}
