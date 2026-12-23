//! Read-only OpenCode persona/instruction destination resolution and readiness check.
//!
//! Native OpenCode rules verified against OpenCode v2.6.4 (`@opencode/Global` and
//! `ConfigInstructionPlugin` in `opencode-cli`) and OpenCode 1.x:
//! - Personal config directory priority:
//!   FyAgent explicit `opencode_config_dir` override > `OPENCODE_CONFIG_DIR`
//!   > `<config_home>/opencode` > `<home>/.config/opencode`.
//! - Personal instruction target: `<config_dir>/AGENTS.md` (takes precedence over
//!   `~/.claude/CLAUDE.md` fallback; never mutates Claude Code's file).
//! - Project instruction target: `<project>/AGENTS.md` (takes precedence over
//!   `<project>/CLAUDE.md`; `.opencode/AGENTS.md` is not read by OpenCode).
//! - Project instructions are disabled when
//!   `OPENCODE_CONFIG_PROJECT_DISABLE ?? OPENCODE_DISABLE_PROJECT_CONFIG`
//!   is `"1"` or ASCII-case-insensitive `"true"`.
//!
//! This module performs read-only resolution and static installation evidence checks
//! only. It never writes files, runs subprocesses, accesses network, or reads user
//! configuration contents.

use crate::error::AppError;
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

const INSTRUCTION_FILENAME: &str = "AGENTS.md";
const MISSING_SOFTWARE_NAME: &str = "OpenCode";
#[derive(Debug, Clone)]
struct ResolverEnv {
    home: PathBuf,
    override_dir: Option<PathBuf>,
    opencode_config_dir: Option<OsString>,
    config_home: Option<OsString>,
    project_disable_v2: Option<OsString>,
    project_disable_legacy: Option<OsString>,
}

pub(super) fn resolve(project: Option<&Path>) -> Result<super::Destination, AppError> {
    let env = current_env();
    let probe = crate::agent_install::persona_installed(
        crate::services::external_agents::AgentCatalogId::OpenCode,
    );
    resolve_with(project, &env, probe)
}

fn current_env() -> ResolverEnv {
    let home = crate::config::get_home_dir();
    let override_dir = crate::settings::get_opencode_override_dir();

    // Windows signed builds run elevated; never trust ambient admin-process
    // environment variables for the Explorer Shell user's OpenCode paths.
    #[cfg(target_os = "windows")]
    let (opencode_config_dir, config_home, project_disable_v2, project_disable_legacy) =
        (None, None, None, None);

    #[cfg(target_os = "macos")]
    let (opencode_config_dir, config_home, project_disable_v2, project_disable_legacy) = (
        std::env::var_os("OPENCODE_CONFIG_DIR"),
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("OPENCODE_CONFIG_PROJECT_DISABLE"),
        std::env::var_os("OPENCODE_DISABLE_PROJECT_CONFIG"),
    );

    ResolverEnv {
        home,
        override_dir,
        opencode_config_dir,
        config_home,
        project_disable_v2,
        project_disable_legacy,
    }
}

fn resolve_with(
    project: Option<&Path>,
    env: &ResolverEnv,
    installed: bool,
) -> Result<super::Destination, AppError> {
    let (scope_tag, base_dir) = match project {
        Some(project_root) => {
            if project_instructions_disabled(env) {
                return Err(AppError::Config(
                    "当前环境已禁用 OpenCode 项目级配置，项目指令文件不会被 OpenCode 读取".into(),
                ));
            }
            validate_clean_absolute_path(project_root, "项目目录必须是有效的绝对路径", true)?;
            ensure_existing_directory(project_root)?;
            ("project", project_root.to_path_buf())
        }
        None => {
            let config_dir = resolve_personal_config_dir(env)?;
            ensure_creatable_directory(&config_dir)?;
            ("personal", config_dir)
        }
    };

    let target = base_dir.join(INSTRUCTION_FILENAME);
    ensure_target_not_directory(&target)?;

    let instance = stable_instance_id(scope_tag, &base_dir);
    let missing = if installed {
        Vec::new()
    } else {
        vec![MISSING_SOFTWARE_NAME.into()]
    };

    Ok(super::Destination {
        path: target,
        instance,
        missing,
    })
}

fn resolve_personal_config_dir(env: &ResolverEnv) -> Result<PathBuf, AppError> {
    if let Some(override_dir) = &env.override_dir {
        validate_clean_absolute_path(
            override_dir,
            "OpenCode 自定义配置目录必须是有效的绝对路径",
            false,
        )?;
        return Ok(override_dir.clone());
    }

    if let Some(raw) = env.opencode_config_dir.as_deref().filter(|v| !v.is_empty()) {
        let dir = PathBuf::from(raw);
        validate_clean_absolute_path(&dir, "OpenCode 配置目录环境变量必须是有效的绝对路径", false)?;
        return Ok(dir);
    }

    if let Some(raw) = env.config_home.as_deref().filter(|v| !v.is_empty()) {
        let config_base = PathBuf::from(raw);
        validate_clean_absolute_path(
            &config_base,
            "OpenCode 配置根目录必须是有效的绝对路径",
            false,
        )?;
        return Ok(config_base.join("opencode"));
    }

    validate_clean_absolute_path(&env.home, "无法确定有效的用户主目录", false)?;
    Ok(env.home.join(".config").join("opencode"))
}

fn project_instructions_disabled(env: &ResolverEnv) -> bool {
    env.project_disable_v2
        .as_deref()
        .or(env.project_disable_legacy.as_deref())
        .is_some_and(is_opencode_truthy)
}

fn is_opencode_truthy(value: &OsStr) -> bool {
    value == OsStr::new("1")
        || value
            .to_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("true"))
}

fn validate_clean_absolute_path(
    path: &Path,
    message: &'static str,
    invalid_input: bool,
) -> Result<(), AppError> {
    let raw = path.as_os_str();
    let has_nul = raw.to_string_lossy().contains('\0');
    let has_parent_dir = path
        .components()
        .any(|component| matches!(component, Component::ParentDir));
    if raw.is_empty() || has_nul || !path.is_absolute() || has_parent_dir {
        return Err(if invalid_input {
            AppError::InvalidInput(message.into())
        } else {
            AppError::Config(message.into())
        });
    }
    Ok(())
}

fn ensure_existing_directory(path: &Path) -> Result<(), AppError> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(AppError::InvalidInput(
            "所选项目目录不存在或不是文件夹".into(),
        )),
        Err(err) if err.kind() == ErrorKind::NotFound => Err(AppError::InvalidInput(
            "所选项目目录不存在或不是文件夹".into(),
        )),
        Err(_) => Err(AppError::Config(
            "无法访问所选项目目录，请检查目录权限".into(),
        )),
    }
}

fn ensure_creatable_directory(path: &Path) -> Result<(), AppError> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(AppError::Config(
            "OpenCode 配置目录路径不是文件夹，无法解析指令文件".into(),
        )),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(AppError::Config(
            "无法访问 OpenCode 配置路径，请检查目录权限".into(),
        )),
    }
}

fn ensure_target_not_directory(path: &Path) -> Result<(), AppError> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Err(AppError::Config(
            "OpenCode 指令文件路径已存在同名文件夹，无法写入".into(),
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(AppError::Config(
            "无法访问 OpenCode 指令路径，请检查目录权限".into(),
        )),
    }
}

fn stable_instance_id(scope_tag: &str, base_dir: &Path) -> String {
    let normalized = canonical_identity_path(base_dir);
    let mut hasher = Sha256::new();
    hasher.update(b"fyagent:persona:opencode:v1\0");
    hasher.update(scope_tag.as_bytes());
    hasher.update(b"\0");
    hasher.update(identity_bytes(&normalized));
    let digest = hasher.finalize();

    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("opencode-{scope_tag}-{hex}")
}

fn canonical_identity_path(path: &Path) -> PathBuf {
    let cleaned: PathBuf = path
        .components()
        .filter(|component| !matches!(component, Component::CurDir))
        .collect();
    if let Ok(canonical) = fs::canonicalize(&cleaned) {
        return canonical;
    }

    let mut trailing = Vec::new();
    let mut cursor = cleaned.as_path();
    while let Some(parent) = cursor.parent() {
        if let Some(name) = cursor.file_name() {
            trailing.push(name.to_os_string());
        }
        if let Ok(mut base) = fs::canonicalize(parent) {
            for component in trailing.into_iter().rev() {
                base.push(component);
            }
            return base;
        }
        if parent == cursor {
            break;
        }
        cursor = parent;
    }

    cleaned
}

fn identity_bytes(path: &Path) -> Vec<u8> {
    #[cfg(target_os = "windows")]
    {
        path.to_string_lossy().to_ascii_lowercase().into_bytes()
    }
    #[cfg(target_os = "macos")]
    {
        path.as_os_str().as_encoded_bytes().to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_env(home: &Path) -> ResolverEnv {
        ResolverEnv {
            home: home.to_path_buf(),
            override_dir: None,
            opencode_config_dir: None,
            config_home: None,
            project_disable_v2: None,
            project_disable_legacy: None,
        }
    }

    fn assert_non_path_instance(instance: &str, forbidden_fragments: &[&str]) {
        assert!(instance.starts_with("opencode-"));
        assert!(!instance.contains('/'));
        assert!(!instance.contains('\\'));
        assert!(!instance.contains(".."));
        assert!(!instance.contains(':'));
        assert!(instance
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'));
        for fragment in forbidden_fragments {
            assert!(
                !instance.contains(fragment),
                "instance '{instance}' leaked '{fragment}'"
            );
        }
    }

    #[test]
    fn personal_defaults_to_config_home_opencode_and_is_stable_across_creation() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("alice-home");
        fs::create_dir_all(&home).unwrap();
        let env = test_env(&home);
        let probe = true;

        // Software missing even if config directory exists; missing creatable file is not an error.
        let config_dir = home.join(".config").join("opencode");
        let missing_before_dir = resolve_with(None, &env, false).unwrap();
        assert_eq!(missing_before_dir.path, config_dir.join("AGENTS.md"));
        assert_eq!(missing_before_dir.missing, vec!["OpenCode"]);
        assert_non_path_instance(&missing_before_dir.instance, &["alice", "opencode/"]);

        // Creating only the config directory must not count as installed software.
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(config_dir.join("opencode.json"), "{}").unwrap();
        let still_missing = resolve_with(None, &env, false).unwrap();
        assert_eq!(still_missing.missing, vec!["OpenCode"]);
        assert_eq!(still_missing.instance, missing_before_dir.instance);

        // Installing the CLI marks software ready even when AGENTS.md does not exist yet.
        let ready = resolve_with(None, &env, probe).unwrap();
        assert_eq!(ready.path, config_dir.join("AGENTS.md"));
        assert!(ready.missing.is_empty());
        assert_eq!(ready.instance, missing_before_dir.instance);

        // Creating AGENTS.md preserves the exact same path and instance fingerprint.
        fs::write(&ready.path, "# rules\n").unwrap();
        let after_create = resolve_with(None, &env, probe).unwrap();
        assert_eq!(after_create.path, ready.path);
        assert_eq!(after_create.instance, ready.instance);
        assert!(after_create.missing.is_empty());
    }

    #[test]
    fn personal_config_dir_priority_matches_native_opencode_rules() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let config_base = temp.path().join("config_base");
        let custom_env_dir = temp.path().join("custom-env");
        let override_dir = temp.path().join("override-dir");
        fs::create_dir_all(&home).unwrap();
        // Existing ~/.claude/CLAUDE.md fallback must never hijack OpenCode's native target.
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::write(home.join(".claude").join("CLAUDE.md"), "# claude\n").unwrap();

        let probe = true;

        // 1. Default when env vars are absent or empty strings.
        let mut env = test_env(&home);
        env.opencode_config_dir = Some(OsString::new());
        env.config_home = Some(OsString::new());
        let default_dest = resolve_with(None, &env, probe).unwrap();
        assert_eq!(
            default_dest.path,
            home.join(".config").join("opencode").join("AGENTS.md")
        );

        // 2. The OS configuration root overrides default ~/.config/opencode.
        env.config_home = Some(config_base.as_os_str().to_os_string());
        let config_base_dest = resolve_with(None, &env, probe).unwrap();
        assert_eq!(
            config_base_dest.path,
            config_base.join("opencode").join("AGENTS.md")
        );
        assert_ne!(config_base_dest.instance, default_dest.instance);

        // 3. OPENCODE_CONFIG_DIR overrides the OS configuration root.
        env.opencode_config_dir = Some(custom_env_dir.as_os_str().to_os_string());
        let env_dest = resolve_with(None, &env, probe).unwrap();
        assert_eq!(env_dest.path, custom_env_dir.join("AGENTS.md"));
        assert_ne!(env_dest.instance, config_base_dest.instance);

        // 4. FyAgent explicit opencode_config_dir override takes top precedence.
        env.override_dir = Some(override_dir.clone());
        let override_dest = resolve_with(None, &env, probe).unwrap();
        assert_eq!(override_dest.path, override_dir.join("AGENTS.md"));
        assert_ne!(override_dest.instance, env_dest.instance);
    }

    #[test]
    fn project_scope_resolves_root_agents_md_above_claude_and_dot_opencode() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let project_a = temp.path().join("repo-alpha");
        let project_b = temp.path().join("repo-beta");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(project_a.join(".opencode")).unwrap();
        fs::create_dir_all(&project_b).unwrap();
        fs::write(project_a.join("CLAUDE.md"), "# legacy\n").unwrap();
        fs::write(project_a.join(".opencode").join("opencode.json"), "{}").unwrap();

        let env = test_env(&home);
        let probe = true;

        let dest_a = resolve_with(Some(&project_a), &env, probe).unwrap();
        let dest_b = resolve_with(Some(&project_b), &env, probe).unwrap();
        assert_eq!(dest_a.path, project_a.join("AGENTS.md"));
        assert_eq!(dest_b.path, project_b.join("AGENTS.md"));
        assert!(dest_a.missing.is_empty());
        assert_ne!(dest_a.instance, dest_b.instance);
        assert_non_path_instance(&dest_a.instance, &["repo-alpha", "AGENTS"]);

        // Same directory selected as project vs personal must keep distinct instance scopes.
        let config_dir = home.join(".config").join("opencode");
        fs::create_dir_all(&config_dir).unwrap();
        let personal = resolve_with(None, &env, probe).unwrap();
        let as_project = resolve_with(Some(&config_dir), &env, probe).unwrap();
        assert_eq!(personal.path, as_project.path);
        assert_ne!(personal.instance, as_project.instance);
    }

    #[test]
    fn project_scope_honors_opencode_disable_flags_with_v2_precedence() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let project = temp.path().join("secret-project-name");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();

        let probe = true;

        for flag in ["1", "true", "TRUE"] {
            let mut legacy = test_env(&home);
            legacy.project_disable_legacy = Some(OsString::from(flag));
            let err = resolve_with(Some(&project), &legacy, probe).unwrap_err();
            assert!(!err.to_string().contains("secret-project-name"));
            assert!(resolve_with(None, &legacy, probe).is_ok());

            let mut v2 = test_env(&home);
            v2.project_disable_v2 = Some(OsString::from(flag));
            let err = resolve_with(Some(&project), &v2, probe).unwrap_err();
            assert!(!err.to_string().contains("secret-project-name"));
        }

        // OpenCode v2.6.4 uses `OPENCODE_CONFIG_PROJECT_DISABLE ?? OPENCODE_DISABLE_PROJECT_CONFIG`.
        for explicit_enable in ["0", "false", ""] {
            let mut env = test_env(&home);
            env.project_disable_v2 = Some(OsString::from(explicit_enable));
            env.project_disable_legacy = Some(OsString::from("1"));
            let dest = resolve_with(Some(&project), &env, probe).unwrap();
            assert_eq!(dest.path, project.join("AGENTS.md"));
        }
    }

    #[test]
    fn rejects_invalid_paths_and_directory_collisions_with_static_safe_errors() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let project = temp.path().join("proj-sentinel");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        let probe = true;
        let env = test_env(&home);

        // Invalid project paths.
        for bad in [
            PathBuf::from("relative-sentinel"),
            project.join("..").join("escape-sentinel"),
            temp.path().join("missing-sentinel"),
        ] {
            let err = resolve_with(Some(&bad), &env, probe).unwrap_err();
            assert!(!err.to_string().contains("sentinel"));
        }

        // Regular file passed as project root.
        let file_as_project = temp.path().join("file-sentinel.txt");
        fs::write(&file_as_project, "x").unwrap();
        let err = resolve_with(Some(&file_as_project), &env, probe).unwrap_err();
        assert!(!err.to_string().contains("sentinel"));

        // Relative env/override config paths.
        let mut bad_override = test_env(&home);
        bad_override.override_dir = Some(PathBuf::from("rel-override-sentinel"));
        assert!(!resolve_with(None, &bad_override, probe)
            .unwrap_err()
            .to_string()
            .contains("sentinel"));

        let mut bad_oc_dir = test_env(&home);
        bad_oc_dir.opencode_config_dir = Some(OsString::from("rel-oc-sentinel"));
        assert!(!resolve_with(None, &bad_oc_dir, probe)
            .unwrap_err()
            .to_string()
            .contains("sentinel"));

        let mut bad_config_base = test_env(&home);
        bad_config_base.config_home = Some(OsString::from("rel-config_base-sentinel"));
        assert!(!resolve_with(None, &bad_config_base, probe)
            .unwrap_err()
            .to_string()
            .contains("sentinel"));

        // Config dir path is a file instead of a directory.
        let file_config_dir = temp.path().join("config-file-sentinel");
        fs::write(&file_config_dir, "not a dir").unwrap();
        let mut env_file_dir = test_env(&home);
        env_file_dir.override_dir = Some(file_config_dir);
        assert!(!resolve_with(None, &env_file_dir, probe)
            .unwrap_err()
            .to_string()
            .contains("sentinel"));

        // Target AGENTS.md path is an existing directory.
        fs::create_dir(project.join("AGENTS.md")).unwrap();
        assert!(!resolve_with(Some(&project), &env, probe)
            .unwrap_err()
            .to_string()
            .contains("sentinel"));
    }
}
