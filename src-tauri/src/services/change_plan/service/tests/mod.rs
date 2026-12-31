use super::*;
use crate::database::Database;
use crate::services::provider::{read_live_settings, write_live_with_common_config};
use serde_json::json;
use serial_test::serial;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};

mod admission;
mod credentials;
mod header_undo;
mod palette_intake;
mod provider_switch;
mod recovery_cases;
mod review;
mod routing;
mod upsert;
mod workbuddy_save_cases;

struct TestHome(Option<std::ffi::OsString>);

impl TestHome {
    fn set(path: &std::path::Path) -> Self {
        let previous = std::env::var_os("FYAGENT_TEST_HOME");
        std::env::set_var("FYAGENT_TEST_HOME", path);
        Self(previous)
    }
}

impl Drop for TestHome {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
    }
}

fn provider(id: &str, name: &str, model: &str) -> Provider {
    Provider::with_id(
        id.to_string(),
        name.to_string(),
        json!({
            "auth": {"OPENAI_API_KEY": format!("sentinel-{id}")},
            "config": format!(
                "model_provider = \"custom\"\nmodel = \"{model}\"\n\
                 [model_providers.custom]\nname = \"Custom\"\nbase_url = \"https://example.test/v1\"\nwire_api = \"responses\"\n"
            )
        }),
        None,
    )
}

fn setup_switch_state() -> (
    tempfile::TempDir,
    TestHome,
    Arc<Database>,
    Arc<AppState>,
    Provider,
    Provider,
) {
    let home = tempfile::tempdir().expect("test home");
    let home_guard = TestHome::set(home.path());
    let db = Arc::new(Database::memory().expect("database"));
    db.create_change_plan_tables_for_tests().unwrap();
    let current = provider("current", "Current", "gpt-current");
    let target = provider("target", "Target", "gpt-target");
    db.save_provider(AppType::Codex.as_str(), &current).unwrap();
    db.save_provider(AppType::Codex.as_str(), &target).unwrap();
    db.set_current_provider(AppType::Codex.as_str(), &current.id)
        .unwrap();
    crate::settings::set_current_provider(&AppType::Codex, Some(&current.id)).unwrap();
    write_live_with_common_config(db.as_ref(), &AppType::Codex, &current).unwrap();
    let state = Arc::new(AppState::new(db.clone()));
    (home, home_guard, db, state, current, target)
}

fn switch_test_target(state: &AppState, id: &str) -> Result<WriterReceipt, ()> {
    ProviderService::with_live_config_result(AppType::Codex, || {
        ProviderService::switch_with_lock_held(state, AppType::Codex, id).map(|_| true)
    })
    .map(|result| WriterReceipt {
        live_config_changed: result.live_config_changed,
    })
    .map_err(|_| ())
}
