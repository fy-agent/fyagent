use super::*;

const PROXY_AUTH_PLACEHOLDER: &str = "PROXY_MANAGED";

impl RequestForwarder {
    pub(super) async fn resolve_auth(
        &self,
        app_type: &AppType,
        provider: &Provider,
        adapter: &dyn ProviderAdapter,
    ) -> Result<UpstreamAuth, ProxyError> {
        // Codex OAuth 需要注入的 ChatGPT-Account-Id（在动态 token 获取期间填充）
        let mut codex_oauth_account_id: Option<String> = None;
        let mut should_send_codex_oauth_session_headers = false;
        let mut managed_access: Option<AccessMaterial> = None;

        // 获取认证头（提前准备，用于内联替换），同时保留仅用于日志脱敏的
        // 精确认证材料。实际日志永远不输出这些值。
        let mut log_secrets: Vec<String> = Vec::new();
        let mut auth_headers = if let Some(mut auth) = adapter.extract_auth(provider) {
            // GitHub Copilot 特殊处理：从 CopilotAuthManager 获取真实 token
            if auth.strategy == AuthStrategy::GitHubCopilot {
                if let Some(app_handle) = &self.app_handle {
                    let account_id = provider
                        .meta
                        .as_ref()
                        .and_then(|m| m.managed_account_id_for("github_copilot"));
                    if let Some(material) = try_managed_proxy_token(
                        app_handle,
                        ManagedAuthProvider::GithubCopilot,
                        account_id.as_deref(),
                    )
                    .await?
                    {
                        auth = AuthInfo::new(
                            material.access_token().to_string(),
                            AuthStrategy::GitHubCopilot,
                        );
                    } else {
                        let copilot_state = app_handle.state::<CopilotAuthState>();
                        let copilot_auth: tokio::sync::RwLockReadGuard<'_, CopilotAuthManager> =
                            copilot_state.0.read().await;
                        let token_result = match &account_id {
                            Some(id) => copilot_auth.get_valid_token_for_account(id).await,
                            None => copilot_auth.get_valid_token().await,
                        };
                        match token_result {
                            Ok(token) => {
                                auth = AuthInfo::new(token, AuthStrategy::GitHubCopilot);
                            }
                            Err(error) => {
                                return Err(ProxyError::AuthError(format!(
                                    "GitHub Copilot 认证失败: {error}"
                                )));
                            }
                        }
                    }
                } else {
                    return Err(ProxyError::AuthError(
                        "GitHub Copilot 认证不可用（无 AppHandle）".to_string(),
                    ));
                }
            }

            // Codex OAuth 特殊处理：从 CodexOAuthManager 获取真实 access_token
            let consent_target = if self.workbuddy_subscription {
                "workbuddy"
            } else {
                app_type.as_str()
            };
            if !self.router.allows_source(consent_target, provider) {
                return Err(ProxyError::AuthError(
                    crate::services::experimental_subscriptions::BLOCKED.into(),
                ));
            }
            if auth.strategy == AuthStrategy::CodexOAuth {
                #[cfg(test)]
                let fixture = xai_integration_fixture(&provider.id);
                #[cfg(not(test))]
                let fixture: Option<()> = None;
                if let Some(_fixture) = fixture {
                    #[cfg(test)]
                    {
                        let account_id = provider
                            .meta
                            .as_ref()
                            .and_then(|meta| meta.managed_account_id_for("codex_oauth"));
                        let material = _fixture
                            .auth
                            .resolve_access_material(
                                ManagedAuthProvider::Openai,
                                account_id.as_deref(),
                            )
                            .await
                            .map_err(|_| {
                                ProxyError::AuthError("Fixture vault credential unavailable".into())
                            })?;
                        codex_oauth_account_id = Some(
                            material
                                .routing_subject()
                                .filter(|subject| !subject.is_empty())
                                .ok_or_else(|| {
                                    ProxyError::AuthError(
                                        "Missing subscription routing identity".into(),
                                    )
                                })?
                                .into(),
                        );
                        auth =
                            AuthInfo::new(material.access_token().into(), AuthStrategy::CodexOAuth);
                        should_send_codex_oauth_session_headers = true;
                        managed_access = Some(material);
                    }
                } else if let Some(app_handle) = &self.app_handle {
                    let account_id = provider
                        .meta
                        .as_ref()
                        .and_then(|m| m.managed_account_id_for("codex_oauth"));
                    if let Some(material) = try_managed_proxy_token(
                        app_handle,
                        ManagedAuthProvider::Openai,
                        account_id.as_deref(),
                    )
                    .await?
                    {
                        let Some(routing_id) = material
                            .routing_subject()
                            .filter(|id| !id.is_empty())
                            .map(str::to_string)
                        else {
                            return Err(ProxyError::AuthError(
                                "Codex OAuth 绑定账号缺少 ChatGPT 路由身份".to_string(),
                            ));
                        };
                        auth = AuthInfo::new(
                            material.access_token().to_string(),
                            AuthStrategy::CodexOAuth,
                        );
                        should_send_codex_oauth_session_headers = true;
                        codex_oauth_account_id = Some(routing_id);
                        managed_access = Some(material);
                    } else {
                        if provider.id.starts_with("fyagent-openai-") {
                            return Err(ProxyError::AuthError(
                                "ChatGPT subscription vault account is unavailable".into(),
                            ));
                        }
                        let codex_state = app_handle.state::<CodexOAuthState>();
                        let codex_auth: &CodexOAuthManager = &codex_state.0;
                        let token_result = match &account_id {
                            Some(id) => codex_auth.get_valid_token_for_account(id).await,
                            None => codex_auth.get_valid_token().await,
                        };
                        match token_result {
                            Ok(token) => {
                                auth = AuthInfo::new(token, AuthStrategy::CodexOAuth);
                                should_send_codex_oauth_session_headers = true;
                                let credential_id = match account_id {
                                    Some(id) => Some(id),
                                    None => codex_auth.default_account_id().await,
                                };
                                let routing_id = match credential_id.as_deref() {
                                    Some(id) => codex_auth.chatgpt_account_id_for(id).await,
                                    None => None,
                                };
                                let Some(routing_id) = routing_id.filter(|id| !id.is_empty())
                                else {
                                    return Err(ProxyError::AuthError(
                                        "Codex OAuth 绑定账号缺少 ChatGPT 路由身份".to_string(),
                                    ));
                                };
                                codex_oauth_account_id = Some(routing_id);
                            }
                            Err(error) => {
                                return Err(ProxyError::AuthError(format!(
                                    "Codex OAuth 认证失败: {error}"
                                )));
                            }
                        }
                    }
                } else {
                    return Err(ProxyError::AuthError(
                        "Codex OAuth 认证不可用（无 AppHandle）".to_string(),
                    ));
                }
            }

            // xAI OAuth: resolve a managed account token immediately before
            // sending the request. Invalid refresh credentials are persisted as
            // requiring re-authentication by the manager.
            if auth.strategy == AuthStrategy::XaiOAuth {
                #[cfg(test)]
                let fixture = xai_integration_fixture(&provider.id);
                #[cfg(not(test))]
                let fixture: Option<()> = None;
                if let Some(_fixture) = fixture {
                    #[cfg(test)]
                    {
                        let fixture = _fixture;
                        let account_id = provider
                            .meta
                            .as_ref()
                            .and_then(|meta| meta.managed_account_id_for("xai_oauth"));
                        let material = fixture
                            .auth
                            .resolve_access_material(
                                ManagedAuthProvider::Xai,
                                account_id.as_deref(),
                            )
                            .await
                            .map_err(|_| {
                                ProxyError::AuthError("Fixture vault credential unavailable".into())
                            })?;
                        auth =
                            AuthInfo::new(material.access_token().into(), AuthStrategy::XaiOAuth);
                        managed_access = Some(material);
                    }
                } else if let Some(app_handle) = &self.app_handle {
                    let account_id = provider
                        .meta
                        .as_ref()
                        .and_then(|meta| meta.managed_account_id_for("xai_oauth"));
                    if let Some(material) = try_managed_proxy_token(
                        app_handle,
                        ManagedAuthProvider::Xai,
                        account_id.as_deref(),
                    )
                    .await?
                    {
                        auth = AuthInfo::new(
                            material.access_token().to_string(),
                            AuthStrategy::XaiOAuth,
                        );
                        managed_access = Some(material);
                    } else {
                        if provider.id.starts_with("fyagent-xai-") {
                            return Err(ProxyError::AuthError(
                                "Grok subscription vault account is unavailable".into(),
                            ));
                        }
                        let xai_state = app_handle.state::<XaiOAuthState>();
                        let xai_auth: tokio::sync::RwLockReadGuard<'_, XaiOAuthManager> =
                            xai_state.0.read().await;
                        let token_result = match &account_id {
                            Some(id) => xai_auth.get_valid_token_for_account(id).await,
                            None => xai_auth.get_valid_token().await,
                        };
                        match token_result {
                            Ok(token) => {
                                auth = AuthInfo::new(token, AuthStrategy::XaiOAuth);
                            }
                            Err(error) => {
                                return Err(ProxyError::AuthError(format!(
                                    "xAI OAuth 认证失败: {error}"
                                )));
                            }
                        }
                    }
                } else {
                    return Err(ProxyError::AuthError(
                        "xAI OAuth 认证不可用（无 AppHandle）".to_string(),
                    ));
                }
            }

            for secret in std::iter::once(&auth.api_key).chain(auth.access_token.iter()) {
                if !secret.is_empty() && !log_secrets.contains(secret) {
                    log_secrets.push(secret.clone());
                }
            }

            adapter.get_auth_headers(&auth)?
        } else {
            Vec::new()
        };

        if let Some(account_id) = codex_oauth_account_id.as_deref() {
            auth_headers.push((
                http::HeaderName::from_static("chatgpt-account-id"),
                http::HeaderValue::from_str(account_id).map_err(|_| {
                    ProxyError::AuthError("Invalid subscription routing identity".into())
                })?,
            ));
        }

        let codex_oauth_session_headers =
            if should_send_codex_oauth_session_headers && self.session_client_provided {
                build_codex_oauth_session_headers(&self.session_id)
            } else {
                Vec::new()
            };

        Ok(UpstreamAuth {
            auth_headers,
            codex_oauth_session_headers,
            managed_access,
            log_secrets,
        })
    }
}

pub(super) fn codex_bearer_access_token(headers: &http::HeaderMap) -> Option<&str> {
    let authorization = headers
        .get(http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .trim();
    let mut parts = authorization.split_whitespace();
    let scheme = parts.next()?;
    let token = parts.next()?;
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(token)
}

pub(super) fn validate_codex_official_authorization(
    headers: &http::HeaderMap,
    provider: &Provider,
    expected_chatgpt_account_id: Option<&str>,
    managed_session_matches: Option<bool>,
) -> Result<(), ProxyError> {
    let authorization = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::trim);
    match authorization {
        None | Some("") => Err(ProxyError::AuthError(
            "Codex 官方登录不可用，请先在 Codex 中完成 ChatGPT 登录".to_string(),
        )),
        Some(value) if value.contains(PROXY_AUTH_PLACEHOLDER) => Err(ProxyError::AuthError(
            "已切换到 OpenAI 官方供应商，请重启 Codex 或新建会话以加载官方登录配置".to_string(),
        )),
        Some(_) => {
            let managed_account_id = provider
                .meta
                .as_ref()
                .and_then(|meta| meta.managed_account_id_for("codex_oauth"))
                .map(|account_id| account_id.trim().to_string())
                .filter(|account_id| !account_id.is_empty());
            if managed_account_id.is_some() {
                let request_account_id = headers
                    .get("chatgpt-account-id")
                    .and_then(|value| value.to_str().ok())
                    .map(str::trim)
                    .filter(|account_id| !account_id.is_empty());
                if request_account_id != expected_chatgpt_account_id
                    || managed_session_matches != Some(true)
                {
                    return Err(ProxyError::AuthError(
                        "当前 Codex 会话未加载所选 ChatGPT 账号，请重启 Codex 或新建会话后重试"
                            .to_string(),
                    ));
                }
            }
            Ok(())
        }
    }
}

async fn try_managed_proxy_token(
    app_handle: &tauri::AppHandle,
    provider: ManagedAuthProvider,
    legacy_account_id: Option<&str>,
) -> Result<Option<AccessMaterial>, ProxyError> {
    let Some(state) = app_handle.try_state::<ManagedAuthState>() else {
        return Ok(None);
    };
    let known = match legacy_account_id {
        Some(id) => state.0.has_legacy_credential(provider, id),
        None => state
            .0
            .compatibility_accounts(provider)
            .map(|accounts| !accounts.is_empty())
            .unwrap_or(false),
    };
    match state
        .0
        .resolve_access_material(provider, legacy_account_id)
        .await
    {
        Ok(material) => Ok(Some(material)),
        Err(ManagedAuthCoreError::NotFound) => Ok(None),
        Err(ManagedAuthCoreError::SecretUnavailable | ManagedAuthCoreError::SecretMissing)
            if !known =>
        {
            Ok(None)
        }
        Err(ManagedAuthCoreError::Conflict) => {
            Err(ProxyError::AuthError("该账号不能用于本地代理".to_string()))
        }
        Err(_) if known => Err(ProxyError::AuthError("官方登录凭据不可用".to_string())),
        Err(_) => Ok(None),
    }
}

pub(super) async fn refresh_managed_proxy_token(
    app_handle: Option<&tauri::AppHandle>,
    provider_id: &str,
    rejected: &AccessMaterial,
) -> Result<AccessMaterial, ProxyError> {
    #[cfg(test)]
    if let Some(fixture) = xai_integration_fixture(provider_id) {
        return fixture
            .auth
            .refresh_rejected_access(rejected)
            .await
            .map_err(|_| ProxyError::AuthError("Subscription refresh unavailable".into()));
    }
    #[cfg(not(test))]
    let _ = provider_id;
    let state = app_handle
        .and_then(|handle| handle.try_state::<ManagedAuthState>())
        .ok_or_else(|| ProxyError::AuthError("Subscription credential owner unavailable".into()))?;
    state
        .0
        .refresh_rejected_access(rejected)
        .await
        .map_err(|error| match error {
            ManagedAuthCoreError::Io => ProxyError::AuthError(
                "Subscription refresh temporarily unavailable; retry later".into(),
            ),
            _ => {
                ProxyError::AuthError("Subscription credential changed or requires sign-in".into())
            }
        })
}

pub(super) fn build_codex_oauth_session_headers(
    session_id: &str,
) -> Vec<(http::HeaderName, http::HeaderValue)> {
    let session_id = session_id.trim();
    if session_id.is_empty() {
        return Vec::new();
    }

    let mut headers = Vec::new();
    if let Ok(value) = http::HeaderValue::from_str(session_id) {
        headers.push((http::HeaderName::from_static("session_id"), value.clone()));
        headers.push((http::HeaderName::from_static("x-client-request-id"), value));
    }

    let window_id = format!("{session_id}:0");
    if let Ok(value) = http::HeaderValue::from_str(&window_id) {
        headers.push((http::HeaderName::from_static("x-codex-window-id"), value));
    }

    headers
}

pub(super) fn reject_proxy_placeholder_for_managed_account_upstream(
    url: &str,
    headers: &http::HeaderMap,
) -> Result<(), ProxyError> {
    if !is_managed_account_upstream_url(url) || !headers_contain_proxy_placeholder(headers) {
        return Ok(());
    }

    Err(ProxyError::AuthError(
        "Managed account proxy auth was not resolved; PROXY_MANAGED must not be sent upstream"
            .to_string(),
    ))
}

fn is_managed_account_upstream_url(url: &str) -> bool {
    let Ok(uri) = url.parse::<http::Uri>() else {
        return false;
    };

    let Some(host) = uri.host().map(str::to_ascii_lowercase) else {
        return false;
    };

    host == "githubcopilot.com"
        || host.ends_with(".githubcopilot.com")
        || (host == "chatgpt.com" && uri.path().starts_with("/backend-api/codex"))
        || (host == "api.x.ai" && uri.path().starts_with("/v1/"))
}

fn headers_contain_proxy_placeholder(headers: &http::HeaderMap) -> bool {
    headers.values().any(|value| {
        value
            .to_str()
            .map(|value| value.contains(PROXY_AUTH_PLACEHOLDER))
            .unwrap_or(false)
    })
}
