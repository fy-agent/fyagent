//! Explicit recovery classification registry for every Tauri IPC command (#508 AC-5).
//!
//! Every command registered in `tauri::generate_handler![]` is classified item-by-item in
//! [`COMMAND_REGISTRY`] without prefix heuristics:
//! - [`CommandPolicy::ReadOnly`]: proven side-effect-free observation, dialog picker, or
//!   in-memory validation/preview.
//! - [`UndoTier::Guarded`] (A): reversible only while post-write fingerprints still match;
//!   external drift is preserved rather than overwritten.
//! - [`UndoTier::Retain`] (B): unmanaged external/live ingestion where recovery preserves
//!   external edits on disk.
//! - [`UndoTier::AuditOnly`] (C): secret raw values, external OS/process/network side effects,
//!   mixed actions, or audit/telemetry mutations governed by domain autonomy.
//! - [`UndoTier::Dedicated`] (R): cross-directory migrations, whole-database restores, and
//!   `.fyagent-pack` / archive imports with dedicated baseline recovery flows.
//! - [`UndoTier::Inherit`]: batch, auto-sync, and undo-itself entrypoints inheriting the
//!   strictest bound of their constituent sub-operations.

#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum UndoTier {
    Guarded,
    Retain,
    AuditOnly,
    Dedicated,
    Inherit,
}

impl UndoTier {
    pub(crate) const ALL: [Self; 5] = [
        Self::Guarded,
        Self::Retain,
        Self::AuditOnly,
        Self::Dedicated,
        Self::Inherit,
    ];

    const fn is_standard_reversible_or_audit(self) -> bool {
        match self {
            Self::Guarded | Self::Retain | Self::AuditOnly => true,
            Self::Dedicated | Self::Inherit => false,
        }
    }

    const fn is_dedicated_or_audit(self) -> bool {
        match self {
            Self::Dedicated | Self::AuditOnly => true,
            Self::Guarded | Self::Retain | Self::Inherit => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum WriteDomain {
    /// 1. 模型、供应商、默认来源：受管字段、凭据引用、排序（A/B；秘密原值 C）
    ModelsAndProviders,
    /// 2. MCP 增删改（`upsert/delete`）、启停、分配：声明、目标映射、文件受管差量（A/B；外部执行副作用 C）
    Mcp,
    /// 3. Skills 安装、更新、卸载、分配：清单、版本锁、受管文件（A/B；安装脚本副作用 C）
    Skills,
    /// 4. 提示词增删改、启停、分发：内容版本、目标映射（A/B）
    Prompts,
    /// 5. 项目规则与客户端规则同步：内容、作用域、目标指纹（A/B；无备份物理删除保守归 C）
    ProjectAndClientRules,
    /// 6. 通用设置、路径与连接配置：设置差量、文件身份（A/B；跨目录迁移 R；外部/混合动作 C）
    SettingsPathsAndConnections,
    /// 7. 订阅绑定、退出、账号删除：受管投影、授权代次（受管投影 A/B；授权状态 C）
    SubscriptionAndAuth,
    /// 8. `.db` 整库恢复、`.fyagent-pack` 导入覆盖：恢复前自动业务基线备份、清单（R；安全代次与墓碑 C）
    DatabaseAndConfigPack,
    /// 9. 批量、自动同步、撤销自身：父操作及逐项检查点（继承各子域最严格限制）
    BatchSyncAndUndo,
    /// 10. 凭据轮换、审计记录、用量统计：非敏感结果摘要（C）
    CredentialAuditAndUsage,
}

impl WriteDomain {
    pub(crate) const ALL: [Self; 10] = [
        Self::ModelsAndProviders,
        Self::Mcp,
        Self::Skills,
        Self::Prompts,
        Self::ProjectAndClientRules,
        Self::SettingsPathsAndConnections,
        Self::SubscriptionAndAuth,
        Self::DatabaseAndConfigPack,
        Self::BatchSyncAndUndo,
        Self::CredentialAuditAndUsage,
    ];

    pub(crate) const fn allows_tier(self, tier: UndoTier) -> bool {
        match self {
            Self::ModelsAndProviders => tier.is_standard_reversible_or_audit(),
            Self::Mcp => tier.is_standard_reversible_or_audit(),
            Self::Skills => tier.is_standard_reversible_or_audit(),
            Self::Prompts => matches!(tier, UndoTier::Guarded | UndoTier::Retain),
            Self::ProjectAndClientRules => tier.is_standard_reversible_or_audit(),
            Self::SettingsPathsAndConnections => !matches!(tier, UndoTier::Inherit),
            Self::SubscriptionAndAuth => tier.is_standard_reversible_or_audit(),
            Self::DatabaseAndConfigPack => tier.is_dedicated_or_audit(),
            Self::BatchSyncAndUndo => matches!(tier, UndoTier::Inherit),
            Self::CredentialAuditAndUsage => matches!(tier, UndoTier::AuditOnly),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct WritePolicy {
    pub(crate) domain: WriteDomain,
    pub(crate) tier: UndoTier,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CommandPolicy {
    ReadOnly,
    Write(WritePolicy),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct CommandRegistryEntry {
    pub(crate) command: &'static str,
    pub(crate) policy: CommandPolicy,
}

const fn read_only(command: &'static str) -> CommandRegistryEntry {
    CommandRegistryEntry {
        command,
        policy: CommandPolicy::ReadOnly,
    }
}

const fn write(
    command_name: &'static str,
    domain: WriteDomain,
    tier: UndoTier,
) -> CommandRegistryEntry {
    let write_policy = WritePolicy { domain, tier };
    CommandRegistryEntry {
        command: command_name,
        policy: CommandPolicy::Write(write_policy),
    }
}

/// Exact command-policy lookup against [`COMMAND_REGISTRY`].
///
/// Returns:
/// - `Some(CommandPolicy::ReadOnly)` for explicitly audited read-only commands
/// - `Some(CommandPolicy::Write(_))` for explicitly classified write commands
/// - `None` for any unregistered command name (never inferred from prefixes)
pub(crate) fn policy_for(command: &str) -> Option<CommandPolicy> {
    COMMAND_REGISTRY
        .iter()
        .find(|entry| entry.command == command)
        .map(|entry| entry.policy)
}

#[rustfmt::skip]
pub(crate) const COMMAND_REGISTRY: &[CommandRegistryEntry] = &[
    // Config pack & agent catalog / auth / install readiness
    read_only("list_config_pack_candidates"),
    read_only("preview_config_pack_export"),
    read_only("preview_config_pack_import"),
    write("apply_config_pack_import", WriteDomain::DatabaseAndConfigPack, UndoTier::Dedicated),
    write("cancel_config_pack_preview", WriteDomain::DatabaseAndConfigPack, UndoTier::AuditOnly),
    read_only("pick_config_pack_file"),
    write("save_config_pack_export", WriteDomain::DatabaseAndConfigPack, UndoTier::AuditOnly),
    read_only("get_agent_catalog"),
    read_only("read_state_diagnostics"),
    read_only("get_agent_auth_observation"),
    write("start_agent_auth_session", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    read_only("get_agent_auth_session"),
    read_only("get_active_agent_auth_session"),
    write("stop_waiting_for_agent_auth", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    read_only("managed_auth_get_overview"),
    write("managed_auth_get_account_quota", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("managed_auth_start_login", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    read_only("managed_auth_get_login_session"),
    write("managed_auth_cancel_login", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("managed_auth_reopen_login", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("managed_auth_switch_login_method", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("managed_auth_set_default_account", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    read_only("managed_auth_preview_account_removal"),
    write("managed_auth_remove_account", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    read_only("managed_auth_preview_connection_action"),
    write("managed_auth_apply_connection_action", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    read_only("get_agent_install_readiness"),
    read_only("get_agent_installation_inventory"),
    read_only("get_agent_install_preflight"),
    write("start_agent_action", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("cancel_agent_action", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_agent_action_job"),

    // Change plans, change snapshots & bulk assignments
    write("create_codex_provider_switch_plan", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("create_codex_provider_upsert_plan", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("create_workbuddy_save_plan", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("create_workbuddy_subscription_plan", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("apply_change_plan", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    write("cancel_change_job", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("read_change_plan_receipts"),
    write("get_change_job", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("list_recoverable_change_jobs", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("preview_user_config_write"),
    read_only("preview_assignment_write"),
    write("apply_assignment_write", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    read_only("get_write_operation_receipt"),
    read_only("list_pending_assignments"),
    write("acknowledge_assignment", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    read_only("get_experimental_subscriptions"),
    read_only("list_experimental_subscription_bindings"),
    write("pause_experimental_subscription", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("set_experimental_subscriptions_visible", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("accept_experimental_subscription", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("disconnect_experimental_subscription", WriteDomain::SubscriptionAndAuth, UndoTier::Guarded),
    read_only("list_change_snapshots"),
    read_only("preview_interrupted_config"),
    write("keep_interrupted_config", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    read_only("preview_legacy_snapshot_cleanup"),
    write("confirm_legacy_snapshot_cleanup", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("managed_auth_confirm_login", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("undo_change_snapshot", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    write("batch_toggle_skill_app", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    write("batch_toggle_mcp_app", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),

    // External agents, QoderWork & TRAE Work
    read_only("get_external_agent_status"),
    write("launch_external_agent", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_qoderwork_hooks"),
    write("save_qoderwork_hooks", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("validate_traework_model_config"),
    write("test_traework_model_endpoint", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("cancel_traework_model_endpoint", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("get_traework_model_ids"),
    read_only("validate_external_mcp_config"),

    // Providers, managed bindings, Quick Setup & Claude Desktop
    read_only("get_providers"),
    read_only("get_current_provider"),
    read_only("get_provider_summary"),
    write("add_provider", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("add_provider_with_result", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("bind_xai_managed_provider", WriteDomain::SubscriptionAndAuth, UndoTier::Guarded),
    write("bind_managed_proxy_provider", WriteDomain::SubscriptionAndAuth, UndoTier::Guarded),
    write("bind_opencode_managed_proxy", WriteDomain::SubscriptionAndAuth, UndoTier::Guarded),
    write("apply_provider_quick_setup_with_result", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    read_only("preview_claude_quick_setup"),
    write("apply_claude_quick_setup_preview", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("update_provider", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("update_provider_with_result", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("delete_provider", WriteDomain::ModelsAndProviders, UndoTier::AuditOnly),
    write("delete_provider_with_result", WriteDomain::ModelsAndProviders, UndoTier::AuditOnly),
    write("remove_provider_from_live_config", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("switch_provider", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("switch_provider_with_result", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("import_default_config", WriteDomain::ModelsAndProviders, UndoTier::Retain),
    write("import_default_config_with_result", WriteDomain::ModelsAndProviders, UndoTier::Retain),
    read_only("analyze_codex_provider_features"),
    read_only("patch_codex_provider_features"),
    read_only("get_claude_desktop_status"),
    read_only("get_claude_desktop_default_routes"),
    write("import_claude_desktop_providers_from_claude", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("ensure_claude_desktop_official_provider", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("ensure_codex_official_provider", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("ensure_grokbuild_official_provider", WriteDomain::ModelsAndProviders, UndoTier::Guarded),

    // Config directories, common snippets, updater & settings
    read_only("get_claude_config_status"),
    read_only("get_config_status"),
    read_only("get_claude_code_config_path"),
    read_only("get_config_dir"),
    write("open_config_folder", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("pick_directory"),
    write("open_external", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_init_error"),
    read_only("get_runtime_privilege_status"),
    write("get_migration_result", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("get_skills_migration_result", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("get_app_config_path"),
    write("open_app_config_folder", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_claude_common_config_snippet"),
    write("set_claude_common_config_snippet", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("get_common_config_snippet"),
    write("set_common_config_snippet", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("extract_common_config_snippet"),
    read_only("read_live_provider_settings"),
    read_only("get_app_update_state"),
    write("check_app_update", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("skip_app_update_version", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    write("download_app_update", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("cancel_app_update_download", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("apply_app_update", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_updater_cache_info"),
    write("clear_updater_cache", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_settings"),
    read_only("get_first_use_guide_state"),
    write("dismiss_first_use_guide", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    read_only("get_user_home_dir"),
    write("save_settings", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("has_codex_unify_history_backup"),
    write("restore_codex_unified_history", WriteDomain::SettingsPathsAndConnections, UndoTier::Dedicated),
    read_only("get_rectifier_config"),
    write("set_rectifier_config", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    read_only("get_optimizer_config"),
    write("set_optimizer_config", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    read_only("get_copilot_optimizer_config"),
    write("set_copilot_optimizer_config", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    read_only("get_log_config"),
    write("set_log_config", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    write("restart_app", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("exit_app", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("is_portable_mode"),
    write("copy_text_to_clipboard", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),

    // Claude plugin & Claude MCP
    read_only("get_claude_plugin_status"),
    read_only("read_claude_plugin_config"),
    write("apply_claude_plugin_config", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("is_claude_plugin_applied"),
    write("apply_claude_onboarding_skip", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    write("clear_claude_onboarding_skip", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("get_claude_mcp_status"),
    read_only("read_claude_mcp_config"),
    write("upsert_claude_mcp_server", WriteDomain::Mcp, UndoTier::Guarded),
    write("delete_claude_mcp_server", WriteDomain::Mcp, UndoTier::Guarded),
    read_only("validate_mcp_command"),

    // Usage scripts & subscription / OAuth quota
    write("queryProviderUsage", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("testUsageScript", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("get_subscription_quota", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("get_codex_oauth_quota", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("get_codex_oauth_models", WriteDomain::ModelsAndProviders, UndoTier::AuditOnly),
    write("get_xai_oauth_models", WriteDomain::ModelsAndProviders, UndoTier::AuditOnly),
    write("get_xai_oauth_quota", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("get_coding_plan_quota"),
    read_only("get_balance"),

    // MCP (legacy config.json & unified)
    read_only("get_mcp_config"),
    write("upsert_mcp_server_in_config", WriteDomain::Mcp, UndoTier::Guarded),
    write("delete_mcp_server_in_config", WriteDomain::Mcp, UndoTier::Guarded),
    write("set_mcp_enabled", WriteDomain::Mcp, UndoTier::Guarded),
    read_only("get_mcp_servers"),
    read_only("probe_mcp_runtimes"),
    write("probe_remote_mcp_server", WriteDomain::Mcp, UndoTier::AuditOnly),
    write("upsert_mcp_server", WriteDomain::Mcp, UndoTier::Guarded),
    write("delete_mcp_server", WriteDomain::Mcp, UndoTier::Guarded),
    write("toggle_mcp_app", WriteDomain::Mcp, UndoTier::Guarded),
    write("import_mcp_from_apps", WriteDomain::Mcp, UndoTier::Retain),
    write("resync_mcp_to_apps", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),

    // Prompts & project profiles
    read_only("get_prompts"),
    write("upsert_prompt", WriteDomain::Prompts, UndoTier::Guarded),
    write("delete_prompt", WriteDomain::Prompts, UndoTier::Guarded),
    write("enable_prompt", WriteDomain::Prompts, UndoTier::Guarded),
    write("import_prompt_from_file", WriteDomain::Prompts, UndoTier::Retain),
    read_only("get_current_prompt_file_content"),
    read_only("list_profiles"),
    write("create_profile", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    write("update_profile", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    write("delete_profile", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    write("clear_current_profile", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    write("apply_profile", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),

    // Model discovery, OpenCode, Oh My Pi, batch setup, rotation & gateway templates
    read_only("fetch_models_for_config"),
    read_only("get_opencode_models"),
    read_only("get_opencode_model_snapshot"),
    read_only("fetch_opencode_provider_models"),
    write("save_opencode_models", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    read_only("read_omp_config"),
    read_only("preview_omp_save"),
    write("apply_omp_save", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    read_only("discover_omp_cli"),
    read_only("preview_batch_provider_setup"),
    write("apply_batch_provider_setup", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    read_only("get_model_health_overview"),
    read_only("preview_clone_model_config"),
    write("apply_clone_model_config", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    read_only("preview_api_key_rotation"),
    write("apply_api_key_rotation", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("list_custom_gateway_templates"),
    write("save_custom_gateway_template", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("delete_custom_gateway_template", WriteDomain::ModelsAndProviders, UndoTier::Guarded),

    // Workspace pack, SSH push, WSL sync & saved-model probes
    read_only("pick_workspace_pack_export_path"),
    read_only("pick_workspace_pack_file"),
    read_only("preview_workspace_pack_export"),
    write("export_workspace_pack", WriteDomain::DatabaseAndConfigPack, UndoTier::AuditOnly),
    read_only("inspect_workspace_pack"),
    write("apply_workspace_pack_import", WriteDomain::DatabaseAndConfigPack, UndoTier::Dedicated),
    read_only("list_ssh_hosts"),
    write("test_ssh_target", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("preview_ssh_config_push", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("apply_ssh_config_push", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("list_ssh_push_profiles"),
    write("save_ssh_push_profile", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    write("delete_ssh_push_profile", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    read_only("list_wsl_distros"),
    write("preview_wsl_config_sync", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("apply_wsl_config_sync", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_credential_vault_status"),
    write("manage_credential_vault", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("get_provider_header_summary"),
    write("retry_provider_headers", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("probe_codex_draft", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("probe_saved_model", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("get_codex_reload_status"),

    // Custom endpoints, config dir override, sort order, config file import/export & DB backups
    read_only("test_api_endpoints"),
    read_only("get_custom_endpoints"),
    write("add_custom_endpoint", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("remove_custom_endpoint", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("update_endpoint_last_used", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    read_only("get_app_config_dir_override"),
    write("set_app_config_dir_override", WriteDomain::SettingsPathsAndConnections, UndoTier::Dedicated),
    write("update_providers_sort_order", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("export_config_to_file", WriteDomain::DatabaseAndConfigPack, UndoTier::AuditOnly),
    write("import_config_from_file", WriteDomain::DatabaseAndConfigPack, UndoTier::Dedicated),
    read_only("save_file_dialog"),
    read_only("open_file_dialog"),
    read_only("open_zip_file_dialog"),
    write("create_db_backup", WriteDomain::DatabaseAndConfigPack, UndoTier::AuditOnly),
    read_only("list_db_backups"),
    write("restore_db_backup", WriteDomain::DatabaseAndConfigPack, UndoTier::Dedicated),
    write("restore_db_backup_outcome", WriteDomain::DatabaseAndConfigPack, UndoTier::Dedicated),
    read_only("check_db_recovery_readability"),
    write("rename_db_backup", WriteDomain::DatabaseAndConfigPack, UndoTier::AuditOnly),
    write("delete_db_backup", WriteDomain::DatabaseAndConfigPack, UndoTier::AuditOnly),
    write("sync_current_providers_live", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),

    // Deep link, tray & environment variables
    read_only("parse_deeplink"),
    read_only("merge_deeplink_config"),
    write("import_from_deeplink", WriteDomain::ModelsAndProviders, UndoTier::AuditOnly),
    write("import_from_deeplink_unified", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    write("update_tray_menu", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("check_env_conflicts"),
    write("delete_env_vars", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("restore_env_backup", WriteDomain::SettingsPathsAndConnections, UndoTier::Dedicated),

    // Skills (unified & legacy) & auto launch
    read_only("get_installed_skills"),
    read_only("get_skill_backups"),
    write("delete_skill_backup", WriteDomain::Skills, UndoTier::AuditOnly),
    write("install_skill_unified", WriteDomain::Skills, UndoTier::Guarded),
    write("uninstall_skill_unified", WriteDomain::Skills, UndoTier::Guarded),
    write("restore_skill_backup", WriteDomain::Skills, UndoTier::Guarded),
    write("toggle_skill_app", WriteDomain::Skills, UndoTier::Guarded),
    read_only("scan_unmanaged_skills"),
    write("import_skills_from_apps", WriteDomain::Skills, UndoTier::Retain),
    read_only("discover_available_skills"),
    read_only("discover_available_skills_page"),
    read_only("get_curated_skill_scenes"),
    read_only("preview_discoverable_skill"),
    write("check_skill_updates", WriteDomain::Skills, UndoTier::AuditOnly),
    write("update_skill", WriteDomain::Skills, UndoTier::Guarded),
    write("migrate_skill_storage", WriteDomain::SettingsPathsAndConnections, UndoTier::Dedicated),
    read_only("search_skills_sh"),
    read_only("search_skillhub"),
    write("install_skillhub", WriteDomain::Skills, UndoTier::Guarded),
    read_only("get_skills"),
    read_only("get_skills_for_app"),
    write("install_skill", WriteDomain::Skills, UndoTier::Guarded),
    write("install_skill_for_app", WriteDomain::Skills, UndoTier::Guarded),
    write("uninstall_skill", WriteDomain::Skills, UndoTier::Guarded),
    write("uninstall_skill_for_app", WriteDomain::Skills, UndoTier::Guarded),
    read_only("get_skill_repos"),
    write("add_skill_repo", WriteDomain::Skills, UndoTier::Guarded),
    write("remove_skill_repo", WriteDomain::Skills, UndoTier::Guarded),
    write("install_skills_from_zip", WriteDomain::Skills, UndoTier::Guarded),
    write("set_auto_launch", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_auto_launch_status"),

    // Proxy server, takeover, routing & failover
    write("start_proxy_server", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("stop_proxy_server", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("stop_proxy_with_restore", WriteDomain::SettingsPathsAndConnections, UndoTier::Dedicated),
    read_only("get_proxy_takeover_status"),
    read_only("get_proxy_restore_preview"),
    write("set_proxy_takeover_for_app", WriteDomain::SettingsPathsAndConnections, UndoTier::Dedicated),
    read_only("get_app_mode"),
    write("set_proxy_route", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("take_startup_attach_failures", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("exit_proxy_apps_in_mode", WriteDomain::SettingsPathsAndConnections, UndoTier::Dedicated),
    read_only("get_direct_provider"),
    read_only("get_proxy_stack"),
    write("restart_codex_app_server_daemon", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("set_proxy_stack_member", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("adopt_codex_stack_catalog", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    read_only("get_proxy_status"),
    read_only("get_proxy_config"),
    write("update_proxy_config", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_proxy_config_for_app"),
    write("update_proxy_config_for_app", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    read_only("get_pricing_model_source"),
    write("set_pricing_model_source", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    read_only("is_proxy_running"),
    read_only("is_live_takeover_active"),
    write("switch_proxy_provider", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    read_only("get_provider_health"),
    write("reset_circuit_breaker", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_circuit_breaker_config"),
    write("update_circuit_breaker_config", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    read_only("get_circuit_breaker_stats"),
    read_only("get_failover_queue"),
    read_only("get_available_providers_for_failover"),
    write("add_to_failover_queue", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    write("remove_from_failover_queue", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    read_only("read_workbench_project"),
    read_only("read_workbench_history_page"),
    write("create_workbench_project", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    write("select_workbench_project", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    write("remove_workbench_index", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    write("save_workbench_next_step", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    read_only("read_workbench_outcome"),
    write("export_workbench_history", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    // Authoring state is local to the device and has its own checked undo.
    // Never replay a model dispatch or restore a capability via config undo.
    read_only("get_workbench_source"),
    write("submit_workbench_task", WriteDomain::ModelsAndProviders, UndoTier::AuditOnly),
    read_only("read_workbench_memory"),
    read_only("read_workbench_methods"),
    write("update_workbench_methods", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    read_only("preview_workbench_method"),
    read_only("preview_method_export"),
    write("export_workbench_method", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    write("import_workbench_method", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    read_only("get_palette_receipt"),
    write("begin_palette_import", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("preview_palette_import", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("cancel_palette_import", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("apply_palette_import", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    read_only("preview_workbench_handoff"),
    write("prepare_workbench_handoff", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    write("read_workbench_team", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    read_only("preview_team_package"),
    write("accept_team_package", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    write("revoke_workbench_team", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    read_only("read_tool_catalog_drift"),
    read_only("read_tool_catalog"),
    write("probe_tool_catalog", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    write("update_workbench_memory", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    read_only("preview_workbench_rules"),
    write("confirm_workbench_rules", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("inspect_workbench_context"),
    read_only("read_workbench_review"),
    write("acknowledge_workbench_review", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    read_only("get_workbench_result"),
    read_only("get_workbench_draft"),
    write("save_workbench_draft", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("clear_workbench_draft", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("observe_workbench_first_use", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("read_workbench_first_use_sample"),
    write("record_workbench_metric", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("get_selection_rewrite"),
    write("save_selection_rewrite", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("prepare_selection_rewrite", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("generate_selection_rewrite", WriteDomain::ModelsAndProviders, UndoTier::AuditOnly),
    write("replace_selection_rewrite", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("undo_selection_rewrite", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_byok_backup"),
    write("set_byok_backup", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_auto_failover_enabled"),
    write("set_auto_failover_enabled", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),

    // Usage statistics, pricing, session usage sync & stream health checks
    read_only("get_usage_dashboard"),
    read_only("get_usage_day_breakdown"),
    read_only("list_usage_quota_channels"),
    read_only("get_usage_quota_channel"),
    read_only("get_usage_summary"),
    read_only("get_session_usage_summary"),
    read_only("get_usage_summary_by_app"),
    read_only("get_usage_trends"),
    read_only("get_provider_stats"),
    read_only("get_model_stats"),
    read_only("get_request_logs"),
    read_only("get_request_detail"),
    write("get_model_pricing", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("update_model_pricing", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("update_model_pricing_batch", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("delete_model_pricing", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("get_models_dev_sync_config"),
    write("save_models_dev_sync_config", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("record_models_dev_sync_result", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("check_provider_limits"),
    write("sync_session_usage", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("rebuild_codex_usage", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("get_usage_data_sources"),
    write("stream_check_provider", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("stream_check_all_providers", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("stream_check_url"),
    write("stream_check_model", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("stream_check_model_status"),
    write("stream_check_model_cancel", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("get_stream_check_config"),
    write("save_stream_check_config", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),

    // Session manager, cross-device session migration & CLI tooling
    read_only("list_sessions"),
    read_only("get_session_messages"),
    write("delete_session", WriteDomain::DatabaseAndConfigPack, UndoTier::AuditOnly),
    write("delete_sessions", WriteDomain::DatabaseAndConfigPack, UndoTier::AuditOnly),
    write("launch_session_terminal", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("preview_session_migration"),
    write("export_session_package", WriteDomain::DatabaseAndConfigPack, UndoTier::AuditOnly),
    read_only("read_session_package"),
    read_only("probe_local_provider"),
    read_only("get_release_capability_matrix"),
    write("restore_session_package", WriteDomain::DatabaseAndConfigPack, UndoTier::Dedicated),
    write("verify_native_readback", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    read_only("list_restore_attempts"),
    write("reconcile_restore_attempts", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("record_user_attestation", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("open_restored_session", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("pick_session_package_file"),
    read_only("pick_session_package_export_path"),
    read_only("get_tool_versions"),
    write("run_tool_lifecycle_action", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("probe_tool_installations"),
    write("open_provider_terminal", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),

    // Universal providers, OpenCode, OpenClaw & Hermes
    read_only("get_universal_providers"),
    read_only("get_universal_provider"),
    write("upsert_universal_provider", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("delete_universal_provider", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    write("sync_universal_provider", WriteDomain::BatchSyncAndUndo, UndoTier::Inherit),
    write("import_opencode_providers_from_live", WriteDomain::ModelsAndProviders, UndoTier::Retain),
    read_only("get_opencode_live_provider_ids"),
    write("import_openclaw_providers_from_live", WriteDomain::ModelsAndProviders, UndoTier::Retain),
    read_only("get_openclaw_live_provider_ids"),
    read_only("get_openclaw_live_provider"),
    read_only("scan_openclaw_config_health"),
    read_only("get_openclaw_default_model"),
    write("set_openclaw_default_model", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    read_only("get_openclaw_model_catalog"),
    write("set_openclaw_model_catalog", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    read_only("get_openclaw_agents_defaults"),
    write("set_openclaw_agents_defaults", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("get_openclaw_env"),
    write("set_openclaw_env", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_openclaw_tools"),
    write("set_openclaw_tools", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    write("import_hermes_providers_from_live", WriteDomain::ModelsAndProviders, UndoTier::Retain),
    read_only("get_hermes_live_provider_ids"),
    read_only("get_hermes_live_provider"),
    read_only("get_hermes_model_config"),
    write("open_hermes_web_ui", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("launch_hermes_dashboard", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("get_hermes_memory"),
    write("set_hermes_memory", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("get_hermes_memory_limits"),
    write("set_hermes_memory_enabled", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),

    // Global upstream proxy, window theme, generic managed auth & Copilot OAuth
    read_only("get_global_proxy_url"),
    write("set_global_proxy_url", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("test_proxy_url"),
    read_only("get_upstream_proxy_status"),
    read_only("scan_local_proxies"),
    write("set_window_theme", WriteDomain::SettingsPathsAndConnections, UndoTier::Guarded),
    write("auth_start_login", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("auth_poll_for_account", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    read_only("auth_list_accounts"),
    read_only("auth_get_status"),
    write("auth_remove_account", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("auth_set_default_account", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("auth_logout", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("auth_cancel_login", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("copilot_start_device_flow", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("copilot_poll_for_auth", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("copilot_poll_for_account", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    read_only("copilot_list_accounts"),
    write("copilot_remove_account", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    write("copilot_set_default_account", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    read_only("copilot_get_auth_status"),
    write("copilot_logout", WriteDomain::SubscriptionAndAuth, UndoTier::AuditOnly),
    read_only("copilot_is_authenticated"),
    read_only("copilot_get_token"),
    read_only("copilot_get_token_for_account"),
    write("copilot_get_models", WriteDomain::ModelsAndProviders, UndoTier::AuditOnly),
    write("copilot_get_models_for_account", WriteDomain::ModelsAndProviders, UndoTier::AuditOnly),
    write("copilot_get_usage", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),
    write("copilot_get_usage_for_account", WriteDomain::CredentialAuditAndUsage, UndoTier::AuditOnly),

    // OMO, OpenClaw workspace / daily memory, lightweight mode, WorkBuddy & Codex Desktop
    read_only("read_omo_local_file"),
    read_only("get_current_omo_provider_id"),
    write("disable_current_omo", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("read_omo_slim_local_file"),
    read_only("get_current_omo_slim_provider_id"),
    write("disable_current_omo_slim", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("read_workspace_file"),
    write("write_workspace_file", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    read_only("list_daily_memory_files"),
    read_only("read_daily_memory_file"),
    write("write_daily_memory_file", WriteDomain::ProjectAndClientRules, UndoTier::Guarded),
    write("delete_daily_memory_file", WriteDomain::ProjectAndClientRules, UndoTier::AuditOnly),
    read_only("search_daily_memory_files"),
    write("open_workspace_directory", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("enter_lightweight_mode", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("exit_lightweight_mode", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("is_lightweight_mode"),
    read_only("get_workbuddy_status"),
    read_only("get_workbuddy_model_ids"),
    read_only("get_workbuddy_subscription_source"),
    read_only("fetch_workbuddy_models"),
    write("save_workbuddy_models", WriteDomain::ModelsAndProviders, UndoTier::Guarded),
    read_only("codex_desktop_get_local_status"),
    read_only("get_codex_desktop_runtime_status"),
    read_only("request_codex_desktop_restart"),
    write("continue_codex_desktop_restart_with_force", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("cancel_codex_desktop_restart_with_force", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("codex_desktop_check_latest"),
    read_only("codex_desktop_get_job"),
    write("codex_desktop_start_install", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    read_only("codex_desktop_prepare_install"),
    write("codex_desktop_cancel_install", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("codex_desktop_launch", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
    write("codex_desktop_open_log_directory", WriteDomain::SettingsPathsAndConnections, UndoTier::AuditOnly),
];

#[rustfmt::skip]
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    fn is_ident_start(byte: u8) -> bool {
        byte.is_ascii_alphabetic() || byte == b'_'
    }

    fn is_ident_continue(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_'
    }

    fn matching_close(open: u8) -> Option<u8> {
        match open {
            b'[' => Some(b']'),
            b'(' => Some(b')'),
            b'{' => Some(b'}'),
            _ => None,
        }
    }

    fn raw_string_hashes(bytes: &[u8], pos: usize) -> Option<(usize, usize)> {
        let prefix_len = if bytes.get(pos) == Some(&b'r') {
            1
        } else if matches!(bytes.get(pos), Some(b'b' | b'c')) && bytes.get(pos + 1) == Some(&b'r') {
            2
        } else {
            return None;
        };
        let mut cursor = pos + prefix_len;
        let mut hashes = 0usize;
        while bytes.get(cursor) == Some(&b'#') {
            hashes += 1;
            cursor += 1;
        }
        if bytes.get(cursor) == Some(&b'"') {
            Some((cursor + 1, hashes))
        } else {
            None
        }
    }

    fn mask_comments_and_strings(source: &str) -> Result<String, String> {
        let bytes = source.as_bytes();
        let mut out = vec![b' '; bytes.len()];
        let mut i = 0usize;

        while i < bytes.len() {
            if bytes[i] == b'\n' {
                out[i] = b'\n';
                i += 1;
                continue;
            }
            if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                let mut depth = 1usize;
                i += 2;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'\n' {
                        out[i] = b'\n';
                        i += 1;
                    } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                if depth != 0 {
                    return Err("unterminated block comment in lib.rs".to_owned());
                }
                continue;
            }
            if let Some((body_start, hashes)) = raw_string_hashes(bytes, i) {
                i = body_start;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\n' {
                        out[i] = b'\n';
                        i += 1;
                    } else if bytes[i] == b'"'
                        && bytes
                            .get(i + 1..i + 1 + hashes)
                            .is_some_and(|tail| tail.iter().all(|b| *b == b'#'))
                    {
                        i += 1 + hashes;
                        closed = true;
                        break;
                    } else {
                        i += 1;
                    }
                }
                if !closed {
                    return Err("unterminated raw string in lib.rs".to_owned());
                }
                continue;
            }
            if bytes[i] == b'"'
                || (matches!(bytes[i], b'b' | b'c') && bytes.get(i + 1) == Some(&b'"'))
            {
                i += if bytes[i] == b'"' { 1 } else { 2 };
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\n' {
                        out[i] = b'\n';
                        i += 1;
                    } else if bytes[i] == b'\\' {
                        if bytes.get(i + 1) == Some(&b'\n') {
                            out[i + 1] = b'\n';
                        }
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    } else {
                        i += 1;
                    }
                }
                if !closed {
                    return Err("unterminated string literal in lib.rs".to_owned());
                }
                continue;
            }
            if bytes[i] == b'\'' {
                let next = bytes.get(i + 1).copied();
                if next == Some(b'\\') {
                    let mut end = i + 2;
                    while end < bytes.len() && end <= i + 10 && bytes[end] != b'\'' {
                        end += 1;
                    }
                    if bytes.get(end) == Some(&b'\'') {
                        i = end + 1;
                        continue;
                    }
                } else if next.is_some_and(|ch| ch != b'\'' && ch != b'\n')
                    && bytes.get(i + 2) == Some(&b'\'')
                {
                    i += 3;
                    continue;
                }
            }

            out[i] = bytes[i];
            i += 1;
        }

        String::from_utf8(out).map_err(|err| err.to_string())
    }

    fn parse_command_path_leaf(entry: &str) -> Result<String, String> {
        let trimmed = entry.trim();
        let without_root = trimmed.strip_prefix("::").unwrap_or(trimmed).trim();
        if without_root.is_empty() {
            return Err(format!("empty generate_handler! entry: {entry:?}"));
        }
        let mut last_segment = None;
        for raw_segment in without_root.split("::") {
            let segment = raw_segment.trim();
            let ident = segment.strip_prefix("r#").unwrap_or(segment);
            let bytes = ident.as_bytes();
            let valid = !bytes.is_empty()
                && is_ident_start(bytes[0])
                && bytes[1..].iter().all(|b| is_ident_continue(*b));
            if !valid {
                return Err(format!(
                    "non-path or macro entry in generate_handler! rejected: {trimmed:?}"
                ));
            }
            last_segment = Some(ident.to_owned());
        }
        last_segment.ok_or_else(|| format!("empty path in generate_handler!: {trimmed:?}"))
    }

    fn extract_generate_handler_commands(lib_rs: &str) -> Result<Vec<String>, String> {
        let masked = mask_comments_and_strings(lib_rs)?;
        let bytes = masked.as_bytes();
        let needle = b"generate_handler";
        let mut commands = Vec::new();
        let mut invocations = 0usize;
        let mut cursor = 0usize;

        while cursor + needle.len() <= bytes.len() {
            let Some(rel) = masked[cursor..].find("generate_handler") else {
                break;
            };
            let start = cursor + rel;
            let before_ok = start == 0 || !is_ident_continue(bytes[start - 1]);
            let mut after = start + needle.len();
            let after_ident_ok = after >= bytes.len() || !is_ident_continue(bytes[after]);
            cursor = after;
            if !before_ok || !after_ident_ok {
                continue;
            }
            while after < bytes.len() && bytes[after].is_ascii_whitespace() {
                after += 1;
            }
            if bytes.get(after) != Some(&b'!') {
                continue;
            }
            after += 1;
            while after < bytes.len() && bytes[after].is_ascii_whitespace() {
                after += 1;
            }
            let Some(&open) = bytes.get(after) else {
                return Err("generate_handler! missing delimiter".to_owned());
            };
            let Some(close) = matching_close(open) else {
                return Err("generate_handler! has unexpected delimiter".to_owned());
            };

            invocations += 1;
            let mut depth = 1usize;
            let mut pos = after + 1;
            while pos < bytes.len() && depth > 0 {
                if bytes[pos] == open {
                    depth += 1;
                } else if bytes[pos] == close {
                    depth -= 1;
                }
                pos += 1;
            }
            if depth != 0 {
                return Err("unclosed generate_handler! delimiter".to_owned());
            }

            let body = &masked[after + 1..pos - 1];
            let mut item_start = 0usize;
            let mut nested = 0i32;
            for (idx, byte) in body.bytes().enumerate() {
                match byte {
                    b'(' | b'[' | b'{' => nested += 1,
                    b')' | b']' | b'}' => nested -= 1,
                    b',' if nested == 0 => {
                        let slice = body[item_start..idx].trim();
                        if !slice.is_empty() {
                            commands.push(parse_command_path_leaf(slice)?);
                        }
                        item_start = idx + 1;
                    }
                    _ => {}
                }
            }
            let tail = body[item_start..].trim();
            if !tail.is_empty() {
                commands.push(parse_command_path_leaf(tail)?);
            }
            cursor = pos;
        }

        if invocations == 0 {
            return Err("no generate_handler! invocation found".to_owned());
        }
        Ok(commands)
    }

    fn validate_registry(
        handler_commands: &[String],
        entries: &[CommandRegistryEntry],
    ) -> Vec<String> {
        let mut violations = Vec::new();
        let mut handler_seen = BTreeSet::new();
        for cmd in handler_commands {
            if !handler_seen.insert(cmd.as_str()) {
                violations.push(format!("duplicate generate_handler! command: {cmd}"));
            }
        }

        let mut registry_seen = BTreeSet::new();
        let mut domain_counts: BTreeMap<usize, usize> = BTreeMap::new();
        let mut tier_counts: BTreeMap<usize, usize> = BTreeMap::new();
        let mut read_only_count = 0usize;

        for entry in entries {
            if !registry_seen.insert(entry.command) {
                violations.push(format!("duplicate COMMAND_REGISTRY entry: {}", entry.command));
            }
            if !handler_seen.contains(entry.command) {
                violations.push(format!("stale COMMAND_REGISTRY entry: {}", entry.command));
            }
            match entry.policy {
                CommandPolicy::ReadOnly => {
                    read_only_count += 1;
                }
                CommandPolicy::Write(write_policy) => {
                    if !write_policy.domain.allows_tier(write_policy.tier) {
                        violations.push(format!(
                            "invalid (domain, tier) = ({:?}, {:?}) for {}",
                            write_policy.domain, write_policy.tier, entry.command
                        ));
                    }
                    let domain_idx = WriteDomain::ALL
                        .iter()
                        .position(|d| *d == write_policy.domain)
                        .expect("known domain");
                    *domain_counts.entry(domain_idx).or_default() += 1;

                    let tier_idx = UndoTier::ALL
                        .iter()
                        .position(|t| *t == write_policy.tier)
                        .expect("known tier");
                    *tier_counts.entry(tier_idx).or_default() += 1;
                }
            }
        }

        for cmd in &handler_seen {
            if !registry_seen.contains(cmd) {
                violations.push(format!("unregistered generate_handler! command: {cmd}"));
            }
        }

        if read_only_count == 0 {
            violations.push("missing ReadOnly coverage".to_owned());
        }
        for (idx, domain) in WriteDomain::ALL.iter().enumerate() {
            if domain_counts.get(&idx).copied().unwrap_or(0) == 0 {
                violations.push(format!("missing WriteDomain coverage: {domain:?}"));
            }
        }
        for (idx, tier) in UndoTier::ALL.iter().enumerate() {
            if tier_counts.get(&idx).copied().unwrap_or(0) == 0 {
                violations.push(format!("missing UndoTier coverage: {tier:?}"));
            }
        }

        violations
    }

    #[test]
    fn registry_covers_every_real_generate_handler_command() {
        let lib_rs = include_str!("../../lib.rs");
        let commands = extract_generate_handler_commands(lib_rs)
            .expect("lib.rs generate_handler! must parse cleanly");
        let violations = validate_registry(&commands, COMMAND_REGISTRY);
        assert!(
            violations.is_empty(),
            "COMMAND_REGISTRY violations: {violations:#?}"
        );
        assert_eq!(commands.len(), COMMAND_REGISTRY.len());
        assert!(commands.len() >= 449);
    }

    #[test]
    fn policy_for_distinguishes_read_only_write_and_unregistered() {
        assert_eq!(policy_for("get_providers"), Some(CommandPolicy::ReadOnly));
        assert_eq!(
            policy_for("get_model_pricing"),
            Some(CommandPolicy::Write(WritePolicy {
                domain: WriteDomain::CredentialAuditAndUsage,
                tier: UndoTier::AuditOnly,
            }))
        );
        assert_eq!(
            policy_for("add_provider"),
            Some(CommandPolicy::Write(WritePolicy {
                domain: WriteDomain::ModelsAndProviders,
                tier: UndoTier::Guarded,
            }))
        );
        assert_eq!(
            policy_for("delete_provider"),
            Some(CommandPolicy::Write(WritePolicy {
                domain: WriteDomain::ModelsAndProviders,
                tier: UndoTier::AuditOnly,
            }))
        );
        assert_eq!(
            policy_for("update_tray_menu"),
            Some(CommandPolicy::Write(WritePolicy {
                domain: WriteDomain::SettingsPathsAndConnections,
                tier: UndoTier::AuditOnly,
            }))
        );
        assert_eq!(
            policy_for("queryProviderUsage"),
            Some(CommandPolicy::Write(WritePolicy {
                domain: WriteDomain::CredentialAuditAndUsage,
                tier: UndoTier::AuditOnly,
            }))
        );
        assert_eq!(policy_for("get_unregistered_future_command"), None);
        assert_eq!(policy_for("add_unregistered_future_command"), None);
        assert_eq!(policy_for(""), None);
    }

    #[test]
    fn validator_rejects_unregistered_duplicates_stale_rows_and_invalid_tiers() {
        let sample = concat!(
            "fn run() { ",
            "tauri::generate_handler![commands::a, bare_b, sub::CamelC, commands::r#type];",
            " }",
        );
        let extracted = extract_generate_handler_commands(sample).expect("valid sample");
        assert_eq!(extracted, vec!["a", "bare_b", "CamelC", "type"]);

        let macro_bypass = "fn run() { tauri::generate_handler![commands::a, hidden!()]; }";
        assert!(extract_generate_handler_commands(macro_bypass).is_err());

        let lib_rs = include_str!("../../lib.rs");
        let mut commands = extract_generate_handler_commands(lib_rs).expect("real lib.rs");
        commands.push("get_sneaky_unregistered".to_owned());
        let missing = validate_registry(&commands, COMMAND_REGISTRY);
        assert!(missing.iter().any(|item| {
            item.contains("unregistered generate_handler! command: get_sneaky_unregistered")
        }));

        let real_commands = extract_generate_handler_commands(lib_rs).expect("real lib.rs");
        let mut dup_entries = COMMAND_REGISTRY.to_vec();
        dup_entries.push(read_only("get_providers"));
        let dup_violations = validate_registry(&real_commands, &dup_entries);
        assert!(dup_violations.iter().any(|item| {
            item.contains("duplicate COMMAND_REGISTRY entry: get_providers")
        }));

        let mut stale_entries = COMMAND_REGISTRY.to_vec();
        stale_entries.push(read_only("retired_command_xyz"));
        let stale_violations = validate_registry(&real_commands, &stale_entries);
        assert!(stale_violations.iter().any(|item| {
            item.contains("stale COMMAND_REGISTRY entry: retired_command_xyz")
        }));

        let mut invalid_tier_entries = COMMAND_REGISTRY.to_vec();
        invalid_tier_entries[0] = write(
            "list_config_pack_candidates",
            WriteDomain::CredentialAuditAndUsage,
            UndoTier::Guarded,
        );
        let invalid_violations = validate_registry(&real_commands, &invalid_tier_entries);
        assert!(invalid_violations
            .iter()
            .any(|item| item.contains("invalid (domain, tier)")));
    }
}
