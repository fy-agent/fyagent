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
mod gemini;
mod grokbuild;
mod hermes;
mod import_result;
mod json_document;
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
pub use codex::{
    import_from_codex, remove_server_from_codex, sync_enabled_to_codex, sync_single_server_to_codex,
};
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
