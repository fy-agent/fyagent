use super::super::types::UpdateChannel;
use super::*;
use sha2::{Digest, Sha256};
use std::io::Write;

struct AcceptSignature;
impl CodeSignatureVerifier for AcceptSignature {
    fn verify(&self, _: &Path) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn apply_rechecks_and_removes_a_modified_ready_installer_before_launch() {
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    let name = "FyAgent-1.2.3-Windows-x64-setup.exe";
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
    with_verified_installer(&cache, &pending, &AcceptSignature, |_, _| Ok(())).unwrap();
    std::fs::write(cache.download_path(name).unwrap(), b"other").unwrap();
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
        "$pin.Length -ne $ExpectedSize",
        "Get-FileHash -InputStream $pin -Algorithm SHA256",
        "Get-AuthenticodeSignature",
        "$sig.Status -ne 'Valid'",
        "$sig.SignerCertificate.RawData",
        "$publisher -cne $ExpectedPublisher",
        "$fingerprint -ne $ExpectedCertificate",
        "Start-Process -FilePath $InstallerPath -ArgumentList @('/P', '/UPDATE', '/R')",
    ] {
        assert!(
            script.contains(expected),
            "missing handoff contract: {expected}"
        );
    }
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
fn mac_open_reference_keeps_the_verified_file_when_its_basename_is_replaced() {
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    let name = "update.dmg";
    cache
        .open_part("update.dmg.part", false)
        .unwrap()
        .write_all(b"verified bytes")
        .unwrap();
    cache.promote("update.dmg.part", name).unwrap();
    let pin = cache.open_download(name).unwrap();
    let meta = pin.metadata().unwrap();
    let reference = cache.file_reference(name, &meta).unwrap();
    let original = cache.download_path(name).unwrap();
    std::fs::rename(&original, original.with_extension("old.dmg")).unwrap();
    std::fs::write(&original, b"other bytes").unwrap();
    assert!(cache.file_reference(name, &meta).is_err());
    assert_eq!(std::fs::read(reference).unwrap(), b"verified bytes");
}
