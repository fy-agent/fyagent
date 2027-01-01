use super::*;

impl ProviderService {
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
}
