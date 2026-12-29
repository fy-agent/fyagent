//! Private files are independent of the business database and its backups.
//! A pending generation describes exactly two allowed byte images. After a
//! crash we can commit the matching one without guessing or exposing a key.
use super::{
    crypto::{json, Document},
    VaultError,
};
use crate::{
    config,
    services::change_snapshot::{check_private_file, private_lease, PrivateLease},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const GUARD: &str = "security.json";
const DATA: &str = "vault.json";
const LIMIT: u64 = 16 * 1024 * 1024;
pub(super) const DEFAULT_IDLE_SECONDS: u64 = 900;
pub(super) const MIN_IDLE_SECONDS: u64 = 60;
pub(super) const MAX_IDLE_SECONDS: u64 = 3600;
type Hash = [u8; 32];

fn default_idle_seconds() -> u64 {
    DEFAULT_IDLE_SECONDS
}

pub(in crate::services::secret) struct PrivateFiles {
    path: PathBuf,
    parent: config::Parent,
    _lease: PrivateLease,
}

// Keep only filesystem work inside the same verified user scope as the
// private directory. Never hold it across cryptography or provider callbacks.
fn as_store_user<T>(operation: impl FnOnce() -> Result<T, VaultError>) -> Result<T, VaultError> {
    crate::services::change_snapshot::as_user(|| Ok(operation()))
        .map_err(|_| VaultError::Storage)?
}

impl PrivateFiles {
    pub(in crate::services::secret) fn open(path: &Path) -> Result<Self, VaultError> {
        as_store_user(|| {
            #[cfg(test)]
            crate::services::change_snapshot::assert_user_scope();
            config::validate_user_file_path(&path.join(DATA)).map_err(|_| VaultError::Storage)?;
            let lease = private_lease(path).map_err(|e| match e {
                crate::error::AppError::Io { source, .. }
                    if source.kind() == std::io::ErrorKind::WouldBlock
                        || source.raw_os_error() == Some(32) =>
                {
                    VaultError::Busy
                }
                _ => VaultError::Storage,
            })?;
            let parent = config::Parent::open(path, false).map_err(|_| VaultError::Storage)?;
            Ok(Self {
                path: path.to_owned(),
                parent,
                _lease: lease,
            })
        })
    }
    fn checked(&self, name: &str) -> Result<PathBuf, VaultError> {
        #[cfg(test)]
        crate::services::change_snapshot::assert_user_scope();
        self.parent
            .verify(&self.path)
            .map_err(|_| VaultError::Storage)?;
        let path = self.path.join(name);
        check_private_file(&path).map_err(|_| VaultError::Storage)?;
        Ok(path)
    }
    pub(in crate::services::secret) fn read(
        &self,
        name: &str,
    ) -> Result<Option<Vec<u8>>, VaultError> {
        as_store_user(|| self.read_owned(name))
    }
    fn read_owned(&self, name: &str) -> Result<Option<Vec<u8>>, VaultError> {
        let path = self.checked(name)?;
        let data = config::read_user_file_limited(&path, LIMIT).map_err(|_| VaultError::Storage)?;
        self.checked(name)?;
        Ok(data)
    }
    pub(in crate::services::secret) fn set(
        &self,
        name: &str,
        bytes: &[u8],
    ) -> Result<(), VaultError> {
        as_store_user(|| {
            if bytes.len() as u64 > LIMIT {
                return Err(VaultError::Storage);
            }
            let path = self.checked(name)?;
            // Atomic, 0600 from creation, fsync, no rolling backup or undo sidecar.
            config::write_vault_file(&path, bytes, check_private_file)
                .map_err(|_| VaultError::Storage)?;
            if self.read_owned(name)?.as_deref() != Some(bytes) {
                return Err(VaultError::Integrity);
            }
            Ok(())
        })
    }
    pub(in crate::services::secret) fn remove(
        &self,
        name: &str,
        expected: &[u8],
    ) -> Result<(), VaultError> {
        as_store_user(|| {
            let path = self.checked(name)?;
            let id = self
                .parent
                .identity(&path)
                .map_err(|_| VaultError::Storage)?
                .ok_or(VaultError::Stale)?;
            if self.read_owned(name)?.as_deref() != Some(expected) {
                return Err(VaultError::Stale);
            }
            self.parent
                .remove_checked(&path, id)
                .map_err(|_| VaultError::Storage)?;
            if self.read_owned(name)?.is_some() {
                return Err(VaultError::Storage);
            }
            Ok(())
        })
    }
    // High-water markers are append-only and independent from both the
    // encrypted file and its replaceable metadata. Reject a gap or rollback.
    fn epoch(&self) -> Result<u64, VaultError> {
        as_store_user(|| {
            #[cfg(test)]
            crate::services::change_snapshot::assert_user_scope();
            let mut max = 1;
            let mut count = 1u64;
            for entry in std::fs::read_dir(&self.path).map_err(|_| VaultError::Storage)? {
                let name = entry.map_err(|_| VaultError::Storage)?.file_name();
                if let Some(s) = name
                    .to_str()
                    .and_then(|s| s.strip_prefix("epoch-"))
                    .and_then(|s| s.strip_suffix(".revoked"))
                {
                    let value = s.parse::<u64>().map_err(|_| VaultError::Integrity)?;
                    if value < 2
                        || s != value.to_string()
                        || self.read_owned(&marker(value))?.as_deref()
                            != Some(value.to_be_bytes().as_slice())
                    {
                        return Err(VaultError::Integrity);
                    }
                    max = max.max(value);
                    count = count.checked_add(1).ok_or(VaultError::Integrity)?;
                }
            }
            if count != max {
                return Err(VaultError::Integrity);
            }
            Ok(max)
        })
    }
}

fn marker(epoch: u64) -> String {
    format!("epoch-{epoch}.revoked")
}
fn hash(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Generation {
    epoch: u64,
    revision: u64,
    operation_id: Option<String>,
    digest: Option<Hash>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Guard {
    current: Generation,
    pending: Option<Generation>,
    failures: u32,
    retry_at: u64,
    #[serde(default = "default_idle_seconds")]
    idle_seconds: u64,
}
impl Default for Guard {
    fn default() -> Self {
        Self {
            current: Generation {
                epoch: 1,
                revision: 0,
                operation_id: None,
                digest: None,
            },
            pending: None,
            failures: 0,
            retry_at: 0,
            idle_seconds: DEFAULT_IDLE_SECONDS,
        }
    }
}

pub(super) struct Transaction {
    pub(super) files: PrivateFiles,
    guard: Guard,
    pub(super) document: Option<Document>,
}

impl Transaction {
    pub(super) fn open(path: &Path) -> Result<Self, VaultError> {
        let files = PrivateFiles::open(path)?;
        let guard = match files.read(GUARD)? {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| VaultError::Integrity)?,
            None if files.read(DATA)?.is_none() && files.epoch()? == 1 => Guard::default(),
            None => return Err(VaultError::Integrity),
        };
        let mut txn = Self {
            files,
            guard,
            document: None,
        };
        txn.reconcile()?;
        Ok(txn)
    }
    pub(super) fn revision(&self) -> u64 {
        self.guard.current.revision
    }
    pub(super) fn epoch(&self) -> u64 {
        self.guard.current.epoch
    }
    pub(super) fn check(&self, operation: &str, expected: u64) -> Result<(), VaultError> {
        super::validate_operation(operation)?;
        if self
            .document
            .as_ref()
            .is_some_and(|d| d.migration.is_some())
        {
            return Err(VaultError::MigrationPending);
        }
        if self.revision() != expected
            || self.guard.current.operation_id.as_deref() == Some(operation)
        {
            return Err(VaultError::Stale);
        }
        Ok(())
    }
    pub(super) fn save_guard(&self) -> Result<(), VaultError> {
        self.files.set(GUARD, &json(&self.guard)?)
    }
    pub(super) fn idle_seconds(&self) -> u64 {
        self.guard
            .idle_seconds
            .clamp(MIN_IDLE_SECONDS, MAX_IDLE_SECONDS)
    }
    pub(super) fn set_idle_seconds(&mut self, seconds: u64) -> Result<(), VaultError> {
        if !(MIN_IDLE_SECONDS..=MAX_IDLE_SECONDS).contains(&seconds) {
            return Err(VaultError::InvalidInput);
        }
        self.guard.idle_seconds = seconds;
        self.save_guard()
    }
    pub(super) fn remaining(&self, now: u64) -> u64 {
        self.guard.retry_at.saturating_sub(now)
    }
    // Reserve before running the KDF. A killed process or a failed write cannot
    // grant extra attempts; a verified unlock clears the reservation.
    pub(super) fn reserve_attempt(&mut self, now: u64) -> Result<(), VaultError> {
        if self.remaining(now) > 0 {
            return Err(VaultError::Cooldown);
        }
        let n = self.guard.failures.saturating_add(1);
        self.guard.failures = n;
        self.guard.retry_at = if n >= 5 {
            now.saturating_add((30u64 << (n - 5).min(6)).min(1800))
        } else {
            0
        };
        self.save_guard()
    }
    pub(super) fn clear_attempts(&mut self) -> Result<(), VaultError> {
        self.guard.failures = 0;
        self.guard.retry_at = 0;
        self.save_guard()
    }
    fn reconcile(&mut self) -> Result<(), VaultError> {
        let mut data = self.files.read(DATA)?;
        let digest = data.as_deref().map(hash);
        let watermark = self.files.epoch()?;
        if let Some(next) = self.guard.pending.take() {
            let reset = next.digest.is_none();
            if Some(next.revision) != self.revision().checked_add(1)
                || Some(next.epoch) != self.epoch().checked_add(u64::from(reset))
                || (watermark != self.epoch() && !(reset && watermark == next.epoch))
                || next.operation_id.is_none()
            {
                return Err(VaultError::Integrity);
            }
            if reset {
                // A durable reset intent is irreversible. Write the revocation
                // before unlinking its matching image, including after a crash.
                if self.guard.current.digest.is_none()
                    || (digest.is_some() && digest != self.guard.current.digest)
                {
                    return Err(VaultError::Integrity);
                }
                if watermark != next.epoch {
                    self.files
                        .set(&marker(next.epoch), &next.epoch.to_be_bytes())?;
                }
                if let Some(old) = data.take() {
                    self.files.remove(DATA, &old)?;
                }
                self.guard.current = next;
                self.clear_attempts()?;
            } else if digest == next.digest {
                self.guard.current = next;
                self.save_guard()?;
            } else if digest == self.guard.current.digest {
                self.save_guard()?;
            } else {
                return Err(VaultError::Integrity);
            }
        } else if watermark != self.epoch() {
            return Err(VaultError::Stale);
        }
        if data.as_deref().map(hash) != self.guard.current.digest {
            return Err(VaultError::Integrity);
        }
        self.document = if let Some(bytes) = data {
            let doc: Document =
                serde_json::from_slice(&bytes).map_err(|_| VaultError::Integrity)?;
            doc.validate_header()?;
            if doc.epoch() != self.epoch()
                || doc.revision != self.revision()
                || Some(&doc.operation_id) != self.guard.current.operation_id.as_ref()
            {
                return Err(VaultError::Integrity);
            }
            Some(doc)
        } else {
            None
        };
        Ok(())
    }
    pub(super) fn commit(
        &mut self,
        operation: &str,
        doc: Option<&Document>,
    ) -> Result<(), VaultError> {
        let bytes = doc.map(json).transpose()?;
        let next = Generation {
            epoch: self
                .epoch()
                .checked_add(u64::from(doc.is_none()))
                .ok_or(VaultError::Integrity)?,
            revision: self
                .revision()
                .checked_add(1)
                .ok_or(VaultError::Integrity)?,
            operation_id: Some(operation.to_owned()),
            digest: bytes.as_deref().map(hash),
        };
        self.guard.pending = Some(next.clone());
        self.save_guard()?;
        if let Some(bytes) = bytes {
            if self.files.read(DATA)?.as_deref().map(hash) != self.guard.current.digest {
                return Err(VaultError::Stale);
            }
            self.files.set(DATA, &bytes)?;
        }
        self.reconcile()?;
        if self.guard.current != next {
            return Err(VaultError::Integrity);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_private_replacement_survives_reopen_without_extra_permissions() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("vault");
        let files = PrivateFiles::open(&path).unwrap();
        for generation in [1_u8, 2, 3] {
            files.set(DATA, &[generation]).unwrap();
            assert_eq!(files.read(DATA).unwrap(), Some(vec![generation]));
        }
        drop(files);
        let reopened = PrivateFiles::open(&path).unwrap();
        assert_eq!(reopened.read(DATA).unwrap(), Some(vec![3]));
    }

    #[test]
    fn precharged_backoff_caps_at_thirty_minutes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("vault");
        let mut now = 1;
        for delay in [0, 0, 0, 0, 30, 60, 120, 240, 480, 960, 1800, 1800] {
            let mut txn = Transaction::open(&path).unwrap();
            txn.reserve_attempt(now).unwrap();
            assert_eq!(txn.remaining(now), delay);
            now += delay;
        }
    }
    #[test]
    fn interrupted_reset_finishes_before_any_later_read() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("vault");
        let mut txn = Transaction::open(&path).unwrap();
        // A pending reset needs the previously admitted byte digest only.
        // Never unlock or parse an image after its deletion was authorized.
        let old = b"synthetic encrypted image";
        txn.files.set(DATA, old).unwrap();
        txn.guard.current.digest = Some(hash(old));
        txn.guard.pending = Some(Generation {
            epoch: 2,
            revision: 1,
            operation_id: Some(uuid::Uuid::new_v4().to_string()),
            digest: None,
        });
        txn.save_guard().unwrap();
        drop(txn);
        let txn = Transaction::open(&path).unwrap();
        assert_eq!(txn.epoch(), 2);
        assert!(txn.document.is_none() && txn.guard.pending.is_none());
        assert!(!path.join(DATA).exists());
        assert!(path.join(marker(2)).exists());
        drop(txn);
        std::fs::remove_file(path.join(marker(2))).unwrap();
        assert!(matches!(Transaction::open(&path), Err(VaultError::Stale)));
    }
    #[test]
    fn publication_before_rename_keeps_the_original_generation() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("vault");
        let mut txn = Transaction::open(&path).unwrap();
        txn.guard.pending = Some(Generation {
            epoch: 1,
            revision: 1,
            operation_id: Some(uuid::Uuid::new_v4().to_string()),
            digest: Some(hash(b"unpublished")),
        });
        txn.save_guard().unwrap();
        drop(txn);
        let txn = Transaction::open(&path).unwrap();
        assert_eq!(txn.revision(), 0);
        assert!(txn.document.is_none() && txn.guard.pending.is_none());
    }
    #[test]
    fn idle_seconds_persists_across_reopen_and_clamps_corrupt_values() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("vault");
        let mut txn = Transaction::open(&path).unwrap();
        assert_eq!(txn.idle_seconds(), DEFAULT_IDLE_SECONDS);
        assert_eq!(txn.set_idle_seconds(0), Err(VaultError::InvalidInput));
        assert_eq!(txn.set_idle_seconds(59), Err(VaultError::InvalidInput));
        assert_eq!(txn.set_idle_seconds(3601), Err(VaultError::InvalidInput));
        txn.set_idle_seconds(300).unwrap();
        drop(txn);

        let reopened = Transaction::open(&path).unwrap();
        assert_eq!(reopened.idle_seconds(), 300);
        let guard_path = path.join(GUARD);
        let raw = std::fs::read(&guard_path).unwrap();
        let mut parsed: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        drop(reopened);

        // Legacy guard without idleSeconds falls back to default (900).
        parsed.as_object_mut().unwrap().remove("idleSeconds");
        std::fs::write(&guard_path, serde_json::to_vec(&parsed).unwrap()).unwrap();
        assert_eq!(
            Transaction::open(&path).unwrap().idle_seconds(),
            DEFAULT_IDLE_SECONDS
        );

        // Corrupt out-of-range values clamp safely to [MIN, MAX].
        for (input, expected) in [(0u64, MIN_IDLE_SECONDS), (99_999u64, MAX_IDLE_SECONDS)] {
            parsed["idleSeconds"] = serde_json::json!(input);
            std::fs::write(&guard_path, serde_json::to_vec(&parsed).unwrap()).unwrap();
            assert_eq!(Transaction::open(&path).unwrap().idle_seconds(), expected);
        }
    }
}
