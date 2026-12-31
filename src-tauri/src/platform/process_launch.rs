//! Fixed business actions for launching ordinary external applications.
//!
//! The renderer never receives a generic executable, argument, working
//! directory, or privilege selector. Callers can only ask this module to open
//! an HTTP(S) URL, a host-owned directory, a backend-generated terminal
//! script, a verified Windows application AUMID, a shape-validated Windows
//! `.exe`, or a shape-validated macOS `.app` bundle as the interactive user.

use std::path::{Path, PathBuf};

#[cfg(target_os = "windows")]
use std::os::windows::fs::MetadataExt;

use tauri::AppHandle;
use url::Url;

#[cfg(target_os = "windows")]
use fyagent_user_helper::{
    layout::USER_HELPER_EXECUTABLE_FILE_NAME, CanonicalJobId, PipeNonce, UserHelperAction,
};

#[cfg(target_os = "macos")]
use tauri_plugin_opener::OpenerExt;

/// Stable, target-free launch failures safe to return across the IPC boundary.
///
/// In particular, these codes intentionally omit URLs and paths because a URL
/// may contain credentials or other user data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessLaunchError {
    InvalidHttpUrl,
    InvalidDirectory,
    InvalidTerminalScript,
    InvalidWindowsAppAumid,
    InvalidWindowsExe,
    InvalidMacosApplication,
    #[cfg(target_os = "windows")]
    InvalidUserHelper,
    InteractiveUserUnavailable,
    /// Explorer is reachable but exposes no desktop shell view to launch from.
    #[cfg(target_os = "windows")]
    ShellDesktopUnavailable,
    #[cfg(target_os = "macos")]
    PlatformLaunchFailed,
    #[cfg(target_os = "windows")]
    WorkerFailed,
}

/// Result of the Explorer STA helper launch boundary. `MayHaveLaunched` means
/// `ShellExecute` was attempted or the caller lost observability while the
/// non-cancellable STA call still owned the request. Only `NotInvoked` proves
/// failure happened before that side-effect boundary.
#[cfg(target_os = "windows")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UserHelperLaunchOutcome {
    Confirmed,
    MayHaveLaunched,
    NotInvoked(ProcessLaunchError),
}

impl ProcessLaunchError {
    fn public_code(self) -> &'static str {
        match self {
            Self::InvalidHttpUrl => "external_launch_invalid_http_url",
            Self::InvalidDirectory => "external_launch_invalid_directory",
            Self::InvalidTerminalScript => "external_launch_invalid_terminal_script",
            Self::InvalidWindowsAppAumid => "external_launch_invalid_windows_app_aumid",
            Self::InvalidWindowsExe => "external_launch_invalid_windows_exe",
            Self::InvalidMacosApplication => "external_launch_invalid_macos_application",
            #[cfg(target_os = "windows")]
            Self::InvalidUserHelper => "fyagent_user_helper_invalid",
            Self::InteractiveUserUnavailable => "interactive_user_launcher_unavailable",
            // IPC keeps one public launcher code; the helper boundary records
            // the missing desktop view as its own platform error code.
            #[cfg(target_os = "windows")]
            Self::ShellDesktopUnavailable => "interactive_user_launcher_unavailable",
            #[cfg(target_os = "macos")]
            Self::PlatformLaunchFailed => "external_launch_failed",
            #[cfg(target_os = "windows")]
            Self::WorkerFailed => "interactive_user_launcher_worker_failed",
        }
    }
}

/// The only privileged boundary available to this module. Implementations
/// receive already validated, fixed business actions; they cannot receive an
/// executable, arbitrary arguments, or a caller-selected privilege level.
pub(crate) trait InteractiveUserLauncher: Send + Sync {
    fn open_http_url(&self, url: &str) -> Result<(), ProcessLaunchError>;

    fn open_directory(&self, directory: &Path) -> Result<(), ProcessLaunchError>;

    /// Opens a host-generated `.bat` file without allowing a caller to choose
    /// an executable, an argument vector, or a command interpreter.
    fn open_terminal_script(&self, script: &Path) -> Result<(), ProcessLaunchError>;

    /// Opens a shape-validated AUMID that was already bound to a verified
    /// installed application by the Codex Desktop domain layer.
    fn open_trusted_windows_app_aumid(&self, aumid: &str) -> Result<(), ProcessLaunchError>;

    /// Opens a shape-validated `.exe` that the caller already bound to a
    /// closed desktop-agent identity. This boundary never accepts arguments.
    fn open_trusted_windows_exe(&self, executable: &Path) -> Result<(), ProcessLaunchError>;

    /// Opens a shape-validated macOS `.app` that the caller already bound to a
    /// trusted installed identity. This boundary never accepts a bundle ID,
    /// arguments, or environment.
    fn open_trusted_macos_application(
        &self,
        _application: &Path,
    ) -> Result<(), ProcessLaunchError> {
        Err(ProcessLaunchError::InteractiveUserUnavailable)
    }

    /// Starts only FyAgent's installed sibling helper with the fixed package
    /// action and shape-validated capability arguments.
    #[cfg(target_os = "windows")]
    fn launch_fyagent_user_helper(
        &self,
        action: UserHelperAction,
        job_id: &CanonicalJobId,
        pipe_nonce: &PipeNonce,
    ) -> Result<(), ProcessLaunchError>;

    /// Typed production boundary that preserves an in-flight STA timeout.
    /// Test launchers implementing only the ordinary method are synchronous
    /// and therefore default to a confirmed outcome.
    #[cfg(target_os = "windows")]
    fn begin_fyagent_user_helper_launch(
        &self,
        action: UserHelperAction,
        job_id: &CanonicalJobId,
        pipe_nonce: &PipeNonce,
    ) -> UserHelperLaunchOutcome {
        match self.launch_fyagent_user_helper(action, job_id, pipe_nonce) {
            Ok(()) => UserHelperLaunchOutcome::Confirmed,
            Err(error) => UserHelperLaunchOutcome::NotInvoked(error),
        }
    }
}

/// Injectable business service used by the platform adapter and fake tests.
/// Validation stays here so every caller has the same HTTP(S) and directory
/// boundary before any platform launch operation is reached.
pub(crate) struct ProcessLaunchService<L> {
    launcher: L,
}

impl<L> ProcessLaunchService<L>
where
    L: InteractiveUserLauncher,
{
    pub(crate) fn new(launcher: L) -> Self {
        Self { launcher }
    }

    #[cfg(test)]
    fn open_http_url_as_user(&self, raw_url: &str) -> Result<(), ProcessLaunchError> {
        let request = InteractiveUserLaunch::http_url(raw_url)?;
        self.dispatch(request)
    }

    #[cfg(test)]
    fn open_directory_as_user(&self, directory: &Path) -> Result<(), ProcessLaunchError> {
        let request = InteractiveUserLaunch::directory(directory)?;
        self.dispatch(request)
    }

    #[cfg(test)]
    fn open_terminal_script_as_user(&self, script: &Path) -> Result<(), ProcessLaunchError> {
        let request = InteractiveUserLaunch::terminal_script(script)?;
        self.dispatch(request)
    }

    #[cfg(test)]
    fn open_trusted_windows_app_aumid_as_user(
        &self,
        aumid: &str,
    ) -> Result<(), ProcessLaunchError> {
        let request = InteractiveUserLaunch::trusted_windows_app_aumid(aumid)?;
        self.dispatch(request)
    }

    #[cfg(test)]
    fn open_trusted_windows_exe_as_user(
        &self,
        executable: &Path,
    ) -> Result<(), ProcessLaunchError> {
        let request = InteractiveUserLaunch::trusted_windows_exe(executable)?;
        self.dispatch(request)
    }

    #[cfg(test)]
    fn open_trusted_macos_application_as_user(
        &self,
        application: &Path,
    ) -> Result<(), ProcessLaunchError> {
        let request = InteractiveUserLaunch::trusted_macos_application(application)?;
        self.dispatch(request)
    }

    fn dispatch(&self, request: InteractiveUserLaunch) -> Result<(), ProcessLaunchError> {
        match request {
            InteractiveUserLaunch::HttpUrl(url) => self.launcher.open_http_url(&url),
            InteractiveUserLaunch::Directory(directory) => self.launcher.open_directory(&directory),
            InteractiveUserLaunch::TerminalScript(script) => {
                self.launcher.open_terminal_script(&script)
            }
            InteractiveUserLaunch::TrustedWindowsAppAumid(aumid) => {
                self.launcher.open_trusted_windows_app_aumid(&aumid)
            }
            InteractiveUserLaunch::TrustedWindowsExe(executable) => {
                self.launcher.open_trusted_windows_exe(&executable)
            }
            InteractiveUserLaunch::TrustedMacosApplication(application) => {
                self.launcher.open_trusted_macos_application(&application)
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn begin_fyagent_user_helper_launch(
        &self,
        action: UserHelperAction,
        job_id: &CanonicalJobId,
        pipe_nonce: &PipeNonce,
    ) -> UserHelperLaunchOutcome {
        self.launcher
            .begin_fyagent_user_helper_launch(action, job_id, pipe_nonce)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum InteractiveUserLaunch {
    HttpUrl(String),
    Directory(PathBuf),
    TerminalScript(PathBuf),
    TrustedWindowsAppAumid(String),
    TrustedWindowsExe(PathBuf),
    TrustedMacosApplication(PathBuf),
}

impl InteractiveUserLaunch {
    fn http_url(raw_url: &str) -> Result<Self, ProcessLaunchError> {
        Ok(Self::HttpUrl(normalize_http_url(raw_url)?))
    }

    fn directory(directory: &Path) -> Result<Self, ProcessLaunchError> {
        if directory.as_os_str().is_empty()
            || !directory.is_absolute()
            || directory.to_string_lossy().contains('\0')
        {
            return Err(ProcessLaunchError::InvalidDirectory);
        }

        Ok(Self::Directory(directory.to_path_buf()))
    }

    fn terminal_script(script: &Path) -> Result<Self, ProcessLaunchError> {
        let extension_is_batch = script
            .extension()
            .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("bat"));
        if script.as_os_str().is_empty()
            || !script.is_absolute()
            || script.to_string_lossy().contains('\0')
            || !extension_is_batch
        {
            return Err(ProcessLaunchError::InvalidTerminalScript);
        }

        Ok(Self::TerminalScript(script.to_path_buf()))
    }

    fn trusted_windows_app_aumid(aumid: &str) -> Result<Self, ProcessLaunchError> {
        if !is_valid_windows_app_aumid(aumid) {
            return Err(ProcessLaunchError::InvalidWindowsAppAumid);
        }

        Ok(Self::TrustedWindowsAppAumid(aumid.to_owned()))
    }

    fn trusted_windows_exe(executable: &Path) -> Result<Self, ProcessLaunchError> {
        if !is_valid_windows_exe_path(executable) {
            return Err(ProcessLaunchError::InvalidWindowsExe);
        }

        Ok(Self::TrustedWindowsExe(executable.to_path_buf()))
    }

    fn trusted_macos_application(application: &Path) -> Result<Self, ProcessLaunchError> {
        if !is_valid_macos_application_path(application) {
            return Err(ProcessLaunchError::InvalidMacosApplication);
        }

        Ok(Self::TrustedMacosApplication(application.to_path_buf()))
    }
}

/// Resolves the only helper image accepted by both the Explorer launcher and
/// the parent pipe's post-connect process check. The helper must be a regular,
/// non-reparse sibling of the running FyAgent executable.
#[cfg(target_os = "windows")]
pub(crate) fn fixed_user_helper_path() -> Result<PathBuf, ProcessLaunchError> {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

    let executable = std::env::current_exe().map_err(|_| ProcessLaunchError::InvalidUserHelper)?;
    let install_root = executable
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or(ProcessLaunchError::InvalidUserHelper)?;
    let helper = install_root.join(USER_HELPER_EXECUTABLE_FILE_NAME);
    let metadata =
        std::fs::symlink_metadata(&helper).map_err(|_| ProcessLaunchError::InvalidUserHelper)?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(ProcessLaunchError::InvalidUserHelper);
    }
    Ok(helper)
}

/// Launches the fixed sibling helper through Explorer as the frozen Shell
/// user. No executable, action, package path, working directory, or privilege
/// selector is supplied by an IPC caller.
#[cfg(target_os = "windows")]
pub(crate) fn launch_fyagent_user_helper_as_user(
    action: UserHelperAction,
    job_id: &CanonicalJobId,
    pipe_nonce: &PipeNonce,
) -> UserHelperLaunchOutcome {
    ProcessLaunchService::new(
        crate::platform::windows::interactive_user::ExplorerInteractiveUserLauncher,
    )
    .begin_fyagent_user_helper_launch(action, job_id, pipe_nonce)
}

/// Opens an HTTP(S) URL through the interactive user's shell.
///
/// On Windows this takes the Explorer COM route and deliberately fails when
/// Explorer cannot supply the interactive shell. On macOS, validated HTTP(S)
/// URLs use `open` with a single argv so OAuth query strings stay intact;
/// directories still use the Tauri opener.
pub(crate) async fn open_http_url_as_user(app: AppHandle, raw_url: String) -> Result<(), String> {
    let request = InteractiveUserLaunch::http_url(&raw_url)
        .map_err(|error| error.public_code().to_owned())?;
    dispatch_with_platform_launcher(app, request)
        .await
        .map_err(|error| error.public_code().to_owned())
}

/// Same HTTP open as [`open_http_url_as_user`], for callers that already run
/// off the UI thread and have no `AppHandle`. macOS and Windows share the
/// HTTP(S) validator, then the interactive-user launcher: Explorer COM on
/// Windows, `open` on macOS. There is no `cmd /c start` fallback, because
/// unquoted `&` in OAuth query strings is a cmd statement separator.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn open_http_url_as_user_sync(raw_url: &str) -> Result<(), ProcessLaunchError> {
    let request = InteractiveUserLaunch::http_url(raw_url)?;
    dispatch_sync_with_platform_launcher(request)
}

/// Opens a backend-derived directory through the interactive user's shell.
/// This is intentionally an internal function rather than a new renderer IPC
/// command accepting a filesystem path.
pub(crate) async fn open_directory_as_user(
    app: AppHandle,
    directory: PathBuf,
) -> Result<(), String> {
    let request = InteractiveUserLaunch::directory(&directory)
        .map_err(|error| error.public_code().to_owned())?;
    dispatch_with_platform_launcher(app, request)
        .await
        .map_err(|error| error.public_code().to_owned())
}

/// Same directory launch as [`open_directory_as_user`], but safe to call from a
/// synchronous installer opener. Nested `block_on` on Tauri's async command
/// runtime never returns.
pub(crate) fn open_directory_as_user_blocking(
    app: AppHandle,
    directory: PathBuf,
) -> Result<(), String> {
    let request = InteractiveUserLaunch::directory(&directory)
        .map_err(|error| error.public_code().to_owned())?;
    dispatch_blocking_with_platform_launcher(app, request)
        .map_err(|error| error.public_code().to_owned())
}

/// Opens a fixed, backend-generated terminal batch script through the
/// interactive user's shell. This is deliberately synchronous because the
/// existing terminal helpers already run on a blocking path. There is no
/// macOS or elevated-process fallback.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn launch_terminal_script_as_user(script: &Path) -> Result<(), String> {
    let request = InteractiveUserLaunch::terminal_script(script)
        .map_err(|error| error.public_code().to_owned())?;
    dispatch_sync_with_platform_launcher(request).map_err(|error| error.public_code().to_owned())
}

/// Opens a verified Windows application's AUMID through the interactive
/// user's Explorer shell. The caller is responsible for proving package
/// identity; this boundary only validates the AUMID shape before turning it
/// into an AppsFolder item. It is intentionally crate-private rather than an
/// IPC command accepting a renderer-selected app identity.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn launch_trusted_windows_app_aumid_as_user(aumid: &str) -> Result<(), String> {
    let request = InteractiveUserLaunch::trusted_windows_app_aumid(aumid)
        .map_err(|error| error.public_code().to_owned())?;
    dispatch_sync_with_platform_launcher(request).map_err(|error| error.public_code().to_owned())
}

/// Opens a caller-verified Windows `.exe` through the interactive user's
/// Explorer shell. Identity proof stays in the desktop observer; this
/// boundary only accepts an absolute `.exe` path with no arguments.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn launch_trusted_windows_exe_as_user(executable: &Path) -> Result<(), String> {
    let request = InteractiveUserLaunch::trusted_windows_exe(executable)
        .map_err(|error| error.public_code().to_owned())?;
    dispatch_sync_with_platform_launcher(request).map_err(|error| error.public_code().to_owned())
}

/// Opens a caller-verified macOS `.app` through NSWorkspace's application-open
/// completion API. Identity proof stays in the desktop observer; this
/// boundary only accepts an absolute `.app` path with no arguments.
#[allow(dead_code)]
pub(crate) fn launch_trusted_macos_application_as_user(application: &Path) -> Result<(), String> {
    let request = InteractiveUserLaunch::trusted_macos_application(application)
        .map_err(|error| error.public_code().to_owned())?;
    dispatch_sync_with_platform_launcher(request).map_err(|error| error.public_code().to_owned())
}

#[cfg(target_os = "windows")]
async fn dispatch_with_platform_launcher(
    _app: AppHandle,
    request: InteractiveUserLaunch,
) -> Result<(), ProcessLaunchError> {
    tokio::task::spawn_blocking(move || {
        ProcessLaunchService::new(
            crate::platform::windows::interactive_user::ExplorerInteractiveUserLauncher,
        )
        .dispatch(request)
    })
    .await
    .map_err(|_| ProcessLaunchError::WorkerFailed)?
}

#[cfg(target_os = "windows")]
fn dispatch_sync_with_platform_launcher(
    request: InteractiveUserLaunch,
) -> Result<(), ProcessLaunchError> {
    ProcessLaunchService::new(
        crate::platform::windows::interactive_user::ExplorerInteractiveUserLauncher,
    )
    .dispatch(request)
}

#[cfg(target_os = "windows")]
fn dispatch_blocking_with_platform_launcher(
    _app: AppHandle,
    request: InteractiveUserLaunch,
) -> Result<(), ProcessLaunchError> {
    dispatch_sync_with_platform_launcher(request)
}

#[cfg(target_os = "macos")]
fn dispatch_sync_with_platform_launcher(
    request: InteractiveUserLaunch,
) -> Result<(), ProcessLaunchError> {
    ProcessLaunchService::new(MacosWorkspaceApplicationLauncher).dispatch(request)
}

#[cfg(target_os = "macos")]
async fn dispatch_with_platform_launcher(
    app: AppHandle,
    request: InteractiveUserLaunch,
) -> Result<(), ProcessLaunchError> {
    dispatch_blocking_with_platform_launcher(app, request)
}

#[cfg(target_os = "macos")]
fn dispatch_blocking_with_platform_launcher(
    app: AppHandle,
    request: InteractiveUserLaunch,
) -> Result<(), ProcessLaunchError> {
    ProcessLaunchService::new(TauriOpenerInteractiveUserLauncher { app }).dispatch(request)
}

#[cfg(target_os = "macos")]
fn open_http_url_with_macos_open(url: &str) -> Result<(), ProcessLaunchError> {
    std::process::Command::new("open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|_| ProcessLaunchError::PlatformLaunchFailed)
}

#[cfg(target_os = "macos")]
struct TauriOpenerInteractiveUserLauncher {
    app: AppHandle,
}

#[cfg(target_os = "macos")]
impl InteractiveUserLauncher for TauriOpenerInteractiveUserLauncher {
    fn open_http_url(&self, url: &str) -> Result<(), ProcessLaunchError> {
        open_http_url_with_macos_open(url)
    }

    fn open_directory(&self, directory: &Path) -> Result<(), ProcessLaunchError> {
        self.app
            .opener()
            .open_path(directory.to_string_lossy().to_string(), None::<String>)
            .map_err(|_| ProcessLaunchError::PlatformLaunchFailed)
    }

    fn open_terminal_script(&self, _script: &Path) -> Result<(), ProcessLaunchError> {
        Err(ProcessLaunchError::InteractiveUserUnavailable)
    }

    fn open_trusted_windows_app_aumid(&self, _aumid: &str) -> Result<(), ProcessLaunchError> {
        Err(ProcessLaunchError::InteractiveUserUnavailable)
    }

    fn open_trusted_windows_exe(&self, _executable: &Path) -> Result<(), ProcessLaunchError> {
        Err(ProcessLaunchError::InteractiveUserUnavailable)
    }

    fn open_trusted_macos_application(&self, application: &Path) -> Result<(), ProcessLaunchError> {
        open_trusted_macos_application_with_workspace(application)
    }
}

#[cfg(target_os = "macos")]
struct MacosWorkspaceApplicationLauncher;

#[cfg(target_os = "macos")]
impl InteractiveUserLauncher for MacosWorkspaceApplicationLauncher {
    fn open_http_url(&self, url: &str) -> Result<(), ProcessLaunchError> {
        open_http_url_with_macos_open(url)
    }

    fn open_directory(&self, _directory: &Path) -> Result<(), ProcessLaunchError> {
        Err(ProcessLaunchError::InteractiveUserUnavailable)
    }

    fn open_terminal_script(&self, _script: &Path) -> Result<(), ProcessLaunchError> {
        Err(ProcessLaunchError::InteractiveUserUnavailable)
    }

    fn open_trusted_windows_app_aumid(&self, _aumid: &str) -> Result<(), ProcessLaunchError> {
        Err(ProcessLaunchError::InteractiveUserUnavailable)
    }

    fn open_trusted_windows_exe(&self, _executable: &Path) -> Result<(), ProcessLaunchError> {
        Err(ProcessLaunchError::InteractiveUserUnavailable)
    }

    fn open_trusted_macos_application(&self, application: &Path) -> Result<(), ProcessLaunchError> {
        open_trusted_macos_application_with_workspace(application)
    }
}

#[cfg(target_os = "macos")]
const MACOS_APPLICATION_OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(target_os = "macos")]
fn open_trusted_macos_application_with_workspace(
    application: &Path,
) -> Result<(), ProcessLaunchError> {
    use std::sync::mpsc;

    use block2::RcBlock;
    use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
    use objc2_foundation::{NSError, NSString, NSURL};

    let path = application
        .to_str()
        .ok_or(ProcessLaunchError::InvalidMacosApplication)?;
    let ns_path = NSString::from_str(path);
    // SAFETY: fileURLWithPath:isDirectory: copies the path; `.app` bundles are directories.
    let url = unsafe { NSURL::fileURLWithPath_isDirectory(&ns_path, true) };
    // SAFETY: configuration() returns a new independent object.
    let configuration = unsafe { NSWorkspaceOpenConfiguration::configuration() };
    // SAFETY: sharedWorkspace is a process-wide singleton.
    let workspace = unsafe { NSWorkspace::sharedWorkspace() };

    let (tx, rx) = mpsc::channel();
    let block = RcBlock::new(move |app: *mut NSRunningApplication, err: *mut NSError| {
        let outcome = if !err.is_null() {
            // SAFETY: NSWorkspace retains the NSError for this callback only.
            let error = unsafe { &*err };
            log_macos_application_open_error(error);
            Err(ProcessLaunchError::PlatformLaunchFailed)
        } else if app.is_null() {
            log::warn!("macOS application-open failed with category=unknown code=0");
            Err(ProcessLaunchError::PlatformLaunchFailed)
        } else {
            Ok(())
        };
        let _ = tx.send(outcome);
    });

    // SAFETY: `url` and `configuration` outlive the call. `block` is heap-copied
    // and stays alive until we finish waiting for the completion handler.
    unsafe {
        workspace.openApplicationAtURL_configuration_completionHandler(
            &url,
            &configuration,
            Some(&block),
        );
    }

    match rx.recv_timeout(MACOS_APPLICATION_OPEN_TIMEOUT) {
        Ok(outcome) => outcome,
        Err(_) => {
            log::warn!("macOS application-open failed with category=timeout code=0");
            Err(ProcessLaunchError::PlatformLaunchFailed)
        }
    }
}

#[cfg(target_os = "macos")]
fn log_macos_application_open_error(error: &objc2_foundation::NSError) {
    let category = macos_nserror_category(&error.domain().to_string(), error.code() as i64);
    log::warn!(
        "macOS application-open failed with category={category} code={}",
        error.code()
    );
}

fn normalize_http_url(raw_url: &str) -> Result<String, ProcessLaunchError> {
    let raw_url = raw_url.trim();
    if raw_url.is_empty() || raw_url.chars().any(char::is_control) {
        return Err(ProcessLaunchError::InvalidHttpUrl);
    }

    let candidate = match raw_url.split_once(':') {
        Some((scheme, remainder)) if is_uri_scheme(scheme) => {
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
                raw_url.to_owned()
            } else if is_bare_host_port(scheme, remainder) {
                format!("https://{raw_url}")
            } else {
                return Err(ProcessLaunchError::InvalidHttpUrl);
            }
        }
        _ => format!("https://{raw_url}"),
    };

    let parsed = Url::parse(&candidate).map_err(|_| ProcessLaunchError::InvalidHttpUrl)?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(ProcessLaunchError::InvalidHttpUrl);
    }

    Ok(parsed.into())
}

fn is_uri_scheme(value: &str) -> bool {
    let mut characters = value.chars();
    matches!(characters.next(), Some(first) if first.is_ascii_alphabetic())
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
        })
}

/// Preserve the existing convenient `localhost:3000` / `host:443` shorthand
/// without allowing it to turn non-web URI schemes into launch targets.
fn is_bare_host_port(host: &str, remainder: &str) -> bool {
    if matches!(
        host.to_ascii_lowercase().as_str(),
        "about" | "data" | "file" | "ftp" | "javascript" | "mailto" | "ms-settings" | "tel"
    ) {
        return false;
    }

    let port = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    !host.is_empty() && port.parse::<u16>().is_ok()
}

/// This validates syntax only. The Codex Desktop platform adapter separately
/// binds an AUMID to an exact verified Stable package before this fixed launch
/// action is available.
fn is_valid_windows_app_aumid(value: &str) -> bool {
    let Some((family_name, application_id)) = value.split_once('!') else {
        return false;
    };
    !family_name.is_empty()
        && !family_name.contains('!')
        && family_name.len() <= 512
        && !family_name.bytes().any(|byte| byte.is_ascii_control())
        && !application_id.is_empty()
        && application_id.len() <= 256
        && application_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
}

fn is_valid_windows_exe_path(value: &Path) -> bool {
    let extension_is_exe = value
        .extension()
        .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("exe"));
    !value.as_os_str().is_empty()
        && value.is_absolute()
        && !value.to_string_lossy().contains('\0')
        && extension_is_exe
        && value
            .components()
            .all(|component| !matches!(component, std::path::Component::ParentDir))
}

fn is_valid_macos_application_path(value: &Path) -> bool {
    let extension_is_app = value
        .extension()
        .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("app"));
    !value.as_os_str().is_empty()
        && value.is_absolute()
        && !value.to_string_lossy().contains('\0')
        && extension_is_app
        && value
            .components()
            .all(|component| !matches!(component, std::path::Component::ParentDir))
}

#[allow(dead_code)]
fn macos_nserror_category(domain: &str, code: i64) -> &'static str {
    match domain {
        "NSCocoaErrorDomain" => "cocoa",
        "NSPOSIXErrorDomain" => "posix",
        "NSOSStatusErrorDomain" => "os_status",
        _ if (67_328..=67_455).contains(&code) => "workspace",
        _ => "other",
    }
}

#[cfg(test)]
mod tests;
