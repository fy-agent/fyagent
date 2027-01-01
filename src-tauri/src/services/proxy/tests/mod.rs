use super::*;
use crate::provider::{AuthBinding, AuthBindingSource, ProviderMeta};
use serial_test::serial;
use std::env;
use tempfile::TempDir;

pub(super) struct TempHome {
    #[allow(dead_code)]
    dir: TempDir,
    original_home: Option<String>,
    original_userprofile: Option<String>,
    original_test_home: Option<String>,
}

impl TempHome {
    pub(super) fn new() -> Self {
        #[cfg(target_os = "macos")]
        let dir = TempDir::new_in(std::env::temp_dir().canonicalize().unwrap())
            .expect("failed to create temp home");
        #[cfg(windows)]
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

fn assert_env_str(env: &Map<String, Value>, key: &str, expected: Option<&str>) {
    assert_eq!(env.get(key).and_then(|value| value.as_str()), expected);
}

async fn use_ephemeral_proxy_port(db: &Arc<Database>) {
    let mut proxy_config = db.get_proxy_config().await.expect("get test proxy config");
    proxy_config.listen_port = 0;
    db.update_proxy_config(proxy_config)
        .await
        .expect("set test proxy config to an ephemeral port");
}

fn seed_codex_model_template() {
    let codex_dir = crate::codex_config::get_codex_config_dir();
    std::fs::create_dir_all(&codex_dir).expect("create codex dir");
    std::fs::write(
        codex_dir.join("models_cache.json"),
        serde_json::to_string(&serde_json::json!({
            "models": [{
                "slug": "gpt-5.5",
                "display_name": "GPT-5.5",
                "model_messages": { "instructions_template": "t" },
                "additional_speed_tiers": [],
                "context_window": 128000
            }]
        }))
        .expect("serialize models_cache"),
    )
    .expect("write models_cache.json");
}

fn seed_codex_restore_receipt(service: &ProxyService, encoded: &str) {
    let original: Value = serde_json::from_str(encoded).unwrap();
    service.write_codex_live_verbatim(&original).unwrap();
    let provider = Provider::with_id(
        "restore-fixture".into(),
        "Restore fixture".into(),
        original.clone(),
        None,
    );
    service.db.save_provider("codex", &provider).unwrap();
    service
        .db
        .set_current_provider("codex", &provider.id)
        .unwrap();
    let mut projected = original;
    ProxyService::apply_codex_takeover_fields_for_provider(
        &mut projected,
        "http://127.0.0.1:12345/v1",
        &provider,
    )
    .unwrap();
    service
        .write_codex_takeover_live_for_provider(&projected, Some(&provider))
        .unwrap();
}

async fn seed_codex_backup_takeover_receipt(service: &ProxyService) {
    // Reproduce a real config-only takeover. Native auth is independent:
    // login, refresh, logout and even malformed bytes must survive exit.
    let backup = service.db.get_live_backup("codex").await.unwrap().unwrap();
    let mut original: Value = serde_json::from_str(&backup.original_config).unwrap();
    if original
        .get("auth")
        .is_some_and(crate::codex_config::codex_auth_has_credential_login_material)
    {
        original.as_object_mut().unwrap().remove("auth");
    }
    service.write_codex_live_verbatim(&original).unwrap();
    let mut provider = service
        .get_current_provider_for_app(&AppType::Codex)
        .unwrap();
    if let Some(provider) = provider.as_mut() {
        // This fixture exercises config restoration, not account binding.
        provider.meta = None;
    }
    let mut projected = original;
    ProxyService::apply_codex_takeover_auth_placeholder(&mut projected, provider.as_ref());
    let config = ProxyService::apply_codex_proxy_toml_config_for_provider(
        projected["config"].as_str().unwrap(),
        "http://127.0.0.1:12345/v1",
        provider.as_ref(),
    )
    .unwrap();
    projected["config"] = json!(config);
    ProxyService::attach_codex_model_catalog_from_provider(&mut projected, provider.as_ref());
    service
        .write_codex_takeover_live_for_provider(&projected, provider.as_ref())
        .unwrap();
}

mod claude_takeover;
mod codex_account_switch;
mod codex_activation;
mod codex_auth_preservation;
mod codex_provider_config;
mod codex_restore_auth;
mod codex_routing;
mod codex_switch_recovery;
mod live_backup;
mod provider_switch;
mod restore_fallback;
mod server_config;
