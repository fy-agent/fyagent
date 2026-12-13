#![allow(non_snake_case)]

use indexmap::IndexMap;
use std::collections::{BTreeMap, HashMap};

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use std::str::FromStr;

use crate::app_config::{AppType, McpTargetId};
use crate::claude_mcp;
use crate::mcp::{McpImportReport, McpServerView};
use crate::services::batch_toggle::{self, BatchToggleOperation};
use crate::services::change_snapshot::{config_write::UserConfigWrite, receipts::WriteRequest};
use crate::services::mcp_remote_probe::{self, RemoteMcpProbeResult};
use crate::services::McpService;
use crate::store::AppState;

/// 获取 Claude MCP 状态
#[tauri::command]
pub async fn get_claude_mcp_status() -> Result<claude_mcp::McpStatus, String> {
    claude_mcp::get_mcp_status().map_err(|e| e.to_string())
}

/// 读取 mcp.json 文本内容
#[tauri::command]
pub async fn read_claude_mcp_config() -> Result<Option<String>, String> {
    claude_mcp::read_mcp_json().map_err(|e| e.to_string())
}

/// 新增或更新一个 MCP 服务器条目
#[tauri::command]
pub async fn upsert_claude_mcp_server(id: String, spec: serde_json::Value) -> Result<bool, String> {
    claude_mcp::upsert_mcp_server(&id, spec).map_err(|e| e.to_string())
}

/// 删除一个 MCP 服务器条目
#[tauri::command]
pub async fn delete_claude_mcp_server(id: String) -> Result<bool, String> {
    claude_mcp::delete_mcp_server(&id).map_err(|e| e.to_string())
}

/// 校验命令是否在 PATH 中可用（不执行）
#[tauri::command]
pub async fn validate_mcp_command(cmd: String) -> Result<bool, String> {
    claude_mcp::validate_command_in_path(&cmd).map_err(|e| e.to_string())
}

#[derive(Serialize)]
pub struct McpConfigResponse {
    pub config_path: String,
    pub servers: HashMap<String, serde_json::Value>,
}

/// 获取 MCP 配置（来自 ~/.fyagent/config.json）
#[tauri::command]
#[allow(deprecated)] // 兼容层命令，内部调用已废弃的 Service 方法
pub async fn get_mcp_config(
    state: State<'_, AppState>,
    app: String,
) -> Result<McpConfigResponse, String> {
    let config_path = crate::config::get_app_config_path()
        .to_string_lossy()
        .to_string();
    let app_ty = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let servers = McpService::get_servers(&state, app_ty).map_err(|e| e.to_string())?;
    Ok(McpConfigResponse {
        config_path,
        servers,
    })
}

/// 在 config.json 中新增或更新一个 MCP 服务器定义
/// [已废弃] 该命令仍然使用旧的分应用API，会转换为统一结构
#[tauri::command]
pub async fn upsert_mcp_server_in_config(
    state: State<'_, AppState>,
    app: String,
    id: String,
    spec: serde_json::Value,
    sync_other_side: Option<bool>,
) -> Result<bool, String> {
    use crate::app_config::McpServer;

    let app_ty = AppType::from_str(&app).map_err(|e| e.to_string())?;

    // 读取现有的服务器（如果存在）
    let existing_server = state.db.get_mcp_server(&id).map_err(|e| e.to_string())?;

    // 构建新的统一服务器结构
    let mut new_server = if let Some(mut existing) = existing_server {
        // 更新现有服务器
        existing.server = spec.clone();
        existing.apps.set_enabled_for(&app_ty, true);
        existing
    } else {
        // 创建新服务器
        let mut apps = crate::app_config::McpApps::default();
        apps.set_enabled_for(&app_ty, true);

        // 尝试从 spec 中提取 name，否则使用 id
        let name = spec
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(&id)
            .to_string();

        McpServer {
            id: id.clone(),
            name,
            server: spec,
            apps,
            description: None,
            homepage: None,
            docs: None,
            tags: Vec::new(),
        }
    };

    // 如果 sync_other_side 为 true，也启用其他应用
    if sync_other_side.unwrap_or(false) {
        new_server.apps.claude = true;
        new_server.apps.codex = true;
        new_server.apps.gemini = true;
        new_server.apps.opencode = true;
    }

    McpService::upsert_server(&state, new_server)
        .map(|_| true)
        .map_err(|e| e.to_string())
}

/// 在 config.json 中删除一个 MCP 服务器定义
#[tauri::command]
pub async fn delete_mcp_server_in_config(
    state: State<'_, AppState>,
    _app: String, // 参数保留用于向后兼容，但在统一结构中不再需要
    id: String,
) -> Result<bool, String> {
    McpService::delete_server(&state, &id).map_err(|e| e.to_string())
}

/// 设置启用状态并同步到客户端配置
#[tauri::command]
#[allow(deprecated)] // 兼容层命令，内部调用已废弃的 Service 方法
pub async fn set_mcp_enabled(
    state: State<'_, AppState>,
    app: String,
    id: String,
    enabled: bool,
) -> Result<bool, String> {
    let app_ty = AppType::from_str(&app).map_err(|e| e.to_string())?;
    McpService::set_enabled(&state, app_ty, &id, enabled).map_err(|e| e.to_string())
}

// ============================================================================
// v3.7.0 新增：统一 MCP 管理命令
// ============================================================================

use crate::app_config::McpServer;

#[tauri::command]
pub(crate) async fn probe_mcp_runtimes(
) -> Result<crate::services::tooling::mcp_runtime::Availability, String> {
    tauri::async_runtime::spawn_blocking(crate::services::tooling::mcp_runtime::probe)
        .await
        .map_err(|_| "暂时无法检查本机环境".into())
}

/// 获取所有 MCP 服务器（统一结构）
#[tauri::command]
pub async fn get_mcp_servers(
    state: State<'_, AppState>,
) -> Result<IndexMap<String, McpServerView>, String> {
    McpService::get_server_views(&state).map_err(|e| e.to_string())
}

/// 对已保存的远程 MCP 发送 initialize；请求凭据只在原生端使用。
#[tauri::command]
pub(crate) async fn probe_remote_mcp_server(
    state: State<'_, AppState>,
    id: String,
) -> Result<RemoteMcpProbeResult, String> {
    mcp_remote_probe::probe_remote_mcp_server(&state, &id).await
}

/// 添加或更新 MCP 服务器
#[tauri::command]
pub(crate) async fn upsert_mcp_server(
    state: State<'_, AppState>,
    server: McpServer,
    create_only: Option<bool>,
    expected: Option<Box<crate::services::change_snapshot::config_write::McpEditorBaseline>>,
    write: Option<WriteRequest>,
) -> Result<serde_json::Value, String> {
    let create_only = create_only.unwrap_or(false);
    if create_only == expected.is_some() || write.is_none() {
        return Err("请刷新服务列表并重新核对。".into());
    }
    UserConfigWrite::McpUpsert {
        server,
        expected,
        create_only,
    }
    .command(&state, write)
    .await
}

/// 删除 MCP 服务器
#[tauri::command]
pub async fn delete_mcp_server(
    state: State<'_, AppState>,
    id: String,
    write: Option<WriteRequest>,
) -> Result<serde_json::Value, String> {
    UserConfigWrite::McpDelete { id }
        .command(&state, write)
        .await
}

/// 切换 MCP 服务器在指定应用的启用状态
#[tauri::command]
pub async fn toggle_mcp_app(
    state: State<'_, AppState>,
    server_id: String,
    app: String,
    enabled: bool,
) -> Result<(), String> {
    let target = McpTargetId::from_str(&app).map_err(|e| e.to_string())?;
    McpService::toggle_target(&state, &server_id, target, enabled).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn batch_toggle_mcp_app(
    app_handle: AppHandle,
    ids: Option<Vec<String>>,
    target: Option<String>,
    enabled: Option<bool>,
    operations: Option<Vec<BatchToggleOperation>>,
    expected_identities: Option<BTreeMap<String, serde_json::Value>>,
) -> Result<serde_json::Value, String> {
    let operations = batch_toggle::normalize(
        operations,
        ids,
        target,
        enabled,
        expected_identities,
        |target| McpTargetId::from_str(target).map(McpTargetId::as_str),
    )
    .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or("应用状态不可用")?;
        crate::services::mcp::bulk_assignment::apply_operations(&state, &operations)
            .map(|snapshot_id| serde_json::json!({"snapshotId":snapshot_id}))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "无法完成 MCP 批量分配".to_owned())?
}

/// 从所有应用导入 MCP 服务器（复用已有的导入逻辑）
#[tauri::command]
pub async fn import_mcp_from_apps(
    state: State<'_, AppState>,
    sources: Option<Vec<McpTargetId>>,
) -> Result<McpImportReport, String> {
    McpService::import_from_sources(
        &state,
        sources.unwrap_or_else(|| McpTargetId::all().collect()),
    )
    .map_err(|e| e.to_string())
}

/// 按数据库里的开关把 MCP 重新写进各应用的 live 配置，逐应用返回结果。
///
/// `apps` 缺省或为空时同步全部受管应用。每个应用先拿它的切换锁再写，
/// 和切换供应商互斥；单个应用失败（如配置文件解析失败）不影响其余应用。
#[tauri::command]
pub async fn resync_mcp_to_apps(
    state: State<'_, AppState>,
    apps: Option<Vec<String>>,
) -> Result<Vec<crate::services::mcp::McpAppSyncOutcome>, String> {
    let targets = McpService::resync_targets(apps.as_deref()).map_err(|e| e.to_string())?;
    let mut outcomes = Vec::with_capacity(targets.len());
    for app in targets {
        let _guard = state.proxy_service.lock_switch_for_app(app.as_str()).await;
        outcomes.push(McpService::resync_app(&state, &app));
    }
    Ok(outcomes)
}
