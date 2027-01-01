use super::*;

impl ProxyService {
    /// Read-only local evidence, not an upstream entitlement/health probe.
    /// None means a transition/read could not be observed consistently.
    pub(crate) fn observe_managed_account_route(
        &self,
        auth_kind: &str,
        legacy_account_id: &str,
        is_default: bool,
    ) -> Option<bool> {
        let _activation = self.managed_activation_lock.try_lock().ok()?;
        let server = self.server.try_read().ok()?;
        let Some(server) = server.as_ref() else {
            return Some(false);
        };
        let status = server.try_listener_status()?;
        if !status.running || status.port == 0 {
            return Some(false);
        }
        let address = status.address.parse::<std::net::IpAddr>().ok()?;
        if !address.is_loopback() {
            return Some(false);
        }
        let proxy_url = format!("http://{}", std::net::SocketAddr::new(address, status.port));
        let codex_url = format!("{proxy_url}/v1");
        let mut unreadable = false;
        for app in [
            AppType::Claude,
            AppType::Codex,
            AppType::GrokBuild,
            AppType::OpenCode,
        ] {
            // The normal selector repairs stale preferences. Observation must
            // preserve them and report an inconsistent selection as unknown.
            let selected = crate::settings::get_current_provider(&app)
                .map(|id| Ok(Some(id)))
                .unwrap_or_else(|| self.db.get_current_provider(app.as_str()));
            let selected = match selected {
                Ok(Some(selected)) => selected,
                Ok(None) => continue,
                Err(_) => {
                    unreadable = true;
                    continue;
                }
            };
            let provider = match self.db.get_provider_by_id(&selected, app.as_str()) {
                Ok(Some(provider)) => provider,
                // A stale target cannot hide a proven route on another Agent.
                // If none is proven, the combined observation remains unknown.
                Ok(None) | Err(_) => {
                    unreadable = true;
                    continue;
                }
            };
            let matches_kind = match auth_kind {
                "codex_oauth" => provider.is_codex_oauth(),
                "xai_oauth" => provider.is_xai_oauth(),
                _ => false,
            };
            if !matches_kind {
                continue;
            }
            let account = provider
                .meta
                .as_ref()
                .and_then(|meta| meta.managed_account_id_for(auth_kind));
            if !account
                .as_deref()
                .map_or(is_default, |account| account == legacy_account_id)
            {
                continue;
            }
            // A paused subscription keeps its file projection and shared
            // listener. Only count routes that can still admit this account.
            if !crate::services::experimental_subscriptions::allowed(
                &self.db,
                app.as_str(),
                &provider,
            ) {
                continue;
            }
            // OpenCode comparison needs the captured binding. Its general
            // lifecycle helper resolves (and can repair) current selection.
            let route = if app == AppType::OpenCode {
                if self.db.get_proxy_flags_sync("opencode").0 {
                    self.opencode_matches_provider(&provider, &proxy_url)
                } else {
                    Ok(false)
                }
            } else {
                self.live_takeover_matches_proxy_urls(&app, &proxy_url, &codex_url)
            };
            match route {
                Ok(true) => return Some(true),
                Ok(false) => {}
                Err(_) => unreadable = true,
            }
        }
        match crate::services::workbuddy::subscription::observe_connected_binding(
            &self.db,
            auth_kind,
            legacy_account_id,
            status.port,
        ) {
            Ok(Some(true)) => return Some(true),
            Ok(Some(false) | None) => {}
            Err(()) => unreadable = true,
        }
        if unreadable {
            None
        } else {
            Some(false)
        }
    }

    /// Provider callers already hold their per-app switch guard. The fixed
    /// app -> activation -> start order serializes ownership of the shared
    /// listener until both the logical commit and any compensation finish.
    pub(crate) async fn lock_managed_activation(
        &self,
        _app: &AppType,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        #[cfg(test)]
        self.observe_managed_activation(_app, "waiting")
            .expect("waiting hook must not inject an error");
        self.managed_activation_lock.clone().lock_owned().await
    }

    #[cfg(test)]
    pub(crate) fn set_managed_activation_test_hook(&self, hook: Option<ManagedActivationTestHook>) {
        *self.managed_activation_test_hook.lock().unwrap() = hook;
    }

    #[cfg(test)]
    pub(super) fn observe_managed_activation(
        &self,
        app: &AppType,
        phase: &str,
    ) -> Result<(), String> {
        let hook = self.managed_activation_test_hook.lock().unwrap().clone();
        match hook {
            Some(hook) => hook(app.as_str(), phase),
            None => Ok(()),
        }
    }

    pub(crate) async fn managed_binding_is_current(
        &self,
        app: &AppType,
        provider: &Provider,
    ) -> Result<bool, String> {
        let db_current = self
            .db
            .get_current_provider(app.as_str())
            .map_err(|e| e.to_string())?;
        if db_current.as_deref() != Some(provider.id.as_str())
            || crate::settings::get_current_provider(app).as_deref() != Some(provider.id.as_str())
            || self.db.get_proxy_flags_sync(app.as_str()) != (true, false)
            || !self.is_running().await
        {
            return Ok(false);
        }
        let Some(backup) = self
            .db
            .get_live_backup_sync(app.as_str())
            .map_err(|e| e.to_string())?
        else {
            return Ok(false);
        };
        if *app == AppType::OpenCode {
            self.validate_opencode_managed_projection(provider)?;
            let (url, _) = self.build_proxy_urls().await?;
            return self.opencode_matches_provider(provider, &url);
        }
        self.validate_existing_managed_backup(app, &backup.original_config)?;
        self.live_takeover_matches_current_proxy(app).await
    }

    pub(crate) async fn snapshot_managed_takeover_runtime(
        &self,
        app: &AppType,
    ) -> Result<ManagedTakeoverRuntimeSnapshot, String> {
        Ok(ManagedTakeoverRuntimeSnapshot {
            global: self
                .db
                .get_global_proxy_config()
                .await
                .map_err(|e| e.to_string())?,
            app: self
                .db
                .get_proxy_config_for_app(app.as_str())
                .await
                .map_err(|e| e.to_string())?,
            was_running: self.is_running().await,
        })
    }

    /// Called under the Provider guard and its file/DB compensation snapshot.
    /// Unlike generic takeover, this never backfills outgoing live API keys
    /// into a newly selected managed Provider.
    pub(crate) async fn prepare_managed_takeover(
        &self,
        app: &AppType,
        provider: &Provider,
    ) -> Result<(), String> {
        let config = self
            .db
            .get_global_proxy_config()
            .await
            .map_err(|e| e.to_string())?;
        let loopback = config
            .listen_address
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback());
        if !loopback {
            return Err("Managed subscriptions require a loopback listener".into());
        }
        let info = self.start().await?;
        #[cfg(test)]
        self.observe_managed_activation(app, "started")?;
        if !info
            .address
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
        {
            return Err("The active subscription listener is not loopback".into());
        }
        let existing = match app {
            AppType::Claude if !get_claude_settings_path().exists() => json!({}),
            AppType::Claude => self.read_claude_live()?,
            AppType::Codex => self.read_codex_live()?,
            AppType::GrokBuild if !crate::grok_config::get_grok_config_path().exists() => {
                json!({"config": ""})
            }
            AppType::GrokBuild => self.read_grok_live()?,
            AppType::OpenCode => json!({}),
            _ => return Err("Managed takeover target is unsupported".into()),
        };
        if *app != AppType::OpenCode {
            let backup = self
                .db
                .get_live_backup(app.as_str())
                .await
                .map_err(|e| e.to_string())?;
            if let Some(backup) = backup {
                self.validate_existing_managed_backup(app, &backup.original_config)?;
            } else {
                self.db
                    .save_live_backup(
                        app.as_str(),
                        &serde_json::to_string(&existing).map_err(|e| e.to_string())?,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
        let before_files = if *app != AppType::OpenCode {
            self.mark_managed_restore_proof(app, None)?;
            Some(Self::managed_restore_files(app)?)
        } else {
            None
        };
        match app {
            AppType::Claude => {
                let mut projected = existing;
                let (url, _) = self.build_proxy_urls().await?;
                Self::apply_claude_takeover_fields_for_provider(&mut projected, &url, provider);
                self.write_claude_live(&projected)?;
                if self.read_claude_live()? != projected {
                    return Err("Claude subscription configuration readback failed".into());
                }
            }
            AppType::Codex => {
                self.sync_codex_live_from_provider_while_proxy_active(provider)
                    .await?
            }
            AppType::GrokBuild => {
                self.sync_grok_live_from_provider_while_proxy_active(provider)
                    .await?
            }
            AppType::OpenCode => {
                let (url, _) = self.build_proxy_urls().await?;
                self.project_opencode_managed_locked(provider, &url)?;
            }
            _ => unreachable!(),
        }
        let endpoint_matches = if *app == AppType::OpenCode {
            let (url, _) = self.build_proxy_urls().await?;
            self.opencode_matches_provider(provider, &url)?
        } else {
            self.live_takeover_matches_current_proxy(app).await?
        };
        if !endpoint_matches {
            return Err("Subscription endpoint readback failed".into());
        }
        let mut app_config = self
            .db
            .get_proxy_config_for_app(app.as_str())
            .await
            .map_err(|e| e.to_string())?;
        app_config.enabled = true;
        // A subscription binding must not silently fall through to a paid API
        // key provider when authorization or the subscription upstream fails.
        app_config.auto_failover_enabled = false;
        self.db
            .update_proxy_config_for_app(app_config)
            .await
            .map_err(|e| e.to_string())?;
        let observed = self
            .db
            .get_proxy_config_for_app(app.as_str())
            .await
            .map_err(|e| e.to_string())?;
        if !observed.enabled || observed.auto_failover_enabled {
            return Err("Subscription routing state readback failed".into());
        }
        #[cfg(test)]
        self.observe_managed_activation(app, "before_proof")?;
        if let Some(before) = before_files {
            self.mark_managed_restore_proof(app, Some(Self::managed_written_files(app, before)?))?;
        } else {
            self.validate_opencode_managed_projection(provider)?;
        }
        #[cfg(test)]
        self.observe_managed_activation(app, "projected")?;
        Ok(())
    }

    /// Undo compensation may need to re-open the listener that this undo
    /// just stopped. Its captured global config contains the resolved port.
    pub(crate) async fn restore_provider_snapshot_runtime(
        &self,
        snapshot: &ManagedTakeoverRuntimeSnapshot,
    ) -> Result<(), String> {
        let prev_was_running = self.is_running().await;
        let prev_global = self
            .db
            .read_global_proxy_config()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "missing global proxy config".to_string())?;
        let prev_app = self
            .db
            .read_proxy_config_for_app(&snapshot.app.app_type)
            .map_err(|error| error.to_string())?;

        let mut global_written = false;
        let mut started_listener = false;
        let mut app_written = false;

        let outcome: Result<(), String> = async {
            if snapshot.was_running && !prev_was_running {
                self.db
                    .update_global_proxy_config(snapshot.global.clone())
                    .await
                    .map_err(|error| error.to_string())?;
                global_written = true;
                self.start().await?;
                started_listener = true;
            }
            self.db
                .update_proxy_config_for_app(snapshot.app.clone())
                .await
                .map_err(|error| error.to_string())?;
            app_written = true;
            let another_active = self
                .db
                .is_live_takeover_active()
                .await
                .map_err(|error| error.to_string())?;
            if !snapshot.was_running && !another_active {
                if self.is_running().await {
                    global_written = true;
                    self.stop().await?;
                }
                self.db
                    .update_global_proxy_config(snapshot.global.clone())
                    .await
                    .map_err(|error| error.to_string())?;
                global_written = true;
                let observed = self
                    .db
                    .get_global_proxy_config()
                    .await
                    .map_err(|error| error.to_string())?;
                if serde_json::to_value(observed).map_err(|error| error.to_string())?
                    != serde_json::to_value(&snapshot.global).map_err(|error| error.to_string())?
                    || self.is_running().await
                {
                    return Err("Subscription global runtime rollback readback failed".into());
                }
            } else if snapshot.was_running && !self.is_running().await {
                return Err("Subscription listener rollback readback failed".into());
            }
            let observed = self
                .db
                .get_proxy_config_for_app(&snapshot.app.app_type)
                .await
                .map_err(|error| error.to_string())?;
            if serde_json::to_value(observed).map_err(|error| error.to_string())?
                != serde_json::to_value(&snapshot.app).map_err(|error| error.to_string())?
            {
                return Err("Subscription target runtime rollback readback failed".into());
            }
            Ok(())
        }
        .await;

        if let Err(error) = outcome {
            let mut failures = Vec::new();
            if started_listener {
                if let Err(stop_err) = self.stop().await {
                    failures.push(stop_err);
                }
            }
            if app_written {
                if let Some(prev_app) = prev_app {
                    if let Err(app_err) = self.db.update_proxy_config_for_app(prev_app).await {
                        failures.push(app_err.to_string());
                    }
                }
            }
            if global_written {
                if let Err(global_err) = self
                    .db
                    .update_global_proxy_config(prev_global.clone())
                    .await
                {
                    failures.push(global_err.to_string());
                }
            }
            if prev_was_running && !self.is_running().await {
                if let Err(start_err) = self.start().await {
                    failures.push(start_err);
                } else if !prev_global.proxy_enabled {
                    if let Err(global_err) = self.db.update_global_proxy_config(prev_global).await {
                        failures.push(global_err.to_string());
                    }
                }
            }
            if !failures.is_empty() {
                return Err(format!(
                    "{error}; runtime compensation failed: {}",
                    failures.join("; ")
                ));
            }
            return Err(error);
        }
        Ok(())
    }

    pub(crate) async fn restore_managed_takeover_runtime(
        &self,
        snapshot: &ManagedTakeoverRuntimeSnapshot,
    ) -> Result<(), String> {
        self.db
            .update_proxy_config_for_app(snapshot.app.clone())
            .await
            .map_err(|e| e.to_string())?;
        let another_active = self
            .db
            .is_live_takeover_active()
            .await
            .map_err(|e| e.to_string())?;
        if !snapshot.was_running && !another_active {
            if self.is_running().await {
                self.stop().await?;
            }
            self.db
                .update_global_proxy_config(snapshot.global.clone())
                .await
                .map_err(|e| e.to_string())?;
            let observed = self
                .db
                .get_global_proxy_config()
                .await
                .map_err(|e| e.to_string())?;
            if serde_json::to_value(observed).map_err(|e| e.to_string())?
                != serde_json::to_value(&snapshot.global).map_err(|e| e.to_string())?
                || self.is_running().await
            {
                return Err("Subscription global runtime rollback readback failed".into());
            }
        } else if snapshot.was_running && !self.is_running().await {
            return Err("Subscription listener rollback readback failed".into());
        }
        let observed = self
            .db
            .get_proxy_config_for_app(&snapshot.app.app_type)
            .await
            .map_err(|e| e.to_string())?;
        if serde_json::to_value(observed).map_err(|e| e.to_string())?
            != serde_json::to_value(&snapshot.app).map_err(|e| e.to_string())?
        {
            return Err("Subscription target runtime rollback readback failed".into());
        }
        Ok(())
    }
}
