//! Provider service module
//!
//! Handles provider CRUD operations, switching, and configuration management.

mod activation;
pub(crate) mod batch_setup;
pub(crate) mod claude_direct;
mod claude_editor;
mod claude_write_projection;
mod common_config;
mod config_migration;
mod credentials;
pub(crate) mod custom_templates;
pub use claude_editor::{EditorSave, EditorView};
pub(crate) mod codex_client_catalog;
pub(crate) mod codex_direct;
mod codex_editor;
pub(crate) mod codex_official_models;
mod editor_save;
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
mod operations;
mod persistence;
mod quick_setup;
mod removal;
pub(crate) mod snapshot;
mod switching;
mod universal;
mod usage;
mod validation;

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
mod tests;

pub(crate) struct PaletteWrite<'a> {
    pub reuse: bool,
    pub expected: Option<String>,
    pub valid: &'a dyn Fn() -> bool,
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
