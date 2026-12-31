#![cfg(test)]
use super::*;
use windows::Win32::Foundation::ERROR_MORE_DATA;

const BRIDGE_IDENTITY: PinnedPackageIdentity = PinnedPackageIdentity::new(7, 11, 13);

fn production_source() -> &'static str {
    static SOURCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SOURCE
        .get_or_init(|| {
            include_str!("../helper.rs")
                .replace("\r\n", "\n")
                .split_once("#[cfg(test)]\nmod tests;")
                .expect("helper production source must precede the test module")
                .0
                .to_string()
        })
        .as_str()
}

fn pinned_runner_source() -> &'static str {
    production_source()
        .split_once("fn run_pinned_user_helper(")
        .expect("the pinned helper runner must exist")
        .1
        .split_once("\nfn generate_nonce(")
        .expect("the pinned helper runner must end before nonce generation")
        .0
}

fn started(identity: PinnedPackageIdentity) -> HelperMessage {
    HelperMessage::Started { package: identity }
}

fn connected_test_pipe() -> (OneShotPipeServer, File) {
    let name = format!(r"\\.\pipe\fyagent-test-{}", uuid::Uuid::new_v4());
    let wide_name = wide_null(&name);
    // Default ACLs allow the test process to connect without elevation.
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide_name.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            BRIDGE_CONTROL_BYTES as u32,
            MAX_FRAME_BYTES as u32,
            PIPE_DEFAULT_TIMEOUT_MS,
            None,
        )
    };
    assert!(!handle.is_invalid());
    let server = OneShotPipeServer {
        handle: unsafe { OwnedHandle::from_raw_handle(handle.0) },
    };
    let client = File::options().read(true).write(true).open(name).unwrap();
    server.connect(Duration::from_secs(2)).unwrap();
    (server, client)
}

#[test]
fn real_pipe_close_before_hello_rejects_the_handshake() {
    let (server, client) = connected_test_pipe();
    drop(client);
    let error = server
        .read_frame(Duration::from_secs(2))
        .unwrap()
        .required(PipePhase::Handshake)
        .unwrap_err();
    assert_eq!(
        platform_code(&error).as_deref(),
        Some("helper_handshake_interrupted")
    );
}

#[test]
fn real_pipe_close_after_hello_rejects_control() {
    use std::io::Write;
    let (server, mut client) = connected_test_pipe();
    let timeout = Duration::from_secs(2);
    let hello = HelperMessage::Hello {
        action: UserHelperAction::CodexMsixInstall,
    };
    client
        .write_all(&fyagent_user_helper::encode_frame(&hello).unwrap())
        .unwrap();
    let frame = server
        .read_frame(timeout)
        .unwrap()
        .required(PipePhase::Handshake)
        .unwrap();
    assert_eq!(decode_protocol_frame(&frame).unwrap(), hello);
    drop(client);
    let error = server
        .write_control_bytes(&encode_plan_control(None), timeout)
        .unwrap_err();
    assert_eq!(
        platform_code(&error).as_deref(),
        Some("helper_handshake_interrupted")
    );
}

#[test]
fn real_pipe_close_with_or_without_terminal_reports_distinct_outcomes() {
    use std::io::Write;
    for send_terminal in [false, true] {
        let (server, mut client) = connected_test_pipe();
        let mut sequence = HelperProtocolSequence::default();
        sequence
            .accept(HelperMessage::Hello {
                action: UserHelperAction::CodexMsixInstall,
            })
            .unwrap();
        sequence.mark_control_sent().unwrap();
        sequence.accept(started(BRIDGE_IDENTITY)).unwrap();
        sequence.mark_admitted().unwrap();
        if send_terminal {
            client
                .write_all(&fyagent_user_helper::encode_frame(&HelperMessage::Success).unwrap())
                .unwrap();
        }
        drop(client);
        let result = consume_protocol(
            &server,
            &mut sequence,
            Arc::new(|_: JobProgress| {}),
            Instant::now() + Duration::from_secs(2),
            Duration::from_secs(2),
        );
        if send_terminal {
            assert!(matches!(result, Ok(HelperProtocolTerminal::Success)));
        } else {
            assert_eq!(
                platform_code(&result.unwrap_err()).as_deref(),
                Some("helper_pipe_interrupted")
            );
        }
    }
}

#[test]
fn empty_message_after_terminal_is_a_protocol_failure() {
    let (server, client) = connected_test_pipe();
    let mut sequence = HelperProtocolSequence::default();
    sequence
        .accept(HelperMessage::Hello {
            action: UserHelperAction::CodexMsixInstall,
        })
        .unwrap();
    sequence.mark_control_sent().unwrap();
    sequence.accept(started(BRIDGE_IDENTITY)).unwrap();
    sequence.mark_admitted().unwrap();
    sequence.accept(HelperMessage::Success).unwrap();
    let mut written = 0;
    unsafe {
        WriteFile(
            HANDLE(client.as_raw_handle()),
            Some(&[]),
            Some(&mut written),
            None,
        )
    }
    .unwrap();
    drop(client);
    let timeout = Duration::from_secs(2);
    let err = wait_for_clean_terminal_close(
        &server,
        &mut sequence,
        Instant::now() + timeout,
        timeout,
        PipePhase::Operation,
    )
    .unwrap_err();
    assert_eq!(
        err.to_dto().details.redacted_message.as_deref(),
        Some("the user-helper message was invalid")
    );
    assert_eq!(platform_code(&err), None);
}

#[test]
fn peer_binding_errors_require_disconnect_evidence() {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    let (server, client) = connected_test_pipe();
    let invalid_pid =
        windows::core::Error::from_hresult(hresult_from_win32(ERROR_INVALID_PARAMETER.0));
    let denied = windows::core::Error::from_hresult(hresult_from_win32(ERROR_ACCESS_DENIED.0));
    assert_eq!(
        platform_code(&peer_binding_error(server.raw(), &invalid_pid)).as_deref(),
        Some("install_component_unconfirmed")
    );
    drop(client);
    assert_eq!(
        platform_code(&peer_binding_error(server.raw(), &invalid_pid)).as_deref(),
        Some("helper_handshake_interrupted")
    );
    assert_eq!(
        platform_code(&peer_binding_error(server.raw(), &denied)).as_deref(),
        Some("install_component_unconfirmed")
    );
}

#[test]
fn disconnect_statuses_exclude_incomplete_frames_and_pending_reads() {
    for status in [ERROR_BROKEN_PIPE, ERROR_NO_DATA] {
        assert!(is_clean_pipe_disconnect(
            &windows::core::Error::from_hresult(hresult_from_win32(status.0))
        ));
    }
    for status in [ERROR_HANDLE_EOF, ERROR_MORE_DATA, ERROR_IO_PENDING] {
        assert!(!is_clean_pipe_disconnect(
            &windows::core::Error::from_hresult(hresult_from_win32(status.0))
        ));
    }
    let eof = windows::core::Error::from_hresult(hresult_from_win32(ERROR_HANDLE_EOF.0));
    assert_eq!(
        platform_code(&pipe_io_error(&PipePhase::Handshake, &eof)).as_deref(),
        Some("helper_handshake_interrupted")
    );
    assert_eq!(
        platform_code(&pipe_io_error(&PipePhase::Operation, &eof)).as_deref(),
        Some("helper_pipe_interrupted")
    );
    let oversized = windows::core::Error::from_hresult(hresult_from_win32(ERROR_MORE_DATA.0));
    assert_eq!(
        platform_code(&pipe_io_error(&PipePhase::Operation, &oversized)),
        None
    );
}

#[test]
fn parent_sequence_requires_hello_control_started_admission_and_terminal() {
    let mut sequence = HelperProtocolSequence::default();
    let action = UserHelperAction::CodexMsixInstall;
    assert!(matches!(
        sequence
            .accept(HelperMessage::Hello { action })
            .unwrap(),
        HelperProtocolAction::Hello(received) if received == action
    ));
    sequence.mark_control_sent().unwrap();
    assert!(matches!(
        sequence.accept(started(BRIDGE_IDENTITY)).unwrap(),
        HelperProtocolAction::Started(BRIDGE_IDENTITY)
    ));
    sequence.mark_admitted().unwrap();
    assert!(matches!(
        sequence
            .accept(HelperMessage::Progress { completed: 0 })
            .unwrap(),
        HelperProtocolAction::Progress(0)
    ));
    assert!(sequence
        .accept(HelperMessage::Progress { completed: 0 })
        .is_err());
    assert!(matches!(
        sequence.accept(HelperMessage::Success).unwrap(),
        HelperProtocolAction::Success
    ));
    assert!(sequence.accept(HelperMessage::Success).is_err());
}

#[test]
fn bridge_identity_mismatch_is_never_admissible() {
    assert!(bridge_identity_matches(BRIDGE_IDENTITY, BRIDGE_IDENTITY));
    assert!(!bridge_identity_matches(
        PinnedPackageIdentity::new(7, 12, 13),
        BRIDGE_IDENTITY
    ));
    assert!(!bridge_identity_matches(
        PinnedPackageIdentity::new(7, 11, 14),
        BRIDGE_IDENTITY
    ));
}

#[test]
fn vendor_exe_success_retains_package_bridge_leaf() {
    assert!(retain_package_bridge_after_settlement(
        true,
        Some(PackageBridgeArtifactKind::Exe),
    ));
    assert!(!retain_package_bridge_after_settlement(
        false,
        Some(PackageBridgeArtifactKind::Exe),
    ));
    assert!(!retain_package_bridge_after_settlement(
        true,
        Some(PackageBridgeArtifactKind::Msix),
    ));
    assert!(!retain_package_bridge_after_settlement(true, None));
    let source = production_source();
    assert!(source.contains("retain_package_bridge_after_settlement("));
    assert!(source.contains("if retain_vendor_exe"));
}

#[test]
fn native_package_downgrade_result_remains_structured() {
    let error = map_helper_error(HelperErrorCode::PackageDowngrade);
    let dto = error.to_dto();
    assert_eq!(dto.code, InstallerErrorCode::MetadataChanged);
    assert_eq!(
        dto.suggested_action,
        crate::codex_desktop::error::SuggestedAction::Refresh
    );
}

#[test]
fn parent_runner_orders_authenticated_hello_before_control_and_admission() {
    let source = pinned_runner_source();
    let raw_read = source.find("read_frame(first_frame_timeout)").unwrap();
    let client_validation = source.find("validate_client(").unwrap();
    let hello_acceptance = source.find("sequence.accept(first_message)").unwrap();
    let control_write = source.find(".send_bridge_control(").unwrap();
    let started_read = source.find("let started_message =").unwrap();
    let identity_check = source.find("bridge_identity_matches(").unwrap();
    let admission_signal = source.find("lifetime.controls().admit()").unwrap();
    let protocol_consumer = source.find("match consume_protocol(").unwrap();
    assert!(raw_read < client_validation);
    assert!(client_validation < hello_acceptance);
    assert!(hello_acceptance < control_write);
    assert!(control_write < started_read);
    assert!(started_read < identity_check);
    assert!(identity_check < admission_signal);
    assert!(admission_signal < protocol_consumer);
    assert!(source.contains("Err(error) => cancel_and_quarantine(gate, lifetime, error)"));
    assert!(!source.contains("drain_after_cancel"));

    for forbidden in [
        ["Parent", "Package", "Source"].concat(),
        ["Win", "sock", "Lease"].concat(),
        ["send_", "source_control"].concat(),
    ] {
        assert!(!source.contains(&forbidden));
    }
}

fn platform_code(error: &InstallerError) -> Option<String> {
    error.to_dto().details.platform_error_code
}

#[test]
fn helper_launch_failures_carry_distinct_platform_codes() {
    assert_eq!(
        platform_code(&helper_not_invoked_error(
            ProcessLaunchError::ShellDesktopUnavailable
        ))
        .as_deref(),
        Some(SHELL_DESKTOP_UNAVAILABLE_PLATFORM_CODE)
    );
    assert_eq!(
        platform_code(&helper_not_invoked_error(
            ProcessLaunchError::InteractiveUserUnavailable
        ))
        .as_deref(),
        Some(HELPER_LAUNCH_NOT_INVOKED_PLATFORM_CODE)
    );
    assert_eq!(
        platform_code(&helper_launch_pending_error()).as_deref(),
        Some("helper_launch_pending")
    );
    let source = production_source();
    assert!(source.contains("log_helper_failure(&error);"));
    assert!(source.contains(".inspect_err(log_helper_failure)"));
}

#[test]
fn pipe_security_contract_is_local_first_instance_message_mode_and_minimal() {
    let source = production_source();
    assert!(source.contains("FILE_FLAG_FIRST_PIPE_INSTANCE"));
    assert!(source.contains("PIPE_TYPE_MESSAGE"));
    assert!(source.contains("PIPE_READMODE_MESSAGE"));
    assert!(source.contains("PIPE_REJECT_REMOTE_CLIENTS"));
    assert!(source.contains("PIPE_ACCESS_DUPLEX"));
    assert!(source.contains("BRIDGE_CONTROL_BYTES as u32"));
    assert!(source.contains("O:BAG:BAD:P(A;;0x0012008b;;;{shell_sid})(A;;RC;;;SY)(A;;RC;;;BA)"));
    assert!(source.contains("GetNamedPipeClientProcessId"));
    assert!(source.contains("ImpersonateNamedPipeClient"));
    assert!(source.contains("OpenThreadToken"));
    assert!(!source.contains("OpenProcessToken"));
    assert!(source.contains("QueryFullProcessImageNameW"));
}

#[test]
fn bounded_cleanup_confirms_crash_and_terminates_stalled_tool() {
    use std::process::{Command, Stdio};

    let mut exited = Command::new("cmd.exe")
        .args(["/C", "exit", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn exited child");
    let _ = exited.wait();
    let exited_handle = HANDLE(exited.as_raw_handle());
    assert!(reap_tool_process(exited_handle, Duration::ZERO));

    let mut stalled = Command::new("ping.exe")
        .args(["-n", "30", "127.0.0.1"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn stalled child");
    let stalled_handle = HANDLE(stalled.as_raw_handle());
    assert!(reap_tool_process(stalled_handle, Duration::from_millis(50)));
    assert!(stalled.try_wait().unwrap().is_some());
}

#[test]
fn cli_waits_are_finite_and_allow_serial_probes() {
    use fyagent_user_helper::grok::{GROK_LIFECYCLE_TIMEOUT_SECS, GROK_VERSION_TIMEOUT_SECS};
    assert_eq!(finite_wait_millis(Duration::MAX), u32::MAX - 1);
    assert_eq!(
        finite_wait_millis(Duration::from_millis(u32::MAX.into())),
        u32::MAX - 1
    );
    let budget = WindowsHelperDeadlines::GROK_TOOL;
    // Claude update includes discovery and revalidation prefix probes,
    // Node version/arch, npm major and destination, and version readback.
    let serial = Duration::from_secs(GROK_LIFECYCLE_TIMEOUT_SECS + 10 * GROK_VERSION_TIMEOUT_SECS);
    assert!(budget.operation > budget.connect * 3 + serial + budget.terminal_close);
}

#[test]
fn terminal_timeout_preserves_admission_phase() {
    let (server, _client) = connected_test_pipe();
    for (phase, expected) in [
        (PipePhase::Handshake, "helper_handshake_interrupted"),
        (PipePhase::Operation, "helper_pipe_interrupted"),
    ] {
        let error = wait_for_clean_terminal_close(
            &server,
            &mut HelperProtocolSequence::default(),
            Instant::now() + Duration::from_secs(1),
            Duration::from_millis(5),
            phase,
        )
        .unwrap_err();
        assert_eq!(platform_code(&error).as_deref(), Some(expected));
    }
}

#[test]
fn admitted_write_disconnect_returns_original_error_and_releases_gate() {
    let gate = HelperGateLease::acquire().unwrap();
    let (server, client) = connected_test_pipe();
    drop(client);
    let controls = ParentControlEvents {
        admission: ParentControlEvent(OwnedEvent::new().unwrap().0),
        cancel: ParentControlEvent(OwnedEvent::new().unwrap().0),
    };
    let image = std::env::current_exe().unwrap();
    let mut lifetime =
        HelperLifetime::without_package(PinnedHelperImage::open(&image).unwrap(), controls, server);
    let mut child = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "exit 1"])
        .spawn()
        .unwrap();
    let process =
        unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, child.id()) }.unwrap();
    lifetime.set_process(AdmittedHelperProcess {
        process_handle: OwnedWin32Handle::new(process).unwrap(),
        _image: PinnedHelperImage::open(&image).unwrap(),
    });
    lifetime.mark_admitted();
    let action = UserHelperAction::ClaudeTool {
        action: GrokToolAction::Install,
    };
    let mut sequence = HelperProtocolSequence::default();
    sequence.accept(HelperMessage::Hello { action }).unwrap();
    sequence.mark_control_sent().unwrap();
    sequence
        .accept(started(TOOL_OPERATION_STARTED_IDENTITY))
        .unwrap();
    sequence.mark_admitted().unwrap();
    let disconnect = consume_protocol(
        lifetime.server(),
        &mut sequence,
        Arc::new(|_: JobProgress| {}),
        Instant::now() + Duration::from_secs(2),
        Duration::from_secs(2),
    )
    .unwrap_err();
    let error = finish_failed_tool(action, gate, lifetime, disconnect).unwrap_err();
    assert_eq!(
        platform_code(&error).as_deref(),
        Some("helper_pipe_interrupted")
    );
    assert!(child.try_wait().unwrap().is_some());
    HelperGateLease::acquire().unwrap().finish();
}
