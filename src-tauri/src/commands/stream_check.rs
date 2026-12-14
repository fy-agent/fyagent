//! 供应商连通性检查命令
//!
//! URL/供应商可达检查不发送模型请求；草稿模型检查则发送真实流式请求，
//! 请求超时最多重试一次。两类检查均不触碰由实际转发流量驱动的故障转移
//! 熔断器。分别由 `services::stream_check` 和 `services::model_probe` 拥有。

use crate::app_config::AppType;
use crate::commands::copilot::CopilotAuthState;
use crate::error::AppError;
use crate::services::model_probe::{self, ModelProbeApp, ModelProbeResult};
use crate::services::stream_check::{
    HealthStatus, StreamCheckConfig, StreamCheckResult, StreamCheckService,
};
use crate::store::AppState;
use std::collections::HashSet;
use tauri::State;

/// 连通性检查（单个供应商）
#[tauri::command]
pub async fn stream_check_provider(
    state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    app_type: AppType,
    provider_id: String,
) -> Result<StreamCheckResult, AppError> {
    let config = state.db.get_stream_check_config()?;
    let providers = state.db.get_all_providers(app_type.as_str())?;
    let provider = providers
        .get(&provider_id)
        .ok_or_else(|| AppError::Message(format!("供应商 {provider_id} 不存在")))?;

    // Copilot 端点是动态的（随 OAuth token 解析），需预先取出 host 再探测；
    // 其余供应商传 None，由服务层从 settings_config 提取 base_url。无需鉴权。
    let base_url_override = resolve_copilot_base_url_override(provider, &copilot_state).await?;
    let result =
        StreamCheckService::check_with_retry(&app_type, provider, &config, base_url_override)
            .await?;

    // 记录日志
    let _ =
        state
            .db
            .save_stream_check_log(&provider_id, &provider.name, app_type.as_str(), &result);

    Ok(result)
}

/// 草稿 URL 连通性检查（不查找已保存供应商，不发送 API Key）。
#[tauri::command(rename_all = "camelCase")]
pub async fn stream_check_url(
    state: State<'_, AppState>,
    base_url: String,
) -> Result<StreamCheckResult, AppError> {
    let config = state.db.get_stream_check_config()?;
    StreamCheckService::check_url(&base_url, &config).await
}

/// 草稿模型连通性检查：固定协议，超时最多重试一次（最多两次请求）。
///
/// 不查找已保存供应商，不触碰故障转移熔断器。错误消息先限长并脱敏当前 API Key；
/// 结果身份、请求次数与取消终态由模型 probe owner 发布。
#[tauri::command(rename_all = "camelCase")]
#[allow(clippy::too_many_arguments)]
pub async fn stream_check_model(
    request_id: String,
    app: ModelProbeApp,
    base_url: String,
    api_key: String,
    model_id: String,
    codex_image_extension: Option<bool>,
    protocol: Option<crate::services::provider_api::ApiProtocol>,
) -> Result<ModelProbeResult, AppError> {
    model_probe::probe_registered(
        &request_id,
        app,
        &base_url,
        &api_key,
        &model_id,
        codex_image_extension.unwrap_or(false),
        protocol,
    )
    .await
}

#[tauri::command(rename_all = "camelCase")]
pub fn stream_check_model_status(
    request_id: String,
) -> Result<model_probe::ModelProbeSnapshot, AppError> {
    model_probe::probe_status(&request_id)
}

#[tauri::command(rename_all = "camelCase")]
pub fn stream_check_model_cancel(
    request_id: String,
) -> Result<model_probe::ModelProbeSnapshot, AppError> {
    model_probe::cancel_probe(&request_id)
}

#[tauri::command]
pub(crate) async fn probe_saved_model(
    request_header_draft: Option<crate::services::provider::headers::HeaderDraft>,
    state: State<'_, AppState>,
    request: crate::services::saved_model_probe::SavedModelProbeRequest,
) -> Result<crate::services::saved_model_probe::SavedModelProbeResult, String> {
    let context = crate::services::provider::headers::HeaderContext::for_database(&state.db);
    crate::services::saved_model_probe::probe_saved_model_with_headers(
        state.inner(),
        request,
        Some(&context),
        request_header_draft.as_ref(),
    )
    .await
}

#[tauri::command]
pub(crate) async fn probe_codex_draft(
    state: State<'_, AppState>,
    base_url: String,
    api_key: String,
    model_id: String,
    protocol: crate::services::provider_api::ApiProtocol,
    request_header_draft: crate::services::provider::headers::HeaderDraft,
    use_session: Option<bool>,
) -> Result<
    crate::services::saved_model_probe::SavedModelProbeResult,
    super::model_fetch::ProbeCommandError,
> {
    use super::model_fetch::ProbeCommandError;
    use crate::services::provider::headers::{resolve_draft, HeaderContext};
    let api_key = if use_session.unwrap_or(false) {
        if !api_key.is_empty() {
            return Err(ProbeCommandError::Legacy("invalid_input".into()));
        }
        std::mem::take(&mut *state.db.credential_stores.session_key(&base_url)?)
    } else {
        api_key
    };
    let context = HeaderContext::for_database(&state.db);
    let resolved = resolve_draft(
        &state,
        &context,
        &request_header_draft,
        &base_url,
        !api_key.is_empty(),
    )
    .map_err(ProbeCommandError::Header)?;
    crate::services::saved_model_probe::probe_codex_draft(
        &base_url, api_key, model_id, protocol, &resolved,
    )
    .await
    .map_err(ProbeCommandError::Legacy)
}

/// 批量连通性检查
#[tauri::command]
pub async fn stream_check_all_providers(
    state: State<'_, AppState>,
    copilot_state: State<'_, CopilotAuthState>,
    app_type: AppType,
    proxy_targets_only: bool,
) -> Result<Vec<(String, StreamCheckResult)>, AppError> {
    let config = state.db.get_stream_check_config()?;
    let providers = state.db.get_all_providers(app_type.as_str())?;

    let allowed_ids: Option<HashSet<String>> = if proxy_targets_only {
        let mut ids = HashSet::new();
        if let Ok(Some(current_id)) = state.db.get_current_provider(app_type.as_str()) {
            ids.insert(current_id);
        }
        if let Ok(queue) = state.db.get_failover_queue(app_type.as_str()) {
            for item in queue {
                ids.insert(item.provider_id);
            }
        }
        Some(ids)
    } else {
        None
    };

    let mut results = Vec::new();
    for (id, provider) in providers {
        // Official OAuth providers intentionally have no user-configured probe
        // target. Never turn their runtime adapter defaults into unauthenticated
        // network probes against first-party endpoints.
        if provider.category.as_deref() == Some("official") {
            continue;
        }
        if let Some(ids) = &allowed_ids {
            if !ids.contains(&id) {
                continue;
            }
        }

        let base_url_override =
            resolve_copilot_base_url_override(&provider, &copilot_state).await?;
        let result =
            StreamCheckService::check_with_retry(&app_type, &provider, &config, base_url_override)
                .await
                .unwrap_or_else(|e| StreamCheckResult {
                    status: HealthStatus::Failed,
                    success: false,
                    message: e.to_string(),
                    response_time_ms: None,
                    http_status: None,
                    model_used: String::new(),
                    tested_at: chrono::Utc::now().timestamp(),
                    retry_count: 0,
                    error_category: None,
                });

        let _ = state
            .db
            .save_stream_check_log(&id, &provider.name, app_type.as_str(), &result);

        results.push((id, result));
    }

    Ok(results)
}

/// 获取连通性检查配置
#[tauri::command]
pub fn get_stream_check_config(state: State<'_, AppState>) -> Result<StreamCheckConfig, AppError> {
    state.db.get_stream_check_config()
}

/// 保存连通性检查配置
#[tauri::command]
pub fn save_stream_check_config(
    state: State<'_, AppState>,
    config: StreamCheckConfig,
) -> Result<(), AppError> {
    state.db.save_stream_check_config(&config)
}

/// Copilot 供应商的 base_url 需要从 OAuth 管理器动态解析（按账号或默认端点）。
/// `is_full_url` 的供应商已是完整地址，无需解析。
async fn resolve_copilot_base_url_override(
    provider: &crate::provider::Provider,
    copilot_state: &State<'_, CopilotAuthState>,
) -> Result<Option<String>, AppError> {
    let is_copilot = is_copilot_provider(provider);
    let is_full_url = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.is_full_url)
        .unwrap_or(false);

    if !is_copilot || is_full_url {
        return Ok(None);
    }

    let auth_manager = copilot_state.0.read().await;
    let account_id = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.managed_account_id_for("github_copilot"));

    let endpoint = match account_id.as_deref() {
        Some(id) => auth_manager.get_api_endpoint(id).await,
        None => auth_manager.get_default_api_endpoint().await,
    };

    Ok(Some(endpoint))
}

fn is_copilot_provider(provider: &crate::provider::Provider) -> bool {
    provider
        .meta
        .as_ref()
        .and_then(|meta| meta.provider_type.as_deref())
        == Some("github_copilot")
        || provider
            .settings_config
            .pointer("/env/ANTHROPIC_BASE_URL")
            .and_then(|value| value.as_str())
            .map(|url| url.contains("githubcopilot.com"))
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::is_copilot_provider;
    use crate::provider::{Provider, ProviderMeta};
    use serde_json::json;

    #[test]
    fn copilot_provider_detection_accepts_provider_type_or_base_url() {
        let typed_provider = Provider {
            id: "p1".to_string(),
            name: "typed".to_string(),
            settings_config: json!({}),
            website_url: None,
            category: None,
            created_at: None,
            sort_index: None,
            notes: None,
            meta: Some(ProviderMeta {
                provider_type: Some("github_copilot".to_string()),
                ..Default::default()
            }),
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        };
        assert!(is_copilot_provider(&typed_provider));

        let url_provider = Provider {
            id: "p2".to_string(),
            name: "url".to_string(),
            settings_config: json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com"
                }
            }),
            website_url: None,
            category: None,
            created_at: None,
            sort_index: None,
            notes: None,
            meta: None,
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        };
        assert!(is_copilot_provider(&url_provider));
    }

    #[test]
    fn copilot_full_url_metadata_is_available_for_override_guard() {
        let provider = Provider {
            id: "p3".to_string(),
            name: "relay".to_string(),
            settings_config: json!({}),
            website_url: None,
            category: None,
            created_at: None,
            sort_index: None,
            notes: None,
            meta: Some(ProviderMeta {
                provider_type: Some("github_copilot".to_string()),
                is_full_url: Some(true),
                ..Default::default()
            }),
            icon: None,
            icon_color: None,
            in_failover_queue: false,
        };

        assert!(is_copilot_provider(&provider));
        assert_eq!(
            provider.meta.as_ref().and_then(|meta| meta.is_full_url),
            Some(true)
        );
    }
}
