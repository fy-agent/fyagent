//! Read-only Google Antigravity (`agy`) detection and import preview (Issue #523 Phase 1).
//!
//! Safety boundaries:
//! - Strictly read-only: never creates, edits, or deletes user Antigravity files.
//! - Uses only unmodified official `agy` CLI status commands (`--version`, `login --status`,
//!   `usage --json`) without invoking a shell and with `CREATE_NO_WINDOW` on Windows.
//! - Never reads, logs, or exports OAuth tokens, BYOK secrets, or raw MCP env/header values.

#[allow(dead_code)]
pub(crate) mod importer;
#[allow(dead_code)]
pub(crate) mod probe;

#[cfg(test)]
mod tests;

use serde::Serialize;

/// Combined read-only snapshot produced by Issue #523 Phase 1.
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize)]
pub(crate) struct AntigravityReadOnlySnapshot {
    pub probe: probe::AgyProbeReport,
    pub import_preview: importer::AntigravityImportPreview,
}

/// Runs both read-only CLI probing and read-only local configuration preview.
#[allow(dead_code)]
pub(crate) fn inspect_read_only_snapshot() -> AntigravityReadOnlySnapshot {
    let roots = importer::AntigravityConfigRoots::resolve_default();
    AntigravityReadOnlySnapshot {
        probe: probe::probe_agy_cli(),
        import_preview: importer::preview_import(&roots),
    }
}
