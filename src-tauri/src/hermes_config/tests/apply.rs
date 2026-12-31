#![cfg(test)]
use super::*;

#[test]
#[serial]
fn provider_models_roundtrip_array_dict_array_preserves_order() {
    with_test_home(|| {
        let input = serde_json::json!({
            "base_url": "https://api.example.com/v1",
            "api_key": "sk-test",
            "models": [
                { "id": "first", "context_length": 1 },
                { "id": "second", "context_length": 2 },
                { "id": "third", "context_length": 3 },
            ]
        });
        set_provider("order", input).unwrap();

        let providers = get_providers().unwrap();
        let provider = providers.get("order").unwrap();
        let models = provider.get("models").and_then(|v| v.as_array()).unwrap();
        let ids: Vec<&str> = models
            .iter()
            .map(|m| m.get("id").and_then(|v| v.as_str()).unwrap())
            .collect();
        assert_eq!(ids, vec!["first", "second", "third"]);
        assert_eq!(models[0].get("context_length").unwrap(), 1);
    });
}

#[test]
#[serial]
fn provider_without_models_is_unaffected() {
    with_test_home(|| {
        let input = serde_json::json!({
            "base_url": "https://api.example.com/v1",
            "api_key": "sk-test"
        });
        set_provider("simple", input).unwrap();
        let providers = get_providers().unwrap();
        let provider = providers.get("simple").unwrap();
        assert!(provider.get("models").is_none());
        assert!(
            provider.get("model").is_none(),
            "singular `model:` should not appear when no models are declared"
        );
    });
}

// ---- apply_switch_defaults ----

#[test]
#[serial]
fn apply_switch_defaults_sets_default_and_provider() {
    with_test_home(|| {
        let settings = serde_json::json!({
            "base_url": "https://api.example.com/v1",
            "models": [
                { "id": "primary-model", "context_length": 200000 },
                { "id": "fallback", "context_length": 100000 },
            ]
        });
        apply_switch_defaults("demo", &settings).unwrap();

        let model = get_model_config().unwrap().unwrap();
        assert_eq!(model.default.as_deref(), Some("primary-model"));
        assert_eq!(model.provider.as_deref(), Some("demo"));
    });
}

#[test]
#[serial]
fn apply_switch_defaults_preserves_user_context_length() {
    with_test_home(|| {
        // User previously set a custom context_length via the Model panel.
        let initial = HermesModelConfig {
            default: Some("old-model".to_string()),
            provider: Some("old-provider".to_string()),
            base_url: Some("https://user-override.example.com".to_string()),
            context_length: Some(131072),
            max_tokens: Some(16384),
            extra: HashMap::new(),
        };
        set_model_config(&initial).unwrap();

        let settings = serde_json::json!({
            "models": [{ "id": "new-model" }]
        });
        apply_switch_defaults("new-provider", &settings).unwrap();

        let model = get_model_config().unwrap().unwrap();
        assert_eq!(model.default.as_deref(), Some("new-model"));
        assert_eq!(model.provider.as_deref(), Some("new-provider"));
        // User-customized fields must survive the switch.
        assert_eq!(
            model.base_url.as_deref(),
            Some("https://user-override.example.com")
        );
        assert_eq!(model.context_length, Some(131072));
        assert_eq!(model.max_tokens, Some(16384));
    });
}

#[test]
#[serial]
fn apply_switch_defaults_updates_provider_even_without_models() {
    with_test_home(|| {
        // Seed an existing `model:` section — the user was already running
        // some provider before this switch.
        let initial = HermesModelConfig {
            default: Some("legacy-default".to_string()),
            provider: Some("legacy-provider".to_string()),
            ..Default::default()
        };
        set_model_config(&initial).unwrap();

        // New provider has no `models` list — previously this would no-op
        // and leave `model.provider` pointing at the legacy provider,
        // causing "switch succeeds but has no effect" bug.
        let settings = serde_json::json!({
            "base_url": "https://api.example.com/v1"
        });
        apply_switch_defaults("bare", &settings).unwrap();

        let model = get_model_config().unwrap().unwrap();
        assert_eq!(model.provider.as_deref(), Some("bare"));
        assert_eq!(model.default.as_deref(), Some("legacy-default"));
    });
}

#[test]
#[serial]
fn apply_switch_defaults_keeps_old_default_when_first_model_id_is_blank() {
    with_test_home(|| {
        let initial = HermesModelConfig {
            default: Some("prev-default".to_string()),
            provider: Some("prev-provider".to_string()),
            ..Default::default()
        };
        set_model_config(&initial).unwrap();

        let settings = serde_json::json!({
            "models": [{ "id": "   " }, { "id": "real" }]
        });
        apply_switch_defaults("edge", &settings).unwrap();

        let model = get_model_config().unwrap().unwrap();
        // Provider always updates.
        assert_eq!(model.provider.as_deref(), Some("edge"));
        // First entry's id is whitespace-only → blank → fall back to old default
        // (we intentionally don't scan past the first entry for a default).
        assert_eq!(model.default.as_deref(), Some("prev-default"));
    });
}

// ---- memory file tests ----

#[test]
#[serial]
fn read_memory_returns_empty_when_file_missing() {
    with_test_home(|| {
        let memory = read_memory(MemoryKind::Memory).unwrap();
        let user = read_memory(MemoryKind::User).unwrap();
        assert!(memory.is_empty());
        assert!(user.is_empty());
    });
}

#[test]
#[serial]
fn write_then_read_memory_round_trip() {
    with_test_home(|| {
        let blob = "> note\n§\nfirst entry\n§\nsecond entry\n";
        write_memory(MemoryKind::Memory, blob).unwrap();
        assert_eq!(read_memory(MemoryKind::Memory).unwrap(), blob);

        // Writing USER.md doesn't clobber MEMORY.md.
        write_memory(MemoryKind::User, "user profile").unwrap();
        assert_eq!(read_memory(MemoryKind::Memory).unwrap(), blob);
        assert_eq!(read_memory(MemoryKind::User).unwrap(), "user profile");
    });
}

#[test]
#[serial]
fn memory_limits_fall_back_to_defaults_when_config_missing() {
    with_test_home(|| {
        let limits = read_memory_limits().unwrap();
        let defaults = HermesMemoryLimits::default();
        assert_eq!(limits.memory, defaults.memory);
        assert_eq!(limits.user, defaults.user);
        assert_eq!(limits.memory_enabled, defaults.memory_enabled);
        assert_eq!(limits.user_enabled, defaults.user_enabled);
    });
}

#[test]
#[serial]
fn set_memory_enabled_preserves_other_fields() {
    // Flipping one toggle must preserve character budgets and external
    // provider settings the user configured via Hermes Web UI — otherwise
    // a FyAgent toggle would silently wipe those fields.
    with_test_home(|| {
        let yaml = "\
memory:
  memory_char_limit: 4096
  user_char_limit: 2048
  memory_enabled: true
  user_profile_enabled: true
  provider: mem0
";
        let config_path = get_hermes_config_path();
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        fs::write(&config_path, yaml).unwrap();

        set_memory_enabled(MemoryKind::Memory, false).unwrap();

        let limits = read_memory_limits().unwrap();
        assert!(!limits.memory_enabled, "toggle applied");
        assert!(limits.user_enabled, "unrelated toggle untouched");
        assert_eq!(limits.memory, 4096, "budgets preserved");
        assert_eq!(limits.user, 2048);

        // Verify the external provider field survived the section replacement.
        let config = read_hermes_config().unwrap();
        let provider = config
            .get("memory")
            .and_then(|v| v.get("provider"))
            .and_then(|v| v.as_str());
        assert_eq!(provider, Some("mem0"));
    });
}

#[test]
#[serial]
fn memory_limits_read_from_config_yaml() {
    with_test_home(|| {
        let yaml = "\
memory:
  memory_char_limit: 4096
  user_char_limit: 2048
  memory_enabled: false
  user_profile_enabled: true
";
        let config_path = get_hermes_config_path();
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        fs::write(&config_path, yaml).unwrap();

        let limits = read_memory_limits().unwrap();
        assert_eq!(limits.memory, 4096);
        assert_eq!(limits.user, 2048);
        assert!(!limits.memory_enabled);
        assert!(limits.user_enabled);
    });
}

#[test]
#[serial]
fn memory_limits_ignore_top_level_keys() {
    // Regression guard: Hermes nests memory settings under `memory:`, so
    // identically-named keys at the top level must be ignored rather than
    // silently consumed.
    with_test_home(|| {
        let yaml = "\
memory_char_limit: 9999
user_char_limit: 9999
memory_enabled: false
user_profile_enabled: false
";
        let config_path = get_hermes_config_path();
        fs::create_dir_all(config_path.parent().unwrap()).unwrap();
        fs::write(&config_path, yaml).unwrap();

        let limits = read_memory_limits().unwrap();
        let defaults = HermesMemoryLimits::default();
        assert_eq!(limits.memory, defaults.memory);
        assert_eq!(limits.user, defaults.user);
        assert_eq!(limits.memory_enabled, defaults.memory_enabled);
        assert_eq!(limits.user_enabled, defaults.user_enabled);
    });
}

#[test]
fn memory_kind_deserializes_from_lowercase_strings() {
    let memory: MemoryKind = serde_json::from_str("\"memory\"").unwrap();
    let user: MemoryKind = serde_json::from_str("\"user\"").unwrap();
    assert_eq!(memory, MemoryKind::Memory);
    assert_eq!(user, MemoryKind::User);
    assert!(serde_json::from_str::<MemoryKind>("\"bogus\"").is_err());
}

// ---- get_hermes_dir resolution (platform default + HERMES_HOME) ----

#[cfg(target_os = "macos")]
#[test]
#[serial]
fn hermes_home_env_takes_precedence_over_platform_default() {
    with_test_home(|| {
        // Clear any settings override so resolution reaches the HERMES_HOME branch.
        let mut s = crate::settings::get_settings();
        s.hermes_config_dir = None;
        crate::settings::update_settings(s).unwrap();

        let old = std::env::var_os("HERMES_HOME");
        let custom = std::env::temp_dir().join("ccs-hermes-home-precedence");
        std::env::set_var("HERMES_HOME", &custom);

        let dir = get_hermes_dir();

        match old {
            Some(v) => std::env::set_var("HERMES_HOME", v),
            None => std::env::remove_var("HERMES_HOME"),
        }

        assert_eq!(
            dir, custom,
            "HERMES_HOME should take precedence over the platform default, got {dir:?}"
        );
    });
}

#[cfg(target_os = "windows")]
#[test]
#[serial]
fn hermes_home_env_cannot_override_frozen_user_default() {
    with_test_home(|| {
        let mut settings = crate::settings::get_settings();
        settings.hermes_config_dir = None;
        crate::settings::update_settings(settings).unwrap();

        std::env::set_var("HERMES_HOME", r"C:\Users\Bob\hermes");
        assert_eq!(get_hermes_dir(), default_hermes_dir());
        std::env::remove_var("HERMES_HOME");
    });
}

#[test]
#[serial]
fn settings_override_takes_precedence_over_hermes_home() {
    with_test_home(|| {
        let custom = tempfile::tempdir().unwrap();
        let custom_path = custom.path().to_path_buf();

        let mut s = crate::settings::get_settings();
        s.hermes_config_dir = Some(custom_path.to_string_lossy().to_string());
        crate::settings::update_settings(s).unwrap();

        let old = std::env::var_os("HERMES_HOME");
        std::env::set_var("HERMES_HOME", "/tmp/should-be-ignored");

        let dir = get_hermes_dir();

        match old {
            Some(v) => std::env::set_var("HERMES_HOME", v),
            None => std::env::remove_var("HERMES_HOME"),
        }
        let mut s = crate::settings::get_settings();
        s.hermes_config_dir = None;
        crate::settings::update_settings(s).unwrap();

        assert_eq!(
            dir, custom_path,
            "settings override should win over HERMES_HOME, got {dir:?}"
        );
    });
}

#[test]
#[serial]
fn blank_hermes_home_falls_through_to_platform_default() {
    with_test_home(|| {
        let mut s = crate::settings::get_settings();
        s.hermes_config_dir = None;
        crate::settings::update_settings(s).unwrap();

        let old = std::env::var_os("HERMES_HOME");
        std::env::set_var("HERMES_HOME", "   ");

        let dir = get_hermes_dir();

        match old {
            Some(v) => std::env::set_var("HERMES_HOME", v),
            None => std::env::remove_var("HERMES_HOME"),
        }

        // Blank HERMES_HOME is ignored (matches Hermes' `.strip()` non-empty check),
        // so resolution must reach the platform default, never the literal blank path.
        assert_ne!(dir, PathBuf::from("   "));
        assert_eq!(dir, default_hermes_dir());
    });
}

#[test]
#[serial]
fn default_hermes_dir_without_override_is_platform_correct() {
    with_test_home(|| {
        let mut s = crate::settings::get_settings();
        s.hermes_config_dir = None;
        crate::settings::update_settings(s).unwrap();

        let old = std::env::var_os("HERMES_HOME");
        std::env::remove_var("HERMES_HOME");

        let dir = get_hermes_dir();

        if let Some(v) = old {
            std::env::set_var("HERMES_HOME", v);
        }

        #[cfg(target_os = "windows")]
        assert!(
            dir.ends_with("hermes") && dir.to_string_lossy().to_lowercase().contains("local"),
            "Windows default should be %LOCALAPPDATA%\\hermes, got {dir:?}"
        );
        #[cfg(target_os = "macos")]
        assert!(
            dir.ends_with(".hermes"),
            "macOS default should be ~/.hermes, got {dir:?}"
        );
    });
}

#[test]
fn windows_local_hermes_dir_uses_localappdata_when_set() {
    let local = std::ffi::OsString::from("C:\\Users\\tester\\AppData\\Local");
    let home = Path::new("C:\\Users\\tester");
    // Uses LOCALAPPDATA (ignoring home) and appends `hermes`. Build the expected
    // path with `join` so the separator matches the host OS.
    assert_eq!(
        windows_local_hermes_dir(Some(local.as_os_str()), home),
        PathBuf::from(&local).join("hermes"),
    );
}

#[test]
fn windows_local_hermes_dir_falls_back_to_home_when_localappdata_missing_or_empty() {
    let home = Path::new("C:\\Users\\tester");
    let expected = home.join("AppData").join("Local").join("hermes");
    assert_eq!(windows_local_hermes_dir(None, home), expected);
    let empty = std::ffi::OsString::from("");
    assert_eq!(
        windows_local_hermes_dir(Some(empty.as_os_str()), home),
        expected,
    );
}

#[test]
fn windows_local_hermes_dir_trims_localappdata() {
    // Mirror Hermes' `os.environ.get("LOCALAPPDATA", "").strip()`.
    let home = Path::new("C:\\Users\\tester");
    // Whitespace-only -> treated as unset, fall back to <home>\AppData\Local.
    let blank = std::ffi::OsString::from("   ");
    assert_eq!(
        windows_local_hermes_dir(Some(blank.as_os_str()), home),
        home.join("AppData").join("Local").join("hermes"),
    );
    // Padded value -> trimmed before use.
    let padded = std::ffi::OsString::from("  C:\\Custom\\Local  ");
    assert_eq!(
        windows_local_hermes_dir(Some(padded.as_os_str()), home),
        PathBuf::from("C:\\Custom\\Local").join("hermes"),
    );
}

#[test]
#[serial]
fn with_test_home_neutralizes_hermes_env_vars() {
    // An ambient HERMES_HOME / LOCALAPPDATA (e.g. set by a Hermes install)
    // must not leak into the test home — otherwise other tests in this
    // module would read/write a real Hermes config via get_hermes_config_path().
    let saved_hh = std::env::var_os("HERMES_HOME");
    let saved_la = std::env::var_os("LOCALAPPDATA");
    std::env::set_var("HERMES_HOME", "/ambient/hermes-home");
    std::env::set_var("LOCALAPPDATA", "/ambient/local-appdata");

    let inside = with_test_home(|| {
        (
            std::env::var_os("HERMES_HOME"),
            std::env::var_os("LOCALAPPDATA"),
        )
    });

    match saved_hh {
        Some(v) => std::env::set_var("HERMES_HOME", v),
        None => std::env::remove_var("HERMES_HOME"),
    }
    match saved_la {
        Some(v) => std::env::set_var("LOCALAPPDATA", v),
        None => std::env::remove_var("LOCALAPPDATA"),
    }

    assert_eq!(
        inside.0, None,
        "with_test_home must clear ambient HERMES_HOME"
    );
    assert_eq!(
        inside.1, None,
        "with_test_home must clear ambient LOCALAPPDATA"
    );
}
