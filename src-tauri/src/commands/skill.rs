//! Skills 命令层
//!
//! v3.10.0+ 统一管理架构：
//! - 使用 Skills 专用的九目标开关；QoderWork/TRAE Work/WorkBuddy 不进入通用 AppType 域
//! - SSOT 存储在 ~/.fyagent/skills/

use crate::app_config::{InstalledSkill, SkillTargetId, UnmanagedSkill};
use crate::services::batch_toggle::{self, BatchToggleOperation};
use crate::services::skill::{
    ImportSkillSelection, MigrationResult, SkillBackupEntry, SkillInstallReceipt, SkillService,
    SkillStorageLocation, SkillUninstallResult, SkillUpdateInfo,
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

fn normalize_batch_toggle_skill_operations(
    operations: Option<Vec<BatchToggleOperation>>,
    ids: Option<Vec<String>>,
    target: Option<String>,
    enabled: Option<bool>,
    expected_identities: Option<BTreeMap<String, serde_json::Value>>,
) -> Result<Vec<BatchToggleOperation>, String> {
    batch_toggle::normalize(
        operations,
        ids,
        target,
        enabled,
        expected_identities,
        |target| SkillTargetId::from_str(target).map(SkillTargetId::as_str),
    )
    .map_err(|e| e.to_string())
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
    let operations = normalize_batch_toggle_skill_operations(
        operations,
        ids,
        target,
        enabled,
        expected_identities,
    )?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_toggle_skill_app_forwards_expected_identities() {
        let mut expected_identities = BTreeMap::new();
        expected_identities.insert(
            "local:demo".to_owned(),
            serde_json::json!({"id": "local:demo", "name": "Demo"}),
        );

        let normalized = normalize_batch_toggle_skill_operations(
            None,
            Some(vec!["local:demo".to_owned()]),
            Some("claude".to_owned()),
            Some(true),
            Some(expected_identities.clone()),
        )
        .unwrap();

        assert_eq!(normalized.len(), 1);
        assert_eq!(normalized[0].id, "local:demo");
        assert_eq!(normalized[0].target, "claude");
        assert!(normalized[0].enabled);
        assert_eq!(
            normalized[0].expected_identity,
            expected_identities.get("local:demo").cloned()
        );
    }
}
