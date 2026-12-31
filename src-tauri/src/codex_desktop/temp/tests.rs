#![cfg(test)]
use super::*;

#[cfg(target_os = "windows")]
#[test]
fn windows_rename_buffer_includes_the_complete_inline_structure() {
    use std::mem::{offset_of, size_of};

    use windows::Wdk::Storage::FileSystem::FILE_RENAME_INFORMATION;

    let name_bytes = "installer.msix".encode_utf16().count() * size_of::<u16>();
    let buffer_size = windows_rename_information_buffer_size(name_bytes).unwrap();

    assert_eq!(
        buffer_size,
        size_of::<FILE_RENAME_INFORMATION>() + name_bytes
    );
    assert!(buffer_size > offset_of!(FILE_RENAME_INFORMATION, FileName) + name_bytes);
}

#[cfg(target_os = "windows")]
#[test]
fn windows_native_rename_uses_source_handle_same_directory_semantics() {
    assert!(windows_same_directory_rename_root().0.is_null());
}

#[test]
fn creates_only_a_canonical_uuid_direct_child() {
    let root = tempfile::tempdir().unwrap();
    let job_id = Uuid::new_v4().hyphenated().to_string();

    let job_directory = JobTempDir::create(root.path(), &job_id).unwrap();

    assert_eq!(
        job_directory.path().parent(),
        job_directory
            .ancestors
            .last()
            .map(|root| root.path.as_path())
    );
    assert_eq!(
        job_directory.part_path(ArtifactKind::Msix).file_name(),
        Some(std::ffi::OsStr::new("installer.msix.part"))
    );
    assert!(JobTempDir::create(root.path(), &job_id).is_err());
    assert!(JobTempDir::create(root.path(), "not-a-uuid").is_err());
    assert!(JobTempDir::create(root.path(), &job_id.to_ascii_uppercase()).is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn rejects_a_symlink_root_before_creating_a_job_child() {
    use std::os::unix::fs::symlink;

    let container = tempfile::tempdir().unwrap();
    let real_root = container.path().join("real-root");
    fs::create_dir(&real_root).unwrap();
    let link_root = container.path().join("link-root");
    symlink(&real_root, &link_root).unwrap();

    let error =
        JobTempDir::create(&link_root, &Uuid::new_v4().hyphenated().to_string()).unwrap_err();
    assert_eq!(error.code(), InstallerErrorCode::InternalError);
    assert_eq!(fs::read_dir(&real_root).unwrap().count(), 0);
}

#[cfg(target_os = "macos")]
#[test]
fn rejects_identity_replacement_at_the_same_root_path() {
    let container = tempfile::tempdir().unwrap();
    let root = container.path().join("installer-root");
    fs::create_dir(&root).unwrap();
    let job_directory =
        JobTempDir::create(&root, &Uuid::new_v4().hyphenated().to_string()).unwrap();
    let moved = container.path().join("moved-root");
    fs::rename(&root, &moved).unwrap();
    fs::create_dir(&root).unwrap();

    let error = job_directory
        .validate_artifact_path(&job_directory.part_path(ArtifactKind::Msix))
        .unwrap_err();

    assert_eq!(error.code(), InstallerErrorCode::InternalError);
    assert!(moved.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn rejects_a_reparse_like_direct_child_instead_of_following_it() {
    use std::os::unix::fs::symlink;

    let container = tempfile::tempdir().unwrap();
    let parent = TrustedDirectory::capture(container.path()).unwrap();
    let target = container.path().join("target");
    fs::create_dir(&target).unwrap();
    let child = container.path().join("cache");
    symlink(&target, &child).unwrap();

    let error = match open_direct_child_directory(&parent, "cache") {
        Err(error) => error,
        Ok(_) => panic!("a symlink direct child must be rejected"),
    };

    assert_eq!(error.code(), InstallerErrorCode::InternalError);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
}

#[test]
fn cleanup_removes_only_fixed_artifacts_and_the_empty_job_directory() {
    let root = tempfile::tempdir().unwrap();
    let job_directory =
        JobTempDir::create(root.path(), &Uuid::new_v4().hyphenated().to_string()).unwrap();
    for kind in [ArtifactKind::Msix, ArtifactKind::Dmg] {
        fs::write(job_directory.part_path(kind), b"partial").unwrap();
        fs::write(job_directory.final_path(kind), b"complete").unwrap();
    }
    let path = job_directory.path().to_path_buf();

    job_directory.cleanup().unwrap();
    // Windows removes a delete-pending directory when its last handle is
    // closed. The capability intentionally retains that handle until drop.
    drop(job_directory);

    assert!(!path.exists());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn cleanup_fails_closed_when_the_job_directory_contains_an_unknown_entry() {
    let root = tempfile::tempdir().unwrap();
    let job_directory =
        JobTempDir::create(root.path(), &Uuid::new_v4().hyphenated().to_string()).unwrap();
    let unknown_path = job_directory.path().join("unrecognized");
    fs::write(&unknown_path, b"do not recursively remove").unwrap();

    let error = job_directory.cleanup().unwrap_err();

    assert_eq!(error.code(), InstallerErrorCode::InternalError);
    assert!(unknown_path.exists());
}

#[test]
fn windows_policy_treats_non_msix_names_as_unknown_content() {
    let root = tempfile::tempdir().unwrap();
    let trusted_root = TrustedDirectory::capture(root.path()).unwrap();
    let job_directory = JobTempDir::create_with_ancestors(
        vec![trusted_root],
        &Uuid::new_v4().hyphenated().to_string(),
        ArtifactPolicy::WindowsInstaller,
    )
    .unwrap();
    let msix = job_directory.final_path(ArtifactKind::Msix);
    let dmg = job_directory.final_path(ArtifactKind::Dmg);
    fs::write(&msix, b"owned Windows package").unwrap();
    fs::write(&dmg, b"unknown on Windows").unwrap();

    assert!(job_directory.validate_artifact_path(&dmg).is_err());
    let error = job_directory.cleanup().unwrap_err();

    assert_eq!(error.code(), InstallerErrorCode::InternalError);
    assert!(!msix.exists());
    assert!(dmg.exists());
}

#[test]
fn stale_cleanup_removes_only_expired_canonical_job_directories() {
    let root = tempfile::tempdir().unwrap();
    let job_directory =
        JobTempDir::create(root.path(), &Uuid::new_v4().hyphenated().to_string()).unwrap();
    fs::write(job_directory.final_path(ArtifactKind::Msix), b"complete").unwrap();
    let path = job_directory.path().to_path_buf();
    let unknown = root.path().join("not-a-job-directory");
    fs::create_dir(&unknown).unwrap();
    // Stale cleanup models a prior process's abandoned directory. Do not
    // keep the creator's non-delete-sharing handle alive during the scan.
    drop(job_directory);

    let removed = JobTempDir::cleanup_stale_under(
        root.path(),
        STALE_JOB_DIRECTORY_AGE,
        SystemTime::now() + STALE_JOB_DIRECTORY_AGE,
    )
    .unwrap();

    assert_eq!(removed, 1);
    assert!(!path.exists());
    assert!(unknown.exists());
}

#[cfg(target_os = "macos")]
#[test]
fn stale_cleanup_allows_same_name_expired_directory_without_inode_lockout() {
    let root = tempfile::tempdir().unwrap();
    let job_id = Uuid::new_v4().hyphenated().to_string();
    let job_directory = JobTempDir::create(root.path(), &job_id).unwrap();
    fs::write(
        job_directory.final_path(ArtifactKind::Msix),
        b"captured old job",
    )
    .unwrap();
    let candidate = job_directory.path().to_path_buf();
    let displaced = root.path().join("displaced-old-job");
    let trusted_root = TrustedDirectory::capture(root.path()).unwrap();
    let replacement_performed = std::cell::Cell::new(false);

    let removed = JobTempDir::cleanup_stale_with_ancestors_after_capture(
        vec![trusted_root],
        ArtifactPolicy::CrossPlatform,
        STALE_JOB_DIRECTORY_AGE,
        SystemTime::now() + STALE_JOB_DIRECTORY_AGE + Duration::from_secs(1),
        |captured| {
            if replacement_performed.replace(true) {
                return;
            }
            assert_eq!(captured, candidate);
            fs::rename(captured, &displaced).unwrap();
            fs::create_dir(captured).unwrap();
            fs::write(captured.join("installer.msix"), b"replacement job").unwrap();
        },
    )
    .unwrap();

    assert!(replacement_performed.get());
    assert_eq!(removed, 1);
    assert!(!candidate.exists());
    assert_eq!(
        fs::read(displaced.join("installer.msix")).unwrap(),
        b"captured old job"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_job_guard_revalidates_and_blocks_path_rename() {
    let root = tempfile::tempdir().unwrap();
    let job_directory =
        JobTempDir::create(root.path(), &Uuid::new_v4().hyphenated().to_string()).unwrap();
    let displaced = root.path().join("displaced-job");

    job_directory.revalidate().unwrap();
    assert!(fs::rename(job_directory.path(), &displaced).is_err());
    job_directory.revalidate().unwrap();
    assert!(job_directory.path().is_dir());
    assert!(!displaced.exists());
}

#[cfg(target_os = "windows")]
#[test]
fn windows_stale_cleanup_keeps_the_captured_directory_bound_during_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let job_id = Uuid::new_v4().hyphenated().to_string();
    let job_directory = JobTempDir::create(root.path(), &job_id).unwrap();
    fs::write(
        job_directory.final_path(ArtifactKind::Msix),
        b"captured old job",
    )
    .unwrap();
    let candidate = job_directory.path().to_path_buf();
    drop(job_directory);

    let trusted_root = TrustedDirectory::capture(root.path()).unwrap();
    let displaced = root.path().join("displaced-old-job");
    let replacement_attempted = std::cell::Cell::new(false);
    let removed = JobTempDir::cleanup_stale_with_ancestors_after_capture(
        vec![trusted_root],
        ArtifactPolicy::CrossPlatform,
        STALE_JOB_DIRECTORY_AGE,
        SystemTime::now() + STALE_JOB_DIRECTORY_AGE,
        |captured| {
            replacement_attempted.set(true);
            assert_eq!(captured, candidate);
            assert!(fs::rename(captured, &displaced).is_err());
        },
    )
    .unwrap();

    assert!(replacement_attempted.get());
    assert_eq!(removed, 1);
    assert!(!candidate.exists());
    assert!(!displaced.exists());
}

#[cfg(target_os = "windows")]
#[test]
fn windows_cleanup_refuses_a_reparse_leaf_at_a_fixed_name() {
    use std::os::windows::fs::symlink_file;

    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("outside-target.msix");
    fs::write(&target, b"outside bytes").unwrap();
    let job_directory =
        JobTempDir::create(root.path(), &Uuid::new_v4().hyphenated().to_string()).unwrap();
    let leaf = job_directory.final_path(ArtifactKind::Msix);
    symlink_file(&target, &leaf).unwrap();

    let error = job_directory.cleanup().unwrap_err();

    assert_eq!(error.code(), InstallerErrorCode::InternalError);
    assert!(leaf.exists());
    assert_eq!(fs::read(target).unwrap(), b"outside bytes");
}

#[test]
fn stale_cleanup_keeps_fresh_job_directories_and_future_timestamps() {
    let root = tempfile::tempdir().unwrap();
    let job_directory =
        JobTempDir::create(root.path(), &Uuid::new_v4().hyphenated().to_string()).unwrap();
    let path = job_directory.path().to_path_buf();

    let removed =
        JobTempDir::cleanup_stale_under(root.path(), STALE_JOB_DIRECTORY_AGE, SystemTime::now())
            .unwrap();

    assert_eq!(removed, 0);
    assert!(path.exists());
    assert!(!is_stale(
        SystemTime::now() + Duration::from_secs(1),
        SystemTime::now(),
        STALE_JOB_DIRECTORY_AGE,
    ));
}

#[cfg(target_os = "windows")]
#[test]
fn fixed_executable_fixture_matches_the_helper_install_layout() {
    let install_root = tempfile::tempdir().unwrap();
    let executable = install_root.path().join("fyagent.exe");
    fs::write(&executable, b"fixture executable").unwrap();
    let frozen = FrozenInstallRoot::capture(executable.clone()).unwrap();
    let job_id = CanonicalJobId::parse("123e4567-e89b-12d3-a456-426614174000").unwrap();
    let cache = ensure_direct_child_directory(&frozen.install_root, CACHE_DIRECTORY).unwrap();
    let installer = ensure_direct_child_directory(&cache, CODEX_INSTALLER_DIRECTORY).unwrap();
    let directory = JobTempDir::create_with_ancestors(
        vec![frozen.install_root.clone(), cache, installer],
        job_id.as_str(),
        ArtifactPolicy::WindowsInstaller,
    )
    .unwrap();
    let helper_layout = derive_install_layout(&executable, &job_id).unwrap();

    assert_eq!(
        directory
            .final_path(ArtifactKind::Msix)
            .strip_prefix(&frozen.install_root.path)
            .unwrap(),
        helper_layout
            .installer_path()
            .strip_prefix(helper_layout.install_root())
            .unwrap()
    );
}
