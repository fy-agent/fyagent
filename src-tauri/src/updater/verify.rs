use super::cache::Cache;
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};
use subtle::ConstantTimeEq;

pub(super) trait CodeSignatureVerifier: Send + Sync {
    fn verify(&self, path: &Path) -> Result<(), String>;
}

pub(super) struct PlatformSignatureVerifier;

#[cfg(any(target_os = "windows", test))]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WindowsPolicy {
    pub publisher: String,
    pub certificate_sha256: String,
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn windows_policy() -> Result<WindowsPolicy, String> {
    serde_json::from_str(include_str!(
        "../../../docs/release/windows-offline-signing-policy.json"
    ))
    .map_err(|e| format!("Invalid embedded signing policy: {e}"))
}

impl CodeSignatureVerifier for PlatformSignatureVerifier {
    fn verify(&self, path: &Path) -> Result<(), String> {
        #[cfg(target_os = "windows")]
        {
            let policy = windows_policy()?;
            crate::agent_install::verify_pinned_authenticode(
                path,
                &policy.publisher,
                &policy.certificate_sha256,
            )
        }
        #[cfg(target_os = "macos")]
        {
            use std::process::Command;
            let check = |program: &str, args: &[&str]| {
                let output = Command::new(program)
                    .args(args)
                    .arg(path)
                    .env("LC_ALL", "C")
                    .output()
                    .map_err(|e| format!("Unable to run {program}: {e}"))?;
                if !output.status.success() {
                    return Err(format!(
                        "{program} {} failed ({})",
                        args.join(" "),
                        output.status
                    ));
                }
                Ok(output)
            };
            let info = check("/usr/bin/codesign", &["--display", "--verbose=4"])?;
            check_mac_identity(&String::from_utf8_lossy(&info.stderr))?;
            check("/usr/bin/codesign", &["--verify", "--verbose=4"])?;
            check("/usr/bin/xcrun", &["stapler", "validate"])?;
            Ok(())
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn check_mac_identity(info: &str) -> Result<(), String> {
    // Only the first Authority is the leaf. Subsequent authorities are issuers.
    let primary = info
        .lines()
        .find_map(|line| line.strip_prefix("Authority="));
    let team = info
        .lines()
        .find_map(|line| line.strip_prefix("TeamIdentifier="));
    let timestamp = info
        .lines()
        .find_map(|line| line.strip_prefix("Timestamp="));
    if primary == Some("Developer ID Application: William Wang (HY446996QX)")
        && team == Some("HY446996QX")
        && timestamp.is_some_and(|value| {
            !value.trim().is_empty() && !value.trim().eq_ignore_ascii_case("none")
        })
        && !info.lines().any(|line| line == "Signature=adhoc")
    {
        Ok(())
    } else {
        Err("Unexpected Developer ID identity or missing secure timestamp".into())
    }
}

#[derive(Debug, thiserror::Error)]
pub(super) enum VerifyError {
    #[error("Installer cache boundary: {0}")]
    Cache(String),
    #[error("Installer size differs from release manifest")]
    Size,
    #[error("Installer SHA-256 differs from release manifest")]
    Hash,
    #[error("Installer signature rejected: {0}")]
    Signature(String),
    #[error("Installer changed during verification")]
    Changed,
    #[error("{cause}; cache cleanup: {cleanup}")]
    Cleanup { cause: Box<Self>, cleanup: String },
}

pub(super) fn verify_installer_file(
    cache: &Cache,
    name: &str,
    expected_size: u64,
    expected_sha256: &str,
    verifier: &dyn CodeSignatureVerifier,
) -> Result<(), VerifyError> {
    verified_file(cache, name, expected_size, expected_sha256, verifier).map(drop)
}

pub(super) fn verified_file(
    cache: &Cache,
    name: &str,
    expected_size: u64,
    expected_sha256: &str,
    verifier: &dyn CodeSignatureVerifier,
) -> Result<(File, std::fs::Metadata), VerifyError> {
    let check = || {
        #[cfg(target_os = "windows")]
        let _directories = cache.pin_download_directory().map_err(VerifyError::Cache)?;
        let mut file = cache.open_download(name).map_err(VerifyError::Cache)?;
        let before = file.metadata().map_err(io_error)?;
        if expected_size == 0 || before.len() != expected_size {
            return Err(VerifyError::Size);
        }
        let mut hash = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer).map_err(io_error)?;
            if read == 0 {
                break;
            }
            hash.update(&buffer[..read]);
        }
        let digest = format!("{:x}", hash.finalize());
        if !bool::from(digest.as_bytes().ct_eq(expected_sha256.as_bytes())) {
            return Err(VerifyError::Hash);
        }
        cache
            .with_signature_path(name, &file, |path| verifier.verify(path))
            .map_err(VerifyError::Signature)?;
        let current = cache.open_download(name).map_err(VerifyError::Cache)?;
        let after = current.metadata().map_err(io_error)?;
        if before.len() != after.len()
            || before.modified().map_err(io_error)? != after.modified().map_err(io_error)?
        {
            return Err(VerifyError::Changed);
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::MetadataExt;
            if (
                before.dev(),
                before.ino(),
                before.ctime(),
                before.ctime_nsec(),
            ) != (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
            {
                return Err(VerifyError::Changed);
            }
        }
        Ok((file, before))
    };
    check().map_err(|cause| match cache.remove_download(name) {
        Ok(()) => cause,
        Err(cleanup) => VerifyError::Cleanup {
            cause: Box::new(cause),
            cleanup,
        },
    })
}

fn io_error(e: std::io::Error) -> VerifyError {
    VerifyError::Cache(e.to_string())
}

#[cfg(test)]
mod tests;
