use super::{
    cache::Cache,
    types::{
        ApplyAppUpdateAction, ApplyAppUpdateOptions, ApplyAppUpdateOutcome, ApplyAppUpdateResult,
        PendingUpdate,
    },
    verify::{verified_file, CodeSignatureVerifier, VerifyError},
};
use crate::store::AppState;
use std::{fs::File, path::Path};

#[cfg(target_os = "windows")]
mod windows;

#[derive(Debug, thiserror::Error)]
pub(super) enum ApplyError {
    #[error("Installer changed or failed its pre-launch verification: {0}")]
    Mismatch(#[from] VerifyError),
    #[error("{0}")]
    Handoff(String),
    #[cfg(target_os = "windows")]
    #[error("{0}")]
    LifecycleBusy(String),
}

impl ApplyError {
    pub(super) fn code(&self) -> &'static str {
        match self {
            Self::Mismatch(_) => "toctou_mismatch",
            Self::Handoff(_) => "handoff_failed",
            #[cfg(target_os = "windows")]
            Self::LifecycleBusy(_) => "handoff_failed",
        }
    }
}

fn outcome(value: ApplyAppUpdateOutcome) -> ApplyAppUpdateResult {
    ApplyAppUpdateResult {
        outcome: value,
        message: None,
        active_job_summary: None,
        confirmation: None,
    }
}

// Every apply action crosses the same second verification, even Finder reveal.
pub(super) fn with_verified_installer<T>(
    cache: &Cache,
    pending: &PendingUpdate,
    verifier: &dyn CodeSignatureVerifier,
    launch: impl FnOnce(&Path, &File) -> Result<T, ApplyError>,
) -> Result<T, ApplyError> {
    #[cfg(target_os = "windows")]
    let _directories = cache
        .pin_download_directory()
        .map_err(|e| ApplyError::Mismatch(VerifyError::Cache(e)))?;
    let (pin, _verified_metadata) = verified_file(
        cache,
        &pending.asset_name,
        pending.size_bytes,
        &pending.sha256,
        &pending.target_version,
        verifier,
    )?;
    #[cfg(target_os = "windows")]
    let path = || cache.download_path(&pending.asset_name);
    #[cfg(target_os = "macos")]
    let path = || cache.file_reference(&pending.asset_name, &pin, &_verified_metadata);
    let invalidate = |reason: String| {
        let cause = VerifyError::Cache(reason);
        ApplyError::Mismatch(match cache.remove_download(&pending.asset_name) {
            Ok(()) => cause,
            Err(cleanup) => VerifyError::Cleanup {
                cause: Box::new(cause),
                cleanup,
            },
        })
    };
    let checked = match path() {
        Ok(checked) => checked,
        Err(reason) => {
            drop(pin);
            return Err(invalidate(reason));
        }
    };
    let result = launch(&checked, &pin);
    #[cfg(target_os = "macos")]
    if let Err(reason) = path() {
        drop(pin);
        return Err(invalidate(reason));
    }
    result
}

pub(super) fn apply(
    app: &tauri::AppHandle,
    state: &AppState,
    cache: &Cache,
    pending: &PendingUpdate,
    options: &ApplyAppUpdateOptions,
    confirmation: Option<&super::types::ApplyAppUpdateConfirmation>,
    verifier: &dyn CodeSignatureVerifier,
) -> Result<ApplyAppUpdateResult, ApplyError> {
    #[cfg(target_os = "windows")]
    {
        if options
            .action
            .is_some_and(|action| action != ApplyAppUpdateAction::Install)
        {
            return Err(ApplyError::Handoff(
                "Unsupported Windows update action".into(),
            ));
        }
        with_verified_installer(cache, pending, verifier, |path, _pin| {
            if let Some(confirm) = windows::settle_jobs(
                state,
                &pending.target_version,
                confirmation,
                options.confirmation_token.is_some() && confirmation.is_none(),
            )? {
                return Ok(confirm);
            }
            match windows::schedule(app, state, cache, path, pending) {
                Ok(()) => Ok(outcome(ApplyAppUpdateOutcome::HandoffScheduled)),
                Err(busy @ ApplyError::LifecycleBusy(_)) => {
                    windows::settle_jobs(state, &pending.target_version, None, false)?.ok_or(busy)
                }
                Err(error) => Err(error),
            }
        })
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (app, state, confirmation);
        let action = options.action.unwrap_or(ApplyAppUpdateAction::OpenDmg);
        if action == ApplyAppUpdateAction::Install {
            return Err(ApplyError::Handoff(
                "Unsupported macOS update action".into(),
            ));
        }
        with_verified_installer(cache, pending, verifier, |path, _pin| {
            let mut command = std::process::Command::new("/usr/bin/open");
            let result = if action == ApplyAppUpdateAction::RevealInFinder {
                command.arg("-R");
                ApplyAppUpdateOutcome::RevealedInFinder
            } else {
                ApplyAppUpdateOutcome::OpenedDmg
            };
            let status = command
                .arg(path)
                .status()
                .map_err(|e| ApplyError::Handoff(e.to_string()))?;
            if !status.success() {
                return Err(ApplyError::Handoff(format!(
                    "Unable to open the verified disk image ({status})"
                )));
            }
            Ok(outcome(result))
        })
    }
}

// Completed jobs may disappear while waiting. A new job or target always
// requires a new prompt before it can be affected by this handoff.
#[cfg(any(target_os = "windows", test))]
fn needs_confirmation(
    current: &super::types::ApplyAppUpdateConfirmation,
    confirmed: Option<&super::types::ApplyAppUpdateConfirmation>,
    waiting_for_completion: bool,
) -> bool {
    let Some(confirmed) = confirmed else {
        return current.codex_job_id.is_some() || current.agent_job_id.is_some();
    };
    if !waiting_for_completion {
        return current != confirmed;
    }
    current.target_version != confirmed.target_version
        || (current.codex_job_id.is_some() && current.codex_job_id != confirmed.codex_job_id)
        || (current.agent_job_id.is_some() && current.agent_job_id != confirmed.agent_job_id)
}

#[cfg(any(target_os = "windows", test))]
fn admit_handoff<T>(
    pipe: &mut impl std::io::Write,
    claim: impl FnOnce() -> Result<T, ApplyError>,
    commit: impl FnOnce(),
) -> Result<T, ApplyError> {
    pipe.write_all(b"CONTINUE\n")
        .and_then(|()| pipe.flush())
        .map_err(|error| ApplyError::Handoff(error.to_string()))?;
    let receipt = claim()?;
    commit();
    Ok(receipt)
}

#[cfg(any(target_os = "windows", test))]
fn handoff_script() -> &'static str {
    include_str!("handoff/handoff.ps1")
}

#[cfg(test)]
mod tests;
