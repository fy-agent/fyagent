//! Skills 服务层
//!
//! v3.10.0+ 统一管理架构：
//! - SSOT（单一事实源）：`~/.fyagent/skills/`
//! - 安装时下载到 SSOT，按需同步到各应用目录
//! - 数据库存储安装记录和启用状态

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::timeout;

use crate::app_config::{AppType, InstalledSkill, SkillApps, SkillTargetId, UnmanagedSkill};
use crate::config::get_app_config_dir;
use crate::database::Database;
use crate::error::format_skill_error;

mod archive;
mod assignment;
mod assignment_tree;
mod backups;
pub(crate) mod bulk_assignment;
mod catalog;
mod curated;
pub(crate) mod deepseek_harness;
mod discovery;
mod installation;
mod inventory;
mod marketplace;
mod migration;
pub(crate) mod omp;
mod pack_import;
mod preview;
mod preview_fetch;
mod preview_repository;
mod preview_skillhub;
mod projection;
mod repo_download;
mod repository;
pub(crate) mod scoped;
mod source_paths;
mod storage;
mod update;
mod update_check;
mod vendor;
mod zip_install;

pub use curated::{get_curated_skill_scenes, CuratedSkillScene};
use discovery::{
    clamp_discovery_limit, discovery_fingerprint, filter_discoverable_skills,
    paginate_discoverable_skills, DiscoveryCache, MAX_LIMIT as SKILL_DISCOVERY_MAX_LIMIT,
};
#[cfg(test)]
use discovery::{directory_tail, is_discoverable_installed};
pub use discovery::{DiscoverAvailablePageRequest, SkillDiscoveryStatus};
pub use marketplace::{SkillHubSearchResult, SkillsShSearchResult};
pub use preview::{preview_discoverable_skill, PreviewSkillRequest, SkillPreview};
use repository::{
    build_repo_info_from_lock, get_agents_skills_dir, parse_agents_lock, save_repos_from_lock,
    LockRepoInfo,
};

use vendor::{vendor_open_directory, vendor_open_regular_file};

// Lock order: global sync operation lock -> Skills state lock -> database mutex.
// Async mutation paths acquire the guard after downloads complete.
fn skill_state_lock() -> &'static RwLock<()> {
    static LOCK: OnceLock<RwLock<()>> = OnceLock::new();
    LOCK.get_or_init(|| RwLock::new(()))
}

pub(crate) fn skill_state_read_guard() -> RwLockReadGuard<'static, ()> {
    skill_state_lock().read().unwrap_or_else(|poisoned| {
        log::warn!("Skills state read lock was poisoned; recovering the protected state");
        poisoned.into_inner()
    })
}

pub(crate) fn skill_state_write_guard() -> RwLockWriteGuard<'static, ()> {
    skill_state_lock().write().unwrap_or_else(|poisoned| {
        log::warn!("Skills state write lock was poisoned; recovering the protected state");
        poisoned.into_inner()
    })
}

// ========== 数据结构 ==========

/// Skill 同步方式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SyncMethod {
    /// 自动同步为普通目录，后续可以继续管理和取消分配。
    #[default]
    Auto,
    /// 显式选择符号链接。已有链接按只读处理。
    Symlink,
    /// 文件复制（兼容模式）
    Copy,
}

/// Skill 存储位置（SSOT 目录选择）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SkillStorageLocation {
    /// FyAgent 管理目录 (~/.fyagent/skills/)
    #[default]
    #[serde(rename = "fyagent")]
    FyAgent,
    /// Agent Skills 统一标准目录 (~/.agents/skills/)
    Unified,
}

/// 可发现的技能（来自仓库）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoverableSkill {
    /// 唯一标识: "owner/name:directory"
    pub key: String,
    /// 显示名称 (从 SKILL.md 解析)
    pub name: String,
    /// 技能描述
    pub description: String,
    /// 目录名称 (安装路径的最后一段)
    pub directory: String,
    /// GitHub README URL
    #[serde(rename = "readmeUrl")]
    pub readme_url: Option<String>,
    /// 仓库所有者
    #[serde(rename = "repoOwner")]
    pub repo_owner: String,
    /// 仓库名称
    #[serde(rename = "repoName")]
    pub repo_name: String,
    /// 分支名称
    #[serde(rename = "repoBranch")]
    pub repo_branch: String,
}

/// 仓库发现分页结果（V2）；leftover 全量命令仍返回 `Vec<DiscoverableSkill>`。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverableSkillsPage {
    pub skills: Vec<DiscoverableSkill>,
    pub total_count: usize,
}

/// 技能对象（兼容旧 API，内部使用 DiscoverableSkill）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skill {
    /// 唯一标识: "owner/name:directory" 或 "local:directory"
    pub key: String,
    /// 显示名称 (从 SKILL.md 解析)
    pub name: String,
    /// 技能描述
    pub description: String,
    /// 目录名称 (安装路径的最后一段)
    pub directory: String,
    /// GitHub README URL
    #[serde(rename = "readmeUrl")]
    pub readme_url: Option<String>,
    /// 是否已安装
    pub installed: bool,
    /// 仓库所有者
    #[serde(rename = "repoOwner")]
    pub repo_owner: Option<String>,
    /// 仓库名称
    #[serde(rename = "repoName")]
    pub repo_name: Option<String>,
    /// 分支名称
    #[serde(rename = "repoBranch")]
    pub repo_branch: Option<String>,
}

/// 仓库配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRepo {
    /// GitHub 用户/组织名
    pub owner: String,
    /// 仓库名称
    pub name: String,
    /// 分支 (默认 "main")
    pub branch: String,
    /// 是否启用
    pub enabled: bool,
}

/// 技能安装状态（旧版兼容）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillState {
    /// 是否已安装
    pub installed: bool,
    /// 安装时间
    #[serde(rename = "installedAt")]
    pub installed_at: DateTime<Utc>,
}

/// 持久化存储结构（仓库配置）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillStore {
    /// directory -> 安装状态（旧版兼容，新版不使用）
    pub skills: HashMap<String, SkillState>,
    /// 仓库列表
    pub repos: Vec<SkillRepo>,
}

impl Default for SkillStore {
    fn default() -> Self {
        SkillStore {
            skills: HashMap::new(),
            repos: vec![
                SkillRepo {
                    owner: "anthropics".to_string(),
                    name: "skills".to_string(),
                    branch: "main".to_string(),
                    enabled: true,
                },
                SkillRepo {
                    owner: "ComposioHQ".to_string(),
                    name: "awesome-claude-skills".to_string(),
                    branch: "master".to_string(),
                    enabled: true,
                },
                SkillRepo {
                    owner: "cexll".to_string(),
                    name: "myclaude".to_string(),
                    branch: "master".to_string(),
                    enabled: true,
                },
                SkillRepo {
                    owner: "JimLiu".to_string(),
                    name: "baoyu-skills".to_string(),
                    branch: "main".to_string(),
                    enabled: true,
                },
            ],
        }
    }
}

/// Skill 卸载结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillUninstallResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
}

/// Skill 更新检测结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillUpdateInfo {
    /// Skill ID
    pub id: String,
    /// Skill 名称
    pub name: String,
    /// 当前本地哈希
    pub current_hash: Option<String>,
    /// 远程最新哈希
    pub remote_hash: String,
}

/// Skill 存储位置迁移结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationResult {
    pub migrated_count: usize,
    pub skipped_count: usize,
    pub errors: Vec<String>,
}

struct ZipInstallProvenance {
    id: String,
    repo_owner: String,
    repo_name: String,
    repo_branch: String,
    readme_url: Option<String>,
    fallback_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillBackupEntry {
    pub backup_id: String,
    pub backup_path: String,
    pub created_at: i64,
    pub skill: InstalledSkill,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillBackupMetadata {
    skill: InstalledSkill,
    backup_created_at: i64,
    source_path: String,
}

const SKILL_BACKUP_RETAIN_COUNT: usize = 20;

/// 仓库归档解压上限：条目数与解压后总字节数。
///
/// 归档字节由第三方完全控制（仓库可经 deeplink 添加，且 branch 可把下载落点
/// 改写到攻击者自传的 release asset），没有上限时一个几 MB 的压缩炸弹就能塞满磁盘。
/// 取值对齐 `webdav_sync/archive.rs` 里同款保护的量级。
///
/// 条目数只是解压前的快速失败：真正兜底磁盘与 inode 消耗的是字节预算——每个
/// 文件、目录都至少按一个磁盘块计费。上限曾是 10_000，但下载的是整个仓库归档
/// 而非单个技能目录，真实技能仓库（如 hugohe3/ppt-master，13k+ 条目）会被误拒
/// （#7475）；30_000 给这类仓库留出余量，同时仍远低于字节预算能物化的条目数。
const MAX_ARCHIVE_ENTRIES: usize = 30_000;
const MAX_ARCHIVE_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// symlink 目标就是一条路径，几十字节就够；给到 4 KiB 是宽松上限。
/// 必须有这个上限：zip 2.4.2 的 `make_reader` 不按声明的 uncompressed_size
/// 截断读取，所以一个打了 symlink 标志、deflate 流却能膨胀到数 GB 的条目，
/// 会被 `read_to_string` 整个读进内存。
const MAX_SYMLINK_TARGET_BYTES: u64 = 4 * 1024;
/// 物化一个目录按一个目录块计费。空目录不写内容字节，但照样吃 inode 和磁盘块，
/// 不计费就等于允许无限量地造目录。
const DIRECTORY_BUDGET_COST: u64 = 4096;
/// 文件同理：空文件与不足一块的小文件照样占 inode 和一个磁盘块。只按内容字节
/// 计费时，一个全是空文件的归档能让预算读数一直停在 0，条目上限就成了唯一防线。
const FILE_ENTRY_BUDGET_COST: u64 = DIRECTORY_BUDGET_COST;
/// 压缩体上限。解压预算只有在 ZipArchive 建起来之后才生效，而那时整个响应体
/// 已经在内存里了，所以下载这一步需要自己的上限。技能仓库是 Markdown，
/// 128 MiB 的压缩包已经远超正常规模。
const MAX_ARCHIVE_DOWNLOAD_BYTES: u64 = 128 * 1024 * 1024;
/// Vendor copy uses the same file/byte ceiling as archive extraction and also
/// caps nesting so a locally-raced SSOT tree cannot turn synchronization into
/// an unbounded filesystem walk.
const MAX_VENDOR_TREE_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VendorTreeEntryKind {
    Directory,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VendorObjectIdentity {
    volume: u64,
    file_id: u64,
    size: u64,
    changed_at: u64,
}

impl VendorObjectIdentity {
    /// Volume + inode only. Adding children updates directory mtime; that is
    /// not a directory swap and must not fail vendor copy/remove.
    fn same_object(self, other: Self) -> bool {
        self.volume == other.volume && self.file_id == other.file_id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VendorTreeEntry {
    relative: PathBuf,
    kind: VendorTreeEntryKind,
    identity: VendorObjectIdentity,
    content_hash: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VendorTreeSnapshot {
    entries: Vec<VendorTreeEntry>,
    total_bytes: u64,
}

impl VendorTreeSnapshot {
    fn has_same_content(&self, other: &Self) -> bool {
        self.total_bytes == other.total_bytes
            && self.entries.len() == other.entries.len()
            && self
                .entries
                .iter()
                .zip(&other.entries)
                .all(|(left, right)| {
                    left.relative == right.relative
                        && left.kind == right.kind
                        && left.identity.size == right.identity.size
                        && left.content_hash == right.content_hash
                })
    }
}

/// 技能元数据 (从 SKILL.md 解析)
#[derive(Debug, Clone, Deserialize)]
pub struct SkillMetadata {
    pub name: Option<String>,
    pub description: Option<String>,
}

/// 导入已有 Skill 时，前端显式提交的启用应用选择
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSkillSelection {
    pub directory: String,
    #[serde(default)]
    pub apps: SkillApps,
}

/// The signature is only useful to the installing renderer during this
/// process. Never store it on the persistent installation row.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInstallReceipt {
    #[serde(flatten)]
    pub skill: InstalledSkill,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_revision: Option<String>,
}

impl SkillInstallReceipt {
    fn capture(skill: &InstalledSkill) -> Option<String> {
        let root = SkillService::get_ssot_dir().ok()?;
        let mut observed = skill.clone();
        observed.path = SkillService::resolve_install_path(&skill.directory, Some(&root));
        SkillService::assignment_source_revision(&observed).ok()
    }

    fn verified(skill: InstalledSkill, before: Option<String>) -> Self {
        let source_revision = before.filter(|value| Self::capture(&skill).as_ref() == Some(value));
        Self {
            skill,
            source_revision,
        }
    }
}

// ========== SkillService ==========

pub struct SkillService {
    discovery_cache: DiscoveryCache,
    #[cfg(test)]
    repo_fixture: Option<PathBuf>,
    #[cfg(test)]
    update_test_client: Option<reqwest::Client>,
}

impl Default for SkillService {
    fn default() -> Self {
        Self::new()
    }
}

impl SkillService {
    const DEFAULT_REPO_REF: &str = "HEAD";
    const MAX_SKILL_DIRECTORY_COMPONENTS: usize = 4;

    pub fn new() -> Self {
        Self {
            discovery_cache: DiscoveryCache::new(),
            #[cfg(test)]
            repo_fixture: None,
            #[cfg(test)]
            update_test_client: None,
        }
    }

    pub fn invalidate_discovery_cache(&self) {
        self.discovery_cache.invalidate();
    }

    fn cached_discovery(&self, fingerprint: &str) -> Option<Vec<DiscoverableSkill>> {
        self.discovery_cache.get(fingerprint)
    }

    fn store_discovery_cache(&self, fingerprint: String, skills: Vec<DiscoverableSkill>) {
        self.discovery_cache.store(fingerprint, skills);
    }

    /// 切换应用启用状态
    ///
    /// 启用：复制到应用目录
    /// 禁用：从应用目录删除
    pub fn toggle_app(db: &Arc<Database>, id: &str, app: &AppType, enabled: bool) -> Result<()> {
        assignment::toggle_app(db, id, app, enabled)
    }

    pub fn toggle_target(
        db: &Arc<Database>,
        id: &str,
        app: &SkillTargetId,
        enabled: bool,
    ) -> Result<()> {
        assignment::toggle_target(db, id, app, enabled)
    }

    fn create_uninstall_backup(skill: &InstalledSkill) -> Result<Option<PathBuf>> {
        let Some(source_path) = Self::resolve_uninstall_backup_source(skill)? else {
            log::warn!(
                "Skill {} 卸载前未找到可备份的目录，将跳过备份",
                skill.directory
            );
            return Ok(None);
        };

        let backup_root = Self::get_backup_dir()?;
        let timestamp = Utc::now().format("%Y%m%d_%H%M%S");
        let slug = Self::sanitize_backup_segment(&skill.directory);
        let mut backup_path = backup_root.join(format!("{timestamp}_{slug}"));
        let mut counter = 1;
        while backup_path.exists() {
            backup_path = backup_root.join(format!("{timestamp}_{slug}_{counter}"));
            counter += 1;
        }

        let write_backup = || -> Result<()> {
            let skill_backup_dir = backup_path.join("skill");
            Self::copy_dir_recursive(&source_path, &skill_backup_dir)?;

            let metadata = SkillBackupMetadata {
                skill: skill.clone(),
                backup_created_at: Utc::now().timestamp(),
                source_path: source_path.to_string_lossy().to_string(),
            };
            let metadata_path = backup_path.join("meta.json");
            let metadata_json = serde_json::to_string_pretty(&metadata)
                .context("failed to serialize skill backup metadata")?;
            fs::write(&metadata_path, metadata_json)
                .with_context(|| format!("failed to write {}", metadata_path.display()))?;
            Ok(())
        };

        if let Err(err) = write_backup() {
            let _ = Self::remove_skill_tree(&backup_path);
            return Err(err);
        }

        if let Err(err) = Self::cleanup_old_skill_backups(&backup_root) {
            log::warn!("清理旧 Skill 备份失败: {err:#}");
        }

        log::info!(
            "Skill {} 已在卸载前备份到 {}",
            skill.name,
            backup_path.display()
        );

        Ok(Some(backup_path))
    }

    // ========== 仓库管理（保留原有逻辑）==========

    /// 列出仓库
    pub fn list_repos(&self, store: &SkillStore) -> Vec<SkillRepo> {
        repository::list_repos(store)
    }

    /// 添加仓库
    pub fn add_repo(&self, store: &mut SkillStore, repo: SkillRepo) -> Result<()> {
        repository::add_repo(store, repo);
        Ok(())
    }

    /// 删除仓库
    pub fn remove_repo(&self, store: &mut SkillStore, owner: String, name: String) -> Result<()> {
        repository::remove_repo(store, &owner, &name);
        Ok(())
    }

    // ========== skills.sh 搜索 ==========

    /// 搜索 skills.sh 公共目录
    pub async fn search_skills_sh(
        query: &str,
        limit: usize,
        offset: usize,
    ) -> Result<SkillsShSearchResult> {
        marketplace::search_skills_sh(query, limit, offset).await
    }

    // ========== Skill 市场（SkillHub）==========

    #[cfg(test)]
    pub(crate) fn is_valid_skillhub_slug(slug: &str) -> bool {
        marketplace::is_valid_skillhub_slug(slug)
    }

    #[cfg(test)]
    pub(crate) fn skillhub_homepage_url(slug: &str) -> Option<String> {
        marketplace::skillhub_homepage_url(slug)
    }

    #[cfg(test)]
    pub(crate) fn normalize_skillhub_category(raw: Option<&str>) -> Option<&'static str> {
        marketplace::normalize_skillhub_category(raw)
    }

    #[cfg(test)]
    pub(crate) fn skillhub_list_url(
        query: &str,
        category: Option<&str>,
        page: usize,
        page_size: usize,
    ) -> Result<url::Url> {
        marketplace::skillhub_list_url(query, category, page, page_size)
    }

    #[cfg(test)]
    pub(crate) fn skillhub_download_url(slug: &str) -> Result<url::Url> {
        marketplace::skillhub_download_url(slug)
    }

    /// 搜索 Skill 市场。列表走官方 `GET /api/skills` 的 page / pageSize / category。
    pub async fn search_skillhub(
        query: &str,
        limit: usize,
        offset: usize,
        category: Option<&str>,
    ) -> Result<SkillHubSearchResult> {
        marketplace::search_skillhub(query, limit, offset, category).await
    }

    /// 从 Skill 市场下载 ZIP 并走现有解压安装，不调用 skillhub CLI。
    pub async fn install_skillhub(
        db: &Arc<Database>,
        slug: &str,
        current_app: &SkillTargetId,
    ) -> Result<Vec<SkillInstallReceipt>> {
        marketplace::install_skillhub(db, slug, current_app).await
    }
}

fn skill_metadata_is_link(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }
    #[cfg(target_os = "macos")]
    false
}

/// 首次启动迁移：扫描应用目录，重建数据库
pub fn migrate_skills_to_ssot(db: &Arc<Database>) -> Result<usize> {
    migration::migrate_skills_to_ssot(db)
}

#[cfg(test)]
#[path = "skill/linked_paths_tests.rs"]
mod linked_paths_tests;

#[cfg(test)]
mod tests;
