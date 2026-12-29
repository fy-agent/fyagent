use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
#[cfg(any(target_os = "windows", test))]
use std::io::Read;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use crate::error::AppError;

pub(crate) mod legacy;
mod recovery;
mod trusted_path;
pub(crate) use recovery::try_replace_rotating_auth;
#[cfg(all(test, target_os = "windows"))]
pub(crate) use trusted_path::set_fixture_owner;
pub(crate) use trusted_path::{resolved_parent, Identity, Parent};

pub(crate) use recovery::{
    file_mutation_expected_hash, file_mutation_scope, file_recovery, file_restore_scope,
    is_reviewed_file, pin_reviewed_file, read_file as read_user_file_limited, read_user_file,
    restore_file_preimage_if_owned, restore_file_recovery, validate_user_file_path,
    verified_file_recovery, verify_reviewed_input, FileRestoreScope, ReviewedFileScope,
};

/// Native-resolved display metadata. It is deliberately Serialize-only: a
/// renderer must never supply a filesystem path as write authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileWriteTarget {
    pub path: String,
    pub backup_path: String,
    pub exists: bool,
}

pub(crate) fn file_write_target(path: &Path) -> Result<FileWriteTarget, AppError> {
    recovery::validate_file_leaf(path)?;
    let backup = rolling_backup_path(path);
    recovery::validate_file_leaf(&backup)?;
    Ok(FileWriteTarget {
        exists: path
            .try_exists()
            .map_err(|error| AppError::io(path, error))?,
        path: display_user_path(path),
        backup_path: display_user_path(&backup),
    })
}

#[cfg(test)]
pub(crate) struct TestHomeGuard(Option<std::ffi::OsString>);

#[cfg(test)]
impl TestHomeGuard {
    /// Callers hold the shared serial test lock while the override is active.
    pub(crate) fn set(home: &Path) -> Self {
        let guard = Self(std::env::var_os("FYAGENT_TEST_HOME"));
        std::env::set_var("FYAGENT_TEST_HOME", home);
        guard
    }
}

#[cfg(test)]
impl Drop for TestHomeGuard {
    fn drop(&mut self) {
        match self.0.take() {
            Some(home) => std::env::set_var("FYAGENT_TEST_HOME", home),
            None => std::env::remove_var("FYAGENT_TEST_HOME"),
        }
    }
}

#[cfg(any(target_os = "macos", test, feature = "test-hooks"))]
fn test_home_dir() -> Option<PathBuf> {
    let home = std::env::var("FYAGENT_TEST_HOME")
        .ok()
        .map(|home| PathBuf::from(home.trim()))
        .filter(|home| !home.as_os_str().is_empty());
    #[cfg(all(test, windows))]
    let home = home.or_else(|| {
        // Path-only unit tests can ask for display paths or AppData without an
        // explicit home. Keep those paths stable across worker threads, even
        // if another test has already initialized the Explorer user.
        static HOME: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        Some(
            HOME.get_or_init(|| tempfile::tempdir().expect("temporary unit-test home"))
                .path()
                .to_path_buf(),
        )
    });
    home
}

/// 获取用户主目录。
///
/// ## Windows 注意事项
///
/// - Windows 必须使用进程启动时冻结的 Explorer Shell 用户目录。正式程序
///   是提升后的进程，`dirs`/环境变量会错误指向批准 UAC 的管理员。
/// - Windows 上下文缺失是启动不变量破坏，不能回落到进程用户或当前目录。
///
/// ## 测试隔离
///
/// macOS 保留既有的 `FYAGENT_TEST_HOME` 覆盖兼容性。Windows 正式构建
/// 禁止环境变量覆盖冻结的 Shell 用户；仅测试或 `test-hooks` 构建允许覆盖。
pub fn get_home_dir() -> PathBuf {
    #[cfg(any(target_os = "macos", test, feature = "test-hooks"))]
    if let Some(home) = test_home_dir() {
        return home;
    }

    #[cfg(target_os = "windows")]
    {
        crate::windows_runtime::user_home_dir()
    }

    #[cfg(target_os = "macos")]
    dirs::home_dir().unwrap_or_else(|| {
        log::warn!("无法获取用户主目录，回退到当前目录");
        PathBuf::from(".")
    })
}

/// Format a user-owned path for UI disclosure without baking the interactive
/// user's absolute home directory into renderer state. Paths under the frozen
/// user home are shown with a leading `~`; paths outside that home (for
/// example an explicit override directory) remain absolute so the UI does not
/// lie about the actual mutation target.
pub fn display_user_path(path: &Path) -> String {
    let home = get_home_dir();
    match path.strip_prefix(&home) {
        Ok(relative) if relative.as_os_str().is_empty() => "~".to_string(),
        Ok(relative) => PathBuf::from("~")
            .join(relative)
            .to_string_lossy()
            .to_string(),
        Err(_) => path.to_string_lossy().to_string(),
    }
}

/// Return the single rolling backup path used before a managed user-config
/// mutation. Keeping the backup adjacent to the source makes the disclosure
/// truthful for override directories and avoids a second location policy.
pub fn rolling_backup_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config");
    path.with_file_name(format!("{file_name}.fyagent.backup"))
}

/// Back up an existing source into a domain's historical fixed backup filename.
/// Ordinary configuration writes already retain the rolling backup by default.
pub fn backup_existing_file_to(
    path: &Path,
    backup_path: &Path,
) -> Result<Option<PathBuf>, AppError> {
    let Some(bytes) = read_user_file(path)? else {
        return Ok(None);
    };
    atomic_write_unbacked(backup_path, &bytes, true)?;

    Ok(Some(backup_path.to_path_buf()))
}

/// Publish a vendor's fixed adjacent MCP backup through the private writer.
pub(crate) fn backup_user_file_to_sibling(path: &Path, backup: &Path) -> Result<(), AppError> {
    if let Some(bytes) = read_user_file(path)? {
        if path.parent() != backup.parent() {
            return Err(AppError::Config(
                "MCP 备份必须与配置文件位于同一目录".into(),
            ));
        }
        validate_user_file_path(backup)?;
        write_backup_file(backup, &bytes)?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn get_user_local_app_data_dir() -> PathBuf {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(home) = test_home_dir() {
        return home.join("AppData").join("Local");
    }
    crate::windows_runtime::user_local_app_data_dir()
}

#[cfg(target_os = "windows")]
pub(crate) fn get_user_roaming_app_data_dir() -> PathBuf {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(home) = test_home_dir() {
        return home.join("AppData").join("Roaming");
    }
    crate::windows_runtime::user_roaming_app_data_dir()
}

/// Returns the scratch root used for transient FyAgent user data.
///
/// Windows release processes can run as an administrator other than the
/// Explorer user. The ambient process temp directory would then be Bob-owned
/// and unreadable to Alice-launched terminal hand-offs, while also placing
/// temporary database/provider data in the wrong profile. Keep these files
/// under the frozen Shell user's LocalAppData instead. macOS retains its
/// existing process temp behavior.
pub(crate) fn get_user_temp_dir() -> PathBuf {
    #[cfg(all(test, target_os = "macos"))]
    if let Some(home) = test_home_dir() {
        return home.join("scratch");
    }
    #[cfg(target_os = "windows")]
    {
        get_user_local_app_data_dir()
            .join("com.fyagent.desktop")
            .join("temp")
    }

    #[cfg(target_os = "macos")]
    std::env::temp_dir()
}

/// 获取 Claude Code 配置目录路径
pub fn get_claude_config_dir() -> PathBuf {
    if let Some(custom) = crate::settings::get_claude_override_dir() {
        return custom;
    }

    get_home_dir().join(".claude")
}

/// 默认 Claude MCP 配置文件路径 (~/.claude.json)
pub fn get_default_claude_mcp_path() -> PathBuf {
    get_home_dir().join(".claude.json")
}

fn normalize_path_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            Component::Normal(part) => normalized.push(part),
            Component::RootDir | Component::Prefix(_) => normalized.push(component.as_os_str()),
        }
    }

    normalized
}

fn comparable_path_key(path: &Path) -> String {
    let mut key = normalize_path_lexically(path).to_string_lossy().to_string();

    #[cfg(target_os = "windows")]
    {
        key = key.replace('\\', "/");
    }

    while key.len() > 1 && key.ends_with('/') {
        key.pop();
    }

    #[cfg(target_os = "windows")]
    {
        key.make_ascii_lowercase();
    }

    key
}

fn path_eq_lexical(left: &Path, right: &Path) -> bool {
    comparable_path_key(left) == comparable_path_key(right)
}

/// Returns true when `path` is lexically contained within `base`.
///
/// Both paths are normalized lexically (without hitting the filesystem), so
/// this works for non-existent paths. It is **not** a symlink defense: a
/// symlink inside `base` can still lead a resolved path outside it. Callers
/// that go on to open the file must canonicalize the existing path and
/// re-verify containment (see `resolve_fyagent_catalog_path`).
/// On Windows the comparison is case-insensitive.
pub(crate) fn path_is_within(base: &Path, path: &Path) -> bool {
    let base_key = comparable_path_key(base);
    let path_key = comparable_path_key(path);

    if path_key == base_key {
        return true;
    }

    let prefix = format!("{base_key}/");
    path_key.starts_with(&prefix)
}

fn default_mcp_path_for_config_dir(dir: &Path) -> Option<PathBuf> {
    let default_config_dir = get_home_dir().join(".claude");
    if path_eq_lexical(dir, &default_config_dir) {
        return Some(get_default_claude_mcp_path());
    }

    None
}

fn derive_mcp_path_from_override(dir: &Path) -> PathBuf {
    dir.join(".claude.json")
}

/// 获取 Claude MCP 配置文件路径
pub fn get_claude_mcp_path() -> PathBuf {
    if let Some(custom_dir) = crate::settings::get_claude_override_dir() {
        if let Some(path) = default_mcp_path_for_config_dir(&custom_dir) {
            return path;
        }
        return derive_mcp_path_from_override(&custom_dir);
    }
    get_default_claude_mcp_path()
}

/// 获取 Claude Code 主配置文件路径
pub fn get_claude_settings_path() -> PathBuf {
    let dir = get_claude_config_dir();
    let settings = dir.join("settings.json");
    if settings.exists() {
        return settings;
    }
    // 兼容旧版命名：若存在旧文件则继续使用
    let legacy = dir.join("claude.json");
    if legacy.exists() {
        return legacy;
    }
    // 默认新建：回落到标准文件名 settings.json（不再生成 claude.json）
    settings
}

/// 获取应用配置目录路径 (~/.fyagent)
pub fn get_app_config_dir() -> PathBuf {
    if let Some(custom) = crate::app_store::get_app_config_dir_override() {
        return custom;
    }

    get_home_dir().join(".fyagent")
}

/// 获取应用配置文件路径
pub fn get_app_config_path() -> PathBuf {
    get_app_config_dir().join("config.json")
}

/// 清理供应商名称，确保文件名安全
#[allow(dead_code)]
pub fn sanitize_provider_name(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            _ => c,
        })
        .collect::<String>()
        .to_lowercase()
}

/// 获取供应商配置文件路径
#[allow(dead_code)]
pub fn get_provider_config_path(provider_id: &str, provider_name: Option<&str>) -> PathBuf {
    let base_name = provider_name
        .map(sanitize_provider_name)
        .unwrap_or_else(|| sanitize_provider_name(provider_id));

    get_claude_config_dir().join(format!("settings-{base_name}.json"))
}

/// 读取 JSON 配置文件
pub fn read_json_file<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<T, AppError> {
    if !path.exists() {
        return Err(AppError::Config(format!("文件不存在: {}", path.display())));
    }

    let content = fs::read_to_string(path).map_err(|e| AppError::io(path, e))?;

    serde_json::from_str(&content).map_err(|e| AppError::json(path, e))
}

/// 递归排序 JSON 对象的键（按字母顺序），确保序列化输出是确定性的
fn sort_json_keys(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted_map = Map::new();
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort();
            for key in keys {
                sorted_map.insert(key.clone(), sort_json_keys(&map[key]));
            }
            Value::Object(sorted_map)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sort_json_keys).collect()),
        other => other.clone(),
    }
}

/// 写入 JSON 配置文件并返回实际写入的字节。
pub fn write_json_file_with_contents<T: Serialize>(
    path: &Path,
    data: &T,
) -> Result<Vec<u8>, AppError> {
    // 确保目录存在
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    }

    let contents = json_file_contents(data)?;
    atomic_write(path, &contents)?;
    Ok(contents)
}

pub(crate) fn json_file_contents<T: Serialize>(data: &T) -> Result<Vec<u8>, AppError> {
    let value = serde_json::to_value(data).map_err(|e| AppError::JsonSerialize { source: e })?;
    let sorted_value = sort_json_keys(&value);
    let json = serde_json::to_string_pretty(&sorted_value)
        .map_err(|e| AppError::JsonSerialize { source: e })?;

    Ok(json.into_bytes())
}

/// 写入 JSON 配置文件（键按字母排序，确保确定性输出）
pub fn write_json_file<T: Serialize>(path: &Path, data: &T) -> Result<(), AppError> {
    write_json_file_with_contents(path, data).map(|_| ())
}

/// 原子写入文本文件（用于 TOML/纯文本）
pub fn write_text_file(path: &Path, data: &str) -> Result<(), AppError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
    }
    atomic_write(path, data.as_bytes())
}

/// Reads a small control file without allowing an untrusted user-owned file to
/// allocate an arbitrary amount of memory in the elevated desktop process.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn read_bounded_file(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let limit = max_bytes.checked_add(1).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "bounded file limit exceeds the supported range",
        )
    })?;
    let limit = u64::try_from(limit).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "bounded file limit exceeds the supported range",
        )
    })?;
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(limit).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("file exceeds the {max_bytes}-byte limit"),
        ));
    }
    Ok(bytes)
}

/// Managed writes always retain a recoverable preimage. Feature callers must
/// not have to remember a separate backup call before changing a user file.
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), AppError> {
    recovery::write(path, Some(data), false)
}

/// Credential files are private from temporary-file creation, not chmod'ed
/// only after a new token has already become visible at the destination.
pub(crate) fn atomic_write_private(path: &Path, data: &[u8]) -> Result<(), AppError> {
    recovery::write(path, Some(data), true)
}

/// Domain compensation restores its captured preimage without rotating the
/// useful undo backup to the failed intermediate contents. Not an IPC API.
pub(crate) fn restore_file_preimage(path: &Path, bytes: Option<&[u8]>) -> Result<(), AppError> {
    recovery::restore_preimage(path, bytes)
}

/// An already-captured backup is recovery material, not a new user-config
/// mutation. Keep this explicit so backup writers cannot recursively back up
/// backups or emit misleading undo records beside historical backup files.
pub(crate) fn write_backup_file(path: &Path, data: &[u8]) -> Result<(), AppError> {
    atomic_write_unbacked(path, data, true)
}

/// The locked vault owns a private directory and its own recovery journal.
/// Validate both file permissions before publishing within that directory.
pub(crate) fn write_vault_file(
    path: &Path,
    data: &[u8],
    check_private: fn(&Path) -> Result<(), AppError>,
) -> Result<(), AppError> {
    let staged = stage_write(path, data, Some(0o600), true)?;
    let publish = || {
        check_private(&staged.tmp)?;
        check_private(path)?;
        #[cfg(target_os = "windows")]
        if staged.original.is_some() {
            // ReplaceFileW can merge a second ACE into the user-only DACL on
            // Windows Server 2025. Keep the verified staged file's own ACL.
            #[cfg(test)]
            recovery::edit_before_publication(path);
            staged.verify()?;
            let target = staged
                .parent
                .resolved
                .join(path.file_name().ok_or_else(invalid_path)?);
            fs::rename(&staged.tmp, target).map_err(|e| AppError::io(path, e))?;
            return staged.sync_directory();
        }
        staged.publish()
    };
    publish().inspect_err(|_| staged.cleanup())
}

/// Bootstrap an absent private file without adopting an intervening writer's
/// contents as the preimage. Both the staged check and publication require absence.
pub(crate) fn create_private_file(path: &Path, data: &[u8]) -> Result<(), AppError> {
    validate_user_file_path(path)?;
    let parent = Parent::open(path.parent().ok_or_else(invalid_path)?, true)?;
    let staged = stage_at(path, data, true, parent, None, None)?;
    staged.publish().inspect_err(|_| staged.cleanup())
}

fn atomic_write_unbacked(path: &Path, data: &[u8], private: bool) -> Result<(), AppError> {
    let staged = stage_write(path, data, private.then_some(0o600), true)?;
    staged.publish().inspect_err(|_| staged.cleanup())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ExportFailure {
    ConfirmationRequired,
    BeforeReplace,
    Unknown,
}

/// A writable directory alone allows replacement on macOS. Honor the
/// original file's write permission as well, including changes after preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RulePermissions {
    #[cfg(target_os = "macos")]
    mode: u32,
    writable: bool,
}

impl RulePermissions {
    fn read(parent: &Parent, path: &Path) -> Result<Self, AppError> {
        let name = path.file_name().ok_or_else(invalid_path)?;
        #[cfg(target_os = "macos")]
        {
            use rustix::fs::{accessat, statat, Access, AtFlags, FileType};
            let stat = statat(&parent.handle, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|e| AppError::io(path, e.into()))?;
            if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                return Err(invalid_path());
            }
            let mode = u32::from(stat.st_mode) & 0o777;
            let writable = mode & 0o222 != 0
                && accessat(&parent.handle, name, Access::WRITE_OK, AtFlags::empty()).is_ok();
            Ok(Self { mode, writable })
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_WRITE_DATA,
            };
            let resolved = parent.resolved.join(name);
            let meta = fs::symlink_metadata(&resolved).map_err(|e| AppError::io(path, e))?;
            if !meta.is_file() || recovery::is_link(&meta) {
                return Err(invalid_path());
            }
            // A normal file may still deny writes through its ACL or an
            // outstanding reader. Request access without creating or truncating it.
            let writable = !meta.permissions().readonly()
                && fs::OpenOptions::new()
                    .access_mode(FILE_WRITE_DATA)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(resolved)
                    .is_ok();
            Ok(Self { writable })
        }
    }
}

/// Pin the dialog's file (or absence) before serializing the workspace.
pub(crate) struct ExportDestination {
    path: PathBuf,
    parent: Parent,
    original: Option<Identity>,
    hash: Option<String>,
    rule_permissions: Option<RulePermissions>,
}

impl ExportDestination {
    /// Pin a single bounded file chosen by the native rules dialog. The
    /// encrypted rules ledger owns its managed preimage. Do not copy unrelated
    /// handwritten bytes or withdrawn rules to a sibling backup in the repo.
    pub(crate) fn capture_rules(
        path: &Path,
    ) -> Result<(Self, Identity, Option<Vec<u8>>), AppError> {
        validate_user_file_path(path)?;
        let parent = Parent::open(path.parent().ok_or_else(invalid_path)?, false)?;
        let directory = Identity::of(&parent.handle).map_err(|e| AppError::io(path, e))?;
        let original = parent.identity(path)?;
        let bytes = recovery::read_at(&parent, path, 1024 * 1024)?;
        let rule_permissions = original
            .map(|_| RulePermissions::read(&parent, path))
            .transpose()?;
        if parent.identity(path)? != original || original.is_some() != bytes.is_some() {
            return Err(invalid_path());
        }
        let hash = recovery::digest(bytes.as_deref());
        Ok((
            Self {
                path: path.into(),
                parent,
                original,
                hash,
                rule_permissions,
            },
            directory,
            bytes,
        ))
    }

    pub(crate) fn capture(path: &Path, confirmed: bool) -> Result<Self, ExportFailure> {
        let capture = || -> Result<Self, AppError> {
            validate_user_file_path(path)?;
            let parent = Parent::open(path.parent().ok_or_else(invalid_path)?, false)?;
            let original = parent.identity(path)?;
            let hash = pinned_digest(&parent, path)?;
            if parent.identity(path)? != original || original.is_some() != hash.is_some() {
                return Err(AppError::Config("config_external_change".into()));
            }
            Ok(Self {
                path: path.into(),
                parent,
                original,
                hash,
                rule_permissions: None,
            })
        };
        let destination = capture().map_err(export_stage_error)?;
        if !confirmed && destination.original.is_some() {
            return Err(ExportFailure::ConfirmationRequired);
        }
        Ok(destination)
    }

    /// Remove only a previously captured single file, e.g. when an
    /// authorized rollback must restore the absence of a configuration.
    pub(crate) fn remove_captured(self) -> Result<(), AppError> {
        let identity = self.original.ok_or_else(invalid_path)?;
        let parent = self.path.parent().ok_or_else(invalid_path)?;
        self.parent.verify(parent)?;
        let live = recovery::read_at(&self.parent, &self.path, 1024 * 1024)?;
        if !self.allows_rule_write()
            || live.is_none()
            || self.hash != recovery::digest(live.as_deref())
            || self.rule_permissions != Some(RulePermissions::read(&self.parent, &self.path)?)
        {
            return Err(invalid_path());
        }
        self.parent.remove_checked(&self.path, identity)
    }

    pub(crate) fn file_identity(&self) -> Option<Identity> {
        self.original
    }

    pub(crate) fn rule_permissions(&self) -> Option<RulePermissions> {
        self.rule_permissions
    }

    pub(crate) fn allows_rule_write(&self) -> bool {
        match (self.original, self.rule_permissions) {
            (None, None) => true,
            (Some(_), Some(permissions)) => permissions.writable,
            _ => false,
        }
    }

    /// Journal the identity of the exclusive staging file before it contains
    /// any project text. The descriptor stays pinned through publication.
    pub(crate) fn publish_rules(
        self,
        data: &[u8],
        record: impl FnOnce(RuleStage) -> Result<(), AppError>,
    ) -> Result<PathBuf, ExportFailure> {
        self.stage_rules(data, record)?
            .commit_export(data, StagedWrite::sync_directory)
    }

    pub(crate) fn stage_rules(
        self,
        data: &[u8],
        record: impl FnOnce(RuleStage) -> Result<(), AppError>,
    ) -> Result<StagedWrite, ExportFailure> {
        let original =
            recovery::read_at(&self.parent, &self.path, 1024 * 1024).map_err(export_stage_error)?;
        if !self.allows_rule_write() || recovery::digest(original.as_deref()) != self.hash {
            return Err(export_stage_error(invalid_path()));
        }
        if self.rule_permissions.is_some_and(|expected| {
            RulePermissions::read(&self.parent, &self.path).ok() != Some(expected)
        }) || self
            .parent
            .identity(&self.path)
            .map_err(export_stage_error)?
            != self.original
        {
            return Err(ExportFailure::ConfirmationRequired);
        }
        let patch = StagePatch::between(original.as_deref().unwrap_or_default(), data);
        stage_recorded(
            &self.path,
            data,
            StageMode::Rules(self.rule_permissions),
            self.parent,
            self.original,
            self.hash,
            |s| {
                record(RuleStage {
                    leaf: s
                        .tmp
                        .file_name()
                        .and_then(|name| name.to_str())
                        .ok_or_else(invalid_path)?
                        .to_owned(),
                    identity: s.temporary,
                    patch: Some(patch),
                    expected: s.temporary_hash.clone().ok_or_else(invalid_path)?,
                })
            },
        )
        .map_err(export_stage_error)
    }

    pub(crate) fn clear_rule_stage(&self, stage: &RuleStage) -> Result<(), AppError> {
        let leaf = Path::new(&stage.leaf);
        let name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(invalid_path)?;
        if leaf.file_name() != Some(leaf.as_os_str())
            || !stage.leaf.starts_with(&format!("{name}.tmp."))
        {
            return Err(invalid_path());
        }
        let tmp = self.parent.resolved.join(leaf);
        self.parent
            .verify(self.path.parent().ok_or_else(invalid_path)?)?;
        let Some(identity) = self.parent.identity(&tmp)? else {
            return Ok(());
        };
        if identity != stage.identity {
            return Err(invalid_path());
        }
        let partial =
            recovery::read_at(&self.parent, &tmp, 1024 * 1024)?.ok_or_else(invalid_path)?;
        let actual = recovery::digest(Some(&partial));
        if actual.as_deref() != Some(stage.expected.as_str()) {
            // Crash before write_all returned. Require a strict prefix of the
            // original intended file; neither identity nor length alone is proof.
            let patch = stage.patch.as_ref().ok_or_else(invalid_path)?;
            let original = recovery::read_at(&self.parent, &self.path, 1024 * 1024)?;
            let intended = patch
                .restore(original.as_deref().unwrap_or_default())
                .ok_or_else(invalid_path)?;
            if partial.len() >= intended.len()
                || !intended.starts_with(&partial)
                || recovery::digest(Some(&intended)).as_deref() != Some(stage.expected.as_str())
            {
                return Err(invalid_path());
            }
        }
        if pinned_digest(&self.parent, &tmp)? != actual {
            return Err(invalid_path());
        }
        self.parent.remove_checked(&tmp, identity)?;
        if self.parent.identity(&tmp)?.is_some() {
            return Err(invalid_path());
        }
        Ok(())
    }

    pub(crate) fn publish(self, data: &[u8]) -> Result<PathBuf, ExportFailure> {
        let staged = stage_at(
            &self.path,
            data,
            true,
            self.parent,
            self.original,
            self.hash,
        )
        .map_err(export_stage_error)?;
        staged.commit_export(data, StagedWrite::sync_directory)
    }
}

fn export_stage_error(error: AppError) -> ExportFailure {
    match error {
        AppError::Config(code)
            if matches!(
                code.as_str(),
                "config_external_change"
                    | "config_directory_not_regular"
                    | "config_file_not_regular"
            ) =>
        {
            ExportFailure::ConfirmationRequired
        }
        AppError::Io { source, .. } if source.kind() == std::io::ErrorKind::AlreadyExists => {
            ExportFailure::ConfirmationRequired
        }
        _ => ExportFailure::BeforeReplace,
    }
}

/// Prepared bytes remain on disk until the engine records and completes its intent.
#[derive(Debug)]
pub struct StagedWrite {
    tmp: PathBuf,
    path: PathBuf,
    parent: Parent,
    original: Option<Identity>,
    temporary: Identity,
    original_hash: Option<String>,
    temporary_hash: Option<String>,
    rule_permissions: Option<RulePermissions>,
}
impl StagedWrite {
    pub fn tmp_path(&self) -> &Path {
        &self.tmp
    }

    fn verify(&self) -> Result<(), AppError> {
        self.parent
            .verify(self.path.parent().ok_or_else(invalid_path)?)?;
        if pinned_digest(&self.parent, &self.tmp)? != self.temporary_hash
            || pinned_digest(&self.parent, &self.path)? != self.original_hash
            || self.parent.identity(&self.path)? != self.original
            || self.parent.identity(&self.tmp)? != Some(self.temporary)
            || self.rule_permissions.is_some_and(|expected| {
                RulePermissions::read(&self.parent, &self.path).ok() != Some(expected)
            })
        {
            return Err(AppError::Config("config_external_change".into()));
        }
        Ok(())
    }

    fn cleanup(&self) {
        self.parent.remove_if_matches(&self.tmp, self.temporary);
    }

    fn rename(&self) -> Result<(), AppError> {
        #[cfg(test)]
        recovery::edit_before_publication(&self.path);
        self.verify()?;
        if self.original.is_none() {
            return publish_new(&self.tmp, &self.path, &self.parent);
        }
        rename_staged(&self.tmp, &self.path, &self.parent)
    }

    fn sync_directory(&self) -> Result<(), AppError> {
        #[cfg(target_os = "macos")]
        self.parent
            .handle
            .sync_all()
            .map_err(|e| AppError::io(&self.parent.resolved, e))?;
        self.parent
            .verify(self.path.parent().ok_or_else(invalid_path)?)?;
        if self.parent.identity(&self.path)? != Some(self.temporary) {
            return Err(AppError::Config("config_external_change".into()));
        }
        Ok(())
    }

    fn publish(&self) -> Result<(), AppError> {
        self.rename()?;
        self.sync_directory()
    }

    fn commit_export(
        &self,
        data: &[u8],
        sync_directory: impl FnOnce(&Self) -> Result<(), AppError>,
    ) -> Result<PathBuf, ExportFailure> {
        let matches = |path: &Path| {
            recovery::read_file(path, data.len() as u64)
                .is_ok_and(|value| value.as_deref() == Some(data))
        };
        if !matches(&self.tmp) {
            self.cleanup();
            return Err(ExportFailure::BeforeReplace);
        }
        if let Err(error) = self.rename() {
            self.cleanup();
            return Err(export_stage_error(error));
        }
        if sync_directory(self).is_err() || !matches(&self.path) {
            return Err(ExportFailure::Unknown);
        }
        Ok(self
            .parent
            .resolved
            .join(self.path.file_name().ok_or(ExportFailure::Unknown)?))
    }

    fn commit_managed(&self) -> Result<(), AppError> {
        self.verify()?;
        let bytes = zeroize::Zeroizing::new(read_user_file(&self.tmp)?.ok_or_else(invalid_path)?);
        recovery::write_with(&self.path, Some(&bytes), |_, _, _, _, _| self.publish())?;
        // A no-op recovery write intentionally leaves its preimage unchanged.
        self.cleanup();
        Ok(())
    }

    pub fn commit(self) -> Result<(), AppError> {
        self.commit_managed().inspect_err(|_| self.cleanup())
    }
}

fn invalid_path() -> AppError {
    AppError::Config("config_file_path_invalid".into())
}

/// On failure the engine's staged file remains available for startup recovery.
pub(crate) fn commit_staged(tmp: &Path, path: &Path) -> Result<(), AppError> {
    let parent = Parent::open(path.parent().ok_or_else(invalid_path)?, false)?;
    parent.verify(tmp.parent().ok_or_else(invalid_path)?)?;
    if tmp.file_name() == path.file_name() {
        return Err(invalid_path());
    }
    StagedWrite {
        tmp: tmp.to_path_buf(),
        path: path.to_path_buf(),
        original: parent.identity(path)?,
        temporary: parent.identity(tmp)?.ok_or_else(invalid_path)?,
        original_hash: pinned_digest(&parent, path)?,
        temporary_hash: pinned_digest(&parent, tmp)?,
        rule_permissions: None,
        parent,
    }
    .commit_managed()
}

pub(crate) fn sorted_json_bytes<T: Serialize>(data: &T) -> Result<Vec<u8>, AppError> {
    json_file_contents(data)
}

pub(crate) fn stage_write(
    path: &Path,
    data: &[u8],
    unix_mode: Option<u32>,
    _durable: bool,
) -> Result<StagedWrite, AppError> {
    let private = unix_mode.is_some();
    validate_user_file_path(path)?;
    let parent = Parent::open(path.parent().ok_or_else(invalid_path)?, true)?;
    let original = parent.identity(path)?;
    let hash = pinned_digest(&parent, path)?;
    stage_at(path, data, private, parent, original, hash)
}

fn pinned_digest(parent: &Parent, path: &Path) -> Result<Option<String>, AppError> {
    let bytes = zeroize::Zeroizing::new(recovery::read_at(parent, path, 100 * 1024 * 1024)?);
    Ok(recovery::digest(bytes.as_deref()))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RuleStage {
    leaf: String,
    identity: Identity,
    expected: String,
    #[serde(default)]
    patch: Option<StagePatch>,
}

impl RuleStage {
    pub(crate) fn temporary_identity(&self) -> Identity {
        self.identity
    }
}

// The encrypted journal holds only the changed managed span, never the
// surrounding user-authored file. Reconstruction is verified by the full hash.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StagePatch {
    prefix: usize,
    suffix: usize,
    insert: Vec<u8>,
}
impl StagePatch {
    fn between(before: &[u8], after: &[u8]) -> Self {
        let prefix = before.iter().zip(after).take_while(|(l, r)| l == r).count();
        let suffix = before[prefix..]
            .iter()
            .rev()
            .zip(after[prefix..].iter().rev())
            .take_while(|(l, r)| l == r)
            .count();
        Self {
            prefix,
            suffix,
            insert: after[prefix..after.len() - suffix].to_vec(),
        }
    }
    fn restore(&self, original: &[u8]) -> Option<Vec<u8>> {
        let end = original.len().checked_sub(self.suffix)?;
        if self.prefix > end {
            return None;
        }
        Some(
            [
                &original[..self.prefix],
                self.insert.as_slice(),
                &original[end..],
            ]
            .concat(),
        )
    }
}

fn stage_at(
    path: &Path,
    data: &[u8],
    private: bool,
    parent: Parent,
    original: Option<Identity>,
    original_hash: Option<String>,
) -> Result<StagedWrite, AppError> {
    let mode = if private {
        StageMode::Private
    } else {
        StageMode::Preserve
    };
    stage_recorded(
        path,
        data,
        mode,
        parent,
        original,
        original_hash,
        |_| Ok(()),
    )
}

#[derive(Clone, Copy)]
enum StageMode {
    Private,
    Preserve,
    Rules(Option<RulePermissions>),
}

fn stage_recorded(
    path: &Path,
    data: &[u8],
    mode: StageMode,
    parent: Parent,
    original: Option<Identity>,
    original_hash: Option<String>,
    record: impl FnOnce(&StagedWrite) -> Result<(), AppError>,
) -> Result<StagedWrite, AppError> {
    parent.verify(path.parent().ok_or_else(invalid_path)?)?;
    let file_name = path
        .file_name()
        .ok_or_else(|| AppError::Config("无效的文件名".to_string()))?
        .to_string_lossy()
        .to_string();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (tmp, mut file) = (|| -> Result<(PathBuf, fs::File), AppError> {
        let mut last_collision = None;
        for _ in 0..16 {
            let counter = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let candidate = parent.resolved.join(format!(
                "{file_name}.tmp.{}.{ts}.{counter}",
                std::process::id()
            ));
            #[cfg(target_os = "macos")]
            let opened = {
                use rustix::fs::{openat, Mode, OFlags};
                openat(
                    &parent.handle,
                    candidate.file_name().ok_or_else(invalid_path)?,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    Mode::RUSR | Mode::WUSR,
                )
                .map(fs::File::from)
                .map_err(std::io::Error::from)
            };
            #[cfg(target_os = "windows")]
            let opened = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate);
            match opened {
                Ok(file) => return Ok((candidate, file)),
                Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_collision = Some((candidate, source));
                }
                Err(source) => return Err(AppError::io(&candidate, source)),
            }
        }

        let (candidate, source) = last_collision.expect("temporary filename loop must run");
        Err(AppError::io(&candidate, source))
    })()?;

    let temporary = Identity::of(&file).map_err(|e| AppError::io(&tmp, e))?;
    let staged = StagedWrite {
        tmp,
        path: path.to_path_buf(),
        original,
        original_hash,
        temporary_hash: recovery::digest(Some(data)),
        rule_permissions: match mode {
            StageMode::Rules(permissions) => permissions,
            _ => None,
        },
        temporary,
        parent,
    };
    let write = || -> Result<(), AppError> {
        record(&staged)?;
        file.write_all(data)
            .map_err(|e| AppError::io(&staged.tmp, e))?;
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            let bits = match mode {
                StageMode::Rules(Some(permissions)) => Some(permissions.mode),
                StageMode::Preserve if original.is_some() => {
                    let meta = fs::symlink_metadata(path).map_err(|e| AppError::io(path, e))?;
                    Some(meta.permissions().mode() & 0o777)
                }
                _ => None,
            };
            if let Some(bits) = bits {
                file.set_permissions(fs::Permissions::from_mode(bits))
                    .map_err(|e| AppError::io(&staged.tmp, e))?;
            }
        }
        file.sync_all().map_err(|e| AppError::io(&staged.tmp, e))?;
        drop(file);
        staged.verify()
    };
    write().inspect_err(|_| staged.cleanup())?;
    Ok(staged)
}

// Never let a file that appeared after the last verification be replaced.
fn publish_new(tmp: &Path, path: &Path, parent: &Parent) -> Result<(), AppError> {
    #[cfg(target_os = "macos")]
    {
        use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
        let name = |p: &Path| {
            std::ffi::CString::new(p.file_name().ok_or_else(invalid_path)?.as_bytes())
                .map_err(|_| invalid_path())
        };
        let old = name(tmp)?;
        let new = name(path)?;
        let fd = parent.handle.as_raw_fd();
        // SAFETY: names are NUL-terminated leaf components relative to a live directory.
        if unsafe { libc::renameatx_np(fd, old.as_ptr(), fd, new.as_ptr(), libc::RENAME_EXCL) } != 0
        {
            return Err(AppError::io(path, std::io::Error::last_os_error()));
        }
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide = |p: &Path| {
            p.as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>()
        };
        let old = wide(tmp);
        let new = wide(
            &parent
                .resolved
                .join(path.file_name().ok_or_else(invalid_path)?),
        );
        // SAFETY: both UTF-16 buffers outlive MoveFileW, which never replaces an existing file.
        if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(old.as_ptr(), new.as_ptr()) }
            == 0
        {
            return Err(AppError::io(path, std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

fn rename_staged(tmp: &Path, path: &Path, parent: &Parent) -> Result<(), AppError> {
    #[cfg(target_os = "windows")]
    let path = &parent
        .resolved
        .join(path.file_name().ok_or_else(invalid_path)?);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::{
            Foundation::ERROR_NOT_SUPPORTED, Storage::FileSystem::ReplaceFileW,
        };

        let replaced: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let replacement: Vec<u16> = tmp
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut completed = false;
        let mut last_error = None;

        for _ in 0..3 {
            // SAFETY: both path buffers are NUL-terminated UTF-16 and remain alive for the
            // duration of the call. Backup, exclusion, and reserved pointers are intentionally null.
            let replaced_ok = unsafe {
                ReplaceFileW(
                    replaced.as_ptr(),
                    replacement.as_ptr(),
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    std::ptr::null(),
                )
            };
            if replaced_ok != 0 {
                completed = true;
                break;
            }

            let replace_error = std::io::Error::last_os_error();
            // Some Windows destinations reject ReplaceFileW with ERROR_NOT_SUPPORTED (50).
            // std::fs::rename uses a different replace-existing API on Windows.
            let replace_not_supported =
                replace_error.raw_os_error() == Some(ERROR_NOT_SUPPORTED as i32);
            if replace_error.kind() != std::io::ErrorKind::NotFound && !replace_not_supported {
                last_error = Some(replace_error);
                break;
            }

            match fs::rename(tmp, path) {
                Ok(()) => {
                    completed = true;
                    break;
                }
                Err(source)
                    if matches!(
                        source.kind(),
                        std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                    ) =>
                {
                    last_error = Some(source);
                }
                Err(source) => {
                    last_error = Some(source);
                    break;
                }
            }
        }

        if !completed {
            let source = last_error.unwrap_or_else(std::io::Error::last_os_error);
            return Err(AppError::IoContext {
                context: format!("原子替换失败: {} -> {}", tmp.display(), path.display()),
                source,
            });
        }
    }

    #[cfg(target_os = "macos")]
    {
        rustix::fs::renameat(
            &parent.handle,
            tmp.file_name().ok_or_else(invalid_path)?,
            &parent.handle,
            path.file_name().ok_or_else(invalid_path)?,
        )
        .map_err(|e| AppError::io(path, e.into()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_replacement_rejects_bad_staging_and_late_edits_without_sidecars() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("synthetic.json");
        fs::write(&path, b"first").unwrap();
        let deny_stage = |candidate: &Path| {
            assert!(candidate
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains(".tmp."));
            Err(invalid_path())
        };
        assert!(write_vault_file(&path, b"next", deny_stage).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"first");
        let edit_target = |candidate: &Path| {
            if candidate.file_name().unwrap() == "synthetic.json" {
                fs::write(candidate, b"external").unwrap();
            }
            Ok(())
        };
        assert!(write_vault_file(&path, b"next", edit_target).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"external");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn rules_reject_unshared_reader_on_windows_without_recording_and_recover_after_release() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("AGENTS.md");
        fs::write(&path, b"notes").unwrap();
        assert!(!fs::metadata(&path).unwrap().permissions().readonly());

        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();

        let (dest, _, _) = ExportDestination::capture_rules(&path).unwrap();
        assert!(!dest.allows_rule_write());
        let mut recorded = false;
        let blocked = dest.stage_rules(b"next", |_| {
            recorded = true;
            Ok(())
        });
        assert_eq!(blocked.unwrap_err(), ExportFailure::BeforeReplace);
        assert!(!recorded);
        assert_eq!(fs::read(&path).unwrap(), b"notes");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);

        drop(held);

        let (dest, _, _) = ExportDestination::capture_rules(&path).unwrap();
        assert!(dest.allows_rule_write());
        let staged = dest
            .stage_rules(b"next", |_| {
                recorded = true;
                Ok(())
            })
            .unwrap();
        assert!(recorded);
        assert_eq!(
            staged
                .commit_export(b"next", StagedWrite::sync_directory)
                .unwrap()
                .canonicalize()
                .unwrap(),
            path.canonicalize().unwrap()
        );
        assert_eq!(fs::read(&path).unwrap(), b"next");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn rules_changed_to_readonly_never_record_a_staging_intent() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("CLAUDE.md");
        fs::write(&path, b"manual").unwrap();
        let (dest, _, _) = ExportDestination::capture_rules(&path).unwrap();
        let original = fs::metadata(&path).unwrap().permissions();
        let mut locked = original.clone();
        locked.set_readonly(true);
        fs::set_permissions(&path, locked).unwrap();
        let mut recorded = false;
        let outcome = dest.stage_rules(b"next", |_| {
            recorded = true;
            Ok(())
        });
        fs::set_permissions(&path, original).unwrap();
        assert!(outcome.is_err());
        assert!(!recorded);
        assert_eq!(fs::read(&path).unwrap(), b"manual");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn rules_recheck_readonly_before_replacement_without_changing_user_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("AGENTS.md");
        fs::write(&path, b"notes").unwrap();
        let (dest, _, _) = ExportDestination::capture_rules(&path).unwrap();
        let staged = dest.stage_rules(b"next", |_| Ok(())).unwrap();
        let original = fs::metadata(&path).unwrap().permissions();
        let mut locked = original.clone();
        locked.set_readonly(true);
        fs::set_permissions(&path, locked).unwrap();
        let outcome = staged.commit_export(b"next", StagedWrite::sync_directory);
        let preserved = fs::metadata(&path).unwrap().permissions().readonly();
        fs::set_permissions(&path, original).unwrap();
        assert!(matches!(outcome, Err(ExportFailure::ConfirmationRequired)));
        assert!(preserved);
        assert_eq!(fs::read(&path).unwrap(), b"notes");
        assert!(!staged.tmp_path().exists());
    }

    #[test]
    fn export_corrupt_stage_preserves_previous_archive_and_removes_temporary_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("saved.fyagent-pack");
        fs::write(&path, b"old archive").unwrap();
        let stage = stage_write(&path, b"next", Some(0o600), true).unwrap();
        fs::write(stage.tmp_path(), b"corrupt").unwrap();
        assert_eq!(
            stage.commit_export(b"next", StagedWrite::sync_directory),
            Err(ExportFailure::BeforeReplace)
        );
        assert_eq!(fs::read(&path).unwrap(), b"old archive");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        assert_eq!(
            ExportDestination::capture(&path, false).and_then(|d| d.publish(b"next")),
            Err(ExportFailure::ConfirmationRequired)
        );
        assert_eq!(fs::read(&path).unwrap(), b"old archive");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn export_failed_directory_sync_returns_unknown_and_never_retries() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("saved.fyagent-pack");
        fs::write(&path, b"old archive").unwrap();
        let stage = stage_write(&path, b"next", Some(0o600), true).unwrap();
        assert_eq!(
            stage.commit_export(b"next", |_| Err(AppError::Config("injected".into()))),
            Err(ExportFailure::Unknown)
        );
        assert_eq!(fs::read(&path).unwrap(), b"next");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        assert_eq!(
            ExportDestination::capture(&path, true)
                .unwrap()
                .publish(b"third")
                .unwrap()
                .canonicalize()
                .unwrap(),
            path.canonicalize().unwrap()
        );
        assert_eq!(fs::read(&path).unwrap(), b"third");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn staged_commit_keeps_fyagent_recovery_preimage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, b"model = 'user'\n").unwrap();
        let stage = stage_write(&path, b"model = 'managed'\n", Some(0o600), true).unwrap();
        let tmp = stage.tmp_path().to_path_buf();
        assert_eq!(fs::read(&path).unwrap(), b"model = 'user'\n");
        commit_staged(&tmp, &path).unwrap();
        assert!(!tmp.exists());
        assert_eq!(fs::read(&path).unwrap(), b"model = 'managed'\n");
        assert_eq!(
            fs::read(rolling_backup_path(&path)).unwrap(),
            b"model = 'user'\n"
        );
        let repeated = stage_write(&path, b"model = 'managed'\n", Some(0o600), true).unwrap();
        repeated.commit().unwrap();
        assert_eq!(
            fs::read(rolling_backup_path(&path)).unwrap(),
            b"model = 'user'\n"
        );
    }

    #[test]
    fn staged_commit_failure_keeps_original_and_pending_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"old").unwrap();
        fs::create_dir(rolling_backup_path(&path)).unwrap();
        let stage = stage_write(&path, b"new", Some(0o600), true).unwrap();
        assert!(commit_staged(stage.tmp_path(), &path).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read(stage.tmp_path()).unwrap(), b"new");
    }

    #[test]
    fn bounded_file_read_accepts_exact_limit_and_rejects_larger_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.json");
        std::fs::write(&path, b"1234").unwrap();
        assert_eq!(read_bounded_file(&path, 4).unwrap(), b"1234");

        std::fs::write(&path, b"12345").unwrap();
        let error = read_bounded_file(&path, 4).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn atomic_write_preserves_destination_when_windows_replace_fails() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, b"old contents").unwrap();
        let held_file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();

        let result = atomic_write_unbacked(&path, b"new contents", false);

        assert!(result.is_err());
        drop(held_file);
        assert_eq!(std::fs::read(&path).unwrap(), b"old contents");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn derive_mcp_path_from_override_uses_config_dir_for_custom_path() {
        let override_dir = PathBuf::from("/tmp/profile/.claude");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("/tmp/profile/.claude/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_override_uses_config_dir_for_non_hidden_folder() {
        let override_dir = PathBuf::from("/data/claude-config");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("/data/claude-config/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_override_supports_relative_rootless_dir() {
        let override_dir = PathBuf::from("claude");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("claude/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_root_like_dir_uses_root_file() {
        let override_dir = PathBuf::from("/");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, PathBuf::from("/.claude.json"));
    }

    #[test]
    fn derive_mcp_path_from_override_preserves_leading_parent_dirs() {
        let override_dir = PathBuf::from("../../profiles/work/.claude");
        let derived = derive_mcp_path_from_override(&override_dir);
        assert_eq!(derived, override_dir.join(".claude.json"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn smb_unc_override_uses_nested_mcp_path() {
        let override_dir = PathBuf::from(r"\\server\profiles\claude\.claude");
        assert!(default_mcp_path_for_config_dir(&override_dir).is_none());
        assert_eq!(
            derive_mcp_path_from_override(&override_dir),
            PathBuf::from(r"\\server\profiles\claude\.claude\.claude.json")
        );
    }

    #[test]
    fn sort_json_keys_sorts_top_level_object() {
        let input = serde_json::json!({
            "z": 1,
            "a": 2,
            "m": 3,
        });
        let sorted = sort_json_keys(&input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(serialized, r#"{"a":2,"m":3,"z":1}"#);
    }

    #[test]
    fn sort_json_keys_recurses_into_nested_objects() {
        let input = serde_json::json!({
            "outer_b": {"z": 1, "a": 2},
            "outer_a": {"y": 3, "b": 4},
        });
        let sorted = sort_json_keys(&input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(
            serialized,
            r#"{"outer_a":{"b":4,"y":3},"outer_b":{"a":2,"z":1}}"#
        );
    }

    #[test]
    fn sort_json_keys_preserves_array_order() {
        let input = serde_json::json!([3, 1, 2]);
        let sorted = sort_json_keys(&input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(serialized, "[3,1,2]");
    }

    #[test]
    fn sort_json_keys_sorts_objects_inside_arrays_but_keeps_array_order() {
        let input = serde_json::json!([
            {"z": 1, "a": 2},
            {"y": 3, "b": 4},
        ]);
        let sorted = sort_json_keys(&input);
        let serialized = serde_json::to_string(&sorted).unwrap();
        assert_eq!(serialized, r#"[{"a":2,"z":1},{"b":4,"y":3}]"#);
    }

    #[test]
    fn sort_json_keys_passes_through_primitives() {
        let cases = vec![
            serde_json::json!("hello"),
            serde_json::json!(42),
            serde_json::json!(3.5),
            serde_json::json!(true),
            serde_json::json!(null),
        ];
        for value in cases {
            let sorted = sort_json_keys(&value);
            assert_eq!(sorted, value);
        }
    }

    #[test]
    fn sort_json_keys_handles_empty_collections() {
        let empty_obj = serde_json::json!({});
        assert_eq!(
            serde_json::to_string(&sort_json_keys(&empty_obj)).unwrap(),
            "{}"
        );

        let empty_arr = serde_json::json!([]);
        assert_eq!(
            serde_json::to_string(&sort_json_keys(&empty_arr)).unwrap(),
            "[]"
        );
    }

    #[test]
    fn sort_json_keys_produces_identical_output_for_different_insertion_orders() {
        // 核心保证：同一逻辑配置无论键的插入顺序如何，写出的字节序列必须一致。
        let mut a = Map::new();
        a.insert("env".to_string(), serde_json::json!({"PATH": "/usr/bin"}));
        a.insert("model".to_string(), serde_json::json!("claude-sonnet-4-5"));
        a.insert("permissions".to_string(), serde_json::json!({"allow": []}));

        let mut b = Map::new();
        b.insert("permissions".to_string(), serde_json::json!({"allow": []}));
        b.insert("model".to_string(), serde_json::json!("claude-sonnet-4-5"));
        b.insert("env".to_string(), serde_json::json!({"PATH": "/usr/bin"}));

        let sorted_a = sort_json_keys(&Value::Object(a));
        let sorted_b = sort_json_keys(&Value::Object(b));

        assert_eq!(
            serde_json::to_string(&sorted_a).unwrap(),
            serde_json::to_string(&sorted_b).unwrap(),
        );
    }
}

/// 复制文件
pub fn copy_file(from: &Path, to: &Path) -> Result<(), AppError> {
    let bytes = fs::read(from).map_err(|error| AppError::io(from, error))?;
    atomic_write(to, &bytes)
}

/// 删除文件
pub fn delete_file(path: &Path) -> Result<(), AppError> {
    recovery::write(path, None, false)
}

/// 检查 Claude Code 配置状态
#[derive(Serialize, Deserialize)]
pub struct ConfigStatus {
    pub exists: bool,
    pub path: String,
}

/// 获取 Claude Code 配置状态
pub fn get_claude_config_status() -> ConfigStatus {
    let path = get_claude_settings_path();
    ConfigStatus {
        exists: path.exists(),
        path: path.to_string_lossy().to_string(),
    }
}

#[cfg(unix)]
#[test]
fn staged_parent_swap_does_not_replace_external_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let dir = root.join("managed");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("config.json");
    let staged = stage_write(&path, b"mine", Some(0o600), true).unwrap();
    fs::rename(&dir, root.join("held")).unwrap();
    fs::create_dir(&dir).unwrap();
    let foreign = dir.join(staged.tmp.file_name().unwrap());
    fs::write(&foreign, b"other").unwrap();
    fs::write(&path, b"third party").unwrap();
    assert!(staged.commit().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"third party");
    assert_eq!(fs::read(foreign).unwrap(), b"other");
}
