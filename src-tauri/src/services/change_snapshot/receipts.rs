//! Bounded, process-local replay of native write results. The renderer's
//! operation key alone is never sufficient: bind every typed input as well.
use crate::error::AppError;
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
            AppError::Io { source, .. } | AppError::IoContext { source, .. } => match source.kind()
            {
                std::io::ErrorKind::PermissionDenied => "permission_denied",
                std::io::ErrorKind::StorageFull => "storage_full",
                std::io::ErrorKind::WouldBlock => {
                    stage = Stage::Lock;
                    "lock_unavailable"
                }
                _ => stage.reason(),
            },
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
