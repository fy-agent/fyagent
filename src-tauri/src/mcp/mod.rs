//! MCP (Model Context Protocol) 服务器管理模块
//!
//! 本模块负责 MCP 服务器配置的验证、同步和导入导出。
//!
//! ## 模块结构
//!
//! - `validation` - 服务器配置验证
//! - `claude` - Claude MCP 同步和导入
//! - `codex` - Codex MCP 同步和导入（含 TOML 转换）
//! - `gemini` - Gemini MCP 同步和导入
//! - `opencode` - OpenCode MCP 同步和导入（含 local/remote 格式转换）
//! - `hermes` - Hermes MCP 同步和导入

mod claude;
mod codex;
pub(crate) mod deepseek_assignment;
pub(crate) mod deepseek_edit;
pub(crate) mod deepseek_harness;
mod gemini;
mod grokbuild;
mod hermes;
mod import_result;
mod json_document;
pub(crate) mod omp;
pub(crate) mod omp_edit;
mod opencode;
mod qoderwork;
mod traework;
mod validation;
mod workbuddy;

// 重新导出公共 API
pub use claude::{
    import_from_claude, remove_server_from_claude, sync_enabled_to_claude,
    sync_single_server_to_claude,
};
pub(crate) use codex::{
    codex_import_matches, codex_server_to_toml_table, import_from_codex_with_implicit_http,
};
pub use codex::{
    import_from_codex, remove_server_from_codex, sync_enabled_to_codex, sync_single_server_to_codex,
};
pub(crate) use gemini::gemini_import_matches;
pub use gemini::{
    import_from_gemini, remove_server_from_gemini, sync_enabled_to_gemini,
    sync_single_server_to_gemini,
};
pub use grokbuild::{
    import_from_grokbuild, remove_server_from_grokbuild, sync_single_server_to_grokbuild,
};
pub(crate) use hermes::sync_imported_server_to_hermes;
pub use hermes::{import_from_hermes, remove_server_from_hermes, sync_single_server_to_hermes};
pub use import_result::{
    McpImportCounts, McpImportReport, McpImportSourceResult, McpProjectionFailure, McpServerView,
};
pub use opencode::{
    convert_to_opencode_format, import_from_opencode, remove_server_from_opencode,
    sync_single_server_to_opencode,
};
pub use qoderwork::{
    import_from_qoderwork, remove_server_from_qoderwork, sync_single_server_to_qoderwork,
};
pub use traework::{
    import_from_traework, remove_server_from_traework, sync_single_server_to_traework,
};
pub(crate) use validation::{
    server_specs_are_equivalent, source_server_is_enabled, validate_server_spec,
};
pub use workbuddy::{
    import_from_workbuddy, remove_server_from_workbuddy, sync_single_server_to_workbuddy,
};

/// Resolve the same primary file as the native single-server adapter.
pub(crate) fn live_config_path(
    target: crate::app_config::McpTargetId,
) -> Result<std::path::PathBuf, crate::error::AppError> {
    use crate::app_config::McpTargetId::*;
    Ok(match target {
        Claude => crate::config::get_claude_mcp_path(),
        Codex => crate::codex_config::get_codex_config_path(),
        Gemini => crate::gemini_config::get_gemini_settings_path(),
        GrokBuild => crate::grok_config::get_grok_config_path(),
        OpenCode => crate::opencode_config::try_get_opencode_config_path()?,
        Hermes => crate::hermes_config::get_hermes_config_path(),
        WorkBuddy => workbuddy::canonical_mcp_path(),
        QoderWork => qoderwork::canonical_mcp_path(),
        TraeWork => traework::canonical_mcp_path(),
    })
}

/// Inspect the same preimage used by the guarded write, including disabled entries.
pub(crate) fn live_config_contains_id(
    target: crate::app_config::McpTargetId,
    path: &std::path::Path,
    before: Option<&[u8]>,
    id: &str,
) -> Result<bool, crate::error::AppError> {
    use crate::app_config::McpTargetId::*;
    let Some(bytes) = before else {
        // WorkBuddy seeds a missing canonical file from its hidden configuration.
        return if target == WorkBuddy {
            Ok(json_document::read_servers(&path.with_file_name(".mcp.json"))?.contains_key(id))
        } else {
            Ok(false)
        };
    };
    let invalid = || {
        crate::error::AppError::McpValidation(format!("无法解析 {} 的 MCP 配置", target.as_str()))
    };
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    Ok(match target {
        Codex | GrokBuild => {
            let root: toml::Table = toml::from_str(text).map_err(|_| invalid())?;
            root.get("mcp_servers")
                .and_then(|map| map.get(id))
                .is_some()
                || (target == Codex
                    && root
                        .get("mcp")
                        .and_then(|mcp| mcp.get("servers"))
                        .and_then(|map| map.get(id))
                        .is_some())
        }
        Hermes => {
            let root: serde_yaml::Value = serde_yaml::from_str(text).map_err(|_| invalid())?;
            root.get("mcp_servers")
                .and_then(|map| map.get(id))
                .is_some()
        }
        OpenCode => {
            let doc = crate::jsonc_document::JsoncDocument::parse(text).map_err(|_| invalid())?;
            doc.value().get("mcp").and_then(|map| map.get(id)).is_some()
        }
        Claude | Gemini | QoderWork | TraeWork | WorkBuddy => {
            let root: serde_json::Value = serde_json::from_str(text).map_err(|_| invalid())?;
            root.get("mcpServers").and_then(|map| map.get(id)).is_some()
        }
    })
}

pub(crate) fn target_ready_for_assignment(
    target: crate::app_config::McpTargetId,
) -> Result<bool, crate::error::AppError> {
    use crate::app_config::McpTargetId::*;
    Ok(match target {
        Claude => claude::should_sync_claude_mcp(),
        Codex => codex::should_sync_codex_mcp(),
        Gemini => gemini::should_sync_gemini_mcp(),
        GrokBuild => grokbuild::should_sync_grokbuild_mcp(),
        OpenCode => opencode::should_sync_opencode_mcp()?,
        Hermes => hermes::should_sync_hermes_mcp(),
        WorkBuddy => workbuddy::should_sync_workbuddy_mcp(),
        QoderWork => qoderwork::should_sync_qoderwork_mcp(),
        TraeWork => traework::should_sync_traework_mcp(),
    })
}
