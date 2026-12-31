use super::*;

impl SkillService {
    // ========== 路径管理 ==========

    /// 获取 SSOT 目录（根据设置返回 ~/.fyagent/skills/ 或 ~/.agents/skills/）
    pub fn get_ssot_dir() -> Result<PathBuf> {
        let location = crate::settings::get_skill_storage_location();
        let dir = match location {
            SkillStorageLocation::FyAgent => get_app_config_dir().join("skills"),
            SkillStorageLocation::Unified => {
                crate::config::get_home_dir().join(".agents").join("skills")
            }
        };
        Ok(dir)
    }

    /// 获取 Skill 卸载备份目录（~/.fyagent/skill-backups/）
    pub(super) fn get_backup_dir() -> Result<PathBuf> {
        let dir = get_app_config_dir().join("skill-backups");
        Self::require_writable_skill_path(&dir)?;
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// 获取应用的 skills 目录
    pub fn get_app_skills_dir(app: &AppType) -> Result<PathBuf> {
        // 目录覆盖：优先使用用户在 settings.json 中配置的 override 目录
        match app {
            AppType::Claude => {
                if let Some(custom) = crate::settings::get_claude_override_dir() {
                    return Ok(custom.join("skills"));
                }
            }
            AppType::ClaudeDesktop => {}
            AppType::Codex => {
                if let Some(custom) = crate::settings::get_codex_override_dir() {
                    return Ok(custom.join("skills"));
                }
            }
            AppType::Gemini => {
                if let Some(custom) = crate::settings::get_gemini_override_dir() {
                    return Ok(custom.join("skills"));
                }
            }
            AppType::GrokBuild => {
                if let Some(custom) = crate::settings::get_grok_override_dir() {
                    return Ok(custom.join("skills"));
                }
            }
            AppType::OpenCode => {
                if let Some(custom) = crate::settings::get_opencode_override_dir() {
                    return Ok(custom.join("skills"));
                }
            }
            AppType::OpenClaw => {
                if let Some(custom) = crate::settings::get_openclaw_override_dir() {
                    return Ok(custom.join("skills"));
                }
            }
            AppType::Hermes => {
                if let Some(custom) = crate::settings::get_hermes_override_dir() {
                    return Ok(custom.join("skills"));
                }
            }
        }

        // 默认路径：回退到用户主目录下的标准位置。
        // 必须走 get_home_dir()（可被 FYAGENT_TEST_HOME 覆盖）：Windows 上 dirs::home_dir()
        // 走 Known Folder API，测试无法隔离真实用户目录。
        let home = crate::config::get_home_dir();

        Ok(match app {
            AppType::Claude => home.join(".claude").join("skills"),
            AppType::ClaudeDesktop => home.join(".claude-desktop").join("skills"),
            AppType::Codex => home.join(".codex").join("skills"),
            AppType::Gemini => home.join(".gemini").join("skills"),
            AppType::GrokBuild => home.join(".grok").join("skills"),
            AppType::OpenCode => home.join(".config").join("opencode").join("skills"),
            AppType::OpenClaw => home.join(".openclaw").join("skills"),
            AppType::Hermes => crate::hermes_config::get_hermes_dir().join("skills"),
        })
    }

    /// Resolve a Skills-domain target. QoderWork and TRAE Work deliberately use
    /// fixed trusted-home destinations and never participate in AppType overrides.
    pub fn get_target_skills_dir(target: &SkillTargetId) -> Result<PathBuf> {
        let home = crate::config::get_home_dir();
        match target {
            // QoderWork CN product home is ~/.qoderworkcn (not international ~/.qoderwork).
            SkillTargetId::QoderWork => Ok(home.join(".qoderworkcn").join("skills")),
            SkillTargetId::TraeWork => Ok(home.join(".trae-cn").join("skills")),
            SkillTargetId::WorkBuddy => Ok(home.join(".workbuddy").join("skills")),
            _ => Self::get_app_skills_dir(&AppType::try_from(target)?),
        }
    }

    pub(super) fn paths_alias(left: &Path, right: &Path) -> bool {
        if left == right {
            return true;
        }

        matches!(
            (left.canonicalize(), right.canonicalize()),
            (Ok(left), Ok(right)) if left == right
        )
    }

    fn ensure_distinct_skill_roots(
        ssot_dir: &Path,
        app_dir: &Path,
        app: &SkillTargetId,
    ) -> Result<()> {
        if Self::paths_alias(ssot_dir, app_dir) {
            return Err(anyhow!(
                "Skill 存储目录不能与 {app:?} 的 Skills 目录相同: {}",
                ssot_dir.display()
            ));
        }
        Ok(())
    }

    pub(super) fn get_distinct_app_skills_dir(
        ssot_dir: &Path,
        app: &SkillTargetId,
    ) -> Result<PathBuf> {
        let app_dir = Self::get_target_skills_dir(app)?;
        Self::ensure_distinct_skill_roots(ssot_dir, &app_dir, app)?;
        Ok(app_dir)
    }

    fn validate_skill_storage_destination(ssot_dir: &Path) -> Result<()> {
        for app in SkillTargetId::all() {
            let app_dir = Self::get_target_skills_dir(&app)?;
            Self::ensure_distinct_skill_roots(ssot_dir, &app_dir, &app)?;
        }
        Ok(())
    }

    /// 迁移 Skill 存储位置（在两个 SSOT 目录间移动文件）
    ///
    /// 安全策略：先移文件，后改设置。中途崩溃时设置仍指向旧目录。
    pub fn migrate_storage(
        db: &Arc<Database>,
        target: SkillStorageLocation,
    ) -> Result<MigrationResult> {
        let _state_guard = skill_state_write_guard();

        let current = crate::settings::get_skill_storage_location();
        if current == target {
            return Ok(MigrationResult {
                migrated_count: 0,
                skipped_count: 0,
                errors: vec![],
            });
        }

        // 1. 解析旧目录和新目录（不改设置）
        let old_dir = Self::get_ssot_dir()?;
        let new_dir = match target {
            SkillStorageLocation::FyAgent => get_app_config_dir().join("skills"),
            SkillStorageLocation::Unified => {
                crate::config::get_home_dir().join(".agents").join("skills")
            }
        };
        Self::require_writable_skill_path(&old_dir)?;
        Self::require_writable_skill_path(&new_dir)?;
        let skills = db.get_all_installed_skills()?;
        // Link refusal must precede every rename and the destination/settings
        // creation. Existing owned leaf links are read-only too: moving SSOT
        // would leave their old targets missing, and refresh may not unlink them.
        for skill in skills.values() {
            let Ok(directory) = Self::require_valid_directory(&skill.directory) else {
                continue;
            };
            let src = old_dir.join(&directory);
            let dst = new_dir.join(&directory);
            if fs::symlink_metadata(&src).is_ok() && !dst.exists() {
                Self::require_writable_skill_path(&src)?;
                Self::require_writable_skill_path(&dst)?;
                // Reuse the bounded reader to detect internal linked directories
                // before any earlier row moves. Other I/O/scanner failures keep
                // the ordinary per-row result handling below.
                if let Err(error) = Self::scan_vendor_tree(&src) {
                    let linked = serde_json::from_str::<serde_json::Value>(&error.to_string())
                        .ok()
                        .is_some_and(|value| {
                            value.get("code").and_then(|code| code.as_str())
                                == Some("SKILL_LINK_READ_ONLY")
                        });
                    if linked {
                        return Err(error);
                    }
                }
            }
            for app in SkillTargetId::all() {
                let projection = Self::get_target_skills_dir(&app)?.join(&directory);
                if skill.apps.is_enabled_for_target(&app)
                    || fs::symlink_metadata(&projection).is_ok()
                {
                    Self::require_writable_skill_path(&projection)?;
                }
            }
        }
        fs::create_dir_all(&new_dir)?;
        Self::validate_skill_storage_destination(&new_dir)?;

        // 2. 逐个移动 skill 目录
        let mut result = MigrationResult {
            migrated_count: 0,
            skipped_count: 0,
            errors: vec![],
        };

        for skill in skills.values() {
            // 下面是 rename 与 remove_dir_all，脏 directory 可把任意目录搬走或删掉。
            // 软失败：本函数已有 errors 收集通道，记一条继续处理其余 skill，
            // 不要整体中断——用户只是在切换存储位置。
            let directory = match Self::require_valid_directory(&skill.directory) {
                Ok(directory) => directory,
                Err(err) => {
                    result
                        .errors
                        .push(format!("{}: {err}", skill.directory.escape_debug()));
                    continue;
                }
            };
            let src = old_dir.join(&directory);
            let dst = new_dir.join(&directory);

            if !src.exists() {
                result.skipped_count += 1;
                continue;
            }
            if dst.exists() {
                result.skipped_count += 1;
                continue;
            }

            if let Err(error) = Self::require_writable_skill_path(&src)
                .and_then(|_| Self::require_writable_skill_path(&dst))
                .and_then(|_| Self::scan_vendor_tree(&src).map(|_| ()))
            {
                result.errors.push(format!("{}: {error}", skill.directory));
                continue;
            }

            // 优先 rename（同文件系统原子操作），失败则 copy+delete
            match fs::rename(&src, &dst) {
                Ok(()) => result.migrated_count += 1,
                Err(_) => match Self::copy_dir_recursive(&src, &dst) {
                    Ok(()) => {
                        let _ = Self::remove_skill_tree(&src);
                        result.migrated_count += 1;
                    }
                    Err(e) => {
                        result.errors.push(format!("{}: {e}", skill.directory));
                    }
                },
            }
        }

        // 3. 文件移动完成后才持久化设置
        crate::settings::set_skill_storage_location(target)?;

        // 4. 刷新所有应用目录的 symlink（指向新 SSOT）
        for app in SkillTargetId::all() {
            let _ = assignment::sync_to_target_unlocked(db, &app);
        }

        log::info!(
            "Skill 存储迁移完成: {} 迁移, {} 跳过, {} 错误",
            result.migrated_count,
            result.skipped_count,
            result.errors.len()
        );

        Ok(result)
    }
}
