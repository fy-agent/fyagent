use super::*;

impl ProviderService {
    pub(super) fn delete_current_codex_with_live_actions(
        state: &AppState,
        id: &str,
        local_current: Option<String>,
        db_current: Option<String>,
        clear_live: impl FnOnce() -> Result<(), AppError>,
        restore_live: impl Fn() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        // The live clear intentionally happens first. If it cannot be written,
        // neither current-provider source nor the database row is touched.
        clear_live()?;

        if let Err(error) = crate::settings::set_current_provider(&AppType::Codex, None) {
            let rollback_errors =
                rollback_current_codex_delete(state, &local_current, &db_current, restore_live);
            return Err(current_codex_delete_error(error, rollback_errors));
        }

        if let Err(error) = state.db.clear_current_provider(AppType::Codex.as_str()) {
            let rollback_errors =
                rollback_current_codex_delete(state, &local_current, &db_current, restore_live);
            return Err(current_codex_delete_error(error, rollback_errors));
        }

        if let Err(error) = state.db.delete_provider(AppType::Codex.as_str(), id) {
            let rollback_errors =
                rollback_current_codex_delete(state, &local_current, &db_current, restore_live);
            return Err(current_codex_delete_error(error, rollback_errors));
        }

        Ok(())
    }

    fn delete_current_codex_provider(
        state: &AppState,
        id: &str,
        local_current: Option<String>,
        db_current: Option<String>,
    ) -> Result<(), AppError> {
        if state
            .db
            .get_provider_by_id(id, AppType::Codex.as_str())?
            .is_none()
        {
            return Err(AppError::Message(format!("供应商 {id} 不存在")));
        }

        // A proxy takeover owns both the live projection and its backup. Do
        // not overwrite either from a provider deletion; the user must first
        // return the app to normal live-config ownership.
        let has_live_backup =
            futures::executor::block_on(state.db.get_live_backup(AppType::Codex.as_str()))?
                .is_some();
        let live_taken_over = state
            .proxy_service
            .detect_takeover_in_live_config_for_app(&AppType::Codex);
        if has_live_backup || live_taken_over {
            return Err(AppError::localized(
                "provider.delete.live_taken_over",
                "Live 配置当前处于代理接管状态，不能删除当前 Codex 供应商。请先关闭代理接管或恢复 Live 配置后重试。",
                "The live config is currently taken over by the proxy and the current Codex provider cannot be deleted. Disable proxy takeover or restore the live config before retrying.",
            ));
        }

        let snapshot = snapshot_codex_live_config()?;
        Self::delete_current_codex_with_live_actions(
            state,
            id,
            local_current,
            db_current,
            || clear_codex_live_config(&snapshot),
            || restore_codex_live_config(&snapshot),
        )
    }

    /// Delete a provider.
    ///
    /// Non-Codex apps keep the existing current-provider prohibition. A
    /// current Codex provider instead clears its live projection and both
    /// current-provider sources before the row is removed, with compensation
    /// for every failure after the live write.
    pub fn delete(state: &AppState, app_type: AppType, id: &str) -> Result<(), AppError> {
        let _mutation_guard = if matches!(app_type, AppType::Claude | AppType::Codex) {
            crate::mode::controller::lock_settled_blocking(state, &app_type)?
        } else {
            None
        };
        // Additive mode apps - no current provider concept
        if app_type.is_additive_mode() {
            // Single DB read shared across all additive-mode sub-paths below.
            let existing = state.db.get_provider_by_id(id, app_type.as_str())?;

            if matches!(app_type, AppType::OpenCode) {
                let provider_category = existing.as_ref().and_then(|p| p.category.clone());
                let omo_variant = match provider_category.as_deref() {
                    Some("omo") => Some(&crate::services::omo::STANDARD),
                    Some("omo-slim") => Some(&crate::services::omo::SLIM),
                    _ => None,
                };
                if let Some(variant) = omo_variant {
                    let was_current = state.db.is_omo_provider_current(
                        app_type.as_str(),
                        id,
                        variant.category,
                    )?;
                    state.db.delete_provider(app_type.as_str(), id)?;
                    if was_current {
                        crate::services::OmoService::delete_config_file(variant)?;
                    }
                    return Ok(());
                }
            }

            // Non-OMO path for both OpenCode and OpenClaw:
            // remove from live first (atomicity), then DB.
            //
            // Use check_live_config_exists rather than trusting the flag alone: the flag
            // can be stale (Some(false) for a provider that was written to live before the
            // live_config_managed flip was introduced). check_live_config_exists reads the
            // actual file when the flag is Some(false), so it handles historical data correctly.
            let live_managed = existing
                .as_ref()
                .and_then(Self::provider_live_config_managed);
            if Self::check_live_config_exists(&app_type, id, live_managed)? {
                match app_type {
                    AppType::OpenCode => remove_opencode_provider_from_live(id)?,
                    AppType::OpenClaw => remove_openclaw_provider_from_live(id)?,
                    AppType::Hermes => remove_hermes_provider_from_live(id)?,
                    _ => {}
                }
            }
            state.db.delete_provider(app_type.as_str(), id)?;
            return Ok(());
        }

        if matches!(app_type, AppType::Codex) {
            let local_current = crate::settings::get_current_provider(&app_type);
            let db_current = state.db.get_current_provider(app_type.as_str())?;
            if local_current.as_deref() == Some(id) || db_current.as_deref() == Some(id) {
                Self::delete_current_codex_provider(state, id, local_current, db_current)?;
                ProviderCredentials::settle(&state.db);
                return Ok(());
            }

            // 复用外层切换锁，先移出 Stack 并重写模型目录，成功后再删行。
            if crate::mode::stack::is_member(&app_type, id)? {
                futures::executor::block_on(crate::mode::controller::set_stack_member_locked(
                    state, &app_type, id, false,
                ))
                .map_err(AppError::Message)?;
            }

            state.db.delete_provider(app_type.as_str(), id)?;
            ProviderCredentials::settle(&state.db);
            return Ok(());
        }

        // For all remaining non-additive apps: check both local settings and database.
        let local_current = crate::settings::get_current_provider(&app_type);
        let db_current = state.db.get_current_provider(app_type.as_str())?;

        if local_current.as_deref() == Some(id) || db_current.as_deref() == Some(id) {
            return Err(AppError::Message(
                "无法删除当前正在使用的供应商".to_string(),
            ));
        }

        // Stack 名单里的先移出（和客户端文件同一个操作提交，key 留在登记簿里），成功了再删行。
        // 删行失败时它已经不在名单里，重新加入即可。
        if crate::mode::stack::is_member(&app_type, id)? {
            futures::executor::block_on(crate::mode::controller::set_stack_member_locked(
                state, &app_type, id, false,
            ))
            .map_err(AppError::Message)?;
        }

        state.db.delete_provider(app_type.as_str(), id)
    }

    /// Remove provider from live config only (for additive mode apps like OpenCode, OpenClaw)
    ///
    /// Does NOT delete from database - provider remains in the list.
    /// This is used when user wants to "remove" a provider from active config
    /// but keep it available for future use.
    pub fn remove_from_live_config(
        state: &AppState,
        app_type: AppType,
        id: &str,
    ) -> Result<(), AppError> {
        match app_type {
            AppType::OpenCode => {
                let provider_category = state
                    .db
                    .get_provider_by_id(id, app_type.as_str())?
                    .and_then(|p| p.category);

                let omo_variant = match provider_category.as_deref() {
                    Some("omo") => Some(&crate::services::omo::STANDARD),
                    Some("omo-slim") => Some(&crate::services::omo::SLIM),
                    _ => None,
                };
                if let Some(variant) = omo_variant {
                    state
                        .db
                        .clear_omo_provider_current(app_type.as_str(), id, variant.category)?;
                    let still_has_current = state
                        .db
                        .get_current_omo_provider("opencode", variant.category)?
                        .is_some();
                    if still_has_current {
                        crate::services::OmoService::write_config_to_file(state, variant)?;
                    } else {
                        crate::services::OmoService::delete_config_file(variant)?;
                    }
                } else {
                    remove_opencode_provider_from_live(id)?;
                }
            }
            AppType::OpenClaw => {
                remove_openclaw_provider_from_live(id)?;
            }
            AppType::Hermes => {
                remove_hermes_provider_from_live(id)?;
            }
            _ => {
                return Err(AppError::Message(format!(
                    "App {} does not support remove from live config",
                    app_type.as_str()
                )));
            }
        }

        if let Some(mut provider) = state.db.get_provider_by_id(id, app_type.as_str())? {
            Self::set_provider_live_config_managed(&mut provider, false);
            state.db.save_provider(app_type.as_str(), &provider)?;
        }

        Ok(())
    }
}
