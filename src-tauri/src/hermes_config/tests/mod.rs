#![cfg(test)]
use super::*;

use serial_test::serial;

use std::sync::{Mutex, OnceLock};

fn test_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

/// Run a test with an isolated temp home directory.
///
/// Saves and restores `FYAGENT_TEST_HOME` to avoid interfering with
/// parallel tests in other modules.
fn with_test_home<T>(test_fn: impl FnOnce() -> T) -> T {
    let _guard = test_guard();
    let tmp = tempfile::tempdir().unwrap();
    let old_test_home = std::env::var_os("FYAGENT_TEST_HOME");
    std::env::set_var("FYAGENT_TEST_HOME", tmp.path());
    // Neutralize the env vars get_hermes_dir() consults, so an ambient
    // HERMES_HOME / LOCALAPPDATA (e.g. set by a Hermes install) can't make
    // tests escape the temp home. Restored below.
    let old_hermes_home = std::env::var_os("HERMES_HOME");
    let old_local_appdata = std::env::var_os("LOCALAPPDATA");
    std::env::remove_var("HERMES_HOME");
    std::env::remove_var("LOCALAPPDATA");
    let result = test_fn();
    match old_local_appdata {
        Some(value) => std::env::set_var("LOCALAPPDATA", value),
        None => std::env::remove_var("LOCALAPPDATA"),
    }
    match old_hermes_home {
        Some(value) => std::env::set_var("HERMES_HOME", value),
        None => std::env::remove_var("HERMES_HOME"),
    }
    match old_test_home {
        Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
        None => std::env::remove_var("FYAGENT_TEST_HOME"),
    }
    result
}

mod apply;
mod find;
