use super::*;
#[cfg(windows)]
use tempfile::tempdir;

// macOS /var is a system symlink, not a linked Skill under test.
#[cfg(target_os = "macos")]
fn tempdir() -> io::Result<tempfile::TempDir> {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)
}

fn write_skill(dir: &Path, name: &str) {
    fs::create_dir_all(dir).expect("create skill dir");
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: Test skill\n---\n"),
    )
    .expect("write SKILL.md");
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

fn sample_installed(directory: &str, owner: Option<&str>, repo: Option<&str>) -> InstalledSkill {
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

mod archive_limits;
mod assignment_undo;
mod discovery_cache;
mod installed_skills;
mod mutation_locks;
mod repo_validation;
mod storage_safety;
mod target_sync;
mod update_sources;
mod vendor_install;
