#![cfg(test)]
mod recovery_outcome_tests {
    include!("../recovery_tests.rs");
}

mod upgrade_backup_tests {
    include!("../upgrade_backup_tests.rs");
    include!("../upgrade_atomic_tests.rs");
}

mod fde_restore_tests {
    include!("../../fde_restore_tests.rs");
}

use super::{BackupDirectoryLease, Database, FYAGENT_SQL_EXPORT_HEADER};

use crate::error::AppError;

use crate::settings::{get_settings, update_settings, AppSettings};

use rusqlite::Connection;

use serial_test::serial;

struct TestHomeGuard {
    previous_test_home: Option<std::ffi::OsString>,
    temp_dir: tempfile::TempDir,
}

impl TestHomeGuard {
    fn new() -> Self {
        let temp_dir = tempfile::tempdir().expect("create isolated test home");
        let previous_test_home = std::env::var_os("FYAGENT_TEST_HOME");
        std::env::set_var("FYAGENT_TEST_HOME", temp_dir.path());
        let config_dir = temp_dir.path().join(".fyagent");
        std::fs::create_dir_all(&config_dir).expect("create isolated config directory");
        std::fs::File::create(config_dir.join("fyagent.db"))
            .expect("create isolated database sentinel");
        let guard = Self {
            previous_test_home,
            temp_dir,
        };
        let resolved = crate::config::get_app_config_dir();
        assert!(
            resolved.starts_with(guard.path()),
            "isolated test home resolved outside its temp directory: {}",
            resolved.display()
        );
        guard
    }

    fn path(&self) -> &std::path::Path {
        self.temp_dir.path()
    }
}

impl Drop for TestHomeGuard {
    fn drop(&mut self) {
        match self.previous_test_home.take() {
            Some(previous) => std::env::set_var("FYAGENT_TEST_HOME", previous),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
    }
}

struct SettingsGuard {
    previous: AppSettings,
}

impl SettingsGuard {
    fn with_backup_retain_count(retain: u32) -> Self {
        let previous = get_settings();
        let mut next = previous.clone();
        next.backup_retain_count = Some(retain);
        update_settings(next).expect("set backup retention for test");
        Self { previous }
    }
}

impl Drop for SettingsGuard {
    fn drop(&mut self) {
        let _ = update_settings(self.previous.clone());
    }
}

mod dump;
mod import;
mod restore;
mod sql;
