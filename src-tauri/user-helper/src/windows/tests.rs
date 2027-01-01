#![cfg(test)]
use super::*;
use fyagent_user_helper::BridgeOperationId;

#[test]
fn cancel_stops_the_running_command_and_its_pipe_holding_descendant() {
    use windows::Win32::{
        Foundation::WAIT_ABANDONED,
        System::Threading::{CreateMutexW, ReleaseMutex},
    };

    // Re-enter this one test in fresh processes. Only the grandchild
    // owns the mutex and signals readiness, after inheriting both pipes.
    const ROLE: &str = "FYAGENT_COMMAND_TEST_ROLE";
    const SESSION: &str = "FYAGENT_COMMAND_TEST_SESSION";
    let role = std::env::var(ROLE).ok();
    let session = std::env::var(SESSION).unwrap_or_else(|_| std::process::id().to_string());
    let ready_name = HSTRING::from(format!(r"Local\FyAgentReady-{session}"));
    let owner_name = HSTRING::from(format!(r"Local\FyAgentOwner-{session}"));
    let ready =
        OwnedKernelHandle::new(unsafe { CreateEventW(None, true, false, &ready_name) }.unwrap())
            .unwrap();
    let owner =
        OwnedKernelHandle::new(unsafe { CreateMutexW(None, false, &owner_name) }.unwrap()).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "windows::tests::cancel_stops_the_running_command_and_its_pipe_holding_descendant",
        "--nocapture",
    ]);
    match role.as_deref() {
        Some("root") => {
            let mut descendant = command.env(ROLE, "descendant").spawn().unwrap();
            let _ = descendant.wait().unwrap();
            return;
        }
        Some("descendant") => {
            assert_eq!(
                unsafe { WaitForSingleObject(owner.raw(), 0) },
                WAIT_OBJECT_0
            );
            println!("ready");
            unsafe { SetEvent(ready.raw()) }.unwrap();
            std::thread::sleep(Duration::from_secs(8));
            unsafe { ReleaseMutex(owner.raw()) }.unwrap();
            return;
        }
        _ => {}
    }

    let cancel = LocalSignal::new().unwrap();
    let signal = cancel.clone();
    let worker = std::thread::spawn(move || {
        optional_probe(run_spawned_command(
            &signal.0,
            command,
            grok_version_timeout(),
            &[(ROLE, "root"), (SESSION, &session)],
        ))
    });
    let started = unsafe { WaitForSingleObject(ready.raw(), 5000) };
    let sent = Instant::now();
    unsafe { SetEvent(cancel.raw()) }.unwrap();
    let result = worker.join().unwrap();
    assert_eq!(started, WAIT_OBJECT_0);
    assert_eq!(result, Err(HelperErrorCode::ParentCancelled));
    assert_eq!(
        unsafe { WaitForSingleObject(owner.raw(), 1000) },
        WAIT_ABANDONED
    );
    unsafe { ReleaseMutex(owner.raw()) }.unwrap();
    assert!(sent.elapsed() < Duration::from_secs(2));
}

#[test]
fn command_deadline_survives_optional_probe_and_output_is_bounded() {
    let cancel = LocalSignal::new().unwrap();
    let run = |line: &str, timeout| {
        let mut command = Command::new(system_command_processor().unwrap());
        command.args(["/D", "/S", "/C"]).raw_arg(line);
        run_spawned_command(&cancel.0, command, timeout, &[])
    };
    assert_eq!(
        optional_probe(run(
            "for /L %i in (1,1,100000000) do @rem",
            Duration::from_millis(50)
        )),
        Err(HelperErrorCode::ToolTimedOut)
    );
    assert_eq!(
        run(
            "for /L %i in (1,1,2048) do @echo 12345678901234567890123456789012",
            grok_version_timeout()
        ),
        Err(HelperErrorCode::ToolOutputLimit)
    );
    let (output, _) = run("echo probe-ok", grok_version_timeout()).unwrap();
    assert_eq!(output.trim(), "probe-ok");
}

fn operation_id() -> BridgeOperationId {
    BridgeOperationId::new([0xab; 32]).expect("nonzero operation ID")
}

#[test]
fn bridge_path_is_fixed_and_operation_scoped() {
    for kind in [
        PackageBridgeArtifactKind::Msix,
        PackageBridgeArtifactKind::Exe,
    ] {
        let path = bridge_path_for_program_data(Path::new(r"C:\ProgramData"), operation_id(), kind);

        assert_eq!(
            path,
            Path::new(r"C:\ProgramData")
                .join(PACKAGE_BRIDGE_ROOT_DIRECTORY)
                .join(PACKAGE_BRIDGE_VERSION_DIRECTORY)
                .join("abababababababababababababababababababababababababababababababab")
                .join(kind.final_file_name())
        );
    }
}

#[test]
fn file_uri_shape_accepts_only_local_file_authority() {
    assert!(has_local_file_uri_shape(&wide(
        "file:///C:/ProgramData/package.msix"
    )));
    for rejected in [
        "fyagent:///C:/ProgramData/package.msix",
        "file://host/C:/ProgramData/package.msix",
        "file:///C:/ProgramData/package.msix?query",
        "file:///C:/ProgramData/package.msix#fragment",
        "file:/C:/ProgramData/package.msix",
    ] {
        assert!(!has_local_file_uri_shape(&wide(rejected)), "{rejected}");
    }
}

#[test]
fn access_check_masks_separate_ancestor_replacement_from_bridge_writes() {
    assert_eq!(
        ANCESTOR_DANGEROUS_ACCESS & (FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY).0,
        0
    );
    assert_ne!(ANCESTOR_DANGEROUS_ACCESS & FILE_DELETE_CHILD.0, 0);
    assert_ne!(ANCESTOR_DANGEROUS_ACCESS & FILE_WRITE_EA.0, 0);
    assert_ne!(BRIDGE_DIRECTORY_DANGEROUS_ACCESS & FILE_ADD_FILE.0, 0);
    assert_ne!(
        BRIDGE_DIRECTORY_DANGEROUS_ACCESS & FILE_ADD_SUBDIRECTORY.0,
        0
    );
    assert_ne!(BRIDGE_FILE_DANGEROUS_ACCESS & FILE_WRITE_DATA.0, 0);
    assert_ne!(BRIDGE_FILE_DANGEROUS_ACCESS & FILE_APPEND_DATA.0, 0);
}

#[test]
fn privileged_helper_token_may_hold_os_owned_ancestors() {
    assert!(forbidden_access_rejected(
        ANCESTOR_DANGEROUS_ACCESS,
        ANCESTOR_DANGEROUS_ACCESS,
        false
    ));
    assert!(!forbidden_access_rejected(
        ANCESTOR_DANGEROUS_ACCESS,
        ANCESTOR_DANGEROUS_ACCESS,
        true
    ));
    assert!(!forbidden_access_rejected(
        0,
        ANCESTOR_DANGEROUS_ACCESS,
        false
    ));
}

#[test]
fn command_script_line_keeps_spaced_npm_shim_callable() {
    assert_eq!(
        command_script_line(
            Path::new(r"C:\Program Files\nodejs\npm.cmd"),
            &["prefix", "-g"],
        ),
        r#"call "C:\Program Files\nodejs\npm.cmd" prefix -g"#
    );
    assert!(!command_script_line(
        Path::new(r"C:\Program Files\nodejs\npm.cmd"),
        &["i", "-g", "@anthropic-ai/claude-code@2.1.261"],
    )
    .contains(r#"\""#));
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}
