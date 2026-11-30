use super::*;
use crate::updater::types::UpdateChannel;
use std::fs;
use std::time::SystemTime;

fn fixture() -> (tempfile::TempDir, Cache) {
    let temp = tempfile::tempdir().unwrap();
    let cache = Cache::new(temp.path().canonicalize().unwrap());
    (temp, cache)
}

fn pending() -> PendingUpdate {
    PendingUpdate {
        target_version: "2.0.0".into(),
        asset_name: super::super::manifest::installer_name(
            "2.0.0",
            native_target().0,
            native_target().1,
        )
        .unwrap(),
        size_bytes: 3,
        sha256: "00".repeat(32),
        verified_at: "2026-01-01T00:00:00Z".into(),
        source_channel: UpdateChannel::GithubOfficial,
    }
}

#[test]
fn cache_stats_partial_resume_promotion_and_clear() {
    let (_temp, cache) = fixture();
    assert_eq!(cache.info().unwrap(), UpdaterCacheInfo::default());
    let name = pending().asset_name;
    let part = format!("{name}.part");
    cache
        .open_part(&part, false)
        .unwrap()
        .write_all(b"abc")
        .unwrap();
    cache
        .open_part(&part, true)
        .unwrap()
        .write_all(b"d")
        .unwrap();
    assert_eq!(cache.info().unwrap().downloads_bytes, 4);
    cache
        .open_part(&part, false)
        .unwrap()
        .write_all(b"xyz")
        .unwrap();
    assert!(cache.info().unwrap().has_partial_download);
    cache.promote(&part, &name).unwrap();
    cache.write_pending(&pending()).unwrap();
    cache.write_etag(&"old").unwrap();
    cache.write_etag(&"new").unwrap();
    assert_eq!(cache.read_etag::<String>().unwrap().as_deref(), Some("new"));
    let info = cache.info().unwrap();
    assert_eq!((info.file_count, info.downloads_bytes), (3, 3));
    assert!(info.total_bytes > 3 && info.has_verified_installer && !info.has_partial_download);
    assert_eq!(cache.clear().unwrap(), UpdaterCacheInfo::default());
    assert!(
        cache.read_etag::<String>().unwrap().is_none() && cache.read_pending().unwrap().is_none()
    );
}

#[test]
fn cleanup_removes_completed_upgrade_only_and_is_idempotent() {
    let (_temp, cache) = fixture();
    let name = pending().asset_name;
    cache.open_part("other.part", false).unwrap();
    cache
        .open_part(&format!("{name}.part"), false)
        .unwrap()
        .write_all(b"abc")
        .unwrap();
    cache.promote(&format!("{name}.part"), &name).unwrap();
    cache.write_pending(&pending()).unwrap();
    cache.replace(HANDOFF, b"script").unwrap();
    assert_eq!(
        cache
            .cleanup_installed(&Version::parse("2.0.0-alpha").unwrap())
            .unwrap(),
        StartupCleanup::Continue
    );
    // Build metadata is excluded from SemVer precedence.
    assert_eq!(
        cache
            .cleanup_installed(&Version::parse("2.0.0+local").unwrap())
            .unwrap(),
        StartupCleanup::FirstBootAfterUpdate
    );
    assert_eq!(
        cache
            .cleanup_installed(&Version::parse("2.0.0").unwrap())
            .unwrap(),
        StartupCleanup::Continue
    );
    assert!(cache.open_download(&name).is_err());
    assert!(!cache.root.join(HANDOFF).exists());
    assert_eq!(cache.info().unwrap().file_count, 1);
}

#[test]
fn cleanup_expires_only_stale_part_files() {
    let (_temp, cache) = fixture();
    let old_time = SystemTime::now() - (PART_TTL + Duration::from_secs(86400));
    cache
        .open_part("old.part", false)
        .unwrap()
        .set_modified(old_time)
        .unwrap();
    cache.open_part("fresh.part", false).unwrap();
    cache.cleanup_expired_parts().unwrap();
    assert!(cache.open_download("old.part").is_err());
    assert!(cache.open_download("fresh.part").is_ok());
}

#[test]
fn cache_rejects_aliases_and_external_hardlinks_before_truncation() {
    let (_temp, cache) = fixture();
    for name in [
        "../escape.part",
        "C:stream.part",
        "con.part",
        "folder\\x.part",
        "/x.part",
    ] {
        assert!(cache.open_part(name, false).is_err(), "{name}");
    }
    let external_temp = tempfile::tempdir().unwrap();
    let external = external_temp.path().join("private");
    fs::write(&external, b"keep").unwrap();
    cache.downloads().unwrap();
    fs::hard_link(&external, cache.root.join("downloads/alias.part")).unwrap();
    assert!(cache.open_part("alias.part", false).is_err());
    assert!(cache.open_download("alias.part").is_err());
    cache.clear().unwrap();
    assert_eq!(fs::read(&external).unwrap(), b"keep");
}

// Creating symlinks on Windows requires Developer Mode or SeCreateSymbolicLinkPrivilege.
// Directory junctions below exercise its reparse-point boundary without that privilege.
#[cfg(target_os = "macos")]
#[test]
fn redirected_cache_and_external_symlink_are_never_read_or_followed_by_cleanup() {
    use std::os::unix::fs::symlink;
    let (temp, cache) = fixture();
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("private");
    fs::write(&secret, b"external").unwrap();
    symlink(outside.path(), temp.path().join("updater")).unwrap();
    assert!(cache.info().is_err() && cache.clear().is_err());
    fs::remove_file(temp.path().join("updater")).unwrap();
    cache.downloads().unwrap();
    let alias = cache.root.join("downloads/escape.part");
    symlink(&secret, &alias).unwrap();
    assert!(cache.info().is_err() && cache.open_part("escape.part", false).is_err());
    assert!(cache.open_download("escape.part").is_err());
    symlink(outside.path(), cache.root.join("downloads/directory")).unwrap();
    cache.clear().unwrap();
    assert_eq!(fs::read(&secret).unwrap(), b"external");
    symlink(&secret, cache.root.join(ETAG)).unwrap();
    assert!(cache.read_etag::<String>().is_err());
    cache.write_etag(&"only local").unwrap();
    assert_eq!(fs::read(&secret).unwrap(), b"external");
}

#[cfg(target_os = "windows")]
#[test]
fn updater_cache_blocks_external_directory_junction() {
    use std::os::windows::process::CommandExt;
    let (_temp, cache) = fixture();
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret");
    fs::write(&secret, b"keep").unwrap();
    cache.downloads().unwrap();
    let link = cache.root.join("downloads/junction");
    let status = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/j"])
        .arg(&link)
        .arg(outside.path())
        .creation_flags(0x08000000)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(cache.info().is_err() && cache.clear().is_err());
    assert_eq!(fs::read(&secret).unwrap(), b"keep");
    fs::remove_dir(link).unwrap();
}

#[test]
fn corrupt_pending_record_cannot_select_an_unrelated_installer_for_deletion() {
    let (_temp, cache) = fixture();
    let mut record = pending();
    record.asset_name = "unrelated.dmg".into();
    cache
        .replace(PENDING, &serde_json::to_vec(&record).unwrap())
        .unwrap();
    cache
        .open_part("unrelated.dmg.part", false)
        .unwrap()
        .write_all(b"keep")
        .unwrap();
    cache
        .promote("unrelated.dmg.part", "unrelated.dmg")
        .unwrap();
    assert!(cache.cleanup_installed(&Version::new(2, 0, 0)).is_err());
    assert_eq!(
        cache
            .open_download("unrelated.dmg")
            .unwrap()
            .metadata()
            .unwrap()
            .len(),
        4
    );
}

#[test]
fn malformed_etag_can_be_replaced_and_nested_cache_files_can_be_cleared() {
    let (_temp, cache) = fixture();
    cache.replace(ETAG, b"{").unwrap();
    assert!(cache.read_etag::<String>().unwrap().is_none());
    cache.write_etag(&"v2").unwrap();
    cache.downloads().unwrap();
    let sub = cache.root.join("downloads/old");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join(".DS_Store"), b"finder").unwrap();
    let info = cache.info().unwrap();
    assert_eq!(info.downloads_bytes, 6);
    assert_eq!(cache.clear().unwrap(), UpdaterCacheInfo::default());
    assert!(!sub.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn signature_tool_reads_the_pinned_image_if_its_cache_name_is_replaced() {
    use std::os::unix::fs::symlink;
    let (_home, cache) = fixture();
    let outside = tempfile::tempdir().unwrap();
    let other = outside.path().join("external");
    fs::write(&other, b"external").unwrap();

    let part = "update.dmg.part";
    cache
        .open_part(part, false)
        .unwrap()
        .write_all(b"original")
        .unwrap();
    let input = cache.open_download(part).unwrap();
    let folder = cache.root.join("downloads");
    let result = cache.with_signature_path(part, &input, |native_reference| {
        let image = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension() == Some(OsStr::new("dmg")))
            .unwrap();
        fs::rename(&image, folder.join("moved.dmg")).unwrap();
        symlink(&other, &image).unwrap();
        assert_eq!(fs::read(native_reference).unwrap(), b"original");
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read(&other).unwrap(), b"external");
}
