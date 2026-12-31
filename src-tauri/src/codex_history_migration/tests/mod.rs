#![cfg(test)]
use super::*;

use crate::codex_state_db::CODEX_STATE_DB_FILENAME;

use crate::provider::Provider;

use serial_test::serial;

use std::ffi::OsString;

use tempfile::tempdir;

struct EnvVarGuard {
    key: &'static str,
    previous: Option<OsString>,
}

impl EnvVarGuard {
    fn set(key: &'static str, value: &Path) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, previous }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        if let Some(previous) = &self.previous {
            std::env::set_var(self.key, previous);
        } else {
            std::env::remove_var(self.key);
        }
    }
}

fn source_ids(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn migrate_provider_templates_for_test(
    db: &Database,
) -> (
    CodexProviderTemplateBucketMigrationOutcome,
    tempfile::TempDir,
) {
    let backup_dir = tempdir().expect("backup dir");
    let outcome = migrate_codex_provider_templates_to_custom(db, backup_dir.path())
        .expect("migrate template");
    (outcome, backup_dir)
}

mod simulates;
mod skips;
