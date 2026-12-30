//! Read-only Google Antigravity (`agy`) CLI installation and status probe.
//!
//! Invokes only a closed allowlist of non-interactive `agy` subcommands directly
//! (no shell), enforces bounded execution time and output size, and never logs
//! or returns raw credentials, tokens, or unredacted stderr payloads.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const MAX_PROBE_OUTPUT_BYTES: usize = 512 * 1024;
const MAX_PATH_DIRS: usize = 256;
const MAX_VERSION_LEN: usize = 64;
const POLL_INTERVAL: Duration = Duration::from_millis(25);

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Closed allowlist of non-interactive commands this probe may execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AgyProbeCommand {
    Version,
    LoginStatus,
    UsageJson,
}

impl AgyProbeCommand {
    pub(crate) const fn args(self) -> &'static [&'static str] {
        match self {
            Self::Version => &["--version"],
            Self::LoginStatus => &["login", "--status"],
            Self::UsageJson => &["usage", "--json"],
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Version => "agy --version",
            Self::LoginStatus => "agy login --status",
            Self::UsageJson => "agy usage --json",
        }
    }
}

/// Validates an arbitrary argument slice against the closed probe allowlist.
pub(crate) fn validate_allowed_args(args: &[&str]) -> Result<AgyProbeCommand, AgyProbeError> {
    match args {
        ["--version"] => Ok(AgyProbeCommand::Version),
        ["login", "--status"] => Ok(AgyProbeCommand::LoginStatus),
        ["usage", "--json"] => Ok(AgyProbeCommand::UsageJson),
        _ => Err(AgyProbeError::InvalidArguments),
    }
}

/// Structured, credential-free probe failure reasons.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum AgyProbeError {
    NotInstalled,
    InvalidExecutable,
    InvalidArguments,
    Timeout {
        timeout_secs: u64,
    },
    OutputLimitExceeded {
        limit_bytes: usize,
    },
    SpawnFailed {
        detail: String,
    },
    WaitFailed {
        detail: String,
    },
    NonZeroExit {
        exit_code: Option<i32>,
        detail: String,
    },
    MalformedJson {
        detail: String,
    },
}

impl fmt::Display for AgyProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled => write!(f, "agy CLI is not installed"),
            Self::InvalidExecutable => write!(f, "agy executable path is invalid or unsafe"),
            Self::InvalidArguments => write!(f, "agy probe argument is not in the allowlist"),
            Self::Timeout { timeout_secs } => {
                write!(f, "agy probe command timed out after {timeout_secs}s")
            }
            Self::OutputLimitExceeded { limit_bytes } => {
                write!(f, "agy probe output exceeded {limit_bytes} bytes")
            }
            Self::SpawnFailed { detail } => write!(f, "failed to launch agy: {detail}"),
            Self::WaitFailed { detail } => write!(f, "failed while waiting for agy: {detail}"),
            Self::NonZeroExit { exit_code, detail } => match exit_code {
                Some(code) => write!(f, "agy exited with code {code}: {detail}"),
                None => write!(f, "agy terminated without an exit code: {detail}"),
            },
            Self::MalformedJson { detail } => write!(f, "malformed agy JSON output: {detail}"),
        }
    }
}

impl std::error::Error for AgyProbeError {}

/// Authentication status reported by `agy login --status`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AgyAuthState {
    SignedIn,
    SignedOut,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct AgyLoginStatus {
    pub state: AgyAuthState,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct AgyQuotaBucket {
    pub id: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub window: Option<String>,
    pub remaining_fraction: Option<f64>,
    pub reset_time: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct AgyQuotaGroup {
    pub name: Option<String>,
    pub description: Option<String>,
    pub buckets: Vec<AgyQuotaBucket>,
}

/// Token usage summary from `agy usage --json`.
///
/// Note on `agy` accounting semantics (Issue #523):
/// - `input_tokens` already excludes cache reads (fresh input tokens).
/// - `output_tokens` already includes `thinking_tokens`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct AgyTokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub thinking_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct AgyUsageReport {
    pub status: Option<String>,
    pub description: Option<String>,
    pub groups: Vec<AgyQuotaGroup>,
    pub usage: Option<AgyTokenUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct AgyProbeReport {
    pub installed: bool,
    pub executable_path: Option<PathBuf>,
    pub version: Option<String>,
    pub auth_state: AgyAuthState,
    pub auth_error: Option<AgyProbeError>,
    pub usage: Option<AgyUsageReport>,
    pub usage_error: Option<AgyProbeError>,
}

impl AgyProbeReport {
    fn not_installed() -> Self {
        Self {
            installed: false,
            executable_path: None,
            version: None,
            auth_state: AgyAuthState::Unknown,
            auth_error: Some(AgyProbeError::NotInstalled),
            usage: None,
            usage_error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RawCommandOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    #[allow(dead_code)]
    pub stderr_len: usize,
}

/// Parses `agy login --status` strictly from exit code without leaking stdout/stderr content.
///
/// Per `agy login --help`: exit code `0` means signed in, `1` means signed out.
pub(crate) fn parse_login_status(exit_code: Option<i32>) -> Result<AgyLoginStatus, AgyProbeError> {
    match exit_code {
        Some(0) => Ok(AgyLoginStatus {
            state: AgyAuthState::SignedIn,
            exit_code,
        }),
        Some(1) => Ok(AgyLoginStatus {
            state: AgyAuthState::SignedOut,
            exit_code,
        }),
        other => Err(AgyProbeError::NonZeroExit {
            exit_code: other,
            detail: "agy login --status returned an unexpected exit code".to_string(),
        }),
    }
}

/// Extracts a concise single-line version string from `agy --version`.
pub(crate) fn parse_version_output(raw: &str) -> Option<String> {
    let first = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    if first.len() > MAX_VERSION_LEN {
        return None;
    }
    if !first
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | ' '))
    {
        return None;
    }
    Some(first.to_string())
}

/// Defensively parses `agy usage --json` output into typed quota/usage structs.
///
/// Supports the `agy` 1.6.x envelope (`command.data.groups[].buckets[]`) as well as
/// flatter `data.groups[]` and top-level `groups[]` shapes while failing honestly on
/// empty, malformed, or unrecognized JSON payloads.
pub(crate) fn parse_usage_json(raw: &str) -> Result<AgyUsageReport, AgyProbeError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AgyProbeError::MalformedJson {
            detail: "usage output is empty".to_string(),
        });
    }

    let root: Value = serde_json::from_str(trimmed).map_err(|_| AgyProbeError::MalformedJson {
        detail: "usage output is not valid JSON".to_string(),
    })?;
    let Some(root_obj) = root.as_object() else {
        return Err(AgyProbeError::MalformedJson {
            detail: "usage output root must be a JSON object".to_string(),
        });
    };

    let status = optional_clean_string(root_obj.get("status"));
    let usage = root_obj.get("usage").and_then(parse_token_usage);

    let data_obj = root_obj
        .get("command")
        .and_then(Value::as_object)
        .and_then(|cmd| cmd.get("data"))
        .and_then(Value::as_object)
        .or_else(|| root_obj.get("data").and_then(Value::as_object))
        .or_else(|| root_obj.contains_key("groups").then_some(root_obj));

    let (description, groups, has_groups_field) = match data_obj {
        Some(obj) => {
            let desc = optional_clean_string(obj.get("description"));
            match obj.get("groups") {
                Some(Value::Array(items)) => {
                    let parsed = items.iter().filter_map(parse_quota_group).collect();
                    (desc, parsed, true)
                }
                Some(_) => {
                    return Err(AgyProbeError::MalformedJson {
                        detail: "usage groups field must be an array".to_string(),
                    });
                }
                None => (desc, Vec::new(), false),
            }
        }
        None => (None, Vec::new(), false),
    };

    if !has_groups_field && usage.is_none() && status.is_none() {
        return Err(AgyProbeError::MalformedJson {
            detail: "usage JSON does not contain recognized status, usage, or groups fields"
                .to_string(),
        });
    }

    Ok(AgyUsageReport {
        status,
        description,
        groups,
        usage,
    })
}

fn parse_quota_group(value: &Value) -> Option<AgyQuotaGroup> {
    let obj = value.as_object()?;
    let buckets = obj
        .get("buckets")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(parse_quota_bucket).collect())
        .unwrap_or_default();
    Some(AgyQuotaGroup {
        name: optional_clean_string(obj.get("name")),
        description: optional_clean_string(obj.get("description")),
        buckets,
    })
}

fn parse_quota_bucket(value: &Value) -> Option<AgyQuotaBucket> {
    let obj = value.as_object()?;
    let remaining_fraction = obj
        .get("remaining_fraction")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value));
    Some(AgyQuotaBucket {
        id: optional_clean_string(obj.get("id")),
        name: optional_clean_string(obj.get("name")),
        description: optional_clean_string(obj.get("description")),
        window: optional_clean_string(obj.get("window")),
        remaining_fraction,
        reset_time: optional_clean_string(obj.get("reset_time")),
    })
}

fn parse_token_usage(value: &Value) -> Option<AgyTokenUsage> {
    let obj = value.as_object()?;
    let parsed = AgyTokenUsage {
        input_tokens: obj.get("input_tokens").and_then(Value::as_u64),
        output_tokens: obj.get("output_tokens").and_then(Value::as_u64),
        thinking_tokens: obj.get("thinking_tokens").and_then(Value::as_u64),
        cache_read_tokens: obj.get("cache_read_tokens").and_then(Value::as_u64),
        total_tokens: obj.get("total_tokens").and_then(Value::as_u64),
    };
    if parsed.input_tokens.is_none()
        && parsed.output_tokens.is_none()
        && parsed.thinking_tokens.is_none()
        && parsed.cache_read_tokens.is_none()
        && parsed.total_tokens.is_none()
    {
        return None;
    }
    Some(parsed)
}

fn optional_clean_string(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Locates the `agy` CLI executable without invoking a shell.
pub(crate) fn locate_agy_executable() -> Option<PathBuf> {
    let mut candidate_dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var).take(MAX_PATH_DIRS) {
            if dir.is_absolute() {
                candidate_dirs.push(dir);
            }
        }
    }

    let home = crate::config::get_home_dir();
    #[cfg(target_os = "windows")]
    {
        candidate_dirs.push(
            crate::windows_runtime::user_local_app_data_dir()
                .join("agy")
                .join("bin"),
        );
        candidate_dirs.push(home.join(".gemini").join("antigravity-cli").join("bin"));
    }
    #[cfg(target_os = "macos")]
    {
        candidate_dirs.push(home.join(".gemini").join("antigravity-cli").join("bin"));
        candidate_dirs.push(home.join(".local").join("bin"));
        candidate_dirs.push(PathBuf::from("/opt/homebrew/bin"));
        candidate_dirs.push(PathBuf::from("/usr/local/bin"));
    }

    locate_agy_in_dirs(&candidate_dirs)
}

pub(crate) fn locate_agy_in_dirs(dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        if !dir.is_absolute() {
            continue;
        }
        #[cfg(target_os = "windows")]
        if !crate::windows_runtime::is_local_command_path(dir) {
            continue;
        }
        let candidate = agy_executable_path(dir);
        if is_safe_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn agy_executable_path(dir: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        dir.join("agy.exe")
    }
    #[cfg(target_os = "macos")]
    {
        dir.join("agy")
    }
}

fn is_safe_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
        matches!(
            path.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_lowercase())
                .as_deref(),
            Some("exe")
        )
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
}

/// Executes one allowlisted `agy` probe command directly with a bounded deadline and output cap.
pub(crate) fn run_agy_command(
    executable: &Path,
    command: AgyProbeCommand,
    timeout: Duration,
    max_output_bytes: usize,
) -> Result<RawCommandOutput, AgyProbeError> {
    if !executable.is_absolute() || !is_safe_executable(executable) {
        return Err(AgyProbeError::InvalidExecutable);
    }
    let validated = validate_allowed_args(command.args())?;
    let mut cmd = Command::new(executable);
    cmd.args(validated.args())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    #[cfg(target_os = "macos")]
    {
        use std::os::unix::process::CommandExt;
        // Start a detached session so timeout cleanup can kill any child process group
        // without touching the host app or hanging on a controlling terminal.
        // SAFETY: `setsid` is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let child = cmd.spawn().map_err(|err| AgyProbeError::SpawnFailed {
        detail: format!("{} ({})", validated.label(), err.kind()),
    })?;

    wait_child_bounded(child, timeout, max_output_bytes)
}

#[derive(Default)]
struct PipeCapture {
    bytes: Vec<u8>,
    total_seen: usize,
    overflowed: bool,
}

fn drain_pipe(mut pipe: impl Read, limit: usize) -> PipeCapture {
    let mut capture = PipeCapture::default();
    let mut buf = [0_u8; 4096];
    loop {
        let read = match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        capture.total_seen = capture.total_seen.saturating_add(read);
        let remaining = limit.saturating_sub(capture.bytes.len());
        let kept = remaining.min(read);
        capture.bytes.extend_from_slice(&buf[..kept]);
        if kept < read {
            capture.overflowed = true;
        }
    }
    capture
}

fn wait_child_bounded(
    mut child: Child,
    timeout: Duration,
    max_output_bytes: usize,
) -> Result<RawCommandOutput, AgyProbeError> {
    let deadline = Instant::now() + timeout;
    let stdout_handle = child
        .stdout
        .take()
        .map(|pipe| std::thread::spawn(move || drain_pipe(pipe, max_output_bytes)));
    let stderr_handle = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || drain_pipe(pipe, max_output_bytes)));

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    terminate_child_tree(&mut child);
                    let _ = child.wait();
                    drop(stdout_handle);
                    drop(stderr_handle);
                    return Err(AgyProbeError::Timeout {
                        timeout_secs: timeout.as_secs(),
                    });
                };
                if remaining.is_zero() {
                    terminate_child_tree(&mut child);
                    let _ = child.wait();
                    drop(stdout_handle);
                    drop(stderr_handle);
                    return Err(AgyProbeError::Timeout {
                        timeout_secs: timeout.as_secs(),
                    });
                }
                std::thread::sleep(remaining.min(POLL_INTERVAL));
            }
            Err(err) => {
                terminate_child_tree(&mut child);
                let _ = child.wait();
                return Err(AgyProbeError::WaitFailed {
                    detail: err.kind().to_string(),
                });
            }
        }
    };

    while stdout_handle
        .as_ref()
        .is_some_and(|handle| !handle.is_finished())
        || stderr_handle
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
    {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            terminate_child_tree(&mut child);
            drop(stdout_handle);
            drop(stderr_handle);
            return Err(AgyProbeError::Timeout {
                timeout_secs: timeout.as_secs(),
            });
        };
        std::thread::sleep(remaining.min(POLL_INTERVAL));
    }

    let stdout = stdout_handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();

    if stdout.overflowed || stderr.overflowed {
        return Err(AgyProbeError::OutputLimitExceeded {
            limit_bytes: max_output_bytes,
        });
    }

    let stdout_text =
        String::from_utf8(stdout.bytes).map_err(|_| AgyProbeError::MalformedJson {
            detail: "stdout is not valid UTF-8".to_string(),
        })?;

    Ok(RawCommandOutput {
        exit_code: status.code(),
        stdout: stdout_text,
        stderr_len: stderr.total_seen,
    })
}

#[cfg(target_os = "windows")]
fn terminate_child_tree(child: &mut Child) {
    use std::os::windows::process::CommandExt;

    let killed =
        crate::windows_runtime::system_executable_path("taskkill.exe").is_some_and(|taskkill| {
            Command::new(taskkill)
                .args(["/PID", &child.id().to_string(), "/T", "/F"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        });
    if !killed {
        let _ = child.kill();
    }
}

#[cfg(target_os = "macos")]
fn terminate_child_tree(child: &mut Child) {
    let pgid = -(child.id() as libc::pid_t);
    // SAFETY: child processes were spawned in a dedicated session via `setsid`.
    if unsafe { libc::kill(pgid, libc::SIGKILL) } != 0 {
        let _ = child.kill();
    }
}

/// Runs the full read-only CLI probe (`--version`, `login --status`, and `usage --json` when signed in).
pub(crate) fn probe_agy_cli() -> AgyProbeReport {
    let Some(executable) = locate_agy_executable() else {
        return AgyProbeReport::not_installed();
    };
    probe_agy_cli_with(Some(executable), DEFAULT_PROBE_TIMEOUT)
}

/// Runs the read-only CLI probe against an explicit executable path (useful for tests).
pub(crate) fn probe_agy_cli_with(executable: Option<PathBuf>, timeout: Duration) -> AgyProbeReport {
    let Some(executable) = executable else {
        return AgyProbeReport::not_installed();
    };
    if !executable.is_absolute() || !is_safe_executable(&executable) {
        return AgyProbeReport {
            installed: false,
            executable_path: Some(executable),
            version: None,
            auth_state: AgyAuthState::Unknown,
            auth_error: Some(AgyProbeError::InvalidExecutable),
            usage: None,
            usage_error: None,
        };
    }

    let version = run_agy_command(
        &executable,
        AgyProbeCommand::Version,
        timeout,
        MAX_PROBE_OUTPUT_BYTES,
    )
    .ok()
    .filter(|out| out.exit_code == Some(0))
    .and_then(|out| parse_version_output(&out.stdout));

    let (auth_state, auth_error) = match run_agy_command(
        &executable,
        AgyProbeCommand::LoginStatus,
        timeout,
        MAX_PROBE_OUTPUT_BYTES,
    ) {
        Ok(output) => match parse_login_status(output.exit_code) {
            Ok(login) => (login.state, None),
            Err(err) => (AgyAuthState::Unknown, Some(err)),
        },
        Err(err) => (AgyAuthState::Unknown, Some(err)),
    };

    // Single active account rule (Issue #523): only query quota when signed in.
    let (usage, usage_error) = if auth_state == AgyAuthState::SignedIn {
        match run_agy_command(
            &executable,
            AgyProbeCommand::UsageJson,
            timeout,
            MAX_PROBE_OUTPUT_BYTES,
        ) {
            Ok(output) if output.exit_code == Some(0) => match parse_usage_json(&output.stdout) {
                Ok(report) => (Some(report), None),
                Err(err) => (None, Some(err)),
            },
            Ok(output) => (
                None,
                Some(AgyProbeError::NonZeroExit {
                    exit_code: output.exit_code,
                    detail: "agy usage --json failed".to_string(),
                }),
            ),
            Err(err) => (None, Some(err)),
        }
    } else {
        (None, None)
    };

    AgyProbeReport {
        installed: true,
        executable_path: Some(executable),
        version,
        auth_state,
        auth_error,
        usage,
        usage_error,
    }
}
