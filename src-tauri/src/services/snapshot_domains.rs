//! Dispatch native-only preimages to the domain that owns their readback and restore.
use crate::error::AppError;
use crate::services::{
    change_snapshot::SnapshotDomain, mcp::bulk_assignment::McpAssignmentDomain,
    provider::snapshot::ProviderDomain, skill::bulk_assignment::SkillAssignmentDomain,
};
use crate::store::AppState;
use serde_json::Value;

pub(crate) struct ManagedSnapshotDomain<'a>(pub &'a AppState);

impl ManagedSnapshotDomain<'_> {
    fn owner(&self, record: &Value) -> Result<Box<dyn SnapshotDomain + '_>, AppError> {
        match record.get("kind").and_then(Value::as_str) {
            Some("configWrite") => Ok(Box::new(
                crate::services::change_snapshot::config_write::ConfigWriteDomain(self.0),
            )),
            Some("provider") => Ok(Box::new(ProviderDomain(self.0))),
            Some("assignmentPreference") => Ok(Box::new(
                crate::services::batch_toggle::preferences::Domain(&self.0.db),
            )),
            Some("skillAssignment") => Ok(Box::new(SkillAssignmentDomain(&self.0.db))),
            Some("mcpAssignment") => Ok(Box::new(McpAssignmentDomain(self.0))),
            _ => Err(AppError::Config("未知变更类型，无法安全撤销".to_owned())),
        }
    }
}

impl SnapshotDomain for ManagedSnapshotDomain<'_> {
    fn lock_files_for_undo(&self, apps: &[String]) -> Result<Box<dyn std::any::Any>, AppError> {
        let [app] = apps else {
            return Err(AppError::Config("无法确定变更所属的工具".to_owned()));
        };
        match app.as_str() {
            "workbuddy" => Ok(Box::new(futures::executor::block_on(
                crate::services::workbuddy::write_lock().lock(),
            ))),
            "omp" => Ok(Box::new(crate::omp_config::lock_omp_file()?)),
            "opencode" => Ok(Box::new(crate::opencode_config::lock_opencode_config())),
            "codex" | "claude" | "grokbuild" => Ok(Box::new(futures::executor::block_on(
                self.0.proxy_service.lock_switch_for_app(app),
            ))),
            _ => Err(AppError::Config("未知变更类型，无法安全撤销".to_owned())),
        }
    }

    fn lock_for_undo(&self, record: &Value) -> Result<Box<dyn std::any::Any>, AppError> {
        self.owner(record)?.lock_for_undo(record)
    }

    fn verify_database_binding(
        &self,
        record: &Value,
        affected_paths: &[String],
    ) -> Result<(), AppError> {
        self.owner(record)?
            .verify_database_binding(record, affected_paths)
    }

    fn already_restored(&self, record: &Value) -> Result<bool, AppError> {
        self.owner(record)?.already_restored(record)
    }

    fn conflict_paths(&self, record: &Value) -> Result<Vec<String>, AppError> {
        self.owner(record)?.conflict_paths(record)
    }

    fn preflight(&self, record: &Value, confirmed: &[String]) -> Result<Value, AppError> {
        self.owner(record)?.preflight(record, confirmed)
    }

    fn restore(&self, record: &Value, current: &Value) -> Result<(), AppError> {
        self.owner(record)?.restore(record, current)
    }

    fn compensate(&self, record: &Value, current: &Value) -> Result<(), AppError> {
        self.owner(record)?.compensate(record, current)
    }
}
