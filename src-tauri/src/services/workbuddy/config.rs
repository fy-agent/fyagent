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
mod tests;
