//! Oh My Pi (`omp`) text-configuration (`AGENTS.md`) resolution and CLI
//! presence checks.
//!
//! Aligns with `can1357/oh-my-pi` (`@oh-my-pi/pi-coding-agent` 19.8.x):
//! - User context: `<agent_dir>/AGENTS.md` (`native`, priority 100), following
//!   `OMP_PROFILE` > `PI_PROFILE`, `PI_CONFIG_DIR`, and default-profile
//!   `PI_CODING_AGENT_DIR` (with `~` expansion; ignored for named profiles).
//! - Project context: depth-0 priority order `native` (`.omp/AGENTS.md`, 100)
//!   then `claude` (`.claude/CLAUDE.md`, 80) > `agents` (`.agent/AGENTS.md` then
//!   `.agents/AGENTS.md`, 70) > `agents-md` (`AGENTS.md`, 10).
//! - Respects `disabledProviders` (both bare IDs and path-scoped entries) and
//!   `disabledExtensions` across global, project `.omp/{settings.json,config.yml}`,
//!   and `PI_CONFIG_FILES` overlays using OMP's layer array-replacement rule.
//! - Read-only: never writes files, creates directories, or spawns processes.

use super::{
    omp_candidates_with_options, resolve_omp_paths_from_input, yaml_patch, OmpResolvedPaths,
    OmpResolverInput, DEFAULT_PROFILE, MAX_OMP_FILE_BYTES,
};
use crate::config::{get_home_dir, read_user_file_limited};
use crate::error::AppError;
use serde_json::Value as JsonValue;
use serde_yaml::{Mapping as YamlMapping, Value as YamlValue};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub(crate) const OMP_CLI_DEPENDENCY_NAME: &str = "Oh My Pi CLI";

const PROVIDER_NATIVE: &str = "native";
const PROVIDER_CLAUDE: &str = "claude";
const PROVIDER_AGENTS: &str = "agents";
const PROVIDER_AGENTS_MD: &str = "agents-md";

const EXT_USER_AGENTS_MD: &str = "context-file:user:AGENTS.md";
const EXT_PROJECT_AGENTS_MD: &str = "context-file:project:AGENTS.md";
const EXT_PROJECT_CLAUDE_MD: &str = "context-file:project:CLAUDE.md";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OmpPersonaTarget {
    pub(crate) path: PathBuf,
    pub(crate) instance: String,
    pub(crate) missing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OmpPersonaEnv {
    pub(crate) home: PathBuf,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) omp_profile: Option<String>,
    pub(crate) pi_profile: Option<String>,
    pub(crate) pi_config_dir: Option<String>,
    pub(crate) pi_coding_agent_dir: Option<String>,
    pub(crate) pi_config_files: Option<OsString>,
    pub(crate) pi_install_dir: Option<String>,
    pub(crate) local_app_data: Option<PathBuf>,
    pub(crate) path_dirs: Vec<PathBuf>,
    pub(crate) is_windows: bool,
    pub(crate) include_system_bins: bool,
}

impl OmpPersonaEnv {
    pub(crate) fn from_process() -> Self {
        let home = get_home_dir();
        #[cfg(target_os = "windows")]
        let is_windows = true;
        #[cfg(target_os = "macos")]
        let is_windows = false;
        let local_app_data = if is_windows {
            Some(
                std::env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join("AppData").join("Local")),
            )
        } else {
            None
        };
        let path_dirs = std::env::var_os("PATH")
            .map(|paths| std::env::split_paths(&paths).collect())
            .unwrap_or_default();
        Self {
            home,
            cwd: std::env::current_dir().ok(),
            omp_profile: std::env::var("OMP_PROFILE").ok(),
            pi_profile: std::env::var("PI_PROFILE").ok(),
            pi_config_dir: std::env::var("PI_CONFIG_DIR").ok(),
            pi_coding_agent_dir: std::env::var("PI_CODING_AGENT_DIR").ok(),
            pi_config_files: std::env::var_os("PI_CONFIG_FILES"),
            pi_install_dir: std::env::var("PI_INSTALL_DIR").ok(),
            local_app_data,
            path_dirs,
            is_windows,
            include_system_bins: true,
        }
    }
}

#[derive(Debug, Clone)]
enum DisabledProviderRule {
    Global(String),
    Scoped {
        prefixes: Vec<PathBuf>,
        providers: Vec<String>,
    },
}

#[derive(Debug, Default)]
struct ControlsLayer {
    disabled_providers: Option<Vec<DisabledProviderRule>>,
    disabled_extensions: Option<BTreeSet<String>>,
}

#[derive(Debug, Default)]
struct ContextControls {
    disabled_providers: Vec<DisabledProviderRule>,
    disabled_extensions: BTreeSet<String>,
}

impl ContextControls {
    fn apply(&mut self, layer: ControlsLayer) {
        if let Some(providers) = layer.disabled_providers {
            self.disabled_providers = providers;
        }
        if let Some(extensions) = layer.disabled_extensions {
            self.disabled_extensions = extensions;
        }
    }

    fn is_provider_disabled(&self, id: &str, project: Option<&Path>) -> bool {
        self.disabled_providers.iter().any(|rule| match rule {
            DisabledProviderRule::Global(name) => name == id,
            DisabledProviderRule::Scoped {
                prefixes,
                providers,
            } => project.is_some_and(|root| {
                providers.iter().any(|name| name == id)
                    && prefixes
                        .iter()
                        .any(|prefix| path_matches_prefix(root, prefix))
            }),
        })
    }

    fn is_extension_disabled(&self, id: &str) -> bool {
        self.disabled_extensions.contains(id)
    }
}

pub(crate) fn resolve_omp_persona(project: Option<&Path>) -> Result<OmpPersonaTarget, AppError> {
    resolve_omp_persona_with_env(&OmpPersonaEnv::from_process(), project)
}

pub(crate) fn resolve_omp_persona_with_env(
    env: &OmpPersonaEnv,
    project: Option<&Path>,
) -> Result<OmpPersonaTarget, AppError> {
    if !env.home.is_absolute() {
        return Err(AppError::InvalidInput(
            "无法解析 Oh My Pi 的用户主目录，请检查系统环境后重试。".into(),
        ));
    }

    let paths = resolve_paths_static_safe(env)?;
    let instance = instance_id(&paths);
    let missing = if detect_omp_cli_installed(env) {
        Vec::new()
    } else {
        vec![OMP_CLI_DEPENDENCY_NAME.to_string()]
    };

    let path = match project {
        None => resolve_personal_path(env, &paths)?,
        Some(project_root) => resolve_project_path(env, &paths, project_root)?,
    };

    Ok(OmpPersonaTarget {
        path,
        instance,
        missing,
    })
}

/// Expand leading `~` (`~`, `~/...`, `~\...`) and resolve relative directories
/// against `cwd` while rejecting control characters and parent (`..`) traversal.
pub(super) fn resolve_env_path(
    raw: &str,
    home: &Path,
    cwd: Option<&Path>,
) -> Result<PathBuf, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidInput(
            "Oh My Pi 目录配置无效，请检查环境变量后重试。".into(),
        ));
    }

    let candidate = if trimmed == "~" {
        home.to_path_buf()
    } else if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        if rest.is_empty() {
            home.to_path_buf()
        } else {
            let suffix = PathBuf::from(rest);
            if has_parent_dir(&suffix) || suffix.is_absolute() {
                return Err(AppError::InvalidInput(
                    "Oh My Pi 目录配置包含不支持的路径片段，请修正后重试。".into(),
                ));
            }
            home.join(suffix)
        }
    } else if trimmed.starts_with('~') {
        return Err(AppError::InvalidInput(
            "Oh My Pi 目录配置不支持指向其他用户的波浪号路径，请改为完整路径后重试。".into(),
        ));
    } else {
        let path = PathBuf::from(trimmed);
        if has_parent_dir(&path) {
            return Err(AppError::InvalidInput(
                "Oh My Pi 目录配置不能包含上级目录跳转，请改为明确路径后重试。".into(),
            ));
        }
        if path.is_absolute() {
            path
        } else {
            let base = cwd.ok_or_else(|| {
                AppError::Config(
                    "无法确定当前工作目录，无法解析相对路径的 Oh My Pi 配置目录。".into(),
                )
            })?;
            base.join(path)
        }
    };

    let candidate = lexical_normalize(&candidate);
    if !candidate.is_absolute() || has_parent_dir(&candidate) {
        return Err(AppError::InvalidInput(
            "Oh My Pi 目录配置必须解析为绝对路径，请修正后重试。".into(),
        ));
    }
    Ok(candidate)
}

fn resolve_paths_static_safe(env: &OmpPersonaEnv) -> Result<OmpResolvedPaths, AppError> {
    let profile_hint = env
        .omp_profile
        .as_deref()
        .or(env.pi_profile.as_deref())
        .unwrap_or(DEFAULT_PROFILE)
        .trim();
    let uses_default_profile = profile_hint.is_empty() || profile_hint == DEFAULT_PROFILE;

    if let Some(raw_agent_dir) = env
        .pi_coding_agent_dir
        .as_deref()
        .map(str::trim)
        .filter(|value| uses_default_profile && !value.is_empty())
    {
        resolve_env_path(raw_agent_dir, &env.home, env.cwd.as_deref())?;
    }

    let input = OmpResolverInput {
        home: env.home.clone(),
        cwd: env.cwd.clone().unwrap_or_else(|| env.home.clone()),
        cli_profile: None,
        omp_profile: env.omp_profile.clone(),
        pi_profile: env.pi_profile.clone(),
        pi_config_dir: env.pi_config_dir.clone(),
        pi_coding_agent_dir: env.pi_coding_agent_dir.clone(),
    };
    resolve_omp_paths_from_input(input).map_err(sanitize_resolver_error)
}

fn sanitize_resolver_error(error: AppError) -> AppError {
    match error {
        AppError::InvalidInput(message) if message.starts_with("OMP ") => {
            AppError::InvalidInput(message)
        }
        AppError::InvalidInput(message) if message.starts_with("Oh My Pi ") => {
            AppError::InvalidInput(message)
        }
        AppError::InvalidInput(message) if message.contains("PI_CONFIG_DIR") => {
            AppError::InvalidInput(
                "PI_CONFIG_DIR 必须是用户主目录下的有效配置目录名，请修正后重试。".into(),
            )
        }
        AppError::InvalidInput(_) => {
            AppError::InvalidInput("Oh My Pi 的环境或目录配置无效，请检查后重试。".into())
        }
        AppError::Config(message) if message.starts_with("无法确定当前工作目录") => {
            AppError::Config(message)
        }
        _ => AppError::Config("无法解析 Oh My Pi 的当前环境配置，请检查后重试。".into()),
    }
}

fn instance_id(paths: &OmpResolvedPaths) -> String {
    if !paths.relocated {
        return paths.profile.clone();
    }
    format!(
        "{}-{}",
        paths.profile,
        short_path_fingerprint(&paths.agent_dir)
    )
}

fn short_path_fingerprint(path: &Path) -> String {
    let normalized = canonical_or_lexical(path);
    let mut hasher = Sha256::new();
    hasher.update(b"omp-instance-v1\0");
    let raw = normalized.to_string_lossy();
    let encoded = strip_windows_verbatim(raw.as_ref()).replace('\\', "/");
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let encoded = encoded.to_ascii_lowercase();
    hasher.update(encoded.as_bytes());
    let digest = hasher.finalize();
    digest[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn resolve_personal_path(
    env: &OmpPersonaEnv,
    paths: &OmpResolvedPaths,
) -> Result<PathBuf, AppError> {
    let controls = load_effective_controls(env, paths, None)?;
    if controls.is_provider_disabled(PROVIDER_NATIVE, None)
        || controls.is_extension_disabled(EXT_USER_AGENTS_MD)
    {
        return Err(AppError::Config(
            "Oh My Pi 当前配置已停用个人 AGENTS.md 读取；请先在 OMP 设置中恢复 native 来源并启用个人 AGENTS.md 后再试。"
                .into(),
        ));
    }
    Ok(paths.agent_dir.join("AGENTS.md"))
}

fn resolve_project_path(
    env: &OmpPersonaEnv,
    paths: &OmpResolvedPaths,
    project_root: &Path,
) -> Result<PathBuf, AppError> {
    validate_project_root(project_root, &env.home)?;
    let project_root = lexical_normalize(project_root);
    let project_root = project_root.as_path();

    let controls = load_effective_controls(env, paths, Some(project_root))?;
    if controls.is_extension_disabled(EXT_PROJECT_AGENTS_MD) {
        return Err(AppError::Config(
            "Oh My Pi 当前配置已停用项目 AGENTS.md 读取；请先在 OMP 设置中取消停用后再试。".into(),
        ));
    }

    let native_enabled = !controls.is_provider_disabled(PROVIDER_NATIVE, Some(project_root));
    let claude_enabled = !controls.is_provider_disabled(PROVIDER_CLAUDE, Some(project_root))
        && !controls.is_extension_disabled(EXT_PROJECT_CLAUDE_MD);
    let agents_enabled = !controls.is_provider_disabled(PROVIDER_AGENTS, Some(project_root));
    let agents_md_enabled = !controls.is_provider_disabled(PROVIDER_AGENTS_MD, Some(project_root));

    let native_agents = project_root.join(".omp").join("AGENTS.md");
    if native_enabled && probe_context_file_active(&native_agents, false)? {
        return Ok(native_agents);
    }

    let claude_project = project_root.join(".claude").join("CLAUDE.md");
    if claude_enabled && probe_context_file_active(&claude_project, true)? {
        if native_enabled {
            return Ok(native_agents);
        }
        return Err(AppError::Config(
            "当前项目中的 .claude/CLAUDE.md 在 Oh My Pi 中优先级高于普通 AGENTS.md，且 native 来源已停用；请恢复 native 来源或停用 claude 来源后重试。"
                .into(),
        ));
    }

    if agents_enabled {
        let dot_agent = project_root.join(".agent").join("AGENTS.md");
        if probe_context_file_active(&dot_agent, false)? {
            return Ok(dot_agent);
        }
        let dot_agents = project_root.join(".agents").join("AGENTS.md");
        if probe_context_file_active(&dot_agents, false)? {
            return Ok(dot_agents);
        }
    }

    let standalone_agents = project_root.join("AGENTS.md");
    if agents_md_enabled && probe_context_file_active(&standalone_agents, false)? {
        return Ok(standalone_agents);
    }

    if native_enabled {
        Ok(native_agents)
    } else if agents_md_enabled {
        Ok(standalone_agents)
    } else {
        Err(AppError::Config(
            "Oh My Pi 当前配置已停用项目 AGENTS.md 发现来源；请先在 OMP 设置中恢复 native 或 agents-md 来源后再试。"
                .into(),
        ))
    }
}

fn validate_project_root(project_root: &Path, home: &Path) -> Result<(), AppError> {
    if !project_root.is_absolute()
        || has_parent_dir(project_root)
        || project_root.to_str().is_some_and(|raw| raw.contains('\0'))
    {
        return Err(AppError::InvalidInput(
            "项目目录必须是有效的绝对路径，请重新选择后再试。".into(),
        ));
    }
    if !project_root.is_dir() {
        return Err(AppError::InvalidInput(
            "所选项目目录不可用，请重新选择后再试。".into(),
        ));
    }
    if same_normalized_path(project_root, home) {
        return Err(AppError::InvalidInput(
            "不能将用户主目录作为 Oh My Pi 项目目录，请选择具体的项目文件夹。".into(),
        ));
    }
    Ok(())
}

fn probe_context_file_active(path: &Path, count_empty_as_active: bool) -> Result<bool, AppError> {
    match read_user_file_limited(path, MAX_OMP_FILE_BYTES) {
        Ok(None) => Ok(false),
        Ok(Some(bytes)) => Ok(count_empty_as_active || !bytes.is_empty()),
        Err(_) => Err(AppError::Config(
            "无法安全读取项目中的 Oh My Pi 规则文件，请检查文件权限、大小或符号链接后重试。".into(),
        )),
    }
}

fn load_effective_controls(
    env: &OmpPersonaEnv,
    paths: &OmpResolvedPaths,
    project: Option<&Path>,
) -> Result<ContextControls, AppError> {
    let mut controls = ContextControls::default();

    // 1. Global layer: first present of config.yml / config.yaml, falling back
    // to legacy settings.json only when neither YAML file exists.
    if let Some(layer) = load_first_yaml_layer(&paths.agent_dir, env)? {
        controls.apply(layer);
    } else if let Some(layer) =
        load_json_controls_layer(&paths.agent_dir.join("settings.json"), env)?
    {
        controls.apply(layer);
    }

    // 2. Project layer (<project>/.omp): settings.json first, then config.yml/yaml
    // overriding it (matching OMP docs/config-usage.md).
    if let Some(project_root) = project {
        let project_omp_dir = project_root.join(".omp");
        if let Some(layer) = load_json_controls_layer(&project_omp_dir.join("settings.json"), env)?
        {
            controls.apply(layer);
        }
        if let Some(layer) = load_first_yaml_layer(&project_omp_dir, env)? {
            controls.apply(layer);
        }
    }

    // 3. Process config overlays: PI_CONFIG_FILES (YAML, highest file layer).
    if let Some(raw_files) = env.pi_config_files.as_ref().filter(|v| !v.is_empty()) {
        for entry in std::env::split_paths(raw_files) {
            let Some(raw) = entry.to_str() else {
                return Err(AppError::InvalidInput(
                    "PI_CONFIG_FILES 包含无法识别的路径，请修正后重试。".into(),
                ));
            };
            if raw.trim().is_empty() {
                continue;
            }
            let overlay = resolve_env_path(raw, &env.home, env.cwd.as_deref())?;
            if let Some(layer) = load_yaml_controls_layer(&overlay, env)? {
                controls.apply(layer);
            }
        }
    }

    Ok(controls)
}

fn load_first_yaml_layer(
    dir: &Path,
    env: &OmpPersonaEnv,
) -> Result<Option<ControlsLayer>, AppError> {
    if let Some(layer) = load_yaml_controls_layer(&dir.join("config.yml"), env)? {
        return Ok(Some(layer));
    }
    load_yaml_controls_layer(&dir.join("config.yaml"), env)
}

fn load_yaml_controls_layer(
    path: &Path,
    env: &OmpPersonaEnv,
) -> Result<Option<ControlsLayer>, AppError> {
    let Some(bytes) = read_config_bytes_static_safe(path)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        AppError::Config("Oh My Pi 配置文件不是有效的 UTF-8 文本，请修正后重试。".into())
    })?;
    let root = yaml_patch::parse_single_root_mapping(text, "omp config")
        .map_err(|_| AppError::Config("Oh My Pi 配置文件格式无效，请修正后再试。".into()))?;
    parse_yaml_controls_mapping(&root, env).map(Some)
}

fn load_json_controls_layer(
    path: &Path,
    env: &OmpPersonaEnv,
) -> Result<Option<ControlsLayer>, AppError> {
    let Some(bytes) = read_config_bytes_static_safe(path)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        AppError::Config("Oh My Pi 配置文件不是有效的 UTF-8 文本，请修正后重试。".into())
    })?;
    if text.trim().is_empty() {
        return Ok(Some(ControlsLayer::default()));
    }
    let value: JsonValue = json5::from_str(text)
        .map_err(|_| AppError::Config("Oh My Pi 配置文件格式无效，请修正后再试。".into()))?;
    let object = value
        .as_object()
        .ok_or_else(|| AppError::Config("Oh My Pi 配置文件格式无效，请修正后再试。".into()))?;
    parse_json_controls_object(object, env).map(Some)
}

fn read_config_bytes_static_safe(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    read_user_file_limited(path, MAX_OMP_FILE_BYTES).map_err(|_| {
        AppError::Config(
            "无法安全读取 Oh My Pi 配置文件，请检查文件权限、大小或符号链接后重试。".into(),
        )
    })
}

fn parse_yaml_controls_mapping(
    root: &YamlMapping,
    env: &OmpPersonaEnv,
) -> Result<ControlsLayer, AppError> {
    if root.contains_key("<<") {
        return Err(AppError::Config(
            "Oh My Pi 配置文件包含不支持的 YAML 合并语法，请整理后重试。".into(),
        ));
    }

    let disabled_providers = match root.get("disabledProviders") {
        None => None,
        Some(value) => parse_yaml_disabled_providers(value, env)?,
    };
    let disabled_extensions = match root.get("disabledExtensions") {
        None => None,
        Some(value) => parse_yaml_disabled_extensions(value)?,
    };

    Ok(ControlsLayer {
        disabled_providers,
        disabled_extensions,
    })
}

fn parse_yaml_disabled_providers(
    value: &YamlValue,
    env: &OmpPersonaEnv,
) -> Result<Option<Vec<DisabledProviderRule>>, AppError> {
    let value = unwrap_standard_yaml_tag(value)?;
    if matches!(value, YamlValue::Null) {
        return Ok(None);
    }
    let items = value.as_sequence().ok_or_else(invalid_controls_error)?;
    let mut rules = Vec::with_capacity(items.len());
    for item in items {
        let item = unwrap_standard_yaml_tag(item)?;
        match item {
            YamlValue::String(name) => {
                let name = name.trim();
                if !name.is_empty() {
                    rules.push(DisabledProviderRule::Global(name.to_string()));
                }
            }
            YamlValue::Mapping(map) => {
                if map.contains_key("<<") {
                    return Err(invalid_controls_error());
                }
                let prefixes = parse_yaml_scope_paths(map, env)?;
                let providers = parse_yaml_scope_providers(map)?;
                rules.push(DisabledProviderRule::Scoped {
                    prefixes,
                    providers,
                });
            }
            _ => return Err(invalid_controls_error()),
        }
    }
    Ok(Some(rules))
}

fn parse_yaml_scope_paths(
    map: &YamlMapping,
    env: &OmpPersonaEnv,
) -> Result<Vec<PathBuf>, AppError> {
    let mut raw_paths = Vec::new();
    for key in ["path", "pathPrefix"] {
        if let Some(value) = map.get(key) {
            let value = unwrap_standard_yaml_tag(value)?;
            let text = value.as_str().ok_or_else(invalid_controls_error)?;
            raw_paths.push(text);
        }
    }
    for key in ["paths", "pathPrefixes"] {
        if let Some(value) = map.get(key) {
            let value = unwrap_standard_yaml_tag(value)?;
            let seq = value.as_sequence().ok_or_else(invalid_controls_error)?;
            for item in seq {
                let text = unwrap_standard_yaml_tag(item)?
                    .as_str()
                    .ok_or_else(invalid_controls_error)?;
                raw_paths.push(text);
            }
        }
    }
    if raw_paths.is_empty() {
        return Err(invalid_controls_error());
    }
    raw_paths
        .into_iter()
        .map(|raw| resolve_env_path(raw, &env.home, env.cwd.as_deref()))
        .collect()
}

fn parse_yaml_scope_providers(map: &YamlMapping) -> Result<Vec<String>, AppError> {
    let mut found_key = false;
    let mut providers = Vec::new();
    for key in ["providers", "values"] {
        if let Some(value) = map.get(key) {
            found_key = true;
            let seq = unwrap_standard_yaml_tag(value)?
                .as_sequence()
                .ok_or_else(invalid_controls_error)?;
            for item in seq {
                let text = unwrap_standard_yaml_tag(item)?
                    .as_str()
                    .ok_or_else(invalid_controls_error)?
                    .trim();
                if !text.is_empty() {
                    providers.push(text.to_string());
                }
            }
        }
    }
    if !found_key {
        return Err(invalid_controls_error());
    }
    Ok(providers)
}

fn parse_yaml_disabled_extensions(value: &YamlValue) -> Result<Option<BTreeSet<String>>, AppError> {
    let value = unwrap_standard_yaml_tag(value)?;
    if matches!(value, YamlValue::Null) {
        return Ok(None);
    }
    let items = value.as_sequence().ok_or_else(invalid_controls_error)?;
    let mut set = BTreeSet::new();
    for item in items {
        let text = unwrap_standard_yaml_tag(item)?
            .as_str()
            .ok_or_else(invalid_controls_error)?
            .trim();
        if !text.is_empty() {
            set.insert(text.to_string());
        }
    }
    Ok(Some(set))
}

fn parse_json_controls_object(
    object: &serde_json::Map<String, JsonValue>,
    env: &OmpPersonaEnv,
) -> Result<ControlsLayer, AppError> {
    let disabled_providers = match object.get("disabledProviders") {
        None | Some(JsonValue::Null) => None,
        Some(JsonValue::Array(items)) => {
            let mut rules = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    JsonValue::String(name) => {
                        let name = name.trim();
                        if !name.is_empty() {
                            rules.push(DisabledProviderRule::Global(name.to_string()));
                        }
                    }
                    JsonValue::Object(map) => {
                        let prefixes = parse_json_scope_paths(map, env)?;
                        let providers = parse_json_scope_providers(map)?;
                        rules.push(DisabledProviderRule::Scoped {
                            prefixes,
                            providers,
                        });
                    }
                    _ => return Err(invalid_controls_error()),
                }
            }
            Some(rules)
        }
        Some(_) => return Err(invalid_controls_error()),
    };

    let disabled_extensions = match object.get("disabledExtensions") {
        None | Some(JsonValue::Null) => None,
        Some(JsonValue::Array(items)) => {
            let mut set = BTreeSet::new();
            for item in items {
                let text = item.as_str().ok_or_else(invalid_controls_error)?.trim();
                if !text.is_empty() {
                    set.insert(text.to_string());
                }
            }
            Some(set)
        }
        Some(_) => return Err(invalid_controls_error()),
    };

    Ok(ControlsLayer {
        disabled_providers,
        disabled_extensions,
    })
}

fn parse_json_scope_paths(
    map: &serde_json::Map<String, JsonValue>,
    env: &OmpPersonaEnv,
) -> Result<Vec<PathBuf>, AppError> {
    let mut raw_paths = Vec::new();
    for key in ["path", "pathPrefix"] {
        if let Some(value) = map.get(key) {
            let text = value.as_str().ok_or_else(invalid_controls_error)?;
            raw_paths.push(text);
        }
    }
    for key in ["paths", "pathPrefixes"] {
        if let Some(value) = map.get(key) {
            let seq = value.as_array().ok_or_else(invalid_controls_error)?;
            for item in seq {
                let text = item.as_str().ok_or_else(invalid_controls_error)?;
                raw_paths.push(text);
            }
        }
    }
    if raw_paths.is_empty() {
        return Err(invalid_controls_error());
    }
    raw_paths
        .into_iter()
        .map(|raw| resolve_env_path(raw, &env.home, env.cwd.as_deref()))
        .collect()
}

fn parse_json_scope_providers(
    map: &serde_json::Map<String, JsonValue>,
) -> Result<Vec<String>, AppError> {
    let mut found_key = false;
    let mut providers = Vec::new();
    for key in ["providers", "values"] {
        if let Some(value) = map.get(key) {
            found_key = true;
            let seq = value.as_array().ok_or_else(invalid_controls_error)?;
            for item in seq {
                let text = item.as_str().ok_or_else(invalid_controls_error)?.trim();
                if !text.is_empty() {
                    providers.push(text.to_string());
                }
            }
        }
    }
    if !found_key {
        return Err(invalid_controls_error());
    }
    Ok(providers)
}

fn unwrap_standard_yaml_tag(value: &YamlValue) -> Result<&YamlValue, AppError> {
    match value {
        YamlValue::Tagged(tagged) => {
            if tagged.tag.to_string().starts_with("!!") {
                unwrap_standard_yaml_tag(&tagged.value)
            } else {
                Err(invalid_controls_error())
            }
        }
        other => Ok(other),
    }
}

fn invalid_controls_error() -> AppError {
    AppError::Config("Oh My Pi 配置文件中的来源停用设置格式无效，请修正后重试。".into())
}

fn detect_omp_cli_installed(env: &OmpPersonaEnv) -> bool {
    let mut candidates = Vec::new();
    if let Some(install_dir) = env
        .pi_install_dir
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|raw| resolve_env_path(raw, &env.home, env.cwd.as_deref()).ok())
    {
        if env.is_windows {
            candidates.push(install_dir.join("omp.exe"));
            candidates.push(install_dir.join("omp.cmd"));
        } else {
            candidates.push(install_dir.join("omp"));
        }
    }

    for candidate in omp_candidates_with_options(
        env.local_app_data.as_deref(),
        Some(&env.home),
        env.path_dirs.clone(),
        env.is_windows,
        env.include_system_bins,
    ) {
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }

    candidates
        .iter()
        .any(|candidate| is_executable_omp_candidate(candidate, env.is_windows))
}

fn is_executable_omp_candidate(path: &Path, is_windows: bool) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 {
        return false;
    }
    if is_windows {
        return path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("cmd"));
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(target_os = "windows")]
    {
        true
    }
}

fn has_parent_dir(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::ParentDir))
}

fn canonical_or_lexical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| lexical_normalize(path))
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        if !matches!(component, Component::CurDir) {
            normalized.push(component.as_os_str());
        }
    }
    normalized
}

fn strip_windows_verbatim(text: &str) -> &str {
    text.strip_prefix(r"\\?\").unwrap_or(text)
}

fn normalized_components(path: &Path) -> Vec<String> {
    canonical_or_lexical(path)
        .components()
        .map(|component| {
            let raw = component.as_os_str().to_string_lossy();
            let text = strip_windows_verbatim(raw.as_ref()).to_owned();
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            let text = text.to_ascii_lowercase();
            text
        })
        .collect()
}

fn same_normalized_path(left: &Path, right: &Path) -> bool {
    normalized_components(left) == normalized_components(right)
}

fn path_matches_prefix(target: &Path, prefix: &Path) -> bool {
    let target = normalized_components(target);
    let prefix = normalized_components(prefix);
    !prefix.is_empty() && target.len() >= prefix.len() && target[..prefix.len()] == prefix[..]
}

#[cfg(test)]
mod tests {
    use super::*;

    struct IsolatedFixture {
        _dir: tempfile::TempDir,
        home: PathBuf,
        project: PathBuf,
    }

    impl IsolatedFixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let root = dir.path().canonicalize().expect("canonical temp root");
            let home = root.join("home");
            let project = root.join("workspace").join("demo");
            fs::create_dir_all(&home).expect("create home");
            fs::create_dir_all(&project).expect("create project");
            Self {
                _dir: dir,
                home,
                project,
            }
        }

        fn env(&self) -> OmpPersonaEnv {
            OmpPersonaEnv {
                home: self.home.clone(),
                cwd: Some(self.project.clone()),
                omp_profile: None,
                pi_profile: None,
                pi_config_dir: None,
                pi_coding_agent_dir: None,
                pi_config_files: None,
                pi_install_dir: None,
                local_app_data: Some(self.home.join("AppData").join("Local")),
                path_dirs: Vec::new(),
                is_windows: false,
                include_system_bins: false,
            }
        }

        fn install_unix_omp(&self, path: &Path) {
            fs::create_dir_all(path.parent().expect("bin dir")).expect("create bin dir");
            fs::write(path, "#!/bin/sh\necho omp/19.8.2\n").expect("write stub omp");
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod +x");
            }
        }
    }

    #[test]
    fn config_files_alone_never_count_as_installed_software() {
        let fx = IsolatedFixture::new();
        let agent_dir = fx.home.join(".omp").join("agent");
        fs::create_dir_all(&agent_dir).unwrap();
        fs::write(agent_dir.join("config.yml"), "modelRoles: {}\n").unwrap();
        fs::write(agent_dir.join("AGENTS.md"), "# personal\n").unwrap();

        let target = resolve_omp_persona_with_env(&fx.env(), None).unwrap();
        assert_eq!(target.path, agent_dir.join("AGENTS.md"));
        assert_eq!(target.instance, "default");
        assert_eq!(target.missing, vec![OMP_CLI_DEPENDENCY_NAME]);
    }

    #[test]
    fn installed_cli_without_config_files_is_ready_and_does_not_create_files() {
        let fx = IsolatedFixture::new();
        fx.install_unix_omp(&fx.home.join(".local").join("bin").join("omp"));

        let personal = resolve_omp_persona_with_env(&fx.env(), None).unwrap();
        assert_eq!(personal.path, fx.home.join(".omp/agent/AGENTS.md"));
        assert_eq!(personal.instance, "default");
        assert!(personal.missing.is_empty());
        assert!(!fx.home.join(".omp").exists());

        let project = resolve_omp_persona_with_env(&fx.env(), Some(&fx.project)).unwrap();
        assert_eq!(project.path, fx.project.join(".omp/AGENTS.md"));
        assert_eq!(project.instance, "default");
        assert!(project.missing.is_empty());
        assert!(!fx.project.join(".omp").exists());
    }

    #[test]
    fn non_executable_unix_file_and_windows_non_exe_are_not_detected() {
        let fx = IsolatedFixture::new();
        let unix_stub = fx.home.join(".local/bin/omp");
        fs::create_dir_all(unix_stub.parent().unwrap()).unwrap();
        fs::write(&unix_stub, "plain text").unwrap();
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&unix_stub, fs::Permissions::from_mode(0o644)).unwrap();
            let target = resolve_omp_persona_with_env(&fx.env(), None).unwrap();
            assert_eq!(target.missing, vec![OMP_CLI_DEPENDENCY_NAME]);
        }

        let mut win_env = fx.env();
        win_env.is_windows = true;
        let win_exe = fx.home.join("AppData/Local/omp/omp.exe");
        fs::create_dir_all(win_exe.parent().unwrap()).unwrap();
        // Empty placeholder file must not count as installed CLI.
        fs::write(&win_exe, b"").unwrap();
        let win_empty = resolve_omp_persona_with_env(&win_env, None).unwrap();
        assert_eq!(win_empty.missing, vec![OMP_CLI_DEPENDENCY_NAME]);

        fs::write(&win_exe, b"MZ-stub").unwrap();
        let win_target = resolve_omp_persona_with_env(&win_env, None).unwrap();
        assert!(win_target.missing.is_empty());
    }

    #[test]
    fn pi_install_dir_is_recognized_for_standalone_binary_installs() {
        let fx = IsolatedFixture::new();
        let custom_bin = fx.home.join("custom-bin").join("omp");
        fx.install_unix_omp(&custom_bin);
        let mut env = fx.env();
        env.pi_install_dir = Some("~/custom-bin".into());

        let target = resolve_omp_persona_with_env(&env, None).unwrap();
        assert!(target.missing.is_empty());
    }

    #[test]
    fn profiles_and_relocated_agent_dirs_match_omp_precedence_and_non_path_instances() {
        let fx = IsolatedFixture::new();
        fx.install_unix_omp(&fx.home.join(".bun/bin/omp"));

        // Named profile ignores PI_CODING_AGENT_DIR and uses actual profile name.
        let mut named = fx.env();
        named.omp_profile = Some("work".into());
        named.pi_profile = Some("legacy".into());
        named.pi_coding_agent_dir = Some("~/ignored-agent".into());
        let resolved_named = resolve_omp_persona_with_env(&named, None).unwrap();
        assert_eq!(
            resolved_named.path,
            fx.home.join(".omp/profiles/work/agent/AGENTS.md")
        );
        assert_eq!(resolved_named.instance, "work");

        // Explicit blank OMP_PROFILE reverts to default instead of falling back to PI_PROFILE.
        let mut blank = fx.env();
        blank.omp_profile = Some("  ".into());
        blank.pi_profile = Some("work".into());
        let resolved_blank = resolve_omp_persona_with_env(&blank, None).unwrap();
        assert_eq!(resolved_blank.path, fx.home.join(".omp/agent/AGENTS.md"));
        assert_eq!(resolved_blank.instance, "default");

        // Default profile expands ~ in PI_CODING_AGENT_DIR and produces a stable non-path fingerprint.
        let mut tilde = fx.env();
        tilde.pi_coding_agent_dir = Some("~/alt-omp-agent".into());
        let resolved_tilde = resolve_omp_persona_with_env(&tilde, None).unwrap();
        assert_eq!(resolved_tilde.path, fx.home.join("alt-omp-agent/AGENTS.md"));
        assert!(resolved_tilde.instance.starts_with("default-"));
        assert!(!resolved_tilde.instance.contains('/'));
        assert!(!resolved_tilde.instance.contains("alt-omp-agent"));
        assert_eq!(
            resolved_tilde.instance,
            resolve_omp_persona_with_env(&tilde, None).unwrap().instance
        );

        // Invalid uppercase / reserved device profile fails with static-safe error.
        let mut bad = fx.env();
        bad.omp_profile = Some("Work".into());
        let err = resolve_omp_persona_with_env(&bad, None).unwrap_err();
        assert!(!err.to_string().contains("Work"));

        // PI_CONFIG_DIR relocates the user root (and changes instance fingerprint),
        // while project config remains <project>/.omp/AGENTS.md per OMP docs.
        let mut custom_root = fx.env();
        custom_root.pi_config_dir = Some(".omp-custom".into());
        let personal_custom = resolve_omp_persona_with_env(&custom_root, None).unwrap();
        assert_eq!(
            personal_custom.path,
            fx.home.join(".omp-custom/agent/AGENTS.md")
        );
        assert!(personal_custom.instance.starts_with("default-"));
        assert!(!personal_custom.instance.contains(".omp-custom"));
        let project_custom = resolve_omp_persona_with_env(&custom_root, Some(&fx.project)).unwrap();
        assert_eq!(project_custom.path, fx.project.join(".omp/AGENTS.md"));
        assert_eq!(project_custom.instance, personal_custom.instance);

        // PI_PROFILE legacy fallback works when OMP_PROFILE is unset.
        let mut legacy = fx.env();
        legacy.pi_profile = Some("dev_01".into());
        let resolved_legacy = resolve_omp_persona_with_env(&legacy, None).unwrap();
        assert_eq!(
            resolved_legacy.path,
            fx.home.join(".omp/profiles/dev_01/agent/AGENTS.md")
        );
        assert_eq!(resolved_legacy.instance, "dev_01");
    }

    #[test]
    fn project_resolution_respects_omp_priority_and_avoids_shadowing_or_unread_writes() {
        let fx = IsolatedFixture::new();
        fx.install_unix_omp(&fx.home.join(".local/bin/omp"));
        let env = fx.env();

        // 1. Existing standalone AGENTS.md is preserved (not shadowed by creating .omp/AGENTS.md).
        fs::write(fx.project.join("AGENTS.md"), "# repo rules\n").unwrap();
        let target = resolve_omp_persona_with_env(&env, Some(&fx.project)).unwrap();
        assert_eq!(target.path, fx.project.join("AGENTS.md"));

        // 2. Empty .omp/AGENTS.md does not shadow non-empty standalone AGENTS.md.
        fs::create_dir_all(fx.project.join(".omp")).unwrap();
        fs::write(fx.project.join(".omp/AGENTS.md"), "").unwrap();
        let target = resolve_omp_persona_with_env(&env, Some(&fx.project)).unwrap();
        assert_eq!(target.path, fx.project.join("AGENTS.md"));

        // 3. Non-empty .agents/AGENTS.md (priority 70) beats standalone AGENTS.md (priority 10).
        fs::create_dir_all(fx.project.join(".agents")).unwrap();
        fs::write(fx.project.join(".agents/AGENTS.md"), "# agents dir\n").unwrap();
        let target = resolve_omp_persona_with_env(&env, Some(&fx.project)).unwrap();
        assert_eq!(target.path, fx.project.join(".agents/AGENTS.md"));

        // 4. Non-empty .agent/AGENTS.md precedes .agents/AGENTS.md inside the agents provider.
        fs::create_dir_all(fx.project.join(".agent")).unwrap();
        fs::write(fx.project.join(".agent/AGENTS.md"), "# dot agent\n").unwrap();
        let target = resolve_omp_persona_with_env(&env, Some(&fx.project)).unwrap();
        assert_eq!(target.path, fx.project.join(".agent/AGENTS.md"));

        // 5. .claude/CLAUDE.md (priority 80) shadows .agent/AGENTS.md and AGENTS.md;
        //    native (.omp/AGENTS.md, priority 100) wins without mutating Claude's file.
        fs::create_dir_all(fx.project.join(".claude")).unwrap();
        fs::write(fx.project.join(".claude/CLAUDE.md"), "# claude\n").unwrap();
        let target = resolve_omp_persona_with_env(&env, Some(&fx.project)).unwrap();
        assert_eq!(target.path, fx.project.join(".omp/AGENTS.md"));

        // 6. Non-empty .omp/AGENTS.md (priority 100) always wins directly.
        fs::write(fx.project.join(".omp/AGENTS.md"), "# native omp\n").unwrap();
        let target = resolve_omp_persona_with_env(&env, Some(&fx.project)).unwrap();
        assert_eq!(target.path, fx.project.join(".omp/AGENTS.md"));
    }

    #[test]
    fn disabled_providers_and_extensions_respect_layer_replacement_and_path_scopes() {
        let fx = IsolatedFixture::new();
        fx.install_unix_omp(&fx.home.join(".local/bin/omp"));
        let env = fx.env();
        let agent_dir = fx.home.join(".omp/agent");
        fs::create_dir_all(&agent_dir).unwrap();

        // Global disables native -> personal fails closed, project falls back to standalone AGENTS.md.
        fs::write(
            agent_dir.join("config.yml"),
            "disabledProviders:\n  - native\n",
        )
        .unwrap();
        assert!(resolve_omp_persona_with_env(&env, None).is_err());
        let project = resolve_omp_persona_with_env(&env, Some(&fx.project)).unwrap();
        assert_eq!(project.path, fx.project.join("AGENTS.md"));

        // With native disabled and .claude/CLAUDE.md present, writing AGENTS.md would be unread -> fail closed.
        fs::create_dir_all(fx.project.join(".claude")).unwrap();
        fs::write(fx.project.join(".claude/CLAUDE.md"), "# claude\n").unwrap();
        assert!(resolve_omp_persona_with_env(&env, Some(&fx.project)).is_err());

        // Project .omp/config.yml replaces global disabledProviders wholesale (re-enabling native, disabling claude).
        fs::create_dir_all(fx.project.join(".omp")).unwrap();
        fs::write(
            fx.project.join(".omp/config.yml"),
            "disabledProviders:\n  - claude\n",
        )
        .unwrap();
        fs::write(fx.project.join("AGENTS.md"), "# standalone\n").unwrap();
        let project = resolve_omp_persona_with_env(&env, Some(&fx.project)).unwrap();
        assert_eq!(project.path, fx.project.join("AGENTS.md"));

        // Path-scoped disabledProviders in global config applies only under matching project prefix.
        fs::remove_file(fx.project.join(".omp/config.yml")).unwrap();
        let parent_raw = fx.project.parent().unwrap().to_string_lossy();
        let prefix_json =
            serde_json::to_string(&strip_windows_verbatim(parent_raw.as_ref()).replace('\\', "/"))
                .unwrap();
        let scoped_yaml = format!(
            "disabledProviders:\n  - path: {prefix_json}\n    providers:\n      - native\n      - claude\n"
        );
        fs::write(agent_dir.join("config.yml"), scoped_yaml).unwrap();
        // Personal scope stays allowed (path-scoped entry only affects matching project tree).
        assert_eq!(
            resolve_omp_persona_with_env(&env, None).unwrap().path,
            agent_dir.join("AGENTS.md")
        );
        // Project under prefix has native & claude disabled -> resolves to standalone AGENTS.md.
        assert_eq!(
            resolve_omp_persona_with_env(&env, Some(&fx.project))
                .unwrap()
                .path,
            fx.project.join("AGENTS.md")
        );

        // disabledExtensions blocks exact scope.
        fs::write(
            agent_dir.join("config.yml"),
            "disabledExtensions:\n  - context-file:project:AGENTS.md\n",
        )
        .unwrap();
        assert!(resolve_omp_persona_with_env(&env, Some(&fx.project)).is_err());
        assert!(resolve_omp_persona_with_env(&env, None).is_ok());

        // PI_CONFIG_FILES overlay replaces project/global disabledExtensions.
        let overlay = fx.home.join("overlay.yml");
        fs::write(&overlay, "disabledExtensions: []\n").unwrap();
        let mut with_overlay = env.clone();
        with_overlay.pi_config_files = Some(overlay.into_os_string());
        assert_eq!(
            resolve_omp_persona_with_env(&with_overlay, Some(&fx.project))
                .unwrap()
                .path,
            fx.project.join(".omp/AGENTS.md")
        );
    }

    #[test]
    fn home_as_project_and_invalid_project_paths_are_rejected() {
        let fx = IsolatedFixture::new();
        let env = fx.env();
        assert!(resolve_omp_persona_with_env(&env, Some(&fx.home)).is_err());
        assert!(resolve_omp_persona_with_env(&env, Some(Path::new("relative/project"))).is_err());
        assert!(resolve_omp_persona_with_env(&env, Some(&fx.project.join("../escape"))).is_err());
    }
}
