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
        let live = crate::config::read_user_file(target_path)?;
        if live
            .as_deref()
            .is_some_and(super::managed_block::contains_persona)
            || super::managed_block::contains_persona(prompt.content.as_bytes())
        {
            return Ok(Some(
                "已保留包含数字人格的文件。请先在数字人格中核对内容，再启用整份提示词。".into(),
            ));
        }
        let _expected = PromptService::expect_live_preimage(target_path, live.as_deref())?;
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
        if live.is_some_and(super::managed_block::contains_persona)
            || super::managed_block::contains_persona(prompt.content.as_bytes())
        {
            if !prompt.enabled {
                return commit();
            }
            return Err(AppError::Conflict(
                "已保留数字人格和手写内容。请先在数字人格中移除写入的内容，再启用整份提示词。"
                    .into(),
            ));
        }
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

        if super::managed_block::contains_persona(content.as_bytes()) {
            return Err(AppError::Conflict(
                "文件包含数字人格。请在数字人格中编辑这些内容，或只复制手写部分来新建提示词。"
                    .into(),
            ));
        }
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

        // An empty prompt library can trigger this on every restart. A persona
        // publication must never become an enabled whole-file prompt.
        if content.trim().is_empty() || super::managed_block::contains_persona(content.as_bytes()) {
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
mod tests {
    use super::*;
    use crate::database::Database;
    use serial_test::serial;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    struct TestHome {
        previous_home: Option<std::ffi::OsString>,
        previous_settings: Option<crate::settings::AppSettings>,
    }

    impl TestHome {
        fn set(path: &Path) -> Self {
            let previous_home = std::env::var_os("FYAGENT_TEST_HOME");
            let mut guard = Self {
                previous_home,
                previous_settings: None,
            };
            std::env::set_var("FYAGENT_TEST_HOME", path);
            assert_eq!(crate::config::get_home_dir(), path);
            // Snapshot after the override is active: lazy settings initialization
            // must resolve only inside this fixture, never the real user profile.
            guard.previous_settings = Some(crate::settings::get_settings());
            crate::settings::reload_settings().unwrap();
            guard
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            // Restore the in-memory snapshot without persisting it. In
            // particular, do not reload after restoring FYAGENT_TEST_HOME:
            // on Windows that would consult the frozen Shell-user context.
            if let Some(settings) = self.previous_settings.take() {
                crate::settings::replace_settings_in_memory_for_test(settings);
            }
            match self.previous_home.take() {
                Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
        }
    }

    fn setup() -> (tempfile::TempDir, TestHome, AppState, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let guard = TestHome::set(home.path());
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let live = prompt_file_path(&AppType::Claude).unwrap();
        assert!(live.starts_with(home.path()));
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        (home, guard, state, live)
    }

    #[test]
    #[serial_test::serial]
    fn startup_skips_persona_publications_and_keeps_plain_prompt_import() {
        let (home, _guard, state, _) = setup();
        let path = prompt_file_path(&AppType::Codex).unwrap();
        assert!(path.starts_with(home.path()));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let import =
            || PromptService::import_from_file_on_first_launch(&state, AppType::Codex).unwrap();
        for content in [
            "<!-- fuyu:persona:start -->\n规则\n<!-- fuyu:persona:end -->\n",
            "手写内容\n<!-- fuyu:persona:start -->\n规则\n<!-- fuyu:persona:end -->\n",
            "手写内容\n<!-- fuyu:persona:start -->\n中断",
        ] {
            fs::write(&path, content).unwrap();
            assert_eq!(import(), 0);
            assert!(state.db.get_prompts("codex").unwrap().is_empty());
            assert_eq!(fs::read_to_string(&path).unwrap(), content);
        }
        fs::write(&path, "手写内容").unwrap();
        assert_eq!(import(), 1);
        assert_eq!(import(), 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), "手写内容");
    }

    #[test]
    #[serial_test::serial]
    fn prompt_restore_preserves_owned_persona_and_handwritten_notes() {
        let (_home, _guard, _, path) = setup();
        let original = "手写内容\n<!-- fuyu:persona:start -->\n中文\n<!-- fuyu:persona:end -->\n";
        fs::write(&path, original).unwrap();
        let entries = IndexMap::from([("one".into(), prompt("one", true))]);
        let warning = project_prompt_set_to_path(&entries, &path).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), original);
        assert!(warning.is_some());
    }

    fn prompt(id: &str, enabled: bool) -> Prompt {
        Prompt {
            id: id.to_string(),
            name: format!("Prompt {id}"),
            content: format!("Library content for {id}\n"),
            description: None,
            enabled,
            created_at: Some(1_000),
            updated_at: Some(1_000),
        }
    }

    fn seed_live_with_recovery(live: &Path) {
        fs::write(live, "Previous live content\n").unwrap();
        write_text_file(live, "External live content\r\n保留原文\n").unwrap();
        assert!(live.with_extension("md.fyagent.backup").exists());
        assert!(live.with_extension("md.fyagent.undo.json").exists());
    }

    #[derive(Debug, PartialEq)]
    struct FileSnapshot {
        name: std::ffi::OsString,
        bytes: Vec<u8>,
        modified: std::time::SystemTime,
        permissions: fs::Permissions,
    }

    fn snapshot(directory: &Path) -> Vec<FileSnapshot> {
        let mut files: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let metadata = entry.metadata().unwrap();
                FileSnapshot {
                    name: entry.file_name(),
                    bytes: fs::read(entry.path()).unwrap(),
                    modified: metadata.modified().unwrap(),
                    permissions: metadata.permissions(),
                }
            })
            .collect();
        files.sort_by(|a, b| a.name.cmp(&b.name));
        files
    }

    #[test]
    #[serial]
    fn issue_141_disabled_create_preserves_live_and_recovery() {
        let (_home, _guard, state, live) = setup();
        seed_live_with_recovery(&live);
        // An enabled record with the same key in another app is unrelated.
        state
            .db
            .save_prompt("codex", &prompt("draft", true))
            .unwrap();
        let before = snapshot(live.parent().unwrap());

        PromptService::upsert_prompt(&state, AppType::Claude, "draft", prompt("draft", false))
            .unwrap();

        let saved = state.db.get_prompts("claude").unwrap();
        assert!(!saved["draft"].enabled);
        assert_eq!(saved["draft"].content, prompt("draft", false).content);
        assert!(state.db.get_prompts("codex").unwrap()["draft"].enabled);
        assert_eq!(snapshot(live.parent().unwrap()), before);
    }

    #[test]
    #[serial]
    fn issue_141_disabled_edit_preserves_live_and_recovery() {
        let (_home, _guard, state, live) = setup();
        seed_live_with_recovery(&live);
        let mut draft = prompt("draft", false);
        state.db.save_prompt("claude", &draft).unwrap();
        let before = snapshot(live.parent().unwrap());
        draft.content = "Edited library text\n".to_string();
        draft.updated_at = Some(2_000);

        PromptService::upsert_prompt(&state, AppType::Claude, "draft", draft).unwrap();

        let saved = state.db.get_prompts("claude").unwrap();
        assert_eq!(saved["draft"].content, "Edited library text\n");
        assert_eq!(saved["draft"].updated_at, Some(2_000));
        assert_eq!(snapshot(live.parent().unwrap()), before);
    }

    #[test]
    #[serial]
    fn public_import_missing_source_preserves_library_and_recovery() {
        let (_home, _guard, state, live) = setup();
        seed_live_with_recovery(&live);
        state
            .db
            .save_prompt("claude", &prompt("existing", false))
            .unwrap();
        fs::remove_file(&live).unwrap();
        let before = snapshot(live.parent().unwrap());
        let error = PromptService::import_from_file(&state, AppType::Claude).unwrap_err();
        assert!(matches!(error, AppError::Io { ref source, .. }
            if source.kind() == std::io::ErrorKind::NotFound));
        let library = state.db.get_prompts("claude").unwrap();
        assert_eq!(library.len(), 1);
        assert_eq!(
            library["existing"].content,
            prompt("existing", false).content
        );
        assert!(!live.exists());
        assert_eq!(snapshot(live.parent().unwrap()), before);
    }

    #[test]
    #[serial]
    fn public_import_directory_source_returns_permission_denied_and_preserves_recovery() {
        let (_home, _guard, state, live) = setup();
        seed_live_with_recovery(&live);
        state
            .db
            .save_prompt("claude", &prompt("existing", false))
            .unwrap();
        fs::remove_file(&live).unwrap();
        fs::create_dir(&live).unwrap();
        fs::write(live.join("retained.txt"), "source directory preimage").unwrap();
        let source_before = snapshot(&live);
        let recovery_paths = [
            live.with_extension("md.fyagent.backup"),
            live.with_extension("md.fyagent.undo.json"),
        ];
        let recovery_snapshot = || {
            recovery_paths
                .iter()
                .map(|path| {
                    let metadata = fs::metadata(path).unwrap();
                    FileSnapshot {
                        name: path.file_name().unwrap().to_os_string(),
                        bytes: fs::read(path).unwrap(),
                        modified: metadata.modified().unwrap(),
                        permissions: metadata.permissions(),
                    }
                })
                .collect::<Vec<_>>()
        };
        let recovery_before = recovery_snapshot();
        let error = PromptService::import_from_file(&state, AppType::Claude).unwrap_err();
        assert!(matches!(error, AppError::Io { ref source, .. }
            if source.kind() == ErrorKind::PermissionDenied));
        let library = state.db.get_prompts("claude").unwrap();
        assert_eq!(library.len(), 1);
        assert_eq!(
            library["existing"].content,
            prompt("existing", false).content
        );
        assert!(live.is_dir());
        assert_eq!(snapshot(&live), source_before);
        assert_eq!(recovery_snapshot(), recovery_before);
    }

    #[test]
    #[serial]
    fn public_import_dao_refusal_is_not_source_io_and_preserves_preimages() {
        let (_home, _guard, state, live) = setup();
        seed_live_with_recovery(&live);
        state
            .db
            .save_prompt("claude", &prompt("existing", false))
            .unwrap();
        let before = snapshot(live.parent().unwrap());
        state
            .db
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER reject_public_import BEFORE INSERT ON prompts
             WHEN NEW.app_type = 'claude' AND NEW.id LIKE 'imported-%'
             BEGIN SELECT RAISE(ABORT, 'injected public import refusal'); END;",
            )
            .unwrap();
        let error = PromptService::import_from_file(&state, AppType::Claude).unwrap_err();
        assert!(matches!(error, AppError::Database(_)));
        let library = state.db.get_prompts("claude").unwrap();
        assert_eq!(library.len(), 1);
        assert_eq!(
            library["existing"].content,
            prompt("existing", false).content
        );
        assert_eq!(snapshot(live.parent().unwrap()), before);
    }

    #[test]
    #[serial]
    fn public_import_invalid_utf8_preserves_library_source_and_recovery() {
        let (_home, _guard, state, live) = setup();
        seed_live_with_recovery(&live);
        state
            .db
            .save_prompt("claude", &prompt("existing", false))
            .unwrap();
        fs::write(&live, [0xff, 0xfe, 0x80]).unwrap();
        let before = snapshot(live.parent().unwrap());
        let error = PromptService::import_from_file(&state, AppType::Claude).unwrap_err();
        assert!(matches!(error, AppError::Io { ref source, .. }
            if source.kind() == std::io::ErrorKind::InvalidData));
        let library = state.db.get_prompts("claude").unwrap();
        assert_eq!(library.len(), 1);
        assert_eq!(
            library["existing"].content,
            prompt("existing", false).content
        );
        assert_eq!(snapshot(live.parent().unwrap()), before);
    }

    #[test]
    #[serial]
    fn issue_141_disabled_import_preserves_live_and_recovery() {
        let (_home, _guard, state, live) = setup();
        seed_live_with_recovery(&live);
        let content = fs::read_to_string(&live).unwrap();
        let before = snapshot(live.parent().unwrap());

        let id = PromptService::import_from_file(&state, AppType::Claude).unwrap();

        let saved = state.db.get_prompts("claude").unwrap();
        assert!(!saved[&id].enabled);
        assert_eq!(saved[&id].content, content);
        assert_eq!(snapshot(live.parent().unwrap()), before);
    }

    #[test]
    #[serial]
    fn iteration_resources_enable_db_rejection_keeps_old_prompt_and_retry_switches_cleanly() {
        let (_home, _guard, state, live) = setup();
        let mut original = prompt("switch-a", true);
        original.content = "Original A library body\n".to_string();
        PromptService::upsert_prompt(&state, AppType::Claude, "switch-a", original.clone())
            .unwrap();
        let mut target = prompt("switch-b", false);
        target.content = "Target B library body\n".to_string();
        PromptService::upsert_prompt(&state, AppType::Claude, "switch-b", target.clone()).unwrap();
        state
            .db
            .reject_prompt_state_for_test("switch-b", true, true);
        assert!(PromptService::enable_prompt(&state, AppType::Claude, "switch-b").is_err());
        let after_failure = state.db.get_prompts("claude").unwrap();
        assert!(after_failure["switch-a"].enabled);
        assert_eq!(after_failure["switch-a"].content, original.content);
        assert!(!after_failure["switch-b"].enabled);
        assert_eq!(fs::read_to_string(&live).unwrap(), original.content);
        assert_eq!(
            fs::read(live.with_extension("md.fyagent.backup")).unwrap(),
            original.content.as_bytes()
        );

        // Recreate the stale live/old-DB state that a crash or failed
        // compensation can leave; retry must not attribute B's bytes to A.
        write_text_file(&live, &target.content).unwrap();
        state
            .db
            .reject_prompt_state_for_test("switch-b", true, false);
        PromptService::enable_prompt(&state, AppType::Claude, "switch-b").unwrap();
        let after_retry = state.db.get_prompts("claude").unwrap();
        assert!(after_retry["switch-b"].enabled);
        assert!(!after_retry["switch-a"].enabled);
        assert_eq!(after_retry["switch-a"].content, original.content);
        assert_eq!(after_retry.values().filter(|item| item.enabled).count(), 1);
        assert_eq!(fs::read_to_string(&live).unwrap(), target.content);
    }

    #[test]
    #[serial]
    fn projection_includes_unmanaged_live_file_alongside_disabled_templates() {
        let (_home, _guard, state, live) = setup();
        fs::write(&live, "unmanaged instructions\r\n").unwrap();

        for template in [None, Some(prompt("live-claude", false))] {
            if let Some(template) = &template {
                state.db.save_prompt("claude", template).unwrap();
            }
            let saved = state.db.get_prompts("claude").unwrap();
            let (entries, warnings) =
                crate::services::workspace_pack::projection::collect_prompt_projections(&state);
            assert!(warnings.is_empty(), "{warnings:?}");
            let prompts: Vec<_> = entries
                .iter()
                .filter(|entry| entry.app == "claude")
                .map(|entry| &entry.prompt)
                .collect();
            assert_eq!(prompts.len(), saved.len() + 1);
            let active = prompts.iter().find(|p| p.enabled).unwrap();
            assert_eq!(active.content, "unmanaged instructions\r\n");
            if let Some(template) = template {
                assert_ne!(active.id, template.id);
                assert!(prompts
                    .iter()
                    .any(|p| !p.enabled && p.id == template.id && p.content == template.content));
            }
            assert_eq!(
                serde_json::json!(state.db.get_prompts("claude").unwrap()),
                serde_json::json!(saved)
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[serial]
    fn prompt_import_preview_and_export_refuse_linked_live_file() {
        use crate::services::workspace_pack::{
            export_workspace_pack, preview_workspace_pack_export, schema::decode_pack_container,
            WorkspacePackExportRequest,
        };
        let (home, _guard, state, live) = setup();
        let target = home.path().join("private.txt");
        std::os::unix::fs::symlink(&target, &live).unwrap();
        assert!(PromptService::get_current_file_content(AppType::Claude).is_err());
        fs::write(&target, "private instructions").unwrap();
        assert!(PromptService::get_current_file_content(AppType::Claude).is_err());
        assert_eq!(
            PromptService::import_from_file_on_first_launch(&state, AppType::Claude).unwrap(),
            0
        );
        assert!(state.db.get_prompts("claude").unwrap().is_empty());

        let path = home.path().join("prompts.fyagent-pack");
        let request: WorkspacePackExportRequest = serde_json::from_value(serde_json::json!({
            "targetPath": path,
            "options": {"includeModels":false, "includeCustomTemplates":false, "includeMcp":false,
                        "includePrompts":true, "includeSkills":false, "includeSessions":false}
        }))
        .unwrap();
        let preview = preview_workspace_pack_export(&state, request.options.clone()).unwrap();
        assert_eq!(preview.counts.prompts, 0);
        assert!(preview
            .warnings
            .iter()
            .any(|warning| warning.contains("claude")));
        assert!(!serde_json::to_string(&preview)
            .unwrap()
            .contains("private instructions"));
        export_workspace_pack(&state, request).unwrap();
        let pack = decode_pack_container(&fs::read(path).unwrap()).unwrap();
        assert!(pack.payload.prompts.is_empty());
        assert!(!serde_json::to_string(&pack.manifest)
            .unwrap()
            .contains("private instructions"));

        let error = PromptService::import_from_file(&state, AppType::Claude).unwrap_err();
        assert!(matches!(error, AppError::Io { source, .. }
            if source.kind() == ErrorKind::PermissionDenied));
        assert!(state.db.get_prompts("claude").unwrap().is_empty());
    }

    fn assert_preview_preserves_baseline(state: &AppState, baseline: &str, external: &str) {
        let before = serde_json::json!(state.db.get_prompts("claude").unwrap());
        let library = PromptService::get_prompts(state, AppType::Claude).unwrap();
        assert_eq!(library["active"].content, baseline);
        let (entries, warnings) =
            crate::services::workspace_pack::projection::collect_prompt_projections(state);
        assert!(warnings.is_empty(), "{warnings:?}");
        let entry = entries
            .iter()
            .find(|entry| entry.app == "claude" && entry.prompt.enabled)
            .unwrap();
        assert_eq!(entry.prompt.id, "active");
        assert_eq!(entry.prompt.content, external);
        let saved = state.db.get_prompts("claude").unwrap();
        assert_eq!(serde_json::json!(saved), before);
    }

    #[test]
    #[serial]
    fn external_edits_are_snapshotted_before_rejecting_enabled_edit_after_preview() {
        let (_home, _guard, state, live) = setup();
        let mut active = prompt("active", true);
        PromptService::upsert_prompt(&state, AppType::Claude, "active", active.clone()).unwrap();
        let baseline = active.content.clone();
        active.content = "Local draft".into();
        let external = ["外部修改一\r\n", "外部修改二\n"];
        for body in [external[0], external[1], external[1]] {
            fs::write(&live, body).unwrap();
            assert_preview_preserves_baseline(&state, &baseline, body);
            let error =
                PromptService::upsert_prompt(&state, AppType::Claude, "active", active.clone())
                    .unwrap_err();
            assert!(error.to_string().contains("外部修改"));
            assert!(error.to_string().contains("本次编辑未写入"));
            assert_eq!(fs::read(&live).unwrap(), body.as_bytes());
        }
        let saved = state.db.get_prompts("claude").unwrap();
        assert_eq!(saved["active"].content, baseline);
        assert!(saved["active"].enabled);
        assert_eq!(saved.len(), 3);
        for body in external {
            assert!(saved.values().any(|p| !p.enabled
                && p.id.starts_with("backup-")
                && p.created_at.is_some()
                && p.content == body));
        }
    }

    #[test]
    #[serial]
    fn disabling_last_prompt_after_preview_leaves_external_file_and_preserves_snapshot() {
        let (_home, _guard, state, live) = setup();
        let mut active = prompt("active", true);
        PromptService::upsert_prompt(&state, AppType::Claude, "active", active.clone()).unwrap();
        let external = "External content\r\n";
        fs::write(&live, external).unwrap();
        assert_preview_preserves_baseline(&state, &active.content, external);
        let before = snapshot(live.parent().unwrap());
        active.enabled = false;
        PromptService::upsert_prompt(&state, AppType::Claude, "active", active).unwrap();

        assert_eq!(snapshot(live.parent().unwrap()), before);
        let saved = state.db.get_prompts("claude").unwrap();
        assert!(saved.values().all(|p| !p.enabled));
        assert!(saved
            .values()
            .any(|p| p.id.starts_with("backup-") && p.content == external));
    }

    #[test]
    #[serial]
    fn iteration_resources_enabled_edit_db_rejection_restores_library_and_live() {
        let (_home, _guard, state, live) = setup();
        let original = prompt("edit-enabled", true);
        PromptService::upsert_prompt(&state, AppType::Claude, "edit-enabled", original.clone())
            .unwrap();
        state
            .db
            .reject_prompt_state_for_test("edit-enabled", true, true);
        let mut edited = original.clone();
        edited.content = "Rejected edit body\n".to_string();

        assert!(
            PromptService::upsert_prompt(&state, AppType::Claude, "edit-enabled", edited,).is_err()
        );

        let saved = state.db.get_prompts("claude").unwrap();
        assert!(saved["edit-enabled"].enabled);
        assert_eq!(saved["edit-enabled"].content, original.content);
        assert_eq!(fs::read_to_string(&live).unwrap(), original.content);
        assert_eq!(
            fs::read(live.with_extension("md.fyagent.backup")).unwrap(),
            original.content.as_bytes()
        );
    }

    #[test]
    #[serial]
    fn iteration_resources_enable_file_refusal_leaves_prompt_library_unchanged() {
        let (_home, _guard, state, live) = setup();
        let original = prompt("file-a", true);
        let target = prompt("file-b", false);
        state.db.save_prompt("claude", &original).unwrap();
        state.db.save_prompt("claude", &target).unwrap();
        fs::create_dir(&live).unwrap();

        assert!(PromptService::enable_prompt(&state, AppType::Claude, "file-b").is_err());

        let saved = state.db.get_prompts("claude").unwrap();
        assert!(saved["file-a"].enabled);
        assert_eq!(saved["file-a"].content, original.content);
        assert!(!saved["file-b"].enabled);
        assert_eq!(fs::read_dir(&live).unwrap().count(), 0);
        assert!(!live.with_extension("md.fyagent.backup").exists());
    }

    #[test]
    #[serial]
    fn iteration_resources_disable_file_refusal_leaves_enabled_row_and_obstacle_unchanged() {
        let (_home, _guard, state, live) = setup();
        let active = prompt("disable-file", true);
        state.db.save_prompt("claude", &active).unwrap();
        fs::create_dir(&live).unwrap();
        fs::write(live.join("preserve.txt"), b"blocked live path").unwrap();
        let mut disabled = active.clone();
        disabled.enabled = false;

        assert!(
            PromptService::upsert_prompt(&state, AppType::Claude, "disable-file", disabled,)
                .is_err()
        );

        let saved = state.db.get_prompts("claude").unwrap();
        assert!(saved["disable-file"].enabled);
        assert_eq!(saved["disable-file"].content, active.content);
        assert_eq!(
            fs::read(live.join("preserve.txt")).unwrap(),
            b"blocked live path"
        );
        assert!(!live.with_extension("md.fyagent.backup").exists());
    }

    #[test]
    #[serial]
    fn iteration_resources_disable_db_refusal_restores_live_and_retry_commits_both() {
        let (_home, _guard, state, live) = setup();
        let active = prompt("disable-dao", true);
        state.db.save_prompt("claude", &active).unwrap();
        write_text_file(&live, &active.content).unwrap();
        state
            .db
            .reject_prompt_state_for_test("disable-dao", false, true);
        let mut disabled = active.clone();
        disabled.enabled = false;

        assert!(PromptService::upsert_prompt(
            &state,
            AppType::Claude,
            "disable-dao",
            disabled.clone(),
        )
        .is_err());
        let after_failure = state.db.get_prompts("claude").unwrap();
        assert!(after_failure["disable-dao"].enabled);
        assert_eq!(fs::read_to_string(&live).unwrap(), active.content);
        assert_eq!(
            fs::read(live.with_extension("md.fyagent.backup")).unwrap(),
            active.content.as_bytes()
        );

        state
            .db
            .reject_prompt_state_for_test("disable-dao", false, false);
        PromptService::upsert_prompt(&state, AppType::Claude, "disable-dao", disabled).unwrap();
        let after_retry = state.db.get_prompts("claude").unwrap();
        assert!(!after_retry["disable-dao"].enabled);
        assert_eq!(fs::read(&live).unwrap(), b"");
        assert!(
            crate::config::file_recovery(&live)
                .unwrap()
                .unwrap()
                .can_restore
        );
    }

    #[test]
    #[serial]
    fn iteration_resources_compensation_refuses_external_drift_and_noop_keeps_old_receipt() {
        let (_home, _guard, _state, live) = setup();
        write_text_file(&live, "Initial live\n").unwrap();
        let (operation_receipt, operation_postimage) =
            PromptService::write_prompt_file(&live, "Operation live\n").unwrap();
        write_text_file(&live, "External live edit\n").unwrap();
        let external_receipt = PromptService::prompt_file_recovery_id(&live).unwrap();

        assert!(PromptService::compensate_prompt_file_write(
            &live,
            operation_receipt,
            operation_postimage,
        )
        .is_err());
        assert_eq!(fs::read_to_string(&live).unwrap(), "External live edit\n");
        assert_eq!(
            PromptService::prompt_file_recovery_id(&live).unwrap(),
            external_receipt
        );

        let (noop_receipt, noop_postimage) =
            PromptService::write_prompt_file(&live, "External live edit\n").unwrap();
        assert_eq!(noop_receipt, external_receipt);
        assert!(noop_postimage.is_none());
        PromptService::compensate_prompt_file_write(&live, noop_receipt, noop_postimage).unwrap();
        assert_eq!(fs::read_to_string(&live).unwrap(), "External live edit\n");
        assert_eq!(
            PromptService::prompt_file_recovery_id(&live).unwrap(),
            external_receipt
        );
    }

    #[test]
    #[serial]
    fn iteration_resources_prompt_scope_rejects_other_managed_writer_before_receipt_capture() {
        let (_home, _guard, state, live) = setup();
        let original = prompt("writer-a", true);
        let target_b = prompt("writer-b", false);
        state.db.save_prompt("claude", &original).unwrap();
        state.db.save_prompt("claude", &target_b).unwrap();
        write_text_file(&live, &original.content).unwrap();

        let (written_tx, written_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let b_state = state.clone();
        let b = std::thread::spawn(move || {
            AFTER_PROMPT_WRITE_HOOK.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    written_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                }));
            });
            PromptService::enable_prompt(&b_state, AppType::Claude, "writer-b")
        });
        written_rx.recv().unwrap();
        // A different managed file writer does not share PromptService's
        // lifecycle mutex or thread-local operation. The scope identity guard
        // must still reject its fresh receipt instead of compensating it.
        let external_path = live.clone();
        std::thread::spawn(move || {
            write_text_file(&external_path, "Other managed writer content\n")
        })
        .join()
        .unwrap()
        .unwrap();
        let other_receipt = PromptService::prompt_file_recovery_id(&live).unwrap();
        resume_tx.send(()).unwrap();
        let error = b.join().unwrap().expect_err("B lost its receipt ownership");
        assert!(error.to_string().contains("归属已变化"), "{error}");
        let saved = state.db.get_prompts("claude").unwrap();
        assert!(saved["writer-a"].enabled);
        assert!(!saved["writer-b"].enabled);
        assert_eq!(saved["writer-a"].content, original.content);
        assert_eq!(
            fs::read_to_string(&live).unwrap(),
            "Other managed writer content\n"
        );
        assert_eq!(
            PromptService::prompt_file_recovery_id(&live).unwrap(),
            other_receipt
        );
    }

    #[test]
    #[serial]
    fn crud508_external_catalog_edit_between_live_write_and_commit_wins() {
        let (_home, _guard, state, live) = setup();
        let original = prompt("original", true);
        let mut target = prompt("target", false);
        state.db.save_prompt("claude", &original).unwrap();
        state.db.save_prompt("claude", &target).unwrap();
        write_text_file(&live, &original.content).unwrap();
        target.content = "independent edit".into();
        let edit = target.clone();
        let db = state.db.clone();
        AFTER_PROMPT_RECEIPT_VALIDATION_HOOK.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || db.save_prompt("claude", &edit).unwrap()));
        });
        assert!(matches!(
            PromptService::enable_prompt(&state, AppType::Claude, &target.id),
            Err(AppError::Conflict(_))
        ));
        let rows = state.db.get_prompts("claude").unwrap();
        assert_eq!(rows[&target.id].content, target.content);
        assert!(!rows[&target.id].enabled);
        assert!(rows[&original.id].enabled);
        assert_eq!(fs::read_to_string(live).unwrap(), original.content);
    }

    #[test]
    #[serial]
    fn prompt_enable_during_database_restore_keeps_library_and_live_unchanged() {
        let (_home, _guard, state, live) = setup();
        let original = prompt("restore-a", true);
        let target = prompt("restore-b", false);
        state.db.save_prompt("claude", &original).unwrap();
        state.db.save_prompt("claude", &target).unwrap();
        write_text_file(&live, &original.content).unwrap();
        let _restore = super::super::database_restore::restore_mutex()
            .try_lock()
            .unwrap();

        let error = PromptService::enable_prompt(&state, AppType::Claude, "restore-b")
            .expect_err("active restore must still refuse prompt writes");
        assert_eq!(error.to_string(), "数据库正在恢复，请稍后重试。");
        let saved = state.db.get_prompts("claude").unwrap();
        assert!(saved["restore-a"].enabled);
        assert!(!saved["restore-b"].enabled);
        assert_eq!(fs::read_to_string(&live).unwrap(), original.content);
    }

    #[test]
    #[serial]
    fn iteration_resources_prompt_enable_lifecycle_lock_serializes_two_successful_switches() {
        let (_home, _guard, state, live) = setup();
        let original = prompt("race-a", true);
        let target_b = prompt("race-b", false);
        let target_c = prompt("race-c", false);
        state.db.save_prompt("claude", &original).unwrap();
        state.db.save_prompt("claude", &target_b).unwrap();
        state.db.save_prompt("claude", &target_c).unwrap();
        write_text_file(&live, &original.content).unwrap();

        let (validated_tx, validated_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let b_state = state.clone();
        let b = std::thread::spawn(move || {
            AFTER_PROMPT_RECEIPT_VALIDATION_HOOK.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    validated_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                }));
            });
            PromptService::enable_prompt(&b_state, AppType::Claude, "race-b")
        });

        validated_rx.recv().unwrap();
        let (attempting_tx, attempting_rx) = std::sync::mpsc::channel();
        let (c_result_tx, c_result_rx) = std::sync::mpsc::channel();
        let c_state = state.clone();
        let c = std::thread::spawn(move || {
            BEFORE_PROMPT_LOCK_HOOK.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    assert!(matches!(
                        PROMPT_MUTATION_LOCK.try_lock(),
                        Err(std::sync::TryLockError::WouldBlock)
                    ));
                    attempting_tx.send(()).unwrap();
                }));
            });
            let result = PromptService::enable_prompt(&c_state, AppType::Claude, "race-c");
            c_result_tx.send(result).unwrap();
        });
        attempting_rx.recv().unwrap();
        assert!(matches!(
            c_result_rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        resume_tx.send(()).unwrap();

        b.join().unwrap().unwrap();
        c.join().unwrap();
        c_result_rx.recv().unwrap().unwrap();
        let saved = state.db.get_prompts("claude").unwrap();
        assert!(!saved["race-a"].enabled);
        assert!(!saved["race-b"].enabled);
        assert!(saved["race-c"].enabled);
        assert_eq!(saved.values().filter(|prompt| prompt.enabled).count(), 1);
        assert_eq!(fs::read_to_string(&live).unwrap(), target_c.content);
    }

    #[test]
    #[serial]
    fn issue_141_same_timestamp_import_preserves_enabled_entry_and_live() {
        let (_home, _guard, state, live) = setup();
        seed_live_with_recovery(&live);
        let content = fs::read_to_string(&live).unwrap();
        let timestamp = 1_000;
        let first = PromptService::import_from_file_at(&state, AppType::Claude, timestamp).unwrap();
        PromptService::enable_prompt(&state, AppType::Claude, &first).unwrap();
        let before = snapshot(live.parent().unwrap());

        let second =
            PromptService::import_from_file_at(&state, AppType::Claude, timestamp).unwrap();

        assert_eq!(snapshot(live.parent().unwrap()), before);
        assert_ne!(first, second, "each explicit import needs its own identity");
        let saved = state.db.get_prompts("claude").unwrap();
        assert_eq!(saved.len(), 2);
        assert!(saved[&first].enabled);
        assert!(!saved[&second].enabled);
        for id in [&first, &second] {
            assert_eq!(saved[id].content, content);
            assert_eq!(saved[id].created_at, Some(timestamp));
        }
    }

    #[test]
    #[serial]
    fn issue_141_disabled_operations_keep_missing_live_and_existing_recovery() {
        let (_home, _guard, state, live) = setup();
        seed_live_with_recovery(&live);
        fs::remove_file(&live).unwrap();
        let before = snapshot(live.parent().unwrap());
        let mut draft = prompt("draft", false);

        PromptService::upsert_prompt(&state, AppType::Claude, "draft", draft.clone()).unwrap();
        draft.content = "Edited draft\n".to_string();
        PromptService::upsert_prompt(&state, AppType::Claude, "draft", draft).unwrap();
        assert!(PromptService::import_from_file(&state, AppType::Claude).is_err());
        PromptService::delete_prompt(&state, AppType::Claude, "draft").unwrap();

        assert!(!live.exists());
        assert!(state.db.get_prompts("claude").unwrap().is_empty());
        assert_eq!(snapshot(live.parent().unwrap()), before);
    }

    #[test]
    #[serial]
    fn issue_141_enabled_update_disable_and_delete_keep_existing_semantics() {
        let (_home, _guard, state, live) = setup();
        let mut active = prompt("active", true);
        PromptService::upsert_prompt(&state, AppType::Claude, "ignored", active.clone()).unwrap();
        assert_eq!(fs::read_to_string(&live).unwrap(), active.content);
        assert!(!live.with_extension("md.fyagent.backup").exists());
        active.content = "Updated active text\n".to_string();
        PromptService::upsert_prompt(&state, AppType::Claude, "ignored", active.clone()).unwrap();
        assert_eq!(fs::read_to_string(&live).unwrap(), active.content);
        assert!(PromptService::delete_prompt(&state, AppType::Claude, &active.id).is_err());

        // The persisted key is active.id, not the unused auxiliary id argument.
        active.enabled = false;
        PromptService::upsert_prompt(&state, AppType::Claude, "ignored", active.clone()).unwrap();
        assert_eq!(fs::read(&live).unwrap(), b"");
        assert_eq!(
            fs::read_to_string(live.with_extension("md.fyagent.backup")).unwrap(),
            active.content
        );
        let before_delete = snapshot(live.parent().unwrap());
        PromptService::delete_prompt(&state, AppType::Claude, &active.id).unwrap();
        assert!(state.db.get_prompts("claude").unwrap().is_empty());
        assert_eq!(snapshot(live.parent().unwrap()), before_delete);
    }

    #[test]
    #[serial]
    fn issue_141_disabling_with_another_enabled_prompt_preserves_live() {
        let (_home, _guard, state, live) = setup();
        seed_live_with_recovery(&live);
        let mut active = prompt("active", true);
        state.db.save_prompt("claude", &active).unwrap();
        state
            .db
            .save_prompt("claude", &prompt("other", true))
            .unwrap();
        let before = snapshot(live.parent().unwrap());

        active.enabled = false;
        PromptService::upsert_prompt(&state, AppType::Claude, "active", active).unwrap();

        let saved = state.db.get_prompts("claude").unwrap();
        assert!(!saved["active"].enabled);
        assert!(saved["other"].enabled);
        assert_eq!(snapshot(live.parent().unwrap()), before);
    }
}
