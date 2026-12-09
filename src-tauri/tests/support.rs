use std::path::{Path, PathBuf};
use std::sync::{Arc, LockResult, Mutex, MutexGuard, OnceLock};

use fyagent_lib::{update_settings, AppSettings, AppState, Database, MultiAppConfig};

/// 为测试设置隔离的 HOME 目录，避免污染真实用户数据。
///
/// cargo test 下每个测试二进制一个进程、二进制之间顺序执行，共用一个固定目录即可。
/// nextest 每个测试一个进程、多个进程并发，各自启动时都会清空目录，所以按槽位分开：
/// 槽位号在同时运行的测试之间唯一、测试结束后复用，目录数不超过并发数。
pub fn ensure_test_home() -> &'static Path {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let temp_root = std::env::temp_dir();
        #[cfg(target_os = "macos")]
        let temp_root = temp_root.canonicalize().expect("canonical temp root");
        let base = temp_root.join(format!("fyagent-test-home-{}", std::process::id()));
        if base.exists() {
            let _ = std::fs::remove_dir_all(&base);
        }
        std::fs::create_dir_all(&base).expect("create test home");
        #[cfg(all(target_os = "windows", feature = "test-hooks", debug_assertions))]
        fyagent_lib::register_snapshot_test_home(&base).expect("register isolated history home");
        // Windows 上 `dirs::home_dir()` 不受 HOME/USERPROFILE 影响（走 Known Folder API），
        // 用 FYAGENT_TEST_HOME 显式覆盖，以确保测试不会污染真实用户目录。
        std::env::set_var("FYAGENT_TEST_HOME", &base);
        std::env::set_var("HOME", &base);
        #[cfg(windows)]
        std::env::set_var("USERPROFILE", &base);
        // Claude Desktop 的配置目录在 Windows 上只读 LOCALAPPDATA（见 claude_desktop_config.rs
        // 的 windows_local_app_data_dir），既不认 CC_SWITCH_TEST_HOME 也不认 HOME。不覆盖它，
        // 涉及 Claude Desktop 供应商切换的测试会写进开发者真实的桌面版配置。
        #[cfg(windows)]
        std::env::set_var("LOCALAPPDATA", base.join("AppData").join("Local"));
        base
    })
    .as_path()
}

/// 清理测试目录中生成的配置文件与缓存。
pub fn reset_test_fs() {
    let home = ensure_test_home();
    for sub in [
        ".claude",
        ".codex",
        ".fyagent",
        ".gemini",
        ".grok",
        ".config",
        ".openclaw",
        "profiles",
    ] {
        let path = home.join(sub);
        if path.exists() {
            if let Err(err) = std::fs::remove_dir_all(&path) {
                eprintln!("failed to clean {}: {}", path.display(), err);
            }
        }
    }
    let claude_json = home.join(".claude.json");
    if claude_json.exists() {
        let _ = std::fs::remove_file(&claude_json);
    }

    // 重置内存中的设置缓存，确保测试环境不受上一次调用影响
    let _ = update_settings(AppSettings::default());
}

#[allow(dead_code)]
pub fn enable_codex_official_auth_preservation() {
    update_settings(AppSettings {
        preserve_codex_official_auth_on_switch: true,
        ..Default::default()
    })
    .expect("enable Codex official auth preservation");
}

/// 全局互斥锁，避免多测试并发写入相同的 HOME 目录。
///
/// 每个持锁测试都会在获锁后重置共享 fixture；因此某个测试断言
/// panic 时，恢复 poisoned guard 比让后续整个集成套件级联失败更能
/// 保留首个真实根因。
pub struct RecoveringTestMutex {
    inner: Mutex<()>,
}

impl RecoveringTestMutex {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(()),
        }
    }

    pub fn lock(&self) -> LockResult<MutexGuard<'_, ()>> {
        match self.inner.lock() {
            Ok(guard) => Ok(guard),
            Err(poisoned) => {
                let guard = poisoned.into_inner();
                self.inner.clear_poison();
                Ok(guard)
            }
        }
    }
}

impl Default for RecoveringTestMutex {
    fn default() -> Self {
        Self::new()
    }
}

pub fn test_mutex() -> &'static RecoveringTestMutex {
    static MUTEX: OnceLock<RecoveringTestMutex> = OnceLock::new();
    MUTEX.get_or_init(RecoveringTestMutex::new)
}

/// 创建测试用的 AppState，包含一个空的数据库
#[allow(dead_code)]
pub fn create_test_state() -> Result<AppState, Box<dyn std::error::Error>> {
    let db = Arc::new(Database::init()?);
    Ok(AppState::new(db))
}

/// 创建测试用的 AppState，并从 MultiAppConfig 迁移数据
#[allow(dead_code)]
pub fn create_test_state_with_config(
    config: &MultiAppConfig,
) -> Result<AppState, Box<dyn std::error::Error>> {
    let db = Arc::new(Database::init()?);
    db.migrate_from_json(config)?;
    Ok(AppState::new(db))
}

/// Provider lifecycle tests explicitly use the in-memory credential backend.
/// Live configuration still goes through the isolated real filesystem above.
#[allow(dead_code)]
pub fn create_credential_test_state() -> Result<AppState, Box<dyn std::error::Error>> {
    Ok(AppState::new(Arc::new(Database::memory()?)))
}

#[allow(dead_code)]
pub fn create_credential_test_state_with_config(
    config: &MultiAppConfig,
) -> Result<AppState, Box<dyn std::error::Error>> {
    let state = create_credential_test_state()?;
    state.db.migrate_from_json(config)?;
    Ok(state)
}

/// Golden row snapshots need SQLite on disk, but never access the OS keychain.
#[allow(dead_code)]
pub fn create_golden_test_state() -> Result<AppState, Box<dyn std::error::Error>> {
    #[cfg(feature = "test-hooks")]
    let db = Database::init_with_memory_secrets_for_test()?;
    #[cfg(not(feature = "test-hooks"))]
    let db = Database::init()?;
    Ok(AppState::new(Arc::new(db)))
}
