use super::*;

enum SavedProxyConfig {
    Global(GlobalProxyConfig),
    Legacy(ProxyConfig),
}

impl SavedProxyConfig {
    async fn write(&self, db: &Database) -> Result<(), String> {
        match self {
            Self::Global(config) => db.update_global_proxy_config(config.clone()).await,
            Self::Legacy(config) => db.update_proxy_config(config.clone()).await,
        }
        .map_err(|e| format!("恢复原代理配置失败: {e}"))
    }
}

impl ProxyService {
    pub async fn regenerate_proxy_access_key(&self) -> Result<String, String> {
        let _restore_guard = crate::services::database_restore::restore_mutex()
            .lock()
            .await;
        let _start_guard = self.start_lock.lock().await;
        let server_guard = self.server.write().await;
        let key = self
            .db
            .regenerate_proxy_access_key()
            .map_err(|error| error.to_string())?;
        if let Some(server) = server_guard.as_ref() {
            server.update_access_key(key.clone()).await;
        }
        Ok(key)
    }

    /// Ensure the listener can recognize a WorkBuddy client key.
    ///
    /// The binding itself never stores this key. A running listener picks up
    /// the same value the next request will check.
    pub(crate) async fn sync_workbuddy_proxy_credential(&self) -> Result<(), String> {
        let key = self
            .db
            .ensure_proxy_access_key()
            .map_err(|error| error.to_string())?;
        if let Some(server) = self.server.read().await.as_ref() {
            server.update_access_key(key).await;
        }
        Ok(())
    }

    async fn restore_and_start(&self, previous: SavedProxyConfig) -> Result<ProxyServer, String> {
        previous.write(&self.db).await?;
        let config = self
            .db
            .get_proxy_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;
        self.start_with(&config).await
    }

    async fn start_with(&self, config: &ProxyConfig) -> Result<ProxyServer, String> {
        let app_handle = self.app_handle.read().await.clone();
        let server = ProxyServer::new(config.clone(), self.db.clone(), app_handle);
        let info = server.start().await.map_err(|e| e.to_string())?;
        if let Err(e) = self
            .persist_ephemeral_listen_port_if_needed(config, info.port)
            .await
        {
            let _ = server.stop().await;
            return Err(e);
        }
        Ok(server)
    }

    async fn apply_saved_config(
        &self,
        require_restart: bool,
        previous: SavedProxyConfig,
    ) -> Result<bool, String> {
        let mut server_guard = self.server.write().await;
        if server_guard.is_none() {
            return Ok(false);
        }
        let new_config = self
            .db
            .get_proxy_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;

        if !require_restart {
            if let Some(server) = server_guard.as_ref() {
                server.apply_runtime_config(&new_config).await;
                log::info!("代理配置已实时应用，无需重启代理服务器");
            }
            return Ok(false);
        }

        if let Some(server) = server_guard.take() {
            server
                .stop()
                .await
                .map_err(|e| format!("重启前停止代理服务器失败: {e}"))?;
        }

        let error = match self.start_with(&new_config).await {
            Ok(server) => {
                *server_guard = Some(server);
                log::info!("代理配置已更新，服务器已自动重启应用最新配置");
                drop(server_guard);
                for app in [
                    AppType::Claude,
                    AppType::Codex,
                    AppType::Gemini,
                    AppType::GrokBuild,
                ] {
                    self.reproject_takeover_live_config_if_enabled(&app).await?;
                }
                return Ok(true);
            }
            Err(error) => format!("重启代理服务器失败: {error}"),
        };

        log::warn!("{error}，恢复原配置并重新启动");
        match self.restore_and_start(previous).await {
            Ok(server) => {
                *server_guard = Some(server);
                Err(format!("{error}；已按原配置重新启动"))
            }
            Err(restore_error) => Err(format!("{error}；恢复原配置也失败: {restore_error}")),
        }
    }

    pub async fn update_global_config(&self, config: &GlobalProxyConfig) -> Result<bool, String> {
        let address = crate::proxy::server::validate_listen_address(&config.listen_address)
            .map_err(|error| error.to_string())?;
        if !address.is_loopback() {
            self.db
                .ensure_proxy_access_key()
                .map_err(|error| error.to_string())?;
        }
        let previous = self
            .db
            .get_global_proxy_config()
            .await
            .map_err(|e| format!("获取全局代理配置失败: {e}"))?;

        self.db
            .update_global_proxy_config(config.clone())
            .await
            .map_err(|e| format!("保存全局代理配置失败: {e}"))?;

        let require_restart = config.listen_address != previous.listen_address
            || config.listen_port != previous.listen_port;
        self.apply_saved_config(require_restart, SavedProxyConfig::Global(previous))
            .await
    }

    /// 获取服务器状态
    pub async fn get_status(&self) -> Result<ProxyStatus, String> {
        if let Some(server) = self.server.read().await.as_ref() {
            Ok(server.get_status().await)
        } else {
            // 服务器未运行时返回默认状态
            Ok(ProxyStatus {
                running: false,
                ..Default::default()
            })
        }
    }

    /// 获取代理配置
    pub async fn get_config(&self) -> Result<ProxyConfig, String> {
        self.db
            .get_proxy_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))
    }

    /// 更新代理配置
    pub async fn update_config(&self, config: &ProxyConfig) -> Result<bool, String> {
        let address = crate::proxy::server::validate_listen_address(&config.listen_address)
            .map_err(|error| error.to_string())?;
        if !address.is_loopback() {
            self.db
                .ensure_proxy_access_key()
                .map_err(|error| error.to_string())?;
        }
        // 记录旧配置用于判定是否需要重启
        let previous = self
            .db
            .get_proxy_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;

        // 保存到数据库（保持 live_takeover_active 状态不变）
        let mut new_config = config.clone();
        new_config.live_takeover_active = previous.live_takeover_active;

        self.db
            .update_proxy_config(new_config.clone())
            .await
            .map_err(|e| format!("保存代理配置失败: {e}"))?;

        // 判断是否需要重启（地址或端口变更）
        let require_restart = new_config.listen_address != previous.listen_address
            || new_config.listen_port != previous.listen_port;
        self.apply_saved_config(require_restart, SavedProxyConfig::Legacy(previous))
            .await
    }

    /// 检查服务器是否正在运行
    pub async fn is_running(&self) -> bool {
        self.server.read().await.is_some()
    }

    /// 热更新熔断器配置
    ///
    /// 如果代理服务器正在运行，将新配置应用到所有已创建的熔断器实例
    pub async fn update_circuit_breaker_configs(
        &self,
        config: crate::proxy::CircuitBreakerConfig,
    ) -> Result<(), String> {
        if let Some(server) = self.server.read().await.as_ref() {
            server.update_circuit_breaker_configs(config).await;
            log::info!("已热更新运行中的熔断器配置");
        } else {
            log::debug!("代理服务器未运行，熔断器配置将在下次启动时生效");
        }
        Ok(())
    }

    /// 热更新指定应用的熔断器配置
    pub async fn update_circuit_breaker_config_for_app(
        &self,
        app_type: &str,
        config: crate::proxy::CircuitBreakerConfig,
    ) -> Result<(), String> {
        if let Some(server) = self.server.read().await.as_ref() {
            server
                .update_circuit_breaker_config_for_app(app_type, config)
                .await;
            log::info!("已热更新 {app_type} 运行中的熔断器配置");
        } else {
            log::debug!("{app_type} 熔断器配置将在下次代理启动时生效");
        }
        Ok(())
    }

    /// 重置指定 Provider 的熔断器
    ///
    /// 如果代理服务器正在运行，立即重置内存中的熔断器状态
    pub async fn reset_provider_circuit_breaker(
        &self,
        provider_id: &str,
        app_type: &str,
    ) -> Result<(), String> {
        if let Some(server) = self.server.read().await.as_ref() {
            server
                .reset_provider_circuit_breaker(provider_id, app_type)
                .await;
            log::info!("已重置 Provider {provider_id} (app: {app_type}) 的熔断器");
        }
        Ok(())
    }
}
