mod additive_sync;
mod codex_delete;
mod config_extraction;
mod gemini_scrub;
mod live_import;
mod live_rollback;
mod managed_codex;
mod mutation_guards;
mod opencode_native;
mod proxy_takeover;
mod quick_setup_failures;
mod quick_setup_projection;
mod usage_credentials;

use super::*;
#[cfg(any(target_os = "macos", windows))]
use crate::claude_desktop_config::PROFILE_ID;
use crate::codex_config::{
    get_codex_auth_path, get_codex_config_path, get_codex_model_catalog_path,
};
use crate::config::{get_claude_settings_path, read_json_file, write_json_file};
use crate::database::Database;
use crate::provider::{
    AuthBinding, AuthBindingSource, ClaudeModelConfig, ProviderMeta, UniversalProvider, UsageScript,
};
#[cfg(any(target_os = "macos", windows))]
use crate::provider::{ClaudeDesktopMode, ClaudeDesktopModelRoute};
use crate::proxy::types::ProxyConfig;
use crate::store::AppState;
use serde_json::json;
use serial_test::serial;
use std::cell::Cell;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use tempfile::TempDir;

struct TempHome {
    #[allow(dead_code)]
    dir: TempDir,
    original_home: Option<String>,
    #[cfg(windows)]
    original_local_app_data: Option<String>,
    original_userprofile: Option<String>,
    original_test_home: Option<String>,
}

impl TempHome {
    fn new() -> Self {
        let dir = TempDir::new().expect("failed to create temp home");
        let original_home = env::var("HOME").ok();
        #[cfg(windows)]
        let original_local_app_data = env::var("LOCALAPPDATA").ok();
        let original_userprofile = env::var("USERPROFILE").ok();
        let original_test_home = env::var("FYAGENT_TEST_HOME").ok();

        env::set_var("HOME", dir.path());
        #[cfg(windows)]
        env::set_var("LOCALAPPDATA", dir.path().join("AppData").join("Local"));
        env::set_var("USERPROFILE", dir.path());
        env::set_var("FYAGENT_TEST_HOME", dir.path());

        Self {
            dir,
            original_home,
            #[cfg(windows)]
            original_local_app_data,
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

        #[cfg(windows)]
        {
            match &self.original_local_app_data {
                Some(value) => env::set_var("LOCALAPPDATA", value),
                None => env::remove_var("LOCALAPPDATA"),
            }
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

#[cfg(windows)]
fn claude_desktop_profile_path(home: &Path) -> PathBuf {
    home.join("AppData")
        .join("Local")
        .join("Claude-3p")
        .join("configLibrary")
        .join(format!("{PROFILE_ID}.json"))
}

#[cfg(target_os = "macos")]
fn claude_desktop_profile_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join("Claude-3p")
        .join("configLibrary")
        .join(format!("{PROFILE_ID}.json"))
}

fn test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

pub(super) fn with_test_home<T>(test: impl FnOnce(&AppState, &Path) -> T) -> T {
    let _guard = test_guard();
    let temp = tempfile::tempdir().expect("tempdir");
    let old_test_home = std::env::var_os("FYAGENT_TEST_HOME");
    let old_home = std::env::var_os("HOME");
    std::env::set_var("FYAGENT_TEST_HOME", temp.path());
    std::env::set_var("HOME", temp.path());

    let db = Arc::new(Database::memory().expect("in-memory database"));
    let state = AppState::new(db);
    let result = test(&state, temp.path());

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

struct CodexCurrentProviderRestore {
    previous: Option<String>,
}

impl CodexCurrentProviderRestore {
    fn replace_with(id: &str) -> Self {
        let previous = crate::settings::get_current_provider(&AppType::Codex);
        crate::settings::set_current_provider(&AppType::Codex, Some(id))
            .expect("seed Codex local current provider");
        Self { previous }
    }
}

impl Drop for CodexCurrentProviderRestore {
    fn drop(&mut self) {
        let _ = crate::settings::set_current_provider(&AppType::Codex, self.previous.as_deref());
    }
}

struct AppSettingsRestore(crate::settings::AppSettings);

impl AppSettingsRestore {
    fn replace_with(next: crate::settings::AppSettings) -> Self {
        let previous = crate::settings::get_settings();
        crate::settings::update_settings(next).expect("update test settings");
        Self(previous)
    }
}

impl Drop for AppSettingsRestore {
    fn drop(&mut self) {
        let _ = crate::settings::update_settings(self.0.clone());
    }
}

fn managed_codex_provider(id: &str, account_id: &str) -> Provider {
    let mut provider = Provider::with_id(
        id.to_string(),
        format!("Managed {id}"),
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
            account_id: Some(account_id.to_string()),
        }),
        ..Default::default()
    });
    provider
}

fn codex_settings(base_url: &str, api_key: &str) -> Value {
    json!({
        "auth": {
            "OPENAI_API_KEY": api_key
        },
        "config": format!(
            "model_provider = \"custom\"\n\
             [model_providers.custom]\n\
             name = \"custom\"\n\
             base_url = \"{base_url}\"\n\
             wire_api = \"chat\"\n"
        )
    })
}

fn usage_script_with_credentials(
    api_key: Option<&str>,
    base_url: Option<&str>,
    template_type: Option<&str>,
) -> UsageScript {
    UsageScript {
        enabled: true,
        language: "javascript".to_string(),
        code: "return { remaining: 1, unit: 'USD' };".to_string(),
        timeout: Some(10),
        api_key: api_key.map(str::to_string),
        base_url: base_url.map(str::to_string),
        access_token: None,
        user_id: None,
        template_type: template_type.map(str::to_string),
        auto_query_interval: None,
        coding_plan_provider: None,
        access_key_id: (template_type == Some("token_plan")).then(|| "ak-test".to_string()),
        secret_access_key: (template_type == Some("token_plan")).then(|| "sk-test".to_string()),
        team_organization_id: None,
        team_project_id: None,
    }
}

fn codex_provider_with_usage(
    id: &str,
    base_url: &str,
    api_key: &str,
    usage_api_key: Option<&str>,
    usage_base_url: Option<&str>,
    template_type: Option<&str>,
) -> Provider {
    let mut provider = Provider::with_id(
        id.to_string(),
        format!("Provider {id}"),
        codex_settings(base_url, api_key),
        None,
    );
    provider.meta = Some(ProviderMeta {
        usage_script: Some(usage_script_with_credentials(
            usage_api_key,
            usage_base_url,
            template_type,
        )),
        ..Default::default()
    });
    provider
}

fn seed_current_codex_provider(state: &AppState, id: &str) {
    let provider = codex_provider_with_usage(
        id,
        "https://gateway.example.test/v1",
        "test-only-key",
        None,
        None,
        None,
    );
    state
        .db
        .save_provider(AppType::Codex.as_str(), &provider)
        .expect("save Codex provider");
    state
        .db
        .set_current_provider(AppType::Codex.as_str(), id)
        .expect("set database current provider");
    crate::settings::set_current_provider(&AppType::Codex, Some(id))
        .expect("set local current provider");
}

fn write_test_codex_live_config(bytes: &[u8]) {
    let config_path = get_codex_config_path();
    fs::create_dir_all(config_path.parent().expect("Codex config parent"))
        .expect("create Codex config directory");
    fs::write(config_path, bytes).expect("seed Codex live config");
}

fn openclaw_provider(id: &str) -> Provider {
    Provider {
        id: id.to_string(),
        name: format!("Provider {id}"),
        settings_config: json!({
            "baseUrl": "https://api.deepseek.com",
            "apiKey": "test-key",
            "api": "openai-completions",
            "models": [],
        }),
        website_url: None,
        category: Some("custom".to_string()),
        created_at: Some(1),
        sort_index: Some(0),
        notes: None,
        meta: None,
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    }
}

fn hermes_provider(id: &str) -> Provider {
    Provider {
        id: id.to_string(),
        name: format!("Provider {id}"),
        settings_config: json!({
            "api": "openai-chat",
            "base_url": "https://api.example.com/v1",
            "api_key": "test-key",
            "models": {
                "gpt-4o": {
                    "name": "GPT-4o"
                }
            }
        }),
        website_url: None,
        category: Some("custom".to_string()),
        created_at: Some(1),
        sort_index: Some(0),
        notes: None,
        meta: None,
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    }
}

fn opencode_provider(id: &str) -> Provider {
    Provider {
        id: id.to_string(),
        name: format!("Provider {id}"),
        settings_config: json!({
            "npm": "@ai-sdk/openai-compatible",
            "name": format!("Provider {id}"),
            "options": {
                "baseURL": "https://api.example.com/v1",
                "apiKey": "test-key"
            },
            "models": {
                "gpt-4o": {
                    "name": "GPT-4o"
                }
            }
        }),
        website_url: None,
        category: Some("custom".to_string()),
        created_at: Some(1),
        sort_index: Some(0),
        notes: None,
        meta: None,
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    }
}

fn opencode_omo_provider(id: &str, category: &str) -> Provider {
    let mut settings = serde_json::Map::new();
    settings.insert(
        "agents".to_string(),
        json!({
            "writer": {
                "model": "gpt-4o-mini"
            }
        }),
    );
    if category == "omo" {
        settings.insert(
            "categories".to_string(),
            json!({
                "default": ["writer"]
            }),
        );
    }
    settings.insert(
        "otherFields".to_string(),
        json!({
            "theme": "dark"
        }),
    );

    Provider {
        id: id.to_string(),
        name: format!("Provider {id}"),
        settings_config: Value::Object(settings),
        website_url: None,
        category: Some(category.to_string()),
        created_at: Some(1),
        sort_index: Some(0),
        notes: None,
        meta: None,
        icon: None,
        icon_color: None,
        in_failover_queue: false,
    }
}

fn omo_config_path(home: &Path, category: &str) -> PathBuf {
    home.join(".config").join("opencode").join(match category {
        "omo" => crate::services::omo::STANDARD.preferred_filename,
        "omo-slim" => crate::services::omo::SLIM.preferred_filename,
        other => panic!("unexpected OMO category in test: {other}"),
    })
}

fn seed_leaked_gemini_state(db: &Arc<Database>) {
    db.set_config_snippet(
        "gemini",
        Some(
            json!({
                "GOOGLE_API_KEY": "key-A-leaked",
                "SOME_PROXY_AUTH_TOKEN": "tok-A-leaked",
                "GEMINI_TIMEOUT_MS": "30000"
            })
            .to_string(),
        ),
    )
    .expect("seed snippet");

    // 受害者 B：泄漏的密钥已经被合并进它的 env
    let victim = Provider::with_id(
        "b".into(),
        "Relay B".into(),
        json!({ "env": {
            "GOOGLE_GEMINI_BASE_URL": "https://relay-b.example",
            "GOOGLE_API_KEY": "key-A-leaked",
            "GEMINI_TIMEOUT_MS": "30000"
        }}),
        None,
    );
    db.save_provider("gemini", &victim).expect("save victim");

    // 供应商 C：自己写了同名键但值不同，不能被误删
    let unrelated = Provider::with_id(
        "c".into(),
        "Own Key C".into(),
        json!({ "env": {
            "GOOGLE_GEMINI_BASE_URL": "https://c.example",
            "GOOGLE_API_KEY": "key-C-owned"
        }}),
        None,
    );
    db.save_provider("gemini", &unrelated).expect("save c");
}

fn write_gemini_env(map: &HashMap<String, String>) -> Result<(), AppError> {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    let text = keys
        .into_iter()
        .map(|key| format!("{key}={}", map[key]))
        .collect::<Vec<_>>()
        .join("\n");
    crate::gemini_config::write_gemini_env_text_atomic(&text)
}
