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
}

impl ApplyError {
    pub(super) fn code(&self) -> &'static str {
        match self {
            Self::Mismatch(_) => "toctou_mismatch",
            Self::Handoff(_) => "handoff_failed",
        }
    }
}

fn outcome(value: ApplyAppUpdateOutcome) -> ApplyAppUpdateResult {
    ApplyAppUpdateResult {
        outcome: value,
        message: None,
        active_job_summary: None,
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
        verifier,
    )?;
    #[cfg(target_os = "windows")]
    let path = cache
        .download_path(&pending.asset_name)
        .map_err(VerifyError::Cache);
    #[cfg(target_os = "macos")]
    let path = cache
        .file_reference(&pending.asset_name, &_verified_metadata)
        .map_err(VerifyError::Cache);
    let path = match path {
        Ok(path) => path,
        Err(cause) => {
            drop(pin);
            return Err(ApplyError::Mismatch(
                match cache.remove_download(&pending.asset_name) {
                    Ok(()) => cause,
                    Err(cleanup) => VerifyError::Cleanup {
                        cause: Box::new(cause),
                        cleanup,
                    },
                },
            ));
        }
    };
    launch(&path, &pin)
}

pub(super) fn apply(
    app: &tauri::AppHandle,
    state: &AppState,
    cache: &Cache,
    pending: &PendingUpdate,
    options: &ApplyAppUpdateOptions,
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
        if let Some(confirm) =
            windows::settle_jobs(state, options.confirm_active_jobs == Some(true))?
        {
            return Ok(confirm);
        }
        with_verified_installer(cache, pending, verifier, |path, _pin| {
            windows::schedule(app, state, cache, path, pending)?;
            Ok(outcome(ApplyAppUpdateOutcome::HandoffScheduled))
        })
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (app, state);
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

#[cfg(any(target_os = "windows", test))]
fn handoff_script() -> &'static str {
    include_str!("handoff/handoff.ps1")
}

#[cfg(test)]
mod tests;
