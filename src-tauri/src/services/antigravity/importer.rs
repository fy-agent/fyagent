//! Read-only Google Antigravity local configuration import preview.
//!
//! Guarantees:
//! - Strictly read-only: never writes, creates, or modifies any file on disk.
//! - Rejects symlinks, reparse points, and canonical paths escaping the configured root.
//! - Enforces file-size and directory-entry caps so huge files cannot exhaust memory.
//! - Strictly redacts secrets: never emits MCP `env` or `headers` values, strips URL
//!   credentials/query/fragment, and redacts secret-bearing CLI argument values.
//! - Explicitly excludes `builtin` skill directories from user skill previews.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use url::Url;

pub(crate) const MAX_JSON_CONFIG_BYTES: u64 = 2 * 1024 * 1024;
pub(crate) const MAX_RULE_PREVIEW_BYTES: u64 = 1024 * 1024;
pub(crate) const MAX_SKILL_FRONTMATTER_BYTES: u64 = 64 * 1024;
pub(crate) const MAX_DIR_ENTRIES: usize = 512;

/// Official single-rule expanded byte limit documented by Google Antigravity (Issue #523).
pub(crate) const GEMINI_RULE_MAX_BYTES: u64 = 24_000;
/// Official global always-on rules token budget (`defaultRulesBudget`, Issue #523).
pub(crate) const GEMINI_RULES_TOKEN_BUDGET: u64 = 20_000;
pub(crate) const REDACTED_VALUE: &str = "[REDACTED]";

/// Caller-supplied roots for testable, read-only Antigravity discovery.
#[derive(Debug, Clone)]
pub(crate) struct AntigravityConfigRoots {
    pub gemini_dir: PathBuf,
    pub agents_dir: Option<PathBuf>,
    pub workspace_dir: Option<PathBuf>,
}

impl AntigravityConfigRoots {
    pub(crate) fn resolve_default() -> Self {
        let home = crate::config::get_home_dir();
        Self {
            gemini_dir: crate::gemini_config::get_gemini_dir(),
            agents_dir: Some(home.join(".agents")),
            workspace_dir: None,
        }
    }

    pub(crate) fn from_home(home: &Path) -> Self {
        Self {
            gemini_dir: home.join(".gemini"),
            agents_dir: Some(home.join(".agents")),
            workspace_dir: None,
        }
    }

    pub(crate) fn with_workspace(mut self, workspace_dir: PathBuf) -> Self {
        self.workspace_dir = Some(workspace_dir);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct AntigravityImportPreview {
    pub mcp_config: McpConfigPreview,
    pub skills: SkillsPreview,
    pub projects: ProjectsPreview,
    pub gemini_md: Vec<GeminiRuleBudgetPreview>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum McpTransport {
    Stdio,
    StreamableHttp,
    Unknown,
}

/// Key-only preview entry for MCP `env` / `headers` (values are never retained).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct McpKeyPreview {
    pub name: String,
    pub sensitive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct McpServerPreview {
    pub name: String,
    pub transport: McpTransport,
    pub command: Option<String>,
    pub args_redacted: Vec<String>,
    pub url_sanitized: Option<String>,
    pub legacy_server_url_key: bool,
    pub env_keys: Vec<McpKeyPreview>,
    pub header_keys: Vec<McpKeyPreview>,
    pub disabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct McpConfigPreview {
    pub exists: bool,
    pub source_path: Option<PathBuf>,
    pub servers: Vec<McpServerPreview>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SkillScope {
    UserAgents,
    GeminiConfig,
    WorkspaceAgents,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SkillPreview {
    pub name: String,
    pub description: Option<String>,
    pub dir_name: String,
    pub path: PathBuf,
    pub scope: SkillScope,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SkillsPreview {
    pub skills: Vec<SkillPreview>,
    pub excluded_builtin_count: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ProjectEntryPreview {
    pub name: Option<String>,
    pub path: Option<String>,
    pub id: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ProjectsPreview {
    pub exists: bool,
    pub projects: Vec<ProjectEntryPreview>,
    pub warnings: Vec<String>,
}

/// Metadata-only budget preview for `GEMINI.md` (never includes raw file content).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct GeminiRuleBudgetPreview {
    pub exists: bool,
    pub path: Option<PathBuf>,
    pub byte_len: u64,
    pub char_count: Option<usize>,
    pub estimated_tokens: Option<u64>,
    pub exceeds_rule_byte_budget: bool,
    pub exceeds_rules_token_budget: bool,
    pub oversized: bool,
    pub warning: Option<String>,
}

#[derive(Debug)]
enum FileReadError {
    NotFound,
    SymlinkRejected,
    NotRegularFile,
    EscapesRoot,
    Oversized { byte_len: u64 },
    Io(std::io::ErrorKind),
}

/// Builds a complete read-only import preview from the given roots.
pub(crate) fn preview_import(roots: &AntigravityConfigRoots) -> AntigravityImportPreview {
    preview_import_with_caps(
        roots,
        MAX_JSON_CONFIG_BYTES,
        MAX_RULE_PREVIEW_BYTES,
        MAX_SKILL_FRONTMATTER_BYTES,
    )
}

pub(crate) fn preview_import_with_caps(
    roots: &AntigravityConfigRoots,
    max_json_bytes: u64,
    max_rule_bytes: u64,
    max_skill_bytes: u64,
) -> AntigravityImportPreview {
    let mcp_config = preview_mcp_config(&roots.gemini_dir, max_json_bytes);
    let skills = preview_skills(roots, max_skill_bytes);
    let projects = preview_projects(&roots.gemini_dir, max_json_bytes);
    let gemini_md = preview_gemini_rules(roots, max_rule_bytes);

    AntigravityImportPreview {
        mcp_config,
        skills,
        projects,
        gemini_md,
    }
}

pub(crate) fn preview_mcp_config(gemini_dir: &Path, max_bytes: u64) -> McpConfigPreview {
    let config_path = gemini_dir.join("config").join("mcp_config.json");
    let raw = match read_bounded_regular_file(gemini_dir, &config_path, max_bytes) {
        Ok(bytes) => bytes,
        Err(FileReadError::NotFound) => {
            return McpConfigPreview {
                exists: false,
                source_path: None,
                servers: Vec::new(),
                warnings: Vec::new(),
            };
        }
        Err(err) => {
            return McpConfigPreview {
                exists: matches!(err, FileReadError::Oversized { .. }),
                source_path: Some(config_path),
                servers: Vec::new(),
                warnings: vec![format_read_warning("mcp_config.json", err)],
            };
        }
    };

    let Ok(value) = serde_json::from_slice::<Value>(&raw) else {
        return McpConfigPreview {
            exists: true,
            source_path: Some(config_path),
            servers: Vec::new(),
            warnings: vec!["mcp_config.json is not valid JSON".to_string()],
        };
    };

    let Some(servers_obj) = value.get("mcpServers").and_then(Value::as_object) else {
        return McpConfigPreview {
            exists: true,
            source_path: Some(config_path),
            servers: Vec::new(),
            warnings: vec!["mcp_config.json does not contain an mcpServers object".to_string()],
        };
    };

    let mut warnings = Vec::new();
    let mut servers = Vec::with_capacity(servers_obj.len());
    let mut entries: Vec<(&String, &Value)> = servers_obj.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));

    for (name, entry) in entries {
        let Some(obj) = entry.as_object() else {
            warnings.push(format!("mcp server '{name}' entry is not an object"));
            continue;
        };
        servers.push(parse_mcp_server_preview(name, obj));
    }

    McpConfigPreview {
        exists: true,
        source_path: Some(config_path),
        servers,
        warnings,
    }
}

fn parse_mcp_server_preview(name: &str, obj: &Map<String, Value>) -> McpServerPreview {
    let command = obj
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let raw_args: Vec<String> = obj
        .get("args")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let url_field = obj
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let legacy_server_url = obj
        .get("serverUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (raw_url, legacy_server_url_key) = match (url_field, legacy_server_url) {
        (Some(url), _) => (Some(url), false),
        (None, Some(url)) => (Some(url), true),
        (None, None) => (None, false),
    };

    let transport = if command.is_some() {
        McpTransport::Stdio
    } else if raw_url.is_some() {
        McpTransport::StreamableHttp
    } else {
        McpTransport::Unknown
    };

    let env_keys = extract_redacted_keys(obj.get("env"));
    let header_keys = extract_redacted_keys(obj.get("headers"));
    let disabled = obj
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    McpServerPreview {
        name: name.to_string(),
        transport,
        command,
        args_redacted: redact_cli_args(&raw_args),
        url_sanitized: raw_url.map(sanitize_url_for_preview),
        legacy_server_url_key,
        env_keys,
        header_keys,
        disabled,
    }
}

fn extract_redacted_keys(value: Option<&Value>) -> Vec<McpKeyPreview> {
    let Some(map) = value.and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut keys: Vec<McpKeyPreview> = map
        .keys()
        .map(|key| McpKeyPreview {
            name: key.clone(),
            sensitive: is_sensitive_key(key),
        })
        .collect();
    keys.sort_by(|a, b| a.name.cmp(&b.name));
    keys
}

pub(crate) fn is_sensitive_key(name: &str) -> bool {
    if crate::provider::is_sensitive_config_key(name) {
        return true;
    }
    let normalized = name.replace('-', "_").to_ascii_uppercase();
    matches!(
        normalized.as_str(),
        "AUTH_HEADER" | "SESSION_COOKIE" | "COOKIE" | "BEARER" | "OAUTH_TOKEN" | "X_GOOG_API_KEY"
    ) || normalized.contains("OAUTH")
        || normalized.contains("SESSION_ID")
        || normalized.contains("APIKEY")
        || normalized.contains("API_KEY")
        || normalized.contains("SECRET")
        || normalized.contains("PASSWORD")
        || normalized.contains("PRIVATE")
        || normalized.ends_with("_TOKEN")
}

fn sanitize_url_for_preview(raw: &str) -> String {
    let Ok(mut parsed) = Url::parse(raw) else {
        return REDACTED_VALUE.to_string();
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return REDACTED_VALUE.to_string();
    }
    if parsed.host_str().is_none() {
        return REDACTED_VALUE.to_string();
    }
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);
    parsed.to_string()
}

fn redact_cli_args(args: &[String]) -> Vec<String> {
    let mut result = Vec::with_capacity(args.len());
    let mut redact_next = false;

    for arg in args {
        if redact_next {
            result.push(REDACTED_VALUE.to_string());
            redact_next = false;
            continue;
        }

        if looks_like_url(arg) {
            result.push(sanitize_url_for_preview(arg));
            continue;
        }

        if let Some((flag, _value)) = arg.split_once('=') {
            let trimmed_flag = flag.trim_start_matches('-');
            if is_sensitive_flag_name(trimmed_flag) {
                result.push(format!("{flag}={REDACTED_VALUE}"));
                continue;
            }
            if looks_like_url(_value) {
                result.push(format!("{flag}={}", sanitize_url_for_preview(_value)));
                continue;
            }
        }

        let trimmed_flag = arg.trim_start_matches('-');
        if arg.starts_with('-') && is_sensitive_flag_name(trimmed_flag) {
            result.push(arg.clone());
            redact_next = true;
            continue;
        }

        if contains_bearer_or_secret_value(arg) {
            result.push(REDACTED_VALUE.to_string());
            continue;
        }

        result.push(arg.clone());
    }

    result
}

fn is_sensitive_flag_name(name: &str) -> bool {
    let normalized = name.replace('-', "_").to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "h" | "header"
            | "headers"
            | "api_key"
            | "apikey"
            | "key"
            | "token"
            | "access_token"
            | "refresh_token"
            | "auth"
            | "authorization"
            | "bearer"
            | "secret"
            | "client_secret"
            | "password"
            | "pwd"
            | "credential"
            | "credentials"
            | "cookie"
    ) || is_sensitive_key(name)
}

fn contains_bearer_or_secret_value(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("bearer ")
        || lower.starts_with("authorization:")
        || lower.starts_with("x-goog-api-key:")
        || lower.starts_with("x-api-key:")
}

fn looks_like_url(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    })
}

pub(crate) fn preview_skills(
    roots: &AntigravityConfigRoots,
    max_skill_bytes: u64,
) -> SkillsPreview {
    let mut skills = Vec::new();
    let mut warnings = Vec::new();
    let mut excluded_builtin_count = 0_usize;

    let mut scan_targets: Vec<(&Path, PathBuf, SkillScope)> = Vec::new();
    if let Some(agents_dir) = roots.agents_dir.as_deref() {
        scan_targets.push((
            agents_dir,
            agents_dir.join("skills"),
            SkillScope::UserAgents,
        ));
    }
    scan_targets.push((
        &roots.gemini_dir,
        roots.gemini_dir.join("config").join("skills"),
        SkillScope::GeminiConfig,
    ));
    if let Some(workspace_dir) = roots.workspace_dir.as_deref() {
        scan_targets.push((
            workspace_dir,
            workspace_dir.join(".agents").join("skills"),
            SkillScope::WorkspaceAgents,
        ));
    }

    for (root, skills_dir, scope) in scan_targets {
        scan_skills_dir(
            root,
            &skills_dir,
            scope,
            max_skill_bytes,
            &mut skills,
            &mut excluded_builtin_count,
            &mut warnings,
        );
    }

    // Explicitly note any builtin skills directory present under antigravity runtime dirs
    // without importing them into user skills.
    for runtime_dir in ["antigravity", "antigravity-cli", "antigravity-ide"] {
        let builtin_skills = roots
            .gemini_dir
            .join(runtime_dir)
            .join("builtin")
            .join("skills");
        excluded_builtin_count = excluded_builtin_count
            .saturating_add(count_direct_subdirs(&roots.gemini_dir, &builtin_skills));
    }

    skills.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)));

    SkillsPreview {
        skills,
        excluded_builtin_count,
        warnings,
    }
}

fn scan_skills_dir(
    root: &Path,
    skills_dir: &Path,
    scope: SkillScope,
    max_skill_bytes: u64,
    out: &mut Vec<SkillPreview>,
    excluded_builtin_count: &mut usize,
    warnings: &mut Vec<String>,
) {
    let Ok(canonical_root) = fs::canonicalize(root) else {
        return;
    };
    let Ok(dir_meta) = fs::symlink_metadata(skills_dir) else {
        return;
    };
    if is_symlink_or_reparse(&dir_meta) || !dir_meta.is_dir() {
        if is_symlink_or_reparse(&dir_meta) {
            warnings.push("skipped symlinked skills directory".to_string());
        }
        return;
    }
    let Ok(canonical_skills_dir) = fs::canonicalize(skills_dir) else {
        return;
    };
    if !canonical_skills_dir.starts_with(&canonical_root) {
        warnings.push("skipped skills directory escaping configured root".to_string());
        return;
    }

    let Ok(entries) = fs::read_dir(&canonical_skills_dir) else {
        return;
    };

    for entry in entries.take(MAX_DIR_ENTRIES).flatten() {
        let entry_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&entry_path) else {
            continue;
        };
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().to_string();
        if dir_name.eq_ignore_ascii_case("builtin") || has_builtin_path_segment(&entry_path) {
            let nested = count_direct_subdirs(&canonical_root, &entry_path);
            *excluded_builtin_count = excluded_builtin_count.saturating_add(nested.max(1));
            continue;
        }
        let skill_md = entry_path.join("SKILL.md");
        let bytes = match read_bounded_regular_file(&canonical_root, &skill_md, max_skill_bytes) {
            Ok(bytes) => bytes,
            Err(FileReadError::NotFound) => continue,
            Err(err) => {
                warnings.push(format_read_warning(
                    &format!("skill '{dir_name}' SKILL.md"),
                    err,
                ));
                continue;
            }
        };
        let content = String::from_utf8_lossy(&bytes);
        let (fm_name, fm_description) = parse_skill_frontmatter(&content);
        out.push(SkillPreview {
            name: fm_name.unwrap_or_else(|| dir_name.clone()),
            description: fm_description,
            dir_name,
            path: skill_md,
            scope,
        });
    }
}

fn count_direct_subdirs(root: &Path, dir: &Path) -> usize {
    let Ok(canonical_root) = fs::canonicalize(root) else {
        return 0;
    };
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return 0;
    };
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        return 0;
    }
    let Ok(canonical_dir) = fs::canonicalize(dir) else {
        return 0;
    };
    if !canonical_dir.starts_with(&canonical_root) {
        return 0;
    }
    let Ok(entries) = fs::read_dir(canonical_dir) else {
        return 0;
    };
    entries
        .take(MAX_DIR_ENTRIES)
        .flatten()
        .filter(|entry| {
            fs::symlink_metadata(entry.path())
                .map(|m| !is_symlink_or_reparse(&m) && m.is_dir())
                .unwrap_or(false)
        })
        .count()
}

fn parse_skill_frontmatter(content: &str) -> (Option<String>, Option<String>) {
    let trimmed = content.trim_start_matches('\u{feff}');
    let Some(after_open) = trimmed.strip_prefix("---") else {
        return (None, None);
    };
    let rest = if let Some(s) = after_open.strip_prefix("\r\n") {
        s
    } else if let Some(s) = after_open.strip_prefix('\n') {
        s
    } else {
        return (None, None);
    };
    let Some(end_idx) = rest.find("\n---").or_else(|| rest.find("\r\n---")) else {
        return (None, None);
    };
    let yaml_block = &rest[..end_idx];
    let Ok(mapping) = serde_yaml::from_str::<serde_yaml::Mapping>(yaml_block) else {
        return (None, None);
    };
    let get_str = |key: &str| {
        mapping
            .get(serde_yaml::Value::String(key.to_string()))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    (get_str("name"), get_str("description"))
}

pub(crate) fn preview_projects(gemini_dir: &Path, max_bytes: u64) -> ProjectsPreview {
    let mut exists = false;
    let mut projects = Vec::new();
    let mut warnings = Vec::new();
    let mut seen_keys: BTreeSet<String> = BTreeSet::new();

    let projects_json = gemini_dir.join("projects.json");
    match read_bounded_regular_file(gemini_dir, &projects_json, max_bytes) {
        Ok(raw) => {
            exists = true;
            match serde_json::from_slice::<Value>(&raw) {
                Ok(value) => {
                    parse_projects_value(&value, "projects.json", &mut seen_keys, &mut projects)
                }
                Err(_) => warnings.push("projects.json is not valid JSON".to_string()),
            }
        }
        Err(FileReadError::NotFound) => {}
        Err(err) => {
            exists = matches!(err, FileReadError::Oversized { .. });
            warnings.push(format_read_warning("projects.json", err));
        }
    }

    let config_projects_dir = gemini_dir.join("config").join("projects");
    if let (Ok(canonical_root), Ok(dir_meta)) = (
        fs::canonicalize(gemini_dir),
        fs::symlink_metadata(&config_projects_dir),
    ) {
        if !is_symlink_or_reparse(&dir_meta) && dir_meta.is_dir() {
            if let Ok(canonical_dir) = fs::canonicalize(&config_projects_dir) {
                if canonical_dir.starts_with(&canonical_root) {
                    if let Ok(entries) = fs::read_dir(&canonical_dir) {
                        let mut paths: Vec<PathBuf> = entries
                            .take(MAX_DIR_ENTRIES)
                            .flatten()
                            .map(|entry| entry.path())
                            .filter(|p| {
                                p.extension()
                                    .and_then(|ext| ext.to_str())
                                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                            })
                            .collect();
                        paths.sort();

                        for path in paths {
                            exists = true;
                            let file_label = path
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| "project.json".to_string());
                            match read_bounded_regular_file(&canonical_root, &path, max_bytes) {
                                Ok(raw) => match serde_json::from_slice::<Value>(&raw) {
                                    Ok(value) => parse_single_project_object(
                                        &value,
                                        None,
                                        &format!("config/projects/{file_label}"),
                                        &mut seen_keys,
                                        &mut projects,
                                    ),
                                    Err(_) => warnings.push(format!(
                                        "config/projects/{file_label} is not valid JSON"
                                    )),
                                },
                                Err(err) => warnings.push(format_read_warning(
                                    &format!("config/projects/{file_label}"),
                                    err,
                                )),
                            }
                        }
                    }
                }
            }
        }
    }

    ProjectsPreview {
        exists,
        projects,
        warnings,
    }
}

fn parse_projects_value(
    value: &Value,
    source: &str,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<ProjectEntryPreview>,
) {
    let target = value.get("projects").unwrap_or(value);
    match target {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            for (key, val) in entries {
                match val {
                    Value::String(name) => {
                        push_unique_project(
                            ProjectEntryPreview {
                                name: non_empty(Some(name.as_str())),
                                path: non_empty(Some(key.as_str())),
                                id: None,
                                source: source.to_string(),
                            },
                            seen,
                            out,
                        );
                    }
                    Value::Object(_) => {
                        parse_single_project_object(val, Some(key), source, seen, out);
                    }
                    _ => {
                        push_unique_project(
                            ProjectEntryPreview {
                                name: None,
                                path: non_empty(Some(key.as_str())),
                                id: None,
                                source: source.to_string(),
                            },
                            seen,
                            out,
                        );
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::String(path) => {
                        push_unique_project(
                            ProjectEntryPreview {
                                name: None,
                                path: non_empty(Some(path.as_str())),
                                id: None,
                                source: source.to_string(),
                            },
                            seen,
                            out,
                        );
                    }
                    Value::Object(_) => {
                        parse_single_project_object(item, None, source, seen, out);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn parse_single_project_object(
    value: &Value,
    fallback_key: Option<&str>,
    source: &str,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<ProjectEntryPreview>,
) {
    let Some(obj) = value.as_object() else {
        return;
    };
    let id = non_empty(obj.get("id").and_then(Value::as_str));
    let name = non_empty(obj.get("name").and_then(Value::as_str));
    let explicit_path = non_empty(obj.get("path").and_then(Value::as_str))
        .or_else(|| non_empty(obj.get("workspacePath").and_then(Value::as_str)))
        .or_else(|| non_empty(obj.get("root").and_then(Value::as_str)));
    let path = explicit_path.or_else(|| non_empty(fallback_key));

    if path.is_none() && name.is_none() && id.is_none() {
        return;
    }

    push_unique_project(
        ProjectEntryPreview {
            name,
            path,
            id,
            source: source.to_string(),
        },
        seen,
        out,
    );
}

fn push_unique_project(
    entry: ProjectEntryPreview,
    seen: &mut BTreeSet<String>,
    out: &mut Vec<ProjectEntryPreview>,
) {
    let dedup_key = entry
        .path
        .as_deref()
        .or(entry.id.as_deref())
        .or(entry.name.as_deref())
        .unwrap_or_default()
        .to_string();
    if dedup_key.is_empty() || seen.insert(dedup_key) {
        out.push(entry);
    }
}

pub(crate) fn preview_gemini_rules(
    roots: &AntigravityConfigRoots,
    max_rule_bytes: u64,
) -> Vec<GeminiRuleBudgetPreview> {
    let mut results = Vec::new();
    let candidates = [
        (&roots.gemini_dir, roots.gemini_dir.join("GEMINI.md")),
        (
            &roots.gemini_dir,
            roots.gemini_dir.join("config").join("GEMINI.md"),
        ),
    ];
    for (root, path) in candidates {
        let preview = inspect_gemini_md(root, &path, max_rule_bytes);
        if preview.exists || preview.warning.is_some() {
            results.push(preview);
        }
    }
    if let Some(workspace_dir) = roots.workspace_dir.as_deref() {
        let path = workspace_dir.join("GEMINI.md");
        let preview = inspect_gemini_md(workspace_dir, &path, max_rule_bytes);
        if preview.exists || preview.warning.is_some() {
            results.push(preview);
        }
    }
    results
}

pub(crate) fn inspect_gemini_md(
    root: &Path,
    candidate: &Path,
    max_read_bytes: u64,
) -> GeminiRuleBudgetPreview {
    let (canonical_path, byte_len) = match inspect_file_metadata_only(root, candidate) {
        Ok(info) => info,
        Err(FileReadError::NotFound) => {
            return GeminiRuleBudgetPreview {
                exists: false,
                path: None,
                byte_len: 0,
                char_count: None,
                estimated_tokens: None,
                exceeds_rule_byte_budget: false,
                exceeds_rules_token_budget: false,
                oversized: false,
                warning: None,
            };
        }
        Err(err) => {
            return GeminiRuleBudgetPreview {
                exists: false,
                path: Some(candidate.to_path_buf()),
                byte_len: 0,
                char_count: None,
                estimated_tokens: None,
                exceeds_rule_byte_budget: false,
                exceeds_rules_token_budget: false,
                oversized: false,
                warning: Some(format_read_warning("GEMINI.md", err)),
            };
        }
    };

    let exceeds_rule_byte_budget = byte_len > GEMINI_RULE_MAX_BYTES;
    if byte_len > max_read_bytes {
        let estimated_tokens = byte_len.div_ceil(4);
        return GeminiRuleBudgetPreview {
            exists: true,
            path: Some(canonical_path),
            byte_len,
            char_count: None,
            estimated_tokens: Some(estimated_tokens),
            exceeds_rule_byte_budget,
            exceeds_rules_token_budget: estimated_tokens > GEMINI_RULES_TOKEN_BUDGET,
            oversized: true,
            warning: Some(format!(
                "GEMINI.md ({byte_len} bytes) exceeds preview read cap ({max_read_bytes} bytes)"
            )),
        };
    }

    match read_bounded_regular_file(root, candidate, max_read_bytes) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let char_count = text.chars().count();
            let estimated_tokens = (bytes.len() as u64).div_ceil(4);
            let exceeds_rules_token_budget = estimated_tokens > GEMINI_RULES_TOKEN_BUDGET;
            GeminiRuleBudgetPreview {
                exists: true,
                path: Some(canonical_path),
                byte_len: bytes.len() as u64,
                char_count: Some(char_count),
                estimated_tokens: Some(estimated_tokens),
                exceeds_rule_byte_budget: bytes.len() as u64 > GEMINI_RULE_MAX_BYTES,
                exceeds_rules_token_budget,
                oversized: false,
                warning: None,
            }
        }
        Err(err) => GeminiRuleBudgetPreview {
            exists: true,
            path: Some(canonical_path),
            byte_len,
            char_count: None,
            estimated_tokens: None,
            exceeds_rule_byte_budget,
            exceeds_rules_token_budget: false,
            oversized: matches!(err, FileReadError::Oversized { .. }),
            warning: Some(format_read_warning("GEMINI.md", err)),
        },
    }
}

fn inspect_file_metadata_only(
    root: &Path,
    candidate: &Path,
) -> Result<(PathBuf, u64), FileReadError> {
    let meta = fs::symlink_metadata(candidate).map_err(map_io_error)?;
    if is_symlink_or_reparse(&meta) {
        return Err(FileReadError::SymlinkRejected);
    }
    if !meta.is_file() {
        return Err(FileReadError::NotRegularFile);
    }
    let canonical_root = fs::canonicalize(root).map_err(map_io_error)?;
    let canonical_candidate = fs::canonicalize(candidate).map_err(map_io_error)?;
    if !canonical_candidate.starts_with(&canonical_root) {
        return Err(FileReadError::EscapesRoot);
    }
    Ok((canonical_candidate, meta.len()))
}

fn read_bounded_regular_file(
    root: &Path,
    candidate: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>, FileReadError> {
    let (canonical_candidate, meta_len) = inspect_file_metadata_only(root, candidate)?;
    if meta_len > max_bytes {
        return Err(FileReadError::Oversized { byte_len: meta_len });
    }
    let file = File::open(canonical_candidate).map_err(map_io_error)?;
    let mut buf = Vec::with_capacity((meta_len.min(max_bytes)) as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(map_io_error)?;
    if buf.len() as u64 > max_bytes {
        return Err(FileReadError::Oversized {
            byte_len: buf.len() as u64,
        });
    }
    Ok(buf)
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn has_builtin_path_segment(path: &Path) -> bool {
    path.components().any(|component| {
        matches!(
            component,
            Component::Normal(name) if name.to_string_lossy().eq_ignore_ascii_case("builtin")
        )
    })
}

fn map_io_error(err: std::io::Error) -> FileReadError {
    if err.kind() == std::io::ErrorKind::NotFound {
        FileReadError::NotFound
    } else {
        FileReadError::Io(err.kind())
    }
}

fn format_read_warning(label: &str, err: FileReadError) -> String {
    match err {
        FileReadError::NotFound => format!("{label} not found"),
        FileReadError::SymlinkRejected => format!("{label} skipped because it is a symlink"),
        FileReadError::NotRegularFile => {
            format!("{label} skipped because it is not a regular file")
        }
        FileReadError::EscapesRoot => format!("{label} skipped because it escapes configured root"),
        FileReadError::Oversized { byte_len } => {
            format!("{label} ({byte_len} bytes) exceeds size cap")
        }
        FileReadError::Io(kind) => format!("{label} could not be read ({kind:?})"),
    }
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}
