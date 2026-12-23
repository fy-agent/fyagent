use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::AppError;

const CODEX_CLI_DEPENDENCY: &str = "Codex CLI";
const OVERRIDE_INSTRUCTIONS_FILE: &str = "AGENTS.override.md";
const DEFAULT_INSTRUCTIONS_FILE: &str = "AGENTS.md";
const CONFIG_TOML_FILE: &str = "config.toml";
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const INSTANCE_DOMAIN: &str = "fyagent:persona:codex:v1";

const ERR_INVALID_OVERRIDE_DIR: &str =
    "Codex 自定义配置目录无效或无法作为目录使用。请在设置中检查路径后再试。";
const ERR_INVALID_CODEX_HOME: &str =
    "CODEX_HOME 配置的路径格式无效。请改为有效的绝对目录路径后再试。";
const ERR_CODEX_HOME_NOT_FOUND: &str =
    "CODEX_HOME 指向的配置目录不存在。请先创建该目录或修正环境变量后再试。";
const ERR_CODEX_HOME_NOT_DIR: &str =
    "CODEX_HOME 指向的位置不是可用目录。请检查环境变量与目录权限后再试。";
const ERR_INVALID_DEFAULT_HOME: &str =
    "默认 Codex 配置目录无法访问或已被同名文件占用。请清理或修正后再试。";
const ERR_INVALID_CONFIG_TOML: &str =
    "Codex 配置文件 config.toml 无法读取或格式无效。请检查并修复该文件后再试。";
const ERR_PROJECT_DOC_DISABLED: &str =
    "当前 Codex 配置已禁用项目规则读取（project_doc_max_bytes 为 0）。请先在 config.toml 中调大该值后再试。";
const ERR_INVALID_PROJECT_PATH: &str = "所选项目目录路径无效。请重新选择有效的项目根目录。";
const ERR_PROJECT_NOT_FOUND: &str = "所选项目目录不存在。请重新选择已存在的项目根目录。";
const ERR_PROJECT_NOT_DIR: &str = "所选项目路径不是可用目录。请重新选择项目根目录并检查权限。";
const ERR_TARGET_UNUSABLE: &str =
    "Codex 规则目标位置存在失效链接或被同名目录占用。请检查目标目录并清理后再试。";

pub(super) fn resolve(project: Option<&Path>) -> Result<super::Destination, AppError> {
    let inputs = HostInputs::capture();
    resolve_with(project, &inputs)
}

struct HostInputs {
    home_dir: PathBuf,
    override_dir: Option<PathBuf>,
    codex_home_env: Option<OsString>,
    local_app_data: Option<PathBuf>,
    roaming_app_data: Option<PathBuf>,
    software_detected: bool,
}

impl HostInputs {
    fn capture() -> Self {
        let test_home_isolated = active_test_home().is_some();
        let home_dir = crate::config::get_home_dir();
        let override_dir = crate::settings::get_codex_override_dir();
        let codex_home_env = host_codex_home_env(test_home_isolated);
        let (local_app_data, roaming_app_data) = host_windows_app_data_dirs(test_home_isolated);
        let software_detected = crate::agent_install::persona_installed(
            crate::services::external_agents::AgentCatalogId::Codex,
        );
        Self {
            home_dir,
            override_dir,
            codex_home_env,
            local_app_data,
            roaming_app_data,
            software_detected,
        }
    }
}

#[derive(Default)]
struct EffectiveCodexConfig {
    active_profile: Option<String>,
    project_doc_fallback_filenames: Vec<String>,
    project_doc_max_bytes: Option<i64>,
}

fn resolve_with(
    project: Option<&Path>,
    inputs: &HostInputs,
) -> Result<super::Destination, AppError> {
    let codex_home = resolve_codex_home(inputs)?;
    let validated_project = match project {
        Some(dir) => Some(validate_project_dir(dir)?),
        None => None,
    };

    let config = inspect_codex_configs(&codex_home, validated_project.as_deref())?;
    if validated_project.is_some() && config.project_doc_max_bytes == Some(0) {
        return Err(AppError::Config(ERR_PROJECT_DOC_DISABLED.into()));
    }

    let path = match validated_project.as_deref() {
        None => {
            let candidates = personal_candidate_filenames();
            select_instruction_target(&codex_home, &candidates)?
        }
        Some(project_dir) => {
            let candidates = project_candidate_filenames(&config.project_doc_fallback_filenames);
            select_instruction_target(project_dir, &candidates)?
        }
    };

    let instance = compute_instance_id(&codex_home, config.active_profile.as_deref());
    let missing = if inputs.software_detected {
        Vec::new()
    } else {
        vec![CODEX_CLI_DEPENDENCY.to_string()]
    };

    Ok(super::Destination {
        path,
        instance,
        missing,
    })
}

fn resolve_codex_home(inputs: &HostInputs) -> Result<PathBuf, AppError> {
    if let Some(raw_override) = inputs.override_dir.as_ref() {
        let Some(raw_text) = raw_override.to_str() else {
            return Err(AppError::Config(ERR_INVALID_OVERRIDE_DIR.into()));
        };
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            return Err(AppError::Config(ERR_INVALID_OVERRIDE_DIR.into()));
        }
        let expanded = expand_codex_dir_string(
            trimmed,
            &inputs.home_dir,
            inputs.local_app_data.as_deref(),
            inputs.roaming_app_data.as_deref(),
            ERR_INVALID_OVERRIDE_DIR,
        )?;
        let dir = validate_and_clean_dir_path(&expanded, ERR_INVALID_OVERRIDE_DIR, false)?;
        ensure_creatable_or_existing_dir(&dir, ERR_INVALID_OVERRIDE_DIR)?;
        return Ok(dir);
    }

    if let Some(raw_env) = inputs.codex_home_env.as_ref() {
        let Some(raw_text) = raw_env.to_str() else {
            return Err(AppError::Config(ERR_INVALID_CODEX_HOME.into()));
        };
        let trimmed = raw_text.trim();
        if !trimmed.is_empty() {
            let expanded = expand_codex_dir_string(
                trimmed,
                &inputs.home_dir,
                inputs.local_app_data.as_deref(),
                inputs.roaming_app_data.as_deref(),
                ERR_INVALID_CODEX_HOME,
            )?;
            let dir = validate_and_clean_dir_path(&expanded, ERR_INVALID_CODEX_HOME, false)?;
            match fs::symlink_metadata(&dir) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    return Err(AppError::Config(ERR_CODEX_HOME_NOT_FOUND.into()));
                }
                Err(_) => return Err(AppError::Config(ERR_CODEX_HOME_NOT_DIR.into())),
                Ok(_) => match fs::metadata(&dir) {
                    Ok(meta) if meta.is_dir() => return Ok(dir),
                    _ => return Err(AppError::Config(ERR_CODEX_HOME_NOT_DIR.into())),
                },
            }
        }
    }

    let home = validate_and_clean_dir_path(&inputs.home_dir, ERR_INVALID_DEFAULT_HOME, false)?;
    let default_dir = home.join(".codex");
    ensure_creatable_or_existing_dir(&default_dir, ERR_INVALID_DEFAULT_HOME)?;
    Ok(default_dir)
}

fn validate_project_dir(project: &Path) -> Result<PathBuf, AppError> {
    let dir = validate_and_clean_dir_path(project, ERR_INVALID_PROJECT_PATH, true)?;
    match fs::symlink_metadata(&dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            Err(AppError::InvalidInput(ERR_PROJECT_NOT_FOUND.into()))
        }
        Err(_) => Err(AppError::InvalidInput(ERR_PROJECT_NOT_DIR.into())),
        Ok(_) => match fs::metadata(&dir) {
            Ok(meta) if meta.is_dir() => Ok(dir),
            _ => Err(AppError::InvalidInput(ERR_PROJECT_NOT_DIR.into())),
        },
    }
}

fn expand_codex_dir_string(
    raw: &str,
    home_dir: &Path,
    local_app_data: Option<&Path>,
    roaming_app_data: Option<&Path>,
    err_msg: &'static str,
) -> Result<PathBuf, AppError> {
    if contains_forbidden_char(raw) {
        return Err(AppError::Config(err_msg.into()));
    }

    if raw == "~" {
        return Ok(home_dir.to_path_buf());
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return Ok(home_dir.join(rest));
    }

    for (token, replacement) in [
        ("%USERPROFILE%", Some(home_dir)),
        ("%LOCALAPPDATA%", local_app_data),
        ("%APPDATA%", roaming_app_data),
    ] {
        if let Some(rest) = strip_case_insensitive_prefix(raw, token) {
            let Some(base) = replacement else {
                return Err(AppError::Config(err_msg.into()));
            };
            if rest.is_empty() {
                return Ok(base.to_path_buf());
            }
            if let Some(subpath) = rest.strip_prefix('\\').or_else(|| rest.strip_prefix('/')) {
                if contains_percent_env_token(subpath) {
                    return Err(AppError::Config(err_msg.into()));
                }
                return Ok(base.join(subpath));
            }
        }
    }

    if contains_percent_env_token(raw) {
        return Err(AppError::Config(err_msg.into()));
    }

    Ok(PathBuf::from(raw))
}

fn strip_case_insensitive_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.len() < prefix.len() || !text.is_char_boundary(prefix.len()) {
        return None;
    }
    text[..prefix.len()]
        .eq_ignore_ascii_case(prefix)
        .then_some(&text[prefix.len()..])
}

fn contains_percent_env_token(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut first = None;
    for (idx, &byte) in bytes.iter().enumerate() {
        if byte == b'%' {
            if let Some(start) = first {
                if idx > start + 1 {
                    return true;
                }
            }
            first = Some(idx);
        }
    }
    false
}

fn validate_and_clean_dir_path(
    path: &Path,
    err_msg: &'static str,
    invalid_input: bool,
) -> Result<PathBuf, AppError> {
    let make_err = || {
        if invalid_input {
            AppError::InvalidInput(err_msg.into())
        } else {
            AppError::Config(err_msg.into())
        }
    };

    let Some(text) = path.to_str() else {
        return Err(make_err());
    };
    if text.trim().is_empty() || contains_forbidden_char(text) || !path.is_absolute() {
        return Err(make_err());
    }

    let mut cleaned = PathBuf::new();
    let mut has_normal = false;
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => cleaned.push(prefix.as_os_str()),
            Component::RootDir => cleaned.push(component.as_os_str()),
            Component::CurDir => {}
            Component::Normal(part) => {
                has_normal = true;
                cleaned.push(part);
            }
            Component::ParentDir => return Err(make_err()),
        }
    }

    if !has_normal {
        return Err(make_err());
    }

    Ok(cleaned)
}

fn ensure_creatable_or_existing_dir(dir: &Path, err_msg: &'static str) -> Result<(), AppError> {
    match fs::symlink_metadata(dir) {
        Ok(_) => match fs::metadata(dir) {
            Ok(meta) if meta.is_dir() => Ok(()),
            _ => Err(AppError::Config(err_msg.into())),
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            for ancestor in dir.ancestors().skip(1) {
                if ancestor.as_os_str().is_empty() {
                    break;
                }
                match fs::symlink_metadata(ancestor) {
                    Ok(_) => {
                        return match fs::metadata(ancestor) {
                            Ok(meta) if meta.is_dir() => Ok(()),
                            _ => Err(AppError::Config(err_msg.into())),
                        };
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(_) => return Err(AppError::Config(err_msg.into())),
                }
            }
            Ok(())
        }
        Err(_) => Err(AppError::Config(err_msg.into())),
    }
}

fn inspect_codex_configs(
    codex_home: &Path,
    project: Option<&Path>,
) -> Result<EffectiveCodexConfig, AppError> {
    let mut effective = EffectiveCodexConfig::default();

    let user_config_path = codex_home.join(CONFIG_TOML_FILE);
    let Some(mut merged_table) = load_optional_toml_table(&user_config_path)? else {
        return Ok(effective);
    };

    if let Some(project_dir) = project {
        if is_project_trusted(&merged_table, project_dir) {
            let project_config_path = project_dir.join(".codex").join(CONFIG_TOML_FILE);
            if let Some(project_table) = load_optional_toml_table(&project_config_path)? {
                merge_toml_tables(&mut merged_table, project_table);
            }
        }
    }

    apply_config_layer(&merged_table, &mut effective)?;
    Ok(effective)
}

fn merge_toml_tables(base: &mut toml::Table, overlay: toml::Table) {
    for (key, overlay_val) in overlay {
        match (base.get_mut(&key), overlay_val) {
            (Some(toml::Value::Table(base_sub)), toml::Value::Table(overlay_sub)) => {
                merge_toml_tables(base_sub, overlay_sub);
            }
            (_, replacement) => {
                base.insert(key, replacement);
            }
        }
    }
}

fn load_optional_toml_table(path: &Path) -> Result<Option<toml::Table>, AppError> {
    let Some(bytes) = crate::config::read_user_file_limited(path, MAX_CONFIG_BYTES)
        .map_err(|_| AppError::Config(ERR_INVALID_CONFIG_TOML.into()))?
    else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| AppError::Config(ERR_INVALID_CONFIG_TOML.into()))?;
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    let table = stripped
        .parse::<toml::Table>()
        .map_err(|_| AppError::Config(ERR_INVALID_CONFIG_TOML.into()))?;
    Ok(Some(table))
}

fn apply_config_layer(
    table: &toml::Table,
    effective: &mut EffectiveCodexConfig,
) -> Result<(), AppError> {
    let layer_profile = match table.get("profile") {
        None => None,
        Some(toml::Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                if contains_forbidden_char(trimmed) {
                    return Err(AppError::Config(ERR_INVALID_CONFIG_TOML.into()));
                }
                Some(trimmed.to_string())
            }
        }
        Some(_) => return Err(AppError::Config(ERR_INVALID_CONFIG_TOML.into())),
    };

    if let Some(profile) = layer_profile.as_ref() {
        effective.active_profile = Some(profile.clone());
    }

    let (top_fallbacks, top_max_bytes) = extract_doc_settings(table)?;
    if let Some(fallbacks) = top_fallbacks {
        effective.project_doc_fallback_filenames = fallbacks;
    }
    if let Some(max_bytes) = top_max_bytes {
        effective.project_doc_max_bytes = Some(max_bytes);
    }

    let profile_to_lookup = layer_profile
        .as_deref()
        .or(effective.active_profile.as_deref());
    if let Some(profile_name) = profile_to_lookup {
        if let Some(profiles_val) = table.get("profiles") {
            let Some(profiles_table) = profiles_val.as_table() else {
                return Err(AppError::Config(ERR_INVALID_CONFIG_TOML.into()));
            };
            if let Some(selected_val) = profiles_table.get(profile_name) {
                let Some(selected_table) = selected_val.as_table() else {
                    return Err(AppError::Config(ERR_INVALID_CONFIG_TOML.into()));
                };
                let (prof_fallbacks, prof_max_bytes) = extract_doc_settings(selected_table)?;
                if let Some(fallbacks) = prof_fallbacks {
                    effective.project_doc_fallback_filenames = fallbacks;
                }
                if let Some(max_bytes) = prof_max_bytes {
                    effective.project_doc_max_bytes = Some(max_bytes);
                }
            }
        }
    } else if let Some(profiles_val) = table.get("profiles") {
        if !profiles_val.is_table() {
            return Err(AppError::Config(ERR_INVALID_CONFIG_TOML.into()));
        }
    }

    Ok(())
}

fn extract_doc_settings(
    table: &toml::Table,
) -> Result<(Option<Vec<String>>, Option<i64>), AppError> {
    let fallbacks = match table.get("project_doc_fallback_filenames") {
        None => None,
        Some(toml::Value::Array(items)) => {
            let mut names = Vec::with_capacity(items.len());
            for item in items {
                let Some(raw) = item.as_str() else {
                    return Err(AppError::Config(ERR_INVALID_CONFIG_TOML.into()));
                };
                if is_valid_fallback_filename(raw) {
                    names.push(raw.to_string());
                }
            }
            Some(names)
        }
        Some(_) => return Err(AppError::Config(ERR_INVALID_CONFIG_TOML.into())),
    };

    let max_bytes = match table.get("project_doc_max_bytes") {
        None => None,
        Some(toml::Value::Integer(value)) if *value >= 0 => Some(*value),
        Some(_) => return Err(AppError::Config(ERR_INVALID_CONFIG_TOML.into())),
    };

    Ok((fallbacks, max_bytes))
}

fn is_valid_fallback_filename(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':', '\0'])
        && !contains_forbidden_char(name)
}

fn is_project_trusted(user_table: &toml::Table, project_dir: &Path) -> bool {
    let Some(projects) = user_table.get("projects").and_then(toml::Value::as_table) else {
        return false;
    };
    let target_identity = normalize_identity_path(project_dir);
    projects.iter().any(|(key, entry)| {
        let trusted = entry
            .as_table()
            .and_then(|tbl| tbl.get("trust_level"))
            .and_then(toml::Value::as_str)
            == Some("trusted");
        if !trusted {
            return false;
        }
        let key_path = Path::new(key);
        key_path.is_absolute() && normalize_identity_path(key_path) == target_identity
    })
}

fn personal_candidate_filenames() -> Vec<String> {
    vec![
        OVERRIDE_INSTRUCTIONS_FILE.to_string(),
        DEFAULT_INSTRUCTIONS_FILE.to_string(),
    ]
}

fn project_candidate_filenames(fallbacks: &[String]) -> Vec<String> {
    let mut candidates = personal_candidate_filenames();
    for fallback in fallbacks {
        if is_valid_fallback_filename(fallback) && !candidates.contains(fallback) {
            candidates.push(fallback.clone());
        }
    }
    candidates
}

fn select_instruction_target(base_dir: &Path, candidates: &[String]) -> Result<PathBuf, AppError> {
    for name in candidates {
        let path = base_dir.join(name);
        let Some(bytes) = crate::config::read_user_file_limited(&path, 1024 * 1024)
            .map_err(|_| AppError::Config(ERR_TARGET_UNUSABLE.into()))?
        else {
            continue;
        };
        if bytes.iter().all(u8::is_ascii_whitespace) && name == OVERRIDE_INSTRUCTIONS_FILE {
            continue;
        }
        // A fallback name is configurable. Never publish to a configuration
        // file or an executable even when a trusted project lists one.
        if !path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("txt"))
        {
            return Err(AppError::Config(ERR_TARGET_UNUSABLE.into()));
        }
        return Ok(path);
    }
    Ok(base_dir.join(DEFAULT_INSTRUCTIONS_FILE))
}

fn compute_instance_id(codex_home: &Path, active_profile: Option<&str>) -> String {
    let normalized_home = normalize_identity_path(codex_home);
    let profile = active_profile.unwrap_or("");

    let mut hasher = Sha256::new();
    update_len_prefixed(&mut hasher, INSTANCE_DOMAIN.as_bytes());
    update_len_prefixed(&mut hasher, normalized_home.as_bytes());
    update_len_prefixed(&mut hasher, profile.as_bytes());
    let digest = hasher.finalize();

    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("codex:{hex}")
}

fn update_len_prefixed(hasher: &mut Sha256, bytes: &[u8]) {
    let len = bytes.len() as u64;
    hasher.update(len.to_le_bytes());
    hasher.update(bytes);
}

fn normalize_identity_path(path: &Path) -> String {
    let mut trailing = Vec::new();
    let mut cursor = path;
    let resolved = loop {
        if let Ok(canonical) = fs::canonicalize(cursor) {
            let mut full = canonical;
            for part in trailing.into_iter().rev() {
                full.push(part);
            }
            break full;
        }
        let Some(name) = cursor.file_name() else {
            break path.to_path_buf();
        };
        let Some(parent) = cursor.parent() else {
            break path.to_path_buf();
        };
        trailing.push(name.to_os_string());
        cursor = parent;
    };

    let raw = resolved.to_string_lossy();
    let stripped = strip_windows_verbatim_drive(&raw);
    let mut normalized = stripped.replace('\\', "/");
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    #[cfg(target_os = "windows")]
    {
        normalized.make_ascii_lowercase();
    }
    normalized
}

fn strip_windows_verbatim_drive(raw: &str) -> &str {
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/')
        {
            return rest;
        }
    }
    raw
}

fn contains_forbidden_char(text: &str) -> bool {
    text.chars().any(|ch| {
        ch.is_control()
            || matches!(
                ch,
                '\u{061C}'
                    | '\u{200E}'
                    | '\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
            )
    })
}

fn active_test_home() -> Option<PathBuf> {
    #[cfg(any(target_os = "macos", test, feature = "test-hooks"))]
    {
        let raw = std::env::var("FYAGENT_TEST_HOME").ok()?;
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn host_codex_home_env(_test_home_isolated: bool) -> Option<OsString> {
    let raw = std::env::var_os("CODEX_HOME")?;
    (!raw.to_string_lossy().trim().is_empty()).then_some(raw)
}

#[cfg(target_os = "windows")]
fn host_codex_home_env(test_home_isolated: bool) -> Option<OsString> {
    if test_home_isolated || crate::windows_runtime::interactive_user_context().is_none() {
        return None;
    }
    let Ok(shell_user) = crate::windows_runtime::open_shell_user_environment_read() else {
        return None;
    };
    for (name, _) in shell_user.enum_values().filter_map(Result::ok) {
        if name.eq_ignore_ascii_case("CODEX_HOME") {
            if let Ok(value) = shell_user.get_value::<String, _>(&name) {
                if !value.trim().is_empty() {
                    return Some(OsString::from(value));
                }
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn host_windows_app_data_dirs(test_home_isolated: bool) -> (Option<PathBuf>, Option<PathBuf>) {
    if test_home_isolated {
        return (None, None);
    }
    match crate::windows_runtime::interactive_user_context() {
        Some(ctx) => (
            Some(ctx.user_local_app_data().to_path_buf()),
            Some(ctx.user_roaming_app_data().to_path_buf()),
        ),
        None => (None, None),
    }
}

#[cfg(target_os = "macos")]
fn host_windows_app_data_dirs(_test_home_isolated: bool) -> (Option<PathBuf>, Option<PathBuf>) {
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    struct TestFixture {
        root: TempDir,
    }

    impl TestFixture {
        fn new() -> Self {
            Self {
                root: tempfile::tempdir().expect("create tempdir"),
            }
        }

        fn home(&self) -> PathBuf {
            self.root.path().join("home")
        }

        fn inputs(&self) -> HostInputs {
            let home_dir = self.home();
            fs::create_dir_all(&home_dir).expect("create home dir");
            HostInputs {
                home_dir,
                override_dir: None,
                codex_home_env: None,
                local_app_data: None,
                roaming_app_data: None,
                software_detected: true,
            }
        }
    }

    fn expect_ok(res: Result<super::super::Destination, AppError>) -> super::super::Destination {
        match res {
            Ok(dest) => dest,
            Err(err) => panic!("expected Ok(Destination), got Err({err:?})"),
        }
    }

    fn expect_err(res: Result<super::super::Destination, AppError>) -> AppError {
        match res {
            Err(err) => err,
            Ok(dest) => panic!(
                "expected Err(AppError), got Ok(path={}, instance={}, missing={:?})",
                dest.path.display(),
                dest.instance,
                dest.missing
            ),
        }
    }

    #[test]
    fn default_personal_target_does_not_require_existing_codex_dir_or_file() {
        let fx = TestFixture::new();
        let inputs = fx.inputs();

        let before_dir = expect_ok(resolve_with(None, &inputs));
        assert_eq!(before_dir.path, fx.home().join(".codex/AGENTS.md"));
        assert!(before_dir.missing.is_empty());
        assert!(before_dir.instance.starts_with("codex:"));
        assert_eq!(before_dir.instance.len(), "codex:".len() + 32);
        assert!(
            !before_dir
                .instance
                .contains(&fx.home().to_string_lossy().to_string()),
            "instance must never expose raw filesystem paths"
        );
        assert!(
            !fx.home().join(".codex").exists(),
            "resolve must not create directories"
        );

        // Instance identifier remains stable after `.codex/AGENTS.md` is created.
        fs::create_dir_all(fx.home().join(".codex")).unwrap();
        fs::write(fx.home().join(".codex/AGENTS.md"), "# rules\n").unwrap();
        let after_dir = expect_ok(resolve_with(None, &inputs));
        assert_eq!(after_dir.path, fx.home().join(".codex/AGENTS.md"));
        assert_eq!(before_dir.instance, after_dir.instance);
    }

    #[test]
    fn missing_software_reports_codex_cli_without_blocking_creatable_files() {
        let fx = TestFixture::new();
        let mut inputs = fx.inputs();
        inputs.software_detected = false;

        let dest = expect_ok(resolve_with(None, &inputs));
        assert_eq!(dest.path, fx.home().join(".codex/AGENTS.md"));
        assert_eq!(dest.missing, vec!["Codex CLI".to_string()]);
    }

    #[test]
    fn codex_home_env_overrides_default_and_fails_closed_when_missing_or_file() {
        let fx = TestFixture::new();
        let mut inputs = fx.inputs();
        let default_dest = expect_ok(resolve_with(None, &inputs));

        let custom_home = fx.root.path().join("custom-codex-home");
        inputs.codex_home_env = Some(custom_home.as_os_str().to_os_string());

        // Official Codex find_codex_home rejects non-existent CODEX_HOME rather than silently
        // falling back to ~/.codex.
        let missing_err = expect_err(resolve_with(None, &inputs));
        assert!(
            !missing_err
                .to_string()
                .contains(&custom_home.to_string_lossy().to_string()),
            "error must remain static-safe without leaking paths"
        );

        // File at CODEX_HOME is also rejected.
        fs::write(&custom_home, "not a dir").unwrap();
        let _ = expect_err(resolve_with(None, &inputs));
        fs::remove_file(&custom_home).unwrap();

        // Valid CODEX_HOME directory resolves and yields a distinct instance ID.
        fs::create_dir_all(&custom_home).unwrap();
        let custom_dest = expect_ok(resolve_with(None, &inputs));
        assert_eq!(custom_dest.path, custom_home.join("AGENTS.md"));
        assert_ne!(custom_dest.instance, default_dest.instance);
    }

    #[test]
    fn fyagent_override_dir_takes_precedence_over_codex_home_env() {
        let fx = TestFixture::new();
        let mut inputs = fx.inputs();

        let env_home = fx.root.path().join("env-codex");
        fs::create_dir_all(&env_home).unwrap();
        let override_home = fx.root.path().join("settings-override-codex");

        inputs.codex_home_env = Some(env_home.as_os_str().to_os_string());
        inputs.override_dir = Some(override_home.clone());

        let dest = expect_ok(resolve_with(None, &inputs));
        assert_eq!(dest.path, override_home.join("AGENTS.md"));
        assert!(
            !override_home.exists(),
            "resolve must not create override dir"
        );
    }

    #[test]
    fn personal_agents_override_md_takes_precedence_over_agents_md() {
        let fx = TestFixture::new();
        let inputs = fx.inputs();
        let codex_dir = fx.home().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(codex_dir.join("AGENTS.md"), "base personal\n").unwrap();
        fs::write(codex_dir.join("AGENTS.override.md"), "override personal\n").unwrap();

        let dest = expect_ok(resolve_with(None, &inputs));
        assert_eq!(dest.path, codex_dir.join("AGENTS.override.md"));
    }

    #[test]
    fn project_scope_respects_override_default_and_configured_fallbacks() {
        let fx = TestFixture::new();
        let inputs = fx.inputs();
        let codex_dir = fx.home().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(
            codex_dir.join("config.toml"),
            r#"
profile = "work"
project_doc_fallback_filenames = ["IGNORED.md"]

[profiles.work]
project_doc_fallback_filenames = ["../bad.md", "sub/bad.md", ".", "TEAM.md", "LEGACY.md", "TEAM.md"]
"#,
        )
        .unwrap();

        let project = fx.root.path().join("repo");
        fs::create_dir_all(&project).unwrap();

        // 1. Fresh project without files defaults to <project>/AGENTS.md.
        let fresh = expect_ok(resolve_with(Some(&project), &inputs));
        assert_eq!(fresh.path, project.join("AGENTS.md"));

        // 2. Existing configured fallback file is selected so we don't shadow it by creating AGENTS.md.
        fs::write(project.join("LEGACY.md"), "legacy rules\n").unwrap();
        let fallback_hit = expect_ok(resolve_with(Some(&project), &inputs));
        assert_eq!(fallback_hit.path, project.join("LEGACY.md"));

        // 3. Earlier fallback in precedence order wins over later fallback.
        fs::write(project.join("TEAM.md"), "team rules\n").unwrap();
        let earlier_fallback = expect_ok(resolve_with(Some(&project), &inputs));
        assert_eq!(earlier_fallback.path, project.join("TEAM.md"));

        // 4. AGENTS.md wins over fallbacks.
        fs::write(project.join("AGENTS.md"), "agents rules\n").unwrap();
        let agents_hit = expect_ok(resolve_with(Some(&project), &inputs));
        assert_eq!(agents_hit.path, project.join("AGENTS.md"));

        // 5. AGENTS.override.md wins over AGENTS.md and fallbacks.
        fs::write(project.join("AGENTS.override.md"), "override rules\n").unwrap();
        let override_hit = expect_ok(resolve_with(Some(&project), &inputs));
        assert_eq!(override_hit.path, project.join("AGENTS.override.md"));
    }

    #[test]
    fn untrusted_project_config_is_ignored_while_trusted_project_config_applies() {
        let fx = TestFixture::new();
        let inputs = fx.inputs();
        let codex_dir = fx.home().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();

        let project = fx.root.path().join("project-a");
        fs::create_dir_all(project.join(".codex")).unwrap();
        fs::write(
            project.join(".codex/config.toml"),
            r#"project_doc_fallback_filenames = ["CUSTOM_RULES.md"]"#,
        )
        .unwrap();
        fs::write(project.join("CUSTOM_RULES.md"), "custom\n").unwrap();

        // Untrusted project: `.codex/config.toml` must not redirect target to CUSTOM_RULES.md.
        let untrusted = expect_ok(resolve_with(Some(&project), &inputs));
        assert_eq!(untrusted.path, project.join("AGENTS.md"));

        // Mark project trusted in user's `$CODEX_HOME/config.toml`.
        fs::write(
            codex_dir.join("config.toml"),
            format!(
                "[projects.'{}']\ntrust_level = 'trusted'\n",
                project.display()
            ),
        )
        .unwrap();
        let trusted = expect_ok(resolve_with(Some(&project), &inputs));
        assert_eq!(trusted.path, project.join("CUSTOM_RULES.md"));
    }

    #[test]
    fn project_doc_max_bytes_zero_blocks_silent_unread_project_target() {
        let fx = TestFixture::new();
        let inputs = fx.inputs();
        let codex_dir = fx.home().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        fs::write(codex_dir.join("config.toml"), "project_doc_max_bytes = 0\n").unwrap();

        let project = fx.root.path().join("repo");
        fs::create_dir_all(&project).unwrap();

        // Project scope fails closed because Codex ignores project docs when max_bytes == 0.
        let err = expect_err(resolve_with(Some(&project), &inputs));
        assert!(matches!(err, AppError::Config(_)));

        // Personal scope still resolves normally.
        let personal = expect_ok(resolve_with(None, &inputs));
        assert_eq!(personal.path, codex_dir.join("AGENTS.md"));
    }

    #[test]
    fn malformed_config_toml_returns_static_safe_error_without_leaking_secrets() {
        let fx = TestFixture::new();
        let inputs = fx.inputs();
        let codex_dir = fx.home().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();
        let secret_marker = "sk-live-SUPER-SECRET-TOKEN-9999";
        fs::write(
            codex_dir.join("config.toml"),
            format!("broken = {secret_marker}\n"),
        )
        .unwrap();

        let err = expect_err(resolve_with(None, &inputs));
        let msg = err.to_string();
        assert!(!msg.contains(secret_marker), "must not leak TOML content");
        assert!(
            !msg.contains(&codex_dir.to_string_lossy().to_string()),
            "must not leak filesystem path"
        );
    }

    #[test]
    fn rejects_invalid_relative_missing_or_file_project_paths() {
        let fx = TestFixture::new();
        let inputs = fx.inputs();

        assert!(matches!(
            expect_err(resolve_with(Some(Path::new("relative/repo")), &inputs)),
            AppError::InvalidInput(_)
        ));
        assert!(matches!(
            expect_err(resolve_with(Some(Path::new("/")), &inputs)),
            AppError::InvalidInput(_)
        ));
        assert!(matches!(
            expect_err(resolve_with(
                Some(&fx.root.path().join("does-not-exist")),
                &inputs
            )),
            AppError::InvalidInput(_)
        ));

        let file_path = fx.root.path().join("regular-file");
        fs::write(&file_path, "file").unwrap();
        assert!(matches!(
            expect_err(resolve_with(Some(&file_path), &inputs)),
            AppError::InvalidInput(_)
        ));
    }

    #[test]
    fn windows_style_env_expansion_uses_only_explicit_user_roots() {
        let fx = TestFixture::new();
        let home = fx.home();
        let local = home.join("AppData/Local");
        let roaming = home.join("AppData/Roaming");

        let expanded = expand_codex_dir_string(
            r"%userprofile%\.codex-alt",
            &home,
            Some(&local),
            Some(&roaming),
            ERR_INVALID_CODEX_HOME,
        )
        .expect("expand %USERPROFILE%");
        assert_eq!(expanded, home.join(".codex-alt"));

        let rejected = expand_codex_dir_string(
            r"%UNKNOWN_ADMIN_VAR%\.codex",
            &home,
            Some(&local),
            Some(&roaming),
            ERR_INVALID_CODEX_HOME,
        );
        assert!(rejected.is_err());
    }

    #[test]
    fn trusted_project_profile_selects_profile_from_user_config_and_updates_instance() {
        let fx = TestFixture::new();
        let inputs = fx.inputs();
        let codex_dir = fx.home().join(".codex");
        fs::create_dir_all(&codex_dir).unwrap();

        let project = fx.root.path().join("repo-profile");
        fs::create_dir_all(project.join(".codex")).unwrap();
        fs::write(project.join("PROFILE_RULES.md"), "profile rules\n").unwrap();

        fs::write(
            codex_dir.join("config.toml"),
            format!(
                "[profiles.enterprise]\nproject_doc_fallback_filenames = ['PROFILE_RULES.md']\n\n[projects.'{}']\ntrust_level = 'trusted'\n",
                project.display()
            ),
        )
        .unwrap();

        let without_profile = expect_ok(resolve_with(Some(&project), &inputs));
        assert_eq!(without_profile.path, project.join("AGENTS.md"));

        fs::write(
            project.join(".codex/config.toml"),
            "profile = 'enterprise'\n",
        )
        .unwrap();
        let with_profile = expect_ok(resolve_with(Some(&project), &inputs));
        assert_eq!(with_profile.path, project.join("PROFILE_RULES.md"));
        assert_ne!(without_profile.instance, with_profile.instance);
    }

    #[test]
    fn directory_occupying_default_agents_md_or_dangling_override_link_fails_closed() {
        let fx = TestFixture::new();
        let inputs = fx.inputs();
        let project = fx.root.path().join("occupied-repo");
        fs::create_dir_all(project.join("AGENTS.md")).unwrap();

        let dir_err = expect_err(resolve_with(Some(&project), &inputs));
        assert!(matches!(dir_err, AppError::Config(_)));
        fs::remove_dir(project.join("AGENTS.md")).unwrap();

        #[cfg(target_os = "macos")]
        {
            std::os::unix::fs::symlink(
                project.join("nonexistent-target.md"),
                project.join("AGENTS.override.md"),
            )
            .unwrap();
            let link_err = expect_err(resolve_with(Some(&project), &inputs));
            assert!(matches!(link_err, AppError::Config(_)));
        }
    }

    #[test]
    fn configured_fallback_cannot_redirect_instruction_writes_to_structured_config() {
        let fx = TestFixture::new();
        let root = fx.root.path();
        fs::write(root.join("config.toml"), "text=1").unwrap();
        assert!(select_instruction_target(root, &["config.toml".into()]).is_err());
    }
}
