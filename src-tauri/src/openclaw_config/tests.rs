#![cfg(test)]
use super::*;
use serial_test::serial;
use std::sync::{Mutex, OnceLock};

#[test]
#[serial]
fn config_reliability_typed_provider_preserves_opaque_api_key_and_null() {
    with_test_paths("{models:{providers:{}}}", |_| {
        for key in [
            json!("FIXTURE-KEY"),
            json!({"source":"env","id":"FIXTURE_ENV"}),
            json!({"unknown":{"token":"FIXTURE-SECRET"}}),
            Value::Null,
        ] {
            let config =
                json!({"apiKey":key, "models":[{"id":"m", "extra":true}], "vendor": {"keep":true}});
            set_provider("fixture", config.clone()).unwrap();
            let typed: OpenClawProviderConfig =
                serde_json::from_value(get_providers().unwrap()["fixture"].clone()).unwrap();
            assert!(!format!("{typed:?}").contains("FIXTURE"));
            set_provider("fixture", serde_json::to_value(typed).unwrap()).unwrap();
            assert_eq!(get_providers().unwrap()["fixture"], config);
        }
    });
}

fn test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

fn with_test_paths<T>(source: &str, test: impl FnOnce(&Path) -> T) -> T {
    let _guard = test_guard();
    let temp = tempfile::tempdir().unwrap();
    let openclaw_dir = temp.path().join(".openclaw");
    fs::create_dir_all(&openclaw_dir).unwrap();
    let config_path = openclaw_dir.join("openclaw.json");
    fs::write(&config_path, source).unwrap();
    let old_test_home = std::env::var_os("FYAGENT_TEST_HOME");
    let old_home = std::env::var_os("HOME");
    std::env::set_var("FYAGENT_TEST_HOME", temp.path());
    std::env::set_var("HOME", temp.path());
    let result = test(&config_path);
    match old_test_home {
        Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
        None => std::env::remove_var("FYAGENT_TEST_HOME"),
    }
    match old_home {
        Some(value) => std::env::set_var("HOME", value),
        None => std::env::remove_var("HOME"),
    }
    result
}

#[test]
fn scan_health_detects_known_openclaw_issues() {
    let config = json!({
        "tools": { "profile": "default" },
        "agents": { "defaults": { "timeout": 30 } },
        "env": { "vars": "[object Object]", "shellEnv": "oops" }
    });

    let warnings = scan_openclaw_health_from_value(&config);
    let codes = warnings
        .into_iter()
        .map(|warning| warning.code)
        .collect::<Vec<_>>();
    assert!(codes.contains(&"invalid_tools_profile".to_string()));
    assert!(codes.contains(&"legacy_agents_timeout".to_string()));
    assert!(codes.contains(&"stringified_env_vars".to_string()));
    assert!(codes.contains(&"stringified_env_shell_env".to_string()));
}

#[test]
#[serial]
fn default_model_write_preserves_top_level_comments() {
    let source = r#"{
  // top-level comment
  models: {
    mode: 'merge',
    providers: {},
  },
}
"#;

    with_test_paths(source, |_| {
        let outcome = set_default_model(&OpenClawDefaultModel {
            primary: "provider/model".to_string(),
            fallbacks: Vec::new(),
            extra: HashMap::new(),
        })
        .unwrap();

        assert!(outcome.backup_path.is_some());

        let written = fs::read_to_string(get_openclaw_config_path()).unwrap();
        assert!(written.contains("// top-level comment"));
        assert!(written.contains("agents: {"));
        assert!(written.contains("provider/model"));
    });
}

#[test]
#[serial]
fn default_model_noop_write_skips_backup() {
    let source = r#"{
  models: {
    mode: 'merge',
    providers: {},
  },
}
"#;

    with_test_paths(source, |_| {
        let model = OpenClawDefaultModel {
            primary: "provider/model".to_string(),
            fallbacks: vec!["provider/fallback".to_string()],
            extra: HashMap::new(),
        };

        let first_outcome = set_default_model(&model).unwrap();
        assert!(first_outcome.backup_path.is_some());

        let first_written = fs::read_to_string(get_openclaw_config_path()).unwrap();
        let backup_dir = get_app_config_dir().join("backups").join("openclaw");
        let backup_count = fs::read_dir(&backup_dir).unwrap().count();
        assert_eq!(backup_count, 1);

        let second_outcome = set_default_model(&model).unwrap();
        assert!(second_outcome.backup_path.is_none());

        let second_written = fs::read_to_string(get_openclaw_config_path()).unwrap();
        assert_eq!(second_written, first_written);
        assert_eq!(fs::read_dir(&backup_dir).unwrap().count(), backup_count);
    });
}

#[test]
#[serial]
fn save_detects_external_conflict() {
    let source = r#"{
  models: {
    mode: 'merge',
    providers: {},
  },
}
"#;

    with_test_paths(source, |config_path| {
        let mut document = OpenClawConfigDocument::load().unwrap();
        document
            .set_root_section("env", &json!({ "TOKEN": "value" }))
            .unwrap();

        fs::write(config_path, "{ changedExternally: true }\n").unwrap();
        let err = document.save().unwrap_err();
        assert!(err.to_string().contains("OpenClaw config changed on disk"));
    });
}

#[test]
#[serial]
fn remove_last_provider_writes_empty_providers_without_panic() {
    let source = r#"{
  models: {
    mode: 'merge',
    providers: {
      '1-copy': {
        api: 'anthropic-messages',
      },
    },
  },
}
"#;

    with_test_paths(source, |_| {
        let outcome = remove_provider("1-copy").unwrap();
        assert!(outcome.backup_path.is_some());

        let config = read_openclaw_config().unwrap();
        let providers = config
            .get("models")
            .and_then(|models| models.get("providers"))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();

        assert!(providers.is_empty());

        let written = fs::read_to_string(get_openclaw_config_path()).unwrap();
        assert!(written.contains("\"providers\": {}"));
    });
}
