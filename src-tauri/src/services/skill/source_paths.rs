use super::*;

impl SkillService {
    /// 构建 Skill 文档 URL（指向仓库中的 SKILL.md 文件）
    ///
    /// 坐标不合法时返回 None：这个值会存进 `readme_url`，前端「查看文档」用
    /// `openExternal` 直接打开，恶意 branch 能把它指到 github.com 上的任意路径。
    pub(super) fn build_skill_doc_url(
        owner: &str,
        repo: &str,
        branch: &str,
        doc_path: &str,
    ) -> Option<String> {
        let branch = Self::repo_branch_or_head(branch);
        if Self::validate_repo_ref(owner, repo, branch).is_err() {
            log::warn!("跳过非法仓库坐标的文档链接: {owner}/{repo}@{branch}");
            return None;
        }
        Some(format!(
            "https://github.com/{owner}/{repo}/blob/{branch}/{doc_path}"
        ))
    }

    /// 从旧 readme_url 中提取仓库内文档路径，兼容 `blob`/`tree` 两种格式
    pub(super) fn extract_doc_path_from_url(url: &str) -> Option<String> {
        let marker = if url.contains("/blob/") {
            "/blob/"
        } else if url.contains("/tree/") {
            "/tree/"
        } else {
            return None;
        };

        let (_, tail) = url.split_once(marker)?;
        let (_, path) = tail.split_once('/')?;
        if path.is_empty() {
            return None;
        }
        Some(path.to_string())
    }

    /// 校验并规范化技能源路径（允许多级目录），拒绝路径穿越和绝对路径
    pub(super) fn sanitize_skill_source_path(raw: &str) -> Option<PathBuf> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        let mut normalized = PathBuf::new();
        let mut has_component = false;

        for component in Path::new(trimmed).components() {
            match component {
                Component::Normal(name) => {
                    let segment = name.to_string_lossy().trim().to_string();
                    if segment.is_empty() || segment == "." || segment == ".." {
                        return None;
                    }
                    normalized.push(segment);
                    has_component = true;
                }
                Component::CurDir
                | Component::ParentDir
                | Component::RootDir
                | Component::Prefix(_) => {
                    return None;
                }
            }
        }

        has_component.then_some(normalized)
    }

    fn is_windows_reserved_device_name(name: &str) -> bool {
        let stem = name.split('.').next().unwrap_or(name).trim_end();
        matches!(
            stem.to_ascii_uppercase().as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
    }

    /// 校验并规范化安装目录名（最终落盘目录名，仅单段）
    pub(super) fn sanitize_install_name(raw: &str) -> Option<String> {
        if raw.is_empty()
            || raw.ends_with('.')
            || raw.chars().last().is_some_and(char::is_whitespace)
            || raw.contains(['/', '\\', ':'])
            || raw.chars().any(preview::is_hidden_control)
        {
            return None;
        }

        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        // 显式拒绝分隔符与 NTFS ADS/盘符冒号，不能依赖 components() 的平台语义：
        // `\` 在 macOS 上不是分隔符，会被当成合法单段名放行，
        // 但同一个值同步/还原到 Windows 上就变成了嵌套路径。
        let path = Path::new(trimmed);
        let mut components = path.components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(name)), None) => {
                let normalized = name.to_string_lossy().trim().to_string();
                if normalized.is_empty()
                    || normalized == "."
                    || normalized == ".."
                    || normalized.starts_with('.')
                    || normalized.ends_with('.')
                    || normalized.contains(['/', '\\', ':'])
                    || normalized.chars().any(preview::is_hidden_control)
                    || Self::is_windows_reserved_device_name(&normalized)
                {
                    None
                } else {
                    Some(normalized)
                }
            }
            _ => None,
        }
    }

    /// 校验来自 DB 行 / 备份 meta.json 等外部来源的 directory 字段。
    ///
    /// 存储值按构造本应是单段安装名（见 sanitize_install_name），但有两个入口
    /// 会绕过安装期校验：同步导入的远端快照直接灌库（raw SQL），以及手工放置 /
    /// 不可信备份里的 meta.json。任何把它 join 进文件系统路径的使用点（尤其是
    /// remove_dir_all 这类删除操作）必须先过这道校验，拒绝路径穿越。
    ///
    /// 只校验、不归一化：`sanitize_install_name` 会 `trim()`，若拿它的返回值替换
    /// 原值，磁盘上真实带空格的目录名就再也 join 不中。所以这里要求归一化结果与
    /// 原值逐字相同，否则一律视为非法。
    pub(super) fn require_valid_directory(directory: &str) -> Result<String> {
        match Self::sanitize_install_name(directory) {
            Some(normalized) if normalized == directory => Ok(normalized),
            _ => Err(anyhow!(
                "Invalid skill directory (possible path traversal): {directory:?}"
            )),
        }
    }

    /// 在目录树中查找名称匹配且包含 SKILL.md 的子目录
    ///
    /// 用于 skills.sh 安装回退：API 只返回 skillId（如 "find-skills"），
    /// 但实际文件可能在仓库子目录中（如 "skills/find-skills" 或 "skills/.curated/find-skills"）。
    fn find_skill_dir_by_name(
        root: &Path,
        target_name: &str,
        allow_dot_dirs: bool,
    ) -> Option<PathBuf> {
        fn walk(
            dir: &Path,
            target: &str,
            depth: usize,
            allow_dot_dirs: bool,
            saw_dot_dir: bool,
        ) -> Option<PathBuf> {
            if depth >= SkillService::MAX_SKILL_DIRECTORY_COMPONENTS {
                return None;
            }
            let entries = fs::read_dir(dir).ok()?;
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                let is_dot = name_str.starts_with('.');
                if is_dot
                    && (!allow_dot_dirs || !preview_repository::is_allowed_skill_dot_dir(&name_str))
                {
                    continue;
                }
                let branch_saw_dot = saw_dot_dir || is_dot;
                if !is_dot
                    && (!allow_dot_dirs || branch_saw_dot)
                    && name_str.eq_ignore_ascii_case(target)
                    && path.join("SKILL.md").exists()
                {
                    return Some(path);
                }
                if let Some(found) = walk(&path, target, depth + 1, allow_dot_dirs, branch_saw_dot)
                {
                    return Some(found);
                }
            }
            None
        }
        walk(root, target_name, 0, allow_dot_dirs, false)
    }

    fn has_dot_segment_relative(root: &Path, candidate: &Path) -> bool {
        candidate.strip_prefix(root).ok().is_some_and(|rel| {
            rel.components()
                .any(|component| component.as_os_str().to_string_lossy().starts_with('.'))
        })
    }

    /// 在仓库扫描结果中定位已安装的技能：已保存的源路径优先，其次目录名，
    /// metadata name 仅作唯一兜底。
    pub(super) fn find_remote_skill_for_install<'a>(
        remote_skills: &'a [DiscoverableSkill],
        install_name: &str,
        stored_readme_url: Option<&str>,
    ) -> Option<&'a DiscoverableSkill> {
        let stored_doc_path = stored_readme_url.and_then(Self::extract_doc_path_from_url);
        stored_doc_path
            .as_deref()
            .and_then(|doc_path| {
                remote_skills.iter().find(|skill| {
                    skill
                        .readme_url
                        .as_deref()
                        .and_then(Self::extract_doc_path_from_url)
                        .as_deref()
                        == Some(doc_path)
                })
            })
            .or_else(|| {
                remote_skills.iter().find(|skill| {
                    skill
                        .directory
                        .rsplit('/')
                        .next()
                        .unwrap_or(&skill.directory)
                        .eq_ignore_ascii_case(install_name)
                })
            })
            .or_else(|| {
                let mut matches = remote_skills
                    .iter()
                    .filter(|skill| skill.name.trim().eq_ignore_ascii_case(install_name));
                let found = matches.next()?;
                matches.next().is_none().then_some(found)
            })
    }

    /// 将 discoverable skill 的目录信息重新解析为解压目录中的真实源目录。
    ///
    /// **核心原则：返回的目录必定含 `SKILL.md`**（以 SKILL.md 为锚点）。解析顺序：
    /// 1. 直接相对路径命中（如 `skills/foo`），校验含 `SKILL.md`——明确路径优先；
    /// 2. 按安装名递归查找名字匹配 **且** 含 `SKILL.md` 的目录；
    /// 3. 按 `SKILL.md` 的 metadata name 查找唯一匹配；
    /// 4. 兜底：仓库根本身含 `SKILL.md`。
    pub(super) fn resolve_skill_source_dir(root: &Path, raw_directory: &str) -> Option<PathBuf> {
        let source_rel = Self::sanitize_skill_source_path(raw_directory)?;
        let install_name = source_rel
            .file_name()
            .map(|n| n.to_string_lossy().to_string())?;

        // 1. 直接相对路径命中（明确路径优先）——必须校验 SKILL.md，否则同名空壳目录
        //    （如 ast-grep/agent-skill 根下的 plugin 包目录 ast-grep/）会被误判为源目录。
        let direct = root.join(&source_rel);
        if direct.is_dir() && direct.join("SKILL.md").is_file() {
            return Some(direct);
        }

        // 2. 按名字递归查找（优先可见目录，与 preview_repository 保持一致）
        if let Some(found) = Self::find_skill_dir_by_name(root, &install_name, false) {
            log::info!(
                "Skill directory '{}' not found at direct path, using fallback: {}",
                install_name,
                found.display()
            );
            return Some(found);
        }

        // 3. skills.sh 的 skillId 可能与目录名不同；仅接受唯一 metadata 匹配，
        //    避免同名 skill 因文件系统遍历顺序不同而随机安装。先查可见目录。
        let scanned_dirs = Self::scan_skills_in_dir(root).ok();
        if let Some(skill_dirs) = &scanned_dirs {
            let mut metadata_matches = skill_dirs.iter().filter(|path| {
                !Self::has_dot_segment_relative(root, path)
                    && Self::parse_skill_metadata_static(&path.join("SKILL.md"))
                        .ok()
                        .and_then(|metadata| metadata.name)
                        .is_some_and(|name| name.trim().eq_ignore_ascii_case(install_name.as_str()))
            });
            if let Some(found) = metadata_matches.next() {
                if metadata_matches.next().is_some() {
                    log::warn!(
                        "Multiple skill directories declare metadata name '{}'; refusing ambiguous install",
                        install_name
                    );
                    return None;
                }
                log::info!(
                    "Skill directory '{}' resolved from SKILL.md metadata: {}",
                    install_name,
                    found.display()
                );
                return Some(found.clone());
            }
        }

        // 4. 兜底：仓库根本身是 skill
        if root.join("SKILL.md").is_file() {
            log::info!(
                "Skill directory '{}' not found, but SKILL.md exists at root, using repo root",
                install_name,
            );
            return Some(root.to_path_buf());
        }

        // 5. 受控 dot 容器目录回退（.curated/.claude/.agents/.codex/.opencode/.cursor），
        //    与 preview_repository::skills_sh_document 保持严格一致。
        if let Some(found) = Self::find_skill_dir_by_name(root, &install_name, true) {
            log::info!(
                "Skill directory '{}' resolved inside allowed dot container: {}",
                install_name,
                found.display()
            );
            return Some(found);
        }

        if let Some(skill_dirs) = &scanned_dirs {
            let mut metadata_matches = skill_dirs.iter().filter(|path| {
                Self::has_dot_segment_relative(root, path)
                    && Self::parse_skill_metadata_static(&path.join("SKILL.md"))
                        .ok()
                        .and_then(|metadata| metadata.name)
                        .is_some_and(|name| name.trim().eq_ignore_ascii_case(install_name.as_str()))
            });
            if let Some(found) = metadata_matches.next() {
                if metadata_matches.next().is_some() {
                    log::warn!(
                        "Multiple dot-container skill directories declare metadata name '{}'; refusing ambiguous install",
                        install_name
                    );
                    return None;
                }
                log::info!(
                    "Skill directory '{}' resolved from dot-container SKILL.md metadata: {}",
                    install_name,
                    found.display()
                );
                return Some(found.clone());
            }
        }

        None
    }

    /// 由真实解析出的源目录推导 SKILL.md 在仓库内的相对文档路径（正斜杠）。
    /// 两个参数都应是已 canonicalize 的路径（安装流程已做包含性校验）。
    pub(super) fn doc_path_for_source(repo_root: &Path, source: &Path) -> Option<String> {
        let rel = source.strip_prefix(repo_root).ok()?;
        let mut parts: Vec<String> = rel
            .components()
            .filter_map(|component| match component {
                std::path::Component::Normal(part) => Some(part.to_string_lossy().to_string()),
                _ => None,
            })
            .collect();
        parts.push("SKILL.md".to_string());
        Some(parts.join("/"))
    }

    /// 选择 readme_url 使用的仓库内文档路径：真实解析出的源目录优先，其次是
    /// 旧 readme_url 中保存的路径，最后才按 directory 拼接。skills.sh 的
    /// `directory` 只是 skillId（末级目录名），嵌套目录场景直接拼接会丢路径、
    /// 文档链接 404（#6111），所以真实源目录必须排第一优先级。
    pub(super) fn choose_doc_path(
        resolved_source_doc_path: Option<String>,
        readme_url: Option<&str>,
        directory: &str,
    ) -> String {
        if let Some(path) = resolved_source_doc_path {
            return path;
        }
        if let Some(path) = readme_url.and_then(Self::extract_doc_path_from_url) {
            if path.ends_with("/SKILL.md") || path == "SKILL.md" {
                return path;
            }
            return format!("{}/SKILL.md", path.trim_end_matches('/'));
        }
        format!("{}/SKILL.md", directory.trim_end_matches('/'))
    }
}
