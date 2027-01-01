use super::*;

impl RequestForwarder {
    /// 转发单个请求（使用适配器）
    ///
    /// 成功时返回 `(response, claude_api_format, outbound_model)`，其中
    /// `outbound_model` 是最终发往上游的模型名（所有映射/改写之后）。
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn forward(
        &self,
        app_type: &AppType,
        method: &http::Method,
        provider: &Provider,
        endpoint: &str,
        body: &Value,
        headers: &axum::http::HeaderMap,
        extensions: &Extensions,
        adapter: &dyn ProviderAdapter,
    ) -> Result<(ProxyResponse, Option<String>, Option<String>), ProxyError> {
        let (route, mapped_body) = self
            .resolve_route(app_type, provider, endpoint, body, headers, adapter)
            .await?;
        let payload = self
            .prepare_payload(
                app_type,
                provider,
                adapter,
                body,
                headers,
                &route,
                mapped_body,
            )
            .await?;
        let auth = self.resolve_auth(app_type, provider, adapter).await?;
        let WireRequest {
            ordered_headers,
            body_bytes,
            managed_access,
            mut log_secrets,
        } = self.assemble_request(
            app_type, method, provider, headers, adapter, &route, &payload, auth,
        )?;
        let UpstreamRoute {
            url,
            resolved_claude_api_format,
            is_copilot,
            codex_responses_to_anthropic,
            ..
        } = route;
        let UpstreamPayload {
            filtered_body,
            request_is_streaming,
            outbound_model,
            ..
        } = payload;

        // 日志目标 URL 的脱敏分两种情形：
        // - 有已知密钥(log_secrets 非空)：记录脱敏后的完整 URL，剥 userinfo/query
        //   并抹掉已知密钥值，保留 host+path 便于诊断 base_url 配错路径导致的 404。
        // - 无已知密钥：凭据可能整个内嵌在 path 里且无从脱敏，只记 origin，
        //   避免默认 Info 级把形如 https://gw/<KEY>/v1 的 path 完整落盘。
        let target_for_log = if log_secrets.is_empty() {
            crate::redact_url_origin_for_log(&url)
        } else {
            crate::redact_url_for_log_with_secrets(&url, &log_secrets)
        };

        // 输出请求信息日志
        let tag = adapter.name();
        let request_model = filtered_body
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("<none>");
        log::info!(
            "[{tag}] >>> 请求目标: {target_for_log} (model_present={})",
            request_model != "<none>"
        );
        log::debug!(
            "[{tag}] >>> 请求体已准备: bytes={}, hash={} (content omitted)",
            body_bytes.len(),
            short_value_hash(Some(&filtered_body))
        );

        // 确定超时
        let timeout = if self.non_streaming_timeout.is_zero() {
            std::time::Duration::from_secs(600) // 默认 600 秒
        } else {
            self.non_streaming_timeout
        };

        // 获取全局代理 URL
        let upstream_proxy_url: Option<String> = crate::proxy::http_client::get_current_proxy_url();

        // SOCKS5 代理不支持 CONNECT 隧道，需要用 reqwest
        let is_socks_proxy = upstream_proxy_url
            .as_deref()
            .map(|u| u.starts_with("socks5"))
            .unwrap_or(false);

        let preserve_exact_header_case = should_preserve_exact_header_case(
            adapter.name(),
            provider,
            resolved_claude_api_format.as_deref(),
            is_copilot,
        );

        // 发送请求
        let response = if is_socks_proxy || !preserve_exact_header_case || managed_access.is_some()
        {
            // OpenAI / Copilot / Codex 类后端不依赖原始 header 大小写；走 reqwest
            // 连接池，避免 raw TCP/TLS path 每次请求都重新握手。SOCKS5 也只能走 reqwest。
            log::debug!(
                "[Forwarder] Using pooled reqwest client (preserve_exact_header_case={preserve_exact_header_case}, socks_proxy={is_socks_proxy})"
            );
            let client = crate::proxy::http_client::forwarding_client_for(&url)
                .map_err(|_| ProxyError::InvalidRequest("proxy_client_unavailable".into()))?;
            let mut request = client.request(method.clone(), &url);
            if request_is_streaming {
                // reqwest 的 timeout 是整请求超时；流式请求交给 response_processor
                // 的首包/静默期超时控制，避免长流被总时长误杀。
                request = request.timeout(std::time::Duration::from_secs(24 * 60 * 60));
            } else if !self.non_streaming_timeout.is_zero() {
                request = request.timeout(self.non_streaming_timeout);
            }
            for (key, value) in &ordered_headers {
                request = request.header(key, value);
            }
            let request = request
                .body(body_bytes)
                .build()
                .map_err(map_reqwest_send_error)?;
            let retry = if managed_access.is_some() {
                Some(request.try_clone().ok_or_else(|| {
                    ProxyError::InvalidRequest("Subscription request cannot be replayed".into())
                })?)
            } else {
                None
            };
            let send = client.execute(request);
            let send_result = if request_is_streaming {
                let header_timeout = if self.streaming_first_byte_timeout.is_zero() {
                    timeout
                } else {
                    self.streaming_first_byte_timeout
                };
                tokio::time::timeout(header_timeout, send)
                    .await
                    .map_err(|_| {
                        ProxyError::Timeout(format!(
                            "流式响应首包超时: {}s（上游未返回响应头）",
                            header_timeout.as_secs()
                        ))
                    })?
            } else {
                send.await
            };
            let mut reqwest_resp = send_result.map_err(map_reqwest_send_error)?;
            if reqwest_resp.status() == reqwest::StatusCode::UNAUTHORIZED {
                if let (Some(rejected), Some(mut retry)) = (managed_access.as_ref(), retry) {
                    // Release the first body/connection even when refresh fails.
                    // Exactly one replay, within this Provider attempt/permit.
                    drop(reqwest_resp);
                    let fresh = refresh_managed_proxy_token(
                        self.app_handle.as_ref(),
                        &provider.id,
                        rejected,
                    )
                    .await?;
                    let bearer =
                        http::HeaderValue::from_str(&format!("Bearer {}", fresh.access_token()))
                            .map_err(|_| {
                                ProxyError::AuthError("Invalid subscription access material".into())
                            })?;
                    retry
                        .headers_mut()
                        .insert(http::header::AUTHORIZATION, bearer);
                    if provider.is_codex_oauth() {
                        let subject = fresh
                            .routing_subject()
                            .filter(|subject| !subject.is_empty())
                            .ok_or_else(|| {
                                ProxyError::AuthError(
                                    "Missing subscription routing identity".into(),
                                )
                            })?;
                        retry.headers_mut().insert(
                            "chatgpt-account-id",
                            http::HeaderValue::from_str(subject).map_err(|_| {
                                ProxyError::AuthError(
                                    "Invalid subscription routing identity".into(),
                                )
                            })?,
                        );
                    }
                    log_secrets.push(fresh.access_token().to_string());
                    let resend = client.execute(retry);
                    let retried = if request_is_streaming {
                        let header_timeout = if self.streaming_first_byte_timeout.is_zero() {
                            timeout
                        } else {
                            self.streaming_first_byte_timeout
                        };
                        tokio::time::timeout(header_timeout, resend)
                            .await
                            .map_err(|_| {
                                ProxyError::Timeout(
                                    "Subscription retry response-header timeout".into(),
                                )
                            })?
                    } else {
                        resend.await
                    };
                    reqwest_resp = retried.map_err(map_reqwest_send_error)?;
                    if reqwest_resp.status() == reqwest::StatusCode::UNAUTHORIZED {
                        return Err(ProxyError::AuthError(
                            "Subscription authorization rejected after refresh".into(),
                        ));
                    }
                }
            }
            ProxyResponse::Reqwest(reqwest_resp)
        } else {
            // HTTP 代理或直连：走 hyper raw write（保持 header 大小写）
            // 如果有 HTTP 代理，hyper_client 会用 CONNECT 隧道穿过代理
            let uri: http::Uri = url.parse().map_err(|e| {
                ProxyError::ForwardFailed(format!("Invalid upstream URL ({target_for_log}): {e}"))
            })?;
            crate::proxy::hyper_client::send_request(
                uri,
                &target_for_log,
                method.clone(),
                ordered_headers,
                extensions.clone(),
                body_bytes,
                timeout,
                upstream_proxy_url.as_deref(),
            )
            .await?
        };

        // 检查响应状态
        let status = response.status();

        if status.is_success() {
            let mut response = self
                .prepare_success_response_for_failover(response, request_is_streaming)
                .await?;
            // Streaming requests normally return SSE. If a compatible gateway
            // explicitly returns JSON instead, buffer and validate it inside the retry
            // loop as well so a 2xx Anthropic error envelope can still fail over. Do
            // not buffer unknown content types: some gateways omit the SSE header.
            if codex_responses_to_anthropic && (!request_is_streaming || response.is_json()) {
                response = self
                    .validate_codex_anthropic_success_response(response)
                    .await?;
            } else if matches!(
                resolved_claude_api_format.as_deref(),
                Some("openai_responses")
            ) {
                if !request_is_streaming || response.is_json() {
                    // Claude→Responses gateways can also return a semantic failure in an
                    // HTTP 2xx Response object. Validate buffered/JSON bodies inside the
                    // retry loop so an early failure can still select another provider.
                    response = self.validate_responses_success_response(response).await?;
                } else {
                    // Delay committing the downstream stream until the upstream emits
                    // either productive output or a valid non-failure terminal event.
                    // A response.failed/error before output remains failover-safe.
                    response = self.validate_responses_stream_start(response).await?;
                }
            }
            Ok((response, resolved_claude_api_format, outbound_model))
        } else {
            let status_code = status.as_u16();
            // 错误响应同样可能被上游压缩（content-encoding）。reqwest 未启用任何
            // 自动解压 feature，这里拿到的是原始字节；不解压的话，压缩过的错误体会
            // 在 from_utf8 处变成非 UTF-8 而被丢弃，隐藏掉上游的限流/鉴权等详情。
            let encoding = get_content_encoding(response.headers());
            let raw = response.bytes_with_limit(MAX_RESPONSE_BODY_BYTES).await?;
            let decoded = match encoding {
                Some(encoding) => {
                    match decompress_body_with_limit(&encoding, &raw, MAX_RESPONSE_BODY_BYTES) {
                        Ok(Some(decompressed)) => decompressed,
                        // 不支持的编码 / 解压失败 / 解压后超限：退回（已有上限的）
                        // 原始字节，尽量保留可读信息
                        _ => raw.to_vec(),
                    }
                }
                None => raw.to_vec(),
            };
            let body_text = String::from_utf8(decoded).ok();

            Err(ProxyError::UpstreamError {
                status: status_code,
                body: body_text,
            })
        }
    }
}

pub(super) fn map_reqwest_send_error(error: reqwest::Error) -> ProxyError {
    if error.is_timeout() {
        ProxyError::Timeout(format!("上游请求超时: {}", error.without_url()))
    } else if error.is_connect() {
        // Only an OS-level refusal before HTTP can issue a ticket. Never
        // infer a pre-send phase from status codes, displays, or a timeout.
        if let Some(url) = error.url() {
            let mut source = std::error::Error::source(&error);
            while let Some(cause) = source {
                if let Some(io) = cause.downcast_ref::<std::io::Error>() {
                    if matches!(
                        io.kind(),
                        std::io::ErrorKind::ConnectionRefused
                            | std::io::ErrorKind::HostUnreachable
                            | std::io::ErrorKind::NetworkUnreachable
                    ) {
                        return ProxyError::NotSent(Sha256::digest(url.as_str().as_bytes()).into());
                    }
                }
                source = cause.source();
            }
        }
        ProxyError::ForwardFailed(format!("上游连接失败: {}", error.without_url()))
    } else {
        ProxyError::ForwardFailed(format!("上游请求发送失败: {}", error.without_url()))
    }
}
