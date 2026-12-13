//! The authenticated vault manifest owns admission of the native target.
//! The only destructive step is removal of the local entry, after both the
//! business reference and the independently read native material agree.
use super::*;
use crate::services::secret::{SecretBackend, SecretHandle, SecretRef, SecretVersion};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    Reserved,
    Verified,
    Switched,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PendingMigration {
    pub(crate) operation_id: String,
    pub(crate) expected_revision: u64,
    pub(crate) binding: VaultBinding,
    pub(crate) target: SecretHandle,
    phase: Phase,
}

impl PendingMigration {
    fn matches(&self, operation_id: &str, expected: u64, binding: &VaultBinding) -> bool {
        self.operation_id == operation_id
            && self.expected_revision == expected
            && self.binding == *binding
    }
    fn verified_read(
        &self,
        native: &impl SecretBackend,
        source: &SecretMaterial,
    ) -> Result<(), VaultError> {
        let actual = native.read(self.target.secret_ref(), self.binding.purpose())?;
        if !actual.ct_eq_slice(source.as_bytes()) {
            return Err(VaultError::Integrity);
        }
        Ok(())
    }
    fn verify_or_copy(
        &self,
        native: &impl SecretBackend,
        source: &SecretMaterial,
        position: MigrationPosition,
    ) -> Result<(), VaultError> {
        match self.verified_read(native, source) {
            Err(VaultError::NativeMissing)
                if self.phase == Phase::Reserved && position == MigrationPosition::Local =>
            {
                native.create_new(self.target.secret_ref(), source)?;
                self.verified_read(native, source)
            }
            other => other,
        }
    }
}

impl LocalEncryptedVaultBackend {
    /// The business database can be restored independently. Only advertise
    /// migrations for exact entries in this unlocked, authenticated revision.
    /// Reading the index neither decrypts individual values nor extends idle time.
    pub(crate) fn migration_inventory(
        &self,
        expected_revision: u64,
    ) -> Result<(Option<PendingMigration>, Vec<VaultBinding>), VaultError> {
        let mut s = self.state();
        let txn = self.transaction(&mut s)?;
        s.key()?;
        if txn.revision() != expected_revision {
            return Err(VaultError::Stale);
        }
        let doc = txn.document.ok_or(VaultError::Missing)?;
        let bindings = doc.bindings();
        Ok((doc.migration, bindings))
    }

    pub(crate) fn pending_migration(&self) -> Result<Option<PendingMigration>, VaultError> {
        let mut s = self.state();
        let txn = self.transaction(&mut s)?;
        s.key()?;
        Ok(txn.document.ok_or(VaultError::Missing)?.migration)
    }
    pub(crate) fn migrate_to_native(
        &self,
        operation_id: &str,
        expected_revision: u64,
        binding: &VaultBinding,
        native: &impl SecretBackend,
        target: &impl MigrationTarget,
    ) -> Result<SecretHandle, VaultError> {
        validate_operation(operation_id)?;
        let mut s = self.state();
        let mut txn = self.transaction(&mut s)?;
        let key = s.key()?;
        let doc = txn.document.as_ref().ok_or(VaultError::Missing)?;
        let source = doc.get(key, binding)?;
        let mut pending = match &doc.migration {
            Some(record) if record.matches(operation_id, expected_revision, binding) => {
                record.clone()
            }
            Some(_) => return Err(VaultError::MigrationPending),
            None => {
                txn.check(operation_id, expected_revision)?;
                let admission = PendingMigration {
                    operation_id: operation_id.to_owned(),
                    expected_revision,
                    binding: binding.clone(),
                    target: SecretHandle::new(SecretRef::generate(), SecretVersion::generate()),
                    phase: Phase::Reserved,
                };
                if target.current(binding, &admission.target)? != MigrationPosition::Local {
                    return Err(VaultError::Stale);
                }
                Self::persist_migration(&mut txn, &admission, key)?;
                admission
            }
        };
        let position = target.current(binding, &pending.target)?;
        if position == MigrationPosition::Conflict {
            return Err(VaultError::Stale);
        }
        // An explicit resume may find the exact old local binding after a
        // database-only restore. Revalidate the previously verified native
        // copy before conditionally switching that binding again. Never create
        // a replacement after the first verification or on an ordinary read.
        pending.verify_or_copy(native, &source, position)?;
        if pending.phase == Phase::Reserved {
            pending.phase = Phase::Verified;
            Self::persist_migration(&mut txn, &pending, key)?;
        }
        if position == MigrationPosition::Local {
            target.switch(binding, &pending.target)?;
        }
        if target.current(binding, &pending.target)? != MigrationPosition::Native {
            return Err(VaultError::Stale);
        }
        if pending.phase == Phase::Verified {
            pending.phase = Phase::Switched;
            Self::persist_migration(&mut txn, &pending, key)?;
        }
        pending.verified_read(native, &source)?;
        if target.current(binding, &pending.target)? != MigrationPosition::Native {
            return Err(VaultError::Stale);
        }
        let mut doc = txn.document.take().ok_or(VaultError::Integrity)?;
        doc.remove(binding)?;
        doc.migration = None;
        Self::publish(&mut txn, operation_id, doc, key)?;
        Ok(pending.target)
    }
    fn persist_migration(
        txn: &mut Transaction,
        migration: &PendingMigration,
        key: &Key,
    ) -> Result<(), VaultError> {
        let mut doc = txn.document.take().ok_or(VaultError::Integrity)?;
        doc.migration = Some(migration.clone());
        Self::publish(txn, &migration.operation_id, doc, key)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::secret::{MaterialMatches, MemoryFailureMode, MemorySecretBackend};
    use std::cell::Cell;

    struct Target {
        side: Cell<MigrationPosition>,
        fail_after_switch: Cell<bool>,
        fail_before_switch: Cell<bool>,
        switches: Cell<u32>,
    }
    impl Default for Target {
        fn default() -> Self {
            Self {
                side: Cell::new(MigrationPosition::Local),
                fail_after_switch: Cell::new(false),
                fail_before_switch: Cell::new(false),
                switches: Cell::new(0),
            }
        }
    }
    impl MigrationTarget for Target {
        fn current(
            &self,
            _: &VaultBinding,
            _: &SecretHandle,
        ) -> Result<MigrationPosition, VaultError> {
            Ok(self.side.get())
        }
        fn switch(&self, _: &VaultBinding, _: &SecretHandle) -> Result<(), VaultError> {
            if self.fail_before_switch.replace(false) {
                return Err(VaultError::Storage);
            }
            if self.side.get() != MigrationPosition::Local {
                return Err(VaultError::Stale);
            }
            self.side.set(MigrationPosition::Native);
            self.switches.set(self.switches.get() + 1);
            if self.fail_after_switch.replace(false) {
                return Err(VaultError::Storage);
            }
            Ok(())
        }
    }
    #[test]
    fn vault506_replayed_local_pointer_never_recreates_a_lost_verified_destination() {
        let dir = tempfile::tempdir().unwrap();
        let vault = LocalEncryptedVaultBackend::new(dir.path().join("local"));
        let pass = || Zeroizing::new("isolated synthetic phrase".to_string());
        let operation = || uuid::Uuid::new_v4().to_string();
        let purpose = SecretPurpose::CodexApiKey;
        vault.create(&operation(), 0, pass(), true).unwrap();
        vault.unlock(pass()).unwrap();
        let value = b"only-a-synthetic-marker";
        let binding = vault
            .create_new(
                &operation(),
                1,
                SecretMaterial::from_native_input(value.to_vec(), purpose).unwrap(),
            )
            .unwrap();
        let native = MemorySecretBackend::new();
        let target = Target::default();
        let id = operation();
        let resume = || vault.migrate_to_native(&id, 2, &binding, &native, &target);
        native.interrupt_after(3);
        assert_eq!(resume(), Err(VaultError::NativeUnavailable));
        let pending = vault.pending_migration().unwrap().unwrap();
        assert_eq!(pending.phase, Phase::Switched);
        target.side.set(MigrationPosition::Local);
        native.delete(pending.target.secret_ref()).unwrap();
        assert_eq!(resume(), Err(VaultError::NativeMissing));
        assert!(!native.contains(pending.target.secret_ref()));
        assert_eq!(target.side.get(), MigrationPosition::Local);
        assert_eq!(target.switches.get(), 1);
        assert_eq!(
            vault.with_material(&binding, purpose, MaterialMatches::new(value)),
            Ok(true)
        );
        assert!(vault.pending_migration().unwrap().is_some());
        target.side.set(MigrationPosition::Conflict);
        assert_eq!(resume(), Err(VaultError::Stale));
    }

    #[test]
    fn admits_before_native_io_then_resumes_after_copy_and_switch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("vault");
        let backend = LocalEncryptedVaultBackend::new(root.clone());
        let pass = || Zeroizing::new("isolated synthetic phrase".to_owned());
        let operation = || uuid::Uuid::new_v4().to_string();
        let purpose = SecretPurpose::CustomHeaderSecret;
        let canary = b"synthetic-inert";
        let make = || SecretMaterial::from_native_input(canary.to_vec(), purpose).unwrap();
        backend.create(&operation(), 0, pass(), true).unwrap();
        backend.unlock(pass()).unwrap();
        let binding = backend.create_new(&operation(), 1, make()).unwrap();
        let native = MemorySecretBackend::new();
        let target = Target::default();
        let id = operation();
        assert_eq!(native.operation_count(), 0);
        native.set_mode(MemoryFailureMode::Denied);
        assert_eq!(
            backend.migrate_to_native(&id, 2, &binding, &native, &target),
            Err(VaultError::NativeDenied)
        );
        let pending = backend.pending_migration().unwrap().unwrap();
        assert_eq!(pending.phase, Phase::Reserved);
        assert_eq!(target.side.get(), MigrationPosition::Local);
        assert_eq!(
            backend.remove(&operation(), 3, &binding),
            Err(VaultError::MigrationPending)
        );
        assert!(matches!(
            backend.prepare_reset(),
            Err(VaultError::MigrationPending)
        ));
        assert_eq!(
            backend.with_material(&binding, purpose, MaterialMatches::new(canary)),
            Ok(true)
        );
        native.set_mode(MemoryFailureMode::Healthy);
        target.fail_before_switch.set(true);
        assert_eq!(
            backend.migrate_to_native(&id, 2, &binding, &native, &target),
            Err(VaultError::Storage)
        );
        assert!(native.contains(pending.target.secret_ref()));
        assert_eq!(
            backend.pending_migration().unwrap().unwrap().phase,
            Phase::Verified
        );
        let victim =
            SecretMaterial::from_native_input(b"independent-change".to_vec(), purpose).unwrap();
        native
            .replace(pending.target.secret_ref(), &victim)
            .unwrap();
        assert_eq!(
            backend.migrate_to_native(&id, 2, &binding, &native, &target),
            Err(VaultError::Integrity)
        );
        assert!(native
            .read(pending.target.secret_ref(), purpose)
            .unwrap()
            .ct_eq_slice(victim.as_bytes()));
        native
            .replace(pending.target.secret_ref(), &make())
            .unwrap();
        target.fail_after_switch.set(true);
        assert_eq!(
            backend.migrate_to_native(&id, 2, &binding, &native, &target),
            Err(VaultError::Storage)
        );
        assert_eq!(target.side.get(), MigrationPosition::Native);
        assert_eq!(
            backend.with_material(&binding, purpose, MaterialMatches::new(canary)),
            Ok(true)
        );
        drop(backend);
        let restarted = LocalEncryptedVaultBackend::new(root);
        assert!(matches!(
            restarted.pending_migration(),
            Err(VaultError::Locked)
        ));
        restarted.unlock(pass()).unwrap();
        let pending = restarted.pending_migration().unwrap().unwrap();
        assert_eq!(
            restarted.migrate_to_native(&operation(), 2, &binding, &native, &target),
            Err(VaultError::MigrationPending)
        );
        let result = restarted
            .migrate_to_native(
                &pending.operation_id,
                pending.expected_revision,
                &pending.binding,
                &native,
                &target,
            )
            .unwrap();
        assert_eq!(result, pending.target);
        assert_eq!(target.switches.get(), 1);
        assert!(native
            .read(result.secret_ref(), purpose)
            .unwrap()
            .ct_eq_slice(canary));
        assert!(restarted.pending_migration().unwrap().is_none());
        assert_eq!(
            restarted.with_material(&binding, purpose, MaterialMatches::new(canary)),
            Err(VaultError::Missing)
        );
    }
}
