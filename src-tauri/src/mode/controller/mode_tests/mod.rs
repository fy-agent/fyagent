#![cfg(test)]
//! 双模式的验收：进入 / 退出只动关键字段和独有字段；契约相同的换路由不碰客户端文件；
//! 代理路由和直连指针互相独立；每一步崩溃都能按 pending 补完；旧版遗留的接管状态
//! 在启动时迁移掉。
mod aggregation_loopback_tests;
mod claude_stack;
mod codex_catalog;
mod codex_editor;
mod codex_official_catalog;
mod codex_routes;
mod codex_switching;
mod gemini_clients;
mod grok_clients;
mod proxy_lifecycle;
mod stack_reads;

use super::*;
use crate::database::Database;
use crate::live::engine::DeviceStore;
use crate::mode::operation::failpoint;
use crate::mode::stack::StackMemberView;
use crate::mode::state::{self, Mode};
use crate::proxy::types::ProxyConfig;
use crate::services::provider::ProviderService;
use serde_json::{json, Value};
use serial_test::serial;
use std::ffi::OsString;
use std::fs;
use std::sync::Arc;
use tempfile::TempDir;

struct Home {
    dir: TempDir,
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl Home {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp home");
        let saved = ["HOME", "USERPROFILE", "FYAGENT_TEST_HOME"]
            .into_iter()
            .map(|key| {
                let old = std::env::var_os(key);
                std::env::set_var(key, dir.path());
                (key, old)
            })
            .collect();
        crate::settings::reload_settings().expect("reload settings");
        Self { dir, saved }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        for (key, old) in self.saved.drain(..) {
            match old {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        let _ = crate::settings::reload_settings();
    }
}

fn claude(id: &str, url: &str, extra: Value) -> Provider {
    let mut env = json!({
        "ANTHROPIC_BASE_URL": url,
        "ANTHROPIC_AUTH_TOKEN": format!("sk-{id}"),
        "ANTHROPIC_MODEL": "claude-sonnet-4-6"
    });
    if let Some(extra) = extra.as_object() {
        for (key, value) in extra {
            env[key] = value.clone();
        }
    }
    Provider::with_id(
        id.to_string(),
        id.to_uppercase(),
        json!({ "env": env }),
        None,
    )
}

async fn state_with(app: AppType, rows: &[Provider], current: &str) -> AppState {
    let db = Arc::new(Database::memory().expect("memory db"));
    for row in rows {
        if app == AppType::Codex
            && row
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .is_some_and(|text| text.parse::<toml::Value>().is_err())
        {
            // Simulate an already-corrupt legacy/imported record, bypassing save admission.
            db.save_provider_record(app.as_str(), row)
                .expect("seed corrupt legacy row");
        } else {
            db.save_provider(app.as_str(), row).expect("save provider");
        }
    }
    db.set_current_provider(app.as_str(), current)
        .expect("set current");
    crate::settings::set_current_provider(&app, Some(current)).expect("local current");
    db.update_proxy_config(ProxyConfig {
        listen_port: 0,
        ..Default::default()
    })
    .await
    .expect("ephemeral port");
    AppState::new(db)
}

fn settings_path() -> std::path::PathBuf {
    crate::config::get_claude_settings_path()
}

fn seed_settings(text: &str) {
    let path = settings_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn settings() -> Value {
    serde_json::from_slice(&fs::read(settings_path()).unwrap()).unwrap()
}

fn mode(app: &AppType) -> ModeState {
    state::mode_state(&DeviceStore::for_device(), app.as_str()).unwrap()
}

fn in_use(state: &AppState, app: &AppType) -> Option<String> {
    current::provider_for(&state.db, app, Purpose::InUse).unwrap()
}

fn direct(state: &AppState, app: &AppType) -> Option<String> {
    current::provider_for(&state.db, app, Purpose::Direct).unwrap()
}

const USER_SETTINGS: &str = r#"{
  "hooks": {
    "Stop": []
  },
  "env": {
    "ANTHROPIC_BASE_URL": "https://a.example",
    "ANTHROPIC_AUTH_TOKEN": "sk-a",
    "ANTHROPIC_MODEL": "claude-sonnet-4-6",
    "DISABLE_TELEMETRY": "1"
  },
  "permissions": {
    "allow": [
      "Bash"
    ]
  }
}
"#;

/// 回到直连后：值和用户的原文件相同；非关键字段的顺序不变（关键字段可能挪到末尾）。
fn assert_back_to_user_settings() {
    let original: Value = serde_json::from_str(USER_SETTINGS).unwrap();
    let live = settings();
    assert_eq!(live, original);
    let keys = |value: &Value| -> Vec<String> {
        value
            .as_object()
            .unwrap()
            .keys()
            .filter(|key| !crate::live::floor::claude_floor_env(key))
            .cloned()
            .collect()
    };
    assert_eq!(keys(&live), keys(&original));
    assert_eq!(keys(&live["env"]), keys(&original["env"]));
}

// ---------- Codex：只替换关键字段 ----------

fn codex_row(id: &str, url: &str, extra: &str) -> Provider {
    Provider::with_id(
        id.to_string(),
        id.to_uppercase(),
        json!({
            "auth": { "OPENAI_API_KEY": format!("sk-{id}") },
            "config": format!(
                "model_provider = \"{id}\"\nmodel = \"gpt-{id}\"\n{extra}\n[model_providers.{id}]\nname = \"{id}\"\nbase_url = \"{url}\"\nwire_api = \"responses\"\n"
            ),
        }),
        None,
    )
}

fn codex_official() -> Provider {
    let mut official = Provider::with_id(
        crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string(),
        "OpenAI Official".to_string(),
        json!({ "auth": {}, "config": "" }),
        None,
    );
    official.category = Some("official".to_string());
    official
}

fn codex_config_path() -> std::path::PathBuf {
    crate::codex_config::get_codex_config_path()
}

fn codex_auth_path() -> std::path::PathBuf {
    crate::codex_config::get_codex_auth_path()
}

fn seed_codex(config: &str, auth: Option<&Value>) {
    let path = codex_config_path();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, config).unwrap();
    match auth {
        Some(auth) => fs::write(codex_auth_path(), auth.to_string()).unwrap(),
        None => {
            let _ = fs::remove_file(codex_auth_path());
        }
    }
}

fn codex_text() -> String {
    fs::read_to_string(codex_config_path()).unwrap()
}

fn codex_doc() -> toml::Table {
    toml::from_str(&codex_text()).unwrap()
}

fn set_preservation(on: bool) {
    crate::settings::update_settings(crate::settings::AppSettings {
        preserve_codex_official_auth_on_switch: on,
        ..Default::default()
    })
    .unwrap();
}

fn chatgpt_login(account: &str) -> Value {
    json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": null,
        "tokens": {
            "id_token": "id",
            "access_token": format!("access-{account}"),
            "refresh_token": format!("refresh-{account}"),
            "account_id": account
        },
        "last_refresh": "2026-09-01T00:00:00Z"
    })
}

/// live 里 A 的关键字段之外，都是用户和 Codex 自己的东西。
const CODEX_USER_LIVE: &str = r#"# 用户的注释
approval_policy = "on-request"
model_provider = "custom"
model = "gpt-a"
model_context_window = 200000

[projects."/work"]
trust_level = "trusted"

[agents]
default_subagent_model = "gpt-a-mini"
max_threads = 4

[model_providers.custom]
name = "a"
base_url = "https://a.example/v1"
wire_api = "responses"
experimental_bearer_token = "sk-a"

[model_providers.ollama_local]
name = "Ollama"
base_url = "http://localhost:11434/v1"

[mcp_servers.fs]
command = "fs-server"
"#;

fn codex_a_b() -> [Provider; 2] {
    [
        codex_row(
            "a",
            "https://a.example/v1",
            "model_context_window = 200000\n[agents]\ndefault_subagent_model = \"gpt-a-mini\"\n",
        ),
        codex_row("b", "https://b.example/v1", ""),
    ]
}

/// 关键字段之外的部分（用户的表、注释、MCP、项目信任）。
fn codex_user_parts(text: &str) -> Vec<&str> {
    [
        "# 用户的注释",
        "approval_policy = \"on-request\"",
        "[projects.\"/work\"]",
        "max_threads = 4",
        "[model_providers.ollama_local]",
        "[mcp_servers.fs]",
    ]
    .into_iter()
    .filter(|part| text.contains(part))
    .collect()
}

// ---------- 新增对话框：和编辑器同一套规则 ----------

async fn state_without_providers() -> AppState {
    let db = Arc::new(Database::memory().expect("memory db"));
    db.update_proxy_config(ProxyConfig {
        listen_port: 0,
        ..Default::default()
    })
    .await
    .expect("ephemeral port");
    AppState::new(db)
}

fn add_from_editor(
    state: &AppState,
    app: AppType,
    mut row: Provider,
    edited: Value,
    base: Value,
) -> Result<bool, AppError> {
    // 和新增对话框一样：`row` 是投影成 `base` 的草稿。
    let draft = std::mem::replace(&mut row.settings_config, edited);
    ProviderService::add_from_editor(
        state,
        app,
        row,
        true,
        Some(crate::services::provider::EditorSave {
            base,
            draft: Some(draft),
            on_conflict: Default::default(),
        }),
    )
}

fn codex_native(id: &str, url: &str, extra: &str, catalog: Option<Value>) -> Provider {
    let mut provider = codex_row(id, url, extra);
    if let Some(catalog) = catalog {
        provider.settings_config["modelCatalog"] = catalog;
    }
    provider.meta = Some(crate::provider::ProviderMeta {
        api_format: Some("openai_responses".to_string()),
        ..Default::default()
    });
    provider
}

fn codex_stack_rows() -> [Provider; 3] {
    [
        codex_native(
            "a",
            "https://a.example/v1",
            "model_context_window = 200000\nmodel_auto_compact_token_limit = 150000\n",
            None,
        ),
        codex_native(
            "deepseek",
            "https://api.deepseek.com/v1",
            "",
            Some(json!({ "models": [
                { "model": "deepseek-v4-pro", "displayName": "DeepSeek V4 Pro" }
            ]})),
        ),
        codex_native("zhipu", "https://open.bigmodel.cn/api/v1", "", None),
    ]
}

async fn set_codex_member(state: &AppState, id: &str, enabled: bool) -> Vec<StackMemberView> {
    set_stack_member(state, &AppType::Codex, id, enabled)
        .await
        .unwrap_or_else(|error| panic!("set {id}={enabled}: {error:?}"));
    stack_views(state, &AppType::Codex).unwrap().members
}

fn codex_catalog() -> Value {
    crate::config::read_json_file(&crate::codex_config::get_codex_model_catalog_path()).unwrap()
}

fn stack_state_of(app: &AppType) -> StackState {
    state::stack(&DeviceStore::for_device(), app.as_str()).unwrap()
}

fn catalog_slugs() -> Vec<String> {
    codex_catalog()["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["slug"].as_str().unwrap().to_string())
        .collect()
}
