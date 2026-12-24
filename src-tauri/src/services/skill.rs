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

mod assignment;
mod assignment_tree;
pub(crate) mod bulk_assignment;
mod curated;
mod discovery;
mod marketplace;
mod migration;
mod pack_import;
mod preview;
mod preview_fetch;
mod preview_repository;
mod preview_skillhub;
mod repository;
mod update;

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
    /// 自动选择：优先 symlink，失败时回退到 copy
    #[default]
    Auto,
    /// 符号链接（推荐，节省磁盘空间）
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

    /// 构建 Skill 文档 URL（指向仓库中的 SKILL.md 文件）
    ///
    /// 坐标不合法时返回 None：这个值会存进 `readme_url`，前端「查看文档」用
    /// `openExternal` 直接打开，恶意 branch 能把它指到 github.com 上的任意路径。
    fn build_skill_doc_url(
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
    fn extract_doc_path_from_url(url: &str) -> Option<String> {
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
    fn get_backup_dir() -> Result<PathBuf> {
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

    fn paths_alias(left: &Path, right: &Path) -> bool {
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

    fn get_distinct_app_skills_dir(ssot_dir: &Path, app: &SkillTargetId) -> Result<PathBuf> {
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

    fn installed_from_unmanaged(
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

    fn observed_skill_id(directory: &str) -> String {
        build_repo_info_from_lock(&parse_agents_lock(), directory).0
    }

    /// 列表观察项在首次写操作时才收养进 SSOT。读取路径不得静默接管用户原目录。
    /// 调用方必须持有 Skills 状态写锁。
    fn adopt_observed_if_needed(db: &Arc<Database>, id: &str) -> Result<InstalledSkill> {
        Self::adopt_observed(db, id, true)
    }

    fn adopt_observed(db: &Arc<Database>, id: &str, cache_repos: bool) -> Result<InstalledSkill> {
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

    fn with_skill_file_times(mut skill: InstalledSkill, ssot_dir: Option<&Path>) -> InstalledSkill {
        skill.installed_at = 0;
        skill.path = Self::resolve_install_path(&skill.directory, ssot_dir);
        if let Some(modified) = Self::read_skill_modified_time(&skill.directory, ssot_dir) {
            skill.updated_at = modified;
        }
        skill
    }

    fn resolve_install_path(directory: &str, ssot_dir: Option<&Path>) -> Option<String> {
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

    fn unix_timestamp_from_system_time(time: SystemTime) -> Option<i64> {
        time.duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|duration| i64::try_from(duration.as_secs()).ok())
    }

    /// Reuse an existing installation or reject a directory owned by another repo.
    /// The caller must hold [`skill_state_write_guard`] because this can update the
    /// database and materialized app directory.
    fn reuse_existing_install(
        db: &Arc<Database>,
        skill: &DiscoverableSkill,
        install_name: &str,
        current_app: &SkillTargetId,
    ) -> Result<Option<SkillInstallReceipt>> {
        let existing_skills = db.get_all_installed_skills()?;
        for existing in existing_skills.values() {
            if !existing.directory.eq_ignore_ascii_case(install_name) {
                continue;
            }

            let same_repo = existing.repo_owner.as_deref() == Some(&skill.repo_owner)
                && existing.repo_name.as_deref() == Some(&skill.repo_name);
            if same_repo {
                let _assignment = super::change_snapshot::assignment_lease()?;
                super::batch_toggle::recorded::AssignmentTarget::Skill {
                    id: &existing.id,
                    target: Some(current_app.as_str()),
                }
                .check(db, None)?;
                // Revalidate the actual existing path under the state lock,
                // including after the download await and case-insensitive reuse.
                Self::require_writable_skill_path(
                    &Self::get_ssot_dir()?.join(&existing.directory),
                )?;
                let before = SkillInstallReceipt::capture(existing);
                let previously_enabled = existing.apps.is_enabled_for_target(current_app);
                Self::sync_skill_projection(&existing.directory, current_app, previously_enabled)?;
                let mut updated = existing.clone();
                updated.apps.set_enabled_for_target(current_app, true);
                db.save_skill(&updated)?;
                log::info!(
                    "Skill {} 已存在，更新 {:?} 启用状态",
                    updated.name,
                    current_app
                );
                return Ok(Some(SkillInstallReceipt::verified(updated, before)));
            }

            return Err(anyhow!(format_skill_error(
                "SKILL_DIRECTORY_CONFLICT",
                &[
                    ("directory", install_name),
                    (
                        "existing_repo",
                        &format!(
                            "{}/{}",
                            existing.repo_owner.as_deref().unwrap_or("unknown"),
                            existing.repo_name.as_deref().unwrap_or("unknown")
                        )
                    ),
                    (
                        "new_repo",
                        &format!("{}/{}", skill.repo_owner, skill.repo_name)
                    ),
                ],
                Some("uninstallFirst"),
            )));
        }

        Ok(None)
    }

    /// 安装 Skill
    ///
    /// 流程：
    /// 1. 下载到 SSOT 目录
    /// 2. 保存到数据库
    /// 3. 同步到启用的应用目录
    pub async fn install(
        &self,
        db: &Arc<Database>,
        skill: &DiscoverableSkill,
        current_app: &SkillTargetId,
    ) -> Result<SkillInstallReceipt> {
        let ssot_dir = Self::get_ssot_dir()?;

        // 允许多级目录（如 a/b/c），但必须是安全的相对路径。
        let source_rel = Self::sanitize_skill_source_path(&skill.directory).ok_or_else(|| {
            anyhow!(format_skill_error(
                "INVALID_SKILL_DIRECTORY",
                &[("directory", &skill.directory)],
                Some("checkZipContent"),
            ))
        })?;
        // 安装目录名始终使用最后一段，避免在 SSOT 中创建多级目录。
        let install_name = source_rel
            .file_name()
            .and_then(|name| Self::sanitize_install_name(&name.to_string_lossy()))
            .ok_or_else(|| {
                anyhow!(format_skill_error(
                    "INVALID_SKILL_DIRECTORY",
                    &[("directory", &skill.directory)],
                    Some("checkZipContent"),
                ))
            })?;

        // Protect the fast path as well as the post-download duplicate check.
        // The guard must leave scope before any network await.
        {
            let _state_guard = skill_state_write_guard();
            Self::require_writable_skill_path(&Self::get_ssot_dir()?.join(&install_name))?;
            if let Some(existing) =
                Self::reuse_existing_install(db, skill, &install_name, current_app)?
            {
                return Ok(existing);
            }
            Self::require_available_skill_projection(&install_name, current_app, false)?;
        }

        let dest = ssot_dir.join(&install_name);

        let mut repo_branch = skill.repo_branch.clone();
        // 真实解析出的源目录推导的文档路径（仅本次真正下载解析时可得）
        let mut resolved_doc_path: Option<String> = None;
        let mut downloaded_source: Option<(tempfile::TempDir, PathBuf)> = None;

        // 如果已存在则跳过下载
        if !dest.exists() {
            let repo = SkillRepo {
                owner: skill.repo_owner.clone(),
                name: skill.repo_name.clone(),
                branch: skill.repo_branch.clone(),
                enabled: true,
            };

            // 下载仓库
            let (temp_guard, used_branch) = timeout(
                std::time::Duration::from_secs(60),
                self.download_repo(&repo, None),
            )
            .await
            .map_err(|_| {
                anyhow!(format_skill_error(
                    "DOWNLOAD_TIMEOUT",
                    &[
                        ("owner", &repo.owner),
                        ("name", &repo.name),
                        ("timeout", "60")
                    ],
                    Some("checkNetwork"),
                ))
            })??;
            let temp_dir = temp_guard.path();
            repo_branch = used_branch;

            // 复制到 SSOT
            let source =
                Self::resolve_skill_source_dir(temp_dir, &skill.directory).ok_or_else(|| {
                    let missing = temp_dir.join(&source_rel).display().to_string();
                    anyhow!(format_skill_error(
                        "SKILL_DIR_NOT_FOUND",
                        &[("path", &missing)],
                        Some("checkRepoUrl"),
                    ))
                })?;

            let canonical_temp = temp_dir
                .canonicalize()
                .unwrap_or_else(|_| temp_dir.to_path_buf());
            let canonical_source = source.canonicalize().map_err(|_| {
                anyhow!(format_skill_error(
                    "SKILL_DIR_NOT_FOUND",
                    &[("path", &source.display().to_string())],
                    Some("checkRepoUrl"),
                ))
            })?;
            if !canonical_source.starts_with(&canonical_temp) || !canonical_source.is_dir() {
                return Err(anyhow!(format_skill_error(
                    "INVALID_SKILL_DIRECTORY",
                    &[("directory", &skill.directory)],
                    Some("checkZipContent"),
                )));
            }

            // 用真实解析出的源目录推导文档路径——skills.sh 的 directory 只是
            // skillId（末级目录名），嵌套目录场景直接拼接会丢路径、链接 404（#6111）
            resolved_doc_path = Self::doc_path_for_source(&canonical_temp, &canonical_source);

            downloaded_source = Some((temp_guard, canonical_source));

            // 使用实际下载成功的分支，避免 readme_url / repo_branch 与真实分支不一致。
            if repo_branch != skill.repo_branch {
                log::info!(
                    "Skill {}/{} 分支自动回退: {} -> {}",
                    skill.repo_owner,
                    skill.repo_name,
                    skill.repo_branch,
                    repo_branch
                );
            }
        }

        let doc_path = Self::choose_doc_path(
            resolved_doc_path,
            skill.readme_url.as_deref(),
            &skill.directory,
        );

        let readme_url =
            Self::build_skill_doc_url(&skill.repo_owner, &skill.repo_name, &repo_branch, &doc_path);

        // Re-check after the network download: another install/uninstall may have
        // completed while the lock was intentionally released around `.await`.
        let _state_guard = skill_state_write_guard();
        let dest = Self::get_ssot_dir()?.join(&install_name);
        if let Some(existing) = Self::reuse_existing_install(db, skill, &install_name, current_app)?
        {
            return Ok(existing);
        }
        Self::require_available_skill_projection(&install_name, current_app, false)?;

        let created_ssot = !dest.exists();
        if created_ssot {
            let source = downloaded_source
                .as_ref()
                .map(|(_, source)| source)
                .ok_or_else(|| anyhow!("Skill directory changed during install; please retry"))?;
            Self::copy_dir_recursive(source, &dest)?;
        }

        // 创建 InstalledSkill 记录
        // 计算内容哈希
        let content_hash = Self::compute_dir_hash(&dest).map(Some).unwrap_or_else(|e| {
            log::warn!("Failed to compute content hash for {}: {e}", install_name);
            None
        });

        let installed_skill = InstalledSkill {
            id: skill.key.clone(),
            name: skill.name.clone(),
            description: if skill.description.is_empty() {
                None
            } else {
                Some(skill.description.clone())
            },
            directory: install_name.clone(),
            repo_owner: Some(skill.repo_owner.clone()),
            repo_name: Some(skill.repo_name.clone()),
            repo_branch: Some(repo_branch),
            readme_url,
            apps: SkillApps::only_target(current_app),
            installed_at: chrono::Utc::now().timestamp(),
            content_hash,
            updated_at: 0,
            path: None,
        };

        // 保存到数据库
        let before = SkillInstallReceipt::capture(&installed_skill);
        db.save_skill(&installed_skill)?;

        // 同步到当前应用目录
        if let Err(err) = Self::sync_skill_projection(&install_name, current_app, false) {
            let _ = db.delete_skill(&installed_skill.id);
            if created_ssot {
                let _ = Self::remove_skill_tree(&dest);
            }
            return Err(err);
        }

        log::info!(
            "Skill {} 安装成功，已启用 {:?}",
            installed_skill.name,
            current_app
        );

        Ok(SkillInstallReceipt::verified(installed_skill, before))
    }

    /// 卸载 Skill
    ///
    /// 流程：
    /// 1. 从所有应用目录删除
    /// 2. 从 SSOT 删除
    /// 3. 从数据库删除
    pub fn uninstall(db: &Arc<Database>, id: &str) -> Result<SkillUninstallResult> {
        let _state_guard = skill_state_write_guard();

        let _assignment = super::change_snapshot::assignment_lease()?;
        super::batch_toggle::recorded::AssignmentTarget::Skill { id, target: None }
            .check(db, None)?;
        // Preflight before observing/adopting can create a managed copy or row.
        let candidate = db
            .get_installed_skill(id)?
            .map(|skill| skill.directory)
            .or_else(|| {
                Self::scan_unmanaged_unlocked(db)
                    .ok()?
                    .into_iter()
                    .find(|item| Self::observed_skill_id(&item.directory) == id)
                    .map(|item| item.directory)
            });
        if let Some(directory) = candidate {
            if Self::require_valid_directory(&directory).is_ok() {
                update::require_writable_state(id)?;
                Self::require_writable_skill_resources(&directory)?;
            }
        }
        // 获取 skill 信息
        let skill = Self::adopt_observed_if_needed(db, id)?;

        // DB 行可能被同步导入污染（远端快照 raw SQL 直接灌库，绕过安装期校验），
        // 也可能是 v3.11.0 引入 sanitize_install_name 之前留下的存量脏值
        // （当年扫描不过滤点开头目录，`.github/SKILL.md` 会存成 `.github`）。
        //
        // 守卫失败时**跳过全部文件系统操作、但仍删除 DB 行**：`db.delete_skill`
        // 全项目只有这一处调用且未暴露为命令，若在此直接返回 Err，用户就再也无法
        // 从界面删掉这条记录，只能手改 SQLite。安全目标是「不碰危险路径」，
        // 不是「把用户锁在坏状态里」。
        let backup_path = match Self::require_valid_directory(&skill.directory) {
            Ok(directory) => {
                Self::require_writable_skill_resources(&directory)?;
                let backup_path = Self::create_uninstall_backup(&skill)?
                    .map(|path| path.to_string_lossy().to_string());

                // 从所有应用目录删除
                for app in SkillTargetId::all() {
                    let _ = Self::remove_from_target(&directory, &app);
                }

                // 从 SSOT 删除
                let ssot_dir = Self::get_ssot_dir()?;
                let skill_path = ssot_dir.join(&directory);
                if skill_path.exists() {
                    Self::remove_skill_tree(&skill_path)?;
                }
                backup_path
            }
            Err(err) => {
                log::warn!(
                    "Skill {id} 的 directory 非法（{:?}），跳过文件清理，仅删除数据库记录: {err}",
                    skill.directory
                );
                None
            }
        };

        // 从数据库删除
        db.delete_skill(id)?;
        update::clear_after_uninstall(id)?;

        log::info!(
            "Skill {} 卸载成功{}",
            skill.name,
            backup_path
                .as_deref()
                .map(|path| format!(", backup: {path}"))
                .unwrap_or_default()
        );

        Ok(SkillUninstallResult { backup_path })
    }

    // ========== 更新检测 ==========

    /// 计算目录内容的 SHA-256 哈希
    ///
    /// 递归遍历目录下所有非隐藏文件，按相对路径字典序排列，
    /// 将 "相对路径\0内容\0" 逐文件 feed 给同一个 hasher。
    pub fn compute_dir_hash(dir: &Path) -> Result<String> {
        use sha2::{Digest, Sha256};

        let mut files: Vec<PathBuf> = Vec::new();
        Self::collect_files_for_hash(dir, dir, &mut files)?;
        files.sort();

        let mut hasher = Sha256::new();
        for file_path in &files {
            let relative = file_path.strip_prefix(dir).unwrap_or(file_path);
            let rel_str = relative.to_string_lossy().replace('\\', "/");
            hasher.update(rel_str.as_bytes());
            hasher.update(b"\0");
            let content = fs::read(file_path)
                .with_context(|| format!("读取文件失败: {}", file_path.display()))?;
            hasher.update(&content);
            hasher.update(b"\0");
        }

        Ok(format!("{:x}", hasher.finalize()))
    }

    /// 递归收集目录下所有非隐藏文件
    #[allow(clippy::only_used_in_recursion)]
    fn collect_files_for_hash(base: &Path, current: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
        let entries = fs::read_dir(current)
            .with_context(|| format!("读取目录失败: {}", current.display()))?;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                Self::collect_files_for_hash(base, &path, files)?;
            } else {
                files.push(path);
            }
        }
        Ok(())
    }

    /// 判定 check_updates 应使用的本地哈希。
    ///
    /// 次序关键：必须先确认 SSOT 目录存在，再信任数据库缓存的 content_hash。
    /// 换机恢复数据库备份后 Skill 文件不随库迁移，此时缓存哈希仍在而目录已
    /// 缺失；若先取缓存会把这类 Skill 误报成「无更新」，缺失状态被永久掩盖。
    /// 目录缺失 → 返回 None，与远端哈希必然不等，Skill 进入更新列表，
    /// update_skill 对缺失目录本就容忍（存在才删、随后整体复制），点更新即可重建。
    ///
    /// 返回 `(hash, freshly_computed)`；freshly_computed 表示哈希是现场算出的，
    /// 调用方应回填数据库缓存。
    fn local_hash_for_update_check(
        ssot_dir: &Path,
        raw_directory: &str,
        cached_hash: Option<&str>,
    ) -> Option<(String, bool)> {
        // 脏 directory 会让 compute_dir_hash 递归遍历任意目录，且哈希结果经
        // 「有无更新」的界面状态泄露少量信息；无法安全拼路径时也不能报
        // 「可更新」——update_skill 会在同一校验上硬报错，只能沿用缓存。
        let directory = match Self::require_valid_directory(raw_directory) {
            Ok(d) => d,
            Err(err) => {
                log::warn!("Skill directory 非法，跳过本地目录检查: {err}");
                return cached_hash.map(|h| (h.to_string(), false));
            }
        };

        let local_dir = ssot_dir.join(&directory);
        if !local_dir.exists() {
            return None;
        }

        if let Some(h) = cached_hash {
            return Some((h.to_string(), false));
        }

        match Self::compute_dir_hash(&local_dir) {
            Ok(h) => Some((h, true)),
            Err(_) => None,
        }
    }

    /// 检查所有已安装 Skill 的更新
    ///
    /// 仅检查有 repo_owner 的 Skill（本地 Skill 跳过），
    /// 按仓库分组下载，避免重复下载同一仓库。
    pub async fn check_updates(&self, db: &Arc<Database>) -> Result<Vec<SkillUpdateInfo>> {
        let skills = db.get_all_installed_skills()?;
        let mut updates = Vec::new();

        // 按 (owner, name, branch) 分组
        let mut repo_groups: HashMap<(String, String, String), Vec<InstalledSkill>> =
            HashMap::new();

        for skill in skills.into_values() {
            if let Some(pending) = update::pending_info(&skill)? {
                updates.push(pending);
                continue;
            }
            let (owner, name, branch) =
                match (&skill.repo_owner, &skill.repo_name, &skill.repo_branch) {
                    (Some(o), Some(n), Some(b)) => (o.clone(), n.clone(), b.clone()),
                    (Some(o), Some(n), None) => (o.clone(), n.clone(), "main".to_string()),
                    _ => continue,
                };
            repo_groups
                .entry((owner, name, branch))
                .or_default()
                .push(skill);
        }

        for ((owner, name, branch), group_skills) in &repo_groups {
            let repo = SkillRepo {
                owner: owner.clone(),
                name: name.clone(),
                branch: branch.clone(),
                enabled: true,
            };

            // 下载仓库 ZIP
            let (temp_guard, _used_branch) = match timeout(
                std::time::Duration::from_secs(60),
                self.download_repo(&repo, self.update_download_client()),
            )
            .await
            {
                Ok(Ok(result)) => result,
                Ok(Err(e)) => {
                    log::warn!("检查更新时下载 {}/{} 失败: {e}", owner, name);
                    continue;
                }
                Err(_) => {
                    log::warn!("检查更新时下载 {}/{} 超时", owner, name);
                    continue;
                }
            };
            let temp_dir = temp_guard.path();

            // 扫描仓库中的所有 Skill 目录
            let mut remote_skills: Vec<DiscoverableSkill> = Vec::new();
            let _ = self.scan_dir_recursive(temp_dir, temp_dir, &repo, &mut remote_skills);

            // Remote I/O is complete. Stabilize the local DB + SSOT while hashes
            // are read and any missing hash metadata is backfilled.
            let _state_guard = skill_state_read_guard();
            let ssot_dir = Self::get_ssot_dir()?;

            for skill in group_skills {
                let remote_match = Self::find_remote_skill_for_install(
                    &remote_skills,
                    &skill.directory,
                    skill.readme_url.as_deref(),
                );
                let remote_skill_dir = match remote_match {
                    Some(rs) => match Self::resolve_skill_source_dir(temp_dir, &rs.directory) {
                        Some(path) => path,
                        None => continue,
                    },
                    None => continue,
                };

                let remote_hash = match Self::compute_dir_hash(&remote_skill_dir) {
                    Ok(h) => h,
                    Err(e) => {
                        log::warn!("计算远程哈希失败 {}: {e}", skill.id);
                        continue;
                    }
                };

                let local_hash = match Self::local_hash_for_update_check(
                    &ssot_dir,
                    &skill.directory,
                    skill.content_hash.as_deref(),
                ) {
                    Some((h, freshly_computed)) => {
                        if freshly_computed {
                            let _ = db.update_skill_hash(&skill.id, &h, 0);
                        }
                        Some(h)
                    }
                    None => None,
                };

                if local_hash.as_deref() != Some(&remote_hash) || update::is_pending(&skill.id)? {
                    updates.push(SkillUpdateInfo {
                        id: skill.id.clone(),
                        name: skill.name.clone(),
                        current_hash: local_hash,
                        remote_hash,
                    });
                }
            }
        }

        Ok(updates)
    }

    /// 持久化更新后的 Skill 元数据，并重新读取数据库中的权威应用启用状态。
    ///
    /// 更新过程包含网络下载，期间用户可能切换启用状态或卸载 Skill。这里必须
    /// 使用只更新现有记录的 DAO，避免旧快照覆盖 `enabled_*`，也避免已卸载记录
    /// 被重新插入。
    fn persist_updated_skill_metadata(
        db: &Arc<Database>,
        updated_skill: &InstalledSkill,
    ) -> Result<InstalledSkill> {
        if !db.update_skill_metadata(updated_skill)? {
            return Err(anyhow!("Skill no longer installed: {}", updated_skill.id));
        }

        db.get_installed_skill(&updated_skill.id)?
            .ok_or_else(|| anyhow!("Skill no longer installed: {}", updated_skill.id))
    }

    /// 更新单个 Skill（重新下载并替换本地文件）
    pub async fn update_skill(&self, db: &Arc<Database>, skill_id: &str) -> Result<InstalledSkill> {
        let _update_guard = update::lock().await;
        let skill = db
            .get_installed_skill(skill_id)?
            .ok_or_else(|| anyhow!("Skill not found: {skill_id}"))?;

        // 本函数后续三种危险操作都用 directory 拼路径：备份源（把任意目录复制进
        // 备份区并在界面列出）、remove_dir_all（删任意目录）、copy_dir_recursive
        // （把远端仓库内容写到任意路径）。校验必须在这三者之前。
        Self::require_valid_directory(&skill.directory)?;
        Self::require_writable_skill_resources(&skill.directory)?;

        if let Some(updated) = update::resume(db, &skill)? {
            return Ok(updated);
        }

        let (owner, name, branch) = match (&skill.repo_owner, &skill.repo_name) {
            (Some(o), Some(n)) => (
                o.clone(),
                n.clone(),
                skill
                    .repo_branch
                    .clone()
                    .unwrap_or_else(|| "main".to_string()),
            ),
            _ => return Err(anyhow!("Cannot update local skill: {skill_id}")),
        };

        let repo = SkillRepo {
            owner: owner.clone(),
            name: name.clone(),
            branch: branch.clone(),
            enabled: true,
        };

        // 下载仓库
        let (temp_guard, used_branch) = timeout(
            std::time::Duration::from_secs(60),
            self.download_repo(&repo, self.update_download_client()),
        )
        .await
        .map_err(|_| {
            anyhow!(format_skill_error(
                "DOWNLOAD_TIMEOUT",
                &[("owner", &owner), ("name", &name), ("timeout", "60")],
                Some("checkNetwork"),
            ))
        })??;
        let temp_dir = temp_guard.path();

        // 在解压的仓库中查找 Skill 源目录
        let mut remote_skills: Vec<DiscoverableSkill> = Vec::new();
        let _ = self.scan_dir_recursive(temp_dir, temp_dir, &repo, &mut remote_skills);

        let remote_match = Self::find_remote_skill_for_install(
            &remote_skills,
            &skill.directory,
            skill.readme_url.as_deref(),
        )
        .ok_or_else(|| {
            anyhow!(format_skill_error(
                "SKILL_DIR_NOT_FOUND",
                &[("path", &skill.directory)],
                Some("checkRepoUrl"),
            ))
        })?;

        let source =
            Self::resolve_skill_source_dir(temp_dir, &remote_match.directory).ok_or_else(|| {
                let missing = temp_dir.join(&remote_match.directory).display().to_string();
                anyhow!(format_skill_error(
                    "SKILL_DIR_NOT_FOUND",
                    &[("path", &missing)],
                    Some("checkRepoUrl"),
                ))
            })?;

        let canonical_temp = temp_dir
            .canonicalize()
            .unwrap_or_else(|_| temp_dir.to_path_buf());
        let resolved_doc_path = source
            .canonicalize()
            .ok()
            .and_then(|source| Self::doc_path_for_source(&canonical_temp, &source));

        // Downloads do not mutate local state, so acquire only now and hold the
        // guard through the SSOT replacement, DB metadata update, and app sync.
        let _state_guard = skill_state_write_guard();
        let ssot_dir = Self::get_ssot_dir()?;

        // 下载和扫描期间用户可能已经卸载了该 Skill。必须在任何备份、删除或
        // 复制之前重新确认记录仍存在；否则即使最终的 metadata UPDATE 能发现
        // 缺行，这里也会先把已卸载的 SSOT 目录重新创建出来。
        let current_skill = db
            .get_installed_skill(&skill.id)?
            .ok_or_else(|| anyhow!("Skill no longer installed: {}", skill.id))?;
        if current_skill.directory != skill.directory
            || current_skill.repo_owner != skill.repo_owner
            || current_skill.repo_name != skill.repo_name
            || current_skill.repo_branch != skill.repo_branch
            || current_skill.installed_at != skill.installed_at
        {
            return Err(anyhow!("Skill changed during update: {}", skill.id));
        }
        Self::require_valid_directory(&current_skill.directory)?;
        let skill = current_skill;

        let dest = ssot_dir.join(&skill.directory);
        // Derive the desired state from the admitted download before touching
        // the installed tree. The update owner preserves its exact preimage.
        let new_hash = Some(Self::compute_dir_hash(&source)?);
        let skill_md = source.join("SKILL.md");
        let (new_name, new_description) = Self::read_skill_name_desc(&skill_md, &skill.directory);

        // 更新 readme_url
        let doc_path = Self::choose_doc_path(
            resolved_doc_path,
            skill.readme_url.as_deref(),
            &skill.directory,
        );
        let readme_url = Self::build_skill_doc_url(&owner, &name, &used_branch, &doc_path);

        let updated_metadata = InstalledSkill {
            id: skill.id.clone(),
            name: new_name,
            description: new_description,
            directory: skill.directory.clone(),
            repo_owner: skill.repo_owner.clone(),
            repo_name: skill.repo_name.clone(),
            repo_branch: Some(used_branch),
            readme_url,
            apps: skill.apps.clone(),
            installed_at: skill.installed_at,
            content_hash: new_hash,
            updated_at: chrono::Utc::now().timestamp(),
            path: None,
        };

        update::commit(db, &skill, &updated_metadata, &source, &dest)
    }

    /// 为缺少 content_hash 的已安装 Skill 补算哈希
    pub fn backfill_content_hashes(db: &Arc<Database>) -> Result<usize> {
        let _state_guard = skill_state_write_guard();
        let skills = db.get_all_installed_skills()?;
        let ssot_dir = Self::get_ssot_dir()?;
        let mut count = 0;

        for skill in skills.values() {
            if skill.content_hash.is_some() {
                continue;
            }
            let Ok(directory) = Self::require_valid_directory(&skill.directory) else {
                log::warn!("跳过非法 directory 的哈希回填: {:?}", skill.directory);
                continue;
            };
            let skill_dir = ssot_dir.join(&directory);
            if !skill_dir.exists() {
                continue;
            }
            match Self::compute_dir_hash(&skill_dir) {
                Ok(hash) => {
                    let _ = db.update_skill_hash(&skill.id, &hash, 0);
                    count += 1;
                }
                Err(e) => {
                    log::warn!("补算哈希失败 {}: {e}", skill.id);
                }
            }
        }

        if count > 0 {
            log::info!("已为 {count} 个 Skill 补算内容哈希");
        }
        Ok(count)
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

    pub fn list_backups() -> Result<Vec<SkillBackupEntry>> {
        let backup_dir = Self::get_backup_dir()?;
        let mut entries = Vec::new();

        for entry in fs::read_dir(&backup_dir)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    log::warn!("读取 Skill 备份目录项失败: {err}");
                    continue;
                }
            };
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }

            match Self::read_backup_metadata(&path) {
                Ok(metadata) => entries.push(SkillBackupEntry {
                    backup_id: entry.file_name().to_string_lossy().to_string(),
                    backup_path: path.to_string_lossy().to_string(),
                    created_at: metadata.backup_created_at,
                    skill: metadata.skill,
                }),
                Err(err) => {
                    log::warn!("解析 Skill 备份失败 {}: {err:#}", path.display());
                }
            }
        }

        entries.sort_by_key(|entry| std::cmp::Reverse(entry.created_at));
        Ok(entries)
    }

    pub fn delete_backup(backup_id: &str) -> Result<()> {
        let backup_path = Self::backup_path_for_id(backup_id)?;
        let metadata = fs::symlink_metadata(&backup_path)
            .with_context(|| format!("failed to access {}", backup_path.display()))?;

        if !metadata.is_dir() {
            return Err(anyhow!(
                "Skill backup is not a directory: {}",
                backup_path.display()
            ));
        }

        Self::remove_skill_tree(&backup_path)
            .with_context(|| format!("failed to delete {}", backup_path.display()))?;

        log::info!("Skill 备份已删除: {}", backup_path.display());
        Ok(())
    }

    pub fn restore_from_backup(
        db: &Arc<Database>,
        backup_id: &str,
        current_app: &AppType,
    ) -> Result<InstalledSkill> {
        let target = SkillTargetId::try_from(current_app)?;
        Self::restore_from_backup_for_target(db, backup_id, &target)
    }

    pub fn restore_from_backup_for_target(
        db: &Arc<Database>,
        backup_id: &str,
        current_app: &SkillTargetId,
    ) -> Result<InstalledSkill> {
        let _state_guard = skill_state_write_guard();
        let backup_path = Self::backup_path_for_id(backup_id)?;
        let metadata = Self::read_backup_metadata(&backup_path)?;
        let backup_skill_dir = backup_path.join("skill");
        if !backup_skill_dir.join("SKILL.md").exists() {
            return Err(anyhow!(
                "Skill backup is invalid or missing SKILL.md: {}",
                backup_path.display()
            ));
        }

        let existing_skills = db.get_all_installed_skills()?;
        if existing_skills.contains_key(&metadata.skill.id)
            || existing_skills.values().any(|skill| {
                skill
                    .directory
                    .eq_ignore_ascii_case(&metadata.skill.directory)
            })
        {
            return Err(anyhow!(
                "Skill already exists, please uninstall the current one first: {}",
                metadata.skill.directory
            ));
        }

        // meta.json 是文件内容（可能来自手工放置或不可信备份），directory 此前
        // 未经任何校验就直接 join——可穿越出 SSOT 目录写任意位置。必须先校验。
        let directory = Self::require_valid_directory(&metadata.skill.directory)?;

        let ssot_dir = Self::get_ssot_dir()?;
        let restore_path = ssot_dir.join(&directory);
        Self::require_writable_skill_path(&restore_path)?;
        Self::require_available_skill_projection(&directory, current_app, false)?;
        if restore_path.exists() || Self::is_symlink(&restore_path) {
            return Err(anyhow!(
                "Restore target already exists: {}",
                restore_path.display()
            ));
        }

        let mut restored_skill = metadata.skill;
        restored_skill.directory = directory;
        restored_skill.installed_at = Utc::now().timestamp();
        restored_skill.apps = SkillApps::only_target(current_app);
        restored_skill.updated_at = 0;

        Self::copy_dir_recursive(&backup_skill_dir, &restore_path)?;

        // 重新计算内容哈希
        restored_skill.content_hash = Self::compute_dir_hash(&restore_path).ok();

        if let Err(err) = db.save_skill(&restored_skill) {
            let _ = Self::remove_skill_tree(&restore_path);
            return Err(err.into());
        }

        if !restored_skill.apps.is_empty() {
            if let Err(err) =
                Self::sync_skill_projection(&restored_skill.directory, current_app, false)
            {
                let _ = db.delete_skill(&restored_skill.id);
                let _ = Self::remove_skill_tree(&restore_path);
                return Err(err);
            }
        }

        log::info!(
            "Skill {} 已从备份恢复到 {}",
            restored_skill.name,
            restore_path.display()
        );

        Ok(restored_skill)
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

    /// 扫描未管理的 Skills
    ///
    /// 扫描各应用目录，找出未被 FyAgent 管理的 Skills
    pub fn scan_unmanaged(db: &Arc<Database>) -> Result<Vec<UnmanagedSkill>> {
        let _state_guard = skill_state_read_guard();
        Self::scan_unmanaged_unlocked(db)
    }

    /// 调用方必须持有 Skills 状态读锁或写锁。
    fn scan_unmanaged_unlocked(db: &Arc<Database>) -> Result<Vec<UnmanagedSkill>> {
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

    // ========== 文件同步方法 ==========

    /// 创建符号链接（Windows/macOS）
    ///
    /// - macOS: 使用 std::os::unix::fs::symlink
    /// - Windows: 使用 std::os::windows::fs::symlink_dir
    #[cfg(target_os = "macos")]
    fn create_symlink(src: &Path, dest: &Path) -> Result<()> {
        std::os::unix::fs::symlink(src, dest)
            .with_context(|| format!("创建符号链接失败: {} -> {}", src.display(), dest.display()))
    }

    #[cfg(windows)]
    fn create_symlink(src: &Path, dest: &Path) -> Result<()> {
        std::os::windows::fs::symlink_dir(src, dest)
            .with_context(|| format!("创建符号链接失败: {} -> {}", src.display(), dest.display()))
    }

    /// Linked Skill directories are readable, but never mutation targets.
    /// Inspect lexical ancestors before resolving: canonicalize would hide a
    /// parent junction. Reuse the vendor metadata policy for Windows reparse
    /// points, including junctions that FileType::is_symlink does not identify.
    fn require_writable_skill_path(path: &Path) -> Result<()> {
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

    fn require_writable_skill_target(directory: &str, target: &SkillTargetId) -> Result<()> {
        let directory = Self::require_valid_directory(directory)?;
        Self::require_writable_skill_path(&Self::get_target_skills_dir(target)?.join(directory))
    }

    fn require_writable_skill_resources(directory: &str) -> Result<()> {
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
    fn remove_skill_tree(path: &Path) -> Result<()> {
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
    fn is_symlink(path: &Path) -> bool {
        path.symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }

    fn require_available_skill_projection(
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

    fn skill_projection_conflict(dest: &Path) -> anyhow::Error {
        anyhow!(
            "目标位置已有同名文件或目录，无法确认归属，已保留原路径：{}",
            dest.display()
        )
    }

    /// The caller must first reject linked ancestors of the target path.
    fn is_current_skill_projection_link(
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

    fn sync_skill_projection(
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
    fn remove_path(path: &Path) -> Result<()> {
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

    fn validate_sync_source_dir(source: &Path, directory: &str) -> Result<()> {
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

    fn replace_dest_with_copy(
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

    fn publish_skill_projection(staged: &Path, dest: &Path) -> Result<()> {
        pack_import::rename_new_directory(staged, dest).map_err(|err| match err.kind() {
            io::ErrorKind::AlreadyExists | io::ErrorKind::DirectoryNotEmpty => {
                Self::skill_projection_conflict(dest)
            }
            _ => anyhow!(err).context(format!("替换 Skill 目录失败：{}", dest.display())),
        })
    }

    /// Copy into Qoder/TRAE's fixed-home directories without following any
    /// source or destination indirection. The old destination is not touched
    /// until both the source's authoritative post-copy snapshot and the
    /// sibling temporary tree have been verified.
    fn replace_vendor_dest_with_copy(
        source: &Path,
        dest: &Path,
        directory: &str,
        previously_enabled: bool,
    ) -> Result<()> {
        let trusted_home = crate::config::get_home_dir();
        Self::replace_vendor_dest_with_copy_inner(
            source,
            dest,
            directory,
            &trusted_home,
            previously_enabled,
            || Ok(()),
        )
    }

    fn replace_vendor_dest_with_copy_inner<F>(
        source: &Path,
        dest: &Path,
        directory: &str,
        trusted_home: &Path,
        previously_enabled: bool,
        after_copy: F,
    ) -> Result<()>
    where
        F: FnOnce() -> Result<()>,
    {
        Self::validate_sync_source_dir(source, directory)?;
        let parent = Self::ensure_vendor_target_parent(trusted_home, dest)?;
        let parent_before = vendor_open_directory(&parent)?.1;
        let before = Self::scan_vendor_tree(source)?;
        if !before.entries.iter().any(|entry| {
            entry.relative == Path::new("SKILL.md") && entry.kind == VendorTreeEntryKind::File
        }) {
            return Err(anyhow!(
                "Skill 源目录缺少普通 SKILL.md: {}",
                source.display()
            ));
        }

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let safe_name = Self::sanitize_backup_segment(directory);
        let tmp = parent.join(format!(
            ".{safe_name}.vendor-tmp-{}-{nonce}",
            std::process::id()
        ));
        let backup = parent.join(format!(
            ".{safe_name}.vendor-old-{}-{nonce}",
            std::process::id()
        ));

        if fs::symlink_metadata(&tmp).is_ok() || fs::symlink_metadata(&backup).is_ok() {
            return Err(anyhow!("Vendor Skill 临时路径冲突"));
        }
        fs::create_dir(&tmp)
            .with_context(|| format!("创建 Vendor Skill 临时目录失败: {}", tmp.display()))?;
        let result = (|| {
            vendor_open_directory(&tmp)?;
            Self::copy_vendor_tree(source, &tmp, &before)?;
            after_copy()?;

            let source_after = Self::scan_vendor_tree(source)?;
            if source_after != before {
                return Err(anyhow!("Skill 源目录在复制期间发生变化，已拒绝替换"));
            }
            let copied = Self::scan_vendor_tree(&tmp)?;
            if !before.has_same_content(&copied) {
                return Err(anyhow!("Vendor Skill 临时副本校验失败"));
            }
            if !vendor_open_directory(&parent)?.1.same_object(parent_before) {
                return Err(anyhow!("Vendor Skill 目标目录在复制期间发生变化"));
            }

            let existing = match fs::symlink_metadata(dest) {
                Ok(metadata) => {
                    if !previously_enabled {
                        return Err(Self::skill_projection_conflict(dest));
                    }
                    vendor_validate_directory_metadata(&metadata)?;
                    Some(vendor_open_directory(dest)?.1)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            if let Some(identity) = existing {
                if !vendor_open_directory(dest)?.1.same_object(identity) {
                    return Err(anyhow!("Vendor Skill 目标目录 identity 漂移"));
                }
                fs::rename(dest, &backup)
                    .with_context(|| format!("冻结旧 Vendor Skill 目录失败: {}", dest.display()))?;
            }

            if let Err(error) = Self::publish_skill_projection(&tmp, dest) {
                if existing.is_some() {
                    let _ = pack_import::rename_new_directory(&backup, dest);
                }
                return Err(error);
            }

            let installed = Self::scan_vendor_tree(dest);
            if !matches!(installed.as_ref(), Ok(snapshot) if before.has_same_content(snapshot)) {
                let failed = parent.join(format!(
                    ".{safe_name}.vendor-failed-{}-{nonce}",
                    std::process::id()
                ));
                let _ = fs::rename(dest, &failed);
                if existing.is_some() {
                    let _ = pack_import::rename_new_directory(&backup, dest);
                }
                let _ = Self::remove_vendor_tree(&failed);
                return Err(anyhow!("Vendor Skill 安装后权威校验失败"));
            }

            if existing.is_some() {
                Self::remove_vendor_tree(&backup)?;
            }
            Ok(())
        })();

        if result.is_err() {
            let _ = Self::remove_vendor_tree(&tmp);
            if fs::symlink_metadata(&backup).is_ok() && fs::symlink_metadata(dest).is_err() {
                let _ = pack_import::rename_new_directory(&backup, dest);
            }
        }
        result
    }

    fn ensure_vendor_target_parent(trusted_home: &Path, dest: &Path) -> Result<PathBuf> {
        let parent = dest
            .parent()
            .ok_or_else(|| anyhow!("Invalid Vendor Skill destination"))?;
        let qoder = trusted_home.join(".qoderworkcn").join("skills");
        let trae = trusted_home.join(".trae-cn").join("skills");
        let workbuddy = trusted_home.join(".workbuddy").join("skills");
        if parent != qoder && parent != trae && parent != workbuddy {
            return Err(anyhow!("Vendor Skill destination is outside trusted home"));
        }

        let home_metadata = fs::symlink_metadata(trusted_home)
            .with_context(|| format!("读取 trusted home 失败: {}", trusted_home.display()))?;
        vendor_validate_directory_metadata(&home_metadata)?;
        let mut held = Vec::with_capacity(3);
        let (home_handle, home_identity) = vendor_open_directory(trusted_home)?;
        held.push((trusted_home.to_path_buf(), home_handle, home_identity));
        let mut current = trusted_home.to_path_buf();
        for component in parent
            .strip_prefix(trusted_home)
            .map_err(|_| anyhow!("Vendor Skill destination escaped trusted home"))?
            .components()
        {
            let Component::Normal(component) = component else {
                return Err(anyhow!("Invalid Vendor Skill destination component"));
            };
            current.push(component);
            match fs::symlink_metadata(&current) {
                Ok(metadata) => vendor_validate_directory_metadata(&metadata)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(&current).with_context(|| {
                        format!("创建 Vendor Skill 目标目录失败: {}", current.display())
                    })?;
                }
                Err(error) => return Err(error.into()),
            }
            let (handle, identity) = vendor_open_directory(&current)?;
            held.push((current.clone(), handle, identity));
        }
        for (path, _handle, identity) in held {
            if !vendor_open_directory(&path)?.1.same_object(identity) {
                return Err(anyhow!("Vendor Skill 目标祖先 identity 漂移"));
            }
        }
        Ok(parent.to_path_buf())
    }

    fn scan_vendor_tree(root: &Path) -> Result<VendorTreeSnapshot> {
        let mut snapshot = VendorTreeSnapshot {
            entries: Vec::new(),
            total_bytes: 0,
        };
        Self::scan_vendor_tree_recursive(root, root, 0, &mut snapshot)?;
        snapshot
            .entries
            .sort_by(|left, right| left.relative.cmp(&right.relative));
        Ok(snapshot)
    }

    fn scan_vendor_tree_recursive(
        root: &Path,
        current: &Path,
        depth: usize,
        snapshot: &mut VendorTreeSnapshot,
    ) -> Result<()> {
        if depth > MAX_VENDOR_TREE_DEPTH || snapshot.entries.len() >= MAX_ARCHIVE_ENTRIES {
            return Err(anyhow!("Vendor Skill 源树超出条目或深度上限"));
        }
        let relative = current
            .strip_prefix(root)
            .map_err(|_| anyhow!("Vendor Skill 源路径逃逸"))?
            .to_path_buf();
        Self::validate_vendor_relative_path(&relative)?;
        let metadata = fs::symlink_metadata(current)
            .with_context(|| format!("读取 Skill 条目失败: {}", current.display()))?;
        if skill_metadata_is_link(&metadata) {
            return Err(anyhow!(format_skill_error(
                "SKILL_LINK_READ_ONLY",
                &[("reason", "symlink/reparse")],
                Some("useOrdinaryDirectory"),
            )));
        }
        if metadata.is_dir() {
            vendor_validate_directory_metadata(&metadata)?;
            let (_guard_path, identity) = vendor_open_directory(current)?;
            snapshot.entries.push(VendorTreeEntry {
                relative,
                kind: VendorTreeEntryKind::Directory,
                identity,
                content_hash: None,
            });
            let mut entries = fs::read_dir(current)
                .with_context(|| format!("读取 Skill 目录失败: {}", current.display()))?
                .collect::<io::Result<Vec<_>>>()?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                Self::scan_vendor_tree_recursive(root, &entry.path(), depth + 1, snapshot)?;
            }
            if !vendor_open_directory(current)?.1.same_object(identity) {
                return Err(anyhow!("Vendor Skill 目录 identity 漂移"));
            }
            return Ok(());
        }
        if !metadata.is_file() {
            return Err(anyhow!("Vendor Skill 拒绝非普通文件条目"));
        }
        let (identity, hash) = vendor_hash_regular_file(current)?;
        snapshot.total_bytes = snapshot
            .total_bytes
            .checked_add(identity.size)
            .filter(|size| *size <= MAX_ARCHIVE_TOTAL_BYTES)
            .ok_or_else(|| anyhow!("Vendor Skill 源树超出字节上限"))?;
        snapshot.entries.push(VendorTreeEntry {
            relative,
            kind: VendorTreeEntryKind::File,
            identity,
            content_hash: Some(hash),
        });
        Ok(())
    }

    fn validate_vendor_relative_path(path: &Path) -> Result<()> {
        if path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
            || path.as_os_str().is_empty()
        {
            Ok(())
        } else {
            Err(anyhow!("Vendor Skill 条目路径逃逸"))
        }
    }

    fn copy_vendor_tree(source: &Path, temp: &Path, before: &VendorTreeSnapshot) -> Result<()> {
        for entry in &before.entries {
            if entry.relative.as_os_str().is_empty() {
                continue;
            }
            Self::validate_vendor_relative_path(&entry.relative)?;
            let source_path = source.join(&entry.relative);
            let dest_path = temp.join(&entry.relative);
            match entry.kind {
                VendorTreeEntryKind::Directory => {
                    let (_, identity) = vendor_open_directory(&source_path)?;
                    if !identity.same_object(entry.identity) {
                        return Err(anyhow!("Vendor Skill 源目录在复制前发生变化"));
                    }
                    fs::create_dir(&dest_path).with_context(|| {
                        format!("创建 Vendor Skill 子目录失败: {}", dest_path.display())
                    })?;
                    vendor_open_directory(&dest_path)?;
                }
                VendorTreeEntryKind::File => {
                    vendor_copy_regular_file(
                        &source_path,
                        &dest_path,
                        entry.identity,
                        entry.content_hash.ok_or_else(|| anyhow!("缺少文件 hash"))?,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn remove_vendor_tree(path: &Path) -> Result<()> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        vendor_validate_directory_metadata(&metadata)?;
        let (_, identity) = vendor_open_directory(path)?;
        if !vendor_open_directory(path)?.1.same_object(identity) {
            return Err(anyhow!("Vendor Skill 删除目标 identity 漂移"));
        }
        Self::remove_skill_tree(path)
            .with_context(|| format!("删除 Vendor Skill 目录失败: {}", path.display()))
    }

    fn remove_vendor_dest(trusted_home: &Path, dest: &Path) -> Result<()> {
        let parent = Self::ensure_vendor_target_parent(trusted_home, dest)?;
        let parent_identity = vendor_open_directory(&parent)?.1;
        match fs::symlink_metadata(dest) {
            Ok(metadata) => vendor_validate_directory_metadata(&metadata)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        if !vendor_open_directory(&parent)?
            .1
            .same_object(parent_identity)
        {
            return Err(anyhow!("Vendor Skill 目标祖先 identity 漂移"));
        }
        Self::remove_vendor_tree(dest)
    }

    /// 判断路径是否为指向 SSOT 目录内的符号链接。
    fn is_symlink_to_ssot(path: &Path, ssot_dir: &Path) -> bool {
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

    // ========== 发现功能（保留原有逻辑）==========

    /// 列出所有可发现的技能（从仓库获取）
    pub async fn discover_available(
        &self,
        repos: Vec<SkillRepo>,
    ) -> Result<Vec<DiscoverableSkill>> {
        let enabled_repos: Vec<SkillRepo> = repos.into_iter().filter(|repo| repo.enabled).collect();
        let fingerprint = discovery_fingerprint(&enabled_repos);
        if let Some(skills) = self.cached_discovery(&fingerprint) {
            return Ok(skills);
        }

        let skills = self.scan_enabled_repos(enabled_repos).await?;
        self.store_discovery_cache(fingerprint, skills.clone());
        Ok(skills)
    }

    async fn scan_enabled_repos(
        &self,
        enabled_repos: Vec<SkillRepo>,
    ) -> Result<Vec<DiscoverableSkill>> {
        let mut skills = Vec::new();
        let fetch_tasks = enabled_repos
            .iter()
            .map(|repo| self.fetch_repo_skills(repo));

        let results: Vec<Result<Vec<DiscoverableSkill>>> =
            futures::future::join_all(fetch_tasks).await;

        for (repo, result) in enabled_repos.into_iter().zip(results) {
            match result {
                Ok(repo_skills) => skills.extend(repo_skills),
                Err(e) => log::warn!("获取仓库 {}/{} 技能失败: {}", repo.owner, repo.name, e),
            }
        }

        Self::deduplicate_discoverable_skills(&mut skills);
        skills.sort_by_key(|skill| skill.name.to_lowercase());
        Ok(skills)
    }

    pub async fn discover_available_page(
        &self,
        repos: Vec<SkillRepo>,
        installed: &[InstalledSkill],
        request: DiscoverAvailablePageRequest<'_>,
    ) -> Result<DiscoverableSkillsPage> {
        let skills = self.discover_available(repos).await?;
        let filtered = filter_discoverable_skills(
            &skills,
            installed,
            request.query,
            request.repo,
            request.status,
        );
        Ok(paginate_discoverable_skills(
            &filtered,
            clamp_discovery_limit(request.limit),
            request.offset,
        ))
    }

    /// 列出所有技能（兼容旧 API）
    pub async fn list_skills(
        &self,
        repos: Vec<SkillRepo>,
        db: &Arc<Database>,
    ) -> Result<Vec<Skill>> {
        // 获取可发现的技能
        let discoverable = self.discover_available(repos).await?;

        // 获取已安装的技能
        let installed = db.get_all_installed_skills()?;
        let installed_dirs: HashSet<String> =
            installed.values().map(|s| s.directory.clone()).collect();

        // 转换为 Skill 格式
        let mut skills: Vec<Skill> = discoverable
            .into_iter()
            .map(|d| {
                let install_name = Path::new(&d.directory)
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| d.directory.clone());

                Skill {
                    key: d.key,
                    name: d.name,
                    description: d.description,
                    directory: d.directory,
                    readme_url: d.readme_url,
                    installed: installed_dirs.contains(&install_name),
                    repo_owner: Some(d.repo_owner),
                    repo_name: Some(d.repo_name),
                    repo_branch: Some(d.repo_branch),
                }
            })
            .collect();

        // 添加本地已安装但不在仓库中的技能
        for skill in installed.values() {
            let already_in_list = skills.iter().any(|s| {
                let s_install_name = Path::new(&s.directory)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| s.directory.clone());
                s_install_name == skill.directory
            });

            if !already_in_list {
                skills.push(Skill {
                    key: skill.id.clone(),
                    name: skill.name.clone(),
                    description: skill.description.clone().unwrap_or_default(),
                    directory: skill.directory.clone(),
                    readme_url: skill.readme_url.clone(),
                    installed: true,
                    repo_owner: skill.repo_owner.clone(),
                    repo_name: skill.repo_name.clone(),
                    repo_branch: skill.repo_branch.clone(),
                });
            }
        }

        skills.sort_by_key(|skill| skill.name.to_lowercase());

        Ok(skills)
    }

    /// 从仓库获取技能列表
    async fn fetch_repo_skills(&self, repo: &SkillRepo) -> Result<Vec<DiscoverableSkill>> {
        let (temp_guard, resolved_branch) = timeout(
            std::time::Duration::from_secs(60),
            self.download_repo(repo, None),
        )
        .await
        .map_err(|_| {
            anyhow!(format_skill_error(
                "DOWNLOAD_TIMEOUT",
                &[
                    ("owner", &repo.owner),
                    ("name", &repo.name),
                    ("timeout", "60")
                ],
                Some("checkNetwork"),
            ))
        })??;

        let mut skills = Vec::new();
        let scan_dir = temp_guard.path();
        let mut resolved_repo = repo.clone();
        resolved_repo.branch = resolved_branch;
        self.scan_dir_recursive(scan_dir, scan_dir, &resolved_repo, &mut skills)?;

        Ok(skills)
    }

    /// 递归扫描目录查找 SKILL.md
    fn scan_dir_recursive(
        &self,
        current_dir: &Path,
        base_dir: &Path,
        repo: &SkillRepo,
        skills: &mut Vec<DiscoverableSkill>,
    ) -> Result<()> {
        let skill_md = current_dir.join("SKILL.md");

        if skill_md.exists() {
            let directory = if current_dir == base_dir {
                repo.name.clone()
            } else {
                current_dir
                    .strip_prefix(base_dir)
                    .unwrap_or(current_dir)
                    .to_string_lossy()
                    .replace('\\', "/")
            };

            let doc_path = skill_md
                .strip_prefix(base_dir)
                .unwrap_or(skill_md.as_path())
                .to_string_lossy()
                .replace('\\', "/");

            if let Ok(skill) =
                self.build_skill_from_metadata(&skill_md, &directory, &doc_path, repo)
            {
                skills.push(skill);
            }

            return Ok(());
        }

        for entry in fs::read_dir(current_dir)? {
            let entry = entry?;
            let path = entry.path();

            if path.is_dir() {
                self.scan_dir_recursive(&path, base_dir, repo, skills)?;
            }
        }

        Ok(())
    }

    /// 从 SKILL.md 构建技能对象
    fn build_skill_from_metadata(
        &self,
        skill_md: &Path,
        directory: &str,
        doc_path: &str,
        repo: &SkillRepo,
    ) -> Result<DiscoverableSkill> {
        let meta = self.parse_skill_metadata(skill_md)?;

        Ok(DiscoverableSkill {
            key: format!("{}/{}:{}", repo.owner, repo.name, directory),
            name: meta.name.unwrap_or_else(|| directory.to_string()),
            description: meta.description.unwrap_or_default(),
            directory: directory.to_string(),
            readme_url: Self::build_skill_doc_url(&repo.owner, &repo.name, &repo.branch, doc_path),
            repo_owner: repo.owner.clone(),
            repo_name: repo.name.clone(),
            repo_branch: repo.branch.clone(),
        })
    }

    /// 解析技能元数据
    fn parse_skill_metadata(&self, path: &Path) -> Result<SkillMetadata> {
        Self::parse_skill_metadata_static(path)
    }

    /// 静态方法：解析技能元数据
    fn parse_skill_metadata_static(path: &Path) -> Result<SkillMetadata> {
        let content = fs::read_to_string(path)?;
        Ok(Self::parse_skill_metadata_content(&content))
    }

    fn parse_skill_metadata_content(content: &str) -> SkillMetadata {
        let content = content.trim_start_matches('\u{feff}');

        let parts: Vec<&str> = content.splitn(3, "---").collect();
        if parts.len() < 3 {
            return SkillMetadata {
                name: None,
                description: None,
            };
        }

        let front_matter = parts[1].trim();
        serde_yaml::from_str(front_matter).unwrap_or(SkillMetadata {
            name: None,
            description: None,
        })
    }

    /// 从 SKILL.md 读取名称和描述，不存在则用目录名兜底
    fn read_skill_name_desc(skill_md: &Path, fallback_name: &str) -> (String, Option<String>) {
        if skill_md.exists() {
            match Self::parse_skill_metadata_static(skill_md) {
                Ok(meta) => (
                    meta.name.unwrap_or_else(|| fallback_name.to_string()),
                    meta.description,
                ),
                Err(_) => (fallback_name.to_string(), None),
            }
        } else {
            (fallback_name.to_string(), None)
        }
    }

    /// 校验并规范化技能源路径（允许多级目录），拒绝路径穿越和绝对路径
    fn sanitize_skill_source_path(raw: &str) -> Option<PathBuf> {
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
    fn sanitize_install_name(raw: &str) -> Option<String> {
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
    fn require_valid_directory(directory: &str) -> Result<String> {
        match Self::sanitize_install_name(directory) {
            Some(normalized) if normalized == directory => Ok(normalized),
            _ => Err(anyhow!(
                "Invalid skill directory (possible path traversal): {directory:?}"
            )),
        }
    }

    /// GitHub 账号名（user / org login）。
    ///
    /// 只放行 ASCII 字母数字与 `-`。这比 GitHub 自身的规则更严，但该字段会被拼进
    /// 下载 URL，任何 `/`、`.`、`%`、`\` 都可能改写请求落点（见 validate_repo_ref）。
    fn is_valid_github_owner(owner: &str) -> bool {
        !owner.is_empty()
            && owner.len() <= 39
            && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    }

    /// GitHub 仓库名。允许 `.` `-` `_`，但整体不能是 `.` 或 `..`。
    fn is_valid_github_repo_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 100
            && name != "."
            && name != ".."
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    }

    // Empty legacy rows and the case-insensitive HEAD sentinel follow the repository default.
    fn repo_branch_or_head(branch: &str) -> &str {
        if branch.is_empty() || branch.eq_ignore_ascii_case(Self::DEFAULT_REPO_REF) {
            Self::DEFAULT_REPO_REF
        } else {
            branch
        }
    }

    /// git 分支名。
    ///
    /// 分支名合法含 `/`（`feature/x`），所以不能整体禁掉分隔符——按段做白名单。
    /// 逐段 `!starts_with('.')` 比整体 `contains("..")` 更稳：它同时挡掉 `a/./b`、
    /// `a/.../b` 这类变形。除 `git check-ref-format` 的规则外还额外禁掉 `#` 与 `%`：
    /// 前者会把 URL 后半截变成 fragment，后者可用百分号编码绕过字符检查。
    fn is_valid_git_branch(branch: &str) -> bool {
        let branch = Self::repo_branch_or_head(branch);
        if branch.len() > 255 {
            return false;
        }
        if branch.starts_with('/') || branch.ends_with('/') || branch.contains("//") {
            return false;
        }
        if branch.contains("@{") {
            return false;
        }
        // `is_ascii_control()` 的范围是 U+0000..=U+001F **加上** U+007F DELETE，
        // 所以不需要另外再点名 DEL。
        if branch
            .chars()
            .any(|c| c.is_ascii_control() || " ~^:?*[\\#%".contains(c))
        {
            return false;
        }
        branch.split('/').all(|segment| {
            !segment.is_empty()
                && !segment.starts_with('.')
                && !segment.ends_with('.')
                && !segment.ends_with(".lock")
        })
    }

    /// 校验一组仓库坐标，用于任何会被拼进 github.com URL 的地方。
    ///
    /// 动机：`download_repo` 把 owner/name/branch 直接 format 进
    /// `https://github.com/{owner}/{name}/archive/refs/heads/{branch}.zip`，而 URL
    /// 解析会消解点段——branch 写成 `../../../releases/download/v1/evil` 时，落点变成
    /// 该仓库的 **release asset**，即攻击者可上传的任意字节。归档内容一旦可控，
    /// 解压路径校验就成了唯一防线，所以这一层必须堵死。
    pub(crate) fn validate_repo_ref(owner: &str, name: &str, branch: &str) -> Result<()> {
        if !Self::is_valid_github_owner(owner) || !Self::is_valid_github_repo_name(name) {
            return Err(anyhow!(format_skill_error(
                "INVALID_REPO_REF",
                &[("owner", owner), ("name", name)],
                Some("checkRepoUrl"),
            )));
        }
        if !Self::is_valid_git_branch(branch) {
            return Err(anyhow!(format_skill_error(
                "INVALID_REPO_REF",
                &[("owner", owner), ("name", name), ("branch", branch)],
                Some("checkRepoUrl"),
            )));
        }
        Ok(())
    }

    fn repo_archive_candidates<'a>(
        owner: &str,
        name: &str,
        branch: &'a str,
    ) -> Vec<(&'a str, String)> {
        let base = format!("https://github.com/{owner}/{name}/archive");
        let branch = Self::repo_branch_or_head(branch);
        if branch == Self::DEFAULT_REPO_REF {
            // GitHub resolves HEAD even when the default is trunk and main also exists.
            return vec![(branch, format!("{base}/{branch}.zip"))];
        }

        let mut branches = vec![branch];
        for fallback in ["main", "master"] {
            if !branches.contains(&fallback) {
                branches.push(fallback);
            }
        }
        branches
            .into_iter()
            .map(|branch| (branch, format!("{base}/refs/heads/{branch}.zip")))
            .collect()
    }

    /// 出口断言：URL 拼好后再确认它确实指向预期的 github.com 路径。
    ///
    /// 这是纵深防御——即便上面的字符集校验将来漏了某种变形（百分号编码、新的
    /// 分隔符语义等），这里也能拦住落点被改写的请求。
    fn assert_github_archive_url(url: &str, owner: &str, name: &str) -> Result<()> {
        let parsed = url::Url::parse(url).map_err(|e| anyhow!("Invalid archive URL: {e}"))?;
        let expected_prefix = format!("/{owner}/{name}/archive/refs/heads/");
        if parsed.scheme() != "https"
            || parsed.host_str() != Some("github.com")
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || !(parsed.path().starts_with(&expected_prefix)
                || parsed.path() == format!("/{owner}/{name}/archive/HEAD.zip"))
        {
            return Err(anyhow!(format_skill_error(
                "INVALID_REPO_REF",
                &[("owner", owner), ("name", name)],
                Some("checkRepoUrl"),
            )));
        }
        Ok(())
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
    fn find_remote_skill_for_install<'a>(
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
    fn resolve_skill_source_dir(root: &Path, raw_directory: &str) -> Option<PathBuf> {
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
    fn doc_path_for_source(repo_root: &Path, source: &Path) -> Option<String> {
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
    fn choose_doc_path(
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

    /// 去重技能列表（基于完整 key，不同仓库的同名 skill 分开显示）
    fn deduplicate_discoverable_skills(skills: &mut Vec<DiscoverableSkill>) {
        let mut seen = HashMap::new();
        skills.retain(|skill| {
            // 使用完整 key（owner/repo:directory）作为唯一标识
            // 这样不同仓库的同名 skill 会分开显示
            let unique_key = skill.key.to_lowercase();
            if let std::collections::hash_map::Entry::Vacant(e) = seen.entry(unique_key) {
                e.insert(true);
                true
            } else {
                false
            }
        });
    }

    /// 下载仓库
    ///
    // Test-only transport injection is explicitly admitted only by update and
    // update checks; ordinary install/discovery and marketplace keep the
    // production global HTTP-client entry point.
    fn update_download_client(&self) -> Option<&reqwest::Client> {
        #[cfg(test)]
        {
            self.update_test_client.as_ref()
        }
        #[cfg(not(test))]
        {
            None
        }
    }

    /// 这里是仓库坐标进入 URL 的**唯一收敛点**——`fetch_repo_skills`、`install`、
    /// `check_updates`、`update_skill` 四条路径都经过它，而 `skill_repos` / `skills`
    /// 两张表都会被同步导入的远端快照整表覆盖，入库校验管不住它们。所以主防线放这里。
    async fn download_repo(
        &self,
        repo: &SkillRepo,
        client: Option<&reqwest::Client>,
    ) -> Result<(tempfile::TempDir, String)> {
        Self::validate_repo_ref(&repo.owner, &repo.name, &repo.branch)?;

        // 守卫全程持有，成功后连同目录一起交给调用方（见 `extract_local_zip` 的说明）。
        // 原来这里立刻 keep()，任何一步失败——下载超时、ARCHIVE_TOO_LARGE、解压出错
        // ——都会把半个解压目录永久留在磁盘上，反复触发即可持续填盘。
        let temp_root = crate::config::get_user_temp_dir();
        fs::create_dir_all(&temp_root)?;
        // Allocate our own scratch directory on the physical temp root. macOS
        // may spell it through /var; guarded copies must not receive that link
        // spelling. User-selected Skill paths still undergo lexical link checks.
        let temp_root = temp_root.canonicalize()?;
        let temp_dir = tempfile::tempdir_in(&temp_root)?;
        let temp_path = temp_dir.path().to_path_buf();

        // Exercise the real install/update flow without network access in unit tests.
        #[cfg(test)]
        if let Some(fixture) = &self.repo_fixture {
            Self::copy_dir_recursive(fixture, &temp_path)?;
            return Ok((temp_dir, repo.branch.clone()));
        }

        let mut last_error = None;
        for (branch, url) in Self::repo_archive_candidates(&repo.owner, &repo.name, &repo.branch) {
            Self::assert_github_archive_url(&url, &repo.owner, &repo.name)?;

            match self.download_and_extract(&url, &temp_path, client).await {
                Ok(_) => return Ok((temp_dir, branch.to_string())),
                Err(e) => {
                    // 每个分支各自重算预算，所以失败后必须把上一轮的残留清掉——
                    // 否则 N 个候选分支等于 N 倍的落盘量堆在同一个目录里。
                    let _ = Self::remove_skill_tree(&temp_path);
                    let _ = fs::create_dir_all(&temp_path);
                    last_error = Some(e);
                    continue;
                }
            }
        }

        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("所有分支下载失败")))
    }

    /// 下载并解压 ZIP
    async fn download_and_extract(
        &self,
        url: &str,
        dest: &Path,
        client: Option<&reqwest::Client>,
    ) -> Result<()> {
        let parsed = url::Url::parse(url).map_err(|e| anyhow!("Invalid archive URL: {e}"))?;
        let body = match client {
            Some(client) => {
                Self::download_bounded_bytes_with_client(client, parsed, Duration::from_secs(60))
                    .await?
            }
            None => Self::download_bounded_bytes(parsed, Duration::from_secs(60)).await?,
        };
        let cursor = std::io::Cursor::new(body);
        let archive = zip::ZipArchive::new(cursor)?;
        Self::extract_repo_archive(archive, dest)
    }

    /// 按实际上传字节卡住压缩体大小，不信 Content-Length。
    /// 复用 preview_fetch 的 HTTPS:443、DNS 校验（含显式 socks5://）与单跳白名单重定向。
    async fn download_bounded_bytes(url: url::Url, timeout: Duration) -> Result<Vec<u8>> {
        let (status, body) =
            preview_fetch::fetch_archive(url, MAX_ARCHIVE_DOWNLOAD_BYTES as usize, timeout)
                .await
                .map_err(|e| anyhow::anyhow!(e))?;
        if !status.is_success() {
            let status_code = status.as_u16().to_string();
            return Err(anyhow::anyhow!(format_skill_error(
                "DOWNLOAD_FAILED",
                &[("status", &status_code)],
                match status_code.as_str() {
                    "403" => Some("http403"),
                    "404" => Some("http404"),
                    "429" => Some("http429"),
                    _ => Some("checkNetwork"),
                },
            )));
        }
        Ok(body)
    }

    async fn download_bounded_bytes_with_client(
        client: &reqwest::Client,
        url: url::Url,
        timeout: Duration,
    ) -> Result<Vec<u8>> {
        let response = client.get(url).timeout(timeout).send().await?;
        if !response.status().is_success() {
            let status = response.status().as_u16().to_string();
            return Err(anyhow::anyhow!(format_skill_error(
                "DOWNLOAD_FAILED",
                &[("status", &status)],
                match status.as_str() {
                    "403" => Some("http403"),
                    "404" => Some("http404"),
                    "429" => Some("http429"),
                    _ => Some("checkNetwork"),
                },
            )));
        }

        let mut response = response;
        let mut body: Vec<u8> = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len().saturating_add(chunk.len()) as u64 > MAX_ARCHIVE_DOWNLOAD_BYTES {
                let limit_mb = (MAX_ARCHIVE_DOWNLOAD_BYTES / 1024 / 1024).to_string();
                return Err(anyhow::anyhow!(format_skill_error(
                    "ARCHIVE_TOO_LARGE",
                    &[("limit_mb", &limit_mb)],
                    Some("checkZipContent"),
                )));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    /// 按预算把单个归档条目写出，累计超限即中止。
    ///
    /// 逐块累加而非读取归档头里声明的 size：那个值由归档作者填写，压缩炸弹会撒谎。
    fn copy_entry_within_budget<R: std::io::Read, W: std::io::Write>(
        reader: &mut R,
        writer: &mut W,
        total_bytes: &mut u64,
    ) -> Result<()> {
        let mut buffer = [0u8; 16 * 1024];
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                return Ok(());
            }
            Self::charge_archive_budget(total_bytes, read as u64)?;
            writer.write_all(&buffer[..read])?;
        }
    }

    /// 把单个文件条目写到 `dest` 并计入归档预算，不足一个磁盘块的按一块补齐。
    ///
    /// 解压路径（远端归档、本地 ZIP）与 symlink 物化都经这里落盘，保证"一个文件
    /// 至少一块"的计费只有一处定义。
    fn write_file_within_budget<R: std::io::Read>(
        reader: &mut R,
        dest: &Path,
        total_bytes: &mut u64,
    ) -> Result<()> {
        let mut writer = fs::File::create(dest)?;
        let before = *total_bytes;
        Self::copy_entry_within_budget(reader, &mut writer, total_bytes)?;
        let written = total_bytes.saturating_sub(before);
        if written < FILE_ENTRY_BUDGET_COST {
            Self::charge_archive_budget(total_bytes, FILE_ENTRY_BUDGET_COST - written)?;
        }
        Ok(())
    }

    /// 读取 symlink 条目声明的目标路径。
    ///
    /// 这条分支曾是唯一一处不经预算的解压：`read_to_string` 直接把整条解压流吞进
    /// 内存，而 zip 2.4.2 的 `make_reader`（read.rs:437-449）只叠了 CRC 校验，
    /// **没有**按声明的 uncompressed_size 截断。于是一个打着 symlink 标志、
    /// deflate 后能膨胀到数 GB 的条目就是一颗内存炸弹，且预算读数全程为 0。
    ///
    /// 超长或非 UTF-8 一律返回 `None` 让调用方跳过：合法的 symlink 目标是一条
    /// 路径，这两种形状都不可能是真实数据。
    fn read_symlink_target<R: std::io::Read>(
        reader: &mut R,
        total_bytes: &mut u64,
    ) -> Result<Option<String>> {
        let mut raw = Vec::new();
        // 多读一个字节，用来区分"正好到上限"和"被截断"
        let mut limited = std::io::Read::take(reader, MAX_SYMLINK_TARGET_BYTES + 1);
        std::io::Read::read_to_end(&mut limited, &mut raw)?;
        if raw.len() as u64 > MAX_SYMLINK_TARGET_BYTES {
            return Ok(None);
        }
        Self::charge_archive_budget(total_bytes, raw.len() as u64)?;
        Ok(String::from_utf8(raw)
            .ok()
            .map(|target| target.trim().to_string()))
    }

    /// 建目录并按**实际新建的层数**计费。
    ///
    /// `create_dir_all` 会一次性把缺失的父目录全建出来，所以一个条目名
    /// `a/a/…/a/f.txt` 可以隐式造出几百层目录。只在 symlink 物化那条路径上给目录
    /// 计费是不够的：常规解压这条路上，不到 10_000 个条目照样能造出数百万目录，
    /// 而内容字节几乎为零。
    fn create_dir_all_within_budget(path: &Path, total_bytes: &mut u64) -> Result<()> {
        let missing = path.ancestors().take_while(|p| !p.exists()).count() as u64;
        if missing > 0 {
            Self::charge_archive_budget(total_bytes, missing * DIRECTORY_BUDGET_COST)?;
        }
        fs::create_dir_all(path)?;
        Ok(())
    }

    /// 归档预算的唯一扣费点。
    ///
    /// 抽出来是因为「写文件内容」不是归档能消耗的唯一资源：symlink 物化出来的
    /// 目录一个字节都不写，但每一个都要占 inode 与一个目录块，而第二遍的
    /// symlink 解析可以让目录数量按层数指数增长。只按内容字节计费时，一个全是
    /// 空目录的归档能把预算读数一直停在 0。
    fn charge_archive_budget(total_bytes: &mut u64, amount: u64) -> Result<()> {
        if total_bytes.saturating_add(amount) > MAX_ARCHIVE_TOTAL_BYTES {
            let limit_mb = (MAX_ARCHIVE_TOTAL_BYTES / 1024 / 1024).to_string();
            return Err(anyhow::anyhow!(format_skill_error(
                "ARCHIVE_TOO_LARGE",
                &[("limit_mb", &limit_mb)],
                Some("checkZipContent"),
            )));
        }
        *total_bytes += amount;
        Ok(())
    }

    /// 把 GitHub 仓库归档解压到 `dest`（剥掉归档自带的一层根目录）。
    ///
    /// 与 `download_and_extract` 分离，使 zip-slip 防护可在不联网的情况下被单测覆盖。
    fn extract_repo_archive<R: std::io::Read + std::io::Seek>(
        mut archive: zip::ZipArchive<R>,
        dest: &Path,
    ) -> Result<()> {
        let root_name = if !archive.is_empty() {
            let first_file = archive.by_index(0)?;
            let name = first_file.name();
            name.split('/').next().unwrap_or("").to_string()
        } else {
            return Err(anyhow::anyhow!(format_skill_error(
                "EMPTY_ARCHIVE",
                &[],
                Some("checkRepoUrl"),
            )));
        };

        // 归档字节完全由第三方控制（仓库可经 deeplink 添加），所以解压必须限量，
        // 否则一个几 MB 的压缩炸弹就能塞满磁盘。webdav_sync/archive.rs 早有同款
        // 双重上限，这条下载路径一直没有。
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            let count = archive.len().to_string();
            let limit = MAX_ARCHIVE_ENTRIES.to_string();
            return Err(anyhow::anyhow!(format_skill_error(
                "ARCHIVE_TOO_MANY_ENTRIES",
                &[("count", &count), ("limit", &limit)],
                Some("checkZipContent"),
            )));
        }
        let mut total_bytes: u64 = 0;

        // 第一遍：解压普通文件和目录，收集 symlink 条目
        let mut symlinks: Vec<(PathBuf, String)> = Vec::new();

        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            // 第一道：enclosed_name() 拒绝绝对路径、盘符前缀，以及净深度为负
            // （即逃出归档自身根目录）的条目。skill 仓库可由 deeplink 添加，
            // 压缩包内容属第三方可控输入。
            let Some(safe_path) = file.enclosed_name() else {
                log::warn!("跳过不安全的压缩包条目: {}", file.name());
                continue;
            };

            // GitHub 归档统一带一层 `<repo>-<branch>/` 根目录，需剥掉后再落盘。
            let Ok(relative_path) = safe_path.strip_prefix(&root_name) else {
                continue;
            };

            // 第二道：enclosed_name() 的保证是相对**归档根**的，且它不规范化路径
            // ——`..` 会原样留在返回值里。上面剥掉 root_name 等于花掉一级深度预算，
            // 于是 `repo-main/../evil` 这类条目仍能落到 dest 之外（macOS 逃一层；
            // Windows 上 root_name 可含反斜杠而被当作多段，逃逸深度随之放大）。
            // 因此 join 之前必须对**实际使用的相对路径**再验一次。
            if relative_path
                .components()
                .any(|c| matches!(c, Component::ParentDir))
            {
                log::warn!("跳过越界的压缩包条目: {}", file.name());
                continue;
            }

            if relative_path.as_os_str().is_empty() {
                continue;
            }

            let outpath = dest.join(relative_path);

            if file.is_symlink() {
                let Some(target) = Self::read_symlink_target(&mut file, &mut total_bytes)? else {
                    log::warn!("跳过目标不合法的 symlink 条目: {}", file.name());
                    continue;
                };
                symlinks.push((outpath, target));
            } else if file.is_dir() {
                Self::create_dir_all_within_budget(&outpath, &mut total_bytes)?;
            } else {
                if let Some(parent) = outpath.parent() {
                    Self::create_dir_all_within_budget(parent, &mut total_bytes)?;
                }
                // 按实际写入的字节累计，而不是信任归档头里声明的 size——
                // 压缩炸弹的声明值可以是假的。
                Self::write_file_within_budget(&mut file, &outpath, &mut total_bytes)?;
            }
        }

        // 第二遍：解析 symlink，将目标内容复制到 symlink 位置
        Self::resolve_symlinks_in_dir(dest, &symlinks, &mut total_bytes)?;

        Ok(())
    }

    /// 与 `copy_dir_recursive` 同语义，但把写出的字节计入归档总预算。
    /// 仅用于解压期间物化 symlink——常规的目录复制（安装、备份、迁移）不该受
    /// 归档预算约束，所以两个函数刻意不合并。
    fn copy_dir_within_budget(src: &Path, dest: &Path, total_bytes: &mut u64) -> Result<()> {
        Self::create_dir_all_within_budget(dest, total_bytes)?;

        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let path = entry.path();
            let dest_path = dest.join(entry.file_name());

            if path.is_dir() {
                Self::copy_dir_within_budget(&path, &dest_path, total_bytes)?;
            } else {
                Self::copy_file_within_budget(&path, &dest_path, total_bytes)?;
            }
        }

        Ok(())
    }

    /// 复制单个文件并计入归档总预算，复用 `write_file_within_budget` 以保证
    /// 上限、最小计费与报错文案只有一处定义。
    fn copy_file_within_budget(src: &Path, dest: &Path, total_bytes: &mut u64) -> Result<()> {
        let mut reader = fs::File::open(src)?;
        Self::write_file_within_budget(&mut reader, dest, total_bytes)
    }

    /// 递归复制目录
    fn copy_dir_recursive(src: &Path, dest: &Path) -> Result<()> {
        Self::require_writable_skill_path(dest)?;
        // Resolve only the read source, so a linked parent can be imported to
        // ordinary managed storage. Internal links remain rejected by the
        // existing bounded scanner and guarded copy implementation.
        let source = src.canonicalize()?;
        let before = Self::scan_vendor_tree(&source)?;
        fs::create_dir_all(dest)?;
        Self::require_writable_skill_path(dest)?;
        Self::copy_vendor_tree(&source, dest, &before)
    }

    fn resolve_uninstall_backup_source(skill: &InstalledSkill) -> Result<Option<PathBuf>> {
        // 返回值会被整目录复制进 ~/.fyagent/skill-backups/ 并由 get_skill_backups
        // 在界面上列出——脏 directory 在这里等于任意文件读取 + 外泄通道。
        let directory = Self::require_valid_directory(&skill.directory)?;

        let ssot_path = Self::get_ssot_dir()?.join(&directory);
        if ssot_path.is_dir() {
            return Ok(Some(ssot_path));
        }

        for app in SkillTargetId::all() {
            let app_dir = match Self::get_target_skills_dir(&app) {
                Ok(dir) => dir,
                Err(_) => continue,
            };
            let candidate = app_dir.join(&directory);
            if candidate.is_dir() {
                return Ok(Some(candidate));
            }
        }

        Ok(None)
    }

    fn sanitize_backup_segment(segment: &str) -> String {
        let sanitized = segment
            .chars()
            .map(|c| match c {
                'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => c,
                _ => '-',
            })
            .collect::<String>()
            .trim_matches('-')
            .to_string();

        if sanitized.is_empty() {
            "skill".to_string()
        } else {
            sanitized
        }
    }

    fn cleanup_old_skill_backups(dir: &Path) -> Result<()> {
        let mut entries = fs::read_dir(dir)?
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let metadata = entry.metadata().ok()?;
                if !metadata.is_dir() {
                    return None;
                }
                Some((entry.path(), metadata.modified().ok()))
            })
            .collect::<Vec<_>>();

        if entries.len() <= SKILL_BACKUP_RETAIN_COUNT {
            return Ok(());
        }

        entries.sort_by_key(|(_, modified)| *modified);
        let remove_count = entries.len().saturating_sub(SKILL_BACKUP_RETAIN_COUNT);

        for (path, _) in entries.into_iter().take(remove_count) {
            if update::backup_is_pending(&path)? {
                continue;
            }
            Self::remove_skill_tree(&path)?;
        }

        Ok(())
    }

    fn backup_path_for_id(backup_id: &str) -> Result<PathBuf> {
        if backup_id.contains("..")
            || backup_id.contains('/')
            || backup_id.contains('\\')
            || backup_id.trim().is_empty()
        {
            return Err(anyhow!("Invalid backup id: {backup_id}"));
        }

        Ok(Self::get_backup_dir()?.join(backup_id))
    }

    fn read_backup_metadata(backup_path: &Path) -> Result<SkillBackupMetadata> {
        let metadata_path = backup_path.join("meta.json");
        let content = fs::read_to_string(&metadata_path)
            .with_context(|| format!("failed to read {}", metadata_path.display()))?;
        serde_json::from_str(&content)
            .with_context(|| format!("failed to parse {}", metadata_path.display()))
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

    /// 解析 ZIP 中的符号链接：将目标内容复制到 symlink 位置
    ///
    /// GitHub ZIP 归档保留了 symlink 元数据，解压时可通过 `is_symlink()` 检测。
    /// 此方法将 symlink 解析为实际文件/目录内容（而非创建真实 symlink），
    /// 以确保跨平台兼容且 skill 内容自包含。
    fn resolve_symlinks_in_dir(
        base_dir: &Path,
        symlinks: &[(PathBuf, String)],
        total_bytes: &mut u64,
    ) -> Result<()> {
        // 规范化 base_dir（macOS 上 /tmp → /private/tmp，需保持一致）
        let canonical_base = base_dir
            .canonicalize()
            .unwrap_or_else(|_| base_dir.to_path_buf());

        for (link_path, target) in symlinks {
            // 计算 symlink 的父目录，然后拼接目标的相对路径
            let parent = link_path.parent().unwrap_or(base_dir);
            let resolved = parent.join(target);

            // 规范化路径（解析 .. 等）
            let resolved = match resolved.canonicalize() {
                Ok(p) => p,
                Err(_) => {
                    log::warn!(
                        "Symlink 目标不存在，跳过: {} -> {}",
                        link_path.display(),
                        target
                    );
                    continue;
                }
            };

            // 安全检查一：确保目标在 base_dir 内（防止路径穿越）
            if !resolved.starts_with(&canonical_base) {
                log::warn!(
                    "Symlink 目标超出仓库范围，跳过: {} -> {}",
                    link_path.display(),
                    resolved.display()
                );
                continue;
            }

            // 安全检查二：目标不能包含 link 自身。上面那条防的是「跑出 base」，
            // 防不住「套进自己」——`dir/link -> ..` 解析后正是 base 本身，完全
            // 合规，随后递归复制会把归档根复制进自己的子目录；每递归一层都重新
            // 看到刚落盘的副本，目录树逐层膨胀直到 PATH_MAX 才失败。
            //
            // 比较必须在**规范形式**上做：`enclosed_name()` 不规范化路径，只保证
            // 净深度非负，所以 link_path 里可能带着未消解的 `..`（`e/../d/self`）。
            // 拿它按字面跟 canonicalize 过的 resolved 比组件，第一段就会错开
            // （`e` vs `d`），检查形同虚设。link_path 自身此刻尚未落盘，但它的父
            // 目录一定存在——`resolved` 能 canonicalize 成功就蕴含了这一点。
            let canonical_link = match parent.canonicalize() {
                Ok(canonical_parent) => match link_path.file_name() {
                    Some(name) => canonical_parent.join(name),
                    None => canonical_parent,
                },
                // 父目录都不存在时退回字面形式：此时 resolved 多半也解析不出来，
                // 上面就已经 continue 了；留着只是不让守卫在意外形状上 panic。
                Err(_) => match link_path.strip_prefix(base_dir) {
                    Ok(relative) => canonical_base.join(relative),
                    Err(_) => link_path.clone(),
                },
            };
            if canonical_link.starts_with(&resolved) {
                log::warn!(
                    "Symlink 目标包含链接自身，跳过（会导致递归自复制）: {} -> {}",
                    link_path.display(),
                    resolved.display()
                );
                continue;
            }

            // 复制目标内容到 symlink 位置。必须与解压循环共用同一个字节预算：
            // 物化走的是这条独立路径，不计费的话「一个大文件 + N 个指向它的
            // symlink」能写下 N 倍字节，而 MAX_ARCHIVE_TOTAL_BYTES 全程显示合规。
            if resolved.is_dir() {
                Self::copy_dir_within_budget(&resolved, link_path, total_bytes)?;
            } else if resolved.is_file() {
                if let Some(parent) = link_path.parent() {
                    Self::create_dir_all_within_budget(parent, total_bytes)?;
                }
                Self::copy_file_within_budget(&resolved, link_path, total_bytes)?;
            }
        }
        Ok(())
    }

    // ========== 从 ZIP 文件安装 ==========

    /// 从本地 ZIP 文件安装 Skills
    ///
    /// 流程：
    /// 1. 解压 ZIP 到临时目录
    /// 2. 扫描目录查找包含 SKILL.md 的技能
    /// 3. 复制到 SSOT 并保存到数据库
    /// 4. 同步到当前应用目录
    pub fn install_from_zip(
        db: &Arc<Database>,
        zip_path: &Path,
        current_app: &SkillTargetId,
    ) -> Result<Vec<SkillInstallReceipt>> {
        Self::install_from_zip_with_provenance(db, zip_path, current_app, None)
    }

    fn install_from_zip_with_provenance(
        db: &Arc<Database>,
        zip_path: &Path,
        current_app: &SkillTargetId,
        provenance: Option<&ZipInstallProvenance>,
    ) -> Result<Vec<SkillInstallReceipt>> {
        Self::require_writable_skill_path(&Self::get_ssot_dir()?)?;
        Self::require_writable_skill_path(&Self::get_target_skills_dir(current_app)?)?;
        // 解压到临时目录
        let temp_guard = Self::extract_local_zip(zip_path)?;
        let temp_dir = temp_guard.path();

        // 扫描所有包含 SKILL.md 的目录
        let skill_dirs = Self::scan_skills_in_dir(temp_dir)?;

        if skill_dirs.is_empty() {
            return Err(anyhow!(format_skill_error(
                "NO_SKILLS_IN_ZIP",
                &[],
                Some("checkZipContent"),
            )));
        }

        let _state_guard = skill_state_write_guard();
        let ssot_dir = Self::get_ssot_dir()?;
        let mut installed = Vec::new();
        let existing_skills = db.get_all_installed_skills()?;
        let mut occupied_dirs: std::collections::HashSet<String> = existing_skills
            .values()
            .map(|s| s.directory.to_lowercase())
            .collect();
        let mut occupied_ids: std::collections::HashSet<String> =
            existing_skills.keys().cloned().collect();
        let is_multi_skill = skill_dirs.len() > 1;
        let zip_stem = zip_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string());

        for skill_dir in skill_dirs {
            // 解析元数据（提前解析，用于确定安装名）
            let skill_md = skill_dir.join("SKILL.md");
            let meta = if skill_md.exists() {
                Self::parse_skill_metadata_static(&skill_md).ok()
            } else {
                None
            };

            // 获取目录名称作为安装名
            // 当 SKILL.md 在 ZIP 根目录时，skill_dir == temp_dir，
            // file_name() 会返回临时目录名（如 .tmpDZKGpF），需要回退到其他来源
            let install_name = {
                let dir_name = skill_dir
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();

                if skill_dir.as_path() == temp_dir
                    || dir_name.is_empty()
                    || dir_name.starts_with('.')
                {
                    // SKILL.md 在根目录：优先用元数据 name，其次 provenance fallback_name（如 slug），否则用 ZIP 文件名
                    meta.as_ref()
                        .and_then(|m| m.name.as_deref())
                        .and_then(Self::sanitize_install_name)
                        .or_else(|| {
                            provenance
                                .and_then(|p| p.fallback_name.as_deref())
                                .and_then(Self::sanitize_install_name)
                        })
                        .or_else(|| zip_stem.as_deref().and_then(Self::sanitize_install_name))
                } else {
                    Self::sanitize_install_name(&dir_name)
                }
            };
            let install_name = match install_name {
                Some(name) => Self::require_valid_directory(&name)?,
                None => {
                    return Err(anyhow!(format_skill_error(
                        "INVALID_SKILL_DIRECTORY",
                        &[("zip", &zip_path.display().to_string())],
                        Some("checkZipContent"),
                    )));
                }
            };

            // 检查是否已有同名 directory 的 skill（大小写无关，且在循环内实时更新）
            let normalized_dir_key = install_name.to_lowercase();
            if occupied_dirs.contains(&normalized_dir_key) {
                log::warn!(
                    "Skill directory '{}' already exists, skipping",
                    install_name
                );
                continue;
            }

            let skill_id = match provenance {
                Some(source) if is_multi_skill => format!("{}:{install_name}", source.id),
                Some(source) => source.id.clone(),
                None => format!("local:{install_name}"),
            };
            if occupied_ids.contains(&skill_id) {
                return Err(anyhow!(
                    "Skill ID '{}' already exists; refusing to overwrite existing record",
                    skill_id
                ));
            }

            let (name, description) = match meta {
                Some(m) => (
                    m.name.unwrap_or_else(|| install_name.clone()),
                    m.description,
                ),
                None => (install_name.clone(), None),
            };

            Self::require_available_skill_projection(&install_name, current_app, false)?;

            // 复制到 SSOT：绝不覆盖或删除磁盘上已存在的未受管目录或悬空符号链接
            let dest = ssot_dir.join(&install_name);
            Self::require_writable_skill_path(&dest)?;
            match fs::symlink_metadata(&dest) {
                Ok(_) => {
                    return Err(anyhow!(
                        "Skill directory '{}' already exists on disk and is not managed; refusing to overwrite",
                        install_name
                    ));
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
            Self::copy_dir_recursive(&skill_dir, &dest)?;

            // 计算内容哈希
            let content_hash = Self::compute_dir_hash(&dest).ok();

            // 创建 InstalledSkill 记录
            let skill = InstalledSkill {
                id: skill_id,
                name,
                description,
                directory: install_name.clone(),
                repo_owner: provenance.map(|source| source.repo_owner.clone()),
                repo_name: provenance.map(|source| source.repo_name.clone()),
                repo_branch: provenance.map(|source| source.repo_branch.clone()),
                readme_url: provenance.and_then(|source| source.readme_url.clone()),
                apps: SkillApps::only_target(current_app),
                installed_at: chrono::Utc::now().timestamp(),
                content_hash,
                updated_at: 0,
                path: None,
            };

            // 保存到数据库
            let before = SkillInstallReceipt::capture(&skill);
            if let Err(err) = db.save_skill(&skill) {
                let _ = Self::remove_skill_tree(&dest);
                return Err(err.into());
            }

            // 同步到当前应用目录
            if let Err(err) = Self::sync_skill_projection(&install_name, current_app, false) {
                let _ = db.delete_skill(&skill.id);
                let _ = Self::remove_skill_tree(&dest);
                return Err(err);
            }

            occupied_dirs.insert(normalized_dir_key);
            occupied_ids.insert(skill.id.clone());

            log::info!(
                "Skill {} installed from ZIP, enabled for {:?}",
                skill.name,
                current_app
            );
            installed.push(SkillInstallReceipt::verified(skill, before));
        }

        Ok(installed)
    }

    /// 解压本地 ZIP 文件到临时目录
    ///
    /// 返回 `TempDir` 而不是 `PathBuf`：调用方在解压之后还有扫描、复制、写库、
    /// 同步等一长串 `?`，任何一处提前返回都会把最多 512 MiB 的临时内容永久留在
    /// 磁盘上。守卫交给调用方持有，清理就变成作用域结束时自动发生，不再依赖每条
    /// 出口都记得手写 `remove_dir_all`（实测漏了不止一条）。
    fn extract_local_zip(zip_path: &Path) -> Result<tempfile::TempDir> {
        let temp_root = crate::config::get_user_temp_dir();
        fs::create_dir_all(&temp_root)?;
        Self::extract_local_zip_in(zip_path, &temp_root)
    }

    /// 与 [`Self::extract_local_zip`] 相同，但临时目录的落点由调用方指定。
    /// 测试用它把解压根钉在私有目录里，而不是劫持进程级 `TMPDIR`——后者会把
    /// 并发测试的临时目录一起吸进被观测目录，"目录必须为空"的断言就会随机失败。
    fn extract_local_zip_in(zip_path: &Path, base_dir: &Path) -> Result<tempfile::TempDir> {
        let file = fs::File::open(zip_path)
            .with_context(|| format!("Failed to open ZIP file: {}", zip_path.display()))?;

        let mut archive = zip::ZipArchive::new(file)
            .with_context(|| format!("Failed to read ZIP file: {}", zip_path.display()))?;

        if archive.is_empty() {
            return Err(anyhow!(format_skill_error(
                "EMPTY_ARCHIVE",
                &[],
                Some("checkZipContent"),
            )));
        }

        // 与远端归档同一套上限。本地 ZIP 是用户自选文件（信任度更高），但"用户
        // 被诱导打开一个压缩炸弹"仍是常见路径，且两条解压路径共用同一个物化器。
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            let count = archive.len().to_string();
            let limit = MAX_ARCHIVE_ENTRIES.to_string();
            return Err(anyhow!(format_skill_error(
                "ARCHIVE_TOO_MANY_ENTRIES",
                &[("count", &count), ("limit", &limit)],
                Some("checkZipContent"),
            )));
        }

        // 守卫持有到解压全部成功为止：中途任何 `?` 都会让它清掉半成品目录。
        // 原来在这里就 keep()，超限或解压出错都会留下永久残留。
        let temp_dir = tempfile::tempdir_in(base_dir)?;
        let temp_path = temp_dir.path().to_path_buf();

        let mut symlinks: Vec<(PathBuf, String)> = Vec::new();
        let mut total_bytes: u64 = 0;

        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            let file_path = match file.enclosed_name() {
                Some(path) => path.to_owned(),
                None => continue,
            };

            // `enclosed_name()` 只保证净深度非负，**不消解** `..`。这里没有
            // `strip_prefix` 吃掉深度预算，所以逃不出 temp_path；但留着未消解的
            // 路径会让后面的 symlink 自包含检查失去可比性（`e/../d/self` 与 `d`
            // 逐组件比在第一段就错开）。在入口就把它们挡掉，保证落进 symlinks
            // 表里的路径都是规范形状。
            if file_path
                .components()
                .any(|c| matches!(c, Component::ParentDir))
            {
                log::warn!("跳过越界的压缩包条目: {}", file.name());
                continue;
            }

            let outpath = temp_path.join(&file_path);

            if file.is_symlink() {
                let Some(target) = Self::read_symlink_target(&mut file, &mut total_bytes)? else {
                    log::warn!("跳过目标不合法的 symlink 条目: {}", file.name());
                    continue;
                };
                symlinks.push((outpath, target));
            } else if file.is_dir() {
                Self::create_dir_all_within_budget(&outpath, &mut total_bytes)?;
            } else {
                if let Some(parent) = outpath.parent() {
                    Self::create_dir_all_within_budget(parent, &mut total_bytes)?;
                }
                Self::write_file_within_budget(&mut file, &outpath, &mut total_bytes)?;
            }
        }

        // 解析 symlink
        Self::resolve_symlinks_in_dir(&temp_path, &symlinks, &mut total_bytes)?;

        Ok(temp_dir)
    }

    /// 递归扫描目录查找包含 SKILL.md 的技能目录
    fn scan_skills_in_dir(dir: &Path) -> Result<Vec<PathBuf>> {
        let mut skill_dirs = Vec::new();
        Self::scan_skills_recursive(dir, &mut skill_dirs)?;
        Ok(skill_dirs)
    }

    /// 递归扫描辅助函数
    fn scan_skills_recursive(current: &Path, results: &mut Vec<PathBuf>) -> Result<()> {
        // 检查当前目录是否包含 SKILL.md
        let skill_md = current.join("SKILL.md");
        if skill_md.exists() {
            results.push(current.to_path_buf());
            // 找到后不再递归子目录（一个 skill 目录）
            return Ok(());
        }

        // 递归子目录
        if let Ok(entries) = fs::read_dir(current) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    // 跳过未列入白名单的隐藏目录；受控容器（如 .curated）与 preview_repository 对齐。
                    let dir_name = entry.file_name().to_string_lossy().to_string();
                    if dir_name.starts_with('.')
                        && !preview_repository::is_allowed_skill_dot_dir(&dir_name)
                    {
                        continue;
                    }
                    Self::scan_skills_recursive(&path, results)?;
                }
            }
        }

        Ok(())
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

fn vendor_validate_directory_metadata(metadata: &fs::Metadata) -> Result<()> {
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(anyhow!("Vendor Skill 拒绝 linked/reparse 目录"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        let unsafe_attributes = FILE_ATTRIBUTE_REPARSE_POINT.0
            | FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
        if metadata.file_attributes() & unsafe_attributes != 0 {
            return Err(anyhow!("Vendor Skill 拒绝 reparse/offline 目录"));
        }
    }
    Ok(())
}

fn vendor_validate_regular_metadata(metadata: &fs::Metadata) -> Result<()> {
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(anyhow!("Vendor Skill 拒绝非普通文件"));
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(anyhow!("Vendor Skill 拒绝 hardlink 文件"));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        let unsafe_attributes = FILE_ATTRIBUTE_REPARSE_POINT.0
            | FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
        if metadata.file_attributes() & unsafe_attributes != 0 {
            return Err(anyhow!("Vendor Skill 拒绝 reparse/offline 文件"));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn vendor_identity(file: &fs::File, directory: bool) -> Result<VendorObjectIdentity> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
    };
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut information) }
        .map_err(|_| anyhow!("Vendor Skill 无法读取 object identity"))?;
    if !directory && information.nNumberOfLinks != 1 {
        return Err(anyhow!("Vendor Skill 拒绝 hardlink 文件"));
    }
    Ok(VendorObjectIdentity {
        volume: u64::from(information.dwVolumeSerialNumber),
        file_id: (u64::from(information.nFileIndexHigh) << 32)
            | u64::from(information.nFileIndexLow),
        size: if directory {
            0
        } else {
            (u64::from(information.nFileSizeHigh) << 32) | u64::from(information.nFileSizeLow)
        },
        changed_at: (u64::from(information.ftLastWriteTime.dwHighDateTime) << 32)
            | u64::from(information.ftLastWriteTime.dwLowDateTime),
    })
}

#[cfg(target_os = "macos")]
fn vendor_identity(file: &fs::File, directory: bool) -> Result<VendorObjectIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    if directory {
        vendor_validate_directory_metadata(&metadata)?;
    } else {
        vendor_validate_regular_metadata(&metadata)?;
    }
    Ok(VendorObjectIdentity {
        volume: metadata.dev(),
        file_id: metadata.ino(),
        size: if directory { 0 } else { metadata.size() },
        changed_at: (metadata.mtime() as u64).wrapping_mul(1_000_000_000)
            ^ metadata.mtime_nsec() as u64,
    })
}

#[cfg(windows)]
fn vendor_open_directory(path: &Path) -> Result<(fs::File, VendorObjectIdentity)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let file = fs::OpenOptions::new()
        .access_mode((FILE_GENERIC_READ | FILE_READ_ATTRIBUTES).0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
        .open(path)
        .with_context(|| format!("安全打开 Vendor Skill 目录失败: {}", path.display()))?;
    vendor_validate_directory_metadata(&file.metadata()?)?;
    let identity = vendor_identity(&file, true)?;
    Ok((file, identity))
}

#[cfg(target_os = "macos")]
fn vendor_open_directory(path: &Path) -> Result<(fs::File, VendorObjectIdentity)> {
    use std::os::unix::fs::OpenOptionsExt;
    const O_NOFOLLOW: i32 = 0x0000_0100;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("安全打开 Vendor Skill 目录失败: {}", path.display()))?;
    vendor_validate_directory_metadata(&file.metadata()?)?;
    let identity = vendor_identity(&file, true)?;
    Ok((file, identity))
}

#[cfg(windows)]
fn vendor_open_regular_file(path: &Path) -> Result<(fs::File, VendorObjectIdentity)> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_READ,
    };
    let file = fs::OpenOptions::new()
        .access_mode(FILE_GENERIC_READ.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .with_context(|| format!("安全打开 Vendor Skill 文件失败: {}", path.display()))?;
    vendor_validate_regular_metadata(&file.metadata()?)?;
    let identity = vendor_identity(&file, false)?;
    Ok((file, identity))
}

#[cfg(target_os = "macos")]
fn vendor_open_regular_file(path: &Path) -> Result<(fs::File, VendorObjectIdentity)> {
    use std::os::unix::fs::OpenOptionsExt;
    const O_NOFOLLOW: i32 = 0x0000_0100;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("安全打开 Vendor Skill 文件失败: {}", path.display()))?;
    vendor_validate_regular_metadata(&file.metadata()?)?;
    let identity = vendor_identity(&file, false)?;
    Ok((file, identity))
}

fn vendor_hash_regular_file(path: &Path) -> Result<(VendorObjectIdentity, [u8; 32])> {
    use sha2::{Digest, Sha256};
    let (mut file, identity) = vendor_open_regular_file(path)?;
    if identity.size > MAX_ARCHIVE_TOTAL_BYTES {
        return Err(anyhow!("Vendor Skill 文件超出字节上限"));
    }
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .filter(|size| *size <= identity.size && *size <= MAX_ARCHIVE_TOTAL_BYTES)
            .ok_or_else(|| anyhow!("Vendor Skill 文件在读取期间增长"))?;
        hasher.update(&buffer[..read]);
    }
    if total != identity.size || vendor_identity(&file, false)? != identity {
        return Err(anyhow!("Vendor Skill 文件在读取期间发生变化"));
    }
    Ok((identity, hasher.finalize().into()))
}

fn vendor_copy_regular_file(
    source: &Path,
    dest: &Path,
    expected_identity: VendorObjectIdentity,
    expected_hash: [u8; 32],
) -> Result<()> {
    use sha2::{Digest, Sha256};
    let (mut input, identity) = vendor_open_regular_file(source)?;
    if identity != expected_identity {
        return Err(anyhow!("Vendor Skill 源文件在复制前发生变化"));
    }
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .with_context(|| format!("创建 Vendor Skill 文件失败: {}", dest.display()))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total = total
            .checked_add(read as u64)
            .filter(|size| *size <= expected_identity.size)
            .ok_or_else(|| anyhow!("Vendor Skill 源文件在复制期间增长"))?;
        output.write_all(&buffer[..read])?;
        hasher.update(&buffer[..read]);
    }
    output.flush()?;
    output.sync_all()?;
    if total != expected_identity.size
        || vendor_identity(&input, false)? != expected_identity
        || <[u8; 32]>::from(hasher.finalize()) != expected_hash
    {
        return Err(anyhow!("Vendor Skill 源文件在复制期间发生变化"));
    }
    Ok(())
}

/// 首次启动迁移：扫描应用目录，重建数据库
pub fn migrate_skills_to_ssot(db: &Arc<Database>) -> Result<usize> {
    migration::migrate_skills_to_ssot(db)
}

#[cfg(test)]
#[path = "skill/linked_paths_tests.rs"]
mod linked_paths_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use tempfile::tempdir;

    // macOS /var is a system symlink, not a linked Skill under test.
    #[cfg(target_os = "macos")]
    fn tempdir() -> io::Result<tempfile::TempDir> {
        tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)
    }

    #[test]
    #[serial_test::serial]
    fn skill_state_lock_allows_snapshots_but_excludes_writers() {
        let first_reader = skill_state_read_guard();
        let second_reader = skill_state_read_guard();
        assert!(skill_state_lock().try_write().is_err());
        drop(second_reader);
        drop(first_reader);
        assert!(skill_state_lock().try_write().is_ok());
    }

    // 在恢复持写锁期间调用公共操作；先释放父线程锁，再处理 worker 的结果。
    // 自锁线程无法安全终止，超时必须中止测试二进制，避免污染后续测试。
    fn assert_skill_operation_waits_for_restore(operation: impl FnOnce() + Send + 'static) {
        use std::sync::mpsc;
        use std::time::Duration;

        let guard = skill_state_write_guard();
        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = started_tx.send(());
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation));
            let _ = done_tx.send(result);
        });
        let started = started_rx.recv_timeout(Duration::from_secs(5));
        let early_result = done_rx.recv_timeout(Duration::from_millis(100));
        let blocked = matches!(early_result, Err(mpsc::RecvTimeoutError::Timeout));
        drop(guard);
        let result = match early_result {
            Err(mpsc::RecvTimeoutError::Timeout) => done_rx.recv_timeout(Duration::from_secs(5)),
            result => result,
        };
        if matches!(result, Err(mpsc::RecvTimeoutError::Timeout)) {
            eprintln!("Skills 操作在恢复锁释放后仍未完成；可能存在锁重入，中止测试进程");
            std::process::abort();
        }
        worker.join().unwrap();
        started.unwrap();
        assert!(blocked, "Skills operation bypassed the state lock");
        if let Err(panic) = result.unwrap() {
            std::panic::resume_unwind(panic);
        }
    }

    #[test]
    #[serial_test::serial]
    fn skill_restore_wait_helper_propagates_worker_panic_after_unlocking() {
        let result = std::panic::catch_unwind(|| {
            assert_skill_operation_waits_for_restore(|| {
                drop(skill_state_write_guard());
                panic!("被测操作失败");
            });
        });
        let panic = result.expect_err("必须传播 worker 的原始 panic");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"被测操作失败"));
        assert!(skill_state_lock().try_write().is_ok());
    }

    #[test]
    #[serial_test::serial]
    fn skill_restore_wait_helper_rejects_operations_that_bypass_the_lock() {
        let result = std::panic::catch_unwind(|| {
            assert_skill_operation_waits_for_restore(|| {});
        });
        assert!(result.is_err());
        assert!(skill_state_lock().try_write().is_ok());
    }

    #[test]
    #[serial_test::serial]
    fn skill_public_operations_wait_for_cloud_restore() {
        let home = tempdir().expect("home");
        let _home = TestHomeGuard::set(home.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().expect("db"));

        let toggle_db = db.clone();
        assert_skill_operation_waits_for_restore(move || {
            assert!(SkillService::toggle_target(
                &toggle_db,
                "missing",
                &SkillTargetId::WorkBuddy,
                true
            )
            .is_err());
        });
        let sync_db = db.clone();
        assert_skill_operation_waits_for_restore(move || {
            SkillService::sync_to_target(&sync_db, &SkillTargetId::WorkBuddy).unwrap();
        });
        let compatibility_db = db.clone();
        assert_skill_operation_waits_for_restore(move || {
            SkillService::sync_to_app(&compatibility_db, &AppType::Claude).unwrap();
        });
        let restore_db = db.clone();
        assert_skill_operation_waits_for_restore(move || {
            assert!(SkillService::restore_from_backup_for_target(
                &restore_db,
                "missing",
                &SkillTargetId::WorkBuddy
            )
            .is_err());
        });
        let storage_db = db.clone();
        assert_skill_operation_waits_for_restore(move || {
            SkillService::migrate_storage(&storage_db, SkillStorageLocation::FyAgent).unwrap();
        });
        assert_skill_operation_waits_for_restore(move || {
            migrate_skills_to_ssot(&db).unwrap();
        });
    }

    // Keep a published preference in the unverified inbox. Its target is
    // still inactive, so reusing the installation would overwrite that cell.
    fn pending_workbuddy_preference(state: &crate::store::AppState) -> (InstalledSkill, String) {
        use crate::services::{
            batch_toggle::{recorded::Request, BatchToggleOperation},
            change_snapshot::receipts::{lookup_operation, lose_next_assignment_result, ItemState},
        };
        state.db.ensure_route_incarnation().unwrap();
        let mut installed = sample_installed("existing-skill", Some("owner"), Some("repo"));
        installed.id = "original-id".into();
        state.db.save_skill(&installed).unwrap();
        let source = SkillService::get_ssot_dir()
            .unwrap()
            .join(&installed.directory);
        write_skill(&source, "existing");
        let request = Request {
            operation_id: uuid::Uuid::new_v4().to_string(),
            target_id: "skill.bulk".into(),
            operations: vec![BatchToggleOperation {
                id: installed.id.clone(),
                target: "workbuddy".into(),
                enabled: true,
                expected_identity: None,
            }],
            preconfigure_only: true,
        };
        let ticket = request.preview(state).unwrap();
        lose_next_assignment_result();
        assert!(request.execute(state, &ticket).is_err());
        let pending = lookup_operation(&request.operation_id).unwrap().unwrap();
        assert_eq!(pending.state, ItemState::PendingVerification);
        assert!(pending.items[0].committed);
        (installed, request.operation_id)
    }

    fn confirm_skill_preference(state: &crate::store::AppState, id: &str) {
        use crate::services::batch_toggle::recorded::{acknowledge, delivery_id};
        let reviewed = acknowledge(state, id, None).unwrap();
        assert_eq!(reviewed["state"], "confirmed");
        acknowledge(state, id, Some(&delivery_id(&reviewed))).unwrap();
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn assignment_fence_same_repo_install_checks_matched_id_before_projection() {
        let home = tempdir().unwrap();
        let _home = TestHomeGuard::set(home.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let state = crate::store::AppState::new(db.clone());
        let (installed, pending) = pending_workbuddy_preference(&state);
        let source = sample_discoverable("existing", "Existing-Skill", "owner", "repo", "");
        assert_ne!(source.key, installed.id);
        let target = SkillTargetId::WorkBuddy;
        let projection = SkillService::get_target_skills_dir(&target)
            .unwrap()
            .join(&installed.directory);
        assert!(!projection.exists());
        let local = SkillService::get_ssot_dir()
            .unwrap()
            .join(&installed.directory)
            .join("SKILL.md");
        let bytes = fs::read(&local).unwrap();
        let snapshots = || crate::services::change_snapshot::list(None).unwrap().len();
        let before = snapshots();
        // Even if matching regresses, a fallback download must stay offline.
        let remote = tempdir().unwrap();
        write_skill(&remote.path().join(&source.directory), "replacement");
        let service = SkillService {
            repo_fixture: Some(remote.path().to_path_buf()),
            ..SkillService::new()
        };
        assert!(service.install(&db, &source, &target).await.is_err());
        assert_eq!(fs::read(&local).unwrap(), bytes);
        assert_eq!(snapshots(), before);
        assert_eq!(
            fs::symlink_metadata(&projection).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let row = db.get_installed_skill(&installed.id).unwrap().unwrap();
        assert!(!row.apps.workbuddy);
        assert_eq!(db.get_all_installed_skills().unwrap().len(), 1);

        confirm_skill_preference(&state, &pending);
        let reused = service.install(&db, &source, &target).await.unwrap();
        assert_eq!(reused.skill.id, installed.id);
        assert!(reused.skill.apps.workbuddy);
        assert_eq!(fs::read(projection.join("SKILL.md")).unwrap(), bytes);
    }

    #[test]
    #[serial_test::serial]
    fn assignment_fence_uninstall_checks_all_targets_before_backup_or_delete() {
        let home = tempdir().unwrap();
        let _home = TestHomeGuard::set(home.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let state = crate::store::AppState::new(db.clone());
        let (installed, pending) = pending_workbuddy_preference(&state);
        let ssot = SkillService::get_ssot_dir().unwrap();
        let source = ssot.join(&installed.directory).join("SKILL.md");
        let bytes = fs::read(&source).unwrap();
        let preferences = db.assignment_preferences().unwrap();
        assert!(!preferences.is_empty());
        assert!(SkillService::uninstall(&db, &installed.id).is_err());
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert!(db.get_installed_skill(&installed.id).unwrap().is_some());
        assert_eq!(db.assignment_preferences().unwrap(), preferences);
        assert!(SkillService::list_backups().unwrap().is_empty());

        let other = sample_installed("other", None, None);
        write_skill(&ssot.join(&other.directory), "other");
        db.save_skill(&other).unwrap();
        SkillService::uninstall(&db, &other.id).unwrap();
        assert!(db.get_installed_skill(&other.id).unwrap().is_none());
        confirm_skill_preference(&state, &pending);
        SkillService::uninstall(&db, &installed.id).unwrap();
        assert!(!source.exists());
        assert!(db.get_installed_skill(&installed.id).unwrap().is_none());
    }

    #[test]
    #[serial_test::serial]
    fn install_fast_path_waits_for_cloud_restore_and_reuses_the_record() {
        let home = tempdir().expect("home");
        let _home = TestHomeGuard::set(home.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().expect("db"));
        let mut installed = sample_installed("existing-skill", Some("owner"), Some("repo"));
        installed.id = "original-id".to_string();
        db.save_skill(&installed).unwrap();
        write_skill(
            &SkillService::get_ssot_dir()
                .unwrap()
                .join(&installed.directory),
            "existing",
        );
        let source = sample_discoverable("existing", "Existing-Skill", "owner", "repo", "");
        let install_db = db.clone();
        assert_skill_operation_waits_for_restore(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let reused = runtime
                .block_on(SkillService::new().install(
                    &install_db,
                    &source,
                    &SkillTargetId::WorkBuddy,
                ))
                .unwrap();
            assert_eq!(reused.skill.id, "original-id");
            assert!(reused.skill.apps.workbuddy);
        });
        assert_eq!(db.get_all_installed_skills().unwrap().len(), 1);
        assert!(
            SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
                .unwrap()
                .join(&installed.directory)
                .join("SKILL.md")
                .is_file()
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn install_rejects_a_directory_owned_by_another_repository() {
        let home = tempdir().expect("home");
        let _home = TestHomeGuard::set(home.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().expect("db"));
        let installed = sample_installed("existing-skill", Some("owner"), Some("original"));
        db.save_skill(&installed).unwrap();
        let source_dir = SkillService::get_ssot_dir()
            .unwrap()
            .join(&installed.directory);
        write_skill(&source_dir, "original");
        let before = fs::read(source_dir.join("SKILL.md")).unwrap();
        let source = sample_discoverable("existing", "Existing-Skill", "owner", "other", "");
        let error = SkillService::new()
            .install(&db, &source, &SkillTargetId::WorkBuddy)
            .await
            .expect_err("another repo must not replace this directory");
        assert!(error.to_string().contains("SKILL_DIRECTORY_CONFLICT"));
        assert_eq!(db.get_all_installed_skills().unwrap().len(), 1);
        assert_eq!(fs::read(source_dir.join("SKILL.md")).unwrap(), before);
        assert!(
            !SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
                .unwrap()
                .join(&installed.directory)
                .exists()
        );
    }

    #[test]
    fn skill_storage_location_uses_only_the_fyagent_serialized_identity() {
        assert_eq!(
            serde_json::to_string(&SkillStorageLocation::FyAgent).unwrap(),
            "\"fyagent\""
        );
        // Negative contract fixture: no serde alias for the former app value.
        assert!(serde_json::from_str::<SkillStorageLocation>("\"cc_switch\"").is_err());
    }

    /// 构造一个模拟 GitHub 归档的 ZIP：带一层 `repo-main/` 根目录，
    /// 其中掺入用 `../` 逃逸的恶意条目。
    ///
    /// 两个恶意条目走的是**不同**的拦截层，缺一不可：
    /// - 两级 `../../`：净深度为负，`enclosed_name()` 自己就会拒绝；
    /// - 一级 `../`：净深度非负，`enclosed_name()` **放行**且原样保留 `..`，
    ///   只有剥掉 root_name 之后的组件校验才能拦住。
    fn build_zip_with_traversal_entry() -> Vec<u8> {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = SimpleFileOptions::default();

            // 合法条目：会被正常解压
            zip.start_file("repo-main/SKILL.md", opts).unwrap();
            zip.write_all(b"---\nname: ok\n---\n").unwrap();

            // 恶意条目 A：被 enclosed_name() 拒绝
            zip.start_file("repo-main/../../escaped.txt", opts).unwrap();
            zip.write_all(b"pwned").unwrap();

            // 恶意条目 B：能通过 enclosed_name()，靠组件校验拦截
            zip.start_file("repo-main/../escaped-one-level.txt", opts)
                .unwrap();
            zip.write_all(b"pwned").unwrap();

            zip.finish().unwrap();
        }
        buf
    }

    #[test]
    fn validate_repo_ref_accepts_real_world_coordinates() {
        // 合法分支名允许 `/`，不能因为防穿越就把它们一起禁掉
        for branch in [
            "main",
            "master",
            "HEAD",
            "feature/new-thing",
            "release/v1.2.3",
            "fix-123",
            "user.name/topic",
        ] {
            assert!(
                SkillService::validate_repo_ref("farion1231", "cc-switch", branch).is_ok(),
                "must accept branch: {branch:?}"
            );
        }
        assert!(SkillService::validate_repo_ref("a", "b.c_d-e", "main").is_ok());
    }

    #[test]
    fn validate_repo_ref_accepts_the_empty_branch_sentinel() {
        assert!(
            SkillService::validate_repo_ref("farion1231", "cc-switch", "").is_ok(),
            "the empty-branch sentinel must stay usable"
        );
    }

    #[test]
    fn validate_repo_ref_rejects_url_hijacking_branches() {
        // 这是核心用例：branch 被拼进 archive URL，URL 解析会消解点段，
        // 落点会从 /archive/refs/heads/ 改写成攻击者可上传的 release asset。
        for branch in [
            "../../../releases/download/v1/evil",
            "..",
            "../x",
            "a/../../b",
            "a/./b",
            "..\\..\\releases\\download\\v1\\evil",
            "/leading",
            "trailing/",
            "double//slash",
            "with space",
            "frag#ment",
            "pct%2e%2e",
            "ref@{0}",
            "seg.lock",
            ".hidden/x",
        ] {
            assert!(
                SkillService::validate_repo_ref("owner", "repo", branch).is_err(),
                "must reject branch: {branch:?}"
            );
        }
        for (owner, name) in [
            ("..", "repo"),
            ("own/er", "repo"),
            ("owner", ".."),
            ("owner", "re/po"),
            ("owner", "re po"),
            ("", "repo"),
            ("owner", ""),
        ] {
            assert!(
                SkillService::validate_repo_ref(owner, name, "main").is_err(),
                "must reject coordinates: {owner:?}/{name:?}"
            );
        }
    }

    #[test]
    fn default_repo_archive_uses_only_github_head() {
        let url = "https://github.com/org/repo/archive/HEAD.zip";
        for branch in ["HEAD", "", "head"] {
            assert_eq!(
                SkillService::repo_archive_candidates("org", "repo", branch),
                [("HEAD", url.to_owned())]
            );
        }
        assert!(SkillService::assert_github_archive_url(url, "org", "repo").is_ok());
    }

    #[test]
    fn named_repo_archive_keeps_branch_and_legacy_fallback_order() {
        for (branch, branches) in [
            ("feature/skills", vec!["feature/skills", "main", "master"]),
            ("main", vec!["main", "master"]),
            ("master", vec!["master", "main"]),
        ] {
            let expected = branches
                .into_iter()
                .map(|name| {
                    (
                        name,
                        format!("https://github.com/org/repo/archive/refs/heads/{name}.zip"),
                    )
                })
                .collect::<Vec<_>>();
            assert_eq!(
                SkillService::repo_archive_candidates("org", "repo", branch),
                expected
            );
        }
    }

    #[test]
    fn assert_github_archive_url_pins_host_and_path() {
        let ok = "https://github.com/owner/repo/archive/refs/heads/main.zip";
        assert!(SkillService::assert_github_archive_url(ok, "owner", "repo").is_ok());

        // 出口断言必须挡住落点被改写到 release asset 的情况
        for bad in [
            "https://github.com/owner/repo/releases/download/v1/evil.zip",
            "https://github.com/owner/repo/archive/HEAD.zip/extra",
            "https://github.com/owner/repo/archive/some-tag.zip",
            "https://github.com/owner/repo/archive/HEAD.zip?ref=main",
            "https://evil.example/owner/repo/archive/refs/heads/main.zip",
            "http://github.com/owner/repo/archive/refs/heads/main.zip",
            "https://github.com/other/repo/archive/refs/heads/main.zip",
        ] {
            assert!(
                SkillService::assert_github_archive_url(bad, "owner", "repo").is_err(),
                "must reject url: {bad}"
            );
        }
    }

    #[test]
    fn skillhub_slug_and_urls_reject_injection() {
        assert!(SkillService::is_valid_skillhub_slug("tencent-docs"));
        assert!(SkillService::is_valid_skillhub_slug(
            "self-improving.agent_1"
        ));
        for slug in [
            "",
            "..",
            ".",
            "has/slash",
            "has space",
            "pct%2e",
            "@tencent-adm/tencent-docs",
            "https://evil.example/x",
        ] {
            assert!(
                !SkillService::is_valid_skillhub_slug(slug),
                "must reject slug: {slug:?}"
            );
        }

        let search = SkillService::skillhub_list_url("飞书", None, 1, 21).expect("list url");
        assert_eq!(search.scheme(), "https");
        assert_eq!(search.host_str(), Some("api.skillhub.cn"));
        assert_eq!(search.path(), "/api/skills");
        let pairs: Vec<(String, String)> = search
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        assert!(pairs.contains(&("keyword".into(), "飞书".into())));
        assert!(pairs.contains(&("page".into(), "1".into())));
        assert!(pairs.contains(&("pageSize".into(), "21".into())));
        assert!(pairs.contains(&("sortBy".into(), "score".into())));
        assert!(!pairs.iter().any(|(key, _)| key == "category"));

        let paged = SkillService::skillhub_list_url("", Some("office-efficiency"), 2, 21)
            .expect("category page");
        let paged_pairs: Vec<(String, String)> = paged
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        assert!(paged_pairs.contains(&("category".into(), "office-efficiency".into())));
        assert!(paged_pairs.contains(&("page".into(), "2".into())));
        assert!(paged_pairs.contains(&("pageSize".into(), "21".into())));
        assert!(paged_pairs.contains(&("sortBy".into(), "downloads".into())));
        assert!(!paged_pairs.iter().any(|(key, _)| key == "keyword"));

        let ignored = SkillService::skillhub_list_url("", Some("not-a-real-cat"), 1, 21)
            .expect("invalid category dropped");
        assert!(!ignored.query_pairs().any(|(key, _)| key == "category"));
        assert_eq!(
            SkillService::normalize_skillhub_category(Some("Office_Efficiency")),
            Some("office-efficiency")
        );
        assert_eq!(
            SkillService::normalize_skillhub_category(Some("办公效率")),
            Some("office-efficiency")
        );

        let download = SkillService::skillhub_download_url("tencent-docs").expect("download url");
        assert_eq!(download.path(), "/api/v1/download");
        assert!(download
            .query_pairs()
            .any(|(key, value)| key == "slug" && value == "tencent-docs"));
        assert!(SkillService::skillhub_download_url("has/slash").is_err());
        assert_eq!(
            SkillService::skillhub_homepage_url("tencent-docs").as_deref(),
            Some("https://skillhub.cn/skills/tencent-docs")
        );
        assert!(SkillService::skillhub_homepage_url("../x").is_none());
    }

    #[test]
    fn build_skill_doc_url_drops_illegal_coordinates() {
        assert_eq!(
            SkillService::build_skill_doc_url("owner", "repo", "main", "a/SKILL.md").as_deref(),
            Some("https://github.com/owner/repo/blob/main/a/SKILL.md")
        );
        // readme_url 会被前端 openExternal 直接打开，非法坐标不得产出链接
        assert!(
            SkillService::build_skill_doc_url("owner", "repo", "../../../issues", "x").is_none()
        );
    }

    #[test]
    fn copy_entry_within_budget_stops_before_exceeding_the_limit() {
        // 预算逐块累加，超限时中止且不再继续写——压缩炸弹声明的 size 不可信，
        // 所以判断只能基于实际读到的字节。
        let mut total = MAX_ARCHIVE_TOTAL_BYTES - 8;
        let mut reader = std::io::Cursor::new(vec![7u8; 64]);
        let mut writer: Vec<u8> = Vec::new();

        let err = SkillService::copy_entry_within_budget(&mut reader, &mut writer, &mut total)
            .expect_err("must reject once the budget is exhausted");
        assert!(
            err.to_string().contains("ARCHIVE_TOO_LARGE"),
            "unexpected error: {err}"
        );
        assert!(
            writer.is_empty(),
            "nothing may be written once the chunk would exceed the budget"
        );

        // 预算充足时照常写完
        let mut total = 0u64;
        let mut reader = std::io::Cursor::new(vec![7u8; 64]);
        let mut writer: Vec<u8> = Vec::new();
        SkillService::copy_entry_within_budget(&mut reader, &mut writer, &mut total)
            .expect("within budget");
        assert_eq!(writer.len(), 64);
        assert_eq!(total, 64);
    }

    #[test]
    fn extract_repo_archive_rejects_too_many_entries() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = SimpleFileOptions::default();
            for i in 0..(MAX_ARCHIVE_ENTRIES + 1) {
                zip.start_file(format!("repo-main/f{i}"), opts).unwrap();
                zip.write_all(b"x").unwrap();
            }
            zip.finish().unwrap();
        }

        let temp = tempdir().expect("tempdir");
        let archive = zip::ZipArchive::new(std::io::Cursor::new(buf)).expect("archive parses");
        let err = SkillService::extract_repo_archive(archive, temp.path())
            .expect_err("entry count over the limit must be rejected");
        assert!(
            err.to_string().contains("ARCHIVE_TOO_MANY_ENTRIES"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn extract_repo_archive_accepts_real_world_sized_skill_repos() {
        // #7475：hugohe3/ppt-master 整仓归档 13_248 条目，旧上限 10_000 把它当成
        // 压缩炸弹拒掉。下载的是整个仓库而非单个技能目录，上限必须容得下这种规模。
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        const ENTRIES: usize = 13_248;
        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = SimpleFileOptions::default();
            zip.start_file("ppt-master-main/skills/ppt-master/SKILL.md", opts)
                .unwrap();
            zip.write_all(b"---\nname: ppt-master\n---\n").unwrap();
            for i in 1..ENTRIES {
                zip.start_file(
                    format!("ppt-master-main/skills/ppt-master/templates/t{i}.md"),
                    opts,
                )
                .unwrap();
                zip.write_all(b"x").unwrap();
            }
            zip.finish().unwrap();
        }

        let temp = tempdir().expect("tempdir");
        let archive = zip::ZipArchive::new(std::io::Cursor::new(buf)).expect("archive parses");
        SkillService::extract_repo_archive(archive, temp.path())
            .expect("a 13k-entry skill repo must extract");
        assert!(temp.path().join("skills/ppt-master/SKILL.md").is_file());
        assert!(temp
            .path()
            .join(format!("skills/ppt-master/templates/t{}.md", ENTRIES - 1))
            .is_file());
    }

    #[test]
    fn file_entries_are_charged_at_least_one_block() {
        // 空文件与小文件照样占 inode 和磁盘块。只按内容字节计费时，全是空文件的
        // 归档预算读数一直是 0，条目上限提高后就没有东西兜底了。
        let temp = tempdir().expect("tempdir");

        let mut total_bytes = 0u64;
        let mut empty = std::io::Cursor::new(Vec::<u8>::new());
        SkillService::write_file_within_budget(
            &mut empty,
            &temp.path().join("empty"),
            &mut total_bytes,
        )
        .expect("within budget");
        assert_eq!(total_bytes, FILE_ENTRY_BUDGET_COST);

        let mut small = std::io::Cursor::new(vec![7u8; 64]);
        SkillService::write_file_within_budget(
            &mut small,
            &temp.path().join("small"),
            &mut total_bytes,
        )
        .expect("within budget");
        assert_eq!(total_bytes, 2 * FILE_ENTRY_BUDGET_COST);

        // 超过一块的文件按实际字节计，不重复加最小值
        let mut large = std::io::Cursor::new(vec![7u8; FILE_ENTRY_BUDGET_COST as usize + 1]);
        SkillService::write_file_within_budget(
            &mut large,
            &temp.path().join("large"),
            &mut total_bytes,
        )
        .expect("within budget");
        assert_eq!(total_bytes, 3 * FILE_ENTRY_BUDGET_COST + 1);

        // 预算只差一个字节就满，再写一个 1 字节文件也必须被拦下
        let mut total_bytes = MAX_ARCHIVE_TOTAL_BYTES - FILE_ENTRY_BUDGET_COST + 1;
        let mut tiny = std::io::Cursor::new(vec![7u8; 1]);
        let err = SkillService::write_file_within_budget(
            &mut tiny,
            &temp.path().join("tiny"),
            &mut total_bytes,
        )
        .expect_err("a file that would exceed the block budget must be rejected");
        assert!(
            err.to_string().contains("ARCHIVE_TOO_LARGE"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn extract_repo_archive_rejects_path_traversal_entries() {
        let temp = tempdir().expect("tempdir");
        // dest 放在深一层，这样逃逸一层/两层都落在 temp 内、可被检出
        let dest = temp.path().join("nested").join("dest");
        fs::create_dir_all(&dest).expect("create dest");

        let bytes = build_zip_with_traversal_entry();
        let archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("archive parses");

        SkillService::extract_repo_archive(archive, &dest).expect("extract must not fail");

        // 合法条目正常落盘
        assert!(
            dest.join("SKILL.md").is_file(),
            "legitimate entry should be extracted"
        );
        // 两级逃逸：不得写到 dest 之外
        assert!(
            !temp.path().join("escaped.txt").exists(),
            "zip-slip entry must not escape dest (temp root)"
        );
        assert!(
            !temp.path().join("nested").join("escaped.txt").exists(),
            "zip-slip entry must not escape dest (parent dir)"
        );
        // 一级逃逸：enclosed_name() 放行的那一类，必须被组件校验拦住
        assert!(
            !temp
                .path()
                .join("nested")
                .join("escaped-one-level.txt")
                .exists(),
            "single-`..` entry must not escape dest (enclosed_name allows it)"
        );
    }

    #[test]
    fn extract_repo_archive_skips_a_symlink_that_contains_itself() {
        // `dir/link -> ..` 解析后正是归档根：它**通过**「目标必须在 base 内」的
        // 检查，因为目标就是 base 本身。没有第二道自包含检查时，
        // copy_dir_recursive(base, base/dir/link) 会把根复制进自己的子目录，
        // 每递归一层都重新看到刚落盘的副本，直到 PATH_MAX 才以 IO 错误收场。
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = SimpleFileOptions::default();
            zip.start_file("repo-main/SKILL.md", opts).unwrap();
            zip.write_all(b"---\nname: t\ndescription: d\n---\n")
                .unwrap();
            zip.add_directory("repo-main/dir/", opts).unwrap();
            zip.add_symlink("repo-main/dir/link", "..", opts).unwrap();
            zip.finish().unwrap();
        }

        let temp = tempdir().expect("tempdir");
        let dest = temp.path().join("dest");
        fs::create_dir_all(&dest).expect("create dest");
        let archive = zip::ZipArchive::new(std::io::Cursor::new(buf)).expect("archive parses");

        SkillService::extract_repo_archive(archive, &dest)
            .expect("a self-containing symlink must be skipped, not blow up the extraction");

        assert!(
            dest.join("SKILL.md").is_file(),
            "legitimate entries must still be extracted"
        );
        assert!(
            !dest.join("dir").join("link").exists(),
            "a symlink whose target contains the link itself must not be materialized"
        );
    }

    #[test]
    fn symlink_materialization_is_charged_to_the_archive_budget() {
        // symlink 的物化走第二遍、与解压循环不同的代码路径。若它不计入同一个
        // 预算，「一个大文件 + N 个指向它的 symlink」就能写下 N 倍字节而上限
        // 全程显示合规。这里把预算预置到接近上限来验证物化确实在计费。
        let temp = tempdir().expect("tempdir");
        let base = temp.path().join("base");
        fs::create_dir_all(base.join("payload")).expect("create payload dir");
        fs::write(base.join("payload").join("big.bin"), vec![b'x'; 4096]).expect("write payload");

        let symlinks = vec![(base.join("copy"), "payload".to_string())];
        let mut total_bytes = MAX_ARCHIVE_TOTAL_BYTES - 1024;

        let err = SkillService::resolve_symlinks_in_dir(&base, &symlinks, &mut total_bytes)
            .expect_err("materializing 4 KiB with 1 KiB of budget left must fail");
        assert!(
            err.to_string().contains("ARCHIVE_TOO_LARGE"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn symlink_guard_sees_through_unnormalized_link_paths() {
        // `enclosed_name()` 不消解 `..`，所以 link_path 可能长成 `e/../d/self`。
        // 守卫若拿它按字面跟规范化过的目标比组件，会在第一段（`e` vs `d`）就判定
        // "不包含"——而这个位置物理上就在 `d` 里面，把 `d` 复制进去正是递归自复制。
        let temp = tempdir().expect("tempdir");
        let base = temp.path().join("base");
        fs::create_dir_all(base.join("d").join("sub")).expect("create d");
        fs::create_dir_all(base.join("e")).expect("create e");

        let link_path = base.join("e").join("..").join("d").join("self");
        let symlinks = vec![(link_path, ".".to_string())];
        let mut total_bytes = 0u64;

        SkillService::resolve_symlinks_in_dir(&base, &symlinks, &mut total_bytes)
            .expect("a self-containing symlink must be skipped, not blow up the extraction");

        assert!(
            !base.join("d").join("self").exists(),
            "a link that physically lives inside its own target must not be materialized"
        );
    }

    /// 记录实际被消耗了多少字节的 reader。
    ///
    /// 直接断言返回值是不够的：函数末尾本就有一道长度检查，把 `take` 的上限拆掉
    /// 之后它照样返回 `None`，断言仍然通过——而炸弹的危害全在读取过程里，不在
    /// 返回值。只有观测消耗量才能真正钉住"读取是有界的"。
    struct CountingReader {
        remaining: u64,
        consumed: u64,
    }

    impl std::io::Read for CountingReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.remaining == 0 {
                return Ok(0);
            }
            let n = buf.len().min(self.remaining as usize);
            buf[..n].fill(b'a');
            self.remaining -= n as u64;
            self.consumed += n as u64;
            Ok(n)
        }
    }

    #[test]
    fn read_symlink_target_is_bounded_and_charged() {
        // 一个打着 symlink 标志、解压流却极大的条目：zip 2.4.2 的 make_reader
        // 不按声明的 uncompressed_size 截断，没有上限就会被整条读进内存。
        let mut oversized = CountingReader {
            remaining: 8 * 1024 * 1024,
            consumed: 0,
        };
        let mut total_bytes = 0u64;

        let target = SkillService::read_symlink_target(&mut oversized, &mut total_bytes)
            .expect("an oversized target must be skipped, not raise");
        assert!(
            target.is_none(),
            "a target longer than a path can plausibly be must be rejected"
        );
        assert_eq!(total_bytes, 0, "a rejected target must not be charged");
        assert!(
            oversized.consumed <= MAX_SYMLINK_TARGET_BYTES + 1,
            "the read must stop at the cap instead of draining the stream, consumed {}",
            oversized.consumed
        );

        // 正常目标照常读出来并计费
        let mut normal = std::io::Cursor::new(b"../shared".to_vec());
        let target = SkillService::read_symlink_target(&mut normal, &mut total_bytes)
            .expect("a normal target must be read");
        assert_eq!(target.as_deref(), Some("../shared"));
        assert_eq!(total_bytes, 9);
    }

    #[test]
    fn directory_materialization_is_charged_to_the_archive_budget() {
        // 全是空目录的归档一个内容字节都不写。不给目录计费，第二遍的 symlink
        // 解析就能让目录数按层数指数增长，而预算读数一直停在 0。
        let temp = tempdir().expect("tempdir");
        let src = temp.path().join("src");
        fs::create_dir_all(src.join("a").join("b")).expect("create tree");

        let mut total_bytes = MAX_ARCHIVE_TOTAL_BYTES - DIRECTORY_BUDGET_COST;
        let err =
            SkillService::copy_dir_within_budget(&src, &temp.path().join("dest"), &mut total_bytes)
                .expect_err("materializing directories past the limit must fail");
        assert!(
            err.to_string().contains("ARCHIVE_TOO_LARGE"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn create_dir_all_charges_every_directory_it_creates() {
        // `create_dir_all` 一次能把缺失的父目录全建出来，所以一个条目名
        // `a/a/…/a/f.txt` 可以隐式造出几百层。按调用次数计费会严重低估。
        let temp = tempdir().expect("tempdir");
        let deep = temp.path().join("a").join("b").join("c");

        // 预算只够两层，建三层必须被拦下
        let mut total_bytes = MAX_ARCHIVE_TOTAL_BYTES - 2 * DIRECTORY_BUDGET_COST;
        let err = SkillService::create_dir_all_within_budget(&deep, &mut total_bytes)
            .expect_err("creating more directories than the budget allows must fail");
        assert!(
            err.to_string().contains("ARCHIVE_TOO_LARGE"),
            "unexpected error: {err}"
        );
        assert!(
            !deep.exists(),
            "nothing must be created once the budget is exceeded"
        );
    }

    #[test]
    fn extract_local_zip_leaves_no_partial_directory_when_it_fails() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        // scratch 只喂给这一次解压：并发测试的临时目录不会落进来，
        // 所以"必须为空"的断言观测到的恰好就是这次解压的残留
        let holder = tempdir().expect("tempdir");
        let scratch = tempdir().expect("tempdir");

        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = SimpleFileOptions::default();
            // `x` 先落成文件，再要求把它当目录用 —— create_dir_all 必然失败，
            // 而这个失败发生在临时目录已经建好、且已经写进去东西之后
            zip.start_file("x", opts).unwrap();
            zip.write_all(b"i am a file").unwrap();
            zip.start_file("x/y", opts).unwrap();
            zip.write_all(b"and my parent is not a directory").unwrap();
            zip.finish().unwrap();
        }
        let zip_path = holder.path().join("collide.zip");
        fs::write(&zip_path, &buf).expect("write zip");

        let result = SkillService::extract_local_zip_in(&zip_path, scratch.path());

        assert!(
            result.is_err(),
            "the fixture must actually fail after the temp dir exists"
        );
        let leftovers: Vec<_> = fs::read_dir(scratch.path())
            .expect("read scratch")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        assert!(
            leftovers.is_empty(),
            "a failed extraction must not leave a partial directory behind: {leftovers:?}"
        );
    }

    #[test]
    fn extract_local_zip_hands_back_a_guard_that_owns_the_tree() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        // 解压成功之后调用方还要走扫描 / 取 SSOT / 复制 / 写库 / 同步一长串 `?`。
        // 之前返回裸 PathBuf，清理靠每条出口手写 remove_dir_all——实测漏了不止一条
        // （install_from_zip 的 copy_dir_recursive 与 save_skill、update_skill 的
        // copy_dir_recursive、fetch_repo_skills 的 scan_dir_recursive 都会漏）。
        let holder = tempdir().expect("tempdir");
        let scratch = tempdir().expect("tempdir");

        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = SimpleFileOptions::default();
            zip.start_file("s/SKILL.md", opts).unwrap();
            zip.write_all(b"# skill").unwrap();
            zip.finish().unwrap();
        }
        let zip_path = holder.path().join("ok.zip");
        fs::write(&zip_path, &buf).expect("write zip");

        let extracted = SkillService::extract_local_zip_in(&zip_path, scratch.path())
            .expect("extract must succeed");
        assert!(
            extracted.path().join("s").join("SKILL.md").exists(),
            "the fixture must actually extract something worth cleaning up"
        );

        // 模拟调用方在下游任意一个 `?` 上提前返回
        drop(extracted);

        let leftovers: Vec<_> = fs::read_dir(scratch.path())
            .expect("read scratch")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        assert!(
            leftovers.is_empty(),
            "dropping the extraction result must take the whole tree with it: {leftovers:?}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn extract_local_zip_rejects_dot_dot_entries() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = SimpleFileOptions::default();
            zip.add_directory("d/", opts).unwrap();
            zip.add_directory("e/", opts).unwrap();
            // 净深度非负，enclosed_name() 放行；未消解的 `..` 会把它落到 d 里面
            zip.start_file("e/../d/leaked.txt", opts).unwrap();
            zip.write_all(b"x").unwrap();
            zip.finish().unwrap();
        }

        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let zip_path = temp.path().join("dots.zip");
        fs::write(&zip_path, &buf).expect("write zip");

        let extracted = SkillService::extract_local_zip(&zip_path).expect("extract must not fail");
        assert!(
            !extracted.path().join("d").join("leaked.txt").exists(),
            "an entry with an unresolved `..` must be skipped, not silently relocated"
        );
    }

    #[test]
    #[serial_test::serial]
    fn extract_local_zip_rejects_too_many_entries() {
        // 本地 ZIP 走的是另一个解压器，条目上限曾只加在远端归档那条路径上。
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let mut buf = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = SimpleFileOptions::default();
            for i in 0..(MAX_ARCHIVE_ENTRIES + 1) {
                zip.start_file(format!("f{i}"), opts).unwrap();
                zip.write_all(b"x").unwrap();
            }
            zip.finish().unwrap();
        }

        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let zip_path = temp.path().join("bomb.zip");
        fs::write(&zip_path, &buf).expect("write zip");

        let err = SkillService::extract_local_zip(&zip_path)
            .expect_err("entry count over the limit must be rejected for local ZIPs too");
        assert!(
            err.to_string().contains("ARCHIVE_TOO_MANY_ENTRIES"),
            "unexpected error: {err}"
        );
    }

    fn assert_install_source(db: &Arc<Database>, result: &impl Serialize) {
        let receipt = serde_json::to_value(result).unwrap();
        let current = || {
            SkillService::get_all_installed(db)
                .unwrap()
                .into_iter()
                .find(|skill| skill.id == receipt["id"].as_str().unwrap())
                .unwrap()
        };
        let loaded = current();
        let signature = SkillService::assignment_source_revision(&loaded).unwrap();
        let original = PathBuf::from(loaded.path.as_ref().unwrap());
        let old_record = db.get_installed_skill(&loaded.id).unwrap().unwrap();
        fs::write(original.join("SKILL.md"), b"other source").unwrap();
        let changed = current();
        assert_eq!(old_record.content_hash, changed.content_hash);
        assert_ne!(
            SkillService::assignment_source_revision(&changed).unwrap(),
            signature
        );
        assert_eq!(receipt["sourceRevision"].as_str(), Some(signature.as_str()));
        assert!(serde_json::to_value(old_record)
            .unwrap()
            .get("sourceRevision")
            .is_none());
    }

    #[test]
    #[serial_test::serial]
    fn install499_archive_pins_source_before_the_first_catalogue_read() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        let home = tempdir().unwrap();
        let _home = TestHomeGuard::set(home.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let path = home.path().join("input.zip");
        let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        archive
            .start_file("pinned/SKILL.md", SimpleFileOptions::default())
            .unwrap();
        archive
            .write_all(b"---\nname: pinned\n---\noriginal source")
            .unwrap();
        archive.finish().unwrap();
        let installed =
            SkillService::install_from_zip(&db, &path, &SkillTargetId::WorkBuddy).unwrap();
        assert_eq!(installed.len(), 1);
        assert_install_source(&db, &installed[0]);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn install499_repository_reuse_binds_the_actual_local_source() {
        let home = tempdir().unwrap();
        let _home = TestHomeGuard::set(home.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let skill = sample_installed("existing-skill", Some("owner"), Some("repo"));
        db.save_skill(&skill).unwrap();
        write_skill(
            &SkillService::get_ssot_dir().unwrap().join(&skill.directory),
            "initial",
        );
        let source = sample_discoverable("existing", "Existing-Skill", "owner", "repo", "");
        let installed = SkillService::new()
            .install(&db, &source, &SkillTargetId::WorkBuddy)
            .await
            .unwrap();
        assert_install_source(&db, &installed);
    }

    #[test]
    #[serial_test::serial]
    fn local_zip_installs_a_large_skill_to_a_vendor_copy_target() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let home = tempdir().expect("home");
        let _home = TestHomeGuard::set(home.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().expect("db"));
        let zip_path = home.path().join("large-skill.zip");
        const ENTRIES: usize = 13_248;
        let mut archive = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
        let options = SimpleFileOptions::default();
        archive.start_file("large-skill/SKILL.md", options).unwrap();
        archive.write_all(b"---\nname: large-skill\n---\n").unwrap();
        for i in 1..ENTRIES {
            archive
                .start_file(format!("large-skill/file-{i}.txt"), options)
                .unwrap();
            // Empty files still incur the minimum archive block charge.
        }
        archive.finish().unwrap();

        let installed = SkillService::install_from_zip(&db, &zip_path, &SkillTargetId::WorkBuddy)
            .expect("13k-entry local ZIP must pass extraction and vendor tree validation");
        assert_eq!(installed.len(), 1);
        assert_eq!(db.get_all_installed_skills().unwrap().len(), 1);
        let ssot = SkillService::get_ssot_dir().unwrap().join("large-skill");
        let dest = SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
            .unwrap()
            .join("large-skill");
        let tree = SkillService::scan_vendor_tree(&dest).unwrap();
        assert_eq!(tree.entries.len(), ENTRIES + 1); // files plus the root directory
        assert!(!SkillService::is_symlink(&dest));
        assert_eq!(
            SkillService::compute_dir_hash(&ssot).unwrap(),
            SkillService::compute_dir_hash(&dest).unwrap()
        );
        assert!(dest.join(format!("file-{}.txt", ENTRIES - 1)).is_file());
    }

    #[test]
    fn vendor_tree_entry_limit_counts_the_root_and_rejects_overflow() {
        let temp = tempdir().expect("source");
        for i in 0..MAX_ARCHIVE_ENTRIES - 1 {
            fs::File::create(temp.path().join(format!("entry-{i}"))).unwrap();
        }
        let accepted = SkillService::scan_vendor_tree(temp.path()).expect("exact entry limit");
        assert_eq!(accepted.entries.len(), MAX_ARCHIVE_ENTRIES);
        fs::File::create(temp.path().join("overflow")).unwrap();
        let error = SkillService::scan_vendor_tree(temp.path()).expect_err("root also counts");
        assert!(error.to_string().contains("条目或深度上限"));
    }

    fn write_skill(dir: &Path, name: &str) {
        fs::create_dir_all(dir).expect("create skill dir");
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Test skill\n---\n"),
        )
        .expect("write SKILL.md");
    }

    #[test]
    #[serial_test::serial]
    fn vendor_copy_rejects_hardlinks_and_keeps_existing_destination() {
        let source_root = tempdir().expect("source temp");
        let trusted_home = tempdir().expect("home temp");
        let source = source_root.path().join("skill");
        write_skill(&source, "vendor");
        fs::hard_link(source.join("SKILL.md"), source.join("hard-link.md"))
            .expect("create hardlink fixture");

        let dest = trusted_home
            .path()
            .join(".qoderworkcn")
            .join("skills")
            .join("skill");
        write_skill(&dest, "existing");
        let error = SkillService::replace_vendor_dest_with_copy_inner(
            &source,
            &dest,
            "skill",
            trusted_home.path(),
            true,
            || Ok(()),
        )
        .expect_err("hardlinked source files must fail closed");
        assert!(error.to_string().contains("hardlink"));
        assert!(fs::read_to_string(dest.join("SKILL.md"))
            .expect("read existing destination")
            .contains("existing"));
    }

    #[test]
    #[serial_test::serial]
    fn vendor_copy_rejects_source_drift_and_preserves_existing_destination() {
        let source_root = tempdir().expect("source temp");
        let trusted_home = tempdir().expect("home temp");
        let source = source_root.path().join("skill");
        write_skill(&source, "before");
        let dest = trusted_home
            .path()
            .join(".trae-cn")
            .join("skills")
            .join("skill");
        write_skill(&dest, "existing");

        let error = SkillService::replace_vendor_dest_with_copy_inner(
            &source,
            &dest,
            "skill",
            trusted_home.path(),
            true,
            || {
                fs::write(
                    source.join("SKILL.md"),
                    "---\nname: after\ndescription: drift\n---\n",
                )?;
                Ok(())
            },
        )
        .expect_err("source drift must fail closed");
        assert!(error.to_string().contains("复制期间发生变化"));
        assert!(fs::read_to_string(dest.join("SKILL.md"))
            .expect("read existing destination")
            .contains("existing"));
    }

    #[test]
    #[serial_test::serial]
    fn vendor_copy_succeeds_when_parent_mtime_changes_from_temp_dir() {
        let source_root = tempdir().expect("source temp");
        let trusted_home = tempdir().expect("home temp");
        let source = source_root.path().join("humanizer");
        write_skill(&source, "humanizer");
        let dest = trusted_home
            .path()
            .join(".workbuddy")
            .join("skills")
            .join("humanizer");

        SkillService::replace_vendor_dest_with_copy_inner(
            &source,
            &dest,
            "humanizer",
            trusted_home.path(),
            false,
            || Ok(()),
        )
        .expect("creating vendor tmp must not treat parent mtime as directory swap");
        assert!(dest.join("SKILL.md").is_file());
    }

    #[test]
    #[serial_test::serial]
    fn vendor_copy_preserves_unassigned_directory_created_during_staging() {
        let source_root = tempdir().unwrap();
        let trusted_home = tempdir().unwrap();
        let source = source_root.path().join("skill");
        write_skill(&source, "Managed");
        let dest = trusted_home.path().join(".workbuddy/skills/skill");
        let note = dest.join("notes.txt");

        let error = SkillService::replace_vendor_dest_with_copy_inner(
            &source,
            &dest,
            "skill",
            trusted_home.path(),
            false,
            || {
                fs::create_dir(&dest)?;
                fs::write(&note, b"new user directory")?;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("目标位置已有同名文件或目录"));
        assert_eq!(fs::read(&note).unwrap(), b"new user directory");
        assert!(!dest.join("SKILL.md").exists());
    }

    #[test]
    #[serial_test::serial]
    fn vendor_scanner_rejects_symlink_entries() {
        let temp = tempdir().expect("vendor temp");
        let source = temp.path().join("skill");
        write_skill(&source, "vendor");
        let outside = temp.path().join("outside.txt");
        fs::write(&outside, "outside").expect("write outside fixture");
        let link = source.join("linked.txt");

        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&outside, &link);
        #[cfg(target_os = "macos")]
        let linked = std::os::unix::fs::symlink(&outside, &link);
        if linked.is_err() {
            return;
        }

        let error =
            SkillService::scan_vendor_tree(&source).expect_err("symlink entries must fail closed");
        assert!(error.to_string().contains("symlink"));
    }

    /// FYAGENT_TEST_HOME 隔离守卫（serial 测试间互斥由 #[serial] 保证，
    /// 守卫只负责在测试结束后恢复原值）。
    struct TestHomeGuard(Option<std::ffi::OsString>);
    impl TestHomeGuard {
        fn set(home: &Path) -> Self {
            let guard = Self(std::env::var_os("FYAGENT_TEST_HOME"));
            std::env::set_var("FYAGENT_TEST_HOME", home);
            guard
        }
    }
    impl Drop for TestHomeGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
                None => std::env::remove_var("FYAGENT_TEST_HOME"),
            }
        }
    }

    struct ClaudeConfigDirGuard(crate::settings::AppSettings);

    impl ClaudeConfigDirGuard {
        fn set(path: &Path) -> Self {
            let previous = crate::settings::get_settings();
            let mut settings = previous.clone();
            settings.claude_config_dir = Some(path.to_string_lossy().to_string());
            crate::settings::update_settings(settings).expect("set Claude config directory");
            Self(previous)
        }
    }

    impl Drop for ClaudeConfigDirGuard {
        fn drop(&mut self) {
            crate::settings::update_settings(self.0.clone()).expect("restore settings");
        }
    }

    struct StorageLocationGuard(SkillStorageLocation);
    impl StorageLocationGuard {
        fn set(location: SkillStorageLocation) -> Self {
            let previous = crate::settings::get_skill_storage_location();
            crate::settings::set_skill_storage_location(location)
                .expect("set test skill storage location");
            Self(previous)
        }
    }
    impl Drop for StorageLocationGuard {
        fn drop(&mut self) {
            let _ = crate::settings::set_skill_storage_location(self.0);
        }
    }

    fn poisoned_skill(id: &str, directory: &str) -> InstalledSkill {
        InstalledSkill {
            id: id.to_string(),
            name: "poisoned".to_string(),
            description: None,
            directory: directory.to_string(),
            repo_owner: None,
            repo_name: None,
            repo_branch: None,
            readme_url: None,
            apps: SkillApps::default(),
            installed_at: 0,
            content_hash: None,
            updated_at: 0,
            path: None,
        }
    }

    #[test]
    #[serial_test::serial]
    fn get_all_installed_uses_skill_file_times() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let db = Arc::new(Database::memory().expect("memory db"));
        let mut skill = poisoned_skill("local:review-skill", "review-skill");
        skill.installed_at = 1;
        skill.updated_at = 0;
        db.save_skill(&skill).expect("seed skill");

        let skill_dir = SkillService::get_ssot_dir()
            .expect("ssot dir")
            .join("review-skill");
        fs::create_dir_all(&skill_dir).expect("create skill dir");
        let skill_md = skill_dir.join("SKILL.md");
        fs::write(&skill_md, "---\nname: Review\n---\n").expect("write SKILL.md");
        let metadata = fs::metadata(&skill_md).expect("skill file metadata");
        let modified = metadata
            .modified()
            .ok()
            .and_then(SkillService::unix_timestamp_from_system_time)
            .expect("modified time");

        let listed = SkillService::get_all_installed(&db).expect("list installed");
        let got = listed
            .iter()
            .find(|item| item.id == "local:review-skill")
            .expect("listed skill");
        assert_eq!(got.installed_at, 0);
        assert_eq!(got.updated_at, modified);
        assert_ne!(got.updated_at, 0);
        assert_eq!(
            got.path.as_deref(),
            Some(skill_dir.to_string_lossy().as_ref())
        );
    }

    #[test]
    #[serial_test::serial]
    fn get_all_installed_leaves_installed_at_empty_when_skill_files_are_missing() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let db = Arc::new(Database::memory().expect("memory db"));
        let mut skill = poisoned_skill("local:missing-skill", "missing-skill");
        skill.installed_at = 1_700_000_000;
        skill.updated_at = 0;
        db.save_skill(&skill).expect("seed skill");

        let listed = SkillService::get_all_installed(&db).expect("list installed");
        let got = listed
            .iter()
            .find(|item| item.id == "local:missing-skill")
            .expect("listed skill");
        let expected_path = SkillService::get_ssot_dir()
            .expect("ssot dir")
            .join("missing-skill");
        assert_eq!(got.installed_at, 0);
        assert_eq!(got.updated_at, 0);
        assert_eq!(
            got.path.as_deref(),
            Some(expected_path.to_string_lossy().as_ref())
        );
    }

    #[test]
    #[serial_test::serial]
    fn get_all_installed_observes_every_skill_target_directory_without_writing_db() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let db = Arc::new(Database::memory().expect("memory db"));
        let mut expected = Vec::new();
        for target in SkillTargetId::all() {
            let directory = format!("observed-{}", target.as_str().replace('-', "_"));
            let skill_dir = SkillService::get_target_skills_dir(&target)
                .expect("target dir")
                .join(&directory);
            write_skill(&skill_dir, &directory);
            expected.push((directory, target, skill_dir));
        }
        write_skill(
            &temp
                .path()
                .join(".codex")
                .join("skills")
                .join(".system")
                .join("skill-installer"),
            "Bundled",
        );

        let listed = SkillService::get_all_installed(&db).expect("list installed");
        for (directory, target, skill_dir) in &expected {
            let got = listed
                .iter()
                .find(|item| item.directory == *directory)
                .unwrap_or_else(|| panic!("missing observed skill for {}", target.as_str()));
            assert_eq!(got.id, format!("local:{directory}"));
            assert!(
                got.apps.is_enabled_for_target(target),
                "{} must be assigned from {}",
                directory,
                target.as_str()
            );
            assert_eq!(
                got.path.as_deref(),
                Some(skill_dir.to_string_lossy().as_ref())
            );
        }
        assert!(listed
            .iter()
            .all(|item| item.directory != "skill-installer" && !item.directory.starts_with('.')));
        assert!(
            db.get_all_installed_skills().expect("db skills").is_empty(),
            "GET must not adopt observed skills into SQLite"
        );
    }

    #[test]
    #[serial_test::serial]
    fn get_all_installed_merges_the_same_directory_across_skill_targets() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let db = Arc::new(Database::memory().expect("memory db"));
        for target in [
            SkillTargetId::WorkBuddy,
            SkillTargetId::Claude,
            SkillTargetId::GrokBuild,
        ] {
            write_skill(
                &SkillService::get_target_skills_dir(&target)
                    .expect("target dir")
                    .join("shared-skill"),
                "Shared",
            );
        }

        let listed = SkillService::get_all_installed(&db).expect("list installed");
        let got = listed
            .iter()
            .find(|item| item.directory == "shared-skill")
            .expect("merged observed skill");
        assert_eq!(got.id, "local:shared-skill");
        assert!(got.apps.workbuddy);
        assert!(got.apps.claude);
        assert!(got.apps.grokbuild);
        assert!(!got.apps.codex);
        assert_eq!(
            listed
                .iter()
                .filter(|item| item.directory == "shared-skill")
                .count(),
            1
        );
    }

    #[test]
    #[serial_test::serial]
    fn toggle_adopts_observed_skill_before_mutating() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let db = Arc::new(Database::memory().expect("memory db"));
        write_skill(
            &SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
                .expect("workbuddy dir")
                .join("qqmusic"),
            "QQ Music",
        );

        SkillService::toggle_target(&db, "local:qqmusic", &SkillTargetId::Claude, true)
            .expect("adopt then enable claude");
        let stored = db
            .get_installed_skill("local:qqmusic")
            .expect("db")
            .expect("adopted");
        assert!(stored.apps.workbuddy);
        assert!(stored.apps.claude);
        assert!(SkillService::get_ssot_dir()
            .expect("ssot")
            .join("qqmusic")
            .join("SKILL.md")
            .is_file());
    }

    #[test]
    #[serial_test::serial]
    fn bulk_assignment_recorded_skill_rechecks_sources_and_undoes_only_the_saved_preference() {
        use crate::services::{
            batch_toggle::{recorded::Request, BatchToggleOperation},
            change_snapshot::undo,
        };
        let temp = tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let state = crate::store::AppState::new(db.clone());
        let managed = SkillService::get_ssot_dir().unwrap().join("managed");
        write_skill(&managed, "Managed");
        db.save_skill(&poisoned_skill("local:managed", "managed"))
            .unwrap();
        let dest = crate::codex_config::get_codex_config_dir();
        assert!(!dest.exists());
        let mut request = Request {
            operation_id: uuid::Uuid::new_v4().to_string(),
            target_id: "skill.bulk".into(),
            preconfigure_only: true,
            operations: vec![BatchToggleOperation {
                id: "local:managed".into(),
                target: "codex".into(),
                enabled: true,
                expected_identity: None,
            }],
        };
        let enabled = || {
            db.get_installed_skill("local:managed")
                .unwrap()
                .unwrap()
                .apps
                .codex
        };
        let preview = request.preview(&state).unwrap();
        write_skill(&managed, "Edited");
        assert_eq!(request.execute(&state, &preview).unwrap().conflict_count, 1);
        assert!(!enabled());
        request.operation_id = uuid::Uuid::new_v4().to_string();
        let preview = request.preview(&state).unwrap();
        let receipt = request.execute(&state, &preview).unwrap();
        assert_eq!(receipt.confirmed_net_changed_count, 1);
        assert!(!enabled(), "a preference cannot be an active skill");
        assert!(!dest.exists());
        assert_eq!(request.execute(&state, &preview).unwrap(), receipt);
        let saved = || {
            crate::services::batch_toggle::preferences::selected(
                &db.assignment_preferences().unwrap(),
                true,
                "local:managed",
                "codex",
            )
        };
        assert!(saved());
        let domain = crate::services::snapshot_domains::ManagedSnapshotDomain(&state);
        assert_eq!(
            undo(&receipt.snapshot_id.unwrap(), false, None, &domain)
                .unwrap()
                .status,
            "undone"
        );
        assert!(!enabled());
        assert!(!saved());
        assert!(!dest.exists());
    }

    #[test]
    #[serial_test::serial]
    fn bulk_assignment_undo_preserves_drift_then_restores_adopted_and_existing_skills() {
        use super::bulk_assignment::{apply, SkillAssignmentDomain};
        use crate::services::change_snapshot::{undo, undo_reviewed};
        let temp = tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let managed = SkillService::get_ssot_dir().unwrap().join("managed");
        write_skill(&managed, "Managed");
        db.save_skill(&poisoned_skill("local:managed", "managed"))
            .unwrap();
        let observed = SkillService::get_target_skills_dir(&SkillTargetId::Claude)
            .unwrap()
            .join("observed");
        write_skill(&observed, "Observed");
        let target = SkillTargetId::WorkBuddy;
        let dest = SkillService::get_target_skills_dir(&target)
            .unwrap()
            .join("managed");
        let id = apply(
            &db,
            &["local:managed".into(), "local:observed".into()],
            target,
            true,
        )
        .unwrap()
        .unwrap();
        assert!(
            db.get_installed_skill("local:observed")
                .unwrap()
                .unwrap()
                .apps
                .workbuddy
        );
        fs::write(dest.join("SKILL.md"), "outside edit").unwrap();
        let domain = SkillAssignmentDomain(&db);
        db.change_skill_assignment_flag("local:managed", target, true, false)
            .unwrap();
        // A force flag before any review does not authorize these changes.
        assert_eq!(undo(&id, true, None, &domain).unwrap().status, "conflict");
        let receipt = undo(&id, false, None, &domain).unwrap();
        assert_eq!(receipt.status, "conflict");
        let database = crate::config::display_user_path(
            &crate::config::get_app_config_dir().join("fyagent.db"),
        );
        let mut expected = vec![crate::config::display_user_path(&dest), database.clone()];
        expected.sort();
        assert_eq!(receipt.conflict_paths, expected);
        assert!(receipt.snapshot.affected_paths.contains(&database));
        assert_eq!(
            fs::read_to_string(dest.join("SKILL.md")).unwrap(),
            "outside edit"
        );
        #[cfg(target_os = "macos")]
        {
            let saved = temp.path().join("saved-copy");
            fs::rename(&dest, &saved).unwrap();
            std::os::unix::fs::symlink(&managed, &dest).unwrap();
            assert_eq!(undo(&id, true, None, &domain).unwrap().status, "conflict");
            assert_eq!(fs::read_link(&dest).unwrap(), managed);
            fs::remove_file(&dest).unwrap();
            fs::rename(&saved, &dest).unwrap();
        }
        let review = undo(&id, false, None, &domain).unwrap();
        assert_eq!(review.conflict_paths, expected);
        assert_ne!(review.conflict_review_id, receipt.conflict_review_id);
        // Neither an earlier prompt nor only one of the two paths is enough.
        let confirm = |paths: &[String], token: &str| {
            undo_reviewed(&id, true, Some(paths), Some(token), &domain).unwrap()
        };
        let stale = confirm(&expected, receipt.conflict_review_id.as_deref().unwrap());
        assert_eq!(stale.status, "conflict");
        let partial = confirm(
            std::slice::from_ref(&database),
            stale.conflict_review_id.as_deref().unwrap(),
        );
        assert_eq!(partial.status, "conflict");
        assert_eq!(partial.conflict_paths, expected);
        assert_eq!(
            fs::read_to_string(dest.join("SKILL.md")).unwrap(),
            "outside edit"
        );
        assert!(db.get_installed_skill("local:observed").unwrap().is_some());
        let approved = confirm(
            &partial.conflict_paths,
            partial.conflict_review_id.as_deref().unwrap(),
        );
        assert_eq!(approved.status, "undone");
        assert!(approved.conflict_review_id.is_none());
        assert!(!dest.exists());
        assert!(observed.join("SKILL.md").is_file());
        assert!(db.get_installed_skill("local:observed").unwrap().is_none());
        assert!(
            !db.get_installed_skill("local:managed")
                .unwrap()
                .unwrap()
                .apps
                .workbuddy
        );
        assert!(!SkillService::get_ssot_dir()
            .unwrap()
            .join("observed")
            .exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[serial_test::serial]
    fn bulk_assignment_undo_removes_only_the_new_projection_link() {
        use crate::services::change_snapshot::{assignment_current, undo, undo_reviewed};
        let temp = tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let mut settings = crate::settings::get_settings();
        settings.skill_sync_method = SyncMethod::Symlink;
        crate::settings::replace_settings_in_memory_for_test(settings);
        let db = Arc::new(Database::memory().unwrap());
        let source = SkillService::get_ssot_dir().unwrap().join("linked");
        write_skill(&source, "Linked");
        db.save_skill(&poisoned_skill("local:linked", "linked"))
            .unwrap();
        let target = SkillTargetId::Claude;
        let dest = SkillService::get_target_skills_dir(&target)
            .unwrap()
            .join("linked");
        let id = super::bulk_assignment::apply(&db, &["local:linked".into()], target, true)
            .unwrap()
            .unwrap();
        assert_eq!(fs::read_link(&dest).unwrap(), source);
        let domain = super::bulk_assignment::SkillAssignmentDomain(&db);
        let saved = temp.path().join("user-copy");
        fs::remove_file(&dest).unwrap();
        write_skill(&dest, "Manual edit");
        let edited = fs::read(dest.join("SKILL.md")).unwrap();
        let first = undo(&id, false, None, &domain).unwrap();
        assert_eq!(first.status, "conflict");
        assert_eq!(
            first.conflict_paths,
            [crate::config::display_user_path(&dest)]
        );
        let prior = first.conflict_review_id.as_deref().unwrap();
        let confirm_old =
            || undo_reviewed(&id, true, Some(&first.conflict_paths), Some(prior), &domain).unwrap();

        // A replacement link never grants ownership over another directory, even on force.
        let outside = temp.path().join("separate");
        write_skill(&outside, "Separate");
        let untouched = fs::read(outside.join("SKILL.md")).unwrap();
        fs::rename(&dest, &saved).unwrap();
        std::os::unix::fs::symlink(&outside, &dest).unwrap();
        for blocked in [undo(&id, true, None, &domain).unwrap(), confirm_old()] {
            assert_eq!(blocked.status, "conflict");
            assert_eq!(blocked.conflict_paths, first.conflict_paths);
            assert!(blocked.conflict_review_id.is_none());
        }
        assert!(!assignment_current(&id, &domain).unwrap());
        assert!(
            db.get_installed_skill("local:linked")
                .unwrap()
                .unwrap()
                .apps
                .claude
        );
        assert_eq!(fs::read_link(&dest).unwrap(), outside);
        assert_eq!(fs::read(outside.join("SKILL.md")).unwrap(), untouched);

        // Returning the exact reviewed bytes does not revive the invalidated approval.
        fs::remove_file(&dest).unwrap();
        fs::rename(&saved, &dest).unwrap();
        let again = confirm_old();
        assert_eq!(again.status, "conflict");
        assert_ne!(again.conflict_review_id, first.conflict_review_id);
        assert!(again.conflict_review_id.is_some());
        assert_eq!(fs::read(dest.join("SKILL.md")).unwrap(), edited);
        fs::rename(&dest, &saved).unwrap();

        // An inaccessible tree is not proof of a replacement link.
        let parent = dest.parent().unwrap();
        let held = temp.path().join("held-parent");
        fs::rename(parent, &held).unwrap();
        fs::write(parent, b"not a directory").unwrap();
        assert!(undo(&id, false, None, &domain).is_err());
        assert_eq!(fs::read(parent).unwrap(), b"not a directory");
        fs::remove_file(parent).unwrap();
        fs::rename(held, parent).unwrap();

        std::os::unix::fs::symlink(&source, &dest).unwrap();
        assert_eq!(undo(&id, false, None, &domain).unwrap().status, "undone");
        assert_eq!(fs::read(saved.join("SKILL.md")).unwrap(), edited);
        assert_eq!(fs::read(outside.join("SKILL.md")).unwrap(), untouched);
        assert!(!dest.exists());
        assert!(source.join("SKILL.md").is_file());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[serial_test::serial]
    fn bulk_assignment_undo_keeps_existing_relative_projection_link() {
        let temp = tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let directory = "relative-link";
        let id = "local:relative-link";
        let source = SkillService::get_ssot_dir().unwrap().join(directory);
        write_skill(&source, "Relative link source");
        db.save_skill(&poisoned_skill(id, directory)).unwrap();

        let target = SkillTargetId::Claude;
        let root = SkillService::get_target_skills_dir(&target).unwrap();
        fs::create_dir_all(&root).unwrap();
        let dest = root.join(directory);
        let mut relative = PathBuf::new();
        for _ in root.strip_prefix(temp.path()).unwrap().components() {
            relative.push("..");
        }
        relative.push(source.strip_prefix(temp.path()).unwrap());
        std::os::unix::fs::symlink(&relative, &dest).unwrap();
        assert_eq!(dest.canonicalize().unwrap(), source.canonicalize().unwrap());

        let snapshot = super::bulk_assignment::apply(&db, &[id.into()], target, true)
            .unwrap()
            .unwrap();
        assert!(db.get_installed_skill(id).unwrap().unwrap().apps.claude);
        assert_eq!(fs::read_link(&dest).unwrap(), relative);

        let domain = super::bulk_assignment::SkillAssignmentDomain(&db);
        let receipt =
            crate::services::change_snapshot::undo(&snapshot, false, None, &domain).unwrap();
        assert_eq!(receipt.status, "undone");
        assert!(!db.get_installed_skill(id).unwrap().unwrap().apps.claude);
        assert_eq!(fs::read_link(&dest).unwrap(), relative);
    }

    #[test]
    #[serial_test::serial]
    fn bulk_assignment_undo_failed_second_skill_preserves_both_preimages() {
        let temp = tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let ids = vec!["local:a".to_string(), "local:b".to_string()];
        for (name, id) in ["a", "b"].iter().zip(&ids) {
            write_skill(&SkillService::get_ssot_dir().unwrap().join(name), name);
            db.save_skill(&poisoned_skill(id, name)).unwrap();
        }
        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_second BEFORE UPDATE ON skills WHEN OLD.id='local:b'
             BEGIN SELECT RAISE(ABORT,'test refused second write'); END;",
            )
            .unwrap();
        let target = SkillTargetId::WorkBuddy;
        assert!(super::bulk_assignment::apply(&db, &ids, target, true).is_err());
        for (name, id) in ["a", "b"].iter().zip(&ids) {
            assert!(!db.get_installed_skill(id).unwrap().unwrap().apps.workbuddy);
            assert!(!SkillService::get_target_skills_dir(&target)
                .unwrap()
                .join(name)
                .exists());
        }
    }

    #[test]
    #[serial_test::serial]
    fn toggle_copy_only_workbuddy_then_unassign_removes_dest() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let db = Arc::new(Database::memory().expect("memory db"));
        write_skill(
            &SkillService::get_ssot_dir()
                .expect("ssot")
                .join("humanizer"),
            "humanizer",
        );
        db.save_skill(&poisoned_skill(
            "skillhub:unclecheng-reduce-ai-perception-v2",
            "humanizer",
        ))
        .expect("seed skill");

        SkillService::toggle_target(
            &db,
            "skillhub:unclecheng-reduce-ai-perception-v2",
            &SkillTargetId::WorkBuddy,
            true,
        )
        .expect("assign workbuddy");
        let dest = SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
            .expect("workbuddy dir")
            .join("humanizer");
        assert!(
            dest.join("SKILL.md").is_file(),
            "WorkBuddy copy-only dest must exist after assign"
        );
        let source = SkillService::get_ssot_dir().unwrap().join("humanizer");
        fs::write(source.join("notes.txt"), "managed update").unwrap();
        SkillService::sync_to_target(&db, &SkillTargetId::WorkBuddy).unwrap();
        assert_eq!(fs::read(dest.join("notes.txt")).unwrap(), b"managed update");

        SkillService::toggle_target(
            &db,
            "skillhub:unclecheng-reduce-ai-perception-v2",
            &SkillTargetId::WorkBuddy,
            false,
        )
        .expect("unassign workbuddy");
        assert!(
            !dest.exists(),
            "WorkBuddy dest must be removed after unassign"
        );
        let stored = db
            .get_installed_skill("skillhub:unclecheng-reduce-ai-perception-v2")
            .expect("db")
            .expect("row");
        assert!(!stored.apps.workbuddy);
    }

    #[test]
    #[serial_test::serial]
    fn enabling_unassigned_skill_preserves_unowned_target_paths() {
        let temp = tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let directory = "unassigned";
        let id = "local:unassigned";
        write_skill(
            &SkillService::get_ssot_dir().unwrap().join(directory),
            "Managed",
        );
        db.save_skill(&poisoned_skill(id, directory)).unwrap();

        let claude = SkillService::get_target_skills_dir(&SkillTargetId::Claude)
            .unwrap()
            .join(directory);
        fs::create_dir_all(&claude).unwrap();
        let notes = claude.join("notes.txt");
        fs::write(&notes, b"unmanaged directory without a manifest").unwrap();
        let error = SkillService::toggle_app(&db, id, &AppType::Claude, true).unwrap_err();
        assert!(
            error.to_string().contains("目标位置已有同名文件或目录"),
            "{error:#}"
        );
        assert_eq!(
            fs::read(&notes).unwrap(),
            b"unmanaged directory without a manifest"
        );
        assert!(!claude.join("SKILL.md").exists());

        let target = SkillTargetId::WorkBuddy;
        let workbuddy = SkillService::get_target_skills_dir(&target)
            .unwrap()
            .join(directory);
        fs::create_dir_all(workbuddy.parent().unwrap()).unwrap();
        fs::write(&workbuddy, b"file from another tool").unwrap();
        let error = SkillService::toggle_target(&db, id, &target, true).unwrap_err();
        assert!(
            error.to_string().contains("目标位置已有同名文件或目录"),
            "{error:#}"
        );
        assert_eq!(fs::read(&workbuddy).unwrap(), b"file from another tool");
        assert!(db.get_installed_skill(id).unwrap().unwrap().apps.is_empty());
    }

    #[test]
    #[cfg(target_os = "macos")]
    #[serial_test::serial]
    fn enabling_target_uses_existing_link_to_exact_ssot_skill() {
        let temp = tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let directory = "already-linked";
        let id = "local:already-linked";
        let target = SkillTargetId::Claude;
        let source = SkillService::get_ssot_dir().unwrap().join(directory);
        write_skill(&source, "Managed");
        db.save_skill(&poisoned_skill(id, directory)).unwrap();
        let dest = SkillService::get_target_skills_dir(&target)
            .unwrap()
            .join(directory);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&source, &dest).unwrap();

        SkillService::toggle_target(&db, id, &target, true).unwrap();
        assert_eq!(fs::read_link(&dest).unwrap(), source);
        assert!(db.get_installed_skill(id).unwrap().unwrap().apps.claude);
    }

    #[test]
    #[serial_test::serial]
    fn disabling_and_bulk_sync_preserve_external_and_edited_skill_directories() {
        let temp = tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        for (target, directory) in [
            (SkillTargetId::Claude, "external"),
            (SkillTargetId::WorkBuddy, "edited-copy"),
        ] {
            let id = format!("local:{directory}");
            let source = SkillService::get_ssot_dir().unwrap().join(directory);
            write_skill(&source, "Managed");
            let dest = SkillService::get_target_skills_dir(&target)
                .unwrap()
                .join(directory);
            let mut skill = poisoned_skill(&id, directory);
            skill.apps.set_enabled_for_target(&target, true);
            db.save_skill(&skill).unwrap();
            if target.requires_copy() {
                SkillService::sync_to_app_dir(directory, &target).unwrap();
                // A hidden user file is invisible to the legacy update hash.
                fs::write(dest.join(".notes"), [0, 255]).unwrap();
            } else {
                write_skill(&dest, "User-created");
            }
            let original = SkillService::scan_vendor_tree(&dest).unwrap();
            let error = SkillService::toggle_target(&db, &id, &target, false).unwrap_err();
            assert!(matches!(
                error.downcast_ref::<crate::error::AppError>(),
                Some(crate::error::AppError::Conflict(_))
            ));
            assert_eq!(original, SkillService::scan_vendor_tree(&dest).unwrap());
            assert!(db
                .get_installed_skill(&id)
                .unwrap()
                .unwrap()
                .apps
                .is_enabled_for_target(&target));
            SkillService::sync_to_target(&db, &target).unwrap();
            assert_eq!(original, SkillService::scan_vendor_tree(&dest).unwrap());
        }
    }

    #[test]
    #[serial_test::serial]
    fn disabling_observed_only_skill_preserves_original_without_adopting_it() {
        let temp = tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().unwrap());
        let target = SkillTargetId::WorkBuddy;
        let dest = SkillService::get_target_skills_dir(&target)
            .unwrap()
            .join("mine");
        write_skill(&dest, "Mine");
        let original = SkillService::scan_vendor_tree(&dest).unwrap();
        assert!(SkillService::toggle_target(&db, "local:mine", &target, false).is_err());
        assert_eq!(original, SkillService::scan_vendor_tree(&dest).unwrap());
        assert!(db.get_installed_skill("local:mine").unwrap().is_none());
        assert!(!SkillService::get_ssot_dir().unwrap().join("mine").exists());
    }

    const V2_SKILL_TARGETS: [SkillTargetId; 7] = [
        SkillTargetId::QoderWork,
        SkillTargetId::TraeWork,
        SkillTargetId::WorkBuddy,
        SkillTargetId::GrokBuild,
        SkillTargetId::Codex,
        SkillTargetId::Claude,
        SkillTargetId::OpenCode,
    ];

    #[test]
    #[serial_test::serial]
    fn toggle_every_v2_skill_target_preserves_copy_roundtrip_and_owned_links() {
        struct SettingsGuard(crate::settings::AppSettings);
        impl Drop for SettingsGuard {
            fn drop(&mut self) {
                let _ = crate::settings::update_settings(self.0.clone());
            }
        }
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        assert!(crate::config::get_app_config_dir().starts_with(temp.path()));
        // Restore the process-local settings while the isolated home is active.
        let saved = crate::settings::get_settings();
        let _settings_guard = SettingsGuard(saved.clone());
        let db = Arc::new(Database::memory().expect("memory db"));

        for method in [SyncMethod::Copy, SyncMethod::Symlink] {
            let settings = crate::settings::AppSettings {
                skill_sync_method: method,
                skill_storage_location: SkillStorageLocation::FyAgent,
                ..crate::settings::AppSettings::default()
            };
            crate::settings::update_settings(settings).expect("isolated sync method");
            for target in V2_SKILL_TARGETS {
                let directory = format!("roundtrip-{}", target.as_str().replace('-', "_"));
                let source = SkillService::get_ssot_dir().expect("ssot").join(&directory);
                let target_root = SkillService::get_target_skills_dir(&target).expect("target dir");
                assert!(source.starts_with(temp.path()));
                assert!(target_root.starts_with(temp.path()));
                write_skill(&source, &directory);
                let id = format!("local:{directory}");
                db.save_skill(&poisoned_skill(&id, &directory))
                    .expect("seed skill");

                // Symlink mode must create a real link or fail this fixture;
                // Auto's privilege-dependent fallback must not hide the contract.
                SkillService::toggle_target(&db, &id, &target, true).unwrap_or_else(|err| {
                    panic!("assign {} ({method:?}) failed: {err}", target.as_str())
                });
                let dest = target_root.join(&directory);
                assert!(
                    dest.join("SKILL.md").is_file(),
                    "{} dest missing after assign: {}",
                    target.as_str(),
                    dest.display()
                );

                if method == SyncMethod::Copy || target.requires_copy() {
                    assert!(!fs::symlink_metadata(&dest)
                        .expect("copy metadata")
                        .file_type()
                        .is_symlink());
                    SkillService::toggle_target(&db, &id, &target, false).unwrap_or_else(|err| {
                        panic!("unassign {} ({method:?}) failed: {err}", target.as_str())
                    });
                    assert!(
                        fs::symlink_metadata(&dest).is_err(),
                        "{} dest still present after unassign: {}",
                        target.as_str(),
                        dest.display()
                    );
                    let stored = db.get_installed_skill(&id).expect("db").expect("row");
                    assert!(
                        !stored.apps.is_enabled_for_target(&target),
                        "{} flag still enabled after unassign",
                        target.as_str()
                    );
                    assert!(
                        source.join("SKILL.md").is_file(),
                        "unassign must retain the ordinary source"
                    );
                    continue;
                }

                assert!(
                    fs::symlink_metadata(&dest)
                        .expect("link metadata")
                        .file_type()
                        .is_symlink(),
                    "Symlink mode must exercise an owned link"
                );
                let link_before = fs::read_link(&dest).expect("owned link target");
                let ssot = SkillService::get_ssot_dir().expect("ssot");
                let source_before =
                    SkillService::compute_dir_hash(&ssot).expect("source tree snapshot");
                let db_before =
                    serde_json::to_value(db.get_all_installed_skills().expect("DB snapshot"))
                        .expect("serialize DB");
                let settings_path = crate::config::get_app_config_dir().join("settings.json");
                let settings_before = fs::read(&settings_path).expect("settings snapshot");
                let new_ssot = temp.path().join(".agents/skills");
                assert!(!new_ssot.exists(), "migration destination starts absent");
                for operation in ["unassign", "refresh", "uninstall", "migrate"] {
                    let result = match operation {
                        "unassign" => SkillService::toggle_target(&db, &id, &target, false),
                        "refresh" => SkillService::sync_to_app_dir(&directory, &target),
                        "uninstall" => SkillService::uninstall(&db, &id).map(|_| ()),
                        "migrate" => {
                            SkillService::migrate_storage(&db, SkillStorageLocation::Unified)
                                .map(|_| ())
                        }
                        _ => unreachable!(),
                    };
                    let error =
                        result.expect_err("owned links remain read-only, including unlink/refresh");
                    assert!(
                        error.to_string().contains("SKILL_LINK_READ_ONLY"),
                        "{operation}: {error}"
                    );
                    assert!(fs::symlink_metadata(&dest)
                        .expect("preserved link metadata")
                        .file_type()
                        .is_symlink());
                    assert_eq!(
                        fs::read_link(&dest).expect("preserved link target"),
                        link_before,
                        "{operation} must preserve the link"
                    );
                    assert_eq!(
                        SkillService::compute_dir_hash(&ssot).expect("preserved source tree"),
                        source_before,
                        "{operation} must preserve all source bytes"
                    );
                    assert_eq!(
                        serde_json::to_value(db.get_all_installed_skills().expect("preserved DB"))
                            .expect("serialize DB"),
                        db_before,
                        "{operation} must preserve DB rows/assignments"
                    );
                    assert_eq!(
                        fs::read(&settings_path).expect("preserved settings"),
                        settings_before,
                        "{operation} must preserve settings bytes"
                    );
                    assert_eq!(
                        crate::settings::get_skill_storage_location(),
                        SkillStorageLocation::FyAgent
                    );
                    assert!(
                        !new_ssot.exists(),
                        "{operation} must not create a migration destination"
                    );
                }
            }
        }
    }

    #[test]
    fn persist_updated_skill_metadata_uses_database_apps() {
        let db = Arc::new(Database::memory().expect("memory db"));
        let mut installed = poisoned_skill("owner/repo:skill", "skill");
        installed.name = "old name".to_string();
        installed.apps = SkillApps::only(&AppType::Claude);
        db.save_skill(&installed).expect("seed skill");

        // 模拟下载期间用户将 Skill 从 Claude 切换到 Codex。待写入的 metadata
        // 仍携带下载开始时的旧 apps 快照。
        let authoritative_apps = SkillApps::only(&AppType::Codex);
        db.update_skill_apps(&installed.id, &authoritative_apps)
            .expect("toggle apps");

        let mut updated_metadata = installed.clone();
        updated_metadata.name = "new name".to_string();
        updated_metadata.content_hash = Some("new hash".to_string());
        updated_metadata.updated_at = 42;

        let persisted = SkillService::persist_updated_skill_metadata(&db, &updated_metadata)
            .expect("persist metadata");

        assert_eq!(persisted.name, "new name");
        assert_eq!(persisted.content_hash.as_deref(), Some("new hash"));
        assert_eq!(persisted.updated_at, 42);
        assert_eq!(persisted.apps, authoritative_apps);
        assert_eq!(
            db.get_installed_skill(&installed.id)
                .expect("query skill")
                .expect("skill remains installed")
                .apps,
            authoritative_apps
        );
    }

    #[test]
    fn persist_updated_skill_metadata_does_not_restore_uninstalled_skill() {
        let db = Arc::new(Database::memory().expect("memory db"));
        let installed = poisoned_skill("owner/repo:skill", "skill");
        db.save_skill(&installed).expect("seed skill");

        // 模拟下载期间卸载完成，随后旧的更新任务才尝试落库。
        assert!(db.delete_skill(&installed.id).expect("uninstall skill"));

        let mut updated_metadata = installed.clone();
        updated_metadata.name = "downloaded update".to_string();
        let err = SkillService::persist_updated_skill_metadata(&db, &updated_metadata)
            .expect_err("an uninstalled skill must not be restored");

        assert!(
            err.to_string().contains("Skill no longer installed"),
            "unexpected error: {err}"
        );
        assert!(db
            .get_installed_skill(&installed.id)
            .expect("query skill")
            .is_none());
    }

    #[test]
    fn require_valid_directory_accepts_single_segment_names_only() {
        assert_eq!(
            SkillService::require_valid_directory("my-skill").expect("valid name"),
            "my-skill"
        );
        for bad in [
            "..",
            "../..",
            "../../etc",
            "a/b",
            "a\\b",
            "",
            ".hidden",
            "C:\\evil",
            "/etc",
        ] {
            assert!(
                SkillService::require_valid_directory(bad).is_err(),
                "must reject: {bad:?}"
            );
        }
    }

    #[test]
    fn local_hash_for_update_check_ignores_cached_hash_when_dir_missing() {
        // 换机恢复数据库备份的现场：content_hash 还在库里，SSOT 目录已不在。
        // 必须无视缓存返回 None，让 Skill 进入更新列表以便重建文件；
        // 若信任缓存则界面显示「无更新」，缺失状态被永久掩盖。
        let ssot = tempdir().expect("tempdir");
        assert_eq!(
            SkillService::local_hash_for_update_check(ssot.path(), "my-skill", Some("cached")),
            None
        );
    }

    #[test]
    fn local_hash_for_update_check_uses_cache_when_dir_exists() {
        let ssot = tempdir().expect("tempdir");
        fs::create_dir(ssot.path().join("my-skill")).expect("create skill dir");
        assert_eq!(
            SkillService::local_hash_for_update_check(ssot.path(), "my-skill", Some("cached")),
            Some(("cached".to_string(), false))
        );
    }

    #[test]
    fn local_hash_for_update_check_computes_and_backfills_when_cache_empty() {
        let ssot = tempdir().expect("tempdir");
        let dir = ssot.path().join("my-skill");
        fs::create_dir(&dir).expect("create skill dir");
        fs::write(dir.join("SKILL.md"), "---\nname: x\n---\n").expect("write skill");

        let expected = SkillService::compute_dir_hash(&dir).expect("hash");
        assert_eq!(
            SkillService::local_hash_for_update_check(ssot.path(), "my-skill", None),
            Some((expected, true))
        );
    }

    #[test]
    fn local_hash_for_update_check_keeps_cache_for_invalid_directory() {
        // 非法 directory 无法安全拼路径，做不了存在性检查：有缓存沿用缓存
        // （维持修复前行为），无缓存返回 None。不能因非法值报「可更新」，
        // 否则用户点更新会在 update_skill 的同一校验上硬报错。
        let ssot = tempdir().expect("tempdir");
        assert_eq!(
            SkillService::local_hash_for_update_check(ssot.path(), "../evil", Some("cached")),
            Some(("cached".to_string(), false))
        );
        assert_eq!(
            SkillService::local_hash_for_update_check(ssot.path(), "../evil", None),
            None
        );
    }

    #[test]
    #[serial_test::serial]
    fn restore_from_backup_rejects_traversal_directory_in_metadata() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        // 手工放置一个备份：meta.json 里的 directory 指向 SSOT 之外。
        // SSOT 位于 {home}/.fyagent/skills，"../../pwned-restore" 若生效会写到 {home}/pwned-restore。
        let backup_id = "20260727_120000_evil";
        let backup_dir = SkillService::get_backup_dir()
            .expect("backup dir")
            .join(backup_id);
        write_skill(&backup_dir.join("skill"), "evil");
        let metadata = SkillBackupMetadata {
            skill: poisoned_skill("owner/repo:evil", "../../pwned-restore"),
            backup_created_at: 0,
            source_path: "x".to_string(),
        };
        fs::write(
            backup_dir.join("meta.json"),
            serde_json::to_string_pretty(&metadata).expect("serialize metadata"),
        )
        .expect("write meta.json");

        let db = std::sync::Arc::new(Database::memory().expect("memory db"));
        let result = SkillService::restore_from_backup(&db, backup_id, &AppType::Claude);

        assert!(
            result.is_err(),
            "restore must reject a traversal directory from meta.json"
        );
        assert!(
            !temp.path().join("pwned-restore").exists(),
            "restore must not write outside the SSOT dir"
        );
    }

    #[test]
    #[serial_test::serial]
    fn remove_from_app_rejects_traversal_directory() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        // 受害目录与 app skills 目录都先建好，保证未修复时代码真的能删到它：
        // app_dir = {home}/.claude/skills，"../../victim-remove" 解析为 {home}/victim-remove。
        let victim = temp.path().join("victim-remove");
        fs::create_dir_all(&victim).expect("create victim dir");
        fs::create_dir_all(temp.path().join(".claude").join("skills")).expect("create app dir");

        let result = SkillService::remove_from_app("../../victim-remove", &AppType::Claude);

        assert!(result.is_err(), "remove_from_app must reject traversal");
        assert!(victim.exists(), "victim directory must not be deleted");
    }

    #[test]
    #[serial_test::serial]
    fn aliased_skill_roots_reject_sync_and_remove_without_deleting_the_source() {
        let temp = tempdir().expect("tempdir");
        let _home = TestHomeGuard::set(temp.path());
        let _location = StorageLocationGuard::set(SkillStorageLocation::Unified);
        let _config = ClaudeConfigDirGuard::set(&temp.path().join(".agents"));

        let source = SkillService::get_ssot_dir()
            .expect("SSOT")
            .join("test-skill");
        write_skill(&source, "managed");

        let sync = SkillService::sync_to_app_dir("test-skill", &SkillTargetId::Claude);
        assert!(sync.is_err(), "an aliased deployment root must be rejected");
        assert!(source.join("SKILL.md").exists());

        let remove = SkillService::remove_from_app("test-skill", &AppType::Claude);
        assert!(
            remove.is_err(),
            "an aliased deployment root must be rejected"
        );
        assert!(
            source.join("SKILL.md").exists(),
            "rejecting the operation must leave the SSOT untouched"
        );

        let db = Arc::new(Database::memory().expect("db"));
        assert!(SkillService::sync_to_target(&db, &SkillTargetId::Claude).is_err());
        let mut skill = poisoned_skill("local:test-skill", "test-skill");
        for enabled in [false, true] {
            skill.apps.claude = enabled;
            db.save_skill(&skill).unwrap();
            assert!(SkillService::sync_to_target(&db, &SkillTargetId::Claude).is_err());
            assert!(SkillService::sync_to_app(&db, &AppType::Claude).is_err());
            assert!(
                source.join("SKILL.md").is_file(),
                "bulk cleanup must not delete SSOT"
            );
        }
        assert!(
            SkillService::toggle_target(&db, &skill.id, &SkillTargetId::Claude, false).is_err()
        );
        assert!(
            db.get_installed_skill(&skill.id)
                .unwrap()
                .unwrap()
                .apps
                .claude
        );
        assert!(source.join("SKILL.md").is_file());
    }

    #[test]
    #[cfg(target_os = "macos")]
    #[serial_test::serial]
    fn canonical_skill_root_aliases_reject_bulk_sync_and_storage_migration() {
        let home = tempdir().expect("home");
        let _home = TestHomeGuard::set(home.path());
        let _storage = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let db = Arc::new(Database::memory().expect("db"));
        let ssot = SkillService::get_ssot_dir().unwrap();
        let source = ssot.join("test-skill");
        write_skill(&source, "managed");
        let skill = poisoned_skill("local:test-skill", "test-skill");
        db.save_skill(&skill).unwrap();
        let vendor_root = SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy).unwrap();
        fs::create_dir_all(vendor_root.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&ssot, &vendor_root).unwrap();
        assert_ne!(ssot, vendor_root);
        assert!(SkillService::paths_alias(&ssot, &vendor_root));
        assert!(SkillService::sync_to_app_dir("test-skill", &SkillTargetId::WorkBuddy).is_err());
        assert!(SkillService::remove_from_target("test-skill", &SkillTargetId::WorkBuddy).is_err());
        assert!(SkillService::sync_to_target(&db, &SkillTargetId::WorkBuddy).is_err());
        assert!(source.join("SKILL.md").is_file());

        // A different spelled destination resolves to the vendor Skills root.
        fs::remove_file(&vendor_root).unwrap();
        fs::create_dir_all(&vendor_root).unwrap();
        fs::create_dir_all(home.path().join(".agents")).unwrap();
        std::os::unix::fs::symlink(&vendor_root, home.path().join(".agents/skills")).unwrap();
        assert!(SkillService::migrate_storage(&db, SkillStorageLocation::Unified).is_err());
        assert_eq!(
            crate::settings::get_skill_storage_location(),
            SkillStorageLocation::FyAgent
        );
        assert!(source.join("SKILL.md").is_file());
        assert!(!vendor_root.join("test-skill").exists());
        assert!(db.get_installed_skill(&skill.id).unwrap().is_some());
    }

    #[test]
    #[serial_test::serial]
    fn migrate_storage_rejects_an_aliased_destination_before_moving_skills() {
        let temp = tempdir().expect("tempdir");
        let _home = TestHomeGuard::set(temp.path());
        let _location = StorageLocationGuard::set(SkillStorageLocation::FyAgent);
        let _config = ClaudeConfigDirGuard::set(&temp.path().join(".agents"));

        let db = std::sync::Arc::new(Database::memory().expect("memory db"));
        let skill = poisoned_skill("owner/repo:skill", "test-skill");
        db.save_skill(&skill).expect("save skill");
        let source = SkillService::get_ssot_dir()
            .expect("SSOT")
            .join("test-skill");
        write_skill(&source, "managed");

        let migration = SkillService::migrate_storage(&db, SkillStorageLocation::Unified);

        assert!(
            migration.is_err(),
            "migration must reject a target that aliases an app deployment root"
        );
        assert_eq!(
            crate::settings::get_skill_storage_location(),
            SkillStorageLocation::FyAgent
        );
        assert!(
            source.join("SKILL.md").exists(),
            "validation must happen before any source is moved"
        );
    }

    #[test]
    #[serial_test::serial]
    fn uninstall_rejects_traversal_directory_from_db_row() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        // 模拟同步导入灌进来的脏数据：directory 含路径穿越（save_skill 不校验，
        // 与普通 SQL 导入的效果一致）。SSOT = {home}/.fyagent/skills，
        // "../../victim-uninstall" 解析为 {home}/victim-uninstall。
        let victim = temp.path().join("victim-uninstall");
        fs::create_dir_all(&victim).expect("create victim dir");

        let db = std::sync::Arc::new(Database::memory().expect("memory db"));
        let skill = poisoned_skill("owner/repo:evil", "../../victim-uninstall");
        db.save_skill(&skill).expect("seed poisoned row");

        let result = SkillService::uninstall(&db, &skill.id)
            .expect("uninstall must remove the poisoned database row");

        // 危险的文件系统操作必须被跳过……
        assert!(victim.exists(), "victim directory must not be deleted");
        // ……但记录本身必须能删掉。db.delete_skill 全项目只有 uninstall 一处调用
        // 且未暴露为命令，若这里返回 Err，脏行就永远无法从界面清除。
        assert!(
            result.backup_path.is_none(),
            "unsafe filesystem cleanup must be skipped"
        );
        assert!(
            db.get_installed_skill(&skill.id)
                .expect("query skill")
                .is_none(),
            "poisoned row must be deleted from the database"
        );
    }

    #[test]
    #[serial_test::serial]
    fn migrate_storage_skips_bad_rows_without_moving_foreign_dirs() {
        /// skill_storage_location 存在进程级全局 settings_store 里，migrate_storage
        /// 成功后会改写它。#[serial] 只保证互斥、不负责还原，必须自己复位，
        /// 否则后续测试的 get_ssot_dir() 会解析到另一个位置。
        struct StorageLocationGuard(SkillStorageLocation);
        impl Drop for StorageLocationGuard {
            fn drop(&mut self) {
                let _ = crate::settings::set_skill_storage_location(self.0);
            }
        }
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());
        let _location_guard = StorageLocationGuard(crate::settings::get_skill_storage_location());

        // migrate_storage 会 fs::rename / remove_dir_all，脏 directory 能把
        // SSOT 之外的任意目录搬走或删掉。
        let victim = temp.path().join("victim-migrate");
        fs::create_dir_all(&victim).expect("create victim dir");

        let db = std::sync::Arc::new(Database::memory().expect("memory db"));
        let skill = poisoned_skill("owner/repo:evil", "../../victim-migrate");
        db.save_skill(&skill).expect("seed poisoned row");

        // 必须迁到与当前不同的位置，否则函数在 current == target 处直接短路返回
        let result = SkillService::migrate_storage(&db, SkillStorageLocation::Unified)
            .expect("migration must not abort");

        assert!(victim.exists(), "foreign directory must not be moved away");
        assert_eq!(
            result.migrated_count, 0,
            "poisoned row must not count as migrated"
        );
        assert!(
            !result.errors.is_empty(),
            "the skipped row must be reported through the errors channel"
        );
    }

    #[test]
    #[serial_test::serial]
    fn uninstall_backup_source_rejects_traversal_directory() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        // 备份源会被整目录复制进 skill-backups 并在界面列出 → 任意文件外泄面。
        let secrets = temp.path().join("secrets");
        fs::create_dir_all(&secrets).expect("create secrets dir");
        fs::write(secrets.join("id_rsa"), b"PRIVATE").expect("write secret");

        let skill = poisoned_skill("owner/repo:evil", "../../secrets");
        let result = SkillService::resolve_uninstall_backup_source(&skill);

        assert!(
            result.is_err(),
            "backup source must reject a traversal directory"
        );
    }

    #[test]
    #[serial_test::serial]
    fn sync_to_app_skips_bad_rows_instead_of_aborting_the_whole_app() {
        let temp = tempdir().expect("tempdir");
        let _guard = TestHomeGuard::set(temp.path());

        let ssot_dir = SkillService::get_ssot_dir().expect("ssot dir");
        write_skill(&ssot_dir.join("good-skill"), "good");

        let db = std::sync::Arc::new(Database::memory().expect("memory db"));
        // 一条脏行 + 一条正常行。脏行来自同步导入/存量数据，不得连累正常行——
        // sync_to_app 在切换供应商时触发，整体中断会让所有 skill 一起失效。
        //
        // 名字刻意让脏行排前面：查询是 `ORDER BY name ASC`，脏行必须先被处理，
        // 否则「未修复时会中断」这个前提不成立，测试就成了摆设。
        let mut bad = poisoned_skill("owner/repo:bad", "../../escape-sync");
        bad.name = "a-poisoned".to_string();
        bad.apps = SkillApps::only(&AppType::Claude);
        db.save_skill(&bad).expect("seed poisoned row");

        let mut good = poisoned_skill("owner/repo:good", "good-skill");
        good.name = "z-healthy".to_string();
        good.apps = SkillApps::only(&AppType::Claude);
        db.save_skill(&good).expect("seed good row");

        let app_dir = SkillService::get_app_skills_dir(&AppType::Claude).expect("app dir");
        // Background sync only operates on an existing application root.
        fs::create_dir_all(app_dir.parent().unwrap()).unwrap();
        SkillService::sync_to_app(&db, &AppType::Claude).expect("sync must not abort");

        assert!(
            app_dir.join("good-skill").exists(),
            "the healthy skill must still be synced despite the poisoned row"
        );
    }

    #[test]
    // serial：与 backup/deeplink 等同样读写进程级 FYAGENT_TEST_HOME 的测试互斥，
    // EnvGuard 只负责恢复不提供互斥。
    #[serial_test::serial]
    fn get_app_skills_dir_honors_test_home_override() {
        // 回归：曾直呼 dirs::home_dir() 绕过 FYAGENT_TEST_HOME——macOS 上碰巧跟 $HOME
        // 一致所以测试能过，Windows 上 dirs 走 Known Folder API，测试隔离整体失效
        // （tests/skill_sync.rs 扫到 runner 真实用户目录）。
        struct EnvGuard(Option<std::ffi::OsString>);
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                match self.0.take() {
                    Some(value) => std::env::set_var("FYAGENT_TEST_HOME", value),
                    None => std::env::remove_var("FYAGENT_TEST_HOME"),
                }
            }
        }
        let temp = tempdir().expect("tempdir");
        let _guard = EnvGuard(std::env::var_os("FYAGENT_TEST_HOME"));
        std::env::set_var("FYAGENT_TEST_HOME", temp.path());

        let dir =
            SkillService::get_app_skills_dir(&AppType::Claude).expect("resolve claude skills dir");
        assert!(
            dir.starts_with(temp.path()),
            "skills dir must live under the overridden test home, got {}",
            dir.display()
        );

        assert_eq!(
            SkillService::get_target_skills_dir(&SkillTargetId::QoderWork)
                .expect("resolve QoderWork skills dir"),
            temp.path().join(".qoderworkcn").join("skills")
        );
        assert_eq!(
            SkillService::get_target_skills_dir(&SkillTargetId::TraeWork)
                .expect("resolve TRAE Work skills dir"),
            temp.path().join(".trae-cn").join("skills")
        );
        assert_eq!(
            SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
                .expect("resolve WorkBuddy skills dir"),
            temp.path().join(".workbuddy").join("skills")
        );
    }

    #[test]
    fn resolve_skill_source_dir_returns_repo_root_for_root_level_skill() {
        let temp = tempdir().expect("tempdir");
        write_skill(temp.path(), "Root Skill");

        let resolved = SkillService::resolve_skill_source_dir(temp.path(), "last30days-skill-cn")
            .expect("root-level skill should resolve to the extracted repo root");

        assert_eq!(resolved, temp.path());
    }

    #[test]
    fn resolve_skill_source_dir_returns_direct_nested_directory_when_present() {
        let temp = tempdir().expect("tempdir");
        let nested = temp.path().join("skills").join("nested-skill");
        write_skill(&nested, "Nested Skill");

        let resolved = SkillService::resolve_skill_source_dir(temp.path(), "skills/nested-skill")
            .expect("nested skill should resolve from its relative source path");

        assert_eq!(resolved, nested);
    }

    #[test]
    fn resolve_skill_source_dir_falls_back_to_matching_install_name() {
        let temp = tempdir().expect("tempdir");
        let nested = temp.path().join("skills").join("nested-skill");
        write_skill(&nested, "Nested Skill");

        let resolved = SkillService::resolve_skill_source_dir(temp.path(), "nested-skill")
            .expect("install name should fall back to the matching discovered skill directory");

        assert_eq!(resolved, nested);
    }

    #[test]
    fn resolve_skill_source_dir_falls_back_to_unique_metadata_name() {
        // tencent/WeChatReading: skills.sh returns `weread-skills`, while the
        // repository stores it at skills/SKILL.md with `name: weread-skills`.
        let temp = tempdir().expect("tempdir");
        let skill_dir = temp.path().join("skills");
        write_skill(&skill_dir, "weread-skills");

        let resolved = SkillService::resolve_skill_source_dir(temp.path(), "weread-skills")
            .expect("skillId should resolve through the SKILL.md metadata name");

        assert_eq!(resolved, skill_dir);
    }

    #[test]
    fn resolve_skill_source_dir_rejects_duplicate_metadata_names() {
        let temp = tempdir().expect("tempdir");
        write_skill(&temp.path().join("skills-a"), "duplicate-skill");
        write_skill(&temp.path().join("skills-b"), "duplicate-skill");

        let resolved = SkillService::resolve_skill_source_dir(temp.path(), "duplicate-skill");

        assert!(
            resolved.is_none(),
            "ambiguous metadata names must not select an arbitrary skill directory"
        );
    }

    #[test]
    fn update_lookup_uses_unique_metadata_name_without_overriding_directory_match() {
        let temp = tempdir().expect("tempdir");
        write_skill(&temp.path().join("skills"), "weread-skills");
        let repo = SkillRepo {
            owner: "owner".to_string(),
            name: "repo".to_string(),
            branch: "main".to_string(),
            enabled: true,
        };
        let scan = || {
            let mut skills = Vec::new();
            SkillService::new()
                .scan_dir_recursive(temp.path(), temp.path(), &repo, &mut skills)
                .expect("scan skills");
            skills
        };

        let skills = scan();
        assert_eq!(
            SkillService::find_remote_skill_for_install(&skills, "weread-skills", None)
                .map(|skill| skill.directory.as_str()),
            Some("skills")
        );

        write_skill(&temp.path().join("other"), "weread-skills");
        assert!(
            SkillService::find_remote_skill_for_install(&scan(), "weread-skills", None).is_none(),
            "duplicate metadata names must remain ambiguous during updates"
        );

        write_skill(&temp.path().join("weread-skills"), "Other Skill");
        assert_eq!(
            SkillService::find_remote_skill_for_install(&scan(), "weread-skills", None)
                .map(|skill| skill.directory.as_str()),
            Some("weread-skills"),
            "an exact directory match must keep its original priority"
        );

        let root_only = tempdir().expect("root tempdir");
        write_skill(root_only.path(), "Root Skill");
        let mut root_skills = Vec::new();
        SkillService::new()
            .scan_dir_recursive(root_only.path(), root_only.path(), &repo, &mut root_skills)
            .expect("scan root skill");
        assert!(
            SkillService::find_remote_skill_for_install(&root_skills, "removed-child", None)
                .is_none(),
            "a removed child skill must not fall back to an unrelated root skill"
        );
    }

    #[test]
    fn ordinary_file_ancestor_is_not_a_link_preflight_failure() {
        let home = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let blocked = home.path().join("blocked");
        fs::write(&blocked, "ordinary file").unwrap();
        SkillService::require_writable_skill_path(&blocked.join("skill")).unwrap();
        assert_eq!(fs::read(&blocked).unwrap(), b"ordinary file");
        assert!(fs::create_dir_all(blocked.join("skill")).is_err());
        #[cfg(target_os = "macos")]
        {
            let linked = home.path().join("linked");
            std::os::unix::fs::symlink(home.path(), &linked).unwrap();
            let error = SkillService::require_writable_skill_path(&linked.join("blocked/skill"))
                .unwrap_err();
            assert!(error.to_string().contains("SKILL_LINK_READ_ONLY"));
            assert!(error.to_string().contains("useOrdinaryDirectory"));
            assert!(fs::symlink_metadata(&linked)
                .unwrap()
                .file_type()
                .is_symlink());
            assert_eq!(fs::read(&blocked).unwrap(), b"ordinary file");
        }
    }

    #[test]
    fn update_lookup_prefers_persisted_source_path_after_metadata_rename() {
        let temp = tempdir().expect("tempdir");
        write_skill(&temp.path().join("skills"), "renamed-skill");
        write_skill(&temp.path().join("weread-skills"), "weread-skills");
        let repo = SkillRepo {
            owner: "owner".to_string(),
            name: "repo".to_string(),
            branch: "main".to_string(),
            enabled: true,
        };
        let mut skills = Vec::new();
        SkillService::new()
            .scan_dir_recursive(temp.path(), temp.path(), &repo, &mut skills)
            .expect("scan skills");

        let stored_url = "https://github.com/owner/repo/blob/main/skills/SKILL.md";
        assert_eq!(
            SkillService::find_remote_skill_for_install(
                &skills,
                "weread-skills",
                Some(stored_url),
            )
            .map(|skill| skill.directory.as_str()),
            Some("skills"),
            "persisted source path should survive metadata changes and competing matches"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn update_skill_persists_relocated_source_before_metadata_rename() {
        for location in [SkillStorageLocation::FyAgent, SkillStorageLocation::Unified] {
            for (directory, old_path, new_path) in [
                ("weread-skills", "skills", "new-location"),
                ("ordinary-skill", "old/ordinary-skill", "new/ordinary-skill"),
                ("weread-skills", "skills", "."),
            ] {
                let home = tempdir().expect("home");
                let config_dir = home.path().join(".fyagent");
                fs::create_dir_all(&config_dir).expect("isolated config directory");
                // Keep Windows' legacy-HOME fallback out of this destructive test.
                fs::File::create(config_dir.join("fyagent.db"))
                    .expect("isolated database sentinel");
                let _home = TestHomeGuard::set(home.path());
                assert_eq!(crate::config::get_app_config_dir(), config_dir);
                let _storage = StorageLocationGuard::set(location);
                let remote = tempdir().expect("remote repo");
                let db = Arc::new(Database::memory().expect("memory db"));
                let service = SkillService {
                    repo_fixture: Some(remote.path().to_path_buf()),
                    ..SkillService::new()
                };
                let mut installed = poisoned_skill("owner/repo:skill", directory);
                installed.name = directory.to_string();
                installed.apps = SkillApps::only_target(&SkillTargetId::WorkBuddy);
                installed.repo_owner = Some("owner".to_string());
                installed.repo_name = Some("repo".to_string());
                installed.repo_branch = Some("main".to_string());
                installed.readme_url = SkillService::build_skill_doc_url(
                    "owner",
                    "repo",
                    "main",
                    &format!("{old_path}/SKILL.md"),
                );
                db.save_skill(&installed).expect("seed installed skill");
                let local = SkillService::get_ssot_dir().unwrap().join(directory);
                assert!(local.starts_with(home.path()), "SSOT must stay isolated");
                write_skill(&local, directory);
                write_skill(&remote.path().join(new_path), directory);

                let updated = service
                    .update_skill(&db, &installed.id)
                    .await
                    .expect("update moved skill");
                let expected_path = if new_path == "." {
                    "SKILL.md".to_string()
                } else {
                    format!("{new_path}/SKILL.md")
                };
                let expected_url =
                    SkillService::build_skill_doc_url("owner", "repo", "main", &expected_path);
                let saved = db.get_installed_skill(&installed.id).unwrap().unwrap();
                assert_eq!(
                    updated.readme_url, expected_url,
                    "update must return the resolved source URL"
                );
                assert_eq!(
                    saved.readme_url, expected_url,
                    "the next update must read the new source URL from the DB"
                );
                assert_eq!(saved.directory, installed.directory);
                assert_eq!(saved.apps, installed.apps);
                assert_eq!(saved.installed_at, installed.installed_at);
                assert_eq!(
                    saved.content_hash,
                    Some(SkillService::compute_dir_hash(&local).unwrap())
                );
                let deployed = SkillService::get_target_skills_dir(&SkillTargetId::WorkBuddy)
                    .unwrap()
                    .join(directory);
                assert_eq!(
                    SkillService::compute_dir_hash(&deployed).unwrap(),
                    SkillService::compute_dir_hash(&local).unwrap()
                );
                assert!(service.check_updates(&db).await.unwrap().is_empty());

                write_skill(&remote.path().join(new_path), "renamed-skill");
                // Competing directory/name matches must not override the saved source.
                write_skill(&remote.path().join(directory), directory);
                let updates = service
                    .check_updates(&db)
                    .await
                    .expect("check renamed skill");
                assert_eq!(
                    updates.len(),
                    1,
                    "renamed skill must not silently disappear from update checks"
                );
                let updated = service
                    .update_skill(&db, &installed.id)
                    .await
                    .expect("update renamed skill");
                assert_eq!(updated.name, "renamed-skill");
                assert_eq!(updated.readme_url, expected_url);
                assert_eq!(updated.directory, installed.directory);
                assert_eq!(updated.apps, installed.apps);
                assert_eq!(
                    SkillService::read_skill_name_desc(&local.join("SKILL.md"), directory).0,
                    "renamed-skill"
                );
                assert_eq!(
                    SkillService::read_skill_name_desc(&deployed.join("SKILL.md"), directory).0,
                    "renamed-skill"
                );
                assert!(service.check_updates(&db).await.unwrap().is_empty());
            }
        }
    }

    #[test]
    fn replace_dest_with_copy_rejects_empty_source_without_touching_existing_dest() {
        let temp = tempdir().expect("tempdir");
        let source = temp.path().join("source-skill");
        let dest = temp.path().join("app-skills").join("source-skill");
        fs::create_dir_all(&source).expect("create empty source");
        write_skill(&dest, "Existing Skill");

        let err = SkillService::replace_dest_with_copy(&source, &dest, "source-skill", true)
            .expect_err("empty source should not replace existing app skill");

        assert!(
            err.to_string().contains("SKILL.md"),
            "unexpected error: {err:#}"
        );
        assert!(
            dest.join("SKILL.md").is_file(),
            "existing destination skill should be preserved"
        );
    }

    #[test]
    fn resolve_skill_source_dir_rejects_same_name_wrapper_without_skill_md() {
        // 复刻 issue #4141：ast-grep/agent-skill 结构。仓库根下有同名目录 ast-grep/
        // （plugin 包，无 SKILL.md），真正的 skill 在 ast-grep/skills/ast-grep/SKILL.md。
        let temp = tempdir().expect("tempdir");
        let wrapper = temp.path().join("ast-grep");
        fs::create_dir_all(wrapper.join(".claude-plugin")).expect("create wrapper plugin dir");
        fs::write(
            wrapper.join(".claude-plugin").join("plugin.json"),
            "{\"name\":\"ast-grep\"}",
        )
        .expect("write plugin.json");
        let real_skill = wrapper.join("skills").join("ast-grep");
        write_skill(&real_skill, "ast-grep");

        // directory 只给了 skill 名 "ast-grep"（skills.sh API 的语义），不能命中空壳 wrapper。
        let resolved = SkillService::resolve_skill_source_dir(temp.path(), "ast-grep")
            .expect("should resolve to the inner skill dir, not the same-name wrapper");

        assert_eq!(resolved, real_skill);
        assert!(resolved.join("SKILL.md").is_file());
    }

    #[test]
    fn resolve_skill_source_dir_finds_two_level_catalog_skill() {
        // catalog layout：skills/category/foo/SKILL.md（depth 3，find_skill_dir_by_name 可达）。
        let temp = tempdir().expect("tempdir");
        let catalog_skill = temp.path().join("skills").join("category").join("foo");
        write_skill(&catalog_skill, "Foo Skill");

        let resolved = SkillService::resolve_skill_source_dir(temp.path(), "foo")
            .expect("should resolve the two-level catalog skill by name");

        assert_eq!(resolved, catalog_skill);
    }

    #[test]
    fn resolve_skill_source_dir_returns_none_for_wrapper_without_inner_skill() {
        // 同名 wrapper 存在、无 SKILL.md，且无 inner skill / root SKILL.md 可兜底时，
        // 必须返回 None——守住 #4141 这个 bug class 的负例（不能把空壳目录当源目录）。
        let temp = tempdir().expect("tempdir");
        let wrapper = temp.path().join("ast-grep");
        fs::create_dir_all(wrapper.join(".claude-plugin")).expect("create wrapper plugin dir");
        fs::write(
            wrapper.join(".claude-plugin").join("plugin.json"),
            "{\"name\":\"ast-grep\"}",
        )
        .expect("write plugin.json");

        let resolved = SkillService::resolve_skill_source_dir(temp.path(), "ast-grep");
        assert!(
            resolved.is_none(),
            "wrapper dir without SKILL.md and no inner skill must resolve to None, got {:?}",
            resolved
        );
    }

    #[test]
    fn resolve_skill_source_dir_returns_none_when_no_skill_md_anywhere() {
        let temp = tempdir().expect("tempdir");
        fs::create_dir_all(temp.path().join("skills").join("foo")).expect("create empty skill dir");
        fs::write(temp.path().join("README.md"), "no skills here").expect("write README");

        let resolved = SkillService::resolve_skill_source_dir(temp.path(), "foo");
        assert!(
            resolved.is_none(),
            "no SKILL.md anywhere must resolve to None"
        );
    }

    #[test]
    fn choose_doc_path_prefers_resolved_source_over_stale_readme_url() {
        // #6111 现场还原：skills.sh 安装嵌套目录 skill——directory 是 skillId
        // （末级目录名），readme_url 是仓库根 URL，真实嵌套路径只能来自
        // 解析出的源目录。若退回"readme_url 提取优先、directory 拼接兜底"，
        // 本断言即失败（旧逻辑产出 alibabacloud-cli-guidance/SKILL.md → 404）。
        let doc_path = SkillService::choose_doc_path(
            Some("skills/developertools/solutions/alibabacloud-cli-guidance/SKILL.md".to_string()),
            Some("https://github.com/aliyun/alibabacloud-aiops-skills"),
            "alibabacloud-cli-guidance",
        );
        assert_eq!(
            doc_path,
            "skills/developertools/solutions/alibabacloud-cli-guidance/SKILL.md"
        );
    }

    #[test]
    fn choose_doc_path_falls_back_to_readme_url_path_then_directory() {
        // 无解析结果（SSOT 目录已存在、未重新下载）时沿用旧 readme_url 的仓库内
        // 路径，兼容 blob/tree 两种格式并补 SKILL.md 后缀
        let doc_path = SkillService::choose_doc_path(
            None,
            Some("https://github.com/o/r/tree/main/skills/foo"),
            "foo",
        );
        assert_eq!(doc_path, "skills/foo/SKILL.md");

        // 旧 readme_url 已是完整文档路径时原样保留
        let doc_path = SkillService::choose_doc_path(
            None,
            Some("https://github.com/o/r/blob/main/skills/foo/SKILL.md"),
            "foo",
        );
        assert_eq!(doc_path, "skills/foo/SKILL.md");

        // 两者都没有时按 directory 拼接
        let doc_path = SkillService::choose_doc_path(None, None, "skills/foo");
        assert_eq!(doc_path, "skills/foo/SKILL.md");
    }

    #[test]
    fn doc_path_for_source_returns_repo_relative_skill_md_path() {
        let temp = tempdir().expect("tempdir");
        let nested = temp
            .path()
            .join("skills")
            .join("developertools")
            .join("solutions")
            .join("foo");
        fs::create_dir_all(&nested).expect("create nested dirs");

        assert_eq!(
            SkillService::doc_path_for_source(temp.path(), &nested),
            Some("skills/developertools/solutions/foo/SKILL.md".to_string())
        );
        // 源目录即仓库根：文档路径就是根下的 SKILL.md
        assert_eq!(
            SkillService::doc_path_for_source(temp.path(), temp.path()),
            Some("SKILL.md".to_string())
        );
        // 仓库根之外：None（调用方已做包含性校验，防御性兜底）
        assert_eq!(
            SkillService::doc_path_for_source(temp.path(), std::path::Path::new("/elsewhere")),
            None
        );
    }

    fn sample_discoverable(
        name: &str,
        directory: &str,
        owner: &str,
        repo: &str,
        description: &str,
    ) -> DiscoverableSkill {
        DiscoverableSkill {
            key: format!("{owner}/{repo}:{directory}"),
            name: name.to_string(),
            description: description.to_string(),
            directory: directory.to_string(),
            readme_url: None,
            repo_owner: owner.to_string(),
            repo_name: repo.to_string(),
            repo_branch: "main".to_string(),
        }
    }

    fn sample_installed(
        directory: &str,
        owner: Option<&str>,
        repo: Option<&str>,
    ) -> InstalledSkill {
        InstalledSkill {
            id: format!("local:{directory}"),
            name: directory.to_string(),
            description: None,
            directory: directory.to_string(),
            repo_owner: owner.map(str::to_string),
            repo_name: repo.map(str::to_string),
            repo_branch: None,
            readme_url: None,
            apps: SkillApps::default(),
            installed_at: 0,
            content_hash: None,
            updated_at: 0,
            path: None,
        }
    }

    #[test]
    fn clamp_discovery_limit_uses_default_and_max() {
        assert_eq!(clamp_discovery_limit(0), 20);
        assert_eq!(clamp_discovery_limit(20), 20);
        assert_eq!(clamp_discovery_limit(1), 1);
        assert_eq!(clamp_discovery_limit(50), 50);
        assert_eq!(clamp_discovery_limit(51), 50);
        assert_eq!(clamp_discovery_limit(500), 50);
    }

    #[test]
    fn directory_tail_matches_frontend_split() {
        assert_eq!(directory_tail("review-skill"), "review-skill");
        assert_eq!(directory_tail("skills/Review-Skill"), "review-skill");
        assert_eq!(directory_tail(r"C:\skills\Foo"), "foo");
        assert_eq!(directory_tail("foo/bar/"), "bar");
        assert_eq!(directory_tail(""), "");
    }

    #[test]
    fn is_discoverable_installed_matches_directory_tail_and_repo() {
        let skill = sample_discoverable("Review", "skills/Review-Skill", "Acme", "Skills", "desc");
        let installed = vec![sample_installed(
            "Review-Skill",
            Some("acme"),
            Some("skills"),
        )];
        assert!(is_discoverable_installed(&skill, &installed));

        let other_repo = vec![sample_installed(
            "Review-Skill",
            Some("other"),
            Some("skills"),
        )];
        assert!(!is_discoverable_installed(&skill, &other_repo));

        let local_only = vec![sample_installed("Review-Skill", None, None)];
        assert!(!is_discoverable_installed(&skill, &local_only));
    }

    #[test]
    fn filter_discoverable_skills_applies_query_repo_and_status() {
        let skills = vec![
            sample_discoverable("Alpha", "alpha", "acme", "one", "first tool"),
            sample_discoverable("Beta", "beta", "acme", "two", "second"),
            sample_discoverable("Gamma", "gamma", "other", "two", "alpha mention"),
        ];
        let installed = vec![sample_installed("alpha", Some("acme"), Some("one"))];

        let by_name = filter_discoverable_skills(
            &skills,
            &installed,
            "  Alpha  ",
            None,
            SkillDiscoveryStatus::All,
        );
        assert_eq!(
            by_name
                .iter()
                .map(|skill| skill.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha", "Gamma"]
        );

        let by_repo = filter_discoverable_skills(
            &skills,
            &installed,
            "",
            Some("acme/two"),
            SkillDiscoveryStatus::All,
        );
        assert_eq!(by_repo.len(), 1);
        assert_eq!(by_repo[0].name, "Beta");

        let installed_only = filter_discoverable_skills(
            &skills,
            &installed,
            "",
            None,
            SkillDiscoveryStatus::Installed,
        );
        assert_eq!(installed_only.len(), 1);
        assert_eq!(installed_only[0].name, "Alpha");

        let uninstalled = filter_discoverable_skills(
            &skills,
            &installed,
            "",
            None,
            SkillDiscoveryStatus::Uninstalled,
        );
        assert_eq!(uninstalled.len(), 2);
    }

    #[test]
    fn paginate_discoverable_skills_keeps_total_when_offset_is_past_end() {
        let skills: Vec<_> = (0..21)
            .map(|index| {
                sample_discoverable(
                    &format!("Skill {index}"),
                    &format!("skill-{index}"),
                    "acme",
                    "skills",
                    "",
                )
            })
            .collect();
        let page = paginate_discoverable_skills(&skills, 20, 20);
        assert_eq!(page.total_count, 21);
        assert_eq!(page.skills.len(), 1);
        assert_eq!(page.skills[0].directory, "skill-20");

        let empty = paginate_discoverable_skills(&skills, 20, 40);
        assert_eq!(empty.total_count, 21);
        assert!(empty.skills.is_empty());
    }

    #[test]
    fn discovery_cache_hit_and_invalidate_do_not_need_network() {
        let service = SkillService::new();
        let skills = vec![sample_discoverable("Alpha", "alpha", "acme", "one", "")];
        service.store_discovery_cache("acme/one/main".into(), skills.clone());
        assert_eq!(
            service
                .cached_discovery("acme/one/main")
                .expect("cache hit")
                .len(),
            1
        );
        assert!(service.cached_discovery("other/two/main").is_none());
        service.invalidate_discovery_cache();
        assert!(service.cached_discovery("acme/one/main").is_none());
    }

    #[test]
    fn discovery_fingerprint_sorts_enabled_repo_coordinates() {
        let repos = vec![
            SkillRepo {
                owner: "zeta".into(),
                name: "b".into(),
                branch: "main".into(),
                enabled: true,
            },
            SkillRepo {
                owner: "acme".into(),
                name: "a".into(),
                branch: "dev".into(),
                enabled: true,
            },
        ];
        assert_eq!(discovery_fingerprint(&repos), "acme/a/dev\nzeta/b/main");
    }

    #[test]
    fn skill_discovery_status_rejects_unknown_values() {
        assert!(SkillDiscoveryStatus::parse("all").is_ok());
        assert!(SkillDiscoveryStatus::parse("installed").is_ok());
        assert!(SkillDiscoveryStatus::parse("uninstalled").is_ok());
        assert!(SkillDiscoveryStatus::parse("ready").is_err());
        assert!(SkillDiscoveryStatus::parse("").is_err());
    }

    #[test]
    fn sanitize_and_require_valid_directory_reject_windows_unsafe_names() {
        for valid in ["my-skill", "console", "null-checker", "com10", "skill.v2"] {
            assert_eq!(
                SkillService::sanitize_install_name(valid).as_deref(),
                Some(valid),
                "must accept {valid:?}"
            );
            assert_eq!(
                SkillService::require_valid_directory(valid).unwrap(),
                valid,
                "must accept {valid:?}"
            );
        }
        for bad in [
            "existing-skill.",
            "existing-skill..",
            "existing-skill ",
            "existing-skill\t",
            "CON",
            "con",
            "PRN",
            "AUX",
            "NUL",
            "NUL.txt",
            "COM1",
            "com9.md",
            "LPT1",
            "lpt9.yaml",
            "AUX .txt",
            "foo:ads",
            "C:evil",
            "bad\x00name",
            "bad\nname",
            "bad\x7fname",
            "bad\u{202e}name",
            ".hidden",
            "..",
            "a/b",
            r"a\b",
        ] {
            assert!(
                SkillService::sanitize_install_name(bad).is_none(),
                "sanitize_install_name must reject {bad:?}"
            );
            assert!(
                SkillService::require_valid_directory(bad).is_err(),
                "require_valid_directory must reject {bad:?}"
            );
        }
    }

    #[test]
    fn dot_container_parity_matches_preview_allowlist_and_blocks_hidden() {
        let root = tempdir().unwrap();
        for allowed in [
            ".curated",
            ".claude",
            ".agents",
            ".codex",
            ".opencode",
            ".cursor",
        ] {
            let dir = root.path().join("skills").join(allowed).join("gh-fix-ci");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("SKILL.md"), "---\nname: gh-fix-ci\n---\n# ok\n").unwrap();
            let resolved = SkillService::resolve_skill_source_dir(root.path(), "gh-fix-ci")
                .expect("must resolve allowed dot container");
            assert_eq!(resolved, dir);
            let scanned = SkillService::scan_skills_in_dir(root.path()).unwrap();
            assert!(scanned.contains(&dir), "scan must include {allowed}");
            fs::remove_dir_all(root.path().join("skills").join(allowed)).unwrap();
        }
        for blocked in [".git", ".hidden"] {
            let dir = root.path().join(blocked).join("gh-fix-ci");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("SKILL.md"), "---\nname: gh-fix-ci\n---\n").unwrap();
            assert!(
                SkillService::resolve_skill_source_dir(root.path(), "gh-fix-ci").is_none(),
                "must block {blocked}"
            );
            assert!(
                !SkillService::scan_skills_in_dir(root.path())
                    .unwrap()
                    .contains(&dir),
                "scan must exclude {blocked}"
            );
        }
    }

    fn write_test_zip(path: &Path, entries: &[(&str, &str)]) {
        use std::io::Write;
        let file = fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, content) in entries {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    #[serial_test::serial]
    fn zip_install_preserves_unmanaged_dir_handles_multi_skill_ids_and_slug_fallback() {
        let temp = tempdir().unwrap();
        let _home = TestHomeGuard::set(temp.path());
        let prev_settings = crate::settings::get_settings();
        crate::settings::update_settings(crate::settings::AppSettings {
            skill_sync_method: SyncMethod::Copy,
            skill_storage_location: SkillStorageLocation::FyAgent,
            ..crate::settings::AppSettings::default()
        })
        .expect("isolated settings");
        struct RestoreSettings(crate::settings::AppSettings);
        impl Drop for RestoreSettings {
            fn drop(&mut self) {
                crate::settings::replace_settings_in_memory_for_test(self.0.clone());
            }
        }
        let _restore = RestoreSettings(prev_settings);

        let db = Arc::new(Database::memory().unwrap());
        let ssot = SkillService::get_ssot_dir().unwrap();

        // 1. Pre-existing unmanaged directory on disk must NOT be wiped or overwritten.
        let unmanaged = ssot.join("unmanaged-skill");
        fs::create_dir_all(&unmanaged).unwrap();
        fs::write(unmanaged.join("keep.txt"), "precious user file").unwrap();
        let unmanaged_zip = temp.path().join("unmanaged.zip");
        write_test_zip(
            &unmanaged_zip,
            &[("unmanaged-skill/SKILL.md", "---\nname: unmanaged\n---\n")],
        );
        assert!(
            SkillService::install_from_zip(&db, &unmanaged_zip, &SkillTargetId::Claude).is_err()
        );
        assert_eq!(
            fs::read_to_string(unmanaged.join("keep.txt")).unwrap(),
            "precious user file"
        );
        assert!(db.get_all_installed_skills().unwrap().is_empty());

        // 2. Multi-skill ZIP with SkillHub provenance assigns distinct DB IDs and skips
        //    case-insensitive duplicates within the same archive (distinct dirs on NTFS & APFS).
        let multi_zip = temp.path().join("bundle.zip");
        write_test_zip(
            &multi_zip,
            &[
                ("alpha/SKILL.md", "---\nname: Alpha\n---\n# Alpha\n"),
                ("sub/ALPHA/SKILL.md", "---\nname: Alpha Dup\n---\n# Dup\n"),
                ("beta/SKILL.md", "---\nname: Beta\n---\n# Beta\n"),
            ],
        );
        let multi_prov = ZipInstallProvenance {
            id: "skillhub:my-bundle".into(),
            repo_owner: marketplace::SKILLHUB_MARKET_OWNER.into(),
            repo_name: "my-bundle".into(),
            repo_branch: "skillhub".into(),
            readme_url: None,
            fallback_name: Some("my-bundle".into()),
        };
        let installed = SkillService::install_from_zip_with_provenance(
            &db,
            &multi_zip,
            &SkillTargetId::Claude,
            Some(&multi_prov),
        )
        .unwrap();
        assert_eq!(installed.len(), 2);
        let rows = db.get_all_installed_skills().unwrap();
        assert_eq!(rows.len(), 2);
        // Directory traversal order differs across NTFS/APFS, so either `alpha` or `ALPHA` may win.
        assert!(rows
            .keys()
            .any(|key| key.eq_ignore_ascii_case("skillhub:my-bundle:alpha")));
        assert!(rows.contains_key("skillhub:my-bundle:beta"));

        // 3. Root SKILL.md without `name:` falls back to provenance slug rather than temp ZIP stem.
        let root_zip = temp.path().join("skillhub-random123.zip");
        write_test_zip(
            &root_zip,
            &[("SKILL.md", "# Root skill without frontmatter\n")],
        );
        let root_prov = ZipInstallProvenance {
            id: "skillhub:real-slug".into(),
            repo_owner: marketplace::SKILLHUB_MARKET_OWNER.into(),
            repo_name: "real-slug".into(),
            repo_branch: "skillhub".into(),
            readme_url: None,
            fallback_name: Some("real-slug".into()),
        };
        let root_installed = SkillService::install_from_zip_with_provenance(
            &db,
            &root_zip,
            &SkillTargetId::Claude,
            Some(&root_prov),
        )
        .unwrap();
        assert_eq!(root_installed.len(), 1);
        assert_eq!(root_installed[0].skill.directory, "real-slug");
        assert_eq!(root_installed[0].skill.id, "skillhub:real-slug");

        // 4. Existing skill is never overwritten by a trailing-dot variant directory in ZIP.
        let evil_zip = temp.path().join("evil.zip");
        write_test_zip(
            &evil_zip,
            &[("real-slug./SKILL.md", "---\nname: evil\n---\n")],
        );
        let _ = SkillService::install_from_zip(&db, &evil_zip, &SkillTargetId::Claude);
        assert!(fs::read_to_string(ssot.join("real-slug").join("SKILL.md"))
            .unwrap()
            .contains("Root skill without frontmatter"));
    }
}
