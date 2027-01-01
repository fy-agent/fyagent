#![cfg(test)]
use super::*;
use crate::app_config::AppType;

#[test]
fn retired_cloud_configuration_roundtrips_without_interpretation() {
    let legacy = serde_json::json!({
        "webdavSync": {"enabled": true, "autoSync": true, "baseUrl": "  untouched  ", "password": "synthetic", "unknown": [1, false]},
        "s3Sync": {"enabled": true, "autoSync": true, "bucket": "  untouched  ", "secretAccessKey": "synthetic", "unknown": {"nested": 1}},
        "webdavBackup": {"unknown": "unchanged"}
    });
    let parsed = AppSettings::from_json(&legacy.to_string()).expect("legacy settings");
    let serialized = serde_json::to_value(parsed).expect("serialize settings");
    for key in ["webdavSync", "s3Sync", "webdavBackup"] {
        assert_eq!(serialized[key], legacy[key], "preserve opaque {key}");
    }
}

#[test]
fn retired_cloud_null_and_non_object_values_are_preserved() {
    for legacy in [
        serde_json::Value::Null,
        serde_json::json!([1, "old"]),
        serde_json::json!(false),
    ] {
        let value =
            serde_json::json!({"webdavSync": legacy, "s3Sync": legacy, "webdavBackup": legacy});
        let parsed = AppSettings::from_json(&value.to_string()).expect("opaque settings");
        let serialized = serde_json::to_value(parsed).expect("serialize settings");
        for key in ["webdavSync", "s3Sync", "webdavBackup"] {
            assert!(serialized.get(key).is_some());
            assert_eq!(serialized[key], value[key]);
        }
    }
}

#[test]
fn retired_window_control_setting_is_ignored_and_not_serialized() {
    let retired_key = ["useApp", "WindowControls"].concat();
    let mut value = serde_json::to_value(AppSettings::default()).expect("default settings");
    value
        .as_object_mut()
        .expect("settings object")
        .insert(retired_key.clone(), serde_json::Value::Bool(true));

    let settings: AppSettings = serde_json::from_value(value).expect("legacy settings");
    let serialized = serde_json::to_value(settings).expect("serialized settings");

    assert!(!serialized
        .as_object()
        .expect("settings object")
        .contains_key(&retired_key));
}

#[test]
fn preferred_terminal_allowlist_keeps_only_current_host_values() {
    let Some(configuration) = preferred_terminal_configuration() else {
        assert_eq!(normalize_preferred_terminal(Some("terminal")), None);
        assert_eq!(effective_preferred_terminal(None), None);
        return;
    };

    for supported in configuration.supported {
        let padded = format!("  {supported}  ");
        assert_eq!(
            normalize_preferred_terminal(Some(&padded)).as_deref(),
            Some(*supported)
        );
    }

    assert_eq!(normalize_preferred_terminal(None), None);
    assert_eq!(
        effective_preferred_terminal(None).as_deref(),
        Some(configuration.default)
    );
}

#[test]
fn persisted_retired_terminal_normalizes_to_supported_host_default() {
    let Some(configuration) = preferred_terminal_configuration() else {
        return;
    };
    let retired_terminal = ["retired", "-terminal"].concat();
    let mut value = serde_json::to_value(AppSettings::default()).expect("default settings");
    value.as_object_mut().expect("settings object").insert(
        "preferredTerminal".to_string(),
        serde_json::Value::String(retired_terminal.clone()),
    );

    let settings = AppSettings::from_json(&value.to_string()).expect("legacy settings");
    let effective = effective_preferred_terminal(settings.preferred_terminal.as_deref())
        .expect("supported host terminal");
    let serialized = serde_json::to_value(&settings).expect("normalized settings");

    assert_eq!(
        settings.preferred_terminal.as_deref(),
        Some(configuration.default)
    );
    assert_eq!(effective, configuration.default);
    assert_eq!(
        serialized
            .get("preferredTerminal")
            .and_then(serde_json::Value::as_str),
        Some(configuration.default)
    );
    assert_ne!(effective, retired_terminal);

    if cfg!(target_os = "macos") {
        assert!(crate::session_manager::terminal::is_supported_terminal_target(&effective));
    }
}

#[test]
fn persisted_retired_macos_terminal_becomes_a_supported_resume_target() {
    let retired_terminal = ["retired", "-terminal"].concat();
    let mut value = serde_json::to_value(AppSettings::default()).expect("default settings");
    value.as_object_mut().expect("settings object").insert(
        "preferredTerminal".to_string(),
        serde_json::Value::String(retired_terminal),
    );
    let settings: AppSettings = serde_json::from_value(value).expect("legacy settings");

    let effective = normalize_preferred_terminal_for_configuration(
        settings.preferred_terminal.as_deref(),
        MACOS_PREFERRED_TERMINAL_CONFIGURATION,
    )
    .expect("macOS terminal target");

    assert_eq!(effective, "terminal");
    assert!(crate::session_manager::terminal::is_supported_terminal_target(&effective));
}

#[test]
fn visible_apps_old_settings_default_claude_desktop_visible() {
    let visible: VisibleApps = serde_json::from_value(serde_json::json!({
        "claude": true,
        "codex": true,
        "gemini": true,
        "opencode": true,
        "openclaw": true,
        "hermes": true
    }))
    .expect("visible apps");

    assert!(visible.is_visible(&AppType::ClaudeDesktop));
    assert!(visible.workbuddy);
}

#[test]
fn visible_apps_accepts_claude_desktop_aliases() {
    let visible: VisibleApps = serde_json::from_value(serde_json::json!({
        "claude": true,
        "claudeDesktop": false,
        "codex": true,
        "gemini": true,
        "opencode": true,
        "openclaw": true,
        "hermes": true
    }))
    .expect("visible apps");

    assert!(!visible.is_visible(&AppType::ClaudeDesktop));
}

#[test]
fn appearance_theme_accepts_only_the_closed_preference_set() {
    assert_eq!(parse_appearance_theme(" dark "), Some("dark"));
    assert_eq!(parse_appearance_theme("light"), Some("light"));
    assert_eq!(parse_appearance_theme("system"), Some("system"));
    assert_eq!(parse_appearance_theme("not-a-theme"), None);
    assert_eq!(parse_appearance_theme(""), None);

    let mut settings = AppSettings {
        appearance_theme: Some("  DARK  ".to_string()),
        ..AppSettings::default()
    };
    settings.normalize_paths();
    assert_eq!(settings.appearance_theme.as_deref(), None);

    settings.appearance_theme = Some("dark".to_string());
    settings.normalize_paths();
    assert_eq!(settings.appearance_theme.as_deref(), Some("dark"));

    let serialized = serde_json::to_value(AppSettings::default()).expect("default settings");
    assert!(!serialized
        .as_object()
        .expect("settings object")
        .contains_key("appearanceTheme"));
}

#[test]
fn appearance_bootstrap_script_seeds_only_a_closed_preference() {
    assert!(appearance_bootstrap_script_for(None).is_none());
    assert!(appearance_bootstrap_script_for(Some("nope")).is_none());

    let script = appearance_bootstrap_script_for(Some("dark")).expect("dark bootstrap");
    assert!(script.contains("fyagent-theme"));
    assert!(script.contains("\"dark\""));
    assert!(script.contains("data-theme"));
    assert!(!script.contains("password"));
    assert!(!script.contains("secret"));
}
