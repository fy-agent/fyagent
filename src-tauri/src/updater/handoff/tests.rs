use super::super::types::UpdateChannel;
use super::*;
use sha2::{Digest, Sha256};
use std::io::Write;

struct AcceptSignature;
impl CodeSignatureVerifier for AcceptSignature {
    fn verify(&self, _: &Path, _: &str) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn apply_rechecks_and_removes_a_modified_ready_installer_before_launch() {
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    #[cfg(target_os = "windows")]
    let name = "FyAgent-1.2.3-Windows-x64-setup.exe";
    #[cfg(target_os = "macos")]
    let name = "FyAgent-1.2.3-macOS.dmg";
    let part = format!("{name}.part");
    cache
        .open_part(&part, false)
        .unwrap()
        .write_all(b"valid")
        .unwrap();
    cache.promote(&part, name).unwrap();
    let pending = PendingUpdate {
        target_version: "1.2.3".into(),
        asset_name: name.into(),
        size_bytes: 5,
        sha256: format!("{:x}", Sha256::digest(b"valid")),
        verified_at: "2026-01-01".into(),
        source_channel: UpdateChannel::GithubOfficial,
    };
    struct WrongVersion;
    impl CodeSignatureVerifier for WrongVersion {
        fn verify(&self, _: &Path, expected_version: &str) -> Result<(), String> {
            assert_eq!(expected_version, "1.2.3");
            Err("signed version mismatch".into())
        }
    }
    with_verified_installer(&cache, &pending, &AcceptSignature, |_, _| Ok(())).unwrap();
    let err = with_verified_installer::<()>(&cache, &pending, &WrongVersion, |_, _| {
        panic!("failed signature admitted job cancellation or handoff")
    })
    .unwrap_err();
    assert_eq!(err.code(), "toctou_mismatch");
    assert!(cache.open_download(name).is_err());
    cache
        .open_part(&part, false)
        .unwrap()
        .write_all(b"valid")
        .unwrap();
    cache.promote(&part, name).unwrap();
    let original = cache.download_path(name).unwrap();
    std::fs::rename(&original, original.with_extension("saved")).unwrap();
    std::fs::write(original, b"other").unwrap();
    let err = with_verified_installer::<()>(&cache, &pending, &AcceptSignature, |_, _| {
        panic!("tampered package reached launch")
    })
    .unwrap_err();
    assert_eq!(err.code(), "toctou_mismatch");
    assert!(cache.open_download(name).is_err());
}

#[test]
fn windows_handoff_waits_and_checks_identity_before_passive_restart() {
    let script = handoff_script();
    for expected in [
        "param(",
        "GetOwnerSid",
        "$ParentPid",
        "fyagent.exe",
        "fyagent-user-helper.exe",
        "Start-Sleep -Milliseconds 300",
        "TotalSeconds -ge 45",
        "ReparsePoint",
        "[IO.FileShare]::Read",
        "[IO.MemoryMappedFiles.MemoryMappedFileRights]::Read",
        "$commit.ReadInt32(0) -ne 0",
        "$commit.ReadInt32(0) -ne 1",
        "$pin.Length -ne $ExpectedSize",
        "Get-FileHash -InputStream $pin -Algorithm SHA256",
        "Get-AuthenticodeSignature",
        "$sig.Status -ne 'Valid'",
        "$sig.SignerCertificate.RawData",
        "$publisher -cne $ExpectedPublisher",
        "$fingerprint -ne $ExpectedCertificate",
        "[string]::Equals($versionInfo.ProductName, 'FyAgent', $ordinal)",
        "[string]::Equals($versionInfo.ProductVersion, $ExpectedVersion, $ordinal)",
        "[string]::Equals($versionInfo.FileVersion, $ExpectedVersion, $ordinal)",
        "Start-Process -FilePath $InstallerPath -ArgumentList @('/P', '/UPDATE', '/R')",
    ] {
        assert!(
            script.contains(expected),
            "missing handoff contract: {expected}"
        );
    }
    let open = script.find("$mapping.CreateViewAccessor").unwrap();
    let ready = script.find("WriteLine('READY')").unwrap();
    let admit = script.find("-cne 'CONTINUE'").unwrap();
    let commit = script.find("$commit.ReadInt32(0) -ne 1").unwrap();
    assert!(
        open < ready
            && ready < admit
            && admit < commit
            && commit < script.find("Start-Process").unwrap()
    );
    assert!(
        script.find("Get-AuthenticodeSignature").unwrap() < script.find("Start-Process").unwrap()
    );
    let lower = script.to_ascii_lowercase();
    for forbidden in ["taskkill", "stop-process", "terminateprocess"] {
        assert!(!lower.contains(forbidden));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn mac_open_receives_a_dmg_and_detects_a_replacement_during_handoff() {
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    let name = "update.dmg";
    cache
        .open_part("update.dmg.part", false)
        .unwrap()
        .write_all(b"valid")
        .unwrap();
    cache.promote("update.dmg.part", name).unwrap();
    let pending = PendingUpdate {
        target_version: "1.2.3".into(),
        asset_name: name.into(),
        size_bytes: 5,
        sha256: format!("{:x}", Sha256::digest(b"valid")),
        verified_at: "2026-01-01".into(),
        source_channel: UpdateChannel::GithubOfficial,
    };
    let err = with_verified_installer(&cache, &pending, &AcceptSignature, |path, _pin| {
        assert_eq!(path, cache.download_path(name).unwrap());
        std::fs::rename(path, path.with_extension("old.dmg")).unwrap();
        std::fs::write(path, b"other").unwrap();
        Ok(())
    })
    .unwrap_err();
    assert_eq!(err.code(), "toctou_mismatch");
}

#[test]
fn changed_target_or_new_jobs_require_fresh_confirmation() {
    use super::super::types::ApplyAppUpdateConfirmation;
    let shown = ApplyAppUpdateConfirmation {
        target_version: "1.2.3".into(),
        codex_job_id: Some("desktop-1".into()),
        agent_job_id: Some("agent-1".into()),
    };
    assert!(needs_confirmation(&shown, None, false));
    assert!(!needs_confirmation(&shown, Some(&shown), false));
    for current in [
        ApplyAppUpdateConfirmation {
            codex_job_id: Some("desktop-2".into()),
            ..shown.clone()
        },
        ApplyAppUpdateConfirmation {
            agent_job_id: Some("agent-2".into()),
            ..shown.clone()
        },
        ApplyAppUpdateConfirmation {
            target_version: "2.0.0".into(),
            ..shown.clone()
        },
    ] {
        assert!(needs_confirmation(&current, Some(&shown), false));
        assert!(needs_confirmation(&current, Some(&shown), true));
    }
    let settled = ApplyAppUpdateConfirmation {
        codex_job_id: None,
        ..shown.clone()
    };
    assert!(needs_confirmation(&settled, Some(&shown), false));
    assert!(!needs_confirmation(&settled, Some(&shown), true));
}

#[test]
fn child_admission_requires_successful_write_and_flush() {
    use std::io::{self, ErrorKind};
    struct Pipe {
        fail_write: bool,
        fail_flush: bool,
        bytes: Vec<u8>,
    }
    impl Write for Pipe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.fail_write {
                return Err(ErrorKind::BrokenPipe.into());
            }
            self.bytes.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            if self.fail_flush {
                return Err(ErrorKind::BrokenPipe.into());
            }
            Ok(())
        }
    }
    for (fail_write, fail_flush, claim_ok) in [
        (true, false, true),
        (false, true, true),
        (false, false, false),
        (false, false, true),
    ] {
        let mut pipe = Pipe {
            fail_write,
            fail_flush,
            bytes: Vec::new(),
        };
        let mut attempted_claim = false;
        let mut committed = false;
        let receipt = admit_handoff(
            &mut pipe,
            || {
                attempted_claim = true;
                claim_ok
                    .then_some(())
                    .ok_or_else(|| ApplyError::Handoff("busy".into()))
            },
            || committed = true,
        );
        assert_eq!(attempted_claim, !fail_write && !fail_flush);
        assert_eq!(committed, attempted_claim && claim_ok);
        assert_eq!(receipt.is_ok(), committed);
        if !fail_write {
            assert_eq!(pipe.bytes, b"CONTINUE\n");
        }
    }
}
