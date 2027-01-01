use super::*;

impl ProviderService {
    /// Caller owns target and managed activation locks. OpenCode additionally
    /// owns its native config lock from revision admission through compensation.
    pub(super) fn apply_provider_activation_transaction_locked(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        Self::apply_provider_activation_with_claude_projection_locked(
            state, app_type, provider, None,
        )
    }

    pub(super) fn apply_provider_activation_with_claude_projection_locked(
        state: &AppState,
        app_type: AppType,
        provider: Provider,
        claude_projection: Option<&claude_write_projection::ClaudeWriteProjection>,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        Self::apply_activation_locked(state, app_type, provider, claude_projection, None)
    }

    pub(crate) fn activate_reviewed_codex(
        state: &AppState,
        provider: Provider,
        review: &PaletteWrite<'_>,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        Self::apply_activation_locked(state, AppType::Codex, provider, None, Some(review))
    }

    fn apply_activation_locked(
        state: &AppState,
        app_type: AppType,
        mut provider: Provider,
        claude_projection: Option<&claude_write_projection::ClaudeWriteProjection>,
        palette: Option<&PaletteWrite<'_>>,
    ) -> Result<ProviderMutationResult<SwitchResult>, QuickSetupApplyError> {
        let reuse = palette.is_some_and(|p| p.reuse);
        if !reuse {
            provider = ProviderCredentials::merge_edit(&state.db, app_type.as_str(), &provider)
                .map_err(QuickSetupApplyError::before_write)?;
        }
        let _file_scope = crate::config::file_mutation_scope();
        let existing_provider = state
            .db
            .get_provider_by_id(&provider.id, app_type.as_str())
            .map_err(QuickSetupApplyError::before_write)?;
        let local_current = crate::settings::snapshot_current_provider(&app_type)
            .map_err(QuickSetupApplyError::before_write)?;
        let db_current = state
            .db
            .activation_current_provider(app_type.as_str())
            .map_err(QuickSetupApplyError::before_write)?;
        let mut live_snapshots = match claude_projection {
            Some(projection) => projection.snapshots(),
            None => {
                snapshot_quick_setup_live(&app_type).map_err(QuickSetupApplyError::before_write)?
            }
        };
        let live_before = matches!(app_type, AppType::Codex)
            .then(read_codex_live_config_bytes)
            .transpose()
            .map_err(QuickSetupApplyError::before_write)?;
        let backup_before =
            futures::executor::block_on(state.db.get_live_backup(app_type.as_str()))
                .map_err(QuickSetupApplyError::before_write)?;

        if !reuse {
            Self::normalize_provider_if_claude(&app_type, &mut provider);
            Self::validate_provider_settings(&app_type, &provider)
                .map_err(QuickSetupApplyError::before_write)?;
            if matches!(app_type, AppType::Codex) {
                crate::codex_config::prepare_codex_provider_features_for_save(
                    &mut provider,
                    existing_provider.is_none(),
                )
                .map_err(QuickSetupApplyError::before_write)?;
            }
            normalize_provider_common_config_for_storage(
                state.db.as_ref(),
                &app_type,
                &mut provider,
            )
            .map_err(QuickSetupApplyError::before_write)?;
            Self::normalize_usage_script_credential_overrides(&app_type, &mut provider);
            if let Some(existing) = &existing_provider {
                // The provider DAO intentionally preserves this queue bit on an
                // update. Make that persistence rule part of the normalized value
                // verified below instead of treating it as trigger interference.
                provider.in_failover_queue = existing.in_failover_queue;
            }
        }
        let managed_subscription = provider.uses_subscription_proxy();
        if managed_subscription
            && (!Self::managed_proxy_account_is_ready(state, &provider)
                || (app_type == AppType::Codex
                    && !Self::managed_proxy_codex_shape_is_valid(&provider)))
        {
            return Err(QuickSetupApplyError::invalid_input());
        }
        let managed_runtime = managed_subscription
            .then(|| {
                futures::executor::block_on(
                    state
                        .proxy_service
                        .snapshot_managed_takeover_runtime(&app_type),
                )
            })
            .transpose()
            .map_err(|e| {
                QuickSetupApplyError::at(Stage::Snapshot, AppError::Message(e), Outcome::NotWritten)
            })?;
        let has_live_backup = backup_before.is_some();
        let live_taken_over = state
            .proxy_service
            .detect_takeover_in_live_config_for_app(&app_type);
        let should_prepare_takeover = has_live_backup || live_taken_over;

        if app_type == AppType::Claude
            && claude_projection.is_none()
            && !managed_subscription
            && !should_prepare_takeover
            && !McpService::get_all_servers(state)
                .map_err(QuickSetupApplyError::before_write)?
                .is_empty()
        {
            live_snapshots.push(
                QuickSetupFileSnapshot::capture(crate::config::get_claude_mcp_path())
                    .map_err(QuickSetupApplyError::before_write)?,
            );
        }

        if let Some(review) = palette {
            if review.reuse != existing_provider.is_some()
                || managed_subscription
                || should_prepare_takeover
                || crate::mode::current::is_proxy(&app_type)
                || !(review.valid)()
            {
                return Err(QuickSetupApplyError::invalid_input());
            }
            headers::guard_direct(&provider).map_err(|_| QuickSetupApplyError::invalid_input())?;
        }
        let mut header_commit = if app_type == AppType::Codex {
            if let Some(plan) = provider
                .meta
                .as_ref()
                .and_then(|m| m.native_header_plan.as_ref())
            {
                if managed_subscription || should_prepare_takeover {
                    return Err(QuickSetupApplyError::invalid_input());
                }
                let commit = headers::HeaderCommit::begin(state, &provider, plan).map_err(|e| {
                    QuickSetupApplyError::before_write(AppError::Message(e.safe_code()))
                })?;
                provider
                    .meta
                    .get_or_insert_with(Default::default)
                    .native_header_projection = Some(commit.projection.clone());
                Some(commit)
            } else {
                if is_quick_setup_provider_id(&app_type, &provider.id) {
                    headers::guard_direct(&provider).map_err(|e| {
                        QuickSetupApplyError::before_write(AppError::Message(e.safe_code()))
                    })?;
                }
                None
            }
        } else {
            None
        };
        let mut stage = Stage::Write;
        let mut written_provider = None;
        let mut local_written = false;
        let mut current_written = false;
        let selected = Some(provider.id.as_str());
        let mutation = (|| -> Result<(SwitchResult, Option<Vec<u8>>), AppError> {
            if let Some(review) = palette {
                // Selection must patch the exact reviewed route. A full direct
                // switch also owns unrelated user model and catalog settings.
                let projected = ProviderCredentials::resolve(&state.db, "codex", &provider)?;
                let _scope = crate::config::file_restore_scope(vec![(
                    crate::codex_config::get_codex_config_path(),
                    review.expected.clone(),
                )])?;
                if !(review.valid)() {
                    return Err(AppError::Conflict("config_external_change".into()));
                }
                live::write_quick_setup_codex_live(&projected)?;
            } else if managed_subscription {
                futures::executor::block_on(
                    state
                        .proxy_service
                        .prepare_managed_takeover(&app_type, &provider),
                )
                .map_err(AppError::Message)?;
            } else if should_prepare_takeover {
                stage = Stage::Backup;
                futures::executor::block_on(
                    state.proxy_service.update_live_backup_from_provider_inner(
                        app_type.as_str(),
                        &provider,
                        None,
                    ),
                )
                .map_err(|error| AppError::Message(format!("更新 Live 备份失败: {error}")))?;

                stage = Stage::Write;
                if matches!(app_type, AppType::Claude) {
                    if let Some(projection) = claude_projection {
                        projection.write_settings()?;
                    } else {
                        futures::executor::block_on(
                            state
                                .proxy_service
                                .sync_claude_live_from_provider_while_proxy_active(&provider),
                        )
                        .map_err(|error| {
                            AppError::Message(format!("同步 Claude Live 配置失败: {error}"))
                        })?;
                    }
                } else if live_taken_over {
                    futures::executor::block_on(
                        state
                            .proxy_service
                            .sync_codex_live_from_provider_while_proxy_active(&provider),
                    )
                    .map_err(|error| {
                        AppError::Message(format!("同步 Codex Live 配置失败: {error}"))
                    })?;
                } else {
                    write_live_with_common_config(state.db.as_ref(), &app_type, &provider)?;
                }
            } else if let Some(projection) = claude_projection {
                projection.write_settings()?;
            } else {
                write_live_with_common_config(state.db.as_ref(), &app_type, &provider)?;
            }

            // Observe final Codex bytes before logical commit or any runtime
            // projection. A failed observation therefore enters the same
            // compensation path without changing current/provider/router/MCP.
            stage = Stage::Readback;
            let _precommit_live_observation = read_quick_setup_live_after(&app_type)?;
            stage = Stage::Write;

            // Commit the exact normalized request provider only after every
            // fallible live/backup preparation and observation has succeeded.
            if !reuse {
                written_provider = Some(ProviderCredentials::save(
                    &state.db,
                    app_type.as_str(),
                    &provider,
                )?);
            }
            crate::settings::restore_current_provider(
                &app_type,
                local_current.as_deref(),
                selected,
            )?;
            local_written = local_current.as_deref() != selected;
            state.db.compare_exchange_current_provider(
                app_type.as_str(),
                db_current.as_deref(),
                selected,
            )?;
            current_written = db_current.as_deref() != selected;

            let mut result = SwitchResult::default();
            // Neither a palette patch nor a reviewed model switch authorizes
            // replacing user-edited MCP entries from the tool inventory.
            let reviewed_codex = app_type == AppType::Codex
                && crate::config::is_reviewed_file(&crate::codex_config::get_codex_config_path());
            if palette.is_none()
                && !reviewed_codex
                && !should_prepare_takeover
                && !managed_subscription
            {
                let mcp_result = match claude_projection {
                    Some(projection) => projection.write_root(),
                    None => McpService::sync_enabled_for_app_inner(state, &app_type),
                };
                if let Err(error) = mcp_result {
                    log::warn!(
                        "quick setup 后重投影 {app_type:?} MCP 失败（将在下次同步时自愈）: {error}"
                    );
                    result.warnings.push("mcp_sync_failed".to_string());
                }
            }
            // Current-marker updates and later database work can execute
            // imported SQLite triggers. Success is authoritative only after
            // rereading both the complete Provider row and DB current marker
            // after those trigger-sensitive statements have finished.
            stage = Stage::Readback;
            let persisted = state
                .db
                .get_provider_by_id(&provider.id, app_type.as_str())?
                .ok_or_else(|| {
                    AppError::Message(
                        "Provider quick setup persistence verification failed".to_string(),
                    )
                })?;
            if !Self::quick_setup_persisted_provider_matches(&state.db, &provider, &persisted)?
                || state
                    .db
                    .activation_current_provider(app_type.as_str())?
                    .as_deref()
                    != selected
                || crate::settings::snapshot_current_provider(&app_type)?.as_deref() != selected
            {
                return Err(AppError::Message(
                    "Provider quick setup persistence verification failed".to_string(),
                ));
            }
            // MCP shares Codex config.toml and the Provider write deliberately
            // replaces that file before reprojecting enabled MCP servers. The
            // mutation result must compare the caller's preimage with the
            // final bytes after that projection, not the intermediate file.
            let live_after = read_quick_setup_live_after(&app_type)?;
            if let Some(commit) = &mut header_commit {
                commit
                    .finish(
                        state,
                        &persisted,
                        live_after.as_deref().ok_or_else(|| {
                            AppError::Message("header_readback_unavailable".into())
                        })?,
                    )
                    .map_err(|e| AppError::Message(e.safe_code()))?;
            }
            Ok((result, live_after))
        })();

        let (value, live_after) = match mutation {
            Ok(value) => value,
            Err(primary) => {
                let mut rollback_errors = Vec::new();
                let owns_live = !managed_subscription
                    || app_type == AppType::Claude
                    || live_snapshots.iter().all(|snapshot| {
                        (app_type == AppType::Codex
                            && snapshot.path == crate::codex_config::get_codex_auth_path())
                            || snapshot.is_owned_by_current_operation().unwrap_or(false)
                    });
                if !owns_live {
                    rollback_errors.push(
                        "Managed target changed externally; recovery evidence retained".to_string(),
                    );
                }
                // Undo only completed writes. Restore the marker before the row:
                // deleting a selected provider would itself clear the marker.
                if current_written {
                    if let Err(error) = state.db.compare_exchange_current_provider(
                        app_type.as_str(),
                        selected,
                        db_current.as_deref(),
                    ) {
                        rollback_errors.push(format!("restore database current: {error}"));
                    }
                }
                if local_written {
                    if let Err(error) = crate::settings::restore_current_provider(
                        &app_type,
                        selected,
                        local_current.as_deref(),
                    ) {
                        rollback_errors.push(format!("restore local current: {error}"));
                    }
                }
                if let Some(written) = written_provider {
                    if let Err(error) = state.db.restore_provider_if_owned(
                        app_type.as_str(),
                        &written,
                        existing_provider.as_ref(),
                        db_current.as_deref() == selected,
                    ) {
                        rollback_errors.push(format!("restore provider: {error}"));
                    }
                }
                if owns_live {
                    let mut files_restored = true;
                    for snapshot in live_snapshots.iter().rev().filter(|snapshot| {
                        !(managed_subscription
                            && app_type == AppType::Codex
                            && snapshot.path == crate::codex_config::get_codex_auth_path())
                    }) {
                        if let Err(error) = snapshot.restore() {
                            files_restored = false;
                            rollback_errors.push(format!("restore live file: {error}"));
                        }
                    }
                    // Keep the recovery record until every file was restored;
                    // a late external writer cannot erase the only evidence.
                    if files_restored {
                        match &backup_before {
                            Some(backup) => {
                                if let Err(error) = futures::executor::block_on(
                                    state.db.restore_live_backup(backup),
                                ) {
                                    rollback_errors.push(format!("restore live backup: {error}"));
                                }
                            }
                            None => {
                                if let Err(error) = futures::executor::block_on(
                                    state.db.delete_live_backup(app_type.as_str()),
                                ) {
                                    rollback_errors.push(format!("remove live backup: {error}"));
                                }
                            }
                        }
                    }
                }
                if let Some(snapshot) = &managed_runtime {
                    if let Err(error) = futures::executor::block_on(
                        state
                            .proxy_service
                            .restore_managed_takeover_runtime(snapshot),
                    ) {
                        rollback_errors.push(format!("restore subscription runtime: {error}"));
                    }
                }

                match state.db.get_provider_by_id(&provider.id, app_type.as_str()) {
                    Ok(restored) => {
                        let matches = match (&existing_provider, restored.as_ref()) {
                            (None, None) => Ok(true),
                            (Some(expected), Some(actual)) => {
                                Self::quick_setup_persisted_provider_matches(
                                    &state.db, expected, actual,
                                )
                            }
                            _ => Ok(false),
                        };
                        match matches {
                            Ok(true) => {}
                            Ok(false) => rollback_errors
                                .push("provider rollback verification failed".to_string()),
                            Err(error) => rollback_errors
                                .push(format!("provider rollback verification failed: {error}")),
                        }
                    }
                    Err(error) => rollback_errors
                        .push(format!("provider rollback verification failed: {error}")),
                }
                match state.db.activation_current_provider(app_type.as_str()) {
                    Ok(restored) if restored == db_current => {}
                    Ok(_) => rollback_errors
                        .push("database current rollback verification failed".to_string()),
                    Err(error) => rollback_errors.push(format!(
                        "database current rollback verification failed: {error}"
                    )),
                }
                if !matches!(crate::settings::snapshot_current_provider(&app_type), Ok(restored) if restored == local_current)
                {
                    rollback_errors.push("local current rollback verification failed".to_string());
                }
                match futures::executor::block_on(state.db.get_live_backup(app_type.as_str())) {
                    Ok(restored)
                        if restored.as_ref().map(|backup| {
                            (
                                &backup.app_type,
                                &backup.original_config,
                                &backup.backed_up_at,
                            )
                        }) == backup_before.as_ref().map(|backup| {
                            (
                                &backup.app_type,
                                &backup.original_config,
                                &backup.backed_up_at,
                            )
                        }) => {}
                    Ok(_) => {
                        rollback_errors.push("live backup rollback verification failed".to_string())
                    }
                    Err(error) => rollback_errors
                        .push(format!("live backup rollback verification failed: {error}")),
                }
                for snapshot in &live_snapshots {
                    if managed_subscription
                        && app_type == AppType::Codex
                        && snapshot.path == crate::codex_config::get_codex_auth_path()
                    {
                        continue;
                    }
                    match snapshot.matches_current() {
                        Ok(true) => {}
                        Ok(false) => rollback_errors
                            .push("live file rollback verification failed".to_string()),
                        Err(error) => rollback_errors
                            .push(format!("live file rollback verification failed: {error}")),
                    }
                }
                if let Some(commit) = &mut header_commit {
                    if commit.abort(state, !rollback_errors.is_empty()).is_err() {
                        rollback_errors.push("header_cleanup_pending".to_owned());
                    }
                }
                return if rollback_errors.is_empty() {
                    Err(QuickSetupApplyError::at(
                        stage,
                        primary,
                        Outcome::RollbackVerified,
                    ))
                } else {
                    Err(QuickSetupApplyError::at(
                        Stage::Rollback,
                        primary,
                        Outcome::RollbackFailed,
                    ))
                };
            }
        };

        if header_commit.is_some() {
            // Never retain an approved draft or its decrypted values in runtime state.
            if let Some(meta) = provider.meta.as_mut() {
                meta.native_header_projection = None;
                meta.native_header_plan = None;
            }
        }
        // Runtime projection is non-fallible and follows all rollback-capable work.
        futures::executor::block_on(
            state
                .proxy_service
                .set_active_target_for_provider_inner(&app_type, &provider),
        );
        if app_type == AppType::Codex {
            ProviderCredentials::settle(&state.db);
        }
        Ok(ProviderMutationResult {
            snapshot_id: None,
            value,
            live_config_changed: live_before
                .zip(live_after)
                .is_some_and(|(before, after)| before != after),
            app: app_type.as_str().to_string(),
            warning_codes: Self::quick_setup_warning_codes(state, &app_type, &provider),
        })
    }
}
