//! One rolling preimage below every managed JSON/text/auth writer.
//!
//! The sidecar is written before the primary and contains only local recovery
//! control data. Its hashes never cross IPC. Checked compensation detects stale
//! ownership but provides no cross-process or file/database transaction.

mod rotating_auth;
pub(crate) use rotating_auth::try_replace_rotating_auth;

use std::fs;
#[cfg(target_os = "windows")]
use std::fs::OpenOptions;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::{cell::RefCell, collections::HashMap, marker::PhantomData, rc::Rc};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{rolling_backup_path, Identity, Parent};
use crate::error::AppError;

const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RECORD_BYTES: u64 = 4096;
static WRITER: Mutex<()> = Mutex::new(());

thread_local! {
    static OPERATION: RefCell<Option<HashMap<PathBuf, String>>> = const { RefCell::new(None) };
    static RESTORE_EXPECTED: RefCell<Option<HashMap<PathBuf, Option<String>>>> = const { RefCell::new(None) };
}

// An approval can narrow an existing writer to one reviewed input. Other
// files still use their own verification and recovery rules. Unlike restore,
// this scope also binds the live transaction engine's initial plan and replan.
thread_local! {
    static REVIEWED: RefCell<Option<(PathBuf, Option<String>)>> = const { RefCell::new(None) };
}
pub(crate) struct ReviewedFileScope(PhantomData<Rc<()>>);
impl Drop for ReviewedFileScope {
    fn drop(&mut self) {
        REVIEWED.with(|slot| *slot.borrow_mut() = None);
    }
}
pub(crate) fn pin_reviewed_file(
    path: &Path,
    expected: Option<String>,
) -> Result<ReviewedFileScope, AppError> {
    let key = canonical_file_key(path)?;
    let bytes = Zeroizing::new(read_user_file(path)?);
    if digest(bytes.as_deref()) != expected {
        return Err(failure("config_external_change"));
    }
    REVIEWED.with(|slot| {
        let mut pinned = slot.borrow_mut();
        if pinned.is_some() {
            return Err(failure("config_review_already_active"));
        }
        *pinned = Some((key, expected));
        Ok(ReviewedFileScope(PhantomData))
    })
}
pub(crate) fn is_reviewed_file(path: &Path) -> bool {
    let key = canonical_file_key(path).ok();
    REVIEWED.with(|slot| {
        slot.borrow().as_ref().is_some_and(|(file, _)| {
            file == path || key.as_deref().is_some_and(|resolved| file == resolved)
        })
    })
}
pub(crate) fn verify_reviewed_input(path: &Path, actual: Option<&str>) -> Result<(), AppError> {
    let key = canonical_file_key(path).ok();
    REVIEWED.with(|slot| {
        if let Some((file, expected)) = slot.borrow().as_ref() {
            if (file == path || key.as_deref().is_some_and(|resolved| file == resolved))
                && expected.as_deref() != actual
            {
                return Err(failure("config_external_change"));
            }
        }
        Ok(())
    })
}

/// Restrict existing synchronous format writers to a domain-verified set of
/// files/postimages. This adds no write authority: every actual write checks
/// under WRITER, including later internal writes. Never cross an await.
pub(crate) struct FileRestoreScope(PhantomData<Rc<()>>);

impl FileRestoreScope {
    /// Last image confirmed by the writer, including an admitted missing file.
    pub(crate) fn expected_hash(&self, path: &Path) -> Option<Option<String>> {
        let key = canonical_file_key(path).ok();
        RESTORE_EXPECTED.with(|state| {
            let borrow = state.borrow();
            let map = borrow.as_ref()?;
            if let Some(resolved) = key.as_ref() {
                if let Some(found) = map.get(resolved) {
                    return Some(found.clone());
                }
            }
            map.get(path).cloned()
        })
    }
}

pub(crate) fn file_restore_scope(
    expected: Vec<(PathBuf, Option<String>)>,
) -> Result<FileRestoreScope, AppError> {
    let mut normalized = HashMap::with_capacity(expected.len());
    for (path, hash) in expected {
        normalized.insert(canonical_file_key(&path)?, hash);
    }
    RESTORE_EXPECTED.with(|state| {
        let mut state = state.borrow_mut();
        if state.is_some() {
            return Err(failure("config_restore_already_active"));
        }
        *state = Some(normalized);
        Ok(FileRestoreScope(PhantomData))
    })
}

impl Drop for FileRestoreScope {
    fn drop(&mut self) {
        RESTORE_EXPECTED.with(|state| *state.borrow_mut() = None);
    }
}

/// Synchronous domain writers may touch one config several times (for example
/// source selection followed by MCP reconciliation). Keep the operation's
/// first preimage, not the last internal intermediate file. This guard adds no
/// write authority and must never cross an await/thread boundary.
pub(crate) struct FileMutationScope {
    owner: bool,
    not_send: PhantomData<Rc<()>>,
}

pub(crate) fn file_mutation_scope() -> FileMutationScope {
    let owner = OPERATION.with(|operation| {
        let mut operation = operation.borrow_mut();
        if operation.is_some() {
            false
        } else {
            *operation = Some(HashMap::new());
            true
        }
    });
    FileMutationScope {
        owner,
        not_send: PhantomData,
    }
}

impl Drop for FileMutationScope {
    fn drop(&mut self) {
        if self.owner {
            OPERATION.with(|operation| *operation.borrow_mut() = None);
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryRecord {
    version: u8,
    receipt_id: String,
    path_sha256: String,
    preimage_sha256: Option<String>,
    postimage_sha256: Option<String>,
}

/// Native receipt for guarded internal compensation.
pub(crate) struct FileRecovery {
    pub receipt_id: String,
    #[cfg(test)]
    pub had_file: bool,
    pub can_restore: bool,
}

/// Historical writer evidence, read without granting a new file mutation.
pub(crate) struct VerifiedFileRecovery {
    pub preimage: Option<Vec<u8>>,
    pub postimage_sha256: Option<String>,
}

fn failure(code: &'static str) -> AppError {
    AppError::Config(code.to_string())
}

fn record_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".fyagent.undo.json");
    path.with_file_name(name)
}

fn path_digest(path: &Path) -> String {
    format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()))
}

pub(super) fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

pub(super) fn validate_file_leaf(path: &Path) -> Result<(), AppError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_file() || is_link(&metadata) {
                return Err(failure("config_file_not_regular"));
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(AppError::io(path, error)),
    }
}

fn canonical_file_key(path: &Path) -> Result<PathBuf, AppError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(failure("config_file_path_invalid"));
    }
    let directory = path
        .parent()
        .ok_or_else(|| failure("config_file_path_invalid"))?;
    let name = path
        .file_name()
        .ok_or_else(|| failure("config_file_path_invalid"))?;
    Ok(super::resolved_parent(directory)?.join(name))
}

/// Inspect the lexical path before opening it. For ordinary config paths the
/// frozen user home is the trusted root. Overrides can be outside that home.
pub(crate) fn validate_user_file_path(path: &Path) -> Result<(), AppError> {
    let resolved = canonical_file_key(path)?;
    validate_file_leaf(&resolved)
}

pub(crate) fn read_user_file(path: &Path) -> Result<Option<Vec<u8>>, AppError> {
    read_file(path, MAX_FILE_BYTES)
}

pub(crate) fn read_file(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, AppError> {
    validate_user_file_path(path)?;
    let directory = path
        .parent()
        .ok_or_else(|| failure("config_file_path_invalid"))?;
    let parent = match super::Parent::open(directory, false) {
        Ok(parent) => parent,
        Err(AppError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None)
        }
        Err(error) => return Err(error),
    };
    read_at(&parent, path, limit)
}

pub(super) fn read_at(
    parent: &Parent,
    path: &Path,
    limit: u64,
) -> Result<Option<Vec<u8>>, AppError> {
    let directory = path
        .parent()
        .ok_or_else(|| failure("config_file_path_invalid"))?;
    parent.verify(directory)?;
    let Some(identity) = parent.identity(path)? else {
        return Ok(None);
    };
    #[cfg(target_os = "macos")]
    let file = {
        use rustix::fs::{openat, Mode, OFlags};
        fs::File::from(
            openat(
                &parent.handle,
                path.file_name()
                    .ok_or_else(|| failure("config_file_path_invalid"))?,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| AppError::io(path, e.into()))?,
        )
    };
    #[cfg(target_os = "windows")]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(
                parent
                    .resolved
                    .join(path.file_name().ok_or_else(super::invalid_path)?),
            )
            .map_err(|e| AppError::io(path, e))?
    };
    if super::Identity::of(&file).map_err(|e| AppError::io(path, e))? != identity {
        return Err(failure("config_external_change"));
    }
    parent.verify(directory)?;
    let metadata = file.metadata().map_err(|error| AppError::io(path, error))?;
    if !metadata.is_file() || is_link(&metadata) || metadata.len() > limit {
        return Err(failure("config_file_size_or_type_invalid"));
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| AppError::io(path, error))?;
    if bytes.len() as u64 > limit {
        return Err(failure("config_file_size_or_type_invalid"));
    }
    Ok(Some(std::mem::take(&mut *bytes)))
}

pub(super) fn digest(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(|bytes| format!("{:x}", Sha256::digest(bytes)))
}

#[cfg(test)]
thread_local! {
    static BEFORE_PUBLICATION: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}
#[cfg(test)]
pub(super) fn edit_before_publication(path: &Path) {
    BEFORE_PUBLICATION.with(|slot| {
        if slot.borrow().as_deref() == Some(path) {
            slot.take();
            fs::write(path, b"editor").unwrap();
        }
    });
}

fn replace(path: &Path, bytes: Option<&[u8]>, private: bool) -> Result<(), AppError> {
    let directory = path.parent().ok_or_else(super::invalid_path)?;
    let parent = Parent::open(directory, bytes.is_some())?;
    let original = parent.identity(path)?;
    let before = Zeroizing::new(read_at(&parent, path, MAX_FILE_BYTES)?);
    replace_owned(
        path,
        bytes,
        private,
        &parent,
        original,
        digest(before.as_deref()),
    )
}

fn replace_owned(
    path: &Path,
    bytes: Option<&[u8]>,
    private: bool,
    parent: &Parent,
    original: Option<Identity>,
    expected: Option<String>,
) -> Result<(), AppError> {
    if let Some(data) = bytes {
        let captured = Parent {
            resolved: parent.resolved.clone(),
            handle: parent
                .handle
                .try_clone()
                .map_err(|e| AppError::io(path, e))?,
        };
        let staged = super::stage_at(path, data, private, captured, original, expected)?;
        return staged.publish().inspect_err(|_| staged.cleanup());
    }
    #[cfg(test)]
    edit_before_publication(path);
    parent.verify(path.parent().ok_or_else(super::invalid_path)?)?;
    if digest(Zeroizing::new(read_at(parent, path, MAX_FILE_BYTES)?).as_deref()) != expected
        || parent.identity(path)? != original
    {
        return Err(failure("config_external_change"));
    }
    if let Some(identity) = original {
        parent.remove_checked(path, identity)?;
    }
    Ok(())
}

pub(super) fn write(path: &Path, bytes: Option<&[u8]>, private: bool) -> Result<(), AppError> {
    write_with(path, bytes, |path, bytes, parent, original, hash| {
        replace_owned(path, bytes, private, parent, original, hash)
    })
}

pub(super) fn write_with(
    path: &Path,
    bytes: Option<&[u8]>,
    apply: impl FnOnce(
        &Path,
        Option<&[u8]>,
        &Parent,
        Option<Identity>,
        Option<String>,
    ) -> Result<(), AppError>,
) -> Result<(), AppError> {
    let _guard = WRITER
        .lock()
        .map_err(|_| failure("config_writer_unavailable"))?;
    if bytes.is_some_and(|bytes| bytes.len() as u64 > MAX_FILE_BYTES) {
        return Err(failure("config_file_size_or_type_invalid"));
    }
    let key = canonical_file_key(path)?;
    validate_file_leaf(&key)?;
    RESTORE_EXPECTED.with(|state| {
        if let Some(expected) = state.borrow().as_ref() {
            if !expected.contains_key(&key) {
                return Err(failure("config_external_change"));
            }
        }
        Ok(())
    })?;
    let directory = path
        .parent()
        .ok_or_else(|| failure("config_file_path_invalid"))?;
    let parent = super::Parent::open(directory, bytes.is_some());
    let parent = match parent {
        Ok(parent) => parent,
        Err(AppError::Io { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound && bytes.is_none() =>
        {
            if is_reviewed_file(&key) {
                verify_reviewed_input(&key, None)?;
            }
            RESTORE_EXPECTED.with(|state| {
                if let Some(expected) = state.borrow().as_ref() {
                    if expected.get(&key) != Some(&None) {
                        return Err(failure("config_external_change"));
                    }
                }
                Ok(())
            })?;
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let original = parent.identity(path)?;
    let before = Zeroizing::new(read_at(&parent, path, MAX_FILE_BYTES)?);
    if is_reviewed_file(&key) {
        verify_reviewed_input(&key, digest(before.as_deref()).as_deref())?;
    }
    RESTORE_EXPECTED.with(|state| {
        if let Some(expected) = state.borrow().as_ref() {
            if expected.get(&key) != Some(&digest(before.as_deref())) {
                return Err(failure("config_external_change"));
            }
        }
        Ok(())
    })?;
    if before.as_deref() == bytes {
        return Ok(()); // Preserve the last useful undo, including on repeated saves.
    }
    let backup = rolling_backup_path(path);
    let marker = record_path(path);
    validate_file_leaf(&rolling_backup_path(&key))?;
    validate_file_leaf(&record_path(&key))?;
    let old_backup = Zeroizing::new(read_at(&parent, &backup, MAX_FILE_BYTES)?);
    let old_marker = read_at(&parent, &marker, MAX_RECORD_BYTES)?;
    let restore_history = || -> Result<(), AppError> {
        parent.verify(directory)?;
        replace(&backup, old_backup.as_deref(), true)?;
        replace(&marker, old_marker.as_deref(), true)
    };
    let previous_receipt = OPERATION.with(|operation| {
        operation
            .borrow()
            .as_ref()
            .and_then(|paths| paths.get(&key).or_else(|| paths.get(path)).cloned())
    });
    let continuation = previous_receipt
        .map(|receipt| -> Result<RecoveryRecord, AppError> {
            let record = read_record(path)?.ok_or_else(|| failure("config_recovery_missing"))?;
            if record.receipt_id != receipt
                || record.postimage_sha256 != digest(before.as_deref())
                || record.preimage_sha256 != digest(old_backup.as_deref())
            {
                return Err(failure("config_external_change"));
            }
            Ok(record)
        })
        .transpose()?;
    let keeps_preimage = continuation.is_some();
    let mut record = continuation.unwrap_or_else(|| RecoveryRecord {
        version: 1,
        receipt_id: uuid::Uuid::new_v4().to_string(),
        path_sha256: path_digest(&key),
        preimage_sha256: digest(before.as_deref()),
        postimage_sha256: digest(bytes),
    });
    record.postimage_sha256 = digest(bytes);
    let encoded = serde_json::to_vec(&record).map_err(|_| failure("config_recovery_invalid"))?;
    parent.verify(directory)?;
    // Every prerequisite is durable before the first primary-file mutation.
    if let Err(error) = (if keeps_preimage {
        Ok(())
    } else {
        replace(&backup, before.as_deref(), true)
    })
    .and_then(|()| replace(&marker, Some(&encoded), true))
    {
        restore_history()?;
        return Err(error);
    }
    parent.verify(directory)?;
    if parent.identity(path)? != original
        || Zeroizing::new(read_at(&parent, path, MAX_FILE_BYTES)?).as_deref() != before.as_deref()
    {
        restore_history()?;
        return Err(failure("config_external_change"));
    }
    let result = apply(path, bytes, &parent, original, digest(before.as_deref()));
    if parent.verify(directory).is_err() {
        return Err(failure("config_recovery_required"));
    }
    let after = read_at(&parent, path, MAX_FILE_BYTES).map(Zeroizing::new);
    if result.is_ok() && after.as_ref().is_ok_and(|after| after.as_deref() == bytes) {
        REVIEWED.with(|slot| {
            if let Some((file, expected)) = slot.borrow_mut().as_mut() {
                if file == &key || file == path {
                    *expected = digest(bytes);
                }
            }
        });
        RESTORE_EXPECTED.with(|state| {
            if let Some(expected) = state.borrow_mut().as_mut() {
                expected.insert(key.clone(), digest(bytes));
            }
        });
        OPERATION.with(|operation| {
            if let Some(paths) = operation.borrow_mut().as_mut() {
                paths.insert(key, record.receipt_id);
            }
        });
        return Ok(());
    }

    // A replace may have completed before a durability/readback error. Roll it
    // back only if the file still contains our postimage, never an external edit.
    match after {
        Ok(after) if after.as_deref() == bytes => {
            let current_id = parent
                .identity(path)
                .map_err(|_| failure("config_recovery_required"))?;
            replace_owned(
                path,
                before.as_deref(),
                false,
                &parent,
                current_id,
                digest(bytes),
            )
            .map_err(|_| failure("config_recovery_required"))?;
            let restored = read_at(&parent, path, MAX_FILE_BYTES)
                .map(Zeroizing::new)
                .map_err(|_| failure("config_recovery_required"))?;
            if restored.as_deref() != before.as_deref() {
                return Err(failure("config_recovery_required"));
            }
            restore_history().map_err(|_| failure("config_recovery_required"))?;
        }
        Ok(after) if after.as_deref() == before.as_deref() => restore_history()?,
        _ => return Err(failure("config_recovery_required")),
    }
    result.and(Err(failure("config_write_readback_failed")))
}

fn read_record(path: &Path) -> Result<Option<RecoveryRecord>, AppError> {
    let key = canonical_file_key(path)?;
    let Some(bytes) = read_file(&record_path(path), MAX_RECORD_BYTES)? else {
        return Ok(None);
    };
    let record: RecoveryRecord =
        serde_json::from_slice(&bytes).map_err(|_| failure("config_recovery_invalid"))?;
    let uuid = uuid::Uuid::parse_str(&record.receipt_id)
        .map_err(|_| failure("config_recovery_invalid"))?;
    let valid_hash = |hash: &Option<String>| {
        hash.as_ref().is_none_or(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
    };
    if record.version != 1
        || (record.path_sha256 != path_digest(&key) && record.path_sha256 != path_digest(path))
        || uuid.get_version() != Some(uuid::Version::Random)
        || uuid.to_string() != record.receipt_id
        || !valid_hash(&record.preimage_sha256)
        || !valid_hash(&record.postimage_sha256)
    {
        return Err(failure("config_recovery_invalid"));
    }
    Ok(Some(record))
}

pub(crate) fn file_recovery(path: &Path) -> Result<Option<FileRecovery>, AppError> {
    let _guard = WRITER
        .lock()
        .map_err(|_| failure("config_writer_unavailable"))?;
    let Some(record) = read_record(path)? else {
        return Ok(None);
    };
    let current = read_file(path, MAX_FILE_BYTES)?;
    let backup = read_file(&rolling_backup_path(path), MAX_FILE_BYTES)?;
    Ok(Some(FileRecovery {
        receipt_id: record.receipt_id,
        #[cfg(test)]
        had_file: record.preimage_sha256.is_some(),
        can_restore: digest(current.as_deref()) == record.postimage_sha256
            && digest(backup.as_deref()) == record.preimage_sha256,
    }))
}

pub(crate) fn verified_file_recovery(
    path: &Path,
) -> Result<Option<VerifiedFileRecovery>, AppError> {
    let _guard = WRITER
        .lock()
        .map_err(|_| failure("config_writer_unavailable"))?;
    let Some(record) = read_record(path)? else {
        return Ok(None);
    };
    let current = read_file(path, MAX_FILE_BYTES)?;
    let preimage = read_file(&rolling_backup_path(path), MAX_FILE_BYTES)?;
    if digest(current.as_deref()) != record.postimage_sha256
        || digest(preimage.as_deref()) != record.preimage_sha256
    {
        return Err(failure("config_external_change"));
    }
    Ok(Some(VerifiedFileRecovery {
        preimage,
        postimage_sha256: record.postimage_sha256,
    }))
}

/// The postimage published by this synchronous operation, never a fresh sample
/// of potentially externally edited contents. The outer Option distinguishes
/// an untouched path from an intentional deletion.
pub(crate) fn file_mutation_expected_hash(path: &Path) -> Result<Option<Option<String>>, AppError> {
    let key = canonical_file_key(path)?;
    let receipt = OPERATION.with(|operation| {
        operation
            .borrow()
            .as_ref()
            .and_then(|paths| paths.get(&key).or_else(|| paths.get(path)).cloned())
    });
    let Some(receipt) = receipt else {
        return Ok(None);
    };
    let _guard = WRITER
        .lock()
        .map_err(|_| failure("config_writer_unavailable"))?;
    let record = read_record(path)?.ok_or_else(|| failure("config_recovery_missing"))?;
    if record.receipt_id != receipt {
        return Err(failure("config_recovery_stale"));
    }
    Ok(Some(record.postimage_sha256))
}

pub(crate) fn restore_file_recovery(path: &Path, receipt_id: &str) -> Result<(), AppError> {
    let _guard = WRITER
        .lock()
        .map_err(|_| failure("config_writer_unavailable"))?;
    let record = read_record(path)?.ok_or_else(|| failure("config_recovery_missing"))?;
    if record.receipt_id != receipt_id {
        return Err(failure("config_recovery_stale"));
    }
    let parent = Parent::open(path.parent().ok_or_else(super::invalid_path)?, false)?;
    let identity = parent.identity(path)?;
    let current = Zeroizing::new(read_at(&parent, path, MAX_FILE_BYTES)?);
    let current_hash = digest(current.as_deref());
    let backup = Zeroizing::new(read_at(
        &parent,
        &rolling_backup_path(path),
        MAX_FILE_BYTES,
    )?);
    if digest(backup.as_deref()) != record.preimage_sha256 {
        return Err(failure("config_recovery_invalid"));
    }
    if current_hash != record.postimage_sha256 && current_hash != record.preimage_sha256 {
        return Err(failure("config_external_change"));
    }
    // Also converges a crash after restoration but before marker removal.
    if current_hash != record.preimage_sha256 {
        replace_owned(
            path,
            backup.as_deref(),
            false,
            &parent,
            identity,
            current_hash,
        )?;
    }
    if digest(read_file(path, MAX_FILE_BYTES)?.as_deref()) != record.preimage_sha256 {
        return Err(failure("config_recovery_required"));
    }
    replace(&record_path(path), None, true)
}

pub(super) fn restore_preimage(path: &Path, bytes: Option<&[u8]>) -> Result<(), AppError> {
    let _guard = WRITER
        .lock()
        .map_err(|_| failure("config_writer_unavailable"))?;
    validate_user_file_path(path)?;
    match replace(path, bytes, false) {
        Err(AppError::Io { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound && bytes.is_none() =>
        {
            Ok(())
        }
        result => result,
    }
}

// Checked synchronous compensation only; external processes do not share WRITER.
pub(crate) fn restore_file_preimage_if_owned(
    path: &Path,
    bytes: Option<&[u8]>,
    expected_hash: Option<&str>,
) -> Result<(), AppError> {
    let _guard = WRITER
        .lock()
        .map_err(|_| failure("config_writer_unavailable"))?;
    validate_user_file_path(path)?;
    let parent = match Parent::open(
        path.parent().ok_or_else(super::invalid_path)?,
        bytes.is_some(),
    ) {
        Ok(parent) => parent,
        Err(AppError::Io { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound
                && bytes.is_none()
                && expected_hash.is_none() =>
        {
            return Ok(())
        }
        Err(err) => return Err(err),
    };
    let identity = parent.identity(path)?;
    let current = Zeroizing::new(read_at(&parent, path, MAX_FILE_BYTES)?);
    if current.as_deref() == bytes {
        return Ok(());
    }
    if digest(current.as_deref()).as_deref() != expected_hash {
        return Err(failure("config_external_change"));
    }
    replace_owned(
        path,
        bytes,
        false,
        &parent,
        identity,
        expected_hash.map(str::to_owned),
    )?;
    if read_at(&parent, path, MAX_FILE_BYTES)?.as_deref() != bytes {
        return Err(failure("config_recovery_required"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_late_edit_survives(next: Option<&[u8]>) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.json");
        fs::write(&path, b"ours!!").unwrap();
        BEFORE_PUBLICATION.with(|slot| slot.replace(Some(path.clone())));
        let result =
            restore_file_preimage_if_owned(&path, next, digest(Some(b"ours!!")).as_deref());
        assert_eq!(fs::read(&path).ok().as_deref(), Some(b"editor".as_slice()));
        assert!(result.is_err());
    }

    #[test]
    fn late_edit_during_rollback_rename() {
        assert_late_edit_survives(Some(b"before"));
    }

    #[test]
    fn late_edit_during_rollback_delete() {
        assert_late_edit_survives(None);
    }

    #[test]
    fn restore_scope_rechecks_external_edits_and_rejects_unplanned_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let auth = dir.path().join("auth.json");
        write(&path, Some(b"proxy"), false).unwrap();
        let before = fs::read(record_path(&path)).unwrap();
        let _scope = file_restore_scope(vec![(path.clone(), digest(Some(b"proxy")))]).unwrap();
        assert!(write(&auth, Some(b"must not write login"), false).is_err());
        assert!(!auth.exists());
        fs::write(&path, b"external edit").unwrap();
        assert!(write(&path, Some(b"restored"), false).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"external edit");
        assert_eq!(fs::read(record_path(&path)).unwrap(), before);
    }

    #[test]
    fn restore_scope_tracks_internal_writes_without_reentry_or_lock_recursion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, b"proxy").unwrap();
        {
            let _restore =
                file_restore_scope(vec![(path.clone(), digest(Some(b"proxy")))]).unwrap();
            let _operation = file_mutation_scope();
            assert!(file_restore_scope(vec![]).is_err());
            write(&path, Some(b"source"), false).unwrap();
            write(&path, Some(b"source and mcp"), false).unwrap();
            assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"proxy");
        }
        write(&path, Some(b"next normal save"), false).unwrap();
    }

    #[test]
    fn restore_scope_keeps_prior_completed_file_when_later_file_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("catalog.json");
        let second = dir.path().join("config.toml");
        fs::write(&first, b"projected catalog").unwrap();
        fs::write(&second, b"projected config").unwrap();
        let _restore = file_restore_scope(vec![
            (first.clone(), digest(Some(b"projected catalog"))),
            (second.clone(), digest(Some(b"projected config"))),
        ])
        .unwrap();
        write(&first, Some(b"original catalog"), false).unwrap();
        fs::write(&second, b"external config").unwrap();
        assert!(write(&second, Some(b"original config"), false).is_err());
        assert_eq!(fs::read(first).unwrap(), b"original catalog");
        assert_eq!(fs::read(second).unwrap(), b"external config");
    }

    #[test]
    fn subscription_compensation_rechecks_postimage_at_the_writer_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"original").unwrap();
        let _scope = file_mutation_scope();
        write(&path, Some(b"managed"), false).unwrap();
        let expected = file_mutation_expected_hash(&path).unwrap().unwrap();
        fs::write(&path, b"external after admission").unwrap();
        assert!(
            restore_file_preimage_if_owned(&path, Some(b"original"), expected.as_deref()).is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"external after admission");
    }

    #[test]
    fn one_operation_retains_the_first_preimage_across_internal_rewrites() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, b"original").unwrap();
        {
            let _scope = file_mutation_scope();
            write(&path, Some(b"source updated"), false).unwrap();
            let first = file_recovery(&path).unwrap().unwrap();
            let _nested = file_mutation_scope();
            write(&path, Some(b"source and mcp updated"), false).unwrap();
            let final_receipt = file_recovery(&path).unwrap().unwrap();
            assert_eq!(first.receipt_id, final_receipt.receipt_id);
            assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"original");
            restore_file_recovery(&path, &final_receipt.receipt_id).unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"original");
        }
        write(&path, Some(b"next operation"), false).unwrap();
        assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"original");
    }

    #[test]
    fn operation_returning_to_original_state_remains_recoverable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, b"original").unwrap();
        let _scope = file_mutation_scope();
        write(&path, Some(b"intermediate"), false).unwrap();
        write(&path, Some(b"original"), false).unwrap();
        let receipt = file_recovery(&path).unwrap().unwrap();
        assert!(receipt.can_restore);
        restore_file_recovery(&path, &receipt.receipt_id).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"original");
    }

    #[test]
    fn backup_is_exact_single_rolling_preimage_and_undo_survives_reread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, b"# keep comments\r\nmodel = 'old'\r\n").unwrap();
        let old = fs::read(&path).unwrap();
        write(&path, Some(b"new"), false).unwrap();
        assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), old);
        let receipt = file_recovery(&path).unwrap().unwrap();
        assert!(receipt.had_file && receipt.can_restore);
        restore_file_recovery(&path, &receipt.receipt_id).unwrap();
        assert_eq!(fs::read(&path).unwrap(), old);
        assert!(file_recovery(&path).unwrap().is_none());
    }

    #[test]
    fn first_creation_undo_removes_file_without_fabricating_empty_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        write(&path, Some(b"{}"), true).unwrap();
        let receipt = file_recovery(&path).unwrap().unwrap();
        assert!(!receipt.had_file);
        assert!(!rolling_backup_path(&path).exists());
        restore_file_recovery(&path, &receipt.receipt_id).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn no_op_does_not_rotate_useful_backup_or_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"old").unwrap();
        write(&path, Some(b"new"), false).unwrap();
        let marker = fs::read(record_path(&path)).unwrap();
        write(&path, Some(b"new"), false).unwrap();
        assert_eq!(fs::read(record_path(&path)).unwrap(), marker);
        assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"old");
    }

    #[test]
    fn backup_failure_preserves_primary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"old").unwrap();
        fs::create_dir(rolling_backup_path(&path)).unwrap();
        assert!(write(&path, Some(b"new"), false).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert!(!record_path(&path).exists());
    }

    #[test]
    fn failed_primary_write_restores_previous_recovery_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"original").unwrap();
        write(&path, Some(b"first"), false).unwrap();
        let marker = fs::read(record_path(&path)).unwrap();
        let result = write_with(&path, Some(b"second"), |_, _, _, _, _| {
            Err(failure("injected"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"first");
        assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"original");
        assert_eq!(fs::read(record_path(&path)).unwrap(), marker);
    }

    #[test]
    fn late_write_failure_compensates_but_external_edit_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"original").unwrap();
        let result = write_with(&path, Some(b"new"), |path, bytes, _, _, _| {
            replace(path, bytes, false)?;
            Err(failure("late_failure"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        let result = write_with(&path, Some(b"new"), |path, _, _, _, _| {
            fs::write(path, b"external").unwrap();
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"external");
        assert_eq!(fs::read(rolling_backup_path(&path)).unwrap(), b"original");
    }

    #[test]
    fn undo_rejects_external_edit_corrupt_backup_and_stale_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        fs::write(&path, b"old").unwrap();
        write(&path, Some(b"new"), true).unwrap();
        let receipt = file_recovery(&path).unwrap().unwrap();
        assert!(restore_file_recovery(&path, &uuid::Uuid::new_v4().to_string()).is_err());
        fs::write(&path, b"external").unwrap();
        assert!(!file_recovery(&path).unwrap().unwrap().can_restore);
        assert!(restore_file_recovery(&path, &receipt.receipt_id).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"external");
        fs::write(&path, b"new").unwrap();
        fs::write(rolling_backup_path(&path), b"tampered").unwrap();
        assert!(restore_file_recovery(&path, &receipt.receipt_id).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn deletion_is_recoverable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"old").unwrap();
        write(&path, None, false).unwrap();
        assert!(!path.exists());
        let receipt = file_recovery(&path).unwrap().unwrap();
        restore_file_recovery(&path, &receipt.receipt_id).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"old");
    }

    #[test]
    fn copied_receipt_does_not_authorize_a_different_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("first.json");
        let target = dir.path().join("second.json");
        fs::write(&source, b"old").unwrap();
        write(&source, Some(b"new"), true).unwrap();
        let receipt = file_recovery(&source).unwrap().unwrap();
        fs::write(&target, b"new").unwrap();
        fs::copy(rolling_backup_path(&source), rolling_backup_path(&target)).unwrap();
        fs::copy(record_path(&source), record_path(&target)).unwrap();
        assert!(restore_file_recovery(&target, &receipt.receipt_id).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"new");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn secrets_are_private_and_symlink_backups_are_rejected() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        write(&path, Some(b"new"), true).unwrap();
        for file in [&path, &rolling_backup_path(&path), &record_path(&path)] {
            assert_eq!(
                fs::metadata(file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        fs::remove_file(rolling_backup_path(&path)).unwrap();
        let unrelated = dir.path().join("unrelated");
        fs::write(&unrelated, b"do not touch").unwrap();
        symlink(&unrelated, rolling_backup_path(&path)).unwrap();
        assert!(write(&path, Some(b"next"), true).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read(unrelated).unwrap(), b"do not touch");
    }
    #[cfg(unix)]
    #[test]
    fn trusted_parent_alias_allows_regular_managed_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("managed");
        fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, root.join("alias")).unwrap();
        let file = root.join("alias").join("config.json");
        fs::write(&file, b"original").unwrap();
        assert_eq!(
            read_user_file(&file).unwrap().as_deref(),
            Some(b"original".as_slice())
        );
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn trusted_parent_alias_shares_receipts_and_guards() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = root.join("managed");
        fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, root.join("alias")).unwrap();
        let via_alias = root.join("alias").join("config.json");
        let via_target = target.join("config.json");
        fs::write(&via_alias, b"original").unwrap();
        assert_eq!(
            read_user_file(&via_alias).unwrap().as_deref(),
            Some(b"original".as_slice())
        );

        // Pinning, mutation scope, restore scope, and receipt undo must match
        // across trusted dotfiles/parent symlink spellings of the same file.
        {
            let _pin = pin_reviewed_file(&via_alias, digest(Some(b"original"))).unwrap();
            assert!(is_reviewed_file(&via_target));
            let _op = file_mutation_scope();
            write(&via_target, Some(b"step1"), false).unwrap();
            write(&via_alias, Some(b"step2"), false).unwrap();
            assert_eq!(
                file_mutation_expected_hash(&via_target).unwrap(),
                Some(digest(Some(b"step2")))
            );
            assert_eq!(
                file_mutation_expected_hash(&via_alias).unwrap(),
                Some(digest(Some(b"step2")))
            );
            assert_eq!(
                fs::read(rolling_backup_path(&via_target)).unwrap(),
                b"original"
            );
        }
        {
            let scope =
                file_restore_scope(vec![(via_alias.clone(), digest(Some(b"step2")))]).unwrap();
            assert_eq!(
                scope.expected_hash(&via_target),
                Some(digest(Some(b"step2")))
            );
            let unplanned = target.join("unplanned_sub").join("other.json");
            assert!(write(&unplanned, Some(b"blocked"), false).is_err());
            assert!(!target.join("unplanned_sub").exists());
            write(&via_target, Some(b"step3"), false).unwrap();
        }
        let receipt = file_recovery(&via_target).unwrap().unwrap();
        assert!(receipt.can_restore);
        restore_file_recovery(&via_alias, &receipt.receipt_id).unwrap();
        assert_eq!(fs::read(&via_target).unwrap(), b"step2");
    }

    #[test]
    fn failed_rollback_after_primary_replace_reports_recovery_required() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, b"original").unwrap();
        let err = write_with(&path, Some(b"new"), |path, bytes, _, _, _| {
            replace(path, bytes, false)?;
            BEFORE_PUBLICATION.with(|slot| slot.replace(Some(path.to_path_buf())));
            Err(AppError::io(
                path,
                std::io::Error::from(std::io::ErrorKind::PermissionDenied),
            ))
        })
        .unwrap_err();
        assert!(
            matches!(err, AppError::Config(ref code) if code == "config_recovery_required"),
            "expected config_recovery_required, got {err:?}"
        );
        assert_eq!(fs::read(&path).unwrap(), b"editor");
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn alias_escape_loop_writable_target_and_leaf_are_rejected() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        fs::create_dir(&home).unwrap();
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        let external = outside.join("config.json");
        fs::write(&external, b"external").unwrap();
        symlink(&outside, home.join("escape")).unwrap();
        symlink("loop", home.join("loop")).unwrap();
        let open = home.join("shared");
        fs::create_dir(&open).unwrap();
        fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
        symlink(&open, home.join("unsafe")).unwrap();
        symlink(&external, home.join("leaf")).unwrap();
        for relative in [
            "escape/config.json",
            "loop/config.json",
            "unsafe/config.json",
            "leaf",
        ] {
            let file = home.join(relative);
            assert!(read_user_file(&file).is_err(), "{relative}");
            assert!(write(&file, Some(b"ours"), false).is_err(), "{relative}");
        }
        assert_eq!(fs::read(external).unwrap(), b"external");
        assert!(fs::read_dir(open).unwrap().next().is_none());
    }
}
