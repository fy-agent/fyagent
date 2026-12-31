use super::*;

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
}
