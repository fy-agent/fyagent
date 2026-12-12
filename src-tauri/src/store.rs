use crate::codex_desktop_runtime::production_service;
use crate::database::Database;
use crate::proxy::providers::codex_oauth_auth::CodexOAuthManager;
use crate::services::{CodexDesktopService, ProxyService, UsageCache};
use std::sync::Arc;

/// 全局应用状态
#[derive(Clone)]
pub struct AppState {
    pub(crate) app_updater: Arc<crate::updater::AppUpdaterService>,
    pub db: Arc<Database>,
    pub proxy_service: ProxyService,
    pub usage_cache: Arc<UsageCache>,
    /// Process-local installer state. Its factory is inert: no metadata or
    /// package I/O is performed while constructing ordinary application state.
    pub codex_desktop_service: Arc<CodexDesktopService>,
    pub agent_action_jobs: Arc<crate::agent_install::AgentActionJobStore>,
    pub agent_auth_sessions: Arc<crate::agent_install::AgentAuthSessionStore>,
    pub agent_installation_inventory: Arc<crate::agent_install::AgentInstallationInventoryStore>,
    // Codex OAuth manager uses fine-grained internal locks. Methods take `&self`.
    pub codex_oauth_manager: Arc<CodexOAuthManager>,
}

impl AppState {
    /// 创建新的应用状态
    pub fn new(db: Arc<Database>) -> Self {
        let codex_oauth_manager =
            Arc::new(CodexOAuthManager::new(crate::config::get_app_config_dir()));
        Self::new_with_codex_oauth_manager(db, codex_oauth_manager)
    }

    pub(crate) fn new_with_codex_oauth_manager(
        db: Arc<Database>,
        codex_oauth_manager: Arc<CodexOAuthManager>,
    ) -> Self {
        let proxy_service =
            ProxyService::new_with_codex_oauth_manager(db.clone(), codex_oauth_manager.clone());

        Self {
            db,
            proxy_service,
            app_updater: Arc::new(crate::updater::AppUpdaterService::new()),
            usage_cache: Arc::new(UsageCache::new()),
            codex_desktop_service: Arc::new(production_service()),
            agent_action_jobs: Arc::new(crate::agent_install::AgentActionJobStore::new()),
            agent_auth_sessions: Arc::new(crate::agent_install::AgentAuthSessionStore::new()),
            agent_installation_inventory: Arc::new(
                crate::agent_install::AgentInstallationInventoryStore::new(),
            ),
            codex_oauth_manager,
        }
    }
}
