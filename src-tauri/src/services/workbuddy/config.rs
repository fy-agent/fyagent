//! Transactional WorkBuddy `models.json` storage.
//!
//! The service owns the current-user path, strict input validation, opaque
//! revisions, short-lived overwrite capabilities, preservation of unknown JSON
//! fields, fixed backup behavior, and a replacement primitive that never
//! deletes an existing credential file before replacement.

use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{Mutex as StdMutex, OnceLock},
    time::{Duration, Instant},
};

#[cfg(any(target_os = "macos", test))]
use std::fs;

#[cfg(target_os = "macos")]
use std::{fs::File, fs::OpenOptions, io::Write};

use crate::services::change_snapshot::receipts::{Outcome, Stage, TargetReceipt};
use crate::services::change_snapshot::{transaction_lock, SnapshotDraft};
use hmac::{Hmac, Mac};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{
    credential_matches_model_id,
    document::WorkBuddyDocument,
    error::{WorkBuddyError, WorkBuddyErrorCode},
    types::{
        SaveWorkBuddyModelsOutcome, SaveWorkBuddyModelsRequest, WorkBuddyModelIdsResult,
        WorkBuddyStatus,
    },
    url::{normalize_workbuddy_base_url, reject_url_credential_collision},
};

const MODELS_FILE_NAME: &str = "models.json";
const BACKUP_FILE_NAME: &str = "models.json.backup";

/// Stable recovery locator for a subscription binding.
///
/// The binding stores this text only. This function does not read or write the file.
pub(crate) fn subscription_config_locator() -> &'static str {
    "~/.workbuddy/models.json"
}

const OVERWRITE_TOKEN_TTL: Duration = Duration::from_secs(3 * 60);
const OVERWRITE_TOKEN_EXPIRED_RETENTION: Duration = Duration::from_secs(3 * 60);
type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone)]
pub(crate) struct WorkBuddyPaths {
    pub(crate) directory: PathBuf,
    pub(crate) models: PathBuf,
    pub(crate) backup: PathBuf,
}

impl WorkBuddyPaths {
    pub(crate) fn from_home(home: &Path) -> Self {
        let directory = home.join(".workbuddy");
        Self {
            models: directory.join(MODELS_FILE_NAME),
            backup: directory.join(BACKUP_FILE_NAME),
            directory,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct LoadedConfig {
    pub(crate) exists: bool,
    pub(crate) original_bytes: Vec<u8>,
    pub(crate) revision: Option<String>,
    pub(crate) document: WorkBuddyDocument,
}

/// Server-side state for an aggregate overwrite confirmation.
///
/// Only hashes, a revision, and an expiry live here. The opaque token does not
/// encode a path, model ID, credential, or request value.
#[derive(Debug)]
struct PendingOverwrite {
    request_digest: [u8; 32],
    expected_revision: Option<String>,
    expires_at: Instant,
}

pub(crate) async fn get_workbuddy_status() -> Result<WorkBuddyStatus, WorkBuddyError> {
    let paths = current_paths();
    tokio::task::spawn_blocking(move || get_workbuddy_status_at(&paths))
        .await
        .map_err(|_| WorkBuddyError::new(WorkBuddyErrorCode::InternalError))?
}

pub(crate) async fn get_workbuddy_model_ids() -> Result<WorkBuddyModelIdsResult, WorkBuddyError> {
    let paths = current_paths();
    tokio::task::spawn_blocking(move || get_workbuddy_model_ids_at(&paths))
        .await
        .map_err(|_| WorkBuddyError::new(WorkBuddyErrorCode::InternalError))?
}

pub(crate) async fn save_workbuddy_models(
    request: SaveWorkBuddyModelsRequest,
) -> Result<SaveWorkBuddyModelsOutcome, WorkBuddyError> {
    save_workbuddy_models_at(current_paths(), request).await
}

fn read_failure(error: io::Error) -> WorkBuddyError {
    WorkBuddyError::new(WorkBuddyErrorCode::ConfigReadFailed).with_receipt(TargetReceipt::from_io(
        "workbuddy",
        Stage::Readback,
        &error,
        Outcome::NotWritten,
    ))
}

fn backup_failure(error: io::Error) -> WorkBuddyError {
    WorkBuddyError::new(WorkBuddyErrorCode::ConfigBackupFailed).with_receipt(
        TargetReceipt::from_io("workbuddy", Stage::Backup, &error, Outcome::NotWritten),
    )
}

fn write_failure(error: io::Error, outcome: Outcome) -> WorkBuddyError {
    WorkBuddyError::new(WorkBuddyErrorCode::ConfigWriteFailed).with_receipt(TargetReceipt::from_io(
        "workbuddy",
        Stage::Write,
        &error,
        outcome,
    ))
}

fn history_failure(
    error: crate::error::AppError,
    stage: Stage,
    outcome: Outcome,
) -> WorkBuddyError {
    WorkBuddyError::new(WorkBuddyErrorCode::ConfigBackupFailed).with_receipt(
        TargetReceipt::from_error("workbuddy", stage, &error, outcome),
    )
}

async fn save_workbuddy_models_at(
    paths: WorkBuddyPaths,
    request: SaveWorkBuddyModelsRequest,
) -> Result<SaveWorkBuddyModelsOutcome, WorkBuddyError> {
    tokio::task::spawn_blocking(move || {
        let _transaction = transaction_lock()
            .map_err(|error| history_failure(error, Stage::Lock, Outcome::NotWritten))?;
        let _guard = write_lock().blocking_lock();
        save_with_history_locked(&paths, &request, true)
    })
    .await
    .map_err(|_| WorkBuddyError::new(WorkBuddyErrorCode::InternalError))?
}

pub(crate) fn current_paths() -> WorkBuddyPaths {
    WorkBuddyPaths::from_home(&crate::config::get_home_dir())
}

pub(crate) fn write_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn pending_overwrites() -> &'static StdMutex<HashMap<String, PendingOverwrite>> {
    static PENDING: OnceLock<StdMutex<HashMap<String, PendingOverwrite>>> = OnceLock::new();
    PENDING.get_or_init(|| StdMutex::new(HashMap::new()))
}

pub(crate) fn get_workbuddy_status_at(
    paths: &WorkBuddyPaths,
) -> Result<WorkBuddyStatus, WorkBuddyError> {
    #[cfg(target_os = "windows")]
    let (loaded, backup_exists) = match open_windows_storage(paths, false) {
        Ok(storage) => {
            let bytes = storage.read_models().map_err(read_failure)?;
            let backup_exists = storage.backup_exists().map_err(read_failure)?;
            (load_config_bytes(bytes)?, backup_exists)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (load_config_bytes(None)?, false),
        Err(error) => return Err(read_failure(error)),
    };

    #[cfg(target_os = "macos")]
    let (loaded, backup_exists) = (load_config(&paths.models)?, paths.backup.exists());

    Ok(WorkBuddyStatus {
        path: crate::config::display_user_path(&paths.models),
        backup_path: crate::config::display_user_path(&paths.backup),
        exists: loaded.exists,
        model_count: loaded.document.unique_model_ids().len(),
        revision: loaded.revision,
        backup_exists,
        format: loaded.document.format(),
    })
}

pub(crate) fn get_workbuddy_model_ids_at(
    paths: &WorkBuddyPaths,
) -> Result<WorkBuddyModelIdsResult, WorkBuddyError> {
    let loaded = load_readonly_config_at(paths)?;
    Ok(WorkBuddyModelIdsResult {
        ids: loaded.document.unique_model_ids(),
        revision: loaded.revision,
    })
}

pub(super) fn load_readonly_config_at(
    paths: &WorkBuddyPaths,
) -> Result<LoadedConfig, WorkBuddyError> {
    #[cfg(target_os = "windows")]
    let loaded = match open_windows_storage(paths, false) {
        Ok(storage) => load_config_bytes(storage.read_models().map_err(read_failure)?)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => load_config_bytes(None)?,
        Err(error) => return Err(read_failure(error)),
    };

    #[cfg(target_os = "macos")]
    let loaded = load_config(&paths.models)?;

    Ok(loaded)
}

pub(crate) fn load_workbuddy_files(
    paths: &WorkBuddyPaths,
) -> Result<(LoadedConfig, Option<Vec<u8>>), WorkBuddyError> {
    #[cfg(target_os = "windows")]
    {
        let (loaded, backup_bytes) = match open_windows_storage(paths, false) {
            Ok(storage) => {
                let bytes = storage.read_models().map_err(read_failure)?;
                let backup_bytes = storage.read_backup().map_err(read_failure)?;
                (load_config_bytes(bytes)?, backup_bytes)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                (load_config_bytes(None)?, None)
            }
            Err(error) => return Err(read_failure(error)),
        };
        Ok((loaded, backup_bytes))
    }

    #[cfg(target_os = "macos")]
    {
        let loaded = load_config(&paths.models)?;
        let backup_bytes = match fs::read(&paths.backup) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(read_failure(error)),
        };
        Ok((loaded, backup_bytes))
    }
}

pub(crate) fn save_workbuddy_models_at_locked(
    paths: &WorkBuddyPaths,
    request: &SaveWorkBuddyModelsRequest,
) -> Result<SaveWorkBuddyModelsOutcome, WorkBuddyError> {
    save_with_history_locked(paths, request, false)
}

fn save_with_history_locked(
    paths: &WorkBuddyPaths,
    request: &SaveWorkBuddyModelsRequest,
    record_history: bool,
) -> Result<SaveWorkBuddyModelsOutcome, WorkBuddyError> {
    let target_ids = normalized_target_ids(request);
    let removed_ids = normalized_removed_ids(request);
    if target_ids
        .iter()
        .any(|id| removed_ids.iter().any(|removed| removed == id))
    {
        return Err(WorkBuddyError::new(WorkBuddyErrorCode::ConfigInvalidEntry));
    }
    if target_ids.is_empty() && removed_ids.is_empty() {
        return Err(WorkBuddyError::new(
            WorkBuddyErrorCode::ConfigNoTargetModels,
        ));
    }

    let normalized_url = if target_ids.is_empty() {
        None
    } else {
        let normalized_url = normalize_workbuddy_base_url(&request.base_url)?;
        reject_url_credential_collision(&normalized_url, &request.api_key)?;
        if request.api_key.trim().is_empty() && !request.allow_no_api_key {
            return Err(WorkBuddyError::new(WorkBuddyErrorCode::ApiKeyRequired));
        }
        let credential = request.api_key.trim();
        if target_ids
            .iter()
            .any(|id| credential_matches_model_id(credential, id))
        {
            return Err(WorkBuddyError::new(WorkBuddyErrorCode::ConfigInvalidEntry));
        }
        Some(normalized_url)
    };
    let digest_url = normalized_url
        .as_ref()
        .map(|url| url.base_url.as_str())
        .unwrap_or("");

    // Consume a confirmation capability before the latest file reread. A
    // stale or malformed follow-up must not leave a reusable token behind.
    // The process lock serializes FyAgent writes; the revision checks below
    // detect user/editor changes. We intentionally never repair bad JSON.
    let pending = request
        .overwrite_token
        .as_deref()
        .map(|token| consume_overwrite_token(token, request, digest_url, &target_ids, &removed_ids))
        .transpose()?;

    #[cfg(target_os = "windows")]
    let (mut loaded, mut windows_state) = match open_windows_storage(paths, false) {
        Ok(storage) => {
            let snapshot = storage.snapshot_models().map_err(read_failure)?;
            let loaded = load_config_bytes(snapshot.bytes().map(<[u8]>::to_vec))?;
            (loaded, Some((storage, snapshot)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (load_config_bytes(None)?, None),
        Err(error) => return Err(read_failure(error)),
    };

    #[cfg(target_os = "macos")]
    let mut loaded = load_config(&paths.models)?;
    if request.expected_revision != loaded.revision {
        return Ok(SaveWorkBuddyModelsOutcome::ConcurrentModification);
    }

    let existing_update_ids = loaded.document.existing_target_ids(&target_ids);
    let existing_removed_ids = loaded.document.existing_target_ids(&removed_ids);
    if target_ids.is_empty() && existing_removed_ids.is_empty() {
        return Err(WorkBuddyError::new(
            WorkBuddyErrorCode::ConfigNoTargetModels,
        ));
    }
    let mut confirmation_ids = existing_update_ids;
    confirmation_ids.extend(existing_removed_ids.iter().cloned());
    if let Some(pending) = pending {
        if pending.expected_revision != loaded.revision {
            return Ok(SaveWorkBuddyModelsOutcome::ConcurrentModification);
        }
    } else if !confirmation_ids.is_empty() {
        let token = issue_overwrite_token(request, digest_url, &target_ids, &removed_ids);
        return Ok(SaveWorkBuddyModelsOutcome::OverwriteConfirmationRequired {
            token,
            existing_ids: confirmation_ids,
        });
    }

    let (created_entries, updated_entries) = apply_connection_edits(
        &mut loaded.document,
        request,
        &target_ids,
        &removed_ids,
        normalized_url.as_ref().map(|url| url.base_url.as_str()),
    )?;
    let model_count = loaded.document.unique_model_ids().len();
    let serialized = loaded.document.serialize()?;

    #[cfg(all(test, target_os = "macos"))]
    if let Some(replacement) = WORKBUDDY_PRECOMMIT_REPLACEMENT.with(|slot| slot.borrow_mut().take())
    {
        fs::write(&paths.models, replacement)
            .expect("workbuddy precommit test hook must replace primary file");
    }

    // Change plans own their outer transaction, including subscription binding state.
    let mut expected = vec![(
        paths.models.clone(),
        Some(format!("{:x}", Sha256::digest(&serialized))),
    )];
    if loaded.exists {
        expected.push((
            paths.backup.clone(),
            Some(format!("{:x}", Sha256::digest(&loaded.original_bytes))),
        ));
    }
    let draft = if record_history {
        Some(
            SnapshotDraft::capture(
                "model_save",
                "保存 WorkBuddy 模型配置",
                vec!["workbuddy".into()],
                expected.iter().map(|(path, _)| path.clone()).collect(),
            )
            .map_err(|error| history_failure(error, Stage::Snapshot, Outcome::NotWritten))?,
        )
    } else {
        None
    };

    // Re-read immediately before creating a backup or replacing the primary.
    // FyAgent's process lock cannot exclude an external editor, so the exact
    // preimage validated above must still be present at commit time.
    #[cfg(target_os = "windows")]
    let current_matches = if let Some((storage, snapshot)) = windows_state.as_mut() {
        storage.snapshot_matches(snapshot).map_err(read_failure)?
            && snapshot.bytes() == loaded.exists.then_some(loaded.original_bytes.as_slice())
    } else {
        match open_windows_storage(paths, false) {
            Ok(storage) => {
                let snapshot = storage.snapshot_models().map_err(read_failure)?;
                let matches = snapshot.bytes().is_none();
                windows_state = Some((storage, snapshot));
                matches
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(error) => return Err(read_failure(error)),
        }
    };

    #[cfg(target_os = "macos")]
    let current_bytes = match fs::read(&paths.models) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(read_failure(error)),
    };
    #[cfg(target_os = "macos")]
    let current_matches = {
        let expected_bytes = loaded.exists.then_some(loaded.original_bytes.as_slice());
        current_bytes.as_deref() == expected_bytes
    };
    if !current_matches {
        return Ok(SaveWorkBuddyModelsOutcome::ConcurrentModification);
    }

    #[cfg(target_os = "windows")]
    {
        let (storage, mut snapshot) = match windows_state {
            Some(state) => state,
            None => {
                let storage = open_windows_storage(paths, true)
                    .map_err(|error| write_failure(error, Outcome::NotWritten))?;
                let snapshot = storage.snapshot_models().map_err(read_failure)?;
                if snapshot.bytes().is_some() {
                    return Ok(SaveWorkBuddyModelsOutcome::ConcurrentModification);
                }
                (storage, snapshot)
            }
        };
        match storage.commit(&mut snapshot, &serialized) {
            Ok(()) => {}
            Err(super::windows_storage::WindowsCommitError::Concurrent) => {
                return Ok(SaveWorkBuddyModelsOutcome::ConcurrentModification);
            }
            Err(super::windows_storage::WindowsCommitError::Read(error)) => {
                return Err(read_failure(error));
            }
            Err(super::windows_storage::WindowsCommitError::Backup(error)) => {
                return Err(backup_failure(error));
            }
            Err(super::windows_storage::WindowsCommitError::Primary(error)) => {
                return Err(write_failure(error, Outcome::NotWritten));
            }
        }
    }

    #[cfg(target_os = "macos")]
    if loaded.exists {
        write_credential_file_atomically(&paths.backup, &loaded.original_bytes)
            .map_err(backup_failure)?;
    } else if let Err(error) = fs::create_dir_all(&paths.directory) {
        return Err(write_failure(error, Outcome::NotWritten));
    }

    #[cfg(target_os = "macos")]
    write_primary_with_recovery(
        paths,
        loaded.exists.then_some(loaded.original_bytes.as_slice()),
        &serialized,
    )?;

    crate::services::provider::snapshot::record_workbuddy_write(&expected);
    let snapshot = match draft {
        Some(draft) => draft
            .commit_expected(Value::Null, &expected)
            .map_err(|error| history_failure(error, Stage::Snapshot, Outcome::Unknown))?,
        None => None,
    };
    Ok(SaveWorkBuddyModelsOutcome::Saved {
        snapshot_id: snapshot.map(|entry| entry.snapshot_id),
        revision: revision_for(&serialized),
        model_count,
        created_entries,
        updated_entries,
    })
}

fn apply_connection_edits(
    document: &mut WorkBuddyDocument,
    request: &SaveWorkBuddyModelsRequest,
    target_ids: &[String],
    removed_ids: &[String],
    base_url: Option<&str>,
) -> Result<(usize, usize), WorkBuddyError> {
    document.remove_models(removed_ids);
    document.prune_available_models(removed_ids)?;

    let mut created_entries = 0usize;
    let mut updated_entries = 0usize;

    if let Some(normalized_base_url) = base_url {
        for target_id in target_ids {
            let mut matched_existing = false;
            for entry in document.models_mut() {
                let model = entry
                    .as_object_mut()
                    .expect("document validation guarantees model-object entries");
                let matches_target = model
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.trim() == target_id);
                if matches_target {
                    patch_existing_connection_fields(model, normalized_base_url, request);
                    updated_entries += 1;
                    matched_existing = true;
                }
            }
            if !matched_existing {
                document.models_mut().push(Value::Object(new_managed_model(
                    target_id,
                    normalized_base_url,
                    request,
                )));
                created_entries += 1;
            }
        }
    }

    // This runs before backups and the primary write. Therefore a malformed
    // `availableModels` field cannot produce a partial configuration update.
    document.update_available_models(target_ids)?;
    Ok((created_entries, updated_entries))
}

/// Pure projection. Planning, subscription delivery and writes share one patch.
pub(crate) fn project_save_file(
    loaded: &LoadedConfig,
    request: &SaveWorkBuddyModelsRequest,
) -> Result<Vec<u8>, WorkBuddyError> {
    let mut document = loaded.document.clone();
    let url = normalize_workbuddy_base_url(&request.base_url)?;
    let ids = normalized_target_ids(request);
    let removed = normalized_removed_ids(request);
    if ids.iter().any(|id| removed.contains(id)) {
        return Err(WorkBuddyError::new(WorkBuddyErrorCode::ConfigInvalidEntry));
    }
    apply_connection_edits(
        &mut document,
        request,
        &ids,
        &removed,
        Some(url.base_url.as_str()),
    )?;
    document.serialize()
}

/// Restore only this transaction's publication (or unchanged baseline). Never
/// use a historical backup as the restoration authority.
pub(super) fn compensate_subscription_files(
    paths: &WorkBuddyPaths,
    before: &LoadedConfig,
    backup_before: Option<&[u8]>,
    published: &[u8],
) -> Result<(), WorkBuddyError> {
    let original = before.exists.then_some(before.original_bytes.as_slice());
    let (current, backup) = load_workbuddy_files(paths)?;
    if current.exists == before.exists
        && current.original_bytes == before.original_bytes
        && backup.as_deref() == backup_before
    {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        let storage = open_windows_storage(paths, false)
            .map_err(|_| WorkBuddyError::new(WorkBuddyErrorCode::ConfigWriteFailed))?;
        storage
            .restore_subscription(original, backup_before, published)
            .map_err(|_| WorkBuddyError::new(WorkBuddyErrorCode::ConfigWriteFailed))?;
    }
    #[cfg(target_os = "macos")]
    {
        let capture = |path: &Path| {
            MacRestoreGuard::capture(path)
                .map_err(|_| WorkBuddyError::new(WorkBuddyErrorCode::ConfigReadFailed))
        };
        let current = capture(&paths.models)?;
        let backup = capture(&paths.backup)?;
        if current.bytes.as_deref() != original && current.bytes.as_deref() != Some(published) {
            return Err(WorkBuddyError::new(
                WorkBuddyErrorCode::ConfigConcurrentModification,
            ));
        }
        if backup.bytes.as_deref() != backup_before && backup.bytes.as_deref() != original {
            return Err(WorkBuddyError::new(
                WorkBuddyErrorCode::ConfigConcurrentModification,
            ));
        }
        let restore = |path: &Path,
                       bytes: Option<&[u8]>,
                       guard: &MacRestoreGuard|
         -> Result<(), WorkBuddyError> {
            let result = match bytes {
                Some(bytes) => write_credential_file_atomically_guarded(path, bytes, Some(guard)),
                None => guard
                    .recheck(path)
                    .and_then(|_| match fs::remove_file(path) {
                        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                        other => other,
                    }),
            };
            result.map_err(|_| WorkBuddyError::new(WorkBuddyErrorCode::ConfigWriteFailed))
        };
        if current.bytes.as_deref() != original {
            restore(&paths.models, original, &current)?;
        }
        if backup.bytes.as_deref() != backup_before {
            restore(&paths.backup, backup_before, &backup)?;
        }
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    static WORKBUDDY_PRECOMMIT_REPLACEMENT: std::cell::RefCell<Option<Vec<u8>>> =
        const { std::cell::RefCell::new(None) };
    static PRIMARY_WRITE_FAULT: std::cell::RefCell<Option<PrimaryWriteFault>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, target_os = "macos"))]
enum PrimaryWriteFault {
    BeforePublish,
    AfterPublish,
    ExternalEdit(Vec<u8>),
}

#[cfg(test)]
pub(crate) fn arm_next_workbuddy_primary_write_fault() -> bool {
    #[cfg(target_os = "macos")]
    {
        PRIMARY_WRITE_FAULT
            .with(|slot| *slot.borrow_mut() = Some(PrimaryWriteFault::BeforePublish));
        true
    }
    #[cfg(target_os = "windows")]
    {
        false
    }
}

#[cfg(target_os = "macos")]
fn load_config(path: &Path) -> Result<LoadedConfig, WorkBuddyError> {
    use std::io::Read;
    let bytes = match File::open(path) {
        Ok(file) => {
            let metadata = file.metadata().map_err(read_failure)?;
            if !metadata.is_file() || metadata.len() > super::document::MAX_CONFIG_BYTES {
                return Err(WorkBuddyError::new(WorkBuddyErrorCode::ConfigReadFailed));
            }
            let mut bytes = Vec::new();
            file.take(super::document::MAX_CONFIG_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(read_failure)?;
            if bytes.len() as u64 > super::document::MAX_CONFIG_BYTES {
                return Err(WorkBuddyError::new(WorkBuddyErrorCode::ConfigReadFailed));
            }
            Some(bytes)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(read_failure(error)),
    };
    load_config_bytes(bytes)
}

pub(super) fn load_config_bytes(bytes: Option<Vec<u8>>) -> Result<LoadedConfig, WorkBuddyError> {
    let Some(original_bytes) = bytes else {
        return Ok(LoadedConfig {
            exists: false,
            original_bytes: Vec::new(),
            revision: None,
            document: WorkBuddyDocument::missing(),
        });
    };

    let root: Value = serde_json::from_slice(&original_bytes)
        .map_err(|_| WorkBuddyError::new(WorkBuddyErrorCode::ConfigInvalidJson))?;
    let document = WorkBuddyDocument::parse(root)?;
    Ok(LoadedConfig {
        exists: true,
        revision: Some(revision_for(&original_bytes)),
        original_bytes,
        document,
    })
}

#[cfg(target_os = "windows")]
fn open_windows_storage(
    paths: &WorkBuddyPaths,
    create_directory: bool,
) -> io::Result<super::windows_storage::WindowsWorkBuddyStorage> {
    let home = paths.directory.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "WorkBuddy storage unavailable",
        )
    })?;
    let expected = WorkBuddyPaths::from_home(home);
    if expected.directory != paths.directory
        || expected.models != paths.models
        || expected.backup != paths.backup
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "WorkBuddy storage unavailable",
        ));
    }
    super::windows_storage::WindowsWorkBuddyStorage::open(home, create_directory)
}

#[cfg(target_os = "windows")]
pub(crate) fn restore_history_file(
    path: &Path,
    bytes: Option<&[u8]>,
    expected_hash: Option<&str>,
) -> Result<(), crate::error::AppError> {
    let paths = current_paths();
    let name = if path == paths.models {
        MODELS_FILE_NAME
    } else if path == paths.backup {
        BACKUP_FILE_NAME
    } else {
        return Err(crate::error::AppError::InvalidInput(
            "unrecognized WorkBuddy file".into(),
        ));
    };
    let storage = match open_windows_storage(&paths, bytes.is_some()) {
        Ok(storage) => storage,
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && bytes.is_none()
                && expected_hash.is_none() =>
        {
            return Ok(())
        }
        Err(error) => return Err(crate::error::AppError::io(path, error)),
    };
    storage
        .restore_history_file(name, bytes, expected_hash)
        .map_err(|error| crate::error::AppError::io(path, error))
}

pub(crate) fn normalized_target_ids(request: &SaveWorkBuddyModelsRequest) -> Vec<String> {
    let mut target_ids = Vec::new();
    let mut seen = HashSet::new();
    for id in request
        .selected_model_ids
        .iter()
        .chain(request.manual_model_ids.iter())
    {
        let id = id.trim();
        if !id.is_empty() && seen.insert(id.to_string()) {
            target_ids.push(id.to_string());
        }
    }
    target_ids
}

fn normalized_removed_ids(request: &SaveWorkBuddyModelsRequest) -> Vec<String> {
    let mut removed_ids = Vec::new();
    let mut seen = HashSet::new();
    for id in &request.removed_model_ids {
        let id = id.trim();
        if !id.is_empty() && seen.insert(id.to_string()) {
            removed_ids.push(id.to_string());
        }
    }
    removed_ids
}

fn new_managed_model(
    id: &str,
    normalized_base_url: &str,
    request: &SaveWorkBuddyModelsRequest,
) -> Map<String, Value> {
    let mut model = Map::new();
    model.insert("id".to_string(), Value::String(id.to_string()));
    model.insert("name".to_string(), Value::String(id.to_string()));
    model.insert("vendor".to_string(), Value::String("Custom".to_string()));
    model.insert(
        "url".to_string(),
        Value::String(normalized_base_url.to_string()),
    );
    model.insert("apiKey".to_string(), Value::String(request.api_key.clone()));
    model.insert("supportsToolCall".to_string(), Value::Bool(true));
    model.insert("supportsImages".to_string(), Value::Bool(true));
    model.insert("supportsReasoning".to_string(), Value::Bool(true));
    model.insert("useCustomProtocol".to_string(), Value::Bool(false));
    model.insert(
        "reasoning".to_string(),
        serde_json::json!({
            "defaultEffort": "max",
            "supportedEfforts": ["low", "medium", "high", "xhigh", "max"],
            "canDisableThinking": false,
        }),
    );
    model
}

/// Patch the two documented connection fields on an existing entry.
///
/// Importantly, this does not normalize IDs, rebuild the managed template, or
/// remove `onlyReasoning`: every other field belongs to the existing document.
fn patch_existing_connection_fields(
    model: &mut Map<String, Value>,
    normalized_base_url: &str,
    request: &SaveWorkBuddyModelsRequest,
) {
    model.insert(
        "url".to_string(),
        Value::String(normalized_base_url.to_string()),
    );
    if !request.api_key.trim().is_empty() {
        model.insert("apiKey".to_string(), Value::String(request.api_key.clone()));
    } else if request.clear_existing_api_keys {
        model.insert("apiKey".to_string(), Value::String(String::new()));
    }
}

fn issue_overwrite_token(
    request: &SaveWorkBuddyModelsRequest,
    normalized_base_url: &str,
    target_ids: &[String],
    removed_ids: &[String],
) -> String {
    let token = new_opaque_capability_token();
    let pending = PendingOverwrite {
        request_digest: request_digest(request, normalized_base_url, target_ids, removed_ids),
        expected_revision: request.expected_revision.clone(),
        expires_at: Instant::now() + OVERWRITE_TOKEN_TTL,
    };
    let mut pending_overwrites = lock_pending_overwrites();
    let now = Instant::now();
    // Keep a bounded expired tombstone so a client receives the stable
    // `expired` outcome even when another preflight is issued concurrently.
    // The capability remains one-time and is removed on the first use.
    pending_overwrites
        .retain(|_, pending| pending.expires_at + OVERWRITE_TOKEN_EXPIRED_RETENTION > now);
    pending_overwrites.insert(token.clone(), pending);
    token
}

/// Two independent UUID v4 values retain 244 random bits after their fixed
/// version/variant bits.  This clears the 128-bit entropy floor while keeping
/// the capability an opaque, URL-safe token without a new dependency.
fn new_opaque_capability_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn consume_overwrite_token(
    token: &str,
    request: &SaveWorkBuddyModelsRequest,
    normalized_base_url: &str,
    target_ids: &[String],
    removed_ids: &[String],
) -> Result<PendingOverwrite, WorkBuddyError> {
    // Remove first so malformed, mismatched, expired, and successful attempts
    // all consume a token exactly once.
    let pending = lock_pending_overwrites()
        .remove(token)
        .ok_or_else(|| WorkBuddyError::new(WorkBuddyErrorCode::OverwriteTokenInvalid))?;
    if pending.expires_at <= Instant::now() {
        return Err(WorkBuddyError::new(
            WorkBuddyErrorCode::OverwriteTokenExpired,
        ));
    }

    let request_digest = request_digest(request, normalized_base_url, target_ids, removed_ids);
    if !constant_time_equals(&pending.request_digest, &request_digest) {
        return Err(WorkBuddyError::new(
            WorkBuddyErrorCode::OverwriteTokenInvalid,
        ));
    }
    Ok(pending)
}

fn lock_pending_overwrites() -> std::sync::MutexGuard<'static, HashMap<String, PendingOverwrite>> {
    pending_overwrites()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Hash the canonical request with a process-local key. The API key enters the
/// digest only through a second process-local MAC, so pending state cannot
/// expose it or enable an offline equality/dictionary check after serialization.
fn request_digest(
    request: &SaveWorkBuddyModelsRequest,
    normalized_base_url: &str,
    target_ids: &[String],
    removed_ids: &[String],
) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(overwrite_mac_key())
        .expect("the fixed-size overwrite MAC key is always valid");
    mac.update(b"fyagent-workbuddy-overwrite-v1");
    update_length_prefixed(&mut mac, normalized_base_url.as_bytes());
    update_bool(&mut mac, request.allow_no_api_key);
    update_bool(&mut mac, request.clear_existing_api_keys);
    update_optional_string(&mut mac, request.expected_revision.as_deref());
    for target_id in target_ids {
        update_length_prefixed(&mut mac, target_id.as_bytes());
    }
    mac.update(&(target_ids.len() as u64).to_be_bytes());
    for removed_id in removed_ids {
        update_length_prefixed(&mut mac, removed_id.as_bytes());
    }
    mac.update(&(removed_ids.len() as u64).to_be_bytes());
    let api_key_digest = mac_bytes(api_key_mac_key(), request.api_key.as_bytes());
    update_length_prefixed(&mut mac, &api_key_digest);
    mac_bytes_from_mac(mac)
}

fn update_length_prefixed(mac: &mut HmacSha256, bytes: &[u8]) {
    mac.update(&(bytes.len() as u64).to_be_bytes());
    mac.update(bytes);
}

fn update_optional_string(mac: &mut HmacSha256, value: Option<&str>) {
    match value {
        Some(value) => {
            mac.update(&[1]);
            update_length_prefixed(mac, value.as_bytes());
        }
        None => mac.update(&[0]),
    }
}

fn update_bool(mac: &mut HmacSha256, value: bool) {
    mac.update(&[u8::from(value)]);
}

fn mac_bytes(key: &[u8; 32], bytes: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("the fixed-size MAC key is always valid");
    mac.update(bytes);
    mac_bytes_from_mac(mac)
}

fn mac_bytes_from_mac(mac: HmacSha256) -> [u8; 32] {
    let bytes = mac.finalize().into_bytes();
    let mut output = [0u8; 32];
    output.copy_from_slice(&bytes);
    output
}

fn constant_time_equals(left: &[u8; 32], right: &[u8; 32]) -> bool {
    left.iter()
        .zip(right)
        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
        == 0
}

fn revision_for(bytes: &[u8]) -> String {
    mac_bytes(revision_mac_key(), bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn revision_mac_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(random_mac_key)
}

fn overwrite_mac_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(random_mac_key)
}

fn api_key_mac_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(random_mac_key)
}

#[cfg(target_os = "macos")]
fn write_primary_with_recovery(
    paths: &WorkBuddyPaths,
    preimage: Option<&[u8]>,
    replacement: &[u8],
) -> Result<(), WorkBuddyError> {
    #[cfg(test)]
    let fault = PRIMARY_WRITE_FAULT.with(|slot| slot.borrow_mut().take());
    #[cfg(test)]
    if matches!(fault, Some(PrimaryWriteFault::BeforePublish)) {
        return Err(WorkBuddyError::new(WorkBuddyErrorCode::ConfigWriteFailed));
    }

    let result = write_credential_file_atomically(&paths.models, replacement);
    #[cfg(test)]
    let result = result.and_then(|()| match fault {
        Some(PrimaryWriteFault::AfterPublish) => Err(io::Error::other("injected sync failure")),
        Some(PrimaryWriteFault::ExternalEdit(bytes)) => {
            fs::write(&paths.models, bytes).expect("external writer fixture");
            Err(io::Error::other(
                "injected sync failure after external edit",
            ))
        }
        _ => Ok(()),
    });
    result.map_err(|error| {
        use sha2::Digest;
        // Only this writer knows the exact preimage and possible publication.
        // A validation/read/backup error must never restore an unrelated old
        // backup. A later external edit must survive failed compensation.
        let expected = format!("{:x}", Sha256::digest(replacement));
        match crate::config::restore_file_preimage_if_owned(
            &paths.models,
            preimage,
            Some(&expected),
        ) {
            Ok(()) => write_failure(error, Outcome::RollbackVerified),
            Err(_) => WorkBuddyError::new(WorkBuddyErrorCode::ConfigWriteFailed).with_receipt(
                TargetReceipt::failure(
                    "workbuddy",
                    Stage::Rollback,
                    "rollback_failed",
                    Outcome::RollbackFailed,
                ),
            ),
        }
    })
}

fn random_mac_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    key[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    key[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    key
}

/// Subscription compensation checks the exact bytes and inode again immediately
/// before rename/unlink. POSIX does not provide a compare-and-rename primitive:
/// an external writer can still race the final check/syscall interval.
#[cfg(target_os = "macos")]
#[derive(PartialEq, Eq)]
struct MacRestoreGuard {
    bytes: Option<Vec<u8>>,
    identity: Option<(u64, u64)>,
    parent_identity: (u64, u64),
}

#[cfg(target_os = "macos")]
impl MacRestoreGuard {
    fn capture(path: &Path) -> io::Result<Self> {
        use std::{io::Read, os::unix::fs::MetadataExt};
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let metadata = fs::symlink_metadata(parent)?;
        if !metadata.is_dir() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let parent_identity = (metadata.dev(), metadata.ino());
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    bytes: None,
                    identity: None,
                    parent_identity,
                })
            }
            Err(error) => return Err(error),
        };
        if !metadata.is_file() || metadata.len() > super::document::MAX_CONFIG_BYTES {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let identity = (metadata.dev(), metadata.ino());
        let file = File::open(path)?;
        let opened = file.metadata()?;
        if (opened.dev(), opened.ino()) != identity {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut bytes = Vec::new();
        file.take(super::document::MAX_CONFIG_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > super::document::MAX_CONFIG_BYTES {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            bytes: Some(bytes),
            identity: Some(identity),
            parent_identity,
        })
    }

    fn recheck(&self, path: &Path) -> io::Result<()> {
        #[cfg(test)]
        if let Some(bytes) = SUBSCRIPTION_RESTORE_REPLACEMENT.with(|slot| slot.borrow_mut().take())
        {
            fs::write(path, bytes)?;
        }
        if Self::capture(path)? != *self {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    static SUBSCRIPTION_RESTORE_REPLACEMENT: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, target_os = "macos"))]
pub(super) fn arm_subscription_restore_external_edit(bytes: Vec<u8>) {
    SUBSCRIPTION_RESTORE_REPLACEMENT.with(|slot| *slot.borrow_mut() = Some(bytes));
}

#[cfg(target_os = "macos")]
fn write_credential_file_atomically(path: &Path, data: &[u8]) -> io::Result<()> {
    write_credential_file_atomically_guarded(path, data, None)
}

#[cfg(target_os = "macos")]
fn write_credential_file_atomically_guarded(
    path: &Path,
    data: &[u8],
    guard: Option<&MacRestoreGuard>,
) -> io::Result<()> {
    if let Some(guard) = guard {
        if MacRestoreGuard::capture(path)? != *guard {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent directory"))?;
    fs::create_dir_all(parent)?;

    let temp = create_temp_file(parent, path.file_name().unwrap_or_default(), data)?;
    let result = (|| {
        if let Some(guard) = guard {
            guard.recheck(path)?;
        }
        replace_file(&temp, path).and_then(|_| sync_parent_directory(parent))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(target_os = "macos")]
fn create_temp_file(
    parent: &Path,
    file_name: &std::ffi::OsStr,
    data: &[u8],
) -> io::Result<PathBuf> {
    let file_name = file_name.to_string_lossy();
    for _ in 0..5 {
        let temp = parent.join(format!(".{file_name}.tmp.{}", Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let mut file = match options.open(&temp) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let write_result = (|| {
            file.write_all(data)?;
            file.flush()?;
            file.sync_all()?;
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&temp, fs::Permissions::from_mode(0o600))?;
            }
            Ok(())
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        return Ok(temp);
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a unique temporary file",
    ))
}

#[cfg(target_os = "macos")]
fn replace_file(temp: &Path, target: &Path) -> io::Result<()> {
    fs::rename(temp, target)
}

#[cfg(target_os = "macos")]
fn sync_parent_directory(parent: &Path) -> io::Result<()> {
    File::open(parent)?.sync_all()
}

#[cfg(test)]
fn expire_overwrite_token_for_test(token: &str) {
    if let Some(pending) = lock_pending_overwrites().get_mut(token) {
        pending.expires_at = Instant::now() - Duration::from_secs(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::workbuddy::types::{SaveWorkBuddyModelsOutcome, WorkBuddyConfigFormat};
    use sha2::Digest;

    #[test]
    fn backup_and_history_failures_keep_their_stage_without_exposing_native_details() {
        let backup = backup_failure(io::Error::new(io::ErrorKind::StorageFull, "private detail"));
        let snapshot = history_failure(
            crate::error::AppError::Database("private detail".into()),
            Stage::Snapshot,
            Outcome::Unknown,
        );
        assert_eq!(backup.to_dto(), snapshot.to_dto());
        assert_eq!(
            backup.into_save_receipt(),
            TargetReceipt::failure(
                "workbuddy",
                Stage::Backup,
                "storage_full",
                Outcome::NotWritten
            )
        );
        assert_eq!(
            snapshot.into_save_receipt(),
            TargetReceipt::failure(
                "workbuddy",
                Stage::Snapshot,
                "snapshot_failed",
                Outcome::Unknown
            )
        );
    }

    #[test]
    fn overwrite_capabilities_exceed_the_required_random_entropy_floor() {
        let first = new_opaque_capability_token();
        let second = new_opaque_capability_token();

        assert_eq!(first.len(), 64);
        assert_eq!(second.len(), 64);
        assert_ne!(first, second);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_publication_restores_only_its_own_preimage() {
        let temp = tempfile::TempDir::new().unwrap();
        let paths = paths(&temp);
        let original = br#"{"models":[{"id":"original"}]}"#;
        write_models(&paths, std::str::from_utf8(original).unwrap());
        fs::write(&paths.backup, b"unrelated old backup").unwrap();
        PRIMARY_WRITE_FAULT.with(|slot| *slot.borrow_mut() = Some(PrimaryWriteFault::AfterPublish));
        assert!(write_primary_with_recovery(&paths, Some(original), b"new publication").is_err());
        assert_eq!(fs::read(&paths.models).unwrap(), original);
        assert_eq!(fs::read(&paths.backup).unwrap(), b"unrelated old backup");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_first_publication_recovers_absence_instead_of_an_old_backup() {
        let temp = tempfile::TempDir::new().unwrap();
        let paths = paths(&temp);
        fs::create_dir_all(&paths.directory).unwrap();
        fs::write(&paths.backup, b"unrelated old backup").unwrap();
        PRIMARY_WRITE_FAULT.with(|slot| *slot.borrow_mut() = Some(PrimaryWriteFault::AfterPublish));
        let receipt = write_primary_with_recovery(&paths, None, b"new publication")
            .unwrap_err()
            .into_save_receipt();
        assert_eq!(receipt.stage, Stage::Write);
        assert_eq!(receipt.outcome, Outcome::RollbackVerified);
        assert!(!paths.models.exists());
        assert_eq!(fs::read(&paths.backup).unwrap(), b"unrelated old backup");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_publication_preserves_external_edits_before_recovery() {
        let temp = tempfile::TempDir::new().unwrap();
        let paths = paths(&temp);
        let original = br#"{"models":[]}"#;
        write_models(&paths, std::str::from_utf8(original).unwrap());
        let external = br#"{"models":[{"id":"user-new"}]}"#;
        PRIMARY_WRITE_FAULT.with(|slot| {
            *slot.borrow_mut() = Some(PrimaryWriteFault::ExternalEdit(external.to_vec()));
        });
        let receipt = write_primary_with_recovery(&paths, Some(original), b"new publication")
            .unwrap_err()
            .into_save_receipt();
        assert_eq!(receipt.stage, Stage::Rollback);
        assert_eq!(receipt.outcome, Outcome::RollbackFailed);
        assert_eq!(fs::read(&paths.models).unwrap(), external);
    }

    #[cfg(all(test, target_os = "macos"))]
    struct WorkbuddyPrecommitReplacementGuard;

    #[cfg(all(test, target_os = "macos"))]
    impl Drop for WorkbuddyPrecommitReplacementGuard {
        fn drop(&mut self) {
            WORKBUDDY_PRECOMMIT_REPLACEMENT.with(|slot| {
                *slot.borrow_mut() = None;
            });
        }
    }

    fn paths(temp: &tempfile::TempDir) -> WorkBuddyPaths {
        WorkBuddyPaths::from_home(&temp.path().canonicalize().unwrap())
    }

    fn request(expected_revision: Option<String>) -> SaveWorkBuddyModelsRequest {
        SaveWorkBuddyModelsRequest {
            base_url: "https://api.example.test".to_string(),
            api_key: "TEST-SECRET-WORKBUDDY-KEY".to_string(),
            allow_no_api_key: false,
            selected_model_ids: vec!["model-a".to_string()],
            manual_model_ids: Vec::new(),
            removed_model_ids: Vec::new(),
            clear_existing_api_keys: false,
            expected_revision,
            overwrite_token: None,
        }
    }

    fn write_models(paths: &WorkBuddyPaths, contents: &str) {
        fs::create_dir_all(&paths.directory).unwrap();
        fs::write(&paths.models, contents.as_bytes()).unwrap();
    }

    fn read_json(paths: &WorkBuddyPaths) -> Value {
        serde_json::from_slice(&fs::read(&paths.models).unwrap()).unwrap()
    }

    fn saved(outcome: SaveWorkBuddyModelsOutcome) -> (String, usize, usize, usize) {
        match outcome {
            SaveWorkBuddyModelsOutcome::Saved {
                revision,
                model_count,
                created_entries,
                updated_entries,
                ..
            } => (revision, model_count, created_entries, updated_entries),
            other => panic!("expected a saved outcome, got {other:?}"),
        }
    }

    fn overwrite(outcome: SaveWorkBuddyModelsOutcome) -> (String, Vec<String>) {
        match outcome {
            SaveWorkBuddyModelsOutcome::OverwriteConfirmationRequired {
                token,
                existing_ids,
            } => (token, existing_ids),
            other => panic!("expected an overwrite confirmation, got {other:?}"),
        }
    }

    #[test]
    fn first_save_creates_an_object_root_without_a_backup_and_with_managed_fields() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        let (_, model_count, created_entries, updated_entries) =
            saved(save_workbuddy_models_at_locked(&paths, &request(None)).unwrap());

        assert_eq!((model_count, created_entries, updated_entries), (1, 1, 0));
        assert!(
            !paths.backup.exists(),
            "first creation must not create a backup"
        );
        let root = read_json(&paths);
        let model = root["models"][0].as_object().unwrap();
        assert_eq!(model.get("id"), Some(&Value::String("model-a".to_string())));
        assert_eq!(
            model.get("apiKey"),
            Some(&Value::String("TEST-SECRET-WORKBUDDY-KEY".to_string()))
        );
        assert_eq!(
            model.get("url"),
            Some(&Value::String("https://api.example.test/v1".to_string()))
        );
        assert_eq!(model.get("supportsToolCall"), Some(&Value::Bool(true)));
    }

    #[test]
    fn save_rejects_a_model_id_containing_the_trimmed_api_key_without_writing() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        let credential = "TEST-SECRET-MODEL-ID";
        let mut request = request(None);
        request.api_key = format!("  {credential}  ");
        request.selected_model_ids = vec![format!(" prefix-{credential}-suffix ")];

        let error = save_workbuddy_models_at_locked(&paths, &request).unwrap_err();
        let serialized = serde_json::to_string(&error.to_dto()).unwrap();
        assert_eq!(error.code(), WorkBuddyErrorCode::ConfigInvalidEntry);
        assert!(!serialized.contains(credential));
        assert!(!paths.models.exists());
    }

    #[test]
    fn save_rejects_a_document_over_the_read_limit_without_writing() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        let mut request = request(None);
        request.manual_model_ids =
            vec!["m".repeat(super::super::document::MAX_CONFIG_BYTES as usize)];

        let error = save_workbuddy_models_at_locked(&paths, &request).unwrap_err();

        assert_eq!(error.code(), WorkBuddyErrorCode::ConfigWriteFailed);
        assert!(!paths.models.exists());
        assert!(!paths.backup.exists());
        assert!(!paths.directory.exists());
    }

    #[test]
    fn array_root_round_trips_unknown_fields_and_stays_an_array() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(&paths, r#"[{"id":"old","unknown":{"kept":true}}]"#);
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut request = request(revision);
        request.selected_model_ids = vec!["new".to_string()];

        saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        let root = read_json(&paths);
        let models = root.as_array().expect("legacy root must remain an array");
        assert_eq!(models[0]["unknown"], serde_json::json!({"kept": true}));
        assert_eq!(models[1]["id"], "new");
    }

    #[test]
    fn object_root_missing_models_adds_only_models_and_preserves_top_level_order_and_values() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(&paths, r#"{"theme":"dark","future":{"kept":true}}"#);
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;

        saved(save_workbuddy_models_at_locked(&paths, &request(revision)).unwrap());
        let root = read_json(&paths);
        assert_eq!(root["theme"], "dark");
        assert_eq!(root["future"], serde_json::json!({"kept": true}));
        assert_eq!(root["models"][0]["id"], "model-a");
    }

    #[test]
    fn existing_object_and_model_key_order_survive_a_non_conflicting_append() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(
            &paths,
            r#"{"first":1,"models":[{"id":"old","z":true,"a":{"kept":1}}],"last":2}"#,
        );
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut request = request(revision);
        request.selected_model_ids = vec!["new".to_string()];

        saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        let serialized = String::from_utf8(fs::read(&paths.models).unwrap()).unwrap();
        let root_first = serialized.find("\"first\"").unwrap();
        let root_models = serialized.find("\"models\"").unwrap();
        let root_last = serialized.find("\"last\"").unwrap();
        let model_id = serialized.find("\"id\": \"old\"").unwrap();
        let model_z = serialized.find("\"z\": true").unwrap();
        let model_a = serialized.find("\"a\"").unwrap();
        assert!(root_first < root_models && root_models < root_last);
        assert!(model_id < model_z && model_z < model_a);
    }

    #[test]
    fn status_and_id_projection_are_deidentified_unique_and_consistent() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(
            &paths,
            r#"{"models":[{"id":" model-a ","apiKey":"first"},{"id":"model-a","apiKey":"second"},{"id":"Model-A"}]}"#,
        );

        let status = get_workbuddy_status_at(&paths).unwrap();
        let ids = get_workbuddy_model_ids_at(&paths).unwrap();
        let serialized_status = serde_json::to_string(&status).unwrap();
        assert_eq!(status.path, crate::config::display_user_path(&paths.models));
        assert_eq!(
            status.backup_path,
            crate::config::display_user_path(&paths.backup)
        );
        assert_eq!(status.format, WorkBuddyConfigFormat::ObjectRoot);
        assert_eq!(status.model_count, 2);
        assert_eq!(ids.ids, ["model-a", "Model-A"]);
        assert_eq!(ids.revision, status.revision);
        assert!(!serialized_status.contains("first"));
        assert!(!serialized_status.contains("model-a"));
    }

    #[test]
    fn malicious_local_document_never_reaches_status_or_model_id_dtos() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        let credential = "TEST-SECRET-LOCAL-DOCUMENT-KEY";
        write_models(
            &paths,
            &serde_json::json!({
                "models": [
                    { "id": "safe-model", "apiKey": credential },
                    { "id": format!("prefix-{credential}-suffix"), "apiKey": "other-key" }
                ]
            })
            .to_string(),
        );

        for error in [
            get_workbuddy_status_at(&paths).unwrap_err(),
            get_workbuddy_model_ids_at(&paths).unwrap_err(),
        ] {
            let serialized = serde_json::to_string(&error.to_dto()).unwrap();
            assert_eq!(error.code(), WorkBuddyErrorCode::ConfigInvalidEntry);
            assert!(!serialized.contains(credential));
        }
    }

    #[test]
    fn invalid_documents_fail_without_backup_or_primary_repair() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        for (contents, expected_code) in [
            (r#""root""#, WorkBuddyErrorCode::ConfigRootUnsupported),
            (r#"{"models":{}}"#, WorkBuddyErrorCode::ConfigModelsNotArray),
            (
                r#"{"models":[{"id":"ok"},7]}"#,
                WorkBuddyErrorCode::ConfigInvalidEntry,
            ),
            (r#"[{"id":"  "}]"#, WorkBuddyErrorCode::ConfigInvalidEntry),
        ] {
            write_models(&paths, contents);
            let before = fs::read(&paths.models).unwrap();
            let error = save_workbuddy_models_at_locked(&paths, &request(None)).unwrap_err();
            assert_eq!(error.code(), expected_code);
            assert_eq!(fs::read(&paths.models).unwrap(), before);
            assert!(!paths.backup.exists());
            let _ = fs::remove_file(&paths.models);
        }
    }

    #[test]
    fn existing_ids_require_one_aggregate_confirmation_and_do_not_write_at_preflight() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(&paths, r#"[{"id":"a"},{"id":"b"}]"#);
        let before = fs::read(&paths.models).unwrap();
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut request = request(revision);
        request.selected_model_ids = vec!["b".to_string(), "c".to_string(), "a".to_string()];

        let (_, existing_ids) =
            overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        assert_eq!(existing_ids, ["b", "a"]);
        assert_eq!(fs::read(&paths.models).unwrap(), before);
        assert!(!paths.backup.exists());
    }

    #[test]
    fn confirmed_mixed_save_updates_all_historical_matches_and_preserves_every_other_field() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(
            &paths,
            r#"{"models":[
                {"id":" model-a ","url":"old-1","apiKey":"first","name":"kept-1","onlyReasoning":true,"reasoning":{"future":1},"future":"one"},
                {"id":"other","future":"untouched"},
                {"id":"model-a","url":"old-2","apiKey":"second","vendor":"kept-2","maxInputTokens":99,"future":"two"}
            ]}"#,
        );
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut request = request(revision);
        request.selected_model_ids = vec!["model-a".to_string(), "new".to_string()];

        let (token, existing_ids) =
            overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        assert_eq!(existing_ids, ["model-a"]);
        request.overwrite_token = Some(token);
        let (_, _, created_entries, updated_entries) =
            saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        assert_eq!((created_entries, updated_entries), (1, 2));

        let root = read_json(&paths);
        let models = root["models"].as_array().unwrap();
        assert_eq!(models.len(), 4);
        assert_eq!(models[0]["id"], " model-a ");
        assert_eq!(models[0]["url"], "https://api.example.test/v1");
        assert_eq!(models[0]["apiKey"], "TEST-SECRET-WORKBUDDY-KEY");
        assert_eq!(models[0]["name"], "kept-1");
        assert_eq!(models[0]["onlyReasoning"], true);
        assert_eq!(models[0]["reasoning"], serde_json::json!({"future": 1}));
        assert_eq!(
            models[1],
            serde_json::json!({"id":"other","future":"untouched"})
        );
        assert_eq!(models[2]["vendor"], "kept-2");
        assert_eq!(models[2]["maxInputTokens"], 99);
        assert_eq!(models[3]["id"], "new");
    }

    #[test]
    fn empty_key_preserves_each_existing_key_unless_explicitly_cleared() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(
            &paths,
            r#"[{"id":"model-a","apiKey":"first-key"},{"id":"model-a","apiKey":"second-key"}]"#,
        );
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut request = request(revision);
        request.api_key.clear();
        request.allow_no_api_key = true;
        let (token, _) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        request.overwrite_token = Some(token);
        let (revision, ..) = saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        let kept = read_json(&paths);
        assert_eq!(kept[0]["apiKey"], "first-key");
        assert_eq!(kept[1]["apiKey"], "second-key");

        request.expected_revision = Some(revision);
        request.clear_existing_api_keys = true;
        request.overwrite_token = None;
        let (token, _) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        request.overwrite_token = Some(token);
        saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        let cleared = read_json(&paths);
        assert_eq!(cleared[0]["apiKey"], "");
        assert_eq!(cleared[1]["apiKey"], "");
    }

    #[test]
    fn available_models_follows_the_three_object_root_branches_without_migration() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);

        for (contents, expected) in [
            (r#"{"models":[]}"#, None),
            (
                r#"{"models":[],"availableModels":[]}"#,
                Some(serde_json::json!([])),
            ),
            (
                r#"{"models":[],"availableModels":["old","model-a"]}"#,
                Some(serde_json::json!(["old", "model-a"])),
            ),
        ] {
            write_models(&paths, contents);
            let revision = get_workbuddy_status_at(&paths).unwrap().revision;
            let mut request = request(revision);
            request.selected_model_ids = vec!["model-a".to_string(), "model-b".to_string()];
            saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
            let root = read_json(&paths);
            match expected {
                None => assert!(root.get("availableModels").is_none()),
                Some(Value::Array(items)) if items.is_empty() => {
                    assert_eq!(root["availableModels"], serde_json::json!([]));
                }
                Some(Value::Array(_)) => assert_eq!(
                    root["availableModels"],
                    serde_json::json!(["old", "model-a", "model-b"])
                ),
                Some(_) => unreachable!(),
            }
        }

        write_models(&paths, r#"[{"id":"old"}]"#);
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut request = request(revision);
        request.selected_model_ids = vec!["new".to_string()];
        saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        assert!(read_json(&paths).get("availableModels").is_none());
    }

    #[test]
    fn delete_only_save_removes_existing_ids_without_url_or_key() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(
            &paths,
            r#"{"models":[{"id":"keep-me"},{"id":"drop-me"}],"availableModels":["keep-me","drop-me"]}"#,
        );
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut request = request(revision);
        request.base_url.clear();
        request.api_key.clear();
        request.selected_model_ids.clear();
        request.removed_model_ids = vec!["drop-me".to_string()];

        let (token, existing_ids) =
            overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        assert_eq!(existing_ids, ["drop-me"]);
        request.overwrite_token = Some(token);
        let (_, model_count, created_entries, updated_entries) =
            saved(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        assert_eq!((model_count, created_entries, updated_entries), (1, 0, 0));

        let root = read_json(&paths);
        assert_eq!(root["models"], serde_json::json!([{ "id": "keep-me" }]));
        assert_eq!(root["availableModels"], serde_json::json!(["keep-me"]));
    }

    #[test]
    fn overlapping_removed_and_target_ids_fail_closed_without_a_write() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(&paths, r#"[{"id":"model-a"}]"#);
        let before = fs::read(&paths.models).unwrap();
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut request = request(revision);
        request.removed_model_ids = vec!["model-a".to_string()];
        let error = save_workbuddy_models_at_locked(&paths, &request).unwrap_err();
        assert_eq!(error.code(), WorkBuddyErrorCode::ConfigInvalidEntry);
        assert_eq!(fs::read(&paths.models).unwrap(), before);
        assert!(!paths.backup.exists());
    }

    #[test]
    fn invalid_available_models_aborts_without_backup_or_primary_write() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        for contents in [
            r#"{"models":[],"availableModels":{}}"#,
            r#"{"models":[],"availableModels":["valid",2]}"#,
        ] {
            write_models(&paths, contents);
            let before = fs::read(&paths.models).unwrap();
            let revision = get_workbuddy_status_at(&paths).unwrap().revision;
            let error = save_workbuddy_models_at_locked(&paths, &request(revision)).unwrap_err();
            assert_eq!(error.code(), WorkBuddyErrorCode::ConfigInvalidEntry);
            assert_eq!(fs::read(&paths.models).unwrap(), before);
            assert!(!paths.backup.exists());
            let _ = fs::remove_file(&paths.models);
        }
    }

    #[test]
    fn overwrite_token_is_one_time_binds_the_full_normalized_request_and_detects_concurrency() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(&paths, r#"[{"id":"model-a","apiKey":"old"}]"#);
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let request = request(revision);
        let before = fs::read(&paths.models).unwrap();

        let (token, _) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        let mut key_changed = request.clone();
        key_changed.api_key = "another-secret".to_string();
        key_changed.overwrite_token = Some(token.clone());
        assert_eq!(
            save_workbuddy_models_at_locked(&paths, &key_changed)
                .unwrap_err()
                .code(),
            WorkBuddyErrorCode::OverwriteTokenInvalid
        );
        assert_eq!(fs::read(&paths.models).unwrap(), before);

        let mut consumed = request.clone();
        consumed.overwrite_token = Some(token);
        assert_eq!(
            save_workbuddy_models_at_locked(&paths, &consumed)
                .unwrap_err()
                .code(),
            WorkBuddyErrorCode::OverwriteTokenInvalid
        );

        let (token, _) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        fs::write(
            &paths.models,
            r#"[{"id":"model-a","apiKey":"externally-rotated"}]"#,
        )
        .unwrap();
        let mut concurrent = request.clone();
        concurrent.overwrite_token = Some(token.clone());
        assert_eq!(
            save_workbuddy_models_at_locked(&paths, &concurrent).unwrap(),
            SaveWorkBuddyModelsOutcome::ConcurrentModification
        );
        assert_eq!(
            save_workbuddy_models_at_locked(&paths, &concurrent)
                .unwrap_err()
                .code(),
            WorkBuddyErrorCode::OverwriteTokenInvalid
        );
        assert!(!paths.backup.exists());
    }

    #[test]
    fn expired_overwrite_token_is_rejected_without_a_write() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(&paths, r#"[{"id":"model-a"}]"#);
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let request = request(revision);
        let (token, _) = overwrite(save_workbuddy_models_at_locked(&paths, &request).unwrap());
        expire_overwrite_token_for_test(&token);
        let before = fs::read(&paths.models).unwrap();
        let mut confirmation = request;
        confirmation.overwrite_token = Some(token);

        assert_eq!(
            save_workbuddy_models_at_locked(&paths, &confirmation)
                .unwrap_err()
                .code(),
            WorkBuddyErrorCode::OverwriteTokenExpired
        );
        assert_eq!(fs::read(&paths.models).unwrap(), before);
    }

    #[test]
    fn revision_is_opaque_and_any_api_key_only_change_becomes_a_concurrent_outcome() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        let original = br#"[{"id":"model-a","apiKey":"correct-horse-battery-staple"}]"#;
        write_models(&paths, std::str::from_utf8(original).unwrap());
        let stale_revision = get_workbuddy_status_at(&paths).unwrap().revision.unwrap();
        assert_ne!(stale_revision, format!("{:x}", Sha256::digest(original)));

        fs::write(
            &paths.models,
            r#"[{"id":"model-a","apiKey":"externally-rotated"}]"#,
        )
        .unwrap();
        let before = fs::read(&paths.models).unwrap();
        assert_eq!(
            save_workbuddy_models_at_locked(&paths, &request(Some(stale_revision))).unwrap(),
            SaveWorkBuddyModelsOutcome::ConcurrentModification
        );
        assert_eq!(fs::read(&paths.models).unwrap(), before);
        assert!(!paths.backup.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn external_edit_after_initial_revision_check_is_not_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(&paths, r#"[{"id":"model-a","apiKey":"old-key"}]"#);
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let external = br#"[{"id":"model-a","apiKey":"editor-key","note":"external"}]"#.to_vec();
        let _clear_hook = WorkbuddyPrecommitReplacementGuard;
        WORKBUDDY_PRECOMMIT_REPLACEMENT.with(|slot| {
            *slot.borrow_mut() = Some(external.clone());
        });
        let mut save_request = request(revision);
        save_request.selected_model_ids = vec!["model-b".to_string()];

        assert_eq!(
            save_workbuddy_models_at_locked(&paths, &save_request).unwrap(),
            SaveWorkBuddyModelsOutcome::ConcurrentModification
        );
        assert_eq!(fs::read(&paths.models).unwrap(), external);
        assert!(!paths.backup.exists());
    }

    #[test]
    fn backup_is_the_immediately_previous_file_and_failed_backup_keeps_primary() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        write_models(&paths, r#"[{"id":"old"}]"#);
        let original = fs::read(&paths.models).unwrap();
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut first = request(revision);
        first.selected_model_ids = vec!["first".to_string()];
        saved(save_workbuddy_models_at_locked(&paths, &first).unwrap());
        assert_eq!(fs::read(&paths.backup).unwrap(), original);

        let before = fs::read(&paths.models).unwrap();
        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let _ = fs::remove_file(&paths.backup);
        fs::create_dir(&paths.backup).unwrap();
        let error = save_workbuddy_models_at_locked(&paths, &request(revision)).unwrap_err();
        assert_eq!(error.code(), WorkBuddyErrorCode::ConfigBackupFailed);
        assert_eq!(fs::read(&paths.models).unwrap(), before);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn concurrent_snapshot_saves_are_serialized_and_the_losing_revision_is_not_written() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        let (first, second) = tokio::join!(
            save_workbuddy_models_at(paths.clone(), request(None)),
            save_workbuddy_models_at(paths.clone(), request(None)),
        );

        let outcomes = [first.unwrap(), second.unwrap()];
        assert!(outcomes.iter().any(|outcome| matches!(
            outcome,
            SaveWorkBuddyModelsOutcome::Saved {
                snapshot_id: Some(_),
                ..
            }
        )));
        assert!(outcomes
            .iter()
            .any(|outcome| matches!(outcome, SaveWorkBuddyModelsOutcome::ConcurrentModification)));
        assert_eq!(read_json(&paths)["models"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn error_and_success_dtos_never_serialize_the_request_api_key() {
        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        let request = request(None);
        let outcome = save_workbuddy_models_at_locked(&paths, &request).unwrap();
        let serialized_outcome = serde_json::to_string(&outcome).unwrap();
        assert!(!serialized_outcome.contains("TEST-SECRET-WORKBUDDY-KEY"));

        let error = WorkBuddyError::new(WorkBuddyErrorCode::ConfigNoTargetModels).to_dto();
        assert!(!serde_json::to_string(&error)
            .unwrap()
            .contains("TEST-SECRET-WORKBUDDY-KEY"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_replacement_never_deletes_an_existing_target() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("models.json");
        fs::create_dir(&target).unwrap();

        assert!(write_credential_file_atomically(&target, b"new").is_err());
        assert!(
            target.is_dir(),
            "replacement failure must preserve the target"
        );
        assert!(
            fs::read_dir(temp.path()).unwrap().all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".tmp.")),
            "failed replacement must clean the same-directory temporary file"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn credential_files_are_created_with_user_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let paths = paths(&temp);
        saved(save_workbuddy_models_at_locked(&paths, &request(None)).unwrap());
        assert_eq!(
            fs::metadata(&paths.models).unwrap().permissions().mode() & 0o077,
            0
        );

        let revision = get_workbuddy_status_at(&paths).unwrap().revision;
        let mut next = request(revision);
        next.selected_model_ids = vec!["model-b".to_string()];
        saved(save_workbuddy_models_at_locked(&paths, &next).unwrap());
        assert_eq!(
            fs::metadata(&paths.backup).unwrap().permissions().mode() & 0o077,
            0
        );
    }
}
