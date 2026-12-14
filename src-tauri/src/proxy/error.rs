use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("请求体超过大小上限")]
    RequestBodyTooLarge,

    #[error("上游响应体超过大小上限: {0} 字节")]
    ResponseBodyTooLarge(usize),

    #[error("服务器已在运行")]
    AlreadyRunning,

    #[error("服务器未运行")]
    NotRunning,

    #[error("地址绑定失败: {0}")]
    BindFailed(String),

    #[error("停止超时")]
    StopTimeout,

    #[error("停止失败: {0}")]
    StopFailed(String),

    #[error("请求转发失败: {0}")]
    ForwardFailed(String),

    #[error("上游连接未建立，请检查网络和来源地址。")]
    NotSent([u8; 32]),

    #[error("请求结果未知，请先核对来源记录，避免重复提交。核对编号 {0}")]
    ResultUnknown(String),

    #[error("无可用的Provider")]
    NoAvailableProvider,

    #[error("所有供应商已熔断，无可用渠道")]
    AllProvidersCircuitOpen,

    #[error("未配置供应商")]
    NoProvidersConfigured,

    #[allow(dead_code)]
    #[error("Provider不健康: {0}")]
    ProviderUnhealthy(String),

    #[error("上游错误 (状态码 {status})")]
    UpstreamError { status: u16, body: Option<String> },

    #[error("超过最大重试次数")]
    MaxRetriesExceeded,

    #[error("数据库错误: {0}")]
    DatabaseError(String),

    #[error("配置错误: {0}")]
    ConfigError(String),

    #[allow(dead_code)]
    #[error("格式转换错误: {}", transform_error_display(.0))]
    TransformError(String),

    #[allow(dead_code)]
    #[error("无效的请求: {0}")]
    InvalidRequest(String),

    #[error("超时: {0}")]
    Timeout(String),

    /// 流式响应空闲超时
    #[allow(dead_code)]
    #[error("流式响应空闲超时: {0}秒无数据")]
    StreamIdleTimeout(u64),

    /// 认证错误
    #[error("认证失败: {0}")]
    AuthError(String),

    #[allow(dead_code)]
    #[error("内部错误: {0}")]
    Internal(String),
}

/// Validated 2xx envelopes retain untrusted details for retries and clients.
/// Their Display representation is a diagnostic; local validation errors keep
/// their existing readable messages.
fn transform_error_display(message: &str) -> &str {
    if message.starts_with("Anthropic upstream returned a 2xx error envelope:")
        || message.starts_with("Responses upstream returned a 2xx failure:")
    {
        "transformation failed"
    } else {
        message
    }
}

impl ProxyError {
    pub(super) fn status_code(&self) -> StatusCode {
        match self {
            Self::RequestBodyTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::AlreadyRunning | Self::ResultUnknown(_) => StatusCode::CONFLICT,
            Self::NotRunning
            | Self::NoAvailableProvider
            | Self::AllProvidersCircuitOpen
            | Self::NoProvidersConfigured
            | Self::ProviderUnhealthy(_)
            | Self::MaxRetriesExceeded => StatusCode::SERVICE_UNAVAILABLE,
            Self::UpstreamError { status, .. } => {
                StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_GATEWAY)
            }
            Self::NotSent(_) | Self::ForwardFailed(_) | Self::ResponseBodyTooLarge(_) => {
                StatusCode::BAD_GATEWAY
            }
            Self::ConfigError(_) | Self::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            Self::TransformError(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Timeout(_) | Self::StreamIdleTimeout(_) => StatusCode::GATEWAY_TIMEOUT,
            Self::AuthError(_) => StatusCode::UNAUTHORIZED,
            Self::BindFailed(_)
            | Self::StopTimeout
            | Self::StopFailed(_)
            | Self::DatabaseError(_)
            | Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for ProxyError {
    fn into_response(self) -> Response {
        let (status, body) = match &self {
            ProxyError::UpstreamError {
                status: upstream_status,
                body: upstream_body,
            } => {
                let http_status = self.status_code();

                // 尝试解析上游响应体为 JSON，如果失败则包装为字符串
                let error_body = if let Some(body_str) = upstream_body {
                    if let Ok(json_body) = serde_json::from_str::<serde_json::Value>(body_str) {
                        // 上游返回的是 JSON，直接透传
                        json_body
                    } else {
                        // 上游返回的不是 JSON，包装为错误消息
                        json!({
                            "error": {
                                "message": body_str,
                                "type": "upstream_error",
                            }
                        })
                    }
                } else {
                    json!({
                        "error": {
                            "message": format!("Upstream error (status {})", upstream_status),
                            "type": "upstream_error",
                        }
                    })
                };

                (http_status, error_body)
            }
            _ => {
                let http_status = self.status_code();
                let message = match &self {
                    ProxyError::TransformError(message) => format!("格式转换错误: {message}"),
                    _ => self.to_string(),
                };

                let error_body = json!({
                    "error": {
                        "message": message,
                        "type": "proxy_error",
                    }
                });

                (http_status, error_body)
            }
        };

        (status, Json(body)).into_response()
    }
}

/// 错误分类
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCategory {
    /// 可重试错误（网络问题、5xx）
    Retryable, // 网络超时、5xx 错误
    /// 不可重试错误（4xx、认证失败）
    NonRetryable, // 认证失败、参数错误、4xx 错误
    #[allow(dead_code)]
    ClientAbort, // 客户端主动中断
}
