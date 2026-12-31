use super::*;

impl SkillService {
    // ========== 文件同步方法 ==========

    /// 创建符号链接（Windows/macOS）
    ///
    /// - macOS: 使用 std::os::unix::fs::symlink
    /// - Windows: 使用 std::os::windows::fs::symlink_dir
    #[cfg(target_os = "macos")]
    pub(super) fn create_symlink(src: &Path, dest: &Path) -> Result<()> {
        std::os::unix::fs::symlink(src, dest)
            .with_context(|| format!("创建符号链接失败: {} -> {}", src.display(), dest.display()))
    }

    #[cfg(windows)]
    pub(super) fn create_symlink(src: &Path, dest: &Path) -> Result<()> {
        std::os::windows::fs::symlink_dir(src, dest)
            .with_context(|| format!("创建符号链接失败: {} -> {}", src.display(), dest.display()))
    }

    /// Linked Skill directories are readable, but never mutation targets.
    /// Inspect lexical ancestors before resolving: canonicalize would hide a
    /// parent junction. Reuse the vendor metadata policy for Windows reparse
    /// points, including junctions that FileType::is_symlink does not identify.
    pub(super) fn require_writable_skill_path(path: &Path) -> Result<()> {
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(anyhow!("无效的 Skill 写入路径"));
        }
        for ancestor in path.ancestors() {
            match fs::symlink_metadata(ancestor) {
                Ok(metadata) => {
                    if skill_metadata_is_link(&metadata) {
                        return Err(anyhow!(format_skill_error(
                            "SKILL_LINK_READ_ONLY",
                            &[],
                            Some("useOrdinaryDirectory")
                        )));
                    }
                }
                // A non-directory ancestor is an ordinary I/O failure, not a link.
                // Continue inspecting parents and let the mutation report it in order.
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    pub(super) fn require_writable_skill_target(
        directory: &str,
        target: &SkillTargetId,
    ) -> Result<()> {
        let directory = Self::require_valid_directory(directory)?;
        Self::require_writable_skill_path(&Self::get_target_skills_dir(target)?.join(directory))
    }

    pub(super) fn require_writable_skill_resources(directory: &str) -> Result<()> {
        let directory = Self::require_valid_directory(directory)?;
        Self::require_writable_skill_path(&Self::get_ssot_dir()?.join(&directory))?;
        for target in SkillTargetId::all() {
            let path = Self::get_target_skills_dir(&target)?.join(&directory);
            // An absent projection has nothing to remove. Unrelated linked
            // roots must not block mutations of ordinary managed resources.
            match fs::symlink_metadata(&path) {
                Ok(_) => Self::require_writable_skill_path(&path)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
                    Self::require_writable_skill_path(&path)?;
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// Refuse recursive deletion if any descendant is a link, using the
    /// existing bounded no-follow tree reader rather than a second walker.
    pub(super) fn remove_skill_tree(path: &Path) -> Result<()> {
        Self::require_writable_skill_path(path)?;
        if fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
            return Ok(());
        }
        Self::scan_vendor_tree(path)?;
        Self::require_writable_skill_path(path)?;
        fs::remove_dir_all(path)?;
        Ok(())
    }

    pub(crate) fn observed_read_only(path: &Path) -> bool {
        path.ancestors().any(|ancestor| {
            fs::symlink_metadata(ancestor).is_ok_and(|metadata| skill_metadata_is_link(&metadata))
        })
    }

    pub(crate) fn observed_read_only_targets(directory: &str) -> Vec<String> {
        let Ok(directory) = Self::require_valid_directory(directory) else {
            return Vec::new();
        };
        SkillTargetId::all()
            .filter_map(|target| {
                let path = Self::get_target_skills_dir(&target).ok()?.join(&directory);
                (fs::symlink_metadata(&path).is_ok() && Self::observed_read_only(&path))
                    .then(|| target.as_str().to_string())
            })
            .collect()
    }

    /// 检查路径是否为符号链接
    pub(super) fn is_symlink(path: &Path) -> bool {
        path.symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }

    pub(super) fn require_available_skill_projection(
        directory: &str,
        app: &SkillTargetId,
        previously_enabled: bool,
    ) -> Result<()> {
        let directory = Self::require_valid_directory(directory)?;
        let ssot_dir = Self::get_ssot_dir()?;
        let app_dir = Self::get_distinct_app_skills_dir(&ssot_dir, app)?;
        let dest = app_dir.join(&directory);
        Self::check_skill_projection(
            &ssot_dir.join(&directory),
            &dest,
            previously_enabled,
            !app.requires_copy(),
        )
        .map(|_| ())
    }

    pub(super) fn skill_projection_conflict(dest: &Path) -> anyhow::Error {
        anyhow!(
            "目标位置已有同名文件或目录，无法确认归属，已保留原路径：{}",
            dest.display()
        )
    }

    /// The caller must first reject linked ancestors of the target path.
    pub(super) fn is_current_skill_projection_link(
        path: &Path,
        source: &Path,
        metadata: &fs::Metadata,
    ) -> bool {
        path != source
            && metadata.file_type().is_symlink()
            && Self::require_writable_skill_path(source).is_ok()
            && path
                .canonicalize()
                .ok()
                .zip(source.canonicalize().ok())
                .is_some_and(|(actual, expected)| actual == expected)
    }

    /// Return true when the target is already a link to this exact Skill.
    fn check_skill_projection(
        source: &Path,
        dest: &Path,
        previously_enabled: bool,
        allow_current_link: bool,
    ) -> Result<bool> {
        if let Some(parent) = dest.parent() {
            Self::require_writable_skill_path(parent)?;
        }
        match fs::symlink_metadata(dest) {
            Ok(metadata) => {
                if allow_current_link
                    && Self::is_current_skill_projection_link(dest, source, &metadata)
                {
                    return Ok(true);
                }
                Self::require_writable_skill_path(dest)?;
                if !previously_enabled {
                    return Err(Self::skill_projection_conflict(dest));
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(err) => return Err(err.into()),
        }
        Ok(false)
    }

    /// 获取当前同步方式配置
    fn get_sync_method() -> SyncMethod {
        crate::settings::get_skill_sync_method()
    }

    /// 同步 Skill 到应用目录（使用 symlink 或 copy）
    ///
    /// 根据配置和平台选择最佳同步方式：
    /// - Auto: 优先尝试 symlink，失败时回退到 copy
    /// - Symlink: 仅使用 symlink
    /// - Copy: 仅使用文件复制
    pub fn sync_to_app_dir(directory: &str, app: &SkillTargetId) -> Result<()> {
        Self::sync_skill_projection_inner(directory, app, false, false)
    }

    pub(super) fn sync_skill_projection(
        directory: &str,
        app: &SkillTargetId,
        previously_enabled: bool,
    ) -> Result<()> {
        Self::sync_skill_projection_inner(directory, app, previously_enabled, !app.requires_copy())
    }

    fn sync_skill_projection_inner(
        directory: &str,
        app: &SkillTargetId,
        previously_enabled: bool,
        allow_current_link: bool,
    ) -> Result<()> {
        // directory 可能来自被污染的 DB 行（如同步导入的远端快照），join 前必须校验。
        let directory = Self::require_valid_directory(directory)?;

        let ssot_dir = Self::get_ssot_dir()?;
        let source = ssot_dir.join(&directory);

        Self::validate_sync_source_dir(&source, &directory)?;

        let app_dir = Self::get_distinct_app_skills_dir(&ssot_dir, app)?;
        let dest = app_dir.join(&directory);
        if Self::check_skill_projection(&source, &dest, previously_enabled, allow_current_link)? {
            return Ok(());
        }

        // Qoder Work / TRAE Work are fixed-home, copy-only targets. Their vendor
        // directories are a security boundary, so they must not inherit the
        // legacy path-based copy/symlink behavior used by the original targets.
        if app.requires_copy() {
            return Self::replace_vendor_dest_with_copy(
                &source,
                &dest,
                &directory,
                previously_enabled,
            );
        }

        fs::create_dir_all(&app_dir)?;

        let sync_method = Self::get_sync_method();

        match sync_method {
            SyncMethod::Auto => {
                if dest.exists() && !Self::is_symlink(&dest) {
                    Self::replace_dest_with_copy(&source, &dest, &directory, previously_enabled)?;
                    log::debug!("Skill {directory} 已通过复制同步到 {app:?}");
                    return Ok(());
                }

                // 优先尝试 symlink
                match Self::create_symlink(&source, &dest) {
                    Ok(()) => {
                        log::debug!("Skill {directory} 已通过 symlink 同步到 {app:?}");
                        return Ok(());
                    }
                    Err(err) => {
                        log::warn!(
                            "Symlink 创建失败，将回退到文件复制: {} -> {}. 错误: {err:#}",
                            source.display(),
                            dest.display()
                        );
                    }
                }
                // Fallback 到 copy
                Self::replace_dest_with_copy(&source, &dest, &directory, previously_enabled)?;
                log::debug!("Skill {directory} 已通过复制同步到 {app:?}");
            }
            SyncMethod::Symlink => {
                if previously_enabled && dest.exists() {
                    Self::remove_path(&dest)?;
                }
                Self::create_symlink(&source, &dest)?;
                log::debug!("Skill {directory} 已通过 symlink 同步到 {app:?}");
            }
            SyncMethod::Copy => {
                Self::replace_dest_with_copy(&source, &dest, &directory, previously_enabled)?;
                log::debug!("Skill {directory} 已通过复制同步到 {app:?}");
            }
        }

        Ok(())
    }

    /// 复制 Skill 到应用目录（保留用于向后兼容）
    #[deprecated(note = "请使用 sync_to_app_dir() 代替")]
    pub fn copy_to_app(directory: &str, app: &AppType) -> Result<()> {
        let target = SkillTargetId::try_from(app)?;
        Self::sync_to_app_dir(directory, &target)
    }

    /// 删除路径（支持 symlink 和真实目录）
    pub(super) fn remove_path(path: &Path) -> Result<()> {
        Self::require_writable_skill_path(path)?;
        if path.is_dir() {
            // 真实目录：递归删除
            Self::remove_skill_tree(path)?;
        } else if path.exists() {
            // 普通文件
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub(super) fn validate_sync_source_dir(source: &Path, directory: &str) -> Result<()> {
        if !source.is_dir() {
            return Err(anyhow!("Skill 不存在于 SSOT: {directory}"));
        }

        let manifest = source.join("SKILL.md");
        if !manifest.is_file() {
            return Err(anyhow!(
                "Skill 源目录缺少 SKILL.md，拒绝同步以避免覆盖目标目录: {}",
                source.display()
            ));
        }

        Ok(())
    }

    pub(super) fn replace_dest_with_copy(
        source: &Path,
        dest: &Path,
        directory: &str,
        previously_enabled: bool,
    ) -> Result<()> {
        Self::validate_sync_source_dir(source, directory)?;
        Self::require_writable_skill_path(dest)?;

        let parent = dest
            .parent()
            .ok_or_else(|| anyhow!("Invalid skill destination: {}", dest.display()))?;
        fs::create_dir_all(parent)?;

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp_name = Self::sanitize_backup_segment(directory);
        let tmp = parent.join(format!(".{tmp_name}.tmp-{}-{nonce}", std::process::id()));

        if tmp.exists() || Self::is_symlink(&tmp) {
            Self::remove_path(&tmp)?;
        }

        let copy_result = Self::copy_dir_recursive(source, &tmp);
        if let Err(err) = copy_result {
            let _ = Self::remove_path(&tmp);
            return Err(err);
        }

        let result = (|| {
            Self::check_skill_projection(source, dest, previously_enabled, false)?;
            if previously_enabled && dest.exists() {
                Self::remove_path(dest)?;
            }
            Self::publish_skill_projection(&tmp, dest)
        })();
        if result.is_err() {
            let _ = Self::remove_path(&tmp);
        }
        result
    }

    pub(super) fn publish_skill_projection(staged: &Path, dest: &Path) -> Result<()> {
        pack_import::rename_new_directory(staged, dest).map_err(|err| match err.kind() {
            io::ErrorKind::AlreadyExists | io::ErrorKind::DirectoryNotEmpty => {
                Self::skill_projection_conflict(dest)
            }
            _ => anyhow!(err).context(format!("替换 Skill 目录失败：{}", dest.display())),
        })
    }

    /// 判断路径是否为指向 SSOT 目录内的符号链接。
    pub(super) fn is_symlink_to_ssot(path: &Path, ssot_dir: &Path) -> bool {
        if !Self::is_symlink(path) {
            return false;
        }

        let Ok(target) = fs::read_link(path) else {
            return false;
        };

        if target.is_absolute() && target.starts_with(ssot_dir) {
            return true;
        }

        let resolved = path
            .parent()
            .map(|parent| parent.join(&target))
            .unwrap_or(target.clone());

        let canonical_ssot = ssot_dir
            .canonicalize()
            .unwrap_or_else(|_| ssot_dir.to_path_buf());
        let canonical_target = resolved.canonicalize().unwrap_or(resolved);

        canonical_target.starts_with(&canonical_ssot)
    }

    /// 从应用目录删除 Skill（支持 symlink 和真实目录）
    pub fn remove_from_target(directory: &str, app: &SkillTargetId) -> Result<()> {
        // directory 可能来自被污染的 DB 行（如同步导入的远端快照），
        // 这里执行的是删除操作，join 前必须校验，防止任意目录删除。
        let directory = Self::require_valid_directory(directory)?;

        let ssot_dir = Self::get_ssot_dir()?;
        let app_dir = Self::get_distinct_app_skills_dir(&ssot_dir, app)?;
        let skill_path = app_dir.join(&directory);
        match fs::symlink_metadata(&skill_path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        Self::require_writable_skill_path(&skill_path)?;

        let source = ssot_dir.join(&directory);
        let matches_source = || -> Result<bool> {
            Self::require_writable_skill_path(&source)?;
            Self::validate_sync_source_dir(&source, &directory)?;
            let source_tree = Self::scan_vendor_tree(&source)?;
            Ok(source_tree.has_same_content(&Self::scan_vendor_tree(&skill_path)?))
        };
        match matches_source() {
            Ok(true) => {}
            Ok(false) => {
                log::warn!(
                    "Skill {directory} 在 {app:?} 的内容与 SSOT 不同，保留可能的外部目录或手改副本"
                );
                return Ok(());
            }
            Err(err) => {
                log::warn!("无法核验 Skill {directory} 在 {app:?} 的归属，保留目标: {err}");
                return Err(err);
            }
        }

        if app.requires_copy() {
            Self::remove_vendor_dest(&crate::config::get_home_dir(), &skill_path)?;
            log::debug!("Skill {directory} 已从 {app:?} 安全删除");
            return Ok(());
        }

        if skill_path.exists() || Self::is_symlink(&skill_path) {
            Self::remove_path(&skill_path)?;
            log::debug!("Skill {directory} 已从 {app:?} 删除");
        }

        Ok(())
    }

    pub fn remove_from_app(directory: &str, app: &AppType) -> Result<()> {
        let target = SkillTargetId::try_from(app)?;
        Self::remove_from_target(directory, &target)
    }

    /// 同步所有已启用的 Skills 到指定应用
    pub fn sync_to_target(db: &Arc<Database>, app: &SkillTargetId) -> Result<()> {
        assignment::sync_to_target(db, app)
    }

    pub fn sync_to_app(db: &Arc<Database>, app: &AppType) -> Result<()> {
        assignment::sync_to_app(db, app)
    }
}
