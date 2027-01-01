use crate::services::change_snapshot::receipts::{
    execute_once, Outcome, Stage, TargetReceipt, WithReceipt, WriteRequest,
};
use indexmap::IndexMap;
use tauri::{Emitter, Manager, State};

use crate::app_config::AppType;
use crate::codex_config::CodexProviderFeatureIntent;
use crate::commands::copilot::CopilotAuthState;
use crate::commands::xai_oauth::XaiOAuthState;
use crate::error::AppError;
use crate::provider::{ClaudeDesktopMode, Provider, ProviderMeta, ProviderMutationResult};
use crate::services::provider::QuickSetupApplyFailureCode;
use crate::services::provider_api::{validate_credential_scope, ApiProtocol};
use crate::services::{
    EndpointLatency, ProviderService, ProviderSortUpdate, QuickSetupWriteTarget, SpeedtestService,
    SwitchResult,
};
use crate::store::AppState;
use std::str::FromStr;

mod live_summary;
use live_summary::ProviderLiveSummary;

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPublicSummary {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    connection: Option<ProviderPublicConnection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    write_targets: Option<Vec<QuickSetupWriteTarget>>,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPublicConnection {
    base_url: String,
    model_id: String,
    protocol: ApiProtocol,
}

// Project only recognized connection fields. Unsupported shapes remain visible
// as sources but are not offered as editable quick setup forms.
fn provider_public_connection(
    provider: &Provider,
    credentials: &[String],
) -> Option<ProviderPublicConnection> {
    let settings = &provider.settings_config;
    let (base_url, model_id, protocol) = if let Some(env) = settings.get("env") {
        (
            env.get("ANTHROPIC_BASE_URL")?.as_str()?.to_owned(),
            env.get("ANTHROPIC_MODEL")?.as_str()?.to_owned(),
            ApiProtocol::Anthropic,
        )
    } else {
        let config = settings
            .get("config")?
            .as_str()?
            .parse::<toml::Value>()
            .ok()?;
        if let Some(selected) = config.get("model_provider").and_then(toml::Value::as_str) {
            let selected = config.get("model_providers")?.get(selected)?;
            let protocol = match selected.get("wire_api") {
                None => ApiProtocol::Responses,
                Some(value) => match value.as_str()? {
                    "responses" => ApiProtocol::Responses,
                    "chat" => ApiProtocol::Chat,
                    _ => return None,
                },
            };
            (
                selected.get("base_url")?.as_str()?.to_owned(),
                config.get("model")?.as_str()?.to_owned(),
                protocol,
            )
        } else {
            let selected = config.get("models")?.get("default")?.as_str()?;
            let model = config.get("model")?.get(selected)?;
            if model.get("api_backend")?.as_str()? != "responses" {
                return None;
            }
            (
                model.get("base_url")?.as_str()?.to_owned(),
                model.get("model")?.as_str()?.to_owned(),
                ApiProtocol::Responses,
            )
        }
    };
    let url = url::Url::parse(&base_url).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || credentials.iter().any(|credential| {
            crate::services::workbuddy::url::reject_parsed_url_credential_collision(
                &url, credential,
            )
            .is_err()
        })
        || base_url.len() > 2048
        || model_id.trim().is_empty()
        || model_id.len() > 256
        || [&base_url, &model_id].iter().any(|value| {
            value.chars().any(char::is_control)
                || credentials
                    .iter()
                    .any(|credential| value.contains(credential))
        })
    {
        return None;
    }
    Some(ProviderPublicConnection {
        base_url,
        model_id,
        protocol,
    })
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPublicSummaryResult {
    providers: IndexMap<String, ProviderPublicSummary>,
    current_id: String,
    write_targets: Vec<QuickSetupWriteTarget>,
    live: ProviderLiveSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    recovery_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recovery_paths: Option<Vec<String>>,
}

const PROVIDER_PUBLIC_SUMMARY_UNAVAILABLE: &str = "Provider public summary is unavailable";

fn push_nonempty_credential(value: &str, output: &mut Vec<String>) {
    let value = value.trim();
    if !value.is_empty() {
        output.push(value.to_string());
    }
}

fn push_header_value_credentials(value: &str, output: &mut Vec<String>) {
    let value = value.trim();
    push_nonempty_credential(value, output);

    if let Some((scheme, credential)) = value.split_once(char::is_whitespace) {
        if ["bearer", "basic", "token", "apikey"]
            .iter()
            .any(|candidate| scheme.eq_ignore_ascii_case(candidate))
        {
            push_nonempty_credential(credential, output);
        }
    }

    for cookie in value.split(';') {
        if let Some((_, cookie_value)) = cookie.split_once('=') {
            push_nonempty_credential(cookie, output);
            push_nonempty_credential(cookie_value, output);
        }
    }
}

fn is_header_container_key(key: &str) -> bool {
    ["headers", "http_headers", "env_http_headers"]
        .iter()
        .any(|candidate| key.eq_ignore_ascii_case(candidate))
}

fn is_custom_header_string_key(key: &str) -> bool {
    let key = key.to_ascii_uppercase();
    key == "CUSTOM_HEADERS" || key.ends_with("_CUSTOM_HEADERS")
}

fn collect_header_literal_credentials(
    value: &serde_json::Value,
    output: &mut Vec<String>,
) -> Result<(), ()> {
    match value {
        serde_json::Value::String(value) => {
            push_header_value_credentials(value, output);
            Ok(())
        }
        serde_json::Value::Object(values) => values
            .values()
            .try_for_each(|value| collect_header_literal_credentials(value, output)),
        serde_json::Value::Array(values) => values
            .iter()
            .try_for_each(|value| collect_header_literal_credentials(value, output)),
        _ => Err(()),
    }
}

fn collect_custom_header_string_credentials(value: &str, output: &mut Vec<String>) {
    push_nonempty_credential(value, output);
    for line in value.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some((_, header_value)) = line.split_once(':') {
            push_header_value_credentials(header_value, output);
        }
    }
}

// An opaque vendor credential can itself contain strings under unknown keys.
// Collect every leaf for collision checks without exposing or resolving it.
fn collect_opaque_credential_strings(value: &serde_json::Value, output: &mut Vec<String>) {
    match value {
        serde_json::Value::String(value) => push_nonempty_credential(value, output),
        serde_json::Value::Object(values) => values
            .values()
            .for_each(|value| collect_opaque_credential_strings(value, output)),
        serde_json::Value::Array(values) => values
            .iter()
            .for_each(|value| collect_opaque_credential_strings(value, output)),
        _ => {}
    }
}

fn collect_provider_credentials(
    value: &serde_json::Value,
    output: &mut Vec<String>,
) -> Result<(), ()> {
    match value {
        serde_json::Value::Object(object) => {
            for (key, value) in object {
                if is_header_container_key(key) {
                    collect_header_literal_credentials(value, output)?;
                } else if is_custom_header_string_key(key) {
                    match value {
                        serde_json::Value::String(value) => {
                            collect_custom_header_string_credentials(value, output);
                        }
                        _ => collect_header_literal_credentials(value, output)?,
                    }
                } else if ProviderService::is_sensitive_config_key(key) {
                    collect_opaque_credential_strings(value, output);
                } else {
                    collect_provider_credentials(value, output)?;
                }
            }
            Ok(())
        }
        serde_json::Value::Array(values) => values
            .iter()
            .try_for_each(|value| collect_provider_credentials(value, output)),
        _ => Ok(()),
    }
}

fn provider_known_credentials(provider: &Provider) -> Result<Vec<String>, String> {
    let mut credentials = Vec::new();
    collect_provider_credentials(&provider.settings_config, &mut credentials)
        .map_err(|_| PROVIDER_PUBLIC_SUMMARY_UNAVAILABLE.to_string())?;
    if let Some(meta) = &provider.meta {
        if let Some(script) = &meta.usage_script {
            for credential in [
                script.api_key.as_deref(),
                script.access_token.as_deref(),
                script.access_key_id.as_deref(),
                script.secret_access_key.as_deref(),
            ]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            {
                credentials.push(credential.to_string());
            }
        }
        if let Some(overrides) = &meta.local_proxy_request_overrides {
            credentials.extend(
                overrides
                    .headers
                    .values()
                    .map(|value| value.trim())
                    .filter(|value| !value.is_empty())
                    .map(str::to_string),
            );
        }
        if let Ok(meta) = serde_json::to_value(meta) {
            collect_provider_credentials(&meta, &mut credentials)
                .map_err(|_| PROVIDER_PUBLIC_SUMMARY_UNAVAILABLE.to_string())?;
        }
    }
    if let Some(config) = provider
        .settings_config
        .get("config")
        .and_then(|v| v.as_str())
    {
        let config = config
            .parse::<toml::Value>()
            .map_err(|_| PROVIDER_PUBLIC_SUMMARY_UNAVAILABLE.to_string())?;
        let config = serde_json::to_value(config)
            .map_err(|_| PROVIDER_PUBLIC_SUMMARY_UNAVAILABLE.to_string())?;
        collect_provider_credentials(&config, &mut credentials)
            .map_err(|_| PROVIDER_PUBLIC_SUMMARY_UNAVAILABLE.to_string())?;
    }
    Ok(credentials)
}

#[cfg(test)]
fn provider_public_summary(provider: &Provider) -> Result<ProviderPublicSummary, String> {
    let credentials = provider_known_credentials(provider)?;
    project_provider_public_summary(provider, &credentials)
}

fn project_provider_public_summary(
    provider: &Provider,
    credentials: &[String],
) -> Result<ProviderPublicSummary, String> {
    if [provider.id.as_str(), provider.name.as_str()]
        .into_iter()
        .any(|public| {
            let public = public.trim();
            !public.is_empty()
                && credentials
                    .iter()
                    .any(|credential| public.contains(credential))
        })
    {
        return Err(PROVIDER_PUBLIC_SUMMARY_UNAVAILABLE.to_string());
    }
    Ok(ProviderPublicSummary {
        id: provider.id.clone(),
        name: provider.name.clone(),
        connection: provider_public_connection(provider, credentials),
        write_targets: None,
    })
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderQuickSetupRequest {
    name: String,
    base_url: String,
    api_key: String,
    model_id: String,
    #[serde(default)]
    protocol: Option<ApiProtocol>,
    /// Codex 原生能力意图（生图扩展 / WebSocket），仅 codex 目标生效。
    #[serde(default)]
    codex_features: Option<CodexProviderFeatureIntent>,
}

impl std::fmt::Debug for ProviderQuickSetupRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ProviderQuickSetupRequest([REDACTED])")
    }
}

impl ProviderQuickSetupRequest {
    pub(crate) fn from_palette(
        model: &str,
        key: &str,
    ) -> Result<Provider, ProviderQuickSetupCommandError> {
        let mut provider = Self {
            name: "OpenAI API".into(),
            base_url: crate::services::change_plan::palette::BASE_URL.into(),
            api_key: key.into(),
            model_id: model.into(),
            protocol: Some(ApiProtocol::Responses),
            codex_features: Some(CodexProviderFeatureIntent {
                image_extension: Some(false),
                websockets: Some(false),
            }),
        }
        .into_provider(&AppType::Codex)?;
        let route = crate::services::change_plan::palette::ROUTE;
        let config = provider.settings_config["config"].as_str().ok_or_else(|| {
            ProviderQuickSetupCommandError::new(QuickSetupApplyFailureCode::ApplyFailedRolledBack)
        })?;
        provider.settings_config["config"] = serde_json::Value::String(
            config
                .replacen(
                    "model_provider = \"custom\"",
                    &format!("model_provider = \"{route}\""),
                    1,
                )
                .replacen(
                    "[model_providers.custom]",
                    &format!("[model_providers.{route}]"),
                    1,
                ),
        );
        Ok(provider)
    }
    pub(crate) fn into_provider(
        self,
        app_type: &AppType,
    ) -> Result<Provider, ProviderQuickSetupCommandError> {
        let protocol = ApiProtocol::for_target(app_type.as_str(), self.protocol).map_err(|_| {
            ProviderQuickSetupCommandError::new(QuickSetupApplyFailureCode::ApplyFailedRolledBack)
        })?;
        let codex_features = self.codex_features.unwrap_or_default();
        if protocol != ApiProtocol::Responses
            && (codex_features.image_extension == Some(true)
                || codex_features.websockets == Some(true))
        {
            return Err(ProviderQuickSetupCommandError::new(
                QuickSetupApplyFailureCode::ApplyFailedRolledBack,
            ));
        }
        let name = self.name.trim().to_string();
        let base_url = self.base_url.trim().to_string();
        let api_key = self.api_key.trim().to_string();
        let model_id = self.model_id.trim().to_string();
        if name.is_empty()
            || (api_key.is_empty() && *app_type != AppType::Codex)
            || model_id.is_empty()
        {
            return Err(ProviderQuickSetupCommandError::new(
                QuickSetupApplyFailureCode::ApplyFailedRolledBack,
            ));
        }
        let reserved_id = match app_type {
            AppType::Claude => "fyagent-v2-quick-setup-claude",
            AppType::Codex => "fyagent-v2-quick-setup-codex",
            AppType::GrokBuild => "fyagent-v2-quick-setup-grokbuild",
            _ => "",
        };
        if !api_key.is_empty()
            && (name.contains(&api_key)
                || model_id.contains(&api_key)
                || reserved_id.contains(&api_key))
        {
            return Err(ProviderQuickSetupCommandError::new(
                QuickSetupApplyFailureCode::ApplyFailedRolledBack,
            ));
        }
        validate_credential_scope(&base_url, &api_key, protocol).map_err(|_| {
            ProviderQuickSetupCommandError::new(QuickSetupApplyFailureCode::ApplyFailedRolledBack)
        })?;
        let (id, settings_config) = match app_type {
            AppType::Claude => (
                "fyagent-v2-quick-setup-claude",
                serde_json::json!({
                    "env": {
                        "ANTHROPIC_BASE_URL": base_url,
                        "ANTHROPIC_AUTH_TOKEN": api_key,
                        "ANTHROPIC_MODEL": model_id,
                    }
                }),
            ),
            AppType::Codex => {
                let quote = |value: &str| {
                    serde_json::to_string(value).expect("serializing a Rust string cannot fail")
                };
                // 开启内置生图扩展后，请求走本地 `x-openai-actor-authorization`
                // header，不再依赖 OpenAI 官方登录，故 requires_openai_auth=false。
                // 新版 Codex 在 requires_openai_auth=false 时不会读取 auth.json
                // 的 OPENAI_API_KEY，必须把同一把 key 同步到 provider 表的
                // experimental_bearer_token。关闭生图时仍只写 auth.json。
                let image_extension = codex_features.image_extension.unwrap_or(false);
                let websockets = codex_features.websockets.unwrap_or(false);
                let requires_openai_auth = !image_extension;
                let mut config = format!(
                    "model_provider = \"custom\"\nmodel = {}\n\n[model_providers.custom]\nname = {}\nbase_url = {}\nwire_api = {}\nrequires_openai_auth = {}",
                    quote(&model_id),
                    quote(&name),
                    quote(&base_url),
                    quote(protocol.wire_name()),
                    requires_openai_auth,
                );
                if image_extension {
                    let bearer_token = toml_edit::Value::from(api_key.as_str()).to_string();
                    config.push_str(&format!(
                        "\nhttp_headers = {{ \"{}\" = \"{}\" }}\nexperimental_bearer_token = {bearer_token}",
                        crate::codex_config::CODEX_IMAGE_EXTENSION_HEADER,
                        crate::codex_config::CODEX_IMAGE_EXTENSION_VALUE,
                    ));
                }
                if websockets {
                    config.push_str("\nsupports_websockets = true");
                }
                (
                    "fyagent-v2-quick-setup-codex",
                    serde_json::json!({
                        "auth": { "OPENAI_API_KEY": api_key },
                        "config": config,
                    }),
                )
            }
            AppType::GrokBuild => {
                let model_value = toml_edit::Value::from(model_id.as_str()).to_string();
                let name_value = toml_edit::Value::from(name.as_str()).to_string();
                let endpoint_value = toml_edit::Value::from(base_url.as_str()).to_string();
                let api_key_value = toml_edit::Value::from(api_key.as_str()).to_string();
                (
                    "fyagent-v2-quick-setup-grokbuild",
                    serde_json::json!({
                        "config": format!(
                            "[models]\ndefault = {model_value}\n\n[model.{model_value}]\nmodel = {model_value}\nbase_url = {endpoint_value}\nname = {name_value}\napi_key = {api_key_value}\napi_backend = \"{}\"\ncontext_window = {}\n",
                            crate::grok_config::DEFAULT_API_BACKEND,
                            crate::grok_config::DEFAULT_CONTEXT_WINDOW,
                        )
                    }),
                )
            }
            _ => unreachable!("quick setup app allowlist was checked before derivation"),
        };
        let mut provider = Provider::with_id(id.to_string(), name, settings_config, None);
        provider.category = Some("custom".to_string());
        provider.notes = Some("Created by FyAgent V2 quick setup".to_string());
        // 显式生图选择视为已完成迁移，避免 prepare_codex_provider_features_for_save
        // 的默认迁移覆盖用户的一键配置选择。
        if codex_features.image_extension.is_some() || protocol == ApiProtocol::Chat {
            provider
                .meta
                .get_or_insert_with(ProviderMeta::default)
                .image_extension_configured = Some(true);
        }
        Ok(provider)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderQuickSetupCommandError {
    code: QuickSetupApplyFailureCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt: Option<Box<TargetReceipt>>,
}

impl ProviderQuickSetupCommandError {
    fn new(code: QuickSetupApplyFailureCode) -> Self {
        Self {
            code,
            receipt: None,
        }
    }

    fn with_receipt(receipt: TargetReceipt) -> Self {
        let code = if matches!(receipt.outcome, Outcome::Unknown | Outcome::RollbackFailed) {
            QuickSetupApplyFailureCode::RollbackPartialStateUnknown
        } else {
            QuickSetupApplyFailureCode::ApplyFailedRolledBack
        };
        Self {
            code,
            receipt: Some(Box::new(receipt)),
        }
    }
}

// 常量定义
const TEMPLATE_TYPE_GITHUB_COPILOT: &str = "github_copilot";
const TEMPLATE_TYPE_TOKEN_PLAN: &str = "token_plan";
const TEMPLATE_TYPE_BALANCE: &str = "balance";
const TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION: &str = "official_subscription";
const COPILOT_UNIT_PREMIUM: &str = "requests";

fn provider_mutation_warning_codes(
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

/// 获取所有供应商
#[tauri::command]
pub fn get_providers(
    state: State<'_, AppState>,
    app: String,
) -> Result<IndexMap<String, Provider>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::list(state.inner(), app_type).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_current_provider(state: State<'_, AppState>, app: String) -> Result<String, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::current(state.inner(), app_type).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_provider_summary(
    app_handle: tauri::AppHandle,
    app: String,
) -> Result<ProviderPublicSummaryResult, String> {
    let app_type = parse_provider_draft_app(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "Provider public summary is unavailable".to_string())?;
        let _guard =
            futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
        let all = state
            .db
            .get_all_providers(app_type.as_str())
            .map_err(|_| "Provider public summary is unavailable".to_string())?;
        let current_id = ProviderService::current(state.inner(), app_type.clone())
            .map_err(|_| "Provider public summary is unavailable".to_string())?;
        build_provider_public_summary_result(&app_type, all, current_id)
    })
    .await
    .map_err(|_| "Provider public summary is unavailable".to_string())?
}

fn build_provider_public_summary_result(
    app_type: &AppType,
    all: IndexMap<String, Provider>,
    current_id: String,
) -> Result<ProviderPublicSummaryResult, String> {
    let mut providers = IndexMap::new();
    let mut known_credentials = Vec::new();
    let mut targets_unreadable = false;
    for (key, provider) in all {
        let credentials = provider_known_credentials(&provider)?;
        let mut summary = project_provider_public_summary(&provider, &credentials)?;
        known_credentials.extend(credentials);
        summary.connection = summary.connection.filter(|connection| {
            ApiProtocol::for_target(app_type.as_str(), Some(connection.protocol)).is_ok()
        });
        summary.write_targets = Some(
            ProviderService::source_write_targets(app_type, &provider).unwrap_or_else(|_| {
                targets_unreadable = true;
                Vec::new()
            }),
        );
        if key != summary.id {
            return Err(PROVIDER_PUBLIC_SUMMARY_UNAVAILABLE.to_string());
        }
        providers.insert(key, summary);
    }
    if !current_id.is_empty() && !providers.contains_key(&current_id) {
        return Err(PROVIDER_PUBLIC_SUMMARY_UNAVAILABLE.to_string());
    }
    let write_targets = ProviderService::quick_setup_write_targets(app_type).unwrap_or_else(|_| {
        targets_unreadable = true;
        Vec::new()
    });
    let mut live = if targets_unreadable {
        ProviderLiveSummary::unreadable(app_type, None)
    } else {
        live_summary::observe(app_type, &write_targets, &known_credentials)
    };
    let (recovery_revision, recovery_paths) = live.recovery.take().unzip();
    Ok(ProviderPublicSummaryResult {
        providers,
        current_id,
        write_targets,
        recovery_revision,
        recovery_paths,
        live,
    })
}

fn provider_command_error(app: &str, error: AppError) -> String {
    if app != "codex" {
        return error.to_string();
    }
    if let AppError::Message(code) = &error {
        if matches!(
            code.as_str(),
            "provider_secret_invalid"
                | "provider_secret_locked"
                | "provider_secret_denied"
                | "provider_secret_missing"
                | "provider_secret_unavailable"
                | "provider_secret_operation_failed"
                | "provider_secret_revoked"
                | "provider_secret_persistence_failed"
                | "provider_secret_recovery_required"
        ) {
            return code.clone();
        }
    }
    "provider_operation_failed".into()
}

#[tauri::command]
pub fn add_provider(
    state: State<'_, AppState>,
    app: String,
    provider: Provider,
    #[allow(non_snake_case)] addToLive: Option<bool>,
) -> Result<bool, String> {
    add_provider_with_result(state, app, provider, addToLive).map(|receipt| receipt.value)
}

/// Compatible mutation envelope for clients that coordinate a Codex Desktop
/// restart. The original `add_provider` command intentionally keeps its bool
/// return type for existing renderer versions.
#[tauri::command]
pub fn add_provider_with_result(
    state: State<'_, AppState>,
    app: String,
    provider: Provider,
    #[allow(non_snake_case)] addToLive: Option<bool>,
) -> Result<ProviderMutationResult<bool>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let provider_id = provider.id.clone();
    let warning_fallback = provider.clone();
    let warning_app_type = app_type.clone();
    let mutation_app_type = app_type.clone();
    let mut result = ProviderService::tracked_mutation(
        state.inner(),
        app_type,
        crate::services::provider::snapshot::Mutation::Add {
            provider: &warning_fallback,
            live: addToLive.unwrap_or(true),
        },
        || {
            ProviderService::add_for_tracked_mutation(
                state.inner(),
                mutation_app_type,
                provider,
                addToLive.unwrap_or(true),
            )
        },
    )
    .map_err(|e| provider_command_error(&app, e))?;
    let saved_provider = state
        .db
        .get_provider_by_id(&provider_id, warning_app_type.as_str())
        .ok()
        .flatten()
        .unwrap_or(warning_fallback);
    result.warning_codes =
        provider_mutation_warning_codes(state.inner(), &warning_app_type, &saved_provider);
    Ok(result)
}

pub use crate::services::provider::{
    BindManagedProxyError, BindManagedProxyRequest, BindManagedProxyResult,
    BindOpenCodeManagedProxyRequest, BindXaiManagedError, BindXaiManagedRequest,
    BindXaiManagedResult,
};

/// Generalized proxy-purpose binding. Native account projection remains a
/// separate explicitly confirmed Managed Auth action.
#[tauri::command(rename_all = "camelCase")]
pub async fn bind_managed_proxy_provider(
    request: BindManagedProxyRequest,
    app_handle: tauri::AppHandle,
    auth_state: State<'_, crate::commands::ManagedAuthState>,
) -> Result<BindManagedProxyResult, BindManagedProxyError> {
    let auth = auth_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(BindManagedProxyError::ApplyFailedRolledBack)?;
        ProviderService::bind_managed_proxy(state.inner(), auth.as_ref(), request)
    })
    .await
    .map_err(|_| BindManagedProxyError::RollbackPartialStateUnknown)?
}

/// OpenCode has a dedicated revisioned writer; generic quick setup stays closed.
#[tauri::command(rename_all = "camelCase")]
pub async fn bind_opencode_managed_proxy(
    request: BindOpenCodeManagedProxyRequest,
    app_handle: tauri::AppHandle,
    auth_state: State<'_, crate::commands::ManagedAuthState>,
) -> Result<BindManagedProxyResult, BindManagedProxyError> {
    let auth = auth_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(BindManagedProxyError::ApplyFailedRolledBack)?;
        ProviderService::bind_opencode_managed_proxy(state.inner(), auth.as_ref(), request)
    })
    .await
    .map_err(|_| BindManagedProxyError::RollbackPartialStateUnknown)?
}

/// Bind an explicitly selected vault account. All credential and Provider
/// orchestration stays in the existing native service owners.
#[tauri::command(rename_all = "camelCase")]
pub async fn bind_xai_managed_provider(
    request: BindXaiManagedRequest,
    app_handle: tauri::AppHandle,
    auth_state: State<'_, crate::commands::ManagedAuthState>,
) -> Result<BindXaiManagedResult, BindXaiManagedError> {
    let auth = auth_state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or(BindXaiManagedError::ApplyFailedRolledBack)?;
        ProviderService::bind_xai_managed(state.inner(), auth.as_ref(), request)
    })
    .await
    .map_err(|_| BindXaiManagedError::RollbackPartialStateUnknown)?
}

fn parse_provider_draft_app(app: &str) -> Result<AppType, String> {
    let app_type = AppType::from_str(app).map_err(|e| e.to_string())?;
    if !matches!(
        app_type,
        AppType::Claude | AppType::Codex | AppType::GrokBuild
    ) {
        return Err("Provider quick setup supports only claude, codex, or grokbuild".to_string());
    }
    Ok(app_type)
}

#[tauri::command]
pub async fn preview_batch_provider_setup(
    app_handle: tauri::AppHandle,
    request: crate::services::provider::BatchProviderPreviewRequest,
) -> Result<crate::services::provider::BatchPreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态尚未就绪".to_string())?;
        crate::services::provider::batch_setup::issue_preview(state.inner(), request)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn apply_batch_provider_setup(
    app_handle: tauri::AppHandle,
    request: crate::services::provider::BatchProviderApplyRequest,
    write: Option<WriteRequest>,
) -> Result<crate::services::provider::BatchProviderApplyResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态尚未就绪".to_string())?;
        if write
            .as_ref()
            .is_some_and(|w| w.expected_revision != "unversioned")
        {
            return Err("invalid_request".to_owned());
        }
        let preview_id = write.as_ref().map_or("", |w| w.preview_id.as_str());
        if preview_id.is_empty() {
            return crate::services::provider::batch_setup::apply_preview(
                state.inner(),
                request,
                "",
            );
        }
        let native = zeroize::Zeroizing::new(
            serde_json::to_vec(&(&request.api_key, &request.targets))
                .map_err(|_| "invalid_request".to_owned())?,
        );
        execute_once(write.as_ref(), "batch", native.as_slice(), || {
            crate::services::provider::batch_setup::apply_preview(
                state.inner(),
                request,
                preview_id,
            )
        })
        .map_err(|failure| failure.reason.to_owned())?
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_model_health_overview(
    app_handle: tauri::AppHandle,
) -> Result<crate::services::provider::ModelHealthOverview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态尚未就绪".to_string())?;
        crate::services::provider::get_model_health_overview(state.inner())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn preview_clone_model_config(
    app_handle: tauri::AppHandle,
    request: crate::services::provider::CloneModelConfigRequest,
) -> Result<crate::services::provider::BatchPreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态尚未就绪".to_string())?;
        crate::services::provider::preview_clone_model_config(state.inner(), request)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn apply_clone_model_config(
    app_handle: tauri::AppHandle,
    request: crate::services::provider::CloneModelConfigRequest,
    preview_id: String,
) -> Result<crate::services::provider::BatchProviderApplyResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态尚未就绪".to_string())?;
        crate::services::provider::apply_clone_model_config(state.inner(), request, &preview_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn preview_api_key_rotation(
    app_handle: tauri::AppHandle,
    request: crate::services::provider::ApiKeyRotationPreviewRequest,
) -> Result<crate::services::provider::BatchProviderPreviewResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态尚未就绪".to_string())?;
        crate::services::provider::preview_api_key_rotation(state.inner(), request)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn apply_api_key_rotation(
    app_handle: tauri::AppHandle,
    request: crate::services::provider::ApiKeyRotationApplyRequest,
) -> Result<crate::services::provider::BatchProviderApplyResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态尚未就绪".to_string())?;
        crate::services::provider::apply_api_key_rotation(state.inner(), request)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn list_custom_gateway_templates(
    app_handle: tauri::AppHandle,
) -> Result<Vec<crate::services::provider::CustomGatewayTemplate>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态尚未就绪".to_string())?;
        crate::services::provider::list_custom_gateway_templates(state.db.as_ref())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_custom_gateway_template(
    app_handle: tauri::AppHandle,
    request: crate::services::provider::SaveCustomGatewayTemplateRequest,
) -> Result<crate::services::provider::CustomGatewayTemplate, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态尚未就绪".to_string())?;
        crate::services::provider::save_custom_gateway_template(state.db.as_ref(), request)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn delete_custom_gateway_template(
    app_handle: tauri::AppHandle,
    id: String,
) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态尚未就绪".to_string())?;
        crate::services::provider::delete_custom_gateway_template(state.db.as_ref(), &id)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Claude-specific read-only consent; secrets and file authority stay native.
#[tauri::command]
pub async fn preview_claude_quick_setup(
    app_handle: tauri::AppHandle,
    request: ProviderQuickSetupRequest,
) -> Result<crate::services::provider::ClaudeQuickSetupPreview, ProviderQuickSetupCommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or_else(|| {
            ProviderQuickSetupCommandError::new(QuickSetupApplyFailureCode::ApplyFailedRolledBack)
        })?;
        let provider = request.into_provider(&AppType::Claude)?;
        ProviderService::preview_claude_quick_setup(state.inner(), provider).map_err(|_| {
            ProviderQuickSetupCommandError::new(QuickSetupApplyFailureCode::ApplyFailedRolledBack)
        })
    })
    .await
    .map_err(|_| {
        ProviderQuickSetupCommandError::new(QuickSetupApplyFailureCode::ApplyFailedRolledBack)
    })?
}

#[tauri::command]
pub async fn apply_claude_quick_setup_preview(
    app_handle: tauri::AppHandle,
    request: crate::services::provider::ClaudeQuickSetupApplyRequest,
) -> crate::services::provider::ClaudeQuickSetupOutcome {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app_handle.try_state::<AppState>() else {
            return crate::services::provider::ClaudeQuickSetupOutcome::unknown();
        };
        ProviderService::apply_claude_quick_setup_preview(state.inner(), request)
    })
    .await
    .unwrap_or_else(|_| crate::services::provider::ClaudeQuickSetupOutcome::unknown())
}

/// Atomically store and activate a bounded Claude/Codex quick-setup Provider.
#[tauri::command]
pub async fn apply_provider_quick_setup_with_result(
    app_handle: tauri::AppHandle,
    app: String,
    request: ProviderQuickSetupRequest,
    write: Option<WriteRequest>,
) -> Result<WithReceipt<ProviderMutationResult<SwitchResult>>, ProviderQuickSetupCommandError> {
    let app_type = parse_provider_draft_app(&app).map_err(|_| {
        ProviderQuickSetupCommandError::with_receipt(TargetReceipt::failure(
            "provider",
            Stage::PathPolicy,
            "invalid_request",
            Outcome::NotWritten,
        ))
    })?;
    let target = match app_type {
        AppType::Codex => "codex",
        AppType::GrokBuild => "grokbuild",
        _ => "provider",
    };
    let invalid = move || {
        ProviderQuickSetupCommandError::with_receipt(TargetReceipt::failure(
            target,
            Stage::PathPolicy,
            "invalid_request",
            Outcome::NotWritten,
        ))
    };
    if app_type == AppType::Claude
        || write
            .as_ref()
            .is_some_and(|w| w.expected_revision != "unversioned" || w.preview_id != w.operation_id)
    {
        return Err(invalid());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle.try_state::<AppState>().ok_or_else(|| {
            ProviderQuickSetupCommandError::with_receipt(TargetReceipt::failure(
                target,
                Stage::Lock,
                "lock_unavailable",
                Outcome::NotWritten,
            ))
        })?;
        let native = zeroize::Zeroizing::new(
            serde_json::to_vec(&(
                &request.name,
                &request.base_url,
                &request.api_key,
                &request.model_id,
                &request.protocol,
                &request.codex_features,
            ))
            .map_err(|_| invalid())?,
        );
        execute_once(write.as_ref(), target, native.as_slice(), || {
            let provider = request.into_provider(&app_type).map_err(|_| invalid())?;
            let value =
                ProviderService::apply_legacy_quick_setup(state.inner(), app_type, provider)
                    .map_err(|failure| {
                        ProviderQuickSetupCommandError::with_receipt(failure.receipt(target))
                    })?;
            let receipt = TargetReceipt::confirmed(target, value.snapshot_id.clone());
            Ok(WithReceipt { value, receipt })
        })
        .map_err(ProviderQuickSetupCommandError::with_receipt)?
    })
    .await
    .map_err(|_| {
        ProviderQuickSetupCommandError::with_receipt(TargetReceipt::failure(
            target,
            Stage::Readback,
            "worker_failed",
            Outcome::Unknown,
        ))
    })?
}

#[tauri::command]
pub fn update_provider(
    state: State<'_, AppState>,
    app: String,
    provider: Provider,
    #[allow(non_snake_case)] originalId: Option<String>,
) -> Result<bool, String> {
    update_provider_with_result(state, app, provider, originalId).map(|receipt| receipt.value)
}

#[tauri::command]
pub fn update_provider_with_result(
    state: State<'_, AppState>,
    app: String,
    provider: Provider,
    #[allow(non_snake_case)] originalId: Option<String>,
) -> Result<ProviderMutationResult<bool>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let provider_id = provider.id.clone();
    let warning_fallback = provider.clone();
    let warning_app_type = app_type.clone();
    let mutation_app_type = app_type.clone();
    let mut result = ProviderService::tracked_mutation(
        state.inner(),
        app_type,
        crate::services::provider::snapshot::Mutation::Update {
            provider: &warning_fallback,
            original: originalId.as_deref(),
        },
        || {
            ProviderService::update_for_tracked_mutation(
                state.inner(),
                mutation_app_type,
                originalId.as_deref(),
                provider,
            )
        },
    )
    .map_err(|e| provider_command_error(&app, e))?;
    let saved_provider = state
        .db
        .get_provider_by_id(&provider_id, warning_app_type.as_str())
        .ok()
        .flatten()
        .unwrap_or(warning_fallback);
    result.warning_codes =
        provider_mutation_warning_codes(state.inner(), &warning_app_type, &saved_provider);
    Ok(result)
}

#[tauri::command]
pub fn delete_provider(
    state: State<'_, AppState>,
    app: String,
    id: String,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::delete(state.inner(), app_type, &id)
        .map(|_| true)
        .map_err(|e| provider_command_error(&app, e))
}

#[tauri::command]
pub fn delete_provider_with_result(
    state: State<'_, AppState>,
    app: String,
    id: String,
) -> Result<ProviderMutationResult<bool>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let mutation_app_type = app_type.clone();
    ProviderService::with_live_config_result(app_type, || {
        ProviderService::delete(state.inner(), mutation_app_type, &id).map(|_| true)
    })
    .map_err(|e| provider_command_error(&app, e))
}

/// Analyze a form-only Codex provider draft. This command never writes the
/// database or `~/.codex/config.toml`.
#[tauri::command]
pub fn analyze_codex_provider_features(
    app: String,
    provider: Provider,
    #[allow(non_snake_case)] isNew: Option<bool>,
) -> Result<crate::codex_config::CodexProviderFeatureState, String> {
    require_codex_feature_app(&app)?;
    Ok(crate::codex_config::analyze_codex_provider_features(
        &provider,
        isNew.unwrap_or(false),
    ))
}

/// Apply a non-destructive feature patch to a form-only Codex TOML draft.
/// The caller must include the returned `tomlText` in a normal provider save;
/// no user file is written by this command.
#[tauri::command]
pub fn patch_codex_provider_features(
    app: String,
    provider: Provider,
    intent: crate::codex_config::CodexProviderFeatureIntent,
    #[allow(non_snake_case)] isNew: Option<bool>,
) -> Result<crate::codex_config::CodexProviderFeaturePatchResult, String> {
    require_codex_feature_app(&app)?;
    crate::codex_config::patch_codex_provider_features(&provider, &intent, isNew.unwrap_or(false))
        .map_err(|error| error.to_string())
}

fn require_codex_feature_app(app: &str) -> Result<(), String> {
    let app_type = AppType::from_str(app).map_err(|error| error.to_string())?;
    if matches!(app_type, AppType::Codex) {
        Ok(())
    } else {
        Err("Codex 原生能力仅适用于 Codex 应用".to_owned())
    }
}

#[tauri::command]
pub fn remove_provider_from_live_config(
    state: tauri::State<'_, AppState>,
    app: String,
    id: String,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::remove_from_live_config(state.inner(), app_type, &id)
        .map(|_| true)
        .map_err(|e| e.to_string())
}

fn switch_provider_internal(
    state: &AppState,
    app_type: AppType,
    id: &str,
) -> Result<SwitchResult, AppError> {
    ProviderService::switch(state, app_type, id)
}

#[cfg_attr(not(feature = "test-hooks"), doc(hidden))]
pub fn switch_provider_test_hook(
    state: &AppState,
    app_type: AppType,
    id: &str,
) -> Result<SwitchResult, AppError> {
    switch_provider_internal(state, app_type, id)
}

#[tauri::command]
pub async fn switch_provider(
    app_handle: tauri::AppHandle,
    app: String,
    id: String,
) -> Result<SwitchResult, String> {
    switch_provider_with_result(app_handle, app, id)
        .await
        .map(|receipt| receipt.value)
}

#[tauri::command]
pub async fn switch_provider_with_result(
    app_handle: tauri::AppHandle,
    app: String,
    id: String,
) -> Result<ProviderMutationResult<SwitchResult>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app_handle
            .try_state::<AppState>()
            .ok_or_else(|| "应用状态不可用".to_string())?;
        ProviderService::switch_tracked(state.inner(), app_type, &id)
            .map_err(|error| provider_command_error(&app, error))
    })
    .await
    .map_err(|e| format!("供应商切换任务执行失败: {e}"))?
}

fn import_default_config_internal(
    state: &AppState,
    app_type: AppType,
    warnings: &mut Vec<String>,
) -> Result<bool, AppError> {
    // Keep the eligibility checks, live read, Provider/current writes, and
    // command-only post-processing in one per-app critical section. Calling
    // the public service wrapper below would acquire this same lock again.
    let _guard = ProviderService::lock_provider_mutation(state, &app_type);
    if matches!(app_type, AppType::GrokBuild) {
        // 官方登录态（live 语法合法且无自定义模型表）+ 用户手动导入：
        // 导入的正确结果是让 Grok Official 成为当前供应商，而非报错。
        // 只挂在命令层 = 只有手动动作可达；启动自动导入走 service 层、
        // 官方态照旧报错静默跳过，删掉的官方条目不会被重启复活
        //（全项目惯例：启动自动导入只产出 default，从不产出官方条目）。
        if let Ok(settings) = crate::grok_config::read_grok_live_settings() {
            let config = settings
                .get("config")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            if crate::grok_config::is_official_live_config(config) {
                state.db.ensure_official_seed_by_id(
                    crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID,
                    AppType::GrokBuild,
                )?;
                state.db.set_current_provider(
                    app_type.as_str(),
                    crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID,
                )?;
                crate::settings::set_current_provider(
                    &app_type,
                    Some(crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID),
                )?;
                return Ok(true);
            }
        }

        // Safety net: 与 claude-desktop 导入同语义 —— 用户主动点导入是"重新
        // 整理该表"的隐式信号，把官方入口补回来。覆盖导入必然失败的场景
        //（live 文件缺失 / TOML 语法错误 / 残缺的自定义配置），避免
        // "报错 + 空列表"死胡同。失败只 warn，不影响导入主流程。
        if let Err(e) = state.db.ensure_official_seed_by_id(
            crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID,
            AppType::GrokBuild,
        ) {
            log::warn!("Failed to ensure grokbuild-official seed during import: {e}");
        }
    }

    let imported = ProviderService::import_default_config_with_lock_held(state, app_type.clone())?;

    if imported {
        finish_manual_import(state, app_type, warnings);
    }

    Ok(imported)
}

// The provider import is already committed. Report post-processing failures
// separately and never migrate against an unsaved snippet.
fn finish_manual_import(state: &AppState, app_type: AppType, warnings: &mut Vec<String>) {
    let result = (|| {
        let extract = state
            .db
            .should_auto_extract_config_snippet(app_type.as_str())
            .map_err(|_| "common_config_check_failed")?;
        if extract {
            let snippet = ProviderService::extract_common_config_snippet(state, app_type.clone())
                .map_err(|_| "common_config_extract_failed")?;
            if !snippet.is_empty() && snippet != "{}" {
                state
                    .db
                    .save_extracted_config_snippet(app_type.as_str(), &snippet)
                    .map_err(|_| "common_config_save_failed")?;
            }
        }
        ProviderService::migrate_legacy_common_config_usage_if_needed(state, app_type)
            .map_err(|_| "common_config_migration_failed")
    })();
    if let Err(code) = result {
        log::warn!("{code}");
        warnings.push(code.to_string());
    }
}

#[cfg_attr(not(feature = "test-hooks"), doc(hidden))]
pub fn import_default_config_test_hook(
    state: &AppState,
    app_type: AppType,
) -> Result<bool, AppError> {
    let mut warnings = Vec::new();
    let imported = import_default_config_internal(state, app_type, &mut warnings)?;
    if !warnings.is_empty() {
        return Err(AppError::Message(format!(
            "主导入已完成且不会回滚，但公共配置后处理（提取检查/提取/保存/迁移）失败: {}",
            warnings.join(", ")
        )));
    }
    Ok(imported)
}

#[tauri::command]
pub fn import_default_config(state: State<'_, AppState>, app: String) -> Result<bool, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    import_default_config_test_hook(state.inner(), app_type).map_err(Into::into)
}

#[tauri::command]
pub fn import_default_config_with_result(
    state: State<'_, AppState>,
    app: String,
) -> Result<ProviderMutationResult<bool>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    import_default_config_with_result_test_hook(state.inner(), app_type)
        .map_err(|error| error.to_string())
}

#[cfg_attr(not(feature = "test-hooks"), doc(hidden))]
pub fn import_default_config_with_result_test_hook(
    state: &AppState,
    app_type: AppType,
) -> Result<ProviderMutationResult<bool>, AppError> {
    let mutation_app_type = app_type.clone();
    let mut warnings = Vec::new();
    let mut result = ProviderService::with_live_config_result(app_type, || {
        import_default_config_internal(state, mutation_app_type, &mut warnings)
    })?;
    result.warning_codes = warnings;
    Ok(result)
}

#[tauri::command]
pub async fn get_claude_desktop_status(
    state: State<'_, AppState>,
) -> Result<crate::claude_desktop_config::ClaudeDesktopStatus, String> {
    let proxy_running = state.proxy_service.is_running().await;
    crate::claude_desktop_config::get_status(state.db.as_ref(), proxy_running)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_claude_desktop_default_routes(
) -> Vec<crate::claude_desktop_config::ClaudeDesktopDefaultRoute> {
    crate::claude_desktop_config::default_proxy_routes()
}

#[tauri::command]
pub fn import_claude_desktop_providers_from_claude(
    state: State<'_, AppState>,
) -> Result<usize, String> {
    let claude_providers = state
        .db
        .get_all_providers(AppType::Claude.as_str())
        .map_err(|e| e.to_string())?;
    let existing_ids = state
        .db
        .get_provider_ids(AppType::ClaudeDesktop.as_str())
        .map_err(|e| e.to_string())?;

    let mut imported = 0usize;
    for provider in claude_providers.values() {
        if existing_ids.contains(&provider.id) {
            continue;
        }

        let mut desktop_provider = provider.clone();
        desktop_provider.in_failover_queue = false;
        let meta = desktop_provider.meta.get_or_insert_with(Default::default);

        if crate::claude_desktop_config::is_compatible_direct_provider(provider)
            && claude_provider_models_are_claude_safe(provider)
        {
            meta.claude_desktop_mode = Some(ClaudeDesktopMode::Direct);
        } else if let Some(routes) = suggested_claude_desktop_routes(provider) {
            meta.claude_desktop_mode = Some(ClaudeDesktopMode::Proxy);
            meta.claude_desktop_model_routes = routes;
        } else {
            continue;
        }

        state
            .db
            .save_provider(AppType::ClaudeDesktop.as_str(), &desktop_provider)
            .map_err(|e| e.to_string())?;
        imported += 1;
    }

    // Safety net: 用户可能手动删除过 claude-desktop-official seed。
    // 用户主动点 import 是"重新整理 ClaudeDesktop 表"的隐式信号，把官方入口补回来。
    // 失败只 warn，不影响 imported 主流程；imported 计数语义保持纯净。
    if let Err(e) = state.db.ensure_official_seed_by_id(
        crate::database::CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID,
        AppType::ClaudeDesktop,
    ) {
        log::warn!("Failed to ensure claude-desktop-official seed during import: {e}");
    }

    Ok(imported)
}

#[tauri::command]
pub fn ensure_claude_desktop_official_provider(state: State<'_, AppState>) -> Result<bool, String> {
    state
        .db
        .ensure_official_seed_by_id(
            crate::database::CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID,
            AppType::ClaudeDesktop,
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn ensure_codex_official_provider(state: State<'_, AppState>) -> Result<bool, String> {
    state
        .db
        .ensure_official_seed_by_id(crate::database::CODEX_OFFICIAL_PROVIDER_ID, AppType::Codex)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn ensure_grokbuild_official_provider(state: State<'_, AppState>) -> Result<bool, String> {
    state
        .db
        .ensure_official_seed_by_id(
            crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID,
            AppType::GrokBuild,
        )
        .map_err(|e| e.to_string())
}

fn claude_provider_models_are_claude_safe(provider: &Provider) -> bool {
    let Some(env) = provider
        .settings_config
        .get("env")
        .and_then(|value| value.as_object())
    else {
        return true;
    };

    [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
    ]
    .into_iter()
    .filter_map(|key| env.get(key).and_then(|value| value.as_str()))
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .all(crate::claude_desktop_config::is_claude_safe_model_id)
}

pub(crate) fn suggested_claude_desktop_routes(
    provider: &Provider,
) -> Option<std::collections::HashMap<String, crate::provider::ClaudeDesktopModelRoute>> {
    let env = provider
        .settings_config
        .get("env")
        .and_then(|value| value.as_object())?;
    let mut routes = std::collections::HashMap::new();
    let supports_1m_default = !matches!(
        provider
            .meta
            .as_ref()
            .and_then(|meta| meta.provider_type.as_deref()),
        Some("github_copilot") | Some("codex_oauth") | Some("xai_oauth")
    );

    fn add_route(
        routes: &mut std::collections::HashMap<String, crate::provider::ClaudeDesktopModelRoute>,
        env: &serde_json::Map<String, serde_json::Value>,
        route_key: &str,
        env_key: &str,
        supports_1m_default: bool,
    ) {
        let Some(raw_model) = env
            .get(env_key)
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return;
        };

        // Claude 端 env 值可能带 [1M] 后缀；Claude Desktop schema 不接受后缀，
        // 改用 supports1m 字段表达 1M 能力。在 import 边界做单向翻译。
        let marker = crate::claude_desktop_config::ONE_M_CONTEXT_MARKER.as_bytes();
        let raw_bytes = raw_model.as_bytes();
        let has_1m_marker = raw_bytes.len() >= marker.len()
            && raw_bytes[raw_bytes.len() - marker.len()..].eq_ignore_ascii_case(marker);
        let stripped_model: &str = if has_1m_marker {
            raw_model[..raw_model.len() - marker.len()].trim_end()
        } else {
            raw_model
        };
        if stripped_model.is_empty() {
            return;
        }
        let effective_supports_1m = supports_1m_default || has_1m_marker;
        let explicit_label_override = env
            .get(&format!("{env_key}_NAME"))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let label_override = explicit_label_override.clone().or_else(|| {
            (!crate::claude_desktop_config::is_claude_safe_model_id(stripped_model))
                .then(|| stripped_model.to_string())
        });

        // 何时覆盖既有 label_override：原本为空 / 这次来的是 explicit _NAME /
        // 既有值只是 stripped_model 派生的占位（被 explicit 或更具体的值挤掉）。
        let should_overwrite = |existing: Option<&str>| {
            existing.is_none()
                || explicit_label_override.is_some()
                || existing == Some(stripped_model)
        };

        let merge_into = |existing: &mut crate::provider::ClaudeDesktopModelRoute| {
            let merged = existing.supports_1m.unwrap_or(false) || effective_supports_1m;
            existing.supports_1m = Some(merged);
            if should_overwrite(existing.label_override.as_deref()) {
                existing.label_override = label_override.clone();
            }
        };

        if let Some(existing) = routes
            .values_mut()
            .find(|existing| existing.model == stripped_model)
        {
            merge_into(existing);
            return;
        }

        routes
            .entry(route_key.to_string())
            .and_modify(merge_into)
            .or_insert_with(|| crate::provider::ClaudeDesktopModelRoute {
                model: stripped_model.to_string(),
                label_override,
                supports_1m: Some(effective_supports_1m),
            });
    }

    for spec in crate::claude_desktop_config::DEFAULT_PROXY_ROUTES {
        add_route(
            &mut routes,
            env,
            spec.route_id,
            spec.env_key,
            supports_1m_default,
        );
    }

    // 三个 default env_key 全空时用 ANTHROPIC_MODEL 派生兜底路由。
    if routes.is_empty() {
        let primary_route = crate::claude_desktop_config::DEFAULT_PROXY_ROUTES[0].route_id;
        add_route(
            &mut routes,
            env,
            primary_route,
            "ANTHROPIC_MODEL",
            supports_1m_default,
        );
    }

    (!routes.is_empty()).then_some(routes)
}

#[allow(non_snake_case)]
#[tauri::command]
pub async fn queryProviderUsage(
    app_handle: tauri::AppHandle,
    state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    xai_state: State<'_, XaiOAuthState>,
    #[allow(non_snake_case)] providerId: String, // 使用 camelCase 匹配前端
    app: String,
) -> Result<crate::provider::UsageResult, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    // inner 可能以两种形式失败：
    //   1) 返回 Ok(UsageResult { success: false, .. }) —— 确定性失败（401、脚本
    //      报错、未知供应商等）。写进 UsageCache 并刷新托盘，让
    //      format_script_summary 的 success 守卫生效、suffix 自然消失。
    //   2) 返回 Err(String) —— 瞬时传输失败（网络/超时）及 DB/Copilot fetch 等。
    //      不写失败快照、不 emit：保留上一份托盘快照，与前端 react-query reject
    //      保留上次 data 的语义一致；否则失败快照会经 useUsageCacheBridge 盲写
    //      回 query 缓存，抹掉 reject 本该保留的旧值。
    let inner = query_provider_usage_inner(
        &state,
        &copilot_state,
        &xai_state,
        app_type.clone(),
        &providerId,
    )
    .await;
    if let Ok(snapshot) = &inner {
        let payload = serde_json::json!({
            "kind": "script",
            "appType": app_type.as_str(),
            "providerId": &providerId,
            "data": snapshot,
        });
        if let Err(e) = app_handle.emit("usage-cache-updated", payload) {
            log::error!("emit usage-cache-updated (script) 失败: {e}");
        }
        state
            .usage_cache
            .put_script(app_type, providerId, snapshot.clone());
        crate::tray::schedule_tray_refresh(&app_handle);
    }
    inner
}

/// Resolve `(base_url, api_key)` for native usage queries, delegating to the
/// per-app resolver on `Provider`. Missing provider → empty credentials.
fn resolve_native_credentials(app_type: &AppType, provider: Option<&Provider>) -> (String, String) {
    provider
        .map(|p| p.resolve_usage_credentials(app_type))
        .unwrap_or_default()
}

fn resolve_coding_plan_credentials(
    app_type: &AppType,
    provider: Option<&Provider>,
    usage_script: Option<&crate::provider::UsageScript>,
) -> (String, String) {
    let is_zenmux = usage_script
        .and_then(|s| s.coding_plan_provider.as_deref())
        .map(|provider| provider.eq_ignore_ascii_case("zenmux"))
        .unwrap_or(false);

    if !is_zenmux {
        return resolve_native_credentials(app_type, provider);
    }

    let script_base_url = usage_script
        .and_then(|s| s.base_url.as_deref())
        .unwrap_or("")
        .trim_end_matches('/')
        .to_string();
    let script_api_key = usage_script
        .and_then(|s| s.api_key.as_deref())
        .unwrap_or("")
        .to_string();

    if !script_base_url.is_empty() && !script_api_key.is_empty() {
        return (script_base_url, script_api_key);
    }

    let native = resolve_native_credentials(app_type, provider);
    if !native.0.is_empty() && !native.1.is_empty() {
        native
    } else {
        (script_base_url, script_api_key)
    }
}

async fn query_provider_usage_inner(
    state: &AppState,
    copilot_state: &CopilotAuthState,
    xai_state: &XaiOAuthState,
    app_type: AppType,
    provider_id: &str,
) -> Result<crate::provider::UsageResult, String> {
    // 从数据库读取供应商信息，检查特殊模板类型
    let providers = state
        .db
        .get_all_providers(app_type.as_str())
        .map_err(|e| format!("Failed to get providers: {e}"))?;
    let resolved = providers
        .get(provider_id)
        .map(|provider| {
            crate::services::provider::ProviderCredentials::resolve(
                &state.db,
                app_type.as_str(),
                provider,
            )
        })
        .transpose()
        .map_err(|_| "provider_credentials_unavailable".to_owned())?;
    let provider = resolved.as_ref();
    let usage_script = provider
        .and_then(|p| p.meta.as_ref())
        .and_then(|m| m.usage_script.as_ref());
    let template_type = usage_script
        .and_then(|s| s.template_type.as_deref())
        .unwrap_or("");

    // ── GitHub Copilot 专用路径 ──
    if template_type == TEMPLATE_TYPE_GITHUB_COPILOT {
        let copilot_account_id = provider
            .and_then(|p| p.meta.as_ref())
            .and_then(|m| m.managed_account_id_for(TEMPLATE_TYPE_GITHUB_COPILOT));

        let auth_manager = copilot_state.0.read().await;
        let usage = match copilot_account_id.as_deref() {
            Some(account_id) => auth_manager
                .fetch_usage_for_account(account_id)
                .await
                .map_err(|e| format!("Failed to fetch Copilot usage: {e}"))?,
            None => auth_manager
                .fetch_usage()
                .await
                .map_err(|e| format!("Failed to fetch Copilot usage: {e}"))?,
        };
        let premium = &usage.quota_snapshots.premium_interactions;
        let used = premium.entitlement - premium.remaining;

        return Ok(crate::provider::UsageResult {
            success: true,
            data: Some(vec![crate::provider::UsageData {
                plan_name: Some(usage.copilot_plan),
                remaining: Some(premium.remaining as f64),
                total: Some(premium.entitlement as f64),
                used: Some(used as f64),
                unit: Some(COPILOT_UNIT_PREMIUM.to_string()),
                is_valid: Some(true),
                invalid_message: None,
                extra: Some(format!("Reset: {}", usage.quota_reset_date)),
            }]),
            error: None,
        });
    }

    // ── Coding Plan 专用路径 ──
    if template_type == TEMPLATE_TYPE_TOKEN_PLAN {
        let (base_url, api_key) =
            resolve_coding_plan_credentials(&app_type, provider, usage_script);

        // 火山方舟用账号 AK/SK 签名查询用量（存于 usage_script，与推理 api_key 分离）；
        // 其他供应商为 None，service 层沿用 api_key。
        let access_key_id = usage_script.and_then(|s| s.access_key_id.clone());
        let secret_access_key = usage_script.and_then(|s| s.secret_access_key.clone());
        // 智谱团队版：显式 provider 标识 + 组织/项目 ID（与个人版智谱 base_url 相同，
        // 靠 coding_plan_provider == "zhipu_team" 在 service 层路由）。
        let coding_plan_provider = usage_script.and_then(|s| s.coding_plan_provider.clone());
        let team_organization_id = usage_script.and_then(|s| s.team_organization_id.clone());
        let team_project_id = usage_script.and_then(|s| s.team_project_id.clone());

        let quota = crate::services::coding_plan::get_coding_plan_quota(
            &base_url,
            &api_key,
            access_key_id.as_deref(),
            secret_access_key.as_deref(),
            coding_plan_provider.as_deref(),
            team_organization_id.as_deref(),
            team_project_id.as_deref(),
        )
        .await
        .map_err(|e| format!("Failed to query coding plan: {e}"))?;

        // 将 SubscriptionQuota 转换为 UsageResult
        if !quota.success {
            return Ok(crate::provider::UsageResult {
                success: false,
                data: None,
                error: quota.error,
            });
        }

        // ZenMux 的 tier 携带 USD 额度信息，需要编码为 JSON extra
        let has_usd = quota
            .tiers
            .first()
            .map(|t| t.used_value_usd.is_some())
            .unwrap_or(false);
        let plan_label = quota
            .credential_message
            .as_deref()
            .and_then(|msg| msg.split(' ').next())
            .map(|tier| format!("ZenMux·{}", tier.to_uppercase()));
        let mut first_tier = true;

        let data: Vec<crate::provider::UsageData> = quota
            .tiers
            .iter()
            .map(|tier| {
                let total = 100.0;
                let used = tier.utilization;
                let remaining = total - used;
                let extra = if has_usd {
                    let mut extra_json = serde_json::json!({
                        "resetsAt": tier.resets_at,
                    });
                    if let Some(v) = tier.used_value_usd {
                        extra_json["usedValueUsd"] = serde_json::json!(v);
                    }
                    if let Some(v) = tier.max_value_usd {
                        extra_json["maxValueUsd"] = serde_json::json!(v);
                    }
                    if first_tier {
                        if let Some(ref label) = plan_label {
                            extra_json["planLabel"] = serde_json::json!(label);
                        }
                        first_tier = false;
                    }
                    Some(extra_json.to_string())
                } else {
                    tier.resets_at.clone()
                };
                crate::provider::UsageData {
                    plan_name: Some(tier.name.clone()),
                    remaining: Some(remaining),
                    total: Some(total),
                    used: Some(used),
                    unit: Some("%".to_string()),
                    is_valid: Some(true),
                    invalid_message: None,
                    extra,
                }
            })
            .collect();

        return Ok(crate::provider::UsageResult {
            success: true,
            data: if data.is_empty() { None } else { Some(data) },
            error: None,
        });
    }

    // ── 官方余额查询路径 ──
    if template_type == TEMPLATE_TYPE_BALANCE {
        // 按 app 区分的凭据存储格式提取 Base URL 与 API Key
        let (base_url, api_key) = resolve_native_credentials(&app_type, provider);

        return crate::services::balance::get_balance(&base_url, &api_key)
            .await
            .map_err(|e| format!("Failed to query balance: {e}"));
    }

    // ── 官方订阅额度查询路径 ──
    if template_type == TEMPLATE_TYPE_OFFICIAL_SUBSCRIPTION {
        if !usage_script.map(|s| s.enabled).unwrap_or(false) {
            return Ok(crate::provider::UsageResult {
                success: false,
                data: None,
                error: Some("Usage query is disabled".to_string()),
            });
        }

        // xAI OAuth 托管供应商的额度属绑定的 SuperGrok 账号，而非所在 app 的
        // CLI 凭据（对 codex/claude 而言 CLI 凭据是 ChatGPT/Claude 订阅，跨了
        // 订阅体系，查出来的数字张冠李戴）。
        let quota = if provider.map(Provider::is_xai_oauth).unwrap_or(false) {
            let account_id = provider
                .and_then(|p| p.meta.as_ref())
                .and_then(|m| m.managed_account_id_for("xai_oauth"));
            crate::commands::xai_oauth::query_xai_oauth_quota_for(xai_state, account_id).await?
        } else {
            crate::services::subscription::get_subscription_quota(app_type.as_str())
                .await
                .map_err(|e| format!("Failed to query subscription quota: {e}"))?
        };

        if !quota.success {
            return Ok(crate::provider::UsageResult {
                success: false,
                data: None,
                error: quota.error.or(quota.credential_message),
            });
        }

        let data: Vec<crate::provider::UsageData> = quota
            .tiers
            .iter()
            .map(|tier| crate::provider::UsageData {
                plan_name: Some(tier.name.clone()),
                remaining: Some(100.0 - tier.utilization),
                total: Some(100.0),
                used: Some(tier.utilization),
                unit: Some("%".to_string()),
                is_valid: Some(true),
                invalid_message: None,
                extra: tier.resets_at.clone(),
            })
            .collect();

        return Ok(crate::provider::UsageResult {
            success: true,
            data: if data.is_empty() { None } else { Some(data) },
            error: None,
        });
    }

    // ── 通用 JS 脚本路径 ──
    ProviderService::query_usage(state, app_type, provider_id)
        .await
        .map_err(|e| e.to_string())
}

#[allow(non_snake_case)]
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn testUsageScript(
    state: State<'_, AppState>,
    #[allow(non_snake_case)] providerId: String,
    app: String,
    #[allow(non_snake_case)] scriptCode: String,
    timeout: Option<u64>,
    #[allow(non_snake_case)] apiKey: Option<String>,
    #[allow(non_snake_case)] baseUrl: Option<String>,
    #[allow(non_snake_case)] accessToken: Option<String>,
    #[allow(non_snake_case)] userId: Option<String>,
    #[allow(non_snake_case)] templateType: Option<String>,
) -> Result<crate::provider::UsageResult, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::test_usage_script(
        state.inner(),
        app_type,
        &providerId,
        &scriptCode,
        timeout.unwrap_or(10),
        apiKey.as_deref(),
        baseUrl.as_deref(),
        accessToken.as_deref(),
        userId.as_deref(),
        templateType.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn read_live_provider_settings(app: String) -> Result<serde_json::Value, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    let value = ProviderService::read_live_settings(app_type.clone())
        .map_err(|_| "provider_live_settings_unavailable".to_owned())?;
    if app_type == AppType::Codex {
        let provider = Provider::with_id(String::new(), String::new(), value, None);
        Ok(crate::provider::sanitize_provider_for_export(&provider).settings_config)
    } else {
        Ok(value)
    }
}

#[tauri::command]
pub async fn test_api_endpoints(
    urls: Vec<String>,
    #[allow(non_snake_case)] timeoutSecs: Option<u64>,
) -> Result<Vec<EndpointLatency>, String> {
    SpeedtestService::test_endpoints(urls, timeoutSecs)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_custom_endpoints(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
) -> Result<Vec<crate::settings::CustomEndpoint>, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::get_custom_endpoints(state.inner(), app_type, &providerId)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_custom_endpoint(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
    url: String,
) -> Result<(), String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::add_custom_endpoint(state.inner(), app_type, &providerId, url)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remove_custom_endpoint(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
    url: String,
) -> Result<(), String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::remove_custom_endpoint(state.inner(), app_type, &providerId, url)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_endpoint_last_used(
    state: State<'_, AppState>,
    app: String,
    #[allow(non_snake_case)] providerId: String,
    url: String,
) -> Result<(), String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::update_endpoint_last_used(state.inner(), app_type, &providerId, url)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_providers_sort_order(
    state: State<'_, AppState>,
    app: String,
    updates: Vec<ProviderSortUpdate>,
) -> Result<bool, String> {
    let app_type = AppType::from_str(&app).map_err(|e| e.to_string())?;
    ProviderService::update_sort_order(state.inner(), app_type, updates).map_err(|e| e.to_string())
}

use crate::provider::UniversalProvider;
use std::collections::HashMap;
use tauri::AppHandle;

#[derive(Clone, serde::Serialize)]
pub struct UniversalProviderSyncedEvent {
    pub action: String,
    pub id: String,
}

fn emit_universal_provider_synced(app: &AppHandle, action: &str, id: &str) {
    let _ = app.emit(
        "universal-provider-synced",
        UniversalProviderSyncedEvent {
            action: action.to_string(),
            id: id.to_string(),
        },
    );
}

#[tauri::command]
pub fn get_universal_providers(
    state: State<'_, AppState>,
) -> Result<HashMap<String, UniversalProvider>, String> {
    ProviderService::list_universal(state.inner()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_universal_provider(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<UniversalProvider>, String> {
    ProviderService::get_universal(state.inner(), &id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn upsert_universal_provider(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: UniversalProvider,
) -> Result<bool, String> {
    let id = provider.id.clone();
    let result =
        ProviderService::upsert_universal(state.inner(), provider).map_err(|e| e.to_string())?;

    emit_universal_provider_synced(&app, "upsert", &id);

    Ok(result)
}

#[tauri::command]
pub fn delete_universal_provider(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let result =
        ProviderService::delete_universal(state.inner(), &id).map_err(|e| e.to_string())?;

    emit_universal_provider_synced(&app, "delete", &id);

    Ok(result)
}

#[tauri::command]
pub fn sync_universal_provider(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<bool, String> {
    let result =
        ProviderService::sync_universal_to_apps(state.inner(), &id).map_err(|e| e.to_string())?;

    emit_universal_provider_synced(&app, "sync", &id);

    Ok(result)
}

#[tauri::command]
pub fn import_opencode_providers_from_live(state: State<'_, AppState>) -> Result<usize, String> {
    crate::services::provider::import_opencode_providers_from_live(state.inner())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_opencode_live_provider_ids() -> Result<Vec<String>, String> {
    crate::opencode_config::get_providers()
        .map(|providers| providers.keys().cloned().collect())
        .map_err(|e| e.to_string())
}

// ============================================================================
// OpenClaw 专属命令 → 已迁移至 commands/openclaw.rs
// ============================================================================

#[cfg(test)]
mod provider_draft_command_tests;

#[cfg(test)]
mod import_claude_desktop_tests;

#[cfg(test)]
mod native_query_credentials_tests;
