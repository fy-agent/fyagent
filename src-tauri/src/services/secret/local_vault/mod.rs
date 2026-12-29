//! The local and session stores intentionally do not implement SecretBackend.
//! They require an explicit route and cannot be selected by native-auth callers.
use super::{SecretErrorCode, SecretPurpose, SecretServiceError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VaultError {
    InvalidInput,
    ForbiddenPurpose,
    ConfirmationRequired,
    PassphraseTooShort,
    WrongPassphrase,
    Cooldown,
    Locked,
    AlreadyExists,
    Missing,
    Stale,
    Integrity,
    Storage,
    Busy,
    NativeLocked,
    NativeDenied,
    NativeMissing,
    NativeUnavailable,
    SessionDiskForbidden,
    #[cfg(any(target_os = "macos", test))]
    WrapKeyMissing,
    MigrationPending,
}

impl From<SecretServiceError> for VaultError {
    fn from(error: SecretServiceError) -> Self {
        match error.code() {
            SecretErrorCode::Locked => Self::NativeLocked,
            SecretErrorCode::PermissionDenied => Self::NativeDenied,
            SecretErrorCode::Missing => Self::NativeMissing,
            SecretErrorCode::BackendUnavailable => Self::NativeUnavailable,
            SecretErrorCode::AlreadyExists => Self::AlreadyExists,
            SecretErrorCode::VerifyFailed => Self::Integrity,
            SecretErrorCode::InputInvalid | SecretErrorCode::RefInvalid => Self::InvalidInput,
            _ => Self::Storage,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum AllowedPurpose {
    ApiKey,
    CustomHeaderSecret,
}

impl TryFrom<SecretPurpose> for AllowedPurpose {
    type Error = VaultError;
    fn try_from(purpose: SecretPurpose) -> Result<Self, Self::Error> {
        match purpose {
            SecretPurpose::CodexApiKey => Ok(Self::ApiKey),
            SecretPurpose::CustomHeaderSecret => Ok(Self::CustomHeaderSecret),
            _ => Err(VaultError::ForbiddenPurpose),
        }
    }
}

impl From<AllowedPurpose> for SecretPurpose {
    fn from(value: AllowedPurpose) -> Self {
        match value {
            AllowedPurpose::ApiKey => Self::CodexApiKey,
            AllowedPurpose::CustomHeaderSecret => Self::CustomHeaderSecret,
        }
    }
}

pub(super) mod crypto;
mod migration;
pub(crate) use crypto::VaultBinding;
pub(crate) use migration::PendingMigration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MigrationPosition {
    Local,
    Native,
    Conflict,
}

/// Each method completes a standalone read or short conditional write. Neither
/// may keep a DB transaction alive when returning to credential-store I/O.
pub(crate) trait MigrationTarget {
    fn current(
        &self,
        source: &VaultBinding,
        target: &SecretHandle,
    ) -> Result<MigrationPosition, VaultError>;
    fn switch(&self, source: &VaultBinding, target: &SecretHandle) -> Result<(), VaultError>;
}

pub(super) mod storage;
pub(crate) const MAX_IDLE_SECONDS: u64 = storage::MAX_IDLE_SECONDS;
pub(crate) const MIN_IDLE_SECONDS: u64 = storage::MIN_IDLE_SECONDS;

pub(super) fn validate_operation(operation: &str) -> Result<uuid::Uuid, VaultError> {
    let id = uuid::Uuid::parse_str(operation).map_err(|_| VaultError::InvalidInput)?;
    if id.get_version_num() != 4
        || id.get_variant() != uuid::Variant::RFC4122
        || id.to_string() != operation
    {
        return Err(VaultError::InvalidInput);
    }
    Ok(id)
}

use super::{backend::SecretMaterialCallback, SecretHandle, SecretMaterial};
use crypto::{Document, Key};
use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use storage::Transaction;
use zeroize::Zeroizing;

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum VaultState {
    Absent,
    Locked,
    Unlocked,
    Cooldown,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VaultStatus {
    pub(crate) state: VaultState,
    pub(crate) revision: u64,
    pub(crate) epoch: u64,
    pub(crate) entries: usize,
    pub(crate) retry_after_seconds: u64,
    pub(crate) idle_seconds: u64,
}

pub(crate) struct ResetPreview {
    pub(crate) confirmation_id: String,
    pub(crate) expected_revision: u64,
    pub(crate) bindings: Vec<VaultBinding>,
}

struct Open {
    key: Key,
    vault_id: String,
    epoch: u64,
    last_activity: Instant,
    last_wall: u64,
    wrapping_tag: [u8; 32],
}

struct State {
    open: Option<Open>,
    idle: Duration,
    confirmation: Option<(String, u64, String, Instant)>,
}

impl State {
    fn expire(&mut self, now: u64) {
        if let Some(active) = &self.open {
            if active.last_activity.elapsed() >= self.idle
                || now < active.last_wall
                || now.saturating_sub(active.last_wall) >= self.idle.as_secs()
            {
                self.open = None;
            }
        }
    }
    fn validate(&mut self, txn: &Transaction, now: u64) -> Result<(), VaultError> {
        self.expire(now);
        if let Some(active) = &self.open {
            let Some(doc) = &txn.document else {
                self.open = None;
                return Ok(());
            };
            if active.epoch != doc.epoch()
                || active.vault_id != doc.id()
                || active.wrapping_tag != doc.wrapping_tag()?
            {
                self.open = None;
            } else if let Err(error) = doc.verify(&active.key) {
                self.open = None;
                return Err(error);
            }
        }
        Ok(())
    }
    fn key(&self) -> Result<&Key, VaultError> {
        Ok(&self.open.as_ref().ok_or(VaultError::Locked)?.key)
    }
    fn status(&self, txn: &Transaction, now: u64) -> VaultStatus {
        let retry_after_seconds = txn.remaining(now);
        VaultStatus {
            state: if txn.document.is_none() {
                VaultState::Absent
            } else if retry_after_seconds > 0 {
                VaultState::Cooldown
            } else if self.open.is_some() {
                VaultState::Unlocked
            } else {
                VaultState::Locked
            },
            revision: txn.revision(),
            epoch: txn.epoch(),
            entries: txn.document.as_ref().map_or(0, Document::len),
            retry_after_seconds,
            idle_seconds: self.idle.as_secs(),
        }
    }
}

fn wall_clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(crate) struct LocalEncryptedVaultBackend {
    root: PathBuf,
    #[cfg(any(test, target_os = "macos"))]
    pub(crate) wrapped: Option<super::SharedWrapStore>,
    state: Mutex<State>,
    clock: fn() -> u64,
}

impl LocalEncryptedVaultBackend {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            #[cfg(any(test, target_os = "macos"))]
            wrapped: None,
            state: Mutex::new(State {
                open: None,
                idle: Duration::from_secs(storage::DEFAULT_IDLE_SECONDS),
                confirmation: None,
            }),
            clock: wall_clock,
        }
    }
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| {
            let mut s = e.into_inner();
            s.open = None;
            s.confirmation = None;
            s
        })
    }
    fn transaction(&self, s: &mut State) -> Result<Transaction, VaultError> {
        let txn = Transaction::open(&self.root).inspect_err(|_| s.open = None)?;
        s.idle = Duration::from_secs(txn.idle_seconds());
        s.validate(&txn, (self.clock)())?;
        Ok(txn)
    }
    pub(crate) fn lock(&self) {
        let mut s = self.state();
        s.open = None;
        s.confirmation = None;
    }
    pub(crate) fn lock_if_idle(&self) {
        self.state().expire((self.clock)());
    }
    pub(crate) fn user_activity(&self) {
        let now = (self.clock)();
        let mut s = self.state();
        s.expire(now);
        if let Some(active) = s.open.as_mut() {
            active.last_activity = Instant::now();
            active.last_wall = now;
        }
    }
    pub(crate) fn set_idle_seconds(&self, seconds: u64) -> Result<(), VaultError> {
        if !(MIN_IDLE_SECONDS..=MAX_IDLE_SECONDS).contains(&seconds) {
            return Err(VaultError::InvalidInput);
        }
        let mut s = self.state();
        let mut txn = self.transaction(&mut s)?;
        txn.set_idle_seconds(seconds)?;
        s.idle = Duration::from_secs(seconds);
        s.expire((self.clock)());
        Ok(())
    }
    // A passive observation must not open storage, acquire a file lock,
    // extend the idle deadline or expose any protected material.
    pub(crate) fn diagnostic_locked(&self) -> Option<bool> {
        let state = self.state.try_lock().ok()?;
        let Some(active) = &state.open else {
            return Some(true);
        };
        let now = (self.clock)();
        Some(
            active.last_activity.elapsed() >= state.idle
                || now < active.last_wall
                || now.saturating_sub(active.last_wall) >= state.idle.as_secs(),
        )
    }
    pub(crate) fn status(&self) -> Result<VaultStatus, VaultError> {
        let mut s = self.state();
        if matches!(std::fs::symlink_metadata(&self.root),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
        {
            s.open = None;
            return Ok(VaultStatus {
                state: VaultState::Absent,
                revision: 0,
                epoch: 1,
                entries: 0,
                retry_after_seconds: 0,
                idle_seconds: s.idle.as_secs(),
            });
        }
        let txn = self.transaction(&mut s)?;
        Ok(s.status(&txn, (self.clock)()))
    }
    fn check_passphrase(passphrase: &str, acknowledged: bool) -> Result<(), VaultError> {
        if !acknowledged {
            return Err(VaultError::ConfirmationRequired);
        }
        if passphrase.chars().take(12).count() < 12 {
            return Err(VaultError::PassphraseTooShort);
        }
        Ok(())
    }
    pub(crate) fn create(
        &self,
        operation_id: &str,
        expected_revision: u64,
        passphrase: Zeroizing<String>,
        risk_acknowledged: bool,
    ) -> Result<VaultStatus, VaultError> {
        Self::check_passphrase(&passphrase, risk_acknowledged)?;
        validate_operation(operation_id)?;
        let mut s = self.state();
        let mut txn = self.transaction(&mut s)?;
        txn.check(operation_id, expected_revision)?;
        if txn.document.is_some() {
            return Err(VaultError::AlreadyExists);
        }
        let (doc, key, kek) = Document::create(txn.epoch(), &passphrase)?;
        Self::publish(&mut txn, operation_id, doc, &key)?.verify_wrapping(&kek, &key)?;
        s.open = None;
        Ok(s.status(&txn, (self.clock)()))
    }
    pub(crate) fn unlock(&self, passphrase: Zeroizing<String>) -> Result<VaultStatus, VaultError> {
        let mut s = self.state();
        s.open = None;
        let mut txn = self.transaction(&mut s)?;
        if txn.document.is_none() {
            return Err(VaultError::Missing);
        }
        txn.reserve_attempt((self.clock)())?;
        let doc = txn.document.as_ref().ok_or(VaultError::Missing)?;
        let key = doc.unlock(&passphrase)?;
        let active = Open {
            key,
            vault_id: doc.id().to_owned(),
            epoch: doc.epoch(),
            last_activity: Instant::now(),
            last_wall: (self.clock)(),
            wrapping_tag: doc.wrapping_tag()?,
        };
        txn.clear_attempts()?;
        s.open = Some(active);
        Ok(s.status(&txn, (self.clock)()))
    }
    pub(crate) fn change_passphrase(
        &self,
        operation_id: &str,
        expected_revision: u64,
        passphrase: Zeroizing<String>,
        risk_acknowledged: bool,
    ) -> Result<VaultStatus, VaultError> {
        Self::check_passphrase(&passphrase, risk_acknowledged)?;
        let mut s = self.state();
        let mut txn = self.transaction(&mut s)?;
        txn.check(operation_id, expected_revision)?;
        let key = s.key()?;
        let mut doc = txn.document.take().ok_or(VaultError::Missing)?;
        let kek = doc.rewrap(key, &passphrase)?;
        Self::publish(&mut txn, operation_id, doc, key)?.verify_wrapping(&kek, key)?;
        s.open = None;
        Ok(s.status(&txn, (self.clock)()))
    }
    fn publish<'a>(
        txn: &'a mut Transaction,
        operation_id: &str,
        mut doc: Document,
        key: &Key,
    ) -> Result<&'a Document, VaultError> {
        doc.seal(
            key,
            txn.revision().checked_add(1).ok_or(VaultError::Integrity)?,
            operation_id,
        )?;
        txn.commit(operation_id, Some(&doc))?;
        let actual = txn.document.as_ref().ok_or(VaultError::Integrity)?;
        actual.verify(key)?;
        Ok(actual)
    }
    #[cfg(test)]
    pub(crate) fn create_new(
        &self,
        operation_id: &str,
        expected_revision: u64,
        material: SecretMaterial,
    ) -> Result<VaultBinding, VaultError> {
        self.create_with_admission(operation_id, expected_revision, material, |_| Ok(()))
    }

    /// The owner records the generated identity in a short, independent
    /// transaction before encrypted publication. No SQL guard crosses I/O.
    pub(crate) fn create_with_admission(
        &self,
        operation_id: &str,
        expected_revision: u64,
        material: SecretMaterial,
        admit: impl FnOnce(&VaultBinding) -> Result<(), VaultError>,
    ) -> Result<VaultBinding, VaultError> {
        AllowedPurpose::try_from(material.purpose())?;
        let mut s = self.state();
        let mut txn = self.transaction(&mut s)?;
        txn.check(operation_id, expected_revision)?;
        let key = s.key()?;
        let mut doc = txn.document.take().ok_or(VaultError::Missing)?;
        let binding = doc.add(key, &material)?;
        admit(&binding)?;
        let actual = Self::publish(&mut txn, operation_id, doc, key)?.get(key, &binding)?;
        if !actual.ct_eq_slice(material.as_bytes()) {
            return Err(VaultError::Integrity);
        }
        Ok(binding)
    }
    pub(crate) fn with_material<C: SecretMaterialCallback>(
        &self,
        binding: &VaultBinding,
        purpose: SecretPurpose,
        callback: C,
    ) -> Result<C::Output, VaultError> {
        AllowedPurpose::try_from(purpose)?;
        if binding.purpose() != purpose {
            return Err(VaultError::ForbiddenPurpose);
        }
        let mut s = self.state();
        let txn = self.transaction(&mut s)?;
        if binding.epoch() != txn.epoch() {
            return Err(VaultError::Stale);
        }
        let material = txn
            .document
            .as_ref()
            .ok_or(VaultError::Missing)?
            .get(s.key()?, binding)?;
        Ok(callback.consume(material.as_bytes()))
    }
    pub(crate) fn remove(
        &self,
        operation_id: &str,
        expected_revision: u64,
        binding: &VaultBinding,
    ) -> Result<(), VaultError> {
        let mut s = self.state();
        let mut txn = self.transaction(&mut s)?;
        txn.check(operation_id, expected_revision)?;
        let key = s.key()?;
        let mut doc = txn.document.take().ok_or(VaultError::Missing)?;
        doc.remove(binding)?;
        Self::publish(&mut txn, operation_id, doc, key)?;
        Ok(())
    }
    pub(crate) fn prepare_reset(&self) -> Result<ResetPreview, VaultError> {
        let mut s = self.state();
        let txn = self.transaction(&mut s)?;
        let doc = txn.document.as_ref().ok_or(VaultError::Missing)?;
        if doc.migration.is_some() {
            return Err(VaultError::MigrationPending);
        }
        let confirmation_id = uuid::Uuid::new_v4().to_string();
        s.confirmation = Some((
            confirmation_id.clone(),
            txn.revision(),
            doc.id().to_owned(),
            Instant::now(),
        ));
        Ok(ResetPreview {
            confirmation_id,
            expected_revision: txn.revision(),
            bindings: doc.bindings(),
        })
    }
    pub(crate) fn reset(
        &self,
        operation_id: &str,
        expected_revision: u64,
        confirmation_id: &str,
        acknowledged: bool,
    ) -> Result<VaultStatus, VaultError> {
        let mut s = self.state();
        let (id, revision, vault_id, created) = s
            .confirmation
            .take()
            .ok_or(VaultError::ConfirmationRequired)?;
        if !acknowledged || id != confirmation_id || created.elapsed() > Duration::from_secs(300) {
            return Err(VaultError::ConfirmationRequired);
        }
        let mut txn = self.transaction(&mut s)?;
        txn.check(operation_id, expected_revision)?;
        if expected_revision != revision
            || txn.document.as_ref().map(Document::id) != Some(vault_id.as_str())
        {
            return Err(VaultError::Stale);
        }
        s.open = None;
        txn.commit(operation_id, None)?;
        Ok(s.status(&txn, (self.clock)()))
    }
}

#[cfg(test)]
mod tests;
