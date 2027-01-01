#![cfg(test)]
use std::{
    fs::{self, OpenOptions},
    io::{Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Barrier},
    thread,
};

use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_ENCRYPTED, FILE_ATTRIBUTE_SPARSE_FILE,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

use super::{unsafe_file_attributes, ObjectKind, WindowsCommitError, WindowsWorkBuddyStorage};

fn make_junction(link: &Path, target: &Path) {
    let status = Command::new("cmd.exe")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(Stdio::null())
        .status()
        .expect("cmd.exe must be available for the native junction test");
    assert!(status.success(), "directory junction creation failed");
}

fn assert_no_temp_leaves(directory: &Path) {
    if !directory.is_dir() {
        return;
    }
    let names = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(
        names.iter().all(|name| !name.contains(".tmp.")),
        "temporary WorkBuddy leaves must not remain: {names:?}"
    );
}

#[test]
fn subscription_restore_removes_first_publication_by_handle() {
    let home = tempfile::tempdir().unwrap();
    let storage = WindowsWorkBuddyStorage::open(home.path(), true).unwrap();
    let mut snapshot = storage.snapshot_models().unwrap();
    storage.commit(&mut snapshot, b"publication").unwrap();
    drop(snapshot);
    storage
        .restore_subscription(None, None, b"publication")
        .unwrap();
    assert_eq!(storage.read_models().unwrap(), None);
    assert_eq!(storage.read_backup().unwrap(), None);
    assert_no_temp_leaves(&home.path().join(".workbuddy"));
}

#[test]
fn subscription_restore_preserves_exact_preimage_and_old_backup() {
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join(".workbuddy");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("models.json"), b"original").unwrap();
    fs::write(directory.join("models.json.backup"), b"older backup").unwrap();
    let storage = WindowsWorkBuddyStorage::open(home.path(), false).unwrap();
    let mut snapshot = storage.snapshot_models().unwrap();
    storage.commit(&mut snapshot, b"publication").unwrap();
    drop(snapshot);
    storage
        .restore_subscription(Some(b"original"), Some(b"older backup"), b"publication")
        .unwrap();
    assert_eq!(
        storage.read_models().unwrap().as_deref(),
        Some(b"original".as_slice())
    );
    assert_eq!(
        storage.read_backup().unwrap().as_deref(),
        Some(b"older backup".as_slice())
    );
    assert_no_temp_leaves(&directory);
}

#[test]
fn restore_rejects_a_different_held_leaf_with_identical_bytes() {
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join(".workbuddy");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join(super::MODELS_FILE_NAME), b"same").unwrap();
    fs::write(directory.join(super::BACKUP_FILE_NAME), b"same").unwrap();
    let storage = WindowsWorkBuddyStorage::open(home.path(), false).unwrap();
    let held = storage
        .open_leaf(super::BACKUP_FILE_NAME, super::LeafAccess::Restore)
        .unwrap()
        .unwrap();
    for bytes in [Some(b"preimage".as_slice()), None] {
        assert!(storage
            .restore_held(super::MODELS_FILE_NAME, Some(&held), bytes)
            .is_err());
    }
    drop(held);
    assert_eq!(
        storage.read_models().unwrap().as_deref(),
        Some(&b"same"[..])
    );
    assert_eq!(
        storage.read_backup().unwrap().as_deref(),
        Some(&b"same"[..])
    );
    assert_no_temp_leaves(&directory);
}

#[test]
fn subscription_restore_rejects_external_bytes_and_no_delete_share() {
    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join(".workbuddy");
    fs::create_dir(&directory).unwrap();
    let primary = directory.join("models.json");
    fs::write(&primary, b"external").unwrap();
    let storage = WindowsWorkBuddyStorage::open(home.path(), false).unwrap();
    assert!(storage
        .restore_subscription(None, None, b"publication")
        .is_err());
    assert_eq!(fs::read(&primary).unwrap(), b"external");
    fs::write(&primary, b"publication").unwrap();
    let held = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(&primary)
        .unwrap();
    assert!(storage
        .restore_subscription(None, None, b"publication")
        .is_err());
    assert_eq!(fs::read(&primary).unwrap(), b"publication");
    drop(held);
    assert_no_temp_leaves(&directory);
}

#[test]
fn normal_create_replace_and_backup_use_the_pinned_directory() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("profile");
    fs::create_dir(&home).unwrap();

    let storage = WindowsWorkBuddyStorage::open(&home, true).unwrap();
    let mut missing = storage.snapshot_models().unwrap();
    assert!(missing.bytes().is_none());
    storage.commit(&mut missing, b"first").unwrap();
    drop(storage);

    let storage = WindowsWorkBuddyStorage::open(&home, false).unwrap();
    let mut first = storage.snapshot_models().unwrap();
    assert_eq!(first.bytes(), Some(b"first".as_slice()));
    storage.commit(&mut first, b"second").unwrap();
    drop(storage);
    assert_eq!(
        fs::read(home.join(".workbuddy/models.json")).unwrap(),
        b"second"
    );
    assert_eq!(
        fs::read(home.join(".workbuddy/models.json.backup")).unwrap(),
        b"first"
    );

    // Exercise replacement of both an existing backup and an existing
    // primary while their no-delete handles remain open.
    let storage = WindowsWorkBuddyStorage::open(&home, false).unwrap();
    let mut second = storage.snapshot_models().unwrap();
    storage.commit(&mut second, b"third").unwrap();
    drop(storage);
    assert_eq!(
        fs::read(home.join(".workbuddy/models.json")).unwrap(),
        b"third"
    );
    assert_eq!(
        fs::read(home.join(".workbuddy/models.json.backup")).unwrap(),
        b"second"
    );
    assert_no_temp_leaves(&home.join(".workbuddy"));
}

#[test]
fn snapshot_blocks_writers_but_still_allows_atomic_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("profile");
    let workbuddy = home.join(".workbuddy");
    fs::create_dir_all(&workbuddy).unwrap();
    let models = workbuddy.join("models.json");
    fs::write(&models, b"original").unwrap();

    let storage = WindowsWorkBuddyStorage::open(&home, false).unwrap();
    let mut snapshot = storage.snapshot_models().unwrap();
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .access_mode((FILE_GENERIC_READ | FILE_GENERIC_WRITE).0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0);
    assert!(options.open(&models).is_err());

    storage.commit(&mut snapshot, b"replacement").unwrap();
    assert_eq!(fs::read(&models).unwrap(), b"replacement");
    assert_eq!(
        fs::read(workbuddy.join("models.json.backup")).unwrap(),
        b"original"
    );
    assert_no_temp_leaves(&workbuddy);
}

#[test]
fn credential_file_attributes_that_cannot_be_preserved_are_unsafe() {
    let attributes = unsafe_file_attributes(ObjectKind::RegularFile);
    assert_ne!(attributes & FILE_ATTRIBUTE_ENCRYPTED.0, 0);
    assert_ne!(attributes & FILE_ATTRIBUTE_COMPRESSED.0, 0);
    assert_ne!(attributes & FILE_ATTRIBUTE_SPARSE_FILE.0, 0);
}

#[test]
fn alternate_data_stream_is_rejected_before_backup_or_temp_creation() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("profile");
    let workbuddy = home.join(".workbuddy");
    fs::create_dir_all(&workbuddy).unwrap();
    let models = workbuddy.join("models.json");
    fs::write(&models, b"primary").unwrap();
    let stream = models.as_os_str().to_os_string();
    let mut stream = stream.into_string().unwrap();
    stream.push_str(":secret");
    fs::write(stream, b"hidden").unwrap();

    let storage = WindowsWorkBuddyStorage::open(&home, false).unwrap();
    assert!(storage.snapshot_models().is_err());
    assert_eq!(fs::read(&models).unwrap(), b"primary");
    assert!(!workbuddy.join("models.json.backup").exists());
    assert_no_temp_leaves(&workbuddy);
}

#[test]
fn parent_junction_is_rejected_without_touching_its_target() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("profile");
    let target = temp.path().join("protected-target");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(target.join("sentinel"), b"unchanged").unwrap();
    make_junction(&home.join(".workbuddy"), &target);

    let error = match WindowsWorkBuddyStorage::open(&home, true) {
        Ok(_) => panic!("a parent junction must be rejected"),
        Err(error) => error,
    };
    assert_eq!(
        error.to_string(),
        "WorkBuddy configuration storage is unavailable"
    );
    assert_eq!(fs::read(target.join("sentinel")).unwrap(), b"unchanged");
    assert!(!target.join("models.json").exists());
    assert!(!target.join("models.json.backup").exists());
    assert_no_temp_leaves(&target);
}

#[test]
fn leaf_reparse_points_are_rejected_without_target_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("profile");
    let workbuddy = home.join(".workbuddy");
    let models_target = temp.path().join("models-target");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&workbuddy).unwrap();
    fs::create_dir(&models_target).unwrap();
    fs::write(models_target.join("sentinel"), b"unchanged").unwrap();
    make_junction(&workbuddy.join("models.json"), &models_target);

    let storage = WindowsWorkBuddyStorage::open(&home, false).unwrap();
    let error = storage.read_models().unwrap_err();
    assert_eq!(
        error.to_string(),
        "WorkBuddy configuration storage is unavailable"
    );
    assert_eq!(
        fs::read(models_target.join("sentinel")).unwrap(),
        b"unchanged"
    );
    assert!(!models_target.join("models.json.backup").exists());
    assert_no_temp_leaves(&models_target);
}

#[test]
fn backup_leaf_reparse_fails_before_primary_commit() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("profile");
    let workbuddy = home.join(".workbuddy");
    let backup_target = temp.path().join("backup-target");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&workbuddy).unwrap();
    fs::create_dir(&backup_target).unwrap();
    fs::write(workbuddy.join("models.json"), b"primary").unwrap();
    fs::write(backup_target.join("sentinel"), b"unchanged").unwrap();
    make_junction(&workbuddy.join("models.json.backup"), &backup_target);

    let storage = WindowsWorkBuddyStorage::open(&home, false).unwrap();
    let mut snapshot = storage.snapshot_models().unwrap();
    assert!(matches!(
        storage.commit(&mut snapshot, b"replacement"),
        Err(WindowsCommitError::Backup(_))
    ));
    assert_eq!(fs::read(workbuddy.join("models.json")).unwrap(), b"primary");
    assert_eq!(
        fs::read(backup_target.join("sentinel")).unwrap(),
        b"unchanged"
    );
    assert_no_temp_leaves(&workbuddy);
    assert_no_temp_leaves(&backup_target);
}

#[test]
fn preexisting_same_size_writer_is_rejected_before_backup_or_temp_creation() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("profile");
    let workbuddy = home.join(".workbuddy");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&workbuddy).unwrap();
    let models = workbuddy.join("models.json");
    fs::write(&models, b"AAAA").unwrap();

    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .access_mode((FILE_GENERIC_READ | FILE_GENERIC_WRITE).0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0);
    let mut attacker = options.open(&models).unwrap();
    let ready = Arc::new(Barrier::new(2));
    let write_now = Arc::new(Barrier::new(2));
    let attacker_ready = Arc::clone(&ready);
    let attacker_write = Arc::clone(&write_now);
    let attack = thread::spawn(move || {
        attacker_ready.wait();
        attacker_write.wait();
        attacker.seek(SeekFrom::Start(0)).unwrap();
        attacker.write_all(b"BBBB").unwrap();
        attacker.flush().unwrap();
        attacker.sync_all().unwrap();
    });

    let storage = WindowsWorkBuddyStorage::open(&home, false).unwrap();
    ready.wait();
    assert!(storage.snapshot_models().is_err());
    write_now.wait();
    attack.join().unwrap();
    assert_eq!(fs::read(&models).unwrap(), b"BBBB");
    assert!(!workbuddy.join("models.json.backup").exists());
    assert_no_temp_leaves(&workbuddy);
}

#[test]
fn pinned_directory_denies_namespace_swap_and_keeps_the_primary_transactional() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("profile");
    let workbuddy = home.join(".workbuddy");
    let moved = home.join(".workbuddy-moved");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&workbuddy).unwrap();
    fs::write(workbuddy.join("models.json"), b"primary").unwrap();

    let storage = WindowsWorkBuddyStorage::open(&home, false).unwrap();
    assert!(
        fs::rename(&workbuddy, &moved).is_err(),
        "a pinned directory must not remain renameable"
    );

    let mut snapshot = storage.snapshot_models().unwrap();
    storage.commit(&mut snapshot, b"replacement").unwrap();
    assert_eq!(
        fs::read(workbuddy.join("models.json")).unwrap(),
        b"replacement"
    );
    assert_eq!(
        fs::read(workbuddy.join("models.json.backup")).unwrap(),
        b"primary"
    );
    assert!(!moved.exists());
    assert_no_temp_leaves(&workbuddy);
}
