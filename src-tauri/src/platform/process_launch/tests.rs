#![cfg(test)]
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[cfg(target_os = "windows")]
use fyagent_user_helper::{CanonicalJobId, PipeNonce, UserHelperAction};

use super::{
    macos_nserror_category, InteractiveUserLauncher, ProcessLaunchError, ProcessLaunchService,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum RecordedLaunch {
    HttpUrl(String),
    Directory(String),
    TerminalScript(String),
    WindowsAppAumid(String),
    WindowsExe(String),
    MacosApplication(String),
    #[cfg(target_os = "windows")]
    FyAgentUserHelper {
        action: UserHelperAction,
        job_id: String,
        pipe_nonce: String,
    },
}

#[derive(Default, Clone)]
struct FakeInteractiveUserLauncher {
    calls: Arc<Mutex<Vec<RecordedLaunch>>>,
    failure: Option<ProcessLaunchError>,
}

impl FakeInteractiveUserLauncher {
    fn failing_with(error: ProcessLaunchError) -> Self {
        Self {
            calls: Arc::default(),
            failure: Some(error),
        }
    }

    fn recorded_calls(&self) -> Vec<RecordedLaunch> {
        self.calls.lock().expect("fake lock").clone()
    }
}

impl InteractiveUserLauncher for FakeInteractiveUserLauncher {
    fn open_http_url(&self, url: &str) -> Result<(), ProcessLaunchError> {
        self.calls
            .lock()
            .expect("fake lock")
            .push(RecordedLaunch::HttpUrl(url.to_owned()));
        self.failure.map_or(Ok(()), Err)
    }

    fn open_directory(&self, directory: &Path) -> Result<(), ProcessLaunchError> {
        self.calls
            .lock()
            .expect("fake lock")
            .push(RecordedLaunch::Directory(directory.display().to_string()));
        self.failure.map_or(Ok(()), Err)
    }

    fn open_terminal_script(&self, script: &Path) -> Result<(), ProcessLaunchError> {
        self.calls
            .lock()
            .expect("fake lock")
            .push(RecordedLaunch::TerminalScript(script.display().to_string()));
        self.failure.map_or(Ok(()), Err)
    }

    fn open_trusted_windows_app_aumid(&self, aumid: &str) -> Result<(), ProcessLaunchError> {
        self.calls
            .lock()
            .expect("fake lock")
            .push(RecordedLaunch::WindowsAppAumid(aumid.to_owned()));
        self.failure.map_or(Ok(()), Err)
    }

    fn open_trusted_windows_exe(&self, executable: &Path) -> Result<(), ProcessLaunchError> {
        self.calls
            .lock()
            .expect("fake lock")
            .push(RecordedLaunch::WindowsExe(executable.display().to_string()));
        self.failure.map_or(Ok(()), Err)
    }

    fn open_trusted_macos_application(&self, application: &Path) -> Result<(), ProcessLaunchError> {
        self.calls
            .lock()
            .expect("fake lock")
            .push(RecordedLaunch::MacosApplication(
                application.display().to_string(),
            ));
        self.failure.map_or(Ok(()), Err)
    }

    #[cfg(target_os = "windows")]
    fn launch_fyagent_user_helper(
        &self,
        action: UserHelperAction,
        job_id: &CanonicalJobId,
        pipe_nonce: &PipeNonce,
    ) -> Result<(), ProcessLaunchError> {
        self.calls
            .lock()
            .expect("fake lock")
            .push(RecordedLaunch::FyAgentUserHelper {
                action,
                job_id: job_id.as_str().to_owned(),
                pipe_nonce: pipe_nonce.as_str().to_owned(),
            });
        self.failure.map_or(Ok(()), Err)
    }
}

#[test]
fn https_oauth_query_ampersands_reach_the_launcher() {
    let launcher = FakeInteractiveUserLauncher::default();
    let service = ProcessLaunchService::new(launcher.clone());
    let url = "https://auth.openai.com/oauth/authorize?response_type=code&client_id=app_x&redirect_uri=http://localhost:1455/auth/callback&state=s";

    service
        .open_http_url_as_user(url)
        .expect("valid HTTPS authorize URL");

    let recorded = launcher.recorded_calls();
    let RecordedLaunch::HttpUrl(opened) = &recorded[0] else {
        panic!("expected HTTP URL");
    };
    let parsed = url::Url::parse(opened).expect("opened URL");
    let query: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
    assert_eq!(parsed.path(), "/oauth/authorize");
    assert_eq!(query.get("response_type").map(String::as_str), Some("code"));
    assert_eq!(query.get("client_id").map(String::as_str), Some("app_x"));
    assert_eq!(
        query.get("redirect_uri").map(String::as_str),
        Some("http://localhost:1455/auth/callback")
    );
    assert_eq!(query.get("state").map(String::as_str), Some("s"));
}

#[test]
fn managed_auth_browser_open_uses_shared_http_launch() {
    let provider = include_str!("../../services/managed_auth/providers/openai.rs");
    let launch = include_str!("../process_launch.rs");
    assert!(provider.contains("open_http_url_as_user_sync"));
    assert!(launch.contains("open_http_url_with_macos_open"));
    assert!(!provider.contains(r#"Command::new("cmd")"#));
    assert!(!provider.contains(r#"Command::new("open")"#));
    assert!(!provider.contains(r#"args(["/C", "start""#));
}

#[test]
fn http_shorthand_is_normalized_before_the_fake_launcher_receives_it() {
    let launcher = FakeInteractiveUserLauncher::default();
    let service = ProcessLaunchService::new(launcher.clone());

    service
        .open_http_url_as_user("example.test/releases")
        .expect("valid HTTP shortcut");

    assert_eq!(
        launcher.recorded_calls(),
        vec![RecordedLaunch::HttpUrl(
            "https://example.test/releases".to_owned()
        )]
    );
}

#[test]
fn non_http_schemes_are_rejected_before_the_fake_launcher_runs() {
    let launcher = FakeInteractiveUserLauncher::default();
    let service = ProcessLaunchService::new(launcher.clone());

    for target in [
        "file:///tmp/config.toml",
        "ftp://example.test/file",
        "javascript:alert(1)",
        "mailto:operator@example.test",
        "data:text/plain,untrusted",
    ] {
        assert_eq!(
            service.open_http_url_as_user(target),
            Err(ProcessLaunchError::InvalidHttpUrl),
            "target {target:?} must not reach a launcher"
        );
    }

    assert!(launcher.recorded_calls().is_empty());
}

#[test]
fn valid_host_port_shorthand_remains_a_https_target() {
    let launcher = FakeInteractiveUserLauncher::default();
    let service = ProcessLaunchService::new(launcher.clone());

    service
        .open_http_url_as_user("localhost:3000/dashboard")
        .expect("host and port shortcut");

    assert_eq!(
        launcher.recorded_calls(),
        vec![RecordedLaunch::HttpUrl(
            "https://localhost:3000/dashboard".to_owned()
        )]
    );
}

#[test]
fn relative_or_nul_directories_are_rejected_before_the_fake_launcher_runs() {
    let launcher = FakeInteractiveUserLauncher::default();
    let service = ProcessLaunchService::new(launcher.clone());

    assert_eq!(
        service.open_directory_as_user(Path::new("relative-directory")),
        Err(ProcessLaunchError::InvalidDirectory)
    );
    assert_eq!(
        service.open_directory_as_user(Path::new("/tmp/contains\0nul")),
        Err(ProcessLaunchError::InvalidDirectory)
    );
    assert!(launcher.recorded_calls().is_empty());
}

#[test]
fn interactive_user_failure_has_no_second_launcher_or_fallback() {
    let launcher =
        FakeInteractiveUserLauncher::failing_with(ProcessLaunchError::InteractiveUserUnavailable);
    let service = ProcessLaunchService::new(launcher.clone());

    assert_eq!(
        service.open_http_url_as_user("https://example.test"),
        Err(ProcessLaunchError::InteractiveUserUnavailable)
    );
    assert_eq!(
        launcher.recorded_calls(),
        vec![RecordedLaunch::HttpUrl("https://example.test/".to_owned())]
    );
}

#[test]
fn terminal_script_is_limited_to_an_absolute_backend_batch_file() {
    let launcher = FakeInteractiveUserLauncher::default();
    let service = ProcessLaunchService::new(launcher.clone());
    let temporary = tempfile::tempdir().expect("test directory");
    let batch = temporary.path().join("fyagent_action.bat");

    service
        .open_terminal_script_as_user(&batch)
        .expect("absolute batch path");
    assert_eq!(
        launcher.recorded_calls(),
        vec![RecordedLaunch::TerminalScript(batch.display().to_string())]
    );

    for invalid in [
        Path::new("relative.bat"),
        Path::new("/tmp/not-a-batch.cmd"),
        Path::new("/tmp/contains\0nul.bat"),
    ] {
        assert_eq!(
            service.open_terminal_script_as_user(invalid),
            Err(ProcessLaunchError::InvalidTerminalScript),
            "invalid terminal target {invalid:?} must not reach a launcher"
        );
    }
    assert_eq!(launcher.recorded_calls().len(), 1);
}

#[test]
fn verified_windows_app_launch_rejects_non_aumid_input_before_the_fake_runs() {
    let launcher = FakeInteractiveUserLauncher::default();
    let service = ProcessLaunchService::new(launcher.clone());
    let aumid = "OpenAI.Codex_fixture!CodexApp";

    service
        .open_trusted_windows_app_aumid_as_user(aumid)
        .expect("shape-valid AUMID");
    assert_eq!(
        launcher.recorded_calls(),
        vec![RecordedLaunch::WindowsAppAumid(aumid.to_owned())]
    );

    for invalid in [
        "not-an-aumid",
        "OpenAI.Codex!App!extra",
        "OpenAI.Codex!App/../../unexpected",
        "OpenAI.Codex!\u{0000}App",
    ] {
        assert_eq!(
            service.open_trusted_windows_app_aumid_as_user(invalid),
            Err(ProcessLaunchError::InvalidWindowsAppAumid),
            "invalid AUMID {invalid:?} must not reach a launcher"
        );
    }
    assert_eq!(launcher.recorded_calls().len(), 1);
}

#[test]
fn verified_windows_exe_launch_rejects_non_exe_input_before_the_fake_runs() {
    let launcher = FakeInteractiveUserLauncher::default();
    let service = ProcessLaunchService::new(launcher.clone());
    let temporary = tempfile::tempdir().expect("test directory");
    let executable = temporary.path().join("WorkBuddy.exe");

    service
        .open_trusted_windows_exe_as_user(&executable)
        .expect("shape-valid exe");
    assert_eq!(
        launcher.recorded_calls(),
        vec![RecordedLaunch::WindowsExe(executable.display().to_string())]
    );

    let batch = temporary.path().join("WorkBuddy.bat");
    let parent = temporary
        .path()
        .join("nested")
        .join("..")
        .join("WorkBuddy.exe");
    for invalid in [
        Path::new("WorkBuddy.exe"),
        batch.as_path(),
        parent.as_path(),
    ] {
        assert_eq!(
            service.open_trusted_windows_exe_as_user(invalid),
            Err(ProcessLaunchError::InvalidWindowsExe),
            "invalid exe target {invalid:?} must not reach a launcher"
        );
    }
    assert_eq!(launcher.recorded_calls().len(), 1);
}

#[test]
fn verified_macos_application_launch_rejects_non_app_input_before_the_fake_runs() {
    let launcher = FakeInteractiveUserLauncher::default();
    let service = ProcessLaunchService::new(launcher.clone());
    let temporary = tempfile::tempdir().expect("test directory");
    let application = temporary.path().join("ChatGPT.app");

    service
        .open_trusted_macos_application_as_user(&application)
        .expect("shape-valid macOS application");
    assert_eq!(
        launcher.recorded_calls(),
        vec![RecordedLaunch::MacosApplication(
            application.display().to_string()
        )]
    );

    let executable = temporary.path().join("ChatGPT.exe");
    let parent = temporary
        .path()
        .join("nested")
        .join("..")
        .join("ChatGPT.app");
    for invalid in [
        Path::new("ChatGPT.app"),
        executable.as_path(),
        parent.as_path(),
        Path::new("/tmp/contains\0nul.app"),
    ] {
        assert_eq!(
            service.open_trusted_macos_application_as_user(invalid),
            Err(ProcessLaunchError::InvalidMacosApplication),
            "invalid macOS application {invalid:?} must not reach a launcher"
        );
    }
    assert_eq!(launcher.recorded_calls().len(), 1);
}

#[test]
fn macos_application_open_failure_maps_to_a_stable_code_without_a_path() {
    let launcher =
        FakeInteractiveUserLauncher::failing_with(ProcessLaunchError::InteractiveUserUnavailable);
    let service = ProcessLaunchService::new(launcher.clone());
    let temporary = tempfile::tempdir().expect("test directory");
    let application = temporary.path().join("ChatGPT.app");

    assert_eq!(
        service.open_trusted_macos_application_as_user(&application),
        Err(ProcessLaunchError::InteractiveUserUnavailable)
    );
    assert_eq!(
        ProcessLaunchError::InteractiveUserUnavailable.public_code(),
        "interactive_user_launcher_unavailable"
    );
    assert_eq!(
        ProcessLaunchError::InvalidMacosApplication.public_code(),
        "external_launch_invalid_macos_application"
    );
    #[cfg(target_os = "macos")]
    assert_eq!(
        ProcessLaunchError::PlatformLaunchFailed.public_code(),
        "external_launch_failed"
    );
    assert_eq!(
        launcher.recorded_calls(),
        vec![RecordedLaunch::MacosApplication(
            application.display().to_string()
        )]
    );
}

#[test]
fn macos_nserror_categories_are_closed_and_do_not_use_paths() {
    assert_eq!(macos_nserror_category("NSCocoaErrorDomain", 4), "cocoa");
    assert_eq!(macos_nserror_category("NSPOSIXErrorDomain", 2), "posix");
    assert_eq!(
        macos_nserror_category("NSOSStatusErrorDomain", -43),
        "os_status"
    );
    assert_eq!(
        macos_nserror_category("NSWorkspaceErrorDomain", 67_328),
        "workspace"
    );
    assert_eq!(
        macos_nserror_category("NSWorkspaceErrorDomain", 12),
        "other"
    );
}

#[test]
fn macos_application_open_adapter_uses_nsworkspace_completion_not_the_open_tool() {
    let source = include_str!("../process_launch.rs").replace("\r\n", "\n");
    let production = source
        .split_once("\n#[cfg(test)]\nmod tests;")
        .expect("top-level test module boundary")
        .0;
    let (before_http, http_and_after) = production
        .split_once("fn open_http_url_with_macos_open(")
        .expect("HTTP-only browser launch helper");
    let (http, after_http) = http_and_after
        .split_once("#[cfg(target_os = \"macos\")]\nstruct TauriOpenerInteractiveUserLauncher")
        .expect("browser helper ends before the platform adapter");
    assert!(http.contains("Command::new(\"open\")"));
    assert!(http.contains(".arg(url)"));
    for other_source in [before_http, after_http] {
        assert!(
            !other_source.contains("Command::new(\"open\")"),
            "only the HTTP browser helper may spawn open; application launch uses NSWorkspace"
        );
    }
    assert!(after_http.contains("openApplicationAtURL_configuration_completionHandler"));
    assert!(
        !source.contains(&format!("{}{}", "request", "Authorization")),
        "application-open must not use privileged file-operations authorization"
    );
    let bundle_source = include_str!("../../codex_desktop/platform/macos/bundle.rs");
    assert!(bundle_source.contains("launch_trusted_macos_application_as_user"));
    assert!(
        !bundle_source.contains("Command::new(\"open\")"),
        "Codex desktop launch must not spawn /usr/bin/open"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn user_helper_fake_accepts_only_typed_job_and_pipe_capabilities() {
    let launcher = FakeInteractiveUserLauncher::default();
    let job_id =
        CanonicalJobId::parse("123e4567-e89b-12d3-a456-426614174000").expect("canonical job ID");
    let pipe_nonce =
        PipeNonce::parse("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
            .expect("canonical pipe nonce");

    launcher
        .launch_fyagent_user_helper(UserHelperAction::CodexMsixInstall, &job_id, &pipe_nonce)
        .expect("typed helper launch");

    assert_eq!(
        launcher.recorded_calls(),
        vec![RecordedLaunch::FyAgentUserHelper {
            action: UserHelperAction::CodexMsixInstall,
            job_id: job_id.as_str().to_owned(),
            pipe_nonce: pipe_nonce.as_str().to_owned(),
        }]
    );
}

#[test]
fn windows_adapter_source_is_explorer_only_and_has_no_shell_fallback() {
    let source = include_str!("../windows/interactive_user.rs");

    assert!(source.contains("IShellWindows"));
    assert!(source.contains("FindWindowSW"));
    assert!(source.contains("SWC_DESKTOP"));
    assert!(!source.contains("SWC_EXPLORER"));
    assert!(source.contains("IUnknown_QueryService"));
    assert!(source.contains("QueryActiveShellView"));
    assert!(source.contains("SVGIO_BACKGROUND"));
    assert!(source.contains("let background_dispatch: IDispatch"));
    assert!(source.contains("background_dispatch"));
    assert!(source.contains("folder_view.Application()"));
    assert_eq!(source.matches("COINIT_DISABLE_OLE1DDE").count(), 3);
    assert_eq!(source.matches("SW_SHOWNORMAL").count(), 2);
    assert!(source.contains("ShellExecute(&target, &arguments, &empty, &empty, &show)",));
    assert!(source.contains("ShellExecute"));
    assert!(!source.contains("Command::new"));
    assert!(!source.contains("ShellExecuteW"));
    assert!(!source.contains("\"cmd\""));
    assert!(!source.contains("PowerShell"));
    assert!(!source.contains("/C"));
}

#[test]
fn windows_terminal_and_codex_launchers_stay_on_the_explorer_boundary() {
    let terminal_source = concat!(
        include_str!("../../services/tooling.rs"),
        include_str!("../../services/tooling/terminal.rs")
    );
    let codex_source = include_str!("../../codex_desktop/platform/windows/deployment.rs");

    assert_eq!(
        terminal_source
            .matches("launch_terminal_script_as_user")
            .count(),
        2,
        "the two Windows terminal call sites must use the fixed terminal action"
    );
    assert!(!terminal_source.contains("run_windows_start_command"));
    assert!(!terminal_source.contains("\"cmd\", \"/K\""));
    assert!(terminal_source.contains("if elevated_windows_cli_boundary_active()"));
    assert!(terminal_source.contains("ELEVATED_WINDOWS_CLI_BOUNDARY_MESSAGE"));
    assert!(terminal_source.contains("fn run_elevated_cli_lifecycle_whitelist"));
    assert!(!terminal_source.contains("pub fn run_elevated_cli_lifecycle_whitelist"));
    assert!(terminal_source.contains("fn write_persisted_temp_file"));
    assert!(terminal_source.contains("tempfile::Builder::new()"));
    assert!(!terminal_source.contains("temp_dir().join(format!(\"fyagent_"));
    assert!(codex_source.contains("launch_trusted_windows_app_aumid_as_user"));
    assert!(!codex_source.contains("ActivateApplication"));
    assert!(!codex_source.contains("ApplicationActivationManager"));
    let desktop_source = include_str!("../../agent_install/desktop.rs");
    assert!(desktop_source.contains("launch_trusted_windows_exe_as_user"));
    assert!(!desktop_source.contains("CreateProcess"));
}
