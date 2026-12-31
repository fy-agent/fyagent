use super::*;

impl RequestForwarder {
    /// 实际转发逻辑（不包含客户端维度的入口/出口计数）
    ///
    /// # Arguments
    /// * `app_type` - 应用类型
    /// * `method` - 客户端请求的 HTTP 方法（透传给上游，支持 GET/POST 等）
    /// * `endpoint` - API 端点
    /// * `body` - 请求体
    /// * `headers` - 请求头
    /// * `providers` - 已选择的 Provider 列表（由 RequestContext 提供，避免重复调用 select_providers）
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn forward_with_retry_inner(
        &self,
        app_type: &AppType,
        method: http::Method,
        endpoint: &str,
        body: Value,
        headers: axum::http::HeaderMap,
        extensions: Extensions,
        providers: Vec<Provider>,
    ) -> Result<ForwardResult, ForwardError> {
        // 获取适配器
        let adapter = get_adapter(app_type).ok_or_else(|| ForwardError {
            error: ProxyError::ConfigError(format!(
                "{} does not support proxy routing",
                app_type.as_str()
            )),
            provider: None,
        })?;
        let app_type_str = app_type.as_str();

        if providers.is_empty() {
            return Err(ForwardError {
                error: ProxyError::NoAvailableProvider,
                provider: None,
            });
        }

        let mut last_error = None;
        let mut last_provider = None;
        let mut attempted_providers = 0usize;

        // 单 Provider 场景下跳过熔断器检查（故障转移关闭时）；Stack 模型的请求不碰熔断器。
        let bypass_circuit_breaker = providers.len() == 1 || !self.routing_state_enabled();

        // The legacy list is not a spend authorization. Neither a skipped
        // circuit nor a response, timeout or rectifier failure may advance it.
        // A policy-authorized alternate must be acquired separately after a
        // proven pre-send failure of this primary.
        for provider in providers.iter().take(1) {
            let mut rectifier_retried = false;
            let mut budget_rectifier_retried = false;
            let mut media_rectifier_retried = false;
            let mut opaque_rectifier_retried = false;

            // 上限检查：尊重用户在 AppProxyConfig.max_retries 上配置的「重试次数」。
            // 放在熔断器 allow 检查之前，避免在已经超限时还占用 HalfOpen 探测名额。
            if attempted_providers >= self.max_attempts {
                log::warn!(
                    "[{app_type_str}] 已达最大尝试次数上限 ({}/{}), 停止故障转移",
                    attempted_providers,
                    self.max_attempts
                );
                break;
            }

            // 发起请求前先获取熔断器放行许可（HalfOpen 会占用探测名额）
            // 单 Provider 场景下跳过此检查，避免熔断器阻塞所有请求
            let (allowed, used_half_open_permit) = if bypass_circuit_breaker {
                (true, false)
            } else {
                let permit = self
                    .router
                    .allow_provider_request(&provider.id, app_type_str)
                    .await;
                (permit.allowed, permit.used_half_open_permit)
            };

            if !allowed {
                continue;
            }

            // PRE-SEND 优化器：每个 provider 独立决定是否优化
            // clone body 以避免 Bedrock 优化字段泄漏到非 Bedrock provider（failover 场景）
            let mut provider_body =
                if self.optimizer_config.enabled && is_bedrock_provider(provider) {
                    let mut b = body.clone();
                    if self.optimizer_config.thinking_optimizer {
                        crate::proxy::thinking_optimizer::optimize(&mut b, &self.optimizer_config);
                    }
                    if self.optimizer_config.cache_injection {
                        crate::proxy::cache_injector::inject(&mut b, &self.optimizer_config);
                    }
                    b
                } else {
                    body.clone()
                };

            attempted_providers += 1;

            // 更新状态中的当前 Provider 信息（per-attempt 维度的标识）
            //
            // total_requests / last_request_at / active_connections 已由
            // forward_with_retry wrapper 在客户端请求维度统一处理，这里只刷
            // 新「正在尝试哪个 provider」的展示字段。
            self.note_attempt(provider).await;

            let authority = if *app_type == AppType::Codex
                && self.routing_state_enabled()
                && !self.workbuddy_subscription
                && method == http::Method::POST
                && matches!(endpoint, "/responses" | "/v1/responses")
                && self.current_provider_id_at_start == provider.id
                && !is_streaming_request(endpoint, &body, &headers)
                && !headers.contains_key(http::header::CONTENT_ENCODING)
                && crate::proxy::http_client::get_current_proxy_url().is_none()
            {
                byok::ticket(&self.router.db, provider, &body)
            } else {
                None
            };
            // 转发请求（每个 Provider 只尝试一次，重试由客户端控制）
            match self
                .forward(
                    app_type,
                    &method,
                    provider,
                    endpoint,
                    &provider_body,
                    &headers,
                    &extensions,
                    adapter.as_ref(),
                )
                .await
            {
                Ok(mut forwarded) => {
                    if let Some(ticket) = &authority {
                        forwarded.0 = match Self::checked_text_reply(forwarded.0, &body).await {
                            Ok(checked) => checked,
                            Err(_) => {
                                return Err(self
                                    .uncertain_primary(provider, ticket, used_half_open_permit)
                                    .await)
                            }
                        };
                    }
                    return Ok(self
                        .finish_success(provider, app_type_str, used_half_open_permit, forwarded)
                        .await);
                }
                Err(mut e) => {
                    if let (ProxyError::NotSent(destination), Some(ticket)) =
                        (&e, authority.as_ref())
                    {
                        if ticket.destination == *destination {
                            if let Some(reply) = self
                                .try_authorized_backup(
                                    ticket,
                                    provider,
                                    used_half_open_permit,
                                    &body,
                                )
                                .await
                            {
                                return reply;
                            }
                        }
                    }
                    if let Some(ticket) = &authority {
                        if matches!(
                            &e,
                            ProxyError::Timeout(_)
                                | ProxyError::ForwardFailed(_)
                                | ProxyError::StreamIdleTimeout(_)
                                | ProxyError::ResponseBodyTooLarge(_)
                        ) {
                            return Err(self
                                .uncertain_primary(provider, ticket, used_half_open_permit)
                                .await);
                        }
                    }
                    // 检测是否需要触发整流器（仅 Claude/ClaudeAuth 供应商）
                    let provider_type = ProviderType::from_app_type_and_config(app_type, provider);
                    let is_anthropic_provider = matches!(
                        provider_type,
                        Some(ProviderType::Claude | ProviderType::ClaudeAuth)
                    );
                    let mut signature_rectifier_non_retryable_client_error = false;

                    if self.media_retry_should_trigger(
                        adapter.name(),
                        media_rectifier_retried,
                        &provider_body,
                        &e,
                    ) {
                        let mut media_body = provider_body.clone();
                        let replaced_images =
                            crate::proxy::media_sanitizer::replace_image_blocks_with_marker(
                                &mut media_body,
                            );

                        if replaced_images > 0 {
                            let _ = std::mem::replace(&mut media_rectifier_retried, true);
                            let model = media_body
                                .get("model")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            log::info!(
                                "[{app_type_str}] [Media] Upstream rejected image input; retrying provider={} model={} with {replaced_images} image block(s) replaced by {}",
                                provider.id,
                                model,
                                crate::proxy::media_sanitizer::UNSUPPORTED_IMAGE_MARKER
                            );

                            match self
                                .forward(
                                    app_type,
                                    &method,
                                    provider,
                                    endpoint,
                                    &media_body,
                                    &headers,
                                    &extensions,
                                    adapter.as_ref(),
                                )
                                .await
                            {
                                Ok(forwarded) => {
                                    log::info!(
                                        "[{app_type_str}] [Media] Unsupported-image retry succeeded"
                                    );
                                    return Ok(self
                                        .finish_success(
                                            provider,
                                            app_type_str,
                                            used_half_open_permit,
                                            forwarded,
                                        )
                                        .await);
                                }
                                Err(retry_err) => {
                                    log::warn!(
                                        "[{app_type_str}] [Media] Unsupported-image retry still failed: {}",
                                        summarize_proxy_error(&retry_err)
                                    );
                                    if let Some(err) = self
                                        .handle_rectifier_retry_failure(
                                            retry_err,
                                            provider,
                                            app_type_str,
                                            used_half_open_permit,
                                            "media 降级",
                                            &mut last_error,
                                            &mut last_provider,
                                        )
                                        .await
                                    {
                                        return Err(err);
                                    }
                                    continue;
                                }
                            }
                        }
                    }

                    if let Some(rejection) = self.opaque_state_retry_rejection(
                        app_type,
                        provider,
                        endpoint,
                        opaque_rectifier_retried,
                        &provider_body,
                        &e,
                    ) {
                        let mut opaque_body = provider_body.clone();
                        let rectified = rectify_opaque_state(&mut opaque_body, rejection);
                        if rectified.applied {
                            let _ = std::mem::replace(&mut opaque_rectifier_retried, true);
                            log::info!(
                                "[{app_type_str}] [RECT-020] 上游拒绝了请求里别家签发的状态，去掉 {} 个推理条目、{} 个加密片段、{} 个别家 id，换掉 {} 个压缩条目后对 provider={} 重试一次",
                                rectified.removed_reasoning_items,
                                rectified.replaced_encrypted_parts,
                                rectified.removed_foreign_ids,
                                rectified.replaced_compaction_items,
                                provider.id
                            );

                            match self
                                .forward(
                                    app_type,
                                    &method,
                                    provider,
                                    endpoint,
                                    &opaque_body,
                                    &headers,
                                    &extensions,
                                    adapter.as_ref(),
                                )
                                .await
                            {
                                Ok(forwarded) => {
                                    log::info!("[{app_type_str}] [RECT-021] 密文整流重试成功");
                                    return Ok(self
                                        .finish_success(
                                            provider,
                                            app_type_str,
                                            used_half_open_permit,
                                            forwarded,
                                        )
                                        .await);
                                }
                                // 重试仍失败：按这次的错误走常规分类，和没整流过一样
                                // 决定是否计入熔断、是否换下一家。
                                Err(retry_err) => {
                                    log::warn!(
                                        "[{app_type_str}] [RECT-022] 密文整流重试仍失败: {}",
                                        summarize_proxy_error(&retry_err)
                                    );
                                    e = retry_err;
                                }
                            }
                        }
                    }

                    if is_anthropic_provider {
                        let error_message = extract_error_message(&e);
                        if should_rectify_thinking_signature(
                            error_message.as_deref(),
                            &self.rectifier_config,
                        ) {
                            // 已经重试过：直接返回错误（不可重试客户端错误）
                            if rectifier_retried {
                                log::warn!("[{app_type_str}] [RECT-005] 整流器已触发过，不再重试");
                                // 不记录熔断器，这是客户端兼容性问题
                                return Err(self
                                    .finish_neutral_failure(
                                        e,
                                        provider,
                                        app_type_str,
                                        used_half_open_permit,
                                    )
                                    .await);
                            }

                            // 首次触发：整流请求体
                            let rectified = rectify_anthropic_request(&mut provider_body);

                            // 整流未生效：继续尝试 budget 整流路径，避免误判后短路
                            if !rectified.applied {
                                log::warn!(
                                    "[{app_type_str}] [RECT-006] thinking 签名整流器触发但无可整流内容，继续检查 budget；若 budget 也未命中则按客户端错误返回"
                                );
                                signature_rectifier_non_retryable_client_error = true;
                            } else {
                                log::info!(
                                    "[{}] [RECT-001] thinking 签名整流器触发, 移除 {} thinking blocks, {} redacted_thinking blocks, {} signature fields",
                                    app_type_str,
                                    rectified.removed_thinking_blocks,
                                    rectified.removed_redacted_thinking_blocks,
                                    rectified.removed_signature_fields
                                );

                                // 标记已重试（当前逻辑下重试后必定 return，保留标记以备将来扩展）
                                let _ = std::mem::replace(&mut rectifier_retried, true);

                                // 使用同一供应商重试（不计入熔断器）
                                match self
                                    .forward(
                                        app_type,
                                        &method,
                                        provider,
                                        endpoint,
                                        &provider_body,
                                        &headers,
                                        &extensions,
                                        adapter.as_ref(),
                                    )
                                    .await
                                {
                                    Ok(forwarded) => {
                                        log::info!("[{app_type_str}] [RECT-002] 整流重试成功");
                                        return Ok(self
                                            .finish_success(
                                                provider,
                                                app_type_str,
                                                used_half_open_permit,
                                                forwarded,
                                            )
                                            .await);
                                    }
                                    Err(retry_err) => {
                                        log::warn!(
                                            "[{app_type_str}] [RECT-003] 整流重试仍失败: {}",
                                            summarize_proxy_error(&retry_err)
                                        );
                                        if let Some(err) = self
                                            .handle_rectifier_retry_failure(
                                                retry_err,
                                                provider,
                                                app_type_str,
                                                used_half_open_permit,
                                                "整流",
                                                &mut last_error,
                                                &mut last_provider,
                                            )
                                            .await
                                        {
                                            return Err(err);
                                        }
                                        continue;
                                    }
                                }
                            }
                        }
                    }

                    // 检测是否需要触发 budget 整流器（仅 Claude/ClaudeAuth 供应商）
                    if is_anthropic_provider {
                        let error_message = extract_error_message(&e);
                        if should_rectify_thinking_budget(
                            error_message.as_deref(),
                            &self.rectifier_config,
                        ) {
                            // 已经重试过：直接返回错误（不可重试客户端错误）
                            if budget_rectifier_retried {
                                log::warn!(
                                    "[{app_type_str}] [RECT-013] budget 整流器已触发过，不再重试"
                                );
                                return Err(self
                                    .finish_neutral_failure(
                                        e,
                                        provider,
                                        app_type_str,
                                        used_half_open_permit,
                                    )
                                    .await);
                            }

                            let budget_rectified = rectify_thinking_budget(&mut provider_body);
                            if !budget_rectified.applied {
                                log::warn!(
                                    "[{app_type_str}] [RECT-014] budget 整流器触发但无可整流内容，不做无意义重试"
                                );
                                return Err(self
                                    .finish_neutral_failure(
                                        e,
                                        provider,
                                        app_type_str,
                                        used_half_open_permit,
                                    )
                                    .await);
                            }

                            log::info!(
                                "[{}] [RECT-010] thinking budget 整流器触发, before_max_tokens={:?}, before_budget_tokens={:?}, after_max_tokens={:?}, after_budget_tokens={:?}",
                                app_type_str,
                                budget_rectified.before.max_tokens,
                                budget_rectified.before.thinking_budget_tokens,
                                budget_rectified.after.max_tokens,
                                budget_rectified.after.thinking_budget_tokens
                            );

                            let _ = std::mem::replace(&mut budget_rectifier_retried, true);

                            // 使用同一供应商重试（不计入熔断器）
                            match self
                                .forward(
                                    app_type,
                                    &method,
                                    provider,
                                    endpoint,
                                    &provider_body,
                                    &headers,
                                    &extensions,
                                    adapter.as_ref(),
                                )
                                .await
                            {
                                Ok(forwarded) => {
                                    log::info!("[{app_type_str}] [RECT-011] budget 整流重试成功");
                                    return Ok(self
                                        .finish_success(
                                            provider,
                                            app_type_str,
                                            used_half_open_permit,
                                            forwarded,
                                        )
                                        .await);
                                }
                                Err(retry_err) => {
                                    log::warn!(
                                        "[{app_type_str}] [RECT-012] budget 整流重试仍失败: {}",
                                        summarize_proxy_error(&retry_err)
                                    );
                                    if let Some(err) = self
                                        .handle_rectifier_retry_failure(
                                            retry_err,
                                            provider,
                                            app_type_str,
                                            used_half_open_permit,
                                            "budget 整流",
                                            &mut last_error,
                                            &mut last_provider,
                                        )
                                        .await
                                    {
                                        return Err(err);
                                    }
                                    continue;
                                }
                            }
                        }
                    }

                    if signature_rectifier_non_retryable_client_error {
                        return Err(self
                            .finish_neutral_failure(
                                e,
                                provider,
                                app_type_str,
                                used_half_open_permit,
                            )
                            .await);
                    }

                    // 先分类错误，决定是否计入 provider 健康度
                    // —— NonRetryable / ClientAbort 是客户端层错误，无论换哪家 provider 都会被拒绝，
                    //    不应污染熔断器和数据库健康度（与 release_permit_neutral 同语义）。
                    let category = self.categorize_proxy_error(&e, provider);

                    match category {
                        ErrorCategory::Retryable => {
                            // 可重试：真正的 provider 故障 → 记录失败并更新熔断器/DB 健康度
                            self.record_provider_failure(
                                provider,
                                app_type_str,
                                used_half_open_permit,
                                &e,
                                format!(
                                    "Provider {} 失败: {}",
                                    provider.name,
                                    summarize_proxy_error(&e)
                                ),
                            )
                            .await;

                            log_retryable_failure(
                                app_type_str,
                                &provider.name,
                                attempted_providers,
                                providers.len(),
                                &e,
                            );

                            last_error = Some(e);
                            last_provider = Some(provider.clone());
                            break;
                        }
                        ErrorCategory::NonRetryable | ErrorCategory::ClientAbort => {
                            // 不可重试：客户端层错误或客户端断连 → 不污染健康度，仅释放 HalfOpen permit
                            return Err(self
                                .finish_neutral_failure(
                                    e,
                                    provider,
                                    app_type_str,
                                    used_half_open_permit,
                                )
                                .await);
                        }
                    }
                }
            }
        }

        if attempted_providers == 0 {
            // providers 列表非空，但全部被熔断器拒绝（典型：HalfOpen 探测名额被占用）
            self.record_failed_request("所有供应商暂时不可用（熔断器限制）".to_string())
                .await;
            return Err(ForwardError {
                error: ProxyError::NoAvailableProvider,
                provider: None,
            });
        }

        // 所有供应商都失败了
        self.record_failed_request("所有供应商都失败".to_string())
            .await;

        if let Some((log_code, log_message)) =
            build_terminal_failure_log(attempted_providers, providers.len(), last_error.as_ref())
        {
            log::warn!("[{app_type_str}] [{log_code}] {log_message}");
        }

        Err(ForwardError {
            error: last_error.unwrap_or(ProxyError::MaxRetriesExceeded),
            provider: last_provider,
        })
    }

    /// 反应式 media 重试判定：上游因图片输入报错后，是否应替换图片块并对同一供应商重试一次。
    ///
    /// 受 `enabled && request_media_fallback` 管辖；不涉及 `request_media_heuristic`——
    /// 这里是上游"实测"错误后的纯恢复，不是预测，故启发式开关与它无关。
    pub(super) fn media_retry_should_trigger(
        &self,
        adapter_name: &str,
        already_retried: bool,
        provider_body: &Value,
        error: &ProxyError,
    ) -> bool {
        matches!(adapter_name, "Claude" | "Codex")
            && self.rectifier_config.enabled
            && self.rectifier_config.request_media_fallback
            && !already_retried
            && crate::proxy::media_sanitizer::contains_image_blocks(provider_body)
            && crate::proxy::media_sanitizer::is_unsupported_image_error(error)
    }

    /// 反应式密文重试判定：原样转发的 Responses 上游拒绝了请求里别家签发的密文时，
    /// 返回要去掉哪些状态，对同一供应商重试一次。
    ///
    /// 转成 Chat / Anthropic 的上游收不到这些密文，不参与。受整流器总开关管辖。
    pub(super) fn opaque_state_retry_rejection(
        &self,
        app_type: &AppType,
        provider: &Provider,
        endpoint: &str,
        already_retried: bool,
        request: &Value,
        error: &ProxyError,
    ) -> Option<OpaqueStateRejection> {
        if already_retried
            || !matches!(app_type, AppType::Codex | AppType::GrokBuild)
            || crate::proxy::providers::should_convert_codex_responses_to_chat(provider, endpoint)
            || crate::proxy::providers::should_convert_codex_responses_to_anthropic(
                provider, endpoint,
            )
        {
            return None;
        }
        let codex_third_party = matches!(app_type, AppType::Codex)
            && !crate::proxy::providers::is_codex_official_provider(provider);
        detect_opaque_state_rejection(error, &self.rectifier_config, request, codex_third_party)
    }
}

/// 检测 Provider 是否为 Bedrock（通过 CLAUDE_CODE_USE_BEDROCK 环境变量判断）
fn is_bedrock_provider(provider: &Provider) -> bool {
    provider
        .settings_config
        .get("env")
        .and_then(|e| e.get("CLAUDE_CODE_USE_BEDROCK"))
        .and_then(|v| v.as_str())
        .map(|v| v == "1")
        .unwrap_or(false)
}
