#![cfg(test)]
use super::*;

#[test]
#[cfg(target_os = "macos")]
#[serial]
fn state_db_paths_include_codex_sqlite_home_env() {
    let dir = tempdir().expect("tempdir");
    let codex_dir = dir.path().join(".codex");
    let sqlite_home = dir.path().join("sqlite-home");
    let _guard = EnvVarGuard::set("CODEX_SQLITE_HOME", &sqlite_home);

    let paths = codex_state_db_paths(&codex_dir, "");

    assert_eq!(
        paths,
        vec![
            codex_dir.join(CODEX_STATE_DB_FILENAME),
            sqlite_home.join(CODEX_STATE_DB_FILENAME),
        ]
    );
}

#[test]
#[cfg(target_os = "windows")]
#[serial]
fn state_db_paths_ignore_elevated_process_sqlite_home_env() {
    let dir = tempdir().expect("tempdir");
    let codex_dir = dir.path().join(".codex");
    let process_sqlite_home = dir.path().join("process-sqlite-home");
    let _guard = EnvVarGuard::set("CODEX_SQLITE_HOME", &process_sqlite_home);

    let paths = codex_state_db_paths(&codex_dir, "");

    assert_eq!(paths, vec![codex_dir.join(CODEX_STATE_DB_FILENAME)]);
}

#[test]
#[serial]
fn config_sqlite_home_takes_precedence_over_codex_sqlite_home_env() {
    let dir = tempdir().expect("tempdir");
    let codex_dir = dir.path().join(".codex");
    let env_sqlite_home = dir.path().join("env-sqlite-home");
    let config_sqlite_home = dir.path().join("config-sqlite-home");
    let _guard = EnvVarGuard::set("CODEX_SQLITE_HOME", &env_sqlite_home);
    // TOML 字面量字符串(单引号)：Windows 路径含反斜杠，basic string 会解析失败。
    let config_text = format!("sqlite_home = '{}'\n", config_sqlite_home.display());

    let paths = codex_state_db_paths(&codex_dir, &config_text);

    assert_eq!(
        paths,
        vec![
            codex_dir.join(CODEX_STATE_DB_FILENAME),
            config_sqlite_home.join(CODEX_STATE_DB_FILENAME),
        ]
    );
}

#[test]
fn collects_third_party_provider_ids_from_codex_providers() {
    let db = Database::memory().expect("memory db");
    let third_party = Provider::with_id(
        "rightcode".to_string(),
        "RightCode".to_string(),
        serde_json::json!({
            "auth": {},
            "config": "model_provider = \"aihubmix\"\n\n[model_providers.aihubmix]\nname = \"AIHubMix\"\nbase_url = \"https://example.com/v1\""
        }),
        None,
    );
    let mut official = Provider::with_id(
        "codex-official".to_string(),
        "OpenAI Official".to_string(),
        serde_json::json!({"auth": {}, "config": "model_provider = \"openai\""}),
        None,
    );
    official.category = Some("official".to_string());

    db.save_provider("codex", &third_party)
        .expect("save third-party");
    db.save_provider("codex", &official).expect("save official");

    let ids = collect_source_model_provider_ids(&db).expect("collect ids");
    assert!(ids.contains("rightcode"));
    assert!(ids.contains("aihubmix"));
    assert!(!ids.contains("openai"));
    assert!(!ids.contains("codex-official"));
}

#[test]
fn skips_unknown_provider_model_provider_id_from_existing_config() {
    let db = Database::memory().expect("memory db");
    let mut provider = Provider::with_id(
        "manual-aggregator".to_string(),
        "Manual Aggregator".to_string(),
        serde_json::json!({
            "auth": {},
            "config": "model_provider = \"my-private-relay\"\n\n[model_providers.my-private-relay]\nname = \"Manual Relay\"\nbase_url = \"http://localhost:8080/v1\""
        }),
        None,
    );
    provider.category = Some("aggregator".to_string());

    db.save_provider("codex", &provider).expect("save provider");

    let ids = collect_source_model_provider_ids(&db).expect("collect ids");
    assert!(!ids.contains("my-private-relay"));
}

#[test]
fn skips_undefined_provider_model_provider_id_from_existing_config() {
    let db = Database::memory().expect("memory db");
    let mut provider = Provider::with_id(
        "manual-aggregator".to_string(),
        "Manual Aggregator".to_string(),
        serde_json::json!({
            "auth": {},
            "config": "model_provider = \"my-private-relay\"\n"
        }),
        None,
    );
    provider.category = Some("aggregator".to_string());

    db.save_provider("codex", &provider).expect("save provider");

    let ids = collect_source_model_provider_ids(&db).expect("collect ids");
    assert!(!ids.contains("my-private-relay"));
}

#[test]
fn skips_unknown_profile_model_provider_id_from_existing_config() {
    let db = Database::memory().expect("memory db");
    let mut provider = Provider::with_id(
        "manual-aggregator".to_string(),
        "Manual Aggregator".to_string(),
        serde_json::json!({
            "auth": {},
            "config": r#"profile = "work"

[model_providers.my-private-relay]
name = "Manual Relay"
base_url = "http://localhost:8080/v1"

[profiles.work]
model_provider = "my-private-relay"
"#
        }),
        None,
    );
    provider.category = Some("aggregator".to_string());

    db.save_provider("codex", &provider).expect("save provider");

    let ids = collect_source_model_provider_ids(&db).expect("collect ids");
    assert!(!ids.contains("my-private-relay"));
}

#[test]
fn collects_known_legacy_provider_id_from_normalized_preset_config() {
    let db = Database::memory().expect("memory db");
    let mut provider = Provider::with_id(
        "generated-uuid".to_string(),
        "AIHubMix".to_string(),
        serde_json::json!({
            "auth": {},
            "config": "model_provider = \"custom\"\n\n[model_providers.custom]\nname = \"AIHubMix\"\nbase_url = \"https://aihubmix.example/v1\""
        }),
        None,
    );
    provider.category = Some("aggregator".to_string());

    db.save_provider("codex", &provider).expect("save provider");

    let ids = collect_source_model_provider_ids(&db).expect("collect ids");
    assert!(ids.contains("aihubmix"));
    assert!(!ids.contains("generated-uuid"));
}

#[test]
fn migrates_stored_provider_template_to_custom() {
    let db = Database::memory().expect("memory db");
    let provider = Provider::with_id(
        "legacy".to_string(),
        "Legacy Stable".to_string(),
        serde_json::json!({
            "auth": {},
            "config": r#"model_provider = "aihubmix"
model = "gpt-5.4"
profile = "work"

[model_providers.aihubmix]
name = "AIHubMix"
base_url = "https://aihubmix.example/v1"
wire_api = "responses"

[profiles.work]
model_provider = "aihubmix"
model = "gpt-5.4"
"#
        }),
        None,
    );
    db.save_provider("codex", &provider).expect("save provider");

    let (outcome, backup_dir) = migrate_provider_templates_for_test(&db);
    assert_eq!(outcome.migrated_provider_ids, vec!["legacy".to_string()]);

    let saved = db
        .get_provider_by_id("legacy", "codex")
        .expect("get provider")
        .expect("provider exists");
    let config_text = saved
        .settings_config
        .get("config")
        .and_then(Value::as_str)
        .expect("config text");
    let parsed: toml::Value = toml::from_str(config_text).expect("parse config");

    assert_eq!(
        parsed
            .get("model_provider")
            .and_then(|value| value.as_str()),
        Some("custom")
    );
    assert!(parsed
        .get("model_providers")
        .and_then(|value| value.get("aihubmix"))
        .is_none());
    assert_eq!(
        parsed
            .get("model_providers")
            .and_then(|value| value.get("custom"))
            .and_then(|value| value.get("base_url"))
            .and_then(|value| value.as_str()),
        Some("https://aihubmix.example/v1")
    );
    assert_eq!(
        parsed
            .get("profiles")
            .and_then(|value| value.get("work"))
            .and_then(|value| value.get("model_provider"))
            .and_then(|value| value.as_str()),
        Some("custom")
    );

    let backups: Vec<_> = fs::read_dir(backup_dir.path().join("providers"))
        .expect("provider backups")
        .flatten()
        .collect();
    assert_eq!(backups.len(), 1);
    let backup_text = fs::read_to_string(backups[0].path()).expect("read provider backup");
    assert!(backup_text.contains(r#""providerId": "legacy""#));
    assert!(backup_text.contains(r#"model_provider = \"aihubmix\""#));

    let (second, _second_backup_dir) = migrate_provider_templates_for_test(&db);
    assert!(second.migrated_provider_ids.is_empty());
}

#[test]
fn skips_unknown_stored_provider_template() {
    let db = Database::memory().expect("memory db");
    let provider = Provider::with_id(
        "manual".to_string(),
        "Manual Relay".to_string(),
        serde_json::json!({
            "auth": {},
            "config": r#"model_provider = "my-private-relay"

[model_providers.my-private-relay]
name = "Manual Relay"
base_url = "http://localhost:8080/v1"
"#
        }),
        None,
    );
    db.save_provider("codex", &provider).expect("save provider");

    let (outcome, _backup_dir) = migrate_provider_templates_for_test(&db);
    assert!(outcome.migrated_provider_ids.is_empty());

    let saved = db
        .get_provider_by_id("manual", "codex")
        .expect("get provider")
        .expect("provider exists");
    let config_text = saved
        .settings_config
        .get("config")
        .and_then(Value::as_str)
        .expect("config text");
    let parsed: toml::Value = toml::from_str(config_text).expect("parse config");

    assert_eq!(
        parsed
            .get("model_provider")
            .and_then(|value| value.as_str()),
        Some("my-private-relay")
    );
    assert_eq!(
        parsed
            .get("model_providers")
            .and_then(|value| value.get("my-private-relay"))
            .and_then(|value| value.get("base_url"))
            .and_then(|value| value.as_str()),
        Some("http://localhost:8080/v1")
    );
}

#[test]
fn skips_reserved_key_in_non_official_stored_provider_template() {
    let db = Database::memory().expect("memory db");
    let provider = Provider::with_id(
        "custom-openai".to_string(),
        "Custom OpenAI".to_string(),
        serde_json::json!({
            "auth": {},
            "config": r#"model_provider = "openai"

[model_providers.openai]
name = "Custom OpenAI"
base_url = "https://proxy.example/v1"
"#
        }),
        None,
    );
    db.save_provider("codex", &provider).expect("save provider");

    let (outcome, _backup_dir) = migrate_provider_templates_for_test(&db);
    assert!(outcome.migrated_provider_ids.is_empty());

    let saved = db
        .get_provider_by_id("custom-openai", "codex")
        .expect("get provider")
        .expect("provider exists");
    let config_text = saved
        .settings_config
        .get("config")
        .and_then(Value::as_str)
        .expect("config text");
    let parsed: toml::Value = toml::from_str(config_text).expect("parse config");

    assert_eq!(
        parsed
            .get("model_provider")
            .and_then(|value| value.as_str()),
        Some("openai")
    );
    assert_eq!(
        parsed
            .get("model_providers")
            .and_then(|value| value.get("openai"))
            .and_then(|value| value.get("base_url"))
            .and_then(|value| value.as_str()),
        Some("https://proxy.example/v1")
    );
}

#[test]
fn migrates_profile_model_provider_refs_to_custom_when_top_level_is_already_custom() {
    let db = Database::memory().expect("memory db");
    let provider = Provider::with_id(
        "profiled".to_string(),
        "Profiled Relay".to_string(),
        serde_json::json!({
            "auth": {},
            "config": r#"model_provider = "custom"
profile = "work"

[model_providers.custom]
name = "Current"
base_url = "https://current.example/v1"

[model_providers.aihubmix]
name = "AIHubMix"
base_url = "https://aihubmix.example/v1"

[profiles.work]
model_provider = "aihubmix"
"#
        }),
        None,
    );
    db.save_provider("codex", &provider).expect("save provider");

    let (outcome, _backup_dir) = migrate_provider_templates_for_test(&db);
    assert_eq!(outcome.migrated_provider_ids, vec!["profiled".to_string()]);

    let saved = db
        .get_provider_by_id("profiled", "codex")
        .expect("get provider")
        .expect("provider exists");
    let config_text = saved
        .settings_config
        .get("config")
        .and_then(Value::as_str)
        .expect("config text");
    let parsed: toml::Value = toml::from_str(config_text).expect("parse config");

    assert_eq!(
        parsed
            .get("profiles")
            .and_then(|value| value.get("work"))
            .and_then(|value| value.get("model_provider"))
            .and_then(|value| value.as_str()),
        Some("custom")
    );
    assert_eq!(
        parsed
            .get("model_providers")
            .and_then(|value| value.get("custom"))
            .and_then(|value| value.get("base_url"))
            .and_then(|value| value.as_str()),
        Some("https://current.example/v1")
    );
}

#[test]
fn skips_custom_category_unknown_provider_when_created_by_fyagent() {
    let db = Database::memory().expect("memory db");
    let mut provider = Provider::with_id(
        "generated-uuid".to_string(),
        "Manual Relay".to_string(),
        serde_json::json!({
            "auth": {},
            "config": "model_provider = \"my-private-relay\"\n\n[model_providers.my-private-relay]\nname = \"Manual Relay\"\nbase_url = \"http://localhost:8080/v1\""
        }),
        None,
    );
    provider.category = Some("custom".to_string());
    provider.created_at = Some(1);

    db.save_provider("codex", &provider).expect("save provider");

    let ids = collect_source_model_provider_ids(&db).expect("collect ids");
    assert!(!ids.contains("my-private-relay"));
    assert!(!ids.contains("generated-uuid"));
}

#[test]
fn skips_custom_category_unknown_provider_model_provider_id() {
    let db = Database::memory().expect("memory db");
    let mut provider = Provider::with_id(
        "manual".to_string(),
        "Manual Relay".to_string(),
        serde_json::json!({
            "auth": {},
            "config": "model_provider = \"my-local-relay\"\n\n[model_providers.my-local-relay]\nname = \"Manual Relay\"\nbase_url = \"http://localhost:8080/v1\""
        }),
        None,
    );
    provider.category = Some("custom".to_string());

    db.save_provider("codex", &provider).expect("save provider");

    let ids = collect_source_model_provider_ids(&db).expect("collect ids");
    assert!(!ids.contains("my-local-relay"));
}
