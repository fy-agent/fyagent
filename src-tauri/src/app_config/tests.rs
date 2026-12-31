#![cfg(test)]
use super::*;
use serial_test::serial;
use std::env;
use std::fs;
use tempfile::TempDir;

#[test]
fn app_type_parses_claude_desktop_aliases() {
    assert_eq!(
        "claude-desktop".parse::<AppType>().unwrap(),
        AppType::ClaudeDesktop
    );
    assert_eq!(
        "claude_desktop".parse::<AppType>().unwrap(),
        AppType::ClaudeDesktop
    );
    assert_eq!(
        "claudeDesktop".parse::<AppType>().unwrap(),
        AppType::ClaudeDesktop
    );
    assert_eq!(AppType::ClaudeDesktop.as_str(), "claude-desktop");
}

#[test]
fn skill_targets_are_nine_values_and_only_original_six_adapt_to_app_type() {
    let targets: Vec<_> = SkillTargetId::all().collect();
    assert_eq!(targets.len(), 9);
    assert_eq!(targets[6].as_str(), "qoderwork");
    assert_eq!(targets[7].as_str(), "trae-work");
    assert_eq!(targets[8].as_str(), "workbuddy");

    for target in &targets[..6] {
        let app = AppType::try_from(target).expect("original target adapts to AppType");
        assert_eq!(SkillTargetId::try_from(&app).unwrap(), *target);
    }
    assert!(AppType::try_from(&SkillTargetId::QoderWork).is_err());
    assert!(AppType::try_from(&SkillTargetId::TraeWork).is_err());
    assert!(AppType::try_from(&SkillTargetId::WorkBuddy).is_err());
    assert!(SkillTargetId::try_from(&AppType::ClaudeDesktop).is_err());
    assert!(SkillTargetId::try_from(&AppType::OpenClaw).is_err());
}

#[test]
fn mcp_targets_include_workbuddy_qoder_and_trae_without_app_type() {
    let targets: Vec<_> = McpTargetId::all().collect();
    assert_eq!(targets.len(), 9);
    assert_eq!(targets[6].as_str(), "workbuddy");
    assert_eq!(targets[7].as_str(), "qoderwork");
    assert_eq!(targets[8].as_str(), "trae-work");
    assert!(McpTargetId::WorkBuddy.as_app_type().is_none());
    assert!(McpTargetId::QoderWork.as_app_type().is_none());
    assert!(McpTargetId::TraeWork.as_app_type().is_none());
    assert_eq!(
        "qoderwork".parse::<McpTargetId>().unwrap(),
        McpTargetId::QoderWork
    );
    assert_eq!(
        "trae-work".parse::<McpTargetId>().unwrap(),
        McpTargetId::TraeWork
    );
    assert_eq!(
        "workbuddy".parse::<McpTargetId>().unwrap(),
        McpTargetId::WorkBuddy
    );
    assert!(AppType::try_from(&SkillTargetId::WorkBuddy).is_err());
    assert!(AppType::try_from(&SkillTargetId::QoderWork).is_err());
    assert!(AppType::try_from(&SkillTargetId::TraeWork).is_err());
    assert!("workbuddy".parse::<AppType>().is_err());
    assert!("qoderwork".parse::<AppType>().is_err());
    assert!("trae-work".parse::<AppType>().is_err());
}

#[test]
fn skill_apps_old_payload_defaults_new_targets_without_changing_old_values() {
    let apps: SkillApps = serde_json::from_value(serde_json::json!({
        "claude": true,
        "codex": false,
        "gemini": true,
        "grokbuild": false,
        "opencode": true,
        "hermes": false
    }))
    .expect("deserialize old SkillApps payload");

    assert!(apps.claude);
    assert!(apps.gemini);
    assert!(apps.opencode);
    assert!(!apps.qoderwork);
    assert!(!apps.trae_work);
    assert!(!apps.workbuddy);

    let serialized = serde_json::to_value(&apps).expect("serialize SkillApps");
    assert_eq!(serialized["qoderwork"], false);
    assert_eq!(serialized["trae-work"], false);
    assert_eq!(serialized["workbuddy"], false);
}

#[test]
fn mcp_apps_missing_workbuddy_defaults_false() {
    let apps: McpApps = serde_json::from_value(serde_json::json!({
        "claude": true,
        "codex": false,
        "gemini": false,
        "grokbuild": false,
        "opencode": true,
        "hermes": false
    }))
    .expect("deserialize old McpApps payload");

    assert!(apps.claude);
    assert!(apps.opencode);
    assert!(!apps.workbuddy);
    assert!(!apps.qoderwork);
    assert!(!apps.trae_work);
    assert_eq!(
        apps.enabled_targets(),
        vec![McpTargetId::Claude, McpTargetId::OpenCode]
    );
}

struct TempHome {
    #[allow(dead_code)] // 字段通过 Drop trait 管理临时目录生命周期
    dir: TempDir,
    original_home: Option<String>,
    original_userprofile: Option<String>,
    original_test_home: Option<String>,
}

impl TempHome {
    fn new() -> Self {
        let dir = TempDir::new().expect("failed to create temp home");
        let original_home = env::var("HOME").ok();
        let original_userprofile = env::var("USERPROFILE").ok();
        let original_test_home = env::var("FYAGENT_TEST_HOME").ok();

        env::set_var("HOME", dir.path());
        env::set_var("USERPROFILE", dir.path());
        env::set_var("FYAGENT_TEST_HOME", dir.path());

        Self {
            dir,
            original_home,
            original_userprofile,
            original_test_home,
        }
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        match &self.original_home {
            Some(value) => env::set_var("HOME", value),
            None => env::remove_var("HOME"),
        }

        match &self.original_userprofile {
            Some(value) => env::set_var("USERPROFILE", value),
            None => env::remove_var("USERPROFILE"),
        }

        match &self.original_test_home {
            Some(value) => env::set_var("FYAGENT_TEST_HOME", value),
            None => env::remove_var("FYAGENT_TEST_HOME"),
        }
    }
}

fn write_prompt_file(app: AppType, content: &str) {
    let path = crate::prompt_files::prompt_file_path(&app).expect("prompt path");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dir");
    }
    fs::write(path, content).expect("write prompt");
}

#[test]
#[serial]
fn auto_imports_existing_prompt_when_config_missing() {
    let _home = TempHome::new();
    write_prompt_file(AppType::Claude, "# hello");

    let config = MultiAppConfig::load().expect("load config");

    assert_eq!(config.prompts.claude.prompts.len(), 1);
    let prompt = config
        .prompts
        .claude
        .prompts
        .values()
        .next()
        .expect("prompt exists");
    assert!(prompt.enabled);
    assert_eq!(prompt.content, "# hello");

    let config_path = crate::config::get_app_config_path();
    assert!(
        config_path.exists(),
        "auto import should persist config to disk"
    );
}

#[test]
#[serial]
fn skips_empty_prompt_files_during_import() {
    let _home = TempHome::new();
    write_prompt_file(AppType::Claude, "   \n  ");

    let config = MultiAppConfig::load().expect("load config");
    assert!(
        config.prompts.claude.prompts.is_empty(),
        "empty files must be ignored"
    );
}

#[test]
#[serial]
fn auto_import_happens_only_once() {
    let _home = TempHome::new();
    write_prompt_file(AppType::Claude, "first version");

    let first = MultiAppConfig::load().expect("load config");
    assert_eq!(first.prompts.claude.prompts.len(), 1);
    let claude_prompt = first
        .prompts
        .claude
        .prompts
        .values()
        .next()
        .expect("prompt exists")
        .content
        .clone();
    assert_eq!(claude_prompt, "first version");

    // 覆盖文件内容，但保留 config.json
    write_prompt_file(AppType::Claude, "second version");
    let second = MultiAppConfig::load().expect("load config again");

    assert_eq!(second.prompts.claude.prompts.len(), 1);
    let prompt = second
        .prompts
        .claude
        .prompts
        .values()
        .next()
        .expect("prompt exists");
    assert_eq!(
        prompt.content, "first version",
        "should not re-import when config already exists"
    );
}

#[test]
#[serial]
fn auto_imports_gemini_prompt_on_first_launch() {
    let _home = TempHome::new();
    write_prompt_file(AppType::Gemini, "# Gemini Prompt\n\nTest content");

    let config = MultiAppConfig::load().expect("load config");

    assert_eq!(config.prompts.gemini.prompts.len(), 1);
    let prompt = config
        .prompts
        .gemini
        .prompts
        .values()
        .next()
        .expect("gemini prompt exists");
    assert!(prompt.enabled, "gemini prompt should be enabled");
    assert_eq!(prompt.content, "# Gemini Prompt\n\nTest content");
    assert_eq!(
        prompt.description,
        Some("Automatically imported on first launch".to_string())
    );
}

#[test]
#[serial]
fn auto_imports_grokbuild_prompt_on_first_launch() {
    let _home = TempHome::new();
    write_prompt_file(AppType::GrokBuild, "# Grok Build Prompt\n\nTest content");

    let config = MultiAppConfig::load().expect("load config");

    assert_eq!(config.prompts.grokbuild.prompts.len(), 1);
    let prompt = config
        .prompts
        .grokbuild
        .prompts
        .values()
        .next()
        .expect("grokbuild prompt exists");
    assert!(prompt.enabled, "grokbuild prompt should be enabled");
    assert_eq!(prompt.content, "# Grok Build Prompt\n\nTest content");
    assert_eq!(
        prompt.description,
        Some("Automatically imported on first launch".to_string())
    );
}

#[test]
#[serial]
fn auto_imports_all_three_apps_prompts() {
    let _home = TempHome::new();
    write_prompt_file(AppType::Claude, "# Claude prompt");
    write_prompt_file(AppType::Codex, "# Codex prompt");
    write_prompt_file(AppType::Gemini, "# Gemini prompt");

    let config = MultiAppConfig::load().expect("load config");

    // 验证所有三个应用的提示词都被导入
    assert_eq!(config.prompts.claude.prompts.len(), 1);
    assert_eq!(config.prompts.codex.prompts.len(), 1);
    assert_eq!(config.prompts.gemini.prompts.len(), 1);

    // 验证所有提示词都被启用
    assert!(
        config
            .prompts
            .claude
            .prompts
            .values()
            .next()
            .unwrap()
            .enabled
    );
    assert!(
        config
            .prompts
            .codex
            .prompts
            .values()
            .next()
            .unwrap()
            .enabled
    );
    assert!(
        config
            .prompts
            .gemini
            .prompts
            .values()
            .next()
            .unwrap()
            .enabled
    );
}

#[cfg(target_os = "macos")]
#[test]
#[serial]
fn legacy_auto_import_refuses_symlinked_prompt_file() {
    let home = TempHome::new();
    let target = home.dir.path().join("outside-secret-note.md");
    fs::write(&target, "# OUTSIDE SECRET SHOULD NOT BE IMPORTED").unwrap();
    let prompt_path = prompt_file_path(&AppType::Claude).unwrap();
    fs::create_dir_all(prompt_path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, &prompt_path).unwrap();

    let config = MultiAppConfig::load().expect("load config");
    assert!(
        config.prompts.claude.prompts.is_empty(),
        "legacy config.json auto-import must refuse symlinked prompt files"
    );
}
