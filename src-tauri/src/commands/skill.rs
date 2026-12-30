//! Skills 命令层
//!
//! v3.10.0+ 统一管理架构：
//! - 使用 Skills 专用的九目标开关；QoderWork/TRAE Work/WorkBuddy 不进入通用 AppType 域
//! - SSOT 存储在 ~/.fyagent/skills/

use crate::app_config::{InstalledSkill, SkillTargetId, UnmanagedSkill};
use crate::error::format_skill_error;
use crate::services::batch_toggle::{self, BatchToggleOperation};
use crate::services::skill::{
    self, CuratedSkillScene, DiscoverAvailablePageRequest, DiscoverableSkill,
    DiscoverableSkillsPage, ImportSkillSelection, MigrationResult, PreviewSkillRequest, Skill,
    SkillBackupEntry, SkillDiscoveryStatus, SkillHubSearchResult, SkillInstallReceipt,
    SkillPreview, SkillRepo, SkillService, SkillStorageLocation, SkillUninstallResult,
    SkillUpdateInfo, SkillsShSearchResult,
};
use crate::store::AppState;
use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::Arc;
use tauri::State;

/// SkillService 状态包装
pub struct SkillServiceState(pub Arc<SkillService>);

/// 解析 Skills 专用目标；QoderWork/TRAE Work/WorkBuddy 不进入广义 AppType 域。
fn parse_skill_target(app: &str) -> Result<SkillTargetId, String> {
    SkillTargetId::from_str(app).map_err(|e| e.to_string())
}

// ========== 统一管理命令 ==========

/// Fresh filesystem observations, not persisted installation flags.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedInstalledSkill {
    #[serde(flatten)]
    skill: InstalledSkill,
    read_only: bool,
    read_only_targets: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_revision: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    preconfigured_targets: Vec<String>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedUnmanagedSkill {
    #[serde(flatten)]
    skill: UnmanagedSkill,
    read_only: bool,
}

/// 获取所有已安装的 Skills
#[tauri::command]
pub fn get_installed_skills(
    app_state: State<'_, AppState>,
) -> Result<Vec<ObservedInstalledSkill>, String> {
    let skills = SkillService::get_all_installed(&app_state.db).map_err(|e| e.to_string())?;
    let prefs = app_state
        .db
        .assignment_preferences()
        .map_err(|_| "暂时无法读取 Skill 预配置".to_owned())?;
    Ok(skills
        .into_iter()
        .map(|skill| {
            let read_only = skill
                .path
                .as_deref()
                .is_some_and(|path| SkillService::observed_read_only(std::path::Path::new(path)));
            let read_only_targets = SkillService::observed_read_only_targets(&skill.directory);
            ObservedInstalledSkill {
                preconfigured_targets: crate::app_config::SkillTargetId::all()
                    .filter(|t| {
                        crate::services::batch_toggle::preferences::selected(
                            &prefs,
                            true,
                            &skill.id,
                            t.as_str(),
                        )
                    })
                    .map(|t| t.as_str().to_string())
                    .collect(),
                source_revision: SkillService::assignment_source_revision(&skill).ok(),
                skill,
                read_only,
                read_only_targets,
            }
        })
        .collect())
}

#[tauri::command]
pub fn get_skill_backups() -> Result<Vec<SkillBackupEntry>, String> {
    SkillService::list_backups().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_skill_backup(backup_id: String) -> Result<bool, String> {
    SkillService::delete_backup(&backup_id).map_err(|e| e.to_string())?;
    Ok(true)
}

/// 安装 Skill（新版统一安装）
///
/// 参数：
/// - skill: 从发现列表获取的技能信息
/// - current_app: 当前选中的应用，安装后默认启用该应用
#[tauri::command]
pub async fn install_skill_unified(
    skill: DiscoverableSkill,
    current_app: String,
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<SkillInstallReceipt, String> {
    let app_type = parse_skill_target(&current_app)?;

    service
        .0
        .install(&app_state.db, &skill, &app_type)
        .await
        .map_err(|e| e.to_string())
}

/// 卸载 Skill（新版统一卸载）
#[tauri::command]
pub fn uninstall_skill_unified(
    id: String,
    app_state: State<'_, AppState>,
) -> Result<SkillUninstallResult, String> {
    SkillService::uninstall(&app_state.db, &id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn restore_skill_backup(
    backup_id: String,
    current_app: String,
    app_state: State<'_, AppState>,
) -> Result<InstalledSkill, String> {
    let app_type = parse_skill_target(&current_app)?;
    SkillService::restore_from_backup_for_target(&app_state.db, &backup_id, &app_type)
        .map_err(|e| e.to_string())
}

/// 切换 Skill 的应用启用状态
#[tauri::command]
pub fn toggle_skill_app(
    id: String,
    app: String,
    enabled: bool,
    app_state: State<'_, AppState>,
) -> Result<bool, String> {
    let app_type = parse_skill_target(&app)?;
    SkillService::toggle_target(&app_state.db, &id, &app_type, enabled)
        .map_err(|e| e.to_string())?;
    Ok(true)
}

#[tauri::command]
pub async fn batch_toggle_skill_app(
    app_state: State<'_, AppState>,
    ids: Option<Vec<String>>,
    target: Option<String>,
    enabled: Option<bool>,
    operations: Option<Vec<BatchToggleOperation>>,
    expected_identities: Option<BTreeMap<String, serde_json::Value>>,
) -> Result<serde_json::Value, String> {
    let operations = batch_toggle::normalize(
        operations,
        ids,
        target,
        enabled,
        expected_identities,
        |target| SkillTargetId::from_str(target).map(SkillTargetId::as_str),
    )
    .map_err(|e| e.to_string())?;
    let db = Arc::clone(&app_state.db);
    tauri::async_runtime::spawn_blocking(move || {
        crate::services::skill::bulk_assignment::apply_operations(&db, &operations)
            .map(|snapshot_id| serde_json::json!({"snapshotId":snapshot_id}))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "无法完成 Skill 批量分配".to_owned())?
}

/// 扫描未管理的 Skills
#[tauri::command]
pub fn scan_unmanaged_skills(
    app_state: State<'_, AppState>,
) -> Result<Vec<ObservedUnmanagedSkill>, String> {
    let skills = SkillService::scan_unmanaged(&app_state.db).map_err(|e| e.to_string())?;
    Ok(skills
        .into_iter()
        .map(|skill| {
            let read_only = SkillService::observed_read_only(std::path::Path::new(&skill.path));
            ObservedUnmanagedSkill { skill, read_only }
        })
        .collect())
}

/// 从应用目录导入 Skills
#[tauri::command]
pub fn import_skills_from_apps(
    imports: Vec<ImportSkillSelection>,
    app_state: State<'_, AppState>,
) -> Result<Vec<InstalledSkill>, String> {
    SkillService::import_from_apps(&app_state.db, imports).map_err(|e| e.to_string())
}

// ========== 发现功能命令 ==========

#[tauri::command]
pub fn get_curated_skill_scenes() -> Vec<CuratedSkillScene> {
    skill::get_curated_skill_scenes()
}

#[tauri::command]
pub async fn preview_discoverable_skill(
    request: PreviewSkillRequest,
) -> Result<SkillPreview, String> {
    skill::preview_discoverable_skill(request).await
}

/// 发现可安装的 Skills（从仓库获取）
#[tauri::command]
pub async fn discover_available_skills(
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<Vec<DiscoverableSkill>, String> {
    let repos = app_state.db.get_skill_repos().map_err(|e| e.to_string())?;
    service
        .0
        .discover_available(repos)
        .await
        .map_err(|e| e.to_string())
}

/// 发现可安装的 Skills（仓库分页，供 V2 使用）
#[tauri::command]
pub async fn discover_available_skills_page(
    query: String,
    repo: Option<String>,
    status: String,
    limit: usize,
    offset: usize,
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<DiscoverableSkillsPage, String> {
    let status = SkillDiscoveryStatus::parse(&status)?;
    let repos = app_state.db.get_skill_repos().map_err(|e| e.to_string())?;
    let installed = SkillService::get_all_installed(&app_state.db).map_err(|e| e.to_string())?;
    let repo = repo
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "all");
    service
        .0
        .discover_available_page(
            repos,
            &installed,
            DiscoverAvailablePageRequest {
                query: &query,
                repo,
                status,
                limit,
                offset,
            },
        )
        .await
        .map_err(|e| e.to_string())
}

/// 检查 Skills 更新
#[tauri::command]
pub async fn check_skill_updates(
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<Vec<SkillUpdateInfo>, String> {
    service
        .0
        .check_updates(&app_state.db)
        .await
        .map_err(|e| e.to_string())
}

/// 更新单个 Skill
#[tauri::command]
pub async fn update_skill(
    id: String,
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<InstalledSkill, String> {
    service
        .0
        .update_skill(&app_state.db, &id)
        .await
        .map_err(|e| e.to_string())
}

/// 迁移 Skill 存储位置
#[tauri::command]
pub async fn migrate_skill_storage(
    target: SkillStorageLocation,
    app_state: State<'_, AppState>,
) -> Result<MigrationResult, String> {
    SkillService::migrate_storage(&app_state.db, target).map_err(|e| e.to_string())
}

/// 搜索 skills.sh 公共目录（leftover V1）
#[tauri::command]
pub async fn search_skills_sh(
    query: String,
    limit: usize,
    offset: usize,
) -> Result<SkillsShSearchResult, String> {
    SkillService::search_skills_sh(&query, limit, offset)
        .await
        .map_err(|e| e.to_string())
}

/// 搜索 Skill 市场
#[tauri::command]
pub async fn search_skillhub(
    query: String,
    limit: usize,
    offset: usize,
    category: Option<String>,
) -> Result<SkillHubSearchResult, String> {
    SkillService::search_skillhub(&query, limit, offset, category.as_deref())
        .await
        .map_err(|e| e.to_string())
}

/// 从 Skill 市场安装（下载 ZIP，不调用 skillhub CLI）
#[tauri::command]
pub async fn install_skillhub(
    slug: String,
    current_app: String,
    app_state: State<'_, AppState>,
) -> Result<Vec<SkillInstallReceipt>, String> {
    let app_type = parse_skill_target(&current_app)?;
    SkillService::install_skillhub(&app_state.db, &slug, &app_type)
        .await
        .map_err(|e| e.to_string())
}

// ========== 兼容旧 API 的命令 ==========

/// 获取技能列表（兼容旧 API）
#[tauri::command]
pub async fn get_skills(
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<Vec<Skill>, String> {
    let repos = app_state.db.get_skill_repos().map_err(|e| e.to_string())?;
    service
        .0
        .list_skills(repos, &app_state.db)
        .await
        .map_err(|e| e.to_string())
}

/// 获取指定应用的技能列表（兼容旧 API）
#[tauri::command]
pub async fn get_skills_for_app(
    app: String,
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<Vec<Skill>, String> {
    // 新版本不再区分应用，统一返回所有技能
    let _ = parse_skill_target(&app)?; // 验证 app 参数有效
    get_skills(service, app_state).await
}

/// 安装技能（兼容旧 API）
#[tauri::command]
pub async fn install_skill(
    directory: String,
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<bool, String> {
    install_skill_for_app("claude".to_string(), directory, service, app_state).await
}

/// 安装指定应用的技能（兼容旧 API）
#[tauri::command]
pub async fn install_skill_for_app(
    app: String,
    directory: String,
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<bool, String> {
    let app_type = parse_skill_target(&app)?;

    // 先获取技能信息
    let repos = app_state.db.get_skill_repos().map_err(|e| e.to_string())?;
    let skills = service
        .0
        .discover_available(repos)
        .await
        .map_err(|e| e.to_string())?;

    let skill = skills
        .into_iter()
        .find(|s| {
            let install_name = std::path::Path::new(&s.directory)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| s.directory.clone());
            install_name.eq_ignore_ascii_case(&directory)
                || s.directory.eq_ignore_ascii_case(&directory)
        })
        .ok_or_else(|| {
            format_skill_error(
                "SKILL_NOT_FOUND",
                &[("directory", &directory)],
                Some("checkRepoUrl"),
            )
        })?;

    service
        .0
        .install(&app_state.db, &skill, &app_type)
        .await
        .map_err(|e| e.to_string())?;

    Ok(true)
}

/// 卸载技能（兼容旧 API）
#[tauri::command]
pub fn uninstall_skill(
    directory: String,
    app_state: State<'_, AppState>,
) -> Result<SkillUninstallResult, String> {
    uninstall_skill_for_app("claude".to_string(), directory, app_state)
}

/// 卸载指定应用的技能（兼容旧 API）
#[tauri::command]
pub fn uninstall_skill_for_app(
    app: String,
    directory: String,
    app_state: State<'_, AppState>,
) -> Result<SkillUninstallResult, String> {
    let _ = parse_skill_target(&app)?; // 验证参数

    // 通过 directory 找到对应的 skill id
    let skills = SkillService::get_all_installed(&app_state.db).map_err(|e| e.to_string())?;

    let skill = skills
        .into_iter()
        .find(|s| s.directory.eq_ignore_ascii_case(&directory))
        .ok_or_else(|| format!("未找到已安装的 Skill: {directory}"))?;

    SkillService::uninstall(&app_state.db, &skill.id).map_err(|e| e.to_string())
}

// ========== 仓库管理命令 ==========

/// 获取技能仓库列表
#[tauri::command]
pub fn get_skill_repos(app_state: State<'_, AppState>) -> Result<Vec<SkillRepo>, String> {
    app_state.db.get_skill_repos().map_err(|e| e.to_string())
}

/// 添加技能仓库
#[tauri::command]
pub fn add_skill_repo(
    repo: SkillRepo,
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<bool, String> {
    // 整个结构体由前端反序列化而来，owner/name/branch 会被拼进归档下载 URL。
    // 主防线在 download_repo，这里让非法值当场报错而不是沉淀进表。
    SkillService::validate_repo_ref(&repo.owner, &repo.name, &repo.branch)
        .map_err(|e| e.to_string())?;
    app_state
        .db
        .save_skill_repo(&repo)
        .map_err(|e| e.to_string())?;
    service.0.invalidate_discovery_cache();
    Ok(true)
}

/// 删除技能仓库
#[tauri::command]
pub fn remove_skill_repo(
    owner: String,
    name: String,
    service: State<'_, SkillServiceState>,
    app_state: State<'_, AppState>,
) -> Result<bool, String> {
    app_state
        .db
        .delete_skill_repo(&owner, &name)
        .map_err(|e| e.to_string())?;
    service.0.invalidate_discovery_cache();
    Ok(true)
}

/// 从 ZIP 文件安装 Skills
#[tauri::command]
pub fn install_skills_from_zip(
    file_path: String,
    current_app: String,
    app_state: State<'_, AppState>,
) -> Result<Vec<SkillInstallReceipt>, String> {
    let app_type = parse_skill_target(&current_app)?;
    let path = std::path::Path::new(&file_path);

    SkillService::install_from_zip(&app_state.db, path, &app_type).map_err(|e| e.to_string())
}
