use indexmap::IndexMap;
use sha2::{Digest, Sha256};
use std::io::ErrorKind;
use std::path::Path;

use super::change_snapshot::config_write::UserConfigWrite;
use crate::app_config::AppType;
use crate::config::write_text_file;
use crate::error::AppError;
use crate::prompt::Prompt;
use crate::prompt_files::prompt_file_path;
use crate::store::AppState;
use std::sync::{Mutex, MutexGuard};

#[cfg(test)]
thread_local! {
    static AFTER_PROMPT_WRITE_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    static AFTER_PROMPT_RECEIPT_VALIDATION_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    static BEFORE_PROMPT_LOCK_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

static PROMPT_MUTATION_LOCK: Mutex<()> = Mutex::new(());

// Prompt DB rows and the shared live file form one lifecycle state. Serialize
// each synchronous mutation from its first DB read through file/DAO commit and
// any compensation. The snapshot transaction takes the same lifecycle lock
// as import, projection and readback before locking the restore lease.
// Take this lock before the nonblocking restore lease so another prompt writer
// waits here instead of being mistaken for an active database restore.
#[cfg(test)]
pub(super) fn before_prompt_lock() {
    BEFORE_PROMPT_LOCK_HOOK.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
}

pub(super) fn prompt_mutation_lock() -> MutexGuard<'static, ()> {
    PROMPT_MUTATION_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn after_prompt_receipt_validation() {
    #[cfg(test)]
    AFTER_PROMPT_RECEIPT_VALIDATION_HOOK.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
}

fn after_prompt_file_write() {
    #[cfg(test)]
    AFTER_PROMPT_WRITE_HOOK.with(|hook| {
        if let Some(hook) = hook.borrow_mut().take() {
            hook();
        }
    });
}

/// 安全地获取当前 Unix 时间戳
fn get_unix_timestamp() -> Result<i64, AppError> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .map_err(|e| AppError::Message(format!("Failed to get system time: {e}")))
}

pub struct PromptService;

fn project_prompt_set_to_path(
    prompts: &IndexMap<String, Prompt>,
    target_path: &Path,
) -> Result<Option<String>, AppError> {
    let enabled: Vec<(&String, &Prompt)> = prompts
        .iter()
        .filter(|(_, prompt)| prompt.enabled)
        .collect();

    if let Some((_, prompt)) = enabled.first() {
        write_text_file(target_path, &prompt.content)?;
    }
    // With nothing enabled, leave the target file untouched. This projection
    // only runs after a database restore, and the live file is not part of
    // the sync payload — clearing it here would wipe local content the
    // restored snapshot never contained. Disabling the last prompt from the
    // UI clears an unchanged managed file via `PromptService::upsert_prompt`.

    if enabled.len() <= 1 {
        return Ok(None);
    }

    let ids = enabled
        .iter()
        .map(|(id, _)| id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    Ok(Some(format!(
        "有多条提示词处于启用状态，只写入了一条。请检查启用设置（条目 ID：{ids}）。"
    )))
}

impl PromptService {
    pub fn get_prompts(
        state: &AppState,
        app: AppType,
    ) -> Result<IndexMap<String, Prompt>, AppError> {
        let _mutation = prompt_mutation_lock();
        state.db.get_prompts(app.as_str())
    }

    /// Overlay the live text for export without advancing the managed baseline.
    pub(crate) fn get_prompts_for_projection_readonly(
        state: &AppState,
        app: AppType,
        warnings: &mut Vec<String>,
    ) -> Result<IndexMap<String, Prompt>, AppError> {
        let _mutation = prompt_mutation_lock();
        let _restore = super::database_restore::restore_mutex()
            .try_lock()
            .map_err(|_| AppError::Message("数据库正在恢复，请稍后重试。".into()))?;
        let mut prompts = state.db.get_prompts(app.as_str())?;
        let content = match Self::get_current_file_content_unlocked(&app) {
            Ok(Some(content)) if !content.trim().is_empty() => content,
            Ok(_) => return Ok(prompts),
            Err(error) => {
                warnings.push(format!(
                    "无法读取 {} 当前提示词文件，仅使用已保存的模板：{error}",
                    app.as_str()
                ));
                return Ok(prompts);
            }
        };

        if let Some(active) = prompts.values_mut().find(|prompt| prompt.enabled) {
            active.content = content;
        } else {
            let base = format!("live-{}", app.as_str());
            let mut id = base.clone();
            let mut suffix = 1;
            while prompts.contains_key(&id) {
                id = format!("{base}-{suffix}");
                suffix += 1;
            }
            let live = Prompt {
                id: id.clone(),
                name: format!("{} 全局提示词", app.as_str()),
                content,
                description: Some("从当前生效的文件自动导入".to_string()),
                enabled: true,
                created_at: None,
                updated_at: None,
            };
            prompts.insert(id, live);
        }
        Ok(prompts)
    }

    pub fn upsert_prompt(
        state: &AppState,
        app: AppType,
        _id: &str,
        prompt: Prompt,
    ) -> Result<(), AppError> {
        UserConfigWrite::PromptUpsert {
            app,
            id: prompt.id.clone(),
            prompt,
        }
        .apply(state, None)
        .map(|_| ())
    }

    // The caller owns the lifecycle lock, the restore lease and the exact
    // captured file bytes. A newly enabled draft never needs a separate save.
    pub(crate) fn commit_snapshot(
        state: &AppState,
        app: &AppType,
        path: &Path,
        live: Option<&[u8]>,
        previous: Option<&Prompt>,
        prompt: &Prompt,
        commit: impl FnOnce() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        if let Some(previous) = previous.filter(|p| p.enabled) {
            if let Some(bytes) = live.filter(|bytes| *bytes != previous.content.as_bytes()) {
                let prompts = state.db.get_prompts(app.as_str())?;
                if !prompts.values().any(|p| {
                    !p.enabled && p.id.starts_with("backup-") && p.content.as_bytes() == bytes
                }) {
                    Self::save_external_backup(state, app, bytes)?;
                }
                if prompt.enabled {
                    return Err(AppError::Conflict(
                        "提示词文件已被外部修改，已在提示词库保留快照。本次编辑未写入，请核对当前文件后再保存。".into(),
                    ));
                }
                return commit();
            }
            if !prompt.enabled && live.is_none() {
                return commit();
            }
        } else if let Some(bytes) = live.filter(|bytes| !bytes.is_empty()) {
            let prompts = state.db.get_prompts(app.as_str())?;
            if !prompts.values().any(|p| p.content.as_bytes() == bytes)
                && prompt.content.as_bytes() != bytes
            {
                Self::save_external_backup(state, app, bytes)?;
            }
        }
        let content = if prompt.enabled { &prompt.content } else { "" };
        let _expected = Self::expect_live_preimage(path, live)?;
        let (receipt, postimage) = Self::write_prompt_file(path, content)?;
        if let Err(database_error) = commit() {
            return match Self::compensate_prompt_file_write(path, receipt, postimage) {
                Ok(()) => Err(database_error),
                Err(_) => Err(AppError::Config("snapshot_compensation_incomplete".into())),
            };
        }
        Ok(())
    }

    fn expect_live_preimage(
        path: &Path,
        bytes: Option<&[u8]>,
    ) -> Result<crate::config::FileRestoreScope, AppError> {
        // Recheck the bytes compared with the library under the file writer lock.
        let digest = bytes.map(|bytes| format!("{:x}", Sha256::digest(bytes)));
        crate::config::file_restore_scope(vec![(path.to_path_buf(), digest)])
    }

    fn save_external_backup(state: &AppState, app: &AppType, bytes: &[u8]) -> Result<(), AppError> {
        if super::change_snapshot::contains_rotating_authorization(bytes) {
            return Err(AppError::Conflict(
                "外部提示词可能含登录信息，已保留原文件。请移除敏感内容后再保存。".into(),
            ));
        }
        let content = std::str::from_utf8(bytes).map_err(|error| {
            AppError::Message(format!(
                "当前提示词文件不是有效 UTF-8，已保留原文件：{error}"
            ))
        })?;
        let timestamp = get_unix_timestamp()?;
        let backup = Prompt {
            id: format!("backup-{}", uuid::Uuid::new_v4()),
            name: format!(
                "外部提示词 {}",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
            ),
            content: content.to_string(),
            description: Some("保留的外部修改快照".to_string()),
            enabled: false,
            created_at: Some(timestamp),
            updated_at: Some(timestamp),
        };
        state.db.save_prompt(app.as_str(), &backup)
    }

    fn write_prompt_file(
        target_path: &std::path::Path,
        content: &str,
    ) -> Result<(Option<String>, Option<Option<String>>), AppError> {
        let _scope = crate::config::file_mutation_scope();
        write_text_file(target_path, content)?;
        after_prompt_file_write();
        // Read the latest ID first, then verify the scope captured that
        // operation; reversing the order would reopen the receipt race window.
        let recovery_after = Self::prompt_file_recovery_id(target_path).map_err(|error| {
            AppError::Message(format!(
                "live 文件已写入，但读取提示词保存记录失败：{error}"
            ))
        })?;
        let expected_postimage =
            crate::config::file_mutation_expected_hash(target_path).map_err(|error| {
                AppError::Message(format!(
                    "live 文件已写入，但本次写入归属已变化；保留并发写入：{error}"
                ))
            })?;
        // The service lifecycle lock must remain held across this point and
        // the DAO commit; tests pause here to prove a second switch waits.
        after_prompt_receipt_validation();
        Ok((recovery_after, expected_postimage))
    }

    fn prompt_file_recovery_id(target_path: &std::path::Path) -> Result<Option<String>, AppError> {
        Ok(crate::config::file_recovery(target_path)?.map(|recovery| recovery.receipt_id))
    }

    fn compensate_prompt_file_write(
        target_path: &std::path::Path,
        recovery_after: Option<String>,
        expected_postimage: Option<Option<String>>,
    ) -> Result<(), AppError> {
        if expected_postimage.is_none() {
            // The scoped writer did not touch the file. In particular, never
            // treat an older undo marker as a receipt for this no-op.
            return Ok(());
        }
        let Some(receipt_id) = recovery_after else {
            return Err(AppError::Message("未找到本次提示词的保存记录".to_string()));
        };
        let recovery = crate::config::file_recovery(target_path)?;
        if recovery.as_ref().map(|entry| entry.receipt_id.as_str()) != Some(receipt_id.as_str()) {
            return Err(AppError::Message(
                "提示词保存记录已变化，已保留当前文件".to_string(),
            ));
        }
        match recovery.filter(|entry| entry.can_restore) {
            Some(_) => crate::config::restore_file_recovery(target_path, &receipt_id),
            None => Err(AppError::Message(
                "找不到可验证的提示词文件恢复记录".to_string(),
            )),
        }
    }

    pub fn delete_prompt(state: &AppState, app: AppType, id: &str) -> Result<(), AppError> {
        UserConfigWrite::PromptDelete {
            app,
            id: id.to_owned(),
        }
        .apply(state, None)
        .map(|_| ())
    }

    pub fn enable_prompt(state: &AppState, app: AppType, id: &str) -> Result<(), AppError> {
        UserConfigWrite::PromptEnable {
            app,
            id: id.to_owned(),
        }
        .apply(state, None)
        .map(|_| ())
    }

    pub fn import_from_file(state: &AppState, app: AppType) -> Result<String, AppError> {
        Self::import_from_file_at(state, app, get_unix_timestamp()?)
    }

    fn import_from_file_at(
        state: &AppState,
        app: AppType,
        timestamp: i64,
    ) -> Result<String, AppError> {
        let _mutation = prompt_mutation_lock();
        let _restore = super::database_restore::restore_mutex()
            .try_lock()
            .map_err(|_| AppError::Message("数据库正在恢复，请稍后重试。".into()))?;
        Self::import_from_file_at_unlocked(state, app, timestamp)
    }

    fn import_from_file_at_unlocked(
        state: &AppState,
        app: AppType,
        timestamp: i64,
    ) -> Result<String, AppError> {
        let file_path = prompt_file_path(&app)?;

        let content = Self::read_prompt_file(&file_path)
            .map_err(|error| match error {
                AppError::Config(code) => AppError::io(
                    &file_path,
                    std::io::Error::new(ErrorKind::PermissionDenied, code),
                ),
                error => error,
            })?
            .ok_or_else(|| AppError::io(&file_path, ErrorKind::NotFound.into()))?;

        // Every explicit import is a new library entry, even within one second.
        let id = format!("imported-{}", uuid::Uuid::new_v4());
        let prompt = Prompt {
            id: id.clone(),
            name: format!(
                "导入的提示词 {}",
                chrono::Local::now().format("%Y-%m-%d %H:%M")
            ),
            content,
            description: Some("从现有配置文件导入".to_string()),
            enabled: false,
            created_at: Some(timestamp),
            updated_at: Some(timestamp),
        };

        state.db.save_prompt(app.as_str(), &prompt)?;
        Ok(id)
    }

    pub fn get_current_file_content(app: AppType) -> Result<Option<String>, AppError> {
        let _mutation = prompt_mutation_lock();
        Self::get_current_file_content_unlocked(&app)
    }

    fn get_current_file_content_unlocked(app: &AppType) -> Result<Option<String>, AppError> {
        Self::read_prompt_file(&prompt_file_path(app)?)
    }

    fn read_prompt_file(path: &Path) -> Result<Option<String>, AppError> {
        crate::config::read_user_file(path)?
            .map(|bytes| {
                String::from_utf8(bytes).map_err(|error| {
                    AppError::io(
                        path,
                        std::io::Error::new(ErrorKind::InvalidData, error.utf8_error()),
                    )
                })
            })
            .transpose()
    }

    /// Project the database SSOT without backfilling stale live files during restore.
    pub fn sync_to_live(state: &AppState, app: AppType) -> Result<(), AppError> {
        let _mutation = prompt_mutation_lock();
        if matches!(app, AppType::ClaudeDesktop) {
            return Ok(());
        }

        let prompts = state.db.get_prompts(app.as_str())?;
        let target_path = prompt_file_path(&app)?;
        if let Some(warning) = project_prompt_set_to_path(&prompts, &target_path)? {
            return Err(AppError::Message(warning));
        }
        Ok(())
    }

    /// Best-effort projection for every Prompt-capable application.
    pub fn sync_all_to_live(state: &AppState) -> Result<(), AppError> {
        let mut failures = Vec::new();
        for app in AppType::all() {
            if matches!(app, AppType::ClaudeDesktop) {
                continue;
            }
            if let Err(error) = Self::sync_to_live(state, app.clone()) {
                log::warn!("同步 Prompt 到 {app:?} 失败: {error}");
                failures.push(format!("{}: {error}", app.as_str()));
            }
        }

        if failures.is_empty() {
            Ok(())
        } else {
            Err(AppError::Message(format!(
                "部分应用 Prompt 同步失败: {}",
                failures.join("; ")
            )))
        }
    }

    /// 首次启动时从现有提示词文件自动导入（如果存在）
    /// 返回导入的数量
    pub fn import_from_file_on_first_launch(
        state: &AppState,
        app: AppType,
    ) -> Result<usize, AppError> {
        let _mutation = prompt_mutation_lock();
        let _restore = super::database_restore::restore_mutex()
            .try_lock()
            .map_err(|_| AppError::Message("数据库正在恢复，请稍后重试。".into()))?;
        Self::import_from_file_on_first_launch_unlocked(state, app)
    }

    fn import_from_file_on_first_launch_unlocked(
        state: &AppState,
        app: AppType,
    ) -> Result<usize, AppError> {
        // 幂等性保护：该应用已有提示词则跳过
        let existing = state.db.get_prompts(app.as_str())?;
        if !existing.is_empty() {
            return Ok(0);
        }

        let content = match Self::get_current_file_content_unlocked(&app) {
            Ok(Some(content)) => content,
            Ok(None) => return Ok(0),
            Err(e) => {
                log::warn!("读取 {} 提示词文件失败: {e}", app.as_str());
                return Ok(0);
            }
        };

        // 检查内容是否为空
        if content.trim().is_empty() {
            return Ok(0);
        }

        log::info!("发现提示词文件，自动导入: {}", app.as_str());

        // 创建提示词对象
        let timestamp = get_unix_timestamp()?;
        let id = format!("auto-imported-{timestamp}");
        let prompt = Prompt {
            id: id.clone(),
            name: format!(
                "Auto-imported Prompt {}",
                chrono::Local::now().format("%Y-%m-%d %H:%M")
            ),
            content,
            description: Some("Automatically imported on first launch".to_string()),
            enabled: true, // 首次导入时自动启用
            created_at: Some(timestamp),
            updated_at: Some(timestamp),
        };

        // 保存到数据库
        state.db.save_prompt(app.as_str(), &prompt)?;

        log::info!("自动导入完成: {}", app.as_str());
        Ok(1)
    }
}

#[cfg(test)]
mod tests;
