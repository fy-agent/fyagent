use super::*;
use crate::agent_install::AgentActionJobStage;
use ::windows::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
};
use std::{
    io::{BufRead, BufReader, Read},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use ::windows::{
    core::{w, Owned, PCWSTR},
    Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HLOCAL, INVALID_HANDLE_VALUE},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        System::Memory::{
            CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_WRITE,
            MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
        },
    },
};
use std::sync::atomic::{AtomicU32, Ordering};

// Only this process holds a writable view. A child that sees EOF after an
// interrupted admission can still distinguish it from a committed lifecycle.
struct CommitFlag {
    name: String,
    _mapping: Owned<HANDLE>,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl CommitFlag {
    fn new() -> Result<Self, ApplyError> {
        let name = format!(r"Local\FyAgentUpdate-{}", uuid::Uuid::new_v4().simple());
        let wide_name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // The owner (also the child token) may reopen the section only for
        // reading. An explicit Owner Rights ACE also restricts implicit WRITE_DAC.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;;GR;;;OW)"),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(failure)?;
        let _security = unsafe { Owned::new(HLOCAL(descriptor.0)) };
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            ..Default::default()
        };
        let mapping = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                Some(&attributes),
                PAGE_READWRITE,
                0,
                4,
                PCWSTR(wide_name.as_ptr()),
            )
        }
        .map_err(failure)?;
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let mapping = unsafe { Owned::new(mapping) };
        if existed {
            return Err(failure("Updater commit flag already exists"));
        }
        // Page-backed sections start zeroed. Keep the named mapping handle
        // until the child has opened its own read-only view.
        let view = unsafe { MapViewOfFile(*mapping, FILE_MAP_WRITE, 0, 0, 4) };
        if view.Value.is_null() {
            return Err(failure(std::io::Error::last_os_error()));
        }
        Ok(Self {
            name,
            _mapping: mapping,
            view,
        })
    }

    fn commit(&self) {
        // The view is page-aligned, writable, four bytes long, and only this
        // parent writes it. No further channel or kernel operation can fail.
        unsafe { AtomicU32::from_ptr(self.view.Value.cast()) }.store(1, Ordering::Release);
    }
}

impl Drop for CommitFlag {
    fn drop(&mut self) {
        let _ = unsafe { UnmapViewOfFile(self.view) };
    }
}

#[cfg(test)]
#[test]
fn child_can_open_only_a_read_view_of_the_commit_flag() {
    use ::windows::Win32::System::Memory::{OpenFileMappingW, FILE_MAP_READ};
    let flag = CommitFlag::new().unwrap();
    let name: Vec<u16> = flag.name.encode_utf16().chain(Some(0)).collect();
    let name = PCWSTR(name.as_ptr());
    assert!(unsafe { OpenFileMappingW(FILE_MAP_WRITE.0, false, name) }.is_err());
    let read = unsafe { Owned::new(OpenFileMappingW(FILE_MAP_READ.0, false, name).unwrap()) };
    let view = unsafe { MapViewOfFile(*read, FILE_MAP_READ, 0, 0, 4) };
    assert!(!view.Value.is_null());
    let load = || unsafe { std::ptr::read_volatile(view.Value.cast::<u32>()) };
    assert_eq!(load(), 0);
    flag.commit();
    drop(flag);
    assert_eq!(load(), 1);
    unsafe { UnmapViewOfFile(view) }.unwrap();
}

fn failure(message: impl std::fmt::Display) -> ApplyError {
    ApplyError::Handoff(message.to_string())
}

fn active_agent(stage: AgentActionJobStage) -> bool {
    !matches!(
        stage,
        AgentActionJobStage::Succeeded
            | AgentActionJobStage::Failed
            | AgentActionJobStage::Cancelled
            | AgentActionJobStage::Incomplete
    )
}

pub(super) fn settle_jobs(
    state: &AppState,
    version: &str,
    confirmed: Option<&super::super::types::ApplyAppUpdateConfirmation>,
    expired_confirmation: bool,
) -> Result<Option<ApplyAppUpdateResult>, ApplyError> {
    use super::super::types::ApplyAppUpdateConfirmation;
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut waiting = false;
    loop {
        let codex = state
            .codex_desktop_service
            .get_job()
            .map_err(|e| failure(format!("{:?}", e.code())))?
            .filter(|job| !job.stage.is_terminal());
        let agent = state
            .agent_action_jobs
            .current()
            .filter(|job| active_agent(job.stage));
        let current = ApplyAppUpdateConfirmation {
            target_version: version.to_owned(),
            codex_job_id: codex.as_ref().map(|job| job.job_id.clone()),
            agent_job_id: agent.as_ref().map(|job| job.job_id.clone()),
        };
        let mut descriptions = Vec::new();
        if let Some(job) = &codex {
            descriptions.push(format!("Codex Desktop 安装任务 ({:?})", job.stage));
        }
        if let Some(job) = &agent {
            descriptions.push(format!("{:?} 任务 ({:?})", job.agent_id, job.stage));
        }
        let summary = descriptions.join("、");
        if expired_confirmation || needs_confirmation(&current, confirmed, waiting) {
            return Ok(Some(ApplyAppUpdateResult {
                message: Some(if summary.is_empty() {
                    format!("当前没有运行中的安装任务。确认后 FyAgent 将退出并安装 {version}。")
                } else {
                    format!("确认后，FyAgent 将等待以下任务结束，再退出并安装 {version}。可取消的任务将被取消。")
                }),
                active_job_summary: (!summary.is_empty()).then_some(summary),
                confirmation: Some(current),
                ..outcome(ApplyAppUpdateOutcome::ConfirmationRequired)
            }));
        }
        if agent.is_none() && codex.is_none() {
            return Ok(None);
        }
        if !waiting {
            if let Some(job) = codex.filter(|job| job.cancellable) {
                if let Err(error) = state.codex_desktop_service.cancel_install(&job.job_id) {
                    if state
                        .codex_desktop_service
                        .get_job()
                        .map_err(|e| failure(format!("{:?}", e.code())))?
                        .is_some_and(|current| {
                            current.job_id == job.job_id
                                && current.cancellable
                                && !current.stage.is_terminal()
                        })
                    {
                        return Err(failure(format!("{:?}", error.code())));
                    }
                    continue;
                }
            }
            if let Some(job) = agent.filter(|job| job.cancellable) {
                if let Err(error) = state.agent_action_jobs.request_cancel(&job.job_id) {
                    if state.agent_action_jobs.current().is_some_and(|current| {
                        current.job_id == job.job_id
                            && current.cancellable
                            && active_agent(current.stage)
                    }) {
                        return Err(failure(format!("{error:?}")));
                    }
                    continue;
                }
            }
            waiting = true;
        }
        if Instant::now() >= deadline {
            return Err(failure(format!("仍有任务正在结束，请稍后重试：{summary}")));
        }
        std::thread::park_timeout(Duration::from_millis(300));
    }
}

pub(super) fn schedule(
    app: &tauri::AppHandle,
    state: &AppState,
    cache: &Cache,
    installer: &Path,
    pending: &PendingUpdate,
) -> Result<(), ApplyError> {
    let script = cache.write_handoff(handoff_script()).map_err(failure)?;
    let script_pin = cache.open_handoff().map_err(failure)?;
    let mut saved = Vec::new();
    (&script_pin)
        .take((handoff_script().len() + 1) as u64)
        .read_to_end(&mut saved)
        .map_err(failure)?;
    if saved != handoff_script().as_bytes() {
        return Err(failure("Updater handoff script changed before launch"));
    }
    let system = crate::windows_runtime::system_command_path()
        .ok_or_else(|| failure("System directory unavailable"))?;
    let shell_dir = system.with_file_name("WindowsPowerShell").join("v1.0");
    let policy = super::super::verify::windows_policy().map_err(failure)?;
    let shell_user = crate::windows_runtime::interactive_user_context()
        .filter(|context| crate::windows_runtime::revalidate_interactive_user_context(context))
        .ok_or_else(|| failure("Unable to verify the interactive Windows user"))?;
    let commit = CommitFlag::new()?;
    let mut child = Command::new(shell_dir.join("powershell.exe"))
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script)
        .arg("-CommitMapping")
        .arg(&commit.name)
        .arg("-ParentPid")
        .arg(std::process::id().to_string())
        .arg("-ShellUserSid")
        .arg(shell_user.canonical_sid())
        .arg("-InstallerPath")
        .arg(installer)
        .arg("-ExpectedSize")
        .arg(pending.size_bytes.to_string())
        .arg("-ExpectedHash")
        .arg(&pending.sha256)
        .arg("-ExpectedVersion")
        .arg(&pending.target_version)
        .arg("-ExpectedPublisher")
        .arg(policy.publisher)
        .arg("-ExpectedCertificate")
        .arg(policy.certificate_sha256)
        .current_dir(
            installer
                .parent()
                .ok_or_else(|| failure("Missing download directory"))?,
        )
        .env("PSModulePath", shell_dir.join("Modules"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(cache.open_log().map_err(failure)?))
        .creation_flags((CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).0)
        .spawn()
        .map_err(failure)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| failure("Missing handoff response pipe"))?;
    let mut admission = child
        .stdin
        .take()
        .ok_or_else(|| failure("Missing handoff admission pipe"))?;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("updater-handoff-ready".into())
        .spawn(move || {
            let mut response = String::new();
            let result = BufReader::new(stdout.take(32))
                .read_line(&mut response)
                .map(|_| response);
            let _ = tx.send(result);
        })
        .map_err(failure)?;
    // Before the parent may release the verified installer / fixed script,
    // PowerShell must hold its own read-only installer pin and have parsed the script.
    let reply = rx
        .recv_timeout(Duration::from_secs(15))
        .map_err(failure)?
        .map_err(failure)?;
    if reply.trim_end() != "READY" {
        return Err(failure("Update handoff failed to acquire installer"));
    }
    use crate::codex_desktop::jobs::{ProcessLifecycleClaim, ProcessLifecycleTransition};
    let receipt = admit_handoff(
        &mut admission,
        || {
            state
                .agent_action_jobs
                .claim_update_exit(|| {
                    let receipt = crate::claim_process_lifecycle_transition(
                        app,
                        ProcessLifecycleTransition::Exit,
                    )
                    .map_err(|e| {
                        format!(
                            "Unable to reserve installer lifecycle for exit: {:?}",
                            e.code()
                        )
                    })?;
                    if receipt.claim
                        != ProcessLifecycleClaim::StartCleanup(ProcessLifecycleTransition::Exit)
                    {
                        return Err(
                            "Another process lifecycle transition already owns cleanup".into()
                        );
                    }
                    Ok(receipt)
                })
                .map_err(ApplyError::LifecycleBusy)
        },
        || commit.commit(),
    )?;
    drop(admission);
    crate::start_process_lifecycle_cleanup(app.clone(), receipt, Duration::from_millis(250));
    Ok(())
}
