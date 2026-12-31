use super::*;

impl SkillService {
    // ========== 统一管理方法 ==========

    /// 获取所有已安装的 Skills。
    ///
    /// 已管理行来自 SQLite；各目标应用目录里已有 `SKILL.md`、但尚未入库的
    /// 条目一并并入列表。GET 只观察、不写库、不复制到 SSOT。
    ///
    /// 已管理行的更新时间取 SSOT 中当前 Skill 文件（`SKILL.md`，否则技能目录）
    /// 的修改时间。安装时间保持为空：不读文件创建时间，也不回退数据库安装时钟。
    pub fn get_all_installed(db: &Arc<Database>) -> Result<Vec<InstalledSkill>> {
        let skills = db.get_all_installed_skills()?;
        let ssot_dir = Self::get_ssot_dir().ok();
        let mut listed: Vec<InstalledSkill> = skills
            .into_values()
            .map(|skill| Self::with_skill_file_times(skill, ssot_dir.as_deref()))
            .collect();
        let listed_ids: HashSet<String> = listed.iter().map(|skill| skill.id.clone()).collect();
        let lock = parse_agents_lock();
        for unmanaged in Self::scan_unmanaged(db)? {
            if Self::require_valid_directory(&unmanaged.directory).is_err() {
                continue;
            }
            let observed = Self::installed_from_unmanaged(unmanaged, &lock);
            if listed_ids.contains(&observed.id) {
                continue;
            }
            listed.push(observed);
        }
        Ok(listed)
    }

    pub(super) fn installed_from_unmanaged(
        item: UnmanagedSkill,
        lock: &HashMap<String, LockRepoInfo>,
    ) -> InstalledSkill {
        let (id, repo_owner, repo_name, repo_branch, readme_url) =
            build_repo_info_from_lock(lock, &item.directory);
        let updated_at = Path::new(&item.path)
            .join("SKILL.md")
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(Self::unix_timestamp_from_system_time)
            .unwrap_or(0);
        InstalledSkill {
            id,
            name: item.name,
            description: item.description,
            directory: item.directory,
            repo_owner,
            repo_name,
            repo_branch,
            readme_url,
            apps: SkillApps::from_labels(&item.found_in),
            installed_at: 0,
            content_hash: None,
            updated_at,
            path: Some(item.path),
        }
    }

    pub(super) fn observed_skill_id(directory: &str) -> String {
        build_repo_info_from_lock(&parse_agents_lock(), directory).0
    }

    /// 列表观察项在首次写操作时才收养进 SSOT。读取路径不得静默接管用户原目录。
    /// 调用方必须持有 Skills 状态写锁。
    pub(super) fn adopt_observed_if_needed(db: &Arc<Database>, id: &str) -> Result<InstalledSkill> {
        Self::adopt_observed(db, id, true)
    }

    pub(super) fn adopt_observed(
        db: &Arc<Database>,
        id: &str,
        cache_repos: bool,
    ) -> Result<InstalledSkill> {
        if let Some(skill) = db.get_installed_skill(id)? {
            return Ok(skill);
        }
        let Some(observed) = Self::scan_unmanaged_unlocked(db)?
            .into_iter()
            .find(|item| Self::observed_skill_id(&item.directory) == id)
        else {
            return Err(anyhow!("Skill not found: {id}"));
        };
        let imported = Self::import_with_repo_policy(
            db,
            vec![ImportSkillSelection {
                directory: observed.directory.clone(),
                apps: SkillApps::from_labels(&observed.found_in),
            }],
            cache_repos,
        )?;
        imported
            .into_iter()
            .find(|skill| skill.id == id)
            .or_else(|| db.get_installed_skill(id).ok().flatten())
            .ok_or_else(|| anyhow!("Skill not found: {id}"))
    }

    pub(super) fn with_skill_file_times(
        mut skill: InstalledSkill,
        ssot_dir: Option<&Path>,
    ) -> InstalledSkill {
        skill.installed_at = 0;
        skill.path = Self::resolve_install_path(&skill.directory, ssot_dir);
        if let Some(modified) = Self::read_skill_modified_time(&skill.directory, ssot_dir) {
            skill.updated_at = modified;
        }
        skill
    }

    pub(super) fn resolve_install_path(directory: &str, ssot_dir: Option<&Path>) -> Option<String> {
        let directory = Self::require_valid_directory(directory).ok()?;
        Some(ssot_dir?.join(directory).to_string_lossy().into_owned())
    }

    fn read_skill_modified_time(directory: &str, ssot_dir: Option<&Path>) -> Option<i64> {
        let directory = Self::require_valid_directory(directory).ok()?;
        let skill_dir = ssot_dir?.join(directory);
        let skill_md = skill_dir.join("SKILL.md");
        let metadata = if skill_md.is_file() {
            fs::metadata(&skill_md).ok()?
        } else if skill_dir.is_dir() {
            fs::metadata(&skill_dir).ok()?
        } else {
            return None;
        };
        metadata
            .modified()
            .ok()
            .and_then(Self::unix_timestamp_from_system_time)
            .filter(|timestamp| *timestamp > 0)
    }

    pub(super) fn unix_timestamp_from_system_time(time: SystemTime) -> Option<i64> {
        time.duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|duration| i64::try_from(duration.as_secs()).ok())
    }

    /// 扫描未管理的 Skills
    ///
    /// 扫描各应用目录，找出未被 FyAgent 管理的 Skills
    pub fn scan_unmanaged(db: &Arc<Database>) -> Result<Vec<UnmanagedSkill>> {
        let _state_guard = skill_state_read_guard();
        Self::scan_unmanaged_unlocked(db)
    }

    /// 调用方必须持有 Skills 状态读锁或写锁。
    pub(super) fn scan_unmanaged_unlocked(db: &Arc<Database>) -> Result<Vec<UnmanagedSkill>> {
        let managed_skills = db.get_all_installed_skills()?;
        let managed_dirs: HashSet<String> = managed_skills
            .values()
            .map(|s| s.directory.clone())
            .collect();

        // 收集所有待扫描的目录及其来源标签
        let mut scan_sources: Vec<(PathBuf, String)> = Vec::new();
        for app in SkillTargetId::all() {
            if let Ok(d) = Self::get_target_skills_dir(&app) {
                scan_sources.push((d, app.as_str().to_string()));
            }
        }
        if let Some(agents_dir) = get_agents_skills_dir() {
            scan_sources.push((agents_dir, "agents".to_string()));
        }
        if let Ok(ssot_dir) = Self::get_ssot_dir() {
            scan_sources.push((ssot_dir, "fyagent".to_string()));
        }

        let mut unmanaged: HashMap<String, UnmanagedSkill> = HashMap::new();

        for (scan_dir, label) in &scan_sources {
            let entries = match fs::read_dir(scan_dir) {
                Ok(e) => e,
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let dir_name = entry.file_name().to_string_lossy().to_string();
                if dir_name.starts_with('.')
                    || managed_dirs.contains(&dir_name)
                    || Self::require_valid_directory(&dir_name).is_err()
                {
                    continue;
                }

                let skill_md = path.join("SKILL.md");
                if !skill_md.exists() {
                    continue;
                }
                let (name, description) = Self::read_skill_name_desc(&skill_md, &dir_name);

                unmanaged
                    .entry(dir_name.clone())
                    .and_modify(|s| s.found_in.push(label.clone()))
                    .or_insert(UnmanagedSkill {
                        directory: dir_name,
                        name,
                        description,
                        found_in: vec![label.clone()],
                        path: path.display().to_string(),
                    });
            }
        }

        Ok(unmanaged.into_values().collect())
    }

    /// 从应用目录导入 Skills
    ///
    /// 将未管理的 Skills 导入到 FyAgent 统一管理
    pub fn import_from_apps(
        db: &Arc<Database>,
        imports: Vec<ImportSkillSelection>,
    ) -> Result<Vec<InstalledSkill>> {
        let _state_guard = skill_state_write_guard();
        Self::import_from_apps_unlocked(db, imports)
    }

    /// 调用方必须持有 Skills 状态写锁。
    fn import_from_apps_unlocked(
        db: &Arc<Database>,
        imports: Vec<ImportSkillSelection>,
    ) -> Result<Vec<InstalledSkill>> {
        Self::import_with_repo_policy(db, imports, true)
    }

    fn import_with_repo_policy(
        db: &Arc<Database>,
        imports: Vec<ImportSkillSelection>,
        cache_repos: bool,
    ) -> Result<Vec<InstalledSkill>> {
        let ssot_dir = Self::get_ssot_dir()?;
        let agents_lock = parse_agents_lock();
        let mut imported = Vec::new();

        for selection in &imports {
            let Ok(directory) = Self::require_valid_directory(&selection.directory) else {
                continue;
            };
            Self::require_writable_skill_path(&ssot_dir.join(&directory))?;
            for target in selection.apps.enabled_targets() {
                let path = Self::get_target_skills_dir(&target)?.join(&directory);
                if !path.exists() {
                    Self::require_writable_skill_path(&path)?;
                }
            }
        }

        // 将 lock 文件中发现的仓库保存到 skill_repos
        if cache_repos {
            save_repos_from_lock(
                db,
                &agents_lock,
                imports.iter().map(|selection| selection.directory.as_str()),
            );
        }

        // 收集所有候选搜索目录
        let mut search_sources: Vec<(PathBuf, String)> = Vec::new();
        for app in SkillTargetId::all() {
            if let Ok(d) = Self::get_target_skills_dir(&app) {
                search_sources.push((d, app.as_str().to_string()));
            }
        }
        if let Some(agents_dir) = get_agents_skills_dir() {
            search_sources.push((agents_dir, "agents".to_string()));
        }
        search_sources.push((ssot_dir.clone(), "fyagent".to_string()));

        for selection in imports {
            // selection.directory 由前端 IPC 直接传入、此前全程无校验，而它既被
            // 用来探测源目录、又作为 copy_dir_recursive 的目标、最后还原样入库。
            // 在入口处拒掉，同时切断「脏值 sink」和「脏值来源」两条线。
            let dir_name = match Self::require_valid_directory(&selection.directory) {
                Ok(dir_name) => dir_name,
                Err(err) => {
                    log::warn!("跳过导入：{err}");
                    continue;
                }
            };
            // 在所有候选目录中查找
            let mut source_path: Option<PathBuf> = None;

            for (base, label) in &search_sources {
                let skill_path = base.join(&dir_name);
                if skill_path.exists() {
                    if source_path.is_none() {
                        source_path = Some(skill_path);
                    }
                    log::debug!("Skill '{dir_name}' found in source '{label}'");
                }
            }

            let source = match source_path {
                Some(p) => p,
                None => continue,
            };
            if !source.join("SKILL.md").exists() {
                log::warn!(
                    "Skip importing '{}' because source '{}' has no SKILL.md",
                    dir_name,
                    source.display()
                );
                continue;
            }

            // 复制到 SSOT
            let dest = ssot_dir.join(&dir_name);
            let created_ssot = !dest.exists();
            if created_ssot {
                Self::copy_dir_recursive(&source, &dest)?;
            }

            // 解析元数据
            let skill_md = dest.join("SKILL.md");
            let (name, description) = Self::read_skill_name_desc(&skill_md, &dir_name);

            // 启用状态仅信任用户本次显式选择，不再根据“在哪些位置找到”自动推断。
            let apps = selection.apps;

            // 从 lock 文件提取仓库信息
            let (id, repo_owner, repo_name, repo_branch, readme_url) =
                build_repo_info_from_lock(&agents_lock, &dir_name);

            // 计算内容哈希
            let ssot_skill_dir = ssot_dir.join(&dir_name);
            let content_hash = Self::compute_dir_hash(&ssot_skill_dir).ok();

            // 创建记录
            let skill = InstalledSkill {
                id,
                name,
                description,
                directory: dir_name,
                repo_owner,
                repo_name,
                repo_branch,
                readme_url,
                apps,
                installed_at: chrono::Utc::now().timestamp(),
                content_hash,
                updated_at: 0,
                path: None,
            };

            // 保存到数据库
            db.save_skill(&skill)?;

            if let Err(err) = Self::sync_imported_skill_targets(&skill) {
                let _ = db.delete_skill(&skill.id);
                if created_ssot {
                    let _ = Self::remove_skill_tree(&dest);
                }
                return Err(err);
            }

            imported.push(skill);
        }

        log::info!("成功导入 {} 个 Skills", imported.len());

        Ok(imported)
    }

    /// 已存在的目标目录不改写；缺失的选中目标走统一 `sync_to_app_dir`。
    fn sync_imported_skill_targets(skill: &InstalledSkill) -> Result<()> {
        for app in SkillTargetId::all() {
            if !skill.apps.is_enabled_for_target(&app) {
                continue;
            }
            let dest = Self::get_target_skills_dir(&app)?.join(&skill.directory);
            if dest.exists() || Self::is_symlink(&dest) {
                continue;
            }
            Self::sync_to_app_dir(&skill.directory, &app)?;
        }
        Ok(())
    }
}
