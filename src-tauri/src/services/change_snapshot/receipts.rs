//! Bounded, process-local replay of native write results. The renderer's
//! operation key alone is never sufficient: bind every typed input as well.
use crate::error::AppError;
use crate::services::batch_toggle::recorded::Proof as AssignmentProof;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::any::Any;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};
use zeroize::Zeroizing;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WriteRequest {
    pub operation_id: String,
    pub request_digest: String,
    pub target_id: String,
    pub expected_revision: String,
    pub preview_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Stage {
    Lock,
    PathPolicy,
    Snapshot,
    Backup,
    Write,
    Readback,
    Rollback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Confirmed,
    NotWritten,
    RollbackVerified,
    RollbackFailed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetReceipt {
    pub target_id: String,
    pub stage: Stage,
    pub reason: &'static str,
    pub outcome: Outcome,
    pub before_revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WithReceipt<T> {
    #[serde(flatten)]
    pub value: T,
    pub receipt: TargetReceipt,
}

impl TargetReceipt {
    pub fn failure(target: &str, stage: Stage, reason: &'static str, outcome: Outcome) -> Self {
        Self {
            target_id: target.to_owned(),
            stage,
            reason,
            outcome,
            before_revision: "unversioned".to_owned(),
            after_revision: None,
            snapshot_id: None,
        }
    }

    pub fn confirmed(target: &str, snapshot: Option<String>) -> Self {
        Self {
            snapshot_id: snapshot,
            ..Self::failure(target, Stage::Readback, "confirmed", Outcome::Confirmed)
        }
    }

    pub fn revisions(mut self, before: impl Into<String>, after: Option<String>) -> Self {
        self.before_revision = before.into();
        self.after_revision = after;
        self
    }

    pub(crate) fn from_io(
        target: &str,
        stage: Stage,
        source: &std::io::Error,
        outcome: Outcome,
    ) -> Self {
        if super::storage::lease_busy(source) || source.kind() == std::io::ErrorKind::WouldBlock {
            return Self::failure(target, Stage::Lock, "lock_unavailable", outcome);
        }
        let reason = match source.kind() {
            std::io::ErrorKind::PermissionDenied => "permission_denied",
            std::io::ErrorKind::StorageFull => "storage_full",
            _ => stage.reason(),
        };
        Self::failure(target, stage, reason, outcome)
    }

    pub fn from_error(target: &str, stage: Stage, error: &AppError, outcome: Outcome) -> Self {
        let mut stage = stage;
        let mut outcome = outcome;
        let reason = match error {
            AppError::Lock(_) => {
                stage = Stage::Lock;
                "lock_unavailable"
            }
            AppError::Conflict(_) => "external_change",
            AppError::InvalidInput(_) => "invalid_request",
            AppError::Io { source, .. } | AppError::IoContext { source, .. } => {
                return Self::from_io(target, stage, source, outcome);
            }
            AppError::Config(code) => match code.as_str() {
                "config_file_not_regular"
                | "config_directory_not_regular"
                | "config_file_path_invalid" => {
                    stage = Stage::PathPolicy;
                    "path_rejected"
                }
                "config_writer_unavailable" | "snapshot_lock_unavailable" => {
                    stage = Stage::Lock;
                    "lock_unavailable"
                }
                "config_external_change" => "external_change",
                "snapshot_compensation_incomplete" | "config_recovery_required" => {
                    stage = Stage::Rollback;
                    outcome = Outcome::RollbackFailed;
                    "rollback_failed"
                }
                "snapshot_store_permissions" => "permission_denied",
                "snapshot_unrecognized_store" => "snapshot_unrecognized_store",
                _ => stage.reason(),
            },
            _ => stage.reason(),
        };
        Self::failure(target, stage, reason, outcome)
    }
}

impl Stage {
    fn reason(self) -> &'static str {
        match self {
            Self::Lock => "lock_unavailable",
            Self::PathPolicy => "path_rejected",
            Self::Snapshot => "snapshot_failed",
            Self::Backup => "backup_failed",
            Self::Write => "write_failed",
            Self::Readback => "readback_failed",
            Self::Rollback => "rollback_failed",
        }
    }
}

struct Operation {
    id: String,
    digest: [u8; 32],
    reply: OnceLock<Result<Box<dyn Any + Send + Sync>, TargetReceipt>>,
}
static OPERATIONS: Mutex<VecDeque<Arc<Operation>>> = Mutex::new(VecDeque::new());

/// A simultaneous retry waits only for this operation's reply. No global
/// registry lock is held during filesystem, database, or worker operations.
pub fn execute_once<T: Clone + Send + Sync + 'static>(
    write: Option<&WriteRequest>,
    target: &str,
    input: impl Serialize,
    apply: impl FnOnce() -> T,
) -> Result<T, TargetReceipt> {
    let Some(request) = write else {
        return Ok(apply());
    };
    let reject =
        |reason| TargetReceipt::failure(target, Stage::PathPolicy, reason, Outcome::NotWritten);
    if request.target_id != target
        || [
            &request.operation_id,
            &request.request_digest,
            &request.expected_revision,
            &request.preview_id,
        ]
        .iter()
        .any(|value| value.is_empty() || value.len() > 512 || value.chars().any(char::is_control))
    {
        return Err(reject("invalid_request"));
    }
    let encoded = Zeroizing::new(
        serde_json::to_vec(&(request, input)).map_err(|_| reject("invalid_request"))?,
    );
    let digest: [u8; 32] = Sha256::digest(&*encoded).into();
    drop(encoded);
    let operation = {
        let mut cache = OPERATIONS.lock().map_err(|_| {
            TargetReceipt::failure(target, Stage::Lock, "lock_unavailable", Outcome::Unknown)
        })?;
        if let Some(existing) = cache.iter().find(|op| op.id == request.operation_id) {
            if existing.digest != digest {
                return Err(reject("operation_conflict"));
            }
            Arc::clone(existing)
        } else {
            if cache.len() >= 512 {
                let Some(index) = cache
                    .iter()
                    .position(|op| Arc::strong_count(op) == 1 && op.reply.get().is_some())
                else {
                    return Err(TargetReceipt::failure(
                        target,
                        Stage::Lock,
                        "lock_unavailable",
                        Outcome::NotWritten,
                    ));
                };
                cache.remove(index);
            }
            let operation = Arc::new(Operation {
                id: request.operation_id.clone(),
                digest,
                reply: OnceLock::new(),
            });
            cache.push_back(Arc::clone(&operation));
            operation
        }
    };
    let response = operation.reply.get_or_init(|| {
        use super::operation_journal::{self, Admission};
        let recheck = || {
            TargetReceipt::failure(
                target,
                Stage::Readback,
                "reconciliation_required",
                Outcome::Unknown,
            )
        };
        match operation_journal::reserve(&request.operation_id, &digest).map_err(|e| {
            TargetReceipt::from_error(target, Stage::Snapshot, &e, Outcome::NotWritten)
        })? {
            Admission::Conflict => return Err(reject("operation_conflict")),
            Admission::Reconcile => return Err(recheck()),
            Admission::Accepted => (),
        }
        let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Box::new(apply()) as Box<dyn Any + Send + Sync>
        }))
        .map_err(|_| {
            TargetReceipt::failure(target, Stage::Readback, "worker_failed", Outcome::Unknown)
        })?;
        operation_journal::complete(&request.operation_id, &digest).map_err(|_| recheck())?;
        Ok(value)
    });
    response
        .as_ref()
        .map_err(Clone::clone)?
        .downcast_ref::<T>()
        .cloned()
        .ok_or_else(|| reject("operation_conflict"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn request() -> WriteRequest {
        WriteRequest {
            operation_id: uuid::Uuid::new_v4().to_string(),
            request_digest: "single-submit".into(),
            target_id: "omp".into(),
            expected_revision: "missing|missing".into(),
            preview_id: "preview".into(),
        }
    }

    #[test]
    #[serial_test::serial]
    fn simultaneous_retries_execute_once_and_compare_native_payload() {
        let request = request();
        let count = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for _ in 0..8 {
                handles.push(scope.spawn(|| {
                    execute_once(Some(&request), "omp", "draft", || {
                        count.fetch_add(1, Ordering::SeqCst)
                    })
                    .unwrap()
                }));
            }
            for handle in handles {
                assert_eq!(handle.join().unwrap(), 0);
            }
        });
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(
            execute_once(Some(&request), "omp", "different", || 0usize)
                .unwrap_err()
                .reason,
            "operation_conflict"
        );
    }

    #[test]
    #[serial_test::serial]
    fn worker_failure_never_replays_a_write() {
        let request = request();
        let result = execute_once(Some(&request), "omp", (), || -> usize {
            panic!("injected")
        });
        assert_eq!(result.unwrap_err().outcome, Outcome::Unknown);
        assert_eq!(
            execute_once(Some(&request), "omp", (), || 1usize)
                .unwrap_err()
                .outcome,
            Outcome::Unknown
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_contention_is_a_lock_failure_without_changing_write_certainty() {
        use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};
        for code in [ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION] {
            let source = || std::io::Error::from_raw_os_error(code as i32);
            for (error, outcome) in [
                (AppError::io("SECRET", source()), Outcome::NotWritten),
                (
                    AppError::IoContext {
                        context: "SECRET".into(),
                        source: source(),
                    },
                    Outcome::Unknown,
                ),
            ] {
                assert_eq!(
                    TargetReceipt::from_error("workbuddy", Stage::Snapshot, &error, outcome),
                    TargetReceipt::failure("workbuddy", Stage::Lock, "lock_unavailable", outcome)
                );
            }
        }
    }

    #[test]
    fn receipt_contract_keeps_stages_and_excludes_paths_and_error_details() {
        for (stage, error, expected) in [
            (
                Stage::Lock,
                AppError::Lock("SECRET".into()),
                "lock_unavailable",
            ),
            (
                Stage::Write,
                AppError::Config("config_file_not_regular".into()),
                "path_rejected",
            ),
            (
                Stage::Snapshot,
                AppError::Database("SECRET".into()),
                "snapshot_failed",
            ),
            (
                Stage::Backup,
                AppError::io("SECRET", std::io::ErrorKind::PermissionDenied.into()),
                "permission_denied",
            ),
            (
                Stage::Write,
                AppError::io("SECRET", std::io::ErrorKind::StorageFull.into()),
                "storage_full",
            ),
            (
                Stage::Readback,
                AppError::Message("SECRET".into()),
                "readback_failed",
            ),
            (
                Stage::Write,
                AppError::Config("snapshot_compensation_incomplete".into()),
                "rollback_failed",
            ),
        ] {
            let receipt = TargetReceipt::from_error("omp", stage, &error, Outcome::NotWritten);
            let payload = serde_json::to_value(receipt).unwrap();
            assert_eq!(payload["reason"], expected);
            assert!(!payload.to_string().contains("SECRET"));
            assert!(payload.get("snapshotId").is_none());
            assert!(payload.get("afterRevision").is_none());
        }
    }
    #[test]
    #[serial_test::serial]
    fn losing_the_process_cache_must_not_repeat_an_existing_write() {
        let write = request();
        let calls = AtomicUsize::new(0);
        assert_eq!(
            execute_once(Some(&write), "omp", "synthetic-input", || calls
                .fetch_add(1, Ordering::SeqCst))
            .unwrap(),
            0
        );
        OPERATIONS
            .lock()
            .unwrap()
            .retain(|op| op.id != write.operation_id);
        let replay = execute_once(Some(&write), "omp", "synthetic-input", || {
            calls.fetch_add(1, Ordering::SeqCst)
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(replay.unwrap_err().outcome, Outcome::Unknown);
    }

    #[test]
    #[serial_test::serial]
    fn durable_operation_rejects_changed_native_input_without_exposing_it() {
        let write = request();
        assert_eq!(
            execute_once(Some(&write), "omp", "private-secret", || 1usize).unwrap(),
            1
        );
        OPERATIONS
            .lock()
            .unwrap()
            .retain(|op| op.id != write.operation_id);
        let refusal = execute_once(Some(&write), "omp", "different-input", || {
            panic!("must not run")
        })
        .unwrap_err();
        assert_eq!(refusal.reason, "operation_conflict");
        assert!(!serde_json::to_string(&refusal)
            .unwrap()
            .contains("private-secret"));
        let path = crate::services::change_snapshot::storage::directory().join("history.sqlite3");
        let db = std::fs::read(path).unwrap();
        assert!(!db
            .windows(b"private-secret".len())
            .any(|bytes| bytes == b"private-secret"));
    }
}

#[cfg(test)]
#[path = "recorded_tests.rs"]
mod recorded_tests;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ItemState {
    Unchanged,
    Confirmed,
    PendingVerification,
    Conflict,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OperationItem {
    pub index: usize,
    pub state: ItemState,
    pub committed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
}

pub struct OperationResult {
    pub snapshot_id: Option<String>,
    pub items: Vec<OperationItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OperationReceipt {
    // Private index encrypted by operation_journal; never part of the IPC receipt.
    #[serde(skip)]
    pub(crate) assignment: Option<AssignmentProof>,
    pub operation_id: String,
    pub request_digest: String,
    pub preview_id: String,
    pub target_id: String,
    pub state: ItemState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    pub submitted_count: usize,
    pub confirmed_net_changed_count: usize,
    pub pending_verification_count: usize,
    pub conflict_count: usize,
    pub failed_count: usize,
    pub items: Vec<OperationItem>,
}

fn uuid_v4(value: &str) -> bool {
    uuid::Uuid::try_parse(value)
        .is_ok_and(|id| id.get_version() == Some(uuid::Version::Random) && id.to_string() == value)
}

impl OperationResult {
    pub fn uniform(count: usize, state: ItemState) -> Self {
        Self {
            snapshot_id: None,
            items: (0..count)
                .map(|index| OperationItem {
                    index,
                    state,
                    committed: state == ItemState::Confirmed,
                    snapshot_id: None,
                })
                .collect(),
        }
    }

    fn checked(self, write: &WriteRequest, count: usize) -> Option<OperationReceipt> {
        use ItemState::*;
        if self.items.len() != count || self.snapshot_id.as_deref().is_some_and(|s| !uuid_v4(s)) {
            return None;
        }
        for (index, item) in self.items.iter().enumerate() {
            if item.index != index
                || item.snapshot_id.as_deref().is_some_and(|s| !uuid_v4(s))
                || (item.state != Confirmed && item.snapshot_id.is_some())
                || (item.state != PendingVerification
                    && item.committed != (item.state == Confirmed))
            {
                return None;
            }
        }
        let tally = |state| self.items.iter().filter(|i| i.state == state).count();
        let confirmed = tally(Confirmed);
        if self.snapshot_id.is_some() && confirmed == 0 {
            return None;
        }
        let state = [PendingVerification, Conflict, Failed, Confirmed, Unchanged]
            .into_iter()
            .find(|s| tally(*s) > 0)?;
        Some(OperationReceipt {
            assignment: None,
            operation_id: write.operation_id.clone(),
            request_digest: write.request_digest.clone(),
            preview_id: write.preview_id.clone(),
            target_id: write.target_id.clone(),
            state,
            snapshot_id: self.snapshot_id,
            submitted_count: count,
            confirmed_net_changed_count: confirmed,
            pending_verification_count: tally(PendingVerification),
            conflict_count: tally(Conflict),
            failed_count: tally(Failed),
            items: self.items,
        })
    }
}

/// Read-only lookup. A missing, legacy, unreadable or pending record never
/// grants permission to invoke a writer.
pub fn lookup_operation(id: &str) -> Result<Option<OperationReceipt>, AppError> {
    if !uuid_v4(id) {
        return Err(super::error("snapshot_operation_invalid"));
    }
    super::operation_journal::lookup(id)
}

/// Persist only the closed result shape. Sensitive native inputs participate
/// in the binding and are dropped before the native writer runs.
pub fn execute_recorded<I: Serialize>(
    write: &WriteRequest,
    target: &str,
    input: &[I],
    apply: impl FnOnce() -> Result<OperationResult, TargetReceipt>,
) -> Result<OperationReceipt, TargetReceipt> {
    execute_with_proof(write, target, input, None, |_| apply())
}

#[cfg(test)]
thread_local! {
    pub(super) static LOSE_CONFIG_RESULT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static STOP_BEFORE_ASSIGNMENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LOSE_ASSIGNMENT_RESULT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
pub(crate) fn stop_after_reserving_assignment() {
    STOP_BEFORE_ASSIGNMENT.set(true);
}
#[cfg(test)]
pub(crate) fn lose_next_assignment_result() {
    LOSE_ASSIGNMENT_RESULT.set(true);
}

pub(crate) fn execute_with_proof<I: Serialize>(
    write: &WriteRequest,
    target: &str,
    input: &[I],
    mut assignment: Option<AssignmentProof>,
    apply: impl FnOnce(&mut Option<AssignmentProof>) -> Result<OperationResult, TargetReceipt>,
) -> Result<OperationReceipt, TargetReceipt> {
    use super::operation_journal::{self, Admission};
    use ItemState::*;
    let reject =
        |reason| TargetReceipt::failure(target, Stage::PathPolicy, reason, Outcome::NotWritten);
    let unknown = || {
        TargetReceipt::failure(
            target,
            Stage::Readback,
            "reconciliation_required",
            Outcome::Unknown,
        )
    };
    let count = input.len();
    if !matches!(
        target,
        "mcp.bulk"
            | "skill.bulk"
            | "mcp.toggle"
            | "mcp.upsert"
            | "mcp.delete"
            | "prompt.upsert"
            | "prompt.enable"
            | "prompt.delete"
    ) || target != write.target_id
        || !uuid_v4(&write.operation_id)
        || !uuid_v4(&write.preview_id)
        || write.request_digest.len() != 64
        || !write
            .request_digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || write.expected_revision.trim().is_empty()
        || write.expected_revision.len() > 512
        || write.expected_revision.chars().any(char::is_control)
        || !(1..=512).contains(&count)
    {
        return Err(reject("invalid_request"));
    }
    let encoded = Zeroizing::new(
        serde_json::to_vec(&("recorded/v1", write, input))
            .map_err(|_| reject("invalid_request"))?,
    );
    let digest: [u8; 32] = Sha256::digest(&*encoded).into();
    drop(encoded);
    let exclusive = assignment
        .as_ref()
        .map(|_| super::storage::assignment_lease())
        .transpose();
    let contended = matches!(&exclusive, Err(AppError::Io { source, .. }) if super::storage::lease_busy(source));
    if exclusive.is_err() && !contended {
        return Err(unknown());
    }
    // Publish a terminal, unwritten receipt in the reservation transaction
    // when another process owns the writer. A retry with this ID can only
    // read that result. Never replace an existing receipt for a competing ID.
    let initial = if contended {
        Failed
    } else {
        PendingVerification
    };
    let mut pending = OperationResult::uniform(count, initial)
        .checked(write, count)
        .ok_or_else(unknown)?;
    pending.assignment = assignment.clone();
    let lookup = || {
        lookup_operation(&write.operation_id)
            .map_err(|_| unknown())?
            .ok_or_else(unknown)
    };
    match operation_journal::reserve_with_record(&write.operation_id, &digest, Some(&pending))
        .map_err(|_| unknown())?
    {
        Admission::Conflict => return Err(reject("operation_conflict")),
        Admission::Reconcile => return lookup(),
        Admission::Accepted if contended => return lookup(),
        Admission::Accepted => (),
    }
    #[cfg(test)]
    if assignment.is_some() && STOP_BEFORE_ASSIGNMENT.replace(false) {
        return Err(unknown());
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| apply(&mut assignment)))
        .map_err(|_| unknown())?
        .unwrap_or_else(|error| {
            let state = match error.outcome {
                Outcome::RollbackFailed | Outcome::Unknown | Outcome::Confirmed => {
                    PendingVerification
                }
                _ if error.reason == "external_change" => Conflict,
                _ => Failed,
            };
            OperationResult::uniform(count, state)
        });
    let mut reply = result.checked(write, count).ok_or_else(unknown)?;
    reply.assignment = assignment;
    #[cfg(test)]
    if (reply.assignment.is_some() && LOSE_ASSIGNMENT_RESULT.replace(false))
        || (reply.assignment.is_none() && LOSE_CONFIG_RESULT.replace(false))
    {
        return Err(unknown());
    }
    operation_journal::persist(&reply, &digest).map_err(|_| unknown())?;
    let observed = lookup()?;
    if reply != observed {
        return Err(unknown());
    }
    Ok(observed)
}
