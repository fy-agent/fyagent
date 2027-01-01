use super::*;

impl RequestForwarder {
    // Only called once and only from the first unmodified attempt. No legacy
    // queue, automatic route persistence, transport fallback or rectification.
    pub(super) async fn try_authorized_backup(
        &self,
        ticket: &byok::Ticket,
        primary: &Provider,
        primary_half_open: bool,
        body: &Value,
    ) -> Option<Result<ForwardResult, ForwardError>> {
        if !self.router.backup_available(&ticket.backup_id).await {
            return None;
        }
        let permit = self
            .router
            .allow_provider_request(&ticket.backup_id, "codex")
            .await;
        if !permit.allowed {
            return None;
        }
        let Some(grant) = byok::charge(&self.router.db, primary, ticket) else {
            self.router
                .release_permit_neutral(&ticket.backup_id, "codex", permit.used_half_open_permit)
                .await;
            return None;
        };
        let (reply, outcome) = self.send_backup(&grant, body).await;
        let reply = if matches!(outcome, byok::Outcome::Unknown) {
            Err(ProxyError::ResultUnknown(grant.id.clone()))
        } else {
            reply
        };
        // A failed acknowledgement leaves the on-disk Unknown and blocks any
        // further debit for this authorization. Never send again to settle it.
        if byok::finish(&grant.id, outcome).is_err() {
            log::warn!("备用请求的结果尚待核对");
        }
        let _ = self
            .router
            .record_result(
                &primary.id,
                "codex",
                primary_half_open,
                false,
                Some("连接未建立".into()),
            )
            .await;
        self.status.write().await.failover_count += 1;
        let backup = grant.provider;
        Some(match reply {
            Ok(response) => {
                self.record_success_result(&backup.id, "codex", permit.used_half_open_permit)
                    .await;
                let mut status = self.status.write().await;
                status.success_requests += 1;
                status.last_error = None;
                refresh_success_rate(&mut status);
                Ok(ForwardResult {
                    response,
                    provider: backup,
                    claude_api_format: None,
                    outbound_model: body["model"].as_str().map(str::to_owned),
                    connection_guard: None,
                })
            }
            Err(error) => {
                self.record_provider_failure(
                    &backup,
                    "codex",
                    permit.used_half_open_permit,
                    &error,
                    summarize_proxy_error(&error),
                )
                .await;
                self.record_failed_request(summarize_proxy_error(&error))
                    .await;
                Err(ForwardError {
                    error,
                    provider: Some(backup),
                })
            }
        })
    }

    async fn send_backup(
        &self,
        grant: &byok::Grant,
        body: &Value,
    ) -> (Result<ProxyResponse, ProxyError>, byok::Outcome) {
        use byok::Outcome;
        let status = self.status.read().await;
        if let Ok(ip) = status.address.parse() {
            if let Err(e) = check_upstream_listener(&grant.url, SocketAddr::new(ip, status.port)) {
                return (Err(e), Outcome::NotSent);
            }
        }
        drop(status);
        let invalid = || {
            (
                Err(ProxyError::InvalidRequest("备用来源不可用".into())),
                Outcome::NotSent,
            )
        };
        let Some(key) = grant
            .provider
            .settings_config
            .pointer("/auth/OPENAI_API_KEY")
            .and_then(Value::as_str)
        else {
            return invalid();
        };
        if !self.router.allows_source("codex", &grant.provider) {
            return invalid();
        }
        let Ok(client) = crate::proxy::http_client::forwarding_client_for(&grant.url) else {
            return invalid();
        };
        // Construct the wire payload from the closed set instead of forwarding
        // inbound headers, session identifiers, credentials, or caller URLs.
        let mut request = client
            .post(&grant.url)
            .bearer_auth(key)
            .json(&serde_json::json!({
                "model":body["model"],"input":body["input"],"store":false
            }));
        if !self.non_streaming_timeout.is_zero() {
            request = request.timeout(self.non_streaming_timeout);
        }
        let response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                let mapped = map_reqwest_send_error(error);
                let outcome = if matches!(mapped, ProxyError::NotSent(_)) {
                    Outcome::NotSent
                } else {
                    Outcome::Unknown
                };
                return (Err(mapped), outcome);
            }
        };
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let outcome = if (400..500).contains(&status) && status != 408 {
                Outcome::Rejected
            } else {
                Outcome::Unknown
            };
            return (
                Err(ProxyError::UpstreamError { status, body: None }),
                outcome,
            );
        }
        match Self::checked_text_reply(ProxyResponse::Reqwest(response), body).await {
            Ok(reply) => (Ok(reply), Outcome::Received),
            Err(e) => (Err(e), Outcome::Unknown),
        }
    }

    pub(super) async fn uncertain_primary(
        &self,
        provider: &Provider,
        ticket: &byok::Ticket,
        half_open: bool,
    ) -> ForwardError {
        let id = byok::primary_unknown(ticket, &provider.id);
        let error = ProxyError::ResultUnknown(id);
        self.record_provider_failure(
            provider,
            "codex",
            half_open,
            &error,
            summarize_proxy_error(&error),
        )
        .await;
        self.record_failed_request(summarize_proxy_error(&error))
            .await;
        ForwardError {
            error,
            provider: Some(provider.clone()),
        }
    }
}
