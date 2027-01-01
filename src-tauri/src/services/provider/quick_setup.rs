use super::*;

impl ProviderService {
    pub(super) fn quick_setup_persisted_provider_matches(
        db: &crate::database::Database,
        expected: &Provider,
        persisted: &Provider,
    ) -> Result<bool, AppError> {
        let expected = ProviderCredentials::comparison(db, expected, persisted)?;
        // Compare every persisted provider field, including custom endpoints
        // stored in the companion table, so an imported SQLite trigger cannot
        // alter a credential, endpoint, model, or other provider field while
        // still letting quick setup report success.
        let expected_meta = serde_json::to_value(expected.meta.clone().unwrap_or_default())
            .map_err(|error| AppError::Database(error.to_string()))?;
        let persisted_meta = serde_json::to_value(persisted.meta.clone().unwrap_or_default())
            .map_err(|error| AppError::Database(error.to_string()))?;

        Ok(expected.id == persisted.id
            && expected.name == persisted.name
            && expected.settings_config == persisted.settings_config
            && expected.website_url == persisted.website_url
            && expected.category == persisted.category
            && expected.created_at == persisted.created_at
            && expected.sort_index == persisted.sort_index
            && expected.notes == persisted.notes
            && expected_meta == persisted_meta
            && expected.icon == persisted.icon
            && expected.icon_color == persisted.icon_color
            && expected.in_failover_queue == persisted.in_failover_queue)
    }

    pub(super) fn reject_quick_setup_secret_collisions(
        app_type: &AppType,
        provider: &Provider,
    ) -> Result<(), AppError> {
        let grok_api_key = match app_type {
            AppType::GrokBuild => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(crate::grok_config::extract_inline_api_key),
            _ => None,
        };
        let api_key = match app_type {
            AppType::Claude => provider
                .settings_config
                .pointer("/env/ANTHROPIC_AUTH_TOKEN")
                .and_then(Value::as_str),
            AppType::Codex => provider
                .settings_config
                .pointer("/auth/OPENAI_API_KEY")
                .and_then(Value::as_str),
            AppType::GrokBuild => grok_api_key.as_deref(),
            _ => None,
        }
        .map(str::trim)
        .filter(|value| !value.is_empty());
        let model_id = match app_type {
            AppType::Claude => provider
                .settings_config
                .pointer("/env/ANTHROPIC_MODEL")
                .and_then(Value::as_str)
                .map(str::trim)
                .map(str::to_string),
            AppType::Codex => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(crate::codex_config::codex_top_level_model)
                .map(|value| value.trim().to_string()),
            AppType::GrokBuild => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(|config| {
                    config
                        .parse::<toml_edit::DocumentMut>()
                        .ok()?
                        .get("models")?
                        .get("default")?
                        .as_str()
                        .map(str::to_string)
                }),
            _ => None,
        };

        if api_key.is_some_and(|api_key| {
            provider.id.trim().contains(api_key)
                || provider.name.trim().contains(api_key)
                || model_id
                    .as_deref()
                    .is_some_and(|model_id| model_id.contains(api_key))
        }) {
            return Err(AppError::Message(
                "Provider quick setup contains a sensitive-field collision".to_string(),
            ));
        }
        Ok(())
    }

    pub(super) fn validate_quick_setup_base_url(
        app_type: &AppType,
        provider: &Provider,
    ) -> Result<(), AppError> {
        let raw = match app_type {
            AppType::Claude => provider
                .settings_config
                .pointer("/env/ANTHROPIC_BASE_URL")
                .and_then(Value::as_str)
                .map(str::to_string),
            AppType::Codex => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(|config| config.parse::<toml_edit::DocumentMut>().ok())
                .and_then(|document| {
                    document
                        .get("model_providers")?
                        .get("custom")?
                        .get("base_url")?
                        .as_str()
                        .map(str::to_string)
                }),
            AppType::GrokBuild => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(crate::grok_config::extract_base_url),
            _ => None,
        }
        .ok_or_else(|| AppError::Message("Provider quick setup URL is invalid".to_string()))?;
        let parsed = url::Url::parse(raw.trim())
            .map_err(|_| AppError::Message("Provider quick setup URL is invalid".to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(AppError::Message(
                "Provider quick setup URL is invalid".to_string(),
            ));
        }
        let grok_api_key = match app_type {
            AppType::GrokBuild => provider
                .settings_config
                .get("config")
                .and_then(Value::as_str)
                .and_then(crate::grok_config::extract_inline_api_key),
            _ => None,
        };
        let api_key = match app_type {
            AppType::Claude => provider
                .settings_config
                .pointer("/env/ANTHROPIC_AUTH_TOKEN")
                .and_then(Value::as_str),
            AppType::Codex => provider
                .settings_config
                .pointer("/auth/OPENAI_API_KEY")
                .and_then(Value::as_str),
            AppType::GrokBuild => grok_api_key.as_deref(),
            _ => None,
        }
        .map(str::trim)
        .filter(|value| !value.is_empty());
        if let Some(api_key) = api_key {
            let credential_host = api_key.to_ascii_lowercase();
            let host_collision = parsed
                .host_str()
                .is_some_and(|host| host.contains(&credential_host));
            let path_collision = parsed.path_segments().is_some_and(|segments| {
                segments.into_iter().any(|segment| {
                    percent_decode_url_segment(segment)
                        .is_some_and(|decoded| decoded.contains(api_key))
                        || segment.contains(api_key)
                })
            });
            if host_collision || path_collision {
                return Err(AppError::Message(
                    "Provider quick setup URL is invalid".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Derive non-sensitive warning codes for the exact normalized quick-setup
    /// request while its per-app guard is still held. The reserved Provider ID
    /// is intentionally reused across requests, so a command-layer reread after
    /// releasing the guard could otherwise attribute a later writer's warnings
    /// to this response.
    pub(super) fn quick_setup_warning_codes(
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

    /// Atomically store and activate a Claude/Codex quick-setup provider while
    /// holding the same per-app guard used by provider switches and takeover.
    /// All fallible live preparation happens before the provider row/current
    /// selection commit; any later failure compensates DB, settings, backup,
    /// and credential-file state from exact pre-mutation snapshots.
    pub fn apply_quick_setup(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        Self::apply_quick_setup_checked(state, app_type, provider, || true)
    }
    pub(super) fn apply_quick_setup_checked(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
        admitted: impl FnOnce() -> bool,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        if !matches!(
            app_type,
            AppType::Claude | AppType::Codex | AppType::GrokBuild
        ) {
            return Err(QuickSetupApplyError::invalid_input());
        }
        let reserved_id = match app_type {
            AppType::Claude => QUICK_SETUP_CLAUDE_PROVIDER_ID,
            AppType::Codex => QUICK_SETUP_CODEX_PROVIDER_ID,
            AppType::GrokBuild => QUICK_SETUP_GROKBUILD_PROVIDER_ID,
            _ => unreachable!("quick setup app allowlist was checked above"),
        };
        if provider.id != reserved_id {
            return Err(QuickSetupApplyError::invalid_input());
        }
        Self::reject_quick_setup_secret_collisions(&app_type, &provider)
            .map_err(QuickSetupApplyError::before_write)?;
        Self::validate_quick_setup_base_url(&app_type, &provider)
            .map_err(QuickSetupApplyError::before_write)?;

        let _transaction = crate::services::change_snapshot::transaction_lock()
            .map_err(|e| QuickSetupApplyError::at(Stage::Lock, e, Outcome::NotWritten))?;
        let _guard =
            futures::executor::block_on(state.proxy_service.lock_switch_for_app(app_type.as_str()));
        #[cfg(test)]
        if batch_setup::EDIT_WAITING_TARGET.replace(false) {
            std::fs::write(
                crate::codex_config::get_codex_config_path(),
                "model='later-change'",
            )
            .unwrap();
        }
        if !admitted() {
            return Err(QuickSetupApplyError::at(
                Stage::Readback,
                AppError::Conflict("配置已变化，请重新预览".into()),
                Outcome::NotWritten,
            ));
        }
        let _scope = crate::config::file_mutation_scope();
        let mut snapshot = snapshot::Capture::start(
            state,
            app_type.as_str(),
            "model_save",
            provider.uses_subscription_proxy(),
            Some(&provider.name),
            &[&provider.id],
            false,
        )
        .map_err(|e| QuickSetupApplyError::at(Stage::Snapshot, e, Outcome::NotWritten))?;
        let mut result = match Self::apply_quick_setup_locked(state, app_type, provider) {
            Ok(result) => result,
            Err(error) => {
                if error.code != QuickSetupApplyFailureCode::ApplyFailedRolledBack {
                    snapshot.preserve_staged();
                }
                return Err(error);
            }
        };
        let staged_id = snapshot.staged_id();
        result.snapshot_id = snapshot.finish(state).map_err(|error| {
            if matches!(&error, AppError::Config(code) if code == "snapshot_observation_failed") {
                let mut failure =
                    QuickSetupApplyError::at(Stage::Readback, error, Outcome::Unknown);
                failure.snapshot_id = Some(staged_id);
                failure
            } else {
                QuickSetupApplyError::at(Stage::Snapshot, error, Outcome::Unknown)
            }
        })?;
        Ok(result)
    }

    /// Legacy request-bearing IPC may no longer authorize a Claude file write.
    /// Internal activation callers keep their existing domain transaction.
    pub fn apply_legacy_quick_setup(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        if app_type == AppType::Claude {
            return Err(QuickSetupApplyError::invalid_input());
        }
        Self::apply_quick_setup(state, app_type, provider)
    }

    /// Quick Setup writer for callers that already hold the per-app mutation
    /// guard. Change Plan upsert reuses this so admission and the single write
    /// stay under one lock without re-entering `lock_switch_for_app`.
    pub(crate) fn apply_quick_setup_with_lock_held(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        Self::apply_quick_setup_locked(state, app_type, provider)
    }

    pub(super) fn apply_quick_setup_locked(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        let _managed_activation = provider.uses_subscription_proxy().then(|| {
            futures::executor::block_on(state.proxy_service.lock_managed_activation(&app_type))
        });
        if app_type == AppType::OpenCode {
            return Err(QuickSetupApplyError::invalid_input());
        }
        Self::apply_provider_activation_transaction_locked(state, app_type, provider)
    }
}
