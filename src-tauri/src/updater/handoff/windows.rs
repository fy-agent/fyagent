use super::*;
use crate::agent_install::AgentActionJobStage;
use ::windows::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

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
    confirmed: bool,
) -> Result<Option<ApplyAppUpdateResult>, ApplyError> {
    let codex = state
        .codex_desktop_service
        .get_job()
        .map_err(|e| failure(format!("{:?}", e.code())))?
        .filter(|job| !job.stage.is_terminal());
    let agent = state
        .agent_action_jobs
        .current()
        .filter(|job| active_agent(job.stage));
    if codex.is_none() && agent.is_none() {
        return Ok(None);
    }
    let mut descriptions = Vec::new();
    if let Some(job) = &codex {
        descriptions.push(format!("Codex Desktop 安装任务 ({:?})", job.stage));
    }
    if let Some(job) = &agent {
        descriptions.push(format!("{:?} 任务 ({:?})", job.agent_id, job.stage));
    }
    let summary = descriptions.join("、");
    if !confirmed {
        return Ok(Some(ApplyAppUpdateResult {
            active_job_summary: Some(summary),
            ..outcome(ApplyAppUpdateOutcome::ConfirmationRequired)
        }));
    }
    if let Some(job) = codex {
        if job.cancellable {
            state
                .codex_desktop_service
                .cancel_install(&job.job_id)
                .map_err(|e| failure(format!("{:?}", e.code())))?;
        }
    }
    if let Some(job) = agent {
        if job.cancellable {
            state
                .agent_action_jobs
                .request_cancel(&job.job_id)
                .map_err(|e| failure(format!("{e:?}")))?;
        }
    }
    // A cancellation request is not termination. Keep the host and its helper
    // alive while they finish their admitted transaction or release temp data.
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        let codex_running = state
            .codex_desktop_service
            .get_job()
            .map_err(|e| failure(format!("{:?}", e.code())))?
            .is_some_and(|job| !job.stage.is_terminal());
        let agent_running = state
            .agent_action_jobs
            .current()
            .is_some_and(|job| active_agent(job.stage));
        if !codex_running && !agent_running {
            return Ok(None);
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
    let receipt = state
        .agent_action_jobs
        .claim_update_exit(|| {
            let receipt =
                crate::claim_process_lifecycle_transition(app, ProcessLifecycleTransition::Exit)
                    .map_err(|e| {
                        format!(
                            "Unable to reserve installer lifecycle for exit: {:?}",
                            e.code()
                        )
                    })?;
            if receipt.claim
                != ProcessLifecycleClaim::StartCleanup(ProcessLifecycleTransition::Exit)
            {
                return Err("Another process lifecycle transition already owns cleanup".into());
            }
            Ok(receipt)
        })
        .map_err(failure)?;
    let admitted = admission.write_all(b"CONTINUE\n");
    // A granted lifecycle claim must be settled, including the rare case in
    // which PowerShell dies between READY and admission. Allow the IPC reply out.
    crate::start_process_lifecycle_cleanup(app.clone(), receipt, Duration::from_millis(250));
    admitted.map_err(failure)?;
    Ok(())
}
