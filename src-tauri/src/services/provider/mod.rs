//! Provider service module
//!
//! Handles provider CRUD operations, switching, and configuration management.

pub(crate) mod batch_setup;
pub(crate) mod claude_direct;
mod claude_editor;
mod claude_write_projection;
mod common_config;
mod credentials;
pub(crate) mod custom_templates;
pub use claude_editor::{EditorSave, EditorView};
pub(crate) mod codex_client_catalog;
pub(crate) mod codex_direct;
mod codex_editor;
pub(crate) mod codex_official_models;
mod editor_toml;
mod endpoints;
mod gemini_auth;
pub(crate) mod gemini_direct;
mod gemini_editor;
pub(crate) mod grok_direct;
mod grok_editor;
pub(crate) mod headers;
mod live;
mod managed_proxy;
pub(crate) mod model_overview;
pub(crate) mod snapshot;
mod universal;
mod usage;

pub use batch_setup::{
    BatchPreview, BatchProviderApplyRequest, BatchProviderApplyResult, BatchProviderPreviewRequest,
    BatchProviderPreviewResult,
};
pub use claude_write_projection::{
    ClaudeQuickSetupApplyRequest, ClaudeQuickSetupOutcome, ClaudeQuickSetupPreview,
};
pub(crate) use credentials::ProviderCredentials;
pub use custom_templates::{
    delete_custom_gateway_template, list_custom_gateway_templates, save_custom_gateway_template,
    CustomGatewayTemplate, SaveCustomGatewayTemplateRequest,
};
pub use model_overview::{
    apply_api_key_rotation, apply_clone_model_config, get_model_health_overview,
    preview_api_key_rotation, preview_clone_model_config, ApiKeyRotationApplyRequest,
    ApiKeyRotationPreviewRequest, CloneModelConfigRequest, ModelHealthOverview,
};

pub use managed_proxy::{
    BindManagedProxyError, BindManagedProxyRequest, BindManagedProxyResult,
    BindOpenCodeManagedProxyRequest, BindXaiManagedError, BindXaiManagedRequest,
    BindXaiManagedResult,
};

use indexmap::IndexMap;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use crate::app_config::AppType;
use crate::error::AppError;
use crate::provider::{Provider, ProviderMutationResult, UsageResult};
use crate::services::mcp::McpService;
use crate::settings::CustomEndpoint;
use crate::store::AppState;

// Re-export sub-module functions for external access
pub use live::{
    import_hermes_providers_from_live, import_openclaw_providers_from_live,
    import_opencode_providers_from_live, read_live_settings,
    should_import_default_config_on_startup, sync_current_to_live,
};

// Internal re-exports (pub(crate))
pub(crate) use live::sanitize_claude_settings_for_live;
pub(crate) use live::{
    build_codex_quick_setup_live_projection, build_effective_settings_with_common_config,
    normalize_provider_common_config_for_storage, patch_grok_quick_setup_config,
    provider_exists_in_live_config, strip_common_config_from_live_settings,
    sync_current_provider_for_app_to_live, write_live_for_state, write_live_with_common_config,
};

// Internal re-exports
use live::{
    remove_hermes_provider_from_live, remove_openclaw_provider_from_live,
    remove_opencode_provider_from_live,
};
use usage::validate_usage_script;

/// Import the live default Provider under the same per-app mutation guard used
/// by switches and quick setup. Startup calls this module-level entrypoint;
/// interactive import uses the corresponding already-locked service helper so
/// its command-specific checks participate in the same critical section.
pub fn import_default_config(state: &AppState, app_type: AppType) -> Result<bool, AppError> {
    ProviderService::import_default_config(state, app_type)
}

/// The built-in Codex official provider is safe to select during takeover:
/// Codex keeps ownership of its ChatGPT login and the proxy only forwards the
/// authenticated request. Other official providers retain the existing block.
pub fn official_provider_supports_proxy_takeover(app_type: &AppType, provider: &Provider) -> bool {
    matches!(app_type, AppType::Codex)
        && crate::proxy::providers::is_codex_official_provider(provider)
}

/// Read-only snapshot of the Codex live/takeover inputs used by both Change
/// Plan inspection and the real provider writer. Credentials stay in memory
/// only; callers may consume the strict-login boolean but must never persist or
/// hash the raw settings.
#[derive(Clone)]
pub(crate) struct CodexSwitchEnvironment {
    pub live_settings: Value,
    pub has_live_backup: bool,
    pub live_taken_over: bool,
    pub preserved_strict_login: bool,
}

impl CodexSwitchEnvironment {
    pub(crate) fn mode_code(&self) -> &'static str {
        match (self.has_live_backup, self.live_taken_over) {
            (_, true) => "live_takeover",
            (true, false) => "backup_only",
            (false, false) => "normal",
        }
    }

    fn should_hot_switch(&self) -> bool {
        self.has_live_backup || self.live_taken_over
    }
}

pub(crate) fn inspect_codex_switch_environment(
    state: &AppState,
) -> Result<CodexSwitchEnvironment, AppError> {
    state.proxy_service.inspect_codex_switch_environment()
}

/// A command-palette selection patches only the approved model and route,
/// even for a non-reserved row. A normal switch uses the direct writer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodexSwitchIntent {
    Provider,
    ReviewedRoute,
}

fn validate_switch_source(state: &AppState, provider: &Provider) -> Result<(), AppError> {
    let settings =
        build_effective_settings_with_common_config(state.db.as_ref(), &AppType::Codex, provider)?;
    crate::codex_config::validate_codex_source_config(
        if codex_direct::is_official(provider) {
            Some("official")
        } else {
            provider.category.as_deref()
        },
        settings.get("auth").unwrap_or(&Value::Null),
        settings
            .get("config")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    )
}

pub(crate) fn build_codex_switch_target_live_projection(
    state: &AppState,
    provider: &Provider,
    previous: Option<&Provider>,
    intent: CodexSwitchIntent,
    environment: &CodexSwitchEnvironment,
) -> Result<Value, AppError> {
    let quick = intent == CodexSwitchIntent::ReviewedRoute
        || is_quick_setup_provider_id(&AppType::Codex, &provider.id);
    if !quick && !provider.uses_subscription_proxy() {
        validate_switch_source(state, provider)?;
    }
    // Old takeover ownership is proven by a durable backup for ordinary
    // switches. Quick setup rewrites the proxy file only when it is live.
    let projects_proxy = provider.uses_subscription_proxy()
        || if quick {
            environment.live_taken_over
        } else {
            environment.has_live_backup
        };
    if projects_proxy {
        return futures::executor::block_on(
            state
                .proxy_service
                .build_codex_live_from_provider_while_proxy_active(
                    provider,
                    Some(&environment.live_settings),
                ),
        )
        .map_err(AppError::Message);
    }

    let resolved = ProviderCredentials::resolve(state.db.as_ref(), "codex", provider)?;
    if quick {
        return build_codex_quick_setup_live_projection(&environment.live_settings, &resolved);
    }
    codex_direct::preview_direct(&state.db, previous, &resolved, &environment.live_settings)
}

/// 统一会话开关变更后，立即按新开关状态重写当前官方 Codex 供应商的
/// live 配置，使开关即时生效（无需等下一次切换）。
/// 当前供应商非官方（或不存在）时为 no-op：注入只作用于官方配置，
/// 第三方 live 配置不受开关影响。
pub fn reapply_current_codex_official_live(state: &AppState) -> Result<bool, AppError> {
    let _guard = futures::executor::block_on(
        state
            .proxy_service
            .lock_switch_for_app(AppType::Codex.as_str()),
    );
    let current_id = ProviderService::current(state, AppType::Codex)?;
    if current_id.is_empty() {
        return Ok(false);
    }
    let providers = state.db.get_all_providers(AppType::Codex.as_str())?;
    let Some(provider) = providers.get(&current_id) else {
        return Ok(false);
    };
    if !codex_direct::is_official(provider) {
        return Ok(false);
    }

    if crate::mode::current::is_proxy(&AppType::Codex) {
        return Ok(false);
    }
    // 代理接管期间 live 归代理所有（开启代理时官方供应商只警告不拦截，
    // 二者可以共存）。与切换/保存路径一致：以 backup/占位符为所有权信号，
    // 只更新备份，注入后的配置由接管释放时的恢复路径落盘。
    let has_live_backup =
        futures::executor::block_on(state.db.get_live_backup(AppType::Codex.as_str()))
            .ok()
            .flatten()
            .is_some();
    let live_taken_over = state
        .proxy_service
        .detect_takeover_in_live_config_for_app(&AppType::Codex);
    if has_live_backup || live_taken_over {
        futures::executor::block_on(state.proxy_service.update_live_backup_from_provider_inner(
            AppType::Codex.as_str(),
            provider,
            None,
        ))
        .map_err(|e| AppError::Message(format!("更新 Live 备份失败: {e}")))?;
        return Ok(true);
    }
    write_live_for_state(state, &AppType::Codex, provider)?;
    // 重写 live 会整体替换 config.toml（有意设计），[mcp_servers] 随之丢失，
    // 写完必须立刻从 DB 重新投影启用的 MCP。只投影 Codex 而非
    // sync_all_enabled：后者按 AppType::all() 顺序逐应用短路，排在 Codex
    // 前面的无关应用 live 损坏（如 ~/.claude.json 坏 JSON）会阻断 Codex
    // 的重投影，让刚被清掉的 [mcp_servers] 无人补回。
    // 投影失败降级为警告：走到这里 live 已按新开关状态落盘，开关事实上
    // 已生效；若把错误上抛，save_settings 会回滚开关设置，制造"设置=旧值、
    // live=新桶"的会话分裂——正是该回滚要防止的状态。MCP 投影可自愈
    // （下次切换 / 任一 MCP 启停操作都会重新投影）。
    if let Err(err) = McpService::sync_enabled_for_app_inner(state, &AppType::Codex) {
        log::warn!("统一会话开关重写 live 后重投影 Codex MCP 失败（将在下次同步时自愈）: {err}");
    }
    Ok(true)
}

/// 新版不再读通用配置片段，但旧设备经云同步拿到新建的行时仍按这个标记合并片段；不写的
/// 话，旧版切到它会把 hooks、MCP 等共享设置整份抹掉。
fn keep_common_config_for_old_versions(provider: &mut Provider) {
    provider
        .meta
        .get_or_insert_with(Default::default)
        .common_config_enabled = Some(true);
}

/// 编辑器保存的是新增的供应商，还是已有的。
#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorSaveKind {
    Add,
    Update,
}

impl EditorSaveKind {
    /// 这次保存要不要把关键字段也换进 live：直连模式下编辑的是当前供应商，或者新增的是
    /// 第一个供应商。代理模式下 live 的关键字段是代理契约，只写全局改动。
    fn writes_key_fields(
        self,
        state: &AppState,
        app_type: &AppType,
        mode: &crate::mode::state::ModeState,
        id: &str,
    ) -> Result<bool, AppError> {
        if mode.is_proxy() {
            return Ok(false);
        }
        let direct = crate::mode::current::provider_for(
            &state.db,
            app_type,
            crate::mode::current::Purpose::Direct,
        )?;
        Ok(match self {
            Self::Add => direct.is_none(),
            Self::Update => direct.as_deref() == Some(id),
        })
    }
}

/// Provider business logic service
pub struct ProviderService;
use crate::services::change_snapshot::receipts::{Outcome, Stage, TargetReceipt};

const QUICK_SETUP_CLAUDE_PROVIDER_ID: &str = "fyagent-v2-quick-setup-claude";
pub(crate) const QUICK_SETUP_CODEX_PROVIDER_ID: &str = "fyagent-v2-quick-setup-codex";
const QUICK_SETUP_GROKBUILD_PROVIDER_ID: &str = "fyagent-v2-quick-setup-grokbuild";

pub use crate::config::FileWriteTarget as QuickSetupWriteTarget;

fn is_quick_setup_provider_id(app_type: &AppType, provider_id: &str) -> bool {
    matches!(
        (app_type, provider_id),
        (AppType::Claude, QUICK_SETUP_CLAUDE_PROVIDER_ID)
            | (AppType::Codex, QUICK_SETUP_CODEX_PROVIDER_ID)
            | (AppType::GrokBuild, QUICK_SETUP_GROKBUILD_PROVIDER_ID)
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum QuickSetupApplyFailureCode {
    ApplyFailedRolledBack,
    RollbackPartialStateUnknown,
}

#[derive(Debug)]
pub struct QuickSetupApplyError {
    pub code: QuickSetupApplyFailureCode,
    snapshot_id: Option<String>,
    stage: Stage,
    reason: &'static str,
    outcome: Outcome,
}

impl QuickSetupApplyError {
    fn invalid_input() -> Self {
        Self {
            snapshot_id: None,
            code: QuickSetupApplyFailureCode::ApplyFailedRolledBack,
            stage: Stage::PathPolicy,
            reason: "invalid_request",
            outcome: Outcome::NotWritten,
        }
    }

    fn at(stage: Stage, error: AppError, outcome: Outcome) -> Self {
        let receipt = TargetReceipt::from_error("", stage, &error, outcome);
        Self {
            snapshot_id: None,
            code: if matches!(receipt.outcome, Outcome::Unknown | Outcome::RollbackFailed) {
                QuickSetupApplyFailureCode::RollbackPartialStateUnknown
            } else {
                QuickSetupApplyFailureCode::ApplyFailedRolledBack
            },
            stage: receipt.stage,
            reason: receipt.reason,
            outcome: receipt.outcome,
        }
    }

    fn before_write(error: AppError) -> Self {
        Self::at(Stage::PathPolicy, error, Outcome::NotWritten)
    }

    pub(crate) fn receipt(&self, target: &str) -> TargetReceipt {
        TargetReceipt {
            snapshot_id: self.snapshot_id.clone(),
            ..TargetReceipt::failure(target, self.stage, self.reason, self.outcome)
        }
    }
}

impl fmt::Display for QuickSetupApplyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.code {
            QuickSetupApplyFailureCode::ApplyFailedRolledBack => {
                "provider_apply_failed_rolled_back"
            }
            QuickSetupApplyFailureCode::RollbackPartialStateUnknown => {
                "provider_rollback_partial_state_unknown"
            }
        })
    }
}

fn percent_decode_url_segment(segment: &str) -> Option<String> {
    fn hex(value: u8) -> Option<u8> {
        match value {
            b'0'..=b'9' => Some(value - b'0'),
            b'a'..=b'f' => Some(value - b'a' + 10),
            b'A'..=b'F' => Some(value - b'A' + 10),
            _ => None,
        }
    }

    let input = segment.as_bytes();
    let mut output = Vec::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        if input[index] == b'%' {
            let high = hex(*input.get(index + 1)?)?;
            let low = hex(*input.get(index + 2)?)?;
            output.push((high << 4) | low);
            index += 3;
        } else {
            output.push(input[index]);
            index += 1;
        }
    }
    String::from_utf8(output).ok()
}

/// Result of a provider switch operation, including any non-fatal warnings
#[derive(Debug, Clone, serde::Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SwitchResult {
    pub warnings: Vec<String>,
}

fn read_codex_live_config_bytes() -> Result<Vec<u8>, AppError> {
    let path = crate::codex_config::get_codex_config_path();
    match fs::read(&path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(AppError::io(&path, error)),
    }
}

fn read_quick_setup_live_after(app_type: &AppType) -> Result<Option<Vec<u8>>, AppError> {
    #[cfg(test)]
    if QUICK_SETUP_POST_WRITE_READ_FAILURE.swap(false, std::sync::atomic::Ordering::SeqCst) {
        return Err(AppError::Message(
            "injected quick setup post-write observation failure".to_string(),
        ));
    }
    matches!(app_type, AppType::Codex)
        .then(read_codex_live_config_bytes)
        .transpose()
}

#[cfg(test)]
static QUICK_SETUP_POST_WRITE_READ_FAILURE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[derive(Debug)]
struct CodexLiveConfigSnapshot {
    path: PathBuf,
    /// `None` distinguishes a missing file from an existing empty file so a
    /// failed deletion can restore the exact pre-mutation filesystem state.
    bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
struct QuickSetupFileSnapshot {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
}

impl QuickSetupFileSnapshot {
    fn capture(path: PathBuf) -> Result<Self, AppError> {
        let bytes = crate::config::read_user_file(&path)?;
        Ok(Self { path, bytes })
    }

    fn expected_input_scope(&self) -> Result<crate::config::FileRestoreScope, AppError> {
        use sha2::{Digest, Sha256};
        crate::config::file_restore_scope(vec![(
            self.path.clone(),
            self.bytes
                .as_ref()
                .map(|bytes| format!("{:x}", Sha256::digest(bytes))),
        )])
    }

    fn restore(&self) -> Result<(), AppError> {
        self.restore_owned()?;
        if !self.matches_current()? {
            return Err(AppError::Config("config_recovery_required".into()));
        }
        Ok(())
    }

    fn matches_current(&self) -> Result<bool, AppError> {
        Ok(Self::capture(self.path.clone())?.bytes == self.bytes)
    }

    fn is_owned_by_current_operation(&self) -> Result<bool, AppError> {
        use sha2::{Digest, Sha256};
        let current = Self::capture(self.path.clone())?.bytes;
        if current == self.bytes {
            return Ok(true);
        }
        let Some(expected) = crate::config::file_mutation_expected_hash(&self.path)? else {
            return Ok(false);
        };
        Ok(current.map(|bytes| format!("{:x}", Sha256::digest(&bytes))) == expected)
    }

    fn restore_owned(&self) -> Result<(), AppError> {
        use sha2::{Digest, Sha256};
        let expected =
            crate::config::file_mutation_expected_hash(&self.path)?.unwrap_or_else(|| {
                self.bytes
                    .as_ref()
                    .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
            });
        crate::config::restore_file_preimage_if_owned(
            &self.path,
            self.bytes.as_deref(),
            expected.as_deref(),
        )
    }
}

fn snapshot_quick_setup_live(app_type: &AppType) -> Result<Vec<QuickSetupFileSnapshot>, AppError> {
    let paths = match app_type {
        AppType::Claude => vec![crate::config::get_claude_settings_path()],
        AppType::Codex => vec![
            crate::codex_config::get_codex_auth_path(),
            crate::codex_config::get_codex_config_path(),
            crate::codex_config::get_codex_model_catalog_path(),
        ],
        AppType::GrokBuild => vec![crate::grok_config::get_grok_config_path()],
        AppType::OpenCode => vec![
            crate::opencode_config::get_opencode_config_path()?,
            crate::opencode_config::get_opencode_dir().join("opencode.json.backup"),
        ],
        _ => {
            return Err(AppError::Message(
                "Provider quick setup supports only claude, codex, or grokbuild".to_string(),
            ))
        }
    };
    paths
        .into_iter()
        .map(QuickSetupFileSnapshot::capture)
        .collect()
}

fn snapshot_codex_live_config() -> Result<CodexLiveConfigSnapshot, AppError> {
    let path = crate::codex_config::get_codex_config_path();
    let bytes = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(AppError::io(&path, error)),
    };
    Ok(CodexLiveConfigSnapshot { path, bytes })
}

fn clear_codex_live_config(snapshot: &CodexLiveConfigSnapshot) -> Result<(), AppError> {
    // Do not create an empty config.toml when no non-empty live projection
    // exists. This also keeps the final byte comparison false for a no-op
    // cleanup.
    if snapshot
        .bytes
        .as_ref()
        .is_some_and(|bytes| !bytes.is_empty())
    {
        crate::codex_config::write_codex_live_config_atomic(None)?;
    }
    Ok(())
}

fn restore_codex_live_config(snapshot: &CodexLiveConfigSnapshot) -> Result<(), AppError> {
    crate::config::restore_file_preimage(&snapshot.path, snapshot.bytes.as_deref())
}

fn rollback_current_codex_delete(
    state: &AppState,
    local_current: &Option<String>,
    db_current: &Option<String>,
    restore_live: impl Fn() -> Result<(), AppError>,
) -> Vec<String> {
    let mut rollback_errors = Vec::new();

    let restore_db = match db_current.as_deref() {
        Some(id) => state.db.set_current_provider(AppType::Codex.as_str(), id),
        None => state.db.clear_current_provider(AppType::Codex.as_str()),
    };
    if let Err(error) = restore_db {
        rollback_errors.push(format!("恢复数据库当前供应商失败: {error}"));
    }

    if let Err(error) =
        crate::settings::set_current_provider(&AppType::Codex, local_current.as_deref())
    {
        rollback_errors.push(format!("恢复本地当前供应商失败: {error}"));
    }

    if let Err(error) = restore_live() {
        rollback_errors.push(format!("恢复 Codex Live 配置失败: {error}"));
    }

    rollback_errors
}

fn current_codex_delete_error(primary: AppError, rollback_errors: Vec<String>) -> AppError {
    if rollback_errors.is_empty() {
        primary
    } else {
        AppError::Message(format!(
            "删除当前 Codex 供应商失败: {primary}; 回滚部分状态失败: {}",
            rollback_errors.join("；")
        ))
    }
}

#[cfg(test)]
mod tests {
    fn managed_codex_provider(id: &str, account_id: &str) -> Provider {
        let mut provider = Provider::with_id(
            id.to_string(),
            format!("Managed {id}"),
            json!({
                "auth": {},
                "config": ""
            }),
            None,
        );
        provider.category = Some("official".to_string());
        provider.meta = Some(ProviderMeta {
            auth_binding: Some(AuthBinding {
                source: AuthBindingSource::ManagedAccount,
                auth_provider: Some("codex_oauth".to_string()),
                account_id: Some(account_id.to_string()),
            }),
            ..Default::default()
        });
        provider
    }

    use super::*;
    #[cfg(any(target_os = "macos", windows))]
    use crate::claude_desktop_config::PROFILE_ID;
    use crate::codex_config::{
        get_codex_auth_path, get_codex_config_path, get_codex_model_catalog_path,
    };
    use crate::config::{get_claude_settings_path, read_json_file, write_json_file};
    use crate::database::Database;
    use crate::provider::{
        AuthBinding, AuthBindingSource, ClaudeModelConfig, ProviderMeta, UniversalProvider,
        UsageScript,
    };
    #[cfg(any(target_os = "macos", windows))]
    use crate::provider::{ClaudeDesktopMode, ClaudeDesktopModelRoute};
    use crate::proxy::types::ProxyConfig;
    use crate::store::AppState;
    use serde_json::json;
    use serial_test::serial;
    use std::cell::Cell;
    use std::env;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, OnceLock};
    use tempfile::TempDir;

    struct TempHome {
        #[allow(dead_code)]
        dir: TempDir,
        original_home: Option<String>,
        #[cfg(windows)]
        original_local_app_data: Option<String>,
        original_userprofile: Option<String>,
        original_test_home: Option<String>,
    }

    impl TempHome {
        fn new() -> Self {
            let dir = TempDir::new().expect("failed to create temp home");
            let original_home = env::var("HOME").ok();
            #[cfg(windows)]
            let original_local_app_data = env::var("LOCALAPPDATA").ok();
            let original_userprofile = env::var("USERPROFILE").ok();
            let original_test_home = env::var("FYAGENT_TEST_HOME").ok();

            env::set_var("HOME", dir.path());
            #[cfg(windows)]
            env::set_var("LOCALAPPDATA", dir.path().join("AppData").join("Local"));
            env::set_var("USERPROFILE", dir.path());
            env::set_var("FYAGENT_TEST_HOME", dir.path());

            Self {
                dir,
                original_home,
                #[cfg(windows)]
                original_local_app_data,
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

            #[cfg(windows)]
            {
                match &self.original_local_app_data {
                    Some(value) => env::set_var("LOCALAPPDATA", value),
                    None => env::remove_var("LOCALAPPDATA"),
                }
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

    #[cfg(windows)]
    fn claude_desktop_profile_path(home: &Path) -> PathBuf {
        home.join("AppData")
            .join("Local")
            .join("Claude-3p")
            .join("configLibrary")
            .join(format!("{PROFILE_ID}.json"))
    }

    #[cfg(target_os = "macos")]
    fn claude_desktop_profile_path(home: &Path) -> PathBuf {
        home.join("Library")
            .join("Application Support")
            .join("Claude-3p")
            .join("configLibrary")
            .join(format!("{PROFILE_ID}.json"))
    }

    fn test_guard() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|err| err.into_inner())
    }

    pub(super) fn with_test_home<T>(test: impl FnOnce(&AppState, &Path) -> T) -> T {
        let _guard = test_guard();
        let temp = tempfile::tempdir().expect("tempdir");
        let old_test_home = std::env::var_os("FYAGENT_TEST_HOME");
        let old_home = std::env::var_os("HOME");
        std::env::set_var("FYAGENT_TEST_HOME", temp.path());
        std::env::set_var("HOME", temp.path());

        let db = Arc::new(Database::memory().expect("in-memory database"));
        let state = AppState::new(db);
        let result = test(&state, temp.path());

        match old_test_home {
            Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
        match old_home {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }

        result
    }

    struct CodexCurrentProviderRestore {
        previous: Option<String>,
    }

    impl CodexCurrentProviderRestore {
        fn replace_with(id: &str) -> Self {
            let previous = crate::settings::get_current_provider(&AppType::Codex);
            crate::settings::set_current_provider(&AppType::Codex, Some(id))
                .expect("seed Codex local current provider");
            Self { previous }
        }
    }

    impl Drop for CodexCurrentProviderRestore {
        fn drop(&mut self) {
            let _ =
                crate::settings::set_current_provider(&AppType::Codex, self.previous.as_deref());
        }
    }

    struct AppSettingsRestore(crate::settings::AppSettings);

    impl AppSettingsRestore {
        fn replace_with(next: crate::settings::AppSettings) -> Self {
            let previous = crate::settings::get_settings();
            crate::settings::update_settings(next).expect("update test settings");
            Self(previous)
        }
    }

    impl Drop for AppSettingsRestore {
        fn drop(&mut self) {
            let _ = crate::settings::update_settings(self.0.clone());
        }
    }

    #[test]
    #[serial]
    fn codex_live_config_result_compares_exact_final_bytes_after_successful_mutation() {
        with_test_home(|_, _| {
            let config_path = get_codex_config_path();
            fs::create_dir_all(config_path.parent().expect("Codex config parent"))
                .expect("create Codex config directory");
            fs::write(&config_path, b"# unchanged\nmodel = \"fixture\"\n")
                .expect("seed live config");

            let unchanged = ProviderService::with_live_config_result(AppType::Codex, || {
                Ok::<_, AppError>("unchanged")
            })
            .expect("read unchanged result");
            assert!(!unchanged.live_config_changed);
            assert_eq!(unchanged.value, "unchanged");
            assert_eq!(unchanged.app, AppType::Codex.as_str());

            let expected_final_bytes = b"# unchanged\r\nmodel = \"fixture\"\r\n";
            let changed = ProviderService::with_live_config_result(AppType::Codex, || {
                fs::write(&config_path, expected_final_bytes)
                    .map_err(|error| AppError::io(&config_path, error))?;
                Ok::<_, AppError>(())
            })
            .expect("successful live mutation result");
            assert!(changed.live_config_changed, "line-ending bytes changed");

            let identical_final_bytes =
                ProviderService::with_live_config_result(AppType::Codex, || {
                    fs::write(&config_path, expected_final_bytes)
                        .map_err(|error| AppError::io(&config_path, error))?;
                    Ok::<_, AppError>(())
                })
                .expect("same final bytes result");
            assert!(
                !identical_final_bytes.live_config_changed,
                "a successful mutation with byte-identical final config must not request restart"
            );

            let non_codex =
                ProviderService::with_live_config_result(AppType::Claude, || Ok::<_, AppError>(()))
                    .expect("non-Codex mutation result");
            assert!(!non_codex.live_config_changed);
        });
    }

    fn codex_settings(base_url: &str, api_key: &str) -> Value {
        json!({
            "auth": {
                "OPENAI_API_KEY": api_key
            },
            "config": format!(
                "model_provider = \"custom\"\n\
                 [model_providers.custom]\n\
                 name = \"custom\"\n\
                 base_url = \"{base_url}\"\n\
                 wire_api = \"chat\"\n"
            )
        })
    }

    fn usage_script_with_credentials(
        api_key: Option<&str>,
        base_url: Option<&str>,
        template_type: Option<&str>,
    ) -> UsageScript {
        UsageScript {
            enabled: true,
            language: "javascript".to_string(),
            code: "return { remaining: 1, unit: 'USD' };".to_string(),
            timeout: Some(10),
            api_key: api_key.map(str::to_string),
            base_url: base_url.map(str::to_string),
            access_token: None,
            user_id: None,
            template_type: template_type.map(str::to_string),
            auto_query_interval: None,
            coding_plan_provider: None,
            access_key_id: (template_type == Some("token_plan")).then(|| "ak-test".to_string()),
            secret_access_key: (template_type == Some("token_plan")).then(|| "sk-test".to_string()),
            team_organization_id: None,
            team_project_id: None,
        }
    }

    fn codex_provider_with_usage(
        id: &str,
        base_url: &str,
        api_key: &str,
        usage_api_key: Option<&str>,
        usage_base_url: Option<&str>,
        template_type: Option<&str>,
    ) -> Provider {
        let mut provider = Provider::with_id(
            id.to_string(),
            format!("Provider {id}"),
            codex_settings(base_url, api_key),
            None,
        );
        provider.meta = Some(ProviderMeta {
            usage_script: Some(usage_script_with_credentials(
                usage_api_key,
                usage_base_url,
                template_type,
            )),
            ..Default::default()
        });
        provider
    }

    fn seed_current_codex_provider(state: &AppState, id: &str) {
        let provider = codex_provider_with_usage(
            id,
            "https://gateway.example.test/v1",
            "test-only-key",
            None,
            None,
            None,
        );
        state
            .db
            .save_provider(AppType::Codex.as_str(), &provider)
            .expect("save Codex provider");
        state
            .db
            .set_current_provider(AppType::Codex.as_str(), id)
            .expect("set database current provider");
        crate::settings::set_current_provider(&AppType::Codex, Some(id))
            .expect("set local current provider");
    }

    #[test]
    #[serial]
    fn source_targets_disclose_catalog_without_adding_it_to_config_only_quick_setup() {
        with_test_home(|_, _| {
            let mut provider = Provider::with_id(
                "catalog-source".to_string(),
                "Catalog source".to_string(),
                json!({"auth": {"OPENAI_API_KEY": "test-key"}, "config": "model = 'test-model'\n", "modelCatalog": {"models": [{"model": "test-model"}]}}),
                None,
            );
            let targets =
                ProviderService::source_write_targets(&AppType::Codex, &provider).unwrap();
            assert_eq!(targets.len(), 2);
            assert!(targets[0].path.ends_with("config.toml"));
            assert!(targets[1].path.ends_with("fyagent-model-catalog.json"));
            assert!(targets
                .iter()
                .all(|target| !target.path.ends_with("auth.json")));
            provider.id = QUICK_SETUP_CODEX_PROVIDER_ID.to_string();
            assert_eq!(
                ProviderService::source_write_targets(&AppType::Codex, &provider)
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!(
                ProviderService::quick_setup_write_targets(&AppType::Codex)
                    .unwrap()
                    .len(),
                1
            );
        });
    }

    #[test]
    #[serial]
    fn additive_switch_save_failure_restores_exact_live_preimage() {
        for app in [AppType::OpenCode, AppType::OpenClaw, AppType::Hermes] {
            for managed in [None, Some(false)] {
                for existing in [true, false] {
                    with_test_home(|state, _| {
                        crate::settings::reload_settings().unwrap();
                        let (path, original) = match app {
                            AppType::OpenCode => (
                                crate::opencode_config::get_opencode_dir().join(if existing { "opencode.jsonc" } else { "opencode.json" }),
                                "// keep formatting\n{\n  \"provider\": {\"target\": {\"options\": {\"apiKey\": \"old\"}}, \"other\": {}},\n  \"theme\": \"keep\"\n}\n",
                            ),
                            AppType::OpenClaw => (
                                crate::openclaw_config::get_openclaw_config_path(),
                                "{\n  \"models\": {\"providers\": {\"target\": {\"apiKey\": \"old\"}, \"other\": {}}},\n  \"custom\": true\n}\n",
                            ),
                            AppType::Hermes => (
                                crate::hermes_config::get_hermes_config_path(),
                                "# keep formatting\nmodel:\n  provider: old-default\n  default: old-model\ncustom_providers:\n  - name: target\n    api_key: old\n  - name: other\n    api_key: keep\ncustom: true\n",
                            ),
                            _ => unreachable!(),
                        };
                        if existing {
                            fs::create_dir_all(path.parent().unwrap()).unwrap();
                            fs::write(&path, original).unwrap();
                        }
                        let mut provider = Provider::with_id(
                            "target".into(),
                            "Target".into(),
                            json!({"api_key": "new", "options": {"apiKey": "new"}, "models": [{"id": "new-model"}]}),
                            None,
                        );
                        if let Some(managed) = managed {
                            ProviderService::set_provider_live_config_managed(
                                &mut provider,
                                managed,
                            );
                        }
                        state.db.save_provider(app.as_str(), &provider).unwrap();
                        state
                            .db
                            .conn
                            .lock()
                            .unwrap()
                            .execute_batch(
                                "CREATE TRIGGER reject_live_marker BEFORE UPDATE ON providers
                             BEGIN SELECT RAISE(ABORT, 'forced marker save failure'); END;",
                            )
                            .unwrap();
                        let error = ProviderService::switch(state, app.clone(), "target")
                            .expect_err("marker persistence must fail")
                            .to_string();
                        assert!(error.contains("forced marker save failure"), "{error}");
                        assert!(
                            error.contains("checked compensating restoration completed"),
                            "{error}"
                        );
                        if existing {
                            assert_eq!(fs::read(&path).unwrap(), original.as_bytes(), "{app:?}");
                        } else {
                            assert!(!path.exists(), "new live file must be removed: {app:?}");
                        }
                        let saved = state
                            .db
                            .get_provider_by_id("target", app.as_str())
                            .unwrap()
                            .unwrap();
                        assert_eq!(
                            ProviderService::provider_live_config_managed(&saved),
                            managed
                        );

                        state
                            .db
                            .conn
                            .lock()
                            .unwrap()
                            .execute_batch("DROP TRIGGER reject_live_marker;")
                            .unwrap();
                        ProviderService::switch(state, app.clone(), "target").unwrap();
                        assert_ne!(fs::read(&path).unwrap(), original.as_bytes());
                        let saved = state
                            .db
                            .get_provider_by_id("target", app.as_str())
                            .unwrap()
                            .unwrap();
                        assert_eq!(
                            ProviderService::provider_live_config_managed(&saved),
                            Some(true)
                        );
                        if matches!(app, AppType::Hermes) {
                            let defaults =
                                crate::hermes_config::get_model_config().unwrap().unwrap();
                            assert_eq!(defaults.provider.as_deref(), Some("target"));
                            assert_eq!(defaults.default.as_deref(), Some("new-model"));
                        }
                    });
                }
            }
        }
    }

    #[test]
    fn quick_setup_rollback_preserves_edit_after_owned_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"original").unwrap();
        let snapshot = QuickSetupFileSnapshot::capture(path.clone()).unwrap();
        let _scope = crate::config::file_mutation_scope();
        crate::config::atomic_write(&path, b"managed").unwrap();
        fs::write(&path, b"external").unwrap();
        let result = snapshot.restore();
        assert_eq!(fs::read(&path).unwrap(), b"external");
        assert!(result.is_err());
    }

    #[test]
    fn additive_live_rollback_refuses_external_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"original").unwrap();
        let snapshot = QuickSetupFileSnapshot::capture(path.clone()).unwrap();
        let _scope = crate::config::file_mutation_scope();
        crate::config::atomic_write(&path, b"our write").unwrap();
        fs::write(&path, b"external edit").unwrap();
        assert!(snapshot.restore_owned().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"external edit");
    }

    #[test]
    #[serial]
    fn additive_writer_rejects_edit_between_snapshot_and_read() {
        with_test_home(|state, _| {
            for app in [AppType::OpenCode, AppType::OpenClaw, AppType::Hermes] {
                let (path, original, external_bytes) = match app {
                    AppType::OpenCode => (
                        crate::opencode_config::try_get_opencode_config_path().unwrap(),
                        "{}",
                        "{\"theme\":\"external\"}",
                    ),
                    AppType::OpenClaw => (
                        crate::openclaw_config::get_openclaw_config_path(),
                        "{}",
                        "{\"custom\":true}",
                    ),
                    AppType::Hermes => (
                        crate::hermes_config::get_hermes_config_path(),
                        "custom: original\n",
                        "custom: external\n",
                    ),
                    _ => unreachable!(),
                };
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, original).unwrap();
                let snapshot = QuickSetupFileSnapshot::capture(path.clone()).unwrap();
                let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
                let external = {
                    let barrier = barrier.clone();
                    let path = path.clone();
                    std::thread::spawn(move || {
                        fs::write(path, external_bytes).unwrap();
                        barrier.wait();
                    })
                };
                barrier.wait();
                let _operation = crate::config::file_mutation_scope();
                let input = snapshot.expected_input_scope().unwrap();
                let provider = Provider::with_id(
                    "target".into(),
                    "Target".into(),
                    json!({"api_key": "new", "options": {"apiKey": "new"}, "models": [{"id": "new-model"}]}),
                    None,
                );
                let error = live::write_live_with_common_config_at_path(
                    state.db.as_ref(),
                    &app,
                    &provider,
                    matches!(app, AppType::OpenCode).then_some(path.as_path()),
                )
                .expect_err("writer must reject stale preimage")
                .to_string();
                assert!(error.contains("config_external_change"), "{app:?}: {error}");
                drop(input);
                assert_eq!(fs::read(&path).unwrap(), external_bytes.as_bytes());
                assert!(snapshot.restore_owned().is_err());
                external.join().unwrap();
            }
        });
    }

    #[test]
    #[serial]
    fn opencode_writer_and_compensation_share_pinned_path() {
        with_test_home(|_, _| {
            for jsonc_exists in [false, true] {
                let dir = crate::opencode_config::get_opencode_dir();
                fs::create_dir_all(&dir).unwrap();
                let json = dir.join("opencode.json");
                let jsonc = dir.join("opencode.jsonc");
                fs::write(&json, b"{\"theme\":\"json\"}").unwrap();
                if jsonc_exists {
                    fs::write(&jsonc, b"{\"theme\":\"jsonc\"}").unwrap();
                } else if jsonc.exists() {
                    fs::remove_file(&jsonc).unwrap();
                }
                let path = crate::opencode_config::try_get_opencode_config_path().unwrap();
                let snapshot = QuickSetupFileSnapshot::capture(path.clone()).unwrap();
                if jsonc_exists {
                    fs::remove_file(&jsonc).unwrap();
                } else {
                    fs::write(&jsonc, b"{\"theme\":\"external\"}").unwrap();
                }
                let _operation = crate::config::file_mutation_scope();
                let input = snapshot.expected_input_scope().unwrap();
                let result = crate::opencode_config::set_provider_with_format_at_path(
                    &path,
                    "target",
                    json!({"options": {"apiKey": "new"}}),
                    crate::provider::OpenCodeConfigFormat::V1,
                );
                drop(input);
                if jsonc_exists {
                    assert!(result.is_err());
                    assert!(!jsonc.exists());
                    assert!(snapshot.restore_owned().is_err());
                } else {
                    result.unwrap();
                    snapshot.restore_owned().unwrap();
                    assert_eq!(fs::read(&json).unwrap(), snapshot.bytes.unwrap());
                    assert_eq!(fs::read(&jsonc).unwrap(), b"{\"theme\":\"external\"}");
                }
            }
        });
    }

    fn write_test_codex_live_config(bytes: &[u8]) {
        let config_path = get_codex_config_path();
        fs::create_dir_all(config_path.parent().expect("Codex config parent"))
            .expect("create Codex config directory");
        fs::write(config_path, bytes).expect("seed Codex live config");
    }

    #[test]
    #[serial]
    fn delete_current_codex_clears_live_projection_and_both_current_sources() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let state = AppState::new(Arc::new(Database::memory().expect("init db")));
        seed_current_codex_provider(&state, "current-codex");

        let original_live =
            b"model_provider = \"custom\"\n[model_providers.custom]\nname = \"custom\"\n";
        write_test_codex_live_config(original_live);
        let auth_path = crate::codex_config::get_codex_auth_path();
        fs::write(&auth_path, b"{\"tokens\":\"keep\"}").expect("seed Codex auth");

        let result = ProviderService::with_live_config_result(AppType::Codex, || {
            ProviderService::delete(&state, AppType::Codex, "current-codex").map(|()| true)
        })
        .expect("delete current Codex provider");

        assert!(result.value);
        assert!(result.live_config_changed);
        assert_eq!(
            fs::read(get_codex_config_path()).expect("read cleared live config"),
            b""
        );
        assert_eq!(
            fs::read(auth_path).expect("read preserved Codex auth"),
            b"{\"tokens\":\"keep\"}"
        );
        assert_eq!(crate::settings::get_current_provider(&AppType::Codex), None);
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("get database current"),
            None
        );
        assert!(state
            .db
            .get_provider_by_id("current-codex", AppType::Codex.as_str())
            .expect("get deleted provider")
            .is_none());
    }

    #[test]
    #[serial]
    fn delete_current_codex_with_unchanged_final_bytes_reports_no_live_change() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let state = AppState::new(Arc::new(Database::memory().expect("init db")));
        seed_current_codex_provider(&state, "current-codex");
        write_test_codex_live_config(b"");

        let result = ProviderService::with_live_config_result(AppType::Codex, || {
            ProviderService::delete(&state, AppType::Codex, "current-codex")
        })
        .expect("delete current Codex provider with empty live projection");

        assert!(
            !result.live_config_changed,
            "the restart prompt must follow final bytes, not database deletion"
        );
        assert_eq!(
            fs::read(get_codex_config_path()).expect("read unchanged empty live config"),
            b""
        );
        assert_eq!(crate::settings::get_current_provider(&AppType::Codex), None);
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("get cleared database current"),
            None
        );
    }

    #[test]
    #[serial]
    fn delete_noncurrent_codex_keeps_live_bytes_and_reports_no_live_change() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let state = AppState::new(Arc::new(Database::memory().expect("init db")));
        seed_current_codex_provider(&state, "current-codex");
        let other = codex_provider_with_usage(
            "other-codex",
            "https://gateway.example.test/v1",
            "test-only-key",
            None,
            None,
            None,
        );
        state
            .db
            .save_provider(AppType::Codex.as_str(), &other)
            .expect("save noncurrent provider");

        let original_live = b"# unchanged bytes\r\nmodel_provider = \"custom\"\r\n";
        write_test_codex_live_config(original_live);

        let result = ProviderService::with_live_config_result(AppType::Codex, || {
            ProviderService::delete(&state, AppType::Codex, "other-codex")
        })
        .expect("delete noncurrent Codex provider");

        assert!(!result.live_config_changed);
        assert_eq!(
            fs::read(get_codex_config_path()).expect("read unchanged live config"),
            original_live
        );
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Codex),
            Some("current-codex".to_owned())
        );
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("get database current"),
            Some("current-codex".to_owned())
        );
        assert!(state
            .db
            .get_provider_by_id("other-codex", AppType::Codex.as_str())
            .expect("get deleted provider")
            .is_none());
    }

    #[test]
    #[serial]
    fn failed_current_codex_delete_restores_live_and_current_state() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let state = AppState::new(Arc::new(Database::memory().expect("init db")));
        seed_current_codex_provider(&state, "current-codex");

        let original_live =
            b"model_provider = \"custom\"\n[model_providers.custom]\nname = \"custom\"\n";
        write_test_codex_live_config(original_live);
        state
            .db
            .conn
            .lock()
            .expect("lock database")
            .execute_batch(
                "CREATE TRIGGER fail_current_codex_provider_delete\n\
                 BEFORE DELETE ON providers\n\
                 WHEN OLD.id = 'current-codex' AND OLD.app_type = 'codex'\n\
                 BEGIN\n\
                   SELECT RAISE(ABORT, 'injected current Codex delete failure');\n\
                 END;",
            )
            .expect("install deletion failure trigger");

        let error = ProviderService::delete(&state, AppType::Codex, "current-codex")
            .expect_err("database deletion is injected to fail");
        assert!(error
            .to_string()
            .contains("injected current Codex delete failure"));
        assert_eq!(
            fs::read(get_codex_config_path()).expect("read restored live config"),
            original_live
        );
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Codex),
            Some("current-codex".to_owned())
        );
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("get restored database current"),
            Some("current-codex".to_owned())
        );
        assert!(state
            .db
            .get_provider_by_id("current-codex", AppType::Codex.as_str())
            .expect("get retained provider")
            .is_some());
    }

    #[test]
    #[serial]
    fn failed_current_codex_live_clear_does_not_touch_settings_or_database() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let state = AppState::new(Arc::new(Database::memory().expect("init db")));
        seed_current_codex_provider(&state, "current-codex");

        let original_live = b"model_provider = \"custom\"\n";
        write_test_codex_live_config(original_live);
        let restore_called = Cell::new(false);
        let error = ProviderService::delete_current_codex_with_live_actions(
            &state,
            "current-codex",
            Some("current-codex".to_owned()),
            Some("current-codex".to_owned()),
            || Err(AppError::Message("injected live clear failure".to_owned())),
            || {
                restore_called.set(true);
                Ok(())
            },
        )
        .expect_err("live clear is injected to fail");

        assert!(error.to_string().contains("injected live clear failure"));
        assert!(!restore_called.get(), "no later mutation requires rollback");
        assert_eq!(
            fs::read(get_codex_config_path()).expect("read untouched live config"),
            original_live
        );
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Codex),
            Some("current-codex".to_owned())
        );
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("get unchanged database current"),
            Some("current-codex".to_owned())
        );
        assert!(state
            .db
            .get_provider_by_id("current-codex", AppType::Codex.as_str())
            .expect("get retained provider")
            .is_some());
    }

    #[test]
    #[serial]
    fn current_codex_delete_is_rejected_while_proxy_owns_live_config() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let state = AppState::new(Arc::new(Database::memory().expect("init db")));
        seed_current_codex_provider(&state, "current-codex");

        let original_live = b"model_provider = \"custom\"\n";
        write_test_codex_live_config(original_live);
        futures::executor::block_on(state.db.save_live_backup(AppType::Codex.as_str(), "{}"))
            .expect("seed takeover backup");

        let error = ProviderService::delete(&state, AppType::Codex, "current-codex")
            .expect_err("proxy-owned live config must block delete");
        assert!(error.to_string().contains("代理接管状态"));
        assert_eq!(
            fs::read(get_codex_config_path()).expect("read unchanged live config"),
            original_live
        );
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Codex),
            Some("current-codex".to_owned())
        );
        assert_eq!(
            state
                .db
                .get_current_provider(AppType::Codex.as_str())
                .expect("get unchanged database current"),
            Some("current-codex".to_owned())
        );
    }

    fn openclaw_provider(id: &str) -> Provider {
        Provider {
            id: id.to_string(),
            name: format!("Provider {id}"),
            settings_config: json!({
                "baseUrl": "https://api.deepseek.com",
                "apiKey": "test-key",
                "api": "openai-completions",
                "models": [],
            }),
            website_url: None,
            category: Some("custom".to_string()),
            created_at: Some(1),
            sort_index: Some(0),
            notes: None,
            meta: None,
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        }
    }

    fn hermes_provider(id: &str) -> Provider {
        Provider {
            id: id.to_string(),
            name: format!("Provider {id}"),
            settings_config: json!({
                "api": "openai-chat",
                "base_url": "https://api.example.com/v1",
                "api_key": "test-key",
                "models": {
                    "gpt-4o": {
                        "name": "GPT-4o"
                    }
                }
            }),
            website_url: None,
            category: Some("custom".to_string()),
            created_at: Some(1),
            sort_index: Some(0),
            notes: None,
            meta: None,
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        }
    }

    fn opencode_provider(id: &str) -> Provider {
        Provider {
            id: id.to_string(),
            name: format!("Provider {id}"),
            settings_config: json!({
                "npm": "@ai-sdk/openai-compatible",
                "name": format!("Provider {id}"),
                "options": {
                    "baseURL": "https://api.example.com/v1",
                    "apiKey": "test-key"
                },
                "models": {
                    "gpt-4o": {
                        "name": "GPT-4o"
                    }
                }
            }),
            website_url: None,
            category: Some("custom".to_string()),
            created_at: Some(1),
            sort_index: Some(0),
            notes: None,
            meta: None,
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        }
    }

    fn opencode_omo_provider(id: &str, category: &str) -> Provider {
        let mut settings = serde_json::Map::new();
        settings.insert(
            "agents".to_string(),
            json!({
                "writer": {
                    "model": "gpt-4o-mini"
                }
            }),
        );
        if category == "omo" {
            settings.insert(
                "categories".to_string(),
                json!({
                    "default": ["writer"]
                }),
            );
        }
        settings.insert(
            "otherFields".to_string(),
            json!({
                "theme": "dark"
            }),
        );

        Provider {
            id: id.to_string(),
            name: format!("Provider {id}"),
            settings_config: Value::Object(settings),
            website_url: None,
            category: Some(category.to_string()),
            created_at: Some(1),
            sort_index: Some(0),
            notes: None,
            meta: None,
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        }
    }

    fn omo_config_path(home: &Path, category: &str) -> PathBuf {
        home.join(".config").join("opencode").join(match category {
            "omo" => crate::services::omo::STANDARD.preferred_filename,
            "omo-slim" => crate::services::omo::SLIM.preferred_filename,
            other => panic!("unexpected OMO category in test: {other}"),
        })
    }

    #[test]
    #[serial]
    fn add_clears_usage_credentials_that_match_provider_config() {
        with_test_home(|state, _| {
            let provider = codex_provider_with_usage(
                "codex-a",
                "https://api.a.example/v1/",
                "sk-a",
                Some(" sk-a "),
                Some(" https://api.a.example/v1/ "),
                None,
            );

            ProviderService::add(state, AppType::Codex, provider, false).expect("add provider");

            let saved = state
                .db
                .get_provider_by_id("codex-a", AppType::Codex.as_str())
                .expect("query saved provider")
                .expect("saved provider should exist");
            let script = saved
                .meta
                .as_ref()
                .and_then(|meta| meta.usage_script.as_ref())
                .expect("usage script should remain");

            assert_eq!(script.api_key, None);
            assert_eq!(script.base_url, None);
        });
    }

    #[test]
    #[serial]
    fn add_draft_preserves_the_existing_live_config_and_current_provider() {
        with_test_home(|state, _| {
            let original_live =
                b"# existing user-managed Codex configuration\nmodel = \"fixture\"\n";
            write_test_codex_live_config(original_live);

            let provider = codex_provider_with_usage(
                "deeplink-draft",
                "https://draft.example.test/v1",
                "draft-only-key",
                None,
                None,
                None,
            );

            ProviderService::add_draft(state, AppType::Codex, provider)
                .expect("store deep-link provider as a draft");

            assert_eq!(
                state
                    .db
                    .get_current_provider(AppType::Codex.as_str())
                    .expect("read current provider"),
                None,
                "a draft must not become current merely because no provider was selected",
            );
            assert_eq!(
                fs::read(get_codex_config_path()).expect("read preserved live config"),
                original_live,
                "a draft must not write a live configuration",
            );
            assert!(
                state
                    .db
                    .get_provider_by_id("deeplink-draft", AppType::Codex.as_str())
                    .expect("query saved draft")
                    .is_some(),
                "the draft must still be available for a later explicit switch",
            );
        });
    }

    #[test]
    #[serial]
    fn quick_setup_rejects_reserved_id_and_public_field_secret_collisions_without_mutation() {
        with_test_home(|state, _| {
            let original_live = b"model = \"original\"\n";
            write_test_codex_live_config(original_live);
            for (credential, name, model) in [
                (QUICK_SETUP_CODEX_PROVIDER_ID, "Gateway", "safe-model"),
                (
                    "TEST-SECRET-PUBLIC-FIELD",
                    "prefix-TEST-SECRET-PUBLIC-FIELD-suffix",
                    "safe-model",
                ),
                (
                    "TEST-SECRET-PUBLIC-FIELD",
                    "Gateway",
                    "prefix-TEST-SECRET-PUBLIC-FIELD-suffix",
                ),
            ] {
                let mut provider = codex_provider_with_usage(
                    QUICK_SETUP_CODEX_PROVIDER_ID,
                    "https://quick.example.test/v1",
                    credential,
                    None,
                    None,
                    None,
                );
                provider.name = name.to_string();
                provider.settings_config["config"] = Value::String(format!(
                    "model = {model:?}\nmodel_provider = \"custom\"\n[model_providers.custom]\nname = \"safe\"\nbase_url = \"https://quick.example.test/v1\"\nwire_api = \"responses\"\n"
                ));

                let error = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                    .expect_err("public fields containing the API key must be rejected");
                assert!(!error.to_string().contains(credential));
                assert!(state
                    .db
                    .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                    .unwrap()
                    .is_none());
                assert_eq!(state.db.get_current_provider("codex").unwrap(), None);
                assert_eq!(fs::read(get_codex_config_path()).unwrap(), original_live);
            }
        });
    }

    #[test]
    #[serial]
    fn quick_setup_reports_unknown_when_a_trigger_tampers_with_apply_and_rollback() {
        with_test_home(|state, _| {
            const PREVIOUS_LOCAL_CURRENT: &str = "preexisting-local-codex";

            let previous_local_provider = codex_provider_with_usage(
                PREVIOUS_LOCAL_CURRENT,
                "https://preexisting.example.test/v1",
                "preexisting-test-key",
                None,
                None,
                None,
            );
            state
                .db
                .save_provider("codex", &previous_local_provider)
                .unwrap();
            let _local_current_restore =
                CodexCurrentProviderRestore::replace_with(PREVIOUS_LOCAL_CURRENT);
            let original_live = b"model = \"original\"\n";
            write_test_codex_live_config(original_live);
            let mut original = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://original.example.test/v1",
                "original-test-key",
                None,
                None,
                None,
            );
            original.name = "Original quick setup provider".to_string();
            state.db.save_provider("codex", &original).unwrap();
            state
                .db
                .conn
                .lock()
                .expect("lock database")
                .execute_batch(
                    "CREATE TRIGGER tamper_quick_setup_provider\n\
                     AFTER UPDATE ON providers\n\
                     WHEN NEW.id = 'fyagent-v2-quick-setup-codex'\n\
                       AND NEW.app_type = 'codex'\n\
                     BEGIN\n\
                       UPDATE providers\n\
                       SET name = 'trigger-tampered-provider'\n\
                       WHERE id = NEW.id AND app_type = NEW.app_type;\n\
                     END;",
                )
                .expect("install provider tampering trigger");
            let provider = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://quick.example.test/v1",
                "safe-test-key",
                None,
                None,
                None,
            );
            let mut provider = provider;
            provider.name = "Requested quick setup provider".to_string();

            let error = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                .expect_err("tampered provider row must never report success");

            assert_eq!(
                error.code,
                QuickSetupApplyFailureCode::RollbackPartialStateUnknown
            );
            assert_eq!(error.to_string(), "provider_rollback_partial_state_unknown");
            let restored = state
                .db
                .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                .unwrap()
                .expect("previous provider must be restored");
            assert_ne!(restored.name, original.name);
            assert_eq!(state.db.get_current_provider("codex").unwrap(), None);
            assert_eq!(
                crate::settings::get_current_provider(&AppType::Codex).as_deref(),
                Some(PREVIOUS_LOCAL_CURRENT),
                "rollback must restore the local current provider captured before mutation",
            );
            assert_eq!(fs::read(get_codex_config_path()).unwrap(), original_live);
        });
    }

    #[test]
    #[serial]
    fn quick_setup_preserves_provider_edited_after_current_write() {
        with_test_home(|state, _| {
            let original_live = b"model = \"original\"\n";
            write_test_codex_live_config(original_live);
            let mut original = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://original.example.test/v1",
                "original-test-key",
                None,
                None,
                None,
            );
            original.name = "Original quick setup provider".to_string();
            state.db.save_provider("codex", &original).unwrap();
            state
                .db
                .conn
                .lock()
                .expect("lock database")
                .execute_batch(
                    "CREATE TRIGGER tamper_quick_setup_after_current\n\
                     AFTER UPDATE OF is_current ON providers\n\
                     WHEN NEW.id = 'fyagent-v2-quick-setup-codex'\n\
                       AND NEW.app_type = 'codex'\n\
                       AND NEW.is_current = 1\n\
                       AND NEW.name = 'Requested quick setup provider'\n\
                     BEGIN\n\
                       UPDATE providers\n\
                       SET name = 'tampered-after-current'\n\
                       WHERE id = NEW.id AND app_type = NEW.app_type;\n\
                     END;",
                )
                .expect("install current-trigger tampering");
            let mut requested = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://quick.example.test/v1",
                "safe-test-key",
                None,
                None,
                None,
            );
            requested.name = "Requested quick setup provider".to_string();

            let error = ProviderService::apply_quick_setup(state, AppType::Codex, requested)
                .expect_err("post-current trigger tampering must not report success");

            assert_eq!(
                error.code,
                QuickSetupApplyFailureCode::RollbackPartialStateUnknown
            );
            let edited = state
                .db
                .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                .unwrap()
                .unwrap();
            assert_eq!(edited.name, "tampered-after-current");
            assert_eq!(state.db.get_current_provider("codex").unwrap(), None);
            assert_eq!(fs::read(get_codex_config_path()).unwrap(), original_live);
        });
    }

    #[test]
    #[serial]
    fn quick_setup_compensation_preserves_external_settings_and_pointer_edits() {
        for change_pointer in [false, true] {
            with_test_home(|state, home| {
                let _restore = AppSettingsRestore::replace_with(Default::default());
                let path = home.join(".fyagent/settings.json");
                fs::write(&path, br#"{"currentProviderCodex":"before","unknown":42}"#).unwrap();
                let settings = path.clone();
                // The current-marker write runs after the device pointer was published.
                state.db.conn.lock().unwrap().update_hook(Some(
                    move |action: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
                        if table == "providers" && action == rusqlite::hooks::Action::SQLITE_UPDATE
                        {
                            let mut doc: Value =
                                serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
                            doc["language"] = json!("ja");
                            if change_pointer {
                                doc["currentProviderCodex"] = json!("external");
                            }
                            fs::write(&settings, doc.to_string()).unwrap();
                        }
                    },
                ));
                state
                    .db
                    .conn
                    .lock()
                    .unwrap()
                    .execute_batch(
                        "CREATE TRIGGER reject_current AFTER UPDATE OF is_current ON providers
                     WHEN NEW.is_current=1 BEGIN SELECT RAISE(ABORT,'fixture'); END;",
                    )
                    .unwrap();
                let provider = codex_provider_with_usage(
                    QUICK_SETUP_CODEX_PROVIDER_ID,
                    "https://quick.example.test/v1",
                    "safe-test-key",
                    None,
                    None,
                    None,
                );
                let error = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                    .expect_err("current marker rejected");
                let doc: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
                assert_eq!(doc["unknown"], 42);
                assert_eq!(doc["language"], "ja");
                let expected = if change_pointer { "external" } else { "before" };
                assert_eq!(doc["currentProviderCodex"], expected);
                assert_eq!(
                    crate::settings::get_current_provider(&AppType::Codex).as_deref(),
                    Some(expected)
                );
                assert_eq!(
                    error.code,
                    if change_pointer {
                        QuickSetupApplyFailureCode::RollbackPartialStateUnknown
                    } else {
                        QuickSetupApplyFailureCode::ApplyFailedRolledBack
                    }
                );
                assert!(state
                    .db
                    .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                    .unwrap()
                    .is_none());
            });
        }
    }

    #[test]
    #[serial]
    fn quick_setup_compensation_preserves_changed_database_pointer_and_inserted_row() {
        with_test_home(|state, _| {
            let _restore = AppSettingsRestore::replace_with(Default::default());
            state
                .db
                .save_provider("codex", &managed_codex_provider("other", "account"))
                .unwrap();
            state
                .db
                .conn
                .lock()
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER change_selection AFTER UPDATE OF is_current ON providers
                 WHEN NEW.is_current=1 AND NEW.id='fyagent-v2-quick-setup-codex'
                 BEGIN
                   UPDATE providers SET is_current=0, notes='external' WHERE id=NEW.id;
                   UPDATE providers SET is_current=1 WHERE id='other';
                 END;",
                )
                .unwrap();
            let provider = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://quick.example.test/v1",
                "safe-test-key",
                None,
                None,
                None,
            );
            let error = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                .expect_err("selection changed");
            assert_eq!(
                error.code,
                QuickSetupApplyFailureCode::RollbackPartialStateUnknown
            );
            assert_eq!(
                state.db.get_current_provider("codex").unwrap().as_deref(),
                Some("other")
            );
            let edited = state
                .db
                .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                .unwrap()
                .unwrap();
            assert_eq!(edited.notes.as_deref(), Some("external"));
            assert_eq!(
                crate::settings::snapshot_current_provider(&AppType::Codex).unwrap(),
                None
            );
        });
    }

    #[test]
    #[serial]
    fn quick_setup_post_write_observation_failure_rolls_back_before_logical_commit() {
        with_test_home(|state, _| {
            let original_live = b"model = \"original\"\n";
            let original_auth = br#"{"OPENAI_API_KEY":"original-key"}"#;
            let original_catalog = br#"{"models":[{"id":"original-model"}]}"#;
            write_test_codex_live_config(original_live);
            fs::write(get_codex_auth_path(), original_auth).unwrap();
            fs::write(get_codex_model_catalog_path(), original_catalog).unwrap();
            let original = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://old.example.test/v1",
                "old-key",
                None,
                None,
                None,
            );
            state.db.save_provider("codex", &original).unwrap();
            let original = state
                .db
                .get_provider_by_id(&original.id, "codex")
                .unwrap()
                .unwrap();
            let original_backup = crate::proxy::types::LiveBackup {
                app_type: "codex".to_string(),
                original_config: "{\"preimage\":true}".to_string(),
                backed_up_at: "2026-08-13T08:09:10+00:00".to_string(),
            };
            futures::executor::block_on(state.db.restore_live_backup(&original_backup)).unwrap();
            state
                .db
                .set_current_provider("codex", QUICK_SETUP_CODEX_PROVIDER_ID)
                .unwrap();
            crate::settings::set_current_provider(
                &AppType::Codex,
                Some(QUICK_SETUP_CODEX_PROVIDER_ID),
            )
            .unwrap();

            let updated = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://new.example.test/v1",
                "new-key",
                None,
                None,
                None,
            );
            QUICK_SETUP_POST_WRITE_READ_FAILURE.store(true, std::sync::atomic::Ordering::SeqCst);
            ProviderService::apply_quick_setup(state, AppType::Codex, updated)
                .expect_err("injected post-write observation must fail atomically");

            assert_eq!(
                state
                    .db
                    .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                    .unwrap()
                    .unwrap()
                    .settings_config,
                original.settings_config
            );
            assert_eq!(
                state.db.get_current_provider("codex").unwrap().as_deref(),
                Some(QUICK_SETUP_CODEX_PROVIDER_ID)
            );
            assert_eq!(fs::read(get_codex_config_path()).unwrap(), original_live);
            assert_eq!(fs::read(get_codex_auth_path()).unwrap(), original_auth);
            assert_eq!(
                fs::read(get_codex_model_catalog_path()).unwrap(),
                original_catalog
            );
            let restored_backup = futures::executor::block_on(state.db.get_live_backup("codex"))
                .unwrap()
                .expect("backup restored");
            assert_eq!(restored_backup.app_type, original_backup.app_type);
            assert_eq!(
                restored_backup.original_config,
                original_backup.original_config
            );
            assert_eq!(restored_backup.backed_up_at, original_backup.backed_up_at);
        });
    }

    #[test]
    #[serial]
    fn quick_setup_rejects_query_and_fragment_urls_before_any_mutation() {
        with_test_home(|state, _| {
            let original_live = b"model = \"original\"\n";
            write_test_codex_live_config(original_live);
            for base_url in [
                "https://quick.example.test/v1?api_key=TEST-SECRET-URL",
                "https://quick.example.test/v1#TEST-SECRET-URL",
                "https://quick.example.test/prefix-TEST-SECRET-URL-suffix/v1",
                "https://quick.example.test/prefix-TEST%2DSECRET%2DURL-suffix/v1",
            ] {
                let provider = codex_provider_with_usage(
                    QUICK_SETUP_CODEX_PROVIDER_ID,
                    base_url,
                    if base_url.contains("prefix-") {
                        "TEST-SECRET-URL"
                    } else {
                        "safe-key"
                    },
                    None,
                    None,
                    None,
                );
                let error = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                    .expect_err("query and fragment material must be rejected");
                assert!(!error.to_string().contains("TEST-SECRET-URL"));
                assert!(state
                    .db
                    .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                    .unwrap()
                    .is_none());
                assert_eq!(state.db.get_current_provider("codex").unwrap(), None);
                assert_eq!(fs::read(get_codex_config_path()).unwrap(), original_live);
            }
        });
    }

    #[test]
    #[serial]
    fn live_reprojection_and_update_paths_wait_for_the_shared_provider_guard() {
        with_test_home(|state, _| {
            let mut provider = codex_provider_with_usage(
                "official-codex",
                "https://official.example.test/v1",
                "official-key",
                None,
                None,
                None,
            );
            provider.category = Some("official".to_string());
            provider.settings_config["config"] = json!("model = 'gpt-5'\n");
            state.db.save_provider("codex", &provider).unwrap();
            state
                .db
                .set_current_provider("codex", &provider.id)
                .unwrap();
            crate::settings::set_current_provider(&AppType::Codex, Some(&provider.id)).unwrap();

            std::thread::scope(|scope| {
                let guard =
                    futures::executor::block_on(state.proxy_service.lock_switch_for_app("codex"));
                let (send, receive) = std::sync::mpsc::channel();
                scope.spawn(move || {
                    send.send(reapply_current_codex_official_live(state))
                        .unwrap();
                });
                assert!(receive
                    .recv_timeout(std::time::Duration::from_millis(75))
                    .is_err());
                drop(guard);
                assert!(receive
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap()
                    .unwrap());
            });

            std::thread::scope(|scope| {
                let guard =
                    futures::executor::block_on(state.proxy_service.lock_switch_for_app("codex"));
                let (send, receive) = std::sync::mpsc::channel();
                let mut updated = provider.clone();
                updated.name = "Updated official".to_string();
                scope.spawn(move || {
                    send.send(ProviderService::update(
                        state,
                        AppType::Codex,
                        None,
                        updated,
                    ))
                    .unwrap();
                });
                assert!(receive
                    .recv_timeout(std::time::Duration::from_millis(75))
                    .is_err());
                drop(guard);
                receive
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .expect("guarded current-provider update must not deadlock")
                    .unwrap();
            });
        });
    }

    #[test]
    #[serial]
    fn startup_import_rechecks_eligibility_after_waiting_for_provider_guard() {
        with_test_home(|state, _| {
            std::thread::scope(|scope| {
                let guard = ProviderService::lock_provider_mutation(state, &AppType::Codex);
                let (send, receive) = std::sync::mpsc::channel();
                scope.spawn(move || {
                    send.send(super::import_default_config(state, AppType::Codex))
                        .unwrap();
                });
                assert!(receive
                    .recv_timeout(std::time::Duration::from_millis(75))
                    .is_err());
                state
                    .db
                    .ensure_official_seed_by_id(
                        crate::database::CODEX_OFFICIAL_PROVIDER_ID,
                        AppType::Codex,
                    )
                    .unwrap();
                drop(guard);
                assert!(!receive
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .expect("startup import must finish after guard release")
                    .unwrap());
                assert!(state
                    .db
                    .get_provider_by_id("default", AppType::Codex.as_str())
                    .unwrap()
                    .is_none());
            });
        });
    }

    #[test]
    #[serial]
    fn settings_path_guards_block_quick_setup_until_both_paths_are_frozen() {
        with_test_home(|state, _| {
            let guards =
                futures::executor::block_on(ProviderService::lock_settings_provider_paths(state));
            let provider = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://path-lock.example.test/v1",
                "path-lock-test-key",
                None,
                None,
                None,
            );
            std::thread::scope(|scope| {
                let (send, receive) = std::sync::mpsc::channel();
                scope.spawn(move || {
                    send.send(ProviderService::apply_quick_setup(
                        state,
                        AppType::Codex,
                        provider,
                    ))
                    .unwrap();
                });
                assert!(receive
                    .recv_timeout(std::time::Duration::from_millis(75))
                    .is_err());
                drop(guards);
                receive
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .expect("quick setup must finish after settings releases path guards")
                    .unwrap();
            });
        });
    }

    #[test]
    #[serial]
    fn concurrent_quick_setups_leave_one_complete_request_in_db_current_and_live() {
        with_test_home(|state, _| {
            let mut first = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://first.example.test/v1",
                "first-secret-key",
                None,
                None,
                None,
            );
            first.settings_config["config"] = Value::String(
                "model = \"grok-4.5\"\nmodel_provider = \"custom\"\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"https://first.example.test/v1\"\nwire_api = \"responses\"\nsupports_websockets = true\n"
                    .to_string(),
            );
            let mut second = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://second.example.test/v1",
                "second-secret-key",
                None,
                None,
                None,
            );
            second.settings_config["config"] = Value::String(
                "model = \"gpt-5.6-sol\"\nmodel_provider = \"custom\"\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"https://second.example.test/v1\"\nwire_api = \"responses\"\nsupports_websockets = true\n"
                    .to_string(),
            );

            let (first_result, second_result) = std::thread::scope(|scope| {
                let first = scope
                    .spawn(|| ProviderService::apply_quick_setup(state, AppType::Codex, first));
                let second = scope
                    .spawn(|| ProviderService::apply_quick_setup(state, AppType::Codex, second));
                (
                    first.join().unwrap().unwrap(),
                    second.join().unwrap().unwrap(),
                )
            });
            assert_eq!(
                first_result.warning_codes,
                vec![crate::codex_config::CODEX_WEBSOCKET_NON_GPT_MODEL_WARNING],
                "the first response must retain warnings for the first guarded request"
            );
            assert!(
                second_result.warning_codes.is_empty(),
                "the second response must retain warnings for the second guarded request"
            );

            let stored = state
                .db
                .get_provider_by_id(QUICK_SETUP_CODEX_PROVIDER_ID, "codex")
                .unwrap()
                .unwrap();
            assert_eq!(
                state.db.get_current_provider("codex").unwrap().as_deref(),
                Some(QUICK_SETUP_CODEX_PROVIDER_ID)
            );
            assert_eq!(
                crate::settings::get_current_provider(&AppType::Codex).as_deref(),
                Some(QUICK_SETUP_CODEX_PROVIDER_ID)
            );
            let stored_config = stored.settings_config["config"].as_str().unwrap();
            let live_config = fs::read_to_string(get_codex_config_path()).unwrap();
            assert!(stored.settings_config["auth"]
                .get("OPENAI_API_KEY")
                .is_none());
            let resolved = ProviderCredentials::resolve(&state.db, "codex", &stored).unwrap();
            let stored_key = resolved.settings_config["auth"]["OPENAI_API_KEY"]
                .as_str()
                .unwrap();
            assert!(
                !get_codex_auth_path().exists(),
                "Quick Setup must not create auth.json for a third-party key"
            );
            for candidate in ["first.example.test", "second.example.test"] {
                assert_eq!(
                    stored_config.contains(candidate),
                    live_config.contains(candidate),
                    "DB and live must describe the same winning request"
                );
            }
            assert!(
                live_config.contains(&format!("experimental_bearer_token = \"{stored_key}\"")),
                "Quick Setup must project the provider key into config.toml"
            );
        });
    }

    #[test]
    #[serial]
    fn repeated_quick_setup_reports_unchanged_after_identical_mcp_reprojection() {
        with_test_home(|state, _| {
            state
                .db
                .save_mcp_server(&crate::app_config::McpServer {
                    id: "quick-final-same".to_string(),
                    name: "Quick final same".to_string(),
                    server: json!({ "command": "echo", "args": ["same"] }),
                    apps: crate::app_config::McpApps {
                        codex: true,
                        ..Default::default()
                    },
                    description: None,
                    homepage: None,
                    docs: None,
                    tags: Vec::new(),
                })
                .unwrap();
            let provider = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://same.example.test/v1",
                "same-secret-key",
                None,
                None,
                None,
            );
            ProviderService::apply_quick_setup(state, AppType::Codex, provider.clone())
                .expect("seed quick setup with MCP projection");
            let before = fs::read(get_codex_config_path()).unwrap();

            let repeated = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                .expect("repeat identical quick setup");

            assert!(
                !repeated.live_config_changed,
                "intermediate Provider rewrite must not hide an identical final MCP projection"
            );
            assert_eq!(fs::read(get_codex_config_path()).unwrap(), before);
        });
    }

    #[test]
    #[serial]
    fn codex_quick_setup_patches_owned_fields_and_keeps_one_exact_preimage_backup() {
        with_test_home(|state, _| {
            let config_path = get_codex_config_path();
            let auth_path = get_codex_auth_path();
            fs::create_dir_all(config_path.parent().unwrap()).unwrap();
            let original_config = r#"# keep-user-comment
model_provider = "OpenAI"
model = "gpt-old"
review_model = "gpt-review"
disable_response_storage = false

[model_providers.OpenAI]
name = "OpenAI"
base_url = "https://old.example.test/v1"
wire_api = "responses"

[model_providers.custom]
name = "Old custom"
base_url = "https://old-custom.example.test/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = true
experimental_bearer_token = "old-token"
custom_user_field = "keep-me"
http_headers = { "x-user-header" = "keep-me" }

[features]
plugins = true

[mcp_servers.user_owned]
command = "echo"
args = ["keep"]
"#;
            fs::write(&config_path, original_config).unwrap();
            let original_auth = serde_json::json!({
                "OPENAI_API_KEY": "old-key",
                "tokens": { "access_token": "keep-login" },
                "account_id": "keep-account"
            });
            let original_auth_bytes = serde_json::to_vec_pretty(&original_auth).unwrap();
            fs::write(&auth_path, &original_auth_bytes).unwrap();

            let desired_config = r#"model_provider = "custom"
model = "gpt-new"

[model_providers.custom]
name = "FyAgent Codex"
base_url = "https://new.example.test/v1"
wire_api = "responses"
requires_openai_auth = true
"#;
            let mut provider = Provider::with_id(
                QUICK_SETUP_CODEX_PROVIDER_ID.to_string(),
                "FyAgent Codex".to_string(),
                json!({
                    "auth": { "OPENAI_API_KEY": "new-key" },
                    "config": desired_config,
                }),
                None,
            );
            provider.category = Some("custom".to_string());
            provider.meta = Some(ProviderMeta {
                image_extension_configured: Some(true),
                ..Default::default()
            });

            ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                .expect("targeted quick setup");

            let live = fs::read_to_string(&config_path).unwrap();
            let parsed: toml::Value = toml::from_str(&live).unwrap();
            assert!(live.contains("# keep-user-comment"));
            assert_eq!(parsed["review_model"].as_str(), Some("gpt-review"));
            assert_eq!(parsed["disable_response_storage"].as_bool(), Some(false));
            assert_eq!(parsed["features"]["plugins"].as_bool(), Some(true));
            assert_eq!(
                parsed["mcp_servers"]["user_owned"]["command"].as_str(),
                Some("echo")
            );
            assert_eq!(
                parsed["model_providers"]["OpenAI"]["base_url"].as_str(),
                Some("https://old.example.test/v1")
            );
            let custom = &parsed["model_providers"]["custom"];
            assert_eq!(
                custom["base_url"].as_str(),
                Some("https://new.example.test/v1")
            );
            assert_eq!(custom["custom_user_field"].as_str(), Some("keep-me"));
            assert_eq!(
                custom["http_headers"]["x-user-header"].as_str(),
                Some("keep-me")
            );
            assert!(custom.get("supports_websockets").is_none());
            assert_eq!(
                custom["experimental_bearer_token"].as_str(),
                Some("new-key")
            );

            let live_auth: Value = serde_json::from_slice(&fs::read(&auth_path).unwrap()).unwrap();
            assert_eq!(live_auth["OPENAI_API_KEY"], "old-key");
            assert_eq!(live_auth["tokens"]["access_token"], "keep-login");
            assert_eq!(live_auth["account_id"], "keep-account");

            assert_eq!(
                fs::read(crate::config::rolling_backup_path(&config_path)).unwrap(),
                original_config.as_bytes()
            );
            assert!(
                !crate::config::rolling_backup_path(&auth_path).exists(),
                "config-only Quick Setup must not rewrite or back up auth.json"
            );
        });
    }

    #[test]
    #[serial]
    fn codex_quick_setup_preserves_official_auth_via_provider_bearer_when_configured() {
        with_test_home(|state, _| {
            let previous_settings = crate::settings::get_settings();
            let _settings = AppSettingsRestore::replace_with(crate::settings::AppSettings {
                preserve_codex_official_auth_on_switch: true,
                ..previous_settings
            });
            let config_path = get_codex_config_path();
            let auth_path = get_codex_auth_path();
            fs::create_dir_all(config_path.parent().unwrap()).unwrap();
            let original_auth = br#"{
  "auth_mode": "chatgpt",
  "tokens": { "access_token": "keep-login" }
}"#;
            fs::write(&auth_path, original_auth).unwrap();
            fs::write(
                &config_path,
                "model_provider = \"OpenAI\"\nmodel = \"gpt-old\"\n",
            )
            .unwrap();

            let desired_config = r#"model_provider = "custom"
model = "gpt-new"

[model_providers.custom]
name = "FyAgent Codex"
base_url = "https://new.example.test/v1"
wire_api = "responses"
requires_openai_auth = true
"#;
            let mut provider = Provider::with_id(
                QUICK_SETUP_CODEX_PROVIDER_ID.to_string(),
                "FyAgent Codex".to_string(),
                json!({
                    "auth": { "OPENAI_API_KEY": "provider-key" },
                    "config": desired_config,
                }),
                None,
            );
            provider.category = Some("custom".to_string());
            provider.meta = Some(ProviderMeta {
                image_extension_configured: Some(true),
                ..Default::default()
            });

            let targets = ProviderService::quick_setup_write_targets(&AppType::Codex).unwrap();
            assert_eq!(targets.len(), 1);
            assert_eq!(
                targets[0].path,
                crate::config::display_user_path(&config_path)
            );

            ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                .expect("config-only quick setup");
            assert_eq!(fs::read(&auth_path).unwrap(), original_auth);
            assert!(!crate::config::rolling_backup_path(&auth_path).exists());

            let live = fs::read_to_string(&config_path).unwrap();
            let parsed: toml::Value = toml::from_str(&live).unwrap();
            assert_eq!(
                parsed["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
                Some("provider-key")
            );
        });
    }

    #[test]
    #[serial]
    fn codex_quick_setup_config_only_preservation_does_not_parse_untouched_auth() {
        with_test_home(|state, _| {
            let previous_settings = crate::settings::get_settings();
            let _settings = AppSettingsRestore::replace_with(crate::settings::AppSettings {
                preserve_codex_official_auth_on_switch: true,
                ..previous_settings
            });
            let config_path = get_codex_config_path();
            let auth_path = get_codex_auth_path();
            fs::create_dir_all(config_path.parent().unwrap()).unwrap();
            let opaque_auth_bytes = b"not-json-auth-owned-by-codex";
            fs::write(&auth_path, opaque_auth_bytes).unwrap();
            fs::write(
                &config_path,
                "model_provider = \"OpenAI\"\nmodel = \"gpt-old\"\n",
            )
            .unwrap();

            let mut provider = Provider::with_id(
                QUICK_SETUP_CODEX_PROVIDER_ID.to_string(),
                "FyAgent Codex".to_string(),
                json!({
                    "auth": { "OPENAI_API_KEY": "provider-key" },
                    "config": "model_provider = \"custom\"\nmodel = \"gpt-new\"\n\n[model_providers.custom]\nname = \"FyAgent Codex\"\nbase_url = \"https://new.example.test/v1\"\nwire_api = \"responses\"\nrequires_openai_auth = true\n",
                }),
                None,
            );
            provider.category = Some("custom".to_string());

            ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                .expect("config-only quick setup must not parse untouched auth");

            assert_eq!(fs::read(&auth_path).unwrap(), opaque_auth_bytes);
            assert!(!crate::config::rolling_backup_path(&auth_path).exists());
            let live = fs::read_to_string(&config_path).unwrap();
            let parsed: toml::Value = toml::from_str(&live).unwrap();
            assert_eq!(parsed["model"].as_str(), Some("gpt-new"));
            assert_eq!(
                parsed["model_providers"]["custom"]["experimental_bearer_token"].as_str(),
                Some("provider-key")
            );
        });
    }

    #[test]
    #[serial]
    fn claude_quick_setup_preserves_unrelated_settings_and_env() {
        with_test_home(|state, _| {
            let path = crate::config::get_claude_settings_path();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let original = br#"{
  "permissions": { "allow": ["Read"] },
  "env": { "PATH": "/custom/bin", "KEEP_ME": "yes", "ANTHROPIC_MODEL": "old" }
}"#;
            fs::write(&path, original).unwrap();
            let mut provider = Provider::with_id(
                QUICK_SETUP_CLAUDE_PROVIDER_ID.to_string(),
                "FyAgent Claude".to_string(),
                json!({
                    "env": {
                        "ANTHROPIC_BASE_URL": "https://new.example.test",
                        "ANTHROPIC_AUTH_TOKEN": "new-key",
                        "ANTHROPIC_MODEL": "new-model"
                    }
                }),
                None,
            );
            provider.category = Some("custom".to_string());

            ProviderService::apply_quick_setup(state, AppType::Claude, provider)
                .expect("targeted Claude quick setup");
            let live: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(live["permissions"]["allow"][0], "Read");
            assert_eq!(live["env"]["PATH"], "/custom/bin");
            assert_eq!(live["env"]["KEEP_ME"], "yes");
            assert_eq!(live["env"]["ANTHROPIC_MODEL"], "new-model");
            assert_eq!(
                fs::read(crate::config::rolling_backup_path(&path)).unwrap(),
                original
            );
        });
    }

    #[test]
    #[serial]
    fn grok_quick_setup_preserves_other_models_and_unrelated_tables() {
        with_test_home(|state, _| {
            let path = crate::grok_config::get_grok_config_path();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let original = r#"[models]
default = "old-model"

[model.old-model]
model = "old-model"
base_url = "https://old.example.test/v1"
name = "Old"
api_key = "old-key"
api_backend = "responses"
context_window = 131072

[model.new-model]
model = "new-model"
base_url = "https://previous.example.test/v1"
name = "Previous"
api_key = "previous-key"
api_backend = "responses"
context_window = 131072
user_note = "keep-me"

[mcp_servers.user_owned]
command = "echo"
"#;
            fs::write(&path, original).unwrap();
            let desired = r#"[models]
default = "new-model"

[model.new-model]
model = "new-model"
base_url = "https://new.example.test/v1"
name = "New"
api_key = "new-key"
api_backend = "responses"
context_window = 262144
"#;
            let mut provider = Provider::with_id(
                QUICK_SETUP_GROKBUILD_PROVIDER_ID.to_string(),
                "FyAgent Grok Build".to_string(),
                json!({ "config": desired }),
                None,
            );
            provider.category = Some("custom".to_string());

            ProviderService::apply_quick_setup(state, AppType::GrokBuild, provider)
                .expect("targeted Grok quick setup");
            let live = fs::read_to_string(&path).unwrap();
            let parsed: toml::Value = toml::from_str(&live).unwrap();
            assert_eq!(parsed["models"]["default"].as_str(), Some("new-model"));
            assert_eq!(
                parsed["model"]["old-model"]["base_url"].as_str(),
                Some("https://old.example.test/v1")
            );
            assert_eq!(
                parsed["model"]["new-model"]["user_note"].as_str(),
                Some("keep-me")
            );
            assert_eq!(
                parsed["mcp_servers"]["user_owned"]["command"].as_str(),
                Some("echo")
            );
            assert_eq!(
                fs::read(crate::config::rolling_backup_path(&path)).unwrap(),
                original.as_bytes()
            );
        });
    }

    #[test]
    #[serial]
    fn quick_setup_backup_failure_leaves_primary_unchanged() {
        with_test_home(|state, _| {
            let path = crate::config::get_claude_settings_path();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let original = br#"{"env":{"KEEP_ME":"yes"}}"#;
            fs::write(&path, original).unwrap();
            let backup_path = crate::config::rolling_backup_path(&path);
            fs::create_dir_all(&backup_path).unwrap();
            let mut provider = Provider::with_id(
                QUICK_SETUP_CLAUDE_PROVIDER_ID.to_string(),
                "FyAgent Claude".to_string(),
                json!({
                    "env": {
                        "ANTHROPIC_BASE_URL": "https://new.example.test",
                        "ANTHROPIC_AUTH_TOKEN": "new-key",
                        "ANTHROPIC_MODEL": "new-model"
                    }
                }),
                None,
            );
            provider.category = Some("custom".to_string());

            assert!(ProviderService::apply_quick_setup(state, AppType::Claude, provider).is_err());
            assert_eq!(fs::read(&path).unwrap(), original);
        });
    }

    #[test]
    #[serial]
    fn quick_setup_reports_change_created_only_by_final_mcp_reprojection() {
        with_test_home(|state, _| {
            let provider = codex_provider_with_usage(
                QUICK_SETUP_CODEX_PROVIDER_ID,
                "https://mcp-final.example.test/v1",
                "mcp-final-secret-key",
                None,
                None,
                None,
            );
            ProviderService::apply_quick_setup(state, AppType::Codex, provider.clone())
                .expect("seed Provider-only live config");
            let before = fs::read_to_string(get_codex_config_path()).unwrap();
            assert!(!before.contains("quick_final_added"));
            state
                .db
                .save_mcp_server(&crate::app_config::McpServer {
                    id: "quick_final_added".to_string(),
                    name: "Quick final added".to_string(),
                    server: json!({ "command": "echo", "args": ["added"] }),
                    apps: crate::app_config::McpApps {
                        codex: true,
                        ..Default::default()
                    },
                    description: None,
                    homepage: None,
                    docs: None,
                    tags: Vec::new(),
                })
                .unwrap();

            let result = ProviderService::apply_quick_setup(state, AppType::Codex, provider)
                .expect("quick setup with newly authoritative MCP projection");
            let after = fs::read_to_string(get_codex_config_path()).unwrap();

            assert!(result.live_config_changed);
            assert!(after.contains("quick_final_added"));
        });
    }

    #[test]
    #[serial]
    fn update_preserves_usage_credentials_that_only_match_previous_config() {
        with_test_home(|state, _| {
            let provider = codex_provider_with_usage(
                "codex-usage-old",
                "https://api.a.example/v1/",
                "sk-a",
                Some("sk-a"),
                Some("https://api.a.example/v1/"),
                None,
            );
            state
                .db
                .save_provider(AppType::Codex.as_str(), &provider)
                .expect("seed provider with explicit usage credentials");

            let mut updated = provider.clone();
            updated.settings_config = codex_settings("https://api.b.example/v1/", "sk-b");

            ProviderService::update(state, AppType::Codex, None, updated)
                .expect("update provider main credentials");

            let saved = state
                .db
                .get_provider_by_id("codex-usage-old", AppType::Codex.as_str())
                .expect("query updated provider")
                .expect("updated provider should exist");
            let serialized = serde_json::to_string(&saved).unwrap();
            for secret in [
                "sk-main", "sk-usage", "sk-plan", "sk-a", "ak-test", "sk-test",
            ] {
                assert!(!serialized.contains(secret));
            }
            let saved = ProviderCredentials::resolve(&state.db, "codex", &saved).unwrap();
            let script = saved
                .meta
                .as_ref()
                .and_then(|meta| meta.usage_script.as_ref())
                .expect("usage script should remain");

            assert_eq!(script.api_key.as_deref(), Some("sk-a"));
            assert_eq!(
                script.base_url.as_deref(),
                Some("https://api.a.example/v1/")
            );
            assert_eq!(
                saved.resolve_usage_credentials(&AppType::Codex),
                ("https://api.b.example/v1".to_string(), "sk-b".to_string())
            );
        });
    }

    #[test]
    #[serial]
    fn copied_provider_uses_edited_credentials_after_add_clears_mirrored_usage_credentials() {
        with_test_home(|state, _| {
            let copied_provider = codex_provider_with_usage(
                "codex-copy",
                "https://api.a.example/v1/",
                "sk-a",
                Some("sk-a"),
                Some("https://api.a.example/v1/"),
                None,
            );

            ProviderService::add(state, AppType::Codex, copied_provider, false)
                .expect("add copied provider");

            let saved_after_add = state
                .db
                .get_provider_by_id("codex-copy", AppType::Codex.as_str())
                .expect("query copied provider")
                .expect("copied provider should exist");
            let script_after_add = saved_after_add
                .meta
                .as_ref()
                .and_then(|meta| meta.usage_script.as_ref())
                .expect("usage script should remain");
            assert_eq!(script_after_add.api_key, None);
            assert_eq!(script_after_add.base_url, None);

            let mut edited_provider = saved_after_add.clone();
            edited_provider.settings_config = codex_settings("https://api.b.example/v1/", "sk-b");

            ProviderService::update(state, AppType::Codex, None, edited_provider)
                .expect("edit copied provider credentials");

            let saved_after_update = state
                .db
                .get_provider_by_id("codex-copy", AppType::Codex.as_str())
                .expect("query edited provider")
                .expect("edited provider should exist");
            let script_after_update = saved_after_update
                .meta
                .as_ref()
                .and_then(|meta| meta.usage_script.as_ref())
                .expect("usage script should remain");

            assert_eq!(script_after_update.api_key, None);
            assert_eq!(script_after_update.base_url, None);
            assert_eq!(
                ProviderCredentials::resolve(&state.db, "codex", &saved_after_update)
                    .unwrap()
                    .resolve_usage_credentials(&AppType::Codex),
                ("https://api.b.example/v1".to_string(), "sk-b".to_string())
            );
        });
    }

    #[test]
    #[serial]
    fn update_clears_usage_credentials_that_match_current_config() {
        with_test_home(|state, _| {
            let provider = codex_provider_with_usage(
                "codex-current",
                "https://api.a.example/v1",
                "sk-a",
                Some("sk-usage"),
                Some("https://usage.example/api"),
                None,
            );
            state
                .db
                .save_provider(AppType::Codex.as_str(), &provider)
                .expect("seed provider with distinct usage credentials");

            let mut updated = provider.clone();
            updated.settings_config = codex_settings("https://api.b.example/v1/", "sk-b");
            updated.meta = Some(ProviderMeta {
                usage_script: Some(usage_script_with_credentials(
                    Some(" sk-b "),
                    Some(" https://api.b.example/v1/ "),
                    None,
                )),
                ..Default::default()
            });

            ProviderService::update(state, AppType::Codex, None, updated)
                .expect("update provider with redundant usage credentials");

            let saved = state
                .db
                .get_provider_by_id("codex-current", AppType::Codex.as_str())
                .expect("query updated provider")
                .expect("updated provider should exist");
            let script = saved
                .meta
                .as_ref()
                .and_then(|meta| meta.usage_script.as_ref())
                .expect("usage script should remain");

            assert_eq!(script.api_key, None);
            assert_eq!(script.base_url, None);
        });
    }

    #[test]
    #[serial]
    fn add_preserves_distinct_usage_credentials() {
        with_test_home(|state, _| {
            let provider = codex_provider_with_usage(
                "codex-distinct",
                "https://api.main.example/v1",
                "sk-main",
                Some("sk-usage"),
                Some("https://usage.example/api"),
                None,
            );

            ProviderService::add(state, AppType::Codex, provider, false).expect("add provider");

            let saved = state
                .db
                .get_provider_by_id("codex-distinct", AppType::Codex.as_str())
                .expect("query saved provider")
                .expect("saved provider should exist");
            let serialized = serde_json::to_string(&saved).unwrap();
            for secret in [
                "sk-main", "sk-usage", "sk-plan", "sk-a", "ak-test", "sk-test",
            ] {
                assert!(!serialized.contains(secret));
            }
            let saved = ProviderCredentials::resolve(&state.db, "codex", &saved).unwrap();
            let script = saved
                .meta
                .as_ref()
                .and_then(|meta| meta.usage_script.as_ref())
                .expect("usage script should remain");

            assert_eq!(script.api_key.as_deref(), Some("sk-usage"));
            assert_eq!(
                script.base_url.as_deref(),
                Some("https://usage.example/api")
            );
        });
    }

    #[test]
    #[serial]
    fn add_does_not_clear_token_plan_credentials() {
        with_test_home(|state, _| {
            let provider = codex_provider_with_usage(
                "codex-token-plan",
                "https://api.plan.example/v1",
                "sk-plan",
                Some("sk-plan"),
                Some("https://api.plan.example/v1"),
                Some("token_plan"),
            );

            ProviderService::add(state, AppType::Codex, provider, false).expect("add provider");

            let saved = state
                .db
                .get_provider_by_id("codex-token-plan", AppType::Codex.as_str())
                .expect("query saved provider")
                .expect("saved provider should exist");
            let serialized = serde_json::to_string(&saved).unwrap();
            for secret in [
                "sk-main", "sk-usage", "sk-plan", "sk-a", "ak-test", "sk-test",
            ] {
                assert!(!serialized.contains(secret));
            }
            let saved = ProviderCredentials::resolve(&state.db, "codex", &saved).unwrap();
            let script = saved
                .meta
                .as_ref()
                .and_then(|meta| meta.usage_script.as_ref())
                .expect("usage script should remain");

            assert_eq!(script.api_key.as_deref(), Some("sk-plan"));
            assert_eq!(
                script.base_url.as_deref(),
                Some("https://api.plan.example/v1")
            );
            assert_eq!(script.access_key_id.as_deref(), Some("ak-test"));
            assert_eq!(script.secret_access_key.as_deref(), Some("sk-test"));
        });
    }

    #[test]
    fn validate_provider_settings_rejects_missing_auth() {
        let provider = Provider::with_id(
            "codex".into(),
            "Codex".into(),
            json!({ "config": "base_url = \"https://example.com\"" }),
            None,
        );
        let err = ProviderService::validate_provider_settings(&AppType::Codex, &provider)
            .expect_err("missing auth should be rejected");
        assert!(
            err.to_string().contains("auth"),
            "expected auth error, got {err:?}"
        );
    }

    #[test]
    #[serial]
    fn update_managed_codex_subscription_model_catalog_without_inline_auth() {
        with_test_home(|state, _| {
            crate::settings::reload_settings().expect("reload settings");
            let mut provider = managed_codex_provider("managed-model-catalog", "test-account");
            provider.category = Some("third_party".into());
            let meta = provider.meta.as_mut().expect("managed metadata");
            meta.provider_type = Some("codex_oauth".into());
            meta.image_extension_configured = Some(true);
            provider.settings_config["config"] = json!(format!(
                "model_provider = \"fyagent_chatgpt\"\nmodel = \"gpt-6-sol\"\n\n[model_providers.fyagent_chatgpt]\nname = \"ChatGPT subscription\"\nbase_url = \"{}\"\nwire_api = \"responses\"\nhttp_headers = {{ \"{}\" = \"{}\" }}\n",
                crate::proxy::providers::CHATGPT_CODEX_BASE_URL,
                crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER,
                crate::codex_config::CODEX_IMAGE_EXTENSION_VALUE,
            ));
            assert!(ProviderService::managed_proxy_codex_shape_is_valid(
                &provider
            ));
            state
                .db
                .save_provider("codex", &provider)
                .expect("seed subscription draft");
            assert!(
                crate::settings::get_effective_current_provider(&state.db, &AppType::Codex)
                    .expect("current provider")
                    .is_none()
            );

            let mut provider = ProviderService::list(state, AppType::Codex)
                .expect("list renderer providers")
                .shift_remove(&provider.id)
                .expect("renderer subscription draft");
            provider.settings_config["modelCatalog"] = json!({
                "models": [{"model": "gpt-6-sol"}]
            });
            ProviderService::update(state, AppType::Codex, None, provider.clone())
                .expect("save managed subscription model catalog");

            let saved = state
                .db
                .get_provider_by_id(&provider.id, "codex")
                .expect("read saved provider")
                .expect("saved subscription draft");
            assert_eq!(saved.settings_config["auth"], json!({}));
            assert_eq!(
                saved.settings_config["modelCatalog"],
                provider.settings_config["modelCatalog"]
            );
            assert_eq!(
                serde_json::to_value(
                    saved
                        .meta
                        .as_ref()
                        .and_then(|meta| meta.auth_binding.as_ref())
                )
                .unwrap(),
                serde_json::to_value(
                    provider
                        .meta
                        .as_ref()
                        .and_then(|meta| meta.auth_binding.as_ref())
                )
                .unwrap(),
            );
            assert!(ProviderService::managed_proxy_codex_shape_is_valid(&saved));
            assert_eq!(
                crate::codex_config::analyze_codex_provider_features(&saved, false).image_extension,
                crate::codex_config::CodexImageExtensionState::On
            );
        });
    }

    #[test]
    #[serial]
    fn add_accepts_multiple_unbound_codex_official_cards() {
        with_test_home(|state, _| {
            crate::settings::reload_settings().expect("reload settings");
            state
                .db
                .init_default_official_providers()
                .expect("seed official providers");
            let fixed_id = crate::database::CODEX_OFFICIAL_PROVIDER_ID;
            state
                .db
                .set_current_provider(AppType::Codex.as_str(), fixed_id)
                .expect("set database current");
            crate::settings::set_current_provider(&AppType::Codex, Some(fixed_id))
                .expect("set local current");

            for id in ["follow-login-a", "follow-login-b"] {
                let mut provider = Provider::with_id(
                    id.to_string(),
                    id.to_string(),
                    json!({ "auth": {}, "config": "" }),
                    None,
                );
                provider.category = Some("official".to_string());
                ProviderService::add(state, AppType::Codex, provider, false)
                    .expect("add unbound Official card");
            }

            let providers = state
                .db
                .get_all_providers(AppType::Codex.as_str())
                .expect("read providers");
            assert!(providers.contains_key("follow-login-a"));
            assert!(providers.contains_key("follow-login-b"));
        });
    }

    #[test]
    #[serial]
    fn update_keeps_official_provider_id_when_binding_and_unbinding() {
        with_test_home(|state, _| {
            crate::settings::reload_settings().expect("reload settings");
            tauri::async_runtime::block_on(async {
                state
                    .codex_oauth_manager
                    .add_test_account_with_user_identity(
                        "acct-managed",
                        "managed-access-token",
                        "managed-user",
                    )
                    .await
                    .expect("seed managed account");
            });

            let provider_id = crate::database::CODEX_OFFICIAL_PROVIDER_ID;
            let mut unbound = Provider::with_id(
                provider_id.to_string(),
                "OpenAI Official".to_string(),
                json!({ "auth": {}, "config": "" }),
                None,
            );
            unbound.category = Some("official".to_string());
            state
                .db
                .save_provider(AppType::Codex.as_str(), &unbound)
                .expect("save unbound card");
            state
                .db
                .set_current_provider(AppType::Codex.as_str(), provider_id)
                .expect("set database current");
            crate::settings::set_current_provider(&AppType::Codex, Some(provider_id))
                .expect("set local current");

            let mut bound = managed_codex_provider(provider_id, "acct-managed");
            bound.name = unbound.name.clone();
            ProviderService::update(state, AppType::Codex, Some(provider_id), bound)
                .expect("bind managed account");

            let saved_bound = state
                .db
                .get_provider_by_id(provider_id, AppType::Codex.as_str())
                .expect("query bound card")
                .expect("bound card should keep its ID");
            assert_eq!(
                ProviderService::managed_codex_oauth_account_id(&saved_bound).as_deref(),
                Some("acct-managed")
            );
            assert_eq!(
                state
                    .db
                    .get_current_provider(AppType::Codex.as_str())
                    .expect("read database current")
                    .as_deref(),
                Some(provider_id)
            );
            assert_eq!(
                crate::settings::get_current_provider(&AppType::Codex).as_deref(),
                Some(provider_id)
            );

            unbound.settings_config["config"] = Value::String(
                crate::codex_config::inject_codex_unified_session_bucket("")
                    .expect("inject live-only unified session route"),
            );
            ProviderService::update(state, AppType::Codex, Some(provider_id), unbound)
                .expect("unbind managed account");

            let saved_unbound = state
                .db
                .get_provider_by_id(provider_id, AppType::Codex.as_str())
                .expect("query unbound card")
                .expect("unbound card should keep its ID");
            assert!(ProviderService::managed_codex_oauth_account_id(&saved_unbound).is_none());
            assert_eq!(saved_unbound.settings_config["config"], json!(""));
            assert_eq!(
                state
                    .db
                    .get_current_provider(AppType::Codex.as_str())
                    .expect("read database current")
                    .as_deref(),
                Some(provider_id)
            );
            assert_eq!(
                crate::settings::get_current_provider(&AppType::Codex).as_deref(),
                Some(provider_id)
            );
        });
    }

    #[test]
    fn extract_gemini_common_config_strips_credentials_keeps_shareable() {
        // Gemini 的共享片段会被 deep-merge 回**其它** Gemini 供应商的 env
        // (live.rs::apply_common_config_to_settings)，因此任何凭据都不得进入片段。
        // 之前这里只硬编码跳过 GEMINI_API_KEY/GOOGLE_GEMINI_BASE_URL，而
        // GOOGLE_API_KEY 是 provider.rs 认可的一等 Gemini 凭据 → 会泄露到别的供应商。
        let settings = json!({
            "env": {
                "GEMINI_API_KEY": "g-gem",
                "GEMINI_MODEL": "gemini-2.5-pro",
                "GOOGLE_CLOUD_PROJECT": "provider-project",
                "GEMINI_CLI_USE_COMPUTE_ADC": "true",
                "GOOGLE_API_KEY": "g-legacy-real-key",
                "GOOGLE_GEMINI_BASE_URL": "https://gemini.example",
                "GOOGLE_APPLICATION_CREDENTIALS": "/path/creds.json",
                "SOME_PROXY_AUTH_TOKEN": "tok-proxy",
                // 可共享的非机密配置必须保留
                "GEMINI_TIMEOUT_MS": "30000"
            }
        });

        let snippet = ProviderService::extract_common_config_snippet_from_settings(
            AppType::Gemini,
            &settings,
        )
        .expect("extract should work");
        let value: Value = serde_json::from_str(&snippet).expect("snippet is valid JSON");

        for leaked in [
            "GEMINI_API_KEY",
            "GEMINI_MODEL",
            "GOOGLE_GEMINI_BASE_URL",
            "GOOGLE_CLOUD_PROJECT",
            "GEMINI_CLI_USE_COMPUTE_ADC",
            "GOOGLE_API_KEY",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "SOME_PROXY_AUTH_TOKEN",
        ] {
            assert!(
                value.get(leaked).is_none(),
                "provider field {leaked} must not leak into the shared Gemini snippet"
            );
        }
        assert_eq!(
            value.get("GEMINI_TIMEOUT_MS").and_then(|v| v.as_str()),
            Some("30000"),
            "shareable non-secret config must be preserved"
        );
    }

    /// 造一个「已被污染」的现场：片段里带 A 账号的凭据 + 一个合法可共享键。
    #[test]
    fn sensitive_key_matcher_covers_common_credential_namings() {
        for key in [
            // 裸 `_KEY`：最常见的写法，却曾被"只枚举 `_API_KEY` 这些子类"漏在外面
            "OPENAI_KEY",
            "GROQ_KEY",
            "XAI_KEY",
            // 不带分隔符的复合写法
            "VOLC_ACCESSKEY",
            "ALIYUN_SECRETKEY",
            "SOME_APITOKEN",
            // personal access token：既不含 TOKEN 也不含 KEY
            "GITHUB_PAT",
            "gitlab_pat",
            // 口令类缩写
            "MYSQL_PWD",
            "DB_PASS",
            "GPG_PASSPHRASE",
            "AWS_CREDS",
        ] {
            assert!(
                ProviderService::is_sensitive_config_key(key),
                "{key} must be treated as a credential"
            );
        }

        // 后缀必须带下划线，不能把正常配置一起卷进来
        for key in [
            "PATH",
            "OLDPWD",
            "GEMINI_COMPAT",
            "SSL_BYPASS",
            "GEMINI_TIMEOUT_MS",
            "CLAUDE_CODE_MAX_OUTPUT_TOKENS",
        ] {
            assert!(
                !ProviderService::is_sensitive_config_key(key),
                "{key} is ordinary shareable config and must not be stripped"
            );
        }
    }

    fn seed_leaked_gemini_state(db: &Arc<Database>) {
        db.set_config_snippet(
            "gemini",
            Some(
                json!({
                    "GOOGLE_API_KEY": "key-A-leaked",
                    "SOME_PROXY_AUTH_TOKEN": "tok-A-leaked",
                    "GEMINI_TIMEOUT_MS": "30000"
                })
                .to_string(),
            ),
        )
        .expect("seed snippet");

        // 受害者 B：泄漏的密钥已经被合并进它的 env
        let victim = Provider::with_id(
            "b".into(),
            "Relay B".into(),
            json!({ "env": {
                "GOOGLE_GEMINI_BASE_URL": "https://relay-b.example",
                "GOOGLE_API_KEY": "key-A-leaked",
                "GEMINI_TIMEOUT_MS": "30000"
            }}),
            None,
        );
        db.save_provider("gemini", &victim).expect("save victim");

        // 供应商 C：自己写了同名键但值不同，不能被误删
        let unrelated = Provider::with_id(
            "c".into(),
            "Own Key C".into(),
            json!({ "env": {
                "GOOGLE_GEMINI_BASE_URL": "https://c.example",
                "GOOGLE_API_KEY": "key-C-owned"
            }}),
            None,
        );
        db.save_provider("gemini", &unrelated).expect("save c");
    }

    /// Saving the active provider while takeover has never been enabled must
    /// rewrite the real live file immediately.
    #[tokio::test]
    #[serial]
    async fn update_current_claude_provider_writes_live_when_proxy_never_enabled() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");

        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        let original = Provider::with_id(
            "p1".into(),
            "Claude A".into(),
            json!({
                "env": {
                    "ANTHROPIC_AUTH_TOKEN": "token-a",
                    "ANTHROPIC_BASE_URL": "https://api.old.example"
                }
            }),
            None,
        );
        db.save_provider("claude", &original)
            .expect("save provider");
        db.set_current_provider("claude", "p1")
            .expect("set current provider");
        crate::settings::set_current_provider(&AppType::Claude, Some("p1"))
            .expect("set local current provider");
        write_live_with_common_config(state.db.as_ref(), &AppType::Claude, &original)
            .expect("seed live file");

        let mut updated = original.clone();
        updated.settings_config["env"]["ANTHROPIC_BASE_URL"] =
            Value::String("https://api.new.example".into());
        ProviderService::update(&state, AppType::Claude, None, updated)
            .expect("update current provider");

        let live: Value = read_json_file(&get_claude_settings_path()).expect("read live");
        assert_eq!(
            live["env"]["ANTHROPIC_BASE_URL"].as_str(),
            Some("https://api.new.example")
        );
    }

    /// A stale backup row must be refreshed but must not divert the live write.
    #[tokio::test]
    #[serial]
    async fn update_current_claude_provider_writes_live_when_backup_row_is_stale() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");

        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        let original = Provider::with_id(
            "p1".into(),
            "Claude A".into(),
            json!({
                "env": {
                    "ANTHROPIC_AUTH_TOKEN": "token-a",
                    "ANTHROPIC_BASE_URL": "https://api.old.example"
                }
            }),
            None,
        );
        db.save_provider("claude", &original)
            .expect("save provider");
        db.set_current_provider("claude", "p1")
            .expect("set current provider");
        crate::settings::set_current_provider(&AppType::Claude, Some("p1"))
            .expect("set local current provider");
        write_live_with_common_config(state.db.as_ref(), &AppType::Claude, &original)
            .expect("seed live file");
        db.save_live_backup(
            "claude",
            &serde_json::to_string(&original.settings_config).expect("serialize backup"),
        )
        .await
        .expect("seed stale backup");
        assert!(!state.proxy_service.is_running().await);

        let mut updated = original.clone();
        updated.settings_config["env"]["ANTHROPIC_BASE_URL"] =
            Value::String("https://api.new.example".into());
        ProviderService::update(&state, AppType::Claude, None, updated)
            .expect("update current provider");

        let live: Value = read_json_file(&get_claude_settings_path()).expect("read live");
        assert_eq!(
            live["env"]["ANTHROPIC_BASE_URL"].as_str(),
            Some("https://api.new.example")
        );
        let backup = db
            .get_live_backup("claude")
            .await
            .expect("read backup")
            .expect("backup remains");
        assert!(backup.original_config.contains("https://api.new.example"));
    }

    /// An enabled flag left behind by an interrupted teardown is not enough to
    /// suppress a live write when neither placeholder nor backup evidence exists.
    #[tokio::test]
    #[serial]
    async fn update_current_claude_provider_ignores_enabled_flag_without_evidence() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");

        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        let original = Provider::with_id(
            "p1".into(),
            "Claude A".into(),
            json!({
                "env": {
                    "ANTHROPIC_AUTH_TOKEN": "token-a",
                    "ANTHROPIC_BASE_URL": "https://api.old.example"
                }
            }),
            None,
        );
        db.save_provider("claude", &original)
            .expect("save provider");
        db.set_current_provider("claude", "p1")
            .expect("set current provider");
        crate::settings::set_current_provider(&AppType::Claude, Some("p1"))
            .expect("set local current provider");
        write_live_with_common_config(state.db.as_ref(), &AppType::Claude, &original)
            .expect("seed live file");
        let mut config = db
            .get_proxy_config_for_app("claude")
            .await
            .expect("read proxy config");
        config.enabled = true;
        db.update_proxy_config_for_app(config)
            .await
            .expect("leave enabled flag set");
        assert!(!state.proxy_service.is_running().await);

        let mut updated = original.clone();
        updated.settings_config["env"]["ANTHROPIC_BASE_URL"] =
            Value::String("https://api.new.example".into());
        ProviderService::update(&state, AppType::Claude, None, updated)
            .expect("update current provider");

        let live: Value = read_json_file(&get_claude_settings_path()).expect("read live");
        assert_eq!(
            live["env"]["ANTHROPIC_BASE_URL"].as_str(),
            Some("https://api.new.example")
        );
    }

    #[tokio::test]
    #[serial]
    async fn scrub_gemini_removes_leaked_credentials_from_snippet_and_providers() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        seed_leaked_gemini_state(&db);

        ProviderService::scrub_leaked_gemini_common_config(&state)
            .await
            .expect("scrub must succeed");

        // 片段：凭据清掉，可共享配置保留
        let snippet = db
            .get_config_snippet("gemini")
            .expect("read snippet")
            .expect("snippet must still exist");
        let snippet: Value = serde_json::from_str(&snippet).expect("valid json");
        assert!(snippet.get("GOOGLE_API_KEY").is_none());
        assert!(snippet.get("SOME_PROXY_AUTH_TOKEN").is_none());
        assert_eq!(
            snippet.get("GEMINI_TIMEOUT_MS").and_then(Value::as_str),
            Some("30000"),
            "shareable config must survive the scrub"
        );

        // 受害者 B：扩散过去的那一份被清掉
        let providers = db.get_all_providers("gemini").expect("providers");
        let victim_env = &providers["b"].settings_config["env"];
        assert!(
            victim_env.get("GOOGLE_API_KEY").is_none(),
            "leaked key must be removed from the victim provider"
        );
        assert_eq!(
            victim_env.get("GEMINI_TIMEOUT_MS").and_then(Value::as_str),
            Some("30000"),
            "non-credential config must not be touched"
        );
    }

    #[tokio::test]
    #[serial]
    async fn scrub_gemini_keeps_a_providers_own_differently_valued_key() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        seed_leaked_gemini_state(&db);

        ProviderService::scrub_leaked_gemini_common_config(&state)
            .await
            .expect("scrub must succeed");

        // 这条最容易写错成「按键名一刀切」：C 自己的密钥值与片段不同，是它自己的凭据
        let providers = db.get_all_providers("gemini").expect("providers");
        assert_eq!(
            providers["c"].settings_config["env"]
                .get("GOOGLE_API_KEY")
                .and_then(Value::as_str),
            Some("key-C-owned"),
            "a provider's own key must not be deleted by name matching"
        );
    }

    #[tokio::test]
    #[serial]
    async fn scrub_gemini_audit_records_key_names_but_never_values() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        seed_leaked_gemini_state(&db);

        ProviderService::scrub_leaked_gemini_common_config(&state)
            .await
            .expect("scrub must succeed");

        let audit_text = db
            .get_setting("gemini_common_config_scrub_audit_v1")
            .expect("read audit")
            .expect("an audit record must exist so the deletion is not silent");

        // 值绝不能进这条记录：`settings` 会随 WebDAV/S3 同步上传，留值等于把一次
        // 清除换成一份跨设备扩散、没有界面入口、永不过期的明文副本。
        assert!(
            !audit_text.contains("key-A-leaked") && !audit_text.contains("tok-A-leaked"),
            "the audit record must never carry credential values: {audit_text}"
        );

        // 但必须说清楚删了什么、从哪删的，否则用户只能靠翻日志
        let audit: Value = serde_json::from_str(&audit_text).expect("audit is JSON");
        let removed: Vec<&str> = audit["removedFromSnippet"]
            .as_array()
            .expect("removedFromSnippet array")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(
            removed.contains(&"GOOGLE_API_KEY") && removed.contains(&"SOME_PROXY_AUTH_TOKEN"),
            "every key removed from the snippet must be named: {audit}"
        );
        let victim = audit["providers"]
            .as_array()
            .expect("providers array")
            .iter()
            .find(|entry| entry["id"] == json!("b"))
            .expect("every provider whose config gets rewritten must be recorded");
        assert_eq!(
            victim["removedKeys"],
            json!(["GOOGLE_API_KEY"]),
            "the record must name what was taken from each provider: {audit}"
        );
    }

    #[tokio::test]
    #[serial]
    async fn scrub_gemini_never_overwrites_an_existing_audit_record() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        seed_leaked_gemini_state(&db);

        // 上一轮改到一半就中止的情形：完成标记没置位，下次启动会重跑，但那时
        // 读到的"原始状态"已经残缺。无条件覆盖会拿残缺记录盖掉第一轮那份完整的。
        db.set_setting(
            "gemini_common_config_scrub_audit_v1",
            "{\"from\":\"an earlier, complete run\"}",
        )
        .expect("seed an existing audit record");

        ProviderService::scrub_leaked_gemini_common_config(&state)
            .await
            .expect("scrub must succeed");

        assert_eq!(
            db.get_setting("gemini_common_config_scrub_audit_v1")
                .expect("read audit")
                .as_deref(),
            Some("{\"from\":\"an earlier, complete run\"}"),
            "an audit record from an earlier run must survive a retry"
        );
    }

    #[tokio::test]
    #[serial]
    async fn scrub_gemini_cleans_the_live_env_without_a_current_provider() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        seed_leaked_gemini_state(&db);

        // 没有当前供应商——这正是 sync_current_provider_for_app 直接返回 Ok 而
        // 根本不写文件的分支。此时 live 若清不掉，片段又已被清空，下次切换的
        // backfill 就会把残留永久写进受害供应商的配置。
        write_gemini_env(&HashMap::from([
            ("GOOGLE_API_KEY".to_string(), "key-A-leaked".to_string()),
            ("GEMINI_TIMEOUT_MS".to_string(), "30000".to_string()),
            // 只存在于 live 的手工修改：定向删除必须保住它，全量重投影会抹掉
            (
                "HTTPS_PROXY".to_string(),
                "http://127.0.0.1:7890".to_string(),
            ),
        ]))
        .expect("seed live env");

        ProviderService::scrub_leaked_gemini_common_config(&state)
            .await
            .expect("scrub must succeed");

        let live = crate::gemini_config::read_gemini_env().expect("read live env");
        assert!(
            !live.contains_key("GOOGLE_API_KEY"),
            "the leaked credential must be gone from ~/.gemini/.env: {live:?}"
        );
        assert_eq!(
            live.get("HTTPS_PROXY").map(String::as_str),
            Some("http://127.0.0.1:7890"),
            "a hand-added live-only var must survive targeted removal: {live:?}"
        );
    }

    #[tokio::test]
    #[serial]
    async fn scrub_gemini_live_cleanup_preserves_the_rest_of_the_env_file() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        seed_leaked_gemini_state(&db);

        // 这是一次用户没主动触发的启动期清理，不该顺手重写与泄漏无关的内容。
        // read→HashMap→write 的往返会把注释、空行、无法识别的行全丢掉并按键名重排。
        let original = "\
# my own notes
GOOGLE_API_KEY=key-C-owned

GOOGLE_API_KEY=key-A-leaked
this line is not KEY=VALUE at all
GEMINI_TIMEOUT_MS=30000
";
        crate::gemini_config::write_gemini_env_text_atomic(original).expect("seed live env");

        ProviderService::scrub_leaked_gemini_common_config(&state)
            .await
            .expect("scrub must succeed");

        let raw = std::fs::read_to_string(crate::gemini_config::get_gemini_env_path())
            .expect("read live env");
        assert!(
            !raw.contains("key-A-leaked"),
            "the leaked line must be gone: {raw:?}"
        );
        assert!(
            raw.contains("# my own notes"),
            "comments must survive a targeted removal: {raw:?}"
        );
        assert!(
            raw.contains("this line is not KEY=VALUE at all"),
            "unparseable lines must survive a targeted removal: {raw:?}"
        );
        // 被泄漏值遮住的那条重新生效——正是想要的结果，遮住它的恰恰是泄漏值
        assert_eq!(
            crate::gemini_config::read_gemini_env()
                .expect("read live env")
                .get("GOOGLE_API_KEY")
                .map(String::as_str),
            Some("key-C-owned"),
            "only the matching line may be dropped: {raw:?}"
        );
    }

    #[tokio::test]
    #[serial]
    async fn scrub_gemini_aborts_before_clearing_the_snippet_when_the_live_backup_fails() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        seed_leaked_gemini_state(&db);

        // 关代理时这份快照会被原样写回 live。若清不动它却照样清了片段、置了完成标记，
        // 代理一停凭据就复活，而一次性标记保证不会再清第二次。
        db.save_live_backup("gemini", "}not json{")
            .await
            .expect("seed backup");

        let result = ProviderService::scrub_leaked_gemini_common_config(&state).await;
        assert!(
            result.is_err(),
            "a backup that cannot be cleaned must abort the scrub"
        );

        // 片段是「该剥哪些键」的唯一知识来源，中止后必须原样留着，否则下次重试
        // 会因为 poison 为空而直接短路，反倒把标记置上
        let snippet = db
            .get_config_snippet("gemini")
            .expect("read snippet")
            .expect("snippet must still exist");
        assert!(
            snippet.contains("key-A-leaked"),
            "the snippet must be left intact so the next boot can retry: {snippet}"
        );
        assert!(
            db.get_setting("gemini_common_config_credentials_scrubbed_v1")
                .expect("read flag")
                .is_none(),
            "the one-shot flag must not be set when the scrub aborted"
        );
    }

    #[tokio::test]
    #[serial]
    async fn scrub_gemini_leaves_no_residue_for_backfill_to_persist() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        seed_leaked_gemini_state(&db);

        ProviderService::scrub_leaked_gemini_common_config(&state)
            .await
            .expect("scrub must succeed");

        // 顺序陷阱回归：如果只清了片段，切走供应商时 remove_common_config_from_settings
        // 就不再认识这个键，live 里的残留会被 backfill 永久写进供应商配置。
        // 清理必须是原子的——清完之后，任何地方都不该再有那个值。
        let snippet = db
            .get_config_snippet("gemini")
            .expect("read snippet")
            .unwrap_or_default();
        assert!(!snippet.contains("key-A-leaked"));

        for (id, provider) in db.get_all_providers("gemini").expect("providers") {
            assert!(
                !provider
                    .settings_config
                    .to_string()
                    .contains("key-A-leaked"),
                "provider '{id}' still carries the leaked value"
            );
        }
    }

    #[tokio::test]
    #[serial]
    async fn scrub_gemini_is_idempotent_and_skips_on_second_run() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());
        seed_leaked_gemini_state(&db);

        ProviderService::scrub_leaked_gemini_common_config(&state)
            .await
            .expect("first run");

        // 第二次必须是 no-op：用户清理后重新填的凭据不能被再抹一遍
        db.set_config_snippet(
            "gemini",
            Some(json!({"GOOGLE_API_KEY": "restored"}).to_string()),
        )
        .expect("user re-adds a value");

        ProviderService::scrub_leaked_gemini_common_config(&state)
            .await
            .expect("second run");

        let snippet = db
            .get_config_snippet("gemini")
            .expect("read snippet")
            .expect("snippet exists");
        assert!(
            snippet.contains("restored"),
            "the one-shot flag must prevent a second scrub: {snippet}"
        );
    }

    #[test]
    fn extract_claude_common_config_strips_all_credentials_keeps_shareable() {
        // env 混入多种凭据（Anthropic/OpenRouter/Google/OpenAI/Gemini + AWS/Vertex）
        // 与可共享配置；顶层混入非标准的 apiKey/api_key 凭据与正常设置。
        let settings = json!({
            "env": {
                "ANTHROPIC_API_KEY": "sk-ant",
                "ANTHROPIC_AUTH_TOKEN": "tok-ant",
                "OPENROUTER_API_KEY": "sk-or",
                "GOOGLE_API_KEY": "g-key",
                "OPENAI_API_KEY": "sk-oai",
                "GEMINI_API_KEY": "g-gem",
                "AWS_ACCESS_KEY_ID": "AKIA",
                "AWS_SECRET_ACCESS_KEY": "secret",
                "AWS_SESSION_TOKEN": "sess",
                "GOOGLE_APPLICATION_CREDENTIALS": "/path/creds.json",
                "AWS_BEARER_TOKEN_BEDROCK": "bedrock-tok",
                "ANTHROPIC_BASE_URL": "https://example.com",
                "ANTHROPIC_MODEL": "claude-x",
                "CLAUDE_CODE_SUBAGENT_MODEL": "gpt-5.4-mini",
                "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "400000",
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW": "400000",
                // 可共享、非机密配置（复数 _TOKENS 不应被误剥）
                "ENABLE_TOOL_SEARCH": "true",
                "CLAUDE_CODE_MAX_OUTPUT_TOKENS": "8192"
            },
            "apiKey": "sk-top",
            "api_key": "sk-top2",
            "theme": "dark",
            "includeCoAuthoredBy": false
        });

        let snippet = ProviderService::extract_common_config_snippet_from_settings(
            AppType::Claude,
            &settings,
        )
        .expect("extract should succeed");
        let value: Value = serde_json::from_str(&snippet).expect("snippet is valid JSON");

        // 所有凭据都不得出现在共享片段里
        let env = value.get("env");
        for leaked in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "OPENROUTER_API_KEY",
            "GOOGLE_API_KEY",
            "OPENAI_API_KEY",
            "GEMINI_API_KEY",
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "AWS_BEARER_TOKEN_BEDROCK",
        ] {
            assert!(
                env.and_then(|e| e.get(leaked)).is_none(),
                "credential {leaked} must not leak into common config"
            );
        }
        assert!(
            value.get("apiKey").is_none() && value.get("api_key").is_none(),
            "top-level credentials must be stripped"
        );

        // 端点/模型（provider-specific 非机密）也应剥掉
        assert!(env.and_then(|e| e.get("ANTHROPIC_BASE_URL")).is_none());
        assert!(env.and_then(|e| e.get("ANTHROPIC_MODEL")).is_none());
        assert!(env
            .and_then(|e| e.get("CLAUDE_CODE_SUBAGENT_MODEL"))
            .is_none());
        assert!(env
            .and_then(|e| e.get("CLAUDE_CODE_MAX_CONTEXT_TOKENS"))
            .is_none());
        assert!(env
            .and_then(|e| e.get("CLAUDE_CODE_AUTO_COMPACT_WINDOW"))
            .is_none());

        // 可共享的非机密配置必须保留（含复数 _TOKENS 不被误剥）
        assert_eq!(
            env.and_then(|e| e.get("ENABLE_TOOL_SEARCH"))
                .and_then(|v| v.as_str()),
            Some("true")
        );
        assert_eq!(
            env.and_then(|e| e.get("CLAUDE_CODE_MAX_OUTPUT_TOKENS"))
                .and_then(|v| v.as_str()),
            Some("8192")
        );
        assert_eq!(value.get("theme").and_then(|v| v.as_str()), Some("dark"));
        assert_eq!(value.get("includeCoAuthoredBy"), Some(&json!(false)));
    }

    /// Regression for issue #4272: Fable tier env keys must not enter the shared
    /// Claude common-config snippet (same class as haiku/sonnet/opus model pins).
    #[test]
    fn extract_claude_common_config_strips_fable_model_env_keys() {
        let settings = json!({
            "env": {
                "ANTHROPIC_DEFAULT_HAIKU_MODEL": "haiku-mapped",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME": "Haiku Mapped",
                "ANTHROPIC_DEFAULT_SONNET_MODEL": "sonnet-mapped[1M]",
                "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME": "Sonnet Mapped",
                "ANTHROPIC_DEFAULT_OPUS_MODEL": "opus-mapped[1M]",
                "ANTHROPIC_DEFAULT_OPUS_MODEL_NAME": "Opus Mapped",
                "ANTHROPIC_DEFAULT_FABLE_MODEL": "deepseek-v4-flash[1M]",
                "ANTHROPIC_DEFAULT_FABLE_MODEL_NAME": "deepseek-v4-flash",
                "ANTHROPIC_MODEL": "default-mapped",
                "ENABLE_TOOL_SEARCH": "true"
            },
            "theme": "dark"
        });

        let snippet = ProviderService::extract_common_config_snippet_from_settings(
            AppType::Claude,
            &settings,
        )
        .expect("extract should succeed");
        let value: Value = serde_json::from_str(&snippet).expect("snippet is valid JSON");
        let env = value.get("env");

        for stripped in [
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME",
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            "ANTHROPIC_DEFAULT_OPUS_MODEL_NAME",
            "ANTHROPIC_DEFAULT_FABLE_MODEL",
            "ANTHROPIC_DEFAULT_FABLE_MODEL_NAME",
            "ANTHROPIC_MODEL",
        ] {
            assert!(
                env.and_then(|e| e.get(stripped)).is_none(),
                "provider-specific model key {stripped} must not enter common config"
            );
        }

        assert_eq!(
            env.and_then(|e| e.get("ENABLE_TOOL_SEARCH"))
                .and_then(|v| v.as_str()),
            Some("true")
        );
        assert_eq!(value.get("theme").and_then(|v| v.as_str()), Some("dark"));
    }

    #[test]
    fn validate_provider_settings_rejects_negative_cost_multiplier() {
        let mut provider = Provider::with_id(
            "claude".into(),
            "Claude".into(),
            json!({
                "env": {
                    "ANTHROPIC_AUTH_TOKEN": "token",
                    "ANTHROPIC_BASE_URL": "https://claude.example"
                }
            }),
            None,
        );
        provider.meta = Some(ProviderMeta {
            cost_multiplier: Some("-1".to_string()),
            ..ProviderMeta::default()
        });

        let err = ProviderService::validate_provider_settings(&AppType::Claude, &provider)
            .expect_err("negative multiplier should be rejected");
        assert!(matches!(
            err,
            AppError::Localized {
                key: "error.invalidMultiplier",
                ..
            }
        ));
    }

    #[test]
    fn extract_credentials_returns_expected_values() {
        let provider = Provider::with_id(
            "claude".into(),
            "Claude".into(),
            json!({
                "env": {
                    "ANTHROPIC_AUTH_TOKEN": "token",
                    "ANTHROPIC_BASE_URL": "https://claude.example"
                }
            }),
            None,
        );
        let (api_key, base_url) =
            ProviderService::extract_credentials(&provider, &AppType::Claude).unwrap();
        assert_eq!(api_key, "token");
        assert_eq!(base_url, "https://claude.example");
    }

    #[test]
    fn extract_codex_credentials_uses_active_route_and_ignores_inactive_or_commented_urls() {
        let config = r#"model_provider = "active"
# base_url = "https://commented.example/v1"
[model_providers.inactive]
base_url = "https://inactive.example/v1"
[model_providers.active]
base_url = "https://active.example/v1"
"#;
        let provider = Provider::with_id(
            "codex".into(),
            "Codex".into(),
            json!({"auth": {"OPENAI_API_KEY": "fixture-key"}, "config": config}),
            None,
        );
        let (key, url) = ProviderService::extract_credentials(&provider, &AppType::Codex)
            .expect("active route should be available");
        assert_eq!(key, "fixture-key");
        assert_eq!(url, "https://active.example/v1");

        for config in [
            "model_provider = 'missing'\n[model_providers.inactive]\nbase_url = 'https://inactive.example/v1'",
            "# base_url = 'https://commented.example/v1'",
            "model_provider = 'active'\n[model_providers.active]\nbase_url = ''",
            "model_provider = [invalid toml",
        ] {
            let provider = Provider::with_id(
                "codex".into(),
                "Codex".into(),
                json!({"auth": {"OPENAI_API_KEY": "fixture-key"}, "config": config}),
                None,
            );
            assert!(matches!(
                ProviderService::extract_credentials(&provider, &AppType::Codex),
                Err(AppError::Localized {
                    key: "provider.codex.base_url.missing",
                    ..
                })
            ));
        }
    }

    #[test]
    fn extract_codex_common_config_strips_provider_fields_and_injected_artifacts() {
        // 顶层 experimental_bearer_token 模拟无活跃路由时的 fallback 注入；
        // web_search = "disabled" 是 fyagent 对黑名单网关注入的哨兵；
        // 顶层 wire_api 模拟无 model_provider 时的 fallback 写法；
        // [mcp.servers] 是历史错误格式，sync_all_enabled 清不掉它。
        let config_toml = r#"model_provider = "azure"
model = "gpt-4"
wire_api = "chat"
disable_response_storage = true
model_reasoning_effort = "high"
review_model = "review-provider-model"
plan_mode_reasoning_effort = "high"
openai_base_url = "https://provider.example/v1"
approval_policy = "on-request"
experimental_bearer_token = "sk-live-secret"
model_catalog_json = "fyagent-model-catalog.json"
web_search = "disabled"

[agents]
default_subagent_model = "provider-subagent"
default_subagent_reasoning_effort = "high"
max_threads = 4

[memories]
extract_model = "provider-extract"
consolidation_model = "provider-consolidation"

[model_providers.azure]
name = "Azure OpenAI"
base_url = "https://azure.example/v1"
wire_api = "responses"

[mcp_servers.my_server]
base_url = "http://localhost:8080"

[mcp.servers.legacy_server]
command = "legacy-cmd"
"#;

        let settings = json!({ "config": config_toml });
        let extracted =
            ProviderService::extract_common_config_snippet_from_settings(AppType::Codex, &settings)
                .expect("extract_codex_common_config should succeed");

        assert!(
            !extracted
                .lines()
                .any(|line| line.trim_start().starts_with("model_provider")),
            "should remove top-level model_provider"
        );
        assert!(
            !extracted
                .lines()
                .any(|line| line.trim_start().starts_with("model =")),
            "should remove top-level model"
        );
        assert!(
            !extracted.contains("[model_providers"),
            "should remove entire model_providers table"
        );
        // MCP 归 DB mcp_servers 表所有，不得进共享片段（含历史错误格式 [mcp.servers]）
        assert!(
            !extracted.contains("mcp_servers") && !extracted.contains("http://localhost:8080"),
            "should strip mcp_servers from the shared snippet, got: {extracted}"
        );
        assert!(
            !extracted.contains("[mcp") && !extracted.contains("legacy-cmd"),
            "should strip the legacy [mcp.servers] form from the shared snippet, got: {extracted}"
        );
        // 顶层 wire_api 是供应商路由语义（model_providers 整表已剥，
        // 剩余任何 wire_api 都意味着泄漏）
        assert!(
            !extracted.contains("wire_api"),
            "should strip top-level wire_api from the shared snippet, got: {extracted}"
        );
        // 注入产物不得进共享片段（bearer token 泄漏为密钥级问题）
        assert!(
            !extracted.contains("experimental_bearer_token")
                && !extracted.contains("sk-live-secret"),
            "should strip top-level fallback bearer token, got: {extracted}"
        );
        assert!(
            !extracted.contains("model_catalog_json"),
            "should strip catalog projection pointer, got: {extracted}"
        );
        assert!(
            !extracted.contains("web_search"),
            "should strip the fyagent web_search disabled sentinel, got: {extracted}"
        );
        for key in crate::live::floor::CODEX_FLOOR_TOP {
            assert!(
                !extracted.contains(key),
                "provider field {key} leaked: {extracted}"
            );
        }
        for path in crate::live::floor::CODEX_FLOOR_NESTED {
            let key = path.last().expect("nested field path");
            assert!(
                !extracted.contains(key),
                "provider field {key} leaked: {extracted}"
            );
        }
        // 真正可共享的键保留
        assert!(
            extracted.contains("approval_policy = \"on-request\"")
                && extracted.contains("max_threads = 4"),
            "shareable keys must survive extraction, got: {extracted}"
        );
    }

    #[test]
    fn extract_codex_common_config_keeps_user_set_web_search() {
        let config_toml = "web_search = \"enabled\"\ndisable_response_storage = true\n";
        let settings = json!({ "config": config_toml });
        let extracted =
            ProviderService::extract_common_config_snippet_from_settings(AppType::Codex, &settings)
                .expect("extract should succeed");
        assert!(
            extracted.contains("web_search = \"enabled\""),
            "a user-set web_search value is a shareable preference, got: {extracted}"
        );
    }

    #[tokio::test]
    #[serial]
    async fn update_current_claude_provider_syncs_live_when_proxy_takeover_detected_without_backup()
    {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");

        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());

        let original = Provider::with_id(
            "p1".into(),
            "Claude A".into(),
            json!({
                "env": {
                    "ANTHROPIC_API_KEY": "token-a",
                    "ANTHROPIC_BASE_URL": "https://api.a.example",
                    "ANTHROPIC_MODEL": "model-a"
                },
                "permissions": { "allow": ["Bash"] }
            }),
            None,
        );
        db.save_provider("claude", &original)
            .expect("save provider");
        db.set_current_provider("claude", "p1")
            .expect("set current provider");
        crate::settings::set_current_provider(&AppType::Claude, Some("p1"))
            .expect("set local current provider");

        db.update_proxy_config(ProxyConfig {
            live_takeover_active: true,
            listen_port: 0,
            ..Default::default()
        })
        .await
        .expect("update proxy config");
        {
            let mut config = db
                .get_proxy_config_for_app("claude")
                .await
                .expect("get app proxy config");
            config.enabled = true;
            db.update_proxy_config_for_app(config)
                .await
                .expect("update app proxy config");
        }

        write_json_file(
            &get_claude_settings_path(),
            &json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "http://127.0.0.1:15721",
                    "ANTHROPIC_API_KEY": "PROXY_MANAGED",
                    "ANTHROPIC_MODEL": "stale-model"
                },
                "permissions": { "allow": ["Bash"] }
            }),
        )
        .expect("seed taken-over live file");

        let proxy_info = state
            .proxy_service
            .start()
            .await
            .expect("start proxy service");

        let updated = Provider::with_id(
            "p1".into(),
            "Claude A".into(),
            json!({
                "env": {
                    "ANTHROPIC_API_KEY": "token-updated",
                    "ANTHROPIC_BASE_URL": "https://api.updated.example",
                    "ANTHROPIC_MODEL": "model-updated"
                },
                "permissions": { "allow": ["Read"] }
            }),
            None,
        );

        ProviderService::update(&state, AppType::Claude, None, updated.clone())
            .expect("update current provider");

        let backup = db
            .get_live_backup("claude")
            .await
            .expect("get live backup")
            .expect("backup exists");
        let stored_provider = db
            .get_provider_by_id("p1", "claude")
            .expect("get stored provider")
            .expect("stored provider exists");
        let expected_backup =
            serde_json::to_string(&stored_provider.settings_config).expect("serialize");
        assert_eq!(backup.original_config, expected_backup);

        let live: Value = read_json_file(&get_claude_settings_path()).expect("read live");
        assert_eq!(
            live.get("permissions"),
            updated.settings_config.get("permissions"),
            "provider edits should propagate into Claude live config during takeover"
        );
        assert_eq!(
            live.get("env")
                .and_then(|env| env.get("ANTHROPIC_API_KEY"))
                .and_then(|v| v.as_str()),
            Some("PROXY_MANAGED"),
            "takeover placeholder should stay intact"
        );
        assert_eq!(
            live.get("env")
                .and_then(|env| env.get("ANTHROPIC_BASE_URL"))
                .and_then(|v| v.as_str()),
            Some(format!("http://127.0.0.1:{}", proxy_info.port).as_str()),
            "proxy base URL should stay intact"
        );
        assert!(
            live.get("env")
                .and_then(|env| env.get("ANTHROPIC_MODEL"))
                .is_none(),
            "model override should be removed in takeover live config"
        );
    }

    #[tokio::test]
    #[serial]
    async fn update_current_codex_provider_refreshes_and_clears_catalog_during_takeover() {
        let _home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");

        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());

        let mut original = Provider::with_id(
            "p1".into(),
            "Codex A".into(),
            json!({
                "auth": { "OPENAI_API_KEY": "token-a" },
                "config": r#"model_provider = "custom"
model = "old-model"

[model_providers.custom]
name = "Codex A"
base_url = "https://api.a.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#,
                "modelCatalog": {
                    "models": [{ "model": "old-model" }]
                }
            }),
            None,
        );
        original.meta = Some(ProviderMeta {
            api_format: Some("openai_responses".into()),
            ..Default::default()
        });
        db.save_provider("codex", &original).expect("save provider");
        db.set_current_provider("codex", "p1")
            .expect("set current provider");
        crate::settings::set_current_provider(&AppType::Codex, Some("p1"))
            .expect("set local current provider");

        db.update_proxy_config(ProxyConfig {
            live_takeover_active: true,
            listen_port: 0,
            ..Default::default()
        })
        .await
        .expect("update proxy config");
        {
            let mut config = db
                .get_proxy_config_for_app("codex")
                .await
                .expect("get app proxy config");
            config.enabled = true;
            db.update_proxy_config_for_app(config)
                .await
                .expect("enable Codex proxy config");
        }
        db.save_live_backup(
            "codex",
            &serde_json::to_string(&original.settings_config).expect("serialize backup"),
        )
        .await
        .expect("seed live backup");

        state
            .proxy_service
            .start()
            .await
            .expect("start proxy service");
        state
            .proxy_service
            .sync_codex_live_from_provider_while_proxy_active(&original)
            .await
            .expect("seed taken-over Codex live config");
        assert!(
            state
                .proxy_service
                .detect_takeover_in_live_config_for_app(&AppType::Codex),
            "seeded Codex live config should be recognized as takeover-owned"
        );

        let mut updated = original.clone();
        updated.settings_config["config"] = json!(
            r#"model_provider = "custom"
model = "gpt-5.4"

[model_providers.custom]
name = "Codex A"
base_url = "https://api.updated.example/v1"
wire_api = "responses"
requires_openai_auth = true
"#
        );
        updated.settings_config["modelCatalog"] = json!({
            "models": [{ "model": "gpt-5.4", "displayName": "GPT 5.4" }]
        });

        ProviderService::update(&state, AppType::Codex, None, updated.clone())
            .expect("update current Codex provider mapping");

        let catalog_path = crate::codex_config::get_codex_model_catalog_path();
        let catalog: Value = read_json_file(&catalog_path).expect("read generated catalog");
        assert_eq!(catalog["models"][0]["slug"], "gpt-5.4");
        assert_eq!(
            catalog["models"][0]["input_modalities"],
            json!(["text", "image"]),
            "unknown/GPT models must fail open to image input"
        );
        let live_config = fs::read_to_string(crate::codex_config::get_codex_config_path())
            .expect("read Codex config.toml");
        assert!(live_config.contains("model_catalog_json"));

        updated.settings_config["modelCatalog"] = json!({ "models": [] });
        ProviderService::update(&state, AppType::Codex, None, updated)
            .expect("remove current Codex provider mapping");

        let live_config = fs::read_to_string(crate::codex_config::get_codex_config_path())
            .expect("read Codex config.toml after mapping removal");
        assert!(
            !live_config.contains("model_catalog_json"),
            "removing mappings during takeover must clear the stale catalog pointer"
        );

        state
            .proxy_service
            .stop()
            .await
            .expect("stop proxy service");
    }

    #[cfg(any(target_os = "macos", windows))]
    #[tokio::test]
    #[serial]
    async fn update_current_claude_desktop_provider_syncs_profile_when_proxy_takeover_is_active() {
        let home = TempHome::new();
        crate::settings::reload_settings().expect("reload settings");

        let db = Arc::new(Database::memory().expect("init db"));
        let state = AppState::new(db.clone());

        let mut original = Provider::with_id(
            "p1".into(),
            "Desktop A".into(),
            json!({
                "env": {
                    "ANTHROPIC_AUTH_TOKEN": "token-a",
                    "ANTHROPIC_BASE_URL": "https://opencode.ai/zen/go"
                }
            }),
            None,
        );
        original.meta = Some(ProviderMeta {
            api_format: Some("openai_chat".into()),
            claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
            claude_desktop_model_routes: std::collections::HashMap::from([(
                "claude-sonnet-4-6".into(),
                ClaudeDesktopModelRoute {
                    model: "deepseek-v4-flash".into(),
                    label_override: Some("DeepSeek V4 Flash".into()),
                    supports_1m: None,
                },
            )]),
            ..Default::default()
        });
        db.save_provider("claude-desktop", &original)
            .expect("save provider");
        db.set_current_provider("claude-desktop", "p1")
            .expect("set current provider");
        crate::settings::set_current_provider(&AppType::ClaudeDesktop, Some("p1"))
            .expect("set local current provider");

        db.update_proxy_config(ProxyConfig {
            listen_port: 0,
            ..Default::default()
        })
        .await
        .expect("use an OS-assigned test proxy port");

        // Claude Desktop keeps backup state from takeover startup; this sentinel only
        // marks takeover as active so provider updates rewrite the 3P profile.
        db.save_live_backup("claude-desktop", "{}")
            .await
            .expect("seed live backup");
        {
            let mut config = db
                .get_proxy_config_for_app("claude-desktop")
                .await
                .expect("get app proxy config");
            config.enabled = true;
            db.update_proxy_config_for_app(config)
                .await
                .expect("update app proxy config");
        }

        let proxy_info = state
            .proxy_service
            .start()
            .await
            .expect("start proxy service");
        assert_ne!(proxy_info.port, 0, "listener must expose its bound port");

        let mut updated = Provider::with_id(
            "p1".into(),
            "Desktop A".into(),
            json!({
                "env": {
                    "ANTHROPIC_AUTH_TOKEN": "token-updated",
                    "ANTHROPIC_BASE_URL": "https://opencode.ai/zen/go"
                }
            }),
            None,
        );
        updated.meta = Some(ProviderMeta {
            api_format: Some("openai_chat".into()),
            claude_desktop_mode: Some(ClaudeDesktopMode::Proxy),
            claude_desktop_model_routes: std::collections::HashMap::from([(
                "claude-sonnet-4-6".into(),
                ClaudeDesktopModelRoute {
                    model: "deepseek-v4-flash".into(),
                    label_override: Some("DeepSeek V4 Flash Updated".into()),
                    supports_1m: Some(true),
                },
            )]),
            ..Default::default()
        });

        ProviderService::update(&state, AppType::ClaudeDesktop, None, updated.clone())
            .expect("update current provider");

        let backup = db
            .get_live_backup("claude-desktop")
            .await
            .expect("get live backup")
            .expect("backup exists");
        assert_eq!(
            backup.original_config, "{}",
            "Claude Desktop provider edits should not rewrite takeover backup"
        );

        let profile_path = claude_desktop_profile_path(home.dir.path());
        let profile: Value = read_json_file(&profile_path).expect("read desktop profile");
        assert_eq!(
            profile["inferenceGatewayBaseUrl"],
            json!(format!(
                "http://127.0.0.1:{}/claude-desktop",
                proxy_info.port
            )),
            "desktop profile should stay pointed at the local gateway during takeover"
        );
        assert_eq!(profile["inferenceGatewayAuthScheme"], json!("bearer"));
        assert_eq!(
            profile["inferenceModels"],
            json!([{ "name": "claude-sonnet-4-6", "labelOverride": "DeepSeek V4 Flash Updated", "supports1m": true }]),
            "provider edits should propagate into the Claude Desktop 3P profile during takeover"
        );
        state
            .proxy_service
            .stop()
            .await
            .expect("stop test proxy service");
    }

    #[test]
    #[serial]
    fn rename_rejects_missing_original_provider() {
        with_test_home(|state, _| {
            let original = openclaw_provider("deepseek");
            ProviderService::add(state, AppType::OpenClaw, original.clone(), false)
                .expect("seed db-only provider");

            let mut renamed = original.clone();
            renamed.id = "deepseek-copy".to_string();

            let err = ProviderService::update(
                state,
                AppType::OpenClaw,
                Some("missing-provider"),
                renamed,
            )
            .expect_err("stale originalId should be rejected");

            assert!(
                err.to_string().contains("Original provider"),
                "expected missing original provider error, got {err:?}"
            );
            assert!(
                state
                    .db
                    .get_provider_by_id("deepseek-copy", AppType::OpenClaw.as_str())
                    .expect("query renamed provider")
                    .is_none(),
                "rename must not create a new row when originalId is stale"
            );
        });
    }

    #[test]
    #[serial]
    fn db_only_additive_update_survives_live_config_parse_errors() {
        with_test_home(|state, home| {
            let provider = openclaw_provider("deepseek");
            ProviderService::add(state, AppType::OpenClaw, provider.clone(), false)
                .expect("seed db-only provider");

            let stored = state
                .db
                .get_provider_by_id("deepseek", AppType::OpenClaw.as_str())
                .expect("query stored provider")
                .expect("provider should exist");
            assert_eq!(
                stored
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.live_config_managed),
                Some(false),
                "db-only provider should be marked as not live-managed"
            );

            let openclaw_dir = home.join(".openclaw");
            fs::create_dir_all(&openclaw_dir).expect("create openclaw dir");
            fs::write(openclaw_dir.join("openclaw.json"), "{ invalid json5")
                .expect("write malformed config");

            let mut updated = stored.clone();
            updated.name = "DeepSeek Edited".to_string();
            updated.meta.get_or_insert_with(ProviderMeta::default);

            ProviderService::update(state, AppType::OpenClaw, None, updated)
                .expect("db-only update should ignore live parse errors");

            let saved = state
                .db
                .get_provider_by_id("deepseek", AppType::OpenClaw.as_str())
                .expect("query updated provider")
                .expect("updated provider should exist");
            assert_eq!(saved.name, "DeepSeek Edited");
        });
    }

    #[test]
    #[serial]
    fn sync_current_provider_for_app_skips_db_only_opencode_provider() {
        with_test_home(|state, _| {
            let provider = opencode_provider("db-only-opencode");
            ProviderService::add(state, AppType::OpenCode, provider.clone(), false)
                .expect("seed db-only opencode provider");

            ProviderService::sync_current_provider_for_app(state, AppType::OpenCode)
                .expect("sync additive opencode providers");

            let live_providers = crate::opencode_config::get_providers()
                .expect("read opencode providers after sync");
            assert!(
                !live_providers.contains_key(&provider.id),
                "db-only opencode provider should not be written to live during sync"
            );
        });
    }

    #[test]
    #[serial]
    fn sync_current_provider_for_app_skips_db_only_openclaw_provider() {
        with_test_home(|state, _| {
            let provider = openclaw_provider("db-only-openclaw");
            ProviderService::add(state, AppType::OpenClaw, provider.clone(), false)
                .expect("seed db-only openclaw provider");

            ProviderService::sync_current_provider_for_app(state, AppType::OpenClaw)
                .expect("sync additive openclaw providers");

            let live_providers = crate::openclaw_config::get_providers()
                .expect("read openclaw providers after sync");
            assert!(
                !live_providers.contains_key(&provider.id),
                "db-only openclaw provider should not be written to live during sync"
            );
        });
    }

    #[test]
    #[serial]
    fn sync_current_provider_for_app_preserves_legacy_live_opencode_provider() {
        with_test_home(|state, _| {
            let provider = opencode_provider("legacy-opencode");
            crate::opencode_config::set_provider(&provider.id, provider.settings_config.clone())
                .expect("seed opencode live provider");
            state
                .db
                .save_provider(AppType::OpenCode.as_str(), &provider)
                .expect("seed legacy opencode provider in db");

            let mut updated = provider.clone();
            updated.settings_config["options"]["apiKey"] = Value::String("updated-key".to_string());
            state
                .db
                .save_provider(AppType::OpenCode.as_str(), &updated)
                .expect("update legacy opencode provider in db");

            ProviderService::sync_current_provider_for_app(state, AppType::OpenCode)
                .expect("sync legacy opencode provider");

            let live_providers =
                crate::opencode_config::get_providers().expect("read opencode providers");
            assert_eq!(
                live_providers
                    .get(&provider.id)
                    .and_then(|config| config.get("options"))
                    .and_then(|options| options.get("apiKey")),
                Some(&Value::String("updated-key".to_string())),
                "legacy provider that already exists in live should still be synced"
            );
        });
    }

    #[test]
    #[serial]
    fn sync_current_provider_for_app_restores_legacy_opencode_provider_after_live_reset() {
        with_test_home(|state, _| {
            let provider = opencode_provider("legacy-opencode-reset");
            state
                .db
                .save_provider(AppType::OpenCode.as_str(), &provider)
                .expect("seed legacy opencode provider in db");

            ProviderService::sync_current_provider_for_app(state, AppType::OpenCode)
                .expect("sync legacy opencode provider after reset");

            let live_providers =
                crate::opencode_config::get_providers().expect("read opencode providers");
            assert!(
                live_providers.contains_key(&provider.id),
                "legacy opencode provider should be restored when live config is reset"
            );
        });
    }

    #[test]
    #[serial]
    fn sync_current_provider_for_app_restores_legacy_openclaw_provider_after_live_reset() {
        with_test_home(|state, _| {
            let mut provider = openclaw_provider("legacy-openclaw-reset");
            provider.settings_config["models"] = json!([
                {
                    "id": "claude-sonnet-4",
                    "name": "Claude Sonnet 4"
                }
            ]);
            state
                .db
                .save_provider(AppType::OpenClaw.as_str(), &provider)
                .expect("seed legacy openclaw provider in db");

            ProviderService::sync_current_provider_for_app(state, AppType::OpenClaw)
                .expect("sync legacy openclaw provider after reset");

            let live_providers =
                crate::openclaw_config::get_providers().expect("read openclaw providers");
            assert!(
                live_providers.contains_key(&provider.id),
                "legacy openclaw provider should be restored when live config is reset"
            );
        });
    }

    #[test]
    #[serial]
    fn config_reliability_import_provider_documents_preserves_builtin_and_opaque_credentials_round_trip(
    ) {
        with_test_home(|state, _| {
            let opencode = json!({
                "name": "Builtin", "extension": { "nested": [1, null] },
                "options": { "custom": { "keep": true } },
                "models": { "builtin-model": { "limit": { "vendorLimit": 17 }, "variants": { "fast": {} } } }
            });
            crate::opencode_config::set_provider("builtin", opencode.clone()).unwrap();
            crate::opencode_config::set_provider(
                "neighbor",
                json!({"npm":"vendor-package", "models":{}}),
            )
            .unwrap();
            assert_eq!(import_opencode_providers_from_live(state).unwrap(), 2);
            let saved = state
                .db
                .get_provider_by_id("builtin", "opencode")
                .unwrap()
                .unwrap();
            assert_eq!(saved.settings_config, opencode);
            live::write_live_snapshot(&AppType::OpenCode, &saved).unwrap();
            assert_eq!(
                crate::opencode_config::get_providers().unwrap()["builtin"],
                opencode
            );
            assert!(crate::opencode_config::get_providers()
                .unwrap()
                .contains_key("neighbor"));
            assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);

            for (id, key) in [
                ("literal", Some(json!("FIXTURE-KEY"))),
                (
                    "reference",
                    Some(json!({"source":"env", "provider":"default", "id":"FIXTURE_ENV"})),
                ),
                (
                    "opaque",
                    Some(json!({"unknown":{"token":"FIXTURE-NESTED"}})),
                ),
                ("null", Some(Value::Null)),
                ("absent", None),
            ] {
                let mut config = json!({"baseUrl":"https://fixture.invalid/v1", "models":[{"id":"model", "extra":{"keep":true}}], "vendorExtension": [1,2]});
                if let Some(key) = key {
                    config["apiKey"] = key;
                }
                crate::openclaw_config::set_provider(id, config.clone()).unwrap();
                assert_eq!(import_openclaw_providers_from_live(state).unwrap(), 1);
                let saved = state
                    .db
                    .get_provider_by_id(id, "openclaw")
                    .unwrap()
                    .unwrap();
                assert_eq!(saved.settings_config, config);
                if id != "literal" {
                    assert!(
                        ProviderService::extract_credentials(&saved, &AppType::OpenClaw).is_err(),
                        "opaque credentials must not be stringified or resolved"
                    );
                }
                live::write_live_snapshot(&AppType::OpenClaw, &saved).unwrap();
                assert_eq!(crate::openclaw_config::get_providers().unwrap()[id], config);
                assert_eq!(import_openclaw_providers_from_live(state).unwrap(), 0);
            }
            assert_eq!(crate::openclaw_config::get_providers().unwrap().len(), 5);
        });
    }

    #[test]
    #[serial]
    fn import_opencode_providers_from_live_marks_provider_as_live_managed() {
        with_test_home(|state, _| {
            let provider = opencode_provider("imported-opencode");
            crate::opencode_config::set_provider(&provider.id, provider.settings_config.clone())
                .expect("seed opencode live provider");

            let imported = import_opencode_providers_from_live(state)
                .expect("import opencode providers from live");
            assert_eq!(imported, 1);

            let saved = state
                .db
                .get_provider_by_id(&provider.id, AppType::OpenCode.as_str())
                .expect("query imported opencode provider")
                .expect("imported opencode provider should exist");
            assert_eq!(
                saved
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.live_config_managed),
                Some(true),
                "providers imported from live should be treated as live-managed"
            );
        });
    }

    #[test]
    #[serial]
    fn release_integration_opencode_import_and_generic_writer_reject_managed_projection() {
        with_test_home(|state, _| {
            let reserved = "fyagent-openai-opencode-fixture";
            let fragment = json!({"npm":"@ai-sdk/openai","options":{"baseURL":"http://127.0.0.1:15721/opencode/v1","apiKey":"PROXY_MANAGED"},"models":{"fixture":{}}});
            crate::opencode_config::set_provider(reserved, fragment.clone()).unwrap();
            crate::opencode_config::set_provider("legacy-projection", fragment.clone()).unwrap();
            assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);
            assert!(state.db.get_all_providers("opencode").unwrap().is_empty());
            let path = crate::opencode_config::get_opencode_config_path().unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let mut provider = Provider::with_id(
                reserved.into(),
                "Subscription".into(),
                fragment.clone(),
                None,
            );
            assert!(live::write_live_snapshot(&AppType::OpenCode, &provider).is_err());
            provider.id = "older-managed-binding".into();
            provider.meta = Some(ProviderMeta {
                provider_type: Some("xai_oauth".into()),
                ..Default::default()
            });
            state.db.save_provider("opencode", &provider).unwrap();
            assert!(live::write_live_snapshot(&AppType::OpenCode, &provider).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        });
    }

    #[test]
    #[serial]
    fn import_opencode_providers_from_live_updates_existing_provider_from_live() {
        with_test_home(|state, _| {
            let provider = opencode_provider("existing-opencode");
            state
                .db
                .save_provider(AppType::OpenCode.as_str(), &provider)
                .expect("seed existing opencode provider");

            let mut live_settings = provider.settings_config.clone();
            live_settings.as_object_mut().unwrap().remove("name");
            live_settings["npm"] = Value::String("@ai-sdk/anthropic".to_string());
            live_settings["models"]["gpt-4o"]["name"] = Value::String("Claude Sonnet".to_string());
            crate::opencode_config::set_provider(&provider.id, live_settings)
                .expect("seed edited live opencode provider");

            let updated = import_opencode_providers_from_live(state)
                .expect("import opencode providers from live");
            assert_eq!(updated, 1);

            let saved = state
                .db
                .get_provider_by_id(&provider.id, AppType::OpenCode.as_str())
                .expect("query updated opencode provider")
                .expect("opencode provider should exist");
            assert_eq!(saved.name, provider.name);
            assert_eq!(saved.settings_config["npm"], json!("@ai-sdk/anthropic"));
            assert_eq!(
                saved.settings_config["models"]["gpt-4o"]["name"],
                json!("Claude Sonnet")
            );
        });
    }
    #[test]
    #[serial]
    fn import_openclaw_providers_from_live_marks_provider_as_live_managed() {
        with_test_home(|state, _| {
            let mut provider = openclaw_provider("imported-openclaw");
            provider.settings_config["models"] = json!([
                {
                    "id": "claude-sonnet-4",
                    "name": "Claude Sonnet 4"
                }
            ]);
            crate::openclaw_config::set_provider(&provider.id, provider.settings_config.clone())
                .expect("seed openclaw live provider");

            let imported = import_openclaw_providers_from_live(state)
                .expect("import openclaw providers from live");
            assert_eq!(imported, 1);

            let saved = state
                .db
                .get_provider_by_id(&provider.id, AppType::OpenClaw.as_str())
                .expect("query imported openclaw provider")
                .expect("imported openclaw provider should exist");
            assert_eq!(
                saved
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.live_config_managed),
                Some(true),
                "providers imported from live should be treated as live-managed"
            );
        });
    }

    #[test]
    #[serial]
    fn import_openclaw_providers_from_live_updates_existing_provider_from_live() {
        with_test_home(|state, _| {
            let mut provider = openclaw_provider("existing-openclaw");
            provider.settings_config["models"] = json!([
                {
                    "id": "claude-sonnet-4",
                    "name": "Claude Sonnet 4"
                }
            ]);
            state
                .db
                .save_provider(AppType::OpenClaw.as_str(), &provider)
                .expect("seed existing openclaw provider");

            let mut live_settings = provider.settings_config.clone();
            live_settings["baseUrl"] = Value::String("https://api.example.com/v1".to_string());
            live_settings["models"][0]["name"] = Value::String("Claude Sonnet 4.1".to_string());
            crate::openclaw_config::set_provider(&provider.id, live_settings)
                .expect("seed edited live openclaw provider");

            let updated = import_openclaw_providers_from_live(state)
                .expect("import openclaw providers from live");
            assert_eq!(updated, 1);

            let saved = state
                .db
                .get_provider_by_id(&provider.id, AppType::OpenClaw.as_str())
                .expect("query updated openclaw provider")
                .expect("openclaw provider should exist");
            assert_eq!(saved.name, provider.name);
            assert_eq!(
                saved.settings_config["baseUrl"],
                json!("https://api.example.com/v1")
            );
            assert_eq!(
                saved.settings_config["models"][0]["name"],
                json!("Claude Sonnet 4.1")
            );
        });
    }

    #[test]
    #[serial]
    fn import_hermes_providers_from_live_updates_existing_provider_from_live() {
        with_test_home(|state, _| {
            let provider = hermes_provider("existing-hermes");
            state
                .db
                .save_provider(AppType::Hermes.as_str(), &provider)
                .expect("seed existing hermes provider");

            let mut live_settings = provider.settings_config.clone();
            live_settings["base_url"] = Value::String("https://api.hermes.example/v1".to_string());
            live_settings["models"]["gpt-4o"]["name"] = Value::String("GPT-4o Updated".to_string());
            crate::hermes_config::set_provider(&provider.id, live_settings)
                .expect("seed edited live hermes provider");

            let updated = import_hermes_providers_from_live(state)
                .expect("import hermes providers from live");
            assert_eq!(updated, 1);

            let saved = state
                .db
                .get_provider_by_id(&provider.id, AppType::Hermes.as_str())
                .expect("query updated hermes provider")
                .expect("hermes provider should exist");
            assert_eq!(saved.name, provider.name);
            assert_eq!(
                saved.settings_config["base_url"],
                json!("https://api.hermes.example/v1")
            );
            // models are denormalized from YAML dict to UI-friendly array by
            // get_providers(), so access by index rather than dict key
            assert_eq!(
                saved.settings_config["models"][0]["name"],
                json!("GPT-4o Updated")
            );
            assert_eq!(saved.settings_config["models"][0]["id"], json!("gpt-4o"));
        });
    }

    #[test]
    #[serial]
    fn legacy_additive_provider_still_errors_on_live_config_parse_failure() {
        with_test_home(|state, home| {
            let provider = openclaw_provider("legacy-provider");
            state
                .db
                .save_provider(AppType::OpenClaw.as_str(), &provider)
                .expect("seed legacy provider without live_config_managed marker");

            let openclaw_dir = home.join(".openclaw");
            fs::create_dir_all(&openclaw_dir).expect("create openclaw dir");
            fs::write(openclaw_dir.join("openclaw.json"), "{ invalid json5")
                .expect("write malformed config");

            let mut updated = provider.clone();
            updated.name = "Legacy Edited".to_string();

            let err = ProviderService::update(state, AppType::OpenClaw, None, updated)
                .expect_err("legacy providers should still surface live parse errors");
            assert!(
                err.to_string().contains("Failed to parse OpenClaw config"),
                "expected parse error, got {err:?}"
            );
        });
    }

    #[test]
    #[serial]
    fn update_persists_non_current_omo_variants_in_database() {
        with_test_home(|state, _| {
            for category in ["omo", "omo-slim"] {
                let provider = opencode_omo_provider(&format!("{category}-provider"), category);
                state
                    .db
                    .save_provider(AppType::OpenCode.as_str(), &provider)
                    .unwrap_or_else(|err| panic!("seed {category} provider: {err}"));

                let mut updated = provider.clone();
                updated.name = format!("Updated {category}");
                updated.settings_config["agents"]["writer"]["model"] =
                    Value::String(format!("{category}-next-model"));

                ProviderService::update(state, AppType::OpenCode, None, updated)
                    .unwrap_or_else(|err| panic!("update {category} provider: {err}"));

                let saved = state
                    .db
                    .get_provider_by_id(&provider.id, AppType::OpenCode.as_str())
                    .unwrap_or_else(|err| panic!("query updated {category} provider: {err}"))
                    .unwrap_or_else(|| panic!("{category} provider should exist"));

                assert_eq!(saved.name, format!("Updated {category}"));
                assert_eq!(
                    saved.settings_config["agents"]["writer"]["model"],
                    Value::String(format!("{category}-next-model")),
                    "{category} updates should persist in the database"
                );
            }
        });
    }

    #[test]
    #[serial]
    fn update_current_omo_variant_rewrites_config_from_saved_provider() {
        with_test_home(|state, home| {
            for category in ["omo", "omo-slim"] {
                let provider = opencode_omo_provider(&format!("{category}-current"), category);
                state
                    .db
                    .save_provider(AppType::OpenCode.as_str(), &provider)
                    .unwrap_or_else(|err| panic!("seed current {category} provider: {err}"));
                state
                    .db
                    .set_omo_provider_current(AppType::OpenCode.as_str(), &provider.id, category)
                    .unwrap_or_else(|err| panic!("set current {category} provider: {err}"));

                let mut updated = provider.clone();
                updated.name = format!("Current {category} updated");
                updated.settings_config["agents"]["writer"]["model"] =
                    Value::String(format!("{category}-saved-model"));
                updated.settings_config["otherFields"]["theme"] =
                    Value::String(format!("{category}-light"));

                ProviderService::update(state, AppType::OpenCode, None, updated)
                    .unwrap_or_else(|err| panic!("update current {category} provider: {err}"));

                let saved = state
                    .db
                    .get_provider_by_id(&provider.id, AppType::OpenCode.as_str())
                    .unwrap_or_else(|err| panic!("query current {category} provider: {err}"))
                    .unwrap_or_else(|| panic!("current {category} provider should exist"));
                assert_eq!(saved.name, format!("Current {category} updated"));

                let written = fs::read_to_string(omo_config_path(home, category))
                    .unwrap_or_else(|err| panic!("read written {category} config: {err}"));
                let written_json: Value = serde_json::from_str(&written)
                    .unwrap_or_else(|err| panic!("parse written {category} config: {err}"));

                assert_eq!(
                    written_json["agents"]["writer"]["model"],
                    Value::String(format!("{category}-saved-model")),
                    "{category} config should be written from the saved provider state"
                );
                assert_eq!(
                    written_json["theme"],
                    Value::String(format!("{category}-light")),
                    "{category} top-level config should reflect updated otherFields"
                );
            }
        });
    }

    #[test]
    #[serial]
    fn update_current_omo_variant_does_not_persist_database_when_file_write_fails() {
        with_test_home(|state, home| {
            let provider = opencode_omo_provider("omo-current", "omo");
            state
                .db
                .save_provider(AppType::OpenCode.as_str(), &provider)
                .unwrap_or_else(|err| panic!("seed current omo provider: {err}"));
            state
                .db
                .set_omo_provider_current(AppType::OpenCode.as_str(), &provider.id, "omo")
                .unwrap_or_else(|err| panic!("set current omo provider: {err}"));

            let config_dir = home.join(".config").join("opencode");
            fs::create_dir_all(config_dir.parent().expect("config dir parent"))
                .expect("create .config dir");
            fs::write(&config_dir, "not a directory").expect("block opencode config dir");

            let mut updated = provider.clone();
            updated.name = "Current omo updated".to_string();
            updated.settings_config["agents"]["writer"]["model"] =
                Value::String("omo-saved-model".to_string());

            ProviderService::update(state, AppType::OpenCode, None, updated)
                .expect_err("update should fail when current omo file write fails");

            let saved = state
                .db
                .get_provider_by_id(&provider.id, AppType::OpenCode.as_str())
                .unwrap_or_else(|err| panic!("query current omo provider: {err}"))
                .unwrap_or_else(|| panic!("current omo provider should exist"));

            assert_eq!(saved.name, provider.name);
            assert_eq!(
                saved.settings_config["agents"]["writer"]["model"],
                provider.settings_config["agents"]["writer"]["model"],
                "database should remain unchanged when file write fails"
            );
        });
    }

    #[test]
    #[serial]
    fn update_current_omo_variant_rolls_back_file_when_plugin_sync_fails() {
        with_test_home(|state, home| {
            let provider = opencode_omo_provider("omo-current", "omo");
            state
                .db
                .save_provider(AppType::OpenCode.as_str(), &provider)
                .unwrap_or_else(|err| panic!("seed current omo provider: {err}"));
            state
                .db
                .set_omo_provider_current(AppType::OpenCode.as_str(), &provider.id, "omo")
                .unwrap_or_else(|err| panic!("set current omo provider: {err}"));

            let config_path = omo_config_path(home, "omo");
            fs::create_dir_all(config_path.parent().expect("omo config parent"))
                .expect("create omo config dir");
            let previous_content = serde_json::to_string_pretty(&json!({
                "theme": "legacy-live-theme",
                "agents": {
                    "writer": {
                        "model": "legacy-live-model"
                    }
                },
                "categories": {
                    "default": ["writer"]
                }
            }))
            .expect("serialize previous config");
            fs::write(&config_path, &previous_content).expect("seed previous omo config");

            let opencode_config_path = home.join(".config").join("opencode").join("opencode.json");
            fs::write(&opencode_config_path, "{ invalid json").expect("seed malformed opencode");

            let mut updated = provider.clone();
            updated.name = "Current omo updated".to_string();
            updated.settings_config["agents"]["writer"]["model"] =
                Value::String("omo-saved-model".to_string());
            updated.settings_config["otherFields"]["theme"] =
                Value::String("omo-light".to_string());

            ProviderService::update(state, AppType::OpenCode, None, updated)
                .expect_err("update should fail when plugin sync fails");

            let saved = state
                .db
                .get_provider_by_id(&provider.id, AppType::OpenCode.as_str())
                .unwrap_or_else(|err| panic!("query current omo provider: {err}"))
                .unwrap_or_else(|| panic!("current omo provider should exist"));

            assert_eq!(saved.name, provider.name);
            assert_eq!(
                saved.settings_config["agents"]["writer"]["model"],
                provider.settings_config["agents"]["writer"]["model"],
                "database should remain unchanged when plugin sync fails"
            );

            let written =
                fs::read_to_string(&config_path).expect("read rolled back omo config content");
            assert_eq!(
                written, previous_content,
                "OMO config should roll back to its previous on-disk contents"
            );
        });
    }

    #[test]
    #[serial]
    fn sync_universal_to_apps_preserves_child_metadata() {
        with_test_home(|state, _home| {
            let mut universal = UniversalProvider::new(
                "metadata".into(),
                "Original".into(),
                "custom".into(),
                "https://old.example".into(),
                "old-key".into(),
            );
            universal.apps.claude = true;
            universal.apps.codex = true;
            universal.apps.gemini = true;
            universal.meta = Some(
                serde_json::from_value(json!({
                    "usage_script": {"enabled": false, "language": "javascript", "code": "parent"}
                }))
                .unwrap(),
            );
            state.db.save_universal_provider(&universal).unwrap();
            ProviderService::sync_universal_to_apps(state, &universal.id).unwrap();

            let mut expected = Vec::new();
            for (index, app) in ["claude", "codex", "gemini"].iter().enumerate() {
                let id = format!("universal-{app}-metadata");
                let mut child = state.db.get_provider_by_id(&id, app).unwrap().unwrap();
                assert_eq!(
                    serde_json::to_value(&child.meta).unwrap(),
                    serde_json::to_value(&universal.meta).unwrap()
                );
                child.meta = Some(
                    serde_json::from_value(json!({
                        "usage_script": {"enabled": true, "language": "javascript", "code": app,
                            "autoQueryInterval": 15},
                        "commonConfigEnabled": false,
                        "endpointAutoSelect": true
                    }))
                    .unwrap(),
                );
                child.created_at = Some(123 + index as i64);
                child.sort_index = Some(10 + index);
                child.settings_config["local_setting"] = json!(app);
                state.db.save_provider(app, &child).unwrap();
                state
                    .db
                    .add_custom_endpoint(app, &id, "https://extra.example")
                    .unwrap();
                expected.push(child);
            }

            universal.name = "Updated".into();
            universal.base_url = "https://new.example".into();
            universal.api_key = "new-key".into();
            universal.notes = Some("shared note".into());
            universal.models = serde_json::from_value(json!({
                "claude": {"model": "claude-new"},
                "codex": {"model": "codex-new", "reasoningEffort": "low"},
                "gemini": {"model": "gemini-new"}
            }))
            .unwrap();
            // Both absent and present parent metadata must not overwrite child settings.
            for parent_meta in [None, universal.meta.clone()] {
                universal.meta = parent_meta;
                state.db.save_universal_provider(&universal).unwrap();
                ProviderService::sync_universal_to_apps(state, &universal.id).unwrap();
                for (app, before) in ["claude", "codex", "gemini"].iter().zip(&expected) {
                    let after = state
                        .db
                        .get_provider_by_id(&before.id, app)
                        .unwrap()
                        .unwrap();
                    assert_eq!(
                        serde_json::to_value(&after.meta).unwrap(),
                        serde_json::to_value(&before.meta).unwrap(),
                        "{app}"
                    );
                    assert_eq!(after.created_at, before.created_at, "{app}");
                    assert_eq!(after.sort_index, before.sort_index, "{app}");
                    assert_eq!(after.name, "Updated");
                    assert_eq!(after.notes.as_deref(), Some("shared note"));
                    assert_eq!(after.settings_config["local_setting"], json!(app));
                    let generated = match *app {
                        "claude" => universal.to_claude_provider(),
                        "codex" => universal.to_codex_provider(),
                        _ => universal.to_gemini_provider(),
                    }
                    .unwrap();
                    let mut expected_settings = before.settings_config.clone();
                    universal::merge_json(&mut expected_settings, &generated.settings_config);
                    let mut expected_provider = after.clone();
                    expected_provider.settings_config = expected_settings;
                    let expected_provider =
                        ProviderCredentials::comparison(&state.db, &expected_provider, &after)
                            .expect("compare through native credential projection");
                    assert_eq!(after.settings_config, expected_provider.settings_config);
                    assert_eq!(
                        state.db.get_all_providers(app).unwrap()[&before.id]
                            .meta
                            .as_ref()
                            .unwrap()
                            .custom_endpoints
                            .len(),
                        1
                    );
                }
            }
        });
    }

    #[test]
    #[serial]
    fn sync_universal_to_apps_reprojects_current_child_to_live() {
        with_test_home(|state, _home| {
            let mut universal = UniversalProvider::new(
                "shared".to_string(),
                "Shared Relay".to_string(),
                "custom".to_string(),
                "https://api.new.example".to_string(),
                "new-key".to_string(),
            );
            universal.apps.claude = true;
            universal.models.claude = Some(ClaudeModelConfig {
                model: Some("claude-sonnet-4".to_string()),
                ..Default::default()
            });
            state
                .db
                .save_universal_provider(&universal)
                .expect("save universal provider");

            let child = universal
                .to_claude_provider()
                .expect("claude child provider");
            state
                .db
                .save_provider("claude", &child)
                .expect("seed child provider");
            state
                .db
                .set_current_provider("claude", &child.id)
                .expect("set current child");
            crate::settings::set_current_provider(&AppType::Claude, Some(&child.id))
                .expect("set local current child");

            let mut old_live = child.settings_config.clone();
            old_live["env"]["ANTHROPIC_BASE_URL"] =
                Value::String("https://api.old.example".to_string());
            write_json_file(&get_claude_settings_path(), &old_live).expect("seed old live");

            ProviderService::sync_universal_to_apps(state, "shared")
                .expect("sync universal provider");

            let live: Value = read_json_file(&get_claude_settings_path()).expect("read live");
            assert_eq!(
                live["env"]["ANTHROPIC_BASE_URL"].as_str(),
                Some("https://api.new.example")
            );
            assert_eq!(
                live["env"]["ANTHROPIC_AUTH_TOKEN"].as_str(),
                Some("new-key")
            );
        });
    }

    fn write_gemini_env(map: &HashMap<String, String>) -> Result<(), AppError> {
        let mut keys: Vec<&String> = map.keys().collect();
        keys.sort();
        let text = keys
            .into_iter()
            .map(|key| format!("{key}={}", map[key]))
            .collect::<Vec<_>>()
            .join("\n");
        crate::gemini_config::write_gemini_env_text_atomic(&text)
    }

    #[test]
    fn extract_claude_common_config_keeps_key_fields_per_provider() {
        let settings = json!({
            "env": {
                "CLAUDE_CODE_USE_BEDROCK": "1",
                "CLAUDE_CODE_USE_VERTEX": "1",
                "CLAUDE_CODE_SKIP_BEDROCK_AUTH": "1",
                "AWS_REGION": "us-west-2",
                "AWS_PROFILE": "work",
                "CLOUD_ML_REGION": "us-east5",
                "VERTEX_REGION_CLAUDE_4_0_OPUS": "europe-west1",
                "ANTHROPIC_VERTEX_PROJECT_ID": "my-project",
                "ANTHROPIC_SMALL_FAST_MODEL": "haiku",
                "CLAUDE_CODE_SUBAGENT_MODEL_FORCE": "1",
                "CLAUDE_CODE_USE_POWERSHELL_TOOL": "1",
                "CLAUDE_CODE_ATTRIBUTION_HEADER": "0",
                "DISABLE_TELEMETRY": "1"
            },
            "model": "opus",
            "fallbackModel": "sonnet",
            "apiKeyHelper": "~/bin/key.sh",
            "awsAuthRefresh": "aws sso login",
            "hooks": { "Stop": [] },
            "theme": "dark"
        });

        let snippet = ProviderService::extract_common_config_snippet_from_settings(
            AppType::Claude,
            &settings,
        )
        .expect("extract should succeed");
        let value: Value = serde_json::from_str(&snippet).expect("snippet is valid JSON");

        assert_eq!(
            value,
            json!({
                "env": {
                    "CLAUDE_CODE_USE_POWERSHELL_TOOL": "1",
                    "CLAUDE_CODE_ATTRIBUTION_HEADER": "0",
                    "DISABLE_TELEMETRY": "1"
                },
                "hooks": { "Stop": [] },
                "theme": "dark"
            })
        );
        assert!(
            snippet.find("CLAUDE_CODE_USE_POWERSHELL_TOOL") < snippet.find("DISABLE_TELEMETRY"),
            "removing keys must not reorder the ones that stay: {snippet}"
        );
    }

    #[test]
    fn native_opencode_common_config_excludes_provider_credentials() {
        let config = json!({
            "settings": {"baseURL": "https://native.example", "apiKey": "test", "timeout": 1000},
            "body": {"metadata": {"keep": true}}
        });
        let common: Value = serde_json::from_str(
            &ProviderService::extract_common_config_snippet_from_settings(
                AppType::OpenCode,
                &config,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            common,
            json!({"settings": {"timeout": 1000}, "body": {"metadata": {"keep": true}}})
        );
    }

    #[test]
    #[serial]
    fn native_opencode_provider_keeps_source_format_through_database_and_sync() {
        use crate::provider::OpenCodeConfigFormat;
        for native in [
            json!({}),
            json!({"models": {"alias": {"modelID": "upstream", "limit": {"input": 10000}}}}),
            json!({
                "package": "@opencode/ai/providers/anthropic",
                "settings": {"baseURL": "https://native.example", "apiKey": "test"},
                "headers": {"X-Tenant": "example"},
                "body": {"metadata": {"keep": true}},
                "models": {"model": {"capabilities": {"tools": true, "input": ["text"], "output": ["text"]}, "variants": [
                    {"id": "low", "settings": {"reasoningEffort": "low"}},
                    {"id": "high", "settings": {"reasoningEffort": "high"}}
                ]}}
            }),
        ] {
            with_test_home(|state, _| {
                // Also exercise upgrading an existing DB entry with no source metadata.
                let existing = Provider::with_id(
                    "anthropic".into(),
                    "Existing name".into(),
                    native.clone(),
                    None,
                );
                state.db.save_provider("opencode", &existing).unwrap();
                crate::opencode_config::set_provider_with_format(
                    "anthropic",
                    native.clone(),
                    OpenCodeConfigFormat::V2,
                )
                .unwrap();
                assert_eq!(import_opencode_providers_from_live(state).unwrap(), 1);
                assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);
                let mut saved = state
                    .db
                    .get_provider_by_id("anthropic", "opencode")
                    .unwrap()
                    .unwrap();
                assert_eq!(saved.name, "Existing name");
                assert_eq!(saved.settings_config, native);
                assert_eq!(
                    saved.meta.as_ref().unwrap().opencode_config_format,
                    Some(OpenCodeConfigFormat::V2)
                );

                // Source metadata must survive removal and re-enabling even for {}.
                crate::opencode_config::remove_provider("anthropic").unwrap();
                live::write_live_snapshot(&AppType::OpenCode, &saved).unwrap();
                assert_eq!(
                    crate::opencode_config::read_opencode_config().unwrap()["providers"]
                        ["anthropic"],
                    native
                );
                saved.settings_config["name"] = json!("Edited native provider");
                let expected = saved.settings_config.clone();
                ProviderService::update(state, AppType::OpenCode, None, saved).unwrap();
                let config = crate::opencode_config::read_opencode_config().unwrap();
                assert_eq!(config["providers"]["anthropic"], expected);
                assert!(config.get("provider").is_none());

                let mut full = Provider::with_id(
                    "anthropic".into(),
                    "Full config".into(),
                    json!({"providers": {"anthropic": expected}}),
                    None,
                );
                live::write_live_snapshot(&AppType::OpenCode, &full).unwrap();
                let before =
                    std::fs::read(crate::opencode_config::try_get_opencode_config_path().unwrap())
                        .unwrap();
                full.settings_config = json!({"providers": {"other": {}}});
                assert!(live::write_live_snapshot(&AppType::OpenCode, &full).is_err());
                assert_eq!(
                    std::fs::read(crate::opencode_config::try_get_opencode_config_path().unwrap())
                        .unwrap(),
                    before
                );
            });
        }
    }

    #[test]
    #[serial]
    fn malformed_native_opencode_provider_allows_legacy_import_update_and_sync() {
        use crate::provider::OpenCodeConfigFormat;
        for native in [
            json!({"package": false}),
            json!({"models": {"m": {"variants": {}}}}),
            json!({"settings": {"timeout": "1000"}}),
            json!({"models": {"m": {"limit": {"input": "1000"}}}}),
            json!({"models": {"m": {"capabilities": {"tools": true}}}}),
        ] {
            for existing in [false, true] {
                with_test_home(|state, _| {
                    let provider = opencode_provider("shared");
                    if existing {
                        state.db.save_provider("opencode", &provider).unwrap();
                    }
                    let mut expected = json!({
                        "provider": {"shared": provider.settings_config},
                        "providers": {"shared": native},
                        "model": "shared/gpt-4o"
                    });
                    write_json_file(
                        &crate::opencode_config::try_get_opencode_config_path().unwrap(),
                        &expected,
                    )
                    .unwrap();
                    import_opencode_providers_from_live(state).unwrap();
                    let mut saved = state
                        .db
                        .get_provider_by_id("shared", "opencode")
                        .unwrap()
                        .unwrap();
                    assert_eq!(saved.settings_config, provider.settings_config, "{native}");
                    assert_ne!(
                        saved
                            .meta
                            .as_ref()
                            .and_then(|meta| meta.opencode_config_format),
                        Some(OpenCodeConfigFormat::V2)
                    );
                    assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);

                    saved.settings_config["options"]["apiKey"] = json!("fake-new");
                    ProviderService::update(state, AppType::OpenCode, None, saved.clone()).unwrap();
                    expected["provider"]["shared"] = saved.settings_config.clone();
                    assert_eq!(
                        crate::opencode_config::read_opencode_config().unwrap(),
                        expected
                    );
                    assert_eq!(
                        state
                            .db
                            .get_provider_by_id("shared", "opencode")
                            .unwrap()
                            .unwrap()
                            .settings_config,
                        saved.settings_config
                    );

                    saved.settings_config["options"]["apiKey"] = json!("fake-synced");
                    state.db.save_provider("opencode", &saved).unwrap();
                    ProviderService::sync_current_provider_for_app(state, AppType::OpenCode)
                        .unwrap();
                    expected["provider"]["shared"] = saved.settings_config;
                    assert_eq!(
                        crate::opencode_config::read_opencode_config().unwrap(),
                        expected
                    );
                    assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);
                });
            }
        }
    }

    #[test]
    #[serial]
    fn invalid_native_opencode_edit_is_rejected_before_saving() {
        use crate::provider::OpenCodeConfigFormat;
        with_test_home(|state, _| {
            let native = json!({"settings": {"baseURL": "https://a.example"}});
            crate::opencode_config::set_provider_with_format(
                "native",
                native.clone(),
                OpenCodeConfigFormat::V2,
            )
            .unwrap();
            import_opencode_providers_from_live(state).unwrap();
            let mut edited = state
                .db
                .get_provider_by_id("native", "opencode")
                .unwrap()
                .unwrap();
            // OpenCode requires tools, input and output together.
            edited.settings_config = json!({"settings": {"baseURL": "https://b.example"}, "models": {"m": {"capabilities": {"tools": true}}}});

            let err = ProviderService::update(state, AppType::OpenCode, None, edited.clone())
                .unwrap_err()
                .to_string();
            assert!(err.contains("models.m.capabilities"), "{err}");
            edited.id = "added".into();
            assert!(ProviderService::add(state, AppType::OpenCode, edited, true).is_err());

            let saved = state
                .db
                .get_provider_by_id("native", "opencode")
                .unwrap()
                .unwrap();
            assert_eq!(saved.settings_config, native);
            assert!(state
                .db
                .get_provider_by_id("added", "opencode")
                .unwrap()
                .is_none());
            assert_eq!(
                crate::opencode_config::read_opencode_config().unwrap()["providers"]["native"],
                native
            );
        });
    }

    #[test]
    #[serial]
    fn full_opencode_config_writes_legacy_entry_behind_invalid_native() {
        with_test_home(|_, _| {
            let legacy =
                json!({"npm": "@ai-sdk/openai", "options": {"apiKey": "v1"}, "models": {"m": {}}});
            let full = Provider::with_id(
                "shared".into(),
                "Full config".into(),
                json!({"provider": {"shared": legacy}, "providers": {"shared": {"package": false}}}),
                None,
            );
            live::write_live_snapshot(&AppType::OpenCode, &full).unwrap();
            let config = crate::opencode_config::read_opencode_config().unwrap();
            assert_eq!(config["provider"]["shared"], legacy);
            assert!(config.get("providers").is_none());
        });
    }

    #[test]
    #[serial]
    fn opencode_provider_roundtrip_preserves_fields_on_import_and_update() {
        with_test_home(|state, _| {
            let mut provider = opencode_provider("roundtrip-opencode");
            provider.settings_config["api"] = json!("https://api.example.com/v1");
            provider.settings_config["env"] = json!(["EXAMPLE_API_KEY"]);
            provider.settings_config["models"]["gpt-4o"]["limit"] = json!({
                "input": 120000,
                "context": 128000,
                "output": 8000
            });
            crate::opencode_config::set_provider(&provider.id, provider.settings_config.clone())
                .expect("seed opencode live provider");

            assert_eq!(import_opencode_providers_from_live(state).unwrap(), 1);
            let mut saved = state
                .db
                .get_provider_by_id(&provider.id, AppType::OpenCode.as_str())
                .unwrap()
                .expect("imported provider");
            assert_eq!(saved.settings_config, provider.settings_config);
            assert_eq!(import_opencode_providers_from_live(state).unwrap(), 0);

            saved.settings_config["options"]["apiKey"] = json!("updated-key");
            let expected = saved.settings_config.clone();
            ProviderService::update(state, AppType::OpenCode, None, saved)
                .expect("update imported provider");
            let live = crate::opencode_config::get_providers().unwrap();
            assert_eq!(live[&provider.id], expected);
        });
    }

    #[test]
    #[serial]
    fn opencode_provider_roundtrip_preserves_fields_on_live_write() {
        with_test_home(|_, _| {
            let mut provider = opencode_provider("write-opencode");
            provider.settings_config["api"] = json!("https://api.example.com/v1");
            provider.settings_config["env"] = json!(["EXAMPLE_API_KEY"]);
            provider.settings_config["models"]["gpt-4o"]["limit"] = json!({
                "input": 120000,
                "context": 128000,
                "output": 8000
            });
            let expected = provider.settings_config.clone();

            // Exercise the full-config fragment extraction as well as the writer.
            provider.settings_config = json!({
                "$schema": "https://opencode.ai/config.json",
                "provider": { provider.id.clone(): expected.clone() }
            });
            live::write_live_snapshot(&AppType::OpenCode, &provider)
                .expect("write opencode provider");

            let live = crate::opencode_config::get_providers().unwrap();
            assert_eq!(live[&provider.id], expected);
        });
    }

    #[test]
    #[serial]
    fn add_first_managed_codex_with_missing_account_leaves_no_provider_or_live_state() {
        with_test_home(|state, _| {
            crate::settings::reload_settings().expect("reload settings");
            let provider = managed_codex_provider("managed-missing", "acct-missing");
            let auth_path = crate::codex_config::get_codex_auth_path();
            assert!(!auth_path.exists());
            ProviderService::add(state, AppType::Codex, provider.clone(), false).expect(
                "saving an official source does not connect its historical account binding",
            );
            assert!(state
                .db
                .get_provider_by_id(&provider.id, "codex")
                .unwrap()
                .is_some());
            assert_eq!(
                state.db.get_current_provider("codex").unwrap().as_deref(),
                Some(provider.id.as_str())
            );
            assert!(
                !auth_path.exists(),
                "account connection remains an explicit Managed Auth operation"
            );
        });
    }

    #[test]
    #[serial]
    fn add_first_managed_codex_current_failure_rolls_forward_on_recovery() {
        with_test_home(|state, _| {
            crate::settings::reload_settings().expect("reload settings");
            tauri::async_runtime::block_on(async {
                state
                    .codex_oauth_manager
                    .add_test_account_with_user_identity(
                        "acct-managed",
                        "managed-token",
                        "managed-user",
                    )
                    .await
                    .expect("seed managed Codex OAuth account");
            });

            let provider = managed_codex_provider("managed-first", "acct-managed");
            let live_before = crate::codex_config::CodexLiveStateSnapshot::capture()
                .expect("capture empty Codex live state");
            {
                let conn = state.db.conn.lock().expect("lock database");
                conn.execute_batch(
                    "CREATE TRIGGER reject_first_managed_current_update
                     BEFORE UPDATE OF is_current ON providers
                     WHEN NEW.app_type = 'codex'
                       AND NEW.id = 'managed-first'
                       AND NEW.is_current = 1
                     BEGIN
                       SELECT RAISE(ABORT, 'forced first managed Codex current failure');
                     END;",
                )
                .expect("install first-current failure trigger");
            }

            let error = ProviderService::add(state, AppType::Codex, provider.clone(), false)
                .expect_err("DB current failure surfaces");
            assert_eq!(error.to_string(), "provider_save_failed");
            // First activation uses the existing compensating transaction.
            assert!(state
                .db
                .get_provider_by_id(&provider.id, "codex")
                .unwrap()
                .is_none());
            assert!(!crate::mode::operation::has_pending("codex"));
            assert_eq!(
                crate::codex_config::CodexLiveStateSnapshot::capture().unwrap(),
                live_before
            );

            state
                .db
                .conn
                .lock()
                .expect("lock database")
                .execute_batch("DROP TRIGGER reject_first_managed_current_update;")
                .expect("drop trigger");
            ProviderService::add(state, AppType::Codex, provider.clone(), false)
                .expect("retry after removing DB failure");
            assert!(!crate::mode::operation::has_pending(
                AppType::Codex.as_str()
            ));
            assert_eq!(
                state
                    .db
                    .get_current_provider(AppType::Codex.as_str())
                    .expect("read current after recovery")
                    .as_deref(),
                Some(provider.id.as_str())
            );
        });
    }

    #[test]
    #[serial]
    fn managed_codex_switch_db_current_failure_rolls_forward_on_recovery() {
        with_test_home(|state, _| {
            crate::settings::reload_settings().expect("reload settings");
            tauri::async_runtime::block_on(async {
                state
                    .codex_oauth_manager
                    .add_test_account_with_user_identity(
                        "acct-managed-a",
                        "managed-token-a",
                        "user-a",
                    )
                    .await
                    .expect("seed first managed Codex OAuth account");
                state
                    .codex_oauth_manager
                    .add_test_account_with_user_identity(
                        "acct-managed-b",
                        "managed-token-b",
                        "user-b",
                    )
                    .await
                    .expect("seed second managed Codex OAuth account");
            });

            let managed_provider = |id: &str, account_id: &str, model: &str| {
                let mut provider = Provider::with_id(
                    id.to_string(),
                    format!("Managed {id}"),
                    json!({
                        "auth": {},
                        "config": format!("model = \"{model}\"\n"),
                        "modelCatalog": {
                            "models": [{ "model": model }]
                        }
                    }),
                    None,
                );
                provider.category = Some("official".to_string());
                provider.meta = Some(ProviderMeta {
                    auth_binding: Some(AuthBinding {
                        source: AuthBindingSource::ManagedAccount,
                        auth_provider: Some("codex_oauth".to_string()),
                        account_id: Some(account_id.to_string()),
                    }),
                    ..Default::default()
                });
                provider
            };

            let provider_a = managed_provider("managed-a", "acct-managed-a", "gpt-5.4-managed-a");
            let provider_b = managed_provider("managed-b", "acct-managed-b", "gpt-5.4-managed-b");
            state
                .db
                .save_provider(AppType::Codex.as_str(), &provider_a)
                .expect("save first managed provider");
            state
                .db
                .save_provider(AppType::Codex.as_str(), &provider_b)
                .expect("save second managed provider");

            ProviderService::switch(state, AppType::Codex, &provider_a.id)
                .expect("activate first managed provider");
            let auth_before = std::fs::read(crate::codex_config::get_codex_auth_path()).ok();
            assert_eq!(
                auth_before, None,
                "source selection never connects the bound account"
            );
            assert!(
                crate::codex_config::get_codex_config_path().exists(),
                "baseline must include config.toml"
            );
            assert!(
                crate::codex_config::get_codex_model_catalog_path().exists(),
                "baseline must include the generated model catalog"
            );
            let live_before = crate::codex_config::CodexLiveStateSnapshot::capture()
                .expect("capture auth/config/catalog/marker before failed switch");

            {
                let conn = state.db.conn.lock().expect("lock database");
                conn.execute_batch(
                    "CREATE TRIGGER reject_managed_b_current_update
                     BEFORE UPDATE OF is_current ON providers
                     WHEN NEW.app_type = 'codex'
                       AND NEW.id = 'managed-b'
                       AND NEW.is_current = 1
                     BEGIN
                       SELECT RAISE(ABORT, 'forced managed Codex current failure');
                     END;",
                )
                .expect("install current-provider failure trigger");
            }

            let error = ProviderService::switch(state, AppType::Codex, &provider_b.id)
                .expect_err("DB current failure should abort managed switch");
            assert!(
                error
                    .to_string()
                    .contains("forced managed Codex current failure"),
                "switch should surface the DB commit failure, got: {error}"
            );

            // 文件已经发布，只是指针没落定：不回滚，pending 等着补完。
            assert_ne!(
                crate::codex_config::CodexLiveStateSnapshot::capture().expect("capture live"),
                live_before
            );
            assert_eq!(
                std::fs::read(crate::codex_config::get_codex_auth_path()).ok(),
                auth_before,
                "config recovery never rotates account credentials"
            );
            assert!(crate::mode::operation::has_pending(AppType::Codex.as_str()));

            state
                .db
                .conn
                .lock()
                .expect("lock database")
                .execute_batch("DROP TRIGGER reject_managed_b_current_update;")
                .expect("drop trigger");
            crate::mode::operation::recover_on_startup(&state.db);
            assert!(!crate::mode::operation::has_pending(
                AppType::Codex.as_str()
            ));
            assert_eq!(
                crate::settings::get_current_provider(&AppType::Codex).as_deref(),
                Some(provider_b.id.as_str())
            );
            assert_eq!(
                state
                    .db
                    .get_current_provider(AppType::Codex.as_str())
                    .expect("read DB current after recovery")
                    .as_deref(),
                Some(provider_b.id.as_str())
            );
        });
    }

    #[test]
    #[serial]
    fn managed_codex_update_rechecks_current_after_waiting_for_switch_lock() {
        with_test_home(|state, _| {
            crate::settings::reload_settings().expect("reload settings");
            tauri::async_runtime::block_on(async {
                state
                    .codex_oauth_manager
                    .add_test_account_with_user_identity(
                        "acct-managed-a",
                        "managed-token-a",
                        "user-a",
                    )
                    .await
                    .expect("seed managed account A");
                state
                    .codex_oauth_manager
                    .add_test_account_with_user_identity(
                        "acct-managed-b",
                        "managed-token-b",
                        "user-b",
                    )
                    .await
                    .expect("seed managed account B");
            });

            let mut official = Provider::with_id(
                "managed-official-a".to_string(),
                "OpenAI Official".to_string(),
                json!({ "auth": {}, "config": "model = \"gpt-5.4\"\n" }),
                None,
            );
            official.category = Some("official".to_string());
            official.meta = Some(ProviderMeta {
                auth_binding: Some(AuthBinding {
                    source: AuthBindingSource::ManagedAccount,
                    auth_provider: Some("codex_oauth".to_string()),
                    account_id: Some("acct-managed-a".to_string()),
                }),
                ..Default::default()
            });
            state
                .db
                .save_provider(AppType::Codex.as_str(), &official)
                .expect("save official A");
            state
                .db
                .set_current_provider(AppType::Codex.as_str(), &official.id)
                .expect("set official current");
            crate::settings::set_current_provider(&AppType::Codex, Some(&official.id))
                .expect("set local official current");

            let mut third_party = Provider::with_id(
                "third-party-current".to_string(),
                "Third Party".to_string(),
                json!({
                    "auth": { "OPENAI_API_KEY": "sk-third" },
                    "config": r#"model_provider = "third"
[model_providers.third]
name = "Third"
base_url = "https://third.example/v1"
wire_api = "responses"
"#
                }),
                None,
            );
            third_party.category = Some("custom".to_string());
            state
                .db
                .save_provider(AppType::Codex.as_str(), &third_party)
                .expect("save third party");

            let mut updated = official.clone();
            updated
                .meta
                .as_mut()
                .and_then(|meta| meta.auth_binding.as_mut())
                .expect("managed binding")
                .account_id = Some("acct-managed-b".to_string());

            let switch_guard = tauri::async_runtime::block_on(
                state
                    .proxy_service
                    .lock_switch_for_app(AppType::Codex.as_str()),
            );
            let (started_tx, started_rx) = std::sync::mpsc::channel();
            let (update_result, live_after_switch) = std::thread::scope(|scope| {
                let updater = scope.spawn(move || {
                    started_tx.send(()).expect("signal updater start");
                    ProviderService::update(state, AppType::Codex, None, updated)
                });
                started_rx.recv().expect("wait for updater");

                // This emulates a switch that already owns the per-app lock and
                // commits a different current target before the queued update is
                // allowed to inspect current/existing state.
                state
                    .db
                    .set_current_provider(AppType::Codex.as_str(), &third_party.id)
                    .expect("switch DB current to third party");
                crate::settings::set_current_provider(
                    &AppType::Codex,
                    Some(third_party.id.as_str()),
                )
                .expect("switch local current to third party");
                write_live_for_state(state, &AppType::Codex, &third_party)
                    .expect("write third-party live");
                let live_after_switch = crate::codex_config::CodexLiveStateSnapshot::capture()
                    .expect("capture third-party live");

                drop(switch_guard);
                let result = updater.join().expect("join managed updater");
                (result, live_after_switch)
            });

            update_result.expect("save queued non-current managed row");
            assert_eq!(
                state
                    .db
                    .get_current_provider(AppType::Codex.as_str())
                    .expect("read DB current")
                    .as_deref(),
                Some(third_party.id.as_str())
            );
            assert_eq!(
                crate::codex_config::CodexLiveStateSnapshot::capture()
                    .expect("capture live after queued update"),
                live_after_switch,
                "queued provider edit must not rewrite the newly switched current live"
            );
            let saved_official = state
                .db
                .get_provider_by_id(&official.id, AppType::Codex.as_str())
                .expect("read saved official")
                .expect("official exists");
            assert_eq!(
                saved_official
                    .meta
                    .as_ref()
                    .and_then(|meta| meta.managed_account_id_for("codex_oauth")),
                Some("acct-managed-b".to_string())
            );
        });
    }
}

pub(crate) struct PaletteWrite<'a> {
    pub reuse: bool,
    pub expected: Option<String>,
    pub valid: &'a dyn Fn() -> bool,
}

impl ProviderService {
    #[cfg(test)]
    pub(crate) fn managed_codex_oauth_account_id(provider: &Provider) -> Option<String> {
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.managed_account_id_for("codex_oauth"))
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
    }

    pub fn quick_setup_write_targets(
        app_type: &AppType,
    ) -> Result<Vec<QuickSetupWriteTarget>, AppError> {
        let paths = match app_type {
            AppType::Claude => vec![crate::config::get_claude_settings_path()],
            AppType::Codex => {
                vec![crate::codex_config::get_codex_config_path()]
            }
            AppType::GrokBuild => vec![crate::grok_config::get_grok_config_path()],
            _ => {
                return Err(AppError::Message(
                    "Provider Quick Setup write targets are unavailable".to_string(),
                ))
            }
        };
        paths
            .into_iter()
            .map(|path| crate::config::file_write_target(&path))
            .collect()
    }

    pub(crate) fn source_write_targets(
        app_type: &AppType,
        provider: &Provider,
    ) -> Result<Vec<QuickSetupWriteTarget>, AppError> {
        let mut targets = Self::quick_setup_write_targets(app_type)?;
        if matches!(app_type, AppType::Codex)
            && !is_quick_setup_provider_id(app_type, &provider.id)
            && crate::codex_config::codex_model_catalog_write_required(&provider.settings_config)
        {
            targets.push(crate::config::file_write_target(
                &crate::codex_config::get_codex_model_catalog_path(),
            )?);
        }
        Ok(targets)
    }

    /// Execute a provider mutation and derive the restart-relevant live result
    /// from the final `~/.codex/config.toml` bytes. Non-Codex apps deliberately
    /// skip both reads and always return `false`; only the Codex live file is
    /// relevant to the Codex Desktop restart coordinator.
    ///
    /// If either snapshot cannot be read, this returns an error instead of
    /// guessing. The mutation may already have succeeded in the post-read
    /// failure case, but falsely claiming no live change would be less safe
    /// than surfacing that observation failure to the caller.
    pub fn with_live_config_result<T>(
        app_type: AppType,
        mutation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<ProviderMutationResult<T>, AppError> {
        let _file_scope = crate::config::file_mutation_scope();
        let before = matches!(app_type, AppType::Codex)
            .then(read_codex_live_config_bytes)
            .transpose()?;
        let value = mutation()?;
        let after = matches!(app_type, AppType::Codex)
            .then(read_codex_live_config_bytes)
            .transpose()?;

        Ok(ProviderMutationResult {
            snapshot_id: None,
            value,
            live_config_changed: before
                .zip(after)
                .is_some_and(|(before, after)| before != after),
            app: app_type.as_str().to_owned(),
            warning_codes: Vec::new(),
        })
    }

    pub(crate) fn tracked_mutation<T>(
        state: &AppState,
        app: AppType,
        operation: snapshot::Mutation<'_>,
        mutation: impl FnOnce() -> Result<T, AppError>,
    ) -> Result<ProviderMutationResult<T>, AppError> {
        if !snapshot::supported(&app) {
            return Self::with_live_config_result(app, mutation);
        }
        let _transaction = crate::services::change_snapshot::transaction_lock()?;
        let _guard = if app.supports_local_proxy() {
            crate::mode::controller::lock_settled_blocking(state, &app)?
        } else {
            Some(Self::lock_provider_mutation(state, &app))
        };
        let _scope = crate::config::file_mutation_scope();
        let (capture, database_only) = operation.capture(state, &app)?;
        let applied = if database_only {
            mutation().map(|value| ProviderMutationResult {
                snapshot_id: None,
                value,
                app: app.as_str().into(),
                live_config_changed: false,
                warning_codes: vec![],
            })
        } else {
            Self::with_live_config_result(app, mutation)
        };
        let mut result = match applied {
            Ok(result) => result,
            Err(error) => {
                capture.abort(state)?;
                return Err(error);
            }
        };
        result.snapshot_id = capture.finish(state)?;
        Ok(result)
    }

    pub(crate) fn switch_tracked(
        state: &AppState,
        app: AppType,
        id: &str,
    ) -> Result<ProviderMutationResult<SwitchResult>, AppError> {
        Self::tracked_mutation(
            state,
            app.clone(),
            snapshot::Mutation::Switch { id },
            || {
                if snapshot::supported(&app) {
                    Self::switch_with_lock_held(state, app, id)
                } else {
                    Self::switch(state, app, id)
                }
            },
        )
    }

    pub(crate) fn add_for_tracked_mutation(
        state: &AppState,
        app: AppType,
        provider: Provider,
        live: bool,
    ) -> Result<bool, AppError> {
        if snapshot::supported(&app) {
            Self::add_with_initial_activation(state, app, provider, live, true)
        } else {
            Self::add(state, app, provider, live)
        }
    }

    pub(crate) fn update_for_tracked_mutation(
        state: &AppState,
        app: AppType,
        id: Option<&str>,
        provider: Provider,
    ) -> Result<bool, AppError> {
        if snapshot::supported(&app) {
            Self::update_with_lock_held(state, app, id, provider)
        } else {
            Self::update(state, app, id, provider)
        }
    }
    fn normalize_provider_if_claude(app_type: &AppType, provider: &mut Provider) {
        if matches!(app_type, AppType::Claude) {
            let mut v = provider.settings_config.clone();
            if normalize_claude_models_in_value(&mut v) {
                provider.settings_config = v;
            }
        }
    }

    fn quick_setup_persisted_provider_matches(
        db: &crate::database::Database,
        expected: &Provider,
        persisted: &Provider,
    ) -> Result<bool, AppError> {
        let expected = ProviderCredentials::comparison(db, expected, persisted)?;
        // Compare every persisted provider field, including custom endpoints
        // stored in the companion table, so an imported SQLite trigger cannot
        // alter a credential, endpoint, model, or other provider field while
        // still letting quick setup report success.
        let expected_meta = serde_json::to_value(expected.meta.clone().unwrap_or_default())
            .map_err(|error| AppError::Database(error.to_string()))?;
        let persisted_meta = serde_json::to_value(persisted.meta.clone().unwrap_or_default())
            .map_err(|error| AppError::Database(error.to_string()))?;

        Ok(expected.id == persisted.id
            && expected.name == persisted.name
            && expected.settings_config == persisted.settings_config
            && expected.website_url == persisted.website_url
            && expected.category == persisted.category
            && expected.created_at == persisted.created_at
            && expected.sort_index == persisted.sort_index
            && expected.notes == persisted.notes
            && expected_meta == persisted_meta
            && expected.icon == persisted.icon
            && expected.icon_color == persisted.icon_color
            && expected.in_failover_queue == persisted.in_failover_queue)
    }

    fn reject_quick_setup_secret_collisions(
        app_type: &AppType,
        provider: &Provider,
    ) -> Result<(), AppError> {
        let grok_api_key = match app_type {
            AppType::GrokBuild => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(crate::grok_config::extract_inline_api_key),
            _ => None,
        };
        let api_key = match app_type {
            AppType::Claude => provider
                .settings_config
                .pointer("/env/ANTHROPIC_AUTH_TOKEN")
                .and_then(Value::as_str),
            AppType::Codex => provider
                .settings_config
                .pointer("/auth/OPENAI_API_KEY")
                .and_then(Value::as_str),
            AppType::GrokBuild => grok_api_key.as_deref(),
            _ => None,
        }
        .map(str::trim)
        .filter(|value| !value.is_empty());
        let model_id = match app_type {
            AppType::Claude => provider
                .settings_config
                .pointer("/env/ANTHROPIC_MODEL")
                .and_then(Value::as_str)
                .map(str::trim)
                .map(str::to_string),
            AppType::Codex => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(crate::codex_config::codex_top_level_model)
                .map(|value| value.trim().to_string()),
            AppType::GrokBuild => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(|config| {
                    config
                        .parse::<toml_edit::DocumentMut>()
                        .ok()?
                        .get("models")?
                        .get("default")?
                        .as_str()
                        .map(str::to_string)
                }),
            _ => None,
        };

        if api_key.is_some_and(|api_key| {
            provider.id.trim().contains(api_key)
                || provider.name.trim().contains(api_key)
                || model_id
                    .as_deref()
                    .is_some_and(|model_id| model_id.contains(api_key))
        }) {
            return Err(AppError::Message(
                "Provider quick setup contains a sensitive-field collision".to_string(),
            ));
        }
        Ok(())
    }

    fn validate_quick_setup_base_url(
        app_type: &AppType,
        provider: &Provider,
    ) -> Result<(), AppError> {
        let raw = match app_type {
            AppType::Claude => provider
                .settings_config
                .pointer("/env/ANTHROPIC_BASE_URL")
                .and_then(Value::as_str)
                .map(str::to_string),
            AppType::Codex => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(|config| config.parse::<toml_edit::DocumentMut>().ok())
                .and_then(|document| {
                    document
                        .get("model_providers")?
                        .get("custom")?
                        .get("base_url")?
                        .as_str()
                        .map(str::to_string)
                }),
            AppType::GrokBuild => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(crate::grok_config::extract_base_url),
            _ => None,
        }
        .ok_or_else(|| AppError::Message("Provider quick setup URL is invalid".to_string()))?;
        let parsed = url::Url::parse(raw.trim())
            .map_err(|_| AppError::Message("Provider quick setup URL is invalid".to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(AppError::Message(
                "Provider quick setup URL is invalid".to_string(),
            ));
        }
        let grok_api_key = match app_type {
            AppType::GrokBuild => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(crate::grok_config::extract_inline_api_key),
            _ => None,
        };
        let api_key = match app_type {
            AppType::Claude => provider
                .settings_config
                .pointer("/env/ANTHROPIC_AUTH_TOKEN")
                .and_then(Value::as_str),
            AppType::Codex => provider
                .settings_config
                .pointer("/auth/OPENAI_API_KEY")
                .and_then(Value::as_str),
            AppType::GrokBuild => grok_api_key.as_deref(),
            _ => None,
        }
        .map(str::trim)
        .filter(|value| !value.is_empty());
        if let Some(api_key) = api_key {
            let credential_host = api_key.to_ascii_lowercase();
            let host_collision = parsed
                .host_str()
                .is_some_and(|host| host.contains(&credential_host));
            let path_collision = parsed.path_segments().is_some_and(|segments| {
                segments.into_iter().any(|segment| {
                    percent_decode_url_segment(segment)
                        .is_some_and(|decoded| decoded.contains(api_key))
                        || segment.contains(api_key)
                })
            });
            if host_collision || path_collision {
                return Err(AppError::Message(
                    "Provider quick setup URL is invalid".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Derive non-sensitive warning codes for the exact normalized quick-setup
    /// request while its per-app guard is still held. The reserved Provider ID
    /// is intentionally reused across requests, so a command-layer reread after
    /// releasing the guard could otherwise attribute a later writer's warnings
    /// to this response.
    fn quick_setup_warning_codes(
        state: &AppState,
        app_type: &AppType,
        provider: &Provider,
    ) -> Vec<String> {
        if !matches!(app_type, AppType::Codex) {
            return Vec::new();
        }
        let takeover_enabled =
            futures::executor::block_on(state.db.get_proxy_config_for_app(AppType::Codex.as_str()))
                .map(|config| config.enabled)
                .unwrap_or(false)
                || state
                    .proxy_service
                    .detect_takeover_in_live_config_for_app(&AppType::Codex);
        crate::codex_config::codex_provider_save_warning_codes(provider, takeover_enabled)
    }

    /// Check whether a provider exists in live config, tolerating parse errors
    /// only for providers that are explicitly marked as DB-only.
    fn check_live_config_exists(
        app_type: &AppType,
        provider_id: &str,
        live_config_managed: Option<bool>,
    ) -> Result<bool, AppError> {
        if live_config_managed == Some(false) {
            Ok(provider_exists_in_live_config(app_type, provider_id).unwrap_or(false))
        } else {
            provider_exists_in_live_config(app_type, provider_id)
        }
    }

    fn provider_live_config_managed(provider: &Provider) -> Option<bool> {
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.live_config_managed)
    }

    fn set_provider_live_config_managed(provider: &mut Provider, managed: bool) {
        provider
            .meta
            .get_or_insert_with(Default::default)
            .live_config_managed = Some(managed);
    }

    fn normalize_usage_script_credential_overrides(app_type: &AppType, provider: &mut Provider) {
        let current_credentials = provider.resolve_usage_credentials(app_type);

        let Some(usage_script) = provider
            .meta
            .as_mut()
            .and_then(|meta| meta.usage_script.as_mut())
        else {
            return;
        };

        if usage_script.template_type.as_deref() == Some("token_plan") {
            return;
        }

        if usage_script.api_key.as_deref().is_some_and(|api_key| {
            Self::should_clear_usage_api_key_override(api_key, &current_credentials)
        }) {
            usage_script.api_key = None;
        }

        if usage_script.base_url.as_deref().is_some_and(|base_url| {
            Self::should_clear_usage_base_url_override(base_url, &current_credentials)
        }) {
            usage_script.base_url = None;
        }
    }

    fn should_clear_usage_api_key_override(
        script_api_key: &str,
        current_credentials: &(String, String),
    ) -> bool {
        let candidate = script_api_key.trim();
        if candidate.is_empty() {
            return true;
        }

        let matches_provider_key = |api_key: &str| {
            let api_key = api_key.trim();
            !api_key.is_empty() && api_key == candidate
        };

        matches_provider_key(&current_credentials.1)
    }

    fn should_clear_usage_base_url_override(
        script_base_url: &str,
        current_credentials: &(String, String),
    ) -> bool {
        let candidate = Self::normalize_usage_base_url_for_compare(script_base_url);
        if candidate.is_empty() {
            return true;
        }

        let matches_provider_base_url = |base_url: &str| {
            let base_url = Self::normalize_usage_base_url_for_compare(base_url);
            !base_url.is_empty() && base_url == candidate
        };

        matches_provider_base_url(&current_credentials.0)
    }

    fn normalize_usage_base_url_for_compare(base_url: &str) -> String {
        base_url.trim().trim_end_matches('/').to_string()
    }

    /// List all providers for an app type
    pub fn list(
        state: &AppState,
        app_type: AppType,
    ) -> Result<IndexMap<String, Provider>, AppError> {
        state
            .db
            .get_all_providers(app_type.as_str())?
            .into_iter()
            .map(|(id, provider)| {
                Ok((
                    id,
                    if app_type == AppType::Codex {
                        ProviderCredentials::renderer_projection(&provider)?
                    } else {
                        provider
                    },
                ))
            })
            .collect()
    }

    /// Get current provider ID
    ///
    /// 使用有效的当前供应商 ID（验证过存在性）。
    /// 优先从本地 settings 读取，验证后 fallback 到数据库的 is_current 字段。
    /// 这确保了云同步场景下多设备可以独立选择供应商，且返回的 ID 一定有效。
    ///
    /// 对于累加模式应用（OpenCode, OpenClaw），不存在"当前供应商"概念，直接返回空字符串。
    pub fn current(state: &AppState, app_type: AppType) -> Result<String, AppError> {
        // Additive mode apps have no "current" provider concept
        if app_type.is_additive_mode() {
            return Ok(String::new());
        }
        // 代理模式下界面上的「当前」是代理路由到的那家。
        crate::mode::current::provider_for(
            &state.db,
            &app_type,
            crate::mode::current::Purpose::InUse,
        )
        .map(|opt| opt.unwrap_or_default())
    }

    /// Add a new provider
    pub fn add(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
        add_to_live: bool,
    ) -> Result<bool, AppError> {
        let _guard =
            futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
        Self::add_with_initial_activation(state, app_type, provider, add_to_live, true)
    }

    /// Store a provider without selecting it as the initial provider or
    /// writing any live configuration. Deep-link imports use this path until
    /// the confirmation UI has recorded an explicit activation approval.
    pub fn add_draft(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<bool, AppError> {
        let _guard =
            futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
        Self::add_with_initial_activation(state, app_type, provider, false, false)
    }

    /// Atomically store and activate a Claude/Codex quick-setup provider while
    /// holding the same per-app guard used by provider switches and takeover.
    /// All fallible live preparation happens before the provider row/current
    /// selection commit; any later failure compensates DB, settings, backup,
    /// and credential-file state from exact pre-mutation snapshots.
    pub fn apply_quick_setup(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        Self::apply_quick_setup_checked(state, app_type, provider, || true)
    }
    fn apply_quick_setup_checked(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
        admitted: impl FnOnce() -> bool,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        if !matches!(
            app_type,
            AppType::Claude | AppType::Codex | AppType::GrokBuild
        ) {
            return Err(QuickSetupApplyError::invalid_input());
        }
        let reserved_id = match app_type {
            AppType::Claude => QUICK_SETUP_CLAUDE_PROVIDER_ID,
            AppType::Codex => QUICK_SETUP_CODEX_PROVIDER_ID,
            AppType::GrokBuild => QUICK_SETUP_GROKBUILD_PROVIDER_ID,
            _ => unreachable!("quick setup app allowlist was checked above"),
        };
        if provider.id != reserved_id {
            return Err(QuickSetupApplyError::invalid_input());
        }
        Self::reject_quick_setup_secret_collisions(&app_type, &provider)
            .map_err(QuickSetupApplyError::before_write)?;
        Self::validate_quick_setup_base_url(&app_type, &provider)
            .map_err(QuickSetupApplyError::before_write)?;

        let _transaction = crate::services::change_snapshot::transaction_lock()
            .map_err(|e| QuickSetupApplyError::at(Stage::Lock, e, Outcome::NotWritten))?;
        let _guard =
            futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
        #[cfg(test)]
        if batch_setup::EDIT_WAITING_TARGET.replace(false) {
            std::fs::write(
                crate::codex_config::get_codex_config_path(),
                "model='later-change'",
            )
            .unwrap();
        }
        if !admitted() {
            return Err(QuickSetupApplyError::at(
                Stage::Readback,
                AppError::Conflict("配置已变化，请重新预览".into()),
                Outcome::NotWritten,
            ));
        }
        let _scope = crate::config::file_mutation_scope();
        let mut snapshot = snapshot::Capture::start(
            state,
            app_type.as_str(),
            "model_save",
            provider.uses_subscription_proxy(),
            Some(&provider.name),
            &[&provider.id],
            false,
        )
        .map_err(|e| QuickSetupApplyError::at(Stage::Snapshot, e, Outcome::NotWritten))?;
        let mut result = match Self::apply_quick_setup_locked(state, app_type, provider) {
            Ok(result) => result,
            Err(error) => {
                if error.code != QuickSetupApplyFailureCode::ApplyFailedRolledBack {
                    snapshot.preserve_staged();
                }
                return Err(error);
            }
        };
        let staged_id = snapshot.staged_id();
        result.snapshot_id = snapshot.finish(state).map_err(|error| {
            if matches!(&error, AppError::Config(code) if code == "snapshot_observation_failed") {
                let mut failure =
                    QuickSetupApplyError::at(Stage::Readback, error, Outcome::Unknown);
                failure.snapshot_id = Some(staged_id);
                failure
            } else {
                QuickSetupApplyError::at(Stage::Snapshot, error, Outcome::Unknown)
            }
        })?;
        Ok(result)
    }

    /// Legacy request-bearing IPC may no longer authorize a Claude file write.
    /// Internal activation callers keep their existing domain transaction.
    pub fn apply_legacy_quick_setup(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        if app_type == AppType::Claude {
            return Err(QuickSetupApplyError::invalid_input());
        }
        Self::apply_quick_setup(state, app_type, provider)
    }

    /// Quick Setup writer for callers that already hold the per-app mutation
    /// guard. Change Plan upsert reuses this so admission and the single write
    /// stay under one lock without re-entering `lock_switch_for_app`.
    pub(crate) fn apply_quick_setup_with_lock_held(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        Self::apply_quick_setup_locked(state, app_type, provider)
    }

    fn apply_quick_setup_locked(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        let _managed_activation = provider.uses_subscription_proxy().then(|| {
            futures::executor::block_on(state.proxy_service.lock_managed_activation(&app_type))
        });
        if app_type == AppType::OpenCode {
            return Err(QuickSetupApplyError::invalid_input());
        }
        Self::apply_provider_activation_transaction_locked(state, app_type, provider)
    }

    /// Caller owns target and managed activation locks. OpenCode additionally
    /// owns its native config lock from revision admission through compensation.
    fn apply_provider_activation_transaction_locked(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        Self::apply_provider_activation_with_claude_projection_locked(
            state, app_type, provider, None,
        )
    }

    fn apply_provider_activation_with_claude_projection_locked(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
        claude_projection: Option<&claude_write_projection::ClaudeWriteProjection>,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        Self::apply_activation_locked(state, app_type, provider, claude_projection, None)
    }

    pub(crate) fn activate_reviewed_codex(
        state: &AppState,
        provider: Provider,
        review: &PaletteWrite<'_>,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        Self::apply_activation_locked(state, AppType::Codex, provider, None, Some(review))
    }

    fn apply_activation_locked(
        state: &AppState,
        app_type: AppType,
        mut provider: Provider,
        claude_projection: Option<&claude_write_projection::ClaudeWriteProjection>,
        palette: Option<&PaletteWrite<'_>>,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        let reuse = palette.is_some_and(|p| p.reuse);
        if !reuse {
            provider = ProviderCredentials::merge_edit(&state.db, app_type.as_str(), &provider)
                .map_err(QuickSetupApplyError::before_write)?;
        }
        let _file_scope = crate::config::file_mutation_scope();
        let existing_provider = state
            .db
            .get_provider_by_id(&provider.id, app_type.as_str())
            .map_err(QuickSetupApplyError::before_write)?;
        let local_current = crate::settings::snapshot_current_provider(&app_type)
            .map_err(QuickSetupApplyError::before_write)?;
        let db_current = state
            .db
            .activation_current_provider(app_type.as_str())
            .map_err(QuickSetupApplyError::before_write)?;
        let mut live_snapshots = match claude_projection {
            Some(projection) => projection.snapshots(),
            None => {
                snapshot_quick_setup_live(&app_type).map_err(QuickSetupApplyError::before_write)?
            }
        };
        let live_before = matches!(app_type, AppType::Codex)
            .then(read_codex_live_config_bytes)
            .transpose()
            .map_err(QuickSetupApplyError::before_write)?;
        let backup_before =
            futures::executor::block_on(state.db.get_live_backup(app_type.as_str()))
                .map_err(QuickSetupApplyError::before_write)?;

        if !reuse {
            Self::normalize_provider_if_claude(&app_type, &mut provider);
            Self::validate_provider_settings(&app_type, &provider)
                .map_err(QuickSetupApplyError::before_write)?;
            if matches!(app_type, AppType::Codex) {
                crate::codex_config::prepare_codex_provider_features_for_save(
                    &mut provider,
                    existing_provider.is_none(),
                )
                .map_err(QuickSetupApplyError::before_write)?;
            }
            normalize_provider_common_config_for_storage(
                state.db.as_ref(),
                &app_type,
                &mut provider,
            )
            .map_err(QuickSetupApplyError::before_write)?;
            Self::normalize_usage_script_credential_overrides(&app_type, &mut provider);
            if let Some(existing) = &existing_provider {
                // The provider DAO intentionally preserves this queue bit on an
                // update. Make that persistence rule part of the normalized value
                // verified below instead of treating it as trigger interference.
                provider.in_failover_queue = existing.in_failover_queue;
            }
        }
        let managed_subscription = provider.uses_subscription_proxy();
        if managed_subscription
            && (!Self::managed_proxy_account_is_ready(state, &provider)
                || (app_type == AppType::Codex
                    && !Self::managed_proxy_codex_shape_is_valid(&provider)))
        {
            return Err(QuickSetupApplyError::invalid_input());
        }
        let managed_runtime = managed_subscription
            .then(|| {
                futures::executor::block_on(
                    state
                        .proxy_service
                        .snapshot_managed_takeover_runtime(&app_type),
                )
            })
            .transpose()
            .map_err(|e| {
                QuickSetupApplyError::at(Stage::Snapshot, AppError::Message(e), Outcome::NotWritten)
            })?;
        let has_live_backup = backup_before.is_some();
        let live_taken_over = state
            .proxy_service
            .detect_takeover_in_live_config_for_app(&app_type);
        let should_prepare_takeover = has_live_backup || live_taken_over;

        if app_type == AppType::Claude
            && claude_projection.is_none()
            && !managed_subscription
            && !should_prepare_takeover
            && !McpService::get_all_servers(state)
                .map_err(QuickSetupApplyError::before_write)?
                .is_empty()
        {
            live_snapshots.push(
                QuickSetupFileSnapshot::capture(crate::config::get_claude_mcp_path())
                    .map_err(QuickSetupApplyError::before_write)?,
            );
        }

        if let Some(review) = palette {
            if review.reuse != existing_provider.is_some()
                || managed_subscription
                || should_prepare_takeover
                || crate::mode::current::is_proxy(&app_type)
                || !(review.valid)()
            {
                return Err(QuickSetupApplyError::invalid_input());
            }
            headers::guard_direct(&provider).map_err(|_| QuickSetupApplyError::invalid_input())?;
        }
        let mut header_commit = if app_type == AppType::Codex {
            if let Some(plan) = provider
                .meta
                .as_ref()
                .and_then(|m| m.native_header_plan.as_ref())
            {
                if managed_subscription || should_prepare_takeover {
                    return Err(QuickSetupApplyError::invalid_input());
                }
                let commit = headers::HeaderCommit::begin(state, &provider, plan).map_err(|e| {
                    QuickSetupApplyError::before_write(AppError::Message(e.safe_code()))
                })?;
                provider
                    .meta
                    .get_or_insert_with(Default::default)
                    .native_header_projection = Some(commit.projection.clone());
                Some(commit)
            } else {
                if is_quick_setup_provider_id(&app_type, &provider.id) {
                    headers::guard_direct(&provider).map_err(|e| {
                        QuickSetupApplyError::before_write(AppError::Message(e.safe_code()))
                    })?;
                }
                None
            }
        } else {
            None
        };
        let mut stage = Stage::Write;
        let mut written_provider = None;
        let mut local_written = false;
        let mut current_written = false;
        let selected = Some(provider.id.as_str());
        let mutation = (|| -> Result<(SwitchResult, Option<Vec<u8>>), AppError> {
            if let Some(review) = palette {
                // Selection must patch the exact reviewed route. A full direct
                // switch also owns unrelated user model and catalog settings.
                let projected = ProviderCredentials::resolve(&state.db, "codex", &provider)?;
                let _scope = crate::config::file_restore_scope(vec![(
                    crate::codex_config::get_codex_config_path(),
                    review.expected.clone(),
                )])?;
                if !(review.valid)() {
                    return Err(AppError::Conflict("config_external_change".into()));
                }
                live::write_quick_setup_codex_live(&projected)?;
            } else if managed_subscription {
                futures::executor::block_on(
                    state
                        .proxy_service
                        .prepare_managed_takeover(&app_type, &provider),
                )
                .map_err(AppError::Message)?;
            } else if should_prepare_takeover {
                stage = Stage::Backup;
                futures::executor::block_on(
                    state.proxy_service.update_live_backup_from_provider_inner(
                        app_type.as_str(),
                        &provider,
                        None,
                    ),
                )
                .map_err(|error| AppError::Message(format!("更新 Live 备份失败: {error}")))?;

                stage = Stage::Write;
                if matches!(app_type, AppType::Claude) {
                    if let Some(projection) = claude_projection {
                        projection.write_settings()?;
                    } else {
                        futures::executor::block_on(
                            state
                                .proxy_service
                                .sync_claude_live_from_provider_while_proxy_active(&provider),
                        )
                        .map_err(|error| {
                            AppError::Message(format!("同步 Claude Live 配置失败: {error}"))
                        })?;
                    }
                } else if live_taken_over {
                    futures::executor::block_on(
                        state
                            .proxy_service
                            .sync_codex_live_from_provider_while_proxy_active(&provider),
                    )
                    .map_err(|error| {
                        AppError::Message(format!("同步 Codex Live 配置失败: {error}"))
                    })?;
                } else {
                    write_live_with_common_config(state.db.as_ref(), &app_type, &provider)?;
                }
            } else if let Some(projection) = claude_projection {
                projection.write_settings()?;
            } else {
                write_live_with_common_config(state.db.as_ref(), &app_type, &provider)?;
            }

            // Observe final Codex bytes before logical commit or any runtime
            // projection. A failed observation therefore enters the same
            // compensation path without changing current/provider/router/MCP.
            stage = Stage::Readback;
            let _precommit_live_observation = read_quick_setup_live_after(&app_type)?;
            stage = Stage::Write;

            // Commit the exact normalized request provider only after every
            // fallible live/backup preparation and observation has succeeded.
            if !reuse {
                written_provider = Some(ProviderCredentials::save(
                    &state.db,
                    app_type.as_str(),
                    &provider,
                )?);
            }
            crate::settings::restore_current_provider(
                &app_type,
                local_current.as_deref(),
                selected,
            )?;
            local_written = local_current.as_deref() != selected;
            state.db.compare_exchange_current_provider(
                app_type.as_str(),
                db_current.as_deref(),
                selected,
            )?;
            current_written = db_current.as_deref() != selected;

            let mut result = SwitchResult::default();
            // Neither a palette patch nor a reviewed model switch authorizes
            // replacing user-edited MCP entries from the tool inventory.
            let reviewed_codex = app_type == AppType::Codex
                && crate::config::is_reviewed_file(&crate::codex_config::get_codex_config_path());
            if palette.is_none()
                && !reviewed_codex
                && !should_prepare_takeover
                && !managed_subscription
            {
                let mcp_result = match claude_projection {
                    Some(projection) => projection.write_root(),
                    None => McpService::sync_enabled_for_app_inner(state, &app_type),
                };
                if let Err(error) = mcp_result {
                    log::warn!(
                        "quick setup 后重投影 {app_type:?} MCP 失败（将在下次同步时自愈）: {error}"
                    );
                    result.warnings.push("mcp_sync_failed".to_string());
                }
            }
            // Current-marker updates and later database work can execute
            // imported SQLite triggers. Success is authoritative only after
            // rereading both the complete Provider row and DB current marker
            // after those trigger-sensitive statements have finished.
            stage = Stage::Readback;
            let persisted = state
                .db
                .get_provider_by_id(&provider.id, app_type.as_str())?
                .ok_or_else(|| {
                    AppError::Message(
                        "Provider quick setup persistence verification failed".to_string(),
                    )
                })?;
            if !Self::quick_setup_persisted_provider_matches(&state.db, &provider, &persisted)?
                || state
                    .db
                    .activation_current_provider(app_type.as_str())?
                    .as_deref()
                    != selected
                || crate::settings::snapshot_current_provider(&app_type)?.as_deref() != selected
            {
                return Err(AppError::Message(
                    "Provider quick setup persistence verification failed".to_string(),
                ));
            }
            // MCP shares Codex config.toml and the Provider write deliberately
            // replaces that file before reprojecting enabled MCP servers. The
            // mutation result must compare the caller's preimage with the
            // final bytes after that projection, not the intermediate file.
            let live_after = read_quick_setup_live_after(&app_type)?;
            if let Some(commit) = &mut header_commit {
                commit
                    .finish(
                        state,
                        &persisted,
                        live_after.as_deref().ok_or_else(|| {
                            AppError::Message("header_readback_unavailable".into())
                        })?,
                    )
                    .map_err(|e| AppError::Message(e.safe_code()))?;
            }
            Ok((result, live_after))
        })();

        let (value, live_after) = match mutation {
            Ok(value) => value,
            Err(primary) => {
                let mut rollback_errors = Vec::new();
                let owns_live = !managed_subscription
                    || app_type == AppType::Claude
                    || live_snapshots.iter().all(|snapshot| {
                        (app_type == AppType::Codex
                            && snapshot.path == crate::codex_config::get_codex_auth_path())
                            || snapshot.is_owned_by_current_operation().unwrap_or(false)
                    });
                if !owns_live {
                    rollback_errors.push(
                        "Managed target changed externally; recovery evidence retained".to_string(),
                    );
                }
                // Undo only completed writes. Restore the marker before the row:
                // deleting a selected provider would itself clear the marker.
                if current_written {
                    if let Err(error) = state.db.compare_exchange_current_provider(
                        app_type.as_str(),
                        selected,
                        db_current.as_deref(),
                    ) {
                        rollback_errors.push(format!("restore database current: {error}"));
                    }
                }
                if local_written {
                    if let Err(error) = crate::settings::restore_current_provider(
                        &app_type,
                        selected,
                        local_current.as_deref(),
                    ) {
                        rollback_errors.push(format!("restore local current: {error}"));
                    }
                }
                if let Some(written) = written_provider {
                    if let Err(error) = state.db.restore_provider_if_owned(
                        app_type.as_str(),
                        &written,
                        existing_provider.as_ref(),
                        db_current.as_deref() == selected,
                    ) {
                        rollback_errors.push(format!("restore provider: {error}"));
                    }
                }
                if owns_live {
                    let mut files_restored = true;
                    for snapshot in live_snapshots.iter().rev().filter(|snapshot| {
                        !(managed_subscription
                            && app_type == AppType::Codex
                            && snapshot.path == crate::codex_config::get_codex_auth_path())
                    }) {
                        if let Err(error) = snapshot.restore() {
                            files_restored = false;
                            rollback_errors.push(format!("restore live file: {error}"));
                        }
                    }
                    // Keep the recovery record until every file was restored;
                    // a late external writer cannot erase the only evidence.
                    if files_restored {
                        match &backup_before {
                            Some(backup) => {
                                if let Err(error) = futures::executor::block_on(
                                    state.db.restore_live_backup(backup),
                                ) {
                                    rollback_errors.push(format!("restore live backup: {error}"));
                                }
                            }
                            None => {
                                if let Err(error) = futures::executor::block_on(
                                    state.db.delete_live_backup(app_type.as_str()),
                                ) {
                                    rollback_errors.push(format!("remove live backup: {error}"));
                                }
                            }
                        }
                    }
                }
                if let Some(snapshot) = &managed_runtime {
                    if let Err(error) = futures::executor::block_on(
                        state
                            .proxy_service
                            .restore_managed_takeover_runtime(snapshot),
                    ) {
                        rollback_errors.push(format!("restore subscription runtime: {error}"));
                    }
                }

                match state.db.get_provider_by_id(&provider.id, app_type.as_str()) {
                    Ok(restored) => {
                        let matches = match (&existing_provider, restored.as_ref()) {
                            (None, None) => Ok(true),
                            (Some(expected), Some(actual)) => {
                                Self::quick_setup_persisted_provider_matches(
                                    &state.db, expected, actual,
                                )
                            }
                            _ => Ok(false),
                        };
                        match matches {
                            Ok(true) => {}
                            Ok(false) => rollback_errors
                                .push("provider rollback verification failed".to_string()),
                            Err(error) => rollback_errors
                                .push(format!("provider rollback verification failed: {error}")),
                        }
                    }
                    Err(error) => rollback_errors
                        .push(format!("provider rollback verification failed: {error}")),
                }
                match state.db.activation_current_provider(app_type.as_str()) {
                    Ok(restored) if restored == db_current => {}
                    Ok(_) => rollback_errors
                        .push("database current rollback verification failed".to_string()),
                    Err(error) => rollback_errors.push(format!(
                        "database current rollback verification failed: {error}"
                    )),
                }
                if !matches!(crate::settings::snapshot_current_provider(&app_type), Ok(restored) if restored == local_current)
                {
                    rollback_errors.push("local current rollback verification failed".to_string());
                }
                match futures::executor::block_on(state.db.get_live_backup(app_type.as_str())) {
                    Ok(restored)
                        if restored.as_ref().map(|backup| {
                            (
                                &backup.app_type,
                                &backup.original_config,
                                &backup.backed_up_at,
                            )
                        }) == backup_before.as_ref().map(|backup| {
                            (
                                &backup.app_type,
                                &backup.original_config,
                                &backup.backed_up_at,
                            )
                        }) => {}
                    Ok(_) => {
                        rollback_errors.push("live backup rollback verification failed".to_string())
                    }
                    Err(error) => rollback_errors
                        .push(format!("live backup rollback verification failed: {error}")),
                }
                for snapshot in &live_snapshots {
                    if managed_subscription
                        && app_type == AppType::Codex
                        && snapshot.path == crate::codex_config::get_codex_auth_path()
                    {
                        continue;
                    }
                    match snapshot.matches_current() {
                        Ok(true) => {}
                        Ok(false) => rollback_errors
                            .push("live file rollback verification failed".to_string()),
                        Err(error) => rollback_errors
                            .push(format!("live file rollback verification failed: {error}")),
                    }
                }
                if let Some(commit) = &mut header_commit {
                    if commit.abort(state, !rollback_errors.is_empty()).is_err() {
                        rollback_errors.push("header_cleanup_pending".to_owned());
                    }
                }
                return if rollback_errors.is_empty() {
                    Err(QuickSetupApplyError::at(
                        stage,
                        primary,
                        Outcome::RollbackVerified,
                    ))
                } else {
                    Err(QuickSetupApplyError::at(
                        Stage::Rollback,
                        primary,
                        Outcome::RollbackFailed,
                    ))
                };
            }
        };

        if header_commit.is_some() {
            // Never retain an approved draft or its decrypted values in runtime state.
            if let Some(meta) = provider.meta.as_mut() {
                meta.native_header_projection = None;
                meta.native_header_plan = None;
            }
        }
        // Runtime projection is non-fallible and follows all rollback-capable work.
        futures::executor::block_on(
            state
                .proxy_service
                .set_active_target_for_provider_inner(&app_type, &provider),
        );
        if app_type == AppType::Codex {
            ProviderCredentials::settle(&state.db);
        }
        Ok(ProviderMutationResult {
            snapshot_id: None,
            value,
            live_config_changed: live_before
                .zip(live_after)
                .is_some_and(|(before, after)| before != after),
            app: app_type.as_str().to_string(),
            warning_codes: Self::quick_setup_warning_codes(state, &app_type, &provider),
        })
    }

    fn add_with_initial_activation(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
        add_to_live: bool,
        activate_if_no_current_provider: bool,
    ) -> Result<bool, AppError> {
        let mut provider = provider;
        // Normalize Claude model keys
        Self::normalize_provider_if_claude(&app_type, &mut provider);
        Self::validate_provider_settings(&app_type, &provider)?;
        if matches!(app_type, AppType::Codex) {
            crate::codex_config::prepare_codex_provider_features_for_save(&mut provider, true)?;
        }
        normalize_provider_common_config_for_storage(state.db.as_ref(), &app_type, &mut provider)?;
        Self::normalize_usage_script_credential_overrides(&app_type, &mut provider);
        if app_type.is_additive_mode() {
            Self::set_provider_live_config_managed(&mut provider, add_to_live);
        }
        if matches!(app_type, AppType::Claude | AppType::Codex | AppType::Gemini)
            && !provider.uses_subscription_proxy()
        {
            keep_common_config_for_old_versions(&mut provider);
        }

        if app_type == AppType::Codex {
            if activate_if_no_current_provider && state.db.get_current_provider("codex")?.is_none()
            {
                return Self::apply_provider_activation_transaction_locked(
                    state, app_type, provider,
                )
                .map(|_| true)
                .map_err(|_| AppError::Message("provider_save_failed".into()));
            }
            state.db.save_provider("codex", &provider)?;
            ProviderCredentials::settle(&state.db);
            return Ok(true);
        }

        // Save to database
        state.db.save_provider(app_type.as_str(), &provider)?;

        // Additive mode apps (OpenCode, OpenClaw): optionally write to live config.
        if app_type.is_additive_mode() {
            // OMO / OMO Slim providers use exclusive mode and write to dedicated config file.
            if matches!(app_type, AppType::OpenCode)
                && matches!(provider.category.as_deref(), Some("omo") | Some("omo-slim"))
            {
                // Do not auto-enable newly added OMO / OMO Slim providers.
                // Users must explicitly switch/apply an OMO provider to activate it.
                return Ok(true);
            }
            if !add_to_live {
                return Ok(true);
            }
            write_live_with_common_config(state.db.as_ref(), &app_type, &provider)?;
            return Ok(true);
        }

        // For other apps: Check if sync is needed (if this is current provider, or no current provider)
        let current = state.db.get_current_provider(app_type.as_str())?;
        if activate_if_no_current_provider && current.is_none() {
            // No current provider, set as current and sync
            state
                .db
                .set_current_provider(app_type.as_str(), &provider.id)?;
            write_live_with_common_config(state.db.as_ref(), &app_type, &provider)?;
        }

        Ok(true)
    }

    /// 供应商编辑器底部配置的显示内容（Claude Code、Codex、Gemini CLI、Grok Build）：切到
    /// 这个供应商之后配置文件会是什么样，以及行里不随切换生效的字段。`category` 用来认出
    /// 官方卡。
    pub fn editor_view(
        state: &AppState,
        app_type: AppType,
        settings_config: &Value,
        category: Option<&str>,
    ) -> Result<EditorView, AppError> {
        match app_type {
            AppType::Claude => claude_editor::view(state, settings_config),
            AppType::Codex => codex_editor::view(state, settings_config, category),
            AppType::Gemini => gemini_editor::view(state, settings_config, category),
            AppType::GrokBuild => grok_editor::view(state, settings_config, category),
            other => Err(AppError::InvalidInput(format!(
                "{} 的编辑器还不支持按关键字段显示",
                other.as_str()
            ))),
        }
    }

    /// 编辑已有供应商时给 [`Self::editor_view`] 的 `category`：按库里那一行，用切换时同一个
    /// 判断认官方卡。Gemini 还按合作方标记和名字认出旧版没有 `category` 的 Google 卡，Codex
    /// 还认固定 id 和托管账号；只看 `category` 的话，这些卡预览里的登录方式和切换写的不同。
    /// 没有 `provider_id`（新增）或行不存在时原样用 `category`。
    pub fn editor_category(
        state: &AppState,
        app_type: &AppType,
        provider_id: Option<&str>,
        category: Option<String>,
    ) -> Result<Option<String>, AppError> {
        let Some(id) = provider_id else {
            return Ok(category);
        };
        let Some(row) = state.db.get_provider_by_id(id, app_type.as_str())? else {
            return Ok(category);
        };
        let official = match app_type {
            AppType::Codex => codex_direct::is_official(&row),
            AppType::Gemini => gemini_direct::is_official(&row),
            _ => false,
        };
        Ok(if official {
            Some("official".to_string())
        } else {
            category
        })
    }

    /// 从编辑器新增供应商。Claude Code、Codex、Gemini CLI、Grok Build 按关键字段拆开保存
    /// （见各自的 `*_editor`），其余应用和 `add` 一样。
    pub fn add_from_editor(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
        add_to_live: bool,
        editor: Option<EditorSave>,
    ) -> Result<bool, AppError> {
        match (app_type, editor) {
            (AppType::Claude, Some(editor)) => {
                Self::add_claude_from_editor(state, provider, editor)
            }
            (AppType::Codex, Some(editor)) => {
                Self::save_codex_from_editor(state, provider, editor, EditorSaveKind::Add)
            }
            (app_type @ (AppType::Gemini | AppType::GrokBuild), Some(editor)) => {
                Self::save_gemini_or_grok_from_editor(
                    state,
                    app_type,
                    provider,
                    editor,
                    EditorSaveKind::Add,
                )
            }
            (app_type, _) => Self::add(state, app_type, provider, add_to_live),
        }
    }

    /// 从编辑器保存供应商。Claude Code、Codex、Gemini CLI、Grok Build 按关键字段拆开保存
    /// （见各自的 `*_editor`），其余应用和 `update` 一样。
    pub fn update_from_editor(
        state: &AppState,
        app_type: AppType,
        original_id: Option<&str>,
        provider: Provider,
        editor: Option<EditorSave>,
    ) -> Result<bool, AppError> {
        match (app_type, editor) {
            (AppType::Claude, Some(editor))
                if original_id.is_none_or(|original| original == provider.id) =>
            {
                Self::update_claude_from_editor(state, provider, editor)
            }
            (AppType::Codex, Some(editor))
                if original_id.is_none_or(|original| original == provider.id) =>
            {
                Self::save_codex_from_editor(state, provider, editor, EditorSaveKind::Update)
            }
            (app_type @ (AppType::Gemini | AppType::GrokBuild), Some(editor))
                if original_id.is_none_or(|original| original == provider.id) =>
            {
                Self::save_gemini_or_grok_from_editor(
                    state,
                    app_type,
                    provider,
                    editor,
                    EditorSaveKind::Update,
                )
            }
            (app_type, _) => Self::update(state, app_type, original_id, provider),
        }
    }

    /// 从编辑器新增或保存 Codex 供应商：关键字段、独有字段存回行，其余改动作为全局设置
    /// 写进 live（三方比较）。直连模式下编辑当前供应商、或新增第一个供应商时，关键字段在
    /// 同一次写入里换进 live；代理模式下编辑路由那家，全局设置写完后按新行重写代理契约。
    fn save_codex_from_editor(
        state: &AppState,
        provider: Provider,
        editor: EditorSave,
        kind: EditorSaveKind,
    ) -> Result<bool, AppError> {
        let app_type = AppType::Codex;
        let _switch_guard = crate::mode::controller::lock_settled_blocking(state, &app_type)?;
        let existing = state
            .db
            .get_provider_by_id(&provider.id, app_type.as_str())?;
        let mut provider = provider;
        let plan = codex_editor::plan_save(
            existing.as_ref().map(|row| &row.settings_config),
            &provider.settings_config,
            &editor.base,
            &match (existing.as_ref(), editor.draft.as_ref()) {
                (Some(row), _) => codex_editor::Origin::row(&row.settings_config)?,
                (None, Some(draft)) => codex_editor::Origin::row(draft)?,
                (None, None) => codex_editor::Origin::Live(codex_editor::live_exclusive(state)?),
            },
            codex_direct::is_official(&provider),
            provider.uses_proxy_injected_oauth(),
            editor.on_conflict,
        )?;
        provider.settings_config = plan.row_settings.clone();
        provider = ProviderCredentials::merge_edit(&state.db, app_type.as_str(), &provider)?;
        Self::validate_provider_settings(&app_type, &provider)?;
        Self::normalize_usage_script_credential_overrides(&app_type, &mut provider);
        if kind == EditorSaveKind::Add {
            keep_common_config_for_old_versions(&mut provider);
        }

        let mode = crate::mode::current::mode_state(&app_type);
        let key_fields = kind.writes_key_fields(state, &app_type, &mode, &provider.id)?;

        state.db.save_provider(app_type.as_str(), &provider)?;
        let provider = state
            .db
            .get_provider_by_id(&provider.id, app_type.as_str())?
            .ok_or_else(|| AppError::Message("provider_save_failed".into()))?;
        let written = if key_fields {
            codex_editor::write_live(
                state.db.as_ref(),
                &state.codex_oauth_manager,
                &plan.edits,
                codex_editor::KeyFields::Direct {
                    prev: existing.as_ref(),
                    target: &provider,
                    set_pointer: kind == EditorSaveKind::Add,
                },
            )
        } else {
            codex_editor::write_live(
                state.db.as_ref(),
                &state.codex_oauth_manager,
                &plan.edits,
                codex_editor::KeyFields::None,
            )
            .and_then(|()| Self::resync_proxy_for_saved_row(state, &app_type, &provider))
        };
        Self::keep_row_if_written(state, &app_type, &provider.id, existing.as_ref(), written)
    }

    /// 从编辑器新增或保存 Gemini CLI、Grok Build 供应商：关键字段存回行，其余改动作为全局
    /// 设置写进 live（三方比较）。直连模式下编辑当前供应商、或新增第一个供应商时，关键
    /// 字段在同一次写入里换进 live；代理模式下编辑路由那家，全局设置写完后按新行重写代理
    /// 契约。
    fn save_gemini_or_grok_from_editor(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
        editor: EditorSave,
        kind: EditorSaveKind,
    ) -> Result<bool, AppError> {
        let _switch_guard = crate::mode::controller::lock_settled_blocking(state, &app_type)?;
        let existing = state
            .db
            .get_provider_by_id(&provider.id, app_type.as_str())?;
        let stored = existing.as_ref().map(|row| &row.settings_config);
        let mut provider = provider;
        enum Edits {
            Gemini(gemini_editor::GeminiEdits),
            Grok(editor_toml::TomlEdits),
        }
        let edits = if matches!(app_type, AppType::Gemini) {
            let plan = gemini_editor::plan_save(
                stored,
                &provider.settings_config,
                &editor.base,
                editor.on_conflict,
            )?;
            provider.settings_config = plan.row_settings;
            Edits::Gemini(plan.edits)
        } else {
            let plan = grok_editor::plan_save(
                stored,
                &provider.settings_config,
                &editor.base,
                grok_direct::is_official(&provider),
                editor.on_conflict,
            )?;
            provider.settings_config = plan.row_settings;
            Edits::Grok(plan.edits)
        };
        Self::validate_provider_settings(&app_type, &provider)?;
        Self::normalize_usage_script_credential_overrides(&app_type, &mut provider);
        if kind == EditorSaveKind::Add && matches!(app_type, AppType::Gemini) {
            keep_common_config_for_old_versions(&mut provider);
        }

        let mode = crate::mode::current::mode_state(&app_type);
        let key_fields = kind.writes_key_fields(state, &app_type, &mode, &provider.id)?;
        let set_pointer = kind == EditorSaveKind::Add;

        state.db.save_provider(app_type.as_str(), &provider)?;
        let written = match &edits {
            Edits::Gemini(edits) => gemini_editor::write_live(
                state.db.as_ref(),
                edits,
                key_fields.then_some(&provider),
                set_pointer,
            ),
            Edits::Grok(edits) => grok_editor::write_live(
                state.db.as_ref(),
                edits,
                key_fields.then_some((existing.as_ref(), &provider)),
                set_pointer,
            ),
        }
        .and_then(|()| Self::resync_proxy_for_saved_row(state, &app_type, &provider));
        Self::keep_row_if_written(state, &app_type, &provider.id, existing.as_ref(), written)
    }

    /// 编辑器保存先存行、再写 live（`written`）。写 live 失败时：文件已经发布、只是落定
    /// 状态失败的，pending 会在下次操作或启动时补完，行要留着；还没发布就失败（没有
    /// pending），撤回刚存的行。
    fn keep_row_if_written(
        state: &AppState,
        app_type: &AppType,
        provider_id: &str,
        existing: Option<&Provider>,
        written: Result<(), AppError>,
    ) -> Result<bool, AppError> {
        let Err(error) = written else {
            return Ok(true);
        };
        if crate::mode::operation::has_pending(app_type.as_str()) {
            return Err(error);
        }
        let rollback = match existing {
            Some(existing) => state.db.save_provider_record(app_type.as_str(), existing),
            None => state.db.delete_provider(app_type.as_str(), provider_id),
        };
        if let Err(rollback) = rollback {
            log::warn!(
                "恢复 {} 供应商 '{provider_id}' 失败: {rollback}",
                app_type.as_str()
            );
        }
        Err(error)
    }

    /// 代理模式下存好了这一行：它是代理路由或在 Stack 名单里时按新行重写代理契约，契约没变
    /// 就不碰客户端文件（见 [`crate::mode::controller::resync_saved_row_locked`]）。调用方
    /// 持有这个应用的切换锁。
    fn resync_proxy_for_saved_row(
        state: &AppState,
        app_type: &AppType,
        provider: &Provider,
    ) -> Result<(), AppError> {
        futures::executor::block_on(crate::mode::controller::resync_saved_row_locked(
            state, app_type, provider,
        ))
        .map_err(AppError::Message)
    }

    fn add_claude_from_editor(
        state: &AppState,
        provider: Provider,
        editor: EditorSave,
    ) -> Result<bool, AppError> {
        let app_type = AppType::Claude;
        let _switch_guard = crate::mode::controller::lock_settled_blocking(state, &app_type)?;
        let mut provider = provider;
        Self::normalize_provider_if_claude(&app_type, &mut provider);
        let plan = claude_editor::plan_save(None, &provider.settings_config, &editor.base)?;
        provider.settings_config = plan.row_settings.clone();
        Self::validate_provider_settings(&app_type, &provider)?;
        Self::normalize_usage_script_credential_overrides(&app_type, &mut provider);
        keep_common_config_for_old_versions(&mut provider);

        let existing = state
            .db
            .get_provider_by_id(&provider.id, app_type.as_str())?;
        let first = crate::mode::current::provider_for(
            &state.db,
            &app_type,
            crate::mode::current::Purpose::Direct,
        )?
        .is_none();
        state.db.save_provider(app_type.as_str(), &provider)?;

        let key_fields = first.then_some(claude_editor::KeyFieldWrite {
            prev: None,
            target: &provider,
            set_pointer: true,
        });
        let written =
            claude_editor::write_live(state.db.as_ref(), &plan, editor.on_conflict, key_fields);
        Self::keep_row_if_written(state, &app_type, &provider.id, existing.as_ref(), written)
    }

    /// 和其他编辑器一样先存行、再写 live：写 live 失败且没有 pending 时撤回行；已经发布的
    /// 由 pending 补完，行和 live 不会对不上。
    fn update_claude_from_editor(
        state: &AppState,
        provider: Provider,
        editor: EditorSave,
    ) -> Result<bool, AppError> {
        let app_type = AppType::Claude;
        let _switch_guard = crate::mode::controller::lock_settled_blocking(state, &app_type)?;
        let existing = state
            .db
            .get_provider_by_id(&provider.id, app_type.as_str())?;
        let mut provider = provider;
        Self::normalize_provider_if_claude(&app_type, &mut provider);
        let plan = claude_editor::plan_save(
            existing.as_ref().map(|row| &row.settings_config),
            &provider.settings_config,
            &editor.base,
        )?;
        provider.settings_config = plan.row_settings.clone();
        Self::validate_provider_settings(&app_type, &provider)?;
        Self::normalize_usage_script_credential_overrides(&app_type, &mut provider);

        let mode = crate::mode::current::mode_state(&app_type);
        // 代理模式下 live 的关键字段是代理契约，这里只写全局改动；编辑的是代理路由那家
        // 或 Stack 名单里的一家时，写完按新行重写契约（契约没变就不动）。直连指针那家在
        // 退出代理时写回。
        let key_fields = EditorSaveKind::Update
            .writes_key_fields(state, &app_type, &mode, &provider.id)?
            .then_some(claude_editor::KeyFieldWrite {
                prev: existing.as_ref(),
                target: &provider,
                set_pointer: false,
            });

        state.db.save_provider(app_type.as_str(), &provider)?;
        let written =
            claude_editor::write_live(state.db.as_ref(), &plan, editor.on_conflict, key_fields)
                .and_then(|()| Self::resync_proxy_for_saved_row(state, &app_type, &provider));
        Self::keep_row_if_written(state, &app_type, &provider.id, existing.as_ref(), written)
    }

    /// Update a provider
    pub fn update(
        state: &AppState,
        app_type: AppType,
        original_id: Option<&str>,
        provider: Provider,
    ) -> Result<bool, AppError> {
        let _guard = if matches!(app_type, AppType::Claude | AppType::Codex) {
            Some(futures::executor::block_on(
                state.proxy_service.lock_switch_for_app(app_type.as_str()),
            ))
        } else {
            None
        };
        Self::update_with_lock_held(state, app_type, original_id, provider)
    }

    fn update_with_lock_held(
        state: &AppState,
        app_type: AppType,
        original_id: Option<&str>,
        provider: Provider,
    ) -> Result<bool, AppError> {
        let mut provider = provider;
        let original_id = original_id.unwrap_or(provider.id.as_str()).to_string();
        let provider_id_changed = original_id != provider.id;
        let existing_provider = state
            .db
            .get_provider_by_id(&original_id, app_type.as_str())?;
        provider = ProviderCredentials::merge_edit(&state.db, app_type.as_str(), &provider)?;
        // Normalize Claude model keys
        Self::normalize_provider_if_claude(&app_type, &mut provider);
        Self::validate_provider_settings(&app_type, &provider)?;
        if matches!(app_type, AppType::Codex) {
            crate::codex_config::prepare_codex_provider_features_for_save(&mut provider, false)?;
        }
        normalize_provider_common_config_for_storage(state.db.as_ref(), &app_type, &mut provider)?;
        Self::normalize_usage_script_credential_overrides(&app_type, &mut provider);

        if provider_id_changed {
            if !app_type.is_additive_mode() {
                return Err(AppError::Message(
                    "Only additive-mode providers support changing provider key".to_string(),
                ));
            }

            let Some(existing_provider) = existing_provider else {
                return Err(AppError::Message(format!(
                    "Original provider '{}' does not exist in app '{}'",
                    original_id,
                    app_type.as_str()
                )));
            };

            // OMO / OMO Slim providers are activated via a dedicated current-state mechanism
            // (set_omo_provider_current) that is NOT captured by provider_exists_in_live_config,
            // which only checks opencode.json. A rename would orphan that current-state marker
            // and silently break subsequent OMO file syncs. Block it unconditionally.
            if matches!(app_type, AppType::OpenCode)
                && matches!(
                    existing_provider.category.as_deref(),
                    Some("omo") | Some("omo-slim")
                )
            {
                return Err(AppError::Message(
                    "Provider key cannot be changed for OMO/OMO Slim providers".to_string(),
                ));
            }

            let original_in_live = Self::check_live_config_exists(
                &app_type,
                &original_id,
                Self::provider_live_config_managed(&existing_provider),
            )?;
            if original_in_live {
                return Err(AppError::Message(
                    "Provider key cannot be changed after the provider has been added to the app config"
                        .to_string(),
                ));
            }

            let next_id_in_live = Self::check_live_config_exists(
                &app_type,
                &provider.id,
                Self::provider_live_config_managed(&existing_provider),
            )?;
            if state
                .db
                .get_provider_by_id(&provider.id, app_type.as_str())?
                .is_some()
                || next_id_in_live
            {
                return Err(AppError::Message(format!(
                    "Provider '{}' already exists in app '{}'",
                    provider.id,
                    app_type.as_str()
                )));
            }

            Self::set_provider_live_config_managed(&mut provider, false);
            let was_current = crate::mode::current::local_direct_pointer(&app_type).as_deref()
                == Some(original_id.as_str());
            state.db.save_provider(app_type.as_str(), &provider)?;
            state.db.delete_provider(app_type.as_str(), &original_id)?;

            if was_current {
                crate::settings::set_current_provider(&app_type, Some(provider.id.as_str()))?;
            }

            return Ok(true);
        }

        // Additive mode apps (OpenCode, OpenClaw): only sync to live when the provider
        // already exists in live config. Editing a DB-only provider must not auto-add it.
        if app_type.is_additive_mode() {
            let omo_variant = if matches!(app_type, AppType::OpenCode) {
                match provider.category.as_deref() {
                    Some("omo") => Some(&crate::services::omo::STANDARD),
                    Some("omo-slim") => Some(&crate::services::omo::SLIM),
                    _ => None,
                }
            } else {
                None
            };
            if let Some(variant) = omo_variant {
                let is_current = state.db.is_omo_provider_current(
                    app_type.as_str(),
                    &provider.id,
                    variant.category,
                )?;
                if is_current {
                    crate::services::OmoService::write_provider_config_to_file(&provider, variant)?;
                }
                if let Err(err) = state.db.save_provider(app_type.as_str(), &provider) {
                    if is_current {
                        if let Err(rollback_err) =
                            crate::services::OmoService::write_config_to_file(state, variant)
                        {
                            log::warn!(
                                "Failed to roll back {} config after DB save error: {}",
                                variant.label,
                                rollback_err
                            );
                        }
                    }
                    return Err(err);
                }
                return Ok(true);
            }
            let live_config_managed = Self::check_live_config_exists(
                &app_type,
                &provider.id,
                Self::provider_live_config_managed(&provider).or_else(|| {
                    existing_provider
                        .as_ref()
                        .and_then(Self::provider_live_config_managed)
                }),
            )?;
            Self::set_provider_live_config_managed(&mut provider, live_config_managed);

            // Save to database after live-config presence is resolved so parse errors
            // do not report failure after already mutating DB state.
            state.db.save_provider(app_type.as_str(), &provider)?;

            if !live_config_managed {
                return Ok(true);
            }
            write_live_with_common_config(state.db.as_ref(), &app_type, &provider)?;
            return Ok(true);
        }

        if matches!(app_type, AppType::Claude | AppType::Codex)
            && crate::mode::current::is_proxy(&app_type)
        {
            state.db.save_provider(app_type.as_str(), &provider)?;
            let saved = state
                .db
                .get_provider_by_id(&provider.id, app_type.as_str())?
                .ok_or_else(|| AppError::Message("provider_save_failed".into()))?;
            let written = Self::resync_proxy_for_saved_row(state, &app_type, &saved);
            return Self::keep_row_if_written(
                state,
                &app_type,
                &provider.id,
                existing_provider.as_ref(),
                written,
            );
        }

        if app_type == AppType::Codex {
            let current = crate::settings::get_effective_current_provider(&state.db, &app_type)?;
            if current.as_deref() == Some(provider.id.as_str()) {
                return Self::apply_provider_activation_transaction_locked(
                    state, app_type, provider,
                )
                .map(|_| true)
                .map_err(|_| AppError::Message("provider_save_failed".into()));
            }
            state.db.save_provider("codex", &provider)?;
            ProviderCredentials::settle(&state.db);
            return Ok(true);
        }

        // Save to database
        state.db.save_provider(app_type.as_str(), &provider)?;

        // For other apps: Check if this is current provider (use effective current, not just DB)
        let effective_current =
            crate::settings::get_effective_current_provider(&state.db, &app_type)?;
        let is_current = effective_current.as_deref() == Some(provider.id.as_str());

        if is_current {
            let outcome =
                live::sync_live_for_provider_respecting_takeover(state, &app_type, &provider)?;
            if outcome == live::LiveSyncOutcome::WroteLive {
                if let Err(err) = McpService::sync_enabled_for_app_inner(state, &app_type) {
                    log::warn!("保存供应商后重投影 {app_type:?} MCP 失败: {err}");
                }
            }
        }

        Ok(true)
    }

    fn delete_current_codex_with_live_actions(
        state: &AppState,
        id: &str,
        local_current: Option<String>,
        db_current: Option<String>,
        clear_live: impl FnOnce() -> Result<(), AppError>,
        restore_live: impl Fn() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        // The live clear intentionally happens first. If it cannot be written,
        // neither current-provider source nor the database row is touched.
        clear_live()?;

        if let Err(error) = crate::settings::set_current_provider(&AppType::Codex, None) {
            let rollback_errors =
                rollback_current_codex_delete(state, &local_current, &db_current, restore_live);
            return Err(current_codex_delete_error(error, rollback_errors));
        }

        if let Err(error) = state.db.clear_current_provider(AppType::Codex.as_str()) {
            let rollback_errors =
                rollback_current_codex_delete(state, &local_current, &db_current, restore_live);
            return Err(current_codex_delete_error(error, rollback_errors));
        }

        if let Err(error) = state.db.delete_provider(AppType::Codex.as_str(), id) {
            let rollback_errors =
                rollback_current_codex_delete(state, &local_current, &db_current, restore_live);
            return Err(current_codex_delete_error(error, rollback_errors));
        }

        Ok(())
    }

    fn delete_current_codex_provider(
        state: &AppState,
        id: &str,
        local_current: Option<String>,
        db_current: Option<String>,
    ) -> Result<(), AppError> {
        if state
            .db
            .get_provider_by_id(id, AppType::Codex.as_str())?
            .is_none()
        {
            return Err(AppError::Message(format!("供应商 {id} 不存在")));
        }

        // A proxy takeover owns both the live projection and its backup. Do
        // not overwrite either from a provider deletion; the user must first
        // return the app to normal live-config ownership.
        let has_live_backup =
            futures::executor::block_on(state.db.get_live_backup(AppType::Codex.as_str()))?
                .is_some();
        let live_taken_over = state
            .proxy_service
            .detect_takeover_in_live_config_for_app(&AppType::Codex);
        if has_live_backup || live_taken_over {
            return Err(AppError::localized(
                "provider.delete.live_taken_over",
                "Live 配置当前处于代理接管状态，不能删除当前 Codex 供应商。请先关闭代理接管或恢复 Live 配置后重试。",
                "The live config is currently taken over by the proxy and the current Codex provider cannot be deleted. Disable proxy takeover or restore the live config before retrying.",
            ));
        }

        let snapshot = snapshot_codex_live_config()?;
        Self::delete_current_codex_with_live_actions(
            state,
            id,
            local_current,
            db_current,
            || clear_codex_live_config(&snapshot),
            || restore_codex_live_config(&snapshot),
        )
    }

    /// Delete a provider.
    ///
    /// Non-Codex apps keep the existing current-provider prohibition. A
    /// current Codex provider instead clears its live projection and both
    /// current-provider sources before the row is removed, with compensation
    /// for every failure after the live write.
    pub fn delete(state: &AppState, app_type: AppType, id: &str) -> Result<(), AppError> {
        let _mutation_guard = if matches!(app_type, AppType::Claude | AppType::Codex) {
            crate::mode::controller::lock_settled_blocking(state, &app_type)?
        } else {
            None
        };
        // Additive mode apps - no current provider concept
        if app_type.is_additive_mode() {
            // Single DB read shared across all additive-mode sub-paths below.
            let existing = state.db.get_provider_by_id(id, app_type.as_str())?;

            if matches!(app_type, AppType::OpenCode) {
                let provider_category = existing.as_ref().and_then(|p| p.category.clone());
                let omo_variant = match provider_category.as_deref() {
                    Some("omo") => Some(&crate::services::omo::STANDARD),
                    Some("omo-slim") => Some(&crate::services::omo::SLIM),
                    _ => None,
                };
                if let Some(variant) = omo_variant {
                    let was_current = state.db.is_omo_provider_current(
                        app_type.as_str(),
                        id,
                        variant.category,
                    )?;
                    state.db.delete_provider(app_type.as_str(), id)?;
                    if was_current {
                        crate::services::OmoService::delete_config_file(variant)?;
                    }
                    return Ok(());
                }
            }

            // Non-OMO path for both OpenCode and OpenClaw:
            // remove from live first (atomicity), then DB.
            //
            // Use check_live_config_exists rather than trusting the flag alone: the flag
            // can be stale (Some(false) for a provider that was written to live before the
            // live_config_managed flip was introduced). check_live_config_exists reads the
            // actual file when the flag is Some(false), so it handles historical data correctly.
            let live_managed = existing
                .as_ref()
                .and_then(Self::provider_live_config_managed);
            if Self::check_live_config_exists(&app_type, id, live_managed)? {
                match app_type {
                    AppType::OpenCode => remove_opencode_provider_from_live(id)?,
                    AppType::OpenClaw => remove_openclaw_provider_from_live(id)?,
                    AppType::Hermes => remove_hermes_provider_from_live(id)?,
                    _ => {}
                }
            }
            state.db.delete_provider(app_type.as_str(), id)?;
            return Ok(());
        }

        if matches!(app_type, AppType::Codex) {
            let local_current = crate::settings::get_current_provider(&app_type);
            let db_current = state.db.get_current_provider(app_type.as_str())?;
            if local_current.as_deref() == Some(id) || db_current.as_deref() == Some(id) {
                Self::delete_current_codex_provider(state, id, local_current, db_current)?;
                ProviderCredentials::settle(&state.db);
                return Ok(());
            }

            // 复用外层切换锁，先移出 Stack 并重写模型目录，成功后再删行。
            if crate::mode::stack::is_member(&app_type, id)? {
                futures::executor::block_on(crate::mode::controller::set_stack_member_locked(
                    state, &app_type, id, false,
                ))
                .map_err(AppError::Message)?;
            }

            state.db.delete_provider(app_type.as_str(), id)?;
            ProviderCredentials::settle(&state.db);
            return Ok(());
        }

        // For all remaining non-additive apps: check both local settings and database.
        let local_current = crate::settings::get_current_provider(&app_type);
        let db_current = state.db.get_current_provider(app_type.as_str())?;

        if local_current.as_deref() == Some(id) || db_current.as_deref() == Some(id) {
            return Err(AppError::Message(
                "无法删除当前正在使用的供应商".to_string(),
            ));
        }

        // Stack 名单里的先移出（和客户端文件同一个操作提交，key 留在登记簿里），成功了再删行。
        // 删行失败时它已经不在名单里，重新加入即可。
        if crate::mode::stack::is_member(&app_type, id)? {
            futures::executor::block_on(crate::mode::controller::set_stack_member_locked(
                state, &app_type, id, false,
            ))
            .map_err(AppError::Message)?;
        }

        state.db.delete_provider(app_type.as_str(), id)
    }

    /// Remove provider from live config only (for additive mode apps like OpenCode, OpenClaw)
    ///
    /// Does NOT delete from database - provider remains in the list.
    /// This is used when user wants to "remove" a provider from active config
    /// but keep it available for future use.
    pub fn remove_from_live_config(
        state: &AppState,
        app_type: AppType,
        id: &str,
    ) -> Result<(), AppError> {
        match app_type {
            AppType::OpenCode => {
                let provider_category = state
                    .db
                    .get_provider_by_id(id, app_type.as_str())?
                    .and_then(|p| p.category);

                let omo_variant = match provider_category.as_deref() {
                    Some("omo") => Some(&crate::services::omo::STANDARD),
                    Some("omo-slim") => Some(&crate::services::omo::SLIM),
                    _ => None,
                };
                if let Some(variant) = omo_variant {
                    state
                        .db
                        .clear_omo_provider_current(app_type.as_str(), id, variant.category)?;
                    let still_has_current = state
                        .db
                        .get_current_omo_provider("opencode", variant.category)?
                        .is_some();
                    if still_has_current {
                        crate::services::OmoService::write_config_to_file(state, variant)?;
                    } else {
                        crate::services::OmoService::delete_config_file(variant)?;
                    }
                } else {
                    remove_opencode_provider_from_live(id)?;
                }
            }
            AppType::OpenClaw => {
                remove_openclaw_provider_from_live(id)?;
            }
            AppType::Hermes => {
                remove_hermes_provider_from_live(id)?;
            }
            _ => {
                return Err(AppError::Message(format!(
                    "App {} does not support remove from live config",
                    app_type.as_str()
                )));
            }
        }

        if let Some(mut provider) = state.db.get_provider_by_id(id, app_type.as_str())? {
            Self::set_provider_live_config_managed(&mut provider, false);
            state.db.save_provider(app_type.as_str(), &provider)?;
        }

        Ok(())
    }

    /// 切换供应商。
    ///
    /// - 代理模式：只换代理路由，直连指针不变；契约没变时客户端文件不读也不写。
    /// - 直连模式：切换式应用只替换客户端文件里的关键字段（不回填），文件和指针在同一个
    ///   操作里提交；累加式应用按各自的规则写入。
    pub fn switch(state: &AppState, app_type: AppType, id: &str) -> Result<SwitchResult, AppError> {
        // Recover before reading the row, owner and pointers for this switch.
        let _switch_guard = crate::mode::controller::lock_settled_blocking(state, &app_type)?;
        Self::switch_with_lock_held(state, app_type, id)
    }

    fn backfill_current_provider_from_live(
        state: &AppState,
        app_type: &AppType,
        providers: &IndexMap<String, Provider>,
        current_id: &str,
        result: &mut SwitchResult,
    ) -> bool {
        let Ok(live_config) = read_live_settings(app_type.clone()) else {
            return false;
        };
        let Some(mut current_provider) = providers.get(current_id).cloned() else {
            return false;
        };
        // 切走前先把 live 里的可共享改动（含用户直接在应用内
        // 装插件/加 hook/改偏好）同步进通用配置片段，再做剥离回填。
        // 详见 sync_common_config_snippet_from_live 的文档。
        Self::sync_common_config_snippet_from_live(
            state,
            app_type,
            &current_provider,
            &live_config,
            result,
        );

        current_provider.settings_config = strip_common_config_from_live_settings(
            state.db.as_ref(),
            app_type,
            &current_provider,
            live_config,
        );
        if let Err(e) = state.db.save_provider(app_type.as_str(), &current_provider) {
            log::warn!("Backfill failed: {e}");
            result
                .warnings
                .push(format!("backfill_failed:{current_id}"));
            false
        } else {
            true
        }
    }

    /// Provider switch implementation for callers that already hold the
    /// per-app mutation guard. This is crate-visible only so Change Plan can
    /// keep admission, the single writer call and readback under one guard.
    pub(crate) fn switch_with_lock_held(
        state: &AppState,
        app_type: AppType,
        id: &str,
    ) -> Result<SwitchResult, AppError> {
        let _file_scope = crate::config::file_mutation_scope();
        Self::switch_with_lock_held_inner(state, app_type, id, true)
    }

    fn switch_with_lock_held_inner(
        state: &AppState,
        app_type: AppType,
        id: &str,
        perform_backfill: bool,
    ) -> Result<SwitchResult, AppError> {
        // Check if provider exists
        let providers = state.db.get_all_providers(app_type.as_str())?;
        let _provider = providers
            .get(id)
            .ok_or_else(|| AppError::Message(format!("供应商 {id} 不存在")))?;

        if !crate::services::experimental_subscriptions::allowed(
            &state.db,
            app_type.as_str(),
            _provider,
        ) {
            return Err(AppError::Message(
                crate::services::experimental_subscriptions::BLOCKED.into(),
            ));
        }

        // Resolve before backfill/current-provider mutations, including the
        // reserved quick-setup provider whose source validation differs.
        ProviderCredentials::resolve(&state.db, app_type.as_str(), _provider)?;

        if matches!(app_type, AppType::Codex)
            && !is_quick_setup_provider_id(&app_type, id)
            && !_provider.uses_subscription_proxy()
        {
            validate_switch_source(state, _provider)?;
        }

        if (_provider.uses_subscription_proxy() || is_quick_setup_provider_id(&app_type, id))
            && matches!(
                app_type,
                AppType::Claude | AppType::Codex | AppType::GrokBuild
            )
        {
            return Self::apply_quick_setup_locked(state, app_type, _provider.clone())
                .map(|result| result.value)
                .map_err(|error| AppError::Message(error.to_string()));
        }

        // OMO providers are switched through their own exclusive path.
        if matches!(app_type, AppType::OpenCode) && _provider.category.as_deref() == Some("omo") {
            return Self::switch_normal(state, app_type, id, &providers, perform_backfill);
        }

        // OMO Slim providers are switched through their own exclusive path.
        if matches!(app_type, AppType::OpenCode)
            && _provider.category.as_deref() == Some("omo-slim")
        {
            return Self::switch_normal(state, app_type, id, &providers, perform_backfill);
        }

        if matches!(app_type, AppType::ClaudeDesktop) {
            return Self::switch_normal(state, app_type, id, &providers, perform_backfill);
        }

        if crate::mode::current::is_proxy(&app_type) {
            futures::executor::block_on(crate::mode::controller::switch_route_locked(
                state, &app_type, _provider,
            ))
            .map_err(AppError::Message)?;
            return Ok(SwitchResult::default());
        }

        // A durable legacy backup establishes takeover ownership, including
        // the activation window before enabled=true. A stray placeholder alone
        // must not turn a direct source selection into a proxy hot switch.
        let is_app_taken_over =
            futures::executor::block_on(state.db.get_live_backup(app_type.as_str()))
                .ok()
                .flatten()
                .is_some();
        let live_taken_over = state
            .proxy_service
            .detect_takeover_in_live_config_for_app(&app_type);
        let codex_environment =
            if matches!(app_type, AppType::Codex) && (is_app_taken_over || live_taken_over) {
                Some(inspect_codex_switch_environment(state)?)
            } else {
                None
            };

        let should_hot_switch = is_app_taken_over
            && codex_environment
                .as_ref()
                .map(CodexSwitchEnvironment::should_hot_switch)
                .unwrap_or(is_app_taken_over || live_taken_over);

        // Block switching to unsupported official providers when proxy takeover
        // is active. Codex official account cards use native auth passthrough.
        if should_hot_switch
            && _provider.category.as_deref() == Some("official")
            && !official_provider_supports_proxy_takeover(&app_type, _provider)
        {
            return Err(AppError::localized(
                "switch.official_blocked_by_proxy",
                "代理接管模式下不能切换到官方供应商，使用代理访问官方 API 可能导致账号被封禁。请先关闭代理接管，或选择第三方供应商。",
                "Cannot switch to official provider while proxy takeover is active. Using proxy with official APIs may cause account bans.",
            ));
        }

        if should_hot_switch {
            // Proxy takeover mode: hot-switch without restoring upstream Live config.
            // The proxy layer may still refresh proxy-safe Live fields so client labels
            // follow the selected provider while endpoints remain local.
            log::info!(
                "代理接管模式：热切换 {} 的目标供应商为 {}",
                app_type.as_str(),
                id
            );

            futures::executor::block_on(
                state
                    .proxy_service
                    .hot_switch_provider_inner(app_type.as_str(), id),
            )
            .map_err(|e| AppError::Message(format!("热切换失败: {e}")))?;

            // The proxy server will route requests to the new provider via is_current.
            // MCP sync is intentionally skipped while Live config is owned by takeover.
            return Ok(SwitchResult::default());
        }

        // Normal mode: full switch with Live config write
        Self::switch_normal(state, app_type, id, &providers, perform_backfill)
    }

    /// Normal switch flow (non-proxy mode)
    fn switch_normal(
        state: &AppState,
        app_type: AppType,
        id: &str,
        providers: &indexmap::IndexMap<String, Provider>,
        perform_backfill: bool,
    ) -> Result<SwitchResult, AppError> {
        let provider = providers
            .get(id)
            .ok_or_else(|| AppError::Message(format!("供应商 {id} 不存在")))?;

        if app_type.is_additive_mode() {
            log::info!("[SWITCH] {} 写入 {id}（累加式应用）", app_type.as_str());
        } else {
            let previous = crate::mode::current::provider_for(
                &state.db,
                &app_type,
                crate::mode::current::Purpose::Direct,
            )
            .ok()
            .flatten();
            log::info!(
                "[SWITCH] {} 直连：{} → {id}，写客户端配置",
                app_type.as_str(),
                previous.as_deref().unwrap_or("（无）")
            );
        }

        if matches!(app_type, AppType::Claude) {
            return Self::switch_claude_direct(state, provider, providers);
        }
        if matches!(app_type, AppType::Codex) {
            return Self::switch_codex_direct(state, provider, providers);
        }
        if matches!(app_type, AppType::Gemini) {
            gemini_direct::switch_to(state.db.as_ref(), provider)?;
            return Ok(SwitchResult::default());
        }
        if matches!(app_type, AppType::GrokBuild) {
            return Self::switch_grok_direct(state, provider, providers);
        }

        // OMO ↔ OMO Slim are mutually exclusive; activating one removes the other's config file.
        if matches!(app_type, AppType::OpenCode) {
            let omo_pair = match provider.category.as_deref() {
                Some("omo") => Some((&crate::services::omo::STANDARD, &crate::services::omo::SLIM)),
                Some("omo-slim") => {
                    Some((&crate::services::omo::SLIM, &crate::services::omo::STANDARD))
                }
                _ => None,
            };
            if let Some((enable, disable)) = omo_pair {
                state
                    .db
                    .set_omo_provider_current(app_type.as_str(), id, enable.category)?;
                crate::services::OmoService::write_config_to_file(state, enable)?;
                let _ = crate::services::OmoService::delete_config_file(disable);
                return Ok(SwitchResult::default());
            }
        }

        let mut result = SwitchResult::default();

        // Backfill: Backfill current live config to current provider
        // Use effective current provider (validated existence) to ensure backfill targets valid provider
        let current_id = crate::settings::get_effective_current_provider(&state.db, &app_type)?;

        let mut backfill_completed = false;
        if perform_backfill {
            if let Some(current_id) = current_id {
                if current_id != id && !app_type.is_additive_mode() {
                    // Only backfill when switching to a different exclusive-mode provider.
                    backfill_completed = Self::backfill_current_provider_from_live(
                        state,
                        &app_type,
                        providers,
                        &current_id,
                        &mut result,
                    );
                }
            }
        } else if matches!(app_type, AppType::Codex) {
            // Managed Auth already proved recoverability before replacing auth.json.
            // Treat backfill as completed so stale third-party auth cleanup can run
            // when the target is official and the live file is now ChatGPT material.
            backfill_completed = true;
        }

        // Codex 已在前面提前返回，走 switch_codex_direct；校验在 codex_direct::write_direct。

        // Additive mode apps skip setting is_current (no such concept)
        if !app_type.is_additive_mode() {
            // Update local settings (device-level, takes priority)
            crate::settings::set_current_provider(&app_type, Some(id))?;

            // Update database is_current (as default for new devices)
            state.db.set_current_provider(app_type.as_str(), id)?;
        }

        // Capture the entire preimage, including Hermes model defaults and formatting.
        // Snapshot bytes of None mean the file did not exist, not just the entry.
        let live_before = if Self::provider_live_config_managed(provider) != Some(true) {
            let path = match app_type {
                AppType::OpenCode => Some(crate::opencode_config::try_get_opencode_config_path()?),
                AppType::OpenClaw => Some(crate::openclaw_config::get_openclaw_config_path()),
                AppType::Hermes => Some(crate::hermes_config::get_hermes_config_path()),
                _ => None,
            };
            path.map(QuickSetupFileSnapshot::capture).transpose()?
        } else {
            None
        };

        // Writers reject a changed preimage; subsequent Hermes writes advance the expected hash.
        let input_guard = live_before
            .as_ref()
            .map(|snapshot| snapshot.expected_input_scope())
            .transpose()?;
        live::write_live_with_common_config_at_path(
            state.db.as_ref(),
            &app_type,
            provider,
            live_before
                .as_ref()
                .filter(|_| matches!(app_type, AppType::OpenCode))
                .map(|snapshot| snapshot.path.as_path()),
        )?;

        // A material-less official Codex provider gets a config-only live
        // write, which can leave the previous third-party key in
        // ~/.codex/auth.json and strand the user on a 401 with no login
        // screen. Only clean up after a successful backfill — the DB copy
        // made above is what keeps that key recoverable. Failures degrade to
        // a log entry: config.toml and is_current are already committed, so
        // failing the switch here would report a switch that in fact happened.
        if matches!(app_type, AppType::Codex)
            && backfill_completed
            && provider.category.as_deref() == Some("official")
        {
            let db_auth = provider.settings_config.get("auth");
            match crate::codex_config::clear_stale_codex_live_auth_after_official_switch(
                db_auth.unwrap_or(&serde_json::Value::Null),
            ) {
                Ok(true) => log::info!(
                    "Removed stale third-party auth.json after switching to official Codex provider '{}'",
                    provider.id
                ),
                Ok(false) => {}
                Err(e) => log::warn!("Failed to clean stale Codex auth.json: {e}"),
            }
        }

        // Hermes is additive, so "switching" doesn't overwrite a live config file
        // — we instead update the top-level `model:` section to point at this
        // provider's first declared model. Without this, clicking "switch" would
        // only shuffle entries in custom_providers[] while Hermes keeps using
        // whatever `model.provider` was set before.
        if matches!(app_type, AppType::Hermes) {
            if let Err(e) =
                crate::hermes_config::apply_switch_defaults(&provider.id, &provider.settings_config)
            {
                log::warn!(
                    "Failed to update Hermes model defaults after switching to '{}': {e}",
                    provider.id
                );
                result
                    .warnings
                    .push(format!("hermes_model_defaults_failed:{}", provider.id));
            }
        }

        // For additive-mode providers that were DB-only (live_config_managed == Some(false)),
        // flip the flag to true now that the provider has been successfully written to the live
        // file. This ensures sync_all_providers_to_live() will include it on future syncs.
        //
        // On synchronous marker failure, attempt checked compensation, not an atomic transaction.
        drop(input_guard);
        if let Some(snapshot) = live_before {
            let mut updated = provider.clone();
            Self::set_provider_live_config_managed(&mut updated, true);
            if let Err(e) = state.db.save_provider(app_type.as_str(), &updated) {
                // Refuse to overwrite an external edit made after our write.
                let rollback_result = snapshot.restore_owned();

                match rollback_result {
                    Ok(()) => {
                        return Err(AppError::Message(format!(
                            "Failed to persist live_config_managed for '{}' after writing live config; checked compensating restoration completed: {e}",
                            provider.id
                        )));
                    }
                    Err(rollback_err) => {
                        return Err(AppError::Message(format!(
                            "Failed to persist live_config_managed for '{}' after writing live config: {e}; failed to restore live config; live state may remain changed, inspect it before retrying: {rollback_err}",
                            provider.id
                        )));
                    }
                }
            }
        }

        // 切换重写了目标应用的 live，只重投影该应用的 MCP（Grok Build 的
        // [mcp_servers] 与 live 同文件，整体替换后必须补回；其余应用的
        // MCP 文件独立于 live，投影是幂等维护）。不用全量 sync_all_enabled：
        // 无关应用的 live 损坏（如 ~/.claude.json 坏 JSON）不该阻断切换。
        // 走到这里 DB is_current 与 live 都已落盘，切换事实上已成功；
        // 投影失败上抛会让前端报"切换失败"制造分裂假象，故降级为警告
        // （MCP 投影可自愈：下次切换 / 任一 MCP 启停都会重新投影）。
        if let Err(err) = McpService::sync_enabled_for_app_inner(state, &app_type) {
            log::warn!("切换供应商后重投影 {app_type:?} MCP 失败（将在下次同步时自愈）: {err}");
        }

        Ok(result)
    }

    /// Claude Code 直连切换：只替换关键字段和独有字段，文件和指针在同一个操作里提交。
    ///
    /// 不回填、不同步通用配置片段：用户在 live 里的改动本来就留在原处。发布前的失败
    /// （解析不了、并发冲突）什么都不改；开始发布后由 pending 保证前滚补完。
    fn switch_claude_direct(
        state: &AppState,
        provider: &Provider,
        providers: &IndexMap<String, Provider>,
    ) -> Result<SwitchResult, AppError> {
        let current_id = crate::mode::current::provider_for(
            &state.db,
            &AppType::Claude,
            crate::mode::current::Purpose::Direct,
        )?;
        let prev = current_id
            .as_deref()
            .and_then(|current_id| providers.get(current_id));
        claude_direct::switch_to(state.db.as_ref(), prev, provider)?;

        // MCP 在 ~/.claude.json，和 settings.json 无关；重投影是幂等维护，失败只记警告
        // （切换已经提交，下次同步会自愈）。
        if let Err(err) = McpService::sync_enabled_for_app_inner(state, &AppType::Claude) {
            log::warn!("切换供应商后重投影 claude MCP 失败（将在下次同步时自愈）: {err}");
        }
        Ok(SwitchResult::default())
    }

    /// Codex 直连切换：`config.toml` 只替换关键字段和独有字段；同一操作提交配置和
    /// 可选的模型目录，再落定指针。不写 `auth.json`，不准备或切换原生账号，不写托管账号标记。
    ///
    /// 不回填、不补回 MCP；仅同步已共享键的删除：用户在 live 里的改动（含 `[mcp_servers]`）
    /// 本来就留在原处。行有问题（会把官方登录发给第三方、带 Key 却没地方放）时在写任何
    /// 东西之前报错，指针也不动。
    fn switch_codex_direct(
        state: &AppState,
        provider: &Provider,
        providers: &IndexMap<String, Provider>,
    ) -> Result<SwitchResult, AppError> {
        let current_id = crate::mode::current::provider_for(
            &state.db,
            &AppType::Codex,
            crate::mode::current::Purpose::Direct,
        )?;
        let previous = current_id.as_deref().and_then(|id| providers.get(id));
        let mut previous_snippet = None;
        let mut pending = crate::mode::state::PendingTarget::pointer(Some(provider.id.clone()));
        if previous.is_some_and(|provider| {
            provider
                .meta
                .as_ref()
                .and_then(|meta| meta.common_config_enabled)
                == Some(true)
        }) && !state
            .db
            .is_config_snippet_cleared(AppType::Codex.as_str())?
        {
            if let Some(snippet) = state.db.get_config_snippet(AppType::Codex.as_str())? {
                let live = read_live_settings(AppType::Codex)?;
                let updated = common_config::sync_codex_common_deletions(
                    &snippet,
                    live.get("config")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                )?;
                if updated != snippet {
                    state
                        .db
                        .set_config_snippet(AppType::Codex.as_str(), Some(updated.clone()))?;
                    pending.common_config_snippet = Some(updated);
                    previous_snippet = Some(snippet);
                }
            }
        }
        let owner = previous.map_or(codex_direct::Owner::None, codex_direct::Owner::Provider);
        if let Err(error) = codex_direct::write_direct(
            state.db.as_ref(),
            &state.codex_oauth_manager,
            crate::mode::state::op::SWITCH,
            owner,
            Some(provider),
            pending,
        ) {
            // Credential projection reads the synchronized snippet from the DB.
            // Roll back on error; a published pending replays the new snippet on recovery.
            if let Some(snippet) = previous_snippet {
                if let Err(rollback_error) = state
                    .db
                    .set_config_snippet(AppType::Codex.as_str(), Some(snippet))
                {
                    return Err(AppError::Message(format!(
                        "{error}; additionally failed to restore Codex common config snippet: {rollback_error}"
                    )));
                }
            }
            return Err(error);
        }

        Ok(SwitchResult::default())
    }

    /// Grok Build 直连切换：`models.default` 和模型表换成目标的，按写入记录删掉上一家
    /// 的表；文件、指针和写入记录在同一个操作里提交。不回填、不补回 MCP。
    fn switch_grok_direct(
        state: &AppState,
        provider: &Provider,
        providers: &IndexMap<String, Provider>,
    ) -> Result<SwitchResult, AppError> {
        let current_id = crate::mode::current::provider_for(
            &state.db,
            &AppType::GrokBuild,
            crate::mode::current::Purpose::Direct,
        )?;
        let live_owner = current_id
            .as_deref()
            .and_then(|current_id| providers.get(current_id));
        grok_direct::switch_to(state.db.as_ref(), live_owner, provider)?;
        Ok(SwitchResult::default())
    }

    /// Sync current provider to live configuration (re-export)
    pub fn sync_current_to_live(state: &AppState) -> Result<(), AppError> {
        let _guards = AppType::all()
            .map(|app| {
                futures::executor::block_on(state.proxy_service.lock_switch_for_app(app.as_str()))
            })
            .collect::<Vec<_>>();
        sync_current_to_live(state)
    }

    pub fn sync_current_provider_for_app(
        state: &AppState,
        app_type: AppType,
    ) -> Result<(), AppError> {
        if crate::mode::current::is_proxy(&app_type) {
            return live::sync_current_provider_for_app_respecting_mode(state, &app_type)
                .map(|_| ());
        }
        let _guard =
            futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
        if app_type.is_additive_mode() {
            return sync_current_provider_for_app_to_live(state, &app_type);
        }

        let current_id =
            match crate::settings::get_effective_current_provider(&state.db, &app_type)? {
                Some(id) => id,
                None => return Ok(()),
            };

        let providers = state.db.get_all_providers(app_type.as_str())?;
        let Some(provider) = providers.get(&current_id) else {
            return Ok(());
        };

        let outcome = live::sync_live_for_provider_respecting_takeover(state, &app_type, provider)?;
        if outcome == live::LiveSyncOutcome::ProxyMode {
            return Ok(());
        }

        McpService::sync_enabled_for_app_inner(state, &app_type)
    }

    pub fn migrate_legacy_common_config_usage(
        state: &AppState,
        app_type: AppType,
        legacy_snippet: &str,
    ) -> Result<(), AppError> {
        if app_type.is_additive_mode() || legacy_snippet.trim().is_empty() {
            return Ok(());
        }

        let providers = state.db.get_all_providers(app_type.as_str())?;

        for provider in providers.values() {
            if provider
                .meta
                .as_ref()
                .and_then(|meta| meta.common_config_enabled)
                .is_some()
            {
                continue;
            }

            if !live::provider_uses_common_config(&app_type, provider, Some(legacy_snippet)) {
                continue;
            }

            let mut updated_provider = provider.clone();
            updated_provider
                .meta
                .get_or_insert_with(Default::default)
                .common_config_enabled = Some(true);

            match live::remove_common_config_from_settings(
                &app_type,
                &updated_provider.settings_config,
                legacy_snippet,
            ) {
                Ok(settings) => updated_provider.settings_config = settings,
                Err(err) => {
                    log::warn!(
                        "Failed to normalize legacy common config for {} provider '{}': {err}",
                        app_type.as_str(),
                        updated_provider.id
                    );
                }
            }

            state
                .db
                .save_provider(app_type.as_str(), &updated_provider)?;
        }

        Ok(())
    }

    pub fn migrate_legacy_common_config_usage_if_needed(
        state: &AppState,
        app_type: AppType,
    ) -> Result<(), AppError> {
        if app_type.is_additive_mode() {
            return Ok(());
        }

        let Some(snippet) = state.db.get_config_snippet(app_type.as_str())? else {
            return Ok(());
        };

        if snippet.trim().is_empty() {
            return Ok(());
        }

        Self::migrate_legacy_common_config_usage(state, app_type, &snippet)
    }

    /// 切走某供应商前，把它 live 配置里的可共享部分重新提取并**整体替换**到
    /// 通用配置片段，使在 live 应用里直接做的改动不会因切换而丢失。
    ///
    /// 采用"整体重提取 + 替换"而非"只合并新增"，是为了同时覆盖三种情况：
    /// - **新增**：用户直接在应用里装了插件、加了 hook、改了 env/主题/权限等共享
    ///   偏好，被捕获进通用配置，切到别的供应商也带得过去；
    /// - **删除**：被删掉的键不在新提取结果里，于是从片段里消失、下次切换不会被
    ///   重新注入——否则会出现"插件怎么删也删不掉"的反直觉 bug；
    /// - **密钥安全**：提取器已剥掉 auth / model / endpoint，密钥永不进共享片段。
    ///
    /// 之所以"整体替换"是安全的：每次写 live 都会把当前片段合并进去，所以切走时
    /// 读到的 live 一定是"片段 + 本地改动"的超集，重提取只会丢掉用户真正删掉的键，
    /// 不会误删其它供应商共享的内容。
    ///
    /// **作用域**：Claude + Codex。Codex 提取器（`extract_codex_common_config`）
    /// 已剥离全部供应商专属与 fyagent 注入内容：`model` / `model_provider` /
    /// 顶层 `base_url` / 整张 `model_providers` 表（含端点与统一会话桶）、
    /// `mcp_servers`（SSOT 在 DB 表）、顶层 `experimental_bearer_token`
    /// fallback、`model_catalog_json`、`web_search = "disabled"` 哨兵——密钥与
    /// 注入产物不会进共享片段。Gemini 暂未纳入，如需支持应单独验证后再加。
    ///
    /// 仅对**显式勾选"写入通用配置"**（`meta.common_config_enabled == Some(true)`）的
    /// 供应商生效；用户**显式清空**过片段（`_cleared`）时跳过，避免把用户主动清掉的
    /// 配置又塞回来。所有失败均为非致命，只记 warning，绝不阻断切换。
    fn sync_common_config_snippet_from_live(
        state: &AppState,
        app_type: &AppType,
        provider: &Provider,
        live_config: &Value,
        result: &mut SwitchResult,
    ) {
        // 作用域限定 Claude + Codex（见函数文档）。
        if !matches!(app_type, AppType::Claude | AppType::Codex) {
            return;
        }

        let opted_in = provider
            .meta
            .as_ref()
            .and_then(|meta| meta.common_config_enabled)
            == Some(true);
        if !opted_in {
            return;
        }

        match state.db.is_config_snippet_cleared(app_type.as_str()) {
            Ok(true) => return, // 用户显式清空过通用配置，尊重其选择，不再自动塞回
            Ok(false) => {}
            Err(err) => {
                log::warn!(
                    "Failed to read common config cleared flag for {}: {err}",
                    app_type.as_str()
                );
                return;
            }
        }

        let new_snippet = match Self::extract_common_config_snippet_from_settings(
            app_type.clone(),
            live_config,
        ) {
            Ok(snippet) => snippet,
            Err(err) => {
                log::warn!(
                    "Failed to extract common config from live for {} provider '{}': {err}",
                    app_type.as_str(),
                    provider.id
                );
                return;
            }
        };

        // 未变化则跳过，避免无谓写库（不切 live 配置时这是常态路径）。
        let current = state
            .db
            .get_config_snippet(app_type.as_str())
            .ok()
            .flatten();
        if current.as_deref() == Some(new_snippet.as_str()) {
            return;
        }

        if let Err(err) = state
            .db
            .set_config_snippet(app_type.as_str(), Some(new_snippet))
        {
            log::warn!(
                "Failed to persist synced common config for {} provider '{}': {err}",
                app_type.as_str(),
                provider.id
            );
            result
                .warnings
                .push(format!("common_config_sync_failed:{}", provider.id));
        }
    }

    /// Extract common config snippet from current provider
    ///
    /// Extracts the current provider's configuration and removes provider-specific fields
    /// (API keys, model settings, endpoints) to create a reusable common config snippet.
    pub fn extract_common_config_snippet(
        state: &AppState,
        app_type: AppType,
    ) -> Result<String, AppError> {
        // Get current provider
        let current_id = Self::current(state, app_type.clone())?;
        if current_id.is_empty() {
            return Err(AppError::Message("No current provider".to_string()));
        }

        let providers = state.db.get_all_providers(app_type.as_str())?;
        let provider = providers
            .get(&current_id)
            .ok_or_else(|| AppError::Message(format!("Provider {current_id} not found")))?;

        common_config::extract_common_config_snippet_from_settings(
            app_type,
            &provider.settings_config,
        )
    }

    /// Extract common config snippet from a config value (e.g. editor content).
    pub fn extract_common_config_snippet_from_settings(
        app_type: AppType,
        settings_config: &Value,
    ) -> Result<String, AppError> {
        common_config::extract_common_config_snippet_from_settings(app_type, settings_config)
    }

    /// 判断一个 env / 顶层配置键名是否为凭据/机密：凡命中一律不得写入共享的
    /// 通用配置片段。**故意从严**——多剥一个非机密键只是它不被共享（可恢复的小
    /// 不便），漏剥一个凭据则会把密钥注入到每个供应商（不可恢复的泄漏）。因此用
    /// 模式匹配覆盖整类，而非枚举具体名字（枚举永远会漏掉下一个 `*_API_KEY`）。
    ///
    /// 覆盖：Anthropic / OpenRouter / Google / OpenAI / Gemini 等 `*_API_KEY`
    /// （Claude provider 的凭据见 `Provider::resolve_usage_credentials`，确实支持
    /// `OPENROUTER_API_KEY` / `GOOGLE_API_KEY` 等回退）、各类 `*_AUTH_TOKEN` /
    /// 单数 `*_TOKEN`、AWS Bedrock / Vertex 凭据、通用 secret / password /
    /// 私钥命名，以及发往上游的自定义请求头、Cookie、Authorization。
    pub(crate) fn is_sensitive_config_key(name: &str) -> bool {
        common_config::is_sensitive_config_key(name)
    }

    /// 一次性清理：把历史泄漏进 Gemini 共享片段的凭据从所有存储位置抹掉。
    ///
    /// 背景：`extract_gemini_common_config` 曾只剥离两个固定键名，`GOOGLE_API_KEY`
    /// 等一等凭据会进入共享片段，再在切换时被深合并进
    /// **其它** Gemini 供应商的 env，随请求发往对方的 base_url。
    ///
    /// 光修提取器不够：Gemini 的片段一旦生成就**永不自动重提取**（启动期
    /// auto-extract 与导入后补提取都要求 `snippet.is_none()`，切换时的回写又只对
    /// Claude / Codex 生效），所以存量片段会一直带着密钥继续注入。
    ///
    /// 两个关键约束：
    ///
    /// 1. **不能只清片段**。合并与剥离是一对靠「值相等」严格抵消的操作：切走供应商时
    ///    `remove_common_config_from_settings` 依据片段内容把注入的键删掉。片段里一旦
    ///    没了这个键，backfill 就会把 live 中残留的密钥原样写进受害供应商的
    ///    `settings_config`——泄漏从瞬时污染变成永久污染。所以片段、各供应商配置、
    ///    live 文件必须一起清。
    /// 2. **按值相等定向删除，不按键名一刀切**。复用 `remove_common_config_from_settings`
    ///    可以只清掉扩散出去的那一份，保留某个供应商自己写的、值不同的同名键。
    ///
    /// 步骤顺序本身是安全属性的一部分：**清片段必须排在最后**。片段是
    /// `remove_common_config_from_settings` 唯一的"该剥哪些键"来源，一旦清空，任何
    /// 残留（live 文件里的、下一轮重试要处理的）都再也无法被识别和剥离。所以所有
    /// 可能失败的步骤都排在它前面，失败即带错返回，让下次启动能原样重来。
    ///
    /// 清理后部分供应商会显示缺少 API Key，需用户重填——这是正确行为：那把密钥本就
    /// 不属于它们。（受害者原有的同名键在合并时已被覆盖，无法恢复。）动手前会往
    /// settings 的 `gemini_common_config_scrub_audit_v1` 写一条审计记录，内容是
    /// **键名与受影响的供应商 id，不含值**：`settings` 会随 WebDAV/S3 同步上传，
    /// 而这里处理的正是必须销毁的凭据，留值等于把一次清除换成一份跨设备扩散、
    /// 没有界面入口、永不过期的明文副本。
    pub async fn scrub_leaked_gemini_common_config(state: &AppState) -> Result<(), AppError> {
        const FLAG: &str = "gemini_common_config_credentials_scrubbed_v1";
        const AUDIT_KEY: &str = "gemini_common_config_scrub_audit_v1";
        let app = AppType::Gemini;

        if state.db.get_bool_flag(FLAG).unwrap_or(false) {
            return Ok(());
        }

        let Some(snippet_text) = state.db.get_config_snippet(app.as_str())? else {
            state.db.set_setting(FLAG, "true")?;
            return Ok(());
        };

        // 片段解析不了就不动它，只标记完成——乱改用户数据比留着更糟
        let Ok(Value::Object(entries)) = serde_json::from_str::<Value>(&snippet_text) else {
            state.db.set_setting(FLAG, "true")?;
            return Ok(());
        };

        let mut poison = serde_json::Map::new();
        let mut clean = serde_json::Map::new();
        for (key, value) in entries {
            if Self::is_sensitive_config_key(&key) {
                poison.insert(key, value);
            } else {
                clean.insert(key, value);
            }
        }

        if poison.is_empty() {
            state.db.set_setting(FLAG, "true")?;
            return Ok(());
        }

        log::warn!(
            "检测到 {} 个凭据键残留在 Gemini 通用配置片段中，开始一次性清理",
            poison.len()
        );

        let poison_keys: Vec<String> = poison.keys().cloned().collect();
        let poison_value = Value::Object(poison);
        let poison_text = serde_json::to_string(&poison_value)
            .map_err(|e| AppError::Message(format!("Serialization failed: {e}")))?;

        // 1) 先算出各供应商清理后的配置，但**先不落库**
        let providers = state.db.get_all_providers(app.as_str())?;
        let mut pending: Vec<(String, Provider, Value)> = Vec::new();
        for (id, provider) in providers {
            let cleaned = match live::remove_common_config_from_settings(
                &app,
                &provider.settings_config,
                &poison_text,
            ) {
                Ok(cleaned) => cleaned,
                Err(err) => {
                    log::warn!("清理供应商 '{id}' 的泄漏凭据失败: {err}");
                    continue;
                }
            };
            if cleaned != provider.settings_config {
                pending.push((id, provider, cleaned));
            }
        }

        // 2) 落库前留一份审计记录：**只记键名与受影响的供应商，不记值**。
        //
        //    「按值相等定向删除」在一种合法场景下也会命中：用户有意在多个供应商里
        //    复用同一把 key。所以必须留下"删了什么、从哪删的"，否则用户只能靠翻
        //    日志。但不能留值：这里处理的是必须销毁的泄漏凭据，留值会把一次清除
        //    换成一份没有界面入口、永不过期的明文副本。
        //    密钥本来就该轮换，可恢复性不值这个代价。
        let removed_env_keys = |before: &Value, after: &Value| -> Vec<String> {
            let before_env = before.get("env").and_then(Value::as_object);
            let after_env = after.get("env").and_then(Value::as_object);
            match (before_env, after_env) {
                (Some(before_env), Some(after_env)) => before_env
                    .keys()
                    .filter(|key| !after_env.contains_key(*key))
                    .cloned()
                    .collect(),
                (Some(before_env), None) => before_env.keys().cloned().collect(),
                _ => Vec::new(),
            }
        };
        let audit = serde_json::json!({
            "removedFromSnippet": poison_keys,
            "providers": pending
                .iter()
                .map(|(id, provider, cleaned)| serde_json::json!({
                    "id": id,
                    "removedKeys": removed_env_keys(&provider.settings_config, cleaned),
                }))
                .collect::<Vec<_>>(),
        });
        let audit_text = serde_json::to_string(&audit)
            .map_err(|e| AppError::Message(format!("Serialization failed: {e}")))?;
        // 只在没有记录时写。provider 的写入不是一个事务（每次 save_provider 各自
        // 提交），上一轮可能改到一半就中止；此时完成标记没置位，下次启动会重跑，
        // 而重跑看到的"原始状态"已经残缺。无条件 INSERT OR REPLACE 会拿这份残缺
        // 记录盖掉第一轮那份完整的。
        if state.db.get_setting(AUDIT_KEY)?.is_none() {
            state.db.set_setting(AUDIT_KEY, &audit_text)?;
        }

        // 3) 各供应商 settings_config：按值相等定向删除扩散出去的副本
        for (id, provider, cleaned) in pending {
            let mut updated = provider;
            updated.settings_config = cleaned;
            state.db.save_provider(app.as_str(), &updated)?;
            log::info!("已从 Gemini 供应商 '{id}' 中清除泄漏的共享凭据");
        }

        // 4) 旧版接管留下的 live 快照（备份行）里也可能有一份副本。这一步的失败**必须
        //    传播**：
        //
        //    新版启动时不回放这份快照（转存到本机文件后删除），但同一次启动里它排在
        //    这里之后；在那之前降级的话，旧版停代理时会把快照原样写回 `~/.gemini/.env`。
        //    若它仍带毒而我们照样清了片段、置了完成标记，凭据就会复活，而一次性标记又
        //    保证不会再清第二次。
        //
        //    带错返回是安全的失败方式：调用方（lib.rs:1189）只记 warn 不中断启动，
        //    片段和标记都原样留着，下次启动照原样重来。
        if let Some(backup) = state.db.get_live_backup(app.as_str()).await? {
            let original: Value = serde_json::from_str(&backup.original_config)
                .map_err(|e| AppError::Message(format!("解析 Gemini 代理接管备份失败: {e}")))?;
            let cleaned = live::remove_common_config_from_settings(&app, &original, &poison_text)?;
            if cleaned != original {
                let text = serde_json::to_string(&cleaned)
                    .map_err(|e| AppError::Message(format!("Serialization failed: {e}")))?;
                state.db.save_live_backup(app.as_str(), &text).await?;
                log::info!("已从 Gemini 代理接管备份中清除泄漏的共享凭据");
            }
        }

        // 5) `~/.gemini/.env`：**定向**删除，且必须在清片段之前做，失败即中止。
        //
        //    为什么不用 `sync_current_provider_for_app` 重投影：它在没有当前供应商
        //    时直接返回 Ok 而根本不写文件，泄漏值会原样留在 live 里；等片段被清空
        //    之后，下次切换时 `remove_common_config_from_settings` 再也认不出这个
        //    键，backfill 就把它永久写进受害供应商的配置——正是本函数开头说的那个
        //    顺序陷阱，只是由"没修"变成"修了一半更糟"。定向删除还顺带保住了只存在
        //    于 live、与供应商无关的手工 env（重投影会把它们抹掉）。
        //
        //    删除走 `remove_gemini_env_entries` 的**保序**实现而不是 read→HashMap→
        //    write 往返：后者会顺手抹掉注释、空行和无法识别的行，并按键名重排整个
        //    文件。全量投影时那无所谓，但这里是一次用户没主动触发的启动期清理，不该
        //    连带改写与泄漏无关的内容。
        //
        //    失败就带着错误返回：片段此刻还留着毒键，完成标记也没置位，下次启动能
        //    照原样重来。清片段是不可逆的一步，必须排在所有会失败的步骤之后。
        let poison_env: HashMap<String, String> = poison_value
            .as_object()
            .map(|map| {
                map.iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|text| (key.clone(), text.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if crate::gemini_config::remove_gemini_env_entries(&poison_env)? {
            log::info!("已从 ~/.gemini/.env 中清除泄漏的共享凭据");
        }

        // 6) 片段本身：保留可共享的部分。全部清空时删行而不是写 "{}"——留着空行会让
        //    should_auto_extract_config_snippet 永远为 false，用户的合法共享配置再也
        //    重建不回来。同理绝不置 cleared 标记。
        if clean.is_empty() {
            state.db.set_config_snippet(app.as_str(), None)?;
        } else {
            let cleaned_snippet = serde_json::to_string_pretty(&Value::Object(clean))
                .map_err(|e| AppError::Message(format!("Serialization failed: {e}")))?;
            state
                .db
                .set_config_snippet(app.as_str(), Some(cleaned_snippet))?;
        }

        state.db.set_setting(FLAG, "true")?;
        log::info!("Gemini 通用配置凭据清理完成");
        Ok(())
    }

    /// Import default configuration during startup.
    ///
    /// The startup-only eligibility check is repeated after acquiring the
    /// mutation guard. The caller may perform an unlocked fast-path check, but
    /// an official seed created while it waited must still prevent automatic
    /// recreation of the `default` Provider.
    pub fn import_default_config(state: &AppState, app_type: AppType) -> Result<bool, AppError> {
        let _guard = Self::lock_provider_mutation(state, &app_type);
        if !live::should_import_default_config_on_startup(state, &app_type)? {
            return Ok(false);
        }
        Self::import_default_config_with_lock_held(state, app_type)
    }

    pub(crate) fn import_default_config_with_lock_held(
        state: &AppState,
        app_type: AppType,
    ) -> Result<bool, AppError> {
        live::import_default_config(state, app_type)
    }

    pub(crate) fn lock_provider_mutation(
        state: &AppState,
        app_type: &AppType,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()))
    }

    /// Serialize settings directory changes against Claude/Codex mutations.
    /// The stable acquisition order prevents two concurrent full-settings
    /// saves from taking the pair in opposite order.
    pub(crate) async fn lock_settings_provider_paths(
        state: &AppState,
    ) -> (
        tokio::sync::OwnedMutexGuard<()>,
        tokio::sync::OwnedMutexGuard<()>,
    ) {
        let claude = state
            .proxy_service
            .lock_switch_for_app(AppType::Claude.as_str())
            .await;
        let codex = state
            .proxy_service
            .lock_switch_for_app(AppType::Codex.as_str())
            .await;
        (claude, codex)
    }

    pub fn should_import_default_config_on_startup(
        state: &AppState,
        app_type: &AppType,
    ) -> Result<bool, AppError> {
        should_import_default_config_on_startup(state, app_type)
    }

    /// Read current live settings (re-export)
    pub fn read_live_settings(app_type: AppType) -> Result<Value, AppError> {
        read_live_settings(app_type)
    }

    /// Get custom endpoints list (re-export)
    pub fn get_custom_endpoints(
        state: &AppState,
        app_type: AppType,
        provider_id: &str,
    ) -> Result<Vec<CustomEndpoint>, AppError> {
        endpoints::get_custom_endpoints(state, app_type, provider_id)
    }

    /// Add custom endpoint (re-export)
    pub fn add_custom_endpoint(
        state: &AppState,
        app_type: AppType,
        provider_id: &str,
        url: String,
    ) -> Result<(), AppError> {
        endpoints::add_custom_endpoint(state, app_type, provider_id, url)
    }

    /// Remove custom endpoint (re-export)
    pub fn remove_custom_endpoint(
        state: &AppState,
        app_type: AppType,
        provider_id: &str,
        url: String,
    ) -> Result<(), AppError> {
        endpoints::remove_custom_endpoint(state, app_type, provider_id, url)
    }

    /// Update endpoint last used timestamp (re-export)
    pub fn update_endpoint_last_used(
        state: &AppState,
        app_type: AppType,
        provider_id: &str,
        url: String,
    ) -> Result<(), AppError> {
        endpoints::update_endpoint_last_used(state, app_type, provider_id, url)
    }

    /// Update provider sort order
    pub fn update_sort_order(
        state: &AppState,
        app_type: AppType,
        updates: Vec<ProviderSortUpdate>,
    ) -> Result<bool, AppError> {
        let mut providers = state.db.get_all_providers(app_type.as_str())?;

        for update in updates {
            if let Some(provider) = providers.get_mut(&update.id) {
                provider.sort_index = Some(update.sort_index);
                state.db.save_provider(app_type.as_str(), provider)?;
            }
        }

        Ok(true)
    }

    /// Query provider usage (re-export)
    pub async fn query_usage(
        state: &AppState,
        app_type: AppType,
        provider_id: &str,
    ) -> Result<UsageResult, AppError> {
        usage::query_usage(state, app_type, provider_id).await
    }

    /// Test usage script (re-export)
    #[allow(clippy::too_many_arguments)]
    pub async fn test_usage_script(
        state: &AppState,
        app_type: AppType,
        provider_id: &str,
        script_code: &str,
        timeout: u64,
        api_key: Option<&str>,
        base_url: Option<&str>,
        access_token: Option<&str>,
        user_id: Option<&str>,
        template_type: Option<&str>,
    ) -> Result<UsageResult, AppError> {
        usage::test_usage_script(
            state,
            app_type,
            provider_id,
            script_code,
            timeout,
            api_key,
            base_url,
            access_token,
            user_id,
            template_type,
        )
        .await
    }

    fn validate_provider_settings(app_type: &AppType, provider: &Provider) -> Result<(), AppError> {
        if let Some(multiplier) = provider
            .meta
            .as_ref()
            .and_then(|meta| meta.cost_multiplier.as_deref())
        {
            if multiplier
                .parse::<rust_decimal::Decimal>()
                .map_or(true, |value| value < rust_decimal::Decimal::ZERO)
            {
                return Err(AppError::localized(
                    "error.invalidMultiplier",
                    "费用倍率必须是非负数",
                    "Cost multiplier must be a non-negative number",
                ));
            }
        }
        match app_type {
            AppType::Claude => {
                if !provider.settings_config.is_object() {
                    return Err(AppError::localized(
                        "provider.claude.settings.not_object",
                        "Claude 配置必须是 JSON 对象",
                        "Claude configuration must be a JSON object",
                    ));
                }
            }
            AppType::ClaudeDesktop => {
                crate::claude_desktop_config::validate_provider(provider)?;
            }
            AppType::Codex => {
                let settings = provider.settings_config.as_object().ok_or_else(|| {
                    AppError::localized(
                        "provider.codex.settings.not_object",
                        "Codex 配置必须是 JSON 对象",
                        "Codex configuration must be a JSON object",
                    )
                })?;

                let auth = settings.get("auth").ok_or_else(|| {
                    AppError::localized(
                        "provider.codex.auth.missing",
                        format!("供应商 {} 缺少 auth 配置", provider.id),
                        format!("Provider {} is missing auth configuration", provider.id),
                    )
                })?;
                if !auth.is_object() {
                    return Err(AppError::localized(
                        "provider.codex.auth.not_object",
                        format!("供应商 {} 的 auth 配置必须是 JSON 对象", provider.id),
                        format!(
                            "Provider {} auth configuration must be a JSON object",
                            provider.id
                        ),
                    ));
                }

                if let Some(config_value) = settings.get("config") {
                    if !(config_value.is_string() || config_value.is_null()) {
                        return Err(AppError::localized(
                            "provider.codex.config.invalid_type",
                            "Codex config 字段必须是字符串",
                            "Codex config field must be a string",
                        ));
                    }
                    if let Some(cfg_text) = config_value.as_str() {
                        crate::codex_config::validate_config_toml(cfg_text).map_err(|_| {
                            AppError::Message("provider_codex_config_invalid".into())
                        })?;
                    }
                }
                crate::codex_config::validate_codex_provider_features(provider)?;
            }
            AppType::Gemini => {
                use crate::gemini_config::validate_gemini_settings;
                validate_gemini_settings(&provider.settings_config)?
            }
            AppType::GrokBuild => {
                let settings = provider.settings_config.as_object().ok_or_else(|| {
                    AppError::localized(
                        "provider.grokbuild.settings.not_object",
                        "Grok Build 配置必须是 JSON 对象",
                        "Grok Build configuration must be a JSON object",
                    )
                })?;
                let config = settings
                    .get("config")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.grokbuild.config.missing",
                            "Grok Build 配置缺少 config 字段",
                            "Grok Build configuration is missing the config field",
                        )
                    })?;
                if provider.category.as_deref() == Some("official") {
                    // 官方条目走 Grok CLI 自带 OAuth：空 config 合法，
                    // 其余内容只要求 TOML 语法合法。
                    crate::grok_config::validate_config_toml_syntax(config)?;
                } else {
                    crate::grok_config::validate_config_toml(config)?;
                }
            }
            AppType::OpenCode => {
                // OpenCode uses a different config structure: { npm, options, models }
                // Basic validation - must be an object
                if !provider.settings_config.is_object() {
                    return Err(AppError::localized(
                        "provider.opencode.settings.not_object",
                        "OpenCode 配置必须是 JSON 对象",
                        "OpenCode configuration must be a JSON object",
                    ));
                }
                // The row is saved before the live write, which would refuse an invalid
                // native declaration only after the database already holds it.
                if !matches!(provider.category.as_deref(), Some("omo") | Some("omo-slim")) {
                    let (fragment, format) = crate::opencode_config::provider_fragment(
                        &provider.id,
                        &provider.settings_config,
                        provider.opencode_config_format(),
                    )?;
                    if format == crate::provider::OpenCodeConfigFormat::V2 {
                        crate::opencode_config::validate_native_provider(&provider.id, fragment)?;
                    }
                }
            }
            AppType::OpenClaw => {
                // OpenClaw uses config structure: { baseUrl, apiKey, api, models }
                // Basic validation - must be an object
                if !provider.settings_config.is_object() {
                    return Err(AppError::localized(
                        "provider.openclaw.settings.not_object",
                        "OpenClaw 配置必须是 JSON 对象",
                        "OpenClaw configuration must be a JSON object",
                    ));
                }
            }
            AppType::Hermes => {
                // Hermes: accept any JSON object for now
                if !provider.settings_config.is_object() {
                    return Err(AppError::localized(
                        "provider.hermes.settings.not_object",
                        "Hermes 配置必须是 JSON 对象",
                        "Hermes configuration must be a JSON object",
                    ));
                }
            }
        }

        // Validate and clean UsageScript configuration (common for all app types)
        if let Some(meta) = &provider.meta {
            if let Some(usage_script) = &meta.usage_script {
                validate_usage_script(usage_script)?;
            }
        }

        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn extract_credentials(
        provider: &Provider,
        app_type: &AppType,
    ) -> Result<(String, String), AppError> {
        match app_type {
            AppType::Claude => {
                let env = provider
                    .settings_config
                    .get("env")
                    .and_then(|v| v.as_object())
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.claude.env.missing",
                            "配置格式错误: 缺少 env",
                            "Invalid configuration: missing env section",
                        )
                    })?;

                let api_key = env
                    .get("ANTHROPIC_AUTH_TOKEN")
                    .or_else(|| env.get("ANTHROPIC_API_KEY"))
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.claude.api_key.missing",
                            "缺少 API Key",
                            "API key is missing",
                        )
                    })?
                    .to_string();

                let base_url = env
                    .get("ANTHROPIC_BASE_URL")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.claude.base_url.missing",
                            "缺少 ANTHROPIC_BASE_URL 配置",
                            "Missing ANTHROPIC_BASE_URL configuration",
                        )
                    })?
                    .to_string();

                Ok((api_key, base_url))
            }
            AppType::GrokBuild => {
                let config_toml = provider
                    .settings_config
                    .get("config")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.grokbuild.config.missing",
                            "Grok Build 配置缺少 config 字段",
                            "Grok Build configuration is missing the config field",
                        )
                    })?;
                let (base_url, api_key) = crate::grok_config::extract_credentials(config_toml)
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.grokbuild.credentials.missing",
                            "Grok Build 配置缺少 Base URL 或 API Key",
                            "Grok Build configuration is missing the base URL or API key",
                        )
                    })?;
                Ok((api_key, base_url))
            }
            AppType::ClaudeDesktop => {
                let credentials =
                    crate::claude_desktop_config::direct_gateway_credentials(provider)?;
                Ok((credentials.api_key, credentials.base_url))
            }
            AppType::Codex => {
                let _auth = provider
                    .settings_config
                    .get("auth")
                    .and_then(|v| v.as_object())
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.codex.auth.missing",
                            "配置格式错误: 缺少 auth",
                            "Invalid configuration: missing auth section",
                        )
                    })?;

                let config_toml = provider
                    .settings_config
                    .get("config")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");

                let api_key = crate::codex_config::extract_codex_api_key(
                    provider.settings_config.get("auth"),
                    Some(config_toml),
                )
                .ok_or_else(|| {
                    AppError::localized(
                        "provider.codex.api_key.missing",
                        "缺少 API Key",
                        "API key is missing",
                    )
                })?;

                let base_url = crate::codex_config::extract_codex_base_url(config_toml)
                    .filter(|url| !url.trim().is_empty())
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.codex.base_url.missing",
                            "config.toml 中缺少当前服务商的 base_url 配置",
                            "base_url for the active provider is missing from config.toml",
                        )
                    })?;

                Ok((api_key, base_url))
            }
            AppType::Gemini => {
                use crate::gemini_config::json_to_env;

                let env_map = json_to_env(&provider.settings_config)?;

                let api_key = env_map.get("GEMINI_API_KEY").cloned().ok_or_else(|| {
                    AppError::localized(
                        "gemini.missing_api_key",
                        "缺少 GEMINI_API_KEY",
                        "Missing GEMINI_API_KEY",
                    )
                })?;

                let base_url = env_map
                    .get("GOOGLE_GEMINI_BASE_URL")
                    .cloned()
                    .unwrap_or_else(|| "https://generativelanguage.googleapis.com".to_string());

                Ok((api_key, base_url))
            }
            AppType::OpenCode => {
                // OpenCode uses options.apiKey and options.baseURL
                let options = provider
                    .settings_config
                    .get("options")
                    .and_then(|v| v.as_object())
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.opencode.options.missing",
                            "配置格式错误: 缺少 options",
                            "Invalid configuration: missing options section",
                        )
                    })?;

                let api_key = options
                    .get("apiKey")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.opencode.api_key.missing",
                            "缺少 API Key",
                            "API key is missing",
                        )
                    })?
                    .to_string();

                let base_url = options
                    .get("baseURL")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();

                Ok((api_key, base_url))
            }
            AppType::OpenClaw | AppType::Hermes => {
                // OpenClaw/Hermes use apiKey and baseUrl directly on the object
                let api_key = provider
                    .settings_config
                    .get("apiKey")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        AppError::localized(
                            "provider.openclaw.api_key.missing",
                            "缺少 API Key",
                            "API key is missing",
                        )
                    })?
                    .to_string();

                let base_url = provider
                    .settings_config
                    .get("baseUrl")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();

                Ok((api_key, base_url))
            }
        }
    }
}

/// Normalize Claude model keys in a JSON value
///
/// Reads old key (ANTHROPIC_SMALL_FAST_MODEL), writes new keys (DEFAULT_*), and deletes old key.
pub(crate) fn normalize_claude_models_in_value(settings: &mut Value) -> bool {
    let mut changed = false;
    let env = match settings.get_mut("env").and_then(|v| v.as_object_mut()) {
        Some(obj) => obj,
        None => return changed,
    };

    let model = env
        .get("ANTHROPIC_MODEL")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let small_fast = env
        .get("ANTHROPIC_SMALL_FAST_MODEL")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let current_haiku = env
        .get("ANTHROPIC_DEFAULT_HAIKU_MODEL")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let current_sonnet = env
        .get("ANTHROPIC_DEFAULT_SONNET_MODEL")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let current_opus = env
        .get("ANTHROPIC_DEFAULT_OPUS_MODEL")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let target_haiku = current_haiku
        .or_else(|| small_fast.clone())
        .or_else(|| model.clone());
    let target_sonnet = current_sonnet
        .or_else(|| model.clone())
        .or_else(|| small_fast.clone());
    let target_opus = current_opus
        .or_else(|| model.clone())
        .or_else(|| small_fast.clone());

    if env.get("ANTHROPIC_DEFAULT_HAIKU_MODEL").is_none() {
        if let Some(v) = target_haiku {
            env.insert(
                "ANTHROPIC_DEFAULT_HAIKU_MODEL".to_string(),
                Value::String(v),
            );
            changed = true;
        }
    }
    if env.get("ANTHROPIC_DEFAULT_SONNET_MODEL").is_none() {
        if let Some(v) = target_sonnet {
            env.insert(
                "ANTHROPIC_DEFAULT_SONNET_MODEL".to_string(),
                Value::String(v),
            );
            changed = true;
        }
    }
    if env.get("ANTHROPIC_DEFAULT_OPUS_MODEL").is_none() {
        if let Some(v) = target_opus {
            env.insert("ANTHROPIC_DEFAULT_OPUS_MODEL".to_string(), Value::String(v));
            changed = true;
        }
    }

    if env.remove("ANTHROPIC_SMALL_FAST_MODEL").is_some() {
        changed = true;
    }

    changed
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProviderSortUpdate {
    pub id: String,
    #[serde(rename = "sortIndex")]
    pub sort_index: usize,
}
