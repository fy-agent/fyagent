use super::*;
use std::{
    io::Write,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Signature {
    accepts: bool,
    calls: AtomicUsize,
}
impl CodeSignatureVerifier for Signature {
    fn verify(&self, _: &Path, expected_version: &str) -> Result<(), String> {
        assert_eq!(expected_version, "1.0.0");
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.accepts {
            Ok(())
        } else {
            Err("unrecognized signer".into())
        }
    }
}

#[test]
fn only_exact_signed_bytes_survive_verification() {
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    #[cfg(target_os = "macos")]
    let name = "FyAgent-1.0.0-macOS.dmg.part";
    #[cfg(target_os = "windows")]
    let name = "FyAgent-1.0.0-Windows-x64-setup.exe.part";
    let hash = format!("{:x}", Sha256::digest(b"package"));
    let wrong_hash = "0".repeat(64);
    for (size, expected, accepts, checked_signature, valid) in [
        (8, &hash, true, 0, false),
        (7, &wrong_hash, true, 0, false),
        (7, &hash, false, 1, false),
        (7, &hash, true, 1, true),
    ] {
        cache
            .open_part(name, false)
            .unwrap()
            .write_all(b"package")
            .unwrap();
        let verifier = Signature {
            accepts,
            calls: AtomicUsize::new(0),
        };
        assert_eq!(
            verify_installer_file(&cache, name, size, expected, "1.0.0", &verifier).is_ok(),
            valid
        );
        assert_eq!(verifier.calls.load(Ordering::Relaxed), checked_signature);
        assert_eq!(cache.open_download(name).is_ok(), valid);
    }
}

#[test]
fn platform_signing_policies_require_the_pinned_leaf_and_timestamp() {
    let windows = windows_policy().unwrap();
    assert_eq!(windows.publisher, "Hangzhou Fuyu Talent Service Co., Ltd.");
    assert_eq!(
        windows.certificate_sha256,
        "df97c8316288564fa123a9be0c239dd3510ff23c59699b7807aa8ac7861ddb53"
    );
    let policy = include_str!("../../../../scripts/release/macos-signing-policy.sh");
    let setting = |key: &str| {
        policy
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .unwrap()
            .trim_matches('\'')
    };
    let good = format!(
        "Identifier=FyAgent-1.0.0-macOS\nAuthority={}\nTeamIdentifier={}\nTimestamp=2026-01-01\nNotarization Ticket=stapled",
        setting("EXPECTED_AUTHORITY="),
        setting("EXPECTED_TEAM_ID=")
    );
    assert!(check_mac_identity(&good, "1.0.0").is_ok());
    let older = good.replace("1.0.0", "0.4.14");
    assert!(check_mac_identity(&older, "0.4.18").is_err());
    for bad in [
        format!("Authority=Other Issuer\n{good}"),
        format!("{good}\nSignature=adhoc"),
        good.replace("2026-01-01", "none"),
        good.replace("2026-01-01", " "),
        good.replace("1.0.0", "1.0.10"),
        format!("Identifier=Other\n{good}"),
        good.replace("FyAgent-", "Other-"),
        good.replace("Notarization Ticket=stapled", ""),
        good.replace("HY446996QX", "ANOTHER"),
    ] {
        assert!(check_mac_identity(&bad, "1.0.0").is_err());
    }
}

#[test]
fn gatekeeper_requires_accepted_notarized_disk_image() {
    let path = Path::new("/tmp/fyagent.dmg");
    let good = "/tmp/fyagent.dmg: accepted\nsource=Notarized Developer ID";
    assert!(check_mac_assessment("", good, path).is_ok());
    assert!(check_mac_assessment(good, "", path).is_ok());
    let (status, source) = good.split_once('\n').unwrap();
    assert!(check_mac_assessment(status, source, path).is_ok());
    for bad in [
        good.replace("accepted", "rejected"),
        good.replace("Notarized Developer ID", "Developer ID"),
        good.replace("fyagent.dmg", "other.dmg"),
    ] {
        assert!(check_mac_assessment(&bad, "", path).is_err());
    }
}

#[test]
fn signed_windows_resource_binds_both_nsis_versions_and_product() {
    assert!(check_windows_identity("FyAgent", "1.0.0", "1.0.0", "1.0.0").is_ok());
    for (product, product_version, file_version) in [
        ("Other", "1.0.0", "1.0.0"),
        ("fyagent", "1.0.0", "1.0.0"),
        ("FyAgent", "1.0.0", "1.0.1"),
        ("FyAgent", "1.0.10", "1.0.0"),
        ("FyAgent", "1.0.0.0", "1.0.0.0"),
        ("FyAgent", "", "1.0.0"),
    ] {
        assert!(check_windows_identity(product, product_version, file_version, "1.0.0").is_err());
    }
}
